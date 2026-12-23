"""Render the actual chart with Helm; no Python YAML dependency or cluster access."""
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
CHART = ROOT / "charts/web-api"
ARM_SELECTOR = {"kubernetes.io/arch": "arm64"}
ARM_TOLERATIONS = [{"key": "kubernetes.io/arch", "operator": "Equal", "value": "arm64", "effect": "NoSchedule"}]
# Helm itself parses every document from the original workload template. The
# additional temporary template only exports those documents as JSON for tests.
JSON_EXPORT = """{{- $documents := list -}}
{{- range (splitList "\\n---\\n" (include (print $.Template.BasePath "/web-api.yaml") .)) -}}
{{- if trim . -}}
{{- $document := fromYaml . -}}
{{- if hasKey $document "Error" -}}{{- fail (get $document "Error") -}}{{- end -}}
{{- $documents = append $documents $document -}}
{{- end -}}
{{- end -}}
{{ dict "objects" $documents | toJson }}
"""


class PlacementRender(unittest.TestCase):
    def setUp(self):
        self.helm = shutil.which("helm")
        if self.helm is None:
            raise RuntimeError("Helm is required for chart placement tests")
        self.temporary = tempfile.TemporaryDirectory(prefix="web-api-chart-placement-")
        self.directory = Path(self.temporary.name)
        self.chart = self.directory / "web-api"
        shutil.copytree(CHART, self.chart)
        (self.chart / "templates/placement-test.json").write_text(JSON_EXPORT)

    def tearDown(self):
        self.temporary.cleanup()

    def command(self, profile=None, enabled=True, skip_schema=False, parent=False):
        chart = self.chart
        only = "templates/placement-test.json"
        if parent:
            chart = self.directory / "umbrella"
            (chart / "charts").mkdir(parents=True, exist_ok=True)
            shutil.copytree(self.chart, chart / "charts/web-api", dirs_exist_ok=True)
            (chart / "Chart.yaml").write_text(json.dumps({"apiVersion": "v2", "name": "placement-test",
                "version": "1.0.0", "dependencies": [{"name": "web-api", "version": "0.1.0-rc.1", "repository": "file://../web-api"}]}))
            only = "charts/web-api/templates/placement-test.json"
        args = [self.helm, "template", "prokrust", str(chart), "--namespace", "placement-test",
                "--kube-version", "1.36.4", "--show-only", only,
                "--set-json", ("web-api." if parent else "") + "webApi.enabled=" + json.dumps(enabled)]
        if profile is not None:
            args += ["--set-json", "global.workloadPlacementProfile=" + json.dumps(profile)]
        if skip_schema:
            args.append("--skip-schema-validation")
        return args

    def render(self, **kwargs):
        result = subprocess.run(self.command(**kwargs), capture_output=True, timeout=30, check=True)
        body = result.stdout.decode()
        return json.loads(body[body.index("{"):])["objects"]

    def pod(self, objects):
        deployment = next(value for value in objects if value["kind"] == "Deployment")
        return deployment["spec"]["template"]["spec"]

    def test_standard_has_no_placement_and_keeps_existing_workload_frame(self):
        default = self.render(profile="standard")
        self.assertEqual([value["kind"] for value in default], ["ServiceAccount", "Deployment", "Service", "NetworkPolicy"])
        pod = self.pod(default)
        self.assertNotIn("nodeSelector", pod)
        self.assertNotIn("tolerations", pod)
        env = {row["name"]: row.get("value") for row in pod["containers"][0]["env"]}
        self.assertEqual(env["PROKRUST_WORKLOAD_PLACEMENT_PROFILE"], "standard")
        self.assertEqual(pod["serviceAccountName"], "prokrust-web-api")
        self.assertEqual(pod["containers"][0]["resources"]["requests"], {"cpu": "100m", "memory": "128Mi", "ephemeral-storage": "128Mi"})

    def test_arm_adds_only_exact_architecture_selector_and_toleration(self):
        default = self.render(profile="standard")
        arm = self.render(profile="arm64")
        self.assertEqual(self.render(), arm)
        pod = self.pod(arm)
        self.assertEqual(pod.pop("nodeSelector"), ARM_SELECTOR)
        self.assertEqual(pod.pop("tolerations"), ARM_TOLERATIONS)
        env = pod["containers"][0]["env"]
        selected = next(row for row in env if row["name"] == "PROKRUST_WORKLOAD_PLACEMENT_PROFILE")
        self.assertEqual(selected["value"], "arm64")
        selected["value"] = "standard"
        self.assertEqual(arm, default)

    def test_umbrella_global_profile_reaches_child_without_changing_other_resources(self):
        direct = self.render(profile="arm64")
        inherited = self.render(profile="arm64", parent=True)
        self.assertEqual(inherited, direct)

    def test_parent_projects_provider_files_and_restarts_on_registry_change(self):
        args = self.command(parent=True)
        parent = self.directory / "umbrella"
        (parent / "templates").mkdir()
        wrapper = """{{- $child := index .Subcharts "web-api" -}}
{{- $context := merge (dict "ConnectorRegistry" .Values.registry) $child -}}
{{ include "web-api.resources" $context }}
"""
        # Export the parent's rendered objects with Helm's YAML parser, just as
        # the standalone fixture does for the child template.
        (parent / "templates/registry.yaml").write_text(wrapper)
        (parent / "templates/registry-test.json").write_text(JSON_EXPORT.replace("/web-api.yaml", "/registry.yaml"))
        sources = [{"configMap": {"name": "prokrust-system-registry", "items": [
            {"key": "registry.json", "path": "registry.json"}]}}, {"configMap": {
            "name": "prokrust-connector-s3-registry", "items": [
                {"key": "descriptor.json", "path": "s3/descriptor.json"}]}}]
        checksum = "a" * 64
        args += ["--set-json", "web-api.webApi.renderFromParent=true",
                 "--set-json", "registry=" + json.dumps({"sources": sources, "checksum": checksum})]
        def objects(template):
            cmd = args.copy()
            cmd[cmd.index("--show-only") + 1] = template
            output = subprocess.check_output(cmd, text=True)
            return json.loads(output[output.index("{"):])["objects"]
        self.assertEqual(objects("charts/web-api/templates/placement-test.json"), [])
        rows = objects("templates/registry-test.json")
        deployment, = [row for row in rows if row["kind"] == "Deployment"]
        pod = deployment["spec"]["template"]
        self.assertEqual(pod["metadata"]["annotations"]["prokrust.ai/connector-registry-checksum"], checksum)
        capabilities_volume = {
            "name": "ui-capabilities",
            "configMap": {
                "name": "prokrust-ui-capabilities",
                "optional": True,
                "items": [{"key": name, "path": name} for name in ("performance.json", "playground.json")],
            },
        }
        capabilities_mount = {
            "name": "ui-capabilities",
            "mountPath": "/usr/local/share/prokrust/ui/config",
            "readOnly": True,
        }
        self.assertCountEqual(pod["spec"]["volumes"], [
            capabilities_volume,
            {"name": "connector-registry", "projected": {"sources": sources}},
        ])
        container, = pod["spec"]["containers"]
        self.assertIn({"name": "PROKRUST_CONNECTOR_CONFIG", "value": "/var/run/prokrust-connectors/registry.json"},
                      container["env"])
        self.assertCountEqual(container["volumeMounts"], [
            capabilities_mount,
            {"name": "connector-registry", "mountPath": "/var/run/prokrust-connectors", "readOnly": True},
        ])
        args[-1] = "registry=" + json.dumps({"providers": ["gcs", "s3"]})
        deployment, = [row for row in objects("templates/registry-test.json") if row["kind"] == "Deployment"]
        pod = deployment["spec"]["template"]
        self.assertNotIn("prokrust.ai/connector-registry-checksum", pod["metadata"].get("annotations", {}))
        env = {entry["name"]: entry.get("value") for entry in pod["spec"]["containers"][0]["env"]}
        self.assertEqual(env["PROKRUST_CONNECTOR_CONFIG"], "/var/run/prokrust-connectors")
        self.assertEqual(env["PROKRUST_SYSTEM_NAMESPACE"], "placement-test")
        volumes = [capabilities_volume]
        mounts = [capabilities_mount]
        for index, slug in enumerate(["gcs", "s3"]):
            volumes.append({
                "name": f"connector-{index}",
                "configMap": {"name": f"prokrust-connector-{slug}-registry", "optional": True},
            })
            mounts.append({
                "name": f"connector-{index}",
                "mountPath": f"/var/run/prokrust-connectors/{slug}",
                "readOnly": True,
            })
        self.assertCountEqual(pod["spec"]["volumes"], volumes)
        self.assertCountEqual(pod["spec"]["containers"][0]["volumeMounts"], mounts)
        mixed = subprocess.run(args + ["--set", "web-api.webApi.connectorRegistryConfigMap=legacy"], capture_output=True)
        self.assertNotEqual(mixed.returncode, 0)
        self.assertIn(b"either the system provider registry", mixed.stderr)

    def test_disabled_api_preserves_empty_render_for_both_profiles(self):
        self.assertEqual(self.render(enabled=False, profile="standard"), [])
        self.assertEqual(self.render(enabled=False, profile="arm64"), [])

    def test_absent_profile_still_selects_published_arm_architecture(self):
        expected = self.render()
        values = self.chart / "values.yaml"
        values.write_text(values.read_text().replace("  workloadPlacementProfile: arm64\n", ""))
        self.assertEqual(self.render(), expected)
        schema = json.loads((self.chart / "values.schema.json").read_text())
        self.assertNotIn("workloadPlacementProfile", schema["properties"]["global"]["required"])

    def test_schema_rejects_unknown_empty_and_nonstring_profiles(self):
        for profile in ["amd64", "ARM64", "gkeOptimizeUtilization", "", True, 1, [], {}]:
            with self.subTest(profile=profile):
                args = self.command()
                args += ["--set-json", "global.workloadPlacementProfile=" + json.dumps(profile)]
                result = subprocess.run(args, capture_output=True, timeout=30)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"workloadPlacementProfile", result.stderr)

    def test_template_guard_rejects_invalid_profiles_even_without_schema_and_when_disabled(self):
        for profile in ["unexpected", "", True, 1, [], {}]:
            for enabled in [True, False]:
                with self.subTest(profile=profile, enabled=enabled):
                    result = subprocess.run(self.command(profile=profile, enabled=enabled, skip_schema=True), capture_output=True, timeout=30)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(b"global.workloadPlacementProfile must be standard or arm64", result.stderr)


if __name__ == "__main__":
    unittest.main()

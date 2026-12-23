"""Check the playground opt-in in both direct and System-style Helm renders."""
import json
import subprocess
import unittest

import test_helm_placement as placement


class InferencePlaygroundChart(unittest.TestCase):
    def setUp(self):
        self.fixture = placement.PlacementRender()
        self.fixture.setUp()
        self.addCleanup(self.fixture.tearDown)

    def render(self, parent=False):
        args = self.fixture.command(parent=parent)
        prefix = "web-api." if parent else ""
        result = subprocess.run(
            args + ["--set", prefix + "webApi.inferencePlayground.enabled=true"],
            capture_output=True, text=True, check=True, timeout=30,
        )
        return json.loads(result.stdout[result.stdout.index("{"):])["objects"]

    def test_enabling_only_adds_the_playground_to_the_existing_api(self):
        original = self.fixture.render()
        enabled = self.render()
        self.assertEqual(enabled, self.render(parent=True))
        policy = enabled.pop()
        self.assertEqual(policy["kind"], "NetworkPolicy")
        self.assertEqual(policy["metadata"]["name"], "prokrust-web-api-playground-egress")
        self.assertEqual(policy["metadata"]["namespace"], "placement-test")
        permission = "prokrust.ai/inference-playground"
        self.assertEqual(policy["spec"], {
            "podSelector": {"matchLabels": {
                "app.kubernetes.io/name": "prokrust-web-api", permission: "true",
            }},
            "policyTypes": ["Egress"],
            "egress": [{
                "to": [{
                    "namespaceSelector": {"matchLabels": {"prokrust.ai/installation": "placement-test"}},
                    "podSelector": {"matchLabels": {
                        "app.kubernetes.io/component": "model-serving",
                        "app.kubernetes.io/managed-by": "prokrust-controller",
                        "component": "predictor",
                    }},
                }],
                "ports": [{"protocol": "TCP", "port": 8080}],
            }],
        })
        deployment = next(d for d in enabled if d["kind"] == "Deployment")
        template = deployment["spec"]["template"]
        self.assertEqual(template["metadata"]["labels"].pop(permission), "true")
        pod = template["spec"]
        env = pod["containers"][0]["env"]
        flag = "PROKRUST_INFERENCE_PLAYGROUND"
        env.remove({"name": flag, "value": "true"})
        self.assertNotIn(flag, [entry["name"] for entry in env])
        config = next(v["configMap"] for v in pod["volumes"] if v["name"] == "ui-capabilities")
        self.assertEqual(config["name"], "prokrust-ui-capabilities")
        self.assertTrue(config["optional"])
        for name in ("performance.json", "playground.json"):
            self.assertIn({"key": name, "path": name}, config["items"])
        self.assertEqual(enabled, original)

    def test_invalid_opt_in_fails_even_without_schema(self):
        for skip in (False, True):
            for api, value in ((False, {"enabled": True}), (True, {"enabled": "false"}),
                               (True, {"enabled": True, "destinations": "*"}), (True, True)):
                with self.subTest(skip=skip, api=api, value=value):
                    args = self.fixture.command(enabled=api, skip_schema=skip)
                    result = subprocess.run(
                        args + ["--set-json", "webApi.inferencePlayground=" + json.dumps(value)],
                        capture_output=True, text=True, timeout=30,
                    )
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("inferencePlayground", result.stderr)

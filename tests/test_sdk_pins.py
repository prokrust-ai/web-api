"""Exercise the SDK checks offline, including a browser-only revision change."""
import json
from pathlib import Path
import runpy
import shutil
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
check = runpy.run_path(str(ROOT / "scripts/check-sdk.py"))["check"]


class SdkPins(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        for path in ("sdk.lock.json", "Cargo.toml", "Cargo.lock", "crates/web-api/Cargo.toml",
                     "ui/package.json", "ui/.npmrc"):
            (self.root / path).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(ROOT / path, self.root / path)

    def reject(self, path, old, new):
        target = self.root / path
        original = target.read_text()
        self.assertIn(old, original)
        target.write_text(original.replace(old, new))
        with self.assertRaises(ValueError):
            check(self.root)

    def test_approved(self):
        check(self.root)

    def test_browser_drift(self):
        control = json.loads((self.root / "sdk.lock.json").read_text())["control"]["commit"]
        self.reject("ui/package.json", control[:12], "0" * 12)

    def test_connector_schema_drift(self):
        connector = json.loads((self.root / "sdk.lock.json").read_text())["connector"]["commit"]
        self.reject("sdk.lock.json", connector, "0" * 32)

    def test_unapproved_rust_source(self):
        self.reject("Cargo.lock", "buf.build/gen/cargo/public/", "example.test/registry/")

    def test_unapproved_browser_source(self):
        self.reject("ui/.npmrc", "buf.build", "example.test")

    def test_connector_commit_substitution(self):
        self.reject("Cargo.lock", "connector-proto?rev=", "connector-proto?rev=1")

    def test_connector_source_substitution(self):
        old, new = "prokrust-ai/connector-proto", "example/connector-proto"
        lock = self.root / "Cargo.lock"
        lock.write_text(lock.read_text().replace(old, new))
        self.reject("Cargo.toml", old, new)

    def test_connector_version_mismatch(self):
        workspace = tomllib.loads((self.root / "Cargo.toml").read_text())["workspace"]
        version = workspace["dependencies"]["prokrust-connector-proto"]["version"]
        self.reject("Cargo.toml", version, "=0.0.0")

    def test_connector_version_must_be_exact(self):
        workspace = tomllib.loads((self.root / "Cargo.toml").read_text())["workspace"]
        version = workspace["dependencies"]["prokrust-connector-proto"]["version"]
        self.reject("Cargo.toml", version, version.removeprefix("="))

"""Render actual chart session gates, including schema-bypass negatives."""
import subprocess
import unittest
import test_helm_placement as placement

class BrowserSessionsChart(unittest.TestCase):
    def setUp(self):
        self.fixture = placement.PlacementRender()
        self.fixture.setUp()
    def tearDown(self):
        self.fixture.tearDown()
    def test_valid_origin_is_explicit_and_does_not_change_caller_identity(self):
        result = subprocess.run(self.fixture.command() + ["--set", "webApi.browserOrigin=https://ui.example.test"], capture_output=True, text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("PROKRUST_UI_ORIGIN", result.stdout)
        self.assertIn("https://ui.example.test", result.stdout)
    def test_invalid_origin_and_multiple_replicas_fail_even_without_schema(self):
        for skip in (False, True):
            for origin, replicas in (("http://ui.example.test",1),("https://ui.example.test/",1),("https://ui.example.test/path",1),("https://ui.example.test",2)):
                with self.subTest(skip=skip, origin=origin, replicas=replicas):
                    result = subprocess.run(self.fixture.command(skip_schema=skip) + ["--set", "webApi.browserOrigin=" + origin, "--set", "webApi.replicas=" + str(replicas)], capture_output=True, text=True, timeout=30)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn("browserOrigin", result.stderr)

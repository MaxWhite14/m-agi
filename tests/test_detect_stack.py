"""detect_stack.py reports the stack of the current directory from real manifests."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

KIT_ROOT = Path(__file__).resolve().parent.parent
SCRIPT = KIT_ROOT / "adapters" / "codex" / "scripts_folder" / "detect_stack.py"


class DetectStack(unittest.TestCase):
    def run_in(self, files):
        """Run detect_stack.py inside a temporary directory holding the given files."""
        with tempfile.TemporaryDirectory() as tmp:
            for name in files:
                Path(tmp, name).write_text("{}\n", encoding="utf-8")
            result = subprocess.run([sys.executable, "-B", str(SCRIPT)], cwd=tmp,
                                    capture_output=True, text=True, timeout=60)
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)

    def test_empty_directory_reports_no_stack(self):
        self.assertEqual(self.run_in([]), {
            "node": False, "typescript": False, "python": False,
            "go": False, "rust": False, "docker": False,
        })

    def test_manifests_are_detected_without_cross_talk(self):
        detected = self.run_in(["package.json", "tsconfig.json", "go.mod"])
        self.assertTrue(detected["node"])
        self.assertTrue(detected["typescript"])
        self.assertTrue(detected["go"])
        self.assertFalse(detected["python"])
        self.assertFalse(detected["rust"])
        self.assertFalse(detected["docker"])

    def test_either_python_manifest_is_enough(self):
        self.assertTrue(self.run_in(["pyproject.toml"])["python"])
        self.assertTrue(self.run_in(["requirements.txt"])["python"])

    def test_compose_yaml_counts_as_docker(self):
        self.assertTrue(self.run_in(["compose.yml"])["docker"])

    def test_reads_the_working_directory_not_the_kit(self):
        # The kit root ships pyproject.toml and Cargo.toml (for crates/m-agi), so a
        # run from KIT_ROOT reports python and rust without leaking into temp dirs.
        result = subprocess.run([sys.executable, "-B", str(SCRIPT)], cwd=KIT_ROOT,
                                capture_output=True, text=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        detected = json.loads(result.stdout)
        self.assertEqual({k for k, v in detected.items() if v}, {"python", "rust"})


if __name__ == "__main__":
    unittest.main()

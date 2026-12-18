"""Regression tests for evals/check_code_map.py."""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

KIT_ROOT = Path(__file__).resolve().parent.parent
CHECK_SCRIPT = KIT_ROOT / "evals" / "check_code_map.py"
MAP_REL = Path(".project-context/code-map.md")


def git(root, *args):
    """Run a git command inside root with fixed author identity."""
    return subprocess.run(
        ["git", "-C", str(root),
         "-c", "user.name=Test", "-c", "user.email=test@example.com",
         *args],
        capture_output=True, text=True, check=True, timeout=30,
    )


class CheckCodeMap(unittest.TestCase):
    """Verify SHA matching (case-insensitive) and mapped file existence checks."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def run_check(self):
        return subprocess.run(
            [sys.executable, "-B", str(CHECK_SCRIPT), "--root", str(self.root)],
            capture_output=True, text=True, timeout=30,
        )

    def init_repo_with_commit(self, filename="app/main.py", content="def main():\n    pass\n"):
        target = self.root / filename
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content, encoding="utf-8")
        git(self.root, "init")
        git(self.root, "add", filename)
        git(self.root, "commit", "-m", "initial commit")
        return git(self.root, "rev-parse", "HEAD").stdout.strip()

    def write_map(self, content):
        map_path = self.root / MAP_REL
        map_path.parent.mkdir(parents=True, exist_ok=True)
        map_path.write_text(content, encoding="utf-8")

    def test_missing_map_exits_zero(self):
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("no code map", result.stdout)

    def test_malformed_first_line_exits_two(self):
        self.write_map("# Code map without commit sha\napp/main.py:1 — entry\n")
        result = self.run_check()
        self.assertEqual(result.returncode, 2)
        self.assertIn("first line", result.stdout)

    def test_current_map_with_lowercase_and_uppercase_sha_exits_zero(self):
        head = self.init_repo_with_commit("app/main.py")
        for sha in (head.lower(), head.upper(), head[:12].upper()):
            with self.subTest(sha=sha):
                self.write_map(
                    f"# Code map — built against {sha}\n"
                    "- `app/main.py:1` — entry point\n"
                    "- See https://example.com/ignored/path.py:99\n"
                    "```\nignored/in_fence.py:10\n```\n"
                )
                result = self.run_check()
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertIn("current", result.stdout)

    def test_stale_sha_exits_one(self):
        self.init_repo_with_commit("app/main.py")
        (self.root / "app/second.py").write_text("x = 1\n", encoding="utf-8")
        git(self.root, "add", "app/second.py")
        git(self.root, "commit", "-m", "second commit")
        old_sha = git(self.root, "rev-parse", "HEAD~1").stdout.strip()

        self.write_map(f"# Code map — built against {old_sha}\n- `app/main.py:1` — entry\n")
        result = self.run_check()
        self.assertEqual(result.returncode, 1)
        self.assertIn("STALE", result.stdout)

    def test_missing_mapped_file_exits_one_and_names_file(self):
        head = self.init_repo_with_commit("app/main.py")
        self.write_map(
            f"# Code map — built against {head}\n"
            "- `app/main.py:1` — exists\n"
            "- `path/to/missing.py:12` — does not exist\n"
        )
        result = self.run_check()
        self.assertEqual(result.returncode, 1)
        self.assertIn("path/to/missing.py", result.stdout)

    def test_committed_map_referencing_parent_commit_is_current_until_other_files_change(self):
        base = self.init_repo_with_commit("app/main.py")
        self.write_map(f"# Code map — built against {base}\n- `app/main.py:1` — entry\n")
        git(self.root, "add", str(MAP_REL))
        git(self.root, "commit", "-m", "add code map")
        # Only code-map.md changed since `base`: map is still current.
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("current", result.stdout)
        # Once any non-map file changes in a later commit, the map becomes stale.
        (self.root / "app/main.py").write_text("def main():\n    return 1\n", encoding="utf-8")
        git(self.root, "add", "app/main.py")
        git(self.root, "commit", "-m", "update main")
        stale = self.run_check()
        self.assertEqual(stale.returncode, 1)
        self.assertIn("STALE", stale.stdout)

    def test_missing_mapped_file_in_non_git_dir_still_exits_one(self):
        self.write_map(
            "# Code map — built against abcdef123456\n"
            "- `path/to/missing.py:12` — does not exist\n"
        )
        result = self.run_check()
        self.assertEqual(result.returncode, 1)
        self.assertIn("path/to/missing.py", result.stdout)


if __name__ == "__main__":
    unittest.main()

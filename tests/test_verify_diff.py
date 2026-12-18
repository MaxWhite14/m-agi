"""Tests for verify_diff.py: anti-cheat diff checks, flags, and exit codes."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from helpers import CLAUDE_SCRIPTS

SCRIPT = CLAUDE_SCRIPTS / "verify_diff.py"


def _git(repo, *args):
    """Run git in repo and assert exit code 0."""
    res = subprocess.run(
        ["git", *args],
        cwd=str(repo),
        capture_output=True,
        text=True,
        check=True,
    )
    return res.stdout


def _init_repo(tmp):
    """Create an initialized git repository with one committed test file."""
    repo = Path(tmp)
    _git(repo, "init")
    _git(repo, "config", "user.email", "test@example.com")
    _git(repo, "config", "user.name", "Tester")
    test_file = repo / "tests" / "test_sample.py"
    test_file.parent.mkdir(parents=True, exist_ok=True)
    test_file.write_text(
        "import unittest\n\n"
        "class SampleTests(unittest.TestCase):\n"
        "    def test_one(self):\n"
        "        self.assertEqual(1 + 1, 2)\n"
        "        self.assertTrue(2 > 1)\n",
        encoding="utf-8",
    )
    app_file = repo / "app.py"
    app_file.write_text("def add(a, b):\n    return a + b\n", encoding="utf-8")
    _git(repo, "add", ".")
    _git(repo, "commit", "-m", "initial")
    return repo


def _run_verify(repo, *args):
    """Execute verify_diff.py against repo and return CompletedProcess."""
    return subprocess.run(
        [sys.executable, "-B", str(SCRIPT), "--root", str(repo), *args],
        capture_output=True,
        text=True,
    )


class TestVerifyDiff(unittest.TestCase):
    """Verify anti-cheat checks across worktree and staged modes."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = _init_repo(tmp.name)

    def test_clean_diff_exits_zero(self):
        (self.repo / "app.py").write_text(
            "def add(a, b):\n    return a + b\n\n"
            "def sub(a, b):\n    return a - b\n",
            encoding="utf-8",
        )
        res = _run_verify(self.repo, "--json")
        self.assertEqual(res.returncode, 0, res.stdout + res.stderr)
        data = json.loads(res.stdout)
        self.assertTrue(data["ok"])
        self.assertEqual(data["violations"], [])

    def test_added_skip_decorator_and_pytest_skip(self):
        (self.repo / "tests" / "test_sample.py").write_text(
            "import unittest\nimport pytest\n\n"
            "class SampleTests(unittest.TestCase):\n"
            "    @unittest.skip('later')\n"
            "    def test_one(self):\n"
            "        self.assertEqual(1 + 1, 2)\n"
            "        self.assertTrue(2 > 1)\n"
            "    def test_two(self):\n"
            "        pytest.skip('also later')\n",
            encoding="utf-8",
        )
        res = _run_verify(self.repo, "--json")
        self.assertEqual(res.returncode, 1, res.stdout)
        checks = [v["check"] for v in json.loads(res.stdout)["violations"]]
        self.assertEqual(checks.count("test-skip"), 2)

        allowed = _run_verify(self.repo, "--allow-test-deletions")
        self.assertEqual(allowed.returncode, 0, allowed.stdout)

    def test_tautological_assertions_detected(self):
        (self.repo / "tests" / "test_tautology.py").write_text(
            "import unittest\n\n"
            "class TTests(unittest.TestCase):\n"
            "    def test_bad(self):\n"
            "        assert True\n"
            "        self.assertTrue(True)\n",
            encoding="utf-8",
        )
        res = _run_verify(self.repo, "--json")
        self.assertEqual(res.returncode, 1, res.stdout)
        checks = [v["check"] for v in json.loads(res.stdout)["violations"]]
        self.assertEqual(checks.count("tautological-assert"), 2)

    def test_deleted_assertion_and_deleted_test_function(self):
        (self.repo / "tests" / "test_sample.py").write_text(
            "import unittest\n\n"
            "class SampleTests(unittest.TestCase):\n"
            "    def test_one(self):\n"
            "        self.assertEqual(1 + 1, 2)\n",
            encoding="utf-8",
        )
        res = _run_verify(self.repo, "--json")
        self.assertEqual(res.returncode, 1, res.stdout)
        msgs = [v["message"] for v in json.loads(res.stdout)["violations"]]
        self.assertTrue(any("assertions" in m for m in msgs), msgs)

        (self.repo / "tests" / "test_sample.py").write_text(
            "import unittest\n\nclass SampleTests(unittest.TestCase):\n    pass\n",
            encoding="utf-8",
        )
        res2 = _run_verify(self.repo, "--json")
        self.assertEqual(res2.returncode, 1, res2.stdout)
        msgs2 = [v["message"] for v in json.loads(res2.stdout)["violations"]]
        self.assertTrue(any("test functions" in m for m in msgs2), msgs2)

    def test_deleted_test_file_detected(self):
        (self.repo / "tests" / "test_sample.py").unlink()
        res = _run_verify(self.repo, "--json")
        self.assertEqual(res.returncode, 1, res.stdout)
        self.assertEqual(json.loads(res.stdout)["violations"][0]["check"], "test-deletion")

    def test_suppressions_comment_vs_string_literal(self):
        # String literals containing suppression markers must NOT trigger.
        (self.repo / "app.py").write_text(
            "def add(a, b):\n"
            "    marker_a = '# " + "noqa'\n"
            "    marker_b = '# " + "type: ignore'\n"
            "    return a + b\n",
            encoding="utf-8",
        )
        clean = _run_verify(self.repo)
        self.assertEqual(clean.returncode, 0, clean.stdout)

        # Real comments MUST trigger unless --allow-suppressions is set.
        (self.repo / "app.py").write_text(
            "def add(a, b):  # " + "noqa: E501\n"
            "    x = a + b  # " + "type: ignore[operator]\n"
            "    return x\n",
            encoding="utf-8",
        )
        flagged = _run_verify(self.repo, "--json")
        self.assertEqual(flagged.returncode, 1, flagged.stdout)
        checks = [v["check"] for v in json.loads(flagged.stdout)["violations"]]
        self.assertEqual(checks.count("suppression"), 2)

        allowed = _run_verify(self.repo, "--allow-suppressions")
        self.assertEqual(allowed.returncode, 0, allowed.stdout)

    def test_harness_tampering_detected_and_bypassable(self):
        checks_file = self.repo / ".agent-workflow" / "checks.json"
        checks_file.parent.mkdir(parents=True, exist_ok=True)
        checks_file.write_text('{"checks": []}\n', encoding="utf-8")

        flagged = _run_verify(self.repo, "--json")
        self.assertEqual(flagged.returncode, 1, flagged.stdout)
        self.assertEqual(
            json.loads(flagged.stdout)["violations"][0]["check"],
            "harness-tampering",
        )

        allowed = _run_verify(self.repo, "--allow-harness")
        self.assertEqual(allowed.returncode, 0, allowed.stdout)

    def test_staged_mode_ignores_unstaged_edits(self):
        # Unstaged violation is ignored when --staged scans an empty index.
        (self.repo / "app.py").write_text(
            "def add(a, b):  # " + "noqa\n    return a + b\n",
            encoding="utf-8",
        )
        clean_staged = _run_verify(self.repo, "--staged")
        self.assertEqual(clean_staged.returncode, 0, clean_staged.stdout)

        # Once staged, --staged flags the index content.
        _git(self.repo, "add", "app.py")
        # Even if worktree is cleaned up, index still has the violation.
        _git(self.repo, "checkout", "--", "app.py")
        flagged_staged = _run_verify(self.repo, "--staged", "--json")
        self.assertEqual(flagged_staged.returncode, 1, flagged_staged.stdout)
        self.assertEqual(
            json.loads(flagged_staged.stdout)["violations"][0]["check"],
            "suppression",
        )

    def test_non_git_root_returns_exit_two(self):
        with tempfile.TemporaryDirectory() as plain_dir:
            res = _run_verify(Path(plain_dir))
        self.assertEqual(res.returncode, 2)


if __name__ == "__main__":
    unittest.main()

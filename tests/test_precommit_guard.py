"""Tests for the Claude Code PreToolUse hook (precommit_guard.py) and the git
pre-commit hook: command parsing, bypass blocking, fail-closed scan gating."""
import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from helpers import CLAUDE_SCRIPTS, CLAUDE_SETTINGS, load_module

pg = load_module(CLAUDE_SETTINGS / "precommit_guard.py", "precommit_guard")


def run_guard(payload):
    stdin = io.StringIO(json.dumps(payload))
    stderr = io.StringIO()
    with mock.patch.object(sys, "stdin", stdin), \
            contextlib.redirect_stderr(stderr):
        code = pg.main()
    return code, stderr.getvalue()


def bash(command):
    return {"tool_name": "Bash", "tool_input": {"command": command}}


class TestCommandMatching(unittest.TestCase):
    def test_matches_plain_and_compound_git_commit(self):
        for cmd in ("git commit -m 'x'",
                    "cd src && git commit -m 'x'",
                    "git -C /repo commit --amend"):
            with self.subTest(cmd=cmd):
                self.assertTrue(pg.is_git_commit(cmd))

    def test_ignores_non_commit_commands(self):
        for cmd in ("git status", "git diff", "echo commit", "npm test",
                    "git log --oneline"):
            with self.subTest(cmd=cmd):
                self.assertFalse(pg.is_git_commit(cmd))


class TestGuardDecisions(unittest.TestCase):
    def test_non_bash_tool_allowed(self):
        code, _ = run_guard({"tool_name": "Read", "tool_input": {}})
        self.assertEqual(code, 0)

    def test_non_commit_bash_allowed(self):
        code, _ = run_guard(bash("git status"))
        self.assertEqual(code, 0)

    def test_no_verify_is_blocked(self):
        code, err = run_guard(bash("git commit --no-verify -m 'x'"))
        self.assertEqual(code, 2)
        self.assertIn("no-verify", err)

    def test_malformed_input_does_not_block(self):
        stdin = io.StringIO("not json")
        with mock.patch.object(sys, "stdin", stdin):
            self.assertEqual(pg.main(), 0)


class TestSecretGating(unittest.TestCase):
    def _fake_scan(self, exit_code):
        tmp = tempfile.NamedTemporaryFile("w", suffix=".py", delete=False)
        tmp.write(f"import sys\nprint('scan output')\nsys.exit({exit_code})\n")
        tmp.close()
        self.addCleanup(os.unlink, tmp.name)
        return Path(tmp.name)

    def test_commit_blocked_when_scan_finds_secrets(self):
        scan = self._fake_scan(1)
        with mock.patch.object(pg, "find_secret_scan", return_value=scan):
            code, err = run_guard(bash("git commit -m 'add config'"))
        self.assertEqual(code, 2)
        self.assertIn("BLOCKED", err)

    def test_commit_allowed_when_scan_clean(self):
        scan = self._fake_scan(0)
        with mock.patch.object(pg, "find_secret_scan", return_value=scan):
            code, _ = run_guard(bash("git commit -m 'add config'"))
        self.assertEqual(code, 0)

    def test_commit_blocked_when_scan_missing(self):
        with mock.patch.object(pg, "find_secret_scan", return_value=None):
            code, err = run_guard(bash("git commit -m 'x'"))
        self.assertEqual(code, 2)
        self.assertIn("not found", err)

    def test_commit_blocked_when_scan_cannot_run(self):
        scan = self._fake_scan(2)
        with mock.patch.object(pg, "find_secret_scan", return_value=scan):
            code, err = run_guard(bash("git commit -m 'x'"))
        self.assertEqual(code, 2)
        self.assertIn("could not run", err)

    def test_scan_runs_in_resolved_directory(self):
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp, "repo")
            repo.mkdir()
            scan = self._fake_scan(0)
            calls = []
            real = pg.scan

            def spy(scanner, cwd, extra_env):
                calls.append(cwd)
                return real(scanner, cwd, extra_env)

            with mock.patch.object(pg, "find_secret_scan", return_value=scan), \
                    mock.patch.object(pg, "scan", side_effect=spy):
                for cmd in (f"git -C {repo} commit -m x",
                            f"cd {tmp} && cd repo && git commit -m x"):
                    calls.clear()
                    with self.subTest(cmd=cmd):
                        code, _ = run_guard(bash(cmd))
                        self.assertEqual(code, 0)
                        self.assertEqual(calls, [str(repo)])


class TestStagedSecretEndToEnd(unittest.TestCase):
    """Real secret_scan.py against a temporary repository."""

    def setUp(self):
        if shutil.which("git") is None:
            self.skipTest("git not available")
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.repo = self.tmp.name
        self.git("init", "-q")

    def git(self, *args):
        subprocess.run(["git", "-C", self.repo, *args], check=True,
                       capture_output=True)

    def guard(self, command):
        payload = dict(bash(command), cwd=self.repo)
        with mock.patch.object(pg, "find_secret_scan",
                               return_value=CLAUDE_SCRIPTS / "secret_scan.py"):
            return run_guard(payload)

    def test_staged_secret_blocks_and_clean_commit_allowed(self):
        Path(self.repo, "a.txt").write_text("hello\n", encoding="utf-8")
        self.git("add", "a.txt")
        self.assertEqual(self.guard("git commit -m clean")[0], 0)
        key = "AKIA" + "Q" * 4 + "7" * 12  # AWS-key shaped, built at runtime
        Path(self.repo, "s.txt").write_text(f"k = {key}\n", encoding="utf-8")
        self.git("add", "s.txt")
        code, err = self.guard("git commit -m add")
        self.assertEqual(code, 2)
        self.assertIn("potential secrets", err)


class TestBypassForms(unittest.TestCase):
    """Commands that would dodge the pre-command scan must be blocked."""

    def assertBlocked(self, cmd, needle):
        with mock.patch.object(pg, "find_secret_scan", return_value=None):
            code, err = run_guard(bash(cmd))
        self.assertEqual(code, 2, cmd)
        self.assertIn(needle, err, cmd)

    def test_staging_in_same_command_blocked(self):
        for cmd in ("git add s.txt && git commit -m x",
                    "git rm old; git commit -m x",
                    "git add s.txt\ngit commit -m x",
                    "git commit -a -m x",
                    "git commit -am x",
                    "git commit --all -m x",
                    "git commit -m x s.txt",
                    "git commit -m x -- s.txt",
                    "git commit -i -m x s.txt",
                    "git commit --patch",
                    "bash -c 'git add s && git commit -m x'"):
            with self.subTest(cmd=cmd):
                self.assertBlocked(cmd, "stage with a separate command")

    def test_no_verify_forms_blocked(self):
        for cmd in ("git commit -anm x", "git commit -n -m x",
                    "git commit --no-veri -m x",
                    "git merge --no-verify topic"):
            with self.subTest(cmd=cmd):
                self.assertBlocked(cmd, "no-verify")

    def test_hooks_path_override_blocked(self):
        self.assertBlocked("git -c core.hooksPath=/dev/null commit -m x",
                           "core.hooksPath")

    def test_indirect_git_blocked(self):
        for cmd in ("git -c alias.c=commit c -m x",
                    "G=git; $G commit -m x",
                    "$(echo git) commit -m x",
                    "git ci -m 'commit it'",
                    "sudo git commit -m x"):
            with self.subTest(cmd=cmd):
                self.assertBlocked(cmd, "run a plain")

    def test_other_commit_creating_subcommands_detected(self):
        for cmd in ("git merge topic", "git cherry-pick abc123",
                    "git revert HEAD", "git am x.patch",
                    "command git commit -m x", "FOO=1 git commit -m x",
                    "sh -c 'git commit -m x'"):
            with self.subTest(cmd=cmd):
                self.assertTrue(pg.is_git_commit(cmd))

    def test_harmless_lookalikes_allowed(self):
        scan = Path(__file__)  # never reached: nothing here commits
        for cmd in ("git log -n 3 && git status",
                    "git log --grep commit -n 2",
                    "echo 'git commit -a'"):
            with self.subTest(cmd=cmd), \
                    mock.patch.object(pg, "find_secret_scan", return_value=scan):
                self.assertEqual(run_guard(bash(cmd))[0], 0)

    def test_flags_inside_message_or_elsewhere_not_blocked(self):
        tmp = tempfile.NamedTemporaryFile("w", suffix=".py", delete=False)
        tmp.write("import sys\nsys.exit(0)\n")
        tmp.close()
        self.addCleanup(os.unlink, tmp.name)
        for cmd in ("git log -n 3 && git commit -m x",
                    "git commit -m 'skip --no-verify -n -a here'",
                    "git commit -m \"$(cat <<'EOF'\nmsg: don't use -a\nEOF\n)\"",
                    "git commit --amend --no-edit 2>&1 | tail -3"):
            with self.subTest(cmd=cmd), mock.patch.object(
                    pg, "find_secret_scan", return_value=Path(tmp.name)):
                code, err = run_guard(bash(cmd))
                self.assertEqual(code, 0, err)


class TestGitHook(unittest.TestCase):
    """hooks/pre-commit must fail closed when the scan cannot run."""

    HOOK = CLAUDE_SCRIPTS / "hooks" / "pre-commit"

    def run_hook(self, scan_body, script_rel="scripts/secret_scan.py"):
        """Initialize a temporary repo, install a stub scanner if given, and run the hook."""
        if shutil.which("git") is None:
            self.skipTest("git not available")
        with tempfile.TemporaryDirectory() as repo:
            subprocess.run(["git", "init", "-q", repo], check=True)
            if scan_body is not None:
                target = Path(repo, script_rel)
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_text(scan_body, encoding="utf-8")
            return subprocess.run(["sh", str(self.HOOK)], cwd=repo, text=True,
                                  capture_output=True)

    def test_clean_scan_allows(self):
        self.assertEqual(self.run_hook("import sys; sys.exit(0)").returncode, 0)

    def test_scan_error_blocks(self):
        res = self.run_hook("import sys; sys.exit(2)")
        self.assertEqual(res.returncode, 1)
        self.assertIn("could not run", res.stdout)

    def test_missing_scanner_blocks(self):
        res = self.run_hook(None)
        self.assertEqual(res.returncode, 1)
        self.assertIn("--no-verify", res.stdout)

    def test_finds_and_runs_agents_secret_scan(self):
        """Verify the pre-commit hook finds and runs .agents/scripts/secret_scan.py."""
        allow = self.run_hook(
            "import sys; print('agents-ran', sys.argv[1:]); sys.exit(0)",
            script_rel=".agents/scripts/secret_scan.py",
        )
        self.assertEqual(allow.returncode, 0)
        self.assertIn("agents-ran ['--staged']", allow.stdout)

        block = self.run_hook(
            "import sys; sys.exit(1)",
            script_rel=".agents/scripts/secret_scan.py",
        )
        self.assertEqual(block.returncode, 1)
        self.assertIn("potential secrets", block.stdout)


class TestSettingsTemplate(unittest.TestCase):
    def test_settings_json_wires_the_guard(self):
        settings = json.loads(
            (CLAUDE_SETTINGS / "settings.json").read_text(encoding="utf-8")
        )
        hooks = settings["hooks"]["PreToolUse"]
        bash_hooks = [h for h in hooks if h.get("matcher") == "Bash"]
        self.assertTrue(bash_hooks, "no PreToolUse matcher for Bash")
        commands = [h["command"] for entry in bash_hooks for h in entry["hooks"]]
        self.assertTrue(any("precommit_guard.py" in c for c in commands))
        # permission sanity: commits must not be silently allowed
        ask = " ".join(settings["permissions"]["ask"])
        deny = " ".join(settings["permissions"]["deny"])
        self.assertIn("git commit", ask)
        self.assertIn("git push --force", deny)


if __name__ == "__main__":
    unittest.main()

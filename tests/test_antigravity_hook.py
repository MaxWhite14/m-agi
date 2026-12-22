"""Tests for Antigravity PreToolUse hook (precommit_guard.py and hooks.example.json)."""
import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from helpers import KIT_ROOT, load_module

HOOK_DIR = KIT_ROOT / "adapters" / "antigravity" / "hooks_folder"
GUARD_PATH = HOOK_DIR / "precommit_guard.py"
CONFIG_PATH = HOOK_DIR / "hooks.example.json"
guard = load_module(GUARD_PATH, "antigravity_precommit_guard")


def _run_hook(payload):
    """Run guard.main() with JSON payload on stdin and return (code, parsed_stdout)."""
    stdin = io.StringIO(json.dumps(payload) if isinstance(payload, dict) else payload)
    stdout = io.StringIO()
    with mock.patch.object(sys, "stdin", stdin), contextlib.redirect_stdout(stdout):
        code = guard.main()
    raw = stdout.getvalue()
    data = json.loads(raw)
    return code, data


def _payload(command, tool_name="run_command", cwd="/tmp"):
    """Build an Antigravity PreToolUse hook stdin payload."""
    return {
        "toolCall": {"name": tool_name, "args": {"CommandLine": command}},
        "cwd": cwd,
        "workspacePaths": [cwd],
    }


def _fake_scanner(testcase, exit_code):
    """Create a temporary secret_scan.py stub returning exit_code."""
    tmp = tempfile.NamedTemporaryFile("w", suffix=".py", delete=False)
    tmp.write(f"import sys\nprint('scan output')\nsys.exit({exit_code})\n")
    tmp.close()
    testcase.addCleanup(os.unlink, tmp.name)
    return Path(tmp.name)


class TestAntigravityHookContract(unittest.TestCase):
    """Verify strict Antigravity PreToolUse JSON schema and exit code 0."""

    def test_example_config_schema(self):
        cfg = json.loads(CONFIG_PATH.read_text(encoding="utf-8"))
        self.assertIn("precommit-secret-gate", cfg)
        entries = cfg["precommit-secret-gate"]["PreToolUse"]
        self.assertEqual(entries[0]["matcher"], "run_command")
        hook = entries[0]["hooks"][0]
        self.assertEqual(hook["type"], "command")
        self.assertIn("precommit_guard.py", hook["command"])

    def test_no_forbidden_imports_or_eval_exec(self):
        text = GUARD_PATH.read_text(encoding="utf-8")
        for forbidden in ("urllib", "socket", "http", "requests", "os.system",
                          "eval(", "exec(", "popen", "__import__"):
            with self.subTest(forbidden=forbidden):
                self.assertNotIn(forbidden, text)

    def test_non_run_command_allowed(self):
        code, data = _run_hook(_payload("git commit --no-verify", tool_name="read_file"))
        self.assertEqual(code, 0)
        self.assertEqual(data, {"decision": "allow"})

    def test_normal_commands_allowed(self):
        for cmd in ("ls -la", "git status", "git diff HEAD"):
            with self.subTest(cmd=cmd):
                code, data = _run_hook(_payload(cmd))
                self.assertEqual(code, 0)
                self.assertEqual(data, {"decision": "allow"})

    def test_bypasses_and_inline_staging_denied(self):
        blocked = (
            "git commit --no-verify -m x",
            "git commit -n -m x",
            "git add . && git commit -m x",
            "git -c core.hooksPath=/tmp commit -m x",
        )
        for cmd in blocked:
            with self.subTest(cmd=cmd):
                code, data = _run_hook(_payload(cmd))
                self.assertEqual(code, 0)
                self.assertEqual(set(data.keys()), {"decision", "reason"})
                self.assertEqual(data["decision"], "deny")
                self.assertTrue(data["reason"])

    def test_clean_staged_commit_allowed_when_scan_passes(self):
        scan = _fake_scanner(self, 0)
        with mock.patch.object(guard, "find_secret_scan", return_value=scan):
            code, data = _run_hook(_payload("git commit -m ok"))
        self.assertEqual(code, 0)
        self.assertEqual(data, {"decision": "allow"})

    def test_staged_secret_denied_when_scan_fails(self):
        scan = _fake_scanner(self, 1)
        with mock.patch.object(guard, "find_secret_scan", return_value=scan):
            code, data = _run_hook(_payload("git commit -m ok"))
        self.assertEqual(code, 0)
        self.assertEqual(set(data.keys()), {"decision", "reason"})
        self.assertEqual(data["decision"], "deny")
        self.assertIn("secrets", data["reason"])

    def test_malformed_json_allows_cleanly(self):
        code, data = _run_hook("{bad json")
        self.assertEqual(code, 0)
        self.assertEqual(data, {"decision": "allow"})


if __name__ == "__main__":
    unittest.main()

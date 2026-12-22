"""Regression tests for run.py --print-config without the OpenCode binary.

The 2026-12-06 audit (P1) found that `--print-config` failed with exit 2 when
`opencode` was missing from PATH, although the generated configuration is a pure
print and the workflow README prescribes it for creating `opencode.json`.
"""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

KIT_ROOT = Path(__file__).resolve().parent.parent
RUN_PY = KIT_ROOT / "adapters" / "opencode" / "run.py"
EXPECTED_AGENTS = (
    "astra-planner", "sol-planner", "glm-planner", "gemini-planner",
    "glm-coordinator", "flash-scout", "flash-developer", "flash-checker",
)


class PrintConfigWithoutOpenCode(unittest.TestCase):
    """Run run.py in a subprocess whose PATH points to an empty directory."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.empty_path = tmp.name  # a PATH entry that contains no opencode binary
        self.env = {**os.environ, "PATH": self.empty_path}
        # The workflow refuses to run with this variable set; the PATH regression
        # must not depend on the ambient value.
        self.env.pop("OPENCODE_CONFIG_CONTENT", None)

    def run_tool(self, *args):
        return subprocess.run(
            [sys.executable, "-B", str(RUN_PY), *args],
            capture_output=True, text=True, env=self.env, timeout=60,
        )

    def test_print_config_exits_zero_with_valid_json_without_opencode(self):
        result = self.run_tool("--dir", tempfile.gettempdir(), "--print-config")
        self.assertEqual(result.returncode, 0, result.stderr)
        config = json.loads(result.stdout)  # stdout must be one valid JSON document
        for name in EXPECTED_AGENTS:
            self.assertIn(name, config["agents"])

    def test_print_config_without_opencode_assumes_v2_schema_with_marker(self):
        result = self.run_tool("--dir", tempfile.gettempdir(), "--print-config")
        self.assertEqual(result.returncode, 0, result.stderr)
        config = json.loads(result.stdout)
        self.assertEqual(config["default_agent"], "astra-planner")
        self.assertEqual(config["share"], "disabled")
        self.assertEqual(config["experimental"]["subagent_depth"], 2)
        self.assertEqual(sorted(config["agents"]), sorted(EXPECTED_AGENTS))
        self.assertIn("OpenCode is missing from PATH", result.stderr)

    def test_real_run_without_opencode_fails_cleanly(self):
        result = self.run_tool("--dir", tempfile.gettempdir())
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("OpenCode is missing from PATH", result.stderr)
        self.assertEqual(result.stdout, "")


class GeneratedConfig(unittest.TestCase):
    """The generated configuration carries the documented roles, models and rights."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.env = {**os.environ, "PATH": tmp.name}
        self.env.pop("OPENCODE_CONFIG_CONTENT", None)

    def config(self, *args):
        result = subprocess.run(
            [sys.executable, "-B", str(RUN_PY), "--dir", tempfile.gettempdir(),
             "--print-config", *args],
            capture_output=True, text=True, env=self.env, timeout=60,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        return json.loads(result.stdout)

    def test_default_models_are_assigned_to_their_roles(self):
        agents = self.config()["agents"]
        self.assertEqual(agents["astra-planner"]["model"], "openai/gpt-6.2-astra")
        self.assertEqual(agents["sol-planner"]["model"], "openai/gpt-6.2-sol")
        self.assertEqual(agents["glm-planner"]["model"], "zai-coding-plan/glm-5.4")
        self.assertEqual(agents["gemini-planner"]["model"], "google/gemini-4-neon")
        for worker in ("flash-scout", "flash-developer", "flash-checker"):
            self.assertEqual(agents[worker]["model"], "zai-coding-plan/glm-5.3-flash")

    def test_entry_selects_the_default_agent(self):
        self.assertEqual(self.config("--entry", "astra")["default_agent"], "astra-planner")
        self.assertEqual(self.config("--entry", "sol")["default_agent"], "sol-planner")
        self.assertEqual(self.config("--entry", "glm")["default_agent"], "glm-planner")
        self.assertEqual(self.config("--entry", "gemini")["default_agent"], "gemini-planner")

    def test_preset_keeps_each_planner_on_its_own_provider(self):
        agents = self.config("--provider", "gemini")["agents"]
        self.assertEqual(agents["glm-planner"]["model"], "zai-coding-plan/glm-5.4")
        self.assertEqual(agents["sol-planner"]["model"], "google/gemini-4-carbon")
        self.assertEqual(agents["gemini-planner"]["model"], "google/gemini-4-neon")
        self.assertEqual(agents["glm-coordinator"]["model"], "zai-coding-plan/glm-5.4")
        for worker in ("flash-scout", "flash-developer", "flash-checker"):
            self.assertEqual(agents[worker]["model"], "google/gemini-4-hydrogen")

    def test_model_flags_override_the_defaults(self):
        agents = self.config(
            "--astra-model", "openai/custom-astra",
            "--sol-model", "openai/custom-sol",
            "--glm-model", "zai-coding-plan/custom-glm",
            "--gemini-model", "google/custom-gemini",
            "--flash-model", "zai-coding-plan/custom-flash",
        )["agents"]
        self.assertEqual(agents["astra-planner"]["model"], "openai/custom-astra")
        self.assertEqual(agents["sol-planner"]["model"], "openai/custom-sol")
        self.assertEqual(agents["glm-planner"]["model"], "zai-coding-plan/custom-glm")
        self.assertEqual(agents["gemini-planner"]["model"], "google/custom-gemini")
        self.assertEqual(agents["flash-scout"]["model"], "zai-coding-plan/custom-flash")

    def test_model_identifiers_must_use_provider_slash_model_syntax(self):
        result = subprocess.run(
            [sys.executable, "-B", str(RUN_PY), "--dir", tempfile.gettempdir(),
             "--print-config", "--flash-model", "no-slash-here"],
            capture_output=True, text=True, env=self.env, timeout=60,
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("provider/model syntax", result.stderr)


class AccessPolicy(unittest.TestCase):
    """Workers lose destructive shell and direct git; planners keep a prompt for them."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.env = {**os.environ, "PATH": tmp.name}
        self.env.pop("OPENCODE_CONFIG_CONTENT", None)
        result = subprocess.run(
            [sys.executable, "-B", str(RUN_PY), "--dir", tempfile.gettempdir(),
             "--print-config"],
            capture_output=True, text=True, env=self.env, timeout=60,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.agents = json.loads(result.stdout)["agents"]

    def rules(self, agent, action):
        return {r["resource"]: r["effect"]
                for r in self.agents[agent]["permissions"] if r["action"] == action}

    def test_workers_are_denied_direct_git(self):
        for worker in ("flash-developer", "flash-checker", "glm-coordinator"):
            shell = self.rules(worker, "shell")
            self.assertEqual(shell.get("git"), "deny", worker)
            self.assertEqual(shell.get("git *"), "deny", worker)

    def test_workers_are_denied_destructive_commands_without_a_prompt(self):
        for worker in ("flash-developer", "flash-checker", "glm-coordinator"):
            shell = self.rules(worker, "shell")
            self.assertEqual(shell.get("rm *"), "deny", worker)
            self.assertEqual(shell.get("git reset *--hard*"), "deny", worker)
            self.assertEqual(shell.get("git push *"), "deny", worker)
            self.assertEqual(shell.get("git commit *--no-verify*"), "deny", worker)
            self.assertEqual(shell.get("git *-c *core.hooksPath*"), "deny", worker)

    def test_planners_ask_before_destructive_commands(self):
        for planner in ("astra-planner", "sol-planner", "glm-planner", "gemini-planner"):
            shell = self.rules(planner, "shell")
            self.assertEqual(shell.get("rm *"), "ask", planner)
            self.assertEqual(shell.get("git push *"), "ask", planner)
            self.assertEqual(shell.get("sudo *"), "ask", planner)
            self.assertEqual(shell.get("git commit *--no-verify*"), "ask", planner)
            self.assertEqual(shell.get("git *-c *core.hooksPath*"), "ask", planner)

    def test_env_files_are_never_writable_for_any_role(self):
        for name, role in self.agents.items():
            edit = {r["resource"]: r["effect"]
                    for r in role["permissions"] if r["action"] == "edit"}
            # flash-scout and flash-checker edit nothing at all, so they need no per-path entries.
            if edit.get("*") == "deny":
                continue
            self.assertEqual(edit.get("**/.env"), "deny", name)
            self.assertEqual(edit.get("*.env"), "deny", name)
            self.assertEqual(edit.get(".git"), "deny", name)

    def test_env_files_are_never_readable_for_any_role(self):
        for name, role in self.agents.items():
            read = {r["resource"]: r["effect"]
                    for r in role["permissions"] if r["action"] == "read"}
            self.assertEqual(read.get("**/.env"), "deny", name)
            self.assertEqual(read.get("**/.git/**"), "deny", name)

    def test_scout_cannot_edit_files(self):
        edit = {r["resource"]: r["effect"]
                for r in self.agents["flash-scout"]["permissions"] if r["action"] == "edit"}
        self.assertEqual(edit.get("*"), "deny")

    def test_checker_cannot_edit_files(self):
        """Verify flash-checker is read-only (edit: {'*': 'deny'})."""
        edit = {r["resource"]: r["effect"]
                for r in self.agents["flash-checker"]["permissions"] if r["action"] == "edit"}
        self.assertEqual(edit, {"*": "deny"})

    def test_subagent_depth_and_share_match_the_documented_contract(self):
        result = subprocess.run(
            [sys.executable, "-B", str(RUN_PY), "--dir", tempfile.gettempdir(),
             "--print-config"],
            capture_output=True, text=True, env=self.env, timeout=60,
        )
        config = json.loads(result.stdout)
        self.assertEqual(config["experimental"]["subagent_depth"], 2)
        self.assertEqual(config["share"], "disabled")


class DebugAgentAndBadPaths(unittest.TestCase):
    """--debug-agent is offered for every role; a bad --dir is refused."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.env = {**os.environ, "PATH": tmp.name}
        self.env.pop("OPENCODE_CONFIG_CONTENT", None)

    def run_tool(self, *args):
        return subprocess.run(
            [sys.executable, "-B", str(RUN_PY), *args],
            capture_output=True, text=True, env=self.env, timeout=60,
        )

    def test_debug_agent_accepts_every_role_name(self):
        for name in EXPECTED_AGENTS:
            with self.subTest(agent=name):
                result = self.run_tool("--dir", tempfile.gettempdir(),
                                       "--debug-agent", name)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertIn("OpenCode is missing from PATH", result.stderr)

    def test_debug_agent_rejects_an_unknown_role(self):
        result = self.run_tool("--dir", tempfile.gettempdir(),
                               "--debug-agent", "not-a-role")
        self.assertEqual(result.returncode, 2)
        self.assertIn("invalid choice", result.stderr)

    def test_missing_directory_is_refused_before_launch(self):
        result = self.run_tool("--dir", "/nonexistent-path-for-test")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, "")


class ContextLimit(unittest.TestCase):
    """Context ceilings apply across every eligible role and reject unsafe values."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.env = {**os.environ, "PATH": tmp.name}
        self.env.pop("OPENCODE_CONFIG_CONTENT", None)

    def run_tool(self, *args):
        return subprocess.run(
            [sys.executable, "-B", str(RUN_PY), "--dir", tempfile.gettempdir(),
             "--print-config", *args],
            capture_output=True, text=True, env=self.env, timeout=60,
        )

    def test_default_caps_both_glm_and_gemini_eligible_models(self):
        result = self.run_tool()
        self.assertEqual(result.returncode, 0, result.stderr)
        providers = json.loads(result.stdout)["providers"]
        expected = {"limit": {"context": 200_000, "output": 100_000}}
        self.assertEqual(providers["zai-coding-plan"]["models"]["glm-5.4"], expected)
        self.assertEqual(providers["google"]["models"]["gemini-4-neon"], expected)

    def test_gemini_preset_caps_all_four_eligible_models(self):
        result = self.run_tool("--provider", "gemini")
        self.assertEqual(result.returncode, 0, result.stderr)
        providers = json.loads(result.stdout)["providers"]
        expected = {"limit": {"context": 200_000, "output": 100_000}}
        self.assertEqual(providers["zai-coding-plan"]["models"]["glm-5.4"], expected)
        for model_id in ("gemini-4-neon", "gemini-4-carbon", "gemini-4-hydrogen"):
            self.assertEqual(providers["google"]["models"][model_id], expected, model_id)

    def test_custom_context_limit_caps_output_at_max_output_limit(self):
        result = self.run_tool("--context-limit", "300000")
        self.assertEqual(result.returncode, 0, result.stderr)
        providers = json.loads(result.stdout)["providers"]
        expected = {"limit": {"context": 300_000, "output": 131_072}}
        self.assertEqual(providers["zai-coding-plan"]["models"]["glm-5.4"], expected)
        self.assertEqual(providers["google"]["models"]["gemini-4-neon"], expected)

    def test_context_limit_below_minimum_exits_two(self):
        result = self.run_tool("--context-limit", "1000")
        self.assertEqual(result.returncode, 2)
        self.assertIn("--context-limit", result.stderr)
        self.assertEqual(result.stdout, "")

    def test_ineligible_models_are_omitted_from_providers(self):
        result = self.run_tool(
            "--glm-model", "zai-coding-plan/small-model",
            "--gemini-model", "google/small-gemini",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        config = json.loads(result.stdout)
        self.assertNotIn("providers", config)


if __name__ == "__main__":
    unittest.main()

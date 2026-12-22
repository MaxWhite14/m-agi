"""Verify that a single copied kit installs usable common files without its source tree."""
import shutil
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from helpers import KIT_ROOT, load_module

syncer = load_module(KIT_ROOT / "scripts" / "sync_kit.py", "portable_sync")


class PortableKits(unittest.TestCase):
    def test_each_standalone_kit_has_working_runner_and_instruction_targets(self):
        for name in syncer.ADAPTERS.values():
            with self.subTest(kit=name), tempfile.TemporaryDirectory() as tmp:
                project = Path(tmp)
                source = KIT_ROOT / name
                shutil.copytree(source / "common", project / ".agent-workflow")
                shutil.copy(source / "DEFINITION_OF_DONE.md", project)
                self.assertTrue((project / ".agent-workflow/WORKFLOW.md").is_file())
                self.assertTrue((project / ".agent-workflow/QUALITY.md").is_file())
                self.assertTrue((project / ".agent-workflow/INSTALL.md").is_file())
                runner = project / ".agent-workflow/scripts/run_checks.py"
                # A freshly installed but unconfigured project must fail, not pass.
                result = subprocess.run([sys.executable, str(runner)], cwd=project,
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 2)
                self.assertIn("Invalid project checks", result.stderr)

                # Once configured, the relocated runner needs only its target project.
                (project / ".agent-workflow/checks.json").write_text(json.dumps({
                    "checks": [{"id": "smoke", "command": [sys.executable, "-c",
                        "from pathlib import Path; "
                        "assert Path('.agent-workflow/WORKFLOW.md').is_file(); "
                        "print('relocated project checked')"], "cwd": "."}]
                }))
                result = subprocess.run([sys.executable, str(runner)], cwd=project,
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("relocated project checked", result.stdout)

    def test_check_mode_reports_drift_without_repairing_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            shutil.copytree(KIT_ROOT / "shared", root / "shared")
            shutil.copytree(KIT_ROOT / "scripts/security",
                            root / "scripts/security")
            syncer.sync(root, check=False)
            target = root / "adapters/codex/AGENTS.md"
            target.write_text("local change\n")
            self.assertIn("adapters/codex/AGENTS.md", syncer.sync(root, check=True))
            self.assertEqual(target.read_text(), "local change\n")
            syncer.sync(root, check=False)
            self.assertEqual(syncer.sync(root, check=True), [])


class SyncGeneration(unittest.TestCase):
    """Generation, exclusion and orphan pruning on a minimal temporary source tree."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        shutil.copytree(KIT_ROOT / "shared", self.root / "shared",
                        ignore=shutil.ignore_patterns("__pycache__", ".DS_Store"))
        shutil.copytree(KIT_ROOT / "scripts/security",
                        self.root / "scripts/security",
                        ignore=shutil.ignore_patterns("__pycache__"))
        self.skill = sorted(p.name for p in (self.root / "shared/skills_folder").iterdir() if p.is_dir())[0]

    def tearDown(self):
        self.tmp.cleanup()

    def test_check_mode_creates_nothing(self):
        before = sorted(self.root.rglob("*"))
        self.assertIn("docs/INSTALL.md", syncer.sync(self.root, check=True))
        self.assertEqual(sorted(self.root.rglob("*")), before)

    def test_generates_root_install_and_codex_openai_yaml(self):
        syncer.sync(self.root, check=False)
        self.assertEqual((self.root / "docs/INSTALL.md").read_bytes(),
                         (self.root / "shared/INSTALL.md").read_bytes())
        yaml = self.root / "adapters/codex/skills_folder" / self.skill / "agents/openai.yaml"
        self.assertIn("allow_implicit_invocation: true", yaml.read_text())
        self.assertFalse((self.root / "adapters/claude_code/skills_folder" / self.skill / "agents").exists())

    def test_codex_openai_yaml_respects_disable_model_invocation(self):
        disabled = self.root / "shared/skills_folder/explicit-only"
        disabled.mkdir(parents=True)
        (disabled / "SKILL.md").write_text(
            "---\n"
            "name: explicit-only\n"
            'description: "Explicit only test skill."\n'
            "disable-model-invocation: true\n"
            "---\n\n"
            "## Procedure\n1. Run only when asked.\n",
            encoding="utf-8",
        )
        implicit = self.root / "shared/skills_folder/auto-skill"
        implicit.mkdir(parents=True)
        (implicit / "SKILL.md").write_text(
            "---\n"
            "name: auto-skill\n"
            'description: "Implicit test skill."\n'
            "---\n\n"
            "## Procedure\n1. Mentions disable-model-invocation: true in body only.\n",
            encoding="utf-8",
        )
        syncer.sync(self.root, check=False)
        disabled_yaml = (self.root / "adapters/codex/skills_folder/explicit-only/agents/openai.yaml").read_text()
        implicit_yaml = (self.root / "adapters/codex/skills_folder/auto-skill/agents/openai.yaml").read_text()
        self.assertEqual(disabled_yaml, "policy:\n  allow_implicit_invocation: false\n")
        self.assertEqual(implicit_yaml, "policy:\n  allow_implicit_invocation: true\n")
        grill_yaml = (self.root / "adapters/codex/skills_folder/grill-me/agents/openai.yaml").read_text()
        handoff_yaml = (self.root / "adapters/codex/skills_folder/handoff/agents/openai.yaml").read_text()
        self.assertEqual(grill_yaml, "policy:\n  allow_implicit_invocation: true\n")
        self.assertEqual(handoff_yaml, "policy:\n  allow_implicit_invocation: true\n")

    def test_generates_zcode_instruction_readme_and_scripts(self):
        syncer.sync(self.root, check=False)
        base = self.root / "adapters/glm"
        agents = (base / "AGENTS.md").read_text()
        self.assertIn("## Delegation in ZCode", agents)
        self.assertIn("`.zcode/agents/`", agents)
        self.assertNotIn("## Автоматическая делегация в GLM-5.4 из Codex", agents)
        readme = (base / "readme.md").read_text()
        self.assertIn("`skills_folder/` -> `.zcode/skills/`", readme)
        self.assertIn("`scripts_folder/` -> `.zcode/scripts/`", readme)
        self.assertIn("`agents_folder/*.md` (not its `README.md`) into\n`.zcode/agents/`", readme)
        self.assertIn("confirm it with one worker start.\nEvery role is pinned", readme)
        self.assertNotIn("confirm it with one worker start. The\nEvery role", readme)
        antigravity_readme = (self.root / "adapters/antigravity/readme.md").read_text()
        self.assertIn("agents_folder/*.md", antigravity_readme)
        self.assertIn(".agents/agents/<name>/agent.md", antigravity_readme)
        self.assertIn("invoke_subagent", antigravity_readme)
        self.assertIn("hooks_folder/hooks.example.json", antigravity_readme)
        self.assertIn(".agents/hooks.json", antigravity_readme)
        # A running session may keep what it loaded: no promise of a per-turn reload.
        self.assertIn("running session may keep what it loaded", readme)
        self.assertNotIn("when a new turn begins", readme + agents)
        self.assertNotIn("when a new turn begins", (base / "common/SWARM.md").read_text())
        self.assertTrue((base / "scripts_folder/secret_scan.py").is_file())
        self.assertTrue((base / "common/WORKFLOW.md").is_file())
        # The other adapters keep their own instruction text.
        codex_agents = (self.root / "adapters/codex/AGENTS.md").read_text()
        self.assertIn("## Делегирование в GLM", codex_agents)
        self.assertIn("## Delegation by default", codex_agents)
        self.assertNotIn("## Автоматическая делегация в GLM-5.4 из Codex", codex_agents)
        self.assertNotIn("## Delegation in ZCode", codex_agents)

    def test_instructions_carry_plan_first_and_agreement_has_checkpoints(self):
        syncer.sync(self.root, check=False)
        entries = (("adapters/codex", "AGENTS.md"), ("adapters/glm", "AGENTS.md"),
                   ("adapters/antigravity", "AGENTS.md"),
                   ("adapters/claude_code", "CLAUDE.md"),
                   ("adapters/cursor", "rules_folder/00-global.mdc"))
        for tool, entry in entries:
            with self.subTest(tool=tool, entry=entry):
                text = (self.root / tool / entry).read_text()
                self.assertIn("## Plan first", text)
                self.assertIn("for each stage:", text)
                self.assertIn("Plan, approval and autonomous execution", text)
                self.assertIn("execute all stages end-to-end without pausing", text)
                self.assertIn("stop editing\nonce checks pass", text)
                self.assertNotIn("do not act on findings", text)
        workflow_text = (self.root / "adapters/glm/common/WORKFLOW.md").read_text()
        self.assertIn("## Plan, approval and autonomous execution", workflow_text)
        self.assertNotIn("3. Stage summary.", workflow_text)
        self.assertNotIn("without a plan approval round",
                         (self.root / "adapters/glm/skills_folder/task-loop/SKILL.md").read_text())

    def test_skips_editor_and_scratch_files(self):
        scratch = ("x.md.swp", "x.md~", ".#x.md", "x.md.orig", "x.md.rej", ".DS_Store", "x.pyc")
        for name in scratch:
            (self.root / "shared" / name).write_text("junk\n")
        cache = self.root / "scripts/security/__pycache__"
        cache.mkdir(exist_ok=True)
        (cache / "m.pyc").write_bytes(b"\0")
        syncer.sync(self.root, check=False)
        for name in scratch:
            self.assertFalse((self.root / "adapters/codex/common" / name).exists(), name)
        self.assertFalse((self.root / "adapters/codex/scripts_folder/__pycache__").exists())
        # scratch files inside generated trees are neither reported nor deleted
        (self.root / "adapters/cursor/common/y.md.swp").write_text("junk\n")
        self.assertEqual(syncer.sync(self.root, check=True), [])
        self.assertTrue((self.root / "adapters/cursor/common/y.md.swp").exists())

    def test_orphans_reported_in_check_and_pruned_in_write(self):
        syncer.sync(self.root, check=False)
        shutil.rmtree(self.root / "shared/skills_folder" / self.skill)
        stale_script = self.root / "adapters/codex/scripts_folder/old_tool.py"
        stale_script.write_text("pass\n")
        keep = [self.root / "scripts/security/local_tool.py",
                self.root / "adapters/claude_code/agents_folder/role.md",
                self.root / "adapters/claude_code/settings_folder/settings.json",
                self.root / "adapters/cursor/rules_folder/10-old.mdc"]
        for path in keep:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("keep\n")
        report = syncer.sync(self.root, check=True)
        for tool in syncer.ADAPTERS.values():
            self.assertIn(f"{tool}/skills_folder/{self.skill}/SKILL.md (orphan)", report)
        self.assertIn(f"adapters/codex/skills_folder/{self.skill}/agents/openai.yaml (orphan)", report)
        self.assertIn("adapters/codex/scripts_folder/old_tool.py (orphan)", report)
        self.assertTrue(stale_script.exists())
        syncer.sync(self.root, check=False)
        self.assertEqual(syncer.sync(self.root, check=True), [])
        for tool in syncer.ADAPTERS.values():
            self.assertFalse((self.root / tool / "skills_folder" / self.skill).exists())
        self.assertFalse(stale_script.exists())
        for path in keep:
            self.assertTrue(path.exists(), path)

    def test_stray_adapter_root_files_pruned_while_plan_md_preserved(self):
        syncer.sync(self.root, check=False)
        stray = self.root / "adapters/antigravity/GEMINI.md"
        stray.write_text("stale gemini adapter\n")
        plan = self.root / "adapters/claude_code/plan.md"
        plan.write_text("# Historical plan\n")
        report = syncer.sync(self.root, check=True)
        self.assertIn("adapters/antigravity/GEMINI.md (orphan)", report)
        self.assertNotIn("adapters/claude_code/plan.md (orphan)", report)
        self.assertTrue(stray.exists())
        syncer.sync(self.root, check=False)
        self.assertFalse(stray.exists())
        self.assertTrue(plan.exists())
        self.assertEqual(syncer.sync(self.root, check=True), [])

    def test_filters_swarm_host_mechanics_per_adapter(self):
        syncer.sync(self.root, check=False)
        for tool, folder in syncer.SETS.items():
            label = syncer.HOST_LABELS[tool]
            with self.subTest(tool=tool, folder=folder):
                swarm = (self.root / folder / "common/SWARM.md").read_text(encoding="utf-8")
                self.assertIn("## Host mechanics", swarm)
                self.assertIn("## Budget", swarm)
                self.assertIn(f"- {label}:", swarm)
                self.assertIn("- Delegation disabled", swarm)
                for other_tool, other_label in syncer.HOST_LABELS.items():
                    if other_tool != tool:
                        self.assertNotIn(f"- {other_label}:", swarm)

    def test_filter_swarm_for_host_preserves_unmatched_input(self):
        no_section = "# Swarm\n\n## Budget\n- item\n"
        self.assertEqual(syncer.filter_swarm_for_host(no_section, "codex"), no_section)
        self.assertEqual(syncer.filter_swarm_for_host("## Host mechanics\n- Codex: a\n", "unknown"),
                         "## Host mechanics\n- Codex: a\n")
        synthetic = "## Host mechanics\n- Other: x\n- Delegation disabled: y\n\n## Budget\nok\n"
        self.assertEqual(syncer.filter_swarm_for_host(synthetic, "codex"), synthetic)


class SelfInstalledCopy(unittest.TestCase):
    """The kit's own installed copy follows the sources; a plain copy does not."""

    def make_root(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        for name in ("adapters/codex", "adapters/claude_code", "adapters/cursor",
                     "adapters/glm", "adapters/antigravity", "shared", "scripts/security"):
            shutil.copytree(KIT_ROOT / name, root / name,
                            ignore=shutil.ignore_patterns("__pycache__", ".DS_Store"))
        for name in ("VERSION", "README.md", "scripts/sync_kit.py"):
            (root / name).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(KIT_ROOT / name, root / name)
        syncer.sync(root, check=False)
        return root

    def install_self(self, root):
        (root / ".agent-workflow").mkdir()
        (root / ".agents").mkdir()
        for source in (root / "adapters/codex/common").rglob("*"):
            if source.is_file():
                target = root / ".agent-workflow" / source.relative_to(root / "adapters/codex/common")
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(source, target)
        shutil.copytree(root / "adapters/codex/skills_folder", root / ".agents/skills")
        shutil.copy(root / "adapters/codex/AGENTS.md", root / "AGENTS.md")
        with (root / "AGENTS.md").open("a") as handle:
            handle.write("\n## This repository\n\nproject notes\n")

    def test_a_stale_installed_file_is_reported_and_repaired(self):
        root = self.make_root()
        self.install_self(root)
        stale = root / ".agent-workflow/MEMORY.md"
        stale.write_text(stale.read_text() + "\nstale line\n")
        self.assertIn(".agent-workflow/MEMORY.md", syncer.sync(root, check=True))
        syncer.sync(root, check=False)
        self.assertNotIn("stale line", stale.read_text())
        self.assertEqual(syncer.sync(root, check=True), [])

    def test_the_project_section_of_agents_md_survives_regeneration(self):
        root = self.make_root()
        self.install_self(root)
        syncer.sync(root, check=False)
        text = (root / "AGENTS.md").read_text()
        self.assertIn("## This repository", text)
        self.assertIn("project notes", text)
        # and the generated part is still on top of it
        self.assertTrue(text.startswith((root / "adapters/codex/AGENTS.md").read_text()[:200]))

    def test_a_copy_without_an_installation_is_left_alone(self):
        root = self.make_root()
        self.assertEqual(syncer.sync(root, check=True), [])
        self.assertFalse((root / ".agent-workflow").exists())
        self.assertFalse((root / "AGENTS.md").exists())

    def test_single_pass_updates_installed_copy_and_merges_agents_md_on_header_change(self):
        root = self.make_root()
        self.install_self(root)
        old_header = "OLD HEADER\n"
        (root / "adapters/codex/AGENTS.md").write_text(old_header)
        (root / "AGENTS.md").write_text(old_header + "\n## This repository\n\nproject notes\n")
        (root / "shared/MEMORY.md").write_text("# Memory\n\nupdated content\n")
        report = syncer.sync(root, check=True)
        self.assertIn("AGENTS.md", report)
        self.assertIn(".agent-workflow/MEMORY.md", report)
        syncer.sync(root, check=False)
        self.assertEqual(syncer.sync(root, check=True), [])
        self.assertIn("updated content", (root / ".agent-workflow/MEMORY.md").read_text())
        agents_text = (root / "AGENTS.md").read_text()
        self.assertTrue(agents_text.startswith((root / "adapters/codex/AGENTS.md").read_text()))
        self.assertIn("## This repository\n\nproject notes\n", agents_text)


if __name__ == "__main__":
    unittest.main()

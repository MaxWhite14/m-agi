"""Tests for validate_kit.py: passes on the real kit, and actually catches
the failure classes it claims to (stub skills, content drift, parity breaks)."""
import contextlib
import io
import json
import re
import shutil
import tempfile
import unittest
from pathlib import Path

from helpers import KIT_ROOT, load_module

vk = load_module(KIT_ROOT / "scripts" / "validate_kit.py", "validate_kit")
syncer = load_module(KIT_ROOT / "scripts" / "sync_kit.py", "validate_sync")


def run_validator():
    with contextlib.redirect_stdout(io.StringIO()) as out:
        code = vk.main()
    return code, out.getvalue()


class TestRealKitIsConsistent(unittest.TestCase):
    def test_validator_passes_on_the_kit(self):
        code, out = run_validator()
        self.assertEqual(code, 0, f"validator failed on the real kit:\n{out}")
        self.assertIn("OK: kit is consistent", out)


class MutatedKit(unittest.TestCase):
    """Copy the kit to a temp dir, point the validator at it, break things."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        for name in ("adapters/claude_code", "adapters/cursor", "adapters/codex", "adapters/glm",
                     "adapters/antigravity", "adapters/opencode", "shared", "scripts/security", "docs"):
            shutil.copytree(KIT_ROOT / name, self.root / name,
                            ignore=shutil.ignore_patterns(".DS_Store", "__pycache__"))
        for name in ("VERSION", "CHANGELOG.md", "LICENSE", "README.md",
                     "scripts/sync_kit.py", "scripts/validate_kit.py"):
            if (KIT_ROOT / name).exists():
                (self.root / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy(KIT_ROOT / name, self.root / name)
        # Provide minimal fallbacks if parallel changes haven't written these files yet.
        verify_diff = self.root / "scripts/security/verify_diff.py"
        if not verify_diff.is_file():
            verify_diff.write_text(
                '#!/usr/bin/env python3\n"""Minimal fallback verify_diff."""\n',
                encoding="utf-8",
            )
        hooks_dir = self.root / "adapters/antigravity/hooks_folder"
        hooks_dir.mkdir(parents=True, exist_ok=True)
        hooks_json = hooks_dir / "hooks.example.json"
        if not hooks_json.is_file():
            hooks_json.write_text(
                json.dumps({
                    "precommit-secret-gate": {
                        "PreToolUse": [{
                            "matcher": "run_command",
                            "hooks": [{
                                "type": "command",
                                "command": "python3 -B ./hooks/precommit_guard.py",
                                "timeout": 15,
                            }],
                        }],
                    },
                }) + "\n",
                encoding="utf-8",
            )
        guard_py = hooks_dir / "precommit_guard.py"
        if not guard_py.is_file():
            guard_py.write_text(
                '#!/usr/bin/env python3\n"""Minimal fallback precommit_guard."""\nimport subprocess\n',
                encoding="utf-8",
            )
        # Regenerate so mutations are judged against a self-consistent copy;
        # live generated-copy drift is TestRealKitIsConsistent's concern.
        syncer.sync(self.root, check=False)
        self.skills = sorted(p.name for p in (self.root / "shared/skills_folder").iterdir() if p.is_dir())
        # repoint module globals at the copy
        self._saved = (vk.ROOT, vk.SETS)
        vk.ROOT = self.root
        vk.SETS = {
            "claude": self.root / "adapters/claude_code",
            "cursor": self.root / "adapters/cursor",
            "codex": self.root / "adapters/codex",
            "zcode": self.root / "adapters/glm",
            "antigravity": self.root / "adapters/antigravity",
        }

    def tearDown(self):
        vk.ROOT, vk.SETS = self._saved
        self.tmp.cleanup()

    def test_clean_copy_passes(self):
        code, _ = run_validator()
        self.assertEqual(code, 0)

    def test_detects_stub_skill(self):
        sk = vk.SETS["claude"] / "skills_folder" / self.skills[0] / "SKILL.md"
        sk.write_text("---\ndescription: \"x\"\n---\n\n# /debug\n\nshort.\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("stub", out)

    def test_detects_script_content_drift(self):
        target = vk.SETS["cursor"] / "scripts_folder" / "secret_scan.py"
        target.write_text(target.read_text() + "\n# drifted\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("drift", out)

    def test_detects_skill_parity_break(self):
        shutil.rmtree(vk.SETS["cursor"] / "skills_folder" / self.skills[0])
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("missing in cursor", out)

    def test_detects_codex_drift(self):
        target = vk.SETS["codex"] / "AGENTS.md"
        target.write_text(target.read_text() + "\nUnexpected rule\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("drift", out)

    def test_accepts_short_complete_skill(self):
        sk = self.root / "shared/skills_folder/example"
        sk.mkdir()
        (sk / "SKILL.md").write_text('---\nname: example\ndescription: "Example procedure"\n---\n\n## Procedure\nDo the requested operation and verify its result.\n')
        self.assertIn("example", vk.skill_names(self.root / "shared"))
        self.assertFalse(vk.errors)

    def test_detects_missing_swarm_policy(self):
        (self.root / "shared/SWARM.md").unlink()
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("shared/SWARM.md", out)

    def test_detects_agreement_without_swarm_reference(self):
        source = self.root / "shared/WORKFLOW.md"
        source.write_text(source.read_text().replace("SWARM.md", "WORKFLOW.md"))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("swarm policy", out)

    def test_detects_missing_detail_file(self):
        (self.root / "shared/MEMORY.md").unlink()
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("shared/MEMORY.md", out)

    def test_detects_agreement_without_detail_pointer(self):
        source = self.root / "shared/WORKFLOW.md"
        source.write_text(source.read_text().replace("`.agent-workflow/VERIFICATION.md`", "the details"))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("does not point to its details (VERIFICATION.md)", out)

    def test_detects_broken_reference(self):
        source = self.root / "shared/WORKFLOW.md"
        source.write_text(source.read_text() + "\n[required](missing.md)\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("broken local reference", out)

    def test_detects_missing_settings_template(self):
        (vk.SETS["claude"] / "settings_folder" / "settings.json").unlink()
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("settings.json", out)

    def test_detects_readme_drift_twin(self):
        (self.root / "README_FINAL.md").write_text("# twin\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("README_FINAL", out)

    def test_detects_removed_mechanism_reference(self):
        readme = vk.SETS["claude"] / "readme.md"
        readme.write_text(readme.read_text() + "\nsee commands_folder for more\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("commands_folder", out)

    def skill_file(self, index=0):
        return self.root / "shared/skills_folder" / self.skills[index] / "SKILL.md"

    def test_required_files_include_frontend_profile_and_design_template(self):
        self.assertIn("shared/profiles/frontend.md", vk.REQUIRED_FILES)
        self.assertIn("shared/templates/DESIGN.md", vk.REQUIRED_FILES)
        (self.root / "shared/templates/DESIGN.md").unlink()
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("missing kit file: shared/templates/DESIGN.md", out)

    def test_required_files_include_third_party_skills(self):
        self.assertIn("shared/THIRD_PARTY_SKILLS.md", vk.REQUIRED_FILES)
        (self.root / "shared/THIRD_PARTY_SKILLS.md").unlink()
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("missing kit file: shared/THIRD_PARTY_SKILLS.md", out)

    def test_detects_cursor_rule_without_frontmatter(self):
        (vk.SETS["cursor"] / "rules_folder" / "99-bad.mdc").write_text("no frontmatter\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("99-bad.mdc: missing frontmatter", out)

    def role(self, name="scout"):
        """Return the path of a ZCode role file in the copy."""
        return vk.SETS["zcode"] / "agents_folder" / f"{name}.md"

    def test_detects_zcode_role_with_agent_tool(self):
        path = self.role()
        path.write_text(path.read_text().replace("tools: Read,", "tools: Read, Agent,", 1))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("scout.md: tools must be listed and must not include Agent", out)

    def test_detects_zcode_role_with_injected_instructions_or_wrong_name(self):
        text = self.role().read_text()
        self.role().write_text(text.replace("injectAgentsMd: false", "injectAgentsMd: true", 1))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("scout.md: injectAgentsMd must be false", out)
        self.role("other").write_text(text)
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("other.md: name must equal the file name", out)

    def test_zcode_roles_pin_model_and_thought_level_together(self):
        original = self.role().read_text()
        for line in ("model: account:zai-individual-coding-plan/GLM-5.3-Flash\n", "thoughtLevel: high\n"):
            with self.subTest(line=line):
                path = self.role()
                path.write_text(original.replace(line, "", 1))
                code, out = run_validator()
                self.assertEqual(code, 1)
                self.assertIn("scout.md: model and thoughtLevel must both be set", out)
                path.write_text(original)
        with self.subTest(line="model without provider"):
            path = self.role()
            path.write_text(original.replace("account:zai-individual-coding-plan/GLM-5.3-Flash", "glm-5.3-flash", 1))
            code, out = run_validator()
            self.assertEqual(code, 1)
            self.assertIn("scout.md: model must be <provider>/<model-id>", out)
            path.write_text(original)

    def test_detects_missing_zcode_role_and_instruction_drift(self):
        self.role("developer").unlink()
        agents = vk.SETS["zcode"] / "AGENTS.md"
        agents.write_text(agents.read_text() + "local change\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("missing kit file: adapters/glm/agents_folder/developer.md", out)
        self.assertIn("generated content drift: adapters/glm/AGENTS.md", out)

    def test_rejects_folded_description(self):
        path = self.skill_file()
        path.write_text(re.sub(r"^description:.*$", "description: >\n  folded text",
                               path.read_text(), count=1, flags=re.M))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("folded/literal YAML description", out)

    def test_rejects_empty_quoted_description(self):
        path = self.skill_file()
        path.write_text(re.sub(r"^description:.*$", 'description: ""', path.read_text(), count=1, flags=re.M))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("name/description missing or invalid", out)

    def test_rejects_duplicate_description(self):
        first, second = self.skill_file(0), self.skill_file(1)
        line = re.search(r"^description:.*$", first.read_text(), re.M)[0]
        second.write_text(re.sub(r"^description:.*$", lambda _: line, second.read_text(), count=1, flags=re.M))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn(f"duplicate description of {self.skills[0]}", out)

    def test_rejects_overlong_description(self):
        path = self.skill_file()
        # The limit follows the Agent Skills specification (1024), not the old 400.
        path.write_text(re.sub(r"^description:.*$", 'description: "' + "x" * 1025 + '"',
                               path.read_text(), count=1, flags=re.M))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("description longer than 1024", out)

    def test_resolves_backticked_agent_workflow_refs(self):
        source = self.root / "shared/WORKFLOW.md"
        source.write_text(source.read_text() + "\nSee `.agent-workflow/checks.json`, "
                          "`.agent-workflow/kit.json`, `.agent-workflow/opencode/`, "
                          "`.agent-workflow/evals/check_code_map.py` and "
                          "`.agent-workflow/templates/DESIGN.md`.\n")
        syncer.sync(self.root, check=False)
        self.assertEqual(run_validator()[0], 0, run_validator()[1])
        source.write_text(source.read_text() + "\nSee `.agent-workflow/profiles/missing.md`.\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("missing .agent-workflow reference profiles/missing.md", out)

    def test_detects_changelog_version_mismatch(self):
        (self.root / "VERSION").write_text("9.9.9\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("!= VERSION 9.9.9", out)

    def test_detects_stale_readme_title_version(self):
        readme = self.root / "README.md"
        readme.write_text(re.sub(r"^# .*$", "# Kit — v0.1", readme.read_text(), count=1, flags=re.M))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("README.md title version 0.1", out)

    def install_self(self):
        codex = vk.SETS["codex"]
        shutil.copytree(codex / "common", self.root / ".agent-workflow")
        (self.root / ".agent-workflow/checks.json").write_text('{"checks": []}\n')
        shutil.copytree(codex / "skills_folder", self.root / ".agents/skills")
        shutil.copytree(codex / "scripts_folder", self.root / ".codex/scripts")
        shutil.copy(codex / "DEFINITION_OF_DONE.md", self.root)
        (self.root / "AGENTS.md").write_text((codex / "AGENTS.md").read_text() + "\n## This repository\n")

    def test_self_install_in_sync_passes(self):
        self.install_self()
        code, out = run_validator()
        self.assertEqual(code, 0, out)

    def test_detects_installed_copy_drift(self):
        self.install_self()
        workflow = self.root / ".agent-workflow/WORKFLOW.md"
        workflow.write_text(workflow.read_text() + "\nlocal edit\n")
        (self.root / ".agents/skills" / self.skills[0] / "extra.md").write_text("x\n")
        (self.root / "AGENTS.md").write_text("# Other\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        for path in (".agent-workflow/WORKFLOW.md", f".agents/skills/{self.skills[0]}/extra.md", "AGENTS.md"):
            self.assertIn(f"installed copy drift: {path}", out)
        self.assertNotIn("checks.json", out)

    def test_detects_orphan_in_generated_copy(self):
        (vk.SETS["codex"] / "common" / "stale.md").write_text("old\n")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("adapters/codex/common/stale.md (orphan)", out)

    def test_detects_antigravity_coordinator_with_edit_tools_and_missing_role(self):
        coord = vk.SETS["antigravity"] / "agents_folder" / "coordinator.md"
        text = coord.read_text()
        if "edit_file" not in text:
            coord.write_text(text.replace("tools: [", "tools: [edit_file, ", 1))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("coordinator.md: coordinator must not list edit_file or write_file in tools", out)

        scout = vk.SETS["antigravity"] / "agents_folder" / "scout.md"
        scout.unlink()
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("missing scout.md", out)

    def test_detects_missing_opencode_gemini_planner_and_writable_checker(self):
        run_py = self.root / "adapters/opencode/run.py"
        original = run_py.read_text()
        run_py.write_text(original.replace('"gemini-planner"', '"other-planner"'))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("role gemini-planner is not defined", out)

        run_py.write_text(original.replace(
            '"flash-checker": agent("flash-checker", "subagent", flash, read_only=True, shell=WORKER_SHELL)',
            '"flash-checker": agent("flash-checker", "subagent", flash, shell=WORKER_SHELL)',
        ))
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("flash-checker must be configured with read_only=True", out)

    def test_detects_missing_verify_diff_script(self):
        self.assertIn("scripts/security/verify_diff.py", vk.REQUIRED_FILES)
        (vk.SETS["cursor"] / "scripts_folder/verify_diff.py").unlink()
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("cursor: missing verify_diff.py", out)

        (vk.SETS["claude"] / "scripts_folder/verify_diff.py").unlink()
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("claude: missing verify_diff.py", out)

        (self.root / "scripts/security/verify_diff.py").unlink()
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("missing kit file: scripts/security/verify_diff.py", out)

    def test_detects_bad_antigravity_hook_config_or_forbidden_import(self):
        hooks_json = vk.SETS["antigravity"] / "hooks_folder/hooks.example.json"
        original_json = hooks_json.read_text(encoding="utf-8")
        with self.subTest(case="wrong matcher"):
            hooks_json.write_text(original_json.replace('"run_command"', '"read_file"'))
            code, out = run_validator()
            self.assertEqual(code, 1)
            self.assertIn("hooks.example.json: missing PreToolUse run_command hook", out)
            hooks_json.write_text(original_json)

        with self.subTest(case="invalid json"):
            hooks_json.write_text("{not json\n")
            code, out = run_validator()
            self.assertEqual(code, 1)
            self.assertIn("antigravity hooks_folder: cannot read the hook files", out)
            hooks_json.write_text(original_json)

        guard_py = vk.SETS["antigravity"] / "hooks_folder/precommit_guard.py"
        original_guard = guard_py.read_text(encoding="utf-8")
        with self.subTest(case="forbidden import"):
            guard_py.write_text(original_guard + "\nimport urllib.request\n")
            code, out = run_validator()
            self.assertEqual(code, 1)
            self.assertIn("adapters/antigravity/hooks_folder/precommit_guard.py contains urllib", out)
            guard_py.write_text(original_guard)

        with self.subTest(case="missing required hook file"):
            guard_py.unlink()
            code, out = run_validator()
            self.assertEqual(code, 1)
            self.assertIn("missing kit file: adapters/antigravity/hooks_folder/precommit_guard.py", out)

    def _create_sample_pack(self, name="sample", skill_name="sample-skill",
                            description="Sample domain procedure", profile_name="sample.md"):
        pack_dir = self.root / "packs" / name
        (pack_dir / "skills_folder" / skill_name).mkdir(parents=True, exist_ok=True)
        (pack_dir / "profiles").mkdir(parents=True, exist_ok=True)
        (pack_dir / "pack.json").write_text(
            json.dumps({"name": name, "description": "Sample domain pack"}, indent=2) + "\n",
            encoding="utf-8",
        )
        (pack_dir / "profiles" / profile_name).write_text("# Sample profile\n", encoding="utf-8")
        (pack_dir / "skills_folder" / skill_name / "SKILL.md").write_text(
            f'---\nname: {skill_name}\ndescription: "{description}"\n---\n\n'
            f"## Procedure\nRead `.agent-workflow/profiles/{profile_name}` and run checks.\n",
            encoding="utf-8",
        )
        return pack_dir

    def test_valid_pack_passes_and_reports_pack_counts(self):
        self._create_sample_pack()
        code, out = run_validator()
        self.assertEqual(code, 0, out)
        self.assertIn("1 packs (1 skills)", out)

    def test_detects_missing_or_invalid_pack_json(self):
        pack_dir = self._create_sample_pack()
        manifest = pack_dir / "pack.json"
        original = manifest.read_text(encoding="utf-8")

        with self.subTest(case="missing pack.json"):
            manifest.unlink()
            code, out = run_validator()
            self.assertEqual(code, 1)
            self.assertIn("missing pack.json", out)

        with self.subTest(case="invalid json"):
            manifest.write_text("{bad json\n", encoding="utf-8")
            code, out = run_validator()
            self.assertEqual(code, 1)
            self.assertIn("invalid JSON", out)

        with self.subTest(case="wrong name"):
            manifest.write_text(json.dumps({"name": "other", "description": "ok"}) + "\n", encoding="utf-8")
            code, out = run_validator()
            self.assertEqual(code, 1)
            self.assertIn("name must equal 'sample'", out)

        with self.subTest(case="empty description"):
            manifest.write_text(json.dumps({"name": "sample", "description": "   "}) + "\n", encoding="utf-8")
            code, out = run_validator()
            self.assertEqual(code, 1)
            self.assertIn("description must be a non-empty string", out)

        manifest.write_text(original, encoding="utf-8")

    def test_detects_pack_duplicate_skill_name_with_shared(self):
        self._create_sample_pack(skill_name=self.skills[0], description="Unique pack desc")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn(f"skill {self.skills[0]} collides with shared", out)

    def test_detects_pack_duplicate_description_with_shared(self):
        shared_desc_line = re.search(r"^description:[ \t]*(.*)$", self.skill_file(0).read_text(encoding="utf-8"), re.M)[1]
        shared_desc = shared_desc_line.strip().strip('"\'').strip()
        self._create_sample_pack(description=shared_desc)
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn(f"duplicate description of {self.skills[0]}", out)

    def test_detects_pack_profile_collision_with_shared(self):
        self._create_sample_pack(profile_name="frontend.md")
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("profile frontend.md collides with shared", out)

    def test_detects_pack_broken_agent_workflow_ref(self):
        pack_dir = self._create_sample_pack()
        skill = pack_dir / "skills_folder/sample-skill/SKILL.md"
        skill.write_text(
            skill.read_text(encoding="utf-8") + "\nSee `.agent-workflow/profiles/missing.md`.\n",
            encoding="utf-8",
        )
        code, out = run_validator()
        self.assertEqual(code, 1)
        self.assertIn("missing .agent-workflow reference profiles/missing.md", out)


if __name__ == "__main__":
    unittest.main()

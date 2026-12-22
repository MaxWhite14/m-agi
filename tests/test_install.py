"""kit/install.py: idempotent install, conflict detection, dry run and domain packs.

Each test installs into a temporary directory and asserts on the files and the
manifest, not on the installer's internal state.
"""
import contextlib
import importlib.util
import io
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

KIT_ROOT = Path(__file__).resolve().parent.parent
INSTALL = KIT_ROOT / "kit" / "install.py"


def _load_install():
    spec = importlib.util.spec_from_file_location("kit_install", INSTALL)
    mod = importlib.util.module_from_spec(spec)
    sys.modules["kit_install"] = mod
    spec.loader.exec_module(mod)
    return mod


inst = _load_install()


class Install(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.target = Path(tmp.name)

    def run_install(self, *args):
        return subprocess.run(
            [sys.executable, "-B", str(INSTALL), "--target", str(self.target), *args],
            capture_output=True, text=True, timeout=120)

    def manifest(self):
        return json.loads((self.target / ".agent-workflow/kit.json").read_text())

    def test_clean_install_writes_the_adapter_and_a_manifest(self):
        result = self.run_install("--adapter", "codex", "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertGreater(len(report["created"]), 50)
        self.assertEqual(report["conflicts"], [])
        self.assertEqual(report["packs"], [])
        self.assertEqual(self.manifest()["adapter"], "codex")
        self.assertEqual(self.manifest()["packs"], [])
        for relative in ("AGENTS.md", "DEFINITION_OF_DONE.md",
                         ".agent-workflow/WORKFLOW.md", ".agent-workflow/QUALITY.md"):
            self.assertTrue((self.target / relative).is_file(), relative)
        # The count follows the kit: a hardcoded number goes stale the moment a
        # skill is added.
        expected = len([p for p in (KIT_ROOT / "shared" / "skills_folder").iterdir() if p.is_dir()])
        self.assertEqual(len(list((self.target / ".agents/skills").iterdir())), expected)
        self.assertTrue((self.target / ".codex/scripts/secret_scan.py").is_file())

    def test_second_run_of_the_same_version_changes_nothing(self):
        self.run_install("--adapter", "codex")
        before = {p: p.stat().st_mtime_ns for p in self.target.rglob("*") if p.is_file()}
        result = self.run_install("--adapter", "codex", "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(report["created"], [])
        self.assertEqual(report["updated"], [])
        self.assertGreater(report["unchanged"], 50)
        after = {p: p.stat().st_mtime_ns for p in self.target.rglob("*") if p.is_file()}
        # The manifest is the only file a no-op run may rewrite.
        changed = {p for p in before if before[p] != after.get(p)}
        self.assertTrue(changed <= {self.target / ".agent-workflow/kit.json"}, changed)

    def test_a_user_edit_is_a_conflict_and_is_never_overwritten(self):
        self.run_install("--adapter", "codex")
        edited = self.target / "AGENTS.md"
        edited.write_text(edited.read_text() + "\n## This repository\n\nmine\n")
        kept = edited.read_bytes()
        for _ in range(3):  # the conflict must stay a conflict on every later run
            result = self.run_install("--adapter", "codex", "--json")
            self.assertEqual(result.returncode, 1, result.stderr)
            report = json.loads(result.stdout)
            self.assertEqual(report["conflicts"], ["AGENTS.md"])
            self.assertEqual(report["overwritten"], [])
            self.assertEqual(report["backups"], [])
            self.assertEqual(edited.read_bytes(), kept)
        # Everything else is still installed.
        self.assertTrue((self.target / ".agent-workflow/WORKFLOW.md").is_file())
        self.assertFalse((self.target / "AGENTS.md.m-agi-bak").exists())

    def test_overwrite_conflicts_backs_up_overwrites_and_increments_backup_suffix(self):
        self.assertEqual(self.run_install("--adapter", "codex").returncode, 0)
        agents = self.target / "AGENTS.md"
        workflow = self.target / ".agent-workflow/WORKFLOW.md"
        kit_agents = agents.read_bytes()
        kit_workflow = workflow.read_bytes()

        agents.write_bytes(b"# user edit 1\n")
        workflow.write_bytes(b"# workflow edit 1\n")

        first = self.run_install("--adapter", "codex", "--overwrite-conflicts", "--json")
        self.assertEqual(first.returncode, 0, first.stderr)
        report1 = json.loads(first.stdout)
        self.assertEqual(report1["conflicts"], [])
        self.assertEqual(report1["overwritten"], [".agent-workflow/WORKFLOW.md", "AGENTS.md"])
        self.assertEqual(
            report1["backups"],
            [".agent-workflow/WORKFLOW.md.m-agi-bak", "AGENTS.md.m-agi-bak"],
        )
        self.assertEqual(agents.read_bytes(), kit_agents)
        self.assertEqual(workflow.read_bytes(), kit_workflow)
        self.assertEqual((self.target / "AGENTS.md.m-agi-bak").read_bytes(), b"# user edit 1\n")
        self.assertEqual(
            (self.target / ".agent-workflow/WORKFLOW.md.m-agi-bak").read_bytes(),
            b"# workflow edit 1\n",
        )

        # Manifest hash was updated, so a subsequent default run is a clean no-op.
        noop = self.run_install("--adapter", "codex", "--json")
        self.assertEqual(noop.returncode, 0, noop.stderr)
        noop_report = json.loads(noop.stdout)
        self.assertEqual(noop_report["conflicts"], [])
        self.assertEqual(noop_report["overwritten"], [])
        self.assertEqual(noop_report["backups"], [])

        # A second conflict overwrite preserves the existing .m-agi-bak and uses .1.
        agents.write_bytes(b"# user edit 2\n")
        second = self.run_install("--adapter", "codex", "--overwrite-conflicts", "--json")
        self.assertEqual(second.returncode, 0, second.stderr)
        report2 = json.loads(second.stdout)
        self.assertEqual(report2["conflicts"], [])
        self.assertEqual(report2["overwritten"], ["AGENTS.md"])
        self.assertEqual(report2["backups"], ["AGENTS.md.m-agi-bak.1"])
        self.assertEqual(agents.read_bytes(), kit_agents)
        self.assertEqual((self.target / "AGENTS.md.m-agi-bak").read_bytes(), b"# user edit 1\n")
        self.assertEqual((self.target / "AGENTS.md.m-agi-bak.1").read_bytes(), b"# user edit 2\n")

        # A third conflict overwrite increments to .2.
        agents.write_bytes(b"# user edit 3\n")
        third = self.run_install("--adapter", "codex", "--overwrite-conflicts", "--json")
        self.assertEqual(third.returncode, 0, third.stderr)
        report3 = json.loads(third.stdout)
        self.assertEqual(report3["backups"], ["AGENTS.md.m-agi-bak.2"])
        self.assertEqual((self.target / "AGENTS.md.m-agi-bak.2").read_bytes(), b"# user edit 3\n")

    def test_overwrite_conflicts_dry_run_reports_without_writing(self):
        self.assertEqual(self.run_install("--adapter", "codex").returncode, 0)
        agents = self.target / "AGENTS.md"
        agents.write_bytes(b"# dry-run user edit\n")
        before_manifest = self.manifest()

        dry = self.run_install("--adapter", "codex", "--dry-run", "--overwrite-conflicts", "--json")
        self.assertEqual(dry.returncode, 0, dry.stderr)
        report = json.loads(dry.stdout)
        self.assertTrue(report["dry_run"])
        self.assertEqual(report["conflicts"], [])
        self.assertEqual(report["overwritten"], ["AGENTS.md"])
        self.assertEqual(report["backups"], ["AGENTS.md.m-agi-bak"])
        self.assertEqual(agents.read_bytes(), b"# dry-run user edit\n")
        self.assertFalse((self.target / "AGENTS.md.m-agi-bak").exists())
        self.assertEqual(self.manifest(), before_manifest)

    def test_a_file_the_kit_never_installed_is_left_alone(self):
        own = self.target / "DEFINITION_OF_DONE.md"
        own.write_text("project rules\n")
        result = self.run_install("--adapter", "codex", "--json")
        self.assertEqual(result.returncode, 1, result.stderr)
        self.assertIn("DEFINITION_OF_DONE.md", json.loads(result.stdout)["conflicts"])
        self.assertEqual(own.read_text(), "project rules\n")

    def test_dry_run_writes_nothing(self):
        result = self.run_install("--adapter", "codex", "--dry-run", "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(list(self.target.iterdir()), [])
        report = json.loads(result.stdout)
        self.assertGreater(len(report["created"]), 50)
        self.assertTrue(report["dry_run"])

    def test_project_owned_files_are_never_written(self):
        (self.target / ".agent-workflow").mkdir(parents=True)
        (self.target / ".agent-workflow/checks.json").write_text('{"checks": []}\n')
        result = self.run_install("--adapter", "codex", "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["conflicts"], [])
        self.assertEqual((self.target / ".agent-workflow/checks.json").read_text(),
                         '{"checks": []}\n')

    def test_seeded_checks_json_user_edits_are_preserved_without_conflict(self):
        first = self.run_install("--adapter", "codex", "--json")
        self.assertEqual(first.returncode, 0, first.stderr)
        checks = self.target / ".agent-workflow/checks.json"
        custom = '{"checks": [{"id": "custom", "command": ["true"], "cwd": "."}]}\n'
        checks.write_text(custom)
        second = self.run_install("--adapter", "codex", "--json")
        self.assertEqual(second.returncode, 0, second.stderr)
        report = json.loads(second.stdout)
        self.assertEqual(report["conflicts"], [])
        self.assertEqual(report["updated"], [])
        self.assertEqual(checks.read_text(), custom)

    def test_upgrade_prunes_unedited_orphans_and_flags_edited_orphans_as_conflict(self):
        import hashlib
        self.assertEqual(self.run_install("--adapter", "codex").returncode, 0)
        unedited = self.target / ".agent-workflow/obsolete_unedited.md"
        nested = self.target / ".agent-workflow/nested/dir/obsolete_nested.md"
        edited = self.target / ".agent-workflow/obsolete_edited.md"
        unedited.write_text("old unedited\n")
        nested.parent.mkdir(parents=True)
        nested.write_text("old nested\n")
        edited.write_text("user customized content\n")

        manifest_path = self.target / ".agent-workflow/kit.json"
        manifest = json.loads(manifest_path.read_text())
        manifest["files"][".agent-workflow/obsolete_unedited.md"] = hashlib.sha256(b"old unedited\n").hexdigest()
        manifest["files"][".agent-workflow/nested/dir/obsolete_nested.md"] = hashlib.sha256(b"old nested\n").hexdigest()
        manifest["files"][".agent-workflow/obsolete_edited.md"] = hashlib.sha256(b"original kit content\n").hexdigest()
        manifest["files"][".agent-workflow/obsolete_missing.md"] = hashlib.sha256(b"already gone\n").hexdigest()
        manifest_path.write_text(json.dumps(manifest, indent=2) + "\n")

        dry = self.run_install("--adapter", "codex", "--dry-run", "--json")
        self.assertEqual(dry.returncode, 1)
        dry_report = json.loads(dry.stdout)
        self.assertEqual(
            sorted(dry_report["removed"]),
            [".agent-workflow/nested/dir/obsolete_nested.md", ".agent-workflow/obsolete_unedited.md"],
        )
        self.assertTrue(unedited.exists())

        result = self.run_install("--adapter", "codex", "--json")
        self.assertEqual(result.returncode, 1, result.stderr)
        report = json.loads(result.stdout)
        self.assertEqual(
            sorted(report["removed"]),
            [".agent-workflow/nested/dir/obsolete_nested.md", ".agent-workflow/obsolete_unedited.md"],
        )
        self.assertEqual(report["conflicts"], [".agent-workflow/obsolete_edited.md"])
        self.assertFalse(unedited.exists())
        self.assertFalse(nested.exists())
        self.assertFalse((self.target / ".agent-workflow/nested").exists())
        self.assertTrue(edited.is_file())
        self.assertEqual(edited.read_text(), "user customized content\n")

        updated_files = self.manifest()["files"]
        self.assertNotIn(".agent-workflow/obsolete_unedited.md", updated_files)
        self.assertNotIn(".agent-workflow/nested/dir/obsolete_nested.md", updated_files)
        self.assertNotIn(".agent-workflow/obsolete_missing.md", updated_files)
        self.assertIn(".agent-workflow/obsolete_edited.md", updated_files)

    def test_corrupt_or_non_dict_manifest_falls_back_cleanly(self):
        (self.target / ".agent-workflow").mkdir(parents=True)
        (self.target / ".agent-workflow/kit.json").write_text("[]\n")
        result = self.run_install("--adapter", "codex", "--json")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["conflicts"], [])

    def test_every_adapter_installs_its_own_entry_file(self):
        expected = {
            "codex": ("AGENTS.md",),
            "claude": ("CLAUDE.md",),
            "cursor": (".cursor/rules/00-global.mdc",),
            "zcode": ("AGENTS.md",),
            "antigravity": ("AGENTS.md", ".agents/agents/scout/agent.md"),
            "opencode": (".agent-workflow/opencode/run.py", ".agent-workflow/WORKFLOW.md"),
        }
        for adapter, paths in expected.items():
            with self.subTest(adapter=adapter), tempfile.TemporaryDirectory() as tmp:
                result = subprocess.run(
                    [sys.executable, "-B", str(INSTALL), "--target", tmp,
                     "--adapter", adapter], capture_output=True, text=True, timeout=120)
                self.assertEqual(result.returncode, 0, result.stderr)
                for rel in paths:
                    self.assertTrue((Path(tmp) / rel).is_file(), rel)

    def test_opencode_install_filters_swarm_mechanics_to_opencode(self):
        result = self.run_install("--adapter", "opencode")
        self.assertEqual(result.returncode, 0, result.stderr)
        swarm = (self.target / ".agent-workflow/SWARM.md").read_text(encoding="utf-8")
        self.assertIn("## Host mechanics", swarm)
        self.assertIn("## Budget", swarm)
        self.assertIn("- OpenCode:", swarm)
        self.assertIn("- Delegation disabled", swarm)
        for other in ("- ZCode:", "- Claude Code:", "- Antigravity:", "- Codex:", "- Cursor:"):
            self.assertNotIn(other, swarm)

    def test_an_unknown_adapter_is_refused(self):
        result = self.run_install("--adapter", "not-an-adapter")
        self.assertEqual(result.returncode, 2)
        self.assertIn("invalid choice", result.stderr)

    def test_a_missing_target_is_refused(self):
        result = subprocess.run(
            [sys.executable, "-B", str(INSTALL), "--target", "/nonexistent-path-for-test",
             "--adapter", "codex"], capture_output=True, text=True, timeout=120)
        self.assertEqual(result.returncode, 2)


class PackInstall(unittest.TestCase):
    """Domain pack installation tests against an isolated synthetic kit."""

    def setUp(self):
        kit_tmp = tempfile.TemporaryDirectory()
        target_tmp = tempfile.TemporaryDirectory()
        self.addCleanup(kit_tmp.cleanup)
        self.addCleanup(target_tmp.cleanup)
        self.kit = Path(kit_tmp.name)
        self.target = Path(target_tmp.name)

        for name in ("shared", "adapters/codex", "adapters/opencode"):
            shutil.copytree(KIT_ROOT / name, self.kit / name,
                            ignore=shutil.ignore_patterns(".DS_Store", "__pycache__"))
        shutil.copy(KIT_ROOT / "VERSION", self.kit / "VERSION")
        evals_dir = self.kit / "evals"
        evals_dir.mkdir()
        if (KIT_ROOT / "evals/check_code_map.py").is_file():
            shutil.copy(KIT_ROOT / "evals/check_code_map.py", evals_dir / "check_code_map.py")

        self._write_pack(
            "alpha",
            "Alpha domain pack",
            {
                "alpha-auto": "---\nname: alpha-auto\ndescription: \"Automatic alpha skill\"\n---\n\n## Procedure\nRun alpha.\n",
                "alpha-manual": "---\nname: alpha-manual\ndescription: \"Manual alpha skill\"\ndisable-model-invocation: true\n---\n\n## Procedure\nRun alpha manually.\n",
            },
            {"alpha-guide.md": "# Alpha Guide\n"},
            "## Alpha routing\n- Use alpha-auto for alpha tasks.\n",
        )
        self._write_pack(
            "beta",
            "Beta domain pack",
            {
                "beta-tool": "---\nname: beta-tool\ndescription: \"Beta tool skill\"\n---\n\n## Procedure\nRun beta.\n",
            },
            {"beta-guide.md": "# Beta Guide\n"},
            "## Beta routing\n- Use beta-tool for beta tasks.\n",
        )
        # Non-pack directories under packs/ must be ignored by available_packs.
        (self.kit / "packs/.hidden").mkdir(parents=True)
        (self.kit / "packs/no_manifest").mkdir(parents=True)

    def _write_pack(self, name, description, skills, profiles=None, routing=None):
        pack_dir = self.kit / "packs" / name
        pack_dir.mkdir(parents=True, exist_ok=True)
        (pack_dir / "pack.json").write_text(
            json.dumps({"name": name, "description": description}, indent=2) + "\n",
            encoding="utf-8",
        )
        for skill_name, skill_text in skills.items():
            skill_dir = pack_dir / "skills_folder" / skill_name
            skill_dir.mkdir(parents=True, exist_ok=True)
            (skill_dir / "SKILL.md").write_text(skill_text, encoding="utf-8")
        for rel, content in (profiles or {}).items():
            prof = pack_dir / "profiles" / rel
            prof.parent.mkdir(parents=True, exist_ok=True)
            prof.write_text(content, encoding="utf-8")
        if routing is not None:
            (pack_dir / "routing.md").write_text(routing, encoding="utf-8")

    def run_main(self, *args, target=None):
        dest = target or self.target
        out, err_buf = io.StringIO(), io.StringIO()
        argv = ["install.py", "--target", str(dest), *args]
        with mock.patch.object(inst, "KIT", self.kit), \
                mock.patch.object(sys, "argv", argv), \
                contextlib.redirect_stdout(out), \
                contextlib.redirect_stderr(err_buf):
            try:
                code = inst.main()
            except SystemExit as exc:
                code = exc.code if isinstance(exc.code, int) else 1
        return code, out.getvalue(), err_buf.getvalue()

    def manifest(self, target=None):
        dest = target or self.target
        return json.loads((dest / ".agent-workflow/kit.json").read_text(encoding="utf-8"))

    def test_default_install_without_pack_installs_zero_pack_skills(self):
        self.assertEqual(inst.available_packs(self.kit), ("alpha", "beta"))
        code, out, err = self.run_main("--adapter", "codex", "--json")
        self.assertEqual(code, 0, err)
        report = json.loads(out)
        self.assertEqual(report["packs"], [])
        self.assertEqual(self.manifest()["packs"], [])
        self.assertFalse((self.target / ".agents/skills/alpha-auto").exists())
        self.assertFalse((self.target / ".agents/skills/beta-tool").exists())
        self.assertFalse((self.target / ".agent-workflow/profiles/alpha-guide.md").exists())
        self.assertNotIn("Alpha routing", (self.target / ".agent-workflow/SKILL_ROUTING.md").read_text())

    def test_pack_alpha_installs_skills_openai_yaml_profiles_and_routing(self):
        code, out, err = self.run_main("--adapter", "codex", "--pack", "alpha")
        self.assertEqual(code, 0, err)
        version = (self.kit / "VERSION").read_text(encoding="utf-8").strip()
        self.assertIn(f"codex {version} [packs: alpha]:", out)
        self.assertEqual(self.manifest()["packs"], ["alpha"])
        self.assertTrue((self.target / ".agents/skills/alpha-auto/SKILL.md").is_file())
        self.assertTrue((self.target / ".agents/skills/alpha-manual/SKILL.md").is_file())
        self.assertEqual(
            (self.target / ".agents/skills/alpha-auto/agents/openai.yaml").read_text(),
            "policy:\n  allow_implicit_invocation: true\n",
        )
        self.assertEqual(
            (self.target / ".agents/skills/alpha-manual/agents/openai.yaml").read_text(),
            "policy:\n  allow_implicit_invocation: false\n",
        )
        self.assertEqual(
            (self.target / ".agent-workflow/profiles/alpha-guide.md").read_text(),
            "# Alpha Guide\n",
        )
        routing = (self.target / ".agent-workflow/SKILL_ROUTING.md").read_text()
        self.assertIn("## Alpha routing\n- Use alpha-auto for alpha tasks.", routing)
        self.assertFalse((self.target / ".agents/skills/beta-tool").exists())

    def test_pack_all_and_comma_separated_install_both_packs(self):
        for flag in ("all", "alpha,beta"):
            with self.subTest(flag=flag), tempfile.TemporaryDirectory() as tmp:
                dest = Path(tmp)
                code, out, err = self.run_main("--adapter", "codex", "--pack", flag, "--json", target=dest)
                self.assertEqual(code, 0, err)
                report = json.loads(out)
                self.assertEqual(report["packs"], ["alpha", "beta"])
                self.assertEqual(self.manifest(dest)["packs"], ["alpha", "beta"])
                for skill in ("alpha-auto", "alpha-manual", "beta-tool"):
                    self.assertTrue((dest / ".agents/skills" / skill / "SKILL.md").is_file(), skill)
                self.assertTrue((dest / ".agent-workflow/profiles/alpha-guide.md").is_file())
                self.assertTrue((dest / ".agent-workflow/profiles/beta-guide.md").is_file())
                routing = (dest / ".agent-workflow/SKILL_ROUTING.md").read_text()
                self.assertIn("## Alpha routing", routing)
                self.assertIn("## Beta routing", routing)

    def test_rerun_without_pack_preserves_previous_packs_with_no_changes(self):
        code, _, err = self.run_main("--adapter", "codex", "--pack", "alpha")
        self.assertEqual(code, 0, err)
        code, out, err = self.run_main("--adapter", "codex", "--json")
        self.assertEqual(code, 0, err)
        report = json.loads(out)
        self.assertEqual(report["packs"], ["alpha"])
        self.assertEqual(report["created"], [])
        self.assertEqual(report["updated"], [])
        self.assertEqual(report["removed"], [])
        self.assertEqual(report["conflicts"], [])
        self.assertEqual(self.manifest()["packs"], ["alpha"])

    def test_clear_packs_removes_unedited_pack_files_and_restores_routing(self):
        code, _, err = self.run_main("--adapter", "codex", "--pack", "alpha")
        self.assertEqual(code, 0, err)
        code, out, err = self.run_main("--adapter", "codex", "--clear-packs", "--json")
        self.assertEqual(code, 0, err)
        report = json.loads(out)
        self.assertEqual(report["packs"], [])
        self.assertEqual(self.manifest()["packs"], [])
        self.assertIn(".agents/skills/alpha-auto/SKILL.md", report["removed"])
        self.assertIn(".agent-workflow/profiles/alpha-guide.md", report["removed"])
        self.assertFalse((self.target / ".agents/skills/alpha-auto").exists())
        self.assertFalse((self.target / ".agent-workflow/profiles/alpha-guide.md").exists())
        self.assertEqual(
            (self.target / ".agent-workflow/SKILL_ROUTING.md").read_text(),
            (self.kit / "adapters/codex/common/SKILL_ROUTING.md").read_text(),
        )

    def test_opencode_with_pack_installs_profiles_and_routing(self):
        code, out, err = self.run_main("--adapter", "opencode", "--pack", "alpha", "--json")
        self.assertEqual(code, 0, err)
        report = json.loads(out)
        self.assertEqual(report["packs"], ["alpha"])
        self.assertEqual(self.manifest()["packs"], ["alpha"])
        self.assertTrue((self.target / ".agent-workflow/profiles/alpha-guide.md").is_file())
        routing = (self.target / ".agent-workflow/SKILL_ROUTING.md").read_text()
        self.assertIn("## Alpha routing", routing)
        self.assertFalse((self.target / ".agents/skills").exists())

    def test_unknown_pack_and_conflicting_clear_packs_exit_2(self):
        code, _, err = self.run_main("--adapter", "codex", "--pack", "nope")
        self.assertEqual(code, 2)
        self.assertIn("unknown pack: nope", err)

        code, _, err = self.run_main("--adapter", "codex", "--pack", "alpha", "--clear-packs")
        self.assertEqual(code, 2)
        self.assertIn("cannot combine --pack and --clear-packs", err)

    def test_plan_rejects_unknown_pack_and_collisions(self):
        with self.assertRaises(ValueError):
            inst.plan("codex", kit=self.kit, packs=["missing"])
        # Path-traversal or absolute pack names must be rejected even when pack.json exists there.
        escaped = self.kit / "outside_pack"
        escaped.mkdir()
        (escaped / "pack.json").write_text('{"name": "outside_pack", "description": "x"}\n', encoding="utf-8")
        for bad in ("../outside_pack", str(escaped), "."):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                inst.plan("codex", kit=self.kit, packs=[bad])
        self._write_pack(
            "collider",
            "Collides with core",
            {"debug": "---\nname: debug\ndescription: \"Dup\"\n---\n\n## Procedure\nX.\n"},
        )
        with self.assertRaises(ValueError):
            inst.plan("codex", kit=self.kit, packs=["collider"])
        self._write_pack(
            "profcollider",
            "Collides on profile",
            {"unique-prof-skill": "---\nname: unique-prof-skill\ndescription: \"Unique\"\n---\n\n## Procedure\nX.\n"},
            {"frontend.md": "# Shadow\n"},
        )
        with self.assertRaises(ValueError):
            inst.plan("codex", kit=self.kit, packs=["profcollider"])

    def test_loadout_flag_applies_disabled_custom_skills_and_loadout_md(self):
        cfg_path = self.target / "my-loadout.json"
        cfg_path.write_text(json.dumps({
            "adapter": "codex",
            "preset": "custom",
            "packs": ["alpha"],
            "disabled_skills": ["debug"],
            "rules": {"stop_on_green": False},
            "custom_skills": [{
                "name": "team-check",
                "description": "Runs internal team verification checklist.",
                "disable_model_invocation": True,
                "procedure": ["Verify internal invariants."],
            }],
            "custom_rules": ["Never bypass review."],
        }), encoding="utf-8")
        code, out, err = self.run_main("--adapter", "codex", "--loadout", str(cfg_path), "--json")
        self.assertEqual(code, 0, err)
        report = json.loads(out)
        self.assertEqual(report["packs"], ["alpha"])
        self.assertFalse((self.target / ".agents/skills/debug").exists())
        self.assertTrue((self.target / ".agents/skills/alpha-auto/SKILL.md").is_file())
        self.assertTrue((self.target / ".agents/skills/team-check/SKILL.md").is_file())
        self.assertEqual(
            (self.target / ".agents/skills/team-check/agents/openai.yaml").read_text(encoding="utf-8"),
            "policy:\n  allow_implicit_invocation: false\n",
        )
        self.assertTrue((self.target / ".agent-workflow/LOADOUT.md").is_file())
        self.assertTrue((self.target / ".agent-workflow/loadout.json").is_file())


if __name__ == "__main__":
    unittest.main()

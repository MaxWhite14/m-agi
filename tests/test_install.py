"""kit/install.py: idempotent install, conflict detection and dry run.

Each test installs into a temporary directory and asserts on the files and the
manifest, not on the installer's internal state.
"""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

KIT_ROOT = Path(__file__).resolve().parent.parent
INSTALL = KIT_ROOT / "kit" / "install.py"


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
        self.assertEqual(self.manifest()["adapter"], "codex")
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
            self.assertEqual(edited.read_bytes(), kept)
        # Everything else is still installed.
        self.assertTrue((self.target / ".agent-workflow/WORKFLOW.md").is_file())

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


if __name__ == "__main__":
    unittest.main()

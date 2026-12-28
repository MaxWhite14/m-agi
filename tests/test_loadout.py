"""Tests for kit/loadout.py: catalog, token budgets, presets, validation and apply."""
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from helpers import KIT_ROOT, load_module

ld = load_module(KIT_ROOT / "kit" / "loadout.py", "kit_loadout")


class LoadoutEngineTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.target = Path(tmp.name)
        self.catalog = ld.load_catalog(kit=KIT_ROOT)

    def test_catalog_loads_core_and_domain_packs_with_token_costs(self):
        self.assertGreaterEqual(len(self.catalog["core"]), 36)
        self.assertIn("ml", self.catalog["packs"])
        self.assertIn("golang", self.catalog["packs"])
        self.assertIn("office", self.catalog["packs"])
        for office_skill in ("pdf", "excel", "docx", "pptx"):
            self.assertIn(office_skill, self.catalog["all_skills"])
            self.assertEqual(self.catalog["all_skills"][office_skill]["branch"], "office")
        triton = self.catalog["all_skills"]["triton"]
        self.assertEqual(triton["branch"], "ml")
        self.assertGreater(triton["catalog_tokens"], 20)
        self.assertGreater(triton["body_tokens"], triton["catalog_tokens"])
        self.assertGreaterEqual(len(triton["procedure_steps"]), 4)

    def test_every_core_skill_belongs_to_known_core_group(self):
        expected_ids = ("CODE", "PLAN", "QUALITY", "DATA", "ROLES", "TEXT", "GIT")
        self.assertEqual(tuple(grp["id"] for grp in ld.CORE_GROUPS), expected_ids)

        grouped_names = [name for grp in ld.CORE_GROUPS for name in grp["skills"]]
        self.assertEqual(len(grouped_names), len(set(grouped_names)))
        self.assertEqual(set(ld.CORE_CATEGORIES.keys()), set(grouped_names))

        core_names = {sk["name"] for sk in self.catalog["core"]}
        self.assertEqual(core_names, set(grouped_names))
        for sk in self.catalog["core"]:
            self.assertIn(sk["category"], expected_ids)
            self.assertEqual(sk["category"], ld.CORE_CATEGORIES[sk["name"]])

        groups = ld.core_groups_for_catalog(self.catalog)
        self.assertEqual(tuple(g["id"] for g in groups), expected_ids)
        self.assertEqual(sum(len(g["skills"]) for g in groups), len(self.catalog["core"]))

        synthetic = {"core": self.catalog["core"] + [{"name": "experimental-skill", "category": "CORE"}]}
        with_other = ld.core_groups_for_catalog(synthetic)
        self.assertEqual(with_other[-1]["id"], "OTHER")
        self.assertEqual([s["name"] for s in with_other[-1]["skills"]], ["experimental-skill"])

    def test_presets_configure_packs_and_disabled_skills_and_reduce_tokens(self):
        base = ld.default_loadout(adapter="antigravity", kit=KIT_ROOT)
        self.assertEqual(base["context"]["m_agi_risk_threshold"], 60)
        minimal = ld.apply_preset(base, "minimal-core", self.catalog, kit=KIT_ROOT)
        standard = ld.apply_preset(base, "standard-core", self.catalog, kit=KIT_ROOT)
        ml_build = ld.apply_preset(base, "ml-serving", self.catalog, kit=KIT_ROOT)
        go_build = ld.apply_preset(base, "go-systems", self.catalog, kit=KIT_ROOT)
        full = ld.apply_preset(base, "polyglot-full", self.catalog, kit=KIT_ROOT)

        self.assertEqual(minimal["packs"], [])
        self.assertGreater(len(minimal["disabled_skills"]), 15)
        self.assertEqual(standard["disabled_skills"], [])
        self.assertEqual(ml_build["packs"], ["ml"])
        self.assertEqual(go_build["packs"], ["golang"])
        self.assertEqual(full["packs"], ["golang", "ml", "office"])

        b_min = ld.compute_budget(minimal, self.catalog, kit=KIT_ROOT)
        b_std = ld.compute_budget(standard, self.catalog, kit=KIT_ROOT)
        b_full = ld.compute_budget(full, self.catalog, kit=KIT_ROOT)
        self.assertLess(b_min["catalog_tokens"], b_std["catalog_tokens"])
        self.assertLess(b_std["catalog_tokens"], b_full["catalog_tokens"])
        self.assertEqual(b_min["enabled_core"], len(ld.MINIMAL_CORE_SKILLS))

        with self.assertRaises(ValueError):
            ld.apply_preset(base, "no-such-preset", self.catalog, kit=KIT_ROOT)

    def test_custom_skill_validation_and_markdown_rendering(self):
        reserved = set(self.catalog["all_skills"].keys())
        bad_cases = [
            {"name": "Bad_Slug", "description": "Valid", "procedure": ["Step 1."]},
            {"name": "triton", "description": "Collides", "procedure": ["Step 1."]},
            {"name": "my-tool", "description": "Line1\nLine2", "procedure": ["Step 1."]},
            {"name": "my-tool", "description": "> folded", "procedure": ["Step 1."]},
            {"name": "my-tool", "description": "Valid", "procedure": []},
            {"name": "my-tool", "description": "Valid", "procedure": ["[TODO] fill me"]},
        ]
        for case in bad_cases:
            with self.subTest(case=case):
                self.assertTrue(ld.validate_custom_skill(case, reserved))

        good = {
            "name": "my-deploy",
            "description": "Runs internal canary deployment checks before promoting traffic.",
            "disable_model_invocation": True,
            "procedure": ["Verify staging health.", "Roll out 5% canary and inspect errors."],
        }
        self.assertEqual(ld.validate_custom_skill(good, reserved), [])
        rendered = ld.render_custom_skill_md(good)
        self.assertIn("name: my-deploy", rendered)
        self.assertIn("disable-model-invocation: true", rendered)
        self.assertIn("## Procedure\n1. Verify staging health.", rendered)

    def test_preview_and_apply_roundtrip_with_disabled_custom_and_context(self):
        loadout = ld.apply_preset(ld.default_loadout("codex", kit=KIT_ROOT), "ml-serving", self.catalog, kit=KIT_ROOT)
        loadout["disabled_skills"] = ["humanize", "data-viz"]
        loadout["rules"]["stop_on_green"] = False
        loadout["context"]["opencode_context_limit"] = 128000
        loadout["context"]["m_agi_risk_threshold"] = 40
        loadout["custom_rules"] = ["Always run pytest -m smoke before touching billing."]
        loadout["custom_skills"] = [{
            "name": "canary-check",
            "description": "Checks canary metrics before rollout.",
            "disable_model_invocation": True,
            "procedure": ["Inspect p99 latency.", "Confirm 5xx rate < 0.1%."],
        }]
        wc_text = "# Demo project\n- Stack: Python + Triton\n"

        preview = ld.preview_loadout(self.target, loadout, kit=KIT_ROOT, working_context_text=wc_text)
        self.assertEqual(list(self.target.iterdir()), [])
        self.assertTrue(preview["working_context_changed"])
        self.assertIn(".agents/skills/triton/SKILL.md", preview["created"])
        self.assertIn(".agents/skills/canary-check/SKILL.md", preview["created"])
        self.assertNotIn(".agents/skills/humanize/SKILL.md", preview["created"])
        self.assertNotIn(".agents/skills/data-viz/SKILL.md", preview["created"])

        report = ld.apply_loadout(self.target, loadout, kit=KIT_ROOT, working_context_text=wc_text)
        self.assertEqual(report["conflicts"], [])
        self.assertTrue((self.target / ".agent-workflow/loadout.json").is_file())
        self.assertTrue((self.target / ".agent-workflow/LOADOUT.md").is_file())
        self.assertTrue((self.target / ".agents/skills/canary-check/SKILL.md").is_file())
        self.assertEqual(
            (self.target / ".agents/skills/canary-check/agents/openai.yaml").read_text(encoding="utf-8"),
            "policy:\n  allow_implicit_invocation: false\n",
        )
        self.assertFalse((self.target / ".agents/skills/humanize").exists())
        self.assertFalse((self.target / ".agents/skills/data-viz").exists())
        loadout_md = (self.target / ".agent-workflow/LOADOUT.md").read_text(encoding="utf-8")
        self.assertIn("OFF (disabled by loadout)", loadout_md)
        self.assertIn("--context-limit 128000", loadout_md)
        self.assertIn("M-AGI auto-consensus risk threshold: `40%`", loadout_md)
        self.assertIn("Always run pytest -m smoke", loadout_md)
        self.assertEqual(ld.read_working_context(self.target), wc_text)

        reloaded = ld.load_project_loadout(self.target, kit=KIT_ROOT)
        self.assertEqual(reloaded["packs"], ["ml"])
        self.assertEqual(reloaded["disabled_skills"], ["data-viz", "humanize"])
        self.assertEqual(reloaded["custom_skills"][0]["name"], "canary-check")
        self.assertFalse(reloaded["rules"]["stop_on_green"])
        self.assertEqual(reloaded["context"]["m_agi_risk_threshold"], 40)

        # Re-applying after removing custom skill and enabling data-viz prunes canary-check cleanly.
        reloaded["custom_skills"] = []
        reloaded["disabled_skills"] = ["humanize"]
        second = ld.apply_loadout(self.target, reloaded, kit=KIT_ROOT)
        self.assertEqual(second["conflicts"], [])
        self.assertEqual(second["overwritten"], [])
        self.assertEqual(second["backups"], [])
        self.assertFalse((self.target / ".agents/skills/canary-check").exists())
        self.assertTrue((self.target / ".agents/skills/data-viz/SKILL.md").is_file())

    def test_cli_apply_passes_through_overwrite_conflicts(self):
        loadout = ld.default_loadout("codex", kit=KIT_ROOT)
        payload = json.dumps({"loadout": loadout})
        cli = [sys.executable, "-B", str(KIT_ROOT / "kit" / "loadout.py")]

        initial = subprocess.run(
            [*cli, "apply", "--target", str(self.target)],
            input=payload, capture_output=True, text=True, timeout=120,
        )
        self.assertEqual(initial.returncode, 0, initial.stderr)
        init_report = json.loads(initial.stdout)
        self.assertEqual(init_report["conflicts"], [])
        self.assertEqual(init_report["overwritten"], [])
        self.assertEqual(init_report["backups"], [])

        agents = self.target / "AGENTS.md"
        kit_agents = agents.read_bytes()
        agents.write_bytes(b"# custom local edit\n")

        blocked = subprocess.run(
            [*cli, "apply", "--target", str(self.target)],
            input=payload, capture_output=True, text=True, timeout=120,
        )
        self.assertEqual(blocked.returncode, 1, blocked.stderr)
        blocked_report = json.loads(blocked.stdout)
        self.assertEqual(blocked_report["conflicts"], ["AGENTS.md"])
        self.assertEqual(blocked_report["overwritten"], [])
        self.assertEqual(blocked_report["backups"], [])
        self.assertEqual(agents.read_bytes(), b"# custom local edit\n")

        forced = subprocess.run(
            [*cli, "apply", "--target", str(self.target), "--overwrite-conflicts"],
            input=payload, capture_output=True, text=True, timeout=120,
        )
        self.assertEqual(forced.returncode, 0, forced.stderr)
        forced_report = json.loads(forced.stdout)
        self.assertEqual(forced_report["conflicts"], [])
        self.assertEqual(forced_report["overwritten"], ["AGENTS.md"])
        self.assertEqual(forced_report["backups"], ["AGENTS.md.m-agi-bak"])
        self.assertEqual(agents.read_bytes(), kit_agents)
        self.assertEqual((self.target / "AGENTS.md.m-agi-bak").read_bytes(), b"# custom local edit\n")

    def test_user_skills_dir_integration_and_apply_export(self):
        with tempfile.TemporaryDirectory() as user_tmp:
            user_root = Path(user_tmp)
            pg_guard = user_root / "DATA" / "pg-guard" / "SKILL.md"
            pg_guard.parent.mkdir(parents=True)
            pg_guard.write_text(
                "---\n"
                "name: pg-guard\n"
                "description: Guardrail checks for Postgres migrations and locks.\n"
                "---\n\n"
                "# pg-guard\n\n"
                "## Procedure\n"
                "1. Inspect DDL lock impact.\n",
                encoding="utf-8",
            )
            sql_lock = user_root / "DB" / "sql-lock-check" / "SKILL.md"
            sql_lock.parent.mkdir(parents=True)
            sql_lock.write_text(
                "---\n"
                "name: sql-lock-check\n"
                "description: Detects table-rewriting SQL statements.\n"
                "---\n\n"
                "# sql-lock-check\n\n"
                "## Procedure\n"
                "1. Scan migration SQL for ACCESS EXCLUSIVE locks.\n",
                encoding="utf-8",
            )
            flat_custom = user_root / "quick-note" / "SKILL.md"
            flat_custom.parent.mkdir(parents=True)
            flat_custom.write_text(
                "---\n"
                "name: quick-note\n"
                "description: Captures personal scratch notes.\n"
                "---\n\n"
                "## Procedure\n"
                "1. Write concise summary.\n",
                encoding="utf-8",
            )

            prev_env = os.environ.get("M_AGI_USER_SKILLS_DIR")
            os.environ["M_AGI_USER_SKILLS_DIR"] = str(user_root)
            try:
                state = ld.export_bridge_state(self.target, adapter="codex", kit=KIT_ROOT)
                groups_by_id = {g["id"]: g for g in state["core_groups"]}

                self.assertIn("DATA", groups_by_id)
                data_names = [s["name"] for s in groups_by_id["DATA"]["skills"]]
                self.assertIn("pg-guard", data_names)

                self.assertIn("DB", groups_by_id)
                self.assertEqual(groups_by_id["DB"]["title"], "DB (Custom)")
                self.assertEqual([s["name"] for s in groups_by_id["DB"]["skills"]], ["sql-lock-check"])

                self.assertIn("CUSTOM", groups_by_id)
                self.assertEqual([s["name"] for s in groups_by_id["CUSTOM"]["skills"]], ["quick-note"])

                loadout = ld.default_loadout("codex", kit=KIT_ROOT)
                first = ld.apply_loadout(self.target, loadout, kit=KIT_ROOT)
                self.assertEqual(first["conflicts"], [])
                self.assertTrue((self.target / ".agents/skills/pg-guard/SKILL.md").is_file())
                self.assertTrue((self.target / ".agents/skills/sql-lock-check/SKILL.md").is_file())
                self.assertTrue((self.target / ".agents/skills/quick-note/SKILL.md").is_file())

                loadout["disabled_skills"] = ["sql-lock-check"]
                second = ld.apply_loadout(self.target, loadout, kit=KIT_ROOT)
                self.assertEqual(second["conflicts"], [])
                self.assertTrue((self.target / ".agents/skills/pg-guard/SKILL.md").is_file())
                self.assertFalse((self.target / ".agents/skills/sql-lock-check").exists())
            finally:
                if prev_env is None:
                    os.environ.pop("M_AGI_USER_SKILLS_DIR", None)
                else:
                    os.environ["M_AGI_USER_SKILLS_DIR"] = prev_env


if __name__ == "__main__":
    unittest.main()

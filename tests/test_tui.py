"""Tests for kit/tui.py and bin/my-workflow: MAGI UI, group drill-down, CLI and PTY."""
import json
import os
import pty
import select
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from helpers import KIT_ROOT, load_module

tui = load_module(KIT_ROOT / "kit" / "tui.py", "kit_tui")
LAUNCHER = KIT_ROOT / "bin" / "my-workflow"


class TuiStateAndRenderTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.target = Path(tmp.name)

    def test_core_group_drilldown_group_toggle_and_cross_group_search(self):
        state = tui.TuiState(self.target, kit=KIT_ROOT, adapter="antigravity")
        self.assertEqual(state.active_tab, "core")
        self.assertIsNone(state.active_group)
        self.assertEqual(state.loadout["packs"], [])

        # Top level shows the 7 logical CORE module groups
        top_items = state.items_for_tab()
        group_ids = [it["group"]["id"] for it in top_items]
        self.assertEqual(group_ids, ["CODE", "PLAN", "QUALITY", "DATA", "ROLES", "TEXT", "GIT"])

        # Space on a group toggles the entire group OFF and back ON
        code_skills = {s["name"] for s in top_items[0]["group"]["skills"]}
        state.handle_key(" ")
        self.assertTrue(code_skills.issubset(set(state.loadout["disabled_skills"])))
        state.handle_key(" ")
        self.assertTrue(code_skills.isdisjoint(set(state.loadout["disabled_skills"])))

        # Enter/RIGHT drills into CODE, Space toggles one skill, ESC/LEFT steps back without quitting
        state.handle_key("RIGHT")
        self.assertEqual(state.active_group, "CODE")
        first_skill = state.selected_item()["skill"]["name"]
        state.handle_key(" ")
        self.assertIn(first_skill, state.loadout["disabled_skills"])
        state.handle_key("ESC")
        self.assertIsNone(state.active_group)
        self.assertFalse(state.quit_requested)

        # Cross-group search `/` finds skills from any module (e.g. ROLES / TEXT)
        state.handle_key("/")
        for ch in "prose":
            state.handle_key(ch)
        state.handle_key("ENTER")
        matches = [it["skill"]["name"] for it in state.items_for_tab()]
        self.assertIn("prose", matches)

    def test_enabling_single_skill_from_inactive_pack_does_not_enable_siblings(self):
        state = tui.TuiState(self.target, kit=KIT_ROOT, adapter="antigravity")
        ml_tab = state.tabs.index("ml") + 1
        state.handle_key(str(ml_tab))
        ml_skills = state.catalog["packs"]["ml"]["skills"]
        self.assertNotIn("ml", state.loadout["packs"])

        # Press Space on the first ML skill: ONLY that 1 skill becomes equipped.
        first_name = state.selected_item()["skill"]["name"]
        state.handle_key(" ")
        self.assertIn("ml", state.loadout["packs"])
        equipped = [s["name"] for s in ml_skills if state.is_skill_equipped(s)]
        self.assertEqual(equipped, [first_name])

        # Disabling that last remaining skill turns the pack cleanly OFF with no stale disabled entries.
        state.handle_key(" ")
        self.assertNotIn("ml", state.loadout["packs"])
        self.assertEqual([s["name"] for s in ml_skills if state.is_skill_equipped(s)], [])
        self.assertTrue({s["name"] for s in ml_skills}.isdisjoint(set(state.loadout["disabled_skills"])))

        # Pressing P toggles the entire pack ON (all 4) and back OFF (0).
        state.handle_key("p")
        self.assertEqual(len([s for s in ml_skills if state.is_skill_equipped(s)]), len(ml_skills))
        state.handle_key("p")
        self.assertNotIn("ml", state.loadout["packs"])

    def test_packs_rules_context_magi_verdicts_and_craft_apply(self):
        state = tui.TuiState(self.target, kit=KIT_ROOT, adapter="codex")
        # Switch to ML pack tab and toggle pack on
        ml_tab = state.tabs.index("ml") + 1
        state.handle_key(str(ml_tab))
        state.handle_key("p")
        self.assertIn("ml", state.loadout["packs"])

        # Rules tab: turning off verify_diff_gate triggers Guards WARN
        rules_tab = state.tabs.index("rules") + 1
        state.handle_key(str(rules_tab))
        state.loadout["rules"]["verify_diff_gate"] = False
        checks, overall = state.health_checks()
        guards = next(c for c in checks if c["name"] == "Guards")
        self.assertEqual(guards["state"], "WARN")
        self.assertIn(overall[0], ("WARN", "ALERT"))

        # Conflicts in preview trigger Memory CONFLICT -> ALERT
        checks_c, overall_c = state.health_checks(preview={"conflicts": ["AGENTS.md"]})
        mem = next(c for c in checks_c if c["name"] == "Memory")
        self.assertEqual(mem["state"], "CONFLICT")
        self.assertEqual(overall_c[0], "ALERT")

        # Craft custom skill and confirm through Apply Diff Preview modal
        state.handle_key("n")
        self.assertEqual(state.modal, "add_rule")
        state.handle_key("ESC")
        state.handle_key("1")
        state.handle_key("n")
        self.assertEqual(state.modal, "craft_skill")
        state.modal_data.update({
            "name": "my-triton-check",
            "description": "Validates local Triton model repo configs.",
            "disable_model_invocation": False,
            "procedure": "Validate config.pbtxt; Run smoke inference batch",
            "field": 4,
            "errors": [],
        })
        state.handle_key("ENTER")
        self.assertEqual(state.active_tab, "custom")
        state.handle_key("a")
        self.assertEqual(state.modal, "apply_preview")
        vote_text = "\n".join(line for line, _ in tui.render_frame(state, width=104, height=28))
        self.assertIn("APPLY LOADOUT — DIFF PREVIEW", vote_text)
        self.assertIn("Context", vote_text)
        self.assertIn("Guards", vote_text)
        self.assertNotIn("MELCHIOR", vote_text)
        state.handle_key("y")
        self.assertIsNone(state.modal)
        self.assertFalse(state.dirty)
        self.assertTrue((self.target / ".agents/skills/my-triton-check/SKILL.md").is_file())
        self.assertTrue((self.target / ".agent-workflow/LOADOUT.md").is_file())

    def test_render_styled_frame_fits_exact_dimensions_across_sizes(self):
        state = tui.TuiState(self.target, kit=KIT_ROOT, adapter="antigravity")
        for w, h in ((80, 24), (104, 28), (120, 36)):
            with self.subTest(w=w, h=h):
                styled = tui.render_styled_frame(state, width=w, height=h)
                self.assertEqual(len(styled), h)
                for row in styled:
                    self.assertEqual(sum(len(seg) for seg, _ in row), w)
                plain = ["".join(seg for seg, _ in row) for row in styled]
                self.assertTrue(plain[0].startswith("┏"))
                self.assertTrue(plain[-1].startswith("┗"))
                joined = "\n".join(plain)
                self.assertIn("MY_WORKFLOW // LOADOUT", joined)
                self.assertIn("CONTEXT:", joined)
                self.assertNotIn("MELCHIOR", joined)
                self.assertIn("CODE", joined)
                self.assertIn("ROLES", joined)
                self.assertIn("TEXT", joined)

    def test_launcher_cli_presets_apply_snapshot_and_pty_launch(self):
        self.assertTrue(os.access(LAUNCHER, os.X_OK), "bin/my-workflow must be executable")
        listed = subprocess.run(
            [str(LAUNCHER), "--target", str(self.target), "--list-presets", "--json"],
            capture_output=True, text=True, check=True, timeout=30,
        )
        self.assertEqual(len(json.loads(listed.stdout)), 5)

        snap = subprocess.run(
            [str(LAUNCHER), "--target", str(self.target), "--preset", "go-systems",
             "--snapshot", "--width", "104", "--height", "28"],
            capture_output=True, text=True, check=True, timeout=30,
        )
        self.assertIn("MY_WORKFLOW // LOADOUT", snap.stdout)
        self.assertIn("<go-systems>", snap.stdout)
        self.assertIn("┗━", snap.stdout)

        applied = subprocess.run(
            [str(LAUNCHER), "--target", str(self.target), "--adapter", "antigravity",
             "--preset", "go-systems", "--apply", "--json"],
            capture_output=True, text=True, check=True, timeout=30,
        )
        self.assertEqual(json.loads(applied.stdout)["packs"], ["golang"])
        self.assertTrue((self.target / ".agents/skills/go-service/SKILL.md").is_file())

        # Real PTY interactive launch + drill-down + quit
        master, slave = pty.openpty()
        env = dict(os.environ, TERM="xterm-256color", COLUMNS="104", LINES="28")
        proc = subprocess.Popen(
            [str(LAUNCHER), "--target", str(self.target)],
            stdin=slave, stdout=slave, stderr=slave, env=env, close_fds=True,
        )
        os.close(slave)
        chunks = []
        try:
            deadline = time.time() + 5.0
            sent_quit = False
            while time.time() < deadline:
                rlist, _, _ = select.select([master], [], [], 0.2)
                if rlist:
                    try:
                        data = os.read(master, 4096)
                    except OSError:
                        break
                    if not data:
                        break
                    chunks.append(data)
                    if not sent_quit and b"MY_WORKFLOW" in b"".join(chunks):
                        os.write(master, b"\rq")
                        sent_quit = True
                if proc.poll() is not None:
                    break
            if proc.poll() is None:
                os.write(master, b"q")
            code = proc.wait(timeout=5)
        finally:
            os.close(master)
        self.assertEqual(code, 0)
        self.assertIn(b"MY_WORKFLOW", b"".join(chunks))


if __name__ == "__main__":
    unittest.main()

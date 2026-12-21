#!/usr/bin/env python3
"""Tactical RPG Loadout TUI for configuring my_workflow in any target project."""
import argparse
import curses
import importlib.util
import json
import sys
import textwrap
from pathlib import Path

KIT = Path(__file__).resolve().parent.parent
ADAPTER_ORDER = ("antigravity", "codex", "claude", "cursor", "zcode", "opencode")


def _load_sibling(filename, mod_name):
    """Import a sibling module from kit/ across CLI, package and importlib runs."""
    path = Path(__file__).resolve().with_name(filename)
    existing = sys.modules.get(mod_name)
    if existing is not None and getattr(existing, "__file__", None):
        if Path(existing.__file__).resolve() == path:
            return existing
    spec = importlib.util.spec_from_file_location(mod_name, path)
    mod = importlib.util.module_from_spec(spec)
    sys.modules[mod_name] = mod
    spec.loader.exec_module(mod)
    return mod


ld = _load_sibling("loadout.py", "kit_loadout")
inst = _load_sibling("install.py", "kit_install")


class TuiState:
    """Headless state machine for the NERV // MAGI Loadout System TUI."""

    def __init__(self, target, kit=KIT, adapter=None):
        self.target = Path(target).expanduser().resolve()
        self.kit = Path(kit)
        self.catalog = ld.load_catalog(kit=self.kit)
        self.loadout = ld.load_project_loadout(self.target, kit=self.kit, default_adapter=adapter)
        if adapter and adapter in inst.ADAPTERS:
            self.loadout["adapter"] = adapter
        self.working_context = ld.read_working_context(self.target)
        self.version = (
            (self.kit / "VERSION").read_text(encoding="utf-8").strip()
            if (self.kit / "VERSION").is_file() else "dev"
        )
        self.pack_names = sorted(self.catalog["packs"].keys())
        self.tabs = ["core", *self.pack_names, "custom", "rules", "context", "presets"]
        self.tab_idx = 0
        self.active_group = None
        self.cursors = {t: 0 for t in self.tabs}
        self.scrolls = {t: 0 for t in self.tabs}
        self.search_query = ""
        self.dirty = False
        self.quit_requested = False
        self.status_msg = "Enter/→: open | Space: toggle | M: adapter | /: filter | A: apply | ?: help"
        self.modal = None
        self.modal_data = {}

    @property
    def active_tab(self):
        """Return the identifier of the currently focused tab."""
        return self.tabs[self.tab_idx]

    def core_groups(self):
        """Return ordered CORE skill module groups from the catalog."""
        return ld.core_groups_for_catalog(self.catalog)

    def _cursor_key(self, tab=None):
        """Return cursor/scroll storage key for tab and active core subgroup."""
        tab = tab or self.active_tab
        if tab == "core" and self.active_group and not self.search_query.strip():
            return f"core:{self.active_group}"
        return tab

    def budget(self):
        """Compute live startup token and Context Sync metrics."""
        return ld.compute_budget(self.loadout, self.catalog, self.working_context, kit=self.kit)

    def health_checks(self, preview=None):
        """Return functional loadout health checks (context, memory/conflicts, guards) and status."""
        budget = self.budget()
        wc_lines = len(self.working_context.splitlines()) if self.working_context else 0
        wc_cap = self.loadout["context"].get("working_context_max_lines", 50)
        rules = self.loadout["rules"]
        rules_on = sum(1 for d in ld.RULE_DEFS if rules.get(d["key"], d["default"]))

        if budget["status"] == "red":
            ctx_state, ctx_style = "HIGH", "error"
        elif budget["status"] == "yellow":
            ctx_state, ctx_style = "WARN", "warn"
        else:
            ctx_state, ctx_style = "OK", "good"

        if preview and preview.get("conflicts"):
            mem_state, mem_style = "CONFLICT", "error"
        elif wc_lines > wc_cap:
            mem_state, mem_style = "OVER CAP", "warn"
        else:
            mem_state, mem_style = "OK", "good"

        if not rules.get("verify_diff_gate", True) or (len(ld.RULE_DEFS) - rules_on) >= 2:
            grd_state, grd_style = "WARN", "warn"
        else:
            grd_state, grd_style = "OK", "good"

        checks = [
            {"name": "Context", "state": ctx_state, "style": ctx_style,
             "detail": f"{budget['total_startup_tokens'] / 1000:.1f}k tok ({int(round(budget['fill_ratio'] * 100))}%)"},
            {"name": "Memory", "state": mem_state, "style": mem_style,
             "detail": f"working-context.md {wc_lines}/{wc_cap} lines"},
            {"name": "Guards", "state": grd_state, "style": grd_style,
             "detail": f"{rules_on}/{len(ld.RULE_DEFS)} active"},
        ]
        styles = {c["style"] for c in checks}
        if "error" in styles:
            overall = ("ALERT", "error")
        elif "warn" in styles:
            overall = ("WARN", "warn")
        else:
            overall = ("OK", "good")
        return checks, overall

    def items_for_tab(self, tab=None):
        """Return selectable item dicts for tab, handling CORE groups and search filter."""
        tab = tab or self.active_tab
        q = self.search_query.strip().lower()
        if tab == "core":
            if q:
                items = [{"kind": "skill", "skill": s} for s in self.catalog["core"]]
            elif self.active_group is None:
                return [{"kind": "group", "group": g} for g in self.core_groups()]
            else:
                grp = next((g for g in self.core_groups() if g["id"] == self.active_group), None)
                skills = grp["skills"] if grp else []
                return [{"kind": "skill", "skill": s} for s in skills]
        elif tab in self.catalog["packs"]:
            items = [{"kind": "skill", "skill": s} for s in self.catalog["packs"][tab]["skills"]]
        elif tab == "custom":
            items = []
            for idx, cs in enumerate(self.loadout["custom_skills"]):
                items.append({
                    "kind": "custom_skill", "index": idx,
                    "skill": {
                        "name": cs["name"], "branch": "custom", "category": "Custom",
                        "description": cs["description"], "procedure_steps": cs.get("procedure", []),
                        "disable_model_invocation": cs.get("disable_model_invocation", False),
                        "catalog_tokens": ld.estimate_tokens(f"{cs['name']}: {cs['description']}"),
                        "body_tokens": ld.estimate_tokens(ld.render_custom_skill_md(cs)),
                    },
                })
        elif tab == "rules":
            items = [{"kind": "rule", "rule": r} for r in ld.RULE_DEFS]
            for idx, text in enumerate(self.loadout["custom_rules"]):
                items.append({"kind": "custom_rule", "index": idx, "text": text})
            return items
        elif tab == "context":
            items = [{"kind": "context_knob", "knob": c} for c in ld.CONTEXT_DEFS]
            items.append({"kind": "working_context"})
            return items
        elif tab == "presets":
            return [{"kind": "preset", "preset": p} for p in ld.PRESETS]
        else:
            return []
        if q:
            items = [
                it for it in items
                if q in it["skill"]["name"].lower()
                or q in it["skill"]["description"].lower()
                or q in it["skill"]["category"].lower()
            ]
        return items

    def selected_item(self):
        """Return the currently highlighted item dict on the active tab, or None."""
        key = self._cursor_key()
        items = self.items_for_tab()
        if not items:
            self.cursors[key] = 0
            return None
        idx = max(0, min(self.cursors.get(key, 0), len(items) - 1))
        self.cursors[key] = idx
        return items[idx]

    def is_skill_equipped(self, skill):
        """Return True if skill will be installed and active under the current loadout."""
        branch = skill["branch"]
        if branch in self.catalog["packs"] and branch not in self.loadout["packs"]:
            return False
        return skill["name"] not in self.loadout["disabled_skills"]

    def switch_tab(self, index):
        """Switch to tab index (clamped/wrapped) and reset core subgroup drill-down."""
        new_idx = index % len(self.tabs)
        if self.tabs[new_idx] != "core" or new_idx == self.tab_idx:
            self.active_group = None
        self.tab_idx = new_idx
        self.selected_item()

    def move_cursor(self, delta):
        """Move selection cursor by delta inside the active tab or module group."""
        key = self._cursor_key()
        items = self.items_for_tab()
        if not items:
            self.cursors[key] = 0
            return
        self.cursors[key] = (self.cursors.get(key, 0) + delta) % len(items)

    def enter_group(self, group_id):
        """Drill into a CORE module group."""
        self.active_group = group_id
        self.selected_item()
        self.status_msg = f"MODULE CORE / {self.active_group}  (←/Esc: back | Space: toggle)"

    def exit_group(self):
        """Step back out of a CORE module group to the top-level module list."""
        self.active_group = None
        self.selected_item()
        self.status_msg = "Returned to CORE modules"

    def cycle_adapter(self):
        """Cycle the target host adapter."""
        cur = self.loadout["adapter"]
        idx = ADAPTER_ORDER.index(cur) if cur in ADAPTER_ORDER else 0
        self.loadout["adapter"] = ADAPTER_ORDER[(idx + 1) % len(ADAPTER_ORDER)]
        self.dirty = True
        self.status_msg = f"Host adapter switched to [{self.loadout['adapter']}]"

    def toggle_pack(self, pack_name):
        """Enable or disable a domain pack branch."""
        if pack_name not in self.catalog["packs"]:
            return
        packs = list(self.loadout["packs"])
        pack_skill_names = {s["name"] for s in self.catalog["packs"][pack_name]["skills"]}
        disabled = set(self.loadout["disabled_skills"])
        disabled.difference_update(pack_skill_names)
        if pack_name in packs:
            packs.remove(pack_name)
            state_lbl = "OFF"
        else:
            packs.append(pack_name)
            packs.sort()
            state_lbl = "ON"
        self.loadout["packs"] = packs
        self.loadout["disabled_skills"] = sorted(disabled)
        self.loadout["preset"] = "custom"
        self.dirty = True
        self.status_msg = f"Pack '{pack_name}' -> {state_lbl}"

    def toggle_selected(self):
        """Toggle or activate the currently highlighted item."""
        item = self.selected_item()
        if item is None:
            return
        kind = item["kind"]
        if kind == "group":
            grp = item["group"]
            names = [s["name"] for s in grp["skills"]]
            disabled = set(self.loadout["disabled_skills"])
            if all(self.is_skill_equipped(s) for s in grp["skills"]):
                disabled.update(names)
                msg = f"Module {grp['id']}: disabled all {len(names)} skills"
            else:
                disabled.difference_update(names)
                msg = f"Module {grp['id']}: equipped all {len(names)} skills"
            self.loadout["disabled_skills"] = sorted(disabled)
            self.loadout["preset"] = "custom"
            self.dirty = True
            self.status_msg = msg
        elif kind in ("skill", "custom_skill"):
            skill = item["skill"]
            branch = skill["branch"]
            disabled = set(self.loadout["disabled_skills"])
            if branch in self.catalog["packs"] and branch not in self.loadout["packs"]:
                # Enable only the selected skill from the inactive pack; keep sibling skills off.
                siblings = {
                    s["name"] for s in self.catalog["packs"][branch]["skills"]
                    if s["name"] != skill["name"]
                }
                self.loadout["packs"] = sorted({*self.loadout["packs"], branch})
                disabled.update(siblings)
                disabled.discard(skill["name"])
                self.loadout["disabled_skills"] = sorted(disabled)
                self.loadout["preset"] = "custom"
                self.dirty = True
                self.status_msg = f"Equipped '{skill['name']}' from pack '{branch}'"
                return
            if skill["name"] in disabled:
                disabled.remove(skill["name"])
                msg = f"Equipped '{skill['name']}'"
            else:
                disabled.add(skill["name"])
                msg = f"Disabled '{skill['name']}'"
                if branch in self.catalog["packs"]:
                    pack_names = {s["name"] for s in self.catalog["packs"][branch]["skills"]}
                    if pack_names.issubset(disabled):
                        self.loadout["packs"] = [p for p in self.loadout["packs"] if p != branch]
                        disabled.difference_update(pack_names)
                        msg = f"Disabled '{skill['name']}' (pack '{branch}' -> OFF)"
            self.loadout["disabled_skills"] = sorted(disabled)
            self.loadout["preset"] = "custom"
            self.dirty = True
            self.status_msg = msg
        elif kind == "rule":
            key = item["rule"]["key"]
            new_val = not self.loadout["rules"].get(key, True)
            self.loadout["rules"][key] = new_val
            self.dirty = True
            self.status_msg = f"Rule '{item['rule']['label']}' -> {'ON' if new_val else 'OFF'}"
        elif kind == "context_knob":
            self.adjust_context_knob(1)
        elif kind == "working_context":
            self.open_edit_context()
        elif kind == "preset":
            pid = item["preset"]["id"]
            self.loadout = ld.apply_preset(self.loadout, pid, self.catalog, kit=self.kit)
            self.dirty = True
            self.status_msg = f"Equipped build preset: {item['preset']['name']}"

    def adjust_context_knob(self, delta):
        """Step the selected context budget slider by delta (-1 or +1)."""
        item = self.selected_item()
        if not item or item["kind"] != "context_knob":
            return
        knob = item["knob"]
        choices = list(knob["choices"])
        cur = self.loadout["context"].get(knob["key"], knob["default"])
        idx = choices.index(cur) if cur in choices else 0
        new_val = choices[max(0, min(len(choices) - 1, idx + delta))]
        self.loadout["context"][knob["key"]] = new_val
        self.dirty = True
        self.status_msg = f"{knob['label']} -> {new_val} {knob['unit']}"


    def open_craft_skill(self):
        """Open the Custom Skill Forge modal."""
        self.modal = "craft_skill"
        self.modal_data = {
            "field": 0, "name": "", "description": "",
            "disable_model_invocation": False, "procedure": "", "errors": [],
        }

    def open_add_rule(self):
        """Open the Add Custom Project Rule modal."""
        self.modal = "add_rule"
        self.modal_data = {"text": "", "error": ""}

    def open_edit_context(self):
        """Open the built-in .project-context/working-context.md line editor modal."""
        lines = self.working_context.splitlines() if self.working_context else ["# Project context", ""]
        self.modal = "edit_context"
        self.modal_data = {"lines": list(lines), "cursor": len(lines) - 1, "editing": False, "buf": ""}

    def open_apply_preview(self):
        """Compute live install diff preview and open the Apply confirmation modal."""
        try:
            preview = ld.preview_loadout(
                self.target, self.loadout, kit=self.kit, working_context_text=self.working_context
            )
        except ValueError as exc:
            self.status_msg = f"Cannot preview: {exc}"
            return
        self.modal = "apply_preview"
        self.modal_data = {"preview": preview}

    def delete_selected(self):
        """Delete the highlighted custom skill or custom rule."""
        item = self.selected_item()
        if not item:
            return
        if item["kind"] == "custom_skill":
            removed = self.loadout["custom_skills"].pop(item["index"])
            self.loadout["disabled_skills"] = [
                s for s in self.loadout["disabled_skills"] if s != removed["name"]
            ]
            self.dirty = True
            self.status_msg = f"Deleted custom skill '{removed['name']}'"
        elif item["kind"] == "custom_rule":
            removed = self.loadout["custom_rules"].pop(item["index"])
            self.dirty = True
            self.status_msg = f"Deleted custom rule: {removed[:36]}"

    def _reserved_skill_names(self):
        names = set(self.catalog["all_skills"].keys())
        names.update(s["name"] for s in self.loadout["custom_skills"] if s.get("name"))
        return names

    def _handle_craft_key(self, key):
        data = self.modal_data
        fields = ("name", "description", "disable_model_invocation", "procedure", "save")
        if key in ("ESC", "\x1b"):
            self.modal = None
            return
        if key in ("TAB", "\t", "DOWN"):
            data["field"] = (data["field"] + 1) % len(fields)
            return
        if key in ("BTAB", "UP"):
            data["field"] = (data["field"] - 1) % len(fields)
            return
        active = fields[data["field"]]
        if active == "disable_model_invocation" and key in (" ", "ENTER", "\n", "\r", "LEFT", "RIGHT"):
            data["disable_model_invocation"] = not data["disable_model_invocation"]
            return
        if key in ("ENTER", "\n", "\r"):
            if active != "save":
                data["field"] = min(len(fields) - 1, data["field"] + 1)
                return
            steps = [s.strip() for s in data["procedure"].split(";") if s.strip()]
            candidate = {
                "name": data["name"].strip().lower(),
                "description": data["description"].strip(),
                "disable_model_invocation": data["disable_model_invocation"],
                "procedure": steps,
            }
            errs = ld.validate_custom_skill(candidate, self._reserved_skill_names())
            if errs:
                data["errors"] = errs
                return
            self.loadout["custom_skills"].append(candidate)
            self.loadout["preset"] = "custom"
            self.dirty = True
            self.modal = None
            self.tab_idx = self.tabs.index("custom")
            self.cursors["custom"] = len(self.loadout["custom_skills"]) - 1
            self.status_msg = f"Crafted custom skill '{candidate['name']}' (press A to apply)"
            return
        if active in ("name", "description", "procedure"):
            if key in ("BACKSPACE", "\x7f", "\b"):
                data[active] = data[active][:-1]
                data["errors"] = []
            elif isinstance(key, str) and len(key) == 1 and key.isprintable():
                data[active] += key
                data["errors"] = []

    def _handle_add_rule_key(self, key):
        data = self.modal_data
        if key in ("ESC", "\x1b"):
            self.modal = None
            return
        if key in ("ENTER", "\n", "\r"):
            text = " ".join(data["text"].split())
            if not text:
                data["error"] = "Rule text cannot be empty"
                return
            if text not in self.loadout["custom_rules"]:
                self.loadout["custom_rules"].append(text)
            self.dirty = True
            self.modal = None
            self.status_msg = "Added custom project rule (press A to apply)"
            return
        if key in ("BACKSPACE", "\x7f", "\b"):
            data["text"] = data["text"][:-1]
            data["error"] = ""
        elif isinstance(key, str) and len(key) == 1 and key.isprintable():
            data["text"] += key
            data["error"] = ""

    def _handle_edit_context_key(self, key):
        data = self.modal_data
        lines = data["lines"]
        if data["editing"]:
            if key in ("ESC", "\x1b"):
                data["editing"] = False
            elif key in ("ENTER", "\n", "\r"):
                lines[data["cursor"]] = data["buf"]
                data["editing"] = False
            elif key in ("BACKSPACE", "\x7f", "\b"):
                data["buf"] = data["buf"][:-1]
            elif isinstance(key, str) and len(key) == 1 and key.isprintable():
                data["buf"] += key
            return
        if key in ("ESC", "\x1b", "q", "Q"):
            self.modal = None
        elif key in ("UP", "k"):
            data["cursor"] = max(0, data["cursor"] - 1)
        elif key in ("DOWN", "j"):
            data["cursor"] = min(max(0, len(lines) - 1), data["cursor"] + 1)
        elif key in ("ENTER", "\n", "\r", "e", "E"):
            if not lines:
                lines.append("")
            data["editing"] = True
            data["buf"] = lines[data["cursor"]]
        elif key in ("a", "A", "n", "N"):
            pos = min(len(lines), data["cursor"] + 1)
            lines.insert(pos, "")
            data["cursor"] = pos
            data["editing"] = True
            data["buf"] = ""
        elif key in ("d", "D") and lines:
            lines.pop(data["cursor"])
            data["cursor"] = max(0, min(data["cursor"], len(lines) - 1))
        elif key in ("s", "S"):
            self.working_context = "\n".join(lines).rstrip("\n") + ("\n" if lines else "")
            self.dirty = True
            self.modal = None
            self.status_msg = f"Updated working-context.md buffer ({len(lines)} lines; press A to save)"

    def _handle_apply_key(self, key):
        if key in ("ESC", "\x1b", "n", "N", "q", "Q"):
            self.modal = None
            return
        if key in ("ENTER", "\n", "\r", "y", "Y"):
            report = ld.apply_loadout(
                self.target, self.loadout, kit=self.kit, working_context_text=self.working_context
            )
            self.dirty = False
            conflicts = len(report["conflicts"])
            self.status_msg = (
                f"LOADOUT EQUIPPED! +{len(report['created'])} ~{len(report['updated'])} "
                f"-{len(report['removed'])}" + (f" ({conflicts} conflicts)" if conflicts else "")
            )
            self.modal = "apply_result"
            self.modal_data = {"stage": 0, "report": report}

    def advance_apply_animation(self):
        """Advance the post-apply MAGI consensus animation by one stage."""
        if self.modal == "apply_result" and self.modal_data.get("stage", 3) < 3:
            self.modal_data["stage"] += 1
            return True
        return False

    def handle_key(self, key):
        """Process one normalized key name or character across main view and modals."""
        if self.modal == "craft_skill":
            return self._handle_craft_key(key)
        if self.modal == "add_rule":
            return self._handle_add_rule_key(key)
        if self.modal == "edit_context":
            return self._handle_edit_context_key(key)
        if self.modal == "apply_preview":
            return self._handle_apply_key(key)
        if self.modal == "apply_result":
            if self.modal_data.get("stage", 3) < 3:
                self.modal_data["stage"] = 3
            else:
                self.modal = None
            return
        if self.modal == "help":
            self.modal = None
            return
        if self.modal == "search":
            if key in ("ESC", "\x1b"):
                self.search_query = ""
                self.modal = None
            elif key in ("ENTER", "\n", "\r"):
                self.modal = None
            elif key in ("BACKSPACE", "\x7f", "\b"):
                self.search_query = self.search_query[:-1]
                self.cursors[self.active_tab] = 0
            elif isinstance(key, str) and len(key) == 1 and key.isprintable():
                self.search_query += key
                self.cursors[self.active_tab] = 0
            return

        if key in ("q", "Q"):
            self.quit_requested = True
        elif key in ("ESC", "\x1b"):
            if self.active_tab == "core" and self.active_group is not None:
                self.active_group = None
                self.status_msg = "Returned to CORE modules"
            else:
                self.quit_requested = True
        elif key in ("BACKSPACE", "\x7f", "\b"):
            if self.active_tab == "core" and self.active_group is not None:
                self.active_group = None
                self.status_msg = "Returned to CORE modules"
        elif key in ("UP", "k"):
            self.move_cursor(-1)
        elif key in ("DOWN", "j"):
            self.move_cursor(1)
        elif key == "LEFT":
            if self.active_tab == "core" and self.active_group is not None:
                self.active_group = None
                self.status_msg = "Returned to CORE modules"
            else:
                self.adjust_context_knob(-1)
        elif key == "RIGHT":
            item = self.selected_item()
            if item and item["kind"] == "group":
                self.active_group = item["group"]["id"]
                self.status_msg = f"MODULE CORE / {self.active_group}  (←/Esc: back | Space: toggle)"
            else:
                self.adjust_context_knob(1)
        elif key in ("TAB", "\t"):
            self.switch_tab(self.tab_idx + 1)
        elif key == "BTAB":
            self.switch_tab(self.tab_idx - 1)
        elif isinstance(key, str) and key.isdigit() and 1 <= int(key) <= len(self.tabs):
            self.switch_tab(int(key) - 1)
        elif key == " ":
            self.toggle_selected()
        elif key in ("ENTER", "\n", "\r"):
            item = self.selected_item()
            if item and item["kind"] == "group":
                self.active_group = item["group"]["id"]
                self.status_msg = f"MODULE CORE / {self.active_group}  (←/Esc: back | Space: toggle)"
            else:
                self.toggle_selected()
        elif key in ("p", "P") and self.active_tab in self.catalog["packs"]:
            self.toggle_pack(self.active_tab)
        elif key in ("m", "M"):
            self.cycle_adapter()
        elif key == "/":
            self.modal = "search"
        elif key in ("n", "N"):
            if self.active_tab == "rules":
                self.open_add_rule()
            else:
                self.open_craft_skill()
        elif key in ("d", "D"):
            self.delete_selected()
        elif key in ("e", "E"):
            self.open_edit_context()
        elif key in ("a", "A"):
            self.open_apply_preview()
        elif key == "?":
            self.modal = "help"


def _clip(text, width):
    """Clip text to at most width characters with a single-char ellipsis if needed."""
    if width <= 0:
        return ""
    if len(text) <= width:
        return text
    if width == 1:
        return text[:1]
    return text[:width - 1] + "…"


def _pad(text, width):
    """Pad or clip text to exact column width."""
    s = _clip(text, width)
    return s + " " * max(0, width - len(s))


def _mana_bar(ratio, width=16):
    """Render an RPG Context Mana bar of fixed width."""
    filled = max(0, min(width, int(round(ratio * width))))
    return "[" + "█" * filled + "░" * (width - filled) + "]"


def _format_tab_labels(state, compact=False):
    """Return formatted tab pills with live counts and active pack stars."""
    disabled = set(state.loadout["disabled_skills"])
    out = []
    for idx, tab in enumerate(state.tabs, 1):
        if tab == "core":
            if compact:
                label = f"{idx}:CORE"
            else:
                total = len(state.catalog["core"])
                on = sum(1 for s in state.catalog["core"] if s["name"] not in disabled)
                label = f"[{idx}] CORE {on}/{total}"
        elif tab in state.catalog["packs"]:
            skills = state.catalog["packs"][tab]["skills"]
            active = tab in state.loadout["packs"]
            star = "★" if active else ""
            if compact:
                short_pack = "GO" if tab == "golang" else tab.upper()
                label = f"{idx}:{short_pack}{star}"
            else:
                on = sum(1 for s in skills if s["name"] not in disabled) if active else 0
                label = f"[{idx}] {tab.upper()} {on}/{len(skills)}{star}"
        elif tab == "custom":
            label = f"{idx}:CUSTOM" if compact else f"[{idx}] CUSTOM({len(state.loadout['custom_skills'])})"
        elif tab == "rules":
            if compact:
                label = f"{idx}:RULES"
            else:
                on = sum(1 for d in ld.RULE_DEFS if state.loadout["rules"].get(d["key"], True))
                label = f"[{idx}] RULES {on}/{len(ld.RULE_DEFS)}"
        elif tab == "context":
            label = f"{idx}:CTX" if compact else f"[{idx}] CTX"
        else:
            label = f"{idx}:BUILDS" if compact else f"[{idx}] BUILDS"
        out.append((idx - 1 == state.tab_idx, label))
    return out


def _build_tab_segments(state, compact=False):
    """Build [(text, style)] segments for the tab bar."""
    sep = " " if compact else "  "
    segs = [(" ", "normal")]
    labels = _format_tab_labels(state, compact=compact)
    for i, (active, lbl) in enumerate(labels):
        if active:
            segs.append((f"▸ {lbl} ◂", "selected"))
        else:
            segs.append((lbl, "good" if "★" in lbl else "normal"))
        if i + 1 < len(labels):
            segs.append((sep, "normal"))
    return segs


def _render_left_pane(state, width, height):
    """Build rows [(text, style)] for the left NERV // MAGI module or skill list."""
    rows = []
    tab = state.active_tab
    if tab in state.catalog["packs"]:
        is_on = tab in state.loadout["packs"]
        rows.append((_pad(f" PACK: {tab.upper()} [{'ON' if is_on else 'OFF'}]  (P: toggle)", width),
                     "good" if is_on else "warn"))
    elif tab == "core":
        if state.search_query.strip():
            rows.append((_pad(f" CORE SEARCH  /{state.search_query}", width), "title"))
        elif state.active_group:
            rows.append((_pad(f" ◀ CORE / {state.active_group}  (←/Esc:back)", width), "title"))
        else:
            rows.append((_pad(" CORE MODULES (Enter/→:open Spc:all)", width), "title"))
    elif tab == "custom":
        rows.append((_pad(" CUSTOM SKILLS  (N: new  D: del)", width), "custom"))
    elif tab == "rules":
        rows.append((_pad(" RULES & GUARDS  (N: add custom)", width), "title"))
    elif tab == "context":
        rows.append((_pad(" CONTEXT & MEMORY  (←/→: adjust)", width), "title"))
    else:
        rows.append((_pad(" BUILD PRESETS  (Space/Enter: equip)", width), "title"))
    rows.append(("─" * width, "border"))

    synergy_lines = []
    if tab in state.catalog["packs"]:
        synergy_lines = state.catalog["packs"][tab].get("synergies", [])[:2]
    reserve_footer = (len(synergy_lines) + 2) if synergy_lines else 0
    list_h = max(1, height - len(rows) - reserve_footer)
    items = state.items_for_tab()
    ckey = state._cursor_key()
    cur = state.cursors.get(ckey, 0)
    scroll = state.scrolls.get(ckey, 0)
    if cur < scroll:
        scroll = cur
    elif cur >= scroll + list_h:
        scroll = cur - list_h + 1
    state.scrolls[ckey] = max(0, scroll)

    if not items:
        empty_msg = " (no skills match filter)" if state.search_query else " (empty — press N to create)"
        rows.append((_pad(empty_msg, width), "dim"))
    else:
        for i in range(scroll, min(len(items), scroll + list_h)):
            item = items[i]
            sel = (i == cur)
            prefix = "▶ " if sel else "  "
            kind = item["kind"]
            if kind == "group":
                grp = item["group"]
                skills = grp["skills"]
                on_cnt = sum(1 for s in skills if state.is_skill_equipped(s))
                tok_sum = sum(s["catalog_tokens"] for s in skills if state.is_skill_equipped(s))
                dot = "[●]" if on_cnt == len(skills) else ("[○]" if on_cnt == 0 else "[◐]")
                right = f"{on_cnt}/{len(skills)} ~{tok_sum}t"
                name_w = max(4, width - len(prefix) - len(dot) - len(right) - 4)
                line = f"{prefix}▸{dot} {_pad(grp['id'], name_w)} {right}"
                style = "selected" if sel else ("good" if on_cnt == len(skills) else ("warn" if on_cnt else "dim"))
            elif kind in ("skill", "custom_skill"):
                sk = item["skill"]
                eq = state.is_skill_equipped(sk)
                dot = "[●]" if eq else "[○]"
                cost = f"~{sk['catalog_tokens']}t"
                name_w = max(4, width - len(prefix) - len(dot) - len(cost) - 3)
                line = f"{prefix}{dot} {_pad(sk['name'], name_w)} {cost}"
                style = "selected" if sel else ("custom" if kind == "custom_skill" else ("good" if eq else "dim"))
            elif kind == "rule":
                r = item["rule"]
                on = state.loadout["rules"].get(r["key"], r["default"])
                tag = "[ON] " if on else "[OFF]"
                line = f"{prefix}{tag} {r['label']}"
                style = "selected" if sel else ("good" if on else "warn")
            elif kind == "custom_rule":
                line = f"{prefix}[✦] {item['text']}"
                style = "selected" if sel else "custom"
            elif kind == "context_knob":
                k = item["knob"]
                val = state.loadout["context"].get(k["key"], k["default"])
                right = f"<{val}{k['unit'][0]}>"
                lbl_w = max(4, width - len(prefix) - len(right) - 2)
                line = f"{prefix}{_pad(k['label'], lbl_w)} {right}"
                style = "selected" if sel else "normal"
            elif kind == "working_context":
                wc_lines = len(state.working_context.splitlines()) if state.working_context else 0
                wc_cap = state.loadout["context"].get("working_context_max_lines", 50)
                line = f"{prefix}[E] working-context.md ({wc_lines}/{wc_cap}L)"
                style = "selected" if sel else ("warn" if wc_lines > wc_cap else "good")
            else:
                p = item["preset"]
                mark = "★ " if state.loadout.get("preset") == p["id"] else "  "
                line = f"{prefix}{mark}{p['name']}"
                style = "selected" if sel else ("good" if mark.strip() else "normal")
            rows.append((_pad(line, width), style))

    while len(rows) < height - reserve_footer:
        rows.append((" " * width, "normal"))
    if synergy_lines:
        rows.append((_pad("─ SYNERGIES " + "─" * max(0, width - 12), width), "border"))
        for syn in synergy_lines:
            rows.append((_pad(f" ✦ {syn}", width), "custom"))
    return rows[:height]


def _wrap_block(text, width, indent=" "):
    """Wrap text into indented lines fitting width."""
    inner = max(8, width - len(indent))
    wrapped = textwrap.wrap(text or "", width=inner) or [""]
    return [indent + line for line in wrapped]


def _render_right_pane(state, width, height):
    """Build rows [(text, style)] for the right RPG Inspector Card pane."""
    rows = []
    item = state.selected_item()
    if item is None:
        rows.append((_pad(" ◆ INSPECTOR", width), "accent"))
        rows.append(("─" * width, "dim"))
        if state.active_tab == "custom":
            for line in _wrap_block(
                "No custom skills yet. Press N to open the Skill Forge and craft a "
                "validated project-specific SKILL.md.", width
            ):
                rows.append((_pad(line, width), "normal"))
        else:
            rows.append((_pad(" No item selected.", width), "dim"))
        while len(rows) < height:
            rows.append((" " * width, "normal"))
        return rows[:height]

    kind = item["kind"]
    if kind == "group":
        grp = item["group"]
        skills = grp["skills"]
        on_cnt = sum(1 for s in skills if state.is_skill_equipped(s))
        cat_tok = sum(s["catalog_tokens"] for s in skills if state.is_skill_equipped(s))
        body_tok = sum(s["body_tokens"] for s in skills)
        badge = f"[{on_cnt}/{len(skills)} ON]"
        title_w = max(6, width - len(badge) - 5)
        mod_title = f"MODULE: {grp['id']} — {grp['title']}"
        rows.append((_pad(f" ◆ {_pad(mod_title, title_w)} {badge} ", width),
                     "good" if on_cnt == len(skills) else ("warn" if on_cnt else "dim")))
        rows.append((_pad(f" Branch: CORE | Catalog: ~{cat_tok} tok | Body: ~{body_tok} tok", width), "title"))
        rows.append(("─" * width, "border"))
        for line in _wrap_block(grp["description"], width):
            rows.append((_pad(line, width), "normal"))
        rows.append((" " * width, "normal"))
        rows.append((_pad(" CONTAINS (Enter/→: drill in | Space: toggle module):", width), "title"))
        for sk in skills:
            if len(rows) >= height:
                break
            eq = state.is_skill_equipped(sk)
            dot = "[●]" if eq else "[○]"
            rows.append((_pad(f"   {dot} {sk['name']:<22s} ~{sk['catalog_tokens']} tok", width),
                         "good" if eq else "dim"))
    elif kind in ("skill", "custom_skill"):
        sk = item["skill"]
        eq = state.is_skill_equipped(sk)
        badge = "[EQUIPPED]" if eq else "[OFF]"
        icon = "✦" if kind == "custom_skill" else ("★" if sk["branch"] != "core" else "◆")
        title_w = max(6, width - len(badge) - 5)
        rows.append((_pad(f" {icon} {_pad(sk['name'].upper(), title_w)} {badge} ", width),
                     "good" if eq else "warn"))
        inv = "Explicit-Only" if sk.get("disable_model_invocation") else "Auto-Trigger"
        meta = f" Branch: {sk['branch'].upper()} | Module: {sk['category']} | {inv}"
        rows.append((_pad(meta, width), "title"))
        cost = f" Prompt Cost: ~{sk['catalog_tokens']} tok  |  On-Demand Body: ~{sk['body_tokens']} tok"
        rows.append((_pad(cost, width), "dim"))
        rows.append(("─" * width, "dim"))
        rows.append((_pad(" WHAT IT DOES (Trigger & Scope):", width), "accent"))
        for line in _wrap_block(sk["description"], width):
            rows.append((_pad(line, width), "normal"))
        rows.append((" " * width, "normal"))
        rows.append((_pad(" PROCEDURE HIGHLIGHTS:", width), "accent"))
        steps = sk.get("procedure_steps") or []
        for idx, step in enumerate(steps[:5], 1):
            for sline in _wrap_block(f"{idx}. {step}", width):
                if len(rows) < height:
                    rows.append((_pad(sline, width), "normal"))
    elif kind == "rule":
        r = item["rule"]
        on = state.loadout["rules"].get(r["key"], r["default"])
        rows.append((_pad(f" ◆ RULE: {r['label']}  [{'ON' if on else 'OFF'}]", width),
                     "good" if on else "warn"))
        rows.append(("─" * width, "dim"))
        for line in _wrap_block(r["description"], width):
            rows.append((_pad(line, width), "normal"))
        rows.append((" " * width, "normal"))
        for line in _wrap_block(
            "Written to .agent-workflow/LOADOUT.md and persisted in .agent-workflow/loadout.json. "
            "Press Space to toggle, or N to add a custom project rule.", width
        ):
            rows.append((_pad(line, width), "dim"))
    elif kind == "custom_rule":
        rows.append((_pad(" ✦ CUSTOM PROJECT RULE", width), "custom"))
        rows.append(("─" * width, "dim"))
        for line in _wrap_block(item["text"], width):
            rows.append((_pad(line, width), "normal"))
        rows.append((" " * width, "normal"))
        rows.append((_pad(" Press D to delete or N to add another rule.", width), "dim"))
    elif kind == "context_knob":
        k = item["knob"]
        val = state.loadout["context"].get(k["key"], k["default"])
        rows.append((_pad(f" ◆ {k['label']}  [{val} {k['unit']}]", width), "accent"))
        rows.append(("─" * width, "dim"))
        for line in _wrap_block(k["description"], width):
            rows.append((_pad(line, width), "normal"))
        rows.append((" " * width, "normal"))
        choices = "  ".join(f"[{c}]" if c == val else str(c) for c in k["choices"])
        rows.append((_pad(f" Steps (←/→): {choices}", width), "good"))
    elif kind == "working_context":
        wc_lines = state.working_context.splitlines() if state.working_context else []
        wc_cap = state.loadout["context"].get("working_context_max_lines", 50)
        rows.append((_pad(f" ◆ .project-context/working-context.md ({len(wc_lines)}/{wc_cap} lines)", width),
                     "warn" if len(wc_lines) > wc_cap else "good"))
        rows.append(("─" * width, "dim"))
        rows.append((_pad(" Press Enter or E to open the built-in line editor.", width), "accent"))
        for ln in wc_lines[:max(1, height - 4)]:
            rows.append((_pad(" " + ln, width), "normal"))
    elif kind == "preset":
        p = item["preset"]
        active = state.loadout.get("preset") == p["id"]
        rows.append((_pad(f" ★ BUILD: {p['name']} {'[ACTIVE]' if active else ''}", width), "good"))
        rows.append(("─" * width, "dim"))
        for line in _wrap_block(p["tagline"], width):
            rows.append((_pad(line, width), "normal"))
        packs_txt = "all packs" if p["packs"] == "all" else (", ".join(p["packs"]) or "none (core only)")
        core_txt = "all core skills" if p["enabled_core"] is None else f"{len(p['enabled_core'])} essential core skills"
        rows.append((" " * width, "normal"))
        rows.append((_pad(f" Core:  {core_txt}", width), "accent"))
        rows.append((_pad(f" Packs: {packs_txt}", width), "accent"))
        rows.append((" " * width, "normal"))
        rows.append((_pad(" Press Space or Enter to equip this build.", width), "dim"))

    while len(rows) < height:
        rows.append((" " * width, "normal"))
    return rows[:height]


def _render_magi_apply_result(state, inner):
    """Build title and multi-segment body rows for the 3-node MAGI post-apply modal."""
    d = state.modal_data
    stage = d.get("stage", 3)
    rep = d["report"]
    conflicts = rep.get("conflicts", [])
    has_conflicts = bool(conflicts)

    if stage < 3:
        title = "MAGI // APPLYING LOADOUT..."
    elif has_conflicts:
        title = "MAGI // CONFLICT DETECTED"
    else:
        title = "MAGI // 3/3 ACCEPTED"

    nodes = [
        (
            "MELCHIOR-1",
            ("[  ACCEPT   ]", "good") if stage >= 1 else ("[COMPUTING...]", "warn"),
        ),
        (
            "BALTHASAR-2",
            ("[ CONFLICT  ]", "error") if (stage >= 2 and has_conflicts)
            else (("[  ACCEPT   ]", "good") if stage >= 2 else ("[COMPUTING...]", "warn")),
        ),
        (
            "CASPER-3",
            ("[  REVIEW   ]", "warn") if (stage >= 3 and has_conflicts)
            else (("[  ACCEPT   ]", "good") if stage >= 3 else ("[COMPUTING...]", "warn")),
        ),
    ]

    pad_left = max(0, (inner - 55) // 2)
    card_rows = [[] for _ in range(4)]
    for idx, (node_name, (badge, style)) in enumerate(nodes):
        badge_cell = f" {badge}" if len(badge) == 14 else f"{badge:^15s}"
        lines = (
            "┌───────────────┐",
            f"│{node_name:^15s}│",
            f"│{badge_cell}│",
            "└───────────────┘",
        )
        for r_i, line in enumerate(lines):
            if idx == 0 and pad_left:
                card_rows[r_i].append((" " * pad_left, "normal"))
            if idx > 0:
                card_rows[r_i].append(("  ", "normal"))
            card_rows[r_i].append((line, style))

    body = list(card_rows)
    body.append(("─" * inner, "border"))
    if stage < 3:
        body.extend([
            (" Synchronizing loadout with target project... (any key to skip)", "warn"),
            ("", "normal"),
            ("", "normal"),
        ])
    else:
        status_line = (
            (f" STATUS: CONFLICT DETECTED ({len(conflicts)} files kept as is)", "error")
            if has_conflicts
            else (" STATUS: 3/3 ACCEPTED — LOADOUT DEPLOYED", "good")
        )
        diff_line = (
            f" FILES:  +{len(rep['created'])} created  ~{len(rep['updated'])} updated  "
            f"-{len(rep['removed'])} removed  ={rep['unchanged']} same",
            "title",
        )
        body.extend([
            status_line,
            diff_line,
            (" Press any key to continue...", "dim"),
        ])
    return title, body


def _render_modal_box(state, width, height):
    """Build centered modal rows [(row_idx, col_idx, segments)] or empty list."""
    if not state.modal:
        return []
    box_w = min(max(44, width - 8), 76)
    inner = box_w - 4
    body = []
    title = ""
    if state.modal == "craft_skill":
        d = state.modal_data
        title = "SKILL FORGE — CRAFT CUSTOM SKILL"
        f = d["field"]
        inv = "Explicit-Only (disable-model-invocation: true)" if d["disable_model_invocation"] else "Auto-Trigger"
        body = [
            (f"{'▶' if f == 0 else ' '} Slug (kebab-case): {d['name']}", "selected" if f == 0 else "normal"),
            (f"{'▶' if f == 1 else ' '} Trigger/Desc:      {d['description']}", "selected" if f == 1 else "normal"),
            (f"{'▶' if f == 2 else ' '} Invocation (Spc):  {inv}", "selected" if f == 2 else "normal"),
            (f"{'▶' if f == 3 else ' '} Steps (;-sep):     {d['procedure']}", "selected" if f == 3 else "normal"),
            ("", "normal"),
            (f"{'▶' if f == 4 else ' '} [ SAVE CUSTOM SKILL ]  (Tab: next | Enter: save | Esc: cancel)",
             "good" if f == 4 else "accent"),
        ]
        for err in d.get("errors", [])[:3]:
            body.append((f" ! {err}", "error"))
    elif state.modal == "add_rule":
        d = state.modal_data
        title = "ADD CUSTOM PROJECT RULE"
        body = [
            (" Rule written to .agent-workflow/LOADOUT.md:", "accent"),
            (f" > {d['text']}_", "selected"),
            (" Enter: save | Esc: cancel", "dim"),
        ]
        if d.get("error"):
            body.append((f" ! {d['error']}", "error"))
    elif state.modal == "edit_context":
        d = state.modal_data
        title = "WORKING-CONTEXT.MD EDITOR (Enter: edit | N: new | D: del | S: save | Esc: cancel)"
        lines = d["lines"]
        cap = state.loadout["context"].get("working_context_max_lines", 50)
        body.append((f" Lines: {len(lines)}/{cap}", "warn" if len(lines) > cap else "good"))
        visible = max(3, min(10, height - 10))
        start = max(0, d["cursor"] - visible + 1)
        for idx in range(start, min(len(lines), start + visible)):
            sel = idx == d["cursor"]
            txt = d["buf"] + "_" if (sel and d["editing"]) else lines[idx]
            body.append((f"{'▶' if sel else ' '} {idx + 1:2d}| {txt}", "selected" if sel else "normal"))
    elif state.modal == "apply_preview":
        p = state.modal_data["preview"]
        checks, (overall_lbl, overall_style) = state.health_checks(preview=p)
        title = "APPLY LOADOUT — DIFF PREVIEW"
        packs_txt = ", ".join(p["packs"]) or "none (core only)"
        body = [
            (f" Target:   {state.target}", "title"),
            (f" Adapter:  {p['adapter']}   |   Packs: {packs_txt}   |   Status: [{overall_lbl}]", overall_style),
            ("─" * (box_w - 4), "border"),
        ]
        for chk in checks:
            body.append((f" [{chk['state']:<8s}] {chk['name']:<8s} — {chk['detail']}", chk["style"]))
        body += [
            ("─" * (box_w - 4), "border"),
            (f" Files:    +{len(p['created'])} created  ~{len(p['updated'])} updated  "
             f"-{len(p['removed'])} removed  ={p['unchanged']} same  !{len(p['conflicts'])} conflicts",
             "error" if p["conflicts"] else "good"),
            (" ▶ [ENTER / Y] APPLY TO PROJECT   [ESC / N] CANCEL", "good"),
        ]
    elif state.modal == "apply_result":
        title, body = _render_magi_apply_result(state, inner)
    elif state.modal == "search":
        title = "FILTER SKILLS (/)"
        body = [(f" Query: {state.search_query}_", "selected"), (" Enter: keep filter | Esc: clear", "dim")]
    elif state.modal == "help":
        title = "CONTROLS"
        body = [
            (" ↑/↓ or j/k    Move selection      |  Enter / →     Open group / toggle", "normal"),
            (" ← / Esc       Back to groups      |  Space         Toggle skill / group", "normal"),
            (" 1..9 / Tab    Switch tab          |  P             Toggle active pack", "normal"),
            (" M             Cycle adapter       |  ←/→           Adjust context slider", "normal"),
            (" N             New skill / rule    |  D             Delete custom entry", "normal"),
            (" E             Edit working ctx    |  /             Filter all skills", "normal"),
            (" A             Preview & Apply     |  Q             Quit", "normal"),
        ]
    box_h = min(height - 2, len(body) + 4)
    top = max(1, (height - box_h) // 2)
    left = max(1, (width - box_w) // 2)
    t_str = _clip(f" {title} ", box_w - 4)
    out = [(top, left, [("┏━" + t_str + "━" * max(0, box_w - 3 - len(t_str)) + "┓", "border")])]
    for idx, row_item in enumerate(body[:box_h - 2], 1):
        if isinstance(row_item, list):
            inner_segs = _fit_segments(row_item, inner)
        else:
            text, style = row_item
            inner_segs = [(_pad(text, inner), style)]
        out.append((top + idx, left, [("┃ ", "border"), *inner_segs, (" ┃", "border")]))
    out.append((top + box_h - 1, left, [("┗" + "━" * (box_w - 2) + "┛", "border")]))
    return out


def _fit_segments(segments, width):
    """Clip or pad a list of (text, style) segments so total character length equals width."""
    out = []
    remaining = width
    for text, style in segments:
        if remaining <= 0:
            break
        if len(text) <= remaining:
            if text:
                out.append((text, style))
            remaining -= len(text)
        else:
            out.append((text[:remaining], style))
            remaining = 0
    if remaining > 0:
        out.append((" " * remaining, "normal"))
    return out


def _overlay_modal_segments(row_segs, col_idx, modal_segs, width):
    """Replace columns in row_segs starting at col_idx with modal_segs [(text, style)]."""
    flat_chars = []
    for seg_text, seg_style in row_segs:
        for ch in seg_text:
            flat_chars.append((ch, seg_style))
    while len(flat_chars) < width:
        flat_chars.append((" ", "normal"))
    pos = col_idx
    for seg_text, seg_style in modal_segs:
        for ch in seg_text:
            if 0 <= pos < width:
                flat_chars[pos] = (ch, seg_style)
            pos += 1
    merged = []
    for ch, st in flat_chars[:width]:
        if merged and merged[-1][1] == st:
            merged[-1] = (merged[-1][0] + ch, st)
        else:
            merged.append((ch, st))
    return merged


def render_styled_frame(state, width=100, height=30):
    """Render the Evangelion-styled TUI frame as rows of [(text_segment, style)]."""
    width = max(44, width)
    height = max(14, height)
    inner = width - 2
    budget = state.budget()
    _checks, (overall_lbl, overall_style) = state.health_checks()
    mana_style = "good" if budget["status"] == "green" else ("warn" if budget["status"] == "yellow" else "error")

    title_left = f" MY_WORKFLOW // LOADOUT v{state.version}"
    right_tag = f"[{overall_lbl}] "
    max_t = max(10, inner - len(title_left) - len(right_tag) - 11)
    target_str = str(state.target)
    if len(target_str) > max_t:
        target_str = "…" + target_str[-(max_t - 1):]
    mid_target = f"  TARGET: {target_str}"
    gap1 = " " * max(1, inner - len(title_left) - len(mid_target) - len(right_tag))
    hud1 = _fit_segments([(title_left, "title"), (mid_target, "normal"), (gap1 + right_tag, overall_style)], inner)

    mana_tok = f"{budget['total_startup_tokens'] / 1000:.1f}k"
    pct = int(round(budget["fill_ratio"] * 100))
    bar = _mana_bar(budget["fill_ratio"], width=12 if width >= 92 else 8)
    dirty_tag = "*" if state.dirty else ""
    hud2_left = f" ADAPTER:[{state.loadout['adapter']}]{dirty_tag}  BUILD:<{state.loadout['preset']}>  "
    hud2_ctx = f"CONTEXT:{bar} {pct}% ({mana_tok} tok)"
    hud2 = _fit_segments([(hud2_left, "title"), (hud2_ctx, mana_style)], inner)

    tab_segs = _build_tab_segments(state, compact=False)
    if sum(len(text) for text, _ in tab_segs) > inner:
        tab_segs = _build_tab_segments(state, compact=True)
    tabs_row = _fit_segments(tab_segs, inner)

    rows = [
        [("┏" + "━" * inner + "┓", "border")],
        [("┃", "border"), *hud1, ("┃", "border")],
        [("┃", "border"), *hud2, ("┃", "border")],
        [("┣" + "━" * inner + "┫", "border")],
        [("┃", "border"), *tabs_row, ("┃", "border")],
    ]

    # Split arena height: total - 6 header rows - 3 footer rows = height - 9
    body_h = max(4, height - 9)
    left_w = max(22, min(42, (inner - 1) * 42 // 100))
    right_w = max(16, inner - left_w - 1)
    rows.append([("┣" + "━" * left_w + "┳" + "━" * right_w + "┫", "border")])

    left_rows = _render_left_pane(state, left_w, body_h)
    right_rows = _render_right_pane(state, right_w, body_h)
    for (ltxt, lstyle), (rtxt, rstyle) in zip(left_rows, right_rows):
        rows.append([
            ("┃", "border"),
            (_pad(ltxt, left_w), lstyle),
            ("┃", "border"),
            (_pad(rtxt, right_w), rstyle),
            ("┃", "border"),
        ])

    rows.append([("┣" + "━" * left_w + "┻" + "━" * right_w + "┫", "border")])
    rows.append([("┃", "border"), (_pad(f" {state.status_msg}", inner), "title"), ("┃", "border")])
    rows.append([("┗" + "━" * inner + "┛", "border")])

    rows = rows[:height]
    while len(rows) < height:
        rows.append([(" " * width, "normal")])

    for r_idx, c_idx, msegs in _render_modal_box(state, width, height):
        if 0 <= r_idx < len(rows):
            rows[r_idx] = _overlay_modal_segments(rows[r_idx], c_idx, msegs, width)
    return rows


def render_frame(state, width=100, height=30):
    """Render the full NERV // MAGI TUI frame as a list of (text, style) lines."""
    styled = render_styled_frame(state, width=width, height=height)
    out = []
    for row in styled:
        text = "".join(seg for seg, _ in row)
        dom = next((st for _, st in row if st not in ("normal", "border")), "border")
        out.append((text, dom))
    return out


def _decode_curses_key(ch):
    """Map a curses getch() key code to a normalized TuiState key token."""
    mapping = {
        curses.KEY_UP: "UP",
        curses.KEY_DOWN: "DOWN",
        curses.KEY_LEFT: "LEFT",
        curses.KEY_RIGHT: "RIGHT",
        curses.KEY_BTAB: "BTAB",
        curses.KEY_BACKSPACE: "BACKSPACE",
        127: "BACKSPACE",
        8: "BACKSPACE",
        9: "TAB",
        10: "ENTER",
        13: "ENTER",
        27: "ESC",
    }
    if ch in mapping:
        return mapping[ch]
    if 32 <= ch <= 126:
        return chr(ch)
    return None


def _draw_curses(stdscr, state):
    """Draw the current TuiState into a curses window with per-segment MAGI colors."""
    stdscr.erase()
    height, width = stdscr.getmaxyx()
    if width < 46 or height < 15:
        msg = f"Resize terminal >= 46x15 (now {width}x{height})"
        try:
            stdscr.addnstr(0, 0, msg, max(1, width - 1))
        except curses.error:
            pass
        stdscr.refresh()
        return

    style_map = {
        "normal": curses.A_NORMAL,
        "dim": curses.color_pair(7) if curses.COLORS >= 256 else curses.A_DIM,
        "border": curses.color_pair(1) | curses.A_BOLD,
        "accent": curses.color_pair(1) | curses.A_BOLD,
        "title": curses.color_pair(8) | curses.A_BOLD,
        "good": curses.color_pair(2) | curses.A_BOLD,
        "warn": curses.color_pair(3) | curses.A_BOLD,
        "error": curses.color_pair(4) | curses.A_BOLD,
        "custom": curses.color_pair(5) | curses.A_BOLD,
        "selected": curses.color_pair(6) | curses.A_BOLD,
    }
    max_w = max(44, width - 1)
    rows = render_styled_frame(state, width=max_w, height=height)
    for row_idx, row_segs in enumerate(rows):
        col = 0
        for seg, style in row_segs:
            if col >= max_w:
                break
            attr = style_map.get(style, curses.A_NORMAL)
            try:
                stdscr.addnstr(row_idx, col, seg, max_w - col, attr)
            except curses.error:
                pass
            col += len(seg)
    stdscr.refresh()


def run_curses(state):
    """Launch the interactive NERV // MAGI curses main loop for state."""
    def _loop(stdscr):
        curses.curs_set(0)
        curses.start_color()
        curses.use_default_colors()
        if curses.COLORS >= 256:
            curses.init_pair(1, 208, -1)   # NERV Orange border/accents
            curses.init_pair(2, 46, -1)    # Phosphor Green ACCEPT/EQUIPPED
            curses.init_pair(3, 214, -1)   # Amber CAUTION
            curses.init_pair(4, 196, -1)   # Emergency Crimson Red
            curses.init_pair(5, 51, -1)    # Pattern Blue Cyan (Custom/Synergies)
            curses.init_pair(6, 16, 208)   # Selected: Black on vivid NERV Orange
            curses.init_pair(7, 244, -1)   # Dim slate
            curses.init_pair(8, 220, -1)   # Bright Amber-Gold Title
        else:
            curses.init_pair(1, curses.COLOR_YELLOW, -1)
            curses.init_pair(2, curses.COLOR_GREEN, -1)
            curses.init_pair(3, curses.COLOR_YELLOW, -1)
            curses.init_pair(4, curses.COLOR_RED, -1)
            curses.init_pair(5, curses.COLOR_CYAN, -1)
            curses.init_pair(6, curses.COLOR_BLACK, curses.COLOR_YELLOW)
            curses.init_pair(7, curses.COLOR_WHITE, -1)
            curses.init_pair(8, curses.COLOR_YELLOW, -1)
        stdscr.keypad(True)
        while not state.quit_requested:
            _draw_curses(stdscr, state)
            if state.modal == "apply_result" and state.modal_data.get("stage", 3) < 3:
                stdscr.timeout(250)
            else:
                stdscr.timeout(-1)
            ch = stdscr.getch()
            if ch == -1:
                state.advance_apply_animation()
                continue
            if ch == curses.KEY_RESIZE:
                continue
            key = _decode_curses_key(ch)
            if key is not None:
                state.handle_key(key)

    curses.wrapper(_loop)


def main(argv=None):
    """CLI entrypoint for the Tactical Loadout Forge TUI and preset/snapshot modes."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", type=Path, default=Path.cwd(),
                        help="Target project directory (default: current directory)")
    parser.add_argument("--adapter", choices=sorted(inst.ADAPTERS), default=None,
                        help="Override host adapter")
    parser.add_argument("--preset", choices=[p["id"] for p in ld.PRESETS], default=None,
                        help="Equip a named build preset before launching or applying")
    parser.add_argument("--apply", action="store_true",
                        help="Apply the configured/preset loadout non-interactively and exit")
    parser.add_argument("--list-presets", action="store_true",
                        help="List available RPG build presets with startup token costs")
    parser.add_argument("--snapshot", action="store_true",
                        help="Print one rendered TUI frame to stdout and exit")
    parser.add_argument("--width", type=int, default=100, help="Snapshot width (default: 100)")
    parser.add_argument("--height", type=int, default=28, help="Snapshot height (default: 28)")
    parser.add_argument("--json", action="store_true", dest="as_json",
                        help="Emit JSON output for --apply or --list-presets")
    args = parser.parse_args(argv)

    target = args.target.expanduser().resolve()
    if not target.is_dir():
        parser.error(f"--target must be a directory: {target}")

    state = TuiState(target, kit=KIT, adapter=args.adapter)
    if args.list_presets:
        rows = []
        for p in ld.PRESETS:
            cand = ld.apply_preset(state.loadout, p["id"], state.catalog, kit=KIT)
            b = ld.compute_budget(cand, state.catalog, state.working_context, kit=KIT)
            rows.append({"id": p["id"], "name": p["name"], "packs": cand["packs"],
                         "startup_tokens": b["total_startup_tokens"], "tagline": p["tagline"]})
        if args.as_json:
            print(json.dumps(rows, indent=2, ensure_ascii=False))
        else:
            for r in rows:
                packs = ",".join(r["packs"]) or "core"
                print(f"  {r['id']:15s}  [{packs:10s}]  ~{r['startup_tokens']} tok  — {r['tagline']}")
        return 0

    if args.preset:
        state.loadout = ld.apply_preset(state.loadout, args.preset, state.catalog, kit=KIT)
        state.dirty = True

    if args.apply:
        report = ld.apply_loadout(target, state.loadout, kit=KIT, working_context_text=state.working_context)
        if args.as_json:
            print(json.dumps(report, indent=2, ensure_ascii=False))
        else:
            packs_tag = f" [packs: {', '.join(report['packs'])}]" if report["packs"] else ""
            print(f"Equipped '{state.loadout['preset']}' ({report['adapter']}{packs_tag}): "
                  f"+{len(report['created'])} ~{len(report['updated'])} -{len(report['removed'])} "
                  f"({len(report['conflicts'])} conflicts)")
        return 1 if report["conflicts"] else 0

    if args.snapshot:
        for line, _ in render_frame(state, width=args.width, height=args.height):
            print(line)
        return 0

    run_curses(state)
    return 0


if __name__ == "__main__":
    sys.exit(main())

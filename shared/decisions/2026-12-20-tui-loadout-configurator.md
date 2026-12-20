# Terminal RPG loadout configurator and declarative project loadouts

- Date: 2026-12-20
- Rule: `kit/loadout.py`, `kit/tui.py`, `bin/my-workflow`, `kit/install.py` (`--loadout`,
  `disabled_skills`, `custom_skills`, `LOADOUT.md`), `shared/INSTALL.md`.
- Failure it prevents: configuring per-project skills, domain packs, rules, custom
  `SKILL.md` procedures and context ceilings manually across scattered files — causing
  bloated startup prompts, invalid skill frontmatter or drifted host directories. A
  stdlib-only `curses` TUI with live token budget metering and `.agent-workflow/loadout.json`
  keeps target-project builds reproducible over SSH/tmux without adding runtime dependencies.
- Revisit when: target hosts expose a native portable manifest for per-project skill
  toggling and custom skill generation across all supported adapters.

# Workflow kit context

- Purpose: portable instructions for Codex, Claude Code, Cursor, ZCode, Antigravity
  and OpenCode; version in VERSION (`2.8.0`).
- Canonical policies, skills, profiles and installation guide: shared/ (36 skills,
  incl. tdd, review-triage, git-worktree, agent-tool, handoff, grill-me,
  security-audit; external skill vetting split to shared/THIRD_PARTY_SKILLS.md).
- Opt-in domain packs: packs/ (ml: 4 skills + profile; golang: 3 skills + profile;
  office: 4 skills + profile), disabled by default and enabled via
  `kit/install.py --pack <ml|golang|office|all>`.
- Working mode: per-stage interleaved upfront plan + autonomous execution +
  2-strike hypothesis reset + reuse-before-writing + plan-vs-diff + verify_diff.py
  anti-cheat gate (`--allow-artifacts`, Go `//nolint`/`//nosec`/`//lint:ignore`
  suppressions, `t.Skip`) + stop-on-green / Termination Lag guard
  (shared/WORKFLOW.md, shared/WORK.md, shared/VERIFICATION.md); head + worker
  swarm with <=40-60 line digests (shared/SWARM.md, filtered per host by
  sync_kit.py and kit/install.py).
- Context hygiene: working-context.md <=50 lines, task files <=80 lines, no raw logs
  in head; code map tracked in .project-context/code-map.md (evals/check_code_map.py).
- Generator & validator: sync_kit.py (Codex openai.yaml disable-model-invocation),
  validate_kit.py. Installer & TUI: kit/install.py (hash manifest, seeded checks.json
  & loadout.json, orphan pruning, `--loadout`), kit/loadout.py, kit/tui.py,
  bin/my-workflow (stdlib curses RPG Loadout Forge).
- Canonical hand-edited sources: shared/, packs/, bin/, claude_code_workflow/scripts_folder/
  (incl. verify_diff.py), glm_workflow/agents_folder/,
  antigravity_workflow/agents_folder/, antigravity_workflow/hooks_folder/
  (precommit_guard.py + hooks.example.json), opencode_workflow/, sync_kit.py,
  kit/, validate_kit.py, evals/, tests/.
- Adapter directories (6): codex_workflow/, claude_code_workflow/, cursor_workflow/,
  glm_workflow/, antigravity_workflow/, opencode_workflow/ (200k context cap across
  eligible roles via CONTEXT_LIMIT / --context-limit).
- This repository also uses Codex: AGENTS.md, .agents/skills/, .agent-workflow/,
  .codex/scripts/. Refresh installed copies after canonical changes using
  `python3 -B sync_kit.py --write`; preserve the repository section in AGENTS.md
  and checks.json.
- Local required checks: `python3 -B .agent-workflow/scripts/run_checks.py` runs
  kit consistency and unittest discovery (294 tests); `evals/run.py --check` runs
  104 evals across 25 skills. Python 3.9+, stdlib only.
- Existing CI additionally checks syntax and secrets; SAST is advisory.
- Instructions/catalog tests do not prove model behavior or native host loading.
  SCENARIOS.md contains practical agent evaluations. No application tests live here.
- Private task checkpoints: .project-context/local/tasks/. Legacy memory remains
  ignored; only working-context.md and code-map.md are exempted in .gitignore.

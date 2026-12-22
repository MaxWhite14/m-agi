# Workflow kit context

- Purpose: portable instructions for Codex, Claude Code, Cursor, ZCode, Antigravity
  and OpenCode; version in VERSION (`2.8.0`).
- Canonical policies, skills, profiles and installation guide: shared/ (37 skills,
  incl. tdd, review-triage, git-worktree, agent-tool, handoff, grill-me, m-agi,
  security-audit; external skill vetting in shared/THIRD_PARTY_SKILLS.md).
- Documentation in docs/: HOW_IT_WORKS.md, EXAMPLE_RUN.md, SCENARIOS.md, and
  generated INSTALL.md (from shared/INSTALL.md).
- Opt-in domain packs: packs/ (ml: 4 skills + profile; golang: 3 skills + profile;
  office: 4 skills + profile), enabled via `kit/install.py --pack <ml|golang|office|all>`.
- Working mode: per-stage interleaved upfront plan + autonomous execution +
  2-strike reset + reuse-before-writing + plan-vs-diff + verify_diff.py anti-cheat
  gate + stop-on-green guard (shared/WORKFLOW.md, shared/WORK.md, shared/VERIFICATION.md);
  head + worker swarm with <=40-60 line digests (shared/SWARM.md).
- Context hygiene: working-context.md <=50 lines, task files <=80 lines, no raw logs
  in head; code map tracked in .project-context/code-map.md (evals/check_code_map.py).
- Generator, validator & security scripts: scripts/sync_kit.py,
  scripts/validate_kit.py, scripts/security/ (verify_diff.py, secret_scan.py,
  vet_skill.py, dependency_audit.py, hooks, ci-security.yml).
- Native m-agi runtime & TUI: crates/m-agi/ (Rust ratatui 60 FPS, 8 themes via `/themes` & `/settings`,
  F1..F6: 1:CHAT (`↑/↓` sent-message history) with `Alt+1..9` multi-sessions (`/new`, `/close`, under-chat live status/attention bar),
  `/` slash autocomplete (`/settings`, `/shortcuts`, `/harness`, `/new`, `/close`), `!<script>` green `$ SHELL MODE`,
  blinking `│` caret (`←/→`, `Alt/Ctrl+Arrows` word nav, `Home/End`, `Delete`), Markdown, multi-line `Shift+Enter` & `Ctrl+Delete` shortcuts,
  `[IMAGE_N]`/`[PASTE_N]` chips, multi-page mouse select+copy, `0/N steps`, `❖` subagents, `THINKING`, tools & active chat model telemetry; 2:MAGI 3-node consensus;
  3:SETTINGS (`1:CORE` groups/packs/rules/builds, `2:CTX` theme/limits/timeout, `3:SHORTCUTS` <=3-key recorder,
  `4:MODELS` 9 orchestration roles HEAD/ORCHESTRATOR/SCOUT/DEVELOPER/CHECKER/REVIEWER/MAGI x3 -> 3-level model picker,
  `[roles]` in providers.toml, workers inherit HEAD; not yet exported to harness agents); 4:GUIDE in-terminal manual;
  5:EVOLVE evolved-fix folders Accepted/Reversed/Awaiting (Enter/R -> YES/NO -> DONE, move on folder exit) with ON/OFF switch;
  6:EXP.HARNESS (`1:CORE`, `2:TARGET` `PATH` + `TARGET CLI`, `3:SHOW` + `APPLY`));
  CLI `m-agi install <adapter> [--pack ...]` & `m-agi evolve`; bin/m-agi falls back to kit/tui.py.
- Adapter directories (6) in adapters/: codex, claude_code, cursor, glm,
  antigravity, opencode (200k cap via CONTEXT_LIMIT / --context-limit).
- This repository also uses Codex: AGENTS.md, .agents/skills/, .agent-workflow/,
  .codex/scripts/. Refresh installed copies after canonical changes using
  `python3 -B scripts/sync_kit.py --write`; preserve AGENTS.md repo section & checks.json.
- Local checks: `python3 -B .agent-workflow/scripts/run_checks.py` (kit consistency +
  Python unittests), `evals/run.py --check`, `cargo test --manifest-path Cargo.toml`.
- CI (.github/workflows/ci.yml): validate-kit (Python 3.9/3.12), rust-m-agi
  (fmt/clippy/test/release + tests/test_tui.py), secret-scan, advisory SAST.
- Private task checkpoints: .project-context/local/tasks/ (active handoff:
  .project-context/local/tasks/2026-12-22-handoff-m-agi-dev.md). Only
  working-context.md and code-map.md are exempted in .gitignore.

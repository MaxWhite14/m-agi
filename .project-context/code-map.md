# Code map — built against 1f25bb7570a238f7e0ed30a07ee1b27c2d91e99c

## Module boundaries
- `shared/` — canonical policies, skills (`skills_folder/`), profiles, templates and shared scripts (`scripts/`)
- `codex_workflow/`, `claude_code_workflow/`, `cursor_workflow/`, `glm_workflow/`, `antigravity_workflow/`, `opencode_workflow/` — host adapters
- `kit/` — target-project installer (`install.py`) with manifest tracking
- `evals/` — skill trigger/structure evaluations (`run.py`) and map freshness/existence check (`check_code_map.py`)
- `tests/` — unittest suite for kit generation, validation, installer, OpenCode and security scripts

## Policies & routing
- `shared/WORKFLOW.md:1` — core session agreement — referenced by `AGENTS.md` and `validate_kit.py:403`
- `shared/SWARM.md:1` — head/worker swarm orchestration rules — referenced by `shared/WORKFLOW.md:47`
- `shared/SKILL_ROUTING.md:1` — automatic skill selection policy — referenced by `shared/WORKFLOW.md:13`
- `shared/THIRD_PARTY_SKILLS.md:1` — untrusted external skill vetting and pinning policy — referenced by `shared/SKILL_ROUTING.md:45`

## Entry points
- `sync_kit.py:425` — `sync()`: regenerate 5 generated adapters and local Codex copies — called by `sync_kit.py:474` and `validate_kit.py:454`
- `sync_kit.py:111` — `expected_files()`: canonical-to-adapter file mapping — called by `sync_kit.py:427` and `tests/test_portable_kits.py:11`
- `sync_kit.py:96` — `codex_openai_yaml()`: generate Codex `agents/openai.yaml` honoring `disable-model-invocation` — called by `sync_kit.py:133`
- `sync_kit.py:30` — `filter_swarm_for_host()`: narrow `SWARM.md` `## Host mechanics` per adapter — called by `sync_kit.py:127`
- `sync_kit.py:468` — `main()`: CLI (`--check` / `--write`) for generated kits
- `validate_kit.py:395` — `main()`: kit structure, frontmatter, roles, hook and OpenCode checks — run by `.agent-workflow/checks.json:8`
- `validate_kit.py:303` — `check_antigravity_hook()`: validate Antigravity `PreToolUse` precommit secret hook — called by `validate_kit.py:419`
- `validate_kit.py:320` — `check_hook()`: validate ZCode `PreToolUse` permission hook — called by `validate_kit.py:416`
- `validate_kit.py:348` — `check_opencode()`: validate OpenCode adapter roles and docs — called by `validate_kit.py:460`
- `kit/install.py:61` — `filter_swarm_for_host()`: narrow `SWARM.md` `## Host mechanics` for OpenCode install — called by `kit/install.py:151`
- `kit/install.py:127` — `plan()`: build adapter install plan with manifest and seeded `checks.json` — called by `kit/install.py:281` and `tests/test_install.py:14`
- `kit/install.py:241` — `apply()`: apply planned file updates and safe orphan pruning — called by `kit/install.py:284`
- `kit/install.py:268` — `main()`: idempotent installer CLI
- `opencode_workflow/run.py:184` — `main()`: OpenCode launcher and `--print-config` CLI — tested by `tests/test_opencode_run.py:16`
- `evals/run.py:116` — `main()`: skill trigger, negative and structure eval runner — loads `shared/skills_folder/`
- `evals/check_code_map.py:78` — `main()`: check `.project-context/code-map.md` SHA and mapped paths — tested by `tests/test_check_code_map.py:1`

## OpenCode & evaluation internals
- `opencode_workflow/run.py:85` — `configuration()`: build 8 OpenCode roles and shell/edit policies — called by `opencode_workflow/run.py:216` and `validate_kit.py:370`
- `opencode_workflow/run.py:104` — `v2_configuration()`: translate to OpenCode v2 schema and apply `model_limit()` (`200_000` default, `--context-limit`) — called by `opencode_workflow/run.py:225`
- `evals/check_code_map.py:31` — `missing_paths()`: scan mapped paths outside fenced blocks and URLs — called by `evals/check_code_map.py:107`

## Shared & security scripts
- `shared/scripts/run_checks.py:44` — `main()`: fail-closed runner for `.agent-workflow/checks.json` — tested by `tests/test_run_checks.py:11`
- `shared/scripts/skill_catalog.py:149` — `discover()`: inspect local skill directories and policies — tested by `tests/test_skill_catalog.py:11`
- `claude_code_workflow/scripts_folder/secret_scan.py:169` — `main()`: diff secret scanner (gitleaks + regex fallback) — tested by `tests/test_secret_scan.py:15` and `tests/test_precommit_guard.py:142`
- `claude_code_workflow/scripts_folder/dependency_audit.py:146` — `main()`: npm/pip lockfile vulnerability audit — tested by `tests/test_dependency_audit.py:13`
- `claude_code_workflow/scripts_folder/vet_skill.py:202` — `main()`: static security vetter for skill folders — tested by `tests/test_vet_skill.py:14`
- `claude_code_workflow/scripts_folder/detect_stack.py:4` — stack manifest probe (`package.json`, `pyproject.toml`, etc.) — tested by `tests/test_detect_stack.py:10`
- `claude_code_workflow/scripts_folder/verify_diff.py:567` — `main()`: deterministic anti-cheat diff scanner CLI — tested by `tests/test_verify_diff.py:1`
- `claude_code_workflow/scripts_folder/verify_diff.py:452` — `scan_diff()`: check test deletions, assertion drops, skips, suppressions and harness edits — called by `claude_code_workflow/scripts_folder/verify_diff.py:583`
- `glm_workflow/hooks_folder/review_command.py:403` — `main()`: ZCode `PreToolUse` command policy hook — checked by `validate_kit.py:320` and `tests/test_review_command.py:16`
- `glm_workflow/hooks_folder/review_command.py:347` — `decide_with_reason()`: shell segment and policy evaluation — called by `glm_workflow/hooks_folder/review_command.py:403`
- `antigravity_workflow/hooks_folder/precommit_guard.py:314` — `main()`: Antigravity `PreToolUse` commit/secret gate hook — checked by `validate_kit.py:303` and `tests/test_antigravity_hook.py:1`

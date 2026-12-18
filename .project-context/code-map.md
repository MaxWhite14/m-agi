# Code map — built against 22f05de78fd1eb0d851dbc275c5c8a30f64cc482

## Module boundaries
- `shared/` — canonical policies, skills (`skills_folder/`), profiles, templates and shared scripts (`scripts/`)
- `codex_workflow/`, `claude_code_workflow/`, `cursor_workflow/`, `glm_workflow/`, `antigravity_workflow/`, `opencode_workflow/` — host adapters
- `kit/` — target-project installer (`install.py`) with manifest tracking
- `evals/` — skill trigger/structure evaluations (`run.py`) and map freshness/existence check (`check_code_map.py`)
- `tests/` — unittest suite for kit generation, validation, installer, OpenCode and security scripts

## Policies & routing
- `shared/WORKFLOW.md:1` — core session agreement — referenced by `AGENTS.md` and `validate_kit.py:345`
- `shared/SWARM.md:1` — head/worker swarm orchestration rules — referenced by `shared/WORKFLOW.md:41`
- `shared/SKILL_ROUTING.md:1` — automatic skill selection policy — referenced by `shared/WORKFLOW.md:13`
- `shared/THIRD_PARTY_SKILLS.md:1` — untrusted external skill vetting and pinning policy — referenced by `shared/SKILL_ROUTING.md:45`

## Entry points
- `sync_kit.py:420` — `sync()`: regenerate 5 generated adapters and local Codex copies — called by `sync_kit.py:469` and `validate_kit.py:395`
- `sync_kit.py:111` — `expected_files()`: canonical-to-adapter file mapping — called by `sync_kit.py:422` and `tests/test_portable_kits.py:11`
- `sync_kit.py:96` — `codex_openai_yaml()`: generate Codex `agents/openai.yaml` honoring `disable-model-invocation` — called by `sync_kit.py:133`
- `sync_kit.py:30` — `filter_swarm_for_host()`: narrow `SWARM.md` `## Host mechanics` per adapter — called by `sync_kit.py:127`
- `sync_kit.py:463` — `main()`: CLI (`--check` / `--write`) for generated kits
- `validate_kit.py:337` — `main()`: kit structure, frontmatter, roles, hook and OpenCode checks — run by `.agent-workflow/checks.json:8`
- `validate_kit.py:262` — `check_hook()`: validate ZCode `PreToolUse` permission hook — called by `validate_kit.py:358`
- `validate_kit.py:290` — `check_opencode()`: validate OpenCode adapter roles and docs — called by `validate_kit.py:401`
- `kit/install.py:61` — `filter_swarm_for_host()`: narrow `SWARM.md` `## Host mechanics` for OpenCode install — called by `kit/install.py:151`
- `kit/install.py:127` — `plan()`: build adapter install plan with manifest and seeded `checks.json` — called by `kit/install.py:281` and `tests/test_install.py:14`
- `kit/install.py:241` — `apply()`: apply planned file updates and safe orphan pruning — called by `kit/install.py:284`
- `kit/install.py:268` — `main()`: idempotent installer CLI
- `opencode_workflow/run.py:183` — `main()`: OpenCode launcher and `--print-config` CLI — tested by `tests/test_opencode_run.py:16`
- `evals/run.py:116` — `main()`: skill trigger, negative and structure eval runner — loads `shared/skills_folder/`
- `evals/check_code_map.py:79` — `main()`: check `.project-context/code-map.md` SHA and mapped paths — tested by `tests/test_check_code_map.py:1`

## OpenCode & evaluation internals
- `opencode_workflow/run.py:84` — `configuration()`: build 8 OpenCode roles and shell/edit policies — called by `opencode_workflow/run.py:215` and `validate_kit.py:312`
- `opencode_workflow/run.py:103` — `v2_configuration()`: translate to OpenCode v2 schema and apply `model_limit()` (`200_000` default, `--context-limit`) — called by `opencode_workflow/run.py:224`
- `evals/check_code_map.py:31` — `missing_paths()`: scan mapped paths outside fenced blocks and URLs — called by `evals/check_code_map.py:108`

## Shared & security scripts
- `shared/scripts/run_checks.py:44` — `main()`: fail-closed runner for `.agent-workflow/checks.json` — tested by `tests/test_run_checks.py:11`
- `shared/scripts/skill_catalog.py:149` — `discover()`: inspect local skill directories and policies — tested by `tests/test_skill_catalog.py:11`
- `claude_code_workflow/scripts_folder/secret_scan.py:169` — `main()`: diff secret scanner (gitleaks + regex fallback) — tested by `tests/test_secret_scan.py:15` and `tests/test_precommit_guard.py:142`
- `claude_code_workflow/scripts_folder/dependency_audit.py:146` — `main()`: npm/pip lockfile vulnerability audit — tested by `tests/test_dependency_audit.py:13`
- `claude_code_workflow/scripts_folder/vet_skill.py:202` — `main()`: static security vetter for skill folders — tested by `tests/test_vet_skill.py:14`
- `claude_code_workflow/scripts_folder/detect_stack.py:4` — stack manifest probe (`package.json`, `pyproject.toml`, etc.) — tested by `tests/test_detect_stack.py:10`
- `glm_workflow/hooks_folder/review_command.py:403` — `main()`: ZCode `PreToolUse` command policy hook — checked by `validate_kit.py:262` and `tests/test_review_command.py:16`
- `glm_workflow/hooks_folder/review_command.py:347` — `decide_with_reason()`: shell segment and policy evaluation — called by `glm_workflow/hooks_folder/review_command.py:403`

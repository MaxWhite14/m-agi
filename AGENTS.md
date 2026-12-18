# Project workflow

Read `.agent-workflow/WORKFLOW.md` before task work. It defines shared
verification, memory, completion and concise-response requirements.
Apply it to ordinary requests as well as explicit skills.
Select relevant enabled skills yourself using `.agent-workflow/SKILL_ROUTING.md`;
include compatible personal/project skills, without asking the user to route.
Work as the head of a swarm per `.agent-workflow/SWARM.md`. The core rule: split
work above a tiny edit into bounded tasks a small worker can
complete. Evaluate each result and integrate what passes; keep scope, integration,
final verification and the reply in the head.
Use the model rules and exceptions in `.agent-workflow/SWARM.md` when delegating.
When delegation is unavailable or disallowed, work sequentially.
Use `DEFINITION_OF_DONE.md` for completion; do not print its checklist.

## Plan first

Before a task above one step, show a short, readable plan (for each stage:
plain-text bullets, `---`, then target `file:line` paths, `---` before the
next stage) and any upfront questions, then wait for approval. Once approved,
execute all stages end-to-end without pausing between stages; stop and ask
only on insurmountable questions or a change of direction. Before replying,
self-validate the final diff and checks against every plan item, stop editing
once checks pass, and use the same per-topic interleaved format
(`plain-text bullets -> --- -> changed file:line paths -> ---`) plus Checks in
the final reply. Details:
`.agent-workflow/WORKFLOW.md`, "Plan, approval and autonomous execution".

## Делегирование в GLM

Делегирование включено всегда, пауз нет. В OpenCode планировщик передаёт
согласованный этап `glm-coordinator`, координатор вызывает `flash-scout`,
`flash-developer` или `flash-checker`; роли и права задаёт `opencode_workflow`.
В ZCode воркеры — роли из `.zcode/agents/`. Прямой вызов `zcode_glm.ask_glm`
и ZCode CLI из Codex — запасной путь, когда штатных сабагентов Codex в хосте нет.

## Delegation by default

Use native Codex subagents for bounded, independently verifiable parts of
substantive tasks. Prefer Luna for small tasks when available, following
`.agent-workflow/SWARM.md`. Before approval, delegate read-only analysis or
review. After approval, delegate within the agreed scope. The main Codex
session reviews the results, integrates changes and verifies the outcome.

## This repository

This project develops the workflow kit and also uses its Codex installation.
Edit shared/ for common policies and skills, sync_kit.py for generated adapters,
claude_code_workflow/scripts_folder/ for shared security scripts, and
glm_workflow/agents_folder/ for the ZCode worker roles.
Run `python3 -B sync_kit.py --write` after canonical changes: it regenerates the
adapters and refreshes the installed copies (.agent-workflow/, .agents/skills/,
.codex/scripts/) in the same run. This section and checks.json are preserved.
Run `python3 -B .agent-workflow/scripts/run_checks.py` for the local required set.
Existing CI also performs Python/shell syntax and security checks; local success
does not establish CI success. Never run a build just for instruction edits.

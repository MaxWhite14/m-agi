---
name: swarm
description: "Runs a task as head plus workers with the decomposition and per-worker verdicts shown to the user. Use when the user asks to see the decomposition, and only then; otherwise use develop or task-loop."
---

# swarm

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output) and `.agent-workflow/SWARM.md`.

## Procedure
1. Follow `.agent-workflow/SWARM.md` for decomposition, briefs, evaluation and integration. Wait for approval on the upfront slice plan (`.agent-workflow/WORKFLOW.md`, Plan, approval and autonomous execution), then execute all approved slices autonomously (pausing only on insurmountable blockers or a direction change), self-validate against the plan, and report a plain-text summary separated from indented file/verdict details.
2. Show the user the slice list with dependency order, a one-line summary of each worker brief, and each worker's verdict (accept, accept with head fixes, redo or reject; re-split or done in the head when noted).
3. If delegation is unavailable or disallowed, run the same slices sequentially. Report the result, evidence and which slices ran in the head.

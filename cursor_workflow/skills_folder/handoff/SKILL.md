---
name: handoff
description: "Compacts a long session into a verified handoff note for a fresh session, cross-machine transfer, or another agent. Use when handing off or resetting context; not for ordinary mid-task checkpoints or implementing code changes."
---

# handoff

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Reconcile current branch, `git status`, and changed files against code so no stale assumption enters the handoff.
2. Write a concise structured handoff (`<=80` lines) covering goal, accepted decisions, completed work (`path:line`), verified vs unverified checks with exact commands, open blockers, and the exact first next step (save to `.project-context/local/tasks/<YYYY-MM-DD>-<slug>.md` or return sanitized text for cross-machine transfer).
3. Never copy secrets, raw logs, full diffs, or transcripts.

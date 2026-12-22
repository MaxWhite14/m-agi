---
name: pr
description: "Prepares a concise PR description and readiness assessment from implemented changes and verification evidence. Use when the user asks for PR text or readiness; for reviewing the diff use pr-review."
compatibility: "Requires a git remote and permission to push."
---

# pr

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Identify the task/base and inspect its complete diff, new files, acceptance criteria and existing check evidence.
2. Evaluate Definition of Done and current project CI. Reuse valid local evidence rather than rerunning by ceremony.
3. If requirements are unmet, report blockers; a requested draft may describe them honestly but must not claim Ready.
4. Match the repository's existing PR language and style; default to Russian only when there is none. Write the concrete problem/result and relevant verification; add risks only when material. Scale length to the change.
5. Suggest a conventional commit message only if requested or useful to this PR request; do not commit/push/create a remote PR unless authorized.
6. Update changed durable facts only once; preparing a PR is not shipment. Do not implement unrelated features.

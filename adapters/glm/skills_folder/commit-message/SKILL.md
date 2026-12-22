---
name: commit-message
description: "Suggests a concise conventional commit message for staged or task changes without committing. Use when the user asks for a commit message; for a full PR description use pr."
---

# commit-message

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Inspect staged changes; if none, inspect the intended task diff and distinguish unrelated user edits.
2. Suggest one accurate subject with a conventional prefix, normally under 72 characters. Match the repository's existing commit language and style; default to Russian only when there is none.
3. Add a body only when it explains a material compatibility or migration concern.
4. Do not include AI attribution or create a commit unless explicitly authorized.

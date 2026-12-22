---
name: review-code
description: "Reviews specific files or snippets the user names, as-is, without inferring a target from Git. Use when the user points at code; for a branch/PR diff use pr-review, for a security-focused audit use security-audit."
---

# review-code

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Use the supplied target; ask for one if absent. If no criteria are given, review for correctness, security and tests, and say so.
2. Read the target and relevant callers/context. Check correctness, boundaries, compatibility, security and behavioral test adequacy. Flag comments and docstrings that break the shared convention: missing or non-PEP 257 docstrings, narration of obvious code, stale or commented-out code.
3. Cite actionable findings with location and consequence; distinguish confirmed defects from uncertainty.
4. Do not edit code or claim execution without evidence. A clean review does not imply tests passed.

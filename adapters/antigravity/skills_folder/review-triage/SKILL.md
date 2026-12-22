---
name: review-triage
description: "Evaluates incoming human or automated PR review comments against actual code, callers and tests before applying changes. Use when responding to or fixing review feedback (including bots like CodeRabbit or Copilot); for reviewing a diff yourself use pr-review."
---

# review-triage

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Read every incoming review comment alongside the actual target code, surrounding callers and project invariants — never apply human or bot suggestions blindly.
2. Classify each comment with evidence: confirmed defect/improvement, false positive or invariant-breaking suggestion, or material product/scope question needing the user.
3. Push back concisely with `file:line` and test evidence on invalid or regressive nitpicks; ask the user before accepting scope-changing feedback.
4. Batch confirmed fixes, add regression tests where needed, rerun required checks and `verify_diff.py`, and report the disposition of each comment.

---
name: pr-review
description: "Reviews a branch, PR or task diff for defects, regressions and test adequacy without editing code. Use when the target is a set of changes; for specific named files reviewed as-is use review-code."
---

# pr-review

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Establish the intended comparison/base. Include committed task changes, staged/unstaged edits and new files as appropriate; distinguish pre-existing user work.
2. Inspect surrounding code and callers, acceptance criteria and check evidence.
3. Review correctness, compatibility, relevant security and whether tests detect realistic failure modes.
4. Report actionable findings by severity with file/line and consequence. Separate blockers from optional suggestions; omit empty sections.
5. If no findings, say so briefly and identify material verification limits. Do not fix or publish unless requested.

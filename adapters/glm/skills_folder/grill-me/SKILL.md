---
name: grill-me
description: "Interviews the user on a complex, ambiguous or high-risk feature, design or architecture until every material decision branch and edge case is resolved before planning. Trigger automatically on complex or underspecified tasks (or when asked to be grilled); skip on clear, bounded or routine tasks."
---

# grill-me

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Read relevant codebase files/code-map first so you never ask questions the code already answers.
2. Walk each unresolved branch of the design tree (scope, interfaces, error/edge cases, auth/data impact, migration/rollback) one concrete question at a time, recommending a default when you have one.
3. Stop once all material branches are settled and hand off a crisp agreed spec ready for the plan; do not edit code during the interview.

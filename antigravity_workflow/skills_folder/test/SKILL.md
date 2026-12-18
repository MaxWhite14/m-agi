---
name: test
description: "Runs relevant checks for a requested area or task diff and reports honest evidence without unsolicited fixes. Use when the user asks to run or assess tests; to fix failures use debug."
---

# test

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Inspect the requested scope/current task diff, real manifests and existing evidence.
2. Map affected behavior to tests. Apply shared verification rules: targeted first, broaden for risk; build when compiled/packaged behavior is affected.
3. Record exact command, cwd, relevant input state, environment assumptions and result. Reused evidence must be explicitly identified.
4. Diagnose failures; change code only when fixing is authorized. Label pre-existing failures only with evidence.
5. Report results and uncovered criteria briefly; missing tools/checks are not passes.

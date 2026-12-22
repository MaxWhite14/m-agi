---
name: test
description: "Runs relevant checks for a requested area or task diff and reports honest evidence without unsolicited fixes. Use when the user asks to run or assess tests; to fix failures use debug."
---

# test

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Inspect the requested scope/current task diff, real manifests and existing evidence.
2. Map affected behavior to tests. Apply shared verification rules: targeted first, broaden for risk; build when compiled/packaged behavior is affected. For web apps with a configured headless/browser E2E runner (e.g. Playwright), verify critical user flows, DOM state, zero unexpected console errors, and no failing network/API requests.
3. Record exact command, cwd, relevant input state, environment assumptions and result. Reused evidence must be explicitly identified. When tests were added or edited, run `verify_diff.py` from the active tool's scripts directory (pass `--allow-test-deletions` or `--allow-suppressions` only when explicitly authorized).
4. Diagnose failures; change code only when fixing is authorized. Label pre-existing failures only with evidence.
5. Report results and uncovered criteria briefly; missing tools/checks are not passes.

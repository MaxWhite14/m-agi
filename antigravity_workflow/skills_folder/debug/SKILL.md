---
name: debug
description: "Diagnoses a reported failure and, when requested, fixes its cause with regression evidence. Use when something is broken or behaves unexpectedly; for slowness use performance."
---

# debug

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
Follow `.agent-workflow/SWARM.md` before assigning scouts, builders or checkers.
If delegation is unavailable or disallowed, run the probes in the head.

**Iron Law**: make zero fix edits before reproducing the exact failure (or stating why reproduction is impossible) and isolating the root cause across layer/module boundaries with discriminating probes. After 2 failed fix attempts on one hypothesis, revert the broken fix, record the exact failing command and 1-line error in task dead-ends, and switch to a new hypothesis (or stop if blocked).

1. Reproduce the exact failure or state why reproduction is impossible. Inspect the failing path and callers across layer/module boundaries.
2. Form evidence-based hypotheses; use the cheapest discriminating probe. Send scouts to map callers and configuration, and independent checkers to run discriminating probes for competing hypotheses in parallel; the head weighs their evidence. Probes needing temporary instrumentation are added by a builder within a scoped file set and removed afterwards; checkers run them. Log dead-ends (command + 1-line error) in the task file.
3. State the supported cause. A diagnosis-only request ends with findings and proposed next action.
4. When fixing is authorized, make a minimal correction and add a meaningful regression test with regression evidence (fail before, pass after when feasible).
5. Exercise the original scenario and affected surrounding behavior. Remove temporary probes, run `verify_diff.py` alongside required checks, checkpoint, and stop editing once checks are green.

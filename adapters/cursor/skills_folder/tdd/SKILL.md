---
name: tdd
description: "Implements behavior through a strict Red-Green-Refactor test-driven development loop (failing test first, minimal code to pass, then clean refactor). Use when the user asks for TDD or test-first implementation; for ordinary feature work use develop, for running existing suites use test."
---

# tdd

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Identify the project's test runner and write one focused behavioral test for the next requirement before writing production code.
2. Run the test and confirm it fails for the expected behavioral reason (**RED** — not a syntax or import error); delete or stash any premature production code written before observing RED.
3. Write the minimal production code needed to pass the test (**GREEN**) and rerun to confirm green.
4. Refactor duplication and naming while keeping tests green, run installed `verify_diff.py` so assertions are never weakened, and repeat one slice at a time.

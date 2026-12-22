---
name: task-loop
description: "Implements a large task in resumable, independently checked slices with persisted state; also resume and read-only status. Use when work spans sessions or more than ~5 slices; for normal changes use develop."
---

# task-loop

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Delegate only under the rules in `.agent-workflow/SWARM.md`. Otherwise run slices
sequentially and record their evidence directly.

## Procedure
Execute work in independently checked slices with two loop safeguards:
- **Baseline Smoke Gate**: on start, resume, and before a new slice after recovery, run `run_checks.py` (or the project's fast smoke check) so new slices never build on a broken baseline.
- **Protected Acceptance Checklist**: never delete or weaken agreed items in `.project-context/local/tasks/<id>.md` — only mark items `done` / `passed` after fresh command verification and `verify_diff.py`.

1. Persist goal, acceptance criteria, decisions and ordered subtasks in `.project-context/local/tasks/<id>.md`. Each subtask has dependencies, done-when checks and its own subtask status (`pending`/`in-progress`/`done`/`blocked`); the task Status uses the `DEFINITION_OF_DONE.md` set.
2. Show the upfront plan (goal, criteria, ordered slices) and open questions, and wait for approval before the first change per `.agent-workflow/WORKFLOW.md` (Plan, approval and autonomous execution).
3. Execute approved slices autonomously without pausing between stages: for each actionable subtask, mark `in-progress`, brief a worker (or independent ones in parallel), evaluate and integrate per `.agent-workflow/SWARM.md` (Evaluate, Integrate), check its criteria on the integrated state, checkpoint state and evidence, and mark `done` only when verified by the head.
4. Self-validate the integrated diff against the plan; stop only when a discovery changes direction or blocks completion (continuing independent slices inside the approved plan when safe).
5. After 2 failed attempts on one hypothesis, revert the broken experiment, log the exact failing command and 1-line error in task dead-ends, and switch to a new evidence-based hypothesis or revised plan; stop and report when no safe useful next step remains.
6. At closure, every required subtask must be `done` AND the whole goal must have passing integration evidence for the final inputs. Reuse valid checks; run missing integration checks.
7. Review the full task diff and run `verify_diff.py` alongside required checks. After fixes, recheck affected behavior; once green, stop editing. Any `blocked`/`in-progress`/`pending` subtask or unmet mandatory criterion prevents `Status: done`.
On resume run the Baseline Smoke Gate, reconcile task state with current code, user changes and evidence, and continue at the next actionable step. If multiple unfinished tasks fit, ask which.
Status requests only read and summarize state; they do not edit files or resume execution.

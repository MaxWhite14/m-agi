# Mechanical backpressure, loop guards, and root-cause debugging

- Date: 2026-12-19
- Rule: `shared/WORKFLOW.md` ("Plan and upfront questions", "Autonomous execution",
  "Self-validation before replying"); `shared/VERIFICATION.md`; `shared/MEMORY.md`
  and `shared/templates/task.md`; `shared/skills_folder/debug/SKILL.md`,
  `task-loop/SKILL.md`, `test/SKILL.md`, and `frontend-design/SKILL.md`.
- Failure it prevents: four execution and verification failure modes — (1) passing
  checks by deleting tests, weakening assertions, adding lint/type suppressions,
  or modifying test harnesses (`verify_diff.py` anti-cheat gate + protected
  acceptance checklist), (2) *Termination Lag* edits after checks are already
  green and blind retry loops on one broken hypothesis (stop-on-green +
  2-strike hypothesis reset with dead-end logging), (3) multi-slice loops
  building new work atop a broken baseline on start or resume (baseline smoke
  gate), and (4) speculative fixes before root-cause isolation or skipping
  browser network/DOM checks (iron-law debugging + E2E browser verification).
- Revisit when: host runtimes enforce diff anti-cheat checks and retry circuit
  breakers natively outside prompt instructions.

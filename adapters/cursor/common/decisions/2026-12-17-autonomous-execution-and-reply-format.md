# Autonomous execution after plan approval and separated reply format

- Date: 2026-12-17
- Rule: `shared/WORKFLOW.md`, "Work and communication" and "Plan, approval and
  autonomous execution"; `shared/WORK.md`; `shared/SWARM.md`; `shared/VERIFICATION.md`
- Failure it prevents: two compounding drags during multi-step work — (1) stopping
  after every stage or arbitrary tool-call/time threshold to ask for permission
  when the user already approved the full plan, and (2) mixing inline `file:line`
  references into dense single-paragraph replies, which hides both the summary
  and whether every planned slice was actually delivered and checked.
- Revisit when: hosts introduce native per-stage interactive checkpoints that
  users want enabled by default, or UI reply rendering separates structured
  file-location blocks automatically without prompt rules.

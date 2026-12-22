# Commit, push, publish and deploy need authorization from this conversation

- Date: 2026-12-06
- Rule: `shared/WORKFLOW.md`, "Work and communication"
- Failure it prevents: an outward-facing action taken on the strength of a memory
  note, a prior session's approval, or the agent's own reading of the task. A push
  or a publish cannot be undone by the agent that made it, so it cannot rest on
  inferred consent.
- Revisit when: never for publish and deploy. For commit, revisit if the kit gains
  a local-only commit mechanism that a human can revert without a remote; until
  then a commit is the first half of a push and carries the same weight.

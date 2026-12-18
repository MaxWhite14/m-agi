---
name: develop
description: "Implements a requested feature or change with acceptance checks and review. Use when implementing an ordinary change; for multi-session or >5-slice work use task-loop, for an existing repo's context use project-context."
---

# develop

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/SWARM.md` at each step. If delegation is unavailable or
disallowed, do the scout, builder and checker work sequentially in the head.

## Procedure
1. Read the shared agreement, relevant memory and source. Send scouts for exploration beyond a few known files. Define observable acceptance criteria and affected tests; decompose the scope into independent slices per `.agent-workflow/SWARM.md`. For a tiny clear edit a short internal plan is enough and no workers are needed.
2. Brief one builder per independent slice with its file set, done-when check and the shared constraints; run independent builders in parallel within the per-round budget in `.agent-workflow/SWARM.md` (Budget), dependent ones in order. Each slice adds/updates behavioral tests, including relevant failures and boundaries. Evaluate and integrate results per `.agent-workflow/SWARM.md` (Evaluate, Integrate).
3. Run the narrowest sufficient checks on the integrated state under the shared verification policy; a checker may run them, but the head reads the evidence. Reuse valid evidence; broaden or build only for concrete risk.
4. Have a checker review the final integrated diff against the acceptance criteria when the change is non-trivial. Fix findings in the head or by a redo brief and rerun affected checks.
5. Checkpoint during work, update changed durable facts, and self-validate the final diff against the plan. Evaluate Definition of Done and report a concise plain-text summary separated from changed-file details.
Do not produce PR artifacts unless requested. Missing mandatory checks leave the task unverified.

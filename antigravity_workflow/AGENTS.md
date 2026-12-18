# Project workflow

Read `.agent-workflow/WORKFLOW.md` before task work. It defines shared
verification, memory, completion and concise-response requirements.
Apply it to ordinary requests as well as explicit skills.
Select relevant enabled skills yourself using `.agent-workflow/SKILL_ROUTING.md`;
include compatible personal/project skills, without asking the user to route.
Work as the head of a swarm per `.agent-workflow/SWARM.md`. The core rule: split
work above a tiny edit into bounded tasks a small worker can
complete. Evaluate each result and integrate what passes; keep scope, integration,
final verification and the reply in the head.
Use the model rules and exceptions in `.agent-workflow/SWARM.md` when delegating.
When delegation is unavailable or disallowed, work sequentially.
Use `DEFINITION_OF_DONE.md` for completion; do not print its checklist.

## Plan first

Before a task above one step, show a short, readable plan (with logical
line breaks and sub-bullets) and any upfront questions, then wait for
approval. Once approved, execute all stages end-to-end without pausing
between stages; stop and ask only on insurmountable questions or a
change of direction. Before replying, self-validate the final diff and
checks against every plan item, and separate the plain-text summary from
the indented `file:line` details list. Details:
`.agent-workflow/WORKFLOW.md`, "Plan, approval and autonomous execution".

## Delegation in Antigravity CLI

This section is for Antigravity CLI sessions; other tools follow their own adapter.
Subagents are `.agents/agents/<name>/agent.md`, called with `invoke_subagent`; calls made in
one turn run in parallel. Delegate substantive work by default: the head cuts
the approved stage into atoms with disjoint files and hands one to each worker.
The head keeps scope, integration, final verification and the reply.
Two model tiers are fixed by this kit: the coordinator runs on `pro` (Neon/Carbon),
scout, developer and checker run on `flash` (Hydrogen). Each role names its
own `model:` tier in its frontmatter, so the choice survives a change of the session
model. Their contract is `.agent-workflow/SWARM.md`.

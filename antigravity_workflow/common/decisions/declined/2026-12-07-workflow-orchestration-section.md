# No workflow-level orchestration section in SWARM.md

- Date: 2026-12-07
- Rule: `shared/SWARM.md` — the swarm stays the only described model of
  multi-agent work; there is no section on script-driven orchestration.
- Declined because: workflow orchestration (a script that fans out subagents,
  `parallel()` as a barrier, intermediate results kept out of the head's context)
  and the `isolate`/`fork` context mode are Claude Code primitives. The kit is
  multi-host — Codex, Cursor, ZCode and OpenCode do not have them — so a section
  describing one host's capability as general would be read as an available tool
  in the other four. Scoping it as "when the host supports it" is more honest but
  still grows `SWARM.md`, already the heaviest rule file at 202 lines against
  42–95 for the rest, for a scenario that works on one host out of five.
- What would change this: a measurement on this kit's own tasks showing that
  orchestration beats the swarm on defect rate or token cost. Not a benchmark
  result from another codebase — the comparison has to be run here.
- Note: this declines the *section*, not the capability. An agent working in
  Claude Code can still use orchestration when the host offers it; what is
  declined is teaching every reader of the kit to reach for it.

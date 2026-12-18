# Token budget, optimal slicing, and context hygiene

- Date: 2026-12-18
- Rule: `shared/SWARM.md`, "The core rule of the swarm", "Scouts are small and
  many", "The brief", and "Host mechanics"; `shared/SKILL_ROUTING.md` and
  `shared/THIRD_PARTY_SKILLS.md`; `shared/WORKFLOW.md`, "Work and communication";
  `shared/MEMORY.md`
- Failure it prevents: four sources of context rot and wasted tokens across
  multi-step sessions — (1) loading all 6 other hosts' `SWARM.md` mechanics and
  third-party skill install vetting on every task when neither applies, (2)
  over-splitting cohesive single-module edits solely to maximize worker count,
  multiplying per-worker startup overhead, (3) unbounded worker reports, raw
  test logs, and full multi-file diffs flooding the head's context, and (4)
  unbounded `working-context.md` (`<=50` lines) and active task files (`<=80`
  lines) degrading resume quality after compaction.
- Revisit when: hosts provide automatic on-demand rule loading with near-zero
  startup cost or native structured subagent digest isolation that makes explicit
  context ceilings redundant.

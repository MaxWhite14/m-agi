# Split work into atom-sized deliverables and hand every atom to a worker

- Date: 2026-12-06
- Rule: `shared/SWARM.md`, "The core rule of the swarm" and "Splitting is mandatory"
- Failure it prevents: a task that stays whole in one context. The head keeps the
  decomposition, the integration and the verification, and hands out everything
  else; work that stays whole is work nobody checked independently.
- Revisit when: a measurement on this kit's own tasks shows that splitting costs
  more than the defects it catches. The relevant comparison is defect rate and
  token cost on the same task split and unsplit, not preference.

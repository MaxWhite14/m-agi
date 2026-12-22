# The head, workers and one checker are the ceiling on agent-to-agent handovers

- Date: 2026-12-06
- Rule: `shared/SWARM.md`, "Roles" and "Evaluate before integrating"
- Failure it prevents: a chain of agents where each one's output is the next one's
  brief. Past four handovers the failure rate climbs sharply and no single agent
  still holds enough context to notice; Microsoft measured this on an operations
  team of more than fifty specialists and rolled back to a few generalists.
- Revisit when: a host provides a shared, structured handover state that survives
  a chain — not a longer prompt, but a store every agent in the chain reads and
  writes. Until such a store exists, the limit is a property of context, not of
  the kit.

# No mandatory reviewer stage between a builder and integration

- Date: 2026-12-07
- Rule: `shared/SWARM.md`, "Integrate" — a checker reviews a non-trivial integrated
  diff when delegation is permitted; there is no always-on reviewer role.
- Declined because: a second reviewer measurably lowers task success rather than
  raising it. In the NLAH ablation (arXiv 2603.25723) removing harness components
  one at a time, adding a reviewer agent cut the success rate by 8% on a benchmark
  where the base agent solved 41% of tasks. A four-role team reached 72.2% on
  SWE-bench 500 against 71.8% for the best single agent — a difference within noise.
- What would change this: a measurement on this kit's own tasks showing that a
  mandatory reviewer catches defects the head misses, at a cost below the defects.
  The comparison has to be against the head's own review, not against no review.
- Note: this declines the *stage*, not the check. A checker still reviews a
  non-trivial integrated diff when delegation is permitted; what is declined is
  making that review a fixed step every change passes through.

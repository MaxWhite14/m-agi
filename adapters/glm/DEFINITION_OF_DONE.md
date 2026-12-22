# Definition of Done

Task status is one of: in-progress (work continues), blocked (needs a decision or
access; state what), unverified (implemented, but a required check is Not run or a
mandatory criterion lacks evidence), done (all conditions below hold). Use this set
in task files and reports; "partial" or "ready" are not statuses.

A change is done only when all applicable required conditions hold:
- Requested acceptance criteria are implemented, including agreed edge/error paths.
- Criteria map to meaningful passing checks for the final relevant inputs.
- Runtime behavior has evidence from an appropriate test or direct execution;
  without a test framework, direct-run or script evidence with the gap reported.
- Final task diff, new files, compatibility and applicable security risks reviewed.
- Review fixes have been reverified; no unresolved critical/high findings.
- Every delegated result was evaluated by the head against its brief and evidence
  before integration; nothing from a worker was merged unread or unverified.
- Existing user changes preserved; no unrelated agent edits or temporary probes.
- Necessary task checkpoints and changed durable project facts saved.
- Migration/rollback considerations addressed where relevant.

An inapplicable check may be Skipped with a concrete reason. A required check that
cannot run is Not run and leaves the change unverified, not done. A pre-existing
failure must be evidenced and reported; it does not become a pass.
For merge readiness also require the project's configured CI checks on the
candidate revision. Local completion does not imply CI success or shipment.

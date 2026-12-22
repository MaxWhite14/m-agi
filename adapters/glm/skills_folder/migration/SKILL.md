---
name: migration
description: "Implements a schema or data migration with compatibility, verification and rollback. Use when stored data or database schema must change; for schema contracts without migration use data-contracts."
---

# migration

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Inspect current schema, data assumptions, migration tooling and consumers.
2. Define forward/backward compatibility, data preservation and rollback or recovery strategy; resolve material irreversible choices before execution.
3. Implement and test on isolated representative data: upgrade, constraints, old/new consumers and rollback where supported.
4. Check idempotency/retry behavior and locking or downtime risks when relevant. Do not run against production without authorization.
5. Done when a dry-run on isolated representative data succeeds and a rollback check passes (or recovery is verified when rollback is unsupported).
6. Review and checkpoint results, remaining risks and exact next steps. A successful unit test alone does not verify a data migration.

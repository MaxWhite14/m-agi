---
name: backend-integration
description: "Verifies or implements stateful async backend changes involving databases, Redis, workers, retries and concurrency, using real isolated services. Use when persistence or timing semantics matter; for interface shape alone use api-contract."
---

# Backend integration
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow the ML/backend profile.

## Procedure
1. Trace the affected request/job through callers, dependencies and side effects. Identify transaction boundaries, ownership, idempotency keys, timeouts and cancellation behavior.
2. Choose a real isolated Postgres/Redis/service fixture when mocks cannot exercise relevant semantics. Reuse existing test infrastructure; Testcontainers or test-only Compose are options, not required dependencies.
3. Verify endpoints are test-only before writes or cleanup. Use unique namespaces and scoped cleanup; never flush shared stores. Required CI services missing is setup failure, not an acceptable skip.
4. Cover affected invariants: duplicate delivery/retry, partial failure, crash/restart, concurrent requests, lock expiry/ownership, ordering, user/session isolation and intended sharing. Use controlled barriers/clocks rather than arbitrary sleeps when possible.
5. Test actual startup/shutdown or lifespan when relevant; an in-process HTTP response alone may not exercise service initialization.
6. For external APIs test request/response contracts and failure handling with deterministic fixtures; use a live integration only when needed and authorized.
7. Run targeted checks first; reuse valid environment/builds. Review final fixes, rerun affected checks and checkpoint remaining gaps. Do not claim a mocked test verified real persistence.

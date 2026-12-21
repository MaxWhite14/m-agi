---
name: m-agi
description: "Runs a 3-perspective consensus (MELCHIOR-1, BALTHASAR-2, CASPER-3) after scoring task risk (0-100%) on high-risk architectural, security/auth or irreversible migration decisions, or on explicit consensus requests. Skip routine single-module edits, docs or small bug fixes."
---

# m-agi

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Score task risk (`0-100%`) using 5 observable factors before planning:
   - Irreversibility / data loss (`0-30%`: destructive migrations, backfills, deletions, storage format changes).
   - Security / trust boundary (`0-25%`: auth, RBAC/RLS, tenant isolation, crypto, secrets, billing/payments).
   - Blast radius (`0-20%`: `1-2` modules = `5%`, `3` = `10%`, `4+` modules or breaking public API contract = `20%`).
   - Concurrency / distributed state (`0-15%`: locks, races, queues, retries, idempotency, caches).
   - Architectural ambiguity (`0-10%`: competing approaches with high cost of reversing).
2. Read the active threshold from `.agent-workflow/LOADOUT.md` (`M-AGI auto-consensus risk threshold`, default `60%`). Skip `m-agi` on routine tasks below threshold unless explicitly requested.
3. When `risk >= threshold` (or explicitly requested), announce activation clearly to the user BEFORE dispatching workers:
   `[M-AGI] РИСК ЗАДАЧИ: <N>% (порог: <T>% | <top factors>) — ЗАПУСКАЮ КОНСЕНСУС M-AGI (MELCHIOR-1 · BALTHASAR-2 · CASPER-3).`
4. Run 3 independent read-only evaluations in parallel via `.agent-workflow/SWARM.md` (or sequentially with explicit perspective separation if delegation is unavailable/disallowed — never claim parallel runs occurred when they did not):
   - `MELCHIOR-1` (Architecture & Correctness): design soundness, invariants, edge cases, coupling, tech debt.
   - `BALTHASAR-2` (Reliability, Security & Rollback): blast radius, failure modes, auth/data-loss risk, compatibility, rollback plan.
   - `CASPER-3` (Pragmatism & Scope): real user impact, YAGNI, maintenance cost, simpler 80/20 alternative.
   Each node returns `ACCEPT`, `CONDITIONAL`, or `REJECT`, concrete `path:line` evidence, top risks and non-negotiable conditions (`<=20` lines).
5. Synthesize the MAGI Consensus Verdict and present a compact 3-row summary before edits:
   - `3/3 ACCEPT`: proceed into the agreed plan.
   - `2/3 ACCEPT`: proceed only after incorporating the dissenting node's concrete conditions/mitigations into the plan and highlighting the dissent to the user.
   - `<=1/3 ACCEPT` (Rejected / Deadlock): stop before making edits and escalate the conflicting positions and options to the user.

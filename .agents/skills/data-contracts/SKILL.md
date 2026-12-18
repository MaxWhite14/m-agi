---
name: data-contracts
description: "Designs or verifies schemas, ETL transformations, event ingestion and ML/DS dataset reproducibility. Use when data correctness, lineage, schema evolution or leakage is at risk; for database migrations use migration."
---

# Data contracts
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow the ML/backend profile.

## Procedure
1. Identify producers, consumers, source of truth and affected schemas. Specify keys, types, nulls, units, timezone/date precision and accepted unknown values.
2. Define invariants for normalization, deduplication, idempotent replay, ordering and reconciliation. Cover corrections/deletions and rebuildability of derived indexes.
3. Validate at meaningful boundaries using existing schema/test tools; property-based tests are useful when invariants span many combinations, not mandatory for every transform.
4. Check provenance and entity/user isolation. Preserve original evidence where required; do not promote inferred model output to a verified source fact.
5. For ML/DS pin dataset revision, split logic, transforms/features, code/config and model artifact; compare a baseline with consistent metrics. Test train/test and temporal leakage.
6. Use representative synthetic/sanitized fixtures, including malformed and late records. Test schema migration and backwards-compatible consumers when affected.
7. Recompute only affected partitions/artifacts when dependency information proves reuse valid. Unknown lineage invalidates reuse; changed data can invalidate results even at the same Git commit.
8. Record contract decisions, validation results and remaining gaps. Reuse existing DVC/MLflow/orchestration infrastructure if present; do not impose a tool migration.

---
name: big-data-analytics
description: "Writes and audits big-data analytical queries and out-of-core pipelines in ClickHouse, Spark/PySpark, Trino, DuckDB, Polars, and Parquet with partition pruning and join cardinality checks. Use for analytical queries and large aggregations; not for ETL schema contracts (data-contracts) or charting (data-viz)."
---

# Big-data analytics
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/ml-data.md`.

## Procedure
1. Scope scan and memory budget before executing:
   - Inspect table schemas, partition/sorting/clustering keys and Parquet row-group layout.
   - Run `EXPLAIN` or a query dry-run first; require explicit partition/time predicates and column pruning.
   - Never run unbounded `SELECT *`, unfiltered full-table scans, or `.toPandas()` / `.collect()` on large frames—push down filters and aggregate in-engine or out-of-core (Polars lazy `scan_*`, DuckDB, Spark).
2. Enforce join and cardinality invariants:
   - Check join-key uniqueness (`count(*)` vs `count(distinct key)`) or pre-aggregate sides before joining.
   - Compare `rows_before`, `rows_after` and conserved metric sums (`SUM`) across joins to catch silent fan-out or unintended `INNER JOIN` drops.
3. Audit analytical correctness traps:
   - Guard denominators and averages against `NULL` vs `0` (`NULLIF`, explicit `COALESCE` semantics).
   - Deduplicate events deterministically (`argMax` / `ROW_NUMBER` over stable tie-breakers), align timezones at day/window boundaries, account for late-arriving data, and report `p50`/`p95`/`p99` quantiles alongside `mean` and `N`.
4. Validate on a single partition or deterministic sample first; once verified, execute on the target window and record exact query/script, engine version and data range provenance.

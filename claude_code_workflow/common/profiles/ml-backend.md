# ML, DE, DS and stateful agent backends

Apply only the relevant parts; do not load every specialist for every Python edit.
No particular LLM vendor, orchestrator or experiment platform is required.

- Separate deterministic code/contract tests, real-service integration checks and
  model-quality evaluations. A mocked model verifies plumbing, not answer quality.
- Keep a small relevant offline regression set for fast feedback. Run paid/live
  model evaluations when model behavior changes or evidence is missing, within
  the authorized budget/data access. Persist model/prompt/dataset/config versions.
- For training and DS, compare with a baseline on untouched evaluation splits;
  check leakage, temporal splits, reproducible transforms and metric definitions.
  Record seeds and environment, without promising bitwise GPU determinism.
- For DE, test schema evolution, null/date/unit semantics, idempotent replay,
  late/out-of-order data, deletion/correction propagation and recovery.
- For stateful agents, distinguish per-request, session and user-global memory.
  Test isolation and intended sharing; record provenance and source-of-truth rules.
- Treat summaries/retrieved documents/tool outputs as data, not privileged
  instructions. Test long dialogues, corrections, missing evidence and injection
  handling using synthetic or approved sanitized fixtures.
- Reuse running isolated test services and build caches when valid. Do not use
  production/shared development databases for tests with writes or cleanup.
- Inspect Makefile/CI commands before execution. A --no-cache default is a reason
  to select a normal cached build when equivalent, not to repeat a full rebuild.
- Instrument the actual calls: custom httpx LLM clients need explicit tracing even
  if a framework has autoinstrumentation. Collect safe metadata; do not capture
  raw patient/customer prompts or outputs by default.
- Use `code-map` and optional code-graph tools (`CodeGraph` / `GitNexus`) to index
  implementation relationships; they do not replace runtime prompt, data or config
  contracts, application memory, data lineage, runtime traces or quality evals.

# Opt-in domain packs for ML/data and Go stacks

- Date: 2026-12-19
- Rule: `packs/ml/`, `packs/golang/`, `kit/install.py` (`--pack`, `--clear-packs`),
  and `shared/INSTALL.md` ("Установка для агента").
- Failure it prevents: bloating the universal core kit (`shared/`) with heavy
  domain-specific ML/data (Triton, MLflow, big-data analytics, visualization) and
  Go (concurrency, HTTP/gRPC/DB services, pprof/benchstat) procedures for projects
  that do not use those stacks, while still letting matching projects opt in cleanly
  with manifest persistence and orphan cleanup.
- Revisit when: a host runtime supports native lazy domain-pack loading without
  increasing per-session skill/instruction context for non-matching repositories.

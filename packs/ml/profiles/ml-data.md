# ML, Data & Serving profile

Supplement `.agent-workflow/profiles/ml-backend.md` for model serving, MLflow tracking,
big-data analytics and quantitative visualization.

- Enforce the `MLflow signature <-> NVIDIA Triton config.pbtxt` contract: verify exact
  tensor names, dtypes (`TYPE_FP32`/`FP16`/`BF16`/`INT64`/`BYTES`) and shape parity
  (`max_batch_size` vs per-sample `dims`) on one golden reference batch before rollout.
- Guarantee training-serving feature parity: keep offline big-data SQL/Spark/Polars
  transforms aligned with online Triton preprocessing or Business Logic Scripting (BLS)
  on null handling, units, encodings and time boundaries.
- Never commit `mlruns/`, `mlartifacts/`, model weights, TensorRT engines or raw
  columnar dumps (Parquet/ORC/Arrow/Feather/CSV); `verify_diff.py` enforces artifact hygiene.
- Inspect real numbers (`N`, null counts, `p50`/`p95`/`p99` quantiles, join row deltas)
  and visually inspect rendered chart artifacts (PNG/SVG/HTML) instead of trusting blind
  script exit codes.
- Gate every promotion, batching change or query optimization on reproducible baselines:
  pin dataset digest/window, code commit, environment and untouched evaluation splits.
- Keep scan and GPU VRAM budgets explicit: run `EXPLAIN` or single-partition dry-runs
  before full queries, and check `instance_group` VRAM under max batch before serving.

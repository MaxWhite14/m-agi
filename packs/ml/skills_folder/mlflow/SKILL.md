---
name: mlflow
description: "Manages MLflow experiment tracking, runs, infer_signature, input_example, Model Registry aliases, and baseline comparisons. Use for training runs, model logging, and promotion gates; not for model serving configs (triton) or ETL schema design (data-contracts)."
---

# MLflow tracking and registry
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/ml-data.md`.

## Procedure
1. Pin reproducible run metadata on every training or evaluation run: record `git_commit` (plus dirty-tree flag), dataset version/digest, split seed or time window, hyperparameters and runtime environment. Use `nested=True` parent/child runs for HPO sweeps (Optuna, Ray, grid).
2. Enforce tracking and artifact hygiene:
   - Throttle or downsample high-frequency per-step metric logging to avoid tracking server saturation.
   - Never log secrets, `.env` files, raw PII or multi-GB raw datasets via `log_artifact()`.
   - Confirm local `mlruns/` and `mlartifacts/` stay gitignored and excluded from commits.
3. Log deployment-ready models with `mlflow.<flavor>.log_model()`:
   - Always generate and pass `signature` (`mlflow.models.infer_signature`) and a valid `input_example` so downstream serving (NVIDIA Triton, REST, batch) has a verified I/O contract.
   - Pin explicit `pip_requirements` (or `conda_env`) and verify reloadability with `mlflow.models.predict` or `pyfunc.load_model` on the example batch.
4. Promote via modern Model Registry Aliases (`@champion`, `@challenger`, `@staging`) and version tags instead of deprecated legacy Stages (`Production`/`Staging`).
5. Gate every promotion on a head-to-head comparison between candidate and active `@champion` on the exact same untouched evaluation split, reporting primary quality metrics alongside inference latency and artifact footprint.

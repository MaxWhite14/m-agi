---
name: triton
description: "Configures, debugs, and tunes NVIDIA Triton Inference Server model repositories, config.pbtxt, dynamic batching, ONNX/TensorRT/Python/vLLM backends, ensembles, and perf_analyzer benchmarks. Use for model serving configs and inference latency/throughput; not for generic REST APIs (api-contract) or training tracking (mlflow)."
---

# NVIDIA Triton Inference Server
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow `.agent-workflow/profiles/ml-data.md`.

## Procedure
1. Verify repository layout (`<model_repo>/<model>/<numeric_version>/model.*` plus `config.pbtxt` at model root) and set an explicit `backend:` (`onnxruntime`, `tensorrt`, `python`, `vllm`, `ensemble`) matching the serialized artifact and runtime image.
2. Enforce the `max_batch_size` vs `dims` contract:
   - When `max_batch_size > 0`, Triton prepends the batch axis automatically; specify per-sample dimensions only in `dims` (never add a leading `-1` batch dim).
   - When `max_batch_size == 0`, put the full tensor shape in `dims` and omit `dynamic_batching`.
   - Match every `input`/`output` name and dtype (`TYPE_FP32`, `TYPE_FP16`, `TYPE_BF16`, `TYPE_INT64`, `TYPE_BYTES`) to the exported graph and MLflow signature.
3. Configure scheduling and VRAM bounds:
   - Tune `dynamic_batching` (`preferred_batch_size`, `max_queue_delay_microseconds`) to latency SLOs; use `sequence_batching` for stateful models.
   - Size `instance_group` (`KIND_GPU`, `count`) against peak VRAM at `max_batch_size` across all co-loaded models to prevent CUDA OOM.
4. For Python backend (`pb_utils`), BLS and ensembles:
   - Process every request in `execute(requests)` and return `InferenceResponse` objects 1-to-1 in identical order and count.
   - Surface failures explicitly via `pb_utils.TritonError` rather than dropping responses or returning dummy tensors.
   - Avoid unnecessary GPU-to-CPU copies; use DLPack (`pb_utils.Tensor.from_dlpack` / `to_dlpack`) between backends and ensembles.
5. Verify against a running Triton instance: check `/v2/health/ready` and `/v2/models/<name>/config`, assert offline-vs-Triton numerical parity on a golden reference batch (`assert_close` within FP16/TensorRT tolerance), and measure `p50`/`p95`/`p99` latency vs throughput with `perf_analyzer` when tuning batching or instance counts.

---
name: agent-evaluation
description: "Evaluates or improves LLM prompts, classification, extraction, retrieval and tool selection against versioned cases. Use when model output quality changes; not for deterministic code tests (use test)."
---

# Agent evaluation
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow the ML/backend profile.

## Procedure
1. Identify the changed behavior and existing evaluation tooling/datasets. Derive criteria from the request, contracts and accepted examples; ask only about unresolved material quality criteria.
2. Select representative cases for the affected path: successes, boundaries, malformed output, ambiguity, corrections, long context and relevant adversarial inputs. Reuse approved fixtures; never upload raw user/patient data by default.
3. Pin dataset/split, prompt, model/provider, parameters, code and scorer versions. Separate development examples from held-out evaluation to avoid tuning on the test set.
4. Use deterministic schema/field/tool/argument checks wherever possible. For open-ended quality, use an agreed rubric and human-reviewed examples; an LLM judge alone does not establish clinical or domain correctness.
5. Compare baseline and candidate on equivalent inputs. Start with a small plumbing check, then the relevant case set; expand only for uncovered risk. Record repeated samples/uncertainty for stochastic outputs.
6. Before live calls verify endpoint, isolation, credentials availability without exposing them, and cost/concurrency limits. Reuse authorized limits; request a missing budget only when necessary for materially costly runs. Offline/mocked tests stay explicitly distinct.
7. Report regressions by case and metric with latency/token cost where available. Never discard failed cases or reinterpret skipped calls as quality passes.
8. Save concise results and reproduction instructions. Readiness requires agreed thresholds for required criteria. Use existing MLflow/Langfuse/other tooling when present; do not mandate a new platform.

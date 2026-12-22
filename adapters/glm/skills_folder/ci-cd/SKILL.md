---
name: ci-cd
description: "Inspects or changes CI/CD workflows and their verification or release gates. Use when the user asks about pipelines, required checks or CI setup; for publishing a version use release."
---

# ci-cd

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Read existing workflows, scripts, runtime setup, dependency locks and services.
2. Map required acceptance checks to real commands. Preserve existing mandatory checks and project coverage thresholds.
3. For setup, configure .agent-workflow/checks.json and adapt the quality template only if equivalent checks are absent. Missing setup must fail visibly.
4. Avoid duplicate jobs/commands and unsafe cache reuse; CI must verify the candidate revision.
5. Validate workflow/config changes and run relevant local checks. Report remote CI separately; do not claim branch protection is enabled without checking it.
6. Change deployment or repository protection only when authorized.

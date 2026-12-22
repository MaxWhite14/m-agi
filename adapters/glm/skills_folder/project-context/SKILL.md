---
name: project-context
description: "Analyzes an existing repository and creates or refreshes .project-context/ files; it does not compile. Use when onboarding an existing codebase; for a new idea use start, to implement a change use develop."
---

# project-context

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Read actual manifests, entry points, test layout, configs and CI; use installed detect_stack.py if useful.
2. Derive architecture, commands, conventions, testing strategy and risks with source references. Distinguish detected facts from proposals.
3. Merge durable facts into .project-context/working-context.md, commands.md, test-strategy.md and other needed documents. Preserve manual notes; do not create empty files.
4. Mark commands read from configuration as detected, not executed. Record missing project quality checks.
5. Apply the shared memory policy. Do not install dependencies, compile or modify product code merely to collect context.

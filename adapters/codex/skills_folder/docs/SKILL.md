---
name: docs
description: "Updates project documentation files (README, guides, API docs) to match actual behavior and commands. Use when docs must change; for which kit skills exist use workflow-help, for text style alone use prose."
---

# docs

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Inspect the target docs and relevant source/config; identify the intended audience.
2. Make focused factual updates; preserve useful examples and avoid duplicating stable information.
3. Done when local links resolve and mentioned commands/files exist (run commands where cheap). Do not run app builds for plain prose edits.
4. Update durable context only for changed facts and report concise validation limits.

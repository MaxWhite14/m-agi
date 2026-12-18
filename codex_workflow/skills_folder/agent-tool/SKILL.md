---
name: agent-tool
description: "Designs or refines MCP servers, agent CLI tools and SKILL.md skills using Poka-Yoke schemas, actionable errors and trigger evals. Use when building tools, MCP endpoints or skills for LLM agents; for general HTTP/RPC service contracts use api-contract."
---

# agent-tool

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Keep the action surface small and stable: prefer one composable tool or progressive-disclosure `SKILL.md` over overlapping tools that bloat context and invalidate KV-cache.
2. Apply Poka-Yoke input/output design: require unambiguous parameters (such as absolute paths, explicit enums and output limits), safe defaults, and compact structured outputs instead of raw dumps.
3. Return LLM-actionable error messages naming what failed and the exact recovery parameter or command — never bare stack traces or secrets.
4. For skills, write clear third-person trigger and negative-boundary descriptions (`<=1024` chars), vet external code with `vet_skill.py`, and add trigger/negative/structure eval cases.

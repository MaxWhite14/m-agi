---
name: refactor
description: "Restructures code while preserving observable behavior, protected by characterization and regression checks. Use when the user asks to restructure without behavior change; for new behavior use develop."
---

# refactor

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Define what must stay compatible: API, outputs, errors and side effects. Inspect existing tests and valid baseline evidence.
2. Add characterization tests where the affected behavior lacks protection. Explain unavailable baseline checks.
3. Refactor in coherent steps, each a builder brief with its file set and the contract to preserve; parallel builders never share a file. Evaluate and integrate per `.agent-workflow/SWARM.md` (Evaluate, Integrate), checking each result against the contract, then run targeted checks on the integrated state after changes that can affect behavior; avoid repeating unchanged checks.
4. Review the diff against the original contract and check affected callers/integrations. Do not silently expand into behavior changes.
5. Save task checkpoints and changed architecture facts. Unverified required behavior prevents Done.

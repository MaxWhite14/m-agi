---
name: api-contract
description: "Defines, changes or verifies an API contract (schema/spec, errors, auth, compatibility) and its consumers. Use when an interface between services or clients changes; for stateful async backend behavior use backend-integration."
---

# api-contract

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Inspect schema/spec, implementation and actual consumers.
2. Establish requested inputs, outputs, errors, authentication and compatibility expectations.
3. Update contract and implementation together when authorized; otherwise report inconsistencies.
4. Add meaningful contract/integration checks for affected success and error cases. Regenerate clients using the existing generator if needed.
5. Run affected contract and consumer tests; record each as Passed or Failed. Done when they pass or failures are reported.
6. Review consumers and save durable decisions; identify any unverified compatibility assumptions.

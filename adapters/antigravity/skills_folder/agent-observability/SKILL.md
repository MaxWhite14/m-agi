---
name: agent-observability
description: "Traces and diagnoses LLM/agent execution across model calls, retrieval, tools and workers, measuring latency, usage and failure paths. Use when observability is missing or an agent incident needs trace evidence."
compatibility: "Requires access to the host's trace or log output."
---

# Agent observability
Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).
Follow the ML/backend profile.

## Procedure
1. Inspect existing tracing/logging and actual runtime clients. Reuse the current platform; do not add parallel observability stacks by default.
2. Identify the request/session/job correlation and span boundaries: classification, retrieval, prompt assembly, LLM calls, tools, persistence and background work.
3. For instrumentation changes, capture model/prompt version, duration, provider usage when returned, error category and retry count. Mark estimated/missing usage explicitly; never fabricate token cost.
4. Propagate context across async tasks and service boundaries. Direct httpx/provider calls need their own instrumentation when framework autologging cannot observe them.
5. Define data capture before exporting: safe metadata by default, sanitized fixtures for debugging. Do not log credentials, raw patient/customer records or full prompts/responses automatically.
6. Verify a synthetic request produces connected spans on success and failure; verify observability failure does not unexpectedly break the application. Measure overhead when relevant.
7. Diagnose from traces, then validate the fix with affected tests. Use a short trace reference and finding in the response; store operational details in task memory.

---
name: security-audit
description: "Audits security-sensitive changes or a requested security scope with evidence and scanners. Use when the user asks for a security check or changes touch auth, input handling or secrets; for general code review use review-code."
---

# security-audit

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Establish scope and inspect trust boundaries, authorization (including IDOR / object-level authorization and missing RLS/access policies), input handling, SQL/shell/path construction, secrets (including exposed client/browser keys), overly permissive CORS, deserialization, network and crypto as relevant.
2. Run the installed secret_scan.py for applicable code/config changes. Run dependency_audit.py --strict for changed manifests/locks or a requested/current audit; required missing tools are unverified.
3. Check scanner scope before trusting it: include task commits, staged/unstaged and new files in the review. Scanner success does not prove all scope was scanned.
4. Use project security CI/SAST where configured. Report findings with concrete path, impact and remediation; never copy secrets into output or memory.
5. Unresolved critical/high findings block done. Apply fixes only within authorized scope and reverify them.

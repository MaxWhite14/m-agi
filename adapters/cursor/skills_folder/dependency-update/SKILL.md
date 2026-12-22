---
name: dependency-update
description: "Updates requested dependencies with compatibility, lockfile and security verification. Use when the user asks to upgrade or add packages; for a security audit without upgrades use security-audit."
compatibility: "Requires a package manager and network access."
---

# dependency-update

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Inspect manifests, lockfiles, runtime constraints and requested version scope.
2. Check authoritative release/migration notes for the versions involved.
3. Use the existing package manager to update the intended dependencies and lockfiles; avoid unrelated upgrades.
4. Run affected tests, applicable compilation/packaging checks and dependency audit. Inspect transitive changes.
5. Record compatibility changes and unresolved findings; do not repeatedly reinstall unchanged dependencies.

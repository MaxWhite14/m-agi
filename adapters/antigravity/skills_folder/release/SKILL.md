---
name: release
description: "Prepares an authorized release with version, changelog and verified readiness. Use when the user asks to cut or prepare a release; for PR text use pr, for pipelines use ci-cd."
compatibility: "Requires a git remote and permission to tag and push."
---

# release

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Inspect the project's release procedure, changes since the prior release and required CI evidence.
2. Prepare requested version/changelog/release notes, distinguishing breaking changes and migration steps.
3. Verify version consistency and applicable packaging checks; reuse valid artifacts when allowed.
4. Publish, tag, push or deploy only when authorized for those actions. Preparation alone is not a release.
5. Record the actual resulting state and unresolved blockers without marking unshipped work shipped.

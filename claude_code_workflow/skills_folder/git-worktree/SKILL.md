---
name: git-worktree
description: "Creates, verifies and cleans up isolated git worktrees for parallel features, risky experiments or multi-agent slices without polluting the current working tree. Use when isolating branch work or parallel builders; for commit text use commit-message, for PR text use pr."
---

# git-worktree

Applies: `.agent-workflow/WORKFLOW.md` (verification, memory, concise output).

## Procedure
1. Inspect `git status` and `git worktree list`; choose a worktree path outside the repo or under an ignored directory (verify `.gitignore` first so worktree contents are never tracked).
2. Create the isolated worktree on a dedicated branch (`git worktree add -b <branch> <path> <base>`) and run a fast baseline check inside it before editing.
3. Scope all edits, worker briefs and verification commands strictly to the worktree path.
4. Before merging or cleaning up, confirm passing checks and clean `git status`; integrate as authorized, then remove via `git worktree remove <path>` and `git worktree prune` (never force-remove a dirty worktree without user authorization).

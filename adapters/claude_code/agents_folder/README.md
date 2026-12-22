# Claude Code agents

Not an agent definition: do not copy this file into `.claude/agents/`.

Default workers (copy `swarm-*.md` into `.claude/agents/`), per `.agent-workflow/SWARM.md`:

| Agent | Kind | Tools | Model |
|---|---|---|---|
| swarm-scout | scout: facts with `path:line` | read-only | haiku |
| swarm-builder | builder: one slice in a named file set, diff summary + check | edit within scope | haiku |
| swarm-checker | checker: one check or diff review, evidence/findings | read + run | haiku |

Every worker, default or specialist, runs on `model: haiku`.

Optional specialist role library. Each file carries the worker contract: a worker,
not the owner; one brief; report scope conflicts and stop conditions instead of
changing scope; no commit, push, install or destructive actions; evidence as exact
command, cwd and result or `path:line`.

| Agent | Kind | Notes |
|---|---|---|
| implementer, test-engineer, devops, performance-engineer, release-manager | builder | edit only the brief's file set |
| context-maintainer | builder | edits only the `.project-context/` files the head names; the head owns task memory |
| architect | scout | read-only; Bash for read-only commands only |
| reviewer | checker | read-only; diffs base...HEAD, working tree and untracked files |
| security-reviewer | checker | read-only; follows the `security-audit` skill, reports findings |
| pr-writer | scout | read-only; only when the user asks for a PR description |

Built-in subagents also work; the head chooses per brief.

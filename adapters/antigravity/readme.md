# Installation: antigravity

Agent: follow [the installation guide](common/INSTALL.md), then use these mappings.

Install from `adapters/antigravity/` into the target project, preserving local customizations:
- `AGENTS.md` -> `AGENTS.md` (merge existing instructions).
- `common/` -> `.agent-workflow/` (includes WORKFLOW.md, QUALITY.md and runner).
- `DEFINITION_OF_DONE.md` -> project root (merge project-specific criteria).
- `skills_folder/` -> `.agents/skills/`.
- `scripts_folder/` -> `.agents/scripts/`.

Automatic selection is enabled for the kit skills. Read
`.agent-workflow/SKILL_ROUTING.md` for discovery and composition of personal,
project and host-exposed plugin skills. The local catalog is read-only; it does
not install/register foreign skills or override host-disabled/explicit-only ones.
Known additional libraries can be queried with --extra-root. Do not copy all
personal skills or plugin caches into the project. Keep private absolute paths
in local task notes only. Restart/reload the host if new skills are not discovered.

Keep `.agent-workflow/`, tool instructions/skills/scripts and sanitized durable
`.project-context/` facts version controlled. Ignore `.project-context/local/`
and tool-local caches/settings. Do not add a blanket `.project-context/` ignore.

Upgrade: preserve existing manual memory. If `.project-context/` was previously
ignored, keep legacy files private until inspected and sanitized; move private
notes under `local/` or keep explicit ignore entries. Never unignore it wholesale.
Remove/replace only obsolete workflow-kit rules after comparing local edits;
old stage gates and verbose output templates must not stay active alongside v2.
Historical `plan.md` is not an installation source. The swarm policy in
`.agent-workflow/SWARM.md` uses the host's native subagents when available and
permitted, and falls back to sequential slices otherwise. Built-in roles suffice.

Configure actual required project checks from manifests/existing CI using
`.agent-workflow/QUALITY.md`. Adapt the quality CI template for project runtime,
locked dependencies and services if equivalent required checks do not exist.
Missing commands/setup remain an explicit installation gap; do not claim CI is
enforced or branch protection enabled without checking the target repository.
Do not overwrite existing hooks, settings, CI or branch protection blindly.

Do not install dependencies, modify product code, commit, push or change remote
settings merely to install instructions. Show a concise diff summary and gaps.
Security templates and hooks are separate options; their scanner coverage is
limited and they do not enforce application tests or prove semantic correctness.

Copy the role files `agents_folder/*.md` into `.agents/agents/<name>/agent.md`
(for example `agents_folder/scout.md` -> `.agents/agents/scout/agent.md`) to
give the head the `coordinator` (`inherit`, follows parent session model) and
`scout`/`developer`/`checker` (`flash`) subagents from SWARM.md, called via
`invoke_subagent`. Each role file pins its `model:` in frontmatter.

Optional Antigravity `PreToolUse` commit/secret hook: copy `hooks_folder/precommit_guard.py`
into `.agents/hooks/precommit_guard.py` and merge `hooks_folder/hooks.example.json`
into `.agents/hooks.json` so `run_command` runs `secret_scan.py --staged` and
blocks `--no-verify` before `git commit`.

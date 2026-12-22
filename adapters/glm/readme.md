# Installation: zcode

Agent: follow [the installation guide](common/INSTALL.md), then use these mappings.

Install from `adapters/glm/` into the target project, preserving local customizations:
- `AGENTS.md` -> `AGENTS.md` (merge existing instructions).
- `common/` -> `.agent-workflow/` (includes WORKFLOW.md, QUALITY.md and runner).
- `DEFINITION_OF_DONE.md` -> project root (merge project-specific criteria).
- `skills_folder/` -> `.zcode/skills/`.
- `scripts_folder/` -> `.zcode/scripts/`.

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

Copy the role files `agents_folder/*.md` (not its `README.md`) into
`.zcode/agents/` to give the head the scout/developer/checker workers and the
specialist roles from SWARM.md with restricted tools. A role file is Markdown:
its frontmatter names the role, its description, its tools and
`injectAgentsMd: false`; its body is the role's whole instruction. Workers get
no project AGENTS.md, so every brief carries the conventions the worker needs.
ZCode loads `.zcode/agents/` and `.zcode/skills/` when a session starts or
is resumed. A running session may keep what it loaded, so a role or skill
added or changed later can stay invisible to its next turn: start a new
session (or reload the host) and confirm it with one worker start.
Every role is pinned to `model:
account:zai-individual-coding-plan/GLM-5.3-Flash` with `thoughtLevel: high`. If
the user's account differs, change `model:` in each installed role to the
value the ZCode model picker shows, with a `thoughtLevel:` the picker offers
for that model; a pinned model without a thought level does not start. If
the project also uses Codex, keep both tool sections in AGENTS.md; each
applies to its own tool.

Optional permission hook, local rules only: when the user asks for fewer
permission prompts, copy `hooks_folder/review_command.py` and
`hooks_folder/policy.json` into `.zcode/hooks/` and merge
`hooks_folder/config.example.json` into the user config `~/.zcode/cli/config.json`
(a home config: only on the user's request). The registration is per machine and
reaches each project's script through `${ZCODE_PROJECT_DIR}`, so a project without
`.zcode/hooks/review_command.py` is unaffected. It uses the `PreToolUse` event:
allowed and blocked commands then create no permission request at all, while on
`PermissionRequest` ZCode shows its approval card for every high-risk command
before asking the hook. A registration in the project's `.zcode/config.json`
is blocked by ZCode 4.0.0 ("Project hooks are pending workspace trust").
Read-only commands, git reads, the listed test and build tools and the kit's own
scripts run without a prompt; clearly dangerous commands are blocked with a
message; secrets, formatters, other scripts and everything else go to the user.
Nothing leaves the machine and no model is called. Extend the lists in
`policy.json`. Hook configuration is read when a session starts: reload the host,
then confirm that `git status` runs without a prompt and that the ZCode log
`~/.zcode/cli/log/zcode-<date>.jsonl` has a `hook.run.allowed` entry with source
`config.PreToolUse.0.0`. Remove the `hooks` key to turn the hook off.

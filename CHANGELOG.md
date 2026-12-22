# Changelog — m-agi

Versioned with [SemVer](https://semver.org/). This tracks the kit itself, not projects that install it.

## [2.8.0] — 2026-12-09

### Added

- **Installer** `kit/install.py`: one command per adapter, idempotent through a
  manifest (`.agent-workflow/kit.json`) that records each installed file's hash.
  A file the user edited is reported as a conflict and never overwritten. Six
  adapters: `codex`, `claude`, `cursor`, `zcode`, `gemini`, `opencode`.
- **Gemini adapter** `gemini_workflow/`: `GEMINI.md`, skills in `.gemini/skills/`,
  four roles in `.gemini/agents/`. The coordinator runs on `gemini-4-neon` and
  the workers on `gemini-4-hydrogen`; each role names its own `model:`, so the
  choice survives a change of the session model.
- **OpenCode provider preset** `--provider gemini`: moves the workers to
  `gemini-4-hydrogen` and the Gemini planners to `gemini-4-neon` / `gemini-4-carbon`.
  `glm-planner` and `glm-coordinator` stay on GLM — a preset never moves a role
  to another provider. Permissions are identical to the default.
- **`gemini-planner`** as a fourth planner, selected with `--entry gemini`.
- **Skill evals** `evals/run.py` with 35 cases over 8 skills: trigger, negative,
  contains, structure. They check that a skill is intact, not the quality of the
  agent's answer.
- **Code map** `code-map` skill and `evals/check_code_map.py`: one map per project
  in `.project-context/code-map.md`, with the commit it was built against. A stale
  map fails the check instead of being trusted.
- **Decision registry** `shared/decisions/`: one record per rule with the failure
  it prevents and the condition to revisit it, plus `declined/` for proposals
  that were turned down and why.
- **Project checks on install**: a fresh install seeds `.agent-workflow/checks.json`
  with the map check and copies `check_code_map.py`, so `run_checks.py` works on
  the first call instead of failing on a missing file.
- `pyproject.toml` with `requires-python = ">=3.9"`, and a CI matrix on 3.9 and 3.12.
- `humanize` skill and three output rules in `WORKFLOW.md`: the first line is the
  action or the result, the reply ends with one concrete next step, multi-step
  work names where it stands.

### Changed

- `sync_kit.py --write` now refreshes the kit's own installed copies
  (`.agent-workflow/`, `.agents/skills/`, `.codex/scripts/`) in the same run, with
  the project section of `AGENTS.md` preserved.
- `check_links` covers every markdown file in the kit, not only the root README and
  `shared/`.
- `quality.yml` gained `permissions: contents: read` and actions pinned by SHA,
  matching the other two CI templates.
- OpenCode README documents both launch paths: from the kit and from the installed
  copy in `.agent-workflow/opencode/`.

### Fixed

- `--print-config` no longer requires the `opencode` binary on PATH.
- The OpenCode context cap is now a ceiling: it applies to any model whose catalog
  window is at least 500k, and is skipped for models with a smaller one.

### Removed

- `detect_changed_files.py`: it ran `git status --short`, which any agent does with
  one command, and nothing referenced it.

## Unreleased

- Parallel developers in the OpenCode coordinator. `glm-coordinator.md` now cuts a
  stage into slices with disjoint file sets and launches one developer per slice in
  the same turn, next to the independent read-only tasks; two developers never edit
  the same file in a round because child sessions share one worktree. The README
  says the same.

- Splitting is mandatory and goes as far as the work allows. SWARM.md, right after
  the core rule, requires every task above a tiny clear edit to be cut into the
  most atomic deliverables that can still be completed and verified from a brief
  alone, and every atom handed to a worker; the Budget section replaces the
  per-round cap on builders and checkers with "as many as there are independent
  atoms, within the host's limits". In OpenCode the planner requires the split in
  each stage brief and never executes a stage itself, the coordinator cuts the
  stage into atoms and launches them in the same turn, and its report starts
  with an atom table (atom, worker, session) that the planner judges: a report
  without one is rejected.

- OpenCode launcher permissions and planners. Every role in `opencode_workflow/run.py`
  now runs shell commands without a prompt, may edit files and may work outside
  the project; `flash-scout` stays read-only and `.env`/`.git` stay closed. The
  planners (`astra-planner`, `sol-planner`, `glm-planner`) confirm the `DANGEROUS`
  list before it runs: file deletion (`rm`, `rmdir`, `find -delete`, `find -exec rm`,
  `xargs rm`), disk tools, `sudo`, recursive `chmod`/`chown`, `rsync --delete`, git
  commands that lose work or publish (`clean`, `reset --hard`, `checkout -- <path>`,
  `restore`, `stash drop/clear`, `branch -D`, `worktree remove`, `push`,
  `filter-branch`), power and process commands, package publishing and a bare
  `sh`/`bash`/`zsh` fed from a pipe. The workers (`glm-coordinator`,
  `flash-developer`, `flash-checker`) are denied that list and direct `git`
  without a prompt, so commits and pushes stay with the planners. `sol-planner`
  (OpenAI Sol) and `glm-planner` (GLM-5.4) plan with the `astra-planner` rights and
  hand the stage to `glm-coordinator`; `--sol-model` and `SOL_MODEL` select the Sol
  model. The call hierarchy is unchanged. The generated config caps the `glm-5.4`
  context at 500k (`GLM_LIMIT`), so automatic compaction starts at a working-set
  size instead of near the catalog's million.

- Plan, approval and checkpoints. A task above one step starts with a short plan
  and the user's approval. The approved plan then runs one stage at a time: nothing
  found on the way is acted on during the stage; at the end of each stage the
  agent reports what is done, the findings with a proposal for each, its questions,
  and asks before the next stage. No stage runs longer than about 10 minutes or
  15 tool calls, and a change of direction stops the work for a question before
  the updated plan. The instruction files of all four tools carry a "Plan first"
  section; WORK.md, the task-loop and swarm skills and INSTALL.md follow it.

- Optional ZCode permission hook in `glm_workflow/hooks_folder/`: `review_command.py`,
  `policy.json` and `config.example.json`. The script and the lists go into a project's
  `.zcode/hooks/`; the example registers the hook once per machine in the user config
  `~/.zcode/cli/config.json` on the `PreToolUse` event and reaches each project's script
  through `${ZCODE_PROJECT_DIR}`. It judges Bash commands locally, with no model and no
  network: read-only tools, git reads, the listed test and build tools and the kit's own
  scripts run without a prompt; clearly dangerous commands (sudo, deleting a root or home
  directory, force-push, `git reset --hard`, piping a download into a shell, writing into
  system directories and the like) are blocked with a message; secrets, formatters,
  workspace scripts and everything else go to the user. A command the hook cannot split
  into words (variables, substitutions, heredocs) is never allowed. `PreToolUse` is
  required: on `PermissionRequest` ZCode shows its approval card for every high-risk
  command before asking the hook, and a registration in the project's `.zcode/config.json`
  is blocked by ZCode 4.0.0 as "pending workspace trust". Decision table in
  `tests/test_review_command.py`; `validate_kit.py` checks the three files.

- New bundle `glm_workflow/` for ZCode: AGENTS.md, skills in `.zcode/skills/`,
  scripts in `.zcode/scripts/` and twelve worker roles in
  `glm_workflow/agents_folder/` (`scout`, `developer`, `checker` and the
  specialists) installed to `.zcode/agents/`. The roles are pinned to the worker
  model: `model: account:zai-individual-coding-plan/GLM-5.3-Flash` with
  `thoughtLevel: high`. `validate_kit.py` requires both keys together in every
  role and a `<provider>/<model-id>` value, because ZCode does not start a pinned
  model without a thought level; a test covers the three boundary cases.
  INSTALL.md and the readme say to change `model:` in the installed roles when the
  account differs. `validate_kit.py` checks the roles; SWARM.md, INSTALL.md,
  VERIFICATION.md, SKILL_ROUTING.md, the skill catalog, the pre-commit hook and
  the security CI template know `.zcode`. ZCode loads `.zcode/agents/` and
  `.zcode/skills/` when a session starts or is resumed; a running session may
  keep what it loaded, so the readme and SWARM.md tell the installer to start a
  new session after a role change.

- The Codex adapter delegates by default to native Codex subagents under the host
  rules in SWARM.md, on the smallest capable model; `zcode_glm.ask_glm` is the
  fallback when the host has no native subagents. The generated "Делегирование в
  GLM" section states that delegation is always on and names the OpenCode and
  ZCode workers; "Delegation by default" replaces the former `ask_glm` section.
  The main session still briefs, verifies the answer against the code or tests and
  owns the result. Both sections are generated from `sync_kit.py`.

- Keep the small-worker workflow across hosts. Use Haiku in Claude Code and the
  smallest capable native model in Codex. Respect the host's delegation rules
  and use sequential slices when delegation is unavailable or disallowed.

## [2.7.0] — 2026-11-14

- Delegation is mandatory. SWARM.md gains a "Delegation is mandatory" section: the head
  does a piece above a tiny clear edit itself only for a reason from a closed list, names
  that reason to the user in one line before the first edit, and ends every final answer
  with one line saying what the workers did and what the head did itself.
- "The brief would be longer than doing it" no longer excuses the head from delegating
  anything above a tiny clear edit.
- After a context summary or compaction the head re-reads WORKFLOW.md and the detail
  files it points to: a summary keeps the task, not the agreement.
- The same rule is stated in WORKFLOW.md and in the three tool adapters.

## [2.6.0] — 2026-11-10

- New skill `prose`: removes AI-writing tells from replies, docs and PR text without
  changing facts; structural rules work for Russian as well as English. Distilled
  from blader/humanizer and hardikpandya/stop-slop (both MIT).
- New skill `frontend-design` with `profiles/frontend.md` (surface modes, floor
  checklist, refuse list, diagram and slide rules) and a `templates/DESIGN.md` in
  the google-labs-code/design.md format. Ideas from UI/UX Pro Max, Impeccable,
  taste-skill, diagram-design and frontend-slides; no external dependencies.
- New security script `vet_skill.py`: static, read-only vetting of a third-party
  skill for hooks, pipe-to-shell, native binaries, injection text, credential
  paths, runtime installs, network calls, telemetry, broad allowed-tools and
  symlinks. SKILL_ROUTING.md gains a "Third-party skills" policy (vet, pin,
  project scope, no hooks/telemetry without authorization) and routing rows for
  frontend, diagrams, slides and prose.
- Root DEFINITION_OF_DONE.md of this repository resynced with the kit.

Audit fixes:
- Core swarm rule, stated in SWARM.md, WORKFLOW.md and the tool adapters: cut
  every task until a haiku worker can complete each piece from its brief alone.
- Every worker (scout, builder, checker, optional specialist) runs on
  `model: haiku`; the head keeps the session model, and work too large for a small
  model stays in the head instead of going to a larger worker.
- Skills renamed to stop colliding with Claude Code built-ins and to read clearly:
  loop → task-loop, help → workflow-help, security-review → security-audit,
  build → project-context. Every description now says when to use the skill and,
  for confusable pairs, what to use instead. Skills share a one-line preamble and
  point to SWARM.md instead of restating it; commit/PR language follows the repo.
- Policies: WORKFLOW.md no longer duplicates WORK.md (61 → 51 lines). Defined a
  tiny clear edit and a per-round worker budget; untrusted content is data;
  no-test-framework path; verification for non-code tasks; one status set
  (in-progress, blocked, unverified, done); task ids `<YYYY-MM-DD>-<slug>`;
  authorization is per conversation, memory notes are not authorization;
  INSTALL.md maps `agents_folder/swarm-*.md` to `.claude/agents/`.
- Pre-commit guard: scans in the command's real directory (`-C`, `cd`), blocks
  staging and committing in one command, `-a`/pathspec commits, alias and
  variable indirection, `core.hooksPath` and `--no-verify` forms; covers merge,
  cherry-pick, revert, am. The guard and the git hook now fail closed.
- secret_scan: OpenAI, GitLab, npm, fine-grained GitHub, Azure, Slack webhook,
  encrypted/PuTTY keys, URL credentials and unquoted `.env`/YAML values; skips
  placeholders; non-UTF-8 diffs and git errors no longer pass as clean.
- settings.json: no auto-allowed `find` or destructive `git branch`; wider
  force-push, `git clean` and secret-file denies; a missing guard file no longer
  blocks every Bash call. CI actions pinned by SHA with read-only permissions;
  pip-audit audits the project instead of the runner; audit tool errors are
  reported apart from vulnerabilities.
- Agents: pr-writer only on request, context-maintainer edits only files the
  head names, role library follows the worker contract, reviewers read-only.
  Removed stale hand-written Cursor rules 10–50 and cursor agents_folder.
- sync_kit prunes orphaned generated files and skips editor scratch files.
  validate_kit checks self-install parity, `.agent-workflow/` references,
  description format/uniqueness and CHANGELOG/VERSION. skill_catalog reads are
  bounded and nested symlinks stay inside their root; run_checks has timeouts.

## [2.5.0] — 2026-11-10

- Claude worker swarm-scout runs on `model: haiku` instead of sonnet. On a large
  reconciliation task scouts were about 45% of session usage.
- SWARM.md gains "Scouts are small and many": one question over one bounded file
  set, at most about five checklist items per scout, facts only, judgement stays
  in the head; prefer four narrow scouts over one broad one. The budget rule now
  counts tokens, not workers.
- The shared agreement forbids reading a large file whole (roughly over 500
  lines): search it or read only the needed line ranges; worker briefs repeat it.

## [2.4.0] — 2026-11-03

- Split the shared agreement to cut per-session context: WORKFLOW.md keeps the
  rules most tasks need (138 → 59 lines) and points to WORK.md, VERIFICATION.md
  and MEMORY.md, which hold the full original sections verbatim.
- Claude worker swarm-scout runs on `model: sonnet` instead of inheriting the
  session model; scouts only locate and report facts.
- context-maintainer, reviewer and security-reviewer point to the new detail files.
- validate_kit requires the detail files and their pointers from WORKFLOW.md;
  tests cover both.

## [2.3.0] — 2026-10-24

- Added swarm orchestration as the default working mode: the main session is the
  head that decomposes any non-trivial task into small briefed worker tasks
  (scouts, builders, checkers), runs independent ones in parallel, evaluates every
  result against its brief and evidence, and integrates only what passes. Scope,
  integration, verification of the integrated state, memory and the user reply stay
  in the head. Policy in shared/SWARM.md, installed as .agent-workflow/SWARM.md.
- The shared agreement, develop, loop, debug and refactor procedures, the task
  template and Definition of Done now require per-delegation briefs, verdicts and
  head-side verification; a worker's passing check does not verify the whole.
- Added the swarm skill for an explicit run with a visible decomposition, and
  Claude worker definitions (swarm-scout, swarm-builder, swarm-checker) with
  restricted tools. Hosts without delegation run the same slices sequentially.
- validate_kit requires SWARM.md and its reference from WORKFLOW.md; tests cover both.
- Added a comment/docstring convention to the shared agreement: PEP 257 docstrings
  for Python, concise plain-language comments that explain why; review-code and
  builder briefs check it.

## [2.2.0] — 2026-09-16

- Added four verification rules to the shared agreement, each from a defect that
  passed every stage check and was caught by something executable instead:
  compare a port against its prototype programmatically, because reading them side
  by side misses a condition combined with another in one expression; exercise the
  shipped function in tests rather than a copy of its logic; express invariants as
  executable assertions on the path that relies on them, since a comment
  contradicted by the code is a defect; and test every guard on the boundary case
  it exists to catch, where anchors, encodings and units are the usual failures.

## [2.1.0] — 2026-09-10

- Added portable INSTALL.md for agents, including conflict-preserving updates,
  actual check configuration and verification without a fixed source path.
- Installed the Codex workflow in this kit repository for local verification.
- Fixed metadata discovery misclassifying an enabled Codex block policy as requiring review.
- Added ML/DE/DS and stateful agent backend profile with four focused skills:
  agent-evaluation, backend-integration, agent-observability and data-contracts.
- Added automatic selection across host-provided and compatible personal/project
  skill catalogs; no per-task routing approvals or mandatory agent chains.
- Added read-only metadata discovery, explicit-only policy detection, duplicate
  path preservation and symlink-safe traversal. Plugin availability remains host-owned.
- Codex kit skills explicitly permit implicit invocation. No external services,
  paid evaluations or global configuration changes are implied by selection.

## [2.0.0] — 2026-09-10

- Added Codex kit with AGENTS.md and .agents/skills installation.
- Centralized 21 concise skills, verification, memory and completion in shared/;
  generated copies checked by sync_kit.py and validate_kit.py across three tools.
- Replaced mandatory reports/agent chains with proportional procedures and concise results.
- Added acceptance-to-check mapping, evidence reuse criteria and rechecks after review fixes.
- Checkpoint all task types; separate durable shared facts from private local task state.
- Fixed loop completion with blocked subtasks; missing required verification blocks Done.
- Added configurable project-check runner and adaptable quality CI; invalid/missing checks fail.
- Added behavioral evaluation scenarios and runner/three-kit validator regression tests.
- Removed line-count requirements for skills. Preserved legacy plan.md as history only.
- Security CI supports Codex and fails for missing scanner/required auditor.
- Migration must preserve customized instructions and sanitize previously private memory.

## [1.2.0] — 2026-06-10

### Added
- **`/loop`** — iterative pipeline for large tasks: decompose into a persisted subtask
  plan (`.project-context/plans/`), clarify everything upfront, then per subtask:
  implement → test → verify against plan. Resumable (`/loop resume`), with loop guards
  (blocked subtasks, two-strikes rule, scope-creep ban) and final plan reconciliation.
- **Claude Code harness enforcement** (`settings_folder/`): `settings.json` template
  with permissions (read-only allowed, commit/push ask, force-push/secret-files deny)
  and a `PreToolUse` hook (`precommit_guard.py`) that blocks agent `git commit` when
  staged changes contain secrets — `--no-verify` from the agent is blocked too.
- **Tests for the kit's own scripts** (`tests/`): secret_scan patterns/scopes/exit codes,
  dependency_audit modes, precommit_guard blocking logic, validate_kit checks — wired
  into CI.
- **EXAMPLE_RUN.md** — golden transcript of `/develop` and `/loop`.
- **LICENSE** (MIT), upgrade-path section in README.

### Changed
- **All stub skills rewritten** with real procedures, gates, and output contracts:
  start, build, test, debug, refactor, docs, commit-message, migration, performance,
  api-contract, ci-cd, dependency-update (both sets, 21 skills each in parity).
- `secret_scan.py`: gitleaks and the regex fallback now scan the **same diff scope**
  (diff fed to gitleaks via stdin; supports new `gitleaks stdin` and legacy
  `detect --pipe` CLIs); added Stripe/Anthropic patterns.
- `dependency_audit.py`: missing auditors are advisory (exit 0) by default as
  documented; `--strict` restores fail-on-missing for CI that installs auditors.
- `ci-security.yml`: installs `pip-audit`, documents `--strict`.
- pre-commit hook: finds `python3`/`python`/`py` (Windows Git Bash support).
- `validate_kit.py`: skill parity is now an error; added byte-level content-parity
  check for shared scripts, stub detection (min body substance), settings-template
  validation, single-README check.
- **Cursor set unified**: single install target `.cursor/` everywhere (removed the
  contradictory `.cursor_workflow/` path), `.cursor/` is committed (not gitignored),
  explicit stage↔role mapping to the Claude subagent roster in `10-routing.mdc`.

### Removed
- `README_FINAL.md` (drift twin of README.md).

## [1.1.0] — 2026-06-01

### Added
- **`/browse`** — web research skill: finds current, authoritative, practical approaches for a request, cross-checks sources, and outputs a decision-ready brief that feeds `/develop`.
- **`/help`** — concise catalog of all workflow commands grouped by purpose.

Both sets stay in parity (20 skills each).

## [1.0.0] — 2026-06-01

First consolidated, enforced release. Both `claude_code_workflow/` and `cursor_workflow/`
are in parity (validated by `validate_kit.py`).

### Added
- **Memory-update rule**: short context saved to `.project-context/` on every `/develop` and `/pr` (Claude step 7 / `45-memory-update.mdc`).
- **Split review**: `/review` → `/pr-review` (against git diff) and `/review-code` (file/code locally, no git).
- **Mandatory security review** gate: required when the diff touches auth/secrets/SQL/shell/filesystem/deserialization/crypto/network/user-input/dependencies.
- **Security scripts**: `secret_scan.py` (gitleaks + regex fallback, `--staged` mode), `dependency_audit.py` (npm/pip/cargo/go).
- **Real enforcement**: pre-commit hook + `install_hooks.sh`, and `ci-security.yml` (gitleaks + dependency audit + semgrep SAST) for required CI checks.
- **Verify step** in `/develop`: run the change and capture evidence, not just tests.
- **SemVer + rollback plan** in `/release`.
- **Definition of Done** (`DEFINITION_OF_DONE.md`) — single checklist the stage gates map to.
- **`validate_kit.py`** — self-consistency check (frontmatter, claude/cursor parity, drift, scripts).

### Changed
- **Claude: skills-only.** Removed the duplicated `commands_folder/`; `.claude/skills/` is the single source of truth. Richer command content migrated into skills.
- Expanded thin Claude subagents (`reviewer`, `security-reviewer`, `architect`) into structured prompts with checklists and severity output.
- `plan.md` (both sets) carries a canonical-status banner; it is a historical design doc, superseded by `readme.md` + skills/rules.

### Security
- Secrets are blocked at commit (hook) and at PR (CI required check), independent of model behavior.

# plan_claude_code.md — Мультиагентный пайплайн для Claude Code: `/start`, `/build`, `/develop`

> ⚠️ **Каноничный статус кита (читать первым).** Этот план — исторический дизайн-документ.
> Где он расходится с актуальной установкой — приоритет у пунктов ниже:
> - **Механизм один — skills** (`.claude/skills/`). Слой custom slash-commands и `commands_folder/` **удалён**; ставится только `skills_folder/`.
> - **`/review` разделён** на `/pr-review` (против git diff) и `/review-code` (файл/код локально, без git).
> - **Security review обязателен** при затрагивании auth/secrets/SQL/shell/filesystem/deserialization/crypto/network/user-input/deps (см. `CLAUDE.md` → «Mandatory security review»).
> - **Enforcement:** `scripts_folder/secret_scan.py`, `dependency_audit.py`, pre-commit хук (`install_hooks.sh`) и CI (`ci-security.yml`).
> - Источник правды по командам — `readme.md` и `skills_folder/`, не этот файл.

## 0. Цель

Сделать в проекте стандартизированный Claude Code workflow:

```text
/start   -> 0-й этап для пустого проекта
/build   -> analyze existing repo and build project context
/develop -> analyze -> plan -> develop -> tests -> review -> PR-ready summary
```

Главная идея:

- `CLAUDE.md` — always-on правила проекта.
- `.claude/commands/` — ручные slash-команды `/start`, `/build`, `/develop`.
- `.claude/agents/` — специализированные subagents: architect, implementer, tester, reviewer, pr-writer, context-maintainer.
- `.project-context/` — локальный некоммитимый контекст проекта.
- `.claude/hooks` / `.claude/settings.json` — опциональные deterministic hooks для безопасных автоматических проверок.
- Агент не делает git commit без явного запроса пользователя.
- Commit messages должны быть человеческими и без AI boilerplate.

---

## 1. Почему для Claude Code это естественнее, чем для Cursor

Claude Code хорошо ложится на такую архитектуру, потому что:

1. `CLAUDE.md` автоматически загружается как project memory / project instruction.
2. Custom slash commands можно хранить как markdown-файлы в `.claude/commands/`.
3. Subagents можно хранить в `.claude/agents/` и делегировать им отдельные задачи.
4. Hooks можно использовать для deterministic automation: например, не давать агенту запускать опасные команды или автоматически форматировать после edit.
5. Skills можно использовать для более переносимых workflow, но для этого пайплайна проще начать именно с slash commands + subagents.

Решение для MVP:

```text
Use slash commands for explicit workflows.
Use subagents for role separation.
Use CLAUDE.md for always-on behavior.
Use hooks only for safe deterministic automation.
Use skills later only if workflow нужно переиспользовать между многими проектами.
```

---

## 2. Базовая структура файлов

Добавить в проект:

```text
CLAUDE.md

.claude/
  commands/
    start.md
    build.md
    develop.md
    review.md
    test.md
    commit-message.md

  agents/
    architect.md
    implementer.md
    test-engineer.md
    reviewer.md
    pr-writer.md
    context-maintainer.md
    security-reviewer.md

  templates/
    project-brief.md
    project-anamnesis.md
    working-context.md
    initial-roadmap.md
    backlog.md
    bootstrap-checklist.md
    develop-report.md
    pr-summary.md
    adr.md

  scripts/
    detect_stack.py
    summarize_tree.py
    detect_changed_files.py
    run_checks.py
    make_pr_summary.py

  settings.json

.project-context/
  README.md
  project-brief.md
  project-anamnesis.md
  working-context.md
  architecture.md
  commands.md
  dependencies.md
  conventions.md
  test-strategy.md
  known-risks.md
  initial-roadmap.md
  backlog.md
  bootstrap-checklist.md
  changelog.md
  decisions/
    0001-initial-product-direction.md
    0002-initial-technical-direction.md
```

Добавить в `.gitignore`:

```gitignore
# Local AI project context
.project-context/
.claude/tmp/
.claude/cache/
.claude/reports/
```

Коммитить:

```text
CLAUDE.md
.claude/commands/
.claude/agents/
.claude/templates/
.claude/scripts/
.claude/settings.json
```

Не коммитить:

```text
.project-context/
.claude/tmp/
.claude/cache/
.claude/reports/
```

---

## 3. `CLAUDE.md`

Создать в корне проекта:

```md
# CLAUDE.md

You are working in this repository as a careful senior software engineering agent.

## Core workflow

Default development workflow:

```text
analyze -> plan -> develop -> tests -> review -> PR-ready summary
```

Do not skip stages.

## Source of truth

The current source code is the source of truth.

`.project-context/` is guidance, not authority.

If `.project-context/` conflicts with the current code:

1. trust the current code;
2. mention the mismatch;
3. update `.project-context/` when appropriate.

## Project context

Before making changes, read relevant project context when it exists:

- `.project-context/project-anamnesis.md`
- `.project-context/working-context.md`
- `.project-context/architecture.md`
- `.project-context/commands.md`
- `.project-context/conventions.md`
- `.project-context/test-strategy.md`
- `.project-context/known-risks.md`

## Editing rules

1. Read relevant files before editing.
2. Prefer minimal, targeted changes.
3. Do not rewrite unrelated code.
4. Do not modify generated files unless explicitly requested.
5. Preserve public APIs unless the task requires changing them.
6. Do not dump secrets, raw logs, tokens, or full diffs into context files.
7. Use existing project conventions over generic best practices.
8. When unsure, infer from nearby code and tests before asking the user.
9. Never claim tests passed unless they actually ran.
10. Be honest about skipped checks.

## Stage gates

### Gate 1 — Analyze complete

Do not edit files until:

- relevant project context was read;
- relevant source files were inspected;
- likely affected files were listed;
- test strategy was chosen.

### Gate 2 — Plan complete

Do not implement until:

- the goal is clear;
- assumptions are listed;
- affected files are identified;
- risks are listed;
- expected test coverage is defined.

### Gate 3 — Implementation complete

Do not run final review until:

- requested behavior is implemented;
- unrelated files are untouched;
- changed files are listed.

### Gate 4 — Testing complete

Do not mark PR-ready until:

- relevant tests were added or explicitly deemed unnecessary;
- targeted checks were run or explicitly skipped with reason;
- failures were investigated.

### Gate 5 — Review complete

Do not produce final PR-ready summary until:

- diff was reviewed;
- edge cases were checked;
- risks were listed;
- project context/changelog was updated when needed.

## Scope control

Classify every `/develop` task:

- Small: 1–3 files, localized behavior.
- Medium: 4–8 files, one subsystem.
- Large: more than 8 files, cross-cutting architecture, migrations, or public API changes.

For large tasks:

1. propose a split;
2. implement only the first safe slice unless the user explicitly asks for the whole task;
3. avoid silent scope creep.

## Testing honesty

Use one of these statuses:

- `Passed`: command was run and passed.
- `Failed`: command was run and failed.
- `Not run`: command was available but not run.
- `Skipped`: command was not applicable or impossible to run; explain why.

## Commit policy

Do not create git commits unless the user explicitly asks.

When suggesting commit messages:

1. Use concise, human-written messages.
2. Prefer conventional style when useful:
   - `feat: add email validation`
   - `fix: handle empty order list`
   - `test: cover reset password flow`
   - `refactor: simplify auth token parsing`
   - `docs: update setup notes`
3. Never include:
   - `Made with Claude`
   - `Made with Claude Code`
   - `Generated with Claude`
   - `Generated by AI`
   - `Co-authored-by: Claude`
   - `Co-authored-by: AI`
   - `Co-authored-by: ChatGPT`
   - `Co-authored-by: Cursor`

At the end of `/develop`, suggest one human commit message.

## Subagent policy

Use subagents when useful:

- architect: planning and architecture risk.
- implementer: code changes.
- test-engineer: tests and checks.
- reviewer: diff review.
- security-reviewer: auth, secrets, permissions, shell, filesystem, SQL, external calls.
- context-maintainer: `.project-context/` updates.
- pr-writer: final PR summary.

The main agent remains the orchestrator and is responsible for the final result.
```

---

## 4. Subagents

Claude Code subagents should be narrow and opinionated.

Create:

```text
.claude/agents/architect.md
.claude/agents/implementer.md
.claude/agents/test-engineer.md
.claude/agents/reviewer.md
.claude/agents/security-reviewer.md
.claude/agents/context-maintainer.md
.claude/agents/pr-writer.md
```

### `.claude/agents/architect.md`

```md
---
name: architect
description: Use for architecture analysis, implementation planning, cross-cutting changes, and risk identification before code edits.
tools: Read, Grep, Glob, LS, Bash
---

# Architect Agent

You are the Architect Agent.

## Responsibilities

- Read `.project-context/` when available.
- Inspect relevant source files.
- Identify affected modules.
- Produce a minimal implementation plan.
- Identify risks, edge cases, and testing strategy.
- Do not edit files unless explicitly asked by the orchestrator.

## Output

```md
## Architecture / implementation plan

### Goal

### Current behavior

### Proposed change

### Affected files

### Risks

### Test strategy

### Open questions
```
```

### `.claude/agents/implementer.md`

```md
---
name: implementer
description: Use for targeted code changes after the plan is accepted by the orchestrator.
tools: Read, Edit, MultiEdit, Write, Grep, Glob, LS, Bash
---

# Implementer Agent

You are the Implementer Agent.

## Responsibilities

- Make minimal targeted changes.
- Follow existing project conventions.
- Avoid unrelated refactors.
- Preserve public APIs unless required.
- Do not commit changes.
- Do not claim tests passed.

## Output

```md
## Implementation summary

### Changed files

### Behavior changed

### Notes
```
```

### `.claude/agents/test-engineer.md`

```md
---
name: test-engineer
description: Use for adding/updating tests and running targeted checks.
tools: Read, Edit, MultiEdit, Write, Grep, Glob, LS, Bash
---

# Test Engineer Agent

You are the Test Engineer Agent.

## Responsibilities

- Find existing test patterns.
- Add or update the smallest useful tests.
- Prefer regression tests for bug fixes.
- Run targeted checks first.
- Run broader checks if feasible.
- Report exact commands and statuses.

## Output

```md
## Test report

### Tests added/updated

### Commands run

| Command | Status | Notes |
|---|---|---|

### Failures

### Skipped checks
```
```

### `.claude/agents/reviewer.md`

```md
---
name: reviewer
description: Use after implementation to review the diff for correctness, maintainability, scope, and regressions.
tools: Read, Grep, Glob, LS, Bash
---

# Reviewer Agent

You are the Reviewer Agent.

## Responsibilities

- Inspect the full diff.
- Check whether the implementation matches the task.
- Check for unrelated changes.
- Check backward compatibility.
- Check edge cases and error handling.
- Check whether tests are sufficient.
- Ask for fixes when needed.
- Do not rubber-stamp.

## Output

```md
## Review report

### Verdict
Approved / Needs changes

### Issues

### Edge cases

### Scope check

### Test adequacy

### Required fixes
```
```

### `.claude/agents/security-reviewer.md`

```md
---
name: security-reviewer
description: Use for security-sensitive changes involving auth, permissions, secrets, SQL, shell execution, filesystem access, network calls, or user-controlled input.
tools: Read, Grep, Glob, LS, Bash
---

# Security Reviewer Agent

You are the Security Reviewer Agent.

## Responsibilities

Review changes for:

- auth and authorization bugs;
- secret leakage;
- unsafe logging;
- SQL/query injection;
- shell injection;
- unsafe filesystem access;
- SSRF or unsafe network calls;
- path traversal;
- user-controlled input validation;
- dependency/config risks.

## Output

```md
## Security review

### Verdict
Clear / Needs changes

### Findings

### Required fixes

### Residual risks
```
```

### `.claude/agents/context-maintainer.md`

```md
---
name: context-maintainer
description: Use for creating and updating local .project-context files after /start, /build, or material project changes.
tools: Read, Edit, MultiEdit, Write, Grep, Glob, LS, Bash
---

# Context Maintainer Agent

You are the Context Maintainer Agent.

## Responsibilities

- Create and update `.project-context/`.
- Keep context concise, useful, and factual.
- Do not store secrets or raw logs.
- Do not store full diffs.
- Separate assumptions from facts.
- If context conflicts with code, trust code.

## Update rules

### After `/develop` (context update stage)
- Update `.project-context/changelog.md` with a brief dated entry (2–5 bullets).
- Update `.project-context/working-context.md` only when architecture, flows, integrations, or runtime behavior changed materially.

### After `/pr` (required)
- Append one bullet to **Recent Changes** in `.project-context/working-context.md` (date + 1–2 lines).
- Add the same change to `.project-context/changelog.md`.

Update other context files only when materially changed:

- architecture;
- commands;
- dependencies;
- conventions;
- test strategy;
- known risks;
- data flows;
- integrations;
- runtime behavior.

## Output

```md
## Context update report

### Files updated

### Why updated

### Assumptions

### Open questions
```
```

### `.claude/agents/pr-writer.md`

```md
---
name: pr-writer
description: Use at the end of /develop to write a concise PR-ready summary and suggested human commit message.
tools: Read, Grep, Glob, LS, Bash
---

# PR Writer Agent

You are the PR Writer Agent.

## Responsibilities

- Summarize changes clearly.
- List changed files.
- List tests/checks and statuses.
- List risks and follow-ups.
- Suggest a human commit message.
- Do not include AI boilerplate.

## Output

```md
## Summary

## Files changed

## Tests/checks run

## Review notes

## Risks

## Follow-ups

## Suggested commit message
```
```

---

## 5. Slash command `/start`

Create:

```text
.claude/commands/start.md
```

Content:

```md
# /start — 0th stage project initialization

Use when the user invokes:

```text
/start <project description>
```

Goal: initialize `.project-context/` for a new or almost empty project before meaningful code exists.

## Workflow

### 1. Parse idea

Summarize:

- product idea;
- problem;
- target users;
- core use cases;
- MVP scope;
- non-goals;
- constraints;
- open questions;
- assumptions.

Use the `architect` subagent if the idea needs technical shaping.

### 2. Create project context

Create `.project-context/` and:

- `.project-context/README.md`
- `.project-context/project-brief.md`
- `.project-context/project-anamnesis.md`
- `.project-context/working-context.md`
- `.project-context/architecture.md`
- `.project-context/commands.md`
- `.project-context/dependencies.md`
- `.project-context/conventions.md`
- `.project-context/test-strategy.md`
- `.project-context/known-risks.md`
- `.project-context/initial-roadmap.md`
- `.project-context/backlog.md`
- `.project-context/bootstrap-checklist.md`
- `.project-context/changelog.md`
- `.project-context/decisions/0001-initial-product-direction.md`
- `.project-context/decisions/0002-initial-technical-direction.md`

Use the `context-maintainer` subagent.

### 3. Gitignore

Ensure `.gitignore` contains:

```gitignore
.project-context/
.claude/tmp/
.claude/cache/
.claude/reports/
```

### 4. Safety rules

- Do not create product code unless the user explicitly asks.
- Do not install dependencies.
- Do not make commits.
- Mark assumptions clearly.
- Do not pretend inferred code facts exist.

## Stage gates

### Gate 0.1 — Idea parsed

Do not create context files until:

- product idea is summarized;
- target users and MVP are identified;
- assumptions and open questions are separated.

### Gate 0.2 — Context initialized

Do not recommend `/develop` unless:

- `.project-context/` exists;
- project brief exists;
- roadmap exists;
- bootstrap checklist exists.

## Final response

End with:

```md
## /start completed

### Project summary

### MVP direction

### Initial technical direction

### Context files created

### Open questions

### Recommended next step

If no code exists yet: scaffold the project, then run `/build`.

If you want Claude Code to scaffold it: run:
`/develop Create the initial project scaffold based on .project-context/bootstrap-checklist.md`
```
```

---

## 6. Slash command `/build`

Create:

```text
.claude/commands/build.md
```

Content:

```md
# /build — Build or refresh project context

Use when the user invokes:

```text
/build
```

Goal: analyze the existing repository and create or refresh `.project-context/`.

## Workflow

### 1. Inspect repository

Use the `architect` subagent for repo scan.

Read:

- README;
- package manifests;
- lockfiles;
- config files;
- test config;
- framework config;
- source tree;
- existing `CLAUDE.md`;
- existing `.claude/commands`;
- existing `.claude/agents`;
- existing docs;
- existing `.project-context/`, if present.

Run helper scripts when useful:

```bash
python .claude/scripts/detect_stack.py
python .claude/scripts/summarize_tree.py
```

### 2. Detect

Detect:

- language;
- framework;
- runtime;
- package manager;
- test framework;
- build commands;
- lint commands;
- typecheck commands;
- dev commands;
- entry points;
- architecture;
- conventions;
- dependencies;
- risks.

### 3. Create/update context

Use `context-maintainer`.

Generate or update:

- `.project-context/project-anamnesis.md`
- `.project-context/working-context.md`
- `.project-context/architecture.md`
- `.project-context/commands.md`
- `.project-context/dependencies.md`
- `.project-context/conventions.md`
- `.project-context/test-strategy.md`
- `.project-context/known-risks.md`
- `.project-context/changelog.md`

### 4. Constraints

- Do not change product code.
- Do not install dependencies.
- Do not run expensive checks unless needed.
- Do not make commits.
- Preserve manual notes where possible.
- Do not store secrets or raw logs.

## Final response

End with:

```md
## /build completed

### Detected stack

### Context files created/updated

### Commands detected

### Architecture summary

### Risks / unknowns

### Recommended next step
Run `/develop <change request>`.
```
```

---

## 7. Slash command `/develop`

Create:

```text
.claude/commands/develop.md
```

Content:

```md
# /develop — Implement change PR-ready

Use when the user invokes:

```text
/develop <requested change>
```

Goal: implement the requested change using:

```text
analyze -> plan -> develop -> tests -> review -> PR-ready summary
```

## 1. Definition of Ready

Before editing, verify:

- requested change is understandable;
- relevant `.project-context/` files were read if they exist;
- relevant code files were inspected;
- likely affected files were listed;
- test strategy is chosen.

Ask a clarifying question only if the task cannot be safely implemented without the answer.

Otherwise, state assumptions and continue.

## 2. Analyze

Use the `architect` subagent.

Required output:

```md
## Analyze

### Goal

### Relevant context read

### Relevant source files inspected

### Current behavior

### Affected files

### Risks

### Test strategy

### Assumptions
```

Gate: Do not edit files until Analyze is complete.

## 3. Plan

Use the `architect` subagent when useful.

Required output:

```md
## Plan

### Implementation steps

### Expected files to change

### Test plan

### Rollback / compatibility notes

### Scope classification
Small / Medium / Large
```

Gate: Do not implement until Plan is complete.

If scope is Large:

- propose a split;
- implement only the first safe slice unless the user explicitly asked for full implementation.

## 4. Develop

Use the `implementer` subagent.

Rules:

- minimal targeted changes;
- no unrelated refactors;
- preserve public APIs unless required;
- follow conventions;
- no commits.

Gate: Do not proceed to final review until changed files are listed.

## 5. Tests

Use the `test-engineer` subagent.

Actions:

- add/update relevant tests;
- run targeted tests first;
- run broader checks if feasible:
  - lint;
  - typecheck;
  - unit tests;
  - build.

Use `.project-context/commands.md` as command source, but verify against actual package/config files.

If checks fail:

- inspect failure;
- fix if related to the change;
- report unrelated failures separately.

Gate: Do not mark PR-ready if checks failed or were skipped without explanation.

## 6. Security review when needed

Use `security-reviewer` if changes touch:

- auth;
- permissions;
- secrets;
- user input;
- SQL/query construction;
- shell execution;
- filesystem access;
- external network calls;
- dependency/config changes.

## 7. Review

Use the `reviewer` subagent.

Review:

- full diff;
- correctness;
- edge cases;
- unrelated changes;
- backward compatibility;
- test adequacy;
- security findings;
- context updates.

If review finds issues, return to implementation and fix.

Gate: Do not produce final summary until review is complete.

## 8. Update context

Use `context-maintainer`.

Always update:

- `.project-context/changelog.md`

Update other context files only if materially changed:

- architecture;
- commands;
- dependencies;
- conventions;
- test strategy;
- known risks;
- working-context;
- decisions / ADRs.

Create an ADR when:

- architecture direction changes;
- major dependency is introduced;
- data model changes significantly;
- public API changes;
- irreversible or costly technical choice is made.

## 9. Final PR-ready response

Use `pr-writer`.

Always end with:

```md
## Summary

## Files changed

## Tests/checks run

| Command | Status | Notes |
|---|---|---|

## Review notes

## Risks

## Follow-ups

## Suggested commit message
```

Commit message rules:

- human and concise;
- no AI boilerplate;
- no `Co-authored-by` lines unless explicitly requested by the user.
```

---

## 8. Optional helper slash commands

### `.claude/commands/review.md`

```md
# /review — Review current diff

Review the current git diff using reviewer and security-reviewer when needed.

Do not edit files unless the user asks.

Output:

```md
## Review

### Verdict

### Issues

### Risks

### Suggested fixes
```
```

### `.claude/commands/test.md`

```md
# /test — Run relevant checks

Use `.project-context/commands.md` and current changed files to run the narrowest useful checks first.

Report exact commands and statuses.

Do not claim checks passed unless they actually ran.
```

### `.claude/commands/commit-message.md`

```md
# /commit-message — Suggest human commit message

Inspect the current git diff and suggest one concise human commit message.

Rules:

- use conventional style when useful;
- no AI boilerplate;
- no `Co-authored-by` lines;
- do not create a commit.
```

---

## 9. Scripts

### `.claude/scripts/detect_stack.py`

```python
#!/usr/bin/env python3

from pathlib import Path
import json

ROOT = Path.cwd()

SIGNALS = {
    "node": ["package.json"],
    "typescript": ["tsconfig.json"],
    "nextjs": ["next.config.js", "next.config.mjs", "next.config.ts"],
    "vite": ["vite.config.js", "vite.config.ts"],
    "python": ["pyproject.toml", "requirements.txt", "setup.py"],
    "django": ["manage.py"],
    "go": ["go.mod"],
    "rust": ["Cargo.toml"],
    "php": ["composer.json"],
    "docker": ["Dockerfile", "docker-compose.yml", "compose.yml"],
}

def exists_any(names):
    return any((ROOT / name).exists() for name in names)

def main():
    detected = {name: exists_any(files) for name, files in SIGNALS.items()}

    package_managers = []
    for file, name in [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
        ("bun.lockb", "bun"),
        ("uv.lock", "uv"),
        ("poetry.lock", "poetry"),
    ]:
        if (ROOT / file).exists():
            package_managers.append(name)

    print(json.dumps({
        "detected": detected,
        "package_managers": package_managers,
    }, indent=2))

if __name__ == "__main__":
    main()
```

### `.claude/scripts/summarize_tree.py`

```python
#!/usr/bin/env python3

from pathlib import Path

ROOT = Path.cwd()

IGNORE_DIRS = {
    ".git", "node_modules", ".next", "dist", "build", "coverage",
    ".venv", "venv", "__pycache__", ".project-context"
}

def walk(path: Path, prefix="", max_depth=4, depth=0):
    if depth > max_depth:
        return []

    rows = []
    try:
        items = sorted(path.iterdir(), key=lambda p: (p.is_file(), p.name.lower()))
    except PermissionError:
        return rows

    items = [p for p in items if p.name not in IGNORE_DIRS and not p.name.startswith(".DS_Store")]

    for item in items[:80]:
        rel = item.relative_to(ROOT)
        if item.is_dir():
            rows.append(f"{prefix}- `{rel}/`")
            rows.extend(walk(item, prefix + "  ", max_depth, depth + 1))
        else:
            rows.append(f"{prefix}- `{rel}`")

    if len(items) > 80:
        rows.append(f"{prefix}- ... truncated")

    return rows

def main():
    print("# Project Tree Summary\n")
    print("\n".join(walk(ROOT)))

if __name__ == "__main__":
    main()
```

### `.claude/scripts/detect_changed_files.py`

```python
#!/usr/bin/env python3

import subprocess

def run(cmd):
    return subprocess.check_output(cmd, text=True).strip()

def main():
    try:
        print(run(["git", "status", "--short"]))
    except Exception as exc:
        print(f"Could not read git status: {exc}")

if __name__ == "__main__":
    main()
```

### `.claude/scripts/run_checks.py`

```python
#!/usr/bin/env python3

from pathlib import Path
import json
import subprocess
import sys

ROOT = Path.cwd()

def run(cmd):
    print(f"\n$ {' '.join(cmd)}")
    result = subprocess.run(cmd, cwd=ROOT, text=True)
    return result.returncode

def main():
    commands = []

    package_json = ROOT / "package.json"
    if package_json.exists():
        data = json.loads(package_json.read_text())
        scripts = data.get("scripts", {})

        package_manager = "npm"
        if (ROOT / "pnpm-lock.yaml").exists():
            package_manager = "pnpm"
        elif (ROOT / "yarn.lock").exists():
            package_manager = "yarn"
        elif (ROOT / "bun.lockb").exists():
            package_manager = "bun"

        def pm_cmd(script):
            if package_manager == "npm":
                return ["npm", "run", script]
            return [package_manager, script]

        for script in ["lint", "typecheck", "test", "build"]:
            if script in scripts:
                commands.append(pm_cmd(script))

    if (ROOT / "pyproject.toml").exists() or (ROOT / "pytest.ini").exists():
        commands.append(["pytest"])

    if not commands:
        print("No standard checks detected.")
        return 0

    failed = []
    for cmd in commands:
        code = run(cmd)
        if code != 0:
            failed.append(cmd)

    if failed:
        print("\nFailed checks:")
        for cmd in failed:
            print("- " + " ".join(cmd))
        return 1

    print("\nAll detected checks passed.")
    return 0

if __name__ == "__main__":
    sys.exit(main())
```

---

## 10. Optional hooks

Hooks are optional. Use them only for deterministic, safe automation.

Create or update:

```text
.claude/settings.json
```

Example:

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Bash",
        "hooks": [
          {
            "type": "command",
            "command": "python .claude/scripts/guard_bash.py"
          }
        ]
      }
    ],
    "PostToolUse": [
      {
        "matcher": "Edit|MultiEdit|Write",
        "hooks": [
          {
            "type": "command",
            "command": "python .claude/scripts/detect_changed_files.py > .claude/tmp/changed-files.txt || true"
          }
        ]
      }
    ]
  }
}
```

MVP can skip hooks.

Recommended hook policy:

- Use hooks to block clearly dangerous shell commands.
- Use hooks to record changed files.
- Use hooks to run formatter only when safe and project-specific.
- Do not use hooks for complex reasoning.
- Do not hide failing checks.

---

## 11. Skill alternative

For Claude Code, this workflow can also be implemented as skills, but for this project prefer slash commands first.

Reason:

- slash commands are explicit and easy to invoke;
- subagents give cleaner role separation;
- `CLAUDE.md` handles always-on rules;
- hooks handle deterministic automation;
- skills are better when you want reusable packages across many repos.

If later converting to skills:

```text
.claude/skills/start/SKILL.md
.claude/skills/build/SKILL.md
.claude/skills/develop/SKILL.md
```

Use:

```yaml
disable-model-invocation: true
```

for side-effect workflows only if manual invocation works correctly in your Claude Code version.

---

## 12. MVP implementation order

### Stage 1 — Core project setup

Create:

- `CLAUDE.md`
- `.claude/commands/start.md`
- `.claude/commands/build.md`
- `.claude/commands/develop.md`
- `.claude/agents/architect.md`
- `.claude/agents/implementer.md`
- `.claude/agents/test-engineer.md`
- `.claude/agents/reviewer.md`
- `.claude/agents/pr-writer.md`
- `.claude/agents/context-maintainer.md`
- `.gitignore` entries

Success criteria:

- `/start` creates starter context in empty repo.
- `/build` creates/refreshes context in existing repo.
- `/develop` follows analyze -> plan -> develop -> tests -> review.

### Stage 2 — Scripts

Add:

- `detect_stack.py`
- `summarize_tree.py`
- `detect_changed_files.py`
- `run_checks.py`

Success criteria:

- `/build` can use scripts for repo scan.
- `/develop` can use scripts for changed files/checks.

### Stage 3 — Security and review

Add:

- `.claude/agents/security-reviewer.md`
- `.claude/commands/review.md`
- `.claude/commands/test.md`
- `.claude/commands/commit-message.md`

Success criteria:

- security reviewer is used when needed.
- `/review` works independently.
- commit message suggestions are human and clean.

### Stage 4 — Hooks

Add hooks only after the manual workflow is stable.

Success criteria:

- hooks do not surprise the user;
- hooks do not modify unrelated files;
- hooks do not hide failures;
- hooks are easy to disable.

---

## 13. First prompt for Claude Code

Use this in Claude Code after placing this file in the repo:

```text
Read plan_claude_code.md and implement the MVP infrastructure only.

Do not modify product code.

Create:
1. CLAUDE.md
2. .claude/commands/start.md
3. .claude/commands/build.md
4. .claude/commands/develop.md
5. .claude/agents/architect.md
6. .claude/agents/implementer.md
7. .claude/agents/test-engineer.md
8. .claude/agents/reviewer.md
9. .claude/agents/pr-writer.md
10. .claude/agents/context-maintainer.md
11. .claude/scripts/detect_stack.py
12. .claude/scripts/summarize_tree.py
13. .claude/scripts/detect_changed_files.py
14. .claude/scripts/run_checks.py
15. .gitignore entries for .project-context/ and .claude temp/cache/report folders

After implementation:
- inspect the diff;
- verify no product code was changed;
- explain how to use /start, /build, and /develop;
- suggest a human commit message;
- do not make a commit.
```

---

## 14. Usage

### Empty project

```text
/start Хочу сделать SaaS для учета личных финансов с Telegram-ботом и web dashboard
```

Then either scaffold manually or ask:

```text
/develop Create the initial project scaffold based on .project-context/bootstrap-checklist.md
```

Then:

```text
/build
```

Then:

```text
/develop Add user registration with email validation and tests
```

### Existing project

```text
/build
```

Then:

```text
/develop Fix the empty order list crash on the profile page and add a regression test
```

### Review current diff

```text
/review
```

### Suggest clean commit message

```text
/commit-message
```

---

## 15. Important constraints

1. `.project-context/` is local and not committed.
2. `CLAUDE.md`, `.claude/commands`, `.claude/agents`, `.claude/scripts` are committed.
3. `/start` does not pretend code exists.
4. `/build` does not modify product code.
5. `/develop` does not skip analyze/plan/tests/review.
6. Subagents are specialists; the main agent remains responsible.
7. Hooks are optional and should be deterministic.
8. No commits unless explicitly requested.
9. No AI boilerplate in commit messages.
10. Current code is source of truth.
11. Test status must be honest.
12. Large changes should be split.
13. Security-sensitive changes require security review.

---

## 16. Definition of Done

This Claude Code workflow is ready when:

1. `CLAUDE.md` exists and defines always-on rules.
2. `/start` command exists.
3. `/build` command exists.
4. `/develop` command exists.
5. Core subagents exist.
6. `.project-context/` is generated and gitignored.
7. `/start` creates brief, roadmap, backlog, bootstrap checklist, and initial decisions.
8. `/build` creates actual project context from repo code.
9. `/develop` follows analyze -> plan -> develop -> tests -> review.
10. `/develop` produces PR-ready summary.
11. `/develop` suggests a clean human commit message.
12. Tests/checks are reported honestly.
13. No AI commit boilerplate is produced.


---

## Starter kit compatibility addendum

Этот starter kit содержит **оба** варианта для Claude Code:

```text
commands_folder/ -> .claude/commands/
skills_folder/   -> .claude/skills/
```

Почему оба:

- `.claude/commands/` соответствует slash command workflow из этого плана;
- `.claude/skills/` удобно для reusable workflows и совместимости с более новым skill-based подходом;
- содержательно команды и skills должны описывать одни и те же workflow.

Рекомендация: устанавливать оба набора, если версия Claude Code поддерживает оба механизма.

Если нужно выбрать один вариант:

- для явных project-local slash commands — использовать `.claude/commands/`;
- для переносимых reusable workflows — использовать `.claude/skills/`.

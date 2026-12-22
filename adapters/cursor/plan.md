# plan.md — Мультиагентный пайплайн для Cursor: `/build` и `/develop`

> ⚠️ **Каноничный статус кита (читать первым).** Этот план — исторический дизайн-документ.
> Где он расходится с актуальной установкой — приоритет у пунктов ниже:
> - Команды-воркфлоу ставятся как **skills** (`.cursor/skills/`); поведенческие правила — `.cursor/rules/` (`.mdc`).
> - **`/review` разделён** на `/pr-review` (против git diff) и `/review-code` (файл/код локально, без git).
> - **Security review обязателен** при затрагивании auth/secrets/SQL/shell/filesystem/deserialization/crypto/network/user-input/deps (см. `00-global.mdc` → «Mandatory security review»).
> - **Enforcement:** `scripts_folder/secret_scan.py`, `dependency_audit.py`, pre-commit хук (`install_hooks.sh`) и CI (`ci-security.yml`).
> - Источник правды по командам — `readme.md`, `rules_folder/` и `skills_folder/`, не этот файл.

## 0. Цель

Сделать внутри проекта воспроизводимый Cursor-пайплайн, который:

1. По команде `/start <описание проекта>` в пустом или почти пустом репозитории создает нулевой проектный контекст, стартовый план и roadmap.
2. По команде `/build` анализирует папку уже существующего проекта.
3. Собирает «анамнез» проекта: архитектуру, стек, команды, зависимости, правила, риски, тестовую стратегию.
3. Создает локальную память проекта, не попадающую в git.
4. Подключает эту память к дальнейшей работе агента.
6. По команде `/develop <описание изменения>`:
   - уточняет задачу только при критической неоднозначности;
   - планирует изменение;
   - распределяет работу между логическими агентами;
   - вносит изменения;
   - пишет или обновляет тесты;
   - запускает проверки;
   - делает ревью;
   - исправляет найденные проблемы;
   - формирует PR-ready summary.

Важно: «мультиагентность» реализуется не как отдельные процессы с параллельным исполнением, а как оркестратор внутри Cursor Agent, который последовательно вызывает роли: Architect, Implementer, Test Engineer, Reviewer, Docs/PR Writer. При необходимости можно вынести тяжелые шаги в scripts.

---

## 1. Базовая структура файлов

Добавить в репозиторий:

```text
.cursor_workflow/
  rules/
    00-global.mdc
    10-routing.mdc
    20-review.mdc
    30-testing.mdc
    40-pr-ready.mdc

  skills/
    start/
      SKILL.md
      references/
        startup-brief-schema.md
        initial-roadmap-template.md

    build/
      SKILL.md
      scripts/
        scan_project.py
        update_memory.py
        detect_stack.py
        summarize_tree.py
      references/
        memory-schema.md

    develop/
      SKILL.md
      scripts/
        load_memory.py
        detect_changed_files.py
        run_checks.py
        make_pr_summary.py
      references/
        workflow.md
        review-checklist.md

    test/
      SKILL.md

    review/
      SKILL.md

    commit-message/
      SKILL.md

  templates/
    project-memory.md
    develop-report.md
    pr-summary.md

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
  agent-library.md
  agent-routing.md
  changelog.md
  decisions/
    0001-initial-product-direction.md
    0002-initial-technical-direction.md
```

Добавить в `.gitignore`:

```gitignore
# Local AI project context
.project-context/
.cursor_workflow/tmp/
.cursor_workflow/cache/
.cursor_workflow/reports/
```

Решение: `.cursor_workflow/rules` коммитим, потому что это командные правила проекта. `.project-context` не коммитим, потому что это локальная рабочая память агента.

---

## 2. Что должно получиться после `/build`

Команда `/build` должна создать или обновить:

```text
.project-context/
  project-anamnesis.md
  working-context.md
  architecture.md
  commands.md
  dependencies.md
  conventions.md
  test-strategy.md
  known-risks.md
  changelog.md
  decisions/
```

Минимальный смысл файлов:

### `project-anamnesis.md`

Главная карта проекта:

```md
# Project Anamnesis

## Summary
Краткое описание проекта.

## Stack
- Language:
- Framework:
- Runtime:
- Package manager:
- Database:
- Test framework:
- Build tool:
- Linter/formatter:

## Entry points
- App:
- API:
- CLI:
- Workers:
- Cron/background jobs:

## Main directories
- `src/`:
- `app/`:
- `tests/`:
- `docs/`:

## How to run
- Install:
- Dev:
- Build:
- Test:
- Lint:
- Typecheck:

## Architecture notes
Краткое описание архитектуры.

## Important conventions
Кодстайл, naming, структура модулей, работа с ошибками, тестами.

## Known risks
- Непокрытые тестами зоны
- Хрупкие интеграции
- Неочевидные side effects

## Last updated
YYYY-MM-DD
```

### `working-context.md`

Подробный **рабочий контекст** для агента (не дублировать дословно всё из `project-anamnesis.md`, а углубиться):

- актуальные **потоки запросов** (например chat → STM → classifier → intent cache → LTM/MedCard → LLM);
- **модель памяти** и ключи/скоупы (Redis, Postgres, очереди, сессии);
- **конфигурация** (группы env-переменных, неочевидные флаги);
- **краевые случаи** и поведение «из кода» (что выключено, что закомментировано, контринтуитивные env вроде mock);
- **практический гид**: какие файлы трогать первыми при типичных изменениях.

Правила генерации при `/build`:

1. Создавать или **перезаписывать** `.project-context/working-context.md`, синтезируя содержимое из репозитория (исходники, `README`, манифесты, `docs/`, существующие `.cursor_workflow/rules`).
2. Если файл уже есть и в нём есть **ручные дополнения**, по возможности **сохранить** их (отдельная секция «Manual notes» или мерж по разделам); полное безусловное затирание допускать только когда пользователь явно просит «с нуля».
3. Не класть секреты и сырые логи (как и в остальные файлы `.project-context/`).

При желании команда может дополнительно держать коммитимый снимок в `memory/working-context.md` — это отдельное решение репозитория; **пайплайн `/build` обязан как минимум генерировать локальный** `.project-context/working-context.md`.

### `architecture.md`

- слои приложения;
- data flow;
- основные модули;
- границы ответственности;
- внешние интеграции;
- где находятся side effects;
- что нельзя менять без осторожности.

### `commands.md`

Все найденные команды:

```md
# Commands

## Package manager
npm / pnpm / yarn / bun / poetry / pip / uv / cargo / go / etc.

## Install
...

## Development
...

## Build
...

## Test
...

## Lint
...

## Typecheck
...

## Database
...

## Notes
Команды, которые не удалось проверить, и почему.
```

### `dependencies.md`

- главные production dependencies;
- dev dependencies;
- версии рантайма;
- lockfile;
- потенциально устаревшие или конфликтующие пакеты.

### `conventions.md`

- стиль кода;
- структура папок;
- шаблоны компонентов/сервисов;
- naming;
- error handling;
- logging;
- env/config;
- migrations;
- API contracts.

### `test-strategy.md`

- какие тесты есть;
- как запускать;
- какие зоны покрыты;
- какие зоны требуют тестов;
- что считать минимальной проверкой перед PR.

### `known-risks.md`

- файлы с большим количеством ответственности;
- модули без тестов;
- generated files;
- legacy;
- flaky tests;
- места, куда агенту нельзя лезть без явной необходимости.

### `changelog.md`

Лог действий агента:

```md
# AI Workflow Changelog

## YYYY-MM-DD — /build
- Initial project context created.
- Detected stack:
- Detected commands:
- Risks:
```

---

## 3. Cursor Rules

### `.cursor_workflow/rules/00-global.mdc`

```md
---
description: "Global project rules for Cursor Agent"
alwaysApply: true
---

# Global Project Rules

You are working inside this repository as a careful software engineering agent.

Always follow these rules:

1. Read relevant files before editing.
2. Prefer minimal, targeted changes.
3. Do not rewrite unrelated code.
4. Do not modify generated files unless explicitly requested.
5. Preserve public APIs unless the task requires changing them.
6. Before implementing, if `.project-context/project-anamnesis.md` exists, read it for stack, commands, and risks.
7. Read `.project-context/working-context.md` when it exists for architecture flows, memory model, and non-obvious runtime behavior; verify volatile facts against the current code.
8. After meaningful changes, update `.project-context/working-context.md` when behavior, architecture, flows, integrations, or important conventions change. Update `.project-context/changelog.md` when `.project-context/` exists.
9. Use existing project conventions over generic best practices.
10. When unsure, infer from nearby code and tests before asking the user.
11. Never claim tests passed unless you actually ran them or clearly state that they were not run.
12. Do not dump full diffs, secrets, or raw logs into memory files.
```

### `.cursor_workflow/rules/10-routing.mdc`

```md
---
description: "Route work to logical agents depending on task type and file area"
alwaysApply: true
---

# Agent Routing Rules

Use these logical agents when working:

## Architect Agent
Use for:
- architecture changes
- new modules
- cross-cutting changes
- unclear requirements
- changes touching more than 3 files

Responsibilities:
- read memory and relevant source files
- produce implementation plan
- identify risks and affected modules

## Implementer Agent
Use for:
- code changes
- refactors
- bug fixes
- feature implementation

Responsibilities:
- make minimal changes
- follow project conventions
- avoid unrelated edits

## Test Engineer Agent
Use for:
- new behavior
- bug fixes
- refactors with behavior risk
- public API changes

Responsibilities:
- add or update tests
- run the narrowest useful test first
- then run broader checks when possible

## Reviewer Agent
Use after implementation.

Responsibilities:
- review diff
- check correctness, security, maintainability, edge cases
- verify tests/checks
- request fixes before final summary

## PR Writer Agent
Use at the end.

Responsibilities:
- produce concise PR-ready summary
- list tests run
- list risks and follow-ups
```

### `.cursor_workflow/rules/20-review.mdc`

```md
---
description: "Review checklist for code changes"
alwaysApply: false
---

# Review Checklist

Before saying the change is ready:

1. Inspect the full diff.
2. Check that the implementation matches the user request.
3. Check for unrelated changes.
4. Check edge cases and error handling.
5. Check backward compatibility.
6. Check tests were added or explain why not.
7. Check formatting/lint/typecheck status.
8. Check security-sensitive code:
   - auth
   - permissions
   - secrets
   - SQL/query construction
   - shell execution
   - file system access
   - network calls
9. Check that project context/changelog is updated when relevant.
```

### `.cursor_workflow/rules/30-testing.mdc`

```md
---
description: "Testing standards and verification strategy"
alwaysApply: false
---

# Testing Rules

When changing behavior:

1. Prefer existing test framework.
2. Add the smallest test that proves the new behavior.
3. For bug fixes, add a regression test when feasible.
4. Run targeted tests first.
5. Then run broader checks if they are available and reasonably fast.
6. If tests cannot be run, clearly explain why.
7. Never invent successful test results.

Test priority:

1. Unit tests for pure logic.
2. Integration tests for module boundaries.
3. E2E tests only when behavior cannot be verified lower in the pyramid.
```

### `.cursor_workflow/rules/40-pr-ready.mdc`

```md
---
description: "PR readiness definition"
alwaysApply: false
---

# PR Ready Definition

A change is PR-ready only when:

1. The requested change is implemented.
2. The diff is minimal and relevant.
3. Tests were added or updated when needed.
4. Existing checks were run when possible.
5. The final response includes:
   - Summary
   - Files changed
   - Tests/checks run
   - Risks
   - Follow-ups, if any
6. Any skipped validation is explicitly stated.
```

---

## 4. Agent Role Library для Cursor

Помимо базовых `.cursor_workflow/rules`, каждый проект может содержать **свою локальную библиотеку специализированных ролей**:

```text
.cursor_workflow/rules/agents/
  README.md
  analyst.mdc
  backend.mdc
  base_rule_agents.mdc
  deep_projects.mdc
  devops.mdc
  frontend.mdc
  manager.mdc
  memory.mdc
  ml.mdc
  planner.mdc
  tester.mdc
```

Эта папка создается **внутри каждого проекта**:

```text
<project-root>/.cursor_workflow/rules/agents/
```

Туда вручную или через Cursor можно загружать/копировать нужные `.mdc` роли для конкретного проекта.

Не использовать глобальную папку с агентами как источник правды. Глобальную коллекцию можно держать только как личный архив/шаблон, но в работу проекта подтягиваются только файлы, скопированные в:

```text
.cursor_workflow/rules/agents/
```

Эти файлы — **project-local role library**, а не глобальная папка и не always-on контекст.

Главное правило:

```text
Не загружать все роли всегда.
Выбирать только роли, релевантные текущему workflow, задаче, стеку и затронутым файлам.
```

## Зачем нужна библиотека агентов

Библиотека агентов нужна, чтобы `/develop` работал не как один универсальный промпт, а как оркестратор:

```text
manager/planner -> domain agent -> tester -> reviewer -> memory/pr-ready
```

Примеры ролей:

- `manager.mdc` — декомпозиция задачи, порядок работ, контроль scope;
- `planner.mdc` — технический план, архитектура, этапы;
- `backend.mdc` — API, сервисы, БД, auth, бизнес-логика;
- `frontend.mdc` — UI, компоненты, формы, accessibility;
- `tester.mdc` — unit/integration/e2e, regression tests;
- `devops.mdc` — CI/CD, Docker, деплой, env, инфраструктура;
- `ml.mdc` — ML/inference/training/vector search/model logic;
- `analyst.mdc` — данные, метрики, статистика, аналитические пайплайны;
- `memory.mdc` — `.project-context`, changelog, decisions, long-term context;
- `deep_projects.mdc` — большие, рискованные, многоэтапные изменения;
- `base_rule_agents.mdc` — базовые правила для агентов; использовать как источник для `00-global.mdc` или как shared reference, но не дублировать конфликтующие правила.

## Как добавлять агентов в проект

Пользователь может хранить свои 11 ролей где угодно как личную коллекцию, но для конкретного проекта нужно скопировать их в:

```text
.cursor_workflow/rules/agents/
```

Рекомендуемый процесс:

1. Создать папку `.cursor_workflow/rules/agents/` в проекте.
2. Положить туда нужные `.mdc` роли.
3. Запустить `/build`.
4. `/build` прочитает локальные роли и создаст/обновит:
   - `.project-context/agent-library.md`
   - `.project-context/agent-routing.md`
5. После этого `/develop` будет выбирать роли из локального индекса проекта.

Если роль отсутствует в `.cursor_workflow/rules/agents/`, `/develop` не должен притворяться, что она доступна. Он может использовать generic workflow-роли из базовых правил, но не ссылаться на отсутствующий agent file.

---

## Как роли выбираются

Выбор ролей состоит из двух уровней.

### 1. Автоматическое подключение Cursor rules

Для ролей, связанных с файлами, использовать `globs`.

Пример:

```md
---
description: "Backend role: APIs, databases, auth, services, migrations"
globs: "**/backend/**/*, **/server/**/*, **/api/**/*, **/routes/**/*, **/services/**/*, **/repositories/**/*, **/models/**/*"
alwaysApply: false
---
```

```md
---
description: "Frontend role: UI, components, forms, styling, accessibility"
globs: "**/frontend/**/*, **/app/**/*, **/pages/**/*, **/components/**/*, **/*.tsx, **/*.jsx"
alwaysApply: false
---
```

```md
---
description: "Testing role: unit, integration, E2E, regression tests"
globs: "**/tests/**/*, **/*.test.*, **/*.spec.*, **/e2e/**/*"
alwaysApply: false
---
```

Cursor может подтянуть такие правила автоматически, когда открыты или изменяются подходящие файлы.

### 2. Явный выбор оркестратором внутри `/develop`

Для workflow-ролей, которые не привязаны к файлам, выбор делает `/develop`-оркестратор:

```text
manager  -> если задача широкая, неоднозначная или требует декомпозиции
planner  -> если нужен план, архитектура или phased implementation
memory   -> если нужно читать/обновлять .project-context
deep_projects -> если задача large/cross-cutting/risky
```

То есть выбор **полуавтоматический**:

- Cursor может автоматически применить file-based rules через `globs`;
- `/develop` обязан явно выбрать workflow/domain roles на этапе Analyze/Plan;
- если роли конфликтуют, приоритет у `00-global.mdc`, текущего кода и stage gates.

## Agent index при `/build`

Команда `/build` должна анализировать `.cursor_workflow/rules/agents/` и создавать:

```text
.project-context/agent-library.md
.project-context/agent-routing.md
```

### `.project-context/agent-library.md`

Краткий индекс доступных ролей:

```md
# Agent Library

## Available roles

### manager
- Source: `.cursor_workflow/rules/agents/manager.mdc`
- Use for: task decomposition, scope control, workflow orchestration
- Activation: selected by `/develop` orchestrator

### planner
- Source: `.cursor_workflow/rules/agents/planner.mdc`
- Use for: technical plans, architecture, phased implementation
- Activation: selected by `/develop` orchestrator

### backend
- Source: `.cursor_workflow/rules/agents/backend.mdc`
- Use for: APIs, services, databases, auth, migrations
- Activation: globs + `/develop` domain selection

### frontend
- Source: `.cursor_workflow/rules/agents/frontend.mdc`
- Use for: UI, components, forms, styling, accessibility
- Activation: globs + `/develop` domain selection

### tester
- Source: `.cursor_workflow/rules/agents/tester.mdc`
- Use for: tests and verification
- Activation: always considered during Tests stage

### memory
- Source: `.cursor_workflow/rules/agents/memory.mdc`
- Use for: `.project-context` updates and context hygiene
- Activation: `/start`, `/build`, and `/develop` context update stage
```

### `.project-context/agent-routing.md`

Практическая routing table:

```md
# Agent Routing

## /start
Required:
- planner
- manager
- memory

Optional:
- analyst
- backend
- frontend
- devops
- ml

## /build
Required:
- memory
- analyst, if repo has data/analytics surface
- deep_projects, if repo is large or cross-cutting

Optional by detected stack:
- backend
- frontend
- devops
- ml
- tester

## /develop
Always consider:
- manager
- planner
- tester
- memory

Select domain roles by task:
- backend: API, DB, services, auth, business logic
- frontend: UI, components, pages, forms
- devops: CI, Docker, deployment, env
- ml: models, inference, embeddings, vector search
- analyst: metrics, analytics, data processing
- deep_projects: large/cross-cutting/high-risk changes
```

## Обязательная логика выбора ролей в `/develop`

На этапе Analyze `/develop` должен вывести:

```md
## Agent selection

### Selected roles
- manager: why
- planner: why
- backend/frontend/etc: why
- tester: why
- memory: why

### Roles not selected
- devops: not needed because ...
- ml: not needed because ...
```

Это не должно быть длинным. Цель — заставить оркестратор осознанно выбрать нужные правила.

## Правила при конфликте ролей

Если разные роли дают разные рекомендации:

1. `00-global.mdc` имеет высший приоритет.
2. Текущий код — source of truth.
3. Stage gates важнее скорости.
4. Безопасность и корректность важнее минимального diff.
5. Domain role важнее generic role в своей области.
6. Reviewer может заблокировать PR-ready status.
7. Memory role не должна переписывать факты, не подтвержденные кодом.

## Чего не делать

Не делать:

```text
alwaysApply: true для всех .cursor_workflow/rules/agents/*.mdc
```

Не копировать содержимое всех ролей в каждый `/develop`.

Не подтягивать роли из внешней глобальной папки во время выполнения workflow. Если роль нужна проекту, она должна лежать в `.cursor_workflow/rules/agents/` внутри этого проекта.

Не делать agent-library заменой stage gates. Роли помогают выполнять workflow, но не отменяют:

```text
analyze -> plan -> develop -> tests -> review
```

---

## 5. Skill `/start`

Создать файл:

```text
.cursor_workflow/skills/start/SKILL.md
```

Содержимое:

```md
---
name: start
description: "Manual workflow: initialize project context, product brief, technical direction, roadmap, and bootstrap checklist from a new project idea before code exists."
---

# /start — Start New Project Context

Use this skill when the user types:

```text
/start <project description>
```

Goal: initialize a new project from an idea or product description before the repository has meaningful code.

Use the role library as:
- `planner` for initial technical/product plan;
- `manager` for decomposition and scope;
- `memory` for `.project-context` creation;
- optional domain roles only when the project description clearly requires them.

This is the **0th stage** of the pipeline.

Use `/start` when:

- the repository is empty;
- the repository only has a README;
- the user wants to start a new product from an idea;
- the user wants Cursor to create project context before `/build`;
- there is not enough code yet for `/build` to infer architecture.

Do **not** use `/start` for mature existing projects. Use `/build` instead.

## Invocation policy

This is a manual workflow.

Run this workflow only when the user explicitly invokes `/start`.

Do not invoke this workflow automatically based on semantic relevance. If the user describes an idea without `/start`, discuss the idea normally and do not create files unless explicitly asked.

## Required behavior

1. Parse the user's project description.
2. Identify:
   - product goal;
   - target users;
   - core use cases;
   - MVP scope;
   - non-goals;
   - likely stack options;
   - initial risks and unknowns.
3. If the repo is empty or nearly empty, create `.project-context/`.
4. Ensure `.project-context/` is added to `.gitignore`.
5. Create initial project context files:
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
6. Do not invent facts about existing code.
7. Clearly mark assumptions as assumptions.
8. Clearly mark open questions as open questions.
9. Do not create product code unless the user explicitly asks for scaffolding.
10. Do not install dependencies unless the user explicitly asks.
11. Do not make commits.

## Output files

### `.project-context/project-brief.md`

```md
# Project Brief

## Product idea

## Problem

## Target users

## Core use cases

## MVP scope

## Non-goals

## Success criteria

## Constraints

## Open questions

## Assumptions
```

### `.project-context/project-anamnesis.md`

For `/start`, this file is an initial hypothesis, not an inferred codebase map.

```md
# Project Anamnesis

## Status
0th stage / pre-implementation context.

## Summary

## Intended stack
- Language:
- Framework:
- Runtime:
- Package manager:
- Database:
- Test framework:
- Build tool:
- Linter/formatter:

## Planned entry points
- App:
- API:
- CLI:
- Workers:
- Cron/background jobs:

## Planned directories

## How to run
Not available yet. To be filled after scaffolding or `/build`.

## Architecture notes
Initial assumptions only.

## Important conventions
Initial desired conventions.

## Known risks

## Last updated
YYYY-MM-DD
```

### `.project-context/working-context.md`

For `/start`, describe the expected operating model:

```md
# Working Context

## Current status
Pre-code / planning stage.

## Expected user flows

## Expected data flows

## Expected memory/state model

## Expected configuration model

## Expected integrations

## Edge cases to design for

## Practical guide for future changes

## Manual notes
```

### `.project-context/initial-roadmap.md`

```md
# Initial Roadmap

## Phase 0 — Project setup
- Repository structure
- Tooling
- Formatter/linter
- Test framework
- Environment config

## Phase 1 — MVP foundation
- Core data model
- Main UI/API entry points
- Auth, if needed
- Persistence, if needed

## Phase 2 — Core features

## Phase 3 — Hardening
- Tests
- Error handling
- Observability
- Docs
- Security review
```

### `.project-context/backlog.md`

```md
# Backlog

## MVP

## Should-have

## Later

## Technical debt

## Questions
```

### `.project-context/bootstrap-checklist.md`

```md
# Bootstrap Checklist

## Before coding
- [ ] Confirm stack
- [ ] Confirm package manager
- [ ] Confirm app type
- [ ] Confirm persistence needs
- [ ] Confirm deployment target

## Project setup
- [ ] Initialize package/project
- [ ] Add formatter
- [ ] Add linter
- [ ] Add test framework
- [ ] Add basic CI/check commands
- [ ] Add environment example

## After scaffolding
- [ ] Run `/build`
- [ ] Verify `.project-context/commands.md`
- [ ] Verify `.project-context/architecture.md`
- [ ] Start implementation with `/develop`
```

### `.project-context/decisions/0001-initial-product-direction.md`

```md
# 0001 — Initial Product Direction

## Status
Proposed

## Context

## Decision

## Consequences

## Alternatives considered

## Open questions
```

### `.project-context/decisions/0002-initial-technical-direction.md`

```md
# 0002 — Initial Technical Direction

## Status
Proposed

## Context

## Decision

## Consequences

## Alternatives considered

## Open questions
```

## Stage gates

### Gate 0.1 — Idea parsed
Do not create context files until:
- the product idea was summarized;
- target users and MVP were identified;
- assumptions and open questions were separated.

### Gate 0.2 — Context initialized
Do not recommend `/develop` yet unless:
- `.project-context/` exists;
- project brief exists;
- initial roadmap exists;
- bootstrap checklist exists.

### Gate 0.3 — Ready for implementation
Recommend `/build` after scaffolding exists.
Recommend `/develop` only after either:
- the user explicitly wants scaffolding through `/develop`;
- or the project has enough structure for `/build`.

## Final response

End with:

```md
## /start completed

### Project summary
...

### MVP direction
...

### Initial technical direction
...

### Context files created
...

### Open questions
...

### Recommended next step
If no code exists yet: scaffold the project, then run `/build`.
If the user wants Cursor to scaffold it: run `/develop Create the initial project scaffold based on .project-context/bootstrap-checklist.md`.
```
```

---

## 6. Skill `/build`

Создать файл:

```text
.cursor_workflow/skills/build/SKILL.md
```

Содержимое:

```md
---
name: build
description: "Build or refresh local project context by analyzing the repository structure, stack, commands, conventions, tests, risks, and architecture."
---

# /build — Build Project Context

Use this skill when the user types `/build`.

Goal: analyze the current repository and create or refresh `.project-context/`.

## Required behavior

1. Inspect the repository root.
2. Detect stack, package manager, test framework, build commands, lint commands, typecheck commands.
3. Read key files:
   - README
   - package manifest
   - lockfile
   - config files
   - test config
   - framework config
   - source tree
   - existing `.cursor_workflow/rules`
   - project-local `.cursor_workflow/rules/agents`, if present
   - existing `AGENTS.md`, if present
4. Create `.project-context/` if missing.
5. Ensure `.project-context/` is added to `.gitignore`.
6. Generate or update:
   - `.project-context/project-anamnesis.md`
   - `.project-context/working-context.md`
   - `.project-context/architecture.md`
   - `.project-context/commands.md`
   - `.project-context/dependencies.md`
   - `.project-context/conventions.md`
   - `.project-context/test-strategy.md`
   - `.project-context/known-risks.md`
   - `.project-context/agent-library.md`
   - `.project-context/agent-routing.md`
   - `.project-context/changelog.md`
7. Do not commit anything.
8. Do not make product code changes.
9. If the project is large, summarize directories instead of reading every file.

## Suggested scripts

Use these when helpful:

- `scripts/detect_stack.py`
- `scripts/summarize_tree.py`
- `scripts/scan_project.py`
- `scripts/update_memory.py`

## Output

End with:

```md
## /build completed

### Detected stack
...

### Memory files created/updated
...

### Commands detected
...

### Risks / unknowns
...

### Next recommended step
Run `/develop <change request>`.
```
```

---

## 7. Skill `/develop`

Создать файл:

```text
.cursor_workflow/skills/develop/SKILL.md
```

Содержимое:

```md
---
name: develop
description: "Implement a requested change using local project context, logical agents, tests, review, and PR-ready reporting."
---

# /develop — Implement Change PR-Ready

Use this skill when the user types:

```text
/develop <requested change>
```

Goal: implement the requested change in the current repository and make it PR-ready.

## Workflow

### 1. Load context

Read:

- `.project-context/project-anamnesis.md`
- `.project-context/working-context.md`
- `.project-context/architecture.md`
- `.project-context/commands.md`
- `.project-context/conventions.md`
- `.project-context/test-strategy.md`
- `.project-context/known-risks.md`
- `.project-context/agent-library.md`, if it exists
- `.project-context/agent-routing.md`, if it exists
- relevant `.cursor_workflow/rules`
- relevant `.cursor_workflow/rules/agents` selected during Agent selection
- relevant source files
- relevant tests

If `.project-context/` does not exist, run the `/build` workflow first or perform a minimal build-memory pass before editing.

### 2. Clarify only when necessary

Ask a question only if the task cannot be safely implemented without the answer.

Otherwise, state assumptions and continue.

### Agent selection

Before planning implementation, select relevant roles from `.cursor_workflow/rules/agents/`.

Required output:

```md
## Agent selection

### Selected roles
- manager/planner/domain/tester/memory: reason

### Roles not selected
- devops/ml/analyst/etc: reason
```

Rules:

- Do not load all roles by default.
- Select only roles needed for this task.
- Always consider `tester` during Tests stage.
- Always consider `memory` during context update stage.
- Use `deep_projects` for large, cross-cutting, risky, or multi-phase work.

### 3. Plan

Architect Agent produces:

```md
## Implementation Plan
- Goal:
- Files likely affected:
- Risks:
- Test strategy:
- Rollback/compatibility notes:
```

### 4. Implement

Implementer Agent:

- edits only necessary files;
- follows existing conventions;
- keeps changes small;
- avoids unrelated refactors;
- updates docs/config only if necessary.

### 5. Test

Test Engineer Agent:

- finds relevant test commands from `.project-context/commands.md`;
- adds or updates tests;
- runs targeted tests;
- runs broader checks if available:
  - lint
  - typecheck
  - unit tests
  - build

If a command fails, inspect failure and fix if related to the change.

### 6. Review

Reviewer Agent:

- inspect changed files and diff;
- verify requirements;
- check edge cases;
- check security risks;
- check tests;
- request fixes if needed.

If review finds issues, return to implementation and repeat once or until clean.

### 7. Update memory

Use the **memory** role.

**After `/develop` (context update stage):**
- Update `.project-context/changelog.md` with a brief dated entry (2–5 bullets).
- Update `.project-context/working-context.md` only when architecture, flows, integrations, or runtime behavior changed materially.

**After `/pr` (required before closing Pipeline 2):**
- Append one bullet to **Recent Changes** in `.project-context/working-context.md` (date + 1–2 lines on what shipped).
- Add the same entry to `.project-context/changelog.md`.

Example changelog entry:

```md
## YYYY-MM-DD — /develop: <short task name>
- Summary:
- Files changed:
- Tests/checks:
- Risks:
- Follow-ups:
```

If the change reveals new architecture or conventions, update the relevant memory file.

When flows, memory model, integrations, or non-obvious runtime behavior change materially, update **`.project-context/working-context.md`** (and `.project-context/changelog.md`).

### 8. Final PR-ready response

Always end with:

```md
## Summary
...

## Files changed
- ...

## Tests/checks run
- ...

## Review notes
- ...

## Risks
- ...

## Follow-ups
- ...
```

Never claim PR-ready if tests/checks failed or were not run. Say "PR-ready except..." if something remains unresolved.
```

---

## Extra Cursor Skills: `/test`, `/review`, `/commit-message`

Эти skills не заменяют `/develop`, а дополняют его.

Использовать их, когда нужно проверить или подготовить уже существующий diff без новой разработки.

```text
/test              -> прогнать релевантные проверки
/review            -> заревьюить текущий diff
/commit-message    -> предложить человеческое commit message
```

## Skill `/test`

Создать файл:

```text
.cursor_workflow/skills/test/SKILL.md
```

Назначение:

- прочитать `.project-context/commands.md` и `.project-context/test-strategy.md`;
- посмотреть текущий diff;
- выбрать самые узкие полезные проверки;
- запустить targeted tests/checks;
- честно отчитаться: Passed / Failed / Not run / Skipped;
- не делать auto-fix unrelated issues.

Финальный output:

```md
## /test completed

### Scope

### Commands run

| Command | Status | Notes |
|---|---|---|

### Failures

### Skipped / not run

### Recommended next step
```

## Skill `/review`

Создать файл:

```text
.cursor_workflow/skills/review/SKILL.md
```

Назначение:

- прочитать relevant `.project-context`;
- проверить `git status`, `git diff --stat`, `git diff`;
- проверить correctness, scope, edge cases, tests, security, PR readiness;
- не менять код без явной просьбы;
- отделить blocking issues от suggestions.

Финальный output:

```md
## /review completed

### Verdict
Approved / Needs changes / Needs more validation

### Blocking issues

### Suggestions

### Test adequacy

### Security notes

### Scope check

### PR readiness

### Recommended next step
```

## Skill `/commit-message`

Создать файл:

```text
.cursor_workflow/skills/commit-message/SKILL.md
```

Назначение:

- посмотреть текущий diff;
- предложить короткое человеческое commit message;
- если diff содержит несколько разных изменений, предложить split;
- не создавать commit;
- не добавлять AI boilerplate.

Запрещено:

```text
Made with Cursor
Generated with Cursor
Generated by AI
Co-authored-by: Cursor
Co-authored-by: AI
Co-authored-by: Claude
Co-authored-by: ChatGPT
```

Финальный output:

```md
## Suggested commit message

```text
<type>: <short human summary>
```

## Why

## Split suggestion
Only include this section if the diff should be split.
```

---

## 8. Scripts

Скрипты не должны быть сложными. Их задача — дать агенту механический инструмент для анализа, а не заменить мышление.

### `.cursor_workflow/skills/build/scripts/detect_stack.py`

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

### `.cursor_workflow/skills/build/scripts/summarize_tree.py`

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

### `.cursor_workflow/skills/develop/scripts/detect_changed_files.py`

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

### `.cursor_workflow/skills/develop/scripts/run_checks.py`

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

## 9. Шаблоны памяти

### `.cursor_workflow/templates/project-memory.md`

```md
# Project Context

## Summary

## Stack

## Architecture

## Commands

## Conventions

## Testing

## Risks

## Decisions

## Last Updated
```

### `.cursor_workflow/templates/develop-report.md`

```md
# Develop Report

## Request

## Assumptions

## Plan

## Implementation

## Tests

## Review

## Risks

## Follow-ups
```

### `.cursor_workflow/templates/pr-summary.md`

```md
## Summary

## Changes

## Tests

## Risks

## Follow-ups
```

---

## 10. Как `/develop` должен распределять задачи

Внутри одного запуска `/develop` агент должен явно пройти роли:

```md
## Agent Handoff

### Manager / Planner Agent
- Reads `.project-context/agent-routing.md`.
- Selects relevant roles.
- Decomposes the task.
- Defines plan, risks, and scope.

### Implementer Agent
- Makes code changes.

### Test Engineer Agent
- Adds/updates tests.
- Runs checks.

### Reviewer Agent
- Reviews diff and requests fixes.

### PR Writer Agent
- Produces final summary.
```

Это можно хранить в `.cursor_workflow/skills/develop/references/workflow.md`.

---

## 11. Правила автообновления памяти

Память обновляется при `/build` всегда, включая **`.project-context/working-context.md`** (глубокий операционный контекст alongside остальными файлами).

При `/develop` память обновляется только если:

1. добавлена новая команда;
2. изменена архитектура;
3. добавлен новый паттерн;
4. обнаружен новый риск;
5. изменена тестовая стратегия;
6. добавлена важная зависимость;
7. изменена структура проекта.

Обязательное обновление при каждом `/develop`:

```text
.project-context/changelog.md
```

---

## 12. MVP-порядок реализации

### Этап 1 — Минимальный рабочий пайплайн

Сделать:

- `.cursor_workflow/skills/build/SKILL.md`
- `.cursor_workflow/skills/develop/SKILL.md`
- `.cursor_workflow/rules/00-global.mdc`
- `.cursor_workflow/rules/10-routing.mdc`
- `.gitignore` update
- `.project-context/` generation вручную через `/build`

Критерий готовности:

- `/build` создает память.
- `/develop "маленькое изменение"` читает память, меняет код, пишет summary.

### Этап 2 — Скрипты анализа

Добавить:

- `detect_stack.py`
- `summarize_tree.py`
- `detect_changed_files.py`
- `run_checks.py`

Критерий готовности:

- `/build` использует скрипты.
- `/develop` может запускать проверки одной командой.

### Этап 3 — Улучшенный review loop

Добавить:

- `.cursor_workflow/rules/20-review.mdc`
- `.cursor_workflow/rules/30-testing.mdc`
- `.cursor_workflow/rules/40-pr-ready.mdc`
- `review-checklist.md`

Критерий готовности:

- `/develop` после изменений делает саморевью.
- Исправляет найденные проблемы.
- Явно пишет, что проверено.

### Этап 4 — Умная маршрутизация

Добавить rules по областям проекта, например:

```text
.cursor_workflow/rules/frontend.mdc
.cursor_workflow/rules/backend.mdc
.cursor_workflow/rules/database.mdc
.cursor_workflow/rules/tests.mdc
.cursor_workflow/rules/docs.mdc
```

Каждое правило должно иметь `globs`.

Пример:

```md
---
description: "Frontend conventions"
globs: "src/**/*.tsx, app/**/*.tsx, components/**/*.tsx"
alwaysApply: false
---

# Frontend Rules

- Follow existing component patterns.
- Prefer composition.
- Keep components small.
- Add tests for behavior.
```

Критерий готовности:

- Cursor автоматически подцепляет нужные правила при изменении соответствующих файлов.

---

## 13. Definition of Done

Пайплайн считается реализованным, когда:

1. В проекте есть `/start` skill для нулевого этапа.
2. В проекте есть `/build` skill.
3. В проекте есть `/develop` skill.
4. `.project-context/` создается и добавлен в `.gitignore`.
5. `/start` создает стартовый проектный контекст, brief, roadmap, backlog и bootstrap checklist.
6. `/build` создает актуальную карту проекта и **`.project-context/working-context.md`**.
7. `/develop` использует эту карту и рабочий контекст перед изменениями.
8. `/develop` делает изменения минимально.
9. `/develop` добавляет или обновляет тесты.
10. `/develop` запускает доступные проверки.
11. `/develop` делает ревью diff.
12. Финальный ответ всегда содержит:
    - Summary
    - Files changed
    - Tests/checks run
    - Risks
    - Follow-ups

---

## 14. Первый prompt для Cursor

Скорми Cursor этот план и попроси:

```text
Implement this plan in the current repository.

Start with MVP:
1. Create Cursor skills for /start, /build and /develop.
2. Create project rules.
3. Create project-local .cursor_workflow/rules/agents/ as a role library folder.
4. Add .project-context/ to .gitignore.
5. Add minimal scripts for stack detection, tree summary, changed files, and checks.
6. Do not modify product code.
7. After implementation, run a dry review and explain how to use /start, /build and /develop.
```

---

## 15. Как пользоваться после реализации

Если проект пустой или почти пустой, первый запуск:

```text
/start Хочу сделать <описание проекта, продукта, сервиса или приложения>
```

После scaffolding или если проект уже существует:

```text
/build
```

После этого для задачи:

```text
/develop Добавь валидацию email в форме регистрации и покрой тестами
```

Или:

```text
/develop Исправь баг, из-за которого пустой список заказов падает на странице профиля
```

Ожидаемый результат:

- код изменен;
- тесты добавлены/обновлены;
- проверки запущены;
- контекст обновлен;
- финальный ответ похож на PR description.

Дополнительные ручные команды:

```text
/test
/review
/commit-message
```

---

## 17. Важные ограничения

1. Cursor Agent не должен считаться настоящей долговременной памятью. Поэтому память пишется в файлы.
2. `.project-context/` локальная и некоммитимая.
3. `.cursor_workflow/rules/` коммитимая и командная.
4. `/build` не должен менять product code.
5. `/develop` не должен делать широкие рефакторы без необходимости.
6. Любой test/check status должен быть честным.
7. Если проверки не запускались, это должно быть явно указано.
8. Если задача рискованная, агент должен написать риски и follow-ups.


---

## Skill invocation policy для Cursor

В `SKILL.md` для `/start`, `/build`, `/develop` и дополнительных skills **не использовать флаг отключения model invocation**.

Причина:

- в некоторых версиях Cursor этот флаг может мешать ручному вызову skill через `/skill-name`;
- нам важно, чтобы slash-команды были видны и вызывались вручную;
- ручной режим фиксируется явным `Invocation policy` внутри каждого `SKILL.md`.

Правильная политика:

```text
/start, /build, /develop, /test, /review, /commit-message и дополнительные skills — ручные workflow-команды.
Они запускаются только когда пользователь явно пишет slash-команду.
Обычное always-on поведение должно жить в .cursor_workflow/rules.
```


---

## Extra operational skills

В дополнение к базовым `/start`, `/build`, `/develop`, `/test`, `/review`, `/commit-message`, starter kit включает:

```text
/debug
/refactor
/security-review
/docs
/release
/migration
/performance
/dependency-update
/api-contract
/ci-cd
```

Эти skills не заменяют `/develop`, а используются для отдельных режимов поддержки:

- `/debug` — диагностика багов и ошибок;
- `/refactor` — безопасный refactor без изменения поведения;
- `/security-review` — security-focused review;
- `/docs` — документация;
- `/release` — release checklist/changelog/versioning plan;
- `/migration` — DB/API/data migrations;
- `/performance` — performance investigation and optimization;
- `/dependency-update` — безопасное обновление зависимостей;
- `/api-contract` — API schemas/contracts/backward compatibility;
- `/ci-cd` — CI/CD, Docker, deploy pipeline.

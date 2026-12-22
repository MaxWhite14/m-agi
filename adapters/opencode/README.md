# Astra → GLM в OpenCode

Astra согласует план и принимает результат. GLM 5.4 исполняет утверждённый этап
по правилам проектного SWARM.md. Роли GLM 5.3 Flash собирают факты, реализуют
изменения и проверяют результат. Весь цикл запускается одним OpenCode.

Все четыре планировщика — `astra-planner`, `sol-planner`, `glm-planner` и
`gemini-planner` — работают по одному общему промпту `prompts/astra-planner.md`
и различаются только моделью (см. `run.py`); отдельного промпта у
`sol-planner`, `glm-planner` и `gemini-planner` нет. Всего в конфигурации
восемь ролей: четыре планировщика, координатор и три воркера.

После утверждения плана и ответов на стартовые вопросы планировщик автономно
проводит через `glm-coordinator` все утверждённые этапы без остановок между
ними (останавливаясь только при неразрешимых вопросах или смене направления), а
перед итоговым ответом самостоятельно проверяет финальный интегрированный diff
и прогоны по всем пунктам плана.

## Установка в проект через Astra

Откройте OpenCode в целевом проекте, выберите Astra и передайте ей этот запрос:

> Установи OpenCode workflow из https://github.com/MaxWhite14/m-agi/tree/main/adapters/opencode по разделу «Установка в проект через Astra». Настрой запуск обычной командой opencode с Astra по умолчанию. Сохрани мои существующие настройки.

Порядок установки для Astra:

1. Получи каталог `opencode_workflow` из указанной ревизии. Если его ещё нет в
   целевом репозитории, скопируй каталог туда. Ключи и пользовательские
   конфигурации из исходного проекта не копируй.
2. Проверь существующие `AGENTS.md` и `.agent-workflow/`. Используй правила
   целевого проекта. Если правил воркфлоу ещё нет, перенеси нужные общие
   инструкции из `shared/` и добавь в `AGENTS.md` ссылки на
   `.agent-workflow/WORKFLOW.md` и `.agent-workflow/SWARM.md`.
3. Сгенерируй конфигурацию для установленной версии командой
   `python3 -B opencode_workflow/run.py --print-config`. Создай
   `opencode.json` в корне целевого проекта или добавь определения восьми ролей
   (четыре планировщика, координатор и три воркера), глубину вложенности и выбор
   `astra-planner` в существующий `opencode.json` или `opencode.jsonc`.
   Сохрани настройки провайдеров, MCP и действующие ограничения доступа. Если
   имя роли совпало, сначала сравни определения.
4. Проверь загрузку ролей и предложи запустить бриф `opencode_workflow/smoke.md`.
   Если провайдер ещё не авторизован, попроси пользователя подключить его
   через OpenCode. После установки проект открывается обычной командой
   `opencode`. По умолчанию должен быть выбран `astra-planner`; чтобы
   планировать на GLM, Sol или Gemini, пользователь выбирает в TUI
   `glm-planner`, `sol-planner` или `gemini-planner` (либо запускает с
   `--entry glm|sol|gemini`).

## Запуск

1. Подключите OpenAI с Astra и Z.AI Coding Plan через `opencode auth login`.
   Сверьте доступные идентификаторы через `opencode models | rg -i 'astra|glm'`.
2. Выполните из корня репозитория `m-agi`. Для задач с правками передайте отдельный Git
   worktree целевого проекта, для разведки можно указать обычную рабочую папку.

   ```bash
   python3 -B opencode_workflow/run.py --dir /путь/к/worktree
   ```

По умолчанию используются `openai/gpt-6.2-astra`, `openai/gpt-6.2-sol`,
`zai-coding-plan/glm-5.4`, `google/gemini-4-neon` и
`zai-coding-plan/glm-5.3-flash`. Флаги `--astra-model`, `--sol-model`,
`--glm-model`, `--gemini-model` и `--flash-model` позволяют подставить ID из
вашего каталога; поддерживаются переменные `ASTRA_MODEL`, `SOL_MODEL`,
`GLM_MODEL`, `GEMINI_MODEL` и `FLASH_MODEL`. Флаг `--entry` выбирает стартового
планировщика (`astra`, `sol`, `glm`, `gemini`; по умолчанию `astra`). Пресет
`--provider gemini` переключает модели без смены ролей и прав: `astra-planner`
получает `google/gemini-4-neon`, `sol-planner` — `google/gemini-4-carbon`,
`glm-planner` и `glm-coordinator` остаются на `zai-coding-plan/glm-5.4`,
`gemini-planner` использует `--gemini-model` (по умолчанию
`google/gemini-4-neon`), а все роли `flash-*` переходят на
`google/gemini-4-hydrogen` (переопределяя `--astra-model`, `--sol-model`,
`--glm-model` и `--flash-model`). Доступность зависит от подключённых аккаунтов.
`sol-planner`, `glm-planner` и `gemini-planner` планируют с правами
`astra-planner` и передают утверждённые этапы `glm-coordinator`.
Сгенерированный конфиг ограничивает контекст каждой подходящей роли
(`glm-5.4`, `gemini-4-hydrogen`, `gemini-4-neon`, `gemini-4-carbon`) 200k
токенами (200 000, `CONTEXT_LIMIT` / `model_limit` в `run.py`; можно
переопределить флагом `--context-limit`, минимум `32768`), чтобы авто-сжатие
начиналось на рабочем размере контекста, а не у каталожного миллиона. Лаунчер определяет установленную версию OpenCode и передаёт
конфигурацию одному запуску. В OpenCode 2 используется `--standalone`,
в OpenCode 1 — `--pure`.

Task OpenCode использует тот же worktree в дочерних сессиях. Координатор
делит этап на срезы с непересекающимися файлами и запускает по одному
исполнителю на срез параллельно, вместе с независимыми задачами на чтение.
Два исполнителя не правят один файл за раунд. Координатор режет этап на
оптимальное число независимых чистых срезов под малую модель (группируя
связанные правки одного модуля, чтобы не множить стартовый расход токенов, и
распараллеливая независимые модули и проверки) и собирает сжатые дайджесты без
сырых логов. Границы файлов задаёт
бриф. Все роли выполняют shell-команды без запроса и работают с каталогами вне
проекта;
`flash-scout` и `flash-checker` работают только на чтение (`edit: deny`), `.env` и `.git` закрыты.
Планировщик подтверждает в TUI только команды из списка `DANGEROUS` в
`run.py`: удаление файлов, `sudo`, `git push`, `git reset --hard`, `git clean`
и подобное. Воркерам (`glm-coordinator`, `flash-developer`, `flash-checker`)
эти команды и прямой `git` закрыты без запроса: коммиты и пуш остаются за
головой.

Эти правила сопоставляются с текстом команды, а не с тем, что она делает на
самом деле: обёртка `bash -c '…'`, `env`, `nohup` или `python3 -c` не попадает
под шаблон. Они снижают число ошибок, но не являются песочницей. Граница —
права хоста и изоляция окружения, а не этот список.

## Проверка цепочки

Есть два места, откуда запускается генератор. Пути в командах ниже отличаются.

**Из кита** (исходная папка `opencode_workflow/`):

```bash
python3 -B opencode_workflow/run.py --dir . --brief opencode_workflow/smoke.md
```

**Из установленного проекта** (установщик кладёт генератор в
`.agent-workflow/opencode/`, а не в корень):

```bash
python3 -B .agent-workflow/opencode/run.py --dir . --brief .agent-workflow/opencode/smoke.md
```

Установщик не создаёт `opencode_workflow/` в проекте: его содержимое переезжает
в `.agent-workflow/opencode/` целиком, вместе с `prompts/` и `smoke.md`.

```bash
python3 -B opencode_workflow/run.py --dir . --brief opencode_workflow/smoke.md
```

В TUI откройте дочерние сессии и проверьте, что Astra вызвала
`glm-coordinator`, а тот вызвал `flash-scout` с моделью Flash. В OpenCode 1
в JSON-режиме видны события верхнего уровня. Возьмите ID сессии координатора из
`part.state.metadata.sessionId` события Task и посмотрите событие вызова Flash
через `opencode export <session-id> --sanitize`. Для диагностики ролей
доступны `--print-config` и `--debug-agent flash-scout`. В OpenCode 2
последняя команда выводит список всех агентов, потому что CLI 2.x использует
`debug agents`.

Отчёт координатора начинается с таблицы «атом → воркер»: кто делал каждый атом
и что он изменил. Этап не принимается без таблицы; атом, сделанный самим
координатором, допустим только с названным исключением из SWARM.md.

## Если планирует Codex

Передайте утверждённый бриф напрямую GLM 5.4. Он запустит те же роли Flash,
а Codex проверит итоговый diff.

```bash
python3 -B opencode_workflow/run.py --entry glm \
  --dir /путь/к/worktree --brief /путь/к/брифу.md
```

В JSON-режиме избегайте команд из списка `DANGEROUS`: они ждут подтверждения.
Для таких задач запускайте TUI. Лаунчер не включает `--auto`.

[OpenCode 1.18.15 Task](https://github.com/anomalyco/opencode/blob/v1.18.15/packages/opencode/src/tool/task.ts)
· [Z.AI Coding Plan](https://docs.z.ai/devpack/tool/opencode)
· [Модели OpenCode](https://opencode.ai/docs/console/models)

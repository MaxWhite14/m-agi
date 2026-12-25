# m-agi

Комплект инструкций и навыков для кодинг-агентов (Codex, Claude Code, Cursor, ZCode, Antigravity, OpenCode) и нативное терминальное приложение `m-agi` на Rust. В одном окне объединены чат с моделями через подписки, API-ключи и локальные серверы, консенсус 3 моделей MAGI, настройка харнесса и его экспорт в любой проект.

![m-agi](docs/screenshots/01-chat.svg)

## Установка и симлинк

Быстрая автоматическая установка одной командой (macOS и Linux):

```bash
curl -fsSL https://raw.githubusercontent.com/MaxWhite14/m-agi/main/install.sh | bash
```

Скрипт `install.sh` клонирует репозиторий в `~/.m-agi`, за пару секунд скачивает проверенный по SHA-256 готовый бинарник (`macOS Apple Silicon/Intel`, `Linux x86_64`) и создаёт симлинк `~/.local/bin/m-agi`. Если готовый бинарник недоступен для текущего коммита или платформы (либо задан `M_AGI_BUILD_FROM_SOURCE=1`), он автоматически ставит Rust через `rustup` при отсутствии `cargo` и собирает бинарник через `cargo build --release`.

Ручная установка (с `&&`, чтобы оболочка сразу останавливалась при любой ошибке):

```bash
git clone https://github.com/MaxWhite14/m-agi.git ~/.m-agi \
  && cd ~/.m-agi \
  && ./install.sh
```

Если `~/.local/bin` ещё не в `PATH`, добавьте в `~/.zshrc` или `~/.bashrc`:

```bash
export PATH="$HOME/.local/bin:$PATH"
```

Скрипт `bin/m-agi` запускает только скомпилированный нативный Rust-бинарник `target/release/m-agi` (автоматически собирает его при наличии `cargo`, либо завершается с понятной ошибкой).

При каждом интерактивном запуске `m-agi` автоматически проверяет обновления в git и пересобирает бинарник перед стартом (пропускает проверку в офлайне или при наличии локальных правок; отключить — `M_AGI_AUTO_UPDATE=0`). Ручное обновление доступно через `m-agi update` или `/update` из чата:

```bash
m-agi update
# или вручную:
cd ~/.m-agi && git pull && cargo build --release
# или
~/.m-agi/install.sh
```

### Установка в проект без UI

Для быстрой установки без запуска интерфейса используйте `m-agi install` или Python-установщик напрямую. Поддерживаемые адаптеры: `codex`, `claude`, `cursor`, `zcode`, `antigravity`, `opencode`.

```bash
m-agi install antigravity --target /path/to/project
m-agi install claude --pack ml,golang --target /path/to/project
python3 -B kit/install.py --target /path/to/project --adapter codex
```

## Как пользоваться: от чата до экспорта харнесса

### Шаг 1 — Запуск и чат

![Чат в m-agi](docs/screenshots/01-chat.svg)

![Потоковый вывод и субагенты](docs/screenshots/02-chat-streaming.svg)

- Запусти `m-agi` в папке проекта, введи задачу в поле ввода внизу и нажми `Enter`.
- Во время ответа видны индикатор `THINKING`, прогресс шагов плана (`0/N steps`), вызовы инструментов (`READ`, `EDIT`, `EXEC`), запущенные субагенты (`❖ Spawned Agents`) и подсказка внизу.
- Для переноса строки жми `Shift+Enter` (резерв — `Alt+Enter` или `Ctrl+J`), а для перебора отправленных ранее сообщений — `↑` и `↓`.
- В нижней строке `Sessions` сессии переключаются по `Alt+1`..`Alt+9`; `Alt+=` открывает новую сессию, `Alt+-` закрывает текущую.
- Сессии чата автоматически сохраняются в `.project-context/local/m-agi.db` и восстанавливаются через `m-agi --resume` (`-r`) или команду `/resume`.
- Клавиша `Esc` останавливает текущий ответ модели.

### Шаг 2 — Слэш-команды

![Автодополнение слэш-команд](docs/screenshots/03-slash.svg)

- Набери `/` в начале строки, чтобы открыть всплывающий список команд, выбирай строку `↑` / `↓` и подставляй её по `Tab`.
- Основные команды: `/model` (быстрая смена модели или провайдера), `/models` (настройка ролей), `/magi <задача>` (запуск консенсуса), `/evolve` (переход в `5:EVOLVE` или управление поколениями), `/settings` (`F3`), `/map` (карта репозитория и аудит структуры `5:MAP`), `/shortcuts` (запись клавиш), `/themes` (смена темы), `/harness` (`F6`), `/guide` (`F4`), `/compact` (сжатие контекста), `/recall <запрос>` (поиск по SQLite FTS5), `/resume [last|<id>]` (восстановление сохранённой сессии из SQLite), `/update` (проверка обновлений и пересборка `m-agi`), `/new`, `/close`, `/clear`, `/quit`.

### Шаг 3 — Shell-режим

![Локальный shell-режим](docs/screenshots/04-shell.svg)

- Начни сообщение с `!` (например, `!git status` или `!pytest -q`) и нажми `Enter` — экран перейдёт в зелёный режим `$ SHELL MODE`, а вывод команды пойдёт в реальном времени.
- Для многострочного скрипта используй `Shift+Enter`, по `Tab` подставляется история прошлых `!`-команд, а результат попадает в контекст диалога.
- `Esc` прерывает выполняющуюся команду.

### Шаг 4 — Модели и роли

![Список ролей в 4:MODELS](docs/screenshots/06-settings-models-roles.svg)

![Дерево выбора модели](docs/screenshots/07-settings-models-picker.svg)

- Нажми `F3` и открой вкладку `4:MODELS` (или введи `/models`): здесь задаются модели для `HEAD`, воркеров (`ORCHESTRATOR`, `SCOUT`, `DEVELOPER`, `CHECKER`, `REVIEWER`) и узлов `MAGI` (`MELCHIOR-1`, `BALTHASAR-2`, `CASPER-3`).
- Нажми `Enter` на роли, чтобы пройти дерево выбора: папка (`SUBSCRIPTIONS` / `API` / `OFFLINE`) → провайдер → модель.
- В выборе модели работают поиск `/` (с автодополнением по `Tab`), ручной ввод ID по `i` и обновление каталога моделей по `r`; клавиша `Backspace` на роли воркера возвращает наследование от `HEAD`.
- Настройки провайдеров и ролей сохраняются в `~/.config/m-agi/providers.toml` (путь можно переопределить через переменную `M_AGI_CONFIG`).
- Выбранные модели для `HEAD`, воркеров (`orchestrator`, `scout`, `developer`, `checker`, `reviewer`) и узлов `MAGI` при `APPLY` / `m-agi install` экспортируются в `.agent-workflow/routing.json` и отражаются в секции `## Model & Role Routing` файла `.agent-workflow/LOADOUT.md`.
- Роли, назначенные в `4:MODELS` (`ORCHESTRATOR`, `SCOUT`, `DEVELOPER`, `CHECKER`, `REVIEWER`), напрямую используются встроенной командой `/swarm <задача>` (и `m-agi swarm "<task>"`), которая показывает план с `ИСПОЛНИТЕЛЬ: [РОЛЬ]`, после подтверждения запускает воркеров параллельными волнами до сборки `HEAD`, а также доступна API/локальным моделям через инструмент `spawn_worker`.

### Шаг 5 — Скиллы и правила проекта

![Настройка ядра скиллов и паков](docs/screenshots/05-settings-core.svg)

- Нажми `F3` и открой `1:CORE` для настройки текущего проекта: слева расположены 7 базовых групп скиллов (`CODE`, `PLAN`, `QUALITY`, `DATA`, `ROLES`, `TEXT`, `GIT`), доменные паки (`PACK: GO★`, `PACK: ML★`, `PACK: OFFICE★`), `RULES` и `BUILDS`.
- `Enter` или `→` открывает содержимое папки, `Space` включает или выключает группу, пак или отдельный навык, `←` или `Esc` возвращает на уровень вверх.
- Клавиша `a` применяет выбранный набор к текущему проекту.

### Шаг 6 — Контекст и горячие клавиши

![Настройка горячих клавиш](docs/screenshots/08-settings-shortcuts.svg)

- Во вкладке `F3` → `2:CTX` настраиваются цветовая тема, лимит контекста, порог риска MAGI в `%`, порог автосжатия в `%` и таймаут простоя в `sec`.
- Во вкладке `F3` → `3:SHORTCUTS` вынесены 26 действий чата: нажми `Enter` на строке, чтобы записать комбинацию до 3 кнопок (`r` сбрасывает выбранное действие, `R` — все настройки клавиш).
- Во вкладке `F3` → `5:MAP` (или `/map`) работает инкрементальный Merkle-индекс файлов и символов в стиле Cursor (SQLite FTS5) с аудитом структуры проекта (скилл `project-structure` + правило `Project Structure Guard`): `r` переиндексирует проект, `g` обновляет `.project-context/code-map.md`, а `Enter` отправляет выбранное предложение по реструктуризации в чат.

### Шаг 7 — Консенсус MAGI

![Трёхколонный консенсус MAGI](docs/screenshots/09-magi.svg)

- Перейди на `F2` (`2:MAGI`) или запусти `/magi <задача>` из чата, чтобы три узла (`MELCHIOR-1`, `BALTHASAR-2`, `CASPER-3`) оценили задачу параллельно.
- Каждый узел выносит `ACCEPT`, `CONDITIONAL` или `REJECT`, а внизу формируется общий вердикт.
- Когда оценённый риск задачи в `%` достигает порога из `2:CTX`, в чате срабатывает авто-триггер с рекомендацией консенсуса.

### Шаг 8 — EVOLVE

![Папки EVOLVE](docs/screenshots/10-evolve.svg)

![Подтверждение применения фикса в EVOLVE](docs/screenshots/11-evolve-confirm.svg)

- Нажми `F5` (`5:EVOLVE`), чтобы открыть 3 папки предложений: `Accepted`, `Reversed` и `Awaiting`.
- `Space` переключает тумблер `EVOLUTION: ON / OFF`, `n` запускает 1 цикл синтеза нового фикса, `g` открывает ввод своей цели.
- Внутри папки выбери фикс и нажми `Enter` для применения (`YES` / `NO` → `DONE`) или `R` для отката (`Reverse evolved fix?`).

### Шаг 9 — Экспорт харнесса в проект

![Выбор пути и целевого CLI](docs/screenshots/12-exp-target.svg)

![Итоговая сводка перед экспортом](docs/screenshots/13-exp-show.svg)

![Подтверждение MAGI 3/3 ACCEPTED](docs/screenshots/14-apply.svg)

- Нажми `F6` (`6:EXP.HARNESS`): в `1:CORE` отметь скиллы и паки, затем перейди во вкладку `2:TARGET`.
- В `2:TARGET` задай целевую папку `PATH` через окно выбора каталога (`Enter` / `Space`) и выбери `TARGET CLI` (`←` / `→` / `Space` / `Enter`).
- Перейди в `3:SHOW`, проверь итоговую сводку (`PATH`, `TARGET CLI`, бюджет в `tok`, dry-run превью) и нажми `a` (или `Enter` на `APPLY TO PROJECT`) — появится окно `MAGI // 3/3 ACCEPTED`.

В целевом проекте появятся файлы под выбранный адаптер (общие правила во всех случаях кладутся в `.agent-workflow/`):

| Адаптер | Что ставится в проект |
|---|---|
| `codex` | `AGENTS.md`, навыки в `.agents/skills/`, скрипты в `.codex/scripts/` |
| `claude` | `CLAUDE.md`, навыки в `.claude/skills/`, скрипты в `.claude/scripts/` |
| `cursor` | `.cursor/rules/00-global.mdc`, навыки в `.cursor/skills/`, скрипты в `.cursor/scripts/` |
| `zcode` | `AGENTS.md`, роли в `.zcode/agents/`, навыки в `.zcode/skills/`, скрипты в `.zcode/scripts/` |
| `antigravity` | `AGENTS.md`, роли в `.agents/agents/<name>/agent.md`, навыки в `.agents/skills/`, скрипты в `.agents/scripts/` |
| `opencode` | генератор конфига в `.agent-workflow/opencode/` и общие правила в `.agent-workflow/` |

Дальше работай в своём CLI внутри целевого проекта, например: `cd /path/to/project && claude` (или `codex`, `cursor`, `zcode`, `opencode`, `agy`).

### Шаг 10 — Встроенная справка

![Встроенное руководство по главам](docs/screenshots/15-guide.svg)

- Нажми `F4` (`4:GUIDE`) или выполни `/guide` — откроется встроенное руководство на русском языке; `↑` / `↓` выбирают главу, `PgUp` / `PgDn` прокручивают текст.

## Дополнительно

**Доменные пакеты.** По умолчанию ставится только универсальное ядро; профильные пакеты подключаются через `--pack ml`, `--pack golang`, `--pack office` или `--pack all` (сброс к ядру — `--clear-packs`).

**Как проходит задача с китом.**
- Агент формирует краткий план (текст этапа → `---` → целевые `file:line`) и задаёт все открытые вопросы до начала правок.
- После одобрения плана проходит все этапы автономно без промежуточных пауз.
- После двух неудачных попыток по одной гипотезе откатывает пробу и меняет подход.
- Перед финальным ответом сверяет `git diff` с планом и запускает обязательные проверки с `verify_diff.py`.
- Останавливает правки сразу после зелёных проверок и выдаёт сводку по темам в том же разделённом формате.

**Проверки и разработка.**

```bash
python3 -B .agent-workflow/scripts/run_checks.py  # обязательный набор проверок проекта
python3 -B scripts/validate_kit.py                # проверка консистентности кита
cargo test --manifest-path Cargo.toml             # тесты нативного рантайма m-agi
cargo run --example readme_shots                  # перегенерация SVG-скриншотов
python3 -B scripts/sync_kit.py --write            # пересборка адаптеров и копий кита
```

**Документация:** [Как устроен кит](docs/HOW_IT_WORKS.md) · [Сценарии](docs/SCENARIOS.md) · [Пример запуска](docs/EXAMPLE_RUN.md) · [Установка для агента](docs/INSTALL.md) · [История изменений](CHANGELOG.md).

**Лицензия:** MIT — см. [LICENSE](LICENSE).

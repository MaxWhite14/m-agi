# Установка для агента

Запрос «установи инструкции из этой папки» означает: покажи краткий план установки
(что и куда копируется, что объединяется, что сохраняется) и после согласования
выполни шаги ниже, а не пересказывай их. Пути вычисляй по расположению переданного
комплекта и целевого проекта; постоянная папка на компьютере, сеть и глобальная
установка не нужны.

Для установки без открытия UI доступны команды через `m-agi install` (адаптеры
`antigravity`, `claude`, `codex`, `cursor`, `zcode`, `opencode`, с необязательным
`--pack`) или чистый Python-установщик `kit/install.py` (работает без сборки Rust):

```sh
m-agi install antigravity
m-agi install claude --pack ml,golang,office --target <project>
python3 -B kit/install.py --target <project> --adapter <codex|claude|cursor|zcode|antigravity|opencode> --pack ml
./bin/m-agi --target <project>
```

Для установки и сборки нативного бинарника `target/release/m-agi` (60 FPS `ratatui` TUI,
консенсус `MELCHIOR-1 / BALTHASAR-2 / CASPER-3`, 3-уровневое сжатие контекста
и SQLite FTS5 память) используйте `./install.sh` (или одну команду
`curl -fsSL https://raw.githubusercontent.com/MaxWhite14/m-agi/main/install.sh | bash`),
либо ручную сборку и глобальный симлинк:

```sh
./install.sh
# или вручную:
cargo build --release --manifest-path Cargo.toml && mkdir -p ~/.local/bin && ln -sf "$PWD/bin/m-agi" ~/.local/bin/m-agi
```

Провайдеры моделей для `m-agi` настраиваются в `~/.config/m-agi/providers.toml`
(или через `M_AGI_CONFIG`):
- **Подписки (CLI):** авто-подхват локальных `claude`, `codex`, `gemini`,
  `opencode`, `hermes`, `zcode` по `stdio` (`stream-json` / `ACP` JSON-RPC) без API-ключей.
- **API-токены:** профили для `OPENROUTER_API_KEY`, `OPENAI_API_KEY`,
  `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `DEEPSEEK_API_KEY`, `GLM_API_KEY` (или `ZHIPU_API_KEY`).
- **Локальные серверы:** OpenAI-совместимые endpoint-ы `Ollama`, `vLLM`,
  `NVIDIA Triton`, `llama.cpp` (`base_url` в `providers.toml`).

Интерактивный терминал `m-agi` (или `./bin/m-agi`)
содержит 6 вкладок (`F1..F6`):
- `1:CHAT` — чат с живой анимацией `THINKING [сек]`, деревом активированных
  скиллов (`◈ SKILL`) и инструментов (`▸ READ / EDIT / EXEC / AGENT`), а также
  всплывающим автокомплитом слэш-команд при вводе `/` (`Tab` — автозаполнение,
  `/model`, `/magi`, `/settings`, `/harness`, `/guide`, `/compact`, `/recall`, `/clear`, `/quit`).
- `2:MAGI` — 3-колоночный кросс-модельный консенсус `MELCHIOR-1 · BALTHASAR-2 · CASPER-3`
  с живыми индикаторами `THINKING` и шагов в каждой колонке и авто-триггером по `% риска`.
- `3:SETTINGS` — настройки текущего проекта: `1:CORE` (7 групп скиллов, доменные паки
  `GO★`, `ML★`, `OFFICE★`, правила), `2:CTX` (тема, бюджет контекста, порог `% риска`),
  `3:SHORTCUTS` (горячие клавиши) и `4:MODELS` (назначение моделей ролям `HEAD`,
  воркерам и узлам `MAGI` через 3-уровневое дерево `SUBSCRIPTIONS / API / OFFLINE -> Провайдеры -> Модели`
  и ручной ввод `[i]`, а также просмотр памяти FTS5).
- `4:GUIDE` — встроенная русская инструкция по главам прямо внутри терминала.
- `5:EVOLVE` — рекурсивное самосовершенствование, диффы и откат.
- `6:EXP.HARNESS` — экспорт харнесса во внешний проект (`PATH`, `TARGET CLI`) и
  голосование `3/3 ACCEPTED` перед применением.

Параметры билда сохраняются в `.agent-workflow/loadout.json` (можно также
передать в `kit/install.py --loadout <path>`) и сводку `.agent-workflow/LOADOUT.md`.

По умолчанию (без флага `--pack`) ставится только универсальное ядро кита;
доменные пакеты никогда не устанавливаются автоматически. Дополнительные
пакеты (`packs/ml`, `packs/golang`, `packs/office`) подключаются явно: `--pack ml`,
`--pack golang`, `--pack office`, `--pack ml,golang,office` или `--pack all`. Выбранные пакеты
сохраняются в `.agent-workflow/kit.json` и подхватываются при последующих
обновлениях; `--clear-packs` возвращает проект к базовому ядру и удаляет
неизменённые файлы пакетов.

Он записывает хеш-манифест в `.agent-workflow/kit.json`, создаёт начальный
`.agent-workflow/checks.json`, при обновлении удаляет устаревшие файлы кита
(orphan cleanup) и сохраняет пользовательские правки, сообщая о конфликтах.
Для предварительной проверки без записи добавь `--dry-run`. Ниже описан также
ручной порядок для отдельного комплекта или ручного слияния.

## 1. Найди источник и проект

- Источник — переданная пользователем папка: весь kit либо один из шести
  адаптеров: `adapters/codex`, `adapters/claude_code`, `adapters/cursor`,
  `adapters/glm`, `adapters/antigravity`, `adapters/opencode`. Найди
  соответствующий `readme.md` (у OpenCode — `adapters/opencode/README.md`). В
  полном kit источник общих файлов — `shared/`, копии создаёт `scripts/sync_kit.py`.
- Цель — проект пользователя, обычно корень текущего репозитория. Если комплект
  лежит внутри проекта, не принимай его вложенную папку за цель. При установке
  кита в самого себя цель и корень полного kit совпадают.
- По умолчанию установи адаптер текущего агента. Если пользователь просит все
  шесть, установи шесть адаптеров, а общие файлы — один раз. Не устанавливай
  остальные инструменты и не меняй домашние конфиги без соответствующего запроса.
- Прочитай действующие инструкции цели, git status, существующие инструкции,
  навыки, память, manifests и CI. Не выводи содержимое секретов или личных настроек.

## 2. Проверь комплект и примени отображение путей

В полном kit запусти `python3 -B scripts/validate_kit.py` из его корня. Если обнаружен
дрейф копий, сравни их с источниками: сохраняй ручные правки перед генерацией.
В отдельном комплекте проверь наличие файлов по `readme.md` (или
`adapters/opencode/README.md` для OpenCode); полный kit не нужен.

| Источник в комплекте | Цель в проекте |
| --- | --- |
| common/ | .agent-workflow/ |
| DEFINITION_OF_DONE.md | DEFINITION_OF_DONE.md |
| Codex: AGENTS.md | AGENTS.md |
| Codex: skills_folder/ | .agents/skills/ |
| Codex: scripts_folder/ | .codex/scripts/ |
| Claude: CLAUDE.md | CLAUDE.md |
| Claude: skills_folder/, scripts_folder/ | .claude/skills/, .claude/scripts/ |
| Claude: agents_folder/swarm-*.md | .claude/agents/ |
| Cursor: rules_folder/00-global.mdc | .cursor/rules/00-global.mdc |
| Cursor: skills_folder/, scripts_folder/ | .cursor/skills/, .cursor/scripts/ |
| ZCode: AGENTS.md | AGENTS.md |
| ZCode: skills_folder/, scripts_folder/ | .zcode/skills/, .zcode/scripts/ |
| ZCode: agents_folder/*.md, кроме README.md | .zcode/agents/ |
| Antigravity: AGENTS.md | AGENTS.md |
| Antigravity: skills_folder/, scripts_folder/ | .agents/skills/, .agents/scripts/ |
| Antigravity: agents_folder/*.md, кроме README.md | `.agents/agents/<name>/agent.md` |
| OpenCode: shared/ (common/) | .agent-workflow/ |
| OpenCode: adapters/opencode/ | .agent-workflow/opencode/ |

Копируй только перечисленное, включая вложенные agents/openai.yaml у Codex.
Остальные файлы agents_folder/ у Claude — необязательная библиотека ролей;
копируй их по запросу. У ZCode и Antigravity копируются все роли (в Antigravity
каждый `agents_folder/<name>.md` ложится в `.agents/agents/<name>/agent.md`). У
OpenCode роли и конфигурация генерируются скриптом `run.py` из каталога
`.agent-workflow/opencode/` (см. `adapters/opencode/README.md`). У Cursor
отображения для агентов нет.
Не копируй весь kit поверх проекта, .git, кеши, исторические plan.md или чужую память.
Не создавай ссылки на исходную папку: установленный workflow должен работать
после её переноса или удаления. Версию бери из VERSION полного kit, если доступна.

Новые файлы создавай, идентичные пропускай. Существующие инструкции и навыки с
совпавшими именами сравни и объедини с сохранением проектных требований. Не
перезаписывай чужой навык по одному совпадению имени. При несовместимости сохрани
оба под различимыми именами с корректным frontmatter или обозначь точный конфликт.
При обновлении убери только подтверждённо устаревшие правила этого кита; не оставляй
дублирующиеся обязательные этапы v1. Сохрани checks.json и проектную настройку CI.
Повторная установка той же версии без новых настроек не должна менять файлы.

## 3. Настрой проверки и память

- Прочитай установленный WORKFLOW.md, SWARM.md, SKILL_ROUTING.md и QUALITY.md. Заполни
  .agent-workflow/checks.json реальными командами проекта из manifests/CI.
  Команды — массивы аргументов, cwd относительно цели. Не подставляй тесты кита
  вместо тестов приложения. Не включай runner в собственный список проверок.
- Сохрани существующий CI. Если обязательных проверок нет, подготовь подходящую
  конфигурацию с runtime, зависимостями и сервисами. Не объявляй branch protection
  включённым по наличию YAML. Не устанавливай зависимости и не запускай платные
  model evals/обучение только ради установки инструкций; отметь недостающую настройку.
- Создай краткий .project-context/working-context.md с назначением проекта,
  командами и важными ограничениями, если его нет. Факты проверь по файлам проекта.
  Локальную запись установки и результаты сохрани в .project-context/local/tasks/.
- Игнорируй local/, сохраняя возможность версионировать безопасные общие факты.
  Если вся память уже игнорируется, не открывай её целиком: добавь исключения
  только для новых проверенных файлов. Не переноси приватную память из источника.
- Модели воркеров (делегирование) закреплены в комплекте: роли ZCode идут с
  `model: account:zai-individual-coding-plan/GLM-5.3-Flash` и `thoughtLevel: high`.
  Если аккаунт пользователя другой, замени `model:` во всех установленных ролях на
  значение из пикера моделей ZCode, с `thoughtLevel:`, который пикер предлагает для
  этой модели; модель без thought level не запускается. Для Codex и Claude Code
  модель воркеров задаётся по readme комплекта. В Antigravity `coordinator`
  использует `model: inherit` (наследует модель сессии), а `scout`, `developer`
  и `checker` — `flash` в `.agents/agents/<name>/agent.md`. В OpenCode модели планировщиков
  (`astra-planner`, `sol-planner`, `glm-planner`, `gemini-planner`), координатора
  (`glm-coordinator` на `glm-5.4`) и воркеров (`flash-scout`, `flash-developer`,
  `flash-checker` на `glm-5.3-flash`, либо пресет `--provider gemini`) задаются в
  `run.py` и описаны в `adapters/opencode/README.md`.
  Не меняй модель без ответа пользователя.
- Hooks, permissions, внешние аудиторы и security CI — отдельные опции из readme.
  Копирование скрипта не означает его включение. Не делай commit/push автоматически.
- Сторонние навыки (skills.sh, GitHub) в комплект не входят. Ставь их только по
  запросу, после `vet_skill.py` и с закреплённой версией — см. раздел «Third-party
  skills» в SKILL_ROUTING.md.

## 4. Поставь оба CI-шаблона

В проекте нужны **два** workflow, а не один. Они проверяют разное, и один без другого не закрывает контур:

| Шаблон | Куда | Что делает |
|---|---|---|
| `shared/quality.yml` | `.github/workflows/quality.yml` | запускает `run_checks.py` — обязательный набор проекта |
| `ci-security.yml` (в `scripts_folder/` комплекта) | `.github/workflows/security.yml` | gitleaks, аудит зависимостей, semgrep |

Поставишь только `quality.yml` — проект получит проверки без скана секретов. Только
`security.yml` — сканы без прогонки тестов. Оба нужны как required checks в branch
protection; включается это отдельно и с нужными полномочиями, наличие YAML ничего не
обеспечивает.

Перед включением адаптируй setup/зависимости/сервисы под реальный стек. Существующий CI
не перезаписывай: если он уже даёт эквивалентные обязательные проверки — сохрани его.

Локальный `run_checks.py` не заменяет CI: локальный успех не доказывает, что required
checks пройдут на candidate revision.

## 5. Проверь установленное

Из корня **целевого проекта**:

```sh
python3 -B .agent-workflow/scripts/run_checks.py
python3 -B .agent-workflow/scripts/skill_catalog.py --project-root .
```

Перед первым запуском оцени стоимость команд. Для установки документации достаточно
релевантных проверок; если полный набор дорогой, выполни нужные через --check и
перечисли не запущенное. Не повторяй уже успешную проверку с неизменными входами.
Отсутствующие зависимости, ошибки, skips и ненастроенный runner не считаются успехом.

Проверь, что адаптер ссылается на существующие локальные файлы, все навыки комплекта
скопированы с метаданными, а память читается после повторного открытия. Каталог
показывает файлы-кандидаты, а не доказывает регистрацию навыков приложением.

Загрузи установленные инструкции в текущей сессии. Для проверки автоматического
подключения нужен новый сеанс агента из цели: проверь его каталог навыков и попроси
«Проверь настройку workflow, назови команду проверок и путь памяти; файлы не меняй».
Не запускай вложенного агента, если это запрещено активными инструкциями.
Если новый сеанс недоступен, явно отдели успешную проверку файлов/скриптов от
непроверенной нативной автозагрузки. Не обещай гарантированное поведение моделей.

Итог — кратко: куда и для кого установлено, какие проверки прошли, что ещё
не проверено. Пользователь не должен вручную выбирать навыки для обычных задач.

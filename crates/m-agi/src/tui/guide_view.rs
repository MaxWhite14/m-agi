//! Screen 4: Built-in M-AGI manual and quick-reference guide (`4:GUIDE`).

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use super::theme::{self, ThemePalette};

const CHAPTERS_EN: &[(&str, &[&str])] = &[
    (
        "1. Screens & Navigation",
        &[
            "## M-AGI Terminal Screens",
            "- F1  1:CHAT        — chat, multi-line input (Shift+Enter), shortcuts, [IMAGE_N]/[PASTE_N] chips, 0/N steps progress, and ❖ agents",
            "- Ctrl+O in 1:CHAT  — show/hide model reasoning (thinking) live and in chat history",
            "- /model in 1:CHAT  — switch model for the current session only: typing `/model ` lists providers tagged [SUB] / [API] / [LOCAL] (subscriptions first; `/model reset` restores default), while F3 -> 4:MODELS (HEAD) sets the default model for all new sessions",
            "- /auth in 1:CHAT   — enter/paste an API key into protected ~/.config/m-agi/secrets.toml (0600 permissions, supports ZHIPU_API_KEY / ZAI_API_KEY / GLM_API_KEY, MOONSHOT_API_KEY / KIMI_API_KEY, DASHSCOPE_API_KEY / QWEN_API_KEY) or run interactive subscription CLI login directly inside m-agi",
            "- !<cmd> in 1:CHAT  — local $ SHELL MODE: enter !<command or script> (Shift+Enter for multi-line, Tab history, Esc stop; output is added to context)",
            "- Session bar at the very bottom below INPUT (#1: title, #2: title, [Alt +] / [Alt -]): switch/create via Alt+1..Alt+9, new session Alt+= (/new [name]), close active Alt+- (/close), adjacent Alt+[ / Alt+], or click #N; run up to 9 parallel chats/scripts and track status by tab color (amber — active, cyan — streaming, green — shell/ready, yellow — needs your reply, red — error, gray — idle).",
            "- Cross-session messaging in 1:CHAT: `/ask #N <query>` (alias `/send #N <msg>`) asks the model in session `#N` and returns its reply here, `/share #N [note]` copies the last reply into `#N` context, `/relay #N [rounds] <topic>` runs a 1..4 round dialogue between current session and `#N`; models can also call built-in `list_sessions` and `ask_session` tools.",
            "- Telemetry bar at top of 1:CHAT (`Masked: N · Cache: X tok · Compact: M | Tokens: ... | Auto-compact: ...`): `Masked` — hidden stale tool outputs, `Cache` — pinned/cached context tokens, `Compact` — compacted history blocks.",
            "- Full text cursor │ in INPUT (solid while typing, blinking when idle): ←/→ by character, Alt+←/→ and Ctrl+←/→ by word, ↑/↓ across lines, Home/End, Backspace and Delete at cursor.",
            "- F2  2:MAGI        — 3-node consensus MELCHIOR-1 / BALTHASAR-2 / CASPER-3 and final verdict",
            "- F3  3:SETTINGS    — settings for CURRENT project: 1:CORE (skills/packs/rules), 2:CTX (theme, limits, timeout), 3:SHORTCUTS, 4:MODELS (role models), 5:MAP (code index)",
            "- F4  4:GUIDE       — this built-in reference manual (EN / RU via /lang)",
            "- F5  5:EVOLVE      — recursive self-improvement: ON/OFF toggle, GEN tree, diffs, and rollback",
            "- F6  6:EXP.HARNESS — export and install harness into any external folder (PATH) for the chosen TARGET CLI (3:SHOW -> APPLY)",
            "",
            "## Hotkeys",
            "- Shift+Tab     — cycle screens (F1..F6)",
            "- Up / Down     — select chapter on the left (or slash-command suggestions in chat)",
            "- PgUp / PgDn   — scroll manual text",
            "- Ctrl+C — quit with EXIT ? (y/n) confirmation; Ctrl+Q or /quit — quit immediately",
        ],
    ),
    (
        "2. Subscriptions, API & Offline",
        &[
            "## F3 3:SETTINGS -> 4:MODELS Hierarchy: Roles -> Folders -> Providers -> Models",
            "- In 4:MODELS, first pick a role (HEAD, workers, or MAGI nodes), then navigate the 3-level tree:",
            "- SUBSCRIPTIONS: agy (Antigravity Neon / Carbon / Hydrogen / Orchestrator / flash),",
            "  codex, zcode, claude, opencode, kimi (Kimi Code CLI), qwen (Qwen Code CLI) — run on your existing CLI logins with zero API cost.",
            "- API: environment keys OPENROUTER_API_KEY, OPENAI_API_KEY, ANTHROPIC_API_KEY,",
            "  GEMINI_API_KEY, DEEPSEEK_API_KEY, ZHIPU_API_KEY (also ZAI_API_KEY / GLM_API_KEY),",
            "  MOONSHOT_API_KEY (also KIMI_API_KEY), DASHSCOPE_API_KEY (also QWEN_API_KEY),",
            "  protected ~/.config/m-agi/secrets.toml (0600) and ~/.config/m-agi/providers.toml.",
            "- In 4:MODELS, pressing [a] (or `/auth` in chat) opens API-key entry into secrets.toml (0600) or launches interactive subscription CLI login inside m-agi.",
            "- Pressing [u] on an API/Local provider edits base_url (Tab cycles presets for GLM / Kimi / Qwen / DeepSeek).",
            "- OFFLINE: auto-detection for local servers Ollama (:11434),",
            "  vLLM / NVIDIA Triton (:8000), llama.cpp (:8080).",
            "- Pressing [i] in the model picker lets you enter any custom model ID manually.",
            "- Search [/] (or Ctrl+F) with [Tab] completion works at every level of model selection, and [r] syncs the live model catalog.",
        ],
    ),
    (
        "3. MAGI Consensus & Risk %",
        &[
            "## Assigning Models to Roles and MAGI Nodes",
            "- In F3 3:SETTINGS -> 4:MODELS, choose a role (HEAD, ORCHESTRATOR, SCOUT, DEVELOPER, CHECKER, REVIEWER, or MAGI nodes):",
            "  • HEAD sets the default model for all new sessions (`/model` in chat changes only the active session, `/model reset` restores default; Ctrl+O toggles live & historical thinking)",
            "  • MELCHIOR-1  (Architecture & System Design)",
            "  • BALTHASAR-2 (Security, Invariants & Risks)",
            "  • CASPER-3    (Pragmatism, Change Scope & Delivery)",
            "- Press [Enter] to assign a model; for workers [Backspace/Del] resets inheritance back to HEAD.",
            "- In 4:MODELS on a provider: [a] (or `/auth` in chat) saves an API key to secrets.toml (0600, supports ZHIPU_API_KEY / ZAI_API_KEY / GLM_API_KEY, MOONSHOT_API_KEY / KIMI_API_KEY, DASHSCOPE_API_KEY / QWEN_API_KEY) or launches interactive CLI login (including kimi / qwen); [u] edits base_url (Tab cycles presets for GLM / Kimi / Qwen / DeepSeek).",
            "",
            "## Manual & Auto-Trigger",
            "- Manual trigger from chat: `/magi <task>` -> results appear on 2:MAGI.",
            "- Swarm orchestration from chat: `/swarm <task>` decomposes a task via `ORCHESTRATOR` into waves showing `EXECUTOR: [ROLE]`, waits for your approval (`Enter`/`y` or reply `yes`), and runs `SCOUT` / `DEVELOPER` / `CHECKER` / `REVIEWER` models from `4:MODELS` in parallel waves before `HEAD` synthesis; API/local models can also call `spawn_worker(role, brief)` directly in chat.",
            "- Auto-trigger fires when risk % exceeds the threshold (configured in F3 3:SETTINGS -> 2:CTX).",
        ],
    ),
    (
        "4. SETTINGS (F3) & EXP. HARNESS (F6)",
        &[
            "## Architectural Split Between F3 and F6",
            "- F3 3:SETTINGS (/settings, /shortcuts, /models) manages only the active workspace of the current session:",
            "  1:CORE (skills, GO★/ML★/OFFICE★ packs, RULES, BUILDS), 2:CTX (THEME, context limits,",
            "  risk %, M-AGI Idle Timeout), 3:SHORTCUTS (chat keybindings), 4:MODELS (role models), and 5:MAP.",
            "- F6 6:EXP.HARNESS (/harness) exports the assembled harness to any external PATH directory for the chosen",
            "  TARGET CLI (antigravity, claude, codex, cursor, zcode, opencode) via 1:CORE -> 2:TARGET -> 3:SHOW",
            "  [ ▶ APPLY TO PROJECT ], without altering your current session workspace.",
            "",
            "## F3 3:SETTINGS — 1:CORE · 2:CTX · 3:SHORTCUTS · 4:MODELS · 5:MAP",
            "- [1:CORE]: 7 core skill groups (CODE, PLAN, QUALITY, DATA, ROLES, TEXT, GIT), optional packs",
            "  PACK: GO★, PACK: ML★, PACK: OFFICE★, RULES folder, and BUILDS presets.",
            "  [Space] toggles a group or pack; [Enter / →] drills in; [← / Esc] goes back.",
            "- [2:CTX]: choose among 8 color themes (THEME), context limits, MAGI risk %,",
            "  Auto-Compact threshold (%), and M-AGI Idle Timeout (sec, 0 = unlimited).",
            "- [3:SHORTCUTS]: chat shortcut list; [Enter] enters EDIT mode to record up to 3 physical keys,",
            "  [r] resets the selected action to default.",
            "- [4:MODELS]: assign models for HEAD, orchestration workers, and MAGI nodes; [Enter] opens model picker.",
            "- [6:CATALOG] (or /catalog [query]): star-ranked browser of Skills, MCP servers, and ACP agents updated daily from open registries (catalog/registry.json); [Enter] installs vetted Skills (vet_skill.py) into ~/.config/m-agi/skills/, copies MCP JSON snippets, or adds ACP agents to 4:MODELS.",
            "- Skill Builder ([n] in F3 -> 1:CORE or /new-skill <idea>): describes a custom skill idea, generates a plan + SKILL.md with vet_skill.py check, lets you pick an existing folder or create a new folder ([g]), and saves to ~/.config/m-agi/skills/ for reuse across all projects.",
            "- First-run workflow prompt: launching m-agi in a fresh folder without .agent-workflow/ asks whether to install the workflow immediately ([y/n]).",
            "",
            "## F6 6:EXP.HARNESS — 1:CORE · 2:TARGET · 3:SHOW",
            "- [1:CORE]: configure skills, packs, rules, and builds for export to an external project.",
            "- [2:TARGET]: pick external project PATH (type ~/..., ↑/↓ subdirs, Tab enter, Enter confirm)",
            "  and TARGET CLI (antigravity, claude, codex, cursor, zcode, opencode).",
            "- [3:SHOW]: final summary (PATH, TARGET CLI, token budget, dry-run diff) and [ ▶ APPLY TO PROJECT ]",
            "  ([Enter] or [a]) to install the harness into PATH with a 3/3 MAGI ACCEPTED verdict.",
        ],
    ),
    (
        "5. Headless Install (CLI)",
        &[
            "## One-Line Installers for Any Project",
            "- m-agi install antigravity   (also: claude, codex, cursor, zcode, opencode)",
            "- m-agi install claude --pack ml,golang",
            "- python3 -B kit/install.py --target /path/to/project --adapter codex --pack golang",
            "  (pure Python 3.9+, works without compiling Rust).",
        ],
    ),
    (
        "6. Slash Commands, Shortcuts & Themes",
        &[
            "## Autocomplete, Settings (/settings), Shortcuts (/shortcuts) & Themes (/themes)",
            "- Type `/` for the command list, filter by prefix, and press Tab to autocomplete.",
            "- /settings — opens current project settings F3 3:SETTINGS (1:CORE, 2:CTX, 3:SHORTCUTS, 4:MODELS, 5:MAP).",
            "- /shortcuts — jumps directly to F3 3:SETTINGS -> 3:SHORTCUTS to record up to 3-key shortcuts.",
            "- /harness — opens F6 6:EXP.HARNESS to export a harness to an external PATH & TARGET CLI.",
            "- /themes [id] — without argument opens the theme picker with live ↑/↓ preview;",
            "  with a theme ID (`/themes unit-01`, `/themes matrix`, `/themes cyberpunk`, `/themes nord`, etc.) switches immediately.",
            "- /lang [en|ru] — switches UI language between English (default) and Russian.",
            "- /model [provider[@model]]  /models   /magi <task>   /swarm <task>   /evolve [on|off|N|accept|reject|switch|edit|delete]",
            "- /new [name]   /close   /harness   /settings   /shortcuts   /themes   /catalog [query]   /new-skill <idea>   /guide   /help   /compact   /recall <query>   /copy   /paste   /image   /clear   /quit",
            "",
            "## Local Shell Mode (!<command>)",
            "- Enter `!<command or script>` in 1:CHAT (e.g. `!git status`, `!pytest -q`, `!./script.sh`; multi-line via Shift+Enter):",
            "  the chat switches to green $ SHELL MODE, streams output live, Esc kills the process,",
            "  Tab autocompletes `!` history, and output enters conversation context for your next prompt.",
            "",
            "## Default Chat Shortcuts (customizable in /shortcuts)",
            "- All 27 chat, word-navigation, and session shortcuts are customizable in F3 3:SETTINGS -> 3:SHORTCUTS (/shortcuts).",
            "- Bottom session bar below INPUT (#1: title · [Alt +] · [Alt -]): switch/create Alt+1..Alt+9, new Alt+= (/new), close Alt+- (/close), adjacent Alt+[ / Alt+], or click #N; tab color reflects state (cyan: streaming, green: shell, yellow: needs reply, red: error).",
            "- Ctrl+Delete — clear input line; Shift+Enter (fallback Alt+Enter or Ctrl+J) — insert newline.",
            "- Ctrl+W — delete word left; Ctrl+V (EN) / Ctrl+М (RU) — paste [IMAGE_N]/[PASTE_N]; Ctrl+E — toggle chips.",
            "- Ctrl+Y — copy; Ctrl+L — clear chat; Esc — stop stream / clear selection.",
            "",
            "## Attachments, Code Pastes & Chat Selection",
            "- Image & large paste handling: Ctrl+V works on both EN and RU (Ctrl+М) layouts;",
            "  if your IDE terminal intercepts Ctrl+V, use Alt+V, `/paste`, or `/image` for direct image paste.",
            "  Images collapse into `[IMAGE_1]`, large pastes (>= 5 lines) into `[PASTE_1]`; click the badge (or Ctrl+E) to expand/collapse.",
            "- Multi-page selection & copy: hold LMB in chat + scroll wheel to select across hundreds of lines",
            "  without losing anchor, and auto-copy on release (Ctrl+Y, y, and `/copy` also work).",
            "",
            "## 3-Tier Context Compaction & SQLite FTS5",
            "- Session database is stored locally at `.project-context/local/m-agi.db`.",
            "- `/compact` runs Tier-1 masking and Tier-3 history summarization.",
            "- `/recall <query>` searches past decisions via SQLite FTS5 full-text index.",
        ],
    ),
    (
        "7. Evolution (5:EVOLVE)",
        &[
            "## Evolution Folders & [!] Indicator",
            "- 5:EVOLVE is organized into 3 folders (open with [Enter] / [→], exit with [Esc] / [←] or tab switch):",
            "  1) Accepted — green rows (applied edits merged into skills and project)",
            "  2) Reversed — red rows (rolled back and rejected edits)",
            "  3) Awaiting — gray rows (pending decision: neither applied nor rolled back)",
            "- [Space] toggle (or `/evolve on | off`) switches EVOLUTION: ON / OFF;",
            "  [n] or [g] synthesizes a new fix (anti-cheat core remains protected).",
            "- The [F5 5:EVOLVE !] badge lights up when Awaiting has candidates or failure signals accumulate.",
            "",
            "## Inspection, Apply (Enter) & Rollback (R)",
            "- The left pane shows concise fix titles (1–5 words), and the right card explains:",
            "  • Why the change is needed",
            "  • Which skills are affected",
            "  • Example: before and after",
            "- [Enter] on a selected fix opens `Apply evolved fix? [YES] [NO]`: confirming animates to DONE,",
            "  turns the row green (Accepted), and merges into project/skills.",
            "- [R] opens `Reverse evolved fix? [YES] [NO]`: after DONE animation the row turns red (Reversed)",
            "  and rolls back the changes.",
            "- Recolored rows stay in place while browsing the open folder and move to their new folder",
            "  when you exit the folder ([Esc] / [←] / switch tab).",
        ],
    ),
];

const CHAPTERS_RU: &[(&str, &[&str])] = &[
    (
        "1. Экраны и навигация",
        &[
            "## Экраны терминала M-AGI",
            "- F1  1:CHAT        — диалог, многострочный ввод (Shift+Enter), шорткаты, чипы [IMAGE_N]/[PASTE_N], прогресс 0/N steps и ❖ агенты",
            "- Ctrl+O в 1:CHAT   — показать/скрыть рассуждения (thinking) модели в реальном времени и в истории чата",
            "- /model в 1:CHAT   — смена модели только для текущей сессии: при вводе `/model ` показывает провайдеры с метками [SUB] / [API] / [LOCAL] (сначала подписки; `/model reset` — возврат к базовой), а F3 -> 4:MODELS (HEAD) задаёт базовую модель для всех новых сессий",
            "- /auth в 1:CHAT    — ввод/вставка API-ключа в защищённый ~/.config/m-agi/secrets.toml (права 0600, поддержка ZHIPU_API_KEY / ZAI_API_KEY / GLM_API_KEY, MOONSHOT_API_KEY / KIMI_API_KEY, DASHSCOPE_API_KEY / QWEN_API_KEY) или интерактивный логин в подписочный CLI прямо из m-agi",
            "- !<команда> в 1:CHAT — локальный $ SHELL MODE: введите !<команда или скрипт> (Shift+Enter для многострочного ввода, Tab история, Esc стоп, результат попадает в контекст)",
            "- Полоса сессий в самом низу под блоком ввода INPUT (вкладки #1: текст, #2: текст и кнопки [Alt +] / [Alt -]): переключение/создание Alt+1..Alt+9, новая сессия Alt+= (/new [имя]), удаление активной сессии Alt+- (/close), соседние сессии Alt+[ / Alt+] и клик мышью по #N; позволяет вести до 9 параллельных диалогов/скриптов и видеть статус по цвету вкладки (янтарный — активная, голубой — идёт ответ, зелёный — shell/готово, жёлтый — нужен ваш ответ, красный — ошибка, серый — ожидание).",
            "- Межсессионное общение в 1:CHAT: `/ask #N <запрос>` (алиас `/send #N <сообщение>`) спрашивает модель в сессии `#N` и возвращает её ответ сюда, `/share #N [заметка]` передаёт последний ответ в контекст сессии `#N`, `/relay #N [раунды] <тема>` запускает диалог между текущей сессией и `#N` (1..4 раунда); сами модели также могут использовать встроенные инструменты `list_sessions` и `ask_session`.",
            "- Полоса телеметрии вверху 1:CHAT (`Скрыто: N · Кэш: X tok · Сжато: M | Tokens: ... | Auto-compact: ...`): `Скрыто` — число скрытых устаревших выводов инструментов, `Кэш` — закреплённый/кэшированный контекст в токенах, `Сжато` — число сжатых блоков истории.",
            "- Полноценный текстовый курсор │ в поле INPUT (горит при наборе и мигает в простое): ←/→ по символам, Alt+←/→ и Ctrl+←/→ по словам, ↑/↓ между строками, Home/End, Backspace и Delete в позиции курсора.",
            "- F2  2:MAGI        — 3-узловой консенсус MELCHIOR-1 / BALTHASAR-2 / CASPER-3 и итоговый вердикт",
            "- F3  3:SETTINGS    — настройки ТЕКУЩЕГО проекта: 1:CORE (скиллы/паки/правила), 2:CTX (тема, лимиты, таймаут), 3:SHORTCUTS, 4:MODELS (модели ролей)",
            "- F4  4:GUIDE       — эта встроенная инструкция на русском языке",
            "- F5  5:EVOLVE      — рекурсивное самосовершенствование: тумблер ВКЛ/ВЫКЛ, дерево поколений GEN, диффы и откат",
            "- F6  6:EXP.HARNESS — экспорт и установка харнесса в любую внешнюю папку (PATH) под выбранный TARGET CLI (3:SHOW -> APPLY)",
            "",
            "## Горячие клавиши",
            "- Shift+Tab     — циклическое переключение экранов (F1..F6)",
            "- Up / Down     — выбор главы слева (или подсказки слэш-команд в чате)",
            "- PgUp / PgDn   — прокрутка текста инструкции",
            "- Ctrl+C — выход с подтверждением EXIT ? (y/n); Ctrl+Q или /quit — мгновенный выход",
        ],
    ),
    (
        "2. Подписки, API и Offline",
        &[
            "## Иерархия F3 3:SETTINGS -> 4:MODELS: Роли -> Папки -> Провайдеры -> Модели",
            "- В 4:MODELS сначала выбирается роль (HEAD, воркеры или узлы MAGI), затем 3-уровневое дерево:",
            "- SUBSCRIPTIONS: agy (Antigravity Neon / Carbon / Hydrogen / Orchestrator / flash),",
            "  codex, zcode, claude, opencode, kimi (Kimi Code CLI), qwen (Qwen Code CLI) — работают по твоим логинам без трат на API.",
            "- API: ключи окружения OPENROUTER_API_KEY, OPENAI_API_KEY, ANTHROPIC_API_KEY,",
            "  GEMINI_API_KEY, DEEPSEEK_API_KEY, ZHIPU_API_KEY (также ZAI_API_KEY / GLM_API_KEY),",
            "  MOONSHOT_API_KEY (также KIMI_API_KEY), DASHSCOPE_API_KEY (также QWEN_API_KEY),",
            "  защищённый файл ~/.config/m-agi/secrets.toml (права 0600) и ~/.config/m-agi/providers.toml.",
            "- В 4:MODELS клавиша [a] (или команда /auth в чате) открывает ввод/вставку API-ключа в secrets.toml (0600) или запускает интерактивный логин в подписочный CLI прямо из m-agi.",
            "- Клавиша [u] на API/Local провайдере меняет base_url (по Tab переключаются пресеты для GLM / Kimi / Qwen / DeepSeek).",
            "- OFFLINE: авто-обнаружение локальных серверов Ollama (:11434),",
            "  vLLM / NVIDIA Triton (:8000), llama.cpp (:8080).",
            "- Клавиша [i] в выборе модели позволяет вручную ввести любой ID модели.",
            "- Поиск [/] (или Ctrl+F) с автодополнением [Tab] работает на всех уровнях выбора модели, а [r] синхронизирует живой каталог моделей.",
        ],
    ),
    (
        "3. Консенсус MAGI и % риска",
        &[
            "## Назначение моделей на роли и узлы MAGI",
            "- В F3 3:SETTINGS -> 4:MODELS выберите роль (HEAD, ORCHESTRATOR, SCOUT, DEVELOPER, CHECKER, REVIEWER или узлы MAGI):",
            "  • HEAD задаёт базовую модель для всех новых сессий (в чате /model меняет модель только для текущей сессии, /model reset — возврат к базовой; Ctrl+O показывает/скрывает рассуждения thinking модели в реальном времени и в истории чата)",
            "  • MELCHIOR-1  (Архитектура и системный дизайн)",
            "  • BALTHASAR-2 (Безопасность, инварианты и риски)",
            "  • CASPER-3    (Прагматизм, объём изменений и сроки)",
            "- Нажмите [Enter], чтобы выбрать модель; для воркеров [Backspace/Del] сбрасывает наследование от HEAD.",
            "- В 4:MODELS на провайдере: [a] (или /auth в чате) задаёт API-ключ в secrets.toml (0600, поддержка ZHIPU_API_KEY / ZAI_API_KEY / GLM_API_KEY, MOONSHOT_API_KEY / KIMI_API_KEY, DASHSCOPE_API_KEY / QWEN_API_KEY) или запускает интерактивный логин в подписочный CLI (в т.ч. kimi / qwen); [u] на API/Local провайдере меняет base_url (по Tab переключаются пресеты для GLM / Kimi / Qwen / DeepSeek).",
            "",
            "## Запуск и авто-триггер",
            "- Ручной запуск из чата: /magi <задача> -> результат на экране 2:MAGI.",
            "- Роевая оркестрация из чата: /swarm <задача> разбивает задачу через ORCHESTRATOR на волны с пометкой `ИСПОЛНИТЕЛЬ: [РОЛЬ]`, ждёт подтверждения (`Enter`/`y` или ответ `да`/`yes`) и запускает модели `SCOUT` / `DEVELOPER` / `CHECKER` / `REVIEWER` из 4:MODELS параллельными волнами до финальной сборки `HEAD`; API/локальные модели также могут вызывать `spawn_worker(role, brief)` прямо в чате.",
            "- Авто-триггер срабатывает при превышении порога % риска (настройка в F3 3:SETTINGS -> 2:CTX).",
        ],
    ),
    (
        "4. SETTINGS (F3) и EXP. HARNESS (F6)",
        &[
            "## Архитектурное разделение F3 и F6",
            "- F3 3:SETTINGS (/settings, /shortcuts, /models) управляет только активным воркспейсом текущей сессии:",
            "  1:CORE (скиллы, паки GO★/ML★/OFFICE★, RULES, BUILDS), 2:CTX (THEME + параметры контекста,",
            "  риска и M-AGI Idle Timeout), 3:SHORTCUTS (горячие клавиши чата) и 4:MODELS (модели ролей).",
            "- F6 6:EXP.HARNESS (/harness) экспортирует собранный харнесс в любой внешний каталог PATH под нужный",
            "  TARGET CLI (antigravity, claude, codex, cursor, zcode, opencode) через 1:CORE -> 2:TARGET -> 3:SHOW",
            "  [ ▶ APPLY TO PROJECT ], не меняя текущий воркспейс сессии.",
            "",
            "## F3 3:SETTINGS — 1:CORE · 2:CTX · 3:SHORTCUTS · 4:MODELS",
            "- [1:CORE]: 7 базовых групп скиллов (CODE, PLAN, QUALITY, DATA, ROLES, TEXT, GIT), опциональные паки",
            "  PACK: GO★, PACK: ML★, PACK: OFFICE★, папка RULES (правила) и BUILDS (пресеты).",
            "  [Space] включает/выключает группу или пак целиком; [Enter / →] проваливается внутрь; [← / Esc] возвращает.",
            "- [2:CTX]: выбор одной из 8 цветовых тем (THEME), лимитов контекста, % риска MAGI,",
            "  порога автосжатия (Auto-Compact, в %) и M-AGI Idle Timeout (sec, 0 = без лимита).",
            "- [3:SHORTCUTS]: список горячих клавиш чата; [Enter] переводит в режим EDIT для записи комбинации",
            "  с клавиатуры до 3 кнопок, [r] сбрасывает выбранное действие к настройке по умолчанию.",
            "- [4:MODELS]: назначение моделей для HEAD, воркеров оркестрации и узлов MAGI; [Enter] открывает выбор модели.",
            "- [6:CATALOG] (или /catalog [запрос]): ранжированный по звёздам браузер Skills, MCP-серверов и ACP-агентов с ежедневным обновлением из открытых реестров (catalog/registry.json); [Enter] ставит проверенные Skills (vet_skill.py) в ~/.config/m-agi/skills/, копирует MCP JSON-сниппеты или добавляет ACP-агентов в 4:MODELS.",
            "- Конструктор скиллов ([n] в F3 -> 1:CORE или /new-skill <идея>): принимает описание идеи скилла, строит план и SKILL.md с проверкой vet_skill.py, даёт выбрать существующую или создать новую папку ([g]) и сохраняет в ~/.config/m-agi/skills/ для переиспользования во всех проектах.",
            "- Запрос установки при первом запуске: старт m-agi в новой папке без .agent-workflow/ спрашивает, установить ли воркфлоу сразу ([y/n]).",
            "",
            "## F6 6:EXP.HARNESS — 1:CORE · 2:TARGET · 3:SHOW",
            "- [1:CORE]: состав скиллов, паков, правил и сборок для экспорта во внешний проект.",
            "- [2:TARGET]: выбор внешней папки проекта PATH (ввод ~/..., ↑/↓ подпапки, Tab внутрь, Enter подтвердить)",
            "  и TARGET CLI (antigravity, claude, codex, cursor, zcode, opencode).",
            "- [3:SHOW]: итоговая сводка (PATH, TARGET CLI, бюджет в tok, dry-run дифф) и кнопка [ ▶ APPLY TO PROJECT ]",
            "  ([Enter] или [a]) для установки харнесса в PATH с вердиктом MAGI 3/3 ACCEPTED.",
        ],
    ),
    (
        "5. Установка без UI (CLI)",
        &[
            "## Однострочники установки в любой проект",
            "- m-agi install antigravity   (также: claude, codex, cursor, zcode, opencode)",
            "- m-agi install claude --pack ml,golang",
            "- python3 -B kit/install.py --target /путь/к/проекту --adapter codex --pack golang",
            "  (чистый Python 3.9+, работает вообще без компиляции Rust).",
        ],
    ),
    (
        "6. Слэш-команды, шорткаты и темы",
        &[
            "## Автокомплит, настройки (/settings), шорткаты (/shortcuts) и темы (/themes)",
            "- Введите / для списка команд, фильтруйте префиксом и жмите Tab для автодополнения.",
            "- /settings — открывает настройки текущего проекта F3 3:SETTINGS (1:CORE, 2:CTX, 3:SHORTCUTS, 4:MODELS).",
            "- /shortcuts — сразу открывает F3 3:SETTINGS -> 3:SHORTCUTS для настройки и записи клавиш до 3 кнопок.",
            "- /harness — открывает F6 6:EXP.HARNESS для экспорта харнесса во внешний проект по PATH и TARGET CLI.",
            "- /themes [id] — без аргумента открывает окно выбора темы с живым предпросмотром по ↑/↓;",
            "  с именем темы (/themes unit-01, /themes matrix, /themes cyberpunk, /themes nord и др.) переключает сразу.",
            "- /model [provider[@model]]  /models   /magi <задача>   /swarm <задача>   /evolve [on|off|N|accept|reject|switch|edit|delete]",
            "- /new [имя]   /close   /harness   /settings   /shortcuts   /themes   /catalog [запрос]   /new-skill <идея>   /guide   /help   /compact   /recall <поиск>   /copy   /paste   /image   /clear   /quit",
            "",
            "## Локальный shell-режим (!<команда>)",
            "- Введите !<команда или скрипт> в 1:CHAT (например, !git status, !pytest -q, !./script.sh, поддерживается многострочный ввод через Shift+Enter):",
            "  экран чата окрасится в зелёный режим $ SHELL MODE, вывод стримится в реальном времени, Esc останавливает процесс,",
            "  Tab автодополняет историю !-команд, а результат попадает в контекст диалога для следующего вопроса агенту.",
            "",
            "## Шорткаты чата по умолчанию (настраиваются в /shortcuts)",
            "- Все 26 кнопок чата, пословной навигации курсора и управления сессиями вынесены и переназначаются во вкладке F3 3:SETTINGS -> 3:SHORTCUTS (/shortcuts).",
            "- Полоса сессий внизу под блоком ввода INPUT (#1: текст · [Alt +] · [Alt -]): переключение/создание Alt+1..Alt+9, новая сессия Alt+= (/new), удаление активной сессии Alt+- (/close), соседние сессии Alt+[ / Alt+] и клик мышью по #N; цвет вкладки отражает состояние (голубой — идёт ответ, зелёный — shell, жёлтый — нужен ответ, красный — ошибка).",
            "- Ctrl+Delete — стереть всю строку; Shift+Enter (резерв Alt+Enter или Ctrl+J) — перенос строки.",
            "- Ctrl+W — удалить слово слева; Ctrl+V (EN) / Ctrl+М (RU) — вставить [IMAGE_N]/[PASTE_N]; Ctrl+E — развернуть/свернуть чипы.",
            "- Ctrl+Y — копировать; Ctrl+L — очистить чат; Esc — остановить стрим / снять выделение.",
            "",
            "## Вложения, вставка кода и выделение в чате",
            "- Вставка картинок и больших кусков кода: Ctrl+V работает на EN и RU (Ctrl+М) раскладках;",
            "  если терминал IDE перехватывает Ctrl+V, используй Alt+V, /paste или /image для прямой",
            "  вставки изображений. Изображения сворачиваются в [IMAGE_1], большие вставки (>= 5 lines) —",
            "  в [PASTE_1]; клик мышью по бейджу (или Ctrl+E) разворачивает и сворачивает их обратно.",
            "- Многостраничное выделение и копирование: зажатие ЛКМ в чате + прокрутка колесом мыши выделяет текст",
            "  через сотни строк без сброса и автоматически копирует в буфер при отпускании (также работают Ctrl+Y, y и /copy).",
            "",
            "## 3-уровневое сжатие контекста и SQLite FTS5",
            "- База сессий хранится локально в .project-context/local/m-agi.db.",
            "- /compact выполняет Tier-1 маскирование и Tier-3 упаковку истории.",
            "- /recall <поиск> находит прошлые решения через полнотекстовый индекс FTS5.",
        ],
    ),
    (
        "7. Эволюция (5:EVOLVE)",
        &[
            "## Папки эволюции и индикатор [!]",
            "- 5:EVOLVE организована в 3 папки (вход по [Enter] / [→], выход — [Esc] / [←] или сменой вкладки):",
            "  1) Accepted — зелёные строки (применённые правки, влиты в скиллы и проект)",
            "  2) Reversed — красные строки (откатанные и отменённые правки)",
            "  3) Awaiting — серые строки (ожидают решения: не применены и не откатаны)",
            "- Тумблер [Space] (или /evolve on | off) переключает EVOLUTION: ON / OFF;",
            "  [n] или [g] запускает синтез нового фикса (анти-чит ядро неприкосновенно).",
            "- Индикатор [F5 5:EVOLVE !] загорается, когда есть кандидаты в Awaiting или накопились сигналы.",
            "",
            "## Просмотр, применение (Enter) и откат (R)",
            "- Левая панель показывает краткие заголовки фиксов (1–5 слов), а правая карточка поясняет:",
            "  • Почему надо сделать изменение",
            "  • В каких скиллах",
            "  • Пример: как было до и как станет после",
            "- [Enter] на выбранном фиксе открывает окно Apply evolved fix? [YES] [NO]: после подтверждения",
            "  идёт анимация до DONE, строка становится зелёной (Accepted) и вливается в проект/скиллы.",
            "- [R] открывает окно Reverse evolved fix? [YES] [NO]: после анимации DONE строка становится",
            "  красной (Reversed) и откатывает изменения.",
            "- Перекрашенные строки остаются на месте, пока вы просматриваете открытую папку, и переносятся",
            "  в свою новую папку при выходе из папки ([Esc] / [←] / переключение вкладки).",
        ],
    ),
];

fn active_chapters() -> &'static [(&'static str, &'static [&'static str])] {
    match crate::i18n::active_lang() {
        crate::i18n::UiLang::En => CHAPTERS_EN,
        crate::i18n::UiLang::Ru => CHAPTERS_RU,
    }
}

/// Returns the total number of chapters in the built-in manual.
pub fn guide_chapter_count() -> usize {
    active_chapters().len()
}

/// Renders the 2-pane manual (`32 %` chapter selector + `68 %` scrollable body).
pub fn draw_guide(frame: &mut Frame, area: Rect, chapter_idx: usize, scroll: u16) {
    let ThemePalette {
        amber,
        cyan,
        dark_bg,
        gold,
        ..
    } = theme::palette();
    let cols =
        Layout::horizontal([Constraint::Percentage(32), Constraint::Percentage(68)]).split(area);
    let chapters = active_chapters();
    let idx = chapter_idx.min(chapters.len().saturating_sub(1));

    let items: Vec<ListItem<'static>> = chapters
        .iter()
        .enumerate()
        .map(|(i, (title, _))| {
            let marker = if i == idx { "▸ " } else { "  " };
            let style = if i == idx {
                Style::default().fg(gold).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(cyan)
            };
            ListItem::new(Line::styled(format!("{marker}{title}"), style))
        })
        .collect();

    let mut list_state = ListState::default().with_selected(Some(idx));
    let left_split = Layout::vertical([Constraint::Min(5), Constraint::Length(2)]).split(cols[0]);
    let chapters_list = List::new(items)
        .block(theme::thick_block(
            crate::i18n::tr(" 4:GUIDE // CHAPTERS ", " 4:GUIDE // ГЛАВЫ "),
            amber,
        ))
        .highlight_style(
            Style::default()
                .fg(dark_bg)
                .bg(amber)
                .add_modifier(Modifier::BOLD),
        );
    frame.render_stateful_widget(chapters_list, left_split[0], &mut list_state);
    frame.render_widget(
        Paragraph::new(Line::styled(
            crate::i18n::tr(
                "[↑/↓] Chapter  [PgUp/PgDn] Scroll",
                "[↑/↓] Глава  [PgUp/PgDn] Текст",
            ),
            Style::default().fg(gold),
        )),
        left_split[1],
    );

    let (title, raw_lines) = chapters[idx];
    let body_lines: Vec<Line<'static>> = raw_lines
        .iter()
        .map(|&line| format_guide_line(line))
        .collect();
    let body = Paragraph::new(body_lines)
        .block(theme::thick_block(
            format!(" {} // {title} ", crate::i18n::tr("MANUAL", "РУКОВОДСТВО")),
            cyan,
        ))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    frame.render_widget(body, cols[1]);
}

fn format_guide_line(line: &str) -> Line<'static> {
    let pal = theme::palette();
    if let Some(heading) = line.strip_prefix("## ") {
        Line::styled(
            heading.to_string(),
            Style::default().fg(pal.gold).add_modifier(Modifier::BOLD),
        )
    } else if let Some(bullet) = line.strip_prefix("- ") {
        Line::from(vec![
            Span::styled("▸ ", Style::default().fg(pal.neon_green)),
            Span::styled(bullet.to_string(), Style::default().fg(pal.cyan)),
        ])
    } else {
        Line::styled(line.to_string(), Style::default().fg(pal.steel))
    }
}

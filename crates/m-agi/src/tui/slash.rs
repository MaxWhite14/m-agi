//! Interactive slash-command autocomplete engine for the M-AGI chat prompt.

/// Single autocomplete suggestion shown in the slash popup and applied on `Tab`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashSuggestion {
    pub replacement: String,
    pub display_cmd: String,
    pub args_hint: String,
    pub description_ru: String,
    pub expects_arg: bool,
}

/// Canonical slash command table: `(command, args_hint, description, expects_arg)`.
pub const SLASH_COMMANDS: &[(&str, &str, &str, bool)] = &[
    (
        "/model",
        "[provider[@model]]",
        "Switch current session model (reset — default)",
        true,
    ),
    (
        "/models",
        "",
        "Configure default model and role routing (F3 -> 4)",
        false,
    ),
    (
        "/magi",
        "<task>",
        "Run 3-node MAGI consensus: MELCHIOR · BALTHASAR · CASPER",
        true,
    ),
    (
        "/swarm",
        "<task>",
        "Decompose task via ORCHESTRATOR, show plan with EXECUTOR roles, and run workers after approval",
        true,
    ),
    (
        "/evolve",
        "[on|off|accept|reject|switch|edit|delete|goal]",
        "Recursive self-improvement and Next-Gen review (F5)",
        true,
    ),
    (
        "/harness",
        "",
        "Open EXP. HARNESS: export harness by PATH and TARGET CLI (F6)",
        false,
    ),
    (
        "/settings",
        "",
        "Open project settings: CORE, CTX, SHORTCUTS, and MODELS (F3)",
        false,
    ),
    (
        "/auth",
        "",
        "Sign in to subscriptions and configure API keys (F3 -> 4)",
        false,
    ),
    (
        "/shortcuts",
        "",
        "Configure and record chat keybindings up to 3 keys (F3 -> 3:SHORTCUTS)",
        false,
    ),
    (
        "/themes",
        "[nerv|unit-01|unit-02|matrix|cyberpunk|tokyo-night|catppuccin|nord]",
        "Select UI color theme with live preview or by name",
        false,
    ),
    (
        "/paste",
        "",
        "Paste image [IMAGE_N] or large text [PASTE_N] from clipboard",
        false,
    ),
    (
        "/image",
        "[path/to/file.png]",
        "Attach image from disk or clipboard as [IMAGE_N]",
        false,
    ),
    (
        "/copy",
        "",
        "Copy selected chat fragment or last agent reply to clipboard",
        false,
    ),
    ("/guide", "", "Open built-in M-AGI guide (F4)", false),
    ("/help", "", "Show command and hotkey help", false),
    (
        "/compact",
        "[50..95 %]",
        "Compact context now or set auto-compact % (e.g. /compact 80 %)",
        false,
    ),
    (
        "/recall",
        "<query>",
        "Search local SQLite FTS5 session memory",
        true,
    ),
    (
        "/resume",
        "[last|<id>]",
        "Restore saved session and chat context from SQLite",
        false,
    ),
    (
        "/ask",
        "#<N> <query>",
        "Ask model in session #N and return its reply here",
        true,
    ),
    (
        "/send",
        "#<N> <message>",
        "Alias for /ask: send message to session #N",
        true,
    ),
    (
        "/share",
        "#<N> [note]",
        "Share the last reply into session #N context",
        true,
    ),
    (
        "/relay",
        "#<N> [rounds] <topic>",
        "Run dialogue between current session and #N (1..4 rounds)",
        true,
    ),
    (
        "/lang",
        "[en|ru]",
        "Switch interface language (English / Русский)",
        false,
    ),
    (
        "/clear",
        "",
        "Clear message history in the current chat screen",
        false,
    ),
    (
        "/new",
        "[title]",
        "Create a new parallel chat session (also Alt+1..9)",
        false,
    ),
    (
        "/close",
        "",
        "Close the current chat session (when more than one is open)",
        false,
    ),
    (
        "/map",
        "",
        "Open file map, Merkle index, and structure audit (F3 -> 5:MAP)",
        false,
    ),
    (
        "/catalog",
        "[query]",
        "Browse Skills, MCP servers and ACP agents ranked by stars (F3 -> 6:CATALOG)",
        false,
    ),
    (
        "/new-skill",
        "<idea>",
        "Create a custom skill with AI plan, folder selector and security vet",
        true,
    ),
    (
        "/update",
        "",
        "Check and install m-agi updates (git pull + cargo build)",
        false,
    ),
    ("/quit", "", "Exit the M-AGI terminal", false),
];

/// Bilingual slash command table: `(cmd, args_en, args_ru, desc_en, desc_ru, expects_arg)`.
const SLASH_COMMANDS_I18N: &[(&str, &str, &str, &str, &str, bool)] = &[
    (
        "/model",
        "[provider[@model]]",
        "[provider[@model]]",
        "Switch current session model (reset — default)",
        "Сменить модель текущей сессии (reset — базовая)",
        true,
    ),
    (
        "/models",
        "",
        "",
        "Configure default model and role routing (F3 -> 4)",
        "Настройки базовой модели и ролей (F3 -> 4)",
        false,
    ),
    (
        "/magi",
        "<task>",
        "<задача>",
        "Run 3-node MAGI consensus: MELCHIOR · BALTHASAR · CASPER",
        "Запустить 3-узловой консенсус MELCHIOR · BALTHASAR · CASPER",
        true,
    ),
    (
        "/swarm",
        "<task>",
        "<задача>",
        "Decompose task via ORCHESTRATOR, show plan with EXECUTOR roles, and run workers after approval",
        "Декомпозировать задачу через ORCHESTRATOR, показать план с ИСПОЛНИТЕЛЬ и запустить воркеров после апрува",
        true,
    ),
    (
        "/evolve",
        "[on|off|accept|reject|switch|edit|delete|goal]",
        "[on|off|accept|reject|switch|edit|delete|цель]",
        "Recursive self-improvement and Next-Gen review (F5)",
        "Рекурсивное самосовершенствование и принятие Next-Gen (F5)",
        true,
    ),
    (
        "/harness",
        "",
        "",
        "Open EXP. HARNESS: export harness by PATH and TARGET CLI (F6)",
        "Открыть EXP. HARNESS: экспорт харнесса в проект по PATH и TARGET CLI (F6)",
        false,
    ),
    (
        "/settings",
        "",
        "",
        "Open project settings: CORE, CTX, SHORTCUTS, and MODELS (F3)",
        "Открыть настройки текущего проекта: CORE, CTX, SHORTCUTS и MODELS (F3)",
        false,
    ),
    (
        "/auth",
        "",
        "",
        "Sign in to subscriptions and configure API keys (F3 -> 4)",
        "Авторизация в подписки и настройка API-ключей (F3 -> 4)",
        false,
    ),
    (
        "/shortcuts",
        "",
        "",
        "Configure and record chat keybindings up to 3 keys (F3 -> 3:SHORTCUTS)",
        "Открыть настройку и запись горячих клавиш чата до 3 кнопок (F3 -> 3:SHORTCUTS)",
        false,
    ),
    (
        "/themes",
        "[nerv|unit-01|unit-02|matrix|cyberpunk|tokyo-night|catppuccin|nord]",
        "[nerv|unit-01|unit-02|matrix|cyberpunk|tokyo-night|catppuccin|nord]",
        "Select UI color theme with live preview or by name",
        "Выбрать цветовую тему интерфейса с живым превью или по имени",
        false,
    ),
    (
        "/paste",
        "",
        "",
        "Paste image [IMAGE_N] or large text [PASTE_N] from clipboard",
        "Вставить картинку [IMAGE_N] или большой текст [PASTE_N] из буфера обмена",
        false,
    ),
    (
        "/image",
        "[path/to/file.png]",
        "[путь/к/файлу.png]",
        "Attach image from disk or clipboard as [IMAGE_N]",
        "Прикрепить изображение с диска или из буфера обмена как [IMAGE_N]",
        false,
    ),
    (
        "/copy",
        "",
        "",
        "Copy selected chat fragment or last agent reply to clipboard",
        "Скопировать выделенный фрагмент чата или последний ответ агента в буфер",
        false,
    ),
    (
        "/guide",
        "",
        "",
        "Open built-in M-AGI guide (F4)",
        "Открыть встроенную инструкцию по M-AGI (F4)",
        false,
    ),
    (
        "/help",
        "",
        "",
        "Show command and hotkey help",
        "Показать справку по командам и хоткеям",
        false,
    ),
    (
        "/compact",
        "[50..95 %]",
        "[50..95 %]",
        "Compact context now or set auto-compact % (e.g. /compact 80 %)",
        "Сжать контекст сейчас или задать % автосжатия (напр. /compact 80 %)",
        false,
    ),
    (
        "/recall",
        "<query>",
        "<запрос>",
        "Search local SQLite FTS5 session memory",
        "Поиск по локальной памяти сессий SQLite FTS5",
        true,
    ),
    (
        "/resume",
        "[last|<id>]",
        "[last|<id>]",
        "Restore saved session and chat context from SQLite",
        "Восстановить сохранённую сессию и контекст чата из SQLite",
        false,
    ),
    (
        "/ask",
        "#<N> <query>",
        "#<N> <запрос>",
        "Ask model in session #N and return its reply here",
        "Спросить модель в сессии #N и вернуть её ответ сюда",
        true,
    ),
    (
        "/send",
        "#<N> <message>",
        "#<N> <сообщение>",
        "Alias for /ask: send message to session #N",
        "Алиас /ask: отправить сообщение в сессию #N",
        true,
    ),
    (
        "/share",
        "#<N> [note]",
        "#<N> [заметка]",
        "Share the last reply into session #N context",
        "Передать последний ответ в контекст сессии #N",
        true,
    ),
    (
        "/relay",
        "#<N> [rounds] <topic>",
        "#<N> [раунды] <тема>",
        "Run dialogue between current session and #N (1..4 rounds)",
        "Запустить диалог между текущей сессией и #N (1..4 раунда)",
        true,
    ),
    (
        "/lang",
        "[en|ru]",
        "[en|ru]",
        "Switch interface language (English / Русский)",
        "Переключить язык интерфейса (English / Русский)",
        false,
    ),
    (
        "/clear",
        "",
        "",
        "Clear message history in the current chat screen",
        "Очистить историю сообщений текущего экрана чата",
        false,
    ),
    (
        "/new",
        "[title]",
        "[название]",
        "Create a new parallel chat session (also Alt+1..9)",
        "Создать новую параллельную сессию чата (также Alt+1..9)",
        false,
    ),
    (
        "/close",
        "",
        "",
        "Close the current chat session (when more than one is open)",
        "Закрыть текущую сессию чата (если открыто больше одной)",
        false,
    ),
    (
        "/map",
        "",
        "",
        "Open file map, Merkle index, and structure audit (F3 -> 5:MAP)",
        "Открыть карту файлов, Merkle-индекс и аудит структуры (F3 -> 5:MAP)",
        false,
    ),
    (
        "/catalog",
        "[query]",
        "[запрос]",
        "Browse Skills, MCP servers and ACP agents ranked by stars (F3 -> 6:CATALOG)",
        "Браузер Skills, MCP-серверов и ACP-агентов по звёздам (F3 -> 6:CATALOG)",
        false,
    ),
    (
        "/new-skill",
        "<idea>",
        "<идея>",
        "Create a custom skill with AI plan, folder selector and security vet",
        "Конструктор своего скилла: план, выбор/новая папка и vet-проверка",
        true,
    ),
    (
        "/update",
        "",
        "",
        "Check and install m-agi updates (git pull + cargo build)",
        "Проверить и установить обновления m-agi (git pull + cargo build)",
        false,
    ),
    ("/quit", "", "", "Exit the M-AGI terminal", "Выйти из терминала M-AGI", false),
];

/// Subcommand autocomplete table for `/evolve `: `(replacement, args_en, args_ru, desc_en, desc_ru, expects_arg)`.
const EVOLVE_SUBCOMMANDS_I18N: &[(&str, &str, &str, &str, &str, bool)] = &[
    (
        "/evolve on",
        "",
        "",
        "Enable self-improvement and generations overlay",
        "Включить самосовершенствование и оверлей поколений",
        false,
    ),
    (
        "/evolve off",
        "",
        "",
        "Disable self-improvement (pause without deleting generations)",
        "Выключить самосовершенствование (пауза без удаления поколений)",
        false,
    ),
    (
        "/evolve 1 ",
        "<goal>",
        "<цель>",
        "Run 1 evolution cycle for a goal or session errors",
        "Запустить 1 цикл эволюции по цели или ошибкам сессии",
        true,
    ),
    (
        "/evolve 3 ",
        "<goal>",
        "<цель>",
        "Run 3 recursive evolution cycles (GEN #1..#3)",
        "Запустить 3 рекурсивных цикла эволюции (GEN #1..#3)",
        true,
    ),
    (
        "/evolve accept ",
        "<id>",
        "<id>",
        "Review and accept Next-Gen candidate by ID",
        "Прочитать и принять кандидата Next-Gen по ID",
        true,
    ),
    (
        "/evolve reject ",
        "<id>",
        "<id>",
        "Reject pending Next-Gen candidate by ID",
        "Отклонить ожидающего кандидата Next-Gen по ID",
        true,
    ),
    (
        "/evolve switch ",
        "<id>",
        "<id>",
        "Toggle generation or apply code patch",
        "Включить/выключить поколение или применить патч кода",
        true,
    ),
    (
        "/evolve rollback ",
        "<id>",
        "<id>",
        "Atomically roll back active generation by ID",
        "Атомарно откатить активное поколение по ID",
        true,
    ),
    (
        "/evolve edit ",
        "<id> <text>",
        "<id> <текст>",
        "Edit generation rule/text with gate re-verification",
        "Изменить текст/правило поколения с перепроверкой гейтами",
        true,
    ),
    (
        "/evolve fork ",
        "<id> <goal>",
        "<id> <цель>",
        "Start a child generation from selected GEN #id",
        "Запустить новое дочернее поколение от выбранного GEN #id",
        true,
    ),
    (
        "/evolve delete ",
        "<id>",
        "<id>",
        "Delete generation by ID (safely rolling back if active)",
        "Удалить поколение по ID (с безопасным откатом если активно)",
        true,
    ),
];

/// Returns matching slash commands, `/model <provider[@model]>`, `/lang`, or `/evolve` subcommand suggestions.
pub fn match_slash_suggestions(
    input: &str,
    provider_specs: &[(String, String)],
) -> Vec<SlashSuggestion> {
    if !input.starts_with('/') {
        return Vec::new();
    }

    if let Some(rest) = input.strip_prefix("/model ") {
        let q = rest.trim();
        let q_lower = q.to_ascii_lowercase();
        let reset_matches = "reset".starts_with(&q_lower) || "default".starts_with(&q_lower);
        let max_providers = if reset_matches { 11 } else { 12 };
        let mut out: Vec<SlashSuggestion> = if q.is_empty() {
            let has_provider_rows = provider_specs
                .iter()
                .any(|(spec_id, _)| !spec_id.contains('@'));
            provider_specs
                .iter()
                .filter(|(spec_id, _)| !has_provider_rows || !spec_id.contains('@'))
                .take(max_providers)
                .map(|(spec_id, label)| SlashSuggestion {
                    replacement: format!("/model {spec_id}"),
                    display_cmd: format!("/model {spec_id}"),
                    args_hint: String::new(),
                    description_ru: label.clone(),
                    expects_arg: false,
                })
                .collect()
        } else {
            let mut scored: Vec<(i32, usize, &str, &str)> = provider_specs
                .iter()
                .enumerate()
                .filter_map(|(idx, (spec_id, label))| {
                    let ready = !label.ends_with("[UNSET]");
                    super::state::score_model_query(q, spec_id, label, ready)
                        .map(|score| (score, idx, spec_id.as_str(), label.as_str()))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            scored
                .into_iter()
                .take(max_providers)
                .map(|(_, _, spec_id, label)| SlashSuggestion {
                    replacement: format!("/model {spec_id}"),
                    display_cmd: format!("/model {spec_id}"),
                    args_hint: String::new(),
                    description_ru: label.to_string(),
                    expects_arg: false,
                })
                .collect()
        };
        if reset_matches {
            let reset_item = SlashSuggestion {
                replacement: "/model reset".to_string(),
                display_cmd: "/model reset".to_string(),
                args_hint: String::new(),
                description_ru: crate::i18n::tr(
                    "Restore current session to default model from settings",
                    "Вернуть текущую сессию на базовую модель из настроек",
                )
                .to_string(),
                expects_arg: false,
            };
            if q_lower.is_empty() {
                out.push(reset_item);
            } else {
                out.insert(0, reset_item);
            }
        }
        return out;
    }

    if let Some(rest) = input.strip_prefix("/evolve ") {
        if !rest.trim_start().contains(' ') {
            let q = rest.trim().to_lowercase();
            return EVOLVE_SUBCOMMANDS_I18N
                .iter()
                .filter(|(cmd, _, _, _, _, _)| {
                    cmd.strip_prefix("/evolve ")
                        .is_some_and(|sub| sub.trim_end().starts_with(&q))
                })
                .map(
                    |&(cmd, args_en, args_ru, desc_en, desc_ru, expects_arg)| SlashSuggestion {
                        replacement: cmd.to_string(),
                        display_cmd: cmd.trim_end().to_string(),
                        args_hint: crate::i18n::tr(args_en, args_ru).to_string(),
                        description_ru: crate::i18n::tr(desc_en, desc_ru).to_string(),
                        expects_arg,
                    },
                )
                .collect();
        }
        return Vec::new();
    }

    if let Some(rest) = input
        .strip_prefix("/themes ")
        .or_else(|| input.strip_prefix("/theme "))
    {
        if !rest.trim_start().contains(' ') {
            let q = rest.trim().to_lowercase();
            return super::theme::all_themes()
                .iter()
                .filter(|t| {
                    t.id.contains(&q)
                        || t.name.to_lowercase().contains(&q)
                        || t.description_ru.to_lowercase().contains(&q)
                })
                .map(|t| SlashSuggestion {
                    replacement: format!("/themes {}", t.id),
                    display_cmd: format!("/themes {}", t.id),
                    args_hint: t.name.to_string(),
                    description_ru: t.description_ru.to_string(),
                    expects_arg: false,
                })
                .collect();
        }
        return Vec::new();
    }

    if let Some(rest) = input.strip_prefix("/lang ") {
        if !rest.trim_start().contains(' ') {
            let q = rest.trim().to_lowercase();
            return [
                ("en", "English (EN)", "Switch UI language to English"),
                (
                    "ru",
                    "Русский (RU)",
                    "Переключить язык интерфейса на русский",
                ),
            ]
            .into_iter()
            .filter(|(code, name, _)| code.starts_with(&q) || name.to_lowercase().contains(&q))
            .map(|(code, name, desc)| SlashSuggestion {
                replacement: format!("/lang {code}"),
                display_cmd: format!("/lang {code}"),
                args_hint: name.to_string(),
                description_ru: desc.to_string(),
                expects_arg: false,
            })
            .collect();
        }
        return Vec::new();
    }

    if !input.contains(' ') {
        let prefix = input.trim().to_lowercase();
        return SLASH_COMMANDS_I18N
            .iter()
            .filter(|(cmd, _, _, _, _, _)| cmd.starts_with(&prefix))
            .map(
                |&(cmd, args_en, args_ru, desc_en, desc_ru, expects_arg)| SlashSuggestion {
                    replacement: if expects_arg {
                        format!("{cmd} ")
                    } else {
                        cmd.to_string()
                    },
                    display_cmd: cmd.to_string(),
                    args_hint: crate::i18n::tr(args_en, args_ru).to_string(),
                    description_ru: crate::i18n::tr(desc_en, desc_ru).to_string(),
                    expects_arg,
                },
            )
            .collect();
    }

    Vec::new()
}

/// Returns the replacement text for `selected_idx` when pressing `Tab`.
pub fn apply_tab_autocomplete(
    input: &str,
    selected_idx: usize,
    provider_specs: &[(String, String)],
) -> Option<String> {
    let suggestions = match_slash_suggestions(input, provider_specs);
    let idx = selected_idx.min(suggestions.len().saturating_sub(1));
    suggestions.get(idx).map(|s| {
        if s.replacement == input
            && (s.replacement == "/themes"
                || s.replacement == "/compact"
                || s.replacement == "/lang")
        {
            format!("{} ", s.replacement)
        } else {
            s.replacement.clone()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RestoreEnGuard;
    impl Drop for RestoreEnGuard {
        fn drop(&mut self) {
            crate::i18n::set_active_lang("en");
        }
    }

    fn sample_specs() -> Vec<(String, String)> {
        [
            ("agy", "Antigravity CLI · pro"),
            ("agy@Gemini Carbon (High)", "Antigravity · Carbon"),
            ("codex", "Codex · o3"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
    }

    #[test]
    fn root_slash_and_prefixes_match() {
        let _lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _restore = RestoreEnGuard;
        crate::i18n::set_active_lang("en");

        assert_eq!(SLASH_COMMANDS.len(), SLASH_COMMANDS_I18N.len());
        for (idx, (legacy, biling)) in SLASH_COMMANDS
            .iter()
            .zip(SLASH_COMMANDS_I18N.iter())
            .enumerate()
        {
            assert_eq!(legacy.0, biling.0, "command mismatch at {idx}");
            assert_eq!(legacy.1, biling.1, "args_en mismatch at {idx}");
            assert_eq!(legacy.2, biling.3, "desc_en mismatch at {idx}");
            assert_eq!(legacy.3, biling.5, "expects_arg mismatch at {idx}");
        }

        let all = match_slash_suggestions("/", &[]);
        assert_eq!(all.len(), 31);
        assert_eq!(all[0].display_cmd, "/model");
        assert_eq!(all[3].display_cmd, "/swarm");
        assert_eq!(all[4].display_cmd, "/evolve");
        assert_eq!(all[5].display_cmd, "/harness");
        assert_eq!(all[6].display_cmd, "/settings");
        assert_eq!(all[7].display_cmd, "/auth");
        assert_eq!(all[8].display_cmd, "/shortcuts");
        assert_eq!(all[9].display_cmd, "/themes");
        assert_eq!(all[10].display_cmd, "/paste");
        assert_eq!(all[11].display_cmd, "/image");
        assert_eq!(all[12].display_cmd, "/copy");
        assert_eq!(all[17].display_cmd, "/resume");
        assert_eq!(all[18].display_cmd, "/ask");
        assert_eq!(all[19].display_cmd, "/send");
        assert_eq!(all[20].display_cmd, "/share");
        assert_eq!(all[21].display_cmd, "/relay");
        assert_eq!(all[22].display_cmd, "/lang");
        assert_eq!(all[23].display_cmd, "/clear");
        assert_eq!(all[24].display_cmd, "/new");
        assert_eq!(all[25].display_cmd, "/close");
        assert_eq!(all[26].display_cmd, "/map");
        assert_eq!(all[27].display_cmd, "/catalog");
        assert_eq!(all[28].display_cmd, "/new-skill");
        assert_eq!(all[29].display_cmd, "/update");
        assert_eq!(all[30].display_cmd, "/quit");

        let cat = match_slash_suggestions("/cat", &[]);
        assert_eq!(cat.len(), 1);
        assert_eq!(cat[0].display_cmd, "/catalog");
        assert_eq!(
            apply_tab_autocomplete("/cat", 0, &[]),
            Some("/catalog".into())
        );

        let new_cmds: Vec<_> = match_slash_suggestions("/new", &[])
            .into_iter()
            .map(|s| s.display_cmd)
            .collect();
        assert_eq!(new_cmds, vec!["/new", "/new-skill"]);
        assert_eq!(
            apply_tab_autocomplete("/new-", 0, &[]),
            Some("/new-skill ".into())
        );

        let au = match_slash_suggestions("/au", &[]);
        assert_eq!(au.len(), 1);
        assert_eq!(au[0].display_cmd, "/auth");
        assert_eq!(apply_tab_autocomplete("/au", 0, &[]), Some("/auth".into()));

        let st = match_slash_suggestions("/set", &[]);
        assert_eq!(st.len(), 1);
        assert_eq!(st[0].display_cmd, "/settings");

        let sh_cmds: Vec<_> = match_slash_suggestions("/sh", &[])
            .into_iter()
            .map(|s| s.display_cmd)
            .collect();
        assert_eq!(sh_cmds, vec!["/shortcuts", "/share"]);

        let sho = match_slash_suggestions("/sho", &[]);
        assert_eq!(sho.len(), 1);
        assert_eq!(sho[0].display_cmd, "/shortcuts");
        assert_eq!(
            apply_tab_autocomplete("/sho", 0, &[]),
            Some("/shortcuts".into())
        );

        let th_list = match_slash_suggestions("/themes ", &[]);
        assert_eq!(th_list.len(), 8);
        assert_eq!(
            apply_tab_autocomplete("/themes cy", 0, &[]),
            Some("/themes cyberpunk".into())
        );
        assert_eq!(
            apply_tab_autocomplete("/themes", 0, &[]),
            Some("/themes ".into())
        );

        let m_cmds: Vec<_> = match_slash_suggestions("/m", &[])
            .into_iter()
            .map(|s| s.display_cmd)
            .collect();
        assert_eq!(m_cmds, vec!["/model", "/models", "/magi", "/map"]);

        let ev = match_slash_suggestions("/ev", &[]);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].display_cmd, "/evolve");
        assert_eq!(
            apply_tab_autocomplete("/ev", 0, &[]),
            Some("/evolve ".into())
        );

        let ha = match_slash_suggestions("/ha", &[]);
        assert_eq!(ha.len(), 1);
        assert_eq!(ha[0].display_cmd, "/harness");
        assert_eq!(
            apply_tab_autocomplete("/ha", 0, &[]),
            Some("/harness".into())
        );
    }

    #[test]
    fn evolve_subcommand_suggestions() {
        let all_sub = match_slash_suggestions("/evolve ", &[]);
        assert_eq!(all_sub.len(), 11);
        assert_eq!(all_sub[0].replacement, "/evolve on");
        assert_eq!(all_sub[10].replacement, "/evolve delete ");

        assert_eq!(
            apply_tab_autocomplete("/evolve ac", 0, &[]),
            Some("/evolve accept ".into())
        );
        assert_eq!(
            apply_tab_autocomplete("/evolve rej", 0, &[]),
            Some("/evolve reject ".into())
        );

        let sw = match_slash_suggestions("/evolve sw", &[]);
        assert_eq!(sw.len(), 1);
        assert_eq!(sw[0].replacement, "/evolve switch ");
        assert_eq!(
            apply_tab_autocomplete("/evolve sw", 0, &[]),
            Some("/evolve switch ".into())
        );

        assert!(match_slash_suggestions("/evolve switch ", &[]).is_empty());
        assert!(match_slash_suggestions("/evolve switch 1", &[]).is_empty());
    }

    #[test]
    fn model_argument_and_free_text() {
        let specs = sample_specs();
        let items = match_slash_suggestions("/model ag", &specs);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].replacement, "/model agy");
        assert_eq!(
            apply_tab_autocomplete("/model ag", 0, &specs),
            Some("/model agy".into())
        );
        assert!(match_slash_suggestions("/magi refactor auth", &specs).is_empty());
        assert!(match_slash_suggestions("plain prompt", &specs).is_empty());

        let ranked = match_slash_suggestions("/model agy carb", &specs);
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].replacement, "/model agy@Gemini Carbon (High)");
    }

    #[test]
    fn model_empty_query_prioritizes_provider_overview_with_sub_badges() {
        let mut specs = vec![
            ("agy".to_string(), "[SUB] Antigravity CLI · pro".to_string()),
            ("zcode".to_string(), "[SUB] ZCode · glm-4.7".to_string()),
            (
                "claude".to_string(),
                "[SUB] Claude Code · sonnet".to_string(),
            ),
            (
                "glm".to_string(),
                "[API] Zhipu GLM · glm-4.7 [UNSET]".to_string(),
            ),
        ];
        for i in 1..=20 {
            specs.push((format!("agy@m{i}"), format!("[SUB] Antigravity CLI · m{i}")));
        }

        let empty = match_slash_suggestions("/model ", &specs);
        let cmds: Vec<&str> = empty.iter().map(|s| s.display_cmd.as_str()).collect();
        assert_eq!(
            cmds,
            vec![
                "/model agy",
                "/model zcode",
                "/model claude",
                "/model glm",
                "/model reset",
            ]
        );
        assert!(empty[0].description_ru.starts_with("[SUB]"));
        assert!(empty[3].description_ru.starts_with("[API]"));

        let sub = match_slash_suggestions("/model sub", &specs);
        assert!(!sub.is_empty());
        assert!(sub.iter().all(|s| s.description_ru.contains("[SUB]")));
    }

    #[test]
    fn map_and_update_autocomplete_cleanly() {
        let ma = match_slash_suggestions("/ma", &[]);
        let ma_cmds: Vec<&str> = ma.iter().map(|s| s.display_cmd.as_str()).collect();
        assert_eq!(ma_cmds, vec!["/magi", "/map"]);

        let map_exact = match_slash_suggestions("/map", &[]);
        assert_eq!(map_exact.len(), 1);
        assert_eq!(map_exact[0].display_cmd, "/map");
        assert_eq!(map_exact[0].replacement, "/map");
        assert!(!map_exact[0].expects_arg);
        assert_eq!(apply_tab_autocomplete("/map", 0, &[]), Some("/map".into()));

        let up = match_slash_suggestions("/up", &[]);
        assert_eq!(up.len(), 1);
        assert_eq!(up[0].display_cmd, "/update");
        assert_eq!(up[0].replacement, "/update");
        assert!(!up[0].expects_arg);
        assert_eq!(
            apply_tab_autocomplete("/up", 0, &[]),
            Some("/update".into())
        );
    }

    #[test]
    fn resume_command_autocompletes() {
        let res = match_slash_suggestions("/res", &[]);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].display_cmd, "/resume");
        assert_eq!(res[0].replacement, "/resume");
        assert_eq!(res[0].args_hint, "[last|<id>]");
        assert!(!res[0].expects_arg);
        assert_eq!(
            apply_tab_autocomplete("/res", 0, &[]),
            Some("/resume".into())
        );
    }

    #[test]
    fn inter_session_slash_commands_autocomplete() {
        let _lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _restore = RestoreEnGuard;
        crate::i18n::set_active_lang("en");

        let ask = match_slash_suggestions("/as", &[]);
        assert_eq!(ask.len(), 1);
        assert_eq!(ask[0].display_cmd, "/ask");
        assert_eq!(ask[0].replacement, "/ask ");
        assert_eq!(ask[0].args_hint, "#<N> <query>");
        assert!(ask[0].expects_arg);
        assert_eq!(apply_tab_autocomplete("/as", 0, &[]), Some("/ask ".into()));

        let send = match_slash_suggestions("/sen", &[]);
        assert_eq!(send.len(), 1);
        assert_eq!(send[0].display_cmd, "/send");
        assert_eq!(send[0].replacement, "/send ");
        assert!(send[0].expects_arg);
        assert_eq!(
            apply_tab_autocomplete("/sen", 0, &[]),
            Some("/send ".into())
        );

        let share = match_slash_suggestions("/sha", &[]);
        assert_eq!(share.len(), 1);
        assert_eq!(share[0].display_cmd, "/share");
        assert_eq!(share[0].replacement, "/share ");
        assert_eq!(share[0].args_hint, "#<N> [note]");
        assert!(share[0].expects_arg);
        assert_eq!(
            apply_tab_autocomplete("/sha", 0, &[]),
            Some("/share ".into())
        );

        let relay = match_slash_suggestions("/rel", &[]);
        assert_eq!(relay.len(), 1);
        assert_eq!(relay[0].display_cmd, "/relay");
        assert_eq!(relay[0].replacement, "/relay ");
        assert_eq!(relay[0].args_hint, "#<N> [rounds] <topic>");
        assert!(relay[0].expects_arg);
        assert_eq!(
            apply_tab_autocomplete("/rel", 0, &[]),
            Some("/relay ".into())
        );
    }

    #[test]
    fn lang_slash_command_switches_descriptions_en_and_ru() {
        let _lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _restore = RestoreEnGuard;
        crate::i18n::set_active_lang("en");

        let la = match_slash_suggestions("/la", &[]);
        assert_eq!(la.len(), 1);
        assert_eq!(la[0].display_cmd, "/lang");
        assert_eq!(la[0].args_hint, "[en|ru]");
        assert_eq!(apply_tab_autocomplete("/la", 0, &[]), Some("/lang".into()));
        assert_eq!(
            apply_tab_autocomplete("/lang", 0, &[]),
            Some("/lang ".into())
        );

        let lang_args = match_slash_suggestions("/lang ", &[]);
        assert_eq!(lang_args.len(), 2);
        assert_eq!(lang_args[0].replacement, "/lang en");
        assert_eq!(lang_args[1].replacement, "/lang ru");

        let help_en = match_slash_suggestions("/help", &[]);
        assert_eq!(help_en[0].description_ru, "Show command and hotkey help");
        let ask_en = match_slash_suggestions("/ask", &[]);
        assert_eq!(ask_en[0].args_hint, "#<N> <query>");
        let reset_en = match_slash_suggestions("/model reset", &[]);
        assert!(reset_en[0]
            .description_ru
            .contains("Restore current session"));

        crate::i18n::set_active_lang("ru");
        let help_ru = match_slash_suggestions("/help", &[]);
        assert_eq!(
            help_ru[0].description_ru,
            "Показать справку по командам и хоткеям"
        );
        let ask_ru = match_slash_suggestions("/ask", &[]);
        assert_eq!(ask_ru[0].args_hint, "#<N> <запрос>");
        let reset_ru = match_slash_suggestions("/model reset", &[]);
        assert!(reset_ru[0]
            .description_ru
            .contains("Вернуть текущую сессию"));

        crate::i18n::set_active_lang("en");
        assert_eq!(
            match_slash_suggestions("/help", &[])[0].description_ru,
            "Show command and hotkey help"
        );
    }

    #[test]
    fn swarm_slash_command_autocompletes() {
        let _lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _restore = RestoreEnGuard;
        crate::i18n::set_active_lang("en");

        let sw = match_slash_suggestions("/sw", &[]);
        assert_eq!(sw.len(), 1);
        assert_eq!(sw[0].display_cmd, "/swarm");
        assert_eq!(sw[0].replacement, "/swarm ");
        assert_eq!(sw[0].args_hint, "<task>");
        assert!(sw[0].expects_arg);
        assert!(sw[0].description_ru.contains("ORCHESTRATOR"));
        assert_eq!(
            apply_tab_autocomplete("/sw", 0, &[]),
            Some("/swarm ".into())
        );

        crate::i18n::set_active_lang("ru");
        let sw_ru = match_slash_suggestions("/sw", &[]);
        assert_eq!(sw_ru[0].args_hint, "<задача>");
        assert!(sw_ru[0].description_ru.contains("ИСПОЛНИТЕЛЬ"));
    }
}

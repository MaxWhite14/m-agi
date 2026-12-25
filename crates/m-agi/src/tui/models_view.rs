//! `3:SETTINGS -> 4:MODELS`: orchestration role assignment list + 3-level model/provider picker + FTS5 recall viewer.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::config::OrchestrationRole;
use crate::i18n::{active_lang, tr, UiLang};
use crate::provider::ProviderStatus;
use crate::ProviderCategory;

use super::state::{ghost_hint_suffix, model_folder_defs, ModelSearchHit, ModelsNav, UiModel};
use super::theme::{self, ThemePalette};

/// Draws `3:SETTINGS -> 4:MODELS`: either the 9-role routing list or the 3-level model picker for a role.
pub fn draw_settings_models(frame: &mut Frame, area: Rect, model: &UiModel) {
    if let Some(role) = model.models_assign_role {
        draw_models_picker(frame, area, model, role);
    } else {
        draw_role_list(frame, area, model);
    }
}

fn role_group_title(role: OrchestrationRole) -> &'static str {
    match role {
        OrchestrationRole::Head => tr("HEAD", "ГОЛОВА"),
        OrchestrationRole::Orchestrator
        | OrchestrationRole::Scout
        | OrchestrationRole::Developer
        | OrchestrationRole::Checker
        | OrchestrationRole::Reviewer => tr("WORKERS", "ВОРКЕРЫ"),
        OrchestrationRole::Melchior | OrchestrationRole::Balthasar | OrchestrationRole::Casper => {
            "MAGI"
        }
    }
}

fn role_description(role: OrchestrationRole) -> &'static str {
    let en = match role {
        OrchestrationRole::Head => "Head: leads dialogue, plans, and accepts the final result",
        OrchestrationRole::Orchestrator => {
            "Orchestrator: splits the task into atoms and dispatches workers"
        }
        OrchestrationRole::Scout => "Scout: codebase and web search, facts with path:line",
        OrchestrationRole::Developer => "Developer: implements one brief within its assigned files",
        OrchestrationRole::Checker => "Checker: runs checks and delivers Passed/Failed verdict",
        OrchestrationRole::Reviewer => "Reviewer: independent review of the final diff",
        OrchestrationRole::Melchior => "MAGI node: correctness, invariants, and edge cases",
        OrchestrationRole::Balthasar => "MAGI node: security, risks, and resilience",
        OrchestrationRole::Casper => "MAGI node: simplicity, YAGNI, and maintenance cost",
    };
    tr(en, role.description_ru())
}

fn folder_description(cat: ProviderCategory, ru_fallback: &'static str) -> &'static str {
    let en = match cat {
        ProviderCategory::SubscriptionCli => {
            "CLI subscriptions (agy, codex, zcode, claude, opencode, gemini, hermes)"
        }
        ProviderCategory::ApiToken => {
            "Cloud APIs by key (OpenRouter, OpenAI, Anthropic, Gemini, DeepSeek, GLM)"
        }
        ProviderCategory::LocalModel => "Local servers (Ollama, vLLM, NVIDIA Triton, llama.cpp)",
    };
    tr(en, ru_fallback)
}

fn is_worker_role(role: OrchestrationRole) -> bool {
    matches!(
        role,
        OrchestrationRole::Orchestrator
            | OrchestrationRole::Scout
            | OrchestrationRole::Developer
            | OrchestrationRole::Checker
            | OrchestrationRole::Reviewer
    )
}

fn resolved_role_display(model: &UiModel, role: OrchestrationRole) -> (String, String, bool) {
    let spec = model.config.role_spec(role);
    match model.config.resolve_role(role) {
        Some(p) => (p.id, p.model, true),
        None => (
            if spec.trim().is_empty() {
                "unset".to_string()
            } else {
                spec
            },
            "unassigned".to_string(),
            false,
        ),
    }
}

fn draw_role_list(frame: &mut Frame, area: Rect, model: &UiModel) {
    let pal = theme::palette();
    let cols =
        Layout::horizontal([Constraint::Percentage(54), Constraint::Percentage(46)]).split(area);

    let mut items: Vec<ListItem<'static>> = Vec::new();
    let mut role_visual_rows: Vec<usize> = Vec::with_capacity(OrchestrationRole::ALL.len());
    let mut last_group = "";
    for &role in &OrchestrationRole::ALL {
        let group = role_group_title(role);
        if group != last_group {
            last_group = group;
            items.push(ListItem::new(Line::styled(
                format!("── {group} ──"),
                Style::default()
                    .fg(pal.amber)
                    .add_modifier(Modifier::BOLD | Modifier::DIM),
            )));
        }
        role_visual_rows.push(items.len());
        let (pid, mdl, ok) = resolved_role_display(model, role);
        let inherited = model.config.role_is_inherited(role);
        let model_color = if !ok {
            pal.crimson
        } else if inherited {
            pal.steel
        } else {
            pal.neon_green
        };
        let mut spans = vec![
            Span::styled(
                format!("  {:<12}  ", role.label()),
                Style::default().fg(pal.cyan).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("{pid} · {mdl}"), Style::default().fg(model_color)),
        ];
        if inherited {
            spans.push(Span::styled(
                " (= HEAD)",
                Style::default().fg(pal.steel).add_modifier(Modifier::DIM),
            ));
        }
        items.push(ListItem::new(Line::from(spans)));
    }

    let role_idx = model
        .settings_role_cursor
        .min(OrchestrationRole::ALL.len().saturating_sub(1));
    let selected = role_visual_rows.get(role_idx).copied();
    let mut list_state = ListState::default().with_selected(selected);
    let left_list = List::new(items)
        .block(theme::thick_block(
            tr(
                " 4:MODELS // ORCHESTRATION ROLES (ENTER:SELECT) ",
                " 4:MODELS // РОЛИ ОРКЕСТРАЦИИ (ENTER:ВЫБРАТЬ) ",
            ),
            pal.amber,
        ))
        .highlight_style(
            Style::default()
                .fg(pal.dark_bg)
                .bg(pal.amber)
                .add_modifier(Modifier::BOLD),
        );
    frame.render_stateful_widget(left_list, cols[0], &mut list_state);

    let role = OrchestrationRole::ALL[role_idx];
    let spec = model.config.role_spec(role);
    let (pid, mdl, _) = resolved_role_display(model, role);
    let inherited = model.config.role_is_inherited(role);
    let mode_line = if inherited {
        (
            tr(
                "Inheritance : inherits from HEAD (= HEAD)",
                "Наследование: наследует от HEAD (= HEAD)",
            ),
            pal.steel,
        )
    } else if role == OrchestrationRole::Head {
        (
            tr(
                "Assignment  : active chat model (HEAD)",
                "Назначение  : активная модель чата (HEAD)",
            ),
            pal.neon_green,
        )
    } else if is_worker_role(role) {
        (
            tr(
                "Assignment  : explicit worker model",
                "Назначение  : явная модель воркера",
            ),
            pal.neon_green,
        )
    } else {
        (
            tr(
                "Assignment  : MAGI consensus node",
                "Назначение  : узел консенсуса MAGI",
            ),
            pal.neon_green,
        )
    };

    let mut detail = vec![
        Line::styled(
            format!("{}  [{}]", role.label(), role_group_title(role)),
            Style::default().fg(pal.amber).add_modifier(Modifier::BOLD),
        ),
        Line::raw(role_description(role)),
        Line::raw(""),
        Line::styled(
            format!(
                "{}: {}",
                tr("Current spec ", "Текущий spec "),
                if spec.trim().is_empty() {
                    tr("(unset)", "(не задан)")
                } else {
                    spec.as_str()
                }
            ),
            Style::default().fg(pal.cyan),
        ),
        Line::styled(
            format!("{}: {pid} · {mdl}", tr("Provider     ", "Провайдер    ")),
            Style::default().fg(pal.gold),
        ),
        Line::styled(mode_line.0, Style::default().fg(mode_line.1)),
    ];
    if role == OrchestrationRole::Head {
        detail.push(Line::styled(
            tr(
                "Default model for new sessions (/model in chat switches the current session only)",
                "Базовая модель для новых сессий (в чате /model меняет модель только текущей сессии)",
            ),
            Style::default().fg(pal.steel),
        ));
    }
    detail.extend([
        Line::raw(""),
        Line::styled(
            tr("[Enter] Select model", "[Enter] Выбрать модель"),
            Style::default().fg(pal.gold),
        ),
        Line::styled(
            tr(
                "[Backspace/Del] Inherit from HEAD (workers only)",
                "[Backspace/Del] Наследовать от HEAD (только воркеры)",
            ),
            Style::default().fg(pal.gold),
        ),
        Line::styled(
            tr("[r] Sync models", "[r] Синхронизировать модели"),
            Style::default().fg(pal.gold),
        ),
    ]);
    frame.render_widget(
        Paragraph::new(detail)
            .block(theme::thick_block(" ROLE INSPECTOR ", pal.cyan))
            .wrap(Wrap { trim: false }),
        cols[1],
    );
}

fn draw_models_picker(frame: &mut Frame, area: Rect, model: &UiModel, role: OrchestrationRole) {
    let ThemePalette {
        amber,
        neon_green,
        cyan,
        gold,
        steel,
        dark_bg,
        ..
    } = theme::palette();

    let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(5)]).split(area);
    let (picker_badge, picker_desc) = if model.models_assign_session {
        (
            match active_lang() {
                UiLang::En => format!(
                    " SELECT MODEL FOR SESSION #{} (DOES NOT CHANGE DEFAULT) ",
                    model.active_session_idx + 1
                ),
                UiLang::Ru => format!(
                    " ВЫБОР МОДЕЛИ ДЛЯ СЕССИИ #{} (НЕ МЕНЯЕТ БАЗОВУЮ) ",
                    model.active_session_idx + 1
                ),
            },
            tr(
                " — active model for this session only  [Esc/←: to roles]",
                " — активная модель только этой сессии  [Esc/←: к ролям]",
            )
            .to_string(),
        )
    } else {
        (
            format!(
                " {}{} ",
                tr("SELECT MODEL FOR ", "ВЫБОР МОДЕЛИ ДЛЯ "),
                role.label()
            ),
            format!(
                " — {}  {}",
                role_description(role),
                tr("[Esc/←: to roles]", "[Esc/←: к ролям]")
            ),
        )
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(picker_badge, theme::badge(amber)),
            Span::styled(picker_desc, Style::default().fg(cyan)),
        ])),
        rows[0],
    );

    let cols =
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).split(rows[1]);
    let role_spec = if model.models_assign_session {
        model.effective_chat_provider()
    } else {
        model.config.resolve_role(role)
    };

    let has_input_bar = model.models_search.is_some() || model.custom_model_input.is_some();
    let left_split = if has_input_bar {
        Layout::vertical([
            Constraint::Min(5),
            Constraint::Length(3),
            Constraint::Length(2),
        ])
        .split(cols[0])
    } else {
        Layout::vertical([Constraint::Min(5), Constraint::Length(2)]).split(cols[0])
    };

    let (title, items, selected, search_hits, custom_filtered) = if let Some(q) =
        &model.models_search
    {
        let hits = model.search_models_in_scope(q);
        let (title, items) = build_search_left_pane(model, role_spec.as_ref(), role, q, &hits);
        let selected = (!items.is_empty()).then(|| model.models_cursor.min(items.len() - 1));
        (title, items, selected, Some(hits), Vec::new())
    } else if let Some(buf) = &model.custom_model_input {
        if let ModelsNav::ProviderModels { provider_id, .. } = &model.models_nav {
            let filtered = model.filtered_models_for_provider(provider_id, buf);
            let title = format!(
                " {} // {provider_id} // CUSTOM & FILTER (←/ESC:BACK) ",
                role.label()
            );
            let mut items = provider_model_items(model, role_spec.as_ref(), provider_id, &filtered);
            let trimmed = buf.trim();
            if !trimmed.is_empty() && !filtered.iter().any(|m| m.eq_ignore_ascii_case(trimmed)) {
                let msg = match active_lang() {
                    UiLang::En => format!("  [+] New model ID: \"{trimmed}\" (Enter to save)"),
                    UiLang::Ru => {
                        format!("  [+] Новый ID модели: \"{trimmed}\" (Enter для сохранения)")
                    }
                };
                items.push(ListItem::new(Line::styled(
                    msg,
                    Style::default().fg(gold).add_modifier(Modifier::BOLD),
                )));
            } else if trimmed.is_empty() {
                items.push(ListItem::new(Line::styled(
                    tr(
                        "  [i] Enter custom model ID...",
                        "  [i] Ввести свой ID модели...",
                    ),
                    Style::default().fg(gold).add_modifier(Modifier::BOLD),
                )));
            }
            let selected = (!items.is_empty()).then(|| model.models_cursor.min(items.len() - 1));
            (title, items, selected, None, filtered)
        } else {
            let (title, items) = build_left_pane(model, role_spec.as_ref(), role);
            let selected = (!items.is_empty()).then(|| model.models_cursor.min(items.len() - 1));
            (title, items, selected, None, Vec::new())
        }
    } else {
        let (title, items) = build_left_pane(model, role_spec.as_ref(), role);
        let selected = (!items.is_empty()).then(|| model.models_cursor.min(items.len() - 1));
        (title, items, selected, None, Vec::new())
    };
    let mut state = ListState::default().with_selected(selected);

    let list = List::new(items)
        .block(theme::thick_block(title, cyan))
        .highlight_style(
            Style::default()
                .fg(dark_bg)
                .bg(amber)
                .add_modifier(Modifier::BOLD),
        );
    frame.render_stateful_widget(list, left_split[0], &mut state);

    if let Some(q) = &model.models_search {
        let hits = search_hits.as_deref().unwrap_or(&[]);
        let best = selected
            .and_then(|idx| hits.get(idx))
            .map_or("", |h| h.model.as_str());
        let ghost = ghost_hint_suffix(q, best);
        let mut bar_spans = vec![Span::styled(
            format!("> {q}"),
            Style::default().fg(amber).add_modifier(Modifier::BOLD),
        )];
        if !ghost.is_empty() {
            bar_spans.push(Span::styled(
                ghost,
                Style::default().fg(steel).add_modifier(Modifier::DIM),
            ));
        }
        bar_spans.push(Span::styled(
            "_ ",
            Style::default().fg(amber).add_modifier(Modifier::BOLD),
        ));
        bar_spans.push(Span::styled(
            format!("({} matches) ", hits.len()),
            Style::default().fg(cyan),
        ));
        bar_spans.push(Span::styled(
            "[Tab:Autocomplete · ↑↓:Pick · Enter:Select · Esc:Clear]",
            Style::default().fg(steel),
        ));
        let search_bar = Paragraph::new(Line::from(bar_spans))
            .block(theme::thick_block(" SEARCH & AUTOCOMPLETE [/] ", amber));
        frame.render_widget(search_bar, left_split[1]);
    } else if let Some(buf) = &model.custom_model_input {
        let best = selected
            .and_then(|idx| custom_filtered.get(idx))
            .map_or("", String::as_str);
        let ghost = ghost_hint_suffix(buf, best);
        let mut bar_spans = vec![
            Span::styled(
                "New model ID: > ",
                Style::default().fg(gold).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                buf.clone(),
                Style::default().fg(amber).add_modifier(Modifier::BOLD),
            ),
        ];
        if !ghost.is_empty() {
            bar_spans.push(Span::styled(
                ghost,
                Style::default().fg(steel).add_modifier(Modifier::DIM),
            ));
        }
        bar_spans.push(Span::styled(
            "_ ",
            Style::default().fg(amber).add_modifier(Modifier::BOLD),
        ));
        bar_spans.push(Span::styled(
            "[Tab:Autocomplete · Enter:Save · Esc:Cancel]",
            Style::default().fg(steel),
        ));
        let input_bar = Paragraph::new(Line::from(bar_spans)).block(theme::thick_block(
            " CUSTOM MODEL ID [Tab:Autocomplete] ",
            amber,
        ));
        frame.render_widget(input_bar, left_split[1]);
    }

    let hint_idx = left_split.len() - 1;
    frame.render_widget(
        Paragraph::new(vec![
            Line::styled(
                "[/] Search | [a] Auth/Key | [u] URL | [i] Custom",
                Style::default().fg(gold),
            ),
            Line::styled(
                "[Enter] Select | [r] Sync Live Models | [←/Esc] Back",
                Style::default().fg(gold),
            ),
        ]),
        left_split[hint_idx],
    );

    let focused = focused_provider_status(model, selected, search_hits.as_deref());
    let right_top_height = if focused.is_some() { 11 } else { 9 };
    let right_split =
        Layout::vertical([Constraint::Length(right_top_height), Constraint::Min(4)]).split(cols[1]);
    let head_display = match model.config.resolve_role(OrchestrationRole::Head) {
        Some(p) => format!("{} ({})", p.id, p.model),
        None => model.config.active_provider.clone(),
    };
    let mut routing_lines = vec![
        routing_line("MELCHIOR-1  (Arch) ", &model.config.council.melchior, model),
        routing_line(
            "BALTHASAR-2 (Sec)  ",
            &model.config.council.balthasar,
            model,
        ),
        routing_line("CASPER-3    (Scope)", &model.config.council.casper, model),
        Line::styled(
            format!("HEAD (Active Chat) -> {head_display}"),
            Style::default().fg(neon_green).add_modifier(Modifier::BOLD),
        ),
    ];
    if is_worker_role(role) {
        let (pid, mdl, _) = resolved_role_display(model, role);
        routing_lines.push(Line::styled(
            format!("TARGET {} -> {pid} ({mdl})", role.label()),
            Style::default().fg(gold).add_modifier(Modifier::BOLD),
        ));
    }
    if let Some(st) = focused {
        append_provider_detail_lines(&mut routing_lines, model, st);
    }
    let routing = Paragraph::new(routing_lines)
        .block(theme::thick_block(" MAGI COUNCIL ROUTING ", amber))
        .wrap(Wrap { trim: false });
    frame.render_widget(routing, right_split[0]);

    let mut recall_lines = Vec::new();
    if !model.recall_query.trim().is_empty() {
        recall_lines.push(Line::styled(
            format!("Query: {}", model.recall_query),
            Style::default().fg(gold),
        ));
    }
    if model.recall_hits.is_empty() {
        recall_lines.push(Line::styled(
            "No FTS5 recall hits loaded. Run `/recall <query>` in Chat.",
            Style::default().fg(steel),
        ));
    } else {
        for hit in &model.recall_hits {
            recall_lines.push(Line::from(vec![
                Span::styled(
                    format!("#{} [{}] ", hit.id, hit.source_label),
                    Style::default().fg(neon_green).add_modifier(Modifier::BOLD),
                ),
                Span::styled(hit.snippet.clone(), Style::default().fg(steel)),
            ]));
        }
    }
    let recall_box = Paragraph::new(recall_lines)
        .block(theme::thick_block(
            " SQLITE FTS5 MEMORY RECALL ",
            neon_green,
        ))
        .wrap(Wrap { trim: false });
    frame.render_widget(recall_box, right_split[1]);

    if let Some(ref m) = model.api_key_input {
        draw_api_key_modal(frame, area, m);
    }
    if let Some(ref m) = model.base_url_input {
        draw_base_url_modal(frame, area, m);
    }
}

fn provider_model_items(
    model: &UiModel,
    active_spec: Option<&crate::config::ProviderProfile>,
    provider_id: &str,
    models: &[String],
) -> Vec<ListItem<'static>> {
    let ThemePalette {
        amber,
        neon_green,
        cyan,
        ..
    } = theme::palette();
    let profile = model.config.provider(provider_id).or_else(|| {
        model
            .providers
            .iter()
            .find(|st| st.profile.id == *provider_id)
            .map(|st| &st.profile)
    });
    models
        .iter()
        .map(|m| {
            let is_active = match active_spec {
                Some(ap) if ap.id == *provider_id => ap.model == *m,
                _ => profile.is_some_and(|p| p.model == *m),
            };
            let mark = if is_active { "* " } else { "  " };
            let color = if is_active { neon_green } else { cyan };
            ListItem::new(Line::from(vec![
                Span::styled(
                    mark,
                    Style::default().fg(amber).add_modifier(Modifier::BOLD),
                ),
                Span::styled(m.clone(), Style::default().fg(color)),
            ]))
        })
        .collect()
}

fn build_search_left_pane(
    model: &UiModel,
    active_spec: Option<&crate::config::ProviderProfile>,
    role: OrchestrationRole,
    query: &str,
    hits: &[ModelSearchHit],
) -> (String, Vec<ListItem<'static>>) {
    let ThemePalette {
        amber,
        neon_green,
        cyan,
        crimson,
        gold,
        steel,
        ..
    } = theme::palette();
    match &model.models_nav {
        ModelsNav::Folders | ModelsNav::Providers(_) => {
            let title = match &model.models_nav {
                ModelsNav::Folders => format!(
                    " {}{} // SEARCH ALL (ENTER:SELECT · ESC:CLEAR) ",
                    tr("SELECT MODEL FOR ", "ВЫБОР МОДЕЛИ ДЛЯ "),
                    role.label()
                ),
                ModelsNav::Providers(cat) => {
                    let folder_name = model_folder_defs()
                        .into_iter()
                        .find(|(c, _, _)| c == cat)
                        .map_or("PROVIDERS", |(_, name, _)| name);
                    format!(
                        " {} // SEARCH {folder_name} (ENTER:SELECT · ESC:CLEAR) ",
                        role.label()
                    )
                }
                ModelsNav::ProviderModels { .. } => unreachable!(),
            };
            if hits.is_empty() {
                return (
                    title,
                    vec![ListItem::new(Line::styled(
                        tr(
                            "  No matches — press [i] on a provider for a custom ID or [Esc] to clear",
                            "  Нет совпадений — нажмите [i] на провайдере для кастомного ID или [Esc] сброс",
                        ),
                        Style::default().fg(steel),
                    ))],
                );
            }
            let sel = model.models_cursor.min(hits.len() - 1);
            let items = hits
                .iter()
                .enumerate()
                .map(|(idx, hit)| {
                    let is_active = active_spec
                        .is_some_and(|ap| ap.id == hit.provider_id && ap.model == hit.model);
                    let mark = if is_active { "* " } else { "  " };
                    let (badge_str, badge_col) = if hit.ready {
                        ("[READY] ", neon_green)
                    } else {
                        ("[UNSET] ", crimson)
                    };
                    let model_col = if idx == sel || is_active {
                        neon_green
                    } else {
                        gold
                    };
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            mark,
                            Style::default().fg(amber).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(badge_str, Style::default().fg(badge_col)),
                        Span::styled(
                            hit.provider_id.clone(),
                            Style::default().fg(cyan).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(" · ", Style::default().fg(steel)),
                        Span::styled(hit.model.clone(), Style::default().fg(model_col)),
                    ]))
                })
                .collect();
            (title, items)
        }
        ModelsNav::ProviderModels { provider_id, .. } => {
            let title = format!(
                " {} // {provider_id} // SEARCH (ENTER:SELECT · ESC:CLEAR) ",
                role.label()
            );
            let hit_models: Vec<String> = hits.iter().map(|h| h.model.clone()).collect();
            let mut items = provider_model_items(model, active_spec, provider_id, &hit_models);
            let q_trimmed = query.trim();
            if !q_trimmed.is_empty()
                && !hits.iter().any(|h| h.model.eq_ignore_ascii_case(q_trimmed))
            {
                let msg = match active_lang() {
                    UiLang::En => format!("  [+] Use custom model ID: \"{q_trimmed}\""),
                    UiLang::Ru => format!("  [+] Использовать свой ID модели: \"{q_trimmed}\""),
                };
                items.push(ListItem::new(Line::styled(
                    msg,
                    Style::default().fg(gold).add_modifier(Modifier::BOLD),
                )));
            }
            (title, items)
        }
    }
}

fn build_left_pane(
    model: &UiModel,
    active_spec: Option<&crate::config::ProviderProfile>,
    role: OrchestrationRole,
) -> (String, Vec<ListItem<'static>>) {
    let ThemePalette {
        amber,
        neon_green,
        cyan,
        crimson,
        gold,
        steel,
        ..
    } = theme::palette();
    match &model.models_nav {
        ModelsNav::Folders => {
            let items = model_folder_defs()
                .into_iter()
                .map(|(cat, folder_name, desc)| {
                    let (_, cat_color) = theme::category_badge(cat);
                    let in_cat: Vec<_> = model
                        .providers
                        .iter()
                        .filter(|st| st.profile.category == cat)
                        .collect();
                    let ready = in_cat.iter().filter(|st| st.ready).count();
                    let total = in_cat.len();
                    let active_mark = if active_spec.is_some_and(|p| p.category == cat) {
                        "* "
                    } else {
                        "  "
                    };
                    let unit = if cat == ProviderCategory::LocalModel {
                        "ONLINE"
                    } else {
                        "READY"
                    };
                    let count_color = if ready > 0 { neon_green } else { crimson };
                    ListItem::new(Line::from(vec![
                        Span::styled(
                            active_mark,
                            Style::default().fg(amber).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("[{folder_name}] "),
                            Style::default().fg(cat_color).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("({ready}/{total} {unit}) "),
                            Style::default().fg(count_color),
                        ),
                        Span::styled(
                            format!("— {}", folder_description(cat, desc)),
                            Style::default().fg(steel),
                        ),
                    ]))
                })
                .collect();
            (
                format!(
                    " {}{} // FOLDERS (ENTER/→:OPEN) ",
                    tr("SELECT MODEL FOR ", "ВЫБОР МОДЕЛИ ДЛЯ "),
                    role.label()
                ),
                items,
            )
        }
        ModelsNav::Providers(cat) => {
            let folder_name = model_folder_defs()
                .into_iter()
                .find(|(c, _, _)| c == cat)
                .map_or("PROVIDERS", |(_, name, _)| name);
            let title = format!(
                " {} // {folder_name} (ENTER/→:MODELS · ←/ESC:BACK) ",
                role.label()
            );
            let items = model
                .providers
                .iter()
                .filter(|st| st.profile.category == *cat)
                .map(|st| {
                    let active_mark = if active_spec.is_some_and(|p| p.id == st.profile.id) {
                        "* "
                    } else {
                        "  "
                    };
                    let (status_tag, status_color) = if st.ready {
                        ("ONLINE/READY", neon_green)
                    } else {
                        ("OFFLINE/UNSET", crimson)
                    };
                    let mut spans = vec![
                        Span::styled(
                            active_mark,
                            Style::default().fg(amber).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("[{status_tag}] "),
                            Style::default().fg(status_color),
                        ),
                        Span::styled(
                            format!("{} ", st.profile.label),
                            Style::default().fg(cyan).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(format!("{} ", st.profile.model), Style::default().fg(gold)),
                        Span::styled(
                            format!("({} models)", st.profile.available_models.len()),
                            Style::default().fg(steel),
                        ),
                    ];
                    match st.profile.category {
                        ProviderCategory::ApiToken => {
                            if let Some(src) = crate::config::api_key_source_label(&st.profile) {
                                spans.push(Span::styled(
                                    format!(" [{src}]"),
                                    Style::default().fg(neon_green).add_modifier(Modifier::DIM),
                                ));
                            } else {
                                spans.push(Span::styled(
                                    " [a: API Key]",
                                    Style::default().fg(gold).add_modifier(Modifier::DIM),
                                ));
                            }
                        }
                        ProviderCategory::SubscriptionCli => {
                            if st.ready {
                                spans.push(Span::styled(
                                    " [a: Login]",
                                    Style::default().fg(neon_green).add_modifier(Modifier::DIM),
                                ));
                            } else {
                                spans.push(Span::styled(
                                    " [a: Install hint]",
                                    Style::default().fg(steel).add_modifier(Modifier::DIM),
                                ));
                            }
                        }
                        ProviderCategory::LocalModel => {
                            if let Some(url) = &st.profile.base_url {
                                spans.push(Span::styled(
                                    format!(" {url} [u: URL]"),
                                    Style::default().fg(steel).add_modifier(Modifier::DIM),
                                ));
                            }
                        }
                    }
                    ListItem::new(Line::from(spans))
                })
                .collect();
            (title, items)
        }
        ModelsNav::ProviderModels {
            category: _,
            provider_id,
        } => {
            let title = format!(
                " {} // {provider_id} // SELECT MODEL (←/ESC:BACK) ",
                role.label()
            );
            let models: Vec<String> = model
                .config
                .provider(provider_id)
                .or_else(|| {
                    model
                        .providers
                        .iter()
                        .find(|st| st.profile.id == *provider_id)
                        .map(|st| &st.profile)
                })
                .map(|p| p.available_models.clone())
                .unwrap_or_default();
            let mut items = provider_model_items(model, active_spec, provider_id, &models);
            items.push(ListItem::new(Line::styled(
                tr(
                    "  [i] Enter custom model ID...",
                    "  [i] Ввести свой ID модели...",
                ),
                Style::default().fg(gold).add_modifier(Modifier::BOLD),
            )));
            (title, items)
        }
    }
}

fn routing_line(label: &str, provider_spec: &str, model: &UiModel) -> Line<'static> {
    let pal = theme::palette();
    let (display_id, model_name) = match model.config.resolve_provider_spec(provider_spec) {
        Some(p) => (p.id, p.model),
        None => (provider_spec.to_string(), "unassigned".to_string()),
    };
    Line::from(vec![
        Span::styled(format!("{label} -> "), Style::default().fg(pal.amber)),
        Span::styled(
            format!("{display_id} ({model_name})"),
            Style::default().fg(pal.cyan),
        ),
    ])
}

fn focused_provider_status<'a>(
    model: &'a UiModel,
    selected: Option<usize>,
    search_hits: Option<&[ModelSearchHit]>,
) -> Option<&'a ProviderStatus> {
    match &model.models_nav {
        ModelsNav::Folders => None,
        ModelsNav::Providers(cat) => {
            if let Some(hits) = search_hits {
                let hit = selected.and_then(|idx| hits.get(idx))?;
                return model
                    .providers
                    .iter()
                    .find(|st| st.profile.id == hit.provider_id);
            }
            let cat_providers: Vec<&ProviderStatus> = model
                .providers
                .iter()
                .filter(|st| st.profile.category == *cat)
                .collect();
            let idx = selected?;
            cat_providers.get(idx).copied()
        }
        ModelsNav::ProviderModels { provider_id, .. } => model
            .providers
            .iter()
            .find(|st| st.profile.id == *provider_id),
    }
}

fn append_provider_detail_lines(
    lines: &mut Vec<Line<'static>>,
    model: &UiModel,
    st: &ProviderStatus,
) {
    let pal = theme::palette();
    let profile = model.config.provider(&st.profile.id).unwrap_or(&st.profile);
    match profile.category {
        ProviderCategory::ApiToken => {
            let url = profile.base_url.as_deref().unwrap_or("—");
            lines.push(Line::styled(
                format!("URL: {url}"),
                Style::default().fg(pal.cyan),
            ));
            let (key_text, key_color) = match crate::config::api_key_source_label(profile) {
                Some(src) => (format!("Key: {src}"), pal.neon_green),
                None => (
                    tr("Key: unset (press [a])", "Key: не задан (нажми [a])").to_string(),
                    pal.gold,
                ),
            };
            lines.push(Line::styled(key_text, Style::default().fg(key_color)));
        }
        ProviderCategory::SubscriptionCli => {
            let binary = profile.cli_binary.as_deref().unwrap_or(&profile.id);
            if st.ready {
                lines.push(Line::styled(
                    format!(
                        "CLI: {binary} · [a] {}",
                        tr("interactive login", "интерактивный вход")
                    ),
                    Style::default().fg(pal.neon_green),
                ));
            } else {
                let (_, install_hint) = crate::config::subscription_auth_spec(&profile.id);
                lines.push(Line::styled(
                    format!("CLI: {binary} · {install_hint}"),
                    Style::default().fg(pal.steel),
                ));
            }
        }
        ProviderCategory::LocalModel => {
            let url = profile.base_url.as_deref().unwrap_or("—");
            lines.push(Line::styled(
                format!("URL: {url} · [u] {}", tr("edit", "изменить")),
                Style::default().fg(pal.cyan),
            ));
        }
    }
}

fn centered_modal_rect(area: Rect, max_w: u16, height: u16) -> Option<Rect> {
    let w = area.width.saturating_sub(6).clamp(36, max_w);
    let h = height.min(area.height.saturating_sub(2)).max(6);
    if area.width < 36 || area.height < 6 {
        return None;
    }
    Some(Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + (area.height.saturating_sub(h)) / 2,
        w,
        h,
    ))
}

fn draw_api_key_modal(frame: &mut Frame, area: Rect, modal: &super::state::ApiKeyInputModal) {
    let Some(popup) = centered_modal_rect(area, 86, 10) else {
        return;
    };
    let pal = theme::palette();
    frame.render_widget(Clear, popup);

    let aliases = crate::config::api_key_env_aliases(&modal.env_var);
    let env_display = if aliases.is_empty() {
        modal.env_var.clone()
    } else {
        aliases.join(" / ")
    };
    let input_preview = if modal.buffer.is_empty() {
        tr(
            "> (type or paste key with Ctrl+V)_",
            "> (введите или вставьте ключ Ctrl+V)_",
        )
        .to_string()
    } else {
        format!(
            "> {} ({} chars)_",
            crate::config::mask_api_key(&modal.buffer),
            modal.buffer.chars().count()
        )
    };
    let input_color = if modal.buffer.is_empty() {
        pal.steel
    } else {
        pal.neon_green
    };
    let lines = vec![
        Line::styled(
            format!(
                "{}: {} ({env_display})",
                tr("Provider", "Провайдер"),
                modal.provider_label
            ),
            Style::default().fg(pal.cyan).add_modifier(Modifier::BOLD),
        ),
        Line::styled(
            tr(
                "Storage : ~/.config/m-agi/secrets.toml (mode 0600, gitignored)",
                "Хранение : ~/.config/m-agi/secrets.toml (права 0600, не в git)",
            ),
            Style::default().fg(pal.steel),
        ),
        Line::raw(""),
        Line::styled(
            input_preview,
            Style::default()
                .fg(input_color)
                .add_modifier(Modifier::BOLD),
        ),
        Line::raw(""),
        Line::styled(
            tr(
                "[Ctrl+V] Paste · [Enter] Save (empty = delete) · [Esc] Cancel",
                "[Ctrl+V] Вставить · [Enter] Сохранить (пустой = удалить) · [Esc] Отмена",
            ),
            Style::default().fg(pal.gold),
        ),
    ];
    let title = format!(" API KEY // {} ", modal.provider_id);
    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::thick_block(title, pal.gold))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

fn draw_base_url_modal(frame: &mut Frame, area: Rect, modal: &super::state::BaseUrlInputModal) {
    let presets = crate::config::base_url_presets(&modal.provider_id);
    let height = if !presets.is_empty() { 10 } else { 9 };
    let Some(popup) = centered_modal_rect(area, 86, height) else {
        return;
    };
    let pal = theme::palette();
    frame.render_widget(Clear, popup);

    let mut lines = vec![
        Line::styled(
            format!("{}: {}", tr("Provider", "Провайдер"), modal.provider_label),
            Style::default().fg(pal.cyan).add_modifier(Modifier::BOLD),
        ),
        Line::raw(""),
        Line::styled(
            format!("> {}_", modal.buffer),
            Style::default().fg(pal.amber).add_modifier(Modifier::BOLD),
        ),
        Line::raw(""),
    ];
    if !presets.is_empty() {
        let hint = match modal.provider_id.as_str() {
            "glm" => tr(
                "[Tab] Presets: api.z.ai · api.z.ai/coding · open.bigmodel.cn",
                "[Tab] Пресеты: api.z.ai · api.z.ai/coding · open.bigmodel.cn",
            ),
            "kimi-api" => tr(
                "[Tab] Presets: api.moonshot.ai · api.kimi.com/coding · api.moonshot.cn",
                "[Tab] Пресеты: api.moonshot.ai · api.kimi.com/coding · api.moonshot.cn",
            ),
            "qwen-api" => tr(
                "[Tab] Presets: dashscope-intl · dashscope.cn · coding-intl",
                "[Tab] Пресеты: dashscope-intl · dashscope.cn · coding-intl",
            ),
            "deepseek" => tr(
                "[Tab] Presets: api.deepseek.com/v1 · api.deepseek.com/beta",
                "[Tab] Пресеты: api.deepseek.com/v1 · api.deepseek.com/beta",
            ),
            _ => tr(
                "[Tab] Cycle Base URL presets",
                "[Tab] Переключить пресеты Base URL",
            ),
        };
        lines.push(Line::styled(hint, Style::default().fg(pal.neon_green)));
    }
    lines.push(Line::styled(
        tr(
            "[Ctrl+V] Paste · [Enter] Save · [Esc] Cancel",
            "[Ctrl+V] Вставить · [Enter] Сохранить · [Esc] Отмена",
        ),
        Style::default().fg(pal.gold),
    ));
    let title = format!(" BASE URL // {} ", modal.provider_id);
    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::thick_block(title, pal.cyan))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

//! Chat screen input, slash commands, clipboard/paste/mouse handlers, and shell confirmation modal.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use tokio::sync::mpsc;

use crate::config::{OrchestrationRole, ProviderProfile};
use crate::context::{ContextEngine, PreparedPrompt};
use crate::council;
use crate::media::{
    copy_text_to_clipboard, expand_path_str, extract_pasted_image_paths, load_image_attachment,
    paste_image_from_clipboard, read_clipboard_any, ClipboardContent,
};
use crate::memory::MemoryStore;
use crate::provider::{self, set_idle_timeout_secs};
use crate::{MessageRole, ProviderCategory, StreamEvent};

use super::super::shortcuts::{ChatAction, MatchOutcome, ShortcutBinding};
use super::super::state::{ActiveScreen, NavFocus, SettingsTab, UiModel, MAX_CHAT_SESSIONS};
use super::super::theme::{CRIMSON, CYAN, GOLD, NEON_GREEN};
use super::super::{RuntimeBgEvent, RuntimeState, TurnAccum};

pub(super) fn clear_chat_history_with_memory(
    model: &mut UiModel,
    ctx: &ContextEngine,
    rt: &mut RuntimeState,
    memory: Option<&MemoryStore>,
) {
    if let Some(mem) = memory {
        super::sessions::persist_active_session(model, ctx, mem);
    }
    if let Some(ab) = rt.chat_abort.take() {
        ab.abort();
    }
    rt.turn_seq = rt.turn_seq.wrapping_add(1);
    rt.accum = TurnAccum::default();
    super::super::clear_live_turn_progress(model);
    model.live_thinking_full.clear();
    model.chat_thoughts.clear();
    model.streaming = false;
    model.shell_running = false;
    model.swarm_running = false;
    model.pending_swarm_plan = None;
    model.shell_output_lines.clear();
    model.shell_overflow_lines = 0;
    model.chat_log.clear();
    model.chips.clear();
    model.next_image_idx = 1;
    model.next_paste_idx = 1;
    model.chat_sel_anchor = None;
    model.chat_sel_head = None;
    model.chat_mouse_dragging = false;
    model.chat_scroll = 0;
    model.sync_chat_scroll_targets();
    model.chat_follow_tail = true;
    model.active_persist_id = super::super::state::new_session_persist_id(model.active_session_uid);
    if let Some(slot) = model.sessions.get_mut(model.active_session_idx) {
        slot.persist_id = model.active_persist_id.clone();
    }
    model.status_msg = "CHAT CLEARED".into();
}

pub(super) fn handle_shell_confirm_modal_key(
    model: &mut UiModel,
    rt: &RuntimeState,
    key: KeyEvent,
) {
    let approve = match key.code {
        KeyCode::Left
        | KeyCode::Right
        | KeyCode::Tab
        | KeyCode::BackTab
        | KeyCode::Char('h' | 'l') => {
            if let Some(m) = model.shell_confirm_modal.as_mut() {
                m.choice_yes = !m.choice_yes;
            }
            return;
        }
        KeyCode::Char('y' | 'Y' | 'д' | 'Д') => true,
        KeyCode::Char('n' | 'N' | 'т' | 'Т') | KeyCode::Esc => false,
        KeyCode::Enter => model
            .shell_confirm_modal
            .as_ref()
            .is_some_and(|m| m.choice_yes),
        _ => return,
    };
    let Some(confirm) = model.shell_confirm_modal.take() else {
        return;
    };
    if approve {
        crate::tui::spawn_confirmed_shell_tool(rt.workspace.clone(), rt.bg_tx.clone(), confirm);
        model.status_msg = "SHELL COMMAND APPROVED".into();
    } else {
        crate::tui::reject_confirmed_shell_tool(&rt.bg_tx, confirm);
        model.status_msg = "SHELL COMMAND DENIED".into();
    }
}

pub(super) fn execute_chat_action(
    action: ChatAction,
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
) {
    match action {
        ChatAction::ClearInput => {
            super::super::input_edit::clear_input_buffer(model);
            model.status_msg = "INPUT CLEARED".into();
        }
        ChatAction::InsertNewline => {
            super::super::input_edit::insert_char_at_cursor(model, '\n');
        }
        ChatAction::DeleteWord => {
            super::super::input_edit::delete_word_left_at_cursor(model);
        }
        ChatAction::DeleteForward => {
            super::super::input_edit::delete_forward_at_cursor(model);
        }
        ChatAction::WordLeft => {
            super::super::input_edit::move_cursor_word_left(model);
        }
        ChatAction::WordRight => {
            super::super::input_edit::move_cursor_word_right(model);
        }
        ChatAction::LineHome => {
            if !model.input_buffer.is_empty() {
                super::super::input_edit::move_cursor_home(model);
            } else {
                model.chat_scroll = 0;
                model.sync_chat_scroll_targets();
                model.chat_follow_tail = model.chat_layout.borrow().max_scroll == 0;
            }
        }
        ChatAction::LineEnd => {
            if !model.input_buffer.is_empty() {
                super::super::input_edit::move_cursor_end(model);
            } else {
                model.chat_scroll = model.chat_layout.borrow().max_scroll;
                model.sync_chat_scroll_targets();
                model.chat_follow_tail = true;
            }
        }
        ChatAction::PasteClipboard => paste_from_os_clipboard(model),
        ChatAction::ToggleChips => toggle_recent_or_input_chips(model),
        ChatAction::ToggleThinking => {
            model.show_thinking = !model.show_thinking;
            let key_lbl = model
                .shortcuts
                .binding_for(ChatAction::ToggleThinking)
                .display();
            model.status_msg = if model.show_thinking {
                format!("THINKING: ON [{key_lbl}]")
            } else {
                format!("THINKING: OFF [{key_lbl}]")
            };
        }
        ChatAction::CopyChat => copy_selection_or_last_reply(model),
        ChatAction::ClearChat => {
            clear_chat_history_with_memory(model, ctx, rt, Some(memory.as_ref()))
        }
        ChatAction::CancelStream => {
            if model.chat_sel_anchor.is_some() {
                model.chat_sel_anchor = None;
                model.chat_sel_head = None;
                model.chat_mouse_dragging = false;
                model.status_msg = "SELECTION CLEARED".into();
            } else if model.shell_running {
                super::super::cancel_active_stream(model, rt);
            } else if !model.input_buffer.is_empty() {
                super::super::input_edit::clear_input_buffer(model);
            } else if model.pending_swarm_plan.is_some() && !model.streaming {
                model.pending_swarm_plan = None;
                model.status_msg = "SWARM PLAN CANCELLED".into();
            } else if model.streaming || model.swarm_running {
                super::super::cancel_active_stream(model, rt);
            }
        }
        ChatAction::CloseSession => {
            super::sessions::close_active_session_with_memory(model, ctx, rt, Some(memory.as_ref()))
        }
        ChatAction::NewSession => {
            let _ = super::sessions::create_new_session_with_memory(
                model,
                ctx,
                rt,
                Some(memory.as_ref()),
                None,
            );
        }
        ChatAction::PrevSession => {
            if model.sessions.len() > 1 {
                let prev = if model.active_session_idx == 0 {
                    model.sessions.len() - 1
                } else {
                    model.active_session_idx - 1
                };
                super::sessions::switch_or_create_session_with_memory(
                    model,
                    ctx,
                    rt,
                    Some(memory.as_ref()),
                    prev,
                );
            }
        }
        ChatAction::NextSession => {
            if model.sessions.len() > 1 {
                let next = (model.active_session_idx + 1) % model.sessions.len();
                super::sessions::switch_or_create_session_with_memory(
                    model,
                    ctx,
                    rt,
                    Some(memory.as_ref()),
                    next,
                );
            }
        }
        ChatAction::Session1
        | ChatAction::Session2
        | ChatAction::Session3
        | ChatAction::Session4
        | ChatAction::Session5
        | ChatAction::Session6
        | ChatAction::Session7
        | ChatAction::Session8
        | ChatAction::Session9 => {
            if let Some(idx) = action.session_index() {
                super::sessions::switch_or_create_session_with_memory(
                    model,
                    ctx,
                    rt,
                    Some(memory.as_ref()),
                    idx,
                );
            }
        }
    }
}

pub(super) fn handle_chat_key(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    key: KeyEvent,
) -> bool {
    let specs = model.provider_autocomplete_specs();
    let suggestions = super::super::slash::match_slash_suggestions(&model.input_buffer, &specs);
    if !suggestions.is_empty() && key.modifiers.is_empty() {
        match key.code {
            KeyCode::Tab => {
                if let Some(rep) = super::super::slash::apply_tab_autocomplete(
                    &model.input_buffer,
                    model.slash_cursor,
                    &specs,
                ) {
                    super::super::input_edit::replace_input_buffer(model, rep);
                    model.slash_cursor = 0;
                }
                return false;
            }
            KeyCode::Down => {
                model.slash_cursor = (model.slash_cursor + 1) % suggestions.len();
                return false;
            }
            KeyCode::Up => {
                model.slash_cursor = if model.slash_cursor == 0 {
                    suggestions.len() - 1
                } else {
                    model.slash_cursor - 1
                };
                return false;
            }
            KeyCode::Esc => {
                super::super::input_edit::clear_input_buffer(model);
                return false;
            }
            KeyCode::Enter => {
                let idx = model.slash_cursor.min(suggestions.len() - 1);
                let s = &suggestions[idx];
                if s.expects_arg
                    && !model.input_buffer.contains(' ')
                    && !(s.display_cmd == "/model" && model.input_buffer.trim() == "/model")
                {
                    super::super::input_edit::replace_input_buffer(model, s.replacement.clone());
                    model.slash_cursor = 0;
                    return false;
                }
                if !s.expects_arg && model.input_buffer.trim() != s.display_cmd {
                    super::super::input_edit::replace_input_buffer(model, s.replacement.clone());
                    model.slash_cursor = 0;
                }
                return submit_chat_input(model, memory, ctx, rt);
            }
            _ => {}
        }
    }
    let sh_hist = if model.is_shell_mode() && !model.shell_running {
        model.matching_shell_history()
    } else {
        Vec::new()
    };
    if !sh_hist.is_empty() && key.modifiers.is_empty() {
        let idx = model.slash_cursor.min(sh_hist.len() - 1);
        match key.code {
            KeyCode::Tab => {
                super::super::input_edit::replace_input_buffer(model, sh_hist[idx].clone());
                model.slash_cursor = 0;
                return false;
            }
            KeyCode::Down => {
                model.slash_cursor = (model.slash_cursor + 1) % sh_hist.len();
                return false;
            }
            KeyCode::Up => {
                model.slash_cursor = if model.slash_cursor == 0 {
                    sh_hist.len() - 1
                } else {
                    model.slash_cursor - 1
                };
                return false;
            }
            KeyCode::Enter
                if super::super::shell_exec::extract_bang_command(&model.input_buffer)
                    .is_some_and(|c| c.trim().is_empty()) =>
            {
                super::super::input_edit::replace_input_buffer(model, sh_hist[idx].clone());
                model.slash_cursor = 0;
                return false;
            }
            _ => {}
        }
    }
    match model.shortcuts.match_key(&mut model.pending_keys, key) {
        MatchOutcome::PendingPrefix => {
            let seq = ShortcutBinding {
                strokes: model.pending_keys.clone(),
            }
            .display();
            model.status_msg = format!("CHORD: {seq} …");
            return false;
        }
        MatchOutcome::Matched(action) => {
            execute_chat_action(action, model, memory, ctx, rt);
            return false;
        }
        MatchOutcome::NoMatch => {}
    }
    if model.pending_swarm_plan.is_some()
        && model.input_buffer.is_empty()
        && !model.streaming
        && key.modifiers.is_empty()
    {
        match key.code {
            KeyCode::Enter | KeyCode::Char('y' | 'Y' | 'д' | 'Д') => {
                approve_pending_swarm_plan(model, rt);
                return false;
            }
            KeyCode::Esc | KeyCode::Char('n' | 'N' | 'т' | 'Т') => {
                model.pending_swarm_plan = None;
                model.chat_log.push((
                    "SWARM".into(),
                    crate::i18n::tr("Swarm plan cancelled.", "План роя отменён.").into(),
                    GOLD,
                ));
                model.status_msg = "SWARM PLAN CANCELLED".into();
                return false;
            }
            _ => {}
        }
    }
    match key.code {
        KeyCode::Left if key.modifiers.is_empty() => {
            super::super::input_edit::move_cursor_left(model);
        }
        KeyCode::Right if key.modifiers.is_empty() => {
            super::super::input_edit::move_cursor_right(model);
        }
        KeyCode::Up => {
            if !super::super::input_edit::move_cursor_up_line(model)
                && !(key.modifiers.is_empty() && model.history_prev())
            {
                model.scroll_chat(-1);
            }
        }
        KeyCode::Down => {
            if !super::super::input_edit::move_cursor_down_line(model)
                && !(key.modifiers.is_empty() && model.history_next())
            {
                model.scroll_chat(1);
            }
        }
        KeyCode::Backspace => {
            super::super::input_edit::backspace_at_cursor(model);
        }
        KeyCode::Char('y')
            if key.modifiers.is_empty()
                && model.input_buffer.is_empty()
                && model.selected_chat_text().is_some() =>
        {
            copy_selection_or_last_reply(model);
        }
        KeyCode::Char(c)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            super::super::input_edit::insert_char_at_cursor(model, c);
        }
        KeyCode::PageUp => model.scroll_chat_smooth(-8),
        KeyCode::PageDown => model.scroll_chat_smooth(8),
        KeyCode::Enter if key.modifiers.is_empty() => {
            return submit_chat_input(model, memory, ctx, rt)
        }
        _ => {}
    }
    false
}

pub(super) fn handle_slash(
    prompt: &str,
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
) -> Option<bool> {
    match prompt {
        "/quit" | "/q" | "/exit" => return Some(true),
        "/settings" | "/setting" | "/config" => {
            model.screen = ActiveScreen::Settings;
            model.settings_tab = SettingsTab::Ctx;
            model.settings_cursor = 0;
            model.settings_drilled = None;
            model.models_assign_role = None;
            model.models_assign_session = false;
            model.models_search = None;
            model.custom_model_input = None;
            model.shortcut_recorder = None;
            model.status_msg =
                "SETTINGS // CURRENT PROJECT (CORE · CTX · SHORTCUTS · MODELS)".into();
        }
        "/shortcuts" | "/shortcut" | "/keys" => {
            model.screen = ActiveScreen::Settings;
            model.settings_tab = SettingsTab::Shortcuts;
            model.settings_cursor = 0;
            model.settings_drilled = None;
            model.models_assign_role = None;
            model.models_assign_session = false;
            model.models_search = None;
            model.custom_model_input = None;
            model.shortcut_recorder = None;
            model.status_msg = "SHORTCUTS // ENTER: EDIT (<= 3 KEYS)".into();
        }
        "/harness" | "/forge" => {
            model.screen = ActiveScreen::ExpHarness;
            model.path_picker = None;
            model.status_msg = "EXP. HARNESS // EXPORT TO PROJECT (F6)".into();
        }
        s if s == "/themes"
            || s == "/theme"
            || s.starts_with("/themes ")
            || s.starts_with("/theme ") =>
        {
            let arg = s.split_once(' ').map_or("", |(_, r)| r.trim());
            if arg.is_empty() {
                super::settings::open_theme_picker(model);
            } else if let Some(preset) = super::super::theme::set_active_theme(arg) {
                model.config.theme = preset.id.to_string();
                super::settings::save_cfg(&model.config);
                model.status_msg = format!("THEME -> {} ({})", preset.id, preset.name);
                model.chat_log.push((
                    "THEME".into(),
                    format!(
                        "{}: {} ({}) — {}",
                        crate::i18n::tr("Color theme switched", "Цветовая тема переключена"),
                        preset.name,
                        preset.id,
                        preset.description()
                    ),
                    CYAN,
                ));
            } else {
                let ids: Vec<&str> = super::super::theme::all_themes()
                    .iter()
                    .map(|t| t.id)
                    .collect();
                model.chat_log.push((
                    "THEME".into(),
                    format!(
                        "{} '{arg}'. {}: {}",
                        crate::i18n::tr("Unknown theme", "Неизвестная тема"),
                        crate::i18n::tr("Available themes", "Доступные темы"),
                        ids.join(", ")
                    ),
                    CRIMSON,
                ));
            }
        }
        s if s == "/lang" || s.starts_with("/lang ") => {
            let arg = s.strip_prefix("/lang").unwrap_or("").trim();
            let next = if arg.is_empty() {
                crate::i18n::UiLang::from_code(&model.config.language).toggle()
            } else {
                crate::i18n::UiLang::from_code(arg)
            };
            super::settings::apply_ui_language(model, next);
            let notice = match next {
                crate::i18n::UiLang::En => "Language switched to English (EN)",
                crate::i18n::UiLang::Ru => "Язык переключён на Русский (RU)",
            };
            model.chat_log.push(("SYSTEM".into(), notice.into(), CYAN));
        }
        "/guide" => model.screen = ActiveScreen::Guide,
        "/help" => {
            let lines = super::super::slash::match_slash_suggestions("/", &[])
                .into_iter()
                .map(|s| {
                    if s.args_hint.is_empty() {
                        format!("{} — {}", s.display_cmd, s.description_ru)
                    } else {
                        format!("{} {} — {}", s.display_cmd, s.args_hint, s.description_ru)
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            model.chat_log.push(("HELP".into(), lines, CYAN));
        }
        "/clear" => clear_chat_history_with_memory(model, ctx, rt, Some(memory.as_ref())),
        s if s == "/new" || s.starts_with("/new ") => {
            let arg = s.strip_prefix("/new").unwrap_or("").trim();
            let title = (!arg.is_empty()).then_some(arg);
            let _ = super::sessions::create_new_session_with_memory(
                model,
                ctx,
                rt,
                Some(memory.as_ref()),
                title,
            );
        }
        "/close" => {
            super::sessions::close_active_session_with_memory(model, ctx, rt, Some(memory.as_ref()))
        }
        "/resume" => super::settings::open_resume_picker(model, memory),
        s if s.starts_with("/resume ") => {
            let arg = s.strip_prefix("/resume").unwrap_or("").trim();
            if arg.is_empty() {
                super::settings::open_resume_picker(model, memory);
            } else if arg == "last" {
                match super::sessions::restore_latest_chat_session(model, ctx, memory) {
                    Ok(Some(title)) => super::settings::record_resumed_session(model, &title),
                    Ok(None) => super::settings::push_no_saved_sessions(model),
                    Err(e) => super::settings::push_resume_error(model, e),
                }
            } else {
                match super::sessions::restore_chat_session_into_active(model, ctx, memory, arg) {
                    Ok(title) => super::settings::record_resumed_session(model, &title),
                    Err(e) => super::settings::push_resume_error(model, e),
                }
            }
        }
        "/paste" => paste_from_os_clipboard(model),
        "/copy" => copy_selection_or_last_reply(model),
        s if s == "/image" || s.starts_with("/image ") => {
            let arg = s.strip_prefix("/image").unwrap_or("").trim();
            let res = if arg.is_empty() {
                paste_image_from_clipboard()
            } else {
                load_image_attachment(&expand_path_str(arg))
            };
            match res {
                Ok(att) => {
                    let fname = att.filename.clone();
                    let tok = model.attach_image_chip(att);
                    model.status_msg = format!("ATTACHED {tok} ({fname})");
                }
                Err(e) => {
                    model.status_msg = format!("IMAGE ERROR: {e}");
                    model.chat_log.push(("IMAGE".into(), e, CRIMSON));
                }
            }
        }
        "/auth" => {
            super::models::open_head_model_picker(model);
            model.status_msg = crate::i18n::tr(
                "AUTH // Select [SUBSCRIPTIONS] or [API] -> [a] Login/Key · [u] URL",
                "AUTH // Выберите [SUBSCRIPTIONS] или [API] -> [a] Логин/Ключ · [u] URL",
            )
            .into();
        }
        "/model" => super::models::open_session_model_picker(model),
        "/models" => {
            model.screen = ActiveScreen::Settings;
            model.settings_tab = SettingsTab::Models;
            model.models_assign_role = None;
            model.models_assign_session = false;
            model.models_search = None;
            model.custom_model_input = None;
            model.api_key_input = None;
            model.base_url_input = None;
            model.status_msg = crate::i18n::tr(
                "SETTINGS // 4:MODELS (DEFAULT MODEL & ROLES)",
                "SETTINGS // 4:MODELS (БАЗОВАЯ МОДЕЛЬ И РОЛИ)",
            )
            .into();
        }
        "/map" => {
            model.screen = ActiveScreen::Settings;
            model.settings_tab = SettingsTab::Map;
            model.settings_cursor = 0;
            model.settings_drilled = None;
            model.models_assign_role = None;
            model.models_assign_session = false;
            model.models_search = None;
            model.custom_model_input = None;
            model.api_key_input = None;
            model.base_url_input = None;
            model.shortcut_recorder = None;
            if model.code_index.is_none() && !model.code_index_loading {
                model.code_index_loading = true;
                super::super::spawn_code_index(
                    rt.workspace.clone(),
                    Arc::clone(memory),
                    rt.bg_tx.clone(),
                );
            }
            model.status_msg = crate::i18n::tr(
                "F3 -> 5:MAP // File map and project structure",
                "F3 -> 5:MAP // Карта файлов и структура проекта",
            )
            .into();
        }
        s if s == "/catalog" || s.starts_with("/catalog ") => {
            let query = s.strip_prefix("/catalog").unwrap_or("").trim();
            model.screen = ActiveScreen::Settings;
            model.settings_tab = SettingsTab::Catalog;
            model.settings_cursor = 0;
            model.settings_drilled = None;
            model.models_assign_role = None;
            model.models_assign_session = false;
            model.models_search = None;
            model.custom_model_input = None;
            model.api_key_input = None;
            model.base_url_input = None;
            model.shortcut_recorder = None;
            if model.catalog.skills.is_empty()
                && model.catalog.mcp.is_empty()
                && model.catalog.acp.is_empty()
            {
                model.catalog = crate::skill_hub::load_catalog_cached(&rt.kit_root);
            }
            if query.is_empty() {
                model.catalog_drilled = None;
                model.catalog_search = None;
            } else {
                model.catalog_drilled = Some(crate::skill_hub::CatalogCategory::Skills);
                model.catalog_search = Some(query.to_string());
            }
            model.status_msg = "CATALOG // SKILLS · MCP · ACP (★ STARS)".into();
        }
        s if s == "/new-skill" || s.starts_with("/new-skill ") => {
            let idea = s.strip_prefix("/new-skill").unwrap_or("").trim();
            super::settings::open_skill_builder_modal(
                model,
                Some(rt),
                (!idea.is_empty()).then(|| idea.to_string()),
            );
        }
        "/update" => {
            super::super::spawn_manual_update(rt.kit_root.clone(), rt.bg_tx.clone());
            model.status_msg = crate::i18n::tr(
                "UPDATE: checking git updates...",
                "UPDATE: проверяю обновления в git...",
            )
            .into();
            model.chat_log.push((
                "SYSTEM".into(),
                crate::i18n::tr(
                    "Checking m-agi updates (git fetch + pull + cargo build)...",
                    "Проверяю обновления m-agi (git fetch + pull + cargo build)...",
                )
                .into(),
                GOLD,
            ));
        }
        "/model refresh" => {
            super::models::trigger_live_model_sync(model, rt);
            super::models::open_session_model_picker(model);
        }
        "/models refresh" => {
            super::models::trigger_live_model_sync(model, rt);
            super::models::open_head_model_picker(model);
        }
        s if s == "/compact" || s.starts_with("/compact ") => {
            let arg = s
                .strip_prefix("/compact")
                .unwrap_or("")
                .trim()
                .trim_end_matches('%')
                .trim();
            if !arg.is_empty() {
                if let Ok(pct) = arg.parse::<u8>() {
                    let clamped = pct.clamp(20, 95);
                    model
                        .bridge_state
                        .loadout
                        .context
                        .insert("auto_compact_pct".into(), usize::from(clamped));
                    ctx.auto_compact_pct = clamped;
                    let win = model
                        .config
                        .resolve_provider_spec(model.effective_chat_provider_spec())
                        .map_or(200_000, |p| p.context_window);
                    let at_tok = (win * usize::from(clamped)) / 100;
                    model.status_msg = format!("AUTO-COMPACT: {at_tok} tok ({clamped} %)");
                    model.chat_log.push((
                        "CTX".into(),
                        format!(
                            "{}: {at_tok} tok ({clamped} % {})",
                            crate::i18n::tr(
                                "Auto-compact threshold updated",
                                "Порог автосжатия обновлён"
                            ),
                            crate::i18n::tr("of model window", "окна модели")
                        ),
                        CYAN,
                    ));
                    return Some(false);
                }
            }
            ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
            let m = ctx.apply_observation_masking(memory).unwrap_or(0);
            model.masked_count += m;
            let win = model
                .config
                .resolve_provider_spec(model.effective_chat_provider_spec())
                .map_or(200_000, |p| p.context_window);
            if !model.streaming && !model.shell_running && !model.swarm_running {
                if let Some(cand) = ctx.build_compaction_candidate(win, true) {
                    let active_prof = model
                        .effective_chat_provider()
                        .or_else(|| model.config.providers.first().cloned());
                    if let Some(base) = active_prof {
                        let summarizer = pick_compaction_profile(model, &base);
                        let status = format!(
                            "COMPACTING ({} turns via {})...",
                            cand.evicted_count, summarizer.id
                        );
                        spawn_llm_compaction(
                            model,
                            rt,
                            summarizer,
                            cand,
                            crate::i18n::tr(
                                "Compacting session history with LLM...",
                                "Сжимаю историю сессии через LLM...",
                            )
                            .into(),
                            status,
                            None,
                        );
                    } else {
                        let c = ctx.compact_if_over_budget(4096);
                        model.compacted_count += c;
                        model.context_tokens = ctx.knowledge.prefix_tokens
                            + ctx.turns.iter().map(|t| t.approx_tokens).sum::<usize>();
                        model.chat_log.push((
                            "CTX".into(),
                            format!("Compacted: T1={m}, T3={c}, tokens={}", model.context_tokens),
                            CYAN,
                        ));
                        super::sessions::persist_active_session(model, ctx, memory);
                    }
                    return Some(false);
                }
            }
            model.context_tokens = ctx.knowledge.prefix_tokens
                + ctx.turns.iter().map(|t| t.approx_tokens).sum::<usize>();
            model.chat_log.push((
                "CTX".into(),
                format!("Compacted: T1={m}, T3=0, tokens={}", model.context_tokens),
                CYAN,
            ));
            super::sessions::persist_active_session(model, ctx, memory);
        }
        s if s.starts_with("/model ") => {
            let spec = s["/model ".len()..].trim();
            if spec.is_empty() {
                super::models::open_session_model_picker(model);
            } else if matches!(
                spec.to_ascii_lowercase().as_str(),
                "default" | "reset" | "base"
            ) {
                model.active_session_model = None;
                ctx.clear_native_session();
                let (id, mdl) = model
                    .effective_chat_provider()
                    .map(|p| (p.id, p.model))
                    .unwrap_or_else(|| (model.config.active_provider.clone(), "base".into()));
                let sess_num = model.active_session_idx + 1;
                model.status_msg = format!("SESSION #{sess_num} -> BASE ({id} · {mdl})");
                model.chat_log.push((
                    "SYSTEM".into(),
                    format!(
                        "{} #{sess_num} {} -> {id} ({mdl})",
                        crate::i18n::tr("Session", "Сессия"),
                        crate::i18n::tr(
                            "reverted to default model from settings",
                            "возвращена на базовую модель из настроек"
                        )
                    ),
                    CYAN,
                ));
            } else if let Some(resolved) = model.config.resolve_provider_spec(spec) {
                model.active_session_model = Some(spec.to_string());
                ctx.clear_native_session();
                let sess_num = model.active_session_idx + 1;
                model.status_msg = format!(
                    "SESSION #{sess_num} MODEL: {} ({})",
                    resolved.id, resolved.model
                );
                model.chat_log.push((
                    "SYSTEM".into(),
                    format!(
                        "{} #{sess_num} -> {} ({}) ({})",
                        crate::i18n::tr("Session model", "Модель сессии"),
                        resolved.id,
                        resolved.model,
                        crate::i18n::tr(
                            "default in settings unchanged",
                            "базовая в настройках не изменена"
                        )
                    ),
                    CYAN,
                ));
            } else {
                model.chat_log.push((
                    "SYSTEM".into(),
                    format!("Unknown provider: {spec}"),
                    CRIMSON,
                ));
            }
        }
        s if s == "/recall" || s.starts_with("/recall ") => {
            let q = s.strip_prefix("/recall").unwrap_or("").trim();
            model.recall_query = q.to_string();
            match memory.recall_search(q, 8) {
                Ok(hits) => {
                    let msg = if hits.is_empty() {
                        format!("No recall hits for '{q}'.")
                    } else {
                        hits.iter()
                            .map(|h| format!("#{} [{}] {}", h.id, h.source_label, h.snippet))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    model.recall_hits = hits;
                    model.chat_log.push(("RECALL".into(), msg, CYAN));
                }
                Err(e) => {
                    model
                        .chat_log
                        .push(("RECALL".into(), format!("Search error: {e}"), CRIMSON))
                }
            }
        }
        s if s == "/magi" || s.starts_with("/magi ") => {
            let task = s.strip_prefix("/magi").unwrap_or("").trim();
            if task.is_empty() {
                model
                    .chat_log
                    .push(("M-AGI".into(), "Usage: /magi <task>".into(), GOLD));
            } else {
                if let Some(ab) = rt.chat_abort.take() {
                    ab.abort();
                }
                rt.turn_seq = rt.turn_seq.wrapping_add(1);
                rt.accum = TurnAccum::default();
                super::super::clear_live_turn_progress(model);
                super::launch_council(model, ctx, task.to_string(), &rt.bg_tx);
            }
        }
        s if s == "/swarm" || s.starts_with("/swarm ") => {
            let task = s.strip_prefix("/swarm").unwrap_or("").trim();
            if task.is_empty() {
                model.chat_log.push((
                    "SWARM".into(),
                    crate::i18n::tr(
                        "Usage: /swarm <task> — ORCHESTRATOR builds a plan with EXECUTOR: [ROLE] stages and runs workers after your approval.",
                        "Использование: /swarm <задача> — ORCHESTRATOR строит план с ИСПОЛНИТЕЛЬ: [РОЛЬ] и запускает воркеров после вашего апрува.",
                    )
                    .into(),
                    CYAN,
                ));
            } else {
                launch_swarm_planner(model, ctx, rt, task.to_string());
            }
        }
        s if s == "/ask" || s.starts_with("/ask ") || s == "/send" || s.starts_with("/send ") => {
            let rest = s.split_once(' ').map_or("", |(_, r)| r.trim());
            let mut parts = rest.splitn(2, char::is_whitespace);
            let target_tok = parts.next().unwrap_or("");
            let msg = parts.next().unwrap_or("").trim();
            if rest.is_empty() {
                model.chat_log.push((
                    "SYSTEM".into(),
                    crate::i18n::tr(
                        "Usage: /ask #2 <query> (or /send #2 <message>)",
                        "Использование: /ask #2 <запрос> (или /send #2 <сообщение>)",
                    )
                    .into(),
                    GOLD,
                ));
            } else if let Some(target) = super::sessions::parse_session_ref(target_tok) {
                if msg.is_empty() {
                    model.chat_log.push((
                        "SYSTEM".into(),
                        crate::i18n::tr(
                            "Specify a query after session number: /ask #2 <query>",
                            "Укажите запрос после номера сессии: /ask #2 <запрос>",
                        )
                        .into(),
                        GOLD,
                    ));
                } else if let Err(e) = super::sessions::dispatch_message_to_peer_session(
                    model, memory, ctx, rt, target, msg, 0, 1,
                ) {
                    model.status_msg = format!("ASK ERROR: {e}");
                    model.chat_log.push(("SYSTEM".into(), e, CRIMSON));
                }
            } else {
                model.chat_log.push((
                    "SYSTEM".into(),
                    format!(
                        "{} '{target_tok}'. {} #1..#{MAX_CHAT_SESSIONS}: /ask #2 {}",
                        crate::i18n::tr("Invalid session number", "Неверный номер сессии"),
                        crate::i18n::tr("Specify", "Укажите"),
                        crate::i18n::tr("<query>", "<запрос>")
                    ),
                    CRIMSON,
                ));
            }
        }
        s if s == "/share" || s.starts_with("/share ") => {
            let rest = s.split_once(' ').map_or("", |(_, r)| r.trim());
            if rest.is_empty() {
                model.chat_log.push((
                    "SYSTEM".into(),
                    crate::i18n::tr(
                        "Usage: /share #2 [note]",
                        "Использование: /share #2 [заметка]",
                    )
                    .into(),
                    GOLD,
                ));
            } else {
                let mut parts = rest.splitn(2, char::is_whitespace);
                let target_tok = parts.next().unwrap_or("");
                let note = parts.next().unwrap_or("").trim();
                if let Some(target) = super::sessions::parse_session_ref(target_tok) {
                    if let Err(e) =
                        super::sessions::share_last_reply_to_peer_session(model, ctx, target, note)
                    {
                        model.status_msg = format!("SHARE ERROR: {e}");
                        model.chat_log.push(("SHARE".into(), e, CRIMSON));
                    }
                } else {
                    model.chat_log.push((
                        "SHARE".into(),
                        format!(
                            "{} '{target_tok}'. {} #1..#{MAX_CHAT_SESSIONS}: /share #2 {}",
                            crate::i18n::tr("Invalid session number", "Неверный номер сессии"),
                            crate::i18n::tr("Specify", "Укажите"),
                            crate::i18n::tr("[note]", "[заметка]")
                        ),
                        CRIMSON,
                    ));
                }
            }
        }
        s if s == "/relay" || s.starts_with("/relay ") => {
            let rest = s.split_once(' ').map_or("", |(_, r)| r.trim());
            if rest.is_empty() {
                model.chat_log.push((
                    "SYSTEM".into(),
                    crate::i18n::tr(
                        "Usage: /relay #2 [rounds 1..4] <topic>",
                        "Использование: /relay #2 [раунды 1..4] <тема>",
                    )
                    .into(),
                    GOLD,
                ));
            } else {
                let mut parts = rest.splitn(2, char::is_whitespace);
                let target_tok = parts.next().unwrap_or("");
                let after_target = parts.next().unwrap_or("").trim();
                if let Some(target) = super::sessions::parse_session_ref(target_tok) {
                    let mut sub = after_target.splitn(2, char::is_whitespace);
                    let first = sub.next().unwrap_or("");
                    let tail = sub.next().unwrap_or("").trim();
                    let (rounds, topic) = if let Ok(n) = first.parse::<u8>() {
                        (n.clamp(1, 4), tail)
                    } else {
                        (2, after_target)
                    };
                    if topic.is_empty() {
                        model.chat_log.push((
                            "SYSTEM".into(),
                            crate::i18n::tr(
                                "Specify a topic for dialogue: /relay #2 [rounds 1..4] <topic>",
                                "Укажите тему для диалога: /relay #2 [раунды 1..4] <тема>",
                            )
                            .into(),
                            GOLD,
                        ));
                    } else if let Err(e) = super::sessions::dispatch_message_to_peer_session(
                        model,
                        memory,
                        ctx,
                        rt,
                        target,
                        topic,
                        rounds.saturating_sub(1),
                        1,
                    ) {
                        model.status_msg = format!("RELAY ERROR: {e}");
                        model.chat_log.push(("RELAY".into(), e, CRIMSON));
                    }
                } else {
                    model.chat_log.push((
                        "RELAY".into(),
                        format!(
                            "{} '{target_tok}'. {} #1..#{MAX_CHAT_SESSIONS}: /relay #2 {}",
                            crate::i18n::tr("Invalid session number", "Неверный номер сессии"),
                            crate::i18n::tr("Specify", "Укажите"),
                            crate::i18n::tr("[rounds] <topic>", "[раунды] <тема>")
                        ),
                        CRIMSON,
                    ));
                }
            }
        }
        s if s == "/evolve" || s.starts_with("/evolve ") => {
            super::super::evolve_ctrl::handle_evolve_slash(s, model, memory, ctx, rt);
        }
        _ => return None,
    }
    Some(false)
}

pub(super) fn paste_from_os_clipboard(model: &mut UiModel) {
    match read_clipboard_any() {
        Ok(ClipboardContent::Image(_))
            if model.api_key_input.is_some() || model.base_url_input.is_some() =>
        {
            model.status_msg = crate::i18n::tr(
                "Image in clipboard — paste a text key/URL.",
                "В буфере изображение — вставьте текстовый ключ/URL.",
            )
            .into();
        }
        Ok(ClipboardContent::Image(att)) => {
            let fname = att.filename.clone();
            let tok = model.attach_image_chip(att);
            model.status_msg = format!("ATTACHED {tok} ({fname})");
        }
        Ok(ClipboardContent::Text(txt)) => handle_paste_event(model, &txt),
        Err(e) => {
            model.status_msg = e.clone();
            if model.screen == ActiveScreen::Chat {
                model.chat_log.push(("CLIPBOARD".into(), e, CRIMSON));
                model.chat_follow_tail = true;
            }
        }
    }
}

fn toggle_recent_or_input_chips(model: &mut UiModel) {
    let in_buf: Vec<String> = model
        .chips
        .iter()
        .filter(|c| model.input_buffer.contains(&c.token))
        .map(|c| c.token.clone())
        .collect();
    if !in_buf.is_empty() {
        let target_state = !model
            .chips
            .iter()
            .filter(|c| in_buf.contains(&c.token))
            .all(|c| c.expanded);
        for c in &mut model.chips {
            if in_buf.contains(&c.token) {
                c.expanded = target_state;
            }
        }
        model.status_msg = if target_state {
            "CHIPS EXPANDED".into()
        } else {
            "CHIPS COLLAPSED".into()
        };
    } else if let Some(last) = model.chips.last_mut() {
        last.expanded = !last.expanded;
        model.status_msg = format!(
            "{} -> {}",
            last.token,
            if last.expanded {
                "EXPANDED"
            } else {
                "COLLAPSED"
            }
        );
    }
}

pub(super) fn copy_selection_or_last_reply(model: &mut UiModel) {
    if let Some(sel) = model.selected_chat_text() {
        let lines_n = sel.lines().count();
        let chars_n = sel.chars().count();
        match copy_text_to_clipboard(&sel) {
            Ok(()) => {
                model.status_msg = format!(
                    "{} ({lines_n} {} · {chars_n} {})",
                    crate::i18n::tr("COPIED TO CLIPBOARD", "СКОПИРОВАНО"),
                    crate::i18n::tr("ln.", "стр."),
                    crate::i18n::tr("ch.", "симв.")
                );
            }
            Err(e) => model.status_msg = e,
        }
        return;
    }
    if let Some((_, body, _)) = model
        .chat_log
        .iter()
        .rev()
        .find(|(spk, b, _)| spk != "USER" && !spk.starts_with("TOOL") && !b.trim().is_empty())
    {
        let lines_n = body.lines().count();
        match copy_text_to_clipboard(body) {
            Ok(()) => {
                model.status_msg = format!(
                    "{} ({lines_n} {})",
                    crate::i18n::tr("COPIED TO CLIPBOARD", "СКОПИРОВАН ПОСЛЕДНИЙ ОТВЕТ"),
                    crate::i18n::tr("ln.", "стр.")
                );
            }
            Err(e) => model.status_msg = e,
        }
    } else {
        model.status_msg = crate::i18n::tr(
            "Nothing selected or no reply to copy.",
            "Нет ответа или выделения для копирования.",
        )
        .into();
    }
}

/// Handles terminal Bracketed Paste payloads across `1:CHAT` (`[IMAGE_N]` / `[PASTE_N]`) and input modals.
pub fn handle_paste_event(model: &mut UiModel, pasted: &str) {
    // Terminals turn Ctrl+V into a bracketed paste instead of a key event, so while the
    // shortcut recorder is open a paste means the user pressed the paste chord.
    if model.screen == ActiveScreen::Settings && model.shortcut_recorder.is_some() {
        super::settings::handle_shortcut_recorder_key(
            model,
            KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL),
        );
        if let Some(rec) = model.shortcut_recorder.as_mut() {
            rec.notice = Some(
                crate::i18n::tr(
                    "Terminal sent paste instead of keys — recorded as Ctrl+V. Enter to save.",
                    "Терминал прислал вставку вместо клавиш — записано как Ctrl+V. Enter — сохранить.",
                )
                .to_string(),
            );
        }
        return;
    }
    if let Some(sb) = model.skill_builder.as_mut() {
        let clean = pasted.trim().replace(['\r', '\n'], " ");
        match &mut sb.stage {
            super::super::state::SkillBuilderStage::InputIdea => {
                sb.idea.push_str(&clean);
                sb.error = None;
            }
            super::super::state::SkillBuilderStage::Review {
                editing_group: true,
                custom_group_input,
                ..
            } => {
                for c in clean.chars() {
                    if (c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                        && custom_group_input.len() < 18
                    {
                        custom_group_input.push(c.to_ascii_uppercase());
                    }
                }
            }
            _ => {}
        }
        return;
    }
    if model.screen == ActiveScreen::Settings && model.settings_tab == SettingsTab::Catalog {
        if let Some(q) = model.catalog_search.as_mut() {
            q.push_str(pasted.trim());
            model.settings_cursor = 0;
        }
        return;
    }
    if model.screen == ActiveScreen::ExpHarness {
        if let Some(picker) = model.path_picker.as_mut() {
            picker.input.push_str(pasted.trim());
            picker.error = None;
            super::settings::refresh_path_picker_dirs(picker);
        }
        return;
    }
    if model.screen == ActiveScreen::Settings && model.settings_tab == SettingsTab::Models {
        if let Some(m) = model.api_key_input.as_mut() {
            m.buffer.push_str(&pasted.trim().replace(['\r', '\n'], ""));
            return;
        }
        if let Some(m) = model.base_url_input.as_mut() {
            m.buffer.push_str(&pasted.trim().replace(['\r', '\n'], ""));
            return;
        }
        if model.models_assign_role.is_some() {
            if let Some(q) = model.models_search.as_mut() {
                q.push_str(pasted.trim());
                model.models_cursor = 0;
                return;
            }
            if let Some(buf) = model.custom_model_input.as_mut() {
                buf.push_str(pasted.trim());
                model.models_cursor = 0;
            }
            return;
        }
    }
    if model.screen == ActiveScreen::Evolve {
        if let Some(mode) = model.evolve_input.as_mut() {
            match mode {
                super::super::state::EvolveInputMode::EditPayload { buffer, .. }
                | super::super::state::EvolveInputMode::RunGoal { buffer }
                | super::super::state::EvolveInputMode::ForkChild { buffer, .. } => {
                    buffer.push_str(pasted);
                }
            }
        }
        return;
    }
    if model.screen != ActiveScreen::Chat {
        return;
    }
    if pasted.trim().is_empty() {
        if let Ok(att) = paste_image_from_clipboard() {
            let fname = att.filename.clone();
            let tok = model.attach_image_chip(att);
            model.status_msg = format!("ATTACHED {tok} ({fname})");
        }
        return;
    }
    if let Some(paths) = extract_pasted_image_paths(pasted) {
        let mut added = Vec::new();
        for p in paths {
            match load_image_attachment(&p) {
                Ok(att) => added.push(model.attach_image_chip(att)),
                Err(e) => {
                    model.status_msg = format!("IMAGE ERROR: {e}");
                    model.chat_log.push(("CLIPBOARD".into(), e, CRIMSON));
                    model.chat_follow_tail = true;
                }
            }
        }
        if !added.is_empty() {
            model.status_msg = format!(
                "ATTACHED {} ({})",
                added.join(" "),
                crate::i18n::tr("click or Ctrl+E: expand", "клик или Ctrl+E: развернуть")
            );
        }
        return;
    }
    if let Some(tok) = model.paste_text_into_input(pasted) {
        model.status_msg = format!(
            "PASTED {tok} ({})",
            crate::i18n::tr("click or Ctrl+E: expand", "клик или Ctrl+E: развернуть")
        );
    }
}

fn mouse_to_virtual_chat_pos(model: &UiModel, mx: u16, my: u16) -> Option<(usize, usize)> {
    let cache = model.chat_layout.borrow();
    let r = cache.chat_inner;
    if r.width == 0 || r.height == 0 || cache.rows.is_empty() {
        return None;
    }
    let clamped_y = my.clamp(r.y, r.y + r.height - 1);
    let clamped_x = mx.clamp(r.x, r.x + r.width - 1);
    let eff = if model.chat_follow_tail {
        cache.max_scroll
    } else {
        model.chat_scroll.min(cache.max_scroll)
    };
    let vrow = ((eff + (clamped_y - r.y)) as usize).min(cache.rows.len() - 1);
    let vcol = (clamped_x - r.x) as usize;
    Some((vrow, vcol))
}

/// Handles mouse wheel scrolling, clickable `[IMAGE_N]` / `[PASTE_N]` chips, and multi-page drag+scroll selection.
pub fn handle_mouse_event(model: &mut UiModel, mouse: MouseEvent) {
    if model.exit_confirm.is_some()
        || model.apply_modal.is_some()
        || model.theme_picker.is_some()
        || model.resume_picker.is_some()
        || model.ctx_value_modal.is_some()
        || model.shell_confirm_modal.is_some()
        || model.skill_builder.is_some()
        || model.workflow_install_prompt.is_some()
    {
        return;
    }
    if let MouseEventKind::Down(MouseButton::Left) = mouse.kind {
        let (mx, my) = (mouse.column, mouse.row);
        let top_hit = model
            .chat_layout
            .borrow()
            .top_tab_hits
            .iter()
            .find(|&&(y, xs, xe, _)| my == y && mx >= xs && mx < xe)
            .map(|&(_, _, _, target)| target);
        if let Some(target) = top_hit {
            model.pending_screen_switch = Some(target);
            model.nav_focus = NavFocus::Content;
            return;
        }
        if model.screen == ActiveScreen::Settings
            && model.shortcut_recorder.is_none()
            && model.models_assign_role.is_none()
            && model.api_key_input.is_none()
            && model.base_url_input.is_none()
            && model.custom_model_input.is_none()
        {
            let settings_hit = model
                .chat_layout
                .borrow()
                .settings_tab_hits
                .iter()
                .find(|&&(y, xs, xe, _)| my == y && mx >= xs && mx < xe)
                .map(|&(_, _, _, tab)| tab);
            if let Some(tab) = settings_hit {
                model.settings_tab = tab;
                model.settings_cursor = 0;
                model.settings_drilled = None;
                model.nav_focus = NavFocus::Content;
                return;
            }
        }
        if model.screen == ActiveScreen::ExpHarness && model.path_picker.is_none() {
            let exp_hit = model
                .chat_layout
                .borrow()
                .exp_tab_hits
                .iter()
                .find(|&&(y, xs, xe, _)| my == y && mx >= xs && mx < xe)
                .map(|&(_, _, _, tab)| tab);
            if let Some(tab) = exp_hit {
                model.exp_tab = tab;
                model.exp_cursor = 0;
                model.exp_drilled = None;
                model.nav_focus = NavFocus::Content;
                return;
            }
        }
    }
    if model.screen != ActiveScreen::Chat {
        match mouse.kind {
            MouseEventKind::ScrollUp => match model.screen {
                ActiveScreen::Guide => model.guide_scroll = model.guide_scroll.saturating_sub(1),
                ActiveScreen::Evolve => model.evolve_scroll = model.evolve_scroll.saturating_sub(1),
                ActiveScreen::Settings if model.shortcut_recorder.is_none() => {
                    if model.settings_tab == SettingsTab::Models {
                        if model.models_assign_role.is_some() {
                            model.models_cursor = model.models_cursor.saturating_sub(1);
                        } else {
                            model.settings_role_cursor =
                                model.settings_role_cursor.saturating_sub(1);
                        }
                    } else {
                        model.settings_cursor = model.settings_cursor.saturating_sub(1);
                    }
                }
                ActiveScreen::ExpHarness => model.exp_cursor = model.exp_cursor.saturating_sub(1),
                _ => {}
            },
            MouseEventKind::ScrollDown => match model.screen {
                ActiveScreen::Guide => model.guide_scroll = model.guide_scroll.saturating_add(1),
                ActiveScreen::Evolve => model.evolve_scroll = model.evolve_scroll.saturating_add(1),
                ActiveScreen::Settings if model.shortcut_recorder.is_none() => {
                    if model.settings_tab == SettingsTab::Models {
                        if model.models_assign_role.is_some() {
                            let n = super::models::models_picker_item_count(model);
                            if n > 0 {
                                model.models_cursor = (model.models_cursor + 1).min(n - 1);
                            }
                        } else {
                            model.settings_role_cursor = (model.settings_role_cursor + 1)
                                .min(OrchestrationRole::ALL.len() - 1);
                        }
                    } else {
                        let n = super::settings::settings_item_count(model);
                        if n > 0 {
                            model.settings_cursor = (model.settings_cursor + 1).min(n - 1);
                        }
                    }
                }
                ActiveScreen::ExpHarness => {
                    let n = super::settings::exp_item_count(model);
                    if n > 0 {
                        model.exp_cursor = (model.exp_cursor + 1).min(n - 1);
                    }
                }
                _ => {}
            },
            _ => {}
        }
        return;
    }

    let (mx, my) = (mouse.column, mouse.row);
    model.last_mouse_pos = (mx, my);
    match mouse.kind {
        MouseEventKind::ScrollUp => {
            model.scroll_chat_smooth(-1);
            if model.chat_mouse_dragging {
                if let Some(pos) = mouse_to_virtual_chat_pos(model, mx, my) {
                    model.chat_sel_head = Some(pos);
                }
            }
        }
        MouseEventKind::ScrollDown => {
            model.scroll_chat_smooth(1);
            if model.chat_mouse_dragging {
                if let Some(pos) = mouse_to_virtual_chat_pos(model, mx, my) {
                    model.chat_sel_head = Some(pos);
                }
            }
        }
        MouseEventKind::Down(MouseButton::Left) => {
            let session_hit = model
                .chat_layout
                .borrow()
                .session_tab_hits
                .iter()
                .find(|&&(y, xs, xe, _)| my == y && mx >= xs && mx < xe)
                .map(|&(_, _, _, act)| act);
            if let Some(act) = session_hit {
                model.pending_session_action = Some(act);
                return;
            }
            let input_hit = model
                .chat_layout
                .borrow()
                .input_chip_hits
                .iter()
                .find(|&&(y, xs, xe, _)| my == y && mx >= xs && mx < xe)
                .map(|(_, _, _, tok)| tok.clone());
            if let Some(tok) = input_hit {
                if let Some(exp) = model.toggle_chip(&tok) {
                    model.status_msg = format!(
                        "{tok} -> {}",
                        if exp {
                            crate::i18n::tr("EXPANDED", "РАЗВЁРНУТО")
                        } else {
                            crate::i18n::tr("COLLAPSED", "СВЁРНУТО")
                        }
                    );
                }
                return;
            }
            let chat_rect = model.chat_layout.borrow().chat_inner;
            if mx >= chat_rect.x
                && mx < chat_rect.x + chat_rect.width
                && my >= chat_rect.y
                && my < chat_rect.y + chat_rect.height
            {
                if let Some(pos) = mouse_to_virtual_chat_pos(model, mx, my) {
                    if mouse.modifiers.contains(KeyModifiers::SHIFT)
                        && model.chat_sel_anchor.is_some()
                    {
                        model.chat_sel_head = Some(pos);
                        model.chat_mouse_dragging = false;
                        copy_selection_or_last_reply(model);
                    } else {
                        model.chat_sel_anchor = Some(pos);
                        model.chat_sel_head = Some(pos);
                        model.chat_mouse_dragging = true;
                    }
                }
            } else {
                model.chat_sel_anchor = None;
                model.chat_sel_head = None;
                model.chat_mouse_dragging = false;
            }
        }
        MouseEventKind::Drag(MouseButton::Left) if model.chat_mouse_dragging => {
            let chat_rect = model.chat_layout.borrow().chat_inner;
            if my < chat_rect.y {
                model.scroll_chat_smooth(-1);
            } else if my >= chat_rect.y + chat_rect.height {
                model.scroll_chat_smooth(1);
            }
            if let Some(pos) = mouse_to_virtual_chat_pos(model, mx, my) {
                model.chat_sel_head = Some(pos);
            }
        }
        MouseEventKind::Up(MouseButton::Left) => {
            let was_dragging = model.chat_mouse_dragging;
            model.chat_mouse_dragging = false;
            if !was_dragging {
                return;
            }
            if model.chat_sel_anchor == model.chat_sel_head {
                let clicked_row = model.chat_sel_anchor.map(|(r, _)| r);
                model.chat_sel_anchor = None;
                model.chat_sel_head = None;
                let chip_hit = clicked_row.and_then(|r| {
                    model
                        .chat_layout
                        .borrow()
                        .rows
                        .get(r)
                        .and_then(|(_, tok)| tok.clone())
                });
                if let Some(tok) = chip_hit {
                    if let Some(exp) = model.toggle_chip(&tok) {
                        model.status_msg = format!(
                            "{tok} -> {}",
                            if exp {
                                crate::i18n::tr("EXPANDED", "РАЗВЁРНУТО")
                            } else {
                                crate::i18n::tr("COLLAPSED", "СВЁРНУТО")
                            }
                        );
                    }
                }
            } else {
                copy_selection_or_last_reply(model);
            }
        }
        _ => {}
    }
}

fn auto_name_active_session(model: &mut UiModel, prompt: &str) {
    if model.chat_log.is_empty() {
        if let Some(slot) = model.sessions.get_mut(model.active_session_idx) {
            if slot.title.starts_with("Session ") || slot.title.starts_with("Сессия ") {
                slot.title =
                    super::super::state::derive_session_title(prompt, model.active_session_idx + 1);
            }
        }
    }
}

pub(crate) fn spawn_chat_stream_with_session(
    session_uid: u64,
    turn_seq: u64,
    profile: ProviderProfile,
    prep: PreparedPrompt,
    native_resume: Option<(String, Vec<crate::IrTurn>)>,
    bg: mpsc::Sender<RuntimeBgEvent>,
) -> tokio::task::AbortHandle {
    let tools = matches!(
        profile.category,
        ProviderCategory::ApiToken | ProviderCategory::LocalModel
    );
    tokio::spawn(async move {
        let (stx, mut srx) = mpsc::channel(128);
        let bg_fwd = bg.clone();
        let fwd = async move {
            let mut saw_terminal = false;
            while let Some(ev) = srx.recv().await {
                if matches!(ev, StreamEvent::Done | StreamEvent::Error(_)) {
                    saw_terminal = true;
                }
                let _ = bg_fwd
                    .send(RuntimeBgEvent::ChatStreamSession {
                        session_uid,
                        turn_seq,
                        event: ev,
                    })
                    .await;
            }
            saw_terminal
        };
        let resume_ref =
            native_resume
                .as_ref()
                .map(|(sid, delta)| crate::provider::cli_sub::NativeCliResume {
                    session_id: sid.as_str(),
                    delta_turns: delta.as_slice(),
                });
        let run = provider::stream_completion_with_session(
            &profile,
            &prep.system_prefix,
            prep.anchored_delta.as_deref(),
            &prep.messages,
            resume_ref,
            tools,
            stx,
        );
        let (res, saw_terminal) = tokio::join!(run, fwd);
        if let Err(e) = res {
            if !saw_terminal {
                let _ = bg
                    .send(RuntimeBgEvent::ChatStreamSession {
                        session_uid,
                        turn_seq,
                        event: StreamEvent::Error(e),
                    })
                    .await;
            }
        } else if !saw_terminal {
            let _ = bg
                .send(RuntimeBgEvent::ChatStreamSession {
                    session_uid,
                    turn_seq,
                    event: StreamEvent::Done,
                })
                .await;
        }
    })
    .abort_handle()
}

pub(crate) fn spawn_chat_stream(
    session_uid: u64,
    turn_seq: u64,
    profile: ProviderProfile,
    prep: PreparedPrompt,
    bg: mpsc::Sender<RuntimeBgEvent>,
) -> tokio::task::AbortHandle {
    spawn_chat_stream_with_session(session_uid, turn_seq, profile, prep, None, bg)
}

fn pick_compaction_profile(model: &UiModel, fallback: &ProviderProfile) -> ProviderProfile {
    if let Some(scout) = model.config.resolve_role(OrchestrationRole::Scout) {
        let scout_ready = model
            .providers
            .iter()
            .any(|st| st.profile.id == scout.id && st.ready);
        if scout_ready {
            return scout;
        }
    }
    fallback.clone()
}

fn spawn_llm_compaction(
    model: &mut UiModel,
    rt: &mut RuntimeState,
    summarizer: ProviderProfile,
    cand: crate::context::CompactionCandidate,
    live_action_summary: String,
    status_msg: String,
    then_send: Option<super::super::PendingSendAfterCompact>,
) {
    set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
    if let Some(ab) = rt.chat_abort.take() {
        ab.abort();
    }
    rt.turn_seq = rt.turn_seq.wrapping_add(1);
    rt.accum = TurnAccum::default();
    super::super::clear_live_turn_progress(model);
    model.streaming = true;
    model.live_action_summary = live_action_summary;
    model.status_msg = status_msg;
    let session_uid = model.active_session_uid;
    let evict_up_to_id = cand.evict_up_to_id;
    let bg = rt.bg_tx.clone();
    rt.chat_abort = Some(
        tokio::spawn(async move {
            let summary = crate::context::summarize_compaction_with_llm(&summarizer, &cand).await;
            let _ = bg
                .send(RuntimeBgEvent::CompactionFinished {
                    session_uid,
                    evict_up_to_id,
                    summary,
                    then_send,
                })
                .await;
        })
        .abort_handle(),
    );
}

pub(crate) fn launch_prepared_chat_stream(
    model: &mut UiModel,
    memory: &MemoryStore,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    profile: ProviderProfile,
    prior_plan: Vec<crate::PlanStep>,
) {
    set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
    ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
    let native_resume = ctx.native_resume_for(&profile);
    match ctx.prepare_for_provider(&profile, memory) {
        Ok(prep) => {
            let effective_resume = if prep.compacted_turns > 0 {
                None
            } else {
                native_resume
            };
            if let Some(ab) = rt.chat_abort.take() {
                ab.abort();
            }
            rt.turn_seq = rt.turn_seq.wrapping_add(1);
            let seq = rt.turn_seq;
            (model.masked_count, model.compacted_count) = (
                model.masked_count + prep.masked_observations,
                model.compacted_count + prep.compacted_turns,
            );
            model.context_tokens = prep.estimated_input_tokens;
            super::super::clear_live_turn_progress(model);
            model.live_action_summary = "Analyzing request and workspace context...".into();
            model.live_plan_steps = prior_plan;
            super::super::progress::begin_auto_plan_execution(&mut model.live_plan_steps);
            rt.accum = TurnAccum {
                chat_log_idx: Some(model.chat_log.len()),
                active_model: Some(profile.model.clone()),
                active_provider_key: Some(ContextEngine::provider_session_key(&profile)),
                ..TurnAccum::default()
            };
            model
                .chat_log
                .push((profile.id.clone(), String::new(), NEON_GREEN));
            model.streaming = true;
            model.status_msg = format!("STREAMING // {} ({})", profile.id, profile.model);
            rt.chat_abort = Some(spawn_chat_stream_with_session(
                model.active_session_uid,
                seq,
                profile,
                prep,
                effective_resume,
                rt.bg_tx.clone(),
            ));
        }
        Err(e) => {
            model.streaming = false;
            model.chat_log.push(("ERROR".into(), e, CRIMSON));
        }
    }
}

fn launch_swarm_planner(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    task: String,
) {
    if model.streaming || model.shell_running || model.swarm_running {
        model.status_msg = "WAIT: PROCESS IN PROGRESS (Esc:STOP)".into();
        return;
    }
    model.pending_swarm_plan = None;
    let user_line = format!("/swarm {task}");
    ctx.push_turn(MessageRole::User, user_line.clone(), None);
    auto_name_active_session(model, &task);
    model.chat_log.push(("USER".into(), user_line, GOLD));
    if let Some(ab) = rt.chat_abort.take() {
        ab.abort();
    }
    rt.turn_seq = rt.turn_seq.wrapping_add(1);
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    super::super::clear_live_turn_progress(model);
    model.live_action_summary = crate::i18n::tr(
        "ORCHESTRATOR decomposing task into worker stages...",
        "ORCHESTRATOR разбивает задачу на этапы и воркеров...",
    )
    .into();
    model.streaming = true;
    model.swarm_running = true;
    model.status_msg = "SWARM // ORCHESTRATOR PLANNING...".into();
    rt.accum = TurnAccum {
        swarm_cancel: Arc::clone(&cancel),
        ..TurnAccum::default()
    };
    let cfg = model.config.clone();
    let knowledge_prefix = ctx.knowledge.immutable_prefix.clone();
    let bg = rt.bg_tx.clone();
    rt.chat_abort = Some(
        tokio::spawn(async move {
            let res = crate::swarm::plan_swarm(&cfg, &knowledge_prefix, &task, cancel).await;
            let ev = match res {
                Ok(plan) => crate::swarm::SwarmEvent::PlanReady(plan),
                Err(e) => crate::swarm::SwarmEvent::Error(e),
            };
            let _ = bg.send(RuntimeBgEvent::Swarm(ev)).await;
        })
        .abort_handle(),
    );
}

pub(super) fn approve_pending_swarm_plan(model: &mut UiModel, rt: &mut RuntimeState) {
    let Some(pending) = model.pending_swarm_plan.take() else {
        return;
    };
    let plan: crate::swarm::SwarmPlan = match serde_json::from_str(&pending.plan_json) {
        Ok(p) => p,
        Err(e) => {
            model.chat_log.push((
                "SWARM".into(),
                format!("invalid pending plan: {e}"),
                CRIMSON,
            ));
            return;
        }
    };
    if let Some(ab) = rt.chat_abort.take() {
        ab.abort();
    }
    rt.turn_seq = rt.turn_seq.wrapping_add(1);
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    super::super::clear_live_turn_progress(model);
    model.live_action_summary = crate::i18n::tr(
        "Launching approved swarm waves...",
        "Запускаю утверждённые волны воркеров...",
    )
    .into();
    model.streaming = true;
    model.swarm_running = true;
    model.status_msg = format!(
        "SWARM RUNNING ({} stages · {} waves)",
        plan.slices.len(),
        plan.waves.len()
    );
    let chat_idx = model.chat_log.len();
    model
        .chat_log
        .push(("SWARM".into(), String::new(), NEON_GREEN));
    let head_model = model
        .config
        .resolve_role(OrchestrationRole::Head)
        .map(|p| p.model);
    rt.accum = TurnAccum {
        chat_log_idx: Some(chat_idx),
        active_model: head_model,
        swarm_cancel: Arc::clone(&cancel),
        ..TurnAccum::default()
    };
    let cfg = model.config.clone();
    let ws = rt.workspace.clone();
    let bg = rt.bg_tx.clone();
    let knowledge_prefix = pending.knowledge_prefix;
    rt.chat_abort = Some(
        tokio::spawn(async move {
            let (sw_tx, mut sw_rx) = mpsc::channel(128);
            let bg_fwd = bg.clone();
            let fwd = tokio::spawn(async move {
                while let Some(ev) = sw_rx.recv().await {
                    let _ = bg_fwd.send(RuntimeBgEvent::Swarm(ev)).await;
                }
            });
            let res =
                crate::swarm::execute_swarm_plan(cfg, ws, knowledge_prefix, plan, cancel, sw_tx)
                    .await;
            let _ = fwd.await;
            if let Err(e) = res {
                let _ = bg
                    .send(RuntimeBgEvent::Swarm(crate::swarm::SwarmEvent::Error(e)))
                    .await;
            }
        })
        .abort_handle(),
    );
}

fn submit_chat_input(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
) -> bool {
    let raw_input = model.input_buffer.clone();
    super::super::input_edit::clear_input_buffer(model);
    let ui_prompt = raw_input.trim().to_string();
    if ui_prompt.is_empty() {
        return false;
    }
    model.chat_follow_tail = true;
    model.chat_sel_anchor = None;
    model.chat_sel_head = None;
    model.chat_mouse_dragging = false;
    if let Some(quit) = handle_slash(&ui_prompt, model, memory, ctx, rt) {
        model.push_input_history(&raw_input);
        return quit;
    }
    if model.pending_swarm_plan.is_some() {
        let low = ui_prompt.trim().to_lowercase();
        if super::super::progress::is_plan_approval_prompt(&ui_prompt) {
            model.push_input_history(&raw_input);
            model.chat_log.push(("USER".into(), ui_prompt, GOLD));
            approve_pending_swarm_plan(model, rt);
            return false;
        } else if matches!(
            low.as_str(),
            "n" | "no" | "cancel" | "нет" | "отмена" | "отменить"
        ) {
            model.pending_swarm_plan = None;
            model.chat_log.push((
                "SWARM".into(),
                crate::i18n::tr("Swarm plan cancelled.", "План роя отменён.").into(),
                GOLD,
            ));
            model.status_msg = "SWARM PLAN CANCELLED".into();
            return false;
        } else {
            model.pending_swarm_plan = None;
        }
    }
    if let Some(bang_body) = super::super::shell_exec::extract_bang_command(&ui_prompt) {
        let (expanded, _) = model.expand_prompt_for_model(bang_body);
        let cmd = expanded.trim().to_string();
        if cmd.is_empty() {
            model.chat_log.push((
                "SHELL".into(),
                crate::i18n::tr(
                    "Enter a command after `!`, e.g. `!git status` or `!./script.sh`",
                    "Введите команду после `!`, например: `!git status` или `!./script.sh`",
                )
                .into(),
                NEON_GREEN,
            ));
            return false;
        }
        if model.streaming || model.shell_running || model.swarm_running {
            super::super::input_edit::replace_input_buffer(model, ui_prompt);
            model.status_msg = "WAIT: PROCESS IN PROGRESS (Esc:STOP)".into();
            return false;
        }
        model.push_input_history(&raw_input);
        auto_name_active_session(model, &ui_prompt);
        model.record_shell_history(&cmd);
        if let Some(ab) = rt.chat_abort.take() {
            ab.abort();
        }
        rt.turn_seq = rt.turn_seq.wrapping_add(1);
        let seq = rt.turn_seq;
        let session_uid = model.active_session_uid;
        let bg = rt.bg_tx.clone();
        let (tx, mut rx) = mpsc::unbounded_channel::<super::super::shell_exec::ShellBgEvent>();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                if bg
                    .send(RuntimeBgEvent::Shell {
                        session_uid,
                        event: ev,
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let ab = super::super::shell_exec::spawn_shell_command(
            seq,
            cmd.clone(),
            rt.workspace.clone(),
            move |ev| {
                let _ = tx.send(ev);
            },
        );
        rt.chat_abort = Some(ab);
        model.shell_running = true;
        model.shell_output_lines.clear();
        model.shell_overflow_lines = 0;
        rt.accum = TurnAccum {
            chat_log_idx: Some(model.chat_log.len()),
            shell_cmd: cmd.clone(),
            ..TurnAccum::default()
        };
        model.chat_log.push((
            "SHELL".into(),
            super::super::shell_exec::render_shell_card_markdown(&cmd, &[], 0, None),
            NEON_GREEN,
        ));
        model.status_msg = format!("SHELL RUNNING // $ {cmd}");
        return false;
    }
    if model.streaming || model.shell_running || model.swarm_running {
        super::super::input_edit::replace_input_buffer(model, ui_prompt);
        model.status_msg = "WAIT: PROCESS IN PROGRESS (Esc:STOP)".into();
        return false;
    }
    model.push_input_history(&raw_input);
    auto_name_active_session(model, &ui_prompt);
    let (model_prompt, attachments) = model.expand_prompt_for_model(&ui_prompt);
    let prior_plan = if super::super::progress::is_plan_approval_prompt(&ui_prompt) {
        model
            .chat_log
            .iter()
            .rev()
            .find(|(spk, _, _)| {
                !matches!(
                    spk.as_str(),
                    "USER" | "SYSTEM" | "CTX" | "HELP" | "RECALL" | "ERROR" | "EVOLVE" | "M-AGI"
                ) && !spk.starts_with("TOOL")
            })
            .map(|(_, body, _)| super::super::progress::extract_plan_steps_from_text(body))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let risk = council::score_task_risk(&model_prompt, model.bridge_state.risk_threshold());
    model.last_risk_pct = risk.score_pct;
    ctx.push_turn_with_attachments(MessageRole::User, &model_prompt, None, attachments);
    model.chat_log.push(("USER".into(), ui_prompt, GOLD));
    super::sessions::persist_active_session(model, ctx, memory);
    if risk.triggers_council {
        model
            .chat_log
            .push(("M-AGI".into(), risk.banner_ru, CRIMSON));
        super::launch_council(model, ctx, model_prompt, &rt.bg_tx);
        return false;
    }
    let Some(profile) = model
        .config
        .resolve_provider_spec(model.effective_chat_provider_spec())
        .or_else(|| model.config.providers.first().cloned())
    else {
        model
            .chat_log
            .push(("ERROR".into(), "No providers configured.".into(), CRIMSON));
        return false;
    };
    set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
    if let Ok(m) = ctx.apply_observation_masking(memory) {
        model.masked_count += m;
    }
    ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
    if let Some(cand) = ctx.build_compaction_candidate(profile.context_window, false) {
        let summarizer = pick_compaction_profile(model, &profile);
        let status = format!(
            "COMPACTING CONTEXT ({} turns via {})...",
            cand.evicted_count, summarizer.id
        );
        spawn_llm_compaction(
            model,
            rt,
            summarizer,
            cand,
            crate::i18n::tr(
                "Compacting older context with LLM...",
                "Сжимаю старый контекст через LLM...",
            )
            .into(),
            status,
            Some(super::super::PendingSendAfterCompact {
                profile,
                prior_plan,
            }),
        );
        return false;
    }
    launch_prepared_chat_stream(model, memory, ctx, rt, profile, prior_plan);
    false
}

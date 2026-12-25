//! TUI key event handlers, slash commands, Loadout Forge actions, and MAGI dispatch.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use tokio::sync::mpsc;

use crate::config::{AppConfig, OrchestrationRole, ProviderProfile};
use crate::context::{ContextEngine, ContextSnapshot, PreparedPrompt};
use crate::council;
use crate::loadout_bridge::{BridgeState, LoadoutBridge};
use crate::media::{
    copy_text_to_clipboard, expand_path_str, extract_pasted_image_paths, load_image_attachment,
    paste_image_from_clipboard, read_clipboard_any, ClipboardContent,
};
use crate::memory::{MemoryStore, PersistedChatSession, PersistedLogEntry};
use crate::provider::{self, discover_providers, set_idle_timeout_secs};
use crate::{
    MagiNodeRole, MessageRole, NodeDecision, ProviderCategory, StreamEvent, SubagentStatus,
    SubagentTrace,
};

use super::shortcuts::{ChatAction, MatchOutcome, RecordStep, ShortcutBinding, ShortcutRecorder};
use super::state::{
    ActiveScreen, ApiKeyInputModal, ApplyModalState, ApplySource, BaseUrlInputModal, CoreFolder,
    ExpHarnessTab, ModelsNav, NavFocus, PathPickerState, PendingTerminalAuth, ResumePickerState,
    SessionAttention, SessionBarHit, SessionRelayRoute, SessionSlot, SettingsTab, UiModel,
    MAX_CHAT_SESSIONS,
};
use super::theme::{CRIMSON, CYAN, GOLD, NEON_GREEN, STEEL};
use super::{ParkedSessionRuntime, RuntimeBgEvent, RuntimeState, TurnAccum};

/// Launches a parallel 3-node MAGI council run and switches to `ActiveScreen::Council`.
pub fn launch_council(
    model: &mut UiModel,
    ctx: &ContextEngine,
    task: String,
    bg_tx: &mpsc::Sender<RuntimeBgEvent>,
) {
    let fb = model.config.providers.first().cloned();
    let get = |id: &str| {
        model
            .config
            .resolve_provider_spec(id)
            .or_else(|| fb.clone())
    };
    let (Some(p0), Some(p1), Some(p2)) = (
        get(&model.config.council.melchior),
        get(&model.config.council.balthasar),
        get(&model.config.council.casper),
    ) else {
        model
            .chat_log
            .push(("M-AGI".into(), "No providers configured.".into(), CRIMSON));
        return;
    };
    let profiles = [p0, p1, p2];
    for (col, prof) in model.council_cols.iter_mut().zip(profiles.iter()) {
        (col.provider_id, col.model, col.decision) =
            (prof.id.clone(), prof.model.clone(), NodeDecision::Running);
        col.output.clear();
        col.thinking.clear();
        col.activities.clear();
    }
    model.live_activities.clear();
    model.live_thought.clear();
    model.live_action_summary = "Running 3-node MAGI consensus evaluation...".into();
    model.live_subagents = MagiNodeRole::all()
        .iter()
        .zip(profiles.iter())
        .map(|(role, prof)| SubagentTrace {
            id: role.display_name().to_string(),
            role: format!("{} ({})", role.display_name(), prof.id),
            summary: role.focus_title().to_string(),
            status: SubagentStatus::Running,
        })
        .collect();
    model.stream_elapsed_tenths = 0;
    (model.council_task, model.streaming, model.screen) =
        (task.clone(), true, ActiveScreen::Council);
    model.council_verdict.clear();
    model.status_msg = "M-AGI COUNCIL ACTIVE".into();
    let (bk, bg) = (ctx.knowledge.immutable_prefix.clone(), bg_tx.clone());
    tokio::spawn(async move {
        let (tx, mut rx) = mpsc::channel(128);
        let fwd = tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                let _ = bg.send(RuntimeBgEvent::Council(ev)).await;
            }
        });
        let _ = council::run_council(profiles, bk, task, tx).await;
        let _ = fwd.await;
    });
}

/// Switches the active HUD screen and performs per-screen cleanup/refresh.
pub fn switch_screen(
    model: &mut UiModel,
    bridge: &LoadoutBridge,
    memory: &MemoryStore,
    target: ActiveScreen,
) {
    if model.screen != target
        && (model.screen == ActiveScreen::Evolve || target == ActiveScreen::Evolve)
    {
        model.exit_evolve_folder();
    }
    model.api_key_input = None;
    model.base_url_input = None;
    model.pending_keys.clear();
    model.models_assign_session = false;
    if target == ActiveScreen::Evolve {
        super::evolve_ctrl::refresh_evolve_state(model, memory);
    }
    if target == ActiveScreen::ExpHarness
        && model.exp_tab == ExpHarnessTab::Show
        && model.show_preview.is_none()
    {
        model.show_preview = bridge.preview(&model.exp_state).ok();
    }
    model.screen = target;
}

/// Applies any queued mouse-click top-tab screen switch and refreshes `6:EXP.HARNESS` preview if needed.
pub fn drain_pending_screen_switch(
    model: &mut UiModel,
    bridge: &LoadoutBridge,
    memory: &MemoryStore,
) {
    if let Some(target) = model.pending_screen_switch.take() {
        switch_screen(model, bridge, memory, target);
        model.nav_focus = NavFocus::Content;
    }
    if model.screen == ActiveScreen::ExpHarness
        && model.exp_tab == ExpHarnessTab::Show
        && model.show_preview.is_none()
    {
        model.show_preview = bridge.preview(&model.exp_state).ok();
    }
}

/// Handles one key press across global, modal, and active-screen controls; returns `true` to quit.
pub fn handle_key_event(
    model: &mut UiModel,
    bridge: &mut LoadoutBridge,
    memory: &Arc<MemoryStore>,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    key: KeyEvent,
) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char('q' | 'Q' | 'й' | 'Й'))
    {
        return true;
    }
    if let Some(choice_yes) = model.exit_confirm {
        match key.code {
            KeyCode::Char('y' | 'Y' | 'д' | 'Д') => return true,
            KeyCode::Char('n' | 'N' | 'т' | 'Т') | KeyCode::Esc => {
                model.exit_confirm = None;
                model.status_msg = "EXIT CANCELLED".into();
            }
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Char('h' | 'l') => {
                model.exit_confirm = Some(!choice_yes);
            }
            KeyCode::Enter => {
                if choice_yes {
                    return true;
                }
                model.exit_confirm = None;
                model.status_msg = "EXIT CANCELLED".into();
            }
            _ => {}
        }
        return false;
    }
    let recorder_open = model.screen == ActiveScreen::Settings && model.shortcut_recorder.is_some();
    if key.modifiers.contains(KeyModifiers::CONTROL) && !recorder_open {
        if matches!(key.code, KeyCode::Char('c' | 'C' | 'с' | 'С')) {
            let in_chat_modals = model.apply_modal.is_some()
                || model.theme_picker.is_some()
                || model.resume_picker.is_some();
            if model.screen == ActiveScreen::Chat && !in_chat_modals {
                copy_selection_or_last_reply(model);
                model.chat_sel_anchor = None;
                model.chat_sel_head = None;
                model.chat_mouse_dragging = false;
            }
            return false;
        }
        if matches!(key.code, KeyCode::Char('d' | 'D' | 'в' | 'В')) {
            model.exit_confirm = Some(false);
            model.status_msg = "EXIT? [y:YES · n:NO]".into();
            return false;
        }
    }
    if model.apply_modal.is_some() {
        handle_apply_modal_key(model, bridge, memory, rt, key);
        return false;
    }
    if model.theme_picker.is_some() {
        handle_theme_picker_key(model, key);
        return false;
    }
    if model.resume_picker.is_some() {
        handle_resume_picker_key(model, memory, ctx, key);
        return false;
    }
    if model.screen == ActiveScreen::Settings && model.shortcut_recorder.is_some() {
        handle_shortcut_recorder_key(model, key);
        return false;
    }
    let in_non_chat_modal = (model.screen == ActiveScreen::Settings
        && (model.api_key_input.is_some()
            || model.base_url_input.is_some()
            || (model.settings_tab == SettingsTab::Models
                && model.models_assign_role.is_some()
                && (model.models_search.is_some() || model.custom_model_input.is_some()))))
        || (model.screen == ActiveScreen::ExpHarness && model.path_picker.is_some())
        || (model.screen == ActiveScreen::Evolve
            && (model.evolve_input.is_some()
                || model.evolve_confirm.is_some()
                || model.evolve_anim.is_some()));
    if model.screen != ActiveScreen::Chat && !in_non_chat_modal {
        let mut tmp_pending = Vec::new();
        if let MatchOutcome::Matched(act) = model.shortcuts.match_key(&mut tmp_pending, key) {
            if act.is_session_action() {
                execute_chat_action(act, model, memory, ctx, rt);
                return false;
            }
        }
    }
    match key.code {
        KeyCode::F(n @ 1..=6) => {
            let target = ActiveScreen::all()[(n - 1) as usize];
            switch_screen(model, bridge, memory, target);
            model.nav_focus = NavFocus::Content;
            return false;
        }
        KeyCode::BackTab => {
            let all = ActiveScreen::all();
            let target = all[(model.screen.index() + 1) % all.len()];
            switch_screen(model, bridge, memory, target);
            model.nav_focus = NavFocus::Content;
            return false;
        }
        _ => {}
    }
    match model.nav_focus {
        NavFocus::TopTabs => match key.code {
            KeyCode::Left | KeyCode::Char('h') => {
                let all = ActiveScreen::all();
                let prev = all[(model.screen.index() + all.len() - 1) % all.len()];
                switch_screen(model, bridge, memory, prev);
                return false;
            }
            KeyCode::Right | KeyCode::Char('l') => {
                let all = ActiveScreen::all();
                let next = all[(model.screen.index() + 1) % all.len()];
                switch_screen(model, bridge, memory, next);
                return false;
            }
            KeyCode::Char(c @ '1'..='6') => {
                let target = ActiveScreen::all()[(c as usize) - ('1' as usize)];
                switch_screen(model, bridge, memory, target);
                model.nav_focus = NavFocus::Content;
                return false;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                model.nav_focus = if model.screen.has_sub_tabs() {
                    NavFocus::SubTabs
                } else {
                    NavFocus::Content
                };
                return false;
            }
            KeyCode::Enter | KeyCode::Esc => {
                model.nav_focus = NavFocus::Content;
                return false;
            }
            KeyCode::Up | KeyCode::Char('k') => return false,
            KeyCode::Char('q') if model.screen != ActiveScreen::Chat => return true,
            _ if model.screen == ActiveScreen::Chat => {
                model.nav_focus = NavFocus::Content;
            }
            _ => return false,
        },
        NavFocus::SubTabs if !model.screen.has_sub_tabs() => {
            model.nav_focus = NavFocus::Content;
        }
        NavFocus::SubTabs => match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                model.nav_focus = NavFocus::TopTabs;
                return false;
            }
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Enter | KeyCode::Esc => {
                model.nav_focus = NavFocus::Content;
                return false;
            }
            KeyCode::Left | KeyCode::Char('h') => {
                step_sub_tab(model, bridge, -1);
                return false;
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Tab => {
                step_sub_tab(model, bridge, 1);
                return false;
            }
            KeyCode::Char(c @ '1'..='5') if model.screen == ActiveScreen::Settings => {
                select_settings_tab(model, SettingsTab::all()[(c as usize) - ('1' as usize)]);
                model.nav_focus = NavFocus::Content;
                return false;
            }
            KeyCode::Char(c @ '1'..='3') if model.screen == ActiveScreen::ExpHarness => {
                select_exp_tab(
                    model,
                    bridge,
                    ExpHarnessTab::all()[(c as usize) - ('1' as usize)],
                );
                model.nav_focus = NavFocus::Content;
                return false;
            }
            KeyCode::Char('q') => return true,
            _ => return false,
        },
        NavFocus::Content => {}
    }
    match model.screen {
        ActiveScreen::Chat => handle_chat_key(model, memory, ctx, rt, key),
        ActiveScreen::Settings => handle_settings_key(model, memory, rt, key),
        ActiveScreen::ExpHarness => handle_exp_harness_key(model, bridge, memory, key),
        ActiveScreen::Guide => handle_guide_key(model, key),
        ActiveScreen::Evolve => super::evolve_ctrl::handle_evolve_key(model, memory, ctx, rt, key),
        ActiveScreen::Council => match key.code {
            KeyCode::Char('q') => true,
            KeyCode::Esc => {
                model.screen = ActiveScreen::Chat;
                false
            }
            KeyCode::Up => {
                model.nav_focus = NavFocus::TopTabs;
                false
            }
            _ => false,
        },
    }
}

fn select_settings_tab(model: &mut UiModel, tab: SettingsTab) {
    model.settings_tab = tab;
    model.settings_cursor = 0;
    model.settings_drilled = None;
    model.models_assign_role = None;
    model.models_assign_session = false;
    model.models_search = None;
    model.custom_model_input = None;
    model.api_key_input = None;
    model.base_url_input = None;
}

fn select_exp_tab(model: &mut UiModel, bridge: &LoadoutBridge, tab: ExpHarnessTab) {
    model.exp_tab = tab;
    model.exp_cursor = 0;
    model.exp_drilled = None;
    if model.exp_tab == ExpHarnessTab::Show && model.show_preview.is_none() {
        model.show_preview = bridge.preview(&model.exp_state).ok();
    }
}

fn step_sub_tab(model: &mut UiModel, bridge: &LoadoutBridge, delta: isize) {
    match model.screen {
        ActiveScreen::Settings => {
            let all = SettingsTab::all();
            let idx = all
                .iter()
                .position(|t| *t == model.settings_tab)
                .unwrap_or(0);
            let next = (idx as isize + delta).rem_euclid(all.len() as isize) as usize;
            select_settings_tab(model, all[next]);
        }
        ActiveScreen::ExpHarness => {
            let all = ExpHarnessTab::all();
            let idx = all.iter().position(|t| *t == model.exp_tab).unwrap_or(0);
            let next = (idx as isize + delta).rem_euclid(all.len() as isize) as usize;
            select_exp_tab(model, bridge, all[next]);
        }
        _ => {}
    }
}

fn ensure_at_least_one_session(model: &mut UiModel, ctx: &ContextEngine) {
    if model.sessions.is_empty() {
        model.sessions.push(SessionSlot::new_empty(
            model.active_session_uid,
            1,
            model.context_tokens.max(ctx.knowledge.prefix_tokens),
        ));
        model.active_session_idx = 0;
    }
}

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn resolve_persisted_title(current_title: &str, turns: &[crate::IrTurn]) -> String {
    if current_title.starts_with("Session ") || current_title.starts_with("Сессия ") {
        if let Some(first_user) = turns
            .iter()
            .find(|t| t.role == MessageRole::User && !t.content.trim().is_empty())
        {
            let cleaned = first_user
                .content
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !cleaned.is_empty() {
                return if cleaned.chars().count() > 32 {
                    let head: String = cleaned.chars().take(31).collect();
                    format!("{head}…")
                } else {
                    cleaned
                };
            }
        }
    }
    current_title.to_string()
}

struct PersistedSessionSource<'a> {
    session_id: &'a str,
    title: &'a str,
    model_override: Option<&'a str>,
    ctx: &'a ContextEngine,
    chat_log: &'a [(String, String, ratatui::style::Color)],
    chat_thoughts: &'a std::collections::BTreeMap<usize, String>,
    context_tokens: usize,
    masked_count: usize,
    compacted_count: usize,
    last_risk_pct: u8,
}

fn save_session_source(
    src: PersistedSessionSource<'_>,
    active_provider: &str,
    memory: &MemoryStore,
) {
    if src.ctx.turns.is_empty() && src.chat_log.is_empty() {
        return;
    }
    let snap = src.ctx.export_snapshot();
    let title = resolve_persisted_title(src.title, &snap.turns);
    let chat_log = src
        .chat_log
        .iter()
        .map(|(role, text, color)| PersistedLogEntry {
            role: role.clone(),
            text: text.clone(),
            color_tag: super::state::color_to_tag(*color).to_string(),
        })
        .collect();
    let persisted = PersistedChatSession {
        schema_version: 1,
        session_id: src.session_id.to_string(),
        title,
        model_override: src.model_override.map(str::to_string),
        updated_epoch: now_epoch_secs(),
        turns: snap.turns,
        anchored: snap.anchored,
        next_turn_id: snap.next_turn_id,
        chat_log,
        chat_thoughts: src.chat_thoughts.clone(),
        context_tokens: src.context_tokens,
        masked_count: src.masked_count,
        compacted_count: src.compacted_count,
        last_risk_pct: src.last_risk_pct,
    };
    let _ = memory.save_chat_session(active_provider, &persisted);
}

/// Serializes and auto-saves the active chat session to SQLite if non-empty.
pub fn persist_active_session(model: &UiModel, ctx: &ContextEngine, memory: &MemoryStore) {
    let default_title = format!(
        "{} {}",
        crate::i18n::tr("Session", "Сессия"),
        model.active_session_idx + 1
    );
    let title = model
        .sessions
        .get(model.active_session_idx)
        .map_or(default_title.as_str(), |s| s.title.as_str());
    save_session_source(
        PersistedSessionSource {
            session_id: &model.active_persist_id,
            title,
            model_override: model.active_session_model.as_deref(),
            ctx,
            chat_log: &model.chat_log,
            chat_thoughts: &model.chat_thoughts,
            context_tokens: model.context_tokens,
            masked_count: model.masked_count,
            compacted_count: model.compacted_count,
            last_risk_pct: model.last_risk_pct,
        },
        &model.config.active_provider,
        memory,
    );
}

/// Serializes and auto-saves the active session and all non-empty parked sessions to SQLite.
pub fn persist_all_sessions(model: &UiModel, ctx: &ContextEngine, memory: &MemoryStore) {
    persist_active_session(model, ctx, memory);
    for slot in &model.sessions {
        if slot.uid == model.active_session_uid {
            continue;
        }
        let Some(prt) = model.parked_runtimes.get(&slot.uid) else {
            continue;
        };
        save_session_source(
            PersistedSessionSource {
                session_id: &slot.persist_id,
                title: &slot.title,
                model_override: slot.model_override.as_deref(),
                ctx: &prt.ctx,
                chat_log: &slot.chat_log,
                chat_thoughts: &slot.chat_thoughts,
                context_tokens: slot.context_tokens,
                masked_count: slot.masked_count,
                compacted_count: slot.compacted_count,
                last_risk_pct: slot.last_risk_pct,
            },
            &model.config.active_provider,
            memory,
        );
    }
}

fn session_not_found_err(session_id: &str) -> String {
    format!(
        "{} '{session_id}' {}",
        crate::i18n::tr("session", "сессия"),
        crate::i18n::tr("not found", "не найдена")
    )
}

/// Restores a persisted chat session (by exact or prefix `session_id`) into the active slot.
pub fn restore_chat_session_into_active(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    memory: &MemoryStore,
    session_id: &str,
) -> Result<String, String> {
    let query = session_id.trim();
    if query.is_empty() {
        return Err(session_not_found_err(session_id));
    }
    let loaded = match memory.load_chat_session(query)? {
        Some(hit) => Some(hit),
        None => {
            let sessions = memory.list_chat_sessions(50)?;
            if let Some(first) = sessions
                .into_iter()
                .find(|s| s.session_id.starts_with(query))
            {
                memory.load_chat_session(&first.session_id)?
            } else {
                None
            }
        }
    };
    let Some((saved_provider, sess)) = loaded else {
        return Err(session_not_found_err(session_id));
    };

    ctx.restore_snapshot(ContextSnapshot {
        turns: sess.turns,
        anchored: sess.anchored,
        next_turn_id: sess.next_turn_id,
    });
    ctx.session_id = sess.session_id.clone();

    model.active_persist_id = sess.session_id.clone();
    model.chat_log = sess
        .chat_log
        .into_iter()
        .map(|e| (e.role, e.text, super::state::tag_to_color(&e.color_tag)))
        .collect();
    model.chat_thoughts = sess.chat_thoughts;
    model.context_tokens = sess.context_tokens.max(ctx.knowledge.prefix_tokens);
    model.masked_count = sess.masked_count;
    model.compacted_count = sess.compacted_count;
    model.last_risk_pct = sess.last_risk_pct;
    model.active_session_model = sess.model_override.or_else(|| {
        (!saved_provider.is_empty() && saved_provider != model.config.active_provider)
            .then_some(saved_provider)
    });

    model.streaming = false;
    super::clear_live_turn_progress(model);
    model.chat_sel_anchor = None;
    model.chat_sel_head = None;
    model.chat_mouse_dragging = false;

    if let Some(slot) = model.sessions.get_mut(model.active_session_idx) {
        slot.persist_id = sess.session_id.clone();
        slot.title = sess.title.clone();
        slot.attention = SessionAttention::None;
    }

    model.chat_follow_tail = true;
    model.chat_scroll = model.chat_layout.borrow().max_scroll;
    model.sync_chat_scroll_targets();
    Ok(sess.title)
}

/// Restores the most recently updated persisted chat session into the active slot, if one exists.
pub fn restore_latest_chat_session(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    memory: &MemoryStore,
) -> Result<Option<String>, String> {
    let Some((_, sess)) = memory.load_latest_chat_session()? else {
        return Ok(None);
    };
    restore_chat_session_into_active(model, ctx, memory, &sess.session_id).map(Some)
}

fn park_active_session(model: &mut UiModel, ctx: &mut ContextEngine, rt: &mut RuntimeState) {
    let cur_idx = model.active_session_idx.min(model.sessions.len() - 1);
    let cur_uid = model.active_session_uid;
    let cursor = model.effective_input_cursor();
    let slot = &mut model.sessions[cur_idx];
    slot.persist_id = model.active_persist_id.clone();
    slot.chat_log = std::mem::take(&mut model.chat_log);
    slot.input_buffer = std::mem::take(&mut model.input_buffer);
    slot.input_cursor = cursor;
    slot.chips = std::mem::take(&mut model.chips);
    slot.next_image_idx = model.next_image_idx;
    slot.next_paste_idx = model.next_paste_idx;
    slot.chat_scroll = model.chat_scroll;
    slot.chat_follow_tail = model.chat_follow_tail;
    slot.streaming = model.streaming;
    slot.shell_running = model.shell_running;
    slot.shell_output_lines = std::mem::take(&mut model.shell_output_lines);
    slot.shell_overflow_lines = model.shell_overflow_lines;
    slot.live_activities = std::mem::take(&mut model.live_activities);
    slot.live_thought = std::mem::take(&mut model.live_thought);
    slot.live_thinking_full = std::mem::take(&mut model.live_thinking_full);
    slot.chat_thoughts = std::mem::take(&mut model.chat_thoughts);
    slot.model_override = model.active_session_model.take();
    slot.live_plan_steps = std::mem::take(&mut model.live_plan_steps);
    slot.plan_from_provider = model.plan_from_provider;
    slot.live_action_summary = std::mem::take(&mut model.live_action_summary);
    slot.live_subagents = std::mem::take(&mut model.live_subagents);
    slot.turn_completed_ops = model.turn_completed_ops;
    slot.context_tokens = model.context_tokens;
    slot.masked_count = model.masked_count;
    slot.compacted_count = model.compacted_count;
    slot.last_risk_pct = model.last_risk_pct;
    slot.attention = SessionAttention::None;

    let parked_ctx =
        std::mem::replace(ctx, ContextEngine::new("parked-tmp", ctx.knowledge.clone()));
    model.parked_runtimes.insert(
        cur_uid,
        ParkedSessionRuntime {
            ctx: parked_ctx,
            turn_seq: rt.turn_seq,
            chat_abort: rt.chat_abort.take(),
            accum: std::mem::take(&mut rt.accum),
        },
    );
}

fn activate_session_slot(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    target_idx: usize,
) {
    let slot = &mut model.sessions[target_idx];
    let target_uid = slot.uid;
    slot.attention = SessionAttention::None;
    model.active_session_idx = target_idx;
    model.active_session_uid = target_uid;
    model.active_persist_id = slot.persist_id.clone();
    model.chat_log = std::mem::take(&mut slot.chat_log);
    model.input_buffer = std::mem::take(&mut slot.input_buffer);
    let saved_cursor = slot.input_cursor;
    model.chips = std::mem::take(&mut slot.chips);
    model.next_image_idx = slot.next_image_idx;
    model.next_paste_idx = slot.next_paste_idx;
    model.chat_scroll = slot.chat_scroll;
    model.chat_follow_tail = slot.chat_follow_tail;
    model.streaming = slot.streaming;
    model.shell_running = slot.shell_running;
    model.shell_output_lines = std::mem::take(&mut slot.shell_output_lines);
    model.shell_overflow_lines = slot.shell_overflow_lines;
    model.live_activities = std::mem::take(&mut slot.live_activities);
    model.live_thought = std::mem::take(&mut slot.live_thought);
    model.live_thinking_full = std::mem::take(&mut slot.live_thinking_full);
    model.chat_thoughts = std::mem::take(&mut slot.chat_thoughts);
    model.active_session_model = slot.model_override.take();
    model.live_plan_steps = std::mem::take(&mut slot.live_plan_steps);
    model.plan_from_provider = slot.plan_from_provider;
    model.live_action_summary = std::mem::take(&mut slot.live_action_summary);
    model.live_subagents = std::mem::take(&mut slot.live_subagents);
    model.turn_completed_ops = slot.turn_completed_ops;
    model.context_tokens = slot.context_tokens;
    model.masked_count = slot.masked_count;
    model.compacted_count = slot.compacted_count;
    model.last_risk_pct = slot.last_risk_pct;
    model.input_tracked_len = model.input_buffer.len();
    model.set_input_cursor(saved_cursor);
    model.sync_chat_scroll_targets();
    model.chat_sel_anchor = None;
    model.chat_sel_head = None;
    model.chat_mouse_dragging = false;
    model.slash_cursor = 0;
    model.input_history_idx = None;
    model.input_history_draft.clear();

    if let Some(prt) = model.parked_runtimes.remove(&target_uid) {
        *ctx = prt.ctx;
        rt.turn_seq = prt.turn_seq;
        rt.chat_abort = prt.chat_abort;
        rt.accum = prt.accum;
        model.live_thinking_tokens = rt.accum.thinking_tokens;
    } else {
        let mut fresh_ctx = ContextEngine::new(format!("sess-{target_uid}"), ctx.knowledge.clone());
        fresh_ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
        *ctx = fresh_ctx;
        rt.turn_seq = 0;
        rt.chat_abort = None;
        rt.accum = TurnAccum::default();
        model.live_thinking_tokens = 0;
    }
}

fn switch_or_create_session_with_memory(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    memory: Option<&MemoryStore>,
    target_idx: usize,
) {
    ensure_at_least_one_session(model, ctx);
    let target_idx = target_idx.min(MAX_CHAT_SESSIONS - 1);
    if target_idx == model.active_session_idx {
        model.screen = ActiveScreen::Chat;
        model.sessions[target_idx].attention = SessionAttention::None;
        return;
    }
    while model.sessions.len() <= target_idx {
        let uid = model.next_session_uid;
        model.next_session_uid += 1;
        let n = model.sessions.len() + 1;
        let base_tok = ctx.knowledge.prefix_tokens;
        model
            .sessions
            .push(SessionSlot::new_empty(uid, n, base_tok));
        let mut new_ctx = ContextEngine::new(format!("sess-{uid}"), ctx.knowledge.clone());
        new_ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
        model.parked_runtimes.insert(
            uid,
            ParkedSessionRuntime {
                ctx: new_ctx,
                turn_seq: 0,
                chat_abort: None,
                accum: TurnAccum::default(),
            },
        );
    }
    if let Some(mem) = memory {
        persist_active_session(model, ctx, mem);
    }
    park_active_session(model, ctx, rt);
    activate_session_slot(model, ctx, rt, target_idx);
    model.screen = ActiveScreen::Chat;
    model.status_msg = format!(
        "SESSION #{} // {}",
        target_idx + 1,
        model.sessions[target_idx].title
    );
}

/// Switches to `target_idx` (creating intermediate empty sessions up to `MAX_CHAT_SESSIONS`).
pub fn switch_or_create_session(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    target_idx: usize,
) {
    switch_or_create_session_with_memory(model, ctx, rt, None, target_idx);
}

fn create_new_session_with_memory(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    memory: Option<&MemoryStore>,
    custom_title: Option<&str>,
) -> bool {
    ensure_at_least_one_session(model, ctx);
    if model.sessions.len() >= MAX_CHAT_SESSIONS {
        model.chat_log.push((
            "SYSTEM".into(),
            format!(
                "{} ({MAX_CHAT_SESSIONS}). {}",
                crate::i18n::tr("Session limit reached", "Достигнут лимит сессий"),
                crate::i18n::tr("Close one with /close.", "Закройте ненужную через /close.")
            ),
            GOLD,
        ));
        model.status_msg = format!("SESSION LIMIT ({MAX_CHAT_SESSIONS})");
        return false;
    }
    let new_idx = model.sessions.len();
    switch_or_create_session_with_memory(model, ctx, rt, memory, new_idx);
    if let Some(title) = custom_title.map(str::trim).filter(|t| !t.is_empty()) {
        model.sessions[new_idx].title = title.to_string();
        model.status_msg = format!(
            "SESSION #{} // {}",
            new_idx + 1,
            model.sessions[new_idx].title
        );
    }
    true
}

/// Creates and switches to a new chat session (optionally named `custom_title`).
pub fn create_new_session(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    custom_title: Option<&str>,
) -> bool {
    create_new_session_with_memory(model, ctx, rt, None, custom_title)
}

fn close_active_session_with_memory(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    memory: Option<&MemoryStore>,
) {
    ensure_at_least_one_session(model, ctx);
    if model.sessions.len() <= 1 {
        clear_chat_history_with_memory(model, ctx, rt, memory);
        super::input_edit::clear_input_buffer(model);
        let mut fresh_ctx = ContextEngine::new(
            format!("sess-{}", model.active_session_uid),
            ctx.knowledge.clone(),
        );
        fresh_ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
        *ctx = fresh_ctx;
        model.context_tokens = ctx.knowledge.prefix_tokens;
        model.masked_count = 0;
        model.compacted_count = 0;
        model.last_risk_pct = 0;
        model.sessions[0].title = format!("{} 1", crate::i18n::tr("Session", "Сессия"));
        model.sessions[0].attention = SessionAttention::None;
        model.status_msg = "SESSION #1 RESET".into();
        return;
    }
    if let Some(mem) = memory {
        persist_active_session(model, ctx, mem);
    }
    if let Some(ab) = rt.chat_abort.take() {
        ab.abort();
    }
    rt.turn_seq = rt.turn_seq.wrapping_add(1);
    rt.accum = TurnAccum::default();
    let cur_idx = model.active_session_idx.min(model.sessions.len() - 1);
    let cur_uid = model.sessions[cur_idx].uid;
    model.sessions.remove(cur_idx);
    model.parked_runtimes.remove(&cur_uid);
    let next_idx = cur_idx.min(model.sessions.len() - 1);
    activate_session_slot(model, ctx, rt, next_idx);
    model.screen = ActiveScreen::Chat;
    model.status_msg = format!(
        "CLOSED -> SESSION #{} // {}",
        next_idx + 1,
        model.sessions[next_idx].title
    );
}

/// Closes the active chat session (or resets session #1 if it is the only open session).
pub fn close_active_session(model: &mut UiModel, ctx: &mut ContextEngine, rt: &mut RuntimeState) {
    close_active_session_with_memory(model, ctx, rt, None);
}

/// Maximum number of inter-session relay hops allowed per dispatch chain.
pub const MAX_SESSION_HOPS: u8 = 2;

/// Parses a 1-based session reference (`#2` or `2`) within `1..=MAX_CHAT_SESSIONS`.
pub fn parse_session_ref(token: &str) -> Option<usize> {
    let trimmed = token.trim();
    let num_str = trimmed.strip_prefix('#').unwrap_or(trimmed);
    let n = num_str.parse::<usize>().ok()?;
    (1..=MAX_CHAT_SESSIONS).contains(&n).then_some(n)
}

/// Formats a readable summary of all open `#1..#N` chat sessions, models, turn counts, and status.
pub fn format_open_sessions_summary(model: &UiModel, active_ctx: &ContextEngine) -> String {
    if model.sessions.is_empty() {
        return crate::i18n::tr("No open sessions.", "Нет открытых сессий.").into();
    }
    model
        .sessions
        .iter()
        .enumerate()
        .map(|(idx, slot)| {
            let num = idx + 1;
            let is_active = slot.uid == model.active_session_uid;
            let spec = if is_active {
                model.effective_chat_provider_spec()
            } else {
                slot.model_override
                    .as_deref()
                    .unwrap_or(&model.config.active_provider)
            };
            let turns = if is_active {
                active_ctx.turns.len()
            } else {
                model
                    .parked_runtimes
                    .get(&slot.uid)
                    .map_or(0, |p| p.ctx.turns.len())
            };
            let status = if is_active {
                if model.streaming {
                    "ACTIVE/STREAMING"
                } else {
                    "ACTIVE"
                }
            } else if slot.streaming {
                "STREAMING"
            } else {
                "IDLE"
            };
            format!(
                "#{num} \"{}\" | model={spec} | turns={turns} | {status}",
                slot.title
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn ensure_peer_session_parked(
    model: &mut UiModel,
    active_ctx: &ContextEngine,
    target_1based: usize,
) -> Result<u64, String> {
    if !(1..=MAX_CHAT_SESSIONS).contains(&target_1based) {
        return Err(format!(
            "{} 1..={MAX_CHAT_SESSIONS}",
            crate::i18n::tr("session number must be in", "номер сессии должен быть от")
        ));
    }
    ensure_at_least_one_session(model, active_ctx);
    if target_1based == model.active_session_idx + 1 {
        return Err(crate::i18n::tr(
            "cannot send a message to the same session",
            "нельзя отправить сообщение в ту же самую сессию",
        )
        .into());
    }
    let target_idx = target_1based - 1;
    while model.sessions.len() <= target_idx {
        let uid = model.next_session_uid;
        model.next_session_uid += 1;
        let n = model.sessions.len() + 1;
        let base_tok = active_ctx.knowledge.prefix_tokens;
        let slot = SessionSlot::new_empty(uid, n, base_tok);
        let persist_id = slot.persist_id.clone();
        model.sessions.push(slot);
        let mut new_ctx = ContextEngine::new(persist_id, active_ctx.knowledge.clone());
        new_ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
        model.parked_runtimes.insert(
            uid,
            ParkedSessionRuntime {
                ctx: new_ctx,
                turn_seq: 0,
                chat_abort: None,
                accum: TurnAccum::default(),
            },
        );
    }
    let target_uid = model.sessions[target_idx].uid;
    let persist_id = model.sessions[target_idx].persist_id.clone();
    model.parked_runtimes.entry(target_uid).or_insert_with(|| {
        let mut new_ctx = ContextEngine::new(persist_id, active_ctx.knowledge.clone());
        new_ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
        ParkedSessionRuntime {
            ctx: new_ctx,
            turn_seq: 0,
            chat_abort: None,
            accum: TurnAccum::default(),
        }
    });
    Ok(target_uid)
}

fn launch_parked_session_stream(
    slot: &mut SessionSlot,
    prt: &mut ParkedSessionRuntime,
    profile: &ProviderProfile,
    memory: &MemoryStore,
    auto_compact_pct: u8,
    action_summary: String,
    bg_tx: &mpsc::Sender<RuntimeBgEvent>,
) -> Result<(), String> {
    prt.ctx.auto_compact_pct = auto_compact_pct;
    let prep = prt.ctx.prepare_for_provider(profile, memory)?;
    if let Some(ab) = prt.chat_abort.take() {
        ab.abort();
    }
    prt.turn_seq = prt.turn_seq.wrapping_add(1);
    let turn_seq = prt.turn_seq;
    prt.accum = TurnAccum {
        chat_log_idx: Some(slot.chat_log.len()),
        active_model: Some(profile.model.clone()),
        ..TurnAccum::default()
    };
    slot.chat_log
        .push((profile.id.clone(), String::new(), NEON_GREEN));
    slot.context_tokens = prep.estimated_input_tokens;
    slot.masked_count += prep.masked_observations;
    slot.compacted_count += prep.compacted_turns;
    slot.live_activities.clear();
    slot.live_thought.clear();
    slot.live_thinking_full.clear();
    slot.live_plan_steps.clear();
    slot.live_subagents.clear();
    slot.turn_completed_ops = 0;
    slot.plan_from_provider = false;
    slot.live_action_summary = action_summary;
    slot.streaming = true;
    slot.attention = SessionAttention::None;
    prt.chat_abort = if tokio::runtime::Handle::try_current().is_ok() {
        Some(spawn_chat_stream(
            slot.uid,
            turn_seq,
            profile.clone(),
            prep,
            bg_tx.clone(),
        ))
    } else {
        None
    };
    Ok(())
}

/// Shares the latest assistant reply from the active session into peer session `#target_1based`.
pub fn share_last_reply_to_peer_session(
    model: &mut UiModel,
    active_ctx: &ContextEngine,
    target_1based: usize,
    note: &str,
) -> Result<String, String> {
    let reply = active_ctx
        .turns
        .iter()
        .rev()
        .find(|t| t.role == MessageRole::Assistant && !t.content.trim().is_empty())
        .map(|t| t.content.trim().to_string())
        .or_else(|| {
            model
                .chat_log
                .iter()
                .rev()
                .find(|(spk, body, _)| {
                    !body.trim().is_empty()
                        && !matches!(
                            spk.as_str(),
                            "USER"
                                | "SYSTEM"
                                | "CTX"
                                | "HELP"
                                | "RECALL"
                                | "ERROR"
                                | "EVOLVE"
                                | "M-AGI"
                                | "SHARE"
                                | "THEME"
                                | "IMAGE"
                                | "CLIPBOARD"
                                | "SHELL"
                        )
                        && !spk.starts_with("TOOL")
                        && !spk.starts_with("[TO #")
                        && !spk.starts_with("[В #")
                })
                .map(|(_, body, _)| body.trim().to_string())
        })
        .ok_or_else(|| {
            crate::i18n::tr(
                "no reply in the current session to share yet",
                "в текущей сессии ещё нет ответа для передачи",
            )
            .to_string()
        })?;

    let target_uid = ensure_peer_session_parked(model, active_ctx, target_1based)?;
    let caller = model.active_session_idx + 1;
    let trimmed_note = note.trim();
    let shared_lbl = crate::i18n::tr("SHARED FROM", "SHARED ИЗ");
    let body = if trimmed_note.is_empty() {
        format!("[{shared_lbl} #{caller}]:\n\n{reply}")
    } else {
        format!("[{shared_lbl} #{caller}]: {trimmed_note}\n\n{reply}")
    };
    if let (Some(slot), Some(prt)) = (
        model.sessions.iter_mut().find(|s| s.uid == target_uid),
        model.parked_runtimes.get_mut(&target_uid),
    ) {
        prt.ctx.push_turn(MessageRole::User, body.clone(), None);
        slot.chat_log.push(("SHARE".into(), body, CYAN));
        slot.context_tokens = prt.ctx.knowledge.prefix_tokens
            + prt.ctx.turns.iter().map(|t| t.approx_tokens).sum::<usize>();
        slot.attention = SessionAttention::ReplyReady;
    }
    let confirm = format!(
        "{} #{target_1based}",
        crate::i18n::tr("Reply shared to session", "Ответ передан в сессию")
    );
    model.chat_log.push(("SHARE".into(), confirm.clone(), CYAN));
    model.status_msg = format!("SHARE #{caller} → #{target_1based}");
    Ok(confirm)
}

/// Dispatches a message from the active session to peer session `#target_1based` and starts its stream.
#[expect(clippy::too_many_arguments)]
pub fn dispatch_message_to_peer_session(
    model: &mut UiModel,
    memory: &MemoryStore,
    active_ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    target_1based: usize,
    message: &str,
    remaining_rounds: u8,
    hop_depth: u8,
) -> Result<String, String> {
    if hop_depth > MAX_SESSION_HOPS {
        return Err(crate::i18n::tr(
            "inter-session relay hop limit reached (max 2 hops)",
            "достигнут лимит пересылки между сессиями (max 2 hops)",
        )
        .into());
    }
    let msg = message.trim();
    if msg.is_empty() {
        return Err(
            crate::i18n::tr("message cannot be empty", "сообщение не может быть пустым").into(),
        );
    }
    let target_uid = ensure_peer_session_parked(model, active_ctx, target_1based)?;
    let target_spec = model
        .sessions
        .get(target_1based - 1)
        .and_then(|s| s.model_override.as_deref())
        .unwrap_or(&model.config.active_provider)
        .to_string();
    let profile = model
        .config
        .resolve_provider_spec(&target_spec)
        .ok_or_else(|| {
            format!(
                "{}: {target_spec}",
                crate::i18n::tr("unknown provider", "неизвестный провайдер")
            )
        })?;

    let caller = model.active_session_idx + 1;
    let auto_compact_pct = model.bridge_state.auto_compact_pct();
    set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
    let (Some(slot), Some(prt)) = (
        model.sessions.iter_mut().find(|s| s.uid == target_uid),
        model.parked_runtimes.get_mut(&target_uid),
    ) else {
        return Err(format!(
            "{} #{target_1based} {}",
            crate::i18n::tr("session", "сессия"),
            crate::i18n::tr("is unavailable", "недоступна")
        ));
    };
    let incoming = format!(
        "[{} #{caller} → #{target_1based}] {msg}",
        crate::i18n::tr("FROM", "ИЗ")
    );
    slot.chat_log
        .push((format!("SESSION #{caller}"), incoming.clone(), CYAN));
    prt.ctx.push_turn(MessageRole::User, incoming, None);
    launch_parked_session_stream(
        slot,
        prt,
        &profile,
        memory,
        auto_compact_pct,
        format!(
            "{} #{caller}...",
            crate::i18n::tr("Request from", "Запрос из")
        ),
        &rt.bg_tx,
    )?;

    model.pending_relays.retain(|r| r.target_uid != target_uid);
    model.pending_relays.push(SessionRelayRoute {
        target_uid,
        caller_uid: model.active_session_uid,
        caller_idx_1based: caller,
        target_idx_1based: target_1based,
        remaining_rounds,
        hop_depth,
    });
    model.chat_log.push((
        format!("[{} #{target_1based}]", crate::i18n::tr("TO", "В")),
        msg.to_string(),
        CYAN,
    ));
    model.status_msg = format!("RELAY #{caller} → #{target_1based} ({})", profile.model);
    Ok(format!(
        "{} #{target_1based} ({})",
        crate::i18n::tr("Request sent to session", "Запрос отправлен в сессию"),
        profile.model
    ))
}

/// Delivers a completed peer session reply back to its caller session and advances bounded relay rounds.
pub fn deliver_completed_peer_reply(
    model: &mut UiModel,
    memory: &MemoryStore,
    active_ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    finished_uid: u64,
    reply_text: &str,
) {
    let Some(pos) = model
        .pending_relays
        .iter()
        .position(|r| r.target_uid == finished_uid)
    else {
        return;
    };
    let route = model.pending_relays.remove(pos);
    let reply = reply_text.trim();
    if reply.is_empty() {
        return;
    }

    let header = format!(
        "[{} #{} → #{}]",
        crate::i18n::tr("REPLY", "ОТВЕТ"),
        route.target_idx_1based,
        route.caller_idx_1based
    );
    let context_msg = format!(
        "[{} #{}]\n{reply}",
        crate::i18n::tr("REPLY FROM SESSION", "ОТВЕТ ИЗ СЕССИИ"),
        route.target_idx_1based
    );

    if route.caller_uid == model.active_session_uid {
        model.chat_log.push((header, reply.to_string(), NEON_GREEN));
        active_ctx.push_turn(MessageRole::User, context_msg, None);
        model.context_tokens = active_ctx.knowledge.prefix_tokens
            + active_ctx
                .turns
                .iter()
                .map(|t| t.approx_tokens)
                .sum::<usize>();
        model.status_msg = format!(
            "{} #{} → #{}",
            crate::i18n::tr("RECEIVED REPLY FROM", "ПОЛУЧЕН ОТВЕТ ОТ"),
            route.target_idx_1based,
            route.caller_idx_1based
        );
        persist_active_session(model, active_ctx, memory);

        if route.remaining_rounds > 0 && route.hop_depth < MAX_SESSION_HOPS {
            if model.streaming || model.shell_running {
                model.chat_log.push((
                    "RELAY".into(),
                    format!(
                        "{} #{} {}",
                        crate::i18n::tr(
                            "Relay round skipped: session",
                            "Раунд relay пропущен: сессия"
                        ),
                        route.caller_idx_1based,
                        crate::i18n::tr("is currently busy", "сейчас занята")
                    ),
                    GOLD,
                ));
                return;
            }
            let spec = model.effective_chat_provider_spec().to_string();
            let Some(profile) = model.config.resolve_provider_spec(&spec) else {
                model.chat_log.push((
                    "RELAY".into(),
                    format!(
                        "{}: {spec}",
                        crate::i18n::tr("Unknown provider", "Неизвестный провайдер")
                    ),
                    CRIMSON,
                ));
                return;
            };
            let next_hop = route.hop_depth + 1;
            model.chat_log.push((
                "RELAY".into(),
                format!(
                    "{} #{} → #{} (hop {next_hop}/{MAX_SESSION_HOPS})",
                    crate::i18n::tr("Round", "Раунд"),
                    route.caller_idx_1based,
                    route.target_idx_1based
                ),
                CYAN,
            ));
            set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
            active_ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
            match active_ctx.prepare_for_provider(&profile, memory) {
                Ok(prep) => {
                    if let Some(ab) = rt.chat_abort.take() {
                        ab.abort();
                    }
                    rt.turn_seq = rt.turn_seq.wrapping_add(1);
                    let seq = rt.turn_seq;
                    model.masked_count += prep.masked_observations;
                    model.compacted_count += prep.compacted_turns;
                    model.context_tokens = prep.estimated_input_tokens;
                    super::clear_live_turn_progress(model);
                    model.live_action_summary =
                        format!("Relay response to #{}...", route.target_idx_1based);
                    rt.accum = TurnAccum {
                        chat_log_idx: Some(model.chat_log.len()),
                        active_model: Some(profile.model.clone()),
                        ..TurnAccum::default()
                    };
                    model
                        .chat_log
                        .push((profile.id.clone(), String::new(), NEON_GREEN));
                    model.streaming = true;
                    model.status_msg = format!(
                        "RELAY #{} → #{} ({})",
                        route.caller_idx_1based, route.target_idx_1based, profile.model
                    );
                    model
                        .pending_relays
                        .retain(|r| r.target_uid != route.caller_uid);
                    model.pending_relays.push(SessionRelayRoute {
                        target_uid: route.caller_uid,
                        caller_uid: route.target_uid,
                        caller_idx_1based: route.target_idx_1based,
                        target_idx_1based: route.caller_idx_1based,
                        remaining_rounds: route.remaining_rounds - 1,
                        hop_depth: next_hop,
                    });
                    rt.chat_abort = if tokio::runtime::Handle::try_current().is_ok() {
                        Some(spawn_chat_stream(
                            route.caller_uid,
                            seq,
                            profile,
                            prep,
                            rt.bg_tx.clone(),
                        ))
                    } else {
                        None
                    };
                }
                Err(e) => model.chat_log.push(("RELAY".into(), e, CRIMSON)),
            }
        }
        return;
    }

    let caller_spec = model
        .sessions
        .iter()
        .find(|s| s.uid == route.caller_uid)
        .and_then(|s| s.model_override.as_deref())
        .unwrap_or(&model.config.active_provider)
        .to_string();
    let auto_compact_pct = model.bridge_state.auto_compact_pct();
    let Some((slot, prt)) = model
        .sessions
        .iter_mut()
        .find(|s| s.uid == route.caller_uid)
        .zip(model.parked_runtimes.get_mut(&route.caller_uid))
    else {
        return;
    };
    slot.chat_log.push((header, reply.to_string(), NEON_GREEN));
    prt.ctx.push_turn(MessageRole::User, context_msg, None);
    slot.context_tokens = prt.ctx.knowledge.prefix_tokens
        + prt.ctx.turns.iter().map(|t| t.approx_tokens).sum::<usize>();
    slot.attention = SessionAttention::ReplyReady;
    model.status_msg = format!(
        "{} #{} → #{}",
        crate::i18n::tr("RECEIVED REPLY FROM", "ПОЛУЧЕН ОТВЕТ ОТ"),
        route.target_idx_1based,
        route.caller_idx_1based
    );

    if route.remaining_rounds > 0
        && route.hop_depth < MAX_SESSION_HOPS
        && !slot.streaming
        && !slot.shell_running
    {
        if let Some(profile) = model.config.resolve_provider_spec(&caller_spec) {
            let next_hop = route.hop_depth + 1;
            slot.chat_log.push((
                "RELAY".into(),
                format!(
                    "{} #{} → #{} (hop {next_hop}/{MAX_SESSION_HOPS})",
                    crate::i18n::tr("Round", "Раунд"),
                    route.caller_idx_1based,
                    route.target_idx_1based
                ),
                CYAN,
            ));
            set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
            if launch_parked_session_stream(
                slot,
                prt,
                &profile,
                memory,
                auto_compact_pct,
                format!("Relay response to #{}...", route.target_idx_1based),
                &rt.bg_tx,
            )
            .is_ok()
            {
                model
                    .pending_relays
                    .retain(|r| r.target_uid != route.caller_uid);
                model.pending_relays.push(SessionRelayRoute {
                    target_uid: route.caller_uid,
                    caller_uid: route.target_uid,
                    caller_idx_1based: route.target_idx_1based,
                    target_idx_1based: route.caller_idx_1based,
                    remaining_rounds: route.remaining_rounds - 1,
                    hop_depth: next_hop,
                });
            }
        }
    }
}

/// Applies any queued mouse-click session switch, `[+]`, or `[×]` action from `handle_mouse_event`.
pub fn drain_pending_session_action(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
) {
    if let Some(hit) = model.pending_session_action.take() {
        match hit {
            SessionBarHit::Select(idx) => switch_or_create_session(model, ctx, rt, idx),
            SessionBarHit::CreateNew => {
                let _ = create_new_session(model, ctx, rt, None);
            }
            SessionBarHit::CloseActive => close_active_session(model, ctx, rt),
        }
    }
}

fn clear_chat_history_with_memory(
    model: &mut UiModel,
    ctx: &ContextEngine,
    rt: &mut RuntimeState,
    memory: Option<&MemoryStore>,
) {
    if let Some(mem) = memory {
        persist_active_session(model, ctx, mem);
    }
    if let Some(ab) = rt.chat_abort.take() {
        ab.abort();
    }
    rt.turn_seq = rt.turn_seq.wrapping_add(1);
    rt.accum = TurnAccum::default();
    super::clear_live_turn_progress(model);
    model.live_thinking_full.clear();
    model.chat_thoughts.clear();
    model.streaming = false;
    model.shell_running = false;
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
    model.active_persist_id = super::state::new_session_persist_id(model.active_session_uid);
    if let Some(slot) = model.sessions.get_mut(model.active_session_idx) {
        slot.persist_id = model.active_persist_id.clone();
    }
    model.status_msg = "CHAT CLEARED".into();
}

fn execute_chat_action(
    action: ChatAction,
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
) {
    match action {
        ChatAction::ClearInput => {
            super::input_edit::clear_input_buffer(model);
            model.status_msg = "INPUT CLEARED".into();
        }
        ChatAction::InsertNewline => {
            super::input_edit::insert_char_at_cursor(model, '\n');
        }
        ChatAction::DeleteWord => {
            super::input_edit::delete_word_left_at_cursor(model);
        }
        ChatAction::DeleteForward => {
            super::input_edit::delete_forward_at_cursor(model);
        }
        ChatAction::WordLeft => {
            super::input_edit::move_cursor_word_left(model);
        }
        ChatAction::WordRight => {
            super::input_edit::move_cursor_word_right(model);
        }
        ChatAction::LineHome => {
            if !model.input_buffer.is_empty() {
                super::input_edit::move_cursor_home(model);
            } else {
                model.chat_scroll = 0;
                model.sync_chat_scroll_targets();
                model.chat_follow_tail = model.chat_layout.borrow().max_scroll == 0;
            }
        }
        ChatAction::LineEnd => {
            if !model.input_buffer.is_empty() {
                super::input_edit::move_cursor_end(model);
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
                super::cancel_active_stream(model, rt);
            } else if !model.input_buffer.is_empty() {
                super::input_edit::clear_input_buffer(model);
            } else if model.streaming {
                super::cancel_active_stream(model, rt);
            }
        }
        ChatAction::CloseSession => {
            close_active_session_with_memory(model, ctx, rt, Some(memory.as_ref()))
        }
        ChatAction::NewSession => {
            let _ = create_new_session_with_memory(model, ctx, rt, Some(memory.as_ref()), None);
        }
        ChatAction::PrevSession => {
            if model.sessions.len() > 1 {
                let prev = if model.active_session_idx == 0 {
                    model.sessions.len() - 1
                } else {
                    model.active_session_idx - 1
                };
                switch_or_create_session_with_memory(model, ctx, rt, Some(memory.as_ref()), prev);
            }
        }
        ChatAction::NextSession => {
            if model.sessions.len() > 1 {
                let next = (model.active_session_idx + 1) % model.sessions.len();
                switch_or_create_session_with_memory(model, ctx, rt, Some(memory.as_ref()), next);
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
                switch_or_create_session_with_memory(model, ctx, rt, Some(memory.as_ref()), idx);
            }
        }
    }
}

fn handle_chat_key(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    key: KeyEvent,
) -> bool {
    let specs = model.provider_autocomplete_specs();
    let suggestions = super::slash::match_slash_suggestions(&model.input_buffer, &specs);
    if !suggestions.is_empty() && key.modifiers.is_empty() {
        match key.code {
            KeyCode::Tab => {
                if let Some(rep) = super::slash::apply_tab_autocomplete(
                    &model.input_buffer,
                    model.slash_cursor,
                    &specs,
                ) {
                    super::input_edit::replace_input_buffer(model, rep);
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
                super::input_edit::clear_input_buffer(model);
                return false;
            }
            KeyCode::Enter => {
                let idx = model.slash_cursor.min(suggestions.len() - 1);
                let s = &suggestions[idx];
                if s.expects_arg
                    && !model.input_buffer.contains(' ')
                    && !(s.display_cmd == "/model" && model.input_buffer.trim() == "/model")
                {
                    super::input_edit::replace_input_buffer(model, s.replacement.clone());
                    model.slash_cursor = 0;
                    return false;
                }
                if !s.expects_arg && model.input_buffer.trim() != s.display_cmd {
                    super::input_edit::replace_input_buffer(model, s.replacement.clone());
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
                super::input_edit::replace_input_buffer(model, sh_hist[idx].clone());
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
                if super::shell_exec::extract_bang_command(&model.input_buffer)
                    .is_some_and(|c| c.trim().is_empty()) =>
            {
                super::input_edit::replace_input_buffer(model, sh_hist[idx].clone());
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
    match key.code {
        KeyCode::Left if key.modifiers.is_empty() => {
            super::input_edit::move_cursor_left(model);
        }
        KeyCode::Right if key.modifiers.is_empty() => {
            super::input_edit::move_cursor_right(model);
        }
        KeyCode::Up => {
            if !super::input_edit::move_cursor_up_line(model)
                && !(key.modifiers.is_empty() && model.history_prev())
            {
                model.scroll_chat(-1);
            }
        }
        KeyCode::Down => {
            if !super::input_edit::move_cursor_down_line(model)
                && !(key.modifiers.is_empty() && model.history_next())
            {
                model.scroll_chat(1);
            }
        }
        KeyCode::Backspace => {
            super::input_edit::backspace_at_cursor(model);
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
            super::input_edit::insert_char_at_cursor(model, c);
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

fn handle_slash(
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
                open_theme_picker(model);
            } else if let Some(preset) = super::theme::set_active_theme(arg) {
                model.config.theme = preset.id.to_string();
                save_cfg(&model.config);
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
                let ids: Vec<&str> = super::theme::all_themes().iter().map(|t| t.id).collect();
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
            apply_ui_language(model, next);
            let notice = match next {
                crate::i18n::UiLang::En => "Language switched to English (EN)",
                crate::i18n::UiLang::Ru => "Язык переключён на Русский (RU)",
            };
            model.chat_log.push(("SYSTEM".into(), notice.into(), CYAN));
        }
        "/guide" => model.screen = ActiveScreen::Guide,
        "/help" => {
            let lines = super::slash::match_slash_suggestions("/", &[])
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
            let _ = create_new_session_with_memory(model, ctx, rt, Some(memory.as_ref()), title);
        }
        "/close" => close_active_session_with_memory(model, ctx, rt, Some(memory.as_ref())),
        "/resume" => open_resume_picker(model, memory),
        s if s.starts_with("/resume ") => {
            let arg = s.strip_prefix("/resume").unwrap_or("").trim();
            if arg.is_empty() {
                open_resume_picker(model, memory);
            } else if arg == "last" {
                match restore_latest_chat_session(model, ctx, memory) {
                    Ok(Some(title)) => record_resumed_session(model, &title),
                    Ok(None) => push_no_saved_sessions(model),
                    Err(e) => push_resume_error(model, e),
                }
            } else {
                match restore_chat_session_into_active(model, ctx, memory, arg) {
                    Ok(title) => record_resumed_session(model, &title),
                    Err(e) => push_resume_error(model, e),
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
            open_head_model_picker(model);
            model.status_msg = crate::i18n::tr(
                "AUTH // Select [SUBSCRIPTIONS] or [API] -> [a] Login/Key · [u] URL",
                "AUTH // Выберите [SUBSCRIPTIONS] или [API] -> [a] Логин/Ключ · [u] URL",
            )
            .into();
        }
        "/model" => open_session_model_picker(model),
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
                super::spawn_code_index(rt.workspace.clone(), Arc::clone(memory), rt.bg_tx.clone());
            }
            model.status_msg = crate::i18n::tr(
                "F3 -> 5:MAP // File map and project structure",
                "F3 -> 5:MAP // Карта файлов и структура проекта",
            )
            .into();
        }
        "/update" => {
            super::spawn_manual_update(rt.kit_root.clone(), rt.bg_tx.clone());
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
            trigger_live_model_sync(model, rt);
            open_session_model_picker(model);
        }
        "/models refresh" => {
            trigger_live_model_sync(model, rt);
            open_head_model_picker(model);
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
            let (m, c) = (
                ctx.apply_observation_masking(memory).unwrap_or(0),
                ctx.compact_if_over_budget(4096),
            );
            (model.masked_count, model.compacted_count) =
                (model.masked_count + m, model.compacted_count + c);
            model.context_tokens = ctx.knowledge.prefix_tokens
                + ctx.turns.iter().map(|t| t.approx_tokens).sum::<usize>();
            model.chat_log.push((
                "CTX".into(),
                format!("Compacted: T1={m}, T3={c}, tokens={}", model.context_tokens),
                CYAN,
            ));
            persist_active_session(model, ctx, memory);
        }
        s if s.starts_with("/model ") => {
            let spec = s["/model ".len()..].trim();
            if spec.is_empty() {
                open_session_model_picker(model);
            } else if matches!(
                spec.to_ascii_lowercase().as_str(),
                "default" | "reset" | "base"
            ) {
                model.active_session_model = None;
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
                super::clear_live_turn_progress(model);
                launch_council(model, ctx, task.to_string(), &rt.bg_tx);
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
            } else if let Some(target) = parse_session_ref(target_tok) {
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
                } else if let Err(e) =
                    dispatch_message_to_peer_session(model, memory, ctx, rt, target, msg, 0, 1)
                {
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
                if let Some(target) = parse_session_ref(target_tok) {
                    if let Err(e) = share_last_reply_to_peer_session(model, ctx, target, note) {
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
                if let Some(target) = parse_session_ref(target_tok) {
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
                    } else if let Err(e) = dispatch_message_to_peer_session(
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
            super::evolve_ctrl::handle_evolve_slash(s, model, memory, ctx, rt);
        }
        _ => return None,
    }
    Some(false)
}

fn paste_from_os_clipboard(model: &mut UiModel) {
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

fn copy_selection_or_last_reply(model: &mut UiModel) {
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
        handle_shortcut_recorder_key(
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
    if model.screen == ActiveScreen::ExpHarness {
        if let Some(picker) = model.path_picker.as_mut() {
            picker.input.push_str(pasted.trim());
            picker.error = None;
            refresh_path_picker_dirs(picker);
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
                super::state::EvolveInputMode::EditPayload { buffer, .. }
                | super::state::EvolveInputMode::RunGoal { buffer }
                | super::state::EvolveInputMode::ForkChild { buffer, .. } => {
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
                            let n = models_picker_item_count(model);
                            if n > 0 {
                                model.models_cursor = (model.models_cursor + 1).min(n - 1);
                            }
                        } else {
                            model.settings_role_cursor = (model.settings_role_cursor + 1)
                                .min(OrchestrationRole::ALL.len() - 1);
                        }
                    } else {
                        let n = settings_item_count(model);
                        if n > 0 {
                            model.settings_cursor = (model.settings_cursor + 1).min(n - 1);
                        }
                    }
                }
                ActiveScreen::ExpHarness => {
                    let n = exp_item_count(model);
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
                    super::state::derive_session_title(prompt, model.active_session_idx + 1);
            }
        }
    }
}

fn spawn_chat_stream(
    session_uid: u64,
    turn_seq: u64,
    profile: ProviderProfile,
    prep: PreparedPrompt,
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
        let run = provider::stream_completion(
            &profile,
            &prep.system_prefix,
            prep.anchored_delta.as_deref(),
            &prep.messages,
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

fn submit_chat_input(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
) -> bool {
    let raw_input = model.input_buffer.clone();
    super::input_edit::clear_input_buffer(model);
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
    if let Some(bang_body) = super::shell_exec::extract_bang_command(&ui_prompt) {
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
        if model.streaming || model.shell_running {
            super::input_edit::replace_input_buffer(model, ui_prompt);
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
        let (tx, mut rx) = mpsc::unbounded_channel::<super::shell_exec::ShellBgEvent>();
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
        let ab = super::shell_exec::spawn_shell_command(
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
            super::shell_exec::render_shell_card_markdown(&cmd, &[], 0, None),
            NEON_GREEN,
        ));
        model.status_msg = format!("SHELL RUNNING // $ {cmd}");
        return false;
    }
    if model.streaming || model.shell_running {
        super::input_edit::replace_input_buffer(model, ui_prompt);
        model.status_msg = "WAIT: PROCESS IN PROGRESS (Esc:STOP)".into();
        return false;
    }
    model.push_input_history(&raw_input);
    auto_name_active_session(model, &ui_prompt);
    let (model_prompt, attachments) = model.expand_prompt_for_model(&ui_prompt);
    let prior_plan = if super::progress::is_plan_approval_prompt(&ui_prompt) {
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
            .map(|(_, body, _)| super::progress::extract_plan_steps_from_text(body))
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let risk = council::score_task_risk(&model_prompt, model.bridge_state.risk_threshold());
    model.last_risk_pct = risk.score_pct;
    ctx.push_turn_with_attachments(MessageRole::User, &model_prompt, None, attachments);
    model.chat_log.push(("USER".into(), ui_prompt, GOLD));
    persist_active_session(model, ctx, memory);
    if risk.triggers_council {
        model
            .chat_log
            .push(("M-AGI".into(), risk.banner_ru, CRIMSON));
        launch_council(model, ctx, model_prompt, &rt.bg_tx);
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
    ctx.auto_compact_pct = model.bridge_state.auto_compact_pct();
    match ctx.prepare_for_provider(&profile, memory) {
        Ok(prep) => {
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
            super::clear_live_turn_progress(model);
            model.live_action_summary = "Analyzing request and workspace context...".into();
            model.live_plan_steps = prior_plan;
            super::progress::begin_auto_plan_execution(&mut model.live_plan_steps);
            rt.accum = TurnAccum {
                chat_log_idx: Some(model.chat_log.len()),
                active_model: Some(profile.model.clone()),
                ..TurnAccum::default()
            };
            model
                .chat_log
                .push((profile.id.clone(), String::new(), NEON_GREEN));
            model.streaming = true;
            model.status_msg = format!("STREAMING // {} ({})", profile.id, profile.model);
            rt.chat_abort = Some(spawn_chat_stream(
                model.active_session_uid,
                seq,
                profile,
                prep,
                rt.bg_tx.clone(),
            ));
        }
        Err(e) => model.chat_log.push(("ERROR".into(), e, CRIMSON)),
    }
    false
}

fn core_item_count(bs: &BridgeState, drilled: Option<CoreFolder>) -> usize {
    match drilled {
        None => super::forge_view::core_folders(bs).len(),
        Some(CoreFolder::CoreGroup(i)) => bs.core_groups.get(i).map_or(0, |g| g.skills.len()),
        Some(CoreFolder::Pack(pk)) => bs.packs.get(pk).map_or(0, |p| p.skills.len()),
        Some(CoreFolder::Rules) => bs.rule_defs.len(),
        Some(CoreFolder::Builds) => bs.presets.len(),
    }
}

fn settings_item_count(model: &UiModel) -> usize {
    match model.settings_tab {
        SettingsTab::Core => core_item_count(&model.bridge_state, model.settings_drilled),
        SettingsTab::Ctx => 2 + model.bridge_state.context_defs.len(),
        SettingsTab::Shortcuts => ChatAction::all().len(),
        SettingsTab::Models => OrchestrationRole::ALL.len(),
        SettingsTab::Map => model.code_index.as_ref().map_or(0, |r| {
            r.audit.proposals.len() + r.files.len().min(super::forge_view::MAP_MAX_VISIBLE_FILES)
        }),
    }
}

fn models_picker_item_count(model: &UiModel) -> usize {
    if let Some(q) = &model.models_search {
        let hits = model.search_models_in_scope(q);
        let has_custom = matches!(model.models_nav, ModelsNav::ProviderModels { .. })
            && !q.trim().is_empty()
            && !hits.iter().any(|h| h.model.eq_ignore_ascii_case(q.trim()));
        return hits.len() + usize::from(has_custom);
    }
    if let Some(buf) = &model.custom_model_input {
        if let ModelsNav::ProviderModels { provider_id, .. } = &model.models_nav {
            let filtered = model.filtered_models_for_provider(provider_id, buf);
            let trimmed = buf.trim();
            let has_custom =
                !trimmed.is_empty() && !filtered.iter().any(|m| m.eq_ignore_ascii_case(trimmed));
            return filtered.len() + usize::from(has_custom || trimmed.is_empty());
        }
    }
    match &model.models_nav {
        ModelsNav::Folders => super::state::model_folder_defs().len(),
        ModelsNav::Providers(cat) => model
            .providers
            .iter()
            .filter(|st| st.profile.category == *cat)
            .count(),
        ModelsNav::ProviderModels { provider_id, .. } => {
            model
                .config
                .provider(provider_id)
                .or_else(|| {
                    model
                        .providers
                        .iter()
                        .find(|st| st.profile.id == *provider_id)
                        .map(|st| &st.profile)
                })
                .map_or(0, |p| p.available_models.len())
                + 1
        }
    }
}

fn exp_item_count(model: &UiModel) -> usize {
    match model.exp_tab {
        ExpHarnessTab::Core => core_item_count(&model.exp_state, model.exp_drilled),
        ExpHarnessTab::Target => 2 + model.exp_state.context_defs.len(),
        ExpHarnessTab::Show => 9,
    }
}

/// Opens the interactive `/themes` selector modal with live `↑/↓` palette preview.
pub fn open_theme_picker(model: &mut UiModel) {
    let idx = super::theme::find_theme_index(&model.config.theme).unwrap_or(0);
    model.theme_picker = Some(super::theme::ThemePickerState {
        cursor: idx,
        previous_theme: model.config.theme.clone(),
    });
}

fn handle_theme_picker_key(model: &mut UiModel, key: KeyEvent) {
    let Some(mut picker) = model.theme_picker.take() else {
        return;
    };
    let themes = super::theme::all_themes();
    match key.code {
        KeyCode::Esc => {
            let _ = super::theme::set_active_theme(&picker.previous_theme);
            model.config.theme = picker.previous_theme;
            model.status_msg = format!("THEME RESTORED -> {}", model.config.theme);
            return;
        }
        KeyCode::Up | KeyCode::Char('k') => {
            picker.cursor = if picker.cursor == 0 {
                themes.len() - 1
            } else {
                picker.cursor - 1
            };
            let _ = super::theme::set_active_theme(picker.preview_id());
        }
        KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
            picker.cursor = (picker.cursor + 1) % themes.len();
            let _ = super::theme::set_active_theme(picker.preview_id());
        }
        KeyCode::Enter | KeyCode::Char(' ') => {
            let preset = &themes[picker.cursor.min(themes.len() - 1)];
            let _ = super::theme::set_active_theme(preset.id);
            model.config.theme = preset.id.to_string();
            save_cfg(&model.config);
            model.status_msg = format!("THEME -> {} ({})", preset.id, preset.name);
            model.chat_log.push((
                "THEME".into(),
                format!(
                    "{}: {} ({}) — {}",
                    crate::i18n::tr("Color theme set", "Цветовая тема установлена"),
                    preset.name,
                    preset.id,
                    preset.description()
                ),
                CYAN,
            ));
            return;
        }
        _ => {}
    }
    model.theme_picker = Some(picker);
}

fn push_no_saved_sessions(model: &mut UiModel) {
    model.chat_log.push((
        "SYSTEM".into(),
        crate::i18n::tr(
            "No saved sessions for this project.",
            "Нет сохранённых сессий для этого проекта.",
        )
        .into(),
        STEEL,
    ));
    model.status_msg = "NO SAVED SESSIONS".into();
}

fn record_resumed_session(model: &mut UiModel, title: &str) {
    model.status_msg = format!("RESUMED: {title}");
    model.chat_log.push((
        "SYSTEM".into(),
        format!(
            "{}: {title}",
            crate::i18n::tr("Resumed session", "Восстановлена сессия")
        ),
        NEON_GREEN,
    ));
}

fn push_resume_error(model: &mut UiModel, err: String) {
    model.status_msg = format!("RESUME ERROR: {err}");
    model.chat_log.push(("SYSTEM".into(), err, CRIMSON));
}

fn open_resume_picker(model: &mut UiModel, memory: &MemoryStore) {
    match memory.list_chat_sessions(25) {
        Ok(sessions) if sessions.is_empty() => push_no_saved_sessions(model),
        Ok(sessions) => {
            model.resume_picker = Some(ResumePickerState {
                sessions,
                cursor: 0,
            });
            model.status_msg =
                crate::i18n::tr("RESUME // Select a session", "RESUME // Выберите сессию").into();
        }
        Err(e) => push_resume_error(model, e),
    }
}

fn handle_resume_picker_key(
    model: &mut UiModel,
    memory: &MemoryStore,
    ctx: &mut ContextEngine,
    key: KeyEvent,
) {
    let Some(mut picker) = model.resume_picker.take() else {
        return;
    };
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => {
            model.status_msg = "RESUME CANCELLED".into();
            return;
        }
        KeyCode::Up | KeyCode::Char('k') => {
            picker.cursor = picker.cursor.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if !picker.sessions.is_empty() {
                picker.cursor = (picker.cursor + 1).min(picker.sessions.len() - 1);
            }
        }
        KeyCode::Enter => {
            if let Some(sel) = picker.sessions.get(picker.cursor) {
                let sid = sel.session_id.clone();
                match restore_chat_session_into_active(model, ctx, memory, &sid) {
                    Ok(title) => record_resumed_session(model, &title),
                    Err(e) => push_resume_error(model, e),
                }
            }
            return;
        }
        KeyCode::Char('d' | 'в') | KeyCode::Delete => {
            if let Some(sel) = picker.sessions.get(picker.cursor) {
                let sid = sel.session_id.clone();
                let _ = memory.delete_session(&sid);
                let sessions = memory.list_chat_sessions(25).unwrap_or_default();
                model.status_msg = crate::i18n::tr("Session deleted", "Сессия удалена").into();
                if sessions.is_empty() {
                    return;
                }
                picker.cursor = picker.cursor.min(sessions.len() - 1);
                picker.sessions = sessions;
            }
        }
        _ => {}
    }
    model.resume_picker = Some(picker);
}

fn handle_apply_modal_key(
    model: &mut UiModel,
    bridge: &LoadoutBridge,
    memory: &MemoryStore,
    rt: &RuntimeState,
    key: KeyEvent,
) {
    if matches!(key.code, KeyCode::Enter | KeyCode::Esc | KeyCode::Char(' ')) {
        model.apply_modal = None;
        return;
    }
    if !matches!(key.code, KeyCode::Char('o' | 'O' | 'щ' | 'Щ')) {
        return;
    }
    let Some(modal) = model.apply_modal.as_ref() else {
        return;
    };
    if modal.stage < 3 || (modal.conflict_count == 0 && modal.conflicts.is_empty()) {
        return;
    }
    let source = modal.source;
    let (kit_root, bs, signal_tag, default_target) = match source {
        ApplySource::Settings => (
            rt.kit_root.clone(),
            model.bridge_state.clone(),
            None,
            rt.workspace.clone(),
        ),
        ApplySource::ExpHarness => (
            bridge.kit_root().to_path_buf(),
            model.exp_state.clone(),
            Some("edit:harness"),
            bridge.target_dir().to_path_buf(),
        ),
    };
    let target_dir = if modal.target_dir.as_os_str().is_empty() {
        default_target
    } else {
        modal.target_dir.clone()
    };
    let rerun_bridge = LoadoutBridge::new(kit_root, target_dir.clone());
    let short_t = super::forge_view::shorten_path_display(&bs.target, 34);
    match rerun_bridge.apply_overwrite_conflicts(&bs) {
        Ok(r) => {
            let summary = format!(
                "{} -> {} | +{} ~{} -{} | Conflicts: {}",
                r.adapter,
                short_t,
                r.created.len(),
                r.updated.len(),
                r.removed.len(),
                r.conflicts.len()
            );
            let changed = r.created.len() + r.updated.len() + r.removed.len() + r.overwritten.len();
            if changed > 0 {
                if let Some(tag) = signal_tag {
                    let _ = memory.record_edit_signal(tag, &summary);
                    super::evolve_ctrl::refresh_evolve_state(model, memory);
                }
            }
            match source {
                ApplySource::Settings => {
                    set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
                    model.context_tokens = model.bridge_state.live_startup_tokens();
                }
                ApplySource::ExpHarness => {
                    model.show_preview = rerun_bridge.preview(&model.exp_state).ok();
                }
            }
            model.status_msg = format!(
                "OVERWRITTEN -> {short_t} ({} overwritten, {} conflicts)",
                r.overwritten.len(),
                r.conflicts.len()
            );
            let backups_str = if r.backups.is_empty() {
                crate::i18n::tr("none", "нет").to_string()
            } else {
                r.backups.join(", ")
            };
            model.chat_log.push((
                "APPLY".into(),
                format!(
                    "{} ({short_t}): {} {} {}, {}: {backups_str}, {}: {}",
                    r.adapter,
                    crate::i18n::tr("overwritten", "перезаписано"),
                    r.overwritten.len(),
                    crate::i18n::tr("conflicting files", "конфликтных файлов"),
                    crate::i18n::tr("backups", "бэкапы"),
                    crate::i18n::tr("remaining conflicts", "осталось конфликтов"),
                    r.conflicts.len()
                ),
                if r.conflicts.is_empty() {
                    NEON_GREEN
                } else {
                    GOLD
                },
            ));
            model.apply_modal = Some(ApplyModalState {
                stage: 3,
                conflict_count: r.conflicts.len(),
                summary,
                conflicts: r.conflicts,
                overwritten: r.overwritten,
                backups: r.backups,
                error: None,
                target_dir,
                source,
            });
        }
        Err(e) => {
            if let Some(m) = model.apply_modal.as_mut() {
                m.error = Some(e.clone());
            }
            model.status_msg = format!("APPLY OVERWRITE ERROR: {e}");
            model.chat_log.push((
                "APPLY".into(),
                format!(
                    "{}: {e}",
                    crate::i18n::tr("Conflict overwrite error", "Ошибка перезаписи конфликтов")
                ),
                CRIMSON,
            ));
        }
    }
}

fn apply_loadout_report(
    model: &mut UiModel,
    bridge: &LoadoutBridge,
    bs: &BridgeState,
    memory: &MemoryStore,
    source: ApplySource,
    signal_tag: Option<&str>,
) -> Result<usize, String> {
    let r = bridge.apply(bs)?;
    let short_t = super::forge_view::shorten_path_display(&bs.target, 34);
    let summary = format!(
        "{} -> {} | +{} ~{} -{} | Conflicts: {}",
        r.adapter,
        short_t,
        r.created.len(),
        r.updated.len(),
        r.removed.len(),
        r.conflicts.len()
    );
    let changed = r.created.len() + r.updated.len() + r.removed.len();
    if changed > 0 {
        if let Some(tag) = signal_tag {
            let _ = memory.record_edit_signal(tag, &summary);
            super::evolve_ctrl::refresh_evolve_state(model, memory);
        }
    }
    model.status_msg = format!("APPLIED -> {short_t} ({} conflicts)", r.conflicts.len());
    model.apply_modal = Some(ApplyModalState {
        stage: 1,
        conflict_count: r.conflicts.len(),
        summary,
        conflicts: r.conflicts.clone(),
        overwritten: r.overwritten,
        backups: r.backups,
        error: None,
        target_dir: bridge.target_dir().to_path_buf(),
        source,
    });
    Ok(r.conflicts.len())
}

/// Applies `F3 3:SETTINGS` loadout and context configuration to the current project workspace.
pub fn apply_current_project_settings(
    model: &mut UiModel,
    rt: &RuntimeState,
    memory: &MemoryStore,
) {
    let cur_bridge = LoadoutBridge::new(rt.kit_root.clone(), rt.workspace.clone());
    let bs = model.bridge_state.clone();
    match apply_loadout_report(model, &cur_bridge, &bs, memory, ApplySource::Settings, None) {
        Ok(_) => {
            set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
            model.context_tokens = model.bridge_state.live_startup_tokens();
        }
        Err(e) => model.status_msg = format!("APPLY ERROR: {e}"),
    }
}

/// Applies `F6 6:EXP.HARNESS` loadout to `bridge.target_dir()` and opens the `3/3 ACCEPTED` modal.
pub fn apply_harness_to_target(model: &mut UiModel, bridge: &LoadoutBridge, memory: &MemoryStore) {
    let bs = model.exp_state.clone();
    match apply_loadout_report(
        model,
        bridge,
        &bs,
        memory,
        ApplySource::ExpHarness,
        Some("edit:harness"),
    ) {
        Ok(_) => {
            model.show_preview = bridge.preview(&model.exp_state).ok();
        }
        Err(e) => model.status_msg = format!("APPLY ERROR: {e}"),
    }
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn picker_base_and_prefix(input: &str) -> (PathBuf, String) {
    let expanded = expand_tilde(input);
    if expanded.is_dir() {
        (expanded, String::new())
    } else {
        let base = expanded
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let prefix = expanded
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        (base, prefix)
    }
}

/// Refreshes the subdirectory suggestions inside `PathPickerState` from `picker.input`.
pub fn refresh_path_picker_dirs(picker: &mut PathPickerState) {
    let (base, prefix) = picker_base_and_prefix(&picker.input);
    let mut dirs = vec!["..".to_string()];
    if let Ok(rd) = std::fs::read_dir(&base) {
        let mut found: Vec<String> = rd
            .flatten()
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|name| {
                (prefix.starts_with('.') || !name.starts_with('.')) && name.starts_with(&prefix)
            })
            .collect();
        found.sort();
        found.truncate(24);
        dirs.extend(found);
    }
    picker.subdirs = dirs;
    picker.dir_cursor = picker
        .dir_cursor
        .min(picker.subdirs.len().saturating_sub(1));
}

/// Opens the interactive target-project directory picker seeded with `model.target_path`.
pub fn open_path_picker(model: &mut UiModel) {
    let mut input = model.target_path.clone();
    if !input.ends_with('/') {
        input.push('/');
    }
    let mut picker = PathPickerState {
        input,
        subdirs: Vec::new(),
        dir_cursor: 0,
        error: None,
    };
    refresh_path_picker_dirs(&mut picker);
    model.path_picker = Some(picker);
}

fn handle_path_picker_key(model: &mut UiModel, bridge: &mut LoadoutBridge, key: KeyEvent) {
    let Some(mut picker) = model.path_picker.take() else {
        return;
    };
    match key.code {
        KeyCode::Esc => return,
        KeyCode::Up => picker.dir_cursor = picker.dir_cursor.saturating_sub(1),
        KeyCode::Down if !picker.subdirs.is_empty() => {
            picker.dir_cursor = (picker.dir_cursor + 1).min(picker.subdirs.len() - 1);
        }
        KeyCode::Tab | KeyCode::Right if !picker.subdirs.is_empty() => {
            let chosen = picker.subdirs[picker.dir_cursor.min(picker.subdirs.len() - 1)].clone();
            let (base, _) = picker_base_and_prefix(&picker.input);
            let next_dir = if chosen == ".." {
                base.canonicalize()
                    .ok()
                    .and_then(|c| c.parent().map(Path::to_path_buf))
                    .unwrap_or_else(|| base.join(".."))
            } else {
                base.join(chosen)
            };
            let mut s = next_dir.display().to_string();
            if !s.ends_with('/') {
                s.push('/');
            }
            picker.input = s;
            picker.dir_cursor = 0;
            picker.error = None;
            refresh_path_picker_dirs(&mut picker);
        }
        KeyCode::Backspace => {
            picker.input.pop();
            picker.error = None;
            refresh_path_picker_dirs(&mut picker);
        }
        KeyCode::Char(c)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            picker.input.push(c);
            picker.error = None;
            refresh_path_picker_dirs(&mut picker);
        }
        KeyCode::Enter => {
            let raw = picker.input.trim();
            if raw.is_empty() {
                picker.error = Some(
                    crate::i18n::tr(
                        "Specify a path to the project folder",
                        "Укажи путь к папке проекта",
                    )
                    .into(),
                );
                model.path_picker = Some(picker);
                return;
            }
            let expanded = expand_tilde(raw);
            let abs = if expanded.is_absolute() {
                expanded
            } else {
                std::env::current_dir()
                    .unwrap_or_else(|_| PathBuf::from("."))
                    .join(expanded)
            };
            if abs.exists() && !abs.is_dir() {
                picker.error = Some(
                    crate::i18n::tr(
                        "The specified path is a file, not a directory",
                        "Указанный путь — это файл, а не каталог",
                    )
                    .into(),
                );
                model.path_picker = Some(picker);
                return;
            }
            if !abs.exists() {
                if let Err(e) = std::fs::create_dir_all(&abs) {
                    picker.error = Some(format!(
                        "{}: {e}",
                        crate::i18n::tr("Failed to create folder", "Не удалось создать папку")
                    ));
                    model.path_picker = Some(picker);
                    return;
                }
            }
            let canon = abs.canonicalize().unwrap_or(abs);
            bridge.set_target_dir(canon.clone());
            model.target_path = canon.display().to_string();
            model.exp_state.target = model.target_path.clone();
            model.show_preview = bridge.preview(&model.exp_state).ok();
            model.status_msg = format!(
                "PATH -> {}",
                super::forge_view::shorten_path_display(&model.target_path, 38)
            );
            return;
        }
        _ => {}
    }
    model.path_picker = Some(picker);
}

fn handle_core_tab_key(
    bs: &mut BridgeState,
    cursor: &mut usize,
    drilled: &mut Option<CoreFolder>,
    bridge: &LoadoutBridge,
    code: KeyCode,
    status_msg: &mut String,
) {
    let cur = *cursor;
    match *drilled {
        None => {
            let folders = super::forge_view::core_folders(bs);
            let Some(&folder) = folders.get(cur) else {
                return;
            };
            match code {
                KeyCode::Enter | KeyCode::Right => {
                    *drilled = Some(folder);
                    *cursor = 0;
                }
                KeyCode::Char(' ') => match folder {
                    CoreFolder::CoreGroup(i) => {
                        bs.toggle_core_group(i);
                    }
                    CoreFolder::Pack(pk) => {
                        bs.toggle_pack(pk);
                    }
                    CoreFolder::Rules | CoreFolder::Builds => {
                        *drilled = Some(folder);
                        *cursor = 0;
                    }
                },
                _ => {}
            }
        }
        Some(folder) => {
            if matches!(code, KeyCode::Left | KeyCode::Backspace | KeyCode::Esc) {
                let back_idx = super::forge_view::core_folders(bs)
                    .iter()
                    .position(|f| *f == folder)
                    .unwrap_or(0);
                *drilled = None;
                *cursor = back_idx;
                return;
            }
            match folder {
                CoreFolder::CoreGroup(gi)
                    if matches!(code, KeyCode::Char(' ') | KeyCode::Enter) =>
                {
                    if let Some((n, b)) = bs
                        .core_groups
                        .get(gi)
                        .and_then(|g| g.skills.get(cur))
                        .map(|s| (s.name.clone(), s.branch.clone()))
                    {
                        bs.toggle_skill(&n, &b);
                    }
                }
                CoreFolder::Pack(pk) => {
                    if code == KeyCode::Char('p') {
                        bs.toggle_pack(pk);
                    } else if matches!(code, KeyCode::Char(' ') | KeyCode::Enter) {
                        if let Some((n, b)) = bs
                            .packs
                            .get(pk)
                            .and_then(|p| p.skills.get(cur))
                            .map(|s| (s.name.clone(), s.branch.clone()))
                        {
                            bs.toggle_skill(&n, &b);
                        }
                    }
                }
                CoreFolder::Rules if matches!(code, KeyCode::Char(' ') | KeyCode::Enter) => {
                    if let Some(k) = bs.rule_defs.get(cur).map(|r| r.key.clone()) {
                        bs.toggle_rule(&k);
                    }
                }
                CoreFolder::Builds if matches!(code, KeyCode::Enter | KeyCode::Char(' ')) => {
                    if let Some(pid) = bs.presets.get(cur).map(|p| p.id.clone()) {
                        match bridge.fetch_state(Some(&bs.loadout.adapter), Some(&pid)) {
                            Ok(mut ns) => {
                                ns.target = bs.target.clone();
                                *bs = ns;
                                *status_msg = format!("PRESET: {pid}");
                            }
                            Err(e) => *status_msg = format!("PRESET ERROR: {e}"),
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn handle_shortcut_recorder_key(model: &mut UiModel, key: KeyEvent) {
    let Some(mut rec) = model.shortcut_recorder.take() else {
        return;
    };
    match rec.feed_key(key) {
        RecordStep::Continue => {
            model.shortcut_recorder = Some(rec);
        }
        RecordStep::Cancel => {
            model.shortcut_recorder = None;
            model.status_msg = "SHORTCUT EDIT CANCELLED".into();
        }
        RecordStep::Commit(binding) => {
            let disp = binding.display();
            let conflict = model.shortcuts.set_binding(rec.action, binding);
            model.config.shortcuts = model.shortcuts.export_overrides();
            save_cfg(&model.config);
            model.shortcut_recorder = None;
            model.status_msg = match conflict {
                Some(other) => {
                    format!(
                        "SAVED {} = {disp} (swapped {})",
                        rec.action.id(),
                        other.id()
                    )
                }
                None => format!("SAVED {} = {disp}", rec.action.id()),
            };
        }
    }
}

fn handle_settings_key(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    rt: &RuntimeState,
    key: KeyEvent,
) -> bool {
    if model.api_key_input.is_some() {
        handle_api_key_modal_key(model, rt, key);
        return false;
    }
    if model.base_url_input.is_some() {
        handle_base_url_modal_key(model, rt, key);
        return false;
    }
    if model.settings_tab == SettingsTab::Models && model.models_assign_role.is_some() {
        if model.models_search.is_some() {
            handle_models_search_key(model, rt, key);
            return false;
        }
        if model.custom_model_input.is_some() {
            handle_custom_model_key(model, key);
            return false;
        }
    }
    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Tab => {
            let all = SettingsTab::all();
            model.settings_tab = all[(all
                .iter()
                .position(|t| *t == model.settings_tab)
                .unwrap_or(0)
                + 1)
                % all.len()];
            (model.settings_cursor, model.settings_drilled) = (0, None);
            model.models_assign_role = None;
            model.models_assign_session = false;
            model.models_search = None;
            model.custom_model_input = None;
            model.api_key_input = None;
            model.base_url_input = None;
        }
        KeyCode::Char(c @ '1'..='5') => {
            (
                model.settings_tab,
                model.settings_cursor,
                model.settings_drilled,
            ) = (SettingsTab::all()[(c as usize) - ('1' as usize)], 0, None);
            model.models_assign_role = None;
            model.models_assign_session = false;
            model.models_search = None;
            model.custom_model_input = None;
            model.api_key_input = None;
            model.base_url_input = None;
        }
        _ if model.settings_tab == SettingsTab::Models => {
            if model.models_assign_role.is_some() {
                return handle_models_picker_key(model, rt, key);
            }
            if key.code == KeyCode::Char('a') {
                apply_current_project_settings(model, rt, memory);
            } else {
                handle_models_role_list_key(model, rt, key);
            }
        }
        KeyCode::Up => {
            if model.settings_cursor == 0 && model.settings_drilled.is_none() {
                model.nav_focus = NavFocus::SubTabs;
            } else {
                model.settings_cursor = model.settings_cursor.saturating_sub(1);
            }
        }
        KeyCode::Char('k') => {
            model.settings_cursor = model.settings_cursor.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            let n = settings_item_count(model);
            if n > 0 {
                model.settings_cursor = (model.settings_cursor + 1).min(n - 1);
            }
        }
        KeyCode::Char('a') => apply_current_project_settings(model, rt, memory),
        _ => apply_settings_tab_action(model, memory, rt, key.code),
    }
    false
}

fn apply_settings_tab_action(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    rt: &RuntimeState,
    code: KeyCode,
) {
    let cur = model.settings_cursor;
    match model.settings_tab {
        SettingsTab::Core => {
            let cur_bridge = LoadoutBridge::new(rt.kit_root.clone(), rt.workspace.clone());
            handle_core_tab_key(
                &mut model.bridge_state,
                &mut model.settings_cursor,
                &mut model.settings_drilled,
                &cur_bridge,
                code,
                &mut model.status_msg,
            );
            set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
            model.context_tokens = model.bridge_state.live_startup_tokens();
        }
        SettingsTab::Ctx => {
            if cur == 0 {
                if code == KeyCode::Enter {
                    open_theme_picker(model);
                } else if matches!(code, KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')) {
                    let delta = if code == KeyCode::Left { -1 } else { 1 };
                    let preset = super::theme::cycle_theme_from(&model.config.theme, delta);
                    model.config.theme = preset.id.to_string();
                    save_cfg(&model.config);
                    model.status_msg = format!("THEME -> {} ({})", preset.id, preset.name);
                }
            } else if cur == 1 {
                if matches!(
                    code,
                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') | KeyCode::Enter
                ) {
                    let next = crate::i18n::UiLang::from_code(&model.config.language).toggle();
                    apply_ui_language(model, next);
                }
            } else if matches!(
                code,
                KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') | KeyCode::Enter
            ) {
                if let Some(k) = model
                    .bridge_state
                    .context_defs
                    .get(cur - 2)
                    .map(|c| c.key.clone())
                {
                    model
                        .bridge_state
                        .cycle_context_value(&k, if code == KeyCode::Left { -1 } else { 1 });
                    if k == "m_agi_idle_timeout_secs" {
                        set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
                    }
                }
            }
        }
        SettingsTab::Shortcuts => {
            let actions = ChatAction::all();
            let Some(&action) = actions.get(cur) else {
                return;
            };
            match code {
                KeyCode::Enter => {
                    model.shortcut_recorder = Some(ShortcutRecorder::new(action));
                    model.status_msg = format!(
                        "EDIT SHORTCUT: {} ({})",
                        action.label_ru(),
                        crate::i18n::tr("up to 3 keys", "до 3 кнопок")
                    );
                }
                KeyCode::Char('r') => {
                    model.shortcuts.reset_action(action);
                    model.config.shortcuts = model.shortcuts.export_overrides();
                    save_cfg(&model.config);
                    model.status_msg = format!(
                        "RESET {} -> {}",
                        action.id(),
                        action.default_binding().display()
                    );
                }
                KeyCode::Char('R') => {
                    model.shortcuts.reset_all();
                    model.config.shortcuts.clear();
                    save_cfg(&model.config);
                    model.status_msg = "ALL SHORTCUTS RESET TO DEFAULTS".into();
                }
                _ => {}
            }
        }
        SettingsTab::Models => {}
        SettingsTab::Map => match code {
            KeyCode::Char('r' | 'к') => {
                model.code_index_loading = true;
                super::spawn_code_index(rt.workspace.clone(), Arc::clone(memory), rt.bg_tx.clone());
                model.status_msg = crate::i18n::tr(
                    "MAP: reindexing Merkle tree...",
                    "MAP: переиндексация Merkle-дерева...",
                )
                .into();
            }
            KeyCode::Char('g' | 'п') => {
                if let Some(ref rep) = model.code_index {
                    match crate::code_index::write_code_map_md(&rt.workspace, rep, memory) {
                        Ok(_) => {
                            model.status_msg = crate::i18n::tr(
                                "MAP: .project-context/code-map.md updated",
                                "MAP: .project-context/code-map.md обновлён",
                            )
                            .into();
                        }
                        Err(err) => {
                            model.status_msg = format!("MAP ERROR: {err}");
                        }
                    }
                }
            }
            KeyCode::Enter => {
                if let Some(ref rep) = model.code_index {
                    if let Some(prop) = rep.audit.proposals.get(cur) {
                        let title = prop.title.clone();
                        let prompt = prop.chat_prompt.clone();
                        super::input_edit::replace_input_buffer(model, prompt);
                        model.screen = ActiveScreen::Chat;
                        model.status_msg = format!(
                            "{} '{title}' {}",
                            crate::i18n::tr("Restructuring plan", "План реструктуризации"),
                            crate::i18n::tr(
                                "inserted into chat — press Enter",
                                "подставлен в чат — нажмите Enter"
                            )
                        );
                    }
                }
            }
            _ => {}
        },
    }
}

fn handle_exp_harness_key(
    model: &mut UiModel,
    bridge: &mut LoadoutBridge,
    memory: &MemoryStore,
    key: KeyEvent,
) -> bool {
    if model.path_picker.is_some() {
        handle_path_picker_key(model, bridge, key);
        return false;
    }
    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Tab => {
            let all = ExpHarnessTab::all();
            model.exp_tab =
                all[(all.iter().position(|t| *t == model.exp_tab).unwrap_or(0) + 1) % all.len()];
            (model.exp_cursor, model.exp_drilled) = (0, None);
            if model.exp_tab == ExpHarnessTab::Show {
                model.show_preview = bridge.preview(&model.exp_state).ok();
            }
        }
        KeyCode::Char(c @ '1'..='3') => {
            (model.exp_tab, model.exp_cursor, model.exp_drilled) =
                (ExpHarnessTab::all()[(c as usize) - ('1' as usize)], 0, None);
            if model.exp_tab == ExpHarnessTab::Show {
                model.show_preview = bridge.preview(&model.exp_state).ok();
            }
        }
        KeyCode::Up => {
            if model.exp_cursor == 0 && model.exp_drilled.is_none() && model.path_picker.is_none() {
                model.nav_focus = NavFocus::SubTabs;
            } else {
                model.exp_cursor = model.exp_cursor.saturating_sub(1);
            }
        }
        KeyCode::Char('k') => {
            model.exp_cursor = model.exp_cursor.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            let n = exp_item_count(model);
            if n > 0 {
                model.exp_cursor = (model.exp_cursor + 1).min(n - 1);
            }
        }
        KeyCode::Char('a') => apply_harness_to_target(model, bridge, memory),
        _ => apply_exp_harness_tab_action(model, bridge, memory, key.code),
    }
    false
}

fn apply_exp_harness_tab_action(
    model: &mut UiModel,
    bridge: &LoadoutBridge,
    memory: &MemoryStore,
    code: KeyCode,
) {
    let cur = model.exp_cursor;
    match model.exp_tab {
        ExpHarnessTab::Core => {
            handle_core_tab_key(
                &mut model.exp_state,
                &mut model.exp_cursor,
                &mut model.exp_drilled,
                bridge,
                code,
                &mut model.status_msg,
            );
        }
        ExpHarnessTab::Target => {
            if cur == 0 {
                if matches!(code, KeyCode::Enter | KeyCode::Char(' ')) {
                    open_path_picker(model);
                }
            } else if cur == 1 {
                if matches!(
                    code,
                    KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') | KeyCode::Enter
                ) {
                    let delta = if code == KeyCode::Left { -1 } else { 1 };
                    let next = model.exp_state.cycle_adapter(delta);
                    model.status_msg = format!("TARGET CLI -> {next}");
                }
            } else if matches!(
                code,
                KeyCode::Left | KeyCode::Right | KeyCode::Char(' ') | KeyCode::Enter
            ) {
                if let Some(k) = model
                    .exp_state
                    .context_defs
                    .get(cur - 2)
                    .map(|c| c.key.clone())
                {
                    model
                        .exp_state
                        .cycle_context_value(&k, if code == KeyCode::Left { -1 } else { 1 });
                }
            }
        }
        ExpHarnessTab::Show => match code {
            KeyCode::Char('r') => {
                model.show_preview = bridge.preview(&model.exp_state).ok();
                model.status_msg = "PREVIEW REFRESHED".into();
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                if cur == 1 {
                    model.exp_tab = ExpHarnessTab::Target;
                    model.exp_cursor = 0;
                    open_path_picker(model);
                } else if cur == 2 {
                    let next = model.exp_state.cycle_adapter(1);
                    model.show_preview = bridge.preview(&model.exp_state).ok();
                    model.status_msg = format!("TARGET CLI -> {next}");
                } else {
                    apply_harness_to_target(model, bridge, memory);
                }
            }
            _ => {}
        },
    }
}

fn save_cfg(cfg: &AppConfig) {
    if let Some(p) = AppConfig::default_config_path() {
        let _ = cfg.save_to_path(&p);
    }
}

fn apply_ui_language(model: &mut UiModel, next: crate::i18n::UiLang) {
    model.config.language = next.code().to_string();
    crate::i18n::set_active_lang(&model.config.language);
    save_cfg(&model.config);
    model.status_msg = format!("LANGUAGE: {}", next.display_name());
}

fn open_session_model_picker(model: &mut UiModel) {
    model.screen = ActiveScreen::Settings;
    model.settings_tab = SettingsTab::Models;
    model.settings_role_cursor = 0;
    model.models_assign_role = Some(OrchestrationRole::Head);
    model.models_assign_session = true;
    model.models_nav = ModelsNav::Folders;
    model.models_cursor = 0;
    model.models_search = None;
    model.custom_model_input = None;
    model.api_key_input = None;
    model.base_url_input = None;
    model.status_msg = format!(
        "MODELS // {} #{}",
        crate::i18n::tr("SELECT MODEL FOR SESSION", "ВЫБОР МОДЕЛИ ДЛЯ СЕССИИ"),
        model.active_session_idx + 1
    );
}

fn open_head_model_picker(model: &mut UiModel) {
    model.screen = ActiveScreen::Settings;
    model.settings_tab = SettingsTab::Models;
    model.settings_role_cursor = 0;
    model.models_assign_role = Some(OrchestrationRole::Head);
    model.models_assign_session = false;
    model.models_nav = ModelsNav::Folders;
    model.models_cursor = 0;
    model.models_search = None;
    model.custom_model_input = None;
    model.api_key_input = None;
    model.base_url_input = None;
    model.status_msg = crate::i18n::tr(
        "MODELS // SELECT MODEL FOR HEAD",
        "MODELS // ВЫБОР МОДЕЛИ ДЛЯ HEAD",
    )
    .into();
}

/// Refreshes local provider state and triggers a non-blocking live model catalog sync.
fn trigger_live_model_sync(model: &mut UiModel, rt: &RuntimeState) {
    model.providers = discover_providers(&model.config);
    super::spawn_live_model_sync(model.config.clone(), rt.bg_tx.clone());
    model.status_msg = "SYNCING LIVE MODELS (API · CLI · REGISTRY)...".into();
}

fn assign_role_model(
    model: &mut UiModel,
    role: OrchestrationRole,
    provider_id: &str,
    model_name: &str,
) {
    let spec = format!("{provider_id}@{model_name}");
    if model.models_assign_session {
        model.active_session_model = Some(spec);
        model.models_assign_session = false;
        model.models_assign_role = None;
        model.models_search = None;
        model.custom_model_input = None;
        model.models_cursor = 0;
        model.screen = ActiveScreen::Chat;
        let sess_num = model.active_session_idx + 1;
        model.status_msg = format!("SESSION #{sess_num} MODEL: {provider_id} ({model_name})");
        model.chat_log.push((
            "SYSTEM".into(),
            format!(
                "{} #{sess_num} -> {provider_id} ({model_name}) ({})",
                crate::i18n::tr("Session model", "Модель сессии"),
                crate::i18n::tr(
                    "default in settings unchanged",
                    "базовая в настройках не изменена"
                )
            ),
            CYAN,
        ));
        return;
    }
    if role == OrchestrationRole::Head {
        model.config.select_provider_model(provider_id, model_name);
        model.config.set_role_spec(OrchestrationRole::Head, &spec);
        model.providers = discover_providers(&model.config);
    } else {
        model.config.set_role_spec(role, &spec);
        match role {
            OrchestrationRole::Melchior => {
                model.council_cols[0].provider_id = provider_id.to_string();
                model.council_cols[0].model = model_name.to_string();
            }
            OrchestrationRole::Balthasar => {
                model.council_cols[1].provider_id = provider_id.to_string();
                model.council_cols[1].model = model_name.to_string();
            }
            OrchestrationRole::Casper => {
                model.council_cols[2].provider_id = provider_id.to_string();
                model.council_cols[2].model = model_name.to_string();
            }
            _ => {}
        }
    }
    save_cfg(&model.config);
    model.status_msg = format!("{} -> {provider_id} ({model_name})", role.label());
    if let Some(pos) = OrchestrationRole::ALL.iter().position(|&r| r == role) {
        model.settings_role_cursor = pos;
    }
    model.models_assign_role = None;
    model.models_search = None;
    model.custom_model_input = None;
    model.models_cursor = 0;
}

fn exit_models_picker_to_roles(model: &mut UiModel) {
    if model.models_assign_session {
        model.models_assign_session = false;
        model.models_assign_role = None;
        model.models_search = None;
        model.custom_model_input = None;
        model.api_key_input = None;
        model.base_url_input = None;
        model.models_cursor = 0;
        model.screen = ActiveScreen::Chat;
        return;
    }
    if let Some(role) = model.models_assign_role {
        if let Some(pos) = OrchestrationRole::ALL.iter().position(|&r| r == role) {
            model.settings_role_cursor = pos;
        }
    }
    model.models_assign_role = None;
    model.models_search = None;
    model.custom_model_input = None;
    model.api_key_input = None;
    model.base_url_input = None;
    model.models_cursor = 0;
}

fn handle_models_role_list_key(model: &mut UiModel, rt: &RuntimeState, key: KeyEvent) {
    let max_idx = OrchestrationRole::ALL.len() - 1;
    match key.code {
        KeyCode::Up => {
            if model.settings_role_cursor == 0 {
                model.nav_focus = NavFocus::SubTabs;
            } else {
                model.settings_role_cursor -= 1;
            }
        }
        KeyCode::Char('k') => {
            model.settings_role_cursor = model.settings_role_cursor.saturating_sub(1);
        }
        KeyCode::Down | KeyCode::Char('j') => {
            model.settings_role_cursor = (model.settings_role_cursor + 1).min(max_idx);
        }
        KeyCode::Enter | KeyCode::Right => {
            let role = OrchestrationRole::ALL[model.settings_role_cursor.min(max_idx)];
            model.models_assign_role = Some(role);
            model.models_assign_session = false;
            model.models_nav = ModelsNav::Folders;
            model.models_cursor = 0;
            model.models_search = None;
            model.custom_model_input = None;
            model.status_msg = format!(
                "{} {}",
                crate::i18n::tr("SELECT MODEL FOR", "ВЫБОР МОДЕЛИ ДЛЯ"),
                role.label()
            );
        }
        KeyCode::Backspace | KeyCode::Delete => {
            let role = OrchestrationRole::ALL[model.settings_role_cursor.min(max_idx)];
            if matches!(
                role,
                OrchestrationRole::Orchestrator
                    | OrchestrationRole::Scout
                    | OrchestrationRole::Developer
                    | OrchestrationRole::Checker
                    | OrchestrationRole::Reviewer
            ) {
                model.config.set_role_spec(role, "");
                save_cfg(&model.config);
                model.status_msg = format!("{} -> (= HEAD)", role.label());
            } else {
                model.status_msg = format!(
                    "{} {}",
                    role.label(),
                    crate::i18n::tr(
                        "is set explicitly (does not inherit HEAD)",
                        "задаётся явно (не наследует от HEAD)"
                    )
                );
            }
        }
        KeyCode::Char('r' | 'к' | 'К') => trigger_live_model_sync(model, rt),
        _ => {}
    }
}

fn handle_models_search_key(model: &mut UiModel, rt: &RuntimeState, key: KeyEvent) {
    let role = model.models_assign_role.unwrap_or(OrchestrationRole::Head);
    let query = model.models_search.clone().unwrap_or_default();
    let hits = model.search_models_in_scope(&query);
    let has_custom_row = matches!(model.models_nav, ModelsNav::ProviderModels { .. })
        && !query.trim().is_empty()
        && !hits
            .iter()
            .any(|h| h.model.eq_ignore_ascii_case(query.trim()));
    let total_rows = hits.len() + usize::from(has_custom_row);

    match (key.code, key.modifiers) {
        (KeyCode::Esc, _) => {
            model.models_search = None;
            model.models_cursor = 0;
        }
        (KeyCode::Up, _) => {
            model.models_cursor = model.models_cursor.saturating_sub(1);
        }
        (KeyCode::Down, _) => {
            if total_rows > 0 {
                model.models_cursor = (model.models_cursor + 1).min(total_rows - 1);
            }
        }
        (KeyCode::Tab | KeyCode::Right, _) => {
            let sel = model.models_cursor.min(hits.len().saturating_sub(1));
            if let Some(hit) = hits.get(sel) {
                if let Some(comp) = super::state::compute_ghost_completion(&query, &hit.model) {
                    model.models_search = Some(comp);
                    model.models_cursor = 0;
                }
            }
        }
        (KeyCode::Backspace, _) => {
            if let Some(q) = model.models_search.as_mut() {
                q.pop();
            }
            model.models_cursor = 0;
        }
        (KeyCode::Char('u' | 'г' | 'Г'), mods) | (KeyCode::Delete, mods)
            if mods.contains(KeyModifiers::CONTROL) =>
        {
            if let Some(q) = model.models_search.as_mut() {
                q.clear();
            }
            model.models_cursor = 0;
        }
        (KeyCode::Char('r' | 'к' | 'К'), mods) if mods.contains(KeyModifiers::CONTROL) => {
            trigger_live_model_sync(model, rt);
        }
        (KeyCode::Enter, _) => {
            if model.models_cursor < hits.len() {
                let hit = &hits[model.models_cursor];
                assign_role_model(model, role, &hit.provider_id, &hit.model);
            } else if has_custom_row {
                if let ModelsNav::ProviderModels { provider_id, .. } = model.models_nav.clone() {
                    let entered = query.trim().to_string();
                    assign_role_model(model, role, &provider_id, &entered);
                }
            }
        }
        (KeyCode::Char(c), mods) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            if let Some(q) = model.models_search.as_mut() {
                q.push(c);
            }
            model.models_cursor = 0;
        }
        _ => {}
    }
}

fn handle_custom_model_key(model: &mut UiModel, key: KeyEvent) {
    let role = model.models_assign_role.unwrap_or(OrchestrationRole::Head);
    let ModelsNav::ProviderModels { provider_id, .. } = model.models_nav.clone() else {
        if matches!(key.code, KeyCode::Esc) {
            model.custom_model_input = None;
            model.models_cursor = 0;
        }
        return;
    };
    let buf_str = model.custom_model_input.clone().unwrap_or_default();
    let filtered = model.filtered_models_for_provider(&provider_id, &buf_str);
    let trimmed = buf_str.trim();
    let has_custom_row =
        !trimmed.is_empty() && !filtered.iter().any(|m| m.eq_ignore_ascii_case(trimmed));
    let total_rows = filtered.len() + usize::from(has_custom_row || trimmed.is_empty());

    match key.code {
        KeyCode::Esc => {
            model.custom_model_input = None;
            model.models_cursor = 0;
        }
        KeyCode::Up => {
            model.models_cursor = model.models_cursor.saturating_sub(1);
        }
        KeyCode::Down => {
            if total_rows > 0 {
                model.models_cursor = (model.models_cursor + 1).min(total_rows - 1);
            }
        }
        KeyCode::Tab | KeyCode::Right => {
            let sel = model.models_cursor.min(filtered.len().saturating_sub(1));
            if let Some(best) = filtered.get(sel) {
                if let Some(comp) = super::state::compute_ghost_completion(&buf_str, best) {
                    model.custom_model_input = Some(comp);
                    model.models_cursor = 0;
                }
            }
        }
        KeyCode::Backspace => {
            if let Some(buf) = model.custom_model_input.as_mut() {
                buf.pop();
            }
            model.models_cursor = 0;
        }
        KeyCode::Enter => {
            let chosen = if model.models_cursor < filtered.len() {
                filtered[model.models_cursor].clone()
            } else {
                trimmed.to_string()
            };
            if !chosen.is_empty() {
                assign_role_model(model, role, &provider_id, &chosen);
            } else {
                model.custom_model_input = None;
                model.models_cursor = 0;
            }
        }
        KeyCode::Char(c)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            if let Some(buf) = model.custom_model_input.as_mut() {
                buf.push(c);
            }
            model.models_cursor = 0;
        }
        _ => {}
    }
}

fn is_paste_chord(key: KeyEvent) -> bool {
    (key.modifiers.contains(KeyModifiers::CONTROL)
        && matches!(key.code, KeyCode::Char('v' | 'V' | 'м' | 'М')))
        || (key.modifiers == KeyModifiers::ALT && matches!(key.code, KeyCode::Char('v' | 'V')))
        || (key.modifiers.contains(KeyModifiers::SHIFT) && key.code == KeyCode::Insert)
}

/// Applies common line-editing keys (`Backspace`, `Delete`/`Ctrl+U`, printable chars) to a modal buffer.
fn apply_modal_text_key(buf: &mut String, key: KeyEvent) -> bool {
    match (key.code, key.modifiers) {
        (KeyCode::Backspace, _) => {
            buf.pop();
            true
        }
        (KeyCode::Delete, _) => {
            buf.clear();
            true
        }
        (KeyCode::Char('u' | 'U' | 'г' | 'Г'), mods) if mods.contains(KeyModifiers::CONTROL) => {
            buf.clear();
            true
        }
        (KeyCode::Char(c), mods) if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
            buf.push(c);
            true
        }
        _ => false,
    }
}

/// Handles keyboard input while the API-key entry modal is active in `4:MODELS`.
fn handle_api_key_modal_key(model: &mut UiModel, rt: &RuntimeState, key: KeyEvent) {
    if key.code == KeyCode::Esc {
        model.api_key_input = None;
        model.status_msg = "API KEY CANCELLED".into();
        return;
    }
    if key.code == KeyCode::Enter {
        let Some(m) = model.api_key_input.take() else {
            return;
        };
        match crate::config::save_api_key(&m.env_var, &m.buffer) {
            Ok(()) => {
                model.providers = discover_providers(&model.config);
                super::spawn_live_model_sync(model.config.clone(), rt.bg_tx.clone());
                if m.buffer.trim().is_empty() {
                    model.status_msg =
                        format!("CLEARED API KEY FOR {} ({})", m.provider_id, m.env_var);
                    model.chat_log.push((
                        "AUTH".into(),
                        format!(
                            "{} {} ({})",
                            crate::i18n::tr("Removed API key for", "Удалён API ключ для"),
                            m.provider_id,
                            m.env_var
                        ),
                        GOLD,
                    ));
                } else {
                    let masked = crate::config::mask_api_key(&m.buffer);
                    model.status_msg = format!(
                        "SAVED API KEY FOR {} ({}) -> {masked}",
                        m.provider_id, m.env_var
                    );
                    model.chat_log.push((
                        "AUTH".into(),
                        format!(
                            "{} {} ({}) -> {masked}",
                            crate::i18n::tr("Saved API key for", "Сохранён API ключ для"),
                            m.provider_id,
                            m.env_var
                        ),
                        NEON_GREEN,
                    ));
                }
            }
            Err(e) => {
                model.status_msg = format!("API KEY SAVE ERROR: {e}");
            }
        }
        return;
    }
    if is_paste_chord(key) {
        paste_from_os_clipboard(model);
        return;
    }
    if let Some(m) = model.api_key_input.as_mut() {
        apply_modal_text_key(&mut m.buffer, key);
    }
}

/// Handles keyboard input while the Base-URL editor modal is active in `4:MODELS`.
fn handle_base_url_modal_key(model: &mut UiModel, rt: &RuntimeState, key: KeyEvent) {
    if key.code == KeyCode::Esc {
        model.base_url_input = None;
        model.status_msg = "BASE URL CANCELLED".into();
        return;
    }
    if key.code == KeyCode::Enter {
        let Some(m) = model.base_url_input.take() else {
            return;
        };
        if model
            .config
            .set_provider_base_url(&m.provider_id, &m.buffer)
        {
            save_cfg(&model.config);
            model.providers = discover_providers(&model.config);
            super::spawn_live_model_sync(model.config.clone(), rt.bg_tx.clone());
            model.status_msg = format!("BASE URL {} -> {}", m.provider_id, m.buffer.trim());
        } else {
            model.status_msg = "BASE URL CANNOT BE EMPTY".into();
        }
        return;
    }
    if is_paste_chord(key) {
        paste_from_os_clipboard(model);
        return;
    }
    if let Some(m) = model.base_url_input.as_mut() {
        if key.code == KeyCode::Tab {
            let presets = crate::config::base_url_presets(&m.provider_id);
            if !presets.is_empty() {
                let cur = m.buffer.trim().trim_end_matches('/');
                let next_idx = presets
                    .iter()
                    .position(|p| *p == cur)
                    .map_or(0, |i| (i + 1) % presets.len());
                m.buffer = presets[next_idx].to_string();
                return;
            }
        }
        apply_modal_text_key(&mut m.buffer, key);
    }
}

/// Triggers API-key input, subscription CLI login, or Base-URL setup for `provider_id`.
fn trigger_provider_auth_action(model: &mut UiModel, provider_id: &str) {
    let Some(profile) = model.config.provider(provider_id).cloned() else {
        return;
    };
    match profile.category {
        ProviderCategory::ApiToken => {
            let env_var = profile
                .api_key_env
                .clone()
                .unwrap_or_else(|| format!("{}_API_KEY", profile.id.to_uppercase()));
            model.api_key_input = Some(ApiKeyInputModal {
                provider_id: profile.id,
                provider_label: profile.label,
                env_var,
                buffer: String::new(),
            });
        }
        ProviderCategory::SubscriptionCli => {
            let bin_name = profile
                .cli_binary
                .clone()
                .unwrap_or_else(|| profile.id.clone());
            let (login_args, install_hint) = crate::config::subscription_auth_spec(&profile.id);
            let ready = model
                .providers
                .iter()
                .find(|st| st.profile.id == profile.id)
                .is_some_and(|st| st.ready);
            if ready {
                let args: Vec<String> = login_args.iter().map(|s| (*s).to_string()).collect();
                let display_cmd = if args.is_empty() {
                    bin_name.clone()
                } else {
                    format!("{bin_name} {}", args.join(" "))
                };
                model.status_msg = format!("LAUNCHING AUTH: {display_cmd}");
                model.pending_terminal_auth = Some(PendingTerminalAuth {
                    provider_id: profile.id,
                    binary: bin_name,
                    args,
                    display_cmd,
                });
            } else {
                model.status_msg = format!(
                    "CLI '{bin_name}' {}: {install_hint}",
                    crate::i18n::tr("not found", "не найден")
                );
                model.chat_log.push((
                    "AUTH".into(),
                    format!(
                        "CLI `{bin_name}` {}. {}: {install_hint}",
                        crate::i18n::tr("not found in PATH", "не найден в PATH"),
                        crate::i18n::tr("Install", "Установка")
                    ),
                    GOLD,
                ));
            }
        }
        ProviderCategory::LocalModel => {
            trigger_provider_url_action(model, provider_id);
        }
    }
}

/// Opens the Base-URL editor modal for API or local providers.
fn trigger_provider_url_action(model: &mut UiModel, provider_id: &str) {
    let Some(profile) = model.config.provider(provider_id).cloned() else {
        return;
    };
    if matches!(
        profile.category,
        ProviderCategory::ApiToken | ProviderCategory::LocalModel
    ) {
        model.base_url_input = Some(BaseUrlInputModal {
            provider_id: profile.id,
            provider_label: profile.label,
            buffer: profile.base_url.unwrap_or_default(),
        });
    }
}

fn handle_models_picker_key(model: &mut UiModel, rt: &RuntimeState, key: KeyEvent) -> bool {
    let role = model.models_assign_role.unwrap_or(OrchestrationRole::Head);
    if matches!(key.code, KeyCode::Char('/'))
        || (matches!(key.code, KeyCode::Char('f' | 'F' | 'а' | 'А'))
            && key.modifiers.contains(KeyModifiers::CONTROL))
    {
        model.models_search = Some(String::new());
        model.models_cursor = 0;
        return false;
    }
    if matches!(key.code, KeyCode::Char('r' | 'к' | 'К')) {
        trigger_live_model_sync(model, rt);
        return false;
    }

    match model.models_nav.clone() {
        ModelsNav::Folders => {
            let defs = super::state::model_folder_defs();
            match key.code {
                KeyCode::Left | KeyCode::Esc => exit_models_picker_to_roles(model),
                KeyCode::Up | KeyCode::Char('k') => {
                    model.models_cursor = model.models_cursor.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    model.models_cursor = (model.models_cursor + 1).min(defs.len() - 1);
                }
                KeyCode::Enter | KeyCode::Right => {
                    let idx = model.models_cursor.min(defs.len() - 1);
                    model.models_nav = ModelsNav::Providers(defs[idx].0);
                    model.models_cursor = 0;
                }
                _ => {}
            }
        }
        ModelsNav::Providers(cat) => {
            let indices: Vec<usize> = model
                .providers
                .iter()
                .enumerate()
                .filter(|(_, p)| p.profile.category == cat)
                .map(|(i, _)| i)
                .collect();
            match key.code {
                KeyCode::Left | KeyCode::Backspace | KeyCode::Esc => {
                    let folder_idx = super::state::model_folder_defs()
                        .iter()
                        .position(|(c, _, _)| *c == cat)
                        .unwrap_or(0);
                    model.models_nav = ModelsNav::Folders;
                    model.models_cursor = folder_idx;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    model.models_cursor = model.models_cursor.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') if !indices.is_empty() => {
                    model.models_cursor = (model.models_cursor + 1).min(indices.len() - 1);
                }
                KeyCode::Enter | KeyCode::Right if !indices.is_empty() => {
                    let idx = indices[model.models_cursor.min(indices.len() - 1)];
                    let provider_id = model.providers[idx].profile.id.clone();
                    model.models_nav = ModelsNav::ProviderModels {
                        category: cat,
                        provider_id,
                    };
                    model.models_cursor = 0;
                }
                KeyCode::Char('a' | 'A' | 'ф' | 'Ф') if !indices.is_empty() => {
                    let idx = indices[model.models_cursor.min(indices.len() - 1)];
                    let provider_id = model.providers[idx].profile.id.clone();
                    trigger_provider_auth_action(model, &provider_id);
                }
                KeyCode::Char('u' | 'U' | 'г' | 'Г') if !indices.is_empty() => {
                    let idx = indices[model.models_cursor.min(indices.len() - 1)];
                    let provider_id = model.providers[idx].profile.id.clone();
                    trigger_provider_url_action(model, &provider_id);
                }
                _ => {}
            }
        }
        ModelsNav::ProviderModels {
            category,
            provider_id,
        } => {
            let models: Vec<String> = model
                .config
                .provider(&provider_id)
                .or_else(|| {
                    model
                        .providers
                        .iter()
                        .find(|st| st.profile.id == provider_id)
                        .map(|st| &st.profile)
                })
                .map(|p| p.available_models.clone())
                .unwrap_or_default();
            let total_rows = models.len() + 1;
            match key.code {
                KeyCode::Left | KeyCode::Backspace | KeyCode::Esc => {
                    model.models_nav = ModelsNav::Providers(category);
                    model.models_cursor = 0;
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    model.models_cursor = model.models_cursor.saturating_sub(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    model.models_cursor = (model.models_cursor + 1).min(total_rows - 1);
                }
                KeyCode::Char('a' | 'A' | 'ф' | 'Ф') => {
                    trigger_provider_auth_action(model, &provider_id);
                }
                KeyCode::Char('u' | 'U' | 'г' | 'Г') => {
                    trigger_provider_url_action(model, &provider_id);
                }
                KeyCode::Char('i' | 'ш' | 'Ш') => {
                    model.custom_model_input = Some(String::new());
                    model.models_cursor = 0;
                }
                KeyCode::Enter => {
                    if model.models_cursor >= models.len() {
                        model.custom_model_input = Some(String::new());
                        model.models_cursor = 0;
                    } else {
                        let m = models[model.models_cursor].clone();
                        assign_role_model(model, role, &provider_id, &m);
                    }
                }
                _ => {}
            }
        }
    }
    false
}

fn handle_guide_key(model: &mut UiModel, key: KeyEvent) -> bool {
    let max_chapter = super::guide_view::guide_chapter_count().saturating_sub(1);
    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Esc => model.screen = ActiveScreen::Chat,
        KeyCode::Up => {
            if model.guide_chapter == 0 {
                model.nav_focus = NavFocus::TopTabs;
            } else {
                model.guide_chapter -= 1;
                model.guide_scroll = 0;
            }
        }
        KeyCode::Char('k') => {
            model.guide_chapter = model.guide_chapter.saturating_sub(1);
            model.guide_scroll = 0;
        }
        KeyCode::Down | KeyCode::Char('j') => {
            if model.guide_chapter < max_chapter {
                model.guide_chapter += 1;
                model.guide_scroll = 0;
            }
        }
        KeyCode::PageUp | KeyCode::Left => {
            model.guide_scroll = model.guide_scroll.saturating_sub(6);
        }
        KeyCode::PageDown | KeyCode::Right => {
            model.guide_scroll = model.guide_scroll.saturating_add(6);
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::knowledge::KnowledgeSnapshot;
    use std::sync::atomic::AtomicBool;

    fn test_fixture(
        tag: &str,
    ) -> (
        UiModel,
        LoadoutBridge,
        Arc<MemoryStore>,
        ContextEngine,
        RuntimeState,
    ) {
        let ws = std::env::temp_dir().join(format!("m_agi_ctrl_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).expect("create temp ws");
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root");
        let bridge = LoadoutBridge::new(root.clone(), root.clone());
        let state = bridge.fetch_state(None, None).expect("fetch bridge state");
        let cfg = AppConfig::default_with_presets();
        let providers = discover_providers(&cfg);
        let model = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
        let memory = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open temp memory"));
        let ctx = ContextEngine::new(
            "test-session",
            KnowledgeSnapshot {
                immutable_prefix: String::new(),
                prefix_tokens: 0,
                loaded_sources: Vec::new(),
            },
        );
        let (bg_tx, _bg_rx) = mpsc::channel(16);
        let rt = RuntimeState {
            bg_tx,
            workspace: ws,
            kit_root: root,
            evolve_cancel: Arc::new(AtomicBool::new(false)),
            turn_seq: 1,
            chat_abort: None,
            accum: TurnAccum::default(),
        };
        (model, bridge, memory, ctx, rt)
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::CONTROL)
    }

    #[test]
    fn slash_auth_opens_models_folders_with_auth_hint() {
        let _lang_lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::set_active_lang(crate::i18n::DEFAULT_LANG_ID);
        let (mut model, _bridge, memory, mut ctx, mut rt) = test_fixture("slash_auth");
        let handled = handle_slash("/auth", &mut model, &memory, &mut ctx, &mut rt);
        assert_eq!(handled, Some(false));
        assert_eq!(model.screen, ActiveScreen::Settings);
        assert_eq!(model.settings_tab, SettingsTab::Models);
        assert_eq!(model.models_nav, ModelsNav::Folders);
        assert!(!model.models_assign_session);
        assert_eq!(
            model.status_msg,
            "AUTH // Select [SUBSCRIPTIONS] or [API] -> [a] Login/Key · [u] URL"
        );
    }

    #[test]
    fn api_key_modal_captures_typing_paste_and_clears_on_screen_switch() {
        let (mut model, mut bridge, memory, mut ctx, mut rt) = test_fixture("api_modal");
        model.screen = ActiveScreen::Settings;
        model.settings_tab = SettingsTab::Models;
        model.models_assign_role = Some(OrchestrationRole::Head);
        model.models_nav = ModelsNav::Providers(ProviderCategory::ApiToken);

        let api_idx = model
            .providers
            .iter()
            .filter(|p| p.profile.category == ProviderCategory::ApiToken)
            .position(|p| p.profile.id == "glm")
            .expect("glm in ApiToken providers");
        model.models_cursor = api_idx;

        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char('a'))
        ));
        let modal = model.api_key_input.as_ref().expect("api key modal opened");
        assert_eq!(modal.provider_id, "glm");

        // Typing 'q', '1', and paste should edit buffer without quitting or switching tabs.
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char('q'))
        ));
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char('1'))
        ));
        assert_eq!(model.screen, ActiveScreen::Settings);
        assert_eq!(model.settings_tab, SettingsTab::Models);
        handle_paste_event(&mut model, "  tok_abc\r\n ");
        assert_eq!(
            model.api_key_input.as_ref().expect("modal").buffer,
            "q1tok_abc"
        );

        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Backspace)
        ));
        assert_eq!(
            model.api_key_input.as_ref().expect("modal").buffer,
            "q1tok_ab"
        );
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            ctrl_key(KeyCode::Char('u'))
        ));
        assert!(model
            .api_key_input
            .as_ref()
            .expect("modal")
            .buffer
            .is_empty());

        // Switching screen via F1 clears the modal.
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::F(1))
        ));
        assert!(model.api_key_input.is_none());
        assert_eq!(model.screen, ActiveScreen::Chat);
    }

    #[test]
    fn base_url_modal_cycles_glm_presets_and_rejects_empty_enter() {
        let (mut model, mut bridge, memory, mut ctx, mut rt) = test_fixture("base_url");
        model.screen = ActiveScreen::Settings;
        model.settings_tab = SettingsTab::Models;
        model.models_assign_role = Some(OrchestrationRole::Head);
        model.models_nav = ModelsNav::ProviderModels {
            category: ProviderCategory::ApiToken,
            provider_id: "glm".to_string(),
        };

        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char('u'))
        ));
        assert!(model.base_url_input.is_some());

        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Tab)
        ));
        let first = model.base_url_input.as_ref().expect("modal").buffer.clone();
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Tab)
        ));
        let second = model.base_url_input.as_ref().expect("modal").buffer.clone();
        assert_ne!(first, second);
        assert!(
            second.starts_with("https://api.z.ai/")
                || second.starts_with("https://open.bigmodel.cn/")
        );

        handle_paste_event(&mut model, "\n");
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Delete)
        ));
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Enter)
        ));
        assert!(model.base_url_input.is_none());
        assert_eq!(model.status_msg, "BASE URL CANNOT BE EMPTY");
    }

    #[test]
    fn base_url_modal_cycles_presets_for_kimi_qwen_and_deepseek() {
        let cases: &[(&str, usize, &[&str])] = &[
            (
                "kimi-api",
                3,
                &["api.moonshot.ai", "api.kimi.com/coding", "api.moonshot.cn"],
            ),
            (
                "qwen-api",
                3,
                &[
                    "dashscope-intl.aliyuncs.com",
                    "dashscope.aliyuncs.com",
                    "coding-intl.dashscope.aliyuncs.com",
                ],
            ),
            (
                "deepseek",
                2,
                &["api.deepseek.com/v1", "api.deepseek.com/beta"],
            ),
        ];

        for (provider_id, expected_len, expected_hosts) in cases {
            let presets = crate::config::base_url_presets(provider_id);
            assert_eq!(
                presets.len(),
                *expected_len,
                "preset count for {provider_id}"
            );

            let (mut model, mut bridge, memory, mut ctx, mut rt) =
                test_fixture(&format!("base_url_{provider_id}"));
            model.screen = ActiveScreen::Settings;
            model.settings_tab = SettingsTab::Models;
            model.models_assign_role = Some(OrchestrationRole::Head);
            model.models_nav = ModelsNav::ProviderModels {
                category: ProviderCategory::ApiToken,
                provider_id: (*provider_id).to_string(),
            };

            assert!(!handle_key_event(
                &mut model,
                &mut bridge,
                &memory,
                &mut ctx,
                &mut rt,
                key(KeyCode::Char('u'))
            ));
            assert!(
                model.base_url_input.is_some(),
                "base_url modal should open for {provider_id}"
            );

            let mut seen = Vec::new();
            for _ in 0..presets.len() {
                assert!(!handle_key_event(
                    &mut model,
                    &mut bridge,
                    &memory,
                    &mut ctx,
                    &mut rt,
                    key(KeyCode::Tab)
                ));
                let cur = model.base_url_input.as_ref().expect("modal").buffer.clone();
                assert!(
                    presets.contains(&cur.as_str()),
                    "{provider_id} Tab buffer `{cur}` not in presets {presets:?}"
                );
                if !seen.contains(&cur) {
                    seen.push(cur);
                }
            }
            assert_eq!(
                seen.len(),
                presets.len(),
                "Tab should visit all presets for {provider_id}"
            );
            for host in *expected_hosts {
                assert!(
                    seen.iter().any(|u| u.contains(host)),
                    "{provider_id} cycled presets {seen:?} missing `{host}`"
                );
            }

            // One extra Tab wraps around to the first visited preset.
            assert!(!handle_key_event(
                &mut model,
                &mut bridge,
                &memory,
                &mut ctx,
                &mut rt,
                key(KeyCode::Tab)
            ));
            let wrapped = model.base_url_input.as_ref().expect("modal").buffer.clone();
            assert_eq!(wrapped, seen[0], "Tab should wrap around for {provider_id}");
        }
    }

    #[test]
    fn subscription_auth_queues_terminal_auth_when_ready_or_logs_hint_when_missing() {
        let _lang_lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::set_active_lang(crate::i18n::DEFAULT_LANG_ID);
        let (mut model, mut bridge, memory, mut ctx, mut rt) = test_fixture("sub_auth");
        model.screen = ActiveScreen::Settings;
        model.settings_tab = SettingsTab::Models;
        model.models_assign_role = Some(OrchestrationRole::Head);
        model.models_nav = ModelsNav::ProviderModels {
            category: ProviderCategory::SubscriptionCli,
            provider_id: "claude".to_string(),
        };

        if let Some(st) = model
            .providers
            .iter_mut()
            .find(|p| p.profile.id == "claude")
        {
            st.ready = false;
        }
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char('a'))
        ));
        assert!(model.pending_terminal_auth.is_none());
        assert!(model.status_msg.contains("not found"));
        assert!(model.chat_log.iter().any(|(tag, _, _)| tag == "AUTH"));

        if let Some(st) = model
            .providers
            .iter_mut()
            .find(|p| p.profile.id == "claude")
        {
            st.ready = true;
        }
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char('a'))
        ));
        let auth = model
            .pending_terminal_auth
            .take()
            .expect("pending terminal auth queued");
        assert_eq!(auth.provider_id, "claude");
        assert_eq!(auth.display_cmd, "claude login");
    }

    #[test]
    fn ctrl_c_never_opens_exit_confirm_and_ctrl_d_opens_exit_confirm() {
        let _lang_lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::set_active_lang(crate::i18n::DEFAULT_LANG_ID);
        let (mut model, mut bridge, memory, mut ctx, mut rt) = test_fixture("ctrl_cd");
        model.chat_sel_anchor = Some((0, 0));
        model.chat_sel_head = Some((0, 1));
        model.chat_mouse_dragging = true;

        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            ctrl_key(KeyCode::Char('c'))
        ));
        assert_eq!(model.exit_confirm, None);
        assert_eq!(model.chat_sel_anchor, None);
        assert_eq!(model.chat_sel_head, None);
        assert!(!model.chat_mouse_dragging);

        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            ctrl_key(KeyCode::Char('d'))
        ));
        assert_eq!(model.exit_confirm, Some(false));
    }

    #[test]
    fn settings_ctx_includes_language_row_and_offsets_context_defs() {
        let (mut model, _bridge, _memory, _ctx, rt) = test_fixture("ctx_lang_row");
        model.screen = ActiveScreen::Settings;
        model.settings_tab = SettingsTab::Ctx;
        assert_eq!(
            settings_item_count(&model),
            2 + model.bridge_state.context_defs.len()
        );
        if let Some(first_def) = model.bridge_state.context_defs.first().cloned() {
            let before = model
                .bridge_state
                .loadout
                .context
                .get(&first_def.key)
                .copied()
                .unwrap_or(first_def.default);
            model.settings_cursor = 2;
            apply_settings_tab_action(&mut model, &_memory, &rt, KeyCode::Right);
            let after = model
                .bridge_state
                .loadout
                .context
                .get(&first_def.key)
                .copied()
                .unwrap_or(first_def.default);
            assert_ne!(before, after);
        }
    }
}

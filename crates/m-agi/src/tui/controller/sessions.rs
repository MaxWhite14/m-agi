//! Multi-session lifecycle, SQLite persistence, parking/restoring, and bounded peer relays.

use tokio::sync::mpsc;

use crate::config::ProviderProfile;
use crate::context::{ContextEngine, ContextSnapshot};
use crate::memory::{MemoryStore, PersistedChatSession, PersistedLogEntry};
use crate::provider::set_idle_timeout_secs;
use crate::MessageRole;

use super::super::state::{
    ActiveScreen, SessionAttention, SessionBarHit, SessionRelayRoute, SessionSlot, UiModel,
    MAX_CHAT_SESSIONS,
};
use super::super::theme::{CRIMSON, CYAN, GOLD, NEON_GREEN};
use super::super::{ParkedSessionRuntime, RuntimeBgEvent, RuntimeState, TurnAccum};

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
            color_tag: super::super::state::color_to_tag(*color).to_string(),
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
        native_cli_session: snap.native_cli_session,
        native_synced_turn_id: snap.native_synced_turn_id,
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
        native_cli_session: sess.native_cli_session,
        native_synced_turn_id: sess.native_synced_turn_id,
    });
    ctx.session_id = sess.session_id.clone();

    model.active_persist_id = sess.session_id.clone();
    model.chat_log = sess
        .chat_log
        .into_iter()
        .map(|e| {
            (
                e.role,
                e.text,
                super::super::state::tag_to_color(&e.color_tag),
            )
        })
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
    super::super::clear_live_turn_progress(model);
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

pub(super) fn switch_or_create_session_with_memory(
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

pub(super) fn create_new_session_with_memory(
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

pub(super) fn close_active_session_with_memory(
    model: &mut UiModel,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    memory: Option<&MemoryStore>,
) {
    ensure_at_least_one_session(model, ctx);
    if model.sessions.len() <= 1 {
        super::chat::clear_chat_history_with_memory(model, ctx, rt, memory);
        super::super::input_edit::clear_input_buffer(model);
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
        Some(super::chat::spawn_chat_stream(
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
                    super::super::clear_live_turn_progress(model);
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
                        Some(super::chat::spawn_chat_stream(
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

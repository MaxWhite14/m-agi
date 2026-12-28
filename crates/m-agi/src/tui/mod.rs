//! TUI rendering entrypoints, panic-safe terminal guard, background events, and 60 FPS loop.

pub mod chat_view;
pub mod controller;
pub mod council_view;
pub mod evolve_ctrl;
pub mod evolve_view;
pub mod forge_view;
pub mod guide_view;
pub mod input_edit;
pub mod markdown;
pub mod models_view;
pub mod progress;
pub mod shell_exec;
pub mod shortcuts;
pub mod slash;
pub mod state;
pub mod theme;

use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyEventKind, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::{Frame, Terminal};
use tokio::sync::mpsc;

use crate::context::ContextEngine;
use crate::loadout_bridge::LoadoutBridge;
use crate::memory::MemoryStore;
use crate::tools::ToolExecutor;
use crate::{
    detect_skill_name, ActivityEvent, ActivityKind, CanonicalToolCall, CanonicalToolResult,
    CouncilEvent, EvolveEvent, IrTurn, MessageRole, NodeDecision, PlanStep, PlanStepStatus,
    ProviderCategory, StreamEvent, SubagentStatus, SubagentTrace,
};

use self::state::{ActiveScreen, SessionAttention, SessionSlot, UiModel};
use self::theme::{CRIMSON, CYAN, GOLD, NEON_GREEN, STEEL};

static PANIC_HOOK_ONCE: Once = Once::new();

fn restore_terminal() {
    let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
    let _ = execute!(
        io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        Show
    );
    let _ = disable_raw_mode();
}

/// RAII terminal guard restoring raw mode, mouse/paste capture, alternate screen, and cursor on drop.
pub struct TerminalGuard;

impl TerminalGuard {
    /// Re-enters raw mode, alternate screen, mouse capture, and bracketed paste without resetting the panic hook.
    pub fn reenter() -> Result<(), String> {
        enable_raw_mode().map_err(|e| format!("enable raw mode: {e}"))?;
        if let Err(e) = execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES),
            Hide
        ) {
            let _ = disable_raw_mode();
            return Err(format!("enter alternate screen: {e}"));
        }
        Ok(())
    }

    /// Enters raw mode, alternate screen, mouse capture, and bracketed paste with panic-safe cleanup.
    pub fn enter() -> Result<Self, String> {
        PANIC_HOOK_ONCE.call_once(|| {
            let prev = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                restore_terminal();
                prev(info);
            }));
        });
        Self::reenter()?;
        Ok(Self)
    }
}

/// Suspends the TUI, runs an interactive CLI login command with inherited stdio, and resumes the TUI.
fn run_suspended_terminal_auth(auth: &state::PendingTerminalAuth) -> Result<i32, String> {
    use std::io::Write;
    restore_terminal();
    println!(
        "\n=== M-AGI // AUTH: {} ({}) ===\n",
        auth.provider_id, auth.display_cmd
    );
    let _ = io::stdout().flush();
    let status_res = std::process::Command::new(&auth.binary)
        .args(&auth.args)
        .status();
    let result = match status_res {
        Ok(status) => {
            let code = status
                .code()
                .unwrap_or(if status.success() { 0 } else { 1 });
            println!("\n[auth exited with code {code}]");
            Ok(code)
        }
        Err(e) => {
            println!("\n[auth failed to launch: {e}]");
            Err(format!("failed to launch `{}`: {e}", auth.display_cmd))
        }
    };
    print!(
        "{}",
        crate::i18n::tr(
            "Press Enter to return to m-agi...",
            "Нажмите Enter, чтобы вернуться в m-agi...",
        )
    );
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    let _ = TerminalGuard::reenter();
    result
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// Deferred user prompt stream waiting for background LLM compaction to finish.
pub struct PendingSendAfterCompact {
    pub profile: crate::config::ProviderProfile,
    pub prior_plan: Vec<PlanStep>,
}

/// Background async events drained by the 60 FPS TUI loop (`turn_seq` isolates per-turn streams).
pub enum RuntimeBgEvent {
    ChatStream(u64, StreamEvent),
    ChatStreamSession {
        session_uid: u64,
        turn_seq: u64,
        event: StreamEvent,
    },
    ToolFinished {
        session_uid: u64,
        turn_seq: u64,
        canonical_id: String,
        name: String,
        result: Result<String, String>,
    },
    Shell {
        session_uid: u64,
        event: shell_exec::ShellBgEvent,
    },
    CompactionFinished {
        session_uid: u64,
        evict_up_to_id: u64,
        summary: Result<String, String>,
        then_send: Option<PendingSendAfterCompact>,
    },
    Council(CouncilEvent),
    Evolve(EvolveEvent),
    Swarm(crate::swarm::SwarmEvent),
    ModelsRefreshed(std::collections::BTreeMap<String, Vec<String>>),
    CodeIndexReady(Result<crate::code_index::IndexReport, String>),
    UpdateFinished(crate::updater::UpdateOutcome),
    CatalogRefreshed(Result<crate::skill_hub::CatalogRegistry, String>),
    CatalogSkillInstalled {
        name: String,
        group: String,
        result: Result<PathBuf, String>,
    },
    SkillDraftReady(Result<crate::skill_hub::SkillDraft, String>),
}

/// Spawns a non-blocking background task that queries live provider model catalogs and notifies the TUI.
pub fn spawn_live_model_sync(cfg: crate::config::AppConfig, bg_tx: mpsc::Sender<RuntimeBgEvent>) {
    tokio::spawn(async move {
        let catalogs = crate::provider::catalog::fetch_live_model_catalogs(&cfg).await;
        let _ = bg_tx.send(RuntimeBgEvent::ModelsRefreshed(catalogs)).await;
    });
}

/// Spawns a blocking background task that incrementally indexes `workspace` and notifies the TUI.
pub fn spawn_code_index(
    workspace: PathBuf,
    memory: Arc<MemoryStore>,
    bg_tx: mpsc::Sender<RuntimeBgEvent>,
) {
    tokio::spawn(async move {
        let res = tokio::task::spawn_blocking(move || {
            crate::code_index::index_workspace(&workspace, &memory)
        })
        .await
        .unwrap_or_else(|e| Err(format!("code index join error: {e}")));
        let _ = bg_tx.send(RuntimeBgEvent::CodeIndexReady(res)).await;
    });
}

/// Spawns a background task that runs `check_and_update` with explicit options and notifies the TUI.
pub fn spawn_manual_update(kit_root: PathBuf, bg_tx: mpsc::Sender<RuntimeBgEvent>) {
    tokio::spawn(async move {
        let outcome =
            crate::updater::check_and_update(&kit_root, crate::updater::UpdateOptions::explicit())
                .await;
        let _ = bg_tx.send(RuntimeBgEvent::UpdateFinished(outcome)).await;
    });
}

/// Spawns a background task that fetches the remote Skill Hub catalog registry and notifies the TUI.
pub fn spawn_catalog_refresh(kit_root: PathBuf, bg_tx: mpsc::Sender<RuntimeBgEvent>) {
    tokio::spawn(async move {
        let res = crate::skill_hub::refresh_catalog_remote(&kit_root).await;
        let _ = bg_tx.send(RuntimeBgEvent::CatalogRefreshed(res)).await;
    });
}

/// Spawns a background task that downloads, vets, and installs a catalog skill and notifies the TUI.
pub fn spawn_catalog_skill_install(
    kit_root: PathBuf,
    item: crate::skill_hub::CatalogItemView,
    bg_tx: mpsc::Sender<RuntimeBgEvent>,
) {
    tokio::spawn(async move {
        let group = crate::skill_hub::normalize_group_id(&item.group);
        let res = crate::skill_hub::install_catalog_skill(&kit_root, &item, None).await;
        let _ = bg_tx
            .send(RuntimeBgEvent::CatalogSkillInstalled {
                name: item.name,
                group,
                result: res,
            })
            .await;
    });
}

/// Spawns a background task that asks the LLM to draft a new skill and vets the generated markdown.
pub fn spawn_skill_draft_generation(
    profile: crate::config::ProviderProfile,
    kit_root: PathBuf,
    idea: String,
    existing_groups: Vec<String>,
    bg_tx: mpsc::Sender<RuntimeBgEvent>,
) {
    tokio::spawn(async move {
        let res =
            crate::skill_hub::generate_skill_draft(&profile, &kit_root, &idea, &existing_groups)
                .await;
        let _ = bg_tx.send(RuntimeBgEvent::SkillDraftReady(res)).await;
    });
}

fn reload_single_bridge_state(
    kit_root: &std::path::Path,
    target: &std::path::Path,
    state: &mut crate::loadout_bridge::BridgeState,
) {
    let bridge = LoadoutBridge::new(kit_root.to_path_buf(), target.to_path_buf());
    if let Ok(mut fresh) = bridge.fetch_state(Some(&state.loadout.adapter), None) {
        fresh.loadout = state.loadout.clone();
        fresh.target = state.target.clone();
        *state = fresh;
    }
}

/// Refreshes `bridge_state` and `exp_state` from `kit/loadout.py` while keeping active loadout toggles.
pub fn reload_project_loadout_states(model: &mut UiModel, rt: &RuntimeState) {
    reload_single_bridge_state(&rt.kit_root, &rt.workspace, &mut model.bridge_state);
    let exp_target = if model.target_path.trim().is_empty() {
        rt.workspace.clone()
    } else {
        PathBuf::from(&model.target_path)
    };
    reload_single_bridge_state(&rt.kit_root, &exp_target, &mut model.exp_state);
}

const MAX_AUTO_TOOL_ROUNDS: u8 = 8;

#[derive(Default)]
pub struct TurnAccum {
    pub chat_log_idx: Option<usize>,
    pub active_model: Option<String>,
    pub text: String,
    pub thinking: String,
    pub thinking_tokens: usize,
    pub sig: Option<String>,
    pub tools: Vec<CanonicalToolCall>,
    pub pending_tool_results: Vec<CanonicalToolResult>,
    pub shell_cmd: String,
    pub shell_raw_output: String,
    pub swarm_cancel: Arc<AtomicBool>,
    pub pending_tools_in_flight: usize,
    pub stream_done_waiting_tools: bool,
    pub auto_tool_rounds: u8,
    pub native_session_id: Option<String>,
    pub active_provider_key: Option<String>,
}

/// Runtime state preserved for an inactive chat session while another session is active.
pub struct ParkedSessionRuntime {
    pub ctx: ContextEngine,
    pub turn_seq: u64,
    pub chat_abort: Option<tokio::task::AbortHandle>,
    pub accum: TurnAccum,
}

/// Mutable runtime state for active streams, tool calls, and background channels.
pub struct RuntimeState {
    pub bg_tx: mpsc::Sender<RuntimeBgEvent>,
    pub workspace: PathBuf,
    pub kit_root: PathBuf,
    pub evolve_cancel: Arc<AtomicBool>,
    pub turn_seq: u64,
    pub chat_abort: Option<tokio::task::AbortHandle>,
    pub accum: TurnAccum,
}

/// Resets all live per-turn activity, plan-step, and subagent progress indicators on `UiModel`.
pub fn clear_live_turn_progress(model: &mut UiModel) {
    model.live_activities.clear();
    model.live_thought.clear();
    model.live_thinking_full.clear();
    model.live_thinking_tokens = 0;
    model.live_plan_steps.clear();
    model.live_subagents.clear();
    model.live_action_summary.clear();
    model.turn_completed_ops = 0;
    model.plan_from_provider = false;
    model.stream_elapsed_tenths = 0;
}

/// Aborts the currently running chat stream or `!` shell command (`Esc`), preserving recorded output.
pub fn cancel_active_stream(model: &mut UiModel, rt: &mut RuntimeState) {
    rt.accum
        .swarm_cancel
        .store(true, std::sync::atomic::Ordering::Relaxed);
    model.swarm_running = false;
    model.shell_confirm_modal = None;
    if model.shell_running {
        if let Some(ab) = rt.chat_abort.take() {
            ab.abort();
        }
        rt.turn_seq = rt.turn_seq.wrapping_add(1);
        let a = std::mem::take(&mut rt.accum);
        if let Some(slot) = a.chat_log_idx.and_then(|i| model.chat_log.get_mut(i)) {
            slot.1 = shell_exec::render_shell_card_markdown(
                &a.shell_cmd,
                &model.shell_output_lines,
                model.shell_overflow_lines,
                Some(crate::i18n::tr(
                    "⊘ **script stopped by Esc**",
                    "⊘ **скрипт остановлен по Esc**",
                )),
            );
        }
        model.shell_running = false;
        model.streaming = false;
        clear_live_turn_progress(model);
        model.status_msg = "SHELL STOPPED (Esc)".into();
        return;
    }
    if let Some(ab) = rt.chat_abort.take() {
        ab.abort();
    }
    rt.turn_seq = rt.turn_seq.wrapping_add(1);
    let a = std::mem::take(&mut rt.accum);
    if !model.live_activities.is_empty() {
        let trail: Vec<String> = model
            .live_activities
            .iter()
            .map(|ev| {
                let st = if ev.finished {
                    ev.detail.as_str()
                } else {
                    "stopped"
                };
                if st.is_empty() {
                    format!("  {} {}", ev.kind.badge(), ev.target)
                } else {
                    format!("  {} {} ({st})", ev.kind.badge(), ev.target)
                }
            })
            .collect();
        let header = trail.join("\n");
        if let Some(slot) = a.chat_log_idx.and_then(|i| model.chat_log.get_mut(i)) {
            if slot.1.trim().is_empty() {
                slot.1 = format!(
                    "{header}\n\n*({})*",
                    crate::i18n::tr("response stopped by Esc", "ответ остановлен по Esc")
                );
            } else {
                slot.1 = format!(
                    "{header}\n\n{}\n\n*({})*",
                    slot.1,
                    crate::i18n::tr("stopped by Esc", "остановлено по Esc")
                );
            }
        }
    }
    clear_live_turn_progress(model);
    model.streaming = false;
    model.status_msg = "STREAM CANCELLED (Esc)".into();
}

fn push_tool_turn(ctx: &mut ContextEngine, tr: CanonicalToolResult) {
    ctx.push_raw_turn(IrTurn {
        id: 0,
        role: MessageRole::Tool,
        content: tr.content.clone(),
        attachments: Vec::new(),
        origin_model: None,
        thinking: None,
        opaque_signature: None,
        tool_calls: Vec::new(),
        tool_result: Some(tr),
        approx_tokens: 0,
    });
}

const MAX_LIVE_THINKING_BYTES: usize = 32_768;

fn append_live_thinking_full(dst: &mut String, delta: &str) {
    dst.push_str(delta);
    if dst.len() > MAX_LIVE_THINKING_BYTES {
        let mut cut = dst.len() - MAX_LIVE_THINKING_BYTES;
        while cut < dst.len() && !dst.is_char_boundary(cut) {
            cut += 1;
        }
        dst.drain(..cut);
    }
}

fn update_live_thought(live: &mut String, full_thinking: &str) {
    if let Some(line) = full_thinking
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
    {
        let count = line.chars().count();
        *live = if count > 160 {
            let tail: String = line.chars().skip(count - 160).collect();
            format!("…{tail}")
        } else {
            line.to_string()
        };
    }
}

fn is_generic_tool_placeholder(target: &str) -> bool {
    matches!(
        target,
        "read_file"
            | "view_file"
            | "list_dir"
            | "edit_file"
            | "write_file"
            | "write_to_file"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "run_command"
            | "run_shell"
            | "grep_search"
            | "find_by_name"
            | "search_text"
            | "search_web"
            | "invoke_subagent"
            | "tool"
    )
}

fn upsert_activity(list: &mut Vec<ActivityEvent>, act: ActivityEvent, max_len: usize) {
    let placeholder_match = |e: &ActivityEvent| {
        !e.finished
            && is_generic_tool_placeholder(&e.target)
            && (e.kind == act.kind
                || (e.kind == ActivityKind::Read && act.kind == ActivityKind::Skill))
    };
    if act.finished {
        let pos = list
            .iter()
            .rposition(|e| !e.finished && e.kind == act.kind && e.target == act.target)
            .or_else(|| list.iter().rposition(placeholder_match));
        if let Some(i) = pos {
            let existing = &mut list[i];
            existing.finished = true;
            existing.kind = act.kind;
            if !is_generic_tool_placeholder(&act.target) {
                existing.target = act.target;
            }
            if !act.detail.is_empty() || existing.detail.is_empty() {
                existing.detail = act.detail;
            }
            return;
        }
        if let Some(last_same) = list
            .last_mut()
            .filter(|e| e.finished && e.kind == act.kind && e.target == act.target)
        {
            if !act.detail.is_empty() {
                last_same.detail = act.detail;
            }
            return;
        }
    } else {
        let pos = list
            .iter()
            .rposition(|e| !e.finished && e.kind == act.kind && e.target == act.target)
            .or_else(|| list.iter().rposition(placeholder_match));
        if let Some(i) = pos {
            let existing = &mut list[i];
            existing.kind = act.kind;
            if !is_generic_tool_placeholder(&act.target) {
                existing.target = act.target;
            }
            if !act.detail.is_empty() {
                existing.detail = act.detail;
            }
            return;
        }
    }
    list.push(act);
    if list.len() > max_len {
        let drop_n = list.len() - max_len;
        list.drain(0..drop_n);
    }
}

fn tool_kind_for_name(name: &str) -> ActivityKind {
    match name {
        "read_file" => ActivityKind::Read,
        "write_file" | "edit_file" => ActivityKind::Write,
        "search_text" | "recall_memory" => ActivityKind::Search,
        "run_shell" => ActivityKind::Exec,
        "spawn_worker" => ActivityKind::Subagent,
        _ => ActivityKind::Tool,
    }
}

fn extract_tool_target(name: &str, arguments_json: &str) -> String {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(arguments_json) {
        for key in ["path", "file_path", "command", "pattern", "query"] {
            if let Some(s) = val.get(key).and_then(|v| v.as_str()).map(str::trim) {
                if !s.is_empty() {
                    let count = s.chars().count();
                    return if count > 48 {
                        let tail: String = s.chars().skip(count - 48).collect();
                        format!("…{tail}")
                    } else {
                        s.to_string()
                    };
                }
            }
        }
    }
    name.to_string()
}

fn tool_call_activity_key(name: &str, arguments_json: &str) -> (ActivityKind, String) {
    if let Some(slug) = detect_skill_name(arguments_json) {
        (ActivityKind::Skill, slug)
    } else {
        (
            tool_kind_for_name(name),
            extract_tool_target(name, arguments_json),
        )
    }
}

fn build_stream_trail(
    plan_steps: &[PlanStep],
    subagents: &[SubagentTrace],
    activities: &[ActivityEvent],
) -> Option<String> {
    let mut trail: Vec<String> = Vec::new();
    if !plan_steps.is_empty() {
        let (done, total) = progress::step_counts(plan_steps);
        trail.push(format!("  ▣ {done}/{total} steps"));
        for (idx, step) in plan_steps.iter().enumerate() {
            let mk = match step.status {
                PlanStepStatus::Done => "✓",
                PlanStepStatus::InProgress => "◐",
                PlanStepStatus::Pending => "○",
            };
            trail.push(format!("    {}) {mk} {}", idx + 1, step.title));
        }
    }
    if !subagents.is_empty() {
        let sub_len = subagents.len();
        for (idx, sub) in subagents.iter().enumerate() {
            let br = if idx + 1 == sub_len {
                "└─"
            } else {
                "├─"
            };
            trail.push(format!("  {br} ❖ [{}] — {}", sub.role, sub.summary));
        }
    }
    for ev in activities {
        if ev.detail.is_empty() {
            trail.push(format!("  {} {}", ev.kind.badge(), ev.target));
        } else {
            trail.push(format!(
                "  {} {} ({})",
                ev.kind.badge(),
                ev.target,
                ev.detail
            ));
        }
    }
    (!trail.is_empty()).then(|| trail.join("\n"))
}

fn prepend_trail_to_entry(
    chat_log: &mut [(String, String, Color)],
    chat_log_idx: Option<usize>,
    header: Option<String>,
) {
    if let (Some(header), Some(slot)) = (header, chat_log_idx.and_then(|i| chat_log.get_mut(i))) {
        if slot.1.trim().is_empty() {
            slot.1 = header;
        } else {
            slot.1 = format!("{header}\n\n{}", slot.1);
        }
    }
}

fn record_finished_turn(ctx: &mut ContextEngine, a: TurnAccum) {
    if a.chat_log_idx.is_some() && (!a.text.is_empty() || !a.tools.is_empty()) {
        let thinking = (!a.thinking.is_empty()).then_some(a.thinking);
        ctx.push_raw_turn(IrTurn {
            id: 0,
            role: MessageRole::Assistant,
            content: a.text,
            attachments: Vec::new(),
            origin_model: a.active_model,
            thinking,
            opaque_signature: a.sig,
            tool_calls: a.tools,
            tool_result: None,
            approx_tokens: 0,
        });
    }
    for tr in a.pending_tool_results {
        push_tool_turn(ctx, tr);
    }
}

fn clear_slot_live_progress(slot: &mut SessionSlot) {
    slot.live_activities.clear();
    slot.live_thought.clear();
    slot.live_thinking_full.clear();
    slot.live_plan_steps.clear();
    slot.live_subagents.clear();
    slot.live_action_summary.clear();
    slot.turn_completed_ops = 0;
    slot.plan_from_provider = false;
}

fn send_tool_finished_event(
    bg: &mpsc::Sender<RuntimeBgEvent>,
    session_uid: u64,
    turn_seq: u64,
    canonical_id: String,
    name: String,
    result: Result<String, String>,
) {
    let ev = RuntimeBgEvent::ToolFinished {
        session_uid,
        turn_seq,
        canonical_id,
        name,
        result,
    };
    if let Err(mpsc::error::TrySendError::Full(ev)) = bg.try_send(ev) {
        if tokio::runtime::Handle::try_current().is_ok() {
            let bg = bg.clone();
            tokio::spawn(async move {
                let _ = bg.send(ev).await;
            });
        }
    }
}

/// Executes a user-approved `run_shell` tool call in a blocking task and emits `ToolFinished`.
pub fn spawn_confirmed_shell_tool(
    ws: PathBuf,
    bg: mpsc::Sender<RuntimeBgEvent>,
    confirm: state::PendingShellConfirm,
) {
    tokio::spawn(async move {
        let args = serde_json::json!({ "command": confirm.command }).to_string();
        let result = tokio::task::spawn_blocking(move || {
            ToolExecutor::new(ws, true).execute("run_shell", &args)
        })
        .await
        .unwrap_or_else(|e| Err(format!("tool join error: {e}")));
        let _ = bg
            .send(RuntimeBgEvent::ToolFinished {
                session_uid: confirm.session_uid,
                turn_seq: confirm.turn_seq,
                canonical_id: confirm.canonical_id,
                name: "run_shell".to_string(),
                result,
            })
            .await;
    });
}

/// Rejects a pending `run_shell` tool call and emits an error `ToolFinished` event.
pub fn reject_confirmed_shell_tool(
    bg: &mpsc::Sender<RuntimeBgEvent>,
    confirm: state::PendingShellConfirm,
) {
    send_tool_finished_event(
        bg,
        confirm.session_uid,
        confirm.turn_seq,
        confirm.canonical_id,
        "run_shell".to_string(),
        Err("shell command rejected by user".to_string()),
    );
}

fn parse_ask_session_args(arguments_json: &str) -> Result<(usize, String), String> {
    let val: serde_json::Value = serde_json::from_str(arguments_json)
        .map_err(|e| format!("ask_session invalid JSON args: {e}"))?;
    let target = val
        .get("session")
        .and_then(|v| {
            v.as_u64()
                .map(|n| n as usize)
                .or_else(|| v.as_str().and_then(controller::parse_session_ref))
        })
        .ok_or_else(|| "ask_session requires `session` (1..=9)".to_string())?;
    let msg = val
        .get("message")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "ask_session requires non-empty `message`".to_string())?;
    Ok((target, msg.to_string()))
}

fn parse_spawn_worker_args(
    arguments_json: &str,
) -> Result<(crate::swarm::SwarmWorkerRole, String, String), String> {
    let val: serde_json::Value = serde_json::from_str(arguments_json)
        .map_err(|e| format!("spawn_worker invalid JSON args: {e}"))?;
    let role_raw = val
        .get("role")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "spawn_worker requires `role`".to_string())?;
    let role = crate::swarm::SwarmWorkerRole::parse(role_raw)
        .ok_or_else(|| format!("spawn_worker unknown role `{role_raw}`"))?;
    let brief = val
        .get("brief")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "spawn_worker requires non-empty `brief`".to_string())?
        .to_string();
    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| brief.chars().take(40).collect());
    Ok((role, title, brief))
}

fn insert_finished_thinking(
    chat_thoughts: &mut std::collections::BTreeMap<usize, String>,
    chat_log_idx: Option<usize>,
    thinking: &str,
    thinking_tokens: usize,
) {
    if let Some(chat_idx) = chat_log_idx {
        if !thinking.trim().is_empty() {
            chat_thoughts.insert(chat_idx, thinking.to_string());
        } else if thinking_tokens > 0 {
            chat_thoughts.insert(
                chat_idx,
                format!(
                    "[{} {} thinking tok — {}]",
                    crate::i18n::tr("Hidden by provider:", "Скрыто провайдером:"),
                    thinking_tokens,
                    crate::i18n::tr(
                        "CLI does not expose raw thought text",
                        "CLI не отдаёт текст размышлений"
                    )
                ),
            );
        }
    }
}

fn sync_native_session_after_turn(
    ctx: &mut ContextEngine,
    prov_key: Option<&str>,
    native_sid: Option<&str>,
) {
    if let (Some(key), Some(sid)) = (prov_key, native_sid) {
        ctx.native_cli_session = Some((key.to_string(), sid.to_string()));
        ctx.mark_native_synced_now();
    } else if ctx
        .native_cli_session
        .as_ref()
        .is_some_and(|(k, _)| Some(k.as_str()) == prov_key)
    {
        ctx.mark_native_synced_now();
    }
}

fn apply_compaction_outcome(
    ctx: &mut ContextEngine,
    evict_up_to_id: u64,
    summary: Result<String, String>,
) -> (usize, &'static str) {
    match summary {
        Ok(text) => (
            ctx.apply_llm_compaction(evict_up_to_id, &text),
            crate::i18n::tr("LLM summary", "LLM-резюме"),
        ),
        Err(_) => (
            ctx.compact_if_over_budget(4096),
            crate::i18n::tr("heuristic fallback", "эвристический фолбэк"),
        ),
    }
}

fn execute_recall_memory_tool(memory: &MemoryStore, args_json: &str) -> Result<String, String> {
    let val: serde_json::Value = serde_json::from_str(args_json)
        .map_err(|e| format!("recall_memory invalid JSON args: {e}"))?;
    if let Some(id) = val.get("recall_id").and_then(|v| v.as_i64()) {
        return match memory.recall_get(id)? {
            Some(text) => match text.char_indices().nth(8000) {
                Some((idx, _)) => Ok(format!("{}\n...[truncated]", &text[..idx])),
                None => Ok(text),
            },
            None => Ok(format!("recall_id {id} not found")),
        };
    }
    let query = val
        .get("query")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(q) = query {
        let limit = val
            .get("limit")
            .and_then(|v| v.as_u64())
            .map_or(5, |n| usize::try_from(n).unwrap_or(12))
            .clamp(1, 12);
        let hits = memory.recall_search(q, limit)?;
        if hits.is_empty() {
            return Ok("no matching observations".to_string());
        }
        let lines: Vec<String> = hits
            .into_iter()
            .map(|h| format!("[#{} | {}] {}", h.id, h.source_label, h.snippet))
            .collect();
        return Ok(lines.join("\n"));
    }
    Err("recall_memory requires `recall_id` or `query`".into())
}

fn finish_stream(
    model: &mut UiModel,
    memory: &MemoryStore,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
) {
    rt.chat_abort = None;
    rt.turn_seq = rt.turn_seq.wrapping_add(1);
    let a = std::mem::take(&mut rt.accum);
    if !model.live_plan_steps.is_empty() && !model.plan_from_provider {
        progress::finish_auto_plan(&mut model.live_plan_steps);
    }
    if !model.live_subagents.is_empty() {
        progress::finalize_running_subagents(&mut model.live_subagents, false);
    }
    let header = build_stream_trail(
        &model.live_plan_steps,
        &model.live_subagents,
        &model.live_activities,
    );
    prepend_trail_to_entry(&mut model.chat_log, a.chat_log_idx, header);
    insert_finished_thinking(
        &mut model.chat_thoughts,
        a.chat_log_idx,
        &a.thinking,
        a.thinking_tokens,
    );
    let finished_text = a.text.clone();
    let finished_uid = model.active_session_uid;
    let native_sid = a.native_session_id.clone();
    let prov_key = a.active_provider_key.clone().or_else(|| {
        model
            .effective_chat_provider()
            .map(|p| ContextEngine::provider_session_key(&p))
    });
    record_finished_turn(ctx, a);
    sync_native_session_after_turn(ctx, prov_key.as_deref(), native_sid.as_deref());
    clear_live_turn_progress(model);
    model.streaming = false;
    model.status_msg = "RESPONSE COMPLETE".into();
    controller::persist_active_session(model, ctx, memory);
    controller::deliver_completed_peer_reply(model, memory, ctx, rt, finished_uid, &finished_text);
}

fn continue_active_tool_turn(
    model: &mut UiModel,
    memory: &MemoryStore,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
) {
    let Some(profile) = model
        .config
        .resolve_provider_spec(model.effective_chat_provider_spec())
        .or_else(|| model.config.providers.first().cloned())
    else {
        finish_stream(model, memory, ctx, rt);
        return;
    };
    let prev = std::mem::take(&mut rt.accum);
    let next_round = prev.auto_tool_rounds.saturating_add(1);
    record_finished_turn(ctx, prev);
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
            let idx = model.chat_log.len();
            model
                .chat_log
                .push((profile.id.clone(), String::new(), NEON_GREEN));
            rt.accum = TurnAccum {
                chat_log_idx: Some(idx),
                active_model: Some(profile.model.clone()),
                auto_tool_rounds: next_round,
                ..TurnAccum::default()
            };
            model.streaming = true;
            model.status_msg = format!(
                "STREAMING // {} (tool round {next_round}/{MAX_AUTO_TOOL_ROUNDS})",
                profile.id
            );
            rt.chat_abort = Some(controller::spawn_chat_stream(
                model.active_session_uid,
                seq,
                profile,
                prep,
                rt.bg_tx.clone(),
            ));
        }
        Err(e) => {
            rt.chat_abort = None;
            rt.turn_seq = rt.turn_seq.wrapping_add(1);
            clear_live_turn_progress(model);
            model.chat_log.push(("ERROR".into(), e, CRIMSON));
            model.streaming = false;
        }
    }
}

struct ShellTargetMut<'a> {
    chat_log: &'a mut Vec<(String, String, Color)>,
    shell_running: &'a mut bool,
    shell_output_lines: &'a mut Vec<String>,
    shell_overflow_lines: &'a mut usize,
    context_tokens: &'a mut usize,
    ctx: &'a mut ContextEngine,
    turn_seq: &'a mut u64,
    chat_abort: &'a mut Option<tokio::task::AbortHandle>,
    accum: &'a mut TurnAccum,
    attention: Option<&'a mut SessionAttention>,
    status_msg: Option<&'a mut String>,
}

fn apply_shell_bg_event(target: ShellTargetMut<'_>, event: shell_exec::ShellBgEvent) {
    match event {
        shell_exec::ShellBgEvent::Line { turn_seq, line } => {
            if turn_seq != *target.turn_seq || !*target.shell_running {
                return;
            }
            target.accum.shell_raw_output.push_str(&line);
            target.accum.shell_raw_output.push('\n');
            if target.shell_output_lines.len() < shell_exec::MAX_VISUAL_SHELL_LINES {
                target.shell_output_lines.push(line);
            } else {
                *target.shell_overflow_lines += 1;
            }
            if let Some(entry) = target
                .accum
                .chat_log_idx
                .and_then(|i| target.chat_log.get_mut(i))
            {
                entry.1 = shell_exec::render_shell_card_markdown(
                    &target.accum.shell_cmd,
                    target.shell_output_lines,
                    *target.shell_overflow_lines,
                    None,
                );
            }
        }
        shell_exec::ShellBgEvent::Finished {
            turn_seq,
            command,
            exit_code,
            duration_ms,
            error,
        } => {
            if turn_seq != *target.turn_seq || !*target.shell_running {
                return;
            }
            *target.turn_seq = target.turn_seq.wrapping_add(1);
            *target.chat_abort = None;
            *target.shell_running = false;
            let secs = duration_ms as f64 / 1000.0;
            let (footer, ok) = if let Some(err) = error {
                (
                    format!(
                        "✗ **{}**: {err}",
                        crate::i18n::tr("launch error", "ошибка запуска")
                    ),
                    false,
                )
            } else if exit_code == Some(0) {
                (format!("✓ **exit 0** · {secs:.2}s"), true)
            } else {
                (
                    format!("✗ **exit {}** · {secs:.2}s", exit_code.unwrap_or(-1)),
                    false,
                )
            };
            let a = std::mem::take(target.accum);
            if let Some(entry) = a.chat_log_idx.and_then(|i| target.chat_log.get_mut(i)) {
                entry.1 = shell_exec::render_shell_card_markdown(
                    &command,
                    target.shell_output_lines,
                    *target.shell_overflow_lines,
                    Some(&footer),
                );
            }
            target.ctx.push_turn_with_attachments(
                MessageRole::User,
                shell_exec::format_shell_turn_for_context(&command, &a.shell_raw_output, exit_code),
                None,
                Vec::new(),
            );
            *target.context_tokens = target.ctx.knowledge.prefix_tokens
                + target
                    .ctx
                    .turns
                    .iter()
                    .map(|t| t.approx_tokens)
                    .sum::<usize>();
            if let Some(attn) = target.attention {
                *attn = if ok {
                    SessionAttention::ShellDone
                } else {
                    SessionAttention::Error
                };
            }
            if let Some(status) = target.status_msg {
                *status = if ok {
                    "SHELL COMPLETE (exit 0)".into()
                } else {
                    format!("SHELL FAILED (exit {})", exit_code.unwrap_or(-1))
                };
            }
        }
    }
}

fn handle_active_chat_stream(
    model: &mut UiModel,
    memory: &MemoryStore,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    seq: u64,
    stream_ev: StreamEvent,
) {
    if seq != rt.turn_seq || !model.streaming {
        return;
    }
    match stream_ev {
        StreamEvent::TextDelta(chunk) => {
            rt.accum.text.push_str(&chunk);
            if model.live_activities.iter().all(|a| a.finished) {
                model.live_action_summary = "Composing response...".into();
            }
            if let Some(slot) = rt
                .accum
                .chat_log_idx
                .and_then(|i| model.chat_log.get_mut(i))
            {
                slot.1.push_str(&chunk);
            }
        }
        StreamEvent::ThinkingDelta(t) => {
            rt.accum.thinking.push_str(&t);
            append_live_thinking_full(&mut model.live_thinking_full, &t);
            update_live_thought(&mut model.live_thought, &rt.accum.thinking);
        }
        StreamEvent::ThinkingTokens(n) => {
            rt.accum.thinking_tokens = rt.accum.thinking_tokens.max(n);
            model.live_thinking_tokens = model.live_thinking_tokens.max(n);
        }
        StreamEvent::Signature(s) => rt.accum.sig = Some(s),
        StreamEvent::NativeSessionId(sid) => {
            if !sid.trim().is_empty() {
                rt.accum.native_session_id = Some(sid);
            }
        }
        StreamEvent::PlanSteps(steps) => {
            model.live_plan_steps = steps;
            model.plan_from_provider = true;
        }
        StreamEvent::SubagentUpdate(sub) => {
            model.live_action_summary = format!("Spawning agent [{}] — {}", sub.role, sub.summary);
            progress::upsert_subagent(&mut model.live_subagents, sub);
        }
        StreamEvent::Activity(act) => {
            if !act.finished {
                model.live_action_summary = progress::summarize_activity(&act);
            }
            if act.finished && act.kind == ActivityKind::Write {
                let _ = memory.record_edit_signal(
                    "edit:cli",
                    &format!("{} {}", crate::i18n::tr("Edit", "Правка"), act.target),
                );
                evolve_ctrl::refresh_evolve_state(model, memory);
            }
            if act.finished && matches!(act.kind, ActivityKind::Write | ActivityKind::Exec) {
                model.turn_completed_ops += 1;
                if !model.plan_from_provider {
                    progress::advance_auto_plan_on_op(
                        &mut model.live_plan_steps,
                        model.turn_completed_ops,
                    );
                }
            }
            upsert_activity(&mut model.live_activities, act, 12);
        }
        StreamEvent::ToolCall(call) => {
            let eff_spec = model.effective_chat_provider_spec().to_string();
            let local_tools = model
                .config
                .resolve_provider_spec(&eff_spec)
                .is_none_or(|p| {
                    matches!(
                        p.category,
                        ProviderCategory::ApiToken | ProviderCategory::LocalModel
                    )
                });
            if !local_tools {
                return;
            }
            let raw_id = call.vendor_id.as_deref().unwrap_or(&call.canonical_id);
            let canon = ctx.register_vendor_tool_id(&eff_spec, raw_id);
            let (kind, target) = tool_call_activity_key(&call.name, &call.arguments_json);
            let act_ev = ActivityEvent {
                kind,
                target,
                detail: String::new(),
                finished: false,
            };
            model.live_action_summary = progress::summarize_activity(&act_ev);
            upsert_activity(&mut model.live_activities, act_ev, 12);
            model.chat_log.push((
                format!("TOOL:{}", call.name),
                call.arguments_json.clone(),
                GOLD,
            ));
            rt.accum.tools.push(CanonicalToolCall {
                canonical_id: canon.clone(),
                vendor_id: call.vendor_id.or(Some(call.canonical_id)),
                name: call.name.clone(),
                arguments_json: call.arguments_json.clone(),
            });
            rt.accum.pending_tools_in_flight = rt.accum.pending_tools_in_flight.saturating_add(1);
            let (ws, bg, tname, args, tseq, suid) = (
                rt.workspace.clone(),
                rt.bg_tx.clone(),
                call.name,
                call.arguments_json,
                rt.turn_seq,
                model.active_session_uid,
            );
            if tname == "list_sessions" {
                let summary = controller::format_open_sessions_summary(model, ctx);
                send_tool_finished_event(&bg, suid, tseq, canon, tname, Ok(summary));
                return;
            }
            if tname == "recall_memory" {
                let res = execute_recall_memory_tool(memory, &args);
                send_tool_finished_event(&bg, suid, tseq, canon, tname, res);
                return;
            }
            if tname == "ask_session" {
                let result = match parse_ask_session_args(&args) {
                    Ok((target, msg)) => controller::dispatch_message_to_peer_session(
                        model, memory, ctx, rt, target, &msg, 0, 1,
                    ),
                    Err(e) => Err(e),
                };
                send_tool_finished_event(&bg, suid, tseq, canon, tname, result);
                return;
            }
            if tname == "spawn_worker" {
                match parse_spawn_worker_args(&args) {
                    Ok((role, title, brief)) => {
                        let cfg = model.config.clone();
                        let knowledge_prefix = ctx.knowledge.immutable_prefix.clone();
                        let cancel = Arc::clone(&rt.accum.swarm_cancel);
                        let sub_id = format!("worker-{canon}");
                        tokio::spawn(async move {
                            let (sw_tx, mut sw_rx) = mpsc::channel(64);
                            let bg_fwd = bg.clone();
                            let fwd = tokio::spawn(async move {
                                while let Some(ev) = sw_rx.recv().await {
                                    let _ = bg_fwd.send(RuntimeBgEvent::Swarm(ev)).await;
                                }
                            });
                            let res = crate::swarm::run_single_worker(
                                crate::swarm::WorkerRunRequest {
                                    cfg,
                                    workspace: ws,
                                    knowledge_prefix,
                                    role,
                                    sub_id,
                                    title,
                                    brief,
                                    dep_context: String::new(),
                                    cancel,
                                },
                                Some(sw_tx),
                            )
                            .await;
                            let _ = fwd.await;
                            let tool_res = if res.ok {
                                Ok(format!(
                                    "[{} · {}]\n{}",
                                    res.role.badge(),
                                    res.model_label,
                                    res.output
                                ))
                            } else {
                                Err(res.output)
                            };
                            let _ = bg
                                .send(RuntimeBgEvent::ToolFinished {
                                    session_uid: suid,
                                    turn_seq: tseq,
                                    canonical_id: canon,
                                    name: "spawn_worker".to_string(),
                                    result: tool_res,
                                })
                                .await;
                        });
                    }
                    Err(e) => {
                        send_tool_finished_event(&bg, suid, tseq, canon, tname, Err(e));
                    }
                }
                return;
            }
            if tname == "run_shell" {
                let command = serde_json::from_str::<serde_json::Value>(&args)
                    .ok()
                    .and_then(|v| {
                        v.get("command")
                            .and_then(|c| c.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                if command.trim().is_empty() {
                    send_tool_finished_event(
                        &bg,
                        suid,
                        tseq,
                        canon,
                        tname,
                        Err("run_shell requires non-empty `command`".to_string()),
                    );
                    return;
                }
                if model.shell_confirm_modal.is_some() {
                    send_tool_finished_event(
                        &bg,
                        suid,
                        tseq,
                        canon,
                        tname,
                        Err("another shell command confirmation is already open".to_string()),
                    );
                    return;
                }
                model.shell_confirm_modal = Some(state::PendingShellConfirm {
                    session_uid: suid,
                    turn_seq: tseq,
                    canonical_id: canon,
                    command,
                    choice_yes: false,
                });
                model.status_msg = crate::i18n::tr(
                    "ALLOW SHELL COMMAND? [y:YES · n:NO]",
                    "РАЗРЕШИТЬ SHELL-КОМАНДУ? [y:ДА · n:НЕТ]",
                )
                .into();
                return;
            }
            tokio::spawn(async move {
                let n = tname.clone();
                let result = tokio::task::spawn_blocking(move || {
                    ToolExecutor::new(ws, false).execute(&n, &args)
                })
                .await
                .unwrap_or_else(|e| Err(format!("tool join error: {e}")));
                let _ = bg
                    .send(RuntimeBgEvent::ToolFinished {
                        session_uid: suid,
                        turn_seq: tseq,
                        canonical_id: canon,
                        name: tname,
                        result,
                    })
                    .await;
            });
        }
        StreamEvent::Usage {
            input_tokens,
            output_tokens,
        } => model.context_tokens = input_tokens + output_tokens,
        StreamEvent::Done => {
            if rt.accum.pending_tools_in_flight > 0 {
                rt.accum.stream_done_waiting_tools = true;
                model.live_action_summary = crate::i18n::tr(
                    "Waiting for tool/worker results...",
                    "Ожидание результатов инструментов/воркеров...",
                )
                .into();
            } else if !rt.accum.pending_tool_results.is_empty()
                && rt.accum.auto_tool_rounds < MAX_AUTO_TOOL_ROUNDS
            {
                continue_active_tool_turn(model, memory, ctx, rt);
            } else {
                finish_stream(model, memory, ctx, rt);
            }
        }
        StreamEvent::Error(e) => {
            if let Some(ab) = rt.chat_abort.take() {
                ab.abort();
            }
            rt.turn_seq = rt.turn_seq.wrapping_add(1);
            model
                .pending_relays
                .retain(|r| r.target_uid != model.active_session_uid);
            let _ = memory.record_failure_signal("stream", &e);
            evolve_ctrl::refresh_evolve_state(model, memory);
            let a = std::mem::take(&mut rt.accum);
            let header = build_stream_trail(&[], &[], &model.live_activities);
            prepend_trail_to_entry(&mut model.chat_log, a.chat_log_idx, header);
            clear_live_turn_progress(model);
            model.streaming = false;
            let preview: String = e.lines().next().unwrap_or(&e).chars().take(72).collect();
            model.chat_log.push(("ERROR".into(), e, CRIMSON));
            model.status_msg = format!("STREAM ERROR: {preview}");
        }
    }
}

fn handle_parked_chat_stream(
    slot: &mut SessionSlot,
    prt: &mut ParkedSessionRuntime,
    turn_seq: u64,
    event: StreamEvent,
) {
    if turn_seq != prt.turn_seq || !slot.streaming {
        return;
    }
    match event {
        StreamEvent::TextDelta(chunk) => {
            prt.accum.text.push_str(&chunk);
            slot.live_action_summary = "Composing response...".into();
            if let Some(entry) = prt
                .accum
                .chat_log_idx
                .and_then(|i| slot.chat_log.get_mut(i))
            {
                entry.1.push_str(&chunk);
            }
        }
        StreamEvent::ThinkingDelta(t) => {
            prt.accum.thinking.push_str(&t);
            append_live_thinking_full(&mut slot.live_thinking_full, &t);
            update_live_thought(&mut slot.live_thought, &prt.accum.thinking);
        }
        StreamEvent::ThinkingTokens(n) => {
            prt.accum.thinking_tokens = prt.accum.thinking_tokens.max(n);
        }
        StreamEvent::Signature(s) => prt.accum.sig = Some(s),
        StreamEvent::NativeSessionId(sid) => {
            if !sid.trim().is_empty() {
                prt.accum.native_session_id = Some(sid);
            }
        }
        StreamEvent::PlanSteps(steps) => {
            slot.live_plan_steps = steps;
            slot.plan_from_provider = true;
        }
        StreamEvent::SubagentUpdate(sub) => {
            slot.live_action_summary = format!("Spawning [{}]", sub.role);
            progress::upsert_subagent(&mut slot.live_subagents, sub);
        }
        StreamEvent::Activity(act) => {
            if !act.finished {
                slot.live_action_summary = progress::summarize_activity(&act);
            }
            upsert_activity(&mut slot.live_activities, act, 12);
        }
        StreamEvent::Usage {
            input_tokens,
            output_tokens,
        } => slot.context_tokens = input_tokens + output_tokens,
        StreamEvent::Error(err) => {
            if let Some(ab) = prt.chat_abort.take() {
                ab.abort();
            }
            prt.turn_seq = prt.turn_seq.wrapping_add(1);
            let a = std::mem::take(&mut prt.accum);
            let header = build_stream_trail(&[], &[], &slot.live_activities);
            prepend_trail_to_entry(&mut slot.chat_log, a.chat_log_idx, header);
            clear_slot_live_progress(slot);
            slot.chat_log.push(("ERROR".into(), err, CRIMSON));
            slot.streaming = false;
            slot.attention = SessionAttention::Error;
        }
        StreamEvent::Done => {
            prt.chat_abort = None;
            prt.turn_seq = prt.turn_seq.wrapping_add(1);
            let a = std::mem::take(&mut prt.accum);
            if !slot.live_plan_steps.is_empty() && !slot.plan_from_provider {
                progress::finish_auto_plan(&mut slot.live_plan_steps);
            }
            if !slot.live_subagents.is_empty() {
                progress::finalize_running_subagents(&mut slot.live_subagents, false);
            }
            let header = build_stream_trail(
                &slot.live_plan_steps,
                &slot.live_subagents,
                &slot.live_activities,
            );
            prepend_trail_to_entry(&mut slot.chat_log, a.chat_log_idx, header);
            insert_finished_thinking(
                &mut slot.chat_thoughts,
                a.chat_log_idx,
                &a.thinking,
                a.thinking_tokens,
            );
            let prt_text_asks_question = a.text.trim().ends_with('?');
            let (native_sid, prov_key) =
                (a.native_session_id.clone(), a.active_provider_key.clone());
            record_finished_turn(&mut prt.ctx, a);
            sync_native_session_after_turn(
                &mut prt.ctx,
                prov_key.as_deref(),
                native_sid.as_deref(),
            );
            clear_slot_live_progress(slot);
            slot.streaming = false;
            slot.attention = if prt_text_asks_question {
                SessionAttention::Question
            } else {
                SessionAttention::ReplyReady
            };
        }
        StreamEvent::ToolCall(_) => {}
    }
}

/// Processes one background stream, tool, shell, council, or evolution event in the TUI state machine.
pub fn handle_bg_event(
    model: &mut UiModel,
    memory: &MemoryStore,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    ev: RuntimeBgEvent,
) {
    match ev {
        RuntimeBgEvent::ChatStream(seq, stream_ev) => {
            handle_active_chat_stream(model, memory, ctx, rt, seq, stream_ev);
        }
        RuntimeBgEvent::ChatStreamSession {
            session_uid,
            turn_seq,
            event,
        } => {
            if session_uid == model.active_session_uid {
                handle_active_chat_stream(model, memory, ctx, rt, turn_seq, event);
            } else if let (Some(slot), Some(prt)) = (
                model.sessions.iter_mut().find(|s| s.uid == session_uid),
                model.parked_runtimes.get_mut(&session_uid),
            ) {
                let is_active_turn = turn_seq == prt.turn_seq && slot.streaming;
                let completed_reply = (is_active_turn && matches!(event, StreamEvent::Done))
                    .then(|| prt.accum.text.clone());
                let errored = is_active_turn && matches!(event, StreamEvent::Error(_));
                handle_parked_chat_stream(slot, prt, turn_seq, event);
                if errored {
                    model.pending_relays.retain(|r| r.target_uid != session_uid);
                } else if let Some(reply_text) = completed_reply {
                    controller::deliver_completed_peer_reply(
                        model,
                        memory,
                        ctx,
                        rt,
                        session_uid,
                        &reply_text,
                    );
                }
            }
        }
        RuntimeBgEvent::Shell { session_uid, event } => {
            if session_uid == model.active_session_uid {
                apply_shell_bg_event(
                    ShellTargetMut {
                        chat_log: &mut model.chat_log,
                        shell_running: &mut model.shell_running,
                        shell_output_lines: &mut model.shell_output_lines,
                        shell_overflow_lines: &mut model.shell_overflow_lines,
                        context_tokens: &mut model.context_tokens,
                        ctx,
                        turn_seq: &mut rt.turn_seq,
                        chat_abort: &mut rt.chat_abort,
                        accum: &mut rt.accum,
                        attention: None,
                        status_msg: Some(&mut model.status_msg),
                    },
                    event,
                );
            } else if let (Some(slot), Some(prt)) = (
                model.sessions.iter_mut().find(|s| s.uid == session_uid),
                model.parked_runtimes.get_mut(&session_uid),
            ) {
                apply_shell_bg_event(
                    ShellTargetMut {
                        chat_log: &mut slot.chat_log,
                        shell_running: &mut slot.shell_running,
                        shell_output_lines: &mut slot.shell_output_lines,
                        shell_overflow_lines: &mut slot.shell_overflow_lines,
                        context_tokens: &mut slot.context_tokens,
                        ctx: &mut prt.ctx,
                        turn_seq: &mut prt.turn_seq,
                        chat_abort: &mut prt.chat_abort,
                        accum: &mut prt.accum,
                        attention: Some(&mut slot.attention),
                        status_msg: None,
                    },
                    event,
                );
            }
        }
        RuntimeBgEvent::ToolFinished {
            session_uid,
            turn_seq,
            canonical_id,
            name,
            result,
        } if session_uid != model.active_session_uid => {
            if let (Some(slot), Some(prt)) = (
                model.sessions.iter_mut().find(|s| s.uid == session_uid),
                model.parked_runtimes.get_mut(&session_uid),
            ) {
                if turn_seq == prt.turn_seq {
                    let (content, is_error) = match result {
                        Ok(o) => (o, false),
                        Err(e) => (e, true),
                    };
                    slot.chat_log.push((
                        format!("TOOL_OUT:{name}"),
                        content.chars().take(120).collect(),
                        if is_error { CRIMSON } else { STEEL },
                    ));
                    let tr = CanonicalToolResult {
                        canonical_id,
                        name,
                        content,
                        is_error,
                        recall_id: None,
                    };
                    if prt.accum.chat_log_idx.is_some() {
                        prt.accum.pending_tool_results.push(tr);
                    } else {
                        push_tool_turn(&mut prt.ctx, tr);
                    }
                }
            }
        }
        RuntimeBgEvent::ToolFinished { turn_seq, .. } if turn_seq != rt.turn_seq => {}
        RuntimeBgEvent::ToolFinished {
            session_uid: _,
            turn_seq: _,
            canonical_id,
            name,
            result,
        } => {
            rt.accum.pending_tools_in_flight = rt.accum.pending_tools_in_flight.saturating_sub(1);
            let (content, is_error) = match result {
                Ok(o) => (o, false),
                Err(e) => (e, true),
            };
            if is_error {
                let _ = memory.record_failure_signal(&format!("tool:{name}"), &content);
                evolve_ctrl::refresh_evolve_state(model, memory);
            } else if matches!(name.as_str(), "write_file" | "edit_file") {
                let _ = memory.record_edit_signal(&format!("edit:{name}"), &content);
                evolve_ctrl::refresh_evolve_state(model, memory);
            }
            let (kind, target) = rt
                .accum
                .tools
                .iter()
                .find(|t| t.canonical_id == canonical_id)
                .map(|t| tool_call_activity_key(&t.name, &t.arguments_json))
                .unwrap_or_else(|| (tool_kind_for_name(&name), name.clone()));
            if model.streaming {
                if !is_error && matches!(kind, ActivityKind::Write | ActivityKind::Exec) {
                    model.turn_completed_ops += 1;
                    if !model.plan_from_provider {
                        progress::advance_auto_plan_on_op(
                            &mut model.live_plan_steps,
                            model.turn_completed_ops,
                        );
                    }
                }
                upsert_activity(
                    &mut model.live_activities,
                    ActivityEvent {
                        kind,
                        target,
                        detail: if is_error {
                            "error".into()
                        } else {
                            "ok".into()
                        },
                        finished: true,
                    },
                    12,
                );
            }
            model.chat_log.push((
                format!("TOOL_OUT:{name}"),
                content.chars().take(120).collect(),
                if is_error { CRIMSON } else { STEEL },
            ));
            let tr = CanonicalToolResult {
                canonical_id,
                name,
                content,
                is_error,
                recall_id: None,
            };
            if rt.accum.chat_log_idx.is_some() {
                rt.accum.pending_tool_results.push(tr);
            } else {
                push_tool_turn(ctx, tr);
            }
            if rt.accum.stream_done_waiting_tools && rt.accum.pending_tools_in_flight == 0 {
                if rt.accum.auto_tool_rounds < MAX_AUTO_TOOL_ROUNDS {
                    continue_active_tool_turn(model, memory, ctx, rt);
                } else {
                    finish_stream(model, memory, ctx, rt);
                }
            }
        }
        RuntimeBgEvent::Council(cev) => handle_council_event(model, cev),
        RuntimeBgEvent::Evolve(eev) => handle_evolve_event(model, memory, eev),
        RuntimeBgEvent::Swarm(sev) => handle_swarm_event(model, memory, ctx, rt, sev),
        RuntimeBgEvent::ModelsRefreshed(catalogs) => {
            let updated = model.config.apply_live_models(&catalogs);
            model.providers = crate::provider::discover_providers(&model.config);
            if updated > 0 {
                let total: usize = model
                    .config
                    .providers
                    .iter()
                    .map(|p| p.available_models.len())
                    .sum();
                model.status_msg =
                    format!("LIVE MODELS SYNCED ({updated} providers · {total} models)");
            }
            let agy_ready = model
                .providers
                .iter()
                .any(|st| st.profile.id == "agy" && st.ready);
            if agy_ready && !catalogs.contains_key("agy") {
                model.status_msg = format!(
                    "{} · {}",
                    model.status_msg,
                    crate::i18n::tr(
                        "agy models: no response in 15 sec, agy list not updated ([r] retry)",
                        "agy models: нет ответа за 15 sec, список agy не обновлён ([r] повторить)"
                    )
                );
            }
        }
        RuntimeBgEvent::CodeIndexReady(res) => {
            model.code_index_loading = false;
            let on_map = model.screen == ActiveScreen::Settings
                && model.settings_tab == state::SettingsTab::Map;
            match res {
                Ok(report) => {
                    if on_map {
                        let short_root = &report.merkle_root[..report.merkle_root.len().min(8)];
                        model.status_msg = format!(
                            "MAP: {} files · {} sym (Merkle {short_root})",
                            report.total_files, report.total_symbols
                        );
                    }
                    model.code_index = Some(report);
                }
                Err(err) => {
                    if on_map {
                        model.status_msg = format!("MAP ERROR: {err}");
                    }
                }
            }
        }
        RuntimeBgEvent::UpdateFinished(outcome) => {
            use crate::i18n::tr;
            use crate::updater::UpdateOutcome;
            let (msg, color) = match outcome {
                UpdateOutcome::Updated {
                    old_sha,
                    new_sha,
                    behind,
                    ..
                } => (
                    format!(
                        "{} ({old_sha} -> {new_sha}, +{behind} {}). {}",
                        tr("Update installed", "Обновление установлено"),
                        tr("commits", "коммитов"),
                        tr(
                            "Restart m-agi to launch the new version.",
                            "Перезапустите m-agi для запуска новой версии."
                        )
                    ),
                    NEON_GREEN,
                ),
                UpdateOutcome::UpToDate { sha } => (
                    format!(
                        "m-agi {} ({} {sha}).",
                        tr("is already up to date", "уже актуален"),
                        tr("commit", "коммит")
                    ),
                    NEON_GREEN,
                ),
                UpdateOutcome::SkippedDirty => (
                    tr(
                        "Update skipped: repository has uncommitted changes.",
                        "Обновление пропущено: в репозитории есть незакоммиченные изменения.",
                    )
                    .into(),
                    GOLD,
                ),
                UpdateOutcome::SkippedNotGit => (
                    tr(
                        "Update skipped: kit_root directory is not a git repository.",
                        "Обновление пропущено: каталог kit_root не является git-репозиторием.",
                    )
                    .into(),
                    GOLD,
                ),
                UpdateOutcome::SkippedNoUpstream => (
                    tr(
                        "Update skipped: no upstream tracking branch is configured.",
                        "Обновление пропущено: не настроен upstream-трекинг ветки.",
                    )
                    .into(),
                    GOLD,
                ),
                UpdateOutcome::SkippedDisabled => (
                    tr(
                        "Update skipped: updates are disabled by settings.",
                        "Обновление пропущено: обновление отключено настройками.",
                    )
                    .into(),
                    GOLD,
                ),
                UpdateOutcome::SkippedLocked => (
                    tr(
                        "Update skipped: another update process is already running.",
                        "Обновление пропущено: уже выполняется другой процесс обновления.",
                    )
                    .into(),
                    GOLD,
                ),
                UpdateOutcome::OfflineOrFetchFailed(reason) => (
                    format!(
                        "{}: {reason}",
                        tr(
                            "Failed to check for updates (offline or git fetch error)",
                            "Не удалось проверить обновления (офлайн или ошибка git fetch)"
                        )
                    ),
                    CRIMSON,
                ),
                UpdateOutcome::Failed(reason) => (
                    format!(
                        "{}: {reason}",
                        tr("m-agi update error", "Ошибка обновления m-agi")
                    ),
                    CRIMSON,
                ),
            };
            model.status_msg = msg.clone();
            model.chat_log.push(("SYSTEM".into(), msg, color));
        }
        RuntimeBgEvent::CatalogRefreshed(res) => {
            model.catalog_loading = false;
            match res {
                Ok(reg) => {
                    model.catalog = reg;
                    model.status_msg = format!(
                        "CATALOG UPDATED ({} skills · {} mcp · {} acp)",
                        model.catalog.skills.len(),
                        model.catalog.mcp.len(),
                        model.catalog.acp.len()
                    );
                }
                Err(e) => {
                    model.status_msg = format!("CATALOG REFRESH FAILED (using cached): {e}");
                }
            }
        }
        RuntimeBgEvent::CatalogSkillInstalled {
            name,
            group,
            result,
        } => match result {
            Ok(path) => {
                reload_project_loadout_states(model, rt);
                model.status_msg = format!("SKILL INSTALLED: {group}/{name}");
                model.chat_log.push((
                    "SKILL".into(),
                    format!("Installed {group}/{name} -> {}", path.display()),
                    NEON_GREEN,
                ));
            }
            Err(e) => {
                model.status_msg = format!("SKILL INSTALL ERROR: {e}");
                model.chat_log.push(("SKILL".into(), e, CRIMSON));
            }
        },
        RuntimeBgEvent::SkillDraftReady(res) => {
            if let Some(ref mut sb) = model.skill_builder {
                match res {
                    Ok(draft) => {
                        let mut groups: Vec<String> = model
                            .bridge_state
                            .core_groups
                            .iter()
                            .map(|g| g.id.clone())
                            .collect();
                        if !groups.iter().any(|g| g.eq_ignore_ascii_case(&draft.group)) {
                            groups.push(draft.group.clone());
                        }
                        let group_cursor = groups
                            .iter()
                            .position(|g| g.eq_ignore_ascii_case(&draft.group))
                            .unwrap_or(0);
                        sb.stage = state::SkillBuilderStage::Review {
                            draft: Box::new(draft),
                            groups,
                            group_cursor,
                            editing_group: false,
                            custom_group_input: String::new(),
                            error: None,
                        };
                        sb.error = None;
                        model.status_msg = "SKILL PLAN READY — REVIEW & CONFIRM".into();
                    }
                    Err(e) => {
                        sb.stage = state::SkillBuilderStage::InputIdea;
                        sb.error = Some(e.clone());
                        model.status_msg = format!("SKILL BUILDER ERROR: {e}");
                    }
                }
            }
        }
        RuntimeBgEvent::CompactionFinished {
            session_uid,
            evict_up_to_id,
            summary,
            then_send,
        } => {
            if session_uid == model.active_session_uid {
                let (evicted, note) = apply_compaction_outcome(ctx, evict_up_to_id, summary);
                model.compacted_count += evicted;
                model.context_tokens = ctx.knowledge.prefix_tokens
                    + ctx.turns.iter().map(|t| t.approx_tokens).sum::<usize>();
                model.chat_log.push((
                    "CTX".into(),
                    format!(
                        "Compacted ({note}): T3={evicted}, tokens={}",
                        model.context_tokens
                    ),
                    self::theme::CYAN,
                ));
                controller::persist_active_session(model, ctx, memory);
                if let Some(pending) = then_send {
                    controller::launch_prepared_chat_stream(
                        model,
                        memory,
                        ctx,
                        rt,
                        pending.profile,
                        pending.prior_plan,
                    );
                } else {
                    rt.chat_abort = None;
                    model.streaming = false;
                    clear_live_turn_progress(model);
                    model.status_msg =
                        format!("COMPACTED ({evicted} turns · {} tok)", model.context_tokens);
                }
            } else if let (Some(slot), Some(prt)) = (
                model.sessions.iter_mut().find(|s| s.uid == session_uid),
                model.parked_runtimes.get_mut(&session_uid),
            ) {
                let (evicted, note) =
                    apply_compaction_outcome(&mut prt.ctx, evict_up_to_id, summary);
                slot.compacted_count += evicted;
                slot.context_tokens = prt.ctx.knowledge.prefix_tokens
                    + prt.ctx.turns.iter().map(|t| t.approx_tokens).sum::<usize>();
                slot.chat_log.push((
                    "CTX".into(),
                    format!(
                        "Compacted ({note}): T3={evicted}, tokens={}",
                        slot.context_tokens
                    ),
                    self::theme::CYAN,
                ));
                slot.streaming = false;
            }
        }
    }
}

fn handle_swarm_event(
    model: &mut UiModel,
    memory: &MemoryStore,
    ctx: &mut ContextEngine,
    rt: &mut RuntimeState,
    sev: crate::swarm::SwarmEvent,
) {
    use crate::swarm::SwarmEvent;
    match sev {
        SwarmEvent::PlanReady(plan) => {
            let md = crate::swarm::format_plan_markdown(&plan, &model.config);
            let prompt_line = crate::i18n::tr(
                "Approve plan & launch workers? Press [Enter] or [y] to start, [Esc] or [n] to cancel (or reply 'yes').",
                "Утвердить план и запустить воркеров? Нажмите [Enter] или [y] для запуска, [Esc] или [n] для отмены (или напишите «да»).",
            );
            let full_md = format!("{md}\n\n**{prompt_line}**");
            let plan_json = serde_json::to_string(&plan).unwrap_or_default();
            let slice_count = plan.slices.len();
            let wave_count = plan.waves.len();
            model.pending_swarm_plan = Some(state::PendingSwarmPlan {
                task: plan.task.clone(),
                plan_json,
                knowledge_prefix: ctx.knowledge.immutable_prefix.clone(),
                slice_count,
                wave_count,
            });
            model.chat_log.push(("SWARM".into(), full_md, CYAN));
            rt.chat_abort = None;
            model.streaming = false;
            model.swarm_running = false;
            clear_live_turn_progress(model);
            model.status_msg = format!(
                "SWARM PLAN READY ({slice_count} stages · {wave_count} waves) — [Enter/y] Run · [Esc/n] Cancel"
            );
        }
        SwarmEvent::PlanSteps(steps) => {
            model.live_plan_steps = steps;
            model.plan_from_provider = true;
        }
        SwarmEvent::SubagentUpdate(sub) => {
            model.live_action_summary = format!("Swarm [{}] — {}", sub.role, sub.summary);
            progress::upsert_subagent(&mut model.live_subagents, sub);
        }
        SwarmEvent::Activity(act) => {
            if !act.finished {
                model.live_action_summary = progress::summarize_activity(&act);
            }
            upsert_activity(&mut model.live_activities, act, 12);
        }
        SwarmEvent::SynthesisDelta(chunk) => {
            rt.accum.text.push_str(&chunk);
            if let Some(slot) = rt
                .accum
                .chat_log_idx
                .and_then(|i| model.chat_log.get_mut(i))
            {
                slot.1.push_str(&chunk);
            }
        }
        SwarmEvent::Finished(run_res) => {
            rt.chat_abort = None;
            rt.turn_seq = rt.turn_seq.wrapping_add(1);
            let a = std::mem::take(&mut rt.accum);
            let empty_text = a.text.trim().is_empty();
            if empty_text && !run_res.synthesis.trim().is_empty() {
                if let Some(slot) = a.chat_log_idx.and_then(|i| model.chat_log.get_mut(i)) {
                    slot.1 = run_res.synthesis.clone();
                }
            }
            if !model.live_plan_steps.is_empty() && !model.plan_from_provider {
                progress::finish_auto_plan(&mut model.live_plan_steps);
            }
            if !model.live_subagents.is_empty() {
                progress::finalize_running_subagents(&mut model.live_subagents, false);
            }
            let header = build_stream_trail(
                &model.live_plan_steps,
                &model.live_subagents,
                &model.live_activities,
            );
            prepend_trail_to_entry(&mut model.chat_log, a.chat_log_idx, header);
            if empty_text {
                if !run_res.synthesis.trim().is_empty() {
                    ctx.push_turn(
                        MessageRole::Assistant,
                        run_res.synthesis.clone(),
                        a.active_model.clone(),
                    );
                }
            } else {
                record_finished_turn(ctx, a);
            }
            clear_live_turn_progress(model);
            model.streaming = false;
            model.swarm_running = false;
            let ok_cnt = run_res.results.iter().filter(|r| r.ok).count();
            model.status_msg = format!("SWARM COMPLETE ({ok_cnt}/{} ok)", run_res.results.len());
            controller::persist_active_session(model, ctx, memory);
        }
        SwarmEvent::Error(err) => {
            rt.chat_abort = None;
            rt.accum = TurnAccum::default();
            model.streaming = false;
            model.swarm_running = false;
            clear_live_turn_progress(model);
            let preview: String = err
                .lines()
                .next()
                .unwrap_or(&err)
                .chars()
                .take(72)
                .collect();
            model.chat_log.push(("SWARM".into(), err, CRIMSON));
            model.status_msg = format!("SWARM ERROR: {preview}");
        }
    }
}

fn handle_evolve_event(model: &mut UiModel, memory: &MemoryStore, eev: EvolveEvent) {
    match eev {
        EvolveEvent::CycleStarted {
            cycle,
            total_cycles,
            goal,
            ..
        } => {
            model.evolve_running = true;
            model.evolve_phase = format!(
                "{} {cycle}/{total_cycles} · {goal}",
                crate::i18n::tr("CYCLE", "ЦИКЛ")
            );
            model.status_msg = format!("EVOLVE GEN {cycle}/{total_cycles}");
        }
        EvolveEvent::Phase { cycle, label } => {
            model.evolve_phase = format!("{} {cycle} · {label}", crate::i18n::tr("CYCLE", "ЦИКЛ"));
        }
        EvolveEvent::CouncilProgress(cev) => match cev {
            CouncilEvent::NodeDelta { role, text } => {
                let col = &mut model.council_cols[role as usize];
                col.decision = NodeDecision::Running;
                col.output.push_str(&text);
            }
            CouncilEvent::NodeThinking { role, text } => {
                model.council_cols[role as usize].thinking.push_str(&text);
            }
            CouncilEvent::NodeActivity { role, event } => {
                upsert_activity(&mut model.council_cols[role as usize].activities, event, 6);
            }
            CouncilEvent::NodeFinished { role, decision } => {
                model.council_cols[role as usize].decision = decision;
            }
            CouncilEvent::Synthesized { summary, .. } => {
                model.council_verdict = summary;
            }
        },
        EvolveEvent::GenerationRecorded(g) => {
            evolve_ctrl::refresh_evolve_state(model, memory);
            if model.evolve_drilled == Some(state::EvolveFolder::for_status(g.status))
                && !model.evolve_pinned_ids.contains(&g.id)
            {
                model.evolve_pinned_ids.push(g.id);
            }
            if !model.evolve_generations.is_empty() {
                model.evolve_cursor = model.evolve_generations.len() - 1;
            }
            model.evolve_scroll = 0;
            model.status_msg = format!("GEN #{:02} -> {}", g.id, g.status.badge());
        }
        EvolveEvent::Finished { summary, .. } => {
            model.evolve_running = false;
            model.stream_elapsed_tenths = 0;
            evolve_ctrl::refresh_evolve_state(model, memory);
            if !model.evolve_generations.is_empty() {
                model.evolve_cursor = model.evolve_generations.len() - 1;
            }
            model.evolve_phase = summary.clone();
            model.status_msg = summary.clone();
            model.chat_log.push(("EVOLVE".into(), summary, NEON_GREEN));
        }
        EvolveEvent::Error(e) => {
            model.evolve_running = false;
            model.stream_elapsed_tenths = 0;
            model.evolve_phase = format!("{}: {e}", crate::i18n::tr("ERROR", "ОШИБКА"));
            model.status_msg = format!("EVOLVE ERROR: {e}");
            model.chat_log.push(("EVOLVE".into(), e, CRIMSON));
        }
    }
}

fn handle_council_event(model: &mut UiModel, cev: CouncilEvent) {
    match cev {
        CouncilEvent::NodeDelta { role, text } => {
            let col = &mut model.council_cols[role as usize];
            if col.decision == NodeDecision::Pending {
                col.decision = NodeDecision::Running;
            }
            col.output.push_str(&text);
        }
        CouncilEvent::NodeThinking { role, text } => {
            let col = &mut model.council_cols[role as usize];
            if col.decision == NodeDecision::Pending {
                col.decision = NodeDecision::Running;
            }
            col.thinking.push_str(&text);
        }
        CouncilEvent::NodeActivity { role, event } => {
            let col = &mut model.council_cols[role as usize];
            if col.decision == NodeDecision::Pending {
                col.decision = NodeDecision::Running;
            }
            upsert_activity(&mut col.activities, event, 6);
        }
        CouncilEvent::NodeFinished { role, decision } => {
            model.council_cols[role as usize].decision = decision;
            if let Some(sub) = model
                .live_subagents
                .iter_mut()
                .find(|s| s.id == role.display_name())
            {
                sub.status = if decision == NodeDecision::Failed {
                    SubagentStatus::Failed
                } else {
                    SubagentStatus::Done
                };
            }
        }
        CouncilEvent::Synthesized {
            summary,
            accepted_count,
        } => {
            model.council_verdict = summary.clone();
            model.streaming = false;
            clear_live_turn_progress(model);
            model.status_msg = format!("M-AGI CONSENSUS: {accepted_count}/3");
            model.chat_log.push((
                "M-AGI".into(),
                summary,
                if accepted_count >= 2 {
                    NEON_GREEN
                } else {
                    CRIMSON
                },
            ));
        }
    }
}

/// Renders the outer Evangelion HUD chrome and dispatches to the active screen view.
pub fn draw_ui(frame: &mut Frame, model: &UiModel) {
    let active_theme_id = model
        .theme_picker
        .as_ref()
        .map_or(model.config.theme.as_str(), |p| p.preview_id());
    let _ = theme::set_active_theme(active_theme_id);
    let _ = crate::i18n::set_active_lang(&model.config.language);
    let area = state::render_chrome(frame, model);
    match model.screen {
        ActiveScreen::Chat => chat_view::draw_chat(frame, area, model),
        ActiveScreen::Council => council_view::draw_council(frame, area, model),
        ActiveScreen::Settings => forge_view::draw_settings(frame, area, model),
        ActiveScreen::ExpHarness => forge_view::draw_exp_harness(frame, area, model),
        ActiveScreen::Guide => {
            guide_view::draw_guide(frame, area, model.guide_chapter, model.guide_scroll)
        }
        ActiveScreen::Evolve => evolve_view::draw_evolve(frame, area, model),
    }
    if let Some(ref picker) = model.theme_picker {
        theme::draw_theme_picker_modal(frame, area, picker, &model.config.theme);
    }
    if let Some(ref picker) = model.resume_picker {
        draw_resume_picker_modal(frame, area, picker);
    }
    if let Some(ref confirm) = model.shell_confirm_modal {
        draw_shell_confirm_modal(frame, area, confirm);
    }
    if let Some(ref sb) = model.skill_builder {
        forge_view::draw_skill_builder_modal(frame, area, sb);
    }
    if let Some(choice_yes) = model.workflow_install_prompt {
        draw_workflow_install_modal(frame, area, choice_yes);
    }
    if let Some(choice_yes) = model.exit_confirm {
        draw_exit_confirm_modal(frame, area, choice_yes);
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".into();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn draw_resume_picker_modal(frame: &mut Frame, area: Rect, picker: &state::ResumePickerState) {
    let pal = theme::palette();
    let w = area.width.saturating_sub(6).clamp(48, 92).min(area.width);
    let h = (picker.sessions.len() as u16 + 6)
        .clamp(8, 18)
        .min(area.height.saturating_sub(2));
    if w < 4 || h < 4 {
        return;
    }
    let popup = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);

    let inner_w = w.saturating_sub(2) as usize;
    let total = picker.sessions.len();
    let mut lines: Vec<Line<'static>> = Vec::new();
    if total == 0 {
        lines.push(Line::styled(
            crate::i18n::tr(
                "Saved sessions for this workspace:",
                "Сохранённые сессии этого workspace:",
            ),
            theme::fg(pal.steel),
        ));
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            crate::i18n::tr("  No saved sessions.", "  Нет сохранённых сессий."),
            theme::fg(pal.steel),
        ));
    } else {
        let sel = picker.cursor.min(total - 1);
        let visible = (h.saturating_sub(6) as usize).max(1);
        let start = if sel >= visible {
            (sel + 1 - visible).min(total.saturating_sub(visible))
        } else {
            0
        };
        let end = (start + visible).min(total);
        lines.push(Line::styled(
            truncate_chars(
                &format!(
                    "{} ({total}) — {} {}–{}:",
                    crate::i18n::tr("Saved sessions", "Сохранённые сессии"),
                    crate::i18n::tr("showing", "показаны"),
                    start + 1,
                    end
                ),
                inner_w,
            ),
            theme::fg(pal.steel),
        ));
        lines.push(Line::raw(""));
        for (idx, s) in picker.sessions.iter().enumerate().take(end).skip(start) {
            let model_raw = s
                .model_override
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
                .unwrap_or(&s.active_provider);
            let title = truncate_chars(&collapse_ws(&s.title), 20);
            let model_lbl = truncate_chars(&collapse_ws(model_raw), 16);
            let turns = format!("{} {}", s.turn_count, crate::i18n::tr("turns", "ходов"));
            let fixed_chars = 2
                + 4
                + title.chars().count()
                + 2
                + model_lbl.chars().count()
                + 2
                + turns.chars().count();
            let preview_budget = inner_w.saturating_sub(fixed_chars + 3);
            let clean_preview = collapse_ws(&s.preview);
            let preview = if preview_budget >= 6 && !clean_preview.is_empty() {
                format!(" — {}", truncate_chars(&clean_preview, preview_budget))
            } else {
                String::new()
            };
            if idx == sel {
                let row = truncate_chars(
                    &format!("▸ {:>2}. {title} [{model_lbl}] {turns}{preview}", idx + 1),
                    inner_w,
                );
                lines.push(Line::styled(row, theme::badge(pal.cyan)));
            } else {
                lines.push(Line::from(vec![
                    Span::styled(format!("  {:>2}. ", idx + 1), theme::fg(pal.steel)),
                    Span::styled(title, theme::bold(pal.cyan)),
                    Span::styled(format!(" [{model_lbl}] "), theme::fg(pal.gold)),
                    Span::styled(turns, theme::fg(pal.prose_fg)),
                    Span::styled(preview, theme::fg(pal.steel)),
                ]));
            }
        }
    }
    lines.push(Line::raw(""));
    lines.push(Line::styled(
        truncate_chars(
            crate::i18n::tr(
                "↑/↓:Select | Enter:Resume | d:Delete | Esc:Close",
                "↑/↓:Выбор | Enter:Восстановить | d:Удалить | Esc:Закрыть",
            ),
            inner_w,
        ),
        theme::bold(pal.neon_green),
    ));

    let modal = Paragraph::new(lines).block(theme::thick_block(
        crate::i18n::tr(
            " RESUME SESSION // SESSION HISTORY ",
            " RESUME SESSION // ИСТОРИЯ СЕССИЙ ",
        ),
        pal.cyan,
    ));
    frame.render_widget(modal, popup);
}

fn draw_shell_confirm_modal(frame: &mut Frame, area: Rect, confirm: &state::PendingShellConfirm) {
    let pal = theme::palette();
    let w = area.width.saturating_sub(6).clamp(44, 76).min(area.width);
    let h = 9u16.min(area.height.saturating_sub(2));
    if w < 4 || h < 4 {
        return;
    }
    let popup = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);

    let inner_w = w.saturating_sub(2) as usize;
    let yes_style = if confirm.choice_yes {
        theme::badge(pal.crimson)
    } else {
        theme::fg(pal.steel)
    };
    let no_style = if !confirm.choice_yes {
        theme::badge(pal.neon_green)
    } else {
        theme::fg(pal.steel)
    };
    let lines = vec![
        Line::styled(
            crate::i18n::tr(
                "Model requested shell execution:",
                "Модель запросила выполнение команды:",
            ),
            theme::fg(pal.steel),
        ),
        Line::styled(
            format!(
                "$ {}",
                truncate_chars(&collapse_ws(&confirm.command), inner_w.saturating_sub(2))
            ),
            theme::bold(pal.cyan),
        ),
        Line::raw(""),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" [ yes (y) ] ", yes_style),
            Span::raw("   "),
            Span::styled(" [ no (n) ] ", no_style),
        ]),
        Line::styled(
            truncate_chars(
                crate::i18n::tr(
                    "[y] Allow · [n / Esc] Deny · [←/→ + Enter]",
                    "[y] Разрешить · [n / Esc] Отклонить · [←/→ + Enter]",
                ),
                inner_w,
            ),
            theme::fg(pal.steel),
        ),
    ];
    let modal = Paragraph::new(lines).block(theme::thick_block(" ALLOW SHELL COMMAND? ", pal.gold));
    frame.render_widget(modal, popup);
}

fn draw_workflow_install_modal(frame: &mut Frame, area: Rect, choice_yes: bool) {
    let pal = theme::palette();
    let w = area.width.saturating_sub(8).clamp(44, 68).min(area.width);
    let h = 9u16.min(area.height.saturating_sub(2));
    if w < 4 || h < 4 {
        return;
    }
    let popup = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);

    let yes_style = if choice_yes {
        theme::badge(pal.neon_green)
    } else {
        theme::fg(pal.steel)
    };
    let no_style = if !choice_yes {
        theme::badge(pal.gold)
    } else {
        theme::fg(pal.steel)
    };
    let lines = vec![
        Line::styled(
            crate::i18n::tr(
                "No .agent-workflow/ found in this folder.",
                "В этой папке не найден .agent-workflow/.",
            ),
            theme::bold(pal.cyan),
        ),
        Line::styled(
            crate::i18n::tr(
                "Install M-AGI workflow (skills, rules, hooks) now?",
                "Установить воркфлоу M-AGI (скиллы, правила, хуки) сейчас?",
            ),
            theme::fg(pal.prose_fg),
        ),
        Line::raw(""),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" [ yes (y) ] ", yes_style),
            Span::raw("   "),
            Span::styled(" [ no (n) ] ", no_style),
        ]),
        Line::styled(
            crate::i18n::tr(
                "[y / Enter] Install · [n / Esc] Skip · [←/→] Switch",
                "[y / Enter] Установить · [n / Esc] Пропустить · [←/→] Выбор",
            ),
            theme::fg(pal.steel),
        ),
    ];
    let modal = Paragraph::new(lines)
        .block(theme::thick_block(" WORKFLOW NOT INSTALLED ", pal.cyan))
        .wrap(ratatui::widgets::Wrap { trim: false });
    frame.render_widget(modal, popup);
}

fn draw_exit_confirm_modal(frame: &mut Frame, area: Rect, choice_yes: bool) {
    let pal = theme::palette();
    let w = area.width.saturating_sub(8).clamp(32, 52).min(area.width);
    let h = 7u16.min(area.height.saturating_sub(2));
    let popup = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);

    let yes_style = if choice_yes {
        theme::badge(pal.crimson)
    } else {
        theme::fg(pal.steel)
    };
    let no_style = if !choice_yes {
        theme::badge(pal.neon_green)
    } else {
        theme::fg(pal.steel)
    };
    let lines = vec![
        Line::styled("EXIT ?", theme::bold(pal.gold)),
        Line::raw(""),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" [ yes (y) ] ", yes_style),
            Span::raw("   "),
            Span::styled(" [ no (n) ] ", no_style),
        ]),
        Line::styled(
            crate::i18n::tr(
                "[y] Yes · [n / Esc] No · [←/→ + Enter]",
                "[y] Да · [n / Esc] Нет · [←/→ + Enter]",
            ),
            theme::fg(pal.steel),
        ),
    ];
    let modal = Paragraph::new(lines).block(theme::thick_block(" CONFIRM EXIT ", pal.crimson));
    frame.render_widget(modal, popup);
}

/// Renders a headless UI snapshot into a plain text buffer of exact `width` x `height`.
pub fn render_snapshot(model: &UiModel, width: u16, height: u16) -> Result<String, String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height))
        .map_err(|e| format!("snapshot terminal: {e}"))?;
    terminal
        .draw(|frame| draw_ui(frame, model))
        .map_err(|e| format!("snapshot draw: {e}"))?;
    let buf = terminal.backend().buffer();
    let lines: Vec<String> = (0..height)
        .map(|y| {
            let mut row = String::with_capacity(width as usize);
            for x in 0..width {
                row.push_str(buf[(x, y)].symbol());
            }
            row.trim_end().to_string()
        })
        .collect();
    Ok(lines.join("\n"))
}

/// Runs the interactive 60 FPS terminal loop until the user quits.
pub async fn run_tui(
    mut model: UiModel,
    mut bridge: LoadoutBridge,
    memory: Arc<MemoryStore>,
    mut ctx_engine: ContextEngine,
) -> Result<(), String> {
    let _guard = TerminalGuard::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))
        .map_err(|e| format!("terminal init: {e}"))?;
    crate::provider::set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
    evolve_ctrl::refresh_evolve_state(&mut model, &memory);
    let (bg_tx, mut bg_rx) = mpsc::channel::<RuntimeBgEvent>(1024);
    let mut rt = RuntimeState {
        bg_tx: bg_tx.clone(),
        workspace: bridge.target_dir().to_path_buf(),
        kit_root: bridge.kit_root().to_path_buf(),
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    if model.catalog.skills.is_empty()
        && model.catalog.mcp.is_empty()
        && model.catalog.acp.is_empty()
    {
        model.catalog = crate::skill_hub::load_catalog_cached(&rt.kit_root);
    }
    spawn_live_model_sync(model.config.clone(), bg_tx.clone());
    model.code_index_loading = true;
    spawn_code_index(rt.workspace.clone(), Arc::clone(&memory), bg_tx.clone());
    if model.screen == ActiveScreen::Council && !model.council_task.trim().is_empty() {
        let task = model.council_task.clone();
        controller::launch_council(&mut model, &ctx_engine, task, &bg_tx);
    }
    let mut modal_tick = Instant::now();
    let mut evolve_anim_tick = Instant::now();
    let mut anim_clock = Instant::now();
    let mut stream_started: Option<Instant> = None;
    loop {
        while let Ok(ev) = bg_rx.try_recv() {
            handle_bg_event(&mut model, &memory, &mut ctx_engine, &mut rt, ev);
        }
        if anim_clock.elapsed() >= Duration::from_millis(80) {
            model.anim_tick = model.anim_tick.wrapping_add(1);
            anim_clock = Instant::now();
        }
        if model.streaming || model.shell_running || model.evolve_running || model.swarm_running {
            let started = stream_started.get_or_insert_with(Instant::now);
            model.stream_elapsed_tenths = (started.elapsed().as_millis() / 100) as u64;
        } else {
            stream_started = None;
        }
        if let Some(modal) = model.apply_modal.as_mut() {
            if modal.stage < 3 && modal_tick.elapsed() >= Duration::from_millis(150) {
                modal.stage += 1;
                modal_tick = Instant::now();
            }
        } else {
            modal_tick = Instant::now();
        }
        if let Some(anim) = model.evolve_anim.as_mut() {
            if evolve_anim_tick.elapsed() >= Duration::from_millis(110) {
                evolve_anim_tick = Instant::now();
                if anim.stage < 3 {
                    anim.stage += 1;
                } else if anim.error.is_none() {
                    anim.hold_ticks = anim.hold_ticks.saturating_add(1);
                    if anim.hold_ticks >= 5 {
                        model.evolve_anim = None;
                    }
                }
            }
        } else {
            evolve_anim_tick = Instant::now();
        }
        let _ = model.tick_smooth_scroll();
        terminal
            .draw(|frame| draw_ui(frame, &model))
            .map_err(|e| format!("terminal draw: {e}"))?;
        let poll_wait = if model.is_smooth_scrolling() {
            Duration::from_millis(8)
        } else {
            Duration::from_millis(16)
        };
        if event::poll(poll_wait).map_err(|e| format!("event poll: {e}"))? {
            let mut drained = 0usize;
            loop {
                let mut auth_handled = false;
                match event::read().map_err(|e| format!("event read: {e}"))? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => {
                        let was_modal = model.apply_modal.is_some();
                        let was_evolve_anim = model.evolve_anim.is_some();
                        if controller::handle_key_event(
                            &mut model,
                            &mut bridge,
                            &memory,
                            &mut ctx_engine,
                            &mut rt,
                            key,
                        ) {
                            controller::persist_all_sessions(&model, &ctx_engine, &memory);
                            return Ok(());
                        }
                        if let Some(auth) = model.pending_terminal_auth.take() {
                            let res = run_suspended_terminal_auth(&auth);
                            let _ = terminal.clear();
                            model.providers = crate::provider::discover_providers(&model.config);
                            spawn_live_model_sync(model.config.clone(), rt.bg_tx.clone());
                            model.status_msg = match res {
                                Ok(0) => format!("AUTH COMPLETE: {}", auth.provider_id),
                                Ok(code) => {
                                    format!("AUTH EXITED ({}) WITH CODE {code}", auth.provider_id)
                                }
                                Err(e) => format!("AUTH ERROR ({}): {e}", auth.provider_id),
                            };
                            auth_handled = true;
                        }
                        if !was_modal && model.apply_modal.is_some() {
                            modal_tick = Instant::now();
                        }
                        if !was_evolve_anim && model.evolve_anim.is_some() {
                            evolve_anim_tick = Instant::now();
                        }
                    }
                    Event::Mouse(mouse) => {
                        controller::handle_mouse_event(&mut model, mouse);
                        controller::drain_pending_screen_switch(&mut model, &bridge, &memory);
                        controller::drain_pending_session_action(
                            &mut model,
                            &mut ctx_engine,
                            &mut rt,
                        );
                    }
                    Event::Paste(pasted) => controller::handle_paste_event(&mut model, &pasted),
                    _ => {}
                }
                if auth_handled {
                    break;
                }
                drained += 1;
                if drained >= 64
                    || !event::poll(Duration::ZERO).map_err(|e| format!("event poll: {e}"))?
                {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use std::path::Path;

    #[test]
    fn snapshot_renders_forge_chrome_and_core_groups() {
        let _lang_lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::set_active_lang(crate::i18n::DEFAULT_LANG_ID);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root");
        let bridge = LoadoutBridge::new(root.clone(), root);
        let state = bridge.fetch_state(None, None).expect("fetch bridge state");
        for screen in [ActiveScreen::Settings, ActiveScreen::ExpHarness] {
            let model = UiModel::new(
                screen,
                AppConfig::default_with_presets(),
                Vec::new(),
                state.clone(),
            );
            let snap = render_snapshot(&model, 104, 28).expect("render snapshot");
            for needle in [
                "M-AGI // LOADOUT",
                "CONTEXT:",
                "CODE",
                "ROLES",
                "TEXT",
                "┗━",
            ] {
                assert!(
                    snap.contains(needle),
                    "missing {needle} in {screen:?} snapshot:\n{snap}"
                );
            }
        }
    }

    #[test]
    fn snapshot_renders_settings_models_role_list_and_picker() {
        let _lang_lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::set_active_lang(crate::i18n::DEFAULT_LANG_ID);
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root");
        let bridge = LoadoutBridge::new(root.clone(), root);
        let state = bridge.fetch_state(None, None).expect("fetch bridge state");
        let mut cfg = AppConfig::default_with_presets();
        cfg.set_role_spec(crate::config::OrchestrationRole::Developer, "codex@o3");
        let mut model = UiModel::new(ActiveScreen::Settings, cfg, Vec::new(), state);
        model.settings_tab = state::SettingsTab::Models;
        model.settings_role_cursor = 3;

        let list_snap = render_snapshot(&model, 112, 30).expect("render role list");
        for needle in [
            "[4:MODELS]",
            "HEAD",
            "DEVELOPER",
            "(= HEAD)",
            "codex",
            "MELCHIOR-1",
            "ROLE INSPECTOR",
        ] {
            assert!(
                list_snap.contains(needle),
                "missing {needle} in role list snapshot:\n{list_snap}"
            );
        }

        model.models_assign_role = Some(crate::config::OrchestrationRole::Developer);
        let picker_snap = render_snapshot(&model, 112, 30).expect("render picker");
        for needle in [
            "SELECT MODEL FOR DEVELOPER",
            "FOLDERS",
            "MAGI COUNCIL ROUTING",
        ] {
            assert!(
                picker_snap.contains(needle),
                "missing {needle} in picker snapshot:\n{picker_snap}"
            );
        }
    }

    #[test]
    fn thinking_tokens_stream_wires_live_counter_and_chat_thoughts() {
        let _lang_lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::set_active_lang(crate::i18n::DEFAULT_LANG_ID);
        let ws = std::env::temp_dir().join(format!("m_agi_think_tok_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&ws);
        std::fs::create_dir_all(&ws).expect("create temp ws");
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root");
        let bridge = LoadoutBridge::new(root.clone(), root.clone());
        let state = bridge.fetch_state(None, None).expect("fetch bridge state");
        let mut model = UiModel::new(
            ActiveScreen::Chat,
            AppConfig::default_with_presets(),
            Vec::new(),
            state,
        );
        let memory = MemoryStore::open_for_workspace(&ws).expect("open memory");
        let mut ctx = ContextEngine::new(
            "think-test",
            crate::knowledge::KnowledgeSnapshot {
                immutable_prefix: String::new(),
                prefix_tokens: 0,
                loaded_sources: Vec::new(),
            },
        );
        let (bg_tx, _bg_rx) = mpsc::channel(8);
        let mut rt = RuntimeState {
            bg_tx,
            workspace: ws.clone(),
            kit_root: root,
            evolve_cancel: Arc::new(AtomicBool::new(false)),
            turn_seq: 7,
            chat_abort: None,
            accum: TurnAccum {
                chat_log_idx: Some(0),
                ..TurnAccum::default()
            },
        };
        model
            .chat_log
            .push(("agy".into(), String::new(), NEON_GREEN));
        model.streaming = true;

        handle_active_chat_stream(
            &mut model,
            &memory,
            &mut ctx,
            &mut rt,
            7,
            StreamEvent::ThinkingTokens(42),
        );
        assert_eq!(model.live_thinking_tokens, 42);
        assert_eq!(rt.accum.thinking_tokens, 42);

        handle_active_chat_stream(&mut model, &memory, &mut ctx, &mut rt, 7, StreamEvent::Done);
        assert_eq!(model.live_thinking_tokens, 0);
        let recorded = model.chat_thoughts.get(&0).expect("chat_thoughts entry");
        assert!(recorded.contains("42 thinking tok"));
        assert!(recorded.contains("Hidden by provider:"));

        let _ = std::fs::remove_dir_all(&ws);
    }
}

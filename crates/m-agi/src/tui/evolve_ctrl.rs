//! Keyboard and slash-command handlers for `5:EVOLVE` (`F5` / `/evolve`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc;

use crate::config::OrchestrationRole;
use crate::context::ContextEngine;
use crate::evolve::{
    apply_evolved_fix, build_fix_card, delete_generation, edit_generation,
    reject_pending_generation, reverse_evolved_fix, run_evolution_loop,
    switch_or_approve_generation, EvolveRequest, MAX_EVOLVE_CYCLES,
};
use crate::memory::MemoryStore;

use super::state::{
    ActiveScreen, EvolveAnimModal, EvolveConfirmModal, EvolveFixAction, EvolveFolder,
    EvolveInputMode, NavFocus, UiModel,
};
use super::theme::{AMBER, CRIMSON, CYAN, NEON_GREEN};
use super::{RuntimeBgEvent, RuntimeState};

/// Reloads `evolve_enabled`, `evolve_pending_signals`, `evolve_generations`, and `evolve_failures` from SQLite.
pub fn refresh_evolve_state(model: &mut UiModel, memory: &MemoryStore) {
    model.evolve_enabled = memory.is_evolution_enabled();
    model.evolve_pending_signals = memory.pending_signal_count();
    model.evolve_generations = memory.list_generations().unwrap_or_default();
    model.evolve_failures = memory.recent_failure_signals(8).unwrap_or_default();
    if model.evolve_drilled.is_some() {
        model
            .evolve_pinned_ids
            .retain(|id| model.evolve_generations.iter().any(|g| g.id == *id));
        let max = model.visible_evolve_generations().len().saturating_sub(1);
        model.evolve_cursor = model.evolve_cursor.min(max);
    } else {
        model.evolve_folder_cursor = model.evolve_folder_cursor.min(EvolveFolder::ALL.len() - 1);
    }
}

/// Toggles or sets the persistent workspace master switch for recursive self-improvement.
pub fn toggle_evolution(model: &mut UiModel, memory: &MemoryStore, force: Option<bool>) {
    let next = force.unwrap_or(!model.evolve_enabled);
    match memory.set_evolution_enabled(next) {
        Ok(()) => {
            model.evolve_enabled = next;
            let txt = if next {
                crate::i18n::tr(
                    "Self-evolution ENABLED (EVOLUTION: ON)",
                    "Самосовершенствование ВКЛЮЧЕНО (EVOLUTION: ON)",
                )
            } else {
                crate::i18n::tr(
                    "Self-evolution DISABLED (EVOLUTION: OFF — generations preserved, overlay paused)",
                    "Самосовершенствование ВЫКЛЮЧЕНО (EVOLUTION: OFF — поколения сохранены, оверлей на паузе)",
                )
            };
            model.evolve_phase = txt.into();
            model.status_msg = if next {
                "EVOLUTION: ON".into()
            } else {
                "EVOLUTION: OFF".into()
            };
            model.chat_log.push((
                "EVOLVE".into(),
                txt.into(),
                if next { NEON_GREEN } else { AMBER },
            ));
        }
        Err(e) => {
            model.status_msg = format!("TOGGLE ERROR: {e}");
        }
    }
}

fn default_evolve_goal() -> String {
    crate::i18n::tr(
        "Autonomous improvement from session failure signals and bottlenecks",
        "Автономное улучшение по сигналам ошибок и узким местам сессии",
    )
    .into()
}

/// Parses optional leading cycle count `[1..5]` and goal text from user input.
pub fn parse_cycles_and_goal(raw: &str) -> (usize, String) {
    let tr = raw.trim();
    if tr.is_empty() {
        return (1, default_evolve_goal());
    }
    let mut parts = tr.splitn(2, char::is_whitespace);
    let first = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").trim();
    if let Ok(n) = first.parse::<usize>() {
        if (1..=MAX_EVOLVE_CYCLES).contains(&n) {
            let goal = if rest.is_empty() {
                default_evolve_goal()
            } else {
                rest.to_string()
            };
            return (n, goal);
        }
    }
    (1, tr.to_string())
}

/// Spawns the background recursive self-improvement loop and switches to `5:EVOLVE`.
pub fn launch_evolution(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &ContextEngine,
    rt: &mut RuntimeState,
    cycles: usize,
    goal: String,
    parent_id: Option<i64>,
) {
    refresh_evolve_state(model, memory);
    model.screen = ActiveScreen::Evolve;
    if !model.evolve_enabled {
        let msg = crate::i18n::tr(
            "Self-evolution is currently OFF. Press [Space] (or `/evolve on`) to enable.",
            "Самосовершенствование сейчас ВЫКЛЮЧЕНО. Нажмите [Space] (или `/evolve on`), чтобы включить.",
        );
        model.evolve_phase = msg.into();
        model.status_msg = "EVOLUTION IS OFF (PRESS SPACE)".into();
        model.chat_log.push(("EVOLVE".into(), msg.into(), CRIMSON));
        return;
    }
    if model.evolve_running || model.streaming {
        model.status_msg = "WAIT: CYCLE OR STREAM ALREADY ACTIVE".into();
        return;
    }
    let fb = model.config.providers.first().cloned();
    let resolve = |id: &str| {
        model
            .config
            .resolve_provider_spec(id)
            .or_else(|| fb.clone())
    };
    let (Some(proposer), Some(m), Some(b), Some(c)) = (
        resolve(&model.config.role_spec(OrchestrationRole::Head)),
        resolve(&model.config.role_spec(OrchestrationRole::Melchior)),
        resolve(&model.config.role_spec(OrchestrationRole::Balthasar)),
        resolve(&model.config.role_spec(OrchestrationRole::Casper)),
    ) else {
        model.status_msg = "NO PROVIDERS CONFIGURED".into();
        return;
    };
    let cancel = Arc::new(AtomicBool::new(false));
    rt.evolve_cancel = Arc::clone(&cancel);
    model.evolve_running = true;
    model.stream_elapsed_tenths = 0;
    let clamped = cycles.clamp(1, MAX_EVOLVE_CYCLES);
    model.evolve_phase = format!(
        "{} {clamped} {} · {goal}",
        crate::i18n::tr("START", "СТАРТ"),
        crate::i18n::tr("CYCLES", "ЦИКЛ.")
    );
    model.status_msg = format!("EVOLVE RUNNING ({clamped} CYCLES)");

    let req = EvolveRequest {
        workspace: rt.workspace.clone(),
        kit_root: rt.kit_root.clone(),
        memory: Arc::clone(memory),
        proposer,
        council_profiles: [m, b, c],
        sterile_knowledge: ctx.knowledge.immutable_prefix.clone(),
        goal,
        cycles: clamped,
        parent_id,
        cancel,
    };
    let bg = rt.bg_tx.clone();
    tokio::spawn(async move {
        let (tx, mut rx) = mpsc::channel(128);
        let bg_fwd = bg.clone();
        let fwd = tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                let _ = bg_fwd.send(RuntimeBgEvent::Evolve(ev)).await;
            }
        });
        if let Err(e) = run_evolution_loop(req, tx).await {
            let _ = bg
                .send(RuntimeBgEvent::Evolve(crate::EvolveEvent::Error(e)))
                .await;
        }
        let _ = fwd.await;
    });
}

fn parse_id_and_rest(arg: &str) -> Result<(i64, &str), String> {
    let tr = arg.trim();
    let mut parts = tr.splitn(2, char::is_whitespace);
    let raw_id = parts.next().unwrap_or("").trim_start_matches('#');
    let id = raw_id.parse::<i64>().map_err(|_| {
        format!(
            "{} '{raw_id}')",
            crate::i18n::tr(
                "expected numeric generation ID (got",
                "ожидался числовой ID поколения (получено"
            )
        )
    })?;
    Ok((id, parts.next().unwrap_or("").trim()))
}

/// Handles `/evolve ...` slash commands from `1:CHAT`.
pub fn handle_evolve_slash(
    prompt: &str,
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &ContextEngine,
    rt: &mut RuntimeState,
) {
    let rest = prompt.strip_prefix("/evolve").unwrap_or("").trim();
    if rest.is_empty() {
        model.exit_evolve_folder();
        refresh_evolve_state(model, memory);
        model.screen = ActiveScreen::Evolve;
        return;
    }
    if matches!(rest, "on" | "enable") {
        toggle_evolution(model, memory, Some(true));
        return;
    }
    if matches!(rest, "off" | "disable") {
        toggle_evolution(model, memory, Some(false));
        return;
    }
    if matches!(rest, "stop" | "abort") {
        rt.evolve_cancel.store(true, Ordering::Relaxed);
        model.evolve_running = false;
        model.status_msg = "EVOLVE ABORTED".into();
        return;
    }
    if let Some(arg) = rest.strip_prefix("accept ") {
        apply_gen_op(model, memory, rt, arg, "accept");
        return;
    }
    if let Some(arg) = rest.strip_prefix("reverse ") {
        apply_gen_op(model, memory, rt, arg, "reverse");
        return;
    }
    if let Some(arg) = rest.strip_prefix("reject ") {
        apply_gen_op(model, memory, rt, arg, "reject");
        return;
    }
    if let Some(arg) = rest.strip_prefix("switch ") {
        apply_gen_op(model, memory, rt, arg, "switch");
        return;
    }
    if let Some(arg) = rest.strip_prefix("rollback ") {
        apply_gen_op(model, memory, rt, arg, "rollback");
        return;
    }
    if let Some(arg) = rest.strip_prefix("delete ") {
        apply_gen_op(model, memory, rt, arg, "delete");
        return;
    }
    if let Some(arg) = rest.strip_prefix("edit ") {
        match parse_id_and_rest(arg) {
            Ok((id, body)) if !body.is_empty() => {
                let title = memory
                    .get_generation(id)
                    .ok()
                    .flatten()
                    .map_or_else(|| format!("GEN #{id:02}"), |g| g.title);
                report_gen_res(
                    model,
                    memory,
                    edit_generation(&rt.workspace, &rt.kit_root, memory, id, &title, body).map(
                        |g| {
                            format!(
                                "GEN #{:02} {} -> {}",
                                g.id,
                                crate::i18n::tr("updated", "обновлён"),
                                g.status.badge()
                            )
                        },
                    ),
                );
            }
            _ => model.chat_log.push((
                "EVOLVE".into(),
                crate::i18n::tr(
                    "Usage: `/evolve edit <id> <new text>`",
                    "Формат: `/evolve edit <id> <новый текст>`",
                )
                .into(),
                AMBER,
            )),
        }
        return;
    }
    if let Some(arg) = rest.strip_prefix("fork ") {
        match parse_id_and_rest(arg) {
            Ok((id, goal)) => {
                let g = if goal.is_empty() {
                    format!(
                        "{} GEN #{id:02}",
                        crate::i18n::tr("Improve and evolve", "Улучшить и развить")
                    )
                } else {
                    goal.to_string()
                };
                launch_evolution(model, memory, ctx, rt, 1, g, Some(id));
            }
            Err(e) => model.chat_log.push(("EVOLVE".into(), e, CRIMSON)),
        }
        return;
    }
    let (cycles, goal) = parse_cycles_and_goal(rest);
    launch_evolution(model, memory, ctx, rt, cycles, goal, None);
}

fn apply_gen_op(model: &mut UiModel, memory: &MemoryStore, rt: &RuntimeState, arg: &str, op: &str) {
    let res = parse_id_and_rest(arg).and_then(|(id, _)| match op {
        "accept" => apply_evolved_fix(&rt.workspace, &rt.kit_root, memory, id).map(|g| {
            format!(
                "GEN #{:02} {} -> {}",
                g.id,
                crate::i18n::tr("accepted", "принят"),
                g.status.badge()
            )
        }),
        "reject" => reject_pending_generation(memory, id).map(|g| {
            format!(
                "GEN #{:02} {} -> {}",
                g.id,
                crate::i18n::tr("rejected", "отклонён"),
                g.status.badge()
            )
        }),
        "switch" => switch_or_approve_generation(&rt.workspace, &rt.kit_root, memory, id)
            .map(|g| format!("GEN #{:02} -> {}", g.id, g.status.badge())),
        "reverse" | "rollback" => reverse_evolved_fix(&rt.workspace, memory, id).map(|g| {
            format!(
                "GEN #{:02} {} -> {}",
                g.id,
                crate::i18n::tr("reversed", "откачен"),
                g.status.badge()
            )
        }),
        _ => delete_generation(&rt.workspace, memory, id).map(|()| {
            format!(
                "GEN #{id:02} {}",
                crate::i18n::tr("deleted from archive", "удалён из архива")
            )
        }),
    });
    report_gen_res(model, memory, res);
}

fn report_gen_res(model: &mut UiModel, memory: &MemoryStore, res: Result<String, String>) {
    refresh_evolve_state(model, memory);
    match res {
        Ok(msg) => {
            model.evolve_phase = msg.clone();
            model.status_msg = msg.clone();
            model.chat_log.push(("EVOLVE".into(), msg, CYAN));
        }
        Err(e) => {
            model.evolve_phase = format!("{}: {e}", crate::i18n::tr("ERROR", "ОШИБКА"));
            model.status_msg = format!("ERROR: {e}");
            model.chat_log.push(("EVOLVE".into(), e, CRIMSON));
        }
    }
}

/// Handles keyboard events on `ActiveScreen::Evolve` (`F5`).
pub fn handle_evolve_key(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &ContextEngine,
    rt: &mut RuntimeState,
    key: KeyEvent,
) -> bool {
    if let Some(anim) = model.evolve_anim.as_ref() {
        if matches!(key.code, KeyCode::Enter | KeyCode::Esc | KeyCode::Char(' ')) {
            model.evolve_anim = None;
            return false;
        }
        if anim.stage >= 3 && anim.error.is_none() {
            model.evolve_anim = None;
        } else {
            return false;
        }
    }

    if let Some(confirm) = model.evolve_confirm.take() {
        handle_confirm_key(model, memory, rt, confirm, key);
        return false;
    }

    if let Some(mode) = model.evolve_input.take() {
        handle_input_key(model, memory, ctx, rt, mode, key);
        return false;
    }

    if model.evolve_drilled.is_none() {
        handle_folder_root_key(model, memory, ctx, rt, key)
    } else {
        handle_folder_items_key(model, memory, ctx, rt, key)
    }
}

fn handle_confirm_key(
    model: &mut UiModel,
    memory: &MemoryStore,
    rt: &RuntimeState,
    mut confirm: EvolveConfirmModal,
    key: KeyEvent,
) {
    match key.code {
        KeyCode::Left
        | KeyCode::Right
        | KeyCode::Tab
        | KeyCode::BackTab
        | KeyCode::Char('h' | 'l') => {
            confirm.choice_yes = !confirm.choice_yes;
            model.evolve_confirm = Some(confirm);
        }
        KeyCode::Esc | KeyCode::Char('n' | 'N' | 'т' | 'Т') => {
            model.status_msg = "CANCELLED".into();
        }
        KeyCode::Char('y' | 'Y' | 'д' | 'Д') => {
            execute_confirm_action(model, memory, rt, confirm);
        }
        KeyCode::Enter => {
            if confirm.choice_yes {
                execute_confirm_action(model, memory, rt, confirm);
            } else {
                model.status_msg = "CANCELLED".into();
            }
        }
        _ => {
            model.evolve_confirm = Some(confirm);
        }
    }
}

fn execute_confirm_action(
    model: &mut UiModel,
    memory: &MemoryStore,
    rt: &RuntimeState,
    confirm: EvolveConfirmModal,
) {
    let res = match confirm.action {
        EvolveFixAction::Apply => {
            apply_evolved_fix(&rt.workspace, &rt.kit_root, memory, confirm.gen_id)
        }
        EvolveFixAction::Reverse => reverse_evolved_fix(&rt.workspace, memory, confirm.gen_id),
    };
    refresh_evolve_state(model, memory);
    match res {
        Ok(_) => {
            let (status, color) = match confirm.action {
                EvolveFixAction::Apply => ("APPLIED // DONE", NEON_GREEN),
                EvolveFixAction::Reverse => ("REVERSED // DONE", CRIMSON),
            };
            let log_msg = format!("{status}: {}", confirm.short_title);
            model.evolve_phase = log_msg.clone();
            model.status_msg = status.into();
            model.chat_log.push(("EVOLVE".into(), log_msg, color));
            model.evolve_anim = Some(EvolveAnimModal {
                action: confirm.action,
                short_title: confirm.short_title,
                stage: 1,
                hold_ticks: 0,
                error: None,
            });
        }
        Err(e) => {
            model.evolve_phase = format!("{}: {e}", crate::i18n::tr("ERROR", "ОШИБКА"));
            model.status_msg = format!("ERROR: {e}");
            model.chat_log.push(("EVOLVE".into(), e.clone(), CRIMSON));
            model.evolve_anim = Some(EvolveAnimModal {
                action: confirm.action,
                short_title: confirm.short_title,
                stage: 3,
                hold_ticks: 0,
                error: Some(e),
            });
        }
    }
}

fn handle_input_key(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &ContextEngine,
    rt: &mut RuntimeState,
    mut mode: EvolveInputMode,
    key: KeyEvent,
) {
    match key.code {
        KeyCode::Esc => model.status_msg = "CANCELLED".into(),
        KeyCode::Backspace => {
            match &mut mode {
                EvolveInputMode::EditPayload { buffer, .. }
                | EvolveInputMode::RunGoal { buffer }
                | EvolveInputMode::ForkChild { buffer, .. } => {
                    buffer.pop();
                }
            }
            model.evolve_input = Some(mode);
        }
        KeyCode::Enter => match mode {
            EvolveInputMode::EditPayload { gen_id, buffer } => {
                let title = memory
                    .get_generation(gen_id)
                    .ok()
                    .flatten()
                    .map_or_else(|| format!("GEN #{gen_id:02}"), |g| g.title);
                let res =
                    edit_generation(&rt.workspace, &rt.kit_root, memory, gen_id, &title, &buffer)
                        .map(|g| {
                            format!(
                                "GEN #{:02} {} -> {}",
                                g.id,
                                crate::i18n::tr("edited", "изменён"),
                                g.status.badge()
                            )
                        });
                report_gen_res(model, memory, res);
            }
            EvolveInputMode::RunGoal { buffer } => {
                let (cycles, goal) = parse_cycles_and_goal(&buffer);
                launch_evolution(model, memory, ctx, rt, cycles, goal, None);
            }
            EvolveInputMode::ForkChild { parent_id, buffer } => {
                let goal = if buffer.trim().is_empty() {
                    format!(
                        "{} GEN #{parent_id:02}",
                        crate::i18n::tr("Improve and evolve", "Улучшить и развить")
                    )
                } else {
                    buffer.trim().to_string()
                };
                launch_evolution(model, memory, ctx, rt, 1, goal, Some(parent_id));
            }
        },
        KeyCode::Char(c)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            match &mut mode {
                EvolveInputMode::EditPayload { buffer, .. }
                | EvolveInputMode::RunGoal { buffer }
                | EvolveInputMode::ForkChild { buffer, .. } => buffer.push(c),
            }
            model.evolve_input = Some(mode);
        }
        _ => model.evolve_input = Some(mode),
    }
}

fn stop_running_evolution(model: &mut UiModel, rt: &RuntimeState) {
    rt.evolve_cancel.store(true, Ordering::Relaxed);
    model.evolve_running = false;
    model.evolve_phase = crate::i18n::tr(
        "Cycle stopped by user (Esc)",
        "Цикл остановлен пользователем (Esc)",
    )
    .into();
    model.status_msg = "EVOLVE STOPPED".into();
}

fn handle_folder_root_key(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &ContextEngine,
    rt: &mut RuntimeState,
    key: KeyEvent,
) -> bool {
    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Esc => {
            if model.evolve_running {
                stop_running_evolution(model, rt);
            } else {
                model.exit_evolve_folder();
                model.screen = ActiveScreen::Chat;
            }
        }
        KeyCode::Char(' ') | KeyCode::Char('t') => toggle_evolution(model, memory, None),
        KeyCode::Up => {
            if model.evolve_folder_cursor == 0 {
                model.nav_focus = NavFocus::TopTabs;
            } else {
                model.evolve_folder_cursor -= 1;
                model.evolve_scroll = 0;
            }
        }
        KeyCode::Char('k') => {
            model.evolve_folder_cursor = model.evolve_folder_cursor.saturating_sub(1);
            model.evolve_scroll = 0;
        }
        KeyCode::Down | KeyCode::Char('j') => {
            model.evolve_folder_cursor =
                (model.evolve_folder_cursor + 1).min(EvolveFolder::ALL.len() - 1);
            model.evolve_scroll = 0;
        }
        KeyCode::Char('1') => model.enter_evolve_folder(EvolveFolder::Accepted),
        KeyCode::Char('2') => model.enter_evolve_folder(EvolveFolder::Reversed),
        KeyCode::Char('3') => model.enter_evolve_folder(EvolveFolder::Awaiting),
        KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
            let f = EvolveFolder::ALL[model.evolve_folder_cursor.min(2)];
            model.enter_evolve_folder(f);
        }
        KeyCode::PageUp => model.evolve_scroll = model.evolve_scroll.saturating_sub(6),
        KeyCode::PageDown => model.evolve_scroll = model.evolve_scroll.saturating_add(6),
        KeyCode::Char('n' | 'N') => {
            let (_, goal) = parse_cycles_and_goal("");
            launch_evolution(model, memory, ctx, rt, 1, goal, None);
        }
        KeyCode::Char('g' | 'G') => {
            model.evolve_input = Some(EvolveInputMode::RunGoal {
                buffer: String::new(),
            });
        }
        _ => {}
    }
    false
}

fn handle_folder_items_key(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    ctx: &ContextEngine,
    rt: &mut RuntimeState,
    key: KeyEvent,
) -> bool {
    let sel_gen = model
        .visible_evolve_generations()
        .get(model.evolve_cursor)
        .copied()
        .cloned();
    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Esc | KeyCode::Backspace | KeyCode::Left | KeyCode::Char('h') => {
            if key.code == KeyCode::Esc && model.evolve_running {
                stop_running_evolution(model, rt);
            } else {
                model.exit_evolve_folder();
            }
        }
        KeyCode::Char(' ') | KeyCode::Char('t') => toggle_evolution(model, memory, None),
        KeyCode::Up | KeyCode::Char('k') => {
            model.evolve_cursor = model.evolve_cursor.saturating_sub(1);
            model.evolve_scroll = 0;
        }
        KeyCode::Down | KeyCode::Char('j') => {
            let max = model.visible_evolve_generations().len().saturating_sub(1);
            model.evolve_cursor = (model.evolve_cursor + 1).min(max);
            model.evolve_scroll = 0;
        }
        KeyCode::PageUp => model.evolve_scroll = model.evolve_scroll.saturating_sub(6),
        KeyCode::PageDown => model.evolve_scroll = model.evolve_scroll.saturating_add(6),
        KeyCode::Enter => {
            if let Some(g) = sel_gen {
                model.evolve_confirm = Some(EvolveConfirmModal {
                    action: EvolveFixAction::Apply,
                    gen_id: g.id,
                    short_title: build_fix_card(&g).short_title,
                    choice_yes: true,
                });
            }
        }
        KeyCode::Char('r' | 'R' | 'к' | 'К') => {
            if let Some(g) = sel_gen {
                model.evolve_confirm = Some(EvolveConfirmModal {
                    action: EvolveFixAction::Reverse,
                    gen_id: g.id,
                    short_title: build_fix_card(&g).short_title,
                    choice_yes: true,
                });
            }
        }
        KeyCode::Char('e' | 'E') => {
            if let Some(g) = sel_gen {
                let flat = if g.kind == crate::MutationKind::Lesson {
                    g.payload.clone()
                } else {
                    g.payload.lines().collect::<Vec<_>>().join("\n")
                };
                model.evolve_input = Some(EvolveInputMode::EditPayload {
                    gen_id: g.id,
                    buffer: flat,
                });
            }
        }
        KeyCode::Char('f' | 'F') => {
            if let Some(g) = sel_gen {
                model.evolve_input = Some(EvolveInputMode::ForkChild {
                    parent_id: g.id,
                    buffer: String::new(),
                });
            }
        }
        KeyCode::Char('d') | KeyCode::Delete => {
            if let Some(g) = sel_gen {
                let res = delete_generation(&rt.workspace, memory, g.id)
                    .map(|()| format!("GEN #{:02} {}", g.id, crate::i18n::tr("deleted", "удалён")));
                model.evolve_pinned_ids.retain(|&id| id != g.id);
                report_gen_res(model, memory, res);
            }
        }
        KeyCode::Char('n' | 'N') => {
            let (_, goal) = parse_cycles_and_goal("");
            launch_evolution(model, memory, ctx, rt, 1, goal, None);
        }
        KeyCode::Char('g' | 'G') => {
            model.evolve_input = Some(EvolveInputMode::RunGoal {
                buffer: String::new(),
            });
        }
        _ => {}
    }
    false
}

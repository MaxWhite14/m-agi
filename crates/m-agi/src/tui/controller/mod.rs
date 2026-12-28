//! TUI key event handlers, slash commands, Loadout Forge actions, and MAGI dispatch.

mod chat;
mod models;
mod sessions;
mod settings;

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::sync::mpsc;

use crate::context::ContextEngine;
use crate::council;
use crate::loadout_bridge::LoadoutBridge;
use crate::memory::MemoryStore;
use crate::{MagiNodeRole, NodeDecision, SubagentStatus, SubagentTrace};

use super::shortcuts::MatchOutcome;
use super::state::{ActiveScreen, ExpHarnessTab, NavFocus, SettingsTab, UiModel};
use super::theme::CRIMSON;
use super::{RuntimeBgEvent, RuntimeState};

pub(crate) use chat::launch_prepared_chat_stream;
pub(crate) use chat::spawn_chat_stream;
pub use chat::{handle_mouse_event, handle_paste_event};
pub use sessions::{
    close_active_session, create_new_session, deliver_completed_peer_reply,
    dispatch_message_to_peer_session, drain_pending_session_action, format_open_sessions_summary,
    parse_session_ref, persist_active_session, persist_all_sessions,
    restore_chat_session_into_active, restore_latest_chat_session,
    share_last_reply_to_peer_session, switch_or_create_session, MAX_SESSION_HOPS,
};
pub use settings::{
    apply_current_project_settings, apply_harness_to_target, open_path_picker, open_theme_picker,
    refresh_path_picker_dirs,
};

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
    model.ctx_value_modal = None;
    model.catalog_search = None;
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
    if let Some(choice_yes) = model.workflow_install_prompt {
        match key.code {
            KeyCode::Char('y' | 'Y' | 'д' | 'Д') => {
                model.workflow_install_prompt = None;
                settings::apply_current_project_settings(model, rt, memory);
            }
            KeyCode::Char('n' | 'N' | 'т' | 'Т') | KeyCode::Esc => {
                model.workflow_install_prompt = None;
                model.status_msg = "WORKFLOW INSTALL SKIPPED (F3 -> [a] to install later)".into();
            }
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Char('h' | 'l') => {
                model.workflow_install_prompt = Some(!choice_yes);
            }
            KeyCode::Enter => {
                model.workflow_install_prompt = None;
                if choice_yes {
                    settings::apply_current_project_settings(model, rt, memory);
                } else {
                    model.status_msg =
                        "WORKFLOW INSTALL SKIPPED (F3 -> [a] to install later)".into();
                }
            }
            _ => {}
        }
        return false;
    }
    if model.shell_confirm_modal.is_some() {
        chat::handle_shell_confirm_modal_key(model, rt, key);
        return false;
    }
    let recorder_open = model.screen == ActiveScreen::Settings && model.shortcut_recorder.is_some();
    if key.modifiers.contains(KeyModifiers::CONTROL) && !recorder_open {
        if matches!(key.code, KeyCode::Char('c' | 'C' | 'с' | 'С')) {
            let in_chat_modals = model.apply_modal.is_some()
                || model.theme_picker.is_some()
                || model.resume_picker.is_some()
                || model.shell_confirm_modal.is_some()
                || model.ctx_value_modal.is_some()
                || model.skill_builder.is_some()
                || model.workflow_install_prompt.is_some();
            if model.screen == ActiveScreen::Chat && !in_chat_modals {
                chat::copy_selection_or_last_reply(model);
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
        settings::handle_apply_modal_key(model, bridge, memory, rt, key);
        return false;
    }
    if model.theme_picker.is_some() {
        settings::handle_theme_picker_key(model, key);
        return false;
    }
    if model.resume_picker.is_some() {
        settings::handle_resume_picker_key(model, memory, ctx, key);
        return false;
    }
    if model.ctx_value_modal.is_some() {
        settings::handle_ctx_value_modal_key(model, key);
        return false;
    }
    if model.skill_builder.is_some() {
        settings::handle_skill_builder_modal_key(model, rt, key);
        return false;
    }
    if model.screen == ActiveScreen::Settings && model.shortcut_recorder.is_some() {
        settings::handle_shortcut_recorder_key(model, key);
        return false;
    }
    let in_non_chat_modal = (model.screen == ActiveScreen::Settings
        && (model.api_key_input.is_some()
            || model.base_url_input.is_some()
            || (model.settings_tab == SettingsTab::Catalog && model.catalog_search.is_some())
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
                chat::execute_chat_action(act, model, memory, ctx, rt);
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
            KeyCode::Char(c @ '1'..='6') if model.screen == ActiveScreen::Settings => {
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
        ActiveScreen::Chat => chat::handle_chat_key(model, memory, ctx, rt, key),
        ActiveScreen::Settings => settings::handle_settings_key(model, memory, rt, key),
        ActiveScreen::ExpHarness => settings::handle_exp_harness_key(model, bridge, memory, key),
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
    model.catalog_search = None;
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
    use super::super::state::ModelsNav;
    use super::super::TurnAccum;
    use super::*;
    use crate::config::{AppConfig, OrchestrationRole};
    use crate::knowledge::KnowledgeSnapshot;
    use crate::provider::discover_providers;
    use crate::ProviderCategory;
    use std::path::Path;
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
        let handled = chat::handle_slash("/auth", &mut model, &memory, &mut ctx, &mut rt);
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
            settings::settings_item_count(&model),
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
            settings::apply_settings_tab_action(&mut model, &_memory, &rt, KeyCode::Right);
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

    #[test]
    fn ctx_value_modal_edits_presets_and_custom_numbers() {
        let _lang_lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::set_active_lang(crate::i18n::DEFAULT_LANG_ID);
        let (mut model, mut bridge, memory, mut ctx, mut rt) = test_fixture("ctx_modal");
        model.screen = ActiveScreen::Settings;
        model.settings_tab = SettingsTab::Ctx;
        model.settings_cursor = 2;

        // Enter on CTX row opens CtxValueModal.
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Enter)
        ));
        let modal = model.ctx_value_modal.as_ref().expect("ctx modal opened");
        let target_key = modal.key.clone();
        assert!(!modal.for_exp_harness);

        // Clear via Ctrl+U, enter invalid empty value -> stays open with error message.
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            ctrl_key(KeyCode::Char('u'))
        ));
        assert!(model
            .ctx_value_modal
            .as_ref()
            .expect("modal")
            .input
            .is_empty());
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Enter)
        ));
        assert!(model.ctx_value_modal.is_some());

        // Type custom digits and commit.
        for ch in ['1', '2', '3'] {
            assert!(!handle_key_event(
                &mut model,
                &mut bridge,
                &memory,
                &mut ctx,
                &mut rt,
                key(KeyCode::Char(ch))
            ));
        }
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Enter)
        ));
        assert!(model.ctx_value_modal.is_none());
        assert_eq!(
            model.bridge_state.loadout.context.get(&target_key),
            Some(&123)
        );

        // Re-open in ExpHarness Target tab and verify switch_screen clears it.
        model.screen = ActiveScreen::ExpHarness;
        model.exp_tab = ExpHarnessTab::Target;
        model.exp_cursor = 2;
        assert!(!handle_key_event(
            &mut model,
            &mut bridge,
            &memory,
            &mut ctx,
            &mut rt,
            key(KeyCode::Enter)
        ));
        assert!(model
            .ctx_value_modal
            .as_ref()
            .is_some_and(|m| m.for_exp_harness));
        switch_screen(&mut model, &bridge, &memory, ActiveScreen::Chat);
        assert!(model.ctx_value_modal.is_none());
    }
}

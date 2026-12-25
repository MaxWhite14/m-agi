//! Model picker, orchestration role assignment, live model sync, API key and Base URL modals.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::OrchestrationRole;
use crate::provider::discover_providers;
use crate::ProviderCategory;

use super::super::state::{
    ActiveScreen, ApiKeyInputModal, BaseUrlInputModal, ModelsNav, NavFocus, PendingTerminalAuth,
    SettingsTab, UiModel,
};
use super::super::theme::{CYAN, GOLD, NEON_GREEN};
use super::super::RuntimeState;

pub(super) fn models_picker_item_count(model: &UiModel) -> usize {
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
        ModelsNav::Folders => super::super::state::model_folder_defs().len(),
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

pub(super) fn open_session_model_picker(model: &mut UiModel) {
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

pub(super) fn open_head_model_picker(model: &mut UiModel) {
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
pub(super) fn trigger_live_model_sync(model: &mut UiModel, rt: &RuntimeState) {
    model.providers = discover_providers(&model.config);
    super::super::spawn_live_model_sync(model.config.clone(), rt.bg_tx.clone());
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
    super::settings::save_cfg(&model.config);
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

pub(super) fn handle_models_role_list_key(model: &mut UiModel, rt: &RuntimeState, key: KeyEvent) {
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
                super::settings::save_cfg(&model.config);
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

pub(super) fn handle_models_search_key(model: &mut UiModel, rt: &RuntimeState, key: KeyEvent) {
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
                if let Some(comp) =
                    super::super::state::compute_ghost_completion(&query, &hit.model)
                {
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

pub(super) fn handle_custom_model_key(model: &mut UiModel, key: KeyEvent) {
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
                if let Some(comp) = super::super::state::compute_ghost_completion(&buf_str, best) {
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
pub(super) fn handle_api_key_modal_key(model: &mut UiModel, rt: &RuntimeState, key: KeyEvent) {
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
                super::super::spawn_live_model_sync(model.config.clone(), rt.bg_tx.clone());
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
        super::chat::paste_from_os_clipboard(model);
        return;
    }
    if let Some(m) = model.api_key_input.as_mut() {
        apply_modal_text_key(&mut m.buffer, key);
    }
}

/// Handles keyboard input while the Base-URL editor modal is active in `4:MODELS`.
pub(super) fn handle_base_url_modal_key(model: &mut UiModel, rt: &RuntimeState, key: KeyEvent) {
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
            super::settings::save_cfg(&model.config);
            model.providers = discover_providers(&model.config);
            super::super::spawn_live_model_sync(model.config.clone(), rt.bg_tx.clone());
            model.status_msg = format!("BASE URL {} -> {}", m.provider_id, m.buffer.trim());
        } else {
            model.status_msg = "BASE URL CANNOT BE EMPTY".into();
        }
        return;
    }
    if is_paste_chord(key) {
        super::chat::paste_from_os_clipboard(model);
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

pub(super) fn handle_models_picker_key(
    model: &mut UiModel,
    rt: &RuntimeState,
    key: KeyEvent,
) -> bool {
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
            let defs = super::super::state::model_folder_defs();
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
                    let folder_idx = super::super::state::model_folder_defs()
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

//! Settings, Exp. Harness, Theme/Resume/Path/Apply/Ctx-value modals, and shortcut recorder.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{AppConfig, OrchestrationRole};
use crate::context::ContextEngine;
use crate::loadout_bridge::{BridgeState, LoadoutBridge};
use crate::memory::MemoryStore;
use crate::provider::set_idle_timeout_secs;

use super::super::shortcuts::{ChatAction, RecordStep, ShortcutRecorder};
use super::super::state::{
    ActiveScreen, ApplyModalState, ApplySource, CoreFolder, CtxValueModal, ExpHarnessTab, NavFocus,
    PathPickerState, ResumePickerState, SettingsTab, SkillBuilderModal, SkillBuilderStage, UiModel,
};
use super::super::theme::{CRIMSON, CYAN, GOLD, NEON_GREEN, STEEL};
use super::super::RuntimeState;

fn core_item_count(bs: &BridgeState, drilled: Option<CoreFolder>) -> usize {
    match drilled {
        None => super::super::forge_view::core_folders(bs).len(),
        Some(CoreFolder::CoreGroup(i)) => bs.core_groups.get(i).map_or(0, |g| g.skills.len()),
        Some(CoreFolder::Pack(pk)) => bs.packs.get(pk).map_or(0, |p| p.skills.len()),
        Some(CoreFolder::Rules) => bs.rule_defs.len(),
        Some(CoreFolder::Builds) => bs.presets.len(),
    }
}

pub(super) fn settings_item_count(model: &UiModel) -> usize {
    match model.settings_tab {
        SettingsTab::Core => core_item_count(&model.bridge_state, model.settings_drilled),
        SettingsTab::Ctx => 2 + model.bridge_state.context_defs.len(),
        SettingsTab::Shortcuts => ChatAction::all().len(),
        SettingsTab::Models => OrchestrationRole::ALL.len(),
        SettingsTab::Map => model.code_index.as_ref().map_or(0, |r| {
            r.audit.proposals.len()
                + r.files
                    .len()
                    .min(super::super::forge_view::MAP_MAX_VISIBLE_FILES)
        }),
        SettingsTab::Catalog => match model.catalog_drilled {
            None => crate::skill_hub::CatalogCategory::all().len(),
            Some(cat) => {
                let q = model.catalog_search.as_deref().unwrap_or("");
                model.catalog.items_for(cat, q).len()
            }
        },
    }
}

pub(super) fn exp_item_count(model: &UiModel) -> usize {
    match model.exp_tab {
        ExpHarnessTab::Core => core_item_count(&model.exp_state, model.exp_drilled),
        ExpHarnessTab::Target => 2 + model.exp_state.context_defs.len(),
        ExpHarnessTab::Show => 9,
    }
}

pub(super) fn save_cfg(cfg: &AppConfig) {
    if let Some(p) = AppConfig::default_config_path() {
        let _ = cfg.save_to_path(&p);
    }
}

pub(super) fn apply_ui_language(model: &mut UiModel, next: crate::i18n::UiLang) {
    model.config.language = next.code().to_string();
    crate::i18n::set_active_lang(&model.config.language);
    save_cfg(&model.config);
    model.status_msg = format!("LANGUAGE: {}", next.display_name());
}

/// Opens the interactive `/themes` selector modal with live `↑/↓` palette preview.
pub fn open_theme_picker(model: &mut UiModel) {
    let idx = super::super::theme::find_theme_index(&model.config.theme).unwrap_or(0);
    model.theme_picker = Some(super::super::theme::ThemePickerState {
        cursor: idx,
        previous_theme: model.config.theme.clone(),
    });
}

pub(super) fn handle_theme_picker_key(model: &mut UiModel, key: KeyEvent) {
    let Some(mut picker) = model.theme_picker.take() else {
        return;
    };
    let themes = super::super::theme::all_themes();
    match key.code {
        KeyCode::Esc => {
            let _ = super::super::theme::set_active_theme(&picker.previous_theme);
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
            let _ = super::super::theme::set_active_theme(picker.preview_id());
        }
        KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
            picker.cursor = (picker.cursor + 1) % themes.len();
            let _ = super::super::theme::set_active_theme(picker.preview_id());
        }
        KeyCode::Enter | KeyCode::Char(' ') => {
            let preset = &themes[picker.cursor.min(themes.len() - 1)];
            let _ = super::super::theme::set_active_theme(preset.id);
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

pub(super) fn push_no_saved_sessions(model: &mut UiModel) {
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

pub(super) fn record_resumed_session(model: &mut UiModel, title: &str) {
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

pub(super) fn push_resume_error(model: &mut UiModel, err: String) {
    model.status_msg = format!("RESUME ERROR: {err}");
    model.chat_log.push(("SYSTEM".into(), err, CRIMSON));
}

pub(super) fn open_resume_picker(model: &mut UiModel, memory: &MemoryStore) {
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

pub(super) fn handle_resume_picker_key(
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
                match super::sessions::restore_chat_session_into_active(model, ctx, memory, &sid) {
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

fn open_ctx_value_modal(model: &mut UiModel, ctx_idx: usize, for_exp_harness: bool) {
    let bs = if for_exp_harness {
        &model.exp_state
    } else {
        &model.bridge_state
    };
    let Some(def) = bs.context_defs.get(ctx_idx) else {
        return;
    };
    let cur = bs
        .loadout
        .context
        .get(&def.key)
        .copied()
        .unwrap_or(def.default);
    let cursor = if let Some(exact) = def.choices.iter().position(|&v| v == cur) {
        exact
    } else {
        let has_positive = def.choices.iter().any(|&v| v > 0);
        def.choices
            .iter()
            .enumerate()
            .filter(|&(i, &v)| !(cur > 0 && has_positive && v == 0 && i + 1 == def.choices.len()))
            .min_by_key(|&(_, &v)| (v as i128 - cur as i128).abs())
            .map(|(i, _)| i)
            .unwrap_or(0)
    };
    model.ctx_value_modal = Some(CtxValueModal {
        key: def.key.clone(),
        label: def.label.clone(),
        unit: def.unit.clone(),
        choices: def.choices.clone(),
        cursor,
        input: cur.to_string(),
        for_exp_harness,
    });
}

pub(super) fn handle_ctx_value_modal_key(model: &mut UiModel, key: KeyEvent) {
    if key.code == KeyCode::Esc {
        model.ctx_value_modal = None;
        model.status_msg = "CTX EDIT CANCELLED".into();
        return;
    }
    if key.code == KeyCode::Enter {
        let Some(modal) = model.ctx_value_modal.as_ref() else {
            return;
        };
        match modal.input.trim().parse::<usize>() {
            Ok(val) => {
                let key_name = modal.key.clone();
                let label = modal.label.clone();
                let unit = modal.unit.clone();
                let for_exp_harness = modal.for_exp_harness;
                if for_exp_harness {
                    model.exp_state.set_context_value(&key_name, val);
                } else {
                    model.bridge_state.set_context_value(&key_name, val);
                    if key_name == "m_agi_idle_timeout_secs" {
                        set_idle_timeout_secs(model.bridge_state.idle_timeout_secs());
                    }
                }
                model.ctx_value_modal = None;
                model.status_msg = format!("{label} -> {val} {unit}").trim().to_string();
            }
            Err(_) => {
                model.status_msg = crate::i18n::tr(
                    "Enter a valid non-negative integer",
                    "Введите корректное целое неотрицательное число",
                )
                .into();
            }
        }
        return;
    }
    let Some(modal) = model.ctx_value_modal.as_mut() else {
        return;
    };
    match (key.code, key.modifiers) {
        (KeyCode::Up | KeyCode::Char('k'), mods)
            if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            modal.cursor = modal.cursor.saturating_sub(1);
            if let Some(&v) = modal.choices.get(modal.cursor) {
                modal.input = v.to_string();
            }
        }
        (KeyCode::Down | KeyCode::Char('j'), mods)
            if !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            if !modal.choices.is_empty() {
                modal.cursor = (modal.cursor + 1).min(modal.choices.len() - 1);
                modal.input = modal.choices[modal.cursor].to_string();
            }
        }
        (KeyCode::Char(c), mods)
            if c.is_ascii_digit()
                && !mods.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            if modal.input.len() < 9 {
                modal.input.push(c);
                if let Ok(parsed) = modal.input.parse::<usize>() {
                    if let Some(pos) = modal.choices.iter().position(|&v| v == parsed) {
                        modal.cursor = pos;
                    }
                }
            }
        }
        (KeyCode::Backspace, _) => {
            modal.input.pop();
        }
        (KeyCode::Delete, _) => {
            modal.input.clear();
        }
        (KeyCode::Char('u' | 'U' | 'г' | 'Г'), mods) if mods.contains(KeyModifiers::CONTROL) => {
            modal.input.clear();
        }
        _ => {}
    }
}

pub(super) fn handle_apply_modal_key(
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
    let short_t = super::super::forge_view::shorten_path_display(&bs.target, 34);
    match rerun_bridge.apply_overwrite_conflicts(&bs) {
        Ok(r) => {
            let _ = crate::loadout_bridge::export_worker_routing(&target_dir, &model.config);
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
                    super::super::evolve_ctrl::refresh_evolve_state(model, memory);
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
    let _ = crate::loadout_bridge::export_worker_routing(bridge.target_dir(), &model.config);
    let short_t = super::super::forge_view::shorten_path_display(&bs.target, 34);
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
            super::super::evolve_ctrl::refresh_evolve_state(model, memory);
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
                super::super::forge_view::shorten_path_display(&model.target_path, 38)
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
            let folders = super::super::forge_view::core_folders(bs);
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
                let back_idx = super::super::forge_view::core_folders(bs)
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

pub(super) fn handle_shortcut_recorder_key(model: &mut UiModel, key: KeyEvent) {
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

pub(super) fn handle_settings_key(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    rt: &RuntimeState,
    key: KeyEvent,
) -> bool {
    if model.api_key_input.is_some() {
        super::models::handle_api_key_modal_key(model, rt, key);
        return false;
    }
    if model.base_url_input.is_some() {
        super::models::handle_base_url_modal_key(model, rt, key);
        return false;
    }
    if model.settings_tab == SettingsTab::Models && model.models_assign_role.is_some() {
        if model.models_search.is_some() {
            super::models::handle_models_search_key(model, rt, key);
            return false;
        }
        if model.custom_model_input.is_some() {
            super::models::handle_custom_model_key(model, key);
            return false;
        }
    }
    if model.settings_tab == SettingsTab::Catalog && model.catalog_search.is_some() {
        match key.code {
            KeyCode::Esc => {
                model.catalog_search = None;
                model.settings_cursor = 0;
            }
            KeyCode::Enter => {
                if let Some(cat) = model.catalog_drilled {
                    let q = model.catalog_search.as_deref().unwrap_or("");
                    if model.catalog.items_for(cat, q).is_empty() {
                        model.catalog_search = None;
                        model.settings_cursor = 0;
                    } else {
                        install_selected_catalog_item(model, rt, cat);
                    }
                } else {
                    model.catalog_search = None;
                    model.settings_cursor = 0;
                }
            }
            KeyCode::Up => {
                model.settings_cursor = model.settings_cursor.saturating_sub(1);
            }
            KeyCode::Down => {
                let n = settings_item_count(model);
                if n > 0 {
                    model.settings_cursor = (model.settings_cursor + 1).min(n - 1);
                }
            }
            KeyCode::Backspace => {
                if let Some(ref mut q) = model.catalog_search {
                    if q.is_empty() {
                        model.catalog_search = None;
                    } else {
                        q.pop();
                        model.settings_cursor = 0;
                    }
                }
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                if let Some(ref mut q) = model.catalog_search {
                    q.push(c);
                    model.settings_cursor = 0;
                }
            }
            _ => {}
        }
        return false;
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
            model.catalog_search = None;
            model.models_assign_role = None;
            model.models_assign_session = false;
            model.models_search = None;
            model.custom_model_input = None;
            model.api_key_input = None;
            model.base_url_input = None;
            if model.settings_tab == SettingsTab::Catalog {
                ensure_catalog_loaded(model, rt);
            }
        }
        KeyCode::Char(c @ '1'..='6') => {
            (
                model.settings_tab,
                model.settings_cursor,
                model.settings_drilled,
            ) = (SettingsTab::all()[(c as usize) - ('1' as usize)], 0, None);
            model.catalog_search = None;
            model.models_assign_role = None;
            model.models_assign_session = false;
            model.models_search = None;
            model.custom_model_input = None;
            model.api_key_input = None;
            model.base_url_input = None;
            if model.settings_tab == SettingsTab::Catalog {
                ensure_catalog_loaded(model, rt);
            }
        }
        _ if model.settings_tab == SettingsTab::Models => {
            if model.models_assign_role.is_some() {
                return super::models::handle_models_picker_key(model, rt, key);
            }
            if key.code == KeyCode::Char('a') {
                apply_current_project_settings(model, rt, memory);
            } else {
                super::models::handle_models_role_list_key(model, rt, key);
            }
        }
        KeyCode::Up => {
            let at_root = match model.settings_tab {
                SettingsTab::Catalog => model.catalog_drilled.is_none(),
                _ => model.settings_drilled.is_none(),
            };
            if model.settings_cursor == 0 && at_root {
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

fn ensure_catalog_loaded(model: &mut UiModel, rt: &RuntimeState) {
    if model.catalog.skills.is_empty()
        && model.catalog.mcp.is_empty()
        && model.catalog.acp.is_empty()
    {
        model.catalog = crate::skill_hub::load_catalog_cached(&rt.kit_root);
    }
}

fn install_selected_catalog_item(
    model: &mut UiModel,
    rt: &RuntimeState,
    cat: crate::skill_hub::CatalogCategory,
) {
    let q = model.catalog_search.as_deref().unwrap_or("");
    let items = model.catalog.items_for(cat, q);
    let Some(item) = items.get(model.settings_cursor).cloned() else {
        return;
    };
    match cat {
        crate::skill_hub::CatalogCategory::Skills => {
            super::super::spawn_catalog_skill_install(
                rt.kit_root.clone(),
                item.clone(),
                rt.bg_tx.clone(),
            );
            model.status_msg = format!("INSTALLING & VETTING SKILL: {}...", item.name);
        }
        crate::skill_hub::CatalogCategory::Mcp => {
            let snippet = crate::skill_hub::format_mcp_snippet(&item);
            let _ = crate::media::copy_text_to_clipboard(&snippet);
            model.chat_log.push((
                "MCP".into(),
                format!("{} ({})\n```json\n{snippet}\n```", item.name, item.url),
                CYAN,
            ));
            model.status_msg = format!("MCP SNIPPET COPIED: {}", item.name);
        }
        crate::skill_hub::CatalogCategory::Acp => {
            match crate::skill_hub::install_catalog_acp(&mut model.config, &item) {
                Ok(id) => {
                    save_cfg(&model.config);
                    model.providers = crate::provider::discover_providers(&model.config);
                    model.status_msg = format!("ACP AGENT ADDED TO 4:MODELS: {id}");
                    model.chat_log.push((
                        "ACP".into(),
                        format!("Registered ACP agent `{id}` ({}) in 4:MODELS", item.name),
                        NEON_GREEN,
                    ));
                }
                Err(e) => {
                    model.status_msg = format!("ACP INSTALL ERROR: {e}");
                }
            }
        }
    }
}

pub(super) fn open_skill_builder_modal(
    model: &mut UiModel,
    rt: Option<&RuntimeState>,
    initial_idea: Option<String>,
) {
    if let (Some(idea), Some(rt)) = (initial_idea.filter(|s| !s.trim().is_empty()), rt) {
        model.skill_builder = Some(SkillBuilderModal {
            idea: idea.clone(),
            stage: SkillBuilderStage::Generating,
            error: None,
        });
        start_skill_draft_generation(model, rt, idea);
    } else {
        model.skill_builder = Some(SkillBuilderModal {
            idea: String::new(),
            stage: SkillBuilderStage::InputIdea,
            error: None,
        });
        model.status_msg =
            "NEW SKILL // Describe what the skill should do, then press Enter".into();
    }
}

fn start_skill_draft_generation(model: &mut UiModel, rt: &RuntimeState, idea: String) {
    let Some(profile) = model
        .effective_chat_provider()
        .or_else(|| model.config.providers.first().cloned())
    else {
        let msg = crate::i18n::tr(
            "No provider configured for skill generation.",
            "Нет настроенного провайдера для генерации навыка.",
        )
        .to_string();
        if let Some(sb) = model.skill_builder.as_mut() {
            sb.stage = SkillBuilderStage::InputIdea;
            sb.error = Some(msg.clone());
        }
        model.status_msg = format!("SKILL BUILDER ERROR: {msg}");
        return;
    };
    let existing_groups: Vec<String> = model
        .bridge_state
        .core_groups
        .iter()
        .map(|g| g.id.clone())
        .collect();
    super::super::spawn_skill_draft_generation(
        profile,
        rt.kit_root.clone(),
        idea,
        existing_groups,
        rt.bg_tx.clone(),
    );
    model.status_msg = "SKILL BUILDER: generating plan & SKILL.md...".into();
}

pub(super) fn handle_skill_builder_modal_key(
    model: &mut UiModel,
    rt: &RuntimeState,
    key: KeyEvent,
) {
    let Some(mut sb) = model.skill_builder.take() else {
        return;
    };
    match &mut sb.stage {
        SkillBuilderStage::InputIdea => match key.code {
            KeyCode::Esc => {
                model.status_msg = "SKILL BUILDER CANCELLED".into();
                return;
            }
            KeyCode::Backspace => {
                sb.idea.pop();
                sb.error = None;
            }
            KeyCode::Delete => {
                sb.idea.clear();
                sb.error = None;
            }
            KeyCode::Char('u' | 'U' | 'г' | 'Г')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                sb.idea.clear();
                sb.error = None;
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                sb.idea.push(c);
                sb.error = None;
            }
            KeyCode::Enter => {
                let trimmed = sb.idea.trim().to_string();
                if trimmed.is_empty() {
                    sb.error = Some(
                        crate::i18n::tr(
                            "Describe what the skill should do before generating.",
                            "Опишите, что должен делать навык, перед генерацией.",
                        )
                        .to_string(),
                    );
                } else {
                    sb.idea = trimmed.clone();
                    sb.stage = SkillBuilderStage::Generating;
                    sb.error = None;
                    model.skill_builder = Some(sb);
                    start_skill_draft_generation(model, rt, trimmed);
                    return;
                }
            }
            _ => {}
        },
        SkillBuilderStage::Generating => {
            if key.code == KeyCode::Esc {
                model.status_msg = "SKILL BUILDER CANCELLED".into();
                return;
            }
        }
        SkillBuilderStage::Review {
            draft,
            groups,
            group_cursor,
            editing_group,
            custom_group_input,
            error,
        } => {
            if *editing_group {
                match key.code {
                    KeyCode::Esc => {
                        *editing_group = false;
                    }
                    KeyCode::Backspace => {
                        custom_group_input.pop();
                    }
                    KeyCode::Char(c)
                        if (c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                            && !key
                                .modifiers
                                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                    {
                        if custom_group_input.len() < 18 {
                            custom_group_input.push(c.to_ascii_uppercase());
                        }
                    }
                    KeyCode::Enter => {
                        let grp = crate::skill_hub::normalize_group_id(custom_group_input);
                        if let Some(pos) = groups.iter().position(|g| g == &grp) {
                            *group_cursor = pos;
                        } else {
                            groups.push(grp.clone());
                            *group_cursor = groups.len() - 1;
                        }
                        draft.group = grp;
                        *editing_group = false;
                    }
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Left | KeyCode::Char('h') => {
                        if !groups.is_empty() {
                            *group_cursor = if *group_cursor == 0 {
                                groups.len() - 1
                            } else {
                                *group_cursor - 1
                            };
                            draft.group = groups[*group_cursor].clone();
                        }
                    }
                    KeyCode::Right | KeyCode::Char('l') => {
                        if !groups.is_empty() {
                            *group_cursor = (*group_cursor + 1) % groups.len();
                            draft.group = groups[*group_cursor].clone();
                        }
                    }
                    KeyCode::Char('g' | 'G' | 'п' | 'П') => {
                        *editing_group = true;
                        *custom_group_input = draft.group.clone();
                    }
                    KeyCode::Esc | KeyCode::Char('n' | 'N' | 'т' | 'Т') => {
                        model.status_msg = "SKILL BUILDER CANCELLED".into();
                        return;
                    }
                    KeyCode::Enter | KeyCode::Char('y' | 'Y' | 'д' | 'Д') => {
                        let md = crate::skill_hub::render_skill_markdown(draft);
                        match crate::skill_hub::save_user_skill(
                            &rt.kit_root,
                            &draft.group,
                            &draft.name,
                            &md,
                        ) {
                            Ok(path) => {
                                super::super::reload_project_loadout_states(model, rt);
                                model.chat_log.push((
                                    "SKILL".into(),
                                    format!(
                                        "Created {}/{} -> {}",
                                        draft.group,
                                        draft.name,
                                        path.display()
                                    ),
                                    NEON_GREEN,
                                ));
                                model.status_msg =
                                    format!("SKILL CREATED: {}/{}", draft.group, draft.name);
                                return;
                            }
                            Err(e) => {
                                *error = Some(e.clone());
                                model.status_msg = format!("SKILL SAVE ERROR: {e}");
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    model.skill_builder = Some(sb);
}

pub(super) fn apply_settings_tab_action(
    model: &mut UiModel,
    memory: &Arc<MemoryStore>,
    rt: &RuntimeState,
    code: KeyCode,
) {
    let cur = model.settings_cursor;
    match model.settings_tab {
        SettingsTab::Core => {
            if matches!(code, KeyCode::Char('n' | 'N' | 'т' | 'Т')) {
                open_skill_builder_modal(model, Some(rt), None);
                return;
            }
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
                    let preset = super::super::theme::cycle_theme_from(&model.config.theme, delta);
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
            } else if code == KeyCode::Enter {
                open_ctx_value_modal(model, cur - 2, false);
            } else if matches!(code, KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')) {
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
                super::super::spawn_code_index(
                    rt.workspace.clone(),
                    Arc::clone(memory),
                    rt.bg_tx.clone(),
                );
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
                        super::super::input_edit::replace_input_buffer(model, prompt);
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
        SettingsTab::Catalog => {
            ensure_catalog_loaded(model, rt);
            if matches!(code, KeyCode::Char('r' | 'к')) {
                model.catalog_loading = true;
                super::super::spawn_catalog_refresh(rt.kit_root.clone(), rt.bg_tx.clone());
                model.status_msg = "CATALOG: refreshing from daily registry...".into();
                return;
            }
            match model.catalog_drilled {
                None => {
                    if matches!(code, KeyCode::Enter | KeyCode::Right | KeyCode::Char(' ')) {
                        let cats = crate::skill_hub::CatalogCategory::all();
                        let cat = cats[cur.min(cats.len() - 1)];
                        model.catalog_drilled = Some(cat);
                        model.settings_cursor = 0;
                    }
                }
                Some(cat) => match code {
                    KeyCode::Esc | KeyCode::Left => {
                        model.catalog_drilled = None;
                        model.catalog_search = None;
                        model.settings_cursor = cat as usize;
                    }
                    KeyCode::Char('/') => {
                        model.catalog_search = Some(String::new());
                        model.settings_cursor = 0;
                    }
                    KeyCode::Enter | KeyCode::Char('i' | 'ш') => {
                        install_selected_catalog_item(model, rt, cat);
                    }
                    _ => {}
                },
            }
        }
    }
}

pub(super) fn handle_exp_harness_key(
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
            } else if code == KeyCode::Enter {
                open_ctx_value_modal(model, cur - 2, true);
            } else if matches!(code, KeyCode::Left | KeyCode::Right | KeyCode::Char(' ')) {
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

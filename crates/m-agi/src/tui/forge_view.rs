//! Screens 3 & 6: `3:SETTINGS` (current project `1:CORE`, `2:CTX`, `3:SHORTCUTS` + key recorder, `4:MODELS`, `5:MAP`, `6:CATALOG`)
//! and `6:EXP.HARNESS` (external harness exporter `1:CORE`, `2:TARGET`, `3:SHOW`, path picker, MAGI modal).

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Color;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::code_index::{ProjectKind, ProposalSeverity};
use crate::i18n::{active_lang, tr, UiLang};
use crate::loadout_bridge::{BridgeState, ContextDef, SkillEntry};
use crate::skill_hub::CatalogCategory;

use super::shortcuts::{ChatAction, ShortcutMap, ShortcutRecorder};
use super::state::{
    ApplyModalState, CoreFolder, CtxValueModal, ExpHarnessTab, NavFocus, PathPickerState,
    SettingsTab, SkillBuilderModal, SkillBuilderStage, UiModel,
};
use super::theme::{self, AMBER, CRIMSON, CYAN, GOLD, NEON_GREEN, PURPLE, STEEL};

/// Maximum number of indexed workspace files listed in `F3 -> 5:MAP`.
pub const MAP_MAX_VISIBLE_FILES: usize = 80;

type ForgePane = (Vec<(String, Color)>, Vec<Line<'static>>);

fn ln(s: impl Into<String>, c: Color) -> Line<'static> {
    Line::styled(s.into(), theme::fg(theme::remap_color(c)))
}

fn bld(s: impl Into<String>, c: Color) -> Line<'static> {
    Line::styled(s.into(), theme::bold(theme::remap_color(c)))
}

fn pick<T>(xs: &[T], cur: usize) -> Option<&T> {
    xs.get(cur.min(xs.len().saturating_sub(1)))
}

fn fmt_unit(val: usize, unit: &str) -> String {
    if unit.is_empty() {
        val.to_string()
    } else {
        format!("{val} {unit}")
    }
}

/// Shortens a filesystem path so HUD headers and left-pane rows never clip on 100-col terminals.
pub fn shorten_path_display(raw: &str, max_chars: usize) -> String {
    let pretty = std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .and_then(|h| raw.strip_prefix(&h).map(|rest| format!("~{rest}")))
        .unwrap_or_else(|| raw.to_string());
    let n = pretty.chars().count();
    if n <= max_chars {
        pretty
    } else {
        let tail: String = pretty
            .chars()
            .skip(n.saturating_sub(max_chars - 1))
            .collect();
        format!("…{tail}")
    }
}

/// Ordered top-level folder list inside `1:CORE`.
pub fn core_folders(bs: &BridgeState) -> Vec<CoreFolder> {
    let mut out: Vec<CoreFolder> = (0..bs.core_groups.len())
        .map(CoreFolder::CoreGroup)
        .collect();
    for pk in ["golang", "ml", "office"] {
        if bs.packs.contains_key(pk) {
            out.push(CoreFolder::Pack(pk));
        }
    }
    out.push(CoreFolder::Rules);
    out.push(CoreFolder::Builds);
    out
}

fn pack_badge(pk: &str) -> &'static str {
    match pk {
        "golang" => "GO★",
        "ml" => "ML★",
        "office" => "OFFICE★",
        _ => "PACK★",
    }
}

fn core_left_title(bs: &BridgeState, drilled: Option<CoreFolder>, root_title: &str) -> String {
    match drilled {
        Some(CoreFolder::CoreGroup(i)) => bs
            .core_groups
            .get(i)
            .map_or(" 1:CORE ".into(), |g| format!(" 1:CORE / {} ", g.title)),
        Some(CoreFolder::Pack(pk)) => format!(" 1:CORE / PACK {} ", pack_badge(pk)),
        Some(CoreFolder::Rules) => " 1:CORE / RULES ".into(),
        Some(CoreFolder::Builds) => " 1:CORE / BUILDS ".into(),
        None => root_title.to_string(),
    }
}

fn render_split_pane(
    frame: &mut Frame,
    area: Rect,
    left_title: String,
    right_title: &str,
    cursor: usize,
    pane: ForgePane,
) {
    let pal = theme::palette();
    let cols =
        Layout::horizontal([Constraint::Percentage(44), Constraint::Percentage(56)]).split(area);
    let (items, detail) = pane;
    let sel = (!items.is_empty()).then(|| cursor.min(items.len() - 1));
    let mut state = ListState::default().with_selected(sel);
    let li: Vec<ListItem<'static>> = items
        .into_iter()
        .map(|(t, c)| ListItem::new(ln(t, c)))
        .collect();
    frame.render_stateful_widget(
        List::new(li)
            .block(theme::thick_block(left_title, pal.amber))
            .highlight_style(theme::badge(pal.amber)),
        cols[0],
        &mut state,
    );
    frame.render_widget(
        Paragraph::new(detail)
            .block(theme::thick_block(right_title, pal.cyan))
            .wrap(Wrap { trim: false }),
        cols[1],
    );
}

/// Builds `[label]` spans for a sub-tab strip while recording clickable `(y, x_start, x_end, tab)` hitboxes.
fn build_subtab_spans<T: Copy + Eq>(
    row: Rect,
    items: &[T],
    active: T,
    sub_focused: bool,
    label_fn: impl Fn(T) -> &'static str,
    hits: &mut Vec<(u16, u16, u16, T)>,
) -> Vec<Span<'static>> {
    let pal = theme::palette();
    hits.clear();
    let mut tabs = Vec::with_capacity(items.len() * 2 + 2);
    let mut x = row.x;
    for &t in items {
        let is_focused_active = sub_focused && t == active;
        let st = if is_focused_active {
            theme::badge(pal.neon_green)
        } else if t == active {
            theme::badge(pal.cyan)
        } else {
            theme::fg(pal.steel)
        };
        let lbl = if is_focused_active {
            format!("[▸{}◂]", label_fn(t))
        } else {
            format!("[{}]", label_fn(t))
        };
        let w = unicode_width::UnicodeWidthStr::width(lbl.as_str()) as u16;
        hits.push((row.y, x, x.saturating_add(w), t));
        x = x.saturating_add(w).saturating_add(1);
        tabs.push(Span::styled(lbl, st));
        tabs.push(Span::raw(" "));
    }
    tabs
}

/// Draws `F3 3:SETTINGS` for the current project (`1:CORE`, `2:CTX`, `3:SHORTCUTS` + recorder, `4:MODELS`, `5:MAP`, `6:CATALOG`).
pub fn draw_settings(frame: &mut Frame, area: Rect, model: &UiModel) {
    let pal = theme::palette();
    let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(5)]).split(area);
    let mut tabs = build_subtab_spans(
        rows[0],
        &SettingsTab::all(),
        model.settings_tab,
        model.nav_focus == NavFocus::SubTabs,
        SettingsTab::label,
        &mut model.chat_layout.borrow_mut().settings_tab_hits,
    );
    tabs.push(Span::styled(
        format!(
            "| PROJECT: {} | THEME: {} ",
            shorten_path_display(&model.bridge_state.target, 26),
            theme::resolve_theme(&model.config.theme).id
        ),
        theme::fg(pal.gold),
    ));
    tabs.push(Span::styled("[a] Apply", theme::bold(pal.neon_green)));
    frame.render_widget(Paragraph::new(Line::from(tabs)), rows[0]);

    if model.settings_tab == SettingsTab::Models {
        super::models_view::draw_settings_models(frame, rows[1], model);
    } else {
        let (left_title, right_title, pane) = match model.settings_tab {
            SettingsTab::Core => (
                core_left_title(
                    &model.bridge_state,
                    model.settings_drilled,
                    tr(
                        " 1:CORE // CURRENT PROJECT (SKILLS · PACKS · RULES · BUILDS) ",
                        " 1:CORE // ТЕКУЩИЙ ПРОЕКТ (SKILLS · PACKS · RULES · BUILDS) ",
                    ),
                ),
                " INSPECTOR ",
                build_core_pane_for(
                    &model.bridge_state,
                    model.settings_cursor,
                    model.settings_drilled,
                ),
            ),
            SettingsTab::Ctx => (
                tr(
                    " 2:CTX // THEME, LANGUAGE & PROJECT CONTEXT ",
                    " 2:CTX // ТЕМА, ЯЗЫК И КОНТЕКСТ ТЕКУЩЕГО ПРОЕКТА ",
                )
                .into(),
                " INSPECTOR ",
                build_settings_ctx_pane(model),
            ),
            SettingsTab::Shortcuts => {
                let actions = ChatAction::all();
                let idx = model.settings_cursor.saturating_add(1).min(actions.len());
                let total = actions.len();
                (
                    match active_lang() {
                        UiLang::En => {
                            format!(" 3:SHORTCUTS ({idx}/{total}) // ENTER: EDIT UP TO 3 KEYS ")
                        }
                        UiLang::Ru => {
                            format!(" 3:SHORTCUTS ({idx}/{total}) // ENTER: EDIT ДО 3 КНОПОК ")
                        }
                    },
                    tr(
                        " SHORTCUTS // KEYBINDINGS & RECORDER ",
                        " SHORTCUTS // НАСТРОЙКА И ЗАПИСЬ КЛАВИШ ",
                    ),
                    build_shortcuts_pane(model),
                )
            }
            SettingsTab::Models => unreachable!(),
            SettingsTab::Map => {
                let left_title = if model.code_index_loading {
                    tr(
                        " 5:MAP // INDEXING MERKLE TREE... ",
                        " 5:MAP // ИНДЕКСАЦИЯ MERKLE-ДЕРЕВА... ",
                    )
                    .into()
                } else if let Some(ref rep) = model.code_index {
                    let short_root: String = rep.merkle_root.chars().take(8).collect();
                    format!(
                        " 5:MAP // MERKLE:{short_root} · {} files · {} sym ",
                        rep.total_files, rep.total_symbols
                    )
                } else {
                    tr(
                        " 5:MAP // FILE MAP & STRUCTURE ",
                        " 5:MAP // КАРТА ФАЙЛОВ И СТРУКТУРА ",
                    )
                    .into()
                };
                (
                    left_title,
                    " STRUCTURE AUDIT & REPO MAP ",
                    build_settings_map_pane(model),
                )
            }
            SettingsTab::Catalog => {
                let left_title = if model.catalog_loading {
                    tr(
                        " 6:CATALOG // REFRESHING REGISTRY... ",
                        " 6:CATALOG // ОБНОВЛЕНИЕ КАТАЛОГА... ",
                    )
                    .into()
                } else if let Some(cat) = model.catalog_drilled {
                    if let Some(ref q) = model.catalog_search {
                        format!(" 6:CATALOG // {} (/{q}) ", cat.label())
                    } else {
                        format!(" 6:CATALOG // {} (★ STARS) ", cat.label())
                    }
                } else {
                    tr(
                        " 6:CATALOG // SKILLS · MCP · ACP ",
                        " 6:CATALOG // SKILLS · MCP · ACP ",
                    )
                    .into()
                };
                (
                    left_title,
                    " CATALOG INSPECTOR ",
                    build_settings_catalog_pane(model),
                )
            }
        };
        render_split_pane(
            frame,
            rows[1],
            left_title,
            right_title,
            model.settings_cursor,
            pane,
        );
    }

    if let Some(rec) = &model.shortcut_recorder {
        draw_shortcut_recorder_modal(frame, area, rec, &model.shortcuts);
    }
    if let Some(anim) = &model.apply_modal {
        draw_apply_modal(frame, area, anim);
    }
    if let Some(ref m) = model.ctx_value_modal {
        draw_ctx_value_modal(frame, area, m);
    }
}

/// Draws `F6 6:EXP.HARNESS` for exporting a harness to an external project (`1:CORE`, `2:TARGET`, `3:SHOW`).
pub fn draw_exp_harness(frame: &mut Frame, area: Rect, model: &UiModel) {
    let pal = theme::palette();
    let rows = Layout::vertical([Constraint::Length(1), Constraint::Min(5)]).split(area);
    let mut tabs = build_subtab_spans(
        rows[0],
        &ExpHarnessTab::all(),
        model.exp_tab,
        model.nav_focus == NavFocus::SubTabs,
        ExpHarnessTab::label,
        &mut model.chat_layout.borrow_mut().exp_tab_hits,
    );
    tabs.push(Span::styled(
        format!(
            "| PATH: {} | CLI: {} ",
            shorten_path_display(&model.target_path, 24),
            model.exp_state.loadout.adapter,
        ),
        theme::fg(pal.gold),
    ));
    tabs.push(Span::styled("[a] Export", theme::bold(pal.neon_green)));
    frame.render_widget(Paragraph::new(Line::from(tabs)), rows[0]);

    let (left_title, right_title, pane) = match model.exp_tab {
        ExpHarnessTab::Core => (
            core_left_title(
                &model.exp_state,
                model.exp_drilled,
                tr(
                    " 1:CORE // EXPORT HARNESS (SKILLS · PACKS · RULES · BUILDS) ",
                    " 1:CORE // ЭКСПОРТ ХАРНЕССА (SKILLS · PACKS · RULES · BUILDS) ",
                ),
            ),
            " INSPECTOR ",
            build_core_pane_for(&model.exp_state, model.exp_cursor, model.exp_drilled),
        ),
        ExpHarnessTab::Target => (
            tr(
                " 2:TARGET // PROJECT PATH · TARGET CLI · CTX ",
                " 2:TARGET // ПАПКА ПРОЕКТА (PATH) · TARGET CLI · CTX ",
            )
            .into(),
            " INSPECTOR ",
            build_exp_target_pane(model),
        ),
        ExpHarnessTab::Show => (
            " 3:SHOW // SUMMARY & APPLY ".into(),
            tr(
                " HARNESS OVERVIEW // FINAL SUMMARY ",
                " HARNESS OVERVIEW // ИТОГОВАЯ СВОДКА ",
            ),
            build_show_pane(model),
        ),
    };
    render_split_pane(
        frame,
        rows[1],
        left_title,
        right_title,
        model.exp_cursor,
        pane,
    );

    if let Some(picker) = &model.path_picker {
        draw_path_picker_modal(frame, area, picker);
    }
    if let Some(anim) = &model.apply_modal {
        draw_apply_modal(frame, area, anim);
    }
    if let Some(ref m) = model.ctx_value_modal {
        draw_ctx_value_modal(frame, area, m);
    }
}

fn build_core_pane_for(bs: &BridgeState, cur: usize, drilled: Option<CoreFolder>) -> ForgePane {
    if let Some(folder) = drilled {
        return match folder {
            CoreFolder::CoreGroup(i) => bs.core_groups.get(i).map_or_else(
                || (Vec::new(), vec![Line::raw("Group unavailable.")]),
                |g| skill_pane(bs, &g.skills, cur),
            ),
            CoreFolder::Pack(pk) => bs.packs.get(pk).map_or_else(
                || (Vec::new(), vec![Line::raw("Pack unavailable.")]),
                |p| skill_pane(bs, &p.skills, cur),
            ),
            CoreFolder::Rules => rules_pane(bs, cur),
            CoreFolder::Builds => builds_pane(bs, cur),
        };
    }

    let folders = core_folders(bs);
    let rows = folders
        .iter()
        .map(|f| match *f {
            CoreFolder::CoreGroup(i) => {
                let g = &bs.core_groups[i];
                let on = g
                    .skills
                    .iter()
                    .filter(|s| bs.is_skill_enabled(&s.name, &s.branch))
                    .count();
                (
                    format!("[{}] {} ({on}/{})", g.id, g.title, g.skills.len()),
                    if on > 0 { CYAN } else { STEEL },
                )
            }
            CoreFolder::Pack(pk) => {
                let p = &bs.packs[pk];
                let on = p
                    .skills
                    .iter()
                    .filter(|s| bs.is_skill_enabled(&s.name, &s.branch))
                    .count();
                let active = bs.loadout.packs.iter().any(|x| x == pk) && on > 0;
                (
                    format!(
                        "[PACK: {}] {} ({on}/{})",
                        pack_badge(pk),
                        p.meta.name,
                        p.skills.len()
                    ),
                    if active { NEON_GREEN } else { STEEL },
                )
            }
            CoreFolder::Rules => {
                let on = bs
                    .rule_defs
                    .iter()
                    .filter(|r| bs.loadout.rules.get(&r.key).copied().unwrap_or(r.default))
                    .count();
                (
                    format!("[RULES] Workflow Guardrails ({on}/{})", bs.rule_defs.len()),
                    if on > 0 { GOLD } else { STEEL },
                )
            }
            CoreFolder::Builds => (format!("[BUILDS] Presets <{}>", bs.loadout.preset), AMBER),
        })
        .collect();

    let det = pick(&folders, cur)
        .map(|folder| match *folder {
            CoreFolder::CoreGroup(i) => {
                let g = &bs.core_groups[i];
                let mut out = vec![
                    Line::styled(format!("{} [{}]", g.title, g.id), theme::bold(AMBER)),
                    Line::raw(g.description.clone()),
                    Line::raw(""),
                ];
                for s in g.skills.iter().take(8) {
                    let on = bs.is_skill_enabled(&s.name, &s.branch);
                    out.push(ln(
                        format!("  {} {}", if on { "[ON] " } else { "[OFF]" }, s.name),
                        if on { NEON_GREEN } else { STEEL },
                    ));
                }
                out.push(Line::raw(""));
                out.push(ln(
                    tr(
                        "[Space] Toggle group  [Enter/→] Skills  [n] New Skill  [1-6/Tab] Tabs",
                        "[Space] Вкл/выкл группу  [Enter/→] Скиллы  [n] Новый скилл  [1-6/Tab] Вкладки",
                    ),
                    GOLD,
                ));
                out
            }
            CoreFolder::Pack(pk) => {
                let p = &bs.packs[pk];
                let mut out = vec![
                    Line::styled(
                        format!("{} [PACK {}]", p.meta.name, pack_badge(pk)),
                        theme::bold(AMBER),
                    ),
                    Line::raw(p.meta.description.clone()),
                    Line::raw(""),
                ];
                for s in &p.skills {
                    let on = bs.is_skill_enabled(&s.name, &s.branch);
                    out.push(ln(
                        format!(
                            "  {} {} ({} tok)",
                            if on { "[ON] " } else { "[OFF]" },
                            s.name,
                            s.catalog_tokens
                        ),
                        if on { NEON_GREEN } else { STEEL },
                    ));
                }
                out.push(Line::raw(""));
                out.push(ln(
                    tr(
                        "[Space] Toggle entire pack  [Enter/→] Select skills  [n] New Skill",
                        "[Space] Вкл/выкл весь пак  [Enter/→] Выбрать скиллы  [n] Новый скилл",
                    ),
                    GOLD,
                ));
                out
            }
            CoreFolder::Rules => {
                let mut out = vec![
                    Line::styled("Workflow Guardrails [RULES]", theme::bold(AMBER)),
                    Line::raw(tr(
                        "Planning, verification, safety, and delegation policies.",
                        "Политики планирования, проверок, безопасности и делегирования.",
                    )),
                    Line::raw(""),
                ];
                for r in &bs.rule_defs {
                    let on = bs.loadout.rules.get(&r.key).copied().unwrap_or(r.default);
                    out.push(ln(
                        format!("  {} {}", if on { "[ON] " } else { "[OFF]" }, r.label),
                        if on { NEON_GREEN } else { CRIMSON },
                    ));
                }
                out.push(Line::raw(""));
                out.push(ln(
                    tr(
                        "[Enter/→] Open and toggle rules  [n] New Skill",
                        "[Enter/→] Открыть и переключить правила  [n] Новый скилл",
                    ),
                    GOLD,
                ));
                out
            }
            CoreFolder::Builds => {
                let title = match active_lang() {
                    UiLang::En => {
                        format!("Preset builds [BUILDS] — active <{}>", bs.loadout.preset)
                    }
                    UiLang::Ru => {
                        format!("Готовые сборки [BUILDS] — активна <{}>", bs.loadout.preset)
                    }
                };
                let mut out = vec![
                    Line::styled(title, theme::bold(AMBER)),
                    Line::raw(tr(
                        "Quick selection of a balanced skill and pack profile.",
                        "Быстрый выбор сбалансированного профиля скиллов и паков.",
                    )),
                    Line::raw(""),
                ];
                for p in &bs.presets {
                    let mk = if p.id == bs.loadout.preset {
                        "▸"
                    } else {
                        " "
                    };
                    out.push(ln(
                        format!(
                            "  {mk} {} ({} tok) — {}",
                            p.name, p.startup_tokens, p.tagline
                        ),
                        if p.id == bs.loadout.preset {
                            NEON_GREEN
                        } else {
                            CYAN
                        },
                    ));
                }
                out.push(Line::raw(""));
                out.push(ln(
                    tr(
                        "[Enter/→] Open preset builds list  [n] New Skill",
                        "[Enter/→] Открыть список сборок  [n] Новый скилл",
                    ),
                    GOLD,
                ));
                out
            }
        })
        .unwrap_or_default();
    (rows, det)
}

fn skill_pane(bs: &BridgeState, skills: &[SkillEntry], cur: usize) -> ForgePane {
    let rows = skills
        .iter()
        .map(|s| {
            let on = bs.is_skill_enabled(&s.name, &s.branch);
            (
                format!("{} {}", if on { "[ON] " } else { "[OFF]" }, s.name),
                if on { NEON_GREEN } else { STEEL },
            )
        })
        .collect();
    let detail = pick(skills, cur)
        .map(|s| {
            let mut out = vec![
                Line::styled(format!("{} [{}]", s.name, s.branch), theme::bold(AMBER)),
                Line::raw(s.description.clone()),
                ln(
                    format!(
                        "Tokens: catalog={} body={}",
                        s.catalog_tokens, s.body_tokens
                    ),
                    CYAN,
                ),
            ];
            out.extend(
                s.procedure_steps
                    .iter()
                    .take(6)
                    .enumerate()
                    .map(|(i, st)| ln(format!("  {}. {st}", i + 1), STEEL)),
            );
            out.push(ln(
                tr(
                    "[Space/Enter] Toggle skill  [n] New Skill  [←/Esc] Back to 1:CORE",
                    "[Space/Enter] Вкл/выкл скилл  [n] Новый скилл  [←/Esc] Назад в 1:CORE",
                ),
                NEON_GREEN,
            ));
            out
        })
        .unwrap_or_default();
    (rows, detail)
}

fn rules_pane(bs: &BridgeState, cur: usize) -> ForgePane {
    let rows = bs
        .rule_defs
        .iter()
        .map(|r| {
            let on = bs.loadout.rules.get(&r.key).copied().unwrap_or(r.default);
            (
                format!("{} {}", if on { "[ON] " } else { "[OFF]" }, r.label),
                if on { NEON_GREEN } else { CRIMSON },
            )
        })
        .collect();
    let detail = pick(&bs.rule_defs, cur)
        .map(|r| {
            vec![
                Line::styled(r.label.clone(), theme::bold(AMBER)),
                Line::raw(r.description.clone()),
                Line::raw(""),
                ln(
                    tr(
                        "[Space/Enter] Toggle rule  [←/Esc] Back to 1:CORE",
                        "[Space/Enter] Переключить правило  [←/Esc] Назад в 1:CORE",
                    ),
                    GOLD,
                ),
            ]
        })
        .unwrap_or_default();
    (rows, detail)
}

fn builds_pane(bs: &BridgeState, cur: usize) -> ForgePane {
    let rows = bs
        .presets
        .iter()
        .map(|p| {
            let mk = if p.id == bs.loadout.preset { "*" } else { " " };
            (
                format!("{mk} {} ({} tok)", p.name, p.startup_tokens),
                if mk == "*" { NEON_GREEN } else { CYAN },
            )
        })
        .collect();
    let detail = pick(&bs.presets, cur)
        .map(|p| {
            vec![
                Line::styled(format!("{} <{}>", p.name, p.id), theme::bold(AMBER)),
                Line::raw(p.tagline.clone()),
                ln(
                    format!("Packs: {:?} | Startup: {} tok", p.packs, p.startup_tokens),
                    CYAN,
                ),
                Line::raw(""),
                ln(
                    tr(
                        "[Enter/Space] Load preset  [←/Esc] Back to 1:CORE",
                        "[Enter/Space] Загрузить сборку  [←/Esc] Назад в 1:CORE",
                    ),
                    GOLD,
                ),
            ]
        })
        .unwrap_or_default();
    (rows, detail)
}

fn build_ctx_inspector(c: &ContextDef, val: usize, hint: &str) -> Vec<Line<'static>> {
    vec![
        bld(format!("CTX · {}", c.label), AMBER),
        Line::raw(c.description.clone()),
        Line::raw(""),
        ln(
            format!(
                "{}: {}",
                tr("Current value", "Текущее значение"),
                fmt_unit(val, &c.unit)
            ),
            NEON_GREEN,
        ),
        ln(
            format!(
                "{}: {:?} ({})",
                tr("Available steps", "Доступные шаги"),
                c.choices,
                c.unit
            ),
            CYAN,
        ),
        Line::raw(""),
        ln(hint, GOLD),
    ]
}

fn theme_description(id: &str, ru: &'static str) -> &'static str {
    let en = match id {
        "nerv" => "Classic NERV terminal: amber, MAGI neon green, and cyan",
        "unit-01" => "EVA Unit-01 violet armor, acid green neon, and AT-field gold",
        "unit-02" => "EVA Unit-02 crimson chassis, fiery gold, and warm amber",
        "matrix" => "Monochrome green CRT phosphor, emerald accents, and black screen",
        "cyberpunk" => "Night neon: hot magenta, electric cyan, and acid yellow",
        "tokyo-night" => "Soft indigo, lavender, teal, and deep slate background",
        "catppuccin" => "Pastel mocha: lavender, mint, peach, and soft dark background",
        "nord" => "Arctic ice blue, aurora borealis, and polar night",
        _ => "Custom terminal color palette",
    };
    tr(en, ru)
}

fn build_settings_ctx_pane(model: &UiModel) -> ForgePane {
    let bs = &model.bridge_state;
    let cur_theme = theme::resolve_theme(&model.config.theme);
    let cur_lang = UiLang::from_code(&model.config.language);
    let mut rows = vec![
        (
            format!("THEME: {} ({})", cur_theme.id, cur_theme.name),
            PURPLE,
        ),
        (
            format!("{}: {}", tr("LANGUAGE", "ЯЗЫК"), cur_lang.display_name()),
            CYAN,
        ),
    ];
    for c in &bs.context_defs {
        let val = bs.loadout.context.get(&c.key).copied().unwrap_or(c.default);
        rows.push((
            format!("CTX · {}: {}", c.label, fmt_unit(val, &c.unit)),
            GOLD,
        ));
    }

    let cur = model.settings_cursor;
    let detail = if cur == 0 {
        let mut out = vec![
            bld(
                format!("THEME — {} ({})", cur_theme.name, cur_theme.id),
                AMBER,
            ),
            Line::raw(theme_description(cur_theme.id, cur_theme.description_ru)),
            Line::raw(""),
        ];
        for t in theme::all_themes() {
            let mk = if t.id == cur_theme.id { "▸" } else { " " };
            let tp = t.palette;
            out.push(Line::from(vec![
                Span::styled(
                    format!("  {mk} {:<12} {:<18} ", t.id, t.name),
                    if t.id == cur_theme.id {
                        theme::bold(theme::remap_color(NEON_GREEN))
                    } else {
                        theme::fg(theme::remap_color(CYAN))
                    },
                ),
                Span::styled("██", theme::fg(tp.amber)),
                Span::styled("██", theme::fg(tp.neon_green)),
                Span::styled("██", theme::fg(tp.cyan)),
                Span::styled("██", theme::fg(tp.gold)),
            ]));
        }
        out.push(Line::raw(""));
        out.push(ln(
            tr(
                "[← / → / Space] Switch theme  [Enter] Interactive picker (/themes)",
                "[← / → / Space] Сменить тему  [Enter] Интерактивный выбор (/themes)",
            ),
            GOLD,
        ));
        out
    } else if cur == 1 {
        let en_active = cur_lang == UiLang::En;
        vec![
            bld(
                format!("{} — {}", tr("LANGUAGE", "ЯЗЫК"), cur_lang.display_name()),
                AMBER,
            ),
            Line::raw(tr(
                "Controls the interface language across all HUD screens, modals, and status hints.",
                "Управляет языком интерфейса всех экранов HUD, модальных окон и подсказок.",
            )),
            Line::raw(""),
            ln(
                format!("  {} en  — English (EN)", if en_active { "▸" } else { " " }),
                if en_active { NEON_GREEN } else { CYAN },
            ),
            ln(
                format!(
                    "  {} ru  — {}",
                    if !en_active { "▸" } else { " " },
                    tr("Russian (RU)", "Русский (RU)")
                ),
                if !en_active { NEON_GREEN } else { CYAN },
            ),
            Line::raw(""),
            ln(
                tr(
                    "[← / → / Enter / Space] Toggle UI language (en / ru)",
                    "[← / → / Enter / Space] Переключить язык интерфейса (en / ru)",
                ),
                GOLD,
            ),
            ln(
                tr(
                    "Chat command: /lang [en|ru]",
                    "Команда в чате: /lang [en|ru]",
                ),
                CYAN,
            ),
        ]
    } else if let Some(c) = cur.checked_sub(2).and_then(|i| bs.context_defs.get(i)) {
        let val = bs.loadout.context.get(&c.key).copied().unwrap_or(c.default);
        build_ctx_inspector(
            c,
            val,
            tr(
                "[← / →] Step  [Enter] Edit / Presets",
                "[← / →] Шаг  [Enter] Ввод / Пресеты",
            ),
        )
    } else {
        Vec::new()
    };
    (rows, detail)
}

fn severity_badge(severity: ProposalSeverity) -> (&'static str, Color) {
    match severity {
        ProposalSeverity::High => ("[HIGH] ", CRIMSON),
        ProposalSeverity::Medium => ("[MED] ", GOLD),
        ProposalSeverity::Info => ("[INFO] ", NEON_GREEN),
    }
}

fn join_capped(items: &[String], limit: usize, suffix_unit: &str) -> String {
    if items.is_empty() {
        return "—".to_string();
    }
    let shown: Vec<&str> = items.iter().take(limit).map(String::as_str).collect();
    if items.len() > limit {
        let extra = items.len() - limit;
        if suffix_unit.is_empty() {
            format!("{} (+{extra})", shown.join(", "))
        } else {
            format!("{} (+{extra} {suffix_unit})", shown.join(", "))
        }
    } else {
        shown.join(", ")
    }
}

fn build_settings_map_pane(model: &UiModel) -> ForgePane {
    let Some(ref rep) = model.code_index else {
        let rows = if model.code_index_loading {
            vec![(
                tr(
                    "  Indexing Merkle tree and symbols...",
                    "  Индексация Merkle-дерева и символов...",
                )
                .to_string(),
                GOLD,
            )]
        } else {
            vec![(
                tr(
                    "  Index not built yet — press [r] to scan",
                    "  Индекс ещё не собран — нажмите [r] для сканирования",
                )
                .to_string(),
                STEEL,
            )]
        };
        let detail = vec![
            bld("MERKLE CODE INDEX & STRUCTURE AUDIT", AMBER),
            Line::raw(tr(
                "Local Merkle index computes SHA-256 file hashes,",
                "Локальный Merkle-индекс (в стиле Cursor) вычисляет SHA-256 хеши файлов,",
            )),
            Line::raw(tr(
                "extracts symbols/imports, and stores them in SQLite FTS5.",
                "извлекает символы/импорты и сохраняет их в SQLite FTS5.",
            )),
            Line::raw(""),
            Line::raw(tr(
                "Structure audit detects project kind (new / existing), stack, and style,",
                "Аудит структуры определяет тип проекта (новый / существующий), стек и стиль,",
            )),
            Line::raw(tr(
                "and generates directory restructuring proposals.",
                "а также формирует предложения по реструктуризации каталогов.",
            )),
            Line::raw(""),
            ln(
                tr(
                    "[r] Re-index workspace",
                    "[r] Переиндексировать рабочее пространство",
                ),
                NEON_GREEN,
            ),
            ln(
                tr(
                    "[g] Update .project-context/code-map.md",
                    "[g] Обновить .project-context/code-map.md",
                ),
                CYAN,
            ),
        ];
        return (rows, detail);
    };

    let mut rows: Vec<(String, Color)> = rep
        .audit
        .proposals
        .iter()
        .map(|prop| {
            let (prefix, color) = severity_badge(prop.severity);
            (format!("{prefix}{}", prop.title), color)
        })
        .collect();
    for f in rep.files.iter().take(MAP_MAX_VISIBLE_FILES) {
        let color = if f.symbol_count > 0 { CYAN } else { STEEL };
        rows.push((
            format!("  {} ({} lines · {} sym)", f.path, f.lines, f.symbol_count),
            color,
        ));
    }

    let kind_label = match rep.audit.project_kind {
        ProjectKind::New => tr("NEW", "NEW (новый)"),
        ProjectKind::Existing => tr("EXISTING", "EXISTING (существующий)"),
    };
    let stack = if rep.audit.detected_stack.is_empty() {
        "—".to_string()
    } else {
        rep.audit.detected_stack.join(", ")
    };
    let merkle_short: String = rep.merkle_root.chars().take(12).collect();

    let mut detail = vec![
        bld(
            format!(
                "PROJECT: {kind_label} · STYLE: {}",
                rep.audit.detected_style
            ),
            AMBER,
        ),
        ln(format!("STACK: {stack}"), CYAN),
        ln(
            format!(
                "MERKLE: {merkle_short} · {} files · {} sym (diff: +{} / skip {} / -{})",
                rep.total_files,
                rep.total_symbols,
                rep.indexed_now,
                rep.skipped_unchanged,
                rep.removed_files
            ),
            STEEL,
        ),
        ln(
            tr(
                "[r] Re-index · [g] Write code-map.md · [Enter] Send to chat (restructure)",
                "[r] Re-index · [g] Write code-map.md · [Enter] В чат (реструктуризация)",
            ),
            NEON_GREEN,
        ),
        Line::raw(""),
    ];

    if rows.is_empty() {
        return (rows, detail);
    }

    let cur = model.settings_cursor.min(rows.len() - 1);
    let prop_count = rep.audit.proposals.len();
    if let Some(prop) = rep.audit.proposals.get(cur) {
        let (_, title_color) = severity_badge(prop.severity);
        detail.push(bld(prop.title.clone(), title_color));
        detail.push(ln(format!("WHY: {}", prop.reason), CYAN));
        detail.push(ln(format!("BEFORE: {}", prop.before_layout), STEEL));
        detail.push(ln(format!("AFTER: {}", prop.after_layout), NEON_GREEN));
        detail.push(ln(
            format!(
                "AFFECTED: {}",
                join_capped(&prop.affected_files, 6, "files")
            ),
            STEEL,
        ));
        detail.push(Line::raw(""));
        detail.push(ln(
            tr(
                "Press Enter to load the restructuring plan into 1:CHAT",
                "Нажмите Enter — план реструктуризации подставится в 1:CHAT",
            ),
            GOLD,
        ));
    } else if let Some(file) = rep.files.get(cur - prop_count) {
        detail.push(bld(format!("FILE: {}", file.path), CYAN));
        detail.push(ln(format!("LANG: {}", file.lang), AMBER));
        detail.push(ln(format!("HASH: {}", file.content_hash), STEEL));
        detail.push(ln(
            format!("SIZE: {} lines · {} sym", file.lines, file.symbol_count),
            NEON_GREEN,
        ));
        detail.push(ln(
            format!("IMPORTS: {}", join_capped(&file.imports, 8, "")),
            STEEL,
        ));
        let top_dirs = if rep.top_dirs.is_empty() {
            "—".to_string()
        } else {
            rep.top_dirs
                .iter()
                .take(5)
                .map(|(dir, files, lines)| format!("{dir} ({files} files · {lines} lines)"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        detail.push(ln(format!("TOP DIRS: {top_dirs}"), GOLD));
    }

    (rows, detail)
}

fn shortcut_category(action: ChatAction) -> &'static str {
    let en = match action {
        ChatAction::ClearInput
        | ChatAction::InsertNewline
        | ChatAction::DeleteWord
        | ChatAction::DeleteForward
        | ChatAction::WordLeft
        | ChatAction::WordRight
        | ChatAction::LineHome
        | ChatAction::LineEnd => "INPUT & CURSOR",
        ChatAction::PasteClipboard
        | ChatAction::ToggleChips
        | ChatAction::ToggleThinking
        | ChatAction::CopyChat
        | ChatAction::ClearChat
        | ChatAction::CancelStream => "CHAT & BUFFER",
        ChatAction::CloseSession
        | ChatAction::NewSession
        | ChatAction::PrevSession
        | ChatAction::NextSession
        | ChatAction::Session1
        | ChatAction::Session2
        | ChatAction::Session3
        | ChatAction::Session4
        | ChatAction::Session5
        | ChatAction::Session6
        | ChatAction::Session7
        | ChatAction::Session8
        | ChatAction::Session9 => "CHAT SESSIONS",
    };
    tr(en, action.category_ru())
}

fn shortcut_label(action: ChatAction) -> &'static str {
    let en = match action {
        ChatAction::ClearInput => "Clear input line",
        ChatAction::InsertNewline => "Insert newline (multiline input)",
        ChatAction::DeleteWord => "Delete word left of cursor",
        ChatAction::DeleteForward => "Delete character right of cursor",
        ChatAction::WordLeft => "Move cursor one word left",
        ChatAction::WordRight => "Move cursor one word right",
        ChatAction::LineHome => "Move cursor to start of line",
        ChatAction::LineEnd => "Move cursor to end of line",
        ChatAction::PasteClipboard => "Paste from clipboard ([IMAGE_N] / [PASTE_N])",
        ChatAction::ToggleChips => "Expand / collapse chips",
        ChatAction::ToggleThinking => "Show / hide thinking",
        ChatAction::CopyChat => "Copy selection / reply",
        ChatAction::ClearChat => "Clear current session history",
        ChatAction::CancelStream => "Stop reply / script / reset",
        ChatAction::CloseSession => "Close active chat session",
        ChatAction::NewSession => "Create new chat session",
        ChatAction::PrevSession => "Previous chat session",
        ChatAction::NextSession => "Next chat session",
        ChatAction::Session1 => "Chat session #1 (switch / create)",
        ChatAction::Session2 => "Chat session #2 (switch / create)",
        ChatAction::Session3 => "Chat session #3 (switch / create)",
        ChatAction::Session4 => "Chat session #4 (switch / create)",
        ChatAction::Session5 => "Chat session #5 (switch / create)",
        ChatAction::Session6 => "Chat session #6 (switch / create)",
        ChatAction::Session7 => "Chat session #7 (switch / create)",
        ChatAction::Session8 => "Chat session #8 (switch / create)",
        ChatAction::Session9 => "Chat session #9 (switch / create)",
    };
    tr(en, action.label_ru())
}

fn shortcut_description(action: ChatAction) -> &'static str {
    let en = match action {
        ChatAction::ClearInput => {
            "Clears all text in the chat input box (fallback: Ctrl+U)."
        }
        ChatAction::InsertNewline => {
            "Inserts a newline in INPUT without sending (fallback in basic terminals: Alt+Enter / Ctrl+J)."
        }
        ChatAction::DeleteWord => {
            "Deletes one word left of the cursor (fallback: Ctrl+Backspace / Alt+Backspace)."
        }
        ChatAction::DeleteForward => "Deletes one character right of the cursor in INPUT.",
        ChatAction::WordLeft => {
            "Moves the cursor one word left in INPUT (fallback: Ctrl+Left / Alt+B)."
        }
        ChatAction::WordRight => {
            "Moves the cursor one word right in INPUT (fallback: Ctrl+Right / Alt+F)."
        }
        ChatAction::LineHome => "Moves the cursor to the start of the current input line (fallback: Ctrl+A).",
        ChatAction::LineEnd => "Moves the cursor to the end of the current input line.",
        ChatAction::PasteClipboard => {
            "Reads an image or text from the system clipboard and folds large pastes into chips (fallback: Alt+V)."
        }
        ChatAction::ToggleChips => {
            "Toggles expansion of attached [IMAGE_N] and [PASTE_N] blocks in input or last message."
        }
        ChatAction::ToggleThinking => {
            "Expands or hides model reasoning (thinking) in chat during streaming and in history."
        }
        ChatAction::CopyChat => {
            "Copies the active chat selection or the latest agent response to the clipboard."
        }
        ChatAction::ClearChat => "Clears the visible message log of the current session on 1:CHAT.",
        ChatAction::CancelStream => {
            "Clears text selection, closes popups, or aborts an active response stream."
        }
        ChatAction::CloseSession => "Closes the active chat session and switches to an adjacent one.",
        ChatAction::NewSession => "Creates a new empty chat session (fallback: Alt++).",
        ChatAction::PrevSession => "Switches chat to the previous open session.",
        ChatAction::NextSession => "Switches chat to the next open session.",
        ChatAction::Session1 => "Switches to session #1 or creates missing slots.",
        ChatAction::Session2 => "Switches to session #2 or creates missing slots.",
        ChatAction::Session3 => "Switches to session #3 or creates missing slots.",
        ChatAction::Session4 => "Switches to session #4 or creates missing slots.",
        ChatAction::Session5 => "Switches to session #5 or creates missing slots.",
        ChatAction::Session6 => "Switches to session #6 or creates missing slots.",
        ChatAction::Session7 => "Switches to session #7 or creates missing slots.",
        ChatAction::Session8 => "Switches to session #8 or creates missing slots.",
        ChatAction::Session9 => "Switches to session #9 or creates missing slots.",
    };
    tr(en, action.description_ru())
}

fn recorder_preview_label(rec: &ShortcutRecorder) -> String {
    if rec.recorded_buttons() == 0 {
        tr("press up to 3 keys...", "нажмите до 3 кнопок...").to_string()
    } else {
        rec.preview_label()
    }
}

fn build_shortcuts_pane(model: &UiModel) -> ForgePane {
    let actions = ChatAction::all();
    let rows = actions
        .iter()
        .map(|&action| {
            if let Some(rec) = model
                .shortcut_recorder
                .as_ref()
                .filter(|r| r.action == action)
            {
                (
                    format!(
                        "● [EDIT: {}] {}",
                        recorder_preview_label(rec),
                        shortcut_label(action)
                    ),
                    AMBER,
                )
            } else {
                let bind = model.shortcuts.binding_for(action);
                let col = if *bind != action.default_binding() {
                    NEON_GREEN
                } else {
                    CYAN
                };
                (
                    format!("[{:<15}] {}", bind.display(), shortcut_label(action)),
                    col,
                )
            }
        })
        .collect();

    let detail = pick(&actions, model.settings_cursor)
        .map(|&action| {
            let bind = model.shortcuts.binding_for(action);
            let def = action.default_binding();
            vec![
                bld(shortcut_label(action), AMBER),
                ln(format!("[{}]", shortcut_category(action)), PURPLE),
                Line::raw(shortcut_description(action)),
                Line::raw(""),
                ln(
                    format!(
                        "{:<16}: {} ({} / 3 {})",
                        tr("Current shortcut", "Текущий шорткат"),
                        bind.display(),
                        bind.total_buttons(),
                        tr("keys", "кнопок")
                    ),
                    NEON_GREEN,
                ),
                ln(
                    format!("{:<16}: {}", tr("Default", "По умолчанию"), def.display()),
                    CYAN,
                ),
                Line::raw(""),
                ln(
                    tr(
                        "[Enter] EDIT mode — record custom shortcut from keyboard (up to 3 keys)",
                        "[Enter] Режим EDIT — записать свой шорткат с клавиатуры (до 3 кнопок)",
                    ),
                    GOLD,
                ),
                ln(
                    tr(
                        "[r]     Reset selected shortcut to default",
                        "[r]     Сбросить выбранный шорткат по умолчанию",
                    ),
                    GOLD,
                ),
                ln(
                    tr(
                        "[R]     Reset all chat shortcuts to defaults",
                        "[R]     Сбросить все шорткаты чата по умолчанию",
                    ),
                    GOLD,
                ),
            ]
        })
        .unwrap_or_default();
    (rows, detail)
}

fn build_exp_target_pane(model: &UiModel) -> ForgePane {
    let bs = &model.exp_state;
    let mut rows = vec![
        (
            format!("PATH: {}", shorten_path_display(&model.target_path, 30)),
            NEON_GREEN,
        ),
        (format!("TARGET CLI: {}", bs.loadout.adapter), CYAN),
    ];
    for c in &bs.context_defs {
        let val = bs.loadout.context.get(&c.key).copied().unwrap_or(c.default);
        rows.push((
            format!("CTX · {}: {}", c.label, fmt_unit(val, &c.unit)),
            GOLD,
        ));
    }

    let cur = model.exp_cursor;
    let detail = if cur == 0 {
        vec![
            bld(
                tr(
                    "PATH — Target project folder for harness export",
                    "PATH — Целевая папка проекта для экспорта харнесса",
                ),
                AMBER,
            ),
            Line::raw(""),
            ln(
                format!(
                    "{}: {}",
                    tr("Current path", "Текущий путь"),
                    model.target_path
                ),
                NEON_GREEN,
            ),
            Line::raw(""),
            Line::raw(tr(
                "Specify any existing or new project directory (~/... supported).",
                "Укажи любой существующий или новый каталог проекта (поддерживается ~/...).",
            )),
            Line::raw(tr(
                "After configuring, open [3:SHOW] and press APPLY TO PROJECT.",
                "После настройки перейди на вкладку [3:SHOW] и нажми APPLY TO PROJECT.",
            )),
            Line::raw(""),
            ln(
                tr(
                    "[Enter / Space] Choose or enter project path",
                    "[Enter / Space] Выбрать или ввести путь к проекту",
                ),
                GOLD,
            ),
        ]
    } else if cur == 1 {
        let (files_hint, cli_cmd) = BridgeState::adapter_destination_hint(&bs.loadout.adapter);
        vec![
            bld(
                tr(
                    "TARGET CLI — Agent/provider to generate files for",
                    "TARGET CLI — Для какого агента/провайдера генерировать файлы",
                ),
                AMBER,
            ),
            Line::raw(""),
            ln(
                format!(
                    "{}: {}  ({}: {})",
                    tr("Selected adapter", "Выбран адаптер"),
                    bs.loadout.adapter,
                    tr("all", "все"),
                    bs.adapters.join(" · ")
                ),
                CYAN,
            ),
            ln(
                format!("{}: {files_hint}", tr("Project files", "Файлы в проекте")),
                NEON_GREEN,
            ),
            ln(
                format!(
                    "{}: cd {} && {cli_cmd}",
                    tr("Next step in your CLI", "Как работать дальше в своём CLI"),
                    shorten_path_display(&model.target_path, 34)
                ),
                GOLD,
            ),
            Line::raw(""),
            ln(
                tr(
                    "[← / → / Space / Enter] Switch target CLI adapter",
                    "[← / → / Space / Enter] Сменить целевой CLI адаптер",
                ),
                GOLD,
            ),
        ]
    } else if let Some(c) = bs.context_defs.get(cur - 2) {
        let val = bs.loadout.context.get(&c.key).copied().unwrap_or(c.default);
        build_ctx_inspector(
            c,
            val,
            tr(
                "[← / →] Step  [Enter] Edit / Presets",
                "[← / →] Шаг  [Enter] Ввод / Пресеты",
            ),
        )
    } else {
        Vec::new()
    };
    (rows, detail)
}

fn build_show_pane(model: &UiModel) -> ForgePane {
    let bs = &model.exp_state;
    let (core_on, core_total, pack_on) = bs.live_skill_counts();
    let live_tok = bs.live_startup_tokens();
    let rules_on = bs
        .rule_defs
        .iter()
        .filter(|r| bs.loadout.rules.get(&r.key).copied().unwrap_or(r.default))
        .count();
    let packs_str = if bs.loadout.packs.is_empty() {
        tr("none (base CORE only)", "нет (только базовый CORE)").to_string()
    } else {
        bs.loadout.packs.join(", ")
    };
    let preview_row = match &model.show_preview {
        Some(rep) => format!(
            "Dry-Run: +{} ~{} -{} (conflicts: {})",
            rep.created.len(),
            rep.updated.len(),
            rep.removed.len(),
            rep.conflicts.len()
        ),
        None => tr(
            "Dry-Run: press [r] to preview files",
            "Dry-Run: нажми [r] для предпросмотра файлов",
        )
        .into(),
    };

    let rows = vec![
        ("[ ▶ APPLY TO PROJECT (Enter / a) ]".into(), NEON_GREEN),
        (
            format!("Path: {}", shorten_path_display(&model.target_path, 30)),
            CYAN,
        ),
        (format!("Target CLI: {}", bs.loadout.adapter), CYAN),
        (format!("Preset: {}", bs.loadout.preset), AMBER),
        (
            format!("Tokens: {live_tok}/{} tok", bs.budget.soft_ceiling),
            GOLD,
        ),
        (
            format!("Core Skills: {core_on}/{core_total} ON"),
            NEON_GREEN,
        ),
        (format!("Packs: {packs_str} ({pack_on} ON)"), GOLD),
        (format!("Rules: {rules_on}/{} ON", bs.rule_defs.len()), CYAN),
        (preview_row, STEEL),
    ];

    let (files_hint, cli_cmd) = BridgeState::adapter_destination_hint(&bs.loadout.adapter);
    let group_summary: Vec<String> = bs
        .core_groups
        .iter()
        .map(|g| {
            let on = g
                .skills
                .iter()
                .filter(|s| bs.is_skill_enabled(&s.name, &s.branch))
                .count();
            format!("{} {on}/{}", g.id, g.skills.len())
        })
        .collect();
    let active_rules: Vec<&str> = bs
        .rule_defs
        .iter()
        .filter(|r| bs.loadout.rules.get(&r.key).copied().unwrap_or(r.default))
        .map(|r| r.label.as_str())
        .collect();

    let mut det = vec![
        Line::styled(
            tr("HARNESS INSTALL TARGET", "КУДА БУДЕТ УСТАНОВЛЕН ХАРНЕСС"),
            theme::bold(AMBER),
        ),
        ln(
            format!(
                "  {} : {}",
                tr("Project path", "Папка проекта"),
                model.target_path
            ),
            NEON_GREEN,
        ),
        ln(
            format!(
                "  {}   : {} -> {files_hint}",
                tr("Target CLI", "Целевой CLI"),
                bs.loadout.adapter
            ),
            CYAN,
        ),
        ln(
            format!(
                "  {}: <{}> · {live_tok}/{} tok · Risk: {} % · Auto-compact: {} % · Idle: {} sec",
                tr("Build & budget", "Сборка и бюджет"),
                bs.loadout.preset,
                bs.budget.soft_ceiling,
                bs.risk_threshold(),
                bs.auto_compact_pct(),
                bs.idle_timeout_secs()
            ),
            GOLD,
        ),
        Line::raw(""),
        Line::styled(
            tr("SKILLS & RULES SUMMARY", "СВОДКА СКИЛЛОВ И ПРАВИЛ"),
            theme::bold(AMBER),
        ),
        ln(
            format!(
                "  CORE ({core_on}/{core_total}): {}",
                group_summary.join(" · ")
            ),
            CYAN,
        ),
        ln(
            format!(
                "  {}    : {packs_str} ({pack_on} {})",
                tr("Extra packs", "Доп. паки"),
                tr("skills", "скиллов")
            ),
            GOLD,
        ),
        ln(
            format!(
                "  {} ({rules_on}/{}): {}",
                tr("Rules", "Правила"),
                bs.rule_defs.len(),
                if active_rules.is_empty() {
                    tr("all disabled", "все выключены").into()
                } else {
                    active_rules.join(", ")
                }
            ),
            NEON_GREEN,
        ),
        Line::raw(""),
    ];

    if let Some(rep) = &model.show_preview {
        let preview_hdr = match active_lang() {
            UiLang::En => format!(
                "FILE PREVIEW (+{} created · ~{} updated · -{} removed · !{} conflicts)",
                rep.created.len(),
                rep.updated.len(),
                rep.removed.len(),
                rep.conflicts.len()
            ),
            UiLang::Ru => format!(
                "ПРЕДПРОСМОТР ФАЙЛОВ (+{} создано · ~{} обновлено · -{} удалено · !{} конфликтов)",
                rep.created.len(),
                rep.updated.len(),
                rep.removed.len(),
                rep.conflicts.len()
            ),
        };
        det.push(Line::styled(preview_hdr, theme::bold(AMBER)));
        for f in rep.created.iter().take(3) {
            det.push(ln(format!("  + {f}"), NEON_GREEN));
        }
        for f in rep.updated.iter().take(3) {
            det.push(ln(format!("  ~ {f}"), CYAN));
        }
        for f in rep.conflicts.iter().take(2) {
            det.push(ln(format!("  ! conflict: {f}"), CRIMSON));
        }
        det.push(Line::raw(""));
    }

    det.push(Line::styled(
        tr("READY TO INSTALL", "ГОТОВО К УСТАНОВКЕ"),
        theme::bold(NEON_GREEN),
    ));
    let ready_hint = match active_lang() {
        UiLang::En => format!(
            "  Press [Enter] on APPLY TO PROJECT (or [a]), then run `{cli_cmd}` in the selected folder."
        ),
        UiLang::Ru => format!(
            "  Нажми [Enter] на APPLY TO PROJECT (или [a]), затем запускай `{cli_cmd}` в выбранной папке."
        ),
    };
    det.push(ln(ready_hint, GOLD));
    (rows, det)
}

fn draw_shortcut_recorder_modal(
    frame: &mut Frame,
    area: Rect,
    rec: &ShortcutRecorder,
    shortcuts: &ShortcutMap,
) {
    let pal = theme::palette();
    let w = area.width.saturating_sub(8).clamp(36, 78);
    let h = area.height.saturating_sub(4).clamp(9, 13);
    let popup = Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + (area.height.saturating_sub(h)) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);

    let mut lines = vec![
        ln(
            format!(
                "{}: {}",
                tr("Action", "Действие"),
                shortcut_label(rec.action)
            ),
            CYAN,
        ),
        ln(
            format!(
                "{} : {}",
                tr("Current", "Текущий"),
                shortcuts.binding_for(rec.action).display()
            ),
            STEEL,
        ),
        Line::raw(""),
        bld(
            format!(
                "{} ({}/3 {}): [ {} ]",
                tr("Recording", "Запись"),
                rec.recorded_buttons(),
                tr("keys", "кнопок"),
                recorder_preview_label(rec)
            ),
            AMBER,
        ),
    ];
    if let Some(notice) = &rec.notice {
        lines.push(ln(format!("!! {notice}"), CRIMSON));
    } else {
        lines.push(Line::raw(""));
    }
    lines.push(ln(
        tr(
            "[Keys] Press up to 3 keys · [Enter] Save · [Backspace] Clear · [Esc] Cancel",
            "[Клавиши] Нажмите до 3 кнопок · [Enter] Сохранить · [Backspace] Стереть · [Esc] Отмена",
        ),
        GOLD,
    ));

    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::thick_block(
                tr(
                    " EDIT SHORTCUT // RECORD KEYBINDING (UP TO 3 KEYS) ",
                    " EDIT SHORTCUT // ЗАПИСЬ ШОРТКАТА (ДО 3 КНОПОК) ",
                ),
                pal.amber,
            ))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

fn draw_path_picker_modal(frame: &mut Frame, area: Rect, picker: &PathPickerState) {
    let pal = theme::palette();
    let w = area.width.saturating_sub(8).clamp(32, 78);
    let h = area.height.saturating_sub(4).clamp(10, 18);
    let popup = Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + (area.height.saturating_sub(h)) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);

    let mut lines = vec![bld(format!("> {}_", picker.input), AMBER)];
    if let Some(err) = &picker.error {
        lines.push(ln(format!("!! {err}"), CRIMSON));
    } else {
        lines.push(ln(
            tr(
                "Enter path (~/...) or select a subfolder below:",
                "Введи путь (~/...) или выбери подпапку ниже:",
            ),
            STEEL,
        ));
    }
    let max_rows = (h.saturating_sub(5) as usize).max(1);
    let cur = picker
        .dir_cursor
        .min(picker.subdirs.len().saturating_sub(1));
    let start = cur.saturating_sub(max_rows.saturating_sub(1));
    for (idx, dir_name) in picker.subdirs.iter().enumerate().skip(start).take(max_rows) {
        let label = if dir_name == ".." {
            tr("📁 .. (parent directory)", "📁 .. (родительская папка)").to_string()
        } else {
            format!("📁 {dir_name}/")
        };
        if idx == cur {
            lines.push(Line::styled(format!("▸ {label}"), theme::badge(pal.amber)));
        } else {
            lines.push(ln(format!("  {label}"), CYAN));
        }
    }
    lines.push(ln(
        tr(
            "[↑/↓] Folder  [Tab/→] Open  [Enter] Select path  [Esc] Cancel",
            "[↑/↓] Папка  [Tab/→] Войти  [Enter] Выбрать путь  [Esc] Отмена",
        ),
        GOLD,
    ));

    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::thick_block(
                tr(
                    " SELECT TARGET PATH // CHOOSE PROJECT DIRECTORY ",
                    " SELECT TARGET PATH // ВЫБОР ПАПКИ ПРОЕКТА ",
                ),
                pal.cyan,
            ))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

fn draw_apply_modal(frame: &mut Frame, area: Rect, anim: &ApplyModalState) {
    let pal = theme::palette();
    let conflict = anim.conflict_count > 0 || !anim.conflicts.is_empty();
    let final_stage = anim.stage >= 3;
    let m = if anim.stage == 0 {
        "ANALYZING"
    } else {
        "ACCEPT"
    };
    let b = if anim.stage < 2 {
        "ANALYZING"
    } else if conflict {
        "CONFLICT"
    } else {
        "ACCEPT"
    };
    let c = if anim.stage < 3 {
        "STANDBY"
    } else if conflict {
        "REVIEW"
    } else {
        "ACCEPT"
    };
    let hdr = match (final_stage, conflict) {
        (true, true) => {
            let n = anim.conflicts.len().max(anim.conflict_count);
            format!(" MAGI // CONFLICT: {n} FILE(S) ")
        }
        (true, false) => " MAGI // 3/3 ACCEPTED ".to_string(),
        _ => " MAGI // APPLY CONSENSUS ".to_string(),
    };
    let mut text = vec![
        ln(format!("MELCHIOR-1  [{m}]"), NEON_GREEN),
        ln(
            format!("BALTHASAR-2 [{b}]"),
            if conflict || anim.error.is_some() {
                CRIMSON
            } else {
                NEON_GREEN
            },
        ),
        ln(
            format!("CASPER-3    [{c}]"),
            if conflict { GOLD } else { NEON_GREEN },
        ),
        Line::raw(anim.summary.clone()),
    ];
    if final_stage && conflict {
        text.push(ln(
            tr(
                "You modified these files after the previous install — the kit did not overwrite them:",
                "Эти файлы вы изменили после прошлой установки — кит их не перезаписал:",
            ),
            GOLD,
        ));
        for f in anim.conflicts.iter().take(8) {
            text.push(ln(format!("  • {f}"), CRIMSON));
        }
        if anim.conflicts.len() > 8 {
            text.push(ln(
                format!("  {} {}", tr("… and", "… и ещё"), anim.conflicts.len() - 8),
                GOLD,
            ));
        }
    }
    if final_stage && !anim.overwritten.is_empty() {
        let backups_str = if anim.backups.is_empty() {
            tr("none", "нет").to_string()
        } else if anim.backups.len() <= 4 {
            anim.backups.join(", ")
        } else {
            format!(
                "{}, … (+{})",
                anim.backups[..4].join(", "),
                anim.backups.len() - 4
            )
        };
        text.push(ln(
            format!(
                "{}: {} · {}: {backups_str}",
                tr("Overwritten", "Перезаписано"),
                anim.overwritten.len(),
                tr("backups", "бэкапы")
            ),
            NEON_GREEN,
        ));
    }
    if let Some(err) = &anim.error {
        text.push(ln(format!("{}: {err}", tr("Error", "Ошибка")), CRIMSON));
    }
    if final_stage && conflict {
        text.push(ln(
            tr(
                "[Enter/Esc] Keep as is · [o] Overwrite with kit version (backup *.m-agi-bak)",
                "[Enter/Esc] Оставить как есть · [o] Перезаписать версией кита (бэкап *.m-agi-bak)",
            ),
            CYAN,
        ));
    } else {
        text.push(ln("[Enter/Esc] Close", CYAN));
    }

    let has_details =
        (final_stage && (conflict || !anim.overwritten.is_empty())) || anim.error.is_some();
    let (w, h) = if has_details {
        let w = area.width.min(88).max(area.width.min(20));
        let inner_w = w.saturating_sub(2).max(1) as usize;
        let rows: usize = text
            .iter()
            .map(|line| line.width().div_ceil(inner_w).max(1))
            .sum();
        let h = ((rows + 2) as u16).max(8).min(area.height);
        (w, h)
    } else {
        (area.width.clamp(20, 66), area.height.clamp(8, 12))
    };
    let popup = Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);
    let border = if conflict || anim.error.is_some() {
        pal.crimson
    } else {
        pal.neon_green
    };
    frame.render_widget(
        Paragraph::new(text)
            .block(theme::thick_block(hdr, border))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

fn draw_ctx_value_modal(frame: &mut Frame, area: Rect, modal: &CtxValueModal) {
    let pal = theme::palette();
    let w = area.width.saturating_sub(8).clamp(36, 68).min(area.width);
    let desired_h = (modal.choices.len() as u16 + 7).clamp(9, 16);
    let h = desired_h.min(area.height);
    let popup = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);

    let input_row = if modal.unit.is_empty() {
        format!("> {}", modal.input)
    } else {
        format!("> {} {}", modal.input, modal.unit)
    };
    let mut lines = vec![bld(modal.label.clone(), CYAN), bld(input_row, AMBER)];

    let max_rows = (h.saturating_sub(5) as usize).max(1);
    let cur = modal.cursor.min(modal.choices.len().saturating_sub(1));
    let start = cur.saturating_sub(max_rows.saturating_sub(1));
    for (idx, &val) in modal.choices.iter().enumerate().skip(start).take(max_rows) {
        let label = if modal.key == "m_agi_idle_timeout_secs" && val == 0 {
            "0 sec (unlimited)".to_string()
        } else {
            fmt_unit(val, &modal.unit)
        };
        if idx == cur {
            lines.push(Line::styled(
                format!("▸ {label}"),
                theme::bold(theme::remap_color(NEON_GREEN)),
            ));
        } else {
            lines.push(ln(format!("  {label}"), CYAN));
        }
    }

    lines.push(ln(
        tr(
            "Digits:Custom | ↑/↓:Preset | Enter:Save | Esc:Cancel",
            "Цифры:Своё | ↑/↓:Пресет | Enter:Сохранить | Esc:Отмена",
        ),
        GOLD,
    ));

    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::thick_block(
                format!(" CTX // {} ", modal.label),
                pal.amber,
            ))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

fn truncate_catalog_row(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let head: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

fn build_settings_catalog_pane(model: &UiModel) -> ForgePane {
    let Some(cat) = model.catalog_drilled else {
        let cats = CatalogCategory::all();
        let rows = cats
            .iter()
            .map(|&c| {
                let count = model.catalog.count(c);
                (
                    format!("[DIR] {} ({count})", c.label()),
                    if count > 0 { CYAN } else { STEEL },
                )
            })
            .collect();

        let updated = if model.catalog.updated_at.trim().is_empty() {
            tr("bundled", "встроенный")
        } else {
            model.catalog.updated_at.as_str()
        };
        let sel_cat = cats[model.settings_cursor.min(cats.len() - 1)];
        let desc = match sel_cat {
            CatalogCategory::Skills => tr(
                "Curated agent skills ranked by stars. Install to ~/.config/m-agi/skills/ with automatic vet_skill.py check.",
                "Подборка скиллов агента по звёздам. Установка в ~/.config/m-agi/skills/ с автопроверкой vet_skill.py.",
            ),
            CatalogCategory::Mcp => tr(
                "Model Context Protocol (MCP) servers ranked by stars. Inspect and copy ready-to-paste mcpServers JSON snippets.",
                "Серверы Model Context Protocol (MCP) по звёздам. Просмотр и копирование готового JSON mcpServers.",
            ),
            CatalogCategory::Acp => tr(
                "ACP stdio CLI agents ranked by stars. Register directly as providers in 4:MODELS.",
                "CLI-агенты ACP stdio по звёздам. Прямое добавление в провайдеры 4:MODELS.",
            ),
        };
        let mut detail = vec![
            bld(format!("{} // CATALOG", sel_cat.label()), AMBER),
            ln(
                format!(
                    "{}: {updated}  |  {}: {}",
                    tr("Updated", "Обновлён"),
                    tr("Entries", "Записей"),
                    model.catalog.count(sel_cat)
                ),
                CYAN,
            ),
            Line::raw(""),
            Line::raw(desc),
            Line::raw(""),
        ];
        if model.catalog_loading {
            detail.push(ln(
                tr(
                    "Refreshing catalog registry from GitHub...",
                    "Обновление реестра каталога с GitHub...",
                ),
                GOLD,
            ));
            detail.push(Line::raw(""));
        }
        detail.push(ln(
            tr(
                "[Enter] Open · [r] Refresh daily registry",
                "[Enter] Открыть · [r] Обновить ежедневный реестр",
            ),
            GOLD,
        ));
        return (rows, detail);
    };

    let q = model.catalog_search.as_deref().unwrap_or("");
    let items = model.catalog.items_for(cat, q);
    if items.is_empty() {
        let rows = vec![(
            tr("No matching entries", "Нет подходящих записей").to_string(),
            STEEL,
        )];
        let detail = vec![
            bld(
                format!("{} // {}", cat.label(), tr("EMPTY", "ПУСТО")),
                AMBER,
            ),
            Line::raw(tr(
                "No entries match the current filter.",
                "Нет записей, подходящих под текущий фильтр.",
            )),
            Line::raw(""),
            ln(
                tr(
                    "[/] Search  [r] Refresh  [←/Esc] Back",
                    "[/] Поиск  [r] Обновить  [←/Esc] Назад",
                ),
                GOLD,
            ),
        ];
        return (rows, detail);
    }

    let rows = items
        .iter()
        .map(|it| {
            let line = format!(
                "★ {:>5}  {} — {}",
                crate::skill_hub::format_stars(it.stars),
                it.name,
                it.summary
            );
            (truncate_catalog_row(&line, 56), CYAN)
        })
        .collect();

    let detail = items
        .get(model.settings_cursor.min(items.len() - 1))
        .map(|it| {
            let stars_badge = crate::skill_hub::format_stars(it.stars);
            let mut out = vec![Line::from(vec![
                Span::styled(it.name.clone(), theme::bold(theme::remap_color(AMBER))),
                Span::styled(
                    format!("  ★ {stars_badge}"),
                    theme::bold(theme::remap_color(GOLD)),
                ),
            ])];
            if cat == CatalogCategory::Skills && !it.group.trim().is_empty() {
                out.push(ln(
                    format!(
                        "{}: {} / {}",
                        tr("Category", "Категория"),
                        cat.label(),
                        it.group
                    ),
                    CYAN,
                ));
            } else {
                out.push(ln(
                    format!("{}: {}", tr("Category", "Категория"), cat.label()),
                    CYAN,
                ));
            }
            out.push(Line::raw(it.summary.clone()));
            out.push(ln(format!("URL: {}", it.url), STEEL));
            let tags_str = if it.tags.is_empty() {
                "—".to_string()
            } else {
                it.tags.join(", ")
            };
            out.push(ln(format!("Tags: {tags_str}"), STEEL));
            if !it.install_hint.trim().is_empty() {
                out.push(ln(
                    format!("{}: {}", tr("Hint", "Подсказка"), it.install_hint),
                    GOLD,
                ));
            }
            if cat == CatalogCategory::Mcp {
                out.push(Line::raw(""));
                out.push(bld("MCP JSON:", AMBER));
                for json_line in crate::skill_hub::format_mcp_snippet(it).lines() {
                    out.push(ln(json_line.to_string(), NEON_GREEN));
                }
            } else if cat == CatalogCategory::Acp && !it.binary.trim().is_empty() {
                let args_str = if it.args.is_empty() {
                    String::new()
                } else {
                    format!(" {}", it.args.join(" "))
                };
                out.push(ln(format!("CLI: {}{args_str}", it.binary), NEON_GREEN));
            }
            out.push(Line::raw(""));
            let action_hint = match cat {
                CatalogCategory::Skills => tr(
                    "[Enter] Install + Vet -> ~/.config/m-agi/skills/  [/] Search  [r] Refresh  [←/Esc] Back",
                    "[Enter] Установить + Vet -> ~/.config/m-agi/skills/  [/] Поиск  [r] Обновить  [←/Esc] Назад",
                ),
                CatalogCategory::Mcp => tr(
                    "[Enter] Copy JSON Snippet  [/] Search  [r] Refresh  [←/Esc] Back",
                    "[Enter] Копировать JSON  [/] Поиск  [r] Обновить  [←/Esc] Назад",
                ),
                CatalogCategory::Acp => tr(
                    "[Enter] Add ACP to 4:MODELS  [/] Search  [r] Refresh  [←/Esc] Back",
                    "[Enter] Добавить ACP в 4:MODELS  [/] Поиск  [r] Обновить  [←/Esc] Назад",
                ),
            };
            out.push(ln(action_hint, GOLD));
            out
        })
        .unwrap_or_default();

    (rows, detail)
}

/// Renders the centered interactive Skill Builder modal (`[n]` in `1:CORE` or `/new-skill`).
pub fn draw_skill_builder_modal(frame: &mut Frame, area: Rect, modal: &SkillBuilderModal) {
    let pal = theme::palette();
    let w = area.width.saturating_sub(6).clamp(54, 92).min(area.width);
    let h = 22u16.min(area.height.saturating_sub(2));
    if w < 10 || h < 5 {
        return;
    }
    let popup = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);

    let (title, border, lines) = match &modal.stage {
        SkillBuilderStage::InputIdea => {
            let mut out = vec![
                ln(
                    tr(
                        "Describe the custom skill you want to create:",
                        "Опишите идею своего скилла, который нужно создать:",
                    ),
                    CYAN,
                ),
                Line::raw(""),
                Line::styled(format!("> {}│", modal.idea), theme::bold(pal.gold)),
            ];
            if let Some(ref err) = modal.error {
                out.push(Line::raw(""));
                out.push(ln(format!("!! {err}"), CRIMSON));
            }
            out.push(Line::raw(""));
            out.push(ln(
                tr(
                    "[Enter] Generate Plan & SKILL.md · [Esc] Cancel",
                    "[Enter] Сгенерировать план и SKILL.md · [Esc] Отмена",
                ),
                NEON_GREEN,
            ));
            (
                tr(
                    " NEW SKILL // DESCRIBE IDEA ",
                    " NEW SKILL // ОПИШИТЕ ИДЕЮ ",
                ),
                pal.amber,
                out,
            )
        }
        SkillBuilderStage::Generating => {
            let mut out = vec![
                ln(
                    format!("{}: {}", tr("Idea", "Идея"), modal.idea),
                    CYAN,
                ),
                Line::raw(""),
                ln(
                    tr(
                        "Generating skill plan, folder assignment and SKILL.md (with vet_skill.py check)...",
                        "Генерация плана скилла, выбор папки и SKILL.md (с проверкой vet_skill.py)...",
                    ),
                    GOLD,
                ),
            ];
            if let Some(ref err) = modal.error {
                out.push(Line::raw(""));
                out.push(ln(format!("!! {err}"), CRIMSON));
            }
            out.push(Line::raw(""));
            out.push(ln(tr("[Esc] Cancel", "[Esc] Отмена"), STEEL));
            (
                tr(
                    " NEW SKILL // GENERATING... ",
                    " NEW SKILL // ГЕНЕРАЦИЯ... ",
                ),
                pal.purple,
                out,
            )
        }
        SkillBuilderStage::Review {
            draft,
            groups,
            group_cursor,
            editing_group,
            custom_group_input,
            error,
        } => {
            let vet_span = if draft.vet_ok {
                Span::styled("VET: PASS", theme::bold(pal.neon_green))
            } else {
                Span::styled(
                    format!("VET: BLOCKED ({})", draft.vet_note),
                    theme::bold(pal.crimson),
                )
            };
            let mut out = vec![Line::from(vec![
                Span::styled(format!("Skill: {}  ", draft.name), theme::bold(pal.amber)),
                vet_span,
            ])];

            if *editing_group {
                out.push(Line::from(vec![
                    Span::styled(
                        format!(
                            "{}: > {}│",
                            tr("New Folder", "Новая папка"),
                            custom_group_input
                        ),
                        theme::bold(pal.gold),
                    ),
                    Span::styled(
                        format!(
                            "  {}",
                            tr(
                                "[Enter] Confirm Folder · [Esc] Back",
                                "[Enter] Подтвердить папку · [Esc] Назад"
                            )
                        ),
                        theme::fg(pal.cyan),
                    ),
                ]));
            } else {
                let is_existing = groups.iter().any(|g| g.eq_ignore_ascii_case(&draft.group));
                let folder_badge = if !is_existing {
                    Span::styled(
                        format!(" ({})", tr("new folder", "новая папка")),
                        theme::fg(pal.cyan),
                    )
                } else {
                    let pos = group_cursor.saturating_add(1).min(groups.len().max(1));
                    Span::styled(
                        format!(" ({pos}/{})", groups.len().max(1)),
                        theme::fg(pal.steel),
                    )
                };
                out.push(Line::from(vec![
                    Span::styled(
                        format!("{}: < {} >", tr("Folder", "Папка"), draft.group),
                        theme::bold(pal.amber),
                    ),
                    folder_badge,
                ]));
            }

            out.push(ln(
                format!("{}: {}", tr("Description", "Описание"), draft.description),
                CYAN,
            ));
            out.push(bld(tr("Plan:", "План:"), AMBER));
            for (i, step) in draft.plan.iter().take(4).enumerate() {
                out.push(ln(format!("  {}. {step}", i + 1), STEEL));
            }
            out.push(bld(tr("Preview:", "Предпросмотр:"), AMBER));
            for preview_line in draft
                .body
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .take(4)
            {
                out.push(ln(format!("  {preview_line}"), STEEL));
            }
            if let Some(err) = error.as_ref().or(modal.error.as_ref()) {
                out.push(ln(format!("!! {err}"), CRIMSON));
            }
            out.push(ln(
                tr(
                    "[Enter / y] Create Skill · [←/→] Folder · [g] New Folder · [Esc / n] Cancel",
                    "[Enter / y] Создать скилл · [←/→] Папка · [g] Новая папка · [Esc / n] Отмена",
                ),
                GOLD,
            ));
            (
                tr(
                    " NEW SKILL // REVIEW & CONFIRM ",
                    " NEW SKILL // ПРОВЕРКА И СОХРАНЕНИЕ ",
                ),
                if draft.vet_ok {
                    pal.neon_green
                } else {
                    pal.crimson
                },
                out,
            )
        }
    };

    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::thick_block(title, border))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

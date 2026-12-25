//! Screen 5 (`5:EVOLVE`): 3-folder recursive self-improvement manager (`Accepted`, `Reversed`, `Awaiting`).

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::evolve::build_fix_card;
use crate::i18n::{active_lang, tr, UiLang};
use crate::memory::EVOLVE_SIGNAL_THRESHOLD;
use crate::{EvolutionGeneration, MutationKind};

use super::state::{
    spinner_frame, EvolveAnimModal, EvolveConfirmModal, EvolveFixAction, EvolveFolder,
    EvolveInputMode, UiModel,
};
use super::theme::{self, ThemePalette};

fn folder_visual(folder: EvolveFolder, pal: ThemePalette) -> (Color, &'static str) {
    match folder {
        EvolveFolder::Accepted => (pal.neon_green, "●"),
        EvolveFolder::Reversed => (pal.crimson, "↩"),
        EvolveFolder::Awaiting => (pal.steel, "○"),
    }
}

fn folder_subtitle(folder: EvolveFolder) -> &'static str {
    let en = match folder {
        EvolveFolder::Accepted => "Applied fixes (merged into skills and project)",
        EvolveFolder::Reversed => "Rolled back and cancelled fixes",
        EvolveFolder::Awaiting => "Awaiting decision (neither applied nor reversed)",
    };
    tr(en, folder.subtitle_ru())
}

/// Draws `5:EVOLVE`: header with folder counts, left 3-folder or fix list, right structured card, and modals.
pub fn draw_evolve(frame: &mut Frame, area: Rect, model: &UiModel) {
    let pal = theme::palette();
    let rows = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(8),
        Constraint::Length(3),
    ])
    .split(area);

    draw_status_header(frame, rows[0], model);

    let cols =
        Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)]).split(rows[1]);
    draw_left_pane(frame, cols[0], model);
    draw_right_pane(frame, cols[1], model);

    draw_footer(frame, rows[2], model, pal);

    if let Some(ref mode) = model.evolve_input {
        draw_input_modal(frame, area, mode);
    }
    if let Some(ref confirm) = model.evolve_confirm {
        draw_confirm_modal(frame, area, confirm);
    }
    if let Some(ref anim) = model.evolve_anim {
        draw_anim_modal(frame, area, anim);
    }
}

fn draw_status_header(frame: &mut Frame, rect: Rect, model: &UiModel) {
    let pal = theme::palette();
    let (sw_lbl, sw_col) = if model.evolve_enabled {
        ("[● EVOLUTION: ON]", pal.neon_green)
    } else {
        ("[○ EVOLUTION: OFF]", pal.crimson)
    };
    let acc = model.evolve_count_in_folder(EvolveFolder::Accepted);
    let rev = model.evolve_count_in_folder(EvolveFolder::Reversed);
    let aw = model.evolve_count_in_folder(EvolveFolder::Awaiting);

    let mut spans = vec![
        Span::styled(sw_lbl, theme::badge(sw_col)),
        Span::raw("  "),
        Span::styled(format!("Accepted: {acc}"), theme::bold(pal.neon_green)),
        Span::styled(" · ", theme::fg(pal.steel)),
        Span::styled(format!("Reversed: {rev}"), theme::bold(pal.crimson)),
        Span::styled(" · ", theme::fg(pal.steel)),
        Span::styled(format!("Awaiting: {aw}"), theme::fg(pal.steel)),
    ];
    if model.has_evolve_attention() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled("[!]", theme::badge(pal.gold)));
    }
    if model.evolve_running {
        spans.push(Span::styled(
            format!(
                "   {} {}",
                spinner_frame(model.anim_tick),
                model.evolve_phase
            ),
            Style::default().fg(pal.purple).add_modifier(Modifier::BOLD),
        ));
    } else {
        let crumb = match model.evolve_drilled {
            Some(folder) => format!("   {}: {}", tr("Folder", "Папка"), folder.title()),
            None => tr("   Folders", "   Папки").to_string(),
        };
        spans.push(Span::styled(crumb, theme::fg(pal.cyan)));
    }

    let hdr = Paragraph::new(Line::from(spans)).block(theme::thick_block(
        " M-AGI // 5:EVOLVE ",
        if model.evolve_enabled {
            pal.neon_green
        } else {
            pal.crimson
        },
    ));
    frame.render_widget(hdr, rect);
}

fn draw_left_pane(frame: &mut Frame, rect: Rect, model: &UiModel) {
    match model.evolve_drilled {
        None => draw_folders_list(frame, rect, model),
        Some(folder) => draw_folder_fixes(frame, rect, model, folder),
    }
}

fn draw_folders_list(frame: &mut Frame, rect: Rect, model: &UiModel) {
    let pal = theme::palette();
    let acc = model.evolve_count_in_folder(EvolveFolder::Accepted);
    let rev = model.evolve_count_in_folder(EvolveFolder::Reversed);
    let aw = model.evolve_count_in_folder(EvolveFolder::Awaiting);

    let rows_meta = [
        (
            format!("1) [Accepted]  {} ({acc})", tr("Applied", "Применённые")),
            if acc > 0 { pal.neon_green } else { pal.steel },
            false,
        ),
        (
            format!("2) [Reversed]  {} ({rev})", tr("Reversed", "Откатанные")),
            if rev > 0 { pal.crimson } else { pal.steel },
            false,
        ),
        (
            format!("3) [Awaiting]  {} ({aw})", tr("Awaiting", "Ожидают")),
            pal.steel,
            aw > 0,
        ),
    ];

    let selected = model.evolve_folder_cursor.min(EvolveFolder::ALL.len() - 1);
    let items: Vec<ListItem<'static>> = rows_meta
        .into_iter()
        .enumerate()
        .map(|(idx, (text, fg, show_bang))| {
            let is_sel = idx == selected;
            let prefix = if is_sel {
                Span::styled(
                    "▸ ",
                    Style::default().fg(pal.gold).add_modifier(Modifier::BOLD),
                )
            } else {
                Span::raw("  ")
            };
            let label_style = if is_sel {
                Style::default().fg(fg).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(fg)
            };
            let mut line_spans = vec![prefix, Span::styled(text, label_style)];
            if show_bang {
                line_spans.push(Span::styled(
                    " [!]",
                    Style::default().fg(pal.gold).add_modifier(Modifier::BOLD),
                ));
            }
            ListItem::new(Line::from(line_spans))
        })
        .collect();

    let mut state = ListState::default().with_selected(Some(selected));
    let list = List::new(items).block(theme::thick_block(
        tr(
            " EVOLVE FOLDERS [↑↓:SELECT · Enter/→:OPEN · 1-3] ",
            " EVOLVE FOLDERS [↑↓:ВЫБОР · Enter/→:ОТКРЫТЬ · 1-3] ",
        ),
        pal.cyan,
    ));
    frame.render_stateful_widget(list, rect, &mut state);
}

fn draw_folder_fixes(frame: &mut Frame, rect: Rect, model: &UiModel, folder: EvolveFolder) {
    let pal = theme::palette();
    let vis = model.visible_evolve_generations();
    let block_title = format!(
        " {} [Enter:APPLY · R:REVERSE · Esc/←:{}] ",
        folder.title(),
        tr("FOLDERS", "ПАПКИ")
    );
    let border_col = folder_visual(folder, pal).0;

    if vis.is_empty() {
        let empty_msg = match active_lang() {
            UiLang::En => format!("Folder {} is empty.", folder.title()),
            UiLang::Ru => format!("В папке {} пока пусто.", folder.title()),
        };
        let empty = vec![
            Line::styled(empty_msg, theme::bold(pal.gold)),
            Line::raw(""),
            Line::styled(
                tr("[Esc / ←] Back to folders", "[Esc / ←] Вернуться к папкам"),
                theme::fg(pal.cyan),
            ),
            Line::styled(
                tr(
                    "[n] Synthesize fix · [g] Set goal",
                    "[n] Синтезировать правку · [g] Задать цель",
                ),
                theme::fg(pal.steel),
            ),
        ];
        let p = Paragraph::new(empty)
            .block(theme::thick_block(block_title, border_col))
            .wrap(Wrap { trim: false });
        frame.render_widget(p, rect);
        return;
    }

    let selected = model.evolve_cursor.min(vis.len().saturating_sub(1));
    let items: Vec<ListItem<'static>> = vis
        .iter()
        .enumerate()
        .map(|(idx, g)| format_fix_row(idx == selected, g, pal))
        .collect();
    let mut state = ListState::default().with_selected(Some(selected));
    let list = List::new(items).block(theme::thick_block(block_title, border_col));
    frame.render_stateful_widget(list, rect, &mut state);
}

fn format_fix_row(is_sel: bool, g: &EvolutionGeneration, pal: ThemePalette) -> ListItem<'static> {
    let card = build_fix_card(g);
    let live_folder = EvolveFolder::for_status(g.status);
    let (row_color, icon) = folder_visual(live_folder, pal);
    let label = format!("{icon} {}", card.short_title);
    if is_sel {
        ListItem::new(Line::from(vec![
            Span::styled(
                "▸ ",
                Style::default().fg(pal.gold).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                label,
                Style::default()
                    .fg(row_color)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            ),
        ]))
    } else {
        ListItem::new(Line::from(vec![
            Span::raw("  "),
            Span::styled(label, Style::default().fg(row_color)),
        ]))
    }
}

fn draw_right_pane(frame: &mut Frame, rect: Rect, model: &UiModel) {
    match model.evolve_drilled {
        None => draw_folder_overview(frame, rect, model),
        Some(folder) => draw_fix_card_pane(frame, rect, model, folder),
    }
}

fn draw_folder_overview(frame: &mut Frame, rect: Rect, model: &UiModel) {
    let pal = theme::palette();
    let w = rect.width.saturating_sub(4).max(20) as usize;
    let folder = EvolveFolder::ALL[model.evolve_folder_cursor.min(2)];
    let items: Vec<&EvolutionGeneration> = model
        .evolve_generations
        .iter()
        .filter(|g| EvolveFolder::for_status(g.status) == folder)
        .collect();
    let (border_col, icon) = folder_visual(folder, pal);

    let mut doc = format!("## {}\n{}\n\n", folder.title(), folder_subtitle(folder));
    if items.is_empty() {
        doc.push_str(tr("List is empty.\n\n", "Список пуст.\n\n"));
        if folder == EvolveFolder::Awaiting
            && model.evolve_pending_signals >= EVOLVE_SIGNAL_THRESHOLD
        {
            doc.push_str(tr(
                "> [!IMPORTANT] Session signals ready — press [n] or [g] to draft a proposal in Awaiting.\n\n",
                "> [!IMPORTANT] Готов материал по сессии — нажми [n] или [g], чтобы сформировать предложение в Awaiting.\n\n",
            ));
        }
    } else {
        for g in items.iter().take(8) {
            let card = build_fix_card(g);
            let first_why = card.why.lines().next().unwrap_or("").trim();
            doc.push_str(&format!(
                "- {icon} **{}** — {first_why}\n",
                card.short_title
            ));
        }
        doc.push('\n');
    }
    doc.push_str(tr(
        "---\n\n`Enter` inside a folder applies a fix (green), `R` reverses a fix (red), gray means not yet applied or reversed.\n",
        "---\n\n`Enter` внутри папки — применить правку (зелёный), `R` — откатить правку (красный), серый — ещё не применена и не откатана.\n",
    ));

    let lines = super::markdown::render_markdown(&doc, " ", w);
    let p = Paragraph::new(lines)
        .block(theme::thick_block(
            format!(" {} // {} ", folder.title(), tr("OVERVIEW", "ОБЗОР")),
            border_col,
        ))
        .wrap(Wrap { trim: false })
        .scroll((model.evolve_scroll, 0));
    frame.render_widget(p, rect);
}

fn draw_fix_card_pane(frame: &mut Frame, rect: Rect, model: &UiModel, folder: EvolveFolder) {
    let pal = theme::palette();
    let w = rect.width.saturating_sub(4).max(20) as usize;
    let vis = model.visible_evolve_generations();
    let Some(&g) = vis.get(model.evolve_cursor.min(vis.len().saturating_sub(1))) else {
        let doc = match active_lang() {
            UiLang::En => format!(
                "## {}\n{}\n\nList is empty.\n\n- Press **[Esc / ←]** to return to folders.\n- Press **[n]** or **[g]** to synthesize a new fix.\n",
                folder.title(),
                folder_subtitle(folder)
            ),
            UiLang::Ru => format!(
                "## {}\n{}\n\nСписок пуст.\n\n- Нажми **[Esc / ←]**, чтобы вернуться к папкам.\n- Нажми **[n]** или **[g]**, чтобы синтезировать новую правку.\n",
                folder.title(),
                folder_subtitle(folder)
            ),
        };
        let p = Paragraph::new(super::markdown::render_markdown(&doc, " ", w))
            .block(theme::thick_block(
                format!(" {} // {} ", folder.title(), tr("CARD", "КАРТОЧКА")),
                folder_visual(folder, pal).0,
            ))
            .wrap(Wrap { trim: false })
            .scroll((model.evolve_scroll, 0));
        frame.render_widget(p, rect);
        return;
    };

    let card = build_fix_card(g);
    let live_f = EvolveFolder::for_status(g.status);
    let (border_col, _) = folder_visual(live_f, pal);
    let status_lbl = match live_f {
        EvolveFolder::Accepted => tr("ACCEPTED (APPLIED)", "ACCEPTED (ПРИМЕНЕНА)"),
        EvolveFolder::Reversed => tr("REVERSED (ROLLED BACK)", "REVERSED (ОТКАТАНА)"),
        EvolveFolder::Awaiting => tr("AWAITING (NOT APPLIED)", "AWAITING (НЕ ПРИМЕНЕНА)"),
    };
    let skills_md = if card.skills.is_empty() {
        tr("- (none specified)", "- (не указано)").to_string()
    } else {
        card.skills
            .iter()
            .map(|s| format!("- `{s}`"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let fence = if g.kind == MutationKind::CodePatch {
        "diff"
    } else {
        "text"
    };
    let mut doc = match active_lang() {
        UiLang::En => format!(
            "## {}\nStatus: **{status_lbl}**\n\n### Why this change is needed\n{}\n\n### Affected skills\n{skills_md}\n\n### Example: before vs after\n**Before:**\n```{fence}\n{}\n```\n\n**After:**\n```{fence}\n{}\n```\n",
            card.short_title,
            card.why.trim(),
            card.before_example.trim_end(),
            card.after_example.trim_end(),
        ),
        UiLang::Ru => format!(
            "## {}\nСтатус: **{status_lbl}**\n\n### Почему надо сделать изменение\n{}\n\n### В каких скиллах\n{skills_md}\n\n### Пример: как было до и как станет после\n**Как было до:**\n```{fence}\n{}\n```\n\n**Как станет после:**\n```{fence}\n{}\n```\n",
            card.short_title,
            card.why.trim(),
            card.before_example.trim_end(),
            card.after_example.trim_end(),
        ),
    };
    if !g.gate_passed {
        doc.push_str(&format!(
            "\n> [!WARNING] {}: {}\n",
            tr("Safety gate blocked", "Блокировка безопасности"),
            g.gate_report
        ));
    }

    let lines = super::markdown::render_markdown(&doc, " ", w);
    let p = Paragraph::new(lines)
        .block(theme::thick_block(
            format!(" {} [PgUp/PgDn:SCROLL] ", card.short_title),
            border_col,
        ))
        .wrap(Wrap { trim: false })
        .scroll((model.evolve_scroll, 0));
    frame.render_widget(p, rect);
}

fn draw_footer(frame: &mut Frame, rect: Rect, model: &UiModel, pal: ThemePalette) {
    let line = if model.evolve_drilled.is_none() {
        Line::from(vec![
            Span::styled(" [Enter/→] ", theme::bold(pal.neon_green)),
            Span::styled(tr("Open · ", "Открыть · "), theme::fg(pal.steel)),
            Span::styled("[1-3] ", theme::bold(pal.cyan)),
            Span::styled(tr("Folder · ", "Папка · "), theme::fg(pal.steel)),
            Span::styled("[Space] ", theme::bold(pal.amber)),
            Span::styled("ON/OFF · ", theme::fg(pal.steel)),
            Span::styled("[n] ", theme::bold(pal.gold)),
            Span::styled(tr("Synthesize · ", "Синтез · "), theme::fg(pal.steel)),
            Span::styled("[g] ", theme::bold(pal.cyan)),
            Span::styled(tr("Goal · ", "Цель · "), theme::fg(pal.steel)),
            Span::styled("[Esc] ", theme::bold(pal.crimson)),
            Span::styled(tr("Chat", "Чат"), theme::fg(pal.steel)),
        ])
    } else {
        Line::from(vec![
            Span::styled(" [Enter] ", theme::bold(pal.neon_green)),
            Span::styled("Apply (YES/NO) · ", theme::fg(pal.steel)),
            Span::styled("[R] ", theme::bold(pal.crimson)),
            Span::styled("Reverse (YES/NO) · ", theme::fg(pal.steel)),
            Span::styled("[Esc/←] ", theme::bold(pal.cyan)),
            Span::styled(tr("Folders · ", "Папки · "), theme::fg(pal.steel)),
            Span::styled("[e] ", theme::bold(pal.gold)),
            Span::styled(tr("Edit · ", "Изменить · "), theme::fg(pal.steel)),
            Span::styled("[d] ", theme::bold(pal.crimson)),
            Span::styled(tr("Delete · ", "Удалить · "), theme::fg(pal.steel)),
            Span::styled("[Space] ", theme::bold(pal.amber)),
            Span::styled("ON/OFF", theme::fg(pal.steel)),
        ])
    };
    let footer =
        Paragraph::new(vec![line]).block(theme::thick_block(" EVOLVE CONTROLS ", pal.amber));
    frame.render_widget(footer, rect);
}

fn draw_input_modal(frame: &mut Frame, area: Rect, mode: &EvolveInputMode) {
    let w = area.width.saturating_sub(8).clamp(32, 92);
    let h = 7u16.min(area.height.saturating_sub(2));
    if h < 5 || area.width < 36 {
        return;
    }
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let rect = Rect::new(x, y, w, h);
    frame.render_widget(Clear, rect);

    let (title, hint, buf) = match mode {
        EvolveInputMode::EditPayload { gen_id, buffer } => (
            match active_lang() {
                UiLang::En => {
                    format!(" EDIT GEN #{gen_id:02} [ENTER:RE-VET WITH GATES & SAVE · ESC:CANCEL] ")
                }
                UiLang::Ru => format!(
                    " EDIT GEN #{gen_id:02} [ENTER:ПЕРЕПРОВЕРИТЬ ГЕЙТАМИ И СОХРАНИТЬ · ESC:ОТМЕНА] "
                ),
            },
            tr(
                "New rule / generation instruction text:",
                "Новый текст правила / инструкции поколения:",
            ),
            buffer.as_str(),
        ),
        EvolveInputMode::RunGoal { buffer } => (
            tr(
                " RUN EVOLUTION [ENTER:START · ESC:CANCEL] ",
                " RUN EVOLUTION [ENTER:СТАРТ · ESC:ОТМЕНА] ",
            )
            .to_string(),
            tr(
                "Enter `[1..5] <goal>` (e.g. `2 speed up stream parsing`):",
                "Введите `[1..5] <цель>` (например `2 ускорить парсинг стрима`):",
            ),
            buffer.as_str(),
        ),
        EvolveInputMode::ForkChild { parent_id, buffer } => (
            match active_lang() {
                UiLang::En => {
                    format!(" FORK CHILD FROM GEN #{parent_id:02} [ENTER:START · ESC:CANCEL] ")
                }
                UiLang::Ru => {
                    format!(" FORK CHILD FROM GEN #{parent_id:02} [ENTER:СТАРТ · ESC:ОТМЕНА] ")
                }
            },
            tr(
                "What to improve relative to the parent generation:",
                "Что улучшить относительно родительского поколения:",
            ),
            buffer.as_str(),
        ),
    };
    let pal = theme::palette();
    let modal = Paragraph::new(vec![
        Line::styled(hint, theme::fg(pal.steel)),
        Line::raw(""),
        Line::styled(format!("> {buf}_"), theme::bold(pal.amber)),
    ])
    .block(theme::thick_block(title, pal.gold))
    .wrap(Wrap { trim: false });
    frame.render_widget(modal, rect);
}

fn draw_confirm_modal(frame: &mut Frame, area: Rect, confirm: &EvolveConfirmModal) {
    let w = area.width.saturating_sub(8).clamp(36, 68);
    let h = 8u16.min(area.height.saturating_sub(2));
    if h < 6 || area.width < 40 {
        return;
    }
    let rect = Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + (area.height.saturating_sub(h)) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, rect);

    let pal = theme::palette();
    let (question, border_col, title) = match confirm.action {
        EvolveFixAction::Apply => (
            "Apply evolved fix?",
            pal.neon_green,
            " CONFIRM // APPLY FIX ",
        ),
        EvolveFixAction::Reverse => (
            "Reverse evolved fix?",
            pal.crimson,
            " CONFIRM // REVERSE FIX ",
        ),
    };
    let yes_style = if confirm.choice_yes {
        theme::badge(border_col)
    } else {
        theme::fg(pal.steel)
    };
    let no_style = if confirm.choice_yes {
        theme::fg(pal.steel)
    } else {
        theme::badge(pal.amber)
    };

    let lines = vec![
        Line::styled(question, theme::bold(border_col)),
        Line::styled(confirm.short_title.clone(), theme::bold(pal.gold)),
        Line::raw(""),
        Line::from(vec![
            Span::raw("  "),
            Span::styled(" [ YES ] ", yes_style),
            Span::raw("   "),
            Span::styled(" [ NO ] ", no_style),
        ]),
        Line::styled(
            tr(
                "[←/→/Tab] Select · [Enter] Confirm · [Y/N/Esc]",
                "[←/→/Tab] Выбор · [Enter] Подтвердить · [Y/N/Esc]",
            ),
            theme::fg(pal.steel),
        ),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::thick_block(title, border_col))
            .wrap(Wrap { trim: false }),
        rect,
    );
}

fn draw_anim_modal(frame: &mut Frame, area: Rect, anim: &EvolveAnimModal) {
    let w = area.width.saturating_sub(8).clamp(36, 68);
    let h = 9u16.min(area.height.saturating_sub(2));
    if h < 7 || area.width < 40 {
        return;
    }
    let rect = Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + (area.height.saturating_sub(h)) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, rect);

    let pal = theme::palette();
    if let Some(ref err) = anim.error {
        let lines = vec![
            Line::styled(anim.short_title.clone(), theme::bold(pal.gold)),
            Line::styled(
                format!("{}: {err}", tr("Error", "Ошибка")),
                theme::fg(pal.crimson),
            ),
            Line::raw(""),
            Line::styled(
                tr(
                    "[Enter / Esc / Space] Close",
                    "[Enter / Esc / Space] Закрыть",
                ),
                theme::fg(pal.cyan),
            ),
        ];
        frame.render_widget(
            Paragraph::new(lines)
                .block(theme::thick_block(" EVOLVE // ERROR ", pal.crimson))
                .wrap(Wrap { trim: false }),
            rect,
        );
        return;
    }

    let (accent, verb, title) = match anim.action {
        EvolveFixAction::Apply => (pal.neon_green, "APPLYING FIX", " EVOLVE // APPLY "),
        EvolveFixAction::Reverse => (pal.crimson, "REVERSING FIX", " EVOLVE // REVERSE "),
    };
    let (filled, pct) = match anim.stage {
        0 | 1 => (6usize, "33 %"),
        2 => (12usize, "66 %"),
        _ => (18usize, "100 % — DONE"),
    };
    let bar = format!("[{}{}] {pct}", "█".repeat(filled), "░".repeat(18 - filled));

    let s1 = tr("✓ Verifying fix", "✓ Проверка правки");
    let s2 = if anim.stage >= 2 {
        tr(
            "✓ Updating skills and state",
            "✓ Обновление скиллов и состояния",
        )
    } else {
        tr(
            "… Updating skills and state",
            "… Обновление скиллов и состояния",
        )
    };
    let s3_line = if anim.stage >= 3 {
        Line::from(vec![
            Span::styled("✓ ", theme::bold(accent)),
            Span::styled("DONE", theme::bold(accent)),
            Span::styled("  [Enter / Esc / Space]", theme::fg(pal.steel)),
        ])
    } else {
        Line::styled(tr("… Finalizing", "… Завершение"), theme::fg(pal.steel))
    };

    let lines = vec![
        Line::styled(
            format!("{verb}: {}", anim.short_title),
            theme::bold(pal.gold),
        ),
        Line::styled(bar, theme::bold(accent)),
        Line::styled(s1, theme::fg(accent)),
        Line::styled(
            s2,
            theme::fg(if anim.stage >= 2 { accent } else { pal.steel }),
        ),
        s3_line,
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .block(theme::thick_block(title, accent))
            .wrap(Wrap { trim: false }),
        rect,
    );
}

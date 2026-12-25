//! Screen 1: Live multi-provider chat HUD with collapsible `[IMAGE_N]` / `[PASTE_N]` chips,
//! exact visual-row wrapping, multi-page mouse selection, and Tier-1/2/3 context telemetry.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph};
use ratatui::Frame;
use unicode_width::UnicodeWidthChar;

use crate::media::format_byte_size;
use crate::{ActivityEvent, ActivityKind, PlanStepStatus, SubagentStatus};

use super::shortcuts::ChatAction;
use super::state::{spinner_frame, ChipPayload, InlineChip, UiModel};
use super::theme::{self, ThemePalette};

struct TaggedLine {
    line: Line<'static>,
    chip_token: Option<String>,
}

struct VisualRow {
    line: Line<'static>,
    plain: String,
    chip_token: Option<String>,
}

/// Draws the interactive chat transcript, session bar, collapsible chips, telemetry strip, and input prompt.
pub fn draw_chat(frame: &mut Frame, area: Rect, model: &UiModel) {
    let ThemePalette {
        amber,
        neon_green,
        cyan,
        crimson,
        gold,
        purple,
        steel,
        dark_bg,
        ..
    } = theme::palette();

    let shell_mode = model.is_shell_mode();
    let raw_lines: Vec<&str> = model.input_buffer.split('\n').collect();
    let visible_input_rows = (raw_lines.len() as u16).clamp(1, 6);
    let vis_n = visible_input_rows as usize;
    let byte_cur = model.effective_input_cursor();
    let (cur_line, cur_col_bytes) =
        super::input_edit::cursor_line_and_byte_offset(&model.input_buffer, byte_cur);
    let scroll_off = if cur_line < vis_n {
        0
    } else {
        (cur_line + 1 - vis_n).min(raw_lines.len().saturating_sub(vis_n))
    };
    let input_box_h = visible_input_rows + 2;
    let input_chips: Vec<&InlineChip> = model
        .chips
        .iter()
        .filter(|c| model.input_buffer.contains(&c.token))
        .collect();
    let mut drawer_lines: Vec<(Line<'static>, Option<String>)> = Vec::new();
    let mut pill_spans: Vec<Span<'static>> = Vec::new();
    let mut pill_ranges: Vec<(u16, u16, String)> = Vec::new();
    if !input_chips.is_empty() {
        let mut x_col: u16 = 1;
        pill_spans.push(Span::raw(" "));
        for chip in &input_chips {
            let lbl = chip_badge_label(chip);
            let w = lbl
                .chars()
                .map(|c| c.width().unwrap_or(1) as u16)
                .sum::<u16>();
            let st = if chip.expanded {
                theme::badge(amber)
            } else {
                theme::badge(cyan)
            };
            pill_spans.push(Span::styled(lbl, st));
            pill_ranges.push((x_col, x_col + w, chip.token.clone()));
            pill_spans.push(Span::raw(" "));
            x_col += w + 1;

            if chip.expanded {
                let collapse_hint = crate::i18n::tr("click: collapse", "клик: свернуть");
                match &chip.payload {
                    ChipPayload::Image(att) => {
                        drawer_lines.push((
                            Line::styled(
                                format!(
                                    "  ▾ {} -> {} ({}, {}) [{collapse_hint}]",
                                    chip.token,
                                    att.path,
                                    att.mime_type,
                                    format_byte_size(att.byte_len)
                                ),
                                Style::default().fg(gold).add_modifier(Modifier::BOLD),
                            ),
                            Some(chip.token.clone()),
                        ));
                    }
                    ChipPayload::Paste {
                        text,
                        line_count,
                        byte_len,
                    } => {
                        let lines_lbl = crate::i18n::tr("lines", "строк");
                        drawer_lines.push((
                            Line::styled(
                                format!(
                                    "  ▾ {} ({line_count} {lines_lbl} · {}) [{collapse_hint}]",
                                    chip.token,
                                    format_byte_size(*byte_len)
                                ),
                                Style::default().fg(gold).add_modifier(Modifier::BOLD),
                            ),
                            Some(chip.token.clone()),
                        ));
                        for l in text.lines().take(8) {
                            drawer_lines.push((
                                Line::styled(format!("    │ {l}"), Style::default().fg(cyan)),
                                None,
                            ));
                        }
                        if *line_count > 8 {
                            let rem = line_count - 8;
                            let more_txt = if crate::i18n::active_lang() == crate::i18n::UiLang::En
                            {
                                format!("    │ … {rem} more lines …")
                            } else {
                                format!("    │ … ещё {rem} строк …")
                            };
                            drawer_lines
                                .push((Line::styled(more_txt, Style::default().fg(steel)), None));
                        }
                    }
                }
            }
        }
        pill_spans.push(Span::styled(
            crate::i18n::tr(" (click / Ctrl+E: expand)", " (клик / Ctrl+E: развернуть)"),
            Style::default().fg(steel),
        ));
    }

    let extra_chip_rows = if input_chips.is_empty() {
        0u16
    } else {
        (1 + drawer_lines.len() as u16).min(area.height.saturating_sub(6 + input_box_h))
    };

    let chunks = Layout::vertical([
        Constraint::Min(5),                  // chunks[0]: CHAT window
        Constraint::Length(extra_chip_rows), // chunks[1]: Collapsible chip drawer
        Constraint::Length(input_box_h), // chunks[2]: INPUT / $ SHELL box (top border holds telemetry)
        Constraint::Length(1),           // chunks[3]: SESSIONS bar AT THE VERY BOTTOM UNDER INPUT!
    ])
    .split(area);

    let effective_spec = model.effective_chat_provider_spec();
    let active_spec = model.config.resolve_provider_spec(effective_spec);
    let win = active_spec.as_ref().map_or(200_000, |p| p.context_window);
    let (active_pid, active_mdl) = active_spec.map_or_else(
        || (effective_spec.to_string(), "unset".to_string()),
        |p| (p.id, p.model),
    );
    let chat_block = if shell_mode {
        let short_target = super::forge_view::shorten_path_display(&model.bridge_state.target, 38);
        let chat_title = if model.shell_running {
            format!(" $ SHELL EXEC [RUNNING... · Esc:STOP] // {short_target} ")
        } else {
            format!(" $ SHELL MODE [LOCAL BASH] // {short_target} ")
        };
        theme::thick_block(chat_title, neon_green)
    } else {
        theme::thick_block(format!(" CHAT // {active_pid} · {active_mdl} "), cyan)
    };
    let chat_inner = chat_block.inner(chunks[0]);
    frame.render_widget(Clear, chunks[0]);
    frame.render_widget(chat_block, chunks[0]);

    let threshold = model.bridge_state.risk_threshold();
    let mut logical: Vec<TaggedLine> = Vec::new();
    if model.last_risk_pct >= threshold {
        logical.push(TaggedLine {
            line: Line::styled(
                format!(
                    "!! MAGI RISK GATE TRIGGERED ({} % >= {} %) — CONSENSUS RECOMMENDED !!",
                    model.last_risk_pct, threshold
                ),
                Style::default().fg(crimson).add_modifier(Modifier::BOLD),
            ),
            chip_token: None,
        });
    }
    let think_key = model
        .shortcuts
        .binding_for(ChatAction::ToggleThinking)
        .display();
    let mut rendered_live_header = false;
    if model.chat_log.is_empty() && !model.streaming {
        logical.push(TaggedLine {
            line: Line::styled(
                "No turns yet. Type a prompt or /magi <task> to convene the 3-node council.",
                Style::default().fg(steel),
            ),
            chip_token: None,
        });
    } else {
        let content_w = chat_inner.width.saturating_sub(2).max(20) as usize;
        let has_live_header = !model.live_plan_steps.is_empty()
            || !model.live_subagents.is_empty()
            || !model.live_activities.is_empty();
        let active_stream_idx = if model.streaming {
            model.chat_log.iter().rposition(|(spk, _, _)| {
                !matches!(
                    spk.as_str(),
                    "USER"
                        | "SYSTEM"
                        | "CTX"
                        | "HELP"
                        | "RECALL"
                        | "ERROR"
                        | "EVOLVE"
                        | "M-AGI"
                        | "CLIPBOARD"
                ) && !spk.starts_with("TOOL")
            })
        } else {
            None
        };
        for (idx, (speaker, body, color)) in model.chat_log.iter().enumerate() {
            if !logical.is_empty() {
                logical.push(TaggedLine {
                    line: Line::raw(""),
                    chip_token: None,
                });
            }
            let spk_col = theme::remap_color(*color);
            logical.push(TaggedLine {
                line: Line::from(vec![Span::styled(
                    format!("◈ [{speaker}]"),
                    Style::default().fg(spk_col).add_modifier(Modifier::BOLD),
                )]),
                chip_token: None,
            });
            let is_active_stream_slot = active_stream_idx == Some(idx);
            if is_active_stream_slot {
                rendered_live_header = true;
                append_live_progress_header(&mut logical, model);
            }
            if model.show_thinking {
                if let Some(thought_txt) = model
                    .chat_thoughts
                    .get(&idx)
                    .filter(|t| !t.trim().is_empty())
                {
                    append_thinking_block(&mut logical, thought_txt, &think_key, 40);
                }
            }
            if !body.trim().is_empty() {
                if is_active_stream_slot && has_live_header {
                    logical.push(TaggedLine {
                        line: Line::raw(""),
                        chip_token: None,
                    });
                }
                append_message_with_chips(&mut logical, body, content_w, &model.chips);
            }
        }
    }

    if model.streaming {
        if !rendered_live_header {
            append_live_progress_header(&mut logical, model);
        }
        let spinner = spinner_frame(model.anim_tick);
        let secs = model.stream_elapsed_tenths / 10;
        let tenths = model.stream_elapsed_tenths % 10;
        let action = sanitize_single_line(model.live_action_summary.trim());
        let thought = model
            .live_thought
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(sanitize_single_line);
        let has_active_tool = model.live_activities.iter().any(|a| !a.finished);
        let summary = if has_active_tool && !action.is_empty() {
            action
        } else if let Some(t) = thought.filter(|t| !t.trim().is_empty()) {
            t
        } else if !action.is_empty() {
            action
        } else {
            crate::i18n::tr("waiting for model response...", "ожидание ответа модели...")
                .to_string()
        };
        let hint_txt = if model.show_thinking {
            format!("  [{think_key}: {}]", crate::i18n::tr("hide", "скрыть"))
        } else {
            format!("  [{think_key}: thinking]")
        };
        logical.push(TaggedLine {
            line: Line::from(vec![
                Span::styled(
                    format!("  {spinner} THINKING [{secs}.{tenths}s] — "),
                    Style::default().fg(purple).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    summary,
                    Style::default().fg(cyan).add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    hint_txt,
                    Style::default().fg(steel).add_modifier(Modifier::DIM),
                ),
            ]),
            chip_token: None,
        });
        if model.show_thinking {
            if !model.live_thinking_full.trim().is_empty() {
                append_thinking_block(&mut logical, &model.live_thinking_full, &think_key, 18);
            } else {
                let notice = if model
                    .effective_chat_provider()
                    .is_some_and(|p| p.id == "agy")
                    && model.live_thinking_tokens == 0
                {
                    crate::i18n::tr(
                        "  │ (agy CLI hides raw thought text — thinking_tokens count appears on completion)",
                        "  │ (agy CLI скрывает текст размышлений — счётчик thinking_tokens появится после ответа)",
                    )
                    .to_string()
                } else if model.live_thinking_tokens > 0 {
                    format!(
                        "  │ ({} {} thinking tok)",
                        crate::i18n::tr("hidden by provider:", "скрыто провайдером:"),
                        model.live_thinking_tokens
                    )
                } else {
                    crate::i18n::tr(
                        "  │ (waiting for thinking tokens from model...)",
                        "  │ (ожидание thinking-токенов от модели...)",
                    )
                    .to_string()
                };
                logical.push(TaggedLine {
                    line: Line::from(Span::styled(
                        notice,
                        Style::default()
                            .fg(steel)
                            .add_modifier(Modifier::DIM | Modifier::ITALIC),
                    )),
                    chip_token: None,
                });
            }
        }
        if model.stream_elapsed_tenths >= 8 {
            logical.push(TaggedLine {
                line: Line::from(Span::styled(
                    format!("  {}", streaming_contextual_tip(model)),
                    Style::default()
                        .fg(steel)
                        .add_modifier(Modifier::DIM | Modifier::ITALIC),
                )),
                chip_token: None,
            });
        }
    }

    let inner_w = (chat_inner.width as usize).max(1);
    let inner_h = chat_inner.height as usize;
    let mut visual_rows: Vec<VisualRow> = Vec::with_capacity(logical.len());
    for tl in logical {
        visual_rows.extend(wrap_tagged_line(tl, inner_w));
    }

    let total_rows = visual_rows.len();
    let max_scroll = total_rows.saturating_sub(inner_h).min(u16::MAX as usize) as u16;
    let effective_scroll = if model.chat_follow_tail {
        max_scroll
    } else {
        model.chat_scroll.min(max_scroll)
    };

    let sel_range = match (model.chat_sel_anchor, model.chat_sel_head) {
        (Some(a), Some(b)) if a != b => Some(if a <= b { (a, b) } else { (b, a) }),
        _ => None,
    };
    let sel_style = Style::default()
        .fg(dark_bg)
        .bg(cyan)
        .add_modifier(Modifier::BOLD);

    let start_idx = effective_scroll as usize;
    let end_idx = (start_idx + inner_h).min(total_rows);
    let mut visible_lines: Vec<Line<'static>> =
        Vec::with_capacity(end_idx.saturating_sub(start_idx));
    for (offset, vrow) in visual_rows[start_idx..end_idx].iter().enumerate() {
        let abs_row = start_idx + offset;
        if let Some((s_pos, e_pos)) = sel_range {
            if abs_row >= s_pos.0 && abs_row <= e_pos.0 {
                let char_len = vrow.plain.chars().count();
                let c0 = if abs_row == s_pos.0 {
                    s_pos.1.min(char_len)
                } else {
                    0
                };
                let c1 = if abs_row == e_pos.0 {
                    e_pos.1.min(char_len)
                } else {
                    char_len
                };
                visible_lines.push(apply_row_selection(&vrow.line, c0, c1, sel_style));
                continue;
            }
        }
        visible_lines.push(vrow.line.clone());
    }

    if chat_inner.width > 0 && chat_inner.height > 0 {
        frame.render_widget(Paragraph::new(visible_lines), chat_inner);
    }

    let mut session_spans: Vec<Span<'static>> = Vec::new();
    let mut session_hits: Vec<(u16, u16, u16, super::state::SessionBarHit)> = Vec::new();
    let mut x_col: u16 = 0;
    for (idx, slot) in model.sessions.iter().enumerate() {
        let num = idx + 1;
        let label = format!(" #{num}: {} ", slot.title);
        let style = if idx == model.active_session_idx {
            theme::badge(if shell_mode { neon_green } else { amber })
        } else if slot.shell_running {
            Style::default().fg(neon_green).add_modifier(Modifier::BOLD)
        } else if slot.streaming {
            Style::default().fg(cyan).add_modifier(Modifier::BOLD)
        } else if slot.attention != super::state::SessionAttention::None {
            let badge_col = if slot.attention == super::state::SessionAttention::Error {
                crimson
            } else if slot.attention == super::state::SessionAttention::ShellDone {
                neon_green
            } else {
                gold
            };
            theme::badge(badge_col)
        } else {
            Style::default().fg(steel)
        };
        let w = label
            .chars()
            .map(|c| c.width().unwrap_or(1) as u16)
            .sum::<u16>();
        session_hits.push((
            chunks[3].y,
            chunks[3].x + x_col,
            (chunks[3].x + x_col + w).min(chunks[3].x + chunks[3].width),
            super::state::SessionBarHit::Select(idx),
        ));
        session_spans.push(Span::styled(label, style));
        session_spans.push(Span::raw(" "));
        x_col += w + 1;
    }
    if model.sessions.len() < super::state::MAX_CHAT_SESSIONS {
        let new_bind = model
            .shortcuts
            .binding_for(super::shortcuts::ChatAction::NewSession);
        let plus_lbl = if *new_bind == super::shortcuts::ChatAction::NewSession.default_binding() {
            "[Alt +]".to_string()
        } else {
            format!("[{}]", new_bind.display())
        };
        let pw = plus_lbl
            .chars()
            .map(|c| c.width().unwrap_or(1) as u16)
            .sum::<u16>();
        session_hits.push((
            chunks[3].y,
            chunks[3].x + x_col,
            (chunks[3].x + x_col + pw).min(chunks[3].x + chunks[3].width),
            super::state::SessionBarHit::CreateNew,
        ));
        session_spans.push(Span::styled(
            plus_lbl,
            Style::default().fg(neon_green).add_modifier(Modifier::BOLD),
        ));
        session_spans.push(Span::raw(" "));
        x_col += pw + 1;
    }
    let close_bind = model
        .shortcuts
        .binding_for(super::shortcuts::ChatAction::CloseSession);
    let close_txt = if *close_bind == super::shortcuts::ChatAction::CloseSession.default_binding() {
        "[Alt -]".to_string()
    } else {
        format!("[{}]", close_bind.display())
    };
    let cw = close_txt
        .chars()
        .map(|c| c.width().unwrap_or(1) as u16)
        .sum::<u16>();
    session_hits.push((
        chunks[3].y,
        chunks[3].x + x_col,
        (chunks[3].x + x_col + cw).min(chunks[3].x + chunks[3].width),
        super::state::SessionBarHit::CloseActive,
    ));
    session_spans.push(Span::styled(
        close_txt,
        Style::default().fg(crimson).add_modifier(Modifier::BOLD),
    ));
    frame.render_widget(Paragraph::new(Line::from(session_spans)), chunks[3]);

    let mut input_hits: Vec<(u16, u16, u16, String)> = Vec::new();
    if extra_chip_rows > 0 {
        let strip_y = chunks[1].y;
        for (xs, xe, tok) in pill_ranges {
            input_hits.push((
                strip_y,
                chunks[1].x + xs,
                (chunks[1].x + xe).min(chunks[1].x + chunks[1].width),
                tok,
            ));
        }
        let mut strip_lines = vec![Line::from(pill_spans)];
        for (idx, (dl, dtok)) in drawer_lines
            .into_iter()
            .take((extra_chip_rows - 1) as usize)
            .enumerate()
        {
            if let Some(tok) = dtok {
                let row_y = strip_y + 1 + idx as u16;
                input_hits.push((row_y, chunks[1].x, chunks[1].x + chunks[1].width, tok));
            }
            strip_lines.push(dl);
        }
        frame.render_widget(Paragraph::new(strip_lines), chunks[1]);
    }

    // Also make `[IMAGE_N]` / `[PASTE_N]` tokens directly inside the visible `INPUT` lines clickable!
    let input_text_x = chunks[2].x + 1;
    let right_limit = chunks[2].x + chunks[2].width.saturating_sub(1);
    for (vis_i, line_txt) in raw_lines[scroll_off..].iter().take(vis_n).enumerate() {
        let abs_idx = scroll_off + vis_i;
        let row_y = chunks[2].y + 1 + vis_i as u16;
        for chip in &input_chips {
            let mut search_from = 0usize;
            while let Some(rel_byte) = line_txt[search_from..].find(&chip.token) {
                let byte_pos = search_from + rel_byte;
                let caret_shift = u16::from(abs_idx == cur_line && byte_pos >= cur_col_bytes);
                let prefix_cols: u16 = 2
                    + caret_shift
                    + line_txt[..byte_pos]
                        .chars()
                        .map(|c| c.width().unwrap_or(1) as u16)
                        .sum::<u16>();
                let tok_cols = chip.token.len() as u16;
                let xs = input_text_x + prefix_cols;
                if xs < right_limit {
                    input_hits.push((
                        row_y,
                        xs,
                        (xs + tok_cols).min(right_limit),
                        chip.token.clone(),
                    ));
                }
                search_from = byte_pos + chip.token.len();
            }
        }
    }

    {
        let mut cache = model.chat_layout.borrow_mut();
        cache.chat_inner = chat_inner;
        cache.max_scroll = max_scroll;
        cache.effective_scroll = effective_scroll;
        cache.rows = visual_rows
            .into_iter()
            .map(|r| (r.plain, r.chip_token))
            .collect();
        cache.input_chip_hits = input_hits;
        cache.session_tab_hits = session_hits;
    }

    let frozen_tok =
        model.bridge_state.budget.policy_tokens + model.bridge_state.budget.working_context_tokens;
    let pct = model.bridge_state.auto_compact_pct();
    let compact_at = (win * usize::from(pct)) / 100;
    let mut tel_spans = vec![Span::raw(" ")];
    if shell_mode {
        tel_spans.push(Span::styled(" $ SHELL MODE ", theme::badge(neon_green)));
        tel_spans.push(Span::styled(" | ", Style::default().fg(steel)));
    }
    tel_spans.extend([
        Span::styled(
            format!(
                "{}:{}",
                crate::i18n::tr("Masked", "Скрыто"),
                model.masked_count
            ),
            Style::default().fg(gold),
        ),
        Span::styled(" ", Style::default().fg(steel)),
        Span::styled(
            format!("{}:{frozen_tok} tok", crate::i18n::tr("Cache", "Кэш")),
            Style::default().fg(neon_green),
        ),
        Span::styled(" ", Style::default().fg(steel)),
        Span::styled(
            format!(
                "{}:{}",
                crate::i18n::tr("Compact", "Сжато"),
                model.compacted_count
            ),
            Style::default().fg(cyan),
        ),
        Span::styled(" | ", Style::default().fg(steel)),
        Span::styled(
            format!(
                "{}: {}",
                crate::i18n::tr("Tokens", "Токены"),
                model.context_tokens
            ),
            Style::default().fg(amber).add_modifier(Modifier::BOLD),
        ),
        Span::styled(" | ", Style::default().fg(steel)),
        Span::styled(
            format!(
                "{}: {compact_at} tok ({pct} %)",
                crate::i18n::tr("Auto-compact", "Автосжатие")
            ),
            Style::default().fg(steel),
        ),
    ]);
    if sel_range.is_some() {
        tel_spans.push(Span::styled(" | ", Style::default().fg(steel)));
        tel_spans.push(Span::styled(
            crate::i18n::tr(
                " SELECTED [Ctrl+C:COPY · Esc:CLEAR] ",
                " ВЫДЕЛЕНО [Ctrl+C:КОПИРОВАТЬ · Esc:СБРОС] ",
            ),
            theme::badge(cyan),
        ));
    } else {
        tel_spans.push(Span::styled(" | ", Style::default().fg(steel)));
        tel_spans.push(Span::styled(
            format!(
                "{}: {active_pid} · {active_mdl}",
                crate::i18n::tr("Model", "Модель")
            ),
            Style::default().fg(neon_green).add_modifier(Modifier::BOLD),
        ));
    }
    tel_spans.push(Span::raw(" "));

    let pending_plan_title = if !shell_mode && !model.streaming {
        model.pending_swarm_plan.as_ref().map(|plan| {
            Line::from(vec![Span::styled(
                format!(
                    " SWARM PLAN ({} {} · {} {}) — [Enter / y] {} · [Esc / n] {} ",
                    plan.slice_count,
                    crate::i18n::tr("stages", "этапов"),
                    plan.wave_count,
                    crate::i18n::tr("waves", "волн"),
                    crate::i18n::tr("Approve & Run", "Запустить"),
                    crate::i18n::tr("Cancel", "Отмена"),
                ),
                Style::default().fg(gold).add_modifier(Modifier::BOLD),
            )])
        })
    } else {
        None
    };

    let prompt_color = if shell_mode {
        neon_green
    } else if pending_plan_title.is_some() {
        gold
    } else if model.streaming {
        cyan
    } else {
        amber
    };
    let input_style = Style::default()
        .fg(if shell_mode { neon_green } else { amber })
        .add_modifier(Modifier::BOLD);
    let caret_on = model.is_caret_visible();
    let caret_fg = if shell_mode { gold } else { cyan };
    let input_lines: Vec<Line<'static>> = raw_lines[scroll_off..]
        .iter()
        .take(vis_n)
        .enumerate()
        .map(|(vis_i, line_txt)| {
            let abs_idx = scroll_off + vis_i;
            let prefix = if abs_idx == 0 {
                if shell_mode {
                    "$ "
                } else {
                    "> "
                }
            } else {
                "  "
            };
            if abs_idx == cur_line {
                let mut split_at = cur_col_bytes.min(line_txt.len());
                while split_at > 0 && !line_txt.is_char_boundary(split_at) {
                    split_at -= 1;
                }
                let (before, after) = line_txt.split_at(split_at);
                let caret_span = if caret_on {
                    Span::styled(
                        "│",
                        Style::default().fg(caret_fg).add_modifier(Modifier::BOLD),
                    )
                } else {
                    Span::styled(" ", input_style)
                };
                Line::from(vec![
                    Span::styled(format!("{prefix}{before}"), input_style),
                    caret_span,
                    Span::styled(after.to_string(), input_style),
                ])
            } else {
                Line::styled(format!("{prefix}{line_txt}"), input_style)
            }
        })
        .collect();
    let input_block = Block::default()
        .title(pending_plan_title.unwrap_or_else(|| Line::from(tel_spans)))
        .borders(Borders::ALL)
        .border_type(BorderType::Thick)
        .border_style(theme::fg(prompt_color))
        .style(Style::default().bg(dark_bg));
    let input_para = Paragraph::new(input_lines).block(input_block);
    frame.render_widget(input_para, chunks[2]);

    if shell_mode {
        if !model.shell_running && model.theme_picker.is_none() && model.resume_picker.is_none() {
            let sh_hist = model.matching_shell_history();
            if !sh_hist.is_empty() {
                draw_shell_history_popup(frame, area, chunks[2], &sh_hist, model.slash_cursor);
            }
        }
    } else if model.theme_picker.is_none() && model.resume_picker.is_none() {
        let specs = model.provider_autocomplete_specs();
        let suggestions = super::slash::match_slash_suggestions(&model.input_buffer, &specs);
        if !suggestions.is_empty() {
            draw_slash_popup(frame, area, chunks[2], &suggestions, model.slash_cursor);
        }
    }
}

fn streaming_contextual_tip(model: &UiModel) -> String {
    let nl = model
        .shortcuts
        .binding_for(ChatAction::InsertNewline)
        .display();
    let clr = model
        .shortcuts
        .binding_for(ChatAction::ClearInput)
        .display();
    let wl = model.shortcuts.binding_for(ChatAction::WordLeft).display();
    let wr = model.shortcuts.binding_for(ChatAction::WordRight).display();
    let paste = model
        .shortcuts
        .binding_for(ChatAction::PasteClipboard)
        .display();
    let chips = model
        .shortcuts
        .binding_for(ChatAction::ToggleChips)
        .display();
    let think = model
        .shortcuts
        .binding_for(ChatAction::ToggleThinking)
        .display();
    let new_bind = model.shortcuts.binding_for(ChatAction::NewSession);
    let new_sess = if *new_bind == ChatAction::NewSession.default_binding() {
        "Alt +".to_string()
    } else {
        new_bind.display()
    };
    let close_bind = model.shortcuts.binding_for(ChatAction::CloseSession);
    let close_sess = if *close_bind == ChatAction::CloseSession.default_binding() {
        "Alt -".to_string()
    } else {
        close_bind.display()
    };
    let prev_sess = model
        .shortcuts
        .binding_for(ChatAction::PrevSession)
        .display();
    let next_sess = model
        .shortcuts
        .binding_for(ChatAction::NextSession)
        .display();
    let s1 = model.shortcuts.binding_for(ChatAction::Session1).display();
    let s9 = model.shortcuts.binding_for(ChatAction::Session9).display();
    let sess_range = if s1 == "Alt+1" && s9 == "Alt+9" {
        "Alt+1..9".to_string()
    } else {
        format!("{s1}..{s9}")
    };
    let cancel = model
        .shortcuts
        .binding_for(ChatAction::CancelStream)
        .display();

    let tips = if crate::i18n::active_lang() == crate::i18n::UiLang::En {
        [
            "Tip: use ! to exec bash scripts in workspace (e.g. !git status)".to_string(),
            "Tip: /model changes the model for this session only (default — F3 -> 4:MODELS)"
                .to_string(),
            format!("Tip: {think} shows or hides model reasoning (thinking) in real time"),
            format!("Tip: [{new_sess}] new · [{close_sess}] close"),
            format!(
                "Tip: {sess_range} — switch sessions, {prev_sess} / {next_sess} — adjacent session, click #N"
            ),
            "Tip: session color — cyan: streaming, green: shell, yellow: needs reply, red: error"
                .to_string(),
            format!("Tip: {nl} newline · {clr} clear input"),
            format!(
                "Tip: {wl} / {wr} jump cursor by word · F3 -> 3:SHORTCUTS customize keys"
            ),
            format!(
                "Tip: {paste} pastes screenshot as [IMAGE_1] and large text as [PASTE_1] ({chips} expand)"
            ),
            "Tip: use /themes to pick from 8 themes or /magi <task> for 3-node consensus"
                .to_string(),
            "Tip: hold LMB + mouse wheel to select and copy long responses".to_string(),
            format!("Tip: {cancel} stops active model stream or !-script"),
        ]
    } else {
        [
            "Tip: use ! to exec bash scripts in workspace (напр. !git status)".to_string(),
            "Tip: /model меняет модель только этой сессии (базовая — F3 -> 4:MODELS)".to_string(),
            format!(
                "Tip: {think} показывает или скрывает рассуждения (thinking) модели в реальном времени"
            ),
            format!("Tip: [{new_sess}] новая · [{close_sess}] закрыть"),
            format!(
                "Tip: {sess_range} — переключение сессий, {prev_sess} / {next_sess} — соседняя сессия, клик мышью по #N"
            ),
            "Tip: цвет сессии — голубой: идёт ответ, зелёный: shell, жёлтый: нужен ваш ответ, красный: ошибка"
                .to_string(),
            format!("Tip: {nl} перенос строки · {clr} очистить весь ввод"),
            format!(
                "Tip: {wl} / {wr} прыжок курсором по словам · F3 -> 3:SHORTCUTS настройка кнопок"
            ),
            format!(
                "Tip: {paste} вставляет скриншот как [IMAGE_1] и большой код как [PASTE_1] ({chips} развернуть)"
            ),
            "Tip: use /themes для выбора из 8 тем или /magi <задача> для консенсуса 3 судей"
                .to_string(),
            "Tip: зажми ЛКМ + колесо мыши для выделения и копирования больших ответов"
                .to_string(),
            format!("Tip: {cancel} останавливает активный стрим модели или !-скрипт"),
        ]
    };
    let idx = (model.chat_log.len() + (model.stream_elapsed_tenths / 70) as usize) % tips.len();
    tips[idx].clone()
}

fn chip_badge_label(chip: &InlineChip) -> String {
    let arrow = if chip.expanded { "▾" } else { "▸" };
    let inner = chip.token.trim_matches(['[', ']']);
    match &chip.payload {
        ChipPayload::Image(att) => {
            format!(
                " [{arrow} {inner} · {} · {}] ",
                att.filename,
                format_byte_size(att.byte_len)
            )
        }
        ChipPayload::Paste {
            line_count,
            byte_len,
            ..
        } => {
            let lines_unit = crate::i18n::tr("ln.", "стр.");
            format!(
                " [{arrow} {inner} · {line_count} {lines_unit} · {}] ",
                format_byte_size(*byte_len)
            )
        }
    }
}

fn append_message_with_chips(
    out: &mut Vec<TaggedLine>,
    body: &str,
    content_w: usize,
    chips: &[InlineChip],
) {
    let pal = theme::palette();
    for md_line in super::markdown::render_markdown(body, "  ", content_w) {
        let plain: String = md_line.spans.iter().map(|s| s.content.as_ref()).collect();
        let matched = chips.iter().find(|c| plain.contains(&c.token));
        out.push(TaggedLine {
            line: md_line,
            chip_token: matched.map(|c| c.token.clone()),
        });
    }
    for chip in chips.iter().filter(|c| body.contains(&c.token)) {
        let arrow = if chip.expanded { "▾" } else { "▸" };
        let click_lbl = crate::i18n::tr("click", "клик");
        match &chip.payload {
            ChipPayload::Image(att) => {
                let action = if chip.expanded {
                    crate::i18n::tr("collapse", "свернуть")
                } else {
                    crate::i18n::tr("expand", "развернуть")
                };
                out.push(TaggedLine {
                    line: Line::from(vec![
                        Span::raw("  "),
                        Span::styled(
                            format!(
                                " {arrow} {} · {} · {} ({click_lbl}: {action}) ",
                                chip.token,
                                att.filename,
                                format_byte_size(att.byte_len)
                            ),
                            theme::badge(if chip.expanded { pal.amber } else { pal.cyan }),
                        ),
                    ]),
                    chip_token: Some(chip.token.clone()),
                });
                if chip.expanded {
                    out.push(TaggedLine {
                        line: Line::styled(
                            format!("    │ {}   : {}", crate::i18n::tr("File", "Файл"), att.path),
                            Style::default().fg(pal.neon_green),
                        ),
                        chip_token: None,
                    });
                    out.push(TaggedLine {
                        line: Line::styled(
                            format!(
                                "    │ {} : {} ({})",
                                crate::i18n::tr("Format", "Формат"),
                                att.mime_type,
                                format_byte_size(att.byte_len)
                            ),
                            Style::default().fg(pal.gold),
                        ),
                        chip_token: None,
                    });
                }
            }
            ChipPayload::Paste {
                text,
                line_count,
                byte_len,
            } => {
                let action = if chip.expanded {
                    crate::i18n::tr("collapse", "свернуть")
                } else {
                    crate::i18n::tr("expand", "развернуть")
                };
                let lines_lbl = crate::i18n::tr("lines", "строк");
                out.push(TaggedLine {
                    line: Line::from(vec![
                        Span::raw("  "),
                        Span::styled(
                            format!(
                                " {arrow} {} · {line_count} {lines_lbl} · {} ({click_lbl}: {action}) ",
                                chip.token,
                                format_byte_size(*byte_len)
                            ),
                            theme::badge(if chip.expanded { pal.amber } else { pal.gold }),
                        ),
                    ]),
                    chip_token: Some(chip.token.clone()),
                });
                if chip.expanded {
                    for l in text.lines() {
                        out.push(TaggedLine {
                            line: Line::from(vec![
                                Span::styled("    │ ", Style::default().fg(pal.purple)),
                                Span::styled(l.to_string(), Style::default().fg(pal.prose_fg)),
                            ]),
                            chip_token: None,
                        });
                    }
                }
            }
        }
    }
}

fn wrap_tagged_line(tl: TaggedLine, max_w: usize) -> Vec<VisualRow> {
    let max_w = max_w.max(1);
    let mut styled_chars: Vec<(char, Style)> = Vec::new();
    let line_style = tl.line.style;
    for sp in tl.line.spans {
        let eff_style = line_style.patch(sp.style);
        for ch in sp.content.chars() {
            if ch == '\t' {
                for _ in 0..4 {
                    styled_chars.push((' ', eff_style));
                }
            } else if !ch.is_control() {
                styled_chars.push((ch, eff_style));
            }
        }
    }
    if styled_chars.is_empty() {
        return vec![VisualRow {
            line: Line::raw(""),
            plain: String::new(),
            chip_token: tl.chip_token,
        }];
    }

    let mut rows = Vec::new();
    let mut idx = 0usize;
    while idx < styled_chars.len() {
        let mut col_w = 0usize;
        let mut end = idx;
        let mut last_space: Option<usize> = None;
        while end < styled_chars.len() {
            let cw = styled_chars[end].0.width().unwrap_or(0);
            if col_w + cw > max_w && end > idx {
                break;
            }
            if styled_chars[end].0.is_whitespace() {
                last_space = Some(end);
            }
            col_w += cw;
            end += 1;
        }
        let split_at = if end < styled_chars.len() {
            last_space
                .filter(|&sp_idx| sp_idx > idx && (end - sp_idx) <= (max_w / 2).max(12))
                .map(|sp_idx| sp_idx + 1)
                .unwrap_or(end)
        } else {
            end
        };
        let slice = &styled_chars[idx..split_at];
        let plain: String = slice.iter().map(|(c, _)| *c).collect();
        let line = build_line_from_styled_chars(slice);
        rows.push(VisualRow {
            line,
            plain,
            chip_token: tl.chip_token.clone(),
        });
        idx = split_at;
    }
    rows
}

fn build_line_from_styled_chars(chars: &[(char, Style)]) -> Line<'static> {
    if chars.is_empty() {
        return Line::raw("");
    }
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cur_style = chars[0].1;
    let mut buf = String::new();
    for &(ch, st) in chars {
        if st == cur_style {
            buf.push(ch);
        } else {
            spans.push(Span::styled(std::mem::take(&mut buf), cur_style));
            cur_style = st;
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        spans.push(Span::styled(buf, cur_style));
    }
    Line::from(spans)
}

fn apply_row_selection(
    line: &Line<'static>,
    c_start: usize,
    c_end: usize,
    sel_style: Style,
) -> Line<'static> {
    let mut chars: Vec<(char, Style)> = Vec::new();
    for sp in &line.spans {
        for ch in sp.content.chars() {
            chars.push((ch, sp.style));
        }
    }
    if chars.is_empty() && c_start == 0 {
        return Line::styled(" ", sel_style);
    }
    for (idx, item) in chars.iter_mut().enumerate() {
        if idx >= c_start && idx < c_end {
            item.1 = sel_style;
        }
    }
    build_line_from_styled_chars(&chars)
}

fn sanitize_single_line(raw: &str) -> String {
    super::markdown::sanitize_terminal_text(raw).replace('\n', " ")
}

fn append_thinking_block(out: &mut Vec<TaggedLine>, raw: &str, think_key: &str, max_lines: usize) {
    let pal = theme::palette();
    let lines: Vec<String> = raw
        .lines()
        .map(|l| super::markdown::sanitize_terminal_text(l.trim_end()))
        .filter(|l| !l.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return;
    }
    out.push(TaggedLine {
        line: Line::from(Span::styled(
            format!(
                "  💭 THINKING [{think_key} {}]",
                crate::i18n::tr("hide", "скрыть")
            ),
            Style::default()
                .fg(pal.purple)
                .add_modifier(Modifier::DIM | Modifier::ITALIC),
        )),
        chip_token: None,
    });
    let body_style = Style::default()
        .fg(pal.steel)
        .add_modifier(Modifier::DIM | Modifier::ITALIC);
    let skip = lines.len().saturating_sub(max_lines);
    if skip > 0 {
        let trunc_msg = if crate::i18n::active_lang() == crate::i18n::UiLang::En {
            format!("  │ … (showing last {max_lines} lines)")
        } else {
            format!("  │ … (показаны последние {max_lines} строк)")
        };
        out.push(TaggedLine {
            line: Line::from(Span::styled(trunc_msg, body_style)),
            chip_token: None,
        });
    }
    for l in &lines[skip..] {
        out.push(TaggedLine {
            line: Line::from(Span::styled(format!("  │ {l}"), body_style)),
            chip_token: None,
        });
    }
}

fn append_live_progress_header(logical: &mut Vec<TaggedLine>, model: &UiModel) {
    let pal = theme::palette();
    let spinner = spinner_frame(model.anim_tick);
    if !model.live_plan_steps.is_empty() {
        let (done, total) = super::progress::step_counts(&model.live_plan_steps);
        logical.push(TaggedLine {
            line: Line::styled(
                format!("  ▣ {done}/{total} steps"),
                Style::default().fg(pal.amber).add_modifier(Modifier::BOLD),
            ),
            chip_token: None,
        });
        for (idx, step) in model.live_plan_steps.iter().enumerate() {
            let (mark, col, bold) = match step.status {
                PlanStepStatus::Done => ("✓", pal.neon_green, false),
                PlanStepStatus::InProgress => (spinner, pal.gold, true),
                PlanStepStatus::Pending => ("○", pal.steel, false),
            };
            let st = if bold {
                Style::default().fg(col).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(col)
            };
            let title = sanitize_single_line(&step.title);
            logical.push(TaggedLine {
                line: Line::styled(format!("    {}) {mark} {title}", idx + 1), st),
                chip_token: None,
            });
        }
    }
    if !model.live_subagents.is_empty() {
        let active_n = model
            .live_subagents
            .iter()
            .filter(|s| s.status == SubagentStatus::Running)
            .count();
        logical.push(TaggedLine {
            line: Line::styled(
                format!(
                    "  ❖ Spawned Agents ({active_n} active / {} total)",
                    model.live_subagents.len()
                ),
                Style::default().fg(pal.purple).add_modifier(Modifier::BOLD),
            ),
            chip_token: None,
        });
        let sub_len = model.live_subagents.len();
        for (idx, sub) in model.live_subagents.iter().enumerate() {
            let branch = if idx + 1 == sub_len {
                "└─"
            } else {
                "├─"
            };
            let (icon, role_col, sum_col) = match sub.status {
                SubagentStatus::Running => (spinner, pal.gold, pal.cyan),
                SubagentStatus::Done => ("✓", pal.neon_green, pal.steel),
                SubagentStatus::Failed => ("✗", pal.crimson, pal.crimson),
            };
            let role = sanitize_single_line(&sub.role);
            let summary = sanitize_single_line(&sub.summary);
            logical.push(TaggedLine {
                line: Line::from(vec![
                    Span::styled(
                        format!("    {branch} {icon} [{role}] "),
                        Style::default().fg(role_col).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(format!("— {summary}"), Style::default().fg(sum_col)),
                ]),
                chip_token: None,
            });
        }
    }
    for ev in &model.live_activities {
        logical.push(TaggedLine {
            line: format_activity_line(ev),
            chip_token: None,
        });
    }
}

fn format_activity_line(ev: &ActivityEvent) -> Line<'static> {
    let pal = theme::palette();
    let mark = if ev.finished { "✓" } else { "…" };
    let target = sanitize_single_line(&ev.target);
    let clean_detail = sanitize_single_line(&ev.detail);
    let trimmed_detail = clean_detail.trim();
    if ev.kind == ActivityKind::Skill {
        let detail = if trimmed_detail.is_empty() {
            String::new()
        } else {
            format!(" ({trimmed_detail})")
        };
        let text_col = if ev.finished {
            pal.steel
        } else {
            pal.neon_green
        };
        Line::from(vec![
            Span::styled(
                format!("  {}  ", ev.kind.badge()),
                Style::default().fg(pal.gold).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("{target}{detail} {mark}"),
                Style::default().fg(text_col),
            ),
        ])
    } else {
        let detail = if trimmed_detail.is_empty() {
            String::new()
        } else {
            format!(" {trimmed_detail}")
        };
        let badge_style = if ev.finished {
            Style::default().fg(pal.steel).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(pal.cyan).add_modifier(Modifier::BOLD)
        };
        let target_style = if ev.finished {
            Style::default().fg(pal.steel)
        } else {
            Style::default().fg(pal.cyan).add_modifier(Modifier::BOLD)
        };
        Line::from(vec![
            Span::styled(format!("  {}  ", ev.kind.badge()), badge_style),
            Span::styled(target, target_style),
            Span::styled(format!("{detail} {mark}"), Style::default().fg(pal.steel)),
        ])
    }
}

fn popup_rect_above(area: Rect, input_rect: Rect, item_count: usize) -> Option<Rect> {
    let avail_h = input_rect.y.saturating_sub(area.y);
    let popup_h = (item_count as u16 + 2).min(12).min(avail_h);
    if popup_h < 3 || area.width < 10 {
        return None;
    }
    Some(Rect::new(
        area.x,
        input_rect.y - popup_h,
        area.width,
        popup_h,
    ))
}

fn draw_slash_popup(
    frame: &mut Frame,
    area: Rect,
    input_rect: Rect,
    suggestions: &[super::slash::SlashSuggestion],
    slash_cursor: usize,
) {
    let pal = theme::palette();
    let Some(popup_rect) = popup_rect_above(area, input_rect, suggestions.len()) else {
        return;
    };
    frame.render_widget(Clear, popup_rect);

    let selected = slash_cursor.min(suggestions.len() - 1);
    let items: Vec<ListItem<'static>> = suggestions
        .iter()
        .enumerate()
        .map(|(idx, s)| {
            let args = if s.args_hint.is_empty() {
                String::new()
            } else {
                format!(" {}", s.args_hint)
            };
            if idx == selected {
                ListItem::new(Line::styled(
                    format!("▸ {:<12}{args} — {}", s.display_cmd, s.description_ru),
                    theme::badge(pal.amber),
                ))
            } else {
                ListItem::new(Line::from(vec![
                    Span::styled(
                        format!("  {:<12}", s.display_cmd),
                        Style::default().fg(pal.cyan).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(args, Style::default().fg(pal.gold)),
                    Span::styled(
                        format!(" — {}", s.description_ru),
                        Style::default().fg(pal.steel),
                    ),
                ]))
            }
        })
        .collect();

    let mut list_state = ListState::default().with_selected(Some(selected));
    let popup_list = List::new(items)
        .block(theme::thick_block(
            " SLASH COMMANDS [TAB:AUTOCOMPLETE · ↑↓:SELECT · ENTER:RUN] ",
            pal.cyan,
        ))
        .highlight_style(theme::badge(pal.amber));
    frame.render_stateful_widget(popup_list, popup_rect, &mut list_state);
}

fn draw_shell_history_popup(
    frame: &mut Frame,
    area: Rect,
    input_rect: Rect,
    history: &[String],
    cursor: usize,
) {
    let pal = theme::palette();
    let Some(popup_rect) = popup_rect_above(area, input_rect, history.len()) else {
        return;
    };
    frame.render_widget(Clear, popup_rect);

    let selected = cursor.min(history.len() - 1);
    let items: Vec<ListItem<'static>> = history
        .iter()
        .enumerate()
        .map(|(idx, cmd)| {
            if idx == selected {
                ListItem::new(Line::styled(
                    format!("▸ {cmd}"),
                    theme::badge(pal.neon_green),
                ))
            } else {
                ListItem::new(Line::from(vec![
                    Span::styled("  ", Style::default().fg(pal.steel)),
                    Span::styled(cmd.clone(), Style::default().fg(pal.neon_green)),
                ]))
            }
        })
        .collect();

    let mut list_state = ListState::default().with_selected(Some(selected));
    let popup_list = List::new(items)
        .block(theme::thick_block(
            " $ SHELL HISTORY [TAB:AUTOCOMPLETE · ↑↓:SELECT · ENTER:RUN] ",
            pal.neon_green,
        ))
        .highlight_style(theme::badge(pal.neon_green));
    frame.render_stateful_widget(popup_list, popup_rect, &mut list_state);
}

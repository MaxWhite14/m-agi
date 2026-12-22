//! Screen 2: Parallel 3-column MAGI consensus dashboard (MELCHIOR-1 / BALTHASAR-2 / CASPER-3).

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

use crate::{ActivityKind, NodeDecision};

use super::state::{spinner_frame, UiModel};
use super::theme::{self, ThemePalette};

/// Draws the MAGI task banner, 3 equal side-by-side node columns, and synthesized verdict box.
pub fn draw_council(frame: &mut Frame, area: Rect, model: &UiModel) {
    let ThemePalette {
        amber,
        neon_green,
        cyan,
        crimson,
        gold,
        purple,
        steel,
        ..
    } = theme::palette();
    let rows = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(8),
        Constraint::Length(5),
    ])
    .split(area);

    let task_text = if model.council_task.trim().is_empty() {
        "Standby. Run `/magi <task>` in Chat or enter a consensus prompt."
    } else {
        model.council_task.as_str()
    };
    let task_box = Paragraph::new(Line::styled(
        task_text.to_string(),
        Style::default().fg(gold).add_modifier(Modifier::BOLD),
    ))
    .block(theme::thick_block(" MAGI CONSENSUS // TASK ", amber))
    .wrap(Wrap { trim: false });
    frame.render_widget(task_box, rows[0]);

    let cols = Layout::horizontal([
        Constraint::Percentage(33),
        Constraint::Percentage(34),
        Constraint::Percentage(33),
    ])
    .split(rows[1]);

    for (idx, col) in model.council_cols.iter().enumerate() {
        let color = theme::decision_color(col.decision);
        let title = format!(" {} [{}] ", col.role.display_name(), col.decision.badge());
        let mut body = vec![
            Line::styled(
                format!("Focus: {}", col.role.focus_title()),
                Style::default().fg(steel),
            ),
            Line::styled(
                format!("Node: {} ({})", col.provider_id, col.model),
                Style::default().fg(cyan),
            ),
            Line::styled(
                format!("STATUS: {}", col.decision.badge()),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            ),
        ];
        let act_start = col.activities.len().saturating_sub(4);
        for ev in &col.activities[act_start..] {
            let mark = if ev.finished { "✓" } else { "…" };
            let (badge_color, target_color) = if ev.kind == ActivityKind::Skill {
                (gold, neon_green)
            } else {
                (cyan, steel)
            };
            let detail = if ev.detail.trim().is_empty() {
                String::new()
            } else {
                format!(" ({})", ev.detail.trim())
            };
            body.push(Line::from(vec![
                Span::styled(
                    format!("{} ", ev.kind.badge()),
                    Style::default()
                        .fg(badge_color)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{}{detail} {mark}", ev.target),
                    Style::default().fg(target_color),
                ),
            ]));
        }
        if !col.thinking.trim().is_empty() {
            body.push(Line::styled(
                format!("Thought: {}", col.thinking.trim()),
                Style::default().fg(steel).add_modifier(Modifier::ITALIC),
            ));
        }
        if col.output.trim().is_empty() {
            if col.decision == NodeDecision::Running {
                body.push(Line::from(vec![
                    Span::styled(
                        format!("{} THINKING ", spinner_frame(model.anim_tick)),
                        Style::default().fg(purple).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(
                            "[{}.{}s]...",
                            model.stream_elapsed_tenths / 10,
                            model.stream_elapsed_tenths % 10
                        ),
                        Style::default().fg(amber).add_modifier(Modifier::BOLD),
                    ),
                ]));
            } else {
                body.push(Line::styled(
                    "Awaiting node stream...",
                    Style::default().fg(steel),
                ));
            }
        } else {
            let col_w = cols[idx].width.saturating_sub(3).max(16) as usize;
            body.extend(super::markdown::render_markdown(&col.output, "", col_w));
        }
        let col_widget = Paragraph::new(body)
            .block(theme::thick_block(title, color))
            .wrap(Wrap { trim: false });
        frame.render_widget(col_widget, cols[idx]);
    }

    let verdict_text = if model.council_verdict.trim().is_empty() {
        "Verdict pending 3-node evaluation."
    } else {
        model.council_verdict.as_str()
    };
    let verdict_color = if verdict_text.contains("REJECT") || verdict_text.contains("CONFLICT") {
        crimson
    } else if verdict_text.contains("ACCEPT") {
        neon_green
    } else {
        amber
    };
    let verdict_w = rows[2].width.saturating_sub(3).max(20) as usize;
    let verdict_lines = super::markdown::render_markdown(verdict_text, "", verdict_w);
    let verdict_box = Paragraph::new(verdict_lines)
        .block(theme::thick_block(
            " SYNTHESIZED MAGI VERDICT ",
            verdict_color,
        ))
        .wrap(Wrap { trim: false });
    frame.render_widget(verdict_box, rows[2]);
}

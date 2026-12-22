use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use m_agi::config::{AppConfig, OrchestrationRole};
use m_agi::loadout_bridge::LoadoutBridge;
use m_agi::provider::{discover_providers, ProviderStatus};
use m_agi::tui::draw_ui;
use m_agi::tui::shell_exec::render_shell_card_markdown;
use m_agi::tui::state::{
    ActiveScreen, ApplyModalState, EvolveConfirmModal, EvolveFixAction, EvolveFolder,
    ExpHarnessTab, ModelsNav, SettingsTab, UiModel,
};
use m_agi::tui::theme::{palette, ThemePalette, GOLD, NEON_GREEN};
use m_agi::{
    ActivityEvent, ActivityKind, EvolutionGeneration, GenerationStatus, MutationKind, NodeDecision,
    PlanStep, PlanStepStatus, ProviderCategory, SubagentStatus, SubagentTrace,
};
use ratatui::backend::TestBackend;
use ratatui::buffer::{Buffer, Cell};
use ratatui::style::{Color, Modifier};
use ratatui::Terminal;

const TERM_W: u16 = 140;
const TERM_H: u16 = 40;
const CELL_W: f64 = 8.4;
const LINE_H: f64 = 18.0;
const PAD_X: f64 = 16.0;
const PAD_Y: f64 = 12.0;
const TITLE_H: f64 = 30.0;

#[derive(Clone, PartialEq, Eq)]
struct RunStyle {
    fg: String,
    bold: bool,
    dim: bool,
    italic: bool,
    underlined: bool,
    hline: bool,
}

struct ShotContext {
    cfg: AppConfig,
    providers: Vec<ProviderStatus>,
    bridge: LoadoutBridge,
    kit_root: PathBuf,
}

impl ShotContext {
    fn new_ui(&self, screen: ActiveScreen) -> UiModel {
        UiModel::new(
            screen,
            self.cfg.clone(),
            self.providers.clone(),
            self.bridge
                .fetch_state(None, None)
                .expect("fetch loadout state"),
        )
    }
}

fn color_to_hex(color: Color, default_hex: &str) -> String {
    match color {
        Color::Reset => default_hex.to_string(),
        Color::Black => "#101018".to_string(),
        Color::Red => "#ff3d57".to_string(),
        Color::Green => "#00e676".to_string(),
        Color::Yellow => "#ffd600".to_string(),
        Color::Blue => "#3b82f6".to_string(),
        Color::Magenta => "#a855f7".to_string(),
        Color::Cyan => "#00d8ff".to_string(),
        Color::Gray => "#8c96aa".to_string(),
        Color::DarkGray => "#5c6478".to_string(),
        Color::LightRed => "#ff6e7f".to_string(),
        Color::LightGreen => "#69f0ae".to_string(),
        Color::LightYellow => "#ffe57f".to_string(),
        Color::LightBlue => "#60a5fa".to_string(),
        Color::LightMagenta => "#c084fc".to_string(),
        Color::LightCyan => "#67e8f9".to_string(),
        Color::White => "#e6ebf5".to_string(),
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Indexed(idx) => indexed_to_hex(idx),
    }
}

fn indexed_to_hex(idx: u8) -> String {
    const ANSI16: [&str; 16] = [
        "#101018", "#ff3d57", "#00e676", "#ffd600", "#3b82f6", "#a855f7", "#00d8ff", "#8c96aa",
        "#5c6478", "#ff6e7f", "#69f0ae", "#ffe57f", "#60a5fa", "#c084fc", "#67e8f9", "#e6ebf5",
    ];
    if idx < 16 {
        return ANSI16[idx as usize].to_string();
    }
    if idx >= 232 {
        let v = 8 + (idx - 232) * 10;
        return format!("#{v:02x}{v:02x}{v:02x}");
    }
    let c = idx - 16;
    let conv = |n: u8| if n == 0 { 0 } else { 55 + n * 40 };
    let r = conv(c / 36);
    let g = conv((c / 6) % 6);
    let b = conv(c % 6);
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn resolved_colors(cell: &Cell, default_fg: &str, dark_bg: &str) -> (String, String) {
    let mut fg = color_to_hex(cell.fg, default_fg);
    let mut bg = color_to_hex(cell.bg, dark_bg);
    if cell.modifier.contains(Modifier::REVERSED) {
        std::mem::swap(&mut fg, &mut bg);
    }
    (fg, bg)
}

fn append_row_backgrounds(svg: &mut String, buf: &Buffer, y: u16, default_fg: &str, dark_bg: &str) {
    let row_y = TITLE_H + PAD_Y + f64::from(y) * LINE_H;
    let mut run_start: Option<u16> = None;
    let mut run_bg = String::new();

    for x in 0..TERM_W {
        let (_, bg) = resolved_colors(&buf[(x, y)], default_fg, dark_bg);
        if bg != dark_bg {
            if run_start.is_some() && run_bg == bg {
                continue;
            }
            if let Some(sx) = run_start {
                let rx = PAD_X + f64::from(sx) * CELL_W;
                let rw = f64::from(x - sx) * CELL_W;
                let _ = writeln!(
                    svg,
                    r#"    <rect x="{rx:.1}" y="{row_y:.1}" width="{rw:.1}" height="{LINE_H:.1}" fill="{run_bg}" shape-rendering="crispEdges"/>"#
                );
            }
            run_start = Some(x);
            run_bg = bg;
        } else if let Some(sx) = run_start.take() {
            let rx = PAD_X + f64::from(sx) * CELL_W;
            let rw = f64::from(x - sx) * CELL_W;
            let _ = writeln!(
                svg,
                r#"    <rect x="{rx:.1}" y="{row_y:.1}" width="{rw:.1}" height="{LINE_H:.1}" fill="{run_bg}" shape-rendering="crispEdges"/>"#
            );
        }
    }
    if let Some(sx) = run_start {
        let rx = PAD_X + f64::from(sx) * CELL_W;
        let rw = f64::from(TERM_W - sx) * CELL_W;
        let _ = writeln!(
            svg,
            r#"    <rect x="{rx:.1}" y="{row_y:.1}" width="{rw:.1}" height="{LINE_H:.1}" fill="{run_bg}" shape-rendering="crispEdges"/>"#
        );
    }
}

fn flush_text_run(
    svg: &mut String,
    start_x: u16,
    cell_count: u16,
    y: u16,
    style: &RunStyle,
    text: &str,
) {
    if text.trim().is_empty() {
        return;
    }
    let tx = PAD_X + f64::from(start_x) * CELL_W;
    let ty = TITLE_H + PAD_Y + f64::from(y) * LINE_H + 13.8;
    let mut attrs = format!(r#"x="{tx:.1}" y="{ty:.1}" fill="{}""#, style.fg);
    if style.bold {
        attrs.push_str(r#" font-weight="bold""#);
    }
    if style.dim {
        attrs.push_str(r#" opacity="0.55""#);
    }
    if style.italic {
        attrs.push_str(r#" font-style="italic""#);
    }
    if style.underlined {
        attrs.push_str(r#" text-decoration="underline""#);
    }
    if style.hline && cell_count > 1 {
        let tw = f64::from(cell_count) * CELL_W;
        let _ = write!(
            attrs,
            r#" textLength="{tw:.1}" lengthAdjust="spacingAndGlyphs""#
        );
    }
    let escaped = xml_escape(text);
    let _ = writeln!(
        svg,
        r#"    <text {attrs} xml:space="preserve">{escaped}</text>"#
    );
}

fn is_hline_symbol(sym: &str) -> bool {
    matches!(sym, "━" | "─" | "═")
}

fn append_row_text(svg: &mut String, buf: &Buffer, y: u16, default_fg: &str, dark_bg: &str) {
    let last_non_blank = (0..TERM_W)
        .rev()
        .find(|&x| !buf[(x, y)].symbol().is_empty() && buf[(x, y)].symbol() != " ");
    let Some(end_x) = last_non_blank else {
        return;
    };

    let mut run_start = 0u16;
    let mut run_cells = 0u16;
    let mut run_style: Option<RunStyle> = None;
    let mut run_text = String::new();

    for x in 0..=end_x {
        let cell = &buf[(x, y)];
        let sym = cell.symbol();
        if sym.is_empty() {
            if let Some(st) = run_style.take() {
                flush_text_run(svg, run_start, run_cells, y, &st, &run_text);
                run_text.clear();
                run_cells = 0;
            }
            continue;
        }
        let (fg, _) = resolved_colors(cell, default_fg, dark_bg);
        let st = RunStyle {
            fg,
            bold: cell.modifier.contains(Modifier::BOLD),
            dim: cell.modifier.contains(Modifier::DIM),
            italic: cell.modifier.contains(Modifier::ITALIC),
            underlined: cell.modifier.contains(Modifier::UNDERLINED),
            hline: is_hline_symbol(sym),
        };
        if run_style.as_ref() == Some(&st) {
            run_text.push_str(sym);
            run_cells += 1;
        } else {
            if let Some(prev) = run_style.take() {
                flush_text_run(svg, run_start, run_cells, y, &prev, &run_text);
                run_text.clear();
            }
            run_start = x;
            run_cells = 1;
            run_style = Some(st);
            run_text.push_str(sym);
        }
    }
    if let Some(prev) = run_style {
        flush_text_run(svg, run_start, run_cells, y, &prev, &run_text);
    }
}

fn buffer_to_svg(buf: &Buffer, pal: ThemePalette, title: &str) -> String {
    let dark_bg = color_to_hex(pal.dark_bg, "#0b0b10");
    let default_fg = color_to_hex(pal.prose_fg, "#e6ebf5");
    let total_w = PAD_X * 2.0 + f64::from(TERM_W) * CELL_W;
    let total_h = TITLE_H + PAD_Y * 2.0 + f64::from(TERM_H) * LINE_H;
    let title_x = total_w / 2.0;
    let esc_title = xml_escape(title);

    let mut svg = String::with_capacity(64 * 1024);
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total_w:.0} {total_h:.0}" width="{total_w:.0}" height="{total_h:.0}">"#
    );
    let _ = writeln!(
        svg,
        r##"  <rect x="0.5" y="0.5" width="{:.0}" height="{:.0}" rx="10" fill="{dark_bg}" stroke="#2a3044"/>"##,
        total_w - 1.0,
        total_h - 1.0
    );
    let _ = writeln!(
        svg,
        r##"  <path d="M 1 10 A 9 9 0 0 1 10 1 L {:.0} 1 A 9 9 0 0 1 {:.0} 10 L {:.0} {TITLE_H:.0} L 1 {TITLE_H:.0} Z" fill="#161926"/>"##,
        total_w - 10.0,
        total_w - 1.0,
        total_w - 1.0
    );
    let _ = writeln!(
        svg,
        r##"  <line x1="1" y1="{TITLE_H:.0}" x2="{:.0}" y2="{TITLE_H:.0}" stroke="#252a3c"/>"##,
        total_w - 1.0
    );
    let _ = writeln!(
        svg,
        r##"  <circle cx="20" cy="15" r="5.5" fill="#ff5f56"/>"##
    );
    let _ = writeln!(
        svg,
        r##"  <circle cx="38" cy="15" r="5.5" fill="#ffbd2e"/>"##
    );
    let _ = writeln!(
        svg,
        r##"  <circle cx="56" cy="15" r="5.5" fill="#27c93f"/>"##
    );
    let _ = writeln!(
        svg,
        r##"  <text x="{title_x:.1}" y="19.5" text-anchor="middle" fill="#8c96aa" font-family="'JetBrains Mono','DejaVu Sans Mono',monospace" font-size="12">{esc_title}</text>"##
    );
    let _ = writeln!(
        svg,
        r#"  <g font-family="'JetBrains Mono','DejaVu Sans Mono',monospace" font-size="14">"#
    );

    for y in 0..TERM_H {
        append_row_backgrounds(&mut svg, buf, y, &default_fg, &dark_bg);
        append_row_text(&mut svg, buf, y, &default_fg, &dark_bg);
    }

    svg.push_str("  </g>\n</svg>\n");
    svg
}

fn render_svg_file(
    out_dir: &Path,
    filename: &str,
    title: &str,
    model: &UiModel,
) -> Result<(), String> {
    let mut terminal =
        Terminal::new(TestBackend::new(TERM_W, TERM_H)).map_err(|e| format!("terminal: {e}"))?;
    terminal
        .draw(|frame| draw_ui(frame, model))
        .map_err(|e| format!("draw {filename}: {e}"))?;
    let pal = palette();
    let svg = buffer_to_svg(terminal.backend().buffer(), pal, title);
    let path = out_dir.join(filename);
    fs::write(&path, svg).map_err(|e| format!("write {}: {e}", path.display()))
}

fn build_chat_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Chat);
    ui.context_tokens = 8_420;
    ui.masked_count = 3;
    ui.compacted_count = 1;
    ui.chat_log.push((
        "USER".into(),
        "Проанализируй роутинг ролей в 4:MODELS и проверь сохранение providers.toml.".into(),
        GOLD,
    ));
    let answer = "\
  ▣ 2/2 steps
    1) ✓ Проверить резолв ролей в AppConfig
    2) ✓ Прогнать модульные тесты конфигурации
  ▸ READ  crates/m-agi/src/config.rs (850..895)
  ▸ EXEC  cargo test --offline config::tests (exit 0)

# Анализ роутинга моделей

Проверил `AppConfig::role_spec` и экран `4:MODELS`:

- **Наследование от HEAD**: пустое значение для `SCOUT`, `DEVELOPER`, `CHECKER` и `REVIEWER` берёт модель активной сессии.
- **Безопасность и бюджет**: лимит контекста `8420 tok`, авто-триггер MAGI при `75 %`, таймаут `180 sec`.
- **Персистентность**: обновление роли сразу записывается в `providers.toml`.

```rust
pub fn resolve_role(&self, role: OrchestrationRole) -> Option<ProviderProfile> {
    self.resolve_provider_spec(&self.role_spec(role))
}
```";
    ui.chat_log.push(("agy".into(), answer.into(), NEON_GREEN));
    ui
}

fn build_chat_streaming_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Chat);
    ui.context_tokens = 9_650;
    ui.chat_log.push((
        "USER".into(),
        "Разбей рефакторинг TUI на субагентов и обнови статусную панель.".into(),
        GOLD,
    ));
    ui.chat_log.push(("agy".into(), String::new(), NEON_GREEN));
    ui.streaming = true;
    ui.anim_tick = 3;
    ui.stream_elapsed_tenths = 23;
    ui.live_plan_steps = vec![
        PlanStep {
            title: "Найти точки рендера нижней панели".into(),
            status: PlanStepStatus::Done,
        },
        PlanStep {
            title: "Синхронизировать счётчики токенов и %".into(),
            status: PlanStepStatus::InProgress,
        },
        PlanStep {
            title: "Проверить интеграционные снапшоты".into(),
            status: PlanStepStatus::Pending,
        },
    ];
    ui.live_subagents = vec![
        SubagentTrace {
            id: "sub-scout".into(),
            role: "Codebase Scout".into(),
            summary: "Карта вызовов chat_view.rs и state.rs".into(),
            status: SubagentStatus::Done,
        },
        SubagentTrace {
            id: "sub-dev".into(),
            role: "TUI Developer".into(),
            summary: "Правка форматов tok / % / sec в рамке INPUT".into(),
            status: SubagentStatus::Running,
        },
    ];
    ui.live_activities = vec![
        ActivityEvent {
            kind: ActivityKind::Skill,
            target: "develop".into(),
            detail: "swarm mode".into(),
            finished: true,
        },
        ActivityEvent {
            kind: ActivityKind::Read,
            target: "crates/m-agi/src/tui/chat_view.rs".into(),
            detail: "420..580".into(),
            finished: false,
        },
    ];
    ui.live_action_summary = "Проверяю отступы перед tok, % и sec в статус-баре...".into();
    ui
}

fn build_slash_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Chat);
    ui.context_tokens = 7_420;
    ui.chat_log.push((
        "USER".into(),
        "Покажи текущие модели и переключи роль DEVELOPER.".into(),
        GOLD,
    ));
    ui.chat_log.push((
        "agy".into(),
        "Используй `/models` для настройки ролей или `/model <provider@model>` для быстрой смены HEAD.".into(),
        NEON_GREEN,
    ));
    ui.input_buffer = "/mo".into();
    ui.set_input_cursor(ui.input_buffer.len());
    ui
}

fn build_shell_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Chat);
    ui.context_tokens = 7_850;
    let lines = vec![
        "## main...origin/main".into(),
        " M crates/m-agi/src/tui/chat_view.rs".into(),
        " M crates/m-agi/src/tui/state.rs".into(),
        "?? docs/screenshots/".into(),
    ];
    let body = render_shell_card_markdown("git status -sb", &lines, 0, Some("✓ exit 0 · 14 ms"));
    ui.chat_log.push(("SHELL".into(), body, NEON_GREEN));
    ui.input_buffer = "!git status".into();
    ui.set_input_cursor(ui.input_buffer.len());
    ui
}

fn build_settings_core_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Settings);
    ui.settings_tab = SettingsTab::Core;
    ui.settings_drilled = None;
    ui.settings_cursor = 0;
    ui
}

fn build_settings_models_roles_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Settings);
    ui.config
        .set_role_spec(OrchestrationRole::Developer, "codex@o3");
    ui.config
        .set_role_spec(OrchestrationRole::Checker, "claude@claude-sonnet-4-5");
    ui.config
        .set_role_spec(OrchestrationRole::Scout, "gemini@gemini-2.5-flash");
    ui.settings_tab = SettingsTab::Models;
    ui.models_assign_role = None;
    ui.settings_role_cursor = 3;
    ui
}

fn build_settings_models_picker_model(ctx: &ShotContext) -> UiModel {
    let mut ui = build_settings_models_roles_model(ctx);
    ui.models_assign_role = Some(OrchestrationRole::Developer);
    ui.models_nav = ModelsNav::ProviderModels {
        category: ProviderCategory::SubscriptionCli,
        provider_id: "codex".into(),
    };
    ui.models_cursor = 0;
    ui
}

fn build_settings_shortcuts_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Settings);
    ui.settings_tab = SettingsTab::Shortcuts;
    ui.settings_cursor = 2;
    ui
}

fn build_magi_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Council);
    ui.council_task =
        "Внедрить строгий MAGI risk gate при пороге >= 75 % и таймауте стрима 180 sec.".into();
    ui.council_cols[0].decision = NodeDecision::Accept;
    ui.council_cols[0].output = "\
- **Инвариант**: проверка порога выполняется до старта мутирующих шагов.\n\
- Валидация параметров контекста `200000 tok` пройдена.\n\
- **Рекомендация**: `ACCEPT`."
        .into();
    ui.council_cols[1].decision = NodeDecision::Accept;
    ui.council_cols[1].output = "\
- Секреты и пользовательские конфиги не затрагиваются.\n\
- При таймауте `180 sec` срабатывает чистый откат без зависаний.\n\
- **Риски**: минимальны."
        .into();
    ui.council_cols[2].decision = NodeDecision::Conditional;
    ui.council_cols[2].output = "\
- Объём правки локален (2 модуля, ~40 строк).\n\
- Добавить unit-тест на граничное значение `75 %`."
        .into();
    ui.council_verdict =
        "**VERDICT: ACCEPT** — все три узла согласовали внедрение (2 ACCEPT, 1 CONDITIONAL с тестом на 75 %)."
            .into();
    ui
}

fn demo_evolve_generations() -> Vec<EvolutionGeneration> {
    let patch_payload = "\
--- a/crates/m-agi/src/tui/progress.rs
+++ b/crates/m-agi/src/tui/progress.rs
@@ -18,3 +18,3 @@
-pub const MAX_SUBAGENTS: usize = 4;
+pub const MAX_SUBAGENTS: usize = 6;
";
    let patch_rationale = "\
WHY: При активной роевой декомпозиции 4 слота субагентов переполняются на крупных рефакторингах.\n\
SKILLS: crates/m-agi/src/tui/progress.rs\n\
BEFORE: pub const MAX_SUBAGENTS: usize = 4;\n\
AFTER: pub const MAX_SUBAGENTS: usize = 6;";

    let skill_payload = "\
---
name: rust-clippy-guard
description: \"Проверять cargo clippy --all-targets -- -D warnings перед сдачей\"
---

# rust-clippy-guard

Запускай clippy со строгими предупреждениями до финального отчёта.
";
    let skill_rationale = "\
WHY: Исключить регрессии предупреждений компилятора при параллельной работе воркеров.\n\
SKILLS: rust-clippy-guard";

    vec![
        EvolutionGeneration {
            id: 1,
            parent_id: None,
            kind: MutationKind::CodePatch,
            status: GenerationStatus::PendingApproval,
            title: "Расширить лимит субагентов в HUD".into(),
            target_slug_or_path: "crates/m-agi/src/tui/progress.rs".into(),
            payload: patch_payload.into(),
            rationale: patch_rationale.into(),
            gate_passed: true,
            gate_report: "OK".into(),
            melchior: NodeDecision::Accept,
            balthasar: NodeDecision::Accept,
            casper: NodeDecision::Accept,
            council_summary: "3/3 ACCEPT".into(),
            token_delta: 42,
            snapshot_json: "[]".into(),
            created_at_epoch: 1_766_400_000,
        },
        EvolutionGeneration {
            id: 2,
            parent_id: None,
            kind: MutationKind::Skill,
            status: GenerationStatus::PendingApproval,
            title: "Добавить проверку clippy в чек-лист".into(),
            target_slug_or_path: "rust-clippy-guard".into(),
            payload: skill_payload.into(),
            rationale: skill_rationale.into(),
            gate_passed: true,
            gate_report: "OK".into(),
            melchior: NodeDecision::Accept,
            balthasar: NodeDecision::Accept,
            casper: NodeDecision::Accept,
            council_summary: "3/3 ACCEPT".into(),
            token_delta: 85,
            snapshot_json: "[]".into(),
            created_at_epoch: 1_766_400_120,
        },
    ]
}

fn build_evolve_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Evolve);
    ui.evolve_generations = demo_evolve_generations();
    ui.enter_evolve_folder(EvolveFolder::Awaiting);
    ui
}

fn build_evolve_confirm_model(ctx: &ShotContext) -> UiModel {
    let mut ui = build_evolve_model(ctx);
    ui.evolve_confirm = Some(EvolveConfirmModal {
        action: EvolveFixAction::Apply,
        gen_id: 1,
        short_title: "Расширить лимит субагентов в HUD".into(),
        choice_yes: true,
    });
    ui
}

fn build_exp_target_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::ExpHarness);
    ui.exp_tab = ExpHarnessTab::Target;
    ui.target_path = "/home/user/projects/shop-api".into();
    ui.exp_state.target = ui.target_path.clone();
    while ui.exp_state.loadout.adapter != "claude" {
        ui.exp_state.cycle_adapter(1);
    }
    ui.exp_cursor = 1;
    ui
}

fn build_exp_show_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::ExpHarness);
    ui.exp_tab = ExpHarnessTab::Show;
    ui.target_path = ctx.kit_root.display().to_string();
    ui.exp_state.target = ui.target_path.clone();
    ui.show_preview = ctx.bridge.preview(&ui.exp_state).ok();
    ui
}

fn build_apply_modal_model(ctx: &ShotContext) -> UiModel {
    let mut ui = build_exp_show_model(ctx);
    ui.apply_modal = Some(ApplyModalState {
        stage: 3,
        conflict_count: 0,
        summary: "Харнесс установлен: +18 файлов, бюджет 4820 tok, 0 конфликтов.".into(),
        ..Default::default()
    });
    ui
}

fn build_guide_model(ctx: &ShotContext) -> UiModel {
    let mut ui = ctx.new_ui(ActiveScreen::Guide);
    ui.guide_chapter = 0;
    ui.guide_scroll = 0;
    ui
}

fn main() -> Result<(), String> {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let kit_root = manifest_dir
        .join("../..")
        .canonicalize()
        .map_err(|e| format!("canonicalize repo root: {e}"))?;

    let tmp_cfg = env::temp_dir().join(format!("m-agi-readme-shots-{}.toml", std::process::id()));
    env::set_var("M_AGI_CONFIG", &tmp_cfg);

    let cfg = AppConfig::default_with_presets();
    let providers = discover_providers(&cfg);
    let bridge = LoadoutBridge::new(kit_root.clone(), kit_root.clone());
    let ctx = ShotContext {
        cfg,
        providers,
        bridge,
        kit_root: kit_root.clone(),
    };

    let out_dir = kit_root.join("docs/screenshots");
    fs::create_dir_all(&out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;

    let shots: [(&str, &str, UiModel); 15] = [
        ("01-chat.svg", "m-agi // 1:CHAT", build_chat_model(&ctx)),
        (
            "02-chat-streaming.svg",
            "m-agi // 1:CHAT (streaming)",
            build_chat_streaming_model(&ctx),
        ),
        (
            "03-slash.svg",
            "m-agi // slash autocomplete",
            build_slash_model(&ctx),
        ),
        (
            "04-shell.svg",
            "m-agi // $ SHELL MODE",
            build_shell_model(&ctx),
        ),
        (
            "05-settings-core.svg",
            "m-agi // 3:SETTINGS -> 1:CORE",
            build_settings_core_model(&ctx),
        ),
        (
            "06-settings-models-roles.svg",
            "m-agi // 3:SETTINGS -> 4:MODELS",
            build_settings_models_roles_model(&ctx),
        ),
        (
            "07-settings-models-picker.svg",
            "m-agi // 4:MODELS picker (DEVELOPER)",
            build_settings_models_picker_model(&ctx),
        ),
        (
            "08-settings-shortcuts.svg",
            "m-agi // 3:SETTINGS -> 3:SHORTCUTS",
            build_settings_shortcuts_model(&ctx),
        ),
        (
            "09-magi.svg",
            "m-agi // 2:MAGI consensus",
            build_magi_model(&ctx),
        ),
        (
            "10-evolve.svg",
            "m-agi // 5:EVOLVE (Awaiting)",
            build_evolve_model(&ctx),
        ),
        (
            "11-evolve-confirm.svg",
            "m-agi // 5:EVOLVE (Apply confirm)",
            build_evolve_confirm_model(&ctx),
        ),
        (
            "12-exp-target.svg",
            "m-agi // 6:EXP.HARNESS -> 2:TARGET",
            build_exp_target_model(&ctx),
        ),
        (
            "13-exp-show.svg",
            "m-agi // 6:EXP.HARNESS -> 3:SHOW",
            build_exp_show_model(&ctx),
        ),
        (
            "14-apply.svg",
            "m-agi // MAGI 3/3 ACCEPTED",
            build_apply_modal_model(&ctx),
        ),
        ("15-guide.svg", "m-agi // 4:GUIDE", build_guide_model(&ctx)),
    ];

    for (filename, title, model) in &shots {
        render_svg_file(&out_dir, filename, title, model)?;
    }

    let _ = fs::remove_file(&tmp_cfg);
    println!(
        "Generated {} SVG screenshots in {}",
        shots.len(),
        out_dir.display()
    );
    Ok(())
}

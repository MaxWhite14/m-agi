//! Multi-theme terminal palette engine (`nerv`, `unit-01`, `unit-02`, `matrix`, `cyberpunk`,
//! `tokyo-night`, `catppuccin`, `nord`) and thick-bordered HUD widget helpers.

use std::sync::atomic::{AtomicUsize, Ordering};

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

use crate::{NodeDecision, ProviderCategory};

// Canonical NERV base constants preserved as semantic slot tags and external API constants.
pub const AMBER: Color = Color::Rgb(255, 152, 0);
pub const NEON_GREEN: Color = Color::Rgb(0, 230, 118);
pub const CYAN: Color = Color::Rgb(0, 216, 255);
pub const CRIMSON: Color = Color::Rgb(255, 61, 87);
pub const GOLD: Color = Color::Rgb(255, 214, 0);
pub const PURPLE: Color = Color::Rgb(168, 85, 247);
pub const STEEL: Color = Color::Rgb(140, 150, 170);
pub const DARK_BG: Color = Color::Rgb(16, 16, 24);

/// Complete 10-slot terminal color palette for all HUD screens and Markdown blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePalette {
    pub amber: Color,
    pub neon_green: Color,
    pub cyan: Color,
    pub crimson: Color,
    pub gold: Color,
    pub purple: Color,
    pub steel: Color,
    pub dark_bg: Color,
    pub prose_fg: Color,
    pub code_bg: Color,
}

/// Named built-in theme preset selectable via `/themes` or `3:SETTINGS -> 2:CTX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePreset {
    pub id: &'static str,
    pub name: &'static str,
    pub description_en: &'static str,
    pub description_ru: &'static str,
    pub palette: ThemePalette,
}

impl ThemePreset {
    /// Returns the localized description for the active UI language.
    pub fn description(self) -> &'static str {
        crate::i18n::tr(self.description_en, self.description_ru)
    }
}

/// Interactive `/themes` modal state supporting live `↑/↓` palette preview and `Esc` rollback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePickerState {
    pub cursor: usize,
    pub previous_theme: String,
}

impl ThemePickerState {
    /// Returns the theme ID currently highlighted for live preview.
    pub fn preview_id(&self) -> &'static str {
        THEMES[self.cursor.min(THEMES.len() - 1)].id
    }
}

pub const DEFAULT_THEME_ID: &str = "nerv";

const THEMES: &[ThemePreset] = &[
    ThemePreset {
        id: "nerv",
        name: "Evangelion NERV",
        description_en: "Classic NERV terminal: amber, MAGI neon green, and cyan",
        description_ru: "Классический терминал NERV: янтарь, неоново-зелёный MAGI и циан",
        palette: ThemePalette {
            amber: AMBER,
            neon_green: NEON_GREEN,
            cyan: CYAN,
            crimson: CRIMSON,
            gold: GOLD,
            purple: PURPLE,
            steel: STEEL,
            dark_bg: DARK_BG,
            prose_fg: Color::Rgb(230, 235, 245),
            code_bg: Color::Rgb(24, 28, 42),
        },
    },
    ThemePreset {
        id: "unit-01",
        name: "EVA Unit-01",
        description_en: "EVA Unit-01 violet armor, acid green neon, and AT-Field gold",
        description_ru: "Фиолетовая броня Евы-01, кислотно-зелёный неон и золото AT-поля",
        palette: ThemePalette {
            amber: Color::Rgb(179, 102, 255),
            neon_green: Color::Rgb(57, 255, 20),
            cyan: Color::Rgb(77, 238, 234),
            crimson: Color::Rgb(255, 42, 85),
            gold: Color::Rgb(255, 174, 0),
            purple: Color::Rgb(216, 112, 255),
            steel: Color::Rgb(154, 142, 184),
            dark_bg: Color::Rgb(18, 11, 30),
            prose_fg: Color::Rgb(236, 230, 250),
            code_bg: Color::Rgb(29, 18, 48),
        },
    },
    ThemePreset {
        id: "unit-02",
        name: "EVA Unit-02",
        description_en: "Asuka's EVA Unit-02 crimson frame, fiery gold, and warm amber",
        description_ru: "Алый корпус Евы-02 Аски, огненное золото и тёплый янтарь",
        palette: ThemePalette {
            amber: Color::Rgb(255, 72, 56),
            neon_green: Color::Rgb(255, 196, 0),
            cyan: Color::Rgb(255, 140, 66),
            crimson: Color::Rgb(255, 32, 78),
            gold: Color::Rgb(255, 221, 87),
            purple: Color::Rgb(255, 107, 157),
            steel: Color::Rgb(180, 148, 148),
            dark_bg: Color::Rgb(24, 12, 14),
            prose_fg: Color::Rgb(248, 234, 232),
            code_bg: Color::Rgb(38, 19, 22),
        },
    },
    ThemePreset {
        id: "matrix",
        name: "Matrix Phosphor",
        description_en: "Monochrome green CRT phosphor, emerald accents, and black screen",
        description_ru: "Монохромный зелёный ЭЛТ-фосфор, изумрудные акценты и чёрный экран",
        palette: ThemePalette {
            amber: Color::Rgb(0, 255, 102),
            neon_green: Color::Rgb(128, 255, 170),
            cyan: Color::Rgb(0, 214, 143),
            crimson: Color::Rgb(255, 64, 96),
            gold: Color::Rgb(184, 255, 77),
            purple: Color::Rgb(64, 224, 160),
            steel: Color::Rgb(92, 158, 118),
            dark_bg: Color::Rgb(7, 16, 10),
            prose_fg: Color::Rgb(204, 255, 220),
            code_bg: Color::Rgb(12, 28, 18),
        },
    },
    ThemePreset {
        id: "cyberpunk",
        name: "Cyberpunk Neon",
        description_en: "Night neon: hot magenta, electric cyan, and acid yellow",
        description_ru: "Ночной неон: горячая маджента, электрический циан и кислотно-жёлтый",
        palette: ThemePalette {
            amber: Color::Rgb(255, 42, 133),
            neon_green: Color::Rgb(0, 255, 159),
            cyan: Color::Rgb(0, 240, 255),
            crimson: Color::Rgb(255, 51, 85),
            gold: Color::Rgb(252, 238, 9),
            purple: Color::Rgb(189, 0, 255),
            steel: Color::Rgb(142, 148, 180),
            dark_bg: Color::Rgb(15, 12, 26),
            prose_fg: Color::Rgb(235, 238, 252),
            code_bg: Color::Rgb(25, 20, 44),
        },
    },
    ThemePreset {
        id: "tokyo-night",
        name: "Tokyo Night",
        description_en: "Soft indigo, lavender, teal, and deep slate background",
        description_ru: "Мягкий индиго, лаванда, бирюза и глубокий сланцевый фон",
        palette: ThemePalette {
            amber: Color::Rgb(122, 162, 247),
            neon_green: Color::Rgb(158, 206, 106),
            cyan: Color::Rgb(115, 218, 202),
            crimson: Color::Rgb(247, 118, 142),
            gold: Color::Rgb(224, 175, 104),
            purple: Color::Rgb(187, 154, 247),
            steel: Color::Rgb(132, 142, 176),
            dark_bg: Color::Rgb(26, 27, 38),
            prose_fg: Color::Rgb(192, 202, 245),
            code_bg: Color::Rgb(36, 40, 59),
        },
    },
    ThemePreset {
        id: "catppuccin",
        name: "Catppuccin Mocha",
        description_en: "Pastel mocha: lavender, mint, peach, and soft dark background",
        description_ru: "Пастельный мокко: лаванда, мята, персик и мягкий тёмный фон",
        palette: ThemePalette {
            amber: Color::Rgb(203, 166, 247),
            neon_green: Color::Rgb(166, 227, 161),
            cyan: Color::Rgb(137, 220, 235),
            crimson: Color::Rgb(243, 139, 168),
            gold: Color::Rgb(249, 226, 175),
            purple: Color::Rgb(245, 194, 231),
            steel: Color::Rgb(147, 153, 178),
            dark_bg: Color::Rgb(30, 30, 46),
            prose_fg: Color::Rgb(205, 214, 244),
            code_bg: Color::Rgb(49, 50, 68),
        },
    },
    ThemePreset {
        id: "nord",
        name: "Nordic Frost",
        description_en: "Arctic ice blue, aurora green, and polar night",
        description_ru: "Арктический голубой лёд, северное сияние и полярная ночь",
        palette: ThemePalette {
            amber: Color::Rgb(136, 192, 208),
            neon_green: Color::Rgb(163, 190, 140),
            cyan: Color::Rgb(129, 161, 193),
            crimson: Color::Rgb(191, 97, 106),
            gold: Color::Rgb(235, 203, 139),
            purple: Color::Rgb(180, 142, 173),
            steel: Color::Rgb(144, 153, 171),
            dark_bg: Color::Rgb(36, 41, 51),
            prose_fg: Color::Rgb(229, 233, 240),
            code_bg: Color::Rgb(46, 52, 64),
        },
    },
];

static ACTIVE_THEME_IDX: AtomicUsize = AtomicUsize::new(0);

/// Returns all built-in theme presets in display order.
pub const fn all_themes() -> &'static [ThemePreset] {
    THEMES
}

/// Resolves a theme index by exact ID, normalized slug, or unambiguous prefix.
pub fn find_theme_index(query: &str) -> Option<usize> {
    let norm = query.trim().to_ascii_lowercase().replace('_', "-");
    if norm.is_empty() {
        return None;
    }
    if let Some(idx) = THEMES.iter().position(|t| t.id == norm) {
        return Some(idx);
    }
    THEMES
        .iter()
        .position(|t| t.id.starts_with(&norm) || t.name.to_ascii_lowercase().contains(&norm))
}

/// Resolves a `ThemePreset` by ID, falling back to `"nerv"` if unrecognized.
pub fn resolve_theme(id: &str) -> &'static ThemePreset {
    let idx = find_theme_index(id).unwrap_or(0);
    &THEMES[idx]
}

/// Returns the currently active global theme preset.
pub fn active_theme() -> &'static ThemePreset {
    let idx = ACTIVE_THEME_IDX.load(Ordering::Relaxed);
    &THEMES[idx.min(THEMES.len() - 1)]
}

/// Returns the active 10-slot `ThemePalette`.
pub fn palette() -> ThemePalette {
    active_theme().palette
}

/// Activates a theme by ID/prefix if found, returning the activated preset.
pub fn set_active_theme(id: &str) -> Option<&'static ThemePreset> {
    let idx = find_theme_index(id)?;
    ACTIVE_THEME_IDX.store(idx, Ordering::Relaxed);
    Some(&THEMES[idx])
}

/// Steps forward or backward across `THEMES` relative to `current_id`, activating and returning it.
pub fn cycle_theme_from(current_id: &str, delta: isize) -> &'static ThemePreset {
    let cur = find_theme_index(current_id).unwrap_or(0) as isize;
    let next = (cur + delta).rem_euclid(THEMES.len() as isize) as usize;
    ACTIVE_THEME_IDX.store(next, Ordering::Relaxed);
    &THEMES[next]
}

/// Remaps canonical NERV semantic slot colors (such as stored `chat_log` speaker tags) into the active theme.
pub fn remap_color(c: Color) -> Color {
    let p = palette();
    if c == AMBER {
        p.amber
    } else if c == NEON_GREEN {
        p.neon_green
    } else if c == CYAN {
        p.cyan
    } else if c == CRIMSON {
        p.crimson
    } else if c == GOLD {
        p.gold
    } else if c == PURPLE {
        p.purple
    } else if c == STEEL {
        p.steel
    } else if c == DARK_BG {
        p.dark_bg
    } else {
        c
    }
}

/// Returns a foreground-colored style.
pub fn fg(c: Color) -> Style {
    Style::default().fg(c)
}

/// Returns a bold foreground-colored style.
pub fn bold(c: Color) -> Style {
    Style::default().fg(c).add_modifier(Modifier::BOLD)
}

/// Returns an inverted highlight style (`palette().dark_bg` on `bg`).
pub fn badge(bg: Color) -> Style {
    Style::default()
        .fg(palette().dark_bg)
        .bg(bg)
        .add_modifier(Modifier::BOLD)
}

/// Builds a thick-bordered (`┏━┓┃┗┛`) container block using the active theme background.
pub fn thick_block(title: impl Into<String>, border_color: Color) -> Block<'static> {
    Block::default()
        .title(Line::styled(title.into(), bold(border_color)))
        .borders(Borders::ALL)
        .border_type(BorderType::Thick)
        .border_style(fg(border_color))
        .style(Style::default().bg(palette().dark_bg))
}

/// Maps a MAGI node consensus state to its active-theme HUD indicator color.
pub fn decision_color(d: NodeDecision) -> Color {
    let p = palette();
    match d {
        NodeDecision::Pending => p.steel,
        NodeDecision::Running => p.cyan,
        NodeDecision::Accept => p.neon_green,
        NodeDecision::Conditional => p.gold,
        NodeDecision::Reject | NodeDecision::Failed => p.crimson,
    }
}

/// Returns a short display tag and active-theme color for a provider billing/transport category.
pub fn category_badge(cat: ProviderCategory) -> (&'static str, Color) {
    let p = palette();
    match cat {
        ProviderCategory::SubscriptionCli => ("[SUBSCRIPTION]", p.cyan),
        ProviderCategory::ApiToken => ("[API TOKEN]", p.gold),
        ProviderCategory::LocalModel => ("[LOCAL SERVER]", p.purple),
    }
}

/// Renders the centered `/themes` live-preview modal over any active screen.
pub fn draw_theme_picker_modal(
    frame: &mut Frame,
    area: Rect,
    picker: &ThemePickerState,
    saved_theme_id: &str,
) {
    let p = palette();
    let w = area.width.saturating_sub(8).clamp(38, 84);
    let h = (THEMES.len() as u16 + 5)
        .min(area.height.saturating_sub(2))
        .max(8);
    let popup = Rect::new(
        area.x + (area.width.saturating_sub(w)) / 2,
        area.y + (area.height.saturating_sub(h)) / 2,
        w,
        h,
    );
    frame.render_widget(Clear, popup);

    let sel = picker.cursor.min(THEMES.len() - 1);
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(THEMES.len() + 3);
    lines.push(Line::styled(
        crate::i18n::tr(
            "Use ↑/↓ arrows to live-preview the UI theme in real time:",
            "Стрелки ↑/↓ переключают живое превью интерфейса в реальном времени:",
        ),
        fg(p.steel),
    ));
    for (idx, t) in THEMES.iter().enumerate() {
        let saved_mark = if t.id == saved_theme_id { " ★" } else { "" };
        let tp = t.palette;
        if idx == sel {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("▸ {:<12} {:<18}{saved_mark} ", t.id, t.name),
                    badge(p.amber),
                ),
                Span::styled(" ██", fg(tp.amber)),
                Span::styled("██", fg(tp.neon_green)),
                Span::styled("██", fg(tp.cyan)),
                Span::styled("██ ", fg(tp.gold)),
            ]));
        } else {
            lines.push(Line::from(vec![
                Span::styled("  ", fg(p.steel)),
                Span::styled(format!("{:<12} ", t.id), bold(p.cyan)),
                Span::styled(format!("{:<18}{saved_mark} ", t.name), fg(p.prose_fg)),
                Span::styled(" ██", fg(tp.amber)),
                Span::styled("██", fg(tp.neon_green)),
                Span::styled("██", fg(tp.cyan)),
                Span::styled("██", fg(tp.gold)),
            ]));
        }
    }
    lines.push(Line::styled(
        format!(
            "{}: {}",
            crate::i18n::tr("Description", "Описание"),
            THEMES[sel].description()
        ),
        fg(p.gold),
    ));
    lines.push(Line::styled(
        crate::i18n::tr(
            "[↑/↓] Preview Theme  [Enter] Save Theme  [Esc] Cancel",
            "[↑/↓] Превью темы  [Enter] Сохранить тему  [Esc] Отмена",
        ),
        bold(p.neon_green),
    ));

    frame.render_widget(
        Paragraph::new(lines)
            .block(thick_block(
                crate::i18n::tr(
                    " THEMES // SELECT COLOR THEME ",
                    " THEMES // ВЫБОР ЦВЕТОВОЙ ТЕМЫ ",
                ),
                p.amber,
            ))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

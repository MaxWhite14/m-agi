//! Shared TUI application state and outer Evangelion HUD frame rendering.

use std::cell::RefCell;
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Color;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::config::{AppConfig, OrchestrationRole};
use crate::loadout_bridge::{ApplyReport, BridgeState};
use crate::media::DEFAULT_IMAGE_PROMPT;
use crate::memory::{RecallHit, EVOLVE_SIGNAL_THRESHOLD};
use crate::provider::ProviderStatus;
use crate::{
    ActivityEvent, EvolutionGeneration, FailureSignal, GenerationStatus, ImageAttachment,
    MagiNodeRole, NodeDecision, PlanStep, ProviderCategory, SubagentTrace,
};

use super::shortcuts::{KeyStroke, ShortcutMap, ShortcutRecorder};
use super::theme::{self, ThemePalette, ThemePickerState};

/// Three-level keyboard focus hierarchy for Mac-friendly arrow navigation (`TopTabs <-> SubTabs <-> Content`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavFocus {
    #[default]
    Content,
    SubTabs,
    TopTabs,
}

/// Top-level interactive screen tabs in the M-AGI HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveScreen {
    Chat,
    Council,
    Settings,
    Guide,
    Evolve,
    ExpHarness,
}

impl ActiveScreen {
    /// Returns all six HUD screens in F-key order.
    pub const fn all() -> [Self; 6] {
        [
            Self::Chat,
            Self::Council,
            Self::Settings,
            Self::Guide,
            Self::Evolve,
            Self::ExpHarness,
        ]
    }
    /// Returns zero-based tab index.
    pub const fn index(self) -> usize {
        self as usize
    }
    /// Returns compact tab label rendered in the HUD chrome.
    pub const fn label(self) -> &'static str {
        [
            "1:CHAT",
            "2:MAGI",
            "3:SETTINGS",
            "4:GUIDE",
            "5:EVOLVE",
            "6:EXP.HARNESS",
        ][self as usize]
    }
    /// Returns whether this screen displays an interactive secondary sub-tab strip.
    pub const fn has_sub_tabs(self) -> bool {
        matches!(self, Self::Settings | Self::ExpHarness)
    }
}

/// Inline text-entry modal state on `5:EVOLVE` (direct edit, custom goal, or child fork).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvolveInputMode {
    /// `[e]` Edit selected generation's payload text (re-vetted by constitutional gates).
    EditPayload { gen_id: i64, buffer: String },
    /// `[g]` Run evolution loop (`[1..5] <goal>`).
    RunGoal { buffer: String },
    /// `[f]` Fork a new child generation from `parent_id` with a refinement instruction.
    ForkChild { parent_id: i64, buffer: String },
}

/// Top-level folder on `5:EVOLVE` (`1) Accepted`, `2) Reversed`, `3) Awaiting`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvolveFolder {
    Accepted,
    Reversed,
    Awaiting,
}

impl EvolveFolder {
    pub const ALL: [Self; 3] = [Self::Accepted, Self::Reversed, Self::Awaiting];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Accepted => "Accepted",
            Self::Reversed => "Reversed",
            Self::Awaiting => "Awaiting",
        }
    }

    pub fn subtitle_ru(self) -> &'static str {
        match self {
            Self::Accepted => crate::i18n::tr(
                "Applied edits (merged into skills and project)",
                "Применённые правки (влиты в скиллы и проект)",
            ),
            Self::Reversed => crate::i18n::tr(
                "Rolled back and rejected edits",
                "Откатанные и отменённые правки",
            ),
            Self::Awaiting => crate::i18n::tr(
                "Awaiting decision (not yet applied or rolled back)",
                "Ожидают решения (не применены и не откатаны)",
            ),
        }
    }

    pub const fn for_status(st: crate::GenerationStatus) -> Self {
        match st {
            crate::GenerationStatus::Active => Self::Accepted,
            crate::GenerationStatus::PendingApproval => Self::Awaiting,
            crate::GenerationStatus::RolledBack
            | crate::GenerationStatus::Inactive
            | crate::GenerationStatus::Rejected => Self::Reversed,
        }
    }
}

/// Action confirmed via `YES / NO` popup and animated to `DONE` on `5:EVOLVE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvolveFixAction {
    Apply,
    Reverse,
}

/// Context confirmation modal (`Apply evolved fix? YES NO` / `Reverse evolved fix? YES NO`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvolveConfirmModal {
    pub action: EvolveFixAction,
    pub gen_id: i64,
    pub short_title: String,
    pub choice_yes: bool,
}

/// Progress animation modal culminating in `DONE` (green for Apply, red for Reverse).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvolveAnimModal {
    pub action: EvolveFixAction,
    pub short_title: String,
    /// `1..=3`, where `3` renders `DONE`.
    pub stage: u8,
    /// Ticks elapsed while holding `stage == 3` before auto-close.
    pub hold_ticks: u8,
    pub error: Option<String>,
}

/// Three-level drill-down state for `3:SETTINGS -> 4:MODELS` (`Folders -> Providers -> ProviderModels`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelsNav {
    Folders,
    Providers(ProviderCategory),
    ProviderModels {
        category: ProviderCategory,
        provider_id: String,
    },
}

/// Masked API-key entry modal inside `3:SETTINGS -> 4:MODELS` (`[a]` on an API provider).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKeyInputModal {
    pub provider_id: String,
    pub provider_label: String,
    pub env_var: String,
    pub buffer: String,
}

/// Base-URL editor modal inside `3:SETTINGS -> 4:MODELS` (`[u]` on an API or Offline provider).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseUrlInputModal {
    pub provider_id: String,
    pub provider_label: String,
    pub buffer: String,
}

/// Deferred interactive subscription CLI login executed while the TUI is temporarily suspended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingTerminalAuth {
    pub provider_id: String,
    pub binary: String,
    pub args: Vec<String>,
    pub display_cmd: String,
}

/// Ranked model/provider match used by `4:MODELS` live search and `[i]` autocomplete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSearchHit {
    pub provider_id: String,
    pub provider_label: String,
    pub category: ProviderCategory,
    pub model: String,
    pub ready: bool,
    pub score: i32,
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut hay_chars = haystack.chars();
    for nc in needle.chars() {
        if !hay_chars.any(|hc| hc == nc) {
            return false;
        }
    }
    true
}

/// Scores a model/provider candidate against a whitespace-tokenized search query.
pub fn score_model_query(
    query: &str,
    candidate_id: &str,
    candidate_label: &str,
    ready: bool,
) -> Option<i32> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(if ready { 50 } else { 0 });
    }
    let id_low = candidate_id.to_lowercase();
    let hay = format!("{id_low} {}", candidate_label.to_lowercase());
    let tokens: Vec<&str> = q.split_whitespace().collect();
    let single_subseq = tokens.len() == 1 && tokens[0].chars().count() >= 2;
    let mut all_substr = true;
    for tok in &tokens {
        if hay.contains(tok) {
            continue;
        }
        all_substr = false;
        if !(single_subseq && is_subsequence(tok, &id_low)) {
            return None;
        }
    }

    let mut score: i32 = 0;
    if id_low == q {
        score += 1000;
    }
    let after_at = id_low.split_once('@').map(|(_, m)| m);
    let after_slash = id_low.rsplit_once('/').map(|(_, m)| m);
    let model_prefix = after_at.is_some_and(|m| m.starts_with(&q))
        || after_slash.is_some_and(|m| m.starts_with(&q));
    if id_low.starts_with(&q) || model_prefix {
        score += 500;
    }
    if id_low.contains(&q) {
        score += 250;
    }
    score += if all_substr { 120 } else { 40 };
    if ready {
        score += 350;
    }
    if candidate_label.trim_start().starts_with("[SUB]") {
        score += 120;
    }
    score -= candidate_id.len().min(60) as i32;
    Some(score)
}

/// Returns the full `best_candidate` string to complete on `Tab` when it differs from `typed`.
pub fn compute_ghost_completion(typed: &str, best_candidate: &str) -> Option<String> {
    if best_candidate.is_empty() || best_candidate == typed {
        None
    } else {
        Some(best_candidate.to_string())
    }
}

/// Returns the inline ghost completion suffix (or ` → <best>`) for a typed query.
pub fn ghost_hint_suffix(typed: &str, best: &str) -> String {
    if typed.is_empty() || best.is_empty() || best == typed {
        return String::new();
    }
    let typed_chars: Vec<char> = typed.chars().collect();
    let best_chars: Vec<char> = best.chars().collect();
    if typed_chars.len() < best_chars.len()
        && typed_chars
            .iter()
            .zip(best_chars.iter())
            .all(|(tc, bc)| tc.to_lowercase().eq(bc.to_lowercase()))
    {
        best_chars[typed_chars.len()..].iter().collect()
    } else {
        format!(" → {best}")
    }
}

/// Folder definitions for the top level of `4:MODELS`.
pub fn model_folder_defs() -> [(ProviderCategory, &'static str, &'static str); 3] {
    [
        (
            ProviderCategory::SubscriptionCli,
            "SUBSCRIPTIONS",
            crate::i18n::tr(
                "CLI subscriptions (agy, codex, zcode, claude, opencode, gemini, hermes)",
                "Подписки CLI (agy, codex, zcode, claude, opencode, gemini, hermes)",
            ),
        ),
        (
            ProviderCategory::ApiToken,
            "API",
            crate::i18n::tr(
                "Cloud APIs by key (OpenRouter, OpenAI, Anthropic, Gemini, DeepSeek, GLM)",
                "Облачные API по ключам (OpenRouter, OpenAI, Anthropic, Gemini, DeepSeek, GLM)",
            ),
        ),
        (
            ProviderCategory::LocalModel,
            "OFFLINE",
            crate::i18n::tr(
                "Local servers (Ollama, vLLM, NVIDIA Triton, llama.cpp)",
                "Локальные серверы (Ollama, vLLM, NVIDIA Triton, llama.cpp)",
            ),
        ),
    ]
}

/// Returns the braille spinner glyph for animation frame `tick`.
pub fn spinner_frame(tick: usize) -> &'static str {
    ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][tick % 10]
}

/// Live render state for one of the three MAGI consensus columns.
#[derive(Debug, Clone)]
pub struct CouncilColumnView {
    pub role: MagiNodeRole,
    pub provider_id: String,
    pub model: String,
    pub decision: NodeDecision,
    pub output: String,
    pub thinking: String,
    pub activities: Vec<ActivityEvent>,
}

/// Origin screen/state for an apply modal so conflict overwrite can re-run the same apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ApplySource {
    #[default]
    Settings,
    ExpHarness,
}

/// Four-stage canonical post-apply MAGI vote overlay state.
#[derive(Debug, Clone, Default)]
pub struct ApplyModalState {
    pub stage: u8,
    pub conflict_count: usize,
    pub summary: String,
    pub conflicts: Vec<String>,
    pub overwritten: Vec<String>,
    pub backups: Vec<String>,
    pub error: Option<String>,
    pub target_dir: std::path::PathBuf,
    pub source: ApplySource,
}

/// Sub-tabs inside `F3 3:SETTINGS` (`1:CORE`, `2:CTX`, `3:SHORTCUTS`, `4:MODELS`, `5:MAP`, `6:CATALOG`) for the current project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Core,
    Ctx,
    Shortcuts,
    Models,
    Map,
    Catalog,
}

impl SettingsTab {
    /// Returns all six SETTINGS sub-tabs in display order.
    pub const fn all() -> [Self; 6] {
        [
            Self::Core,
            Self::Ctx,
            Self::Shortcuts,
            Self::Models,
            Self::Map,
            Self::Catalog,
        ]
    }
    /// Returns compact sub-tab label.
    pub const fn label(self) -> &'static str {
        [
            "1:CORE",
            "2:CTX",
            "3:SHORTCUTS",
            "4:MODELS",
            "5:MAP",
            "6:CATALOG",
        ][self as usize]
    }
}

/// Sub-tabs inside `F6 6:EXP.HARNESS` (`1:CORE`, `2:TARGET`, `3:SHOW`) for external project export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpHarnessTab {
    Core,
    Target,
    Show,
}

impl ExpHarnessTab {
    /// Returns all three EXP.HARNESS sub-tabs in display order.
    pub const fn all() -> [Self; 3] {
        [Self::Core, Self::Target, Self::Show]
    }
    /// Returns compact sub-tab label.
    pub const fn label(self) -> &'static str {
        ["1:CORE", "2:TARGET", "3:SHOW"][self as usize]
    }
}

/// Compatibility alias for the `6:EXP.HARNESS` sub-tab enum.
pub type ForgeTab = ExpHarnessTab;

/// Drillable folder item inside `1:CORE` (core groups, domain packs, rules, builds).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreFolder {
    CoreGroup(usize),
    Pack(&'static str),
    Rules,
    Builds,
}

/// Interactive project folder selector modal state inside `6:EXP.HARNESS -> 2:TARGET`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPickerState {
    pub input: String,
    pub subdirs: Vec<String>,
    pub dir_cursor: usize,
    pub error: Option<String>,
}

/// Minimum line count at which a pasted text block auto-collapses into `[PASTE_N]`.
pub const LARGE_PASTE_MIN_LINES: usize = 5;
/// Minimum character count at which a pasted text block auto-collapses into `[PASTE_N]`.
pub const LARGE_PASTE_MIN_CHARS: usize = 240;

/// Underlying data carried by a collapsible `[IMAGE_N]` or `[PASTE_N]` chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChipPayload {
    Image(ImageAttachment),
    Paste {
        text: String,
        line_count: usize,
        byte_len: usize,
    },
}

/// Expandable/collapsible inline token (`[IMAGE_1]`, `[PASTE_1]`) in input or chat history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineChip {
    pub token: String,
    pub payload: ChipPayload,
    pub expanded: bool,
}

/// Maximum number of concurrent chat sessions addressable via `Alt+1..=Alt+9`.
pub const MAX_CHAT_SESSIONS: usize = 9;

/// Attention state shown on a session pill under the chat window when background work finishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAttention {
    None,
    ReplyReady,
    Question,
    ShellDone,
    Error,
}

impl SessionAttention {
    /// Short localized badge rendered on the session bar under the chat window.
    pub fn badge_ru(self) -> &'static str {
        match self {
            Self::None => "",
            Self::ReplyReady => crate::i18n::tr("! REPLY", "! ОТВЕТ"),
            Self::Question => crate::i18n::tr("! QUESTION", "! ВОПРОС"),
            Self::ShellDone => crate::i18n::tr("! SHELL ✓", "! SHELL ✓"),
            Self::Error => crate::i18n::tr("! ERROR", "! ОШИБКА"),
        }
    }
}

/// Clickable target on the bottom `Sessions:` bar under the `INPUT` composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionBarHit {
    Select(usize),
    CreateNew,
    CloseActive,
}

/// Active inter-session reply route delivering a peer session's response back to its caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRelayRoute {
    pub target_uid: u64,
    pub caller_uid: u64,
    pub caller_idx_1based: usize,
    pub target_idx_1based: usize,
    pub remaining_rounds: u8,
    pub hop_depth: u8,
}

/// Generates a persistent session identifier scoped by Unix timestamp and slot UID.
pub fn new_session_persist_id(uid: u64) -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("s-{secs}-{uid}")
}

/// Maps canonical HUD palette colors to short persistence tags for SQLite session logs.
pub fn color_to_tag(c: Color) -> &'static str {
    match c {
        theme::AMBER => "amber",
        theme::CYAN => "cyan",
        theme::NEON_GREEN => "green",
        theme::CRIMSON => "crimson",
        theme::GOLD => "gold",
        theme::STEEL => "steel",
        theme::PURPLE => "purple",
        _ => "white",
    }
}

/// Reverses `color_to_tag` back to the canonical ratatui `Color` (defaults to `Color::White`).
pub fn tag_to_color(tag: &str) -> Color {
    match tag {
        "amber" => theme::AMBER,
        "cyan" => theme::CYAN,
        "green" => theme::NEON_GREEN,
        "crimson" => theme::CRIMSON,
        "gold" => theme::GOLD,
        "steel" => theme::STEEL,
        "purple" => theme::PURPLE,
        _ => Color::White,
    }
}

/// Modal picker state for `/resume` saved workspace sessions.
#[derive(Debug, Clone)]
pub struct ResumePickerState {
    pub sessions: Vec<crate::memory::SavedSessionSummary>,
    pub cursor: usize,
}

/// Interactive custom numeric editor and preset picker for `2:CTX` / `2:TARGET` knobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CtxValueModal {
    pub key: String,
    pub label: String,
    pub unit: String,
    pub choices: Vec<usize>,
    pub cursor: usize,
    pub input: String,
    pub for_exp_harness: bool,
}

/// Interactive confirmation prompt when an API/local model invokes `run_shell`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingShellConfirm {
    pub session_uid: u64,
    pub turn_seq: u64,
    pub canonical_id: String,
    pub command: String,
    pub choice_yes: bool,
}

/// A decomposed swarm plan waiting for explicit user approval before launching worker waves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSwarmPlan {
    pub task: String,
    pub plan_json: String,
    pub knowledge_prefix: String,
    pub slice_count: usize,
    pub wave_count: usize,
}

/// Lifecycle stage of the interactive Skill Builder modal (`[n]` in `1:CORE` or `/new-skill`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillBuilderStage {
    InputIdea,
    Generating,
    Review {
        draft: Box<crate::skill_hub::SkillDraft>,
        groups: Vec<String>,
        group_cursor: usize,
        editing_group: bool,
        custom_group_input: String,
        error: Option<String>,
    },
}

/// Modal state for describing, reviewing, and creating a custom skill in `~/.config/m-agi/skills/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillBuilderModal {
    pub idea: String,
    pub stage: SkillBuilderStage,
    pub error: Option<String>,
}

/// Snapshot/metadata for one chat session tab (parked state is populated while inactive).
#[derive(Debug, Clone)]
pub struct SessionSlot {
    pub uid: u64,
    pub persist_id: String,
    pub title: String,
    pub chat_log: Vec<(String, String, Color)>,
    pub input_buffer: String,
    pub input_cursor: usize,
    pub chips: Vec<InlineChip>,
    pub next_image_idx: usize,
    pub next_paste_idx: usize,
    pub chat_scroll: u16,
    pub chat_scroll_pos: f32,
    pub chat_scroll_target: f32,
    pub chat_scroll_animating: bool,
    pub chat_follow_tail: bool,
    pub streaming: bool,
    pub shell_running: bool,
    pub shell_output_lines: Vec<String>,
    pub shell_overflow_lines: usize,
    pub live_activities: Vec<ActivityEvent>,
    pub live_thought: String,
    pub live_plan_steps: Vec<PlanStep>,
    pub plan_from_provider: bool,
    pub live_action_summary: String,
    pub live_subagents: Vec<SubagentTrace>,
    pub turn_completed_ops: usize,
    pub context_tokens: usize,
    pub masked_count: usize,
    pub compacted_count: usize,
    pub last_risk_pct: u8,
    pub attention: SessionAttention,
    pub model_override: Option<String>,
    pub live_thinking_full: String,
    pub chat_thoughts: std::collections::BTreeMap<usize, String>,
}

impl SessionSlot {
    /// Creates an empty chat session slot initialized with default counters and `base_tokens`.
    pub fn new_empty(uid: u64, index_1based: usize, base_tokens: usize) -> Self {
        Self {
            uid,
            persist_id: new_session_persist_id(uid),
            title: format!("{} {index_1based}", crate::i18n::tr("Session", "Сессия")),
            chat_log: Vec::new(),
            input_buffer: String::new(),
            input_cursor: 0,
            chips: Vec::new(),
            next_image_idx: 1,
            next_paste_idx: 1,
            chat_scroll: 0,
            chat_scroll_pos: 0.0,
            chat_scroll_target: 0.0,
            chat_scroll_animating: false,
            chat_follow_tail: true,
            streaming: false,
            shell_running: false,
            shell_output_lines: Vec::new(),
            shell_overflow_lines: 0,
            live_activities: Vec::new(),
            live_thought: String::new(),
            live_plan_steps: Vec::new(),
            plan_from_provider: false,
            live_action_summary: String::new(),
            live_subagents: Vec::new(),
            turn_completed_ops: 0,
            context_tokens: base_tokens,
            masked_count: 0,
            compacted_count: 0,
            last_risk_pct: 0,
            attention: SessionAttention::None,
            model_override: None,
            live_thinking_full: String::new(),
            chat_thoughts: std::collections::BTreeMap::new(),
        }
    }
}

/// Derives a compact tab title from the first non-empty line of `prompt`, truncated cleanly at 18 chars.
pub fn derive_session_title(prompt: &str, fallback_idx_1based: usize) -> String {
    let Some(first_line) = prompt.lines().map(str::trim).find(|l| !l.is_empty()) else {
        return format!(
            "{} {fallback_idx_1based}",
            crate::i18n::tr("Session", "Сессия")
        );
    };
    let cleaned = first_line.trim_start_matches(['!', '/']).trim();
    if cleaned.is_empty() {
        return format!(
            "{} {fallback_idx_1based}",
            crate::i18n::tr("Session", "Сессия")
        );
    }
    if cleaned.chars().count() > 18 {
        let head: String = cleaned.chars().take(17).collect();
        format!("{head}…")
    } else {
        cleaned.to_string()
    }
}

/// Cached visual-row geometry of `1:CHAT` for exact clamped scrolling, chip clicks, and multi-page text selection.
#[derive(Debug, Clone, Default)]
pub struct ChatLayoutCache {
    pub chat_inner: Rect,
    pub max_scroll: u16,
    pub effective_scroll: u16,
    /// `(plain_text, optional_chip_token)` for each wrapped virtual row `0..total_rows`.
    pub rows: Vec<(String, Option<String>)>,
    /// `(screen_y, x_start, x_end, chip_token)` hitboxes inside the composer/input strip.
    pub input_chip_hits: Vec<(u16, u16, u16, String)>,
    /// `(screen_y, x_start, x_end, target)` hitboxes for clickable session bar pills.
    pub session_tab_hits: Vec<(u16, u16, u16, SessionBarHit)>,
    /// `(screen_y, x_start, x_end, screen)` hitboxes for clickable top HUD screen tabs.
    pub top_tab_hits: Vec<(u16, u16, u16, ActiveScreen)>,
    /// `(screen_y, x_start, x_end, tab)` hitboxes for clickable `3:SETTINGS` sub-tabs.
    pub settings_tab_hits: Vec<(u16, u16, u16, SettingsTab)>,
    /// `(screen_y, x_start, x_end, tab)` hitboxes for clickable `6:EXP.HARNESS` sub-tabs.
    pub exp_tab_hits: Vec<(u16, u16, u16, ExpHarnessTab)>,
}

/// Pure view/controller model rendered at 60 FPS by ratatui views.
pub struct UiModel {
    pub screen: ActiveScreen,
    pub nav_focus: NavFocus,
    pub pending_screen_switch: Option<ActiveScreen>,
    pub config: AppConfig,
    pub providers: Vec<ProviderStatus>,
    pub bridge_state: BridgeState,
    pub chat_log: Vec<(String, String, Color)>,
    pub input_buffer: String,
    pub input_cursor: usize,
    pub input_tracked_len: usize,
    pub input_preferred_col: Option<usize>,
    pub input_history: Vec<String>,
    pub input_history_idx: Option<usize>,
    pub input_history_draft: String,
    pub last_input_activity_tick: usize,
    pub chips: Vec<InlineChip>,
    pub next_image_idx: usize,
    pub next_paste_idx: usize,
    pub chat_scroll: u16,
    pub chat_scroll_pos: f32,
    pub chat_scroll_target: f32,
    pub chat_scroll_animating: bool,
    pub chat_follow_tail: bool,
    pub chat_layout: RefCell<ChatLayoutCache>,
    pub chat_sel_anchor: Option<(usize, usize)>,
    pub chat_sel_head: Option<(usize, usize)>,
    pub chat_mouse_dragging: bool,
    pub last_mouse_pos: (u16, u16),
    pub streaming: bool,
    pub shell_running: bool,
    pub shell_history: Vec<String>,
    pub shell_output_lines: Vec<String>,
    pub shell_overflow_lines: usize,
    pub anim_tick: usize,
    pub stream_elapsed_tenths: u64,
    pub live_activities: Vec<ActivityEvent>,
    pub live_thought: String,
    pub show_thinking: bool,
    pub live_thinking_full: String,
    pub live_thinking_tokens: usize,
    pub chat_thoughts: std::collections::BTreeMap<usize, String>,
    pub live_plan_steps: Vec<PlanStep>,
    pub plan_from_provider: bool,
    pub live_action_summary: String,
    pub live_subagents: Vec<SubagentTrace>,
    pub turn_completed_ops: usize,
    pub slash_cursor: usize,
    pub last_risk_pct: u8,
    pub context_tokens: usize,
    pub masked_count: usize,
    pub compacted_count: usize,
    pub sessions: Vec<SessionSlot>,
    pub active_session_idx: usize,
    pub active_session_uid: u64,
    pub active_persist_id: String,
    pub next_session_uid: u64,
    pub parked_runtimes: std::collections::BTreeMap<u64, super::ParkedSessionRuntime>,
    pub pending_session_action: Option<SessionBarHit>,
    pub pending_relays: Vec<SessionRelayRoute>,
    pub council_task: String,
    pub council_cols: [CouncilColumnView; 3],
    pub council_verdict: String,
    pub settings_tab: SettingsTab,
    pub settings_cursor: usize,
    pub settings_drilled: Option<CoreFolder>,
    pub settings_role_cursor: usize,
    pub code_index: Option<crate::code_index::IndexReport>,
    pub code_index_loading: bool,
    pub catalog: crate::skill_hub::CatalogRegistry,
    pub catalog_drilled: Option<crate::skill_hub::CatalogCategory>,
    pub catalog_search: Option<String>,
    pub catalog_loading: bool,
    pub skill_builder: Option<SkillBuilderModal>,
    pub workflow_install_prompt: Option<bool>,
    pub models_assign_role: Option<OrchestrationRole>,
    pub active_session_model: Option<String>,
    pub models_assign_session: bool,
    pub shortcuts: ShortcutMap,
    pub shortcut_recorder: Option<ShortcutRecorder>,
    pub pending_keys: Vec<KeyStroke>,
    pub exp_state: BridgeState,
    pub exp_tab: ExpHarnessTab,
    pub exp_cursor: usize,
    pub exp_drilled: Option<CoreFolder>,
    pub target_path: String,
    pub path_picker: Option<PathPickerState>,
    pub theme_picker: Option<ThemePickerState>,
    pub resume_picker: Option<ResumePickerState>,
    pub exit_confirm: Option<bool>,
    pub show_preview: Option<ApplyReport>,
    pub apply_modal: Option<ApplyModalState>,
    pub ctx_value_modal: Option<CtxValueModal>,
    pub shell_confirm_modal: Option<PendingShellConfirm>,
    pub pending_swarm_plan: Option<PendingSwarmPlan>,
    pub swarm_running: bool,
    pub models_cursor: usize,
    pub models_nav: ModelsNav,
    pub models_search: Option<String>,
    pub custom_model_input: Option<String>,
    pub api_key_input: Option<ApiKeyInputModal>,
    pub base_url_input: Option<BaseUrlInputModal>,
    pub pending_terminal_auth: Option<PendingTerminalAuth>,
    pub guide_chapter: usize,
    pub guide_scroll: u16,
    pub evolve_enabled: bool,
    pub evolve_pending_signals: usize,
    pub evolve_generations: Vec<EvolutionGeneration>,
    pub evolve_failures: Vec<FailureSignal>,
    pub evolve_cursor: usize,
    pub evolve_scroll: u16,
    pub evolve_running: bool,
    pub evolve_phase: String,
    pub evolve_input: Option<EvolveInputMode>,
    pub evolve_folder_cursor: usize,
    pub evolve_drilled: Option<EvolveFolder>,
    pub evolve_pinned_ids: Vec<i64>,
    pub evolve_confirm: Option<EvolveConfirmModal>,
    pub evolve_anim: Option<EvolveAnimModal>,
    pub recall_query: String,
    pub recall_hits: Vec<RecallHit>,
    pub status_msg: String,
}

impl UiModel {
    /// Initializes a `UiModel` from loaded config, provider probes, and loadout bridge state.
    pub fn new(
        screen: ActiveScreen,
        config: AppConfig,
        providers: Vec<ProviderStatus>,
        bridge_state: BridgeState,
    ) -> Self {
        let col = |role: MagiNodeRole, pid: &str| CouncilColumnView {
            role,
            provider_id: pid.to_string(),
            model: config
                .resolve_provider_spec(pid)
                .map_or("unassigned".into(), |p| p.model),
            decision: NodeDecision::Pending,
            output: String::new(),
            thinking: String::new(),
            activities: Vec::new(),
        };
        let council_cols = [
            col(MagiNodeRole::Melchior1, &config.council.melchior),
            col(MagiNodeRole::Balthasar2, &config.council.balthasar),
            col(MagiNodeRole::Casper3, &config.council.casper),
        ];
        let _ = theme::set_active_theme(&config.theme);
        let shortcuts = ShortcutMap::from_overrides(&config.shortcuts);
        let context_tokens = bridge_state.budget.total_startup_tokens;
        let target_path = bridge_state.target.clone();
        let exp_state = bridge_state.clone();
        let initial_session = SessionSlot::new_empty(1, 1, context_tokens);
        let active_persist_id = initial_session.persist_id.clone();
        Self {
            screen,
            nav_focus: NavFocus::Content,
            pending_screen_switch: None,
            config,
            providers,
            bridge_state,
            chat_log: Vec::new(),
            input_buffer: String::new(),
            input_cursor: 0,
            input_tracked_len: 0,
            input_preferred_col: None,
            input_history: Vec::new(),
            input_history_idx: None,
            input_history_draft: String::new(),
            last_input_activity_tick: 0,
            chips: Vec::new(),
            next_image_idx: 1,
            next_paste_idx: 1,
            chat_scroll: 0,
            chat_scroll_pos: 0.0,
            chat_scroll_target: 0.0,
            chat_scroll_animating: false,
            chat_follow_tail: true,
            chat_layout: RefCell::new(ChatLayoutCache::default()),
            chat_sel_anchor: None,
            chat_sel_head: None,
            chat_mouse_dragging: false,
            last_mouse_pos: (0, 0),
            streaming: false,
            shell_running: false,
            shell_history: Vec::new(),
            shell_output_lines: Vec::new(),
            shell_overflow_lines: 0,
            anim_tick: 0,
            stream_elapsed_tenths: 0,
            live_activities: Vec::new(),
            live_thought: String::new(),
            show_thinking: false,
            live_thinking_full: String::new(),
            live_thinking_tokens: 0,
            chat_thoughts: std::collections::BTreeMap::new(),
            live_plan_steps: Vec::new(),
            plan_from_provider: false,
            live_action_summary: String::new(),
            live_subagents: Vec::new(),
            turn_completed_ops: 0,
            slash_cursor: 0,
            last_risk_pct: 0,
            context_tokens,
            masked_count: 0,
            compacted_count: 0,
            sessions: vec![initial_session],
            active_session_idx: 0,
            active_session_uid: 1,
            active_persist_id,
            next_session_uid: 2,
            parked_runtimes: std::collections::BTreeMap::new(),
            pending_session_action: None,
            pending_relays: Vec::new(),
            council_task: String::new(),
            council_cols,
            council_verdict: String::new(),
            settings_tab: SettingsTab::Core,
            settings_cursor: 0,
            settings_drilled: None,
            settings_role_cursor: 0,
            code_index: None,
            code_index_loading: false,
            catalog: crate::skill_hub::CatalogRegistry::default(),
            catalog_drilled: None,
            catalog_search: None,
            catalog_loading: false,
            skill_builder: None,
            workflow_install_prompt: None,
            models_assign_role: None,
            active_session_model: None,
            models_assign_session: false,
            shortcuts,
            shortcut_recorder: None,
            pending_keys: Vec::new(),
            exp_state,
            exp_tab: ExpHarnessTab::Core,
            exp_cursor: 0,
            exp_drilled: None,
            target_path,
            path_picker: None,
            theme_picker: None,
            resume_picker: None,
            exit_confirm: None,
            show_preview: None,
            apply_modal: None,
            ctx_value_modal: None,
            shell_confirm_modal: None,
            pending_swarm_plan: None,
            swarm_running: false,
            models_cursor: 0,
            models_nav: ModelsNav::Folders,
            models_search: None,
            custom_model_input: None,
            api_key_input: None,
            base_url_input: None,
            pending_terminal_auth: None,
            guide_chapter: 0,
            guide_scroll: 0,
            evolve_enabled: true,
            evolve_pending_signals: 0,
            evolve_generations: Vec::new(),
            evolve_failures: Vec::new(),
            evolve_cursor: 0,
            evolve_scroll: 0,
            evolve_running: false,
            evolve_phase: crate::i18n::tr(
                "IDLE // CONSTITUTIONAL MODE",
                "IDLE // КОНСТИТУЦИОННЫЙ РЕЖИМ",
            )
            .into(),
            evolve_input: None,
            evolve_folder_cursor: 0,
            evolve_drilled: None,
            evolve_pinned_ids: Vec::new(),
            evolve_confirm: None,
            evolve_anim: None,
            recall_query: String::new(),
            recall_hits: Vec::new(),
            status_msg: "SYSTEM READY // NERV TERMINAL".into(),
        }
    }

    fn is_provider_ready(&self, provider_id: &str) -> bool {
        self.providers
            .iter()
            .find(|st| st.profile.id == provider_id)
            .is_some_and(|st| st.ready)
    }

    fn provider_profile(&self, provider_id: &str) -> Option<&crate::config::ProviderProfile> {
        self.config.provider(provider_id).or_else(|| {
            self.providers
                .iter()
                .find(|st| st.profile.id == provider_id)
                .map(|st| &st.profile)
        })
    }

    /// Returns ranked `available_models` of `provider_id` matching `query` (or all if empty).
    pub fn filtered_models_for_provider(&self, provider_id: &str, query: &str) -> Vec<String> {
        let Some(profile) = self.provider_profile(provider_id) else {
            return Vec::new();
        };
        if query.trim().is_empty() {
            return profile.available_models.clone();
        }
        let mut scored: Vec<(i32, usize, &str)> = profile
            .available_models
            .iter()
            .enumerate()
            .filter_map(|(idx, m)| {
                score_model_query(query, m, provider_id, true).map(|score| (score, idx, m.as_str()))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, _, m)| m.to_string()).collect()
    }

    /// Searches models across the current `4:MODELS` scope (`Folders`, `Providers`, or `ProviderModels`).
    pub fn search_models_in_scope(&self, query: &str) -> Vec<ModelSearchHit> {
        let profiles: Vec<&crate::config::ProviderProfile> = match &self.models_nav {
            ModelsNav::Folders => self.config.providers.iter().collect(),
            ModelsNav::Providers(cat) => self
                .config
                .providers
                .iter()
                .filter(|p| p.category == *cat)
                .collect(),
            ModelsNav::ProviderModels { provider_id, .. } => {
                self.provider_profile(provider_id).into_iter().collect()
            }
        };

        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut hits: Vec<ModelSearchHit> = Vec::new();
        for p in profiles {
            let ready = self.is_provider_ready(&p.id);
            let ctx_label = format!("{} {}", p.id, p.label);
            for m in &p.available_models {
                let spec = format!("{}@{m}", p.id);
                let s_model = score_model_query(query, m, &ctx_label, ready);
                let s_spec = score_model_query(query, &spec, &p.label, ready);
                let Some(score) = (match (s_model, s_spec) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                }) else {
                    continue;
                };
                if !seen.insert((p.id.clone(), m.clone())) {
                    continue;
                }
                hits.push(ModelSearchHit {
                    provider_id: p.id.clone(),
                    provider_label: p.label.clone(),
                    category: p.category,
                    model: m.clone(),
                    ready,
                    score,
                });
            }
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        hits.truncate(60);
        hits
    }

    fn provider_category_tag(cat: ProviderCategory) -> &'static str {
        match cat {
            ProviderCategory::SubscriptionCli => "[SUB]",
            ProviderCategory::ApiToken => "[API]",
            ProviderCategory::LocalModel => "[LOCAL]",
        }
    }

    /// Returns `(spec_id, description)` pairs for `/model ` slash-command autocomplete.
    pub fn provider_autocomplete_specs(&self) -> Vec<(String, String)> {
        let mut ordered = Vec::with_capacity(self.config.providers.len());
        for cat in [
            ProviderCategory::SubscriptionCli,
            ProviderCategory::ApiToken,
            ProviderCategory::LocalModel,
        ] {
            let cat_tag = Self::provider_category_tag(cat);
            for pass_ready in [true, false] {
                for p in &self.config.providers {
                    if p.category != cat {
                        continue;
                    }
                    let ready = self.is_provider_ready(&p.id);
                    if ready == pass_ready {
                        let suffix = if ready { "" } else { " [UNSET]" };
                        ordered.push((p, cat_tag, suffix));
                    }
                }
            }
        }

        let mut out = Vec::new();
        for &(p, cat_tag, suffix) in &ordered {
            out.push((
                p.id.clone(),
                format!("{cat_tag} {} · {}{suffix}", p.label, p.model),
            ));
        }
        for &(p, cat_tag, suffix) in &ordered {
            for m in &p.available_models {
                out.push((
                    format!("{}@{m}", p.id),
                    format!("{cat_tag} {} · {m}{suffix}", p.label),
                ));
            }
        }
        out
    }

    /// Number of synthesized Next-Gen candidates currently awaiting human approval (`[Enter]`).
    pub fn pending_next_gen_count(&self) -> usize {
        self.evolve_generations
            .iter()
            .filter(|g| g.status == GenerationStatus::PendingApproval)
            .count()
    }

    /// Counts generations currently belonging to `folder`.
    pub fn evolve_count_in_folder(&self, folder: EvolveFolder) -> usize {
        self.evolve_generations
            .iter()
            .filter(|g| EvolveFolder::for_status(g.status) == folder)
            .count()
    }

    /// Drills into `folder` and snapshots the matching generation IDs so recolored items stay in place.
    pub fn enter_evolve_folder(&mut self, folder: EvolveFolder) {
        self.evolve_folder_cursor = EvolveFolder::ALL
            .iter()
            .position(|&f| f == folder)
            .unwrap_or(0);
        self.evolve_pinned_ids = self
            .evolve_generations
            .iter()
            .filter(|g| EvolveFolder::for_status(g.status) == folder)
            .map(|g| g.id)
            .collect();
        self.evolve_drilled = Some(folder);
        self.evolve_cursor = 0;
        self.evolve_scroll = 0;
        self.evolve_confirm = None;
    }

    /// Exits the drilled `5:EVOLVE` folder, flushing pinned IDs so recolored items relocate.
    pub fn exit_evolve_folder(&mut self) {
        self.evolve_drilled = None;
        self.evolve_pinned_ids.clear();
        self.evolve_cursor = 0;
        self.evolve_scroll = 0;
        self.evolve_confirm = None;
        self.evolve_anim = None;
    }

    /// Returns generations visible in the open folder (pinned order) or under the hovered folder.
    pub fn visible_evolve_generations(&self) -> Vec<&crate::EvolutionGeneration> {
        if self.evolve_drilled.is_some() {
            return self
                .evolve_pinned_ids
                .iter()
                .filter_map(|&id| self.evolve_generations.iter().find(|g| g.id == id))
                .collect();
        }
        let folder = EvolveFolder::ALL[self.evolve_folder_cursor.min(2)];
        self.evolve_generations
            .iter()
            .filter(|g| EvolveFolder::for_status(g.status) == folder)
            .collect()
    }

    /// Returns `true` when `5:EVOLVE` should display the `[!]` badge (enough edits or Next-Gen ready).
    pub fn has_evolve_attention(&self) -> bool {
        self.evolve_enabled
            && (self.pending_next_gen_count() > 0
                || self.evolve_pending_signals >= EVOLVE_SIGNAL_THRESHOLD)
    }

    /// Returns `true` when `1:CHAT` is in `$ SHELL MODE` (running a command or prefixed with `!`).
    pub fn is_shell_mode(&self) -> bool {
        self.shell_running || self.input_buffer.trim_start().starts_with('!')
    }

    /// Records an executed shell command in `shell_history`, deduplicating and capping at 50 entries.
    pub fn record_shell_history(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        self.shell_history.retain(|entry| entry != cmd);
        self.shell_history.push(cmd.to_string());
        if self.shell_history.len() > 50 {
            let excess = self.shell_history.len() - 50;
            self.shell_history.drain(..excess);
        }
    }

    /// Returns up to 8 `!command` suggestions matching the current single-line `!` input.
    pub fn matching_shell_history(&self) -> Vec<String> {
        super::shell_exec::match_shell_history(&self.input_buffer, &self.shell_history)
    }

    /// Scrolls `1:CHAT` by `delta` visual lines, strictly clamped to `0..=max_scroll` without phantom overflow.
    pub fn scroll_chat(&mut self, delta: i32) {
        let max_s = self.chat_layout.borrow().max_scroll;
        let cur = if self.chat_follow_tail {
            max_s
        } else {
            self.chat_scroll.min(max_s)
        };
        let next = (i32::from(cur) + delta).clamp(0, i32::from(max_s)) as u16;
        self.chat_scroll = next;
        self.chat_scroll_pos = f32::from(next);
        self.chat_scroll_target = f32::from(next);
        self.chat_scroll_animating = false;
        self.chat_follow_tail = next >= max_s;
    }

    /// Synchronizes smooth-scroll state with `chat_scroll` after direct jumps or resets.
    pub fn sync_chat_scroll_targets(&mut self) {
        let pos = f32::from(self.chat_scroll);
        self.chat_scroll_pos = pos;
        self.chat_scroll_target = pos;
        self.chat_scroll_animating = false;
    }

    /// Returns whether the chat smooth-scroll animation is currently active.
    pub fn is_smooth_scrolling(&self) -> bool {
        self.chat_scroll_animating
    }

    /// Starts or accumulates a smooth damped scroll of `1:CHAT` by `delta` visual lines.
    pub fn scroll_chat_smooth(&mut self, delta: i32) {
        let max_s = self.chat_layout.borrow().max_scroll;
        let max_f = f32::from(max_s);
        let cur = if self.chat_follow_tail {
            max_s
        } else {
            self.chat_scroll.min(max_s)
        };
        if !self.chat_scroll_animating {
            self.chat_scroll_pos = f32::from(cur);
            self.chat_scroll_target = f32::from(cur);
        }
        self.chat_scroll_target = (self.chat_scroll_target + delta as f32).clamp(0.0, max_f);
        if (self.chat_scroll_target - self.chat_scroll_pos).abs() <= 0.05 {
            self.chat_scroll_pos = self.chat_scroll_target;
            self.chat_scroll_animating = false;
            let next = self.chat_scroll_pos.round().clamp(0.0, max_f) as u16;
            self.chat_scroll = next;
            self.chat_follow_tail = next >= max_s && self.chat_scroll_target >= max_f - 0.5;
        } else {
            self.chat_scroll_animating = true;
            let _ = self.tick_smooth_scroll();
        }
    }

    /// Advances the 120 Hz damped smooth-scroll animation by one tick; returns true if updated.
    pub fn tick_smooth_scroll(&mut self) -> bool {
        if !self.chat_scroll_animating {
            return false;
        }
        let max_s = self.chat_layout.borrow().max_scroll;
        let max_f = f32::from(max_s);
        self.chat_scroll_pos = self.chat_scroll_pos.clamp(0.0, max_f);
        self.chat_scroll_target = self.chat_scroll_target.clamp(0.0, max_f);
        let diff = self.chat_scroll_target - self.chat_scroll_pos;
        if diff.abs() <= 0.45 {
            self.chat_scroll_pos = self.chat_scroll_target;
            self.chat_scroll_animating = false;
        } else {
            let raw_step = diff * 0.28;
            let mag = raw_step.abs().max(0.55).min(diff.abs());
            self.chat_scroll_pos += mag.copysign(diff);
            if (self.chat_scroll_target - self.chat_scroll_pos).abs() <= 0.45 {
                self.chat_scroll_pos = self.chat_scroll_target;
                self.chat_scroll_animating = false;
            }
        }
        let next = self.chat_scroll_pos.round().clamp(0.0, max_f) as u16;
        self.chat_scroll = next;
        self.chat_follow_tail = next >= max_s && self.chat_scroll_target >= max_f - 0.5;
        true
    }

    /// Returns the validated UTF-8 byte cursor in `input_buffer`, falling back to end on direct writes.
    pub fn effective_input_cursor(&self) -> usize {
        if self.input_tracked_len != self.input_buffer.len() {
            return self.input_buffer.len();
        }
        let mut c = self.input_cursor.min(self.input_buffer.len());
        while c > 0 && !self.input_buffer.is_char_boundary(c) {
            c -= 1;
        }
        c
    }

    /// Sets `input_cursor` (snapped to a UTF-8 boundary) and records activity so the caret stays solid.
    pub fn set_input_cursor(&mut self, pos: usize) {
        let mut c = pos.min(self.input_buffer.len());
        while c > 0 && !self.input_buffer.is_char_boundary(c) {
            c -= 1;
        }
        self.input_cursor = c;
        self.input_tracked_len = self.input_buffer.len();
        self.input_preferred_col = None;
        self.last_input_activity_tick = self.anim_tick;
    }

    /// Returns `true` when the `│` caret should be drawn (solid while typing, blinking on idle).
    pub fn is_caret_visible(&self) -> bool {
        let idle_ticks = self.anim_tick.wrapping_sub(self.last_input_activity_tick);
        if idle_ticks <= 6 {
            true
        } else {
            (idle_ticks / 6).is_multiple_of(2)
        }
    }

    /// Inserts a token (`[IMAGE_1]`, `[PASTE_1]`) at the cursor position with clean surrounding space.
    pub fn insert_token_into_input(&mut self, token: &str) {
        let mut cur = self.effective_input_cursor();
        let mut insert = String::new();
        if cur > 0 && !self.input_buffer[..cur].ends_with([' ', '\n', '\t']) {
            insert.push(' ');
        }
        insert.push_str(token);
        if cur >= self.input_buffer.len()
            || !self.input_buffer[cur..].starts_with([' ', '\n', '\t'])
        {
            insert.push(' ');
        }
        self.input_buffer.insert_str(cur, &insert);
        cur += insert.len();
        self.input_cursor = cur;
        self.input_tracked_len = self.input_buffer.len();
        self.last_input_activity_tick = self.anim_tick;
        self.slash_cursor = 0;
        self.input_history_idx = None;
        self.input_history_draft.clear();
    }

    fn token_referenced_in_session(&self, token: &str) -> bool {
        self.input_buffer.contains(token)
            || self
                .chat_log
                .iter()
                .any(|(_, body, _)| body.contains(token))
    }

    /// Drops chips whose tokens were removed from both `input_buffer` and `chat_log`.
    pub fn prune_unreferenced_chips(&mut self) {
        let input = &self.input_buffer;
        let log = &self.chat_log;
        self.chips.retain(|c| {
            input.contains(&c.token) || log.iter().any(|(_, body, _)| body.contains(&c.token))
        });
    }

    fn next_available_chip_index(&self, prefix: &str) -> usize {
        let mut idx = 1usize;
        while self.token_referenced_in_session(&format!("[{prefix}_{idx}]")) {
            idx += 1;
        }
        idx
    }

    /// Effective provider spec for the currently active chat session (`override` or base `HEAD`).
    pub fn effective_chat_provider_spec(&self) -> &str {
        self.active_session_model
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&self.config.active_provider)
    }

    /// Resolves the active chat session's provider profile (or base `HEAD` if not overridden).
    pub fn effective_chat_provider(&self) -> Option<crate::config::ProviderProfile> {
        self.config
            .resolve_provider_spec(self.effective_chat_provider_spec())
    }

    /// Registers an attached image as `[IMAGE_N]`, appends its token to `input_buffer`, and returns the token.
    pub fn attach_image_chip(&mut self, att: ImageAttachment) -> String {
        self.prune_unreferenced_chips();
        let idx = self.next_available_chip_index("IMAGE");
        self.next_image_idx = idx + 1;
        let token = format!("[IMAGE_{idx}]");
        self.chips.push(InlineChip {
            token: token.clone(),
            payload: ChipPayload::Image(att),
            expanded: false,
        });
        self.insert_token_into_input(&token);
        token
    }

    /// Handles pasted text: collapses `>= 5` lines or `>= 240` chars into `[PASTE_N]`, otherwise inserts inline at cursor.
    pub fn paste_text_into_input(&mut self, raw: &str) -> Option<String> {
        let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
        if normalized.is_empty() {
            return None;
        }
        let line_count = normalized.lines().count().max(1);
        let char_count = normalized.chars().count();
        if line_count >= LARGE_PASTE_MIN_LINES || char_count >= LARGE_PASTE_MIN_CHARS {
            self.prune_unreferenced_chips();
            let idx = self.next_available_chip_index("PASTE");
            self.next_paste_idx = idx + 1;
            let token = format!("[PASTE_{idx}]");
            let byte_len = normalized.len();
            self.chips.push(InlineChip {
                token: token.clone(),
                payload: ChipPayload::Paste {
                    text: normalized,
                    line_count,
                    byte_len,
                },
                expanded: false,
            });
            self.insert_token_into_input(&token);
            Some(token)
        } else {
            let inline = normalized.replace('\n', " ");
            let mut cur = self.effective_input_cursor();
            self.input_buffer.insert_str(cur, &inline);
            cur += inline.len();
            self.input_cursor = cur;
            self.input_tracked_len = self.input_buffer.len();
            self.last_input_activity_tick = self.anim_tick;
            self.slash_cursor = 0;
            self.input_history_idx = None;
            self.input_history_draft.clear();
            None
        }
    }

    /// Toggles the expanded/collapsed state of `[IMAGE_N]` or `[PASTE_N]`, returning the new state.
    pub fn toggle_chip(&mut self, token: &str) -> Option<bool> {
        let chip = self.chips.iter_mut().find(|c| c.token == token)?;
        chip.expanded = !chip.expanded;
        Some(chip.expanded)
    }

    /// Expands `[PASTE_N]` tokens into full text for the model and collects referenced `[IMAGE_N]` attachments.
    pub fn expand_prompt_for_model(&self, ui_prompt: &str) -> (String, Vec<ImageAttachment>) {
        let mut expanded = ui_prompt.to_string();
        let mut images = Vec::new();
        for chip in &self.chips {
            if !ui_prompt.contains(&chip.token) {
                continue;
            }
            match &chip.payload {
                ChipPayload::Paste { text, .. } => {
                    let block = format!("\n{text}\n");
                    expanded = expanded.replace(&chip.token, &block);
                }
                ChipPayload::Image(att) => {
                    images.push(att.clone());
                }
            }
        }
        let mut stripped = expanded.clone();
        for chip in &self.chips {
            if matches!(chip.payload, ChipPayload::Image(_)) {
                stripped = stripped.replace(&chip.token, "");
            }
        }
        if stripped.trim().is_empty() && !images.is_empty() {
            if !expanded.ends_with(' ') {
                expanded.push(' ');
            }
            expanded.push_str(DEFAULT_IMAGE_PROMPT);
        }
        (expanded.trim().to_string(), images)
    }

    /// Extracts the plain text spanned by `chat_sel_anchor..=chat_sel_head` across virtual rows.
    pub fn selected_chat_text(&self) -> Option<String> {
        let (a, b) = (self.chat_sel_anchor?, self.chat_sel_head?);
        if a == b {
            return None;
        }
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        let layout = self.chat_layout.borrow();
        if layout.rows.is_empty() || start.0 >= layout.rows.len() {
            return None;
        }
        let last_row = end.0.min(layout.rows.len() - 1);
        let mut out = Vec::with_capacity(last_row - start.0 + 1);
        for (r_idx, (plain, _)) in layout
            .rows
            .iter()
            .enumerate()
            .take(last_row + 1)
            .skip(start.0)
        {
            let chars: Vec<char> = plain.chars().collect();
            let c_start = if r_idx == start.0 {
                start.1.min(chars.len())
            } else {
                0
            };
            let c_end = if r_idx == last_row {
                end.1.min(chars.len())
            } else {
                chars.len()
            };
            if c_start <= c_end {
                let slice: String = chars[c_start..c_end].iter().collect();
                out.push(slice.trim_end().to_string());
            }
        }
        let joined = out.join("\n");
        (!joined.trim().is_empty()).then_some(joined)
    }
}

/// Renders the outer Evangelion thick-bordered frame, HUD header, and footer, returning inner `Rect`.
pub fn render_chrome(frame: &mut Frame, model: &UiModel) -> Rect {
    {
        let mut layout = model.chat_layout.borrow_mut();
        layout.top_tab_hits.clear();
        layout.settings_tab_hits.clear();
        layout.exp_tab_hits.clear();
    }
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
    let (ctx_used, ctx_limit) = match model.screen {
        ActiveScreen::Chat | ActiveScreen::Council => (
            model.context_tokens,
            model
                .effective_chat_provider()
                .map_or(128_000, |p| p.context_window)
                .max(1),
        ),
        ActiveScreen::Settings
        | ActiveScreen::ExpHarness
        | ActiveScreen::Guide
        | ActiveScreen::Evolve => (
            model.bridge_state.budget.total_startup_tokens,
            model.bridge_state.budget.soft_ceiling.max(1),
        ),
    };
    let preset = &model.bridge_state.loadout.preset;
    let shell_chrome = model.screen == ActiveScreen::Chat && model.is_shell_mode();
    let title = if shell_chrome {
        format!(" M-AGI // $ SHELL // LOADOUT <{preset}> CONTEXT: {ctx_used} / {ctx_limit} tok ")
    } else {
        format!(" M-AGI // LOADOUT <{preset}> CONTEXT: {ctx_used} / {ctx_limit} tok ")
    };
    let outer_border_color = if shell_chrome { neon_green } else { amber };
    let outer = theme::thick_block(title, outer_border_color);
    let inner = outer.inner(frame.area());
    frame.render_widget(outer, frame.area());
    let hide_footer = model.screen == ActiveScreen::Chat && model.apply_modal.is_none();
    let rows = if hide_footer {
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(inner)
    } else {
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(inner)
    };

    let active = if model.screen == ActiveScreen::Chat {
        model.effective_chat_provider_spec()
    } else {
        &model.config.active_provider
    };
    let cat = model
        .config
        .resolve_provider_spec(active)
        .map_or("UNSET", |p| match p.category {
            ProviderCategory::SubscriptionCli => "CLI",
            ProviderCategory::ApiToken => "API",
            ProviderCategory::LocalModel => "OFFLINE",
        });
    let compact_tabs = inner.width < 112;
    let evo_attn = model.has_evolve_attention();
    let mut tabs: Vec<Span<'static>> = Vec::with_capacity(ActiveScreen::all().len() * 2 + 4);
    {
        let mut layout = model.chat_layout.borrow_mut();
        let mut x = rows[0].x;
        for (i, s) in ActiveScreen::all().iter().enumerate() {
            let is_evo = *s == ActiveScreen::Evolve;
            let bang = if is_evo && evo_attn { " !" } else { "" };
            let is_focused_active = model.nav_focus == NavFocus::TopTabs && *s == model.screen;
            let st = if is_focused_active {
                theme::badge(cyan)
            } else if *s == model.screen {
                theme::badge(amber)
            } else if is_evo && evo_attn {
                theme::badge(gold)
            } else {
                theme::fg(steel)
            };
            let (pre, post) = if is_focused_active {
                ("▸", "◂")
            } else {
                ("", "")
            };
            let lbl = if compact_tabs {
                let cb = if is_evo && evo_attn { "!" } else { "" };
                format!("[{pre}F{}{}{cb}{post}]", i + 1, &s.label()[1..])
            } else {
                format!("[{pre}F{} {}{bang}{post}]", i + 1, s.label())
            };
            let w = unicode_width::UnicodeWidthStr::width(lbl.as_str()) as u16;
            layout
                .top_tab_hits
                .push((rows[0].y, x, x.saturating_add(w), *s));
            x = x.saturating_add(w).saturating_add(1);
            tabs.push(Span::styled(lbl, st));
            tabs.push(Span::raw(" "));
        }
    }
    let evo_tag = if !model.evolve_enabled {
        "EVO:OFF"
    } else if evo_attn {
        "EVO:ON !"
    } else {
        "EVO:ON"
    };
    let evo_col = if !model.evolve_enabled {
        crimson
    } else if evo_attn {
        gold
    } else {
        neon_green
    };
    let evo_short = if !model.evolve_enabled {
        "EVO:OFF"
    } else if evo_attn {
        "EVO:ON!"
    } else {
        "EVO:ON"
    };
    if inner.width >= 136 {
        tabs.push(Span::styled(
            format!(
                "| {active} ({cat}) | RISK:{} % | ",
                model.bridge_state.risk_threshold()
            ),
            theme::fg(cyan),
        ));
        tabs.push(Span::styled(evo_tag, theme::bold(evo_col)));
    } else if inner.width >= 118 {
        tabs.push(Span::styled(
            format!("| R:{} % ", model.bridge_state.risk_threshold()),
            theme::fg(cyan),
        ));
        tabs.push(Span::styled(evo_short, theme::bold(evo_col)));
    } else {
        tabs.push(Span::styled("| ", theme::fg(cyan)));
        tabs.push(Span::styled(evo_short, theme::bold(evo_col)));
    }
    frame.render_widget(Paragraph::new(Line::from(tabs)), rows[0]);

    if !hide_footer {
        let nodes = model.screen == ActiveScreen::Council || model.apply_modal.is_some();
        let hint = if nodes {
            "MELCHIOR-1 / BALTHASAR-2 / CASPER-3"
        } else if model.screen == ActiveScreen::Evolve {
            "Space:ON/OFF | r:Run | Enter:Accept | x:Reject | u:Undo | e:Edit | f:Fork | d:Del"
        } else if model.screen == ActiveScreen::Settings && model.shortcut_recorder.is_some() {
            "Keys:Record(<=3) | Enter:Save | Backspace:Undo | Esc:Cancel"
        } else if model.screen == ActiveScreen::Settings
            && model.settings_tab == SettingsTab::Shortcuts
        {
            "1-4/Tab:Subtab | Enter:EDIT Shortcut | r:Reset | R:Reset All | a:Apply"
        } else if model.screen == ActiveScreen::Settings
            && model.settings_tab == SettingsTab::Models
        {
            if model.models_assign_role.is_some() {
                "/:Search | Tab:Complete | Enter:Assign | i:Custom | r:Sync | Esc:Back"
            } else {
                "1-4/Tab:Subtab | Enter:Pick Model | Backspace/Del:Inherit HEAD | r:Sync"
            }
        } else {
            "Tab/Arrows:Nav | Space/Enter:Toggle | a:Apply"
        };
        let fc = if nodes {
            neon_green
        } else if model.streaming || model.evolve_running {
            purple
        } else {
            gold
        };
        let stream_prefix = if model.streaming || model.evolve_running {
            format!(
                "{} THINKING [{}.{}s] ",
                spinner_frame(model.anim_tick),
                model.stream_elapsed_tenths / 10,
                model.stream_elapsed_tenths % 10
            )
        } else {
            String::new()
        };
        let footer_text = match model.nav_focus {
            NavFocus::TopTabs => format!(
                "{stream_prefix}{} | {}",
                crate::i18n::tr(
                    "←/→:Tabs | ↓:Down | Enter:Focus | 1-6:Jump | Click tabs",
                    "←/→:Вкладки | ↓:Вниз | Enter:Внутрь | 1-6:Прыжок | Клик по вкладкам",
                ),
                model.status_msg
            ),
            NavFocus::SubTabs => format!(
                "{stream_prefix}{} | {}",
                crate::i18n::tr(
                    "←/→:Sub-tabs | ↑:Top bar | ↓/Enter:Focus | Click tabs",
                    "←/→:Подвкладки | ↑:Верхнее меню | ↓/Enter:Внутрь | Клик по вкладкам",
                ),
                model.status_msg
            ),
            NavFocus::Content => format!(
                "{stream_prefix}F1-F6:Screen | {hint} | {}",
                model.status_msg
            ),
        };
        frame.render_widget(
            Paragraph::new(Line::styled(footer_text, theme::fg(fc))),
            rows[2],
        );
    }
    rows[1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_query_ranking_prefers_exact_prefix_and_ready() {
        let exact = score_model_query("o3", "o3", "OpenAI", true).expect("exact");
        let after_slash =
            score_model_query("o3", "openai/o3", "OpenRouter", true).expect("after slash");
        let substr =
            score_model_query("o3", "openai/o3-mini", "OpenRouter", false).expect("substr");
        assert!(exact > after_slash);
        assert!(after_slash > substr);

        assert!(
            score_model_query("agy carb", "Gemini Carbon (High)", "agy Antigravity", true)
                .is_some()
        );
        assert!(score_model_query("clsn", "claude-sonnet-4-5", "Anthropic", true).is_some());
        assert!(score_model_query("z", "claude-sonnet-4-5", "Anthropic", true).is_none());
    }

    #[test]
    fn ghost_completion_and_suffix_handle_prefixes_and_utf8() {
        assert_eq!(
            ghost_hint_suffix("clau", "claude-sonnet-4-5"),
            "de-sonnet-4-5"
        );
        assert_eq!(
            ghost_hint_suffix("carb", "Gemini Carbon (High)"),
            " → Gemini Carbon (High)"
        );
        assert_eq!(ghost_hint_suffix("o3", "o3"), "");
        assert_eq!(
            compute_ghost_completion("clau", "claude-sonnet-4-5"),
            Some("claude-sonnet-4-5".to_string())
        );
        assert_eq!(compute_ghost_completion("o3", "o3"), None);
    }

    #[test]
    fn active_screen_and_settings_tab_numbering() {
        let screens: Vec<&str> = ActiveScreen::all().iter().map(|s| s.label()).collect();
        assert_eq!(
            screens,
            vec![
                "1:CHAT",
                "2:MAGI",
                "3:SETTINGS",
                "4:GUIDE",
                "5:EVOLVE",
                "6:EXP.HARNESS"
            ]
        );
        let tabs: Vec<&str> = SettingsTab::all().iter().map(|t| t.label()).collect();
        assert_eq!(
            tabs,
            vec![
                "1:CORE",
                "2:CTX",
                "3:SHORTCUTS",
                "4:MODELS",
                "5:MAP",
                "6:CATALOG"
            ]
        );
    }

    fn test_ui_model() -> UiModel {
        use crate::loadout_bridge::{Budget, Loadout};
        use std::collections::BTreeMap;

        let state = BridgeState {
            target: ".".into(),
            adapters: Vec::new(),
            loadout: Loadout {
                schema_version: 1,
                adapter: "codex".into(),
                preset: "default".into(),
                packs: Vec::new(),
                disabled_skills: Vec::new(),
                rules: BTreeMap::new(),
                context: BTreeMap::new(),
                custom_skills: Vec::new(),
                custom_rules: Vec::new(),
            },
            working_context: String::new(),
            budget: Budget {
                enabled_core: 0,
                total_core: 0,
                enabled_pack_skills: 0,
                total_pack_skills: 0,
                custom_skills: 0,
                catalog_tokens: 0,
                policy_tokens: 0,
                working_context_tokens: 0,
                working_context_lines: 0,
                total_startup_tokens: 100,
                soft_ceiling: 1000,
                fill_ratio: 0.1,
                status: "OK".into(),
            },
            core_groups: Vec::new(),
            packs: BTreeMap::new(),
            rule_defs: Vec::new(),
            context_defs: Vec::new(),
            presets: Vec::new(),
        };
        UiModel::new(
            ActiveScreen::Chat,
            AppConfig::default_with_presets(),
            Vec::new(),
            state,
        )
    }

    fn dummy_image(name: &str) -> ImageAttachment {
        ImageAttachment {
            path: format!("/tmp/{name}"),
            filename: name.into(),
            mime_type: "image/png".into(),
            byte_len: 128,
        }
    }

    #[test]
    fn dynamic_image_chip_counter_resets_and_respects_chat_log() {
        let mut model = test_ui_model();

        assert_eq!(model.attach_image_chip(dummy_image("a.png")), "[IMAGE_1]");
        assert_eq!(model.chips.len(), 1);

        // Removing [IMAGE_1] from input_buffer resets next chip back to [IMAGE_1] and prunes old chip.
        model.input_buffer.clear();
        model.input_cursor = 0;
        assert_eq!(model.attach_image_chip(dummy_image("b.png")), "[IMAGE_1]");
        assert_eq!(model.chips.len(), 1);

        // Sending [IMAGE_1] into chat_log keeps it reserved; next attach gets [IMAGE_2].
        model
            .chat_log
            .push(("YOU".into(), "see [IMAGE_1]".into(), Color::White));
        model.input_buffer.clear();
        model.input_cursor = 0;
        assert_eq!(model.attach_image_chip(dummy_image("c.png")), "[IMAGE_2]");
        assert_eq!(model.chips.len(), 2);

        // Deleting [IMAGE_2] from input_buffer and attaching again reuses [IMAGE_2], not [IMAGE_3].
        model.input_buffer.clear();
        model.input_cursor = 0;
        assert_eq!(model.attach_image_chip(dummy_image("d.png")), "[IMAGE_2]");
        assert_eq!(model.chips.len(), 2);
    }

    #[test]
    fn dynamic_paste_chip_counter_resets_and_respects_chat_log() {
        let mut model = test_ui_model();
        let big = "line1\nline2\nline3\nline4\nline5";

        assert_eq!(model.paste_text_into_input(big), Some("[PASTE_1]".into()));
        assert_eq!(model.chips.len(), 1);

        model.input_buffer.clear();
        model.input_cursor = 0;
        assert_eq!(model.paste_text_into_input(big), Some("[PASTE_1]".into()));
        assert_eq!(model.chips.len(), 1);

        model
            .chat_log
            .push(("YOU".into(), "see [PASTE_1]".into(), Color::White));
        model.input_buffer.clear();
        model.input_cursor = 0;
        assert_eq!(model.paste_text_into_input(big), Some("[PASTE_2]".into()));
        assert_eq!(model.chips.len(), 2);

        model.input_buffer.clear();
        model.input_cursor = 0;
        assert_eq!(model.paste_text_into_input(big), Some("[PASTE_2]".into()));
        assert_eq!(model.chips.len(), 2);
    }

    #[test]
    fn effective_chat_provider_spec_uses_session_override_or_base() {
        let mut model = test_ui_model();
        let base = model.config.active_provider.clone();
        assert_eq!(model.effective_chat_provider_spec(), base);

        model.active_session_model = Some("   ".into());
        assert_eq!(model.effective_chat_provider_spec(), base);

        model.active_session_model = Some("OpenAI::o3".into());
        assert_eq!(model.effective_chat_provider_spec(), "OpenAI::o3");
    }

    #[test]
    fn provider_autocomplete_specs_orders_providers_before_models_with_tags() {
        let model = test_ui_model();
        let specs = model.provider_autocomplete_specs();
        let first_model_idx = specs
            .iter()
            .position(|(id, _)| id.contains('@'))
            .expect("model-level entries");
        assert!(
            first_model_idx >= 3,
            "expected multiple provider-level entries before first '@'"
        );
        assert!(specs[..first_model_idx]
            .iter()
            .all(|(id, _)| !id.contains('@')));
        assert!(specs.iter().any(|(_, desc)| desc.starts_with("[SUB] ")));
        assert!(specs.iter().any(|(_, desc)| desc.starts_with("[API] ")));
        assert!(specs.iter().any(|(_, desc)| desc.starts_with("[LOCAL] ")));

        let first_api_provider = specs[..first_model_idx]
            .iter()
            .position(|(_, desc)| desc.starts_with("[API] "))
            .expect("api provider");
        let last_sub_provider = specs[..first_model_idx]
            .iter()
            .rposition(|(_, desc)| desc.starts_with("[SUB] "))
            .expect("sub provider");
        assert!(last_sub_provider < first_api_provider);
    }

    #[test]
    fn score_model_query_prefers_ready_sub_over_api_and_keeps_prefix_queries() {
        let sub_ready = score_model_query(
            "glm",
            "zcode@glm-5.4",
            "[SUB] ZCode CLI (GLM) · glm-5.4",
            true,
        )
        .expect("sub ready");
        let api_ready = score_model_query("glm", "glm@glm-5.4", "[API] GLM (Z.AI) · glm-5.4", true)
            .expect("api ready");
        let api_unset = score_model_query(
            "glm",
            "glm@glm-5.4",
            "[API] GLM (Z.AI) · glm-5.4 [UNSET]",
            false,
        )
        .expect("api unset");
        assert!(sub_ready > api_ready);
        assert!(sub_ready > api_unset);
        assert!(api_ready > api_unset);

        assert!(score_model_query("api glm", "glm@glm-5.4", "[API] GLM", true).is_some());
        assert!(score_model_query("api glm", "zcode@glm-5.4", "[SUB] ZCode", true).is_none());

        let agy_provider =
            score_model_query("ag", "agy", "[SUB] Antigravity · flash", true).expect("ag -> agy");
        let agy_model = score_model_query(
            "ag",
            "agy@Gemini Carbon (High)",
            "[SUB] Antigravity · Gemini Carbon (High)",
            true,
        )
        .expect("ag -> agy model");
        assert!(agy_provider > agy_model);

        let agy_orch = score_model_query(
            "agy orch",
            "agy@Orchestrator (Neon)",
            "[SUB] Antigravity · Orchestrator (Neon)",
            true,
        )
        .expect("agy orch");
        assert!(score_model_query("agy orch", "agy", "[SUB] Antigravity · flash", true).is_none());
        assert!(agy_orch > 0);
    }
}

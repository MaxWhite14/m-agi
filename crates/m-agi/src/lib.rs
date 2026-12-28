//! Canonical runtime types, provider configuration, and loadout bridge for M-AGI.

pub mod code_index;
pub mod config;
pub mod context;
pub mod council;
pub mod evolve;
pub mod evolve_gates;
pub mod i18n;
pub mod knowledge;
pub mod loadout_bridge;
pub mod media;
pub mod memory;
pub mod provider;
pub mod skill_hub;
pub mod swarm;
pub mod tools;
pub mod tui;
pub mod updater;

use serde::{Deserialize, Serialize};

/// Role of a turn inside the canonical intermediate representation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    System,
    User,
    Assistant,
    Tool,
}

/// Provider-neutral representation of a tool invocation emitted by an assistant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalToolCall {
    pub canonical_id: String,
    pub vendor_id: Option<String>,
    pub name: String,
    pub arguments_json: String,
}

/// Provider-neutral representation of a tool execution result fed back to a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalToolResult {
    pub canonical_id: String,
    pub name: String,
    pub content: String,
    pub is_error: bool,
    pub recall_id: Option<i64>,
}

/// Attached image carried by a user turn across TUI, HTTP APIs, ACP, and CLI providers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageAttachment {
    pub path: String,
    pub filename: String,
    pub mime_type: String,
    pub byte_len: usize,
}

/// Single turn stored in the cross-provider canonical conversation history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IrTurn {
    pub id: u64,
    pub role: MessageRole,
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<ImageAttachment>,
    pub origin_model: Option<String>,
    pub thinking: Option<String>,
    pub opaque_signature: Option<String>,
    pub tool_calls: Vec<CanonicalToolCall>,
    pub tool_result: Option<CanonicalToolResult>,
    pub approx_tokens: usize,
}

/// High-level transport/billing category of a model provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderCategory {
    SubscriptionCli,
    ApiToken,
    LocalModel,
}

/// Wire protocol spoken when spawning a local subscription CLI binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliProtocol {
    AgyStreamJson,
    ClaudeStreamJson,
    CodexJson,
    ZcodeStreamJson,
    AcpStdio,
    PlainCli,
}

/// HTTP API dialect used for cloud API-key and local inference endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpWireFormat {
    OpenAiCompat,
    AnthropicMessages,
    GeminiGenerateContent,
}

/// Category of a normalized tool or skill activity emitted during streaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    Skill,
    Read,
    Write,
    Exec,
    Search,
    Subagent,
    Tool,
}

impl ActivityKind {
    /// Short HUD badge describing the activity category.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Skill => "◈ SKILL",
            Self::Read => "▸ READ",
            Self::Write => "▸ EDIT",
            Self::Exec => "▸ EXEC",
            Self::Search => "▸ SEARCH",
            Self::Subagent => "▸ AGENT",
            Self::Tool => "▸ TOOL",
        }
    }
}

/// Normalized activity event for live tool, command, subagent, and skill telemetry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityEvent {
    pub kind: ActivityKind,
    pub target: String,
    pub detail: String,
    pub finished: bool,
}

/// Detects a skill slug when a path or command references `.../skills/<slug>/SKILL.md`
/// or `.../skills_folder/<slug>/SKILL.md`.
pub fn detect_skill_name(text: &str) -> Option<String> {
    let normalized = text.replace('\\', "/");
    for marker in ["/skills/", "/skills_folder/", "skills/", "skills_folder/"] {
        let mut search_from = 0usize;
        while let Some(rel_idx) = normalized[search_from..].find(marker) {
            let prefix_idx = search_from + rel_idx;
            let start = prefix_idx + marker.len();
            if marker.starts_with("skills") && prefix_idx > 0 {
                let prev = normalized.as_bytes()[prefix_idx - 1];
                if !prev.is_ascii_whitespace()
                    && !matches!(prev, b'"' | b'\'' | b'`' | b'=' | b':' | b'/')
                {
                    search_from = start;
                    continue;
                }
            }
            let rest = &normalized[start..];
            if let Some(slash) = rest.find('/') {
                let slug = &rest[..slash];
                let after = &rest[slash + 1..];
                if !slug.is_empty()
                    && !slug
                        .chars()
                        .any(|c| c.is_whitespace() || matches!(c, '/' | '"' | '\''))
                    && after.starts_with("SKILL.md")
                {
                    let tail = &after["SKILL.md".len()..];
                    if tail.is_empty()
                        || tail.chars().next().is_some_and(|c| {
                            c.is_whitespace()
                                || matches!(c, '"' | '\'' | '`' | ')' | ',' | ';' | ':' | '#')
                        })
                    {
                        return Some(slug.to_string());
                    }
                }
            }
            search_from = start;
        }
    }
    None
}

/// Completion status of one step in an active execution plan (`0/N steps`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    Pending,
    InProgress,
    Done,
}

/// Single ordered step displayed in the live `1:CHAT` plan progress checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub title: String,
    pub status: PlanStepStatus,
}

/// Lifecycle state of a spawned subagent / worker during live chat execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    Running,
    Done,
    Failed,
}

/// Live telemetry card for a spawned subagent shown in the `1:CHAT` swarm tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentTrace {
    pub id: String,
    pub role: String,
    pub summary: String,
    pub status: SubagentStatus,
}

/// Normalized streaming event emitted by all CLI and HTTP model adapters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamEvent {
    TextDelta(String),
    ThinkingDelta(String),
    ThinkingTokens(usize),
    Signature(String),
    NativeSessionId(String),
    ToolCall(CanonicalToolCall),
    Activity(ActivityEvent),
    PlanSteps(Vec<PlanStep>),
    SubagentUpdate(SubagentTrace),
    Usage {
        input_tokens: usize,
        output_tokens: usize,
    },
    Done,
    Error(String),
}

/// One of the three orthogonal evaluation perspectives in a MAGI consensus run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MagiNodeRole {
    Melchior1,
    Balthasar2,
    Casper3,
}

impl MagiNodeRole {
    /// Returns all three MAGI nodes in canonical evaluation order.
    pub const fn all() -> [Self; 3] {
        [Self::Melchior1, Self::Balthasar2, Self::Casper3]
    }

    /// Returns the uppercase canonical node identifier.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Melchior1 => "MELCHIOR-1",
            Self::Balthasar2 => "BALTHASAR-2",
            Self::Casper3 => "CASPER-3",
        }
    }

    /// Returns the evaluation focus domain assigned to this MAGI node.
    pub const fn focus_title(self) -> &'static str {
        match self {
            Self::Melchior1 => "Architecture & Correctness",
            Self::Balthasar2 => "Reliability, Security & Rollback",
            Self::Casper3 => "Pragmatism & Scope",
        }
    }
}

/// Evaluation verdict state for one MAGI consensus node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeDecision {
    Pending,
    Running,
    Accept,
    Conditional,
    Reject,
    Failed,
}

impl NodeDecision {
    /// Short status badge displayed in the 3-column MAGI HUD.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Pending => "STANDBY",
            Self::Running => "ANALYZING",
            Self::Accept => "ACCEPT",
            Self::Conditional => "CONDITIONAL",
            Self::Reject => "REJECT",
            Self::Failed => "ERROR",
        }
    }

    /// Lowercase token persisted in SQLite generation columns.
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Accept => "accept",
            Self::Conditional => "conditional",
            Self::Reject => "reject",
            Self::Failed => "failed",
        }
    }

    /// Parses a persisted SQLite decision string.
    pub fn from_db(s: &str) -> Self {
        match s {
            "running" => Self::Running,
            "accept" => Self::Accept,
            "conditional" => Self::Conditional,
            "reject" => Self::Reject,
            "failed" => Self::Failed,
            _ => Self::Pending,
        }
    }
}

/// Category of a recursive self-improvement mutation candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MutationKind {
    Lesson,
    Skill,
    CodePatch,
}

impl MutationKind {
    /// Compact uppercase badge for `5:EVOLVE` HUD rows.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Lesson => "LESSON",
            Self::Skill => "SKILL",
            Self::CodePatch => "CODE_PATCH",
        }
    }

    /// Canonical snake_case string persisted in SQLite.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lesson => "lesson",
            Self::Skill => "skill",
            Self::CodePatch => "code_patch",
        }
    }

    /// Parses a persisted SQLite mutation kind string.
    pub fn from_db(s: &str) -> Self {
        match s {
            "skill" => Self::Skill,
            "code_patch" => Self::CodePatch,
            _ => Self::Lesson,
        }
    }
}

/// Lifecycle state of one generation (`GEN #N`) in the evolution archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenerationStatus {
    Active,
    Inactive,
    PendingApproval,
    Rejected,
    RolledBack,
}

impl GenerationStatus {
    /// Compact uppercase status badge for `5:EVOLVE` HUD rows.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::Inactive => "INACTIVE",
            Self::PendingApproval => "AWAITING ENTER",
            Self::Rejected => "REJECTED",
            Self::RolledBack => "ROLLED BACK",
        }
    }

    /// Canonical snake_case status string persisted in SQLite.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Inactive => "inactive",
            Self::PendingApproval => "pending_approval",
            Self::Rejected => "rejected",
            Self::RolledBack => "rolled_back",
        }
    }

    /// Parses a persisted SQLite generation status string.
    pub fn from_db(s: &str) -> Self {
        match s {
            "active" => Self::Active,
            "inactive" => Self::Inactive,
            "pending_approval" => Self::PendingApproval,
            "rolled_back" => Self::RolledBack,
            _ => Self::Rejected,
        }
    }
}

/// Pre-image snapshot of a workspace file for conflict-checked atomic apply and rollback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilePreImage {
    pub rel_path: String,
    pub existed: bool,
    pub content: String,
    pub content_hash: String,
    pub post_hash: String,
}

/// Persisted generation record (`GEN #N`) in the recursive self-improvement lineage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvolutionGeneration {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub kind: MutationKind,
    pub status: GenerationStatus,
    pub title: String,
    pub target_slug_or_path: String,
    pub payload: String,
    pub rationale: String,
    pub gate_passed: bool,
    pub gate_report: String,
    pub melchior: NodeDecision,
    pub balthasar: NodeDecision,
    pub casper: NodeDecision,
    pub council_summary: String,
    pub token_delta: i64,
    pub snapshot_json: String,
    pub created_at_epoch: u64,
}

/// Deterministic failure or correction signal captured during sessions (0 LLM quota).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureSignal {
    pub id: i64,
    pub source: String,
    pub summary: String,
    pub occurrences: u32,
}

/// Live progress event emitted by the background recursive self-improvement loop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EvolveEvent {
    CycleStarted {
        cycle: usize,
        total_cycles: usize,
        parent_id: Option<i64>,
        goal: String,
    },
    Phase {
        cycle: usize,
        label: String,
    },
    CouncilProgress(CouncilEvent),
    GenerationRecorded(EvolutionGeneration),
    Finished {
        completed_cycles: usize,
        promoted_count: usize,
        pending_code_count: usize,
        summary: String,
    },
    Error(String),
}

/// Live progress event emitted during a parallel 3-node MAGI council run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CouncilEvent {
    NodeDelta {
        role: MagiNodeRole,
        text: String,
    },
    NodeThinking {
        role: MagiNodeRole,
        text: String,
    },
    NodeActivity {
        role: MagiNodeRole,
        event: ActivityEvent,
    },
    NodeFinished {
        role: MagiNodeRole,
        decision: NodeDecision,
    },
    Synthesized {
        summary: String,
        accepted_count: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_skill_name_extracts_slug_across_formats() {
        assert_eq!(
            detect_skill_name("/home/max/.agents/skills/develop/SKILL.md").as_deref(),
            Some("develop")
        );
        assert_eq!(
            detect_skill_name("adapters/codex/skills_folder/debug/SKILL.md").as_deref(),
            Some("debug")
        );
        assert_eq!(
            detect_skill_name("cat skills/tdd/SKILL.md && ls").as_deref(),
            Some("tdd")
        );
        assert_eq!(
            detect_skill_name("/home/max/projects/myskills/foo/SKILL.md"),
            None
        );
        assert_eq!(
            detect_skill_name("/home/max/.agents/skills/develop/README.md"),
            None
        );
    }

    #[test]
    fn activity_kind_badges_match_spec() {
        assert_eq!(ActivityKind::Skill.badge(), "◈ SKILL");
        assert_eq!(ActivityKind::Read.badge(), "▸ READ");
        assert_eq!(ActivityKind::Write.badge(), "▸ EDIT");
        assert_eq!(ActivityKind::Exec.badge(), "▸ EXEC");
        assert_eq!(ActivityKind::Search.badge(), "▸ SEARCH");
        assert_eq!(ActivityKind::Subagent.badge(), "▸ AGENT");
        assert_eq!(ActivityKind::Tool.badge(), "▸ TOOL");
    }
}

//! Bounded multi-worker swarm planner, wave scheduler, and parallel executor.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use crate::config::{AppConfig, OrchestrationRole, ProviderProfile};
use crate::provider::stream_completion;
use crate::tools::ToolExecutor;
use crate::{
    ActivityEvent, ActivityKind, CanonicalToolCall, CanonicalToolResult, IrTurn, MessageRole,
    PlanStep, PlanStepStatus, ProviderCategory, StreamEvent, SubagentStatus, SubagentTrace,
};

/// Maximum number of slices accepted in a single swarm plan.
pub const MAX_SWARM_SLICES: usize = 12;

/// Maximum number of tool-call rounds executed by a single HTTP/local worker.
pub const MAX_WORKER_TOOL_ROUNDS: usize = 8;

/// Logical role assigned to a bounded swarm worker slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwarmWorkerRole {
    Scout,
    Developer,
    Checker,
    Reviewer,
}

impl SwarmWorkerRole {
    /// Parses a role name or common alias (case-insensitive).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "scout" => Some(Self::Scout),
            "developer" | "builder" | "dev" => Some(Self::Developer),
            "checker" | "tester" => Some(Self::Checker),
            "reviewer" | "review" => Some(Self::Reviewer),
            _ => None,
        }
    }

    /// Maps this worker role onto the configured `OrchestrationRole`.
    pub const fn as_orchestration_role(self) -> OrchestrationRole {
        match self {
            Self::Scout => OrchestrationRole::Scout,
            Self::Developer => OrchestrationRole::Developer,
            Self::Checker => OrchestrationRole::Checker,
            Self::Reviewer => OrchestrationRole::Reviewer,
        }
    }

    /// Uppercase badge shown in plan markdown and subagent cards.
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Scout => "SCOUT",
            Self::Developer => "DEVELOPER",
            Self::Checker => "CHECKER",
            Self::Reviewer => "REVIEWER",
        }
    }

    /// Returns `true` when this role is allowed to mutate workspace files.
    pub const fn is_writer(self) -> bool {
        matches!(self, Self::Developer)
    }

    /// Returns `(allow_write, allow_shell)` tool permissions for this role.
    pub const fn tool_policy(self) -> (bool, bool) {
        match self {
            Self::Scout | Self::Reviewer => (false, false),
            Self::Developer => (true, true),
            Self::Checker => (false, true),
        }
    }
}

/// Single bounded unit of work inside a swarm execution plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmSlice {
    pub id: String,
    pub role: SwarmWorkerRole,
    pub title: String,
    pub files: Vec<String>,
    pub depends_on: Vec<String>,
    pub brief: String,
}

/// Parsed and wave-scheduled swarm execution plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmPlan {
    pub task: String,
    pub summary: String,
    pub slices: Vec<SwarmSlice>,
    pub waves: Vec<Vec<usize>>,
}

/// Collected outcome from executing a single swarm slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmSliceResult {
    pub slice_id: String,
    pub role: SwarmWorkerRole,
    pub title: String,
    pub model_label: String,
    pub ok: bool,
    pub output: String,
}

/// Complete output of an executed swarm run, including HEAD synthesis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmRunResult {
    pub plan: SwarmPlan,
    pub results: Vec<SwarmSliceResult>,
    pub synthesis: String,
}

/// Live telemetry event emitted during planning and swarm execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwarmEvent {
    PlanReady(SwarmPlan),
    PlanSteps(Vec<PlanStep>),
    SubagentUpdate(SubagentTrace),
    Activity(ActivityEvent),
    SynthesisDelta(String),
    Finished(SwarmRunResult),
    Error(String),
}

/// Parameters required to execute one bounded worker request.
#[derive(Debug, Clone)]
pub struct WorkerRunRequest {
    pub cfg: AppConfig,
    pub workspace: PathBuf,
    pub knowledge_prefix: String,
    pub role: SwarmWorkerRole,
    pub sub_id: String,
    pub title: String,
    pub brief: String,
    pub dep_context: String,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Deserialize)]
struct RawSwarmPlan {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    slices: Vec<RawSwarmSlice>,
}

#[derive(Deserialize)]
struct RawSwarmSlice {
    #[serde(default)]
    id: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    brief: String,
}

fn extract_json_object(raw: &str) -> Result<&str, String> {
    let trimmed = raw.trim();
    if let Some(fence_start) = trimmed.find("```") {
        let after_open = &trimmed[fence_start + 3..];
        let body_start = after_open.find('\n').map_or(0, |idx| idx + 1);
        let after_header = &after_open[body_start..];
        if let Some(fence_end) = after_header.find("```") {
            let fenced = &after_header[..fence_end];
            if let (Some(open), Some(close)) = (fenced.find('{'), fenced.rfind('}')) {
                if open <= close {
                    return Ok(&fenced[open..=close]);
                }
            }
        }
    }
    let open = trimmed
        .find('{')
        .ok_or_else(|| "no JSON object found in swarm plan".to_string())?;
    let close = trimmed
        .rfind('}')
        .ok_or_else(|| "unterminated JSON object in swarm plan".to_string())?;
    if open > close {
        return Err("malformed JSON object bounds in swarm plan".to_string());
    }
    Ok(&trimmed[open..=close])
}

fn normalize_file_key(raw: &str) -> String {
    let replaced = raw.trim().replace('\\', "/");
    let mut s = replaced.as_str();
    while let Some(rest) = s.strip_prefix("./") {
        s = rest;
    }
    let mut out = String::with_capacity(s.len());
    let mut prev_slash = false;
    for ch in s.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            prev_slash = false;
            out.push(ch);
        }
    }
    out.trim_matches('/').to_string()
}

fn dedup_trimmed(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let t = item.trim();
        if !t.is_empty() && seen.insert(t.to_string()) {
            out.push(t.to_string());
        }
    }
    out
}

fn unique_slice_id(raw: &str, index: usize, used: &mut HashSet<String>) -> String {
    let base = {
        let t = raw.trim();
        if t.is_empty() {
            format!("s{}", index + 1)
        } else {
            t.to_string()
        }
    };
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let cand = format!("{base}_{suffix}");
        if used.insert(cand.clone()) {
            return cand;
        }
        suffix += 1;
    }
}

fn schedule_waves(slices: &[SwarmSlice]) -> Vec<Vec<usize>> {
    let n = slices.len();
    if n == 0 {
        return Vec::new();
    }
    let id_to_idx: HashMap<&str, usize> = slices
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    let deps: Vec<Vec<usize>> = slices
        .iter()
        .map(|s| {
            s.depends_on
                .iter()
                .filter_map(|d| id_to_idx.get(d.as_str()).copied())
                .collect()
        })
        .collect();

    let mut scheduled = vec![false; n];
    let mut scheduled_count = 0usize;
    let mut waves = Vec::new();

    while scheduled_count < n {
        let ready: Vec<usize> = (0..n)
            .filter(|&i| !scheduled[i] && deps[i].iter().all(|&d| scheduled[d]))
            .collect();

        let wave = if ready.is_empty() {
            let fallback = (0..n).find(|&i| !scheduled[i]).expect("unscheduled slice");
            vec![fallback]
        } else {
            let mut chosen = Vec::new();
            let mut writer_files: HashSet<String> = HashSet::new();
            let mut has_any_writer = false;
            let mut has_unscoped_writer = false;

            for idx in ready {
                if !slices[idx].role.is_writer() {
                    chosen.push(idx);
                    continue;
                }
                let norm_files: Vec<String> = slices[idx]
                    .files
                    .iter()
                    .map(|f| normalize_file_key(f))
                    .filter(|f| !f.is_empty())
                    .collect();
                let conflicts = has_unscoped_writer
                    || (norm_files.is_empty() && has_any_writer)
                    || norm_files.iter().any(|f| writer_files.contains(f));
                if conflicts {
                    continue;
                }
                has_any_writer = true;
                if norm_files.is_empty() {
                    has_unscoped_writer = true;
                } else {
                    writer_files.extend(norm_files);
                }
                chosen.push(idx);
            }
            chosen
        };

        for &idx in &wave {
            scheduled[idx] = true;
            scheduled_count += 1;
        }
        waves.push(wave);
    }

    waves
}

/// Parses orchestrator JSON output into a normalized, wave-scheduled `SwarmPlan`.
pub fn parse_swarm_plan(task: &str, raw: &str) -> Result<SwarmPlan, String> {
    let json_slice = extract_json_object(raw)?;
    let parsed: RawSwarmPlan = serde_json::from_str(json_slice)
        .map_err(|e| format!("failed to parse swarm plan JSON: {e}"))?;
    if parsed.slices.is_empty() {
        return Err("swarm plan contains no slices".to_string());
    }

    let summary = {
        let t = parsed.summary.trim();
        if t.is_empty() {
            let task_t = task.trim();
            if task_t.is_empty() {
                "Swarm execution plan".to_string()
            } else {
                task_t.to_string()
            }
        } else {
            t.to_string()
        }
    };

    let mut used_ids = HashSet::new();
    let mut slices = Vec::new();
    for (idx, raw_slice) in parsed.slices.into_iter().take(MAX_SWARM_SLICES).enumerate() {
        let role = SwarmWorkerRole::parse(&raw_slice.role).ok_or_else(|| {
            format!(
                "unknown worker role `{}` in slice {}",
                raw_slice.role,
                idx + 1
            )
        })?;
        let brief = raw_slice.brief.trim().to_string();
        if brief.is_empty() {
            return Err(format!("slice {} has an empty brief", idx + 1));
        }
        let id = unique_slice_id(&raw_slice.id, idx, &mut used_ids);
        let title = {
            let t = raw_slice.title.trim();
            if t.is_empty() {
                format!("{} {}", role.badge(), idx + 1)
            } else {
                t.to_string()
            }
        };
        let files = dedup_trimmed(raw_slice.files);
        let depends_on = dedup_trimmed(raw_slice.depends_on);
        slices.push(SwarmSlice {
            id,
            role,
            title,
            files,
            depends_on,
            brief,
        });
    }

    let known_ids: HashSet<String> = slices.iter().map(|s| s.id.clone()).collect();
    for slice in &mut slices {
        let own_id = slice.id.clone();
        slice
            .depends_on
            .retain(|dep| dep != &own_id && known_ids.contains(dep));
    }

    let waves = schedule_waves(&slices);
    Ok(SwarmPlan {
        task: task.trim().to_string(),
        summary,
        slices,
        waves,
    })
}

fn provider_label_for_role(cfg: &AppConfig, role: OrchestrationRole) -> (String, String) {
    match cfg.resolve_role(role) {
        Some(p) => (p.id, p.model),
        None => ("unconfigured".to_string(), "-".to_string()),
    }
}

/// Formats a scheduled `SwarmPlan` into interleaved Markdown for chat display.
pub fn format_plan_markdown(plan: &SwarmPlan, cfg: &AppConfig) -> String {
    let mut lines = Vec::new();
    lines.push("### SWARM PLAN".to_string());
    if !plan.summary.trim().is_empty() {
        lines.push(plan.summary.trim().to_string());
    }
    lines.push(String::new());

    let exec_label = crate::i18n::tr("EXECUTOR", "ИСПОЛНИТЕЛЬ");
    let stage_word = crate::i18n::tr("Stage", "Этап");
    let wave_word = crate::i18n::tr("Wave", "Волна");
    let after_word = crate::i18n::tr("after", "после");

    let mut stage_num = 0usize;
    for (wave_idx, wave) in plan.waves.iter().enumerate() {
        for &slice_idx in wave {
            let Some(slice) = plan.slices.get(slice_idx) else {
                continue;
            };
            stage_num += 1;
            let (provider_id, model) =
                provider_label_for_role(cfg, slice.role.as_orchestration_role());
            lines.push(format!("**{stage_word} {stage_num} — {}**", slice.title));
            lines.push(format!(
                "{exec_label}: [{}] ({provider_id} · {model})",
                slice.role.badge()
            ));
            let wave_line = if slice.depends_on.is_empty() {
                format!("{wave_word} {}", wave_idx + 1)
            } else {
                format!(
                    "{wave_word} {} ({after_word}: {})",
                    wave_idx + 1,
                    slice.depends_on.join(", ")
                )
            };
            lines.push(wave_line);
            let brief_line = slice
                .brief
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!("- {brief_line}"));
            lines.push("---".to_string());
            if slice.files.is_empty() {
                lines.push("- (workspace read-only)".to_string());
            } else {
                for file in &slice.files {
                    lines.push(format!("- `{file}`"));
                }
            }
            lines.push("---".to_string());
        }
    }

    let (head_provider, head_model) = provider_label_for_role(cfg, OrchestrationRole::Head);
    let synth_note = crate::i18n::tr(
        "Integration and final synthesis",
        "Интеграция результатов и финальный ответ",
    );
    lines.push(format!(
        "{exec_label}: [HEAD] ({head_provider} · {head_model}) — {synth_note}"
    ));
    lines.join("\n")
}

fn orchestrator_system_prompt() -> String {
    [
        "You are the M-AGI Swarm Orchestrator.",
        "Decompose the task into 1 to 8 bounded, independently verifiable worker slices.",
        "Return ONLY valid raw JSON (no prose outside JSON) matching this schema:",
        r#"{ "summary": "concise plan summary", "slices": [ { "id": "s1", "role": "scout|developer|checker|reviewer", "title": "short title", "files": ["path/to/file"], "depends_on": [], "brief": "clear imperative brief and done-when check" } ] }"#,
        "Rules:",
        "- Keep `scout` and `reviewer` read-only.",
        "- Partition `developer` slices onto disjoint file paths whenever possible.",
        "- When code changes are planned, include a final `checker` or `reviewer` slice depending on the developer slices.",
    ]
    .join("\n")
}

async fn collect_stream_text(
    profile: &ProviderProfile,
    knowledge_prefix: &str,
    system_prompt: &str,
    turns: &[IrTurn],
    cancel: &Arc<AtomicBool>,
    delta_tx: Option<&mpsc::Sender<SwarmEvent>>,
) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("swarm cancelled".to_string());
    }
    let (sub_tx, mut sub_rx) = mpsc::channel(128);
    let mut text = String::new();
    let mut stream_err: Option<String> = None;

    let recv = async {
        while let Some(ev) = sub_rx.recv().await {
            if cancel.load(Ordering::Relaxed) {
                stream_err = Some("swarm cancelled".to_string());
                break;
            }
            match ev {
                StreamEvent::TextDelta(chunk) => {
                    text.push_str(&chunk);
                    if let Some(tx) = delta_tx {
                        let _ = tx.send(SwarmEvent::SynthesisDelta(chunk)).await;
                    }
                }
                StreamEvent::Error(e) => {
                    stream_err = Some(e);
                    break;
                }
                StreamEvent::Done => break,
                _ => {}
            }
        }
    };

    let fut = stream_completion(
        profile,
        knowledge_prefix,
        Some(system_prompt),
        turns,
        false,
        sub_tx,
    );
    let (res, _) = tokio::join!(fut, recv);
    if cancel.load(Ordering::Relaxed) {
        return Err("swarm cancelled".to_string());
    }
    if let Some(err) = stream_err {
        return Err(err);
    }
    res?;
    Ok(text)
}

/// Calls the configured Orchestrator model to decompose `task` into a scheduled `SwarmPlan`.
pub async fn plan_swarm(
    cfg: &AppConfig,
    knowledge_prefix: &str,
    task: &str,
    cancel: Arc<AtomicBool>,
) -> Result<SwarmPlan, String> {
    let profile = cfg
        .resolve_role(OrchestrationRole::Orchestrator)
        .or_else(|| cfg.providers.first().cloned())
        .ok_or_else(|| "no provider configured for orchestrator".to_string())?;
    let sys_prompt = orchestrator_system_prompt();
    let turns = [IrTurn {
        id: 1,
        role: MessageRole::User,
        content: task.to_string(),
        attachments: Vec::new(),
        origin_model: None,
        thinking: None,
        opaque_signature: None,
        tool_calls: Vec::new(),
        tool_result: None,
        approx_tokens: task.len() / 4,
    }];
    let collected = collect_stream_text(
        &profile,
        knowledge_prefix,
        &sys_prompt,
        &turns,
        &cancel,
        None,
    )
    .await?;
    parse_swarm_plan(task, &collected)
}

/// Executes a workspace tool while enforcing `SwarmWorkerRole::tool_policy()`.
pub fn execute_worker_tool(
    workspace: &Path,
    role: SwarmWorkerRole,
    name: &str,
    args_json: &str,
) -> Result<String, String> {
    if name == "recall_memory" {
        return execute_worker_recall(workspace, args_json);
    }
    let (allow_write, allow_shell) = role.tool_policy();
    match name {
        "write_file" | "edit_file" if !allow_write => {
            return Err(format!(
                "tool `{name}` is blocked for role {}",
                role.badge()
            ));
        }
        "run_shell" | "verify_diff" if !allow_shell => {
            return Err(format!(
                "tool `{name}` is blocked for role {}",
                role.badge()
            ));
        }
        _ => {}
    }
    ToolExecutor::new(workspace.to_path_buf(), allow_shell).execute(name, args_json)
}

fn execute_worker_recall(workspace: &Path, args_json: &str) -> Result<String, String> {
    const MAX_RECALL_CHARS: usize = 8000;
    const TRUNC_SUFFIX: &str = "\n...[truncated]";

    let args: serde_json::Value =
        serde_json::from_str(args_json).map_err(|e| format!("invalid recall_memory args: {e}"))?;
    let mem = crate::memory::MemoryStore::open_for_workspace(workspace)?;
    if let Some(id) = args.get("recall_id").and_then(|v| v.as_i64()) {
        return match mem.recall_get(id)? {
            Some(content) => {
                if content.chars().count() > MAX_RECALL_CHARS {
                    let keep = MAX_RECALL_CHARS.saturating_sub(TRUNC_SUFFIX.chars().count());
                    let mut truncated: String = content.chars().take(keep).collect();
                    truncated.push_str(TRUNC_SUFFIX);
                    Ok(truncated)
                } else {
                    Ok(content)
                }
            }
            None => Ok(format!("recall_id {id} not found")),
        };
    }
    if let Some(query) = args
        .get("query")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        let limit = args
            .get("limit")
            .and_then(|v| v.as_u64())
            .map(|n| n.clamp(1, 12) as usize)
            .unwrap_or(5);
        let hits = mem.recall_search(query, limit)?;
        if hits.is_empty() {
            return Ok("no matching observations".to_string());
        }
        return Ok(hits
            .into_iter()
            .map(|h| format!("[#{} | {}] {}", h.id, h.source_label, h.snippet))
            .collect::<Vec<_>>()
            .join("\n"));
    }
    Err("recall_memory requires `recall_id` or `query`".into())
}

fn worker_system_prompt(role: SwarmWorkerRole) -> String {
    let (allow_write, allow_shell) = role.tool_policy();
    let perms = match (allow_write, allow_shell) {
        (false, false) => "Permissions: read-only (`read_file`, `search_text`). File writes and shell commands are blocked.",
        (true, true) => "Permissions: read, edit/write, and shell verification enabled (`read_file`, `write_file`, `edit_file`, `search_text`, `verify_diff`, `run_shell`). Stay strictly inside your assigned file scope.",
        (false, true) => "Permissions: read and verification shell enabled (`read_file`, `search_text`, `verify_diff`, `run_shell`). File writes/edits are blocked.",
        (true, false) => "Permissions: read and file edits enabled; shell disabled.",
    };
    let mission = match role {
        SwarmWorkerRole::Scout => "Gather exact facts, symbol locations, and file:line references without modifying files.",
        SwarmWorkerRole::Developer => "Implement the assigned brief cleanly in the specified files and run targeted checks.",
        SwarmWorkerRole::Checker => "Run verification checks/tests and report concrete Passed/Failed command evidence.",
        SwarmWorkerRole::Reviewer => "Perform an independent read-only review of the changes for correctness, edge cases, and regressions.",
    };
    format!(
        "You are a bounded M-AGI Swarm Worker with role [{}].\n{mission}\n{perms}\nReturn a concise structured digest with these exact section headers:\nFiles/Facts:\nDiff:\nChecks:\nBlockers:",
        role.badge()
    )
}

async fn emit_subagent(
    tx: &Option<mpsc::Sender<SwarmEvent>>,
    id: &str,
    role: &str,
    summary: &str,
    status: SubagentStatus,
) {
    if let Some(sender) = tx {
        let _ = sender
            .send(SwarmEvent::SubagentUpdate(SubagentTrace {
                id: id.to_string(),
                role: role.to_string(),
                summary: summary.to_string(),
                status,
            }))
            .await;
    }
}

fn summarize_worker_output(text: &str, ok: bool) -> String {
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or(if ok { "completed" } else { "failed" });
    let mut out: String = first.chars().take(96).collect();
    if first.chars().count() > 96 {
        out.push_str("...");
    }
    out
}

fn tool_activity_kind(name: &str) -> ActivityKind {
    match name {
        "read_file" => ActivityKind::Read,
        "write_file" | "edit_file" => ActivityKind::Write,
        "search_text" => ActivityKind::Search,
        "run_shell" | "verify_diff" => ActivityKind::Exec,
        _ => ActivityKind::Tool,
    }
}

async fn run_http_worker_loop(
    req: &WorkerRunRequest,
    profile: &ProviderProfile,
    sys_prompt: &str,
    mut turns: Vec<IrTurn>,
    progress_tx: &Option<mpsc::Sender<SwarmEvent>>,
) -> Result<String, String> {
    let mut last_text = String::new();
    for _round in 0..MAX_WORKER_TOOL_ROUNDS {
        if req.cancel.load(Ordering::Relaxed) {
            return Err("swarm cancelled".to_string());
        }
        let (sub_tx, mut sub_rx) = mpsc::channel(128);
        let mut round_text = String::new();
        let mut tool_calls: Vec<CanonicalToolCall> = Vec::new();
        let mut stream_err: Option<String> = None;

        let recv = async {
            while let Some(ev) = sub_rx.recv().await {
                if req.cancel.load(Ordering::Relaxed) {
                    stream_err = Some("swarm cancelled".to_string());
                    break;
                }
                match ev {
                    StreamEvent::TextDelta(c) => round_text.push_str(&c),
                    StreamEvent::ToolCall(tc) => tool_calls.push(tc),
                    StreamEvent::Activity(act) => {
                        if let Some(tx) = progress_tx {
                            let _ = tx.send(SwarmEvent::Activity(act)).await;
                        }
                    }
                    StreamEvent::Error(e) => {
                        stream_err = Some(e);
                        break;
                    }
                    StreamEvent::Done => break,
                    _ => {}
                }
            }
        };

        let fut = stream_completion(
            profile,
            &req.knowledge_prefix,
            Some(sys_prompt),
            &turns,
            true,
            sub_tx,
        );
        let (res, _) = tokio::join!(fut, recv);
        if req.cancel.load(Ordering::Relaxed) {
            return Err("swarm cancelled".to_string());
        }
        if let Some(err) = stream_err {
            return Err(err);
        }
        res?;

        if tool_calls.is_empty() {
            return Ok(round_text);
        }
        last_text = round_text.clone();
        turns.push(IrTurn {
            id: (turns.len() + 1) as u64,
            role: MessageRole::Assistant,
            content: round_text,
            attachments: Vec::new(),
            origin_model: Some(profile.model.clone()),
            thinking: None,
            opaque_signature: None,
            tool_calls: tool_calls.clone(),
            tool_result: None,
            approx_tokens: last_text.len() / 4,
        });

        for call in tool_calls {
            if req.cancel.load(Ordering::Relaxed) {
                return Err("swarm cancelled".to_string());
            }
            if let Some(tx) = progress_tx {
                let _ = tx
                    .send(SwarmEvent::Activity(ActivityEvent {
                        kind: tool_activity_kind(&call.name),
                        target: call.name.clone(),
                        detail: req.sub_id.clone(),
                        finished: false,
                    }))
                    .await;
            }
            let ws = req.workspace.clone();
            let role = req.role;
            let tool_name = call.name.clone();
            let args_json = call.arguments_json.clone();
            let exec_res = tokio::task::spawn_blocking(move || {
                execute_worker_tool(&ws, role, &tool_name, &args_json)
            })
            .await
            .unwrap_or_else(|e| Err(format!("worker tool join error: {e}")));

            let (content, is_error) = match exec_res {
                Ok(out) => (out, false),
                Err(err) => (format!("error: {err}"), true),
            };
            if let Some(tx) = progress_tx {
                let _ = tx
                    .send(SwarmEvent::Activity(ActivityEvent {
                        kind: tool_activity_kind(&call.name),
                        target: call.name.clone(),
                        detail: req.sub_id.clone(),
                        finished: true,
                    }))
                    .await;
            }
            let approx_tokens = content.len() / 4;
            turns.push(IrTurn {
                id: (turns.len() + 1) as u64,
                role: MessageRole::Tool,
                content: content.clone(),
                attachments: Vec::new(),
                origin_model: None,
                thinking: None,
                opaque_signature: None,
                tool_calls: Vec::new(),
                tool_result: Some(CanonicalToolResult {
                    canonical_id: call.canonical_id,
                    name: call.name,
                    content,
                    is_error,
                    recall_id: None,
                }),
                approx_tokens,
            });
        }
    }

    if last_text.trim().is_empty() {
        Ok(format!(
            "Files/Facts:\n- reached max tool rounds ({MAX_WORKER_TOOL_ROUNDS})\nDiff:\n- none\nChecks:\n- none\nBlockers:\n- max tool rounds reached"
        ))
    } else {
        Ok(last_text)
    }
}

/// Runs a single bounded worker slice using role routing and tool-policy enforcement.
pub async fn run_single_worker(
    req: WorkerRunRequest,
    progress_tx: Option<mpsc::Sender<SwarmEvent>>,
) -> SwarmSliceResult {
    let Some(profile) = req.cfg.resolve_role(req.role.as_orchestration_role()) else {
        let err = format!("no provider configured for role {}", req.role.badge());
        emit_subagent(
            &progress_tx,
            &req.sub_id,
            req.role.badge(),
            &err,
            SubagentStatus::Failed,
        )
        .await;
        return SwarmSliceResult {
            slice_id: req.sub_id,
            role: req.role,
            title: req.title,
            model_label: "unconfigured".to_string(),
            ok: false,
            output: err,
        };
    };

    let model_label = format!("{} · {}", profile.id, profile.model);
    let running_summary = format!("{} ({model_label})", req.title);
    emit_subagent(
        &progress_tx,
        &req.sub_id,
        req.role.badge(),
        &running_summary,
        SubagentStatus::Running,
    )
    .await;

    let sys_prompt = worker_system_prompt(req.role);
    let mut prompt_body = format!("Slice: {}\nBrief:\n{}", req.title, req.brief);
    if !req.dep_context.trim().is_empty() {
        prompt_body.push_str("\n\nDependency Context:\n");
        prompt_body.push_str(req.dep_context.trim());
    }
    let turns = vec![IrTurn {
        id: 1,
        role: MessageRole::User,
        content: prompt_body.clone(),
        attachments: Vec::new(),
        origin_model: None,
        thinking: None,
        opaque_signature: None,
        tool_calls: Vec::new(),
        tool_result: None,
        approx_tokens: prompt_body.len() / 4,
    }];

    let outcome = match profile.category {
        ProviderCategory::ApiToken | ProviderCategory::LocalModel => {
            run_http_worker_loop(&req, &profile, &sys_prompt, turns, &progress_tx).await
        }
        ProviderCategory::SubscriptionCli => {
            collect_stream_text(
                &profile,
                &req.knowledge_prefix,
                &sys_prompt,
                &turns,
                &req.cancel,
                None,
            )
            .await
        }
    };

    let (ok, output) = match outcome {
        Ok(text) => (true, text),
        Err(err) => (false, err),
    };
    let final_status = if ok {
        SubagentStatus::Done
    } else {
        SubagentStatus::Failed
    };
    let summary = summarize_worker_output(&output, ok);
    emit_subagent(
        &progress_tx,
        &req.sub_id,
        req.role.badge(),
        &summary,
        final_status,
    )
    .await;

    SwarmSliceResult {
        slice_id: req.sub_id,
        role: req.role,
        title: req.title,
        model_label,
        ok,
        output,
    }
}

fn build_dep_context(slice: &SwarmSlice, digests: &HashMap<String, String>) -> String {
    let mut parts = Vec::new();
    for dep_id in &slice.depends_on {
        if let Some(digest) = digests.get(dep_id) {
            parts.push(format!("### Dependency {dep_id}\n{digest}"));
        }
    }
    parts.join("\n\n")
}

fn synthesis_system_prompt() -> &'static str {
    "You are HEAD of the M-AGI swarm.\nSynthesize the worker digests into one clear, accurate final answer for the user.\nOnly state file paths, symbol names, behaviors, and check outputs present in the worker digests. Explicitly highlight any failed slices or blockers."
}

fn build_synthesis_prompt(plan: &SwarmPlan, results: &[SwarmSliceResult]) -> String {
    let mut out = format!(
        "Task:\n{}\n\nPlan Summary:\n{}\n\nWorker Digests:\n",
        plan.task, plan.summary
    );
    for res in results {
        let status = if res.ok { "OK" } else { "FAILED" };
        out.push_str(&format!(
            "\n--- [{}] {} ({}, {}) [{}] ---\n{}\n",
            res.role.badge(),
            res.title,
            res.slice_id,
            res.model_label,
            status,
            res.output.trim()
        ));
    }
    out
}

/// Executes all waves of `plan` concurrently per wave and streams final HEAD synthesis.
pub async fn execute_swarm_plan(
    cfg: AppConfig,
    workspace: PathBuf,
    knowledge_prefix: String,
    plan: SwarmPlan,
    cancel: Arc<AtomicBool>,
    tx: mpsc::Sender<SwarmEvent>,
) -> Result<SwarmRunResult, String> {
    let mut plan_steps: Vec<PlanStep> = plan
        .slices
        .iter()
        .map(|s| PlanStep {
            title: format!("[{}] {}", s.role.badge(), s.title),
            status: PlanStepStatus::Pending,
        })
        .collect();
    plan_steps.push(PlanStep {
        title: "HEAD: synthesis".to_string(),
        status: PlanStepStatus::Pending,
    });
    let _ = tx.send(SwarmEvent::PlanSteps(plan_steps.clone())).await;

    let mut results_by_idx: Vec<Option<SwarmSliceResult>> = vec![None; plan.slices.len()];
    let mut digests_by_id: HashMap<String, String> = HashMap::new();

    for wave in &plan.waves {
        if cancel.load(Ordering::Relaxed) {
            let msg = "swarm cancelled".to_string();
            let _ = tx.send(SwarmEvent::Error(msg.clone())).await;
            return Err(msg);
        }
        for &slice_idx in wave {
            if let Some(step) = plan_steps.get_mut(slice_idx) {
                step.status = PlanStepStatus::InProgress;
            }
        }
        let _ = tx.send(SwarmEvent::PlanSteps(plan_steps.clone())).await;

        let mut join_set = JoinSet::new();
        for &slice_idx in wave {
            let Some(slice) = plan.slices.get(slice_idx) else {
                continue;
            };
            let dep_context = build_dep_context(slice, &digests_by_id);
            let req = WorkerRunRequest {
                cfg: cfg.clone(),
                workspace: workspace.clone(),
                knowledge_prefix: knowledge_prefix.clone(),
                role: slice.role,
                sub_id: slice.id.clone(),
                title: slice.title.clone(),
                brief: slice.brief.clone(),
                dep_context,
                cancel: cancel.clone(),
            };
            let progress_tx = tx.clone();
            join_set
                .spawn(async move { (slice_idx, run_single_worker(req, Some(progress_tx)).await) });
        }

        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok((slice_idx, res)) => {
                    if let Some(slot) = results_by_idx.get_mut(slice_idx) {
                        *slot = Some(res);
                    }
                }
                Err(err) => {
                    let msg = format!("worker task join error: {err}");
                    let _ = tx.send(SwarmEvent::Error(msg.clone())).await;
                    return Err(msg);
                }
            }
        }

        for &slice_idx in wave {
            if let Some(step) = plan_steps.get_mut(slice_idx) {
                step.status = PlanStepStatus::Done;
            }
            if let Some(Some(res)) = results_by_idx.get(slice_idx) {
                digests_by_id.insert(
                    res.slice_id.clone(),
                    format!("[{} | ok={}]\n{}", res.role.badge(), res.ok, res.output),
                );
            }
        }
        let _ = tx.send(SwarmEvent::PlanSteps(plan_steps.clone())).await;
    }

    if cancel.load(Ordering::Relaxed) {
        let msg = "swarm cancelled".to_string();
        let _ = tx.send(SwarmEvent::Error(msg.clone())).await;
        return Err(msg);
    }

    if let Some(last) = plan_steps.last_mut() {
        last.status = PlanStepStatus::InProgress;
    }
    let _ = tx.send(SwarmEvent::PlanSteps(plan_steps.clone())).await;

    let results: Vec<SwarmSliceResult> = results_by_idx.into_iter().flatten().collect();
    let head_profile = cfg
        .resolve_role(OrchestrationRole::Head)
        .or_else(|| cfg.providers.first().cloned())
        .ok_or_else(|| "no provider configured for HEAD".to_string())?;
    let synth_prompt = build_synthesis_prompt(&plan, &results);
    let synth_turns = [IrTurn {
        id: 1,
        role: MessageRole::User,
        content: synth_prompt.clone(),
        attachments: Vec::new(),
        origin_model: None,
        thinking: None,
        opaque_signature: None,
        tool_calls: Vec::new(),
        tool_result: None,
        approx_tokens: synth_prompt.len() / 4,
    }];

    let synthesis = match collect_stream_text(
        &head_profile,
        &knowledge_prefix,
        synthesis_system_prompt(),
        &synth_turns,
        &cancel,
        Some(&tx),
    )
    .await
    {
        Ok(text) => text,
        Err(err) => {
            let _ = tx.send(SwarmEvent::Error(err.clone())).await;
            return Err(err);
        }
    };

    if let Some(last) = plan_steps.last_mut() {
        last.status = PlanStepStatus::Done;
    }
    let _ = tx.send(SwarmEvent::PlanSteps(plan_steps)).await;

    let run_result = SwarmRunResult {
        plan,
        results,
        synthesis,
    };
    let _ = tx.send(SwarmEvent::Finished(run_result.clone())).await;
    Ok(run_result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliProtocol;
    use std::fs;

    struct RestoreEnGuard;
    impl Drop for RestoreEnGuard {
        fn drop(&mut self) {
            crate::i18n::set_active_lang(crate::i18n::DEFAULT_LANG_ID);
        }
    }

    fn make_stub_cli_cfg(script: &str) -> AppConfig {
        let mut cfg = AppConfig::default_with_presets();
        let mut stub = cfg.provider("hermes").expect("hermes preset").clone();
        stub.id = "stub-cli".to_string();
        stub.model = "stub-model".to_string();
        stub.cli_binary = Some("/bin/sh".to_string());
        stub.cli_protocol = Some(CliProtocol::PlainCli);
        stub.cli_args = vec!["-c".to_string(), script.to_string()];
        cfg.providers.push(stub);
        cfg.active_provider = "stub-cli".to_string();
        cfg
    }

    #[test]
    fn parse_swarm_plan_extracts_fenced_json_and_serializes_developer_file_conflicts() {
        let raw = r#"Here is the decomposed plan:
```json
{
  "summary": "Update parser and verify",
  "slices": [
    {
      "id": "s1",
      "role": "developer",
      "title": "Edit lib",
      "files": ["./src/lib.rs"],
      "depends_on": [],
      "brief": "Add pub mod swarm"
    },
    {
      "id": "s2",
      "role": "builder",
      "title": "Update lib exports",
      "files": ["src/lib.rs"],
      "depends_on": [],
      "brief": "Re-export helper"
    },
    {
      "id": "s3",
      "role": "scout",
      "title": "Inspect lib",
      "files": ["src/lib.rs"],
      "depends_on": [],
      "brief": "Gather symbols"
    },
    {
      "id": "s4",
      "role": "checker",
      "title": "Run tests",
      "files": [],
      "depends_on": ["s1", "s2", "missing_dep"],
      "brief": "Run cargo test"
    }
  ]
}
```"#;

        let plan = parse_swarm_plan("Refactor lib", raw).expect("parse fenced plan");
        assert_eq!(plan.summary, "Update parser and verify");
        assert_eq!(plan.slices.len(), 4);
        assert_eq!(plan.slices[1].role, SwarmWorkerRole::Developer);
        assert_eq!(plan.slices[3].depends_on, vec!["s1", "s2"]);
        // Wave 0 runs s1 (developer) + s3 (scout read-only), deferring s2 (conflicting developer on src/lib.rs).
        // Wave 1 runs s2. Wave 2 runs s4 after both s1 and s2 complete.
        assert_eq!(plan.waves, vec![vec![0, 2], vec![1], vec![3]]);
    }

    #[test]
    fn worker_tool_policy_blocks_writes_for_scout_reviewer_and_checker_and_allows_shell_for_checker(
    ) {
        let ws = std::env::temp_dir().join(format!("m_agi_swarm_policy_{}", std::process::id()));
        let _ = fs::remove_dir_all(&ws);
        fs::create_dir_all(&ws).expect("create temp ws");
        fs::write(ws.join("note.txt"), "hello\n").expect("seed file");

        assert_eq!(SwarmWorkerRole::Scout.tool_policy(), (false, false));
        assert_eq!(SwarmWorkerRole::Reviewer.tool_policy(), (false, false));
        assert_eq!(SwarmWorkerRole::Checker.tool_policy(), (false, true));
        assert_eq!(SwarmWorkerRole::Developer.tool_policy(), (true, true));

        let read_args = r#"{"path":"note.txt","start_line":1,"end_line":2}"#;
        let write_args = r#"{"path":"note.txt","content":"mutated"}"#;
        let edit_args = r#"{"path":"note.txt","old_string":"hello","new_string":"hi"}"#;
        let shell_args = r#"{"command":"printf ok"}"#;

        for ro_role in [SwarmWorkerRole::Scout, SwarmWorkerRole::Reviewer] {
            assert!(execute_worker_tool(&ws, ro_role, "read_file", read_args).is_ok());
            assert!(execute_worker_tool(&ws, ro_role, "write_file", write_args).is_err());
            assert!(execute_worker_tool(&ws, ro_role, "edit_file", edit_args).is_err());
            assert!(execute_worker_tool(&ws, ro_role, "run_shell", shell_args).is_err());
        }

        assert!(
            execute_worker_tool(&ws, SwarmWorkerRole::Checker, "write_file", write_args).is_err()
        );
        assert!(
            execute_worker_tool(&ws, SwarmWorkerRole::Checker, "edit_file", edit_args).is_err()
        );
        assert_eq!(
            execute_worker_tool(&ws, SwarmWorkerRole::Checker, "run_shell", shell_args)
                .expect("checker shell"),
            "ok"
        );

        assert!(
            execute_worker_tool(&ws, SwarmWorkerRole::Developer, "write_file", write_args).is_ok()
        );
        assert_eq!(
            fs::read_to_string(ws.join("note.txt")).expect("read mutated"),
            "mutated"
        );
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn format_plan_markdown_includes_executor_role_and_files_in_en_and_ru() {
        let _lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let _restore = RestoreEnGuard;

        let mut cfg = AppConfig::default_with_presets();
        cfg.active_provider = "agy".to_string();
        cfg.set_role_spec(OrchestrationRole::Scout, "zcode");

        let plan = SwarmPlan {
            task: "Inspect and edit".to_string(),
            summary: "Two-stage plan".to_string(),
            slices: vec![
                SwarmSlice {
                    id: "s1".to_string(),
                    role: SwarmWorkerRole::Scout,
                    title: "Scan types".to_string(),
                    files: vec!["crates/m-agi/src/lib.rs".to_string()],
                    depends_on: Vec::new(),
                    brief: "Check existing public types".to_string(),
                },
                SwarmSlice {
                    id: "s2".to_string(),
                    role: SwarmWorkerRole::Developer,
                    title: "Add module".to_string(),
                    files: Vec::new(),
                    depends_on: vec!["s1".to_string()],
                    brief: "Implement swarm module".to_string(),
                },
            ],
            waves: vec![vec![0], vec![1]],
        };

        crate::i18n::set_active_lang("en");
        let en = format_plan_markdown(&plan, &cfg);
        assert!(en.contains("### SWARM PLAN"));
        assert!(en.contains("**Stage 1 — Scan types**"));
        assert!(en.contains("EXECUTOR: [SCOUT] (zcode ·"));
        assert!(en.contains("Wave 1"));
        assert!(en.contains("- `crates/m-agi/src/lib.rs`"));
        assert!(en.contains("**Stage 2 — Add module**"));
        assert!(en.contains("EXECUTOR: [DEVELOPER] (agy ·"));
        assert!(en.contains("Wave 2 (after: s1)"));
        assert!(en.contains("- (workspace read-only)"));
        assert!(en.contains("EXECUTOR: [HEAD] (agy ·"));

        crate::i18n::set_active_lang("ru");
        let ru = format_plan_markdown(&plan, &cfg);
        assert!(ru.contains("**Этап 1 — Scan types**"));
        assert!(ru.contains("ИСПОЛНИТЕЛЬ: [SCOUT] (zcode ·"));
        assert!(ru.contains("Волна 1"));
        assert!(ru.contains("Волна 2 (после: s1)"));
        assert!(ru.contains("ИСПОЛНИТЕЛЬ: [HEAD] (agy ·"));
    }

    #[tokio::test]
    async fn execute_swarm_plan_runs_waves_and_synthesizes_with_stub_cli() {
        let script = r#"input=$(cat); case "$input" in *"HEAD of the M-AGI swarm"*) printf 'SYNTHESIS COMPLETE\n' ;; *"Slice: Check workspace"*) printf 'Files/Facts:\n- checked\nDiff:\n- none\nChecks:\n- ok\nBlockers:\n- none\n' ;; *) printf 'Files/Facts:\n- edited\nDiff:\n- patch\nChecks:\n- passed\nBlockers:\n- none\n' ;; esac"#;
        let cfg = make_stub_cli_cfg(script);
        let plan = SwarmPlan {
            task: "Ship feature".to_string(),
            summary: "Scout then develop".to_string(),
            slices: vec![
                SwarmSlice {
                    id: "s1".to_string(),
                    role: SwarmWorkerRole::Scout,
                    title: "Check workspace".to_string(),
                    files: vec!["src/lib.rs".to_string()],
                    depends_on: Vec::new(),
                    brief: "Inspect symbols".to_string(),
                },
                SwarmSlice {
                    id: "s2".to_string(),
                    role: SwarmWorkerRole::Developer,
                    title: "Implement feature".to_string(),
                    files: vec!["src/swarm.rs".to_string()],
                    depends_on: vec!["s1".to_string()],
                    brief: "Write implementation".to_string(),
                },
            ],
            waves: vec![vec![0], vec![1]],
        };

        let ws = std::env::temp_dir().join(format!("m_agi_swarm_exec_{}", std::process::id()));
        let _ = fs::remove_dir_all(&ws);
        fs::create_dir_all(&ws).expect("create temp ws");

        let (tx, mut rx) = mpsc::channel(64);
        let cancel = Arc::new(AtomicBool::new(false));
        let res = execute_swarm_plan(cfg, ws.clone(), String::new(), plan, cancel, tx)
            .await
            .expect("swarm run succeeds");

        assert_eq!(res.results.len(), 2);
        assert!(res.results[0].ok);
        assert!(res.results[0].output.contains("checked"));
        assert!(res.results[1].ok);
        assert!(res.results[1].output.contains("passed"));
        assert_eq!(res.synthesis.trim(), "SYNTHESIS COMPLETE");

        let mut saw_subagent = 0usize;
        let mut saw_synth_delta = false;
        let mut saw_finished = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                SwarmEvent::SubagentUpdate(_) => saw_subagent += 1,
                SwarmEvent::SynthesisDelta(chunk) if chunk.contains("SYNTHESIS COMPLETE") => {
                    saw_synth_delta = true;
                }
                SwarmEvent::Finished(_) => saw_finished = true,
                _ => {}
            }
        }
        assert!(saw_subagent >= 4);
        assert!(saw_synth_delta);
        assert!(saw_finished);

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn worker_recall_memory_reads_by_id_and_fts_query() {
        let ws = std::env::temp_dir().join(format!("m_agi_swarm_recall_{}", std::process::id()));
        let _ = fs::remove_dir_all(&ws);
        fs::create_dir_all(&ws).expect("create temp ws");

        let mem = crate::memory::MemoryStore::open_for_workspace(&ws).expect("open memory store");
        let obs_id = mem
            .store_observation(
                "sess-1",
                "run_shell:cargo test",
                "test result: ok. 42 passed; recall_marker_alpha verified",
            )
            .expect("store observation");

        let by_id_args = format!(r#"{{"recall_id":{obs_id}}}"#);
        let by_id_out =
            execute_worker_tool(&ws, SwarmWorkerRole::Scout, "recall_memory", &by_id_args)
                .expect("scout recall by id");
        assert!(by_id_out.contains("recall_marker_alpha verified"));

        let missing_out = execute_worker_tool(
            &ws,
            SwarmWorkerRole::Scout,
            "recall_memory",
            r#"{"recall_id":999999}"#,
        )
        .expect("missing recall id returns not found string");
        assert_eq!(missing_out, "recall_id 999999 not found");

        let fts_out = execute_worker_tool(
            &ws,
            SwarmWorkerRole::Scout,
            "recall_memory",
            r#"{"query":"recall_marker_alpha","limit":3}"#,
        )
        .expect("scout recall by fts query");
        assert!(fts_out.contains(&format!("[#{obs_id} | run_shell:cargo test]")));
        assert!(fts_out.contains("recall_marker_alpha"));

        let empty_fts = execute_worker_tool(
            &ws,
            SwarmWorkerRole::Scout,
            "recall_memory",
            r#"{"query":"nonexistent_token_xyz"}"#,
        )
        .expect("empty fts query returns message");
        assert_eq!(empty_fts, "no matching observations");

        assert!(execute_worker_tool(&ws, SwarmWorkerRole::Scout, "recall_memory", "{}").is_err());

        let _ = fs::remove_dir_all(&ws);
    }
}

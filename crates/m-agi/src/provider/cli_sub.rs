//! Subscription CLI subprocess streaming adapter (Claude, Codex, Plain CLI).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::config::ProviderProfile;
use crate::provider::{effective_idle_timeout, find_binary_in_path, format_prompt_packet};
use crate::tui::progress::summarize_subagent_brief;
use crate::{
    detect_skill_name, ActivityEvent, ActivityKind, CanonicalToolCall, CliProtocol, IrTurn,
    MessageRole, PlanStep, PlanStepStatus, StreamEvent, SubagentStatus, SubagentTrace,
};

fn is_recursive_m_agi(bin: &str) -> bool {
    std::env::var("M_AGI_SUBPROCESS").as_deref() == Ok("1")
        && Path::new(bin).file_name().and_then(|n| n.to_str()) == Some("m-agi")
}

fn emit_str(ev: &mut Vec<StreamEvent>, v: &Value, f: fn(String) -> StreamEvent) {
    if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
        ev.push(f(s.to_string()));
    }
}

fn first_non_empty<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| v[*k].as_str().filter(|s| !s.is_empty()))
}

fn push_usage(ev: &mut Vec<StreamEvent>, obj: &Value, allow_zero: bool) {
    if let Some(u) = obj.as_object() {
        let i = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let o = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        if allow_zero || i > 0 || o > 0 {
            ev.push(StreamEvent::Usage {
                input_tokens: i,
                output_tokens: o,
            });
        }
    }
}

fn push_thinking_tokens(ev: &mut Vec<StreamEvent>, usage: &Value) {
    if let Some(n) = ["thinking_tokens", "thought_tokens", "thoughtTokens"]
        .iter()
        .find_map(|k| usage[*k].as_u64())
        .filter(|&n| n > 0)
    {
        ev.push(StreamEvent::ThinkingTokens(n as usize));
    }
}

/// Native CLI session continuation payload (reuses server-side CLI cache with delta turns only).
#[derive(Debug, Clone, Copy)]
pub struct NativeCliResume<'a> {
    pub session_id: &'a str,
    pub delta_turns: &'a [IrTurn],
}

/// Returns true when the CLI protocol supports resuming a native server-side session with delta turns.
pub fn supports_native_cli_resume(proto: CliProtocol) -> bool {
    matches!(
        proto,
        CliProtocol::AgyStreamJson | CliProtocol::ClaudeStreamJson | CliProtocol::CodexJson
    )
}

fn substitute_prompt_args(base_args: &[String], prompt: &str) -> (Vec<String>, bool) {
    let uses_prompt_arg = base_args.iter().any(|a| a.contains("{prompt}"));
    let args = if uses_prompt_arg {
        base_args
            .iter()
            .map(|a| a.replace("{prompt}", prompt))
            .collect()
    } else {
        base_args.to_vec()
    };
    (args, uses_prompt_arg)
}

/// Builds CLI arguments for resuming an existing native session, returning `(args, uses_prompt_arg)`.
pub fn build_native_resume_args(
    proto: CliProtocol,
    base_args: &[String],
    native_sid: &str,
    prompt: &str,
) -> (Vec<String>, bool) {
    let (sub_args, uses_prompt_arg) = substitute_prompt_args(base_args, prompt);
    let args = match proto {
        CliProtocol::AgyStreamJson => {
            if base_args
                .iter()
                .any(|a| a == "--conversation" || a.starts_with("--conversation=") || a == "-r")
            {
                sub_args
            } else {
                let mut out = Vec::with_capacity(sub_args.len() + 2);
                out.push("--conversation".to_string());
                out.push(native_sid.to_string());
                out.extend(sub_args);
                out
            }
        }
        CliProtocol::ClaudeStreamJson => {
            if base_args
                .iter()
                .any(|a| a == "--resume" || a.starts_with("--resume=") || a == "-r")
            {
                sub_args
            } else {
                let mut out = Vec::with_capacity(sub_args.len() + 2);
                out.push("--resume".to_string());
                out.push(native_sid.to_string());
                out.extend(sub_args);
                out
            }
        }
        CliProtocol::CodexJson => {
            if base_args.first().map(String::as_str) == Some("exec")
                && base_args.get(1).map(String::as_str) != Some("resume")
            {
                let mut out = Vec::with_capacity(sub_args.len() + 2);
                out.push("exec".to_string());
                out.push("resume".to_string());
                out.push(native_sid.to_string());
                out.extend(sub_args.into_iter().skip(1));
                out
            } else {
                sub_args
            }
        }
        CliProtocol::ZcodeStreamJson | CliProtocol::AcpStdio | CliProtocol::PlainCli => sub_args,
    };
    (args, uses_prompt_arg)
}

/// Formats a compact prompt for external CLI agents that already load workspace instructions.
pub fn format_cli_prompt(
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
) -> String {
    let sys = if system_prefix.trim().is_empty() || system_prefix.len() > 2400 {
        ""
    } else {
        system_prefix.trim()
    };
    let mem = anchored_delta.map(str::trim).filter(|s| !s.is_empty());
    if sys.is_empty()
        && mem.is_none()
        && turns.len() == 1
        && turns[0].role == MessageRole::User
        && turns[0].tool_calls.is_empty()
        && turns[0].tool_result.is_none()
    {
        let mut out = turns[0].content.trim().to_string();
        for (idx, att) in turns[0].attachments.iter().enumerate() {
            out.push_str(&format!(
                "\n[Attached image IMAGE_{}: {} ({})]",
                idx + 1,
                att.path,
                att.mime_type
            ));
        }
        return out;
    }
    format_prompt_packet(sys, mem, turns)
}

fn shorten_target(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let rel = std::env::current_dir()
        .ok()
        .and_then(|cwd| {
            let prefix = cwd.to_string_lossy();
            let rest = trimmed.strip_prefix(prefix.as_ref())?;
            Some(rest.trim_start_matches('/').to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| trimmed.to_string());
    let first_line = rel.lines().next().unwrap_or(&rel).trim();
    if first_line.chars().count() > 80 {
        let mut s: String = first_line.chars().take(77).collect();
        s.push_str("...");
        s
    } else {
        first_line.to_string()
    }
}

fn agy_tool_activity(su: &Value) -> Option<ActivityEvent> {
    let name = su["tool_name"].as_str().filter(|s| !s.is_empty())?;
    let state = su["state"].as_str().unwrap_or("ACTIVE");
    let finished = state == "DONE";
    let params = &su["tool_info"]["parameters"];
    let path_or_cmd = params["Path"]
        .as_str()
        .or_else(|| params["TargetFile"].as_str())
        .or_else(|| params["CommandLine"].as_str())
        .or_else(|| params["toolSummary"].as_str())
        .or_else(|| params["Role"].as_str())
        .or_else(|| params["query"].as_str())
        .or_else(|| params["Pattern"].as_str())
        .or_else(|| params["Query"].as_str())
        .or_else(|| params["SearchPath"].as_str())
        .or_else(|| params["DirectoryPath"].as_str())
        .unwrap_or("");

    if let Some(skill) = detect_skill_name(path_or_cmd) {
        return Some(ActivityEvent {
            kind: ActivityKind::Skill,
            target: skill,
            detail: "SKILL.md".to_string(),
            finished,
        });
    }

    let kind = match name {
        "read_file" | "view_file" | "list_dir" => ActivityKind::Read,
        "edit_file"
        | "write_file"
        | "write_to_file"
        | "replace_file_content"
        | "multi_replace_file_content" => ActivityKind::Write,
        "run_command" => ActivityKind::Exec,
        "grep_search" | "find_by_name" | "search_web" => ActivityKind::Search,
        "invoke_subagent" => ActivityKind::Subagent,
        _ => ActivityKind::Tool,
    };

    let target = if path_or_cmd.trim().is_empty() {
        name.to_string()
    } else {
        shorten_target(path_or_cmd)
    };
    let detail = if finished {
        su["tool_info"]["output"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(shorten_target)
            .or_else(|| {
                su["tool_info"]["duration_seconds"]
                    .as_f64()
                    .map(|d| format!("{d:.1}s"))
            })
            .unwrap_or_default()
    } else {
        String::new()
    };
    Some(ActivityEvent {
        kind,
        target,
        detail,
        finished,
    })
}

fn map_plan_status(raw: &str) -> PlanStepStatus {
    match raw.trim().to_ascii_lowercase().as_str() {
        "done" | "completed" | "skipped" => PlanStepStatus::Done,
        "in_progress" | "active" | "running" => PlanStepStatus::InProgress,
        _ => PlanStepStatus::Pending,
    }
}

fn agy_plan_steps(su: &Value) -> Option<Vec<PlanStep>> {
    if su["tool_name"].as_str()? != "update_steps" {
        return None;
    }
    let arr = su["tool_info"]["parameters"]["steps"].as_array()?;
    let steps: Vec<PlanStep> = arr
        .iter()
        .filter_map(|item| {
            let title = item["title"].as_str()?.trim();
            (!title.is_empty()).then(|| PlanStep {
                title: title.to_string(),
                status: map_plan_status(item["status"].as_str().unwrap_or("pending")),
            })
        })
        .collect();
    (!steps.is_empty()).then_some(steps)
}

fn agy_subagent_trace(su: &Value) -> Option<SubagentTrace> {
    let name = su["tool_name"].as_str()?;
    if !matches!(name, "invoke_subagent" | "run_workflow") {
        return None;
    }
    let params = &su["tool_info"]["parameters"];
    let role = params["Role"]
        .as_str()
        .or_else(|| params["Description"].as_str())
        .or_else(|| params["TypeName"].as_str())
        .unwrap_or("Subagent")
        .trim();
    let brief = params["Prompt"]
        .as_str()
        .or_else(|| params["Description"].as_str())
        .unwrap_or("");
    let state = su["state"].as_str().unwrap_or("ACTIVE");
    let out_str = su["tool_info"]["output"].as_str().unwrap_or("");
    let status = if matches!(state, "ERROR" | "FAILED") {
        SubagentStatus::Failed
    } else if state == "DONE" && !out_str.contains("conversationId") {
        SubagentStatus::Done
    } else {
        SubagentStatus::Running
    };
    let id = su["step_id"]
        .as_str()
        .or_else(|| su["id"].as_str())
        .unwrap_or(role)
        .to_string();
    Some(SubagentTrace {
        id,
        role: role.to_string(),
        summary: summarize_subagent_brief(brief, role),
        status,
    })
}

/// Parses a single Antigravity CLI (`agy --output-format stream-json`) NDJSON line.
pub fn parse_agy_stream_line(line: &str, saw_text_delta: &mut bool) -> Vec<StreamEvent> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    let mut ev = Vec::new();
    if let Some(id) = first_non_empty(&val, &["conversation_id", "session_id"])
        .or_else(|| first_non_empty(&val["result"], &["conversation_id", "session_id"]))
        .or_else(|| first_non_empty(&val["step_update"], &["conversation_id", "session_id"]))
    {
        ev.push(StreamEvent::NativeSessionId(id.to_string()));
    }
    match val["event"].as_str().unwrap_or("") {
        "step_update" => {
            let su = &val["step_update"];
            match su["step_type"].as_str().unwrap_or("") {
                "agent_response" => {
                    if let Some(thought) = first_non_empty(
                        su,
                        &[
                            "thought_delta",
                            "thinking_delta",
                            "reasoning_delta",
                            "thought",
                            "thinking",
                            "reasoning",
                        ],
                    ) {
                        ev.push(StreamEvent::ThinkingDelta(thought.to_string()));
                    }
                    if let Some(delta) = su["text_delta"].as_str().filter(|s| !s.is_empty()) {
                        *saw_text_delta = true;
                        ev.push(StreamEvent::TextDelta(delta.to_string()));
                    }
                    push_thinking_tokens(&mut ev, &su["usage"]);
                }
                "tool" => {
                    if let Some(steps) = agy_plan_steps(su) {
                        ev.push(StreamEvent::PlanSteps(steps));
                    } else {
                        if let Some(sub) = agy_subagent_trace(su) {
                            ev.push(StreamEvent::SubagentUpdate(sub));
                        }
                        if let Some(act) = agy_tool_activity(su) {
                            ev.push(StreamEvent::Activity(act));
                        }
                    }
                }
                other => {
                    let st = other.to_ascii_lowercase();
                    if st.contains("thought") || st.contains("think") || st.contains("reason") {
                        if let Some(thought) = first_non_empty(
                            su,
                            &[
                                "thought_delta",
                                "thinking_delta",
                                "reasoning_delta",
                                "text_delta",
                                "thought",
                                "thinking",
                                "reasoning",
                                "text",
                            ],
                        ) {
                            ev.push(StreamEvent::ThinkingDelta(thought.to_string()));
                        }
                    }
                }
            }
        }
        "result" => {
            let res = &val["result"];
            let status = res["status"].as_str().unwrap_or("");
            let err = res["error"].as_str().filter(|s| !s.is_empty());
            if (!status.is_empty() && status != "SUCCESS") || err.is_some() {
                let msg = err
                    .or_else(|| res["response"].as_str().filter(|s| !s.is_empty()))
                    .unwrap_or(if status.is_empty() {
                        "agy error"
                    } else {
                        status
                    });
                ev.push(StreamEvent::Error(msg.to_string()));
            } else {
                if let Some(thought) = first_non_empty(res, &["thought", "thinking", "reasoning"]) {
                    ev.push(StreamEvent::ThinkingDelta(thought.to_string()));
                }
                if !*saw_text_delta {
                    emit_str(&mut ev, &res["response"], StreamEvent::TextDelta);
                }
            }
            push_usage(&mut ev, &res["usage"], false);
            push_thinking_tokens(&mut ev, &res["usage"]);
        }
        _ => {}
    }
    ev
}

fn claude_tool_activity(name: &str, input: &Value) -> ActivityEvent {
    if name == "Skill" {
        let skill = input["skill"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("skill");
        return ActivityEvent {
            kind: ActivityKind::Skill,
            target: skill.to_string(),
            detail: "SKILL.md".to_string(),
            finished: false,
        };
    }
    if let Some(skill) = input["file_path"]
        .as_str()
        .and_then(detect_skill_name)
        .or_else(|| input["command"].as_str().and_then(detect_skill_name))
    {
        return ActivityEvent {
            kind: ActivityKind::Skill,
            target: skill,
            detail: "SKILL.md".to_string(),
            finished: false,
        };
    }
    let (kind, raw_target) = match name {
        "Read" => (
            ActivityKind::Read,
            input["file_path"].as_str().unwrap_or(name),
        ),
        "Edit" | "Write" | "MultiEdit" => (
            ActivityKind::Write,
            input["file_path"].as_str().unwrap_or(name),
        ),
        "Bash" => (
            ActivityKind::Exec,
            input["description"]
                .as_str()
                .or_else(|| input["command"].as_str())
                .unwrap_or(name),
        ),
        "Grep" | "Glob" => (
            ActivityKind::Search,
            input["pattern"]
                .as_str()
                .or_else(|| input["path"].as_str())
                .unwrap_or(name),
        ),
        "Task" => (
            ActivityKind::Subagent,
            input["description"]
                .as_str()
                .or_else(|| input["subagent_type"].as_str())
                .unwrap_or(name),
        ),
        _ => (ActivityKind::Tool, name),
    };
    ActivityEvent {
        kind,
        target: shorten_target(raw_target),
        detail: String::new(),
        finished: false,
    }
}

/// Parses a single Claude Code `--output-format stream-json` NDJSON line.
pub fn parse_claude_stream_line(line: &str) -> Vec<StreamEvent> {
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let mut ev = Vec::new();
    if let Some(id) = first_non_empty(&val, &["session_id"]) {
        ev.push(StreamEvent::NativeSessionId(id.to_string()));
    }
    match val["type"].as_str().unwrap_or("") {
        "assistant" => {
            if val["is_api_error_message"].as_bool() == Some(true) || val["error"].is_string() {
                let mut msg = val["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("");
                if msg.trim().is_empty() {
                    msg = val["error"].as_str().unwrap_or("claude error").to_string();
                }
                ev.push(StreamEvent::Error(msg));
                return ev;
            }
            for b in val["message"]["content"].as_array().into_iter().flatten() {
                match b["type"].as_str().unwrap_or("") {
                    "text" => emit_str(&mut ev, &b["text"], StreamEvent::TextDelta),
                    "thinking" => {
                        emit_str(&mut ev, &b["thinking"], StreamEvent::ThinkingDelta);
                        emit_str(&mut ev, &b["signature"], StreamEvent::Signature);
                    }
                    "tool_use" => {
                        let id = b["id"].as_str().unwrap_or("call_0").to_string();
                        let name = b["name"].as_str().unwrap_or("unknown").to_string();
                        if name == "TodoWrite" {
                            if let Some(todos) = b["input"]["todos"].as_array() {
                                let steps: Vec<PlanStep> = todos
                                    .iter()
                                    .filter_map(|t| {
                                        let title = t["content"]
                                            .as_str()
                                            .or_else(|| t["title"].as_str())?
                                            .trim();
                                        (!title.is_empty()).then(|| PlanStep {
                                            title: title.to_string(),
                                            status: map_plan_status(
                                                t["status"].as_str().unwrap_or("pending"),
                                            ),
                                        })
                                    })
                                    .collect();
                                if !steps.is_empty() {
                                    ev.push(StreamEvent::PlanSteps(steps));
                                }
                            }
                        } else if matches!(name.as_str(), "Task" | "Agent") {
                            let role = b["input"]["description"]
                                .as_str()
                                .or_else(|| b["input"]["subagent_type"].as_str())
                                .unwrap_or("Task Agent")
                                .trim();
                            let brief = b["input"]["prompt"]
                                .as_str()
                                .or_else(|| b["input"]["description"].as_str())
                                .unwrap_or("");
                            ev.push(StreamEvent::SubagentUpdate(SubagentTrace {
                                id: id.clone(),
                                role: role.to_string(),
                                summary: summarize_subagent_brief(brief, role),
                                status: SubagentStatus::Running,
                            }));
                        }
                        if name != "TodoWrite" {
                            ev.push(StreamEvent::Activity(claude_tool_activity(
                                &name,
                                &b["input"],
                            )));
                        }
                        let call = CanonicalToolCall {
                            canonical_id: id.clone(),
                            vendor_id: Some(id),
                            name,
                            arguments_json: b["input"].to_string(),
                        };
                        ev.push(StreamEvent::ToolCall(call));
                    }
                    _ => {}
                }
            }
        }
        "content_block_delta" => match val["delta"]["type"].as_str().unwrap_or("") {
            "text_delta" => emit_str(&mut ev, &val["delta"]["text"], StreamEvent::TextDelta),
            "thinking_delta" => emit_str(
                &mut ev,
                &val["delta"]["thinking"],
                StreamEvent::ThinkingDelta,
            ),
            "signature_delta" => {
                emit_str(&mut ev, &val["delta"]["signature"], StreamEvent::Signature)
            }
            _ => {}
        },
        "result" => {
            if val["is_error"].as_bool() == Some(true) {
                ev.push(StreamEvent::Error(
                    val["result"].as_str().unwrap_or("claude error").into(),
                ));
            }
            push_usage(&mut ev, &val["usage"], false);
        }
        _ => {}
    }
    ev
}

fn codex_item_activity(item: &Value, finished: bool) -> Option<ActivityEvent> {
    match item["type"].as_str().unwrap_or("") {
        "command_execution" => {
            let cmd = item["command"].as_str().unwrap_or("");
            if let Some(skill) = detect_skill_name(cmd) {
                return Some(ActivityEvent {
                    kind: ActivityKind::Skill,
                    target: skill,
                    detail: "SKILL.md".to_string(),
                    finished,
                });
            }
            let detail = if finished {
                item["exit_code"]
                    .as_i64()
                    .map(|c| format!("exit {c}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            Some(ActivityEvent {
                kind: ActivityKind::Exec,
                target: shorten_target(cmd),
                detail,
                finished,
            })
        }
        "file_change" => {
            let path = item["path"]
                .as_str()
                .or_else(|| {
                    item["changes"]
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|c| c["path"].as_str())
                })
                .unwrap_or("file_change");
            Some(ActivityEvent {
                kind: ActivityKind::Write,
                target: shorten_target(path),
                detail: String::new(),
                finished,
            })
        }
        "mcp_tool_call" => {
            let server = item["server"].as_str().unwrap_or("");
            let tool = item["tool"]
                .as_str()
                .or_else(|| item["name"].as_str())
                .unwrap_or("mcp");
            let target = if server.is_empty() {
                tool.to_string()
            } else {
                format!("{server}/{tool}")
            };
            Some(ActivityEvent {
                kind: ActivityKind::Tool,
                target,
                detail: String::new(),
                finished,
            })
        }
        _ => None,
    }
}

fn codex_plan_and_subagent(ev: &mut Vec<StreamEvent>, item: &Value, finished: bool) {
    match item["type"].as_str().unwrap_or("") {
        "todo_list" => {
            if let Some(items) = item["items"].as_array() {
                let mut seen_in_progress = false;
                let steps: Vec<PlanStep> = items
                    .iter()
                    .filter_map(|it| {
                        let title = it["text"].as_str().or_else(|| it["title"].as_str())?.trim();
                        if title.is_empty() {
                            return None;
                        }
                        let done = it["completed"].as_bool().unwrap_or(false);
                        let status = if done {
                            PlanStepStatus::Done
                        } else if !seen_in_progress {
                            seen_in_progress = true;
                            PlanStepStatus::InProgress
                        } else {
                            PlanStepStatus::Pending
                        };
                        Some(PlanStep {
                            title: title.to_string(),
                            status,
                        })
                    })
                    .collect();
                if !steps.is_empty() {
                    ev.push(StreamEvent::PlanSteps(steps));
                }
            }
        }
        "subagent" | "collab_tool_call" | "agent_task" => {
            let role = item["role"]
                .as_str()
                .or_else(|| item["agent"].as_str())
                .or_else(|| item["name"].as_str())
                .unwrap_or("Codex Worker")
                .trim();
            let brief = item["prompt"]
                .as_str()
                .or_else(|| item["summary"].as_str())
                .unwrap_or("");
            let id = item["id"].as_str().unwrap_or(role).to_string();
            ev.push(StreamEvent::SubagentUpdate(SubagentTrace {
                id,
                role: role.to_string(),
                summary: summarize_subagent_brief(brief, role),
                status: if finished {
                    SubagentStatus::Done
                } else {
                    SubagentStatus::Running
                },
            }));
        }
        _ => {}
    }
}

/// Parses a single Codex CLI `--json` NDJSON line.
pub fn parse_codex_json_line(line: &str) -> Vec<StreamEvent> {
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let mut ev = Vec::new();
    if let Some(id) = first_non_empty(&val, &["thread_id", "session_id"]) {
        ev.push(StreamEvent::NativeSessionId(id.to_string()));
    }
    match val["type"].as_str().unwrap_or("") {
        "item.started" | "item.updated" => {
            let item = &val["item"];
            if item["type"].as_str() == Some("reasoning") {
                if let Some(thought) = first_non_empty(item, &["delta", "text"]) {
                    ev.push(StreamEvent::ThinkingDelta(thought.to_string()));
                }
            }
            codex_plan_and_subagent(&mut ev, item, false);
            if let Some(act) = codex_item_activity(item, false) {
                ev.push(StreamEvent::Activity(act));
            }
        }
        "item.completed" => {
            let item = &val["item"];
            codex_plan_and_subagent(&mut ev, item, true);
            match item["type"].as_str().unwrap_or("") {
                "agent_message" => emit_str(&mut ev, &item["text"], StreamEvent::TextDelta),
                "reasoning" => emit_str(&mut ev, &item["text"], StreamEvent::ThinkingDelta),
                _ => {
                    if let Some(act) = codex_item_activity(item, true) {
                        ev.push(StreamEvent::Activity(act));
                    }
                }
            }
        }
        "agent_message" => emit_str(&mut ev, &val["text"], StreamEvent::TextDelta),
        "reasoning" => emit_str(&mut ev, &val["text"], StreamEvent::ThinkingDelta),
        "reasoning.delta" | "reasoning_delta" | "response.reasoning_summary_text.delta" => {
            if let Some(thought) = first_non_empty(&val, &["delta", "text"]) {
                ev.push(StreamEvent::ThinkingDelta(thought.to_string()));
            }
        }
        "turn.completed" => push_usage(&mut ev, &val["usage"], true),
        "error" | "turn.failed" => {
            let msg = val["message"]
                .as_str()
                .or_else(|| val["error"]["message"].as_str());
            ev.push(StreamEvent::Error(msg.unwrap_or("codex error").into()));
        }
        _ => {}
    }
    ev
}

fn map_zcode_tool_kind(name: &str) -> ActivityKind {
    let low = name.to_ascii_lowercase();
    if low.contains("skill") {
        ActivityKind::Skill
    } else if low.contains("edit")
        || low.contains("write")
        || low.contains("patch")
        || low.contains("apply")
    {
        ActivityKind::Write
    } else if low.contains("bash")
        || low.contains("exec")
        || low.contains("shell")
        || low.contains("run")
        || low.contains("command")
    {
        ActivityKind::Exec
    } else if low.contains("read")
        || low.contains("view")
        || low.contains("glob")
        || low.contains("grep")
        || low.contains("search")
        || low == "ls"
        || low.starts_with("ls_")
        || low.ends_with("_ls")
    {
        ActivityKind::Read
    } else if low.contains("task") || low.contains("agent") || low.contains("subagent") {
        ActivityKind::Subagent
    } else {
        ActivityKind::Tool
    }
}

fn zcode_tool_target(p: &Value, name: &str) -> String {
    let keys = ["target", "path", "filePath", "command"];
    let input_keys = ["file_path", "command"];
    let raw = keys
        .iter()
        .find_map(|k| p[*k].as_str().filter(|s| !s.trim().is_empty()))
        .or_else(|| {
            input_keys
                .iter()
                .find_map(|k| p["input"][*k].as_str().filter(|s| !s.trim().is_empty()))
        })
        .unwrap_or(name);
    shorten_target(raw)
}

/// Parses a single ZCode CLI (`zcode --output-format stream-json`) NDJSON line.
pub fn parse_zcode_stream_line(line: &str, saw_text_delta: &mut bool) -> Vec<StreamEvent> {
    let trimmed = line.trim();
    if !trimmed.starts_with('{') {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
        return Vec::new();
    };
    let mut ev = Vec::new();
    let p = &val["payload"];
    match val["type"].as_str().unwrap_or("") {
        "model.streaming" => match p["kind"].as_str().unwrap_or("") {
            "reasoning_delta" | "thinking_delta" => {
                if let Some(thought) = first_non_empty(p, &["delta", "text"]) {
                    ev.push(StreamEvent::ThinkingDelta(thought.to_string()));
                }
            }
            "text_delta" => {
                if let Some(delta) = first_non_empty(p, &["delta", "text"]) {
                    *saw_text_delta = true;
                    ev.push(StreamEvent::TextDelta(delta.to_string()));
                }
            }
            "tool_call" | "tool_input_start" => {
                if let Some(name) = first_non_empty(p, &["name", "toolName"]) {
                    ev.push(StreamEvent::Activity(ActivityEvent {
                        kind: map_zcode_tool_kind(name),
                        target: zcode_tool_target(p, name),
                        detail: String::new(),
                        finished: false,
                    }));
                }
            }
            _ => {}
        },
        "tool.updated" => {
            let kind_str = p["kind"].as_str().unwrap_or("");
            let finished = matches!(kind_str, "result" | "error" | "completed" | "batch");
            let name = first_non_empty(p, &["toolName", "name"]).unwrap_or("tool");
            ev.push(StreamEvent::Activity(ActivityEvent {
                kind: map_zcode_tool_kind(name),
                target: zcode_tool_target(p, name),
                detail: kind_str.to_string(),
                finished,
            }));
        }
        "turn.completed" | "result" => {
            let is_err =
                val["is_error"].as_bool() == Some(true) || first_non_empty(p, &["error"]).is_some();
            if is_err {
                let msg = first_non_empty(p, &["error", "message"])
                    .or_else(|| first_non_empty(&val, &["error", "result", "message"]))
                    .unwrap_or("zcode error");
                ev.push(StreamEvent::Error(msg.to_string()));
            } else if !*saw_text_delta {
                if let Some(text) = first_non_empty(p, &["response"])
                    .or_else(|| first_non_empty(&val, &["result"]))
                    .or_else(|| first_non_empty(p, &["text"]))
                {
                    ev.push(StreamEvent::TextDelta(text.to_string()));
                }
            }
            if p["usage"].is_object() {
                push_usage(&mut ev, &p["usage"], false);
            } else {
                push_usage(&mut ev, &val["usage"], false);
            }
        }
        "turn.failed" | "error" => {
            let msg = first_non_empty(p, &["error", "message"])
                .or_else(|| first_non_empty(&val, &["error", "message"]))
                .unwrap_or("zcode error");
            ev.push(StreamEvent::Error(msg.to_string()));
        }
        "content_block_delta" => match val["delta"]["type"].as_str().unwrap_or("") {
            "thinking_delta" => {
                if let Some(thought) =
                    first_non_empty(&val["delta"], &["thinking", "text", "delta"])
                {
                    ev.push(StreamEvent::ThinkingDelta(thought.to_string()));
                }
            }
            "text_delta" => {
                if let Some(delta) = first_non_empty(&val["delta"], &["text", "delta"]) {
                    *saw_text_delta = true;
                    ev.push(StreamEvent::TextDelta(delta.to_string()));
                }
            }
            _ => {}
        },
        _ => {}
    }
    ev
}

/// Spawns a subscription CLI subprocess, feeds the prompt via arg or stdin, and streams events.
pub async fn stream_cli(
    profile: &ProviderProfile,
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
    tx: mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    stream_cli_with_session(profile, system_prefix, anchored_delta, turns, None, tx).await
}

/// Spawns a subscription CLI subprocess with optional native session continuation and transparent fallback.
pub async fn stream_cli_with_session(
    profile: &ProviderProfile,
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
    native_resume: Option<NativeCliResume<'_>>,
    tx: mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    stream_cli_with_session_and_idle(
        profile,
        system_prefix,
        anchored_delta,
        turns,
        native_resume,
        effective_idle_timeout(),
        tx,
    )
    .await
}

#[cfg(test)]
async fn stream_cli_with_idle(
    profile: &ProviderProfile,
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
    idle_timeout: Option<Duration>,
    tx: mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    stream_cli_with_session_and_idle(
        profile,
        system_prefix,
        anchored_delta,
        turns,
        None,
        idle_timeout,
        tx,
    )
    .await
}

async fn stream_cli_with_session_and_idle(
    profile: &ProviderProfile,
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
    native_resume: Option<NativeCliResume<'_>>,
    idle_timeout: Option<Duration>,
    tx: mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    let proto = profile.cli_protocol.unwrap_or(CliProtocol::PlainCli);
    if let Some(resume) = native_resume.filter(|r| {
        !r.session_id.trim().is_empty()
            && !r.delta_turns.is_empty()
            && supports_native_cli_resume(proto)
    }) {
        let delta_prompt = format_cli_prompt("", None, resume.delta_turns);
        let (resume_args, uses_prompt_arg) =
            build_native_resume_args(proto, &profile.cli_args, resume.session_id, &delta_prompt);
        let (attempt_tx, mut attempt_rx) = mpsc::channel(64);
        let attempt_fut = run_cli_attempt(
            profile,
            &delta_prompt,
            &resume_args,
            uses_prompt_arg,
            proto,
            idle_timeout,
            attempt_tx,
        );
        let forward_fut = async {
            let mut saw_any_text = false;
            let mut suppressed_early_error = false;
            let mut receiver_closed = false;
            while let Some(ev) = attempt_rx.recv().await {
                match &ev {
                    StreamEvent::TextDelta(_) | StreamEvent::ToolCall(_) => {
                        saw_any_text = true;
                    }
                    StreamEvent::Error(_) if !saw_any_text => {
                        suppressed_early_error = true;
                        continue;
                    }
                    _ => {}
                }
                if suppressed_early_error {
                    continue;
                }
                if tx.send(ev).await.is_err() {
                    receiver_closed = true;
                    break;
                }
            }
            (saw_any_text, suppressed_early_error, receiver_closed)
        };
        let (attempt_res, (saw_any_text, suppressed_early_error, receiver_closed)) =
            tokio::join!(attempt_fut, forward_fut);
        if receiver_closed {
            return Ok(());
        }
        if !saw_any_text && (attempt_res.is_err() || suppressed_early_error) {
            let full_prompt = format_cli_prompt(system_prefix, anchored_delta, turns);
            let (full_args, full_uses_prompt_arg) =
                substitute_prompt_args(&profile.cli_args, &full_prompt);
            return run_cli_attempt(
                profile,
                &full_prompt,
                &full_args,
                full_uses_prompt_arg,
                proto,
                idle_timeout,
                tx,
            )
            .await;
        }
        return attempt_res;
    }

    let prompt = format_cli_prompt(system_prefix, anchored_delta, turns);
    let (args, uses_prompt_arg) = substitute_prompt_args(&profile.cli_args, &prompt);
    run_cli_attempt(
        profile,
        &prompt,
        &args,
        uses_prompt_arg,
        proto,
        idle_timeout,
        tx,
    )
    .await
}

async fn run_cli_attempt(
    profile: &ProviderProfile,
    prompt: &str,
    args: &[String],
    uses_prompt_arg: bool,
    proto: CliProtocol,
    idle_timeout: Option<Duration>,
    tx: mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    let bin = profile
        .cli_binary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or("missing cli_binary")?;
    if is_recursive_m_agi(bin) {
        return Err("refusing recursive m-agi subprocess".into());
    }
    let exe = find_binary_in_path(bin).unwrap_or_else(|| PathBuf::from(bin));
    let mut cmd = Command::new(&exe);
    cmd.args(args)
        .kill_on_drop(true)
        .env("M_AGI_SUBPROCESS", "1")
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(if uses_prompt_arg {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("spawn {bin}: {e}"))?;
    if !uses_prompt_arg {
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(prompt.as_bytes())
                .await
                .map_err(|e| format!("stdin: {e}"))?;
            let _ = stdin.shutdown().await;
        }
    }
    let err_task = child.stderr.take().map(|err| {
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = err.take(8192).read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).trim().to_string()
        })
    });
    let stdout = child.stdout.take().ok_or("stdout missing")?;
    let mut lines = BufReader::new(stdout).lines();
    let mut saw_text_delta = false;
    let mut last_error: Option<String> = None;
    loop {
        let next_res = match idle_timeout {
            Some(idle) => tokio::time::timeout(idle, lines.next_line())
                .await
                .map_err(|_| format!("{bin} timed out after {}s idle", idle.as_secs()))?,
            None => lines.next_line().await,
        };
        let Some(line) = next_res.map_err(|e| format!("stdout: {e}"))? else {
            break;
        };
        let events = match proto {
            CliProtocol::AgyStreamJson => parse_agy_stream_line(&line, &mut saw_text_delta),
            CliProtocol::ClaudeStreamJson => parse_claude_stream_line(&line),
            CliProtocol::CodexJson => parse_codex_json_line(&line),
            CliProtocol::ZcodeStreamJson => parse_zcode_stream_line(&line, &mut saw_text_delta),
            CliProtocol::PlainCli | CliProtocol::AcpStdio => {
                vec![StreamEvent::TextDelta(format!("{line}\n"))]
            }
        };
        for ev in events {
            if let StreamEvent::Error(ref msg) = ev {
                if last_error.as_deref() == Some(msg.as_str()) {
                    continue;
                }
                last_error = Some(msg.clone());
            }
            if tx.send(ev).await.is_err() {
                return Ok(());
            }
        }
    }
    let status = child.wait().await.map_err(|e| format!("wait: {e}"))?;
    let stderr = if let Some(h) = err_task {
        h.await.unwrap_or_default()
    } else {
        String::new()
    };
    if last_error.is_some() {
        return Ok(());
    }
    if status.success() {
        let _ = tx.send(StreamEvent::Done).await;
        return Ok(());
    }
    let msg = if stderr.is_empty() {
        format!("{bin} exited {status}")
    } else {
        format!("{bin} exited {status}: {stderr}")
    };
    let _ = tx.send(StreamEvent::Error(msg.clone())).await;
    Err(msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    #[test]
    fn parses_claude_and_codex_lines() {
        let a = parse_claude_stream_line(
            r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"plan"}}"#,
        );
        let b = parse_claude_stream_line(
            r#"{"type":"result","is_error":false,"usage":{"input_tokens":12,"output_tokens":5}}"#,
        );
        let c = parse_codex_json_line(
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"done"}}"#,
        );
        let d = parse_codex_json_line(
            r#"{"type":"turn.completed","usage":{"input_tokens":9,"output_tokens":4}}"#,
        );
        assert_eq!(a[0], StreamEvent::ThinkingDelta("plan".into()));
        assert_eq!(
            b[0],
            StreamEvent::Usage {
                input_tokens: 12,
                output_tokens: 5
            }
        );
        assert_eq!(c[0], StreamEvent::TextDelta("done".into()));
        assert_eq!(
            d[0],
            StreamEvent::Usage {
                input_tokens: 9,
                output_tokens: 4
            }
        );
    }

    #[tokio::test]
    async fn streams_mock_cli_subprocess_end_to_end() {
        let mut p = AppConfig::default_with_presets()
            .provider("codex")
            .expect("codex")
            .clone();
        p.cli_binary = Some("/bin/sh".into());
        p.cli_args = vec!["-c".into(), r#"cat >/dev/null; printf '%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"ok"}}'; printf '%s\n' '{"type":"turn.completed","usage":{"input_tokens":3,"output_tokens":2}}'"#.into()];
        let turns: Vec<IrTurn> = vec![serde_json::from_str(
            r#"{"id":1,"role":"user","content":"ping","tool_calls":[],"approx_tokens":1}"#,
        )
        .expect("turn")];
        let (tx, mut rx) = mpsc::channel(16);
        stream_cli(&p, "sys", None, &turns, tx)
            .await
            .expect("mock cli");
        let mut got = Vec::new();
        while let Some(ev) = rx.recv().await {
            got.push(ev);
        }
        assert_eq!(got.len(), 3);
        assert_eq!(got[0], StreamEvent::TextDelta("ok".into()));
        assert_eq!(got[2], StreamEvent::Done);
    }

    #[test]
    fn parses_agy_stream_lines_without_duplication_and_with_fallback() {
        let mut saw_delta = false;
        assert!(parse_agy_stream_line("Launching Antigravity...", &mut saw_delta).is_empty());
        let tool = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"tool","state":"ACTIVE","tool_name":"read_file"}}"#,
            &mut saw_delta,
        );
        assert_eq!(
            tool,
            [StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Read,
                target: "read_file".into(),
                detail: String::new(),
                finished: false,
            })]
        );
        let skill_ev = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"tool","state":"ACTIVE","tool_name":"read_file","tool_info":{"parameters":{"Path":".agents/skills/m-agi/SKILL.md"}}}}"#,
            &mut saw_delta,
        );
        assert_eq!(
            skill_ev,
            [StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Skill,
                target: "m-agi".into(),
                detail: "SKILL.md".into(),
                finished: false,
            })]
        );
        let read_done = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"tool","state":"DONE","tool_name":"read_file","tool_info":{"parameters":{"Path":"src/lib.rs"},"duration_seconds":0.2}}}"#,
            &mut saw_delta,
        );
        assert_eq!(
            read_done,
            [StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Read,
                target: "src/lib.rs".into(),
                detail: "0.2s".into(),
                finished: true,
            })]
        );
        let delta = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"OK"}}"#,
            &mut saw_delta,
        );
        assert!(saw_delta && delta == [StreamEvent::TextDelta("OK".into())]);
        let res_no_dup = parse_agy_stream_line(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"OK","usage":{"input_tokens":10,"output_tokens":2}}}"#,
            &mut saw_delta,
        );
        assert_eq!(
            res_no_dup,
            [StreamEvent::Usage {
                input_tokens: 10,
                output_tokens: 2
            }]
        );

        let mut saw_none = false;
        let res_fallback = parse_agy_stream_line(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"Fallback OK"}}"#,
            &mut saw_none,
        );
        assert_eq!(res_fallback, [StreamEvent::TextDelta("Fallback OK".into())]);

        let res_err = parse_agy_stream_line(
            r#"{"event":"result","result":{"status":"ERROR","error":"quota exceeded"}}"#,
            &mut saw_none,
        );
        assert_eq!(res_err, [StreamEvent::Error("quota exceeded".into())]);
    }

    #[test]
    fn parses_claude_api_error_message() {
        let ev = parse_claude_stream_line(
            r#"{"type":"assistant","error":"authentication_failed","is_api_error_message":true,"message":{"content":[{"type":"text","text":"Failed to authenticate"}]}}"#,
        );
        assert_eq!(ev, [StreamEvent::Error("Failed to authenticate".into())]);
    }

    #[tokio::test]
    async fn format_cli_prompt_and_arg_substitution_without_stdin_hang() {
        let turn: IrTurn = serde_json::from_str(
            r#"{"id":1,"role":"user","content":"Reply OK","tool_calls":[],"approx_tokens":2}"#,
        )
        .expect("turn");
        assert_eq!(
            format_cli_prompt(&"x".repeat(2500), None, std::slice::from_ref(&turn)),
            "Reply OK"
        );
        assert!(
            format_cli_prompt("MAGI role", None, std::slice::from_ref(&turn))
                .contains("[SYSTEM]\nMAGI role")
        );

        let mut p = AppConfig::default_with_presets()
            .provider("agy")
            .expect("agy")
            .clone();
        p.cli_protocol = Some(CliProtocol::PlainCli);
        p.cli_binary = Some("/bin/sh".into());
        p.cli_args = vec![
            "-c".into(),
            r#"printf '%s\n' "$1"; cat"#.into(),
            "sh".into(),
            "prompt={prompt}".into(),
        ];
        let (tx, mut rx) = mpsc::channel(16);
        stream_cli(&p, &"y".repeat(3000), None, &[turn], tx)
            .await
            .expect("prompt arg cli");
        let mut got = Vec::new();
        while let Some(ev) = rx.recv().await {
            got.push(ev);
        }
        assert_eq!(
            got,
            [
                StreamEvent::TextDelta("prompt=Reply OK\n".into()),
                StreamEvent::Done
            ]
        );
    }

    #[test]
    fn parses_claude_and_codex_activity_events() {
        let claude_skill = parse_claude_stream_line(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"tu_1","name":"Skill","input":{"skill":"develop"}}]}}"#,
        );
        assert!(matches!(
            &claude_skill[0],
            StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Skill,
                target,
                finished: false,
                ..
            }) if target == "develop"
        ));
        assert!(matches!(&claude_skill[1], StreamEvent::ToolCall(_)));

        let codex_started = parse_codex_json_line(
            r#"{"type":"item.started","item":{"type":"command_execution","command":"cat .agents/skills/debug/SKILL.md"}}"#,
        );
        assert_eq!(
            codex_started,
            [StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Skill,
                target: "debug".into(),
                detail: "SKILL.md".into(),
                finished: false,
            })]
        );
        let codex_done = parse_codex_json_line(
            r#"{"type":"item.completed","item":{"type":"file_change","path":"src/main.rs"}}"#,
        );
        assert_eq!(
            codex_done,
            [StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Write,
                target: "src/main.rs".into(),
                detail: String::new(),
                finished: true,
            })]
        );
    }

    #[test]
    fn parses_plan_steps_and_subagents_across_agy_claude_and_codex() {
        let mut saw = false;
        let agy_steps = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"tool","state":"DONE","tool_name":"update_steps","tool_info":{"parameters":{"steps":[{"title":"Redesign HARNESS","status":"in_progress"},{"title":"Verify checks","status":"pending"}]}}}}"#,
            &mut saw,
        );
        assert_eq!(
            agy_steps,
            [StreamEvent::PlanSteps(vec![
                PlanStep {
                    title: "Redesign HARNESS".into(),
                    status: PlanStepStatus::InProgress,
                },
                PlanStep {
                    title: "Verify checks".into(),
                    status: PlanStepStatus::Pending,
                },
            ])]
        );

        let agy_sub = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_id":"s1","step_type":"tool","state":"ACTIVE","tool_name":"invoke_subagent","tool_info":{"parameters":{"Role":"Harness Scout","Prompt":"Inspect forge_view.rs and map 3 sections."}}}}"#,
            &mut saw,
        );
        assert!(matches!(
            &agy_sub[0],
            StreamEvent::SubagentUpdate(SubagentTrace {
                role,
                summary,
                status: SubagentStatus::Running,
                ..
            }) if role == "Harness Scout" && summary.contains("Inspect forge_view.rs")
        ));

        let claude_todo = parse_claude_stream_line(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"TodoWrite","input":{"todos":[{"content":"Step A","status":"completed"},{"content":"Step B","status":"in_progress"}]}}]}}"#,
        );
        assert!(matches!(
            &claude_todo[0],
            StreamEvent::PlanSteps(steps)
                if steps.len() == 2
                    && steps[0].status == PlanStepStatus::Done
                    && steps[1].status == PlanStepStatus::InProgress
        ));

        let codex_todo = parse_codex_json_line(
            r#"{"type":"item.updated","item":{"type":"todo_list","items":[{"text":"Build UI","completed":false},{"text":"Run tests","completed":false}]}}"#,
        );
        assert!(matches!(
            &codex_todo[0],
            StreamEvent::PlanSteps(steps)
                if steps.len() == 2
                    && steps[0].status == PlanStepStatus::InProgress
                    && steps[1].status == PlanStepStatus::Pending
        ));
    }

    #[tokio::test]
    async fn idle_timeout_resets_per_line_and_aborts_silent_hang() {
        let idle = Some(Duration::from_secs(1));
        let turns: Vec<IrTurn> = vec![serde_json::from_str(
            r#"{"id":1,"role":"user","content":"ping","tool_calls":[],"approx_tokens":1}"#,
        )
        .expect("turn")];

        let mut p = AppConfig::default_with_presets()
            .provider("codex")
            .expect("codex")
            .clone();
        p.cli_protocol = Some(CliProtocol::PlainCli);
        p.cli_binary = Some("/bin/sh".into());
        p.cli_args = vec![
            "-c".into(),
            "cat >/dev/null; sleep 0.6; printf 'one\\n'; sleep 0.6; printf 'two\\n'; sleep 0.6; printf 'three\\n'"
                .into(),
        ];

        let (tx, mut rx) = mpsc::channel(16);
        stream_cli_with_idle(&p, "sys", None, &turns, idle, tx)
            .await
            .expect("periodic output should reset per-line idle timeout");
        let mut got = Vec::new();
        while let Some(ev) = rx.recv().await {
            got.push(ev);
        }
        assert_eq!(
            got,
            [
                StreamEvent::TextDelta("one\n".into()),
                StreamEvent::TextDelta("two\n".into()),
                StreamEvent::TextDelta("three\n".into()),
                StreamEvent::Done,
            ]
        );

        p.cli_args = vec!["-c".into(), "cat >/dev/null; sleep 2".into()];
        let (tx2, _rx2) = mpsc::channel(16);
        let err = stream_cli_with_idle(&p, "sys", None, &turns, idle, tx2)
            .await
            .expect_err("silent subprocess should abort on idle timeout");
        assert!(
            err.contains("timed out after 1s idle"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn parses_zcode_stream_lines_thinking_text_tools_and_errors() {
        let mut saw = false;
        assert!(parse_zcode_stream_line("Starting zcode...", &mut saw).is_empty());

        let thinking = parse_zcode_stream_line(
            r#"{"type":"model.streaming","payload":{"kind":"reasoning_delta","delta":"check "}}"#,
            &mut saw,
        );
        assert_eq!(thinking, [StreamEvent::ThinkingDelta("check ".into())]);
        assert!(!saw);

        let text = parse_zcode_stream_line(
            r#"{"type":"model.streaming","payload":{"kind":"text_delta","delta":"OK"}}"#,
            &mut saw,
        );
        assert_eq!(text, [StreamEvent::TextDelta("OK".into())]);
        assert!(saw);

        let tool_started = parse_zcode_stream_line(
            r#"{"type":"tool.updated","payload":{"kind":"started","toolName":"read_file","target":"src/main.rs"}}"#,
            &mut saw,
        );
        assert_eq!(
            tool_started,
            [StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Read,
                target: "src/main.rs".into(),
                detail: "started".into(),
                finished: false,
            })]
        );

        let tool_result = parse_zcode_stream_line(
            r#"{"type":"tool.updated","payload":{"kind":"result","toolName":"edit_file","path":"src/lib.rs"}}"#,
            &mut saw,
        );
        assert_eq!(
            tool_result,
            [StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Write,
                target: "src/lib.rs".into(),
                detail: "result".into(),
                finished: true,
            })]
        );

        let completed_no_dup = parse_zcode_stream_line(
            r#"{"type":"turn.completed","payload":{"response":"OK","usage":{"input_tokens":5,"output_tokens":2}}}"#,
            &mut saw,
        );
        assert_eq!(
            completed_no_dup,
            [StreamEvent::Usage {
                input_tokens: 5,
                output_tokens: 2,
            }]
        );

        let mut saw_none = false;
        let completed_fallback = parse_zcode_stream_line(
            r#"{"type":"turn.completed","payload":{"response":"Fallback"}}"#,
            &mut saw_none,
        );
        assert_eq!(
            completed_fallback,
            [StreamEvent::TextDelta("Fallback".into())]
        );

        let failed = parse_zcode_stream_line(
            r#"{"type":"turn.failed","payload":{"error":"rate limit"}}"#,
            &mut saw_none,
        );
        assert_eq!(failed, [StreamEvent::Error("rate limit".into())]);
    }

    #[test]
    fn parses_agy_and_codex_live_thinking_events() {
        let mut saw = false;
        let agy_thought = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"thought","thought_delta":"plan "}}"#,
            &mut saw,
        );
        let agy_thinking = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"thinking","thinking":"step 2"}}"#,
            &mut saw,
        );
        let agy_inline = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"agent_response","thought_delta":"pre ","text_delta":"ans"}}"#,
            &mut saw,
        );
        assert_eq!(agy_thought, [StreamEvent::ThinkingDelta("plan ".into())]);
        assert_eq!(agy_thinking, [StreamEvent::ThinkingDelta("step 2".into())]);
        assert_eq!(
            agy_inline,
            [
                StreamEvent::ThinkingDelta("pre ".into()),
                StreamEvent::TextDelta("ans".into()),
            ]
        );
        assert!(saw);

        let codex_delta =
            parse_codex_json_line(r#"{"type":"reasoning.delta","delta":"pondering "}"#);
        let codex_item = parse_codex_json_line(
            r#"{"type":"item.updated","item":{"type":"reasoning","text":"more thought"}}"#,
        );
        assert_eq!(
            codex_delta,
            [StreamEvent::ThinkingDelta("pondering ".into())]
        );
        assert_eq!(
            codex_item,
            [StreamEvent::ThinkingDelta("more thought".into())]
        );

        let mut saw_planner = false;
        let planner = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"planner_thought","text":"analyzing plan"}}"#,
            &mut saw_planner,
        );
        assert_eq!(
            planner,
            [StreamEvent::ThinkingDelta("analyzing plan".into())]
        );
        assert!(!saw_planner);

        let agent_reasoning = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"agent_response","reasoning":"quietly","text_delta":"hi"}}"#,
            &mut saw_planner,
        );
        assert_eq!(
            agent_reasoning,
            [
                StreamEvent::ThinkingDelta("quietly".into()),
                StreamEvent::TextDelta("hi".into()),
            ]
        );
        assert!(saw_planner);

        let mut saw_res = false;
        let res_thought = parse_agy_stream_line(
            r#"{"event":"result","result":{"status":"SUCCESS","thought":"summary thought","response":"done"}}"#,
            &mut saw_res,
        );
        assert_eq!(
            res_thought,
            [
                StreamEvent::ThinkingDelta("summary thought".into()),
                StreamEvent::TextDelta("done".into()),
            ]
        );
    }

    #[test]
    fn parses_agy_thinking_token_counts_on_step_update_and_result() {
        let mut saw = false;
        let step = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"\n","usage":{"input_tokens":15555,"output_tokens":108,"thinking_tokens":104}}}"#,
            &mut saw,
        );
        assert!(saw);
        assert_eq!(
            step,
            [
                StreamEvent::TextDelta("\n".into()),
                StreamEvent::ThinkingTokens(104),
            ]
        );

        let res = parse_agy_stream_line(
            r#"{"event":"result","result":{"status":"SUCCESS","response":"ok","usage":{"input_tokens":20,"output_tokens":5,"thought_tokens":17}}}"#,
            &mut saw,
        );
        assert_eq!(
            res,
            [
                StreamEvent::Usage {
                    input_tokens: 20,
                    output_tokens: 5,
                },
                StreamEvent::ThinkingTokens(17),
            ]
        );

        let zero = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"a","usage":{"thoughtTokens":0}}}"#,
            &mut saw,
        );
        assert_eq!(zero, [StreamEvent::TextDelta("a".into())]);
    }

    #[test]
    fn parses_native_session_ids_from_agy_claude_and_codex_streams() {
        let mut saw = false;
        let agy_top = parse_agy_stream_line(
            r#"{"event":"step_update","conversation_id":"agy_conv_1","step_update":{"step_type":"agent_response","text_delta":"hi"}}"#,
            &mut saw,
        );
        assert_eq!(
            agy_top,
            [
                StreamEvent::NativeSessionId("agy_conv_1".into()),
                StreamEvent::TextDelta("hi".into()),
            ]
        );

        let agy_step = parse_agy_stream_line(
            r#"{"event":"step_update","step_update":{"session_id":"agy_step_2","step_type":"thought","thought_delta":"t"}}"#,
            &mut saw,
        );
        assert_eq!(
            agy_step,
            [
                StreamEvent::NativeSessionId("agy_step_2".into()),
                StreamEvent::ThinkingDelta("t".into()),
            ]
        );

        let agy_res = parse_agy_stream_line(
            r#"{"event":"result","result":{"conversation_id":"agy_res_3","status":"SUCCESS","response":"hi"}}"#,
            &mut saw,
        );
        assert_eq!(agy_res, [StreamEvent::NativeSessionId("agy_res_3".into())]);

        let claude_init = parse_claude_stream_line(
            r#"{"type":"system","subtype":"init","session_id":"claude_sess_9"}"#,
        );
        assert_eq!(
            claude_init,
            [StreamEvent::NativeSessionId("claude_sess_9".into())]
        );

        let codex_started =
            parse_codex_json_line(r#"{"type":"thread.started","thread_id":"codex_thread_42"}"#);
        assert_eq!(
            codex_started,
            [StreamEvent::NativeSessionId("codex_thread_42".into())]
        );

        let codex_empty = parse_codex_json_line(
            r#"{"type":"thread.started","thread_id":"","session_id":"codex_sess_7"}"#,
        );
        assert_eq!(
            codex_empty,
            [StreamEvent::NativeSessionId("codex_sess_7".into())]
        );
    }

    #[test]
    fn build_native_resume_args_injects_flags_for_agy_claude_and_codex() {
        assert!(supports_native_cli_resume(CliProtocol::AgyStreamJson));
        assert!(supports_native_cli_resume(CliProtocol::ClaudeStreamJson));
        assert!(supports_native_cli_resume(CliProtocol::CodexJson));
        assert!(!supports_native_cli_resume(CliProtocol::ZcodeStreamJson));
        assert!(!supports_native_cli_resume(CliProtocol::AcpStdio));
        assert!(!supports_native_cli_resume(CliProtocol::PlainCli));

        let agy_base = vec![
            "--output-format".to_string(),
            "stream-json".to_string(),
            "-p={prompt}".to_string(),
        ];
        let (agy_args, agy_uses_arg) =
            build_native_resume_args(CliProtocol::AgyStreamJson, &agy_base, "conv_1", "hello");
        assert!(agy_uses_arg);
        assert_eq!(
            agy_args,
            vec![
                "--conversation",
                "conv_1",
                "--output-format",
                "stream-json",
                "-p=hello",
            ]
        );

        let claude_base = vec![
            "-p".to_string(),
            "--verbose".to_string(),
            "--output-format".to_string(),
            "stream-json".to_string(),
        ];
        let (claude_args, claude_uses_arg) =
            build_native_resume_args(CliProtocol::ClaudeStreamJson, &claude_base, "cl_1", "delta");
        assert!(!claude_uses_arg);
        assert_eq!(
            claude_args,
            vec![
                "--resume",
                "cl_1",
                "-p",
                "--verbose",
                "--output-format",
                "stream-json",
            ]
        );

        let codex_base = vec![
            "exec".to_string(),
            "-m".to_string(),
            "o3".to_string(),
            "--json".to_string(),
            "-".to_string(),
        ];
        let (codex_args, codex_uses_arg) =
            build_native_resume_args(CliProtocol::CodexJson, &codex_base, "th_1", "delta");
        assert!(!codex_uses_arg);
        assert_eq!(
            codex_args,
            vec!["exec", "resume", "th_1", "-m", "o3", "--json", "-"]
        );

        let codex_already = vec![
            "exec".to_string(),
            "resume".to_string(),
            "existing".to_string(),
            "--json".to_string(),
            "-".to_string(),
        ];
        let (codex_kept, _) =
            build_native_resume_args(CliProtocol::CodexJson, &codex_already, "th_1", "delta");
        assert_eq!(codex_kept, codex_already);
    }

    #[tokio::test]
    async fn stream_cli_with_session_retries_full_prompt_when_native_resume_fails() {
        struct TempScriptGuard(PathBuf);
        impl Drop for TempScriptGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        let unique = format!(
            "m_agi_test_resume_fallback_{}_{}.sh",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let script_path = std::env::temp_dir().join(unique);
        let script_body = concat!(
            "#!/bin/sh\n",
            "for arg in \"$@\"; do\n",
            "  if [ \"$arg\" = \"--resume\" ]; then\n",
            "    echo \"resume expired\" >&2\n",
            "    exit 1\n",
            "  fi\n",
            "done\n",
            "cat >/dev/null\n",
            "printf '%s\\n' '{\"type\":\"assistant\",\"session_id\":\"cl_fresh\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"fallback ok\"}]}}'\n",
            "printf '%s\\n' '{\"type\":\"result\",\"is_error\":false,\"session_id\":\"cl_fresh\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}'\n",
        );
        std::fs::write(&script_path, script_body).expect("write test script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script_path)
                .expect("metadata")
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script_path, perms).expect("chmod");
        }
        let _guard = TempScriptGuard(script_path.clone());

        let mut p = AppConfig::default_with_presets()
            .provider("claude")
            .expect("claude")
            .clone();
        p.cli_binary = Some(script_path.to_string_lossy().into_owned());
        p.cli_args = vec![
            "-p".into(),
            "--verbose".into(),
            "--output-format".into(),
            "stream-json".into(),
        ];

        let turns: Vec<IrTurn> = vec![
            serde_json::from_str(
                r#"{"id":1,"role":"user","content":"first","tool_calls":[],"approx_tokens":1}"#,
            )
            .expect("t1"),
            serde_json::from_str(
                r#"{"id":2,"role":"user","content":"second","tool_calls":[],"approx_tokens":1}"#,
            )
            .expect("t2"),
        ];
        let resume = NativeCliResume {
            session_id: "stale_sid",
            delta_turns: &turns[1..],
        };
        let (tx, mut rx) = mpsc::channel(16);
        stream_cli_with_session(&p, "sys", None, &turns, Some(resume), tx)
            .await
            .expect("fallback should succeed");

        let mut got = Vec::new();
        while let Some(ev) = rx.recv().await {
            got.push(ev);
        }
        assert!(
            !got.iter().any(|e| matches!(e, StreamEvent::Error(_))),
            "resume error must not leak to tx: {got:?}"
        );
        assert!(got.contains(&StreamEvent::NativeSessionId("cl_fresh".into())));
        assert!(got.contains(&StreamEvent::TextDelta("fallback ok".into())));
        assert_eq!(got.last(), Some(&StreamEvent::Done));
    }
}

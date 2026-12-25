//! Agent Client Protocol (ACP) JSON-RPC 2.0 over stdio transport adapter.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;

use crate::config::ProviderProfile;
use crate::provider::cli_sub::format_cli_prompt;
use crate::provider::{effective_idle_timeout, find_binary_in_path};
use crate::tools::is_dangerous_shell_command;
use crate::tui::progress::summarize_subagent_brief;
use crate::{
    detect_skill_name, ActivityEvent, ActivityKind, CanonicalToolCall, IrTurn, PlanStep,
    PlanStepStatus, StreamEvent, SubagentStatus, SubagentTrace,
};

const ACP_HANDSHAKE_SECS: u64 = 30;

/// Parsed outcome of a single incoming ACP JSON-RPC 2.0 line.
#[derive(Debug, Clone, PartialEq)]
pub enum AcpMessage {
    Events(Vec<StreamEvent>),
    PermissionRequest(Value, String),
    Response(u64, Value, Option<String>),
    Ignore,
}

fn is_recursive_m_agi(bin: &str) -> bool {
    std::env::var("M_AGI_SUBPROCESS").as_deref() == Ok("1")
        && Path::new(bin).file_name().and_then(|n| n.to_str()) == Some("m-agi")
}

/// Parses one JSON-RPC line emitted by an ACP stdio server (`opencode acp`, `hermes`, `gemini --acp`).
pub fn parse_acp_message(line: &str) -> AcpMessage {
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return AcpMessage::Ignore;
    };
    if let Some(method) = val["method"].as_str() {
        return match method {
            "session/update" => {
                let mut ev = parse_update(&val["params"]["update"]);
                if !ev
                    .iter()
                    .any(|e| matches!(e, StreamEvent::ThinkingTokens(_)))
                {
                    if let Some(tok) = extract_thinking_tokens(&val["params"]) {
                        ev.push(tok);
                    }
                }
                AcpMessage::Events(ev)
            }
            "session/request_permission" => {
                let tc = &val["params"]["toolCall"];
                let t = tc["title"].as_str().unwrap_or("");
                let k = tc["kind"].as_str().unwrap_or("");
                let detail = format!("{t} {k} {}", tc["rawInput"]);
                AcpMessage::PermissionRequest(val["id"].clone(), detail)
            }
            _ => AcpMessage::Ignore,
        };
    }
    if let Some(id) = val["id"].as_u64() {
        let err = val["error"]["message"]
            .as_str()
            .or_else(|| (!val["error"].is_null()).then_some("ACP error"))
            .map(String::from);
        return AcpMessage::Response(id, val["result"].clone(), err);
    }
    AcpMessage::Ignore
}

fn extract_thinking_tokens(v: &Value) -> Option<StreamEvent> {
    for container in [&v["usage"], &v["turnUsage"]] {
        if let Some(n) = [
            "thoughtTokens",
            "thinking_tokens",
            "thought_tokens",
            "thoughtsTokenCount",
        ]
        .iter()
        .find_map(|k| container[*k].as_u64())
        .filter(|&n| n > 0)
        {
            return Some(StreamEvent::ThinkingTokens(n as usize));
        }
    }
    None
}

fn pick<'a>(v: &'a Value, a: &str, b: &str) -> Option<&'a str> {
    v[a].as_str().or_else(|| v[b].as_str())
}

fn parse_update(u: &Value) -> Vec<StreamEvent> {
    let kind = pick(u, "sessionUpdate", "type").unwrap_or("");
    let text = u["content"]["text"]
        .as_str()
        .or_else(|| u["text"].as_str())
        .filter(|s| !s.is_empty());
    let mut events = match kind {
        "agent_message_chunk" => text
            .map(|t| vec![StreamEvent::TextDelta(t.into())])
            .unwrap_or_default(),
        "agent_thought_chunk" | "thought_chunk" | "reasoning_chunk" => text
            .or_else(|| u["delta"].as_str().filter(|s| !s.is_empty()))
            .map(|t| vec![StreamEvent::ThinkingDelta(t.into())])
            .unwrap_or_default(),
        "plan" => {
            let entries = u["entries"].as_array().or_else(|| u["steps"].as_array());
            let steps: Vec<PlanStep> = entries
                .into_iter()
                .flatten()
                .filter_map(|e| {
                    let title = pick(e, "content", "title")?.trim();
                    if title.is_empty() {
                        return None;
                    }
                    let status = match e["status"].as_str().unwrap_or("pending") {
                        "completed" | "done" | "skipped" => PlanStepStatus::Done,
                        "in_progress" | "active" => PlanStepStatus::InProgress,
                        _ => PlanStepStatus::Pending,
                    };
                    Some(PlanStep {
                        title: title.to_string(),
                        status,
                    })
                })
                .collect();
            if steps.is_empty() {
                Vec::new()
            } else {
                vec![StreamEvent::PlanSteps(steps)]
            }
        }
        "tool_call" => {
            let id = pick(u, "toolCallId", "id")
                .unwrap_or("acp_call_0")
                .to_string();
            let name = pick(u, "title", "name").unwrap_or("tool").to_string();
            let args = if !u["rawInput"].is_null() {
                &u["rawInput"]
            } else {
                &u["arguments"]
            };
            let args_json = args.to_string();
            let mut out = Vec::new();
            let low = name.to_ascii_lowercase();
            if low == "task" || low.contains("subagent") {
                let role = args["description"]
                    .as_str()
                    .or_else(|| args["role"].as_str())
                    .or_else(|| args["subagent_type"].as_str())
                    .unwrap_or(&name);
                let brief = args["prompt"]
                    .as_str()
                    .or_else(|| args["description"].as_str())
                    .unwrap_or("");
                out.push(StreamEvent::SubagentUpdate(SubagentTrace {
                    id: id.clone(),
                    role: role.to_string(),
                    summary: summarize_subagent_brief(brief, role),
                    status: SubagentStatus::Running,
                }));
            }
            let act = if let Some(skill) =
                detect_skill_name(&name).or_else(|| detect_skill_name(&args_json))
            {
                ActivityEvent {
                    kind: ActivityKind::Skill,
                    target: skill,
                    detail: "SKILL.md".to_string(),
                    finished: false,
                }
            } else {
                ActivityEvent {
                    kind: ActivityKind::Tool,
                    target: name.clone(),
                    detail: String::new(),
                    finished: false,
                }
            };
            out.push(StreamEvent::Activity(act));
            out.push(StreamEvent::ToolCall(CanonicalToolCall {
                canonical_id: id.clone(),
                vendor_id: Some(id),
                name,
                arguments_json: args_json,
            }));
            out
        }
        "tool_call_update" => {
            let title = pick(u, "title", "name").unwrap_or("tool");
            let status = u["status"].as_str().unwrap_or("");
            let finished = matches!(status, "completed" | "failed" | "done");
            let raw = if !u["rawInput"].is_null() {
                u["rawInput"].to_string()
            } else {
                u["content"].to_string()
            };
            let act =
                if let Some(skill) = detect_skill_name(title).or_else(|| detect_skill_name(&raw)) {
                    ActivityEvent {
                        kind: ActivityKind::Skill,
                        target: skill,
                        detail: "SKILL.md".to_string(),
                        finished,
                    }
                } else {
                    ActivityEvent {
                        kind: ActivityKind::Tool,
                        target: title.to_string(),
                        detail: status.to_string(),
                        finished,
                    }
                };
            vec![StreamEvent::Activity(act)]
        }
        _ => Vec::new(),
    };
    if let Some(tok) = extract_thinking_tokens(u) {
        events.push(tok);
    }
    events
}

async fn send_rpc(stdin: &mut ChildStdin, payload: &Value) -> Result<(), String> {
    stdin
        .write_all(format!("{payload}\n").as_bytes())
        .await
        .map_err(|e| format!("ACP write: {e}"))?;
    stdin.flush().await.map_err(|e| format!("ACP flush: {e}"))
}

async fn wait_resp(
    lines: &mut tokio::io::Lines<BufReader<ChildStdout>>,
    expected_id: u64,
) -> Result<Value, String> {
    while let Some(line) = lines
        .next_line()
        .await
        .map_err(|e| format!("ACP read: {e}"))?
    {
        if let AcpMessage::Response(id, result, error) = parse_acp_message(&line) {
            if id == expected_id {
                return error.map_or(Ok(result), Err);
            }
        }
    }
    Err(format!("ACP closed before id={expected_id}"))
}

/// Runs the ACP `initialize` -> `session/new` -> `session/prompt` flow over stdio.
pub async fn stream_acp(
    profile: &ProviderProfile,
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
    tx: mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    let bin = profile.cli_binary.as_deref().map(str::trim).unwrap_or("");
    if bin.is_empty() {
        return Err("missing cli_binary".into());
    }
    if is_recursive_m_agi(bin) {
        return Err("refusing recursive m-agi ACP".into());
    }
    let exe = find_binary_in_path(bin).unwrap_or_else(|| PathBuf::from(bin));
    let prompt = format_cli_prompt(system_prefix, anchored_delta, turns);
    let mut cmd = Command::new(&exe);
    cmd.args(&profile.cli_args)
        .kill_on_drop(true)
        .env("M_AGI_SUBPROCESS", "1")
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT");
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn {bin}: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("ACP stdin missing")?;
    let mut lines = BufReader::new(child.stdout.take().ok_or("ACP stdout missing")?).lines();
    let runner = async {
        let hs = Duration::from_secs(ACP_HANDSHAKE_SECS);
        send_rpc(&mut stdin, &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{}}})).await?;
        tokio::time::timeout(hs, wait_resp(&mut lines, 1))
            .await
            .map_err(|_| format!("ACP {bin} handshake timed out"))??;
        send_rpc(&mut stdin, &json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":".","mcpServers":[]}})).await?;
        let sid = tokio::time::timeout(hs, wait_resp(&mut lines, 2))
            .await
            .map_err(|_| format!("ACP {bin} session/new timed out"))??["sessionId"]
            .as_str()
            .unwrap_or("default")
            .to_string();
        send_rpc(&mut stdin, &json!({"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":sid,"prompt":[{"type":"text","text":prompt}]}})).await?;
        loop {
            let next_res = match effective_idle_timeout() {
                Some(idle) => tokio::time::timeout(idle, lines.next_line())
                    .await
                    .map_err(|_| format!("ACP {bin} timed out after {}s idle", idle.as_secs()))?,
                None => lines.next_line().await,
            };
            let Some(line) = next_res.map_err(|e| format!("ACP stdout: {e}"))? else {
                break;
            };
            match parse_acp_message(&line) {
                AcpMessage::Events(evts) => {
                    for ev in evts {
                        if tx.send(ev).await.is_err() {
                            return Ok(());
                        }
                    }
                }
                AcpMessage::PermissionRequest(id, detail) => {
                    let out = if is_dangerous_shell_command(&detail) {
                        json!({"outcome":"cancelled"})
                    } else {
                        json!({"outcome":"selected","optionId":"allow_once"})
                    };
                    let msg = json!({"jsonrpc":"2.0","id":id,"result":{"outcome":out}});
                    send_rpc(&mut stdin, &msg).await?;
                }
                AcpMessage::Response(3, result, error) => {
                    if let Some(err) = error {
                        let _ = tx.send(StreamEvent::Error(err.clone())).await;
                        return Err(err);
                    }
                    if let Some(tok) = extract_thinking_tokens(&result) {
                        let _ = tx.send(tok).await;
                    }
                    let _ = tx.send(StreamEvent::Done).await;
                    return Ok(());
                }
                AcpMessage::Response(..) | AcpMessage::Ignore => {}
            }
        }
        let _ = tx.send(StreamEvent::Done).await;
        Ok(())
    };
    let res = runner.await;
    drop(stdin);
    let _ = child.kill().await;
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;

    #[test]
    fn parses_acp_updates_and_permissions() {
        let m = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}}}}"#;
        let t = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"think"}}}}"#;
        let p = r#"{"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{"toolCall":{"title":"shell","rawInput":{"command":"rm -rf /"}}}}"#;
        assert_eq!(
            parse_acp_message(m),
            AcpMessage::Events(vec![StreamEvent::TextDelta("hello".into())])
        );
        assert_eq!(
            parse_acp_message(t),
            AcpMessage::Events(vec![StreamEvent::ThinkingDelta("think".into())])
        );
        let tc_chunk = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"thought_chunk","delta":"t2"}}}"#;
        let rc_chunk = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"reasoning_chunk","text":"r1"}}}"#;
        assert_eq!(
            parse_acp_message(tc_chunk),
            AcpMessage::Events(vec![StreamEvent::ThinkingDelta("t2".into())])
        );
        assert_eq!(
            parse_acp_message(rc_chunk),
            AcpMessage::Events(vec![StreamEvent::ThinkingDelta("r1".into())])
        );
        assert!(
            matches!(parse_acp_message(p), AcpMessage::PermissionRequest(id, detail) if id == json!(9) && is_dangerous_shell_command(&detail))
        );
        let tc = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"c1","title":"read_file","rawInput":{"path":".agents/skills/tdd/SKILL.md"}}}}"#;
        let tcu = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call_update","title":"run_command","status":"completed"}}}"#;
        assert!(matches!(
            parse_acp_message(tc),
            AcpMessage::Events(ref ev) if ev.len() == 2 && matches!(&ev[0], StreamEvent::Activity(a) if a.kind == ActivityKind::Skill && a.target == "tdd" && !a.finished)
        ));
        assert_eq!(
            parse_acp_message(tcu),
            AcpMessage::Events(vec![StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Tool,
                target: "run_command".into(),
                detail: "completed".into(),
                finished: true,
            })])
        );
    }

    #[tokio::test]
    async fn acp_handshake_and_streaming_mock() {
        let script = "import json,sys\nfor raw in sys.stdin:\n r=json.loads(raw);m=r.get('method')\n if m=='initialize':print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'protocolVersion':1}}),flush=True)\n elif m=='session/new':print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'sessionId':'s42'}}),flush=True)\n elif m=='session/prompt':\n  print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'update':{'sessionUpdate':'agent_thought_chunk','content':{'type':'text','text':'t1'}}}}),flush=True)\n  print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'ans'}}}}),flush=True)\n  print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'stopReason':'end_turn'}}),flush=True);break";
        let mut p = AppConfig::default_with_presets()
            .provider("opencode")
            .expect("opencode")
            .clone();
        p.cli_binary = Some("python3".into());
        p.cli_args = vec!["-u".into(), "-c".into(), script.into()];
        let t: IrTurn = serde_json::from_str(
            r#"{"id":1,"role":"user","content":"hi","tool_calls":[],"approx_tokens":1}"#,
        )
        .expect("t");
        let (tx, mut rx) = mpsc::channel(16);
        stream_acp(&p, "sys", None, &[t], tx)
            .await
            .expect("mock acp");
        let mut got = Vec::new();
        while let Some(ev) = rx.recv().await {
            got.push(ev);
        }
        let exp = [
            StreamEvent::ThinkingDelta("t1".into()),
            StreamEvent::TextDelta("ans".into()),
            StreamEvent::Done,
        ];
        assert_eq!(got, exp);
    }

    #[test]
    fn parses_acp_thinking_token_counts() {
        let u1 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"ok"},"usage":{"thoughtTokens":51}}}}"#;
        assert_eq!(
            parse_acp_message(u1),
            AcpMessage::Events(vec![
                StreamEvent::TextDelta("ok".into()),
                StreamEvent::ThinkingTokens(51),
            ])
        );

        let u2 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"usage_update","usage":{"thinking_tokens":23}}}}"#;
        assert_eq!(
            parse_acp_message(u2),
            AcpMessage::Events(vec![StreamEvent::ThinkingTokens(23)])
        );

        let u3 = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"turn_usage","turnUsage":{"thoughtTokens":19}}}}"#;
        assert_eq!(
            parse_acp_message(u3),
            AcpMessage::Events(vec![StreamEvent::ThinkingTokens(19)])
        );

        let zero = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"usage_update","usage":{"thoughtTokens":0}}}}"#;
        assert_eq!(parse_acp_message(zero), AcpMessage::Events(Vec::new()));
    }
}

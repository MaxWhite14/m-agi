//! Cloud API and local HTTP SSE streaming (OpenAI-compat, Anthropic, Gemini).

use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::config::{self, ProviderProfile};
use crate::media::read_image_base64;
use crate::provider::effective_idle_timeout;
use crate::tools::{anthropic_tool_schemas, openai_tool_schemas};
use crate::{
    CanonicalToolCall, HttpWireFormat, IrTurn, MessageRole, ProviderCategory, StreamEvent,
};

pub(crate) fn http_discovery_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(timeout_secs))
        .redirect(reqwest::redirect::Policy::limited(3))
        .build()
        .map_err(|e| e.to_string())
}

fn build_client(total_timeout: Option<Duration>) -> Result<reqwest::Client, String> {
    let mut b = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(15));
    if let Some(t) = total_timeout {
        b = b.timeout(t);
    }
    b.build().map_err(|e| e.to_string())
}

fn strs(arr: Option<&Vec<Value>>, key: &str) -> Vec<String> {
    arr.into_iter()
        .flatten()
        .filter_map(|m| m[key].as_str().map(String::from))
        .collect()
}

/// Discovers model IDs from a local OpenAI-compatible (`/models`), Ollama (`/api/tags`),
/// or Triton v2 (`/v2/repository/index`) server.
pub async fn fetch_local_models(base_url: &str) -> Result<Vec<String>, String> {
    let client = build_client(Some(Duration::from_secs(5)))?;
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("empty base_url".into());
    }
    let mut out = Vec::new();
    if let Ok(r) = client.get(format!("{base}/models")).send().await {
        if let Ok(j) = r.json::<Value>().await {
            for id in strs(j["data"].as_array(), "id") {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
    }
    let root = base.strip_suffix("/v1").unwrap_or(base);
    if let Ok(r) = client.get(format!("{root}/api/tags")).send().await {
        if let Ok(j) = r.json::<Value>().await {
            for id in strs(j["models"].as_array(), "name") {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
    }
    if out.is_empty() {
        if let Ok(r) = client
            .post(format!("{root}/v2/repository/index"))
            .json(&json!({}))
            .send()
            .await
        {
            if let Ok(j) = r.json::<Value>().await {
                if let Some(arr) = j.as_array() {
                    for item in arr {
                        let ready = item
                            .get("state")
                            .and_then(|v| v.as_str())
                            .is_none_or(|s| s == "READY");
                        if ready {
                            if let Some(name) = item["name"].as_str().filter(|s| !s.is_empty()) {
                                let id = name.to_string();
                                if !out.contains(&id) {
                                    out.push(id);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if out.is_empty() {
        return Err(format!("no local models discovered at {base}"));
    }
    Ok(out)
}

/// Accumulates partial tool calls and completion state across SSE chunks.
#[derive(Default)]
pub struct SseAccum {
    oa: BTreeMap<usize, (String, String, String)>,
    ant: Option<(String, String, String)>,
    saw_done: bool,
    pub in_think_tag: bool,
    pub think_carry: String,
}

fn tc(cid: String, vid: Option<String>, name: String, args: String) -> StreamEvent {
    let arguments_json = if args.is_empty() { "{}".into() } else { args };
    StreamEvent::ToolCall(CanonicalToolCall {
        canonical_id: cid,
        vendor_id: vid,
        name,
        arguments_json,
    })
}

fn emit(ev: &mut Vec<StreamEvent>, v: &Value, f: fn(String) -> StreamEvent) {
    if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
        ev.push(f(s.to_string()));
    }
}

fn push_usage(ev: &mut Vec<StreamEvent>, obj: &Value, ik: &str, ok: &str) {
    let (i, o) = (
        obj[ik].as_u64().unwrap_or(0) as usize,
        obj[ok].as_u64().unwrap_or(0) as usize,
    );
    if i > 0 || o > 0 {
        ev.push(StreamEvent::Usage {
            input_tokens: i,
            output_tokens: o,
        });
    }
}

fn flush_oa(st: &mut SseAccum) -> Vec<StreamEvent> {
    let mut out = Vec::new();
    let carry = std::mem::take(&mut st.think_carry);
    if !carry.is_empty() {
        out.push(if st.in_think_tag {
            StreamEvent::ThinkingDelta(carry)
        } else {
            StreamEvent::TextDelta(carry)
        });
    }
    out.extend(
        std::mem::take(&mut st.oa)
            .into_iter()
            .map(|(i, (id, n, a))| {
                let cid = if id.is_empty() {
                    format!("call_{i}")
                } else {
                    id
                };
                tc(cid.clone(), Some(cid), n, a)
            }),
    );
    out
}

fn trailing_tag_prefix_len(s: &str, tag: &str) -> usize {
    let sb = s.as_bytes();
    let tb = tag.as_bytes();
    for len in (1..tb.len()).rev() {
        if sb.ends_with(&tb[..len]) {
            return len;
        }
    }
    0
}

fn split_inline_think_tags(chunk: &str, st: &mut SseAccum, ev: &mut Vec<StreamEvent>) {
    let combined;
    let mut rest: &str = if st.think_carry.is_empty() {
        chunk
    } else {
        combined = format!("{}{}", std::mem::take(&mut st.think_carry), chunk);
        &combined
    };
    while !rest.is_empty() {
        let (tag, make_ev): (&str, fn(String) -> StreamEvent) = if st.in_think_tag {
            ("</think>", StreamEvent::ThinkingDelta)
        } else {
            ("<think>", StreamEvent::TextDelta)
        };
        if let Some(pos) = rest.find(tag) {
            if pos > 0 {
                ev.push(make_ev(rest[..pos].to_string()));
            }
            rest = &rest[pos + tag.len()..];
            st.in_think_tag = !st.in_think_tag;
        } else {
            let carry_len = trailing_tag_prefix_len(rest, tag);
            let emit_len = rest.len() - carry_len;
            if emit_len > 0 {
                ev.push(make_ev(rest[..emit_len].to_string()));
            }
            if carry_len > 0 {
                st.think_carry.push_str(&rest[emit_len..]);
            }
            break;
        }
    }
}

/// Parses one SSE `data:` payload for OpenAI-compatible chat completions.
pub fn parse_openai_sse_data(data: &str, st: &mut SseAccum) -> Vec<StreamEvent> {
    let t = data.trim();
    if t == "[DONE]" {
        st.saw_done = true;
        let mut o = flush_oa(st);
        o.push(StreamEvent::Done);
        return o;
    }
    let Ok(val) = serde_json::from_str::<Value>(t) else {
        return Vec::new();
    };
    let mut ev = Vec::new();
    if let Some(c) = val["choices"].as_array().and_then(|c| c.first()) {
        let d = &c["delta"];
        for key in ["reasoning_content", "reasoning", "thinking"] {
            if d[key].as_str().is_some_and(|s| !s.is_empty()) {
                emit(&mut ev, &d[key], StreamEvent::ThinkingDelta);
                break;
            }
        }
        if let Some(content) = d["content"].as_str().filter(|s| !s.is_empty()) {
            split_inline_think_tags(content, st, &mut ev);
        }
        for call in d["tool_calls"].as_array().into_iter().flatten() {
            let idx = call["index"].as_u64().unwrap_or(0) as usize;
            let e = st.oa.entry(idx).or_default();
            if let Some(id) = call["id"].as_str() {
                e.0 = id.into();
            }
            if let Some(n) = call["function"]["name"].as_str() {
                e.1.push_str(n);
            }
            if let Some(a) = call["function"]["arguments"].as_str() {
                e.2.push_str(a);
            }
        }
        if c["finish_reason"].as_str().is_some_and(|r| !r.is_empty()) {
            ev.extend(flush_oa(st));
        }
    }
    push_usage(&mut ev, &val["usage"], "prompt_tokens", "completion_tokens");
    ev
}

/// Parses one SSE `data:` payload for Anthropic Messages API.
pub fn parse_anthropic_sse_data(data: &str, st: &mut SseAccum) -> Vec<StreamEvent> {
    let Ok(val) = serde_json::from_str::<Value>(data.trim()) else {
        return Vec::new();
    };
    let (mut ev, cb, d) = (Vec::new(), &val["content_block"], &val["delta"]);
    match val["type"].as_str().unwrap_or("") {
        "content_block_start" if cb["type"] == "tool_use" => {
            let id = cb["id"].as_str().unwrap_or("call_0").into();
            let name = cb["name"].as_str().unwrap_or("tool").into();
            st.ant = Some((id, name, String::new()));
        }
        "content_block_delta" => match d["type"].as_str().unwrap_or("") {
            "text_delta" => emit(&mut ev, &d["text"], StreamEvent::TextDelta),
            "thinking_delta" => emit(&mut ev, &d["thinking"], StreamEvent::ThinkingDelta),
            "signature_delta" => emit(&mut ev, &d["signature"], StreamEvent::Signature),
            "input_json_delta" => {
                if let (Some(p), Some((_, _, a))) = (d["partial_json"].as_str(), st.ant.as_mut()) {
                    a.push_str(p);
                }
            }
            _ => {}
        },
        "content_block_stop" => {
            if let Some((id, name, args)) = st.ant.take() {
                ev.push(tc(id.clone(), Some(id), name, args));
            }
        }
        "message_start" => push_usage(
            &mut ev,
            &val["message"]["usage"],
            "input_tokens",
            "output_tokens",
        ),
        "message_delta" => push_usage(&mut ev, &val["usage"], "input_tokens", "output_tokens"),
        "message_stop" => {
            st.saw_done = true;
            ev.push(StreamEvent::Done);
        }
        "error" => {
            let m = val["error"]["message"]
                .as_str()
                .unwrap_or("anthropic error");
            ev.push(StreamEvent::Error(m.into()));
        }
        _ => {}
    }
    ev
}

/// Parses one SSE `data:` payload for Gemini `streamGenerateContent?alt=sse`.
pub fn parse_gemini_sse_data(data: &str) -> Vec<StreamEvent> {
    let Ok(val) = serde_json::from_str::<Value>(data.trim()) else {
        return Vec::new();
    };
    let mut ev = Vec::new();
    let parts = val["candidates"][0]["content"]["parts"].as_array();
    for (idx, p) in parts.into_iter().flatten().enumerate() {
        let f = if p["thought"] == true {
            StreamEvent::ThinkingDelta
        } else {
            StreamEvent::TextDelta
        };
        emit(&mut ev, &p["text"], f);
        emit(&mut ev, &p["thoughtSignature"], StreamEvent::Signature);
        if let Some(fc) = p["functionCall"].as_object() {
            let name = fc
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("fn")
                .into();
            let args = fc
                .get("args")
                .map(ToString::to_string)
                .unwrap_or_else(|| "{}".into());
            ev.push(tc(format!("gem_call_{idx}"), None, name, args));
        }
    }
    push_usage(
        &mut ev,
        &val["usageMetadata"],
        "promptTokenCount",
        "candidatesTokenCount",
    );
    if let Some(n) = val["usageMetadata"]["thoughtsTokenCount"]
        .as_u64()
        .filter(|&n| n > 0)
    {
        ev.push(StreamEvent::ThinkingTokens(n as usize));
    }
    ev
}

fn json_obj(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or_else(|_| json!({}))
}

fn should_enable_glm_thinking(profile: &ProviderProfile) -> bool {
    let m = profile.model.trim().to_ascii_lowercase();
    if profile.id != "glm" && !m.starts_with("glm-") {
        return false;
    }
    if m.starts_with("glm-4-plus") || m.starts_with("glm-4-32b") {
        return false;
    }
    m.starts_with("glm-4.5")
        || m.starts_with("glm-4.6")
        || m.starts_with("glm-4.7")
        || m.starts_with("glm-5")
        || m.starts_with("glm-z1")
}

fn should_enable_gemini_thoughts(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let m = lower.strip_prefix("models/").unwrap_or(&lower);
    if ["image", "live", "lyria", "embedding", "tts", "translate"]
        .iter()
        .any(|kw| m.contains(kw))
    {
        return false;
    }
    m.starts_with("gemini-2.5")
        || m.starts_with("gemini-3")
        || m.starts_with("gemini-4")
        || m.starts_with("gemini-helium")
        || m.starts_with("gemini-pro-latest")
        || m.starts_with("gemini-flash-latest")
        || m.starts_with("gemini-exp")
        || m.contains("thinking")
}

fn with_session_tools(mut tools_val: Value, openai: bool) -> Value {
    let extra = [
        (
            "list_sessions",
            "List open m-agi chat session tabs (#1..#N) with their titles, active models, and turn counts.",
            json!({"type": "object", "properties": {}}),
        ),
        (
            "ask_session",
            "Ask the model in another open session tab and return its reply (bounded hop depth).",
            json!({
                "type": "object",
                "properties": {
                    "session": {
                        "type": "integer",
                        "description": "1-based session tab number (e.g. 2 for #2)"
                    },
                    "message": {
                        "type": "string",
                        "description": "Question or task to send to the model in the target session"
                    }
                },
                "required": ["session", "message"]
            }),
        ),
        (
            "spawn_worker",
            "Delegate a bounded subtask to a specialized worker role configured in 4:MODELS (scout, developer, checker, reviewer) and return its structured digest.",
            json!({
                "type": "object",
                "properties": {
                    "role": {
                        "type": "string",
                        "enum": ["scout", "developer", "checker", "reviewer"],
                        "description": "Worker role from 4:MODELS (scout/reviewer are read-only; developer can edit & run checks; checker can read & run checks)"
                    },
                    "title": {
                        "type": "string",
                        "description": "Short 2-5 word subtask title"
                    },
                    "brief": {
                        "type": "string",
                        "description": "Clear imperative instructions, file scope, and done-when check"
                    }
                },
                "required": ["role", "brief"]
            }),
        ),
        (
            "recall_memory",
            "Retrieve masked tool outputs by recall_id or search archived session observations via SQLite FTS5.",
            json!({
                "type": "object",
                "properties": {
                    "recall_id": {
                        "type": "integer",
                        "description": "Exact recall_id from a [cleared: ... | recall_id=N] stub"
                    },
                    "query": {
                        "type": "string",
                        "description": "Full-text search query for archived observations"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of FTS5 hits to return (default 5, max 12)"
                    }
                }
            }),
        ),
    ];
    if let Some(arr) = tools_val.as_array_mut() {
        for (name, desc, schema) in extra {
            let exists = arr.iter().any(|item| {
                if openai {
                    item["function"]["name"].as_str() == Some(name)
                } else {
                    item["name"].as_str() == Some(name)
                }
            });
            if !exists {
                arr.push(if openai {
                    json!({"type": "function", "function": {"name": name, "description": desc, "parameters": schema}})
                } else {
                    json!({"name": name, "description": desc, "input_schema": schema})
                });
            }
        }
    }
    tools_val
}

fn build_body(
    wire: HttpWireFormat,
    p: &ProviderProfile,
    prefix: &str,
    delta: Option<&str>,
    turns: &[IrTurn],
    tools: bool,
) -> Value {
    let sys_txt = [prefix.trim(), delta.unwrap_or("").trim()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if wire == HttpWireFormat::OpenAiCompat {
        let mut msgs: Vec<Value> = (!sys_txt.is_empty())
            .then(|| json!({"role":"system","content":sys_txt}))
            .into_iter()
            .collect();
        for t in turns {
            let r = match t.role {
                MessageRole::System => "system",
                MessageRole::User => "user",
                MessageRole::Assistant => "assistant",
                MessageRole::Tool => "tool",
            };
            if let Some(tr) = &t.tool_result {
                msgs.push(
                    json!({"role":"tool","tool_call_id":tr.canonical_id,"content":tr.content}),
                );
            } else if !t.tool_calls.is_empty() {
                let calls: Vec<_> = t.tool_calls.iter().map(|c| json!({"id":c.canonical_id,"type":"function","function":{"name":c.name,"arguments":c.arguments_json}})).collect();
                msgs.push(json!({"role": r, "content": t.content, "tool_calls": calls}));
            } else if !t.attachments.is_empty() {
                let mut parts = Vec::new();
                if !t.content.is_empty() {
                    parts.push(json!({"type": "text", "text": t.content}));
                }
                for att in &t.attachments {
                    if let Ok(b64) = read_image_base64(att) {
                        parts.push(json!({
                            "type": "image_url",
                            "image_url": {"url": format!("data:{};base64,{b64}", att.mime_type)}
                        }));
                    }
                }
                msgs.push(json!({"role": r, "content": parts}));
            } else {
                msgs.push(json!({"role": r, "content": t.content}));
            }
        }
        let mut b = json!({"model": p.model, "messages": msgs, "stream": true});
        if should_enable_glm_thinking(p) {
            b["thinking"] = json!({"type": "enabled"});
        }
        if tools {
            b["tools"] = with_session_tools(openai_tool_schemas(), true);
        }
        return b;
    }
    if wire == HttpWireFormat::AnthropicMessages {
        let mut sys = Vec::new();
        if !prefix.trim().is_empty() {
            sys.push(json!({"type":"text","text":prefix,"cache_control":{"type":"ephemeral"}}));
        }
        if let Some(d) = delta.map(str::trim).filter(|s| !s.is_empty()) {
            sys.push(json!({"type":"text","text":d}));
        }
        let mut msgs = Vec::new();
        for t in turns {
            if let Some(tr) = &t.tool_result {
                let blk = json!({"type":"tool_result","tool_use_id":tr.canonical_id,"content":tr.content,"is_error":tr.is_error});
                msgs.push(json!({"role":"user","content":[blk]}));
                continue;
            }
            let asst = matches!(t.role, MessageRole::Assistant);
            let mut blks = Vec::new();
            if asst {
                if let (Some(th), Some(sg)) = (&t.thinking, &t.opaque_signature) {
                    blks.push(json!({"type":"thinking","thinking":th,"signature":sg}));
                }
            }
            for att in &t.attachments {
                if let Ok(b64) = read_image_base64(att) {
                    blks.push(json!({
                        "type": "image",
                        "source": {"type": "base64", "media_type": att.mime_type, "data": b64}
                    }));
                }
            }
            if !t.content.is_empty() {
                blks.push(json!({"type":"text","text":t.content}));
            }
            for c in &t.tool_calls {
                blks.push(json!({"type":"tool_use","id":c.canonical_id,"name":c.name,"input":json_obj(&c.arguments_json)}));
            }
            if !blks.is_empty() {
                msgs.push(
                    json!({"role": if asst { "assistant" } else { "user" }, "content": blks}),
                );
            }
        }
        let mut b =
            json!({"model":p.model,"max_tokens":4096,"stream":true,"system":sys,"messages":msgs});
        if tools {
            b["tools"] = with_session_tools(anthropic_tool_schemas(), false);
        }
        return b;
    }
    let mut contents = Vec::new();
    for t in turns {
        let role = if matches!(t.role, MessageRole::Assistant) {
            "model"
        } else {
            "user"
        };
        let mut parts = Vec::new();
        if let Some(tr) = &t.tool_result {
            parts.push(
                json!({"functionResponse":{"name":tr.name,"response":{"content":tr.content}}}),
            );
        } else {
            for att in &t.attachments {
                if let Ok(b64) = read_image_base64(att) {
                    parts.push(json!({"inlineData":{"mimeType":att.mime_type,"data":b64}}));
                }
            }
            if !t.content.is_empty() {
                parts.push(json!({"text": t.content}));
            }
            for c in &t.tool_calls {
                parts.push(
                    json!({"functionCall":{"name":c.name,"args":json_obj(&c.arguments_json)}}),
                );
            }
        }
        if !parts.is_empty() {
            contents.push(json!({"role": role, "parts": parts}));
        }
    }
    let mut b = json!({"contents": contents});
    if should_enable_gemini_thoughts(&p.model) {
        b["generationConfig"] = json!({"thinkingConfig": {"includeThoughts": true}});
    }
    if !sys_txt.is_empty() {
        b["systemInstruction"] = json!({"parts": [{"text": sys_txt}]});
    }
    b
}

/// Streams SSE chunks from OpenAI-compatible, Anthropic, or Gemini HTTP endpoints.
pub async fn stream_http(
    profile: &ProviderProfile,
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
    enable_tools: bool,
    tx: mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    let base = profile
        .base_url
        .as_deref()
        .map(|s| s.trim().trim_end_matches('/'))
        .unwrap_or("");
    if base.is_empty() {
        return Err("missing base_url".into());
    }
    let wire = profile.wire_format.unwrap_or(HttpWireFormat::OpenAiCompat);
    let key = config::resolve_api_key(profile);
    if profile.category == ProviderCategory::ApiToken && key.is_none() {
        return Err(format!(
            "missing API key env {}",
            profile.api_key_env.as_deref().unwrap_or("API_KEY")
        ));
    }
    let client = build_client(None)?;
    let body = build_body(
        wire,
        profile,
        system_prefix,
        anchored_delta,
        turns,
        enable_tools,
    );
    let k = key.as_deref().unwrap_or("");
    let req = match wire {
        HttpWireFormat::OpenAiCompat => {
            let r = client.post(format!("{base}/chat/completions")).json(&body);
            if k.is_empty() {
                r
            } else {
                r.bearer_auth(k)
            }
        }
        HttpWireFormat::AnthropicMessages => {
            let url = format!("{base}/messages");
            client
                .post(url)
                .header("x-api-key", k)
                .header("anthropic-version", "2023-06-01")
                .json(&body)
        }
        HttpWireFormat::GeminiGenerateContent => {
            let url = format!(
                "{base}/models/{}:streamGenerateContent?alt=sse",
                profile.model
            );
            client.post(url).header("x-goog-api-key", k).json(&body)
        }
    };
    let resp = match effective_idle_timeout() {
        Some(idle) => tokio::time::timeout(idle, req.send())
            .await
            .map_err(|_| {
                format!(
                    "HTTP {} timed out after {}s idle",
                    profile.id,
                    idle.as_secs()
                )
            })?
            .map_err(|e| format!("HTTP failed: {e}"))?,
        None => req.send().await.map_err(|e| format!("HTTP failed: {e}"))?,
    };
    if !resp.status().is_success() {
        let st = resp.status();
        let txt: String = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(240)
            .collect();
        let msg = format!("HTTP {st}: {txt}");
        let _ = tx.send(StreamEvent::Error(msg.clone())).await;
        return Err(msg);
    }
    let (mut state, mut buf, mut stream) = (SseAccum::default(), Vec::new(), resp.bytes_stream());
    loop {
        let next_chunk = match effective_idle_timeout() {
            Some(idle) => tokio::time::timeout(idle, stream.next())
                .await
                .map_err(|_| {
                    format!(
                        "HTTP {} stream timed out after {}s idle",
                        profile.id,
                        idle.as_secs()
                    )
                })?,
            None => stream.next().await,
        };
        let Some(chunk) = next_chunk else {
            break;
        };
        buf.extend_from_slice(&chunk.map_err(|e| format!("stream error: {e}"))?);
        while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            if let Some(data) = String::from_utf8_lossy(&line).trim().strip_prefix("data:") {
                let events = match wire {
                    HttpWireFormat::OpenAiCompat => parse_openai_sse_data(data, &mut state),
                    HttpWireFormat::AnthropicMessages => parse_anthropic_sse_data(data, &mut state),
                    HttpWireFormat::GeminiGenerateContent => parse_gemini_sse_data(data),
                };
                for ev in events {
                    if tx.send(ev).await.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }
    if !state.saw_done {
        for ev in flush_oa(&mut state) {
            let _ = tx.send(ev).await;
        }
        let _ = tx.send(StreamEvent::Done).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn parses_openai_anthropic_and_gemini_sse_lines() {
        let mut st = SseAccum::default();
        let oa = parse_openai_sse_data(
            r#"{"choices":[{"delta":{"reasoning_content":"r","content":"hi"}}]}"#,
            &mut st,
        );
        assert!(
            oa.len() == 2
                && oa[0] == StreamEvent::ThinkingDelta("r".into())
                && oa[1] == StreamEvent::TextDelta("hi".into())
        );
        assert_eq!(
            parse_openai_sse_data("[DONE]", &mut st),
            [StreamEvent::Done]
        );
        let mut ant = SseAccum::default();
        let a = parse_anthropic_sse_data(
            r#"{"type":"content_block_delta","delta":{"type":"signature_delta","signature":"s1"}}"#,
            &mut ant,
        );
        assert_eq!(a, [StreamEvent::Signature("s1".into())]);
        let g = parse_gemini_sse_data(
            r#"{"candidates":[{"content":{"parts":[{"thought":true,"text":"t"},{"text":"out"}]}}],"usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":4,"thoughtsTokenCount":33}}"#,
        );
        assert_eq!(
            g,
            [
                StreamEvent::ThinkingDelta("t".into()),
                StreamEvent::TextDelta("out".into()),
                StreamEvent::Usage {
                    input_tokens: 12,
                    output_tokens: 4,
                },
                StreamEvent::ThinkingTokens(33),
            ]
        );
    }

    #[test]
    fn parses_openai_reasoning_fallback_without_duplicates() {
        let mut st = SseAccum::default();
        let fallback = parse_openai_sse_data(
            r#"{"choices":[{"delta":{"reasoning":"step 1","content":"ok"}}]}"#,
            &mut st,
        );
        assert_eq!(
            fallback,
            [
                StreamEvent::ThinkingDelta("step 1".into()),
                StreamEvent::TextDelta("ok".into()),
            ]
        );

        let both = parse_openai_sse_data(
            r#"{"choices":[{"delta":{"reasoning_content":"rc","reasoning":"dup","content":"ok"}}]}"#,
            &mut st,
        );
        assert_eq!(
            both,
            [
                StreamEvent::ThinkingDelta("rc".into()),
                StreamEvent::TextDelta("ok".into()),
            ]
        );
    }

    #[tokio::test]
    async fn streams_end_to_end_from_local_sse_server() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let _ = sock.read(&mut [0u8; 2048]).await;
                let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"lo\"}}]}\n\ndata: [DONE]\n\n";
                let hdr = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = sock.write_all(hdr.as_bytes()).await;
            }
        });
        let mut p = AppConfig::default_with_presets()
            .provider("ollama")
            .expect("ollama")
            .clone();
        p.base_url = Some(format!("http://127.0.0.1:{port}/v1"));
        let t: IrTurn = serde_json::from_str(
            r#"{"id":1,"role":"user","content":"hi","tool_calls":[],"approx_tokens":1}"#,
        )
        .expect("t");
        let (tx, mut rx) = mpsc::channel(16);
        stream_http(&p, "sys", None, &[t], false, tx)
            .await
            .expect("sse");
        let mut got = Vec::new();
        while let Some(ev) = rx.recv().await {
            got.push(ev);
        }
        assert!(
            got.len() == 3
                && got[0] == StreamEvent::TextDelta("hel".into())
                && got[2] == StreamEvent::Done
        );
    }

    #[tokio::test]
    async fn fetch_local_models_falls_back_to_triton_v2() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let srv = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let (status, body) = if req.contains("POST /v2/repository/index") {
                    (
                        "200 OK",
                        r#"[{"name":"ensemble","state":"READY"},{"name":"broken","state":"UNAVAILABLE"},{"name":"embedder"}]"#,
                    )
                } else {
                    ("404 Not Found", "{}")
                };
                let hdr = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
            }
        });
        let got = fetch_local_models(&format!("http://127.0.0.1:{port}/v1"))
            .await
            .expect("triton models");
        srv.abort();
        assert_eq!(got, ["ensemble", "embedder"]);
    }

    #[test]
    fn build_body_enables_glm_and_gemini_thinking_appropriately() {
        let cfg = AppConfig::default_with_presets();
        let mut glm = cfg.provider("glm").expect("glm").clone();
        glm.model = "glm-4.5".into();
        let b45 = build_body(HttpWireFormat::OpenAiCompat, &glm, "sys", None, &[], false);
        assert_eq!(b45["thinking"], json!({"type": "enabled"}));

        glm.model = "glm-5.3".into();
        let b53 = build_body(HttpWireFormat::OpenAiCompat, &glm, "sys", None, &[], false);
        assert_eq!(b53["thinking"], json!({"type": "enabled"}));

        glm.model = "glm-4-plus".into();
        let bplus = build_body(HttpWireFormat::OpenAiCompat, &glm, "sys", None, &[], false);
        assert!(bplus.get("thinking").is_none());

        let mut openai = cfg.provider("openai").expect("openai").clone();
        openai.model = "gpt-4.1".into();
        let boai = build_body(
            HttpWireFormat::OpenAiCompat,
            &openai,
            "sys",
            None,
            &[],
            false,
        );
        assert!(boai.get("thinking").is_none());

        let mut gem = cfg.provider("gemini").expect("gemini").clone();
        gem.model = "gemini-2.5-pro".into();
        let bg25 = build_body(
            HttpWireFormat::GeminiGenerateContent,
            &gem,
            "sys",
            None,
            &[],
            false,
        );
        assert_eq!(
            bg25["generationConfig"]["thinkingConfig"]["includeThoughts"],
            json!(true)
        );

        gem.model = "gemini-helium".into();
        let bghel = build_body(
            HttpWireFormat::GeminiGenerateContent,
            &gem,
            "sys",
            None,
            &[],
            false,
        );
        assert_eq!(
            bghel["generationConfig"]["thinkingConfig"]["includeThoughts"],
            json!(true)
        );

        gem.model = "gemini-3-pro-image".into();
        let bgimg = build_body(
            HttpWireFormat::GeminiGenerateContent,
            &gem,
            "sys",
            None,
            &[],
            false,
        );
        assert!(bgimg.get("generationConfig").is_none());

        gem.model = "models/gemini-2.5-pro".into();
        let bg_prefixed = build_body(
            HttpWireFormat::GeminiGenerateContent,
            &gem,
            "sys",
            None,
            &[],
            false,
        );
        assert_eq!(
            bg_prefixed["generationConfig"]["thinkingConfig"]["includeThoughts"],
            json!(true)
        );

        gem.model = "gemini-2.0-flash-thinking-exp".into();
        let bg_thinking = build_body(
            HttpWireFormat::GeminiGenerateContent,
            &gem,
            "sys",
            None,
            &[],
            false,
        );
        assert_eq!(
            bg_thinking["generationConfig"]["thinkingConfig"]["includeThoughts"],
            json!(true)
        );

        let oa_tools = build_body(
            HttpWireFormat::OpenAiCompat,
            &openai,
            "sys",
            None,
            &[],
            true,
        );
        let oa_arr = oa_tools["tools"].as_array().expect("openai tools array");
        assert!(oa_arr
            .iter()
            .any(|t| t["function"]["name"] == "list_sessions"));
        let oa_ask = oa_arr
            .iter()
            .find(|t| t["function"]["name"] == "ask_session")
            .expect("openai ask_session");
        assert_eq!(
            oa_ask["function"]["parameters"]["required"],
            json!(["session", "message"])
        );
        let oa_spawn = oa_arr
            .iter()
            .find(|t| t["function"]["name"] == "spawn_worker")
            .expect("openai spawn_worker");
        assert_eq!(
            oa_spawn["function"]["parameters"]["required"],
            json!(["role", "brief"])
        );
        let oa_recall = oa_arr
            .iter()
            .find(|t| t["function"]["name"] == "recall_memory")
            .expect("openai recall_memory");
        assert!(oa_recall["function"]["parameters"]["properties"]["recall_id"].is_object());
        assert!(oa_recall["function"]["parameters"]["properties"]["query"].is_object());
        assert!(oa_recall["function"]["parameters"]["properties"]["limit"].is_object());

        let mut ant = cfg.provider("anthropic").expect("anthropic").clone();
        ant.model = "claude-sonnet-4-5".into();
        let ant_tools = build_body(
            HttpWireFormat::AnthropicMessages,
            &ant,
            "sys",
            None,
            &[],
            true,
        );
        let ant_arr = ant_tools["tools"]
            .as_array()
            .expect("anthropic tools array");
        assert!(ant_arr.iter().any(|t| t["name"] == "list_sessions"));
        let ant_ask = ant_arr
            .iter()
            .find(|t| t["name"] == "ask_session")
            .expect("anthropic ask_session");
        assert_eq!(
            ant_ask["input_schema"]["required"],
            json!(["session", "message"])
        );
        let ant_spawn = ant_arr
            .iter()
            .find(|t| t["name"] == "spawn_worker")
            .expect("anthropic spawn_worker");
        assert_eq!(
            ant_spawn["input_schema"]["required"],
            json!(["role", "brief"])
        );
        let ant_recall = ant_arr
            .iter()
            .find(|t| t["name"] == "recall_memory")
            .expect("anthropic recall_memory");
        assert!(ant_recall["input_schema"]["properties"]["recall_id"].is_object());
        assert!(ant_recall["input_schema"]["properties"]["query"].is_object());
        assert!(ant_recall["input_schema"]["properties"]["limit"].is_object());
    }

    #[test]
    fn parses_delta_thinking_fallback_and_split_inline_think_tags() {
        let mut st = SseAccum::default();
        let ev = parse_openai_sse_data(
            r#"{"choices":[{"delta":{"thinking":"via thinking","content":"out"}}]}"#,
            &mut st,
        );
        assert_eq!(
            ev,
            [
                StreamEvent::ThinkingDelta("via thinking".into()),
                StreamEvent::TextDelta("out".into()),
            ]
        );

        let mut split = SseAccum::default();
        let mut all = Vec::new();
        for payload in [
            r#"{"choices":[{"delta":{"content":"<thi"}}]}"#,
            r#"{"choices":[{"delta":{"content":"nk>step 1</th"}}]}"#,
            r#"{"choices":[{"delta":{"content":"ink>final"}}]}"#,
            "[DONE]",
        ] {
            all.extend(parse_openai_sse_data(payload, &mut split));
        }
        assert_eq!(
            all,
            [
                StreamEvent::ThinkingDelta("step 1".into()),
                StreamEvent::TextDelta("final".into()),
                StreamEvent::Done,
            ]
        );

        let mut trail = SseAccum::default();
        let mut trail_ev =
            parse_openai_sse_data(r#"{"choices":[{"delta":{"content":"x <"}}]}"#, &mut trail);
        assert_eq!(trail_ev, [StreamEvent::TextDelta("x ".into())]);
        trail_ev.extend(parse_openai_sse_data("[DONE]", &mut trail));
        assert_eq!(
            trail_ev,
            [
                StreamEvent::TextDelta("x ".into()),
                StreamEvent::TextDelta("<".into()),
                StreamEvent::Done,
            ]
        );
    }
}

//! Unified provider discovery, prompt packet formatting, and stream dispatch.

pub mod acp;
pub mod catalog;
pub mod cli_sub;
pub mod http_api;

use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::config::{self, AppConfig, ProviderProfile};
use crate::{CliProtocol, IrTurn, MessageRole, ProviderCategory, StreamEvent};

/// Default stream inactivity timeout (`1800s` = 30 min of complete silence; `0` disables timeout).
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 1800;

static IDLE_TIMEOUT_SECS: AtomicU64 = AtomicU64::new(DEFAULT_IDLE_TIMEOUT_SECS);

/// Updates the runtime provider stream idle timeout configured in `2:SETTINGS -> CTX` (`0` = unlimited).
pub fn set_idle_timeout_secs(secs: u64) {
    IDLE_TIMEOUT_SECS.store(secs, Ordering::Relaxed);
}

/// Resolves the active per-chunk/per-line idle timeout (`M_AGI_IDLE_TIMEOUT_SECS` env overrides `CTX`).
pub fn effective_idle_timeout() -> Option<Duration> {
    let secs = std::env::var("M_AGI_IDLE_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or_else(|| IDLE_TIMEOUT_SECS.load(Ordering::Relaxed));
    (secs > 0).then(|| Duration::from_secs(secs))
}

/// Runtime readiness status reported for a configured provider profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderStatus {
    pub profile: ProviderProfile,
    pub ready: bool,
    pub detail: String,
}

/// Locates an executable binary in `PATH`, `$HOME/.local/bin`, `$HOME/.cargo/bin`, or `$HOME/.opencode/bin`.
pub fn find_binary_in_path(bin: &str) -> Option<PathBuf> {
    let trimmed = bin.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = Path::new(trimmed);
    if trimmed.contains('/') || trimmed.contains(std::path::MAIN_SEPARATOR) {
        return is_executable_file(direct).then(|| direct.to_path_buf());
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        let h = PathBuf::from(home);
        dirs.push(h.join(".local/bin"));
        dirs.push(h.join(".cargo/bin"));
        dirs.push(h.join(".opencode/bin"));
    }
    dirs.into_iter()
        .map(|d| d.join(trimmed))
        .find(|p| is_executable_file(p))
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// Probes a local HTTP endpoint (`http://host:port/...`) via TCP connect timeout.
pub fn probe_tcp_local(base_url: &str, timeout_ms: u64) -> bool {
    let Some(host_port) = extract_host_port(base_url) else {
        return false;
    };
    let Ok(addrs) = host_port.to_socket_addrs() else {
        return false;
    };
    let timeout = Duration::from_millis(timeout_ms.max(1));
    addrs
        .into_iter()
        .any(|addr| TcpStream::connect_timeout(&addr, timeout).is_ok())
}

fn extract_host_port(base_url: &str) -> Option<String> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (port, rest) = if let Some(s) = trimmed.strip_prefix("https://") {
        (443u16, s)
    } else {
        (80u16, trimmed.strip_prefix("http://").unwrap_or(trimmed))
    };
    let auth = rest.split(['/', '?', '#']).next()?.trim();
    if auth.is_empty() {
        return None;
    }
    let has_port = if auth.starts_with('[') {
        auth.contains("]:")
    } else {
        auth.contains(':')
    };
    Some(if has_port {
        auth.to_string()
    } else {
        format!("{auth}:{port}")
    })
}

const PROVIDER_PRIORITY: &[&str] = &[
    "agy",
    "codex",
    "zcode",
    "ollama",
    "openrouter",
    "openai",
    "anthropic",
    "gemini-api",
    "deepseek",
    "glm",
    "kimi-api",
    "qwen-api",
    "vllm",
    "triton",
    "opencode",
    "hermes",
    "gemini",
    "claude",
    "kimi",
    "qwen",
];

fn provider_family(id: &str) -> &str {
    if let Some((prefix, _)) = id.split_once(':') {
        return prefix;
    }
    if id == "agy" || id.starts_with("agy-") {
        return "agy";
    }
    id
}

/// Probes local endpoints for live models, populates `available_models`, and auto-selects ready providers.
pub async fn hydrate_and_autoselect(
    cfg: &mut AppConfig,
    from_disk_config: bool,
) -> Vec<ProviderStatus> {
    if let Some(cache) = catalog::load_cached_catalog() {
        cfg.apply_live_models(&cache.providers);
    }
    let local_indices: Vec<usize> = cfg
        .providers
        .iter()
        .enumerate()
        .filter(|(_, p)| p.category == ProviderCategory::LocalModel && !p.id.contains(':'))
        .map(|(i, _)| i)
        .collect();
    for idx in local_indices {
        let base_url = cfg.providers[idx].base_url.clone().unwrap_or_default();
        if !probe_tcp_local(&base_url, 35) {
            continue;
        }
        let Ok(Ok(models)) = tokio::time::timeout(
            Duration::from_millis(300),
            http_api::fetch_local_models(&base_url),
        )
        .await
        else {
            continue;
        };
        let chat_models: Vec<String> = models
            .into_iter()
            .filter(|m| catalog::is_chat_capable_model_id(m))
            .collect();
        if chat_models.is_empty() {
            continue;
        }
        if !chat_models.iter().any(|m| m == &cfg.providers[idx].model) {
            cfg.providers[idx].model = chat_models[0].clone();
        }
        cfg.providers[idx].available_models = chat_models;
    }

    let statuses = discover_providers(cfg);
    let mut ordered_ready: Vec<String> = Vec::new();
    for &id in PROVIDER_PRIORITY {
        if statuses.iter().any(|s| s.profile.id == id && s.ready) {
            ordered_ready.push(id.to_string());
        }
    }
    for s in &statuses {
        if s.ready && !ordered_ready.iter().any(|id| id == &s.profile.id) {
            ordered_ready.push(s.profile.id.clone());
        }
    }

    let active_base = cfg
        .resolve_provider_spec(&cfg.active_provider)
        .map(|p| p.id);
    let active_ready = active_base
        .as_deref()
        .is_some_and(|bid| statuses.iter().any(|s| s.profile.id == bid && s.ready));
    if (!from_disk_config || !active_ready) && !ordered_ready.is_empty() {
        cfg.active_provider = ordered_ready[0].clone();
    }

    if !from_disk_config && !ordered_ready.is_empty() {
        let mut picks: Vec<String> = Vec::new();
        for id in &ordered_ready {
            if picks.len() == 3 {
                break;
            }
            let fam = provider_family(id);
            if !picks.iter().any(|p| provider_family(p) == fam) {
                picks.push(id.clone());
            }
        }
        for id in &ordered_ready {
            if picks.len() == 3 {
                break;
            }
            if !picks.contains(id) {
                picks.push(id.clone());
            }
        }
        let mut idx = 0usize;
        while picks.len() < 3 {
            picks.push(ordered_ready[idx % ordered_ready.len()].clone());
            idx += 1;
        }
        cfg.council.melchior = picks[0].clone();
        cfg.council.balthasar = picks[1].clone();
        cfg.council.casper = picks[2].clone();
    }
    statuses
}

/// Probes all configured providers without leaking secret values.
pub fn discover_providers(cfg: &AppConfig) -> Vec<ProviderStatus> {
    cfg.providers
        .iter()
        .map(|profile| {
            let (ready, detail) = match profile.category {
                ProviderCategory::SubscriptionCli => {
                    match find_binary_in_path(profile.cli_binary.as_deref().unwrap_or("")) {
                        Some(path) => {
                            (true, format!("subscription CLI ready ({})", path.display()))
                        }
                        None => (false, "CLI not found in PATH".to_string()),
                    }
                }
                ProviderCategory::ApiToken => {
                    if config::resolve_api_key(profile).is_some_and(|k| !k.is_empty()) {
                        (true, "API key env ready".to_string())
                    } else {
                        (
                            false,
                            format!(
                                "set {}",
                                profile.api_key_env.as_deref().unwrap_or("API_KEY")
                            ),
                        )
                    }
                }
                ProviderCategory::LocalModel => {
                    if probe_tcp_local(profile.base_url.as_deref().unwrap_or(""), 35) {
                        (true, "local endpoint online".to_string())
                    } else {
                        (false, "local endpoint offline".to_string())
                    }
                }
            };
            ProviderStatus {
                profile: profile.clone(),
                ready,
                detail,
            }
        })
        .collect()
}

/// Formats system knowledge prefix, optional anchored memory, and turns for CLI/ACP harnesses.
pub fn format_prompt_packet(
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
) -> String {
    let mut sections = Vec::new();
    if !system_prefix.trim().is_empty() {
        sections.push(format!("[SYSTEM]\n{}", system_prefix.trim()));
    }
    if let Some(delta) = anchored_delta.map(str::trim).filter(|s| !s.is_empty()) {
        sections.push(format!("[MEMORY]\n{delta}"));
    }
    if !turns.is_empty() {
        let convo: Vec<String> = turns
            .iter()
            .map(|t| {
                let role = match t.role {
                    MessageRole::System => "SYSTEM",
                    MessageRole::User => "USER",
                    MessageRole::Assistant => "ASSISTANT",
                    MessageRole::Tool => "TOOL",
                };
                let mut body = t.content.clone();
                for (idx, att) in t.attachments.iter().enumerate() {
                    body.push_str(&format!(
                        "\n[Attached image IMAGE_{}: {} ({})]",
                        idx + 1,
                        att.path,
                        att.mime_type
                    ));
                }
                for c in &t.tool_calls {
                    body.push_str(&format!("\n[tool_call:{} {}]", c.name, c.arguments_json));
                }
                if let Some(r) = &t.tool_result {
                    body.push_str(&format!("\n[tool_result:{} {}]", r.name, r.content));
                }
                format!("{role}:\n{}", body.trim())
            })
            .collect();
        sections.push(format!("[CONVERSATION]\n{}", convo.join("\n\n")));
    }
    sections.join("\n\n")
}

/// Streams a completion across subscription CLI, ACP stdio, API key, or local HTTP endpoints.
pub async fn stream_completion(
    profile: &ProviderProfile,
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
    enable_tools: bool,
    tx: mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    stream_completion_with_session(
        profile,
        system_prefix,
        anchored_delta,
        turns,
        None,
        enable_tools,
        tx,
    )
    .await
}

/// Streams a completion with optional native CLI session continuation (delta turns only).
pub async fn stream_completion_with_session(
    profile: &ProviderProfile,
    system_prefix: &str,
    anchored_delta: Option<&str>,
    turns: &[IrTurn],
    native_resume: Option<cli_sub::NativeCliResume<'_>>,
    enable_tools: bool,
    tx: mpsc::Sender<StreamEvent>,
) -> Result<(), String> {
    match profile.category {
        ProviderCategory::SubscriptionCli => match profile.cli_protocol {
            Some(CliProtocol::AcpStdio) => {
                acp::stream_acp(profile, system_prefix, anchored_delta, turns, tx).await
            }
            _ => {
                cli_sub::stream_cli_with_session(
                    profile,
                    system_prefix,
                    anchored_delta,
                    turns,
                    native_resume,
                    tx,
                )
                .await
            }
        },
        ProviderCategory::ApiToken | ProviderCategory::LocalModel => {
            http_api::stream_http(
                profile,
                system_prefix,
                anchored_delta,
                turns,
                enable_tools,
                tx,
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn probe_tcp_local_detects_open_and_closed_ports() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
        let port = listener.local_addr().expect("local addr").port();
        assert!(probe_tcp_local(&format!("http://127.0.0.1:{port}/v1"), 100));
        drop(listener);
        assert!(!probe_tcp_local("http://127.0.0.1:9/v1", 35));
    }

    #[test]
    fn discover_never_exposes_api_secret_values() {
        let env_name = "M_AGI_TEST_PROVIDER_DISCOVER_KEY";
        let secret = format!("{}{}", "sk-", "super-secret-value-999");
        std::env::set_var(env_name, &secret);
        let mut cfg = AppConfig::default_with_presets();
        cfg.providers
            .iter_mut()
            .find(|p| p.id == "openai")
            .expect("openai")
            .api_key_env = Some(env_name.to_string());
        let statuses = discover_providers(&cfg);
        std::env::remove_var(env_name);
        let st = statuses
            .iter()
            .find(|s| s.profile.id == "openai")
            .expect("status");
        assert!(st.ready);
        assert_eq!(st.detail, "API key env ready");
        assert!(!st.detail.contains(&secret));
    }

    #[test]
    fn format_prompt_packet_renders_sections() {
        let turns = vec![IrTurn {
            id: 1,
            role: MessageRole::User,
            content: "hello".to_string(),
            attachments: Vec::new(),
            origin_model: None,
            thinking: None,
            opaque_signature: None,
            tool_calls: Vec::new(),
            tool_result: None,
            approx_tokens: 2,
        }];
        let packet = format_prompt_packet("sys rules", Some("mem anchor"), &turns);
        assert!(packet.contains("[SYSTEM]\nsys rules"));
        assert!(packet.contains("[MEMORY]\nmem anchor"));
        assert!(packet.contains("USER:\nhello"));
    }

    #[tokio::test]
    async fn hydrate_discovers_local_models_and_autoselects_distinct_families() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                if sock.read(&mut buf).await.unwrap_or(0) > 0 {
                    let body = r#"{"object":"list","data":[{"id":"nomic-embed-text"},{"id":"qwen3.8-35b"},{"id":"llama3.3-70b"}]}"#;
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                }
            }
        });

        let mut cfg = AppConfig::default_with_presets();
        for p in &mut cfg.providers {
            if p.category == ProviderCategory::SubscriptionCli {
                p.cli_binary = Some("m-agi-nonexistent-cli-bin-xyz".into());
            }
            if p.category == ProviderCategory::ApiToken {
                p.api_key_env = Some("M_AGI_NONEXISTENT_API_KEY_XYZ".into());
            }
            if p.category == ProviderCategory::LocalModel && p.id != "ollama" {
                p.base_url = Some("http://127.0.0.1:9/v1".into());
            }
        }
        cfg.providers
            .iter_mut()
            .find(|p| p.id == "ollama")
            .expect("ollama")
            .base_url = Some(format!("http://127.0.0.1:{port}/v1"));

        let statuses = hydrate_and_autoselect(&mut cfg, false).await;
        assert_eq!(
            cfg.provider("ollama").map(|p| p.model.as_str()),
            Some("qwen3.8-35b")
        );
        assert_eq!(
            cfg.provider("ollama")
                .map(|p| p.available_models.as_slice()),
            Some(["qwen3.8-35b".to_string(), "llama3.3-70b".to_string()].as_slice())
        );
        assert!(cfg.provider("ollama:llama3.3-70b").is_none());
        assert_eq!(
            cfg.resolve_provider_spec("ollama@llama3.3-70b")
                .map(|p| p.model),
            Some("llama3.3-70b".into())
        );
        assert_eq!(cfg.active_provider, "ollama");
        assert!(statuses.iter().any(|s| s.profile.id == "ollama" && s.ready));
        assert_eq!(cfg.council.melchior, "ollama");
        assert_eq!(cfg.council.balthasar, "ollama");
        assert_eq!(cfg.council.casper, "ollama");

        for id in ["agy", "codex"] {
            cfg.providers
                .iter_mut()
                .find(|p| p.id == id)
                .expect("cli")
                .cli_binary = Some("/bin/sh".into());
        }
        let _ = hydrate_and_autoselect(&mut cfg, false).await;
        assert_eq!(cfg.active_provider, "agy");
        assert_eq!(cfg.council.melchior, "agy");
        assert_eq!(cfg.council.balthasar, "codex");
        assert_eq!(cfg.council.casper, "ollama");
        server.abort();
    }
}

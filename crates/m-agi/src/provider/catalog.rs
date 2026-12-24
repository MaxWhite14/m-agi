//! Live model catalog discovery, pure response parsers, and JSON disk caching.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{self, AppConfig, ProviderProfile};
use crate::provider::{find_binary_in_path, http_api, probe_tcp_local};
use crate::{HttpWireFormat, ProviderCategory};

const NON_CHAT_MARKERS: &[&str] = &[
    "embed",
    "tts",
    "whisper",
    "moderation",
    "dall-e",
    "imagen",
    "veo",
    "rerank",
    "babbage",
    "davinci",
    "omni-moderation",
    "text-moderation",
    "audio-preview",
    "realtime-preview",
    "transcribe",
    "aqa",
];

/// Returns `true` when `id` is a non-empty, whitespace-free chat-capable model identifier.
pub fn is_chat_capable_model_id(id: &str) -> bool {
    let trimmed = id.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    !NON_CHAT_MARKERS.iter().any(|m| lower.contains(m))
}

fn push_unique(out: &mut Vec<String>, item: String) {
    if !out.iter().any(|x| x == &item) {
        out.push(item);
    }
}

/// Parses OpenAI `/models` JSON, sorting newest `created` first and filtering non-chat models.
pub fn parse_openai_models_json(val: &Value) -> Vec<String> {
    let Some(arr) = val["data"].as_array() else {
        return Vec::new();
    };
    let mut rows: Vec<(i64, String)> = arr
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str()?.trim();
            is_chat_capable_model_id(id).then(|| (item["created"].as_i64().unwrap_or(0), id.into()))
        })
        .collect();
    rows.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut out = Vec::new();
    for (_, id) in rows {
        push_unique(&mut out, id);
    }
    out
}

/// Parses Anthropic `/models` JSON, sorting newest `created_at` first and filtering non-chat models.
pub fn parse_anthropic_models_json(val: &Value) -> Vec<String> {
    let Some(arr) = val["data"].as_array() else {
        return Vec::new();
    };
    let mut rows: Vec<(&str, String)> = arr
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str()?.trim();
            let created_at = item["created_at"].as_str().unwrap_or("");
            is_chat_capable_model_id(id).then(|| (created_at, id.into()))
        })
        .collect();
    rows.sort_by(|a, b| b.0.cmp(a.0));
    let mut out = Vec::new();
    for (_, id) in rows {
        push_unique(&mut out, id);
    }
    out
}

/// Parses Gemini `/models` JSON, keeping `generateContent`-capable chat models.
pub fn parse_gemini_models_json(val: &Value) -> Vec<String> {
    let Some(arr) = val["models"].as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let supports_gen = item
            .get("supportedGenerationMethods")
            .and_then(|v| v.as_array())
            .is_none_or(|methods| {
                methods
                    .iter()
                    .any(|m| m.as_str() == Some("generateContent"))
            });
        if !supports_gen {
            continue;
        }
        let Some(name) = item["name"].as_str() else {
            continue;
        };
        let stripped = name.trim().strip_prefix("models/").unwrap_or(name.trim());
        if is_chat_capable_model_id(stripped) {
            push_unique(&mut out, stripped.to_string());
        }
    }
    out
}

fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

fn is_diagnostic_cli_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    line.is_empty()
        || lower.starts_with("agy-fin:")
        || lower.starts_with("usage:")
        || lower.starts_with("flags:")
        || lower.starts_with("available")
        || line.starts_with("---")
        || line.starts_with("===")
        || line == "MODEL"
        || line == "ID"
        || line.starts_with("MODEL ")
        || line.starts_with("MODEL\t")
        || line.starts_with("ID ")
        || line.starts_with("ID\t")
        || lower.starts_with("error:")
        || lower.starts_with("warning:")
        || line.chars().all(|c| matches!(c, '-' | '=' | ' ' | '\t'))
}

fn split_cli_columns(line: &str) -> Vec<&str> {
    let mut cols = Vec::new();
    let mut field_start = 0;
    let mut run_start: Option<usize> = None;
    let mut space_count = 0usize;
    let mut has_tab = false;

    for (idx, ch) in line.char_indices() {
        if ch == ' ' || ch == '\t' {
            if run_start.is_none() {
                run_start = Some(idx);
                space_count = 0;
                has_tab = false;
            }
            if ch == '\t' {
                has_tab = true;
            } else {
                space_count += 1;
            }
        } else if let Some(rs) = run_start.take() {
            if has_tab || space_count >= 2 {
                let col = line[field_start..rs].trim();
                if !col.is_empty() {
                    cols.push(col);
                }
                field_start = idx;
            }
        }
    }

    let tail = line[field_start..].trim();
    if !tail.is_empty() {
        cols.push(tail);
    }
    cols
}

fn looks_like_display_name(col: &str) -> bool {
    col.contains(' ') || col.contains('(')
}

/// Parses stdout from `<cli> models` for `agy`, `opencode`, or `hermes`.
pub fn parse_cli_models_output(provider_id: &str, stdout: &str) -> Vec<String> {
    let clean = strip_ansi(stdout);
    let mut out = Vec::new();
    for raw_line in clean.lines() {
        let line = raw_line.trim();
        if is_diagnostic_cli_line(line) {
            continue;
        }
        match provider_id {
            "opencode" => {
                for tok in line.split_whitespace() {
                    let t = tok.trim_matches(|c| matches!(c, ',' | ';' | '(' | ')' | '`'));
                    if t.contains('/')
                        && !t.starts_with('/')
                        && !t.starts_with("./")
                        && !t.starts_with("../")
                        && !t.ends_with('/')
                        && !t.contains("://")
                        && is_chat_capable_model_id(t)
                    {
                        push_unique(&mut out, t.to_string());
                    }
                }
            }
            "agy" => {
                let cols = split_cli_columns(line);
                let Some(col) = cols
                    .iter()
                    .copied()
                    .find(|c| looks_like_display_name(c))
                    .or_else(|| cols.first().copied())
                else {
                    continue;
                };
                if col.is_empty() || is_diagnostic_cli_line(col) {
                    continue;
                }
                let lower = col.to_ascii_lowercase();
                if !NON_CHAT_MARKERS.iter().any(|m| lower.contains(m)) {
                    push_unique(&mut out, col.to_string());
                }
            }
            _ => {
                if let Some(tok) = line.split_whitespace().next() {
                    if is_chat_capable_model_id(tok) {
                        push_unique(&mut out, tok.to_string());
                    }
                }
            }
        }
    }
    out
}

fn collect_models_dev_vendor(val: &Value, vendor_keys: &[&str], limit: usize) -> Vec<String> {
    let mut rows: Vec<(String, String)> = Vec::new();
    for &vk in vendor_keys {
        let Some(models_obj) = val[vk]["models"].as_object() else {
            continue;
        };
        for (key, m) in models_obj {
            if m.get("status").and_then(|v| v.as_str()) == Some("deprecated") {
                continue;
            }
            if let Some(out_mods) = m["modalities"]["output"].as_array() {
                if !out_mods.iter().any(|x| x.as_str() == Some("text")) {
                    continue;
                }
            }
            let id = m["id"].as_str().unwrap_or(key).trim();
            if !is_chat_capable_model_id(id) {
                continue;
            }
            let release_date = m["release_date"].as_str().unwrap_or("").to_string();
            rows.push((release_date, id.to_string()));
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut out = Vec::new();
    for (_, id) in rows {
        push_unique(&mut out, id);
        if out.len() >= limit {
            break;
        }
    }
    out
}

fn insert_for_targets(
    out: &mut BTreeMap<String, Vec<String>>,
    targets: &[&str],
    models: Vec<String>,
) {
    if models.is_empty() {
        return;
    }
    for &pid in targets {
        out.insert(pid.to_string(), models.clone());
    }
}

/// Parses `https://models.dev/api.json` into provider-keyed chat model lists.
pub fn parse_models_dev_registry(val: &Value) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    let openai = collect_models_dev_vendor(val, &["openai"], 24);
    let anthropic = collect_models_dev_vendor(val, &["anthropic"], 24);
    let google = collect_models_dev_vendor(val, &["google"], 24);
    let deepseek = collect_models_dev_vendor(val, &["deepseek"], 24);
    let kimi =
        collect_models_dev_vendor(val, &["moonshotai", "moonshotai-cn", "kimi-for-coding"], 24);
    let qwen = collect_models_dev_vendor(val, &["alibaba", "alibaba-cn", "qwen"], 24);
    let glm = collect_models_dev_vendor(val, &["zai", "zhipu", "zhipuai"], 24);

    insert_for_targets(&mut out, &["openai", "codex"], openai.clone());
    insert_for_targets(&mut out, &["anthropic", "claude"], anthropic.clone());
    insert_for_targets(&mut out, &["gemini-api", "gemini"], google.clone());
    insert_for_targets(&mut out, &["deepseek"], deepseek.clone());
    insert_for_targets(&mut out, &["kimi", "kimi-api"], kimi.clone());
    insert_for_targets(&mut out, &["qwen", "qwen-api"], qwen.clone());
    insert_for_targets(&mut out, &["glm", "zcode"], glm.clone());

    let mut combined = Vec::new();
    for (vendor, list) in [
        ("anthropic", &anthropic),
        ("openai", &openai),
        ("google", &google),
        ("deepseek", &deepseek),
        ("moonshotai", &kimi),
        ("alibaba", &qwen),
        ("qwen", &qwen),
        ("zai", &glm),
    ] {
        for id in list.iter().take(4) {
            push_unique(&mut combined, format!("{vendor}/{id}"));
        }
    }
    insert_for_targets(&mut out, &["openrouter", "opencode"], combined);
    out
}

/// Parses `https://openrouter.ai/api/v1/models` as a fallback public catalog.
pub fn parse_openrouter_public_catalog(val: &Value) -> BTreeMap<String, Vec<String>> {
    let Some(arr) = val["data"].as_array() else {
        return BTreeMap::new();
    };
    let mut rows: Vec<(i64, String)> = arr
        .iter()
        .filter_map(|item| {
            let id = item["id"].as_str()?.trim();
            is_chat_capable_model_id(id).then(|| (item["created"].as_i64().unwrap_or(0), id.into()))
        })
        .collect();
    rows.sort_by_key(|a| std::cmp::Reverse(a.0));

    let mut out = BTreeMap::new();
    let mut combined = Vec::new();
    let mut openai = Vec::new();
    let mut anthropic = Vec::new();
    let mut google = Vec::new();
    let mut deepseek = Vec::new();
    let mut kimi = Vec::new();
    let mut qwen = Vec::new();
    let mut glm = Vec::new();

    for (_, id) in rows {
        if id.contains('/') && combined.len() < 30 {
            push_unique(&mut combined, id.clone());
        }
        if let Some((vendor, slug)) = id.split_once('/') {
            if slug.contains(':') || slug.is_empty() {
                continue;
            }
            let bucket = match vendor {
                "openai" => Some(&mut openai),
                "anthropic" => Some(&mut anthropic),
                "google" => Some(&mut google),
                "deepseek" => Some(&mut deepseek),
                "moonshotai" => Some(&mut kimi),
                "qwen" => Some(&mut qwen),
                "z-ai" => Some(&mut glm),
                _ => None,
            };
            if let Some(vec) = bucket {
                if vec.len() < 20 {
                    push_unique(vec, slug.to_string());
                }
            }
        }
    }

    insert_for_targets(&mut out, &["openrouter", "opencode"], combined);
    insert_for_targets(&mut out, &["openai", "codex"], openai);
    insert_for_targets(&mut out, &["anthropic", "claude"], anthropic);
    insert_for_targets(&mut out, &["gemini-api", "gemini"], google);
    insert_for_targets(&mut out, &["deepseek"], deepseek);
    insert_for_targets(&mut out, &["kimi", "kimi-api"], kimi);
    insert_for_targets(&mut out, &["qwen", "qwen-api"], qwen);
    insert_for_targets(&mut out, &["glm", "zcode"], glm);
    out
}

/// Reads the active model configured in a local subscription CLI's config file under `$HOME`.
pub fn read_local_cli_configured_model(provider_id: &str) -> Option<String> {
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    match provider_id {
        "codex" => {
            let raw = fs::read_to_string(home.join(".codex/config.toml")).ok()?;
            let val: toml::Value = toml::from_str(&raw).ok()?;
            val.get("model")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
        }
        "claude" => read_json_model_field(&home.join(".claude/settings.json")),
        "gemini" => read_json_model_field(&home.join(".gemini/settings.json")),
        "zcode" => read_json_model_field(&home.join(".zcode/settings.json"))
            .or_else(|| read_json_model_field(&home.join(".zcode/config.json"))),
        _ => None,
    }
}

fn read_json_model_field(path: &PathBuf) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    val.get("model")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Persisted snapshot of discovered provider model lists on disk.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ModelCatalogCache {
    pub updated_unix_secs: u64,
    pub providers: BTreeMap<String, Vec<String>>,
}

/// Resolves the model catalog cache file path (`M_AGI_MODELS_CACHE`, XDG, or `$HOME`).
pub fn default_cache_path() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("M_AGI_MODELS_CACHE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(explicit));
    }
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(xdg).join("m-agi").join("models_cache.json"));
    }
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| {
            PathBuf::from(home)
                .join(".cache")
                .join("m-agi")
                .join("models_cache.json")
        })
}

/// Loads the cached live model catalog from disk if present and valid JSON.
pub fn load_cached_catalog() -> Option<ModelCatalogCache> {
    let path = default_cache_path()?;
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

/// Writes `providers` to the disk model catalog cache.
pub fn save_cached_catalog(providers: &BTreeMap<String, Vec<String>>) {
    let Some(path) = default_cache_path() else {
        return;
    };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let updated_unix_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let cache = ModelCatalogCache {
        updated_unix_secs,
        providers: providers.clone(),
    };
    if let Ok(body) = serde_json::to_string_pretty(&cache) {
        let _ = fs::write(path, body);
    }
}

async fn fetch_json_get(
    client: &reqwest::Client,
    url: &str,
    headers: &[(&str, &str)],
    bearer: Option<&str>,
) -> Option<Value> {
    let mut req = client.get(url);
    for &(k, v) in headers {
        req = req.header(k, v);
    }
    if let Some(tok) = bearer {
        req = req.bearer_auth(tok);
    }
    let resp = tokio::time::timeout(Duration::from_secs(5), req.send())
        .await
        .ok()?
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json::<Value>().await.ok()
}

async fn fetch_api_provider_models(
    client: &reqwest::Client,
    profile: &ProviderProfile,
) -> Option<(Vec<&'static str>, Vec<String>)> {
    let key = config::resolve_api_key(profile)?;
    let base = profile.base_url.as_deref()?.trim().trim_end_matches('/');
    if base.is_empty() {
        return None;
    }
    let wire = profile.wire_format.unwrap_or(HttpWireFormat::OpenAiCompat);
    match wire {
        HttpWireFormat::AnthropicMessages => {
            let val = fetch_json_get(
                client,
                &format!("{base}/models?limit=100"),
                &[("x-api-key", &key), ("anthropic-version", "2023-06-01")],
                None,
            )
            .await?;
            let models = parse_anthropic_models_json(&val);
            (!models.is_empty()).then_some((vec!["claude"], models))
        }
        HttpWireFormat::GeminiGenerateContent => {
            let val = fetch_json_get(
                client,
                &format!("{base}/models"),
                &[("x-goog-api-key", &key)],
                None,
            )
            .await?;
            let models = parse_gemini_models_json(&val);
            (!models.is_empty()).then_some((vec!["gemini"], models))
        }
        HttpWireFormat::OpenAiCompat => {
            let val = fetch_json_get(client, &format!("{base}/models"), &[], Some(&key)).await?;
            let models = parse_openai_models_json(&val);
            if models.is_empty() {
                return None;
            }
            let extra = match profile.id.as_str() {
                "openai" => vec!["codex"],
                "glm" => vec!["zcode"],
                "kimi-api" => vec!["kimi"],
                "qwen-api" => vec!["qwen"],
                _ => Vec::new(),
            };
            Some((extra, models))
        }
    }
}

async fn run_cli_models(bin_path: &std::path::Path, pid: &str) -> Vec<String> {
    let mut cmd = tokio::process::Command::new(bin_path);
    cmd.arg("models")
        .kill_on_drop(true)
        .env("M_AGI_SUBPROCESS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(Ok(output)) = tokio::time::timeout(Duration::from_secs(15), cmd.output()).await else {
        return Vec::new();
    };
    if output.stdout.is_empty() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_cli_models_output(pid, &stdout)
}

/// Discovers live model catalogs across public registries, configured APIs, CLIs, and local servers.
pub async fn fetch_live_model_catalogs(cfg: &AppConfig) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    if let Ok(client) = http_api::http_discovery_client(5) {
        let public = match fetch_json_get(&client, "https://models.dev/api.json", &[], None).await {
            Some(val) => {
                let parsed = parse_models_dev_registry(&val);
                if parsed.is_empty() {
                    None
                } else {
                    Some(parsed)
                }
            }
            None => None,
        };
        let public = match public {
            Some(map) => map,
            None => {
                match fetch_json_get(&client, "https://openrouter.ai/api/v1/models", &[], None)
                    .await
                {
                    Some(val) => parse_openrouter_public_catalog(&val),
                    None => BTreeMap::new(),
                }
            }
        };
        out.extend(public);

        for profile in cfg
            .providers
            .iter()
            .filter(|p| p.category == ProviderCategory::ApiToken)
        {
            if let Some((aliases, models)) = fetch_api_provider_models(&client, profile).await {
                out.insert(profile.id.clone(), models.clone());
                for alias in aliases {
                    out.insert(alias.to_string(), models.clone());
                }
            }
        }
    }

    for pid in ["agy", "opencode", "hermes"] {
        let bin_name = cfg
            .provider(pid)
            .and_then(|p| p.cli_binary.as_deref())
            .unwrap_or(pid);
        if let Some(bin_path) = find_binary_in_path(bin_name) {
            let models = run_cli_models(&bin_path, pid).await;
            if !models.is_empty() {
                out.insert(pid.to_string(), models);
            }
        }
    }

    for pid in ["codex", "claude", "gemini", "zcode"] {
        if let Some(configured) = read_local_cli_configured_model(pid) {
            let entry = out.entry(pid.to_string()).or_default();
            entry.retain(|m| m != &configured);
            entry.insert(0, configured);
        }
    }

    for profile in cfg
        .providers
        .iter()
        .filter(|p| p.category == ProviderCategory::LocalModel)
    {
        let Some(base_url) = profile.base_url.as_deref() else {
            continue;
        };
        if !probe_tcp_local(base_url, 40) {
            continue;
        }
        let Ok(Ok(models)) = tokio::time::timeout(
            Duration::from_millis(500),
            http_api::fetch_local_models(base_url),
        )
        .await
        else {
            continue;
        };
        let mut filtered = Vec::new();
        for m in models {
            if is_chat_capable_model_id(&m) {
                push_unique(&mut filtered, m);
            }
        }
        if !filtered.is_empty() {
            out.insert(profile.id.clone(), filtered);
        }
    }

    if !out.is_empty() {
        let mut merged = load_cached_catalog()
            .map(|c| c.providers)
            .unwrap_or_default();
        for (k, v) in &out {
            merged.insert(k.clone(), v.clone());
        }
        save_cached_catalog(&merged);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_openai_models_sorts_newest_and_filters_non_chat() {
        let payload = json!({
            "data": [
                {"id": "gpt-4o", "created": 1715000000},
                {"id": "text-embedding-3-large", "created": 1740000000},
                {"id": "whisper-1", "created": 1740000000},
                {"id": "tts-1", "created": 1740000000},
                {"id": "omni-moderation-latest", "created": 1740000000},
                {"id": "o3", "created": 1745000000},
                {"id": "gpt-4.1", "created": 1744000000},
                {"id": "o3", "created": 1745000000}
            ]
        });
        assert_eq!(
            parse_openai_models_json(&payload),
            ["o3", "gpt-4.1", "gpt-4o"]
        );
    }

    #[test]
    fn parse_anthropic_models_sorts_created_at_desc() {
        let payload = json!({
            "data": [
                {"id": "claude-3-5-haiku-latest", "created_at": "2024-10-22T00:00:00Z"},
                {"id": "claude-sonnet-4-5", "created_at": "2025-09-29T00:00:00Z"},
                {"id": "claude-opus-4-1", "created_at": "2025-08-05T00:00:00Z"}
            ]
        });
        assert_eq!(
            parse_anthropic_models_json(&payload),
            [
                "claude-sonnet-4-5",
                "claude-opus-4-1",
                "claude-3-5-haiku-latest"
            ]
        );
    }

    #[test]
    fn parse_gemini_models_strips_prefix_and_requires_generate_content() {
        let payload = json!({
            "models": [
                {
                    "name": "models/embedding-001",
                    "supportedGenerationMethods": ["embedContent"]
                },
                {
                    "name": "models/gemini-2.5-pro",
                    "supportedGenerationMethods": ["generateContent", "countTokens"]
                },
                {
                    "name": "models/gemini-2.5-flash"
                }
            ]
        });
        assert_eq!(
            parse_gemini_models_json(&payload),
            ["gemini-2.5-pro", "gemini-2.5-flash"]
        );
    }

    #[test]
    fn parse_models_dev_registry_maps_vendors_and_skips_deprecated_or_image_only() {
        let payload = json!({
            "openai": {
                "models": {
                    "o3": {"id": "o3", "release_date": "2025-04-16", "modalities": {"output": ["text"]}},
                    "old-gpt": {"id": "gpt-3.5-turbo", "release_date": "2023-03-01", "status": "deprecated", "modalities": {"output": ["text"]}},
                    "img-only": {"id": "gpt-image-1", "release_date": "2025-04-23", "modalities": {"output": ["image"]}}
                }
            },
            "anthropic": {
                "models": {
                    "claude-sonnet-4-5": {"id": "claude-sonnet-4-5", "release_date": "2025-09-29", "modalities": {"output": ["text"]}}
                }
            },
            "zai": {
                "models": {
                    "glm-4.5": {"id": "glm-4.5", "release_date": "2025-07-28", "modalities": {"output": ["text"]}}
                }
            }
        });
        let parsed = parse_models_dev_registry(&payload);
        assert_eq!(
            parsed.get("openai").map(Vec::as_slice),
            Some(["o3".into()].as_slice())
        );
        assert_eq!(
            parsed.get("codex").map(Vec::as_slice),
            Some(["o3".into()].as_slice())
        );
        assert_eq!(
            parsed.get("claude").map(Vec::as_slice),
            Some(["claude-sonnet-4-5".into()].as_slice())
        );
        assert_eq!(
            parsed.get("zcode").map(Vec::as_slice),
            Some(["glm-4.5".into()].as_slice())
        );
        assert_eq!(
            parsed.get("glm").map(Vec::as_slice),
            Some(["glm-4.5".into()].as_slice())
        );
        let opencode = parsed.get("opencode").expect("opencode");
        assert!(opencode.contains(&"openai/o3".to_string()));
        assert!(opencode.contains(&"anthropic/claude-sonnet-4-5".to_string()));
        assert!(opencode.contains(&"zai/glm-4.5".to_string()));
    }

    #[test]
    fn parse_models_dev_registry_populates_kimi_and_qwen_targets() {
        let payload = json!({
            "moonshotai": {
                "models": {
                    "kimi-k2.5": {"id": "kimi-k2.5", "release_date": "2026-01-20", "modalities": {"output": ["text"]}}
                }
            },
            "kimi-for-coding": {
                "models": {
                    "kimi-k2-thinking": {"id": "kimi-k2-thinking", "release_date": "2025-11-06", "modalities": {"output": ["text"]}}
                }
            },
            "alibaba": {
                "models": {
                    "qwen3-coder-plus": {"id": "qwen3-coder-plus", "release_date": "2025-07-22", "modalities": {"output": ["text"]}}
                }
            },
            "qwen": {
                "models": {
                    "qwen-max": {"id": "qwen-max", "release_date": "2025-01-28", "modalities": {"output": ["text"]}}
                }
            }
        });
        let parsed = parse_models_dev_registry(&payload);
        let expected_kimi = ["kimi-k2.5".to_string(), "kimi-k2-thinking".to_string()];
        assert_eq!(
            parsed.get("kimi").map(Vec::as_slice),
            Some(expected_kimi.as_slice())
        );
        assert_eq!(
            parsed.get("kimi-api").map(Vec::as_slice),
            Some(expected_kimi.as_slice())
        );

        let expected_qwen = ["qwen3-coder-plus".to_string(), "qwen-max".to_string()];
        assert_eq!(
            parsed.get("qwen").map(Vec::as_slice),
            Some(expected_qwen.as_slice())
        );
        assert_eq!(
            parsed.get("qwen-api").map(Vec::as_slice),
            Some(expected_qwen.as_slice())
        );

        let opencode = parsed.get("opencode").expect("opencode");
        assert!(opencode.contains(&"moonshotai/kimi-k2.5".to_string()));
        assert!(opencode.contains(&"alibaba/qwen3-coder-plus".to_string()));
    }

    #[test]
    fn parse_cli_models_output_handles_agy_and_opencode() {
        let agy_out = "\x1b[32magy-fin: connected\x1b[0m\nUsage: agy models\nMODEL                ID\n-------------------  ----\npro\nGemini Neon (High)   neon-high\nflash\n";
        assert_eq!(
            parse_cli_models_output("agy", agy_out),
            ["pro", "Gemini Neon (High)", "flash"]
        );

        let oc_out = "Available models:\nanthropic/claude-sonnet-4.5\nopenai/o3\nopenai/text-embedding-3-small\nhttps://example.com/ignore\n";
        assert_eq!(
            parse_cli_models_output("opencode", oc_out),
            ["anthropic/claude-sonnet-4.5", "openai/o3"]
        );
    }

    #[test]
    fn parse_cli_models_output_extracts_agy_display_names_from_id_first_table() {
        let agy_out = "\
gemini-4-neon-high            Gemini Neon (High)
gemini-4-carbon-high          Gemini Carbon (High)
gemini-helium-high            Gemini Helium (High)
gemini-helium-xhigh           Gemini Helium (XHigh)
gemini-pro-orchestrator       Orchestrator (Carbon)
claude-opus-5-5-medium        Claude Opus 5.5 (Medium)
";
        let models = parse_cli_models_output("agy", agy_out);
        assert_eq!(
            models,
            [
                "Gemini Neon (High)",
                "Gemini Carbon (High)",
                "Gemini Helium (High)",
                "Gemini Helium (XHigh)",
                "Orchestrator (Carbon)",
                "Claude Opus 5.5 (Medium)",
            ]
        );
        assert!(!models.contains(&"gemini-helium-high".to_string()));
    }

    #[test]
    fn cache_round_trip_and_apply_live_models_preserves_custom_selection() {
        let path =
            std::env::temp_dir().join(format!("m_agi_models_cache_{}.json", std::process::id()));
        std::env::set_var("M_AGI_MODELS_CACHE", &path);

        let mut providers = BTreeMap::new();
        providers.insert(
            "openai".to_string(),
            vec!["gpt-4.1".to_string(), "o3".to_string()],
        );
        providers.insert("ollama".to_string(), vec!["llama3.3:70b".to_string()]);
        save_cached_catalog(&providers);

        let loaded = load_cached_catalog().expect("loaded cache");
        let _ = fs::remove_file(&path);
        std::env::remove_var("M_AGI_MODELS_CACHE");
        assert_eq!(loaded.providers, providers);

        let mut cfg = AppConfig::default_with_presets();
        cfg.select_provider_model("ollama", "my-custom-finetune:7b");
        let updated = cfg.apply_live_models(&loaded.providers);
        assert_eq!(updated, 2);
        assert_eq!(
            cfg.provider("ollama").expect("ollama").model,
            "my-custom-finetune:7b"
        );
        assert_eq!(
            cfg.provider("ollama").expect("ollama").available_models,
            ["llama3.3:70b", "my-custom-finetune:7b"]
        );
        assert_eq!(
            cfg.provider("openai").expect("openai").available_models,
            ["gpt-4.1", "o3"]
        );
    }
}

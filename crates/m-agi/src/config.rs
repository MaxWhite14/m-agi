//! Provider registry, MAGI council routing, and TOML config persistence.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{CliProtocol, HttpWireFormat, ProviderCategory};

/// Configuration entry for a subscription CLI, cloud API, or local endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderProfile {
    pub id: String,
    pub label: String,
    pub category: ProviderCategory,
    #[serde(default)]
    pub cli_binary: Option<String>,
    #[serde(default)]
    pub cli_args: Vec<String>,
    #[serde(default)]
    pub cli_protocol: Option<CliProtocol>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub wire_format: Option<HttpWireFormat>,
    pub model: String,
    #[serde(default)]
    pub available_models: Vec<String>,
    pub context_window: usize,
}

/// Provider IDs assigned to each of the three MAGI consensus nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CouncilRouting {
    pub melchior: String,
    pub balthasar: String,
    pub casper: String,
}

/// Optional per-role provider overrides for orchestration workers; empty inherits HEAD.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerRouting {
    #[serde(default)]
    pub orchestrator: String,
    #[serde(default)]
    pub scout: String,
    #[serde(default)]
    pub developer: String,
    #[serde(default)]
    pub checker: String,
    #[serde(default)]
    pub reviewer: String,
}

/// Logical orchestration roles configurable across HEAD, workers, and MAGI nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OrchestrationRole {
    Head,
    Orchestrator,
    Scout,
    Developer,
    Checker,
    Reviewer,
    Melchior,
    Balthasar,
    Casper,
}

impl OrchestrationRole {
    /// All orchestration roles in UI and routing display order.
    pub const ALL: [Self; 9] = [
        Self::Head,
        Self::Orchestrator,
        Self::Scout,
        Self::Developer,
        Self::Checker,
        Self::Reviewer,
        Self::Melchior,
        Self::Balthasar,
        Self::Casper,
    ];

    /// Short uppercase identifier for display in headers and routing tables.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Head => "HEAD",
            Self::Orchestrator => "ORCHESTRATOR",
            Self::Scout => "SCOUT",
            Self::Developer => "DEVELOPER",
            Self::Checker => "CHECKER",
            Self::Reviewer => "REVIEWER",
            Self::Melchior => "MELCHIOR-1",
            Self::Balthasar => "BALTHASAR-2",
            Self::Casper => "CASPER-3",
        }
    }

    /// Concise role summary shown in the routing selector (localized via active UI language).
    pub fn description_ru(self) -> &'static str {
        match self {
            Self::Head => crate::i18n::tr(
                "Head: leads the dialogue, plans, and accepts the result",
                "Голова: ведёт диалог, планирует и принимает итог",
            ),
            Self::Orchestrator => crate::i18n::tr(
                "Orchestrator: splits the task into atoms and dispatches workers",
                "Оркестратор: режет задачу на атомы и раздаёт воркерам",
            ),
            Self::Scout => crate::i18n::tr(
                "Scout: searches code and web, gathers path:line facts",
                "Разведчик: поиск по коду и вебу, факты с path:line",
            ),
            Self::Developer => crate::i18n::tr(
                "Developer: implements one brief in its assigned files",
                "Разработчик: реализует один бриф в своём наборе файлов",
            ),
            Self::Checker => crate::i18n::tr(
                "Checker: runs verification checks and emits Passed/Failed",
                "Чекер: запускает проверки и выносит Passed/Failed",
            ),
            Self::Reviewer => crate::i18n::tr(
                "Reviewer: independent review of the final diff",
                "Ревьюер: независимое ревью итогового диффа",
            ),
            Self::Melchior => crate::i18n::tr(
                "MAGI node: correctness, invariants, and edge cases",
                "Узел MAGI: корректность, инварианты и граничные случаи",
            ),
            Self::Balthasar => crate::i18n::tr(
                "MAGI node: security, risks, and resilience",
                "Узел MAGI: безопасность, риски и устойчивость",
            ),
            Self::Casper => crate::i18n::tr(
                "MAGI node: simplicity, YAGNI, and maintenance cost",
                "Узел MAGI: простота, YAGNI и цена поддержки",
            ),
        }
    }

    /// Concise role summary shown in the routing selector.
    pub fn description(self) -> &'static str {
        self.description_ru()
    }
}

fn default_theme_id() -> String {
    "nerv".to_string()
}

fn default_lang_id() -> String {
    crate::i18n::DEFAULT_LANG_ID.to_string()
}

/// Root user configuration persisted to `providers.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    pub active_provider: String,
    #[serde(default = "default_theme_id")]
    pub theme: String,
    #[serde(default = "default_lang_id")]
    pub language: String,
    pub council: CouncilRouting,
    #[serde(default)]
    pub roles: WorkerRouting,
    pub providers: Vec<ProviderProfile>,
    #[serde(default)]
    pub shortcuts: std::collections::BTreeMap<String, String>,
}

fn cli_preset(
    id: &str,
    label: &str,
    binary: &str,
    args: &[&str],
    protocol: CliProtocol,
    models: (&str, &[&str]),
    context_window: usize,
) -> ProviderProfile {
    ProviderProfile {
        id: id.to_string(),
        label: label.to_string(),
        category: ProviderCategory::SubscriptionCli,
        cli_binary: Some(binary.to_string()),
        cli_args: args.iter().map(|s| (*s).to_string()).collect(),
        cli_protocol: Some(protocol),
        base_url: None,
        api_key_env: None,
        wire_format: None,
        model: models.0.to_string(),
        available_models: models.1.iter().map(|s| (*s).to_string()).collect(),
        context_window,
    }
}

fn api_preset(
    id: &str,
    label: &str,
    base_url: &str,
    api_key_env: &str,
    wire_format: HttpWireFormat,
    models: (&str, &[&str]),
    context_window: usize,
) -> ProviderProfile {
    ProviderProfile {
        id: id.to_string(),
        label: label.to_string(),
        category: ProviderCategory::ApiToken,
        cli_binary: None,
        cli_args: Vec::new(),
        cli_protocol: None,
        base_url: Some(base_url.to_string()),
        api_key_env: Some(api_key_env.to_string()),
        wire_format: Some(wire_format),
        model: models.0.to_string(),
        available_models: models.1.iter().map(|s| (*s).to_string()).collect(),
        context_window,
    }
}

fn local_preset(
    id: &str,
    label: &str,
    base_url: &str,
    model: &str,
    context_window: usize,
) -> ProviderProfile {
    ProviderProfile {
        id: id.to_string(),
        label: label.to_string(),
        category: ProviderCategory::LocalModel,
        cli_binary: None,
        cli_args: Vec::new(),
        cli_protocol: None,
        base_url: Some(base_url.to_string()),
        api_key_env: None,
        wire_format: Some(HttpWireFormat::OpenAiCompat),
        model: model.to_string(),
        available_models: vec![model.to_string()],
        context_window,
    }
}

/// Applies `model` to `profile`, recording it in `available_models` and updating CLI model flags.
pub fn apply_model_to_profile(profile: &mut ProviderProfile, model: &str) {
    profile.model = model.to_string();
    if !profile.available_models.iter().any(|m| m == model) {
        profile.available_models.push(model.to_string());
    }
    if profile.category != ProviderCategory::SubscriptionCli {
        return;
    }
    match profile.id.as_str() {
        "agy" => {
            profile.cli_args = if model == "pro" {
                [
                    "--output-format",
                    "stream-json",
                    "--disable-slash-commands",
                    "-p={prompt}",
                ]
                .into_iter()
                .map(String::from)
                .collect()
            } else {
                [
                    "--model",
                    model,
                    "--output-format",
                    "stream-json",
                    "--disable-slash-commands",
                    "-p={prompt}",
                ]
                .into_iter()
                .map(String::from)
                .collect()
            };
        }
        "codex" => {
            profile.cli_args = if model.is_empty() || model == "default" {
                ["exec", "--skip-git-repo-check", "--json", "-"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            } else {
                ["exec", "-m", model, "--skip-git-repo-check", "--json", "-"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            };
        }
        "claude" => {
            profile.cli_args = [
                "-p",
                "--model",
                model,
                "--verbose",
                "--output-format",
                "stream-json",
            ]
            .into_iter()
            .map(String::from)
            .collect();
        }
        "gemini" => {
            profile.cli_args = if model.trim().is_empty() {
                vec!["--acp".into()]
            } else {
                vec!["-m".into(), model.into(), "--acp".into()]
            };
        }
        "kimi" | "qwen" => {
            profile.cli_args = if model.is_empty() {
                ["-p", "{prompt}", "--output-format", "stream-json"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            } else {
                [
                    "-m",
                    model,
                    "-p",
                    "{prompt}",
                    "--output-format",
                    "stream-json",
                ]
                .into_iter()
                .map(String::from)
                .collect()
            };
        }
        _ => {}
    }
}

impl AppConfig {
    /// Builds the default provider catalog covering CLIs, cloud APIs, and local servers.
    pub fn default_with_presets() -> Self {
        let providers = vec![
            cli_preset(
                "agy",
                "Antigravity CLI",
                "agy",
                &[
                    "--output-format",
                    "stream-json",
                    "--disable-slash-commands",
                    "-p={prompt}",
                ],
                CliProtocol::AgyStreamJson,
                (
                    "pro",
                    &[
                        "pro",
                        "flash",
                        "flash_lite",
                        "Gemini Neon (High)",
                        "Gemini Neon (XHigh)",
                        "Gemini Carbon (High)",
                        "Gemini Carbon (Medium)",
                        "Gemini Hydrogen (High)",
                        "Gemini Helium (High)",
                        "Orchestrator (Neon)",
                        "Orchestrator (Carbon)",
                    ],
                ),
                1_000_000,
            ),
            cli_preset(
                "codex",
                "Codex CLI",
                "codex",
                &["exec", "-m", "o3", "--skip-git-repo-check", "--json", "-"],
                CliProtocol::CodexJson,
                (
                    "o3",
                    &["o3", "o4-mini", "gpt-4.1", "gpt-4.1-mini", "gpt-4o"],
                ),
                200_000,
            ),
            cli_preset(
                "zcode",
                "ZCode CLI (GLM)",
                "zcode",
                &["-p", "{prompt}", "--output-format", "stream-json"],
                CliProtocol::ZcodeStreamJson,
                (
                    "glm-4.5",
                    &["glm-4.5", "glm-4.5-air", "glm-4-plus", "glm-z1-air"],
                ),
                128_000,
            ),
            cli_preset(
                "claude",
                "Claude Code CLI",
                "claude",
                &["-p", "--verbose", "--output-format", "stream-json"],
                CliProtocol::ClaudeStreamJson,
                (
                    "claude-sonnet-4-5",
                    &[
                        "claude-sonnet-4-5",
                        "claude-opus-4-1",
                        "claude-3-7-sonnet-latest",
                        "claude-3-5-haiku-latest",
                    ],
                ),
                200_000,
            ),
            cli_preset(
                "opencode",
                "OpenCode CLI",
                "opencode",
                &["acp"],
                CliProtocol::AcpStdio,
                (
                    "anthropic/claude-sonnet-4.5",
                    &[
                        "anthropic/claude-sonnet-4.5",
                        "openai/o3",
                        "openai/gpt-4.1",
                        "google/gemini-2.5-pro",
                        "deepseek/deepseek-r1",
                        "qwen/qwen3-coder",
                    ],
                ),
                200_000,
            ),
            cli_preset(
                "gemini",
                "Gemini CLI",
                "gemini",
                &["--acp"],
                CliProtocol::AcpStdio,
                (
                    "gemini-2.5-pro",
                    &[
                        "gemini-2.5-pro",
                        "gemini-2.5-flash",
                        "gemini-2.5-flash-lite",
                    ],
                ),
                1_000_000,
            ),
            cli_preset(
                "hermes",
                "Hermes CLI",
                "hermes",
                &[],
                CliProtocol::PlainCli,
                (
                    "hermes-default",
                    &["hermes-3-llama-3.1-405b", "hermes-default"],
                ),
                128_000,
            ),
            cli_preset(
                "kimi",
                "Kimi Code CLI",
                "kimi",
                &["-p", "{prompt}", "--output-format", "stream-json"],
                CliProtocol::ZcodeStreamJson,
                (
                    "kimi-k2.5",
                    &["kimi-k2.5", "kimi-k2-thinking", "kimi-k2-turbo-preview"],
                ),
                256_000,
            ),
            cli_preset(
                "qwen",
                "Qwen Code CLI",
                "qwen",
                &["-p", "{prompt}", "--output-format", "stream-json"],
                CliProtocol::ZcodeStreamJson,
                (
                    "qwen3-coder-plus",
                    &["qwen3-coder-plus", "qwen-plus", "qwen-max", "qwen-flash"],
                ),
                256_000,
            ),
            api_preset(
                "openrouter",
                "OpenRouter API",
                "https://openrouter.ai/api/v1",
                "OPENROUTER_API_KEY",
                HttpWireFormat::OpenAiCompat,
                (
                    "anthropic/claude-sonnet-4.5",
                    &[
                        "anthropic/claude-sonnet-4.5",
                        "openai/o3",
                        "openai/gpt-4.1",
                        "google/gemini-2.5-pro",
                        "deepseek/deepseek-r1",
                        "qwen/qwen3-coder",
                    ],
                ),
                200_000,
            ),
            api_preset(
                "openai",
                "OpenAI API",
                "https://api.openai.com/v1",
                "OPENAI_API_KEY",
                HttpWireFormat::OpenAiCompat,
                (
                    "o3",
                    &["o3", "o4-mini", "gpt-4.1", "gpt-4.1-mini", "gpt-4o"],
                ),
                200_000,
            ),
            api_preset(
                "anthropic",
                "Anthropic API",
                "https://api.anthropic.com/v1",
                "ANTHROPIC_API_KEY",
                HttpWireFormat::AnthropicMessages,
                (
                    "claude-sonnet-4-5",
                    &[
                        "claude-sonnet-4-5",
                        "claude-opus-4-1",
                        "claude-3-7-sonnet-latest",
                        "claude-3-5-haiku-latest",
                    ],
                ),
                200_000,
            ),
            api_preset(
                "gemini-api",
                "Gemini API",
                "https://generativelanguage.googleapis.com/v1beta",
                "GEMINI_API_KEY",
                HttpWireFormat::GeminiGenerateContent,
                (
                    "gemini-2.5-pro",
                    &[
                        "gemini-2.5-pro",
                        "gemini-2.5-flash",
                        "gemini-2.5-flash-lite",
                    ],
                ),
                1_000_000,
            ),
            api_preset(
                "deepseek",
                "DeepSeek API",
                "https://api.deepseek.com/v1",
                "DEEPSEEK_API_KEY",
                HttpWireFormat::OpenAiCompat,
                ("deepseek-reasoner", &["deepseek-reasoner", "deepseek-chat"]),
                128_000,
            ),
            api_preset(
                "glm",
                "GLM (Z.AI / Zhipu) API",
                "https://api.z.ai/api/paas/v4",
                "ZHIPU_API_KEY",
                HttpWireFormat::OpenAiCompat,
                (
                    "glm-4.5",
                    &["glm-4.5", "glm-4.5-air", "glm-4-plus", "glm-z1-air"],
                ),
                128_000,
            ),
            api_preset(
                "kimi-api",
                "Kimi (Moonshot) API",
                "https://api.moonshot.ai/v1",
                "MOONSHOT_API_KEY",
                HttpWireFormat::OpenAiCompat,
                (
                    "kimi-k2.5",
                    &[
                        "kimi-k2.5",
                        "kimi-k2-thinking",
                        "kimi-k2-turbo-preview",
                        "moonshot-v1-128k",
                    ],
                ),
                256_000,
            ),
            api_preset(
                "qwen-api",
                "Qwen (DashScope) API",
                "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
                "DASHSCOPE_API_KEY",
                HttpWireFormat::OpenAiCompat,
                (
                    "qwen3-coder-plus",
                    &[
                        "qwen3-coder-plus",
                        "qwen-plus",
                        "qwen-max",
                        "qwen-flash",
                        "qwq-32b",
                    ],
                ),
                256_000,
            ),
            local_preset(
                "ollama",
                "Ollama Local",
                "http://127.0.0.1:11434/v1",
                "qwen2.5-coder:32b",
                65_536,
            ),
            local_preset(
                "vllm",
                "vLLM Local",
                "http://127.0.0.1:8000/v1",
                "default",
                128_000,
            ),
            local_preset(
                "triton",
                "NVIDIA Triton Local",
                "http://127.0.0.1:8000/v1",
                "ensemble",
                65_536,
            ),
            local_preset(
                "llamacpp",
                "llama.cpp Server",
                "http://127.0.0.1:8080/v1",
                "local-gguf",
                32_768,
            ),
        ];
        Self {
            active_provider: "agy".to_string(),
            theme: default_theme_id(),
            language: default_lang_id(),
            council: CouncilRouting {
                melchior: "agy".to_string(),
                balthasar: "codex".to_string(),
                casper: "zcode".to_string(),
            },
            roles: WorkerRouting::default(),
            providers,
            shortcuts: std::collections::BTreeMap::new(),
        }
    }

    /// Removes synthetic split presets, folds custom models into base `available_models`,
    /// backfills missing presets/models, and repairs legacy CLI flags.
    pub fn upgrade_legacy_presets(&mut self) {
        let had_agy = self.providers.iter().any(|p| p.id == "agy");
        let defaults = Self::default_with_presets();

        let is_legacy_split = |id: &str| -> Option<String> {
            match id {
                "agy-carbon" | "agy-flash" | "agy-acp" => Some("agy".to_string()),
                _ => id.split_once(':').and_then(|(base, _)| {
                    (base == "ollama" || defaults.providers.iter().any(|d| d.id == base))
                        .then(|| base.to_string())
                }),
            }
        };

        let mut folded_models: Vec<(String, String)> = Vec::new();
        for p in &self.providers {
            if let Some(base) = is_legacy_split(&p.id) {
                let model = if p.model.trim().is_empty() {
                    p.id.split_once(':')
                        .map(|(_, m)| m.to_string())
                        .unwrap_or_default()
                } else {
                    p.model.clone()
                };
                if !model.is_empty() {
                    folded_models.push((base.clone(), model));
                }
                for m in &p.available_models {
                    if !m.trim().is_empty() {
                        folded_models.push((base.clone(), m.clone()));
                    }
                }
            }
        }
        self.providers.retain(|p| is_legacy_split(&p.id).is_none());

        let mut missing_agy = Vec::new();
        let mut missing_other = Vec::new();
        for def in &defaults.providers {
            if !self.providers.iter().any(|p| p.id == def.id) {
                if def.id == "agy" {
                    missing_agy.push(def.clone());
                } else {
                    missing_other.push(def.clone());
                }
            }
        }
        if !missing_agy.is_empty() {
            self.providers.splice(0..0, missing_agy);
        }
        self.providers.extend(missing_other);

        const STALE_MODELS: &[&str] = &[
            "gpt-5.4",
            "gpt-5.4-mini",
            "claude-opus-4-6",
            "claude-sonnet-4-6",
            "glm-4.7",
            "glm-5",
            "openai/gpt-5.4",
            "anthropic/claude-sonnet-4-6",
        ];

        for p in &mut self.providers {
            p.available_models
                .retain(|m| !STALE_MODELS.contains(&m.as_str()));
            if STALE_MODELS.contains(&p.model.as_str()) {
                p.model = match p.id.as_str() {
                    "codex" | "openai" => "o3".to_string(),
                    "claude" | "anthropic" => "claude-sonnet-4-5".to_string(),
                    "zcode" | "glm" => "glm-4.5".to_string(),
                    "openrouter" | "opencode" => "anthropic/claude-sonnet-4.5".to_string(),
                    _ => defaults
                        .providers
                        .iter()
                        .find(|d| d.id == p.id)
                        .map(|d| d.model.clone())
                        .unwrap_or_default(),
                };
            }
            for (base, model) in &folded_models {
                if base == &p.id
                    && !STALE_MODELS.contains(&model.as_str())
                    && !p.available_models.iter().any(|m| m == model)
                {
                    p.available_models.push(model.clone());
                }
            }
            if p.available_models.is_empty() {
                if let Some(def) = defaults.providers.iter().find(|d| d.id == p.id) {
                    p.available_models = def.available_models.clone();
                }
            }
            if !p.model.trim().is_empty() && !p.available_models.iter().any(|m| m == &p.model) {
                p.available_models.push(p.model.clone());
            }
            match p.id.as_str() {
                "claude" => {
                    if p.cli_args == ["-p", "--output-format", "stream-json"] {
                        p.cli_args = ["-p", "--verbose", "--output-format", "stream-json"]
                            .into_iter()
                            .map(String::from)
                            .collect();
                    }
                }
                "codex" if p.cli_args == ["exec", "--json"] => {
                    p.cli_args = ["exec", "--skip-git-repo-check", "--json", "-"]
                        .into_iter()
                        .map(String::from)
                        .collect();
                }
                "zcode" => {
                    if p.cli_args.is_empty() || p.cli_args == ["-p", "{prompt}"] {
                        p.cli_args = ["-p", "{prompt}", "--output-format", "stream-json"]
                            .into_iter()
                            .map(String::from)
                            .collect();
                    }
                    if matches!(p.cli_protocol, None | Some(CliProtocol::PlainCli)) {
                        p.cli_protocol = Some(CliProtocol::ZcodeStreamJson);
                    }
                }
                "gemini" => {
                    let needs_upgrade =
                        matches!(p.cli_protocol, None | Some(CliProtocol::PlainCli))
                            || p.cli_args.is_empty()
                            || p.cli_args.iter().any(|a| a == "-p" || a == "{prompt}");
                    if needs_upgrade {
                        let legacy_model = p
                            .cli_args
                            .windows(2)
                            .find_map(|w| {
                                (w[0] == "-m" || w[0] == "--model")
                                    .then(|| w[1].trim())
                                    .filter(|m| !m.is_empty())
                            })
                            .map(str::to_string);
                        p.cli_args = match legacy_model {
                            Some(m) => vec!["-m".into(), m, "--acp".into()],
                            None => vec!["--acp".into()],
                        };
                        p.cli_protocol = Some(CliProtocol::AcpStdio);
                    }
                }
                _ => {}
            }
        }

        let rewrite_spec = |spec: &mut String| match spec.as_str() {
            "agy-carbon" => *spec = "agy@Gemini Carbon (High)".to_string(),
            "agy-flash" => *spec = "agy@flash".to_string(),
            "agy-acp" => *spec = "agy".to_string(),
            other => {
                if let Some((base, model)) = other.split_once(':') {
                    if base == "ollama" || defaults.providers.iter().any(|d| d.id == base) {
                        *spec = format!("{base}@{model}");
                    }
                }
            }
        };
        rewrite_spec(&mut self.active_provider);
        rewrite_spec(&mut self.council.melchior);
        rewrite_spec(&mut self.council.balthasar);
        rewrite_spec(&mut self.council.casper);
        rewrite_spec(&mut self.roles.orchestrator);
        rewrite_spec(&mut self.roles.scout);
        rewrite_spec(&mut self.roles.developer);
        rewrite_spec(&mut self.roles.checker);
        rewrite_spec(&mut self.roles.reviewer);

        if !had_agy {
            if self.active_provider == "claude" {
                self.active_provider = "agy".to_string();
            }
            if self.council.melchior == "claude" {
                self.council.melchior = "agy".to_string();
            }
            if self.council.casper == "gemini" {
                self.council.casper = "zcode".to_string();
            }
        }
    }

    /// Loads and parses a `providers.toml` configuration file from disk.
    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("failed to read config {}: {e}", path.display()))?;
        let mut cfg: Self = toml::from_str(&raw)
            .map_err(|e| format!("failed to parse TOML config {}: {e}", path.display()))?;
        cfg.upgrade_legacy_presets();
        Ok(cfg)
    }

    /// Resolves the default `providers.toml` path from `M_AGI_CONFIG`, XDG, or `$HOME`.
    pub fn default_config_path() -> Option<PathBuf> {
        if let Some(explicit) = std::env::var_os("M_AGI_CONFIG").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(explicit));
        }
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
            return Some(PathBuf::from(xdg).join("m-agi").join("providers.toml"));
        }
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join(".config")
                    .join("m-agi")
                    .join("providers.toml")
            })
    }

    /// Loads the default config file if present, returning `(config, from_disk_config)`.
    pub fn load_default_with_origin() -> Result<(Self, bool), String> {
        match Self::default_config_path() {
            Some(path) if path.is_file() => Ok((Self::load_from_path(&path)?, true)),
            _ => Ok((Self::default_with_presets(), false)),
        }
    }

    /// Loads the default config file if present, otherwise returns preset defaults.
    pub fn load_default() -> Result<Self, String> {
        Self::load_default_with_origin().map(|(cfg, _)| cfg)
    }

    /// Writes configuration as TOML, storing only env-var names rather than raw secrets.
    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create config dir {}: {e}", parent.display()))?;
        }
        let body =
            toml::to_string_pretty(self).map_err(|e| format!("failed to serialize config: {e}"))?;
        fs::write(path, body).map_err(|e| format!("failed to write config {}: {e}", path.display()))
    }

    /// Looks up a configured provider profile by its identifier.
    pub fn provider(&self, id: &str) -> Option<&ProviderProfile> {
        self.providers.iter().find(|p| p.id == id)
    }

    /// Selects `model` on `provider_id`, updating `available_models` and CLI model args.
    pub fn select_provider_model(&mut self, provider_id: &str, model: &str) -> bool {
        let Some(profile) = self.providers.iter_mut().find(|p| p.id == provider_id) else {
            return false;
        };
        apply_model_to_profile(profile, model);
        true
    }

    /// Updates `base_url` for `provider_id`; returns `false` if `base_url` is empty or provider is missing.
    pub fn set_provider_base_url(&mut self, provider_id: &str, base_url: &str) -> bool {
        let trimmed = base_url.trim();
        if trimmed.is_empty() {
            return false;
        }
        let Some(profile) = self.providers.iter_mut().find(|p| p.id == provider_id) else {
            return false;
        };
        profile.base_url = Some(trimmed.to_string());
        true
    }

    /// Merges discovered live models into configured provider profiles, preserving custom models.
    pub fn apply_live_models(
        &mut self,
        discovered: &std::collections::BTreeMap<String, Vec<String>>,
    ) -> usize {
        let defaults = Self::default_with_presets();
        let mut updated = 0usize;
        for (pid, live_list) in discovered {
            if live_list.is_empty() {
                continue;
            }
            let Some(profile) = self.providers.iter_mut().find(|p| p.id == *pid) else {
                continue;
            };
            let mut deduped = Vec::new();
            for m in live_list {
                let t = m.trim();
                if !t.is_empty() && !deduped.iter().any(|x| x == t) {
                    deduped.push(t.to_string());
                }
            }
            if deduped.is_empty() {
                continue;
            }
            if !profile.model.trim().is_empty() && !deduped.iter().any(|m| m == &profile.model) {
                let is_baseline_default = defaults.provider(pid).is_some_and(|def| {
                    def.model == profile.model
                        || def.available_models.iter().any(|m| m == &profile.model)
                });
                if is_baseline_default {
                    apply_model_to_profile(profile, &deduped[0]);
                } else {
                    deduped.push(profile.model.clone());
                }
            } else if profile.model.trim().is_empty() {
                apply_model_to_profile(profile, &deduped[0]);
            }
            profile.available_models = deduped;
            updated += 1;
        }
        updated
    }

    /// Resolves a provider spec such as `"agy"`, `"agy@Gemini Carbon (High)"`, `"ollama:qwen3.8-35b"`,
    /// or legacy `"agy-carbon"` / `"agy-flash"` / `"agy-acp"` into a runnable `ProviderProfile`.
    pub fn resolve_provider_spec(&self, spec: &str) -> Option<ProviderProfile> {
        if let Some(exact) = self.provider(spec) {
            return Some(exact.clone());
        }
        match spec {
            "agy-carbon" => {
                let mut p = self.provider("agy")?.clone();
                apply_model_to_profile(&mut p, "Gemini Carbon (High)");
                return Some(p);
            }
            "agy-flash" => {
                let mut p = self.provider("agy")?.clone();
                apply_model_to_profile(&mut p, "flash");
                return Some(p);
            }
            "agy-acp" => {
                let mut p = self.provider("agy")?.clone();
                p.cli_args = vec!["acp".to_string()];
                p.cli_protocol = Some(CliProtocol::AcpStdio);
                return Some(p);
            }
            _ => {}
        }
        if let Some((base, model)) = spec.split_once('@') {
            let mut p = self.provider(base.trim())?.clone();
            let m = model.trim();
            if !m.is_empty() {
                apply_model_to_profile(&mut p, m);
            }
            return Some(p);
        }
        if let Some((base, model)) = spec.split_once(':') {
            let mut p = self.provider(base.trim())?.clone();
            let m = model.trim();
            if !m.is_empty() {
                apply_model_to_profile(&mut p, m);
            }
            return Some(p);
        }
        None
    }

    fn worker_field(&self, role: OrchestrationRole) -> Option<&str> {
        match role {
            OrchestrationRole::Orchestrator => Some(&self.roles.orchestrator),
            OrchestrationRole::Scout => Some(&self.roles.scout),
            OrchestrationRole::Developer => Some(&self.roles.developer),
            OrchestrationRole::Checker => Some(&self.roles.checker),
            OrchestrationRole::Reviewer => Some(&self.roles.reviewer),
            OrchestrationRole::Head
            | OrchestrationRole::Melchior
            | OrchestrationRole::Balthasar
            | OrchestrationRole::Casper => None,
        }
    }

    /// Returns the effective provider spec for `role`; empty worker fields inherit HEAD.
    pub fn role_spec(&self, role: OrchestrationRole) -> String {
        match role {
            OrchestrationRole::Head => self.active_provider.clone(),
            OrchestrationRole::Melchior => self.council.melchior.clone(),
            OrchestrationRole::Balthasar => self.council.balthasar.clone(),
            OrchestrationRole::Casper => self.council.casper.clone(),
            _ => self
                .worker_field(role)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(self.active_provider.as_str())
                .to_string(),
        }
    }

    /// Returns `true` only for worker roles whose override field is empty and inherits HEAD.
    pub fn role_is_inherited(&self, role: OrchestrationRole) -> bool {
        self.worker_field(role)
            .is_some_and(|spec| spec.trim().is_empty())
    }

    /// Assigns a trimmed provider spec to `role`; an empty string resets worker roles to inherit HEAD.
    pub fn set_role_spec(&mut self, role: OrchestrationRole, spec: &str) {
        let trimmed = spec.trim().to_string();
        match role {
            OrchestrationRole::Head => self.active_provider = trimmed,
            OrchestrationRole::Melchior => self.council.melchior = trimmed,
            OrchestrationRole::Balthasar => self.council.balthasar = trimmed,
            OrchestrationRole::Casper => self.council.casper = trimmed,
            OrchestrationRole::Orchestrator => self.roles.orchestrator = trimmed,
            OrchestrationRole::Scout => self.roles.scout = trimmed,
            OrchestrationRole::Developer => self.roles.developer = trimmed,
            OrchestrationRole::Checker => self.roles.checker = trimmed,
            OrchestrationRole::Reviewer => self.roles.reviewer = trimmed,
        }
    }

    /// Resolves `role` to its effective `ProviderProfile`.
    pub fn resolve_role(&self, role: OrchestrationRole) -> Option<ProviderProfile> {
        self.resolve_provider_spec(&self.role_spec(role))
    }
}

/// Resolves the default `secrets.toml` path from `M_AGI_SECRETS` or beside `providers.toml`.
pub fn default_secrets_path() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("M_AGI_SECRETS").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(explicit));
    }
    let mut path = AppConfig::default_config_path()?;
    path.set_file_name("secrets.toml");
    Some(path)
}

/// Returns accepted environment variable aliases for known API key names.
pub fn api_key_env_aliases(primary: &str) -> &'static [&'static str] {
    match primary {
        "ZHIPU_API_KEY" => &["ZHIPU_API_KEY", "ZAI_API_KEY", "GLM_API_KEY"],
        "GEMINI_API_KEY" => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        "MOONSHOT_API_KEY" => &["MOONSHOT_API_KEY", "KIMI_API_KEY"],
        "DASHSCOPE_API_KEY" => &["DASHSCOPE_API_KEY", "QWEN_API_KEY"],
        _ => &[],
    }
}

/// Returns known regional or coding endpoint URLs for supported API providers.
pub fn base_url_presets(provider_id: &str) -> &'static [&'static str] {
    match provider_id {
        "glm" => &[
            "https://api.z.ai/api/paas/v4",
            "https://api.z.ai/api/coding/paas/v4",
            "https://open.bigmodel.cn/api/paas/v4",
        ],
        "kimi-api" => &[
            "https://api.moonshot.ai/v1",
            "https://api.kimi.com/coding/v1",
            "https://api.moonshot.cn/v1",
        ],
        "qwen-api" => &[
            "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
            "https://dashscope.aliyuncs.com/compatible-mode/v1",
            "https://coding-intl.dashscope.aliyuncs.com/v1",
        ],
        "deepseek" => &[
            "https://api.deepseek.com/v1",
            "https://api.deepseek.com/beta",
        ],
        _ => &[],
    }
}

/// Masks an API key for display without exposing the full secret.
pub fn mask_api_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count <= 8 {
        return "••••••••".to_string();
    }
    let prefix: String = trimmed.chars().take(4).collect();
    let suffix: String = trimmed.chars().skip(count - 4).collect();
    format!("{prefix}••••{suffix}")
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    #[serde(default)]
    api_keys: std::collections::BTreeMap<String, String>,
}

fn load_secrets_file(path: &Path) -> SecretsFile {
    if !path.is_file() {
        return SecretsFile::default();
    }
    let Ok(raw) = fs::read_to_string(path) else {
        return SecretsFile::default();
    };
    toml::from_str(&raw).unwrap_or_default()
}

/// Loads saved API keys from `secrets.toml`, returning an empty map if missing or unreadable.
pub fn load_saved_api_keys() -> std::collections::BTreeMap<String, String> {
    let Some(path) = default_secrets_path() else {
        return std::collections::BTreeMap::new();
    };
    load_secrets_file(&path).api_keys
}

/// Saves or removes an API key entry in `secrets.toml` with `0600` Unix permissions.
pub fn save_api_key(env_var: &str, value: &str) -> Result<(), String> {
    let path = default_secrets_path().ok_or_else(|| "secrets path unavailable".to_string())?;
    let key = env_var.trim();
    if key.is_empty() {
        return Err("API key env var name cannot be empty".to_string());
    }
    let mut file = load_secrets_file(&path);
    let trimmed = value.trim();
    if trimmed.is_empty() {
        file.api_keys.remove(key);
    } else {
        file.api_keys.insert(key.to_string(), trimmed.to_string());
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create secrets dir {}: {e}", parent.display()))?;
    }
    let body =
        toml::to_string_pretty(&file).map_err(|e| format!("failed to serialize secrets: {e}"))?;
    fs::write(&path, body)
        .map_err(|e| format!("failed to write secrets {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("failed to set secrets permissions {}: {e}", path.display()))?;
    }
    Ok(())
}

enum ApiKeyOrigin {
    Saved,
    Env(String),
}

fn resolve_api_key_with_origin(profile: &ProviderProfile) -> Option<(ApiKeyOrigin, String)> {
    let var_name = profile.api_key_env.as_deref()?.trim();
    if var_name.is_empty() {
        return None;
    }
    let aliases = api_key_env_aliases(var_name);
    let single = [var_name];
    let candidates: &[&str] = if aliases.is_empty() { &single } else { aliases };

    let saved = load_saved_api_keys();
    for cand in candidates {
        if let Some(val) = saved.get(*cand) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some((ApiKeyOrigin::Saved, trimmed.to_string()));
            }
        }
    }
    for cand in candidates {
        if let Ok(val) = std::env::var(cand) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some((ApiKeyOrigin::Env((*cand).to_string()), trimmed.to_string()));
            }
        }
    }
    None
}

/// Resolves the runtime API key from `secrets.toml` or environment variable aliases.
pub fn resolve_api_key(profile: &ProviderProfile) -> Option<String> {
    resolve_api_key_with_origin(profile).map(|(_, val)| val)
}

/// Returns a masked status label describing where `profile`'s API key was resolved from.
pub fn api_key_source_label(profile: &ProviderProfile) -> Option<String> {
    resolve_api_key_with_origin(profile).map(|(origin, val)| match origin {
        ApiKeyOrigin::Saved => format!("saved ({})", mask_api_key(&val)),
        ApiKeyOrigin::Env(cand) => format!("env {cand} ({})", mask_api_key(&val)),
    })
}

/// Returns `(login_args, install_hint)` for interactive CLI subscription authentication.
pub fn subscription_auth_spec(provider_id: &str) -> (&'static [&'static str], &'static str) {
    match provider_id {
        "agy" => (
            &["login"],
            crate::i18n::tr(
                "Install Antigravity CLI (`agy`) and add it to PATH",
                "Установите Antigravity CLI (`agy`) и добавьте в PATH",
            ),
        ),
        "claude" => (
            &["login"],
            "npm i -g @anthropic-ai/claude-code && claude login",
        ),
        "codex" => (&["login"], "npm i -g @openai/codex && codex login"),
        "opencode" => (
            &["auth", "login"],
            "curl -fsSL https://opencode.ai/install | bash && opencode auth login",
        ),
        "zcode" => (
            &["login"],
            crate::i18n::tr(
                "Install ZCode CLI (`zcode`) and run zcode login",
                "Установите ZCode CLI (`zcode`) и выполните zcode login",
            ),
        ),
        "gemini" => (&[], "npm i -g @google/gemini-cli && gemini"),
        "hermes" => (
            &["login"],
            crate::i18n::tr(
                "Install Hermes CLI (`hermes`) and run hermes login",
                "Установите Hermes CLI (`hermes`) и выполните hermes login",
            ),
        ),
        "kimi" => (
            &[],
            crate::i18n::tr(
                "curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash (or npm i -g @moonshot-ai/kimi-code), then /login in kimi",
                "curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash (или npm i -g @moonshot-ai/kimi-code), затем /login в kimi",
            ),
        ),
        "qwen" => (
            &[],
            crate::i18n::tr(
                "npm i -g @qwen-code/qwen-code, then /auth in qwen",
                "npm i -g @qwen-code/qwen-code, затем /auth в qwen",
            ),
        ),
        _ => (
            &["login"],
            crate::i18n::tr(
                "Install the provider CLI and add it to PATH",
                "Установите CLI провайдера и добавьте его в PATH",
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_presets_cover_all_categories() {
        let cfg = AppConfig::default_with_presets();
        let cli_ids: Vec<&str> = cfg
            .providers
            .iter()
            .filter(|p| p.category == ProviderCategory::SubscriptionCli)
            .map(|p| p.id.as_str())
            .collect();
        let api_ids: Vec<&str> = cfg
            .providers
            .iter()
            .filter(|p| p.category == ProviderCategory::ApiToken)
            .map(|p| p.id.as_str())
            .collect();
        let local_ids: Vec<&str> = cfg
            .providers
            .iter()
            .filter(|p| p.category == ProviderCategory::LocalModel)
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(
            cli_ids,
            ["agy", "codex", "zcode", "claude", "opencode", "gemini", "hermes", "kimi", "qwen"]
        );
        assert_eq!(
            api_ids,
            [
                "openrouter",
                "openai",
                "anthropic",
                "gemini-api",
                "deepseek",
                "glm",
                "kimi-api",
                "qwen-api"
            ]
        );
        assert_eq!(local_ids, ["ollama", "vllm", "triton", "llamacpp"]);
        assert_eq!(
            cfg.provider("ollama").and_then(|p| p.base_url.as_deref()),
            Some("http://127.0.0.1:11434/v1")
        );
        assert_eq!(
            cfg.provider("llamacpp").and_then(|p| p.base_url.as_deref()),
            Some("http://127.0.0.1:8080/v1")
        );
        assert!(cfg.provider("agy").is_some_and(|p| p
            .available_models
            .contains(&"Gemini Carbon (High)".to_string())));
    }

    #[test]
    fn toml_round_trip_and_secret_isolation() {
        let mut cfg = AppConfig::default_with_presets();
        let env_name = "M_AGI_TEST_SECRET_KEY_ROUNDTRIP";
        let secret_val = format!("{}{}", "sk-", "test-never-persist-this-value");
        std::env::set_var(env_name, &secret_val);
        let openai = cfg
            .providers
            .iter_mut()
            .find(|p| p.id == "openai")
            .expect("openai preset");
        openai.api_key_env = Some(env_name.to_string());
        assert_eq!(
            resolve_api_key(openai).as_deref(),
            Some(secret_val.as_str())
        );

        let path = std::env::temp_dir().join(format!("m_agi_cfg_{}.toml", std::process::id()));
        cfg.save_to_path(&path).expect("save config");
        let saved_raw = fs::read_to_string(&path).expect("read saved toml");
        assert!(!saved_raw.contains(&secret_val));
        assert!(saved_raw.contains(env_name));
        let loaded = AppConfig::load_from_path(&path).expect("reload config");
        let _ = fs::remove_file(&path);
        std::env::remove_var(env_name);
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn legacy_toml_auto_upgrades_agy_and_folds_split_presets() {
        let mut legacy = AppConfig::default_with_presets();
        let agy_base = legacy.provider("agy").expect("agy").clone();
        legacy.providers.retain(|p| p.id != "agy");
        assert_eq!(legacy.providers.len(), 20);

        let mut agy_carbon = agy_base.clone();
        agy_carbon.id = "agy-carbon".into();
        agy_carbon.model = "Gemini Carbon (Custom)".into();
        agy_carbon.available_models.clear();
        let mut agy_flash = agy_base;
        agy_flash.id = "agy-flash".into();
        agy_flash.model = "flash".into();
        agy_flash.available_models.clear();
        let mut ollama_clone = legacy.provider("ollama").expect("ollama").clone();
        ollama_clone.id = "ollama:qwen3.8-35b".into();
        ollama_clone.model = "qwen3.8-35b".into();
        ollama_clone.available_models.clear();
        legacy
            .providers
            .extend([agy_carbon, agy_flash, ollama_clone]);

        legacy.active_provider = "claude".into();
        legacy.council = CouncilRouting {
            melchior: "claude".into(),
            balthasar: "codex".into(),
            casper: "gemini".into(),
        };
        if let Some(p) = legacy.providers.iter_mut().find(|p| p.id == "claude") {
            p.cli_args = vec!["-p".into(), "--output-format".into(), "stream-json".into()];
            p.model = "claude-sonnet-4-5".into();
            p.available_models.clear();
        }
        if let Some(p) = legacy.providers.iter_mut().find(|p| p.id == "codex") {
            p.cli_args = vec!["exec".into(), "--json".into()];
        }
        if let Some(p) = legacy.providers.iter_mut().find(|p| p.id == "zcode") {
            p.cli_args.clear();
            p.cli_protocol = Some(CliProtocol::PlainCli);
        }

        let path = std::env::temp_dir().join(format!("m_agi_legacy_{}.toml", std::process::id()));
        legacy.save_to_path(&path).expect("save legacy");
        let upgraded = AppConfig::load_from_path(&path).expect("load upgraded");
        let _ = fs::remove_file(&path);

        assert_eq!(upgraded.providers[0].id, "agy");
        assert!(upgraded.provider("agy-carbon").is_none());
        assert!(upgraded.provider("agy-flash").is_none());
        assert!(upgraded.provider("ollama:qwen3.8-35b").is_none());
        assert_eq!(upgraded.providers.len(), 21);
        assert!(upgraded
            .provider("agy")
            .expect("agy")
            .available_models
            .contains(&"Gemini Carbon (Custom)".to_string()));
        assert!(upgraded
            .provider("ollama")
            .expect("ollama")
            .available_models
            .contains(&"qwen3.8-35b".to_string()));
        assert!(!upgraded
            .provider("claude")
            .expect("claude")
            .available_models
            .is_empty());
        assert_eq!(upgraded.active_provider, "agy");
        assert_eq!(upgraded.council.melchior, "agy");
        assert_eq!(upgraded.council.balthasar, "codex");
        assert_eq!(upgraded.council.casper, "zcode");
        assert_eq!(
            upgraded.provider("claude").expect("claude").cli_args,
            ["-p", "--verbose", "--output-format", "stream-json"]
        );
        assert_eq!(
            upgraded.provider("claude").expect("claude").model,
            "claude-sonnet-4-5"
        );
        assert_eq!(
            upgraded.provider("codex").expect("codex").cli_args,
            ["exec", "--skip-git-repo-check", "--json", "-"]
        );
        assert_eq!(
            upgraded.provider("zcode").expect("zcode").cli_args,
            ["-p", "{prompt}", "--output-format", "stream-json"]
        );
        assert_eq!(
            upgraded.provider("zcode").expect("zcode").cli_protocol,
            Some(CliProtocol::ZcodeStreamJson)
        );
    }

    #[test]
    fn resolve_provider_spec_applies_model_and_cli_flags() {
        let mut cfg = AppConfig::default_with_presets();
        let carbon = cfg
            .resolve_provider_spec("agy@Gemini Carbon (High)")
            .expect("agy carbon");
        assert_eq!(carbon.id, "agy");
        assert_eq!(carbon.model, "Gemini Carbon (High)");
        assert_eq!(
            carbon.cli_args,
            [
                "--model",
                "Gemini Carbon (High)",
                "--output-format",
                "stream-json",
                "--disable-slash-commands",
                "-p={prompt}"
            ]
        );

        let local = cfg
            .resolve_provider_spec("ollama:qwen3.8-35b")
            .expect("ollama colon spec");
        assert_eq!(local.id, "ollama");
        assert_eq!(local.model, "qwen3.8-35b");

        assert!(cfg.select_provider_model("codex", "o3"));
        assert_eq!(cfg.provider("codex").expect("codex").model, "o3");
        assert_eq!(
            cfg.provider("codex").expect("codex").cli_args,
            ["exec", "-m", "o3", "--skip-git-repo-check", "--json", "-"]
        );
    }

    #[test]
    fn upgrade_legacy_presets_scrubs_synthetic_models() {
        let mut cfg = AppConfig::default_with_presets();
        for (id, model, avail) in [
            ("codex", "gpt-5.4", vec!["gpt-5.4", "gpt-5.4-mini"]),
            (
                "claude",
                "claude-sonnet-4-6",
                vec!["claude-opus-4-6", "claude-sonnet-4-6"],
            ),
            ("glm", "glm-5", vec!["glm-5", "glm-4.7"]),
            (
                "openrouter",
                "openai/gpt-5.4",
                vec!["anthropic/claude-sonnet-4-6", "openai/gpt-5.4"],
            ),
        ] {
            let p = cfg.providers.iter_mut().find(|p| p.id == id).expect(id);
            p.model = model.into();
            p.available_models = avail.into_iter().map(String::from).collect();
        }
        cfg.upgrade_legacy_presets();
        assert_eq!(cfg.provider("codex").expect("codex").model, "o3");
        assert!(!cfg
            .provider("codex")
            .expect("codex")
            .available_models
            .iter()
            .any(|m| m == "gpt-5.4"));
        assert_eq!(
            cfg.provider("claude").expect("claude").model,
            "claude-sonnet-4-5"
        );
        assert_eq!(cfg.provider("glm").expect("glm").model, "glm-4.5");
        assert_eq!(
            cfg.provider("openrouter").expect("openrouter").model,
            "anthropic/claude-sonnet-4.5"
        );
    }

    #[test]
    fn orchestration_roles_inherit_override_and_round_trip() {
        let mut cfg = AppConfig::default_with_presets();
        let worker_roles = [
            OrchestrationRole::Orchestrator,
            OrchestrationRole::Scout,
            OrchestrationRole::Developer,
            OrchestrationRole::Checker,
            OrchestrationRole::Reviewer,
        ];
        for role in worker_roles {
            assert!(cfg.role_is_inherited(role));
            assert_eq!(cfg.role_spec(role), cfg.active_provider);
        }
        assert!(!cfg.role_is_inherited(OrchestrationRole::Head));
        assert!(!cfg.role_is_inherited(OrchestrationRole::Melchior));
        assert!(!cfg.role_is_inherited(OrchestrationRole::Balthasar));
        assert!(!cfg.role_is_inherited(OrchestrationRole::Casper));

        cfg.set_role_spec(OrchestrationRole::Developer, "  codex@gpt-4.1  ");
        assert!(!cfg.role_is_inherited(OrchestrationRole::Developer));
        assert_eq!(cfg.role_spec(OrchestrationRole::Developer), "codex@gpt-4.1");
        let dev = cfg
            .resolve_role(OrchestrationRole::Developer)
            .expect("resolve developer");
        assert_eq!(dev.id, "codex");
        assert_eq!(dev.model, "gpt-4.1");

        cfg.set_role_spec(OrchestrationRole::Head, "claude@claude-sonnet-4-5");
        assert_eq!(cfg.active_provider, "claude@claude-sonnet-4-5");
        assert_eq!(
            cfg.role_spec(OrchestrationRole::Scout),
            "claude@claude-sonnet-4-5"
        );

        cfg.set_role_spec(OrchestrationRole::Melchior, "openai@gpt-4.1");
        cfg.set_role_spec(OrchestrationRole::Balthasar, "anthropic@claude-sonnet-4-5");
        cfg.set_role_spec(OrchestrationRole::Casper, "zcode@glm-4.5");
        assert_eq!(cfg.council.melchior, "openai@gpt-4.1");
        assert_eq!(cfg.council.balthasar, "anthropic@claude-sonnet-4-5");
        assert_eq!(cfg.council.casper, "zcode@glm-4.5");

        let serialized = toml::to_string(&cfg).expect("serialize toml");
        let reparsed: AppConfig = toml::from_str(&serialized).expect("reparse toml");
        assert_eq!(reparsed, cfg);
        assert_eq!(
            reparsed.role_spec(OrchestrationRole::Developer),
            "codex@gpt-4.1"
        );

        let without_roles = r#"
active_provider = "agy"

[council]
melchior = "agy"
balthasar = "codex"
casper = "zcode"

[[providers]]
id = "agy"
label = "Antigravity CLI"
category = "subscription_cli"
model = "pro"
context_window = 1000000
"#;
        let legacy_parsed: AppConfig =
            toml::from_str(without_roles).expect("parse without [roles]");
        for role in worker_roles {
            assert!(legacy_parsed.role_is_inherited(role));
            assert_eq!(legacy_parsed.role_spec(role), "agy");
        }
    }

    #[test]
    fn upgrade_legacy_presets_rewrites_worker_role_specs() {
        let mut cfg = AppConfig::default_with_presets();
        cfg.roles.orchestrator = "agy-carbon".into();
        cfg.roles.scout = "agy-flash".into();
        cfg.roles.developer = "agy-acp".into();
        cfg.roles.checker = "ollama:qwen3.8-35b".into();
        cfg.roles.reviewer = String::new();
        cfg.upgrade_legacy_presets();
        assert_eq!(cfg.roles.orchestrator, "agy@Gemini Carbon (High)");
        assert_eq!(cfg.roles.scout, "agy@flash");
        assert_eq!(cfg.roles.developer, "agy");
        assert_eq!(cfg.roles.checker, "ollama@qwen3.8-35b");
        assert!(cfg.role_is_inherited(OrchestrationRole::Reviewer));
    }

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct EnvGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
        temp_files: Vec<PathBuf>,
    }

    impl EnvGuard {
        fn new(keys: &[&'static str]) -> Self {
            let saved = keys.iter().map(|&k| (k, std::env::var_os(k))).collect();
            for &k in keys {
                std::env::remove_var(k);
            }
            Self {
                saved,
                temp_files: Vec::new(),
            }
        }

        fn temp_secrets_path(&mut self, tag: &str) -> PathBuf {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "m_agi_secrets_{tag}_{}_{nanos}.toml",
                std::process::id()
            ));
            self.temp_files.push(path.clone());
            path
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (k, v) in self.saved.drain(..) {
                match v {
                    Some(val) => std::env::set_var(k, val),
                    None => std::env::remove_var(k),
                }
            }
            for path in self.temp_files.drain(..) {
                let _ = fs::remove_file(path);
            }
        }
    }

    #[test]
    fn secrets_save_resolve_mask_and_permissions() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut guard = EnvGuard::new(&[
            "M_AGI_SECRETS",
            "M_AGI_CONFIG",
            "ZHIPU_API_KEY",
            "ZAI_API_KEY",
            "GLM_API_KEY",
        ]);
        let secrets_path = guard.temp_secrets_path("roundtrip");
        std::env::set_var("M_AGI_SECRETS", &secrets_path);

        let cfg = AppConfig::default_with_presets();
        let glm = cfg.provider("glm").expect("glm preset");
        assert!(resolve_api_key(glm).is_none());
        assert!(api_key_source_label(glm).is_none());

        let secret = format!("{}{}", "zai-test-", "1234567890abcd");
        save_api_key("ZHIPU_API_KEY", &format!("  {secret}  ")).expect("save secret");

        assert_eq!(resolve_api_key(glm).as_deref(), Some(secret.as_str()));
        let label = api_key_source_label(glm).expect("source label");
        assert_eq!(label, "saved (zai-••••abcd)");
        assert!(!label.contains(&secret));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&secrets_path)
                .expect("secrets metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        save_api_key("ZHIPU_API_KEY", "   ").expect("clear secret");
        assert!(resolve_api_key(glm).is_none());
        assert!(api_key_source_label(glm).is_none());
    }

    #[test]
    fn glm_default_endpoint_and_env_aliases() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut guard = EnvGuard::new(&[
            "M_AGI_SECRETS",
            "M_AGI_CONFIG",
            "ZHIPU_API_KEY",
            "ZAI_API_KEY",
            "GLM_API_KEY",
        ]);
        let secrets_path = guard.temp_secrets_path("aliases");
        std::env::set_var("M_AGI_SECRETS", &secrets_path);

        let cfg = AppConfig::default_with_presets();
        let glm = cfg.provider("glm").expect("glm preset");
        assert_eq!(
            glm.base_url.as_deref(),
            Some("https://api.z.ai/api/paas/v4")
        );

        let glm_key = "glm-env-key-9988";
        std::env::set_var("GLM_API_KEY", glm_key);
        assert_eq!(resolve_api_key(glm).as_deref(), Some(glm_key));
        assert_eq!(
            api_key_source_label(glm).as_deref(),
            Some("env GLM_API_KEY (glm-••••9988)")
        );

        let zai_key = "zai-env-key-7766";
        std::env::set_var("ZAI_API_KEY", zai_key);
        assert_eq!(resolve_api_key(glm).as_deref(), Some(zai_key));
        assert_eq!(
            api_key_source_label(glm).as_deref(),
            Some("env ZAI_API_KEY (zai-••••7766)")
        );
    }

    #[test]
    fn set_provider_base_url_updates_and_rejects_empty() {
        let mut cfg = AppConfig::default_with_presets();
        assert!(!cfg.set_provider_base_url("glm", "   "));
        assert!(!cfg.set_provider_base_url("nonexistent", "https://example.com/v1"));
        assert_eq!(
            cfg.provider("glm").and_then(|p| p.base_url.as_deref()),
            Some("https://api.z.ai/api/paas/v4")
        );

        assert!(cfg.set_provider_base_url("glm", "  https://open.bigmodel.cn/api/paas/v4  "));
        assert_eq!(
            cfg.provider("glm").and_then(|p| p.base_url.as_deref()),
            Some("https://open.bigmodel.cn/api/paas/v4")
        );
    }

    #[test]
    fn mask_api_key_handles_short_and_normal_keys() {
        assert_eq!(mask_api_key(""), "••••••••");
        assert_eq!(mask_api_key("  abcd1234  "), "••••••••");
        assert_eq!(mask_api_key("sk-1234567890"), "sk-1••••7890");
        assert_eq!(mask_api_key("  αβγδ12345ωψχφ  "), "αβγδ••••ωψχφ");
    }

    #[test]
    fn kimi_qwen_deepseek_presets_aliases_and_base_urls() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut guard = EnvGuard::new(&[
            "M_AGI_SECRETS",
            "M_AGI_CONFIG",
            "MOONSHOT_API_KEY",
            "KIMI_API_KEY",
            "DASHSCOPE_API_KEY",
            "QWEN_API_KEY",
        ]);
        let secrets_path = guard.temp_secrets_path("kimi_qwen_aliases");
        std::env::set_var("M_AGI_SECRETS", &secrets_path);

        let mut cfg = AppConfig::default_with_presets();

        let kimi = cfg.provider("kimi").expect("kimi preset");
        assert_eq!(kimi.category, ProviderCategory::SubscriptionCli);
        assert_eq!(kimi.cli_binary.as_deref(), Some("kimi"));
        assert_eq!(kimi.cli_protocol, Some(CliProtocol::ZcodeStreamJson));
        assert_eq!(kimi.model, "kimi-k2.5");
        assert_eq!(kimi.context_window, 256_000);
        assert!(kimi
            .available_models
            .contains(&"kimi-k2-thinking".to_string()));

        let qwen = cfg.provider("qwen").expect("qwen preset");
        assert_eq!(qwen.category, ProviderCategory::SubscriptionCli);
        assert_eq!(qwen.cli_binary.as_deref(), Some("qwen"));
        assert_eq!(qwen.cli_protocol, Some(CliProtocol::ZcodeStreamJson));
        assert_eq!(qwen.model, "qwen3-coder-plus");
        assert_eq!(qwen.context_window, 256_000);
        assert!(qwen.available_models.contains(&"qwen-max".to_string()));

        let kimi_api = cfg.provider("kimi-api").expect("kimi-api preset");
        assert_eq!(kimi_api.category, ProviderCategory::ApiToken);
        assert_eq!(
            kimi_api.base_url.as_deref(),
            Some("https://api.moonshot.ai/v1")
        );
        assert_eq!(kimi_api.api_key_env.as_deref(), Some("MOONSHOT_API_KEY"));
        assert_eq!(kimi_api.wire_format, Some(HttpWireFormat::OpenAiCompat));
        assert_eq!(kimi_api.model, "kimi-k2.5");
        assert_eq!(kimi_api.context_window, 256_000);
        assert!(kimi_api
            .available_models
            .contains(&"moonshot-v1-128k".to_string()));

        let qwen_api = cfg.provider("qwen-api").expect("qwen-api preset");
        assert_eq!(qwen_api.category, ProviderCategory::ApiToken);
        assert_eq!(
            qwen_api.base_url.as_deref(),
            Some("https://dashscope-intl.aliyuncs.com/compatible-mode/v1")
        );
        assert_eq!(qwen_api.api_key_env.as_deref(), Some("DASHSCOPE_API_KEY"));
        assert_eq!(qwen_api.wire_format, Some(HttpWireFormat::OpenAiCompat));
        assert_eq!(qwen_api.model, "qwen3-coder-plus");
        assert_eq!(qwen_api.context_window, 256_000);
        assert!(qwen_api.available_models.contains(&"qwq-32b".to_string()));

        let deepseek = cfg.provider("deepseek").expect("deepseek preset");
        assert_eq!(deepseek.category, ProviderCategory::ApiToken);
        assert_eq!(
            deepseek.base_url.as_deref(),
            Some("https://api.deepseek.com/v1")
        );
        assert_eq!(deepseek.api_key_env.as_deref(), Some("DEEPSEEK_API_KEY"));

        assert_eq!(
            api_key_env_aliases("MOONSHOT_API_KEY"),
            ["MOONSHOT_API_KEY", "KIMI_API_KEY"]
        );
        assert_eq!(
            api_key_env_aliases("DASHSCOPE_API_KEY"),
            ["DASHSCOPE_API_KEY", "QWEN_API_KEY"]
        );
        std::env::set_var("KIMI_API_KEY", "kimi-env-key-1122");
        assert_eq!(
            resolve_api_key(kimi_api).as_deref(),
            Some("kimi-env-key-1122")
        );
        std::env::set_var("QWEN_API_KEY", "qwen-env-key-3344");
        assert_eq!(
            resolve_api_key(qwen_api).as_deref(),
            Some("qwen-env-key-3344")
        );

        assert_eq!(
            base_url_presets("glm"),
            [
                "https://api.z.ai/api/paas/v4",
                "https://api.z.ai/api/coding/paas/v4",
                "https://open.bigmodel.cn/api/paas/v4",
            ]
        );
        assert_eq!(
            base_url_presets("kimi-api"),
            [
                "https://api.moonshot.ai/v1",
                "https://api.kimi.com/coding/v1",
                "https://api.moonshot.cn/v1",
            ]
        );
        assert_eq!(
            base_url_presets("qwen-api"),
            [
                "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
                "https://dashscope.aliyuncs.com/compatible-mode/v1",
                "https://coding-intl.dashscope.aliyuncs.com/v1",
            ]
        );
        assert_eq!(
            base_url_presets("deepseek"),
            [
                "https://api.deepseek.com/v1",
                "https://api.deepseek.com/beta",
            ]
        );
        assert!(base_url_presets("openai").is_empty());

        assert!(cfg.select_provider_model("kimi", "kimi-k2-thinking"));
        assert_eq!(
            cfg.provider("kimi").expect("kimi").cli_args,
            [
                "-m",
                "kimi-k2-thinking",
                "-p",
                "{prompt}",
                "--output-format",
                "stream-json"
            ]
        );
        assert!(cfg.select_provider_model("qwen", "qwen-max"));
        assert_eq!(
            cfg.provider("qwen").expect("qwen").cli_args,
            [
                "-m",
                "qwen-max",
                "-p",
                "{prompt}",
                "--output-format",
                "stream-json"
            ]
        );
        let mut empty_kimi = cfg.provider("kimi").expect("kimi").clone();
        apply_model_to_profile(&mut empty_kimi, "");
        assert_eq!(
            empty_kimi.cli_args,
            ["-p", "{prompt}", "--output-format", "stream-json"]
        );

        let (kimi_args, kimi_hint) = subscription_auth_spec("kimi");
        assert!(kimi_args.is_empty());
        assert!(kimi_hint.contains("kimi"));
        let (qwen_args, qwen_hint) = subscription_auth_spec("qwen");
        assert!(qwen_args.is_empty());
        assert!(qwen_hint.contains("qwen"));

        cfg.providers
            .retain(|p| !matches!(p.id.as_str(), "kimi" | "qwen" | "kimi-api" | "qwen-api"));
        cfg.upgrade_legacy_presets();
        for id in ["kimi", "qwen", "kimi-api", "qwen-api"] {
            assert!(cfg.provider(id).is_some(), "missing backfilled preset {id}");
        }
    }

    #[test]
    fn gemini_defaults_to_acp_and_upgrades_from_legacy_plain_cli() {
        let mut cfg = AppConfig::default_with_presets();
        let gemini = cfg.provider("gemini").expect("gemini preset");
        assert_eq!(gemini.cli_protocol, Some(CliProtocol::AcpStdio));
        assert_eq!(gemini.cli_args, ["--acp"]);

        assert!(cfg.select_provider_model("gemini", "gemini-2.5-flash"));
        assert_eq!(
            cfg.provider("gemini").expect("gemini").cli_args,
            ["-m", "gemini-2.5-flash", "--acp"]
        );

        let mut empty_gem = cfg.provider("gemini").expect("gemini").clone();
        apply_model_to_profile(&mut empty_gem, "   ");
        assert_eq!(empty_gem.cli_args, ["--acp"]);

        // Legacy bare PlainCli entry upgrades to AcpStdio + ["--acp"].
        if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "gemini") {
            p.cli_protocol = Some(CliProtocol::PlainCli);
            p.cli_args.clear();
        }
        cfg.upgrade_legacy_presets();
        let upgraded = cfg.provider("gemini").expect("gemini");
        assert_eq!(upgraded.cli_protocol, Some(CliProtocol::AcpStdio));
        assert_eq!(upgraded.cli_args, ["--acp"]);

        // Legacy `-m <model> -p {prompt}` entry preserves `-m <model>`.
        if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "gemini") {
            p.cli_protocol = None;
            p.cli_args = ["-m", "gemini-2.5-pro", "-p", "{prompt}"]
                .into_iter()
                .map(String::from)
                .collect();
        }
        cfg.upgrade_legacy_presets();
        let upgraded_model = cfg.provider("gemini").expect("gemini");
        assert_eq!(upgraded_model.cli_protocol, Some(CliProtocol::AcpStdio));
        assert_eq!(upgraded_model.cli_args, ["-m", "gemini-2.5-pro", "--acp"]);
    }

    #[test]
    fn default_language_is_en_and_roles_localize() {
        let _lock = crate::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::i18n::set_active_lang("en");

        let cfg = AppConfig::default_with_presets();
        assert_eq!(cfg.language, "en");
        assert!(!OrchestrationRole::Head.description().contains('Г'));
        assert!(OrchestrationRole::Head.description().contains("Head:"));

        let (_, agy_hint_en) = subscription_auth_spec("agy");
        assert!(agy_hint_en.contains("Install Antigravity CLI"));

        crate::i18n::set_active_lang("ru");
        assert!(OrchestrationRole::Head.description().contains("Голова:"));
        let (_, agy_hint_ru) = subscription_auth_spec("agy");
        assert!(agy_hint_ru.contains("Установите Antigravity CLI"));

        crate::i18n::set_active_lang("en");
    }
}

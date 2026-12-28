//! M-AGI CLI entrypoint: argument parsing, non-interactive modes, and interactive TUI launcher.

use std::env;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use m_agi::config::AppConfig;
use m_agi::context::ContextEngine;
use m_agi::evolve::{run_evolution_loop, EvolveRequest};
use m_agi::knowledge::build_knowledge_prefix;
use m_agi::loadout_bridge::{kit_root_from_exe_or_env, LoadoutBridge};
use m_agi::memory::MemoryStore;
use m_agi::provider::{hydrate_and_autoselect, stream_completion, ProviderStatus};
use m_agi::swarm::SwarmEvent;
use m_agi::tui::evolve_ctrl::refresh_evolve_state;
use m_agi::tui::state::{ActiveScreen, UiModel};
use m_agi::tui::{render_snapshot, run_tui};
use m_agi::{EvolveEvent, IrTurn, MessageRole, ProviderCategory, StreamEvent, SubagentStatus};
use tokio::sync::mpsc;

struct CliArgs {
    subcommand: Option<String>,
    magi_task: String,
    target: PathBuf,
    target_explicit: bool,
    adapter: Option<String>,
    packs: Vec<String>,
    dry_run: bool,
    preset: Option<String>,
    provider_override: Option<String>,
    prompt: Option<String>,
    apply: bool,
    list_presets: bool,
    snapshot: bool,
    width: u16,
    height: u16,
    cycles: Option<usize>,
    goal: Option<String>,
    evolve_toggle: Option<bool>,
    json: bool,
    providers: bool,
    resume: Option<String>,
    help: bool,
}

fn is_known_subcommand(s: &str) -> bool {
    matches!(
        s,
        "chat"
            | "settings"
            | "models"
            | "map"
            | "update"
            | "harness"
            | "forge"
            | "config"
            | "magi"
            | "swarm"
            | "evolve"
            | "providers"
            | "install"
            | "guide"
            | "help-ui"
            | "resume"
    )
}

fn take_val(it: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    it.next().ok_or_else(|| format!("missing value for {flag}"))
}

fn parse_args() -> Result<CliArgs, String> {
    let mut args = CliArgs {
        subcommand: None,
        magi_task: String::new(),
        target: env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        target_explicit: false,
        adapter: None,
        packs: Vec::new(),
        dry_run: false,
        preset: None,
        provider_override: None,
        prompt: None,
        apply: false,
        list_presets: false,
        snapshot: false,
        width: 100,
        height: 28,
        cycles: None,
        goal: None,
        evolve_toggle: None,
        json: false,
        providers: false,
        resume: None,
        help: false,
    };
    let mut task_parts = Vec::new();
    let mut it = env::args().skip(1).peekable();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => args.help = true,
            "--target" => {
                args.target = PathBuf::from(take_val(&mut it, "--target")?);
                args.target_explicit = true;
            }
            "--adapter" => args.adapter = Some(take_val(&mut it, "--adapter")?),
            "--pack" => {
                let raw = take_val(&mut it, "--pack")?;
                args.packs.extend(
                    raw.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from),
                );
            }
            s if s.starts_with("--pack=") => {
                let raw = &s["--pack=".len()..];
                args.packs.extend(
                    raw.split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(String::from),
                );
            }
            "--dry-run" => args.dry_run = true,
            "--preset" => args.preset = Some(take_val(&mut it, "--preset")?),
            "--provider" => args.provider_override = Some(take_val(&mut it, "--provider")?),
            "-p" | "--prompt" => args.prompt = Some(take_val(&mut it, "--prompt")?),
            s if s.starts_with("--prompt=") => {
                args.prompt = Some(s["--prompt=".len()..].to_string());
            }
            s if s.starts_with("-p=") => {
                args.prompt = Some(s["-p=".len()..].to_string());
            }
            "--apply" => args.apply = true,
            "--list-presets" => args.list_presets = true,
            "--snapshot" => args.snapshot = true,
            "--width" => {
                args.width = take_val(&mut it, "--width")?
                    .parse::<u16>()
                    .map_err(|e| format!("invalid --width: {e}"))?;
            }
            "--height" => {
                args.height = take_val(&mut it, "--height")?
                    .parse::<u16>()
                    .map_err(|e| format!("invalid --height: {e}"))?;
            }
            "--cycles" => {
                args.cycles = Some(
                    take_val(&mut it, "--cycles")?
                        .parse::<usize>()
                        .map_err(|e| format!("invalid --cycles: {e}"))?,
                );
            }
            "--goal" => args.goal = Some(take_val(&mut it, "--goal")?),
            "--on" => args.evolve_toggle = Some(true),
            "--off" => args.evolve_toggle = Some(false),
            "--json" => args.json = true,
            "--providers" => args.providers = true,
            "-r" | "--resume" => {
                if it
                    .peek()
                    .is_some_and(|next| !next.starts_with('-') && !is_known_subcommand(next))
                {
                    args.resume = it.next();
                } else {
                    args.resume = Some(String::new());
                }
            }
            s if s.starts_with("--resume=") => {
                args.resume = Some(s["--resume=".len()..].to_string());
            }
            s if s.starts_with("-r=") => {
                args.resume = Some(s["-r=".len()..].to_string());
            }
            s if s.starts_with('-') => return Err(format!("unknown option: {s}")),
            pos => {
                if args.subcommand.is_none() && is_known_subcommand(pos) {
                    args.subcommand = Some(pos.to_string());
                    if pos == "resume" {
                        args.resume = Some(String::new());
                    }
                } else if matches!(
                    args.subcommand.as_deref(),
                    Some("magi" | "evolve" | "swarm")
                ) {
                    task_parts.push(pos.to_string());
                } else if args.subcommand.as_deref() == Some("install") && args.adapter.is_none() {
                    args.adapter = Some(pos.to_string());
                } else if args.subcommand.as_deref() == Some("resume")
                    && args.resume.as_deref() == Some("")
                {
                    args.resume = Some(pos.to_string());
                } else {
                    return Err(format!("unexpected positional argument: {pos}"));
                }
            }
        }
    }
    args.magi_task = task_parts.join(" ");
    Ok(args)
}

fn print_help() {
    println!(
        "Usage: m-agi [chat|resume [ID]|settings|models|map|harness|guide|magi \"<task>\"|install <adapter>|update|providers] [OPTIONS]\n\
         \n\
         Commands:\n\
           m-agi                           Launch interactive chat + HUD\n\
           m-agi resume [ID]               Resume latest (or specified) saved chat session in workspace\n\
           m-agi --resume [ID]             Alias for `m-agi resume [ID]`\n\
           m-agi settings                  Open current-project SETTINGS (CORE, CTX, SHORTCUTS, MODELS, MAP) [F3]\n\
           m-agi models                    Open SETTINGS -> 4:MODELS role/model selector [F3]\n\
           m-agi map                       Open SETTINGS -> 5:MAP workspace code map & structure audit [F3]\n\
           m-agi harness                   Open EXP. HARNESS project exporter (alias: forge) [F6]\n\
           m-agi guide                     Open built-in Russian manual (alias: help-ui) [F4]\n\
           m-agi magi \"<task>\"             Run 3-node MAGI council consensus\n\
           m-agi swarm \"<task>\"            Decompose task via ORCHESTRATOR and execute role workers\n\
           m-agi evolve [--cycles N --goal \"...\"] [--on|--off]  Open 5:EVOLVE or run recursive evolution\n\
           m-agi install <adapter> [--pack ml,golang]  Install workflow kit without UI\n\
           m-agi update                    Check git upstream for M-AGI updates and rebuild release binary\n\
           m-agi -p \"<prompt>\"             Run a single headless completion to stdout\n\
         \n\
         Options:\n\
           --target <PATH>     Target project workspace (default: current directory)\n\
           --adapter <NAME>    Override target AI adapter (antigravity, codex, claude, ...)\n\
           --pack <P1,P2>      Optional packs for install (repeatable or comma-separated)\n\
           --dry-run           Preview install without writing files\n\
           --preset <ID>       Load a named loadout preset\n\
           --provider <ID>     Override active provider profile\n\
           -p, --prompt <TEXT> Run a single headless completion to stdout and exit\n\
           -r, --resume [ID]   Resume latest (or specified) saved chat session and launch TUI\n\
           --apply             Apply loadout to target and exit\n\
           --list-presets      List available presets and exit\n\
           --snapshot          Render headless TUI snapshot and exit\n\
           --width <U16>       Snapshot width (default: 100)\n\
           --height <U16>      Snapshot height (default: 28)\n\
           --providers         Discover configured providers and exit\n\
           --json              Emit JSON output for non-interactive commands\n\
           -h, --help          Show this help message"
    );
}

fn print_providers(statuses: &[ProviderStatus], as_json: bool) -> Result<(), String> {
    if as_json {
        let rows: Vec<_> = statuses
            .iter()
            .map(|s| {
                serde_json::json!({
                    "id": s.profile.id,
                    "label": s.profile.label,
                    "category": s.profile.category,
                    "model": s.profile.model,
                    "available_models": s.profile.available_models,
                    "ready": s.ready,
                    "detail": s.detail,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?
        );
        return Ok(());
    }
    let groups = [
        ("Subscriptions", ProviderCategory::SubscriptionCli),
        ("API Tokens", ProviderCategory::ApiToken),
        ("Local Models", ProviderCategory::LocalModel),
    ];
    for (hdr, cat) in groups {
        println!("== {hdr} ==");
        for s in statuses.iter().filter(|st| st.profile.category == cat) {
            let mark = if s.ready { "READY" } else { "UNSET" };
            println!(
                "  {:<12} [{:<5}] {:<28} ({})",
                s.profile.id, mark, s.profile.model, s.detail
            );
        }
    }
    Ok(())
}

async fn run_headless_prompt(
    cfg: &AppConfig,
    provider_id: Option<&str>,
    prompt: String,
) -> Result<u8, String> {
    let pid = provider_id.unwrap_or(&cfg.active_provider);
    let profile = cfg
        .resolve_provider_spec(pid)
        .ok_or_else(|| format!("unknown provider: {pid}"))?;
    let turns = vec![IrTurn {
        id: 1,
        role: MessageRole::User,
        content: prompt,
        attachments: Vec::new(),
        origin_model: None,
        thinking: None,
        opaque_signature: None,
        tool_calls: Vec::new(),
        tool_result: None,
        approx_tokens: 0,
    }];
    let (tx, mut rx) = mpsc::channel(128);
    let prof = profile.clone();
    let handle =
        tokio::spawn(async move { stream_completion(&prof, "", None, &turns, false, tx).await });
    let mut saw_error = false;
    let mut ended_with_nl = true;
    let mut stdout = io::stdout();
    while let Some(ev) = rx.recv().await {
        match ev {
            StreamEvent::TextDelta(chunk) => {
                ended_with_nl = chunk.ends_with('\n');
                let _ = stdout.write_all(chunk.as_bytes());
                let _ = stdout.flush();
            }
            StreamEvent::Error(err) => {
                saw_error = true;
                eprintln!("\nm-agi provider error ({}): {err}", profile.id);
            }
            StreamEvent::Done => break,
            _ => {}
        }
    }
    if !ended_with_nl {
        println!();
    }
    match handle.await {
        Ok(Ok(())) if !saw_error => Ok(0),
        Ok(Err(err)) => {
            if !saw_error {
                eprintln!("m-agi provider error ({}): {err}", profile.id);
            }
            Ok(1)
        }
        Err(err) => {
            eprintln!("m-agi task error: {err}");
            Ok(1)
        }
        _ => Ok(1),
    }
}

fn print_update_outcome(outcome: &m_agi::updater::UpdateOutcome) -> u8 {
    use m_agi::i18n::tr;
    use m_agi::updater::UpdateOutcome;
    match outcome {
        UpdateOutcome::UpToDate { sha } => {
            println!(
                "m-agi {} ({} {sha}).",
                tr("is already up to date", "уже актуален"),
                tr("commit", "коммит")
            );
            0
        }
        UpdateOutcome::Updated {
            old_sha,
            new_sha,
            behind,
            binary_path,
        } => {
            println!(
                "m-agi {}: {old_sha} -> {new_sha} (+{behind} {}). {}: {}",
                tr("updated", "обновлён"),
                tr("commits", "коммитов"),
                tr("Binary", "Бинарник"),
                binary_path.display()
            );
            0
        }
        UpdateOutcome::SkippedDirty => {
            println!(
                "{}",
                tr(
                    "Update skipped: repository has uncommitted changes.",
                    "Обновление пропущено: в репозитории есть незакоммиченные изменения."
                )
            );
            0
        }
        UpdateOutcome::SkippedNotGit => {
            println!(
                "{}",
                tr(
                    "Update skipped: kit_root directory is not a git repository.",
                    "Обновление пропущено: каталог kit_root не является git-репозиторием."
                )
            );
            0
        }
        UpdateOutcome::SkippedNoUpstream => {
            println!(
                "{}",
                tr(
                    "Update skipped: no upstream tracking branch is configured.",
                    "Обновление пропущено: не настроен upstream-трекинг ветки."
                )
            );
            0
        }
        UpdateOutcome::SkippedDisabled => {
            println!(
                "{}",
                tr(
                    "Update skipped: updates are disabled by settings.",
                    "Обновление пропущено: обновление отключено настройками."
                )
            );
            0
        }
        UpdateOutcome::SkippedLocked => {
            println!(
                "{}",
                tr(
                    "Update skipped: another update process is already running.",
                    "Обновление пропущено: уже выполняется другой процесс обновления."
                )
            );
            0
        }
        UpdateOutcome::OfflineOrFetchFailed(reason) => {
            eprintln!(
                "{}: {reason}",
                tr(
                    "Failed to check for updates (offline or git fetch error)",
                    "Не удалось проверить обновления (офлайн или ошибка git fetch)"
                )
            );
            1
        }
        UpdateOutcome::Failed(reason) => {
            eprintln!(
                "{}: {reason}",
                tr("m-agi update error", "Ошибка обновления m-agi")
            );
            1
        }
    }
}

fn should_prompt_workflow_install(target: &std::path::Path, kit_root: &std::path::Path) -> bool {
    if let (Ok(t_canon), Ok(k_canon)) = (target.canonicalize(), kit_root.canonicalize()) {
        if t_canon == k_canon {
            return false;
        }
    }
    !target.join(".agent-workflow/kit.json").is_file()
        && !target.join(".agent-workflow/WORKFLOW.md").is_file()
}

async fn run_cli() -> Result<u8, String> {
    let args = parse_args()?;
    if args.help {
        print_help();
        return Ok(0);
    }
    if args.subcommand.as_deref() == Some("update") {
        let (cfg_for_lang, _) = AppConfig::load_default_with_origin()
            .unwrap_or_else(|_| (AppConfig::default_with_presets(), false));
        let _ = m_agi::i18n::init_lang_from_config_or_env(&cfg_for_lang.language);
        let kit_root = kit_root_from_exe_or_env();
        let outcome =
            m_agi::updater::check_and_update(&kit_root, m_agi::updater::UpdateOptions::explicit())
                .await;
        return Ok(print_update_outcome(&outcome));
    }
    if args.subcommand.as_deref() == Some("install") {
        let adapter = args.adapter.as_deref().ok_or_else(|| {
            "missing adapter for `m-agi install <adapter>` (e.g. antigravity, claude, codex, cursor, zcode, opencode)".to_string()
        })?;
        let kit_root = kit_root_from_exe_or_env();
        let bridge = LoadoutBridge::new(kit_root, args.target.clone());
        let (code, output) =
            bridge.install_direct(adapter, &args.packs, args.dry_run, args.json)?;
        if code == 0 && !args.dry_run {
            let (cfg_install, _) = AppConfig::load_default_with_origin()
                .unwrap_or_else(|_| (AppConfig::default_with_presets(), false));
            let _ = m_agi::loadout_bridge::export_worker_routing(&args.target, &cfg_install);
        }
        if !output.is_empty() {
            println!("{output}");
        }
        return Ok(u8::try_from(code).unwrap_or(1));
    }
    let (mut cfg, from_disk_config) = AppConfig::load_default_with_origin()
        .unwrap_or_else(|_| (AppConfig::default_with_presets(), false));
    let _ = m_agi::i18n::init_lang_from_config_or_env(&cfg.language);
    let providers = hydrate_and_autoselect(&mut cfg, from_disk_config).await;
    if let Some(ref pid) = args.provider_override {
        if cfg.resolve_provider_spec(pid).is_none() {
            return Err(format!("unknown provider: {pid}"));
        }
        cfg.active_provider = pid.clone();
    }
    if args.providers || args.subcommand.as_deref() == Some("providers") {
        let live = m_agi::provider::catalog::fetch_live_model_catalogs(&cfg).await;
        cfg.apply_live_models(&live);
        let providers = m_agi::provider::discover_providers(&cfg);
        print_providers(&providers, args.json)?;
        return Ok(0);
    }
    if let Some(prompt) = args.prompt {
        return run_headless_prompt(&cfg, args.provider_override.as_deref(), prompt).await;
    }

    if args.subcommand.as_deref() == Some("swarm") && !args.snapshot {
        let task = args.magi_task.trim();
        if task.is_empty() {
            return Err("usage: m-agi swarm \"<task>\"".to_string());
        }
        let kb = build_knowledge_prefix(&args.target);
        let cancel = Arc::new(AtomicBool::new(false));
        let plan =
            m_agi::swarm::plan_swarm(&cfg, &kb.immutable_prefix, task, Arc::clone(&cancel)).await?;
        if !args.json {
            println!("{}", m_agi::swarm::format_plan_markdown(&plan, &cfg));
            println!();
        }
        let (tx, mut rx) = mpsc::channel(128);
        let as_json = args.json;
        let printer = tokio::spawn(async move {
            let mut ended_with_nl = true;
            let mut stdout = io::stdout();
            while let Some(ev) = rx.recv().await {
                if as_json {
                    continue;
                }
                match ev {
                    SwarmEvent::SubagentUpdate(trace) => {
                        let status = match trace.status {
                            SubagentStatus::Running => "RUNNING",
                            SubagentStatus::Done => "DONE",
                            SubagentStatus::Failed => "FAILED",
                        };
                        eprintln!(
                            "[{} {}] {}: {}",
                            trace.role, status, trace.id, trace.summary
                        );
                    }
                    SwarmEvent::SynthesisDelta(chunk) => {
                        ended_with_nl = chunk.ends_with('\n');
                        let _ = stdout.write_all(chunk.as_bytes());
                        let _ = stdout.flush();
                    }
                    _ => {}
                }
            }
            ended_with_nl
        });
        let run_res = m_agi::swarm::execute_swarm_plan(
            cfg.clone(),
            args.target.clone(),
            kb.immutable_prefix,
            plan,
            cancel,
            tx,
        )
        .await?;
        let ended_with_nl = printer.await.unwrap_or(true);
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&run_res).map_err(|e| e.to_string())?
            );
        } else if !ended_with_nl {
            println!();
        }
        return Ok(0);
    }

    let kit_root = kit_root_from_exe_or_env();
    let bridge = LoadoutBridge::new(kit_root.clone(), args.target.clone());
    let bridge_state = bridge.fetch_state(args.adapter.as_deref(), args.preset.as_deref())?;

    if args.list_presets {
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&bridge_state.presets).map_err(|e| e.to_string())?
            );
        } else {
            for p in &bridge_state.presets {
                println!(
                    "{:<16} {:<20} {:>5} tok  {:?}  {}",
                    p.id, p.name, p.startup_tokens, p.packs, p.tagline
                );
            }
        }
        return Ok(0);
    }

    if args.apply {
        let report = bridge.apply(&bridge_state)?;
        let _ = m_agi::loadout_bridge::export_worker_routing(&args.target, &cfg);
        if args.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
        } else {
            println!(
                "Equipped '{}' ({}) -> +{} ~{} -{} | conflicts: {}",
                bridge_state.loadout.preset,
                report.adapter,
                report.created.len(),
                report.updated.len(),
                report.removed.len(),
                report.conflicts.len()
            );
        }
        return Ok(if report.conflicts.is_empty() { 0 } else { 1 });
    }

    let screen = match args.subcommand.as_deref() {
        Some("magi") => ActiveScreen::Council,
        Some("evolve") => ActiveScreen::Evolve,
        Some("settings" | "config" | "models" | "map") => ActiveScreen::Settings,
        Some("harness" | "forge") => ActiveScreen::ExpHarness,
        Some("guide" | "help-ui") => ActiveScreen::Guide,
        Some("chat" | "resume") => ActiveScreen::Chat,
        _ if args.resume.is_some() => ActiveScreen::Chat,
        _ if args.target_explicit || args.preset.is_some() || args.snapshot => {
            ActiveScreen::ExpHarness
        }
        _ => ActiveScreen::Chat,
    };

    let memory = Arc::new(MemoryStore::open_for_workspace(&args.target)?);
    if args.subcommand.as_deref() == Some("evolve") {
        if let Some(en) = args.evolve_toggle {
            memory.set_evolution_enabled(en)?;
            if args.json {
                println!("{{\"evolution_enabled\":{en}}}");
            } else {
                println!("EVOLUTION: {}", if en { "ON" } else { "OFF" });
            }
            return Ok(0);
        }
        let inline_goal = args
            .goal
            .clone()
            .or_else(|| (!args.magi_task.is_empty()).then(|| args.magi_task.clone()));
        if !args.snapshot && (args.cycles.is_some() || inline_goal.is_some()) {
            let kit_root = kit_root_from_exe_or_env();
            let fb = cfg.providers.first().cloned();
            let res = |id: &str| cfg.resolve_provider_spec(id).or_else(|| fb.clone());
            let (Some(proposer), Some(m), Some(b), Some(c)) = (
                res(&cfg.active_provider),
                res(&cfg.council.melchior),
                res(&cfg.council.balthasar),
                res(&cfg.council.casper),
            ) else {
                return Err("no configured providers available".into());
            };
            let kb = build_knowledge_prefix(&args.target);
            let req = EvolveRequest {
                workspace: args.target.clone(),
                kit_root,
                memory: Arc::clone(&memory),
                proposer,
                council_profiles: [m, b, c],
                sterile_knowledge: kb.immutable_prefix,
                goal: inline_goal.unwrap_or_else(|| {
                    m_agi::i18n::tr(
                        "Autonomous improvement from session failure signals",
                        "Автономное улучшение по сигналам ошибок сессии",
                    )
                    .into()
                }),
                cycles: args.cycles.unwrap_or(1),
                parent_id: None,
                cancel: Arc::new(AtomicBool::new(false)),
            };
            let (tx, mut rx) = mpsc::channel(128);
            let as_json = args.json;
            let printer = tokio::spawn(async move {
                while let Some(ev) = rx.recv().await {
                    if !as_json {
                        if let EvolveEvent::Phase { cycle, label } = ev {
                            eprintln!("[GEN cycle {cycle}] {label}");
                        }
                    }
                }
            });
            let gens = run_evolution_loop(req, tx).await?;
            let _ = printer.await;
            if args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&gens).map_err(|e| e.to_string())?
                );
            } else {
                for g in &gens {
                    println!(
                        "GEN #{:02} [{}] {} — {}",
                        g.id,
                        g.kind.badge(),
                        g.status.badge(),
                        g.title
                    );
                }
            }
            return Ok(0);
        }
    }

    let mut ui_model = UiModel::new(screen, cfg, providers, bridge_state);
    ui_model.catalog = m_agi::skill_hub::load_catalog_cached(&kit_root);
    if args.subcommand.as_deref() == Some("models") {
        ui_model.settings_tab = m_agi::tui::state::SettingsTab::Models;
    } else if args.subcommand.as_deref() == Some("map") {
        ui_model.settings_tab = m_agi::tui::state::SettingsTab::Map;
    }
    refresh_evolve_state(&mut ui_model, &memory);
    if screen == ActiveScreen::Council && !args.magi_task.is_empty() {
        ui_model.council_task = args.magi_task;
    }

    if args.snapshot {
        println!("{}", render_snapshot(&ui_model, args.width, args.height)?);
        return Ok(0);
    }

    if m_agi::updater::auto_update_enabled() && std::io::IsTerminal::is_terminal(&std::io::stdout())
    {
        let kit_root = kit_root_from_exe_or_env();
        if let m_agi::updater::UpdateOutcome::Updated { binary_path, .. } =
            m_agi::updater::check_and_update(&kit_root, m_agi::updater::UpdateOptions::prelaunch())
                .await
        {
            eprintln!(
                "{}",
                m_agi::i18n::tr(
                    "m-agi: restarting with updated version...",
                    "m-agi: перезапускаю новую версию...",
                )
            );
            let _ = m_agi::updater::reexec_updated_binary(&binary_path);
        }
    }

    let knowledge = build_knowledge_prefix(&args.target);
    let mut ctx_engine = ContextEngine::new("default", knowledge);
    if let Some(ref target_id) = args.resume {
        if target_id.is_empty() {
            match m_agi::tui::controller::restore_latest_chat_session(
                &mut ui_model,
                &mut ctx_engine,
                &memory,
            ) {
                Ok(Some(title)) => ui_model.status_msg = format!("RESUMED: {title}"),
                Ok(None) => {
                    ui_model.status_msg = m_agi::i18n::tr(
                        "RESUME: no saved sessions",
                        "RESUME: нет сохранённых сессий",
                    )
                    .into()
                }
                Err(e) => ui_model.status_msg = format!("RESUME ERROR: {e}"),
            }
        } else {
            match m_agi::tui::controller::restore_chat_session_into_active(
                &mut ui_model,
                &mut ctx_engine,
                &memory,
                target_id,
            ) {
                Ok(title) => ui_model.status_msg = format!("RESUMED: {title}"),
                Err(e) => return Err(e),
            }
        }
    }
    if screen == ActiveScreen::Chat && should_prompt_workflow_install(&args.target, &kit_root) {
        ui_model.workflow_install_prompt = Some(true);
    }
    run_tui(ui_model, bridge, memory, ctx_engine).await?;
    Ok(0)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run_cli().await {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            eprintln!("m-agi error: {err}");
            ExitCode::from(2)
        }
    }
}

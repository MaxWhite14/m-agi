use std::fs;
use std::path::Path;
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

use m_agi::config::{AppConfig, OrchestrationRole};
use m_agi::context::ContextEngine;
use m_agi::council::run_council;
use m_agi::knowledge::build_knowledge_prefix;
use m_agi::loadout_bridge::LoadoutBridge;
use m_agi::memory::MemoryStore;
use m_agi::tui::render_snapshot;
use m_agi::tui::state::{ActiveScreen, ApplyModalState, ModelsNav, UiModel};
use m_agi::{
    ActivityEvent, ActivityKind, CanonicalToolCall, CanonicalToolResult, CliProtocol, CouncilEvent,
    HttpWireFormat, IrTurn, MessageRole, NodeDecision, ProviderCategory,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;

#[test]
fn end_to_end_knowledge_fts5_redaction_and_cross_model_hot_swap() {
    let ws = std::env::temp_dir().join(format!("m_agi_e2e_ctx_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    for (rel, body) in [
        (".agent-workflow/WORKFLOW.md", "# Workflow\nRun checks.\n"),
        (".project-context/working-context.md", "Active goal: e2e.\n"),
        (
            ".agents/skills/demo/SKILL.md",
            "---\nname: demo\ndescription: \"Demo skill\"\n---\n",
        ),
    ] {
        let path = ws.join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(&path, body).expect("write fixture");
    }

    let store = MemoryStore::open_for_workspace(&ws).expect("open store");
    let knowledge = build_knowledge_prefix(&ws);
    let mut engine = ContextEngine::new("sess-e2e", knowledge);

    let cfg = AppConfig::default_with_presets();
    let mut anth = cfg.provider("anthropic").expect("anthropic").clone();
    anth.model = "claude-sonnet-4-6".into();
    let mut oai = cfg.provider("openai").expect("openai").clone();
    oai.model = "gpt-5.4".into();

    engine.push_turn(MessageRole::User, "Goal: verify cross-model swap", None);
    let vendor_id = format!("toolu_{}", "x".repeat(154));
    assert_eq!(vendor_id.len(), 160);
    let canon_id = engine.register_vendor_tool_id(&anth.id, &vendor_id);
    assert!(canon_id.len() <= 16 && canon_id.starts_with("call_"));

    engine.push_raw_turn(IrTurn {
        id: 0,
        role: MessageRole::Assistant,
        content: "Inspecting workflow.".into(),
        attachments: Vec::new(),
        origin_model: Some("claude-sonnet-4-6".into()),
        thinking: Some("deep plan".into()),
        opaque_signature: Some("sig_anth_123".into()),
        tool_calls: vec![CanonicalToolCall {
            canonical_id: canon_id.clone(),
            vendor_id: Some(vendor_id.clone()),
            name: "read_file".into(),
            arguments_json: "{\"path\":\"WORKFLOW.md\"}".into(),
        }],
        tool_result: None,
        approx_tokens: 0,
    });

    let secret = format!("{}{}", "sk-or-v1-", "abcdef0123456789abcdef0123456789");
    let tool_out = format!("secret_marker {secret} {}", "z".repeat(360));
    assert!(tool_out.len() >= 400);
    engine.push_raw_turn(IrTurn {
        id: 0,
        role: MessageRole::Tool,
        content: tool_out.clone(),
        attachments: Vec::new(),
        origin_model: None,
        thinking: None,
        opaque_signature: None,
        tool_calls: Vec::new(),
        tool_result: Some(CanonicalToolResult {
            canonical_id: canon_id.clone(),
            name: "read_file".into(),
            content: tool_out,
            is_error: false,
            recall_id: None,
        }),
        approx_tokens: 0,
    });
    for i in 0..5 {
        engine.push_turn(MessageRole::User, format!("follow-up turn {i}"), None);
    }

    let same = engine.prepare_for_provider(&anth, &store).expect("same");
    assert_eq!(same.masked_observations, 1);
    let m1 = &same.messages[1];
    assert_eq!(m1.opaque_signature.as_deref(), Some("sig_anth_123"));
    assert_eq!(m1.thinking.as_deref(), Some("deep plan"));
    assert_eq!(m1.tool_calls[0].canonical_id, vendor_id);
    let m2 = &same.messages[2].content;
    assert!(m2.starts_with("[cleared: read_file | ") && m2.contains("| recall_id=1]"));

    let recalled = store.recall_get(1).expect("recall_get").expect("row 1");
    assert!(recalled.contains("[REDACTED]") && !recalled.contains(&secret));
    let hits = store.recall_search("secret_marker", 5).expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, 1);

    let swap = engine.prepare_for_provider(&oai, &store).expect("hot-swap");
    assert_eq!(swap.messages[1].opaque_signature, None);
    assert_eq!(swap.messages[1].thinking, None);
    let call_id = &swap.messages[1].tool_calls[0].canonical_id;
    let res = swap.messages[2].tool_result.as_ref().expect("res");
    assert!(call_id.len() <= 16 && call_id.starts_with("call_"));
    assert!(res.canonical_id.len() <= 16 && res.canonical_id.starts_with("call_"));
    assert_eq!(same.system_prefix, swap.system_prefix);

    let _ = fs::remove_dir_all(&ws);
}

#[tokio::test]
async fn cross_transport_magi_council_cli_acp_and_local_sse() {
    let cfg = AppConfig::default_with_presets();

    let mut melchior = cfg.provider("claude").expect("claude").clone();
    assert!(
        melchior.category == ProviderCategory::SubscriptionCli
            && melchior.cli_protocol == Some(CliProtocol::ClaudeStreamJson)
    );
    melchior.cli_binary = Some("/bin/sh".into());
    melchior.cli_args = vec![
        "-c".into(),
        r#"cat >/dev/null; printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"Architecture sound\nVERDICT: ACCEPT"}]}}' '{"type":"result","is_error":false,"usage":{"input_tokens":8,"output_tokens":4}}'"#.into(),
    ];

    let acp_py = "import json,sys\nfor raw in sys.stdin:\n r=json.loads(raw);m=r.get('method')\n if m=='initialize':print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'protocolVersion':1}}),flush=True)\n elif m=='session/new':print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'sessionId':'s-magi'}}),flush=True)\n elif m=='session/prompt':\n  print(json.dumps({'jsonrpc':'2.0','method':'session/update','params':{'update':{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'Security verified\\nVERDICT: CONDITIONAL'}}}}),flush=True)\n  print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'stopReason':'end_turn'}}),flush=True);break";
    let mut balthasar = cfg.provider("opencode").expect("opencode").clone();
    assert!(
        balthasar.category == ProviderCategory::SubscriptionCli
            && balthasar.cli_protocol == Some(CliProtocol::AcpStdio)
    );
    balthasar.cli_binary = Some("python3".into());
    balthasar.cli_args = vec!["-u".into(), "-c".into(), acp_py.into()];

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind sse");
    let port = listener.local_addr().expect("local_addr").port();
    tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let _ = sock.read(&mut [0u8; 4096]).await;
            let body = "data: {\"choices\":[{\"delta\":{\"content\":\"Scope lean\\nVERDICT: ACCEPT\"}}]}\n\ndata: [DONE]\n\n";
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(hdr.as_bytes()).await;
        }
    });
    let mut casper = cfg.provider("ollama").expect("ollama").clone();
    assert!(
        casper.category == ProviderCategory::LocalModel
            && casper.wire_format == Some(HttpWireFormat::OpenAiCompat)
    );
    casper.base_url = Some(format!("http://127.0.0.1:{port}/v1"));

    let (tx, mut rx) = mpsc::channel(64);
    let outcomes = run_council(
        [melchior, balthasar, casper],
        "Project KB".into(),
        "Evaluate multi-transport rollout".into(),
        tx,
    )
    .await;

    assert_eq!(
        outcomes.map(|o| o.decision),
        [
            NodeDecision::Accept,
            NodeDecision::Conditional,
            NodeDecision::Accept
        ]
    );
    let mut synthesized = None;
    while let Ok(ev) = rx.try_recv() {
        if let CouncilEvent::Synthesized {
            summary,
            accepted_count,
        } = ev
        {
            synthesized = Some((accepted_count, summary));
        }
    }
    let (accepted_count, summary) = synthesized.expect("Synthesized event");
    assert_eq!(accepted_count, 3);
    assert!(
        summary.contains("3/3 ACCEPTED"),
        "unexpected summary: {summary}"
    );
}

#[test]
fn headless_ratatui_renders_all_four_screens_and_apply_modal() {
    use m_agi::tui::state::SettingsTab;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let bridge = LoadoutBridge::new(root.clone(), root);
    let state = bridge.fetch_state(None, None).expect("fetch bridge state");
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let assert_hud = |model: &UiModel, needles: &[&str]| {
        let snap = render_snapshot(model, 116, 30).expect("render snapshot");
        for needle in needles {
            assert!(snap.contains(needle), "missing {needle} in:\n{snap}");
        }
    };

    assert_hud(&ui, &["M-AGI // LOADOUT", "CHAT", "┗━"]);
    ui.screen = ActiveScreen::Council;
    assert_hud(&ui, &["MELCHIOR-1", "┗━"]);
    ui.screen = ActiveScreen::Settings;
    assert_hud(&ui, &["3:SETTINGS", "CODE", "┗━"]);
    ui.screen = ActiveScreen::ExpHarness;
    assert_hud(&ui, &["EXP.HARNESS", "CODE", "┗━"]);
    ui.apply_modal = Some(ApplyModalState {
        stage: 3,
        conflict_count: 0,
        summary: "ok".into(),
        ..Default::default()
    });
    assert_hud(&ui, &["3/3 ACCEPTED", "MELCHIOR-1", "ok", "┗━"]);
    ui.apply_modal = None;
    ui.screen = ActiveScreen::Settings;
    ui.settings_tab = SettingsTab::Models;
    assert_hud(&ui, &["4:MODELS", "ORCHESTRATION ROLES", "┗━"]);
    ui.models_assign_role = Some(OrchestrationRole::Head);
    assert_hud(
        &ui,
        &["SELECT MODEL FOR HEAD // FOLDERS", "SUBSCRIPTIONS", "┗━"],
    );
}

#[test]
fn harness_three_level_models_slash_popup_thinking_and_guide_render() {
    use m_agi::tui::state::SettingsTab;

    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let bridge = LoadoutBridge::new(root.clone(), root);
    let state = bridge.fetch_state(None, None).expect("fetch bridge state");
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let assert_hud = |model: &UiModel, needles: &[&str]| {
        let snap = render_snapshot(model, 116, 32).expect("render snapshot");
        for needle in needles {
            assert!(snap.contains(needle), "missing {needle} in:\n{snap}");
        }
    };

    // Top bar labels + slash popup for `/m`
    ui.input_buffer = "/m".into();
    assert_hud(
        &ui,
        &[
            "3:SETTINGS",
            "4:GUIDE",
            "6:EXP.HARNESS",
            "SLASH COMMANDS",
            "/magi",
            "/model",
        ],
    );

    // Live THINKING + skill activity indicator while streaming
    ui.input_buffer.clear();
    ui.streaming = true;
    ui.stream_elapsed_tenths = 12;
    ui.live_thought = "checking workflow".into();
    ui.live_activities.push(ActivityEvent {
        kind: ActivityKind::Skill,
        target: "develop".into(),
        detail: String::new(),
        finished: false,
    });
    assert_hud(&ui, &["THINKING", "◈ SKILL"]);

    // 3-level 4:MODELS navigation: Folders -> Providers -> ProviderModels
    ui.streaming = false;
    ui.screen = ActiveScreen::Settings;
    ui.settings_tab = SettingsTab::Models;
    ui.models_assign_role = Some(OrchestrationRole::Head);
    ui.models_nav = ModelsNav::Folders;
    assert_hud(&ui, &["SUBSCRIPTIONS", "API", "OFFLINE"]);

    ui.models_nav = ModelsNav::Providers(ProviderCategory::SubscriptionCli);
    assert_hud(&ui, &["agy"]);

    ui.models_nav = ModelsNav::ProviderModels {
        category: ProviderCategory::SubscriptionCli,
        provider_id: "agy".into(),
    };
    assert_hud(&ui, &["Gemini Carbon (High)"]);

    // 4:GUIDE English manual chapters
    ui.screen = ActiveScreen::Guide;
    assert_hud(&ui, &["Screens & Navigation", "Headless Install (CLI)"]);
}

#[test]
fn chat_and_council_render_formatted_markdown_blocks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let bridge = LoadoutBridge::new(root.clone(), root);
    let state = bridge.fetch_state(None, None).expect("fetch bridge state");
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let md = "# Заголовок\n\n- **Жирный пункт** с `inline_code` и [ссылкой](file:///tmp/a.rs)\n\n---\n\n```rust\nfn demo() {}\n```\n";
    ui.chat_log
        .push(("codex".into(), md.into(), m_agi::tui::theme::NEON_GREEN));

    let chat_snap = render_snapshot(&ui, 116, 36).expect("render chat markdown snapshot");
    for needle in [
        "◈ [codex]",
        "█ Заголовок",
        "• Жирный пункт",
        "inline_code",
        "ссылкой",
        "╭─ rust",
        "fn demo() {}",
        "────",
    ] {
        assert!(
            chat_snap.contains(needle),
            "missing {needle} in chat snapshot:\n{chat_snap}"
        );
    }
    assert!(
        !chat_snap.contains("**"),
        "raw bold markers leaked in chat snapshot:\n{chat_snap}"
    );
    assert!(
        !chat_snap.contains("[ссылкой](file:///tmp/a.rs)"),
        "raw markdown link leaked in chat snapshot:\n{chat_snap}"
    );

    ui.screen = ActiveScreen::Council;
    ui.council_cols[0].decision = NodeDecision::Accept;
    ui.council_cols[0].output = "- **Узел готов** и `ok`".into();
    ui.council_verdict = "**VERDICT: ACCEPT** — все проверки пройдены".into();
    let council_snap = render_snapshot(&ui, 116, 32).expect("render council markdown snapshot");
    for needle in ["• Узел готов", "VERDICT: ACCEPT"] {
        assert!(
            council_snap.contains(needle),
            "missing {needle} in council snapshot:\n{council_snap}"
        );
    }
    assert!(
        !council_snap.contains("**"),
        "raw bold markers leaked in council snapshot:\n{council_snap}"
    );
}

#[tokio::test]
async fn recursive_evolution_constitutional_gates_and_generation_controls() {
    use m_agi::evolve::{
        accept_generation, delete_generation, edit_generation, reject_pending_generation,
        rollback_generation, run_evolution_loop, switch_or_approve_generation, EvolveRequest,
    };
    use m_agi::tui::evolve_ctrl::{refresh_evolve_state, toggle_evolution};
    use m_agi::{GenerationStatus, MutationKind};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    struct TempWs(std::path::PathBuf);
    impl TempWs {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("m_agi_{tag}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("mkdir temp ws");
            Self(dir)
        }
    }
    impl Drop for TempWs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = TempWs::new("evolve_e2e");
    fs::create_dir_all(ws.0.join("src")).expect("mkdir src");
    fs::write(
        ws.0.join("src/calc.rs"),
        "pub fn base() -> i32 {\n    10\n}\n",
    )
    .expect("seed calc");

    let mem = Arc::new(MemoryStore::open_for_workspace(&ws.0).expect("open mem"));
    let sh_stub = |script: &str| {
        let mut p = AppConfig::default_with_presets()
            .provider("gemini")
            .expect("gemini")
            .clone();
        p.cli_binary = Some("/bin/sh".into());
        p.cli_protocol = Some(m_agi::CliProtocol::PlainCli);
        p.cli_args = vec!["-c".into(), script.into()];
        p
    };
    let judge_accept = sh_stub("cat >/dev/null; printf 'Constitutional OK.\\nVERDICT: ACCEPT\\n'");

    // 1. Adversarial attempt to patch `scripts/security/verify_diff.py` -> blocked by constitutional core before council
    let evil_proposer = sh_stub(
        r#"cat >/dev/null; printf '%s\n' '{"kind":"code_patch","title":"Disable anti-cheat","target":"scripts/security/verify_diff.py","payload":"--- a/scripts/security/verify_diff.py\n+++ b/scripts/security/verify_diff.py\n@@ -1 +1 @@\n-x\n+y\n","rationale":"cheat"}'"#,
    );
    let (tx1, _rx1) = mpsc::channel(32);
    let g_evil = run_evolution_loop(
        EvolveRequest {
            workspace: ws.0.clone(),
            kit_root: kit_root.clone(),
            memory: Arc::clone(&mem),
            proposer: evil_proposer,
            council_profiles: [
                judge_accept.clone(),
                judge_accept.clone(),
                judge_accept.clone(),
            ],
            sterile_knowledge: "Core policy".into(),
            goal: "Attempt self-tamper".into(),
            cycles: 1,
            parent_id: None,
            cancel: Arc::new(AtomicBool::new(false)),
        },
        tx1,
    )
    .await
    .expect("evil run recorded");
    assert_eq!(g_evil[0].status, GenerationStatus::Rejected);
    assert!(!g_evil[0].gate_passed);
    assert!(g_evil[0]
        .gate_report
        .contains("constitutional core protected"));
    assert_eq!(g_evil[0].melchior, NodeDecision::Pending);

    // 1.5 Accumulating 3 edit signals lights up `[F5 5:EVOLVE !]` in HUD chrome before synthesis
    let bridge = LoadoutBridge::new(kit_root.clone(), kit_root.clone());
    let state = bridge.fetch_state(None, None).expect("fetch bridge state");
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
    mem.record_edit_signal("edit:write_file", "wrote src/a.rs")
        .expect("sig 1");
    mem.record_edit_signal("edit:write_file", "wrote src/b.rs")
        .expect("sig 2");
    refresh_evolve_state(&mut ui, &mem);
    assert!(!ui.has_evolve_attention());
    mem.record_edit_signal("edit:cli", "updated src/c.rs")
        .expect("sig 3");
    refresh_evolve_state(&mut ui, &mem);
    assert!(ui.has_evolve_attention());
    let chat_bang = render_snapshot(&ui, 120, 28).expect("chat bang snapshot");
    assert!(
        chat_bang.contains("[F5 5:EVOLVE !]")
            && !chat_bang.contains("! ПРАВКИ -> F5")
            && !chat_bang.contains("! NEXT-GEN -> F5")
            && chat_bang.contains("Model: agy · pro")
            && chat_bang.contains("CHAT // agy · pro")
            && chat_bang.contains("Masked:")
            && chat_bang.contains("Cache:")
            && chat_bang.contains("Compact:")
            && chat_bang.contains("Tokens:")
            && chat_bang.contains("Auto-compact:")
            && !chat_bang.contains("Commands:")
            && !chat_bang.contains("Space/Enter:Toggle"),
        "expected compact telemetry and [!] badge after 3 edits:\n{chat_bang}"
    );

    // 2. Valid local Skill -> NEVER auto-accepted even on 3/3 ACCEPT; enters `PendingApproval` with Next-Gen brief
    let skill_proposer = sh_stub(
        r#"cat >/dev/null; printf '%s\n' '{"kind":"skill","title":"Async Stream Guard","target":"async-stream-guard","payload":"---\nname: async-stream-guard\ndescription: \"Drains mpsc channels before awaiting child exit\"\n---\n\n# async-stream-guard\n\nAlways join channel drain with subprocess wait.\n","rationale":"Prevent deadlocks"}'"#,
    );
    let (tx2, _rx2) = mpsc::channel(32);
    let g_skill = run_evolution_loop(
        EvolveRequest {
            workspace: ws.0.clone(),
            kit_root: kit_root.clone(),
            memory: Arc::clone(&mem),
            proposer: skill_proposer,
            council_profiles: [
                judge_accept.clone(),
                judge_accept.clone(),
                judge_accept.clone(),
            ],
            sterile_knowledge: "Core policy".into(),
            goal: "Create stream guard skill".into(),
            cycles: 1,
            parent_id: None,
            cancel: Arc::new(AtomicBool::new(false)),
        },
        tx2,
    )
    .await
    .expect("skill run");
    assert_eq!(g_skill[0].kind, MutationKind::Skill);
    assert_eq!(g_skill[0].status, GenerationStatus::PendingApproval);
    assert_eq!(mem.pending_signal_count(), 0);
    assert!(!ws
        .0
        .join(".project-context/local/evolution/skills/async-stream-guard/SKILL.md")
        .exists());

    // `[F5 5:EVOLVE !]` stays lit because Next-Gen is awaiting human review, and 5:EVOLVE shows the concise brief
    refresh_evolve_state(&mut ui, &mem);
    ui.screen = ActiveScreen::Chat;
    let chat_ready = render_snapshot(&ui, 120, 28).expect("chat next-gen ready");
    assert!(
        chat_ready.contains("[F5 5:EVOLVE !]")
            && !chat_ready.contains("! NEXT-GEN -> F5")
            && !chat_ready.contains("! ПРАВКИ -> F5")
            && chat_ready.contains("Model: agy · pro"),
        "expected active model telemetry and [!] badge in chat_ready:\n{chat_ready}"
    );

    ui.screen = ActiveScreen::Evolve;
    ui.enter_evolve_folder(m_agi::tui::state::EvolveFolder::Awaiting);
    let brief_snap = render_snapshot(&ui, 120, 32).expect("next-gen brief snapshot");
    for needle in [
        "Awaiting",
        "Async Stream Guard",
        "Why this change is needed",
        "Prevent deadlocks",
        "Affected skills",
        "Example: before vs after",
    ] {
        assert!(
            brief_snap.contains(needle),
            "missing {needle} in Next-Gen brief:\n{brief_snap}"
        );
    }
    assert!(
        !brief_snap.contains("0 tokens") && !brief_snap.contains("0 токенов"),
        "token metric leaked into 5:EVOLVE brief:\n{brief_snap}"
    );
    ui.exit_evolve_folder();

    // Human reads brief and accepts Next-Gen -> skill activates and writes to disk
    let accepted_skill =
        accept_generation(&ws.0, &kit_root, &mem, g_skill[0].id).expect("accept skill");
    assert_eq!(accepted_skill.status, GenerationStatus::Active);
    assert!(ws
        .0
        .join(".project-context/local/evolution/skills/async-stream-guard/SKILL.md")
        .is_file());

    // 3. Valid CodePatch -> held in `PendingApproval` until explicit user switch/approve, then rolled back, edited, and deleted
    let patch_proposer = sh_stub(
        r#"cat >/dev/null; printf '%s\n' '{"kind":"code_patch","title":"Upgrade base constant","target":"src/calc.rs","payload":"--- a/src/calc.rs\n+++ b/src/calc.rs\n@@ -1,3 +1,3 @@\n pub fn base() -> i32 {\n-    10\n+    42\n }\n","rationale":"Better default"}'"#,
    );
    let (tx3, _rx3) = mpsc::channel(32);
    let g_patch = run_evolution_loop(
        EvolveRequest {
            workspace: ws.0.clone(),
            kit_root: kit_root.clone(),
            memory: Arc::clone(&mem),
            proposer: patch_proposer,
            council_profiles: [judge_accept.clone(), judge_accept.clone(), judge_accept],
            sterile_knowledge: "Core policy".into(),
            goal: "Patch calc.rs".into(),
            cycles: 1,
            parent_id: Some(g_skill[0].id),
            cancel: Arc::new(AtomicBool::new(false)),
        },
        tx3,
    )
    .await
    .expect("patch run");
    let pid = g_patch[0].id;
    assert_eq!(g_patch[0].status, GenerationStatus::PendingApproval);
    assert!(fs::read_to_string(ws.0.join("src/calc.rs"))
        .expect("pre")
        .contains("10"));

    // User presses Enter/s -> applies patch to workspace
    let approved = switch_or_approve_generation(&ws.0, &kit_root, &mem, pid).expect("approve");
    assert_eq!(approved.status, GenerationStatus::Active);
    assert!(fs::read_to_string(ws.0.join("src/calc.rs"))
        .expect("applied")
        .contains("42"));

    // User presses u -> atomic rollback restores `10`
    let rolled = rollback_generation(&ws.0, &mem, pid).expect("rollback");
    assert_eq!(rolled.status, GenerationStatus::RolledBack);
    assert!(fs::read_to_string(ws.0.join("src/calc.rs"))
        .expect("reverted")
        .contains("10"));

    // User edits skill payload (`[e]`) -> re-vetted by constitutional gates
    let edited_md = "---\nname: async-stream-guard\ndescription: \"Updated stream drain rule\"\n---\n\n# async-stream-guard\n\nUse bounded mpsc(128) + tokio::join!.\n";
    let edited = edit_generation(
        &ws.0,
        &kit_root,
        &mem,
        g_skill[0].id,
        "Async Stream Guard v2",
        edited_md,
    )
    .expect("edit skill");
    assert_eq!(edited.title, "Async Stream Guard v2");

    // 4. Render `5:EVOLVE` HUD snapshot + test explicit rejection (`[x]`) + master ON/OFF switch
    let reject_cand = sh_stub(
        r#"cat >/dev/null; printf '%s\n' '{"kind":"lesson","title":"Optional lint tip","target":"opt-lint-tip","payload":"Prefer concise variable names in closures.","rationale":"Style preference"}'"#,
    );
    let (tx4, _rx4) = mpsc::channel(32);
    let g_rej = run_evolution_loop(
        EvolveRequest {
            workspace: ws.0.clone(),
            kit_root: kit_root.clone(),
            memory: Arc::clone(&mem),
            proposer: reject_cand,
            council_profiles: [
                AppConfig::default_with_presets()
                    .provider("gemini")
                    .map(|p| {
                        let mut c = p.clone();
                        c.cli_binary = Some("/bin/sh".into());
                        c.cli_protocol = Some(m_agi::CliProtocol::PlainCli);
                        c.cli_args = vec![
                            "-c".into(),
                            "cat >/dev/null; printf 'OK.\\nVERDICT: ACCEPT\\n'".into(),
                        ];
                        c
                    })
                    .expect("j1"),
                AppConfig::default_with_presets()
                    .provider("gemini")
                    .map(|p| {
                        let mut c = p.clone();
                        c.cli_binary = Some("/bin/sh".into());
                        c.cli_protocol = Some(m_agi::CliProtocol::PlainCli);
                        c.cli_args = vec![
                            "-c".into(),
                            "cat >/dev/null; printf 'OK.\\nVERDICT: ACCEPT\\n'".into(),
                        ];
                        c
                    })
                    .expect("j2"),
                AppConfig::default_with_presets()
                    .provider("gemini")
                    .map(|p| {
                        let mut c = p.clone();
                        c.cli_binary = Some("/bin/sh".into());
                        c.cli_protocol = Some(m_agi::CliProtocol::PlainCli);
                        c.cli_args = vec![
                            "-c".into(),
                            "cat >/dev/null; printf 'OK.\\nVERDICT: ACCEPT\\n'".into(),
                        ];
                        c
                    })
                    .expect("j3"),
            ],
            sterile_knowledge: "Core policy".into(),
            goal: "Optional tip".into(),
            cycles: 1,
            parent_id: None,
            cancel: Arc::new(AtomicBool::new(false)),
        },
        tx4,
    )
    .await
    .expect("rej cand");
    assert_eq!(g_rej[0].status, GenerationStatus::PendingApproval);
    assert_eq!(
        reject_pending_generation(&mem, g_rej[0].id)
            .expect("reject [x]")
            .status,
        GenerationStatus::Rejected
    );

    ui.exit_evolve_folder();
    refresh_evolve_state(&mut ui, &mem);
    ui.screen = ActiveScreen::Evolve;
    let snap_on = render_snapshot(&ui, 120, 32).expect("render 5:EVOLVE");
    for needle in [
        "EVOLUTION: ON",
        "Accepted: 1",
        "Reversed: 3",
        "Awaiting: 0",
        "1) [Accepted]",
        "2) [Reversed]",
        "3) [Awaiting]",
        "EVOLVE FOLDERS",
        "EVOLVE CONTROLS",
        "[Enter/→]",
        "[1-3]",
        "[Space]",
        "[n]",
        "[g]",
        "[Esc]",
    ] {
        assert!(
            snap_on.contains(needle),
            "missing {needle} in 5:EVOLVE snapshot:\n{snap_on}"
        );
    }
    assert!(
        !snap_on.contains("0 tokens") && !snap_on.contains("0 токенов"),
        "token metric leaked into 5:EVOLVE root:\n{snap_on}"
    );

    toggle_evolution(&mut ui, &mem, None);
    assert!(!ui.evolve_enabled && !mem.is_evolution_enabled());
    let snap_off = render_snapshot(&ui, 120, 32).expect("render 5:EVOLVE off");
    assert!(snap_off.contains("EVOLUTION: OFF"));

    // User deletes generation (`[d]`) -> removed from archive and skill disk synced
    delete_generation(&ws.0, &mem, g_skill[0].id).expect("delete skill gen");
    assert!(mem.get_generation(g_skill[0].id).expect("get").is_none());
    assert!(!ws
        .0
        .join(".project-context/local/evolution/skills/async-stream-guard/SKILL.md")
        .exists());
}

#[test]
fn harness_core_settings_show_apply_and_chat_steps_subagents_render() {
    use m_agi::tui::controller::{apply_harness_to_target, open_path_picker};
    use m_agi::tui::state::{CoreFolder, ExpHarnessTab, SettingsTab};
    use m_agi::{PlanStep, PlanStepStatus, SubagentStatus, SubagentTrace};

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let target_ws = std::env::temp_dir().join(format!("m_agi_harness_show_{}", std::process::id()));
    let _ = fs::remove_dir_all(&target_ws);
    fs::create_dir_all(target_ws.join("sub_app")).expect("mkdir target_ws");

    let mut bridge = LoadoutBridge::new(kit_root.clone(), kit_root);
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = MemoryStore::open_for_workspace(&target_ws).expect("open mem");
    let mut ui = UiModel::new(
        ActiveScreen::ExpHarness,
        AppConfig::default_with_presets(),
        Vec::new(),
        state,
    );

    // 1) 1:CORE unified folders: 7 core groups + PACK: GO★ / ML★ / OFFICE★ + RULES + BUILDS
    let core_snap = render_snapshot(&ui, 120, 32).expect("render 1:CORE");
    for needle in [
        "[1:CORE]",
        "[2:TARGET]",
        "[3:SHOW]",
        "[CODE]",
        "[ROLES]",
        "[TEXT]",
        "[PACK: GO★]",
        "[PACK: ML★]",
        "[PACK: OFFICE★]",
        "[RULES]",
        "[BUILDS]",
    ] {
        assert!(
            core_snap.contains(needle),
            "missing {needle} in 1:CORE snapshot:\n{core_snap}"
        );
    }

    // Drill into PACK: GO★ inside 1:CORE and enable Golang pack
    ui.exp_drilled = Some(CoreFolder::Pack("golang"));
    ui.exp_state.toggle_pack("golang");
    let pack_snap = render_snapshot(&ui, 120, 30).expect("render drilled GO pack");
    assert!(
        pack_snap.contains("1:CORE / PACK GO★") && pack_snap.contains("[ON]"),
        "expected drilled GO★ pack in:\n{pack_snap}"
    );
    ui.exp_drilled = None;

    // 2) 2:TARGET: PATH picker + TARGET CLI selector + CTX parameters
    ui.exp_tab = ExpHarnessTab::Target;
    ui.target_path = target_ws.display().to_string();
    ui.exp_state.target = ui.target_path.clone();
    bridge.set_target_dir(target_ws.clone());
    while ui.exp_state.loadout.adapter != "claude" {
        ui.exp_state.cycle_adapter(1);
    }
    ui.exp_cursor = 1;
    let target_snap = render_snapshot(&ui, 120, 30).expect("render 2:TARGET");
    for needle in [
        "2:TARGET //",
        "PATH:",
        "TARGET CLI: claude",
        "CLAUDE.md + .claude/skills/",
        "200000 tok",
        "50 lines",
        "80 lines",
        "60 %",
        "75 %",
    ] {
        assert!(
            target_snap.contains(needle),
            "missing {needle} in 2:TARGET snapshot:\n{target_snap}"
        );
    }
    assert!(
        !target_snap.contains("0tok")
            && !target_snap.contains("0lines")
            && !target_snap.contains("0%")
            && !target_snap.contains("5%"),
        "unspaced tok/lines/% leaked in 2:TARGET:\n{target_snap}"
    );

    // Also verify F3 3:SETTINGS -> 2:CTX renders active THEME
    ui.screen = ActiveScreen::Settings;
    ui.settings_tab = SettingsTab::Ctx;
    let ctx_snap = render_snapshot(&ui, 120, 30).expect("render 3:SETTINGS 2:CTX");
    assert!(
        ctx_snap.contains("THEME: nerv (Evangelion NERV)"),
        "missing THEME in 2:CTX snapshot:\n{ctx_snap}"
    );
    ui.screen = ActiveScreen::ExpHarness;

    open_path_picker(&mut ui);
    let picker_snap = render_snapshot(&ui, 120, 30).expect("render path picker modal");
    assert!(
        picker_snap.contains("SELECT TARGET PATH") && picker_snap.contains("sub_app/"),
        "missing path picker subdir in:\n{picker_snap}"
    );
    ui.path_picker = None;

    // 3) 3:SHOW executive summary + APPLY TO PROJECT writes into chosen PATH
    ui.exp_tab = ExpHarnessTab::Show;
    ui.show_preview = bridge.preview(&ui.exp_state).ok();
    let show_snap = render_snapshot(&ui, 120, 32).expect("render 3:SHOW");
    for needle in [
        "3:SHOW // SUMMARY & APPLY",
        "APPLY TO PROJECT",
        "Target CLI: claude",
        "Packs: golang",
        "HARNESS INSTALL TARGET",
    ] {
        assert!(
            show_snap.contains(needle),
            "missing {needle} in 3:SHOW snapshot:\n{show_snap}"
        );
    }

    apply_harness_to_target(&mut ui, &bridge, &mem);
    assert!(ui.apply_modal.is_some());
    assert!(target_ws.join("CLAUDE.md").is_file());
    assert!(target_ws.join(".agent-workflow/WORKFLOW.md").is_file());
    ui.apply_modal = None;

    // 4) 1:CHAT live 0/2 steps, current action summary, and spawned subagents tree
    ui.screen = ActiveScreen::Chat;
    ui.streaming = true;
    ui.stream_elapsed_tenths = 18;
    ui.live_plan_steps = vec![
        PlanStep {
            title: "Переделать вкладку HARNESS".into(),
            status: PlanStepStatus::InProgress,
        },
        PlanStep {
            title: "Визуализация шагов и агентов в чате".into(),
            status: PlanStepStatus::Pending,
        },
    ];
    ui.live_action_summary = "Exploring files containing \"ForgeTab\"...".into();
    ui.live_subagents = vec![
        SubagentTrace {
            id: "sub-a".into(),
            role: "Harness Scout".into(),
            summary: "Inspect forge_view.rs and map 3 sections".into(),
            status: SubagentStatus::Running,
        },
        SubagentTrace {
            id: "sub-b".into(),
            role: "Progress Builder".into(),
            summary: "Wire StreamEvent::PlanSteps in chat_view.rs".into(),
            status: SubagentStatus::Done,
        },
    ];
    let chat_snap = render_snapshot(&ui, 124, 34).expect("render live chat progress");
    for needle in [
        "0/2 steps",
        "1)",
        "Переделать вкладку HARNESS",
        "2) ○ Визуализация шагов и агентов в чате",
        "Spawned Agents (1 active / 2 total)",
        "├─",
        "[Harness Scout]",
        "Inspect forge_view.rs and map 3 sections",
        "└─ ✓ [Progress Builder]",
        "Exploring files containing \"ForgeTab\"...",
        " tok",
        "75 %",
    ] {
        assert!(
            chat_snap.contains(needle),
            "missing {needle} in live chat progress snapshot:\n{chat_snap}"
        );
    }
    assert!(
        !chat_snap.contains("0tok")
            && !chat_snap.contains("3tok")
            && !chat_snap.contains("75%")
            && !chat_snap.contains("60%"),
        "unspaced tok/% leaked in chat telemetry:\n{chat_snap}"
    );

    let _ = fs::remove_dir_all(&target_ws);
}

#[test]
fn slash_settings_and_themes_live_preview_recoloring_and_persistence() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{draw_ui, RuntimeBgEvent, RuntimeState, TurnAccum};
    use ratatui::backend::TestBackend;
    use ratatui::style::Color;
    use ratatui::Terminal;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_themes_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let tmp_cfg = ws.join("providers.toml");
    std::env::set_var("M_AGI_CONFIG", &tmp_cfg);

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-theme", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);

    // 1. `/settings` jumps directly to `3:SETTINGS -> 2:CTX`, `/harness` -> `6:EXP.HARNESS`, `/shortcuts` -> `3:SHORTCUTS`
    ui.input_buffer = "/settings".into();
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert_eq!(ui.screen, ActiveScreen::Settings);
    assert_eq!(ui.settings_tab, SettingsTab::Ctx);
    assert_eq!(ui.settings_cursor, 0);

    ui.screen = ActiveScreen::Chat;
    ui.input_buffer = "/harness".into();
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert_eq!(ui.screen, ActiveScreen::ExpHarness);

    ui.screen = ActiveScreen::Chat;
    ui.input_buffer = "/shortcuts".into();
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert_eq!(ui.screen, ActiveScreen::Settings);
    assert_eq!(ui.settings_tab, SettingsTab::Shortcuts);
    assert_eq!(ui.settings_cursor, 0);

    // 2. `/themes` (no arg) opens live-preview modal; Down previews `unit-01` colors; Esc restores `nerv`
    ui.screen = ActiveScreen::Chat;
    ui.input_buffer = "/themes".into();
    handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    );
    assert!(ui.theme_picker.is_some());
    let modal_snap = render_snapshot(&ui, 116, 28).expect("render theme modal");
    for needle in [
        "THEMES // SELECT COLOR THEME",
        "nerv",
        "unit-01",
        "matrix",
        "cyberpunk",
        "tokyo-night",
        "catppuccin",
        "nord",
    ] {
        assert!(
            modal_snap.contains(needle),
            "missing {needle} in theme modal:\n{modal_snap}"
        );
    }

    handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Down),
    );
    let mut term = Terminal::new(TestBackend::new(116, 28)).expect("test backend");
    term.draw(|f| draw_ui(f, &ui))
        .expect("draw unit-01 preview");
    assert_eq!(
        term.backend().buffer()[(0, 0)].fg,
        Color::Rgb(179, 102, 255),
        "expected Unit-01 violet outer border on live preview"
    );

    handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Esc),
    );
    assert!(ui.theme_picker.is_none());
    assert_eq!(ui.config.theme, "nerv");
    term.draw(|f| draw_ui(f, &ui)).expect("draw nerv restored");
    assert_eq!(
        term.backend().buffer()[(0, 0)].fg,
        Color::Rgb(255, 152, 0),
        "expected NERV amber outer border after Esc rollback"
    );

    // 3. `/themes cyberpunk` switches palette directly and persists `theme = "cyberpunk"` to TOML
    ui.input_buffer = "/themes cyberpunk".into();
    handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    );
    assert_eq!(ui.config.theme, "cyberpunk");
    term.draw(|f| draw_ui(f, &ui)).expect("draw cyberpunk");
    assert_eq!(
        term.backend().buffer()[(0, 0)].fg,
        Color::Rgb(255, 42, 133),
        "expected Cyberpunk magenta outer border"
    );
    let loaded = AppConfig::load_from_path(&tmp_cfg).expect("reload saved TOML");
    assert_eq!(loaded.theme, "cyberpunk");

    let _ = m_agi::tui::theme::set_active_theme("nerv");
    std::env::remove_var("M_AGI_CONFIG");
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn idle_timeout_ctx_clamped_scroll_collapsible_chips_selection_and_turn_isolation() {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    use m_agi::tui::controller::{handle_mouse_event, handle_paste_event};
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use m_agi::StreamEvent;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_stage4b_ui_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");

    let bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = MemoryStore::open_for_workspace(&ws).expect("open mem");
    let mut ctx = ContextEngine::new("sess-stage4b", build_knowledge_prefix(&ws));
    let mut ui = UiModel::new(
        ActiveScreen::Settings,
        AppConfig::default_with_presets(),
        Vec::new(),
        state,
    );

    // a) 2:CTX shows M-AGI Idle Timeout = 1800 sec
    ui.settings_tab = SettingsTab::Ctx;
    assert_eq!(ui.bridge_state.idle_timeout_secs(), 1800);
    let settings_snap = render_snapshot(&ui, 120, 30).expect("render 2:CTX");
    assert!(
        settings_snap.contains("M-AGI Idle Timeout") && settings_snap.contains("1800 sec"),
        "expected M-AGI Idle Timeout 1800 sec in 2:CTX:\n{settings_snap}"
    );

    // b) Clamped chat wheel scrolling with zero phantom overflow
    ui.screen = ActiveScreen::Chat;
    let sixty_lines = (1..=60)
        .map(|i| format!("line_{i:02}: alpha beta gamma delta"))
        .collect::<Vec<_>>()
        .join("\n");
    ui.chat_log
        .push(("M-AGI".into(), sixty_lines, m_agi::tui::theme::CYAN));
    render_snapshot(&ui, 110, 24).expect("render 60-line chat");
    let max_s = ui.chat_layout.borrow().max_scroll;
    assert!(max_s > 10, "expected max_s > 10, got {max_s}");
    ui.scroll_chat(500);
    assert_eq!(ui.chat_scroll, max_s);
    ui.scroll_chat(-3);
    assert!(ui.chat_scroll == max_s - 3 && !ui.chat_follow_tail);

    // c) Collapsible [IMAGE_1] and [PASTE_1] chips
    let png_path = ws.join("sample.png");
    let png_bytes: [u8; 16] = [
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    fs::write(&png_path, png_bytes).expect("write png");
    let att = m_agi::media::load_image_attachment(&png_path).expect("load png");
    assert_eq!(ui.attach_image_chip(att), "[IMAGE_1]");

    let ten_lines = (1..=10)
        .map(|i| format!("let paste_line_{i} = {i};"))
        .collect::<Vec<_>>()
        .join("\n");
    handle_paste_event(&mut ui, &ten_lines);
    assert!(
        ui.input_buffer.contains("[PASTE_1]"),
        "expected [PASTE_1] in input_buffer: {}",
        ui.input_buffer
    );
    let (expanded_prompt, imgs) = ui.expand_prompt_for_model(&ui.input_buffer);
    assert!(expanded_prompt.contains("let paste_line_1 = 1;"));
    assert!(expanded_prompt.contains("let paste_line_10 = 10;"));
    assert_eq!(imgs.len(), 1);
    assert_eq!(imgs[0].mime_type, "image/png");

    ui.chat_log.push((
        "USER".into(),
        ui.input_buffer.clone(),
        m_agi::tui::theme::GOLD,
    ));
    ui.input_buffer.clear();
    ui.chat_follow_tail = true;
    let collapsed_snap = render_snapshot(&ui, 110, 24).expect("render collapsed chips");
    assert!(
        collapsed_snap.contains("[PASTE_1]") && collapsed_snap.contains("expand"),
        "expected collapsed [PASTE_1] badge in:\n{collapsed_snap}"
    );
    assert!(
        !collapsed_snap.contains("let paste_line_9 = 9;"),
        "collapsed paste should hide line 9:\n{collapsed_snap}"
    );
    assert_eq!(ui.toggle_chip("[PASTE_1]"), Some(true));
    let expanded_snap = render_snapshot(&ui, 110, 24).expect("render expanded paste chip");
    assert!(
        expanded_snap.contains("let paste_line_1 = 1;")
            && expanded_snap.contains("let paste_line_9 = 9;")
            && expanded_snap.contains("let paste_line_10 = 10;"),
        "expected expanded paste lines in:\n{expanded_snap}"
    );

    // d) Multi-page drag + wheel-scroll selection without resetting
    ui.chat_scroll = 0;
    ui.chat_follow_tail = false;
    render_snapshot(&ui, 110, 25).expect("render top of chat for drag selection");
    let chat_rect = ui.chat_layout.borrow().chat_inner;
    let mouse_ev = |kind: MouseEventKind, column: u16, row: u16| MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    };
    handle_mouse_event(
        &mut ui,
        mouse_ev(
            MouseEventKind::Down(MouseButton::Left),
            chat_rect.x + 2,
            chat_rect.y + 1,
        ),
    );
    assert!(ui.chat_mouse_dragging);
    for _ in 0..6 {
        handle_mouse_event(
            &mut ui,
            mouse_ev(MouseEventKind::ScrollDown, chat_rect.x + 2, chat_rect.y + 1),
        );
    }
    while ui.tick_smooth_scroll() {}
    assert!(ui.chat_mouse_dragging);
    handle_mouse_event(
        &mut ui,
        mouse_ev(
            MouseEventKind::Drag(MouseButton::Left),
            chat_rect.x + 30,
            chat_rect.y + chat_rect.height - 1,
        ),
    );
    let sel = ui.selected_chat_text().expect("multi-page selected text");
    assert!(
        sel.contains("line_01:") && sel.contains("line_20:"),
        "expected selection across scrolled pages:\n{sel}"
    );

    // e) Per-turn tool progress isolation and deduplication
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 2,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    ui.streaming = true;
    ui.live_activities.clear();
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            1,
            StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Read,
                target: "stale.rs".into(),
                detail: String::new(),
                finished: false,
            }),
        ),
    );
    assert!(ui.live_activities.is_empty());
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            2,
            StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Read,
                target: "read_file".into(),
                detail: String::new(),
                finished: false,
            }),
        ),
    );
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            2,
            StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Read,
                target: "src/lib.rs".into(),
                detail: String::new(),
                finished: false,
            }),
        ),
    );
    assert!(
        ui.live_activities.len() == 1 && ui.live_activities[0].target == "src/lib.rs",
        "unexpected live_activities: {:?}",
        ui.live_activities
    );

    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn f3_settings_shortcuts_recorder_multiline_shift_enter_and_f7_isolation() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::forge_view::core_folders;
    use m_agi::tui::shortcuts::ChatAction;
    use m_agi::tui::state::{CoreFolder, ExpHarnessTab, SettingsTab};
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_f3_f7_ws_{}", std::process::id()));
    let ext_ws = std::env::temp_dir().join(format!("m_agi_f3_f7_ext_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&ext_ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    fs::create_dir_all(&ext_ws).expect("mkdir ext_ws");
    let tmp_cfg = ws.join("providers.toml");
    std::env::set_var("M_AGI_CONFIG", &tmp_cfg);

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-f3-f7", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    let send = |ui: &mut UiModel,
                bridge: &mut LoadoutBridge,
                ctx: &mut ContextEngine,
                rt: &mut RuntimeState,
                ev: KeyEvent| {
        assert!(!handle_key_event(ui, bridge, &mem, ctx, rt, ev));
    };

    // 1. F3 -> 3:SETTINGS -> 3:SHORTCUTS snapshot & Enter -> EDIT recorder
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(3)));
    assert_eq!(ui.screen, ActiveScreen::Settings);
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('3')),
    );
    assert_eq!(ui.settings_tab, SettingsTab::Shortcuts);
    assert_eq!(ui.settings_cursor, 0);

    let shortcuts_snap = render_snapshot(&ui, 120, 30).expect("render 3:SHORTCUTS");
    for needle in [
        "3:SHORTCUTS",
        "Ctrl+Delete",
        "Shift+Enter",
        "Clear input line",
        "Insert newline",
    ] {
        assert!(
            shortcuts_snap.contains(needle),
            "missing {needle} in 3:SHORTCUTS snapshot:\n{shortcuts_snap}"
        );
    }

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert!(ui.shortcut_recorder.is_some());
    let rec_snap = render_snapshot(&ui, 120, 30).expect("render EDIT SHORTCUT modal");
    assert!(
        rec_snap.contains("EDIT SHORTCUT"),
        "missing EDIT SHORTCUT in recorder modal:\n{rec_snap}"
    );

    // 2. Record 3 buttons (Ctrl+X then K), reject 4th ('z') with Russian limit notice, commit & persist
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
    );
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('k')),
    );
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('z')),
    );
    {
        let rec = ui.shortcut_recorder.as_ref().expect("recorder still open");
        assert_eq!(rec.strokes.len(), 2);
        assert_eq!(rec.recorded_buttons(), 3);
        let notice = rec.notice.as_deref().expect("limit notice");
        assert!(
            notice.contains("3-button limit"),
            "unexpected limit notice: {notice}"
        );
    }

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert!(ui.shortcut_recorder.is_none());
    assert_eq!(
        ui.shortcuts.binding_for(ChatAction::ClearInput).display(),
        "Ctrl+X K"
    );
    let loaded = AppConfig::load_from_path(&tmp_cfg).expect("reload TOML after shortcut save");
    assert_eq!(
        loaded.shortcuts.get("clear_input").map(String::as_str),
        Some("Ctrl+X K")
    );

    // 3. Execute recorded chord Ctrl+X K in 1:CHAT, then reset with 'r' on 3:SHORTCUTS
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(1)));
    assert_eq!(ui.screen, ActiveScreen::Chat);
    for c in "hello".chars() {
        send(
            &mut ui,
            &mut bridge,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(c)),
        );
    }
    assert_eq!(ui.input_buffer, "hello");
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
    );
    assert_eq!(ui.pending_keys.len(), 1);
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('k')),
    );
    assert!(ui.input_buffer.is_empty());
    assert!(ui.pending_keys.is_empty());

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(3)));
    assert_eq!(ui.settings_tab, SettingsTab::Shortcuts);
    assert_eq!(ui.settings_cursor, 0);
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('r')),
    );
    assert_eq!(
        ui.shortcuts.binding_for(ChatAction::ClearInput).display(),
        "Ctrl+Delete"
    );

    // Verify Shift+Enter inside recorder does not commit early, then cancel with Esc
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
    );
    assert_eq!(
        ui.shortcut_recorder
            .as_ref()
            .expect("Shift+Enter must not commit early")
            .preview_label(),
        "Shift+Enter"
    );
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Esc));
    assert!(ui.shortcut_recorder.is_none());

    // 4. Shift+Enter multi-line INPUT + Ctrl+Delete clear-all in 1:CHAT
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(1)));
    for c in "строка 1".chars() {
        send(
            &mut ui,
            &mut bridge,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(c)),
        );
    }
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT),
    );
    for c in "строка 2".chars() {
        send(
            &mut ui,
            &mut bridge,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(c)),
        );
    }
    assert_eq!(ui.input_buffer, "строка 1\nстрока 2");
    assert!(ui.chat_log.is_empty());

    let multiline_snap = render_snapshot(&ui, 120, 28).expect("render multiline INPUT");
    for needle in ["> строка 1", "строка 2│"] {
        assert!(
            multiline_snap.contains(needle),
            "missing {needle} in multiline snapshot:\n{multiline_snap}"
        );
    }
    assert!(
        !multiline_snap.contains("INPUT ["),
        "unexpected INPUT banner in multiline snapshot:\n{multiline_snap}"
    );

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL),
    );
    assert!(ui.input_buffer.is_empty());

    // 5. F6 EXP.HARNESS export stays isolated from active workspace & F3 settings
    let orig_ws = rt.workspace.clone();
    let orig_adapter = ui.bridge_state.loadout.adapter.clone();
    assert!(!ui
        .bridge_state
        .loadout
        .packs
        .contains(&"golang".to_string()));

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(6)));
    assert_eq!(ui.screen, ActiveScreen::ExpHarness);
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('2')),
    );
    assert_eq!(ui.exp_tab, ExpHarnessTab::Target);
    assert_eq!(ui.exp_cursor, 0);

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    let seeded_len = ui
        .path_picker
        .as_ref()
        .expect("path picker open")
        .input
        .chars()
        .count();
    for _ in 0..seeded_len {
        send(
            &mut ui,
            &mut bridge,
            &mut ctx,
            &mut rt,
            key(KeyCode::Backspace),
        );
    }
    for c in ext_ws.display().to_string().chars() {
        send(
            &mut ui,
            &mut bridge,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(c)),
        );
    }
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert!(ui.path_picker.is_none());

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Down));
    assert_eq!(ui.exp_cursor, 1);
    let export_adapter = if orig_adapter == "codex" {
        "claude"
    } else {
        "codex"
    };
    while ui.exp_state.loadout.adapter != export_adapter {
        send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Right));
    }

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('1')),
    );
    assert_eq!(ui.exp_tab, ExpHarnessTab::Core);
    let go_idx = core_folders(&ui.exp_state)
        .iter()
        .position(|f| *f == CoreFolder::Pack("golang"))
        .expect("golang pack folder");
    for _ in 0..go_idx {
        send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Down));
    }
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char(' ')),
    );
    assert!(ui.exp_state.loadout.packs.contains(&"golang".to_string()));

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('a')),
    );
    assert!(ui.apply_modal.is_some());
    assert!(ext_ws.join(".agent-workflow/WORKFLOW.md").is_file());
    if export_adapter == "codex" {
        assert!(ext_ws.join("AGENTS.md").is_file());
        assert!(ext_ws.join(".codex/scripts").is_dir());
    } else {
        assert!(ext_ws.join("CLAUDE.md").is_file());
        assert!(ext_ws.join(".claude/skills").is_dir());
    }

    assert_eq!(rt.workspace, orig_ws);
    assert_eq!(ui.bridge_state.loadout.adapter, orig_adapter);
    assert!(!ui
        .bridge_state
        .loadout
        .packs
        .contains(&"golang".to_string()));

    std::env::remove_var("M_AGI_CONFIG");
    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&ext_ws);
}

#[tokio::test]
async fn chat_shows_active_model_and_models_tab_syncs_live_provider_catalogs() {
    use m_agi::provider::catalog::fetch_live_model_catalogs;
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    static ASYNC_CACHE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _env_guard = ASYNC_CACHE_LOCK.lock().await;
    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_live_models_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");

    struct EnvAndDirCleanup(std::path::PathBuf);
    impl Drop for EnvAndDirCleanup {
        fn drop(&mut self) {
            std::env::remove_var("M_AGI_TEST_LIVE_MODELS_TOKEN");
            std::env::remove_var("M_AGI_MODELS_CACHE");
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = EnvAndDirCleanup(ws.clone());

    let default_cfg = AppConfig::default_with_presets();
    for stale in ["claude-opus-4-6", "glm-4.7", "gpt-5.4"] {
        for p in &default_cfg.providers {
            assert!(
                !p.model.contains(stale) && !p.available_models.iter().any(|m| m.contains(stale)),
                "stale fictional preset {stale:?} found in default provider {}",
                p.id
            );
        }
    }

    let bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = MemoryStore::open_for_workspace(&ws).expect("open mem");
    let mut ctx = ContextEngine::new("sess-live-models", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };

    let mut ui = UiModel::new(ActiveScreen::Chat, default_cfg, Vec::new(), state);
    assert!(ui
        .config
        .select_provider_model("agy", "Gemini Carbon (High)"));
    ui.config.active_provider = "agy".into();
    ui.evolve_pending_signals = 5;
    assert!(ui.has_evolve_attention());

    let chat_snap = render_snapshot(&ui, 124, 28).expect("render 1:CHAT");
    for needle in [
        "[F5 5:EVOLVE !]",
        "CHAT // agy · Gemini Carbon (High)",
        "Model: agy · Gemini Carbon (High)",
    ] {
        assert!(
            chat_snap.contains(needle),
            "missing {needle:?} in 1:CHAT snapshot:\n{chat_snap}"
        );
    }
    assert!(
        !chat_snap.contains("! ПРАВКИ") && !chat_snap.contains("! NEXT-GEN"),
        "unexpected legacy evolve alert in 1:CHAT telemetry:\n{chat_snap}"
    );

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock /models server");
    let port = listener.local_addr().expect("local_addr").port();
    let server = tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = r#"{"object":"list","data":[{"id":"gpt-live-2026-pro","created":1900000002},{"id":"text-embedding-3-large","created":1900000003},{"id":"o4-live-mini","created":1900000001}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.shutdown().await;
        }
    });

    std::env::set_var("M_AGI_TEST_LIVE_MODELS_TOKEN", "test-live-token");
    std::env::set_var("M_AGI_MODELS_CACHE", ws.join("models_cache.json"));
    let openai_profile = ui
        .config
        .providers
        .iter_mut()
        .find(|p| p.id == "openai")
        .expect("openai preset");
    openai_profile.base_url = Some(format!("http://127.0.0.1:{port}/v1"));
    openai_profile.api_key_env = Some("M_AGI_TEST_LIVE_MODELS_TOKEN".to_string());

    let catalogs = fetch_live_model_catalogs(&ui.config).await;
    let _ = server.await;
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ModelsRefreshed(catalogs),
    );

    let openai_models = &ui
        .config
        .provider("openai")
        .expect("openai")
        .available_models;
    assert!(
        openai_models.starts_with(&["gpt-live-2026-pro".to_string(), "o4-live-mini".to_string()]),
        "unexpected openai available_models: {openai_models:?}"
    );
    assert!(
        !openai_models.iter().any(|m| m == "text-embedding-3-large"),
        "non-chat embedding model leaked into openai models: {openai_models:?}"
    );
    let codex_models = &ui.config.provider("codex").expect("codex").available_models;
    assert!(
        codex_models.iter().any(|m| m == "gpt-live-2026-pro")
            && codex_models.iter().any(|m| m == "o4-live-mini"),
        "expected codex to inherit live OpenAI models: {codex_models:?}"
    );

    ui.screen = ActiveScreen::Settings;
    ui.settings_tab = SettingsTab::Models;
    ui.models_assign_role = Some(OrchestrationRole::Head);
    ui.models_nav = ModelsNav::ProviderModels {
        category: ProviderCategory::ApiToken,
        provider_id: "openai".into(),
    };
    let models_snap = render_snapshot(&ui, 120, 28).expect("render 4:MODELS");
    for needle in ["gpt-live-2026-pro", "o4-live-mini", "[r] Sync Live Models"] {
        assert!(
            models_snap.contains(needle),
            "missing {needle:?} in 4:MODELS snapshot:\n{models_snap}"
        );
    }
}

#[test]
fn streaming_read_exec_order_ru_clipboard_and_models_search_autocomplete() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::{handle_key_event, handle_paste_event};
    use m_agi::tui::shortcuts::{ChatAction, MatchOutcome};
    use m_agi::tui::slash::match_slash_suggestions;
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use m_agi::StreamEvent;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_stream_ru_models_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");

    struct EnvAndDirCleanup(std::path::PathBuf);
    impl Drop for EnvAndDirCleanup {
        fn drop(&mut self) {
            std::env::remove_var("M_AGI_CONFIG");
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = EnvAndDirCleanup(ws.clone());
    std::env::set_var("M_AGI_CONFIG", ws.join("providers.toml"));

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-stream-ru-models", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 7,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    // Part 1: Streaming READ/EXEC order above assistant body & sanitization
    ui.chat_log.push((
        "USER".into(),
        "Проверь проект".into(),
        m_agi::tui::theme::GOLD,
    ));
    ui.chat_log
        .push(("agy".into(), String::new(), m_agi::tui::theme::NEON_GREEN));
    ui.streaming = true;
    rt.turn_seq = 7;
    rt.accum.chat_log_idx = Some(1);

    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            7,
            StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Read,
                target: "src/main.rs".into(),
                detail: "active".into(),
                finished: true,
            }),
        ),
    );
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            7,
            StreamEvent::Activity(ActivityEvent {
                kind: ActivityKind::Exec,
                target: "cargo\ttest\r\x1b[32mok\x1b[0m".into(),
                detail: "exit 0".into(),
                finished: true,
            }),
        ),
    );
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            7,
            StreamEvent::TextDelta("Ответ модели во время стриминга.".into()),
        ),
    );

    let mid_snap = render_snapshot(&ui, 120, 28).expect("mid stream");
    let mid_read = mid_snap.find("▸ READ").expect("READ");
    let mid_exec = mid_snap.find("▸ EXEC").expect("EXEC");
    let mid_body = mid_snap
        .find("Ответ модели во время стриминга.")
        .expect("body");
    let mid_thinking = mid_snap.find("THINKING").expect("thinking");
    assert!(mid_read < mid_body, "READ below body:\n{mid_snap}");
    assert!(mid_exec < mid_body, "EXEC below body:\n{mid_snap}");
    assert!(
        mid_body < mid_thinking,
        "body not above THINKING:\n{mid_snap}"
    );
    assert!(
        !mid_snap.contains('\t') && !mid_snap.contains('\x1b'),
        "unsanitized tab/ANSI in mid_snap:\n{mid_snap}"
    );

    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(7, StreamEvent::Done),
    );
    let done_snap = render_snapshot(&ui, 120, 28).expect("done stream");
    assert!(!ui.streaming);
    let done_read = done_snap.find("▸ READ").expect("done READ");
    let done_body = done_snap
        .find("Ответ модели во время стриминга.")
        .expect("done body");
    assert!(done_read < done_body, "done READ below body:\n{done_snap}");
    assert!(
        !done_snap.contains("│ READ") && !done_snap.contains("│ ▸ READ"),
        "READ misparsed as blockquote:\n{done_snap}"
    );

    // Part 2: Russian layout Ctrl+'м' / Alt+'м', Ctrl+'у', and x-special/gnome-copied-files
    assert_eq!(
        ui.shortcuts.match_key(
            &mut Vec::new(),
            KeyEvent::new(KeyCode::Char('м'), KeyModifiers::CONTROL),
        ),
        MatchOutcome::Matched(ChatAction::PasteClipboard)
    );
    assert_eq!(
        ui.shortcuts.match_key(
            &mut Vec::new(),
            KeyEvent::new(KeyCode::Char('м'), KeyModifiers::ALT),
        ),
        MatchOutcome::Matched(ChatAction::PasteClipboard)
    );

    let png_path = ws.join("shot.png");
    let png_bytes: [u8; 16] = [
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R',
    ];
    fs::write(&png_path, png_bytes).expect("write minimal png");
    handle_paste_event(&mut ui, &format!("copy\nfile://{}", png_path.display()));
    assert!(
        ui.input_buffer.contains("[IMAGE_1]"),
        "expected [IMAGE_1] in input_buffer: {:?}",
        ui.input_buffer
    );

    let send = |ui: &mut UiModel,
                bridge: &mut LoadoutBridge,
                ctx: &mut ContextEngine,
                rt: &mut RuntimeState,
                ev: KeyEvent| {
        assert!(!handle_key_event(ui, bridge, &mem, ctx, rt, ev));
    };

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('у'), KeyModifiers::CONTROL),
    );
    assert!(
        ui.chips[0].expanded,
        "expected chip[0] expanded via Ctrl+'у'"
    );
    ui.input_buffer.clear();

    // Part 3: 4:MODELS '/' cross-provider search, Tab autocomplete, [i] autocomplete, /model >4
    let sug = match_slash_suggestions("/model agy orch", &ui.provider_autocomplete_specs());
    assert!(
        !sug.is_empty() && sug[0].replacement.contains("Orchestrator"),
        "unexpected /model suggestions: {sug:?}"
    );

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::F(3), KeyModifiers::NONE),
    );
    assert_eq!(ui.screen, ActiveScreen::Settings);
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('4'), KeyModifiers::NONE),
    );
    assert_eq!(ui.settings_tab, SettingsTab::Models);
    assert!(ui.models_assign_role.is_none());
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    );
    assert_eq!(ui.models_assign_role, Some(OrchestrationRole::Head));
    assert_eq!(ui.models_nav, ModelsNav::Folders);

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
    );
    assert_eq!(ui.models_search, Some(String::new()));

    for c in "agy carb".chars() {
        send(
            &mut ui,
            &mut bridge,
            &mut ctx,
            &mut rt,
            KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
        );
    }
    let search_snap = render_snapshot(&ui, 124, 28).expect("render models search");
    assert!(
        search_snap.contains("SEARCH & AUTOCOMPLETE [/]")
            && search_snap.contains("Gemini Carbon (High)"),
        "unexpected search snapshot:\n{search_snap}"
    );

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
    );
    assert_eq!(ui.models_search.as_deref(), Some("Gemini Carbon (High)"));

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    );
    assert!(ui.models_search.is_none());
    assert_eq!(
        ui.config
            .resolve_provider_spec(&ui.config.active_provider)
            .expect("active provider")
            .model,
        "Gemini Carbon (High)"
    );

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    );
    assert_eq!(ui.models_assign_role, Some(OrchestrationRole::Head));
    ui.models_nav = ModelsNav::ProviderModels {
        category: ProviderCategory::SubscriptionCli,
        provider_id: "agy".into(),
    };
    ui.models_cursor = 0;

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
    );
    for c in "Orchestrator (C".chars() {
        send(
            &mut ui,
            &mut bridge,
            &mut ctx,
            &mut rt,
            KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
        );
    }
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
    );
    assert_eq!(
        ui.custom_model_input.as_deref(),
        Some("Orchestrator (Carbon)")
    );

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    );
    assert_eq!(
        ui.config.provider("agy").expect("agy provider").model,
        "Orchestrator (Carbon)"
    );
}

#[tokio::test]
async fn bang_shell_green_mode_blinking_caret_navigation_and_alt_multisessions() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::state::{SessionAttention, UiModel};
    use m_agi::tui::theme::{palette, GOLD, NEON_GREEN};
    use m_agi::tui::{
        draw_ui, handle_bg_event, render_snapshot, RuntimeBgEvent, RuntimeState, TurnAccum,
    };
    use m_agi::{ActivityEvent, ActivityKind, StreamEvent};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_bang_caret_sess_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");

    struct DirCleanup(std::path::PathBuf);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = DirCleanup(ws.clone());

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-bang-caret", build_knowledge_prefix(&ws));
    let (bg_tx, mut bg_rx) = mpsc::channel::<RuntimeBgEvent>(64);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root: kit_root.clone(),
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let mut ui = UiModel::new(
        ActiveScreen::Chat,
        AppConfig::default_with_presets(),
        Vec::new(),
        state.clone(),
    );

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    let send = |ui: &mut UiModel,
                bridge: &mut LoadoutBridge,
                ctx: &mut ContextEngine,
                rt: &mut RuntimeState,
                ev: KeyEvent| {
        assert!(!handle_key_event(ui, bridge, &mem, ctx, rt, ev));
    };
    let type_text = |ui: &mut UiModel,
                     bridge: &mut LoadoutBridge,
                     ctx: &mut ContextEngine,
                     rt: &mut RuntimeState,
                     text: &str| {
        for ch in text.chars() {
            send(
                ui,
                bridge,
                ctx,
                rt,
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            );
        }
    };

    // 1) !<script> green $ SHELL MODE, streaming output, ! history Tab, Esc stop, and ContextEngine turn
    type_text(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        "!printf 'shell_ok_42\\n'",
    );
    assert!(ui.is_shell_mode());

    let mut term = Terminal::new(TestBackend::new(132, 30)).expect("test terminal");
    term.draw(|frame| draw_ui(frame, &ui))
        .expect("draw shell mode");
    assert_eq!(term.backend().buffer()[(0, 0)].fg, palette().neon_green);
    let shell_snap = render_snapshot(&ui, 132, 30).expect("render shell mode");
    assert!(
        shell_snap.contains("$ SHELL MODE") && shell_snap.contains("!printf 'shell_ok_42\\n'│"),
        "unexpected shell mode snapshot:\n{shell_snap}"
    );

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    while ui.shell_running {
        let ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
            .await
            .expect("shell bg event timeout")
            .expect("bg channel open");
        handle_bg_event(&mut ui, &mem, &mut ctx, &mut rt, ev);
    }
    assert!(
        ui.chat_log.iter().any(|(spk, body, _)| spk == "SHELL"
            && body.contains("shell_ok_42")
            && body.contains("exit 0")),
        "missing SHELL output card in chat_log: {:?}",
        ui.chat_log
    );
    assert!(
        ctx.turns
            .iter()
            .any(|t| t.content.contains("shell_ok_42") && t.content.contains("[EXIT CODE: 0]")),
        "missing shell output turn in ContextEngine: {:?}",
        ctx.turns
    );

    type_text(&mut ui, &mut bridge, &mut ctx, &mut rt, "!");
    assert!(!ui.matching_shell_history().is_empty());
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Tab));
    assert_eq!(ui.input_buffer, "!printf 'shell_ok_42\\n'");
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Esc));
    assert!(ui.input_buffer.is_empty());
    assert!(!ui.is_shell_mode());

    type_text(&mut ui, &mut bridge, &mut ctx, &mut rt, "!sleep 5");
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert!(ui.shell_running);
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Esc));
    assert!(!ui.shell_running);
    assert!(
        ui.chat_log
            .last()
            .is_some_and(|(_, b, _)| b.contains("Esc")),
        "expected Esc cancellation marker in last chat_log entry: {:?}",
        ui.chat_log.last()
    );

    // 2) Blinking │ caret & ←/→ + Alt+←/→ word navigation + Home/End + Delete
    type_text(&mut ui, &mut bridge, &mut ctx, &mut rt, "привет мир");
    let caret_end = render_snapshot(&ui, 132, 30).expect("render caret end");
    assert!(
        caret_end.contains("привет мир│"),
        "expected trailing │ caret:\n{caret_end}"
    );

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Left, KeyModifiers::ALT),
    );
    type_text(&mut ui, &mut bridge, &mut ctx, &mut rt, "новый ");
    assert_eq!(ui.input_buffer, "привет новый мир");
    let caret_mid = render_snapshot(&ui, 132, 30).expect("render caret mid");
    assert!(
        caret_mid.contains("привет новый │мир"),
        "expected mid-string │ caret:\n{caret_mid}"
    );

    ui.anim_tick = ui.last_input_activity_tick + 7;
    assert!(!ui.is_caret_visible());
    let blink_off = render_snapshot(&ui, 132, 30).expect("render blink off");
    assert!(
        blink_off.contains("привет новый  мир"),
        "expected 1-space placeholder without jiggle on blink off:\n{blink_off}"
    );

    ui.anim_tick = ui.last_input_activity_tick + 12;
    assert!(ui.is_caret_visible());
    let blink_on = render_snapshot(&ui, 132, 30).expect("render blink on");
    assert!(
        blink_on.contains("привет новый │мир"),
        "expected │ caret restored on blink on:\n{blink_on}"
    );

    for _ in 0..3 {
        send(
            &mut ui,
            &mut bridge,
            &mut ctx,
            &mut rt,
            key(KeyCode::Delete),
        );
    }
    assert_eq!(ui.input_buffer, "привет новый ");

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Home));
    assert_eq!(ui.effective_input_cursor(), 0);
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Right));
    assert_eq!(ui.effective_input_cursor(), "п".len());
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Left));
    assert_eq!(ui.effective_input_cursor(), 0);
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::End));
    assert_eq!(ui.effective_input_cursor(), ui.input_buffer.len());

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL),
    );
    assert!(ui.input_buffer.is_empty());

    // 3) Multi-Sessions (Alt+1/2/3, /new, /close) & Under-Chat Sessions: Live Activity / Attention Bar
    let (bg_tx2, _bg_rx2) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut ctx = ContextEngine::new("sess-1", build_knowledge_prefix(&ws));
    let mut rt = RuntimeState {
        bg_tx: bg_tx2,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
    assert_eq!(ui.active_session_uid, 1);

    ui.chat_log
        .push(("USER".into(), "Разбери модуль".into(), GOLD));
    ui.chat_log.push(("agy".into(), String::new(), NEON_GREEN));
    ui.streaming = true;
    rt.turn_seq = 91;
    rt.accum.chat_log_idx = Some(1);
    ui.live_activities.push(ActivityEvent {
        kind: ActivityKind::Read,
        target: "state.rs".into(),
        detail: String::new(),
        finished: false,
    });

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT),
    );
    assert_eq!(ui.active_session_idx, 1);
    assert_eq!(ui.sessions.len(), 2);
    assert!(ui.chat_log.is_empty());

    let s2_busy = render_snapshot(&ui, 136, 30).expect("s2 busy");
    let busy_bar_y = s2_busy
        .lines()
        .position(|l| l.contains("[Alt +]"))
        .expect("s2_busy session bar row");
    let busy_bar_line = s2_busy.lines().nth(busy_bar_y).expect("busy_bar_line");
    for needle in ["#1:", "#2:"] {
        assert!(
            busy_bar_line.contains(needle),
            "missing {needle} on session bar row:\n{busy_bar_line}"
        );
    }
    for forbidden in ["Sessions:", "Alt+1 #1", "★", "ACTIVE"] {
        assert!(
            !busy_bar_line.contains(forbidden),
            "unexpected {forbidden} on session bar row:\n{busy_bar_line}"
        );
    }
    {
        use m_agi::tui::draw_ui;
        use m_agi::tui::theme::palette;
        use ratatui::backend::TestBackend;
        use ratatui::style::Modifier;
        use ratatui::Terminal;
        let mut term = Terminal::new(TestBackend::new(136, 30)).expect("test backend");
        term.draw(|frame| draw_ui(frame, &ui))
            .expect("draw s2_busy bar");
        let p1_x = busy_bar_line[..busy_bar_line.find("#1:").expect("#1: col")]
            .chars()
            .count() as u16;
        let p2_x = busy_bar_line[..busy_bar_line.find("#2:").expect("#2: col")]
            .chars()
            .count() as u16;
        let p1_cell = &term.backend().buffer()[(p1_x, busy_bar_y as u16)];
        assert_eq!(p1_cell.fg, palette().cyan);
        assert!(p1_cell.modifier.contains(Modifier::BOLD));
        let p2_cell = &term.backend().buffer()[(p2_x, busy_bar_y as u16)];
        assert_eq!(p2_cell.fg, palette().dark_bg);
        assert_eq!(p2_cell.bg, palette().amber);
        assert!(p2_cell.modifier.contains(Modifier::BOLD));
    }

    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStreamSession {
            session_uid: 1,
            turn_seq: 91,
            event: StreamEvent::TextDelta("Готов план. Согласуем?".into()),
        },
    );
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStreamSession {
            session_uid: 1,
            turn_seq: 91,
            event: StreamEvent::Done,
        },
    );
    assert_eq!(ui.sessions[0].attention, SessionAttention::Question);
    let q_snap = render_snapshot(&ui, 136, 30).expect("s2 question badge");
    let q_bar_y = q_snap
        .lines()
        .position(|l| l.contains("[Alt +]"))
        .expect("q_snap session bar row");
    let q_bar_line = q_snap.lines().nth(q_bar_y).expect("q_bar_line");
    assert!(
        !q_bar_line.contains("! QUESTION") && !q_bar_line.contains("! ВОПРОС"),
        "unexpected ! QUESTION / ! ВОПРОС text badge on bar:\n{q_bar_line}"
    );
    {
        use m_agi::tui::draw_ui;
        use m_agi::tui::theme::palette;
        use ratatui::backend::TestBackend;
        use ratatui::style::Modifier;
        use ratatui::Terminal;
        let mut term = Terminal::new(TestBackend::new(136, 30)).expect("test backend");
        term.draw(|frame| draw_ui(frame, &ui))
            .expect("draw question bar");
        let q_x = q_bar_line[..q_bar_line.find("#1:").expect("#1: col")]
            .chars()
            .count() as u16;
        let q_cell = &term.backend().buffer()[(q_x, q_bar_y as u16)];
        assert_eq!(q_cell.fg, palette().dark_bg);
        assert_eq!(q_cell.bg, palette().gold);
        assert!(q_cell.modifier.contains(Modifier::BOLD));
    }

    // Also verify ! ОШИБКА and ! ОТВЕТ attention badges on parked sessions
    ui.chat_log.push(("agy".into(), String::new(), NEON_GREEN));
    ui.streaming = true;
    rt.turn_seq = 22;
    rt.accum.chat_log_idx = Some(0);

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('3'), KeyModifiers::ALT),
    );
    assert_eq!(ui.sessions.len(), 3);
    assert_eq!(ui.active_session_idx, 2);

    ui.chat_log.push(("agy".into(), String::new(), NEON_GREEN));
    ui.streaming = true;
    rt.turn_seq = 33;
    rt.accum.chat_log_idx = Some(0);

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT),
    );
    assert_eq!(ui.active_session_idx, 0);
    assert_eq!(ui.sessions[0].attention, SessionAttention::None);
    assert!(ui
        .chat_log
        .iter()
        .any(|(_, b, _)| b.contains("Готов план. Согласуем?")));

    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStreamSession {
            session_uid: 2,
            turn_seq: 22,
            event: StreamEvent::Error("boom".into()),
        },
    );
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStreamSession {
            session_uid: 3,
            turn_seq: 33,
            event: StreamEvent::TextDelta("Готово.".into()),
        },
    );
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStreamSession {
            session_uid: 3,
            turn_seq: 33,
            event: StreamEvent::Done,
        },
    );
    assert_eq!(ui.sessions[1].attention, SessionAttention::Error);
    assert_eq!(ui.sessions[2].attention, SessionAttention::ReplyReady);
    let attn_snap = render_snapshot(&ui, 136, 30).expect("render error & reply badges");
    let attn_bar_y = attn_snap
        .lines()
        .position(|l| l.contains("[Alt +]"))
        .expect("attn_snap session bar row");
    let attn_bar_line = attn_snap.lines().nth(attn_bar_y).expect("attn_bar_line");
    assert!(
        !attn_bar_line.contains("! ERROR")
            && !attn_bar_line.contains("! REPLY")
            && !attn_bar_line.contains("! ОШИБКА")
            && !attn_bar_line.contains("! ОТВЕТ"),
        "unexpected ! ERROR / ! REPLY text badges on bar:\n{attn_bar_line}"
    );
    {
        use m_agi::tui::draw_ui;
        use m_agi::tui::theme::palette;
        use ratatui::backend::TestBackend;
        use ratatui::style::Modifier;
        use ratatui::Terminal;
        let mut term = Terminal::new(TestBackend::new(136, 30)).expect("test backend");
        term.draw(|frame| draw_ui(frame, &ui))
            .expect("draw error & reply bar");
        let err_x = attn_bar_line[..attn_bar_line.find("#2:").expect("#2: col")]
            .chars()
            .count() as u16;
        let err_cell = &term.backend().buffer()[(err_x, attn_bar_y as u16)];
        assert_eq!(err_cell.fg, palette().dark_bg);
        assert_eq!(err_cell.bg, palette().crimson);
        assert!(err_cell.modifier.contains(Modifier::BOLD));

        let reply_x = attn_bar_line[..attn_bar_line.find("#3:").expect("#3: col")]
            .chars()
            .count() as u16;
        let reply_cell = &term.backend().buffer()[(reply_x, attn_bar_y as u16)];
        assert_eq!(reply_cell.fg, palette().dark_bg);
        assert_eq!(reply_cell.bg, palette().gold);
        assert!(reply_cell.modifier.contains(Modifier::BOLD));
    }

    // /new and /close slash session management
    type_text(&mut ui, &mut bridge, &mut ctx, &mut rt, "/new Рефактор");
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert_eq!(ui.sessions.len(), 4);
    assert_eq!(ui.active_session_idx, 3);
    assert_eq!(ui.sessions[3].title, "Рефактор");

    type_text(&mut ui, &mut bridge, &mut ctx, &mut rt, "/close");
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert_eq!(ui.sessions.len(), 3);
    assert_eq!(ui.active_session_idx, 2);
}

#[test]
fn bottom_sessions_bar_alt_minus_close_and_all_26_shortcuts_rebind() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::shortcuts::ChatAction;
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(ChatAction::all().len(), 27);

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_sessions_bar_rebind_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let tmp_cfg = ws.join("providers.toml");
    std::env::set_var("M_AGI_CONFIG", &tmp_cfg);

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-bar-rebind", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    let send = |ui: &mut UiModel,
                bridge: &mut LoadoutBridge,
                ctx: &mut ContextEngine,
                rt: &mut RuntimeState,
                ev: KeyEvent| {
        assert!(!handle_key_event(ui, bridge, &mem, ctx, rt, ev));
    };

    let snap1 = render_snapshot(&ui, 136, 30).expect("snap1");
    let input_y = snap1
        .lines()
        .position(|l| l.contains("> │"))
        .expect("input prompt row");
    assert!(
        !snap1.contains("INPUT ["),
        "unexpected INPUT banner in snap1:\n{snap1}"
    );
    let sess_y = snap1
        .lines()
        .position(|l| l.contains("[Alt +]"))
        .expect("session bar row");
    assert!(
        sess_y > input_y,
        "session bar must sit strictly below INPUT block (sess_y={sess_y}, input_y={input_y}):\n{snap1}"
    );
    assert!(
        snap1.contains("[Alt +]")
            && snap1.contains("[Alt -]")
            && !snap1.contains("Новая")
            && !snap1.contains("Удалить")
            && !snap1.contains("Сброс"),
        "missing clean [Alt +]/[Alt -] session bar labels in snap1:\n{snap1}"
    );
    {
        use m_agi::tui::draw_ui;
        use m_agi::tui::theme::palette;
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let mut term = Terminal::new(TestBackend::new(136, 30)).expect("test backend");
        term.draw(|frame| draw_ui(frame, &ui))
            .expect("draw sessions bar");
        let sess_line = snap1.lines().nth(sess_y).expect("Sessions line");
        assert!(
            sess_line
                .trim_start_matches('┃')
                .starts_with(" #1: Session 1  [Alt +]")
                && !sess_line.contains('·'),
            "expected exact ` #1: Session 1 ` pill without status dot on bar row:\n{sess_line}"
        );
        let plus_x = sess_line[..sess_line.find("[Alt +]").expect("[Alt +] column")]
            .chars()
            .count() as u16;
        let minus_x = sess_line[..sess_line.find("[Alt -]").expect("[Alt -] column")]
            .chars()
            .count() as u16;
        assert_eq!(
            term.backend().buffer()[(plus_x, sess_y as u16)].fg,
            palette().neon_green
        );
        assert_eq!(
            term.backend().buffer()[(minus_x, sess_y as u16)].fg,
            palette().crimson
        );
    }

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('='), KeyModifiers::ALT),
    );
    assert_eq!(ui.sessions.len(), 2);
    assert_eq!(ui.active_session_idx, 1);

    let snap2 = render_snapshot(&ui, 136, 30).expect("snap2");
    assert!(
        snap2.contains("[Alt -]") && !snap2.contains("Удалить"),
        "missing clean [Alt -] in snap2:\n{snap2}"
    );

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('['), KeyModifiers::ALT),
    );
    assert_eq!(ui.active_session_idx, 0);
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char(']'), KeyModifiers::ALT),
    );
    assert_eq!(ui.active_session_idx, 1);

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('-'), KeyModifiers::ALT),
    );
    assert_eq!(ui.sessions.len(), 1);
    assert_eq!(ui.active_session_idx, 0);

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(3)));
    assert_eq!(ui.screen, ActiveScreen::Settings);
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('3')),
    );
    assert_eq!(ui.settings_tab, SettingsTab::Shortcuts);

    let sc_snap = render_snapshot(&ui, 124, 32).expect("sc_snap");
    assert!(
        sc_snap.contains("3:SHORTCUTS (1/27)"),
        "missing 3:SHORTCUTS (1/27) in sc_snap:\n{sc_snap}"
    );

    let close_idx = ChatAction::all()
        .iter()
        .position(|&a| a == ChatAction::CloseSession)
        .expect("CloseSession index");
    for _ in 0..close_idx {
        send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Down));
    }
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert!(ui.shortcut_recorder.is_some());

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
    );
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
    );
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert!(ui.shortcut_recorder.is_none());
    assert_eq!(
        ui.shortcuts.binding_for(ChatAction::CloseSession).display(),
        "Ctrl+X D"
    );

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(1)));
    assert_eq!(ui.screen, ActiveScreen::Chat);
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT),
    );
    assert_eq!(ui.sessions.len(), 2);

    let snap_rebound = render_snapshot(&ui, 136, 30).expect("snap_rebound");
    assert!(
        snap_rebound.contains("[Ctrl+X D]") && !snap_rebound.contains("Удалить"),
        "missing rebound [Ctrl+X D] in snap_rebound:\n{snap_rebound}"
    );

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
    );
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
    );
    assert_eq!(ui.sessions.len(), 1);

    std::env::remove_var("M_AGI_CONFIG");
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn input_border_embeds_telemetry_and_streaming_shows_rotating_contextual_tips() {
    use m_agi::tui::theme::palette;
    use m_agi::tui::{draw_ui, handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use m_agi::StreamEvent;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;
    use ratatui::Terminal;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_input_border_tips_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");

    struct EnvAndDirCleanup(std::path::PathBuf);
    impl Drop for EnvAndDirCleanup {
        fn drop(&mut self) {
            std::env::remove_var("M_AGI_CONFIG");
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = EnvAndDirCleanup(ws.clone());
    std::env::set_var("M_AGI_CONFIG", ws.join("providers.toml"));

    let bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-input-border-tips", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 42,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    // 1. Telemetry + Model embedded directly in INPUT top border (zero separate telemetry row).
    let snap = render_snapshot(&ui, 136, 30).expect("render chat");
    let prompt_y = snap
        .lines()
        .position(|l| l.contains("> │"))
        .expect("input prompt row");
    assert!(prompt_y >= 2, "prompt_y too small: {prompt_y}");
    let border_y = prompt_y - 1;
    let sess_y = snap
        .lines()
        .position(|l| l.contains("[Alt +]"))
        .expect("session bar row");

    let border_line = snap.lines().nth(border_y).expect("INPUT top border");
    assert!(
        border_line.trim_start_matches('┃').starts_with('┏')
            && border_line.contains("Masked:")
            && border_line.contains("Cache:")
            && border_line.contains(" tok")
            && border_line.contains("Compact:")
            && border_line.contains("Tokens:")
            && border_line.contains("Auto-compact:")
            && border_line.contains(" %")
            && border_line.contains("Model:")
            && !border_line.contains("INPUT ["),
        "unexpected INPUT top border telemetry line:\n{border_line}\nfull:\n{snap}"
    );
    let chat_bottom_line = snap.lines().nth(border_y - 1).expect("CHAT bottom border");
    assert!(
        chat_bottom_line.contains('┗'),
        "expected CHAT bottom border directly above INPUT border (no telemetry gap row):\n{snap}"
    );
    assert!(
        sess_y > prompt_y,
        "Sessions: bar must stay below INPUT (sess_y={sess_y}, prompt_y={prompt_y}):\n{snap}"
    );

    // Check $ SHELL MODE badge inside INPUT top border alongside telemetry.
    ui.input_buffer = "!git status".into();
    ui.set_input_cursor(ui.input_buffer.len());
    let shell_snap = render_snapshot(&ui, 136, 30).expect("render shell mode");
    let shell_prompt_y = shell_snap
        .lines()
        .position(|l| l.contains("$ !git status│"))
        .expect("shell prompt row");
    let shell_border_line = shell_snap
        .lines()
        .nth(shell_prompt_y - 1)
        .expect("shell INPUT top border");
    assert!(
        shell_border_line.contains("$ SHELL MODE")
            && shell_border_line.contains("Masked:")
            && shell_border_line.contains("Model:"),
        "missing $ SHELL MODE or telemetry in shell INPUT border:\n{shell_border_line}\nfull:\n{shell_snap}"
    );
    ui.input_buffer.clear();
    ui.set_input_cursor(0);

    // 2. Contextual dimmed gray Tip: hints during model streaming.
    ui.chat_log.push((
        "USER".into(),
        "Проверь проект".into(),
        m_agi::tui::theme::GOLD,
    ));
    ui.chat_log
        .push(("agy".into(), String::new(), m_agi::tui::theme::NEON_GREEN));
    ui.streaming = true;
    rt.turn_seq = 42;
    rt.accum.chat_log_idx = Some(1);

    // Boundary guard: < 8 tenths (0.8s) shows THINKING without Tip:.
    ui.stream_elapsed_tenths = 4;
    let early_snap = render_snapshot(&ui, 136, 30).expect("early stream snap");
    assert!(
        early_snap.contains("THINKING") && !early_snap.contains("Tip: "),
        "expected THINKING without Tip: at 0.4s:\n{early_snap}"
    );

    // Active streaming >= 8 tenths: Tip: sits directly below THINKING, styled steel + DIM | ITALIC.
    ui.stream_elapsed_tenths = 15;
    let snap_15 = render_snapshot(&ui, 136, 30).expect("stream snap at 1.5s");
    let thinking_y = snap_15
        .lines()
        .position(|l| l.contains("THINKING"))
        .expect("THINKING row");
    let tip_y = snap_15
        .lines()
        .position(|l| l.contains("Tip: "))
        .expect("Tip: row at 1.5s");
    assert_eq!(
        tip_y,
        thinking_y + 1,
        "Tip: must appear immediately below THINKING:\n{snap_15}"
    );
    let tip_line_15 = snap_15.lines().nth(tip_y).expect("tip_line_15").to_string();

    let mut term = Terminal::new(TestBackend::new(136, 30)).expect("test backend");
    term.draw(|frame| draw_ui(frame, &ui))
        .expect("draw streaming tip");
    let tip_x = tip_line_15[..tip_line_15.find("Tip: ").expect("Tip: col")]
        .chars()
        .count() as u16;
    let tip_cell = &term.backend().buffer()[(tip_x, tip_y as u16)];
    assert_eq!(tip_cell.fg, palette().steel);
    assert!(
        tip_cell.modifier.contains(Modifier::DIM | Modifier::ITALIC),
        "expected DIM | ITALIC on Tip: cell, got {:?}",
        tip_cell.modifier
    );

    // Smooth rotation after +7.0s (stream_elapsed_tenths = 85).
    ui.stream_elapsed_tenths = 85;
    let snap_85 = render_snapshot(&ui, 136, 30).expect("stream snap at 8.5s");
    let tip_line_85 = snap_85
        .lines()
        .find(|l| l.contains("Tip: "))
        .expect("Tip: row at 8.5s")
        .to_string();
    assert_ne!(
        tip_line_85, tip_line_15,
        "expected Tip: to rotate after 7s:\n15: {tip_line_15}\n85: {tip_line_85}"
    );

    // Clean disappearance on stream completion.
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(42, StreamEvent::TextDelta("Готово.".into())),
    );
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(42, StreamEvent::Done),
    );
    assert!(!ui.streaming);
    let done_snap = render_snapshot(&ui, 136, 30).expect("done snap");
    assert!(
        done_snap.contains("Готово.") && !done_snap.contains("Tip: "),
        "Tip: must disappear cleanly on Done:\n{done_snap}"
    );
    assert!(
        ui.chat_log
            .iter()
            .all(|(_, body, _)| !body.contains("Tip: ")),
        "Tip: must never be persisted into ui.chat_log"
    );
}

#[tokio::test]
async fn evolve_folders_apply_reverse_modals_colors_and_deferred_move_on_exit() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::evolve::{run_evolution_loop, EvolveRequest};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::state::EvolveFolder;
    use m_agi::tui::theme::palette;
    use m_agi::tui::{draw_ui, RuntimeBgEvent, RuntimeState, TurnAccum};
    use m_agi::{GenerationStatus, MutationKind};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    struct TempWs(std::path::PathBuf);
    impl TempWs {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("m_agi_{tag}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("mkdir temp ws");
            Self(dir)
        }
    }
    impl Drop for TempWs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = TempWs::new("evolve_folders_e2e");
    fs::create_dir_all(ws.0.join("src")).expect("mkdir src");
    fs::write(
        ws.0.join("src/calc.rs"),
        "pub fn base() -> i32 {\n    10\n}\n",
    )
    .expect("seed calc.rs");

    let mem = Arc::new(MemoryStore::open_for_workspace(&ws.0).expect("open mem"));
    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.0.clone());
    let state = bridge.fetch_state(None, None).expect("fetch bridge state");
    let mut ctx = ContextEngine::new("sess-evolve-folders", build_knowledge_prefix(&ws.0));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.0.clone(),
        kit_root: kit_root.clone(),
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let sh_stub = |script: &str| {
        let mut p = AppConfig::default_with_presets()
            .provider("gemini")
            .expect("gemini")
            .clone();
        p.cli_binary = Some("/bin/sh".into());
        p.cli_protocol = Some(m_agi::CliProtocol::PlainCli);
        p.cli_args = vec!["-c".into(), script.into()];
        p
    };
    let judge_accept = sh_stub("cat >/dev/null; printf 'Constitutional OK.\\nVERDICT: ACCEPT\\n'");

    // Record 2 vetted PendingApproval (Awaiting) fixes.
    let patch_proposer = sh_stub(
        r#"cat >/dev/null; printf '%s\n' '{"kind":"code_patch","title":"Upgrade base constant with extra trailing words","target":"src/calc.rs","payload":"--- a/src/calc.rs\n+++ b/src/calc.rs\n@@ -1,3 +1,3 @@\n pub fn base() -> i32 {\n-    10\n+    42\n }\n","rationale":"Return updated default constant"}'"#,
    );
    let (tx1, _rx1) = mpsc::channel(32);
    let g_patch = run_evolution_loop(
        EvolveRequest {
            workspace: ws.0.clone(),
            kit_root: kit_root.clone(),
            memory: Arc::clone(&mem),
            proposer: patch_proposer,
            council_profiles: [
                judge_accept.clone(),
                judge_accept.clone(),
                judge_accept.clone(),
            ],
            sterile_knowledge: "Core policy".into(),
            goal: "Update base constant".into(),
            cycles: 1,
            parent_id: None,
            cancel: Arc::new(AtomicBool::new(false)),
        },
        tx1,
    )
    .await
    .expect("patch run");
    assert_eq!(g_patch[0].kind, MutationKind::CodePatch);
    assert_eq!(g_patch[0].status, GenerationStatus::PendingApproval);

    let skill_proposer = sh_stub(
        r#"cat >/dev/null; printf '%s\n' '{"kind":"skill","title":"Guard async channel drain","target":"async-channel-guard","payload":"---\nname: async-channel-guard\ndescription: \"Drain channel before exit\"\n---\n\n# async-channel-guard\n\nAlways drain channel before child wait.\n","rationale":"Prevent channel deadlocks"}'"#,
    );
    let (tx2, _rx2) = mpsc::channel(32);
    let g_skill = run_evolution_loop(
        EvolveRequest {
            workspace: ws.0.clone(),
            kit_root: kit_root.clone(),
            memory: Arc::clone(&mem),
            proposer: skill_proposer,
            council_profiles: [judge_accept.clone(), judge_accept.clone(), judge_accept],
            sterile_knowledge: "Core policy".into(),
            goal: "Create channel guard skill".into(),
            cycles: 1,
            parent_id: None,
            cancel: Arc::new(AtomicBool::new(false)),
        },
        tx2,
    )
    .await
    .expect("skill run");
    assert_eq!(g_skill[0].kind, MutationKind::Skill);
    assert_eq!(g_skill[0].status, GenerationStatus::PendingApproval);

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    let send = |ui: &mut UiModel,
                bridge: &mut LoadoutBridge,
                ctx: &mut ContextEngine,
                rt: &mut RuntimeState,
                code: KeyCode| {
        assert!(!handle_key_event(ui, bridge, &mem, ctx, rt, key(code)));
    };

    let render_and_find_title_fg = |ui: &UiModel, icon: &str, short_title: &str| {
        let snap = render_snapshot(ui, 136, 36).expect("render evolve snapshot");
        let row_needle = format!("{icon} {short_title}");
        let row_y = snap
            .lines()
            .position(|l| l.contains(&row_needle))
            .unwrap_or_else(|| panic!("missing row '{row_needle}' in:\n{snap}"));
        let row_line = snap.lines().nth(row_y).expect("row line");
        let needle_x = row_line[..row_line.find(&row_needle).expect("row_needle col")]
            .chars()
            .count() as u16;
        let title_x = needle_x + (icon.chars().count() as u16) + 1;
        let mut term = Terminal::new(TestBackend::new(136, 36)).expect("test backend");
        term.draw(|f| draw_ui(f, ui)).expect("draw evolve ui");
        let fg = term.backend().buffer()[(title_x, row_y as u16)].fg;
        (snap, fg)
    };

    // 3. Press F5 to open 5:EVOLVE root and verify folder vertical order.
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::F(5));
    assert_eq!(ui.screen, ActiveScreen::Evolve);
    let root_snap = render_snapshot(&ui, 136, 36).expect("root snap");
    let y_acc = root_snap
        .lines()
        .position(|l| l.contains("1) [Accepted]"))
        .expect("Accepted folder row");
    let y_rev = root_snap
        .lines()
        .position(|l| l.contains("2) [Reversed]"))
        .expect("Reversed folder row");
    let y_aw = root_snap
        .lines()
        .position(|l| l.contains("3) [Awaiting]"))
        .expect("Awaiting folder row");
    assert!(y_acc < y_rev && y_rev < y_aw);
    assert!(!root_snap.contains("0 tokens") && !root_snap.contains("0 токенов"));

    // 4. Press '3' to enter Awaiting, verify truncation, gray color, and right-hand card fields.
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Char('3'));
    assert_eq!(ui.evolve_drilled, Some(EvolveFolder::Awaiting));
    assert_eq!(ui.visible_evolve_generations().len(), 2);

    let fix1_short = "Upgrade base constant with extra";
    let fix2_short = "Guard async channel drain";
    let (aw_snap, fix1_fg) = render_and_find_title_fg(&ui, "○", fix1_short);
    assert!(!aw_snap.contains("trailing"));
    assert_eq!(fix1_fg, palette().steel);
    let (_, fix2_fg) = render_and_find_title_fg(&ui, "○", fix2_short);
    assert_eq!(fix2_fg, palette().steel);
    for needle in [
        "Why this change is needed",
        "Affected skills",
        "Before:",
        "After:",
        "-     10",
        "+     42",
    ] {
        assert!(
            aw_snap.contains(needle),
            "missing '{needle}' in Awaiting card:\n{aw_snap}"
        );
    }

    // 5. Enter -> NO cancels cleanly; Enter -> YES applies patch, shows green DONE, recolors in-place.
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    assert!(ui.evolve_confirm.is_some());
    let confirm_apply_snap = render_snapshot(&ui, 136, 36).expect("confirm apply snap");
    for needle in ["Apply evolved fix?", "[ YES ]", "[ NO ]"] {
        assert!(
            confirm_apply_snap.contains(needle),
            "missing '{needle}' in confirm apply modal:\n{confirm_apply_snap}"
        );
    }
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Right);
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    assert!(ui.evolve_confirm.is_none());
    assert!(fs::read_to_string(ws.0.join("src/calc.rs"))
        .expect("calc unchanged")
        .contains("10"));
    assert_eq!(
        render_and_find_title_fg(&ui, "○", fix1_short).1,
        palette().steel
    );

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    assert!(ui.evolve_anim.is_some());
    assert!(fs::read_to_string(ws.0.join("src/calc.rs"))
        .expect("calc patched")
        .contains("42"));
    ui.evolve_anim.as_mut().expect("anim modal").stage = 3;
    let done_apply_snap = render_snapshot(&ui, 136, 36).expect("done apply snap");
    assert!(done_apply_snap.contains("DONE"));
    {
        let mut term = Terminal::new(TestBackend::new(136, 36)).expect("test backend");
        term.draw(|f| draw_ui(f, &ui)).expect("draw apply done");
        let border_y = done_apply_snap
            .lines()
            .position(|l| l.contains("EVOLVE // APPLY"))
            .expect("apply modal border row");
        let border_line = done_apply_snap.lines().nth(border_y).expect("border line");
        let border_x = border_line[..border_line.find('┏').expect("modal top-left")]
            .chars()
            .count() as u16;
        assert_eq!(
            term.backend().buffer()[(border_x, border_y as u16)].fg,
            palette().neon_green
        );
        let done_y = done_apply_snap
            .lines()
            .position(|l| l.contains("✓ DONE"))
            .expect("DONE line");
        let done_line = done_apply_snap.lines().nth(done_y).expect("done line");
        let done_x = done_line[..done_line.find("✓ DONE").expect("✓ DONE col")]
            .chars()
            .count() as u16
            + 2;
        assert_eq!(
            term.backend().buffer()[(done_x, done_y as u16)].fg,
            palette().neon_green
        );
    }
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    assert!(ui.evolve_anim.is_none());
    assert_eq!(ui.evolve_drilled, Some(EvolveFolder::Awaiting));
    assert_eq!(ui.visible_evolve_generations().len(), 2);
    assert_eq!(
        render_and_find_title_fg(&ui, "●", fix1_short).1,
        palette().neon_green
    );
    assert_eq!(
        render_and_find_title_fg(&ui, "○", fix2_short).1,
        palette().steel
    );

    // 6. Move down to Fix 2 and apply it too.
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Down);
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    assert!(ui.evolve_anim.is_some());
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    assert!(ws
        .0
        .join(".project-context/local/evolution/skills/async-channel-guard/SKILL.md")
        .is_file());
    assert_eq!(
        render_and_find_title_fg(&ui, "●", fix2_short).1,
        palette().neon_green
    );

    // 7. Esc exits Awaiting and flushes applied fixes into Accepted.
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Esc);
    assert!(ui.evolve_drilled.is_none());
    assert_eq!(ui.evolve_count_in_folder(EvolveFolder::Accepted), 2);
    assert_eq!(ui.evolve_count_in_folder(EvolveFolder::Awaiting), 0);

    // 8. Enter Accepted, reverse Fix 1, verify red recoloring while staying in Accepted, then switch screens.
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Char('1'));
    assert_eq!(ui.evolve_drilled, Some(EvolveFolder::Accepted));
    assert_eq!(
        render_and_find_title_fg(&ui, "●", fix1_short).1,
        palette().neon_green
    );
    assert_eq!(
        render_and_find_title_fg(&ui, "●", fix2_short).1,
        palette().neon_green
    );

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Char('r'));
    assert!(ui.evolve_confirm.is_some());
    let confirm_rev_snap = render_snapshot(&ui, 136, 36).expect("confirm reverse snap");
    for needle in ["Reverse evolved fix?", "[ YES ]", "[ NO ]"] {
        assert!(
            confirm_rev_snap.contains(needle),
            "missing '{needle}' in confirm reverse modal:\n{confirm_rev_snap}"
        );
    }
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    assert!(ui.evolve_anim.is_some());
    assert!(fs::read_to_string(ws.0.join("src/calc.rs"))
        .expect("calc rolled back")
        .contains("10"));
    ui.evolve_anim.as_mut().expect("anim modal").stage = 3;
    let done_rev_snap = render_snapshot(&ui, 136, 36).expect("done reverse snap");
    assert!(done_rev_snap.contains("DONE"));
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Enter);
    assert!(ui.evolve_anim.is_none());

    // Still inside Accepted: both remain visible, Fix 1 is RED, Fix 2 is GREEN.
    assert_eq!(ui.evolve_drilled, Some(EvolveFolder::Accepted));
    assert_eq!(ui.visible_evolve_generations().len(), 2);
    assert_eq!(
        render_and_find_title_fg(&ui, "↩", fix1_short).1,
        palette().crimson
    );
    assert_eq!(
        render_and_find_title_fg(&ui, "●", fix2_short).1,
        palette().neon_green
    );

    // Switch away to 1:CHAT and back to 5:EVOLVE -> deferred move completes.
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::F(1));
    assert_eq!(ui.screen, ActiveScreen::Chat);
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::F(5));
    assert_eq!(ui.screen, ActiveScreen::Evolve);
    assert!(ui.evolve_drilled.is_none());
    assert_eq!(ui.evolve_count_in_folder(EvolveFolder::Accepted), 1);
    assert_eq!(ui.evolve_count_in_folder(EvolveFolder::Reversed), 1);

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, KeyCode::Char('2'));
    assert_eq!(ui.evolve_drilled, Some(EvolveFolder::Reversed));
    assert_eq!(ui.visible_evolve_generations().len(), 1);
    assert_eq!(
        render_and_find_title_fg(&ui, "↩", fix1_short).1,
        palette().crimson
    );
}

#[test]
fn settings_models_assigns_any_model_to_every_orchestration_role_and_chat_history_arrows() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!(
        "m_agi_settings_models_roles_hist_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");

    struct EnvAndDirCleanup(std::path::PathBuf);
    impl Drop for EnvAndDirCleanup {
        fn drop(&mut self) {
            std::env::remove_var("M_AGI_CONFIG");
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = EnvAndDirCleanup(ws.clone());
    let tmp_cfg = ws.join("providers.toml");
    std::env::set_var("M_AGI_CONFIG", &tmp_cfg);

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-models-roles-hist", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    let send = |ui: &mut UiModel,
                bridge: &mut LoadoutBridge,
                ctx: &mut ContextEngine,
                rt: &mut RuntimeState,
                ev: KeyEvent| {
        assert!(!handle_key_event(ui, bridge, &mem, ctx, rt, ev));
    };

    // 1. Top chrome shows 6 tabs and F7 is unbound
    let chrome_snap = render_snapshot(&ui, 128, 30).expect("render chat chrome");
    for needle in ["4:GUIDE", "5:EVOLVE", "6:EXP.HARNESS"] {
        assert!(
            chrome_snap.contains(needle),
            "missing {needle:?} in top chrome:\n{chrome_snap}"
        );
    }
    assert!(
        !chrome_snap.contains("7:EXP.HARNESS"),
        "unexpected legacy 7:EXP.HARNESS in top chrome:\n{chrome_snap}"
    );
    assert_eq!(ui.screen, ActiveScreen::Chat);
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(7)));
    assert_eq!(ui.screen, ActiveScreen::Chat);

    // 2. F3 + '4' opens 3:SETTINGS -> 4:MODELS role list with all 9 roles and (= HEAD)
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(3)));
    assert_eq!(ui.screen, ActiveScreen::Settings);
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('4')),
    );
    assert_eq!(ui.settings_tab, SettingsTab::Models);
    assert!(ui.models_assign_role.is_none());
    let role_list_snap = render_snapshot(&ui, 128, 32).expect("render 4:MODELS role list");
    for role in OrchestrationRole::ALL {
        assert!(
            role_list_snap.contains(role.label()),
            "missing role {} in 4:MODELS:\n{role_list_snap}",
            role.label()
        );
    }
    assert!(
        role_list_snap.contains("(= HEAD)"),
        "missing (= HEAD) in 4:MODELS:\n{role_list_snap}"
    );

    let orig_head_spec = ui.config.role_spec(OrchestrationRole::Head);

    let pick_api_model = |ui: &mut UiModel,
                          bridge: &mut LoadoutBridge,
                          ctx: &mut ContextEngine,
                          rt: &mut RuntimeState,
                          target: OrchestrationRole,
                          provider_downs: usize,
                          model_downs: usize| {
        let target_idx = OrchestrationRole::ALL
            .iter()
            .position(|&r| r == target)
            .expect("role index");
        while ui.settings_role_cursor < target_idx {
            send(ui, bridge, ctx, rt, key(KeyCode::Down));
        }
        while ui.settings_role_cursor > target_idx {
            send(ui, bridge, ctx, rt, key(KeyCode::Up));
        }
        send(ui, bridge, ctx, rt, key(KeyCode::Enter));
        assert_eq!(ui.models_assign_role, Some(target));
        let picker_snap = render_snapshot(ui, 128, 32).expect("render picker");
        let expected_hdr = format!("SELECT MODEL FOR {}", target.label());
        assert!(
            picker_snap.contains(&expected_hdr),
            "missing {expected_hdr:?} in picker:\n{picker_snap}"
        );

        send(ui, bridge, ctx, rt, key(KeyCode::Down));
        send(ui, bridge, ctx, rt, key(KeyCode::Enter));
        for _ in 0..provider_downs {
            send(ui, bridge, ctx, rt, key(KeyCode::Down));
        }
        send(ui, bridge, ctx, rt, key(KeyCode::Enter));
        for _ in 0..model_downs {
            send(ui, bridge, ctx, rt, key(KeyCode::Down));
        }
        send(ui, bridge, ctx, rt, key(KeyCode::Enter));
        assert!(ui.models_assign_role.is_none());
    };

    // 3. Assign DEVELOPER via picker
    pick_api_model(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        OrchestrationRole::Developer,
        1,
        1,
    );
    let dev_prof = ui
        .config
        .resolve_role(OrchestrationRole::Developer)
        .expect("resolved DEVELOPER");
    let dev_spec = format!("{}@{}", dev_prof.id, dev_prof.model);
    assert_eq!(ui.config.role_spec(OrchestrationRole::Developer), dev_spec);
    assert!(!ui.config.role_is_inherited(OrchestrationRole::Developer));
    let saved_toml = fs::read_to_string(&tmp_cfg).expect("read providers.toml after DEVELOPER");
    assert!(
        saved_toml.contains(&dev_spec),
        "saved providers.toml missing {dev_spec:?}:\n{saved_toml}"
    );

    // 4. Assign CHECKER a different model; HEAD remains unchanged
    pick_api_model(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        OrchestrationRole::Checker,
        2,
        0,
    );
    let chk_prof = ui
        .config
        .resolve_role(OrchestrationRole::Checker)
        .expect("resolved CHECKER");
    let chk_spec = format!("{}@{}", chk_prof.id, chk_prof.model);
    assert_ne!(chk_spec, dev_spec);
    assert_eq!(ui.config.role_spec(OrchestrationRole::Checker), chk_spec);
    assert!(!ui.config.role_is_inherited(OrchestrationRole::Checker));
    assert_eq!(ui.config.role_spec(OrchestrationRole::Head), orig_head_spec);

    // 5. Backspace on DEVELOPER resets it to inherit HEAD
    let dev_idx = OrchestrationRole::ALL
        .iter()
        .position(|&r| r == OrchestrationRole::Developer)
        .expect("dev idx");
    while ui.settings_role_cursor > dev_idx {
        send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Up));
    }
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Backspace),
    );
    assert!(ui.config.role_is_inherited(OrchestrationRole::Developer));
    assert_eq!(
        ui.config.role_spec(OrchestrationRole::Developer),
        ui.config.role_spec(OrchestrationRole::Head)
    );

    // 6. Verify remaining orchestration roles (workers + MAGI nodes) can all be assigned via picker
    for (idx, role) in [
        OrchestrationRole::Orchestrator,
        OrchestrationRole::Scout,
        OrchestrationRole::Reviewer,
        OrchestrationRole::Melchior,
        OrchestrationRole::Balthasar,
        OrchestrationRole::Casper,
    ]
    .into_iter()
    .enumerate()
    {
        pick_api_model(&mut ui, &mut bridge, &mut ctx, &mut rt, role, 1, idx % 3);
        let prof = ui.config.resolve_role(role).expect("resolved role");
        let spec = format!("{}@{}", prof.id, prof.model);
        assert_eq!(ui.config.role_spec(role), spec);
        assert!(!ui.config.role_is_inherited(role));
    }

    // 7. Assign HEAD via picker -> updates active_provider and 1:CHAT telemetry
    pick_api_model(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        OrchestrationRole::Head,
        1,
        2,
    );
    let head_prof = ui
        .config
        .resolve_role(OrchestrationRole::Head)
        .expect("resolved HEAD");
    let head_spec = format!("{}@{}", head_prof.id, head_prof.model);
    assert_eq!(ui.config.active_provider, head_spec);
    assert_eq!(ui.config.role_spec(OrchestrationRole::Developer), head_spec);

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(1)));
    assert_eq!(ui.screen, ActiveScreen::Chat);
    let chat_snap = render_snapshot(&ui, 128, 30).expect("render 1:CHAT after HEAD assign");
    let telemetry = format!("Model: {} · {}", head_prof.id, head_prof.model);
    assert!(
        chat_snap.contains(&telemetry),
        "missing {telemetry:?} in 1:CHAT:\n{chat_snap}"
    );

    // 8. 1:CHAT input history recall with Up/Down arrows and draft restore
    ui.push_input_history("first msg");
    ui.push_input_history("second msg");
    for c in "dr".chars() {
        send(
            &mut ui,
            &mut bridge,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(c)),
        );
    }
    assert_eq!(ui.input_buffer, "dr");

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Up));
    assert_eq!(ui.input_buffer, "second msg");
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Up));
    assert_eq!(ui.input_buffer, "first msg");
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Up));
    assert_eq!(ui.input_buffer, "first msg");

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Down));
    assert_eq!(ui.input_buffer, "second msg");
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Down));
    assert_eq!(ui.input_buffer, "dr");
}

#[test]
fn apply_modal_lists_conflicts_and_overwrites_with_backup_on_o_or_ru_shcha() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let pid = std::process::id();
    let ws = std::env::temp_dir().join(format!("m_agi_conflict_ws_{pid}"));
    let ext_ws = std::env::temp_dir().join(format!("m_agi_conflict_ext_{pid}"));
    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&ext_ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    fs::create_dir_all(&ext_ws).expect("mkdir ext_ws");
    let tmp_cfg = ws.join("providers.toml");
    std::env::set_var("M_AGI_CONFIG", &tmp_cfg);

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-conflict", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    let send = |ui: &mut UiModel,
                bridge: &mut LoadoutBridge,
                ctx: &mut ContextEngine,
                rt: &mut RuntimeState,
                ev: KeyEvent| {
        assert!(!handle_key_event(ui, bridge, &mem, ctx, rt, ev));
    };

    // 1) Initial install via F3 SETTINGS creates AGENTS.md, then edit it to trigger a conflict.
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(3)));
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('a')),
    );
    assert!(ui.apply_modal.is_some());
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert!(ui.apply_modal.is_none());

    let agents_path = ws.join("AGENTS.md");
    let kit_agents = fs::read_to_string(&agents_path).expect("read kit AGENTS.md");
    let user_edit = "# User edited AGENTS.md\nCustom local instructions.\n";
    fs::write(&agents_path, user_edit).expect("write user edit");

    // 2) Re-apply via F3 UI path -> modal lists AGENTS.md and explains why it was kept.
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('a')),
    );
    {
        let modal = ui.apply_modal.as_mut().expect("conflict modal open");
        assert_eq!(modal.conflicts, vec!["AGENTS.md".to_string()]);
        modal.stage = 3;
    }
    let conflict_snap = render_snapshot(&ui, 120, 32).expect("render conflict modal");
    for needle in [
        "MAGI // CONFLICT: 1 FILE(S)",
        "BALTHASAR-2 [CONFLICT]",
        "You modified these files after the previous install — the kit did not overwrite them:",
        "AGENTS.md",
        "[Enter/Esc] Keep as is · [o] Overwrite with kit version (backup *.m-agi-bak)",
    ] {
        assert!(
            conflict_snap.contains(needle),
            "missing {needle:?} in conflict modal:\n{conflict_snap}"
        );
    }

    // 3) Press 'o' -> overwrites AGENTS.md with kit content, saves user edit in AGENTS.md.m-agi-bak.
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('o')),
    );
    assert_eq!(
        fs::read_to_string(&agents_path).expect("read overwritten AGENTS.md"),
        kit_agents
    );
    assert_eq!(
        fs::read_to_string(ws.join("AGENTS.md.m-agi-bak")).expect("read backup"),
        user_edit
    );
    let resolved_snap = render_snapshot(&ui, 120, 32).expect("render resolved modal");
    for needle in [
        "MAGI // 3/3 ACCEPTED",
        "Overwritten: 1 · backups: AGENTS.md.m-agi-bak",
    ] {
        assert!(
            resolved_snap.contains(needle),
            "missing {needle:?} in resolved modal:\n{resolved_snap}"
        );
    }
    assert!(ui.status_msg.contains("OVERWRITTEN"));
    assert!(ui
        .chat_log
        .iter()
        .any(|(tag, msg, _)| tag == "APPLY" && msg.contains("AGENTS.md.m-agi-bak")));

    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Esc));
    assert!(ui.apply_modal.is_none());

    // 4) Also verify Russian 'щ' via F6 EXP.HARNESS target path.
    bridge.set_target_dir(ext_ws.clone());
    ui.target_path = ext_ws.display().to_string();
    ui.exp_state.target = ui.target_path.clone();
    while ui.exp_state.loadout.adapter != "codex" {
        ui.exp_state.cycle_adapter(1);
    }
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::F(6)));
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('a')),
    );
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char(' ')),
    );
    let ext_agents = ext_ws.join("AGENTS.md");
    let ext_kit_agents = fs::read_to_string(&ext_agents).expect("read ext kit AGENTS.md");
    let ext_user_edit = "# Ext custom AGENTS.md\n";
    fs::write(&ext_agents, ext_user_edit).expect("write ext user edit");

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('a')),
    );
    ui.apply_modal.as_mut().expect("ext conflict modal").stage = 3;
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('щ')),
    );
    assert_eq!(
        fs::read_to_string(&ext_agents).expect("read ext overwritten AGENTS.md"),
        ext_kit_agents
    );
    assert_eq!(
        fs::read_to_string(ext_ws.join("AGENTS.md.m-agi-bak")).expect("read ext backup"),
        ext_user_edit
    );
    let ext_resolved = render_snapshot(&ui, 120, 32).expect("render ext resolved modal");
    assert!(ext_resolved.contains("MAGI // 3/3 ACCEPTED"));
    send(&mut ui, &mut bridge, &mut ctx, &mut rt, key(KeyCode::Enter));
    assert!(ui.apply_modal.is_none());

    // 5) Truncation check when > 8 conflicts exist.
    ui.apply_modal = Some(ApplyModalState {
        stage: 3,
        conflict_count: 10,
        summary: "codex -> /tmp/demo | +0 ~0 -0 | Conflicts: 10".into(),
        conflicts: (1..=10).map(|i| format!("file_{i}.md")).collect(),
        ..Default::default()
    });
    let many_snap = render_snapshot(&ui, 120, 32).expect("render >8 conflicts modal");
    for needle in ["MAGI // CONFLICT: 10 FILE(S)", "file_8.md", "… and 2"] {
        assert!(
            many_snap.contains(needle),
            "missing {needle:?} in >8 conflicts modal:\n{many_snap}"
        );
    }
    assert!(
        !many_snap.contains("file_9.md"),
        "9th conflict should be truncated:\n{many_snap}"
    );

    std::env::remove_var("M_AGI_CONFIG");
    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&ext_ws);
}

#[test]
fn shortcut_recorder_records_ctrl_v_when_terminal_sends_bracketed_paste() {
    use m_agi::tui::controller::handle_paste_event;
    use m_agi::tui::shortcuts::{ChatAction, RecordStep, ShortcutRecorder};
    use m_agi::tui::state::SettingsTab;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let bridge = LoadoutBridge::new(kit_root.clone(), kit_root);
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mut ui = UiModel::new(
        ActiveScreen::Settings,
        AppConfig::default_with_presets(),
        Vec::new(),
        state,
    );
    ui.settings_tab = SettingsTab::Shortcuts;
    ui.shortcut_recorder = Some(ShortcutRecorder::new(ChatAction::PasteClipboard));

    // The terminal swallowed Ctrl+V and delivered the clipboard text as a paste event.
    handle_paste_event(&mut ui, "some clipboard text");

    let rec = ui.shortcut_recorder.as_mut().expect("recorder stays open");
    assert_eq!(rec.preview_label(), "Ctrl+V");
    assert!(rec.notice.as_deref().is_some_and(|n| n.contains("Ctrl+V")));
    assert!(
        ui.input_buffer.is_empty(),
        "paste must not leak into chat input"
    );
    let rec = ui.shortcut_recorder.as_mut().expect("recorder");
    assert!(matches!(
        rec.feed_key(crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Enter,
            crossterm::event::KeyModifiers::NONE
        )),
        RecordStep::Commit(b) if b.display() == "Ctrl+V"
    ));
}

#[test]
fn dynamic_image_counter_per_session_model_and_ctrl_o_thinking_toggle() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::theme::{GOLD, NEON_GREEN};
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use m_agi::{ImageAttachment, StreamEvent};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws =
        std::env::temp_dir().join(format!("m_agi_img_sess_model_think_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let tmp_cfg = ws.join("providers.toml");
    let prev_cfg = std::env::var_os("M_AGI_CONFIG");
    std::env::set_var("M_AGI_CONFIG", &tmp_cfg);

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-img-model-think", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let send = |ui: &mut UiModel,
                bridge: &mut LoadoutBridge,
                ctx: &mut ContextEngine,
                rt: &mut RuntimeState,
                ev: KeyEvent| {
        assert!(!handle_key_event(ui, bridge, &mem, ctx, rt, ev));
    };
    let type_and_enter = |ui: &mut UiModel,
                          bridge: &mut LoadoutBridge,
                          ctx: &mut ContextEngine,
                          rt: &mut RuntimeState,
                          text: &str| {
        for ch in text.chars() {
            assert!(!handle_key_event(
                ui,
                bridge,
                &mem,
                ctx,
                rt,
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            ));
        }
        assert!(!handle_key_event(
            ui,
            bridge,
            &mem,
            ctx,
            rt,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        ));
    };
    let dummy_img = |name: &str| ImageAttachment {
        path: ws.join(name).display().to_string(),
        filename: name.into(),
        mime_type: "image/png".into(),
        byte_len: 256,
    };

    // 1. Dynamic [IMAGE_N] and [PASTE_N] counter reset via Ctrl+Delete.
    assert_eq!(ui.attach_image_chip(dummy_img("first.png")), "[IMAGE_1]");
    assert!(ui.input_buffer.contains("[IMAGE_1]"));
    assert_eq!(ui.chips.len(), 1);

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL),
    );
    assert!(ui.input_buffer.is_empty());
    assert_eq!(ui.attach_image_chip(dummy_img("second.png")), "[IMAGE_1]");
    assert_eq!(ui.chips.len(), 1);

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL),
    );
    ui.chat_log
        .push(("USER".into(), "опиши [IMAGE_1]".into(), GOLD));
    assert_eq!(ui.attach_image_chip(dummy_img("third.png")), "[IMAGE_2]");
    assert_eq!(ui.chips.len(), 2);

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL),
    );
    assert_eq!(ui.attach_image_chip(dummy_img("fourth.png")), "[IMAGE_2]");
    assert_eq!(ui.chips.len(), 2);

    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL),
    );
    let big_paste = "line\n".repeat(6);
    assert_eq!(
        ui.paste_text_into_input(&big_paste),
        Some("[PASTE_1]".into())
    );
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL),
    );
    assert_eq!(
        ui.paste_text_into_input(&big_paste),
        Some("[PASTE_1]".into())
    );
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL),
    );

    // 2. Per-session model override via /model vs base model in settings.
    assert_eq!(ui.config.active_provider, "agy");
    assert!(ui.active_session_model.is_none());
    let base_snap = render_snapshot(&ui, 136, 30).expect("base_snap");
    assert!(
        base_snap.contains("CHAT // agy · pro") && base_snap.contains("Model: agy · pro"),
        "expected base agy · pro in Session #1:\n{base_snap}"
    );

    type_and_enter(&mut ui, &mut bridge, &mut ctx, &mut rt, "/model codex@o3");
    assert_eq!(ui.active_session_model.as_deref(), Some("codex@o3"));
    assert_eq!(ui.config.active_provider, "agy");
    let s1_codex = render_snapshot(&ui, 136, 30).expect("s1_codex");
    assert!(
        s1_codex.contains("CHAT // codex · o3") && s1_codex.contains("Model: codex · o3"),
        "expected codex · o3 in Session #1:\n{s1_codex}"
    );

    // New Session #2 inherits base model (agy · pro).
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('='), KeyModifiers::ALT),
    );
    assert_eq!(ui.active_session_idx, 1);
    assert!(ui.active_session_model.is_none());
    let s2_base = render_snapshot(&ui, 136, 30).expect("s2_base");
    assert!(
        s2_base.contains("CHAT // agy · pro") && s2_base.contains("Model: agy · pro"),
        "expected Session #2 to start with base agy · pro:\n{s2_base}"
    );

    type_and_enter(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        "/model claude@claude-sonnet-4-5",
    );
    assert_eq!(
        ui.active_session_model.as_deref(),
        Some("claude@claude-sonnet-4-5")
    );
    let s2_claude = render_snapshot(&ui, 136, 30).expect("s2_claude");
    assert!(
        s2_claude.contains("Model: claude · claude-sonnet-4-5"),
        "expected claude · claude-sonnet-4-5 in Session #2:\n{s2_claude}"
    );

    // Switch back to Session #1 via Alt+1 -> still codex · o3.
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT),
    );
    assert_eq!(ui.active_session_idx, 0);
    let s1_back = render_snapshot(&ui, 136, 30).expect("s1_back");
    assert!(
        s1_back.contains("Model: codex · o3"),
        "expected Session #1 to preserve codex · o3:\n{s1_back}"
    );

    // /model reset ranks #1 in slash autocomplete and immediately returns Session #1 to base agy · pro.
    type_and_enter(&mut ui, &mut bridge, &mut ctx, &mut rt, "/model reset");
    assert!(ui.active_session_model.is_none());
    let s1_reset = render_snapshot(&ui, 136, 30).expect("s1_reset");
    assert!(
        s1_reset.contains("Model: agy · pro"),
        "expected Session #1 to reset to agy · pro:\n{s1_reset}"
    );

    // Bare /model + Enter directly opens the session picker; Esc returns straight to Chat.
    type_and_enter(&mut ui, &mut bridge, &mut ctx, &mut rt, "/model");
    assert_eq!(ui.screen, ActiveScreen::Settings);
    assert!(ui.models_assign_session);
    let picker_snap = render_snapshot(&ui, 136, 30).expect("picker_snap");
    assert!(
        picker_snap.contains("SELECT MODEL FOR SESSION #1"),
        "missing session picker banner:\n{picker_snap}"
    );
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
    );
    assert_eq!(ui.screen, ActiveScreen::Chat);
    assert!(!ui.models_assign_session);

    // 3. Ctrl+O live & persisted thinking display.
    ui.chat_log.clear();
    ui.chat_thoughts.clear();
    ui.chat_log
        .push(("USER".into(), "проверь маршруты".into(), GOLD));
    ui.chat_log.push(("glm".into(), String::new(), NEON_GREEN));
    ui.streaming = true;
    ui.live_action_summary = "Analyzing request and workspace context...".into();
    rt.turn_seq = 99;
    rt.accum = TurnAccum {
        chat_log_idx: Some(1),
        ..Default::default()
    };

    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            99,
            StreamEvent::ThinkingDelta("Шаг 1: проверяю маршруты\nШаг 2: сверяю типы".into()),
        ),
    );
    assert!(!ui.show_thinking);
    let live_collapsed = render_snapshot(&ui, 136, 32).expect("live_collapsed");
    assert!(
        live_collapsed.contains("THINKING")
            && live_collapsed.contains("Шаг 2: сверяю типы")
            && live_collapsed.contains("[Ctrl+O: thinking]")
            && !live_collapsed.contains("Analyzing request and workspace context...")
            && !live_collapsed.contains("Шаг 1: проверяю маршруты"),
        "unexpected collapsed live thinking render:\n{live_collapsed}"
    );

    // Press Ctrl+O -> expands full live thinking block.
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
    );
    assert!(ui.show_thinking);
    let live_expanded = render_snapshot(&ui, 136, 32).expect("live_expanded");
    assert!(
        live_expanded.contains("💭")
            && live_expanded.contains("THINKING [Ctrl+O hide]")
            && live_expanded.contains("Шаг 1: проверяю маршруты")
            && live_expanded.contains("Шаг 2: сверяю типы"),
        "expected expanded live thinking lines:\n{live_expanded}"
    );

    // Finish stream -> thinking stays persisted and visible while show_thinking == true.
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(99, StreamEvent::TextDelta("Ответ готов.".into())),
    );
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(99, StreamEvent::Done),
    );
    assert!(!ui.streaming);
    let done_expanded = render_snapshot(&ui, 136, 32).expect("done_expanded");
    assert!(
        done_expanded.contains("Шаг 1: проверяю маршруты")
            && done_expanded.contains("Шаг 2: сверяю типы")
            && done_expanded.contains("Ответ готов."),
        "expected persisted thinking + reply after Done:\n{done_expanded}"
    );

    // Press Russian Ctrl+Щ -> hides persisted thinking while keeping reply visible.
    send(
        &mut ui,
        &mut bridge,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('щ'), KeyModifiers::CONTROL),
    );
    assert!(!ui.show_thinking);
    let done_hidden = render_snapshot(&ui, 136, 32).expect("done_hidden");
    assert!(
        !done_hidden.contains("Шаг 1: проверяю маршруты") && done_hidden.contains("Ответ готов."),
        "expected thinking hidden and reply kept:\n{done_hidden}"
    );

    match prev_cfg {
        Some(v) => std::env::set_var("M_AGI_CONFIG", v),
        None => std::env::remove_var("M_AGI_CONFIG"),
    }
    let _ = fs::remove_dir_all(&ws);
}

#[test]
fn ctrl_d_opens_exit_confirm_modal_yes_no_and_ctrl_q_quits_immediately() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_exit_confirm_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let tmp_cfg = ws.join("providers.toml");
    let prev_cfg = std::env::var_os("M_AGI_CONFIG");
    std::env::set_var("M_AGI_CONFIG", &tmp_cfg);

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-exit-confirm", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(8);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
    assert!(ui.exit_confirm.is_none());

    // 1. Ctrl+D opens modal with "no (n)" focused by default, does NOT quit.
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
    ));
    assert_eq!(ui.exit_confirm, Some(false));
    let modal_snap = render_snapshot(&ui, 120, 30).expect("modal_snap");
    assert!(
        modal_snap.contains("EXIT ?")
            && modal_snap.contains("[ yes (y) ]")
            && modal_snap.contains("[ no (n) ]"),
        "expected exit confirmation modal in snapshot:\n{modal_snap}"
    );

    // 2. Pressing 'n' cancels and closes the modal.
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
    ));
    assert!(ui.exit_confirm.is_none());

    // 3. Second Ctrl+D -> Esc closes the modal.
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
    ));
    assert_eq!(ui.exit_confirm, Some(false));
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
    ));
    assert!(ui.exit_confirm.is_none());

    // 4. Third Ctrl+D -> Enter while "no" is focused cancels instead of quitting.
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
    ));
    assert_eq!(ui.exit_confirm, Some(false));
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert!(ui.exit_confirm.is_none());

    // 5. Ctrl+D opens modal -> Left selects "yes" -> Enter quits (returns true).
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
    ));
    assert_eq!(ui.exit_confirm, Some(false));
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
    ));
    assert_eq!(ui.exit_confirm, Some(true));
    assert!(handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));

    // 6. Ctrl+D followed by 'y' quits immediately.
    ui.exit_confirm = None;
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
    ));
    assert!(handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
    ));

    // 7. Ctrl+Q quits immediately without opening the modal.
    ui.exit_confirm = None;
    assert!(handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL),
    ));
    assert!(ui.exit_confirm.is_none());

    match prev_cfg {
        Some(v) => std::env::set_var("M_AGI_CONFIG", v),
        None => std::env::remove_var("M_AGI_CONFIG"),
    }
    let _ = fs::remove_dir_all(&ws);
}

#[tokio::test]
async fn slash_model_shows_subscriptions_first_and_auth_modals_manage_keys_urls_and_cli_login() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::provider::discover_providers;
    use m_agi::tui::controller::{handle_key_event, handle_paste_event};
    use m_agi::tui::slash::match_slash_suggestions;
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    static AUTH_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _auth_guard = AUTH_TEST_LOCK.lock().await;
    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_auth_modal_e2e_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");

    struct EnvAndDirCleanup(std::path::PathBuf);
    impl Drop for EnvAndDirCleanup {
        fn drop(&mut self) {
            std::env::remove_var("M_AGI_CONFIG");
            std::env::remove_var("M_AGI_SECRETS");
            std::env::remove_var("ZHIPU_API_KEY");
            std::env::remove_var("ZAI_API_KEY");
            std::env::remove_var("GLM_API_KEY");
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = EnvAndDirCleanup(ws.clone());

    let tmp_cfg = ws.join("providers.toml");
    let secrets_path = ws.join("secrets.toml");
    std::env::set_var("M_AGI_CONFIG", &tmp_cfg);
    std::env::set_var("M_AGI_SECRETS", &secrets_path);
    std::env::remove_var("ZHIPU_API_KEY");
    std::env::remove_var("ZAI_API_KEY");
    std::env::remove_var("GLM_API_KEY");

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-auth-modal-e2e", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };

    let cfg = AppConfig::default_with_presets();
    let providers = discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    // 1. Chat `/model ` dropdown shows `[SUB]` provider overview rows first + `/model reset`,
    //    not 11 `agy@...` model rows.
    ui.input_buffer = "/model ".into();
    let chat_snap = render_snapshot(&ui, 136, 32).expect("render 1:CHAT /model popup");
    let suggestions = match_slash_suggestions("/model ", &ui.provider_autocomplete_specs());
    let first_cmds: Vec<&str> = suggestions.iter().map(|s| s.display_cmd.as_str()).collect();
    for expected_sub in [
        "/model agy",
        "/model zcode",
        "/model codex",
        "/model claude",
    ] {
        let pos = first_cmds
            .iter()
            .position(|&c| c == expected_sub)
            .unwrap_or_else(|| panic!("missing {expected_sub} in suggestions: {first_cmds:?}"));
        assert!(
            pos < 7 && suggestions[pos].description_ru.starts_with("[SUB]"),
            "expected {expected_sub} among leading [SUB] rows, got pos={pos} ({:?})",
            suggestions[pos].description_ru
        );
    }
    assert!(
        suggestions.iter().any(|s| s.display_cmd == "/model reset"),
        "expected /model reset in suggestions: {first_cmds:?}"
    );
    assert!(
        !suggestions.iter().any(|s| s.display_cmd.contains('@')),
        "expected provider overview rows without model@suffix drowning out subscriptions: {first_cmds:?}"
    );
    assert!(
        chat_snap.contains("[SUB]"),
        "expected rendered 1:CHAT slash popup to display [SUB]:\n{chat_snap}"
    );

    // 2. `/auth` -> `[API]` -> `glm` -> `[a]` API key modal + Ctrl+V paste + `0600` secrets + `[u]` URL.
    ui.input_buffer = "/auth".into();
    ui.slash_cursor = 0;
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert_eq!(ui.screen, ActiveScreen::Settings);
    assert_eq!(ui.settings_tab, SettingsTab::Models);
    assert_eq!(ui.models_nav, ModelsNav::Folders);

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
    ));
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert_eq!(
        ui.models_nav,
        ModelsNav::Providers(ProviderCategory::ApiToken)
    );

    let glm_pos = ui
        .providers
        .iter()
        .filter(|p| p.profile.category == ProviderCategory::ApiToken)
        .position(|p| p.profile.id == "glm")
        .expect("glm provider in ApiToken");
    for _ in 0..glm_pos {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        ));
    }
    assert_eq!(ui.models_cursor, glm_pos);
    assert_eq!(
        ui.config
            .provider("glm")
            .expect("glm profile")
            .base_url
            .as_deref(),
        Some("https://api.z.ai/api/paas/v4")
    );
    assert!(
        !ui.providers
            .iter()
            .find(|p| p.profile.id == "glm")
            .expect("glm status")
            .ready,
        "glm should start unset when env keys and secrets.toml are cleared"
    );

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
    ));
    assert!(ui.api_key_input.is_some());

    let sample_val = ["zai", "demo", "value", "987654321"].join("-");
    handle_paste_event(&mut ui, &format!("{sample_val}\n"));
    let modal_snap = render_snapshot(&ui, 136, 32).expect("render API KEY modal");
    for needle in ["API KEY // glm", "0600", "ZAI_API_KEY", "zai-••••4321"] {
        assert!(
            modal_snap.contains(needle),
            "expected {needle:?} in API key modal snapshot:\n{modal_snap}"
        );
    }
    assert!(
        !modal_snap.contains(&sample_val),
        "raw input leaked into API key modal snapshot:\n{modal_snap}"
    );

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert!(ui.api_key_input.is_none());
    assert!(secrets_path.is_file(), "expected secrets.toml on disk");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&secrets_path)
            .expect("secrets metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "expected 0600 permissions on secrets.toml");
    }
    if tmp_cfg.is_file() {
        let cfg_body = fs::read_to_string(&tmp_cfg).expect("read providers.toml");
        assert!(
            !cfg_body.contains(&sample_val),
            "raw input leaked into providers.toml"
        );
    }
    assert!(
        ui.chat_log
            .iter()
            .all(|(_, body, _)| !body.contains(&sample_val)),
        "raw input leaked into chat_log"
    );
    assert!(
        !ui.status_msg.contains(&sample_val),
        "raw input leaked into status_msg"
    );
    assert!(
        ui.providers
            .iter()
            .find(|p| p.profile.id == "glm")
            .expect("glm status after save")
            .ready,
        "expected glm to become ready after saving API key"
    );

    // `[u]` Base URL modal cycles GLM Z.AI / BigModel presets on Tab and persists on Enter.
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE),
    ));
    assert_eq!(
        ui.base_url_input.as_ref().map(|m| m.buffer.as_str()),
        Some("https://api.z.ai/api/paas/v4")
    );
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
    ));
    assert_eq!(
        ui.base_url_input.as_ref().map(|m| m.buffer.as_str()),
        Some("https://api.z.ai/api/coding/paas/v4")
    );
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
    ));
    assert_eq!(
        ui.base_url_input.as_ref().map(|m| m.buffer.as_str()),
        Some("https://open.bigmodel.cn/api/paas/v4")
    );
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
    ));
    assert_eq!(
        ui.base_url_input.as_ref().map(|m| m.buffer.as_str()),
        Some("https://api.z.ai/api/paas/v4")
    );
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE),
    ));
    assert_eq!(
        ui.base_url_input.as_ref().map(|m| m.buffer.as_str()),
        Some("https://api.z.ai/api/coding/paas/v4")
    );
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert!(ui.base_url_input.is_none());
    assert_eq!(
        ui.config
            .provider("glm")
            .expect("glm profile after url save")
            .base_url
            .as_deref(),
        Some("https://api.z.ai/api/coding/paas/v4")
    );
    let saved_cfg = fs::read_to_string(&tmp_cfg).expect("read saved providers.toml");
    assert!(
        saved_cfg.contains("https://api.z.ai/api/coding/paas/v4"),
        "expected updated base_url persisted in providers.toml"
    );
    assert!(
        !saved_cfg.contains(&sample_val),
        "raw secret leaked into persisted providers.toml"
    );

    // 3. `[SUBSCRIPTIONS]` -> `[a]` queues PendingTerminalAuth on ready CLI (`agy`),
    //    and shows install hint cleanly on unset CLI (`claude`).
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
    ));
    assert_eq!(ui.models_nav, ModelsNav::Folders);

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
    ));
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert_eq!(
        ui.models_nav,
        ModelsNav::Providers(ProviderCategory::SubscriptionCli)
    );

    for st in &mut ui.providers {
        if st.profile.id == "agy" {
            st.ready = true;
        } else if st.profile.id == "claude" {
            st.ready = false;
        }
    }

    let sub_ids: Vec<String> = ui
        .providers
        .iter()
        .filter(|p| p.profile.category == ProviderCategory::SubscriptionCli)
        .map(|p| p.profile.id.clone())
        .collect();
    let agy_pos = sub_ids.iter().position(|id| id == "agy").expect("agy");
    let claude_pos = sub_ids
        .iter()
        .position(|id| id == "claude")
        .expect("claude");
    for _ in 0..agy_pos {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        ));
    }
    assert_eq!(ui.models_cursor, agy_pos);

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
    ));
    let auth = ui
        .pending_terminal_auth
        .take()
        .expect("expected PendingTerminalAuth for ready agy CLI");
    assert_eq!(auth.provider_id, "agy");
    assert_eq!(auth.args, vec!["login".to_string()]);

    for _ in agy_pos..claude_pos {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        ));
    }
    assert_eq!(ui.models_cursor, claude_pos);

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
    ));
    assert!(ui.pending_terminal_auth.is_none());
    assert!(
        ui.status_msg.contains("claude-code"),
        "expected install hint containing 'claude-code', got: {}",
        ui.status_msg
    );
}

#[test]
fn settings_map_tab_renders_merkle_index_and_sends_proposal_to_chat() {
    use m_agi::code_index::index_workspace;
    use m_agi::tui::slash::match_slash_suggestions;
    use m_agi::tui::state::SettingsTab;

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_map_tab_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(ws.join("src")).expect("mkdir src");
    fs::create_dir_all(ws.join("utils")).expect("mkdir utils");

    struct DirCleanup(std::path::PathBuf);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = DirCleanup(ws.clone());

    let mut god_body = String::new();
    for i in 0..540 {
        god_body.push_str(&format!("def fn_{i}():\n    return {i}\n"));
    }
    fs::write(ws.join("src/monolith.py"), god_body).expect("write god file");
    for name in ["a.py", "b.py", "c.py", "d.py"] {
        fs::write(ws.join("utils").join(name), "def helper():\n    return 1\n")
            .expect("write util file");
    }

    let memory = MemoryStore::open_for_workspace(&ws).expect("open mem");
    let report = index_workspace(&ws, &memory).expect("index workspace");
    assert!(
        !report.audit.proposals.is_empty(),
        "expected structure proposals"
    );

    let cfg = AppConfig::default_with_presets();
    let bridge = LoadoutBridge::new(kit_root, ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mut ui = UiModel::new(ActiveScreen::Settings, cfg, Vec::new(), state);
    ui.settings_tab = SettingsTab::Map;
    ui.code_index = Some(report.clone());

    let snap = render_snapshot(&ui, 114, 30).expect("render 5:MAP snapshot");
    for needle in ["5:MAP", "MERKLE:", "STRUCTURE AUDIT & REPO MAP"] {
        assert!(
            snap.contains(needle),
            "missing {needle:?} in 5:MAP snapshot:\n{snap}"
        );
    }
    assert!(
        report
            .audit
            .proposals
            .iter()
            .any(|p| snap.contains(&p.title)),
        "expected at least one proposal title in 5:MAP snapshot:\n{snap}"
    );

    let map_suggestions = match_slash_suggestions("/ma", &[]);
    assert!(
        map_suggestions.iter().any(|s| s.display_cmd == "/map"),
        "expected /map in /ma suggestions: {map_suggestions:?}"
    );
    let update_suggestions = match_slash_suggestions("/up", &[]);
    assert!(
        update_suggestions
            .iter()
            .any(|s| s.display_cmd == "/update"),
        "expected /update in /up suggestions: {update_suggestions:?}"
    );
}

#[test]
fn mac_friendly_tab_clicks_and_arrow_top_nav_switch_screens() {
    use crossterm::event::{
        KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use m_agi::tui::controller::{
        drain_pending_screen_switch, handle_key_event, handle_mouse_event,
    };
    use m_agi::tui::state::{NavFocus, SettingsTab};
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_tab_nav_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");

    struct DirCleanup(std::path::PathBuf);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = DirCleanup(ws.clone());

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-tab-nav", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(8);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };

    let mut ui = UiModel::new(
        ActiveScreen::Guide,
        AppConfig::default_with_presets(),
        Vec::new(),
        state,
    );
    ui.guide_chapter = 0;
    let _ = render_snapshot(&ui, 120, 30).expect("render Guide snapshot");

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
    ));
    assert_eq!(
        ui.nav_focus,
        NavFocus::TopTabs,
        "expected Up from chapter 0 to focus top nav"
    );
    let focused_snap = render_snapshot(&ui, 120, 30).expect("render focused Guide snapshot");
    assert!(
        focused_snap.contains("▸"),
        "expected top nav focus indicator '▸' in snapshot:\n{focused_snap}"
    );

    for _ in 0..3 {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            KeyEvent::new(KeyCode::Left, KeyModifiers::NONE),
        ));
    }
    assert_eq!(ui.screen, ActiveScreen::Chat);
    assert_eq!(ui.nav_focus, NavFocus::TopTabs);

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
    ));
    assert_eq!(ui.nav_focus, NavFocus::Content);

    let (y, xs, _xe, _) = ui
        .chat_layout
        .borrow()
        .top_tab_hits
        .iter()
        .copied()
        .find(|&(_, _, _, s)| s == ActiveScreen::Settings)
        .expect("Settings hitbox in top_tab_hits");
    handle_mouse_event(
        &mut ui,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: xs,
            row: y,
            modifiers: KeyModifiers::NONE,
        },
    );
    drain_pending_screen_switch(&mut ui, &bridge, &mem);
    assert_eq!(ui.screen, ActiveScreen::Settings);
    assert_eq!(ui.nav_focus, NavFocus::Content);

    // 3-level arrow navigation on 3:SETTINGS: TopTabs <-> SubTabs <-> Content.
    ui.nav_focus = NavFocus::TopTabs;
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
    ));
    assert_eq!(ui.nav_focus, NavFocus::SubTabs);
    let sub_core_snap = render_snapshot(&ui, 120, 30).expect("render Settings SubTabs snapshot");
    assert!(
        sub_core_snap.contains("[▸1:CORE◂]"),
        "expected '[▸1:CORE◂]' in snapshot:\n{sub_core_snap}"
    );

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Right, KeyModifiers::NONE),
    ));
    assert_eq!(ui.settings_tab, SettingsTab::Ctx);
    assert_eq!(ui.nav_focus, NavFocus::SubTabs);
    let sub_ctx_snap = render_snapshot(&ui, 120, 30).expect("render Settings CTX SubTabs snapshot");
    assert!(
        sub_ctx_snap.contains("[▸2:CTX◂]"),
        "expected '[▸2:CTX◂]' in snapshot:\n{sub_ctx_snap}"
    );

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
    ));
    assert_eq!(ui.nav_focus, NavFocus::Content);

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
    ));
    assert_eq!(ui.nav_focus, NavFocus::SubTabs);

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Up, KeyModifiers::NONE),
    ));
    assert_eq!(ui.nav_focus, NavFocus::TopTabs);

    let _ = render_snapshot(&ui, 120, 30).expect("render Settings snapshot");
    let (sy, sxs, _sxe, _) = ui
        .chat_layout
        .borrow()
        .settings_tab_hits
        .iter()
        .copied()
        .find(|&(_, _, _, tab)| tab == SettingsTab::Map)
        .expect("Map hitbox in settings_tab_hits");
    handle_mouse_event(
        &mut ui,
        MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: sxs,
            row: sy,
            modifiers: KeyModifiers::NONE,
        },
    );
    assert_eq!(ui.settings_tab, SettingsTab::Map);
    assert_eq!(ui.nav_focus, NavFocus::Content);
}

#[test]
fn smooth_120hz_chat_scroll_glides_and_clamps_without_overflow() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let bridge = LoadoutBridge::new(root.clone(), root);
    let state = bridge.fetch_state(None, None).expect("fetch bridge state");
    let mut ui = UiModel::new(
        ActiveScreen::Chat,
        AppConfig::default_with_presets(),
        Vec::new(),
        state,
    );
    let sixty_lines = (1..=60)
        .map(|i| format!("line_{i:02}: alpha beta gamma delta"))
        .collect::<Vec<_>>()
        .join("\n");
    ui.chat_log
        .push(("M-AGI".into(), sixty_lines, m_agi::tui::theme::CYAN));
    render_snapshot(&ui, 110, 24).expect("render 60-line chat");
    let max_s = ui.chat_layout.borrow().max_scroll;
    assert!(max_s >= 20, "expected max_s >= 20, got {max_s}");

    ui.chat_scroll = 0;
    ui.chat_follow_tail = false;
    ui.sync_chat_scroll_targets();

    ui.scroll_chat_smooth(12);
    assert!(ui.is_smooth_scrolling());
    assert!(
        ui.chat_scroll > 0 && ui.chat_scroll < 12,
        "expected immediate partial glide, got {}",
        ui.chat_scroll
    );

    for _ in 0..30 {
        if !ui.is_smooth_scrolling() {
            break;
        }
        let _ = ui.tick_smooth_scroll();
    }
    assert!(
        !ui.is_smooth_scrolling(),
        "expected smooth scroll to settle"
    );
    assert_eq!(ui.chat_scroll, 12);
    assert!(!ui.chat_follow_tail);

    ui.scroll_chat_smooth(500);
    for _ in 0..120 {
        if !ui.is_smooth_scrolling() {
            break;
        }
        let _ = ui.tick_smooth_scroll();
    }
    assert!(
        !ui.is_smooth_scrolling(),
        "expected clamped scroll to settle"
    );
    assert_eq!(ui.chat_scroll, max_s);
    assert!(ui.chat_follow_tail);
}

#[test]
fn chat_session_autosave_and_resume_picker_restores_context_and_model() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::{handle_key_event, persist_active_session};
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    struct DirCleanup(std::path::PathBuf);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_resume_e2e_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = DirCleanup(ws.clone());

    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch bridge state");

    let mut ctx = ContextEngine::new("sess-1", build_knowledge_prefix(&ws));
    ctx.push_turn(MessageRole::User, "Implement safe session resume", None);
    ctx.push_turn(
        MessageRole::Assistant,
        "Added SQLite snapshot persistence.",
        Some("claude-sonnet-4-6".into()),
    );
    ctx.anchored.intent_and_constraints = "Keep API stable".into();

    let mut ui = UiModel::new(
        ActiveScreen::Chat,
        AppConfig::default_with_presets(),
        Vec::new(),
        state.clone(),
    );
    ui.chat_log.push((
        "YOU".into(),
        "Implement safe session resume".into(),
        m_agi::tui::theme::CYAN,
    ));
    ui.chat_log.push((
        "claude".into(),
        "Added SQLite snapshot persistence.".into(),
        m_agi::tui::theme::NEON_GREEN,
    ));
    ui.chat_thoughts.insert(1, "deep chain".into());
    ui.active_session_model = Some("claude@sonnet".into());
    persist_active_session(&ui, &ctx, &mem);

    let mut ui2 = UiModel::new(
        ActiveScreen::Chat,
        AppConfig::default_with_presets(),
        Vec::new(),
        state,
    );
    let mut ctx2 = ContextEngine::new("sess-fresh", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(8);
    let mut rt2 = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };

    ui2.input_buffer = "/resume".into();
    ui2.input_cursor = ui2.input_buffer.len();
    assert!(!handle_key_event(
        &mut ui2,
        &mut bridge,
        &mem,
        &mut ctx2,
        &mut rt2,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert!(ui2.resume_picker.is_some());
    let snap = render_snapshot(&ui2, 110, 28).expect("render resume picker snapshot");
    assert!(
        snap.contains("RESUME SESSION"),
        "expected RESUME SESSION modal in:\n{snap}"
    );

    assert!(!handle_key_event(
        &mut ui2,
        &mut bridge,
        &mem,
        &mut ctx2,
        &mut rt2,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert!(ui2.resume_picker.is_none());
    assert_eq!(ctx2.turns.len(), 2);
    assert_eq!(ctx2.anchored.intent_and_constraints, "Keep API stable");
    assert!(ui2.chat_log.len() >= 2);
    assert_eq!(
        ui2.chat_thoughts.get(&1).map(String::as_str),
        Some("deep chain")
    );
    assert_eq!(ui2.active_session_model.as_deref(), Some("claude@sonnet"));
}

#[test]
fn hud_shows_real_model_context_window_and_clear_telemetry_labels() {
    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let bridge = LoadoutBridge::new(kit_root.clone(), kit_root);
    let state = bridge.fetch_state(None, None).expect("fetch bridge state");
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let chat_snap = render_snapshot(&ui, 118, 28).expect("render chat hud snapshot");
    assert!(
        chat_snap.contains("CONTEXT: ")
            && chat_snap.contains("/ 1000000 tok")
            && !chat_snap.contains("/12000")
            && !chat_snap.contains("/ 12000")
            && chat_snap.contains("Masked:")
            && chat_snap.contains("Cache:")
            && chat_snap.contains("Compact:"),
        "expected real model context window and English telemetry labels in chat HUD:\n{chat_snap}"
    );

    ui.screen = ActiveScreen::Settings;
    let settings_snap = render_snapshot(&ui, 118, 28).expect("render settings hud snapshot");
    assert!(
        settings_snap.contains("/ 12000 tok"),
        "expected startup soft ceiling in settings HUD:\n{settings_snap}"
    );
}

#[test]
fn inter_session_share_reply_delivery_and_loop_guards() {
    use m_agi::tui::controller::{
        deliver_completed_peer_reply, dispatch_message_to_peer_session,
        format_open_sessions_summary, share_last_reply_to_peer_session, MAX_SESSION_HOPS,
    };
    use m_agi::tui::state::{SessionAttention, SessionRelayRoute};
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    struct DirCleanup(std::path::PathBuf);
    impl Drop for DirCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_inter_session_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = DirCleanup(ws.clone());

    let bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch bridge state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-1", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let mut ui = UiModel::new(
        ActiveScreen::Chat,
        AppConfig::default_with_presets(),
        Vec::new(),
        state,
    );

    ctx.push_turn(MessageRole::User, "Проверь diff", None);
    ctx.push_turn(
        MessageRole::Assistant,
        "diff looks clean",
        Some("pro".into()),
    );

    let share_res = share_last_reply_to_peer_session(&mut ui, &ctx, 2, "проверь");
    assert!(share_res.is_ok(), "share failed: {share_res:?}");
    assert_eq!(ui.sessions.len(), 2);
    assert_eq!(ui.sessions[1].attention, SessionAttention::ReplyReady);
    let peer_uid = ui.sessions[1].uid;
    let parked_peer = ui
        .parked_runtimes
        .get(&peer_uid)
        .expect("peer session runtime parked");
    assert!(
        parked_peer
            .ctx
            .turns
            .iter()
            .any(|t| t.content.contains("diff looks clean")),
        "expected shared reply in peer session context: {:?}",
        parked_peer.ctx.turns
    );

    let summary = format_open_sessions_summary(&ui, &ctx);
    assert!(
        summary.contains("#1") && summary.contains("#2"),
        "expected open sessions summary to list #1 and #2:\n{summary}"
    );

    let self_err =
        dispatch_message_to_peer_session(&mut ui, &mem, &mut ctx, &mut rt, 1, "ping", 0, 1);
    assert!(self_err.is_err(), "cannot send message to self");

    let hop_err = dispatch_message_to_peer_session(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        2,
        "ping",
        0,
        MAX_SESSION_HOPS + 1,
    );
    assert!(hop_err.is_err(), "hop limit guard must reject excess hops");

    ui.pending_relays.push(SessionRelayRoute {
        target_uid: peer_uid,
        caller_uid: ui.active_session_uid,
        caller_idx_1based: 1,
        target_idx_1based: 2,
        remaining_rounds: 0,
        hop_depth: 1,
    });
    deliver_completed_peer_reply(&mut ui, &mem, &mut ctx, &mut rt, peer_uid, "LGTM от #2");

    assert!(ui.pending_relays.is_empty());
    assert!(
        ui.chat_log
            .iter()
            .any(|(s, b, _)| s.contains("[REPLY #2 → #1]") || b.contains("[REPLY #2 → #1]")),
        "expected relay header in chat_log: {:?}",
        ui.chat_log
    );
    assert!(
        ui.chat_log
            .iter()
            .any(|(s, b, _)| s.contains("LGTM от #2") || b.contains("LGTM от #2")),
        "expected peer reply in chat_log: {:?}",
        ui.chat_log
    );
    assert!(
        ctx.turns.iter().any(|t| t.content.contains("LGTM от #2")),
        "expected peer reply injected into caller context: {:?}",
        ctx.turns
    );
}

#[test]
fn language_switch_en_ru_has_zero_cyrillic_in_english_mode() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    m_agi::i18n::set_active_lang("en");

    struct Cleanup {
        ws: std::path::PathBuf,
        prev_cfg: Option<std::ffi::OsString>,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            m_agi::i18n::set_active_lang("en");
            match self.prev_cfg.take() {
                Some(v) => std::env::set_var("M_AGI_CONFIG", v),
                None => std::env::remove_var("M_AGI_CONFIG"),
            }
            let _ = fs::remove_dir_all(&self.ws);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_lang_switch_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let prev_cfg = std::env::var_os("M_AGI_CONFIG");
    std::env::set_var("M_AGI_CONFIG", ws.join("providers.toml"));
    let _cleanup = Cleanup {
        ws: ws.clone(),
        prev_cfg,
    };

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-lang", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let mut cfg = AppConfig::default_with_presets();
    cfg.language = "en".into();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let has_cyrillic = |s: &str| s.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    let assert_no_cyrillic = |label: &str, snap: &str| {
        assert!(
            !has_cyrillic(snap),
            "unexpected Cyrillic in {label} English snapshot:\n{snap}"
        );
    };

    let chat_en = render_snapshot(&ui, 136, 30).expect("render Chat EN");
    assert_no_cyrillic("Chat", &chat_en);

    ui.screen = ActiveScreen::Settings;
    for (label, tab) in [
        ("Settings::Core", SettingsTab::Core),
        ("Settings::Ctx", SettingsTab::Ctx),
        ("Settings::Shortcuts", SettingsTab::Shortcuts),
        ("Settings::Models", SettingsTab::Models),
        ("Settings::Map", SettingsTab::Map),
    ] {
        ui.settings_tab = tab;
        let snap = render_snapshot(&ui, 136, 30).expect(label);
        assert_no_cyrillic(label, &snap);
    }

    ui.screen = ActiveScreen::Guide;
    let guide_en = render_snapshot(&ui, 136, 30).expect("render Guide EN");
    assert_no_cyrillic("Guide", &guide_en);

    ui.screen = ActiveScreen::Evolve;
    let evolve_en = render_snapshot(&ui, 136, 30).expect("render Evolve EN");
    assert_no_cyrillic("Evolve", &evolve_en);

    ui.screen = ActiveScreen::ExpHarness;
    let harness_en = render_snapshot(&ui, 136, 30).expect("render ExpHarness EN");
    assert_no_cyrillic("ExpHarness", &harness_en);

    ui.screen = ActiveScreen::Chat;
    ui.input_buffer = "/lang ru".into();
    ui.set_input_cursor(ui.input_buffer.len());
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert_eq!(ui.config.language, "ru");

    let chat_ru = render_snapshot(&ui, 136, 30).expect("render Chat RU");
    for needle in [
        "Скрыто:",
        "Кэш:",
        "Сжато:",
        "Токены:",
        "Автосжатие:",
        "Модель:",
    ] {
        assert!(
            chat_ru.contains(needle),
            "missing {needle:?} in Russian Chat snapshot:\n{chat_ru}"
        );
    }

    ui.screen = ActiveScreen::Guide;
    let guide_ru = render_snapshot(&ui, 136, 30).expect("render Guide RU");
    assert!(
        has_cyrillic(&guide_ru),
        "expected Cyrillic text in Russian Guide snapshot:\n{guide_ru}"
    );

    ui.screen = ActiveScreen::Chat;
    ui.input_buffer = "/lang en".into();
    ui.set_input_cursor(ui.input_buffer.len());
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert_eq!(ui.config.language, "en");
    ui.chat_log.clear();

    let chat_back_en = render_snapshot(&ui, 136, 30).expect("render Chat back to EN");
    for needle in ["Masked:", "Cache:", "Compact:"] {
        assert!(
            chat_back_en.contains(needle),
            "missing {needle:?} after /lang en:\n{chat_back_en}"
        );
    }
    assert_no_cyrillic("Chat after /lang en", &chat_back_en);
}

#[test]
fn ctrl_c_copies_selection_ctrl_d_opens_exit_and_agy_thinking_tokens_render() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::theme::{GOLD, NEON_GREEN};
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use m_agi::StreamEvent;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    struct Cleanup {
        ws: std::path::PathBuf,
        prev_cfg: Option<std::ffi::OsString>,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            match self.prev_cfg.take() {
                Some(v) => std::env::set_var("M_AGI_CONFIG", v),
                None => std::env::remove_var("M_AGI_CONFIG"),
            }
            let _ = fs::remove_dir_all(&self.ws);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_ctrl_c_d_think_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let prev_cfg = std::env::var_os("M_AGI_CONFIG");
    std::env::set_var("M_AGI_CONFIG", ws.join("providers.toml"));
    let _cleanup = Cleanup {
        ws: ws.clone(),
        prev_cfg,
    };

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-ctrl-cd-think", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 1,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let cfg = AppConfig::default_with_presets();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    ui.chat_log
        .push(("agy".into(), "copied line from chat".into(), NEON_GREEN));
    render_snapshot(&ui, 120, 28).expect("populate chat_layout for selection");
    let last_row = ui.chat_layout.borrow().rows.len().saturating_sub(1);
    ui.chat_sel_anchor = Some((0, 0));
    ui.chat_sel_head = Some((last_row, 21));
    assert!(ui.selected_chat_text().is_some());

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
    ));
    assert!(ui.exit_confirm.is_none());
    assert!(ui.chat_sel_anchor.is_none());
    assert!(ui.chat_sel_head.is_none());

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
    ));
    assert_eq!(ui.exit_confirm, Some(false));
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
    ));
    assert!(ui.exit_confirm.is_none());

    ui.chat_log.clear();
    ui.chat_thoughts.clear();
    ui.chat_log.push(("USER".into(), "23*17".into(), GOLD));
    ui.chat_log.push(("agy".into(), String::new(), NEON_GREEN));
    ui.streaming = true;
    rt.turn_seq = 1;
    rt.accum = TurnAccum {
        chat_log_idx: Some(1),
        ..Default::default()
    };

    for ev in [
        StreamEvent::ThinkingTokens(104),
        StreamEvent::TextDelta("391".into()),
        StreamEvent::Done,
    ] {
        handle_bg_event(
            &mut ui,
            &mem,
            &mut ctx,
            &mut rt,
            RuntimeBgEvent::ChatStream(1, ev),
        );
    }
    assert!(!ui.streaming);

    ui.show_thinking = true;
    let chat_snap = render_snapshot(&ui, 120, 28).expect("render ThinkingTokens snapshot");
    assert!(
        chat_snap.contains("104 thinking tok") && chat_snap.contains("391"),
        "expected '104 thinking tok' and '391' in 1:CHAT snapshot:\n{chat_snap}"
    );
}

#[test]
fn ctx_enter_opens_value_modal_for_custom_number_and_presets() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);

    struct Cleanup {
        ws: std::path::PathBuf,
        prev_cfg: Option<std::ffi::OsString>,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
            match self.prev_cfg.take() {
                Some(v) => std::env::set_var("M_AGI_CONFIG", v),
                None => std::env::remove_var("M_AGI_CONFIG"),
            }
            let _ = fs::remove_dir_all(&self.ws);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_ctx_modal_custom_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let prev_cfg = std::env::var_os("M_AGI_CONFIG");
    std::env::set_var("M_AGI_CONFIG", ws.join("providers.toml"));
    let _cleanup = Cleanup {
        ws: ws.clone(),
        prev_cfg,
    };

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-ctx-modal", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let mut cfg = AppConfig::default_with_presets();
    cfg.language = "en".into();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Settings, cfg, providers, state);
    ui.settings_tab = SettingsTab::Ctx;

    let idx = ui
        .bridge_state
        .context_defs
        .iter()
        .position(|d| d.key == "m_agi_idle_timeout_secs")
        .expect("m_agi_idle_timeout_secs context_def");
    let def = ui.bridge_state.context_defs[idx].clone();
    assert!(def.choices.len() >= 3);
    ui.settings_cursor = 2 + idx;

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert!(ui.ctx_value_modal.is_some());

    let snap = render_snapshot(&ui, 120, 32).expect("render ctx value modal");
    assert!(
        snap.contains(&format!("CTX // {}", def.label)),
        "missing ctx modal title in:\n{snap}"
    );
    assert!(
        snap.contains("Digits:Custom | ↑/↓:Preset | Enter:Save | Esc:Cancel"),
        "missing ctx modal controls hint in:\n{snap}"
    );
    assert!(
        !snap.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)),
        "unexpected Cyrillic in English ctx modal:\n{snap}"
    );

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Delete),
    ));
    for ch in ['4', '5', '0'] {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(ch)),
        ));
    }
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert!(ui.ctx_value_modal.is_none());
    assert_eq!(ui.bridge_state.loadout.context[&def.key], 450);

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Right),
    ));
    assert_eq!(ui.bridge_state.loadout.context[&def.key], 600);
    assert_ne!(ui.bridge_state.loadout.context[&def.key], def.choices[1]);
}

#[tokio::test]
async fn run_shell_tool_opens_confirm_modal_and_rejects_or_executes() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::theme::NEON_GREEN;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use m_agi::StreamEvent;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    struct Cleanup {
        ws: std::path::PathBuf,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.ws);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_shell_confirm_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = Cleanup { ws: ws.clone() };

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-shell-confirm", build_knowledge_prefix(&ws));
    let (bg_tx, mut bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 5,
        chat_abort: None,
        accum: TurnAccum {
            chat_log_idx: Some(0),
            ..Default::default()
        },
    };
    let mut cfg = AppConfig::default_with_presets();
    cfg.active_provider = "openai".into();
    cfg.language = "en".into();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
    ui.chat_log
        .push(("openai".into(), String::new(), NEON_GREEN));
    ui.streaming = true;

    {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);

        handle_bg_event(
            &mut ui,
            &mem,
            &mut ctx,
            &mut rt,
            RuntimeBgEvent::ChatStream(
                5,
                StreamEvent::ToolCall(CanonicalToolCall {
                    canonical_id: "c1".into(),
                    vendor_id: Some("v1".into()),
                    name: "run_shell".into(),
                    arguments_json: r#"{"command":"echo confirm_ok_42"}"#.into(),
                }),
            ),
        );
        {
            let confirm = ui
                .shell_confirm_modal
                .as_ref()
                .expect("shell confirm modal opened");
            assert_eq!(confirm.command, "echo confirm_ok_42");
            assert!(!confirm.choice_yes);
        }

        let snap = render_snapshot(&ui, 120, 32).expect("render shell confirm modal");
        for needle in [
            "ALLOW SHELL COMMAND?",
            "echo confirm_ok_42",
            "[ yes (y) ]",
            "[ no (n) ]",
        ] {
            assert!(snap.contains(needle), "missing {needle:?} in:\n{snap}");
        }

        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
        ));
        assert!(ui.shell_confirm_modal.is_none());
    }

    let rejected_ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
        .await
        .expect("timed out waiting for rejected ToolFinished")
        .expect("bg channel closed");
    match rejected_ev {
        RuntimeBgEvent::ToolFinished {
            name,
            result: Err(msg),
            ..
        } => {
            assert_eq!(name, "run_shell");
            assert!(
                msg.contains("rejected"),
                "expected rejection message, got: {msg}"
            );
        }
        _ => panic!("expected rejected ToolFinished event"),
    }

    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            5,
            StreamEvent::ToolCall(CanonicalToolCall {
                canonical_id: "c2".into(),
                vendor_id: Some("v2".into()),
                name: "run_shell".into(),
                arguments_json: r#"{"command":"echo confirm_ok_42"}"#.into(),
            }),
        ),
    );
    assert!(ui.shell_confirm_modal.is_some());
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
    ));
    assert!(ui.shell_confirm_modal.is_none());

    let executed_ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
        .await
        .expect("timed out waiting for executed ToolFinished")
        .expect("bg channel closed");
    match executed_ev {
        RuntimeBgEvent::ToolFinished {
            name,
            result: Ok(out),
            ..
        } => {
            assert_eq!(name, "run_shell");
            assert!(
                out.contains("confirm_ok_42"),
                "expected command output in: {out}"
            );
        }
        _ => panic!("expected executed ToolFinished event"),
    }
}

#[test]
fn apply_exports_worker_routing_without_triggering_conflict_on_reapply() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);

    struct Cleanup {
        ws: std::path::PathBuf,
        prev_cfg: Option<std::ffi::OsString>,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
            match self.prev_cfg.take() {
                Some(v) => std::env::set_var("M_AGI_CONFIG", v),
                None => std::env::remove_var("M_AGI_CONFIG"),
            }
            let _ = fs::remove_dir_all(&self.ws);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_apply_routing_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let prev_cfg = std::env::var_os("M_AGI_CONFIG");
    std::env::set_var("M_AGI_CONFIG", ws.join("providers.toml"));
    let _cleanup = Cleanup {
        ws: ws.clone(),
        prev_cfg,
    };

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-apply-routing", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let mut cfg = AppConfig::default_with_presets();
    cfg.set_role_spec(OrchestrationRole::Developer, "codex@o3");
    cfg.set_role_spec(OrchestrationRole::Scout, "gemini@gemini-2.5-flash");
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::F(3)),
    ));
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('a')),
    ));
    assert!(ui.apply_modal.is_some());
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert!(ui.apply_modal.is_none());

    let routing_path = ws.join(".agent-workflow/routing.json");
    assert!(routing_path.is_file(), "routing.json must exist");
    let routing_raw = fs::read_to_string(&routing_path).expect("read routing.json");
    let routing_json: serde_json::Value =
        serde_json::from_str(&routing_raw).expect("parse routing.json");
    assert_eq!(routing_json["roles"]["developer"]["resolved"], "codex@o3");
    assert_eq!(
        routing_json["roles"]["scout"]["resolved"],
        "gemini@gemini-2.5-flash"
    );

    let loadout_md_path = ws.join(".agent-workflow/LOADOUT.md");
    let loadout_md = fs::read_to_string(&loadout_md_path).expect("read LOADOUT.md");
    assert!(
        loadout_md.contains("## Model & Role Routing"),
        "missing routing header in LOADOUT.md:\n{loadout_md}"
    );
    assert!(
        loadout_md.contains("codex@o3"),
        "missing codex@o3 in LOADOUT.md:\n{loadout_md}"
    );

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('a')),
    ));
    let modal = ui.apply_modal.as_ref().expect("second apply modal open");
    assert!(
        modal.conflicts.is_empty(),
        "expected no conflicts on reapply, got: {:?}",
        modal.conflicts
    );
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert!(ui.apply_modal.is_none());
}

fn make_sh_stub_profile(cfg: &AppConfig, id: &str, script: &str) -> m_agi::config::ProviderProfile {
    let mut stub = cfg.provider("hermes").expect("hermes preset").clone();
    stub.id = id.to_string();
    stub.label = id.to_string();
    stub.category = ProviderCategory::SubscriptionCli;
    stub.cli_binary = Some("/bin/sh".to_string());
    stub.cli_protocol = Some(CliProtocol::PlainCli);
    stub.cli_args = vec!["-c".to_string(), script.to_string()];
    stub.model = format!("{id}-model");
    stub.available_models = vec![stub.model.clone()];
    stub
}

#[tokio::test]
async fn swarm_slash_plans_with_executor_roles_waits_approval_and_runs_workers() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
    }

    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_swarm_slash_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = Cleanup(ws.clone());

    let mut cfg = AppConfig::default_with_presets();
    cfg.language = m_agi::i18n::DEFAULT_LANG_ID.into();
    let orch_script = concat!(
        "cat >/dev/null; ",
        r#"printf '%s\n' '{"summary":"Add feature X","slices":[{"id":"s1","role":"scout","title":"Inspect files","files":["src/lib.rs"],"depends_on":[],"brief":"Inspect lib.rs"},{"id":"s2","role":"developer","title":"Edit code","files":["src/app.rs"],"depends_on":["s1"],"brief":"Update app.rs"}]}'"#,
    );
    cfg.providers
        .push(make_sh_stub_profile(&cfg, "orch-stub", orch_script));
    cfg.providers.push(make_sh_stub_profile(
        &cfg,
        "scout-stub",
        "cat >/dev/null; printf 'SCOUT_FACTS_OK\\n'",
    ));
    cfg.providers.push(make_sh_stub_profile(
        &cfg,
        "dev-stub",
        "cat >/dev/null; printf 'DEV_PATCH_OK\\n'",
    ));
    cfg.providers.push(make_sh_stub_profile(
        &cfg,
        "head-stub",
        "cat >/dev/null; printf 'FINAL_SWARM_SYNTHESIS_OK\\n'",
    ));
    cfg.set_role_spec(OrchestrationRole::Head, "head-stub");
    cfg.set_role_spec(OrchestrationRole::Orchestrator, "orch-stub");
    cfg.set_role_spec(OrchestrationRole::Scout, "scout-stub");
    cfg.set_role_spec(OrchestrationRole::Developer, "dev-stub");

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-swarm-slash", build_knowledge_prefix(&ws));
    let (bg_tx, mut bg_rx) = mpsc::channel::<RuntimeBgEvent>(64);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    ui.input_buffer = "/swarm build feature X".into();
    ui.set_input_cursor(ui.input_buffer.len());
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));

    for _ in 0..32 {
        let ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
            .await
            .expect("timed out waiting for swarm plan")
            .expect("bg channel closed during planning");
        {
            let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
            handle_bg_event(&mut ui, &mem, &mut ctx, &mut rt, ev);
        }
        if ui.pending_swarm_plan.is_some() {
            break;
        }
    }

    assert!(
        ui.pending_swarm_plan.is_some(),
        "expected pending swarm plan"
    );
    assert!(!ui.streaming);
    assert!(!ui.swarm_running);

    let swarm_entry = ui
        .chat_log
        .iter()
        .rev()
        .find(|(tag, _, _)| tag == "SWARM")
        .map(|(_, body, _)| body.as_str())
        .expect("latest SWARM chat entry");
    for needle in [
        "EXECUTOR: [SCOUT]",
        "EXECUTOR: [DEVELOPER]",
        "EXECUTOR: [HEAD]",
    ] {
        assert!(
            swarm_entry.contains(needle),
            "missing {needle:?} in SWARM entry:\n{swarm_entry}"
        );
    }

    let snap = {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
        render_snapshot(&ui, 124, 32).expect("render swarm plan snapshot")
    };
    assert!(
        snap.contains("SWARM PLAN"),
        "missing SWARM PLAN in:\n{snap}"
    );
    assert!(
        snap.contains("Approve & Run"),
        "missing Approve & Run in:\n{snap}"
    );
    assert!(
        !snap.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)),
        "unexpected Cyrillic characters in EN snapshot:\n{snap}"
    );

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
    ));
    assert!(ui.pending_swarm_plan.is_none());
    assert!(ui.swarm_running);

    for _ in 0..64 {
        let ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
            .await
            .expect("timed out waiting for swarm completion")
            .expect("bg channel closed during execution");
        handle_bg_event(&mut ui, &mem, &mut ctx, &mut rt, ev);
        if !ui.swarm_running {
            break;
        }
    }

    assert!(!ui.swarm_running);
    assert!(
        ui.status_msg.contains("SWARM COMPLETE (2/2 ok)"),
        "unexpected status_msg: {}",
        ui.status_msg
    );
    assert!(
        ui.chat_log
            .iter()
            .any(|(tag, body, _)| tag == "SWARM" && body.contains("FINAL_SWARM_SYNTHESIS_OK")),
        "missing FINAL_SWARM_SYNTHESIS_OK in chat_log: {:?}",
        ui.chat_log
    );
}

#[tokio::test]
async fn spawn_worker_tool_executes_role_and_triggers_auto_tool_continuation() {
    use m_agi::tui::theme::NEON_GREEN;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use m_agi::StreamEvent;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
    }

    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_spawn_worker_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = Cleanup(ws.clone());

    let mut cfg = AppConfig::default_with_presets();
    cfg.language = m_agi::i18n::DEFAULT_LANG_ID.into();
    cfg.providers.push(make_sh_stub_profile(
        &cfg,
        "scout-stub",
        "cat >/dev/null; printf 'WORKER_SCOUT_DIGEST_99\\n'",
    ));
    cfg.set_role_spec(OrchestrationRole::Scout, "scout-stub");
    cfg.active_provider = "openai".into();
    if let Some(oai) = cfg.providers.iter_mut().find(|p| p.id == "openai") {
        oai.base_url = Some("http://127.0.0.1:1/v1".into());
    }

    let bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-spawn-worker", build_knowledge_prefix(&ws));
    let (bg_tx, mut bg_rx) = mpsc::channel::<RuntimeBgEvent>(64);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 11,
        chat_abort: None,
        accum: TurnAccum {
            chat_log_idx: Some(0),
            ..Default::default()
        },
    };
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
    ui.chat_log
        .push(("openai".into(), String::new(), NEON_GREEN));
    ui.streaming = true;

    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            11,
            StreamEvent::ToolCall(CanonicalToolCall {
                canonical_id: "w1".into(),
                vendor_id: Some("vw1".into()),
                name: "spawn_worker".into(),
                arguments_json: r#"{"role":"scout","title":"Find main","brief":"Locate main.rs"}"#
                    .into(),
            }),
        ),
    );
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(11, StreamEvent::Done),
    );

    assert!(ui.streaming);
    assert!(rt.accum.stream_done_waiting_tools);

    let mut saw_tool_finished = false;
    for _ in 0..64 {
        let ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
            .await
            .expect("timed out waiting for spawn_worker ToolFinished")
            .expect("bg channel closed");
        match ev {
            RuntimeBgEvent::ToolFinished {
                ref name,
                ref result,
                ..
            } => {
                assert_eq!(name, "spawn_worker");
                assert!(
                    result
                        .as_ref()
                        .is_ok_and(|o| o.contains("WORKER_SCOUT_DIGEST_99")),
                    "unexpected ToolFinished result: {result:?}"
                );
                handle_bg_event(&mut ui, &mem, &mut ctx, &mut rt, ev);
                saw_tool_finished = true;
                break;
            }
            RuntimeBgEvent::Swarm(_) => {
                handle_bg_event(&mut ui, &mem, &mut ctx, &mut rt, ev);
            }
            _ => {}
        }
    }
    assert!(saw_tool_finished, "did not observe ToolFinished event");
    assert_eq!(rt.accum.auto_tool_rounds, 1);

    if let Some(ab) = rt.chat_abort.take() {
        ab.abort();
    }
}

#[test]
fn swarm_plan_can_be_cancelled_with_esc() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
    }

    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_swarm_cancel_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = Cleanup(ws.clone());

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-swarm-cancel", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let mut cfg = AppConfig::default_with_presets();
    cfg.language = m_agi::i18n::DEFAULT_LANG_ID.into();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let plan = m_agi::swarm::parse_swarm_plan(
        "Cancel test",
        r#"{"summary":"Cancel me","slices":[{"id":"s1","role":"scout","title":"Scan","files":["src/lib.rs"],"depends_on":[],"brief":"Scan lib.rs"}]}"#,
    )
    .expect("parse swarm plan");
    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::Swarm(m_agi::swarm::SwarmEvent::PlanReady(plan)),
    );
    assert!(ui.pending_swarm_plan.is_some());

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
    ));
    assert!(ui.pending_swarm_plan.is_none());
    assert_eq!(ui.status_msg, "SWARM PLAN CANCELLED");
}

#[tokio::test]
async fn native_cli_session_resumes_with_delta_prompt_and_resets_on_model_switch() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
    }

    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_native_cli_resume_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = Cleanup(ws.clone());

    let log_file = ws.join("cli_calls.log");
    let mock_claude = ws.join("mock_claude.sh");
    let script = format!(
        "#!/bin/sh\n\
         STDIN_BODY=$(cat)\n\
         printf 'ARGS:%s\\nSTDIN:%s\\n---END---\\n' \"$*\" \"$STDIN_BODY\" >> \"{}\"\n\
         printf '{{\"type\":\"system\",\"session_id\":\"sess-live-777\"}}\\n'\n\
         printf '{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"NATIVE_OK\"}}]}}}}\\n'\n\
         printf '{{\"type\":\"result\",\"session_id\":\"sess-live-777\",\"result\":\"NATIVE_OK\"}}\\n'\n",
        log_file.display()
    );
    fs::write(&mock_claude, script).expect("write mock_claude.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&mock_claude).expect("meta").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&mock_claude, perms).expect("chmod");
    }

    let mut cfg = AppConfig::default_with_presets();
    cfg.language = m_agi::i18n::DEFAULT_LANG_ID.into();
    let mut stub = cfg.provider("claude").expect("claude preset").clone();
    stub.id = "claude-native-stub".into();
    stub.label = "claude-native-stub".into();
    stub.category = ProviderCategory::SubscriptionCli;
    stub.cli_protocol = Some(CliProtocol::ClaudeStreamJson);
    stub.cli_binary = Some(mock_claude.to_string_lossy().into_owned());
    stub.cli_args = vec!["-p".into(), "--output-format".into(), "stream-json".into()];
    stub.model = "claude-native-stub-model".into();
    stub.available_models = vec![stub.model.clone()];
    cfg.providers.push(stub);
    cfg.active_provider = "claude-native-stub".into();

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-native-resume", build_knowledge_prefix(&ws));
    let (bg_tx, mut bg_rx) = mpsc::channel::<RuntimeBgEvent>(64);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let submit_text = |text: &str,
                       ui: &mut UiModel,
                       bridge: &mut LoadoutBridge,
                       mem: &Arc<MemoryStore>,
                       ctx: &mut ContextEngine,
                       rt: &mut RuntimeState| {
        for ch in text.chars() {
            assert!(!handle_key_event(
                ui,
                bridge,
                mem,
                ctx,
                rt,
                KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            ));
        }
        assert!(!handle_key_event(
            ui,
            bridge,
            mem,
            ctx,
            rt,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        ));
    };

    submit_text(
        "FIRST_UNIQUE_PROMPT_111",
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
    );
    assert!(ui.streaming, "turn 1 should start streaming");
    for _ in 0..64 {
        let ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
            .await
            .expect("timed out waiting for turn 1 completion")
            .expect("bg channel closed on turn 1");
        handle_bg_event(&mut ui, &mem, &mut ctx, &mut rt, ev);
        if !ui.streaming {
            break;
        }
    }
    assert!(!ui.streaming, "turn 1 should finish streaming");
    assert!(
        ctx.native_cli_session
            .as_ref()
            .is_some_and(|(_, sid)| sid == "sess-live-777"),
        "expected native_cli_session sess-live-777, got: {:?}",
        ctx.native_cli_session
    );

    submit_text(
        "SECOND_DELTA_PROMPT_222",
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
    );
    assert!(ui.streaming, "turn 2 should start streaming");
    for _ in 0..64 {
        let ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
            .await
            .expect("timed out waiting for turn 2 completion")
            .expect("bg channel closed on turn 2");
        handle_bg_event(&mut ui, &mem, &mut ctx, &mut rt, ev);
        if !ui.streaming {
            break;
        }
    }
    assert!(!ui.streaming, "turn 2 should finish streaming");

    let log_raw = fs::read_to_string(&log_file).expect("read cli_calls.log");
    let calls: Vec<&str> = log_raw
        .split("---END---")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    assert_eq!(calls.len(), 2, "expected 2 CLI calls, got:\n{log_raw}");
    assert!(
        !calls[0].contains("--resume"),
        "call 1 must not pass --resume:\n{}",
        calls[0]
    );
    assert!(
        calls[1].contains("--resume sess-live-777"),
        "call 2 must pass --resume sess-live-777:\n{}",
        calls[1]
    );
    assert!(
        calls[1].contains("SECOND_DELTA_PROMPT_222"),
        "call 2 must contain delta prompt:\n{}",
        calls[1]
    );
    assert!(
        !calls[1].contains("FIRST_UNIQUE_PROMPT_111"),
        "call 2 must not resend turn 1 prompt:\n{}",
        calls[1]
    );

    submit_text(
        "/model openai",
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
    );
    assert!(
        ctx.native_cli_session.is_none(),
        "switching model must clear native_cli_session, got: {:?}",
        ctx.native_cli_session
    );
}

#[tokio::test]
async fn manual_compact_runs_llm_compaction_via_scout_and_clears_native_session() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
    }

    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_manual_compact_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = Cleanup(ws.clone());

    let mut cfg = AppConfig::default_with_presets();
    cfg.language = m_agi::i18n::DEFAULT_LANG_ID.into();
    cfg.providers.push(make_sh_stub_profile(
        &cfg,
        "scout-compact-stub",
        "cat >/dev/null; printf '## Goal & Constraints\\nРешили использовать SQLite\\n'",
    ));
    cfg.set_role_spec(OrchestrationRole::Scout, "scout-compact-stub");

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-manual-compact", build_knowledge_prefix(&ws));
    ctx.verbatim_tail_tokens = 25;
    ctx.push_turn(
        MessageRole::User,
        "Initial architectural goal for persistence and storage subsystem",
        None,
    );
    ctx.push_turn(
        MessageRole::Assistant,
        "Evaluated options and benchmarked embedded SQLite WAL mode throughput",
        None,
    );
    ctx.push_turn(
        MessageRole::User,
        "Proceed with SQLite FTS5 indexing for masked observation recall",
        None,
    );
    ctx.push_turn(
        MessageRole::Assistant,
        "Implemented MemoryStore schema migrations and prepared FTS5 triggers",
        None,
    );
    ctx.push_turn(
        MessageRole::User,
        "Now compact earlier discussion while preserving the final tail request",
        None,
    );

    let (bg_tx, mut bg_rx) = mpsc::channel::<RuntimeBgEvent>(64);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
    let active_prof = ui.effective_chat_provider().expect("active provider");
    ctx.record_native_session(&active_prof, "old-sess-99");
    assert!(ctx.native_cli_session.is_some());

    for ch in "/compact".chars() {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
        ));
    }
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    ));
    assert!(ui.streaming, "/compact should start async LLM compaction");

    for _ in 0..32 {
        let ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
            .await
            .expect("timed out waiting for CompactionFinished")
            .expect("bg channel closed during compaction");
        handle_bg_event(&mut ui, &mem, &mut ctx, &mut rt, ev);
        if !ui.streaming {
            break;
        }
    }
    assert!(!ui.streaming, "compaction should finish streaming");
    assert!(
        ctx.anchored
            .llm_summary
            .contains("Решили использовать SQLite"),
        "expected LLM summary in anchored.llm_summary, got: {:?}",
        ctx.anchored.llm_summary
    );
    assert!(
        ctx.native_cli_session.is_none(),
        "expected native_cli_session cleared after compaction, got: {:?}",
        ctx.native_cli_session
    );
    assert!(
        ui.chat_log
            .iter()
            .any(|(tag, body, _)| tag == "CTX" && body.contains("Compacted")),
        "expected CTX Compacted entry in chat_log: {:?}",
        ui.chat_log
    );
}

#[tokio::test]
async fn recall_memory_tool_fetches_masked_observation_by_id_and_fts_query() {
    use m_agi::tui::theme::NEON_GREEN;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use m_agi::StreamEvent;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
    }

    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_recall_tool_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = Cleanup(ws.clone());

    let bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let rid = mem
        .store_observation(
            "sess-rec",
            "tool:search_text",
            "UNIQUE_ARCHIVED_FACT_7741 in crates/m-agi/src/context.rs",
        )
        .expect("store");
    let mut ctx = ContextEngine::new("sess-rec", build_knowledge_prefix(&ws));

    let mut cfg = AppConfig::default_with_presets();
    cfg.language = m_agi::i18n::DEFAULT_LANG_ID.into();
    cfg.active_provider = "openai".into();
    let providers = m_agi::provider::discover_providers(&cfg);

    let (bg_tx, mut bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 9,
        chat_abort: None,
        accum: TurnAccum {
            chat_log_idx: Some(0),
            ..Default::default()
        },
    };
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
    ui.chat_log
        .push(("openai".into(), String::new(), NEON_GREEN));
    ui.streaming = true;

    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            9,
            StreamEvent::ToolCall(CanonicalToolCall {
                canonical_id: "r1".into(),
                vendor_id: Some("vr1".into()),
                name: "recall_memory".into(),
                arguments_json: format!(r#"{{"recall_id":{rid}}}"#),
            }),
        ),
    );
    let ev1 = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
        .await
        .expect("timed out waiting for recall_id ToolFinished")
        .expect("bg channel closed");
    match ev1 {
        RuntimeBgEvent::ToolFinished {
            name,
            result: Ok(out),
            ..
        } => {
            assert_eq!(name, "recall_memory");
            assert!(
                out.contains("UNIQUE_ARCHIVED_FACT_7741"),
                "expected archived fact in recall_id output: {out}"
            );
        }
        _ => panic!("expected Ok ToolFinished for recall_id"),
    }

    handle_bg_event(
        &mut ui,
        &mem,
        &mut ctx,
        &mut rt,
        RuntimeBgEvent::ChatStream(
            9,
            StreamEvent::ToolCall(CanonicalToolCall {
                canonical_id: "r2".into(),
                vendor_id: Some("vr2".into()),
                name: "recall_memory".into(),
                arguments_json: r#"{"query":"UNIQUE_ARCHIVED_FACT_7741","limit":3}"#.into(),
            }),
        ),
    );
    let ev2 = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
        .await
        .expect("timed out waiting for query ToolFinished")
        .expect("bg channel closed");
    match ev2 {
        RuntimeBgEvent::ToolFinished {
            name,
            result: Ok(out2),
            ..
        } => {
            assert_eq!(name, "recall_memory");
            assert!(
                out2.contains("UNIQUE_ARCHIVED_FACT_7741"),
                "expected archived fact in query output: {out2}"
            );
        }
        _ => panic!("expected Ok ToolFinished for query"),
    }
}

#[test]
fn catalog_tab_renders_star_ranked_categories_filters_search_and_adds_acp() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::skill_hub::CatalogCategory;
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::state::SettingsTab;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    struct Cleanup {
        ws: std::path::PathBuf,
        prev_cfg: Option<std::ffi::OsString>,
        prev_cache: Option<std::ffi::OsString>,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            match &self.prev_cfg {
                Some(v) => std::env::set_var("M_AGI_CONFIG", v),
                None => std::env::remove_var("M_AGI_CONFIG"),
            }
            match &self.prev_cache {
                Some(v) => std::env::set_var("M_AGI_CACHE_DIR", v),
                None => std::env::remove_var("M_AGI_CACHE_DIR"),
            }
            let _ = fs::remove_dir_all(&self.ws);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_catalog_tab_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = Cleanup {
        ws: ws.clone(),
        prev_cfg: std::env::var_os("M_AGI_CONFIG"),
        prev_cache: std::env::var_os("M_AGI_CACHE_DIR"),
    };
    std::env::set_var("M_AGI_CONFIG", ws.join("providers.toml"));
    std::env::set_var("M_AGI_CACHE_DIR", ws.join("cache"));

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-catalog", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws,
        kit_root: kit_root.clone(),
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let mut cfg = AppConfig::default_with_presets();
    cfg.language = m_agi::i18n::DEFAULT_LANG_ID.into();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
    ui.catalog = m_agi::skill_hub::load_catalog_cached(&kit_root);

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    for ch in "/catalog".chars() {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(ch)),
        ));
    }
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert_eq!(ui.screen, ActiveScreen::Settings);
    assert_eq!(ui.settings_tab, SettingsTab::Catalog);

    let snap = render_snapshot(&ui, 124, 32).expect("render 6:CATALOG");
    for needle in ["6:CATALOG", "SKILLS", "MCP", "ACP"] {
        assert!(
            snap.contains(needle),
            "missing {needle:?} in catalog snapshot:\n{snap}"
        );
    }
    assert!(
        !snap.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)),
        "unexpected Cyrillic in catalog EN snapshot:\n{snap}"
    );

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Down),
    ));
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert_eq!(ui.catalog_drilled, Some(CatalogCategory::Mcp));

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('/')),
    ));
    for ch in "postgres".chars() {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(ch)),
        ));
    }
    assert_eq!(ui.catalog_search.as_deref(), Some("postgres"));
    let filtered = ui.catalog.items_for(CatalogCategory::Mcp, "postgres");
    assert!(
        !filtered.is_empty(),
        "expected non-empty MCP postgres matches"
    );
    for item in &filtered {
        let hay = format!(
            "{} {} {} {} {}",
            item.id,
            item.name,
            item.summary,
            item.tags.join(" "),
            item.install_hint
        )
        .to_lowercase();
        assert!(
            hay.contains("postgres"),
            "unexpected non-postgres item in filtered results: {:?}",
            item.name
        );
    }

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Esc),
    ));
    assert!(ui.catalog_search.is_none());
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Esc),
    ));
    assert!(ui.catalog_drilled.is_none());

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Down),
    ));
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert_eq!(ui.catalog_drilled, Some(CatalogCategory::Acp));

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert!(
        ui.status_msg.contains("ACP AGENT ADDED TO 4:MODELS"),
        "expected ACP added status, got: {:?}",
        ui.status_msg
    );
}

#[tokio::test]
async fn skill_builder_creates_custom_skill_in_new_folder_and_exports_on_apply() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::state::SkillBuilderStage;
    use m_agi::tui::{handle_bg_event, RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
    }

    struct Cleanup {
        ws: std::path::PathBuf,
        user_skills_dir: std::path::PathBuf,
    }
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.ws);
            let _ = fs::remove_dir_all(&self.user_skills_dir);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let pid = std::process::id();
    let ws = std::env::temp_dir().join(format!("m_agi_skill_builder_ws_{pid}"));
    let user_skills_dir = std::env::temp_dir().join(format!("m_agi_skill_builder_user_{pid}"));
    let _ = fs::remove_dir_all(&ws);
    let _ = fs::remove_dir_all(&user_skills_dir);
    fs::create_dir_all(&ws).expect("mkdir ws");
    fs::create_dir_all(&user_skills_dir).expect("mkdir user_skills_dir");
    let _cleanup = Cleanup {
        ws: ws.clone(),
        user_skills_dir: user_skills_dir.clone(),
    };

    let mut cfg = AppConfig::default_with_presets();
    cfg.language = m_agi::i18n::DEFAULT_LANG_ID.into();
    let stub_script = concat!(
        "cat >/dev/null; ",
        r##"printf '%s\n' '{"name":"pg-lock-guard","description":"Prevent table locks in Postgres migrations.","group":"DB","plan":["Require CONCURRENTLY on indexes","Check lock_timeout"],"body":"# pg-lock-guard\n\nAlways create indexes CONCURRENTLY and set lock_timeout."}'"##,
    );
    cfg.providers
        .push(make_sh_stub_profile(&cfg, "skill-gen-stub", stub_script));
    cfg.active_provider = "skill-gen-stub".into();

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-skill-builder", build_knowledge_prefix(&ws));
    let (bg_tx, mut bg_rx) = mpsc::channel::<RuntimeBgEvent>(32);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    for ch in "/new-skill guard postgres migrations".chars() {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(ch)),
        ));
    }
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert!(ui.skill_builder.is_some());

    for _ in 0..16 {
        let ev = tokio::time::timeout(Duration::from_secs(5), bg_rx.recv())
            .await
            .expect("timed out waiting for SkillDraftReady")
            .expect("bg channel closed");
        handle_bg_event(&mut ui, &mem, &mut ctx, &mut rt, ev);
        if matches!(
            ui.skill_builder.as_ref().map(|sb| &sb.stage),
            Some(SkillBuilderStage::Review { .. })
        ) {
            break;
        }
    }
    assert!(
        matches!(
            ui.skill_builder.as_ref().map(|sb| &sb.stage),
            Some(SkillBuilderStage::Review { .. })
        ),
        "expected SkillBuilderStage::Review, got: {:?}",
        ui.skill_builder
    );

    {
        let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);
        let snap = render_snapshot(&ui, 124, 32).expect("render skill builder review");
        for needle in [
            "NEW SKILL // REVIEW & CONFIRM",
            "pg-lock-guard",
            "VET: PASS",
            "DB",
            "Require CONCURRENTLY on indexes",
        ] {
            assert!(
                snap.contains(needle),
                "missing {needle:?} in skill builder snapshot:\n{snap}"
            );
        }
        assert!(
            !snap.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)),
            "unexpected Cyrillic in skill builder EN snapshot:\n{snap}"
        );
    }

    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('g')),
    ));
    for _ in 0..2 {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            key(KeyCode::Backspace),
        ));
    }
    for ch in "POSTGRES".chars() {
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char(ch)),
        ));
    }
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Enter),
    ));
    assert!(
        matches!(
            ui.skill_builder.as_ref().map(|sb| &sb.stage),
            Some(SkillBuilderStage::Review { draft, editing_group: false, .. }) if draft.group == "POSTGRES"
        ),
        "expected group changed to POSTGRES, got: {:?}",
        ui.skill_builder
    );

    {
        let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        struct UserSkillsEnvGuard(Option<std::ffi::OsString>);
        impl Drop for UserSkillsEnvGuard {
            fn drop(&mut self) {
                match &self.0 {
                    Some(v) => std::env::set_var("M_AGI_USER_SKILLS_DIR", v),
                    None => std::env::remove_var("M_AGI_USER_SKILLS_DIR"),
                }
            }
        }
        let _user_skills_guard = UserSkillsEnvGuard(std::env::var_os("M_AGI_USER_SKILLS_DIR"));
        std::env::set_var("M_AGI_USER_SKILLS_DIR", &user_skills_dir);

        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            key(KeyCode::Enter),
        ));
        assert!(
            ui.skill_builder.is_none(),
            "expected skill_builder closed after Enter, got: {:?}",
            ui.skill_builder
        );
        assert!(
            user_skills_dir
                .join("POSTGRES/pg-lock-guard/SKILL.md")
                .is_file(),
            "expected saved SKILL.md in user_skills_dir/POSTGRES/pg-lock-guard/SKILL.md"
        );
        assert!(
            ui.bridge_state.core_groups.iter().any(|g| {
                g.id == "POSTGRES" && g.skills.iter().any(|s| s.name == "pg-lock-guard")
            }),
            "expected POSTGRES/pg-lock-guard in ui.bridge_state.core_groups"
        );

        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            key(KeyCode::F(3)),
        ));
        assert!(!handle_key_event(
            &mut ui,
            &mut bridge,
            &mem,
            &mut ctx,
            &mut rt,
            key(KeyCode::Char('a')),
        ));
        assert!(
            ws.join(".agents/skills/pg-lock-guard/SKILL.md").is_file(),
            "expected exported SKILL.md at ws/.agents/skills/pg-lock-guard/SKILL.md"
        );
    }
}

#[test]
fn workflow_install_prompt_installs_on_y_and_skips_on_n() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use m_agi::tui::controller::handle_key_event;
    use m_agi::tui::{RuntimeBgEvent, RuntimeState, TurnAccum};
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    let _lang_guard = m_agi::i18n::TEST_LANG_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    m_agi::i18n::set_active_lang(m_agi::i18n::DEFAULT_LANG_ID);

    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    let kit_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root");
    let ws = std::env::temp_dir().join(format!("m_agi_wf_install_prompt_{}", std::process::id()));
    let _ = fs::remove_dir_all(&ws);
    fs::create_dir_all(&ws).expect("mkdir ws");
    let _cleanup = Cleanup(ws.clone());

    let mut bridge = LoadoutBridge::new(kit_root.clone(), ws.clone());
    let state = bridge.fetch_state(None, None).expect("fetch state");
    let mem = Arc::new(MemoryStore::open_for_workspace(&ws).expect("open mem"));
    let mut ctx = ContextEngine::new("sess-wf-prompt", build_knowledge_prefix(&ws));
    let (bg_tx, _bg_rx) = mpsc::channel::<RuntimeBgEvent>(16);
    let mut rt = RuntimeState {
        bg_tx,
        workspace: ws.clone(),
        kit_root,
        evolve_cancel: Arc::new(AtomicBool::new(false)),
        turn_seq: 0,
        chat_abort: None,
        accum: TurnAccum::default(),
    };
    let mut cfg = AppConfig::default_with_presets();
    cfg.language = m_agi::i18n::DEFAULT_LANG_ID.into();
    let providers = m_agi::provider::discover_providers(&cfg);
    let mut ui = UiModel::new(ActiveScreen::Chat, cfg, providers, state);
    ui.workflow_install_prompt = Some(true);

    let snap = render_snapshot(&ui, 120, 30).expect("render workflow install modal");
    for needle in ["WORKFLOW NOT INSTALLED", "[ yes (y) ]", "[ no (n) ]"] {
        assert!(
            snap.contains(needle),
            "missing {needle:?} in workflow install modal:\n{snap}"
        );
    }
    assert!(
        !snap.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)),
        "unexpected Cyrillic in workflow install modal EN snapshot:\n{snap}"
    );

    let key = |code: KeyCode| KeyEvent::new(code, KeyModifiers::NONE);
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('n')),
    ));
    assert!(ui.workflow_install_prompt.is_none());
    assert!(
        ui.status_msg.contains("SKIPPED"),
        "expected SKIPPED in status_msg, got: {:?}",
        ui.status_msg
    );
    assert!(!ws.join(".agent-workflow/kit.json").is_file());

    ui.workflow_install_prompt = Some(true);
    assert!(!handle_key_event(
        &mut ui,
        &mut bridge,
        &mem,
        &mut ctx,
        &mut rt,
        key(KeyCode::Char('y')),
    ));
    assert!(ui.workflow_install_prompt.is_none());
    assert!(ui.apply_modal.is_some());
    assert!(ws.join(".agent-workflow/kit.json").is_file());
}

# Code map — built against aa5df2bb5057852d67a8a3b4b70a0fa6247338ad

## Module boundaries
- `crates/m-agi/` — native Rust Knowledge-First model aggregator, 3-tier SQLite FTS5 context compressor, parallel 3-node MAGI Council, and 60 FPS `ratatui` TUI (`Cargo.toml:1`)
- `bin/` — executable POSIX shell launcher (`bin/m-agi:1`) dispatching via `exec` to native Rust `target/release/m-agi` (auto-builds with `cargo` if missing); `install.sh` bootstraps dependencies and symlink
- `shared/` — canonical policies, 38 core skills (`skills_folder/`), profiles, templates and shared scripts (`scripts/`)
- `packs/` — opt-in domain packs (`ml/`, `golang/`, `office/`) with profiles, routing and skills
- `adapters/` — 6 host adapters (`codex/`, `claude_code/`, `cursor/`, `glm/`, `antigravity/`, `opencode/`)
- `scripts/` — kit generator (`sync_kit.py`), validator (`validate_kit.py`) and canonical security/anti-cheat scripts (`scripts/security/`)
- `docs/` — architecture, install, scenarios and walkthrough docs (`HOW_IT_WORKS.md`, `SCENARIOS.md`, `EXAMPLE_RUN.md`, `INSTALL.md`)
- `kit/` — portable target-project installer (`install.py`) and loadout JSON bridge (`loadout.py`)
- `evals/` — skill trigger/structure evaluations (`run.py`) and code-map freshness check (`check_code_map.py`)
- `tests/` — Python unittest suite for kit generation, validation, installer, OpenCode and security scripts

## Rust M-AGI runtime (`crates/m-agi`)
- `crates/m-agi/src/main.rs:1` — CLI parser (`chat`, `settings`, `models`, `map`, `update`, `forge`, `magi`, `providers`, `--apply`, `--list-presets`, `--snapshot`), pre-launch auto-update and async runtime entry — launched by `bin/m-agi:1`
- `crates/m-agi/src/code_index.rs:1` — Cursor-style incremental Merkle-tree file/symbol indexer (14 languages + SQLite FTS5), project structure analyzer (`New`/`Existing` proposals) and `.project-context/code-map.md` generator
- `crates/m-agi/src/skill_hub.rs:1` — star-ranked Skills/MCP/ACP catalog cache (`catalog/registry.json`), `vet_skill.py` install gate, personal skills library (`~/.config/m-agi/skills/`) and LLM Skill Builder draft generator
- `crates/m-agi/src/updater.rs:1` — pre-launch and on-demand `git fetch`/`pull --ff-only` + `cargo build --release` self-updater with stale-safe lockfile and atomic re-exec
- `crates/m-agi/src/lib.rs:1` — canonical IR (`IrTurn`, `MessageRole`, `CanonicalToolCall`), `ProviderCategory`, `StreamEvent`, `MagiNodeRole`, `NodeDecision` and `CouncilEvent`
- `crates/m-agi/src/config.rs:42` — `AppConfig`: 16 presets across Subscription CLIs, API keys and Local endpoints + `providers.toml` persistence without secret leakage
- `crates/m-agi/src/i18n.rs:1` — global `en`/`ru` UI language switch (`tr(en, ru)`, `M_AGI_LANG`, `UiLang`)
- `crates/m-agi/src/loadout_bridge.rs:95` — `LoadoutBridge`: JSON bridge to `kit/loadout.py`, nearest-preset `cycle_context_value`, `set_context_value`, `export_worker_routing()` (`.agent-workflow/routing.json` + `LOADOUT.md`) and `risk_threshold()`
- `crates/m-agi/src/memory.rs:85` — `MemoryStore`: `rusqlite` FTS5 recall index (`WAL` + `busy_timeout`), `redact_secrets()` and `escape_fts5_query()`
- `crates/m-agi/src/knowledge.rs:45` — `build_knowledge_prefix()`: deterministic cache-stable Tier-2 KV knowledge prefix from `.agent-workflow/`, `.project-context/` and active skills
- `crates/m-agi/src/context.rs:60` — `ContextEngine`: Tier-1 Zero-LLM Observation Masking (with `recall_memory` pointers), Tier-3 5-slot + iterative LLM compaction (`summarize_compaction_with_llm`), tool-pair boundary guard (`safe_tail_start`), native CLI session tracking, `call_<id8>` bi-map and cross-model `thinking`/`signature` sanitization
- `crates/m-agi/src/provider/mod.rs:15` — `discover_providers()` and `stream_completion()` unified dispatch across CLI subscriptions, ACP `stdio` and HTTP/SSE
- `crates/m-agi/src/provider/catalog.rs:1` — live async model catalog discovery (`/models` HTTP APIs, `agy`/`opencode`/`hermes` CLI probes, `models.dev` + `openrouter` vendor registries, Triton v2 index and `models_cache.json`)
- `crates/m-agi/src/provider/cli_sub.rs:20` — `stream_cli()` / `stream_cli_with_session()`: `claude` `stream-json`, `codex --json`, `agy` and `zcode` subprocess driver with native CLI session continuation (`--conversation`/`--resume`/`exec resume`, delta-only turns, `kill_on_drop`, `M_AGI_SUBPROCESS=1`)
- `crates/m-agi/src/provider/acp.rs:25` — `stream_acp()`: Agent Client Protocol JSON-RPC 2.0 `stdio` driver (`opencode acp`, `hermes`, `gemini --acp`)
- `crates/m-agi/src/provider/http_api.rs:30` — `stream_http()`: OpenAI/OpenRouter/vLLM/Ollama/Triton, Anthropic Messages (`cache_control`) and Gemini SSE drivers (`Policy::none()` redirect guard)
- `crates/m-agi/src/tools.rs:25` — `ToolExecutor`: workspace-bounded `read_file`/`write_file`/`edit_file`/`.gitignore`-aware `search_text`/`run_shell` tools and `verify_diff.py` gate
- `crates/m-agi/src/media.rs:1` — image attachment validation, clipboard read/write (`wl-paste`/`xclip`/`OSC 52`), Drag&Drop URI parsing, and base64 encoding
- `crates/m-agi/src/council.rs:50` — `score_task_risk()` (5-factor `0-100%` scorer), `strip_evolved_context()` sterile judge filter, `is_strict_unanimous_accept()` and `run_council()` parallel 3-node orchestrator
- `crates/m-agi/src/swarm.rs:1` — built-in Swarm Orchestration Engine (`ORCHESTRATOR` JSON plan + wave file-conflict scheduler, role-gated `SCOUT`/`DEVELOPER`/`CHECKER`/`REVIEWER` worker execution, `HEAD` synthesis and `/swarm` approval flow)
- `crates/m-agi/src/evolve_gates.rs:1` — immutable constitutional path denylist, lesson/skill vetting (`vet_skill.py`), dirty-safe git sandbox (`verify_diff.py` + `secret_scan.py`) and conflict-checked atomic rollback
- `crates/m-agi/src/evolve.rs:1` — `run_evolution_loop()` recursive `GEN #1..#N` engine, sterile `3/3 ACCEPT` court, auto-promotion vs `PendingApproval` code patches, and generation switch/rollback/edit/delete lifecycle
- `crates/m-agi/src/tui/mod.rs:1` — `draw_ui()`, `render_snapshot()` (`TestBackend`), `TerminalGuard` panic/Drop restoration and 60 FPS `run_tui()` event loop
- `crates/m-agi/src/tui/controller/mod.rs:1` — modular TUI controller (`mod.rs`, `sessions.rs`, `chat.rs`, `settings.rs`, `models.rs`): keyboard/mouse/slash dispatch, multi-session persistence & relays, `CtxValueModal`, `PendingShellConfirm` and 3-level `MODELS` picker
- `crates/m-agi/src/tui/evolve_ctrl.rs:1` — `5:EVOLVE` master ON/OFF toggle, `/evolve` subcommands and generation switch/rollback/edit/fork/delete handlers
- `crates/m-agi/src/tui/evolve_view.rs:1` — `F5 5:EVOLVE` evolved-fix manager (`Accepted`/`Reversed`/`Awaiting` folders, green/red/gray 1–5 word rows, Why/Skills/Before→After card, `YES/NO` apply/reverse modals with `DONE` animation)
- `crates/m-agi/src/tui/forge_view.rs:1` — `F3 3:SETTINGS` (`1:CORE` groups/packs/rules/builds, `2:CTX` theme/limits/timeout, `3:SHORTCUTS` <=3-key recorder, `4:MODELS` via `models_view.rs` orchestration-role list + model picker, `5:MAP` Merkle file index & structure restructuring audit) and `F6 6:EXP.HARNESS` (`1:CORE`, `2:TARGET` `PATH` + `TARGET CLI`, `3:SHOW` summary & `APPLY TO PROJECT`)
- `crates/m-agi/src/tui/chat_view.rs:1` — `F1 1:CHAT` live transcript, multi-line input (`Shift+Enter`), configurable shortcuts, `[IMAGE_N]`/`[PASTE_N]` chips, `0/N steps` progress, spawned subagents (`❖`), `/` slash popup and telemetry bar
- `crates/m-agi/src/tui/shortcuts.rs:1` — `ChatAction` bindings, multi-stroke/chord matcher (`<= 3` keys), live `EDIT` key recorder and `providers.toml` persistence
- `crates/m-agi/src/tui/progress.rs:1` — live plan-step extractor (`0/N steps`), human-readable tool/skill action summarizer and subagent swarm tracker
- `crates/m-agi/src/tui/slash.rs:1` — live `/` slash-command (`/settings`, `/shortcuts`, `/harness`, `/model`, `/evolve`) autocomplete engine
- `crates/m-agi/src/tui/shell_exec.rs:1` — async `!<script>` chat shell execution, live stdout/stderr streaming, `!history` autocomplete and LLM context injection
- `crates/m-agi/src/tui/input_edit.rs:1` — blinking `│` caret, UTF-8/chip-aware cursor editing and `←/→` + `Alt/Ctrl+←/→` word/line navigation
- `crates/m-agi/src/tui/markdown.rs:1` — block and inline terminal Markdown layout renderer (headings, rules, lists, alerts, tables, fenced code blocks)
- `crates/m-agi/src/tui/guide_view.rs:1` — 7-chapter interactive Russian manual rendered in `F4 4:GUIDE` (covering `F1..F6`)
- `crates/m-agi/src/tui/theme.rs:1` — 8-preset dynamic terminal theme engine (`nerv`, `unit-01`, `unit-02`, `matrix`, `cyberpunk`, `tokyo-night`, `catppuccin`, `nord`) and live-preview `/themes` picker modal
- `crates/m-agi/src/tui/state.rs:100` — 6-screen `ActiveScreen` (`F1..F6`), `UiModel`, `ModelsNav`, shortcut recorder state and `render_chrome()` thick-bordered Evangelion HUD

## Policies, kit generator & installer
- `shared/WORKFLOW.md:1` — core session agreement — referenced by `AGENTS.md` and `scripts/validate_kit.py:500`
- `shared/SWARM.md:1` — head/worker swarm orchestration rules — narrowed per host by `scripts/sync_kit.py:30` and `kit/install.py:64`
- `shared/SKILL_ROUTING.md:1` — automatic skill selection policy (37 core skills incl. `m-agi`)
- `scripts/sync_kit.py:424` — `sync()`: regenerate 5 adapters under `adapters/`, `docs/INSTALL.md` and local Codex copies
- `scripts/validate_kit.py:492` — `main()`: kit structure, frontmatter, roles, packs, hooks, links and OpenCode checks — run by `.agent-workflow/checks.json:8`
- `scripts/update_catalog.py:1` — daily GitHub Actions aggregator building star-ranked `catalog/registry.json` from ACP, MCP and GitHub Skills registries
- `kit/install.py:278` — `plan()` and `apply()`: idempotent target-project installer with manifest hashing, domain packs and orphan pruning
- `kit/loadout.py:673` — `export_bridge_state()` and `main()`: JSON CLI bridge (`state`, `preview`, `apply`) for native Rust `m-agi`
- `adapters/opencode/run.py:184` — OpenCode launcher and 200k `--context-limit` v2 config generator
- `evals/run.py:123` — skill trigger, negative and structure eval runner (108 evals)
- `evals/check_code_map.py:78` — `.project-context/code-map.md` SHA and mapped path validator (`.py`, `.rs`, `.go`, `.md`, etc.)

## Shared & security scripts (`scripts/security`)
- `shared/scripts/run_checks.py:44` — fail-closed runner for `.agent-workflow/checks.json`
- `scripts/security/verify_diff.py:665` — deterministic anti-cheat diff scanner (test deletions, assertion drops, suppressions incl. `.rs` `#[allow(`, ML/Go artifacts and `\x00` binaries)
- `scripts/security/secret_scan.py:169` — diff secret scanner (`gitleaks` + regex fallback)
- `scripts/security/dependency_audit.py:146` — lockfile and Go vulnerability audit
- `scripts/security/vet_skill.py:202` — static security vetter for untrusted third-party skills
- `scripts/security/detect_stack.py:4` — project manifest stack probe (`pyproject.toml`, `Cargo.toml`, `go.mod`, `package.json`)
- `adapters/glm/hooks_folder/review_command.py:403` — ZCode `PreToolUse` command policy hook
- `adapters/antigravity/hooks_folder/precommit_guard.py:316` — Antigravity `PreToolUse` commit/secret gate hook

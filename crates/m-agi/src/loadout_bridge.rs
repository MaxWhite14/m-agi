//! Typed Rust bridge to `kit/loadout.py` state, preview, apply, and toggles.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

/// Full loadout catalog, active config, and budget state exported by `kit/loadout.py`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeState {
    pub target: String,
    pub adapters: Vec<String>,
    pub loadout: Loadout,
    pub working_context: String,
    pub budget: Budget,
    pub core_groups: Vec<CoreGroup>,
    pub packs: BTreeMap<String, PackEntry>,
    pub rule_defs: Vec<RuleDef>,
    pub context_defs: Vec<ContextDef>,
    pub presets: Vec<PresetEntry>,
}

/// Active `.agent-workflow/loadout.json` configuration schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Loadout {
    pub schema_version: u32,
    pub adapter: String,
    pub preset: String,
    pub packs: Vec<String>,
    pub disabled_skills: Vec<String>,
    pub rules: BTreeMap<String, bool>,
    pub context: BTreeMap<String, usize>,
    pub custom_skills: Vec<CustomSkill>,
    pub custom_rules: Vec<String>,
}

/// User-crafted custom skill stored inside `loadout.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomSkill {
    pub name: String,
    pub description: String,
    pub disable_model_invocation: bool,
    pub procedure: Vec<String>,
}

/// Startup token budget and context mana metrics computed by `kit/loadout.py`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Budget {
    pub enabled_core: usize,
    pub total_core: usize,
    pub enabled_pack_skills: usize,
    pub total_pack_skills: usize,
    pub custom_skills: usize,
    pub catalog_tokens: usize,
    pub policy_tokens: usize,
    pub working_context_tokens: usize,
    pub working_context_lines: usize,
    pub total_startup_tokens: usize,
    pub soft_ceiling: usize,
    pub fill_ratio: f64,
    pub status: String,
}

/// Categorized core skill module group.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoreGroup {
    pub id: String,
    pub title: String,
    pub description: String,
    pub skills: Vec<SkillEntry>,
}

/// Metadata and token estimates for a single skill parsed from `SKILL.md`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillEntry {
    pub name: String,
    pub branch: String,
    pub category: String,
    pub description: String,
    pub procedure_steps: Vec<String>,
    pub disable_model_invocation: bool,
    pub catalog_tokens: usize,
    pub body_tokens: usize,
    pub path: String,
}

/// Domain pack catalog entry including metadata, skills, profiles, and synergies.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackEntry {
    pub meta: PackMeta,
    pub skills: Vec<SkillEntry>,
    pub profiles: Vec<String>,
    pub synergies: Vec<String>,
}

/// Descriptive metadata parsed from `pack.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackMeta {
    pub name: String,
    pub description: String,
}

/// Definition of a toggleable workflow rule guard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuleDef {
    pub key: String,
    pub label: String,
    pub default: bool,
    pub description: String,
}

/// Definition of a stepped context budget knob.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextDef {
    pub key: String,
    pub label: String,
    pub default: usize,
    pub choices: Vec<usize>,
    pub unit: String,
    pub description: String,
}

/// Built-in loadout preset summary with estimated startup token cost.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresetEntry {
    pub id: String,
    pub name: String,
    pub tagline: String,
    pub packs: Vec<String>,
    pub startup_tokens: usize,
}

/// Dry-run or write report returned by `kit/loadout.py preview` and `apply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyReport {
    pub adapter: String,
    pub packs: Vec<String>,
    pub created: Vec<String>,
    pub updated: Vec<String>,
    pub removed: Vec<String>,
    pub conflicts: Vec<String>,
    #[serde(default)]
    pub overwritten: Vec<String>,
    #[serde(default)]
    pub backups: Vec<String>,
    pub working_context_changed: bool,
}

/// Locates the workflow kit root via `M_AGI_KIT_ROOT` or ancestor search for `kit/loadout.py`.
pub fn kit_root_from_exe_or_env() -> PathBuf {
    if let Some(p) = std::env::var_os("M_AGI_KIT_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    {
        if p.join("kit/loadout.py").is_file() {
            return p;
        }
    }
    for seed in [
        std::env::current_exe()
            .ok()
            .and_then(|p| p.canonicalize().ok()),
        std::env::current_exe().ok(),
        std::env::current_dir().ok(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(found) = seed
            .ancestors()
            .find(|a| a.join("kit/loadout.py").is_file())
        {
            return found.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Subprocess bridge invoking `python3 -B <kit_root>/kit/loadout.py`.
#[derive(Debug, Clone)]
pub struct LoadoutBridge {
    kit_root: PathBuf,
    target_dir: PathBuf,
}

impl LoadoutBridge {
    /// Creates a bridge bound to `kit_root` and a target project directory.
    pub fn new(kit_root: PathBuf, target_dir: PathBuf) -> Self {
        Self {
            kit_root,
            target_dir,
        }
    }
    /// Returns the canonical workflow kit root directory path.
    pub fn kit_root(&self) -> &Path {
        &self.kit_root
    }
    /// Returns the target project directory path.
    pub fn target_dir(&self) -> &Path {
        &self.target_dir
    }
    /// Updates the target project directory path where the harness will be previewed or applied.
    pub fn set_target_dir(&mut self, target_dir: PathBuf) {
        self.target_dir = target_dir;
    }

    /// Fetches the current catalog, loadout, and budget state JSON from `kit/loadout.py`.
    pub fn fetch_state(
        &self,
        adapter: Option<&str>,
        preset: Option<&str>,
    ) -> Result<BridgeState, String> {
        let mut cmd = Command::new("python3");
        cmd.arg("-B")
            .arg(self.kit_root.join("kit/loadout.py"))
            .arg("state")
            .arg("--target")
            .arg(&self.target_dir);
        if let Some(a) = adapter {
            cmd.args(["--adapter", a]);
        }
        if let Some(p) = preset {
            cmd.args(["--preset", p]);
        }
        let out = cmd
            .output()
            .map_err(|e| format!("failed to spawn loadout.py: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "loadout.py state failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        serde_json::from_slice(&out.stdout).map_err(|e| format!("invalid bridge state JSON: {e}"))
    }

    /// Computes a non-destructive dry-run installation report for `state`.
    pub fn preview(&self, state: &BridgeState) -> Result<ApplyReport, String> {
        self.run_write_cmd("preview", state, false)
    }

    /// Applies `state` to the target project, returning the install report.
    pub fn apply(&self, state: &BridgeState) -> Result<ApplyReport, String> {
        self.run_write_cmd("apply", state, false)
    }

    /// Applies `state` to the target project, overwriting conflicted files after saving backups.
    pub fn apply_overwrite_conflicts(&self, state: &BridgeState) -> Result<ApplyReport, String> {
        self.run_write_cmd("apply", state, true)
    }

    /// Invokes `kit/install.py` directly for `m-agi install <adapter>`, returning `(exit_code, output)`.
    pub fn install_direct(
        &self,
        adapter: &str,
        packs: &[String],
        dry_run: bool,
        as_json: bool,
    ) -> Result<(i32, String), String> {
        let mut cmd = Command::new("python3");
        cmd.arg("-B")
            .arg(self.kit_root.join("kit/install.py"))
            .arg("--target")
            .arg(&self.target_dir)
            .arg("--adapter")
            .arg(adapter);
        for pack in packs {
            cmd.args(["--pack", pack]);
        }
        if dry_run {
            cmd.arg("--dry-run");
        }
        if as_json {
            cmd.arg("--json");
        }
        let out = cmd
            .output()
            .map_err(|e| format!("failed to spawn install.py: {e}"))?;
        let code = out.status.code().unwrap_or(1);
        let stdout = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).trim_end().to_string();
        let output = match (stdout.is_empty(), stderr.is_empty()) {
            (false, true) => stdout,
            (true, _) => stderr,
            (false, false) => format!("{stdout}\n{stderr}"),
        };
        Ok((code, output))
    }

    fn run_write_cmd(
        &self,
        subcmd: &str,
        state: &BridgeState,
        overwrite_conflicts: bool,
    ) -> Result<ApplyReport, String> {
        let payload = serde_json::json!({ "loadout": &state.loadout, "working_context": &state.working_context });
        let mut cmd = Command::new("python3");
        cmd.arg("-B")
            .arg(self.kit_root.join("kit/loadout.py"))
            .arg(subcmd)
            .arg("--target")
            .arg(&self.target_dir);
        if overwrite_conflicts {
            cmd.arg("--overwrite-conflicts");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to spawn loadout.py {subcmd}: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let bytes =
                serde_json::to_vec(&payload).map_err(|e| format!("serialize payload: {e}"))?;
            stdin
                .write_all(&bytes)
                .map_err(|e| format!("write stdin: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("wait loadout.py {subcmd}: {e}"))?;
        if let Ok(report) = serde_json::from_slice::<ApplyReport>(&out.stdout) {
            if out.status.success() || !report.conflicts.is_empty() {
                return Ok(report);
            }
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        } else {
            stderr
        };
        Err(format!("loadout.py {subcmd} failed: {detail}"))
    }
}

impl BridgeState {
    /// Returns true when the skill is active under the current packs and disabled list.
    pub fn is_skill_enabled(&self, skill_name: &str, branch: &str) -> bool {
        (branch == "core" || self.loadout.packs.iter().any(|p| p == branch))
            && !self.loadout.disabled_skills.iter().any(|s| s == skill_name)
    }

    /// Toggles one skill, isolating single-skill pack activation and auto-disabling empty packs.
    pub fn toggle_skill(&mut self, skill_name: &str, branch: &str) {
        let mut disabled: BTreeSet<String> = self.loadout.disabled_skills.iter().cloned().collect();
        let pack_skills = (branch != "core").then(|| self.packs.get(branch)).flatten();
        if let Some(pack) = pack_skills.filter(|_| !self.loadout.packs.iter().any(|p| p == branch))
        {
            let mut packs: BTreeSet<String> = self.loadout.packs.iter().cloned().collect();
            packs.insert(branch.to_string());
            self.loadout.packs = packs.into_iter().collect();
            disabled.extend(
                pack.skills
                    .iter()
                    .filter(|s| s.name != skill_name)
                    .map(|s| s.name.clone()),
            );
            disabled.remove(skill_name);
        } else if !disabled.remove(skill_name) {
            disabled.insert(skill_name.to_string());
            if let Some(pack) =
                pack_skills.filter(|p| p.skills.iter().all(|s| disabled.contains(&s.name)))
            {
                self.loadout.packs.retain(|p| p != branch);
                for s in &pack.skills {
                    disabled.remove(&s.name);
                }
            }
        }
        self.loadout.disabled_skills = disabled.into_iter().collect();
        self.loadout.preset = "custom".to_string();
    }

    /// Toggles an entire domain pack on or off and clears per-skill overrides for that pack.
    pub fn toggle_pack(&mut self, pack_name: &str) {
        let Some(pack) = self.packs.get(pack_name) else {
            return;
        };
        let mut disabled: BTreeSet<String> = self.loadout.disabled_skills.iter().cloned().collect();
        for sk in &pack.skills {
            disabled.remove(&sk.name);
        }
        let mut packs: BTreeSet<String> = self.loadout.packs.iter().cloned().collect();
        if !packs.remove(pack_name) {
            packs.insert(pack_name.to_string());
        }
        self.loadout.packs = packs.into_iter().collect();
        self.loadout.disabled_skills = disabled.into_iter().collect();
        self.loadout.preset = "custom".to_string();
    }

    /// Flips a boolean workflow rule guard in `loadout.rules`.
    pub fn toggle_rule(&mut self, rule_key: &str) {
        let default_val = self
            .rule_defs
            .iter()
            .find(|r| r.key == rule_key)
            .is_none_or(|r| r.default);
        let cur = self
            .loadout
            .rules
            .get(rule_key)
            .copied()
            .unwrap_or(default_val);
        self.loadout.rules.insert(rule_key.to_string(), !cur);
    }

    /// Steps a context budget knob across its discrete `ContextDef::choices`.
    pub fn cycle_context_value(&mut self, ctx_key: &str, delta: isize) {
        let Some(def) = self
            .context_defs
            .iter()
            .find(|c| c.key == ctx_key && !c.choices.is_empty())
        else {
            return;
        };
        let cur = self
            .loadout
            .context
            .get(ctx_key)
            .copied()
            .unwrap_or(def.default);
        let idx = if let Some(exact) = def.choices.iter().position(|&v| v == cur) {
            exact as isize
        } else {
            let has_positive = def.choices.iter().any(|&v| v > 0);
            let nearest = def
                .choices
                .iter()
                .enumerate()
                // Skip trailing `0` sentinel (unlimited) when `cur > 0` and positive presets exist.
                .filter(|&(i, &v)| {
                    !(cur > 0 && has_positive && v == 0 && i + 1 == def.choices.len())
                })
                .min_by_key(|&(_, &v)| (v as i128 - cur as i128).abs())
                .map(|(i, _)| i)
                .unwrap_or(0);
            nearest as isize
        };
        let next = (idx + delta).clamp(0, (def.choices.len() - 1) as isize) as usize;
        self.loadout
            .context
            .insert(ctx_key.to_string(), def.choices[next]);
    }

    /// Directly assigns a context budget knob when `ctx_key` exists in `context_defs`.
    pub fn set_context_value(&mut self, ctx_key: &str, value: usize) -> bool {
        if !self.context_defs.iter().any(|c| c.key == ctx_key) {
            return false;
        }
        self.loadout.context.insert(ctx_key.to_string(), value);
        true
    }

    /// Returns the active M-AGI auto-consensus risk threshold percentage (`10..=100`).
    pub fn risk_threshold(&self) -> u8 {
        self.loadout
            .context
            .get("m_agi_risk_threshold")
            .copied()
            .unwrap_or(60)
            .clamp(10, 100) as u8
    }

    /// Toggles an entire core skill group on or off (`1:CORE`).
    pub fn toggle_core_group(&mut self, group_idx: usize) {
        let Some(group) = self.core_groups.get(group_idx) else {
            return;
        };
        let names: Vec<String> = group.skills.iter().map(|s| s.name.clone()).collect();
        if names.is_empty() {
            return;
        }
        let mut disabled: BTreeSet<String> = self.loadout.disabled_skills.iter().cloned().collect();
        let all_enabled = names.iter().all(|n| !disabled.contains(n));
        if all_enabled {
            disabled.extend(names);
        } else {
            for n in &names {
                disabled.remove(n);
            }
        }
        self.loadout.disabled_skills = disabled.into_iter().collect();
        self.loadout.preset = "custom".to_string();
    }

    /// Cycles the target CLI adapter (`antigravity`, `claude`, `codex`, `cursor`, `opencode`, `zcode`).
    pub fn cycle_adapter(&mut self, delta: isize) -> String {
        if self.adapters.is_empty() {
            return self.loadout.adapter.clone();
        }
        let idx = self
            .adapters
            .iter()
            .position(|a| a == &self.loadout.adapter)
            .unwrap_or(0) as isize;
        let next = (idx + delta).rem_euclid(self.adapters.len() as isize) as usize;
        self.loadout.adapter = self.adapters[next].clone();
        self.loadout.adapter.clone()
    }

    /// Returns `(enabled_core, total_core, enabled_pack_skills)` reflecting live toggles.
    pub fn live_skill_counts(&self) -> (usize, usize, usize) {
        let core_on = self
            .core_groups
            .iter()
            .flat_map(|g| &g.skills)
            .filter(|s| self.is_skill_enabled(&s.name, &s.branch))
            .count();
        let core_total: usize = self.core_groups.iter().map(|g| g.skills.len()).sum();
        let pack_on = self
            .packs
            .values()
            .flat_map(|p| &p.skills)
            .filter(|s| self.is_skill_enabled(&s.name, &s.branch))
            .count();
        (core_on, core_total, pack_on)
    }

    /// Estimates total startup tokens reflecting live skill/pack toggles.
    pub fn live_startup_tokens(&self) -> usize {
        let cat_tok: usize = self
            .core_groups
            .iter()
            .flat_map(|g| &g.skills)
            .chain(self.packs.values().flat_map(|p| &p.skills))
            .filter(|s| self.is_skill_enabled(&s.name, &s.branch))
            .map(|s| s.catalog_tokens)
            .sum();
        self.budget.policy_tokens + self.budget.working_context_tokens + cat_tok
    }

    /// Returns `(generated_files_summary, external_cli_command)` for a target adapter.
    pub fn adapter_destination_hint(adapter: &str) -> (&'static str, &'static str) {
        match adapter {
            "antigravity" => ("AGENTS.md + .agents/skills/ + .agent-workflow/", "agy"),
            "codex" => (
                "AGENTS.md + .agents/skills/ + .agent-workflow/ + .codex/scripts/",
                "codex",
            ),
            "claude" => ("CLAUDE.md + .claude/skills/ + .agent-workflow/", "claude"),
            "cursor" => (
                ".cursor/rules/ + .cursor/skills/ + .agent-workflow/",
                "cursor",
            ),
            "zcode" => (
                "AGENTS.md + .zcode/agents/ + .zcode/skills/ + .agent-workflow/",
                "zcode",
            ),
            "opencode" => ("opencode.json + .opencode/ + .agent-workflow/", "opencode"),
            _ => (".agent-workflow/ + skills/", "cli"),
        }
    }

    /// Returns the active Tier-3 auto-compaction trigger percentage (`20..=95`, default `75`).
    pub fn auto_compact_pct(&self) -> u8 {
        self.loadout
            .context
            .get("auto_compact_pct")
            .copied()
            .unwrap_or(75)
            .clamp(20, 95) as u8
    }

    /// Returns the configured stream idle timeout in seconds (`0` = unlimited, default `1800`).
    pub fn idle_timeout_secs(&self) -> u64 {
        self.loadout
            .context
            .get("m_agi_idle_timeout_secs")
            .copied()
            .unwrap_or(1800) as u64
    }
}

fn render_routing_markdown_section(cfg: &crate::config::AppConfig) -> String {
    let mut out =
        String::from("## Model & Role Routing\n| Role | Provider Spec | Mode |\n|---|---|---|\n");
    for role in crate::config::OrchestrationRole::ALL {
        let spec = cfg.role_spec(role);
        let mode = if cfg.role_is_inherited(role) {
            "inherited"
        } else {
            "configured"
        };
        out.push_str(&format!("| {} | `{}` | {} |\n", role.label(), spec, mode));
    }
    out
}

fn upsert_routing_section(existing: &str, section: &str) -> String {
    let heading = "## Model & Role Routing";
    let mut start = None;
    let mut offset = 0usize;
    for line in existing.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == heading {
            start = Some(offset);
            break;
        }
        offset += line.len();
    }
    let trimmed_section = section.trim_end_matches('\n');
    if let Some(sec_start) = start {
        let after_heading = existing[sec_start..]
            .find('\n')
            .map(|rel| sec_start + rel + 1)
            .unwrap_or(existing.len());
        let mut sec_end = existing.len();
        let mut cursor = after_heading;
        for line in existing[after_heading..].split_inclusive('\n') {
            if line.starts_with("## ") {
                sec_end = cursor;
                break;
            }
            cursor += line.len();
        }
        let prefix = &existing[..sec_start];
        let suffix = &existing[sec_end..];
        if suffix.is_empty() {
            format!("{prefix}{trimmed_section}\n")
        } else {
            format!("{prefix}{trimmed_section}\n\n{suffix}")
        }
    } else {
        let trimmed_existing = existing.trim_end_matches(['\r', '\n']);
        if trimmed_existing.is_empty() {
            format!("{trimmed_section}\n")
        } else {
            format!("{trimmed_existing}\n\n{trimmed_section}\n")
        }
    }
}

/// Writes `.agent-workflow/routing.json` and updates `.agent-workflow/LOADOUT.md` if present.
pub fn export_worker_routing(
    target_dir: &Path,
    cfg: &crate::config::AppConfig,
) -> Result<PathBuf, String> {
    let workflow_dir = target_dir.join(".agent-workflow");
    std::fs::create_dir_all(&workflow_dir)
        .map_err(|e| format!("failed to create {}: {e}", workflow_dir.display()))?;

    let role_entry = |override_val: &str, role: crate::config::OrchestrationRole| {
        serde_json::json!({
            "override": override_val.trim(),
            "resolved": cfg.role_spec(role),
        })
    };
    let routing_json = serde_json::json!({
        "schema_version": 1,
        "head": cfg.active_provider,
        "roles": {
            "orchestrator": role_entry(&cfg.roles.orchestrator, crate::config::OrchestrationRole::Orchestrator),
            "scout": role_entry(&cfg.roles.scout, crate::config::OrchestrationRole::Scout),
            "developer": role_entry(&cfg.roles.developer, crate::config::OrchestrationRole::Developer),
            "checker": role_entry(&cfg.roles.checker, crate::config::OrchestrationRole::Checker),
            "reviewer": role_entry(&cfg.roles.reviewer, crate::config::OrchestrationRole::Reviewer),
        },
        "council": {
            "melchior": cfg.council.melchior,
            "balthasar": cfg.council.balthasar,
            "casper": cfg.council.casper,
        },
    });
    let json_text = serde_json::to_string_pretty(&routing_json)
        .map_err(|e| format!("failed to serialize routing.json: {e}"))?;
    let routing_path = workflow_dir.join("routing.json");
    std::fs::write(&routing_path, format!("{json_text}\n"))
        .map_err(|e| format!("failed to write {}: {e}", routing_path.display()))?;

    let loadout_md_path = workflow_dir.join("LOADOUT.md");
    if loadout_md_path.is_file() {
        let existing = std::fs::read_to_string(&loadout_md_path)
            .map_err(|e| format!("failed to read {}: {e}", loadout_md_path.display()))?;
        let section = render_routing_markdown_section(cfg);
        let updated = upsert_routing_section(&existing, &section);
        std::fs::write(&loadout_md_path, &updated)
            .map_err(|e| format!("failed to write {}: {e}", loadout_md_path.display()))?;
        sync_manifest_hash(
            &workflow_dir,
            ".agent-workflow/LOADOUT.md",
            updated.as_bytes(),
        );
    }
    Ok(routing_path)
}

fn sync_manifest_hash(workflow_dir: &Path, rel_key: &str, bytes: &[u8]) {
    let manifest_path = workflow_dir.join("kit.json");
    let Ok(raw) = std::fs::read_to_string(&manifest_path) else {
        return;
    };
    let Ok(mut doc) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return;
    };
    let Some(files) = doc
        .get_mut("files")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    if !files.contains_key(rel_key) {
        return;
    }
    let digest = crate::updater::sha256_hex(bytes);
    files.insert(rel_key.to_string(), serde_json::Value::String(digest));
    if let Ok(text) = serde_json::to_string_pretty(&doc) {
        let _ = std::fs::write(&manifest_path, format!("{text}\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_fetch_preview_and_single_pack_skill_isolation() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root");
        let bridge = LoadoutBridge::new(root.clone(), root);
        let mut state = bridge
            .fetch_state(None, None)
            .expect("fetch live bridge state");
        assert!(
            state.adapters.iter().any(|a| a == "antigravity") && state.packs.contains_key("ml")
        );
        assert_eq!(state.risk_threshold(), 60);
        assert_eq!(
            bridge.preview(&state).expect("preview").adapter,
            state.loadout.adapter
        );

        state.loadout.packs.clear();
        state.loadout.disabled_skills.clear();
        let ml_skills: Vec<String> = state.packs["ml"]
            .skills
            .iter()
            .map(|s| s.name.clone())
            .collect();
        state.toggle_skill(&ml_skills[0], "ml");
        assert_eq!(state.loadout.packs, vec!["ml".to_string()]);
        assert!(state.is_skill_enabled(&ml_skills[0], "ml"));
        assert!(
            ml_skills[1..]
                .iter()
                .all(|s| !state.is_skill_enabled(s, "ml")
                    && state.loadout.disabled_skills.contains(s))
        );

        state.toggle_skill(&ml_skills[0], "ml");
        assert!(
            state.loadout.packs.is_empty()
                && ml_skills
                    .iter()
                    .all(|s| !state.loadout.disabled_skills.contains(s))
        );
        state.toggle_pack("golang");
        state.toggle_rule("plan_first");
        state.cycle_context_value("m_agi_risk_threshold", 2);
        assert_eq!(
            (
                state.loadout.packs.as_slice(),
                state.loadout.rules.get("plan_first"),
                state.risk_threshold()
            ),
            (["golang".to_string()].as_slice(), Some(&false), 80)
        );
    }

    #[test]
    fn install_direct_dry_run_json_returns_report() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repo root");
        let tmp = std::env::temp_dir().join(format!("m_agi_install_direct_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("mkdir");
        let bridge = LoadoutBridge::new(root, tmp.clone());
        let (code, output) = bridge
            .install_direct("codex", &["ml".to_string()], true, true)
            .expect("install_direct");
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(code, 0);
        let parsed: serde_json::Value = serde_json::from_str(&output).expect("valid json");
        assert_eq!(parsed["adapter"], "codex");
        assert_eq!(parsed["dry_run"], true);
        assert_eq!(parsed["packs"], serde_json::json!(["ml"]));
    }

    fn test_bridge_state_with_context_defs() -> BridgeState {
        BridgeState {
            target: ".".into(),
            adapters: vec!["antigravity".into()],
            loadout: Loadout {
                schema_version: 1,
                adapter: "antigravity".into(),
                preset: "custom".into(),
                packs: Vec::new(),
                disabled_skills: Vec::new(),
                rules: BTreeMap::new(),
                context: BTreeMap::from([
                    ("m_agi_risk_threshold".into(), 60),
                    ("m_agi_idle_timeout_secs".into(), 1800),
                ]),
                custom_skills: Vec::new(),
                custom_rules: Vec::new(),
            },
            working_context: String::new(),
            budget: Budget {
                enabled_core: 0,
                total_core: 0,
                enabled_pack_skills: 0,
                total_pack_skills: 0,
                custom_skills: 0,
                catalog_tokens: 0,
                policy_tokens: 0,
                working_context_tokens: 0,
                working_context_lines: 0,
                total_startup_tokens: 0,
                soft_ceiling: 1,
                fill_ratio: 0.0,
                status: "ok".into(),
            },
            core_groups: Vec::new(),
            packs: BTreeMap::new(),
            rule_defs: Vec::new(),
            context_defs: vec![
                ContextDef {
                    key: "m_agi_risk_threshold".into(),
                    label: "M-AGI Risk Threshold".into(),
                    default: 60,
                    choices: vec![30, 40, 50, 60, 70, 80, 90],
                    unit: "%".into(),
                    description: String::new(),
                },
                ContextDef {
                    key: "m_agi_idle_timeout_secs".into(),
                    label: "M-AGI Idle Timeout".into(),
                    default: 1800,
                    choices: vec![180, 300, 600, 1200, 1800, 3600, 0],
                    unit: "sec".into(),
                    description: String::new(),
                },
            ],
            presets: Vec::new(),
        }
    }

    #[test]
    fn cycle_context_value_steps_from_nearest_for_custom_values() {
        let mut state = test_bridge_state_with_context_defs();
        assert!(!state.set_context_value("unknown_ctx_key", 42));
        assert!(state.set_context_value("m_agi_risk_threshold", 74));
        state.cycle_context_value("m_agi_risk_threshold", 1);
        assert_eq!(state.loadout.context["m_agi_risk_threshold"], 80);

        assert!(state.set_context_value("m_agi_risk_threshold", 74));
        state.cycle_context_value("m_agi_risk_threshold", -1);
        assert_eq!(state.loadout.context["m_agi_risk_threshold"], 60);

        // Smaller than 180 and closer to trailing `0` sentinel: must skip trailing `0`.
        assert!(state.set_context_value("m_agi_idle_timeout_secs", 50));
        state.cycle_context_value("m_agi_idle_timeout_secs", 1);
        assert_eq!(state.loadout.context["m_agi_idle_timeout_secs"], 300);

        assert!(state.set_context_value("m_agi_idle_timeout_secs", 50));
        state.cycle_context_value("m_agi_idle_timeout_secs", -1);
        assert_eq!(state.loadout.context["m_agi_idle_timeout_secs"], 180);

        // Above 3600: nearest positive is 3600 (idx 5), +1 steps into trailing `0` sentinel.
        assert!(state.set_context_value("m_agi_idle_timeout_secs", 5000));
        state.cycle_context_value("m_agi_idle_timeout_secs", -1);
        assert_eq!(state.loadout.context["m_agi_idle_timeout_secs"], 1800);

        assert!(state.set_context_value("m_agi_idle_timeout_secs", 5000));
        state.cycle_context_value("m_agi_idle_timeout_secs", 1);
        assert_eq!(state.loadout.context["m_agi_idle_timeout_secs"], 0);
    }

    #[test]
    fn export_worker_routing_writes_routing_json_and_updates_loadout_md() {
        let mut cfg = crate::config::AppConfig::default_with_presets();
        cfg.set_role_spec(crate::config::OrchestrationRole::Head, "claude@sonnet");
        cfg.set_role_spec(crate::config::OrchestrationRole::Developer, "codex@gpt-4.1");
        cfg.set_role_spec(crate::config::OrchestrationRole::Scout, "");
        cfg.set_role_spec(crate::config::OrchestrationRole::Melchior, "openai@gpt-4.1");

        let tmp = std::env::temp_dir().join(format!("m_agi_export_routing_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("mkdir");

        let routing_path = export_worker_routing(&tmp, &cfg).expect("export routing");
        assert_eq!(routing_path, tmp.join(".agent-workflow/routing.json"));
        let raw_json = std::fs::read_to_string(&routing_path).expect("read routing.json");
        let parsed: serde_json::Value = serde_json::from_str(&raw_json).expect("valid json");
        assert_eq!(parsed["schema_version"], 1);
        assert_eq!(parsed["head"], "claude@sonnet");
        assert_eq!(parsed["roles"]["developer"]["override"], "codex@gpt-4.1");
        assert_eq!(parsed["roles"]["developer"]["resolved"], "codex@gpt-4.1");
        assert_eq!(parsed["roles"]["scout"]["override"], "");
        assert_eq!(parsed["roles"]["scout"]["resolved"], "claude@sonnet");
        assert_eq!(parsed["council"]["melchior"], "openai@gpt-4.1");

        let loadout_md = tmp.join(".agent-workflow/LOADOUT.md");
        std::fs::write(
            &loadout_md,
            "# Active workflow loadout\n\n- Adapter: `codex`\n\n## Project custom rules\n- Keep clean\n",
        )
        .expect("seed LOADOUT.md");

        export_worker_routing(&tmp, &cfg).expect("first LOADOUT.md update");
        let first = std::fs::read_to_string(&loadout_md).expect("read LOADOUT.md after 1st export");
        assert!(first.contains("## Model & Role Routing"));
        assert!(first.contains("## Project custom rules\n- Keep clean"));
        for role in crate::config::OrchestrationRole::ALL {
            assert!(first.contains(role.label()));
            assert!(first.contains(&cfg.role_spec(role)));
        }

        export_worker_routing(&tmp, &cfg).expect("second LOADOUT.md update");
        let second =
            std::fs::read_to_string(&loadout_md).expect("read LOADOUT.md after 2nd export");
        assert_eq!(first, second);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}

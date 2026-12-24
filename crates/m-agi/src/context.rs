//! 3-tier context engine: observation masking, anchored 75% compaction, and model hot-swap.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::ProviderProfile;
use crate::knowledge::{estimate_tokens, KnowledgeSnapshot};
use crate::memory::MemoryStore;
use crate::{ImageAttachment, IrTurn, MessageRole};

const MAX_SLOT_ITEMS: usize = 24;

/// Incremental structured memory slots populated during Tier-3 compaction without re-summarization.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchoredSlots {
    pub intent_and_constraints: String,
    pub modified_files_ledger: Vec<String>,
    pub verified_checks_and_decisions: Vec<String>,
    pub dead_ends: Vec<String>,
    pub next_steps: Vec<String>,
}

impl AnchoredSlots {
    /// Returns `true` when no anchored context has been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.intent_and_constraints.is_empty()
            && self.modified_files_ledger.is_empty()
            && self.verified_checks_and_decisions.is_empty()
            && self.dead_ends.is_empty()
            && self.next_steps.is_empty()
    }

    /// Renders populated anchored slots as a compact deterministic context delta block.
    pub fn render_block(&self) -> String {
        let mut out = String::from("## Anchored Session Memory");
        if !self.intent_and_constraints.is_empty() {
            out.push_str("\n### Intent & Constraints\n");
            out.push_str(&self.intent_and_constraints);
        }
        let secs = [
            ("Modified Files", &self.modified_files_ledger),
            ("Verified Checks", &self.verified_checks_and_decisions),
            ("Dead Ends", &self.dead_ends),
            ("Next Steps", &self.next_steps),
        ];
        for (h, items) in secs.into_iter().filter(|(_, v)| !v.is_empty()) {
            out.push_str(&format!("\n### {h}\n"));
            items.iter().for_each(|i| out.push_str(&format!("- {i}\n")));
        }
        out.trim_end().to_string()
    }
}

/// Serializable snapshot of conversation turns and anchored compaction slots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextSnapshot {
    pub turns: Vec<IrTurn>,
    pub anchored: AnchoredSlots,
    pub next_turn_id: u64,
}

/// Provider-ready prompt payload produced by [`ContextEngine::prepare_for_provider`].
#[derive(Debug, Clone)]
pub struct PreparedPrompt {
    pub system_prefix: String,
    pub anchored_delta: Option<String>,
    pub messages: Vec<IrTurn>,
    pub estimated_input_tokens: usize,
    pub masked_observations: usize,
    pub compacted_turns: usize,
}

/// Canonical multi-provider conversation engine managing Tiers 1, 2, 3 and tool ID bi-mapping.
pub struct ContextEngine {
    pub session_id: String,
    pub knowledge: KnowledgeSnapshot,
    pub turns: Vec<IrTurn>,
    pub anchored: AnchoredSlots,
    next_turn_id: u64,
    next_call_seq: u64,
    vendor_to_canonical: BTreeMap<(String, String), String>,
    canonical_to_vendor: BTreeMap<(String, String), String>,
    pub mask_after_turns: usize,
    pub verbatim_tail_tokens: usize,
    pub auto_compact_pct: u8,
}

fn push_slot(slot: &mut Vec<String>, item: String) {
    let clean = item.trim();
    if !clean.is_empty() && !slot.iter().any(|x| x == clean) {
        if slot.len() >= MAX_SLOT_ITEMS {
            slot.remove(0);
        }
        slot.push(clean.to_string());
    }
}

fn extract_anchors(turn: &IrTurn, slots: &mut AnchoredSlots) {
    let trim_c = |c: char| matches!(c, ',' | ';' | ')' | '(' | '`' | '"' | '\'');
    for line in turn
        .content
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        for tok in line.split_whitespace().map(|s| s.trim_matches(trim_c)) {
            if let Some((p, l)) = tok.rsplit_once(':') {
                let digits = !l.is_empty() && l.chars().all(|c| c.is_ascii_digit());
                if !p.is_empty() && digits && (p.contains('/') || p.contains('.')) {
                    push_slot(&mut slots.modified_files_ledger, tok.to_string());
                }
            }
        }
        let (low, entry) = (line.to_ascii_lowercase(), line.chars().take(180).collect());
        if low.contains("failed") || low.contains("error") || low.contains("panic") {
            push_slot(&mut slots.dead_ends, entry);
        } else if low.contains("passed") || low.contains("check") || low.contains("verified") {
            push_slot(&mut slots.verified_checks_and_decisions, entry);
        }
    }
}

impl ContextEngine {
    /// Creates a new context engine bound to `session_id` and frozen Tier-2 `knowledge`.
    pub fn new(session_id: impl Into<String>, knowledge: KnowledgeSnapshot) -> Self {
        Self {
            session_id: session_id.into(),
            knowledge,
            turns: Vec::new(),
            anchored: AnchoredSlots::default(),
            next_turn_id: 1,
            next_call_seq: 1,
            vendor_to_canonical: BTreeMap::new(),
            canonical_to_vendor: BTreeMap::new(),
            mask_after_turns: 4,
            verbatim_tail_tokens: 15_000,
            auto_compact_pct: 75,
        }
    }

    /// Exports a serializable snapshot of turns, anchored slots, and next turn ID.
    pub fn export_snapshot(&self) -> ContextSnapshot {
        ContextSnapshot {
            turns: self.turns.clone(),
            anchored: self.anchored.clone(),
            next_turn_id: self.next_turn_id,
        }
    }

    /// Restores turns, anchored slots, and monotonic turn ID counter from a snapshot.
    pub fn restore_snapshot(&mut self, snap: ContextSnapshot) {
        let max_id = snap.turns.iter().map(|t| t.id).max().unwrap_or(0);
        self.turns = snap.turns;
        self.anchored = snap.anchored;
        self.next_turn_id = snap.next_turn_id.max(max_id.saturating_add(1)).max(1);
        self.vendor_to_canonical.clear();
        self.canonical_to_vendor.clear();
    }

    /// Appends a plain text/reasoning turn and returns its assigned monotonic turn ID.
    pub fn push_turn(
        &mut self,
        role: MessageRole,
        content: impl Into<String>,
        origin_model: Option<String>,
    ) -> u64 {
        self.push_turn_with_attachments(role, content, origin_model, Vec::new())
    }

    /// Appends a turn carrying optional image attachments and returns its assigned turn ID.
    pub fn push_turn_with_attachments(
        &mut self,
        role: MessageRole,
        content: impl Into<String>,
        origin_model: Option<String>,
        attachments: Vec<ImageAttachment>,
    ) -> u64 {
        let content = content.into();
        let approx_tokens = estimate_tokens(&content) + attachments.len() * 256;
        let t = IrTurn {
            id: 0,
            role,
            content,
            attachments,
            origin_model,
            thinking: None,
            opaque_signature: None,
            tool_calls: Vec::new(),
            tool_result: None,
            approx_tokens,
        };
        self.push_raw_turn(t)
    }

    /// Appends a fully populated [`IrTurn`] (preserving tool calls/signatures) and returns its ID.
    pub fn push_raw_turn(&mut self, mut turn: IrTurn) -> u64 {
        turn.id = self.next_turn_id;
        self.next_turn_id += 1;
        if turn.approx_tokens == 0 {
            let calls: usize = turn
                .tool_calls
                .iter()
                .map(|c| estimate_tokens(&c.name) + estimate_tokens(&c.arguments_json))
                .sum();
            let think = turn.thinking.as_deref().map(estimate_tokens).unwrap_or(0);
            turn.approx_tokens = (estimate_tokens(&turn.content) + think + calls).max(1);
        }
        let id = turn.id;
        self.turns.push(turn);
        id
    }

    /// Bi-maps a potentially long vendor tool call ID to a short `<=16`-char canonical ID.
    pub fn register_vendor_tool_id(&mut self, provider_id: &str, vendor_id: &str) -> String {
        let key = (provider_id.to_string(), vendor_id.to_string());
        if let Some(existing) = self.vendor_to_canonical.get(&key) {
            return existing.clone();
        }
        let canon = format!("call_{:08}", self.next_call_seq);
        self.next_call_seq += 1;
        self.vendor_to_canonical.insert(key, canon.clone());
        self.canonical_to_vendor.insert(
            (provider_id.to_string(), canon.clone()),
            vendor_id.to_string(),
        );
        canon
    }

    /// Resolves the tool call ID to send to `provider_id` (original vendor ID if same provider).
    pub fn vendor_tool_id_for(&self, provider_id: &str, canonical_id: &str) -> String {
        let key = (provider_id.to_string(), canonical_id.to_string());
        self.canonical_to_vendor
            .get(&key)
            .cloned()
            .unwrap_or_else(|| canonical_id.to_string())
    }

    /// Tier-1 masking: archives oversized tool outputs older than `mask_after_turns` into SQLite.
    pub fn apply_observation_masking(&mut self, store: &MemoryStore) -> Result<usize, String> {
        let limit = self.turns.len().saturating_sub(self.mask_after_turns);
        let mut masked = 0usize;
        for turn in self.turns.iter_mut().take(limit) {
            if turn.role != MessageRole::Tool
                || turn.content.len() <= 240
                || turn.content.starts_with("[cleared:")
            {
                continue;
            }
            let lbl = turn
                .tool_result
                .as_ref()
                .map(|r| r.name.as_str())
                .unwrap_or("tool");
            let rid = store.store_observation(&self.session_id, lbl, &turn.content)?;
            let stub = format!(
                "[cleared: {lbl} | {}B | recall_id={rid}]",
                turn.content.len()
            );
            turn.content = stub.clone();
            turn.approx_tokens = estimate_tokens(&turn.content);
            if let Some(res) = turn.tool_result.as_mut() {
                (res.content, res.recall_id) = (stub, Some(rid));
            }
            masked += 1;
        }
        Ok(masked)
    }

    /// Tier-3 compaction: above `auto_compact_pct`% budget, preserves intent + verbatim tail and anchors middle facts.
    pub fn compact_if_over_budget(&mut self, context_window: usize) -> usize {
        let anch_tok = if self.anchored.is_empty() {
            0
        } else {
            estimate_tokens(&self.anchored.render_block())
        };
        let total = self.knowledge.prefix_tokens
            + anch_tok
            + self.turns.iter().map(|t| t.approx_tokens).sum::<usize>();
        let pct = usize::from(self.auto_compact_pct.clamp(20, 95));
        let threshold_tok = (context_window * pct) / 100;
        if total <= threshold_tok || self.turns.len() <= 2 {
            return 0;
        }
        let first_user = self.turns.iter().position(|t| t.role == MessageRole::User);
        if let Some(i) = first_user.filter(|_| self.anchored.intent_and_constraints.is_empty()) {
            self.anchored.intent_and_constraints =
                self.turns[i].content.chars().take(400).collect();
        }
        let tail_cap = self.verbatim_tail_tokens.min(context_window / 2).max(1);
        let (mut tail_tok, mut tail_start) = (0usize, self.turns.len());
        for (idx, turn) in self.turns.iter().enumerate().rev() {
            if tail_start < self.turns.len() && tail_tok + turn.approx_tokens > tail_cap {
                break;
            }
            (tail_tok, tail_start) = (tail_tok + turn.approx_tokens, idx);
        }
        let (mut kept, mut evicted) = (Vec::with_capacity(self.turns.len()), 0usize);
        for (idx, turn) in self.turns.drain(..).enumerate() {
            if Some(idx) == first_user || idx >= tail_start {
                kept.push(turn);
            } else {
                extract_anchors(&turn, &mut self.anchored);
                evicted += 1;
            }
        }
        self.turns = kept;
        evicted
    }

    /// Prepares a provider-specific prompt with Tier-1 masking, Tier-3 compaction, and signature filtering.
    pub fn prepare_for_provider(
        &mut self,
        target: &ProviderProfile,
        store: &MemoryStore,
    ) -> Result<PreparedPrompt, String> {
        let masked_observations = self.apply_observation_masking(store)?;
        let compacted_turns = self.compact_if_over_budget(target.context_window);
        let mut delta_parts = Vec::new();
        if !self.anchored.is_empty() {
            delta_parts.push(self.anchored.render_block());
        }
        if let Some(overlay) = store.render_active_evolution_overlay(4096)? {
            delta_parts.push(overlay);
        }
        let anchored_delta = (!delta_parts.is_empty()).then(|| delta_parts.join("\n\n"));
        let mut messages = self.turns.clone();
        for t in &mut messages {
            if t.origin_model.as_deref() != Some(target.model.as_str()) {
                (t.thinking, t.opaque_signature) = (None, None);
            }
            for c in &mut t.tool_calls {
                let m = self.vendor_tool_id_for(&target.id, &c.canonical_id);
                (c.vendor_id, c.canonical_id) = (Some(m.clone()), m);
            }
            if let Some(r) = t.tool_result.as_mut() {
                r.canonical_id = self.vendor_tool_id_for(&target.id, &r.canonical_id);
            }
        }
        let delta_tok = anchored_delta.as_deref().map(estimate_tokens).unwrap_or(0);
        let estimated_input_tokens = self.knowledge.prefix_tokens
            + delta_tok
            + messages.iter().map(|t| t.approx_tokens).sum::<usize>();
        Ok(PreparedPrompt {
            system_prefix: self.knowledge.immutable_prefix.clone(),
            anchored_delta,
            messages,
            estimated_input_tokens,
            masked_observations,
            compacted_turns,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::AppConfig, CanonicalToolCall, CanonicalToolResult};
    use std::{fs, path::PathBuf};

    fn snap(tok: usize) -> KnowledgeSnapshot {
        let p = "x".repeat(tok * 4);
        KnowledgeSnapshot {
            prefix_tokens: estimate_tokens(&p),
            immutable_prefix: p,
            loaded_sources: vec![],
        }
    }
    fn temp_store(tag: &str) -> (PathBuf, MemoryStore) {
        let dir = std::env::temp_dir().join(format!("m_agi_ctx_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        (
            dir.clone(),
            MemoryStore::open_for_workspace(&dir).expect("open"),
        )
    }

    #[test]
    fn observation_masking_and_sqlite_recall() {
        let (dir, store) = temp_store("mask");
        let mut eng = ContextEngine::new("s-mask", snap(20));
        let txt = "verbose output ".repeat(30);
        let tr = CanonicalToolResult {
            canonical_id: "call_1".into(),
            name: "read_file".into(),
            content: txt.clone(),
            is_error: false,
            recall_id: None,
        };
        eng.push_raw_turn(IrTurn {
            id: 0,
            role: MessageRole::Tool,
            content: txt,
            attachments: Vec::new(),
            origin_model: None,
            thinking: None,
            opaque_signature: None,
            tool_calls: vec![],
            tool_result: Some(tr),
            approx_tokens: 0,
        });
        for i in 0..4 {
            eng.push_turn(MessageRole::User, format!("tail {i}"), None);
        }
        assert_eq!(eng.apply_observation_masking(&store).expect("mask"), 1);
        assert!(eng.turns[0].content.starts_with("[cleared: read_file | "));
        let rid = eng.turns[0]
            .tool_result
            .as_ref()
            .and_then(|r| r.recall_id)
            .expect("rid");
        assert!(store
            .recall_get(rid)
            .expect("get")
            .expect("some")
            .contains("verbose output"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tier3_compaction_anchors_facts_and_keeps_intent_and_tail() {
        let mut eng = ContextEngine::new("s-cmp", snap(50));
        eng.verbatim_tail_tokens = 80;
        eng.push_turn(MessageRole::User, "Goal: deterministic compaction", None);
        eng.push_turn(
            MessageRole::Assistant,
            "Edited crates/m-agi/src/context.rs:42\ncargo test passed\nerror: cache",
            None,
        );
        eng.push_turn(MessageRole::Assistant, "padding ".repeat(120), None);
        eng.push_turn(MessageRole::User, "Newest tail turn", None);
        assert!(eng.compact_if_over_budget(300) >= 2);
        assert_eq!(eng.turns[0].content, "Goal: deterministic compaction");
        assert_eq!(
            eng.turns.last().map(|t| t.content.as_str()),
            Some("Newest tail turn")
        );
        assert!(eng
            .anchored
            .modified_files_ledger
            .contains(&"crates/m-agi/src/context.rs:42".into()));
        assert!(
            !eng.anchored.verified_checks_and_decisions.is_empty()
                && !eng.anchored.dead_ends.is_empty()
        );
    }

    #[test]
    fn cross_model_hot_swap_filters_signatures_and_remaps_tool_ids() {
        let (dir, store) = temp_store("swap");
        let cfg = AppConfig::default_with_presets();
        let (gem, oai) = (
            cfg.provider("gemini-api").expect("gem"),
            cfg.provider("openai").expect("oai"),
        );
        let mut eng = ContextEngine::new("s-swap", snap(10));
        let long_id = format!("gemini_call_{}", "a".repeat(150));
        let canon = eng.register_vendor_tool_id(&gem.id, &long_id);
        assert!(long_id.len() > 160 && canon.len() <= 16);
        let call = CanonicalToolCall {
            canonical_id: canon.clone(),
            vendor_id: Some(long_id.clone()),
            name: "search".into(),
            arguments_json: "{}".into(),
        };
        eng.push_raw_turn(IrTurn {
            id: 0,
            role: MessageRole::Assistant,
            content: "call".into(),
            attachments: Vec::new(),
            origin_model: Some(gem.model.clone()),
            thinking: Some("chain".into()),
            opaque_signature: Some("sig-123".into()),
            tool_calls: vec![call],
            tool_result: None,
            approx_tokens: 0,
        });
        let same = eng.prepare_for_provider(gem, &store).expect("same");
        assert_eq!(
            same.messages[0].opaque_signature.as_deref(),
            Some("sig-123")
        );
        assert_eq!(same.messages[0].tool_calls[0].canonical_id, long_id);
        let swap = eng.prepare_for_provider(oai, &store).expect("swap");
        assert_eq!(
            (
                swap.messages[0].opaque_signature.as_ref(),
                swap.messages[0].thinking.as_ref()
            ),
            (None, None)
        );
        assert_eq!(swap.messages[0].tool_calls[0].canonical_id, canon);
        let back = eng.prepare_for_provider(gem, &store).expect("back");
        assert_eq!(
            back.messages[0].opaque_signature.as_deref(),
            Some("sig-123")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn active_evolution_overlay_preserves_frozen_prefix_and_respects_toggle() {
        use crate::{EvolutionGeneration, GenerationStatus, MutationKind, NodeDecision};
        let (dir, store) = temp_store("evo_ctx");
        let cfg = AppConfig::default_with_presets();
        let oai = cfg.provider("openai").expect("oai");
        let mut eng = ContextEngine::new("s-evo", snap(20));
        let orig_prefix = eng.knowledge.immutable_prefix.clone();
        eng.push_turn(MessageRole::User, "hello", None);

        store
            .insert_generation(&EvolutionGeneration {
                id: 0,
                parent_id: None,
                kind: MutationKind::Lesson,
                status: GenerationStatus::Active,
                title: "Verify offline flags".into(),
                target_slug_or_path: "offline-flags".into(),
                payload: "Pass --offline in sandboxed runs.".into(),
                rationale: "No DNS".into(),
                gate_passed: true,
                gate_report: "ok".into(),
                melchior: NodeDecision::Accept,
                balthasar: NodeDecision::Accept,
                casper: NodeDecision::Accept,
                council_summary: "3/3".into(),
                token_delta: 8,
                snapshot_json: "[]".into(),
                created_at_epoch: 1,
            })
            .expect("insert gen");

        let p_on = eng.prepare_for_provider(oai, &store).expect("prep on");
        assert_eq!(p_on.system_prefix, orig_prefix);
        assert!(p_on
            .anchored_delta
            .as_deref()
            .unwrap_or("")
            .contains("<evolved_context>"));

        store.set_evolution_enabled(false).expect("mute");
        let p_off = eng.prepare_for_provider(oai, &store).expect("prep off");
        assert_eq!(p_off.system_prefix, orig_prefix);
        assert!(!p_off
            .anchored_delta
            .as_deref()
            .unwrap_or("")
            .contains("<evolved_context>"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn context_snapshot_export_and_restore_preserves_turns_and_resets_tool_maps() {
        let mut eng = ContextEngine::new("s-snap", snap(10));
        eng.push_turn(MessageRole::User, "first", None);
        eng.anchored.intent_and_constraints = "keep deterministic".into();
        let _ = eng.register_vendor_tool_id("gemini-api", "vendor_call_1");

        let exported = eng.export_snapshot();
        assert_eq!(exported.turns.len(), 1);
        assert_eq!(exported.next_turn_id, 2);

        let mut restored = ContextEngine::new("s-snap-2", snap(10));
        let _ = restored.register_vendor_tool_id("openai", "stale_vendor_call");
        restored.restore_snapshot(ContextSnapshot {
            next_turn_id: 0,
            ..exported.clone()
        });
        assert_eq!(restored.turns, exported.turns);
        assert_eq!(restored.anchored, exported.anchored);
        assert_eq!(
            restored.push_turn(MessageRole::Assistant, "second", None),
            2
        );
        assert_eq!(
            restored.vendor_tool_id_for("openai", "call_00000001"),
            "call_00000001"
        );
    }
}

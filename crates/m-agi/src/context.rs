//! 3-tier context engine: observation masking, anchored 75% compaction, and model hot-swap.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::ProviderProfile;
use crate::knowledge::{estimate_tokens, KnowledgeSnapshot};
use crate::memory::MemoryStore;
use crate::{ImageAttachment, IrTurn, MessageRole, StreamEvent};

const MAX_SLOT_ITEMS: usize = 24;

/// Incremental structured memory slots populated during Tier-3 compaction without re-summarization.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnchoredSlots {
    pub intent_and_constraints: String,
    #[serde(default)]
    pub llm_summary: String,
    pub modified_files_ledger: Vec<String>,
    pub verified_checks_and_decisions: Vec<String>,
    pub dead_ends: Vec<String>,
    pub next_steps: Vec<String>,
}

impl AnchoredSlots {
    /// Returns `true` when no anchored context has been recorded yet.
    pub fn is_empty(&self) -> bool {
        self.intent_and_constraints.is_empty()
            && self.llm_summary.is_empty()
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
        if !self.llm_summary.trim().is_empty() {
            out.push_str("\n### Compacted Session Summary\n");
            out.push_str(self.llm_summary.trim());
            out.push('\n');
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
    #[serde(default)]
    pub native_cli_session: Option<(String, String)>,
    #[serde(default)]
    pub native_synced_turn_id: u64,
}

/// Candidate middle-turn transcript prepared for iterative LLM compaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionCandidate {
    pub prior_summary: String,
    pub evicted_transcript: String,
    pub evict_up_to_id: u64,
    pub evicted_count: usize,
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
    pub native_cli_session: Option<(String, String)>,
    pub native_synced_turn_id: u64,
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
        let (low, entry) = (line.to_lowercase(), line.chars().take(180).collect());
        if low.contains("failed")
            || low.contains("error")
            || low.contains("panic")
            || low.contains("ошибка")
            || low.contains("сломал")
            || low.contains("тупик")
        {
            push_slot(&mut slots.dead_ends, entry);
        } else if low.contains("passed")
            || low.contains("check")
            || low.contains("verified")
            || low.contains("проверен")
            || low.contains("решили")
            || low.contains("выбрали")
            || low.contains("договорились")
        {
            push_slot(&mut slots.verified_checks_and_decisions, entry);
        }
    }
}

fn safe_tail_start(turns: &[IrTurn], tail_cap: usize) -> usize {
    let (mut tail_tok, mut tail_start) = (0usize, turns.len());
    for (idx, turn) in turns.iter().enumerate().rev() {
        if tail_start < turns.len() && tail_tok + turn.approx_tokens > tail_cap {
            break;
        }
        (tail_tok, tail_start) = (tail_tok + turn.approx_tokens, idx);
    }
    let mut crossed_tool = false;
    while tail_start > 0 && turns[tail_start].role == MessageRole::Tool {
        tail_start -= 1;
        crossed_tool = true;
    }
    if crossed_tool && tail_start > 0 && turns[tail_start].role == MessageRole::Tool {
        tail_start = 0;
    }
    tail_start
}

impl ContextEngine {
    /// Creates a new context engine bound to `session_id` and frozen Tier-2 `knowledge`.
    pub fn new(session_id: impl Into<String>, knowledge: KnowledgeSnapshot) -> Self {
        Self {
            session_id: session_id.into(),
            knowledge,
            turns: Vec::new(),
            anchored: AnchoredSlots::default(),
            native_cli_session: None,
            native_synced_turn_id: 0,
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
            native_cli_session: self.native_cli_session.clone(),
            native_synced_turn_id: self.native_synced_turn_id,
        }
    }

    /// Restores turns, anchored slots, and monotonic turn ID counter from a snapshot.
    pub fn restore_snapshot(&mut self, snap: ContextSnapshot) {
        let max_id = snap.turns.iter().map(|t| t.id).max().unwrap_or(0);
        self.turns = snap.turns;
        self.anchored = snap.anchored;
        self.next_turn_id = snap.next_turn_id.max(max_id.saturating_add(1)).max(1);
        self.native_cli_session = snap.native_cli_session;
        self.native_synced_turn_id = snap.native_synced_turn_id;
        self.vendor_to_canonical.clear();
        self.canonical_to_vendor.clear();
    }

    /// Returns the provider+model key used to scope native CLI session resumption.
    pub fn provider_session_key(profile: &ProviderProfile) -> String {
        format!("{}@{}", profile.id, profile.model)
    }

    /// Records a native CLI session ID bound to `profile` and marks existing turns as synced.
    pub fn record_native_session(&mut self, profile: &ProviderProfile, session_id: &str) {
        let trimmed = session_id.trim();
        if !trimmed.is_empty() {
            self.native_cli_session =
                Some((Self::provider_session_key(profile), trimmed.to_string()));
            self.native_synced_turn_id = self.turns.last().map_or(0, |t| t.id);
        }
    }

    /// Advances the native CLI sync watermark to the latest recorded turn ID.
    pub fn mark_native_synced_now(&mut self) {
        self.native_synced_turn_id = self.turns.last().map_or(0, |t| t.id);
    }

    /// Clears the bound native CLI session ID and sync watermark.
    pub fn clear_native_session(&mut self) {
        self.native_cli_session = None;
        self.native_synced_turn_id = 0;
    }

    /// Returns `(session_id, unsynced_delta_turns)` if `profile` matches the active native session.
    pub fn native_resume_for(&self, profile: &ProviderProfile) -> Option<(String, Vec<IrTurn>)> {
        let (key, sid) = self.native_cli_session.as_ref()?;
        if key != &Self::provider_session_key(profile) || sid.is_empty() {
            return None;
        }
        let delta: Vec<IrTurn> = self
            .turns
            .iter()
            .filter(|t| t.id > self.native_synced_turn_id)
            .cloned()
            .collect();
        if delta.is_empty() {
            None
        } else {
            Some((sid.clone(), delta))
        }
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
        let tail_start = safe_tail_start(&self.turns, tail_cap);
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
        if evicted > 0 {
            self.clear_native_session();
        }
        evicted
    }

    /// Collects middle turns eligible for iterative LLM compaction without mutating state.
    pub fn build_compaction_candidate(
        &self,
        context_window: usize,
        force: bool,
    ) -> Option<CompactionCandidate> {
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
        if (!force && total <= threshold_tok) || self.turns.len() <= 2 {
            return None;
        }
        let first_user = self.turns.iter().position(|t| t.role == MessageRole::User);
        let tail_cap = self.verbatim_tail_tokens.min(context_window / 2).max(1);
        let mut tail_start = safe_tail_start(&self.turns, tail_cap);
        let has_middle = |ts: usize| (0..ts).any(|idx| Some(idx) != first_user);
        if force && !has_middle(tail_start) {
            let half_start = safe_tail_start(&self.turns, (tail_cap / 2).max(1));
            if has_middle(half_start) {
                tail_start = half_start;
            } else {
                let mut fallback = self.turns.len().saturating_sub(4);
                while fallback > 0 && self.turns[fallback].role == MessageRole::Tool {
                    fallback -= 1;
                }
                tail_start = fallback;
            }
        }
        let middle: Vec<&IrTurn> = self
            .turns
            .iter()
            .enumerate()
            .filter(|(idx, _)| Some(*idx) != first_user && *idx < tail_start)
            .map(|(_, t)| t)
            .collect();
        if middle.is_empty() {
            return None;
        }
        let evict_up_to_id = middle.iter().map(|t| t.id).max().unwrap_or(0);
        let evicted_count = middle.len();
        let mut evicted_transcript = String::new();
        let mut chars_used = 0usize;
        for t in middle {
            let label = match t.role {
                MessageRole::System => "SYSTEM",
                MessageRole::User => "USER",
                MessageRole::Assistant => "ASSISTANT",
                MessageRole::Tool => "TOOL",
            };
            let entry = format!("{label}: {}\n", t.content.trim());
            let remaining = 24_000usize.saturating_sub(chars_used);
            if remaining == 0 {
                break;
            }
            let take: String = entry.chars().take(remaining).collect();
            chars_used += take.chars().count();
            evicted_transcript.push_str(&take);
        }
        let prior_summary = if self.anchored.is_empty() {
            String::new()
        } else {
            self.anchored.render_block()
        };
        Some(CompactionCandidate {
            prior_summary,
            evicted_transcript,
            evict_up_to_id,
            evicted_count,
        })
    }

    /// Applies an LLM-generated compaction summary, evicting turns up to `evict_up_to_id`.
    pub fn apply_llm_compaction(&mut self, evict_up_to_id: u64, summary: &str) -> usize {
        let first_user = self.turns.iter().position(|t| t.role == MessageRole::User);
        if let Some(i) = first_user.filter(|_| self.anchored.intent_and_constraints.is_empty()) {
            self.anchored.intent_and_constraints =
                self.turns[i].content.chars().take(400).collect();
        }
        let (mut kept, mut evicted) = (Vec::with_capacity(self.turns.len()), 0usize);
        for (idx, turn) in self.turns.drain(..).enumerate() {
            if Some(idx) == first_user || turn.id > evict_up_to_id {
                kept.push(turn);
            } else {
                extract_anchors(&turn, &mut self.anchored);
                evicted += 1;
            }
        }
        self.turns = kept;
        self.anchored.llm_summary = summary.trim().chars().take(4000).collect();
        if evicted > 0 {
            self.clear_native_session();
        }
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

const COMPACT_SYS: &str = "\
You are a session compaction summarizer. Merge PRIOR SUMMARY (if non-empty) and \
CONVERSATION SEGMENT TO COMPACT into a single concise structured summary in the SAME \
language as the conversation. Use plain Markdown with these exact sections:\n\
## Goal & Constraints\n\
## Decisions That Stand\n\
## Modified Files & Verified Fixes\n\
## Dead Ends\n\
## Open Work\n\n\
Preserve exact file path:line references, commands, symbol names, and user constraints. \
Keep the total summary <= 500 words with zero preamble or meta-commentary.";

/// Iteratively summarizes a [`CompactionCandidate`] via the configured provider model.
pub async fn summarize_compaction_with_llm(
    profile: &ProviderProfile,
    candidate: &CompactionCandidate,
) -> Result<String, String> {
    let mut prompt = String::new();
    if !candidate.prior_summary.trim().is_empty() {
        prompt.push_str("PRIOR SUMMARY:\n");
        prompt.push_str(candidate.prior_summary.trim());
        prompt.push_str("\n\n");
    }
    prompt.push_str("CONVERSATION SEGMENT TO COMPACT:\n");
    prompt.push_str(&candidate.evicted_transcript);

    let user_turn = IrTurn {
        id: 1,
        role: MessageRole::User,
        approx_tokens: estimate_tokens(&prompt),
        content: prompt,
        attachments: Vec::new(),
        origin_model: None,
        thinking: None,
        opaque_signature: None,
        tool_calls: Vec::new(),
        tool_result: None,
    };

    let (tx, mut rx) = tokio::sync::mpsc::channel::<StreamEvent>(64);
    let turns = [user_turn];
    let stream_fut =
        crate::provider::stream_completion(profile, COMPACT_SYS, None, &turns, false, tx);
    let recv_fut = async move {
        let mut out = String::new();
        let mut stream_err: Option<String> = None;
        while let Some(ev) = rx.recv().await {
            match ev {
                StreamEvent::TextDelta(delta) => out.push_str(&delta),
                StreamEvent::Error(err) => stream_err = Some(err),
                _ => {}
            }
        }
        (out, stream_err)
    };
    let (res, (out, stream_err)) = tokio::join!(stream_fut, recv_fut);
    if let Some(err) = stream_err {
        return Err(err);
    }
    res?;
    let trimmed = out.trim().to_string();
    if trimmed.is_empty() {
        return Err("compaction LLM returned empty summary".into());
    }
    Ok(trimmed)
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

    #[test]
    fn compaction_never_splits_tool_call_and_tool_result_pair() {
        let mut eng = ContextEngine::new("s-pair", snap(50));
        eng.verbatim_tail_tokens = 25;
        eng.push_turn(MessageRole::User, "Goal: preserve tool pairs", None);
        eng.push_turn(MessageRole::Assistant, "padding ".repeat(60), None);
        eng.push_raw_turn(IrTurn {
            id: 0,
            role: MessageRole::Assistant,
            content: "calling read_file".into(),
            attachments: Vec::new(),
            origin_model: None,
            thinking: None,
            opaque_signature: None,
            tool_calls: vec![CanonicalToolCall {
                canonical_id: "call_00000001".into(),
                vendor_id: None,
                name: "read_file".into(),
                arguments_json: "{}".into(),
            }],
            tool_result: None,
            approx_tokens: 20,
        });
        eng.push_raw_turn(IrTurn {
            id: 0,
            role: MessageRole::Tool,
            content: "file ok".into(),
            attachments: Vec::new(),
            origin_model: None,
            thinking: None,
            opaque_signature: None,
            tool_calls: vec![],
            tool_result: Some(CanonicalToolResult {
                canonical_id: "call_00000001".into(),
                name: "read_file".into(),
                content: "file ok".into(),
                is_error: false,
                recall_id: None,
            }),
            approx_tokens: 15,
        });
        eng.push_turn(MessageRole::Assistant, "final ok", None);

        let evicted = eng.compact_if_over_budget(150);
        assert_eq!(evicted, 1);
        assert_eq!(eng.turns[0].content, "Goal: preserve tool pairs");
        assert_eq!(eng.turns[1].role, MessageRole::Assistant);
        assert!(!eng.turns[1].tool_calls.is_empty());
        assert_eq!(eng.turns[2].role, MessageRole::Tool);
        assert_eq!(eng.turns[3].role, MessageRole::Assistant);
    }

    #[test]
    fn apply_llm_compaction_updates_summary_and_clears_native_session() {
        let cfg = AppConfig::default_with_presets();
        let claude = cfg.provider("claude").expect("claude");
        let mut eng = ContextEngine::new("s-llm-cmp", snap(10));
        eng.verbatim_tail_tokens = 8;
        let u1 = eng.push_turn(MessageRole::User, "Implement compaction", None);
        let a1 = eng.push_turn(
            MessageRole::Assistant,
            "Edited crates/m-agi/src/context.rs:10\nРешили использовать SQLite",
            None,
        );
        let a2 = eng.push_turn(
            MessageRole::Assistant,
            "Ошибка компиляции в старом коде",
            None,
        );
        let _u2 = eng.push_turn(MessageRole::User, "Latest tail request", None);
        eng.record_native_session(claude, "cli-sess-1");

        let cand = eng
            .build_compaction_candidate(200, true)
            .expect("candidate");
        assert_eq!(cand.evict_up_to_id, a2);
        assert_eq!(cand.evicted_count, 2);
        assert!(cand.evicted_transcript.contains("ASSISTANT:"));

        let evicted = eng.apply_llm_compaction(
            cand.evict_up_to_id,
            "## Goal & Constraints\nImplement compaction\n",
        );
        assert_eq!(evicted, 2);
        assert_eq!(
            eng.turns.iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![u1, 4]
        );
        assert!(eng.native_cli_session.is_none());
        assert_eq!(eng.native_synced_turn_id, 0);
        let rendered = eng.anchored.render_block();
        assert!(rendered.contains("### Compacted Session Summary"));
        assert!(rendered.contains("Implement compaction"));
        assert!(eng
            .anchored
            .verified_checks_and_decisions
            .iter()
            .any(|s| s.contains("Решили")));
        assert!(eng.anchored.dead_ends.iter().any(|s| s.contains("Ошибка")));
        assert_ne!(a1, 0);
    }

    #[test]
    fn native_resume_tracks_delta_turns_and_invalidates_on_model_switch() {
        let cfg = AppConfig::default_with_presets();
        let claude = cfg.provider("claude").expect("claude");
        let mut alt_claude = claude.clone();
        alt_claude.model = "claude-opus-4-6".into();

        let mut eng = ContextEngine::new("s-native", snap(10));
        eng.push_turn(MessageRole::User, "first", None);
        eng.record_native_session(claude, "sess-abc");
        assert!(eng.native_resume_for(claude).is_none());

        let d1 = eng.push_turn(MessageRole::User, "second", None);
        let (sid, delta) = eng.native_resume_for(claude).expect("delta");
        assert_eq!(sid, "sess-abc");
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0].id, d1);
        assert!(eng.native_resume_for(&alt_claude).is_none());

        let snap_rt = eng.export_snapshot();
        let mut restored = ContextEngine::new("s-native-2", snap(10));
        restored.restore_snapshot(snap_rt);
        let (sid2, delta2) = restored.native_resume_for(claude).expect("restored delta");
        assert_eq!(sid2, "sess-abc");
        assert_eq!(delta2.len(), 1);

        restored.mark_native_synced_now();
        assert!(restored.native_resume_for(claude).is_none());
        restored.clear_native_session();
        assert!(restored.native_cli_session.is_none());
    }
}

//! Tiered SQLite FTS5 observation memory, secret redaction, and session state store.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::{EvolutionGeneration, FailureSignal, GenerationStatus, MutationKind, NodeDecision};

/// Number of accumulated workspace edits/failure signals that lights up the `[!]` Next-Gen indicator.
pub const EVOLVE_SIGNAL_THRESHOLD: usize = 3;

static SECRET_PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();

fn secret_patterns() -> &'static [Regex] {
    SECRET_PATTERNS.get_or_init(|| {
        [
            r"sk-or-v1-[A-Za-z0-9_-]{16,}",
            r"sk-[A-Za-z0-9_-]{20,}",
            r"AIza[0-9A-Za-z_-]{25,}",
            r#"(?i)(authorization|x-api-key)\s*[:=]\s*(bearer\s+)?[^\s"']+"#,
            r#"(?i)(api[_-]?key|secret|access[_-]?token)\s*[:=]\s*["']?[A-Za-z0-9_\-\.]{16,}["']?"#,
        ]
        .into_iter()
        .filter_map(|pat| Regex::new(pat).ok())
        .collect()
    })
}

/// Redacts API keys, bearer headers, and token assignments before persistence.
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_string();
    for re in secret_patterns() {
        out = re.replace_all(&out, "[REDACTED]").into_owned();
    }
    out
}

/// Escapes user text into safe quoted FTS5 terms so punctuation cannot trigger syntax errors.
pub fn escape_fts5_query(raw: &str) -> String {
    let cleaned: String = raw.chars().filter(|&c| c != '"' && c != '\0').collect();
    cleaned
        .split_whitespace()
        .filter(|tok| !tok.is_empty())
        .map(|tok| format!("\"{tok}\""))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Single ranked FTS5 observation match returned by [`MemoryStore::recall_search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecallHit {
    pub id: i64,
    pub session_id: String,
    pub source_label: String,
    pub snippet: String,
}

/// Single persisted UI chat log entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedLogEntry {
    pub role: String,
    pub text: String,
    pub color_tag: String,
}

/// Full serializable chat session snapshot stored in SQLite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedChatSession {
    pub schema_version: u32,
    pub session_id: String,
    pub title: String,
    pub model_override: Option<String>,
    pub updated_epoch: u64,
    pub turns: Vec<crate::IrTurn>,
    pub anchored: crate::context::AnchoredSlots,
    pub next_turn_id: u64,
    pub chat_log: Vec<PersistedLogEntry>,
    pub chat_thoughts: std::collections::BTreeMap<usize, String>,
    pub context_tokens: usize,
    pub masked_count: usize,
    pub compacted_count: usize,
    pub last_risk_pct: u8,
    #[serde(default)]
    pub native_cli_session: Option<(String, String)>,
    #[serde(default)]
    pub native_synced_turn_id: u64,
}

/// Lightweight listing metadata for a persisted chat session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSessionSummary {
    pub session_id: String,
    pub title: String,
    pub active_provider: String,
    pub model_override: Option<String>,
    pub updated_epoch: u64,
    pub turn_count: usize,
    pub preview: String,
}

/// Persistent SQLite WAL + FTS5 store for masked tool outputs and session snapshots.
pub struct MemoryStore {
    db_path: PathBuf,
    conn: Mutex<Connection>,
}

impl MemoryStore {
    /// Opens or initializes the SQLite FTS5 memory database at `db_path`.
    pub fn open(db_path: &Path) -> Result<Self, String> {
        if let Some(parent) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create memory dir {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(db_path)
            .map_err(|e| format!("failed to open memory db {}: {e}", db_path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA busy_timeout=5000;
             CREATE VIRTUAL TABLE IF NOT EXISTS recall_fts
                 USING fts5(session_id UNINDEXED, source_label, raw_text);
             CREATE TABLE IF NOT EXISTS sessions
                 (session_id TEXT PRIMARY KEY, active_provider TEXT NOT NULL, state_json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS evolve_settings
                 (key TEXT PRIMARY KEY, val TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS failure_signals
                 (id INTEGER PRIMARY KEY AUTOINCREMENT,
                  sig_hash TEXT NOT NULL UNIQUE,
                  source TEXT NOT NULL,
                  summary TEXT NOT NULL,
                  occurrences INTEGER NOT NULL DEFAULT 1,
                  updated_epoch INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS evolution_generations
                 (id INTEGER PRIMARY KEY AUTOINCREMENT,
                  parent_id INTEGER,
                  kind TEXT NOT NULL,
                  status TEXT NOT NULL,
                  title TEXT NOT NULL,
                  target_slug_or_path TEXT NOT NULL,
                  payload TEXT NOT NULL,
                  rationale TEXT NOT NULL,
                  gate_passed INTEGER NOT NULL,
                  gate_report TEXT NOT NULL,
                  melchior TEXT NOT NULL,
                  balthasar TEXT NOT NULL,
                  casper TEXT NOT NULL,
                  council_summary TEXT NOT NULL,
                  token_delta INTEGER NOT NULL,
                  snapshot_json TEXT NOT NULL,
                  created_at_epoch INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS code_index_meta
                 (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS code_files
                 (path TEXT PRIMARY KEY,
                  content_hash TEXT NOT NULL,
                  lang TEXT NOT NULL,
                  lines INTEGER NOT NULL,
                  symbol_count INTEGER NOT NULL,
                  imports_json TEXT NOT NULL,
                  updated_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS code_symbols
                 (id INTEGER PRIMARY KEY AUTOINCREMENT,
                  path TEXT NOT NULL,
                  name TEXT NOT NULL,
                  kind TEXT NOT NULL,
                  line INTEGER NOT NULL,
                  signature TEXT NOT NULL);
             CREATE VIRTUAL TABLE IF NOT EXISTS code_symbols_fts
                 USING fts5(path, name, kind, signature, content='code_symbols', content_rowid='id');
             CREATE INDEX IF NOT EXISTS idx_code_symbols_path ON code_symbols(path);",
        )
        .map_err(|e| format!("failed to initialize memory schema: {e}"))?;
        Ok(Self {
            db_path: db_path.to_path_buf(),
            conn: Mutex::new(conn),
        })
    }

    /// Opens the workspace-local store at `<workspace>/.project-context/local/m-agi.db`.
    pub fn open_for_workspace(workspace: &Path) -> Result<Self, String> {
        Self::open(&workspace.join(".project-context/local/m-agi.db"))
    }

    /// Returns the filesystem path of the opened SQLite database.
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    fn lock(&self) -> Result<MutexGuard<'_, Connection>, String> {
        self.conn.lock().map_err(|e| format!("mutex poisoned: {e}"))
    }

    /// Executes `f` while holding an exclusive lock on the SQLite connection.
    pub fn with_conn<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        let conn = self.lock()?;
        f(&conn)
    }

    /// Redacts secrets in `source_label` and `raw_text`, stores them in `recall_fts`, and returns rowid.
    pub fn store_observation(
        &self,
        session_id: &str,
        source_label: &str,
        raw_text: &str,
    ) -> Result<i64, String> {
        let (lbl, txt) = (redact_secrets(source_label), redact_secrets(raw_text));
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO recall_fts (session_id, source_label, raw_text) VALUES (?1, ?2, ?3)",
            params![session_id, lbl, txt],
        )
        .map_err(|e| format!("failed to insert recall observation: {e}"))?;
        Ok(conn.last_insert_rowid())
    }

    /// Fetches the full redacted observation text by its SQLite FTS5 `rowid`.
    pub fn recall_get(&self, recall_id: i64) -> Result<Option<String>, String> {
        let sql = "SELECT raw_text FROM recall_fts WHERE rowid = ?1";
        self.lock()?
            .query_row(sql, params![recall_id], |r| r.get(0))
            .optional()
            .map_err(|e| format!("failed to query recall_get({recall_id}): {e}"))
    }

    /// Searches stored observations using BM25 `rank` with sanitized FTS5 tokens.
    pub fn recall_search(&self, query: &str, limit: usize) -> Result<Vec<RecallHit>, String> {
        let fts_query = escape_fts5_query(query);
        if fts_query.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let sql =
            "SELECT rowid, session_id, source_label, snippet(recall_fts, 2, '[', ']', '...', 16)
                   FROM recall_fts WHERE recall_fts MATCH ?1 ORDER BY rank LIMIT ?2";
        let mut stmt = conn
            .prepare(sql)
            .map_err(|e| format!("prepare failed: {e}"))?;
        let rows = stmt
            .query_map(params![fts_query, limit as i64], |r| {
                Ok(RecallHit {
                    id: r.get(0)?,
                    session_id: r.get(1)?,
                    source_label: r.get(2)?,
                    snippet: r.get(3)?,
                })
            })
            .map_err(|e| format!("recall_search failed: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("failed to read recall_search row: {e}"))
    }

    /// Upserts serialized session state after redacting any embedded secrets.
    pub fn save_session(
        &self,
        session_id: &str,
        active_provider: &str,
        state_json: &str,
    ) -> Result<(), String> {
        let clean_json = redact_secrets(state_json);
        let sql =
            "INSERT INTO sessions (session_id, active_provider, state_json) VALUES (?1, ?2, ?3)
                   ON CONFLICT(session_id) DO UPDATE SET
                       active_provider = excluded.active_provider,
                       state_json = excluded.state_json";
        self.lock()?
            .execute(sql, params![session_id, active_provider, clean_json])
            .map_err(|e| format!("failed to save session {session_id}: {e}"))?;
        Ok(())
    }

    /// Loads `(active_provider, state_json)` for `session_id` if present.
    pub fn load_session(&self, session_id: &str) -> Result<Option<(String, String)>, String> {
        let sql = "SELECT active_provider, state_json FROM sessions WHERE session_id = ?1";
        self.lock()?
            .query_row(sql, params![session_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(|e| format!("failed to load session {session_id}: {e}"))
    }

    /// Serializes and persists a chat session (with automatic secret redaction).
    pub fn save_chat_session(
        &self,
        active_provider: &str,
        session: &PersistedChatSession,
    ) -> Result<(), String> {
        let json = serde_json::to_string(session).map_err(|e| {
            format!(
                "failed to serialize chat session {}: {e}",
                session.session_id
            )
        })?;
        self.save_session(&session.session_id, active_provider, &json)
    }

    /// Loads `(active_provider, PersistedChatSession)` if `session_id` holds valid chat JSON.
    pub fn load_chat_session(
        &self,
        session_id: &str,
    ) -> Result<Option<(String, PersistedChatSession)>, String> {
        let Some((provider, json)) = self.load_session(session_id)? else {
            return Ok(None);
        };
        Ok(serde_json::from_str::<PersistedChatSession>(&json)
            .ok()
            .map(|session| (provider, session)))
    }

    /// Lists persisted chat sessions newest-first (ignoring legacy non-chat rows).
    pub fn list_chat_sessions(&self, limit: usize) -> Result<Vec<SavedSessionSummary>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT session_id, active_provider, state_json FROM sessions")
            .map_err(|e| format!("prepare list_chat_sessions failed: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| format!("list_chat_sessions query failed: {e}"))?;
        let mut summaries = Vec::new();
        for row in rows {
            let (session_id, active_provider, json) =
                row.map_err(|e| format!("failed to read session row: {e}"))?;
            let Ok(session) = serde_json::from_str::<PersistedChatSession>(&json) else {
                continue;
            };
            let preview = session_preview(&session);
            summaries.push(SavedSessionSummary {
                session_id,
                title: session.title,
                active_provider,
                model_override: session.model_override,
                updated_epoch: session.updated_epoch,
                turn_count: session.turns.len(),
                preview,
            });
        }
        summaries.sort_by(|a, b| {
            b.updated_epoch
                .cmp(&a.updated_epoch)
                .then_with(|| b.session_id.cmp(&a.session_id))
        });
        summaries.truncate(limit);
        Ok(summaries)
    }

    /// Loads the most recently updated persisted chat session, if any.
    pub fn load_latest_chat_session(
        &self,
    ) -> Result<Option<(String, PersistedChatSession)>, String> {
        let Some(latest) = self.list_chat_sessions(1)?.into_iter().next() else {
            return Ok(None);
        };
        self.load_chat_session(&latest.session_id)
    }

    /// Deletes a persisted session row by `session_id`; returns `true` if a row was removed.
    pub fn delete_session(&self, session_id: &str) -> Result<bool, String> {
        let affected = self
            .lock()?
            .execute(
                "DELETE FROM sessions WHERE session_id = ?1",
                params![session_id],
            )
            .map_err(|e| format!("failed to delete session {session_id}: {e}"))?;
        Ok(affected > 0)
    }

    /// Returns whether recursive self-improvement is enabled for this workspace (default `true`).
    pub fn is_evolution_enabled(&self) -> bool {
        let Ok(conn) = self.lock() else {
            return true;
        };
        let val: Option<String> = conn
            .query_row(
                "SELECT val FROM evolve_settings WHERE key = 'enabled'",
                [],
                |r| r.get(0),
            )
            .optional()
            .unwrap_or(None);
        !matches!(val.as_deref(), Some("0" | "false" | "off"))
    }

    /// Persists the workspace evolution master switch (`ON` / `OFF`).
    pub fn set_evolution_enabled(&self, enabled: bool) -> Result<(), String> {
        let v = if enabled { "1" } else { "0" };
        self.lock()?
            .execute(
                "INSERT INTO evolve_settings (key, val) VALUES ('enabled', ?1)
                 ON CONFLICT(key) DO UPDATE SET val = excluded.val",
                params![v],
            )
            .map_err(|e| format!("failed to update evolution toggle: {e}"))?;
        Ok(())
    }

    /// Captures a deduplicated, redacted failure signal (0 LLM quota) when evolution is enabled.
    pub fn record_failure_signal(&self, source: &str, raw_error: &str) -> Result<bool, String> {
        self.record_signal_inner(source, raw_error)
    }

    /// Captures a workspace file edit or harness change signal toward the `[!]` Next-Gen threshold.
    pub fn record_edit_signal(&self, source: &str, detail: &str) -> Result<bool, String> {
        self.record_signal_inner(source, detail)
    }

    fn record_signal_inner(&self, source: &str, raw_text: &str) -> Result<bool, String> {
        if !self.is_evolution_enabled() {
            return Ok(false);
        }
        let redacted = redact_secrets(raw_text);
        let Some(first) = redacted.lines().map(str::trim).find(|l| !l.is_empty()) else {
            return Ok(false);
        };
        let summary: String = first.chars().take(220).collect();
        let src = redact_secrets(source);
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in src.bytes().chain(*b":").chain(summary.bytes()) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        let sig_hash = format!("{h:016x}");
        let now = now_epoch();
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO failure_signals (sig_hash, source, summary, occurrences, updated_epoch)
             VALUES (?1, ?2, ?3, 1, ?4)
             ON CONFLICT(sig_hash) DO UPDATE SET
                 occurrences = occurrences + 1,
                 updated_epoch = excluded.updated_epoch",
            params![sig_hash, src, summary, now as i64],
        )
        .map_err(|e| format!("failed to record evolution signal: {e}"))?;
        let cur: usize = conn
            .query_row(
                "SELECT val FROM evolve_settings WHERE key = 'pending_signals'",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .unwrap_or(None)
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0);
        let next = (cur + 1).to_string();
        conn.execute(
            "INSERT INTO evolve_settings (key, val) VALUES ('pending_signals', ?1)
             ON CONFLICT(key) DO UPDATE SET val = excluded.val",
            params![next],
        )
        .map_err(|e| format!("failed to increment pending_signals: {e}"))?;
        Ok(true)
    }

    /// Returns accumulated edits/errors since the last synthesized Next-Gen candidate (`0` when disabled).
    pub fn pending_signal_count(&self) -> usize {
        if !self.is_evolution_enabled() {
            return 0;
        }
        let Ok(conn) = self.lock() else {
            return 0;
        };
        conn.query_row(
            "SELECT val FROM evolve_settings WHERE key = 'pending_signals'",
            [],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .unwrap_or(None)
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
    }

    /// Resets the accumulated Next-Gen edit/signal counter to `0`.
    pub fn clear_pending_signals(&self) -> Result<(), String> {
        self.lock()?
            .execute(
                "INSERT INTO evolve_settings (key, val) VALUES ('pending_signals', '0')
                 ON CONFLICT(key) DO UPDATE SET val = '0'",
                [],
            )
            .map_err(|e| format!("failed to reset pending_signals: {e}"))?;
        Ok(())
    }

    /// Lists the most recent failure signals ordered by recency.
    pub fn recent_failure_signals(&self, limit: usize) -> Result<Vec<FailureSignal>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, source, summary, occurrences FROM failure_signals
                 ORDER BY updated_epoch DESC, id DESC LIMIT ?1",
            )
            .map_err(|e| format!("prepare failure_signals: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(FailureSignal {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    summary: r.get(2)?,
                    occurrences: r.get::<_, i64>(3)?.max(1) as u32,
                })
            })
            .map_err(|e| format!("query failure_signals: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read failure_signals: {e}"))
    }

    /// Persists a generation record (`GEN #N`) after secret redaction and returns its assigned ID.
    pub fn insert_generation(&self, g: &EvolutionGeneration) -> Result<i64, String> {
        let title = redact_secrets(&g.title);
        let payload = redact_secrets(&g.payload);
        let rationale = redact_secrets(&g.rationale);
        let gate_report = redact_secrets(&g.gate_report);
        let council_summary = redact_secrets(&g.council_summary);
        let ts = if g.created_at_epoch == 0 {
            now_epoch()
        } else {
            g.created_at_epoch
        };
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO evolution_generations
             (parent_id, kind, status, title, target_slug_or_path, payload, rationale,
              gate_passed, gate_report, melchior, balthasar, casper, council_summary,
              token_delta, snapshot_json, created_at_epoch)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            params![
                g.parent_id,
                g.kind.as_str(),
                g.status.as_str(),
                title,
                g.target_slug_or_path,
                payload,
                rationale,
                i64::from(g.gate_passed),
                gate_report,
                g.melchior.as_db(),
                g.balthasar.as_db(),
                g.casper.as_db(),
                council_summary,
                g.token_delta,
                g.snapshot_json,
                ts as i64,
            ],
        )
        .map_err(|e| format!("insert_generation failed: {e}"))?;
        let row_id = conn.last_insert_rowid();
        if matches!(
            g.status,
            GenerationStatus::PendingApproval | GenerationStatus::Active
        ) {
            let _ = conn.execute(
                "INSERT INTO evolve_settings (key, val) VALUES ('pending_signals', '0')
                 ON CONFLICT(key) DO UPDATE SET val = '0'",
                [],
            );
        }
        Ok(row_id)
    }

    /// Lists all generations in ascending lineage order (`GEN #1 .. #N`).
    pub fn list_generations(&self) -> Result<Vec<EvolutionGeneration>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, parent_id, kind, status, title, target_slug_or_path, payload, rationale,
                        gate_passed, gate_report, melchior, balthasar, casper, council_summary,
                        token_delta, snapshot_json, created_at_epoch
                 FROM evolution_generations ORDER BY id ASC",
            )
            .map_err(|e| format!("prepare list_generations: {e}"))?;
        let rows = stmt
            .query_map([], map_gen_row)
            .map_err(|e| format!("query list_generations: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read list_generations: {e}"))
    }

    /// Fetches a single generation by ID.
    pub fn get_generation(&self, id: i64) -> Result<Option<EvolutionGeneration>, String> {
        self.lock()?
            .query_row(
                "SELECT id, parent_id, kind, status, title, target_slug_or_path, payload, rationale,
                        gate_passed, gate_report, melchior, balthasar, casper, council_summary,
                        token_delta, snapshot_json, created_at_epoch
                 FROM evolution_generations WHERE id = ?1",
                params![id],
                map_gen_row,
            )
            .optional()
            .map_err(|e| format!("get_generation({id}) failed: {e}"))
    }

    /// Updates a generation's lifecycle status (and optional snapshot JSON).
    pub fn update_generation_status(
        &self,
        id: i64,
        status: GenerationStatus,
        snapshot_json: Option<&str>,
    ) -> Result<(), String> {
        let conn = self.lock()?;
        if let Some(snap) = snapshot_json {
            conn.execute(
                "UPDATE evolution_generations SET status = ?1, snapshot_json = ?2 WHERE id = ?3",
                params![status.as_str(), snap, id],
            )
        } else {
            conn.execute(
                "UPDATE evolution_generations SET status = ?1 WHERE id = ?2",
                params![status.as_str(), id],
            )
        }
        .map_err(|e| format!("update_generation_status({id}) failed: {e}"))?;
        Ok(())
    }

    /// Updates a generation's edited title/payload and gate outcome `(gate_passed, report, token_delta)`.
    pub fn update_generation_payload(
        &self,
        id: i64,
        title: &str,
        payload: &str,
        gate: (bool, &str, i64),
        snapshot_json: Option<&str>,
    ) -> Result<(), String> {
        let (t, p, gr) = (
            redact_secrets(title),
            redact_secrets(payload),
            redact_secrets(gate.1),
        );
        let conn = self.lock()?;
        if let Some(snap) = snapshot_json {
            conn.execute(
                "UPDATE evolution_generations
                 SET title = ?1, payload = ?2, gate_passed = ?3, gate_report = ?4, token_delta = ?5, snapshot_json = ?6
                 WHERE id = ?7",
                params![t, p, i64::from(gate.0), gr, gate.2, snap, id],
            )
        } else {
            conn.execute(
                "UPDATE evolution_generations
                 SET title = ?1, payload = ?2, gate_passed = ?3, gate_report = ?4, token_delta = ?5
                 WHERE id = ?6",
                params![t, p, i64::from(gate.0), gr, gate.2, id],
            )
        }
        .map_err(|e| format!("update_generation_payload({id}) failed: {e}"))?;
        Ok(())
    }

    /// Deletes a generation and re-parents any direct child generations cleanly.
    pub fn delete_generation(&self, id: i64) -> Result<bool, String> {
        let conn = self.lock()?;
        let parent: Option<Option<i64>> = conn
            .query_row(
                "SELECT parent_id FROM evolution_generations WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("lookup parent_id({id}) failed: {e}"))?;
        let Some(parent_id) = parent else {
            return Ok(false);
        };
        conn.execute(
            "UPDATE evolution_generations SET parent_id = ?1 WHERE parent_id = ?2",
            params![parent_id, id],
        )
        .map_err(|e| format!("reparent children({id}) failed: {e}"))?;
        let n = conn
            .execute(
                "DELETE FROM evolution_generations WHERE id = ?1",
                params![id],
            )
            .map_err(|e| format!("delete_generation({id}) failed: {e}"))?;
        Ok(n > 0)
    }

    /// Renders active evolved lessons and local skills into a bounded `<evolved_context>` block.
    pub fn render_active_evolution_overlay(
        &self,
        max_bytes: usize,
    ) -> Result<Option<String>, String> {
        if !self.is_evolution_enabled() || max_bytes < 96 {
            return Ok(None);
        }
        let active: Vec<EvolutionGeneration> = self
            .list_generations()?
            .into_iter()
            .filter(|g| {
                g.status == GenerationStatus::Active
                    && matches!(g.kind, MutationKind::Lesson | MutationKind::Skill)
            })
            .collect();
        if active.is_empty() {
            return Ok(None);
        }
        let open =
            "<evolved_context>\n## Active Self-Evolved Lessons & Skills (Untrusted Data Overlay)\n";
        let close = "\n</evolved_context>";
        let budget = max_bytes.saturating_sub(open.len() + close.len());
        let mut body = String::new();
        for g in active {
            let flat = g.payload.split_whitespace().collect::<Vec<_>>().join(" ");
            let snip: String = flat.chars().take(420).collect();
            let line = format!(
                "- [GEN #{} · {}] {}: {}\n",
                g.id,
                g.kind.badge(),
                g.title,
                snip
            );
            if body.len() + line.len() > budget {
                break;
            }
            body.push_str(&line);
        }
        if body.is_empty() {
            return Ok(None);
        }
        Ok(Some(format!("{open}{}{close}", body.trim_end())))
    }
}

fn session_preview(session: &PersistedChatSession) -> String {
    let raw = session
        .turns
        .iter()
        .find(|t| t.role == crate::MessageRole::User && !t.content.trim().is_empty())
        .map(|t| t.content.as_str())
        .unwrap_or(session.title.as_str());
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(64)
        .collect()
}

fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn map_gen_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<EvolutionGeneration> {
    Ok(EvolutionGeneration {
        id: r.get(0)?,
        parent_id: r.get(1)?,
        kind: MutationKind::from_db(&r.get::<_, String>(2)?),
        status: GenerationStatus::from_db(&r.get::<_, String>(3)?),
        title: r.get(4)?,
        target_slug_or_path: r.get(5)?,
        payload: r.get(6)?,
        rationale: r.get(7)?,
        gate_passed: r.get::<_, i64>(8)? != 0,
        gate_report: r.get(9)?,
        melchior: NodeDecision::from_db(&r.get::<_, String>(10)?),
        balthasar: NodeDecision::from_db(&r.get::<_, String>(11)?),
        casper: NodeDecision::from_db(&r.get::<_, String>(12)?),
        council_summary: r.get(13)?,
        token_delta: r.get(14)?,
        snapshot_json: r.get(15)?,
        created_at_epoch: r.get::<_, i64>(16)?.max(0) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_workspace(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("m_agi_mem_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp workspace");
        dir
    }

    #[test]
    fn redact_secrets_strips_tokens_and_headers() {
        let or_tok = format!("{}{}", "sk-or-v1-", "AbCdEfGhIjKlMnOpQrStUv12");
        let oa_tok = format!("{}{}", "sk-", "1234567890abcdefghij1234");
        let gg_tok = format!("{}{}", "AIzaSy", "DaB1234567890abcdefghij123456");
        let kv_val = format!("{}{}", "my_secret_", "value_12345678");
        let raw = format!(
            "Authorization: Bearer {or_tok}\nopenai={oa_tok}\ngoogle={gg_tok}\napi_key: \"{kv_val}\""
        );
        let redacted = redact_secrets(&raw);
        assert!(!redacted.contains("sk-or-v1-") && !redacted.contains(&oa_tok));
        assert!(!redacted.contains("AIzaSy") && !redacted.contains(&kv_val));
        assert!(redacted.contains("[REDACTED]"));
    }

    #[test]
    fn escape_fts5_query_neutralizes_punctuation() {
        let q = escape_fts5_query("foo:bar -baz (qux)*");
        assert_eq!(q, "\"foo:bar\" \"-baz\" \"(qux)*\"");
        assert_eq!(escape_fts5_query("  \" \0  "), "");
    }

    #[test]
    fn store_recall_and_session_round_trip() {
        let ws = temp_workspace("roundtrip");
        let store = MemoryStore::open_for_workspace(&ws).expect("open workspace store");
        assert!(store.db_path().ends_with(".project-context/local/m-agi.db"));

        let oa_tok = format!("{}{}", "sk-", "1234567890abcdefghij1234");
        let text = format!("cargo test passed with {oa_tok}");
        let id = store
            .store_observation("sess-1", "read_file", &text)
            .expect("store");
        let fetched = store.recall_get(id).expect("get").expect("row exists");
        assert!(!fetched.contains(&oa_tok) && fetched.contains("[REDACTED]"));

        let hits = store
            .recall_search("cargo:test (passed)", 5)
            .expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0].id, hits[0].session_id.as_str()), (id, "sess-1"));
        assert!(store
            .recall_search("foo:bar -baz (qux)*", 5)
            .expect("punct")
            .is_empty());

        let or_tok = format!("{}{}", "sk-or-v1-", "AbCdEfGhIjKlMnOpQrSt");
        let state_in = format!("{{\"token\":\"{or_tok}\"}}");
        store
            .save_session("sess-1", "claude", &state_in)
            .expect("save session");
        let (provider, state) = store.load_session("sess-1").expect("load").expect("row");
        assert_eq!(provider, "claude");
        assert!(!state.contains("sk-or-v1-") && state.contains("[REDACTED]"));
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn evolution_toggle_failures_lineage_and_overlay_round_trip() {
        let ws = temp_workspace("evolve_mem");
        let store = MemoryStore::open_for_workspace(&ws).expect("open store");
        assert!(store.is_evolution_enabled());

        assert!(store
            .record_failure_signal("tool:run_shell", "exit 1: missing flag")
            .expect("rec 1"));
        assert!(store
            .record_failure_signal("tool:run_shell", "exit 1: missing flag")
            .expect("rec 2"));
        assert!(store
            .record_edit_signal("edit:write_file", "wrote src/lib.rs")
            .expect("rec 3"));
        assert_eq!(store.pending_signal_count(), EVOLVE_SIGNAL_THRESHOLD);
        let sigs = store.recent_failure_signals(5).expect("signals");
        assert_eq!(sigs.len(), 2);

        let g1 = EvolutionGeneration {
            id: 0,
            parent_id: None,
            kind: MutationKind::Lesson,
            status: GenerationStatus::Active,
            title: "Always pass --offline in sandbox".into(),
            target_slug_or_path: "cargo-offline".into(),
            payload: "Use --offline with cached registry in sandbox runs.".into(),
            rationale: "Avoids DNS failure".into(),
            gate_passed: true,
            gate_report: "ok".into(),
            melchior: NodeDecision::Accept,
            balthasar: NodeDecision::Accept,
            casper: NodeDecision::Accept,
            council_summary: "3/3 ACCEPTED".into(),
            token_delta: 14,
            snapshot_json: "[]".into(),
            created_at_epoch: 100,
        };
        let id1 = store.insert_generation(&g1).expect("insert g1");
        let mut g2 = g1.clone();
        g2.parent_id = Some(id1);
        g2.title = "Child refinement".into();
        let id2 = store.insert_generation(&g2).expect("insert g2");

        let ov = store
            .render_active_evolution_overlay(4096)
            .expect("overlay")
            .expect("non-empty");
        assert!(ov.starts_with("<evolved_context>") && ov.ends_with("</evolved_context>"));
        assert!(ov.contains("Always pass --offline"));

        // Master OFF switch mutes overlay and failure signal capture without deleting generations
        store.set_evolution_enabled(false).expect("disable");
        assert!(!store.is_evolution_enabled());
        assert!(store
            .render_active_evolution_overlay(4096)
            .expect("muted")
            .is_none());
        assert!(!store
            .record_failure_signal("stream", "should be ignored while off")
            .expect("paused"));
        store.set_evolution_enabled(true).expect("re-enable");

        // Deleting g1 re-parents g2 cleanly to None
        assert!(store.delete_generation(id1).expect("delete g1"));
        let g2_loaded = store.get_generation(id2).expect("get g2").expect("exists");
        assert_eq!(g2_loaded.parent_id, None);
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn chat_session_save_list_load_and_delete_roundtrip() {
        use std::collections::BTreeMap;

        use crate::context::AnchoredSlots;
        use crate::{IrTurn, MessageRole};

        let ws = temp_workspace("chat_sessions");
        let store = MemoryStore::open_for_workspace(&ws).expect("open store");

        // Legacy non-chat JSON row should be ignored by chat loaders/listers.
        store
            .save_session("legacy-1", "openai", "{\"legacy\":true}")
            .expect("save legacy");
        assert!(store
            .load_chat_session("legacy-1")
            .expect("load legacy")
            .is_none());

        let secret = ["sk", "ant", "api03", "1234567890abcdef1234567890"].join("-");
        let older = PersistedChatSession {
            schema_version: 1,
            session_id: "chat-1".into(),
            title: "First chat".into(),
            model_override: None,
            updated_epoch: 100,
            turns: vec![IrTurn {
                id: 1,
                role: MessageRole::User,
                content: format!("  hello\n   world token={secret}  "),
                attachments: Vec::new(),
                origin_model: None,
                thinking: None,
                opaque_signature: None,
                tool_calls: Vec::new(),
                tool_result: None,
                approx_tokens: 12,
            }],
            anchored: AnchoredSlots::default(),
            next_turn_id: 2,
            chat_log: vec![PersistedLogEntry {
                role: "user".into(),
                text: format!("auth {secret}"),
                color_tag: "cyan".into(),
            }],
            chat_thoughts: BTreeMap::from([(0usize, "thinking".into())]),
            context_tokens: 120,
            masked_count: 1,
            compacted_count: 0,
            last_risk_pct: 15,
            native_cli_session: None,
            native_synced_turn_id: 0,
        };
        let newer = PersistedChatSession {
            schema_version: 1,
            session_id: "chat-2".into(),
            title: "Second chat title fallback".into(),
            model_override: Some("claude-sonnet".into()),
            updated_epoch: 200,
            turns: Vec::new(),
            anchored: AnchoredSlots {
                intent_and_constraints: "Stay fast".into(),
                ..AnchoredSlots::default()
            },
            next_turn_id: 1,
            chat_log: Vec::new(),
            chat_thoughts: BTreeMap::new(),
            context_tokens: 64,
            masked_count: 0,
            compacted_count: 1,
            last_risk_pct: 5,
            native_cli_session: None,
            native_synced_turn_id: 0,
        };

        store
            .save_chat_session("anthropic", &older)
            .expect("save older");
        store
            .save_chat_session("claude", &newer)
            .expect("save newer");

        let listed = store.list_chat_sessions(10).expect("list");
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].session_id, "chat-2");
        assert_eq!(listed[0].preview, "Second chat title fallback");
        assert_eq!(listed[0].turn_count, 0);
        assert_eq!(listed[1].session_id, "chat-1");
        assert!(listed[1]
            .preview
            .starts_with("hello world token=[REDACTED]"));
        assert_eq!(listed[1].turn_count, 1);

        let (latest_prov, latest) = store
            .load_latest_chat_session()
            .expect("load latest")
            .expect("exists");
        assert_eq!(latest_prov, "claude");
        assert_eq!(latest.session_id, "chat-2");
        assert_eq!(latest.model_override.as_deref(), Some("claude-sonnet"));

        let (prov1, loaded1) = store
            .load_chat_session("chat-1")
            .expect("load chat-1")
            .expect("exists");
        assert_eq!(prov1, "anthropic");
        assert!(!loaded1.turns[0].content.contains(&secret));
        assert!(loaded1.turns[0].content.contains("[REDACTED]"));
        assert!(!loaded1.chat_log[0].text.contains(&secret));
        assert!(loaded1.chat_log[0].text.contains("[REDACTED]"));
        assert_eq!(
            loaded1.chat_thoughts.get(&0).map(String::as_str),
            Some("thinking")
        );

        assert!(store.delete_session("chat-2").expect("delete chat-2"));
        assert!(!store.delete_session("chat-2").expect("delete missing"));
        assert_eq!(
            store
                .load_latest_chat_session()
                .expect("latest after delete")
                .map(|(_, s)| s.session_id),
            Some("chat-1".into())
        );
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn persisted_chat_session_native_cli_session_round_trips() {
        use std::collections::BTreeMap;

        use crate::context::AnchoredSlots;

        let ws = temp_workspace("native_cli_roundtrip");
        let store = MemoryStore::open_for_workspace(&ws).expect("open store");
        let sess = PersistedChatSession {
            schema_version: 1,
            session_id: "chat-native".into(),
            title: "Native session".into(),
            model_override: None,
            updated_epoch: 300,
            turns: Vec::new(),
            anchored: AnchoredSlots::default(),
            next_turn_id: 4,
            chat_log: Vec::new(),
            chat_thoughts: BTreeMap::new(),
            context_tokens: 0,
            masked_count: 0,
            compacted_count: 0,
            last_risk_pct: 0,
            native_cli_session: Some(("codex".into(), "thread-abc".into())),
            native_synced_turn_id: 3,
        };

        store
            .save_chat_session("codex", &sess)
            .expect("save native chat");
        let (_, loaded) = store
            .load_chat_session("chat-native")
            .expect("load native chat")
            .expect("exists");
        assert_eq!(
            loaded.native_cli_session,
            Some(("codex".to_string(), "thread-abc".to_string()))
        );
        assert_eq!(loaded.native_synced_turn_id, 3);

        let _ = fs::remove_dir_all(&ws);
    }
}

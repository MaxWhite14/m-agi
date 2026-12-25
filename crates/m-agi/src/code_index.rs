//! Local Merkle-tree incremental codebase indexer, multi-language symbol extractor,
//! SQLite FTS5 symbol search, project structure analyzer, and live code-map generator.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::memory::{escape_fts5_query, MemoryStore};

const MAX_INDEX_FILE_BYTES: u64 = 512 * 1024;
const NUL_PROBE_LEN: usize = 1024;
const MAX_CODE_MAP_FILES: usize = 60;

const BUILTIN_IGNORE_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    "build",
    ".next",
    ".nuxt",
    ".cache",
    ".mypy_cache",
    ".pytest_cache",
    ".idea",
    ".vscode",
];

const BUILTIN_IGNORE_PREFIXES: &[&str] = &[".project-context/local"];

const LAYER_DIR_NAMES: &[&str] = &[
    "controllers",
    "services",
    "models",
    "repositories",
    "views",
    "handlers",
    "dto",
];

const SCATTER_LAYER_NAMES: &[&str] =
    &["controllers", "services", "models", "repositories", "views"];

const DUMPING_DIR_NAMES: &[&str] = &["utils", "helpers", "misc", "common", "shared_utils"];

const VERTICAL_SLICE_DIR_NAMES: &[&str] = &["features", "modules", "domains", "crates"];

/// Metadata summary for a single indexed workspace file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexedFile {
    pub path: String,
    pub content_hash: String,
    pub lang: String,
    pub lines: usize,
    pub symbol_count: usize,
    pub imports: Vec<String>,
}

/// Extracted structural symbol (function, type, heading, or config section).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexedSymbol {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub line: usize,
    pub signature: String,
}

/// Classification of repository maturity based on source file count.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProjectKind {
    New,
    Existing,
}

/// Actionability severity for a structural audit finding.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProposalSeverity {
    High,
    Medium,
    Info,
}

/// Concrete architectural recommendation produced by [`analyze_structure`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StructureProposal {
    pub id: String,
    pub severity: ProposalSeverity,
    pub title: String,
    pub reason: String,
    pub affected_files: Vec<String>,
    pub before_layout: String,
    pub after_layout: String,
    pub chat_prompt: String,
}

/// Project stack, architecture style, and refactoring proposals.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StructureAudit {
    pub project_kind: ProjectKind,
    pub detected_stack: Vec<String>,
    pub detected_style: String,
    pub proposals: Vec<StructureProposal>,
}

/// Complete report from an incremental [`index_workspace`] pass.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexReport {
    pub workspace: PathBuf,
    pub merkle_root: String,
    pub total_files: usize,
    pub total_symbols: usize,
    pub indexed_now: usize,
    pub skipped_unchanged: usize,
    pub removed_files: usize,
    pub files: Vec<IndexedFile>,
    pub top_dirs: Vec<(String, usize, usize)>,
    pub audit: StructureAudit,
}

#[derive(Debug, Clone)]
struct ExistingFileRow {
    content_hash: String,
    lang: String,
    lines: usize,
    symbol_count: usize,
    imports_json: String,
}

#[derive(Debug, Clone)]
struct GitIgnoreRule {
    pattern: String,
    anchored: bool,
    has_slash: bool,
    negated: bool,
}

#[derive(Debug, Default)]
struct GitIgnore {
    rules: Vec<GitIgnoreRule>,
    has_negations: bool,
}

impl GitIgnore {
    fn from_workspace(workspace: &Path) -> Self {
        let path = workspace.join(".gitignore");
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut out = Self::default();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let (negated, rest) = if let Some(s) = trimmed.strip_prefix('!') {
                (true, s.trim())
            } else {
                (false, trimmed)
            };
            if rest.is_empty() {
                continue;
            }
            let anchored = rest.starts_with('/');
            let mut pat = rest.trim_start_matches('/').trim_end_matches('/');
            if pat.is_empty() {
                continue;
            }
            if let Some(stripped) = pat.strip_prefix("./") {
                pat = stripped;
            }
            let has_slash = pat.contains('/');
            if negated {
                out.has_negations = true;
            }
            out.rules.push(GitIgnoreRule {
                pattern: pat.to_string(),
                anchored,
                has_slash,
                negated,
            });
        }
        out
    }

    fn is_ignored(&self, rel_path: &str, is_dir: bool) -> bool {
        if is_builtin_ignored(rel_path) {
            return true;
        }
        if is_dir && self.has_negations {
            // Defer directory pruning when negation rules exist so child exceptions still evaluate.
            return false;
        }
        let mut ignored = false;
        for rule in &self.rules {
            if rule_matches(rule, rel_path) {
                ignored = !rule.negated;
            }
        }
        ignored
    }
}

fn is_builtin_ignored(rel_path: &str) -> bool {
    for prefix in BUILTIN_IGNORE_PREFIXES {
        if rel_path == *prefix || rel_path.starts_with(&format!("{prefix}/")) {
            return true;
        }
    }
    rel_path
        .split('/')
        .any(|seg| BUILTIN_IGNORE_DIRS.contains(&seg))
}

fn rule_matches(rule: &GitIgnoreRule, rel_path: &str) -> bool {
    let pat = rule.pattern.as_str();
    if rule.anchored || rule.has_slash {
        if rel_path == pat || rel_path.starts_with(&format!("{pat}/")) {
            return true;
        }
        return glob_match(pat, rel_path);
    }
    // Unanchored pattern without '/': matches any path component or relative path.
    rel_path.split('/').any(|seg| glob_match(pat, seg)) || glob_match(pat, rel_path)
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn detect_language(rel_path: &str) -> String {
    let file_name = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("rs") => "rust",
        Some("py" | "pyi") => "python",
        Some("ts" | "tsx" | "mts" | "cts") => "typescript",
        Some("js" | "jsx" | "mjs" | "cjs") => "javascript",
        Some("go") => "go",
        Some("c") => "c",
        Some("cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "h") => "cpp",
        Some("java") => "java",
        Some("cs") => "csharp",
        Some("sh" | "bash" | "zsh") => "shell",
        Some("md" | "mdx") => "markdown",
        Some("toml") => "toml",
        Some("json" | "jsonc") => "json",
        Some("yaml" | "yml") => "yaml",
        _ => "text",
    }
    .to_string()
}

fn is_source_lang(lang: &str) -> bool {
    matches!(
        lang,
        "rust"
            | "python"
            | "typescript"
            | "javascript"
            | "go"
            | "c"
            | "cpp"
            | "java"
            | "csharp"
            | "shell"
    )
}

fn walk_workspace_files(
    root: &Path,
    dir: &Path,
    gitignore: &GitIgnore,
    out: &mut Vec<(String, PathBuf)>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<(String, PathBuf, fs::FileType)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let ft = e.file_type().ok()?;
            if ft.is_symlink() {
                return None;
            }
            let name = e.file_name().to_string_lossy().into_owned();
            Some((name, e.path(), ft))
        })
        .collect();
    children.sort_by(|a, b| a.0.cmp(&b.0));

    for (_name, path, ft) in children {
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if rel_str.is_empty() {
            continue;
        }
        if ft.is_dir() {
            if !gitignore.is_ignored(&rel_str, true) {
                walk_workspace_files(root, &path, gitignore, out);
            }
        } else if ft.is_file() && !gitignore.is_ignored(&rel_str, false) {
            out.push((rel_str, path));
        }
    }
}

#[derive(Default)]
struct DirNode {
    files: BTreeSet<(String, String)>,
    subdirs: BTreeSet<(String, String)>,
}

fn compute_merkle_root(files: &[IndexedFile]) -> String {
    if files.is_empty() {
        return fnv1a_hex(b"empty");
    }
    let mut nodes: BTreeMap<String, DirNode> = BTreeMap::new();
    nodes.entry(String::new()).or_default();

    for f in files {
        let mut parts: Vec<&str> = f.path.split('/').collect();
        let file_name = parts.pop().unwrap_or(f.path.as_str()).to_string();
        let parent_dir = parts.join("/");
        nodes
            .entry(parent_dir.clone())
            .or_default()
            .files
            .insert((file_name, f.content_hash.clone()));

        let mut cur = String::new();
        for seg in parts {
            let next = if cur.is_empty() {
                seg.to_string()
            } else {
                format!("{cur}/{seg}")
            };
            nodes
                .entry(cur)
                .or_default()
                .subdirs
                .insert((seg.to_string(), next.clone()));
            nodes.entry(next.clone()).or_default();
            cur = next;
        }
    }

    let mut dirs_by_depth: Vec<(usize, String)> = nodes
        .keys()
        .map(|d| {
            let depth = if d.is_empty() {
                0
            } else {
                d.split('/').count()
            };
            (depth, d.clone())
        })
        .collect();
    dirs_by_depth.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut dir_hashes: HashMap<String, String> = HashMap::new();
    for (_depth, dir) in dirs_by_depth {
        let node = &nodes[&dir];
        let mut acc = String::new();
        for (name, sub_path) in &node.subdirs {
            if let Some(sub_hash) = dir_hashes.get(sub_path) {
                acc.push_str(&format!("D:{name}:{sub_hash}\n"));
            }
        }
        for (name, file_hash) in &node.files {
            acc.push_str(&format!("F:{name}:{file_hash}\n"));
        }
        dir_hashes.insert(dir, fnv1a_hex(acc.as_bytes()));
    }

    dir_hashes.remove("").unwrap_or_else(|| fnv1a_hex(b"empty"))
}

/// Incrementally indexes `workspace` using a deterministic Merkle tree and stores results in `memory`.
pub fn index_workspace(workspace: &Path, memory: &MemoryStore) -> Result<IndexReport, String> {
    if !workspace.is_dir() {
        return Err(format!(
            "workspace is not a directory: {}",
            workspace.display()
        ));
    }

    let existing: HashMap<String, ExistingFileRow> = memory.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT path, content_hash, lang, lines, symbol_count, imports_json FROM code_files",
            )
            .map_err(|e| format!("prepare load code_files: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    ExistingFileRow {
                        content_hash: r.get(1)?,
                        lang: r.get(2)?,
                        lines: r.get::<_, i64>(3)?.max(0) as usize,
                        symbol_count: r.get::<_, i64>(4)?.max(0) as usize,
                        imports_json: r.get(5)?,
                    },
                ))
            })
            .map_err(|e| format!("query code_files: {e}"))?;
        rows.collect::<Result<HashMap<_, _>, _>>()
            .map_err(|e| format!("collect code_files: {e}"))
    })?;

    let gitignore = GitIgnore::from_workspace(workspace);
    let mut disk_entries = Vec::new();
    walk_workspace_files(workspace, workspace, &gitignore, &mut disk_entries);

    let mut files = Vec::new();
    let mut changed_updates: Vec<(IndexedFile, Vec<IndexedSymbol>)> = Vec::new();
    let mut seen_paths = BTreeSet::new();
    let mut indexed_now = 0usize;
    let mut skipped_unchanged = 0usize;

    for (rel_path, abs_path) in disk_entries {
        let Ok(meta) = fs::metadata(&abs_path) else {
            continue;
        };
        if meta.len() > MAX_INDEX_FILE_BYTES {
            continue;
        }
        let Ok(bytes) = fs::read(&abs_path) else {
            continue;
        };
        let probe_len = bytes.len().min(NUL_PROBE_LEN);
        if bytes[..probe_len].contains(&0) {
            continue;
        }

        seen_paths.insert(rel_path.clone());
        let content_hash = fnv1a_hex(&bytes);

        if let Some(prev) = existing.get(&rel_path) {
            if prev.content_hash == content_hash {
                skipped_unchanged += 1;
                let imports: Vec<String> =
                    serde_json::from_str(&prev.imports_json).unwrap_or_default();
                files.push(IndexedFile {
                    path: rel_path,
                    content_hash,
                    lang: prev.lang.clone(),
                    lines: prev.lines,
                    symbol_count: prev.symbol_count,
                    imports,
                });
                continue;
            }
        }

        indexed_now += 1;
        let lang = detect_language(&rel_path);
        let text = String::from_utf8_lossy(&bytes);
        let lines = if text.is_empty() {
            0
        } else {
            text.lines().count()
        };
        let (symbols, imports) = extract_symbols_and_imports(&rel_path, &lang, &text);
        let indexed_file = IndexedFile {
            path: rel_path,
            content_hash,
            lang,
            lines,
            symbol_count: symbols.len(),
            imports,
        };
        files.push(indexed_file.clone());
        changed_updates.push((indexed_file, symbols));
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));

    let deleted_paths: Vec<String> = existing
        .keys()
        .filter(|p| !seen_paths.contains(*p))
        .cloned()
        .collect();
    let removed_files = deleted_paths.len();
    let merkle_root = compute_merkle_root(&files);
    let total_files = files.len();
    let total_symbols: usize = files.iter().map(|f| f.symbol_count).sum();
    let updated_at = now_epoch() as i64;

    memory.with_conn(|conn| {
        let tx = conn
            .unchecked_transaction()
            .map_err(|e| format!("begin code_index tx: {e}"))?;

        for path in &deleted_paths {
            tx.execute("DELETE FROM code_files WHERE path = ?1", params![path])
                .map_err(|e| format!("delete code_files {path}: {e}"))?;
            tx.execute("DELETE FROM code_symbols WHERE path = ?1", params![path])
                .map_err(|e| format!("delete code_symbols {path}: {e}"))?;
        }

        for (file, symbols) in &changed_updates {
            tx.execute(
                "DELETE FROM code_symbols WHERE path = ?1",
                params![file.path],
            )
            .map_err(|e| format!("clear symbols for {}: {e}", file.path))?;

            {
                let mut sym_stmt = tx
                    .prepare_cached(
                        "INSERT INTO code_symbols (path, name, kind, line, signature)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                    )
                    .map_err(|e| format!("prepare insert code_symbols: {e}"))?;
                for sym in symbols {
                    sym_stmt
                        .execute(params![
                            sym.path,
                            sym.name,
                            sym.kind,
                            sym.line as i64,
                            sym.signature
                        ])
                        .map_err(|e| format!("insert symbol {}:{}: {e}", sym.path, sym.name))?;
                }
            }

            let imports_json = serde_json::to_string(&file.imports)
                .map_err(|e| format!("serialize imports for {}: {e}", file.path))?;
            tx.execute(
                "INSERT OR REPLACE INTO code_files
                 (path, content_hash, lang, lines, symbol_count, imports_json, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    file.path,
                    file.content_hash,
                    file.lang,
                    file.lines as i64,
                    file.symbol_count as i64,
                    imports_json,
                    updated_at
                ],
            )
            .map_err(|e| format!("upsert code_files {}: {e}", file.path))?;
        }

        if indexed_now > 0 || removed_files > 0 {
            tx.execute(
                "INSERT INTO code_symbols_fts(code_symbols_fts) VALUES('rebuild')",
                [],
            )
            .map_err(|e| format!("rebuild code_symbols_fts: {e}"))?;
        }

        let meta_entries = [
            ("merkle_root", merkle_root.clone()),
            ("total_files", total_files.to_string()),
            ("total_symbols", total_symbols.to_string()),
            ("indexed_at", updated_at.to_string()),
        ];
        for (k, v) in meta_entries {
            tx.execute(
                "INSERT INTO code_index_meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![k, v],
            )
            .map_err(|e| format!("upsert code_index_meta {k}: {e}"))?;
        }

        tx.commit()
            .map_err(|e| format!("commit code_index tx: {e}"))?;
        Ok(())
    })?;

    let mut dir_stats: HashMap<String, (usize, usize)> = HashMap::new();
    for f in &files {
        let top = match f.path.split_once('/') {
            Some((dir, _)) => dir.to_string(),
            None => "(root)".to_string(),
        };
        let entry = dir_stats.entry(top).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += f.lines;
    }
    let mut top_dirs: Vec<(String, usize, usize)> = dir_stats
        .into_iter()
        .map(|(dir, (cnt, lines))| (dir, cnt, lines))
        .collect();
    top_dirs.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.0.cmp(&b.0))
    });

    let audit = analyze_structure(workspace, &files);

    Ok(IndexReport {
        workspace: workspace.to_path_buf(),
        merkle_root,
        total_files,
        total_symbols,
        indexed_now,
        skipped_unchanged,
        removed_files,
        files,
        top_dirs,
        audit,
    })
}

fn cap_signature(line: &str) -> String {
    let single = line.split_whitespace().collect::<Vec<_>>().join(" ");
    single.chars().take(100).collect()
}

fn push_unique(vec: &mut Vec<String>, item: String) {
    if !item.is_empty() && !vec.iter().any(|existing| existing == &item) {
        vec.push(item);
    }
}

fn push_sym(
    out: &mut Vec<IndexedSymbol>,
    path: &str,
    name: &str,
    kind: &str,
    line: usize,
    raw_line: &str,
) {
    if name.is_empty() {
        return;
    }
    out.push(IndexedSymbol {
        path: path.to_string(),
        name: name.to_string(),
        kind: kind.to_string(),
        line,
        signature: cap_signature(raw_line),
    });
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid static regex"))
}

/// Extracts symbols and import dependencies for `lang` from `content`.
pub fn extract_symbols_and_imports(
    path: &str,
    lang: &str,
    content: &str,
) -> (Vec<IndexedSymbol>, Vec<String>) {
    let resolved_lang = if lang.is_empty() {
        detect_language(path)
    } else {
        lang.to_string()
    };
    let mut symbols = Vec::new();
    let mut imports = Vec::new();

    match resolved_lang.as_str() {
        "rust" => extract_rust(path, content, &mut symbols, &mut imports),
        "python" => extract_python(path, content, &mut symbols, &mut imports),
        "typescript" | "javascript" => extract_ts_js(path, content, &mut symbols, &mut imports),
        "go" => extract_go(path, content, &mut symbols, &mut imports),
        "c" | "cpp" => extract_c_cpp(path, content, &mut symbols, &mut imports),
        "java" | "csharp" => {
            extract_java_cs(path, &resolved_lang, content, &mut symbols, &mut imports)
        }
        "shell" => extract_shell(path, content, &mut symbols, &mut imports),
        "markdown" => extract_markdown(path, content, &mut symbols),
        "toml" => extract_toml(path, content, &mut symbols),
        "json" => extract_json(path, content, &mut symbols),
        "yaml" => extract_yaml(path, content, &mut symbols),
        _ => {}
    }

    (symbols, imports)
}

fn extract_rust(
    path: &str,
    content: &str,
    symbols: &mut Vec<IndexedSymbol>,
    imports: &mut Vec<String>,
) {
    static RE_FN: OnceLock<Regex> = OnceLock::new();
    static RE_TYPE: OnceLock<Regex> = OnceLock::new();
    static RE_IMPL: OnceLock<Regex> = OnceLock::new();
    static RE_CONST: OnceLock<Regex> = OnceLock::new();
    static RE_MACRO: OnceLock<Regex> = OnceLock::new();
    static RE_USE: OnceLock<Regex> = OnceLock::new();

    let fn_re = re(
        &RE_FN,
        r"^(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern\s+(?:\x22[^\x22]*\x22\s+)?)?fn\s+([A-Za-z_][A-Za-z0-9_]*)",
    );
    let type_re = re(
        &RE_TYPE,
        r"^(?:pub(?:\([^)]*\))?\s+)?(?:unsafe\s+)?(struct|enum|trait|type|mod)\s+([A-Za-z_][A-Za-z0-9_]*)",
    );
    let impl_re = re(
        &RE_IMPL,
        r"^(?:unsafe\s+)?impl(?:<[^>]*>)?\s+(?:[A-Za-z0-9_:<>,\s]+\s+for\s+)?([A-Za-z_][A-Za-z0-9_:]*)",
    );
    let const_re = re(
        &RE_CONST,
        r"^(?:pub(?:\([^)]*\))?\s+)?(const|static)\s+(?:mut\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*:",
    );
    let macro_re = re(&RE_MACRO, r"^macro_rules!\s+([A-Za-z_][A-Za-z0-9_]*)");
    let use_re = re(&RE_USE, r"^(?:pub(?:\([^)]*\))?\s+)?use\s+([^;]+);?");

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let ln = idx + 1;
        if let Some(c) = use_re.captures(trimmed) {
            push_unique(imports, c[1].trim().to_string());
        } else if let Some(c) = fn_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "fn", ln, trimmed);
        } else if let Some(c) = type_re.captures(trimmed) {
            push_sym(symbols, path, &c[2], &c[1], ln, trimmed);
        } else if let Some(c) = impl_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "impl", ln, trimmed);
        } else if let Some(c) = const_re.captures(trimmed) {
            push_sym(symbols, path, &c[2], &c[1], ln, trimmed);
        } else if let Some(c) = macro_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "macro", ln, trimmed);
        }
    }
}

fn extract_python(
    path: &str,
    content: &str,
    symbols: &mut Vec<IndexedSymbol>,
    imports: &mut Vec<String>,
) {
    static RE_FN: OnceLock<Regex> = OnceLock::new();
    static RE_CLASS: OnceLock<Regex> = OnceLock::new();
    static RE_IMPORT: OnceLock<Regex> = OnceLock::new();
    static RE_FROM: OnceLock<Regex> = OnceLock::new();

    let fn_re = re(&RE_FN, r"^(?:async\s+)?def\s+([A-Za-z_][A-Za-z0-9_]*)\s*\(");
    let cls_re = re(&RE_CLASS, r"^class\s+([A-Za-z_][A-Za-z0-9_]*)");
    let imp_re = re(&RE_IMPORT, r"^import\s+(.+)$");
    let from_re = re(&RE_FROM, r"^from\s+([A-Za-z0-9_.]+)\s+import\s+");

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ln = idx + 1;
        if let Some(c) = fn_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "fn", ln, trimmed);
        } else if let Some(c) = cls_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "class", ln, trimmed);
        } else if let Some(c) = from_re.captures(trimmed) {
            push_unique(imports, c[1].trim().to_string());
        } else if let Some(c) = imp_re.captures(trimmed) {
            for part in c[1].split(',') {
                let mod_name = part.split_whitespace().next().unwrap_or("").trim();
                push_unique(imports, mod_name.to_string());
            }
        }
    }
}

fn extract_ts_js(
    path: &str,
    content: &str,
    symbols: &mut Vec<IndexedSymbol>,
    imports: &mut Vec<String>,
) {
    static RE_FN: OnceLock<Regex> = OnceLock::new();
    static RE_CLASS: OnceLock<Regex> = OnceLock::new();
    static RE_TS_DECL: OnceLock<Regex> = OnceLock::new();
    static RE_EXPORT_VAL: OnceLock<Regex> = OnceLock::new();
    static RE_IMPORT_FROM: OnceLock<Regex> = OnceLock::new();
    static RE_IMPORT_BARE: OnceLock<Regex> = OnceLock::new();
    static RE_REQUIRE: OnceLock<Regex> = OnceLock::new();

    let fn_re = re(
        &RE_FN,
        r"^(?:export\s+(?:default\s+)?)?(?:async\s+)?function\s*\*?\s*([A-Za-z_$][A-Za-z0-9_$]*)",
    );
    let cls_re = re(
        &RE_CLASS,
        r"^(?:export\s+(?:default\s+)?)?(?:abstract\s+)?class\s+([A-Za-z_$][A-Za-z0-9_$]*)",
    );
    let ts_decl_re = re(
        &RE_TS_DECL,
        r"^(?:export\s+)?(?:declare\s+)?(interface|type|enum)\s+([A-Za-z_$][A-Za-z0-9_$]*)",
    );
    let exp_val_re = re(
        &RE_EXPORT_VAL,
        r"^export\s+(?:const|let|var)\s+([A-Za-z_$][A-Za-z0-9_$]*)\s*=",
    );
    let imp_from_re = re(&RE_IMPORT_FROM, r#"from\s+['"]([^'"]+)['"]"#);
    let imp_bare_re = re(&RE_IMPORT_BARE, r#"^import\s+['"]([^'"]+)['"]"#);
    let req_re = re(&RE_REQUIRE, r#"require\(\s*['"]([^'"]+)['"]\s*\)"#);

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('*') {
            continue;
        }
        let ln = idx + 1;
        if trimmed.starts_with("import ") || trimmed.starts_with("import{") {
            if let Some(c) = imp_from_re.captures(trimmed) {
                push_unique(imports, c[1].to_string());
            } else if let Some(c) = imp_bare_re.captures(trimmed) {
                push_unique(imports, c[1].to_string());
            }
        }
        for c in req_re.captures_iter(trimmed) {
            push_unique(imports, c[1].to_string());
        }
        if let Some(c) = fn_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "fn", ln, trimmed);
        } else if let Some(c) = cls_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "class", ln, trimmed);
        } else if let Some(c) = ts_decl_re.captures(trimmed) {
            push_sym(symbols, path, &c[2], &c[1], ln, trimmed);
        } else if let Some(c) = exp_val_re.captures(trimmed) {
            let kind = if trimmed.contains("=>") {
                "fn"
            } else {
                "export"
            };
            push_sym(symbols, path, &c[1], kind, ln, trimmed);
        }
    }
}

fn extract_go(
    path: &str,
    content: &str,
    symbols: &mut Vec<IndexedSymbol>,
    imports: &mut Vec<String>,
) {
    static RE_FN: OnceLock<Regex> = OnceLock::new();
    static RE_TYPE: OnceLock<Regex> = OnceLock::new();
    static RE_IMP_SINGLE: OnceLock<Regex> = OnceLock::new();
    static RE_IMP_QUOTED: OnceLock<Regex> = OnceLock::new();

    let fn_re = re(
        &RE_FN,
        r"^func\s+(?:\([^)]*\)\s*)?([A-Za-z_][A-Za-z0-9_]*)\s*(?:\[|\()",
    );
    let type_re = re(
        &RE_TYPE,
        r"^type\s+([A-Za-z_][A-Za-z0-9_]*)\s+(struct|interface|\S+)",
    );
    let imp_single_re = re(
        &RE_IMP_SINGLE,
        r#"^import\s+(?:[A-Za-z_.][A-Za-z0-9_]*\s+)?"([^"]+)""#,
    );
    let imp_quoted_re = re(&RE_IMP_QUOTED, r#""([^"]+)""#);

    let mut in_import_block = false;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let ln = idx + 1;
        if in_import_block {
            if trimmed.starts_with(')') {
                in_import_block = false;
            } else if let Some(c) = imp_quoted_re.captures(trimmed) {
                push_unique(imports, c[1].to_string());
            }
            continue;
        }
        if trimmed.starts_with("import (") || trimmed == "import(" {
            in_import_block = true;
            continue;
        }
        if let Some(c) = imp_single_re.captures(trimmed) {
            push_unique(imports, c[1].to_string());
        } else if let Some(c) = fn_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "fn", ln, trimmed);
        } else if let Some(c) = type_re.captures(trimmed) {
            let kind = match &c[2] {
                "struct" => "struct",
                "interface" => "interface",
                _ => "type",
            };
            push_sym(symbols, path, &c[1], kind, ln, trimmed);
        }
    }
}

fn extract_c_cpp(
    path: &str,
    content: &str,
    symbols: &mut Vec<IndexedSymbol>,
    imports: &mut Vec<String>,
) {
    static RE_INC: OnceLock<Regex> = OnceLock::new();
    static RE_TYPE: OnceLock<Regex> = OnceLock::new();
    static RE_FN: OnceLock<Regex> = OnceLock::new();

    let inc_re = re(&RE_INC, r#"^#\s*include\s+[<"]([^>"]+)[>"]"#);
    let type_re = re(
        &RE_TYPE,
        r"^(?:template\s*<[^>]*>\s*)?(class|struct|enum(?:\s+class)?|namespace)\s+([A-Za-z_][A-Za-z0-9_:]*)",
    );
    let fn_re = re(
        &RE_FN,
        r"^(?:[A-Za-z_][A-Za-z0-9_:*&<>]*\s+)+([A-Za-z_][A-Za-z0-9_:~]*)\s*\([^;]*\)\s*(?:const\s*)?(?:noexcept\s*)?(?:override\s*)?(?:\{|$)",
    );

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let ln = idx + 1;
        if let Some(c) = inc_re.captures(trimmed) {
            push_unique(imports, c[1].to_string());
        } else if let Some(c) = type_re.captures(trimmed) {
            let kind = if c[1].starts_with("enum") {
                "enum"
            } else {
                &c[1]
            };
            push_sym(symbols, path, &c[2], kind, ln, trimmed);
        } else if !trimmed.starts_with('#') {
            if let Some(c) = fn_re.captures(trimmed) {
                let name = &c[1];
                if !matches!(
                    name,
                    "if" | "for" | "while" | "switch" | "catch" | "return" | "sizeof"
                ) {
                    push_sym(symbols, path, name, "fn", ln, trimmed);
                }
            }
        }
    }
}

fn extract_java_cs(
    path: &str,
    lang: &str,
    content: &str,
    symbols: &mut Vec<IndexedSymbol>,
    imports: &mut Vec<String>,
) {
    static RE_IMP: OnceLock<Regex> = OnceLock::new();
    static RE_USING: OnceLock<Regex> = OnceLock::new();
    static RE_TYPE: OnceLock<Regex> = OnceLock::new();
    static RE_METHOD: OnceLock<Regex> = OnceLock::new();

    let imp_re = re(&RE_IMP, r"^import\s+(?:static\s+)?([^;]+);");
    let using_re = re(&RE_USING, r"^using\s+(?:static\s+)?([^;]+);");
    let type_re = re(
        &RE_TYPE,
        r"^(?:(?:public|private|protected|internal|static|final|sealed|abstract|partial)\s+)*(class|interface|enum|record|struct)\s+([A-Za-z_][A-Za-z0-9_]*)",
    );
    let method_re = re(
        &RE_METHOD,
        r"^(?:(?:public|private|protected|internal|static|final|virtual|override|async|synchronized)\s+)+(?:[A-Za-z0-9_<>\[\].,?]+\s+)+([A-Za-z_][A-Za-z0-9_]*)\s*\(",
    );

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('*') {
            continue;
        }
        let ln = idx + 1;
        if lang == "java" {
            if let Some(c) = imp_re.captures(trimmed) {
                push_unique(imports, c[1].trim().to_string());
                continue;
            }
        } else if let Some(c) = using_re.captures(trimmed) {
            push_unique(imports, c[1].trim().to_string());
            continue;
        }
        if let Some(c) = type_re.captures(trimmed) {
            push_sym(symbols, path, &c[2], &c[1], ln, trimmed);
        } else if let Some(c) = method_re.captures(trimmed) {
            let name = &c[1];
            if !matches!(
                name,
                "if" | "for" | "while" | "switch" | "catch" | "new" | "return"
            ) {
                push_sym(symbols, path, name, "fn", ln, trimmed);
            }
        }
    }
}

fn extract_shell(
    path: &str,
    content: &str,
    symbols: &mut Vec<IndexedSymbol>,
    imports: &mut Vec<String>,
) {
    static RE_FN_KW: OnceLock<Regex> = OnceLock::new();
    static RE_FN_PARENS: OnceLock<Regex> = OnceLock::new();
    static RE_SRC: OnceLock<Regex> = OnceLock::new();

    let fn_kw_re = re(&RE_FN_KW, r"^function\s+([A-Za-z_][A-Za-z0-9_-]*)");
    let fn_parens_re = re(&RE_FN_PARENS, r"^([A-Za-z_][A-Za-z0-9_-]*)\s*\(\)\s*\{?");
    let src_re = re(&RE_SRC, r#"^(?:source|\.)\s+['"]?([^\s'"]+)"#);

    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let ln = idx + 1;
        if let Some(c) = src_re.captures(trimmed) {
            push_unique(imports, c[1].to_string());
        } else if let Some(c) = fn_kw_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "fn", ln, trimmed);
        } else if let Some(c) = fn_parens_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "fn", ln, trimmed);
        }
    }
}

fn extract_markdown(path: &str, content: &str, symbols: &mut Vec<IndexedSymbol>) {
    let mut in_fence = false;
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let heading = trimmed
            .strip_prefix("## ")
            .or_else(|| trimmed.strip_prefix("# "))
            .map(str::trim);
        if let Some(title) = heading {
            if !title.is_empty() {
                push_sym(symbols, path, title, "heading", idx + 1, trimmed);
            }
        }
    }
}

fn extract_toml(path: &str, content: &str, symbols: &mut Vec<IndexedSymbol>) {
    static RE_SEC: OnceLock<Regex> = OnceLock::new();
    let sec_re = re(&RE_SEC, r"^\[\[?([A-Za-z0-9_.-]+)\]\]?$");
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if let Some(c) = sec_re.captures(trimmed) {
            push_sym(symbols, path, &c[1], "section", idx + 1, trimmed);
        }
    }
}

fn extract_json(path: &str, content: &str, symbols: &mut Vec<IndexedSymbol>) {
    static RE_KEY: OnceLock<Regex> = OnceLock::new();
    let key_re = re(&RE_KEY, r#"^\s{1,4}"([^"]+)"\s*:"#);
    for (idx, line) in content.lines().enumerate() {
        if let Some(c) = key_re.captures(line) {
            push_sym(symbols, path, &c[1], "key", idx + 1, line.trim());
        }
    }
}

fn extract_yaml(path: &str, content: &str, symbols: &mut Vec<IndexedSymbol>) {
    static RE_KEY: OnceLock<Regex> = OnceLock::new();
    let key_re = re(&RE_KEY, r"^([A-Za-z_][A-Za-z0-9_.-]*)\s*:");
    for (idx, line) in content.lines().enumerate() {
        if line.starts_with(' ') || line.starts_with('\t') || line.starts_with('#') {
            continue;
        }
        if let Some(c) = key_re.captures(line) {
            push_sym(symbols, path, &c[1], "key", idx + 1, line.trim());
        }
    }
}

/// Searches indexed symbols in `code_symbols_fts` using BM25 rank and escaped FTS5 tokens.
pub fn search_symbols(
    memory: &MemoryStore,
    query: &str,
    limit: usize,
) -> Result<Vec<IndexedSymbol>, String> {
    let fts_query = escape_fts5_query(query);
    if fts_query.is_empty() || limit == 0 {
        return Ok(Vec::new());
    }
    memory.with_conn(|conn| {
        let mut stmt = conn
            .prepare(
                "SELECT s.path, s.name, s.kind, s.line, s.signature
                 FROM code_symbols_fts
                 JOIN code_symbols s ON s.id = code_symbols_fts.rowid
                 WHERE code_symbols_fts MATCH ?1
                 ORDER BY code_symbols_fts.rank
                 LIMIT ?2",
            )
            .map_err(|e| format!("prepare search_symbols: {e}"))?;
        let rows = stmt
            .query_map(params![fts_query, limit as i64], |r| {
                Ok(IndexedSymbol {
                    path: r.get(0)?,
                    name: r.get(1)?,
                    kind: r.get(2)?,
                    line: r.get::<_, i64>(3)?.max(1) as usize,
                    signature: r.get(4)?,
                })
            })
            .map_err(|e| format!("query search_symbols: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("read search_symbols row: {e}"))
    })
}

fn detect_stack(workspace: &Path, files: &[IndexedFile]) -> Vec<String> {
    let mut stack = Vec::new();
    let manifest_checks: &[(&[&str], &str)] = &[
        (&["Cargo.toml"], "Rust"),
        (
            &["pyproject.toml", "requirements.txt", "setup.py"],
            "Python",
        ),
        (&["package.json", "tsconfig.json"], "TypeScript/JS"),
        (&["go.mod"], "Go"),
        (&["CMakeLists.txt", "Makefile"], "C/C++"),
        (&["pom.xml", "build.gradle", "build.gradle.kts"], "JVM"),
    ];
    for (manifests, label) in manifest_checks {
        if manifests.iter().any(|m| workspace.join(m).is_file()) {
            push_unique(&mut stack, (*label).to_string());
        }
    }
    let has_dotnet = files
        .iter()
        .any(|f| f.path.ends_with(".csproj") || f.path.ends_with(".sln"));
    if has_dotnet {
        push_unique(&mut stack, ".NET".to_string());
    }
    for f in files {
        let label = match f.lang.as_str() {
            "rust" => Some("Rust"),
            "python" => Some("Python"),
            "typescript" | "javascript" => Some("TypeScript/JS"),
            "go" => Some("Go"),
            "c" | "cpp" => Some("C/C++"),
            "java" => Some("JVM"),
            "csharp" => Some(".NET"),
            "shell" => Some("Shell"),
            _ => None,
        };
        if let Some(lbl) = label {
            push_unique(&mut stack, lbl.to_string());
        }
    }
    stack
}

fn is_ignored_for_god_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    if matches!(
        name,
        "cargo.lock"
            | "package-lock.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "poetry.lock"
            | "go.sum"
    ) {
        return true;
    }
    if lower.ends_with(".lock")
        || lower.ends_with(".json")
        || lower.ends_with(".md")
        || lower.ends_with(".svg")
    {
        return true;
    }
    lower.starts_with("tests/") || lower.contains("/tests/")
}

fn recommended_scaffold_for_stack(stack: &[String]) -> (&'static str, &'static str) {
    let primary = stack.first().map(String::as_str).unwrap_or("Generic");
    match primary {
        "Rust" => (
            "Cargo.toml\nsrc/\n  main.rs / lib.rs",
            crate::i18n::tr(
                "Cargo.toml\ncrates/ or src/\n  core/          # shared domain and storage\n  features/\n    <feature>/   # vertical slice: api, logic, tests",
                "Cargo.toml\ncrates/ или src/\n  core/          # общий домен и хранилище\n  features/\n    <feature>/   # вертикальный срез: api, logic, tests",
            ),
        ),
        "Python" => (
            "pyproject.toml\napp.py",
            crate::i18n::tr(
                "pyproject.toml\nsrc/<pkg>/\n  core/          # config, DB, shared primitives\n  features/\n    <feature>/   # router, service, schema, test_*.py",
                "pyproject.toml\nsrc/<pkg>/\n  core/          # конфиг, БД, общие примитивы\n  features/\n    <feature>/   # router, service, schema, test_*.py",
            ),
        ),
        "TypeScript/JS" => (
            "package.json\nindex.ts",
            crate::i18n::tr(
                "package.json\nsrc/\n  shared/        # UI kit, http client, config\n  features/\n    <feature>/   # components, hooks, api, tests",
                "package.json\nsrc/\n  shared/        # UI-кит, http-клиент, конфиг\n  features/\n    <feature>/   # компоненты, хуки, api, тесты",
            ),
        ),
        "Go" => (
            "go.mod\nmain.go",
            crate::i18n::tr(
                "go.mod\ncmd/app/main.go\ninternal/\n  platform/      # config, DB, transport\n  features/\n    <feature>/   # handler, service, repo, *_test.go",
                "go.mod\ncmd/app/main.go\ninternal/\n  platform/      # конфиг, БД, транспорт\n  features/\n    <feature>/   # handler, service, repo, *_test.go",
            ),
        ),
        _ => (
            "README.md\nsrc/",
            crate::i18n::tr(
                "src/\n  core/          # base types, config, infrastructure\n  features/\n    <feature>/   # logic, adapters, and tests for one feature",
                "src/\n  core/          # базовые типы, конфиг, инфраструктура\n  features/\n    <feature>/   # логика, адаптеры и тесты одной фичи",
            ),
        ),
    }
}

/// Analyzes repository maturity, tech stack, architectural style, and structural smells.
pub fn analyze_structure(workspace: &Path, files: &[IndexedFile]) -> StructureAudit {
    let source_files: Vec<&IndexedFile> =
        files.iter().filter(|f| is_source_lang(&f.lang)).collect();
    let project_kind = if source_files.len() <= 3 {
        ProjectKind::New
    } else {
        ProjectKind::Existing
    };
    let detected_stack = detect_stack(workspace, files);

    let mut vertical_files = 0usize;
    let mut layer_dirs_present = BTreeSet::new();
    let mut scatter_layer_dirs = BTreeSet::new();
    let mut source_dirs = BTreeSet::new();

    for f in &source_files {
        let segs: Vec<&str> = f.path.split('/').collect();
        if segs.len() > 1 {
            source_dirs.insert(segs[0].to_string());
        }
        let dir_segs = &segs[..segs.len().saturating_sub(1)];
        let mut has_vertical = false;
        for seg in dir_segs {
            let lower = seg.to_ascii_lowercase();
            if VERTICAL_SLICE_DIR_NAMES.contains(&lower.as_str()) {
                has_vertical = true;
            }
            if LAYER_DIR_NAMES.contains(&lower.as_str()) {
                layer_dirs_present.insert(lower.clone());
            }
            if SCATTER_LAYER_NAMES.contains(&lower.as_str()) {
                scatter_layer_dirs.insert(lower);
            }
        }
        if has_vertical {
            vertical_files += 1;
        }
    }

    let detected_style = if project_kind == ProjectKind::New {
        "New / Bootstrap".to_string()
    } else if vertical_files > 0
        && (vertical_files * 2 >= source_files.len()
            || vertical_files >= scatter_layer_dirs.len() * 2)
    {
        "Vertical Slice / Feature-Based".to_string()
    } else if layer_dirs_present.len() >= 3 {
        "Layered (Horizontal)".to_string()
    } else if source_dirs.len() >= 2 {
        "Modular".to_string()
    } else {
        "Mixed".to_string()
    };

    let mut proposals = Vec::new();
    if project_kind == ProjectKind::New {
        let stack_label = if detected_stack.is_empty() {
            crate::i18n::tr("base stack", "базовый стек").to_string()
        } else {
            detected_stack.join(", ")
        };
        let (before_layout, after_layout) = recommended_scaffold_for_stack(&detected_stack);
        let affected_files: Vec<String> = files.iter().take(10).map(|f| f.path.clone()).collect();
        proposals.push(StructureProposal {
            id: "new-project-scaffold".to_string(),
            severity: ProposalSeverity::Info,
            title: crate::i18n::tr(
                "Recommended scaffold: Hybrid Vertical Slice + Shared Core",
                "Рекомендуемый каркас: Hybrid Vertical Slice + Shared Core",
            )
            .to_string(),
            reason: crate::i18n::tr(
                "The project currently has {count} source file(s) ({stack}). Starting with Hybrid Vertical Slice + Shared Core keeps features isolated as they grow.",
                "В проекте пока {count} исх. файл(ов) ({stack}). На старте выгоднее заложить гибридную структуру Vertical Slice + Shared Core, чтобы фичи росли изолированно.",
            )
            .replace("{count}", &source_files.len().to_string())
            .replace("{stack}", &stack_label),
            affected_files,
            before_layout: before_layout.to_string(),
            after_layout: after_layout.to_string(),
            chat_prompt: crate::i18n::tr(
                "Use the project-structure skill to design a Hybrid Vertical Slice + Shared Core scaffold for this new project ({stack}).",
                "Используй скилл project-structure и спроектируй каркас нового проекта ({stack}) по схеме Hybrid Vertical Slice + Shared Core.",
            )
            .replace("{stack}", &stack_label),
        });
        return StructureAudit {
            project_kind,
            detected_stack,
            detected_style,
            proposals,
        };
    }

    // 1. God-files (>500 lines; High if >800 lines).
    let mut god_files: Vec<&IndexedFile> = source_files
        .iter()
        .copied()
        .filter(|f| f.lines > 500 && !is_ignored_for_god_file(&f.path))
        .collect();
    god_files.sort_by(|a, b| b.lines.cmp(&a.lines).then_with(|| a.path.cmp(&b.path)));
    if !god_files.is_empty() {
        let max_lines = god_files[0].lines;
        let severity = if max_lines > 800 {
            ProposalSeverity::High
        } else {
            ProposalSeverity::Medium
        };
        let affected_files: Vec<String> = god_files.iter().map(|f| f.path.clone()).collect();
        let top_path = &god_files[0].path;
        let stem = Path::new(top_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("module");
        proposals.push(StructureProposal {
            id: "god-files".to_string(),
            severity,
            title: crate::i18n::tr(
                "Large God-files ({count} files, max {max} lines)",
                "Крупные God-файлы ({count} шт., макс. {max} строк)",
            )
            .replace("{count}", &god_files.len().to_string())
            .replace("{max}", &max_lines.to_string()),
            reason: crate::i18n::tr(
                "Files over 500 lines mix multiple responsibilities, slow down reviews, and bloat LLM context.",
                "Файлы свыше 500 строк смешивают несколько зон ответственности, замедляют ревью и раздувают контекст LLM.",
            )
            .to_string(),
            affected_files,
            before_layout: crate::i18n::tr("{path} ({max} lines)", "{path} ({max} строк)")
                .replace("{path}", top_path)
                .replace("{max}", &max_lines.to_string()),
            after_layout: crate::i18n::tr(
                "{stem}/\n  mod.rs / __init__.py  # public facade\n  model.rs / types      # models and state\n  service.rs / ops      # core logic",
                "{stem}/\n  mod.rs / __init__.py  # публичный фасад\n  model.rs / types      # модели и состояние\n  service.rs / ops      # основная логика",
            )
            .replace("{stem}", stem),
            chat_prompt: crate::i18n::tr(
                "Split large file {path} into cohesive submodules without changing its public API and run tests.",
                "Разбей крупный файл {path} на связные подмодули без изменения публичного API и прогони тесты.",
            )
            .replace("{path}", top_path),
        });
    }

    // 2. Root clutter (>= 6 loose source files in repo root).
    let root_sources: Vec<String> = source_files
        .iter()
        .filter(|f| !f.path.contains('/'))
        .map(|f| f.path.clone())
        .collect();
    if root_sources.len() >= 6 {
        let sample = root_sources
            .iter()
            .take(6)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        proposals.push(StructureProposal {
            id: "root-clutter".to_string(),
            severity: ProposalSeverity::Medium,
            title: crate::i18n::tr(
                "Cluttered repository root ({count} source files)",
                "Перегруженный корень репозитория ({count} исх. файлов)",
            )
            .replace("{count}", &root_sources.len().to_string()),
            reason: crate::i18n::tr(
                "Too many loose source files in the root complicate navigation and module boundaries.",
                "В корне лежит слишком много разрозненных исходников — это усложняет навигацию и границы модулей.",
            )
            .to_string(),
            affected_files: root_sources,
            before_layout: sample,
            after_layout: crate::i18n::tr(
                "src/\n  core/      # shared modules\n  features/  # feature slices",
                "src/\n  core/      # общие модули\n  features/  # функциональные срезы",
            )
            .to_string(),
            chat_prompt: crate::i18n::tr(
                "Group loose source files from the repository root into src/ or feature modules and update imports.",
                "Сгруппируй исходники из корня репозитория в src/ или feature-модули с обновлением импортов.",
            )
            .to_string(),
        });
    }

    // 3. Dumping grounds (utils/helpers/misc/common/shared_utils dirs >= 4 files or utils.*/helpers.* > 250 lines).
    let mut dump_dirs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut dump_files: Vec<String> = Vec::new();
    for f in files {
        let segs: Vec<&str> = f.path.split('/').collect();
        for (i, seg) in segs[..segs.len().saturating_sub(1)].iter().enumerate() {
            let lower = seg.to_ascii_lowercase();
            if DUMPING_DIR_NAMES.contains(&lower.as_str()) {
                let dir_path = segs[..=i].join("/");
                dump_dirs.entry(dir_path).or_default().push(f.path.clone());
            }
        }
        if is_source_lang(&f.lang) && f.lines > 250 {
            let stem = Path::new(&f.path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(stem.as_str(), "utils" | "helpers") {
                dump_files.push(f.path.clone());
            }
        }
    }
    let mut dump_affected = Vec::new();
    for (_dir, dir_files) in dump_dirs {
        if dir_files.len() >= 4 {
            dump_affected.extend(dir_files);
        }
    }
    for df in dump_files {
        push_unique(&mut dump_affected, df);
    }
    if !dump_affected.is_empty() {
        proposals.push(StructureProposal {
            id: "dumping-grounds".to_string(),
            severity: ProposalSeverity::Medium,
            title: crate::i18n::tr(
                "Utility dumping grounds (utils/helpers/misc, {count} files)",
                "Свалки утилит (utils/helpers/misc, {count} файлов)",
            )
            .replace("{count}", &dump_affected.len().to_string()),
            reason: crate::i18n::tr(
                "utils/helpers/misc directories and bloated utils.* files accumulate unrelated code and create hidden coupling.",
                "Каталоги utils/helpers/misc и раздутые utils.* накапливают несвязанный код и создают скрытую связанность.",
            )
            .to_string(),
            affected_files: dump_affected.clone(),
            before_layout: crate::i18n::tr(
                "utils/ or helpers.* (scattered helpers)",
                "utils/ или helpers.* (разрозненные хелперы)",
            )
            .to_string(),
            after_layout: crate::i18n::tr(
                "features/<domain>/helpers  # colocated with owning feature",
                "features/<domain>/helpers  # рядом с владеющей фичей",
            )
            .to_string(),
            chat_prompt: crate::i18n::tr(
                "Move domain helpers out of utils/helpers into their owning features and keep only truly shared primitives.",
                "Перенеси доменные хелперы из utils/helpers внутрь владеющих фич и оставь только по-настоящему общие примитивы.",
            )
            .to_string(),
        });
    }

    // 4. Horizontal layer scatter (>= 3 of controllers, services, models, repositories, views).
    if scatter_layer_dirs.len() >= 3 {
        let layers: Vec<String> = scatter_layer_dirs.iter().cloned().collect();
        let affected_files: Vec<String> = source_files
            .iter()
            .filter(|f| {
                f.path
                    .split('/')
                    .any(|seg| SCATTER_LAYER_NAMES.contains(&seg.to_ascii_lowercase().as_str()))
            })
            .take(15)
            .map(|f| f.path.clone())
            .collect();
        proposals.push(StructureProposal {
            id: "horizontal-layer-scatter".to_string(),
            severity: ProposalSeverity::Medium,
            title: crate::i18n::tr(
                "Horizontal layer scatter ({layers})",
                "Горизонтальное расслоение ({layers})",
            )
            .replace("{layers}", &layers.join(", ")),
            reason: crate::i18n::tr(
                "Changing a single business feature requires editing files across 3+ technical layers.",
                "Изменение одной бизнес-фичи требует правки файлов сразу в 3+ технических слоях.",
            )
            .to_string(),
            affected_files,
            before_layout: layers.iter().map(|l| format!("{l}/")).collect::<Vec<_>>().join("\n"),
            after_layout: "features/<domain>/\n  handler + service + model + tests".to_string(),
            chat_prompt: crate::i18n::tr(
                "Migrate new features to an incremental Vertical Slice (features/<domain>/) without breaking existing layers.",
                "Переведи новые фичи на инкрементальный Vertical Slice (features/<domain>/) без ломки существующих слоёв.",
            )
            .to_string(),
        });
    }

    // 5. Missing .project-context/code-map.md
    if !workspace.join(".project-context/code-map.md").is_file() {
        proposals.push(StructureProposal {
            id: "missing-code-map".to_string(),
            severity: ProposalSeverity::Info,
            title: crate::i18n::tr(
                "Missing code map .project-context/code-map.md",
                "Отсутствует карта кода .project-context/code-map.md",
            )
            .to_string(),
            reason: crate::i18n::tr(
                "A live code map speeds up finding module boundaries and key symbols without rescanning.",
                "Живая карта кода ускоряет поиск границ модулей и ключевых символов без повторного сканирования.",
            )
            .to_string(),
            affected_files: vec![".project-context/code-map.md".to_string()],
            before_layout: crate::i18n::tr("(code map missing)", "(карта кода отсутствует)")
                .to_string(),
            after_layout: ".project-context/code-map.md".to_string(),
            chat_prompt: crate::i18n::tr(
                "Generate an up-to-date code map via [g] or write_code_map_md.",
                "Сгенерируй актуальную карту кода через [g] или write_code_map_md.",
            )
            .to_string(),
        });
    }

    // 6. Clean project fallback
    if proposals.is_empty() {
        proposals.push(StructureProposal {
            id: "structure-clean".to_string(),
            severity: ProposalSeverity::Info,
            title: crate::i18n::tr("Project structure is clean", "Структура проекта чистая")
                .to_string(),
            reason: crate::i18n::tr(
                "No critical God-files, utility dumping grounds, or excessive fragmentation found; refactoring is not needed.",
                "Критичных God-файлов, свалок утилит и лишней фрагментации не обнаружено; рефакторинг не требуется.",
            )
            .to_string(),
            affected_files: Vec::new(),
            before_layout: String::new(),
            after_layout: String::new(),
            chat_prompt: String::new(),
        });
    }

    StructureAudit {
        project_kind,
        detected_stack,
        detected_style,
        proposals,
    }
}

fn git_head_sha(workspace: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(workspace)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sha.is_empty() {
        None
    } else {
        Some(sha)
    }
}

/// Writes `.project-context/code-map.md` from `report` and symbol rows in `memory`.
pub fn write_code_map_md(
    workspace: &Path,
    report: &IndexReport,
    memory: &MemoryStore,
) -> Result<PathBuf, String> {
    let ctx_dir = workspace.join(".project-context");
    fs::create_dir_all(&ctx_dir)
        .map_err(|e| format!("failed to create {}: {e}", ctx_dir.display()))?;

    let symbols_by_path: HashMap<String, Vec<(usize, String, String)>> =
        memory.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT path, line, kind, name FROM code_symbols ORDER BY path, line")
                .map_err(|e| format!("prepare load symbols for code-map: {e}"))?;
            let mut map: HashMap<String, Vec<(usize, String, String)>> = HashMap::new();
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?.max(1) as usize,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                })
                .map_err(|e| format!("query symbols for code-map: {e}"))?;
            for row in rows {
                let (p, ln, kind, name) =
                    row.map_err(|e| format!("read symbol row for code-map: {e}"))?;
                map.entry(p).or_default().push((ln, kind, name));
            }
            Ok(map)
        })?;

    let header = match git_head_sha(workspace) {
        Some(sha) => format!("# Code map — built against {sha}"),
        None => format!("# Code map — Merkle {}", report.merkle_root),
    };

    let mut md = String::new();
    md.push_str(&header);
    md.push_str("\n\n## Module boundaries\n");
    if report.top_dirs.is_empty() {
        md.push_str("- `(empty)` — 0 files\n");
    } else {
        for (dir, cnt, lines) in report.top_dirs.iter().take(25) {
            let label = if dir == "(root)" {
                "(root)".to_string()
            } else {
                format!("{dir}/")
            };
            md.push_str(&format!("- `{label}` — {cnt} files, {lines} lines\n"));
        }
    }

    md.push_str("\n## Indexed files & key symbols\n");
    let mut ranked_files: Vec<&IndexedFile> = report.files.iter().collect();
    ranked_files.sort_by(|a, b| {
        is_source_lang(&b.lang)
            .cmp(&is_source_lang(&a.lang))
            .then_with(|| b.symbol_count.cmp(&a.symbol_count))
            .then_with(|| b.lines.cmp(&a.lines))
            .then_with(|| a.path.cmp(&b.path))
    });
    for f in ranked_files.into_iter().take(MAX_CODE_MAP_FILES) {
        let syms = symbols_by_path.get(&f.path);
        let first_line = syms.and_then(|v| v.first()).map_or(1, |s| s.0);
        let sym_summary = match syms {
            Some(v) if !v.is_empty() => v
                .iter()
                .take(5)
                .map(|(_, kind, name)| format!("{kind} `{name}`"))
                .collect::<Vec<_>>()
                .join(", "),
            _ => format!("{} ({} lines)", f.lang, f.lines),
        };
        md.push_str(&format!("- `{}:{first_line}` — {sym_summary}\n", f.path));
    }

    md.push_str("\n## Structure audit\n");
    let kind_lbl = match report.audit.project_kind {
        ProjectKind::New => "New",
        ProjectKind::Existing => "Existing",
    };
    let stack_lbl = if report.audit.detected_stack.is_empty() {
        "Unknown".to_string()
    } else {
        report.audit.detected_stack.join(", ")
    };
    md.push_str(&format!("- Kind: {kind_lbl}\n"));
    md.push_str(&format!("- Stack: {stack_lbl}\n"));
    md.push_str(&format!("- Style: {}\n", report.audit.detected_style));
    for p in &report.audit.proposals {
        let sev = match p.severity {
            ProposalSeverity::High => "HIGH",
            ProposalSeverity::Medium => "MEDIUM",
            ProposalSeverity::Info => "INFO",
        };
        md.push_str(&format!("- [{sev}] {}\n", p.title));
    }

    let map_path = ctx_dir.join("code-map.md");
    fs::write(&map_path, md).map_err(|e| format!("failed to write {}: {e}", map_path.display()))?;
    Ok(map_path)
}

/// Formats a compact repository map summary bounded to `max_chars` characters.
pub fn format_repo_map_summary(report: &IndexReport, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let dirs = report
        .top_dirs
        .iter()
        .take(5)
        .map(|(d, c, _)| format!("{d}({c})"))
        .collect::<Vec<_>>()
        .join(", ");
    let stack = if report.audit.detected_stack.is_empty() {
        "-".to_string()
    } else {
        report.audit.detected_stack.join("/")
    };
    let full = format!(
        "Merkle: {} | Files: {} | Symbols: {} | Stack: {} | Style: {} | Dirs: {}",
        report.merkle_root,
        report.total_files,
        report.total_symbols,
        stack,
        report.audit.detected_style,
        if dirs.is_empty() { "-" } else { &dirs }
    );
    if full.chars().count() <= max_chars {
        return full;
    }
    if max_chars <= 3 {
        return full.chars().take(max_chars).collect();
    }
    let mut clipped: String = full.chars().take(max_chars - 3).collect();
    clipped.push_str("...");
    clipped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_workspace(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("m_agi_code_idx_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp workspace");
        dir
    }

    fn write_rel(ws: &Path, rel: &str, content: &str) {
        let full = ws.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(full, content).expect("write test file");
    }

    #[test]
    fn merkle_incremental_reindex_skips_unchanged_and_updates_modified_and_deleted() {
        let ws = temp_workspace("merkle_inc");
        write_rel(&ws, ".gitignore", "*.log\nignored_dir/\n");
        write_rel(&ws, "debug.log", "ignored log");
        write_rel(&ws, "ignored_dir/skip.rs", "fn skipped() {}");
        write_rel(&ws, "target/out.rs", "fn built() {}");
        write_rel(&ws, "bin.dat", "\x00\x01\x02binary");
        write_rel(&ws, "src/a.rs", "pub fn alpha() {}\n");
        write_rel(&ws, "src/b.rs", "pub fn beta() {}\n");

        let memory = MemoryStore::open_for_workspace(&ws).expect("open memory store");
        let r1 = index_workspace(&ws, &memory).expect("first index");
        assert_eq!(r1.indexed_now, 3); // .gitignore, src/a.rs, src/b.rs
        assert_eq!(r1.skipped_unchanged, 0);
        assert_eq!(r1.removed_files, 0);
        assert_eq!(r1.merkle_root.len(), 16);

        // Second pass with no changes skips everything and keeps identical Merkle root.
        let r2 = index_workspace(&ws, &memory).expect("second index");
        assert_eq!(r2.indexed_now, 0);
        assert_eq!(r2.skipped_unchanged, 3);
        assert_eq!(r2.removed_files, 0);
        assert_eq!(r2.merkle_root, r1.merkle_root);

        // Modify src/a.rs and delete src/b.rs.
        write_rel(
            &ws,
            "src/a.rs",
            "pub fn alpha_v2() {}\npub struct AlphaCfg {}\n",
        );
        fs::remove_file(ws.join("src/b.rs")).expect("remove src/b.rs");

        let r3 = index_workspace(&ws, &memory).expect("third index");
        assert_eq!(r3.indexed_now, 1);
        assert_eq!(r3.skipped_unchanged, 1); // .gitignore unchanged; src/a.rs modified; src/b.rs deleted
        assert_ne!(r3.merkle_root, r1.merkle_root);
        assert_eq!(r3.removed_files, 1);

        let beta_hits = search_symbols(&memory, "beta", 10).expect("search beta");
        assert!(beta_hits.is_empty());
        let v2_hits = search_symbols(&memory, "alpha_v2", 10).expect("search alpha_v2");
        assert_eq!(v2_hits.len(), 1);
        assert_eq!(v2_hits[0].path, "src/a.rs");

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn extracts_symbols_across_rust_python_ts_go_and_searches_fts() {
        let ws = temp_workspace("multi_lang");
        write_rel(
            &ws,
            "src/lib.rs",
            "use std::collections::HashMap;\npub struct EngineState {}\npub async fn run_engine() {}\n",
        );
        write_rel(
            &ws,
            "app/worker.py",
            "import os, sys\nfrom pathlib import Path\nclass TaskRunner:\n    pass\nasync def dispatch_job():\n    return 1\n",
        );
        write_rel(
            &ws,
            "web/client.ts",
            "import { fetchJson } from './http';\nexport interface ApiConfig { url: string; }\nexport async function submitOrder() {}\n",
        );
        write_rel(
            &ws,
            "cmd/srv.go",
            "package main\nimport (\n    \"fmt\"\n    \"net/http\"\n)\ntype Server struct {}\nfunc (s *Server) StartServer() {}\n",
        );

        let memory = MemoryStore::open_for_workspace(&ws).expect("open store");
        let report = index_workspace(&ws, &memory).expect("index multi_lang");
        assert_eq!(report.total_files, 4);

        let rs_file = report
            .files
            .iter()
            .find(|f| f.path == "src/lib.rs")
            .expect("rust file");
        assert_eq!(rs_file.imports, vec!["std::collections::HashMap"]);

        let py_file = report
            .files
            .iter()
            .find(|f| f.path == "app/worker.py")
            .expect("py file");
        assert_eq!(py_file.imports, vec!["os", "sys", "pathlib"]);

        let ts_file = report
            .files
            .iter()
            .find(|f| f.path == "web/client.ts")
            .expect("ts file");
        assert_eq!(ts_file.imports, vec!["./http"]);

        let go_file = report
            .files
            .iter()
            .find(|f| f.path == "cmd/srv.go")
            .expect("go file");
        assert_eq!(go_file.imports, vec!["fmt", "net/http"]);

        assert_eq!(
            search_symbols(&memory, "EngineState", 5)
                .expect("fts rust")
                .len(),
            1
        );
        assert_eq!(
            search_symbols(&memory, "dispatch_job", 5)
                .expect("fts python")
                .len(),
            1
        );
        assert_eq!(
            search_symbols(&memory, "submitOrder", 5)
                .expect("fts ts")
                .len(),
            1
        );
        assert_eq!(
            search_symbols(&memory, "StartServer", 5)
                .expect("fts go")
                .len(),
            1
        );

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn structure_analyzer_detects_new_and_existing_project_smells() {
        let new_ws = temp_workspace("struct_new");
        write_rel(&new_ws, "Cargo.toml", "[package]\nname = \"demo\"\n");
        write_rel(&new_ws, "src/main.rs", "fn main() {}\n");
        let new_files = vec![
            IndexedFile {
                path: "Cargo.toml".into(),
                content_hash: "0".repeat(16),
                lang: "toml".into(),
                lines: 2,
                symbol_count: 1,
                imports: Vec::new(),
            },
            IndexedFile {
                path: "src/main.rs".into(),
                content_hash: "1".repeat(16),
                lang: "rust".into(),
                lines: 1,
                symbol_count: 1,
                imports: Vec::new(),
            },
        ];
        let new_audit = analyze_structure(&new_ws, &new_files);
        assert_eq!(new_audit.project_kind, ProjectKind::New);
        assert_eq!(new_audit.detected_style, "New / Bootstrap");
        assert!(new_audit
            .proposals
            .iter()
            .any(|p| p.id == "new-project-scaffold"));
        let _ = fs::remove_dir_all(&new_ws);

        let messy_ws = temp_workspace("struct_messy");
        let mut messy_files = Vec::new();
        for i in 0..6 {
            messy_files.push(IndexedFile {
                path: format!("root_{i}.py"),
                content_hash: "a".repeat(16),
                lang: "python".into(),
                lines: 20,
                symbol_count: 1,
                imports: Vec::new(),
            });
        }
        messy_files.push(IndexedFile {
            path: "controllers/user.py".into(),
            content_hash: "b".repeat(16),
            lang: "python".into(),
            lines: 850,
            symbol_count: 12,
            imports: Vec::new(),
        });
        messy_files.push(IndexedFile {
            path: "services/user.py".into(),
            content_hash: "c".repeat(16),
            lang: "python".into(),
            lines: 40,
            symbol_count: 2,
            imports: Vec::new(),
        });
        messy_files.push(IndexedFile {
            path: "models/user.py".into(),
            content_hash: "d".repeat(16),
            lang: "python".into(),
            lines: 40,
            symbol_count: 2,
            imports: Vec::new(),
        });
        for i in 0..4 {
            messy_files.push(IndexedFile {
                path: format!("utils/helper_{i}.py"),
                content_hash: "e".repeat(16),
                lang: "python".into(),
                lines: 30,
                symbol_count: 1,
                imports: Vec::new(),
            });
        }

        let messy_audit = analyze_structure(&messy_ws, &messy_files);
        assert_eq!(messy_audit.project_kind, ProjectKind::Existing);
        let ids: Vec<&str> = messy_audit
            .proposals
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert!(ids.contains(&"god-files"));
        assert!(ids.contains(&"root-clutter"));
        assert!(ids.contains(&"dumping-grounds"));
        assert!(ids.contains(&"horizontal-layer-scatter"));
        assert!(ids.contains(&"missing-code-map"));
        let god = messy_audit
            .proposals
            .iter()
            .find(|p| p.id == "god-files")
            .expect("god-files");
        assert_eq!(god.severity, ProposalSeverity::High);
        let _ = fs::remove_dir_all(&messy_ws);

        let clean_ws = temp_workspace("struct_clean");
        write_rel(
            &clean_ws,
            ".project-context/code-map.md",
            "# Code map — Merkle 0000000000000000\n",
        );
        let clean_files = vec![
            IndexedFile {
                path: "features/auth/handler.rs".into(),
                content_hash: "1".repeat(16),
                lang: "rust".into(),
                lines: 80,
                symbol_count: 3,
                imports: Vec::new(),
            },
            IndexedFile {
                path: "features/auth/service.rs".into(),
                content_hash: "2".repeat(16),
                lang: "rust".into(),
                lines: 120,
                symbol_count: 4,
                imports: Vec::new(),
            },
            IndexedFile {
                path: "features/billing/handler.rs".into(),
                content_hash: "3".repeat(16),
                lang: "rust".into(),
                lines: 90,
                symbol_count: 3,
                imports: Vec::new(),
            },
            IndexedFile {
                path: "features/billing/service.rs".into(),
                content_hash: "4".repeat(16),
                lang: "rust".into(),
                lines: 110,
                symbol_count: 4,
                imports: Vec::new(),
            },
        ];
        let clean_audit = analyze_structure(&clean_ws, &clean_files);
        assert_eq!(clean_audit.project_kind, ProjectKind::Existing);
        assert_eq!(clean_audit.detected_style, "Vertical Slice / Feature-Based");
        assert_eq!(clean_audit.proposals.len(), 1);
        assert_eq!(clean_audit.proposals[0].id, "structure-clean");
        let _ = fs::remove_dir_all(&clean_ws);
    }

    #[test]
    fn writes_valid_code_map_md_file() {
        let ws = temp_workspace("code_map");
        write_rel(&ws, "Cargo.toml", "[package]\nname = \"demo\"\n");
        write_rel(&ws, "src/main.rs", "fn main() {}\nfn helper() {}\n");
        write_rel(&ws, "src/lib.rs", "pub struct App {}\n");

        let memory = MemoryStore::open_for_workspace(&ws).expect("open store");
        let report = index_workspace(&ws, &memory).expect("index ws");
        let map_path = write_code_map_md(&ws, &report, &memory).expect("write code-map.md");
        assert!(map_path.ends_with(".project-context/code-map.md"));

        let text = fs::read_to_string(&map_path).expect("read code-map.md");
        let first_line = text.lines().next().unwrap_or("");
        assert!(first_line.starts_with("# Code map — "));
        assert!(text.contains("## Module boundaries"));
        assert!(text.contains("## Indexed files & key symbols"));
        assert!(text.contains("src/main.rs:1"));
        assert!(text.contains("src/lib.rs:1"));
        assert!(text.contains("## Structure audit"));

        let summary = format_repo_map_summary(&report, 80);
        assert!(summary.chars().count() <= 80);
        assert!(summary.contains("Merkle:"));

        let _ = fs::remove_dir_all(&ws);
    }
}

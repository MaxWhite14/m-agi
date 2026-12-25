//! Workspace-bounded tool execution and provider tool schemas.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const MAX_HITS: usize = 60;
const MAX_SEARCH_FILE_BYTES: u64 = 512 * 1024;
const SKIP_DIRS: &[&str] = &[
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
];
const SHELL_TIMEOUT_SECS: u64 = 30;
const SPECS_JSON: &str = r#"[{"name":"read_file","desc":"Read a line range from a file.","schema":{"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer"},"end_line":{"type":"integer"}},"required":["path"]}},{"name":"write_file","desc":"Write text to a workspace file.","schema":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}},{"name":"edit_file","desc":"Replace a single exact occurrence of old_string with new_string in a workspace file.","schema":{"type":"object","properties":{"path":{"type":"string"},"old_string":{"type":"string"},"new_string":{"type":"string"}},"required":["path","old_string","new_string"]}},{"name":"search_text","desc":"Search workspace files for text.","schema":{"type":"object","properties":{"pattern":{"type":"string"}},"required":["pattern"]}},{"name":"verify_diff","desc":"Run workspace diff verification.","schema":{"type":"object","properties":{}}},{"name":"run_shell","desc":"Run a shell command in workspace.","schema":{"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}}]"#;

/// Executes bounded filesystem, search, diff-verification, and optional shell tools.
#[derive(Debug, Clone)]
pub struct ToolExecutor {
    pub workspace: PathBuf,
    pub allow_shell: bool,
}

impl ToolExecutor {
    /// Creates a new tool executor rooted at `workspace`.
    pub fn new(workspace: PathBuf, allow_shell: bool) -> Self {
        Self {
            workspace,
            allow_shell,
        }
    }

    fn canon_ws(&self) -> Result<PathBuf, String> {
        fs::canonicalize(&self.workspace).map_err(|e| format!("workspace error: {e}"))
    }

    /// Resolves `rel` inside `self.workspace`, blocking traversal and symlink escapes.
    pub fn resolve_safe_path(&self, rel: &str) -> Result<PathBuf, String> {
        let trimmed = rel.trim();
        if trimmed.is_empty() {
            return Err("empty path".into());
        }
        let ws = self.canon_ws()?;
        let cand = Path::new(trimmed);
        let abs = cand.is_absolute();
        let mut out = if abs { PathBuf::new() } else { ws.clone() };
        let min_d = if abs { 0 } else { ws.components().count() };
        for comp in cand.components() {
            match comp {
                Component::RootDir if abs => out.push("/"),
                Component::Normal(s) => out.push(s),
                Component::CurDir => {}
                Component::ParentDir if out.components().count() > min_d => {
                    out.pop();
                }
                _ => return Err(format!("path escapes workspace: {rel}")),
            }
        }
        let mut probe = out.clone();
        while !probe.exists() && probe.pop() {}
        let canon = fs::canonicalize(&probe).map_err(|e| e.to_string())?;
        if canon.starts_with(&ws) {
            Ok(out)
        } else {
            Err(format!("path escapes workspace: {rel}"))
        }
    }

    /// Dispatches a named tool call with JSON arguments.
    pub fn execute(&self, name: &str, args_json: &str) -> Result<String, String> {
        let args: Value = if args_json.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args_json).map_err(|e| e.to_string())?
        };
        match name {
            "read_file" => self.tool_read_file(&args),
            "write_file" => self.tool_write_file(&args),
            "edit_file" => self.tool_edit_file(&args),
            "search_text" => self.tool_search_text(&args),
            "verify_diff" => self.tool_verify_diff(),
            "run_shell" => self.tool_run_shell(&args),
            other => Err(format!("unknown tool: {other}")),
        }
    }

    fn tool_read_file(&self, args: &Value) -> Result<String, String> {
        let rel = args["path"].as_str().ok_or("missing path")?;
        let text = fs::read_to_string(self.resolve_safe_path(rel)?).map_err(|e| e.to_string())?;
        let start = args["start_line"].as_u64().unwrap_or(1).max(1) as usize;
        let def_end = start as u64 + 119;
        let end = args["end_line"]
            .as_u64()
            .unwrap_or(def_end)
            .max(start as u64) as usize;
        let mut out = Vec::new();
        for (i, l) in text.lines().enumerate() {
            if i + 1 >= start && i < end {
                out.push(format!("{}: {l}", i + 1));
            }
        }
        Ok(out.join("\n"))
    }

    fn tool_write_file(&self, args: &Value) -> Result<String, String> {
        let rel = args["path"].as_str().ok_or("missing path")?;
        let content = args["content"].as_str().ok_or("missing content")?;
        let path = self.resolve_safe_path(rel)?;
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        fs::write(&path, content.as_bytes()).map_err(|e| e.to_string())?;
        Ok(format!("wrote {} bytes to {rel}", content.len()))
    }

    fn tool_edit_file(&self, args: &Value) -> Result<String, String> {
        let rel = args["path"].as_str().ok_or("missing path")?;
        let old_str = args["old_string"].as_str().ok_or("missing old_string")?;
        if old_str.is_empty() {
            return Err("old_string cannot be empty".into());
        }
        let new_str = args["new_string"].as_str().ok_or("missing new_string")?;
        let path = self.resolve_safe_path(rel)?;
        let text = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        match text.matches(old_str).count() {
            0 => Err(format!("old_string not found in {rel}")),
            1 => {
                let updated = text.replacen(old_str, new_str, 1);
                fs::write(&path, updated.as_bytes()).map_err(|e| e.to_string())?;
                Ok(format!(
                    "edited {rel} (1 unique replacement, {} bytes)",
                    updated.len()
                ))
            }
            n => Err(format!(
                "old_string matched {n} times in {rel}; include more context for a unique match"
            )),
        }
    }

    fn tool_search_text(&self, args: &Value) -> Result<String, String> {
        let pat = args["pattern"].as_str().map(str::trim).unwrap_or("");
        if pat.is_empty() {
            return Err("missing pattern".into());
        }
        let ws = self.canon_ws()?;
        let ignore_rules = load_gitignore_rules(&ws);
        let (mut hits, mut stack) = (Vec::new(), vec![ws.clone()]);
        while let Some(dir) = stack.pop() {
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            let mut paths: Vec<_> = rd.flatten().map(|e| e.path()).collect();
            paths.sort();
            for p in paths {
                if hits.len() >= MAX_HITS {
                    return Ok(hits.join("\n"));
                }
                let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let is_dir = p.is_dir();
                let rel_path = p.strip_prefix(&ws).unwrap_or(&p);
                let rel_slash = rel_to_slash(rel_path);
                if is_dir && SKIP_DIRS.contains(&name) {
                    continue;
                }
                if is_gitignored(&ignore_rules, &rel_slash, name, is_dir) {
                    continue;
                }
                if is_dir {
                    stack.push(p);
                    continue;
                }
                let Ok(meta) = fs::metadata(&p) else {
                    continue;
                };
                if meta.len() > MAX_SEARCH_FILE_BYTES {
                    continue;
                }
                let Ok(bytes) = fs::read(&p) else {
                    continue;
                };
                if bytes.len() as u64 > MAX_SEARCH_FILE_BYTES
                    || bytes[..bytes.len().min(1024)].contains(&0)
                {
                    continue;
                }
                let Ok(txt) = String::from_utf8(bytes) else {
                    continue;
                };
                for (i, l) in txt.lines().enumerate() {
                    if l.contains(pat) {
                        hits.push(format!("{rel_slash}:{}: {}", i + 1, l.trim()));
                    }
                    if hits.len() >= MAX_HITS {
                        break;
                    }
                }
            }
        }
        Ok(hits.join("\n"))
    }

    fn tool_verify_diff(&self) -> Result<String, String> {
        let ws = self.canon_ws()?;
        let p1 = ws.join("scripts/security/verify_diff.py");
        let p2 = ws.join(".codex/scripts/verify_diff.py");
        let script = if p1.is_file() {
            p1
        } else if p2.is_file() {
            p2
        } else {
            return Err("verify_diff.py not found".into());
        };
        let mut c = Command::new("python3");
        c.args(["-B"]).arg(script).current_dir(&ws);
        format_out(c.output().map_err(|e| e.to_string())?, "verify_diff")
    }

    fn tool_run_shell(&self, args: &Value) -> Result<String, String> {
        if !self.allow_shell {
            return Err("run_shell is disabled".into());
        }
        let cmd = args["command"].as_str().map(str::trim).unwrap_or("");
        if cmd.is_empty() {
            return Err("missing command".into());
        }
        if is_dangerous_shell_command(cmd) {
            return Err(format!("blocked dangerous command: {cmd}"));
        }
        let mut c = Command::new("sh");
        c.args(["-c", cmd])
            .current_dir(self.canon_ws()?)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(SHELL_TIMEOUT_SECS);
        while child.try_wait().map_err(|e| e.to_string())?.is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err("shell command timed out".into());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        format_out(out, "shell")
    }
}

struct GitignoreRule {
    pattern: String,
    dir_only: bool,
    has_slash: bool,
}

fn load_gitignore_rules(ws: &Path) -> Vec<GitignoreRule> {
    let Ok(raw) = fs::read_to_string(ws.join(".gitignore")) else {
        return Vec::new();
    };
    let mut rules = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            continue;
        }
        let dir_only = trimmed.ends_with('/');
        let mut pat = trimmed.trim_start_matches('/');
        if dir_only {
            pat = pat.trim_end_matches('/');
        }
        if pat.is_empty() {
            continue;
        }
        let has_slash = trimmed.starts_with('/') || pat.contains('/');
        rules.push(GitignoreRule {
            pattern: pat.to_string(),
            dir_only,
            has_slash,
        });
    }
    rules
}

fn rel_to_slash(rel: &Path) -> String {
    rel.components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn glob_match(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_chars(&p, &t)
}

fn glob_match_chars(p: &[char], t: &[char]) -> bool {
    if p.is_empty() {
        return t.is_empty();
    }
    if p[0] == '*' {
        let is_double = p.get(1) == Some(&'*');
        let rest_p = if is_double {
            if p.get(2) == Some(&'/') {
                &p[3..]
            } else {
                &p[2..]
            }
        } else {
            &p[1..]
        };
        if is_double && p.get(2) == Some(&'/') && glob_match_chars(rest_p, t) {
            return true;
        }
        for i in 0..=t.len() {
            if !is_double && i > 0 && t[i - 1] == '/' {
                break;
            }
            if glob_match_chars(rest_p, &t[i..]) {
                return true;
            }
        }
        return false;
    }
    if t.is_empty() {
        return false;
    }
    if (p[0] == '?' && t[0] != '/') || p[0] == t[0] {
        return glob_match_chars(&p[1..], &t[1..]);
    }
    false
}

fn is_gitignored(rules: &[GitignoreRule], rel_slash: &str, name: &str, is_dir: bool) -> bool {
    for rule in rules {
        if rule.dir_only && !is_dir {
            continue;
        }
        let pat = rule.pattern.as_str();
        if !rule.has_slash {
            if name == pat || glob_match(pat, name) {
                return true;
            }
        } else if rel_slash == pat
            || rel_slash
                .strip_prefix(pat)
                .is_some_and(|rest| rest.starts_with('/'))
            || glob_match(pat, rel_slash)
        {
            return true;
        }
    }
    false
}

fn format_out(out: Output, label: &str) -> Result<String, String> {
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if out.status.success() {
        Ok(text.trim().into())
    } else {
        Err(format!("{label} ({}): {}", out.status, text.trim()))
    }
}

/// Returns `true` when a shell command matches known destructive patterns.
pub fn is_dangerous_shell_command(cmd: &str) -> bool {
    let norm = cmd
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let bad = "rm -rf /|rm -fr /|rm -rf /*|rm -fr /*|mkfs|git push --force|git push -f|dd if=|:(){:|:&};:";
    bad.split('|').any(|p| norm.contains(p))
}

fn map_specs(openai: bool) -> Value {
    let specs: Vec<Value> = serde_json::from_str(SPECS_JSON).unwrap_or_default();
    let arr = specs.into_iter().map(|s| {
        if openai { json!({"type":"function","function":{"name":s["name"],"description":s["desc"],"parameters":s["schema"]}}) }
        else { json!({"name":s["name"],"description":s["desc"],"input_schema":s["schema"]}) }
    }).collect();
    Value::Array(arr)
}

/// Returns OpenAI Chat Completions tool definitions for workspace tools.
pub fn openai_tool_schemas() -> Value {
    map_specs(true)
}

/// Returns Anthropic Messages tool definitions for workspace tools.
pub fn anthropic_tool_schemas() -> Value {
    map_specs(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_guard_rw_search_and_shell_blocker() {
        let ws = std::env::temp_dir().join(format!("m_agi_tools_{}", std::process::id()));
        let _ = fs::remove_dir_all(&ws);
        fs::create_dir_all(&ws).expect("create temp ws");
        let exec = ToolExecutor::new(ws.clone(), true);
        assert!(exec.resolve_safe_path("../../etc/passwd").is_err());
        assert!(exec.resolve_safe_path("/etc/passwd").is_err());
        assert!(exec.resolve_safe_path("sub/../inside.txt").is_ok());
        let wa = r#"{"path":"src/a.txt","content":"a\nbeta\nc"}"#;
        let ra = r#"{"path":"src/a.txt","start_line":2,"end_line":3}"#;
        assert!(exec.execute("write_file", wa).expect("w").contains("wrote"));
        assert_eq!(exec.execute("read_file", ra).expect("r"), "2: beta\n3: c");
        let s = exec.execute("search_text", r#"{"pattern":"beta"}"#);
        assert!(s.expect("s").contains("src/a.txt:2: beta"));
        let bad = "rm -rf /|mkfs.ext4 /dev/sda1|git push --force|dd if=/dev/zero";
        assert!(bad.split('|').all(is_dangerous_shell_command));
        assert!(!is_dangerous_shell_command("cargo test --lib"));
        let sh = exec.execute("run_shell", r#"{"command":"rm -rf /"}"#);
        assert!(sh.is_err());
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn edit_file_replaces_unique_and_rejects_missing_or_ambiguous() {
        let ws = std::env::temp_dir().join(format!("m_agi_edit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&ws);
        fs::create_dir_all(&ws).expect("create temp ws");
        let exec = ToolExecutor::new(ws.clone(), false);
        exec.execute(
            "write_file",
            r#"{"path":"src/lib.rs","content":"fn a() {}\nfn dup() {}\nfn dup() {}\n"}"#,
        )
        .expect("seed file");

        let ok = exec
            .execute(
                "edit_file",
                r#"{"path":"src/lib.rs","old_string":"fn a() {}","new_string":"fn a() -> i32 { 1 }"} "#,
            )
            .expect("unique edit");
        assert!(ok.contains("edited src/lib.rs (1 unique replacement,"));
        let content = fs::read_to_string(ws.join("src/lib.rs")).expect("read edited");
        assert!(content.starts_with("fn a() -> i32 { 1 }\n"));

        let missing = exec
            .execute(
                "edit_file",
                r#"{"path":"src/lib.rs","old_string":"not_here","new_string":"x"}"#,
            )
            .expect_err("missing must fail");
        assert!(missing.contains("not found"));

        let ambiguous = exec
            .execute(
                "edit_file",
                r#"{"path":"src/lib.rs","old_string":"fn dup() {}","new_string":"fn x() {}"}"#,
            )
            .expect_err("ambiguous must fail");
        assert!(ambiguous.contains("matched 2 times") && ambiguous.contains("unique match"));

        let empty = exec
            .execute(
                "edit_file",
                r#"{"path":"src/lib.rs","old_string":"","new_string":"x"}"#,
            )
            .expect_err("empty old_string must fail");
        assert_eq!(empty, "old_string cannot be empty");

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn search_text_respects_gitignore_and_skips_node_modules_and_venv() {
        let ws = std::env::temp_dir().join(format!("m_agi_search_{}", std::process::id()));
        let _ = fs::remove_dir_all(&ws);
        fs::create_dir_all(ws.join("src")).expect("src");
        fs::create_dir_all(ws.join("node_modules/pkg")).expect("node_modules");
        fs::create_dir_all(ws.join(".venv/lib")).expect(".venv");
        fs::create_dir_all(ws.join("ignored_dir")).expect("ignored_dir");
        fs::create_dir_all(ws.join("secret")).expect("secret");

        fs::write(
            ws.join(".gitignore"),
            "# comment\n\n!keep.log\nignored_dir/\n*.log\nsecret/token.txt\n",
        )
        .expect(".gitignore");
        fs::write(ws.join("src/main.rs"), "let marker = \"FINDME\";\n").expect("main.rs");
        fs::write(ws.join("node_modules/pkg/index.js"), "FINDME\n").expect("node_modules file");
        fs::write(ws.join(".venv/lib/mod.py"), "FINDME\n").expect("venv file");
        fs::write(ws.join("ignored_dir/notes.txt"), "FINDME\n").expect("ignored_dir file");
        fs::write(ws.join("app.log"), "FINDME\n").expect("log file");
        fs::write(ws.join("secret/token.txt"), "FINDME\n").expect("secret file");
        fs::write(ws.join("src/bin.dat"), b"FINDME\0binary").expect("binary file");
        let big = vec![b'a'; (512 * 1024) + 16];
        let mut big_with_needle = big;
        big_with_needle[..6].copy_from_slice(b"FINDME");
        fs::write(ws.join("src/huge.txt"), big_with_needle).expect("huge file");

        let exec = ToolExecutor::new(ws.clone(), false);
        let hits = exec
            .execute("search_text", r#"{"pattern":"FINDME"}"#)
            .expect("search");
        assert_eq!(hits, "src/main.rs:1: let marker = \"FINDME\";");
        let _ = fs::remove_dir_all(&ws);
    }
}

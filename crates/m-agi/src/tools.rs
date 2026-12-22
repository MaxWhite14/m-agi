//! Workspace-bounded tool execution and provider tool schemas.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const MAX_HITS: usize = 60;
const SHELL_TIMEOUT_SECS: u64 = 30;
const SPECS_JSON: &str = r#"[{"name":"read_file","desc":"Read a line range from a file.","schema":{"type":"object","properties":{"path":{"type":"string"},"start_line":{"type":"integer"},"end_line":{"type":"integer"}},"required":["path"]}},{"name":"write_file","desc":"Write text to a workspace file.","schema":{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}},{"name":"search_text","desc":"Search workspace files for text.","schema":{"type":"object","properties":{"pattern":{"type":"string"}},"required":["pattern"]}},{"name":"verify_diff","desc":"Run workspace diff verification.","schema":{"type":"object","properties":{}}},{"name":"run_shell","desc":"Run a shell command in workspace.","schema":{"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}}]"#;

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

    fn tool_search_text(&self, args: &Value) -> Result<String, String> {
        let pat = args["pattern"].as_str().map(str::trim).unwrap_or("");
        if pat.is_empty() {
            return Err("missing pattern".into());
        }
        let ws = self.canon_ws()?;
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
                if p.is_dir() {
                    if name != ".git" && name != "target" {
                        stack.push(p);
                    }
                    continue;
                }
                let Ok(txt) = fs::read_to_string(&p) else {
                    continue;
                };
                let rel = p.strip_prefix(&ws).unwrap_or(&p).display();
                for (i, l) in txt.lines().enumerate() {
                    if l.contains(pat) {
                        hits.push(format!("{rel}:{}: {}", i + 1, l.trim()));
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
}

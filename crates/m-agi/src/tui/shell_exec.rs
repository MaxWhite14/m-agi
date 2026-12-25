//! Asynchronous `!` shell/script execution engine, history matcher, and LLM context formatter.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Instant;

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::i18n::tr;

use super::markdown::sanitize_terminal_text;

/// Maximum visual lines streamed into the chat card before summarizing middle/tail.
pub const MAX_VISUAL_SHELL_LINES: usize = 300;
/// Maximum characters injected into `ContextEngine` for the next LLM prompt.
pub const MAX_CONTEXT_SHELL_CHARS: usize = 6_000;

/// Streaming output and completion events emitted by a `!` shell execution task.
#[derive(Debug, Clone)]
pub enum ShellBgEvent {
    Line {
        turn_seq: u64,
        line: String,
    },
    Finished {
        turn_seq: u64,
        command: String,
        exit_code: Option<i32>,
        duration_ms: u64,
        error: Option<String>,
    },
}

/// Extracts the command/script after a leading `!` prefix (ignoring leading whitespace).
pub fn extract_bang_command(input: &str) -> Option<&str> {
    input.trim_start().strip_prefix('!')
}

/// Returns `true` when `input` targets local `!` shell execution.
pub fn is_bang_input(input: &str) -> bool {
    extract_bang_command(input).is_some()
}

/// Matches recent `!` shell history items for single-line `!` prompts (up to 8 entries).
pub fn match_shell_history(input: &str, history: &[String]) -> Vec<String> {
    if input.contains('\n') {
        return Vec::new();
    }
    let Some(raw_q) = extract_bang_command(input) else {
        return Vec::new();
    };
    let q = raw_q.trim().to_lowercase();
    let trimmed_input = input.trim();
    let mut seen = HashSet::new();
    let mut prefix_matches = Vec::new();
    let mut substring_matches = Vec::new();

    for cmd in history.iter().rev() {
        if cmd.trim().is_empty() || !seen.insert(cmd.as_str()) {
            continue;
        }
        let formatted = format!("!{cmd}");
        if q.is_empty() {
            prefix_matches.push(formatted);
            if prefix_matches.len() >= 8 {
                break;
            }
            continue;
        }
        if formatted == trimmed_input {
            continue;
        }
        let lower = cmd.to_lowercase();
        if lower.starts_with(&q) {
            prefix_matches.push(formatted);
        } else if lower.contains(&q) {
            substring_matches.push(formatted);
        }
    }

    prefix_matches.extend(substring_matches);
    prefix_matches.truncate(8);
    prefix_matches
}

/// Formats a `◈ [SHELL]` chat message body with fenced raw output and optional status footer.
pub fn render_shell_card_markdown(
    command: &str,
    lines: &[String],
    overflow_count: usize,
    status_footer: Option<&str>,
) -> String {
    let safe_cmd = command.replace('`', "'").replace('\n', " ↵ ");
    let mut out = format!("`$ {safe_cmd}`");

    if !lines.is_empty() || status_footer.is_none() {
        out.push_str("\n```text\n");
        if lines.is_empty() {
            out.push_str(tr("(running...)", "(выполняется...)"));
        } else {
            out.push_str(&lines.join("\n"));
        }
        if overflow_count > 0 {
            out.push_str(&format!(
                "\n… (+{overflow_count} {})",
                tr("lines hidden", "строк скрыто")
            ));
        }
        out.push_str("\n```");
    } else {
        out.push_str(tr("\n*(empty output)*", "\n*(пустой вывод)*"));
    }

    if let Some(footer) = status_footer {
        out.push('\n');
        out.push_str(footer);
    }

    out
}

/// Formats an executed `!` shell turn for injection into `ContextEngine` for the next LLM prompt.
pub fn format_shell_turn_for_context(
    command: &str,
    raw_output: &str,
    exit_code: Option<i32>,
) -> String {
    const HEAD_CHARS: usize = 2_400;
    const TAIL_CHARS: usize = 3_200;

    let total_chars = raw_output.chars().count();
    let body = if raw_output.trim().is_empty() {
        "(no output)".to_string()
    } else if total_chars > MAX_CONTEXT_SHELL_CHARS {
        let head: String = raw_output.chars().take(HEAD_CHARS).collect();
        let skip = total_chars.saturating_sub(TAIL_CHARS);
        let tail: String = raw_output.chars().skip(skip).collect();
        format!("{head}\n... [middle output truncated] ...\n{tail}")
    } else {
        raw_output.trim_end_matches('\n').to_string()
    };

    let code = exit_code.unwrap_or(-1);
    format!("[USER EXECUTED LOCAL SHELL SCRIPT]\n$ {command}\n[EXIT CODE: {code}]\n{body}")
}

/// Spawns an async shell command in `workspace`, streaming sanitized stdout/stderr and completion.
pub fn spawn_shell_command<F>(
    turn_seq: u64,
    command: String,
    workspace: PathBuf,
    send: F,
) -> AbortHandle
where
    F: Fn(ShellBgEvent) + Send + Sync + 'static,
{
    let handle = tokio::spawn(async move {
        let started = Instant::now();
        let shell = if Path::new("/bin/bash").is_file() {
            "/bin/bash"
        } else {
            "sh"
        };
        let mut cmd = Command::new(shell);
        cmd.arg("-c")
            .arg(&command)
            .current_dir(&workspace)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env("M_AGI_SUBPROCESS", "1");

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                send(ShellBgEvent::Finished {
                    turn_seq,
                    command,
                    exit_code: None,
                    duration_ms: 0,
                    error: Some(err.to_string()),
                });
                return;
            }
        };

        let (tx_out, mut rx) = mpsc::channel::<String>(256);
        let tx_err = tx_out.clone();

        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if tx_out.send(line).await.is_err() {
                        break;
                    }
                }
            });
        } else {
            drop(tx_out);
        }

        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if tx_err.send(line).await.is_err() {
                        break;
                    }
                }
            });
        } else {
            drop(tx_err);
        }

        while let Some(line) = rx.recv().await {
            let clean = sanitize_terminal_text(&line);
            send(ShellBgEvent::Line {
                turn_seq,
                line: clean,
            });
        }

        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        match child.wait().await {
            Ok(status) => send(ShellBgEvent::Finished {
                turn_seq,
                command,
                exit_code: status.code(),
                duration_ms,
                error: None,
            }),
            Err(err) => send(ShellBgEvent::Finished {
                turn_seq,
                command,
                exit_code: None,
                duration_ms,
                error: Some(err.to_string()),
            }),
        }
    });

    handle.abort_handle()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_bang_command_handles_whitespace_and_plain_text() {
        assert_eq!(extract_bang_command("!git status"), Some("git status"));
        assert_eq!(extract_bang_command("  !ls -la"), Some("ls -la"));
        assert_eq!(extract_bang_command("!"), Some(""));
        assert_eq!(extract_bang_command("hello !world"), None);
        assert!(is_bang_input("  !pwd"));
        assert!(!is_bang_input("/help"));
    }

    #[test]
    fn match_shell_history_dedups_sorts_prefixes_and_caps_at_eight() {
        let history = vec![
            "echo git".to_string(),
            "cargo test".to_string(),
            "git diff".to_string(),
            "git log".to_string(),
            "git status".to_string(),
            "git branch".to_string(),
            "git fetch".to_string(),
            "git pull".to_string(),
            "git stash".to_string(),
            "git show".to_string(),
            "git diff".to_string(),
            "pytest -q".to_string(),
        ];

        let bare = match_shell_history("!", &history);
        assert_eq!(bare.len(), 8);
        assert_eq!(bare[0], "!pytest -q");
        assert_eq!(bare[1], "!git diff");

        let filtered = match_shell_history("!git", &history);
        assert_eq!(filtered.len(), 8);
        assert!(filtered.iter().all(|item| item.starts_with("!git")));
        assert_eq!(filtered[0], "!git diff");
        assert!(!filtered.contains(&"!echo git".to_string()));

        let with_substring =
            match_shell_history("!git", &["echo git".to_string(), "git status".to_string()]);
        assert_eq!(with_substring, vec!["!git status", "!echo git"]);

        assert!(match_shell_history("!git status", &["git status".to_string()]).is_empty());
        assert!(match_shell_history("!git\nstatus", &history).is_empty());
    }

    #[test]
    fn render_shell_card_markdown_formats_running_finished_and_empty_states() {
        let running = render_shell_card_markdown("echo `hi`\npwd", &[], 0, None);
        assert!(running.starts_with("`$ echo 'hi' ↵ pwd`\n```text\n(running...)\n```"));

        let finished = render_shell_card_markdown(
            "ls",
            &["src".to_string(), "Cargo.toml".to_string()],
            5,
            Some("✓ exit 0 · 12 ms"),
        );
        assert!(finished
            .contains("```text\nsrc\nCargo.toml\n… (+5 lines hidden)\n```\n✓ exit 0 · 12 ms"));

        let empty = render_shell_card_markdown("true", &[], 0, Some("✓ exit 0 · 2 ms"));
        assert_eq!(empty, "`$ true`\n*(empty output)*\n✓ exit 0 · 2 ms");
    }

    #[test]
    fn format_shell_turn_for_context_truncates_oversized_output_with_head_and_tail() {
        let empty = format_shell_turn_for_context("true", "   \n", Some(0));
        assert_eq!(
            empty,
            "[USER EXECUTED LOCAL SHELL SCRIPT]\n$ true\n[EXIT CODE: 0]\n(no output)"
        );

        let head_part = "A".repeat(2_400);
        let mid_part = "M".repeat(2_000);
        let tail_part = "Z".repeat(3_200);
        let combined = format!("{head_part}{mid_part}{tail_part}");
        let formatted = format_shell_turn_for_context("cat big.log", &combined, None);

        assert!(formatted.contains("[EXIT CODE: -1]"));
        assert!(formatted.contains(&head_part));
        assert!(formatted.contains("\n... [middle output truncated] ...\n"));
        assert!(formatted.contains(&tail_part));
        assert!(!formatted.contains(&mid_part));
        let body = formatted
            .split("[EXIT CODE: -1]\n")
            .nth(1)
            .expect("body present");
        assert!(body.chars().count() <= MAX_CONTEXT_SHELL_CHARS);
    }

    #[tokio::test]
    async fn spawn_shell_command_streams_stdout_stderr_and_exit_codes() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let _abort = spawn_shell_command(
            1,
            "printf 'alpha\n'; printf 'err_line\n' >&2".to_string(),
            std::env::temp_dir(),
            move |ev| {
                let _ = tx.send(ev);
            },
        );

        let mut lines = Vec::new();
        let mut finished = None;
        while let Some(ev) = rx.recv().await {
            match ev {
                ShellBgEvent::Line { turn_seq, line } => {
                    assert_eq!(turn_seq, 1);
                    lines.push(line);
                }
                ShellBgEvent::Finished {
                    turn_seq,
                    exit_code,
                    error,
                    ..
                } => {
                    assert_eq!(turn_seq, 1);
                    finished = Some((exit_code, error));
                    break;
                }
            }
        }
        assert!(lines.contains(&"alpha".to_string()));
        assert!(lines.contains(&"err_line".to_string()));
        assert_eq!(finished, Some((Some(0), None)));

        let (tx2, mut rx2) = mpsc::unbounded_channel();
        let _abort2 =
            spawn_shell_command(2, "exit 7".to_string(), std::env::temp_dir(), move |ev| {
                let _ = tx2.send(ev);
            });
        let mut exit7 = None;
        while let Some(ev) = rx2.recv().await {
            if let ShellBgEvent::Finished {
                turn_seq,
                exit_code,
                error,
                ..
            } = ev
            {
                assert_eq!(turn_seq, 2);
                exit7 = Some((exit_code, error));
                break;
            }
        }
        assert_eq!(exit7, Some((Some(7), None)));
    }
}

//! Synchronous pre-launch auto-update and explicit `m-agi update` / `/update` support.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use tokio::process::Command;
use tokio::time::timeout;

const LOCK_FILE_NAME: &str = ".m-agi-update.lock";
const STALE_LOCK_AGE: Duration = Duration::from_secs(600);

/// Result of checking for and applying an M-AGI repository update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpToDate {
        sha: String,
    },
    Updated {
        old_sha: String,
        new_sha: String,
        behind: usize,
        binary_path: PathBuf,
    },
    SkippedDirty,
    SkippedNotGit,
    SkippedNoUpstream,
    SkippedDisabled,
    SkippedLocked,
    OfflineOrFetchFailed(String),
    Failed(String),
}

/// Configuration controlling timeout, verbosity, and release rebuild behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateOptions {
    pub fetch_timeout_secs: u64,
    pub verbose: bool,
    pub rebuild: bool,
}

impl UpdateOptions {
    /// Silent, fast-timeout options for synchronous pre-launch auto-update.
    pub const fn prelaunch() -> Self {
        Self {
            fetch_timeout_secs: 5,
            verbose: false,
            rebuild: true,
        }
    }

    /// Verbose, longer-timeout options for explicit `m-agi update` / `/update`.
    pub const fn explicit() -> Self {
        Self {
            fetch_timeout_secs: 20,
            verbose: true,
            rebuild: true,
        }
    }
}

/// Returns `false` when auto-update is disabled via `M_AGI_AUTO_UPDATE` or `M_AGI_UPDATED_REEXEC=1`.
pub fn auto_update_enabled() -> bool {
    let auto_var = std::env::var("M_AGI_AUTO_UPDATE").ok();
    let reexec_var = std::env::var("M_AGI_UPDATED_REEXEC").ok();
    parse_auto_update_enabled(auto_var.as_deref(), reexec_var.as_deref())
}

fn parse_auto_update_enabled(auto_var: Option<&str>, reexec_var: Option<&str>) -> bool {
    if reexec_var.is_some_and(|v| v.trim() == "1") {
        return false;
    }
    if let Some(val) = auto_var {
        if matches!(
            val.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off"
        ) {
            return false;
        }
    }
    true
}

/// Locates the `cargo` executable in `PATH` or `$HOME/.cargo/bin/cargo`.
pub fn find_cargo_bin() -> Option<PathBuf> {
    let bin_name = if cfg!(windows) { "cargo.exe" } else { "cargo" };
    if let Some(path_var) = std::env::var_os("PATH") {
        if let Some(found) = std::env::split_paths(&path_var)
            .map(|dir| dir.join(bin_name))
            .find(|candidate| is_executable_file(candidate))
        {
            return Some(found);
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())?;
    let fallback = PathBuf::from(home)
        .join(".cargo")
        .join("bin")
        .join(bin_name);
    is_executable_file(&fallback).then_some(fallback)
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

struct UpdateLockGuard {
    path: PathBuf,
}

impl UpdateLockGuard {
    fn acquire(kit_root: &Path) -> Result<Option<Self>, String> {
        let lock_path = kit_root.join(LOCK_FILE_NAME);
        match create_lock_file(&lock_path) {
            Ok(()) => return Ok(Some(Self { path: lock_path })),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {}
            Err(err) => return Err(format!("failed to create update lock: {err}")),
        }

        if is_stale_lock(&lock_path) {
            let _ = fs::remove_file(&lock_path);
            match create_lock_file(&lock_path) {
                Ok(()) => return Ok(Some(Self { path: lock_path })),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => return Ok(None),
                Err(err) => return Err(format!("failed to recreate stale update lock: {err}")),
            }
        }

        Ok(None)
    }
}

impl Drop for UpdateLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn create_lock_file(path: &Path) -> std::io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let _ = writeln!(file, "{}", std::process::id());
    Ok(())
}

fn is_stale_lock(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    SystemTime::now()
        .duration_since(modified)
        .is_ok_and(|age| age > STALE_LOCK_AGE)
}

fn release_binary_path(kit_root: &Path) -> PathBuf {
    let bin_name = if cfg!(windows) { "m-agi.exe" } else { "m-agi" };
    kit_root.join("target").join("release").join(bin_name)
}

async fn run_git_output(kit_root: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .arg("-C")
        .arg(kit_root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|err| format!("failed to run git {}: {err}", args.join(" ")))
}

async fn run_git_stdout(kit_root: &Path, args: &[&str]) -> Result<String, String> {
    let output = run_git_output(kit_root, args).await?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("exit status {}", output.status)
        } else {
            stderr
        };
        return Err(format!("git {} failed: {detail}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn is_working_tree_dirty(kit_root: &Path) -> Result<bool, String> {
    for args in [
        &["diff", "--quiet"][..],
        &["diff", "--cached", "--quiet"][..],
    ] {
        let output = run_git_output(kit_root, args).await?;
        if !output.status.success() {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn has_branch_and_upstream(kit_root: &Path) -> bool {
    let Ok(branch) = run_git_stdout(kit_root, &["symbolic-ref", "--short", "-q", "HEAD"]).await
    else {
        return false;
    };
    if branch.is_empty() {
        return false;
    }
    let Ok(upstream) = run_git_stdout(
        kit_root,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .await
    else {
        return false;
    };
    !upstream.is_empty()
}

async fn fetch_upstream(kit_root: &Path, timeout_secs: u64) -> Result<(), String> {
    let fetch_fut = run_git_output(kit_root, &["fetch", "--quiet"]);
    let output = timeout(Duration::from_secs(timeout_secs), fetch_fut)
        .await
        .map_err(|_| format!("git fetch timed out after {timeout_secs}s"))??;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let reason = if stderr.is_empty() {
        format!("git fetch exited with {}", output.status)
    } else {
        stderr
    };
    Err(reason)
}

async fn rebuild_release_binary(kit_root: &Path, binary_path: &Path) -> Result<(), String> {
    let cargo_bin = find_cargo_bin().ok_or_else(|| "cargo not found".to_string())?;
    let manifest_path = kit_root.join("Cargo.toml");
    let status = Command::new(&cargo_bin)
        .arg("build")
        .arg("--release")
        .arg("--manifest-path")
        .arg(&manifest_path)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .status()
        .await
        .map_err(|err| format!("cargo build failed: {err}"))?;
    if !status.success() {
        return Err(format!("cargo build exited with {status}"));
    }
    if !binary_path.is_file() {
        return Err(format!(
            "rebuilt binary missing at {}",
            binary_path.display()
        ));
    }
    Ok(())
}

/// Checks `kit_root` for upstream Git commits, fast-forwards clean trees, and optionally rebuilds.
pub async fn check_and_update(kit_root: &Path, opts: UpdateOptions) -> UpdateOutcome {
    if !kit_root.join(".git").exists() {
        return UpdateOutcome::SkippedNotGit;
    }

    let _lock = match UpdateLockGuard::acquire(kit_root) {
        Ok(Some(guard)) => guard,
        Ok(None) => return UpdateOutcome::SkippedLocked,
        Err(err) => return UpdateOutcome::Failed(err),
    };

    match is_working_tree_dirty(kit_root).await {
        Ok(true) => return UpdateOutcome::SkippedDirty,
        Ok(false) => {}
        Err(err) => return UpdateOutcome::Failed(err),
    }

    if !has_branch_and_upstream(kit_root).await {
        return UpdateOutcome::SkippedNoUpstream;
    }

    if opts.verbose {
        eprintln!("m-agi: проверка обновлений...");
    }

    if let Err(reason) = fetch_upstream(kit_root, opts.fetch_timeout_secs).await {
        return UpdateOutcome::OfflineOrFetchFailed(reason);
    }

    let behind_raw = match run_git_stdout(kit_root, &["rev-list", "--count", "HEAD..@{u}"]).await {
        Ok(raw) => raw,
        Err(err) => return UpdateOutcome::Failed(err),
    };
    let behind: usize = match behind_raw.parse() {
        Ok(count) => count,
        Err(err) => {
            return UpdateOutcome::Failed(format!("invalid commit count '{behind_raw}': {err}"));
        }
    };

    let old_sha = match run_git_stdout(kit_root, &["rev-parse", "--short", "HEAD"]).await {
        Ok(sha) => sha,
        Err(err) => return UpdateOutcome::Failed(err),
    };

    if behind == 0 {
        if opts.verbose {
            eprintln!("m-agi: уже актуальная версия ({old_sha})");
        }
        return UpdateOutcome::UpToDate { sha: old_sha };
    }

    eprintln!("m-agi: найдено обновление (+{behind} коммитов) — загружаю и пересобираю...");

    if let Err(err) = run_git_stdout(kit_root, &["pull", "--ff-only", "--quiet"]).await {
        return UpdateOutcome::Failed(err);
    }

    let new_sha = match run_git_stdout(kit_root, &["rev-parse", "--short", "HEAD"]).await {
        Ok(sha) => sha,
        Err(err) => return UpdateOutcome::Failed(err),
    };

    let binary_path = release_binary_path(kit_root);
    if opts.rebuild {
        if let Err(err) = rebuild_release_binary(kit_root, &binary_path).await {
            return UpdateOutcome::Failed(err);
        }
    }

    eprintln!("m-agi: обновлено ({old_sha} -> {new_sha}, +{behind} коммитов)");
    UpdateOutcome::Updated {
        old_sha,
        new_sha,
        behind,
        binary_path,
    }
}

/// Re-executes the freshly built `m-agi` binary with `M_AGI_UPDATED_REEXEC=1` and original args.
pub fn reexec_updated_binary(binary_path: &Path) -> Result<(), String> {
    let mut cmd = std::process::Command::new(binary_path);
    cmd.args(std::env::args_os().skip(1))
        .env("M_AGI_UPDATED_REEXEC", "1");
    exec_command(cmd)
}

#[cfg(unix)]
fn exec_command(mut cmd: std::process::Command) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    let err = cmd.exec();
    Err(format!("reexec failed: {err}"))
}

#[cfg(not(unix))]
fn exec_command(mut cmd: std::process::Command) -> Result<(), String> {
    let status = cmd
        .status()
        .map_err(|err| format!("reexec failed: {err}"))?;
    std::process::exit(status.code().unwrap_or(0));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn create(prefix: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "m_agi_updater_{prefix}_{}_{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn run_git_sync(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed in {}:\nstdout: {}\nstderr: {}",
            args,
            dir.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn configure_test_identity(repo: &Path) {
        run_git_sync(repo, &["config", "user.email", "test@example.com"]);
        run_git_sync(repo, &["config", "user.name", "M-AGI Updater Test"]);
    }

    #[tokio::test]
    async fn skips_non_git_directory() {
        let tmp = TempDirGuard::create("non_git");
        let outcome = check_and_update(tmp.path(), UpdateOptions::prelaunch()).await;
        assert_eq!(outcome, UpdateOutcome::SkippedNotGit);
    }

    #[tokio::test]
    async fn skips_dirty_working_tree() {
        let tmp = TempDirGuard::create("dirty");
        let repo = tmp.path().join("repo");
        fs::create_dir_all(&repo).expect("create repo dir");
        run_git_sync(&repo, &["init", "-b", "main"]);
        configure_test_identity(&repo);
        fs::write(repo.join("README.md"), "v1\n").expect("write initial file");
        run_git_sync(&repo, &["add", "README.md"]);
        run_git_sync(&repo, &["commit", "-m", "initial"]);

        fs::write(repo.join("README.md"), "v1-dirty\n").expect("modify tracked file");
        let unstaged = check_and_update(&repo, UpdateOptions::prelaunch()).await;
        assert_eq!(unstaged, UpdateOutcome::SkippedDirty);

        run_git_sync(&repo, &["add", "README.md"]);
        let staged = check_and_update(&repo, UpdateOptions::prelaunch()).await;
        assert_eq!(staged, UpdateOutcome::SkippedDirty);
    }

    #[tokio::test]
    async fn pulls_new_commits_from_local_bare_remote_with_rebuild_disabled() {
        let tmp = TempDirGuard::create("bare_pull");
        let bare = tmp.path().join("remote.git");
        let seed = tmp.path().join("seed");
        let clone = tmp.path().join("clone");
        fs::create_dir_all(&bare).expect("create bare dir");
        fs::create_dir_all(&seed).expect("create seed dir");

        run_git_sync(&bare, &["init", "--bare", "-b", "main"]);
        run_git_sync(&seed, &["init", "-b", "main"]);
        configure_test_identity(&seed);
        fs::write(seed.join("README.md"), "commit-1\n").expect("write commit 1");
        run_git_sync(&seed, &["add", "README.md"]);
        run_git_sync(&seed, &["commit", "-m", "commit 1"]);

        let bare_str = bare.to_str().expect("utf-8 bare path");
        let clone_str = clone.to_str().expect("utf-8 clone path");
        run_git_sync(&seed, &["remote", "add", "origin", bare_str]);
        run_git_sync(&seed, &["push", "-u", "origin", "main"]);

        let clone_out = std::process::Command::new("git")
            .args(["clone", bare_str, clone_str])
            .output()
            .expect("git clone");
        assert!(
            clone_out.status.success(),
            "git clone failed: {}",
            String::from_utf8_lossy(&clone_out.stderr)
        );
        configure_test_identity(&clone);

        let initial_sha = run_git_sync(&clone, &["rev-parse", "--short", "HEAD"]);

        fs::write(seed.join("README.md"), "commit-2\n").expect("write commit 2");
        run_git_sync(&seed, &["add", "README.md"]);
        run_git_sync(&seed, &["commit", "-m", "commit 2"]);
        run_git_sync(&seed, &["push", "origin", "main"]);
        let expected_new_sha = run_git_sync(&seed, &["rev-parse", "--short", "HEAD"]);

        let opts = UpdateOptions {
            fetch_timeout_secs: 10,
            verbose: false,
            rebuild: false,
        };
        let first = check_and_update(&clone, opts).await;
        assert_eq!(
            first,
            UpdateOutcome::Updated {
                old_sha: initial_sha,
                new_sha: expected_new_sha.clone(),
                behind: 1,
                binary_path: release_binary_path(&clone),
            }
        );

        let readme = fs::read_to_string(clone.join("README.md")).expect("read updated README");
        assert_eq!(readme, "commit-2\n");

        let second = check_and_update(&clone, opts).await;
        assert_eq!(
            second,
            UpdateOutcome::UpToDate {
                sha: expected_new_sha,
            }
        );
    }

    #[tokio::test]
    async fn lock_file_blocks_concurrent_update_and_releases_on_drop() {
        let tmp = TempDirGuard::create("lock");
        let repo = tmp.path().join("repo");
        fs::create_dir_all(repo.join(".git")).expect("create .git dir");

        let guard = UpdateLockGuard::acquire(&repo)
            .expect("lock acquisition should not error")
            .expect("lock should be acquired");
        assert!(repo.join(LOCK_FILE_NAME).is_file());

        let outcome = check_and_update(&repo, UpdateOptions::prelaunch()).await;
        assert_eq!(outcome, UpdateOutcome::SkippedLocked);

        drop(guard);
        assert!(!repo.join(LOCK_FILE_NAME).exists());

        let reacquired = UpdateLockGuard::acquire(&repo)
            .expect("lock reacquisition should not error")
            .expect("lock should be free after drop");
        drop(reacquired);
        assert!(!repo.join(LOCK_FILE_NAME).exists());
    }

    #[test]
    fn auto_update_enabled_parser_handles_disable_values() {
        assert!(parse_auto_update_enabled(None, None));
        assert!(parse_auto_update_enabled(Some("1"), None));
        assert!(parse_auto_update_enabled(Some("true"), None));
        assert!(parse_auto_update_enabled(Some("on"), None));
        assert!(parse_auto_update_enabled(None, Some("0")));

        assert!(!parse_auto_update_enabled(Some("0"), None));
        assert!(!parse_auto_update_enabled(Some("false"), None));
        assert!(!parse_auto_update_enabled(Some("FALSE"), None));
        assert!(!parse_auto_update_enabled(Some("off"), None));
        assert!(!parse_auto_update_enabled(Some(" Off "), None));
        assert!(!parse_auto_update_enabled(None, Some("1")));
        assert!(!parse_auto_update_enabled(Some("1"), Some("1")));
    }
}

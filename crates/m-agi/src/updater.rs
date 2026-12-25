//! Synchronous pre-launch auto-update and explicit `m-agi update` / `/update` support.

use std::fmt::Write as FmtWrite;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::process::Command;
use tokio::time::timeout;

static PREBUILT_STAGE_SEQ: AtomicU64 = AtomicU64::new(1);
const DEFAULT_RELEASE_BASE: &str = "https://github.com/MaxWhite14/m-agi/releases/download/latest";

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

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

fn sha256_compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    let (block_words, _) = block.as_chunks::<4>();
    for (word, &chunk) in w[..16].iter_mut().zip(block_words) {
        *word = u32::from_be_bytes(chunk);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }

    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (&k_i, &w_i) in SHA256_K.iter().zip(w.iter()) {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(k_i)
            .wrapping_add(w_i);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);

        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }

    for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *slot = slot.wrapping_add(delta);
    }
}

/// Computes the FIPS 180-4 SHA-256 digest of `data` as 64 lowercase hexadecimal characters.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut state = SHA256_INIT;
    let (blocks, rem) = data.as_chunks::<64>();
    for block in blocks {
        sha256_compress(&mut state, block);
    }

    let mut tail = [0u8; 128];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;

    let total_len_bytes = if rem.len() < 56 { 64 } else { 128 };
    let bit_len = (data.len() as u64).wrapping_mul(8);
    tail[total_len_bytes - 8..total_len_bytes].copy_from_slice(&bit_len.to_be_bytes());

    let (tail_blocks, _) = tail[..total_len_bytes].as_chunks::<64>();
    for block in tail_blocks {
        sha256_compress(&mut state, block);
    }

    let mut out = String::with_capacity(64);
    for word in state {
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

/// Returns the expected release archive asset name for supported target platforms.
pub fn platform_asset_name() -> Option<&'static str> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Some("m-agi-darwin-arm64.tar.gz")
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        Some("m-agi-darwin-x86_64.tar.gz")
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Some("m-agi-linux-x86_64.tar.gz")
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64")
    )))]
    {
        None
    }
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parses a `SHA256SUMS.txt` manifest and returns the lowercase SHA-256 hash for `asset_name`.
pub fn parse_sha256sums(sums_text: &str, asset_name: &str) -> Option<String> {
    for raw_line in sums_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Some((hash, rest)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if !is_valid_sha256_hex(hash) {
            continue;
        }
        let trimmed_rest = rest.trim_start();
        let file = trimmed_rest.strip_prefix('*').unwrap_or(trimmed_rest);
        if file == asset_name {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

struct StageDirGuard {
    path: PathBuf,
}

impl StageDirGuard {
    fn create(parent: &Path) -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = PREBUILT_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!(
            ".m-agi-prebuilt-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir)
            .map_err(|err| format!("failed to create staging dir {}: {err}", dir.display()))?;
        Ok(Self { path: dir })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StageDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Verifies `tar_bytes` against `expected_sha256`, extracts `m-agi`, and atomically installs to `dest_binary`.
pub fn verify_and_install_tarball(
    tar_bytes: &[u8],
    expected_sha256: &str,
    dest_binary: &Path,
) -> Result<(), String> {
    if !is_valid_sha256_hex(expected_sha256) {
        return Err(format!("invalid expected SHA-256 hex: '{expected_sha256}'"));
    }
    let actual = sha256_hex(tar_bytes);
    if !actual.eq_ignore_ascii_case(expected_sha256) {
        return Err(format!(
            "prebuilt SHA-256 mismatch: expected {expected_sha256}, got {actual}"
        ));
    }

    let parent = dest_binary
        .parent()
        .ok_or_else(|| format!("invalid destination binary path: {}", dest_binary.display()))?;
    let stage_parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        fs::create_dir_all(parent).map_err(|err| {
            format!(
                "failed to create destination directory {}: {err}",
                parent.display()
            )
        })?;
        parent
    };

    let stage = StageDirGuard::create(stage_parent)?;
    let archive_path = stage.path().join("archive.tar.gz");
    fs::write(&archive_path, tar_bytes)
        .map_err(|err| format!("failed to write archive {}: {err}", archive_path.display()))?;

    let output = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(&archive_path)
        .arg("-C")
        .arg(stage.path())
        .arg("m-agi")
        .output()
        .map_err(|err| format!("failed to execute tar: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("tar extraction failed: {stderr}"));
    }

    let extracted_path = stage.path().join("m-agi");
    let meta = fs::symlink_metadata(&extracted_path).map_err(|err| {
        format!(
            "extracted binary missing at {}: {err}",
            extracted_path.display()
        )
    })?;
    if !meta.file_type().is_file() {
        return Err(format!(
            "extracted entry {} is not a regular file",
            extracted_path.display()
        ));
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&extracted_path, fs::Permissions::from_mode(0o755))
            .map_err(|err| format!("failed to chmod extracted binary: {err}"))?;
    }

    fs::rename(&extracted_path, dest_binary).map_err(|err| {
        format!(
            "failed to install binary to {}: {err}",
            dest_binary.display()
        )
    })?;
    Ok(())
}

async fn fetch_response_bytes(
    client: &reqwest::Client,
    url: &str,
    limit: Duration,
) -> Result<Vec<u8>, String> {
    let response = timeout(limit, client.get(url).send())
        .await
        .map_err(|_| format!("request timed out for {url}"))?
        .map_err(|err| format!("request failed for {url}: {err}"))?
        .error_for_status()
        .map_err(|err| format!("unexpected HTTP status for {url}: {err}"))?;
    let bytes = timeout(limit, response.bytes())
        .await
        .map_err(|_| format!("body read timed out for {url}"))?
        .map_err(|err| format!("body read failed for {url}: {err}"))?;
    Ok(bytes.to_vec())
}

async fn fetch_response_text(
    client: &reqwest::Client,
    url: &str,
    limit: Duration,
) -> Result<String, String> {
    let bytes = fetch_response_bytes(client, url, limit).await?;
    String::from_utf8(bytes).map_err(|err| format!("non-UTF-8 response from {url}: {err}"))
}

async fn try_download_prebuilt_binary(
    kit_root: &Path,
    expected_full_sha: &str,
) -> Result<PathBuf, String> {
    if std::env::var("M_AGI_BUILD_FROM_SOURCE").is_ok_and(|v| v.trim() == "1") {
        return Err("build from source forced".into());
    }
    let asset = platform_asset_name().ok_or_else(|| "unsupported platform".to_string())?;
    let raw_base = std::env::var("M_AGI_RELEASE_BASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_RELEASE_BASE.to_string());
    let base = raw_base.trim().trim_end_matches('/');
    if !base.starts_with("https://") {
        return Err("release base URL must use https://".into());
    }

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::limited(5))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|err| format!("failed to build HTTP client: {err}"))?;

    let commit_url = format!("{base}/COMMIT.txt");
    let remote_sha = fetch_response_text(&client, &commit_url, Duration::from_secs(8)).await?;
    if remote_sha.trim() != expected_full_sha {
        return Err(format!(
            "prebuilt commit mismatch: expected {expected_full_sha}, got {}",
            remote_sha.trim()
        ));
    }

    let sums_url = format!("{base}/SHA256SUMS.txt");
    let sums_text = fetch_response_text(&client, &sums_url, Duration::from_secs(8)).await?;
    let expected_hash = parse_sha256sums(&sums_text, asset)
        .ok_or_else(|| format!("missing SHA-256 entry for {asset}"))?;

    let asset_url = format!("{base}/{asset}");
    let tar_bytes = fetch_response_bytes(&client, &asset_url, Duration::from_secs(30)).await?;

    let dest_binary = release_binary_path(kit_root);
    verify_and_install_tarball(&tar_bytes, &expected_hash, &dest_binary)?;
    Ok(dest_binary)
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
        eprintln!(
            "{}",
            crate::i18n::tr(
                "m-agi: checking for updates...",
                "m-agi: проверка обновлений...",
            )
        );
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
            eprintln!(
                "{} ({old_sha})",
                crate::i18n::tr("m-agi: already up to date", "m-agi: уже актуальная версия")
            );
        }
        return UpdateOutcome::UpToDate { sha: old_sha };
    }

    eprintln!(
        "{}",
        crate::i18n::tr(
            "m-agi: update found (+{n} commits) — downloading and rebuilding...",
            "m-agi: найдено обновление (+{n} коммитов) — загружаю и пересобираю...",
        )
        .replace("{n}", &behind.to_string())
    );

    if let Err(err) = run_git_stdout(kit_root, &["pull", "--ff-only", "--quiet"]).await {
        return UpdateOutcome::Failed(err);
    }

    let new_sha = match run_git_stdout(kit_root, &["rev-parse", "--short", "HEAD"]).await {
        Ok(sha) => sha,
        Err(err) => return UpdateOutcome::Failed(err),
    };

    let binary_path = release_binary_path(kit_root);
    if opts.rebuild {
        let new_full_sha = match run_git_stdout(
            kit_root,
            &[
                "log",
                "-n",
                "1",
                "--format=%H",
                "--",
                "crates/m-agi",
                "Cargo.toml",
                "Cargo.lock",
            ],
        )
        .await
        {
            Ok(sha) if !sha.is_empty() => sha,
            _ => match run_git_stdout(kit_root, &["rev-parse", "HEAD"]).await {
                Ok(sha) => sha,
                Err(err) => return UpdateOutcome::Failed(err),
            },
        };
        match try_download_prebuilt_binary(kit_root, &new_full_sha).await {
            Ok(downloaded_path) => {
                eprintln!(
                    "{}",
                    crate::i18n::tr(
                        "m-agi: downloaded prebuilt binary ({old} -> {new}, +{n} commits)",
                        "m-agi: скачан готовый бинарник ({old} -> {new}, +{n} коммитов)",
                    )
                    .replace("{old}", &old_sha)
                    .replace("{new}", &new_sha)
                    .replace("{n}", &behind.to_string())
                );
                return UpdateOutcome::Updated {
                    old_sha,
                    new_sha,
                    behind,
                    binary_path: downloaded_path,
                };
            }
            Err(_) => {
                eprintln!(
                    "{}",
                    crate::i18n::tr(
                        "m-agi: prebuilt binary for {sha} unavailable — building with cargo...",
                        "m-agi: готовый бинарник для {sha} недоступен — собираю через cargo...",
                    )
                    .replace("{sha}", &new_sha)
                );
                if let Err(err) = rebuild_release_binary(kit_root, &binary_path).await {
                    return UpdateOutcome::Failed(err);
                }
            }
        }
    }

    eprintln!(
        "{}",
        crate::i18n::tr(
            "m-agi: updated ({old} -> {new}, +{n} commits)",
            "m-agi: обновлено ({old} -> {new}, +{n} коммитов)",
        )
        .replace("{old}", &old_sha)
        .replace("{new}", &new_sha)
        .replace("{n}", &behind.to_string())
    );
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

    #[test]
    fn sha256_hex_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn parse_sha256sums_extracts_exact_asset_hash() {
        let sums = "\
# comment line
E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855  m-agi-darwin-arm64.tar.gz
ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad *m-agi-linux-x86_64.tar.gz
not-a-valid-hash  m-agi-darwin-x86_64.tar.gz
";
        assert_eq!(
            parse_sha256sums(sums, "m-agi-darwin-arm64.tar.gz").as_deref(),
            Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
        );
        assert_eq!(
            parse_sha256sums(sums, "m-agi-linux-x86_64.tar.gz").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(parse_sha256sums(sums, "m-agi-darwin-x86_64.tar.gz"), None);
        assert_eq!(
            parse_sha256sums(sums, "m-agi-linux-x86_64.tar.gz.sig"),
            None
        );
    }

    #[test]
    fn verify_and_install_tarball_accepts_valid_and_rejects_tampered() {
        let tmp = TempDirGuard::create("tarball_install");
        let src_dir = tmp.path().join("src");
        fs::create_dir_all(&src_dir).expect("create src dir");
        let payload = b"#!/bin/sh\necho m-agi-test\n";
        fs::write(src_dir.join("m-agi"), payload).expect("write dummy m-agi");

        let archive_path = tmp.path().join("m-agi.tar.gz");
        let tar_out = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive_path)
            .arg("-C")
            .arg(&src_dir)
            .arg("m-agi")
            .output()
            .expect("run tar -czf");
        assert!(
            tar_out.status.success(),
            "tar -czf failed: {}",
            String::from_utf8_lossy(&tar_out.stderr)
        );

        let tar_bytes = fs::read(&archive_path).expect("read tarball bytes");
        let expected_sha = sha256_hex(&tar_bytes);
        let dest_dir = tmp.path().join("release");
        let dest_bin = dest_dir.join("m-agi");

        let bad_sha = "0".repeat(64);
        let err = verify_and_install_tarball(&tar_bytes, &bad_sha, &dest_bin)
            .expect_err("tampered/mismatched SHA-256 must fail");
        assert!(
            err.contains("prebuilt SHA-256 mismatch"),
            "unexpected error message: {err}"
        );
        assert!(!dest_bin.exists());

        verify_and_install_tarball(&tar_bytes, &expected_sha.to_uppercase(), &dest_bin)
            .expect("valid SHA-256 should install binary");
        assert_eq!(fs::read(&dest_bin).expect("read installed binary"), payload);
        assert!(is_executable_file(&dest_bin));

        let leftover_stage = fs::read_dir(&dest_dir)
            .expect("list release dir")
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".m-agi-prebuilt-")
            });
        assert!(!leftover_stage, "staging directory must be cleaned up");
    }

    #[test]
    fn platform_asset_name_known_on_supported_hosts() {
        let asset = platform_asset_name();
        if cfg!(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64")
        )) {
            let name = asset.expect("supported host must return asset name");
            assert!(name.starts_with("m-agi-"));
            assert!(name.ends_with(".tar.gz"));
        } else {
            assert_eq!(asset, None);
        }
    }
}

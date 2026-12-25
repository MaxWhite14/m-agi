//! Image attachment validation, Drag&Drop path parsing, clipboard capture, and base64 encoding.

use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::ImageAttachment;

/// Maximum accepted image attachment size (10 MiB).
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// Default prompt used when the user submits attached images without typing text.
pub const DEFAULT_IMAGE_PROMPT: &str = "Describe this image and factor it into the task context.";

const IMAGE_MIME_PRIORITY: &[&str] = &[
    "image/png",
    "image/webp",
    "image/jpeg",
    "image/jpg",
    "image/gif",
    "image/bmp",
    "image/x-bmp",
    "image/x-ms-bmp",
    "image/tiff",
];
const FILE_LIST_MIMES: &[&str] = &[
    "x-special/gnome-copied-files",
    "text/uri-list",
    "text/plain;charset=utf-8",
    "text/plain",
];
static CLIP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Encodes `bytes` into standard RFC 4648 base64 without line wrapping.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Detects supported raster image MIME type by inspecting magic file header bytes.
pub fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        return Some("image/png");
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("image/jpeg");
    }
    if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

fn extension_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    }
}

/// Returns `true` when `path` has a recognized image file extension.
pub fn has_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif"
            )
        })
        .unwrap_or(false)
}

/// Formats byte count into a compact human-readable string (`B`, `KB`, `MB`).
pub fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Formats an attachment chip badge shown in the chat composer and transcript.
pub fn format_chip(idx: usize, att: &ImageAttachment) -> String {
    format!(
        "[IMAGE_{} · {} · {}]",
        idx + 1,
        att.filename,
        format_byte_size(att.byte_len)
    )
}

/// Content retrieved when probing the OS clipboard via `Ctrl+V` / `Alt+V` / `/paste`.
#[derive(Debug, Clone)]
pub enum ClipboardContent {
    Image(ImageAttachment),
    Text(String),
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn unescape_shell_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            } else {
                out.push('\\');
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Normalizes a pasted, quoted, shell-escaped, tilde, or `file://` image path.
pub fn expand_path_str(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let unquoted = if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        trimmed[1..trimmed.len() - 1].to_string()
    } else if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        unescape_shell_token(&trimmed[1..trimmed.len() - 1])
    } else {
        unescape_shell_token(trimmed)
    };
    let uri_decoded = if let Some(rest) = unquoted.strip_prefix("file://") {
        let stripped = rest.strip_prefix("localhost").unwrap_or(rest);
        percent_decode(stripped)
    } else {
        unquoted
    };
    if uri_decoded == "~" {
        return std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
    }
    if let Some(rest) = uri_decoded.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    PathBuf::from(uri_decoded)
}

fn tokenize_pasted_paths(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in raw.chars() {
        if escaped {
            cur.push('\\');
            cur.push(ch);
            escaped = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                cur.push(ch);
                quote = None;
            } else if q == '"' && ch == '\\' {
                escaped = true;
            } else {
                cur.push(ch);
            }
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' | '"' => {
                quote = Some(ch);
                cur.push(ch);
            }
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if escaped {
        cur.push('\\');
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Extracts image file paths from a Bracketed Paste payload when every token is an existing image.
pub fn extract_pasted_image_paths(pasted: &str) -> Option<Vec<PathBuf>> {
    let cleaned = pasted.replace('\r', "");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Check newline-separated lines first (supports x-special/gnome-copied-files copy/cut and text/uri-list).
    let mut non_empty_lines: Vec<&str> = trimmed
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    if matches!(non_empty_lines.first().copied(), Some("copy" | "cut")) {
        non_empty_lines.remove(0);
    }
    if !non_empty_lines.is_empty() {
        if non_empty_lines.len() == 1 {
            let single = expand_path_str(non_empty_lines[0]);
            if single.is_file() && has_image_extension(&single) {
                return Some(vec![single]);
            }
        } else {
            let line_paths: Vec<PathBuf> =
                non_empty_lines.iter().map(|l| expand_path_str(l)).collect();
            if line_paths
                .iter()
                .all(|p| p.is_file() && has_image_extension(p))
            {
                return Some(line_paths);
            }
        }
    }
    let tokens = tokenize_pasted_paths(trimmed);
    if tokens.is_empty() {
        return None;
    }
    let paths: Vec<PathBuf> = tokens.iter().map(|t| expand_path_str(t)).collect();
    if paths.iter().all(|p| p.is_file() && has_image_extension(p)) {
        Some(paths)
    } else {
        None
    }
}

/// Validates and builds an [`ImageAttachment`] from a local image file path.
pub fn load_image_attachment(path: &Path) -> Result<ImageAttachment, String> {
    let abs = if path.is_absolute() {
        path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
            .canonicalize()
            .unwrap_or_else(|_| path.to_path_buf())
    };
    if !abs.exists() {
        return Err(format!(
            "{}: {}",
            crate::i18n::tr("File not found", "Файл не найден"),
            path.display()
        ));
    }
    if !abs.is_file() {
        return Err(format!(
            "{}: {}",
            crate::i18n::tr("Path is not a file", "Указанный путь не является файлом"),
            path.display()
        ));
    }
    let meta = fs::metadata(&abs).map_err(|e| {
        format!(
            "{}: {e}",
            crate::i18n::tr("Failed to read file", "Не удалось прочитать файл")
        )
    })?;
    let len = meta.len() as usize;
    if len == 0 {
        return Err(
            crate::i18n::tr("Image file is empty (0 B).", "Файл изображения пуст (0 B).").into(),
        );
    }
    if len > MAX_IMAGE_BYTES {
        return Err(crate::i18n::tr(
            "Image is too large ({size}, max {max}).",
            "Изображение слишком большое ({size}, максимум {max}).",
        )
        .replace("{size}", &format_byte_size(len))
        .replace("{max}", &format_byte_size(MAX_IMAGE_BYTES)));
    }
    let bytes = fs::read(&abs).map_err(|e| {
        format!(
            "{}: {e}",
            crate::i18n::tr("File read error", "Ошибка чтения файла")
        )
    })?;
    let mime = detect_image_mime(&bytes).ok_or_else(|| {
        crate::i18n::tr(
            "Unsupported file format: expected PNG, JPEG, WebP, or GIF.",
            "Неподдерживаемый формат файла: ожидается PNG, JPEG, WebP или GIF.",
        )
        .to_string()
    })?;
    let filename = abs
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("image.png")
        .to_string();
    Ok(ImageAttachment {
        path: abs.to_string_lossy().into_owned(),
        filename,
        mime_type: mime.to_string(),
        byte_len: bytes.len(),
    })
}

/// Reads an attached image from disk and encodes it as standard base64.
pub fn read_image_base64(att: &ImageAttachment) -> Result<String, String> {
    let bytes = fs::read(&att.path).map_err(|e| format!("read image {}: {e}", att.path))?;
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!(
            "image {} out of allowed size bounds ({} bytes)",
            att.path,
            bytes.len()
        ));
    }
    Ok(base64_encode(&bytes))
}

/// Validates raw clipboard image bytes, persists them into `dir`, and returns the attachment.
pub fn save_clipboard_image_bytes(bytes: &[u8], dir: &Path) -> Result<ImageAttachment, String> {
    if bytes.is_empty() {
        return Err(crate::i18n::tr(
            "Clipboard image is empty.",
            "В буфере обмена пустое изображение.",
        )
        .into());
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(crate::i18n::tr(
            "Clipboard image is too large ({size}, max {max}).",
            "Изображение из буфера слишком большое ({size}, максимум {max}).",
        )
        .replace("{size}", &format_byte_size(bytes.len()))
        .replace("{max}", &format_byte_size(MAX_IMAGE_BYTES)));
    }
    let mime = detect_image_mime(bytes).ok_or_else(|| {
        crate::i18n::tr(
            "Clipboard data is not a PNG/JPEG/WebP/GIF image.",
            "Данные из буфера обмена не являются PNG/JPEG/WebP/GIF изображением.",
        )
        .to_string()
    })?;
    fs::create_dir_all(dir).map_err(|e| {
        format!(
            "{}: {e}",
            crate::i18n::tr(
                "Failed to create screenshots directory",
                "Не удалось создать папку для скриншотов",
            )
        )
    })?;
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let seq = CLIP_SEQ.fetch_add(1, Ordering::Relaxed);
    let ext = extension_for_mime(mime);
    let filename = format!("clipboard-{ts}-{seq}.{ext}");
    let out_path = dir.join(&filename);
    fs::write(&out_path, bytes).map_err(|e| {
        format!(
            "{}: {e}",
            crate::i18n::tr(
                "Failed to save clipboard image",
                "Не удалось сохранить изображение из буфера",
            )
        )
    })?;
    load_image_attachment(&out_path)
}

fn read_proc_uid() -> Option<u32> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse::<u32>().ok();
        }
    }
    None
}

fn ensure_wayland_env(cmd: &mut Command) {
    let runtime_dir =
        if let Some(existing) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
            Some(PathBuf::from(existing))
        } else if let Some(uid) = read_proc_uid() {
            let cand = PathBuf::from(format!("/run/user/{uid}"));
            if cand.is_dir() {
                cmd.env("XDG_RUNTIME_DIR", &cand);
                Some(cand)
            } else {
                None
            }
        } else {
            None
        };

    if let Some(dir) = runtime_dir {
        if std::env::var_os("WAYLAND_DISPLAY")
            .filter(|v| !v.is_empty())
            .is_none()
        {
            for name in ["wayland-1", "wayland-0"] {
                if dir.join(name).exists() {
                    cmd.env("WAYLAND_DISPLAY", name);
                    break;
                }
            }
        }
    }
}

fn run_cmd_stdout(bin: &str, args: &[&str]) -> Option<Vec<u8>> {
    let mut cmd = Command::new(bin);
    cmd.args(args);
    if bin.starts_with("wl-") {
        ensure_wayland_env(&mut cmd);
    }
    let out = cmd.output().ok()?;
    if out.status.success() && !out.stdout.is_empty() {
        Some(out.stdout)
    } else {
        None
    }
}

fn pick_supported_mime(targets_output: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(targets_output);
    for wanted in IMAGE_MIME_PRIORITY {
        for line in text.lines() {
            let token = line.trim();
            if token.is_empty() {
                continue;
            }
            let base = token.split(';').next().unwrap_or("").trim();
            if base.eq_ignore_ascii_case(wanted) {
                return Some(token.to_string());
            }
        }
    }
    None
}

fn find_matching_mime_token(targets_output: &[u8], wanted: &str) -> Option<String> {
    let text = String::from_utf8_lossy(targets_output);
    let has_params = wanted.contains(';');
    for line in text.lines() {
        let token = line.trim();
        if token.is_empty() {
            continue;
        }
        if has_params {
            if token.eq_ignore_ascii_case(wanted) {
                return Some(token.to_string());
            }
        } else {
            let base = token.split(';').next().unwrap_or("").trim();
            if base.eq_ignore_ascii_case(wanted) {
                return Some(token.to_string());
            }
        }
    }
    None
}

fn is_bmp_or_tiff_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(b"BM") || bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*")
}

fn is_foreign_image_mime(mime: &str) -> bool {
    let base = mime.split(';').next().unwrap_or("").trim();
    base.eq_ignore_ascii_case("image/bmp")
        || base.eq_ignore_ascii_case("image/x-bmp")
        || base.eq_ignore_ascii_case("image/x-ms-bmp")
        || base.eq_ignore_ascii_case("image/tiff")
}

fn convert_foreign_image_to_png(
    bytes: &[u8],
    clip_dir: &Path,
) -> Option<Result<ImageAttachment, String>> {
    if bytes.is_empty() {
        return Some(Err(crate::i18n::tr(
            "Clipboard image is empty.",
            "В буфере обмена пустое изображение.",
        )
        .into()));
    }
    if let Err(e) = fs::create_dir_all(clip_dir) {
        return Some(Err(format!(
            "{}: {e}",
            crate::i18n::tr(
                "Failed to create screenshots directory",
                "Не удалось создать папку для скриншотов",
            )
        )));
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let seq = CLIP_SEQ.fetch_add(1, Ordering::Relaxed);
    let src_ext = if bytes.starts_with(b"BM") {
        "bmp"
    } else if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        "tiff"
    } else {
        "img"
    };
    let in_path = clip_dir.join(format!("clipboard-{ts}-{seq}-src.{src_ext}"));
    let out_png = clip_dir.join(format!("clipboard-{ts}-{seq}.png"));
    if let Err(e) = fs::write(&in_path, bytes) {
        return Some(Err(format!(
            "{}: {e}",
            crate::i18n::tr(
                "Failed to save temporary image",
                "Не удалось сохранить временное изображение",
            )
        )));
    }

    let in_arg = in_path.as_os_str();
    let out_arg = out_png.as_os_str();
    let py_script = OsStr::new(
        "from PIL import Image; import sys; Image.open(sys.argv[1]).save(sys.argv[2], 'PNG')",
    );
    let converters: [(&str, Vec<&OsStr>); 4] = [
        (
            "ffmpeg",
            vec![
                OsStr::new("-y"),
                OsStr::new("-loglevel"),
                OsStr::new("error"),
                OsStr::new("-i"),
                in_arg,
                out_arg,
            ],
        ),
        ("magick", vec![in_arg, out_arg]),
        ("convert", vec![in_arg, out_arg]),
        (
            "python3",
            vec![OsStr::new("-c"), py_script, in_arg, out_arg],
        ),
    ];

    let mut converted = false;
    for (bin, args) in converters {
        let ok = Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok
            && fs::metadata(&out_png)
                .map(|m| m.is_file() && m.len() > 0)
                .unwrap_or(false)
        {
            converted = true;
            break;
        }
    }

    let _ = fs::remove_file(&in_path);
    if converted {
        Some(load_image_attachment(&out_png))
    } else {
        let _ = fs::remove_file(&out_png);
        None
    }
}

fn save_or_convert_clipboard_image(
    bytes: &[u8],
    mime: &str,
    clip_dir: &Path,
) -> Result<ImageAttachment, String> {
    if detect_image_mime(bytes).is_some() {
        return save_clipboard_image_bytes(bytes, clip_dir);
    }
    if is_bmp_or_tiff_bytes(bytes) || is_foreign_image_mime(mime) {
        if let Some(res) = convert_foreign_image_to_png(bytes, clip_dir) {
            return res;
        }
        return Err(crate::i18n::tr(
            "Clipboard contains a BMP/TIFF image, but converting it to PNG requires ffmpeg, magick/convert, or python3 with Pillow.",
            "Буфер содержит BMP/TIFF-изображение, но для конвертации в PNG нужен ffmpeg, magick/convert или python3 с Pillow.",
        )
        .to_string());
    }
    save_clipboard_image_bytes(bytes, clip_dir)
}

fn probe_image_path_mimes(
    targets: &[u8],
    fetch: impl Fn(&str) -> Option<Vec<u8>>,
) -> Option<Result<ImageAttachment, String>> {
    for wanted in FILE_LIST_MIMES {
        if let Some(mime) = find_matching_mime_token(targets, wanted) {
            if let Some(raw) = fetch(&mime) {
                let s = String::from_utf8_lossy(&raw);
                if let Some(paths) = extract_pasted_image_paths(&s) {
                    if let Some(first) = paths.first() {
                        return Some(load_image_attachment(first));
                    }
                }
            }
        }
    }
    None
}

fn try_wl_paste(clip_dir: &Path) -> Option<Result<ImageAttachment, String>> {
    let types = run_cmd_stdout("wl-paste", &["--list-types"])?;
    if let Some(mime) = pick_supported_mime(&types) {
        if let Some(bytes) = run_cmd_stdout("wl-paste", &["--type", &mime]) {
            return Some(save_or_convert_clipboard_image(&bytes, &mime, clip_dir));
        }
    }
    probe_image_path_mimes(&types, |mime| {
        run_cmd_stdout("wl-paste", &["--no-newline", "--type", mime])
    })
}

fn try_xclip(clip_dir: &Path) -> Option<Result<ImageAttachment, String>> {
    let targets = run_cmd_stdout("xclip", &["-selection", "clipboard", "-t", "TARGETS", "-o"])?;
    if let Some(mime) = pick_supported_mime(&targets) {
        if let Some(bytes) =
            run_cmd_stdout("xclip", &["-selection", "clipboard", "-t", &mime, "-o"])
        {
            return Some(save_or_convert_clipboard_image(&bytes, &mime, clip_dir));
        }
    }
    probe_image_path_mimes(&targets, |mime| {
        run_cmd_stdout("xclip", &["-selection", "clipboard", "-t", mime, "-o"])
    })
}

fn try_pngpaste(clip_dir: &Path) -> Option<Result<ImageAttachment, String>> {
    let bytes = run_cmd_stdout("pngpaste", &["-"])?;
    Some(save_clipboard_image_bytes(&bytes, clip_dir))
}

fn try_paste_image_from_clipboard() -> Option<Result<ImageAttachment, String>> {
    let clip_dir = std::env::temp_dir().join("m-agi-images");
    if let Some(res) = try_wl_paste(&clip_dir) {
        return Some(res);
    }
    if let Some(res) = try_xclip(&clip_dir) {
        return Some(res);
    }
    try_pngpaste(&clip_dir)
}

/// Reads an image (or copied image file path) from the OS clipboard into a temporary attachment.
pub fn paste_image_from_clipboard() -> Result<ImageAttachment, String> {
    if let Some(res) = try_paste_image_from_clipboard() {
        return res;
    }
    Err(crate::i18n::tr(
        "No image in clipboard (copy a screenshot, drag a file into the terminal, or run /image <path>).",
        "В буфере обмена нет изображения (скопируй скриншот, перетащи файл в терминал или введи /image <путь>).",
    )
    .to_string())
}

fn describe_clipboard_types() -> Option<String> {
    for (bin, args) in [
        ("wl-paste", &["--list-types"][..]),
        (
            "xclip",
            &["-selection", "clipboard", "-t", "TARGETS", "-o"][..],
        ),
    ] {
        let mut cmd = Command::new(bin);
        cmd.args(args);
        if bin.starts_with("wl-") {
            ensure_wayland_env(&mut cmd);
        }
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let types: Vec<String> = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .take(6)
                    .map(str::to_string)
                    .collect();
                return Some(if types.is_empty() {
                    crate::i18n::tr("empty", "пусто").to_string()
                } else {
                    types.join(", ")
                });
            }
        }
    }
    None
}

/// Reads either an image or plain text from the OS clipboard (`wl-paste`, `xclip`, `xsel`, `pbpaste`).
pub fn read_clipboard_any() -> Result<ClipboardContent, String> {
    let mut image_error: Option<String> = None;
    if let Some(res) = try_paste_image_from_clipboard() {
        match res {
            Ok(img) => return Ok(ClipboardContent::Image(img)),
            Err(err) => image_error = Some(err),
        }
    }
    let clip_dir = std::env::temp_dir().join("m-agi-images");
    for (bin, args) in [
        (
            "wl-paste",
            &["--no-newline", "--type", "text/plain;charset=utf-8"][..],
        ),
        ("wl-paste", &["--no-newline", "--type", "text/plain"][..]),
        ("xclip", &["-selection", "clipboard", "-o"][..]),
        ("xsel", &["--clipboard", "--output"][..]),
        ("pbpaste", &[][..]),
    ] {
        if let Some(bytes) = run_cmd_stdout(bin, args) {
            if detect_image_mime(&bytes).is_some() || is_bmp_or_tiff_bytes(&bytes) {
                match save_or_convert_clipboard_image(&bytes, "", &clip_dir) {
                    Ok(img) => return Ok(ClipboardContent::Image(img)),
                    Err(err) => {
                        if image_error.is_none() {
                            image_error = Some(err);
                        }
                        continue;
                    }
                }
            }
            let text = String::from_utf8_lossy(&bytes).into_owned();
            if !text.is_empty() {
                return Ok(ClipboardContent::Text(text));
            }
        }
    }
    if let Some(err) = image_error {
        return Err(err);
    }
    if let Some(types_desc) = describe_clipboard_types() {
        return Err(crate::i18n::tr(
            "Clipboard does not contain an image or text (types: {types}). In terminals that intercept Ctrl+V (VS Code), use Alt+V or /paste.",
            "Буфер обмена не содержит картинки или текста (типы: {types}). В терминалах, перехватывающих Ctrl+V (VS Code), используй Alt+V или /paste.",
        )
        .replace("{types}", &types_desc));
    }
    Err(crate::i18n::tr(
        "Clipboard is empty or clipboard utility (wl-paste / xclip) is unavailable. In terminals that intercept Ctrl+V (VS Code), use Alt+V or /paste.",
        "Буфер обмена пуст или утилита буфера (wl-paste / xclip) недоступна. В терминалах, перехватывающих Ctrl+V (VS Code), используй Alt+V или /paste.",
    )
    .into())
}

fn pipe_to_cmd(bin: &str, args: &[&str], payload: &[u8]) -> bool {
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if bin.starts_with("wl-") {
        ensure_wayland_env(&mut cmd);
    }
    let Ok(mut child) = cmd.spawn() else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        if stdin.write_all(payload).is_err() {
            return false;
        }
    }
    child.wait().map(|s| s.success()).unwrap_or(false)
}

/// Copies `text` to the OS clipboard via `wl-copy` / `xclip` / `xsel` / `pbcopy` and emits OSC 52 when attached to a TTY.
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err(crate::i18n::tr("No text to copy.", "Нет текста для копирования.").into());
    }
    let bytes = text.as_bytes();
    let mut copied = false;
    for (bin, args) in [
        ("wl-copy", &[][..]),
        ("xclip", &["-selection", "clipboard"][..]),
        ("xsel", &["--clipboard", "--input"][..]),
        ("pbcopy", &[][..]),
    ] {
        if pipe_to_cmd(bin, args, bytes) {
            copied = true;
            break;
        }
    }
    // Emit OSC 52 only when stdout is a real terminal (safe for SSH & local terminals, silent in tests).
    if std::env::var_os("TERM").is_some_and(|t| t != "dumb") && bytes.len() <= 750_000 {
        use std::io::IsTerminal;
        if std::io::stdout().is_terminal() {
            let b64 = base64_encode(bytes);
            let mut out = std::io::stdout();
            let _ = write!(out, "\x1b]52;c;{b64}\x07");
            let _ = out.flush();
            copied = true;
        }
    }
    if copied {
        Ok(())
    } else {
        Err(crate::i18n::tr(
            "Failed to copy to system clipboard (install wl-copy or xclip).",
            "Не удалось скопировать в системный буфер (установи wl-copy или xclip).",
        )
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal_png() -> Vec<u8> {
        vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R',
        ]
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn detects_magic_headers_and_rejects_plain_text() {
        assert_eq!(detect_image_mime(&minimal_png()), Some("image/png"));
        assert_eq!(
            detect_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some("image/jpeg")
        );
        assert_eq!(
            detect_image_mime(b"RIFF\x00\x00\x00\x00WEBP"),
            Some("image/webp")
        );
        assert_eq!(detect_image_mime(b"GIF89a"), Some("image/gif"));
        assert_eq!(detect_image_mime(b"plain text"), None);
    }

    #[test]
    fn extracts_quoted_escaped_and_file_uri_image_paths() {
        let dir = std::env::temp_dir().join(format!("m_agi_media_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        let p1 = dir.join("my shot.png");
        let p2 = dir.join("second.jpg");
        fs::write(&p1, minimal_png()).expect("write png");
        fs::write(&p2, [0xFF, 0xD8, 0xFF, 0xE0]).expect("write jpg");

        let quoted = format!("'{}'", p1.display());
        assert_eq!(extract_pasted_image_paths(&quoted), Some(vec![p1.clone()]));

        let escaped = p1.display().to_string().replace(' ', "\\ ");
        assert_eq!(extract_pasted_image_paths(&escaped), Some(vec![p1.clone()]));

        let uri = format!("file://{}", p1.display().to_string().replace(' ', "%20"));
        assert_eq!(extract_pasted_image_paths(&uri), Some(vec![p1.clone()]));

        let multi = format!("{}\n{}", p1.display(), p2.display());
        assert_eq!(
            extract_pasted_image_paths(&multi),
            Some(vec![p1.clone(), p2.clone()])
        );

        assert_eq!(
            extract_pasted_image_paths("ordinary pasted text with shot.png"),
            None
        );

        let att = load_image_attachment(&p1).expect("load valid png");
        assert_eq!(att.mime_type, "image/png");
        assert_eq!(att.filename, "my shot.png");
        assert_eq!(
            read_image_base64(&att).expect("b64"),
            base64_encode(&minimal_png())
        );

        let clip_att = save_clipboard_image_bytes(&minimal_png(), &dir).expect("save clip");
        assert!(clip_att.filename.starts_with("clipboard-"));
        assert_eq!(clip_att.mime_type, "image/png");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_gnome_copied_files_single_and_multi_and_picks_mimes() {
        let dir =
            std::env::temp_dir().join(format!("m_agi_media_gnome_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");
        let p1 = dir.join("shot one.png");
        let p2 = dir.join("shot two.webp");
        fs::write(&p1, minimal_png()).expect("write png");
        fs::write(&p2, b"RIFF\x00\x00\x00\x00WEBP").expect("write webp");

        let u1 = format!("file://{}", p1.display().to_string().replace(' ', "%20"));
        let u2 = format!("file://{}", p2.display().to_string().replace(' ', "%20"));

        let single_copy = format!("copy\n{u1}");
        assert_eq!(
            extract_pasted_image_paths(&single_copy),
            Some(vec![p1.clone()])
        );

        let multi_copy = format!("copy\n{u1}\n{u2}");
        assert_eq!(
            extract_pasted_image_paths(&multi_copy),
            Some(vec![p1.clone(), p2.clone()])
        );

        let single_cut = format!("cut\n{u1}");
        assert_eq!(
            extract_pasted_image_paths(&single_cut),
            Some(vec![p1.clone()])
        );

        assert_eq!(
            pick_supported_mime(b"text/plain\nimage/bmp\nimage/png\n"),
            Some("image/png".to_string())
        );
        assert_eq!(
            pick_supported_mime(b"text/plain\nimage/bmp;charset=binary\n"),
            Some("image/bmp;charset=binary".to_string())
        );
        assert_eq!(pick_supported_mime(b"SAVE_TARGETS\ntext/plain\n"), None);

        let _ = fs::remove_dir_all(&dir);
    }
}

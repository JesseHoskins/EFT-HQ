//! Pure-Rust self-updater for `eft-hq`.
//!
//! Checks the latest GitHub release for `ASSET_NAME`, compares the release's
//! commit SHA/timestamp (first line of release `body`, falling back to
//! `target_commitish`) against local `version.txt`, downloads and validates
//! the zip archive *before* stopping the child hub process, then atomically
//! swaps `eft-hq.exe` and non-protected `data/` files while preserving user data.
//!
//! On Windows, HTTP calls use native WinHTTP (`windows` crate) with TLS,
//! system proxy discovery, explicit redirect handling (dropping auth headers
//! across origins), and zero child processes / console windows.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Deserialize;
use zip::ZipArchive;

use crate::timeutil;

pub const REPO: &str = "JesseHoskins/eft-hq";
pub const ASSET_NAME: &str = "eft-hq-windows.zip";
pub const CHANGELOG_FILE: &str = "last-update.txt";
pub const UPDATE_LOG_FILENAME: &str = "eft-hq.log";
pub const EXTRACTION_METHOD: &str = "zip crate (pure Rust, deflate)";
pub const PROTECTED_FILES: &[&str] = &[
    "manual.json",
    "cursor.json",
    "events.ndjson",
    "snapshot.json",
    "capture.json",
    "capture.log",
    "user_overrides.json",
    "quest_candidates.json",
    "config.json",
];
pub const PROTECTED_APP_FILES: &[&str] = &["config.json"];

const USER_AGENT: &str = "eft-hq-updater";
const GITHUB_API_VERSION: &str = "2022-11-28";
const API_TIMEOUT_MS: i32 = 5_000;
const DOWNLOAD_TIMEOUT_MS: i32 = 30_000;
const MAX_REDIRECTS: usize = 10;
const MAX_REASON_LEN: usize = 120;
const MAX_CHANGELOG_LEN: usize = 200;
const ASSET_NEWER_GRACE_SECS: i64 = 60;
const MAX_ZIP_FILE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ZIP_TOTAL_BYTES: u64 = 256 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES: usize = 128 * 1024 * 1024;

static UNIQUE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckResult {
    UpToDate { current: String },
    Updated { from: Option<String>, to: String },
    Skipped { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateProbeResult {
    UpToDate {
        current: Option<String>,
    },
    Available {
        current: Option<String>,
        latest: String,
        subject: Option<String>,
    },
    Skipped {
        reason: String,
    },
}

struct LatestReleaseInfo {
    asset_url: String,
    remote_ver: VersionInfo,
    asset_ts: Option<i64>,
    remote_short: String,
    changelog_subject: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionInfo {
    pub sha: Option<String>,
    pub ts: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedUrl {
    pub https: bool,
    pub host: String,
    pub port: u16,
    pub path_and_query: String,
}

#[derive(Debug, Deserialize)]
struct ReleaseJson {
    #[serde(default)]
    tag_name: Option<String>,
    #[serde(default)]
    target_commitish: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(Debug, Deserialize)]
struct AssetJson {
    name: String,
    url: String,
    #[serde(default)]
    updated_at: Option<String>,
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> io::Result<Self> {
        let base = std::env::temp_dir();
        let path = base.join(unique_name(prefix));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct RespawnGuard<G: FnOnce()> {
    func: Option<G>,
}

impl<G: FnOnce()> RespawnGuard<G> {
    fn new(func: G) -> Self {
        Self { func: Some(func) }
    }

    fn run_now(&mut self) {
        if let Some(f) = self.func.take() {
            f();
        }
    }

    fn disarm(&mut self) {
        self.func = None;
    }
}

impl<G: FnOnce()> Drop for RespawnGuard<G> {
    fn drop(&mut self) {
        self.run_now();
    }
}

/// Format a single timestamped update log line for `eft-hq.log`.
pub fn format_update_log_line(ts_iso: &str, msg: &str) -> String {
    let cleaned = sanitize_single_line(msg, 400);
    let body = if cleaned.is_empty() {
        "event"
    } else {
        cleaned.as_str()
    };
    format!("{ts_iso} [update] {body}\n")
}

/// Append a single timestamped update log line to `log_path`.
pub fn append_update_log_line(log_path: &Path, ts_iso: &str, msg: &str) -> io::Result<()> {
    use std::io::Write;
    if let Some(parent) = log_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    let line = format_update_log_line(ts_iso, msg);
    f.write_all(line.as_bytes())?;
    let _ = f.flush();
    Ok(())
}

/// Silently append a timestamped updater event to `<app_dir>\eft-hq.log`.
/// Never panics and never prints to a console.
/// File the web UI drops in the install dir to ask the tray process to
/// run its update flow. The Settings page runs in the serve child, which
/// cannot apply an update: only the tray owns stop-child / swap /
/// relaunch. The tray watches for this file and consumes it.
pub const UPDATE_REQUEST_FILE: &str = "update-request.json";

pub fn request_update_via_tray(app_dir: &Path) -> io::Result<()> {
    std::fs::write(
        app_dir.join(UPDATE_REQUEST_FILE),
        b"{\"source\":\"settings-ui\"}\n",
    )
}

/// One-shot: returns true (and removes the file) when a UI update
/// request is pending.
pub fn take_update_request(app_dir: &Path) -> bool {
    let p = app_dir.join(UPDATE_REQUEST_FILE);
    if p.exists() {
        let _ = std::fs::remove_file(&p);
        true
    } else {
        false
    }
}

pub fn log_update_event(app_dir: &Path, msg: &str) {
    let ts = timeutil::iso(timeutil::now());
    let log_path = app_dir.join(UPDATE_LOG_FILENAME);
    let _ = append_update_log_line(&log_path, &ts, msg);
}

fn rename_with_retry(src: &Path, dst: &Path) -> io::Result<()> {
    let mut last_err = None;
    for attempt in 0..5u64 {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(e) => {
                let retryable = matches!(e.raw_os_error(), Some(5) | Some(32) | Some(33))
                    || e.kind() == io::ErrorKind::PermissionDenied;
                last_err = Some(e);
                if !retryable || attempt == 4 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100 * (attempt + 1)));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("rename failed")))
}

fn unique_name(prefix: &str) -> String {
    let pid = std::process::id();
    let seq = UNIQUE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}-{pid}-{nanos}-{seq}")
}

fn is_hex_sha(s: &str) -> bool {
    let len = s.len();
    (7..=40).contains(&len) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Shorten a hex SHA to 7 characters (or leave shorter strings intact).
pub fn short_sha(sha: &str) -> &str {
    let end = sha.len().min(7);
    if sha.is_char_boundary(end) {
        &sha[..end]
    } else {
        sha
    }
}

fn sanitize_single_line(s: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max_len));
    let mut last_was_space = false;
    for ch in s.chars() {
        let normalized = if ch == '\r' || ch == '\n' || ch == '\t' || ch.is_control() {
            ' '
        } else {
            ch
        };
        if normalized == ' ' {
            if !out.is_empty() && !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            out.push(normalized);
            last_was_space = false;
        }
    }
    let trimmed = out.trim();
    if trimmed.chars().count() <= max_len {
        trimmed.to_string()
    } else {
        trimmed.chars().take(max_len).collect()
    }
}

/// Strip newlines/control whitespace and truncate a reason string for logs/UI.
pub fn sanitize_reason(s: &str) -> String {
    sanitize_single_line(s, MAX_REASON_LEN)
}

/// Extract the commit subject line from a GitHub release body.
///
/// Skips line 1 (the `<short_sha> <iso8601_utc>` version line), finds the
/// first non-empty line after it, sanitizes control chars/whitespace, and caps
/// length cleanly at `MAX_CHANGELOG_LEN` characters.
pub fn extract_changelog_subject(body: Option<&str>) -> Option<String> {
    let body = body?;
    let line = body
        .lines()
        .skip(1)
        .map(str::trim)
        .find(|l| !l.is_empty())?;
    let cleaned = sanitize_single_line(line, MAX_CHANGELOG_LEN);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Read the last saved update changelog subject from `app_dir/last-update.txt`.
///
/// Returns `None` if the file is missing, unreadable, or blank after sanitizing.
pub fn read_last_update_subject(app_dir: &Path) -> Option<String> {
    let raw = fs::read_to_string(app_dir.join(CHANGELOG_FILE)).ok()?;
    let cleaned = sanitize_single_line(&raw, MAX_CHANGELOG_LEN);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Parse an ISO-8601 UTC timestamp (`...Z`, `...z`, `...+00:00`, or `±HH:MM`)
/// into Unix epoch seconds.
pub fn parse_utc_ts(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    // Fast path for standard "...Z" / "...z" format.
    if let Some(stripped) = s.strip_suffix('Z').or_else(|| s.strip_suffix('z')) {
        let normalized = format!("{stripped}Z");
        return timeutil::parse_iso(&normalized);
    }
    // Handle numeric timezone offset like 2026-12-28T15:10:00-05:00 or +00:00.
    if let Some(t_idx) = s.find('T') {
        let date_part = &s[..t_idx];
        let rest = &s[t_idx + 1..];
        let offset_pos = rest.rfind(['+', '-']);
        if let Some(pos) = offset_pos {
            let time_part = &rest[..pos];
            let tz_part = &rest[pos..];
            let sign = if tz_part.starts_with('-') { -1i64 } else { 1i64 };
            let tz_digits = &tz_part[1..];
            let (tz_h, tz_m) = if let Some((h, m)) = tz_digits.split_once(':') {
                (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
            } else if tz_digits.len() == 4 {
                (
                    tz_digits[..2].parse::<i64>().ok()?,
                    tz_digits[2..].parse::<i64>().ok()?,
                )
            } else {
                return None;
            };
            let naive_iso = format!("{date_part}T{time_part}Z");
            let naive = timeutil::parse_iso(&naive_iso)?;
            let offset_secs = sign * (tz_h * 3600 + tz_m * 60);
            return Some(naive - offset_secs);
        }
    }
    timeutil::parse_iso(s)
}

/// Parse a `version.txt`-style string (`<sha> [<iso-timestamp>]`).
pub fn parse_version(raw: &str) -> VersionInfo {
    let first_line = raw.lines().next().unwrap_or("");
    let mut parts = first_line.split_whitespace();
    let sha = parts
        .next()
        .filter(|tok| is_hex_sha(tok))
        .map(|tok| tok.to_ascii_lowercase());
    let ts = parts.next().and_then(parse_utc_ts);
    VersionInfo { sha, ts }
}

/// Extract remote version info and `asset.updated_at` timestamp from a GitHub release.
///
/// The release `body` first token is parsed in the same format as `version.txt`
/// (`<sha> [<iso-timestamp>]`). If the body does not begin with a valid hex SHA,
/// `target_commitish` is used as a fallback. The remote timestamp is the maximum
/// of the body timestamp, `asset_updated_at`, and `published_at`.
pub fn extract_remote_version(
    body: Option<&str>,
    target_commitish: Option<&str>,
    asset_updated_at: Option<&str>,
    published_at: Option<&str>,
) -> (VersionInfo, Option<i64>) {
    let body_ver = body.map(parse_version).unwrap_or_default();
    let fallback_sha = target_commitish
        .map(str::trim)
        .filter(|s| is_hex_sha(s))
        .map(|s| s.to_ascii_lowercase());
    let sha = body_ver.sha.or(fallback_sha);

    let asset_ts = asset_updated_at.and_then(parse_utc_ts);
    let published_ts = published_at.and_then(parse_utc_ts);
    let max_ts = [body_ver.ts, asset_ts, published_ts]
        .into_iter()
        .flatten()
        .max();

    (VersionInfo { sha, ts: max_ts }, asset_ts)
}

/// Decide whether the remote release should replace the local installation.
pub fn is_newer(local: &VersionInfo, remote: &VersionInfo, asset_ts: Option<i64>) -> bool {
    match (&local.sha, &remote.sha) {
        (Some(l_sha), Some(r_sha)) => {
            if r_sha.starts_with(l_sha.as_str()) || l_sha.starts_with(r_sha.as_str()) {
                match (local.ts, asset_ts) {
                    (Some(l_ts), Some(a_ts)) => (a_ts - l_ts) > ASSET_NEWER_GRACE_SECS,
                    _ => false,
                }
            } else {
                match (local.ts, remote.ts) {
                    (Some(l_ts), Some(r_ts)) => r_ts > l_ts,
                    _ => true,
                }
            }
        }
        _ => match (local.ts, remote.ts) {
            (Some(l_ts), Some(r_ts)) => r_ts > l_ts,
            _ => local.sha.is_none(),
        },
    }
}

/// Check if a top-level filename inside `app_dir` refers to a protected app file.
///
/// Matches top-level filenames case-insensitively.
pub fn is_protected_app_file(name: &str) -> bool {
    let trimmed = name.trim_start_matches(['/', '\\']);
    if trimmed.contains('/') || trimmed.contains('\\') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    PROTECTED_APP_FILES
        .iter()
        .any(|p| p.eq_ignore_ascii_case(&lower))
}

/// Check if a path relative to `data/` refers to a protected user-data file.
///
/// Matches top-level filenames inside `data/` case-insensitively.
pub fn is_protected_data_file(rel_path: &str) -> bool {
    let trimmed = rel_path.trim_start_matches(['/', '\\']);
    if trimmed.contains('/') || trimmed.contains('\\') {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    PROTECTED_FILES
        .iter()
        .any(|p| p.eq_ignore_ascii_case(&lower))
}

/// Parse an `http://` or `https://` URL into host, port, and path+query.
pub fn parse_url(url: &str) -> Result<ParsedUrl, String> {
    let url = url.trim();
    let (https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("unsupported URL scheme".to_string());
    };

    // Split authority from path/query and strip any fragment.
    let rest = rest.split('#').next().unwrap_or(rest);
    let (authority, path_and_query) = match rest.find(['/', '?']) {
        Some(idx) => {
            let auth = &rest[..idx];
            let tail = &rest[idx..];
            let pq = if tail.starts_with('?') {
                format!("/{tail}")
            } else {
                tail.to_string()
            };
            (auth, pq)
        }
        None => (rest, "/".to_string()),
    };

    if authority.is_empty() {
        return Err("missing host in URL".to_string());
    }
    let default_port = if https { 443 } else { 80 };

    let (host, port) = if authority.starts_with('[') {
        let end = authority
            .find(']')
            .ok_or_else(|| "invalid IPv6 host in URL".to_string())?;
        let host = authority[1..end].to_string();
        let after = &authority[end + 1..];
        let port = if let Some(p) = after.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| "invalid port in URL".to_string())?
        } else if after.is_empty() {
            default_port
        } else {
            return Err("invalid host/port in URL".to_string());
        };
        (host, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| "invalid port in URL".to_string())?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), default_port)
    };

    if host.is_empty() {
        return Err("missing host in URL".to_string());
    }

    Ok(ParsedUrl {
        https,
        host,
        port,
        path_and_query,
    })
}

fn resolve_redirect_url(base: &ParsedUrl, location: &str) -> Result<ParsedUrl, String> {
    let loc = location.trim();
    if loc.starts_with("https://") || loc.starts_with("http://") {
        return parse_url(loc);
    }
    let scheme = if base.https { "https" } else { "http" };
    let default_port = if base.https { 443 } else { 80 };
    let host_part = if base.host.contains(':') {
        format!("[{}]", base.host)
    } else {
        base.host.clone()
    };
    let origin = if base.port == default_port {
        format!("{scheme}://{host_part}")
    } else {
        format!("{scheme}://{host_part}:{}", base.port)
    };
    if loc.starts_with('/') {
        parse_url(&format!("{origin}{loc}"))
    } else if let Some(rest) = loc.strip_prefix("//") {
        parse_url(&format!("{scheme}://{rest}"))
    } else {
        let base_path = base
            .path_and_query
            .split('?')
            .next()
            .unwrap_or("/");
        let dir = match base_path.rfind('/') {
            Some(i) => &base_path[..=i],
            None => "/",
        };
        parse_url(&format!("{origin}{dir}{loc}"))
    }
}

fn read_github_token() -> Option<String> {
    for var in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn read_local_version(app_dir: &Path) -> VersionInfo {
    let path = app_dir.join("version.txt");
    match fs::read_to_string(path) {
        Ok(raw) => parse_version(&raw),
        Err(_) => VersionInfo::default(),
    }
}

/// Read the local short commit SHA from `app_dir/version.txt`, if present.
pub fn read_local_version_short(app_dir: &Path) -> Option<String> {
    read_local_version(app_dir)
        .sha
        .as_deref()
        .map(short_sha)
        .map(str::to_string)
}

/// Embedded short commit SHA captured at compile time by `build.rs`, if available.
pub fn embedded_build_sha() -> Option<&'static str> {
    option_env!("EFT_HQ_BUILD_SHA")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Resolve the running build identity (short lowercase commit SHA).
///
/// Prefers `app_dir/version.txt` (the updater's durable stamp from CI /
/// release body line 1) and falls back to the compile-time git SHA.
pub fn current_build_version(app_dir: &Path) -> Option<String> {
    read_local_version_short(app_dir)
        .or_else(|| embedded_build_sha().map(|s| short_sha(s).to_ascii_lowercase()))
}

/// Remove stale `eft-hq.exe.old*` files left behind after a self-update.
///
/// Safe to call at startup; silently ignores missing directory or locked files.
pub fn cleanup_old_exe(app_dir: &Path) {
    let Ok(entries) = fs::read_dir(app_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.to_ascii_lowercase().starts_with("eft-hq.exe.old") {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn write_file_atomic(dst: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.{}",
        dst.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "tmp".to_string()),
        unique_name("upd")
    );
    let tmp_path = dst
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);
    if let Err(e) = fs::write(&tmp_path, data) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("write {}: {e}", dst.display()));
    }
    if let Err(e) = rename_with_retry(&tmp_path, dst) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("rename {}: {e}", dst.display()));
    }
    Ok(())
}

fn copy_file_atomic(src: &Path, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let tmp_name = format!(
        ".{}.{}",
        dst.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "tmp".to_string()),
        unique_name("upd")
    );
    let tmp_path = dst
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(tmp_name);
    if let Err(e) = fs::copy(src, &tmp_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("copy {}: {e}", dst.display()));
    }
    if let Err(e) = rename_with_retry(&tmp_path, dst) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("rename {}: {e}", dst.display()));
    }
    Ok(())
}

fn extract_zip_to_dir(zip_bytes: &[u8], dest_dir: &Path) -> Result<(), String> {
    let cursor = io::Cursor::new(zip_bytes);
    let mut archive =
        ZipArchive::new(cursor).map_err(|e| format!("invalid zip archive: {e}"))?;

    let mut total_written: u64 = 0;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("zip entry {i} error: {e}"))?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| "zip archive contains unsafe path".to_string())?;
        let out_path = dest_dir.join(rel);

        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("mkdir {}: {e}", out_path.display()))?;
            continue;
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }

        let mut out_file = fs::File::create(&out_path)
            .map_err(|e| format!("create {}: {e}", out_path.display()))?;
        let mut limited = (&mut entry).take(MAX_ZIP_FILE_BYTES + 1);
        let written = io::copy(&mut limited, &mut out_file)
            .map_err(|e| format!("extract {}: {e}", out_path.display()))?;
        if written > MAX_ZIP_FILE_BYTES {
            return Err("zip entry exceeds size limit".to_string());
        }
        total_written = total_written.saturating_add(written);
        if total_written > MAX_ZIP_TOTAL_BYTES {
            return Err("zip archive exceeds total size limit".to_string());
        }
    }

    Ok(())
}

fn find_file_in_dir_ci(dir: &Path, target_name: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.eq_ignore_ascii_case(target_name) {
                    return Some(path);
                }
            }
        }
    }
    None
}

fn find_src_root(extract_dir: &Path) -> Option<PathBuf> {
    let mut queue = vec![extract_dir.to_path_buf()];
    let mut i = 0;
    while i < queue.len() {
        let dir = queue[i].clone();
        i += 1;
        if find_file_in_dir_ci(&dir, "eft-hq.exe").is_some() {
            return Some(dir);
        }
        if let Ok(entries) = fs::read_dir(&dir) {
            let mut subdirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();
            queue.extend(subdirs);
        }
    }
    None
}

fn replace_exe(src_exe: &Path, app_dir: &Path) -> Result<(), String> {
    let dst_exe = app_dir.join("eft-hq.exe");
    let seq_name = unique_name("new");
    let staged_new = app_dir.join(format!("eft-hq.exe.{seq_name}"));
    let backup = app_dir.join(format!("eft-hq.exe.old.{seq_name}"));

    if let Err(e) = fs::copy(src_exe, &staged_new) {
        let _ = fs::remove_file(&staged_new);
        return Err(format!("stage eft-hq.exe: {e}"));
    }

    let had_existing = dst_exe.exists();
    if had_existing {
        if let Err(e) = rename_with_retry(&dst_exe, &backup) {
            let _ = fs::remove_file(&staged_new);
            return Err(format!("move existing eft-hq.exe: {e}"));
        }
    }

    if let Err(e) = rename_with_retry(&staged_new, &dst_exe) {
        let _ = fs::remove_file(&staged_new);
        if had_existing {
            let _ = rename_with_retry(&backup, &dst_exe);
        }
        return Err(format!("install new eft-hq.exe: {e}"));
    }

    if had_existing {
        // Best effort: succeeds on Unix / when not self-executing; on Windows
        // the running process keeps it locked until exit, and cleanup_old_exe
        // removes it on next startup.
        let _ = fs::remove_file(&backup);
    }

    Ok(())
}

fn copy_data_tree(src_data: &Path, dst_data: &Path) -> Result<(), String> {
    fs::create_dir_all(dst_data)
        .map_err(|e| format!("mkdir {}: {e}", dst_data.display()))?;
    copy_data_recursive(src_data, src_data, dst_data)
}

fn copy_data_recursive(root: &Path, cur: &Path, dst_data: &Path) -> Result<(), String> {
    let entries = fs::read_dir(cur).map_err(|e| format!("readdir {}: {e}", cur.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("readdir entry: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            copy_data_recursive(root, &path, dst_data)?;
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let rel = path
            .strip_prefix(root)
            .map_err(|e| format!("strip_prefix: {e}"))?;
        let rel_str = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let dst_file = dst_data.join(rel);
        if is_protected_data_file(&rel_str) && dst_file.exists() {
            continue;
        }
        copy_file_atomic(&path, &dst_file)?;
    }
    Ok(())
}

/// Swap an already-extracted release directory (containing `eft-hq.exe`) into `app_dir`.
///
/// Replaces `eft-hq.exe` via rename-aside (so a running Windows executable can be
/// updated), updates non-protected files under `data/` (and seeds protected files
/// only if they do not already exist), and copies `eft-hq.bat`, `LICENSE`, and
/// `version.txt` if present.
pub fn swap_extracted_dir(src_root: &Path, app_dir: &Path) -> Result<(), String> {
    let src_exe = find_file_in_dir_ci(src_root, "eft-hq.exe")
        .ok_or_else(|| "eft-hq.exe missing in archive".to_string())?;
    fs::create_dir_all(app_dir).map_err(|e| format!("mkdir {}: {e}", app_dir.display()))?;

    replace_exe(&src_exe, app_dir)?;

    let src_data = src_root.join("data");
    if src_data.is_dir() {
        copy_data_tree(&src_data, &app_dir.join("data"))?;
    }

    for extra in ["eft-hq.bat", "LICENSE", "version.txt"] {
        if is_protected_app_file(extra) && app_dir.join(extra).exists() {
            continue;
        }
        if let Some(src_file) = find_file_in_dir_ci(src_root, extra) {
            copy_file_atomic(&src_file, &app_dir.join(extra))?;
        }
    }

    Ok(())
}

/// Validate and apply an update zip payload directly to `app_dir`.
///
/// Uses the pure-Rust `zip` crate with zip-slip and size-limit protection.
pub fn apply_update_zip(zip_bytes: &[u8], app_dir: &Path) -> Result<(), String> {
    let tmp = TempDirGuard::new("eft-hq-update")
        .map_err(|e| format!("create temp dir: {e}"))?;
    extract_zip_to_dir(zip_bytes, &tmp.path)?;
    let src_root = find_src_root(&tmp.path)
        .ok_or_else(|| "eft-hq.exe missing in archive".to_string())?;
    swap_extracted_dir(&src_root, app_dir)
}

/// Check GitHub Releases for a newer `eft-hq-windows.zip`, download and validate
/// it before invoking `stop_child`, apply the update, and always invoke
/// `respawn_child` after `stop_child`.
///
/// Never panics and never prints to a console.
pub fn check_and_update<F, G>(
    app_dir: &Path,
    stop_child: F,
    respawn_child: G,
) -> UpdateCheckResult
where
    F: FnOnce(),
    G: FnOnce(),
{
    match check_and_update_inner(app_dir, stop_child, respawn_child, false) {
        Ok(res) => res,
        Err(reason) => {
            let clean = sanitize_reason(&reason);
            log_update_event(app_dir, &format!("update skipped: {clean}"));
            UpdateCheckResult::Skipped { reason: clean }
        }
    }
}

/// Like `check_and_update`, except `respawn_on_failure` is only invoked if
/// applying the update fails or unwinds. When an update succeeds, the caller
/// takes responsibility for relaunching onto the new executable (or falling
/// back to respawning the child if relaunch fails).
pub fn check_and_update_defer_respawn_on_success<F, G>(
    app_dir: &Path,
    stop_child: F,
    respawn_on_failure: G,
) -> UpdateCheckResult
where
    F: FnOnce(),
    G: FnOnce(),
{
    match check_and_update_inner(app_dir, stop_child, respawn_on_failure, true) {
        Ok(res) => res,
        Err(reason) => {
            let clean = sanitize_reason(&reason);
            log_update_event(app_dir, &format!("update skipped: {clean}"));
            UpdateCheckResult::Skipped { reason: clean }
        }
    }
}

fn execute_swap_with_guard<F, G, S>(
    stop_child: F,
    respawn_child: G,
    defer_respawn_on_success: bool,
    swap_fn: S,
) -> Result<(), String>
where
    F: FnOnce(),
    G: FnOnce(),
    S: FnOnce() -> Result<(), String>,
{
    stop_child();
    let mut respawn = RespawnGuard::new(respawn_child);
    let swap_res = swap_fn();
    if swap_res.is_ok() && defer_respawn_on_success {
        respawn.disarm();
    } else {
        respawn.run_now();
    }
    swap_res
}

fn fetch_latest_release(token: Option<&str>) -> Result<LatestReleaseInfo, String> {
    let api_url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let body_bytes = http_get(
        &api_url,
        "application/vnd.github+json",
        token,
        true,
        API_TIMEOUT_MS,
    )?;

    let release: ReleaseJson =
        serde_json::from_slice(&body_bytes).map_err(|e| format!("release json parse: {e}"))?;
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == ASSET_NAME)
        .ok_or_else(|| format!("asset {ASSET_NAME} not found"))?;

    let (remote_ver, asset_ts) = extract_remote_version(
        release.body.as_deref(),
        release.target_commitish.as_deref(),
        asset.updated_at.as_deref(),
        release.published_at.as_deref(),
    );
    let changelog_subject = extract_changelog_subject(release.body.as_deref());
    let remote_short = remote_ver
        .sha
        .as_deref()
        .map(short_sha)
        .map(str::to_string)
        .or_else(|| release.tag_name.clone())
        .unwrap_or_else(|| "latest".to_string());

    Ok(LatestReleaseInfo {
        asset_url: asset.url.clone(),
        remote_ver,
        asset_ts,
        remote_short,
        changelog_subject,
    })
}

fn evaluate_release_probe(local_ver: &VersionInfo, info: &LatestReleaseInfo) -> UpdateProbeResult {
    let local_short = local_ver.sha.as_deref().map(short_sha).map(str::to_string);
    if !is_newer(local_ver, &info.remote_ver, info.asset_ts) {
        return UpdateProbeResult::UpToDate {
            current: local_short.or_else(|| Some(info.remote_short.clone())),
        };
    }
    UpdateProbeResult::Available {
        current: local_short,
        latest: info.remote_short.clone(),
        subject: info.changelog_subject.clone(),
    }
}

/// Read-only update check for the Settings UI.
///
/// Queries the latest GitHub release and compares it with `app_dir/version.txt`
/// without downloading assets, stopping the hub, or modifying any files.
pub fn check_for_update(app_dir: &Path) -> UpdateProbeResult {
    let local_ver = read_local_version(app_dir);
    let token = read_github_token();
    match fetch_latest_release(token.as_deref()) {
        Ok(info) => evaluate_release_probe(&local_ver, &info),
        Err(reason) => {
            let clean = sanitize_reason(&reason);
            log_update_event(app_dir, &format!("update check skipped: {clean}"));
            UpdateProbeResult::Skipped { reason: clean }
        }
    }
}

fn check_and_update_inner<F, G>(
    app_dir: &Path,
    stop_child: F,
    respawn_child: G,
    defer_respawn_on_success: bool,
) -> Result<UpdateCheckResult, String>
where
    F: FnOnce(),
    G: FnOnce(),
{
    let local_ver = read_local_version(app_dir);
    let token = read_github_token();
    let info = fetch_latest_release(token.as_deref())?;
    let local_short = local_ver.sha.as_deref().map(short_sha).map(str::to_string);
    let remote_short = info.remote_short;

    if !is_newer(&local_ver, &info.remote_ver, info.asset_ts) {
        let current = local_short.unwrap_or(remote_short);
        return Ok(UpdateCheckResult::UpToDate { current });
    }

    log_update_event(
        app_dir,
        &format!(
            "update available: {} -> {}",
            local_short.as_deref().unwrap_or("unknown"),
            remote_short
        ),
    );

    // Download and fully extract/validate BEFORE stopping the running child.
    let zip_bytes = http_get(
        &info.asset_url,
        "application/octet-stream",
        token.as_deref(),
        false,
        DOWNLOAD_TIMEOUT_MS,
    )?;

    let tmp = TempDirGuard::new("eft-hq-update")
        .map_err(|e| format!("create temp dir: {e}"))?;
    extract_zip_to_dir(&zip_bytes, &tmp.path)?;
    let src_root = find_src_root(&tmp.path)
        .ok_or_else(|| "eft-hq.exe missing in archive".to_string())?;

    // Child is now stopped; ensure respawn_child runs if swapping errors or unwinds
    // (and always when `defer_respawn_on_success` is false).
    let swap_res = execute_swap_with_guard(
        stop_child,
        respawn_child,
        defer_respawn_on_success,
        || -> Result<(), String> {
            swap_extracted_dir(&src_root, app_dir)?;
            if find_file_in_dir_ci(&src_root, "version.txt").is_none() {
                if let Some(ref sha) = info.remote_ver.sha {
                    let text = match info.remote_ver.ts {
                        Some(ts) => format!("{sha} {}", timeutil::iso(ts)),
                        None => sha.clone(),
                    };
                    write_file_atomic(&app_dir.join("version.txt"), text.as_bytes())?;
                }
            }
            if let Some(ref subject) = info.changelog_subject {
                write_file_atomic(&app_dir.join(CHANGELOG_FILE), subject.as_bytes())?;
            }
            Ok(())
        },
    );
    if let Err(ref e) = swap_res {
        log_update_event(app_dir, &format!("update swap failed: {}", sanitize_reason(e)));
    }
    swap_res?;

    log_update_event(
        app_dir,
        &format!(
            "update swap ok: {} -> {}",
            local_short.as_deref().unwrap_or("unknown"),
            remote_short
        ),
    );

    Ok(UpdateCheckResult::Updated {
        from: local_short,
        to: remote_short,
    })
}

#[cfg(windows)]
fn http_get(
    initial_url: &str,
    accept: &str,
    bearer_token: Option<&str>,
    send_api_version: bool,
    timeout_ms: i32,
) -> Result<Vec<u8>, String> {
    use core::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::{
        WinHttpAddRequestHeaders, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
        WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
        WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ADDREQ_FLAG_ADD, WINHTTP_FLAG_REFRESH,
        WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER,
        WINHTTP_QUERY_LOCATION, WINHTTP_QUERY_STATUS_CODE,
    };

    struct Handle(*mut c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn to_wide_slice(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn query_header_string(hreq: *mut c_void, info_level: u32) -> Option<String> {
        let mut buf_len: u32 = 0;
        let mut idx: u32 = 0;
        unsafe {
            let _ = WinHttpQueryHeaders(
                hreq,
                info_level,
                PCWSTR::null(),
                None,
                &mut buf_len,
                &mut idx,
            );
        }
        if buf_len == 0 {
            return None;
        }
        let u16_len = (buf_len as usize).div_ceil(2);
        let mut buf: Vec<u16> = vec![0; u16_len];
        let mut actual_len = (buf.len() * 2) as u32;
        idx = 0;
        unsafe {
            WinHttpQueryHeaders(
                hreq,
                info_level,
                PCWSTR::null(),
                Some(buf.as_mut_ptr() as *mut c_void),
                &mut actual_len,
                &mut idx,
            )
            .ok()?;
        }
        let chars = (actual_len as usize) / 2;
        let slice = &buf[..chars.min(buf.len())];
        let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        Some(String::from_utf16_lossy(&slice[..end]))
    }

    let agent_w = to_wide(USER_AGENT);
    let session = Handle(unsafe {
        WinHttpOpen(
            PCWSTR(agent_w.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err("WinHttpOpen failed".to_string());
    }

    unsafe {
        WinHttpSetTimeouts(session.0, timeout_ms, timeout_ms, timeout_ms, timeout_ms)
            .map_err(|e| format!("WinHttpSetTimeouts: {e}"))?;
    }

    let mut current = parse_url(initial_url)?;
    let initial_host = current.host.clone();
    let mut send_auth = bearer_token.is_some();

    for _hop in 0..=MAX_REDIRECTS {
        let host_w = to_wide(&current.host);
        let conn = Handle(unsafe {
            WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), current.port, 0)
        });
        if conn.0.is_null() {
            return Err(format!("connect {} failed", current.host));
        }

        let verb_w = to_wide("GET");
        let path_w = to_wide(&current.path_and_query);
        let mut flags = WINHTTP_FLAG_REFRESH;
        if current.https {
            flags |= WINHTTP_FLAG_SECURE;
        }
        let req = Handle(unsafe {
            WinHttpOpenRequest(
                conn.0,
                PCWSTR(verb_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            )
        });
        if req.0.is_null() {
            return Err("WinHttpOpenRequest failed".to_string());
        }

        // Disable automatic redirects so we explicitly strip Authorization on
        // cross-origin redirects (GitHub API asset URL -> CDN presigned URL).
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
        unsafe {
            WinHttpSetOption(Some(req.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy))
                .map_err(|e| format!("WinHttpSetOption redirect: {e}"))?;
        }

        let mut headers = format!("Accept: {accept}\r\n");
        let same_host = current.host.eq_ignore_ascii_case(&initial_host);
        if send_api_version && same_host {
            headers.push_str(&format!("X-GitHub-Api-Version: {GITHUB_API_VERSION}\r\n"));
        }
        if send_auth && same_host {
            if let Some(tok) = bearer_token {
                headers.push_str(&format!("Authorization: Bearer {tok}\r\n"));
            }
        }
        let headers_w = to_wide_slice(&headers);
        unsafe {
            WinHttpAddRequestHeaders(req.0, &headers_w, WINHTTP_ADDREQ_FLAG_ADD)
                .map_err(|e| format!("WinHttpAddRequestHeaders: {e}"))?;
            WinHttpSendRequest(req.0, None, None, 0, 0, 0)
                .map_err(|e| format!("http send: {e}"))?;
            WinHttpReceiveResponse(req.0, std::ptr::null_mut())
                .map_err(|e| format!("http receive: {e}"))?;
        }

        let mut status: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let mut idx: u32 = 0;
        unsafe {
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut status_len,
                &mut idx,
            )
            .map_err(|e| format!("query status: {e}"))?;
        }

        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = query_header_string(req.0, WINHTTP_QUERY_LOCATION)
                .ok_or_else(|| format!("redirect {status} missing Location header"))?;
            let next = resolve_redirect_url(&current, &loc)?;
            // Never downgrade HTTPS to HTTP.
            if current.https && !next.https {
                return Err("refusing HTTPS to HTTP redirect".to_string());
            }
            if !next.host.eq_ignore_ascii_case(&current.host) {
                send_auth = false;
            }
            current = next;
            continue;
        }

        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }

        let mut out = Vec::new();
        loop {
            let mut avail: u32 = 0;
            unsafe {
                WinHttpQueryDataAvailable(req.0, &mut avail)
                    .map_err(|e| format!("query data: {e}"))?;
            }
            if avail == 0 {
                break;
            }
            let chunk_len = (avail as usize).min(64 * 1024);
            if out.len().saturating_add(chunk_len) > MAX_DOWNLOAD_BYTES {
                return Err("response exceeds download limit".to_string());
            }
            let start = out.len();
            out.resize(start + chunk_len, 0);
            let mut read: u32 = 0;
            unsafe {
                WinHttpReadData(
                    req.0,
                    out[start..].as_mut_ptr() as *mut c_void,
                    chunk_len as u32,
                    &mut read,
                )
                .map_err(|e| format!("read data: {e}"))?;
            }
            out.truncate(start + read as usize);
            if read == 0 {
                break;
            }
        }
        return Ok(out);
    }

    Err("too many redirects".to_string())
}

#[cfg(not(windows))]
fn http_get(
    _initial_url: &str,
    _accept: &str,
    _bearer_token: Option<&str>,
    _send_api_version: bool,
    _timeout_ms: i32,
) -> Result<Vec<u8>, String> {
    Err("HTTP update check is only implemented on Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = io::Cursor::new(Vec::new());
        {
            let mut zw = ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            for (name, data) in entries {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn update_request_signal_roundtrip() {
        let dir = std::env::temp_dir().join(format!("eft-hq-upd-req-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!take_update_request(&dir));
        request_update_via_tray(&dir).unwrap();
        assert!(dir.join(UPDATE_REQUEST_FILE).exists());
        assert!(take_update_request(&dir));
        assert!(!take_update_request(&dir), "request is one-shot");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_version_formats() {
        let v = parse_version("a4e56f4 2026-12-28T20:10:00Z\n\nSome notes");
        assert_eq!(v.sha.as_deref(), Some("a4e56f4"));
        assert_eq!(v.ts, timeutil::parse_iso("2026-12-28T20:10:00Z"));

        let v_upper = parse_version("B1D3C65abcdef 2026-12-28T19:25:56Z");
        assert_eq!(v_upper.sha.as_deref(), Some("b1d3c65abcdef"));
        assert!(v_upper.ts.is_some());

        let v_sha_only = parse_version("deadbeef");
        assert_eq!(v_sha_only.sha.as_deref(), Some("deadbeef"));
        assert_eq!(v_sha_only.ts, None);

        let v_prose = parse_version("Release v1.8 with updater");
        assert_eq!(v_prose.sha, None);
        assert_eq!(v_prose.ts, None);

        let v_empty = parse_version("   ");
        assert_eq!(v_empty, VersionInfo::default());
    }

    #[test]
    fn parse_utc_ts_offsets() {
        let z = parse_utc_ts("2026-12-28T20:10:00Z");
        assert_eq!(z, parse_utc_ts("2026-12-28T20:10:00+00:00"));
        assert_eq!(z, parse_utc_ts("2026-12-28T15:10:00-05:00"));
        assert_eq!(z, parse_utc_ts("2026-12-28T20:10:00.123z"));
        assert_eq!(parse_utc_ts("not-a-date"), None);
    }

    #[test]
    fn extract_remote_version_body_and_fallback() {
        let (v, asset_ts) = extract_remote_version(
            Some("a4e56f4 2026-12-28T20:10:00Z\nnotes"),
            Some("11111112222222"),
            Some("2026-12-28T20:10:30Z"),
            Some("2026-12-28T20:10:15Z"),
        );
        assert_eq!(v.sha.as_deref(), Some("a4e56f4"));
        assert_eq!(v.ts, timeutil::parse_iso("2026-12-28T20:10:30Z"));
        assert_eq!(asset_ts, timeutil::parse_iso("2026-12-28T20:10:30Z"));

        // Falls back to target_commitish when body has no hex SHA first token.
        let (v2, _) = extract_remote_version(
            Some("Release notes without SHA"),
            Some("B1D3C651234567890"),
            Some("2026-12-28T19:25:56Z"),
            None,
        );
        assert_eq!(v2.sha.as_deref(), Some("b1d3c651234567890"));
        assert_eq!(v2.ts, timeutil::parse_iso("2026-12-28T19:25:56Z"));
    }

    #[test]
    fn is_newer_comparisons() {
        let t1 = timeutil::parse_iso("2026-12-28T18:00:00Z");
        let t1_30s = timeutil::parse_iso("2026-12-28T18:00:30Z");
        let t1_2m = timeutil::parse_iso("2026-12-28T18:02:00Z");
        let t2 = timeutil::parse_iso("2026-12-28T19:00:00Z");

        // Same SHA (prefix match), asset within 60s -> up to date.
        let local = VersionInfo {
            sha: Some("a4e56f4".into()),
            ts: t1,
        };
        let remote_same = VersionInfo {
            sha: Some("a4e56f41234567890".into()),
            ts: t1_30s,
        };
        assert!(!is_newer(&local, &remote_same, t1_30s));

        // Same SHA, asset re-uploaded > 60s later -> update.
        assert!(is_newer(&local, &remote_same, t1_2m));

        // Different SHA, newer remote -> update.
        let remote_new = VersionInfo {
            sha: Some("b1d3c65".into()),
            ts: t2,
        };
        assert!(is_newer(&local, &remote_new, t2));

        // Different SHA, older remote -> do not downgrade.
        let local_newer = VersionInfo {
            sha: Some("c9e8d76".into()),
            ts: t2,
        };
        let remote_older = VersionInfo {
            sha: Some("b1d3c65".into()),
            ts: t1,
        };
        assert!(!is_newer(&local_newer, &remote_older, t1));

        // Missing local version.txt -> update.
        assert!(is_newer(&VersionInfo::default(), &remote_new, t2));

        // Different SHA, missing local ts -> update.
        let local_no_ts = VersionInfo {
            sha: Some("a4e56f4".into()),
            ts: None,
        };
        assert!(is_newer(&local_no_ts, &remote_new, t2));
    }

    #[test]
    fn protected_files_matching() {
        for name in PROTECTED_FILES {
            assert!(is_protected_data_file(name));
            assert!(is_protected_data_file(&name.to_ascii_uppercase()));
        }
        assert!(!is_protected_data_file("tarkov-meta.json"));
        assert!(!is_protected_data_file("anchors.json"));
        assert!(!is_protected_data_file("season_overrides.json"));
        assert!(!is_protected_data_file("sub/manual.json"));
        assert!(!is_protected_data_file("sub\\manual.json"));
    }

    #[test]
    fn url_parsing_and_redirects() {
        let u = parse_url("https://api.github.com/repos/JesseHoskins/eft-hq/releases/latest")
            .unwrap();
        assert!(u.https);
        assert_eq!(u.host, "api.github.com");
        assert_eq!(u.port, 443);
        assert_eq!(
            u.path_and_query,
            "/repos/JesseHoskins/eft-hq/releases/latest"
        );

        let u2 = parse_url("http://127.0.0.1:47812/api/state?full=1").unwrap();
        assert!(!u2.https);
        assert_eq!(u2.host, "127.0.0.1");
        assert_eq!(u2.port, 47812);
        assert_eq!(u2.path_and_query, "/api/state?full=1");

        let r = resolve_redirect_url(&u, "/other/path?x=1").unwrap();
        assert_eq!(r.host, "api.github.com");
        assert_eq!(r.path_and_query, "/other/path?x=1");

        let r2 =
            resolve_redirect_url(&u, "https://objects.githubusercontent.com/file.zip?sig=abc")
                .unwrap();
        assert_eq!(r2.host, "objects.githubusercontent.com");
        assert_eq!(r2.path_and_query, "/file.zip?sig=abc");

        assert!(parse_url("ftp://example.com/file").is_err());
    }

    #[test]
    fn apply_update_zip_swaps_exe_and_preserves_protected_files() {
        let dir = TempDirGuard::new("eft-hq-upd-test").unwrap();
        let app_dir = &dir.path;
        let data_dir = app_dir.join("data");
        fs::create_dir_all(&data_dir).unwrap();

        fs::write(app_dir.join("eft-hq.exe"), b"OLD_EXE").unwrap();
        fs::write(data_dir.join("manual.json"), b"USER_MANUAL").unwrap();
        fs::write(data_dir.join("cursor.json"), b"USER_CURSOR").unwrap();
        fs::write(data_dir.join("events.ndjson"), b"USER_EVENTS\n").unwrap();
        fs::write(data_dir.join("snapshot.json"), b"USER_SNAP").unwrap();
        fs::write(data_dir.join("capture.json"), b"USER_CAP").unwrap();
        fs::write(data_dir.join("capture.log"), b"USER_CAP_LOG").unwrap();
        fs::write(data_dir.join("tarkov-meta.json"), b"OLD_META").unwrap();

        let zip_bytes = make_zip(&[
            ("eft-hq-windows/eft-hq.exe", b"NEW_EXE"),
            ("eft-hq-windows/version.txt", b"b1d3c65 2026-12-28T20:00:00Z"),
            ("eft-hq-windows/eft-hq.bat", b"@echo off\r\n"),
            ("eft-hq-windows/LICENSE", b"MIT"),
            ("eft-hq-windows/data/manual.json", b"SEED_MANUAL"),
            ("eft-hq-windows/data/cursor.json", b"SEED_CURSOR"),
            ("eft-hq-windows/data/events.ndjson", b"SEED_EVENTS"),
            ("eft-hq-windows/data/snapshot.json", b"SEED_SNAP"),
            ("eft-hq-windows/data/capture.json", b"SEED_CAP"),
            ("eft-hq-windows/data/capture.log", b"SEED_CAP_LOG"),
            ("eft-hq-windows/data/tarkov-meta.json", b"NEW_META"),
            ("eft-hq-windows/data/anchors.json", b"NEW_ANCHORS"),
        ]);

        apply_update_zip(&zip_bytes, app_dir).unwrap();

        assert_eq!(fs::read(app_dir.join("eft-hq.exe")).unwrap(), b"NEW_EXE");
        assert_eq!(
            fs::read(app_dir.join("version.txt")).unwrap(),
            b"b1d3c65 2026-12-28T20:00:00Z"
        );
        assert_eq!(
            fs::read(app_dir.join("eft-hq.bat")).unwrap(),
            b"@echo off\r\n"
        );
        assert_eq!(fs::read(app_dir.join("LICENSE")).unwrap(), b"MIT");

        // All 6 protected user files must remain untouched.
        assert_eq!(fs::read(data_dir.join("manual.json")).unwrap(), b"USER_MANUAL");
        assert_eq!(fs::read(data_dir.join("cursor.json")).unwrap(), b"USER_CURSOR");
        assert_eq!(
            fs::read(data_dir.join("events.ndjson")).unwrap(),
            b"USER_EVENTS\n"
        );
        assert_eq!(fs::read(data_dir.join("snapshot.json")).unwrap(), b"USER_SNAP");
        assert_eq!(fs::read(data_dir.join("capture.json")).unwrap(), b"USER_CAP");
        assert_eq!(
            fs::read(data_dir.join("capture.log")).unwrap(),
            b"USER_CAP_LOG"
        );

        // Non-protected data files must be updated / added.
        assert_eq!(
            fs::read(data_dir.join("tarkov-meta.json")).unwrap(),
            b"NEW_META"
        );
        assert_eq!(
            fs::read(data_dir.join("anchors.json")).unwrap(),
            b"NEW_ANCHORS"
        );
    }

    #[test]
    fn apply_update_zip_seeds_missing_protected_files() {
        let dir = TempDirGuard::new("eft-hq-upd-seed").unwrap();
        let app_dir = &dir.path;
        let zip_bytes = make_zip(&[
            ("eft-hq.exe", b"NEW_EXE"),
            ("data/manual.json", b"SEED_MANUAL"),
            ("data/tarkov-meta.json", b"NEW_META"),
        ]);

        apply_update_zip(&zip_bytes, app_dir).unwrap();
        assert_eq!(
            fs::read(app_dir.join("data/manual.json")).unwrap(),
            b"SEED_MANUAL"
        );
        assert_eq!(
            fs::read(app_dir.join("data/tarkov-meta.json")).unwrap(),
            b"NEW_META"
        );
    }

    #[test]
    fn apply_update_zip_rejects_zip_slip_and_missing_exe() {
        let dir = TempDirGuard::new("eft-hq-upd-bad").unwrap();
        let app_dir = &dir.path;

        let slip_zip = make_zip(&[
            ("../escape.txt", b"EVIL"),
            ("eft-hq.exe", b"NEW_EXE"),
        ]);
        let err = apply_update_zip(&slip_zip, app_dir).unwrap_err();
        assert!(err.contains("unsafe path"), "unexpected err: {err}");
        assert!(!app_dir.join("eft-hq.exe").exists());

        let no_exe_zip = make_zip(&[("README.md", b"hello")]);
        let err = apply_update_zip(&no_exe_zip, app_dir).unwrap_err();
        assert!(err.contains("missing"), "unexpected err: {err}");

        let bad_bytes = b"not a zip file";
        assert!(apply_update_zip(bad_bytes, app_dir).is_err());
    }

    #[test]
    fn cleanup_old_exe_removes_only_old_backups() {
        let dir = TempDirGuard::new("eft-hq-cleanup").unwrap();
        let app_dir = &dir.path;
        fs::write(app_dir.join("eft-hq.exe"), b"CUR").unwrap();
        fs::write(app_dir.join("eft-hq.exe.old"), b"OLD1").unwrap();
        fs::write(app_dir.join("eft-hq.exe.old.123.456"), b"OLD2").unwrap();
        fs::write(app_dir.join("eft-hq.exe.OLD.999"), b"OLD3").unwrap();
        fs::write(app_dir.join("keep.txt"), b"KEEP").unwrap();

        cleanup_old_exe(app_dir);

        assert!(app_dir.join("eft-hq.exe").exists());
        assert!(app_dir.join("keep.txt").exists());
        assert!(!app_dir.join("eft-hq.exe.old").exists());
        assert!(!app_dir.join("eft-hq.exe.old.123.456").exists());
        assert!(!app_dir.join("eft-hq.exe.OLD.999").exists());
    }

    #[test]
    fn sanitize_reason_strips_newlines_and_truncates() {
        let long = format!("line1\r\n  line2\t{}", "x".repeat(200));
        let cleaned = sanitize_reason(&long);
        assert!(!cleaned.contains('\n'));
        assert!(!cleaned.contains('\r'));
        assert!(!cleaned.contains("  "));
        assert!(cleaned.starts_with("line1 line2 "));
        assert_eq!(cleaned.chars().count(), MAX_REASON_LEN);
    }

    #[test]
    fn extract_changelog_subject_cases() {
        // LF two-line body
        assert_eq!(
            extract_changelog_subject(Some("a4e56f4 2026-12-28T20:10:00Z\nfeat: add changelog line")),
            Some("feat: add changelog line".to_string())
        );
        // CRLF two-line body
        assert_eq!(
            extract_changelog_subject(Some("a4e56f4 2026-12-28T20:10:00Z\r\nfix: handle crlf")),
            Some("fix: handle crlf".to_string())
        );
        // Single-line body
        assert_eq!(
            extract_changelog_subject(Some("a4e56f4 2026-12-28T20:10:00Z")),
            None
        );
        // Empty / None body
        assert_eq!(extract_changelog_subject(None), None);
        assert_eq!(extract_changelog_subject(Some("")), None);
        assert_eq!(extract_changelog_subject(Some("   \r\n   \n")), None);
        // Blank line 2, text on line 3
        assert_eq!(
            extract_changelog_subject(Some("a4e56f4 2026-12-28T20:10:00Z\n\n  third line  ")),
            Some("third line".to_string())
        );
        // Long / whitespace-heavy subject
        let long_subj = format!("prefix\t\t  {}", "y".repeat(250));
        let body = format!("a4e56f4 2026-12-28T20:10:00Z\n{long_subj}");
        let extracted = extract_changelog_subject(Some(&body)).unwrap();
        assert!(extracted.starts_with("prefix "));
        assert!(!extracted.contains('\t'));
        assert!(!extracted.contains("  "));
        assert_eq!(extracted.chars().count(), MAX_CHANGELOG_LEN);
    }

    #[test]
    fn parse_version_two_line_body() {
        let v = parse_version("a4e56f4 2026-12-28T20:10:00Z\nfeat: changelog");
        assert_eq!(v.sha.as_deref(), Some("a4e56f4"));
        assert_eq!(v.ts, timeutil::parse_iso("2026-12-28T20:10:00Z"));

        let v_sha_only = parse_version("a4e56f4\n2026-12-28T20:10:00Z");
        assert_eq!(v_sha_only.sha.as_deref(), Some("a4e56f4"));
        assert_eq!(v_sha_only.ts, None);
    }

    #[test]
    fn read_last_update_subject_lifecycle() {
        let dir = TempDirGuard::new("eft-hq-changelog").unwrap();
        let app_dir = &dir.path;
        assert_eq!(read_last_update_subject(app_dir), None);

        write_file_atomic(&app_dir.join(CHANGELOG_FILE), b"   \n\t  ").unwrap();
        assert_eq!(read_last_update_subject(app_dir), None);

        write_file_atomic(&app_dir.join(CHANGELOG_FILE), b"feat: first update\n").unwrap();
        assert_eq!(
            read_last_update_subject(app_dir),
            Some("feat: first update".to_string())
        );

        write_file_atomic(&app_dir.join(CHANGELOG_FILE), b"fix: second update").unwrap();
        assert_eq!(
            read_last_update_subject(app_dir),
            Some("fix: second update".to_string())
        );
    }

    #[test]
    fn changelog_file_not_protected() {
        assert!(!PROTECTED_FILES.iter().any(|p| p.eq_ignore_ascii_case(CHANGELOG_FILE)));
    }

    #[test]
    fn user_overrides_and_candidates_are_protected() {
        assert!(PROTECTED_FILES.contains(&"user_overrides.json"));
        assert!(PROTECTED_FILES.contains(&"quest_candidates.json"));
        assert!(is_protected_data_file("user_overrides.json"));
        assert!(is_protected_data_file("USER_OVERRIDES.JSON"));
        assert!(is_protected_data_file("quest_candidates.json"));
        assert!(is_protected_data_file("Quest_Candidates.json"));

        let dir = TempDirGuard::new("eft-hq-upd-uo").unwrap();
        let app_dir = dir.path.join("app");
        let src_root = dir.path.join("src");
        let app_data = app_dir.join("data");
        let src_data = src_root.join("data");
        fs::create_dir_all(&app_data).unwrap();
        fs::create_dir_all(&src_data).unwrap();

        let existing_uo = br#"{"quests":{"abc123":{"name":"My Confirmed Quest"}}}"#;
        let archive_uo = br#"{"quests":{"zzz999":{"name":"Archive Quest"}}}"#;
        fs::write(app_dir.join("eft-hq.exe"), b"OLD_EXE").unwrap();
        fs::write(app_data.join("user_overrides.json"), existing_uo).unwrap();
        fs::write(app_data.join("quest_candidates.json"), b"{\"candidates\":[]}").unwrap();

        fs::write(src_root.join("eft-hq.exe"), b"NEW_EXE").unwrap();
        fs::write(src_data.join("user_overrides.json"), archive_uo).unwrap();
        fs::write(
            src_data.join("quest_candidates.json"),
            b"{\"candidates\":[{\"name\":\"Other\",\"trader\":\"Prapor\",\"seen_utc\":\"2026-01-01T00:00:00Z\"}]}",
        )
        .unwrap();

        swap_extracted_dir(&src_root, &app_dir).unwrap();

        assert_eq!(fs::read(app_dir.join("eft-hq.exe")).unwrap(), b"NEW_EXE");
        assert_eq!(fs::read(app_data.join("user_overrides.json")).unwrap(), existing_uo);
        assert_eq!(
            fs::read(app_data.join("quest_candidates.json")).unwrap(),
            b"{\"candidates\":[]}"
        );
    }

    #[test]
    fn update_log_line_format_and_append() {
        assert_eq!(
            format_update_log_line("2026-12-29T19:40:00Z", "swap ok\nline 2"),
            "2026-12-29T19:40:00Z [update] swap ok line 2\n"
        );
        assert_eq!(
            format_update_log_line("2026-12-29T19:40:00Z", "   "),
            "2026-12-29T19:40:00Z [update] event\n"
        );
        let dir = TempDirGuard::new("eft-hq-upd-log").unwrap();
        let log_path = dir.path.join(UPDATE_LOG_FILENAME);
        append_update_log_line(&log_path, "2026-12-29T19:40:00Z", "first").unwrap();
        append_update_log_line(&log_path, "2026-12-29T19:40:01Z", "second").unwrap();
        let content = fs::read_to_string(&log_path).unwrap();
        assert_eq!(
            content,
            "2026-12-29T19:40:00Z [update] first\n2026-12-29T19:40:01Z [update] second\n"
        );
    }

    #[test]
    fn execute_swap_with_guard_semantics() {
        use std::cell::Cell;

        // Non-deferred: always respawns on success and failure.
        let stopped = Cell::new(false);
        let respawned = Cell::new(false);
        let res = execute_swap_with_guard(
            || stopped.set(true),
            || respawned.set(true),
            false,
            || Ok(()),
        );
        assert!(res.is_ok());
        assert!(stopped.get());
        assert!(respawned.get());

        // Deferred: does NOT respawn on success (caller relaunches new tray).
        stopped.set(false);
        respawned.set(false);
        let res = execute_swap_with_guard(
            || stopped.set(true),
            || respawned.set(true),
            true,
            || Ok(()),
        );
        assert!(res.is_ok());
        assert!(stopped.get());
        assert!(!respawned.get());

        // Deferred: DOES respawn on failure so hub stays running.
        stopped.set(false);
        respawned.set(false);
        let res = execute_swap_with_guard(
            || stopped.set(true),
            || respawned.set(true),
            true,
            || Err("boom".to_string()),
        );
        assert_eq!(res.unwrap_err(), "boom");
        assert!(stopped.get());
        assert!(respawned.get());
    }

    #[test]
    fn apply_update_zip_preserves_config_json() {
        assert!(PROTECTED_APP_FILES.contains(&"config.json"));
        assert!(is_protected_app_file("config.json"));
        assert!(is_protected_app_file("CONFIG.JSON"));
        assert!(!is_protected_app_file("sub/config.json"));
        assert!(!is_protected_app_file("version.txt"));
        assert!(is_protected_data_file("config.json"));

        let dir = TempDirGuard::new("eft-hq-upd-config").unwrap();
        let app_dir = &dir.path;
        let data_dir = app_dir.join("data");
        fs::create_dir_all(&data_dir).unwrap();

        let user_cfg = br#"{"logs_dir":"C:\\MyGames\\Tarkov\\Logs","port":47812}"#;
        let user_data_cfg = br#"{"custom":true}"#;
        fs::write(app_dir.join("eft-hq.exe"), b"OLD_EXE").unwrap();
        fs::write(app_dir.join("config.json"), user_cfg).unwrap();
        fs::write(data_dir.join("config.json"), user_data_cfg).unwrap();

        let zip_bytes = make_zip(&[
            ("eft-hq-windows/eft-hq.exe", b"NEW_EXE"),
            ("eft-hq-windows/version.txt", b"c1d2e3f 2026-12-30T00:00:00Z"),
            ("eft-hq-windows/config.json", br#"{"logs_dir":"OVERWRITTEN"}"#),
            ("eft-hq-windows/data/config.json", br#"{"custom":false}"#),
        ]);

        apply_update_zip(&zip_bytes, app_dir).unwrap();

        assert_eq!(fs::read(app_dir.join("eft-hq.exe")).unwrap(), b"NEW_EXE");
        assert_eq!(
            fs::read(app_dir.join("version.txt")).unwrap(),
            b"c1d2e3f 2026-12-30T00:00:00Z"
        );
        assert_eq!(fs::read(app_dir.join("config.json")).unwrap(), user_cfg);
        assert_eq!(fs::read(data_dir.join("config.json")).unwrap(), user_data_cfg);
    }

    #[test]
    fn apply_update_zip_exe_only_without_bat() {
        let dir = TempDirGuard::new("eft-hq-upd-exe-only").unwrap();
        let app_dir = &dir.path;
        let data_dir = app_dir.join("data");
        fs::create_dir_all(&data_dir).unwrap();
        let user_cfg = br#"{"port":47812,"maps_extracts_default":true}"#;
        fs::write(app_dir.join("eft-hq.exe"), b"OLD_EXE").unwrap();
        fs::write(app_dir.join("config.json"), user_cfg).unwrap();

        let zip_bytes = make_zip(&[
            ("eft-hq.exe", b"NEW_EXE"),
            ("version.txt", b"abcdef1 2026-12-30T01:00:00Z"),
            ("LICENSE", b"MIT"),
            ("data/tarkov-meta.json", b"{}"),
        ]);

        apply_update_zip(&zip_bytes, app_dir).unwrap();

        assert_eq!(fs::read(app_dir.join("eft-hq.exe")).unwrap(), b"NEW_EXE");
        assert_eq!(
            fs::read(app_dir.join("version.txt")).unwrap(),
            b"abcdef1 2026-12-30T01:00:00Z"
        );
        assert_eq!(fs::read(app_dir.join("LICENSE")).unwrap(), b"MIT");
        assert_eq!(fs::read(app_dir.join("config.json")).unwrap(), user_cfg);
        assert!(!app_dir.join("eft-hq.bat").exists());
    }

    #[test]
    fn evaluate_release_probe_cases() {
        let t1 = timeutil::parse_iso("2026-12-29T18:00:00Z");
        let t2 = timeutil::parse_iso("2026-12-30T00:00:00Z");
        let local = VersionInfo {
            sha: Some("1111111abcdef".into()),
            ts: t1,
        };

        let same_info = LatestReleaseInfo {
            asset_url: "https://example.invalid/asset.zip".into(),
            remote_ver: VersionInfo {
                sha: Some("1111111abcdef".into()),
                ts: t1,
            },
            asset_ts: t1,
            remote_short: "1111111".into(),
            changelog_subject: Some("same release".into()),
        };
        assert_eq!(
            evaluate_release_probe(&local, &same_info),
            UpdateProbeResult::UpToDate {
                current: Some("1111111".into()),
            }
        );

        let newer_info = LatestReleaseInfo {
            asset_url: "https://example.invalid/asset.zip".into(),
            remote_ver: VersionInfo {
                sha: Some("2222222abcdef".into()),
                ts: t2,
            },
            asset_ts: t2,
            remote_short: "2222222".into(),
            changelog_subject: Some("feat: settings tab".into()),
        };
        assert_eq!(
            evaluate_release_probe(&local, &newer_info),
            UpdateProbeResult::Available {
                current: Some("1111111".into()),
                latest: "2222222".into(),
                subject: Some("feat: settings tab".into()),
            }
        );
    }

    #[test]
    fn current_build_version_prefers_version_txt_over_embedded() {
        let dir = TempDirGuard::new("cur-build-ver").unwrap();
        assert_eq!(
            current_build_version(&dir.path),
            embedded_build_sha().map(|s| short_sha(s).to_ascii_lowercase())
        );
        fs::write(dir.path.join("version.txt"), b"ABCDEF1234 2026-12-30T12:00:00Z\n").unwrap();
        assert_eq!(current_build_version(&dir.path).as_deref(), Some("abcdef1"));
    }
}

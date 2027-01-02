//! serve mode: tiny_http on 127.0.0.1 only. The localhost binding is the
//! security boundary — no auth, no other interface is ever bound.

use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Response, Server};

const MAX_MANUAL_BODY_BYTES: usize = 16 * 1024;
const MAX_MANUAL_KEY_LEN: usize = 128;
const MAX_MANUAL_NOTE_LEN: usize = 1000;

use crate::capture::CaptureController;
use crate::meta::{MapsMeta, Meta};
use crate::scoring::Anchors;
use crate::state::{self, Config};
use crate::timeutil;

const INDEX: &str = include_str!("../ui/index.html");
const CSS: &str = include_str!("../ui/style.css");
const JS: &str = include_str!("../ui/app.js");

fn embedded_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    let bytes: &'static [u8] = match path {
        // Trader portraits (official wiki, bundled locally)
        "/assets/traders/prapor.webp" => include_bytes!("../ui/assets/traders/prapor.webp"),
        "/assets/traders/therapist.webp" => include_bytes!("../ui/assets/traders/therapist.webp"),
        "/assets/traders/fence.webp" => include_bytes!("../ui/assets/traders/fence.webp"),
        "/assets/traders/skier.webp" => include_bytes!("../ui/assets/traders/skier.webp"),
        "/assets/traders/peacekeeper.webp" => include_bytes!("../ui/assets/traders/peacekeeper.webp"),
        "/assets/traders/mechanic.webp" => include_bytes!("../ui/assets/traders/mechanic.webp"),
        "/assets/traders/ragman.webp" => include_bytes!("../ui/assets/traders/ragman.webp"),
        "/assets/traders/jaeger.webp" => include_bytes!("../ui/assets/traders/jaeger.webp"),
        "/assets/traders/lightkeeper.webp" => include_bytes!("../ui/assets/traders/lightkeeper.webp"),
        // Map art (official wiki, bundled locally)
        "/assets/maps/customs.webp" => include_bytes!("../ui/assets/maps/customs.webp"),
        "/assets/maps/factory.webp" => include_bytes!("../ui/assets/maps/factory.webp"),
        "/assets/maps/ground-zero.webp" => include_bytes!("../ui/assets/maps/ground-zero.webp"),
        "/assets/maps/interchange.webp" => include_bytes!("../ui/assets/maps/interchange.webp"),
        "/assets/maps/lighthouse.webp" => include_bytes!("../ui/assets/maps/lighthouse.webp"),
        "/assets/maps/reserve.webp" => include_bytes!("../ui/assets/maps/reserve.webp"),
        "/assets/maps/shoreline.webp" => include_bytes!("../ui/assets/maps/shoreline.webp"),
        "/assets/maps/streets-of-tarkov.webp" => include_bytes!("../ui/assets/maps/streets-of-tarkov.webp"),
        "/assets/maps/terminal.webp" => include_bytes!("../ui/assets/maps/terminal.webp"),
        "/assets/maps/the-lab.webp" => include_bytes!("../ui/assets/maps/the-lab.webp"),
        "/assets/maps/the-labyrinth.webp" => include_bytes!("../ui/assets/maps/the-labyrinth.webp"),
        "/assets/maps/woods.webp" => include_bytes!("../ui/assets/maps/woods.webp"),
        "/assets/maps/customs-topdown.svg" => {
            return Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../ui/assets/maps/customs-topdown.svg"),
            ));
        }
        "/assets/maps/factory-topdown.svg" => {
            return Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../ui/assets/maps/factory-topdown.svg"),
            ));
        }
        "/assets/maps/ground-zero-topdown.svg" => {
            return Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../ui/assets/maps/ground-zero-topdown.svg"),
            ));
        }
        "/assets/maps/interchange-topdown.svg" => {
            return Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../ui/assets/maps/interchange-topdown.svg"),
            ));
        }
        "/assets/maps/lighthouse-topdown.svg" => {
            return Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../ui/assets/maps/lighthouse-topdown.svg"),
            ));
        }
        "/assets/maps/reserve-topdown.svg" => {
            return Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../ui/assets/maps/reserve-topdown.svg"),
            ));
        }
        "/assets/maps/shoreline-topdown.svg" => {
            return Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../ui/assets/maps/shoreline-topdown.svg"),
            ));
        }
        "/assets/maps/streets-of-tarkov-topdown.svg" => {
            return Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../ui/assets/maps/streets-of-tarkov-topdown.svg"),
            ));
        }
        "/assets/maps/woods-topdown.svg" => {
            return Some((
                "image/svg+xml; charset=utf-8",
                include_bytes!("../ui/assets/maps/woods-topdown.svg"),
            ));
        }
        _ => return None,
    };
    Some(("image/webp", bytes))
}

fn binary_response(status: u16, ct: &str, body: &[u8]) -> Response<std::io::Cursor<Vec<u8>>> {
    let cache = Header::from_bytes(&b"Cache-Control"[..], &b"public, max-age=86400"[..]).unwrap();
    Response::from_data(body.to_vec())
        .with_header(header(ct))
        .with_header(cache)
        .with_status_code(status)
}

fn header(ct: &str) -> Header {
    Header::from_bytes(&b"Content-Type"[..], ct.as_bytes()).unwrap()
}

fn json_response(status: u16, v: &Value) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_data(serde_json::to_vec(v).unwrap())
        .with_header(header("application/json"))
        .with_status_code(status)
}

fn text_response(status: u16, ct: &str, body: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    // The UI shell (index/app.js/style.css) must never be served from a
    // stale cache: after a self-update relaunches the app, a cached
    // pre-update app.js makes the new build look unchanged (v2.8: the
    // multi-map Dispatch grouping "didn't ship" on a machine whose
    // snapshot already carried the new data).
    let no_store = Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]).unwrap();
    Response::from_data(body.as_bytes().to_vec())
        .with_header(header(ct))
        .with_header(no_store)
        .with_status_code(status)
}

pub fn rebuild_snapshot(cfg: &Config) -> Value {
    let build_ver = state::current_build_version();
    rebuild_snapshot_for_build(cfg, build_ver.as_deref())
}

pub fn rebuild_snapshot_for_build(cfg: &Config, build_version: Option<&str>) -> Value {
    let events = state::load_events(&cfg.data_dir);
    let manual = state::load_manual(&cfg.data_dir);
    let meta = Meta::load(&cfg.data_dir);
    let anchors = Anchors::load(&cfg.data_dir);
    let cursor = state::load_cursor(&cfg.data_dir);
    let candidates = crate::meta::load_quest_candidates(&cfg.data_dir);
    // v2.31: stored raid plans ride into every rebuild so Session's
    // plan-vs-outcome survives non-digest snapshot rebuilds too.
    let raid_plans = state::load_raid_plans(&cfg.data_dir);
    let snap = state::build_snapshot_full_for_build(
        &events,
        &manual,
        &meta,
        &cursor,
        &anchors,
        &candidates.candidates,
        &raid_plans,
        build_version,
    );
    let _ = state::write_snapshot(&cfg.data_dir, &snap);
    snap
}

/// Ensure the on-disk snapshot matches `current_build` before serving.
///
/// Rebuilds (via incremental digest when logs are available, otherwise from
/// local state) if the snapshot is missing, unstamped (legacy), or stamped by
/// a different build. Returns `true` when a rebuild was triggered.
pub fn ensure_fresh_snapshot_for_build(
    cfg: &Config,
    resolved_logs: Option<&Path>,
    current_build: Option<&str>,
) -> bool {
    let existing = state::load_snapshot(&cfg.data_dir);
    if !state::snapshot_is_stale(&existing, current_build) {
        return false;
    }
    if let Some(logs_dir) = resolved_logs {
        let mut digest_cfg = cfg.clone();
        digest_cfg.logs_dir = Some(logs_dir.to_path_buf());
        if state::run_digest_for_build(&digest_cfg, current_build).is_ok() {
            return true;
        }
    }
    rebuild_snapshot_for_build(cfg, current_build);
    true
}

fn install_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

struct LogsRuntime {
    cfg: Mutex<Config>,
    config_path: PathBuf,
    config_lock: Mutex<()>,
    local_appdata: Option<String>,
}

impl LogsRuntime {
    fn new(cfg: Config, config_path: PathBuf) -> Self {
        Self {
            cfg: Mutex::new(cfg),
            config_path,
            config_lock: Mutex::new(()),
            local_appdata: std::env::var("LOCALAPPDATA").ok(),
        }
    }

    fn current_cfg(&self) -> Config {
        self.cfg.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn resolve_logs(&self, cfg: &Config) -> Option<(PathBuf, &'static str, state::LogDirInfo)> {
        let (path, source) =
            state::detect_logs_dir(cfg.logs_dir.as_deref(), self.local_appdata.as_deref())?;
        let info = state::inspect_logs_dir(&path)?;
        Some((path, source, info))
    }

    fn build_logs_info(&self, cfg: &Config, raids_override: Option<usize>) -> Value {
        let (found, path_val, source, sessions, logs_through) = match self.resolve_logs(cfg) {
            Some((p, src, info)) => (
                true,
                json!(p.to_string_lossy()),
                src,
                info.sessions,
                info.logs_through,
            ),
            None => (false, Value::Null, "none", 0usize, None),
        };
        let cursor = state::load_cursor(&cfg.data_dir);
        let raids_parsed = raids_override.unwrap_or_else(|| {
            state::load_snapshot(&cfg.data_dir)
                .pointer("/health/raids_parsed")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize
        });
        json!({
            "configured": cfg.logs_dir.is_some(),
            "found": found,
            "path": path_val,
            "source": source,
            "sessions": sessions,
            "logs_through": logs_through,
            "last_digest_utc": cursor.last_digest_utc,
            "raids_parsed": raids_parsed,
        })
    }
}

fn read_maps_bool_default(config_path: &Path, key: &str, fallback: bool) -> bool {
    let Ok(bytes) = std::fs::read(config_path) else {
        return fallback;
    };
    let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
        return fallback;
    };
    v.get(key).and_then(|x| x.as_bool()).unwrap_or(fallback)
}

fn save_maps_bool_default(
    config_path: &Path,
    cfg: &Config,
    key: &str,
    enabled: bool,
) -> Result<(), String> {
    let mut map: Map<String, Value> = match std::fs::read(config_path) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(m)) => m,
            _ => return Err("existing config.json is not a valid JSON object".to_string()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut m = Map::new();
            m.insert("data_dir".to_string(), json!(cfg.data_dir.to_string_lossy()));
            m.insert("port".to_string(), json!(cfg.port));
            if let Some(off) = cfg.utc_offset_minutes {
                m.insert("utc_offset_minutes".to_string(), json!(off));
            }
            m
        }
        Err(e) => return Err(e.to_string()),
    };
    map.insert(key.to_string(), json!(enabled));
    if let Some(parent) = config_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let encoded = serde_json::to_vec_pretty(&Value::Object(map)).map_err(|e| e.to_string())?;
    state::atomic_write(config_path, &encoded).map_err(|e| e.to_string())
}

// v2.25B: value-typed sibling of the bool helpers above, same
// read-modify-write + atomic_write discipline. Used by raid_stack,
// the per-map set of opportunistic quests the player stacked into
// BRING with the +Raid toggles.
fn read_config_value(config_path: &Path, key: &str) -> Option<Value> {
    let bytes = std::fs::read(config_path).ok()?;
    let v = serde_json::from_slice::<Value>(&bytes).ok()?;
    v.get(key).cloned()
}

fn save_config_value(
    config_path: &Path,
    cfg: &Config,
    key: &str,
    value: Value,
) -> Result<(), String> {
    let mut map: Map<String, Value> = match std::fs::read(config_path) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(m)) => m,
            _ => return Err("existing config.json is not a valid JSON object".to_string()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut m = Map::new();
            m.insert("data_dir".to_string(), json!(cfg.data_dir.to_string_lossy()));
            m.insert("port".to_string(), json!(cfg.port));
            if let Some(off) = cfg.utc_offset_minutes {
                m.insert("utc_offset_minutes".to_string(), json!(off));
            }
            m
        }
        Err(e) => return Err(e.to_string()),
    };
    map.insert(key.to_string(), value);
    if let Some(parent) = config_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let encoded = serde_json::to_vec_pretty(&Value::Object(map)).map_err(|e| e.to_string())?;
    state::atomic_write(config_path, &encoded).map_err(|e| e.to_string())
}

/// raid_stack: { "<map name>": ["<quest key>", ...], ... } — the
/// Dispatch +Raid stacking state, persisted per map.
fn read_raid_stack(config_path: &Path) -> Value {
    match read_config_value(config_path, "raid_stack") {
        Some(v @ Value::Object(_)) => v,
        _ => json!({}),
    }
}

fn save_raid_stack(config_path: &Path, cfg: &Config, value: Value) -> Result<(), String> {
    save_config_value(config_path, cfg, "raid_stack", value)
}

/// maps_show_all: { "<map name>": true, ... } — the Maps view's
/// per-map scope choice (v2.26). Absent/false = run-plan scope
/// (Dispatch's Top 3 + stacked); true = the full map slate. Same
/// value-typed store as raid_stack.
fn read_maps_show_all(config_path: &Path) -> Value {
    match read_config_value(config_path, "maps_show_all") {
        Some(v @ Value::Object(_)) => v,
        _ => json!({}),
    }
}

fn save_maps_show_all(config_path: &Path, cfg: &Config, value: Value) -> Result<(), String> {
    save_config_value(config_path, cfg, "maps_show_all", value)
}

/// raid_skip: { "<map name>": ["<quest key>", ...], ... } — the
/// v2.29 Sweep's per-map opt-out set: quests the player has taken
/// OUT of a map's run (the run itself is every doable quest by
/// default). Structural clone of raid_stack, same store discipline.
/// (raid_stack itself stays in the store for compat; the client no
/// longer reads or writes it — a stack meant "extra in," never
/// "skip the rest," so its contents are ignored, not converted.)
fn read_raid_skip(config_path: &Path) -> Value {
    match read_config_value(config_path, "raid_skip") {
        Some(v @ Value::Object(_)) => v,
        _ => json!({}),
    }
}

fn save_raid_skip(config_path: &Path, cfg: &Config, value: Value) -> Result<(), String> {
    save_config_value(config_path, cfg, "raid_skip", value)
}

/// raid_armed: { "<map name>": ["<quest key>", ...], ... } — the
/// v2.29 Conditional (special-entry) quests the player has armed
/// into a map's run. Conditionals default OUT of pins and BRING;
/// this store is the one surviving opt-in. Same shape and store
/// discipline as raid_skip.
fn read_raid_armed(config_path: &Path) -> Value {
    match read_config_value(config_path, "raid_armed") {
        Some(v @ Value::Object(_)) => v,
        _ => json!({}),
    }
}

fn save_raid_armed(config_path: &Path, cfg: &Config, value: Value) -> Result<(), String> {
    save_config_value(config_path, cfg, "raid_armed", value)
}

fn read_maps_extracts_default(config_path: &Path) -> bool {
    // v2.28: the Extracts layer defaults ON for fresh settings (it
    // shipped default-off through v2.27 and read as a bug — extracts
    // are core map information). A value already stored in config.json
    // still wins; only the no-value fallback changed.
    read_maps_bool_default(config_path, "maps_extracts_default", true)
}

fn save_maps_extracts_default(
    config_path: &Path,
    cfg: &Config,
    enabled: bool,
) -> Result<(), String> {
    save_maps_bool_default(config_path, cfg, "maps_extracts_default", enabled)
}

// v2.20B: the Maps layer toggles persist their own state from the Maps
// page itself (the Settings-page toggle was removed in v2.20A). The
// extracts flag above is that same store; quests gets a sibling key.
fn read_maps_quests_default(config_path: &Path) -> bool {
    read_maps_bool_default(config_path, "maps_quests_default", true)
}

fn save_maps_quests_default(
    config_path: &Path,
    cfg: &Config,
    enabled: bool,
) -> Result<(), String> {
    save_maps_bool_default(config_path, cfg, "maps_quests_default", enabled)
}

fn read_maps_transits_default(config_path: &Path) -> bool {
    read_maps_bool_default(config_path, "maps_transits_default", true)
}

fn save_maps_transits_default(
    config_path: &Path,
    cfg: &Config,
    enabled: bool,
) -> Result<(), String> {
    save_maps_bool_default(config_path, cfg, "maps_transits_default", enabled)
}

// v2.22: the Maps BRING strip collapse pref persists through the
// same settings store (summary by default). Same key-parameterized
// core as the Maps layer prefs above; the page owns the toggle,
// Settings never shows it. (The Items Watch For key added alongside
// it in v2.22 was retired in v2.23 with the section itself; a value
// already sitting in config.json is simply ignored.)
fn read_maps_bring_open(config_path: &Path) -> bool {
    read_maps_bool_default(config_path, "maps_bring_open", false)
}

fn save_maps_bring_open(config_path: &Path, cfg: &Config, enabled: bool) -> Result<(), String> {
    save_maps_bool_default(config_path, cfg, "maps_bring_open", enabled)
}

fn build_settings_json(cfg: &Config, runtime: &LogsRuntime, capture: &CaptureController) -> Value {
    json!({
        "start_with_windows": crate::tray::is_autostart_enabled(),
        "capture_enabled": capture.status().enabled,
        "maps_extracts_default": read_maps_extracts_default(&runtime.config_path),
        "maps_quests_default": read_maps_quests_default(&runtime.config_path),
        "maps_transits_default": read_maps_transits_default(&runtime.config_path),
        "maps_bring_open": read_maps_bring_open(&runtime.config_path),
        "raid_stack": read_raid_stack(&runtime.config_path),
        "maps_show_all": read_maps_show_all(&runtime.config_path),
        "raid_skip": read_raid_skip(&runtime.config_path),
        "raid_armed": read_raid_armed(&runtime.config_path),
        "port": cfg.port,
    })
}

fn format_update_probe_json(
    probe: crate::update::UpdateProbeResult,
    local_current: Option<String>,
) -> Value {
    match probe {
        crate::update::UpdateProbeResult::UpToDate { current } => {
            let message = match current.as_deref() {
                Some(cur) => format!("Already up to date ({cur})."),
                None => "Already up to date.".to_string(),
            };
            json!({
                "ok": true,
                "update_available": false,
                "current": current,
                "latest": current,
                "subject": Value::Null,
                "message": message,
            })
        }
        crate::update::UpdateProbeResult::Available {
            current,
            latest,
            subject,
        } => {
            let base = match current.as_deref() {
                Some(cur) => format!("Update available: {cur} -> {latest}"),
                None => format!("Update available: {latest}"),
            };
            let message = match subject.as_deref() {
                Some(s) => format!("{base} — {s}"),
                None => base,
            };
            json!({
                "ok": true,
                "update_available": true,
                "current": current,
                "latest": latest,
                "subject": subject,
                "message": message,
            })
        }
        crate::update::UpdateProbeResult::Skipped { reason } => json!({
            "ok": false,
            "update_available": false,
            "current": local_current,
            "latest": Value::Null,
            "subject": Value::Null,
            "error": reason,
            "message": format!("Update check unavailable: {reason}"),
        }),
    }
}

fn enrich_snapshot(mut snap: Value, capture: &CaptureController, runtime: &LogsRuntime) -> Value {
    let raids_override = snap
        .pointer("/health/raids_parsed")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let cfg = runtime.current_cfg();
    let logs_val = runtime.build_logs_info(&cfg, raids_override);
    let settings_val = build_settings_json(&cfg, runtime, capture);
    if let Value::Object(ref mut map) = snap {
        if let Ok(cap_val) = serde_json::to_value(capture.status()) {
            map.insert("capture".to_string(), cap_val);
        }
        map.insert("logs".to_string(), logs_val);
        map.insert("settings".to_string(), settings_val);
        if let Some(subject) = install_dir().and_then(|d| crate::update::read_last_update_subject(&d)) {
            map.insert("last_update".to_string(), json!(subject));
        }
    }
    snap
}

fn apply_selected_logs_dir(
    path: PathBuf,
    runtime: &LogsRuntime,
    capture: &CaptureController,
) -> (u16, Value) {
    let cur_cfg = runtime.current_cfg();
    let Some(info) = state::inspect_logs_dir(&path) else {
        return (
            400,
            json!({
                "error": "No Escape from Tarkov log_* session folders found in the selected folder.",
                "path": path.to_string_lossy(),
                "logs": runtime.build_logs_info(&cur_cfg, None),
            }),
        );
    };
    let save_res = {
        let _cfg_guard = runtime.config_lock.lock();
        state::save_logs_dir_config(&runtime.config_path, &cur_cfg, &path)
    };
    if let Err(e) = save_res {
        return (
            500,
            json!({
                "error": format!("Failed to save config.json: {}", e),
                "path": path.to_string_lossy(),
                "logs": runtime.build_logs_info(&cur_cfg, None),
            }),
        );
    }
    let updated_cfg = {
        let mut g = runtime.cfg.lock().unwrap_or_else(|e| e.into_inner());
        g.logs_dir = Some(path.clone());
        g.clone()
    };
    capture.set_logs_dir(path.clone());
    if let Err(e) = state::run_digest(&updated_cfg) {
        return (
            500,
            json!({
                "error": e,
                "path": path.to_string_lossy(),
                "logs": runtime.build_logs_info(&updated_cfg, None),
            }),
        );
    }
    let snap = enrich_snapshot(current_snapshot(&updated_cfg), capture, runtime);
    let raids = snap
        .pointer("/health/raids_parsed")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let message = match info.logs_through.as_deref() {
        Some(d) => format!("Found {} raids, logs through {}", raids, d),
        None => format!("Found {} raids", raids),
    };
    let logs = runtime.build_logs_info(&updated_cfg, Some(raids));
    (
        200,
        json!({
            "ok": true,
            "path": path.to_string_lossy(),
            "raids": raids,
            "sessions": info.sessions,
            "logs_through": info.logs_through,
            "message": message,
            "logs": logs,
            "snapshot": snap,
        }),
    )
}

fn current_snapshot(cfg: &Config) -> Value {
    let s = state::load_snapshot(&cfg.data_dir);
    let cur_build = state::current_build_version();
    if !state::snapshot_is_stale(&s, cur_build.as_deref()) {
        s
    } else {
        rebuild_snapshot_for_build(cfg, cur_build.as_deref())
    }
}

fn patch_manual(cfg: &Config, body: &Value) -> Result<Value, String> {
    let has_need_rep = body.get("need_rep").is_some();
    let has_flea_override = body.get("flea_open_override").is_some();
    let has_trader_state = body.get("trader_state").is_some();
    let has_hideout_levels = body.get("hideout_levels").is_some();
    let key_opt = body
        .get("key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if key_opt.is_none() && !has_need_rep && !has_trader_state && !has_hideout_levels && !has_flea_override {
        return Err("missing key".to_string());
    }
    if let Some(k) = key_opt {
        if k.len() > MAX_MANUAL_KEY_LEN {
            return Err("key too long".to_string());
        }
    }
    if let Some(n) = body.get("note").and_then(|v| v.as_str()) {
        if n.len() > MAX_MANUAL_NOTE_LEN {
            return Err("note too long".to_string());
        }
    }
    let need_rep_updates: Vec<(String, Option<bool>)> = match body.get("need_rep") {
        None => Vec::new(),
        Some(Value::Object(map)) => {
            let mut out = Vec::with_capacity(map.len());
            for (trader, val) in map {
                let t = trader.trim();
                if t.is_empty() || t.len() > 64 {
                    return Err("invalid trader in need_rep".to_string());
                }
                let parsed = match val {
                    Value::Bool(b) => Some(*b),
                    Value::Null => None,
                    _ => return Err("invalid need_rep value".to_string()),
                };
                out.push((t.to_string(), parsed));
            }
            out
        }
        Some(_) => return Err("invalid need_rep".to_string()),
    };
    let flea_override_update: Option<Option<bool>> = match body.get("flea_open_override") {
        None => None,
        Some(Value::Bool(b)) => Some(Some(*b)),
        Some(Value::Null) => Some(None),
        Some(_) => return Err("invalid flea_open_override".to_string()),
    };
    enum TraderStatePatch {
        Clear,
        Fields {
            ll: Option<Option<i64>>,
            rep: Option<Option<f64>>,
        },
    }
    let trader_state_updates: Vec<(String, TraderStatePatch)> = match body.get("trader_state") {
        None => Vec::new(),
        Some(Value::Object(map)) => {
            let mut out = Vec::with_capacity(map.len());
            for (trader, val) in map {
                let t = trader.trim();
                if t.is_empty() || t.len() > 64 {
                    return Err("invalid trader in trader_state".to_string());
                }
                let patch = match val {
                    Value::Null => TraderStatePatch::Clear,
                    Value::Object(fields) => {
                        let ll = match fields.get("ll") {
                            None => None,
                            Some(Value::Null) => Some(None),
                            Some(v) => match v.as_i64() {
                                Some(n) if (0..=10).contains(&n) => Some(Some(n)),
                                _ => return Err("invalid ll in trader_state".to_string()),
                            },
                        };
                        let rep = match fields.get("rep") {
                            None => None,
                            Some(Value::Null) => Some(None),
                            Some(v) => match v.as_f64() {
                                Some(x) if x.is_finite() && (-100.0..=100.0).contains(&x) => Some(Some(x)),
                                _ => return Err("invalid rep in trader_state".to_string()),
                            },
                        };
                        TraderStatePatch::Fields { ll, rep }
                    }
                    _ => return Err("invalid trader_state value".to_string()),
                };
                out.push((t.to_string(), patch));
            }
            out
        }
        Some(_) => return Err("invalid trader_state".to_string()),
    };
    let hideout_level_updates: Vec<(String, Option<i64>)> = match body.get("hideout_levels") {
        None => Vec::new(),
        Some(Value::Object(map)) => {
            let mut out = Vec::with_capacity(map.len());
            for (station, val) in map {
                let s = station.trim();
                if s.is_empty() || s.chars().count() > 64 {
                    return Err("invalid station in hideout_levels".to_string());
                }
                let parsed = match val {
                    Value::Null => None,
                    v => match v.as_i64() {
                        Some(n) if (0..=10).contains(&n) => Some(n),
                        _ => return Err("invalid level in hideout_levels".to_string()),
                    },
                };
                out.push((s.to_string(), parsed));
            }
            out
        }
        Some(_) => return Err("invalid hideout_levels".to_string()),
    };
    let tstate_update: Option<Option<String>> = match body.get("tstate") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Some(None)
            } else if state::is_valid_tstate(trimmed) {
                Some(Some(trimmed.to_string()))
            } else {
                return Err("invalid tstate".to_string());
            }
        }
        Some(_) => return Err("invalid tstate".to_string()),
    };
    let (mut manual, warn) = state::load_manual_with_warning(&cfg.data_dir);
    if let Some(w) = warn {
        eprintln!("warn: {}", w);
    }
    if let Some(v) = flea_override_update {
        manual.flea_open_override = v;
    }
    for (trader, val) in need_rep_updates {
        // Normalize case against existing key if present.
        if let Some(existing_key) = manual
            .need_rep
            .keys()
            .find(|k| k.eq_ignore_ascii_case(&trader))
            .cloned()
        {
            manual.need_rep.remove(&existing_key);
        }
        if let Some(b) = val {
            manual.need_rep.insert(trader, b);
        }
    }
    for (trader, patch) in trader_state_updates {
        let existing_key = manual
            .trader_state
            .keys()
            .find(|k| k.eq_ignore_ascii_case(&trader))
            .cloned();
        let mut entry = existing_key
            .as_deref()
            .and_then(|k| manual.trader_state.remove(k))
            .unwrap_or_default();
        match patch {
            TraderStatePatch::Clear => {}
            TraderStatePatch::Fields { ll, rep } => {
                if let Some(new_ll) = ll {
                    entry.ll = new_ll;
                }
                if let Some(new_rep) = rep {
                    entry.rep = new_rep;
                }
                if entry.ll.is_some() || entry.rep.is_some() {
                    manual.trader_state.insert(trader, entry);
                }
            }
        }
    }
    if !hideout_level_updates.is_empty() {
        let now = timeutil::iso(timeutil::now());
        let meta = Meta::load(&cfg.data_dir);
        for (station, val) in hideout_level_updates {
            let existing_key = manual
                .hideout_levels
                .keys()
                .find(|k| k.eq_ignore_ascii_case(&station))
                .cloned();
            if let Some(k) = &existing_key {
                manual.hideout_levels.remove(k);
            }
            if let Some(level) = val {
                let canon_key = meta
                    .find_hideout_station(&station)
                    .map(|s| s.name.clone())
                    .or(existing_key)
                    .unwrap_or(station);
                manual.hideout_levels.insert(
                    canon_key,
                    state::HideoutStationState {
                        level,
                        captured_utc: Some(now.clone()),
                        source: Some("manual".to_string()),
                    },
                );
            }
        }
    }
    if let Some(key) = key_opt {
        let key = key.to_string();
        let now = timeutil::iso(timeutil::now());
        let e = manual.quests.entry(key.clone()).or_default();
        if let Some(d) = body.get("delta").and_then(|v| v.as_i64()) {
            let cur = e.pct.unwrap_or(0);
            e.pct = Some((cur + d).clamp(0, 100));
            e.state = Some(if e.pct == Some(100) { "completed" } else { "active" }.to_string());
        }
        if let Some(p) = body.get("pct").and_then(|v| v.as_i64()) {
            e.pct = Some(p.clamp(0, 100));
            e.state = Some(if e.pct == Some(100) { "completed" } else { "active" }.to_string());
        }
        if let Some(done) = body.get("done").and_then(|v| v.as_bool()) {
            e.pct = Some(if done { 100 } else { 0 });
            e.state = Some(if done { "completed" } else { "active" }.to_string());
        }
        if let Some(ts) = tstate_update {
            e.tstate = ts;
        }
        if let Some(n) = body.get("note").and_then(|v| v.as_str()) {
            e.note = Some(n.to_string());
        }
        e.updated_utc = Some(now);
        e.source = Some("ui".to_string());
    }
    state::save_manual(&cfg.data_dir, &manual).map_err(|e| e.to_string())?;
    Ok(rebuild_snapshot(cfg))
}

fn parse_quest_id_and_name(body: &Value) -> Result<(&str, &str), String> {
    let quest_id = body
        .get("quest_id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| crate::parser::is_24hex(s))
        .ok_or_else(|| "invalid or missing quest_id".to_string())?;
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing name".to_string())?;
    if name.chars().count() > 128 {
        return Err("name too long".to_string());
    }
    Ok((quest_id, name))
}

fn handle_confirm_quest_mapping(cfg: &Config, body: &Value) -> Result<Value, String> {
    let (quest_id, name) = parse_quest_id_and_name(body)?;
    let trader = match body.get("trader") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else if t.chars().count() > 64 {
                return Err("trader too long".to_string());
            } else {
                Some(t)
            }
        }
        Some(_) => return Err("invalid trader".to_string()),
    };
    let raw_ocr = match body.get("raw_ocr") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let r = s.trim();
            if r.is_empty() {
                None
            } else if r.chars().count() > 512 {
                return Err("raw_ocr too long".to_string());
            } else {
                Some(r)
            }
        }
        Some(_) => return Err("invalid raw_ocr".to_string()),
    };
    let now = timeutil::iso(timeutil::now());
    crate::meta::confirm_quest_mapping(&cfg.data_dir, quest_id, name, trader, raw_ocr, &now)
        .map_err(|e| e.to_string())?;
    Ok(rebuild_snapshot(cfg))
}

fn handle_reject_quest_mapping(cfg: &Config, body: &Value) -> Result<Value, String> {
    let (quest_id, name) = parse_quest_id_and_name(body)?;
    let now = timeutil::iso(timeutil::now());
    crate::meta::reject_quest_mapping(&cfg.data_dir, quest_id, name, &now)
        .map_err(|e| e.to_string())?;
    Ok(rebuild_snapshot(cfg))
}

fn read_json_body(req: &mut tiny_http::Request) -> Result<Value, (u16, String)> {
    let mut body = Vec::new();
    req.as_reader()
        .take((MAX_MANUAL_BODY_BYTES + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|e| (400, e.to_string()))?;
    if body.len() > MAX_MANUAL_BODY_BYTES {
        return Err((413, "body too large".to_string()));
    }
    serde_json::from_slice::<Value>(&body).map_err(|e| (400, e.to_string()))
}

fn query_param(raw_url: &str, key: &str) -> Option<String> {
    let qs = raw_url.split_once('?')?.1;
    for pair in qs.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(url_decode(v));
        }
    }
    None
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn is_safe_quest_art_filename(name: &str) -> Option<&'static str> {
    if name.is_empty() || name.len() > 128 || name.contains("..") {
        return None;
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".webp") {
        Some("image/webp")
    } else if lower.ends_with(".png") {
        Some("image/png")
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        Some("image/jpeg")
    } else if lower.ends_with(".gif") {
        Some("image/gif")
    } else {
        None
    }
}

fn load_quest_art_manifest(data_dir: &Path) -> Value {
    let manifest_path = data_dir.join("quest_art.json");
    let raw = match std::fs::read(&manifest_path) {
        Ok(b) => b,
        Err(_) => return json!({ "version": 1, "images": {} }),
    };
    let parsed: Value = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(_) => return json!({ "version": 1, "images": {} }),
    };
    let version = parsed.get("version").and_then(|v| v.as_u64()).unwrap_or(1);
    let mut clean_images = Map::new();
    if let Some(images) = parsed.get("images").and_then(|v| v.as_object()) {
        for (qid, entry) in images {
            let file_opt = entry
                .as_str()
                .or_else(|| entry.get("file").and_then(|f| f.as_str()));
            let Some(rel) = file_opt else {
                continue;
            };
            let Some(fname) = rel.strip_prefix("quest-art/") else {
                continue;
            };
            if is_safe_quest_art_filename(fname).is_none() {
                continue;
            }
            if entry.is_object() {
                clean_images.insert(qid.clone(), entry.clone());
            } else {
                clean_images.insert(qid.clone(), json!({ "file": rel }));
            }
        }
    }
    json!({
        "version": version,
        "images": clean_images,
    })
}

fn read_quest_art_file(data_dir: &Path, filename: &str) -> Option<(&'static str, Vec<u8>)> {
    let ct = is_safe_quest_art_filename(filename)?;
    let art_dir = data_dir.join("quest-art").canonicalize().ok()?;
    let candidate = art_dir.join(filename).canonicalize().ok()?;
    if !candidate.starts_with(&art_dir) || !candidate.is_file() {
        return None;
    }
    let bytes = std::fs::read(candidate).ok()?;
    Some((ct, bytes))
}

type MetaMtimeStamp = (
    Option<std::time::SystemTime>,
    Option<std::time::SystemTime>,
    Option<std::time::SystemTime>,
);

struct CachedMeta {
    stamp: Option<MetaMtimeStamp>,
    meta: Arc<Meta>,
}

impl CachedMeta {
    fn new(data_dir: &Path) -> Self {
        let stamp = Self::mtime_stamp(data_dir);
        let meta = Arc::new(Meta::load(data_dir));
        Self {
            stamp: Some(stamp),
            meta,
        }
    }

    fn mtime_stamp(data_dir: &Path) -> MetaMtimeStamp {
        let mt = |name: &str| {
            std::fs::metadata(data_dir.join(name))
                .and_then(|m| m.modified())
                .ok()
        };
        (
            mt("tarkov-meta.json"),
            mt("season_overrides.json"),
            mt("user_overrides.json"),
        )
    }

    fn get(&mut self, data_dir: &Path) -> Arc<Meta> {
        let cur = Self::mtime_stamp(data_dir);
        if self.stamp.as_ref() != Some(&cur) {
            self.meta = Arc::new(Meta::load(data_dir));
            self.stamp = Some(cur);
        }
        Arc::clone(&self.meta)
    }
}

fn build_quest_index(meta: &Meta) -> Value {
    let mut items: Vec<(String, String, Value)> = meta
        .all_quests()
        .map(|(qid, qm)| {
            let primary_map = qm
                .map
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| qm.maps.first().cloned());
            let key = crate::state::slugify(&qm.name);
            let entry = json!({
                "id": qid,
                "key": key,
                "name": qm.name,
                "trader": qm.trader,
                "map": primary_map,
                "maps": qm.maps,
                "wiki": qm.wiki,
                "kappa_required": qm.kappa_required,
                "lightkeeper_required": qm.lightkeeper_required,
            });
            (qm.name.to_ascii_lowercase(), qid.clone(), entry)
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let quests: Vec<Value> = items.into_iter().map(|(_, _, v)| v).collect();
    json!({
        "quests": quests,
    })
}

fn build_quest_detail(meta: &Meta, data_dir: &Path, id_opt: Option<&str>, key_opt: Option<&str>) -> Option<Value> {
    let id_clean = id_opt.map(str::trim).filter(|s| !s.is_empty());
    let key_clean = key_opt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(id_clean)?;
    let qm = meta.resolve_quest(id_clean, key_clean)?;
    let resolved_id = id_clean
        .filter(|i| meta.quest(i).is_some())
        .map(str::to_string)
        .or_else(|| meta.id_for_slug(key_clean));

    let resolve_link = |raw: &str| -> Value {
        let trimmed = raw.trim();
        if let Some(target) = meta.quest(trimmed) {
            return json!({ "id": trimmed, "name": target.name });
        }
        let slug = crate::state::slugify(trimmed);
        if let Some(tid) = meta.id_for_slug(&slug) {
            if let Some(target) = meta.quest(&tid) {
                return json!({ "id": tid, "name": target.name });
            }
        }
        if let Some(target) = meta.quest_by_slug(&slug) {
            return json!({ "id": Value::Null, "name": target.name });
        }
        json!({ "id": Value::Null, "name": trimmed })
    };

    let mut seen_prev = std::collections::HashSet::new();
    let mut prev: Vec<Value> = Vec::new();
    for req_id in &qm.requires {
        let v = resolve_link(req_id);
        let dedup = v
            .get("id")
            .and_then(|x| x.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase());
        if !dedup.is_empty() && seen_prev.insert(dedup) {
            prev.push(v);
        }
    }

    let mut seen_next = std::collections::HashSet::new();
    let mut next: Vec<Value> = Vec::new();
    let my_slug = crate::state::slugify(&qm.name);
    let matches_me = |r: &str| -> bool {
        if let Some(rid) = resolved_id.as_deref() {
            if r == rid {
                return true;
            }
        }
        !my_slug.is_empty() && crate::state::slugify(r) == my_slug
    };
    let mut next_cands: Vec<(String, String)> = Vec::new();
    for (other_id, other) in meta.all_quests() {
        if resolved_id.as_deref() == Some(other_id.as_str()) {
            continue;
        }
        if other.requires.iter().any(|r| matches_me(r)) {
            next_cands.push((other_id.clone(), other.name.clone()));
        }
    }
    next_cands.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    for (nid, nname) in next_cands {
        if seen_next.insert(nid.clone()) {
            next.push(json!({ "id": nid, "name": nname }));
        }
    }
    if let Some(next_field) = qm.next.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let v = resolve_link(next_field);
        let nid = v.get("id").and_then(|x| x.as_str());
        let nname = v.get("name").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
        let key_d = nid.map(str::to_string).unwrap_or(nname);
        if !key_d.is_empty() && seen_next.insert(key_d) {
            next.push(v);
        }
    }

    let item_rewards: Vec<Value> = qm
        .item_rewards
        .iter()
        .map(|ir| {
            let icon = meta
                .item_icon(&ir.item)
                .or_else(|| meta.item_icon_by_name(&ir.name));
            json!({
                "item": ir.item,
                "name": ir.name,
                "count": ir.count,
                "icon": icon,
            })
        })
        .collect();
    let offer_unlocks: Vec<Value> = qm
        .offer_unlocks
        .iter()
        .map(|ou| {
            let icon = meta
                .item_icon(&ou.item)
                .or_else(|| meta.item_icon_by_name(&ou.name));
            json!({
                "item": ou.item,
                "name": ou.name,
                "trader": ou.trader,
                "level": ou.level,
                "icon": icon,
            })
        })
        .collect();
    let craft_unlocks: Vec<Value> = qm
        .craft_unlocks
        .iter()
        .map(|cu| {
            let icon = meta
                .item_icon(&cu.item)
                .or_else(|| meta.item_icon_by_name(&cu.name));
            json!({
                "item": cu.item,
                "name": cu.name,
                "station": cu.station,
                "level": cu.level,
                "icon": icon,
            })
        })
        .collect();

    let art_file = resolved_id.as_deref().and_then(|rid| {
        let manifest = load_quest_art_manifest(data_dir);
        manifest
            .pointer(&format!("/images/{rid}/file"))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    });

    let primary_map = qm
        .map
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| qm.maps.first().cloned());

    Some(json!({
        "id": resolved_id,
        "name": qm.name,
        "trader": qm.trader,
        "map": primary_map,
        "maps": qm.maps,
        "wiki": qm.wiki,
        "min_level": qm.min_level,
        "kappa_required": qm.kappa_required,
        "lightkeeper_required": qm.lightkeeper_required,
        "note": qm.note,
        "experience": qm.experience,
        "rep_rewards": qm.rep_rewards,
        "item_rewards": item_rewards,
        "offer_unlocks": offer_unlocks,
        "craft_unlocks": craft_unlocks,
        "prev": prev,
        "next": next,
        "objectives": qm.objectives,
        "obj_struct": qm.obj_struct,
        "art": art_file,
    }))
}

fn parse_loot_groups_param(raw_url: &str) -> Vec<String> {
    let Some(qs) = raw_url.split_once('?').map(|(_, q)| q) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for pair in qs.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k != "group" {
            continue;
        }
        let decoded = v.replace("%2C", ",").replace("%2c", ",");
        for part in decoded.split(',') {
            let trimmed = part.trim();
            if state::LOOT_GROUPS.contains(&trimmed) && !out.iter().any(|x| x == trimmed) {
                out.push(trimmed.to_string());
            }
        }
    }
    out.sort();
    out
}

pub fn serve(cfg: Config) -> Result<(), String> {
    let config_path = install_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("config.json");
    serve_with_config(cfg, config_path)
}

pub fn serve_with_config(cfg: Config, config_path: PathBuf) -> Result<(), String> {
    let addr = format!("127.0.0.1:{}", cfg.port);
    let server = Server::http(&addr).map_err(|e| format!("bind {} failed: {}", addr, e))?;
    let server = Arc::new(server);
    let runtime = Arc::new(LogsRuntime::new(cfg.clone(), config_path));
    let resolved_logs_path = runtime.resolve_logs(&cfg).map(|(p, _, _)| p);
    let cur_build = state::current_build_version();
    if ensure_fresh_snapshot_for_build(&cfg, resolved_logs_path.as_deref(), cur_build.as_deref()) {
        println!(
            "eft-hq rebuilt stale snapshot for build {}",
            cur_build.as_deref().unwrap_or("unknown")
        );
    }
    let mut cap_cfg = cfg.clone();
    if let Some(resolved_path) = resolved_logs_path {
        cap_cfg.logs_dir = Some(resolved_path);
    }
    let capture = Arc::new(CaptureController::new(cap_cfg));
    let mut meta_cache = CachedMeta::new(&cfg.data_dir);
    println!(
        "eft-hq serving on http://{} (data: {})",
        addr,
        cfg.data_dir.display()
    );
    for mut req in server.incoming_requests() {
        let method = req.method().clone();
        let raw_url = req.url().to_string();
        let url = raw_url.split('?').next().unwrap_or("/").to_string();
        if method == Method::Post && url == "/api/shutdown" {
            let _ = req.respond(json_response(200, &json!({ "ok": true })));
            break;
        }
        let cfg = runtime.current_cfg();
        let resp = match (method, url.as_str()) {
            (Method::Get, "/") | (Method::Get, "/index.html") => {
                text_response(200, "text/html; charset=utf-8", INDEX)
            }
            (Method::Get, "/style.css") => text_response(200, "text/css; charset=utf-8", CSS),
            (Method::Get, "/app.js") => text_response(200, "text/javascript; charset=utf-8", JS),
            (Method::Get, "/api/snapshot") => {
                json_response(200, &enrich_snapshot(current_snapshot(&cfg), &capture, &runtime))
            }
            (Method::Get, "/api/loot") => {
                let limit = query_param(&raw_url, "limit")
                    .and_then(|s| s.parse::<usize>().ok())
                    // v2.23: the cap is generous because the Items
                    // need filters ask for the full priced list — a
                    // needed item must never be trimmed by the price
                    // ranking. The rankings are computed in full
                    // either way; the cap only trims the response,
                    // and the dataset itself bounds the row count.
                    .map(|n| n.clamp(1, 10_000))
                    .unwrap_or(100);
                let snap = current_snapshot(&cfg);
                let events = state::load_events(&cfg.data_dir);
                let meta = Meta::load(&cfg.data_dir);
                let player_level = snap
                    .pointer("/level/value")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let flea_override = state::load_manual(&cfg.data_dir).flea_open_override;
                let group_owned = parse_loot_groups_param(&raw_url);
                let group_refs: Vec<&str> = group_owned.iter().map(String::as_str).collect();
                json_response(200, &state::compute_loot_rankings(&meta, &events, player_level, limit, flea_override, &group_refs))
            }
            (Method::Get, "/api/item-check") => {
                let q = query_param(&raw_url, "id")
                    .or_else(|| query_param(&raw_url, "q"))
                    .unwrap_or_default();
                let snap = current_snapshot(&cfg);
                match state::compute_item_check(&snap, &q) {
                    Some(v) => json_response(200, &v),
                    None => json_response(404, &json!({ "error": "item not found" })),
                }
            }
            (Method::Get, "/api/logs") => {
                json_response(200, &runtime.build_logs_info(&cfg, None))
            }
            (Method::Post, "/api/logs/pick") => match crate::tray::pick_logs_folder_native() {
                Ok(None) => json_response(
                    200,
                    &json!({
                        "cancelled": true,
                        "logs": runtime.build_logs_info(&cfg, None),
                    }),
                ),
                Err(e) => json_response(
                    501,
                    &json!({
                        "supported": false,
                        "error": e,
                        "logs": runtime.build_logs_info(&cfg, None),
                    }),
                ),
                Ok(Some(path)) => {
                    let (status, payload) = apply_selected_logs_dir(path, &runtime, &capture);
                    json_response(status, &payload)
                }
            },
            (Method::Post, "/api/logs") | (Method::Patch, "/api/logs") => {
                match read_json_body(&mut req) {
                    Err((status, msg)) => json_response(status, &json!({ "error": msg })),
                    Ok(body) => {
                        let path_opt = body
                            .get("path")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty());
                        match path_opt {
                            None => json_response(
                                400,
                                &json!({
                                    "error": "missing path",
                                    "logs": runtime.build_logs_info(&cfg, None),
                                }),
                            ),
                            Some(p) => {
                                let (status, payload) = apply_selected_logs_dir(
                                    PathBuf::from(p),
                                    &runtime,
                                    &capture,
                                );
                                json_response(status, &payload)
                            }
                        }
                    }
                }
            }
            (Method::Get, "/api/maps") => {
                let maps = MapsMeta::load(&cfg.data_dir);
                json_response(200, &maps.list_maps(&current_snapshot(&cfg)))
            }
            (Method::Get, "/api/map") => {
                let map_id = query_param(&raw_url, "id").unwrap_or_else(|| "woods".to_string());
                let maps = MapsMeta::load(&cfg.data_dir);
                match maps.build_map_view(&map_id, &current_snapshot(&cfg)) {
                    Some(v) => json_response(200, &v),
                    None => json_response(404, &json!({ "error": "unknown map" })),
                }
            }
            (Method::Get, p) if p.starts_with("/api/maps/") => {
                let map_id = p.trim_start_matches("/api/maps/");
                let maps = MapsMeta::load(&cfg.data_dir);
                match maps.build_map_view(map_id, &current_snapshot(&cfg)) {
                    Some(v) => json_response(200, &v),
                    None => json_response(404, &json!({ "error": "unknown map" })),
                }
            }
            (Method::Get, "/api/settings") => {
                json_response(200, &build_settings_json(&cfg, &runtime, &capture))
            }
            (Method::Patch, "/api/settings") => match read_json_body(&mut req) {
                Err((status, msg)) => json_response(status, &json!({ "error": msg })),
                Ok(body) => {
                    let Some(obj) = body.as_object() else {
                        let _ = req.respond(json_response(
                            400,
                            &json!({ "error": "settings body must be a JSON object" }),
                        ));
                        continue;
                    };
                    let autostart_opt = match obj.get("start_with_windows") {
                        None => None,
                        Some(Value::Bool(b)) => Some(*b),
                        Some(_) => {
                            let _ = req.respond(json_response(
                                400,
                                &json!({ "error": "start_with_windows must be a boolean" }),
                            ));
                            continue;
                        }
                    };
                    let extracts_opt = match obj.get("maps_extracts_default") {
                        None => None,
                        Some(Value::Bool(b)) => Some(*b),
                        Some(_) => {
                            let _ = req.respond(json_response(
                                400,
                                &json!({ "error": "maps_extracts_default must be a boolean" }),
                            ));
                            continue;
                        }
                    };
                    let quests_opt = match obj.get("maps_quests_default") {
                        None => None,
                        Some(Value::Bool(b)) => Some(*b),
                        Some(_) => {
                            let _ = req.respond(json_response(
                                400,
                                &json!({ "error": "maps_quests_default must be a boolean" }),
                            ));
                            continue;
                        }
                    };
                    let transits_opt = match obj.get("maps_transits_default") {
                        None => None,
                        Some(Value::Bool(b)) => Some(*b),
                        Some(_) => {
                            let _ = req.respond(json_response(
                                400,
                                &json!({ "error": "maps_transits_default must be a boolean" }),
                            ));
                            continue;
                        }
                    };
                    let bring_open_opt = match obj.get("maps_bring_open") {
                        None => None,
                        Some(Value::Bool(b)) => Some(*b),
                        Some(_) => {
                            let _ = req.respond(json_response(
                                400,
                                &json!({ "error": "maps_bring_open must be a boolean" }),
                            ));
                            continue;
                        }
                    };
                    // v2.25B: raid_stack must be an object mapping map
                    // names to arrays of quest-key strings.
                    let raid_stack_opt = match obj.get("raid_stack") {
                        None => None,
                        Some(v @ Value::Object(m)) => {
                            let valid = m.values().all(|arr| {
                                arr.as_array()
                                    .map(|a| a.iter().all(|x| x.is_string()))
                                    .unwrap_or(false)
                            });
                            if valid {
                                Some(v.clone())
                            } else {
                                let _ = req.respond(json_response(
                                    400,
                                    &json!({ "error": "raid_stack must map map names to arrays of quest keys" }),
                                ));
                                continue;
                            }
                        }
                        Some(_) => {
                            let _ = req.respond(json_response(
                                400,
                                &json!({ "error": "raid_stack must be an object" }),
                            ));
                            continue;
                        }
                    };
                    // v2.29: raid_skip must be an object mapping map
                    // names to arrays of quest-key strings (the Sweep's
                    // per-map opt-out set; clone of raid_stack's rule).
                    let raid_skip_opt = match obj.get("raid_skip") {
                        None => None,
                        Some(v @ Value::Object(m)) => {
                            let valid = m.values().all(|arr| {
                                arr.as_array()
                                    .map(|a| a.iter().all(|x| x.is_string()))
                                    .unwrap_or(false)
                            });
                            if valid {
                                Some(v.clone())
                            } else {
                                let _ = req.respond(json_response(
                                    400,
                                    &json!({ "error": "raid_skip must map map names to arrays of quest keys" }),
                                ));
                                continue;
                            }
                        }
                        Some(_) => {
                            let _ = req.respond(json_response(
                                400,
                                &json!({ "error": "raid_skip must be an object" }),
                            ));
                            continue;
                        }
                    };
                    // v2.29: raid_armed must be an object mapping map
                    // names to arrays of quest-key strings (the armed
                    // Conditional quests per map; same rule as raid_skip).
                    let raid_armed_opt = match obj.get("raid_armed") {
                        None => None,
                        Some(v @ Value::Object(m)) => {
                            let valid = m.values().all(|arr| {
                                arr.as_array()
                                    .map(|a| a.iter().all(|x| x.is_string()))
                                    .unwrap_or(false)
                            });
                            if valid {
                                Some(v.clone())
                            } else {
                                let _ = req.respond(json_response(
                                    400,
                                    &json!({ "error": "raid_armed must map map names to arrays of quest keys" }),
                                ));
                                continue;
                            }
                        }
                        Some(_) => {
                            let _ = req.respond(json_response(
                                400,
                                &json!({ "error": "raid_armed must be an object" }),
                            ));
                            continue;
                        }
                    };
                    // v2.26: maps_show_all must be an object mapping map
                    // names to booleans (the Maps per-map scope choice).
                    let maps_show_all_opt = match obj.get("maps_show_all") {
                        None => None,
                        Some(v @ Value::Object(m)) => {
                            if m.values().all(|x| x.is_boolean()) {
                                Some(v.clone())
                            } else {
                                let _ = req.respond(json_response(
                                    400,
                                    &json!({ "error": "maps_show_all must map map names to booleans" }),
                                ));
                                continue;
                            }
                        }
                        Some(_) => {
                            let _ = req.respond(json_response(
                                400,
                                &json!({ "error": "maps_show_all must be an object" }),
                            ));
                            continue;
                        }
                    };
                    if let Some(enabled) = autostart_opt {
                        if let Err(e) = crate::tray::set_autostart_enabled(enabled) {
                            let status = if cfg!(windows) { 500 } else { 501 };
                            let _ = req.respond(json_response(status, &json!({ "error": e })));
                            continue;
                        }
                    }
                    if let Some(enabled) = extracts_opt {
                        let save_res = {
                            let _cfg_guard = runtime.config_lock.lock();
                            save_maps_extracts_default(&runtime.config_path, &cfg, enabled)
                        };
                        if let Err(e) = save_res {
                            let _ = req.respond(json_response(
                                500,
                                &json!({ "error": format!("Failed to save config.json: {}", e) }),
                            ));
                            continue;
                        }
                    }
                    if let Some(enabled) = quests_opt {
                        let save_res = {
                            let _cfg_guard = runtime.config_lock.lock();
                            save_maps_quests_default(&runtime.config_path, &cfg, enabled)
                        };
                        if let Err(e) = save_res {
                            let _ = req.respond(json_response(
                                500,
                                &json!({ "error": format!("Failed to save config.json: {}", e) }),
                            ));
                            continue;
                        }
                    }
                    if let Some(enabled) = transits_opt {
                        let save_res = {
                            let _cfg_guard = runtime.config_lock.lock();
                            save_maps_transits_default(&runtime.config_path, &cfg, enabled)
                        };
                        if let Err(e) = save_res {
                            let _ = req.respond(json_response(
                                500,
                                &json!({ "error": format!("Failed to save config.json: {}", e) }),
                            ));
                            continue;
                        }
                    }
                    if let Some(enabled) = bring_open_opt {
                        let save_res = {
                            let _cfg_guard = runtime.config_lock.lock();
                            save_maps_bring_open(&runtime.config_path, &cfg, enabled)
                        };
                        if let Err(e) = save_res {
                            let _ = req.respond(json_response(
                                500,
                                &json!({ "error": format!("Failed to save config.json: {}", e) }),
                            ));
                            continue;
                        }
                    }
                    if let Some(stack) = raid_stack_opt {
                        let save_res = {
                            let _cfg_guard = runtime.config_lock.lock();
                            save_raid_stack(&runtime.config_path, &cfg, stack)
                        };
                        if let Err(e) = save_res {
                            let _ = req.respond(json_response(
                                500,
                                &json!({ "error": format!("Failed to save config.json: {}", e) }),
                            ));
                            continue;
                        }
                    }
                    if let Some(skip) = raid_skip_opt {
                        let save_res = {
                            let _cfg_guard = runtime.config_lock.lock();
                            save_raid_skip(&runtime.config_path, &cfg, skip)
                        };
                        if let Err(e) = save_res {
                            let _ = req.respond(json_response(
                                500,
                                &json!({ "error": format!("Failed to save config.json: {}", e) }),
                            ));
                            continue;
                        }
                    }
                    if let Some(armed) = raid_armed_opt {
                        let save_res = {
                            let _cfg_guard = runtime.config_lock.lock();
                            save_raid_armed(&runtime.config_path, &cfg, armed)
                        };
                        if let Err(e) = save_res {
                            let _ = req.respond(json_response(
                                500,
                                &json!({ "error": format!("Failed to save config.json: {}", e) }),
                            ));
                            continue;
                        }
                    }
                    if let Some(show_all) = maps_show_all_opt {
                        let save_res = {
                            let _cfg_guard = runtime.config_lock.lock();
                            save_maps_show_all(&runtime.config_path, &cfg, show_all)
                        };
                        if let Err(e) = save_res {
                            let _ = req.respond(json_response(
                                500,
                                &json!({ "error": format!("Failed to save config.json: {}", e) }),
                            ));
                            continue;
                        }
                    }
                    json_response(200, &build_settings_json(&cfg, &runtime, &capture))
                }
            },
            (Method::Post, "/api/update/check") => {
                let app_dir = install_dir().unwrap_or_else(|| PathBuf::from("."));
                let local_current = crate::update::read_local_version_short(&app_dir);
                let probe = crate::update::check_for_update(&app_dir);
                json_response(200, &format_update_probe_json(probe, local_current))
            }
            (Method::Post, "/api/update/apply") => {
                // The serve child cannot apply an update itself (the tray
                // owns stop/swap/relaunch), so an available update is
                // handed to the tray via a signal file it watches for.
                let app_dir = install_dir().unwrap_or_else(|| PathBuf::from("."));
                let local_current = crate::update::read_local_version_short(&app_dir);
                let probe = crate::update::check_for_update(&app_dir);
                let available =
                    matches!(probe, crate::update::UpdateProbeResult::Available { .. });
                if available {
                    match crate::update::request_update_via_tray(&app_dir) {
                        Ok(()) => {
                            let mut body = format_update_probe_json(probe, local_current);
                            body["requested"] = json!(true);
                            json_response(200, &body)
                        }
                        Err(e) => json_response(
                            500,
                            &json!({ "error": format!("Failed to request update: {e}") }),
                        ),
                    }
                } else {
                    let mut body = format_update_probe_json(probe, local_current);
                    body["requested"] = json!(false);
                    json_response(200, &body)
                }
            }
            (Method::Get, "/api/capture") => match serde_json::to_value(capture.status()) {
                Ok(v) => json_response(200, &v),
                Err(e) => json_response(500, &json!({ "error": e.to_string() })),
            },
            (Method::Patch, "/api/capture") => match read_json_body(&mut req) {
                Err((status, msg)) => json_response(status, &json!({ "error": msg })),
                Ok(v) => match v
                    .get("enabled")
                    .and_then(|x| x.as_bool())
                    .ok_or_else(|| "missing boolean 'enabled'".to_string())
                    .and_then(|enabled| capture.set_enabled(enabled))
                    .and_then(|st| serde_json::to_value(st).map_err(|e| e.to_string()))
                {
                    Ok(v) => json_response(200, &v),
                    Err(e) => json_response(400, &json!({ "error": e })),
                },
            },
            (Method::Post, "/api/refresh") => match runtime.resolve_logs(&cfg) {
                None => json_response(
                    400,
                    &json!({
                        "error": "No Tarkov logs folder found. Choose your Logs folder to load raid history.",
                        "logs": runtime.build_logs_info(&cfg, None),
                    }),
                ),
                Some((resolved_path, _source, _info)) => {
                    let mut digest_cfg = cfg.clone();
                    digest_cfg.logs_dir = Some(resolved_path);
                    match state::run_digest(&digest_cfg) {
                        Ok(_) => json_response(
                            200,
                            &enrich_snapshot(current_snapshot(&cfg), &capture, &runtime),
                        ),
                        Err(e) => json_response(
                            500,
                            &json!({
                                "error": e,
                                "logs": runtime.build_logs_info(&cfg, None),
                            }),
                        ),
                    }
                }
            },
            (Method::Patch, "/api/manual") => match read_json_body(&mut req) {
                Err((status, msg)) => json_response(status, &json!({ "error": msg })),
                Ok(b) => match patch_manual(&cfg, &b) {
                    Ok(snap) => json_response(200, &enrich_snapshot(snap, &capture, &runtime)),
                    Err(e) => json_response(400, &json!({ "error": e })),
                },
            },
            (Method::Post, "/api/quest-mapping/confirm") => match read_json_body(&mut req) {
                Err((status, msg)) => json_response(status, &json!({ "error": msg })),
                Ok(body) => match handle_confirm_quest_mapping(&cfg, &body) {
                    Ok(snap) => json_response(200, &enrich_snapshot(snap, &capture, &runtime)),
                    Err(e) => json_response(400, &json!({ "error": e })),
                },
            },
            (Method::Post, "/api/quest-mapping/reject") => match read_json_body(&mut req) {
                Err((status, msg)) => json_response(status, &json!({ "error": msg })),
                Ok(body) => match handle_reject_quest_mapping(&cfg, &body) {
                    Ok(snap) => json_response(200, &enrich_snapshot(snap, &capture, &runtime)),
                    Err(e) => json_response(400, &json!({ "error": e })),
                },
            },
            (Method::Get, "/api/quest-art") => {
                json_response(200, &load_quest_art_manifest(&cfg.data_dir))
            }
            (Method::Get, "/api/quest-index") => {
                let meta = meta_cache.get(&cfg.data_dir);
                json_response(200, &build_quest_index(&meta))
            }
            (Method::Get, "/api/quest-detail") => {
                let id_opt = query_param(&raw_url, "id");
                let key_opt = query_param(&raw_url, "key");
                let meta = meta_cache.get(&cfg.data_dir);
                match build_quest_detail(&meta, &cfg.data_dir, id_opt.as_deref(), key_opt.as_deref()) {
                    Some(v) => json_response(200, &v),
                    None => json_response(404, &json!({ "error": "quest not found" })),
                }
            }
            (Method::Get, p) if p.starts_with("/data/quest-art/") => {
                let fname = p.trim_start_matches("/data/quest-art/");
                match read_quest_art_file(&cfg.data_dir, fname) {
                    Some((ct, bytes)) => binary_response(200, ct, &bytes),
                    None => json_response(404, &json!({ "error": "not found" })),
                }
            }
            (Method::Get, "/favicon.ico") => text_response(404, "text/plain", ""),
            (Method::Get, p) if p.starts_with("/assets/") => match embedded_asset(p) {
                Some((ct, bytes)) => binary_response(200, ct, bytes),
                None => json_response(404, &json!({ "error": "not found" })),
            },
            _ => json_response(404, &json!({ "error": "not found" })),
        };
        let _ = req.respond(resp);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::UpdateProbeResult;

    fn temp_config_path(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir()
            .join(format!("eft-hq-srv-{tag}-{}-{nanos}", std::process::id()))
            .join("config.json")
    }

    #[test]
    fn maps_extracts_default_persists_and_preserves_config_fields() {
        let cfg_path = temp_config_path("extracts");
        let dir = cfg_path.parent().unwrap().to_path_buf();
        let cfg = Config {
            logs_dir: Some(PathBuf::from(r"C:\Games\EFT\Logs")),
            data_dir: dir.join("data"),
            port: 47812,
            utc_offset_minutes: Some(-300),
        };

        // v2.28: fresh config (no stored value) defaults ON.
        assert!(read_maps_extracts_default(&cfg_path));
        save_maps_extracts_default(&cfg_path, &cfg, false).unwrap();
        assert!(!read_maps_extracts_default(&cfg_path));

        let saved: Value = serde_json::from_slice(&std::fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(saved.get("port").and_then(|v| v.as_u64()), Some(47812));
        assert_eq!(saved.get("utc_offset_minutes").and_then(|v| v.as_i64()), Some(-300));
        assert_eq!(
            saved.get("maps_extracts_default").and_then(|v| v.as_bool()),
            Some(false)
        );

        // Preserve unrelated existing fields when toggling back on.
        let mut with_extra = saved.as_object().unwrap().clone();
        with_extra.insert("logs_dir".to_string(), json!(r"D:\Tarkov\Logs"));
        with_extra.insert("logs_prompted".to_string(), json!(true));
        std::fs::write(
            &cfg_path,
            serde_json::to_vec_pretty(&Value::Object(with_extra)).unwrap(),
        )
        .unwrap();

        save_maps_extracts_default(&cfg_path, &cfg, true).unwrap();
        assert!(read_maps_extracts_default(&cfg_path));
        let after: Value = serde_json::from_slice(&std::fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(after.get("logs_dir").and_then(|v| v.as_str()), Some(r"D:\Tarkov\Logs"));
        assert_eq!(after.get("logs_prompted").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            after.get("maps_extracts_default").and_then(|v| v.as_bool()),
            Some(true)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v223_bring_collapse_pref_persists_with_default() {
        let cfg_path = temp_config_path("collapse");
        let dir = cfg_path.parent().unwrap().to_path_buf();
        let cfg = Config {
            logs_dir: Some(PathBuf::from(r"C:\Games\EFT\Logs")),
            data_dir: dir.join("data"),
            port: 47812,
            utc_offset_minutes: Some(-300),
        };

        // Default before anything is stored: BRING shut (summary line).
        assert!(!read_maps_bring_open(&cfg_path));

        save_maps_bring_open(&cfg_path, &cfg, true).unwrap();
        assert!(read_maps_bring_open(&cfg_path));

        // Saving the key preserves the seed fields, and the retired
        // v2.22 items_watch_open key is never written back.
        save_maps_bring_open(&cfg_path, &cfg, false).unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(saved.get("port").and_then(|v| v.as_u64()), Some(47812));
        assert_eq!(
            saved.get("maps_bring_open").and_then(|v| v.as_bool()),
            Some(false)
        );
        assert!(saved.get("items_watch_open").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v226_maps_show_all_persists_per_map() {
        let cfg_path = temp_config_path("showall");
        let dir = cfg_path.parent().unwrap().to_path_buf();
        let cfg = Config {
            logs_dir: Some(PathBuf::from(r"C:\Games\EFT\Logs")),
            data_dir: dir.join("data"),
            port: 47812,
            utc_offset_minutes: Some(-300),
        };

        // Fresh state: no stored scope choices — every map defaults
        // to run-plan scope.
        assert_eq!(read_maps_show_all(&cfg_path), json!({}));

        save_maps_show_all(&cfg_path, &cfg, json!({ "Woods": true })).unwrap();
        assert_eq!(read_maps_show_all(&cfg_path), json!({ "Woods": true }));

        // Saving the key preserves the seed fields and sibling keys.
        let saved: Value = serde_json::from_slice(&std::fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(saved.get("port").and_then(|v| v.as_u64()), Some(47812));
        assert_eq!(
            saved.get("maps_show_all").and_then(|v| v.get("Woods")).and_then(|v| v.as_bool()),
            Some(true)
        );

        save_raid_stack(&cfg_path, &cfg, json!({ "Woods": ["q1"] })).unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(
            after.get("maps_show_all").and_then(|v| v.get("Woods")).and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            after.get("raid_stack").and_then(|v| v.get("Woods")).and_then(|v| v.as_array()).map(|a| a.len()),
            Some(1)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v229_raid_skip_and_armed_persist_per_map() {
        let cfg_path = temp_config_path("raidskip");
        let dir = cfg_path.parent().unwrap().to_path_buf();
        let cfg = Config {
            logs_dir: Some(PathBuf::from(r"C:\Games\EFT\Logs")),
            data_dir: dir.join("data"),
            port: 47812,
            utc_offset_minutes: Some(-300),
        };

        // Fresh state: no stored skips or armed conditionals — every
        // map's run is the full sweep, conditionals unarmed.
        assert_eq!(read_raid_skip(&cfg_path), json!({}));
        assert_eq!(read_raid_armed(&cfg_path), json!({}));

        save_raid_skip(&cfg_path, &cfg, json!({ "Streets of Tarkov": ["q1", "q2"] })).unwrap();
        assert_eq!(
            read_raid_skip(&cfg_path),
            json!({ "Streets of Tarkov": ["q1", "q2"] })
        );

        save_raid_armed(&cfg_path, &cfg, json!({ "Shoreline": ["q9"] })).unwrap();
        assert_eq!(read_raid_armed(&cfg_path), json!({ "Shoreline": ["q9"] }));

        // Saving either key preserves the seed fields and all
        // sibling stores, including the retired raid_stack /
        // maps_show_all keys the client no longer writes.
        let saved: Value = serde_json::from_slice(&std::fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(saved.get("port").and_then(|v| v.as_u64()), Some(47812));
        assert_eq!(
            saved.get("raid_skip").and_then(|v| v.get("Streets of Tarkov")).and_then(|v| v.as_array()).map(|a| a.len()),
            Some(2)
        );
        assert_eq!(
            saved.get("raid_armed").and_then(|v| v.get("Shoreline")).and_then(|v| v.as_array()).map(|a| a.len()),
            Some(1)
        );

        save_raid_stack(&cfg_path, &cfg, json!({ "Woods": ["q1"] })).unwrap();
        save_maps_show_all(&cfg_path, &cfg, json!({ "Woods": true })).unwrap();
        let after: Value = serde_json::from_slice(&std::fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(
            after.get("raid_skip").and_then(|v| v.get("Streets of Tarkov")).and_then(|v| v.as_array()).map(|a| a.len()),
            Some(2)
        );
        assert_eq!(
            after.get("raid_armed").and_then(|v| v.get("Shoreline")).and_then(|v| v.as_array()).map(|a| a.len()),
            Some(1)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn format_update_probe_json_contract() {
        let up = format_update_probe_json(
            UpdateProbeResult::UpToDate {
                current: Some("2cba8af".into()),
            },
            Some("2cba8af".into()),
        );
        assert_eq!(up["ok"], true);
        assert_eq!(up["update_available"], false);
        assert_eq!(up["current"], "2cba8af");
        assert_eq!(up["latest"], "2cba8af");
        assert!(up["subject"].is_null());
        assert!(up["message"].as_str().unwrap().contains("2cba8af"));

        let avail = format_update_probe_json(
            UpdateProbeResult::Available {
                current: Some("2cba8af".into()),
                latest: "9999999".into(),
                subject: Some("v2.4 release".into()),
            },
            Some("2cba8af".into()),
        );
        assert_eq!(avail["ok"], true);
        assert_eq!(avail["update_available"], true);
        assert_eq!(avail["current"], "2cba8af");
        assert_eq!(avail["latest"], "9999999");
        assert_eq!(avail["subject"], "v2.4 release");
        assert!(avail["message"].as_str().unwrap().contains("v2.4 release"));

        let skip = format_update_probe_json(
            UpdateProbeResult::Skipped {
                reason: "offline".into(),
            },
            Some("2cba8af".into()),
        );
        assert_eq!(skip["ok"], false);
        assert_eq!(skip["update_available"], false);
        assert_eq!(skip["current"], "2cba8af");
        assert!(skip["latest"].is_null());
        assert_eq!(skip["error"], "offline");
        assert!(skip["message"].as_str().unwrap().contains("offline"));
    }

    #[test]
    fn v214_parse_loot_groups_param_multi_select() {
        assert_eq!(parse_loot_groups_param("/api/loot?limit=200"), Vec::<String>::new());
        assert_eq!(parse_loot_groups_param("/api/loot?group=key"), vec!["key"]);
        assert_eq!(
            parse_loot_groups_param("/api/loot?limit=200&group=fuel,barter,fuel,bogus"),
            vec!["barter", "fuel"]
        );
        assert_eq!(
            parse_loot_groups_param("/api/loot?group=meds%2Ckey"),
            vec!["key", "meds"]
        );
        assert_eq!(
            parse_loot_groups_param("/api/loot?group=gear&group=ammo"),
            vec!["ammo", "gear"]
        );
        assert_eq!(parse_loot_groups_param("/api/loot?group=all"), Vec::<String>::new());
    }

    #[test]
    fn v216_snapshot_is_stale_matrix() {
        assert!(state::snapshot_is_stale(&json!({}), Some("49d0006")));
        assert!(state::snapshot_is_stale(&json!({ "v": 1 }), Some("49d0006")));
        assert!(state::snapshot_is_stale(
            &json!({ "v": 1, "build_version": "" }),
            Some("49d0006")
        ));
        assert!(state::snapshot_is_stale(
            &json!({ "v": 1, "build_version": null }),
            Some("49d0006")
        ));
        assert!(state::snapshot_is_stale(
            &json!({ "v": 1, "build_version": "a81af65" }),
            Some("49d0006")
        ));
        assert!(!state::snapshot_is_stale(
            &json!({ "v": 1, "build_version": "49d0006" }),
            Some("49d0006")
        ));
        assert!(!state::snapshot_is_stale(
            &json!({ "v": 1, "build_version": "49D0006abcdef1234" }),
            Some("49d0006")
        ));
        assert!(state::snapshot_is_stale(
            &json!({ "v": 1, "build_version": "49d0006" }),
            None
        ));
    }

    #[test]
    fn v216_ensure_fresh_snapshot_rebuilds_only_when_stale() {
        let cfg_path = temp_config_path("freshness");
        let dir = cfg_path.parent().unwrap().to_path_buf();
        let data_dir = dir.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let cfg = Config {
            logs_dir: None,
            data_dir: data_dir.clone(),
            port: 47812,
            utc_offset_minutes: None,
        };

        // 1. Legacy unstamped snapshot -> rebuilt (no-logs fallback path).
        state::write_snapshot(
            &data_dir,
            &json!({ "v": 1, "legacy_sentinel": true, "generated_utc": "2026-12-01T00:00:00Z" }),
        )
        .unwrap();
        assert!(ensure_fresh_snapshot_for_build(&cfg, None, Some("1111111")));
        let s1 = state::load_snapshot(&data_dir);
        assert!(s1.get("legacy_sentinel").is_none());
        assert_eq!(s1.get("build_version").and_then(|v| v.as_str()), Some("1111111"));
        assert!(s1.get("targets").is_some());

        // 2. Same build -> NOT rebuilt (sentinel preserved).
        let mut kept = s1.clone();
        kept.as_object_mut()
            .unwrap()
            .insert("fresh_sentinel".into(), json!(true));
        state::write_snapshot(&data_dir, &kept).unwrap();
        assert!(!ensure_fresh_snapshot_for_build(&cfg, None, Some("1111111")));
        let s2 = state::load_snapshot(&data_dir);
        assert_eq!(s2.get("fresh_sentinel").and_then(|v| v.as_bool()), Some(true));

        // 3. Different build -> rebuilt and restamped.
        assert!(ensure_fresh_snapshot_for_build(&cfg, None, Some("2222222")));
        let s3 = state::load_snapshot(&data_dir);
        assert!(s3.get("fresh_sentinel").is_none());
        assert_eq!(s3.get("build_version").and_then(|v| v.as_str()), Some("2222222"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quest_art_manifest_and_path_traversal_guard() {
        let cfg_path = temp_config_path("quest-art");
        let dir = cfg_path.parent().unwrap().to_path_buf();
        let data_dir = dir.join("data");
        let art_dir = data_dir.join("quest-art");
        std::fs::create_dir_all(&art_dir).unwrap();
        let fake_webp = b"RIFF\x0c\x00\x00\x00WEBPVP8 \x00\x00\x00\x00";
        std::fs::write(art_dir.join("valid-quest.webp"), fake_webp).unwrap();
        std::fs::write(data_dir.join("secret.webp"), b"nope").unwrap();
        std::fs::write(
            data_dir.join("quest_art.json"),
            serde_json::to_vec(&json!({
                "version": 1,
                "images": {
                    "q1": { "file": "quest-art/valid-quest.webp", "source": "tarkov.dev" },
                    "bad1": { "file": "quest-art/../secret.webp" },
                    "bad2": { "file": "other/valid-quest.webp" }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let manifest = load_quest_art_manifest(&data_dir);
        assert!(manifest.pointer("/images/q1/file").is_some());
        assert!(manifest.pointer("/images/bad1").is_none());
        assert!(manifest.pointer("/images/bad2").is_none());

        let (ct, bytes) = read_quest_art_file(&data_dir, "valid-quest.webp").unwrap();
        assert_eq!(ct, "image/webp");
        assert_eq!(bytes, fake_webp);
        assert!(read_quest_art_file(&data_dir, "../secret.webp").is_none());
        assert!(read_quest_art_file(&data_dir, "sub/valid-quest.webp").is_none());
        assert!(read_quest_art_file(&data_dir, "valid-quest.exe").is_none());
        assert!(read_quest_art_file(&data_dir, "missing.webp").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quest_detail_returns_rewards_and_chain_links() {
        let cfg_path = temp_config_path("quest-detail");
        let dir = cfg_path.parent().unwrap().to_path_buf();
        let data_dir = dir.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::write(
            data_dir.join("tarkov-meta.json"),
            serde_json::to_vec(&json!({
                "quests": {
                    "qa": {
                        "name": "Alpha Task",
                        "trader": "Prapor",
                        "experience": 1000,
                        "requires": []
                    },
                    "qb": {
                        "name": "Beta Task",
                        "trader": "Prapor",
                        "experience": 2500,
                        "requires": ["qa"],
                        "rep_rewards": [{ "trader": "Prapor", "standing": 0.03 }],
                        "item_rewards": [{ "item": "i1", "name": "Medkit", "count": 2 }],
                        "offer_unlocks": [{ "item": "i2", "name": "Rifle", "trader": "Prapor", "level": 2 }],
                        "craft_unlocks": [{ "item": "i3", "name": "Ammo", "station": "Workbench", "level": 1 }]
                    },
                    "qc": {
                        "name": "Gamma Task",
                        "trader": "Prapor",
                        "experience": 5000,
                        "requires": ["qb"]
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let meta = Meta::load(&data_dir);
        let detail = build_quest_detail(&meta, &data_dir, Some("qb"), None).unwrap();
        assert_eq!(detail["trader"], "Prapor");
        assert_eq!(detail["experience"], 2500);
        assert_eq!(detail["rep_rewards"][0]["standing"], 0.03);
        assert_eq!(detail["item_rewards"][0]["count"], 2);
        assert_eq!(detail["offer_unlocks"][0]["level"], 2);
        assert_eq!(detail["craft_unlocks"][0]["station"], "Workbench");
        assert_eq!(detail["prev"][0]["id"], "qa");
        assert_eq!(detail["next"][0]["id"], "qc");
        assert!(build_quest_detail(&meta, &data_dir, Some("nonexistent"), None).is_none());

        let idx = build_quest_index(&meta);
        let qs = idx["quests"].as_array().unwrap();
        assert_eq!(qs.len(), 3);
        assert_eq!(qs[0]["name"], "Alpha Task");
        assert_eq!(qs[0]["trader"], "Prapor");
        assert_eq!(qs[1]["name"], "Beta Task");
        assert_eq!(qs[2]["name"], "Gamma Task");

        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! serve mode: tiny_http on 127.0.0.1 only. The localhost binding is the
//! security boundary — no auth, no other interface is ever bound.

use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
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
    Response::from_data(body.as_bytes().to_vec())
        .with_header(header(ct))
        .with_status_code(status)
}

pub fn rebuild_snapshot(cfg: &Config) -> Value {
    let events = state::load_events(&cfg.data_dir);
    let manual = state::load_manual(&cfg.data_dir);
    let meta = Meta::load(&cfg.data_dir);
    let anchors = Anchors::load(&cfg.data_dir);
    let cursor = state::load_cursor(&cfg.data_dir);
    let candidates = crate::meta::load_quest_candidates(&cfg.data_dir);
    let snap = state::build_snapshot_full(
        &events,
        &manual,
        &meta,
        &cursor,
        &anchors,
        &candidates.candidates,
    );
    let _ = state::write_snapshot(&cfg.data_dir, &snap);
    snap
}

fn install_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

struct LogsRuntime {
    cfg: Mutex<Config>,
    config_path: PathBuf,
    local_appdata: Option<String>,
}

impl LogsRuntime {
    fn new(cfg: Config, config_path: PathBuf) -> Self {
        Self {
            cfg: Mutex::new(cfg),
            config_path,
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

fn enrich_snapshot(mut snap: Value, capture: &CaptureController, runtime: &LogsRuntime) -> Value {
    let raids_override = snap
        .pointer("/health/raids_parsed")
        .and_then(|v| v.as_u64())
        .map(|n| n as usize);
    let cfg = runtime.current_cfg();
    let logs_val = runtime.build_logs_info(&cfg, raids_override);
    if let Value::Object(ref mut map) = snap {
        if let Ok(cap_val) = serde_json::to_value(capture.status()) {
            map.insert("capture".to_string(), cap_val);
        }
        map.insert("logs".to_string(), logs_val);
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
    if let Err(e) = state::save_logs_dir_config(&runtime.config_path, &cur_cfg, &path) {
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
    if s.get("v").is_some() {
        s
    } else {
        rebuild_snapshot(cfg)
    }
}

fn patch_manual(cfg: &Config, body: &Value) -> Result<Value, String> {
    let has_need_rep = body.get("need_rep").is_some();
    let has_trader_state = body.get("trader_state").is_some();
    let has_hideout_levels = body.get("hideout_levels").is_some();
    let key_opt = body
        .get("key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if key_opt.is_none() && !has_need_rep && !has_trader_state && !has_hideout_levels {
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
            return Some(v.to_string());
        }
    }
    None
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
    let mut cap_cfg = cfg.clone();
    if let Some((resolved_path, _source, _info)) = runtime.resolve_logs(&cfg) {
        cap_cfg.logs_dir = Some(resolved_path);
    }
    let capture = Arc::new(CaptureController::new(cap_cfg));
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

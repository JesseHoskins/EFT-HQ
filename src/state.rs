//! State files: cursor.json, events.ndjson, manual.json, snapshot.json.
//! All writes are atomic (tmp + rename). Snapshot is capped under 512 KB.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub const DEFAULT_EFT_LOGS_DIR_WINDOWS: &str = r"C:\Battlestate Games\Escape from Tarkov\Logs";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogDirInfo {
    pub sessions: usize,
    pub logs_through: Option<String>,
}

pub fn local_appdata_eft_logs_dir(local_appdata: Option<&str>) -> Option<PathBuf> {
    let raw = local_appdata?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(raw)
            .join("Battlestate Games")
            .join("EscapeFromTarkov")
            .join("Logs"),
    )
}

fn parse_log_folder_date(name: &str) -> Option<String> {
    let rest = name.strip_prefix("log_")?;
    let bytes = rest.as_bytes();
    if bytes.len() < 10 || bytes[4] != b'.' || bytes[7] != b'.' {
        return None;
    }
    let y = &rest[0..4];
    let m = &rest[5..7];
    let d = &rest[8..10];
    if !y.bytes().all(|b| b.is_ascii_digit())
        || !m.bytes().all(|b| b.is_ascii_digit())
        || !d.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(format!("{}-{}-{}", y, m, d))
}

pub fn has_log_subfolders(dir: &Path) -> bool {
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("log_") && entry.path().is_dir() {
            return true;
        }
    }
    false
}

pub fn inspect_logs_dir(dir: &Path) -> Option<LogDirInfo> {
    let rd = fs::read_dir(dir).ok()?;
    let mut sessions = 0usize;
    let mut logs_through: Option<String> = None;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("log_") && entry.path().is_dir() {
            sessions += 1;
            if let Some(date) = parse_log_folder_date(&name) {
                if logs_through.as_deref().map(|cur| date.as_str() > cur).unwrap_or(true) {
                    logs_through = Some(date);
                }
            }
        }
    }
    if sessions == 0 {
        return None;
    }
    Some(LogDirInfo {
        sessions,
        logs_through,
    })
}

pub fn default_log_candidates(local_appdata: Option<&str>) -> Vec<(&'static str, PathBuf)> {
    let mut out = vec![("default", PathBuf::from(DEFAULT_EFT_LOGS_DIR_WINDOWS))];
    if let Some(p) = local_appdata_eft_logs_dir(local_appdata) {
        out.push(("localappdata", p));
    }
    out
}

pub fn detect_logs_dir_with_candidates(
    saved: Option<&Path>,
    candidates: &[(&'static str, PathBuf)],
) -> Option<(PathBuf, &'static str)> {
    if let Some(s) = saved {
        if has_log_subfolders(s) {
            return Some((s.to_path_buf(), "saved"));
        }
    }
    for (source, path) in candidates {
        if has_log_subfolders(path) {
            return Some((path.clone(), *source));
        }
    }
    None
}

pub fn detect_logs_dir(
    saved: Option<&Path>,
    local_appdata: Option<&str>,
) -> Option<(PathBuf, &'static str)> {
    detect_logs_dir_with_candidates(saved, &default_log_candidates(local_appdata))
}

pub fn save_logs_dir_config(
    config_path: &Path,
    cfg: &Config,
    logs_dir: &Path,
) -> Result<(), String> {
    update_config_json(config_path, cfg, Some(logs_dir), None)
}

pub fn update_config_json(
    config_path: &Path,
    cfg: &Config,
    logs_dir: Option<&Path>,
    logs_prompted: Option<bool>,
) -> Result<(), String> {
    let mut map: Map<String, Value> = match fs::read(config_path) {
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
    if let Some(dir) = logs_dir {
        map.insert("logs_dir".to_string(), json!(dir.to_string_lossy()));
    }
    if let Some(prompted) = logs_prompted {
        map.insert("logs_prompted".to_string(), json!(prompted));
    }
    if let Some(parent) = config_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let encoded = serde_json::to_vec_pretty(&Value::Object(map)).map_err(|e| e.to_string())?;
    atomic_write(config_path, &encoded).map_err(|e| e.to_string())
}

fn digest_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

use crate::meta::{is_pair_rejected, Meta, ObjStruct, QuestCandidate, QuestMeta, QuestRejection};
use crate::parser::{self, Event, ParseErrorDetail, PendingRaid};
use crate::scoring::{self, Anchors};
use crate::timeutil;

#[derive(Clone, Default)]
pub struct Config {
    pub logs_dir: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub port: u16,
    /// Local UTC offset in minutes (e.g. -300 for EST). Correction = -offset*60.
    pub utc_offset_minutes: Option<i64>,
}

impl Config {
    pub fn default_tz_correction(&self) -> i64 {
        self.utc_offset_minutes.map(|m| -m * 60).unwrap_or(0)
    }
}

#[derive(Serialize, Deserialize, Default)]
pub struct FileCursor {
    pub offset: u64,
    pub header_hash: String,
    #[serde(default)]
    pub last_ts: Option<i64>,
    #[serde(default)]
    pub line_no: u64,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct SessionCursor {
    pub tz_correction: Option<i64>,
    pub sealed: bool,
    pub pending: PendingRaid,
    #[serde(default)]
    pub seen_short_ids: Vec<String>,
}

pub const PARSER_VERSION: u32 = 3;

#[derive(Serialize, Deserialize, Default)]
pub struct Cursor {
    pub files: HashMap<String, FileCursor>,
    pub sessions: HashMap<String, SessionCursor>,
    pub game_version: Option<String>,
    pub parse_errors: u64,
    #[serde(default)]
    pub parse_errors_by_kind: BTreeMap<String, u64>,
    #[serde(default)]
    pub parse_error_details: Vec<ParseErrorDetail>,
    #[serde(default)]
    pub unrecognized_lines: u64,
    #[serde(default)]
    pub unrecognized_line_details: Vec<ParseErrorDetail>,
    pub level_max: i64,
    #[serde(default)]
    pub parser_version: u32,
    #[serde(default)]
    pub daily_templates_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_digest_utc: Option<String>,
}

/// Migrate legacy `unknown_network_line` entries out of `parse_errors` so upgrading
/// an existing cursor immediately clears benign Rejected-packets noise and moves
/// remaining unknown network lines to informational `unrecognized_lines`.
pub fn migrate_cursor_parse_errors(cursor: &mut Cursor) -> bool {
    let mut changed = false;
    let mut kept: Vec<ParseErrorDetail> = Vec::with_capacity(cursor.parse_error_details.len());
    for mut d in cursor.parse_error_details.drain(..) {
        if d.kind == "network" && d.reason == "unknown_network_line" {
            changed = true;
            let cnt = d.count;
            cursor.parse_errors = cursor.parse_errors.saturating_sub(cnt);
            if let Some(kc) = cursor.parse_errors_by_kind.get_mut("network") {
                *kc = kc.saturating_sub(cnt);
                if *kc == 0 {
                    cursor.parse_errors_by_kind.remove("network");
                }
            }
            let is_rejected_packets = d
                .template
                .as_deref()
                .map(|t| t == "Rejected packets" || t == "Rejected packet")
                .unwrap_or(false);
            if !is_rejected_packets {
                d.reason = "unrecognized_network_line".to_string();
                cursor.unrecognized_lines = cursor.unrecognized_lines.saturating_add(cnt);
                parser::record_error_detail(&mut cursor.unrecognized_line_details, d);
            }
        } else {
            kept.push(d);
        }
    }
    cursor.parse_error_details = kept;
    changed
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let fname = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = path.with_file_name(format!("{}.tmp.{}", fname, std::process::id()));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    let mut last_err = None;
    for attempt in 0..5 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last_err.unwrap())
}

fn quarantine_corrupt(path: &Path) -> Option<String> {
    let fname = path.file_name()?.to_string_lossy().to_string();
    let backup = path.with_file_name(format!("{}.corrupt-{}", fname, timeutil::now()));
    match fs::rename(path, &backup) {
        Ok(()) => Some(format!(
            "corrupt state file {} moved to {}",
            fname,
            backup.file_name().unwrap_or_default().to_string_lossy()
        )),
        Err(e) => Some(format!("corrupt state file {} (quarantine rename failed: {})", fname, e)),
    }
}

fn read_json_with_warning<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> (T, Option<String>) {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (T::default(), None),
        Err(e) => {
            let fname = path.file_name().unwrap_or_default().to_string_lossy();
            return (T::default(), Some(format!("could not read {}: {}", fname, e)));
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(v) => (v, None),
        Err(_) => (T::default(), quarantine_corrupt(path)),
    }
}

pub fn load_cursor_with_warning(data_dir: &Path) -> (Cursor, Option<String>) {
    let (mut c, w) = read_json_with_warning::<Cursor>(&data_dir.join("cursor.json"));
    migrate_cursor_parse_errors(&mut c);
    (c, w)
}

pub fn load_cursor(data_dir: &Path) -> Cursor {
    load_cursor_with_warning(data_dir).0
}

pub fn save_cursor(data_dir: &Path, c: &Cursor) -> std::io::Result<()> {
    atomic_write(&data_dir.join("cursor.json"), &serde_json::to_vec_pretty(c).unwrap())
}

pub fn load_events_with_warning(data_dir: &Path) -> (Vec<Event>, Option<String>) {
    let path = data_dir.join("events.ndjson");
    let raw = match fs::read_to_string(&path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), None),
        Err(e) => return (Vec::new(), Some(format!("could not read events.ndjson: {}", e))),
    };
    let mut out = Vec::new();
    let mut bad = 0u64;
    for l in raw.lines() {
        if l.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<Event>(l) {
            Ok(ev) => out.push(ev),
            Err(_) => bad += 1,
        }
    }
    let warn = if bad > 0 {
        Some(format!("events.ndjson had {} malformed line(s) skipped", bad))
    } else {
        None
    };
    (out, warn)
}

pub fn load_events(data_dir: &Path) -> Vec<Event> {
    load_events_with_warning(data_dir).0
}

pub fn append_events(data_dir: &Path, evs: &[Event]) -> std::io::Result<()> {
    if evs.is_empty() {
        return Ok(());
    }
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("events.ndjson"))?;
    for e in evs {
        writeln!(f, "{}", serde_json::to_string(e).unwrap())?;
    }
    f.sync_all()
}

pub fn rewrite_events(data_dir: &Path, evs: &[Event]) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(evs.len() * 160);
    for e in evs {
        serde_json::to_writer(&mut buf, e).unwrap();
        buf.push(b'\n');
    }
    atomic_write(&data_dir.join("events.ndjson"), &buf)
}

fn daily_templates_hash(daily_templates: &HashSet<String>) -> String {
    let mut ids: Vec<&str> = daily_templates.iter().map(|s| s.as_str()).collect();
    ids.sort_unstable();
    let mut h = Sha256::new();
    for id in ids {
        h.update(id.as_bytes());
        h.update(b"\n");
    }
    format!("{:x}", h.finalize())
}

fn backfill_daily_rewards(
    sessions: &[(String, PathBuf)],
    daily_templates: &HashSet<String>,
    existing: &mut [Event],
    default_tz: i64,
    cursor: &Cursor,
    warnings: &mut Vec<String>,
) -> (bool, bool) {
    let missing_ids: HashSet<String> = existing
        .iter()
        .filter(|e| {
            e.kind == "quest.finished"
                && e.data
                    .get("quest")
                    .and_then(|v| v.as_str())
                    .map(|q| daily_templates.contains(q))
                    .unwrap_or(false)
                && e.data
                    .get("reward_tpls")
                    .and_then(|v| v.as_array())
                    .map(|a| a.is_empty())
                    .unwrap_or(true)
        })
        .map(|e| e.id.clone())
        .collect();
    if missing_ids.is_empty() {
        return (false, false);
    }

    let mut rewards_by_id: HashMap<String, Value> = HashMap::new();
    let mut had_err = false;
    for (session, dir) in sessions {
        let dir_rd = match fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) => {
                had_err = true;
                warnings.push(format!("backfill: cannot read session dir {}: {}", session, e));
                continue;
            }
        };
        let tz = cursor
            .sessions
            .get(session)
            .and_then(|s| s.tz_correction)
            .unwrap_or(default_tz);
        for entry in dir_rd.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if file_kind(&fname) != Some("notifications") {
                continue;
            }
            let data = match fs::read(entry.path()) {
                Ok(b) => b,
                Err(e) => {
                    had_err = true;
                    warnings.push(format!("backfill: skipping {}/{}: {}", session, fname, e));
                    continue;
                }
            };
            let out = parser::parse_notifications_with_dailies(
                session,
                &fname,
                0,
                &data,
                tz,
                daily_templates,
            );
            for ev in out.events {
                if missing_ids.contains(&ev.id) {
                    if let Some(rt) = ev.data.get("reward_tpls") {
                        if rt.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
                            rewards_by_id.insert(ev.id, rt.clone());
                        }
                    }
                }
            }
        }
    }

    let mut updated = false;
    for ev in existing.iter_mut() {
        if let Some(rt) = rewards_by_id.get(&ev.id) {
            if let Some(obj) = ev.data.as_object_mut() {
                obj.insert("reward_tpls".into(), rt.clone());
                updated = true;
            }
        }
    }
    (updated, had_err)
}

// ---------- manual.json ----------

pub const VALID_TSTATES: &[&str] = &["ready", "almost", "blocked", "turnin"];

pub fn is_valid_tstate(s: &str) -> bool {
    VALID_TSTATES.contains(&s)
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct ManualQuest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub pct: Option<i64>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tstate: Option<String>,
    #[serde(default)]
    pub map: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub objectives: Vec<String>,
    #[serde(default)]
    pub updated_utc: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

/// Objectives for one repeatable (daily/weekly) quest instance, captured
/// from its TASK_DETAIL screen. Keyed in `Manual` by template quest id.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct DailyObjectives {
    #[serde(default)]
    pub trader: String,
    #[serde(default)]
    pub objectives: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_utc: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct TraderState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ll: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rep: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_utc: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
pub struct Wallet {
    pub rub: u64,
    pub eur: u64,
    pub usd: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_utc: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
pub struct CapturedLevel {
    pub value: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_utc: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
pub struct HideoutStationState {
    pub level: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_utc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
pub struct HideoutStationStatus {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_utc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Manual {
    #[serde(default)]
    pub level: Option<i64>,
    #[serde(default)]
    pub level_updated_utc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level_captured: Option<CapturedLevel>,
    #[serde(default)]
    pub need_rep: BTreeMap<String, bool>,
    /// Manual flea-market state override: `Some(true)`/`Some(false)` wins over
    /// every automatic signal; `None` = automatic (log events only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flea_open_override: Option<bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub trader_state: BTreeMap<String, TraderState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wallet: Option<Wallet>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hideout_levels: BTreeMap<String, HideoutStationState>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hideout_statuses: BTreeMap<String, HideoutStationStatus>,
    #[serde(default)]
    pub quests: BTreeMap<String, ManualQuest>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub daily_objectives: BTreeMap<String, DailyObjectives>,
    #[serde(default)]
    pub notes: Vec<Value>,
}

/// One currently-active repeatable quest instance, paired from log events.
pub struct DailyInstance {
    pub qid: String,
    pub trader: String,
    pub started_ts: i64,
}

/// Pair started/finished/failed daily events into the instances still
/// active. Mirrors the pairing in `build_snapshot_full` (per template +
/// trader, chronological).
pub fn active_daily_instances(events: &[Event], meta: &Meta) -> Vec<DailyInstance> {
    let templates = meta.daily_templates();
    let mut evs: Vec<&Event> = events
        .iter()
        .filter(|e| {
            matches!(e.kind.as_str(), "quest.started" | "quest.finished" | "quest.failed")
                && e.data
                    .get("quest")
                    .and_then(|v| v.as_str())
                    .map(|q| templates.contains(q))
                    .unwrap_or(false)
        })
        .collect();
    evs.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.id.cmp(&b.id)));
    let mut active: Vec<DailyInstance> = Vec::new();
    for e in evs {
        let qid = e.data.get("quest").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let trader_id = e.data.get("trader").and_then(|v| v.as_str());
        let trader = trader_id
            .and_then(|t| meta.trader_name(t))
            .unwrap_or("Unknown")
            .to_string();
        match e.kind.as_str() {
            "quest.started" => active.push(DailyInstance { qid, trader, started_ts: e.ts }),
            _ => {
                // finished/failed closes the earliest matching active instance.
                let pos = active
                    .iter()
                    .position(|r| r.qid == qid && (trader == "Unknown" || r.trader.eq_ignore_ascii_case(&trader)))
                    .or_else(|| active.iter().position(|r| r.qid == qid));
                if let Some(idx) = pos {
                    active.remove(idx);
                }
            }
        }
    }
    active
}

/// Store objectives captured from a repeatable quest's TASK_DETAIL screen.
///
/// Matching is deliberately strict — a wrong attach is worse than none:
/// candidates are the trader's currently-active daily instances; a unique
/// candidate wins outright, otherwise the reading's name must match
/// exactly one candidate's verified template type. Returns
/// `Ok(Some((qid, changed)))` on a store, `Ok(None)` when skipped.
pub fn record_daily_objectives(
    data_dir: &Path,
    meta: &Meta,
    trader: &str,
    name: &str,
    objectives: &[String],
    captured_utc: &str,
) -> Result<Option<(String, bool)>, String> {
    if objectives.is_empty() {
        return Ok(None);
    }
    let events = load_events(data_dir);
    let instances = active_daily_instances(&events, meta);
    let mut cands: Vec<&DailyInstance> = instances
        .iter()
        .filter(|i| i.trader.eq_ignore_ascii_case(trader))
        .collect();
    if cands.len() > 1 {
        let want = normalize_quest_name(name);
        let typed: Vec<&DailyInstance> = cands
            .iter()
            .filter(|i| {
                meta.daily_template_type(&i.qid)
                    .map(|t| normalize_quest_name(t) == want)
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        if typed.len() == 1 {
            cands = typed;
        }
    }
    if cands.len() != 1 {
        return Ok(None);
    }
    let qid = cands[0].qid.clone();
    let mut manual = load_manual(data_dir);
    let entry = DailyObjectives {
        trader: trader.to_string(),
        objectives: objectives.to_vec(),
        captured_utc: Some(captured_utc.to_string()),
    };
    let changed = manual.daily_objectives.get(&qid) != Some(&entry);
    if changed {
        manual.daily_objectives.insert(qid.clone(), entry);
        save_manual(data_dir, &manual).map_err(|e| e.to_string())?;
    }
    Ok(Some((qid, changed)))
}

pub fn latest_standings_captured_utc(manual: &Manual) -> Option<String> {
    manual
        .trader_state
        .values()
        .filter_map(|t| t.captured_utc.as_deref())
        .max()
        .map(|s| s.to_string())
}

pub fn latest_hideout_captured_utc(manual: &Manual) -> Option<String> {
    manual
        .hideout_levels
        .values()
        .filter_map(|s| s.captured_utc.as_deref())
        .chain(
            manual
                .hideout_statuses
                .values()
                .filter_map(|s| s.captured_utc.as_deref()),
        )
        .max()
        .map(|s| s.to_string())
}

const CURRENCY_IDS: &[&str] = &[
    "5449016a4bdc2d6f028b456f", // Roubles
    "5696686a4bdc2da3298b456a", // Dollars
    "569668774bdc2da2298b4568", // Euros
];

fn build_level_reqs(
    smeta: &crate::meta::HideoutStationMeta,
    lmeta: &crate::meta::HideoutLevelMeta,
    meta: &Meta,
) -> (Vec<Value>, Vec<String>, i64) {
    let mut items: Vec<Value> = Vec::new();
    let mut prerequisites: Vec<String> = Vec::new();
    for ir in &lmeta.items {
        let icon = meta
            .item_icon(&ir.item)
            .or_else(|| meta.item_icon_by_name(&ir.name));
        items.push(json!({
            "item": ir.item,
            "name": ir.name,
            "count": ir.count,
            "icon": icon,
            "fir": ir.fir,
        }));
    }
    for tr in &lmeta.trader_requirements {
        let note = if !tr.note.trim().is_empty() {
            tr.note.clone()
        } else {
            format!("{} LL{}", tr.trader, tr.level)
        };
        prerequisites.push(note);
    }
    for sk in &lmeta.skill_requirements {
        let note = if !sk.note.trim().is_empty() {
            sk.note.clone()
        } else {
            format!("{} Lv. {}", sk.skill, sk.level)
        };
        prerequisites.push(note);
    }
    for sr in &lmeta.station_requirements {
        if sr.station.eq_ignore_ascii_case(&smeta.name)
            || (!smeta.normalized_name.is_empty()
                && sr.station.eq_ignore_ascii_case(&smeta.normalized_name))
            || sr.station == smeta.id
        {
            continue;
        }
        let note = if !sr.note.trim().is_empty() {
            sr.note.clone()
        } else {
            format!("{} Lv. {}", sr.station, sr.level)
        };
        prerequisites.push(note);
    }
    (items, prerequisites, lmeta.construction_time)
}

fn build_all_levels_json(smeta: &crate::meta::HideoutStationMeta, meta: &Meta) -> Vec<Value> {
    smeta
        .levels
        .iter()
        .map(|l| {
            let (items, prerequisites, construction_time) = build_level_reqs(smeta, l, meta);
            json!({
                "level": l.level,
                "construction_time": construction_time,
                "items": items,
                "prerequisites": prerequisites,
                "trader_requirements": l.trader_requirements,
                "skill_requirements": l.skill_requirements,
                "station_requirements": l.station_requirements,
            })
        })
        .collect()
}

pub fn compute_hideout_status(manual: &Manual, meta: &Meta) -> Value {
    let source = meta.hideout_source();
    let fallback = meta.hideout_fallback();
    let has_levels = !manual.hideout_levels.is_empty();
    let has_statuses = !manual.hideout_statuses.is_empty();

    let mut level_by_lower: HashMap<String, &HideoutStationState> = HashMap::new();
    for (k, st) in &manual.hideout_levels {
        let canon = meta
            .find_hideout_station(k)
            .map(|m| m.name.to_ascii_lowercase())
            .unwrap_or_else(|| k.to_ascii_lowercase());
        level_by_lower.insert(canon, st);
    }

    let mut status_by_lower: HashMap<String, &HideoutStationStatus> = HashMap::new();
    for (k, st) in &manual.hideout_statuses {
        let canon = meta
            .find_hideout_station(k)
            .map(|m| m.name.to_ascii_lowercase())
            .unwrap_or_else(|| k.to_ascii_lowercase());
        status_by_lower.insert(canon, st);
    }

    let mut stations: Vec<Value> = Vec::new();
    let mut seen_lower: HashSet<String> = HashSet::new();
    let mut built_count = 0usize;

    // Canonical roster spine: always emit every station from hideout metadata (27 in Tarkov).
    for smeta in meta.hideout_stations() {
        let lower = smeta.name.to_ascii_lowercase();
        seen_lower.insert(lower.clone());
        let level_opt = level_by_lower.get(&lower).copied();
        let status_opt = status_by_lower.get(&lower).copied();

        let max_level = smeta.levels.iter().map(|l| l.level).max().unwrap_or(0);
        let (level_val, built, next_level, maxed, state_label) = match level_opt {
            Some(st) => {
                let nl = if st.level >= max_level {
                    None
                } else {
                    Some(st.level + 1)
                };
                let mx = nl.is_none() && max_level > 0;
                let is_built = st.level > 0;
                if is_built {
                    built_count += 1;
                }
                let lbl = if mx {
                    "Maxed"
                } else if is_built {
                    "Built"
                } else {
                    "Not built"
                };
                (Some(st.level), is_built, nl, mx, lbl)
            }
            None => {
                let nl = if max_level >= 1 { Some(1) } else { None };
                let lbl = status_opt
                    .map(|s| s.status.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Not built");
                (None, false, nl, false, lbl)
            }
        };

        let (items, prerequisites, construction_time) = match next_level
            .and_then(|nl| smeta.levels.iter().find(|l| l.level == nl))
        {
            Some(lmeta) => {
                let (its, pre, ct) = build_level_reqs(smeta, lmeta, meta);
                (its, pre, Some(ct))
            }
            None => (Vec::new(), Vec::new(), None),
        };

        let levels_json = build_all_levels_json(smeta, meta);

        stations.push(json!({
            "id": smeta.id,
            "name": smeta.name,
            "normalized_name": smeta.normalized_name,
            "level": level_val,
            "built": built,
            "max_level": max_level,
            "next_level": next_level,
            "maxed": maxed,
            "state_label": state_label,
            "status": status_opt.map(|s| s.status.as_str()),
            "status_source": status_opt.and_then(|s| s.source.as_deref()),
            "status_captured_utc": status_opt.and_then(|s| s.captured_utc.as_deref()),
            "captured_utc": level_opt.and_then(|s| s.captured_utc.as_deref())
                .or_else(|| status_opt.and_then(|s| s.captured_utc.as_deref())),
            "source": level_opt.and_then(|s| s.source.as_deref())
                .or_else(|| status_opt.and_then(|s| s.source.as_deref())),
            "construction_time": construction_time,
            "items": items,
            "prerequisites": prerequisites,
            "levels": levels_json,
        }));
    }

    // Preserve any unknown status-only stations not present in canonical metadata.
    for (key, st) in &manual.hideout_statuses {
        if meta.find_hideout_station(key).is_some() {
            continue;
        }
        let lower = key.to_ascii_lowercase();
        if !seen_lower.insert(lower) {
            continue;
        }
        stations.push(json!({
            "id": key.to_ascii_lowercase(),
            "name": key,
            "normalized_name": slugify(key),
            "level": Value::Null,
            "built": false,
            "max_level": 0,
            "next_level": Value::Null,
            "maxed": false,
            "state_label": st.status,
            "status": st.status,
            "status_source": st.source,
            "status_captured_utc": st.captured_utc,
            "captured_utc": st.captured_utc,
            "source": st.source,
            "construction_time": Value::Null,
            "items": [],
            "prerequisites": [],
            "levels": [],
        }));
    }

    stations.sort_by(|a, b| {
        let an = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let bn = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
        an.to_ascii_lowercase()
            .cmp(&bn.to_ascii_lowercase())
            .then_with(|| an.cmp(bn))
    });

    json!({
        "total_stations": meta.hideout_stations().len(),
        "built_count": built_count,
        "has_captured_levels": has_levels,
        "has_captured_statuses": has_statuses,
        "source": source,
        "fallback": fallback,
        "captured_utc": latest_hideout_captured_utc(manual),
        "stations": stations,
    })
}

pub fn load_manual_with_warning(data_dir: &Path) -> (Manual, Option<String>) {
    read_json_with_warning(&data_dir.join("manual.json"))
}

pub fn load_manual(data_dir: &Path) -> Manual {
    load_manual_with_warning(data_dir).0
}

pub fn save_manual(data_dir: &Path, m: &Manual) -> std::io::Result<()> {
    atomic_write(&data_dir.join("manual.json"), &serde_json::to_vec_pretty(m).unwrap())
}

// ---------- v2.31: raid plan snapshots (Session plan-vs-outcome) ----------
//
// When the digest first ingests a raid.started event, the run plan in
// force at that moment is persisted here and NEVER recomputed: the
// sweep pool for the raid's map (from the snapshot built in the same
// digest run), partitioned by the standing raid_skip / raid_armed
// configuration, with quest liveness judged as of the raid's start
// timestamp from the event history (so a quest the raid itself
// completed still belongs to its plan). Later Skip/Arm edits apply
// to future raids only. The outcome side is NOT stored — it is
// derived at snapshot build time from the stored plan plus the quest
// events inside the raid's window, so it stays current as logs
// arrive while the plan itself stays frozen.

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct RaidPlanQuest {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub armed: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct RaidPlan {
    pub map: String,
    pub start_ts: i64,
    pub start_utc: String,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub short_id: Option<String>,
    pub captured_utc: String,
    #[serde(default)]
    pub run: Vec<RaidPlanQuest>,
    #[serde(default)]
    pub skipped: Vec<RaidPlanQuest>,
    #[serde(default)]
    pub conditional_out: Vec<RaidPlanQuest>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct RaidPlanStore {
    #[serde(default)]
    pub plans: BTreeMap<String, RaidPlan>,
}

pub fn load_raid_plans(data_dir: &Path) -> RaidPlanStore {
    read_json_with_warning::<RaidPlanStore>(&data_dir.join("raid_plans.json")).0
}

pub fn save_raid_plans(data_dir: &Path, store: &RaidPlanStore) -> std::io::Result<()> {
    atomic_write(
        &data_dir.join("raid_plans.json"),
        &serde_json::to_vec_pretty(store).unwrap(),
    )
}

/// The raid identity the snapshot pairing dedupes by (see the raids
/// derivation in build_snapshot_full_for_build): the game's short_id
/// when the start event carries one, else session + start + map.
pub fn raid_plan_key(
    session: Option<&str>,
    start_ts: i64,
    norm_map: &str,
    short_id: Option<&str>,
) -> String {
    match short_id.filter(|s| !s.is_empty()) {
        Some(sid) => format!("id:{}", sid),
        None => format!("fb:{}|{}|{}", session.unwrap_or(""), start_ts, norm_map),
    }
}

/// The settings store (raid_skip / raid_armed live in config.json,
/// which the server owns) read from the digest side. In the shipped
/// layout config.json sits beside the data dir (exe_dir/config.json,
/// data_dir = exe_dir/data); a config.json inside the data dir wins
/// when present (dev layouts). Lenient like the server's readers:
/// anything unparseable reads as no configuration.
fn settings_config_for(data_dir: &Path) -> Value {
    let mut candidates = vec![data_dir.join("config.json")];
    if let Some(parent) = data_dir.parent() {
        candidates.push(parent.join("config.json"));
    }
    for path in candidates {
        if let Ok(bytes) = fs::read(&path) {
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                if v.is_object() {
                    return v;
                }
            }
        }
    }
    json!({})
}

/// One map's quest-key set from a raid_skip / raid_armed config value
/// ({ "<map name>": ["<quest key>", ...] }), server shape rules.
fn config_quest_set(cfg: &Value, key: &str, map: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    if let Some(arr) = cfg
        .get(key)
        .and_then(|v| v.get(map))
        .and_then(|v| v.as_array())
    {
        for x in arr {
            if let Some(s) = x.as_str() {
                out.insert(s.to_string());
            }
        }
    }
    out
}

/// Latest quest state event kind at or before `at_ts` ("started" /
/// "failed" / "finished"), or None when the quest had no state event
/// by then. Mirrors the QuestAcc latest-event-wins derivation,
/// restricted to a point in time.
fn quest_state_at<'a>(events: &'a [Event], quest: &str, at_ts: i64) -> Option<&'a str> {
    let mut best: Option<(i64, &str)> = None;
    for e in events {
        if e.ts > at_ts {
            continue;
        }
        let kind = match e.kind.as_str() {
            "quest.started" => "started",
            "quest.failed" => "failed",
            "quest.finished" => "finished",
            _ => continue,
        };
        if e.data.get("quest").and_then(|v| v.as_str()) != Some(quest) {
            continue;
        }
        if best.map(|(ts, _)| e.ts >= ts).unwrap_or(true) {
            best = Some((e.ts, kind));
        }
    }
    best.map(|(_, k)| k)
}

/// JSON-level mirror of the client's questRequiresNight (app.js):
/// the server-stamped night_only flag, an explicit night condition
/// in the objective text, or a clock window that wraps midnight /
/// starts in the evening / ends in the early morning. "Night
/// Factory" availability mentions never count.
fn quest_requires_night_json(q: &Value) -> bool {
    if q.get("night_only").and_then(|v| v.as_bool()) == Some(true) {
        return true;
    }
    let Some(objs) = q.get("objectives").and_then(|v| v.as_array()) else {
        return false;
    };
    for raw in objs {
        let Some(text) = raw.as_str() else { continue };
        let lowered = text.to_lowercase().replace("night factory", " ");
        if lowered.contains("night-time")
            || lowered.contains("night time")
            || lowered.contains("at night")
            || lowered.contains("during the night")
        {
            return true;
        }
        // Clock windows "HH:MM-HH:MM" (also en/em dashes, like the
        // client): collect the H:MM tokens; a window is a pair of
        // tokens separated only by spaces and dashes.
        let chars: Vec<char> = lowered.chars().collect();
        let mut tokens: Vec<(usize, usize, f64)> = Vec::new(); // (start, end, hours)
        let mut i = 0usize;
        while i < chars.len() {
            if chars[i].is_ascii_digit() {
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == ':') {
                    i += 1;
                }
                let tok: String = chars[start..i].iter().collect();
                let mut parts = tok.split(':');
                if let (Some(h), Some(m)) = (parts.next(), parts.next()) {
                    if let (Ok(hv), Ok(mv)) = (h.parse::<f64>(), m.parse::<f64>()) {
                        tokens.push((start, i, hv + mv / 60.0));
                    }
                }
            } else {
                i += 1;
            }
        }
        for pair in tokens.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let between: String = chars[a.1..b.0].iter().collect();
            let sep_only = between
                .chars()
                .all(|c| c == ' ' || c == '-' || c == '–' || c == '—');
            if sep_only && (b.2 <= a.2 || a.2 >= 18.0 || b.2 <= 7.0) {
                return true;
            }
        }
    }
    false
}

/// JSON-level mirror of the client's questConflict (app.js), as a
/// boolean: a transit that starts on another map, a night-only
/// requirement, or a kit/armor condition in the quest's structured
/// objectives or BRING kit. Conditional quests enter a run only
/// when armed.
fn quest_conflict_json(q: &Value, map: &str) -> bool {
    let objs: &[Value] = q
        .get("obj_struct")
        .and_then(|v| v.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[]);
    for o in objs {
        if o.get("type").and_then(|v| v.as_str()) == Some("extract")
            && o.get("transit").and_then(|v| v.as_bool()) == Some(true)
        {
            if let Some(dep) = o
                .get("maps")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
            {
                if dep != map {
                    return true;
                }
            }
        }
    }
    if quest_requires_night_json(q) {
        return true;
    }
    if q.get("bring")
        .and_then(|b| b.get("kit"))
        .and_then(|v| v.as_array())
        .map(|a| !a.is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    let mut wearing_any = false;
    let mut not_wearing: Vec<&str> = Vec::new();
    for o in objs {
        if let Some(w) = o.get("wearing").and_then(|v| v.as_array()) {
            if !w.is_empty() {
                wearing_any = true;
            }
        }
        if let Some(nw) = o.get("not_wearing").and_then(|v| v.as_array()) {
            for x in nw {
                if let Some(s) = x.as_str() {
                    if !not_wearing.contains(&s) {
                        not_wearing.push(s);
                    }
                }
            }
        }
    }
    if wearing_any {
        return true;
    }
    // Any non-empty not_wearing list yields a kit label client-side
    // (a >=5 all-armor list is "no armor"; anything else is
    // "no <item>") — both mark the quest conditional.
    if !not_wearing.is_empty() {
        return true;
    }
    false
}

/// Capture plan snapshots for newly ingested raid starts. The pool
/// mirrors the client's computeMaps + sweepSplit partition over the
/// snapshot quest list built in the same digest run: live (as of
/// the raid's start), identified, mapped to the raid's map, not
/// blocked, not a turn-in — then split by the standing skip/armed
/// configuration. Existing plans are never touched. Returns how
/// many plans were captured.
pub fn capture_raid_plans(
    data_dir: &Path,
    events: &[Event],
    snap_quests: &[Value],
    new_starts: &[Event],
    store: &mut RaidPlanStore,
) -> usize {
    if new_starts.is_empty() {
        return 0;
    }
    let settings = settings_config_for(data_dir);
    let mut captured = 0usize;
    for start in new_starts {
        let raw_map = start
            .data
            .get("map")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown");
        let norm_map = parser::normalize_location(raw_map);
        if norm_map == "Unknown" {
            continue; // no map: no plan can be established — outcome only
        }
        let short_id = start
            .data
            .get("short_id")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let key = raid_plan_key(
            start.session.as_deref(),
            start.ts,
            &norm_map,
            short_id,
        );
        if store.plans.contains_key(&key) {
            continue; // first capture wins — never rewritten
        }
        let skip_set = config_quest_set(&settings, "raid_skip", &norm_map);
        let armed_set = config_quest_set(&settings, "raid_armed", &norm_map);
        let mut run: Vec<(RaidPlanQuest, f64)> = Vec::new();
        let mut skipped: Vec<(RaidPlanQuest, f64)> = Vec::new();
        let mut conditional_out: Vec<(RaidPlanQuest, f64)> = Vec::new();
        for q in snap_quests {
            let Some(qkey) = q.get("key").and_then(|v| v.as_str()) else {
                continue;
            };
            let name = q.get("name").and_then(|v| v.as_str()).unwrap_or("");
            // Unidentified quests are quarantined from all map
            // populations client-side; same here.
            if q.get("unidentified").and_then(|v| v.as_bool()) == Some(true)
                || q.get("unmapped_seasonal").and_then(|v| v.as_bool()) == Some(true)
                || parser::is_24hex(name)
            {
                continue;
            }
            // Liveness as of the raid's start, from the event history.
            let state_at = quest_state_at(events, qkey, start.ts);
            if !matches!(state_at, Some("started") | Some("failed")) {
                continue;
            }
            // Blocked at start (client isBlockedQuest, judged on the
            // as-of state): a failed quest the snapshot marks blocked
            // was not runnable.
            if state_at == Some("failed")
                && (q.get("tstate").and_then(|v| v.as_str()) == Some("blocked")
                    || matches!(
                        q.get("blocked_kind").and_then(|v| v.as_str()),
                        Some("hard") | Some("soft")
                    ))
            {
                continue;
            }
            // Map membership (client questMapNames + Night Factory fold).
            let mut names: Vec<String> = q
                .get("maps")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            if names.is_empty() {
                if let Some(m) = q.get("map").and_then(|v| v.as_str()) {
                    names.push(m.to_string());
                }
            }
            if names.is_empty() {
                names.push("Anywhere".to_string());
            }
            let names: Vec<String> = names
                .into_iter()
                .map(|n| {
                    if n == "Night Factory" {
                        "Factory".to_string()
                    } else {
                        n
                    }
                })
                .collect();
            if names.iter().all(|n| n == "Anywhere") {
                continue; // mapless — never part of a map's run
            }
            if !names.iter().any(|n| n == &norm_map) {
                continue;
            }
            // Turn-ins are a trader pass, not this raid (sweepSplit).
            if matches!(
                q.get("tstate").and_then(|v| v.as_str()),
                Some("turnin") | Some("turn_in")
            ) {
                continue;
            }
            let lev = q
                .get("leverage")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let entry = RaidPlanQuest {
                key: qkey.to_string(),
                name: name.to_string(),
                armed: false,
            };
            if skip_set.contains(qkey) {
                skipped.push((entry, lev));
            } else if quest_conflict_json(q, &norm_map) {
                if armed_set.contains(qkey) {
                    let mut e = entry;
                    e.armed = true;
                    run.push((e, lev));
                } else {
                    conditional_out.push((entry, lev));
                }
            } else {
                run.push((entry, lev));
            }
        }
        let by_lev = |a: &(RaidPlanQuest, f64), b: &(RaidPlanQuest, f64)| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.name.cmp(&b.0.name))
        };
        run.sort_by(by_lev);
        skipped.sort_by(by_lev);
        conditional_out.sort_by(by_lev);
        let strip = |v: Vec<(RaidPlanQuest, f64)>| {
            v.into_iter().map(|(e, _)| e).collect::<Vec<_>>()
        };
        store.plans.insert(
            key,
            RaidPlan {
                map: norm_map.clone(),
                start_ts: start.ts,
                start_utc: timeutil::iso(start.ts),
                session: start.session.clone(),
                short_id: short_id.map(|s| s.to_string()),
                captured_utc: timeutil::iso(timeutil::now()),
                run: strip(run),
                skipped: strip(skipped),
                conditional_out: strip(conditional_out),
            },
        );
        captured += 1;
    }
    captured
}

pub fn normalize_quest_name(name: &str) -> String {
    let mut out = String::new();
    let mut last_space = false;
    for c in name.chars() {
        if c.is_alphanumeric() || c == '[' || c == ']' {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        } else if !last_space && !out.is_empty() {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim_end().to_string()
}

pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.extend(c.to_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

// ---------- digest ----------

#[derive(Default, Debug)]
pub struct DigestReport {
    pub new_events: usize,
    pub total_events: usize,
    pub sessions_processed: usize,
    pub parse_errors: u64,
    pub parse_errors_by_kind: BTreeMap<String, u64>,
    pub parse_error_details: Vec<ParseErrorDetail>,
    pub unrecognized_lines: u64,
    pub unrecognized_line_details: Vec<ParseErrorDetail>,
    pub by_kind: BTreeMap<String, usize>,
    pub warnings: Vec<String>,
    /// v2.31: raid plan snapshots captured by this digest run.
    pub raid_plans_captured: usize,
}

fn header_hash(bytes: &[u8]) -> String {
    let n = bytes.len().min(256);
    format!("{:x}", Sha256::digest(&bytes[..n]))
}

fn is_valid_version(s: &str) -> bool {
    parser::is_valid_client_version(s)
}

fn file_kind(name: &str) -> Option<&'static str> {
    let low = name.to_ascii_lowercase();
    if low.contains("backend") {
        return None; // backend logs are NEVER opened
    }
    if low.contains("push-notifications") {
        Some("notifications")
    } else if low.contains("network-connection") {
        Some("network")
    } else if low.contains("application") {
        Some("application")
    } else if low.contains("output") {
        Some("output")
    } else {
        None
    }
}

pub fn run_digest(cfg: &Config) -> Result<DigestReport, String> {
    let build_ver = current_build_version();
    run_digest_for_build(cfg, build_ver.as_deref())
}

pub fn run_digest_for_build(
    cfg: &Config,
    build_version: Option<&str>,
) -> Result<DigestReport, String> {
    let _digest_guard = digest_lock().lock().unwrap_or_else(|e| e.into_inner());
    let logs_dir = match cfg.logs_dir.clone() {
        Some(p) => p,
        None => detect_logs_dir(None, std::env::var("LOCALAPPDATA").ok().as_deref())
            .map(|(p, _)| p)
            .ok_or_else(|| {
                "no logs dir found (checked default and LocalAppData locations)".to_string()
            })?,
    };
    let logs_rd = fs::read_dir(&logs_dir)
        .map_err(|e| format!("cannot read logs_dir {}: {}", logs_dir.display(), e))?;
    fs::create_dir_all(&cfg.data_dir).map_err(|e| e.to_string())?;
    let meta = Meta::load(&cfg.data_dir);
    let (mut cursor, cursor_warn) = load_cursor_with_warning(&cfg.data_dir);
    let (mut existing, events_warn) = load_events_with_warning(&cfg.data_dir);
    let mut known: HashSet<String> = existing.iter().map(|e| e.id.clone()).collect();
    let mut report = DigestReport {
        total_events: existing.len(),
        parse_errors: cursor.parse_errors,
        ..Default::default()
    };
    // v2.31: raid.started events first ingested by this run — each
    // gets a plan snapshot captured after the snapshot build below.
    let mut new_raid_starts: Vec<Event> = Vec::new();
    if let Some(w) = cursor_warn {
        report.warnings.push(w);
    }
    let has_events_warn = events_warn.is_some();
    if let Some(w) = events_warn {
        report.warnings.push(w);
    }
    let mut level_max = cursor.level_max.max(
        existing
            .iter()
            .filter(|e| e.kind == "level.observed")
            .filter_map(|e| e.data.get("level").and_then(|v| v.as_i64()))
            .max()
            .unwrap_or(0),
    );

    let mut sessions: Vec<(String, PathBuf)> = Vec::new();
    for e in logs_rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with("log_") && e.path().is_dir() {
            sessions.push((name, e.path()));
        }
    }
    sessions.sort();
    let newest = sessions.last().map(|s| s.0.clone());

    // Backfill daily reward_tpls on existing events when upgrading from an older
    // cursor/parser or when daily_templates in season_overrides.json changes.
    let daily_hash = daily_templates_hash(meta.daily_templates());
    if cursor.parser_version < PARSER_VERSION || cursor.daily_templates_hash != daily_hash {
        let (updated, had_err) = if meta.daily_templates().is_empty() {
            (false, false)
        } else {
            backfill_daily_rewards(
                &sessions,
                meta.daily_templates(),
                &mut existing,
                cfg.default_tz_correction(),
                &cursor,
                &mut report.warnings,
            )
        };
        let mut persist_ok = true;
        if updated && !has_events_warn {
            if let Err(e) = rewrite_events(&cfg.data_dir, &existing) {
                persist_ok = false;
                report.warnings.push(format!("backfill: failed to rewrite events.ndjson: {}", e));
            }
        } else if updated && has_events_warn {
            persist_ok = false;
            report.warnings.push("backfill: skipped events.ndjson rewrite due to malformed existing lines".to_string());
        }
        if !had_err && persist_ok {
            cursor.parser_version = PARSER_VERSION;
            cursor.daily_templates_hash = daily_hash;
        }
    }

    for (session, dir) in &sessions {
        if cursor.sessions.get(session).map(|s| s.sealed).unwrap_or(false) {
            continue;
        }
        let dir_rd = match fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) => {
                report.warnings.push(format!("cannot read session dir {}: {}", session, e));
                continue;
            }
        };
        cursor.sessions.entry(session.clone()).or_default();
        if let Some(build) = session.rsplit('_').next() {
            if is_valid_version(build) {
                cursor.game_version = Some(build.to_string());
            }
        }
        report.sessions_processed += 1;
        let mut files: Vec<(String, PathBuf, &'static str)> = Vec::new();
        for e in dir_rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(kind) = file_kind(&name) {
                files.push((name, e.path(), kind));
            }
        }
        // Deterministic order: notifications first (tz anchor), then the rest.
        let order = |k: &str| match k {
            "notifications" => 0,
            "application" => 1,
            "network" => 2,
            _ => 3,
        };
        files.sort_by_key(|(_, _, k)| order(k));

        let mut session_had_err = false;
        for (fname, fpath, kind) in &files {
            let key = format!("{}/{}", session, fname);
            let (base, data, mut last_ts, base_line) = {
                let fc = cursor.files.entry(key.clone()).or_default();
                match read_file_delta(fpath, fc) {
                    Ok(Some((b, d))) => {
                        let bl = if b == 0 {
                            Some(0)
                        } else if fc.line_no > 0 {
                            Some(fc.line_no)
                        } else {
                            None
                        };
                        (b, d, fc.last_ts, bl)
                    }
                    Ok(None) => continue,
                    Err(e) => {
                        session_had_err = true;
                        report.warnings.push(format!("skipping {}: {}", key, e));
                        continue;
                    }
                }
            };
            let tz = cursor
                .sessions
                .get(session)
                .and_then(|s| s.tz_correction)
                .unwrap_or_else(|| cfg.default_tz_correction());
            let new_events: Vec<Event>;
            let (consumed, file_errs, file_details, file_unrec, file_unrec_details) = match *kind {
                "notifications" => {
                    let out = parser::parse_notifications_with_dailies_from_line(
                        session,
                        fname,
                        base,
                        base_line,
                        &data,
                        tz,
                        meta.daily_templates(),
                    );
                    if let Some(anchor) = out.tz_anchor {
                        cursor.sessions.entry(session.clone()).or_default().tz_correction = Some(anchor);
                    }
                    new_events = out.events;
                    (out.consumed, out.parse_errors, out.error_details, 0u64, Vec::new())
                }
                "application" => {
                    let (mut pending, mut seen) = {
                        let sc = cursor.sessions.get(session).cloned().unwrap_or_default();
                        (
                            sc.pending.clone(),
                            sc.seen_short_ids.iter().cloned().collect::<HashSet<String>>(),
                        )
                    };
                    let out = parser::parse_application_from_line(
                        session,
                        fname,
                        base,
                        base_line,
                        &data,
                        tz,
                        &mut pending,
                        &mut seen,
                    );
                    let sc = cursor.sessions.entry(session.clone()).or_default();
                    sc.pending = pending;
                    sc.seen_short_ids = seen.into_iter().collect();
                    new_events = out.events;
                    (
                        out.consumed,
                        out.parse_errors,
                        out.error_details,
                        out.unrecognized_lines,
                        out.unrecognized_line_details,
                    )
                }
                "network" => {
                    let out = parser::parse_network_from_line(session, fname, base, base_line, &data, tz);
                    new_events = out.events;
                    (
                        out.consumed,
                        out.parse_errors,
                        out.error_details,
                        out.unrecognized_lines,
                        out.unrecognized_line_details,
                    )
                }
                _ => {
                    let out = parser::parse_output_from_line(
                        session,
                        fname,
                        base,
                        base_line,
                        &data,
                        tz,
                        &mut level_max,
                        &mut last_ts,
                    );
                    new_events = out.events;
                    (out.consumed, out.parse_errors, out.error_details, 0u64, Vec::new())
                }
            };
            if file_errs > 0 {
                cursor.parse_errors += file_errs;
                *cursor.parse_errors_by_kind.entry((*kind).to_string()).or_default() += file_errs;
                for d in file_details {
                    parser::record_error_detail(&mut cursor.parse_error_details, d);
                }
            }
            if file_unrec > 0 {
                cursor.unrecognized_lines += file_unrec;
                for d in file_unrec_details {
                    parser::record_error_detail(&mut cursor.unrecognized_line_details, d);
                }
            }
            let fc = cursor.files.get_mut(&key).unwrap();
            fc.offset = base + consumed as u64;
            fc.last_ts = last_ts;
            if let Some(bl) = base_line {
                let consumed_lines = data[..consumed].iter().filter(|&&b| b == b'\n').count() as u64;
                fc.line_no = bl + consumed_lines;
            }
            let mut batch: Vec<Event> = Vec::new();
            for e in new_events {
                if known.insert(e.id.clone()) {
                    *report.by_kind.entry(e.kind.clone()).or_default() += 1;
                    report.new_events += 1;
                    if e.kind == "raid.started" {
                        new_raid_starts.push(e.clone());
                    }
                    batch.push(e);
                }
            }
            if !batch.is_empty() {
                append_events(&cfg.data_dir, &batch).map_err(|e| e.to_string())?;
            }
        }
        if !session_had_err && newest.as_deref() != Some(session.as_str()) {
            cursor.sessions.get_mut(session).unwrap().sealed = true;
        }
    }

    cursor.level_max = level_max;
    cursor.last_digest_utc = Some(timeutil::iso(timeutil::now()));
    report.parse_errors = cursor.parse_errors;
    report.parse_errors_by_kind = cursor.parse_errors_by_kind.clone();
    report.parse_error_details = cursor.parse_error_details.clone();
    report.unrecognized_lines = cursor.unrecognized_lines;
    report.unrecognized_line_details = cursor.unrecognized_line_details.clone();
    report.total_events = known.len();
    save_cursor(&cfg.data_dir, &cursor).map_err(|e| e.to_string())?;

    let events = load_events(&cfg.data_dir);
    let (manual, manual_warn) = load_manual_with_warning(&cfg.data_dir);
    if let Some(w) = manual_warn {
        report.warnings.push(w);
    }
    let anchors = Anchors::load(&cfg.data_dir);
    let candidates = crate::meta::load_quest_candidates(&cfg.data_dir);
    // v2.31: stored raid plans ride into the build (outcome side is
    // derived there); plans for raids first ingested by THIS run are
    // captured from the built snapshot's quest list, persisted, and
    // the snapshot is rebuilt once so a just-finished raid already
    // shows its plan-vs-outcome.
    let mut raid_plans = load_raid_plans(&cfg.data_dir);
    let mut snap = build_snapshot_full_for_build(
        &events,
        &manual,
        &meta,
        &cursor,
        &anchors,
        &candidates.candidates,
        &raid_plans,
        build_version,
    );
    if !new_raid_starts.is_empty() {
        let snap_quests: Vec<Value> = snap
            .get("quests")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let captured = capture_raid_plans(
            &cfg.data_dir,
            &events,
            &snap_quests,
            &new_raid_starts,
            &mut raid_plans,
        );
        if captured > 0 {
            report.raid_plans_captured = captured;
            if let Err(e) = save_raid_plans(&cfg.data_dir, &raid_plans) {
                report
                    .warnings
                    .push(format!("raid plans: failed to persist: {}", e));
            } else {
                snap = build_snapshot_full_for_build(
                    &events,
                    &manual,
                    &meta,
                    &cursor,
                    &anchors,
                    &candidates.candidates,
                    &raid_plans,
                    build_version,
                );
            }
        }
    }
    write_snapshot(&cfg.data_dir, &snap).map_err(|e| e.to_string())?;
    Ok(report)
}

pub fn read_prefix(path: &Path, n: usize) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut f = fs::File::open(path)?;
    let mut buf = vec![0u8; n];
    let read = f.read(&mut buf)?;
    buf.truncate(read);
    Ok(buf)
}

fn read_file_delta(path: &Path, fc: &mut FileCursor) -> std::io::Result<Option<(u64, Vec<u8>)>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = fs::File::open(path)?;
    let meta = f.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let len = meta.len();
    if len == 0 {
        if fc.offset > 0 {
            fc.offset = 0;
            fc.header_hash.clear();
            fc.last_ts = None;
            fc.line_no = 0;
        }
        return Ok(None);
    }
    let want = len.min(256) as usize;
    let mut head = vec![0u8; want];
    let mut got = 0usize;
    while got < want {
        let n = f.read(&mut head[got..])?;
        if n == 0 {
            break;
        }
        got += n;
    }
    head.truncate(got);
    if head.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "empty read on non-empty file",
        ));
    }
    let hh = header_hash(&head);
    let mut base = fc.offset;
    let mut reset_last_ts = false;
    if len < base || (base > 0 && !fc.header_hash.is_empty() && fc.header_hash != hh) {
        base = 0; // truncated/rotated or replaced
        reset_last_ts = true;
    }
    if len == base {
        fc.header_hash = hh;
        return Ok(None);
    }
    f.seek(SeekFrom::Start(base))?;
    let mut data = Vec::new();
    f.read_to_end(&mut data)?;
    if data.is_empty() {
        return Ok(None);
    }
    // Only mutate cursor after all I/O succeeded.
    fc.header_hash = hh;
    fc.offset = base;
    if reset_last_ts {
        fc.last_ts = None;
        fc.line_no = 0;
    }
    Ok(Some((base, data)))
}

// ---------- snapshot ----------

/// Resolve the running build identity (short lowercase commit SHA) matching
/// the updater's `version.txt` / release body line 1 format.
pub fn current_build_version() -> Option<String> {
    let app_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    crate::update::current_build_version(&app_dir)
}

/// Normalize a build stamp for comparison (trimmed lowercase short SHA).
pub fn normalize_build_stamp(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(crate::update::short_sha(trimmed).to_ascii_lowercase())
}

/// Return true when `snap` is missing/corrupt, unstamped (legacy), or stamped
/// by a different build than `current_build`.
pub fn snapshot_is_stale(snap: &Value, current_build: Option<&str>) -> bool {
    if snap.get("v").is_none() {
        return true;
    }
    let snap_build = snap
        .get("build_version")
        .and_then(|v| v.as_str())
        .and_then(normalize_build_stamp);
    let cur_build = current_build.and_then(normalize_build_stamp);
    match (snap_build, cur_build) {
        (Some(s), Some(c)) => s != c,
        _ => true,
    }
}

pub fn write_snapshot(data_dir: &Path, snap: &Value) -> std::io::Result<()> {
    atomic_write(&data_dir.join("snapshot.json"), &serde_json::to_vec(snap).unwrap())
}

pub fn load_snapshot(data_dir: &Path) -> Value {
    fs::read(data_dir.join("snapshot.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| json!({}))
}

struct QuestAcc {
    log_state: Option<String>, // started->active / failed / finished
    log_ts: i64,
    first_started_ts: Option<i64>,
    trader: Option<String>,
}

/// Invert the prerequisite graph (`requires` + override `next`) into
/// `quest_key -> (transitive_unlock_count, immediate_next_name)`.
/// Cycle-safe via BFS with a visited set.
pub fn compute_unlock_graph(meta: &Meta) -> HashMap<String, (usize, Option<String>)> {
    let resolve_node = |raw: &str| -> String {
        if parser::is_24hex(raw) {
            raw.to_string()
        } else if let Some(id) = meta.id_for_slug(raw) {
            id
        } else {
            raw.to_string()
        }
    };

    // Pass 1: collect canonical display names (user_overrides > meta > overrides).
    let mut names: HashMap<String, String> = HashMap::new();
    for (slug, qm) in meta.all_overrides() {
        if !qm.name.is_empty() {
            names.insert(resolve_node(slug), qm.name.clone());
        }
    }
    for (qid, qm) in meta.all_quests() {
        if !qm.name.is_empty() {
            names.insert(qid.clone(), qm.name.clone());
        }
    }
    for (key, qm) in meta.all_user_overrides() {
        if !qm.name.is_empty() {
            names.insert(resolve_node(key), qm.name.clone());
        }
    }

    // Pass 2: build forward adjacency map (prereq -> downstream quests).
    let mut adj: HashMap<String, HashSet<String>> = HashMap::new();
    for (qid, qm) in meta.all_quests() {
        for req in &qm.requires {
            let from = resolve_node(req);
            if from != *qid {
                adj.entry(from).or_default().insert(qid.clone());
            }
        }
        if let Some(nxt) = &qm.next {
            let to = resolve_node(nxt);
            if to != *qid && names.contains_key(&to) {
                adj.entry(qid.clone()).or_default().insert(to);
            }
        }
    }
    for (slug, qm) in meta.all_overrides() {
        let node = resolve_node(slug);
        for req in &qm.requires {
            let from = resolve_node(req);
            if from != node {
                adj.entry(from).or_default().insert(node.clone());
            }
        }
        if let Some(nxt) = &qm.next {
            let to = resolve_node(nxt);
            if to != node && names.contains_key(&to) {
                adj.entry(node.clone()).or_default().insert(to);
            }
        }
    }

    // BFS transitive downstream count per node (cycle-safe, excludes self).
    let mut counts: HashMap<String, usize> = HashMap::new();
    for start in adj.keys() {
        let mut visited: HashSet<&str> = HashSet::new();
        let mut queue: VecDeque<&str> = VecDeque::new();
        visited.insert(start.as_str());
        queue.push_back(start.as_str());
        while let Some(cur) = queue.pop_front() {
            if let Some(kids) = adj.get(cur) {
                for k in kids {
                    if visited.insert(k.as_str()) {
                        queue.push_back(k.as_str());
                    }
                }
            }
        }
        counts.insert(start.clone(), visited.len().saturating_sub(1));
    }

    // Pick immediate next_name deterministically: highest transitive unlocks desc, then name asc.
    let mut out: HashMap<String, (usize, Option<String>)> = HashMap::new();
    for (node, kids) in &adj {
        let count = counts.get(node).copied().unwrap_or(0);
        let mut children: Vec<(&str, usize)> = kids
            .iter()
            .filter_map(|cid| {
                let cname = names.get(cid)?.as_str();
                if cname.is_empty() {
                    return None;
                }
                let u = counts.get(cid).copied().unwrap_or(0);
                Some((cname, u))
            })
            .collect();
        children.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let next_name = children.first().map(|(n, _)| (*n).to_string());
        out.insert(node.clone(), (count, next_name));
    }
    out
}

/// v2.6 identity inference: one structurally inferred candidate identity for
/// an unidentified quest, with the chain evidence that produced it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct InferredCandidate {
    pub quest_id: String,
    pub name: String,
    pub candidate_quest_id: String,
    pub source_quest_id: String,
    pub source_name: String,
    pub reason: String,
    /// True when the source quest's completion is known to precede this
    /// quest's first start (the pickup-sequence signal). Only timed
    /// candidates are eligible to become proposals.
    pub timed: bool,
}

/// Infer identities for unidentified quests from the chain graph (`requires`
/// + `next` edges, resolved exactly like `compute_unlock_graph`) plus log
/// timing. A known quest Y is a candidate for unidentified quest U when:
///
/// - Y is a direct successor of a quest X the player has completed, and
/// - Y is NOT in the player's quest list at all — never started, completed,
///   or failed under its own id (elimination) — and
/// - Y has a known name, and its trader matches U's trader when both known,
///   and the (U, Y) pair was not previously rejected.
///
/// The reason string cites the unlock edge; when X's completion timestamp is
/// at or before U's first start, it also cites the pickup order. A proposal
/// is emitted ONLY under the same strict 1-and-1 discipline as capture
/// proposals: exactly one unidentified quest for the trader AND exactly one
/// distinct candidate name for it. Otherwise candidates are returned as an
/// unproposed pick list. Inference never applies a mapping by itself — the
/// UI routes confirms through the existing user-overrides confirm path.
pub fn compute_identity_inference(
    unidentified: &[(String, Option<String>, Option<i64>)],
    quest_states: &HashMap<String, String>,
    completed_ts: &HashMap<String, i64>,
    meta: &Meta,
    rejections: &[QuestRejection],
) -> (
    HashMap<String, InferredCandidate>,
    HashMap<String, Vec<InferredCandidate>>,
) {
    let resolve_node = |raw: &str| -> String {
        if parser::is_24hex(raw) {
            raw.to_string()
        } else if let Some(id) = meta.id_for_slug(raw) {
            id
        } else {
            raw.to_string()
        }
    };

    // Canonical names + traders per node id (overrides, then meta, then user).
    let mut names: HashMap<String, String> = HashMap::new();
    let mut traders: HashMap<String, String> = HashMap::new();
    for (slug, qm) in meta.all_overrides() {
        let node = resolve_node(slug);
        if !qm.name.is_empty() {
            names.insert(node.clone(), qm.name.clone());
        }
        if let Some(t) = &qm.trader {
            traders.insert(node, t.clone());
        }
    }
    for (qid, qm) in meta.all_quests() {
        if !qm.name.is_empty() {
            names.insert(qid.clone(), qm.name.clone());
        }
        if let Some(t) = &qm.trader {
            traders.insert(qid.clone(), t.clone());
        }
    }
    for (key, qm) in meta.all_user_overrides() {
        let node = resolve_node(key);
        if !qm.name.is_empty() {
            names.insert(node.clone(), qm.name.clone());
        }
        if let Some(t) = &qm.trader {
            traders.insert(node, t.clone());
        }
    }

    // Forward adjacency (prereq -> successors), mirroring compute_unlock_graph.
    let mut adj: HashMap<String, HashSet<String>> = HashMap::new();
    for (qid, qm) in meta.all_quests() {
        for req in &qm.requires {
            let from = resolve_node(req);
            if from != *qid {
                adj.entry(from).or_default().insert(qid.clone());
            }
        }
        if let Some(nxt) = &qm.next {
            let to = resolve_node(nxt);
            if to != *qid && names.contains_key(&to) {
                adj.entry(qid.clone()).or_default().insert(to);
            }
        }
    }
    for (slug, qm) in meta.all_overrides() {
        let node = resolve_node(slug);
        for req in &qm.requires {
            let from = resolve_node(req);
            if from != node {
                adj.entry(from).or_default().insert(node.clone());
            }
        }
        if let Some(nxt) = &qm.next {
            let to = resolve_node(nxt);
            if to != node && names.contains_key(&to) {
                adj.entry(node).or_default().insert(to);
            }
        }
    }

    // Completed quest ids in sorted order so candidate sources are stable.
    let mut completed_sorted: Vec<&str> = quest_states
        .iter()
        .filter(|(_, s)| s.as_str() == "completed")
        .map(|(k, _)| k.as_str())
        .collect();
    completed_sorted.sort_unstable();

    // Raw candidates per unidentified quest.
    let mut raw: HashMap<String, Vec<InferredCandidate>> = HashMap::new();
    for (uid, utrader, started_ts) in unidentified {
        let mut cands: Vec<InferredCandidate> = Vec::new();
        let mut seen_names: HashSet<String> = HashSet::new();
        for x in &completed_sorted {
            let Some(succs) = adj.get(*x) else { continue };
            let mut succ_sorted: Vec<&String> = succs.iter().collect();
            succ_sorted.sort();
            for y in succ_sorted {
                if quest_states.contains_key(y) {
                    continue; // elimination: already bound to a state under its own id
                }
                let Some(yname) = names.get(y) else { continue };
                if yname.is_empty() {
                    continue;
                }
                if let (Some(ut), Some(yt)) = (utrader, traders.get(y)) {
                    if !ut.eq_ignore_ascii_case(yt) {
                        continue;
                    }
                }
                if is_pair_rejected(rejections, uid, yname) {
                    continue;
                }
                // Causal order: a quest unlocked BY X cannot have been
                // started before X was completed. When both timestamps are
                // known and the start predates the completion, the edge
                // cannot explain this pickup — skip it. (Live case: the
                // Therapist ghost finished minutes BEFORE Supply Plans, so
                // Supply Plans' successor Dangerous Road is not the ghost.)
                if let (Some(cts), Some(sts)) = (completed_ts.get(*x), started_ts) {
                    if *sts < *cts {
                        continue;
                    }
                }
                let xname = names.get(*x).cloned().unwrap_or_else(|| x.to_string());
                let timed = match (completed_ts.get(*x), started_ts) {
                    (Some(cts), Some(sts)) => *cts <= *sts,
                    _ => false,
                };
                let reason = if timed {
                    format!(
                        "Unlocked by {xname}, which you completed before picking this up"
                    )
                } else {
                    format!("Unlocked by {xname}, which you have completed")
                };
                let cand = InferredCandidate {
                    quest_id: uid.clone(),
                    name: yname.clone(),
                    candidate_quest_id: y.clone(),
                    source_quest_id: x.to_string(),
                    source_name: xname,
                    reason,
                    timed,
                };
                // Dedupe by normalized name; a timed instance replaces an
                // untimed one for the same name (stronger evidence wins).
                let norm = normalize_quest_name(yname);
                if seen_names.insert(norm.clone()) {
                    cands.push(cand);
                } else if cand.timed {
                    if let Some(existing) =
                        cands.iter_mut().find(|c| normalize_quest_name(&c.name) == norm)
                    {
                        if !existing.timed {
                            *existing = cand;
                        }
                    }
                }
            }
        }
        cands.sort_by(|a, b| a.name.cmp(&b.name));
        if !cands.is_empty() {
            raw.insert(uid.clone(), cands);
        }
    }

    // Strict 1-and-1 per trader, mirroring compute_quest_proposals.
    let mut proposals: HashMap<String, InferredCandidate> = HashMap::new();
    let mut lists: HashMap<String, Vec<InferredCandidate>> = HashMap::new();
    let mut by_trader: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (uid, utrader, _) in unidentified {
        if let Some(t) = utrader.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            by_trader
                .entry(t.to_ascii_lowercase())
                .or_default()
                .push(uid.clone());
        }
    }
    for uids in by_trader.values() {
        if uids.len() == 1 {
            let uid = &uids[0];
            if let Some(cands) = raw.get(uid) {
                let distinct: HashSet<String> =
                    cands.iter().map(|c| normalize_quest_name(&c.name)).collect();
                // Proposals require the pickup-sequence signal: without a
                // known completion-before-start ordering, a unique frontier
                // candidate is only a coincidence of the current frontier
                // (real-data leave-one-out showed untimed pools mislead).
                if distinct.len() == 1 && cands[0].timed {
                    proposals.insert(uid.clone(), cands[0].clone());
                    continue;
                }
            }
        }
        for uid in uids {
            if let Some(cands) = raw.get(uid) {
                lists.insert(uid.clone(), cands.clone());
            }
        }
    }
    // Unidentified quests without a trader keep their raw candidate lists.
    for (uid, cands) in &raw {
        if !proposals.contains_key(uid) && !lists.contains_key(uid) {
            lists.insert(uid.clone(), cands.clone());
        }
    }
    (proposals, lists)
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct QuestProposal {
    pub quest_id: String,
    pub trader: String,
    pub name: String,
    pub raw_ocr: String,
    pub seen_utc: String,
    pub screen: String,
}

fn candidate_rank_cmp(a: &QuestCandidate, b: &QuestCandidate) -> std::cmp::Ordering {
    let a_detail = a.screen.eq_ignore_ascii_case("TASK_DETAIL");
    let b_detail = b.screen.eq_ignore_ascii_case("TASK_DETAIL");
    b_detail
        .cmp(&a_detail)
        .then_with(|| {
            match (timeutil::parse_iso(&b.seen_utc), timeutil::parse_iso(&a.seen_utc)) {
                (Some(bt), Some(at)) => bt.cmp(&at),
                _ => b.seen_utc.cmp(&a.seen_utc),
            }
        })
        .then_with(|| a.name.cmp(&b.name))
}

/// v2.30.2: quest-name bindings across every identity source the app
/// trusts — dataset quests, shipped season overrides, and the owner's
/// confirmed user overrides — as normalized name -> bound quest ids.
/// Override keys are slugs or 24-hex ids; resolve them to node ids
/// exactly like compute_identity_inference does (24-hex stays as-is, a
/// slug resolves through the dataset, anything else keeps its raw key).
fn quest_name_bindings(meta: &Meta) -> HashMap<String, HashSet<String>> {
    let resolve_node = |raw: &str| -> String {
        if parser::is_24hex(raw) {
            raw.to_string()
        } else if let Some(id) = meta.id_for_slug(raw) {
            id
        } else {
            raw.to_string()
        }
    };
    let mut out: HashMap<String, HashSet<String>> = HashMap::new();
    let mut bind = |bindings: &mut HashMap<String, HashSet<String>>, id: &str, name: &str| {
        if name.is_empty() {
            return;
        }
        let norm = normalize_quest_name(name);
        if !norm.is_empty() {
            bindings.entry(norm).or_default().insert(id.to_string());
        }
    };
    for (qid, qm) in meta.all_quests() {
        bind(&mut out, qid, &qm.name);
    }
    for (key, qm) in meta.all_overrides() {
        let node = resolve_node(key);
        bind(&mut out, &node, &qm.name);
    }
    for (key, qm) in meta.all_user_overrides() {
        let node = resolve_node(key);
        bind(&mut out, &node, &qm.name);
    }
    out
}

/// True when `name` is already bound to a quest id OTHER than
/// `quest_id`. A name bound only to `quest_id` itself (re-confirming
/// its own name) is not blocked.
fn name_bound_elsewhere(
    bindings: &HashMap<String, HashSet<String>>,
    quest_id: &str,
    name: &str,
) -> bool {
    let norm = normalize_quest_name(name);
    if norm.is_empty() {
        return false;
    }
    match bindings.get(&norm) {
        Some(ids) => ids.iter().any(|id| id != quest_id),
        None => false,
    }
}

/// Compute proposals and unproposed candidates per unidentified quest key.
/// Strict 1-and-1 rule per trader (case-insensitive):
/// - Auto-propose ONLY when exactly 1 unidentified quest has that trader
///   AND exactly 1 unmapped name candidate exists for that same trader,
///   AND that (quest_id, name) pair is NOT rejected.
/// - In every other case (multiple unknowns, multiple candidates, or
///   missing trader), emit NO proposal and surface non-rejected unmapped
///   candidates for that trader under each unidentified quest.
/// - v2.30.2: a candidate name already bound to a DIFFERENT quest id
///   (in the dataset, season overrides, or user overrides) is never
///   proposed or listed for this quest — confirming it would bind one
///   name to two ids. A name bound only to this quest itself stays
///   eligible.
pub fn compute_quest_proposals(
    unidentified_quests: &[(String, Option<String>)],
    candidates: &[QuestCandidate],
    meta: &Meta,
    rejections: &[QuestRejection],
) -> (
    HashMap<String, QuestProposal>,
    HashMap<String, Vec<QuestCandidate>>,
    Vec<QuestProposal>,
) {
    let mut proposals_by_quest: HashMap<String, QuestProposal> = HashMap::new();
    let mut candidates_by_quest: HashMap<String, Vec<QuestCandidate>> = HashMap::new();
    let mut all_proposals: Vec<QuestProposal> = Vec::new();

    // Deduplicate unmapped candidates per trader by normalized name,
    // preferring TASK_DETAIL and then newest seen_utc. Names already
    // bound to another quest id are NOT dropped here: binding is
    // per-quest (a name bound only to the unidentified quest itself
    // stays eligible), so that filter runs per quest below via
    // name_bound_elsewhere.
    let bindings = quest_name_bindings(meta);
    let mut cands_by_trader: HashMap<String, HashMap<String, QuestCandidate>> = HashMap::new();
    for c in candidates {
        if c.known || c.name.trim().is_empty() {
            continue;
        }
        let trader_key = c.trader.trim().to_ascii_lowercase();
        if trader_key.is_empty() {
            continue;
        }
        let norm_name = normalize_quest_name(&c.name);
        if norm_name.is_empty() {
            continue;
        }
        let slot = cands_by_trader.entry(trader_key).or_default();
        match slot.get(&norm_name) {
            Some(existing) if candidate_rank_cmp(c, existing) != std::cmp::Ordering::Less => {}
            _ => {
                slot.insert(norm_name, c.clone());
            }
        }
    }

    // Group unidentified quests by lowercase trader name (skipping missing/empty trader).
    let mut unknowns_by_trader: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (q_id, trader_opt) in unidentified_quests {
        let Some(trader) = trader_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        unknowns_by_trader
            .entry(trader.to_ascii_lowercase())
            .or_default()
            .push(q_id.clone());
    }

    for (trader_key, unknowns) in unknowns_by_trader {
        let Some(cand_map) = cands_by_trader.get(&trader_key) else {
            continue;
        };
        if cand_map.is_empty() {
            continue;
        }
        let mut cands: Vec<QuestCandidate> = cand_map.values().cloned().collect();
        cands.sort_by(candidate_rank_cmp);

        if unknowns.len() == 1 && cands.len() == 1 {
            let q_id = &unknowns[0];
            let cand = &cands[0];
            if !is_pair_rejected(rejections, q_id, &cand.name)
                && !name_bound_elsewhere(&bindings, q_id, &cand.name)
            {
                let proposal = QuestProposal {
                    quest_id: q_id.clone(),
                    trader: cand.trader.clone(),
                    name: cand.name.clone(),
                    raw_ocr: cand.raw_ocr.clone(),
                    seen_utc: cand.seen_utc.clone(),
                    screen: cand.screen.clone(),
                };
                proposals_by_quest.insert(q_id.clone(), proposal.clone());
                all_proposals.push(proposal);
            }
        } else {
            for q_id in unknowns {
                let filtered: Vec<QuestCandidate> = cands
                    .iter()
                    .filter(|c| {
                        !is_pair_rejected(rejections, &q_id, &c.name)
                            && !name_bound_elsewhere(&bindings, &q_id, &c.name)
                    })
                    .cloned()
                    .collect();
                if !filtered.is_empty() {
                    candidates_by_quest.insert(q_id, filtered);
                }
            }
        }
    }

    (proposals_by_quest, candidates_by_quest, all_proposals)
}

/// v2.18: max-dominant map importance. The map's highest ready-quest
/// leverage counts in full; each remaining ready quest is discounted by
/// gamma^rank (gamma = 0.65, the leverage model's gamma), so one
/// breakpoint quest outweighs a pile of filler quests while depth still
/// separates near-equals. Rounded to 0.1 for stable, comparable output.
/// Mirrored by mapImportance() in ui/app.js — keep the two in sync.
pub fn map_importance(levs: &[f64]) -> f64 {
    let mut sorted: Vec<f64> = levs.iter().copied().filter(|v| v.is_finite()).collect();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let mut score = 0.0;
    let mut w = 1.0;
    for v in sorted {
        score += v * w;
        w *= 0.65;
    }
    (score * 10.0).round() / 10.0
}

/// v2.29.3: display names for the dataset's bot-role target keys
/// (obj_struct `targets`). The dataset ships raw role ids
/// (assaultGroup, bossKnight, followerBigPipe, …) and the digest
/// used to join them verbatim — "Kill assaultGroup/Marksman/Savage
/// ×5" in the owner's own screenshot. Names here come only from
/// sources the repo already carries: the SPT global locale's
/// QuestCondition/Elimination/Kill BotRole + Target entries (the
/// same locale fetch_meta resolves quest-item names from) and the
/// dataset's own objective wordings in tarkov-meta.json (Stray Dogs
/// names Knight / Big Pipe / Birdeye; Wet Job - Part 1 and The
/// Tarkov Shooter - Part 1 call the assaultGroup/Marksman/Savage
/// set "Scavs"; The Cleaner names the Black Division; Indisputable
/// Authority names the Minotaur). A token with no entry here is NOT
/// guessed at — the digest falls back to the objective's own
/// wording (see build_quest_digest).
fn target_display_name(token: &str) -> Option<&'static str> {
    Some(match token {
        // Scav family — the standard kill-Scavs condition set.
        "assaultGroup" | "Savage" | "Marksman" => "Scavs",
        "bossBoarSniper" => "Sniper Scavs",
        // PMC-likes.
        "Bear" => "BEAR operatives",
        "ExUsec" | "exUsecFree" => "Rogues",
        "PmcBot" => "Raiders",
        "blackDivision" | "pmcBotBlackDiv" => "Black Division",
        // The Goons (Stray Dogs names all three).
        "bossKnight" => "Knight",
        "followerBigPipe" => "Big Pipe",
        "followerBirdEye" => "Birdeye",
        // Bosses (locale BotRole names / dataset wordings).
        "bossBully" | "bossBullyBlackDiv" => "Reshala",
        "bossGluhar" => "Glukhar",
        "bossKilla" => "Killa",
        "bossKojaniy" => "Shturman",
        "bossSanitar" => "Sanitar",
        "bossTagilla" => "Tagilla",
        "bossBoar" => "Kaban",
        "bossKolontay" => "Kollontay",
        "bossPartisan" => "Partisan",
        "bossZryachiy" => "Zryachiy",
        "bossWedge" | "bossWedgeLab" => "The Wedge",
        // The Labyrinth's Minotaur (Indisputable Authority).
        "bossTagillaAgro" => "the Minotaur",
        "bossKillaAgro" | "tagillaHelperAgro" => "the Minotaur's guards",
        // Boss guards (dataset wordings: "Reshala's guards",
        // "Kaban's or Kollontay's guards", "any Scav Boss guards").
        "followerBully" | "followerBullyBlackDiv" => "Reshala's guards",
        "followerGluharAssault" | "followerGluharScout" | "followerGluharSecurity"
        | "followerGluharSnipe" => "Glukhar's guards",
        "followerKojaniy" => "Shturman's guards",
        "followerSanitar" => "Sanitar's guards",
        "followerBoar" | "followerBoarClose1" | "followerBoarClose2" => "Kaban's guards",
        "followerKolontayAssault" | "followerKolontaySecurity" => "Kollontay's guards",
        "followerWedgeLab" => "The Wedge's squad",
        // Cultists (locale BotRole naming).
        "sectantPriest" => "Cultist Priest",
        "sectantWarrior" => "Cultist Warrior",
        _ => return None,
    })
}

/// v2.25B: one-line action digest for a quest, built ONLY from the
/// structured objective fields fetch_meta extracted (type, item,
/// count, FIR, zone name where upstream provides one, targets,
/// weapon family, transit flag). Nothing is invented: a zone is named
/// only when the dataset carries a zone name; counts come from the
/// objective count; a find+hand-in pair for the same items collapses
/// to the find (the hand-over is the turn-in). Required objectives
/// first, then optional; at most two distinct actions are shown, with
/// a `+N more` tail when the quest has more. Empty string when no
/// objective yields a structured part — the client then falls back to
/// shortened objective text.
/// v2.29.3: shoot targets resolve through target_display_name; a
/// token with no display name (or a long any-of pool) falls back to
/// the dataset's own objective wording for that objective —
/// objective_texts[i] pairs with objs[i] (fetch_meta appends both
/// in the same pass). A raw bot-role key never reaches the digest.
/// v2.30: may a zone string print in a digest? obj_struct zones
/// are dataset IDs (`Killnewoil`, `quest_zone_hide_2st_mech`, …)
/// and v2.27 established no zone display-name source exists, so
/// the digest used to append them raw ("Visit
/// NosQuests_5_Flaer"). Only a string that already reads as a
/// human name (multi-word, no underscores, no digits) may print;
/// anything else is stripped — a raw zone ID never reaches the
/// digest.
fn digest_zone_name(z: &str) -> Option<&str> {
    let z = z.trim();
    if z.contains(' ')
        && !z.contains('_')
        && !z.chars().any(|c| c.is_ascii_digit())
    {
        Some(z)
    } else {
        None
    }
}

/// Canonical map name for objective/step map matching: folds
/// `Night Factory` -> `Factory` and `Ground Zero 21+` -> `Ground Zero`
/// so map-membership and off-map tagging match the app's map views.
pub fn canonical_map_name(m: &str) -> String {
    let t = m.trim();
    match t {
        "Night Factory" => "Factory".to_string(),
        "Ground Zero 21+" => "Ground Zero".to_string(),
        _ => t.to_string(),
    }
}

fn canonical_unique_maps(maps: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for m in maps {
        let c = canonical_map_name(m);
        if !c.is_empty() && !out.contains(&c) {
            out.push(c);
        }
    }
    out
}

/// Phase 2: annotate a quest's `steps` slice for a specific active map.
/// Steps belonging solely to other map(s) are NEVER dropped: they get
/// `off_map: true` and `map_tag` set to the joined canonical map name(s).
/// Steps with no map constraint (`maps: []`) or that include `active_map`
/// stay `off_map: false` with `map_tag: null`.
pub fn annotate_steps_for_map(steps: &[Value], active_map: &str) -> Vec<Value> {
    let active = canonical_map_name(active_map);
    steps
        .iter()
        .map(|s| {
            let mut out = s.clone();
            if let Some(obj) = out.as_object_mut() {
                let step_maps: Vec<String> = obj
                    .get("maps")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str())
                            .map(canonical_map_name)
                            .filter(|x| !x.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                let mut uniq: Vec<String> = Vec::new();
                for m in step_maps {
                    if !uniq.contains(&m) {
                        uniq.push(m);
                    }
                }
                let off_map = !active.is_empty()
                    && !uniq.is_empty()
                    && !uniq.iter().any(|m| m == &active);
                let map_tag = if off_map {
                    Value::String(uniq.join(", "))
                } else {
                    Value::Null
                };
                obj.insert("maps".into(), json!(uniq));
                obj.insert("off_map".into(), json!(off_map));
                obj.insert("map_tag".into(), map_tag);
            }
            out
        })
        .collect()
}

/// Phase 2: build the full ordered list of objective steps carrying
/// canonical per-step map membership and optional off-map tagging for
/// `active_map`. Never drops a step.
pub fn build_quest_steps(
    objs: &[ObjStruct],
    objective_texts: &[String],
    active_map: Option<&str>,
) -> Vec<Value> {
    let raw: Vec<Value> = objs
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let text = if (o.otype == "findItem" || o.otype == "giveItem")
                && o.items.len() > MEGA_ITEM_LIST_THRESHOLD
            {
                format_item_list_summary(o)
            } else {
                objective_texts
                    .get(i)
                    .map(|s| s.trim())
                    .unwrap_or("")
                    .to_string()
            };
            let maps = canonical_unique_maps(&o.maps);
            json!({
                "index": i,
                "type": o.otype,
                "text": text,
                "maps": maps,
                "count": o.count.max(1),
                "optional": o.optional,
                "off_map": false,
                "map_tag": Value::Null,
            })
        })
        .collect();
    match active_map {
        Some(am) if !am.trim().is_empty() => annotate_steps_for_map(&raw, am),
        _ => raw,
    }
}

/// Objectives enumerating more than this many alternative items collapse in
/// digests and collapsed objective lines to a shared category summary (or an
/// item-count fallback when no shared category is known).
const MEGA_ITEM_LIST_THRESHOLD: usize = 8;

fn format_item_list_summary(o: &ObjStruct) -> String {
    let count = o.count.max(1);
    let verb = if o.otype == "giveItem" {
        "Hand over"
    } else {
        "Find"
    };
    let mut text = if let Some(cat) = o
        .item_category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        format!("{} {}× any {}", verb, count, cat)
    } else {
        format!("{} {}× any of {} items", verb, count, o.items.len())
    };
    if o.fir {
        text.push_str(" (FiR)");
    }
    text
}

struct CollapsedPart {
    stem: String,
    verb: &'static str,
    text: String,
    count: i64,
    optional: bool,
    maps: Vec<String>,
    source_indices: Vec<usize>,
}

fn build_collapsed_parts(objs: &[ObjStruct], objective_texts: &[String]) -> Vec<CollapsedPart> {
    let mut parts: Vec<CollapsedPart> = Vec::new();
    let push_part = |stem: String,
                     verb: &'static str,
                     text: String,
                     optional: bool,
                     count: i64,
                     maps: Vec<String>,
                     src_idx: usize,
                     parts: &mut Vec<CollapsedPart>| {
        if let Some(p) = parts.iter_mut().find(|p| p.stem == stem && p.optional == optional) {
            p.count += count;
            if p.stem != "visit:locations" {
                p.text = text;
            }
            for m in maps {
                if !p.maps.contains(&m) {
                    p.maps.push(m);
                }
            }
            if !p.source_indices.contains(&src_idx) {
                p.source_indices.push(src_idx);
            }
        } else {
            parts.push(CollapsedPart {
                stem,
                verb,
                text,
                count,
                optional,
                maps,
                source_indices: vec![src_idx],
            });
        }
    };
    let find_items: Vec<&ObjStruct> = objs.iter().filter(|o| o.otype == "findItem").collect();
    for (oi, o) in objs.iter().enumerate() {
        let zone = o.zones.first().cloned();
        let o_maps = canonical_unique_maps(&o.maps);
        // v2.30: the printable form of the zone (None when the
        // dataset carries only a raw zone ID).
        let zone_name = zone.as_deref().and_then(digest_zone_name);
        match o.otype.as_str() {
            "findItem" | "giveItem" => {
                if o.items.is_empty() {
                    continue;
                }
                // A hand-in whose items are already covered by a
                // find objective adds no new action.
                if o.otype == "giveItem"
                    && find_items.iter().any(|f| f.items == o.items)
                {
                    continue;
                }
                let is_mega = o.items.len() > MEGA_ITEM_LIST_THRESHOLD;
                let text = if is_mega {
                    format_item_list_summary(o)
                } else {
                    let mut t = format!("{}× {}", o.count.max(1), o.items.join(" + "));
                    if o.fir {
                        t.push_str(" (FIR)");
                    }
                    t
                };
                let stem = if is_mega {
                    format!(
                        "item-cat:{}:{}:{}:{}",
                        o.otype,
                        o.item_category.as_deref().unwrap_or(""),
                        o.items.len(),
                        o.fir
                    )
                } else {
                    format!("item:{}", o.items.join("|"))
                };
                push_part(
                    stem,
                    if o.otype == "giveItem" { "hand_over" } else { "find" },
                    text,
                    o.optional,
                    0,
                    o_maps,
                    oi,
                    &mut parts,
                );
            }
            "findQuestItem" => {
                if let Some(qi) = &o.quest_item {
                    let mut text = format!("Obtain {}", qi);
                    if let Some(z) = zone_name {
                        text.push_str(&format!(" @ {}", z));
                    }
                    push_part(format!("qi:{}", qi), "obtain", text, o.optional, 0, o_maps, oi, &mut parts);
                } else {
                    // v2.30: an unresolved quest item (v2.27's
                    // unnamed templates) used to vanish from the
                    // digest entirely. Surface it as an unnamed-item
                    // line — present, honest, never invisible.
                    push_part(
                        "qi:unnamed".to_string(),
                        "obtain",
                        "Obtain quest item — name not published yet".to_string(),
                        o.optional,
                        0,
                        o_maps,
                        oi,
                        &mut parts,
                    );
                }
            }
            "giveQuestItem" => {
                // Alone (no findQuestItem for the same item) this is
                // a pure hand-over — a stash action, still worth a
                // digest line. Paired, the find part covers it.
                if let Some(qi) = &o.quest_item {
                    if !objs.iter().any(|x| x.otype == "findQuestItem" && x.quest_item.as_deref() == Some(qi.as_str())) {
                        push_part(format!("qi:{}", qi), "hand_over", format!("Hand over {}", qi), o.optional, 0, o_maps, oi, &mut parts);
                    }
                } else if !objs
                    .iter()
                    .any(|x| x.otype == "findQuestItem" && x.quest_item.is_none())
                {
                    push_part(
                        "qi:unnamed-give".to_string(),
                        "hand_over",
                        "Hand over quest item — name not published yet".to_string(),
                        o.optional,
                        0,
                        o_maps,
                        oi,
                        &mut parts,
                    );
                }
            }
            "shoot" => {
                let count = o.count.max(1);
                let mut suffix = String::new();
                if o.body.iter().any(|b| b == "Head") {
                    suffix.push_str(" (headshots)");
                }
                if let Some(w) = &o.weapon {
                    suffix.push_str(&format!(" · {}", w));
                }
                if let Some(z) = zone_name {
                    suffix.push_str(&format!(" @ {}", z));
                }
                let text = if o.targets.is_empty() {
                    format!("Kill targets ×{}{}", count, suffix)
                } else if o.targets.iter().any(|t| t == "AnyPmc") {
                    format!("Kill PMCs ×{}{}", count, suffix)
                } else if o.targets.iter().all(|t| t == "Any") {
                    format!("Kill any target ×{}{}", count, suffix)
                } else {
                    let mut names: Vec<&str> = Vec::new();
                    let mut resolved = true;
                    for t in &o.targets {
                        match target_display_name(t) {
                            Some(n) => {
                                if !names.contains(&n) {
                                    names.push(n);
                                }
                            }
                            None => {
                                resolved = false;
                                break;
                            }
                        }
                    }
                    if resolved && names.len() <= 3 {
                        format!("Kill {} ×{}{}", names.join("/"), count, suffix)
                    } else if let Some(wording) =
                        objective_texts.get(oi).map(|s| s.trim()).filter(|s| !s.is_empty())
                    {
                        wording.to_string()
                    } else {
                        format!("Kill targets ×{}{}", count, suffix)
                    }
                };
                push_part(format!("shoot:{}", text), "kill", text, o.optional, count, o_maps, oi, &mut parts);
            }
            "visit" => {
                let n = o.count.max(1);
                if let Some(z) = zone_name {
                    push_part(
                        format!("visit:{}", z),
                        "visit",
                        format!("Visit {}", z),
                        o.optional,
                        n,
                        o_maps,
                        oi,
                        &mut parts,
                    );
                } else if zone.is_some() {
                    // v2.30: raw dataset zone ID with no display name —
                    // fall back to objective wording; emit nothing if absent.
                    if let Some(wording) =
                        objective_texts.get(oi).map(|s| s.trim()).filter(|s| !s.is_empty())
                    {
                        push_part(
                            format!("visit-text:{}", wording),
                            "visit",
                            wording.to_string(),
                            o.optional,
                            n,
                            o_maps,
                            oi,
                            &mut parts,
                        );
                    }
                } else {
                    // Phase 2: duplicate multi-point visit objectives with no
                    // zone string collapse into one verb+count line so the
                    // count survives instead of vanishing.
                    let single_text = objective_texts
                        .get(oi)
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Visit location")
                        .to_string();
                    push_part(
                        "visit:locations".to_string(),
                        "visit",
                        single_text,
                        o.optional,
                        n,
                        o_maps,
                        oi,
                        &mut parts,
                    );
                }
            }
            "mark" => {
                if let Some(m) = &o.marker {
                    let n = o.count.max(1);
                    push_part(
                        format!("mark:{}", m),
                        "mark",
                        format!("Mark with {}", m),
                        o.optional,
                        n,
                        o_maps,
                        oi,
                        &mut parts,
                    );
                }
            }
            "plantItem" | "plantQuestItem" => {
                let item = o.items.first().cloned().or_else(|| o.quest_item.clone());
                if let Some(it) = item {
                    let n = o.count.max(1);
                    let mut text = format!("Plant {}", it);
                    if let Some(z) = zone_name {
                        text.push_str(&format!(" @ {}", z));
                    }
                    push_part(format!("plant:{}", it), "plant", text, o.optional, n, o_maps, oi, &mut parts);
                }
            }
            "extract" => {
                if o.transit {
                    let others: Vec<&str> = objs
                        .iter()
                        .filter(|x| x.otype == "extract" && !x.transit)
                        .flat_map(|x| x.maps.iter().map(|s| s.as_str()))
                        .collect::<std::collections::HashSet<&str>>()
                        .into_iter()
                        .collect();
                    let dep = o.maps.first().cloned().unwrap_or_default();
                    let text = if others.len() == 1 && !dep.is_empty() {
                        format!("Transit {} → {}", dep, others[0])
                    } else if !dep.is_empty() {
                        format!("Transit from {}", dep)
                    } else {
                        "Transit".to_string()
                    };
                    push_part("extract:transit".to_string(), "transit", text, o.optional, 0, o_maps, oi, &mut parts);
                } else if o.exit.is_some() {
                    push_part("extract:survive".to_string(), "extract", "Survive + extract".to_string(), o.optional, 0, o_maps, oi, &mut parts);
                } else {
                    push_part("extract".to_string(), "extract", "Extract".to_string(), o.optional, 0, o_maps, oi, &mut parts);
                }
            }
            "useItem" => {
                if let Some(it) = o.items.first() {
                    push_part(format!("use:{}", it), "use", format!("Use {}", it), o.optional, 0, o_maps, oi, &mut parts);
                }
            }
            "buildWeapon" => {
                if let Some(it) = o.items.first() {
                    push_part(format!("build:{}", it), "build", format!("Build {}", it), o.optional, 0, o_maps, oi, &mut parts);
                }
            }
            _ => {}
        }
    }
    parts
}

fn render_collapsed_part_text(p: &CollapsedPart) -> String {
    if p.stem == "visit:locations" && p.count > 1 {
        format!("Visit {} locations", p.count)
    } else if p.count > 1
        && (p.stem.starts_with("mark:")
            || p.stem.starts_with("plant:")
            || p.stem.starts_with("visit:"))
    {
        format!("{} ×{}", p.text, p.count)
    } else {
        p.text.clone()
    }
}

/// Phase 2: full list of collapsed verb+count objective lines (no truncation).
/// Preserves the summed count, optional flag, canonical map set, and source indices.
pub fn build_collapsed_objectives(objs: &[ObjStruct], objective_texts: &[String]) -> Vec<Value> {
    build_collapsed_parts(objs, objective_texts)
        .into_iter()
        .map(|p| {
            let text = render_collapsed_part_text(&p);
            json!({
                "verb": p.verb,
                "text": text,
                "count": p.count.max(1),
                "optional": p.optional,
                "maps": p.maps,
                "source_indices": p.source_indices,
            })
        })
        .collect()
}

pub fn build_quest_digest(objs: &[ObjStruct], objective_texts: &[String]) -> String {
    let rendered: Vec<(String, bool)> = build_collapsed_parts(objs, objective_texts)
        .into_iter()
        .map(|p| {
            let text = render_collapsed_part_text(&p);
            (text, p.optional)
        })
        .collect();
    let required: Vec<&String> = rendered.iter().filter(|(_, opt)| !opt).map(|(t, _)| t).collect();
    let optional: Vec<&String> = rendered.iter().filter(|(_, opt)| *opt).map(|(t, _)| t).collect();
    let mut shown: Vec<&String> = required.iter().take(2).cloned().collect();
    if shown.len() < 2 {
        shown.extend(optional.iter().take(2 - shown.len()).cloned());
    }
    let total = required.len() + optional.len();
    if shown.is_empty() {
        return String::new();
    }
    let mut out = shown
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" · ");
    if total > shown.len() {
        out.push_str(&format!(" · +{} more", total - shown.len()));
    }
    out
}

/// v2.25B: classify a MAPLESS quest from its objective structure.
/// Returns None when the quest has maps (not this classifier's job).
/// - "ridealong": at least one objective makes progress inside a
///   raid (find/hand over FIR items, kills, visits, marks, plants,
///   extracts, item use) — it rides along on any map's raid.
/// - "stash": structured objectives exist but none need a raid
///   (non-FIR hand-ins, quest-item hand-overs, weapon builds, sales,
///   trader/skill gates) — completable from stash/menus.
/// - "undocumented": no structured objectives at all (seasonal
///   quests whose objectives live only as override text, or not at
///   all) — shown in Stash/Menu with the Undocumented tag.
pub fn classify_mapless_quest(qm: &QuestMeta) -> Option<&'static str> {
    let has_map = qm.map.as_ref().map(|m| !m.trim().is_empty()).unwrap_or(false) || !qm.maps.is_empty();
    if has_map {
        return None;
    }
    if qm.obj_struct.is_empty() {
        return Some("undocumented");
    }
    const RAID_TYPES: &[&str] = &[
        "shoot",
        "visit",
        "mark",
        "plantItem",
        "plantQuestItem",
        "findQuestItem",
        "extract",
        "useItem",
    ];
    for o in &qm.obj_struct {
        if RAID_TYPES.contains(&o.otype.as_str()) {
            return Some("ridealong");
        }
        if (o.otype == "findItem" || o.otype == "giveItem") && o.fir {
            return Some("ridealong");
        }
    }
    Some("stash")
}

pub fn build_snapshot(events: &[Event], manual: &Manual, meta: &Meta, cursor: &Cursor) -> Value {
    build_snapshot_with_anchors(events, manual, meta, cursor, &Anchors::embedded_default())
}

pub fn build_snapshot_with_anchors(
    events: &[Event],
    manual: &Manual,
    meta: &Meta,
    cursor: &Cursor,
    anchors: &Anchors,
) -> Value {
    build_snapshot_full(events, manual, meta, cursor, anchors, &[])
}

pub fn build_snapshot_full(
    events: &[Event],
    manual: &Manual,
    meta: &Meta,
    cursor: &Cursor,
    anchors: &Anchors,
    candidates: &[QuestCandidate],
) -> Value {
    let build_ver = current_build_version();
    build_snapshot_full_for_build(
        events,
        manual,
        meta,
        cursor,
        anchors,
        candidates,
        &RaidPlanStore::default(),
        build_ver.as_deref(),
    )
}

pub fn build_snapshot_full_for_build(
    events: &[Event],
    manual: &Manual,
    meta: &Meta,
    cursor: &Cursor,
    anchors: &Anchors,
    candidates: &[QuestCandidate],
    raid_plans: &RaidPlanStore,
    build_version: Option<&str>,
) -> Value {
    let unlock_graph = compute_unlock_graph(meta);

    // Log-derived quest states (daily-template events are kept separate).
    let mut acc: HashMap<String, QuestAcc> = HashMap::new();
    let mut daily_events: Vec<&Event> = Vec::new();
    let mut mode: Option<String> = None;
    let mut level_log: Option<(i64, i64)> = None;
    let mut last_event_ts = 0i64;
    for e in events {
        last_event_ts = last_event_ts.max(e.ts);
        match e.kind.as_str() {
            "session.mode" => mode = e.data.get("mode").and_then(|v| v.as_str()).map(|s| s.to_string()),
            "level.observed" => {
                if let Some(lv) = e.data.get("level").and_then(|v| v.as_i64()) {
                    if lv > 0 {
                        level_log = match level_log {
                            Some((prev_lv, prev_ts)) if prev_ts > e.ts => Some((prev_lv, prev_ts)),
                            Some((prev_lv, prev_ts)) if prev_ts == e.ts => Some((prev_lv.max(lv), prev_ts)),
                            _ => Some((lv, e.ts)),
                        };
                    }
                }
            }
            "quest.started" | "quest.failed" | "quest.finished" => {
                if let Some(q) = e.data.get("quest").and_then(|v| v.as_str()) {
                    if meta.is_daily_template(q) {
                        daily_events.push(e);
                        continue;
                    }
                    let a = acc.entry(q.to_string()).or_insert(QuestAcc {
                        log_state: None,
                        log_ts: 0,
                        first_started_ts: None,
                        trader: None,
                    });
                    if e.kind == "quest.started" {
                        a.first_started_ts = Some(match a.first_started_ts {
                            Some(prev) => prev.min(e.ts),
                            None => e.ts,
                        });
                    }
                    if e.ts >= a.log_ts {
                        a.log_ts = e.ts;
                        a.log_state = Some(match e.kind.as_str() {
                            "quest.started" => "active",
                            "quest.failed" => "failed",
                            _ => "completed",
                        }.to_string());
                        if let Some(tr) = e.data.get("trader").and_then(|v| v.as_str()) {
                            a.trader = Some(tr.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Dailies as events: pair started/finished/failed chronologically per (template, trader).
    struct DailyRec {
        qid: String,
        trader_id: Option<String>,
        trader: String,
        started_ts: Option<i64>,
        finished_ts: Option<i64>,
        status: &'static str,
        rewards: Vec<String>,
    }
    daily_events.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.id.cmp(&b.id)));
    let mut daily_recs: Vec<DailyRec> = Vec::new();
    for e in &daily_events {
        let qid = match e.data.get("quest").and_then(|v| v.as_str()) {
            Some(q) => q.to_string(),
            None => continue,
        };
        let trader_id = e.data.get("trader").and_then(|v| v.as_str()).map(|s| s.to_string());
        let trader_name = trader_id
            .as_deref()
            .and_then(|t| meta.trader_name(t))
            .unwrap_or("Unknown")
            .to_string();
        match e.kind.as_str() {
            "quest.started" => {
                daily_recs.push(DailyRec {
                    qid,
                    trader_id,
                    trader: trader_name,
                    started_ts: Some(e.ts),
                    finished_ts: None,
                    status: "active",
                    rewards: Vec::new(),
                });
            }
            "quest.finished" | "quest.failed" => {
                let status = if e.kind == "quest.finished" { "completed" } else { "failed" };
                let rewards: Vec<String> = e
                    .data
                    .get("reward_tpls")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str())
                            .map(|tpl| meta.item_name(tpl).unwrap_or(tpl).to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                let match_idx = daily_recs
                    .iter()
                    .position(|r| r.status == "active" && r.qid == qid && r.trader_id == trader_id)
                    .or_else(|| daily_recs.iter().position(|r| r.status == "active" && r.qid == qid));
                if let Some(idx) = match_idx {
                    let r = &mut daily_recs[idx];
                    r.status = status;
                    r.finished_ts = Some(e.ts);
                    if !rewards.is_empty() {
                        r.rewards = rewards;
                    }
                    if r.trader == "Unknown" && trader_name != "Unknown" {
                        r.trader = trader_name;
                    }
                } else {
                    daily_recs.push(DailyRec {
                        qid,
                        trader_id,
                        trader: trader_name,
                        started_ts: None,
                        finished_ts: Some(e.ts),
                        status,
                        rewards,
                    });
                }
            }
            _ => {}
        }
    }
    daily_recs.sort_by(|a, b| {
        let ta = a.finished_ts.or(a.started_ts).unwrap_or(0);
        let tb = b.finished_ts.or(b.started_ts).unwrap_or(0);
        tb.cmp(&ta).then_with(|| a.trader.cmp(&b.trader))
    });
    let dailies: Vec<Value> = daily_recs
        .into_iter()
        .map(|r| {
            let mut o = Map::new();
            o.insert("id".into(), json!(r.qid));
            o.insert("trader".into(), json!(r.trader));
            // Captured objectives attach only to the still-active instance
            // they were read from: same template + trader, and the capture
            // must not predate this instance's start (a previous day's
            // instance of the same template must not inherit them).
            if r.status == "active" {
                if let Some(stored) = manual.daily_objectives.get(&r.qid) {
                    let fresh = match (r.started_ts, stored.captured_utc.as_deref().and_then(timeutil::parse_iso)) {
                        (Some(started), Some(cap)) => cap >= started,
                        _ => false,
                    };
                    if fresh && stored.trader.eq_ignore_ascii_case(&r.trader) && !stored.objectives.is_empty() {
                        o.insert("objectives".into(), json!(stored.objectives));
                        if let Some(c) = &stored.captured_utc {
                            o.insert("objectives_captured_utc".into(), json!(c));
                        }
                    }
                }
            }
            o.insert(
                "started_utc".into(),
                r.started_ts.map(|ts| json!(timeutil::iso(ts))).unwrap_or(Value::Null),
            );
            o.insert("status".into(), json!(r.status));
            if let Some(fts) = r.finished_ts {
                o.insert("finished_utc".into(), json!(timeutil::iso(fts)));
            }
            o.insert("rewards".into(), json!(r.rewards));
            Value::Object(o)
        })
        .collect();

    // Merge manual entries: keyed by quest id, by name slug resolved via meta,
    // or by normalized quest name matching a hex-keyed log quest.
    #[derive(Default)]
    struct Merged {
        id: Option<String>,
        slug_key: Option<String>,
        log: Option<(String, i64, Option<String>)>,
        manual: Option<ManualQuest>,
        absorbed_from_slug: bool,
    }
    let mut log_by_norm_name: HashMap<String, String> = HashMap::new();
    let mut ambiguous_norm_names: HashSet<String> = HashSet::new();
    for qid in acc.keys() {
        if !parser::is_24hex(qid) {
            continue;
        }
        if let Some(qm) = meta.resolve_quest(Some(qid.as_str()), qid.as_str()) {
            if !qm.name.is_empty() {
                let norm = normalize_quest_name(&qm.name);
                if !norm.is_empty() && !ambiguous_norm_names.contains(&norm) {
                    if let Some(prev) = log_by_norm_name.get(&norm) {
                        if prev != qid {
                            log_by_norm_name.remove(&norm);
                            ambiguous_norm_names.insert(norm);
                        }
                    } else {
                        log_by_norm_name.insert(norm, qid.clone());
                    }
                }
            }
        }
    }
    let mut quests: BTreeMap<String, Merged> = BTreeMap::new();
    for (qid, a) in &acc {
        quests.entry(qid.clone()).or_default().log = Some((a.log_state.clone().unwrap(), a.log_ts, a.trader.clone()));
        quests.get_mut(qid).unwrap().id = Some(qid.clone());
    }
    for (key, mq) in &manual.quests {
        let mut absorbed_from_slug = false;
        let target = if parser::is_24hex(key) {
            key.clone()
        } else if let Some(id) = meta.id_for_slug(key) {
            absorbed_from_slug = acc.contains_key(&id);
            id
        } else {
            let norm_hit = mq
                .name
                .as_deref()
                .map(normalize_quest_name)
                .and_then(|n| log_by_norm_name.get(&n).cloned())
                .or_else(|| {
                    meta.resolve_quest(None, key)
                        .filter(|qm| !qm.name.is_empty())
                        .map(|qm| normalize_quest_name(&qm.name))
                        .and_then(|n| log_by_norm_name.get(&n).cloned())
                });
            if let Some(id) = norm_hit {
                absorbed_from_slug = true;
                id
            } else {
                key.clone()
            }
        };
        let e = quests.entry(target.clone()).or_default();
        if parser::is_24hex(&target) {
            e.id = Some(target);
        } else {
            e.slug_key = Some(target);
        }
        if absorbed_from_slug {
            e.absorbed_from_slug = true;
        }
        e.manual = Some(mq.clone());
    }

    let mut quest_list: Vec<Value> = Vec::new();
    for (key, m) in &quests {
        let qmeta = meta.resolve_quest(m.id.as_deref(), key);
        let qmeta_ref = qmeta.as_ref();
        let manual_ts = m.manual.as_ref().and_then(|q| q.updated_utc.as_deref()).and_then(timeutil::parse_iso).unwrap_or(0);
        let log_ts = m.log.as_ref().map(|x| x.1).unwrap_or(0);
        // Merge rule: when a non-hex seed/slug manual entry merges into a hex-keyed
        // log quest, log state ALWAYS wins and manual `pct` is kept only if the log
        // quest lacks a completed percentage. Otherwise, a log "finished" beats any
        // older manual %; and the newer of (manual update, last log event) wins
        // (except note/tstate-only patches do not flip a log-completed/failed quest).
        let (state, pct, source, updated): (String, Option<i64>, &str, i64) =
            if let Some((ls, lts, _)) = &m.log {
                if m.absorbed_from_slug {
                    let log_pct = if ls == "completed" {
                        Some(100)
                    } else {
                        m.manual.as_ref().and_then(|mq| mq.pct)
                    };
                    (ls.clone(), log_pct, "log", *lts)
                } else if ls == "completed" && *lts >= manual_ts {
                    ("completed".to_string(), Some(100), "log", *lts)
                } else if let Some(mq) = &m.manual {
                    if manual_ts >= *lts {
                        if (ls == "completed" || ls == "failed") && mq.state.is_none() && mq.pct.is_none() {
                            (ls.clone(), if ls == "completed" { Some(100) } else { None }, "log", *lts)
                        } else {
                            let st = if mq.state.is_none() && mq.pct.map(|p| p >= 100).unwrap_or(false) {
                                "completed".to_string()
                            } else {
                                mq.state.clone().unwrap_or_else(|| "active".to_string())
                            };
                            (st, mq.pct, "manual", manual_ts)
                        }
                    } else {
                        (ls.clone(), if ls == "completed" { Some(100) } else { None }, "log", *lts)
                    }
                } else {
                    (ls.clone(), if ls == "completed" { Some(100) } else { None }, "log", *lts)
                }
            } else if let Some(mq) = &m.manual {
                let st = if mq.state.is_none() && mq.pct.map(|p| p >= 100).unwrap_or(false) {
                    "completed".to_string()
                } else {
                    mq.state.clone().unwrap_or_else(|| "active".to_string())
                };
                (st, mq.pct, "manual", manual_ts)
            } else {
                continue;
            };
        let _ = log_ts;
        let manual_name = m
            .manual
            .as_ref()
            .and_then(|q| q.name.clone())
            .filter(|n| !n.trim().is_empty() && n != key && !parser::is_24hex(n));
        let name = manual_name
            .or_else(|| qmeta_ref.and_then(|q| (!q.name.is_empty()).then(|| q.name.clone())))
            .or_else(|| m.manual.as_ref().and_then(|q| q.name.clone()).filter(|n| !n.trim().is_empty()))
            .unwrap_or_else(|| key.clone());
        let trader = m.log.as_ref().and_then(|x| x.2.clone())
            .and_then(|tid| meta.trader_name(&tid).map(|s| s.to_string()))
            .or_else(|| qmeta_ref.and_then(|q| q.trader.clone()));
        // A8: Meta objectives ALWAYS win over manual objectives when present.
        let effective_objectives: Vec<String> = if let Some(qm) = qmeta_ref {
            if !qm.objectives.is_empty() {
                qm.objectives.clone()
            } else {
                m.manual.as_ref().map(|mq| mq.objectives.clone()).unwrap_or_default()
            }
        } else {
            m.manual.as_ref().map(|mq| mq.objectives.clone()).unwrap_or_default()
        };
        // A5 + A7: Normalize map through canonical allowlist; when null/Unknown,
        // infer from objectives only when exactly one map appears.
        let norm_opt = |s: &str| -> Option<String> {
            let n = parser::normalize_location(s);
            if n == "Unknown" { None } else { Some(n) }
        };
        let map = m.manual.as_ref().and_then(|q| q.map.as_deref()).and_then(norm_opt)
            .or_else(|| qmeta_ref.and_then(|q| q.map.as_deref()).and_then(norm_opt))
            .or_else(|| parser::infer_map_from_objectives(&effective_objectives).map(|s| s.to_string()));
        let unidentified = qmeta_ref.is_none()
            && m.manual.as_ref().and_then(|mq| mq.name.as_ref()).is_none()
            && parser::is_24hex(&name);
        let mut q = Map::new();
        q.insert("key".into(), json!(key));
        if let Some(id) = &m.id {
            q.insert("id".into(), json!(id));
        }
        q.insert("name".into(), json!(name));
        if unidentified {
            q.insert("unidentified".into(), json!(true));
            q.insert("unmapped_seasonal".into(), json!(true));
            let short = &name[..name.len().min(6)];
            q.insert("short_id".into(), json!(short));
            if let Some(st_ts) = acc.get(key).and_then(|a| a.first_started_ts) {
                q.insert("started_utc".into(), json!(timeutil::iso(st_ts)));
            }
        }
        if let Some(t) = trader {
            q.insert("trader".into(), json!(t));
        }
        if let Some(mp) = &map {
            q.insert("map".into(), json!(mp));
        }
        // v2.8: every map the quest has objectives on (dataset per-objective
        // maps), so Dispatch can list a multi-map quest under each of its
        // maps instead of burying it in Any / Unknown. Falls back to the
        // single resolved map.
        let mut maps_list: Vec<String> = Vec::new();
        if let Some(qm) = qmeta_ref {
            for cand in &qm.maps {
                if let Some(n) = norm_opt(cand) {
                    if !maps_list.contains(&n) {
                        maps_list.push(n);
                    }
                }
            }
        }
        if maps_list.is_empty() {
            if let Some(mp) = &map {
                maps_list.push(mp.clone());
            }
        }
        if !maps_list.is_empty() {
            q.insert("maps".into(), json!(maps_list));
        }
        q.insert("state".into(), json!(state));
        q.insert("pct".into(), pct.map(|p| json!(p)).unwrap_or(Value::Null));
        q.insert("source".into(), json!(source));
        q.insert("updated_utc".into(), json!(timeutil::iso(updated)));
        if !effective_objectives.is_empty() {
            q.insert("objectives".into(), json!(effective_objectives));
        }
        // v2.25A: collapsed milestone lines ride along when the meta
        // objectives were the effective ones (milestones are derived
        // from them); manual-only quests keep plain objectives.
        if let Some(qm) = qmeta_ref {
            if !qm.objectives.is_empty() && !qm.milestones.is_empty() {
                q.insert("milestones".into(), json!(qm.milestones));
            }
        }
        // v2.25B: structured objectives + the digest derived from
        // them, and — for quests with no map in the meta — the
        // objective-structure classification that replaces the old
        // Anywhere bucket (stash / ridealong / undocumented).
        if let Some(qm) = qmeta_ref {
            if !qm.obj_struct.is_empty() {
                q.insert("obj_struct".into(), json!(qm.obj_struct));
                let digest = build_quest_digest(&qm.obj_struct, &qm.objectives);
                if !digest.is_empty() {
                    q.insert("digest".into(), json!(digest));
                }
                let collapsed = build_collapsed_objectives(&qm.obj_struct, &qm.objectives);
                if !collapsed.is_empty() {
                    q.insert("collapsed_objectives".into(), json!(collapsed));
                }
                let steps = build_quest_steps(&qm.obj_struct, &qm.objectives, map.as_deref());
                if !steps.is_empty() {
                    q.insert("steps".into(), json!(steps));
                }
            }
            // v2.29: the classification describes MAPLESS quests only.
            // classify_mapless_quest judges the META entry, which can
            // lack a map even when the quest's resolved map (manual
            // assignment or single-map objective inference above) is
            // known — Who's in Charge Here resolves to Streets that
            // way. Stamping a class anyway made the client treat the
            // quest as mapless while the map view listed it: the two
            // runnable populations diverged. A quest with a resolved
            // map is not classified, whatever the meta carries.
            if map.is_none() {
                if let Some(class) = classify_mapless_quest(qm) {
                    q.insert("quest_class".into(), json!(class));
                }
            }
        }
        if let Some(qm) = qmeta_ref {
            if let Some(w) = &qm.wiki {
                q.insert("wiki".into(), json!(w));
            }
            if !qm.keys.is_empty() {
                q.insert("keys".into(), json!(qm.keys));
            }
            if !qm.fir_items.is_empty() {
                let mut dedup: Vec<(&str, &str, i64)> = Vec::new();
                for f in &qm.fir_items {
                    if let Some(existing) = dedup.iter_mut().find(|x| x.0 == f.item.as_str()) {
                        if f.count > existing.2 {
                            existing.2 = f.count;
                        }
                    } else {
                        dedup.push((f.item.as_str(), f.name.as_str(), f.count));
                    }
                }
                q.insert(
                    "fir_items".into(),
                    json!(dedup
                        .into_iter()
                        .map(|(item, name, count)| {
                            let mut fo = Map::new();
                            fo.insert("item".into(), json!(item));
                            fo.insert("name".into(), json!(name));
                            fo.insert("count".into(), json!(count));
                            if let Some(icon) = meta.item_icon(item).or_else(|| meta.item_icon_by_name(name)) {
                                fo.insert("icon".into(), json!(icon));
                            }
                            Value::Object(fo)
                        })
                        .collect::<Vec<_>>()),
                );
            }
        }
        let (unlocks, next_name) = unlock_graph.get(key).cloned().unwrap_or((0, None));
        q.insert("unlocks".into(), json!(unlocks));
        if let Some(nn) = next_name {
            q.insert("next_name".into(), json!(nn));
        }
        let manual_note = m.manual.as_ref().and_then(|mq| mq.note.as_deref()).filter(|n| !n.is_empty());
        let effective_note = manual_note.or_else(|| qmeta_ref.and_then(|qm| qm.note.as_deref()).filter(|n| !n.is_empty()));
        if let Some(n) = effective_note {
            q.insert("note".into(), json!(n));
        }
        if let Some(mq) = &m.manual {
            if let Some(ts) = &mq.tstate {
                if is_valid_tstate(ts) {
                    q.insert("tstate".into(), json!(ts));
                }
            }
        }
        quest_list.push(Value::Object(q));
    }

    // Player level: newest of (log level.observed, captured level, manual level).
    let level = {
        let mut candidates: Vec<(i64, i64, u8, &'static str, Option<String>)> = Vec::new();
        if let Some((ll, lts)) = level_log {
            candidates.push((ll, lts, 0, "log", None));
        }
        if let Some(ml) = manual.level {
            if ml > 0 {
                let mts = manual
                    .level_updated_utc
                    .as_deref()
                    .and_then(timeutil::parse_iso)
                    .unwrap_or(0);
                candidates.push((ml, mts, 1, "manual", manual.level_updated_utc.clone()));
            }
        }
        if let Some(cl) = &manual.level_captured {
            if (1..=79).contains(&cl.value) {
                let cts = cl
                    .captured_utc
                    .as_deref()
                    .and_then(timeutil::parse_iso)
                    .unwrap_or(0);
                candidates.push((cl.value, cts, 2, "capture", cl.captured_utc.clone()));
            }
        }
        candidates
            .into_iter()
            .max_by_key(|&(val, ts, rank, _, _)| (ts, rank, val))
            .map(|(val, _, _, src, ts)| (val, src, ts))
            .unwrap_or((0, "none", None))
    };
    let player_level = level.0;

    // v1.3/v1.6 Goal-Driven Discounted Pull Scoring pass.
    let rep_toggles = scoring::compute_rep_toggles_with_state(
        player_level,
        &manual.need_rep,
        &manual.trader_state,
        meta,
        anchors,
    );
    let forward_graph = scoring::build_forward_graph(meta);
    let mut quest_states: HashMap<String, String> = HashMap::new();
    let mut completed_keys: HashSet<String> = HashSet::new();
    for q in &quest_list {
        let st = q.get("state").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if let Some(k) = q.get("key").and_then(|v| v.as_str()) {
            quest_states.insert(k.to_string(), st.clone());
            if st == "completed" {
                completed_keys.insert(k.to_string());
            }
        }
        if let Some(id) = q.get("id").and_then(|v| v.as_str()) {
            quest_states.insert(id.to_string(), st.clone());
            if st == "completed" {
                completed_keys.insert(id.to_string());
            }
        }
    }

    for q in quest_list.iter_mut() {
        let key = q.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let id_opt = q.get("id").and_then(|v| v.as_str()).map(|s| s.to_string());
        let name = q.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let q_slug = slugify(&name);
        let state_str = q.get("state").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let is_unmapped = q.get("unmapped_seasonal").and_then(|v| v.as_bool()).unwrap_or(false)
            || q.get("unidentified").and_then(|v| v.as_bool()).unwrap_or(false);
        let map_opt = q.get("map").and_then(|v| v.as_str()).map(|s| s.to_string());
        let tstate_opt = q.get("tstate").and_then(|v| v.as_str()).map(|s| s.to_string());
        let unlocks_count = q.get("unlocks").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let objectives_vec: Vec<String> = q
            .get("objectives")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let has_fir = q
            .get("fir_items")
            .and_then(|v| v.as_array())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        let keys_vec: Vec<String> = q
            .get("keys")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let qmeta = meta.resolve_quest(id_opt.as_deref(), &key);
        let is_seasonal = is_unmapped || (qmeta.is_some() && !meta.has_meta_quest(id_opt.as_deref(), &key));
        let pct_opt = q.get("pct").and_then(|v| v.as_i64());
        let ready_to_turn_in = (state_str == "active" || state_str == "failed")
            && !is_unmapped
            && (matches!(tstate_opt.as_deref(), Some("turnin") | Some("turn_in"))
                || pct_opt.map(|p| p >= 100).unwrap_or(false));
        let min_level = qmeta.as_ref().and_then(|qm| qm.min_level);
        let requires: Vec<String> = qmeta
            .as_ref()
            .map(|qm| qm.requires.clone())
            .unwrap_or_default();

        let passive = scoring::is_passive_quest(
            is_unmapped,
            map_opt.as_deref(),
            &objectives_vec,
            has_fir,
        );
        let time_gated_flag = anchors.is_time_gated(&key, &q_slug);

        let obj = q.as_object_mut().unwrap();
        obj.insert("passive".into(), json!(passive));
        obj.insert("ready_to_turn_in".into(), json!(ready_to_turn_in));
        // v2.24.1: curated night-only list (season_overrides) rides into the
        // snapshot as a per-quest flag; the client ORs it with its
        // data-driven objective-text detection.
        if meta.is_night_only(&name) {
            obj.insert("night_only".into(), json!(true));
        }
        if is_seasonal {
            obj.insert("is_seasonal".into(), json!(true));
        }

        if is_unmapped {
            obj.insert("unmapped_seasonal".into(), json!(true));
            obj.insert("leverage".into(), Value::Null);
            if time_gated_flag {
                obj.insert("time_gated".into(), json!(true));
            }
            continue;
        }
        if state_str == "completed" {
            obj.insert("leverage".into(), Value::Null);
            if time_gated_flag {
                obj.insert("time_gated".into(), json!(true));
            }
            continue;
        }

        // WS6: A quest whose state is active or completed NEVER renders as blocked.
        // blocked_kind applies only to not-yet-started quests.
        if state_str != "active" && state_str != "completed" {
            let (blocked_kind, blocked_keys) = scoring::classify_blocked(
                player_level,
                min_level,
                &requires,
                &quest_states,
                tstate_opt.as_deref(),
                &keys_vec,
            );
            if let Some(bk) = blocked_kind {
                obj.insert("blocked_kind".into(), json!(bk));
                if bk == "soft" && !blocked_keys.is_empty() {
                    obj.insert("blocked_keys".into(), json!(blocked_keys));
                }
            }
        }

        let lev = scoring::compute_leverage(
            &key,
            &q_slug,
            player_level,
            unlocks_count,
            meta,
            anchors,
            &forward_graph,
            &rep_toggles,
            &completed_keys,
        );
        obj.insert("leverage".into(), json!(lev.leverage));
        if let Some(anchor) = lev.leverage_anchor {
            obj.insert("leverage_anchor".into(), json!(anchor));
        }
        obj.insert("why".into(), json!(lev.why));
        if lev.time_gated {
            obj.insert("time_gated".into(), json!(true));
        }
    }

    let state_rank = |q: &Value| match q.get("state").and_then(|v| v.as_str()) {
        Some("active") | Some("failed") => {
            if q.get("unmapped_seasonal").and_then(|v| v.as_bool()) == Some(true) {
                1
            } else {
                0
            }
        }
        _ => 2,
    };
    quest_list.sort_by(|a, b| {
        state_rank(a)
            .cmp(&state_rank(b))
            .then_with(|| {
                let la = a.get("leverage").and_then(|v| v.as_f64());
                let lb = b.get("leverage").and_then(|v| v.as_f64());
                match (la, lb) {
                    (Some(x), Some(y)) => y.partial_cmp(&x).unwrap_or(std::cmp::Ordering::Equal),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                }
            })
            .then_with(|| {
                let ua = a.get("unlocks").and_then(|v| v.as_u64()).unwrap_or(0);
                let ub = b.get("unlocks").and_then(|v| v.as_u64()).unwrap_or(0);
                ub.cmp(&ua)
            })
            .then_with(|| {
                a.get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .cmp(b.get("name").and_then(|v| v.as_str()).unwrap_or(""))
            })
    });

    // Attach strict 1-and-1 quest proposals or unproposed candidates to unidentified quests.
    let unids: Vec<(String, Option<String>)> = quest_list
        .iter()
        .filter(|q| q.get("unidentified").and_then(|v| v.as_bool()) == Some(true))
        .filter_map(|q| {
            let key = q.get("key").and_then(|v| v.as_str())?.to_string();
            let trader = q.get("trader").and_then(|v| v.as_str()).map(|s| s.to_string());
            Some((key, trader))
        })
        .collect();
    let (proposals_by_quest, candidates_by_quest, all_proposals) =
        compute_quest_proposals(&unids, candidates, meta, meta.rejections());
    for q in quest_list.iter_mut() {
        if q.get("unidentified").and_then(|v| v.as_bool()) != Some(true) {
            continue;
        }
        let Some(key) = q.get("key").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
            continue;
        };
        let obj = q.as_object_mut().unwrap();
        if let Some(p) = proposals_by_quest.get(&key) {
            obj.insert("proposal".into(), json!(p));
        } else if let Some(cs) = candidates_by_quest.get(&key) {
            if !cs.is_empty() {
                obj.insert("candidates".into(), json!(cs));
            }
        }
    }

    // v2.6 identity inference: structural candidates from the chain graph for
    // unidentified quests that capture has not already proposed for (capture
    // evidence outranks inference). Proposals still require a manual confirm.
    {
        let mut quest_states: HashMap<String, String> = HashMap::new();
        let mut completed_ts: HashMap<String, i64> = HashMap::new();
        for q in &quest_list {
            let Some(id) = q
                .get("id")
                .and_then(|v| v.as_str())
                .or_else(|| q.get("key").and_then(|v| v.as_str()))
            else {
                continue;
            };
            let st = q
                .get("state")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if st == "completed" {
                if let Some(a) = acc.get(id) {
                    completed_ts.insert(id.to_string(), a.log_ts);
                }
            }
            quest_states.insert(id.to_string(), st);
        }
        let unids_inf: Vec<(String, Option<String>, Option<i64>)> = quest_list
            .iter()
            .filter(|q| q.get("unidentified").and_then(|v| v.as_bool()) == Some(true))
            .filter_map(|q| {
                let id = q
                    .get("id")
                    .and_then(|v| v.as_str())
                    .or_else(|| q.get("key").and_then(|v| v.as_str()))?
                    .to_string();
                let trader = q
                    .get("trader")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let started = acc.get(&id).and_then(|a| a.first_started_ts);
                Some((id, trader, started))
            })
            .collect();
        if !unids_inf.is_empty() {
            let (inf_proposals, inf_lists) = compute_identity_inference(
                &unids_inf,
                &quest_states,
                &completed_ts,
                meta,
                meta.rejections(),
            );
            for q in quest_list.iter_mut() {
                if q.get("unidentified").and_then(|v| v.as_bool()) != Some(true) {
                    continue;
                }
                let Some(id) = q
                    .get("id")
                    .and_then(|v| v.as_str())
                    .or_else(|| q.get("key").and_then(|v| v.as_str()))
                    .map(|s| s.to_string())
                else {
                    continue;
                };
                let obj = q.as_object_mut().unwrap();
                if obj.contains_key("proposal") || obj.contains_key("candidates") {
                    continue;
                }
                if let Some(p) = inf_proposals.get(&id) {
                    obj.insert("inferred_proposal".into(), json!(p));
                } else if let Some(cs) = inf_lists.get(&id) {
                    if !cs.is_empty() {
                        obj.insert("inferred_candidates".into(), json!(cs));
                    }
                }
            }
        }
    }

    // v2.31: per-quest state-event index for plan-vs-outcome
    // attribution (daily templates excluded — they are never part of
    // a raid plan). Sorted by ts per quest.
    let mut quest_event_index: HashMap<&str, Vec<(i64, &str)>> = HashMap::new();
    for e in events {
        if matches!(
            e.kind.as_str(),
            "quest.started" | "quest.finished" | "quest.failed"
        ) {
            if let Some(q) = e.data.get("quest").and_then(|v| v.as_str()) {
                if !meta.is_daily_template(q) {
                    quest_event_index
                        .entry(q)
                        .or_default()
                        .push((e.ts, e.kind.as_str()));
                }
            }
        }
    }
    for v in quest_event_index.values_mut() {
        v.sort_by_key(|(ts, _)| *ts);
    }

    // Raids: pair strictly within each session using that raid's own start/end signals.
    // Never span sessions, never borrow past the next raid's connect/start, and cap at 1h
    // so orphaned match_overs/disconnects cannot create 1h-2.5h phantom durations.
    const MAX_RAID_DURATION_S: i64 = 3600;
    let mut by_session: BTreeMap<&str, Vec<&Event>> = BTreeMap::new();
    for e in events {
        if matches!(
            e.kind.as_str(),
            "raid.started" | "raid.reconnected" | "raid.match_over" | "net.connect" | "net.disconnect"
        ) {
            by_session
                .entry(e.session.as_deref().unwrap_or(""))
                .or_default()
                .push(e);
        }
    }
    // Dedupe raids by raid id (short_id), falling back to (session, start_ts, map),
    // keeping the richest record (duration > known map).
    // The end info triple is (end_ts, duration_s, ended_by_match_over) —
    // v2.31 keeps WHICH signal ended the raid, not just that it ended.
    let mut deduped: HashMap<String, (i64, u8, String, Option<(i64, i64, bool)>, Value)> =
        HashMap::new();
    for (sess_key, sevs) in &by_session {
        let mut starts: Vec<&Event> = sevs.iter().copied().filter(|e| e.kind == "raid.started").collect();
        starts.sort_by_key(|e| e.ts);
        let mut reconnects: Vec<&Event> = sevs.iter().copied().filter(|e| e.kind == "raid.reconnected").collect();
        reconnects.sort_by_key(|e| e.ts);
        let mut connects: Vec<i64> = sevs
            .iter()
            .filter(|e| e.kind == "net.connect")
            .map(|e| e.ts)
            .collect();
        connects.sort();
        let mut match_overs: Vec<i64> = sevs
            .iter()
            .filter(|e| e.kind == "raid.match_over")
            .map(|e| e.ts)
            .collect();
        match_overs.sort();
        let mut disconnects: Vec<i64> = sevs
            .iter()
            .filter(|e| e.kind == "net.disconnect")
            .map(|e| e.ts)
            .collect();
        disconnects.sort();
        let mut used_mo = vec![false; match_overs.len()];
        let mut used_dc = vec![false; disconnects.len()];
        for (idx, s) in starts.iter().enumerate() {
            let hard_max = s.ts + MAX_RAID_DURATION_S;
            let start_upper = match starts.get(idx + 1) {
                Some(next) => hard_max.min(next.ts),
                None => hard_max,
            };
            let s_sid = s.data.get("short_id").and_then(|v| v.as_str()).filter(|x| !x.is_empty());
            let last_reconnect = reconnects
                .iter()
                .filter(|r| {
                    r.ts >= s.ts
                        && r.ts <= start_upper
                        && match (s_sid, r.data.get("short_id").and_then(|v| v.as_str())) {
                            (Some(a), Some(b)) => a == b,
                            _ => true,
                        }
                })
                .map(|r| r.ts)
                .max();
            let min_end_ts = last_reconnect.unwrap_or(s.ts);
            let next_connect = connects
                .iter()
                .copied()
                .find(|&c| c > min_end_ts && c <= start_upper);
            let upper = next_connect.unwrap_or(start_upper);
            let mut dur = None;
            let mut end_ts = None;
            let mut end_by_match_over = false;
            for (i, et) in match_overs.iter().enumerate() {
                if !used_mo[i] && *et >= min_end_ts && *et <= upper {
                    used_mo[i] = true;
                    dur = Some(et - s.ts);
                    end_ts = Some(*et);
                    end_by_match_over = true;
                    break;
                }
            }
            if dur.is_none() {
                for (i, et) in disconnects.iter().enumerate() {
                    if !used_dc[i] && *et >= min_end_ts && *et <= upper {
                        used_dc[i] = true;
                        dur = Some(et - s.ts);
                        end_ts = Some(*et);
                        break;
                    }
                }
            }
            let raw_map = s.data.get("map").and_then(|v| v.as_str()).unwrap_or("Unknown");
            let norm_map = parser::normalize_location(raw_map);
            let dedupe_key = match s_sid {
                Some(sid) => format!("id:{}", sid),
                None => format!("fb:{}|{}|{}", sess_key, s.ts, norm_map),
            };
            let richness = (dur.is_some() as u8) * 2
                + ((norm_map != "Unknown") as u8);
            let mut rec = json!({
                "map": norm_map,
                "start_utc": timeutil::iso(s.ts),
                "duration_s": dur,
                "outcome": Value::Null
            });
            // v2.31: plan-vs-outcome. The plan was persisted when the
            // raid's start was first ingested; the outcome is derived
            // here, per planned quest, from quest state events inside
            // this raid's window only — [start, end] when the raid's
            // end is recorded, else [start, the pairing's own upper
            // bound]. The end state is the signal the logs actually
            // carry (match_over vs disconnect), never an inferred
            // extracted/died.
            if let Some(plan) = raid_plans.plans.get(&dedupe_key) {
                let window_end = end_ts.unwrap_or(upper);
                let run_out: Vec<Value> = plan
                    .run
                    .iter()
                    .map(|pq| {
                        let outcome = quest_event_index
                            .get(pq.key.as_str())
                            .and_then(|evs| {
                                evs.iter()
                                    .filter(|(ts, _)| *ts >= s.ts && *ts <= window_end)
                                    .last()
                            })
                            .map(|(_, kind)| {
                                kind.strip_prefix("quest.").unwrap_or(kind).to_string()
                            });
                        json!({
                            "key": pq.key,
                            "name": pq.name,
                            "armed": pq.armed,
                            "outcome": outcome,
                        })
                    })
                    .collect();
                let held_out = |v: &[RaidPlanQuest]| -> Vec<Value> {
                    v.iter()
                        .map(|pq| json!({ "key": pq.key, "name": pq.name }))
                        .collect()
                };
                let plan_json = json!({
                    "map": plan.map,
                    "captured_utc": plan.captured_utc,
                    "start_utc": plan.start_utc,
                    "run": run_out,
                    "skipped": held_out(&plan.skipped),
                    "conditional_out": held_out(&plan.conditional_out),
                    "end": end_ts.map(|et| json!({
                        "ts_utc": timeutil::iso(et),
                        "signal": if end_by_match_over { "match_over" } else { "disconnect" },
                    })),
                });
                rec.as_object_mut()
                    .unwrap()
                    .insert("plan".into(), plan_json);
            }
            let end_info = end_ts.zip(dur).map(|(et, d)| (et, d, end_by_match_over));
            match deduped.get(&dedupe_key) {
                Some((_, old_r, _, _, _)) if *old_r >= richness => {}
                _ => {
                    deduped.insert(dedupe_key, (s.ts, richness, norm_map, end_info, rec));
                }
            }
        }
    }
    let mut paired_raid_activity: Vec<(i64, String, Option<(i64, i64)>)> = Vec::new();
    let mut paired_raids: Vec<(i64, Value)> = deduped
        .into_values()
        .map(|(ts, _, norm_map, end_info, v)| {
            paired_raid_activity.push((ts, norm_map, end_info.map(|(et, d, _)| (et, d))));
            (ts, v)
        })
        .collect();
    paired_raids.sort_by_key(|(ts, _)| *ts);
    paired_raids.reverse();
    let raids_parsed = paired_raids.len();
    let mut raids: Vec<Value> = paired_raids.into_iter().map(|(_, v)| v).collect();
    raids.truncate(15);

    // Activity feed (strictly log-derived: raids, quests, dailies, real level-ups).
    let mut activity_items: Vec<(i64, &str, String, Value)> = Vec::new();
    for (start_ts, norm_map, end_info) in &paired_raid_activity {
        activity_items.push((
            *start_ts,
            "raid.started",
            norm_map.clone(),
            json!({
                "type": "raid.started",
                "ts_utc": timeutil::iso(*start_ts),
                "map": norm_map,
            }),
        ));
        if let Some((end_ts, dur_s)) = end_info {
            activity_items.push((
                *end_ts,
                "raid.ended",
                norm_map.clone(),
                json!({
                    "type": "raid.ended",
                    "ts_utc": timeutil::iso(*end_ts),
                    "map": norm_map,
                    "duration_s": dur_s,
                }),
            ));
        }
    }
    let mut dailies_done = 0usize;
    for e in events {
        match e.kind.as_str() {
            "quest.started" | "quest.finished" | "quest.failed" => {
                let Some(q) = e.data.get("quest").and_then(|v| v.as_str()) else {
                    continue;
                };
                if meta.is_daily_template(q) {
                    if e.kind == "quest.finished" {
                        dailies_done += 1;
                        let trader_name = e
                            .data
                            .get("trader")
                            .and_then(|v| v.as_str())
                            .and_then(|t| meta.trader_name(t))
                            .unwrap_or("Unknown");
                        activity_items.push((
                            e.ts,
                            "daily.finished",
                            trader_name.to_string(),
                            json!({
                                "type": "daily.finished",
                                "ts_utc": timeutil::iso(e.ts),
                                "trader": trader_name,
                            }),
                        ));
                    }
                    continue;
                }
                let qmeta_ref = meta.resolve_quest(Some(q), q);
                let resolved_name = qmeta_ref
                    .as_ref()
                    .and_then(|qm| (!qm.name.is_empty()).then(|| qm.name.clone()))
                    .or_else(|| {
                        manual
                            .quests
                            .get(q)
                            .and_then(|mq| mq.name.clone())
                            .filter(|n| !n.trim().is_empty() && n != q && !parser::is_24hex(n))
                    });
                let (quest_label, unidentified) = match resolved_name {
                    Some(n) => (n, false),
                    None => (q[..q.len().min(6)].to_string(), parser::is_24hex(q)),
                };
                let trader = e
                    .data
                    .get("trader")
                    .and_then(|v| v.as_str())
                    .and_then(|tid| meta.trader_name(tid).map(|s| s.to_string()))
                    .or_else(|| qmeta_ref.and_then(|qm| qm.trader.clone()));
                let mut o = Map::new();
                o.insert("type".into(), json!(e.kind));
                o.insert("ts_utc".into(), json!(timeutil::iso(e.ts)));
                o.insert("quest".into(), json!(quest_label));
                if let Some(tr) = trader {
                    o.insert("trader".into(), json!(tr));
                }
                o.insert("unidentified".into(), json!(unidentified));
                let kind_key = match e.kind.as_str() {
                    "quest.started" => "quest.started",
                    "quest.finished" => "quest.finished",
                    _ => "quest.failed",
                };
                activity_items.push((e.ts, kind_key, quest_label, Value::Object(o)));
            }
            _ => {}
        }
    }
    let mut level_obs: Vec<&Event> = events
        .iter()
        .filter(|e| e.kind == "level.observed")
        .collect();
    level_obs.sort_by(|a, b| a.ts.cmp(&b.ts).then_with(|| a.id.cmp(&b.id)));
    let mut prev_lv = 0i64;
    let mut level_ups = 0usize;
    for e in level_obs {
        let Some(lv) = e.data.get("level").and_then(|v| v.as_i64()) else {
            continue;
        };
        if lv <= 0 {
            continue;
        }
        if prev_lv > 0 && lv > prev_lv {
            level_ups += 1;
            activity_items.push((
                e.ts,
                "level.up",
                lv.to_string(),
                json!({
                    "type": "level.up",
                    "ts_utc": timeutil::iso(e.ts),
                    "level": lv,
                    "prev_level": prev_lv,
                }),
            ));
            prev_lv = lv;
        } else if prev_lv == 0 {
            prev_lv = lv;
        }
    }
    activity_items.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    let activity: Vec<Value> = activity_items
        .into_iter()
        .take(150)
        .map(|(_, _, _, v)| v)
        .collect();
    let quests_completed = acc
        .values()
        .filter(|a| a.log_state.as_deref() == Some("completed"))
        .count();
    let activity_summary = json!({
        "raids": raids_parsed,
        "quests_completed": quests_completed,
        "dailies_done": dailies_done,
        "level_ups": level_ups,
    });

    // Recent flea / insurance signals.
    let mut sig_events: Vec<&Event> = events
        .iter()
        .filter(|e| e.kind.starts_with("flea.") || e.kind.starts_with("insurance."))
        .collect();
    sig_events.sort_by_key(|e| e.ts);
    sig_events.reverse();
    let signals: Vec<Value> = sig_events
        .iter()
        .take(10)
        .map(|e| {
            let mut o = Map::new();
            o.insert("type".into(), json!(e.kind));
            o.insert("ts_utc".into(), json!(timeutil::iso(e.ts)));
            if let Some(it) = e.data.get("item").and_then(|v| v.as_str()) {
                o.insert("item".into(), json!(meta.item_name(it).unwrap_or(it)));
            }
            Value::Object(o)
        })
        .collect();

    // Collect compact item icon map ONLY for referenced Watch For / Bring items.
    let mut item_icons_map: BTreeMap<String, String> = BTreeMap::new();
    for q in &quest_list {
        if q.get("state").and_then(|v| v.as_str()) != Some("active") {
            continue;
        }
        if let Some(keys) = q.get("keys").and_then(|v| v.as_array()) {
            for kv in keys {
                if let Some(kn) = kv.as_str() {
                    if let Some(icon) = meta.item_icon_by_name(kn) {
                        item_icons_map.entry(kn.to_string()).or_insert_with(|| icon.to_string());
                    }
                }
            }
        }
        if let Some(firs) = q.get("fir_items").and_then(|v| v.as_array()) {
            for fv in firs {
                if let (Some(fnm), Some(icon)) = (
                    fv.get("name").and_then(|v| v.as_str()),
                    fv.get("icon").and_then(|v| v.as_str()),
                ) {
                    item_icons_map.entry(fnm.to_string()).or_insert_with(|| icon.to_string());
                }
            }
        }
    }
    // Common bring-into-raid marker item icons (if present in items meta).
    for (label, meta_name) in [
        ("MS2000 Marker", "MS2000 Marker"),
        ("Wi-Fi Camera", "WI-FI Camera"),
        ("Signal Jammer", "Signal Jammer"),
        ("Multitool", "Leatherman Multitool"),
    ] {
        if let Some(icon) = meta.item_icon_by_name(meta_name) {
            item_icons_map.entry(label.to_string()).or_insert_with(|| icon.to_string());
        }
    }

    // Keep Radar: FiR needs of active quests + one step ahead.
    let active_ids: HashSet<String> = quest_list
        .iter()
        .filter(|q| q.get("state").and_then(|v| v.as_str()) == Some("active"))
        .filter_map(|q| q.get("id").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect();
    let mut radar: Vec<Value> = Vec::new();
    let mut radar_seen: HashSet<(String, String)> = HashSet::new();
    let mut push_radar = |quest_name: &str, qm: &crate::meta::QuestMeta, ahead: bool, radar: &mut Vec<Value>| {
        for f in &qm.fir_items {
            if radar_seen.insert((f.item.clone(), quest_name.to_string())) {
                let craft = meta.craft_for(&f.item).map(|c| json!({"station": c.station, "level": c.level}));
                let mut ro = Map::new();
                ro.insert("item".into(), json!(f.item));
                ro.insert("name".into(), json!(f.name));
                ro.insert("count".into(), json!(f.count));
                ro.insert("fir".into(), json!(true));
                ro.insert("quest".into(), json!(quest_name));
                ro.insert("ahead".into(), json!(ahead));
                ro.insert("craft".into(), craft.unwrap_or(Value::Null));
                if let Some(icon) = meta.item_icon(&f.item).or_else(|| meta.item_icon_by_name(&f.name)) {
                    ro.insert("icon".into(), json!(icon));
                }
                radar.push(Value::Object(ro));
            }
        }
    };
    for q in &quest_list {
        if q.get("state").and_then(|v| v.as_str()) != Some("active") {
            continue;
        }
        let name = q.get("name").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(id) = q.get("id").and_then(|v| v.as_str()) {
            if let Some(qm) = meta.quest(id) {
                push_radar(name, &qm.clone(), false, &mut radar);
            }
        } else if let Some(slug) = q.get("key").and_then(|v| v.as_str()) {
            if let Some(qm) = meta.quest_by_slug(slug) {
                push_radar(name, &qm.clone(), false, &mut radar);
            }
        }
    }
    for (qid, qm) in meta.all_quests() {
        if active_ids.contains(qid) {
            continue;
        }
        if qm.requires.iter().any(|r| active_ids.contains(r)) {
            push_radar(&qm.name.clone(), qm, true, &mut radar);
        }
    }
    radar.truncate(80);

    // Unknown quest ids (in logs but not in meta/overrides) — dataset-lag signal.
    // Daily templates are excluded because they are modeled in `dailies`.
    let mut unknown: Vec<String> = acc
        .keys()
        .filter(|qid| meta.resolve_quest(Some(qid.as_str()), qid.as_str()).is_none())
        .cloned()
        .collect();
    unknown.sort();
    unknown.truncate(20);

    // Map-level runnable/unlock summary (blocked quests excluded from runnable counts).
    struct MapAcc {
        runnable: usize,
        blocked: usize,
        unlock_sum: usize,
        unlock_max: usize,
        levs: Vec<f64>,
        last_raid_utc: Option<String>,
    }
    let mut map_acc: BTreeMap<String, MapAcc> = BTreeMap::new();
    for q in &quest_list {
        let st = q.get("state").and_then(|v| v.as_str()).unwrap_or("");
        if st != "active" && st != "failed" {
            continue;
        }
        // Unidentified seasonal quests are quarantined and excluded from map counts.
        if q.get("unidentified").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        // v2.8: a quest counts under every map it has objectives on.
        let mut mps: Vec<String> = q
            .get("maps")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        if mps.is_empty() {
            mps.push(
                q.get("map")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Any / Unknown")
                    .to_string(),
            );
        }
        // v2.20B: Night Factory is Factory — tarkov.dev models the
        // night variant as its own map, which split one quest pool
        // across two near-identical rail rows. Fold it into Factory
        // (the UI badges the night quests themselves) and dedupe, so a
        // day+night quest counts once.
        {
            let mut seen: HashSet<String> = HashSet::new();
            mps = mps
                .into_iter()
                .map(|mp| if mp == "Night Factory" { "Factory".to_string() } else { mp })
                .filter(|mp| seen.insert(mp.clone()))
                .collect();
        }
        for mp in mps {
            let entry = map_acc.entry(mp).or_insert(MapAcc {
                runnable: 0,
                blocked: 0,
                unlock_sum: 0,
                unlock_max: 0,
                levs: Vec::new(),
                last_raid_utc: None,
            });
            // WS6: active/completed quests are never counted as blocked on maps.
            if st != "active"
                && st != "completed"
                && (q.get("blocked_kind").and_then(|v| v.as_str()).is_some()
                    || q.get("tstate").and_then(|v| v.as_str()) == Some("blocked"))
            {
                entry.blocked += 1;
            } else {
                let u = q.get("unlocks").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                entry.runnable += 1;
                entry.unlock_sum += u;
                entry.unlock_max = entry.unlock_max.max(u);
                entry.levs.push(q.get("leverage").and_then(|v| v.as_f64()).unwrap_or(0.0));
            }
        }
    }
    for r in &raids {
        if let (Some(mp), Some(ts)) = (
            r.get("map").and_then(|v| v.as_str()),
            r.get("start_utc").and_then(|v| v.as_str()),
        ) {
            let mp = if mp == "Night Factory" { "Factory" } else { mp };
            if let Some(entry) = map_acc.get_mut(mp) {
                if entry.last_raid_utc.is_none() {
                    entry.last_raid_utc = Some(ts.to_string());
                }
            }
        }
    }
    // v2.18: order by importance (max-dominant leverage of the map's
    // ready quests), ready count as tiebreak — the displayed row numbers
    // (runnable / unlock_sum / unlock_max) are unchanged.
    let mut maps_vec: Vec<(String, MapAcc, f64)> = map_acc
        .into_iter()
        .map(|(mp, a)| {
            let imp = map_importance(&a.levs);
            (mp, a, imp)
        })
        .collect();
    maps_vec.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.runnable.cmp(&a.1.runnable))
            .then_with(|| a.0.cmp(&b.0))
    });
    let maps: Vec<Value> = maps_vec
        .into_iter()
        .map(|(mp, a, imp)| {
            let mut o = Map::new();
            o.insert("map".into(), json!(mp));
            o.insert("runnable".into(), json!(a.runnable));
            o.insert("blocked".into(), json!(a.blocked));
            o.insert("unlock_sum".into(), json!(a.unlock_sum));
            o.insert("unlock_max".into(), json!(a.unlock_max));
            o.insert("importance".into(), json!(imp));
            if let Some(ts) = a.last_raid_utc {
                o.insert("last_raid_utc".into(), json!(ts));
            }
            Value::Object(o)
        })
        .collect();

    let hideout_json = compute_hideout_status(manual, meta);
    let hideout_captured_utc = latest_hideout_captured_utc(manual);

    // Compact item_index: single source of truth for item search dropdown.
    // Includes all items from tarkov-meta.json (deduped by lowercase name) plus any
    // radar / live-quest FiR / hideout next-level items absent from meta.items,
    // with stacked quest needs (index 3) and optional hideout needs (index 4).
    const ITEM_ICON_BASE: &str = "https://assets.tarkov.dev/";
    #[derive(Clone)]
    struct ItemNeed {
        quest: String,
        count: i64,
        ahead: bool,
        blocked: bool,
    }
    #[derive(Clone)]
    struct HideoutItemNeed {
        station: String,
        next_level: i64,
        count: i64,
    }
    let mut needs_by_id: HashMap<String, Vec<ItemNeed>> = HashMap::new();
    let mut hideout_needs_by_id: HashMap<String, Vec<HideoutItemNeed>> = HashMap::new();
    let mut needs_fallback_names: HashMap<String, String> = HashMap::new();
    let mut needs_fallback_icons: HashMap<String, String> = HashMap::new();
    let mut record_need = |id: &str, name: &str, icon: &str, quest: &str, count: i64, ahead: bool, blocked: bool| {
        if id.is_empty() || quest.is_empty() {
            return;
        }
        let cnt = count.max(1);
        let list = needs_by_id.entry(id.to_string()).or_default();
        if let Some(ex) = list.iter_mut().find(|n| n.quest == quest) {
            if cnt > ex.count {
                ex.count = cnt;
            }
            if !ahead {
                ex.ahead = false;
            }
            if blocked {
                ex.blocked = true;
            }
        } else {
            list.push(ItemNeed {
                quest: quest.to_string(),
                count: cnt,
                ahead,
                blocked,
            });
        }
        if !name.is_empty() {
            needs_fallback_names.entry(id.to_string()).or_insert_with(|| name.to_string());
        }
        if !icon.is_empty() {
            needs_fallback_icons.entry(id.to_string()).or_insert_with(|| icon.to_string());
        }
    };
    for r in &radar {
        let id = r.get("item").and_then(|v| v.as_str()).unwrap_or("");
        let name = r.get("name").and_then(|v| v.as_str()).unwrap_or(id);
        let icon = r.get("icon").and_then(|v| v.as_str()).unwrap_or("");
        let quest = r.get("quest").and_then(|v| v.as_str()).unwrap_or("");
        let count = r.get("count").and_then(|v| v.as_i64()).unwrap_or(1);
        let ahead = r.get("ahead").and_then(|v| v.as_bool()).unwrap_or(false);
        record_need(id, name, icon, quest, count, ahead, false);
    }
    for q in &quest_list {
        let st = q.get("state").and_then(|v| v.as_str()).unwrap_or("");
        if st != "active" && st != "failed" {
            continue;
        }
        if q.get("unmapped_seasonal").and_then(|v| v.as_bool()) == Some(true)
            || q.get("unidentified").and_then(|v| v.as_bool()) == Some(true)
        {
            continue;
        }
        let quest_name = q.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let blocked = st != "active"
            && st != "completed"
            && (q.get("blocked_kind").and_then(|v| v.as_str()).is_some()
                || q.get("tstate").and_then(|v| v.as_str()) == Some("blocked"));
        if let Some(firs) = q.get("fir_items").and_then(|v| v.as_array()) {
            for fv in firs {
                let id = fv.get("item").and_then(|v| v.as_str()).unwrap_or("");
                let name = fv.get("name").and_then(|v| v.as_str()).unwrap_or(id);
                let icon = fv.get("icon").and_then(|v| v.as_str()).unwrap_or("");
                let count = fv.get("count").and_then(|v| v.as_i64()).unwrap_or(1);
                record_need(id, name, icon, quest_name, count, false, blocked);
            }
        }
    }
    if let Some(stations) = hideout_json.get("stations").and_then(|v| v.as_array()) {
        for s in stations {
            if s.get("level").is_none() || s.get("level").map(|v| v.is_null()).unwrap_or(true) {
                continue;
            }
            if s.get("maxed").and_then(|v| v.as_bool()).unwrap_or(false) {
                continue;
            }
            let Some(next_level) = s.get("next_level").and_then(|v| v.as_i64()) else {
                continue;
            };
            let station_name = s.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if station_name.is_empty() {
                continue;
            }
            if let Some(items) = s.get("items").and_then(|v| v.as_array()) {
                for iv in items {
                    let id = iv.get("item").and_then(|v| v.as_str()).unwrap_or("");
                    if id.is_empty() || CURRENCY_IDS.contains(&id) {
                        continue;
                    }
                    let name = iv.get("name").and_then(|v| v.as_str()).unwrap_or(id);
                    let icon = iv.get("icon").and_then(|v| v.as_str()).unwrap_or("");
                    let count = iv.get("count").and_then(|v| v.as_i64()).unwrap_or(1).max(1);
                    let list = hideout_needs_by_id.entry(id.to_string()).or_default();
                    if let Some(ex) = list.iter_mut().find(|n| n.station == station_name && n.next_level == next_level) {
                        ex.count += count;
                    } else {
                        list.push(HideoutItemNeed {
                            station: station_name.to_string(),
                            next_level,
                            count,
                        });
                    }
                    if !name.is_empty() {
                        needs_fallback_names.entry(id.to_string()).or_insert_with(|| name.to_string());
                    }
                    if !icon.is_empty() {
                        needs_fallback_icons.entry(id.to_string()).or_insert_with(|| icon.to_string());
                    }
                }
            }
        }
    }

    // ---------- WS2: Unified item -> quests graph + BFS distance + Bring line ----------
    // BFS distance definition:
    //   - Seed frontier (distance = 0): all quests currently active or failed.
    //   - Traverse forward edges (prereq -> dependent quest via `requires` + override `next`).
    //     Each unstarted (not active/failed/completed) dependent quest gets min(depth + 1).
    //   - Any remaining unstarted quest whose `requires` are ALL completed (or empty) is
    //     available now, so it receives distance = 1.
    //   - Unreachable unstarted quests (prereq chain not yet met or unknown) get None.
    let mut forward_edges: HashMap<String, Vec<String>> = HashMap::new();
    let mut all_meta_quests: Vec<(String, crate::meta::QuestMeta)> = Vec::new();
    let mut seen_mq: HashSet<String> = HashSet::new();
    for (qid, qm) in meta.all_quests() {
        seen_mq.insert(qid.clone());
        all_meta_quests.push((qid.clone(), qm.clone()));
    }
    for (slug, qm) in meta.all_overrides() {
        let resolved_id = meta.id_for_slug(slug).unwrap_or_else(|| slug.clone());
        if seen_mq.insert(resolved_id.clone()) {
            all_meta_quests.push((resolved_id, qm.clone()));
        }
    }
    let resolve_qnode = |raw: &str| -> String {
        if parser::is_24hex(raw) {
            raw.to_string()
        } else {
            meta.id_for_slug(raw).unwrap_or_else(|| raw.to_string())
        }
    };
    for (qid, qm) in &all_meta_quests {
        for req in &qm.requires {
            let rnode = resolve_qnode(req);
            forward_edges.entry(rnode).or_default().push(qid.clone());
        }
        if let Some(next_ref) = &qm.next {
            let nnode = resolve_qnode(next_ref);
            forward_edges.entry(qid.clone()).or_default().push(nnode);
        }
    }
    let mut distance_map: HashMap<String, u32> = HashMap::new();
    let mut bfs_q: std::collections::VecDeque<(String, u32)> = std::collections::VecDeque::new();
    for q in &quest_list {
        let st = q.get("state").and_then(|v| v.as_str()).unwrap_or("");
        if st == "active" || st == "failed" {
            let key = q.get("key").and_then(|v| v.as_str()).unwrap_or("");
            let id = q.get("id").and_then(|v| v.as_str()).unwrap_or(key);
            for cand in [id, key] {
                if !cand.is_empty() && !distance_map.contains_key(cand) {
                    distance_map.insert(cand.to_string(), 0);
                    bfs_q.push_back((cand.to_string(), 0));
                }
            }
        }
    }
    while let Some((cur, d)) = bfs_q.pop_front() {
        if let Some(nexts) = forward_edges.get(&cur) {
            for nxt in nexts {
                if completed_keys.contains(nxt) || active_ids.contains(nxt) {
                    continue;
                }
                if !distance_map.contains_key(nxt) {
                    distance_map.insert(nxt.clone(), d + 1);
                    bfs_q.push_back((nxt.clone(), d + 1));
                }
            }
        }
    }
    for (qid, qm) in &all_meta_quests {
        let st = quest_states.get(qid).map(|s| s.as_str()).unwrap_or("");
        if st == "active" || st == "failed" || st == "completed" {
            continue;
        }
        if distance_map.contains_key(qid) {
            continue;
        }
        let all_reqs_done = qm.requires.iter().all(|r| {
            let rn = resolve_qnode(r);
            completed_keys.contains(&rn) || completed_keys.contains(r)
        });
        if all_reqs_done {
            distance_map.insert(qid.clone(), 1);
        }
    }

    // Helper: extract unified (keys, fir_items, items, kit, stash, markers, quest_items)
    // plus Phase 2 strict disjoint `pack` (stash-loaded raid bring) and `grab` (in-raid pickups).
    let extract_quest_bring = |qm: &crate::meta::QuestMeta| -> Value {
        let is_gunsmith = qm.name.to_ascii_lowercase().starts_with("gunsmith");
        // Phase 2: sum plantItem objective counts by item name so multi-point
        // plants (e.g. Scope the Clearing: 3× WI-FI Camera, Viewer: 3×, Is This
        // a Reference?: 27×) report their real bring count instead of 1.
        let mut plant_obj_counts: HashMap<String, i64> = HashMap::new();
        for o in &qm.obj_struct {
            if o.otype == "plantItem" {
                let c = o.count.max(1);
                for it in &o.items {
                    *plant_obj_counts.entry(it.to_ascii_lowercase()).or_insert(0) += c;
                }
            }
        }
        let mut keys_out: Vec<Value> = Vec::new();
        let mut seen_k: HashSet<String> = HashSet::new();
        if !qm.key_items.is_empty() {
            for ki in &qm.key_items {
                if seen_k.insert(ki.item.clone()) {
                    let icon = meta.item_icon(&ki.item).or_else(|| meta.item_icon_by_name(&ki.name));
                    keys_out.push(json!({ "item": ki.item, "name": ki.name, "icon": icon }));
                }
            }
        } else {
            for kn in &qm.keys {
                let id = meta.item_id_by_name(kn).unwrap_or("");
                if seen_k.insert(if id.is_empty() { kn.clone() } else { id.to_string() }) {
                    let icon = (!id.is_empty())
                        .then(|| meta.item_icon(id))
                        .flatten()
                        .or_else(|| meta.item_icon_by_name(kn));
                    keys_out.push(json!({ "item": id, "name": kn, "icon": icon }));
                }
            }
        }
        let mut fir_out: Vec<Value> = Vec::new();
        let mut items_out: Vec<Value> = Vec::new();
        let mut kit_out: Vec<Value> = Vec::new();
        let mut stash_out: Vec<Value> = Vec::new();
        let mut markers_out: Vec<Value> = Vec::new();
        let mut seen_fir: HashMap<String, usize> = HashMap::new();
        if !qm.required_items.is_empty() {
            struct ReqAgg {
                name: String,
                icon: Option<String>,
                kit_count: i64,
                plant_count: i64,
                marker_count: i64,
                stash_count: i64,
                stash_fir: bool,
                stash_kind: String, // "giveItem" wins over "buildWeapon" / "findItem"
                fir_count: i64,
                other_count: i64,
                other_kind: String,
            }
            let mut order: Vec<String> = Vec::new();
            let mut agg: HashMap<String, ReqAgg> = HashMap::new();
            for ri in &qm.required_items {
                if CURRENCY_IDS.contains(&ri.item.as_str()) {
                    continue;
                }
                let e = agg.entry(ri.item.clone()).or_insert_with(|| {
                    order.push(ri.item.clone());
                    ReqAgg {
                        name: ri.name.clone(),
                        icon: meta
                            .item_icon(&ri.item)
                            .or_else(|| meta.item_icon_by_name(&ri.name))
                            .map(|s| s.to_string()),
                        kit_count: 0,
                        plant_count: 0,
                        marker_count: 0,
                        stash_count: 0,
                        stash_fir: false,
                        stash_kind: String::new(),
                        fir_count: 0,
                        other_count: 0,
                        other_kind: String::new(),
                    }
                });
                let c = ri.count.max(1);
                match ri.kind.as_str() {
                    "weapon" => {
                        // Gunsmith builds are never raid brings.
                        if is_gunsmith {
                            e.stash_count = e.stash_count.max(c);
                            if e.stash_kind.is_empty() {
                                e.stash_kind = "buildWeapon".to_string();
                            }
                        } else {
                            e.kit_count = e.kit_count.max(c);
                        }
                    }
                    "plantItem" => {
                        e.plant_count = e.plant_count.max(c);
                    }
                    "mark" => e.marker_count = e.marker_count.max(c),
                    "giveItem" => {
                        e.stash_count = e.stash_count.max(c);
                        e.stash_fir = e.stash_fir || ri.fir;
                        e.stash_kind = "giveItem".to_string();
                    }
                    "buildWeapon" => {
                        if e.stash_kind != "giveItem" {
                            e.stash_count = e.stash_count.max(c);
                            e.stash_fir = e.stash_fir || ri.fir;
                            e.stash_kind = "buildWeapon".to_string();
                        }
                    }
                    "findItem" => {
                        if ri.fir {
                            e.fir_count = e.fir_count.max(c);
                        } else if meta.is_key_item(&ri.item) {
                            e.other_count = e.other_count.max(c);
                            if e.other_kind.is_empty() {
                                e.other_kind = "findItem".to_string();
                            }
                        } else if e.stash_kind.is_empty() {
                            // Phase 2: non-FiR, non-key findItem is NEVER a raid bring.
                            e.stash_count = e.stash_count.max(c);
                            e.stash_kind = "findItem".to_string();
                        }
                    }
                    _ => {
                        if ri.fir {
                            e.fir_count = e.fir_count.max(c);
                        } else if e.stash_kind.is_empty() {
                            e.stash_count = e.stash_count.max(c);
                            e.stash_kind = if ri.kind.is_empty() { "item".to_string() } else { ri.kind.clone() };
                        }
                    }
                }
            }
            for item_id in &order {
                let e = &agg[item_id];
                let icon = e.icon.clone();
                if e.kit_count > 0 && !is_gunsmith {
                    kit_out.push(json!({
                        "item": item_id,
                        "name": e.name,
                        "count": e.kit_count,
                        "icon": icon,
                    }));
                } else if e.plant_count > 0 {
                    if meta.is_key_item(item_id) {
                        if seen_k.insert(item_id.clone()) {
                            keys_out.push(json!({ "item": item_id, "name": e.name, "icon": icon }));
                        }
                    } else {
                        let obj_sum = plant_obj_counts
                            .get(&e.name.to_ascii_lowercase())
                            .copied()
                            .unwrap_or(0);
                        items_out.push(json!({
                            "item": item_id,
                            "name": e.name,
                            "count": e.plant_count.max(obj_sum),
                            "kind": "plantItem",
                            "fir": false,
                            "icon": icon,
                        }));
                    }
                } else if e.marker_count > 0 {
                    markers_out.push(json!({
                        "item": item_id,
                        "name": e.name,
                        "count": e.marker_count,
                        "icon": icon,
                    }));
                } else if !e.stash_kind.is_empty() && !e.stash_fir {
                    stash_out.push(json!({
                        "item": item_id,
                        "name": e.name,
                        "count": e.stash_count.max(1),
                        "kind": e.stash_kind,
                        "fir": false,
                        "icon": icon,
                    }));
                } else if e.fir_count > 0 || e.stash_fir {
                    let count = if e.stash_fir {
                        e.fir_count.max(e.stash_count)
                    } else {
                        e.fir_count
                    };
                    fir_out.push(json!({
                        "item": item_id,
                        "name": e.name,
                        "count": count.max(1),
                        "icon": icon,
                    }));
                } else if meta.is_key_item(item_id) {
                    if seen_k.insert(item_id.clone()) {
                        keys_out.push(json!({ "item": item_id, "name": e.name, "icon": icon }));
                    }
                } else if e.other_count > 0 {
                    // Safety net: non-FiR, non-plant, non-marker, non-key items
                    // never leak into the raid bring `items` bucket.
                    stash_out.push(json!({
                        "item": item_id,
                        "name": e.name,
                        "count": e.other_count,
                        "kind": e.other_kind,
                        "fir": false,
                        "icon": icon,
                    }));
                }
            }
        } else {
            for fi in &qm.fir_items {
                if CURRENCY_IDS.contains(&fi.item.as_str()) {
                    continue;
                }
                let icon = meta.item_icon(&fi.item).or_else(|| meta.item_icon_by_name(&fi.name));
                if let Some(&idx) = seen_fir.get(&fi.item) {
                    let cur = fir_out[idx].get("count").and_then(|v| v.as_i64()).unwrap_or(1);
                    if fi.count > cur {
                        fir_out[idx]["count"] = json!(fi.count);
                    }
                } else {
                    seen_fir.insert(fi.item.clone(), fir_out.len());
                    fir_out.push(json!({
                        "item": fi.item,
                        "name": fi.name,
                        "count": fi.count.max(1),
                        "icon": icon,
                    }));
                }
            }
        }
        let qitems_out: Vec<Value> = qm
            .quest_items
            .iter()
            .map(|qi| {
                json!({
                    "item": qi.item,
                    "name": qi.name,
                    "count": qi.count.max(1),
                    "kind": if qi.kind.is_empty() { "quest_item" } else { qi.kind.as_str() },
                })
            })
            .collect();

        // Phase 2: strict disjoint PACK (stash-loaded gear brought into raid)
        // vs GRAB (in-raid pickups, inline "Grab:" obligations).
        let mut pack_out: Vec<Value> = Vec::new();
        let mut pack_ids: HashSet<String> = HashSet::new();
        for k in &keys_out {
            let id = k.get("item").and_then(|v| v.as_str()).unwrap_or("");
            let name = k.get("name").and_then(|v| v.as_str()).unwrap_or("");
            pack_ids.insert(if id.is_empty() { name.to_string() } else { id.to_string() });
            pack_out.push(json!({
                "bucket": "key",
                "item": id,
                "name": name,
                "count": 1,
                "icon": k.get("icon").cloned().unwrap_or(Value::Null),
            }));
        }
        for m in &markers_out {
            let id = m.get("item").and_then(|v| v.as_str()).unwrap_or("");
            let name = m.get("name").and_then(|v| v.as_str()).unwrap_or("");
            pack_ids.insert(if id.is_empty() { name.to_string() } else { id.to_string() });
            pack_out.push(json!({
                "bucket": "marker",
                "item": id,
                "name": name,
                "count": m.get("count").and_then(|v| v.as_i64()).unwrap_or(1),
                "icon": m.get("icon").cloned().unwrap_or(Value::Null),
            }));
        }
        for it in &items_out {
            let id = it.get("item").and_then(|v| v.as_str()).unwrap_or("");
            let name = it.get("name").and_then(|v| v.as_str()).unwrap_or("");
            pack_ids.insert(if id.is_empty() { name.to_string() } else { id.to_string() });
            pack_out.push(json!({
                "bucket": "item",
                "item": id,
                "name": name,
                "count": it.get("count").and_then(|v| v.as_i64()).unwrap_or(1),
                "icon": it.get("icon").cloned().unwrap_or(Value::Null),
            }));
        }
        for kt in &kit_out {
            let id = kt.get("item").and_then(|v| v.as_str()).unwrap_or("");
            let name = kt.get("name").and_then(|v| v.as_str()).unwrap_or("");
            pack_ids.insert(if id.is_empty() { name.to_string() } else { id.to_string() });
            pack_out.push(json!({
                "bucket": "kit",
                "item": id,
                "name": name,
                "count": kt.get("count").and_then(|v| v.as_i64()).unwrap_or(1),
                "icon": kt.get("icon").cloned().unwrap_or(Value::Null),
            }));
        }

        let mut grab_out: Vec<Value> = Vec::new();
        for qi in &qitems_out {
            let kind = qi.get("kind").and_then(|v| v.as_str()).unwrap_or("");
            let id = qi.get("item").and_then(|v| v.as_str()).unwrap_or("");
            let name = qi.get("name").and_then(|v| v.as_str()).unwrap_or("");
            // Pure hand-over-only quest items (with no findQuestItem objective)
            // are stash turn-ins, not in-raid pickups.
            if kind == "giveQuestItem"
                && !qm.obj_struct.iter().any(|o| {
                    o.otype == "findQuestItem"
                        && o.quest_item.as_deref() == Some(name)
                })
            {
                continue;
            }
            let dedup_key = if id.is_empty() { name.to_string() } else { id.to_string() };
            if pack_ids.contains(&dedup_key) {
                continue;
            }
            grab_out.push(json!({
                "bucket": "quest_item",
                "item": id,
                "name": name,
                "count": qi.get("count").and_then(|v| v.as_i64()).unwrap_or(1),
                "label": format!("Grab: {}", name),
                "icon": Value::Null,
            }));
        }
        for fi in &fir_out {
            let id = fi.get("item").and_then(|v| v.as_str()).unwrap_or("");
            let name = fi.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let dedup_key = if id.is_empty() { name.to_string() } else { id.to_string() };
            if pack_ids.contains(&dedup_key) {
                continue;
            }
            grab_out.push(json!({
                "bucket": "fir",
                "item": id,
                "name": name,
                "count": fi.get("count").and_then(|v| v.as_i64()).unwrap_or(1),
                "label": format!("Grab: {}", name),
                "icon": fi.get("icon").cloned().unwrap_or(Value::Null),
            }));
        }

        json!({
            "keys": keys_out,
            "fir_items": fir_out,
            "items": items_out,
            "kit": kit_out,
            "stash": stash_out,
            "markers": markers_out,
            "quest_items": qitems_out,
            "pack": pack_out,
            "grab": grab_out,
        })
    };

    // Attach `bring` line to every quest card from the same graph.
    for q in quest_list.iter_mut() {
        let id_opt = q.get("id").and_then(|v| v.as_str()).map(|s| s.to_string());
        let key = q.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if let Some(qm) = meta.resolve_quest(id_opt.as_deref(), &key) {
            let bring = extract_quest_bring(&qm);
            q.as_object_mut().unwrap().insert("bring".into(), bring);
        }
    }

    // Build future_needs_by_id & coming_up across ALL not-yet-started quests.
    #[derive(Clone)]
    struct FutureNeed {
        quest: String,
        quest_id: String,
        count: i64,
        kind: String, // "item" | "key" | "quest_item"
        fir: bool,
        distance: Option<u32>,
    }
    let mut future_needs_by_id: HashMap<String, Vec<FutureNeed>> = HashMap::new();
    let mut coming_up: Vec<Value> = Vec::new();
    let mut coming_seen: HashSet<(String, String, String)> = HashSet::new();

    for (qid, qm) in &all_meta_quests {
        let st = quest_states.get(qid).map(|s| s.as_str()).unwrap_or("");
        if st == "active" || st == "failed" || st == "completed" {
            continue;
        }
        let qname = if qm.name.is_empty() { qid.clone() } else { qm.name.clone() };
        let dist = distance_map.get(qid).copied();

        let mut push_future = |item_id: &str, item_name: &str, count: i64, kind: &str, fir: bool| {
            if item_id.is_empty() || CURRENCY_IDS.contains(&item_id) {
                return;
            }
            let cnt = count.max(1);
            let list = future_needs_by_id.entry(item_id.to_string()).or_default();
            if let Some(ex) = list.iter_mut().find(|n| n.quest_id == *qid && n.kind == kind) {
                if cnt > ex.count {
                    ex.count = cnt;
                }
                if fir {
                    ex.fir = true;
                }
            } else {
                list.push(FutureNeed {
                    quest: qname.clone(),
                    quest_id: qid.clone(),
                    count: cnt,
                    kind: kind.to_string(),
                    fir,
                    distance: dist,
                });
            }
            if !item_name.is_empty() {
                needs_fallback_names
                    .entry(item_id.to_string())
                    .or_insert_with(|| item_name.to_string());
            }
            let icon = meta.item_icon(item_id).or_else(|| meta.item_icon_by_name(item_name));
            if let Some(ic) = icon {
                needs_fallback_icons
                    .entry(item_id.to_string())
                    .or_insert_with(|| ic.to_string());
            }
            if kind != "quest_item" && coming_seen.insert((item_id.to_string(), qid.clone(), kind.to_string())) {
                let craft = meta
                    .craft_for(item_id)
                    .map(|c| json!({"station": c.station, "level": c.level}));
                coming_up.push(json!({
                    "item": item_id,
                    "name": if item_name.is_empty() { item_id } else { item_name },
                    "icon": icon,
                    "count": cnt,
                    "kind": kind,
                    "fir": fir,
                    "quest": qname,
                    "quest_id": qid,
                    "distance": dist,
                    "craft": craft.unwrap_or(Value::Null),
                }));
            }
        };

        if !qm.required_items.is_empty() {
            for ri in &qm.required_items {
                push_future(&ri.item, &ri.name, ri.count, "item", ri.fir);
            }
        } else {
            for fi in &qm.fir_items {
                push_future(&fi.item, &fi.name, fi.count, "item", true);
            }
        }
        if !qm.key_items.is_empty() {
            for ki in &qm.key_items {
                push_future(&ki.item, &ki.name, 1, "key", false);
            }
        } else {
            for kn in &qm.keys {
                if let Some(kid) = meta.item_id_by_name(kn) {
                    push_future(kid, kn, 1, "key", false);
                }
            }
        }
        for qi in &qm.quest_items {
            push_future(&qi.item, &qi.name, qi.count, "quest_item", false);
        }
    }

    coming_up.sort_by(|a, b| {
        let da = a.get("distance").and_then(|v| v.as_u64()).unwrap_or(u64::MAX);
        let db = b.get("distance").and_then(|v| v.as_u64()).unwrap_or(u64::MAX);
        let ka = if a.get("kind").and_then(|v| v.as_str()) == Some("key") { 0 } else { 1 };
        let kb = if b.get("kind").and_then(|v| v.as_str()) == Some("key") { 0 } else { 1 };
        let na = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let nb = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
        da.cmp(&db).then_with(|| ka.cmp(&kb)).then_with(|| na.cmp(nb))
    });
    coming_up.truncate(120);

    // Dedupe meta items by lowercase name, preferring: has_any_needs > has_icon > smallest id.
    let mut best_by_name: HashMap<String, (String, String)> = HashMap::new();
    let consider_item = |best: &mut HashMap<String, (String, String)>, id: &str, name: &str| {
        if name.trim().is_empty() {
            return;
        }
        let low = name.to_ascii_lowercase();
        let has_needs = needs_by_id.contains_key(id)
            || hideout_needs_by_id.contains_key(id)
            || future_needs_by_id.contains_key(id);
        let has_icon = meta.item_icon(id).is_some() || needs_fallback_icons.contains_key(id);
        let rank = (has_needs, has_icon);
        match best.get(&low) {
            Some((old_id, _)) => {
                let old_needs = needs_by_id.contains_key(old_id.as_str())
                    || hideout_needs_by_id.contains_key(old_id.as_str())
                    || future_needs_by_id.contains_key(old_id.as_str());
                let old_icon = meta.item_icon(old_id).is_some() || needs_fallback_icons.contains_key(old_id.as_str());
                let old_rank = (old_needs, old_icon);
                if rank > old_rank || (rank == old_rank && id < old_id.as_str()) {
                    best.insert(low, (id.to_string(), name.to_string()));
                }
            }
            None => {
                best.insert(low, (id.to_string(), name.to_string()));
            }
        }
    };
    for (id, name) in meta.all_items() {
        consider_item(&mut best_by_name, id, name);
    }
    for (id, name) in &needs_fallback_names {
        consider_item(&mut best_by_name, id, name);
    }
    // Also merge quest & hideout needs from duplicate-named item IDs onto the chosen canonical entry.
    let mut merged_needs: HashMap<String, Vec<ItemNeed>> = HashMap::new();
    for (id, list) in &needs_by_id {
        let name = meta
            .item_name(id)
            .or_else(|| needs_fallback_names.get(id).map(|s| s.as_str()))
            .unwrap_or(id);
        let target_id = best_by_name
            .get(&name.to_ascii_lowercase())
            .map(|(cid, _)| cid.as_str())
            .unwrap_or(id.as_str());
        let dst = merged_needs.entry(target_id.to_string()).or_default();
        for n in list {
            if let Some(ex) = dst.iter_mut().find(|x| x.quest == n.quest) {
                if n.count > ex.count {
                    ex.count = n.count;
                }
                if !n.ahead {
                    ex.ahead = false;
                }
                if n.blocked {
                    ex.blocked = true;
                }
            } else {
                dst.push(n.clone());
            }
        }
    }
    let mut merged_hideout_needs: HashMap<String, Vec<HideoutItemNeed>> = HashMap::new();
    for (id, list) in &hideout_needs_by_id {
        let name = meta
            .item_name(id)
            .or_else(|| needs_fallback_names.get(id).map(|s| s.as_str()))
            .unwrap_or(id);
        let target_id = best_by_name
            .get(&name.to_ascii_lowercase())
            .map(|(cid, _)| cid.as_str())
            .unwrap_or(id.as_str());
        let dst = merged_hideout_needs.entry(target_id.to_string()).or_default();
        for n in list {
            if let Some(ex) = dst
                .iter_mut()
                .find(|x| x.station == n.station && x.next_level == n.next_level)
            {
                if n.count > ex.count {
                    ex.count = n.count;
                }
            } else {
                dst.push(n.clone());
            }
        }
    }
    let mut merged_future_needs: HashMap<String, Vec<FutureNeed>> = HashMap::new();
    for (id, list) in &future_needs_by_id {
        let name = meta
            .item_name(id)
            .or_else(|| needs_fallback_names.get(id).map(|s| s.as_str()))
            .unwrap_or(id);
        let target_id = best_by_name
            .get(&name.to_ascii_lowercase())
            .map(|(cid, _)| cid.as_str())
            .unwrap_or(id.as_str());
        let dst = merged_future_needs.entry(target_id.to_string()).or_default();
        for n in list {
            if let Some(ex) = dst.iter_mut().find(|x| x.quest_id == n.quest_id && x.kind == n.kind) {
                if n.count > ex.count {
                    ex.count = n.count;
                }
                if n.fir {
                    ex.fir = true;
                }
            } else {
                dst.push(n.clone());
            }
        }
    }
    let mut item_entries: Vec<(String, String, String)> = best_by_name
        .into_iter()
        .map(|(low, (id, name))| (low, id, name))
        .collect();
    item_entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let item_index: Vec<Value> = item_entries
        .into_iter()
        .map(|(_, id, name)| {
            let icon_opt = meta
                .item_icon(&id)
                .or_else(|| needs_fallback_icons.get(&id).map(|s| s.as_str()))
                .or_else(|| meta.item_icon_by_name(&name));
            let expected_icon = format!("{}{}-icon.webp", ITEM_ICON_BASE, id);
            let icon_val: Option<Value> = match icon_opt {
                Some(url) if url == expected_icon => None,
                Some(url) => Some(json!(url)),
                None => Some(json!("")),
            };
            let mut needs = merged_needs.remove(&id).unwrap_or_default();
            needs.sort_by(|a, b| a.ahead.cmp(&b.ahead).then_with(|| a.quest.cmp(&b.quest)));
            let mut hneeds = merged_hideout_needs.remove(&id).unwrap_or_default();
            hneeds.sort_by(|a, b| a.station.cmp(&b.station).then_with(|| a.next_level.cmp(&b.next_level)));
            let mut fneeds = merged_future_needs.remove(&id).unwrap_or_default();
            fneeds.sort_by(|a, b| {
                a.distance
                    .unwrap_or(u32::MAX)
                    .cmp(&b.distance.unwrap_or(u32::MAX))
                    .then_with(|| a.quest.cmp(&b.quest))
            });
            if needs.is_empty() && hneeds.is_empty() && fneeds.is_empty() {
                match icon_val {
                    None => json!([id, name]),
                    Some(iv) => json!([id, name, iv]),
                }
            } else {
                let needs_json: Vec<Value> = needs
                    .into_iter()
                    .map(|n| {
                        json!({
                            "quest": n.quest,
                            "count": n.count,
                            "ahead": n.ahead,
                            "blocked": n.blocked
                        })
                    })
                    .collect();
                if hneeds.is_empty() && fneeds.is_empty() {
                    json!([id, name, icon_val.unwrap_or(Value::Null), needs_json])
                } else {
                    let hneeds_json: Vec<Value> = hneeds
                        .into_iter()
                        .map(|n| {
                            json!({
                                "station": n.station,
                                "next_level": n.next_level,
                                "count": n.count
                            })
                        })
                        .collect();
                    if fneeds.is_empty() {
                        json!([id, name, icon_val.unwrap_or(Value::Null), needs_json, hneeds_json])
                    } else {
                        let fneeds_json: Vec<Value> = fneeds
                            .into_iter()
                            .map(|n| {
                                json!({
                                    "quest": n.quest,
                                    "quest_id": n.quest_id,
                                    "count": n.count,
                                    "kind": n.kind,
                                    "fir": n.fir,
                                    "distance": n.distance
                                })
                            })
                            .collect();
                        json!([id, name, icon_val.unwrap_or(Value::Null), needs_json, hneeds_json, fneeds_json])
                    }
                }
            }
        })
        .collect();

    // WS4: Loot rankings (top 60 each in snapshot; full list via GET /api/loot).
    let loot_json = compute_loot_rankings(meta, events, player_level, 60, manual.flea_open_override, &[]);

    let standings_captured_utc = latest_standings_captured_utc(manual);
    let level_json = match &level.2 {
        Some(ts) if level.1 == "capture" => json!({"value": level.0, "source": level.1, "captured_utc": ts}),
        _ => json!({"value": level.0, "source": level.1}),
    };
    let mut snap = json!({
        "v": 1,
        "generated_utc": timeutil::iso(timeutil::now()),
        "mode": mode,
        "level": level_json,
        "wallet": manual.wallet,
        "standings_captured_utc": standings_captured_utc,
        "hideout_captured_utc": hideout_captured_utc,
        "hideout_source": meta.hideout_source(),
        "hideout_fallback": meta.hideout_fallback(),
        "hideout": hideout_json,
        "quests": quest_list,
        "quest_proposals": all_proposals,
        "rep_toggles": rep_toggles,
        "dailies": dailies,
        "targets": compute_targets(meta, &quest_list, manual, player_level),
        "maps": maps,
        "raids": raids,
        "activity": activity,
        "activity_summary": activity_summary,
        "signals": signals,
        "radar": radar,
        "coming_up": coming_up,
        "loot": loot_json,
        "item_icons": item_icons_map,
        "item_icon_base": ITEM_ICON_BASE,
        "item_index": item_index,
        "health": {
            "game_version": cursor.game_version,
            "parse_errors": cursor.parse_errors,
            "parse_errors_by_kind": cursor.parse_errors_by_kind,
            "parse_error_details": cursor.parse_error_details,
            "unrecognized_lines": cursor.unrecognized_lines,
            "unrecognized_line_details": cursor.unrecognized_line_details,
            "unknown_template_ids": unknown,
            "last_event_utc": if last_event_ts > 0 { json!(timeutil::iso(last_event_ts)) } else { Value::Null },
            "raids_parsed": raids_parsed
        }
    });
    if let Some(bv) = build_version.and_then(normalize_build_stamp) {
        if let Value::Object(ref mut obj) = snap {
            obj.insert("build_version".into(), json!(bv));
        }
    }

    // Enforce the 512 KB safety cap with staged trims.
    // v2.7 reorder: bulk that no card reads goes FIRST (item_index zero-need
    // rows, completed-quest detail, list caps). Quest objectives are the
    // payload the Dispatch/Tasks cards exist to show, so they are cut last:
    // truncated before they are dropped, dropped for non-priority quests
    // before priority ones, and almost/turnin quests keep theirs even if
    // the snapshot ships over the cap (v2.6 bug: stage order sacrificed
    // every quest's objectives while item_index bulk survived to the end).
    for stage in 0..8 {
        if serde_json::to_vec(&snap).map(|v| v.len()).unwrap_or(0) <= 512_000 {
            break;
        }
        match stage {
            0 => {
                // Trim zero-need entries from item_index before touching needed items.
                if let Some(idx) = snap.get_mut("item_index").and_then(|v| v.as_array_mut()) {
                    idx.retain(|row| {
                        row.as_array()
                            .map(|a| {
                                a.len() >= 5
                                    || (a.len() >= 4
                                        && a[3].as_array().map(|q| !q.is_empty()).unwrap_or(false))
                            })
                            .unwrap_or(false)
                    });
                }
            }
            1 => {
                // Completed quests are history: drop their objectives and bring lists.
                if let Some(qs) = snap.get_mut("quests").and_then(|v| v.as_array_mut()) {
                    for q in qs.iter_mut() {
                        if q.get("state").and_then(|v| v.as_str()) == Some("completed") {
                            if let Some(o) = q.as_object_mut() {
                                o.remove("objectives");
                                o.remove("bring");
                                // v2.25B: structured objectives and
                                // digests are history too.
                                o.remove("obj_struct");
                                o.remove("digest");
                            }
                        }
                    }
                }
            }
            2 => {
                if let Some(sts) = snap.pointer_mut("/hideout/stations").and_then(|v| v.as_array_mut()) {
                    for s in sts.iter_mut() {
                        if let Some(o) = s.as_object_mut() {
                            o.remove("levels");
                        }
                    }
                }
                if let Some(cu) = snap.get_mut("coming_up").and_then(|v| v.as_array_mut()) {
                    cu.truncate(80);
                }
            }
            3 => {
                if let Some(r) = snap.get_mut("radar").and_then(|v| v.as_array_mut()) {
                    r.truncate(40);
                }
                if let Some(s) = snap.get_mut("signals").and_then(|v| v.as_array_mut()) {
                    s.truncate(6);
                }
                if let Some(a) = snap.get_mut("activity").and_then(|v| v.as_array_mut()) {
                    a.truncate(80);
                }
                if let Some(bt) = snap.pointer_mut("/loot/best_trader").and_then(|v| v.as_array_mut()) {
                    bt.truncate(30);
                }
                if let Some(bf) = snap.pointer_mut("/loot/best_flea").and_then(|v| v.as_array_mut()) {
                    bf.truncate(30);
                }
            }
            4 => {
                if let Some(r) = snap.get_mut("raids").and_then(|v| v.as_array_mut()) {
                    r.truncate(10);
                }
                if let Some(a) = snap.get_mut("activity").and_then(|v| v.as_array_mut()) {
                    a.truncate(40);
                }
                if let Some(cu) = snap.get_mut("coming_up").and_then(|v| v.as_array_mut()) {
                    cu.truncate(40);
                }
            }
            5 => {
                if let Some(r) = snap.get_mut("radar").and_then(|v| v.as_array_mut()) {
                    r.truncate(15);
                }
                if let Some(a) = snap.get_mut("activity").and_then(|v| v.as_array_mut()) {
                    a.truncate(20);
                }
            }
            6 => {
                // Objectives are cut only now: truncate every remaining quest
                // to 2, and drop them entirely from non-priority quests
                // (no unlocks, no note, not almost/turnin).
                if let Some(qs) = snap.get_mut("quests").and_then(|v| v.as_array_mut()) {
                    for q in qs.iter_mut() {
                        let unlocks = q.get("unlocks").and_then(|v| v.as_u64()).unwrap_or(0);
                        let has_note = q
                            .get("note")
                            .and_then(|v| v.as_str())
                            .map(|s| !s.is_empty())
                            .unwrap_or(false);
                        let ts_high = matches!(
                            q.get("tstate").and_then(|v| v.as_str()),
                            Some("almost") | Some("turnin")
                        );
                        if unlocks > 0 || has_note || ts_high {
                            if let Some(o) = q.get_mut("objectives").and_then(|v| v.as_array_mut()) {
                                o.truncate(2);
                            }
                        } else if let Some(o) = q.as_object_mut() {
                            o.remove("objectives");
                            // v2.25B: the digest survives (it is the
                            // fallback text source); the bulky
                            // structured shadow goes with objectives.
                            o.remove("obj_struct");
                        }
                    }
                }
            }
            _ => {
                // Last resort: drop objectives from all remaining quests
                // EXCEPT almost/turnin ones. If the snapshot is still over
                // the cap after this, it ships over the cap rather than
                // blanking the objectives of quests about to turn in.
                if let Some(qs) = snap.get_mut("quests").and_then(|v| v.as_array_mut()) {
                    for q in qs.iter_mut() {
                        let ts_high = matches!(
                            q.get("tstate").and_then(|v| v.as_str()),
                            Some("almost") | Some("turnin")
                        );
                        if !ts_high {
                            if let Some(o) = q.as_object_mut() {
                                o.remove("objectives");
                                o.remove("obj_struct");
                            }
                        }
                    }
                }
            }
        }
    }
    snap
}

/// WS4: Compute best-to-sell-to-traders and best-flea-pickups rankings by price per slot.
/// Drives `flea_open` off signals that actually prove the market is open:
///   - the manual override (`manual.flea_open_override`) wins whenever set;
///   - otherwise `true` only if a `flea.sold` / `flea.expired` event has been
///     observed in the logs (the player really used the market);
///   - dataset prices + player level NEVER open it on their own: in Season 2
///     the market is gated behind a community goal the dataset knows nothing
///     about, so that path produced a false `LIVE MARKET DATA` label.
/// Loot filter groups (v2.12, multi-select union in v2.14), assigned at
/// fetch time from category ancestry. Empty `groups` slice = all groups.
pub const LOOT_GROUPS: [&str; 9] = [
    "key", "fuel", "food", "meds", "ammo", "weap", "gear", "barter", "other",
];

pub fn compute_loot_rankings(
    meta: &Meta,
    events: &[Event],
    player_level: i64,
    limit: usize,
    flea_override: Option<bool>,
    groups: &[&str],
) -> Value {
    let mut active_groups: Vec<&str> = groups
        .iter()
        .copied()
        .filter(|g| LOOT_GROUPS.contains(g))
        .collect();
    active_groups.sort_unstable();
    active_groups.dedup();
    let active_group_set: HashSet<&str> = active_groups.iter().copied().collect();

    let flea_meta = meta.flea_meta();
    let flea_min_level = flea_meta.map(|f| f.min_level.max(1)).unwrap_or(15);
    let flea_source = flea_meta.and_then(|f| f.source.clone());
    let has_flea_event = events
        .iter()
        .any(|e| e.kind == "flea.sold" || e.kind == "flea.expired");
    let has_live_season_prices = flea_source.as_deref() == Some("pvp-season");

    let (flea_open, flea_reason) = match flea_override {
        Some(true) => (true, "manual_open"),
        Some(false) => (false, "manual_closed"),
        None if has_flea_event => (true, "flea_event"),
        None if has_live_season_prices && player_level >= flea_min_level => {
            (false, "prices_ready_not_open")
        }
        None if !has_live_season_prices => (false, "no_live_season_prices"),
        None => (false, "below_level"),
    };
    let flea_label = if flea_open {
        "LIVE MARKET DATA"
    } else {
        "PRE-OPENING MARKET DATA"
    };

    let mut trader_rows: Vec<(i64, i64, Value)> = Vec::new();
    let mut flea_rows: Vec<(i64, i64, Value)> = Vec::new();
    let mut unified_rows: Vec<(i64, i64, Value)> = Vec::new();
    let mut group_counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();

    for (id, mk) in meta.all_item_market() {
        let item_group = mk.g.as_deref().unwrap_or("other");
        if mk.tp > 0 || (!mk.nf && mk.fp > 0) {
            *group_counts.entry(item_group).or_insert(0) += 1;
        }
        // Group filter applies BEFORE ranking/cap so a filtered list is
        // the selected union's own top-N, not the global top-N's leftovers.
        if !active_group_set.is_empty() && !active_group_set.contains(item_group) {
            continue;
        }
        let name = meta.item_name(id).unwrap_or(id.as_str());
        let icon = meta.item_icon(id).or_else(|| meta.item_icon_by_name(name));
        let slots = mk.s.max(1);
        let w = mk.w.max(1);
        let h = mk.h.max(1);

        // v2.19: per-item parts for the unified loot table — one row per
        // item carrying BOTH prices, so the page never has to merge two
        // leaderboards client-side.
        let mut u_trader: Option<(i64, i64, &str)> = None; // (pps, price, trader)
        let mut u_flea: Option<(i64, i64)> = None; // (pps, price)

        if mk.tp > 0 {
            if let Some(trader) = mk.t.as_deref() {
                let pps = if mk.tps > 0 { mk.tps } else { (mk.tp + slots / 2) / slots };
                u_trader = Some((pps, mk.tp, trader));
                let why = if mk.tr > 0.0 {
                    format!("Best trader payout ({:.0}% pay rate)", mk.tr * 100.0)
                } else {
                    "Best trader payout".to_string()
                };
                trader_rows.push((
                    pps,
                    mk.tp,
                    json!({
                        "item": id,
                        "name": name,
                        "icon": icon,
                        "group": item_group,
                        "slots": slots,
                        "width": w,
                        "height": h,
                        "price": mk.tp,
                        "price_per_slot": pps,
                        "sell_to": trader,
                        "why": why,
                        "currency": "RUB",
                    }),
                ));
            }
        }

        if !mk.nf && mk.fp > 0 {
            let pps = if mk.fps > 0 { mk.fps } else { (mk.fp + slots / 2) / slots };
            u_flea = Some((pps, mk.fp));
            let trader_price = (mk.tp > 0).then_some(mk.tp);
            let flea_vs_trader = trader_price.map(|tp| mk.fp - tp);
            let why = match (flea_vs_trader, mk.fo) {
                (Some(delta), offers) if delta > 0 && offers > 0 => format!(
                    "+{} RUB over {} ({} offers)",
                    delta,
                    mk.t.as_deref().unwrap_or("trader"),
                    offers
                ),
                (Some(delta), _) if delta > 0 => format!(
                    "+{} RUB over {}",
                    delta,
                    mk.t.as_deref().unwrap_or("trader")
                ),
                (_, offers) if offers > 0 => format!("24h avg flea ({} offers)", offers),
                _ => "24h avg flea price".to_string(),
            };
            flea_rows.push((
                pps,
                mk.fp,
                json!({
                    "item": id,
                    "name": name,
                    "icon": icon,
                    "group": item_group,
                    "slots": slots,
                    "width": w,
                    "height": h,
                    "price": mk.fp,
                    "price_per_slot": pps,
                    "sell_to": "Flea Market",
                    "why": why,
                    "currency": "RUB",
                    "trader_price": trader_price,
                    "offers": (mk.fo > 0).then_some(mk.fo),
                    "change_48h_pct": mk.fc,
                    "flea_vs_trader": flea_vs_trader,
                }),
            ));
        }

        if u_trader.is_some() || u_flea.is_some() {
            let best_pps = u_trader.map(|(p, _, _)| p).unwrap_or(0).max(u_flea.map(|(p, _)| p).unwrap_or(0));
            let best_price = u_trader.map(|(_, p, _)| p).unwrap_or(0).max(u_flea.map(|(_, p)| p).unwrap_or(0));
            unified_rows.push((
                best_pps,
                best_price,
                json!({
                    "item": id,
                    "name": name,
                    "icon": icon,
                    "group": item_group,
                    "slots": slots,
                    "width": w,
                    "height": h,
                    "trader_price": u_trader.map(|(_, p, _)| p),
                    "trader_pps": u_trader.map(|(p, _, _)| p),
                    "sell_to": u_trader.map(|(_, _, t)| t),
                    "flea_price": u_flea.map(|(_, p)| p),
                    "flea_pps": u_flea.map(|(p, _)| p),
                    "offers": (mk.fo > 0).then_some(mk.fo),
                    "flea_vs_trader": u_flea.and_then(|(_, fp)| u_trader.map(|(_, tp, _)| fp - tp)),
                    "currency": "RUB",
                }),
            ));
        }
    }

    trader_rows.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| {
            let na = a.2.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let nb = b.2.get("name").and_then(|v| v.as_str()).unwrap_or("");
            na.cmp(nb)
        })
    });
    flea_rows.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| {
            let na = a.2.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let nb = b.2.get("name").and_then(|v| v.as_str()).unwrap_or("");
            na.cmp(nb)
        })
    });

    unified_rows.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)).then_with(|| {
            let na = a.2.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let nb = b.2.get("name").and_then(|v| v.as_str()).unwrap_or("");
            na.cmp(nb)
        })
    });

    let cap = limit.max(1);
    let best_trader: Vec<Value> = trader_rows.into_iter().take(cap).map(|(_, _, v)| v).collect();
    let best_flea: Vec<Value> = flea_rows.into_iter().take(cap).map(|(_, _, v)| v).collect();
    let unified: Vec<Value> = unified_rows.into_iter().take(cap).map(|(_, _, v)| v).collect();

    let group_label = if active_groups.is_empty() {
        "all".to_string()
    } else {
        active_groups.join(",")
    };

    json!({
        "flea_open": flea_open,
        "flea_label": flea_label,
        "flea_override": flea_override,
        "flea_min_level": flea_min_level,
        "flea_source": flea_source,
        "flea_reason": flea_reason,
        "group": group_label,
        "groups": active_groups,
        "group_counts": group_counts,
        "best_trader": best_trader,
        "best_flea": best_flea,
        "unified": unified,
    })
}

/// v2.13 / v2.14: Target page routes — the strict fastest-route model,
/// extended with multi-path item acquisition (barters, trader purchases,
/// crafts, quest rewards, and curated quest-chain barter unlocks).
///
/// For `root` targets: the full prerequisite closure of the root quest in
/// dependency order; ties break toward map batching (same map as the
/// previous step), then lower level gate, then name. For chain targets:
/// the shipped chain order from season_overrides. For multi-path item
/// targets: each path carries its own steps and gates (including trader LL
/// gates on barters/purchases). This only READS hub data — Dispatch and its
/// leverage order are never affected.
fn fmt_commas_i64(n: i64) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn eval_step_progress(steps: &[Value]) -> (i64, i64, i64) {
    let mut total = 0i64;
    let mut done_count = 0i64;
    let mut route_exp = 0i64;
    let mut either_seen = false;
    let either_done_pre = steps.iter().any(|st| {
        st.get("either").and_then(|v| v.as_bool()).unwrap_or(false)
            && st.get("state").and_then(|v| v.as_str()) == Some("completed")
    });
    let mut either_done = false;
    let mut either_exp_counted = false;
    for st in steps {
        if st.get("optional").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let completed = st.get("state").and_then(|v| v.as_str()) == Some("completed");
        let exp = st.get("exp").and_then(|v| v.as_i64()).unwrap_or(0);
        if st.get("either").and_then(|v| v.as_bool()).unwrap_or(false) {
            if !either_seen {
                either_seen = true;
                total += 1;
            }
            if completed {
                either_done = true;
            }
            if !either_exp_counted {
                either_exp_counted = true;
                if !either_done_pre {
                    route_exp += exp;
                }
            }
            continue;
        }
        total += 1;
        if completed {
            done_count += 1;
        } else {
            route_exp += exp;
        }
    }
    if either_done {
        done_count += 1;
    }
    (total, done_count, route_exp)
}

fn eval_target_gates(
    level_gate: Option<i64>,
    ll_gates: &HashMap<String, i64>,
    fence_rep_gate: Option<f64>,
    trader: Option<&str>,
    trader_ll: Option<i64>,
    manual: &Manual,
    player_level: i64,
    meta: &Meta,
) -> Vec<Value> {
    let mut gates: Vec<Value> = Vec::new();
    if let Some(lg) = level_gate {
        gates.push(json!({
            "kind": "level",
            "label": format!("Level {}", lg),
            "current": player_level,
            "required": lg,
            "met": player_level >= lg,
        }));
    }
    let mut merged_ll: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    for (tr, need) in ll_gates {
        merged_ll.insert(tr.clone(), *need);
    }
    if let (Some(tr), Some(need)) = (trader, trader_ll) {
        if need > 0 {
            let entry = merged_ll.entry(tr.to_string()).or_insert(need);
            if need > *entry {
                *entry = need;
            }
        }
    }
    for (tr, need) in merged_ll {
        // v2.19: ONE standings derivation, shared with the NEED REP bar
        // (scoring::current_trader_ll). The old exact-key badge read
        // could report 0/absent here while the bar reported the level
        // met — the Ref divergence.
        let cur = scoring::current_trader_ll(&tr, &manual.trader_state, player_level, meta)
            .unwrap_or(0);
        gates.push(json!({
            "kind": "trader_ll",
            "trader": tr,
            "label": format!("{} LL{}", tr, need),
            "current": cur,
            "required": need,
            "met": cur >= need,
        }));
    }
    if let Some(fg) = fence_rep_gate {
        let cur = scoring::trader_state_lookup(&manual.trader_state, "Fence")
            .and_then(|t| t.rep)
            .unwrap_or(0.0);
        gates.push(json!({
            "kind": "rep",
            "trader": "Fence",
            "label": format!("Fence rep {:.1}+", fg),
            "current": cur,
            "required": fg,
            "met": cur >= fg - 1e-9,
        }));
    }
    gates
}

fn path_status_summary(
    kind: &str,
    steps_total: i64,
    steps_done: i64,
    gates: &[Value],
    trader: Option<&str>,
    trader_ll: Option<i64>,
) -> (&'static str, String) {
    let open_gates: Vec<&str> = gates
        .iter()
        .filter(|g| !g.get("met").and_then(|v| v.as_bool()).unwrap_or(false))
        .filter_map(|g| g.get("label").and_then(|v| v.as_str()))
        .collect();
    let gates_met = open_gates.is_empty();
    let steps_complete = steps_total == 0 || steps_done >= steps_total;
    if gates_met && steps_complete {
        let msg = match kind {
            "quest_barter" => match (trader, trader_ll) {
                (Some(tr), Some(ll)) => format!("Quest chain complete — available at {} LL{}", tr, ll),
                _ => "Quest chain complete — available to barter".to_string(),
            },
            "barter" => "Available to barter".to_string(),
            "trader_purchase" => "Available to buy".to_string(),
            "quest_reward" => "Reward earned".to_string(),
            "craft" => "Available to craft".to_string(),
            _ => "Complete".to_string(),
        };
        return ("available", msg);
    }
    if !gates_met && steps_complete {
        let prefix = if steps_total > 0 {
            if kind == "quest_barter" || kind == "chain" || kind == "chain_until" || kind == "chain_either" {
                "Quest chain complete — "
            } else {
                "Steps complete — "
            }
        } else {
            ""
        };
        return ("blocked", format!("{}{} still open", prefix, open_gates.join(", ")));
    }
    if open_gates.is_empty() {
        ("in_progress", format!("{}/{} steps done", steps_done, steps_total))
    } else {
        (
            "in_progress",
            format!("{}/{} steps done · {} still open", steps_done, steps_total, open_gates.join(", ")),
        )
    }
}

/// v2.30: quest names as they may print in target step lists.
/// The dataset suffixes variant quests with ` [PVP ZONE]` /
/// ` [PVE ZONE]` tags (46 quests) — internal tagging that read as
/// a raw leak wherever a step list rendered the name verbatim.
/// Only the trailing tag is stripped; the name itself is the
/// dataset's.
fn display_quest_name(name: &str) -> String {
    let n = name.trim_end();
    let upper = n.to_uppercase();
    for tag in ["[PVP ZONE]", "[PVE ZONE]"] {
        if upper.ends_with(tag) {
            return n[..n.len() - tag.len()].trim_end().to_string();
        }
    }
    name.to_string()
}

pub fn compute_targets(
    meta: &Meta,
    quest_list: &[Value],
    manual: &Manual,
    player_level: i64,
) -> Vec<Value> {
    let mut by_name: HashMap<String, (String, &QuestMeta)> = HashMap::new();
    let mut by_id: HashMap<String, &QuestMeta> = HashMap::new();
    for (id, qm) in meta.all_quests() {
        by_id.insert(id.clone(), qm);
        let key = normalize_quest_name(&qm.name);
        if !key.is_empty() {
            by_name.entry(key).or_insert_with(|| (id.clone(), qm));
        }
    }
    // Seasonal quests live ONLY in the overrides map (never merged into
    // the dataset) — without this pass every UNTAR / Guiding Hand chain
    // step resolved to a "missing" placeholder (v2.13.1). Dataset entries
    // keep precedence; hex-id override keys go first so state lookups
    // land on the canonical id rather than a slug alias.
    let mut ov: Vec<(&String, &QuestMeta)> = meta.all_overrides().collect();
    ov.sort_by_key(|(id, _)| {
        if id.len() == 24 && id.chars().all(|c| c.is_ascii_hexdigit()) { 0 } else { 1 }
    });
    for (id, qm) in ov {
        by_id.entry(id.clone()).or_insert(qm);
        let key = normalize_quest_name(&qm.name);
        if !key.is_empty() {
            by_name.entry(key).or_insert_with(|| (id.clone(), qm));
        }
    }
    let mut state_by_id: HashMap<String, String> = HashMap::new();
    let mut state_by_name: HashMap<String, String> = HashMap::new();
    for q in quest_list {
        let st = q.get("state").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if let Some(id) = q.get("id").and_then(|v| v.as_str()) {
            state_by_id.insert(id.to_string(), st.clone());
        }
        if let Some(n) = q.get("name").and_then(|v| v.as_str()) {
            state_by_name.insert(normalize_quest_name(n), st);
        }
    }
    let state_of = |id: &str, name: &str| -> String {
        state_by_id
            .get(id)
            .cloned()
            .or_else(|| state_by_name.get(&normalize_quest_name(name)).cloned())
            .unwrap_or_else(|| "not_started".to_string())
    };
    // v2.18: per-step enrichment from the player's own quest rows — the
    // effective objectives (the snapshot row carries capture-confirmed
    // objectives for active quests, which beat the static dataset text),
    // the wiki link, objective progress percent, and the Dispatch blocked
    // classification, when the hub has them. Steps whose quest is absent
    // from the player's rows get empty/null extras, never invented data.
    let mut player_by_id: HashMap<String, &Value> = HashMap::new();
    let mut player_by_name: HashMap<String, &Value> = HashMap::new();
    for q in quest_list {
        if let Some(id) = q.get("id").and_then(|v| v.as_str()) {
            player_by_id.entry(id.to_string()).or_insert(q);
        }
        if let Some(n) = q.get("name").and_then(|v| v.as_str()) {
            player_by_name.entry(normalize_quest_name(n)).or_insert(q);
        }
    }
    let player_extra = |id: Option<&str>, name: &str| -> (Vec<String>, Option<String>, Value, bool) {
        let row = id
            .and_then(|i| player_by_id.get(i).copied())
            .or_else(|| player_by_name.get(&normalize_quest_name(name)).copied());
        let Some(row) = row else {
            return (Vec::new(), None, Value::Null, false);
        };
        let objs = row
            .get("objectives")
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect::<Vec<String>>()
            })
            .unwrap_or_default();
        let wiki = row
            .get("wiki")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let pct = row.get("pct").cloned().unwrap_or(Value::Null);
        let blocked = row.get("blocked_kind").and_then(|v| v.as_str()).is_some();
        (objs, wiki, pct, blocked)
    };
    let quest_maps = |qm: &QuestMeta| -> Vec<String> {
        let mut ms = qm.maps.clone();
        if let Some(m) = &qm.map {
            if !ms.contains(m) {
                ms.push(m.clone());
            }
        }
        ms
    };
    let step = |id: &str, qm: &QuestMeta, either: bool, optional: bool| -> Value {
        let (p_objs, p_wiki, pct, blocked) = player_extra(Some(id), &qm.name);
        let objectives = if !p_objs.is_empty() { p_objs } else { qm.objectives.clone() };
        let wiki = qm.wiki.clone().or(p_wiki);
        json!({
            "id": id,
            "name": display_quest_name(&qm.name),
            "trader": qm.trader,
            "maps": quest_maps(qm),
            "state": state_of(id, &qm.name),
            "min_level": qm.min_level,
            "exp": qm.experience,
            "either": either,
            "optional": optional,
            "objectives": objectives,
            // v2.30: explicit documentation stamp. Every dataset
            // quest carries objective text, so an empty list means
            // no source publishes this quest's objectives (the 9
            // post-Vanguard UNTAR steps) — stated in the payload
            // instead of an absence the UI had to guess at (the
            // field used to never be emitted at all, so the
            // "not documented" line could never render).
            "objectives_documented": !objectives.is_empty(),
            "wiki": wiki,
            "pct": pct,
            "blocked": blocked,
        })
    };

    let closure_route = |root_id: &str| -> Vec<Value> {
        let mut in_set: HashSet<String> = HashSet::new();
        let mut stack = vec![root_id.to_string()];
        while let Some(cur) = stack.pop() {
            if !in_set.insert(cur.clone()) {
                continue;
            }
            if let Some(qm) = by_id.get(&cur) {
                for r in &qm.requires {
                    stack.push(r.clone());
                }
            }
        }
        let mut done: HashSet<String> = HashSet::new();
        let mut order: Vec<String> = Vec::new();
        let mut last_maps: Vec<String> = Vec::new();
        loop {
            let mut ready: Vec<(String, i64, i64, String)> = in_set
                .iter()
                .filter(|id| {
                    !done.contains(*id)
                        && by_id
                            .get(*id)
                            .map(|qm| {
                                qm.requires
                                    .iter()
                                    .all(|r| !in_set.contains(r) || done.contains(r))
                            })
                            .unwrap_or(true)
                })
                .map(|id| {
                    let qm = by_id.get(id);
                    let overlap = qm
                        .map(|q| {
                            quest_maps(q)
                                .iter()
                                .filter(|m| last_maps.contains(m))
                                .count() as i64
                        })
                        .unwrap_or(0);
                    (
                        id.clone(),
                        overlap,
                        qm.and_then(|q| q.min_level).unwrap_or(0),
                        qm.map(|q| q.name.clone()).unwrap_or_default(),
                    )
                })
                .collect();
            if ready.is_empty() {
                break;
            }
            ready.sort_by(|a, b| {
                b.1.cmp(&a.1)
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| a.3.cmp(&b.3))
            });
            let pick = ready[0].0.clone();
            if let Some(qm) = by_id.get(&pick) {
                let ms = quest_maps(qm);
                if !ms.is_empty() {
                    last_maps = ms;
                }
            }
            done.insert(pick.clone());
            order.push(pick);
        }
        let mut steps: Vec<Value> = order
            .iter()
            .filter_map(|id| by_id.get(id).map(|qm| step(id, qm, false, false)))
            .collect();
        // Anything left in the closure but never ordered (a prerequisite
        // cycle, or an id the dataset references but does not define) is
        // surfaced, never silently dropped (locked decision: no invented
        // or vanished steps). Position is approximate — flagged as such
        // via `missing` for unknown ids.
        let mut rest: Vec<&String> = in_set.iter().filter(|id| !done.contains(*id)).collect();
        rest.sort();
        for id in rest {
            match by_id.get(id) {
                Some(qm) => steps.push(step(id, qm, false, false)),
                None => {
                    let (objs, wiki, pct, blocked) = player_extra(Some(id), id);
                    steps.push(json!({
                        "id": id,
                        // v2.30: was the raw quest id printed as
                        // the step's name. The id stays in `id`;
                        // the name is the honest placeholder (the
                        // step already carries the Not in dataset
                        // badge via `missing`).
                        "name": "Unknown step",
                        "trader": Value::Null,
                        "maps": [],
                        "state": "unknown",
                        "min_level": Value::Null,
                        "exp": 0,
                        "either": false,
                        "optional": false,
                        "missing": true,
                        "objectives": objs,
                        "objectives_documented": !objs.is_empty(),
                        "wiki": wiki,
                        "pct": pct,
                        "blocked": blocked,
                    }))
                }
            }
        }
        steps
    };

    let chain_steps = |names: &[String],
                       either_names: &[String],
                       optional_names: &[String],
                       group_map: &HashMap<String, (String, Option<String>)>|
     -> Vec<Value> {
        names
            .iter()
            .map(|n| {
                let nk = normalize_quest_name(n);
                let either = either_names.iter().any(|e| normalize_quest_name(e) == nk);
                let optional = optional_names.iter().any(|e| normalize_quest_name(e) == nk);
                let mut st = match by_name.get(&nk) {
                    Some((id, qm)) => step(id, qm, either, optional),
                    None => {
                        let (objs, wiki, pct, blocked) = player_extra(None, n);
                        json!({
                            "id": Value::Null,
                            "name": n,
                            "trader": Value::Null,
                            "maps": [],
                            "state": state_by_name.get(&nk).cloned().unwrap_or_else(|| "unknown".to_string()),
                            "min_level": Value::Null,
                            "exp": 0,
                            "either": either,
                            "optional": optional,
                            "missing": true,
                            "objectives": objs,
                            "objectives_documented": !objs.is_empty(),
                            "wiki": wiki,
                            "pct": pct,
                            "blocked": blocked,
                        })
                    }
                };
                // v2.30: stamp parallel-group membership (the
                // UNTAR fork). The chain itself stays a flat name
                // list; the group is presentation structure the
                // renderer forks on.
                if let Some((gid, gnote)) = group_map.get(&nk) {
                    if let Some(o) = st.as_object_mut() {
                        o.insert("group".into(), json!(gid));
                        o.insert("group_note".into(), json!(gnote));
                    }
                }
                st
            })
            .collect()
    };

    let resolve_chain_steps = |chain_opt: Option<&str>,
                               until_opt: Option<&str>,
                               until_before_opt: Option<&str>,
                               either: &[String],
                               optional: &[String]|
     -> (Vec<Value>, bool) {
        let chain = chain_opt
            .and_then(|c| meta.target_chain(c))
            .cloned()
            .unwrap_or_default();
        // v2.30: parallel groups for this chain, keyed by
        // normalized member name -> (group id, join note).
        let mut group_map: HashMap<String, (String, Option<String>)> = HashMap::new();
        if let Some(c) = chain_opt {
            for (gi, g) in meta.target_chain_groups(c).iter().enumerate() {
                let gid = format!("{}#{}", c, gi);
                for m in &g.members {
                    group_map.insert(
                        normalize_quest_name(m),
                        (gid.clone(), g.note.clone()),
                    );
                }
            }
        }
        if let Some(until) = until_opt {
            let uk = normalize_quest_name(until);
            let mut names: Vec<String> = Vec::new();
            let mut matched = false;
            for n in &chain {
                let is_until = normalize_quest_name(n) == uk;
                names.push(n.clone());
                if is_until {
                    matched = true;
                    break;
                }
            }
            (chain_steps(&names, &[], &[], &group_map), !matched)
        } else if let Some(ub) = until_before_opt {
            let uk = normalize_quest_name(ub);
            let mut names: Vec<String> = Vec::new();
            let mut matched = false;
            for n in &chain {
                names.push(n.clone());
                if normalize_quest_name(n) == uk {
                    matched = true;
                    break;
                }
            }
            names.extend(either.iter().cloned());
            (chain_steps(&names, either, &[], &group_map), !matched)
        } else {
            let mut names = chain;
            names.extend(optional.iter().cloned());
            (chain_steps(&names, &[], optional, &group_map), false)
        }
    };

    let mut out = Vec::new();
    for def in meta.targets() {
        let item_icon = def
            .item_id
            .as_deref()
            .and_then(|iid| meta.item_icon(iid));
        let is_multipath = !def.paths.is_empty() || def.derive_paths;
        if is_multipath {
            let mut path_values: Vec<Value> = Vec::new();
            let mut curated_barter_traders: HashSet<String> = HashSet::new();

            // 1. Curated paths from season_overrides.json
            for pdef in &def.paths {
                let (steps, boundary_missing) = if let Some(root_name) = pdef.root.as_deref() {
                    match by_name.get(&normalize_quest_name(root_name)) {
                        Some((id, _)) => (closure_route(id), false),
                        None => {
                            let (objs, wiki, pct, blocked) = player_extra(None, root_name);
                            (
                                vec![json!({
                                    "id": Value::Null,
                                    "name": root_name,
                                    "trader": Value::Null,
                                    "maps": [],
                                    "state": "unknown",
                                    "min_level": Value::Null,
                                    "exp": 0,
                                    "either": false,
                                    "optional": false,
                                    "missing": true,
                                    "objectives": objs,
                                    "objectives_documented": !objs.is_empty(),
                                    "wiki": wiki,
                                    "pct": pct,
                                    "blocked": blocked,
                                })],
                                false,
                            )
                        }
                    }
                } else if pdef.chain.is_some() {
                    resolve_chain_steps(
                        pdef.chain.as_deref(),
                        pdef.until.as_deref(),
                        pdef.until_before.as_deref(),
                        &pdef.either,
                        &pdef.optional,
                    )
                } else {
                    (Vec::new(), false)
                };

                let (total, done_count, route_exp) = eval_step_progress(&steps);
                let gates = eval_target_gates(
                    pdef.level_gate,
                    &pdef.ll_gates,
                    pdef.fence_rep_gate,
                    pdef.trader.as_deref(),
                    pdef.trader_ll,
                    manual,
                    player_level,
                    meta,
                );
                let gates_met = gates
                    .iter()
                    .all(|g| g.get("met").and_then(|v| v.as_bool()).unwrap_or(false));
                let (status, status_summary) = path_status_summary(
                    &pdef.kind,
                    total,
                    done_count,
                    &gates,
                    pdef.trader.as_deref(),
                    pdef.trader_ll,
                );

                // Enrich barter ingredients from dataset if curated path omitted them.
                let mut requires_items = pdef.requires_items.clone();
                if matches!(pdef.kind.as_str(), "quest_barter" | "barter") {
                    if let Some(tr) = pdef.trader.as_deref() {
                        curated_barter_traders.insert(tr.to_ascii_lowercase());
                        if requires_items.is_empty() {
                            if let Some(iid) = def.item_id.as_deref() {
                                if let Some(b) = meta.barters_for(iid).into_iter().find(|b| {
                                    b.trader
                                        .as_deref()
                                        .map(|bt| bt.eq_ignore_ascii_case(tr))
                                        .unwrap_or(false)
                                }) {
                                    requires_items = b.requires.clone();
                                }
                            }
                        }
                    }
                }

                path_values.push(json!({
                    "id": pdef.id,
                    "label": pdef.label,
                    "kind": pdef.kind,
                    "subtitle": pdef.subtitle,
                    "note": pdef.note,
                    "source": "curated",
                    "curated": pdef.curated,
                    "trader": pdef.trader,
                    "trader_ll": pdef.trader_ll,
                    "gates": gates,
                    "gates_met": gates_met,
                    "steps": steps,
                    "steps_total": total,
                    "steps_done": done_count,
                    "steps_complete": total == 0 || done_count >= total,
                    "route_exp": route_exp,
                    "boundary_missing": boundary_missing,
                    "status": status,
                    "status_summary": status_summary,
                    "requires_items": requires_items,
                    "price_label": Value::Null,
                }));
            }

            // 2. Dataset-derived paths from barters, trader_offers, crafts, and quest rewards.
            if def.derive_paths {
                if let Some(iid) = def.item_id.as_deref() {
                    // Trader cash purchases
                    let mut offers = meta.trader_offers_for(iid);
                    offers.sort_by(|a, b| {
                        a.trader
                            .as_deref()
                            .unwrap_or("")
                            .cmp(b.trader.as_deref().unwrap_or(""))
                            .then_with(|| a.level.unwrap_or(0).cmp(&b.level.unwrap_or(0)))
                            .then_with(|| a.price_rub.unwrap_or(0).cmp(&b.price_rub.unwrap_or(0)))
                    });
                    for (idx, o) in offers.into_iter().enumerate() {
                        let trader = o.trader.as_deref();
                        let tll = o.level;
                        let tu = o.task_unlock.as_deref();
                        let tu_meta = tu.and_then(|id| by_id.get(id).copied());
                        let steps = match tu {
                            Some(qid) if by_id.contains_key(qid) => closure_route(qid),
                            Some(qid) => {
                                // v2.30: was `.unwrap_or(qid)` — a
                                // dataset-external unlock with no
                                // shipped name printed its 24-hex
                                // quest ID as the step's name. The
                                // honest placeholder instead (the
                                // step carries the Not in dataset
                                // badge via `missing`).
                                let uname = o
                                    .task_unlock_name
                                    .as_deref()
                                    .map(display_quest_name)
                                    .unwrap_or_else(|| "Unknown step".to_string());
                                let (objs, wiki, pct, blocked) = player_extra(Some(qid), &uname);
                                vec![json!({
                                    "id": qid,
                                    "name": uname,
                                    "trader": Value::Null,
                                    "maps": [],
                                    "state": state_of(qid, &uname),
                                    "min_level": Value::Null,
                                    "exp": 0,
                                    "either": false,
                                    "optional": false,
                                    "missing": true,
                                    "objectives": objs,
                                    "objectives_documented": !objs.is_empty(),
                                    "wiki": wiki,
                                    "pct": pct,
                                    "blocked": blocked,
                                })]
                            }
                            None => Vec::new(),
                        };
                        let (total, done_count, route_exp) = eval_step_progress(&steps);
                        let min_lvl = tu_meta.and_then(|q| q.min_level).filter(|&l| l > 0);
                        let gates = eval_target_gates(min_lvl, &HashMap::new(), None, trader, tll, manual, player_level, meta);
                        let gates_met = gates
                            .iter()
                            .all(|g| g.get("met").and_then(|v| v.as_bool()).unwrap_or(false));
                        let (status, status_summary) =
                            path_status_summary("trader_purchase", total, done_count, &gates, trader, tll);
                        let price_label = match (o.price, o.currency.as_deref()) {
                            (Some(p), Some(cur)) if p > 0 => Some(format!("{} {}", fmt_commas_i64(p), cur)),
                            _ => None,
                        };
                        let tr_label = trader.unwrap_or("Trader");
                        let sub = match (tll, tu_meta.map(|q| q.name.as_str()).or(o.task_unlock_name.as_deref())) {
                            (Some(ll), Some(qn)) => format!("{} LL{} · after {}", tr_label, ll, qn),
                            (Some(ll), None) => format!("{} LL{}", tr_label, ll),
                            (None, Some(qn)) => format!("{} · after {}", tr_label, qn),
                            (None, None) => tr_label.to_string(),
                        };
                        let label = if tu.is_some() {
                            "Quest-unlocked trader purchase"
                        } else {
                            "Trader purchase"
                        };
                        path_values.push(json!({
                            "id": format!("offer-{}-{}", idx, tr_label.to_ascii_lowercase()),
                            "label": label,
                            "kind": "trader_purchase",
                            "subtitle": sub,
                            "note": Value::Null,
                            "source": "dataset",
                            "curated": false,
                            "trader": trader,
                            "trader_ll": tll,
                            "gates": gates,
                            "gates_met": gates_met,
                            "steps": steps,
                            "steps_total": total,
                            "steps_done": done_count,
                            "steps_complete": total == 0 || done_count >= total,
                            "route_exp": route_exp,
                            "boundary_missing": false,
                            "status": status,
                            "status_summary": status_summary,
                            "requires_items": [],
                            "price_label": price_label,
                        }));
                    }

                    // Barters
                    let mut barters = meta.barters_for(iid);
                    barters.sort_by(|a, b| {
                        a.task_unlock
                            .is_none()
                            .cmp(&b.task_unlock.is_none())
                            .then_with(|| {
                                a.trader
                                    .as_deref()
                                    .unwrap_or("")
                                    .cmp(b.trader.as_deref().unwrap_or(""))
                            })
                            .then_with(|| a.level.unwrap_or(0).cmp(&b.level.unwrap_or(0)))
                    });
                    for (idx, b) in barters.into_iter().enumerate() {
                        let trader = b.trader.as_deref();
                        let tll = b.level;
                        let tu = b.task_unlock.as_deref();
                        // Avoid emitting an untasked dataset barter duplicate for a trader
                        // that already has a curated quest-chain barter unlock path.
                        if tu.is_none() {
                            if let Some(tr) = trader {
                                if curated_barter_traders.contains(&tr.to_ascii_lowercase()) {
                                    continue;
                                }
                            }
                        }
                        let tu_meta = tu.and_then(|id| by_id.get(id).copied());
                        let steps = match tu {
                            Some(qid) if by_id.contains_key(qid) => closure_route(qid),
                            Some(qid) => {
                                // v2.30: same raw-ID fallback as the
                                // trader-offer builder above.
                                let uname = b
                                    .task_unlock_name
                                    .as_deref()
                                    .map(display_quest_name)
                                    .unwrap_or_else(|| "Unknown step".to_string());
                                let (objs, wiki, pct, blocked) = player_extra(Some(qid), &uname);
                                vec![json!({
                                    "id": qid,
                                    "name": uname,
                                    "trader": Value::Null,
                                    "maps": [],
                                    "state": state_of(qid, &uname),
                                    "min_level": Value::Null,
                                    "exp": 0,
                                    "either": false,
                                    "optional": false,
                                    "missing": true,
                                    "objectives": objs,
                                    "objectives_documented": !objs.is_empty(),
                                    "wiki": wiki,
                                    "pct": pct,
                                    "blocked": blocked,
                                })]
                            }
                            None => Vec::new(),
                        };
                        let (total, done_count, route_exp) = eval_step_progress(&steps);
                        let min_lvl = tu_meta.and_then(|q| q.min_level).filter(|&l| l > 0);
                        let gates = eval_target_gates(min_lvl, &HashMap::new(), None, trader, tll, manual, player_level, meta);
                        let gates_met = gates
                            .iter()
                            .all(|g| g.get("met").and_then(|v| v.as_bool()).unwrap_or(false));
                        let kind = if tu.is_some() { "quest_barter" } else { "barter" };
                        let (status, status_summary) =
                            path_status_summary(kind, total, done_count, &gates, trader, tll);
                        let tr_label = trader.unwrap_or("Trader");
                        let sub = match (tll, tu_meta.map(|q| q.name.as_str()).or(b.task_unlock_name.as_deref())) {
                            (Some(ll), Some(qn)) => format!("{} LL{} · after {}", tr_label, ll, qn),
                            (Some(ll), None) => format!("{} LL{}", tr_label, ll),
                            (None, Some(qn)) => format!("{} · after {}", tr_label, qn),
                            (None, None) => tr_label.to_string(),
                        };
                        let label = if tu.is_some() {
                            "Quest-chain barter unlock"
                        } else {
                            "Trader barter"
                        };
                        path_values.push(json!({
                            "id": format!("barter-{}-{}", idx, tr_label.to_ascii_lowercase()),
                            "label": label,
                            "kind": kind,
                            "subtitle": sub,
                            "note": Value::Null,
                            "source": "dataset",
                            "curated": false,
                            "trader": trader,
                            "trader_ll": tll,
                            "gates": gates,
                            "gates_met": gates_met,
                            "steps": steps,
                            "steps_total": total,
                            "steps_done": done_count,
                            "steps_complete": total == 0 || done_count >= total,
                            "route_exp": route_exp,
                            "boundary_missing": false,
                            "status": status,
                            "status_summary": status_summary,
                            "requires_items": b.requires,
                            "price_label": Value::Null,
                        }));
                    }

                    // Hideout crafts
                    for (idx, c) in meta.crafts_for(iid).into_iter().enumerate() {
                        let tu = c.task_unlock.as_deref();
                        let tu_meta = tu.and_then(|id| by_id.get(id).copied());
                        let steps = match tu {
                            Some(qid) if by_id.contains_key(qid) => closure_route(qid),
                            _ => Vec::new(),
                        };
                        let (total, done_count, route_exp) = eval_step_progress(&steps);
                        let min_lvl = tu_meta.and_then(|q| q.min_level).filter(|&l| l > 0);
                        let gates = eval_target_gates(min_lvl, &HashMap::new(), None, None, None, manual, player_level, meta);
                        let gates_met = gates
                            .iter()
                            .all(|g| g.get("met").and_then(|v| v.as_bool()).unwrap_or(false));
                        let (status, status_summary) =
                            path_status_summary("craft", total, done_count, &gates, None, None);
                        let st_name = c.station.as_deref().unwrap_or("Hideout");
                        let sub = match c.level {
                            Some(lv) => format!("{} Lv.{}", st_name, lv),
                            None => st_name.to_string(),
                        };
                        path_values.push(json!({
                            "id": format!("craft-{}", idx),
                            "label": "Hideout craft",
                            "kind": "craft",
                            "subtitle": sub,
                            "note": Value::Null,
                            "source": "dataset",
                            "curated": false,
                            "trader": Value::Null,
                            "trader_ll": Value::Null,
                            "gates": gates,
                            "gates_met": gates_met,
                            "steps": steps,
                            "steps_total": total,
                            "steps_done": done_count,
                            "steps_complete": total == 0 || done_count >= total,
                            "route_exp": route_exp,
                            "boundary_missing": false,
                            "status": status,
                            "status_summary": status_summary,
                            "requires_items": c.requires,
                            "price_label": Value::Null,
                        }));
                    }

                    // Direct quest rewards
                    let mut rewards: Vec<(&String, &QuestMeta, i64)> = Vec::new();
                    for (qid, qm) in meta.all_quests() {
                        if let Some(ir) = qm.item_rewards.iter().find(|r| r.item == iid) {
                            rewards.push((qid, qm, ir.count.max(1)));
                        }
                    }
                    rewards.sort_by(|a, b| {
                        a.1.min_level
                            .unwrap_or(0)
                            .cmp(&b.1.min_level.unwrap_or(0))
                            .then_with(|| a.1.name.cmp(&b.1.name))
                    });
                    for (qid, qm, count) in rewards {
                        let steps = closure_route(qid);
                        let (total, done_count, route_exp) = eval_step_progress(&steps);
                        let gates = eval_target_gates(
                            qm.min_level.filter(|&l| l > 0),
                            &HashMap::new(),
                            None,
                            None,
                            None,
                            manual,
                            player_level,
                            meta,
                        );
                        let gates_met = gates
                            .iter()
                            .all(|g| g.get("met").and_then(|v| v.as_bool()).unwrap_or(false));
                        let (status, status_summary) =
                            path_status_summary("quest_reward", total, done_count, &gates, None, None);
                        let sub = if count > 1 {
                            format!("{} ×{} · {}", qm.name, count, qm.trader.as_deref().unwrap_or("Quest"))
                        } else {
                            format!("{} · {}", qm.name, qm.trader.as_deref().unwrap_or("Quest"))
                        };
                        path_values.push(json!({
                            "id": format!("reward-{}", qid),
                            "label": "Direct quest reward",
                            "kind": "quest_reward",
                            "subtitle": sub,
                            "note": Value::Null,
                            "source": "dataset",
                            "curated": false,
                            "trader": qm.trader,
                            "trader_ll": Value::Null,
                            "gates": gates,
                            "gates_met": gates_met,
                            "steps": steps,
                            "steps_total": total,
                            "steps_done": done_count,
                            "steps_complete": total == 0 || done_count >= total,
                            "route_exp": route_exp,
                            "boundary_missing": false,
                            "status": status,
                            "status_summary": status_summary,
                            "requires_items": [],
                            "price_label": Value::Null,
                        }));
                    }
                }
            }

            // v2.19: routes are ranked by LIVE PROXIMITY first — ready
            // now, then a route with a quest in progress, then gates-met
            // routes, then gate-blocked routes (smallest gate gap
            // first). Within a proximity class, fewer steps remaining
            // wins; the owner's route-kind preference (v2.18: trader
            // barter, trader purchase [direct before quest-unlocked],
            // quest-unlock barter, direct quest reward, craft) is the
            // final tiebreak. The primary path (overview card summary)
            // follows the first presented route, so a card always shows
            // its CLOSEST route's status, never an irrelevant first
            // path's gate.
            fn path_kind_rank(p: &Value) -> (u8, u8) {
                let kind = p.get("kind").and_then(|v| v.as_str()).unwrap_or("");
                let has_steps = p
                    .get("steps")
                    .and_then(|v| v.as_array())
                    .map(|a| !a.is_empty())
                    .unwrap_or(false);
                match kind {
                    "barter" => (0, 0),
                    "trader_purchase" => (1, if has_steps { 1 } else { 0 }),
                    "quest_barter" => (2, 0),
                    "quest_reward" => (3, 0),
                    _ => (4, 0),
                }
            }
            for p in path_values.iter_mut() {
                let total = p.get("steps_total").and_then(|v| v.as_i64()).unwrap_or(0);
                let done = p.get("steps_done").and_then(|v| v.as_i64()).unwrap_or(0);
                let remaining = (total - done).max(0);
                let gates_met = p
                    .get("gates_met")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let has_active = p
                    .get("steps")
                    .and_then(|v| v.as_array())
                    .map(|steps| {
                        steps.iter().any(|st| {
                            matches!(
                                st.get("state").and_then(|v| v.as_str()),
                                Some("active") | Some("turnin")
                            )
                        })
                    })
                    .unwrap_or(false);
                // Largest single unmet-gate gap, in level units (a rep
                // gap counts x10: 0.25 rep is roughly a level's worth
                // of questing). Only used to order blocked routes.
                let gate_gap = p
                    .get("gates")
                    .and_then(|v| v.as_array())
                    .map(|gs| {
                        gs.iter()
                            .filter(|g| {
                                !g.get("met").and_then(|v| v.as_bool()).unwrap_or(false)
                            })
                            .map(|g| {
                                let req = g.get("required").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                let cur = g.get("current").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                let raw = (req - cur).max(0.0);
                                if g.get("kind").and_then(|v| v.as_str()) == Some("rep") {
                                    raw * 10.0
                                } else {
                                    raw
                                }
                            })
                            .fold(0.0f64, f64::max)
                    })
                    .unwrap_or(0.0);
                let status = p.get("status").and_then(|v| v.as_str()).unwrap_or("");
                let (prox, prox_label) = if status == "available" {
                    (0u8, "ready")
                } else if has_active {
                    (1u8, "active")
                } else if gates_met {
                    (2u8, "gates_met")
                } else {
                    (3u8, "blocked")
                };
                if let Some(o) = p.as_object_mut() {
                    o.insert("proximity".into(), json!(prox_label));
                    o.insert("proximity_rank".into(), json!(prox));
                    o.insert("steps_remaining".into(), json!(remaining));
                    o.insert("gate_gap".into(), json!((gate_gap * 100.0).round() / 100.0));
                }
            }
            path_values.sort_by(|a, b| {
                let key = |p: &Value| {
                    let prox = p.get("proximity_rank").and_then(|v| v.as_i64()).unwrap_or(3);
                    let primary = if prox == 3 {
                        p.get("gate_gap").and_then(|v| v.as_f64()).unwrap_or(0.0)
                    } else {
                        p.get("steps_remaining").and_then(|v| v.as_i64()).unwrap_or(0) as f64
                    };
                    (prox, primary)
                };
                let (pa, ka) = (key(a), path_kind_rank(a));
                let (pb, kb) = (key(b), path_kind_rank(b));
                pa.0
                    .cmp(&pb.0)
                    .then_with(|| pa.1.partial_cmp(&pb.1).unwrap_or(std::cmp::Ordering::Equal))
                    .then_with(|| ka.cmp(&kb))
            });

            let primary = path_values.first();
            let p_gates = primary
                .and_then(|p| p.get("gates"))
                .cloned()
                .unwrap_or_else(|| json!([]));
            let p_steps = primary
                .and_then(|p| p.get("steps"))
                .cloned()
                .unwrap_or_else(|| json!([]));
            let p_total = primary
                .and_then(|p| p.get("steps_total"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let p_done = primary
                .and_then(|p| p.get("steps_done"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let p_exp = primary
                .and_then(|p| p.get("route_exp"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let p_bmiss = primary
                .and_then(|p| p.get("boundary_missing"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let p_status = primary
                .and_then(|p| p.get("status"))
                .and_then(|v| v.as_str())
                .unwrap_or("in_progress");
            let p_summary = primary
                .and_then(|p| p.get("status_summary"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let achieved = path_values
                .iter()
                .any(|p| p.get("status").and_then(|v| v.as_str()) == Some("available"));
            let kind = if def.kind.is_empty() {
                "multi_path"
            } else {
                def.kind.as_str()
            };

            // v2.30: an achieved case is OWNED — its primary status
            // stops pitching acquisition. The old payload said
            // achieved: true next to "Available to barter", and the
            // detail header pitched "Closest: … — Ready now" on an
            // item already in the stash.
            let (p_status, p_summary) = if achieved {
                ("owned", "In your stash")
            } else {
                (p_status, p_summary)
            };
            out.push(json!({
                "id": def.id,
                "title": def.title,
                "subtitle": def.subtitle,
                "note": def.note,
                "kind": kind,
                "item_id": def.item_id,
                "icon": item_icon,
                "gates": p_gates,
                "steps": p_steps,
                "boundary_missing": p_bmiss,
                "steps_total": p_total,
                "steps_done": p_done,
                "route_exp": p_exp,
                "achieved": achieved,
                "primary_status": p_status,
                "primary_status_summary": p_summary,
                "variant_of": def.variant_of,
                "slots": def.slots,
                "paths_count": path_values.len(),
                "paths": path_values,
            }));
            continue;
        }

        // Legacy single-route target kinds (Kappa, Lightkeeper, UNTAR Line, The Guiding Hand).
        let (steps, boundary_missing): (Vec<Value>, bool) = match def.kind.as_str() {
            "root" => match def.root.as_deref().and_then(|r| by_name.get(&normalize_quest_name(r))) {
                Some((id, _)) => (closure_route(id), false),
                None => {
                    let rname = def.root.clone().unwrap_or_default();
                    let (objs, wiki, pct, blocked) = player_extra(None, &rname);
                    (
                        vec![json!({
                            "id": Value::Null,
                            "name": rname,
                            "trader": Value::Null,
                            "maps": [],
                            "state": "unknown",
                            "min_level": Value::Null,
                            "exp": 0,
                            "either": false,
                            "optional": false,
                            "missing": true,
                            "objectives": objs,
                            "objectives_documented": !objs.is_empty(),
                            "wiki": wiki,
                            "pct": pct,
                            "blocked": blocked,
                        })],
                        false,
                    )
                }
            },
            "chain" | "chain_until" | "chain_either" => match def.kind.as_str() {
                "chain_until" => resolve_chain_steps(
                    def.chain.as_deref(),
                    Some(def.until.as_deref().unwrap_or("")),
                    None,
                    &[],
                    &[],
                ),
                "chain_either" => resolve_chain_steps(
                    def.chain.as_deref(),
                    None,
                    Some(def.until_before.as_deref().unwrap_or("")),
                    &def.either,
                    &[],
                ),
                _ => resolve_chain_steps(def.chain.as_deref(), None, None, &[], &def.optional),
            },
            _ => (Vec::new(), false),
        };

        let (total, done_count, route_exp) = eval_step_progress(&steps);
        let gates = eval_target_gates(
            def.level_gate,
            &def.ll_gates,
            def.fence_rep_gate,
            None,
            None,
            manual,
            player_level,
            meta,
        );
        let gates_met = gates
            .iter()
            .all(|g| g.get("met").and_then(|v| v.as_bool()).unwrap_or(false));
        out.push(json!({
            "id": def.id,
            "title": def.title,
            "subtitle": def.subtitle,
            "note": def.note,
            "kind": def.kind,
            "item_id": def.item_id,
            "icon": item_icon,
            "gates": gates,
            "steps": steps,
            "boundary_missing": boundary_missing,
            "steps_total": total,
            "steps_done": done_count,
            "route_exp": route_exp,
            "achieved": total > 0 && done_count >= total && gates_met,
            "variant_of": def.variant_of,
            "slots": def.slots,
        }));
    }
    out
}

/// WS2: Evaluate Check Item verdict from a snapshot `item_index` row.
/// Precedence order: active quest > hideout next level > future quest > sell.
pub fn compute_item_check(snap: &Value, id_or_query: &str) -> Option<Value> {
    let needle = id_or_query.trim();
    if needle.is_empty() {
        return None;
    }
    let needle_low = needle.to_ascii_lowercase();
    let idx = snap.get("item_index")?.as_array()?;
    let row = idx
        .iter()
        .find(|r| {
            r.get(0)
                .and_then(|v| v.as_str())
                .map(|s| s.eq_ignore_ascii_case(needle))
                .unwrap_or(false)
        })
        .or_else(|| {
            idx.iter().find(|r| {
                r.get(1)
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_ascii_lowercase() == needle_low)
                    .unwrap_or(false)
            })
        })
        .or_else(|| {
            idx.iter().find(|r| {
                r.get(1)
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_ascii_lowercase().contains(&needle_low))
                    .unwrap_or(false)
            })
        })?;
    let id = row.get(0)?.as_str()?;
    let name = row.get(1)?.as_str()?;
    let icon_base = snap
        .get("item_icon_base")
        .and_then(|v| v.as_str())
        .unwrap_or("https://assets.tarkov.dev/");
    let icon = match row.get(2) {
        None | Some(Value::Null) => Some(format!("{}{}-icon.webp", icon_base, id)),
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) => Some(s.clone()),
        _ => None,
    };
    let quest_needs: Vec<Value> = row
        .get(3)
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let hideout_needs: Vec<Value> = row
        .get(4)
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let future_needs: Vec<Value> = row
        .get(5)
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let active_quest = quest_needs
        .iter()
        .find(|n| !n.get("ahead").and_then(|v| v.as_bool()).unwrap_or(false));
    let ahead_quest = quest_needs
        .iter()
        .find(|n| n.get("ahead").and_then(|v| v.as_bool()).unwrap_or(false));

    let (verdict, reason) = if let Some(aq) = active_quest {
        let qn = aq.get("quest").and_then(|v| v.as_str()).unwrap_or("active quest");
        ("KEEP FOR QUEST", format!("Needed for active quest: {qn}"))
    } else if let Some(hn) = hideout_needs.first() {
        let st = hn.get("station").and_then(|v| v.as_str()).unwrap_or("Hideout");
        let lv = hn.get("next_level").and_then(|v| v.as_i64()).unwrap_or(1);
        ("KEEP FOR HIDEOUT", format!("Needed for {st} Lv. {lv}"))
    } else if let Some(fn_) = future_needs.first() {
        let qn = fn_.get("quest").and_then(|v| v.as_str()).unwrap_or("future quest");
        ("KEEP FOR FUTURE", format!("Needed for future quest: {qn}"))
    } else if let Some(aq) = ahead_quest {
        let qn = aq.get("quest").and_then(|v| v.as_str()).unwrap_or("upcoming quest");
        ("KEEP FOR FUTURE", format!("Needed for upcoming quest: {qn}"))
    } else {
        ("SAFE TO SELL", "No active, hideout, or future quest need".to_string())
    };

    Some(json!({
        "id": id,
        "name": name,
        "icon": icon,
        "verdict": verdict,
        "reason": reason,
        "quest_needs": quest_needs,
        "hideout_needs": hideout_needs,
        "future_needs": future_needs,
    }))
}

// ---------- live raid gate helpers ----------

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RaidState {
    pub active: bool,
    pub last_start_ts: Option<i64>,
    pub last_end_ts: Option<i64>,
}

/// Compute raid state from the normalized event stream for the most recent
/// session containing any raid/network event.
pub fn raid_state_from_events(events: &[Event]) -> RaidState {
    raid_state_from_events_for_session(events, None)
}

/// Compute raid state from the normalized event stream.
/// When `current_session_key` is `Some(k)`, only events belonging to that session
/// are considered so an unclosed raid from a previous game launch never keeps
/// capture suspended after EFT restarts.
/// A raid is active from `raid.started` or an open `net.connect` session span
/// until a subsequent `raid.match_over` or `net.disconnect` (`ts >= start.ts`)
/// resolves it.
pub fn raid_state_from_events_for_session(
    events: &[Event],
    current_session_key: Option<&str>,
) -> RaidState {
    let target_session: Option<&str> = if let Some(k) = current_session_key {
        Some(k)
    } else {
        events
            .iter()
            .filter(|e| {
                matches!(
                    e.kind.as_str(),
                    "raid.started"
                        | "raid.match_over"
                        | "net.disconnect"
                        | "net.connect"
                        | "raid.reconnected"
                )
            })
            .max_by_key(|e| e.ts)
            .and_then(|e| e.session.as_deref())
    };
    let Some(sess) = target_session else {
        return RaidState::default();
    };
    let mut last_start_ts: Option<i64> = None;
    let mut last_end_ts: Option<i64> = None;
    for e in events {
        if e.session.as_deref() != Some(sess) {
            continue;
        }
        match e.kind.as_str() {
            "raid.started" | "net.connect" => {
                last_start_ts = Some(last_start_ts.map_or(e.ts, |p| p.max(e.ts)));
            }
            "raid.match_over" | "net.disconnect" => {
                last_end_ts = Some(last_end_ts.map_or(e.ts, |p| p.max(e.ts)));
            }
            _ => {}
        }
    }
    let active = match (last_start_ts, last_end_ts) {
        (Some(st), Some(et)) => et < st,
        (Some(_), None) => true,
        (None, _) => false,
    };
    RaidState {
        active,
        last_start_ts,
        last_end_ts,
    }
}

fn newest_session_dir(logs_dir: &Path) -> Option<(String, PathBuf)> {
    let rd = fs::read_dir(logs_dir).ok()?;
    let mut best: Option<(String, PathBuf)> = None;
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with("log_") && e.path().is_dir() {
            if best.as_ref().map(|(b, _)| name > *b).unwrap_or(true) {
                best = Some((name, e.path()));
            }
        }
    }
    best
}

fn newest_session_has_new_bytes(cfg: &Config) -> bool {
    let Some(logs_dir) = cfg.logs_dir.as_deref() else {
        return false;
    };
    let Some((session, dir)) = newest_session_dir(logs_dir) else {
        return false;
    };
    let cursor = load_cursor(&cfg.data_dir);
    let Ok(rd) = fs::read_dir(dir) else {
        return false;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if file_kind(&name).is_none() {
            continue;
        }
        // Open the file handle to read live length on Windows NTFS, where
        // directory-entry metadata can lag behind an active writer.
        let Ok(meta) = fs::File::open(e.path()).and_then(|f| f.metadata()) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let key = format!("{}/{}", session, name);
        let offset = cursor.files.get(&key).map(|fc| fc.offset).unwrap_or(0);
        if meta.len() != offset {
            return true;
        }
    }
    false
}

/// Incrementally ingest any newly written EFT log bytes in the newest session
/// (never opening backend logs) and return the current raid state.
pub fn poll_raid_state(cfg: &Config) -> RaidState {
    if newest_session_has_new_bytes(cfg) {
        let _ = run_digest(cfg);
    }
    let current_key = cfg
        .logs_dir
        .as_deref()
        .and_then(newest_session_dir)
        .map(|(name, _)| parser::session_key(&name));
    let events = load_events(&cfg.data_dir);
    raid_state_from_events_for_session(&events, current_key.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::{confirm_quest_mapping, record_quest_candidate, reject_quest_mapping};
    use std::sync::atomic::{AtomicU64, Ordering};

    static STATE_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);
    impl TestDir {
        fn new(label: &str) -> Self {
            let seq = STATE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!(
                "eft-hq-state-{label}-{}-{seq}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_cand(name: &str, trader: &str, raw: &str, screen: &str, seen: &str) -> QuestCandidate {
        QuestCandidate {
            name: name.into(),
            trader: trader.into(),
            raw_ocr: raw.into(),
            seen_utc: seen.into(),
            screen: screen.into(),
            known: false,
        }
    }

    #[test]
    fn proposals_one_and_one_same_trader() {
        let dir = TestDir::new("prop-1-1");
        let meta = Meta::load(&dir.0);
        let qid = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let unids = vec![(qid.clone(), Some("Mechanic".to_string()))];
        let cands = vec![make_cand(
            "Signal Leak",
            "mechanic",
            "SIGNAL LEAK",
            "TASK_DETAIL",
            "2026-12-29T01:00:00Z",
        )];

        let (by_q, cands_by_q, all) = compute_quest_proposals(&unids, &cands, &meta, &[]);
        assert_eq!(all.len(), 1);
        assert!(cands_by_q.is_empty());
        let p = by_q.get(&qid).unwrap();
        assert_eq!(p.quest_id, qid);
        assert_eq!(p.trader, "mechanic");
        assert_eq!(p.name, "Signal Leak");
        assert_eq!(p.raw_ocr, "SIGNAL LEAK");
        assert_eq!(p.seen_utc, "2026-12-29T01:00:00Z");
        assert_eq!(p.screen, "TASK_DETAIL");
    }

    #[test]
    fn proposals_different_trader_no_match() {
        let dir = TestDir::new("prop-diff-trader");
        let meta = Meta::load(&dir.0);
        let unids = vec![("aaaaaaaaaaaaaaaaaaaaaaaa".to_string(), Some("Mechanic".to_string()))];
        let cands = vec![make_cand(
            "Other Task",
            "Prapor",
            "OTHER TASK",
            "TASK_DETAIL",
            "2026-12-29T01:00:00Z",
        )];
        let (by_q, cands_by_q, all) = compute_quest_proposals(&unids, &cands, &meta, &[]);
        assert!(by_q.is_empty());
        assert!(cands_by_q.is_empty());
        assert!(all.is_empty());
    }

    #[test]
    fn proposals_two_unknowns_one_candidate_surfaces_candidates() {
        let dir = TestDir::new("prop-2-1");
        let meta = Meta::load(&dir.0);
        let q1 = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let q2 = "bbbbbbbbbbbbbbbbbbbbbbbb".to_string();
        let unids = vec![
            (q1.clone(), Some("Mechanic".to_string())),
            (q2.clone(), Some("Mechanic".to_string())),
        ];
        let cands = vec![make_cand(
            "Ambiguous Quest",
            "Mechanic",
            "AMBIGUOUS QUEST",
            "TASK_DETAIL",
            "2026-12-29T01:00:00Z",
        )];
        let (by_q, cands_by_q, all) = compute_quest_proposals(&unids, &cands, &meta, &[]);
        assert!(by_q.is_empty());
        assert!(all.is_empty());
        assert_eq!(cands_by_q.get(&q1).unwrap().len(), 1);
        assert_eq!(cands_by_q.get(&q2).unwrap().len(), 1);
    }

    #[test]
    fn proposals_one_unknown_two_candidates_surfaces_both() {
        let dir = TestDir::new("prop-1-2");
        let meta = Meta::load(&dir.0);
        let q1 = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let unids = vec![(q1.clone(), Some("Mechanic".to_string()))];
        let cands = vec![
            make_cand("Alpha", "Mechanic", "ALPHA", "TASKS_LIST", "2026-12-29T01:00:00Z"),
            make_cand("Beta", "Mechanic", "BETA", "TASK_DETAIL", "2026-12-29T02:00:00Z"),
        ];
        let (by_q, cands_by_q, all) = compute_quest_proposals(&unids, &cands, &meta, &[]);
        assert!(by_q.is_empty());
        assert!(all.is_empty());
        let list = cands_by_q.get(&q1).unwrap();
        assert_eq!(list.len(), 2);
        // TASK_DETAIL sorted first
        assert_eq!(list[0].name, "Beta");
        assert_eq!(list[1].name, "Alpha");
    }

    #[test]
    fn proposals_ignores_known_names_and_flagged_candidates() {
        let dir = TestDir::new("prop-known");
        fs::write(
            dir.0.join("tarkov-meta.json"),
            r#"{"quests":{"m1":{"name":"Already Mapped"}}}"#,
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let q1 = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let unids = vec![(q1.clone(), Some("Mechanic".to_string()))];
        let mut flagged = make_cand(
            "Flagged Task",
            "Mechanic",
            "FLAGGED",
            "TASK_DETAIL",
            "2026-12-29T01:00:00Z",
        );
        flagged.known = true;
        let cands = vec![
            make_cand("Already Mapped", "Mechanic", "ALREADY MAPPED", "TASK_DETAIL", "2026-12-29T01:00:00Z"),
            flagged,
        ];
        let (by_q, cands_by_q, all) = compute_quest_proposals(&unids, &cands, &meta, &[]);
        assert!(by_q.is_empty());
        assert!(cands_by_q.is_empty());
        assert!(all.is_empty());
    }

    #[test]
    fn proposals_exclude_names_bound_to_other_ids_all_sources() {
        // v2.30.2: a candidate name bound to a DIFFERENT quest id in
        // any trusted identity source (dataset / season_overrides /
        // user_overrides) must never be offered for this quest.
        let dir = TestDir::new("prop-bound-elsewhere");
        fs::write(
            dir.0.join("tarkov-meta.json"),
            r#"{"quests":{"111111111111111111111111":{"name":"Dataset Bound"}}}"#,
        )
        .unwrap();
        fs::write(
            dir.0.join("season_overrides.json"),
            r#"{"quests":{"222222222222222222222222":{"name":"Season Bound"}}}"#,
        )
        .unwrap();
        fs::write(
            dir.0.join("user_overrides.json"),
            r#"{"quests":{"333333333333333333333333":{"name":"User Bound"}}}"#,
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let q1 = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let unids = vec![(q1.clone(), Some("Mechanic".to_string()))];
        let cands = vec![
            // Case/punctuation variants still match the binding via
            // the shared normalization idiom.
            make_cand("DATASET BOUND!", "Mechanic", "DATASET BOUND!", "TASK_DETAIL", "2026-12-29T01:00:00Z"),
            make_cand("Season Bound", "Mechanic", "SEASON BOUND", "TASK_DETAIL", "2026-12-29T01:01:00Z"),
            make_cand("User Bound", "Mechanic", "USER BOUND", "TASK_DETAIL", "2026-12-29T01:02:00Z"),
            make_cand("Free Name", "Mechanic", "FREE NAME", "TASK_DETAIL", "2026-12-29T01:03:00Z"),
        ];
        let (by_q, cands_by_q, all) = compute_quest_proposals(&unids, &cands, &meta, &[]);
        assert!(by_q.is_empty());
        assert!(all.is_empty());
        let listed = cands_by_q.get(&q1).expect("unbound candidate still listed");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Free Name");

        // A lone candidate that is bound elsewhere yields no proposal
        // and no list: the quest simply stays unidentified.
        let only_bound = vec![make_cand(
            "Dataset Bound",
            "Mechanic",
            "DATASET BOUND",
            "TASK_DETAIL",
            "2026-12-29T01:00:00Z",
        )];
        let (by_q, cands_by_q, all) = compute_quest_proposals(&unids, &only_bound, &meta, &[]);
        assert!(by_q.is_empty());
        assert!(cands_by_q.is_empty());
        assert!(all.is_empty());
    }

    #[test]
    fn proposals_same_id_binding_not_excluded() {
        // v2.30.2: re-confirming a name already bound to THIS quest id
        // (the owner's own earlier confirmation) stays eligible.
        let dir = TestDir::new("prop-bound-same-id");
        let q1 = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        fs::write(
            dir.0.join("user_overrides.json"),
            format!(r#"{{"quests":{{"{q1}":{{"name":"Own Name"}}}}}}"#),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let unids = vec![(q1.clone(), Some("Mechanic".to_string()))];
        let cands = vec![make_cand(
            "Own Name",
            "Mechanic",
            "OWN NAME",
            "TASK_DETAIL",
            "2026-12-29T01:00:00Z",
        )];
        let (by_q, _cands_by_q, all) = compute_quest_proposals(&unids, &cands, &meta, &[]);
        assert_eq!(by_q.get(&q1).unwrap().name, "Own Name");
        assert_eq!(all.len(), 1);
    }

    #[test]
    fn proposals_rejection_suppresses_pair_only() {
        let dir = TestDir::new("prop-reject");
        let meta = Meta::load(&dir.0);
        let q1 = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let q2 = "bbbbbbbbbbbbbbbbbbbbbbbb".to_string();
        let unids = vec![
            (q1.clone(), Some("Mechanic".to_string())),
            (q2.clone(), Some("Prapor".to_string())),
        ];
        let cands = vec![
            make_cand("Wrong Name", "Mechanic", "WRONG", "TASK_DETAIL", "2026-12-29T01:00:00Z"),
            make_cand("Good Name", "Prapor", "GOOD", "TASK_DETAIL", "2026-12-29T01:00:00Z"),
        ];
        let rejections = vec![QuestRejection {
            quest_id: q1.clone(),
            name: "wrong-name!".into(),
            rejected_utc: Some("2026-12-29T02:00:00Z".into()),
        }];
        let (by_q, cands_by_q, all) = compute_quest_proposals(&unids, &cands, &meta, &rejections);
        assert!(!by_q.contains_key(&q1));
        assert!(!cands_by_q.contains_key(&q1));
        assert_eq!(by_q.get(&q2).unwrap().name, "Good Name");
        assert_eq!(all.len(), 1);
    }

    fn write_chain_meta(dir: &TestDir) {
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": { "5a7c2eca46aef81a7ca2145d": "Mechanic" },
                "quests": {
                    "111111111111111111111111": {"name": "Chain Start", "trader": "Mechanic"},
                    "222222222222222222222222": {"name": "Chain Middle", "trader": "Mechanic", "requires": ["111111111111111111111111"]},
                    "333333333333333333333333": {"name": "Chain End", "trader": "Mechanic", "requires": ["222222222222222222222222"]}
                }
            })
            .to_string(),
        )
        .unwrap();
    }

    #[test]
    fn identity_inference_single_candidate_proposes() {
        let dir = TestDir::new("infer-single");
        write_chain_meta(&dir);
        let meta = Meta::load(&dir.0);
        let uid = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let unids = vec![(uid.clone(), Some("Mechanic".to_string()), Some(200))];
        let mut states = HashMap::new();
        states.insert("111111111111111111111111".to_string(), "completed".to_string());
        states.insert(uid.clone(), "active".to_string());
        let mut cts = HashMap::new();
        cts.insert("111111111111111111111111".to_string(), 100);
        let (props, lists) = compute_identity_inference(&unids, &states, &cts, &meta, &[]);
        let p = props.get(&uid).expect("expected an inferred proposal");
        assert_eq!(p.name, "Chain Middle");
        assert_eq!(p.candidate_quest_id, "222222222222222222222222");
        assert!(p.reason.contains("before picking this up"), "reason: {}", p.reason);
        assert!(lists.is_empty());
    }

    #[test]
    fn identity_inference_branch_lists_then_elimination_proposes() {
        let dir = TestDir::new("infer-branch");
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": { "5a7c2eca46aef81a7ca2145d": "Mechanic" },
                "quests": {
                    "111111111111111111111111": {"name": "Chain Start", "trader": "Mechanic"},
                    "222222222222222222222222": {"name": "Branch One", "trader": "Mechanic", "requires": ["111111111111111111111111"]},
                    "333333333333333333333333": {"name": "Branch Two", "trader": "Mechanic", "requires": ["111111111111111111111111"]}
                }
            })
            .to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let uid = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let unids = vec![(uid.clone(), Some("Mechanic".to_string()), None)];
        let mut states = HashMap::new();
        states.insert("111111111111111111111111".to_string(), "completed".to_string());
        states.insert(uid.clone(), "active".to_string());
        // Two unbound successors -> no proposal, both listed.
        let (props, lists) = compute_identity_inference(&unids, &states, &HashMap::new(), &meta, &[]);
        assert!(props.is_empty());
        assert_eq!(lists.get(&uid).map(|v| v.len()), Some(2));
        // Bind Branch One under its own id -> eliminated. A single untimed
        // candidate still only lists: proposals need the timing signal.
        states.insert("222222222222222222222222".to_string(), "active".to_string());
        let (props2, lists2) = compute_identity_inference(&unids, &states, &HashMap::new(), &meta, &[]);
        assert!(props2.is_empty());
        assert_eq!(lists2.get(&uid).map(|v| v.len()), Some(1));
        // With completion-before-start timing, Branch Two proposes.
        let unids_t = vec![(uid.clone(), Some("Mechanic".to_string()), Some(200))];
        let mut cts = HashMap::new();
        cts.insert("111111111111111111111111".to_string(), 100);
        let (props3, _) = compute_identity_inference(&unids_t, &states, &cts, &meta, &[]);
        assert_eq!(props3.get(&uid).map(|p| p.name.as_str()), Some("Branch Two"));
    }

    #[test]
    fn identity_inference_causal_order_excludes_late_unlock() {
        // A successor cannot explain a pickup that started BEFORE its
        // predecessor completed (the live Therapist-ghost / Supply Plans
        // case): with both timestamps known and start < completion, the
        // edge is skipped entirely.
        let dir = TestDir::new("infer-causal");
        write_chain_meta(&dir);
        let meta = Meta::load(&dir.0);
        let uid = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let unids = vec![(uid.clone(), Some("Mechanic".to_string()), Some(50))];
        let mut states = HashMap::new();
        states.insert("111111111111111111111111".to_string(), "completed".to_string());
        states.insert(uid.clone(), "completed".to_string());
        let mut cts = HashMap::new();
        cts.insert("111111111111111111111111".to_string(), 100);
        let (props, lists) = compute_identity_inference(&unids, &states, &cts, &meta, &[]);
        assert!(props.is_empty());
        assert!(lists.is_empty());
    }

    #[test]
    fn identity_inference_outside_graph_gets_nothing() {
        let dir = TestDir::new("infer-ghost");
        write_chain_meta(&dir);
        let meta = Meta::load(&dir.0);
        let uid = "6180385770bf5a029372b9ad".to_string();
        let unids = vec![(uid.clone(), Some("Therapist".to_string()), None)];
        let mut states = HashMap::new();
        states.insert(uid.clone(), "completed".to_string());
        let (props, lists) = compute_identity_inference(&unids, &states, &HashMap::new(), &meta, &[]);
        assert!(props.is_empty());
        assert!(lists.is_empty());
    }

    #[test]
    fn identity_inference_rejection_suppresses() {
        let dir = TestDir::new("infer-reject");
        write_chain_meta(&dir);
        let meta = Meta::load(&dir.0);
        let uid = "aaaaaaaaaaaaaaaaaaaaaaaa".to_string();
        let unids = vec![(uid.clone(), Some("Mechanic".to_string()), None)];
        let mut states = HashMap::new();
        states.insert("111111111111111111111111".to_string(), "completed".to_string());
        states.insert(uid.clone(), "active".to_string());
        let rej = vec![QuestRejection {
            quest_id: uid.clone(),
            name: "chain-middle".into(),
            rejected_utc: None,
        }];
        let (props, lists) = compute_identity_inference(&unids, &states, &HashMap::new(), &meta, &rej);
        assert!(props.is_empty());
        assert!(lists.is_empty());
    }

    #[test]
    fn snapshot_inferred_proposal_attached() {
        let dir = TestDir::new("infer-snap");
        write_chain_meta(&dir);
        let meta = Meta::load(&dir.0);
        let trader_id = "5a7c2eca46aef81a7ca2145d";
        let evs = vec![
            Event {
                id: "e1".into(),
                v: 1,
                ts: 100,
                kind: "quest.finished".into(),
                session: Some("s1".into()),
                data: json!({"quest": "111111111111111111111111", "trader": trader_id}),
            },
            Event {
                id: "e2".into(),
                v: 1,
                ts: 200,
                kind: "quest.started".into(),
                session: Some("s1".into()),
                data: json!({"quest": "aaaaaaaaaaaaaaaaaaaaaaaa", "trader": trader_id}),
            },
        ];
        let snap = build_snapshot(&evs, &Manual::default(), &meta, &Cursor::default());
        let q = snap["quests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["id"] == json!("aaaaaaaaaaaaaaaaaaaaaaaa"))
            .expect("unidentified quest present");
        assert_eq!(q["unidentified"], json!(true));
        assert_eq!(q["inferred_proposal"]["name"], json!("Chain Middle"));
        assert_eq!(
            q["inferred_proposal"]["candidate_quest_id"],
            json!("222222222222222222222222")
        );
    }

    #[test]
    fn v2241_curated_night_only_flag_reaches_snapshot() {
        let dir = TestDir::new("night-only");
        fs::write(
            dir.0.join("tarkov-meta.json"),
            r#"{"quests":{"111111111111111111111111":{"name":"Night Sweep"},"222222222222222222222222":{"name":"Day Errand"}}}"#,
        )
        .unwrap();
        fs::write(
            dir.0.join("season_overrides.json"),
            r#"{"night_only_quests":["Night Sweep"]}"#,
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let trader_id = "5a7c2eca46aef81a7ca2145d";
        let evs = vec![
            Event {
                id: "e1".into(),
                v: 1,
                ts: 100,
                kind: "quest.started".into(),
                session: Some("s1".into()),
                data: json!({"quest": "111111111111111111111111", "trader": trader_id}),
            },
            Event {
                id: "e2".into(),
                v: 1,
                ts: 110,
                kind: "quest.started".into(),
                session: Some("s1".into()),
                data: json!({"quest": "222222222222222222222222", "trader": trader_id}),
            },
        ];
        let snap = build_snapshot(&evs, &Manual::default(), &meta, &Cursor::default());
        let quests = snap["quests"].as_array().unwrap();
        let sweep = quests
            .iter()
            .find(|q| q["id"] == json!("111111111111111111111111"))
            .expect("Night Sweep present");
        assert_eq!(sweep["night_only"], json!(true));
        let day = quests
            .iter()
            .find(|q| q["id"] == json!("222222222222222222222222"))
            .expect("Day Errand present");
        assert!(day.get("night_only").is_none());
    }

    #[test]
    #[test]
    fn v211_daily_objectives_record_and_snapshot_attach() {
        let dir = TestDir::new("daily-obj");
        let tid_therapist = "54cb50c76803fa8b248b4571";
        let tpl_elim = "6180385770bf5a029372b9ad";
        let tpl_expl = "6180385770bf5a029372b9aa";
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::json!({
                "daily_templates": [tpl_elim, tpl_expl],
                "daily_template_types": { tpl_elim: "Elimination", tpl_expl: "Exploration" },
                "quests": {},
                "traders": {}
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": { tid_therapist: "Therapist" },
                "quests": {},
                "items": { "x": "y" }
            })
            .to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        assert!(meta.is_daily_template(tpl_elim));
        assert_eq!(meta.daily_template_type(tpl_elim), Some("Elimination"));

        let started = 1735689600; // 2025-01-01T00:00:00Z
        let ev = Event {
            id: "ev1".into(),
            v: 1,
            ts: started,
            kind: "quest.started".into(),
            session: Some("s1".into()),
            data: json!({ "quest": tpl_elim, "trader": tid_therapist }),
        };
        let evs = vec![ev.clone()];
        let inst = active_daily_instances(&evs, &meta);
        assert_eq!(inst.len(), 1);
        assert_eq!(inst[0].trader, "Therapist");

        // Persist events so record_daily_objectives can pair them.
        fs::write(
            dir.0.join("events.ndjson"),
            serde_json::to_string(&ev).unwrap() + "\n",
        )
        .unwrap();
        let objs = vec!["Eliminate 10 Scavs on Customs".to_string()];
        let stored = record_daily_objectives(&dir.0, &meta, "Therapist", "Elimination", &objs, "2025-01-01T01:00:00Z")
            .unwrap();
        assert_eq!(stored, Some((tpl_elim.to_string(), true)));
        // Identical re-store is a no-change.
        let again = record_daily_objectives(&dir.0, &meta, "Therapist", "Elimination", &objs, "2025-01-01T01:00:00Z")
            .unwrap();
        assert_eq!(again, Some((tpl_elim.to_string(), false)));
        // Wrong trader never attaches.
        let wrong = record_daily_objectives(&dir.0, &meta, "Prapor", "Elimination", &objs, "2025-01-01T01:00:00Z")
            .unwrap();
        assert_eq!(wrong, None);

        // Snapshot: fresh capture attaches to the active row.
        let manual = load_manual(&dir.0);
        let snap = build_snapshot_full(
            &evs,
            &manual,
            &meta,
            &Cursor::default(),
            &Anchors::embedded_default(),
            &[],
        );
        let row = snap["dailies"].as_array().unwrap().iter().find(|d| d["id"] == tpl_elim).unwrap();
        assert_eq!(row["objectives"][0], "Eliminate 10 Scavs on Customs");

        // Stale capture (predates this instance) must NOT attach.
        let mut stale_manual = manual.clone();
        stale_manual.daily_objectives.insert(
            tpl_elim.to_string(),
            DailyObjectives {
                trader: "Therapist".into(),
                objectives: objs.clone(),
                captured_utc: Some("2024-12-31T23:00:00Z".into()),
            },
        );
        let snap2 = build_snapshot_full(
            &evs,
            &stale_manual,
            &meta,
            &Cursor::default(),
            &Anchors::embedded_default(),
            &[],
        );
        let row2 = snap2["dailies"].as_array().unwrap().iter().find(|d| d["id"] == tpl_elim).unwrap();
        assert!(row2.get("objectives").is_none());
    }

    #[test]
    fn v213_targets_routes_order_progress_and_gates() {
        let dir = TestDir::new("targets");
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::json!({
                "daily_templates": [],
                "quests": {},
                "traders": {},
                "target_chains": { "story": ["Chain One", "Chain Two", "Chain Three"] },
                "targets": [
                    { "id": "root-t", "title": "Root Target", "kind": "root", "root": "Root Quest",
                      "level_gate": 40, "ll_gates": { "Prapor": 4 } },
                    { "id": "until-t", "title": "Until Target", "kind": "chain_until", "chain": "story",
                      "until": "Chain Two" },
                    { "id": "either-t", "title": "Either Target", "kind": "chain_either", "chain": "story",
                      "until_before": "Chain One", "either": ["Chain Two", "Chain Three"] }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": {},
                "items": { "x": "y" },
                "quests": {
                    "qa": { "name": "Quest A", "trader": "Prapor", "experience": 100, "requires": [] },
                    "qb": { "name": "Quest B", "trader": "Prapor", "experience": 200, "requires": ["qa"] },
                    "qr": { "name": "Root Quest", "trader": "Fence", "experience": 400, "requires": ["qb", "qa"] },
                    "c1": { "name": "Chain One", "trader": "Prapor", "experience": 10, "requires": [] },
                    "c2": { "name": "Chain Two", "trader": "Prapor", "experience": 20, "requires": [] },
                    "c3": { "name": "Chain Three", "trader": "Prapor", "experience": 30, "requires": [] }
                }
            })
            .to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        assert_eq!(meta.targets().len(), 3);
        let quest_list = vec![json!({ "id": "qa", "name": "Quest A", "state": "completed" })];
        let targets = compute_targets(&meta, &quest_list, &Manual::default(), 30);
        assert_eq!(targets.len(), 3);

        let root = &targets[0];
        let names: Vec<&str> = root["steps"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["Quest A", "Quest B", "Root Quest"], "dependency order");
        assert_eq!(root["steps_done"], 1);
        assert_eq!(root["steps_total"], 3);
        assert_eq!(root["route_exp"], 600);
        assert_eq!(root["gates"][0]["met"], false, "level 30 < gate 40");
        assert_eq!(root["gates"][1]["label"], "Prapor LL4");
        assert_eq!(root["achieved"], false);

        let until = &targets[1];
        let unames: Vec<&str> = until["steps"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
        assert_eq!(unames, vec!["Chain One", "Chain Two"], "chain_until truncates after the gate quest");

        let either = &targets[2];
        assert_eq!(either["steps"].as_array().unwrap().len(), 3);
        assert_eq!(either["steps_total"], 2, "either-group counts once");
        assert_eq!(either["steps"][1]["either"], true);
        assert_eq!(either["route_exp"], 30, "prefix 10 + first either option 20");
    }

    #[test]
    fn v2131_targets_review_fixes() {
        // Helium review (Dec 30) caught three defects in compute_targets;
        // each assertion below pins one fix.
        let dir = TestDir::new("targets2");
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::json!({
                "daily_templates": [],
                "quests": {},
                "traders": {},
                "target_chains": { "story": ["Chain One", "Chain Two", "Chain Three"] },
                "targets": [
                    { "id": "either-t", "title": "Either", "kind": "chain_either", "chain": "story",
                      "until_before": "Chain One", "either": ["Chain Two", "Chain Three"] },
                    { "id": "missing-root", "title": "Missing Root", "kind": "root", "root": "No Such Quest" },
                    { "id": "bad-boundary", "title": "Bad Boundary", "kind": "chain_until", "chain": "story",
                      "until": "Chain Dos" }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": {},
                "items": { "x": "y" },
                "quests": {
                    "c1": { "name": "Chain One", "trader": "Prapor", "experience": 10, "requires": [] },
                    "c2": { "name": "Chain Two", "trader": "Prapor", "experience": 20, "requires": [] },
                    "c3": { "name": "Chain Three", "trader": "Prapor", "experience": 30, "requires": [] }
                }
            })
            .to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        // Chain Three (the SECOND either option) is completed.
        let quest_list = vec![json!({ "id": "c3", "name": "Chain Three", "state": "completed" })];
        let targets = compute_targets(&meta, &quest_list, &Manual::default(), 30);

        let either = &targets[0];
        assert_eq!(either["steps_done"], 1, "either group done via second option");
        assert_eq!(either["route_exp"], 10, "only the incomplete prefix step counts; satisfied either-group adds no EXP");

        let missing = &targets[1];
        assert_eq!(missing["steps"].as_array().unwrap().len(), 1);
        assert_eq!(missing["steps"][0]["missing"], true, "unresolvable root surfaces as missing, not an empty route");
        assert_eq!(missing["steps_total"], 1);
        assert_eq!(missing["achieved"], false);

        let bad = &targets[2];
        assert_eq!(bad["boundary_missing"], true, "unmatched until boundary is flagged");
        assert_eq!(bad["steps"].as_array().unwrap().len(), 3, "full chain shown with the flag");
    }

    #[test]
    fn v2131_chain_steps_resolve_override_only_quests() {
        // Regression: seasonal quests exist ONLY in season_overrides
        // (never in the dataset). v2.13 built its target name index from
        // the dataset alone, so every UNTAR chain step rendered as a
        // "Not in dataset" placeholder.
        let dir = TestDir::new("targets3");
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::json!({
                "daily_templates": [],
                "quests": {
                    "6b13e179f59dfc4a9f698e8d": { "name": "Override Quest", "trader": "Peacekeeper" }
                },
                "traders": {},
                "target_chains": { "story": ["Override Quest"] },
                "targets": [
                    { "id": "chain-t", "title": "Chain", "kind": "chain", "chain": "story" }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({ "traders": {}, "items": { "x": "y" }, "quests": {} }).to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let quest_list = vec![json!({
            "id": "6b13e179f59dfc4a9f698e8d", "name": "Override Quest", "state": "completed"
        })];
        let targets = compute_targets(&meta, &quest_list, &Manual::default(), 30);
        let step = &targets[0]["steps"][0];
        assert!(step.get("missing").is_none(), "override-only quest must resolve, got: {}", step);
        assert_eq!(step["trader"], "Peacekeeper");
        assert_eq!(step["state"], "completed");
        assert_eq!(targets[0]["steps_done"], 1);
    }

    #[test]
    fn v214_multipath_target_quest_done_trader_ll_open() {
        // Owner scenario: level 22, Peacekeeper LL2, Decapitate the Hydra DONE.
        // UNTAR Ammo Case barter requires Peacekeeper LL3 -> quest chain complete,
        // Peacekeeper LL3 still open, achieved = false.
        let dir = TestDir::new("v214-multipath");
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::json!({
                "daily_templates": [],
                "quests": {
                    "6b13e179f59dfc4a9f698e8d": { "name": "Peace Begins with Me", "trader": "Peacekeeper" },
                    "6b13f16371f5d06a080fb627": { "name": "Decapitate the Hydra", "trader": "Peacekeeper", "min_level": 15 }
                },
                "traders": {},
                "target_chains": { "untar": ["Peace Begins with Me", "Decapitate the Hydra"] },
                "targets": [
                    {
                        "id": "untar-ammo-case",
                        "title": "UNTAR Ammo Case",
                        "item_id": "6ae886501311b703c409831b",
                        "derive_paths": true,
                        "paths": [
                            {
                                "id": "untar-ammo-barter",
                                "label": "Quest-chain barter unlock",
                                "kind": "quest_barter",
                                "trader": "Peacekeeper",
                                "trader_ll": 3,
                                "chain": "untar",
                                "until": "Decapitate the Hydra",
                                "level_gate": 15,
                                "ll_gates": { "Peacekeeper": 3 }
                            }
                        ]
                    },
                    {
                        "id": "ammo-case",
                        "title": "Ammunition Case",
                        "item_id": "5aafbde786f774389d0cbc0f",
                        "derive_paths": true
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": {},
                "items": {
                    "6ae886501311b703c409831b": "UNTAR Ammo Case",
                    "5aafbde786f774389d0cbc0f": "Ammunition case",
                    "gp1": "Gunpowder Eagle",
                    "pb1": "Powerbank"
                },
                "item_icons": {
                    "6ae886501311b703c409831b": "https://assets.tarkov.dev/6ae886501311b703c409831b-icon.webp"
                },
                "quests": {
                    "q_courier": { "name": "The Courier", "trader": "Mechanic", "min_level": 10, "requires": [] },
                    "q_big": {
                        "name": "Big Customer",
                        "trader": "Prapor",
                        "min_level": 18,
                        "requires": [],
                        "item_rewards": [{ "item": "5aafbde786f774389d0cbc0f", "name": "Ammunition case", "count": 1 }]
                    }
                },
                "barters": [
                    {
                        "item": "6ae886501311b703c409831b",
                        "trader": "Peacekeeper",
                        "level": 3,
                        "requires": [
                            { "item": "5aafbde786f774389d0cbc0f", "name": "Ammunition case", "count": 1 },
                            { "item": "gp1", "name": "Gunpowder Eagle", "count": 3 }
                        ]
                    },
                    {
                        "item": "5aafbde786f774389d0cbc0f",
                        "trader": "Mechanic",
                        "level": 1,
                        "task_unlock": "q_courier",
                        "task_unlock_name": "The Courier",
                        "requires": [{ "item": "pb1", "name": "Powerbank", "count": 5 }]
                    },
                    {
                        "item": "5aafbde786f774389d0cbc0f",
                        "trader": "Ref",
                        "level": 2,
                        "requires": [{ "item": "pb1", "name": "GP coin", "count": 157.68 }]
                    }
                ],
                "trader_offers": [
                    {
                        "item": "5aafbde786f774389d0cbc0f",
                        "trader": "Mechanic",
                        "level": 2,
                        "price": 203190,
                        "currency": "RUB",
                        "price_rub": 203190
                    }
                ]
            })
            .to_string(),
        )
        .unwrap();

        let meta = Meta::load(&dir.0);
        let quest_list = vec![
            json!({ "id": "6b13e179f59dfc4a9f698e8d", "name": "Peace Begins with Me", "state": "completed" }),
            json!({ "id": "6b13f16371f5d06a080fb627", "name": "Decapitate the Hydra", "state": "completed" }),
        ];
        let mut manual = Manual::default();
        manual.trader_state.insert(
            "Peacekeeper".to_string(),
            TraderState { ll: Some(2), rep: Some(0.2), captured_utc: None },
        );
        manual.trader_state.insert(
            "Mechanic".to_string(),
            TraderState { ll: Some(2), rep: Some(0.3), captured_utc: None },
        );

        let targets = compute_targets(&meta, &quest_list, &manual, 22);
        assert_eq!(targets.len(), 2);

        // UNTAR Ammo Case: quest chain complete, Peacekeeper LL3 STILL OPEN, no duplicate dataset Peacekeeper barter.
        let untar = &targets[0];
        assert_eq!(untar["id"], "untar-ammo-case");
        assert_eq!(untar["achieved"], false);
        assert_eq!(untar["paths_count"], 1, "untasked dataset Peacekeeper barter should not duplicate curated path");
        let p = &untar["paths"][0];
        assert_eq!(p["steps_complete"], true);
        assert_eq!(p["steps_done"], 2);
        assert_eq!(p["steps_total"], 2);
        assert_eq!(p["gates_met"], false);
        assert_eq!(p["status"], "blocked");
        let summary = p["status_summary"].as_str().unwrap();
        assert!(summary.contains("Quest chain complete"), "got: {summary}");
        assert!(summary.contains("Peacekeeper LL3"), "got: {summary}");
        assert!(summary.contains("still open"), "got: {summary}");
        assert_eq!(p["requires_items"].as_array().unwrap().len(), 2, "enriched barter ingredients");

        // Now raise Peacekeeper to LL3 -> path becomes available and target achieved.
        manual.trader_state.get_mut("Peacekeeper").unwrap().ll = Some(3);
        let targets_ll3 = compute_targets(&meta, &quest_list, &manual, 22);
        assert_eq!(targets_ll3[0]["achieved"], true);
        assert_eq!(targets_ll3[0]["paths"][0]["status"], "available");

        // Regular Ammunition Case: separate target with derived trader purchase, barters (fractional GP coin), and quest reward.
        let reg = &targets[1];
        assert_eq!(reg["id"], "ammo-case");
        let rpaths = reg["paths"].as_array().unwrap();
        assert_eq!(rpaths.len(), 4);
        assert!(rpaths.iter().any(|x| x["kind"] == "trader_purchase" && x["price_label"] == "203,190 RUB"));
        assert!(rpaths.iter().any(|x| x["kind"] == "quest_barter" && x["trader"] == "Mechanic"));
        assert!(rpaths.iter().any(|x| x["kind"] == "barter" && x["trader"] == "Ref"));
        assert!(rpaths.iter().any(|x| x["kind"] == "quest_reward" && x["trader"] == "Prapor"));
        // v2.19: routes present by LIVE PROXIMITY (the owner's kind
        // order is only the tiebreak). The Mechanic LL2 purchase is
        // available right now (Mechanic LL2 held, no steps) -> ready
        // class first. The quest-unlock barter and the quest reward are
        // both gates-met with 1 step left -> kind order breaks the tie
        // (quest_barter before quest_reward). The Ref barter is
        // gate-blocked (no Ref standing) -> last.
        let kinds: Vec<&str> = rpaths.iter().map(|x| x["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            vec!["trader_purchase", "quest_barter", "quest_reward", "barter"],
            "route proximity order"
        );
        assert_eq!(rpaths[0]["proximity"], "ready");
        assert_eq!(rpaths[3]["proximity"], "blocked");
        assert_eq!(reg["achieved"], true, "an available route achieves the target");
        // v2.19 fractional-count regression: the dataset's GP coin
        // requirement (157.68) must surface as a whole-item count.
        let ref_barter = rpaths.iter().find(|x| x["kind"] == "barter").unwrap();
        let gp = ref_barter["requires_items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "GP coin")
            .unwrap();
        assert_eq!(gp["count"], 158, "fractional barter counts ceil to whole items");
    }

    #[test]
    fn v219_ref_gate_and_rep_bar_share_one_derivation() {
        // The Ref divergence: Jesse's hub showed the NEED REP bar
        // claiming Ref LL2 requirements "met" while the Ammo Case route
        // gate blocked on Ref LL2. Two derivations disagreed — the bar
        // treated Ref's never-captured rep (unknown) as not-unmet, and
        // the gates read only the captured badge via an exact-key
        // lookup. Both now share scoring::current_trader_ll, and "met"
        // requires a KNOWN rep at/above the threshold.
        let dir = TestDir::new("v219-ref");
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::json!({ "daily_templates": [], "quests": {}, "traders": {}, "targets": [] }).to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({ "traders": {}, "items": {}, "quests": {} }).to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let mut ll_gates = HashMap::new();
        ll_gates.insert("Ref".to_string(), 2);

        // Case A: badge LL1 captured, rep never captured, level 24.
        // Gate reads the badge (current 1, unmet); the bar must not
        // claim the requirements are met.
        let mut manual = Manual::default();
        manual.trader_state.insert(
            "Ref".to_string(),
            TraderState { ll: Some(1), rep: None, captured_utc: None },
        );
        let gates = eval_target_gates(None, &ll_gates, None, None, None, &manual, 24, &meta);
        let g = gates.iter().find(|g| g["kind"] == "trader_ll").unwrap();
        assert_eq!(g["current"], 1);
        assert_eq!(g["met"], false);
        let toggles = scoring::compute_rep_toggles_with_state(
            24,
            &BTreeMap::new(),
            &manual.trader_state,
            &meta,
            &Anchors::embedded_default(),
        );
        let ref_toggle = toggles.iter().find(|t| t.trader == "Ref").unwrap();
        assert_eq!(ref_toggle.current_ll, Some(1));
        assert_ne!(
            ref_toggle.binding_gap.as_deref(),
            Some("met"),
            "unknown rep must never read as requirements met"
        );

        // Case B: rep captured at 0.30 (>= LL2's 0.25) at level 24 ->
        // the shared derivation raises the effective LL to 2 even
        // though the badge still says 1, and the gate is met.
        manual.trader_state.get_mut("Ref").unwrap().rep = Some(0.30);
        let gates = eval_target_gates(None, &ll_gates, None, None, None, &manual, 24, &meta);
        let g = gates.iter().find(|g| g["kind"] == "trader_ll").unwrap();
        assert_eq!(g["current"], 2);
        assert_eq!(g["met"], true);
    }

    #[test]
    fn v219_loot_unified_rows_merge_trader_and_flea() {
        let dir = TestDir::new("v219-loot-unified");
        let meta_json = json!({
            "version": 3,
            "items": { "b1": "Bolts", "f1": "Fuel tank" },
            "item_market": {
                "b1": {"w": 1, "h": 1, "s": 1, "g": "barter", "t": "Therapist", "tp": 30000, "tps": 30000, "fp": 45000, "fps": 45000, "fo": 22},
                "f1": {"w": 2, "h": 2, "s": 4, "g": "fuel", "t": "Jaeger", "tp": 60000, "tps": 15000, "fp": 160000, "fps": 40000, "fo": 8}
            },
            "flea_meta": {"source": "regular", "min_level": 15, "enabled": true}
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);
        let loot = compute_loot_rankings(&meta, &[], 20, 10, None, &[]);
        let unified = loot["unified"].as_array().unwrap();
        assert_eq!(unified.len(), 2);
        let bolts = unified.iter().find(|r| r["name"] == "Bolts").unwrap();
        assert_eq!(bolts["trader_price"], 30000);
        assert_eq!(bolts["trader_pps"], 30000);
        assert_eq!(bolts["sell_to"], "Therapist");
        assert_eq!(bolts["flea_price"], 45000);
        assert_eq!(bolts["flea_pps"], 45000);
        assert_eq!(bolts["offers"], 22);
        assert_eq!(bolts["flea_vs_trader"], 15000);
        // Ranked by best per-slot across both markets: Bolts 45k > Fuel 40k.
        assert_eq!(unified[0]["name"], "Bolts");
        // Legacy leaderboards remain for other consumers.
        assert_eq!(loot["best_trader"].as_array().unwrap().len(), 2);
        assert_eq!(loot["best_flea"].as_array().unwrap().len(), 2);
    }

    #[test]
    #[test]
    fn v230_digest_zones_and_unnamed_quest_items() {
        // Raw zone IDs never print: a shoot objective zoned to a
        // dataset ID reads as a plain kill line.
        let mut s = os("shoot");
        s.targets = vec!["assaultGroup".into(), "Marksman".into(), "Savage".into()];
        s.count = 5;
        s.zones = vec!["Killnewoil".into()];
        assert_eq!(build_quest_digest(&[s], &[]), "Kill Scavs ×5");
        // A zone string that already reads as a human name prints.
        let mut s2 = os("shoot");
        s2.targets = vec!["Any".into()];
        s2.count = 3;
        s2.zones = vec!["Health Resort".into()];
        assert_eq!(
            build_quest_digest(&[s2], &[]),
            "Kill any target ×3 @ Health Resort"
        );
        // findQuestItem with a named item + ID zone: no @ suffix.
        let mut f = os("findQuestItem");
        f.quest_item = Some("Mysterious Case".into());
        f.zones = vec!["quest_zone_hide_2st_mech".into()];
        assert_eq!(build_quest_digest(&[f], &[]), "Obtain Mysterious Case");
        // Unresolved quest items surface as unnamed-item lines
        // instead of vanishing from the digest.
        let unnamed = os("findQuestItem");
        assert_eq!(
            build_quest_digest(&[unnamed], &[]),
            "Obtain quest item — name not published yet"
        );
        let unnamed_give = os("giveQuestItem");
        assert_eq!(
            build_quest_digest(&[unnamed_give], &[]),
            "Hand over quest item — name not published yet"
        );
        // A visit to an ID-only zone falls back to the objective's
        // own wording…
        let mut v = os("visit");
        v.zones = vec!["prapor_hq_area_check_1".into()];
        let wording = vec!["Visit Prapor's office in the command bunker".to_string()];
        assert_eq!(
            build_quest_digest(&[v], &wording),
            "Visit Prapor's office in the command bunker"
        );
        // …and with no wording available, produces no part — the
        // client falls back to the objective text. Never the raw ID.
        let mut v2 = os("visit");
        v2.zones = vec!["prapor_hq_area_check_1".into()];
        assert_eq!(build_quest_digest(&[v2], &[]), "");
    }

    #[test]
    fn v230_targets_owned_status_variant_and_stamps() {
        let dir = TestDir::new("v230-targets");
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::json!({
                "quests": {
                    "aaaa14001f3b0c00000000aa": { "name": "Radio Silence", "trader": "Peacekeeper", "objectives": [] },
                    "aaaa13e179f59dfc4a9f698e": { "name": "Peace Begins with Me", "trader": "Peacekeeper", "objectives": ["Do the thing"] }
                },
                "target_chains": { "untar": ["Peace Begins with Me", "Radio Silence"] },
                "targets": [
                    { "id": "medkit-case", "title": "Medkit Case", "item_id": "item1", "derive_paths": true,
                      "variant_of": "untar-medkit-case", "slots": 64 },
                    { "id": "untar-line-t", "title": "Line", "kind": "chain", "chain": "untar" },
                    { "id": "zoned-t", "title": "Zoned", "kind": "root", "root": "Zoned Quest [PVP ZONE]" }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": {},
                "items": { "item1": "Medkit Case" },
                "quests": {
                    "qzone": { "name": "Zoned Quest [PVP ZONE]", "trader": "Prapor", "experience": 100, "requires": [], "objectives": ["Objective text"] }
                },
                "barters": [
                    { "item": "item1", "trader": "Therapist", "level": 1, "requires": [] }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let mut manual = Manual::default();
        manual.trader_state.insert(
            "Therapist".to_string(),
            TraderState { ll: Some(1), rep: None, captured_utc: None },
        );
        let targets = compute_targets(&meta, &[], &manual, 20);
        assert_eq!(targets.len(), 3);

        // The barter is open (Therapist LL1 held, no steps) -> the
        // target is achieved and its primary status says OWNED,
        // not "Available to barter".
        let case = &targets[0];
        assert_eq!(case["achieved"], true);
        assert_eq!(case["primary_status"], "owned");
        assert_eq!(case["primary_status_summary"], "In your stash");
        assert_eq!(case["variant_of"], "untar-medkit-case");
        assert_eq!(case["slots"], 64);

        // Chain steps carry the explicit documentation stamp: the
        // override quest WITH objectives is documented; the one
        // with an empty list (the post-Vanguard shape) is stamped
        // false instead of leaving the field absent.
        let line = &targets[1];
        let steps = line["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0]["objectives_documented"], true);
        assert_eq!(steps[1]["name"], "Radio Silence");
        assert_eq!(steps[1]["objectives_documented"], false);

        // [PVP ZONE] dataset tags never reach step lists.
        let zoned = &targets[2];
        assert_eq!(zoned["steps"][0]["name"], "Zoned Quest");
        assert_eq!(zoned["steps"][0]["objectives_documented"], true);
    }

    #[test]
    fn v230_chain_groups_stamp_fork_and_bad_nests_are_dropped() {
        let write_meta = |dir: &TestDir, groups: serde_json::Value| {
            fs::write(
                dir.0.join("season_overrides.json"),
                serde_json::json!({
                    "quests": {
                        "g1": { "name": "Alpha", "trader": "Prapor", "objectives": ["a"] },
                        "g2": { "name": "Beta", "trader": "Prapor", "objectives": ["b"] },
                        "g3": { "name": "Gamma", "trader": "Prapor", "objectives": ["c"] },
                        "g4": { "name": "Delta", "trader": "Prapor", "objectives": ["d"] }
                    },
                    "target_chains": { "untar": ["Alpha", "Beta", "Gamma", "Delta"] },
                    "target_chain_groups": groups,
                    "targets": [
                        { "id": "line-t", "title": "Line", "kind": "chain", "chain": "untar" }
                    ]
                })
                .to_string(),
            )
            .unwrap();
            fs::write(
                dir.0.join("tarkov-meta.json"),
                serde_json::json!({ "traders": {}, "items": {}, "quests": {} }).to_string(),
            )
            .unwrap();
        };

        // Well-formed group stamps both members with a shared id +
        // the join note; single-member and empty-name groups are
        // dropped at load and stamp nothing.
        let dir = TestDir::new("v230-groups");
        write_meta(
            &dir,
            serde_json::json!({ "untar": [
                { "members": ["Beta", "Gamma"], "note": "Both required before Delta" },
                { "members": ["Delta"] },
                { "members": ["", "Alpha"] }
            ] }),
        );
        let meta = Meta::load(&dir.0);
        let targets = compute_targets(&meta, &[], &Manual::default(), 20);
        let steps = targets[0]["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 4);
        assert!(steps[0].get("group").is_none(), "Alpha ungrouped");
        assert_eq!(steps[1]["group"], "untar#0");
        assert_eq!(steps[2]["group"], "untar#0");
        assert_eq!(steps[1]["group_note"], "Both required before Delta");
        assert!(steps[3].get("group").is_none(), "Delta ungrouped");

        // A malformed groups payload (wrong type entirely) fails
        // only the lenient side parse: targets and steps still
        // load, ungrouped — the main overrides parse is untouched.
        let dir2 = TestDir::new("v230-groups-bad");
        write_meta(&dir2, serde_json::json!({ "untar": "notalist" }));
        let meta2 = Meta::load(&dir2.0);
        let targets2 = compute_targets(&meta2, &[], &Manual::default(), 20);
        assert_eq!(targets2.len(), 1);
        let steps2 = targets2[0]["steps"].as_array().unwrap();
        assert_eq!(steps2.len(), 4);
        assert!(steps2.iter().all(|s| s.get("group").is_none()));
    }

    #[test]
    fn v230_dataset_external_unlock_without_name_is_unknown_step() {
        let dir = TestDir::new("v230-unknown-step");
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::json!({
                "quests": {},
                "targets": [
                    { "id": "case-t", "title": "Case", "item_id": "item1", "derive_paths": true }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": {},
                "items": { "item1": "Some Case" },
                "quests": {},
                "barters": [
                    { "item": "item1", "trader": "Mechanic", "level": 1,
                      "task_unlock": "deadbeefdeadbeefdeadbeef", "requires": [] }
                ]
            })
            .to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let targets = compute_targets(&meta, &[], &Manual::default(), 20);
        let paths = targets[0]["paths"].as_array().unwrap();
        let qb = paths
            .iter()
            .find(|p| p["kind"] == "quest_barter")
            .expect("quest-unlock barter path");
        let st = &qb["steps"][0];
        assert_eq!(st["name"], "Unknown step", "never the raw quest id");
        assert_eq!(st["missing"], true);
        assert_eq!(st["id"], "deadbeefdeadbeefdeadbeef", "the id itself is preserved");
    }

    #[test]
    fn v230_shipped_overrides_carry_no_machine_tokens() {
        // Data lint over the SHIPPED season_overrides.json: no
        // hand-authored objective or quest name may carry a machine
        // token — an `eol_` zone id pasted as a parenthetical, a
        // raw bot key, or a 24-hex quest ID. (The dataset is clean;
        // these leaks were ours, in the curated file.)
        fn paren_contents(t: &str) -> Vec<String> {
            let mut out = Vec::new();
            let mut depth = 0usize;
            let mut cur = String::new();
            for ch in t.chars() {
                match ch {
                    '(' => {
                        depth += 1;
                        if depth > 1 {
                            cur.push(ch);
                        }
                    }
                    ')' => {
                        if depth == 1 {
                            out.push(cur.clone());
                            cur.clear();
                        } else if depth > 1 {
                            cur.push(ch);
                        }
                        depth = depth.saturating_sub(1);
                    }
                    _ => {
                        if depth >= 1 {
                            cur.push(ch);
                        }
                    }
                }
            }
            out
        }
        fn has_camel_hump(s: &str) -> bool {
            let cs: Vec<char> = s.chars().collect();
            cs.windows(2).any(|w| w[0].is_lowercase() && w[1].is_uppercase())
        }
        fn has_hex24(t: &str) -> bool {
            let cs: Vec<char> = t.chars().collect();
            let mut run = 0usize;
            for c in cs.iter().chain(std::iter::once(&' ')) {
                if c.is_ascii_hexdigit() {
                    run += 1;
                } else {
                    if run == 24 {
                        return true;
                    }
                    run = 0;
                }
            }
            false
        }
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/data/season_overrides.json");
        let raw = fs::read_to_string(path).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        let quests = v["quests"].as_object().unwrap();
        let mut checked = 0usize;
        for (qid, q) in quests {
            let mut texts: Vec<&str> = Vec::new();
            if let Some(n) = q["name"].as_str() {
                texts.push(n);
            }
            if let Some(objs) = q["objectives"].as_array() {
                texts.extend(objs.iter().filter_map(|o| o.as_str()));
            }
            for t in texts {
                checked += 1;
                assert!(
                    !t.contains("eol_") && !t.contains("_eol"),
                    "eol machine token in {qid}: {t}"
                );
                assert!(!has_hex24(t), "24-hex id in {qid}: {t}");
                for c in paren_contents(t) {
                    let single_token = !c.contains(' ');
                    assert!(
                        !single_token || (!c.contains('_') && !has_camel_hump(&c)),
                        "machine parenthetical ({c}) in {qid}: {t}"
                    );
                }
            }
        }
        assert!(checked > 100, "lint actually covered the file ({checked} strings)");
    }

    #[test]
    fn v218_target_steps_carry_objectives_wiki_progress() {
        let dir = TestDir::new("targets-v218");
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::json!({
                "daily_templates": [],
                "quests": {},
                "traders": {},
                "target_chains": { "story": ["Alpha Quest", "Beta Quest", "Gamma Quest"] },
                "targets": [
                    { "id": "chain-t", "title": "Chain", "kind": "chain", "chain": "story" }
                ]
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": {},
                "items": { "x": "y" },
                "quests": {
                    "qa": { "name": "Alpha Quest", "trader": "Prapor", "experience": 100, "requires": [],
                            "objectives": ["Dataset objective one", "Dataset objective two"],
                            "wiki": "https://escapefromtarkov.fandom.com/wiki/Alpha_Quest" },
                    "qb": { "name": "Beta Quest", "trader": "Prapor", "experience": 200, "requires": ["qa"],
                            "objectives": ["Beta objective"],
                            "wiki": "https://escapefromtarkov.fandom.com/wiki/Beta_Quest" },
                    "qg": { "name": "Gamma Quest", "trader": "Prapor", "experience": 300, "requires": ["qb"] }
                }
            })
            .to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        // Alpha is active at 40% with capture-confirmed objectives (the
        // player row beats the dataset text); Beta is not started and
        // carries a Dispatch blocked classification.
        let quest_list = vec![
            json!({ "id": "qa", "name": "Alpha Quest", "state": "active", "pct": 40,
                    "objectives": ["Captured objective"] }),
            json!({ "id": "qb", "name": "Beta Quest", "state": "not_started", "blocked_kind": "prereq" }),
        ];
        let targets = compute_targets(&meta, &quest_list, &Manual::default(), 30);
        let steps = targets[0]["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 3);

        assert_eq!(steps[0]["objectives"], json!(["Captured objective"]), "player objectives win over dataset");
        assert_eq!(steps[0]["wiki"], "https://escapefromtarkov.fandom.com/wiki/Alpha_Quest");
        assert_eq!(steps[0]["pct"], 40);
        assert_eq!(steps[0]["blocked"], false);

        assert_eq!(steps[1]["objectives"], json!(["Beta objective"]), "dataset objectives as fallback");
        assert_eq!(steps[1]["wiki"], "https://escapefromtarkov.fandom.com/wiki/Beta_Quest");
        assert_eq!(steps[1]["pct"], Value::Null);
        assert_eq!(steps[1]["blocked"], true, "blocked classification surfaces on the step");

        // Gamma has neither wiki nor objectives in any layer: empty, never invented.
        assert_eq!(steps[2]["objectives"], json!([]));
        assert_eq!(steps[2]["wiki"], Value::Null);
    }

    #[test]
    fn v218_map_importance_max_dominant() {
        assert_eq!(map_importance(&[]), 0.0);
        assert_eq!(map_importance(&[15.0]), 15.0);
        // Sorted desc internally; gamma = 0.65 discount by rank.
        assert_eq!(map_importance(&[50.0, 92.0, 10.0]), 128.7);
        // Max-dominance: fifteen LEV-2 quests together weigh ~5.7 — far
        // less than a single LEV-92 breakpoint quest.
        let filler = map_importance(&[2.0; 15]);
        assert!((filler - 5.7).abs() < 0.05, "got {filler}");
        assert!(map_importance(&[92.0]) > filler * 10.0);
    }

    fn snapshot_proposal_confirm_roundtrip() {
        let dir = TestDir::new("snap-e2e");
        let qid = "deadbeefdeadbeefdeadbeef";
        let trader_id = "5a7c2eca46aef81a7ca2145d";
        fs::write(
            dir.0.join("tarkov-meta.json"),
            serde_json::json!({
                "traders": { trader_id: "Mechanic" },
                "quests": {}
            })
            .to_string(),
        )
        .unwrap();

        let ev = Event {
            id: "ev1".into(),
            v: 1,
            ts: 1735434000,
            kind: "quest.started".into(),
            session: Some("s1".into()),
            data: json!({ "quest": qid, "trader": trader_id }),
        };
        record_quest_candidate(
            &dir.0,
            make_cand(
                "Cold Wire",
                "Mechanic",
                "COLD WIRE",
                "TASK_DETAIL",
                "2026-12-29T01:00:00Z",
            ),
        )
        .unwrap();

        let meta = Meta::load(&dir.0);
        let cf = crate::meta::load_quest_candidates(&dir.0);
        let snap1 = build_snapshot_full(
            &[ev.clone()],
            &Manual::default(),
            &meta,
            &Cursor::default(),
            &Anchors::embedded_default(),
            &cf.candidates,
        );
        let q1 = snap1["quests"].as_array().unwrap().iter().find(|q| q["key"] == qid).unwrap();
        assert_eq!(q1["unidentified"], true);
        assert_eq!(q1["proposal"]["name"], "Cold Wire");
        assert_eq!(snap1["quest_proposals"].as_array().unwrap().len(), 1);
        assert!(snap1["health"]["unknown_template_ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == qid));

        // Reject suppresses proposal on rebuild
        reject_quest_mapping(&dir.0, qid, "Cold Wire", "2026-12-29T02:00:00Z").unwrap();
        let meta_rej = Meta::load(&dir.0);
        let snap_rej = build_snapshot_full(
            &[ev.clone()],
            &Manual::default(),
            &meta_rej,
            &Cursor::default(),
            &Anchors::embedded_default(),
            &cf.candidates,
        );
        let q_rej = snap_rej["quests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["key"] == qid)
            .unwrap();
        assert!(q_rej.get("proposal").is_none());
        assert!(snap_rej["quest_proposals"].as_array().unwrap().is_empty());

        // Confirm writes user_overrides.json, clears rejection, and resolves quest
        confirm_quest_mapping(
            &dir.0,
            qid,
            "Cold Wire",
            Some("Mechanic"),
            Some("COLD WIRE"),
            "2026-12-29T03:00:00Z",
        )
        .unwrap();
        let meta2 = Meta::load(&dir.0);
        assert!(meta2.rejections().is_empty());
        let snap2 = build_snapshot_full(
            &[ev],
            &Manual::default(),
            &meta2,
            &Cursor::default(),
            &Anchors::embedded_default(),
            &cf.candidates,
        );
        let q2 = snap2["quests"].as_array().unwrap().iter().find(|q| q["key"] == qid).unwrap();
        assert_eq!(q2["name"], "Cold Wire");
        assert!(q2.get("unidentified").is_none());
        assert!(q2.get("proposal").is_none());
        assert!(snap2["quest_proposals"].as_array().unwrap().is_empty());
        assert!(!snap2["health"]["unknown_template_ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == qid));
    }

    fn write_frozen_hideout_meta(dir: &Path, source: &str, fallback: bool) {
        let meta_json = json!({
            "hideout_source": source,
            "hideout_fallback": fallback,
            "items": {
                "5d1b317c86f7742523398392": "Classic matches",
                "590a3b0486f7743954552bdb": "Printed circuit board",
                "5d1b371186f774253763a656": "Crickent lighter",
                "5449016a4bdc2d6f028b456f": "Roubles"
            },
            "quests": {
                "111111111111111111111111": {
                    "name": "Match Quest",
                    "trader": "Prapor",
                    "fir_items": [
                        { "item": "5d1b317c86f7742523398392", "name": "Classic matches", "count": 3 }
                    ]
                }
            },
            "hideout_stations": {
                "st-heating": {
                    "id": "st-heating",
                    "name": "Heating",
                    "normalized_name": "heating",
                    "levels": [
                        {
                            "level": 1,
                            "items": [
                                { "item": "5449016a4bdc2d6f028b456f", "name": "Roubles", "count": 25000, "fir": false }
                            ]
                        },
                        {
                            "level": 2,
                            "items": [
                                { "item": "5d1b317c86f7742523398392", "name": "Classic matches", "count": 2, "fir": false },
                                { "item": "5d1b371186f774253763a656", "name": "Crickent lighter", "count": 1, "fir": false },
                                { "item": "5449016a4bdc2d6f028b456f", "name": "Roubles", "count": 50000, "fir": false }
                            ],
                            "trader_requirements": [
                                { "trader": "Ragman", "level": 2, "note": "Ragman LL2" }
                            ],
                            "skill_requirements": [
                                { "skill": "Endurance", "level": 1, "note": "Endurance Lv. 1" }
                            ],
                            "station_requirements": [
                                { "station": "Heating", "level": 1, "note": "Heating Lv. 1" },
                                { "station": "Vents", "level": 1, "note": "Vents Lv. 1" }
                            ]
                        },
                        {
                            "level": 3,
                            "items": [
                                { "item": "590a3b0486f7743954552bdb", "name": "Printed circuit board", "count": 5, "fir": false }
                            ]
                        }
                    ]
                },
                "st-vents": {
                    "id": "st-vents",
                    "name": "Vents",
                    "normalized_name": "vents",
                    "levels": [
                        { "level": 1, "items": [] },
                        { "level": 2, "items": [] }
                    ]
                }
            }
        });
        fs::write(dir.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    }

    #[test]
    fn hideout_empty_manual_never_invents_levels() {
        let dir = TestDir::new("hideout-empty");
        write_frozen_hideout_meta(&dir.0, "pvp-season", false);
        let meta = Meta::load(&dir.0);
        let snap = build_snapshot_full(
            &[],
            &Manual::default(),
            &meta,
            &Cursor::default(),
            &Anchors::embedded_default(),
            &[],
        );

        assert_eq!(snap["hideout"]["has_captured_levels"], false);
        assert_eq!(snap["hideout"]["total_stations"], 2);
        assert_eq!(snap["hideout"]["built_count"], 0);
        let sts = snap["hideout"]["stations"].as_array().unwrap();
        assert_eq!(sts.len(), 2);
        let heating = sts.iter().find(|s| s["name"] == "Heating").unwrap();
        assert!(heating["level"].is_null());
        assert_eq!(heating["built"], false);
        assert_eq!(heating["state_label"], "Not built");
        assert_eq!(heating["next_level"], 1);
        assert!(snap["hideout_captured_utc"].is_null());
        assert_eq!(snap["hideout_source"], "pvp-season");
        assert_eq!(snap["hideout_fallback"], false);

        for row in snap["item_index"].as_array().unwrap() {
            // No hideout needs (index 4) may be fabricated when no station level is captured.
            assert!(
                row.get(4)
                    .and_then(|v| v.as_array())
                    .map(|a| a.is_empty())
                    .unwrap_or(true),
                "unexpected hideout_needs on {:?}",
                row
            );
        }
    }

    #[test]
    fn hideout_next_level_maxed_prereqs_item_index_and_no_radar() {
        let dir = TestDir::new("hideout-full");
        write_frozen_hideout_meta(&dir.0, "regular", true);
        let meta = Meta::load(&dir.0);

        let mut manual = Manual::default();
        manual.hideout_levels.insert(
            "heating".into(),
            HideoutStationState {
                level: 1,
                captured_utc: Some("2026-12-29T05:00:00Z".into()),
                source: Some("capture".into()),
            },
        );
        manual.hideout_levels.insert(
            "Vents".into(),
            HideoutStationState {
                level: 2,
                captured_utc: Some("2026-12-29T05:05:00Z".into()),
                source: Some("capture".into()),
            },
        );

        // Active quest needing Classic matches (FiR) to verify both quest + hideout needs coexist.
        let ev = Event {
            id: "ev-match-quest".into(),
            v: 1,
            ts: 1735434000,
            kind: "quest.started".into(),
            session: Some("s1".into()),
            data: json!({ "quest": "111111111111111111111111" }),
        };

        let snap = build_snapshot_full(
            &[ev],
            &manual,
            &meta,
            &Cursor::default(),
            &Anchors::embedded_default(),
            &[],
        );

        assert_eq!(snap["hideout_source"], "regular");
        assert_eq!(snap["hideout_fallback"], true);
        assert_eq!(snap["hideout_captured_utc"], "2026-12-29T05:05:00Z");
        assert_eq!(snap["hideout"]["has_captured_levels"], true);

        let stations = snap["hideout"]["stations"].as_array().unwrap();
        assert_eq!(stations.len(), 2);

        // Heating at L1 -> next_level is L2 (NOT L1, NOT L3)
        let heating = &stations[0];
        assert_eq!(heating["name"], "Heating");
        assert_eq!(heating["level"], 1);
        assert_eq!(heating["max_level"], 3);
        assert_eq!(heating["next_level"], 2);
        assert_eq!(heating["maxed"], false);
        let h_items = heating["items"].as_array().unwrap();
        assert_eq!(h_items.len(), 3); // includes Roubles in shopping list
        let h_item_names: Vec<&str> = h_items.iter().filter_map(|i| i["name"].as_str()).collect();
        assert!(h_item_names.contains(&"Classic matches"));
        assert!(h_item_names.contains(&"Crickent lighter"));
        assert!(h_item_names.contains(&"Roubles"));
        assert!(!h_item_names.contains(&"Printed circuit board"));

        // Non-item prereqs surfaced; self-referencing Heating Lv. 1 filtered out
        let prereqs: Vec<&str> = heating["prerequisites"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p.as_str())
            .collect();
        assert_eq!(prereqs, vec!["Ragman LL2", "Endurance Lv. 1", "Vents Lv. 1"]);

        // Vents at max level 2 -> maxed: true, next_level: null, empty items/prereqs
        let vents = &stations[1];
        assert_eq!(vents["name"], "Vents");
        assert_eq!(vents["maxed"], true);
        assert!(vents["next_level"].is_null());
        assert!(vents["items"].as_array().unwrap().is_empty());
        assert!(vents["prerequisites"].as_array().unwrap().is_empty());

        // Watch For (radar) does NOT include hideout-only item (Crickent lighter)
        let radar_names: Vec<&str> = snap["radar"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|r| r["name"].as_str())
            .collect();
        assert!(radar_names.contains(&"Classic matches")); // from quest
        assert!(!radar_names.contains(&"Crickent lighter")); // hideout-only, NOT on radar

        // Item Check item_index checks
        let idx = snap["item_index"].as_array().unwrap();
        let find_row = |id: &str| {
            idx.iter()
                .find(|r| r[0].as_str() == Some(id))
                .and_then(|r| r.as_array())
        };

        // Classic matches: BOTH quest needs at [3] and hideout needs at [4]
        let matches_row = find_row("5d1b317c86f7742523398392").unwrap();
        assert_eq!(matches_row.len(), 5);
        assert_eq!(matches_row[3].as_array().unwrap().len(), 1);
        assert_eq!(matches_row[3][0]["quest"], "Match Quest");
        assert_eq!(matches_row[4].as_array().unwrap().len(), 1);
        assert_eq!(matches_row[4][0]["station"], "Heating");
        assert_eq!(matches_row[4][0]["next_level"], 2);
        assert_eq!(matches_row[4][0]["count"], 2);

        // Crickent lighter: hideout-only -> empty [] at [3], hideout needs at [4]
        let lighter_row = find_row("5d1b371186f774253763a656").unwrap();
        assert_eq!(lighter_row.len(), 5);
        assert!(lighter_row[3].as_array().unwrap().is_empty());
        assert_eq!(lighter_row[4].as_array().unwrap().len(), 1);
        assert_eq!(lighter_row[4][0]["station"], "Heating");
        assert_eq!(lighter_row[4][0]["next_level"], 2);
        assert_eq!(lighter_row[4][0]["count"], 1);

        // Roubles (currency) excluded from item_index hideout needs
        let roubles_row = find_row("5449016a4bdc2d6f028b456f").unwrap();
        assert!(roubles_row.len() < 5);

        // Printed circuit board (L3, NOT next_level) has no hideout needs
        let pcb_row = find_row("590a3b0486f7743954552bdb").unwrap();
        assert!(pcb_row.len() < 5);
    }

    #[test]
    fn hideout_statuses_appear_without_fabricating_levels_or_item_needs() {
        let dir = TestDir::new("hideout-statuses");
        write_frozen_hideout_meta(&dir.0, "pvp-season", false);
        let mut manual = Manual::default();
        manual.hideout_statuses.insert(
            "Heating".into(),
            HideoutStationStatus {
                status: "Locked".into(),
                captured_utc: Some("2026-12-29T20:15:02Z".into()),
                source: Some("overview".into()),
            },
        );
        manual.hideout_statuses.insert(
            "Cultist Circle".into(),
            HideoutStationStatus {
                status: "Locked".into(),
                captured_utc: Some("2026-12-29T20:15:02Z".into()),
                source: Some("overview".into()),
            },
        );
        save_manual(&dir.0, &manual).unwrap();
        let loaded = load_manual(&dir.0);
        let meta = Meta::load(&dir.0);
        let cursor = Cursor::default();
        let snap = build_snapshot(&[], &loaded, &meta, &cursor);

        assert_eq!(snap["hideout"]["has_captured_levels"], false);
        assert_eq!(snap["hideout"]["has_captured_statuses"], true);
        assert_eq!(snap["hideout_captured_utc"], "2026-12-29T20:15:02Z");
        let stations = snap["hideout"]["stations"].as_array().unwrap();
        assert_eq!(stations.len(), 3); // 2 canonical (Heating, Vents) + unknown status-only Cultist Circle
        let cultist = stations.iter().find(|s| s["name"] == "Cultist Circle").unwrap();
        assert!(cultist["level"].is_null());
        assert_eq!(cultist["status"], "Locked");
        assert_eq!(cultist["status_source"], "overview");
        assert!(cultist["items"].as_array().unwrap().is_empty());

        // No hideout needs (index 4) fabricated in item_index when level is unknown.
        let idx = snap["item_index"].as_array().unwrap();
        assert!(idx.iter().all(|r| {
            r.get(4)
                .and_then(|v| v.as_array())
                .map(|a| a.is_empty())
                .unwrap_or(true)
        }));
    }

    #[test]
    fn legacy_cursor_loads_and_incremental_digest_tracks_line_numbers() {
        let dir = TestDir::new("legacy-cursor-lines");
        let logs = dir.0.join("logs");
        let data = dir.0.join("data");
        let sess_name = "log_2026.12.29_13-15-55_1.4.0.1.49629";
        let sess_dir = logs.join(sess_name);
        fs::create_dir_all(&sess_dir).unwrap();
        fs::create_dir_all(&data).unwrap();

        // Legacy cursor without parse_error_details or FileCursor.line_no must deserialize cleanly.
        let legacy_json = json!({
            "files": {
                "log_2026.12.29_13-15-55_1.4.0.1.49629/legacy_000.log": {
                    "offset": 123,
                    "header_hash": "abc",
                    "last_ts": null
                }
            },
            "sessions": {},
            "game_version": "1.4.0.1.49629",
            "parse_errors": 2,
            "parse_errors_by_kind": { "network": 2 },
            "level_max": 10
        });
        fs::write(data.join("cursor.json"), serde_json::to_vec(&legacy_json).unwrap()).unwrap();
        let loaded = load_cursor(&data);
        assert!(loaded.parse_error_details.is_empty());
        assert_eq!(
            loaded.files["log_2026.12.29_13-15-55_1.4.0.1.49629/legacy_000.log"].line_no,
            0
        );

        // Fresh digest run captures line_no and exposes parse_error_details in report + snapshot.
        let data2 = dir.0.join("data2");
        fs::create_dir_all(&data2).unwrap();
        let net_name = "2026.12.29_13-15-55_1.4.0.1.49629 network-connection_000.log";
        let net_path = sess_dir.join(net_name);
        // Exceed 256 bytes in the initial write so header_hash stays stable on append.
        let l0 = "2026-12-29 13:19:55.000|1.4.0.1.49629|Info|network-connection|Enter to the 'Connecting' state (address: 203.0.113.10:17000)\n";
        let l1 = "2026-12-29 13:20:00.000|1.4.0.1.49629|Info|network-connection|Enter to the 'Connected' state (address: 203.0.113.10:17000)\n";
        let l2 = "2026-12-29 13:20:05.000|1.4.0.1.49629|Info|network-connection|Rejected packets (malformed: 0, unknown source: 0, connections: 1/2)\n";
        fs::write(&net_path, format!("{l0}{l1}{l2}")).unwrap();

        let cfg = Config {
            logs_dir: Some(logs.clone()),
            data_dir: data2.clone(),
            port: 0,
            utc_offset_minutes: Some(0),
        };
        let r1 = run_digest(&cfg).unwrap();
        // WS1: Rejected packets is a known-benign network template -> 0 errors, 0 unrecognized.
        assert_eq!(r1.parse_errors, 0);
        assert!(r1.parse_error_details.is_empty());
        assert_eq!(r1.unrecognized_lines, 0);
        assert!(r1.unrecognized_line_details.is_empty());

        let c1 = load_cursor(&data2);
        assert_eq!(c1.files[&format!("{sess_name}/{net_name}")].line_no, 3);

        // Append another Rejected packets line (benign) + one unknown notice (informational).
        let l3 = "2026-12-29 13:20:10.000|1.4.0.1.49629|Info|network-connection|Rejected packets (malformed: 1, unknown source: 1, connections: 1/2)\n";
        let l4 = "2026-12-29 13:20:15.000|1.4.0.1.49629|Info|network-connection|Another notice (ip=198.51.100.5, id=507f1f77bcf86cd799439011)\n";
        fs::write(&net_path, format!("{l0}{l1}{l2}{l3}{l4}")).unwrap();

        let r2 = run_digest(&cfg).unwrap();
        assert_eq!(r2.parse_errors, 0);
        assert!(r2.parse_error_details.is_empty());
        assert_eq!(r2.unrecognized_lines, 1);
        assert_eq!(r2.unrecognized_line_details.len(), 1);
        assert_eq!(r2.unrecognized_line_details[0].template.as_deref(), Some("Another notice"));
        assert_eq!(r2.unrecognized_line_details[0].line, 5);
        assert_eq!(r2.unrecognized_line_details[0].count, 1);
        assert_eq!(
            r2.unrecognized_line_details[0].log_file,
            format!("{sess_name}/{net_name}")
        );
        assert_eq!(
            r2.unrecognized_line_details[0].client_version.as_deref(),
            Some("1.4.0.1.49629")
        );

        let snap = load_snapshot(&data2);
        assert_eq!(snap["health"]["parse_errors"], 0);
        assert_eq!(snap["health"]["unrecognized_lines"], 1);
        assert_eq!(snap["health"]["unrecognized_line_details"].as_array().unwrap().len(), 1);
        let snap_text = serde_json::to_string(&snap["health"]).unwrap();
        assert!(!snap_text.contains("203.0.113.10"));
        assert!(!snap_text.contains("198.51.100.5"));
        assert!(!snap_text.contains("507f1f77bcf86cd799439011"));
        assert!(!snap_text.contains("C:\\"));
        assert!(c1.last_digest_utc.is_some());
    }

    #[test]
    fn ws1_cursor_migration_reclassifies_legacy_network_errors() {
        let mut cursor = Cursor {
            parse_errors: 5,
            parse_errors_by_kind: [("network".into(), 4), ("notifications".into(), 1)]
                .into_iter()
                .collect(),
            parse_error_details: vec![
                ParseErrorDetail {
                    kind: "network".into(),
                    reason: "unknown_network_line".into(),
                    template: Some("Rejected packets".into()),
                    log_file: "s/net.log".into(),
                    line: 2,
                    offset: 10,
                    count: 3,
                    client_version: Some("1.4.0.1.49629".into()),
                },
                ParseErrorDetail {
                    kind: "network".into(),
                    reason: "unknown_network_line".into(),
                    template: Some("CustomNotice".into()),
                    log_file: "s/net.log".into(),
                    line: 9,
                    offset: 90,
                    count: 1,
                    client_version: Some("1.4.0.1.49629".into()),
                },
                ParseErrorDetail {
                    kind: "notifications".into(),
                    reason: "bad_json".into(),
                    template: None,
                    log_file: "s/pn.log".into(),
                    line: 4,
                    offset: 40,
                    count: 1,
                    client_version: Some("1.4.0.1.49629".into()),
                },
            ],
            ..Default::default()
        };
        assert!(migrate_cursor_parse_errors(&mut cursor));
        assert_eq!(cursor.parse_errors, 1);
        assert_eq!(cursor.parse_errors_by_kind.get("network"), None);
        assert_eq!(cursor.parse_errors_by_kind.get("notifications"), Some(&1));
        assert_eq!(cursor.parse_error_details.len(), 1);
        assert_eq!(cursor.parse_error_details[0].reason, "bad_json");
        assert_eq!(cursor.unrecognized_lines, 1);
        assert_eq!(cursor.unrecognized_line_details.len(), 1);
        assert_eq!(cursor.unrecognized_line_details[0].reason, "unrecognized_network_line");
        assert_eq!(cursor.unrecognized_line_details[0].template.as_deref(), Some("CustomNotice"));
    }

    #[test]
    fn ws2_future_needs_coming_up_verdict_and_bring() {
        let dir = TestDir::new("ws2-future-needs");
        let meta_json = json!({
            "version": 3,
            "quests": {
                "100000000000000000000001": {
                    "name": "Active Op",
                    "trader": "Prapor",
                    "map": "Customs",
                    "requires": [],
                    "fir_items": [{"item": "aaaa00000000000000000001", "name": "Active FiR", "count": 1}],
                    "required_items": [{"item": "aaaa00000000000000000001", "name": "Active FiR", "count": 1, "fir": true, "kind": "giveItem", "optional": false}],
                    "key_items": [{"item": "bbbb00000000000000000001", "name": "Active Key"}],
                    "keys": ["Active Key"],
                    "quest_items": [{"item": "cccc00000000000000000001", "name": "Bronze Pocket Watch", "count": 1, "kind": "findQuestItem"}]
                },
                "100000000000000000000002": {
                    "name": "Next Step Op",
                    "trader": "Therapist",
                    "requires": ["100000000000000000000001"],
                    "required_items": [
                        {"item": "aaaa00000000000000000002", "name": "Future Only Item", "count": 2, "fir": true, "kind": "giveItem", "optional": false},
                        {"item": "aaaa00000000000000000003", "name": "Hideout Beats Future", "count": 1, "fir": false, "kind": "plantItem", "optional": false}
                    ],
                    "key_items": [{"item": "bbbb00000000000000000002", "name": "Future Key"}],
                    "keys": ["Future Key"]
                },
                "100000000000000000000003": {
                    "name": "Two Steps Op",
                    "trader": "Skier",
                    "requires": ["100000000000000000000002"],
                    "required_items": [
                        {"item": "aaaa00000000000000000004", "name": "Deep Future Item", "count": 3, "fir": true, "kind": "giveItem", "optional": false}
                    ]
                }
            },
            "items": {
                "aaaa00000000000000000001": "Active FiR",
                "aaaa00000000000000000002": "Future Only Item",
                "aaaa00000000000000000003": "Hideout Beats Future",
                "aaaa00000000000000000004": "Deep Future Item",
                "aaaa00000000000000000005": "Junk Item",
                "bbbb00000000000000000001": "Active Key",
                "bbbb00000000000000000002": "Future Key"
            },
            "hideout_stations": {
                "h1": {
                    "id": "h1",
                    "name": "Workbench",
                    "normalized_name": "workbench",
                    "levels": [{
                        "level": 1,
                        "construction_time": 0,
                        "items": [{"item": "aaaa00000000000000000003", "name": "Hideout Beats Future", "count": 1, "fir": false}]
                    }]
                }
            }
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);
        let mut manual = Manual::default();
        manual.quests.insert(
            "100000000000000000000001".into(),
            ManualQuest { state: Some("active".into()), ..Default::default() },
        );
        manual.hideout_levels.insert(
            "Workbench".into(),
            HideoutStationState { level: 0, captured_utc: None, source: Some("manual".into()) },
        );

        let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());

        // (a) Coming Up has future items/keys with exact BFS distances
        let cu = snap["coming_up"].as_array().unwrap();
        let fk = cu.iter().find(|r| r["item"] == "bbbb00000000000000000002").unwrap();
        assert_eq!(fk["kind"], "key");
        assert_eq!(fk["quest"], "Next Step Op");
        assert_eq!(fk["distance"], 1);
        let df = cu.iter().find(|r| r["item"] == "aaaa00000000000000000004").unwrap();
        assert_eq!(df["quest"], "Two Steps Op");
        assert_eq!(df["distance"], 2);

        // (b) Check Item verdict precedence: active quest > hideout next level > future quest > sell
        assert_eq!(compute_item_check(&snap, "aaaa00000000000000000001").unwrap()["verdict"], "KEEP FOR QUEST");
        assert_eq!(compute_item_check(&snap, "aaaa00000000000000000003").unwrap()["verdict"], "KEEP FOR HIDEOUT");
        let fcheck = compute_item_check(&snap, "aaaa00000000000000000002").unwrap();
        assert_eq!(fcheck["verdict"], "KEEP FOR FUTURE");
        assert!(fcheck["reason"].as_str().unwrap().contains("Next Step Op"));
        assert_eq!(compute_item_check(&snap, "aaaa00000000000000000005").unwrap()["verdict"], "SAFE TO SELL");

        // (c) Quest card Bring line populated from same graph
        let active_q = snap["quests"].as_array().unwrap().iter().find(|q| q["name"] == "Active Op").unwrap();
        assert_eq!(active_q["bring"]["keys"][0]["name"], "Active Key");
        assert_eq!(active_q["bring"]["fir_items"][0]["name"], "Active FiR");
        assert_eq!(active_q["bring"]["quest_items"][0]["name"], "Bronze Pocket Watch");
    }

    #[test]
    fn v220b_bring_kit_bucket_and_night_factory_fold() {
        let dir = TestDir::new("v220b-bring-kit");
        let meta_json = json!({
            "version": 3,
            "quests": {
                "200000000000000000000001": {
                    "name": "Night Shift Op",
                    "trader": "Skier",
                    "map": "Night Factory",
                    "maps": ["Factory", "Night Factory"],
                    "requires": [],
                    "required_items": [
                        {"item": "dddd00000000000000000001", "name": "Steyr AUG", "count": 1, "fir": false, "kind": "weapon", "optional": false},
                        {"item": "dddd00000000000000000002", "name": "Toolset", "count": 1, "fir": false, "kind": "plantItem", "optional": false}
                    ]
                }
            },
            "items": {
                "dddd00000000000000000001": "Steyr AUG A1 5.56x45 assault rifle",
                "dddd00000000000000000002": "Toolset"
            }
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);
        let mut manual = Manual::default();
        manual.quests.insert(
            "200000000000000000000001".into(),
            ManualQuest { state: Some("active".into()), ..Default::default() },
        );
        let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
        let q = snap["quests"].as_array().unwrap().iter().find(|q| q["name"] == "Night Shift Op").unwrap();
        // Weapon requirement lands in kit, never in pack items.
        assert_eq!(q["bring"]["kit"][0]["name"], "Steyr AUG");
        let item_names: Vec<&str> = q["bring"]["items"].as_array().unwrap().iter().filter_map(|v| v["name"].as_str()).collect();
        assert_eq!(item_names, vec!["Toolset"]);
        // Night Factory folds into Factory in the snapshot map summary.
        let maps = snap["maps"].as_array().unwrap();
        assert!(maps.iter().all(|m| m["map"] != "Night Factory"), "no separate Night Factory row");
        let factory = maps.iter().find(|m| m["map"] == "Factory").expect("Factory row exists");
        assert_eq!(factory["runnable"], 1);
    }

    #[test]
    fn ws4_loot_rankings_and_flea_flag() {
        let dir = TestDir::new("ws4-loot");
        let meta_json = json!({
            "version": 3,
            "items": {
                "i1": "Big Gun",
                "i2": "LEDX",
                "i3": "Bitcoin"
            },
            "item_market": {
                "i1": {"w": 4, "h": 2, "s": 8, "t": "Mechanic", "tp": 80000, "tps": 10000, "tr": 0.44, "fp": 120000, "fps": 15000, "fo": 12},
                "i2": {"w": 1, "h": 1, "s": 1, "t": "Therapist", "tp": 426800, "tps": 426800, "tr": 0.44, "fp": 620000, "fps": 620000, "fo": 37},
                "i3": {"w": 1, "h": 1, "s": 1, "nf": true, "t": "Therapist", "tp": 500000, "tps": 500000, "tr": 0.44, "fp": 999999, "fps": 999999}
            },
            "flea_meta": {"source": "regular", "min_level": 15, "enabled": true}
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);

        // Pre-opening (no flea events, regular source fallback)
        let loot_locked = compute_loot_rankings(&meta, &[], 10, 10, None, &[]);
        assert_eq!(loot_locked["flea_open"], false);
        assert_eq!(loot_locked["flea_label"], "PRE-OPENING MARKET DATA");
        assert_eq!(loot_locked["best_trader"][0]["name"], "Bitcoin");
        assert_eq!(loot_locked["best_trader"][0]["price_per_slot"], 500000);
        assert_eq!(loot_locked["best_trader"][0]["sell_to"], "Therapist");
        // noFlea Bitcoin excluded from best_flea
        let flea_names: Vec<&str> = loot_locked["best_flea"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(flea_names, vec!["LEDX", "Big Gun"]);

        // Flips to live when a flea.sold event is observed
        let flea_ev = Event {
            id: "f1".into(),
            v: 1,
            ts: 1700000000,
            kind: "flea.sold".into(),
            session: Some("s1".into()),
            data: json!({"item": "i2"}),
        };
        let loot_open = compute_loot_rankings(&meta, &[flea_ev], 10, 10, None, &[]);
        assert_eq!(loot_open["flea_open"], true);
        assert_eq!(loot_open["flea_label"], "LIVE MARKET DATA");
    }

    #[test]
    fn v212_loot_group_filter_applies_before_cap() {
        let dir = TestDir::new("v212-loot-groups");
        let meta_json = json!({
            "version": 3,
            "items": { "k1": "Dorm key", "b1": "Bolts", "x1": "Mystery thing" },
            "item_market": {
                "k1": {"w": 1, "h": 1, "s": 1, "g": "key", "t": "Prapor", "tp": 900000, "tps": 900000, "tr": 0.5},
                "b1": {"w": 1, "h": 1, "s": 1, "g": "barter", "t": "Prapor", "tp": 30000, "tps": 30000, "tr": 0.5},
                "x1": {"w": 1, "h": 1, "s": 1, "t": "Prapor", "tp": 1000, "tps": 1000, "tr": 0.5}
            },
            "flea_meta": {"source": "regular", "min_level": 15, "enabled": true}
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);

        let all = compute_loot_rankings(&meta, &[], 20, 10, None, &[]);
        assert_eq!(all["group"], "all");
        assert_eq!(all["groups"], json!([]));
        assert_eq!(all["group_counts"]["key"], 1);
        assert_eq!(all["group_counts"]["barter"], 1);
        assert_eq!(all["group_counts"]["other"], 1);
        assert_eq!(all["best_trader"][0]["group"], "key");

        // Limit 1 with the barter filter must still surface Bolts: the
        // filter runs before ranking/cap, not on the global top-N.
        let barter = compute_loot_rankings(&meta, &[], 20, 1, None, &["barter"]);
        assert_eq!(barter["group"], "barter");
        assert_eq!(barter["groups"], json!(["barter"]));
        assert_eq!(barter["best_trader"].as_array().unwrap().len(), 1);
        assert_eq!(barter["best_trader"][0]["name"], "Bolts");
        assert_eq!(barter["group_counts"]["key"], 1);
    }

    #[test]
    fn v214_loot_multi_group_union_filter_and_counts() {
        let dir = TestDir::new("v214-loot-multi");
        let meta_json = json!({
            "version": 3,
            "items": {
                "k1": "Marked key",
                "m1": "LEDX",
                "b1": "Bolts",
                "f1": "Fuel tank"
            },
            "item_icons": {
                "b1": "https://assets.tarkov.dev/b1-icon.webp",
                "f1": "https://assets.tarkov.dev/f1-icon.webp"
            },
            "item_market": {
                "k1": {"w": 1, "h": 1, "s": 1, "g": "key", "t": "Therapist", "tp": 900000, "tps": 900000, "fp": 1200000, "fps": 1200000, "fo": 3},
                "m1": {"w": 1, "h": 1, "s": 1, "g": "meds", "t": "Therapist", "tp": 400000, "tps": 400000, "fp": 700000, "fps": 700000, "fo": 14},
                "b1": {"w": 1, "h": 1, "s": 1, "g": "barter", "t": "Therapist", "tp": 30000, "tps": 30000, "fp": 45000, "fps": 45000, "fo": 22},
                "f1": {"w": 2, "h": 2, "s": 4, "g": "fuel", "t": "Jaeger", "tp": 60000, "tps": 15000, "fp": 160000, "fps": 40000, "fo": 8}
            },
            "flea_meta": {"source": "regular", "min_level": 15, "enabled": true}
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);

        // Union of barter + fuel with limit 2 skips higher-priced key & meds.
        // Duplicate/unsorted/invalid entries normalize cleanly.
        let union = compute_loot_rankings(&meta, &[], 20, 2, None, &["fuel", "barter", "fuel", "bogus"]);
        assert_eq!(union["group"], "barter,fuel");
        assert_eq!(union["groups"], json!(["barter", "fuel"]));

        let trader_names: Vec<&str> = union["best_trader"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(trader_names, vec!["Bolts", "Fuel tank"]);
        assert_eq!(union["best_trader"][0]["icon"], "https://assets.tarkov.dev/b1-icon.webp");

        let flea_names: Vec<&str> = union["best_flea"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(flea_names, vec!["Bolts", "Fuel tank"]);
        assert_eq!(union["best_flea"][0]["offers"], 22);
        assert_eq!(union["best_flea"][1]["offers"], 8);

        // Counts on chips remain honest (unfiltered across all 4 groups).
        assert_eq!(union["group_counts"]["key"], 1);
        assert_eq!(union["group_counts"]["meds"], 1);
        assert_eq!(union["group_counts"]["barter"], 1);
        assert_eq!(union["group_counts"]["fuel"], 1);

        // Invalid-only input falls back to all groups.
        let reset = compute_loot_rankings(&meta, &[], 20, 10, None, &["not-a-group"]);
        assert_eq!(reset["group"], "all");
        assert_eq!(reset["groups"], json!([]));
        assert_eq!(reset["best_trader"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn ws6_shipping_delay_and_healthy_alternative_never_blocked() {
        let dir = TestDir::new("ws6-precedence");
        let meta_json = json!({
            "version": 3,
            "quests": {
                "6752f6d83038f7df520c83e8": {"name": "Prereq BTR", "trader": "Prapor", "requires": []},
                "673f348dd3346c21670217e7": {
                    "name": "Shipping Delay - Part 1",
                    "trader": "Prapor",
                    "map": "Woods",
                    "min_level": 20,
                    "requires": ["6752f6d83038f7df520c83e8"]
                },
                "669fa38fad7f1eac2607ed46": {"name": "Prereq Health", "trader": "Therapist", "requires": []},
                "669fa3910c828825de06d69f": {
                    "name": "A Healthy Alternative",
                    "trader": "Therapist",
                    "map": "Shoreline",
                    "min_level": 35,
                    "requires": ["669fa38fad7f1eac2607ed46"]
                }
            }
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);
        let events = vec![
            Event {
                id: "sd1".into(),
                v: 1,
                ts: 1700000100,
                kind: "quest.started".into(),
                session: Some("s1".into()),
                data: json!({"quest": "673f348dd3346c21670217e7", "trader": "54cb50c76803fa8b248b4571"}),
            },
            Event {
                id: "ha1".into(),
                v: 1,
                ts: 1700000200,
                kind: "quest.started".into(),
                session: Some("s1".into()),
                data: json!({"quest": "669fa3910c828825de06d69f", "trader": "54cb57776803fa99248b456e"}),
            },
        ];
        let mut manual = Manual::default();
        manual.level = Some(10); // below both min_levels
        // Also mark prereq active to verify active prereq never blocks an active quest
        manual.quests.insert(
            "6752f6d83038f7df520c83e8".into(),
            ManualQuest { state: Some("active".into()), ..Default::default() },
        );
        manual.quests.insert(
            "669fa38fad7f1eac2607ed46".into(),
            ManualQuest { state: Some("active".into()), ..Default::default() },
        );

        let snap = build_snapshot(&events, &manual, &meta, &Cursor::default());
        for qname in ["Shipping Delay - Part 1", "A Healthy Alternative"] {
            let q = snap["quests"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["name"] == qname)
                .unwrap_or_else(|| panic!("missing quest {qname}"));
            assert_eq!(q["state"], "active");
            assert!(q.get("blocked_kind").is_none(), "{qname} must not have blocked_kind");
            assert!(q.get("blocked_keys").is_none(), "{qname} must not have blocked_keys");
        }
        // Both counted as runnable on their respective maps
        for mp in ["Woods", "Shoreline"] {
            let m = snap["maps"].as_array().unwrap().iter().find(|x| x["map"] == mp).unwrap();
            assert_eq!(m["runnable"], 1, "{mp} runnable");
            assert_eq!(m["blocked"], 0, "{mp} blocked");
        }
    }

    #[test]
    fn detect_logs_dir_priority_and_validation() {
        let dir = TestDir::new("detect-logs");
        let saved = dir.0.join("saved");
        let default = dir.0.join("default");
        let local = dir.0.join("local");
        let empty = dir.0.join("empty");
        let file_only = dir.0.join("file_only");
        fs::create_dir_all(&empty).unwrap();
        fs::create_dir_all(&file_only).unwrap();
        fs::write(file_only.join("log_2026.12.01_00-00-00_1.0.0.0"), b"not a dir").unwrap();

        let candidates = vec![
            ("default", default.clone()),
            ("localappdata", local.clone()),
        ];

        // Nothing valid yet
        assert_eq!(detect_logs_dir_with_candidates(None, &candidates), None);
        assert_eq!(detect_logs_dir_with_candidates(Some(&empty), &candidates), None);
        assert_eq!(detect_logs_dir_with_candidates(Some(&file_only), &candidates), None);
        assert!(!has_log_subfolders(&file_only));
        assert!(!has_log_subfolders(&empty));

        // LocalAppData valid -> picked when default invalid
        fs::create_dir_all(local.join("log_2026.12.01_10-00-00_1.4.0.0")).unwrap();
        assert_eq!(
            detect_logs_dir_with_candidates(Some(&empty), &candidates),
            Some((local.clone(), "localappdata"))
        );

        // Default valid -> beats localappdata
        fs::create_dir_all(default.join("log_2026.12.02_10-00-00_1.4.0.0")).unwrap();
        assert_eq!(
            detect_logs_dir_with_candidates(None, &candidates),
            Some((default.clone(), "default"))
        );
        assert_eq!(
            detect_logs_dir_with_candidates(Some(&file_only), &candidates),
            Some((default.clone(), "default"))
        );

        // Saved valid -> beats default and localappdata
        fs::create_dir_all(saved.join("log_2026.12.03_10-00-00_1.4.0.0")).unwrap();
        assert_eq!(
            detect_logs_dir_with_candidates(Some(&saved), &candidates),
            Some((saved.clone(), "saved"))
        );

        // local_appdata_eft_logs_dir helper
        assert_eq!(local_appdata_eft_logs_dir(None), None);
        assert_eq!(local_appdata_eft_logs_dir(Some("   ")), None);
        let la = local_appdata_eft_logs_dir(Some(r"C:\Users\Test\AppData\Local")).unwrap();
        assert!(la.ends_with(Path::new("Battlestate Games").join("EscapeFromTarkov").join("Logs")));
    }

    #[test]
    fn inspect_logs_dir_counts_sessions_and_newest_date() {
        let dir = TestDir::new("inspect-logs");
        assert!(inspect_logs_dir(&dir.0).is_none());

        fs::write(dir.0.join("log_2099.01.01_00-00-00_1.0.0.0"), b"file").unwrap();
        assert!(inspect_logs_dir(&dir.0).is_none());

        fs::create_dir_all(dir.0.join("log_2026.12.10_08-00-00_1.4.0.0")).unwrap();
        fs::create_dir_all(dir.0.join("log_2026.12.29_21-15-00_1.4.0.1")).unwrap();
        fs::create_dir_all(dir.0.join("log_custom_name")).unwrap();
        fs::create_dir_all(dir.0.join("other_dir")).unwrap();

        let info = inspect_logs_dir(&dir.0).unwrap();
        assert_eq!(info.sessions, 3);
        assert_eq!(info.logs_through.as_deref(), Some("2026-12-29"));

        let dir2 = TestDir::new("inspect-logs-nodate");
        fs::create_dir_all(dir2.0.join("log_unusual")).unwrap();
        let info2 = inspect_logs_dir(&dir2.0).unwrap();
        assert_eq!(info2.sessions, 1);
        assert_eq!(info2.logs_through, None);
    }

    #[test]
    fn activity_and_summary_strict_scope() {
        let dir = TestDir::new("activity");
        let meta_json = json!({
            "traders": {
                "54cb50c76803fa8b248b4571": "Prapor",
                "5c0647fdd443bc2504c2d371": "Jaeger"
            },
            "quests": {
                "111111111111111111111111": { "name": "Debut", "trader": "Prapor" },
                "222222222222222222222222": { "name": "Checking", "trader": "Prapor" }
            }
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let overrides_json = json!({
            "daily_templates": ["616052ea3054fc0e2c24ce6e"]
        });
        fs::write(
            dir.0.join("season_overrides.json"),
            serde_json::to_vec(&overrides_json).unwrap(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);

        let ev = |id: &str, ts: i64, kind: &str, data: Value| Event {
            id: id.into(),
            v: 1,
            ts,
            kind: kind.into(),
            session: Some("s1".into()),
            data,
        };
        let events = vec![
            // First level.observed must NOT emit a fake level.up
            ev("l1", 100, "level.observed", json!({ "level": 12 })),
            // Lower stale level must NOT emit anything or reset prev_lv
            ev("l2", 110, "level.observed", json!({ "level": 11 })),
            ev("q1", 200, "quest.started", json!({ "quest": "111111111111111111111111", "trader": "54cb50c76803fa8b248b4571" })),
            ev("r1", 300, "raid.started", json!({ "map": "bigmap", "short_id": "R1" })),
            ev("r2", 900, "raid.match_over", json!({})),
            ev("q2", 1000, "quest.finished", json!({ "quest": "111111111111111111111111", "trader": "54cb50c76803fa8b248b4571" })),
            ev("q3", 1050, "quest.failed", json!({ "quest": "222222222222222222222222", "trader": "54cb50c76803fa8b248b4571" })),
            ev("q4", 1100, "quest.started", json!({ "quest": "deadbeef0000111122223333", "trader": "54cb50c76803fa8b248b4571" })),
            ev("d1", 1200, "quest.finished", json!({ "quest": "616052ea3054fc0e2c24ce6e", "trader": "5c0647fdd443bc2504c2d371" })),
            // Real level-up 12 -> 13
            ev("l3", 1300, "level.observed", json!({ "level": 13 })),
        ];

        let snap = build_snapshot(&events, &Manual::default(), &meta, &Cursor::default());
        let act = snap["activity"].as_array().unwrap();
        let sum = &snap["activity_summary"];

        assert_eq!(sum["raids"], 1);
        assert_eq!(sum["quests_completed"], 1);
        assert_eq!(sum["dailies_done"], 1);
        assert_eq!(sum["level_ups"], 1);

        // Newest-first: level.up(13), daily.finished, quest.started(unid), quest.failed, quest.finished, raid.ended, raid.started, quest.started(Debut)
        assert_eq!(act.len(), 8);
        assert_eq!(act[0]["type"], "level.up");
        assert_eq!(act[0]["level"], 13);
        assert_eq!(act[0]["prev_level"], 12);

        assert_eq!(act[1]["type"], "daily.finished");
        assert_eq!(act[1]["trader"], "Jaeger");

        assert_eq!(act[2]["type"], "quest.started");
        assert_eq!(act[2]["quest"], "deadbe");
        assert_eq!(act[2]["unidentified"], true);

        assert_eq!(act[3]["type"], "quest.failed");
        assert_eq!(act[3]["quest"], "Checking");
        assert_eq!(act[3]["unidentified"], false);

        assert_eq!(act[4]["type"], "quest.finished");
        assert_eq!(act[4]["quest"], "Debut");
        assert_eq!(act[4]["trader"], "Prapor");

        assert_eq!(act[5]["type"], "raid.ended");
        assert_eq!(act[5]["map"], "Customs");
        assert_eq!(act[5]["duration_s"], 600);

        assert_eq!(act[6]["type"], "raid.started");
        assert_eq!(act[6]["map"], "Customs");

        assert_eq!(act[7]["type"], "quest.started");
        assert_eq!(act[7]["quest"], "Debut");

        // Strict scope: no kills/xp/loot keys anywhere in activity items
        for item in act {
            let obj = item.as_object().unwrap();
            for forbidden in ["kills", "xp", "loot", "rubles", "survival_rate"] {
                assert!(!obj.contains_key(forbidden), "forbidden key {forbidden} in {item}");
            }
        }
    }



    #[test]
    fn v28_multi_map_quest_listed_under_each_map() {
        // A quest whose objectives span Customs + Shoreline (dataset map
        // is null) must surface in BOTH map groups, not Any / Unknown.
        let dir = TestDir::new("v28-multimap");
        let meta_json = json!({
            "version": 3,
            "traders": { "54cb50c76803fa8b248b4571": "Prapor" },
            "quests": {
                "1000000000000000000000aa": {
                    "name": "Two Map Op", "trader": "Prapor", "map": null,
                    "maps": ["Customs", "Shoreline"],
                    "objectives": ["Mark the extract on Customs", "Mark the extract on Shoreline"]
                }
            },
            "items": {}
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);
        let ev = |id: &str, ts: i64, kind: &str, data: Value| Event {
            id: id.into(),
            v: 1,
            ts,
            kind: kind.into(),
            session: Some("s1".into()),
            data,
        };
        let events = vec![ev(
            "q1",
            100,
            "quest.started",
            json!({ "quest": "1000000000000000000000aa", "trader": "54cb50c76803fa8b248b4571" }),
        )];
        let snap = build_snapshot(&events, &Manual::default(), &meta, &Cursor::default());
        let q = snap["quests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["name"] == "Two Map Op")
            .expect("quest present");
        assert_eq!(q["maps"], json!(["Customs", "Shoreline"]));
        let maps = snap["maps"].as_array().unwrap();
        for mp in ["Customs", "Shoreline"] {
            let row = maps.iter().find(|x| x["map"] == mp).expect("map row present");
            assert_eq!(row["runnable"], 1, "{mp} counts the quest");
        }
        assert!(
            maps.iter().find(|x| x["map"] == "Any / Unknown").is_none(),
            "quest must not be bucketed into Any / Unknown"
        );
    }

    #[test]
    fn v27_trim_cascade_preserves_active_objectives() {
        // Regression for the v2.6 live failure: with a full-size item
        // catalog the pre-trim snapshot exceeds the 512 KB cap, and the
        // old stage order deleted EVERY quest's objectives. The reordered
        // cascade must purge zero-need item_index rows first and keep
        // active quests' objectives intact.
        let dir = TestDir::new("v27-trim");
        let mut items = serde_json::Map::new();
        for i in 0..7000 {
            items.insert(
                format!("f{i:023}"),
                json!(format!("Filler Item Number {i} With A Reasonably Long Name")),
            );
        }
        items.insert("aaaa00000000000000000001".into(), json!("Active FiR"));
        let meta_json = json!({
            "version": 3,
            "traders": { "54cb50c76803fa8b248b4571": "Prapor" },
            "quests": {
                "100000000000000000000001": {
                    "name": "Active Op", "trader": "Prapor",
                    "objectives": ["Objective one on Customs", "Objective two on Customs", "Objective three on Customs"]
                },
                "100000000000000000000002": {
                    "name": "Done Op", "trader": "Prapor",
                    "objectives": ["Finished objective"]
                }
            },
            "items": items
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);
        let ev = |id: &str, ts: i64, kind: &str, data: Value| Event {
            id: id.into(),
            v: 1,
            ts,
            kind: kind.into(),
            session: Some("s1".into()),
            data,
        };
        let events = vec![
            ev("q1", 100, "quest.started", json!({ "quest": "100000000000000000000001", "trader": "54cb50c76803fa8b248b4571" })),
            ev("q2", 110, "quest.started", json!({ "quest": "100000000000000000000002", "trader": "54cb50c76803fa8b248b4571" })),
            ev("q3", 120, "quest.finished", json!({ "quest": "100000000000000000000002", "trader": "54cb50c76803fa8b248b4571" })),
        ];
        let snap = build_snapshot(&events, &Manual::default(), &meta, &Cursor::default());
        assert!(
            serde_json::to_vec(&snap).unwrap().len() <= 512_000,
            "snapshot respects the cap"
        );
        let idx = snap["item_index"].as_array().unwrap();
        assert!(idx.len() < 7000, "zero-need filler rows purged first, got {}", idx.len());
        let active = snap["quests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["name"] == "Active Op")
            .expect("active quest present");
        assert_eq!(
            active["objectives"].as_array().unwrap().len(),
            3,
            "active quest keeps its full objectives under size pressure"
        );
    }

    #[test]
    fn save_logs_dir_config_preserves_existing_keys() {
        let dir = TestDir::new("save-logs-cfg");
        let cfg_path = dir.0.join("nested").join("config.json");
        fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();
        fs::write(
            &cfg_path,
            serde_json::to_vec_pretty(&json!({
                "window": { "width": 1280, "height": 800 },
                "data_dir": "D:\\eft\\data",
                "port": 47812,
                "utc_offset_minutes": -300,
                "logs_prompted": true
            }))
            .unwrap(),
        )
        .unwrap();

        let cfg = Config {
            logs_dir: None,
            data_dir: dir.0.join("data"),
            port: 47812,
            utc_offset_minutes: Some(-300),
        };
        let new_logs = dir.0.join("My Tarkov Logs");
        save_logs_dir_config(&cfg_path, &cfg, &new_logs).unwrap();

        let saved: Value = serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(saved["logs_dir"], new_logs.to_string_lossy().as_ref());
        assert_eq!(saved["window"]["width"], 1280);
        assert_eq!(saved["window"]["height"], 800);
        assert_eq!(saved["data_dir"], "D:\\eft\\data");
        assert_eq!(saved["port"], 47812);
        assert_eq!(saved["utc_offset_minutes"], -300);
        assert_eq!(saved["logs_prompted"], true);
    }

    // ---------- v2.25B: classification + digest + markers ----------

    fn os(otype: &str) -> ObjStruct {
        ObjStruct { otype: otype.to_string(), count: 1, ..Default::default() }
    }

    #[test]
    fn v225b_classification_shapes() {
        // Shapes mirror the owner's real mapless quests (verified
        // against the shipped meta's obj_struct, Dec 31 2026).
        let class = |objs: Vec<ObjStruct>| {
            let qm = QuestMeta { obj_struct: objs, ..Default::default() };
            classify_mapless_quest(&qm).map(|s| s.to_string())
        };
        let fir_find_give = |item: &str, count: i64| {
            let mut f = os("findItem");
            f.items = vec![item.into()];
            f.count = count;
            f.fir = true;
            let mut g = os("giveItem");
            g.items = vec![item.into()];
            g.count = count;
            g.fir = true;
            vec![f, g]
        };
        // Ride-alongs: FIR loot obligations and pure kill quests.
        assert_eq!(class(fir_find_give("Secure Flash drive", 1)).as_deref(), Some("ridealong")); // What's on the Flash Drive?
        assert_eq!(class(fir_find_give("Can of beef stew (Small)", 15)).as_deref(), Some("ridealong")); // General Wares
        assert_eq!(class(vec![os("shoot")]).as_deref(), Some("ridealong")); // Grenadier / Holiday Beyond the Means
        let mut sew = fir_find_give("WARTECH TV-109 + TV-106 chest rig (A-TACS FG)", 2);
        sew.extend(fir_find_give("BlackRock chest rig (Gray)", 2));
        assert_eq!(class(sew).as_deref(), Some("ridealong")); // Sew it Good - Part 2 / Dressed to Kill shape
        // Stash: hand-overs and builds only, nothing progresses in raid.
        let mut handover = os("giveQuestItem");
        handover.quest_item = Some("Quest item".into());
        assert_eq!(class(vec![handover]).as_deref(), Some("stash")); // A Healthy Alternative
        let mut aid = Vec::new();
        for it in ["A", "B", "C", "D"] {
            let mut f = os("findItem");
            f.items = vec![it.into()];
            aid.push(f);
        }
        for it in ["A", "B", "C", "D"] {
            let mut g = os("giveItem");
            g.items = vec![it.into()];
            aid.push(g);
        }
        assert_eq!(class(aid).as_deref(), Some("stash")); // Aid Stations (non-FiR)
        let mut build = os("buildWeapon");
        build.items = vec!["HK MP5".into()];
        assert_eq!(class(vec![build]).as_deref(), Some("stash")); // Gunsmith shape
        // Undocumented: objectives exist only as text (seasonal).
        let text_only = QuestMeta {
            objectives: vec!["Some override text".into()],
            ..Default::default()
        };
        assert_eq!(classify_mapless_quest(&text_only), Some("undocumented"));
        // Mapped quests are not this classifier's business.
        let mapped = QuestMeta {
            maps: vec!["Customs".into()],
            obj_struct: vec![os("shoot")],
            ..Default::default()
        };
        assert_eq!(classify_mapless_quest(&mapped), None);
    }

    #[test]
    fn v225b_digest_examples() {
        // Find + hand-in of the same items collapses to the find.
        let mut f = os("findItem");
        f.items = vec!["Secure Flash drive".into()];
        f.fir = true;
        let mut g = os("giveItem");
        g.items = vec!["Secure Flash drive".into()];
        g.fir = true;
        assert_eq!(build_quest_digest(&[f, g], &[]), "1× Secure Flash drive (FIR)");
        // Kill digest from targets + count.
        let mut s = os("shoot");
        s.targets = vec!["Any".into()];
        s.count = 8;
        assert_eq!(build_quest_digest(&[s], &[]), "Kill any target ×8");
        // Two mark objectives with the same marker aggregate.
        let mut m1 = os("mark");
        m1.marker = Some("MS2000 Marker".into());
        let mut m2 = os("mark");
        m2.marker = Some("MS2000 Marker".into());
        let mut fi = os("findItem");
        fi.items = vec!["MRE ration pack".into()];
        fi.count = 5;
        assert_eq!(
            build_quest_digest(&[m1, m2, fi], &[]),
            "Mark with MS2000 Marker ×2 · 5× MRE ration pack"
        );
        // Transit reads departure → destination from the quest's
        // other extract objective.
        let mut t1 = os("extract");
        t1.transit = true;
        t1.maps = vec!["Customs".into()];
        let mut t2 = os("extract");
        t2.maps = vec!["Shoreline".into()];
        t2.exit = Some("EXFIL".into());
        assert_eq!(
            build_quest_digest(&[t1, t2], &[]),
            "Transit Customs → Shoreline · Survive + extract"
        );
        // No structured parts -> empty (client falls back to text).
        assert_eq!(build_quest_digest(&[os("traderLevel")], &[]), "");
        assert_eq!(build_quest_digest(&[], &[]), "");
    }

    #[test]
    fn v2293_digest_target_names_never_raw_keys() {
        let shoot = |targets: Vec<&str>, count: i64| {
            let mut s = os("shoot");
            s.targets = targets.into_iter().map(|t| t.to_string()).collect();
            s.count = count;
            s
        };
        // The owner's screenshot case: The Tarkov Shooter - Part 1's
        // assaultGroup/Marksman/Savage set is the dataset's "Scavs".
        let ts1 = shoot(vec!["assaultGroup", "Marksman", "Savage"], 5);
        let wording = vec![
            "Eliminate Scavs from over 40 meters away with a bolt-action rifle with iron sights"
                .to_string(),
        ];
        assert_eq!(build_quest_digest(&[ts1], &wording), "Kill Scavs ×5");
        // A named boss resolves to his name.
        assert_eq!(
            build_quest_digest(&[shoot(vec!["bossKnight"], 1)], &[]),
            "Kill Knight ×1"
        );
        // Mixed resolved sets join display names, deduped.
        assert_eq!(
            build_quest_digest(
                &[shoot(vec!["PmcBot", "pmcBotBlackDiv", "blackDivision"], 6)],
                &[]
            ),
            "Kill Raiders/Black Division ×6"
        );
        // A token with no display name falls back to the dataset's
        // own objective wording — never the raw key.
        let unknown = shoot(vec!["bossStormtrooper"], 1);
        let w2 = vec!["Locate and neutralize any Boss".to_string()];
        assert_eq!(build_quest_digest(&[unknown], &w2), "Locate and neutralize any Boss");
        // …and with no wording available, a generic line — still
        // never the raw key.
        assert_eq!(
            build_quest_digest(&[shoot(vec!["bossStormtrooper"], 2)], &[]),
            "Kill targets ×2"
        );
        // The Punisher - Part 6 any-boss pool (21 tokens incl.
        // unresolved ones) falls back to its wording whole.
        let pool = shoot(
            vec![
                "bossBoar", "bossBully", "bossBullyBlackDiv", "bossGluhar", "bossKilla",
                "bossKillaAgro", "bossKnight", "bossKojaniy", "bossKolontay", "bossPartisan",
                "bossSanitar", "bossStormtrooper", "bossTagilla", "bossTagillaAgro", "bossWedge",
                "bossWedgeLab", "followerBigPipe", "followerBirdEye", "followerBullyBlackDiv",
                "followerWedgeLab", "infectedTagilla",
            ],
            1,
        );
        assert_eq!(build_quest_digest(&[pool], &w2), "Locate and neutralize any Boss");
    }

    #[test]
    fn v225b_snapshot_markers_class_digest() {
        let dir = TestDir::new("v225b-snap");
        let meta_json = json!({
            "version": 3,
            "quests": {
                "600000000000000000000001": {
                    "name": "Marker Op",
                    "trader": "Peacekeeper",
                    "map": "Shoreline",
                    "maps": ["Shoreline"],
                    "obj_struct": [
                        {"type": "mark", "marker": "MS2000 Marker", "count": 1, "maps": ["Shoreline"]},
                        {"type": "mark", "marker": "MS2000 Marker", "count": 1, "maps": ["Shoreline"]}
                    ],
                    "required_items": [
                        {"item": "5991b51486f77447b112d44f", "name": "MS2000 Marker", "count": 2, "fir": false, "kind": "mark", "optional": false}
                    ]
                },
                "600000000000000000000002": {
                    "name": "Flash Op",
                    "trader": "Skier",
                    "obj_struct": [
                        {"type": "findItem", "items": ["Secure Flash drive"], "count": 1, "fir": true},
                        {"type": "giveItem", "items": ["Secure Flash drive"], "count": 1, "fir": true}
                    ]
                },
                "600000000000000000000003": {
                    "name": "Mystery Seasonal",
                    "trader": "Skier",
                    "objectives": ["Override text only"]
                }
            },
            "items": { "5991b51486f77447b112d44f": "MS2000 Marker" }
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);
        let mut manual = Manual::default();
        for id in ["600000000000000000000001", "600000000000000000000002", "600000000000000000000003"] {
            manual.quests.insert(
                id.into(),
                ManualQuest { state: Some("active".into()), ..Default::default() },
            );
        }
        let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
        let quests = snap["quests"].as_array().unwrap();
        let by_name = |n: &str| quests.iter().find(|q| q["name"] == n).unwrap();
        // Addendum: the marker requirement reaches bring.markers
        // with its real count.
        let marker_op = by_name("Marker Op");
        assert_eq!(marker_op["bring"]["markers"][0]["name"], "MS2000 Marker");
        assert_eq!(marker_op["bring"]["markers"][0]["count"], 2);
        assert_eq!(marker_op["digest"], "Mark with MS2000 Marker ×2");
        assert!(marker_op.get("quest_class").is_none(), "mapped quest is not classified");
        // Mapless classes ride the snapshot.
        assert_eq!(by_name("Flash Op")["quest_class"], "ridealong");
        assert_eq!(by_name("Flash Op")["digest"], "1× Secure Flash drive (FIR)");
        assert_eq!(by_name("Mystery Seasonal")["quest_class"], "undocumented");
    }

    #[test]
    fn v229_inferred_map_quest_is_not_classified_mapless() {
        // Regression (Track E divergence): a seasonal quest whose
        // META entry carries no map/maps but whose objectives name
        // exactly one map resolves that map at snapshot build. The
        // mapless classification must NOT be stamped on it — the
        // client would file it under Stash/Menu while the map view
        // lists it on the map (Who's in Charge Here on Streets).
        let dir = TestDir::new("v229-inferred");
        let meta_json = json!({
            "version": 3,
            "quests": {
                "6000000000000000000000aa": {
                    "name": "Inferred Seasonal",
                    "trader": "Peacekeeper",
                    "objectives": ["Eliminate Scavs on Streets of Tarkov"]
                }
            },
            "items": {}
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);
        let mut manual = Manual::default();
        manual.quests.insert(
            "6000000000000000000000aa".into(),
            ManualQuest { state: Some("active".into()), ..Default::default() },
        );
        let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
        let quests = snap["quests"].as_array().unwrap();
        let q = quests.iter().find(|q| q["name"] == "Inferred Seasonal").unwrap();
        assert_eq!(q["map"], "Streets of Tarkov");
        assert!(
            q.get("quest_class").is_none(),
            "a quest with a resolved map is not mapless-classified"
        );
    }

    #[test]
    fn v225b_real_data_mapless_classification() {
        // The owner's 14 real mapless quests against the shipped
        // data dir (regenerated meta + season overrides).
        let data_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let meta = Meta::load(&data_dir);
        let class_of = |id: &str| {
            let qm = meta
                .resolve_quest(Some(id), "")
                .unwrap_or_else(|| panic!("quest id not resolved: {id}"));
            classify_mapless_quest(&qm).map(|s| s.to_string())
        };
        // Ride-alongs (6)
        for id in [
            "5979ed3886f77431307dc512", // What's on the Flash Drive?
            "596a1e6c86f7741ddc2d3206", // General Wares
            "5c0d190cd09282029f5390d8", // Grenadier
            "5ae4497b86f7744cf402ed00", // Sew it Good - Part 2
            "5ae4490786f7744ca822adcc", // Dressed to Kill
            "6b2396a07833ef20140f9f64", // Holiday Beyond the Means
        ] {
            assert_eq!(class_of(id).as_deref(), Some("ridealong"), "ridealong: {id}");
        }
        // Stash / Menu (5)
        for id in [
            "669fa3910c828825de06d69f", // A Healthy Alternative
            "59c9392986f7742f6923add2", // Aid Stations
            "5ac2428686f77412450b42bf", // Gunsmith - HK MP5
            "5ac2426c86f774138762edfe", // Gunsmith - AKS-74U
            "666314b0acf8442f8b0531a1", // Hell on Earth - Part 1
        ] {
            assert_eq!(class_of(id).as_deref(), Some("stash"), "stash: {id}");
        }
        // Undocumented seasonals (3)
        for id in [
            "6b13fa6dbe7c512e8d0f3feb", // Full Disclosure
            "6a5e9a5e11ef8ccb6404a18b", // Easy Money - Part 1 [Season PvP]
            "6b082d8218435408c90b9684", // Reshaping the Market
        ] {
            assert_eq!(class_of(id).as_deref(), Some("undocumented"), "undocumented: {id}");
        }
        // Humanitarian Supplies: the addendum's marker fix, end to end.
        let hs = meta
            .resolve_quest(Some("5a27b87686f77460de0252a8"), "")
            .expect("Humanitarian Supplies resolves");
        let marks: Vec<&crate::meta::RequiredItem> = hs
            .required_items
            .iter()
            .filter(|r| r.kind == "mark")
            .collect();
        assert_eq!(marks.len(), 1, "one aggregated mark requirement");
        assert_eq!(marks[0].name, "MS2000 Marker");
        assert_eq!(marks[0].count, 2);
    }

    // ---------- v2.31: raid plan snapshots ----------

    fn v231_event(ts: i64, kind: &str, session: &str, data: Value) -> Event {
        Event {
            id: format!("ev-{}-{}", kind, ts),
            v: 1,
            ts,
            kind: kind.into(),
            session: Some(session.into()),
            data,
        }
    }

    #[test]
    fn v231_capture_partitions_pool_and_freezes_config() {
        let dir = TestDir::new("v231-capture");
        let data = dir.0.join("data");
        fs::create_dir_all(&data).unwrap();
        // Settings store sits beside the data dir (shipped layout).
        fs::write(
            dir.0.join("config.json"),
            json!({
                "raid_skip": { "Customs": ["q-tigr"] },
                "raid_armed": { "Customs": ["q-armed"] }
            })
            .to_string(),
        )
        .unwrap();

        let q = |key: &str, name: &str, extra: Value| -> Value {
            let mut base = json!({
                "key": key, "name": name, "maps": ["Customs"], "state": "active"
            });
            base.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            base
        };
        let snap_quests = vec![
            q("q-bg", "Background Check", json!({ "leverage": 50.0, "state": "completed" })),
            q("q-blood", "Blood in the Water", json!({ "leverage": 40.0 })),
            q("q-tigr", "Tigr Safari", json!({ "leverage": 30.0 })),
            q("q-armed", "The Cult", json!({ "leverage": 25.0, "night_only": true })),
            q("q-night", "Night Sweep", json!({ "leverage": 20.0, "night_only": true })),
            q("q-turn", "Shortage", json!({ "tstate": "turnin" })),
            q("q-woods", "Shootout Picnic", json!({ "maps": ["Woods"] })),
            q("q-late", "Late Quest", json!({})),
            q("q-unid", "6b2a719d696bf7cc7750c6b5", json!({ "unidentified": true })),
            json!({ "key": "q-mapless", "name": "General Wares", "state": "active" }),
        ];
        let mut events: Vec<Event> = Vec::new();
        for key in [
            "q-bg", "q-blood", "q-tigr", "q-armed", "q-night", "q-turn", "q-woods", "q-unid",
            "q-mapless",
        ] {
            events.push(v231_event(1000, "quest.started", "sess1", json!({ "quest": key })));
        }
        // Background Check is finished DURING the raid (2500 > start
        // 2000): it was live at the start and belongs to the plan.
        events.push(v231_event(2500, "quest.finished", "sess1", json!({ "quest": "q-bg" })));
        // Late Quest is only accepted after the raid began.
        events.push(v231_event(3000, "quest.started", "sess1", json!({ "quest": "q-late" })));

        let start1 = v231_event(
            2000,
            "raid.started",
            "sess1",
            json!({ "map": "Customs", "short_id": "PLAN1" }),
        );
        let mut store = RaidPlanStore::default();
        let n = capture_raid_plans(&data, &events, &snap_quests, &[start1.clone()], &mut store);
        assert_eq!(n, 1);
        let plan = &store.plans["id:PLAN1"];
        let run_keys: Vec<&str> = plan.run.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(run_keys, vec!["q-bg", "q-blood", "q-armed"], "run: {:?}", run_keys);
        assert!(plan.run.iter().find(|p| p.key == "q-armed").unwrap().armed);
        assert!(!plan.run.iter().find(|p| p.key == "q-bg").unwrap().armed);
        let skipped_keys: Vec<&str> = plan.skipped.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(skipped_keys, vec!["q-tigr"]);
        let out_keys: Vec<&str> = plan.conditional_out.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(out_keys, vec!["q-night"]);

        // Re-capturing the same start is a no-op (first capture wins).
        let n = capture_raid_plans(&data, &events, &snap_quests, &[start1], &mut store);
        assert_eq!(n, 0);
        assert_eq!(store.plans.len(), 1);

        // Config edits apply to FUTURE raids only: unskip Tigr,
        // disarm The Cult, and raid again at 6000 (Background Check
        // finished at 2500, so it is no longer live).
        fs::write(dir.0.join("config.json"), json!({}).to_string()).unwrap();
        let start2 = v231_event(
            6000,
            "raid.started",
            "sess1",
            json!({ "map": "Customs", "short_id": "PLAN2" }),
        );
        let n = capture_raid_plans(&data, &events, &snap_quests, &[start2], &mut store);
        assert_eq!(n, 1);
        let plan2 = &store.plans["id:PLAN2"];
        let run2: Vec<&str> = plan2.run.iter().map(|p| p.key.as_str()).collect();
        assert!(run2.contains(&"q-tigr"), "unskipped quest joins the new plan: {:?}", run2);
        assert!(!run2.contains(&"q-bg"), "finished quest is not live for the new plan");
        let out2: Vec<&str> = plan2.conditional_out.iter().map(|p| p.key.as_str()).collect();
        assert!(out2.contains(&"q-armed"), "disarmed conditional held out of the new plan");
        // ...while the first plan is byte-identical history.
        let plan1 = &store.plans["id:PLAN1"];
        assert_eq!(plan1.skipped.len(), 1);
        assert_eq!(plan1.skipped[0].key, "q-tigr");
        assert!(plan1.run.iter().find(|p| p.key == "q-armed").unwrap().armed);
    }

    #[test]
    fn v231_outcome_attribution_is_window_scoped() {
        let dir = TestDir::new("v231-outcome");
        fs::write(
            dir.0.join("season_overrides.json"),
            json!({ "daily_templates": [], "quests": {}, "traders": {} }).to_string(),
        )
        .unwrap();
        fs::write(
            dir.0.join("tarkov-meta.json"),
            json!({ "traders": {}, "quests": {}, "items": {} }).to_string(),
        )
        .unwrap();
        let meta = Meta::load(&dir.0);
        let manual = load_manual(&dir.0);

        let evs = vec![
            v231_event(2000, "raid.started", "s1", json!({ "map": "Customs", "short_id": "R1" })),
            v231_event(2300, "quest.finished", "s1", json!({ "quest": "q1" })),
            v231_event(2400, "quest.started", "s1", json!({ "quest": "q3" })),
            v231_event(1500, "quest.finished", "s1", json!({ "quest": "q2" })),
            v231_event(2900, "quest.finished", "s1", json!({ "quest": "q2" })),
            v231_event(2600, "raid.match_over", "s1", json!({})),
        ];
        let mut store = RaidPlanStore::default();
        store.plans.insert(
            "id:R1".to_string(),
            RaidPlan {
                map: "Customs".into(),
                start_ts: 2000,
                start_utc: timeutil::iso(2000),
                session: Some("s1".into()),
                short_id: Some("R1".into()),
                captured_utc: timeutil::iso(2000),
                run: vec![
                    RaidPlanQuest { key: "q1".into(), name: "Quest One".into(), armed: false },
                    RaidPlanQuest { key: "q2".into(), name: "Quest Two".into(), armed: false },
                    RaidPlanQuest { key: "q3".into(), name: "Quest Three".into(), armed: true },
                ],
                skipped: vec![RaidPlanQuest {
                    key: "q9".into(),
                    name: "Quest Nine".into(),
                    armed: false,
                }],
                conditional_out: vec![],
            },
        );
        let snap = build_snapshot_full_for_build(
            &evs,
            &manual,
            &meta,
            &Cursor::default(),
            &Anchors::embedded_default(),
            &[],
            &store,
            None,
        );
        let raids = snap["raids"].as_array().unwrap();
        assert_eq!(raids.len(), 1);
        let plan = &raids[0]["plan"];
        assert_eq!(plan["run"][0]["outcome"], "finished", "in-window finish counts");
        assert!(
            plan["run"][1]["outcome"].is_null(),
            "finishes before AND after the window never count: {}",
            plan["run"][1]
        );
        assert_eq!(plan["run"][2]["outcome"], "started");
        assert_eq!(plan["run"][2]["armed"], true);
        assert_eq!(plan["skipped"][0]["key"], "q9");
        assert_eq!(plan["end"]["signal"], "match_over");
        assert_eq!(plan["end"]["ts_utc"], timeutil::iso(2600));

        // No stored plan -> the raid renders outcome-only (no plan key).
        let snap2 = build_snapshot_full_for_build(
            &evs,
            &manual,
            &meta,
            &Cursor::default(),
            &Anchors::embedded_default(),
            &[],
            &RaidPlanStore::default(),
            None,
        );
        assert!(snap2["raids"][0].get("plan").is_none());
    }

    #[test]
    fn v231_digest_captures_plan_and_later_config_edits_do_not_rewrite_it() {
        let dir = TestDir::new("v231-digest");
        let logs = dir.0.join("logs");
        let data = dir.0.join("data");
        let sess_name = "log_2099.01.01_00-00-00_9.9.9.9";
        let sess_dir = logs.join(sess_name);
        fs::create_dir_all(&sess_dir).unwrap();
        fs::create_dir_all(&data).unwrap();
        // Seed meta like the integration fixtures do.
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        fs::copy(
            manifest.join("tests/fixture-meta/tarkov-meta.json"),
            data.join("tarkov-meta.json"),
        )
        .unwrap();
        fs::copy(
            manifest.join("data/season_overrides.json"),
            data.join("season_overrides.json"),
        )
        .unwrap();
        fs::copy(
            manifest.join("tests/fixture-meta/manual.json"),
            data.join("manual.json"),
        )
        .unwrap();
        // Standing configuration: Tigr Safari is skipped on Customs.
        fs::write(
            dir.0.join("config.json"),
            json!({ "raid_skip": { "Customs": ["5a27b7a786f774579c3eb376"] } }).to_string(),
        )
        .unwrap();

        let bg = "5936da9e86f7742d65037edf"; // Background Check (Customs)
        let blood = "5968eb3186f7741dde183a4d"; // Blood in the Water (Customs)
        let tigr = "5a27b7a786f774579c3eb376"; // Tigr Safari (Customs)
        // Record builder (wall = "2099-01-01 09:50:00").
        let rec = |wall: &str, mtype: u64, qid: &str, seq: u32| -> String {
            let dt = timeutil::parse_log_ts(wall).unwrap();
            format!(
                "{wall}.000|9.9.9.9|Info|push-notifications|Got notification | ChatMessageReceived\n{{\n  \"type\": \"new_message\",\n  \"eventId\": \"eeeeeeeeeeeeeeeeeeeeee{seq:02x}\",\n  \"message\": {{\n    \"_id\": \"dddddddddddddddddddddd{seq:02x}\",\n    \"uid\": \"5935c25fb3acc3127c3d9\",\n    \"type\": {mtype},\n    \"dt\": {dt},\n    \"text\": \"quest\",\n    \"templateId\": \"{qid} description\"\n  }}\n}}\n"
            )
        };
        let pn = [
            rec("2099-01-01 09:50:00", 10, bg, 1),
            rec("2099-01-01 09:51:00", 10, blood, 2),
            rec("2099-01-01 09:52:00", 10, tigr, 3),
            rec("2099-01-01 10:20:00", 12, bg, 4),
        ]
        .concat();
        fs::write(sess_dir.join("push-notifications_000.log"), &pn).unwrap();
        let app = "2099-01-01 09:49:00.000|9.9.9.9|Info|application|Session mode: PvpSeason\n\
                   2099-01-01 10:03:00.000|9.9.9.9|Debug|application|TRACE-NetworkGameCreate profileStatus: 'Location: bigmap, shortId: PLAN1'\n\
                   2099-01-01 10:04:00.000|9.9.9.9|Info|application|GameStarted:1.0 real:2.0\n";
        fs::write(sess_dir.join("application_000.log"), app).unwrap();
        let out = "2099-01-01 10:05:00.000|9.9.9.9|Info|output|noise\n\
                   2099-01-01 10:30:00.000|9.9.9.9|Info|output|backend|WebSocketSharp - binary message received: type=Notification, trackingId=ffffffffffffffffffffffff, payloadType=userMatchOver, payloadLength=10\n";
        fs::write(sess_dir.join("output_000.log"), out).unwrap();

        let cfg = Config {
            logs_dir: Some(logs.clone()),
            data_dir: data.clone(),
            port: 0,
            utc_offset_minutes: Some(0),
        };
        let r1 = run_digest(&cfg).unwrap();
        assert_eq!(r1.raid_plans_captured, 1, "one raid start ingested, one plan captured");

        let store = load_raid_plans(&data);
        let plan = store
            .plans
            .get("id:PLAN1")
            .expect("plan persisted under the raid's short_id key");
        let run_names: Vec<&str> = plan.run.iter().map(|p| p.name.as_str()).collect();
        assert!(run_names.contains(&"Background Check"), "run: {:?}", run_names);
        assert!(run_names.contains(&"Blood in the Water"), "run: {:?}", run_names);
        assert_eq!(plan.skipped.len(), 1);
        assert_eq!(plan.skipped[0].key, tigr);

        let snap = load_snapshot(&data);
        let raid = snap["raids"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["plan"]["map"] == "Customs")
            .expect("snapshot raid carries its plan");
        let outcomes: Vec<(&str, Option<&str>)> = raid["plan"]["run"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["name"].as_str().unwrap(), p["outcome"].as_str()))
            .collect();
        assert!(
            outcomes.contains(&("Background Check", Some("finished"))),
            "in-raid completion marked: {:?}",
            outcomes
        );
        assert!(
            outcomes.contains(&("Blood in the Water", None)),
            "no in-window event reads as no progress: {:?}",
            outcomes
        );
        assert_eq!(raid["plan"]["end"]["signal"], "match_over");

        // Later config edit (unskip everything) + a post-raid finish
        // for Blood in the Water: the stored plan must not move, and
        // the out-of-window finish must not leak into the outcome.
        fs::write(dir.0.join("config.json"), json!({}).to_string()).unwrap();
        let pn2 = format!("{}{}", pn, rec("2099-01-01 10:35:00", 12, blood, 5));
        fs::write(sess_dir.join("push-notifications_000.log"), &pn2).unwrap();
        let r2 = run_digest(&cfg).unwrap();
        assert_eq!(r2.raid_plans_captured, 0, "no new raid starts, no new plans");
        let store2 = load_raid_plans(&data);
        assert_eq!(
            store2.plans["id:PLAN1"].skipped.len(),
            1,
            "the config edit did not rewrite the stored plan"
        );
        let snap2 = load_snapshot(&data);
        let raid2 = snap2["raids"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["plan"]["map"] == "Customs")
            .unwrap();
        let blood_outcome = raid2["plan"]["run"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "Blood in the Water")
            .unwrap()["outcome"]
            .clone();
        assert!(
            blood_outcome.is_null(),
            "post-raid finish stays out of the raid's outcome: {}",
            blood_outcome
        );
    }

    #[test]
    fn phase2_collapsed_objectives_keep_counts_and_visit_multi_point() {
        let mut v1 = os("visit");
        v1.maps = vec!["Factory".into(), "Night Factory".into()];
        let mut v2 = os("visit");
        v2.maps = vec!["Customs".into()];
        let texts = vec![
            "Locate a good tripwire installation spot in the breach room on Factory".to_string(),
            "Locate a good tripwire installation spot at the three-story dorm stairs on Customs".to_string(),
        ];
        let collapsed = build_collapsed_objectives(&[v1.clone(), v2.clone()], &texts);
        assert_eq!(collapsed.len(), 1);
        assert_eq!(collapsed[0]["verb"], "visit");
        assert_eq!(collapsed[0]["text"], "Visit 2 locations");
        assert_eq!(collapsed[0]["count"], 2);
        assert_eq!(collapsed[0]["maps"], json!(["Factory", "Customs"]));
        assert_eq!(collapsed[0]["source_indices"], json!([0, 1]));
        assert_eq!(build_quest_digest(&[v1, v2], &texts), "Visit 2 locations");

        // Multi-point plantItem collapses with summed count.
        let mut p1 = os("plantItem");
        p1.items = vec!["WI-FI Camera".into()];
        p1.maps = vec!["Lighthouse".into()];
        let p2 = p1.clone();
        let p3 = p1.clone();
        let cp = build_collapsed_objectives(&[p1, p2, p3], &[]);
        assert_eq!(cp.len(), 1);
        assert_eq!(cp[0]["verb"], "plant");
        assert_eq!(cp[0]["text"], "Plant WI-FI Camera ×3");
        assert_eq!(cp[0]["count"], 3);
    }

    #[test]
    fn phase2_strict_pack_vs_grab_and_no_non_fir_or_gunsmith_bring() {
        let dir = TestDir::new("phase2-pack-grab");
        let meta_json = json!({
            "version": 3,
            "key_item_ids": ["f00000000000000000000001"],
            "quests": {
                "a00000000000000000000001": {
                    "name": "Scope the Clearing",
                    "trader": "Mechanic",
                    "map": "Lighthouse",
                    "maps": ["Lighthouse"],
                    "obj_struct": [
                        {"type": "plantItem", "items": ["WI-FI Camera"], "count": 1, "maps": ["Lighthouse"]},
                        {"type": "plantItem", "items": ["WI-FI Camera"], "count": 1, "maps": ["Lighthouse"]},
                        {"type": "plantItem", "items": ["WI-FI Camera"], "count": 1, "maps": ["Lighthouse"]}
                    ],
                    "required_items": [
                        {"item": "i_cam", "name": "WI-FI Camera", "count": 1, "fir": false, "kind": "plantItem"},
                        {"item": "f00000000000000000000001", "name": "Hillside Key", "count": 1, "fir": false, "kind": "findItem"},
                        {"item": "i_mark", "name": "MS2000 Marker", "count": 2, "fir": false, "kind": "mark"},
                        {"item": "i_fir", "name": "Gas analyzer", "count": 2, "fir": true, "kind": "findItem"},
                        {"item": "i_nonfir", "name": "Note with code word Voron", "count": 1, "fir": false, "kind": "findItem"}
                    ],
                    "quest_items": [
                        {"item": "qi_grab", "name": "Secure Folder 0052", "count": 1, "kind": "findQuestItem"},
                        {"item": "qi_stash", "name": "Already Held Folder", "count": 1, "kind": "giveQuestItem"}
                    ]
                },
                "a00000000000000000000002": {
                    "name": "Gunsmith - Part 1",
                    "trader": "Mechanic",
                    "required_items": [
                        {"item": "w_mp133", "name": "MP-133", "count": 1, "fir": false, "kind": "buildWeapon"},
                        {"item": "w_weapon", "name": "MP-133 Alt", "count": 1, "fir": false, "kind": "weapon"}
                    ]
                }
            },
            "items": {
                "i_cam": "WI-FI Camera",
                "f00000000000000000000001": "Hillside Key",
                "i_mark": "MS2000 Marker",
                "i_fir": "Gas analyzer",
                "i_nonfir": "Note with code word Voron"
            }
        });
        fs::write(dir.0.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
        let meta = Meta::load(&dir.0);
        let mut manual = Manual::default();
        for id in ["a00000000000000000000001", "a00000000000000000000002"] {
            manual.quests.insert(
                id.into(),
                ManualQuest { state: Some("active".into()), ..Default::default() },
            );
        }
        let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
        let quests = snap["quests"].as_array().unwrap();

        let scope = quests.iter().find(|q| q["name"] == "Scope the Clearing").unwrap();
        let pack = scope["bring"]["pack"].as_array().unwrap();
        let grab = scope["bring"]["grab"].as_array().unwrap();
        let stash = scope["bring"]["stash"].as_array().unwrap();

        // PACK holds key + marker + plantItem with summed count 3.
        assert!(pack.iter().any(|x| x["bucket"] == "key" && x["name"] == "Hillside Key"));
        assert!(pack.iter().any(|x| x["bucket"] == "marker" && x["name"] == "MS2000 Marker" && x["count"] == 2));
        assert!(pack.iter().any(|x| x["bucket"] == "item" && x["name"] == "WI-FI Camera" && x["count"] == 3));
        assert_eq!(scope["bring"]["items"][0]["count"], 3);

        // GRAB holds quest_item (findQuestItem) + FiR item with "Grab:" label; pure giveQuestItem excluded.
        assert!(grab.iter().any(|x| x["bucket"] == "quest_item" && x["name"] == "Secure Folder 0052" && x["label"] == "Grab: Secure Folder 0052"));
        assert!(grab.iter().any(|x| x["bucket"] == "fir" && x["name"] == "Gas analyzer" && x["count"] == 2 && x["label"] == "Grab: Gas analyzer"));
        assert!(!grab.iter().any(|x| x["name"] == "Already Held Folder"));

        // Non-FiR non-key findItem lands in stash, never PACK or GRAB.
        assert!(stash.iter().any(|x| x["name"] == "Note with code word Voron"));
        assert!(!pack.iter().any(|x| x["name"] == "Note with code word Voron"));
        assert!(!grab.iter().any(|x| x["name"] == "Note with code word Voron"));

        // PACK and GRAB are strictly disjoint.
        for p in pack {
            assert!(!grab.iter().any(|g| g["item"] == p["item"] && g["name"] == p["name"]));
        }

        // Gunsmith is never a raid bring.
        let gs = quests.iter().find(|q| q["name"] == "Gunsmith - Part 1").unwrap();
        assert!(gs["bring"]["pack"].as_array().unwrap().is_empty());
        assert!(gs["bring"]["kit"].as_array().unwrap().is_empty());
        assert!(gs["bring"]["items"].as_array().unwrap().is_empty());
        assert_eq!(gs["bring"]["stash"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn phase2_off_map_steps_tagged_and_never_dropped() {
        let mut s1 = os("visit");
        s1.maps = vec!["Factory".into(), "Night Factory".into()];
        let mut s2 = os("visit");
        s2.maps = vec!["Customs".into()];
        let texts = vec![
            "Locate a good tripwire installation spot in the breach room on Factory".to_string(),
            "Locate a good tripwire installation spot at the three-story dorm stairs on Customs".to_string(),
        ];
        let on_factory = build_quest_steps(&[s1, s2], &texts, Some("Factory"));
        assert_eq!(on_factory.len(), 2);
        assert_eq!(on_factory[0]["maps"], json!(["Factory"]));
        assert_eq!(on_factory[0]["off_map"], false);
        assert!(on_factory[0]["map_tag"].is_null());
        assert_eq!(on_factory[1]["maps"], json!(["Customs"]));
        assert_eq!(on_factory[1]["off_map"], true);
        assert_eq!(on_factory[1]["map_tag"], "Customs");

        let on_customs = annotate_steps_for_map(&on_factory, "Customs");
        assert_eq!(on_customs.len(), 2);
        assert_eq!(on_customs[0]["off_map"], true);
        assert_eq!(on_customs[0]["map_tag"], "Factory");
        assert_eq!(on_customs[1]["off_map"], false);
        assert!(on_customs[1]["map_tag"].is_null());
    }

    #[test]
    fn job_for_a_patriot_correction_and_zero_drift() {
        let data_dir = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/data"));
        let raw_meta: Value =
            serde_json::from_str(&fs::read_to_string(data_dir.join("tarkov-meta.json")).unwrap())
                .unwrap();
        let raw_ov_str = fs::read_to_string(data_dir.join("season_overrides.json")).unwrap();
        let mut raw_ov: Value = serde_json::from_str(&raw_ov_str).unwrap();
        raw_ov.as_object_mut().unwrap().remove("quest_corrections");

        // Build a baseline Meta from the exact same shipped files minus quest_corrections.
        let tmp = TestDir::new("patriot-baseline");
        fs::copy(data_dir.join("tarkov-meta.json"), tmp.0.join("tarkov-meta.json")).unwrap();
        fs::write(
            tmp.0.join("season_overrides.json"),
            serde_json::to_vec(&raw_ov).unwrap(),
        )
        .unwrap();

        let meta_after = Meta::load(&data_dir);
        let meta_before = Meta::load(&tmp.0);

        let qid = "64f5deac39e45b527a7c4232";
        let expected_obj = "Eliminate 10 PMCs with AK-12 with the proprietary suppressor and PS-320 scope on Streets of Tarkov, Shoreline, or Ground Zero";
        let expected_maps = vec![
            "Streets of Tarkov".to_string(),
            "Shoreline".to_string(),
            "Ground Zero".to_string(),
        ];

        // (a) Corrected quest fields, obj_struct, digest, steps, and Maps quest sets.
        let q = meta_after.resolve_quest(Some(qid), qid).unwrap();
        assert_eq!(q.objectives, vec![expected_obj]);
        assert_eq!(q.maps, expected_maps);
        assert_eq!(q.obj_struct.len(), 1);
        assert_eq!(q.obj_struct[0].count, 10);
        assert_eq!(q.obj_struct[0].maps, expected_maps);

        let digest = build_quest_digest(&q.obj_struct, &q.objectives);
        assert!(digest.contains("10"), "digest should mention 10: {digest}");
        assert!(!digest.contains("20"), "digest must not mention 20: {digest}");
        for wrong in ["Customs", "Lighthouse", "Reserve"] {
            assert!(
                !digest.contains(wrong) && !q.maps.iter().any(|m| m == wrong),
                "wrong map {wrong} leaked into digest/maps: {digest}"
            );
        }

        let steps = build_quest_steps(&q.obj_struct, &q.objectives, None);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0]["count"], 10);
        assert_eq!(steps[0]["maps"], json!(expected_maps));

        // Verify Maps/Dispatch map set membership via step annotation.
        for right in &expected_maps {
            let annotated = build_quest_steps(&q.obj_struct, &q.objectives, Some(right));
            assert_eq!(annotated[0]["off_map"], false, "expected on-map for {right}");
        }
        for wrong in ["Customs", "Lighthouse", "Reserve", "Woods", "Interchange", "Factory", "Labs"] {
            let annotated = build_quest_steps(&q.obj_struct, &q.objectives, Some(wrong));
            assert_eq!(annotated[0]["off_map"], true, "expected off-map for {wrong}");
        }

        // Uncorrected fields remain byte-identical to the raw dataset entry.
        let raw_q = &raw_meta["quests"][qid];
        assert_eq!(q.trader.as_deref(), raw_q["trader"].as_str());
        assert_eq!(q.min_level, raw_q["min_level"].as_i64());
        assert_eq!(q.experience, raw_q["experience"].as_i64().unwrap());
        assert_eq!(q.wiki.as_deref(), raw_q["wiki"].as_str());
        assert_eq!(q.note, None);
        assert_eq!(serde_json::to_value(&q.rep_rewards).unwrap(), raw_q["rep_rewards"]);
        assert_eq!(serde_json::to_value(&q.item_rewards).unwrap(), raw_q["item_rewards"]);
        assert_eq!(serde_json::to_value(&q.craft_unlocks).unwrap(), raw_q["craft_unlocks"]);
        assert_eq!(serde_json::to_value(&q.required_items).unwrap(), raw_q["required_items"]);

        // (b) The 4 existing overlapping quests resolve identically before vs after.
        for overlap_id in [
            "6b23954a94fc85aa490af7d4", // Cheer Up
            "6b2396a07833ef20140f9f64", // Holiday Beyond the Means
            "6b23950e626dbe7e720e00a7", // Christmas Dinner (dataset id)
            "657315e270bb0b8dba00cc48", // Burning Rubber (dataset id)
        ] {
            let b = meta_before.resolve_quest(Some(overlap_id), overlap_id).unwrap();
            let a = meta_after.resolve_quest(Some(overlap_id), overlap_id).unwrap();
            assert_eq!(a.name, b.name, "name drifted for {overlap_id}");
            assert_eq!(a.map, b.map, "map drifted for {overlap_id}");
            assert_eq!(a.maps, b.maps, "maps drifted for {overlap_id}");
            assert_eq!(a.objectives, b.objectives, "objectives drifted for {overlap_id}");
            assert_eq!(
                serde_json::to_string(&a.obj_struct).unwrap(),
                serde_json::to_string(&b.obj_struct).unwrap(),
                "obj_struct drifted for {overlap_id}"
            );
            assert_eq!(a.trader, b.trader, "trader drifted for {overlap_id}");
            assert_eq!(a.note, b.note, "note drifted for {overlap_id}");
        }

        // (c) Deterministic FNV-1a spot-hash over every other quest's resolved (objectives, maps).
        fn fnv1a_update(mut h: u64, s: &str) -> u64 {
            for b in s.bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
            h
        }
        let mut ids: Vec<&str> = raw_meta["quests"]
            .as_object()
            .unwrap()
            .keys()
            .map(|k| k.as_str())
            .filter(|k| *k != qid)
            .collect();
        ids.sort_unstable();
        let mut hash_before = 0xcbf29ce484222325u64;
        let mut hash_after = 0xcbf29ce484222325u64;
        for id in &ids {
            let qb = meta_before.resolve_quest(Some(id), id).unwrap();
            let qa = meta_after.resolve_quest(Some(id), id).unwrap();
            hash_before = fnv1a_update(hash_before, id);
            hash_before = fnv1a_update(hash_before, &serde_json::to_string(&(&qb.objectives, &qb.maps)).unwrap());
            hash_after = fnv1a_update(hash_after, id);
            hash_after = fnv1a_update(hash_after, &serde_json::to_string(&(&qa.objectives, &qa.maps)).unwrap());
        }
        assert_eq!(hash_after, hash_before, "other quests' objectives/maps drifted");
        assert!(ids.len() > 500, "expected full dataset join, got {} quests", ids.len());
    }

    #[test]
    fn mega_item_list_collapses_above_threshold_and_preserves_small_lists() {
        let small = ObjStruct {
            otype: "giveItem".into(),
            items: (1..=8).map(|i| format!("Item {i}")).collect(),
            count: 2,
            fir: true,
            item_category: Some("Ignored Category".into()),
            ..Default::default()
        };
        assert_eq!(
            build_quest_digest(&[small.clone()], &[]),
            "2× Item 1 + Item 2 + Item 3 + Item 4 + Item 5 + Item 6 + Item 7 + Item 8 (FIR)"
        );
        let small_steps = build_quest_steps(&[small], &["Hand over 8 items".into()], None);
        assert_eq!(small_steps[0]["text"], "Hand over 8 items");

        let large_cat = ObjStruct {
            otype: "giveItem".into(),
            items: (1..=12).map(|i| format!("Balaclava {i}")).collect(),
            count: 15,
            fir: true,
            item_category: Some("Face Cover".into()),
            ..Default::default()
        };
        assert_eq!(
            build_quest_digest(&[large_cat.clone()], &[]),
            "Hand over 15× any Face Cover (FiR)"
        );
        let cat_steps = build_quest_steps(&[large_cat], &["truncated…".into()], None);
        assert_eq!(cat_steps[0]["text"], "Hand over 15× any Face Cover (FiR)");

        let large_nocat = ObjStruct {
            otype: "findItem".into(),
            items: (1..=9).map(|i| format!("Grenade {i}")).collect(),
            count: 10,
            fir: false,
            item_category: None,
            ..Default::default()
        };
        assert_eq!(
            build_quest_digest(&[large_nocat], &[]),
            "Find 10× any of 9 items"
        );
    }

    #[test]
    fn scavenger_digest_and_full_item_lists_real_data() {
        let data_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data");
        if !data_dir.join("tarkov-meta.json").exists() {
            return;
        }
        let meta = Meta::load(&data_dir);
        let q = meta
            .resolve_quest(Some("5c112d7e86f7740d6f647486"), "5c112d7e86f7740d6f647486")
            .expect("Scavenger present in tarkov-meta.json");
        assert_eq!(q.obj_struct.len(), 5);
        let expected_counts = [110, 88, 28, 43, 49];
        for (i, &n) in expected_counts.iter().enumerate() {
            assert_eq!(q.obj_struct[i].items.len(), n, "Scavenger obj[{i}] item count");
            assert_eq!(q.obj_struct[i].count, 15);
            assert!(q.obj_struct[i].fir);
            assert!(
                q.obj_struct[i].item_category.is_some(),
                "Scavenger obj[{i}] should carry shared item_category"
            );
        }
        let collapsed = build_collapsed_objectives(&q.obj_struct, &q.objectives);
        assert_eq!(collapsed.len(), 5);
        for c in &collapsed {
            let t = c["text"].as_str().unwrap();
            assert!(t.starts_with("Hand over 15× any "), "unexpected collapsed line: {t}");
            assert!(t.ends_with(" (FiR)"), "FiR marker missing: {t}");
            assert!(t.len() < 60, "collapsed line too long: {t}");
        }
        let digest = build_quest_digest(&q.obj_struct, &q.objectives);
        assert!(digest.len() < 120, "Scavenger digest too long: {digest}");
        assert!(digest.contains("15× any "), "digest missing count/summary: {digest}");
        assert!(digest.contains("(FiR)"), "digest missing FiR: {digest}");
    }
}

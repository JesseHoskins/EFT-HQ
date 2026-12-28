//! State files: cursor.json, events.ndjson, manual.json, snapshot.json.
//! All writes are atomic (tmp + rename). Snapshot is capped under 30 KB.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::meta::Meta;
use crate::parser::{self, Event, PendingRaid};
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
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct SessionCursor {
    pub tz_correction: Option<i64>,
    pub sealed: bool,
    pub pending: PendingRaid,
    #[serde(default)]
    pub seen_short_ids: Vec<String>,
}

#[derive(Serialize, Deserialize, Default)]
pub struct Cursor {
    pub files: HashMap<String, FileCursor>,
    pub sessions: HashMap<String, SessionCursor>,
    pub game_version: Option<String>,
    pub parse_errors: u64,
    pub level_max: i64,
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn load_cursor(data_dir: &Path) -> Cursor {
    read_json(&data_dir.join("cursor.json"))
}

pub fn save_cursor(data_dir: &Path, c: &Cursor) -> std::io::Result<()> {
    atomic_write(&data_dir.join("cursor.json"), &serde_json::to_vec_pretty(c).unwrap())
}

pub fn load_events(data_dir: &Path) -> Vec<Event> {
    let raw = match fs::read_to_string(data_dir.join("events.ndjson")) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    raw.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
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

// ---------- manual.json ----------

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct ManualQuest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub pct: Option<i64>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub map: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub updated_utc: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Manual {
    #[serde(default)]
    pub level: Option<i64>,
    #[serde(default)]
    pub level_updated_utc: Option<String>,
    #[serde(default)]
    pub quests: BTreeMap<String, ManualQuest>,
    #[serde(default)]
    pub notes: Vec<Value>,
}

pub fn load_manual(data_dir: &Path) -> Manual {
    read_json(&data_dir.join("manual.json"))
}

pub fn save_manual(data_dir: &Path, m: &Manual) -> std::io::Result<()> {
    atomic_write(&data_dir.join("manual.json"), &serde_json::to_vec_pretty(m).unwrap())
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
    pub by_kind: BTreeMap<String, usize>,
}

fn header_hash(bytes: &[u8]) -> String {
    let n = bytes.len().min(256);
    format!("{:x}", Sha256::digest(&bytes[..n]))
}

fn file_kind(name: &str) -> Option<&'static str> {
    if name.contains("notifications") {
        Some("notifications")
    } else if name.starts_with("application") {
        Some("application")
    } else if name.starts_with("network-connection") {
        Some("network")
    } else if name.starts_with("output") {
        Some("output")
    } else {
        None // backend_* and anything else: never opened
    }
}

pub fn run_digest(cfg: &Config) -> Result<DigestReport, String> {
    let logs_dir = cfg.logs_dir.clone().ok_or("no logs dir configured (--logs-dir or config)")?;
    fs::create_dir_all(&cfg.data_dir).map_err(|e| e.to_string())?;
    let mut cursor = load_cursor(&cfg.data_dir);
    let existing = load_events(&cfg.data_dir);
    let mut known: HashSet<String> = existing.iter().map(|e| e.id.clone()).collect();
    let mut report = DigestReport {
        total_events: existing.len(),
        parse_errors: cursor.parse_errors,
        ..Default::default()
    };
    let mut level_max = cursor.level_max.max(
        existing
            .iter()
            .filter(|e| e.kind == "level.observed")
            .filter_map(|e| e.data.get("level").and_then(|v| v.as_i64()))
            .max()
            .unwrap_or(0),
    );

    let mut sessions: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&logs_dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("log_") && e.path().is_dir() {
                sessions.push((name, e.path()));
            }
        }
    }
    sessions.sort();
    let newest = sessions.last().map(|s| s.0.clone());

    for (session, dir) in &sessions {
        if cursor.sessions.get(session).map(|s| s.sealed).unwrap_or(false) {
            continue;
        }
        cursor.sessions.entry(session.clone()).or_default();
        if let Some(build) = session.rsplit('_').next() {
            if build.contains('.') {
                cursor.game_version = Some(build.to_string());
            }
        }
        report.sessions_processed += 1;
        let mut files: Vec<(String, PathBuf, &'static str)> = Vec::new();
        if let Ok(rd) = fs::read_dir(dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if let Some(kind) = file_kind(&name) {
                    files.push((name, e.path(), kind));
                }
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

        for (fname, fpath, kind) in &files {
            let key = format!("{}/{}", session, fname);
            let meta = match fs::metadata(fpath) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let fc = cursor.files.entry(key.clone()).or_default();
            if meta.len() < fc.offset {
                fc.offset = 0; // truncated/rotated
            }
            let head = read_prefix(fpath, 256);
            let hh = header_hash(&head);
            if fc.offset > 0 && !fc.header_hash.is_empty() && fc.header_hash != hh {
                fc.offset = 0; // file replaced
            }
            fc.header_hash = hh;
            if meta.len() == fc.offset {
                continue;
            }
            let data = read_range(fpath, fc.offset, meta.len()).map_err(|e| e.to_string())?;
            let base = fc.offset;
            let tz = cursor
                .sessions
                .get(session)
                .and_then(|s| s.tz_correction)
                .unwrap_or_else(|| cfg.default_tz_correction());
            let new_events: Vec<Event>;
            let consumed = match *kind {
                "notifications" => {
                    let out = parser::parse_notifications(session, fname, base, &data, tz);
                    if let Some(anchor) = out.tz_anchor {
                        cursor.sessions.entry(session.clone()).or_default().tz_correction = Some(anchor);
                    }
                    cursor.parse_errors += out.parse_errors;
                    new_events = out.events;
                    out.consumed
                }
                "application" => {
                    let (mut pending, mut seen) = {
                        let sc = cursor.sessions.get(session).cloned().unwrap_or_default();
                        (
                            sc.pending.clone(),
                            sc.seen_short_ids.iter().cloned().collect::<HashSet<String>>(),
                        )
                    };
                    let out = parser::parse_application(session, fname, base, &data, tz, &mut pending, &mut seen);
                    let sc = cursor.sessions.entry(session.clone()).or_default();
                    sc.pending = pending;
                    sc.seen_short_ids = seen.into_iter().collect();
                    new_events = out.events;
                    out.consumed
                }
                "network" => {
                    let out = parser::parse_network(session, fname, base, &data, tz);
                    new_events = out.events;
                    out.consumed
                }
                _ => {
                    let out = parser::parse_output(session, fname, base, &data, tz, &mut level_max);
                    new_events = out.events;
                    out.consumed
                }
            };
            let fc = cursor.files.get_mut(&key).unwrap();
            fc.offset = base + consumed as u64;
            for e in new_events {
                if known.insert(e.id.clone()) {
                    *report.by_kind.entry(e.kind.clone()).or_default() += 1;
                    report.new_events += 1;
                    append_events(&cfg.data_dir, std::slice::from_ref(&e)).map_err(|e| e.to_string())?;
                }
            }
        }
        if newest.as_deref() != Some(session.as_str()) {
            cursor.sessions.get_mut(session).unwrap().sealed = true;
        }
    }

    cursor.level_max = level_max;
    report.parse_errors = cursor.parse_errors;
    report.total_events = known.len();
    save_cursor(&cfg.data_dir, &cursor).map_err(|e| e.to_string())?;

    let events = load_events(&cfg.data_dir);
    let manual = load_manual(&cfg.data_dir);
    let meta = Meta::load(&cfg.data_dir);
    let snap = build_snapshot(&events, &manual, &meta, &cursor);
    write_snapshot(&cfg.data_dir, &snap).map_err(|e| e.to_string())?;
    Ok(report)
}

fn read_prefix(path: &Path, n: usize) -> Vec<u8> {
    use std::io::Read;
    let mut f = match fs::File::open(path) {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    let mut buf = vec![0u8; n];
    let read = f.read(&mut buf).unwrap_or(0);
    buf.truncate(read);
    buf
}

fn read_range(path: &Path, from: u64, to: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = fs::File::open(path)?;
    f.seek(SeekFrom::Start(from))?;
    let mut buf = vec![0u8; (to - from) as usize];
    f.read_exact(&mut buf)?;
    Ok(buf)
}

// ---------- snapshot ----------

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
    trader: Option<String>,
}

pub fn build_snapshot(events: &[Event], manual: &Manual, meta: &Meta, cursor: &Cursor) -> Value {
    // Log-derived quest states.
    let mut acc: HashMap<String, QuestAcc> = HashMap::new();
    let mut mode: Option<String> = None;
    let mut level_log: Option<i64> = None;
    let mut last_event_ts = 0i64;
    for e in events {
        last_event_ts = last_event_ts.max(e.ts);
        match e.kind.as_str() {
            "session.mode" => mode = e.data.get("mode").and_then(|v| v.as_str()).map(|s| s.to_string()),
            "level.observed" => {
                level_log = Some(level_log.unwrap_or(0).max(e.data.get("level").and_then(|v| v.as_i64()).unwrap_or(0)))
            }
            "quest.started" | "quest.failed" | "quest.finished" => {
                if let Some(q) = e.data.get("quest").and_then(|v| v.as_str()) {
                    let a = acc.entry(q.to_string()).or_insert(QuestAcc { log_state: None, log_ts: 0, trader: None });
                    if e.ts >= a.log_ts {
                        a.log_ts = e.ts;
                        a.log_state = Some(match e.kind.as_str() {
                            "quest.started" => "active",
                            "quest.failed" => "failed",
                            _ => "completed",
                        }.to_string());
                        a.trader = e.data.get("trader").and_then(|v| v.as_str()).map(|s| s.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    // Merge manual entries: keyed by quest id, or by name slug resolved via meta.
    #[derive(Default)]
    struct Merged {
        id: Option<String>,
        slug_key: Option<String>,
        log: Option<(String, i64, Option<String>)>,
        manual: Option<ManualQuest>,
    }
    let mut quests: BTreeMap<String, Merged> = BTreeMap::new();
    for (qid, a) in &acc {
        quests.entry(qid.clone()).or_default().log = Some((a.log_state.clone().unwrap(), a.log_ts, a.trader.clone()));
        quests.get_mut(qid).unwrap().id = Some(qid.clone());
    }
    for (key, mq) in &manual.quests {
        let target = if parser::is_24hex(key) {
            key.clone()
        } else if let Some(id) = meta.id_for_slug(key) {
            id
        } else {
            key.clone()
        };
        let e = quests.entry(target.clone()).or_default();
        if parser::is_24hex(&target) {
            e.id = Some(target);
        } else {
            e.slug_key = Some(target);
        }
        e.manual = Some(mq.clone());
    }

    let mut quest_list: Vec<Value> = Vec::new();
    for (key, m) in &quests {
        let qmeta = m.id.as_ref().and_then(|id| meta.quest(id)).or_else(|| meta.quest_by_slug(key));
        let manual_ts = m.manual.as_ref().and_then(|q| q.updated_utc.as_deref()).and_then(timeutil::parse_iso).unwrap_or(0);
        let log_ts = m.log.as_ref().map(|x| x.1).unwrap_or(0);
        // Merge rule: a log "finished" beats any older manual %; otherwise the
        // newer of (manual update, last log event) wins.
        let (state, pct, source, updated): (String, Option<i64>, &str, i64) =
            if let Some((ls, lts, _)) = &m.log {
                if ls == "completed" && *lts >= manual_ts {
                    ("completed".to_string(), Some(100), "log", *lts)
                } else if m.manual.is_some() && manual_ts >= *lts {
                    let mq = m.manual.as_ref().unwrap();
                    let st = if mq.pct.map(|p| p >= 100).unwrap_or(false) {
                        "completed".to_string()
                    } else {
                        mq.state.clone().unwrap_or_else(|| "active".to_string())
                    };
                    (st, mq.pct, "manual", manual_ts)
                } else {
                    (ls.clone(), if ls == "completed" { Some(100) } else { None }, "log", *lts)
                }
            } else if let Some(mq) = &m.manual {
                let st = if mq.pct.map(|p| p >= 100).unwrap_or(false) {
                    "completed".to_string()
                } else {
                    mq.state.clone().unwrap_or_else(|| "active".to_string())
                };
                (st, mq.pct, "manual", manual_ts)
            } else {
                continue;
            };
        let _ = log_ts;
        let name = m.manual.as_ref().and_then(|q| q.name.clone())
            .or_else(|| qmeta.map(|q| q.name.clone()))
            .unwrap_or_else(|| key.clone());
        let trader = m.log.as_ref().and_then(|x| x.2.clone())
            .and_then(|tid| meta.trader_name(&tid).map(|s| s.to_string()))
            .or_else(|| qmeta.and_then(|q| q.trader.clone()));
        let map = m.manual.as_ref().and_then(|q| q.map.clone())
            .or_else(|| qmeta.and_then(|q| q.map.clone()));
        let mut q = Map::new();
        q.insert("key".into(), json!(key));
        if let Some(id) = &m.id {
            q.insert("id".into(), json!(id));
        }
        q.insert("name".into(), json!(name));
        if let Some(t) = trader {
            q.insert("trader".into(), json!(t));
        }
        if let Some(mp) = map {
            q.insert("map".into(), json!(mp));
        }
        q.insert("state".into(), json!(state));
        q.insert("pct".into(), pct.map(|p| json!(p)).unwrap_or(Value::Null));
        q.insert("source".into(), json!(source));
        q.insert("updated_utc".into(), json!(timeutil::iso(updated)));
        if let Some(qm) = qmeta {
            if !qm.objectives.is_empty() {
                q.insert("objectives".into(), json!(qm.objectives));
            }
            if let Some(w) = &qm.wiki {
                q.insert("wiki".into(), json!(w));
            }
            if !qm.keys.is_empty() {
                q.insert("keys".into(), json!(qm.keys));
            }
            if !qm.fir_items.is_empty() {
                q.insert("fir_items".into(), json!(qm.fir_items.iter().map(|f| json!({"item": f.item, "name": f.name, "count": f.count})).collect::<Vec<_>>()));
            }
        }
        if let Some(mq) = &m.manual {
            if let Some(n) = &mq.note {
                if !n.is_empty() {
                    q.insert("note".into(), json!(n));
                }
            }
        }
        quest_list.push(Value::Object(q));
    }
    let state_rank = |q: &Value| match q.get("state").and_then(|v| v.as_str()) {
        Some("active") => 0,
        Some("failed") => 1,
        _ => 2,
    };
    quest_list.sort_by(|a, b| {
        state_rank(a).cmp(&state_rank(b)).then_with(|| {
            a.get("name").and_then(|v| v.as_str()).unwrap_or("").cmp(b.get("name").and_then(|v| v.as_str()).unwrap_or(""))
        })
    });

    // Raids: pair starts with match-overs (FIFO), net.disconnects as fallback.
    let mut starts: Vec<&Event> = events.iter().filter(|e| e.kind == "raid.started").collect();
    starts.sort_by_key(|e| e.ts);
    let mut ends: Vec<i64> = events.iter().filter(|e| e.kind == "raid.match_over").map(|e| e.ts).collect();
    if ends.is_empty() {
        ends = events.iter().filter(|e| e.kind == "net.disconnect").map(|e| e.ts).collect();
    }
    ends.sort();
    let mut used = vec![false; ends.len()];
    let mut raids: Vec<Value> = Vec::new();
    for s in &starts {
        let mut dur = None;
        for (i, et) in ends.iter().enumerate() {
            if !used[i] && *et >= s.ts {
                used[i] = true;
                dur = Some(et - s.ts);
                break;
            }
        }
        raids.push(json!({
            "map": s.data.get("map").and_then(|v| v.as_str()).unwrap_or("Unknown"),
            "side": s.data.get("side").and_then(|v| v.as_str()).unwrap_or("Unknown"),
            "start_utc": timeutil::iso(s.ts),
            "duration_s": dur,
            "outcome": Value::Null
        }));
    }
    raids.reverse();
    raids.truncate(15);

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
                radar.push(json!({
                    "item": f.item, "name": f.name, "count": f.count, "fir": true,
                    "quest": quest_name, "ahead": ahead, "craft": craft
                }));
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
    let mut unknown: Vec<String> = acc
        .keys()
        .filter(|qid| meta.quest(qid).is_none())
        .cloned()
        .collect();
    unknown.sort();
    unknown.truncate(20);

    let level = match (manual.level, level_log) {
        (Some(ml), Some(ll)) if ll > ml => (ll, "log"),
        (Some(ml), _) => (ml, "manual"),
        (None, Some(ll)) => (ll, "log"),
        _ => (0, "none"),
    };

    let mut snap = json!({
        "v": 1,
        "generated_utc": timeutil::iso(timeutil::now()),
        "mode": mode,
        "level": {"value": level.0, "source": level.1},
        "quests": quest_list,
        "raids": raids,
        "signals": signals,
        "radar": radar,
        "health": {
            "game_version": cursor.game_version,
            "parse_errors": cursor.parse_errors,
            "unknown_template_ids": unknown,
            "last_event_utc": if last_event_ts > 0 { json!(timeutil::iso(last_event_ts)) } else { Value::Null }
        }
    });

    // Enforce the 30 KB cap with staged trims.
    for stage in 0..4 {
        if serde_json::to_vec(&snap).map(|v| v.len()).unwrap_or(0) <= 30_000 {
            break;
        }
        match stage {
            0 => {
                if let Some(qs) = snap.get_mut("quests").and_then(|v| v.as_array_mut()) {
                    for q in qs.iter_mut() {
                        if let Some(o) = q.get_mut("objectives").and_then(|v| v.as_array_mut()) {
                            o.truncate(2);
                        }
                    }
                }
            }
            1 => {
                if let Some(r) = snap.get_mut("radar").and_then(|v| v.as_array_mut()) {
                    r.truncate(40);
                }
                if let Some(s) = snap.get_mut("signals").and_then(|v| v.as_array_mut()) {
                    s.truncate(6);
                }
            }
            2 => {
                if let Some(r) = snap.get_mut("raids").and_then(|v| v.as_array_mut()) {
                    r.truncate(10);
                }
                if let Some(qs) = snap.get_mut("quests").and_then(|v| v.as_array_mut()) {
                    for q in qs.iter_mut() {
                        q.as_object_mut().map(|o| o.remove("objectives"));
                    }
                }
            }
            _ => {
                if let Some(r) = snap.get_mut("radar").and_then(|v| v.as_array_mut()) {
                    r.truncate(15);
                }
            }
        }
    }
    snap
}

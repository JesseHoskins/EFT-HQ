//! Log parsing: turns new bytes from EFT log files into normalized events.
//!
//! Privacy contract: only allowlisted primitives ever leave this module —
//! 24-hex game IDs, closed enums, integers, UTC timestamps. Raw log lines,
//! raw JSON, IPs, profile/account IDs, chat text and filesystem paths are
//! never copied into events. backend_*.log is never opened at all.

use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

use crate::timeutil;

#[derive(Serialize, serde::Deserialize, Clone, Debug)]
pub struct Event {
    pub id: String,
    pub v: u32,
    pub ts: i64,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default)]
    pub data: Value,
}

pub fn is_24hex(s: &str) -> bool {
    s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_valid_short_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn session_key(session: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(session.as_bytes()));
    hex[..12].to_string()
}

fn event_id(session: &str, file: &str, offset: u64) -> String {
    let mut h = Sha256::new();
    h.update(session.as_bytes());
    h.update(b"|");
    h.update(file.as_bytes());
    h.update(b"|");
    h.update(offset.to_string().as_bytes());
    format!("{:x}", h.finalize())
}

fn make_event(session: &str, file: &str, offset: u64, ts: i64, kind: &str, data: Value) -> Event {
    Event {
        id: event_id(session, file, offset),
        v: 1,
        ts,
        kind: kind.to_string(),
        session: Some(session_key(session)),
        data,
    }
}

/// True when the line starts with a log timestamp "2026-12-27 11:15:10.696|".
pub fn is_header(line: &[u8]) -> bool {
    line.len() > 20
        && line[0].is_ascii_digit()
        && line[4] == b'-'
        && line[7] == b'-'
        && line[10] == b' '
        && timeutil::parse_log_ts(&String::from_utf8_lossy(&line[..19])).is_some()
}

fn header_parts(line: &[u8]) -> Option<(i64, String)> {
    let s = String::from_utf8_lossy(line);
    let mut it = s.splitn(6, '|');
    let ts = timeutil::parse_log_ts(it.next()?)?;
    let _build = it.next()?;
    let _level = it.next()?;
    let _channel = it.next()?;
    let m1 = it.next().unwrap_or("");
    let m2 = it.next().unwrap_or("");
    let msg = if m2.is_empty() { m1.to_string() } else { format!("{}|{}", m1, m2) };
    Some((ts, msg))
}

/// Split a byte chunk into (line_bytes_without_newline, byte_len_incl_newline).
fn lines_with_len(data: &[u8]) -> Vec<(&[u8], usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        match data[i..].iter().position(|&b| b == b'\n') {
            Some(p) => {
                let mut line = &data[i..i + p];
                if line.ends_with(b"\r") {
                    line = &line[..line.len() - 1];
                }
                out.push((line, p + 1));
                i += p + 1;
            }
            None => {
                out.push((&data[i..], data.len() - i));
                break;
            }
        }
    }
    out
}

/// String-aware brace balance over a JSON block; returns true once balanced.
fn brace_step(bytes: &[u8], depth: &mut i32, in_str: &mut bool, esc: &mut bool) {
    for &b in bytes {
        if *in_str {
            if *esc {
                *esc = false;
            } else if b == b'\\' {
                *esc = true;
            } else if b == b'"' {
                *in_str = false;
            }
        } else {
            match b {
                b'"' => *in_str = true,
                b'{' => *depth += 1,
                b'}' => *depth -= 1,
                _ => {}
            }
        }
    }
}

const FLEA_SOLD: &str = "5bdabfb886f7743e152e867e";
const FLEA_EXPIRED: &str = "5bdabfe486f7743e1665df6e";
const MAX_JSON_BLOCK_BYTES: usize = 512 * 1024;
const MAX_JSON_BLOCK_LINES: usize = 2000;

/// Recursively find the first "_tpl" value that is a 24-hex id (flea payloads).
fn find_tpl(v: &Value, depth: usize) -> Option<String> {
    if depth > 6 {
        return None;
    }
    match v {
        Value::Object(m) => {
            if let Some(Value::String(s)) = m.get("_tpl") {
                if is_24hex(s) {
                    return Some(s.clone());
                }
            }
            m.values().find_map(|x| find_tpl(x, depth + 1))
        }
        Value::Array(a) => a.iter().find_map(|x| find_tpl(x, depth + 1)),
        _ => None,
    }
}

pub struct PnOutcome {
    pub events: Vec<Event>,
    pub consumed: usize,
    pub parse_errors: u64,
    /// Measured tz correction (dt - naive header ts) if a quest message anchored it.
    pub tz_anchor: Option<i64>,
}

/// Parse push-notifications bytes. consumed advances only past complete records:
/// a trailing header + unbalanced JSON block is left for the next digest run.
pub fn parse_notifications(
    session: &str,
    file: &str,
    base_offset: u64,
    data: &[u8],
    tz_correction: i64,
) -> PnOutcome {
    let mut events = Vec::new();
    let mut parse_errors = 0u64;
    let mut tz_anchor = None;
    let lines = lines_with_len(data);
    let mut consumed = 0usize;
    let mut i = 0usize;
    while i < lines.len() {
        if i == lines.len() - 1 && !data.ends_with(b"\n") {
            break; // trailing partial line: leave for next run
        }
        let (line, len) = lines[i];
        if !is_header(line) {
            // Stray continuation line outside a record: skip it.
            consumed += len;
            i += 1;
            continue;
        }
        let (naive_ts, msg) = match header_parts(line) {
            Some(x) => x,
            None => {
                parse_errors += 1;
                consumed += len;
                i += 1;
                continue;
            }
        };
        let rec_start = consumed;
        let rec_offset = base_offset + rec_start as u64;
        // Optional multi-line JSON block on following lines.
        let mut block: Vec<u8> = Vec::new();
        let mut j = i + 1;
        let mut block_len = 0usize;
        let mut complete = true;
        let mut malformed = false;
        if j < lines.len()
            && lines[j].0.iter().any(|b| !b" \t\r".contains(b))
            && lines[j].0.trim_ascii_start().first() == Some(&b'{')
        {
            let (mut depth, mut in_str, mut esc) = (0i32, false, false);
            let mut k = j;
            let mut lines_in_block = 0usize;
            loop {
                let (bl, blen) = lines[k];
                brace_step(bl, &mut depth, &mut in_str, &mut esc);
                block.extend_from_slice(bl);
                block.push(b'\n');
                block_len += blen;
                lines_in_block += 1;
                k += 1;
                if depth < 0
                    || block_len > MAX_JSON_BLOCK_BYTES
                    || lines_in_block > MAX_JSON_BLOCK_LINES
                {
                    malformed = true;
                    j = k;
                    break;
                }
                if depth == 0 {
                    j = k;
                    break;
                }
                if k >= lines.len() {
                    complete = false;
                    break;
                }
            }
            if malformed {
                parse_errors += 1;
                consumed += len + block_len;
                i = j;
                continue;
            }
            if !complete {
                break; // leave the incomplete record for the next run
            }
        }
        if block_len == 0 && msg.contains("ChatMessageReceived") && i == lines.len() - 1 {
            break; // header flushed but its JSON block not yet: wait for next run
        }
        consumed += len + block_len;
        i = if block_len > 0 { j } else { i + 1 };

        if !msg.contains("ChatMessageReceived") {
            continue; // group/profile payloads: never inspected further
        }
        let obj: Value = match serde_json::from_slice(&block) {
            Ok(v) => v,
            Err(_) => {
                parse_errors += 1;
                continue;
            }
        };
        let m = match obj.get("message") {
            Some(m) => m.clone(),
            None => continue,
        };
        let mtype = m.get("type").and_then(|v| v.as_u64());
        let template = m.get("templateId").and_then(|v| v.as_str()).unwrap_or("");
        let dt = m.get("dt").and_then(|v| v.as_i64());
        let ts = dt.unwrap_or(naive_ts + tz_correction);
        let trader = m
            .get("uid")
            .and_then(|v| v.as_str())
            .filter(|s| is_24hex(s))
            .map(|s| s.to_string());

        // Flea events are identified by templateId regardless of message type.
        if template.starts_with(FLEA_SOLD) || template.starts_with(FLEA_EXPIRED) {
            let kind = if template.starts_with(FLEA_SOLD) { "flea.sold" } else { "flea.expired" };
            let item = find_tpl(&m, 0);
            if item.is_none() {
                parse_errors += 1;
            }
            let mut d = Map::new();
            if let Some(it) = item {
                d.insert("item".into(), json!(it));
            }
            events.push(make_event(session, file, rec_offset, ts, kind, Value::Object(d)));
            continue;
        }

        // Anchor tz only from non-chat event types (2, 8, 10, 11, 12).
        let anchor_tz = |anchor: &mut Option<i64>| {
            if let Some(dt) = dt {
                if anchor.is_none() {
                    *anchor = Some(dt - naive_ts);
                }
            }
        };

        match mtype {
            Some(10) | Some(11) | Some(12) => {
                let mut toks = template.split(' ');
                let qid = toks.next().unwrap_or("");
                if !is_24hex(qid) {
                    parse_errors += 1;
                    continue;
                }
                anchor_tz(&mut tz_anchor);
                let kind = match mtype {
                    Some(10) => "quest.started",
                    Some(11) => "quest.failed",
                    _ => "quest.finished",
                };
                let mut d = Map::new();
                d.insert("quest".into(), json!(qid));
                if let Some(t) = trader {
                    d.insert("trader".into(), json!(t));
                }
                events.push(make_event(session, file, rec_offset, ts, kind, Value::Object(d)));
            }
            Some(2) => {
                anchor_tz(&mut tz_anchor);
                let mut d = Map::new();
                if let Some(t) = trader {
                    d.insert("trader".into(), json!(t));
                }
                events.push(make_event(session, file, rec_offset, ts, "insurance.purchased", Value::Object(d)));
            }
            Some(8) => {
                anchor_tz(&mut tz_anchor);
                // Insurance return vs failure notice: failure texts/templates say so.
                let text = m.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let failed = template.to_lowercase().contains("fail") || text.to_lowercase().contains("fail");
                let mut d = Map::new();
                if let Some(t) = trader {
                    d.insert("trader".into(), json!(t));
                }
                events.push(make_event(
                    session,
                    file,
                    rec_offset,
                    ts,
                    if failed { "insurance.failed" } else { "insurance.returned" },
                    Value::Object(d),
                ));
            }
            // 1 = player chat (never emitted), 13 = Twitch drops, others: ignored.
            _ => {}
        }
    }
    PnOutcome { events, consumed, parse_errors, tz_anchor }
}

pub fn map_from_bundle(b: &str) -> Option<&'static str> {
    Some(match b.to_lowercase().as_str() {
        "customs_preset" | "bigmap" => "Customs",
        "shopping_mall" | "interchange" => "Interchange",
        "city_preset" | "tarkovstreets" => "Streets",
        "factory_day_preset" | "factory4_day" => "Factory (Day)",
        "factory_night_preset" | "factory4_night" => "Factory (Night)",
        "laboratory_preset" | "laboratory" => "Labs",
        "labyrinth_preset" | "labyrinth" => "Labyrinth",
        "lighthouse_preset" | "lighthouse" => "Lighthouse",
        "rezerv_base_preset" | "rezervbase" => "Reserve",
        "sandbox_preset" | "sandbox_high_preset" | "sandbox" | "sandbox_high" => "Ground Zero",
        "shoreline_preset" | "shoreline" => "Shoreline",
        "woods_preset" | "woods" => "Woods",
        _ => return None,
    })
}

fn normalize_location(raw: &str) -> String {
    let t = raw.trim().trim_matches('\'');
    if let Some(m) = map_from_bundle(t) {
        return m.to_string();
    }
    match t.to_ascii_lowercase().as_str() {
        "customs" => "Customs",
        "interchange" => "Interchange",
        "streets" | "streets of tarkov" => "Streets",
        "factory" | "factory (day)" => "Factory (Day)",
        "factory (night)" => "Factory (Night)",
        "labs" | "the lab" => "Labs",
        "labyrinth" => "Labyrinth",
        "lighthouse" => "Lighthouse",
        "reserve" => "Reserve",
        "ground zero" => "Ground Zero",
        "shoreline" => "Shoreline",
        "woods" => "Woods",
        "terminal" => "Terminal",
        _ => "Unknown",
    }
    .to_string()
}

fn normalize_session_mode(raw: &str) -> Option<&'static str> {
    match raw.to_ascii_lowercase().as_str() {
        "pvp" => Some("Pvp"),
        "pvpseason" => Some("PvpSeason"),
        "pve" => Some("Pve"),
        "pveseason" => Some("PveSeason"),
        "arena" => Some("Arena"),
        "regular" => Some("Regular"),
        _ => None,
    }
}

fn field_after<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let i = s.find(key)? + key.len();
    let rest = &s[i..];
    let end = rest.find(|c| c == ',' || c == '\'').unwrap_or(rest.len());
    Some(rest[..end].trim())
}

#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct PendingRaid {
    pub short_id: Option<String>,
    pub map: Option<String>,
    pub scene_map: Option<String>,
    pub starting_ts: Option<i64>,
}

pub struct LineOutcome {
    pub events: Vec<Event>,
    pub consumed: usize,
    pub parse_errors: u64,
}

/// Parse application_*.log lines (raid lifecycle + session mode).
pub fn parse_application(
    session: &str,
    file: &str,
    base_offset: u64,
    data: &[u8],
    tz_correction: i64,
    pending: &mut PendingRaid,
    seen_short_ids: &mut HashSet<String>,
) -> LineOutcome {
    let mut events = Vec::new();
    let mut parse_errors = 0u64;
    let lines = lines_with_len(data);
    let mut consumed = 0usize;
    for (idx, (line, len)) in lines.iter().enumerate() {
        if idx == lines.len() - 1 && !data.ends_with(b"\n") {
            break; // trailing partial line: leave for next run
        }
        consumed += len;
        if !is_header(line) {
            continue;
        }
        let (naive_ts, msg) = match header_parts(line) {
            Some(x) => x,
            None => {
                parse_errors += 1;
                continue;
            }
        };
        let ts = naive_ts + tz_correction;
        let off = base_offset + (consumed - len) as u64;
        if let Some(pos) = msg.find("Session mode:") {
            let raw_mode: String = msg[pos + 13..]
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            if let Some(mode) = normalize_session_mode(&raw_mode) {
                events.push(make_event(session, file, off, ts, "session.mode", json!({ "mode": mode })));
            } else {
                parse_errors += 1;
            }
        } else if msg.contains("scene preset path:maps/") {
            if let Some(b) = field_after(&msg, "scene preset path:maps/") {
                let bundle = b.split('.').next().unwrap_or(b);
                if let Some(m) = map_from_bundle(bundle) {
                    pending.scene_map = Some(m.to_string());
                } else {
                    parse_errors += 1;
                }
            } else {
                parse_errors += 1;
            }
        } else if msg.contains("TRACE-NetworkGameCreate profileStatus:") {
            let map = field_after(&msg, "Location:").map(normalize_location);
            let raw_short_id = field_after(&msg, "shortId:");
            let short_id = match raw_short_id {
                Some(s) if is_valid_short_id(s) => Some(s.to_string()),
                Some(_) => {
                    parse_errors += 1;
                    None
                }
                None => None,
            };
            if let Some(sid) = &short_id {
                if !seen_short_ids.insert(sid.clone()) {
                    events.push(make_event(
                        session,
                        file,
                        off,
                        ts,
                        "raid.reconnected",
                        json!({ "short_id": sid }),
                    ));
                    continue;
                }
            }
            pending.short_id = short_id;
            pending.map = map.or_else(|| pending.scene_map.clone());
            pending.starting_ts = None;
        } else if msg.contains("GameStarting:") {
            pending.starting_ts = Some(ts);
        } else if msg.contains("GameStarted:") {
            let side = match pending.starting_ts {
                Some(t0) if ts - t0 > 3 => "PMC",
                Some(_) => "Scav",
                None => "Unknown",
            };
            let mut d = Map::new();
            if let Some(sid) = &pending.short_id {
                d.insert("short_id".into(), json!(sid));
            }
            d.insert(
                "map".into(),
                json!(pending.map.clone().or_else(|| pending.scene_map.clone()).unwrap_or_else(|| "Unknown".into())),
            );
            d.insert("side".into(), json!(side));
            d.insert("inferred".into(), json!(true));
            events.push(make_event(session, file, off, ts, "raid.started", Value::Object(d)));
            pending.starting_ts = None;
            pending.map = None;
            pending.short_id = None;
        }
    }
    LineOutcome { events, consumed, parse_errors }
}

/// Parse network-connection_*.log lines: connect/disconnect raid boundaries.
/// (No sample of this file was available in the Dec 27 uploads; the matcher is
/// deliberately tolerant — any proper header line mentioning disconnect/connect.
/// Header lines that match neither are counted in parse_errors.)
pub fn parse_network(
    session: &str,
    file: &str,
    base_offset: u64,
    data: &[u8],
    tz_correction: i64,
) -> LineOutcome {
    let mut events = Vec::new();
    let mut parse_errors = 0u64;
    let lines = lines_with_len(data);
    let mut consumed = 0usize;
    for (idx, (line, len)) in lines.iter().enumerate() {
        if idx == lines.len() - 1 && !data.ends_with(b"\n") {
            break;
        }
        consumed += len;
        if !is_header(line) {
            continue;
        }
        let (naive_ts, msg) = match header_parts(line) {
            Some(x) => x,
            None => {
                parse_errors += 1;
                continue;
            }
        };
        if msg.trim().is_empty() {
            parse_errors += 1;
            continue;
        }
        let off = base_offset + (consumed - len) as u64;
        let low = msg.to_lowercase();
        let kind = if low.contains("disconnect") {
            "net.disconnect"
        } else if low.contains("connect") {
            "net.connect"
        } else {
            parse_errors += 1;
            continue;
        };
        events.push(make_event(session, file, off, naive_ts + tz_correction, kind, json!({})));
    }
    LineOutcome { events, consumed, parse_errors }
}

pub struct OutputOutcome {
    pub events: Vec<Event>,
    pub consumed: usize,
    pub parse_errors: u64,
}

/// Parse output_*.log with substring pre-filters ONLY. Lines are never copied
/// into events — only the two sanctioned signals are extracted.
pub fn parse_output(
    session: &str,
    file: &str,
    base_offset: u64,
    data: &[u8],
    tz_correction: i64,
    level_max: &mut i64,
    last_ts: &mut Option<i64>,
) -> OutputOutcome {
    let mut events = Vec::new();
    let mut parse_errors = 0u64;
    let lines = lines_with_len(data);
    let mut consumed = 0usize;
    for (idx, (line, len)) in lines.iter().enumerate() {
        if idx == lines.len() - 1 && !data.ends_with(b"\n") {
            break;
        }
        consumed += len;
        let off = base_offset + (consumed - len) as u64;
        if is_header(line) {
            if let Some((naive_ts, _)) = header_parts(line) {
                *last_ts = Some(naive_ts + tz_correction);
            } else {
                parse_errors += 1;
            }
        }
        if line.windows(25).any(|w| w == b"payloadType=userMatchOver") {
            if let Some(ts) = *last_ts {
                events.push(make_event(session, file, off, ts, "raid.match_over", json!({})));
            }
            continue;
        }
        if line.windows(8).any(|w| w == b"\"Level\":") {
            let s = String::from_utf8_lossy(line);
            if let Some(pos) = s.find("\"Level\":") {
                let rest = &s[pos + 8..];
                let num: String = rest
                    .chars()
                    .skip_while(|c| *c == ' ' || *c == ':')
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(n) = num.parse::<i64>() {
                    if n > *level_max && n <= 100 {
                        if let Some(ts) = *last_ts {
                            *level_max = n;
                            events.push(make_event(
                                session,
                                file,
                                off,
                                ts,
                                "level.observed",
                                json!({ "level": n }),
                            ));
                        }
                    }
                } else {
                    parse_errors += 1;
                }
            }
        }
    }
    OutputOutcome { events, consumed, parse_errors }
}

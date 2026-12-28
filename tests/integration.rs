use eft_hq::state::{run_digest, Config};
use serde_json::Value;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("eft-hq-test-{}-{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for e in fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let to = dst.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &to);
        } else {
            fs::copy(e.path(), &to).unwrap();
        }
    }
}

fn fixture_logs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture")
}

fn seed_data(dst: &Path) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    for f in ["manual.json", "season_overrides.json"] {
        fs::copy(src.join(f), dst.join(f)).unwrap();
    }
    // Meta comes from a small committed fixture (the 26 dataset quests the
    // Dec 27 session references) — the full data/tarkov-meta.json is a
    // generated cache and is not in the repo.
    let meta = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture-meta/tarkov-meta.json");
    fs::copy(meta, dst.join("tarkov-meta.json")).unwrap();
}

fn cfg(logs: &Path, data: &Path) -> Config {
    Config {
        logs_dir: Some(logs.to_path_buf()),
        data_dir: data.to_path_buf(),
        port: 47812,
        utc_offset_minutes: Some(-300), // EST, matches the Dec 27 fixture session
    }
}

fn events(data: &Path) -> Vec<Value> {
    fs::read_to_string(data.join("events.ndjson"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn count_kind(evs: &[Value], kind: &str) -> usize {
    evs.iter().filter(|e| e["type"] == kind).count()
}

#[test]
fn fixture_digest_extracts_known_events() {
    let root = tmpdir("fixture");
    let logs = root.join("logs");
    let data = root.join("data");
    copy_dir(&fixture_logs(), &logs);
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);

    let report = run_digest(&cfg(&logs, &data)).unwrap();
    assert_eq!(report.parse_errors, 0);
    let evs = events(&data);
    // The Dec 27 session contained exactly 25 quest-started + 12 quest-finished
    // trader messages (verified by hand against the raw log).
    assert_eq!(count_kind(&evs, "quest.started"), 25);
    assert_eq!(count_kind(&evs, "quest.finished"), 12);
    assert_eq!(count_kind(&evs, "raid.started"), 3);
    assert_eq!(count_kind(&evs, "raid.match_over"), 3);
    assert_eq!(count_kind(&evs, "session.mode"), 1);
    assert!(count_kind(&evs, "level.observed") >= 1);
    // The extra-token templateId ("... successMessageText <hex> 0") still parses.
    assert!(evs.iter().any(|e| e["type"] == "quest.finished"
        && e["data"]["quest"] == "616052ea3054fc0e2c24ce6e"));

    let snap_raw = fs::read(data.join("snapshot.json")).unwrap();
    assert!(snap_raw.len() < 30_000, "snapshot {} bytes >= 30 KB cap", snap_raw.len());
    let snap: Value = serde_json::from_slice(&snap_raw).unwrap();
    assert_eq!(snap["mode"], "PvpSeason");
    assert_eq!(snap["level"]["value"], 16); // manual seed beats log-observed 13
    let raids = snap["raids"].as_array().unwrap();
    assert_eq!(raids.len(), 3);
    assert!(raids.iter().all(|r| r["duration_s"].is_number()));
    let maps: Vec<&str> = raids.iter().map(|r| r["map"].as_str().unwrap()).collect();
    assert!(maps.contains(&"Customs") && maps.contains(&"Interchange"));
    // Dataset-lag signal: the seasonal UNTAR ids are reported unknown.
    let unknown = snap["health"]["unknown_template_ids"].as_array().unwrap();
    assert_eq!(unknown.len(), 8);
}

#[test]
fn digest_is_idempotent() {
    let root = tmpdir("idem");
    let logs = root.join("logs");
    let data = root.join("data");
    copy_dir(&fixture_logs(), &logs);
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);

    let r1 = run_digest(&cfg(&logs, &data)).unwrap();
    assert!(r1.new_events > 0);
    let before = fs::read(data.join("events.ndjson")).unwrap();
    let r2 = run_digest(&cfg(&logs, &data)).unwrap();
    assert_eq!(r2.new_events, 0, "second digest must produce zero new events");
    assert_eq!(fs::read(data.join("events.ndjson")).unwrap(), before);
}

#[test]
fn privacy_negative_tests() {
    let root = tmpdir("privacy");
    let logs = root.join("logs");
    let data = root.join("data");
    let session = logs.join("log_2099.01.01_00-00-00_9.9.9.9");
    fs::create_dir_all(&session).unwrap();
    fs::create_dir_all(&data).unwrap();

    // Player chat (type 1) carrying secrets: must be skipped wholesale.
    let pn = r#"2099-01-01 10:00:00.000|9.9.9.9|Info|push-notifications|Got notification | ChatMessageReceived
{
  "type": "new_message",
  "eventId": "aaaaaaaaaaaaaaaaaaaaaaaa",
  "message": {
    "_id": "bbbbbbbbbbbbbbbbbbbbbbbb",
    "uid": "cccccccccccccccccccccccc",
    "type": 1,
    "dt": 4102444800,
    "text": "MYSECRETTOKEN123 meet at C:\\Users\\Jesse\\stash",
    "templateId": ""
  }
}
2099-01-01 10:01:00.000|9.9.9.9|Info|push-notifications|Got notification | ChatMessageReceived
{
  "type": "new_message",
  "eventId": "dddddddddddddddddddddddd",
  "message": {
    "_id": "eeeeeeeeeeeeeeeeeeeeeeee",
    "uid": "5935c25fb3acc3127c3d8cd9",
    "type": 10,
    "dt": 4102444860,
    "text": "quest started",
    "templateId": "111111111111111111111111 description"
  }
}
"#;
    fs::write(session.join("push-notifications_000.log"), pn).unwrap();

    let app = "2099-01-01 10:02:00.000|9.9.9.9|Info|application|Session mode: PvpSeason\n\
               2099-01-01 10:03:00.000|9.9.9.9|Debug|application|TRACE-NetworkGameCreate profileStatus: 'Profileid: aaaaaaaaaaaaaaaaaaaaaaaa, Status: Busy, RaidMode: Online, Ip: 203.0.113.99, Port: 17004, Location: bigmap, Sid: srv_MySecretToken123, GameMode: deathmatch, shortId: TEST1'\n\
               2099-01-01 10:04:00.000|9.9.9.9|Info|application|GameStarted:1.0 real:2.0\n";
    fs::write(session.join("application_000.log"), app).unwrap();

    // backend log: must never be read at all.
    let backend = "2099-01-01 10:00:00.000|9.9.9.9|Info|backend|wss://lobby.example.com/?token=MYSECRETTOKEN123\n";
    fs::write(session.join("backend_000.log"), backend).unwrap();

    let out = "2099-01-01 10:05:00.000|9.9.9.9|Info|output|some noise MYSECRETTOKEN123 C:\\Users\\Jesse\\x\n\
               2099-01-01 10:30:00.000|9.9.9.9|Info|output|backend|WebSocketSharp - binary message received: type=Notification, trackingId=ffffffffffffffffffffffff, payloadType=userMatchOver, payloadLength=10\n";
    fs::write(session.join("output_000.log"), out).unwrap();

    run_digest(&cfg(&logs, &data)).unwrap();
    let evs_raw = fs::read_to_string(data.join("events.ndjson")).unwrap();
    let snap_raw = fs::read_to_string(data.join("snapshot.json")).unwrap();
    for artifact in [&evs_raw, &snap_raw] {
        for secret in ["MYSECRETTOKEN123", "MySecretToken123", "203.0.113.99", "C:\\\\Users", "Jesse", "lobby.example.com"] {
            assert!(!artifact.contains(secret), "secret {:?} leaked into an artifact", secret);
        }
    }
    // ...while the legitimate signals still parsed.
    let evs = events(&data);
    assert_eq!(count_kind(&evs, "quest.started"), 1);
    assert!(evs.iter().any(|e| e["type"] == "raid.started" && e["data"]["map"] == "Customs"));
    assert_eq!(count_kind(&evs, "raid.match_over"), 1);
}

// ---------- server end-to-end ----------

fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let body = body.unwrap_or("");
    let req = format!(
        "{} {} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        method, path, body.len(), body
    );
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = String::new();
    s.read_to_string(&mut raw).unwrap();
    let status: u16 = raw.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body_out = raw.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body_out)
}

struct KillOnDrop(Child);
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn server_api_end_to_end() {
    let root = tmpdir("server");
    let logs = root.join("logs");
    let data = root.join("data");
    copy_dir(&fixture_logs(), &logs);
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);
    let port = 47991u16;
    let child = Command::new(env!("CARGO_BIN_EXE_eft-hq"))
        .args([
            "serve",
            "--port",
            &port.to_string(),
            "--logs-dir",
            logs.to_str().unwrap(),
            "--data-dir",
            data.to_str().unwrap(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _guard = KillOnDrop(child);

    // Wait for the server to accept requests.
    let deadline = Instant::now() + Duration::from_secs(15);
    let (status, body) = loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/snapshot", None)) {
            Ok(r) => break r,
            Err(_) => {
                assert!(Instant::now() < deadline, "server did not come up");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    };
    assert_eq!(status, 200);
    let snap: Value = serde_json::from_str(&body).unwrap();
    assert!(snap["quests"].is_array());

    // UI is served.
    let (status, html) = http(port, "GET", "/", None);
    assert_eq!(status, 200);
    assert!(html.contains("EFT"));

    // PATCH a manual % via stepper semantics: 66 + 4 = 70.
    let (status, body) = http(port, "PATCH", "/api/manual", Some(r#"{"key":"small-things-big-help","delta":4}"#));
    assert_eq!(status, 200);
    let snap: Value = serde_json::from_str(&body).unwrap();
    // The slug key resolves to the dataset quest id in the snapshot; find by name.
    let q = snap["quests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["name"] == "Small Things, Big Help")
        .unwrap();
    assert_eq!(q["pct"], 70);

    // Refresh runs a digest and returns a snapshot.
    let (status, _) = http(port, "POST", "/api/refresh", None);
    assert_eq!(status, 200);
}

// ---------- REVIEW.md regression tests ----------

#[test]
fn high1_invalid_short_id_dropped_but_raid_kept() {
    assert!(eft_hq::parser::is_valid_short_id("5C6YY7"));
    assert!(eft_hq::parser::is_valid_short_id("A1-b2-C3"));
    assert!(!eft_hq::parser::is_valid_short_id(""));
    assert!(!eft_hq::parser::is_valid_short_id("12345678901234567")); // 17 chars
    assert!(!eft_hq::parser::is_valid_short_id("evil/path"));

    let root = tmpdir("high1");
    let logs = root.join("logs");
    let data = root.join("data");
    let session = logs.join("log_2099.01.02_00-00-00_1.4.0.0.1");
    fs::create_dir_all(&session).unwrap();
    fs::create_dir_all(&data).unwrap();

    let app = "2099-01-02 10:00:00.000|1.4.0.0.1|Debug|application|TRACE-NetworkGameCreate profileStatus: 'Location: bigmap, shortId: MYSECRETTOKEN12345'\n\
               2099-01-02 10:01:00.000|1.4.0.0.1|Info|application|GameStarted:1.0 real:2.0\n\
               2099-01-02 10:10:00.000|1.4.0.0.1|Debug|application|TRACE-NetworkGameCreate profileStatus: 'Location: SecretMapValue, shortId: evil/path'\n\
               2099-01-02 10:11:00.000|1.4.0.0.1|Info|application|GameStarted:1.0 real:2.0\n\
               2099-01-02 10:12:00.000|1.4.0.0.1|Info|application|Session mode: NotARealMode123\n";
    fs::write(session.join("application_000.log"), app).unwrap();

    let report = run_digest(&cfg(&logs, &data)).unwrap();
    assert!(report.parse_errors >= 3);
    let evs = events(&data);
    let starts: Vec<&Value> = evs.iter().filter(|e| e["type"] == "raid.started").collect();
    assert_eq!(starts.len(), 2);
    assert!(starts.iter().all(|e| e["data"]["short_id"].is_null()));
    assert_eq!(starts[1]["data"]["map"], "Unknown");
    assert_eq!(count_kind(&evs, "session.mode"), 0);

    for f in ["events.ndjson", "snapshot.json", "cursor.json"] {
        let raw = fs::read_to_string(data.join(f)).unwrap();
        for secret in ["MYSECRETTOKEN12345", "evil/path", "SecretMapValue", "NotARealMode123"] {
            assert!(!raw.contains(secret), "{} leaked into {}", secret, f);
        }
    }
}

#[test]
fn high2_backend_notifications_never_opened() {
    let root = tmpdir("high2");
    let logs = root.join("logs");
    let data = root.join("data");
    let session = logs.join("log_2099.01.03_00-00-00_1.4.0.0.1");
    fs::create_dir_all(&session).unwrap();
    fs::create_dir_all(&data).unwrap();

    let bad = "2099-01-03 10:00:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived\n\
               {\"message\":{\"uid\":\"5935c25fb3acc3127c3d8cd9\",\"type\":10,\"dt\":4102444860,\"templateId\":\"aaaaaaaaaaaaaaaaaaaaaaaa desc MYSECRET_BACKEND\"}}\n";
    fs::write(session.join("backend-notifications_000.log"), bad).unwrap();
    fs::write(session.join("BACKEND_notifications_000.log"), bad).unwrap();

    let good = "2099-01-03 10:01:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived\n\
                {\"message\":{\"uid\":\"5935c25fb3acc3127c3d8cd9\",\"type\":10,\"dt\":4102444920,\"templateId\":\"bbbbbbbbbbbbbbbbbbbbbbbb desc\"}}\n";
    fs::write(session.join("PUSH-NOTIFICATIONS_000.log"), good).unwrap();

    run_digest(&cfg(&logs, &data)).unwrap();
    let raw = fs::read_to_string(data.join("events.ndjson")).unwrap();
    assert!(!raw.contains("aaaaaaaaaaaaaaaaaaaaaaaa"));
    assert!(!raw.contains("MYSECRET_BACKEND"));
    assert!(raw.contains("bbbbbbbbbbbbbbbbbbbbbbbb"));
}

#[test]
fn high3_malformed_json_block_does_not_stall_notifications() {
    let valid_rec = "2099-01-04 10:05:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived\n\
                     {\"message\":{\"uid\":\"5935c25fb3acc3127c3d8cd9\",\"type\":10,\"dt\":4102445100,\"templateId\":\"222222222222222222222222 desc\"}}\n";

    // Negative brace depth must count a parse error and continue to next record.
    let neg = format!(
        "2099-01-04 10:00:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived\n{{}}}}\n{}",
        valid_rec
    );
    let out = eft_hq::parser::parse_notifications("s", "pn", 0, neg.as_bytes(), 0);
    assert!(out.parse_errors >= 1);
    assert_eq!(out.consumed, neg.len());
    assert_eq!(out.events.len(), 1);
    assert_eq!(out.events[0].data["quest"], "222222222222222222222222");

    // Over-long unclosed JSON block (>2000 lines) must bail, count error, and continue.
    let mut big = String::from(
        "2099-01-04 10:00:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived\n{\n",
    );
    for _ in 0..2005 {
        big.push_str("  \"x\": 1,\n");
    }
    big.push_str(valid_rec);
    let out = eft_hq::parser::parse_notifications("s", "pn", 0, big.as_bytes(), 0);
    assert!(out.parse_errors >= 1);
    assert_eq!(out.consumed, big.len());
    assert_eq!(out.events.len(), 1);

    // Normal incomplete block at EOF must still wait (consumed == 0).
    let partial = "2099-01-04 10:00:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived\n{\n  \"a\": 1\n";
    let out = eft_hq::parser::parse_notifications("s", "pn", 0, partial.as_bytes(), 0);
    assert_eq!(out.parse_errors, 0);
    assert_eq!(out.consumed, 0);
}

#[test]
fn high4_read_prefix_error_preserves_cursor() {
    let root = tmpdir("high4");
    assert!(eft_hq::state::read_prefix(&root.join("does-not-exist.log"), 256).is_err());

    let logs = root.join("logs");
    let data = root.join("data");
    let session_name = "log_2099.01.05_00-00-00_1.4.0.0.1";
    let session = logs.join(session_name);
    fs::create_dir_all(&session).unwrap();
    fs::create_dir_all(&data).unwrap();
    let app_path = session.join("application_000.log");
    fs::write(
        &app_path,
        "2099-01-05 10:00:00.000|1.4.0.0.1|Info|application|Session mode: PvpSeason\n",
    )
    .unwrap();

    run_digest(&cfg(&logs, &data)).unwrap();
    let key = format!("{}/application_000.log", session_name);
    let c1 = eft_hq::state::load_cursor(&data);
    let off1 = c1.files[&key].offset;
    let hash1 = c1.files[&key].header_hash.clone();
    assert!(off1 > 0);
    assert!(!hash1.is_empty());

    // Replace the file with a directory to force an I/O read/open error cross-platform.
    fs::remove_file(&app_path).unwrap();
    fs::create_dir(&app_path).unwrap();

    let r2 = run_digest(&cfg(&logs, &data)).unwrap();
    assert!(!r2.warnings.is_empty());
    let c2 = eft_hq::state::load_cursor(&data);
    assert_eq!(c2.files[&key].offset, off1);
    assert_eq!(c2.files[&key].header_hash, hash1);
}

#[test]
fn high5_network_parser_counts_unrecognized_headers() {
    let raw = "2099-01-06 10:00:00.000|1.4.0.0.1|Info|network-connection|Connected to server\n\
               2099-01-06 10:01:00.000|1.4.0.0.1|Info|network-connection|Heartbeat ok\n\
               2099-01-06 10:02:00.000|Info|network-connection|Connected to server\n\
               2099-01-06 10:15:00.000|1.4.0.0.1|Info|network-connection|Disconnected from server\n";
    let out = eft_hq::parser::parse_network("s", "net", 0, raw.as_bytes(), 0);
    assert_eq!(out.events.len(), 2);
    assert_eq!(out.events[0].kind, "net.connect");
    assert_eq!(out.events[1].kind, "net.disconnect");
    assert_eq!(out.parse_errors, 2);
}

#[test]
fn high6_raid_pairing_per_session_fallback_bound_reconnect() {
    use eft_hq::meta::Meta;
    use eft_hq::parser::Event;
    use eft_hq::state::{build_snapshot, Cursor, Manual};
    use serde_json::json;

    let ev = |id: &str, sess: &str, ts: i64, kind: &str, data: Value| Event {
        id: id.into(),
        v: 1,
        ts,
        kind: kind.into(),
        session: Some(sess.into()),
        data,
    };
    let events = vec![
        // Session A: normal match_over (must not disable disconnect fallback in Session B)
        ev("a1", "A", 1000, "raid.started", json!({"map": "Customs", "side": "PMC"})),
        ev("a2", "A", 1600, "raid.match_over", json!({})),
        // Session B: net.disconnect fallback works per raid
        ev("b1", "B", 2000, "raid.started", json!({"map": "Woods", "side": "PMC"})),
        ev("b2", "B", 2500, "net.disconnect", json!({})),
        // Session C: >3h end does not pair
        ev("c1", "C", 3000, "raid.started", json!({"map": "Shoreline", "side": "PMC"})),
        ev("c2", "C", 3000 + 4 * 3600, "raid.match_over", json!({})),
        // Session D: reconnect continues same raid, skips mid-raid disconnect
        ev("d1", "D", 4000, "raid.started", json!({"map": "Reserve", "side": "PMC", "short_id": "R1"})),
        ev("d2", "D", 4200, "net.disconnect", json!({})),
        ev("d3", "D", 4300, "raid.reconnected", json!({"short_id": "R1"})),
        ev("d4", "D", 4900, "net.disconnect", json!({})),
        // Session E: missed end on raid 1 does not steal raid 2's end
        ev("e1", "E", 5000, "raid.started", json!({"map": "Interchange", "side": "PMC"})),
        ev("e2", "E", 5500, "raid.started", json!({"map": "Labs", "side": "PMC"})),
        ev("e3", "E", 6000, "raid.match_over", json!({})),
    ];

    let snap = build_snapshot(&events, &Manual::default(), &Meta::default(), &Cursor::default());
    let raids = snap["raids"].as_array().unwrap();
    let dur_for = |map: &str| {
        raids
            .iter()
            .find(|r| r["map"] == map)
            .unwrap()["duration_s"]
            .clone()
    };
    assert_eq!(raids.len(), 6);
    assert_eq!(dur_for("Customs"), json!(600));
    assert_eq!(dur_for("Woods"), json!(500));
    assert_eq!(dur_for("Shoreline"), Value::Null);
    assert_eq!(dur_for("Reserve"), json!(900));
    assert_eq!(dur_for("Interchange"), Value::Null);
    assert_eq!(dur_for("Labs"), json!(500));
}

#[test]
fn medium_config_quarantine_and_incremental_output_ts() {
    let root = tmpdir("medium");
    // Invalid --config JSON (unescaped Windows backslashes) must exit non-zero.
    let bad_cfg = root.join("bad.json");
    fs::write(&bad_cfg, r#"{"logs_dir": "C:\Battlestate\Logs"}"#).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_eft-hq"))
        .args(["digest", "--config", bad_cfg.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("config error"));

    // Unreadable/missing logs_dir must return Err.
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    assert!(run_digest(&cfg(&root.join("missing-logs"), &data)).is_err());

    // Corrupt cursor.json is quarantined to cursor.json.corrupt-*.
    let logs = root.join("logs");
    let session = logs.join("log_2099.01.07_00-00-00_1.4.0.0.1");
    fs::create_dir_all(&session).unwrap();
    fs::write(data.join("cursor.json"), "{not valid json").unwrap();
    let output_log = session.join("output_000.log");
    fs::write(
        &output_log,
        "2099-01-07 10:00:00.000|1.4.0.0.1|Info|output|push-notifications|Got notification\n",
    )
    .unwrap();
    let r1 = run_digest(&cfg(&logs, &data)).unwrap();
    assert!(r1.warnings.iter().any(|w| w.contains("cursor.json")));
    assert!(fs::read_dir(&data)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("cursor.json.corrupt-")));

    // Incremental output fragment without header still uses persisted last_ts.
    let mut f = fs::OpenOptions::new().append(true).open(&output_log).unwrap();
    f.write_all(b"    \"Level\": 15,\npayloadType=userMatchOver\n").unwrap();
    drop(f);
    let r2 = run_digest(&cfg(&logs, &data)).unwrap();
    assert_eq!(r2.new_events, 2);
    let evs = events(&data);
    assert!(evs.iter().any(|e| e["type"] == "level.observed" && e["data"]["level"] == 15));
    assert!(evs.iter().any(|e| e["type"] == "raid.match_over"));
}

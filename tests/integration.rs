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
    fs::copy(src.join("season_overrides.json"), dst.join("season_overrides.json")).unwrap();
    // Fixture manual seed lives under tests/fixture-meta/ so the packaged data/manual.json stays empty.
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture-meta");
    fs::copy(fixture_dir.join("manual.json"), dst.join("manual.json")).unwrap();
    // Meta comes from a small committed fixture (the 26 dataset quests the
    // Dec 27 session references) — the full data/tarkov-meta.json is a
    // generated cache and is not in the repo.
    fs::copy(fixture_dir.join("tarkov-meta.json"), dst.join("tarkov-meta.json")).unwrap();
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
    assert!(report.parse_errors_by_kind.is_empty());
    let evs = events(&data);
    // The Dec 27 session contained exactly 25 quest-started + 12 quest-finished
    // trader messages (verified by hand against the raw log).
    assert_eq!(count_kind(&evs, "quest.started"), 25);
    assert_eq!(count_kind(&evs, "quest.finished"), 12);
    assert_eq!(count_kind(&evs, "raid.started"), 3);
    assert_eq!(count_kind(&evs, "raid.match_over"), 3);
    assert_eq!(count_kind(&evs, "net.connect"), 3);
    assert_eq!(count_kind(&evs, "net.disconnect"), 3);
    assert_eq!(count_kind(&evs, "session.mode"), 1);
    assert!(count_kind(&evs, "level.observed") >= 1);
    // The extra-token templateId ("... successMessageText <hex> 0") still parses.
    assert!(evs.iter().any(|e| e["type"] == "quest.finished"
        && e["data"]["quest"] == "616052ea3054fc0e2c24ce6e"));

    let snap_raw = fs::read(data.join("snapshot.json")).unwrap();
    assert!(snap_raw.len() < 512_000, "snapshot {} bytes >= 512 KB cap", snap_raw.len());
    let snap: Value = serde_json::from_slice(&snap_raw).unwrap();
    assert_eq!(snap["mode"], "PvpSeason");
    assert_eq!(snap["level"]["value"], 16); // manual seed beats log-observed 13
    assert!(snap["health"]["parse_errors_by_kind"].is_object());
    let raids = snap["raids"].as_array().unwrap();
    assert_eq!(raids.len(), 3);
    assert!(raids.iter().all(|r| r["duration_s"].is_number()));
    let maps: Vec<&str> = raids.iter().map(|r| r["map"].as_str().unwrap()).collect();
    assert!(maps.contains(&"Customs") && maps.contains(&"Interchange"));
    // Dataset-lag signal: all 3 Dec 27 Winter Drops seasonal ids are now mapped in 4d839d4 (daily template excluded).
    let unknown = snap["health"]["unknown_template_ids"].as_array().unwrap();
    assert_eq!(unknown.len(), 0);
    assert!(!unknown.iter().any(|v| v == "616052ea3054fc0e2c24ce6e"));
    // Unidentified quests (when present) carry short_id and started_utc (from first quest.started).
    let unid_quests: Vec<&Value> = snap["quests"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|q| q["unidentified"] == true)
        .collect();
    assert_eq!(unid_quests.len(), 0);
    for uq in &unid_quests {
        assert_eq!(uq["short_id"].as_str().unwrap().len(), 6);
        assert!(uq["started_utc"].as_str().is_some());
    }
    // Daily template event is surfaced under `dailies`, NOT `quests`.
    assert!(!snap["quests"].as_array().unwrap().iter().any(|q| q["id"] == "616052ea3054fc0e2c24ce6e"));
    let dailies = snap["dailies"].as_array().unwrap();
    assert_eq!(dailies.len(), 1);
    assert_eq!(dailies[0]["trader"], "Jaeger");
    assert_eq!(dailies[0]["status"], "completed");
    assert!(!dailies[0]["rewards"].as_array().unwrap().is_empty());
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
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let sep = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&raw[..sep]);
    let status: u16 = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let body_bytes = &raw[sep + 4..];
    let decoded = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        let mut out = Vec::new();
        let mut cur = body_bytes;
        while let Some(pos) = cur.windows(2).position(|w| w == b"\r\n") {
            let len_str = std::str::from_utf8(&cur[..pos]).unwrap().trim();
            let len = usize::from_str_radix(len_str, 16).unwrap();
            if len == 0 {
                break;
            }
            cur = &cur[pos + 2..];
            out.extend_from_slice(&cur[..len]);
            cur = &cur[len + 2..];
        }
        out
    } else {
        body_bytes.to_vec()
    };
    (status, String::from_utf8_lossy(&decoded).into_owned())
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

    // Bundled local trader portrait and map art are served.
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"GET /assets/traders/prapor.webp HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).unwrap();
    let head = String::from_utf8_lossy(&buf[..buf.len().min(200)]);
    assert!(head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200"), "unexpected asset status: {}", head);
    assert!(head.to_ascii_lowercase().contains("image/webp"));

    let mut s2 = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s2.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s2.write_all(b"GET /assets/maps/customs.webp HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
    let mut buf2 = Vec::new();
    s2.read_to_end(&mut buf2).unwrap();
    let head2 = String::from_utf8_lossy(&buf2[..buf2.len().min(200)]);
    assert!(head2.starts_with("HTTP/1.1 200") || head2.starts_with("HTTP/1.0 200"), "unexpected map asset status: {}", head2);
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
fn prefixed_real_filenames_extract_events_and_skip_backend() {
    let root = tmpdir("prefixed");
    let logs = root.join("logs");
    let data = root.join("data");
    let prefix = "2026.12.27_11-13-52_1.4.0.0.49581";
    let session = logs.join(format!("log_{}", prefix));
    fs::create_dir_all(&session).unwrap();
    fs::create_dir_all(&data).unwrap();

    let canary = "CANARY_PREFIXED_BACKEND_SECRET_991";
    // Prefixed backend files (including mixed-case and backend-notifications) must NEVER be opened.
    let backend = format!(
        "2026-12-27 11:14:00.000|1.4.0.0.49581|Info|backend|wss://lobby.example.com/?token={}\n\
         2026-12-27 11:14:01.000|1.4.0.0.49581|Info|push-notifications|Got notification | ChatMessageReceived\n\
         {{\"message\":{{\"uid\":\"5935c25fb3acc3127c3d8cd9\",\"type\":10,\"dt\":1766852041,\"templateId\":\"eeeeeeeeeeeeeeeeeeeeeeee desc {}\"}}}}\n",
        canary, canary
    );
    fs::write(session.join(format!("{} backend_000.log", prefix)), &backend).unwrap();
    fs::write(session.join(format!("{} backend-notifications_000.log", prefix)), &backend).unwrap();
    fs::write(session.join(format!("{} BACKEND_001.log", prefix)), &backend).unwrap();

    let pn = r#"2026-12-27 11:15:00.000|1.4.0.0.49581|Info|push-notifications|Got notification | ChatMessageReceived
{
  "type": "new_message",
  "eventId": "aaaaaaaaaaaaaaaaaaaaaaaa",
  "message": {
    "_id": "bbbbbbbbbbbbbbbbbbbbbbbb",
    "uid": "5935c25fb3acc3127c3d8cd9",
    "type": 10,
    "dt": 1766852100,
    "text": "quest started",
    "templateId": "111111111111111111111111 description"
  }
}
"#;
    fs::write(session.join(format!("{} push-notifications_000.log", prefix)), pn).unwrap();

    let app = "2026-12-27 11:16:00.000|1.4.0.0.49581|Info|application|Session mode: PvpSeason\n\
               2026-12-27 11:17:00.000|1.4.0.0.49581|Debug|application|TRACE-NetworkGameCreate profileStatus: 'Location: bigmap, shortId: PREF1'\n\
               2026-12-27 11:18:00.000|1.4.0.0.49581|Info|application|GameStarted:1.0 real:2.0\n";
    fs::write(session.join(format!("{} application_000.log", prefix)), app).unwrap();

    let net = "2026-12-27 11:18:05.000|1.4.0.0.49581|Info|network-connection|Connect (address: 127.0.0.1:0)\n\
               2026-12-27 11:18:05.000|1.4.0.0.49581|Info|network-connection|Enter to the 'Connected' state (address: 127.0.0.1:0, syn: False, asc: True)\n\
               2026-12-27 11:25:00.000|1.4.0.0.49581|Info|network-connection|Enter to the 'Disconnected' state (address: 127.0.0.1:0, reason: 0)\n\
               2026-12-27 11:25:00.000|1.4.0.0.49581|Info|network-connection|Thread was being aborted.\n";
    fs::write(session.join(format!("{} network-connection_000.log", prefix)), net).unwrap();

    let out = "2026-12-27 11:24:00.000|1.4.0.0.49581|Info|output|backend|WebSocketSharp - binary message received: type=Notification, trackingId=ffffffffffffffffffffffff, payloadType=userMatchOver, payloadLength=10\n";
    fs::write(session.join(format!("{} output_000.log", prefix)), out).unwrap();

    let report = run_digest(&cfg(&logs, &data)).unwrap();
    assert_eq!(report.parse_errors, 0);

    let evs = events(&data);
    assert_eq!(count_kind(&evs, "quest.started"), 1);
    assert!(evs.iter().any(|e| e["type"] == "quest.started"
        && e["data"]["quest"] == "111111111111111111111111"));
    assert_eq!(count_kind(&evs, "session.mode"), 1);
    assert!(evs.iter().any(|e| e["type"] == "raid.started"
        && e["data"]["map"] == "Customs"));
    assert_eq!(count_kind(&evs, "net.connect"), 1);
    assert_eq!(count_kind(&evs, "net.disconnect"), 1);
    assert_eq!(count_kind(&evs, "raid.match_over"), 1);
    assert!(!evs.iter().any(|e| e["data"]["quest"] == "eeeeeeeeeeeeeeeeeeeeeeee"));

    for f in ["events.ndjson", "snapshot.json", "cursor.json"] {
        let raw = fs::read_to_string(data.join(f)).unwrap();
        assert!(!raw.contains(canary), "canary leaked into {}", f);
        assert!(!raw.contains("lobby.example.com"), "backend host leaked into {}", f);
        assert!(!raw.contains("eeeeeeeeeeeeeeeeeeeeeeee"), "backend quest id leaked into {}", f);
    }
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
    let raw = "2099-01-06 10:00:00.000|1.4.0.0.1|Info|network-connection|Connect (address: 127.0.0.1:0)\n\
               2099-01-06 10:00:00.000|1.4.0.0.1|Info|network-connection|Exit to the 'Initial' state (address: 127.0.0.1:0)\n\
               2099-01-06 10:00:00.000|1.4.0.0.1|Info|network-connection|Enter to the 'Connecting' state (address: 127.0.0.1:0, syn: True, asc: False)\n\
               2099-01-06 10:00:00.000|1.4.0.0.1|Info|network-connection|Send connect (address: 127.0.0.1:0, syn: True, asc: False)\n\
               2099-01-06 10:00:01.000|1.4.0.0.1|Info|network-connection|Enter to the 'Connected' state (address: 127.0.0.1:0, syn: False, asc: True)\n\
               2099-01-06 10:00:01.000|1.4.0.0.1|Info|network-connection|Send connect (address: 127.0.0.1:0, syn: False, asc: True)\n\
               2099-01-06 10:01:00.000|1.4.0.0.1|Info|network-connection|Heartbeat ok\n\
               2099-01-06 10:02:00.000|Info|network-connection|Connected to server\n\
               2099-01-06 10:03:00.000|1.4.0.0.1|Info|other-channel|Enter to the 'Connected' state (address: 127.0.0.1:0)\n\
               2099-01-06 10:15:00.000|1.4.0.0.1|Info|network-connection|Disconnect (address: 127.0.0.1:0)\n\
               2099-01-06 10:15:00.000|1.4.0.0.1|Info|network-connection|Send disconnect (address: 127.0.0.1:0, reason: 0)\n\
               2099-01-06 10:15:00.000|1.4.0.0.1|Info|network-connection|Enter to the 'Disconnected' state (address: 127.0.0.1:0, reason: 0)\n\
               2099-01-06 10:15:00.000|1.4.0.0.1|Info|network-connection|Statistics (address: 127.0.0.1:0, rtt: 42.5, lose: 0, sent: 100, received: 80)\n\
               2099-01-06 10:15:00.000|1.4.0.0.1|Info|network-connection|Thread was being aborted.\n";
    let out = eft_hq::parser::parse_network("s", "net", 0, raw.as_bytes(), 0);
    assert_eq!(out.events.len(), 2);
    assert_eq!(out.events[0].kind, "net.connect");
    assert_eq!(out.events[1].kind, "net.disconnect");
    // Malformed header + other-channel = 2 genuine parse errors; Heartbeat ok = 1 unrecognized line.
    assert_eq!(out.parse_errors, 2);
    assert_eq!(out.unrecognized_lines, 1);
}

#[test]
fn v171_network_thread_processing_limit_and_raid_state_gate() {
    // Sanitized regression test from live 1.4.0.0.49581 network-connection log:
    // IPs replaced with 127.0.0.1, no tokens.
    let raw = "2026-12-28 20:05:12.887|1.4.0.0.49581|Info|network-connection|Connect (address: 127.0.0.1:0)\n\
               2026-12-28 20:05:12.887|1.4.0.0.49581|Info|network-connection|Exit to the 'Initial' state (address: 127.0.0.1:0)\n\
               2026-12-28 20:05:12.887|1.4.0.0.49581|Info|network-connection|Enter to the 'Connecting' state (address: 127.0.0.1:0, syn: True, asc: False)\n\
               2026-12-28 20:05:12.887|1.4.0.0.49581|Info|network-connection|Send connect (address: 127.0.0.1:0, syn: True, asc: False)\n\
               2026-12-28 20:05:12.933|1.4.0.0.49581|Info|network-connection|Enter to the 'Connected' state (address: 127.0.0.1:0, syn: False, asc: True)\n\
               2026-12-28 20:05:12.933|1.4.0.0.49581|Info|network-connection|Send connect (address: 127.0.0.1:0, syn: False, asc: True)\n\
               2026-12-28 20:07:28.972|1.4.0.0.49581|Error|network-connection|Thread processing exceeded the limit [2158/2000]\n\
               2026-12-28 20:10:57.622|1.4.0.0.49581|Info|network-connection|Enter to the 'Disconnected' state (address: 127.0.0.1:0, reason: 0)\n";
    let out = eft_hq::parser::parse_network("s", "net", 0, raw.as_bytes(), 0);
    assert_eq!(out.parse_errors, 0);
    assert_eq!(out.events.len(), 2);
    assert_eq!(out.events[0].kind, "net.connect");
    assert_eq!(out.events[1].kind, "net.disconnect");

    use eft_hq::parser::Event;
    use eft_hq::state::{raid_state_from_events, raid_state_from_events_for_session};
    let ev = |id: &str, sess: &str, ts: i64, kind: &str| Event {
        id: id.into(),
        v: 1,
        ts,
        kind: kind.into(),
        session: Some(sess.into()),
        data: serde_json::json!({}),
    };

    let evs = vec![
        ev("1", "s1", 100, "raid.started"),
        ev("2", "s1", 200, "raid.match_over"),
        ev("3", "s1", 300, "raid.started"),
    ];
    let st = raid_state_from_events(&evs);
    assert!(st.active);
    assert_eq!(st.last_start_ts, Some(300));
    assert_eq!(st.last_end_ts, Some(200));

    // Fresh session key with no events is NOT blocked by stale unclosed raid in s1.
    let fresh = raid_state_from_events_for_session(&evs, Some("s2"));
    assert!(!fresh.active);

    // Resolving via net.disconnect clears active state.
    let mut evs2 = evs;
    evs2.push(ev("4", "s1", 350, "net.disconnect"));
    let st2 = raid_state_from_events(&evs2);
    assert!(!st2.active);
    assert_eq!(st2.last_end_ts, Some(350));
}

#[test]
fn v182_scav_raid_gate_open_net_connect_and_real_excerpt() {
    use eft_hq::parser::{parse_application, parse_network, PendingRaid};
    use eft_hq::state::raid_state_from_events_for_session;
    use std::collections::HashSet;

    // Sanitized excerpt from live 1.4.0.0.49581 Scav session
    // (log_2026.12.28_21-42-16_1.4.0.0.49581): profileId, IP, port, and Sid sanitized.
    let scav_app = "\
2026-12-28 21:47:36.073|1.4.0.0.49581|Info|application|scene preset path:maps/city_preset.bundle rcid:city.scenespreset.asset\n\
2026-12-28 21:47:45.008|1.4.0.0.49581|Debug|application|TRACE-NetworkGameCreate profileStatus: 'Profileid: 000000000000000000000000, Status: Busy, RaidMode: Online, Ip: 127.0.0.1, Port: 0, Location: TarkovStreets, Sid: sanitized_sid, GameMode: deathmatch, shortId: 56Z2ZY'\n\
2026-12-28 21:48:45.788|1.4.0.0.49581|Info|application|GameStarted:59.39(59.39) real:70.53(70.53) diff:11.14\n\
2026-12-28 21:48:46.030|1.4.0.0.49581|Info|application|[Transit] `000000000000000000000000` Count:0, EventPlayer:False\n";

    let scav_net = "\
2026-12-28 21:47:45.075|1.4.0.0.49581|Info|network-connection|Connect (address: 127.0.0.1:0)\n\
2026-12-28 21:47:45.075|1.4.0.0.49581|Info|network-connection|Exit to the 'Initial' state (address: 127.0.0.1:0)\n\
2026-12-28 21:47:45.075|1.4.0.0.49581|Info|network-connection|Enter to the 'Connecting' state (address: 127.0.0.1:0, syn: True, asc: False)\n\
2026-12-28 21:47:45.075|1.4.0.0.49581|Info|network-connection|Send connect (address: 127.0.0.1:0, syn: True, asc: False)\n\
2026-12-28 21:47:45.120|1.4.0.0.49581|Info|network-connection|Enter to the 'Connected' state (address: 127.0.0.1:0, syn: False, asc: True)\n\
2026-12-28 21:47:45.120|1.4.0.0.49581|Info|network-connection|Send connect (address: 127.0.0.1:0, syn: False, asc: True)\n";

    let net_out = parse_network("scav_sess", "net", 0, scav_net.as_bytes(), 0);
    assert_eq!(net_out.parse_errors, 0);
    assert_eq!(net_out.events.len(), 1);
    assert_eq!(net_out.events[0].kind, "net.connect");
    let sess_key = net_out.events[0].session.clone().unwrap();

    // Open net.connect span alone must suspend capture even before application_*.log flushes GameStarted:.
    let before_app = raid_state_from_events_for_session(&net_out.events, Some(&sess_key));
    assert!(before_app.active, "open net.connect span must mark raid active");

    // Once application_*.log flushes, Scav session also emits raid.started with map + short_id.
    let mut pending = PendingRaid::default();
    let mut seen = HashSet::new();
    let app_out = parse_application("scav_sess", "app", 0, scav_app.as_bytes(), 0, &mut pending, &mut seen);
    assert_eq!(app_out.parse_errors, 0);
    assert_eq!(app_out.events.len(), 1);
    assert_eq!(app_out.events[0].kind, "raid.started");
    assert_eq!(app_out.events[0].data["map"], "Streets of Tarkov");
    assert_eq!(app_out.events[0].data["short_id"], "56Z2ZY");

    let mut all = net_out.events;
    all.extend(app_out.events);
    let during = raid_state_from_events_for_session(&all, Some(&sess_key));
    assert!(during.active);

    // Closing via net.disconnect or raid.match_over resumes capture.
    let dc_out = parse_network(
        "scav_sess",
        "net",
        scav_net.len() as u64,
        b"2026-12-28 21:55:10.000|1.4.0.0.49581|Info|network-connection|Enter to the 'Disconnected' state (address: 127.0.0.1:0, reason: 0)\n",
        0,
    );
    assert_eq!(dc_out.parse_errors, 0);
    all.extend(dc_out.events);
    let after_dc = raid_state_from_events_for_session(&all, Some(&sess_key));
    assert!(!after_dc.active);
    assert!(after_dc.last_end_ts.unwrap() >= after_dc.last_start_ts.unwrap());

    // Subsequent raid.match_over vs net.connect ordering: PMC raid suspend/resume unchanged.
    let ev = |id: &str, ts: i64, kind: &str| eft_hq::parser::Event {
        id: id.into(),
        v: 1,
        ts,
        kind: kind.into(),
        session: Some("pmc".into()),
        data: serde_json::json!({}),
    };
    let pmc = vec![
        ev("p1", 100, "net.connect"),
        ev("p2", 160, "raid.started"),
        ev("p3", 600, "raid.match_over"),
    ];
    assert!(!raid_state_from_events_for_session(&pmc, Some("pmc")).active);
    let mut pmc2 = pmc;
    pmc2.push(ev("p4", 610, "net.disconnect"));
    assert!(!raid_state_from_events_for_session(&pmc2, Some("pmc")).active);
    pmc2.push(ev("p5", 700, "net.connect"));
    assert!(raid_state_from_events_for_session(&pmc2, Some("pmc")).active);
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
    assert_eq!(dur_for("The Lab"), json!(500));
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

// ---------- Dispatch v1 regression tests ----------

#[test]
fn dispatch_unlock_weight_transitive_diamond_cycle_and_overrides() {
    use eft_hq::meta::Meta;
    use eft_hq::state::{build_snapshot, compute_unlock_graph, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("unlock-graph");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();

    // Linear chain A -> B -> C -> D; diamond M -> {N, O} -> P; cycle X -> Y -> Z -> X;
    // plus unknown prereq id on D and duplicate fir_items on A.
    let meta_json = json!({
        "version": 1,
        "quests": {
            "aaaaaaaaaaaaaaaaaaaaaaaa": {
                "name": "Quest A", "map": "Customs", "requires": [],
                "fir_items": [
                    {"item": "111111111111111111111111", "name": "Bolt", "count": 2},
                    {"item": "111111111111111111111111", "name": "Bolt", "count": 3}
                ]
            },
            "bbbbbbbbbbbbbbbbbbbbbbbb": { "name": "Quest B", "map": "Customs", "requires": ["aaaaaaaaaaaaaaaaaaaaaaaa"] },
            "cccccccccccccccccccccccc": { "name": "Quest C", "map": "Customs", "requires": ["bbbbbbbbbbbbbbbbbbbbbbbb"] },
            "dddddddddddddddddddddddd": { "name": "Quest D", "map": "Customs", "requires": ["cccccccccccccccccccccccc", "999999999999999999999999"] },
            "100000000000000000000001": { "name": "Diamond M", "map": "Woods", "requires": [] },
            "100000000000000000000002": { "name": "Diamond N", "map": "Woods", "requires": ["100000000000000000000001"] },
            "100000000000000000000003": { "name": "Diamond O", "map": "Woods", "requires": ["100000000000000000000001"] },
            "100000000000000000000004": { "name": "Diamond P", "map": "Woods", "requires": ["100000000000000000000002", "100000000000000000000003"] },
            "200000000000000000000001": { "name": "Cycle X", "requires": ["200000000000000000000003"] },
            "200000000000000000000002": { "name": "Cycle Y", "requires": ["200000000000000000000001"] },
            "200000000000000000000003": { "name": "Cycle Z", "requires": ["200000000000000000000002"] }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    let overrides_json = json!({
        "quests": {
            "ov-one": { "name": "Override One", "next": "ov-two" },
            "ov-two": { "name": "Override Two", "next": "ov-three" },
            "ov-three": { "name": "Override Three", "next": "does-not-exist" }
        },
        "traders": {}
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    fs::write(data.join("season_overrides.json"), serde_json::to_vec(&overrides_json).unwrap()).unwrap();

    let meta = Meta::load(&data);
    let graph = compute_unlock_graph(&meta);

    // Transitive chain
    assert_eq!(graph.get("aaaaaaaaaaaaaaaaaaaaaaaa"), Some(&(3, Some("Quest B".to_string()))));
    assert_eq!(graph.get("bbbbbbbbbbbbbbbbbbbbbbbb"), Some(&(2, Some("Quest C".to_string()))));
    assert_eq!(graph.get("cccccccccccccccccccccccc"), Some(&(1, Some("Quest D".to_string()))));
    assert_eq!(graph.get("dddddddddddddddddddddddd"), None);

    // Diamond counts P once (3 unique downstream, not 4); tie-break alphabetical -> "Diamond N"
    assert_eq!(graph.get("100000000000000000000001"), Some(&(3, Some("Diamond N".to_string()))));
    assert_eq!(graph.get("100000000000000000000002"), Some(&(1, Some("Diamond P".to_string()))));
    assert_eq!(graph.get("100000000000000000000003"), Some(&(1, Some("Diamond P".to_string()))));

    // Cycle terminates and excludes self
    assert_eq!(graph.get("200000000000000000000001"), Some(&(2, Some("Cycle Y".to_string()))));
    assert_eq!(graph.get("200000000000000000000002"), Some(&(2, Some("Cycle Z".to_string()))));
    assert_eq!(graph.get("200000000000000000000003"), Some(&(2, Some("Cycle X".to_string()))));

    // Override `next` chain ignores dangling target
    assert_eq!(graph.get("ov-one"), Some(&(2, Some("Override Two".to_string()))));
    assert_eq!(graph.get("ov-two"), Some(&(1, Some("Override Three".to_string()))));
    assert_eq!(graph.get("ov-three"), None);

    // Snapshot echoes unlocks, next_name, and deduplicates fir_items (max count = 3)
    let mut manual = Manual::default();
    manual.quests.insert(
        "aaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
        ManualQuest { state: Some("active".to_string()), ..Default::default() },
    );
    manual.quests.insert(
        "dddddddddddddddddddddddd".to_string(),
        ManualQuest { state: Some("active".to_string()), ..Default::default() },
    );
    manual.quests.insert(
        "ov-one".to_string(),
        ManualQuest { state: Some("active".to_string()), ..Default::default() },
    );
    let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
    let qs = snap["quests"].as_array().unwrap();
    let qa = qs.iter().find(|q| q["key"] == "aaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    assert_eq!(qa["unlocks"], 3);
    assert_eq!(qa["next_name"], "Quest B");
    let fir = qa["fir_items"].as_array().unwrap();
    assert_eq!(fir.len(), 1);
    assert_eq!(fir[0]["count"], 3);

    let qd = qs.iter().find(|q| q["key"] == "dddddddddddddddddddddddd").unwrap();
    assert_eq!(qd["unlocks"], 0);
    assert!(qd.get("next_name").is_none());

    let qo = qs.iter().find(|q| q["key"] == "ov-one").unwrap();
    assert_eq!(qo["unlocks"], 2);
    assert_eq!(qo["next_name"], "Override Two");
}

#[test]
fn dispatch_blocked_excluded_from_map_runnable_counts() {
    use eft_hq::meta::Meta;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("blocked-counts");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();

    // Customs has 1 runnable (unlocks 1), 1 blocked (unlocks 2), 1 completed.
    // Woods has 2 runnable (unlocks 0). Woods should rank ahead of Customs by runnable count.
    let meta_json = json!({
        "version": 1,
        "quests": {
            "aaaaaaaaaaaaaaaaaaaaaaaa": { "name": "C Run", "map": "Customs", "requires": [] },
            "bbbbbbbbbbbbbbbbbbbbbbbb": { "name": "C Down", "map": "Customs", "requires": ["aaaaaaaaaaaaaaaaaaaaaaaa"] },
            "cccccccccccccccccccccccc": { "name": "C Block", "map": "Customs", "requires": [] },
            "dddddddddddddddddddddddd": { "name": "C Block Child 1", "map": "Customs", "requires": ["cccccccccccccccccccccccc"] },
            "eeeeeeeeeeeeeeeeeeeeeeee": { "name": "C Block Child 2", "map": "Customs", "requires": ["dddddddddddddddddddddddd"] },
            "111111111111111111111111": { "name": "W Run 1", "map": "Woods", "requires": [] },
            "222222222222222222222222": { "name": "W Run 2", "map": "Woods", "requires": [] }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    let meta = Meta::load(&data);

    let mut manual = Manual::default();
    manual.quests.insert(
        "aaaaaaaaaaaaaaaaaaaaaaaa".into(),
        ManualQuest { state: Some("active".into()), tstate: Some("ready".into()), ..Default::default() },
    );
    manual.quests.insert(
        "bbbbbbbbbbbbbbbbbbbbbbbb".into(),
        ManualQuest { state: Some("completed".into()), pct: Some(100), ..Default::default() },
    );
    manual.quests.insert(
        "cccccccccccccccccccccccc".into(),
        ManualQuest { state: Some("active".into()), tstate: Some("blocked".into()), ..Default::default() },
    );
    manual.quests.insert(
        "111111111111111111111111".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );
    manual.quests.insert(
        "222222222222222222222222".into(),
        ManualQuest { state: Some("active".into()), tstate: Some("almost".into()), ..Default::default() },
    );

    let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
    let maps = snap["maps"].as_array().unwrap();
    assert_eq!(maps.len(), 2);
    // WS6: active quests are NEVER counted as blocked even when manual tstate == "blocked".
    // Customs has 2 runnable (unlock_sum=3) so it ranks ahead of Woods (2 runnable, unlock_sum=0).
    assert_eq!(maps[0]["map"], "Customs");
    assert_eq!(maps[0]["runnable"], 2);
    assert_eq!(maps[0]["blocked"], 0);
    assert_eq!(maps[1]["map"], "Woods");
    assert_eq!(maps[1]["runnable"], 2);
    assert_eq!(maps[1]["blocked"], 0);

    // Active quest still preserves its note/tstate metadata without blocked_kind.
    let cblock = snap["quests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["key"] == "cccccccccccccccccccccccc")
        .unwrap();
    assert_eq!(cblock["tstate"], "blocked");
    assert!(cblock.get("blocked_kind").is_none());
}

#[test]
fn dispatch_tstate_patch_validation_and_persistence() {
    let root = tmpdir("tstate-server");
    let logs = root.join("logs");
    let data = root.join("data");
    copy_dir(&fixture_logs(), &logs);
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);

    let port = 47992u16;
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

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/snapshot", None)) {
            Ok((200, _)) => break,
            _ => {
                assert!(Instant::now() < deadline, "server did not come up");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    // All 4 closed-list values succeed and echo in snapshot.
    for val in ["ready", "almost", "turnin", "blocked"] {
        let payload = format!(r#"{{"key":"small-things-big-help","tstate":"{}"}}"#, val);
        let (status, body) = http(port, "PATCH", "/api/manual", Some(&payload));
        assert_eq!(status, 200, "tstate={} should be accepted", val);
        let snap: Value = serde_json::from_str(&body).unwrap();
        let q = snap["quests"]
            .as_array()
            .unwrap()
            .iter()
            .find(|q| q["name"] == "Small Things, Big Help")
            .unwrap();
        assert_eq!(q["tstate"], val);
        assert_eq!(q["pct"], 66); // pct untouched by tstate patch
    }

    // Invalid values return 400 and leave persisted tstate unchanged.
    for bad in [
        r#"{"key":"small-things-big-help","tstate":"bogus"}"#,
        r#"{"key":"small-things-big-help","tstate":"BLOCKED"}"#,
        r#"{"key":"small-things-big-help","tstate":123}"#,
        r#"{"key":"small-things-big-help","tstate":true}"#,
    ] {
        let (status, _) = http(port, "PATCH", "/api/manual", Some(bad));
        assert_eq!(status, 400, "payload {} should be rejected", bad);
    }

    // Persists across reload from disk.
    let reloaded = eft_hq::state::load_manual(&data);
    assert_eq!(
        reloaded.quests["small-things-big-help"].tstate.as_deref(),
        Some("blocked")
    );

    // Clearing with empty string and null works.
    let (status, body) = http(port, "PATCH", "/api/manual", Some(r#"{"key":"small-things-big-help","tstate":""}"#));
    assert_eq!(status, 200);
    let snap: Value = serde_json::from_str(&body).unwrap();
    let q = snap["quests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["name"] == "Small Things, Big Help")
        .unwrap();
    assert!(q.get("tstate").is_none());

    let (status, _) = http(port, "PATCH", "/api/manual", Some(r#"{"key":"small-things-big-help","tstate":"almost"}"#));
    assert_eq!(status, 200);
    let (status, body) = http(port, "PATCH", "/api/manual", Some(r#"{"key":"small-things-big-help","tstate":null}"#));
    assert_eq!(status, 200);
    let snap: Value = serde_json::from_str(&body).unwrap();
    let q = snap["quests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["name"] == "Small Things, Big Help")
        .unwrap();
    assert!(q.get("tstate").is_none());
    let reloaded = eft_hq::state::load_manual(&data);
    assert!(reloaded.quests["small-things-big-help"].tstate.is_none());
}

// ---------- v1.1 data fix regression tests ----------

#[test]
fn v11_a1_notifications_summary_and_parse_errors_by_kind_and_sandbox_start() {
    let root = tmpdir("v11-a1");
    let logs = root.join("logs");
    let data = root.join("data");
    let session = logs.join("log_2099.02.01_00-00-00_1.4.0.0.1");
    fs::create_dir_all(&session).unwrap();
    fs::create_dir_all(&data).unwrap();

    // Companion summary line containing "ChatMessageReceived" without JSON must NOT error.
    let pn = "2099-02-01 10:00:00.000|1.4.0.0.1|Info|push-notifications|NotificationMessageProcessor.ProcessMessage | Received notification: Type: ChatMessageReceived, Time: 0, Duration: Default, ShowNotification: False\n\
              2099-02-01 10:00:01.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived\n\
              {\"message\":{\"uid\":\"5935c25fb3acc3127c3d8cd9\",\"type\":10,\"dt\":4105120801,\"templateId\":\"111111111111111111111111 description\"}}\n";
    fs::write(session.join("push-notifications_000.log"), pn).unwrap();

    // sandbox_start_preset must map to Ground Zero with zero errors.
    let app = "2099-02-01 10:01:00.000|1.4.0.0.1|Info|application|scene preset path:maps/sandbox_start_preset.bundle rcid:Sandbox_SL.ScenesPreset.asset\n\
               2099-02-01 10:02:00.000|1.4.0.0.1|Info|application|GameStarting:1.0\n\
               2099-02-01 10:02:10.000|1.4.0.0.1|Info|application|GameStarted:1.0 real:2.0\n";
    fs::write(session.join("application_000.log"), app).unwrap();

    // One deliberate channel error surfaces under parse_errors_by_kind["network"];
    // an unknown network-connection line is informational unrecognized_lines.
    let net = "2099-02-01 10:02:00.000|1.4.0.0.1|Info|network-connection|Unexpected line\n\
               2099-02-01 10:02:01.000|1.4.0.0.1|Info|other-channel|Invalid channel\n";
    fs::write(session.join("network-connection_000.log"), net).unwrap();

    let report = run_digest(&cfg(&logs, &data)).unwrap();
    assert_eq!(report.parse_errors, 1);
    assert_eq!(report.parse_errors_by_kind.get("network").copied(), Some(1));
    assert_eq!(report.unrecognized_lines, 1);
    assert!(report.parse_errors_by_kind.get("notifications").is_none());
    assert!(report.parse_errors_by_kind.get("application").is_none());

    let snap: Value = serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    assert_eq!(snap["health"]["parse_errors"], 1);
    assert_eq!(snap["health"]["parse_errors_by_kind"]["network"], 1);
    assert_eq!(snap["health"]["unrecognized_lines"], 1);
    assert_eq!(snap["raids"][0]["map"], "Ground Zero");
}

#[test]
fn v11_a3_raid_dedupe_keeps_richest() {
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
        // Same short_id recorded in two sessions: second has duration_s + PMC -> wins.
        ev("r1", "S1", 1000, "raid.started", json!({"short_id": "ABC123", "map": "Unknown", "side": "Unknown"})),
        ev("r2", "S2", 1000, "raid.started", json!({"short_id": "ABC123", "map": "city_preset", "side": "PMC"})),
        ev("r3", "S2", 1600, "raid.match_over", json!({})),
        // Same (session, start_ts, map) without short_id: record with duration wins.
        ev("f1", "S3", 2000, "raid.started", json!({"map": "Customs", "side": "Unknown"})),
        ev("f2", "S3", 2000, "raid.started", json!({"map": "Customs", "side": "Scav"})),
        ev("f3", "S3", 2500, "raid.match_over", json!({})),
    ];

    let snap = build_snapshot(&events, &Manual::default(), &Meta::default(), &Cursor::default());
    let raids = snap["raids"].as_array().unwrap();
    assert_eq!(raids.len(), 2);
    let streets = raids.iter().find(|r| r["map"] == "Streets of Tarkov").unwrap();
    assert!(streets.get("side").is_none());
    assert_eq!(streets["duration_s"], 600);
    let customs = raids.iter().find(|r| r["map"] == "Customs").unwrap();
    assert!(customs.get("side").is_none());
    assert_eq!(customs["duration_s"], 500);
}

#[test]
fn v11_a5_streets_map_label_matches_quests_and_last_raid() {
    use eft_hq::meta::Meta;
    use eft_hq::parser::Event;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v11-a5");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 1,
        "quests": {
            "aaaaaaaaaaaaaaaaaaaaaaaa": { "name": "Streets Task", "map": "Streets of Tarkov", "requires": [] }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    let meta = Meta::load(&data);

    let mut manual = Manual::default();
    manual.quests.insert(
        "aaaaaaaaaaaaaaaaaaaaaaaa".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );
    let events = vec![Event {
        id: "e1".into(),
        v: 1,
        ts: 1700000000,
        kind: "raid.started".into(),
        session: Some("S1".into()),
        data: json!({"map": "city_preset", "side": "PMC"}),
    }];
    let snap = build_snapshot(&events, &manual, &meta, &Cursor::default());
    assert_eq!(snap["raids"][0]["map"], "Streets of Tarkov");
    let m = snap["maps"].as_array().unwrap().iter().find(|x| x["map"] == "Streets of Tarkov").unwrap();
    assert!(m.get("last_raid_utc").and_then(|v| v.as_str()).is_some());
}

#[test]
fn v11_a6_completed_manual_pct100_excluded_from_runnable_and_maps() {
    use eft_hq::meta::Meta;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v11-a6");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 1,
        "quests": {
            "600302d73b897b11364cd161": { "name": "All This Filth...", "map": "Woods", "requires": [] }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    let meta = Meta::load(&data);

    let mut manual = Manual::default();
    // pct=100 with state=None and NO log events must be treated as completed and excluded.
    manual.quests.insert(
        "all-this-filth".into(),
        ManualQuest { name: Some("All This Filth…".into()), pct: Some(100), state: None, ..Default::default() },
    );
    let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
    let q = &snap["quests"][0];
    assert_eq!(q["state"], "completed");
    assert_eq!(snap["maps"].as_array().unwrap().len(), 0);
}

#[test]
fn v11_a7_map_inference_single_vs_multi_and_exclusions() {
    use eft_hq::parser::infer_map_from_objectives;

    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(infer_map_from_objectives(&s(&["Locate the stash on Woods"])), Some("Woods"));
    assert_eq!(infer_map_from_objectives(&s(&["Locate the ritual spot on Streets of Tarkov"])), Some("Streets of Tarkov"));
    assert_eq!(infer_map_from_objectives(&s(&["Eliminate Scavs on Woods", "Extract on Woods"])), Some("Woods"));
    // Multi-map stays None (Any / Unknown)
    assert_eq!(infer_map_from_objectives(&s(&["Eliminate Scavs on Interchange, Ground Zero, Woods, or Customs"])), None);
    assert_eq!(infer_map_from_objectives(&s(&["Eliminate Scavs on Customs", "Mark tank on Shoreline"])), None);
    // Zero-map stays None
    assert_eq!(infer_map_from_objectives(&s(&["Find 2 gas analyzers in raid"])), None);
    // Exclusion & item-name false positives stay None
    assert_eq!(infer_map_from_objectives(&s(&["Maintain dehydration for 5 minutes (excluding Factory)"])), None);
    assert_eq!(infer_map_from_objectives(&s(&["Find in raid: TerraGroup Labs access keycard"])), None);
    assert_eq!(infer_map_from_objectives(&s(&["Hand over the lab journal"])), None);
}

#[test]
fn v11_a8_meta_objectives_win_over_stale_manual() {
    use eft_hq::meta::Meta;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v11-a8");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 1,
        "quests": {
            "59674cd986f7744ab26e32f2": {
                "name": "Shootout Picnic",
                "map": "Woods",
                "objectives": ["Eliminate any target on Woods, Ground Zero, Customs, or Interchange"],
                "requires": []
            }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    let meta = Meta::load(&data);

    let mut manual = Manual::default();
    manual.quests.insert(
        "shootout-picnic".into(),
        ManualQuest {
            name: Some("Shootout Picnic".into()),
            pct: Some(50),
            state: Some("active".into()),
            tstate: Some("almost".into()),
            note: Some("Player note stays".into()),
            objectives: vec!["STALE MANUAL OBJECTIVE".into()],
            ..Default::default()
        },
    );
    let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
    let q = &snap["quests"][0];
    assert_eq!(q["objectives"][0], "Eliminate any target on Woods, Ground Zero, Customs, or Interchange");
    assert_eq!(q["note"], "Player note stays");
    assert_eq!(q["pct"], 50);
    assert_eq!(q["tstate"], "almost");
}

// ---------- v1.2 seasonal registry + dailies regression tests ----------

#[test]
fn v12_meta_wins_over_overrides_for_name_objectives_map() {
    use eft_hq::meta::Meta;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v12-precedence");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();

    let meta_json = json!({
        "version": 1,
        "quests": {
            "aaaaaaaaaaaaaaaaaaaaaaaa": {
                "name": "Rerouting",
                "trader": "Peacekeeper",
                "map": "Woods",
                "objectives": ["Official meta objective 1", "Official meta objective 2"],
                "requires": []
            }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    let overrides_json = json!({
        "daily_templates": [],
        "quests": {
            "rerouting": {
                "name": "Stale Override Name",
                "trader": "Skier",
                "map": "Customs",
                "objectives": ["Stale override objective"],
                "note": "Override note survives",
                "next": "decapitate-the-hydra"
            }
        },
        "traders": {}
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    fs::write(data.join("season_overrides.json"), serde_json::to_vec(&overrides_json).unwrap()).unwrap();

    let meta = Meta::load(&data);
    let resolved = meta.resolve_quest(Some("aaaaaaaaaaaaaaaaaaaaaaaa"), "aaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    assert_eq!(resolved.name, "Rerouting");
    assert_eq!(resolved.map.as_deref(), Some("Woods"));
    assert_eq!(resolved.trader.as_deref(), Some("Peacekeeper"));
    assert_eq!(resolved.objectives, vec!["Official meta objective 1", "Official meta objective 2"]);
    assert_eq!(resolved.note.as_deref(), Some("Override note survives"));
    assert_eq!(resolved.next.as_deref(), Some("decapitate-the-hydra"));

    // Snapshot also reflects meta winning over override while retaining override note.
    let mut manual = Manual::default();
    manual.quests.insert(
        "rerouting".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );
    let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
    let q = snap["quests"].as_array().unwrap().iter().find(|x| x["key"] == "aaaaaaaaaaaaaaaaaaaaaaaa").unwrap();
    assert_eq!(q["name"], "Rerouting");
    assert_eq!(q["map"], "Woods");
    assert_eq!(q["objectives"][0], "Official meta objective 1");
    assert_eq!(q["note"], "Override note survives");
    // Slug lookup helper also prefers meta over override.
    assert_eq!(meta.quest_by_slug("rerouting").unwrap().name, "Rerouting");
}

#[test]
fn v12_unidentified_excluded_from_maps_and_keeps_started_utc() {
    use eft_hq::meta::Meta;
    use eft_hq::parser::Event;
    use eft_hq::state::{build_snapshot, Cursor, Manual};
    use serde_json::json;

    let ev = |id: &str, ts: i64, kind: &str, data: Value| Event {
        id: id.into(),
        v: 1,
        ts,
        kind: kind.into(),
        session: Some("S1".into()),
        data,
    };
    let events = vec![
        ev("u1", 1700000100, "quest.started", json!({"quest": "6b13eec0a832ab56bd9466c3", "trader": "5935c25fb3acc3127c3d8cd9"})),
        ev("u2", 1700000500, "quest.started", json!({"quest": "6b13eec0a832ab56bd9466c3", "trader": "5935c25fb3acc3127c3d8cd9"})),
    ];
    let snap = build_snapshot(&events, &Manual::default(), &Meta::default(), &Cursor::default());
    let uq = &snap["quests"][0];
    assert_eq!(uq["unidentified"], true);
    assert_eq!(uq["short_id"], "6b13ee");
    assert_eq!(uq["started_utc"], eft_hq::timeutil::iso(1700000100));
    assert_eq!(snap["maps"].as_array().unwrap().len(), 0);
}

#[test]
fn v12_dailies_parser_and_snapshot_resolve_rewards_and_exclude_from_quests() {
    use eft_hq::meta::Meta;
    use eft_hq::parser::parse_notifications_with_dailies;
    use eft_hq::state::{build_snapshot, Cursor, Manual};
    use serde_json::json;
    use std::collections::HashSet;

    let root = tmpdir("v12-dailies");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 1,
        "quests": {},
        "items": {
            "5449016a4bdc2d6f028b456f": "Roubles",
            "56e33680d2720be2748b4576": "Gold skull ring"
        },
        "traders": {
            "5c0647fdd443bc2504c2d371": "Jaeger"
        },
        "crafts": []
    });
    let overrides_json = json!({
        "daily_templates": ["616052ea3054fc0e2c24ce6e"],
        "quests": {},
        "traders": {}
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    fs::write(data.join("season_overrides.json"), serde_json::to_vec(&overrides_json).unwrap()).unwrap();
    let meta = Meta::load(&data);

    let mut daily_set = HashSet::new();
    daily_set.insert("616052ea3054fc0e2c24ce6e".to_string());

    let pn = r#"2099-03-01 10:00:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived
{"message":{"uid":"5c0647fdd443bc2504c2d371","type":10,"dt":4107626400,"text":"generic","templateId":"616052ea3054fc0e2c24ce6e description"}}
2099-03-01 11:00:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived
{"message":{"uid":"5c0647fdd443bc2504c2d371","type":12,"dt":4107630000,"text":"generic","templateId":"616052ea3054fc0e2c24ce6e successMessageText 5c0647fdd443bc2504c2d371 0","items":{"data":[{"_tpl":"5449016a4bdc2d6f028b456f"},{"_tpl":"56e33680d2720be2748b4576"},{"_tpl":"5449016a4bdc2d6f028b456f"},{"_tpl":"NOT_HEX_SECRET"}]}}}
2099-03-01 12:00:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived
{"message":{"uid":"5c0647fdd443bc2504c2d371","type":10,"dt":4107633600,"text":"generic","templateId":"616052ea3054fc0e2c24ce6e description"}}
2099-03-01 13:00:00.000|1.4.0.0.1|Info|push-notifications|Got notification | ChatMessageReceived
{"message":{"uid":"5c0647fdd443bc2504c2d371","type":11,"dt":4107637200,"text":"generic","templateId":"616052ea3054fc0e2c24ce6e failMessageText"}}
"#;
    let out = parse_notifications_with_dailies("s", "pn", 0, pn.as_bytes(), 0, &daily_set);
    assert_eq!(out.parse_errors, 0);
    assert_eq!(out.events.len(), 4);
    let rtpls = out.events[1].data["reward_tpls"].as_array().unwrap();
    assert_eq!(rtpls.len(), 2);
    assert_eq!(rtpls[0], "5449016a4bdc2d6f028b456f");
    assert_eq!(rtpls[1], "56e33680d2720be2748b4576");
    assert!(!serde_json::to_string(&out.events).unwrap().contains("NOT_HEX_SECRET"));

    let snap = build_snapshot(&out.events, &Manual::default(), &meta, &Cursor::default());
    assert_eq!(snap["quests"].as_array().unwrap().len(), 0);
    assert_eq!(snap["maps"].as_array().unwrap().len(), 0);
    assert_eq!(snap["health"]["unknown_template_ids"].as_array().unwrap().len(), 0);
    let dailies = snap["dailies"].as_array().unwrap();
    assert_eq!(dailies.len(), 2);
    // Most recent first: failed at 13:00, completed at 11:00.
    assert_eq!(dailies[0]["status"], "failed");
    assert_eq!(dailies[0]["trader"], "Jaeger");
    assert_eq!(dailies[0]["started_utc"], eft_hq::timeutil::iso(4107633600));
    assert_eq!(dailies[0]["finished_utc"], eft_hq::timeutil::iso(4107637200));
    assert_eq!(dailies[1]["status"], "completed");
    assert_eq!(dailies[1]["rewards"], json!(["Roubles", "Gold skull ring"]));
}

#[test]
fn v12_item_icons_emitted_for_fir_and_keys() {
    use eft_hq::meta::Meta;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v12-icons");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 1,
        "quests": {
            "aaaaaaaaaaaaaaaaaaaaaaaa": {
                "name": "Icon Test",
                "map": "Customs",
                "keys": ["Machinery key"],
                "fir_items": [
                    {"item": "111111111111111111111111", "name": "Gas analyzer", "count": 2}
                ],
                "requires": []
            }
        },
        "items": {
            "111111111111111111111111": "Gas analyzer",
            "222222222222222222222222": "Machinery key",
            "333333333333333333333333": "Unreferenced item"
        },
        "item_icons": {
            "111111111111111111111111": "https://assets.tarkov.dev/gas-icon.webp",
            "222222222222222222222222": "https://assets.tarkov.dev/key-icon.webp",
            "333333333333333333333333": "https://assets.tarkov.dev/unused-icon.webp"
        },
        "traders": {},
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    let meta = Meta::load(&data);

    let mut manual = Manual::default();
    manual.quests.insert(
        "aaaaaaaaaaaaaaaaaaaaaaaa".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );
    let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
    let q = &snap["quests"][0];
    assert_eq!(q["fir_items"][0]["icon"], "https://assets.tarkov.dev/gas-icon.webp");
    assert_eq!(snap["item_icons"]["Gas analyzer"], "https://assets.tarkov.dev/gas-icon.webp");
    assert_eq!(snap["item_icons"]["Machinery key"], "https://assets.tarkov.dev/key-icon.webp");
    assert!(snap["item_icons"].get("Unreferenced item").is_none());
}

#[test]
fn v121_daily_reward_backfill_upgrades_sealed_v11_state() {
    use eft_hq::state::{load_cursor, save_cursor, PARSER_VERSION};

    let root = tmpdir("v121-daily-backfill");
    let logs = root.join("logs");
    let data = root.join("data");
    copy_dir(&fixture_logs(), &logs);
    fs::create_dir_all(&data).unwrap();
    // Simulate a v1.1 digest: no daily_templates configured when logs were first sealed.
    let meta = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture-meta/tarkov-meta.json");
    fs::copy(meta, data.join("tarkov-meta.json")).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture-meta/manual.json"),
        data.join("manual.json"),
    )
    .unwrap();
    fs::write(
        data.join("season_overrides.json"),
        r#"{"daily_templates":[],"quests":{},"traders":{}}"#,
    )
    .unwrap();

    run_digest(&cfg(&logs, &data)).unwrap();
    // Force the session sealed and clear v1.2 cursor metadata to mimic a carried-over v1.1 cursor.
    let mut cur = load_cursor(&data);
    for sc in cur.sessions.values_mut() {
        sc.sealed = true;
    }
    cur.parser_version = 0;
    cur.daily_templates_hash.clear();
    save_cursor(&data, &cur).unwrap();

    // Verify the v1.1 events.ndjson lacks reward_tpls on the Jaeger daily event.
    let evs_before = events(&data);
    let daily_before = evs_before
        .iter()
        .find(|e| e["type"] == "quest.finished" && e["data"]["quest"] == "616052ea3054fc0e2c24ce6e")
        .unwrap();
    assert!(daily_before["data"].get("reward_tpls").is_none());

    // Upgrade season_overrides.json to v1.2 (with daily_templates) and run digest.
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("data/season_overrides.json"),
        data.join("season_overrides.json"),
    )
    .unwrap();
    let r2 = run_digest(&cfg(&logs, &data)).unwrap();
    assert_eq!(r2.new_events, 0);
    assert_eq!(r2.total_events, evs_before.len(), "backfill must not duplicate or drop events");

    let snap: Value = serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    let dailies = snap["dailies"].as_array().unwrap();
    assert_eq!(dailies.len(), 1);
    assert_eq!(dailies[0]["trader"], "Jaeger");
    assert_eq!(dailies[0]["status"], "completed");
    let rewards = dailies[0]["rewards"].as_array().unwrap();
    assert!(!rewards.is_empty(), "expected backfilled reward item names");

    let cur_after = load_cursor(&data);
    assert_eq!(cur_after.parser_version, PARSER_VERSION);
    assert!(!cur_after.daily_templates_hash.is_empty());

    // Subsequent digest is a no-op and preserves backfilled rewards.
    let evs_after = fs::read(data.join("events.ndjson")).unwrap();
    let r3 = run_digest(&cfg(&logs, &data)).unwrap();
    assert_eq!(r3.new_events, 0);
    assert_eq!(fs::read(data.join("events.ndjson")).unwrap(), evs_after);
}

// ---------- v1.3 goal-driven discounted pull model tests ----------

#[test]
fn v13_archetype_ordering_rep_on_and_rep_off() {
    use eft_hq::meta::Meta;
    use eft_hq::scoring::Anchors;
    use eft_hq::state::{build_snapshot_with_anchors, Cursor, Manual, ManualQuest, TraderState};
    use serde_json::json;

    let root = tmpdir("v13-archetypes");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();

    // At L=16, gamma=0.65:
    //   Trader Rep Mover (d=0, Jaeger >=+0.02, gate met at L9 -> H=1.15):
    //     rep-on:  80 * 1.15 = 92.0  ("Crosses Jaeger LL3 threshold" — wait next_ll=3 @ L17 -> let's use trader LL2 met!)
    //     Wait: with default pvp-season thresholds at L=16, Prapor LL3 is L21 (auto off), Jaeger LL3 is L17 (auto on).
    //     To test gate-met H=1.15 directly, provide a trader LL2 threshold at L9 (rep 0.6) in trader_levels.
    //   Direct Ammo Unlock (d=0, 5.56 M855A1, V=85, no gate -> H=1.0): 85.0
    //   Seasonal Case (Lv15) (d=1 -> decapitate-the-hydra, V=100, H=1.15): 74.8
    //   Seasonal Case (Lv20) (d=1 -> radio-silence, V=95, H=0.85): 52.5
    //   Med Case (2 steps) (d=2 -> Medicine case, V=95, H=1.0): 40.1
    //   Fan-Out (5 downstream Kappa quests, L=16 phase=0.15, V_eff=3.0): ~2.0
    let meta_json = json!({
        "version": 2,
        "quests": {
            "a00000000000000000000001": {
                "name": "Trader Rep Mover",
                "trader": "Jaeger",
                "map": "Woods",
                "objectives": ["Mark the camp on Woods"],
                "rep_rewards": [{"trader": "Jaeger", "standing": 0.05}],
                "requires": []
            },
            "a00000000000000000000002": {
                "name": "Direct Ammo Unlock",
                "trader": "Peacekeeper",
                "map": "Shoreline",
                "objectives": ["Locate the radio tower on Shoreline"],
                "offer_unlocks": [{"item": "54527ac44bdc2d36668b4567", "name": "5.56x45mm M855A1", "trader": "Peacekeeper", "level": 3}],
                "requires": []
            },
            "a00000000000000000000003": {
                "name": "Seasonal Case Lv15 Chain",
                "trader": "Peacekeeper",
                "map": "Woods",
                "objectives": ["Obtain the intel on Woods"],
                "next": "decapitate-the-hydra",
                "requires": []
            },
            "a00000000000000000000004": {
                "name": "Seasonal Case Lv20 Chain",
                "trader": "Peacekeeper",
                "map": "Interchange",
                "objectives": ["Stash the cable on Interchange"],
                "next": "radio-silence",
                "requires": []
            },
            "a00000000000000000000005": {
                "name": "Med Case 2 Steps",
                "trader": "Therapist",
                "map": "Customs",
                "objectives": ["Visit dorms on Customs"],
                "requires": []
            },
            "a00000000000000000000006": {
                "name": "Med Case Step 1",
                "trader": "Therapist",
                "map": "Customs",
                "objectives": ["Locate ambulance on Customs"],
                "requires": ["a00000000000000000000005"]
            },
            "a00000000000000000000007": {
                "name": "Med Case Giver",
                "trader": "Therapist",
                "map": "Customs",
                "objectives": ["Extract from Customs"],
                "item_rewards": [{"item": "5aafbcd986f7745e590fff23", "name": "Medicine case", "count": 1}],
                "requires": ["a00000000000000000000006"]
            },
            "a00000000000000000000008": {
                "name": "Fan-Out Root",
                "trader": "Skier",
                "map": "Customs",
                "objectives": ["Mark the fuel truck on Customs"],
                "requires": []
            },
            "a00000000000000000000011": { "name": "Fan 1", "kappa_required": true, "requires": ["a00000000000000000000008"] },
            "a00000000000000000000012": { "name": "Fan 2", "kappa_required": true, "requires": ["a00000000000000000000008"] },
            "a00000000000000000000013": { "name": "Fan 3", "kappa_required": true, "requires": ["a00000000000000000000008"] },
            "a00000000000000000000014": { "name": "Fan 4", "kappa_required": true, "requires": ["a00000000000000000000008"] },
            "a00000000000000000000015": { "name": "Fan 5", "kappa_required": true, "requires": ["a00000000000000000000008"] }
        },
        "items": {},
        "traders": {
            "5c0647fdd443bc2504c2d371": "Jaeger"
        },
        "trader_levels": {
            "5c0647fdd443bc2504c2d371": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 9, "min_rep": 0.6}
            ]
        },
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("data/season_overrides.json"),
        data.join("season_overrides.json"),
    )
    .unwrap();
    let meta = Meta::load(&data);
    let anchors = Anchors::embedded_default();

    let mut manual = Manual::default();
    manual.level = Some(16);
    for id in [
        "a00000000000000000000001",
        "a00000000000000000000002",
        "a00000000000000000000003",
        "a00000000000000000000004",
        "a00000000000000000000005",
        "a00000000000000000000008",
    ] {
        manual.quests.insert(
            id.into(),
            ManualQuest { state: Some("active".into()), ..Default::default() },
        );
    }

    // Jaeger stands at LL1 / 0.58 rep: the LL2 gap is 0.02, so the mover's
    // +0.05 reward genuinely crosses it (v2.10 why lines check the gap).
    manual.trader_state.insert(
        "Jaeger".to_string(),
        TraderState { ll: Some(1), rep: Some(0.58), captured_utc: None },
    );

    // Rep ON (Jaeger auto-ON default)
    let snap_on = build_snapshot_with_anchors(&[], &manual, &meta, &Cursor::default(), &anchors);
    let qs_on = snap_on["quests"].as_array().unwrap();
    let ordered_names_on: Vec<&str> = qs_on
        .iter()
        .map(|q| q["name"].as_str().unwrap())
        .collect();
    let lev_of = |qs: &[Value], nm: &str| -> f64 {
        qs.iter().find(|q| q["name"] == nm).unwrap()["leverage"].as_f64().unwrap()
    };
    assert_eq!(
        ordered_names_on,
        vec![
            "Trader Rep Mover",
            "Direct Ammo Unlock",
            "Seasonal Case Lv15 Chain",
            "Seasonal Case Lv20 Chain",
            "Med Case 2 Steps",
            "Fan-Out Root",
        ],
        "unexpected rep-on ordering: {:?}",
        qs_on
            .iter()
            .map(|q| (q["name"].as_str(), q["leverage"].as_f64(), q["why"].as_str()))
            .collect::<Vec<_>>()
    );
    assert!((lev_of(qs_on, "Trader Rep Mover") - 92.0).abs() < 0.2);
    assert!((lev_of(qs_on, "Direct Ammo Unlock") - 85.0).abs() < 0.2);
    assert!((lev_of(qs_on, "Seasonal Case Lv15 Chain") - 74.8).abs() < 0.2);
    assert!((lev_of(qs_on, "Seasonal Case Lv20 Chain") - 52.5).abs() < 0.2);
    assert!((lev_of(qs_on, "Med Case 2 Steps") - 40.1).abs() < 0.2);
    assert!(lev_of(qs_on, "Fan-Out Root") < 10.0);

    // Check why lines
    let why_of = |qs: &[Value], nm: &str| -> String {
        qs.iter().find(|q| q["name"] == nm).unwrap()["why"].as_str().unwrap().to_string()
    };
    assert_eq!(why_of(qs_on, "Trader Rep Mover"), "+0.05 Jaeger rep · crosses LL2 threshold");
    assert_eq!(why_of(qs_on, "Direct Ammo Unlock"), "Directly unlocks 5.56 M855A1");
    assert_eq!(why_of(qs_on, "Seasonal Case Lv15 Chain"), "1 quest from UNTAR Ammo Case");
    assert_eq!(why_of(qs_on, "Seasonal Case Lv20 Chain"), "1 quest from UNTAR Medicine Case");
    assert_eq!(why_of(qs_on, "Med Case 2 Steps"), "2 quests from Medicine Case");
    assert_eq!(qs_on.iter().find(|q| q["name"] == "Fan-Out Root").unwrap()["unlocks"], 5);

    // Rep OFF: Trader Rep Mover MUST drop BELOW Direct Ammo Unlock.
    manual.need_rep.insert("Jaeger".to_string(), false);
    let snap_off = build_snapshot_with_anchors(&[], &manual, &meta, &Cursor::default(), &anchors);
    let qs_off = snap_off["quests"].as_array().unwrap();
    assert!(
        lev_of(qs_off, "Trader Rep Mover") < lev_of(qs_off, "Direct Ammo Unlock"),
        "rep-off should drop Trader Rep Mover ({}) below Direct Ammo Unlock ({})",
        lev_of(qs_off, "Trader Rep Mover"),
        lev_of(qs_off, "Direct Ammo Unlock")
    );
    assert!((lev_of(qs_off, "Trader Rep Mover") - 17.3).abs() < 0.2);
    assert_eq!(why_of(qs_off, "Trader Rep Mover"), "Near Jaeger LL2 threshold");

    // Gap NOT covered: at 0.40 rep the gap is 0.20 and the +0.05 reward only
    // cuts it to 0.15 — the why must say so, not claim a crossing (v2.10).
    let mut manual_gap = manual.clone();
    manual_gap.need_rep.remove("Jaeger");
    manual_gap.trader_state.insert(
        "Jaeger".to_string(),
        TraderState { ll: Some(1), rep: Some(0.40), captured_utc: None },
    );
    let snap_gap = build_snapshot_with_anchors(&[], &manual_gap, &meta, &Cursor::default(), &anchors);
    let qs_gap = snap_gap["quests"].as_array().unwrap();
    assert_eq!(why_of(qs_gap, "Trader Rep Mover"), "+0.05 Jaeger rep · LL2 gap 0.20 → 0.15");
}

#[test]
fn v13_time_gated_unmapped_seasonal_and_blocked_split() {
    use eft_hq::meta::Meta;
    use eft_hq::parser::Event;
    use eft_hq::scoring::Anchors;
    use eft_hq::state::{build_snapshot_with_anchors, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v13-flags");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 2,
        "quests": {
            "b00000000000000000000001": {
                "name": "Timed Op",
                "map": "Customs",
                "objectives": ["Mark the vehicle on Customs"],
                "requires": []
            },
            "b00000000000000000000002": {
                "name": "Key Gated",
                "map": "Customs",
                "keys": ["Dorm room 206 key"],
                "objectives": ["Obtain the water in dorms 206 on Customs"],
                "requires": []
            },
            "b00000000000000000000003": {
                "name": "Level Gated",
                "map": "Reserve",
                "min_level": 30,
                "objectives": ["Visit command bunker on Reserve"],
                "requires": []
            },
            "b00000000000000000000004": {
                "name": "No Anchor Fan",
                "map": "Woods",
                "objectives": ["Mark the crate on Woods"],
                "requires": []
            },
            "b00000000000000000000005": {
                "name": "Plain Child",
                "requires": ["b00000000000000000000004"]
            }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    let mut anchors = Anchors::embedded_default();
    anchors.time_gated.insert("timed-op".to_string());
    let meta = Meta::load(&data);

    let mut manual = Manual::default();
    manual.level = Some(16);
    manual.quests.insert(
        "b00000000000000000000001".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );
    manual.quests.insert(
        "b00000000000000000000002".into(),
        ManualQuest { state: Some("active".into()), tstate: Some("blocked".into()), ..Default::default() },
    );
    manual.quests.insert(
        "b00000000000000000000003".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );
    manual.quests.insert(
        "b00000000000000000000004".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );
    // Unmapped seasonal quest from logs (6b* not in meta/overrides)
    let events = vec![Event {
        id: "unm1".into(),
        v: 1,
        ts: 1700000000,
        kind: "quest.started".into(),
        session: Some("S1".into()),
        data: json!({"quest": "6b9999999999999999999999", "trader": "5935c25fb3acc3127c3d8cd9"}),
    }];

    let snap = build_snapshot_with_anchors(&events, &manual, &meta, &Cursor::default(), &anchors);
    let qs = snap["quests"].as_array().unwrap();

    // time_gated adds +12 and sets flag
    let timed = qs.iter().find(|q| q["name"] == "Timed Op").unwrap();
    assert_eq!(timed["time_gated"], true);
    assert_eq!(timed["leverage"], 12.0);

    // WS6: active quests NEVER emit blocked_kind regardless of tstate or min_level.
    let soft = qs.iter().find(|q| q["name"] == "Key Gated").unwrap();
    assert_eq!(soft["state"], "active");
    assert!(soft.get("blocked_kind").is_none());
    assert!(soft.get("blocked_keys").is_none());

    let hard = qs.iter().find(|q| q["name"] == "Level Gated").unwrap();
    assert_eq!(hard["state"], "active");
    assert!(hard.get("blocked_kind").is_none());

    // classify_blocked still classifies not-yet-started quests as soft/hard.
    let (bk_soft, bkeys) = eft_hq::scoring::classify_blocked(
        16,
        None,
        &[],
        &std::collections::HashMap::new(),
        Some("blocked"),
        &["Dorm room 206 key".to_string()],
    );
    assert_eq!(bk_soft, Some("soft"));
    assert_eq!(bkeys, vec!["Dorm room 206 key"]);
    let (bk_hard, _) = eft_hq::scoring::classify_blocked(
        16,
        Some(30),
        &[],
        &std::collections::HashMap::new(),
        None,
        &[],
    );
    assert_eq!(bk_hard, Some("hard"));

    // no anchor fallback text
    let fan = qs.iter().find(|q| q["name"] == "No Anchor Fan").unwrap();
    assert_eq!(fan["why"], "Unlocks Plain Child");
    assert_eq!(fan["unlocks"], 1);

    // unmapped seasonal excluded from leverage ranking (null, sorted after ranked active quests)
    let unmapped = qs.iter().find(|q| q["id"] == "6b9999999999999999999999").unwrap();
    assert_eq!(unmapped["unmapped_seasonal"], true);
    assert!(unmapped["leverage"].is_null());
    assert_eq!(qs.last().unwrap()["id"], "6b9999999999999999999999");
}

#[test]
fn v13_patch_manual_need_rep_persistence_and_reset() {
    let root = tmpdir("v13-need-rep-server");
    let logs = root.join("logs");
    let data = root.join("data");
    copy_dir(&fixture_logs(), &logs);
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);

    let port = 47993u16;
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

    let deadline = Instant::now() + Duration::from_secs(15);
    let initial_body = loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/snapshot", None)) {
            Ok((200, b)) => break b,
            _ => {
                assert!(Instant::now() < deadline, "server did not come up");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    };
    let snap0: Value = serde_json::from_str(&initial_body).unwrap();
    let toggle_for = |s: &Value, trader: &str| -> Value {
        s["rep_toggles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["trader"] == trader)
            .unwrap()
            .clone()
    };
    // At L16: Jaeger auto ON (always on + L17), Prapor auto OFF (L21).
    assert_eq!(toggle_for(&snap0, "Jaeger")["auto_default"], true);
    assert_eq!(toggle_for(&snap0, "Jaeger")["need_rep"], true);
    assert_eq!(toggle_for(&snap0, "Prapor")["auto_default"], false);
    assert_eq!(toggle_for(&snap0, "Prapor")["need_rep"], false);

    // Toggle Jaeger OFF and Prapor ON without passing `key`.
    let (status, body) = http(
        port,
        "PATCH",
        "/api/manual",
        Some(r#"{"need_rep":{"Jaeger":false,"Prapor":true}}"#),
    );
    assert_eq!(status, 200);
    let snap1: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(toggle_for(&snap1, "Jaeger")["need_rep"], false);
    assert_eq!(toggle_for(&snap1, "Jaeger")["override"], false);
    assert_eq!(toggle_for(&snap1, "Prapor")["need_rep"], true);
    assert_eq!(toggle_for(&snap1, "Prapor")["override"], true);

    // Persisted in manual.json
    let reloaded = eft_hq::state::load_manual(&data);
    assert_eq!(reloaded.need_rep.get("Jaeger"), Some(&false));
    assert_eq!(reloaded.need_rep.get("Prapor"), Some(&true));

    // Invalid payload rejected
    let (status, _) = http(port, "PATCH", "/api/manual", Some(r#"{"need_rep":{"Jaeger":"yes"}}"#));
    assert_eq!(status, 400);

    // Reset Jaeger to auto_default via null
    let (status, body) = http(port, "PATCH", "/api/manual", Some(r#"{"need_rep":{"Jaeger":null}}"#));
    assert_eq!(status, 200);
    let snap2: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(toggle_for(&snap2, "Jaeger")["need_rep"], true);
    assert!(toggle_for(&snap2, "Jaeger")["override"].is_null());
}

#[test]
fn v13_dedupe_seed_slug_into_hex_log_quest() {
    use eft_hq::meta::Meta;
    use eft_hq::parser::Event;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v13-dedupe");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 2,
        "quests": {
            "5967733e86f774602332fc84": {
                "name": "Shortage",
                "trader": "Therapist",
                "requires": []
            }
        },
        "items": {},
        "traders": {
            "54cb57776803fa99248b456e": "Therapist",
            "5ac3b934156ae10c4430e83c": "Ragman",
            "5935c25fb3acc3127c3d8cd9": "Peacekeeper"
        },
        "crafts": []
    });
    let overrides_json = json!({
        "daily_templates": [],
        "quests": {
            "6b2a19f833ebb1d9dee77c29": {
                "name": "Shortage [WINTER DROPS 2027]",
                "trader": "Ragman",
                "objectives": ["Hand over 7 backpacks"]
            },
            "6b13eec0a832ab56bd9466c3": {
                "name": "Rerouting…",
                "trader": "Peacekeeper",
                "map": "Woods"
            }
        },
        "traders": {}
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    fs::write(data.join("season_overrides.json"), serde_json::to_vec(&overrides_json).unwrap()).unwrap();
    let meta = Meta::load(&data);

    let ev = |id: &str, ts: i64, kind: &str, data: Value| Event {
        id: id.into(),
        v: 1,
        ts,
        kind: kind.into(),
        session: Some("S1".into()),
        data,
    };
    let events = vec![
        ev("e1", 1798327886, "quest.finished", json!({"quest": "5967733e86f774602332fc84", "trader": "54cb57776803fa99248b456e"})),
        ev("e2", 1798396668, "quest.started", json!({"quest": "6b2a19f833ebb1d9dee77c29", "trader": "5ac3b934156ae10c4430e83c"})),
        ev("e3", 1798431886, "quest.started", json!({"quest": "6b13eec0a832ab56bd9466c3", "trader": "5935c25fb3acc3127c3d8cd9"})),
    ];

    let mut manual = Manual::default();
    manual.quests.insert(
        "shortage".into(),
        ManualQuest {
            name: Some("Shortage".into()),
            state: Some("active".into()),
            pct: Some(71),
            source: Some("seed".into()),
            updated_utc: Some("2026-12-28T15:00:00Z".into()),
            ..Default::default()
        },
    );
    manual.quests.insert(
        "rerouting".into(),
        ManualQuest {
            name: Some("Rerouting...".into()),
            state: Some("completed".into()),
            pct: Some(42),
            note: Some("Intel in SUV".into()),
            source: Some("seed".into()),
            updated_utc: Some("2026-12-28T15:00:00Z".into()),
            ..Default::default()
        },
    );

    let snap = build_snapshot(&events, &manual, &meta, &Cursor::default());
    let qs = snap["quests"].as_array().unwrap();
    // Exactly 3 hex quests — no standalone slug duplicates!
    assert_eq!(qs.len(), 3, "unexpected quest list: {:?}", qs);

    // Therapist Shortage absorbed seed slug; log completed state wins over newer seed active.
    let th_short = qs.iter().find(|q| q["key"] == "5967733e86f774602332fc84").unwrap();
    assert_eq!(th_short["state"], "completed");
    assert_eq!(th_short["source"], "log");
    assert_eq!(th_short["pct"], 100);

    // Ragman Shortage [WINTER DROPS 2027] was NOT merged with plain Shortage.
    let rg_short = qs.iter().find(|q| q["key"] == "6b2a19f833ebb1d9dee77c29").unwrap();
    assert_eq!(rg_short["state"], "active");
    assert!(rg_short["pct"].is_null());

    // Rerouting absorbed seed slug (… vs ...); log active state wins, seed note + pct kept.
    let rr = qs.iter().find(|q| q["key"] == "6b13eec0a832ab56bd9466c3").unwrap();
    assert_eq!(rr["state"], "active");
    assert_eq!(rr["source"], "log");
    assert_eq!(rr["pct"], 42);
    assert_eq!(rr["note"], "Intel in SUV");
}

#[test]
fn v15_no_side_emitted_and_raid_duration_never_borrows() {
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

    // Parser must never emit `side` on raid.started even when GameStarting precedes GameStarted.
    let raw_app = "2099-02-01 10:00:00.000|1.4.0.0.1|Debug|application|TRACE-NetworkGameCreate profileStatus: 'Location: bigmap, shortId: ABC123'\n\
                   2099-02-01 10:00:10.000|1.4.0.0.1|Info|application|GameStarting:1.0 real:1.0\n\
                   2099-02-01 10:00:25.000|1.4.0.0.1|Info|application|GameStarted:2.0 real:2.0\n";
    let mut pending = eft_hq::parser::PendingRaid::default();
    let mut seen = std::collections::HashSet::new();
    let parsed = eft_hq::parser::parse_application("s", "app", 0, raw_app.as_bytes(), 0, &mut pending, &mut seen);
    assert_eq!(parsed.events.len(), 1);
    assert!(parsed.events[0].data.get("side").is_none(), "parser must not emit side");
    assert!(parsed.events[0].data.get("inferred").is_none(), "parser must not emit inferred");

    // Raids lacking disconnects/match_overs must get duration_s = null instead of borrowing
    // from a later raid's connect/disconnect, another session, or a >1h orphaned match_over.
    let events = vec![
        // Session S1: Raid 1 lacks disconnect; Raid 2 connects & disconnects normally.
        ev("s1_r1", "S1", 1000, "raid.started", json!({"map": "Ground Zero"})),
        // Orphaned match_over AFTER Raid 2's net.connect must NOT be stolen by Raid 1.
        ev("s1_c2", "S1", 2000, "net.connect", json!({})),
        ev("s1_r2", "S1", 2100, "raid.started", json!({"map": "Customs", "short_id": "R2"})),
        ev("s1_dc2", "S1", 2800, "net.disconnect", json!({})),
        // Session S2: single raid with no end signal at all; Session S3 has an end signal.
        ev("s2_r1", "S2", 3000, "raid.started", json!({"map": "Woods", "short_id": "W1"})),
        ev("s3_mo", "S3", 3600, "raid.match_over", json!({})),
        // Session S4: single raid whose only match_over is 90m later (>1h cap) -> null.
        ev("s4_r1", "S4", 10000, "raid.started", json!({"map": "Shoreline", "short_id": "SH1"})),
        ev("s4_mo", "S4", 10000 + 5400, "raid.match_over", json!({})),
        // Session S5: reconnect mid-raid with net.connect between disconnect and reconnect still pairs.
        ev("s5_c1", "S5", 20000, "net.connect", json!({})),
        ev("s5_r1", "S5", 20100, "raid.started", json!({"map": "Reserve", "short_id": "RE1"})),
        ev("s5_dc1", "S5", 20300, "net.disconnect", json!({})),
        ev("s5_c2", "S5", 20350, "net.connect", json!({})),
        ev("s5_rc", "S5", 20400, "raid.reconnected", json!({"short_id": "RE1"})),
        ev("s5_dc2", "S5", 21000, "net.disconnect", json!({})),
        // Session S6: raid 1 has NO end signal, followed by an orphaned disconnect right after raid 2's net.connect
        ev("s6_r1", "S6", 30000, "raid.started", json!({"map": "Interchange", "short_id": "IN1"})),
        ev("s6_c2", "S6", 31000, "net.connect", json!({})),
        ev("s6_dc_orphan", "S6", 31050, "net.disconnect", json!({})),
        ev("s6_r2", "S6", 31100, "raid.started", json!({"map": "Factory", "short_id": "FA1"})),
    ];

    let snap = build_snapshot(&events, &Manual::default(), &Meta::default(), &Cursor::default());
    let raids = snap["raids"].as_array().unwrap();
    assert_eq!(snap["health"]["raids_parsed"], 7);
    assert!(raids.iter().all(|r| r.get("side").is_none()), "snapshot raids must not emit side");
    let dur = |map: &str| raids.iter().find(|r| r["map"] == map).unwrap()["duration_s"].clone();
    assert_eq!(dur("Ground Zero"), Value::Null);
    assert_eq!(dur("Customs"), json!(700));
    assert_eq!(dur("Woods"), Value::Null);
    assert_eq!(dur("Shoreline"), Value::Null);
    assert_eq!(dur("Reserve"), json!(900));
    assert_eq!(dur("Interchange"), Value::Null);
    assert_eq!(dur("Factory"), Value::Null);
}

#[test]
fn v15_item_index_stacks_needs_and_includes_safe_to_sell() {
    use eft_hq::meta::Meta;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v15-items");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 2,
        "quests": {
            "111111111111111111111111": {
                "name": "Dressed to Kill",
                "trader": "Ragman",
                "fir_items": [{ "item": "aaaaaaaaaaaaaaaaaaaaaaaa", "name": "Ushanka", "count": 2 }],
                "requires": []
            },
            "222222222222222222222222": {
                "name": "Fall Ailment",
                "trader": "Therapist",
                "fir_items": [{ "item": "aaaaaaaaaaaaaaaaaaaaaaaa", "name": "Ushanka", "count": 3 }],
                "requires": []
            }
        },
        "items": {
            "aaaaaaaaaaaaaaaaaaaaaaaa": "Ushanka",
            "bbbbbbbbbbbbbbbbbbbbbbbb": "Bolts",
            "cccccccccccccccccccccccc": "Mystery Trinket",
            "dddddddddddddddddddddddd": "Custom Hat"
        },
        "item_icons": {
            "aaaaaaaaaaaaaaaaaaaaaaaa": "https://assets.tarkov.dev/aaaaaaaaaaaaaaaaaaaaaaaa-icon.webp",
            "bbbbbbbbbbbbbbbbbbbbbbbb": "https://assets.tarkov.dev/bbbbbbbbbbbbbbbbbbbbbbbb-icon.webp",
            "dddddddddddddddddddddddd": "https://assets.tarkov.dev/custom-hat-icon.webp"
        },
        "traders": {},
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    let meta = Meta::load(&data);

    let mut manual = Manual::default();
    manual.quests.insert(
        "111111111111111111111111".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );
    manual.quests.insert(
        "222222222222222222222222".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );

    let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
    assert_eq!(snap["item_icon_base"], "https://assets.tarkov.dev/");
    let idx = snap["item_index"].as_array().unwrap();
    assert_eq!(idx.len(), 4);

    // Safe-to-sell item with standard icon is compact [id, name]
    let bolts = idx.iter().find(|r| r[1] == "Bolts").unwrap();
    assert_eq!(bolts.as_array().unwrap().len(), 2);

    // Item with missing icon emits empty string ""
    let mystery = idx.iter().find(|r| r[1] == "Mystery Trinket").unwrap();
    assert_eq!(mystery[2], "");

    // Item with non-standard icon emits explicit URL
    let custom = idx.iter().find(|r| r[1] == "Custom Hat").unwrap();
    assert_eq!(custom[2], "https://assets.tarkov.dev/custom-hat-icon.webp");

    // Ushanka stacks both quests into needs[] with null default icon marker
    let ushanka = idx.iter().find(|r| r[1] == "Ushanka").unwrap();
    assert!(ushanka[2].is_null());
    let needs = ushanka[3].as_array().unwrap();
    assert_eq!(needs.len(), 2);
    assert_eq!(needs[0]["quest"], "Dressed to Kill");
    assert_eq!(needs[0]["count"], 2);
    assert_eq!(needs[1]["quest"], "Fall Ailment");
    assert_eq!(needs[1]["count"], 3);
}

#[test]
fn v15_ready_to_turn_in_seasonal_and_tiebreak() {
    use eft_hq::meta::Meta;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v15-turnin");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 2,
        "quests": {
            "111111111111111111111111": { "name": "Alpha", "requires": [] },
            "222222222222222222222222": { "name": "Bravo", "requires": [] },
            "333333333333333333333333": { "name": "Bravo Child", "requires": ["222222222222222222222222"] },
            "444444444444444444444444": { "name": "Done Quest", "requires": [] }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    let overrides_json = json!({
        "daily_templates": [],
        "quests": {
            "555555555555555555555555": { "name": "Seasonal Event", "objectives": ["Hand over 1 thing"] }
        },
        "traders": {}
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    fs::write(data.join("season_overrides.json"), serde_json::to_vec(&overrides_json).unwrap()).unwrap();
    let meta = Meta::load(&data);

    let mut manual = Manual::default();
    // (a) manual "turnin" state
    manual.quests.insert(
        "111111111111111111111111".into(),
        ManualQuest { state: Some("active".into()), tstate: Some("turnin".into()), ..Default::default() },
    );
    // (b) explicit active with tracked progress complete (pct=100)
    manual.quests.insert(
        "222222222222222222222222".into(),
        ManualQuest { state: Some("active".into()), pct: Some(100), ..Default::default() },
    );
    // completed quest is NOT ready_to_turn_in
    manual.quests.insert(
        "444444444444444444444444".into(),
        ManualQuest { state: Some("completed".into()), pct: Some(100), ..Default::default() },
    );
    // seasonal quest (from season_overrides only)
    manual.quests.insert(
        "555555555555555555555555".into(),
        ManualQuest { state: Some("active".into()), ..Default::default() },
    );

    let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
    let qs = snap["quests"].as_array().unwrap();
    let find_q = |name: &str| qs.iter().find(|q| q["name"] == name).unwrap();

    assert_eq!(find_q("Alpha")["ready_to_turn_in"], true);
    assert_eq!(find_q("Bravo")["state"], "active");
    assert_eq!(find_q("Bravo")["ready_to_turn_in"], true);
    assert_eq!(find_q("Done Quest")["ready_to_turn_in"], false);
    assert_eq!(find_q("Seasonal Event")["is_seasonal"], true);
    assert!(find_q("Alpha").get("is_seasonal").is_none());

    // Tie-break at equal leverage: Bravo (unlocks=1) must precede Alpha (unlocks=0).
    let bravo_idx = qs.iter().position(|q| q["name"] == "Bravo").unwrap();
    let alpha_idx = qs.iter().position(|q| q["name"] == "Alpha").unwrap();
    assert!(bravo_idx < alpha_idx, "expected Bravo (unlocks=1) before Alpha (unlocks=0) on LEV tie");
}

#[test]
fn v15_patch_manual_preserves_meta_name_and_heals_hex_manual_name() {
    use eft_hq::meta::Meta;
    use eft_hq::parser::Event;
    use eft_hq::state::{build_snapshot, Cursor, Manual, ManualQuest};
    use serde_json::json;

    // 1. Existing manual.json entry with name == hex key must heal to meta name.
    let root = tmpdir("v15-hexheal");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let qid = "59c9392986f7742f6923add2";
    let meta_json = json!({
        "version": 2,
        "quests": {
            qid: { "name": "Aid Stations", "trader": "Therapist", "requires": [] }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    let meta = Meta::load(&data);
    let mut manual = Manual::default();
    manual.quests.insert(
        qid.into(),
        ManualQuest {
            name: Some(qid.into()),
            tstate: Some("turnin".into()),
            updated_utc: Some("2026-12-28T20:00:00Z".into()),
            ..Default::default()
        },
    );
    let events = vec![Event {
        id: "e1".into(),
        v: 1,
        ts: 1798480000,
        kind: "quest.started".into(),
        session: Some("S1".into()),
        data: json!({"quest": qid}),
    }];
    let snap = build_snapshot(&events, &manual, &meta, &Cursor::default());
    let q = snap["quests"].as_array().unwrap().iter().find(|x| x["key"] == qid).unwrap();
    assert_eq!(q["name"], "Aid Stations");
    assert_eq!(q["tstate"], "turnin");
    assert_eq!(q["ready_to_turn_in"], true);
    assert!(q.get("unidentified").is_none());

    // 2. PATCH /api/manual on a fresh log quest must NOT persist raw hex key as manual.name.
    let port = 47995u16;
    let logs = root.join("logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(data.join("manual.json"), serde_json::to_vec(&Manual::default()).unwrap()).unwrap();
    fs::write(
        data.join("events.ndjson"),
        format!("{}\n", serde_json::to_string(&events[0]).unwrap()),
    )
    .unwrap();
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

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/snapshot", None)) {
            Ok(_) => break,
            Err(_) => {
                assert!(Instant::now() < deadline, "server did not come up");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
    let body = format!(r#"{{"key":"{}","tstate":"turnin"}}"#, qid);
    let (status, resp) = http(port, "PATCH", "/api/manual", Some(&body));
    assert_eq!(status, 200);
    let patched_snap: Value = serde_json::from_str(&resp).unwrap();
    let pq = patched_snap["quests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["key"] == qid)
        .unwrap();
    assert_eq!(pq["name"], "Aid Stations");
    assert_eq!(pq["tstate"], "turnin");
    assert_eq!(pq["ready_to_turn_in"], true);
    assert!(pq.get("unidentified").is_none());

    let saved_manual: Value = serde_json::from_slice(&fs::read(data.join("manual.json")).unwrap()).unwrap();
    assert!(
        saved_manual["quests"][qid]["name"].is_null(),
        "PATCH /api/manual must not persist raw hex key as name, got: {:?}",
        saved_manual["quests"][qid]["name"]
    );
}

#[test]
fn v16_need_rep_auto_rule_v2_fixture_and_edge_cases() {
    use eft_hq::meta::Meta;
    use eft_hq::scoring::{compute_rep_toggles_with_state, Anchors};
    use eft_hq::state::{build_snapshot, Cursor, Manual, TraderState};
    use serde_json::json;
    use std::collections::BTreeMap;

    let root = tmpdir("v16-rep-v2");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 2,
        "quests": {},
        "items": {},
        "traders": {
            "54cb50c76803fa8b248b4571": "Prapor",
            "54cb57776803fa99248b456e": "Therapist",
            "579dc571d53a0658a154fbec": "Fence",
            "58330581ace78e27b8b10cee": "Skier",
            "5935c25fb3acc3127c3d8cd9": "Peacekeeper",
            "5a7c2eca46aef81a7ca2145d": "Mechanic",
            "5ac3b934156ae10c4430e83c": "Ragman",
            "5c0647fdd443bc2504c2d371": "Jaeger",
            "6617beeaa9cfa777ca915b7c": "Ref"
        },
        "trader_levels": {
            "54cb50c76803fa8b248b4571": [
                {"level": 1, "min_level": 0, "min_rep": 0.0},
                {"level": 2, "min_level": 6, "min_rep": 0.7},
                {"level": 3, "min_level": 21, "min_rep": 2.7},
                {"level": 4, "min_level": 36, "min_rep": 7.9}
            ],
            "54cb57776803fa99248b456e": [
                {"level": 1, "min_level": 0, "min_rep": 0.0},
                {"level": 2, "min_level": 5, "min_rep": 0.6},
                {"level": 3, "min_level": 18, "min_rep": 2.1},
                {"level": 4, "min_level": 37, "min_rep": 5.8}
            ],
            "579dc571d53a0658a154fbec": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 1, "min_rep": 6.0}
            ],
            "58330581ace78e27b8b10cee": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 7, "min_rep": 0.6},
                {"level": 3, "min_level": 22, "min_rep": 2.1},
                {"level": 4, "min_level": 38, "min_rep": 5.8}
            ],
            "5935c25fb3acc3127c3d8cd9": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 8, "min_rep": 0.5},
                {"level": 3, "min_level": 19, "min_rep": 2.2},
                {"level": 4, "min_level": 37, "min_rep": 6.0}
            ],
            "5a7c2eca46aef81a7ca2145d": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 12, "min_rep": 0.6},
                {"level": 3, "min_level": 26, "min_rep": 2.3},
                {"level": 4, "min_level": 40, "min_rep": 7.6}
            ],
            "5ac3b934156ae10c4430e83c": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 12, "min_rep": 0.5},
                {"level": 3, "min_level": 27, "min_rep": 2.0},
                {"level": 4, "min_level": 42, "min_rep": 6.5}
            ],
            "5c0647fdd443bc2504c2d371": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 9, "min_rep": 0.6},
                {"level": 3, "min_level": 17, "min_rep": 2.1},
                {"level": 4, "min_level": 33, "min_rep": 7.3}
            ],
            "6617beeaa9cfa777ca915b7c": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 15, "min_rep": 0.25},
                {"level": 3, "min_level": 25, "min_rep": 0.5},
                {"level": 4, "min_level": 35, "min_rep": 1.2}
            ]
        },
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    let meta = Meta::load(&data);
    let anchors = Anchors::embedded_default();

    let mut manual = Manual {
        level: Some(17),
        ..Default::default()
    };
    let set = |m: &mut Manual, t: &str, ll: i64, rep: f64| {
        m.trader_state.insert(
            t.into(),
            TraderState {
                ll: Some(ll),
                rep: Some(rep),
                captured_utc: None,
            },
        );
    };
    set(&mut manual, "Prapor", 2, 0.70);
    set(&mut manual, "Therapist", 2, 0.60);
    set(&mut manual, "Fence", 1, 0.27); // must not crash
    set(&mut manual, "Skier", 1, 0.20);
    set(&mut manual, "Peacekeeper", 1, 0.40);
    set(&mut manual, "Mechanic", 2, 0.60);
    set(&mut manual, "Ragman", 2, 0.95);
    set(&mut manual, "Jaeger", 2, 0.70);

    let snap = build_snapshot(&[], &manual, &meta, &Cursor::default());
    let toggles = snap["rep_toggles"].as_array().unwrap();
    let find_t = |name: &str| toggles.iter().find(|t| t["trader"] == name).unwrap();

    let on_set: std::collections::BTreeSet<&str> = toggles
        .iter()
        .filter(|t| t["auto_default"] == true)
        .map(|t| t["trader"].as_str().unwrap())
        .collect();
    let expected: std::collections::BTreeSet<&str> = ["Therapist", "Peacekeeper", "Jaeger", "Skier"]
        .into_iter()
        .collect();
    assert_eq!(on_set, expected, "unexpected auto ON set: {:?}", on_set);

    // Exact resolved fields per fixture trader
    assert_eq!(find_t("Prapor")["next_ll"], 3);
    assert_eq!(find_t("Prapor")["level_gap"], 4);
    assert_eq!(find_t("Prapor")["rep_gap"], 2.0);
    assert_eq!(find_t("Prapor")["binding_gap"], "rep");
    assert!(find_t("Prapor")["auto_reason"].is_null());

    assert_eq!(find_t("Therapist")["next_ll"], 3);
    assert_eq!(find_t("Therapist")["level_gap"], 1);
    assert_eq!(find_t("Therapist")["rep_gap"], 1.5);
    assert_eq!(find_t("Therapist")["binding_gap"], "rep");
    assert_eq!(find_t("Therapist")["auto_reason"], "level");

    assert_eq!(find_t("Skier")["next_ll"], 2);
    assert_eq!(find_t("Skier")["level_gap"], -10);
    assert_eq!(find_t("Skier")["rep_gap"], 0.4);
    assert_eq!(find_t("Skier")["binding_gap"], "rep");
    assert_eq!(find_t("Skier")["auto_reason"], "rep");

    assert_eq!(find_t("Peacekeeper")["next_ll"], 2);
    assert_eq!(find_t("Peacekeeper")["level_gap"], -9);
    assert_eq!(find_t("Peacekeeper")["rep_gap"], 0.1);
    assert_eq!(find_t("Peacekeeper")["binding_gap"], "rep");
    assert_eq!(find_t("Peacekeeper")["auto_reason"], "rep");

    assert_eq!(find_t("Mechanic")["next_ll"], 3);
    assert_eq!(find_t("Mechanic")["level_gap"], 9);
    assert_eq!(find_t("Mechanic")["rep_gap"], 1.7);
    assert_eq!(find_t("Mechanic")["auto_default"], false);

    assert_eq!(find_t("Ragman")["next_ll"], 3);
    assert_eq!(find_t("Ragman")["level_gap"], 10);
    assert_eq!(find_t("Ragman")["rep_gap"], 1.05);
    assert_eq!(find_t("Ragman")["auto_default"], false);

    assert_eq!(find_t("Jaeger")["next_ll"], 3);
    assert_eq!(find_t("Jaeger")["auto_default"], true);
    assert_eq!(find_t("Jaeger")["auto_reason"], "jaeger");

    // Ref has no trader_state -> falls back to old rule (LL3 at L25, gap 8 -> OFF)
    assert_eq!(find_t("Ref")["has_trader_state"], false);
    assert_eq!(find_t("Ref")["next_ll"], 3);
    assert!(find_t("Ref")["binding_gap"].is_null());
    assert_eq!(find_t("Ref")["auto_default"], false);

    // Edge cases: rep=None (level gate only) and ll=4 (no LL5 -> fallback)
    let mut ts_edge = BTreeMap::new();
    ts_edge.insert("Prapor".into(), TraderState { ll: Some(2), rep: None, captured_utc: None });
    ts_edge.insert("Mechanic".into(), TraderState { ll: Some(4), rep: Some(7.6), captured_utc: None });
    let edge = compute_rep_toggles_with_state(17, &BTreeMap::new(), &ts_edge, &meta, &anchors);
    let pr = edge.iter().find(|t| t.trader == "Prapor").unwrap();
    assert!(pr.has_trader_state);
    assert!(pr.rep_gap.is_none());
    assert_eq!(pr.binding_gap.as_deref(), Some("level"));
    assert!(!pr.auto_default);
    let me = edge.iter().find(|t| t.trader == "Mechanic").unwrap();
    assert!(!me.has_trader_state);

    // Exact 0.50 rep boundary (floating-point safe) turns ON
    let mut ts_bnd = BTreeMap::new();
    ts_bnd.insert("Ragman".into(), TraderState { ll: Some(2), rep: Some(1.50), captured_utc: None });
    let bnd = compute_rep_toggles_with_state(17, &BTreeMap::new(), &ts_bnd, &meta, &anchors);
    let rg = bnd.iter().find(|t| t.trader == "Ragman").unwrap();
    assert_eq!(rg.rep_gap, Some(0.5));
    assert!(rg.auto_default);
    assert_eq!(rg.auto_reason.as_deref(), Some("rep"));
}

#[test]
fn v16_patch_manual_trader_state_and_override_precedence() {
    use eft_hq::state::Manual;
    use serde_json::json;

    let root = tmpdir("v16-patch");
    let logs = root.join("logs");
    let data = root.join("data");
    fs::create_dir_all(&logs).unwrap();
    fs::create_dir_all(&data).unwrap();
    let meta_json = json!({
        "version": 2,
        "quests": {},
        "items": {},
        "traders": {
            "58330581ace78e27b8b10cee": "Skier",
            "579dc571d53a0658a154fbec": "Fence"
        },
        "trader_levels": {
            "58330581ace78e27b8b10cee": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 7, "min_rep": 0.6},
                {"level": 3, "min_level": 22, "min_rep": 2.1},
                {"level": 4, "min_level": 38, "min_rep": 5.8}
            ],
            "579dc571d53a0658a154fbec": [
                {"level": 1, "min_level": 1, "min_rep": 0.0},
                {"level": 2, "min_level": 1, "min_rep": 6.0}
            ]
        },
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    fs::write(
        data.join("manual.json"),
        serde_json::to_vec(&Manual {
            level: Some(17),
            ..Default::default()
        })
        .unwrap(),
    )
    .unwrap();

    let port = 47994u16;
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

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/snapshot", None)) {
            Ok(_) => break,
            Err(_) => {
                assert!(Instant::now() < deadline, "server did not come up");
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }

    // 1. Set Skier ll=1, rep=0.20 (+ Fence to verify no crash)
    let (status, body) = http(
        port,
        "PATCH",
        "/api/manual",
        Some(r#"{"trader_state":{"Skier":{"ll":1,"rep":0.2},"Fence":{"ll":1,"rep":0.27}}}"#),
    );
    assert_eq!(status, 200);
    let snap: Value = serde_json::from_str(&body).unwrap();
    let skier = snap["rep_toggles"].as_array().unwrap().iter().find(|t| t["trader"] == "Skier").unwrap();
    assert_eq!(skier["has_trader_state"], true);
    assert_eq!(skier["next_ll"], 2);
    assert_eq!(skier["rep_gap"], 0.4);
    assert_eq!(skier["auto_default"], true);
    assert_eq!(skier["need_rep"], true);

    // 2. Partial update (rep only) preserves ll=1
    let (status, body) = http(port, "PATCH", "/api/manual", Some(r#"{"trader_state":{"skier":{"rep":0.35}}}"#));
    assert_eq!(status, 200);
    let snap: Value = serde_json::from_str(&body).unwrap();
    let skier = snap["rep_toggles"].as_array().unwrap().iter().find(|t| t["trader"] == "Skier").unwrap();
    assert_eq!(skier["current_ll"], 1);
    assert_eq!(skier["current_rep"], 0.35);
    assert_eq!(skier["rep_gap"], 0.25);

    // 3. Manual override OFF beats auto-v2 ON; reset (null) returns to auto-v2 ON
    let (status, body) = http(port, "PATCH", "/api/manual", Some(r#"{"need_rep":{"Skier":false}}"#));
    assert_eq!(status, 200);
    let snap: Value = serde_json::from_str(&body).unwrap();
    let skier = snap["rep_toggles"].as_array().unwrap().iter().find(|t| t["trader"] == "Skier").unwrap();
    assert_eq!(skier["auto_default"], true);
    assert_eq!(skier["need_rep"], false);
    assert_eq!(skier["override"], false);

    let (status, body) = http(port, "PATCH", "/api/manual", Some(r#"{"need_rep":{"Skier":null}}"#));
    assert_eq!(status, 200);
    let snap: Value = serde_json::from_str(&body).unwrap();
    let skier = snap["rep_toggles"].as_array().unwrap().iter().find(|t| t["trader"] == "Skier").unwrap();
    assert_eq!(skier["need_rep"], true);
    assert!(skier["override"].is_null());

    // 4. Clearing both ll and rep removes the trader_state entry cleanly
    let (status, body) = http(port, "PATCH", "/api/manual", Some(r#"{"trader_state":{"Skier":{"ll":null,"rep":null}}}"#));
    assert_eq!(status, 200);
    let snap: Value = serde_json::from_str(&body).unwrap();
    let skier = snap["rep_toggles"].as_array().unwrap().iter().find(|t| t["trader"] == "Skier").unwrap();
    assert_eq!(skier["has_trader_state"], false);
    let saved: Value = serde_json::from_slice(&fs::read(data.join("manual.json")).unwrap()).unwrap();
    assert!(saved["trader_state"].get("Skier").is_none());

    // 5. Invalid values rejected with 400
    let (status, _) = http(port, "PATCH", "/api/manual", Some(r#"{"trader_state":{"Skier":{"ll":99}}}"#));
    assert_eq!(status, 400);
    let (status, _) = http(port, "PATCH", "/api/manual", Some(r#"{"trader_state":{"Skier":{"rep":"bad"}}}"#));
    assert_eq!(status, 400);
}

#[test]
fn v18_packaged_manual_seed_is_empty() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/manual.json");
    let raw = fs::read_to_string(&path).expect("data/manual.json must exist");
    let v: Value = serde_json::from_str(&raw).expect("data/manual.json must be valid JSON");
    assert!(v["level"].is_null(), "packaged manual.json must not contain a level");
    assert!(
        v["level_updated_utc"].is_null(),
        "packaged manual.json must not contain level_updated_utc"
    );
    assert!(
        v["quests"].as_object().expect("quests object").is_empty(),
        "packaged manual.json must contain no quests"
    );
    assert!(
        v["notes"].as_array().expect("notes array").is_empty(),
        "packaged manual.json must contain no notes"
    );
    assert!(
        v["trader_state"]
            .as_object()
            .expect("trader_state object")
            .is_empty(),
        "packaged manual.json must have empty trader_state"
    );
    assert!(
        v["need_rep"].as_object().expect("need_rep object").is_empty(),
        "packaged manual.json must have empty need_rep"
    );
    let parsed: eft_hq::state::Manual =
        serde_json::from_str(&raw).expect("packaged manual.json must deserialize as Manual");
    assert!(parsed.quests.is_empty());
    assert!(parsed.trader_state.is_empty());
    assert!(parsed.notes.is_empty());
    assert!(parsed.level.is_none());
}

#[test]
fn v18_updater_protected_files_swap() {
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    let app_dir = tmpdir("v18-upd-protected");
    let data_dir = app_dir.join("data");
    fs::create_dir_all(&data_dir).unwrap();

    // Seed existing install mimicking launcher test fixtures + all 6 protected files.
    fs::write(app_dir.join("eft-hq.exe"), b"OLD-EXE").unwrap();
    fs::write(app_dir.join("version.txt"), b"a4e56f4 2026-12-28T18:00:00Z\n").unwrap();
    fs::write(app_dir.join("eft-hq.bat"), b"OLD-BAT").unwrap();
    fs::write(data_dir.join("tarkov-meta.json"), br#"{"meta":"old"}"#).unwrap();

    let protected_sentinels = [
        ("manual.json", r#"{"player":true}"#),
        ("cursor.json", r#"{"cursor":"keep"}"#),
        ("events.ndjson", "{\"type\":\"keep\"}\n"),
        ("snapshot.json", r#"{"snap":"keep"}"#),
        ("capture.json", r#"{"enabled":false}"#),
        ("capture.log", "keep-capture-log\n"),
        ("user_overrides.json", r#"{"quests":{"aaaaaaaaaaaaaaaaaaaaaaaa":{"name":"Keep Me"}}}"#),
        ("quest_candidates.json", r#"{"candidates":[{"name":"Pending","trader":"Prapor","seen_utc":"2026-12-29T00:00:00Z"}]}"#),
    ];
    for (name, content) in &protected_sentinels {
        fs::write(data_dir.join(name), content.as_bytes()).unwrap();
    }

    // Build a release zip containing new binary, metadata, LICENSE, bat, version, and hostile protected files.
    let mut buf = Vec::new();
    {
        let mut zw = ZipWriter::new(Cursor::new(&mut buf));
        let opts = SimpleFileOptions::default();
        zw.start_file("eft-hq.exe", opts).unwrap();
        zw.write_all(b"NEW-EXE").unwrap();
        zw.start_file("version.txt", opts).unwrap();
        zw.write_all(b"b1d3c65 2026-12-28T21:00:00Z\n").unwrap();
        zw.start_file("eft-hq.bat", opts).unwrap();
        zw.write_all(b"NEW-BAT").unwrap();
        zw.start_file("LICENSE", opts).unwrap();
        zw.write_all(b"MIT Deadshot").unwrap();
        zw.start_file("data/tarkov-meta.json", opts).unwrap();
        zw.write_all(br#"{"meta":"new"}"#).unwrap();
        for (name, _) in &protected_sentinels {
            zw.start_file(format!("data/{}", name), opts).unwrap();
            zw.write_all(b"OVERWRITTEN").unwrap();
        }
        zw.finish().unwrap();
    }

    eft_hq::update::apply_update_zip(&buf, &app_dir).unwrap();

    assert_eq!(fs::read(app_dir.join("eft-hq.exe")).unwrap(), b"NEW-EXE");
    assert_eq!(
        fs::read_to_string(app_dir.join("version.txt")).unwrap().trim(),
        "b1d3c65 2026-12-28T21:00:00Z"
    );
    assert_eq!(fs::read(app_dir.join("eft-hq.bat")).unwrap(), b"NEW-BAT");
    assert_eq!(fs::read(app_dir.join("LICENSE")).unwrap(), b"MIT Deadshot");
    assert_eq!(
        fs::read_to_string(data_dir.join("tarkov-meta.json")).unwrap(),
        r#"{"meta":"new"}"#
    );
    for (name, expected) in &protected_sentinels {
        let actual = fs::read_to_string(data_dir.join(name)).unwrap();
        assert_eq!(actual, *expected, "protected file {} was overwritten!", name);
    }
}

#[test]
fn v18_server_shutdown_endpoint() {
    let root = tmpdir("v18-shutdown");
    let logs = root.join("logs");
    let data = root.join("data");
    fs::create_dir_all(&logs).unwrap();
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);

    let port = 47996u16;
    let mut child = Command::new(env!("CARGO_BIN_EXE_eft-hq"))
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

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/capture", None)) {
            Ok((200, _)) => break,
            _ => {
                assert!(Instant::now() < deadline, "server did not start in time");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    let (status, body) = http(port, "POST", "/api/shutdown", None);
    assert_eq!(status, 200, "unexpected shutdown status: {}", status);
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["ok"], true);

    let exit_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(st) = child.try_wait().unwrap() {
            assert!(st.success(), "server exited non-zero on shutdown: {:?}", st);
            break;
        }
        if Instant::now() >= exit_deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("server did not exit within 3s after POST /api/shutdown");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn v20_capture_assisted_quest_identification_e2e() {
    use eft_hq::capture::ScreenKind;
    use eft_hq::recognition::{apply_task_readings_to_dir, QuestNameConfirmer, QuestNameReading};
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    let root = tmpdir("v20-e2e");
    let logs = root.join("logs");
    let sess = logs.join("log_2026.12.29_10-00-00_1.4.0.0.49581");
    let data = root.join("data");
    fs::create_dir_all(&sess).unwrap();
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);

    // Unknown 24-hex quest IDs from Peacekeeper (5935c25fb3acc3127c3d8cd9).
    let qid_1 = "abcdef0123456789abcdef01";
    let qid_2 = "abcdef0123456789abcdef02";
    let notif_path = sess.join("2026.12.29_10-00-00_1.4.0.0.49581 push-notifications_000.log");
    let q1_line = format!(
        "2026-12-29 10:01:00.000|1.4.0.0.49581|Info|push-notifications|Got notification | ChatMessageReceived\n\
{{\n  \"type\": \"new_message\",\n  \"eventId\": \"000000000000000000000001\",\n  \"dialogId\": \"5935c25fb3acc3127c3d8cd9\",\n  \"message\": {{\n    \"_id\": \"000000000000000000000001\",\n    \"uid\": \"5935c25fb3acc3127c3d8cd9\",\n    \"type\": 10,\n    \"dt\": 1798556460,\n    \"text\": \"quest started\",\n    \"templateId\": \"{} description\",\n    \"hasRewards\": false,\n    \"maxStorageTime\": 604800\n  }}\n}}\n",
        qid_1
    );
    fs::write(&notif_path, &q1_line).unwrap();

    // Seed initial digest: 1 unidentified Peacekeeper quest.
    run_digest(&cfg(&logs, &data)).unwrap();
    let snap0: Value = serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    let u0 = snap0["quests"].as_array().unwrap().iter().find(|q| q["id"] == qid_1).unwrap();
    assert_eq!(u0["unidentified"], true);
    assert_eq!(u0["trader"], "Peacekeeper");
    assert!(u0.get("proposal").is_none());

    // Capture flicker discipline: single frame read must NOT persist or propose.
    let mut confirmer = QuestNameConfirmer::new();
    let reading1 = QuestNameReading {
        name: "Winter Signal".to_string(),
        trader: "Peacekeeper".to_string(),
        raw_ocr: "WINTER SIGNAL".to_string(),
        screen: ScreenKind::TaskDetail,
        objectives: Vec::new(),
    };
    let o1 = apply_task_readings_to_dir(&data, ScreenKind::TaskDetail, &[reading1.clone()], Some("WINTER SIGNAL"), "2026-12-29T15:02:00Z", &mut confirmer);
    assert!(!o1.accepted);
    assert!(!data.join("quest_candidates.json").exists());

    // Second consecutive read confirms and records candidate.
    let o2 = apply_task_readings_to_dir(&data, ScreenKind::TaskDetail, &[reading1], Some("WINTER SIGNAL"), "2026-12-29T15:02:02Z", &mut confirmer);
    assert!(o2.accepted);
    assert!(o2.updated);

    // Re-digest -> 1-and-1 rule generates proposal!
    run_digest(&cfg(&logs, &data)).unwrap();
    let snap1: Value = serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    let u1 = snap1["quests"].as_array().unwrap().iter().find(|q| q["id"] == qid_1).unwrap();
    assert_eq!(u1["proposal"]["quest_id"], qid_1);
    assert_eq!(u1["proposal"]["trader"], "Peacekeeper");
    assert_eq!(u1["proposal"]["name"], "Winter Signal");
    assert_eq!(u1["proposal"]["raw_ocr"], "WINTER SIGNAL");

    // Smoke 2a: Adding a SECOND candidate for Peacekeeper removes proposal & surfaces both unproposed.
    let reading2 = QuestNameReading {
        name: "Frozen Relay".to_string(),
        trader: "Peacekeeper".to_string(),
        raw_ocr: "FROZEN RELAY".to_string(),
        screen: ScreenKind::TasksList,
        objectives: Vec::new(),
    };
    let _ = apply_task_readings_to_dir(&data, ScreenKind::TasksList, &[reading2.clone()], Some("FROZEN RELAY"), "2026-12-29T15:03:00Z", &mut confirmer);
    let o3 = apply_task_readings_to_dir(&data, ScreenKind::TasksList, &[reading2], Some("FROZEN RELAY"), "2026-12-29T15:03:02Z", &mut confirmer);
    assert!(o3.accepted);
    run_digest(&cfg(&logs, &data)).unwrap();
    let snap2: Value = serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    let u2 = snap2["quests"].as_array().unwrap().iter().find(|q| q["id"] == qid_1).unwrap();
    assert!(u2.get("proposal").is_none(), "must NOT propose with 2 candidates");
    assert_eq!(u2["candidates"].as_array().unwrap().len(), 2);

    // Smoke 2b: Restore single candidate, add a SECOND unknown quest -> NO proposal, candidate surfaced on both.
    let cands_single = eft_hq::meta::QuestCandidatesFile {
        candidates: vec![eft_hq::meta::QuestCandidate {
            name: "Winter Signal".to_string(),
            trader: "Peacekeeper".to_string(),
            raw_ocr: "WINTER SIGNAL".to_string(),
            seen_utc: "2026-12-29T15:02:02Z".to_string(),
            screen: "TASK_DETAIL".to_string(),
            known: false,
        }],
    };
    eft_hq::meta::save_quest_candidates(&data, &cands_single).unwrap();
    let q2_line = format!(
        "2026-12-29 10:04:00.000|1.4.0.0.49581|Info|push-notifications|Got notification | ChatMessageReceived\n\
{{\n  \"type\": \"new_message\",\n  \"eventId\": \"000000000000000000000002\",\n  \"dialogId\": \"5935c25fb3acc3127c3d8cd9\",\n  \"message\": {{\n    \"_id\": \"000000000000000000000002\",\n    \"uid\": \"5935c25fb3acc3127c3d8cd9\",\n    \"type\": 10,\n    \"dt\": 1798556640,\n    \"text\": \"quest started\",\n    \"templateId\": \"{} description\",\n    \"hasRewards\": false,\n    \"maxStorageTime\": 604800\n  }}\n}}\n",
        qid_2
    );
    fs::write(&notif_path, format!("{}{}", q1_line, q2_line)).unwrap();
    run_digest(&cfg(&logs, &data)).unwrap();
    let snap3: Value = serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    for qid in [qid_1, qid_2] {
        let u = snap3["quests"].as_array().unwrap().iter().find(|q| q["id"] == qid).unwrap();
        assert!(u.get("proposal").is_none(), "must NOT propose with 2 unknown quests");
        assert_eq!(u["candidates"].as_array().unwrap().len(), 1);
    }

    // Smoke 3 & 5 via live HTTP server endpoints: Reject & Confirm.
    let port = 47997u16;
    let mut child = Command::new(env!("CARGO_BIN_EXE_eft-hq"))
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

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/snapshot", None)) {
            Ok((200, _)) => break,
            _ => {
                assert!(Instant::now() < deadline, "server did not start in time");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    // Reject (qid_2, "Winter Signal") -> leaves qid_2 without candidate/proposal.
    let reject_body = format!(r#"{{"quest_id":"{}","name":"Winter Signal"}}"#, qid_2);
    let (st, body) = http(port, "POST", "/api/quest-mapping/reject", Some(&reject_body));
    assert_eq!(st, 200, "reject failed: {}", body);
    let rej_snap: Value = serde_json::from_str(&body).unwrap();
    let r_q2 = rej_snap["quests"].as_array().unwrap().iter().find(|q| q["id"] == qid_2).unwrap();
    assert!(r_q2.get("proposal").is_none());
    assert!(r_q2.get("candidates").is_none());

    // Confirm (qid_1, "Winter Signal") -> writes user_overrides.json and resolves qid_1.
    let confirm_body = format!(
        r#"{{"quest_id":"{}","name":"Winter Signal","trader":"Peacekeeper","raw_ocr":"WINTER SIGNAL"}}"#,
        qid_1
    );
    let (st, body) = http(port, "POST", "/api/quest-mapping/confirm", Some(&confirm_body));
    assert_eq!(st, 200, "confirm failed: {}", body);
    let conf_snap: Value = serde_json::from_str(&body).unwrap();
    let c_q1 = conf_snap["quests"].as_array().unwrap().iter().find(|q| q["id"] == qid_1).unwrap();
    assert_eq!(c_q1["name"], "Winter Signal");
    assert!(c_q1.get("unidentified").is_none());

    let (sh_st, _) = http(port, "POST", "/api/shutdown", None);
    assert_eq!(sh_st, 200);
    let _ = child.wait();

    // Verify user_overrides.json exists & a fresh re-digest resolves qid_1 by name.
    let uo_bytes_before = fs::read(data.join("user_overrides.json")).expect("user_overrides.json must exist");
    let uo_json: Value = serde_json::from_slice(&uo_bytes_before).unwrap();
    assert_eq!(uo_json["quests"][qid_1]["name"], "Winter Signal");
    assert_eq!(uo_json["rejections"][0]["quest_id"], qid_2);
    assert_eq!(uo_json["rejections"][0]["name"], "Winter Signal");

    run_digest(&cfg(&logs, &data)).unwrap();
    let redigest_snap: Value = serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    let rd_q1 = redigest_snap["quests"].as_array().unwrap().iter().find(|q| q["id"] == qid_1).unwrap();
    assert_eq!(rd_q1["name"], "Winter Signal");
    assert!(rd_q1.get("unidentified").is_none());
    let unk = redigest_snap["health"]["unknown_template_ids"].as_array().unwrap();
    assert!(!unk.iter().any(|v| v == qid_1));
    assert!(unk.iter().any(|v| v == qid_2));

    // Verify Reject ALSO suppresses re-proposal when qid_2 becomes the ONLY remaining unknown quest!
    let cands_other = eft_hq::meta::QuestCandidatesFile {
        candidates: vec![eft_hq::meta::QuestCandidate {
            name: "Winter Signal".to_string(),
            trader: "Peacekeeper".to_string(),
            raw_ocr: "WINTER SIGNAL".to_string(),
            seen_utc: "2026-12-29T15:02:02Z".to_string(),
            screen: "TASK_DETAIL".to_string(),
            known: false,
        }],
    };
    // Because "Winter Signal" is now mapped in user_overrides, it's also known — test a fresh rejected pair!
    eft_hq::meta::reject_quest_mapping(&data, qid_2, "Phantom Task", "2026-12-29T15:05:00Z").unwrap();
    let mut cands_rej = cands_other;
    cands_rej.candidates.push(eft_hq::meta::QuestCandidate {
        name: "Phantom Task".to_string(),
        trader: "Peacekeeper".to_string(),
        raw_ocr: "PHANTOM TASK".to_string(),
        seen_utc: "2026-12-29T15:05:02Z".to_string(),
        screen: "TASK_DETAIL".to_string(),
        known: false,
    });
    eft_hq::meta::save_quest_candidates(&data, &cands_rej).unwrap();
    run_digest(&cfg(&logs, &data)).unwrap();
    let rej2_snap: Value = serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    let rd_q2 = rej2_snap["quests"].as_array().unwrap().iter().find(|q| q["id"] == qid_2).unwrap();
    assert!(rd_q2.get("proposal").is_none(), "rejected (qid_2, Phantom Task) must NEVER re-propose");
    assert!(rd_q2.get("candidates").is_none());

    // Smoke 4: Simulated update leaves user_overrides.json byte-identical.
    let uo_bytes_pre_update = fs::read(data.join("user_overrides.json")).unwrap();
    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("data")).unwrap();
    fs::write(app_dir.join("eft-hq.exe"), b"OLD").unwrap();
    fs::write(app_dir.join("data/user_overrides.json"), &uo_bytes_pre_update).unwrap();
    let mut zip_buf = Vec::new();
    {
        let mut zw = ZipWriter::new(Cursor::new(&mut zip_buf));
        let opts = SimpleFileOptions::default();
        zw.start_file("eft-hq.exe", opts).unwrap();
        zw.write_all(b"NEW").unwrap();
        zw.start_file("data/user_overrides.json", opts).unwrap();
        zw.write_all(br#"{"quests":{"evil":{"name":"Clobbered"}}}"#).unwrap();
        zw.finish().unwrap();
    }
    eft_hq::update::apply_update_zip(&zip_buf, &app_dir).unwrap();
    let uo_bytes_post_update = fs::read(app_dir.join("data/user_overrides.json")).unwrap();
    assert_eq!(uo_bytes_post_update, uo_bytes_pre_update, "simulated update altered user_overrides.json!");
}

#[test]
fn v21_hideout_e2e_patch_update_safety_and_item_check() {
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    let root = tmpdir("v21-e2e");
    let logs = root.join("logs");
    let data = root.join("data");
    fs::create_dir_all(&logs).unwrap();
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);

    // Frozen tarkov-meta.json with a shared quest+hideout item, a hideout-only item,
    // a currency item, a maxed station, non-item prerequisites, and a self-req.
    let shared_id = "aaaaaaaaaaaaaaaaaaaaaa01";
    let hideout_only_id = "aaaaaaaaaaaaaaaaaaaaaa02";
    let roubles_id = "5449016a4bdc2d6f028b456f";
    let frozen_meta = serde_json::json!({
        "version": 2,
        "hideout_source": "regular",
        "hideout_fallback": true,
        "quests": {
            "bbbbbbbbbbbbbbbbbbbbbb01": {
                "name": "Alpha Quest",
                "trader": "Prapor",
                "map": "Customs",
                "fir_items": [
                    { "item": shared_id, "name": "Hunting matches", "count": 1 }
                ]
            }
        },
        "items": {
            shared_id: "Hunting matches",
            hideout_only_id: "Dry fuel",
            roubles_id: "Roubles"
        },
        "item_icons": {},
        "traders": { "54cb50c76803fa8b248b4571": "Prapor" },
        "trader_levels": {},
        "crafts": [],
        "hideout_stations": {
            "st_heating": {
                "id": "st_heating",
                "name": "Heating",
                "normalized_name": "heating",
                "levels": [
                    { "level": 1, "items": [{ "item": roubles_id, "name": "Roubles", "count": 25000, "fir": false }], "trader_requirements": [], "skill_requirements": [], "station_requirements": [] },
                    { "level": 2, "items": [
                        { "item": roubles_id, "name": "Roubles", "count": 50000, "fir": false },
                        { "item": shared_id, "name": "Hunting matches", "count": 2, "fir": false },
                        { "item": hideout_only_id, "name": "Dry fuel", "count": 5, "fir": false }
                    ], "trader_requirements": [{ "trader": "Ragman", "level": 2, "note": "Ragman LL2" }],
                       "skill_requirements": [{ "skill": "Endurance", "level": 1, "note": "Endurance Lv. 1" }],
                       "station_requirements": [{ "station": "Vents", "level": 1, "note": "Vents Lv. 1" }] },
                    { "level": 3, "items": [{ "item": hideout_only_id, "name": "Dry fuel", "count": 99, "fir": false }], "trader_requirements": [], "skill_requirements": [], "station_requirements": [] }
                ]
            },
            "st_med": {
                "id": "st_med",
                "name": "Medstation",
                "normalized_name": "medstation",
                "levels": [
                    { "level": 1, "items": [], "trader_requirements": [], "skill_requirements": [], "station_requirements": [] },
                    { "level": 2, "items": [], "trader_requirements": [], "skill_requirements": [], "station_requirements": [] },
                    { "level": 3, "items": [], "trader_requirements": [], "skill_requirements": [], "station_requirements": [] }
                ]
            }
        }
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&frozen_meta).unwrap()).unwrap();
    // Seed an active quest referencing Alpha Quest so quest+hideout both apply.
    let sess = logs.join("log_2026.12.29_11-00-00_1.4.0.0.49581");
    fs::create_dir_all(&sess).unwrap();
    let notif = sess.join("2026.12.29_11-00-00_1.4.0.0.49581 push-notifications_000.log");
    fs::write(
        &notif,
        "2026-12-29 11:01:00.000|1.4.0.0.49581|Info|push-notifications|Got notification | ChatMessageReceived\n\
{\"type\":\"new_message\",\"eventId\":\"000000000000000000000011\",\"dialogId\":\"54cb50c76803fa8b248b4571\",\"message\":{\"_id\":\"000000000000000000000011\",\"uid\":\"54cb50c76803fa8b248b4571\",\"type\":10,\"dt\":1798560060,\"text\":\"quest started\",\"templateId\":\"bbbbbbbbbbbbbbbbbbbbbb01 description\",\"hasRewards\":false,\"maxStorageTime\":604800}}\n",
    ).unwrap();
    run_digest(&cfg(&logs, &data)).unwrap();

    // 1. Empty manual.json -> full canonical roster spine (Not built + Lv.1 reqs), never invents levels.
    let snap0: Value = serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    assert_eq!(snap0["hideout"]["has_captured_levels"], false);
    assert_eq!(snap0["hideout"]["total_stations"], 2);
    assert_eq!(snap0["hideout"]["built_count"], 0);
    let sts0 = snap0["hideout"]["stations"].as_array().unwrap();
    assert_eq!(sts0.len(), 2);
    assert_eq!(sts0[0]["name"], "Heating");
    assert!(sts0[0]["level"].is_null());
    assert_eq!(sts0[0]["state_label"], "Not built");
    assert_eq!(sts0[0]["next_level"], 1);
    assert_eq!(snap0["hideout_fallback"], true);
    assert_eq!(snap0["hideout_source"], "regular");

    // 2. Start live server on unique port 47998 and PATCH /api/manual for hideout_levels.
    let port = 47998u16;
    let mut child = Command::new(env!("CARGO_BIN_EXE_eft-hq"))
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

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/snapshot", None)) {
            Ok((200, _)) => break,
            _ => {
                assert!(Instant::now() < deadline, "server did not start in time");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    // Set Heating = 1.
    let (st, body) = http(port, "PATCH", "/api/manual", Some(r#"{"hideout_levels":{"Heating":1}}"#));
    assert_eq!(st, 200, "patch Heating failed: {}", body);
    let snap1: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(snap1["hideout"]["has_captured_levels"], true);
    assert_eq!(snap1["hideout"]["built_count"], 1);
    let sts1 = snap1["hideout"]["stations"].as_array().unwrap();
    assert_eq!(sts1.len(), 2);
    assert_eq!(sts1[0]["name"], "Heating");
    assert_eq!(sts1[0]["level"], 1);
    assert_eq!(sts1[0]["next_level"], 2);
    assert_eq!(sts1[0]["maxed"], false);
    assert_eq!(sts1[0]["items"].as_array().unwrap().len(), 3); // Roubles + Hunting matches + Dry fuel (next level only)
    let prereqs: Vec<&str> = sts1[0]["prerequisites"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert!(prereqs.contains(&"Ragman LL2"));
    assert!(prereqs.contains(&"Endurance Lv. 1"));
    assert!(prereqs.contains(&"Vents Lv. 1"));

    // Partial update with lowercase key "medstation": 3 -> keeps Heating, normalizes key, marks maxed.
    let (st2, body2) = http(port, "PATCH", "/api/manual", Some(r#"{"hideout_levels":{"medstation":3}}"#));
    assert_eq!(st2, 200, "patch medstation failed: {}", body2);
    let snap2: Value = serde_json::from_str(&body2).unwrap();
    let sts2 = snap2["hideout"]["stations"].as_array().unwrap();
    assert_eq!(sts2.len(), 2);
    assert_eq!(sts2[0]["name"], "Heating");
    assert_eq!(sts2[1]["name"], "Medstation");
    assert_eq!(sts2[1]["level"], 3);
    assert_eq!(sts2[1]["maxed"], true);
    assert!(sts2[1]["next_level"].is_null());

    // Item Check: Hunting matches has BOTH quest need (idx 3) and hideout need (idx 4).
    let idx = snap2["item_index"].as_array().unwrap();
    let shared_row = idx.iter().find(|r| r[0] == shared_id).unwrap().as_array().unwrap();
    assert_eq!(shared_row[3][0]["quest"], "Alpha Quest");
    assert_eq!(shared_row[4][0]["station"], "Heating");
    assert_eq!(shared_row[4][0]["next_level"], 2);
    assert_eq!(shared_row[4][0]["count"], 2);

    // Hideout-only Dry fuel has [] at idx 3 and Heating 2 (x5) at idx 4 (NOT level 3's 99).
    let ho_row = idx.iter().find(|r| r[0] == hideout_only_id).unwrap().as_array().unwrap();
    assert_eq!(ho_row[3].as_array().unwrap().len(), 0);
    assert_eq!(ho_row[4][0]["station"], "Heating");
    assert_eq!(ho_row[4][0]["next_level"], 2);
    assert_eq!(ho_row[4][0]["count"], 5);

    // Currencies excluded from item_index hideout needs.
    let rub_row = idx.iter().find(|r| r[0] == roubles_id).unwrap().as_array().unwrap();
    assert!(rub_row.len() < 5, "Roubles should not carry hideout_needs in item_index");

    // Watch For (radar) does NOT contain hideout-only item.
    let radar = snap2["radar"].as_array().unwrap();
    assert!(!radar.iter().any(|r| r["item"] == hideout_only_id), "hideout-only item leaked into Watch For radar!");

    let (sh_st, _) = http(port, "POST", "/api/shutdown", None);
    assert_eq!(sh_st, 200);
    let _ = child.wait();

    // 3. Simulated update leaves manual.json (with hideout_levels) byte-identical.
    let manual_bytes_pre = fs::read(data.join("manual.json")).expect("manual.json must exist");
    let manual_json: Value = serde_json::from_slice(&manual_bytes_pre).unwrap();
    assert_eq!(manual_json["hideout_levels"]["Heating"]["level"], 1);
    assert_eq!(manual_json["hideout_levels"]["Medstation"]["level"], 3);
    assert_eq!(manual_json["hideout_levels"]["Heating"]["source"], "manual");

    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("data")).unwrap();
    fs::write(app_dir.join("eft-hq.exe"), b"OLD").unwrap();
    fs::write(app_dir.join("data/manual.json"), &manual_bytes_pre).unwrap();
    let mut zip_buf = Vec::new();
    {
        let mut zw = ZipWriter::new(Cursor::new(&mut zip_buf));
        let opts = SimpleFileOptions::default();
        zw.start_file("eft-hq.exe", opts).unwrap();
        zw.write_all(b"NEW").unwrap();
        zw.start_file("data/manual.json", opts).unwrap();
        zw.write_all(br#"{"hideout_levels":{"Heating":{"level":99}}}"#).unwrap();
        zw.finish().unwrap();
    }
    eft_hq::update::apply_update_zip(&zip_buf, &app_dir).unwrap();
    let manual_bytes_post = fs::read(app_dir.join("data/manual.json")).unwrap();
    assert_eq!(manual_bytes_post, manual_bytes_pre, "simulated update altered manual.json!");
}

#[test]
fn v22_maps_woods_endpoint_end_to_end() {
    let root = tmpdir("v22_maps");
    let logs = root.join("logs");
    let data = root.join("data");
    fs::create_dir_all(&logs).unwrap();
    fs::create_dir_all(&data).unwrap();

    // Load the real captured Woods fixture as runtime data_dir/maps-meta.json.
    let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/woods_map_fixture.json");
    fs::copy(&fixture_path, data.join("maps-meta.json")).unwrap();

    // Fixture snapshot with pinned, multi-pin, grouped, multi-map, unpinned/text-only, and completed quests.
    let build_ver = eft_hq::state::current_build_version().unwrap_or_default();
    let snapshot = serde_json::json!({
        "v": 1,
        "build_version": build_ver,
        "quests": [
            { "id": "5ae449b386f77446d8741719", "name": "Gratitude", "trader": "Ragman", "map": "Woods", "state": "active" },
            { "id": "5d25b6be86f77444001e1b89", "name": "The Survivalist Path - Thrifty", "trader": "Jaeger", "map": "Woods", "state": "active" },
            { "id": "669fa38fad7f1eac2607ed46", "name": "One Less Loose End", "trader": "Peacekeeper", "map": "Customs", "state": "active" },
            { "id": "63a5cf262964a7488f5243ce", "name": "Power of Persuasion", "trader": "Prapor", "map": "Woods", "state": "active" },
            {
                "id": "6b13eec0a832ab56bd9466c3",
                "name": "Rerouting…",
                "trader": "Peacekeeper",
                "map": "Woods",
                "state": "active",
                "objectives": ["Check the seasonal route on Woods"]
            },
            { "id": "5b4794cb86f774598100d5d4", "name": "Metal Birds", "trader": "Peacekeeper", "map": "Woods", "state": "completed" }
        ]
    });
    fs::write(data.join("snapshot.json"), serde_json::to_vec(&snapshot).unwrap()).unwrap();

    let port = 47999u16;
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

    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/maps", None)) {
            Ok((200, _)) => break,
            _ => {
                assert!(Instant::now() < deadline, "server did not start in time");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    // 1. GET /api/maps lists Woods as default available map with accurate counts.
    let (st_list, body_list) = http(port, "GET", "/api/maps", None);
    assert_eq!(st_list, 200);
    let list_json: Value = serde_json::from_str(&body_list).unwrap();
    assert_eq!(list_json["default_map"], "woods");
    let maps = list_json["maps"].as_array().unwrap();
    assert_eq!(maps.len(), 1);
    assert_eq!(maps[0]["id"], "woods");
    assert_eq!(maps[0]["available"], true);
    assert_eq!(maps[0]["image_url"], "/assets/maps/woods-topdown.svg");
    assert_eq!(maps[0]["active_quest_count"], 5);
    assert_eq!(maps[0]["pinned_count"], 4); // Thrifty (2) + One Less Loose End (1) + Gratitude (1)
    assert_eq!(maps[0]["unpinned_count"], 2); // Power of Persuasion + Rerouting…
    assert_eq!(maps[0]["extract_count"], 7);

    // 2. GET /api/map?id=woods and alias /api/maps/woods return matching contract.
    let (st_map, body_map) = http(port, "GET", "/api/map?id=woods", None);
    assert_eq!(st_map, 200);
    let (st_alias, body_alias) = http(port, "GET", "/api/maps/woods", None);
    assert_eq!(st_alias, 200);
    assert_eq!(body_map, body_alias);

    let view: Value = serde_json::from_str(&body_map).unwrap();
    assert_eq!(view["map"]["id"], "woods");
    assert_eq!(view["map"]["image_url"], "/assets/maps/woods-topdown.svg");
    assert_eq!(view["metadata"]["pinned_quest_count"], 3);
    assert_eq!(view["metadata"]["pin_count"], 4);
    assert_eq!(view["metadata"]["unpinned_quest_count"], 2);
    assert_eq!(view["metadata"]["extract_count"], 7);

    let pins = view["pins"].as_array().unwrap();
    assert_eq!(pins.len(), 4);
    for (idx, p) in pins.iter().enumerate() {
        assert_eq!(p["legend_number"], (idx + 1) as u64);
        let x = p["x"].as_f64().unwrap();
        let y = p["y"].as_f64().unwrap();
        assert!(x.is_finite() && (0.0..=1.0).contains(&x), "pin x out of bounds: {}", x);
        assert!(y.is_finite() && (0.0..=1.0).contains(&y), "pin y out of bounds: {}", y);
        assert_ne!(p["quest_name"], "Metal Birds", "completed quest must not appear");
    }
    // Gratitude groups both Sawmill Docks objectives into one pin.
    let grat = pins.iter().find(|p| p["quest_name"] == "Gratitude").unwrap();
    assert_eq!(grat["objectives"].as_array().unwrap().len(), 2);
    // One Less Loose End appears as multi-map pin.
    let olle = pins.iter().find(|p| p["quest_name"] == "One Less Loose End").unwrap();
    assert_eq!(olle["multi_map"], true);

    // Unpinned quests carry explicit no_zone_data reason and NO guessed coordinates.
    let unpinned = view["unpinned"].as_array().unwrap();
    assert_eq!(unpinned.len(), 2);
    for u in unpinned {
        assert_eq!(u["reason"], "no_zone_data");
        assert!(u.get("x").is_none(), "unpinned quest must not carry guessed x");
        assert!(u.get("y").is_none(), "unpinned quest must not carry guessed y");
    }
    assert!(unpinned.iter().any(|u| u["quest_name"] == "Power of Persuasion"));
    assert!(unpinned.iter().any(|u| u["quest_name"] == "Rerouting…"));

    // Extracts present with bounded normalized coords and conditions.
    let extracts = view["extracts"].as_array().unwrap();
    assert_eq!(extracts.len(), 7);
    for e in extracts {
        let x = e["x"].as_f64().unwrap();
        let y = e["y"].as_f64().unwrap();
        assert!(x.is_finite() && (0.0..=1.0).contains(&x));
        assert!(y.is_finite() && (0.0..=1.0).contains(&y));
        assert!(matches!(e["faction"].as_str(), Some("pmc" | "scav" | "shared")));
    }
    assert!(extracts.iter().any(|e| e["name"] == "ZB-014"));

    // 3. Unknown map returns 404 JSON error.
    let (st_404, body_404) = http(port, "GET", "/api/map?id=nonexistent", None);
    assert_eq!(st_404, 404);
    let err_json: Value = serde_json::from_str(&body_404).unwrap();
    assert_eq!(err_json["error"], "unknown map");

    // 4. Embedded top-down SVG base map is served with image/svg+xml MIME.
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(b"GET /assets/maps/woods-topdown.svg HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
    let mut svg_buf = Vec::new();
    s.read_to_end(&mut svg_buf).unwrap();
    let head_end = svg_buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&svg_buf[..head_end]);
    let svg_body = String::from_utf8_lossy(&svg_buf[head_end + 4..]);
    assert!(head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200"), "unexpected svg status: {}", head);
    assert!(head.to_ascii_lowercase().contains("image/svg+xml"), "unexpected svg content-type: {}", head);
    assert!(svg_body.contains("<svg"), "svg response missing <svg root");

    let (sh_st, _) = http(port, "POST", "/api/shutdown", None);
    assert_eq!(sh_st, 200);
}

#[test]
fn server_logs_endpoints_and_persistence() {
    let root = tmpdir("server-logs");
    let logs = root.join("logs");
    let empty_dir = root.join("empty-logs");
    let data = root.join("data");
    copy_dir(&fixture_logs(), &logs);
    fs::create_dir_all(&empty_dir).unwrap();
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);

    let port = 48000u16;
    let config_path = root.join("config.json");
    fs::write(
        &config_path,
        serde_json::to_vec_pretty(&serde_json::json!({
            "data_dir": data.to_string_lossy(),
            "port": port,
            "utc_offset_minutes": -300,
            "window": { "width": 1200, "height": 780 }
        }))
        .unwrap(),
    )
    .unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_eft-hq"))
        .args([
            "serve",
            "--config",
            config_path.to_str().unwrap(),
            "--port",
            &port.to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _guard = KillOnDrop(child);

    let deadline = Instant::now() + Duration::from_secs(15);
    let (st0, body0) = loop {
        match std::panic::catch_unwind(|| http(port, "GET", "/api/logs", None)) {
            Ok(r) => break r,
            Err(_) => {
                assert!(Instant::now() < deadline, "server did not come up");
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    };
    assert_eq!(st0, 200);
    let logs0: Value = serde_json::from_str(&body0).unwrap();
    assert_eq!(logs0["configured"], false);
    assert!(logs0["found"].is_boolean());
    assert!(logs0["source"].is_string());

    // Invalid folder -> 400
    let bad_body = serde_json::json!({ "path": empty_dir.to_string_lossy() }).to_string();
    let (st_bad, body_bad) = http(port, "POST", "/api/logs", Some(&bad_body));
    assert_eq!(st_bad, 400);
    let err_json: Value = serde_json::from_str(&body_bad).unwrap();
    assert!(err_json["error"].as_str().unwrap().contains("log_*"));

    // Valid folder -> 200, persists config.json (preserving window), runs digest, returns snapshot
    let ok_body = serde_json::json!({ "path": logs.to_string_lossy() }).to_string();
    let (st_ok, body_ok) = http(port, "POST", "/api/logs", Some(&ok_body));
    assert_eq!(st_ok, 200);
    let res: Value = serde_json::from_str(&body_ok).unwrap();
    assert_eq!(res["ok"], true);
    assert_eq!(res["raids"], 3);
    assert!(res["sessions"].as_u64().unwrap() >= 1);
    let logs_through = res["logs_through"].as_str().unwrap();
    assert!(
        res["message"]
            .as_str()
            .unwrap()
            .starts_with(&format!("Found 3 raids, logs through {}", logs_through)),
        "unexpected message: {}",
        res["message"]
    );
    assert_eq!(res["logs"]["configured"], true);
    assert_eq!(res["logs"]["found"], true);
    assert_eq!(res["logs"]["source"], "saved");
    assert_eq!(res["logs"]["raids_parsed"], 3);
    assert!(res["logs"]["last_digest_utc"].as_str().is_some());
    assert!(res["snapshot"]["activity"].is_array());
    assert_eq!(res["snapshot"]["activity_summary"]["raids"], 3);
    assert_eq!(res["snapshot"]["logs"]["source"], "saved");

    // config.json persisted with existing keys intact
    let saved_cfg: Value = serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
    assert_eq!(saved_cfg["logs_dir"], logs.to_string_lossy().as_ref());
    assert_eq!(saved_cfg["window"]["width"], 1200);
    assert_eq!(saved_cfg["window"]["height"], 780);

    // snapshot.json on disk must NOT contain the host logs filesystem path
    let snap_disk = fs::read_to_string(data.join("snapshot.json")).unwrap();
    assert!(!snap_disk.contains(logs.to_str().unwrap()));

    // Subsequent GET /api/logs reflects persisted state
    let (st_after, body_after) = http(port, "GET", "/api/logs", None);
    assert_eq!(st_after, 200);
    let logs_after: Value = serde_json::from_str(&body_after).unwrap();
    assert_eq!(logs_after["configured"], true);
    assert_eq!(logs_after["found"], true);
    assert_eq!(logs_after["source"], "saved");
    assert_eq!(logs_after["raids_parsed"], 3);
    assert!(logs_after["last_digest_utc"].as_str().is_some());

    let (sh_st, _) = http(port, "POST", "/api/shutdown", None);
    assert_eq!(sh_st, 200);
}

#[test]
fn ws5d_maps_meta_has_zero_cyrillic() {
    let raw = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("data/maps-meta.json")).unwrap();
    let has_cyrillic = raw.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    assert!(!has_cyrillic, "data/maps-meta.json must contain zero Cyrillic characters");
    let parsed: Value = serde_json::from_str(&raw).unwrap();
    let ic_labels = parsed["maps"]["interchange"]["labels"].as_array().unwrap();
    assert_eq!(ic_labels[51]["text"], "Tarzdrav");
    assert_eq!(ic_labels[52]["text"], "Mebel MK");
    assert_eq!(ic_labels[60]["text"], "Pushkin");
    assert_eq!(ic_labels[66]["text"], "History Museum");
    assert_eq!(ic_labels[68]["text"], "Closed for Renovation");
    assert_eq!(ic_labels[69]["text"], "Na-Svyazi");
    assert_eq!(ic_labels[70]["text"], "Opening Soon");
    assert_eq!(ic_labels[72]["text"], "Pharmacy");
    let res_labels = parsed["maps"]["reserve"]["labels"].as_array().unwrap();
    assert_eq!(res_labels[14]["text"], "D - Warehouse Bunkers");
}

#[test]
fn ws3_ws4_real_dataset_27_hideout_stations_loot_and_snapshot_cap() {
    use eft_hq::meta::Meta;
    use eft_hq::state::{build_snapshot, Cursor, Manual};

    let data_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    // tarkov-meta.json is a generated cache (gitignored); the Windows CI job
    // and dev machines fetch it via scripts/fetch_meta.py before testing.
    // Where the cache is absent (e.g. the Linux CI job), skip the
    // dataset-dependent assertions instead of failing on an empty meta.
    if !data_dir.join("tarkov-meta.json").exists() {
        eprintln!("skipping ws3_ws4_real_dataset: data/tarkov-meta.json cache absent");
        return;
    }
    let meta = Meta::load(&data_dir);
    assert_eq!(meta.hideout_stations().len(), 27, "expected canonical 27 hideout stations");

    let snap = build_snapshot(&[], &Manual::default(), &meta, &Cursor::default());
    let bytes = serde_json::to_vec(&snap).unwrap();
    assert!(bytes.len() <= 512_000, "snapshot exceeded 512 KB cap: {} bytes", bytes.len());

    assert_eq!(snap["hideout"]["total_stations"], 27);
    assert_eq!(snap["hideout"]["built_count"], 0);
    assert_eq!(snap["hideout"]["stations"].as_array().unwrap().len(), 27);
    assert_eq!(snap["health"]["parse_errors"], 0);
    assert_eq!(snap["health"]["unrecognized_lines"], 0);

    let best_trader = snap["loot"]["best_trader"].as_array().unwrap();
    let best_flea = snap["loot"]["best_flea"].as_array().unwrap();
    assert!(best_trader.len() >= 20, "expected trader loot rankings");
    assert!(best_flea.len() >= 20, "expected flea loot rankings");
    assert_eq!(snap["loot"]["flea_label"], "PRE-OPENING MARKET DATA");
    assert_eq!(snap["loot"]["flea_open"], false);
    for w in best_trader.windows(2) {
        assert!(w[0]["price_per_slot"].as_i64().unwrap() >= w[1]["price_per_slot"].as_i64().unwrap());
    }
    for w in best_flea.windows(2) {
        assert!(w[0]["price_per_slot"].as_i64().unwrap() >= w[1]["price_per_slot"].as_i64().unwrap());
    }
    assert!(snap["coming_up"].as_array().unwrap().len() >= 10, "expected Coming Up future needs");
}

#[test]
fn v216_serve_rebuilds_stale_snapshot_on_startup() {
    let root = tmpdir("v216_stale_snap");
    let logs = root.join("logs");
    let data = root.join("data");
    copy_dir(&fixture_logs(), &logs);
    fs::create_dir_all(&data).unwrap();
    seed_data(&data);

    let port = 48001u16;
    let cur_build = eft_hq::state::current_build_version()
        .expect("build must expose commit stamp via version.txt or build.rs");

    let start_and_fetch = |port: u16, logs: &Path, data: &Path| -> (KillOnDrop, Value) {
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
        let guard = KillOnDrop(child);
        let deadline = Instant::now() + Duration::from_secs(15);
        let body = loop {
            match std::panic::catch_unwind(|| http(port, "GET", "/api/snapshot", None)) {
                Ok((200, b)) => break b,
                _ => {
                    assert!(Instant::now() < deadline, "server did not start in time");
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        };
        (guard, serde_json::from_str(&body).unwrap())
    };

    // 1. Legacy unstamped snapshot (no build_version, no targets) is rebuilt before serving.
    let legacy = serde_json::json!({
        "v": 1,
        "generated_utc": "2026-12-01T00:00:00Z",
        "legacy_marker": true,
        "health": { "raids_parsed": 0 }
    });
    fs::write(data.join("snapshot.json"), serde_json::to_vec(&legacy).unwrap()).unwrap();
    let (guard1, snap1) = start_and_fetch(port, &logs, &data);
    assert!(snap1.get("legacy_marker").is_none(), "legacy unstamped snapshot must be rebuilt");
    assert_eq!(snap1["build_version"].as_str(), Some(cur_build.as_str()));
    assert!(snap1.get("targets").is_some(), "rebuilt snapshot must include current fields");
    assert_eq!(snap1["health"]["raids_parsed"], 3);
    drop(guard1);

    // 2. Snapshot stamped by another build is rebuilt before serving.
    let wrong_build = serde_json::json!({
        "v": 1,
        "build_version": "0000000",
        "generated_utc": "2026-12-01T00:00:00Z",
        "stale_marker": true,
        "health": { "raids_parsed": 0 }
    });
    fs::write(data.join("snapshot.json"), serde_json::to_vec(&wrong_build).unwrap()).unwrap();
    let (guard2, snap2) = start_and_fetch(port, &logs, &data);
    assert!(snap2.get("stale_marker").is_none(), "wrong-build snapshot must be rebuilt");
    assert_eq!(snap2["build_version"].as_str(), Some(cur_build.as_str()));
    assert_eq!(snap2["health"]["raids_parsed"], 3);
    drop(guard2);

    // 3. Snapshot stamped by the running build is NOT needlessly rebuilt.
    let mut disk_snap: Value =
        serde_json::from_slice(&fs::read(data.join("snapshot.json")).unwrap()).unwrap();
    let orig_generated = disk_snap["generated_utc"].as_str().unwrap().to_string();
    disk_snap.as_object_mut().unwrap().insert("fresh_keep".into(), serde_json::json!(true));
    fs::write(data.join("snapshot.json"), serde_json::to_vec(&disk_snap).unwrap()).unwrap();
    let (guard3, snap3) = start_and_fetch(port, &logs, &data);
    assert_eq!(snap3["fresh_keep"], true, "current-build snapshot must not be rebuilt");
    assert_eq!(snap3["generated_utc"].as_str(), Some(orig_generated.as_str()));
    drop(guard3);
}

// ---------- v2.25A: BRING stash split, key-type routing, milestones ----------

#[test]
fn v225a_bring_stash_keys_and_milestones() {
    use eft_hq::meta::Meta;
    use eft_hq::scoring::Anchors;
    use eft_hq::state::{build_snapshot_with_anchors, Cursor, Manual, ManualQuest};
    use serde_json::json;

    let root = tmpdir("v225a-bring");
    let data = root.join("data");
    fs::create_dir_all(&data).unwrap();

    // Item ids (fixture-local): ...01 = ration pack (find+hand over),
    // ...02 = register key (plantItem, listed in key_item_ids),
    // ...03 = marker (plantItem, not a key), ...04 = flash drive
    // (find FiR + hand over FiR), ...05 = rifle (buildWeapon).
    let meta_json = json!({
        "version": 2,
        "key_item_ids": ["c00000000000000000000002"],
        "quests": {
            "d00000000000000000000001": {
                "name": "Haul and Hand Over",
                "trader": "Peacekeeper",
                "map": "Shoreline",
                "objectives": ["Mark the first truck on Shoreline", "Find 5 ration packs", "Hand over 5 ration packs"],
                "required_items": [
                    {"item": "c00000000000000000000001", "name": "Ration pack", "count": 5, "fir": false, "kind": "findItem"},
                    {"item": "c00000000000000000000001", "name": "Ration pack", "count": 5, "fir": false, "kind": "giveItem"}
                ],
                "requires": []
            },
            "d00000000000000000000002": {
                "name": "Register Run",
                "trader": "Ragman",
                "map": "Interchange",
                "objectives": ["Plant the register key in the office", "Plant the marker at the store"],
                "required_items": [
                    {"item": "c00000000000000000000002", "name": "Register key", "count": 1, "fir": false, "kind": "plantItem"},
                    {"item": "c00000000000000000000003", "name": "MS2000 Marker", "count": 1, "fir": false, "kind": "plantItem"}
                ],
                "requires": []
            },
            "d00000000000000000000003": {
                "name": "FiR Hand-In",
                "trader": "Skier",
                "map": "Customs",
                "objectives": ["Find the flash drive in raid", "Hand over the flash drive"],
                "required_items": [
                    {"item": "c00000000000000000000004", "name": "Flash drive", "count": 1, "fir": true, "kind": "findItem"},
                    {"item": "c00000000000000000000004", "name": "Flash drive", "count": 1, "fir": true, "kind": "giveItem"}
                ],
                "requires": []
            },
            "d00000000000000000000004": {
                "name": "Gunsmith Fixture",
                "trader": "Mechanic",
                "map": "Factory",
                "objectives": ["Build the specified rifle"],
                "required_items": [
                    {"item": "c00000000000000000000005", "name": "Fixture rifle", "count": 1, "fir": false, "kind": "buildWeapon"}
                ],
                "requires": []
            },
            "d00000000000000000000005": {
                "name": "Disk Chain",
                "trader": "Peacekeeper",
                "map": "Shoreline",
                "objectives": ["Locate the first site", "Obtain the disk from the first site", "Hand over the disk", "Locate the second site"],
                "milestones": ["Locate the first site", "Obtain and hand over the disk", "Locate the second site"],
                "requires": []
            }
        },
        "items": {},
        "traders": {},
        "crafts": []
    });
    fs::write(data.join("tarkov-meta.json"), serde_json::to_vec(&meta_json).unwrap()).unwrap();
    fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("data/season_overrides.json"),
        data.join("season_overrides.json"),
    )
    .unwrap();
    let meta = Meta::load(&data);
    let anchors = Anchors::embedded_default();

    let mut manual = Manual::default();
    manual.level = Some(20);
    for id in [
        "d00000000000000000000001",
        "d00000000000000000000002",
        "d00000000000000000000003",
        "d00000000000000000000004",
        "d00000000000000000000005",
    ] {
        manual.quests.insert(
            id.into(),
            ManualQuest { state: Some("active".into()), ..Default::default() },
        );
    }
    let snap = build_snapshot_with_anchors(&[], &manual, &meta, &Cursor::default(), &anchors);
    let qs = snap["quests"].as_array().unwrap();
    let by_name = |nm: &str| qs.iter().find(|q| q["name"] == nm).unwrap_or_else(|| panic!("quest {nm} missing"));

    // (1) find+hand-over pair: the item is a stash obligation, never
    // raid bring — not in items, not in fir_items.
    let haul = by_name("Haul and Hand Over");
    let bring = &haul["bring"];
    assert!(bring["items"].as_array().unwrap().is_empty(), "hand-in leaked into bring.items: {bring}");
    assert!(bring["fir_items"].as_array().unwrap().is_empty(), "hand-in leaked into bring.fir_items: {bring}");
    let stash = bring["stash"].as_array().unwrap();
    assert_eq!(stash.len(), 1, "expected exactly one stash entry: {bring}");
    assert_eq!(stash[0]["name"], "Ration pack");
    assert_eq!(stash[0]["count"], 5);
    assert_eq!(stash[0]["kind"], "giveItem");
    assert_eq!(stash[0]["fir"], false);

    // (2) plantItem key routes to KEYS by item type; plantItem non-key
    // stays in items; the key must NOT also appear in items.
    let run = by_name("Register Run");
    let keys: Vec<&str> = run["bring"]["keys"].as_array().unwrap().iter().filter_map(|k| k["name"].as_str()).collect();
    assert!(keys.contains(&"Register key"), "register key missing from bring.keys: {}", run["bring"]);
    let items: Vec<&str> = run["bring"]["items"].as_array().unwrap().iter().filter_map(|k| k["name"].as_str()).collect();
    assert!(items.contains(&"MS2000 Marker"), "marker missing from bring.items: {}", run["bring"]);
    assert!(!items.contains(&"Register key"), "key item leaked into bring.items: {}", run["bring"]);

    // (3) FiR find+hand-over: a hand-in that itself requires
    // found-in-raid copies stays on the FiR list (the in-raid
    // obligation is FINDING it) and does NOT become a stash entry.
    let fir_q = by_name("FiR Hand-In");
    assert!(fir_q["bring"]["stash"].as_array().unwrap().is_empty(), "FiR hand-in became a stash entry: {}", fir_q["bring"]);
    let firs = fir_q["bring"]["fir_items"].as_array().unwrap();
    assert_eq!(firs.len(), 1, "FiR hand-in missing from fir_items: {}", fir_q["bring"]);
    assert_eq!(firs[0]["name"], "Flash drive");
    assert_eq!(firs[0]["count"], 1);

    // (4) buildWeapon (Gunsmith) is a stash action too, never kit.
    let gs = by_name("Gunsmith Fixture");
    assert!(gs["bring"]["kit"].as_array().unwrap().is_empty(), "buildWeapon leaked into kit: {}", gs["bring"]);
    let stash = gs["bring"]["stash"].as_array().unwrap();
    assert_eq!(stash.len(), 1);
    assert_eq!(stash[0]["kind"], "buildWeapon");

    // (5) milestones ride into the snapshot when the meta carries them.
    let disk = by_name("Disk Chain");
    let ms = disk["milestones"].as_array().expect("milestones missing from snapshot quest");
    assert_eq!(ms.len(), 3);
    assert_eq!(ms[1], "Obtain and hand over the disk");
    // ...and a quest without meta milestones has no milestones key.
    assert!(haul.get("milestones").is_none(), "quest without meta milestones gained a milestones key");
}

use eft_hq::state::Config;
use std::path::PathBuf;
use std::process::exit;

fn exe_data_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("data")))
        .unwrap_or_else(|| PathBuf::from("data"))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().cloned().unwrap_or_else(|| "help".to_string());
    let mut cfg = Config {
        logs_dir: None,
        data_dir: exe_data_dir(),
        port: 47812,
        utc_offset_minutes: None,
    };
    let mut i = 1;
    // Optional config file first (flags override it).
    while i < args.len() {
        if args[i] == "--config" {
            let p = match args.get(i + 1) {
                Some(p) => p,
                None => {
                    eprintln!("config error: --config requires a file path");
                    exit(2);
                }
            };
            let b = match std::fs::read(p) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("config error: cannot read {}: {}", p, e);
                    exit(2);
                }
            };
            let v: serde_json::Value = match serde_json::from_slice(&b) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!(
                        "config error: invalid JSON in {} (hint: escape Windows backslashes as \\\\): {}",
                        p, e
                    );
                    exit(2);
                }
            };
            if !v.is_object() {
                eprintln!("config error: {} must contain a JSON object", p);
                exit(2);
            }
            if let Some(s) = v.get("logs_dir").and_then(|x| x.as_str()) {
                cfg.logs_dir = Some(PathBuf::from(s));
            }
            if let Some(s) = v.get("data_dir").and_then(|x| x.as_str()) {
                cfg.data_dir = PathBuf::from(s);
            }
            if let Some(n) = v.get("port").and_then(|x| x.as_u64()) {
                cfg.port = n as u16;
            }
            if let Some(n) = v.get("utc_offset_minutes").and_then(|x| x.as_i64()) {
                cfg.utc_offset_minutes = Some(n);
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--logs-dir" => {
                cfg.logs_dir = args.get(i + 1).map(PathBuf::from);
                i += 2;
            }
            "--data-dir" => {
                if let Some(p) = args.get(i + 1) {
                    cfg.data_dir = PathBuf::from(p);
                }
                i += 2;
            }
            "--port" => {
                if let Some(p) = args.get(i + 1).and_then(|s| s.parse().ok()) {
                    cfg.port = p;
                }
                i += 2;
            }
            "--config" => i += 2,
            _ => i += 1,
        }
    }

    match cmd.as_str() {
        "digest" => match eft_hq::state::run_digest(&cfg) {
            Ok(r) => {
                println!(
                    "digest ok: {} new events ({} total), {} sessions, parse_errors={}",
                    r.new_events, r.total_events, r.sessions_processed, r.parse_errors
                );
                if !r.parse_errors_by_kind.is_empty() {
                    let parts: Vec<String> = r
                        .parse_errors_by_kind
                        .iter()
                        .map(|(k, n)| format!("{}={}", k, n))
                        .collect();
                    println!("  parse_errors_by_kind: {}", parts.join(", "));
                }
                for (k, n) in &r.by_kind {
                    println!("  {} x{}", k, n);
                }
                for w in &r.warnings {
                    eprintln!("warn: {}", w);
                }
            }
            Err(e) => {
                eprintln!("digest failed: {}", e);
                exit(2);
            }
        },
        "serve" => {
            if let Err(e) = eft_hq::server::serve(cfg) {
                eprintln!("serve failed: {}", e);
                exit(2);
            }
        }
        _ => {
            eprintln!("eft-hq — Tarkov Season 2 progress hub\n\nUSAGE:\n  eft-hq digest [--logs-dir DIR] [--data-dir DIR] [--config FILE]\n  eft-hq serve  [--logs-dir DIR] [--data-dir DIR] [--port 47812] [--config FILE]\n\nConfig file (JSON): {{\"logs_dir\": \"...\", \"data_dir\": \"...\", \"port\": 47812, \"utc_offset_minutes\": -300}}");
            exit(if cmd == "help" || cmd == "--help" { 0 } else { 2 });
        }
    }
}

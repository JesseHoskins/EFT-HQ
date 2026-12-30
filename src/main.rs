#![cfg_attr(windows, windows_subsystem = "windows")]

use eft_hq::state::Config;
use std::path::PathBuf;
use std::process::exit;

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn exe_data_dir() -> PathBuf {
    exe_dir().join("data")
}

fn default_config_path() -> PathBuf {
    exe_dir().join("config.json")
}

fn apply_config_json(cfg: &mut Config, v: &serde_json::Value) {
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
}

/// On Windows GUI-subsystem builds, attach to the parent console when running
/// CLI subcommands interactively so terminal output still appears without
/// disturbing redirected/piped handles (e.g. `Stdio::piped()` in tests).
#[cfg(windows)]
fn attach_parent_console_if_needed() {
    use windows::Win32::System::Console::{
        AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE,
        STD_OUTPUT_HANDLE,
    };
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE)
            .ok()
            .filter(|h| !h.is_invalid() && !h.0.is_null());
        let err = GetStdHandle(STD_ERROR_HANDLE)
            .ok()
            .filter(|h| !h.is_invalid() && !h.0.is_null());
        if out.is_some() && err.is_some() {
            return;
        }
        if AttachConsole(ATTACH_PARENT_PROCESS).is_ok() {
            if let Some(h) = out {
                let _ = SetStdHandle(STD_OUTPUT_HANDLE, h);
            }
            if let Some(h) = err {
                let _ = SetStdHandle(STD_ERROR_HANDLE, h);
            }
        }
    }
}

#[cfg(not(windows))]
fn attach_parent_console_if_needed() {}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let default_cmd = if cfg!(windows) { "tray" } else { "help" };
    let cmd = args.first().cloned().unwrap_or_else(|| default_cmd.to_string());
    let mut cfg = Config {
        logs_dir: None,
        data_dir: exe_data_dir(),
        port: 47812,
        utc_offset_minutes: None,
    };
    let mut config_path: Option<PathBuf> = None;

    if cmd != "tray" {
        attach_parent_console_if_needed();
    }

    let mut i = 1;
    // Optional config file first (flags override it).
    while i < args.len() {
        if args[i] == "--config" {
            let p = match args.get(i + 1) {
                Some(p) => p,
                None => {
                    attach_parent_console_if_needed();
                    eprintln!("config error: --config requires a file path");
                    exit(2);
                }
            };
            let b = match std::fs::read(p) {
                Ok(b) => b,
                Err(e) => {
                    attach_parent_console_if_needed();
                    eprintln!("config error: cannot read {}: {}", p, e);
                    exit(2);
                }
            };
            let v: serde_json::Value = match serde_json::from_slice(&b) {
                Ok(v) => v,
                Err(e) => {
                    attach_parent_console_if_needed();
                    eprintln!(
                        "config error: invalid JSON in {} (hint: escape Windows backslashes as \\\\): {}",
                        p, e
                    );
                    exit(2);
                }
            };
            if !v.is_object() {
                attach_parent_console_if_needed();
                eprintln!("config error: {} must contain a JSON object", p);
                exit(2);
            }
            apply_config_json(&mut cfg, &v);
            config_path = Some(PathBuf::from(p));
            i += 2;
            continue;
        }
        i += 1;
    }

    let resolved_config_path = config_path.clone().unwrap_or_else(default_config_path);
    if (cmd == "tray" || cmd == "serve") && config_path.is_none() && resolved_config_path.exists() {
        if let Ok(b) = std::fs::read(&resolved_config_path) {
            if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&b) {
                if v.is_object() {
                    apply_config_json(&mut cfg, &v);
                }
            }
        }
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
        "tray" => {
            if let Err(e) = eft_hq::tray::run(cfg, resolved_config_path) {
                attach_parent_console_if_needed();
                eprintln!("tray failed: {}", e);
                exit(2);
            }
        }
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
                if !r.parse_error_details.is_empty() {
                    println!("  parse_error_details:");
                    for d in &r.parse_error_details {
                        let tmpl = d
                            .template
                            .as_deref()
                            .map(|t| format!(" template=\"{}\"", t))
                            .unwrap_or_default();
                        let ver = d
                            .client_version
                            .as_deref()
                            .map(|v| format!(" v={}", v))
                            .unwrap_or_default();
                        let loc = if d.line > 0 {
                            format!("{}:L{}@{}", d.log_file, d.line, d.offset)
                        } else {
                            format!("{}@{}", d.log_file, d.offset)
                        };
                        println!(
                            "    [{}] {}{} x{} ({}){}",
                            d.kind, d.reason, tmpl, d.count, loc, ver
                        );
                    }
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
            if let Err(e) = eft_hq::server::serve_with_config(cfg, resolved_config_path) {
                eprintln!("serve failed: {}", e);
                exit(2);
            }
        }
        _ => {
            eprintln!("eft-hq — Tarkov Season 2 progress hub\n\nUSAGE:\n  eft-hq [tray] [--logs-dir DIR] [--data-dir DIR] [--port 47812] [--config FILE]\n  eft-hq digest [--logs-dir DIR] [--data-dir DIR] [--config FILE]\n  eft-hq serve  [--logs-dir DIR] [--data-dir DIR] [--port 47812] [--config FILE]\n\nConfig file (JSON): {{\"logs_dir\": \"...\", \"data_dir\": \"...\", \"port\": 47812, \"utc_offset_minutes\": -300}}");
            exit(if cmd == "help" || cmd == "--help" { 0 } else { 2 });
        }
    }
}

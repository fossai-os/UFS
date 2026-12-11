//! `ufsd` — UFS as a separate process.
//!
//! Reads requests from standard input, one JSON object per line, and writes responses and events
//! to standard output, one JSON object per line (responses carry `"id"`, events carry `"event"`).
//! Requests run in parallel; answer order may differ from request order — match them by `id`.
//! The process ends when standard input is closed.
//!
//! ```text
//! ufsd [--data-dir DIR] [--file-secrets] [--device-name NAME] [--lang ru|en] [--sync]
//! ```

use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};
use ufs_api::{SecretStoreKind, Service, ServiceConfig};

fn usage() -> ! {
    eprintln!("usage: ufsd [--data-dir DIR] [--file-secrets] [--device-name NAME] [--lang ru|en] [--sync]");
    std::process::exit(2)
}

fn main() {
    let mut cfg = ServiceConfig::default();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--data-dir" => cfg.data_dir = Some(it.next().unwrap_or_else(|| usage()).into()),
            "--file-secrets" => cfg.secret_store = SecretStoreKind::File,
            "--device-name" => cfg.device_name = Some(it.next().unwrap_or_else(|| usage())),
            "--lang" => {
                let l = it.next().unwrap_or_else(|| usage());
                cfg.lang = Some(serde_json::from_value(serde_json::Value::String(l)).unwrap_or_else(|_| usage()));
            }
            "--sync" => cfg.start_sync = true,
            "--version" => {
                println!("ufsd {}", ufs_api::VERSION);
                return;
            }
            _ => usage(),
        }
    }

    let out = Arc::new(Mutex::new(std::io::stdout()));
    let write_line = {
        let out = out.clone();
        move |s: &str| {
            let mut o = out.lock().unwrap();
            let _ = o.write_all(s.as_bytes());
            let _ = o.write_all(b"\n");
            let _ = o.flush();
        }
    };

    let svc = match Service::start(cfg) {
        Ok(s) => s,
        Err(e) => {
            write_line(&serde_json::json!({ "event": "fatal", "data": { "error": e } }).to_string());
            std::process::exit(1);
        }
    };
    let w = write_line.clone();
    svc.set_event_sink(Some(Arc::new(move |e: &ufs_api::Event| {
        if let Ok(j) = serde_json::to_string(e) {
            w(&j);
        }
    })));
    write_line(&serde_json::json!({ "event": "ready", "data": { "version": ufs_api::VERSION, "protocol": ufs_api::PROTOCOL_VERSION } }).to_string());

    let stdin = std::io::stdin();
    let mut workers = Vec::new();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let svc = svc.clone();
        let w = write_line.clone();
        workers.push(std::thread::spawn(move || w(&svc.call_json(&line))));
        workers.retain(|h| !h.is_finished());
    }
    for h in workers {
        let _ = h.join();
    }
    svc.set_event_sink(None);
    svc.shutdown();
}

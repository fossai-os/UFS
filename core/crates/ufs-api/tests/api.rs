//! The command API end to end: two "computers" (two services with their own data folders)
//! share one in-memory storage.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use ufs_api::{Event, Service, ServiceConfig, SecretStoreKind};

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ufs-api-{tag}-{:08x}", rand::random::<u32>()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn service(dir: &Path, name: &str) -> Service {
    Service::start(ServiceConfig {
        data_dir: Some(dir.to_path_buf()),
        secret_store: SecretStoreKind::File,
        device_name: Some(name.into()),
        ..Default::default()
    })
    .unwrap()
}

/// Calls a command through the JSON text interface, like the C ABI does.
fn call(s: &Service, cmd: &str, args: Value) -> Value {
    let req = json!({ "id": 1, "cmd": cmd, "args": args }).to_string();
    let resp: Value = serde_json::from_str(&s.call_json(&req)).unwrap();
    assert_eq!(resp["id"], 1);
    assert!(resp["ok"].as_bool().unwrap(), "{cmd} failed: {resp}");
    resp["result"].clone()
}

fn call_err(s: &Service, cmd: &str, args: Value) -> String {
    let resp: Value = serde_json::from_str(&s.call_json(&json!({ "id": 2, "cmd": cmd, "args": args }).to_string())).unwrap();
    assert!(!resp["ok"].as_bool().unwrap(), "{cmd} unexpectedly succeeded: {resp}");
    resp["error"]["code"].as_str().unwrap().to_string()
}

fn wait_for(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(secs) {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("timeout waiting for {what}");
}

#[test]
fn two_computers_through_the_api() {
    let storage = json!({ "type": "memory", "name": format!("api-{:08x}", rand::random::<u32>()) });
    let (da, db) = (tmp("a"), tmp("b"));
    let (fa, fb) = (tmp("fa"), tmp("fb"));

    let a = service(&da, "PC-A");
    assert_eq!(call(&a, "version", json!(null))["protocol"], 1);
    assert_eq!(call_err(&a, "no.such", json!({})), "unknown_command");
    assert_eq!(call_err(&a, "folder.list", json!({ "vault": "00000000000000000000000000000000" })), "not_found");
    assert!(!call(&a, "storage.test", json!({ "storage": storage }))["has_vault"].as_bool().unwrap());

    let created = call(&a, "vault.create", json!({ "storage": storage, "name": "Дом", "password": "secret-1", "insecure_fast_kdf": true }));
    let vault = created["vault"].as_str().unwrap().to_string();
    assert_eq!(created["recovery_phrase"].as_str().unwrap().split_whitespace().count(), 24);
    assert!(call(&a, "storage.test", json!({ "storage": storage }))["has_vault"].as_bool().unwrap());

    let added = call(&a, "folder.add", json!({ "vault": vault, "name": "Docs", "local_path": fa }));
    let folder = added["folder"].as_str().unwrap().to_string();
    std::fs::write(fa.join("hello.txt"), "привет").unwrap();
    let r = call(&a, "sync.now", json!({ "vault": vault }));
    assert!(r[&vault]["ok"].as_bool().unwrap(), "{r}");
    assert_eq!(r[&vault]["report"]["uploaded_files"], 1);

    // Second computer
    let b = service(&db, "PC-B");
    assert_eq!(call_err(&b, "vault.open", json!({ "storage": storage, "password": "wrong" })), "wrong_secret");
    let opened = call(&b, "vault.open", json!({ "storage": storage, "password": "secret-1" }));
    assert_eq!(opened["name"], "Дом");
    let folders = call(&b, "folder.list", json!({ "vault": vault }));
    assert_eq!(folders[0]["name"], "Docs");
    let c = call(&b, "folder.connect", json!({ "vault": vault, "folder": folder, "local_path": fb }));
    assert_eq!(c["result"], "connected");
    call(&b, "sync.now", json!({ "vault": vault }));
    assert_eq!(std::fs::read_to_string(fb.join("hello.txt")).unwrap(), "привет");

    // Conflict: both edit the same file.
    std::fs::write(fa.join("hello.txt"), "A").unwrap();
    std::fs::write(fb.join("hello.txt"), "B!").unwrap();
    call(&a, "sync.now", json!({ "vault": vault }));
    call(&b, "sync.now", json!({ "vault": vault }));
    let qs = call(&b, "questions.list", json!({}));
    assert_eq!(qs.as_array().unwrap().len(), 1, "{qs}");
    assert_eq!(qs[0]["kind"], "file_conflict");
    assert_eq!(qs[0]["vault"], vault.as_str());
    let q = qs[0]["id"].as_str().unwrap();
    assert_eq!(call_err(&b, "questions.answer", json!({ "vault": vault, "question": q, "choice": "nonsense" })), "invalid_answer");
    call(&b, "questions.answer", json!({ "vault": vault, "question": q, "choice": "keep_both" }));
    call(&b, "sync.now", json!({ "vault": vault }));
    let names: Vec<String> = std::fs::read_dir(&fb).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 2, "{names:?}");

    // Restart computer A: the vault opens again with the key from the secret store.
    a.shutdown();
    drop(a);
    let a = service(&da, "PC-A");
    let list = call(&a, "vault.list", json!(null));
    assert_eq!(list[0]["open"], true, "{list}");
    assert_eq!(list[0]["storage"]["type"], "memory");
    call(&a, "sync.now", json!({ "vault": vault }));
    let devices = call(&a, "vault.devices", json!({ "vault": vault }));
    assert_eq!(devices.as_array().unwrap().len(), 2);

    // Background synchronization on B picks up a change made on A without sync.now on B.
    let events: Arc<Mutex<Vec<Event>>> = Arc::default();
    let ev = events.clone();
    b.set_event_sink(Some(Arc::new(move |e: &Event| ev.lock().unwrap().push(e.clone()))));
    call(&b, "settings.set", json!({ "poll_fast_s": 1, "poll_normal_s": 1, "debounce_ms": 300 }));
    call(&b, "sync.start", json!(null));
    call(&a, "sync.now", json!({ "vault": vault }));
    std::fs::write(fa.join("second.txt"), "2").unwrap();
    call(&a, "sync.now", json!({ "vault": vault }));
    wait_for("second.txt on B", 30, || fb.join("second.txt").exists());

    // ...and uploads a local change by itself (folder watcher).
    std::fs::write(fb.join("from-b.txt"), "b").unwrap();
    wait_for("from-b.txt on A", 30, || {
        call(&a, "sync.now", json!({ "vault": vault }));
        fa.join("from-b.txt").exists()
    });
    assert!(events.lock().unwrap().iter().any(|e| e.event == "sync.finished"));
    call(&b, "sync.stop", json!(null));

    call(&b, "vault.forget", json!({ "vault": vault }));
    assert!(call(&b, "vault.list", json!(null)).as_array().unwrap().is_empty());
    a.shutdown();
    b.shutdown();
}

#[test]
fn locked_vault_needs_password() {
    let storage = json!({ "type": "memory", "name": format!("lock-{:08x}", rand::random::<u32>()) });
    let d = tmp("l");
    let s = service(&d, "PC");
    let v = call(&s, "vault.create", json!({ "storage": storage, "name": "V", "password": "pw", "insecure_fast_kdf": true }))["vault"]
        .as_str()
        .unwrap()
        .to_string();
    s.shutdown();
    drop(s);
    // Simulate a lost keychain entry for the master key.
    let secrets_path = d.join("secrets.json");
    let mut m: serde_json::Map<String, Value> = serde_json::from_slice(&std::fs::read(&secrets_path).unwrap()).unwrap();
    m.retain(|k, _| !k.ends_with("/master"));
    std::fs::write(&secrets_path, serde_json::to_vec(&m).unwrap()).unwrap();

    let s = service(&d, "PC");
    assert_eq!(call(&s, "vault.list", json!(null))[0]["open"], false);
    assert_eq!(call_err(&s, "folder.list", json!({ "vault": v })), "vault_locked");
    assert_eq!(call_err(&s, "vault.unlock", json!({ "vault": v, "password": "bad" })), "wrong_secret");
    call(&s, "vault.unlock", json!({ "vault": v, "password": "pw" }));
    call(&s, "folder.list", json!({ "vault": v }));
    // Second process on the same data folder cannot open the same vault.
    let s2 = service(&d, "PC");
    assert_eq!(call(&s2, "vault.list", json!(null))[0]["open"], false);
    s.shutdown();
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}

#[test]
fn new_access_data_for_a_connected_vault() {
    let (d, f, old_store, new_store, empty) = (tmp("s"), tmp("sf"), tmp("old"), tmp("new"), tmp("empty"));
    let s = service(&d, "PC");
    let v = call(&s, "vault.create", json!({ "storage": { "type": "local", "path": old_store }, "name": "V", "password": "pw", "insecure_fast_kdf": true }))
        ["vault"].as_str().unwrap().to_string();
    call(&s, "folder.add", json!({ "vault": v, "name": "Docs", "local_path": f }));
    std::fs::write(f.join("a.txt"), "one").unwrap();
    call(&s, "sync.now", json!({ "vault": v }));

    // A storage without this vault is refused and the old connection keeps working.
    assert_eq!(call_err(&s, "vault.set_storage", json!({ "vault": v, "storage": { "type": "local", "path": empty } })), "no_vault");
    assert_eq!(call(&s, "vault.get", json!({ "vault": v }))["open"], true);
    assert_eq!(call(&s, "folder.list", json!({ "vault": v })).as_array().unwrap().len(), 1);

    // The storage moved (new server address, new token): the same vault is found there.
    copy_dir(&old_store, &new_store);
    call(&s, "vault.set_storage", json!({ "vault": v, "storage": { "type": "local", "path": new_store } }));
    let got = call(&s, "vault.get", json!({ "vault": v }));
    assert_eq!(got["open"], true);
    assert!(got["storage"].to_string().contains(&new_store.file_name().unwrap().to_string_lossy().to_string()), "{got}");
    std::fs::write(f.join("b.txt"), "two").unwrap();
    call(&s, "sync.now", json!({ "vault": v }));
    assert_eq!(call(&s, "folder.list", json!({ "vault": v }))[0]["files"], 2);
    s.shutdown();
}

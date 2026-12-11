//! Background synchronization.
//!
//! * Local changes: every connected folder is watched by the OS (ReadDirectoryChangesW,
//!   inotify, FSEvents). After the last change settles (`debounce_ms`) a pass runs.
//! * Remote changes: the storage is polled with one cheap request (`change_marker`). The interval
//!   adapts: 10 s right after activity, 30 s normally, 5 min after an hour of quiet.
//! * Safety net: a full pass every `rescan_s` even without notifications.
//! * Errors (no network…) back off: 15 s, 30 s, 1 min … up to the slow interval.

use crate::protocol::{ApiError, ApiResult};
use crate::service::{Settings, Shared};
use notify::{RecursiveMode, Watcher};
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Duration;
use ufs_engine::SyncReport;
use ufs_engine::model::now_ms;
use ufs_format::VaultId;

pub(crate) fn start(shared: &Arc<Shared>) {
    {
        let mut h = shared.scheduler.lock().unwrap();
        if h.is_some() {
            return;
        }
        shared.stop.store(false, Ordering::SeqCst);
        let weak = Arc::downgrade(shared);
        *h = Some(std::thread::Builder::new().name("ufs-scheduler".into()).spawn(move || run(weak)).expect("spawn scheduler"));
    }
    // After the handle is stored (and its lock released): rewatch checks that sync is running.
    let vaults: Vec<VaultId> = shared.lock().slots.keys().copied().collect();
    for v in vaults {
        rewatch(shared, v);
    }
    shared.emit("sync.running", None, json!({ "running": true }));
}

pub(crate) fn stop(shared: &Arc<Shared>) {
    let h = shared.scheduler.lock().unwrap().take();
    if let Some(h) = h {
        shared.stop.store(true, Ordering::SeqCst);
        shared.wake.notify_all();
        let _ = h.join();
        let mut st = shared.lock();
        for s in st.slots.values_mut() {
            s.rt.watchers.clear();
        }
        drop(st);
        shared.emit("sync.running", None, json!({ "running": false }));
    }
}

/// (Re)creates the folder watchers of a vault. No-op when background sync is off.
pub(crate) fn rewatch(shared: &Arc<Shared>, vault: VaultId) {
    if shared.scheduler.lock().unwrap().is_none() {
        return;
    }
    let (engine, dirty) = {
        let st = shared.lock();
        let Some(s) = st.slots.get(&vault) else { return };
        let Some(e) = s.engine.clone() else { return };
        (e, s.rt.dirty_since.clone())
    };
    let folders = engine.folders().unwrap_or_default();
    let mut watchers = Vec::new();
    for f in folders {
        let Some(path) = f.local_path else { continue };
        let dirty = dirty.clone();
        let weak: Weak<Shared> = Arc::downgrade(shared);
        let handler = move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            if matches!(ev.kind, notify::EventKind::Access(_)) {
                return;
            }
            let ours = ev.paths.iter().all(|p| {
                let s = p.to_string_lossy();
                s.contains(".ufs-tmp-") || s.contains(".ufs-part-") || s.contains("/.ufs/") || s.contains("\\.ufs\\")
            });
            if ours && !ev.paths.is_empty() {
                return;
            }
            let mut d = dirty.lock().unwrap();
            if d.is_none_or(|t| t != 0) {
                *d = Some(now_ms());
            }
            drop(d);
            if let Some(sh) = weak.upgrade() {
                sh.wake.notify_all();
            }
        };
        match notify::recommended_watcher(handler) {
            Ok(mut w) => match w.watch(&path, RecursiveMode::Recursive) {
                Ok(()) => watchers.push(w),
                Err(e) => log::warn!("cannot watch {}: {e}", path.display()),
            },
            Err(e) => log::warn!("cannot create a watcher: {e}"),
        }
    }
    if let Some(s) = shared.lock().slots.get_mut(&vault) {
        s.rt.watchers = watchers;
    }
}

fn interval_ms(set: &Settings, now: u64, last_change: u64, failures: u32) -> u64 {
    if failures > 0 {
        let backoff = 15_000u64.saturating_mul(1 << failures.min(10).saturating_sub(1));
        return backoff.min(set.poll_slow_s.max(15) * 1000);
    }
    let quiet = now.saturating_sub(last_change);
    let s = if quiet < set.fast_window_s * 1000 {
        set.poll_fast_s
    } else if quiet > set.slow_after_s * 1000 {
        set.poll_slow_s
    } else {
        set.poll_normal_s
    };
    s.max(1) * 1000
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Full,
    Poll,
}

const PRUNE_EVERY_MS: u64 = 24 * 3600 * 1000;

/// Runs one pass of a vault (also used by the `sync.now` command).
/// `full = false` first asks the storage whether anything changed.
pub(crate) fn run_sync(shared: &Arc<Shared>, vault: VaultId, full: bool) -> ApiResult<SyncReport> {
    let engine = {
        let mut st = shared.lock();
        let s = st.slots.get_mut(&vault).ok_or_else(|| ApiError::not_found("no such vault on this computer"))?;
        let e = s.engine.clone().ok_or_else(|| s.open_error.clone().unwrap_or_else(|| ApiError::new(crate::codes::LOCKED, "the vault is locked")))?;
        s.rt.syncing = true;
        if full {
            *s.rt.dirty_since.lock().unwrap() = None;
        }
        e
    };
    let started = now_ms();
    let result: ApiResult<Option<SyncReport>> = (|| {
        if !full && !engine.remote_changed()? {
            return Ok(None);
        }
        shared.emit("sync.started", Some(vault), json!({}));
        Ok(Some(engine.sync_now()?))
    })();
    let now = now_ms();
    let out = {
        let mut st = shared.lock();
        let settings = st.settings.clone();
        let Some(s) = st.slots.get_mut(&vault) else { return Err(ApiError::not_found("vault was removed")) };
        s.rt.syncing = false;
        match result {
            Ok(rep) => {
                s.rt.failures = 0;
                s.rt.last_error = None;
                if let Some(r) = &rep {
                    s.rt.last_sync_ms = started;
                    if !r.idle {
                        s.rt.last_change_ms = now;
                    }
                    s.rt.last_report = Some(r.clone());
                }
                s.rt.next_poll_ms = now + interval_ms(&settings, now, s.rt.last_change_ms, 0);
                Ok(rep)
            }
            Err(e) => {
                s.rt.failures += 1;
                s.rt.last_error = Some(e.clone());
                s.rt.next_poll_ms = now + interval_ms(&settings, now, s.rt.last_change_ms, s.rt.failures);
                if full {
                    // keep the local change pending so it is retried
                    let mut d = s.rt.dirty_since.lock().unwrap();
                    if d.is_none() {
                        *d = Some(now);
                    }
                }
                Err(e)
            }
        }
    };
    // Old versions are kept for the history period; remove expired ones once a day.
    if out.is_ok() {
        let due = {
            let mut st = shared.lock();
            match st.slots.get_mut(&vault) {
                Some(s) if now >= s.rt.last_prune_ms + PRUNE_EVERY_MS => {
                    s.rt.last_prune_ms = now;
                    true
                }
                _ => false,
            }
        };
        if due {
            if let Err(e) = engine.prune_history() {
                log::info!("history cleanup of {vault:?} failed: {e}");
            }
        }
    }
    match &out {
        Ok(Some(r)) => {
            shared.emit("sync.finished", Some(vault), json!({ "report": r }));
            shared.refresh_counts(vault, &engine);
        }
        Ok(None) => {}
        Err(e) => shared.emit("sync.failed", Some(vault), json!({ "error": e })),
    }
    out.map(|r| r.unwrap_or_else(|| SyncReport { idle: true, ..Default::default() }))
}

fn run(weak: Weak<Shared>) {
    loop {
        let Some(shared) = weak.upgrade() else { return };
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let now = now_ms();
        let job = {
            let st = shared.lock();
            let set = &st.settings;
            let mut pick = None;
            if !set.paused {
                for (v, s) in &st.slots {
                    if s.engine.is_none() || s.rt.syncing {
                        continue;
                    }
                    let dirty = *s.rt.dirty_since.lock().unwrap();
                    let local = dirty.is_some_and(|t| now >= t + set.debounce_ms) && (s.rt.failures == 0 || now >= s.rt.next_poll_ms);
                    let rescan = now >= s.rt.last_sync_ms + set.rescan_s * 1000 && now >= s.rt.next_poll_ms;
                    let poll = now >= s.rt.next_poll_ms;
                    if local || rescan {
                        pick = Some((*v, Job::Full));
                        break;
                    }
                    if poll && pick.is_none() {
                        pick = Some((*v, Job::Poll));
                    }
                }
            }
            pick
        };
        match job {
            Some((vault, job)) => {
                if let Err(e) = run_sync(&shared, vault, job == Job::Full) {
                    log::info!("sync of {vault:?} failed: {e}");
                }
            }
            None => {
                let st = shared.lock();
                let _ = shared.wake.wait_timeout(st, Duration::from_millis(1000)).unwrap();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adaptive_interval() {
        let s = Settings::default();
        let now = 10_000_000_000;
        assert_eq!(interval_ms(&s, now, now - 1000, 0), 10_000);
        assert_eq!(interval_ms(&s, now, now - 600_000, 0), 30_000);
        assert_eq!(interval_ms(&s, now, now - 7_200_000, 0), 300_000);
        assert_eq!(interval_ms(&s, now, now, 1), 15_000);
        assert_eq!(interval_ms(&s, now, now, 3), 60_000);
        assert_eq!(interval_ms(&s, now, now, 30), 300_000);
    }
}

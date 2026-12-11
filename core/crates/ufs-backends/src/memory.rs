//! In-memory backend for tests. Can be shared between several simulated devices and can
//! inject failures to test interrupted uploads.

use crate::{Backend, BackendError, Change, ObjectInfo, Result, check_path};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct State {
    objects: BTreeMap<String, (Vec<u8>, u64)>,
    /// When `Some(n)`, the n-th following write fails (0 = the next one).
    fail_write_in: Option<u64>,
}

/// Cloneable handle; clones share the same storage.
#[derive(Clone, Default)]
pub struct MemoryBackend {
    state: Arc<Mutex<State>>,
    version: Arc<AtomicU64>,
    requests: Arc<AtomicU64>,
}

impl MemoryBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Makes the `n`-th next object write fail (simulates a connection drop mid-batch).
    pub fn fail_write_after(&self, n: u64) {
        self.state.lock().unwrap().fail_write_in = Some(n);
    }

    /// Number of requests served (to check polling cost).
    pub fn requests(&self) -> u64 {
        self.requests.load(Ordering::Relaxed)
    }

    /// Total stored bytes.
    pub fn stored_bytes(&self) -> u64 {
        self.state.lock().unwrap().objects.values().map(|(d, _)| d.len() as u64).sum()
    }

    /// All object paths (for assertions in tests).
    pub fn paths(&self) -> Vec<String> {
        self.state.lock().unwrap().objects.keys().cloned().collect()
    }
}

impl Backend for MemoryBackend {
    fn kind(&self) -> &'static str {
        "memory"
    }

    fn describe(&self) -> String {
        "memory".into()
    }

    fn get(&self, path: &str) -> Result<Option<Vec<u8>>> {
        check_path(path)?;
        self.requests.fetch_add(1, Ordering::Relaxed);
        Ok(self.state.lock().unwrap().objects.get(path).map(|(d, _)| d.clone()))
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        let st = self.state.lock().unwrap();
        Ok(st
            .objects
            .range(prefix.to_string()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, (d, v))| ObjectInfo { path: k.clone(), size: d.len() as u64, etag: v.to_string() })
            .collect())
    }

    fn apply(&self, changes: Vec<Change>) -> Result<()> {
        for c in &changes {
            check_path(c.path())?;
        }
        for c in changes {
            self.requests.fetch_add(1, Ordering::Relaxed);
            let mut st = self.state.lock().unwrap();
            if let Some(n) = st.fail_write_in {
                if n == 0 {
                    st.fail_write_in = None;
                    return Err(BackendError::Network("simulated connection drop".into()));
                }
                st.fail_write_in = Some(n - 1);
            }
            match c {
                Change::Put { path, data } => {
                    let v = self.version.fetch_add(1, Ordering::Relaxed) + 1;
                    st.objects.insert(path, (data, v));
                }
                Change::Delete { path } => {
                    st.objects.remove(&path);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conformance() {
        crate::tests::conformance(&MemoryBackend::new());
    }

    #[test]
    fn injected_failure() {
        let b = MemoryBackend::new();
        b.fail_write_after(1);
        let r = b.apply(vec![
            Change::Put { path: "a".into(), data: vec![1] },
            Change::Put { path: "b".into(), data: vec![2] },
        ]);
        assert!(r.is_err());
        assert!(b.get("a").unwrap().is_some());
        assert!(b.get("b").unwrap().is_none());
    }
}

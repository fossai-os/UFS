//! Storage backends.
//!
//! A backend stores opaque objects under `/`-separated paths relative to the vault root.
//! The engine never relies on locking: every device writes only its own objects, and each
//! [`Backend::apply`] batch is ordered so that a partially applied batch is harmless
//! (packs first, then the journal segment, the head marker last).

pub mod gdrive;
pub mod git;
pub mod github;
pub mod http;
pub mod local;
pub mod memory;
pub mod oauth;
pub mod svn;
pub mod webdav;
pub mod yandex;

pub use gdrive::{GDriveBackend, GDriveConfig};
pub use git::{GitAuth, GitBackend, GitConfig};
pub use github::{GitHubBackend, GitHubConfig};
pub use local::LocalFolderBackend;
pub use memory::MemoryBackend;
pub use oauth::OAuthToken;
pub use svn::{SvnBackend, SvnConfig};
pub use webdav::{WebDavBackend, WebDavConfig, WebDavFlavor};
pub use yandex::{YandexConfig, YandexDiskBackend};

use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("access denied: {0}")]
    Auth(String),
    #[error("storage is full: {0}")]
    Quota(String),
    #[error("too many requests, retry later")]
    RateLimited { retry_after: Option<Duration> },
    #[error("object is too large for this storage: {0}")]
    TooLarge(String),
    #[error("conflicting concurrent update: {0}")]
    Conflict(String),
    #[error("network: {0}")]
    Network(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Other(String),
}

impl BackendError {
    /// Errors that are worth retrying later without user action.
    pub fn is_transient(&self) -> bool {
        matches!(self, BackendError::RateLimited { .. } | BackendError::Network(_) | BackendError::Conflict(_))
    }
}

pub type Result<T> = std::result::Result<T, BackendError>;

/// Metadata of a stored object.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectInfo {
    pub path: String,
    pub size: u64,
    /// Anything that changes when the content changes (ETag, sha, mtime+size…).
    pub etag: String,
}

/// One step of a write batch.
#[derive(Debug, Clone)]
pub enum Change {
    Put { path: String, data: Vec<u8> },
    Delete { path: String },
}

impl Change {
    pub fn path(&self) -> &str {
        match self {
            Change::Put { path, .. } | Change::Delete { path } => path,
        }
    }
}

/// What is known about space and limits. `None` = unknown / unlimited.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capacity {
    pub total: Option<u64>,
    pub used: Option<u64>,
    pub free: Option<u64>,
    /// Largest single object accepted.
    pub max_object: Option<u64>,
    /// Size after which the provider recommends to stop (e.g. GitHub repository 1–5 GB).
    pub soft_limit: Option<u64>,
    /// Size after which writes fail.
    pub hard_limit: Option<u64>,
    /// API requests allowed per hour.
    pub api_per_hour: Option<u32>,
    /// Upload limit per day in bytes.
    pub daily_upload: Option<u64>,
    /// Human-readable remarks shown to the user.
    pub notes: Vec<String>,
}

pub trait Backend: Send + Sync {
    /// Short provider name: `memory`, `local`, `github`, …
    fn kind(&self) -> &'static str;

    /// Human-readable location for messages ("F:\\UFS-vault", "github.com/user/repo").
    fn describe(&self) -> String;

    /// Whole object, or `None` if it does not exist.
    fn get(&self, path: &str) -> Result<Option<Vec<u8>>>;

    /// Part of an object. Backends that support HTTP ranges override this.
    fn get_range(&self, path: &str, offset: u64, len: u64) -> Result<Vec<u8>> {
        let all = self.get(path)?.ok_or_else(|| BackendError::NotFound(path.to_string()))?;
        let start = offset as usize;
        let end = start.checked_add(len as usize).filter(|&e| e <= all.len());
        match end {
            Some(end) => Ok(all[start..end].to_vec()),
            None => Err(BackendError::Other(format!("range {offset}+{len} outside {path} ({} bytes)", all.len()))),
        }
    }

    /// All objects whose path starts with `prefix` (recursive).
    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>>;

    /// Applies changes in the given order. Git-like backends make the batch one atomic commit.
    fn apply(&self, changes: Vec<Change>) -> Result<()>;

    /// A cheap value that changes whenever any device head changes. This is what is polled.
    /// Default: digest of the listing of `devices/*/head`.
    fn change_marker(&self) -> Result<String> {
        let mut heads: Vec<ObjectInfo> = self.list("devices/")?.into_iter().filter(|o| o.path.ends_with("/head")).collect();
        heads.sort_by(|a, b| a.path.cmp(&b.path));
        let mut h = blake3::Hasher::new();
        for o in heads {
            h.update(o.path.as_bytes());
            h.update(&o.size.to_le_bytes());
            h.update(o.etag.as_bytes());
        }
        Ok(h.finalize().to_hex()[..16].to_string())
    }

    /// Space and limits.
    fn capacity(&self) -> Result<Capacity> {
        Ok(Capacity::default())
    }

    /// How many objects may be uploaded at the same time. Clouds that throttle every connection
    /// (Yandex Disk: ~1 Mbit/s per upload) are fast only with many parallel uploads. Backends
    /// whose `apply` is a commit (git, SVN) must keep 1.
    fn upload_streams(&self) -> usize {
        1
    }

    /// Preferred pack size, if the provider needs something else than the default (small packs
    /// keep many parallel uploads within a reasonable amount of memory).
    fn pack_size_hint(&self) -> Option<usize> {
        None
    }
}

/// Checks that a backend path is relative and clean (defence against path traversal).
pub fn check_path(path: &str) -> Result<()> {
    let bad = path.is_empty()
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains('\0')
        || path.split('/').any(|p| p.is_empty() || p == "." || p == "..");
    if bad { Err(BackendError::Other(format!("invalid storage path {path:?}"))) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        assert!(check_path("devices/abc/head").is_ok());
        for bad in ["", "/x", "a//b", "a/../b", "a\\b", "./a"] {
            assert!(check_path(bad).is_err(), "{bad}");
        }
    }

    /// Generic behaviour every backend must have; run by each backend's tests.
    pub(crate) fn conformance(b: &dyn Backend) {
        assert_eq!(b.get("devices/x/head").unwrap(), None);
        let m0 = b.change_marker().unwrap();
        b.apply(vec![
            Change::Put { path: "packs/aa/p1.ufp".into(), data: b"0123456789".to_vec() },
            Change::Put { path: "devices/x/log/000000000001".into(), data: b"seg".to_vec() },
            Change::Put { path: "devices/x/head".into(), data: b"h1".to_vec() },
        ])
        .unwrap();
        assert_eq!(b.get("devices/x/head").unwrap().unwrap(), b"h1");
        assert_eq!(b.get_range("packs/aa/p1.ufp", 2, 3).unwrap(), b"234");
        assert!(b.get_range("packs/aa/p1.ufp", 8, 5).is_err());
        let m1 = b.change_marker().unwrap();
        assert_ne!(m0, m1);
        assert_eq!(b.change_marker().unwrap(), m1, "marker is stable without changes");
        let mut l: Vec<String> = b.list("devices/").unwrap().into_iter().map(|o| o.path).collect();
        l.sort();
        assert_eq!(l, vec!["devices/x/head", "devices/x/log/000000000001"]);
        b.apply(vec![Change::Put { path: "devices/x/head".into(), data: b"h2".to_vec() }]).unwrap();
        assert_ne!(b.change_marker().unwrap(), m1);
        b.apply(vec![Change::Delete { path: "packs/aa/p1.ufp".into() }, Change::Delete { path: "missing".into() }]).unwrap();
        assert_eq!(b.get("packs/aa/p1.ufp").unwrap(), None);
        assert!(b.apply(vec![Change::Put { path: "../evil".into(), data: vec![] }]).is_err());
    }
}

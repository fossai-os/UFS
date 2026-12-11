//! Data types shared by the engine modules.

use crate::settings::FolderSettings;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use ufs_format::journal::{FileEntry, FolderDef};
use ufs_format::{DeviceId, FolderId, Hlc, VersionVector};

/// One version of a path as published by some device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteVersion {
    pub device: DeviceId,
    /// `None` = deleted.
    pub entry: Option<FileEntry>,
    pub vv: VersionVector,
    pub hlc: Hlc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderState {
    /// Exists in the vault but is not connected to a local folder on this computer.
    Unconnected,
    /// Being connected to a non-empty local folder: waiting for the user's choice.
    AwaitingFirstConnect,
    Active,
    Paused,
    /// The local folder is missing (unplugged disk, renamed folder…). Nothing is deleted.
    Unavailable,
}

impl FolderState {
    pub fn as_str(self) -> &'static str {
        match self {
            FolderState::Unconnected => "unconnected",
            FolderState::AwaitingFirstConnect => "awaiting_first_connect",
            FolderState::Active => "active",
            FolderState::Paused => "paused",
            FolderState::Unavailable => "unavailable",
        }
    }
    pub fn parse(s: &str) -> FolderState {
        match s {
            "awaiting_first_connect" => FolderState::AwaitingFirstConnect,
            "active" => FolderState::Active,
            "paused" => FolderState::Paused,
            "unavailable" => FolderState::Unavailable,
            _ => FolderState::Unconnected,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FolderRow {
    pub def: FolderDef,
    pub removed: bool,
    pub local_path: Option<PathBuf>,
    pub state: FolderState,
    pub settings: FolderSettings,
}

/// What this device knows about one path of a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub folder: FolderId,
    pub path: String,
    /// Agreed current version (`None` = deleted).
    pub entry: Option<FileEntry>,
    pub vv: VersionVector,
    pub hlc: Hlc,
    /// The file exists on this computer as of the last scan / write.
    pub local_present: bool,
    /// Size and mtime observed on this computer after the last scan / write.
    pub local_size: Option<i64>,
    pub local_mtime: Option<i64>,
    /// The disk does not reflect `entry` yet (download or local delete pending).
    pub need_download: bool,
    /// Publish the local content at the next scan even if unchanged (used to settle conflicts).
    pub force_put: bool,
    /// Never materialize this path here (e.g. name impossible on this OS, user chose to skip).
    pub skip: bool,
}

impl FileRow {
    pub fn new(folder: FolderId, path: String, hlc: Hlc) -> Self {
        FileRow {
            folder,
            path,
            entry: None,
            vv: VersionVector::new(),
            hlc,
            local_present: false,
            local_size: None,
            local_mtime: None,
            need_download: false,
            force_put: false,
            skip: false,
        }
    }

    pub fn as_remote(&self, device: DeviceId) -> RemoteVersion {
        RemoteVersion { device, entry: self.entry.clone(), vv: self.vv.clone(), hlc: self.hlc }
    }
}

/// Same content (both deleted, or same kind and same content hash)?
pub fn same_content(a: &Option<FileEntry>, b: &Option<FileEntry>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => x.kind == y.kind && x.hash == y.hash,
        _ => false,
    }
}

/// Short summary returned by one synchronization pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncReport {
    pub uploaded_files: usize,
    pub uploaded_bytes: u64,
    pub downloaded_files: usize,
    pub downloaded_bytes: u64,
    pub deleted_local: usize,
    pub published_ops: usize,
    pub remote_segments: usize,
    pub new_questions: usize,
    /// Per-file problems that did not stop the pass (locked files, …).
    pub errors: Vec<String>,
    /// `true` if nothing changed anywhere.
    pub idle: bool,
    /// `true` if an answer was recorded while a pass was running; the running pass (or the
    /// next one) carries it out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deferred: bool,
}

/// Where a running synchronization pass is. `bytes_done / bytes_total` is the share of the
/// current phase; files are counted when they are finished.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncProgress {
    /// `checking` (reading what other computers changed), `uploading`, `downloading` or `idle`.
    pub phase: String,
    pub files_total: u64,
    pub files_done: u64,
    pub bytes_total: u64,
    pub bytes_done: u64,
    /// Path (inside its folder) of the file being processed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

/// Shared between the pass (writer) and the API (reader, notification hook).
pub struct ProgressCell {
    /// progress, processed bytes, bytes not in the storage yet (0 = pack being filled, n = upload n)
    state: std::sync::Mutex<(SyncProgress, u64, std::collections::HashMap<u64, u64>)>,
    hook: std::sync::Mutex<Option<std::sync::Arc<dyn Fn(&SyncProgress) + Send + Sync>>>,
    last: std::sync::Mutex<std::time::Instant>,
}

impl Default for ProgressCell {
    fn default() -> Self {
        ProgressCell {
            state: std::sync::Mutex::new((SyncProgress { phase: "idle".into(), ..Default::default() }, 0, Default::default())),
            hook: std::sync::Mutex::new(None),
            last: std::sync::Mutex::new(std::time::Instant::now()),
        }
    }
}

impl ProgressCell {
    pub fn set_hook(&self, hook: Option<std::sync::Arc<dyn Fn(&SyncProgress) + Send + Sync>>) {
        *self.hook.lock().unwrap_or_else(|p| p.into_inner()) = hook;
    }

    pub fn get(&self) -> SyncProgress {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).0.clone()
    }

    #[allow(clippy::type_complexity)]
    fn update(&self, force: bool, f: impl FnOnce(&mut (SyncProgress, u64, std::collections::HashMap<u64, u64>))) {
        let snapshot = {
            let mut st = self.state.lock().unwrap_or_else(|p| p.into_inner());
            f(&mut st);
            let unsent: u64 = st.2.values().sum();
            st.0.bytes_done = st.1.saturating_sub(unsent);
            st.0.clone()
        };
        {
            let mut last = self.last.lock().unwrap_or_else(|p| p.into_inner());
            if !force && last.elapsed() < std::time::Duration::from_millis(300) {
                return;
            }
            *last = std::time::Instant::now();
        }
        let hook = self.hook.lock().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(h) = hook {
            h(&snapshot);
        }
    }

    /// Starts a phase with known totals.
    pub fn phase(&self, phase: &str, files_total: u64, bytes_total: u64) {
        self.update(true, |st| *st = (SyncProgress { phase: phase.into(), files_total, bytes_total, ..Default::default() }, 0, Default::default()));
    }

    pub fn current(&self, path: &str) {
        self.update(false, |st| st.0.current = Some(path.to_string()));
    }

    /// `n` more bytes of file content were read (and either found in the storage or queued).
    pub fn processed(&self, n: u64) {
        self.update(false, |st| st.1 += n);
    }

    /// How many of the processed bytes are not in the storage yet: part 0 is the pack being
    /// filled, other parts are packs being uploaded (0 bytes removes the part).
    pub fn unsent(&self, part: u64, n: u64) {
        self.update(false, |st| {
            if n == 0 {
                st.2.remove(&part);
            } else {
                st.2.insert(part, n);
            }
        });
    }

    pub fn file_done(&self) {
        self.update(false, |st| st.0.files_done += 1);
    }

    pub fn idle(&self) {
        self.update(true, |st| *st = (SyncProgress { phase: "idle".into(), ..Default::default() }, 0, Default::default()));
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

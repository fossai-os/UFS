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
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

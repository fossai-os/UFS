//! Device journals (append-only operation logs).
//!
//! Each device appends numbered, sealed segments with its own operations to
//! `devices/<dev>/log/<seq>`, and after every append rewrites its small `devices/<dev>/head`.
//! Other devices poll the heads; when a head changes they download the new segments.

use crate::chunk::ChunkId;
use crate::codec::{open_json, seal_json};
use crate::pack::{PackEntry, PackId};
use crate::{DeviceId, FolderId, FormatError, Hlc, QuestionId, Result, VersionVector};
use serde::{Deserialize, Serialize};
use ufs_crypto::Keys;

/// Piece of file content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkRef {
    pub id: ChunkId,
    pub len: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EntryKind {
    File,
    Dir,
    /// Symbolic link; stored, recreated only where the folder settings allow it.
    Symlink { target: String },
}

/// State of one file or directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    #[serde(flatten)]
    pub kind: EntryKind,
    pub size: u64,
    /// Modification time, Unix ms.
    pub mtime_ms: i64,
    /// Keyed BLAKE3 of the whole content (hex); empty for directories.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chunks: Vec<ChunkRef>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub readonly: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub executable: bool,
}

/// Well-known user folders: matched to the local equivalent on every computer/OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KnownFolder {
    Desktop,
    Documents,
    Downloads,
    Pictures,
    Music,
    Videos,
}

/// A synchronized folder as shared by all devices (local paths are per device and not stored here).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderDef {
    pub id: FolderId,
    /// Name shown to the user, e.g. "Рабочий стол".
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known: Option<KnownFolder>,
    pub created_by: DeviceId,
    pub created: Hlc,
}

/// How the user answered a question. Broadcast so that other devices apply the same decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub question: QuestionId,
    pub folder: FolderId,
    pub path: String,
    /// Machine-readable choice (`keep_local`, `keep_remote`, `keep_both`, …).
    pub choice: String,
    /// Version that supersedes all versions involved in the conflict.
    pub version: VersionVector,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// File/dir created or changed.
    Put { folder: FolderId, path: String, entry: FileEntry, version: VersionVector, hlc: Hlc },
    /// File/dir deleted (tombstone).
    Delete { folder: FolderId, path: String, version: VersionVector, hlc: Hlc },
    /// Folder added to the vault or renamed.
    FolderPut { def: FolderDef, hlc: Hlc },
    /// Folder removed from the vault (local copies are kept).
    FolderRemove { folder: FolderId, hlc: Hlc },
    /// A question answered by the user.
    Resolve { resolution: Resolution, hlc: Hlc },
    /// A pack was uploaded: where its chunks live. Always precedes the `Put`s that use them.
    Pack { pack: PackId, entries: Vec<PackEntry>, hlc: Hlc },
}

impl Op {
    pub fn hlc(&self) -> &Hlc {
        match self {
            Op::Put { hlc, .. }
            | Op::Delete { hlc, .. }
            | Op::FolderPut { hlc, .. }
            | Op::FolderRemove { hlc, .. }
            | Op::Resolve { hlc, .. }
            | Op::Pack { hlc, .. } => hlc,
        }
    }
}

/// One journal segment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub device: DeviceId,
    pub seq: u64,
    pub ops: Vec<Op>,
}

/// The small object that other devices poll.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub device: DeviceId,
    /// Human-readable device name ("ПК-ДОМ"), used in messages to the user.
    pub device_name: String,
    /// Last written segment (0 = none yet).
    pub seq: u64,
    /// Latest snapshot, if any; segments up to `snapshot_seq` may be deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_seq: Option<u64>,
    pub updated_ms: u64,
    pub format_version: u32,
}

pub fn device_dir(device: &DeviceId) -> String {
    format!("devices/{device}")
}

pub fn head_path(device: &DeviceId) -> String {
    format!("devices/{device}/head")
}

/// Segments are zero-padded so that a plain listing is sorted.
pub fn segment_path(device: &DeviceId, seq: u64) -> String {
    format!("devices/{device}/log/{seq:012}")
}

pub fn snapshot_path(device: &DeviceId, seq: u64) -> String {
    format!("devices/{device}/snap/{seq:012}")
}

fn aad(kind: &str, device: &DeviceId, seq: u64) -> Vec<u8> {
    format!("ufs-{kind}:{device}:{seq}").into_bytes()
}

pub fn seal_segment(keys: &Keys, s: &Segment) -> Result<Vec<u8>> {
    seal_json(&keys.meta, &aad("log", &s.device, s.seq), s)
}

/// Opens a segment and checks that it really is the one expected at this location.
pub fn open_segment(keys: &Keys, device: &DeviceId, seq: u64, blob: &[u8]) -> Result<Segment> {
    let s: Segment = open_json(&keys.meta, &aad("log", device, seq), blob)?;
    if s.device != *device || s.seq != seq {
        return Err(FormatError::Damaged(format!("segment {device}/{seq} has foreign content")));
    }
    Ok(s)
}

pub fn seal_head(keys: &Keys, h: &Head) -> Result<Vec<u8>> {
    seal_json(&keys.head, &aad("head", &h.device, 0), h)
}

pub fn open_head(keys: &Keys, device: &DeviceId, blob: &[u8]) -> Result<Head> {
    let h: Head = open_json(&keys.head, &aad("head", device, 0), blob)?;
    if h.device != *device {
        return Err(FormatError::Damaged(format!("head of {device} has foreign content")));
    }
    Ok(h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Clock;
    use ufs_crypto::Key;

    #[test]
    fn segment_and_head_roundtrip() {
        let keys = Keys::derive(&Key::random(), b"v");
        let dev = DeviceId::random();
        let folder = FolderId::random();
        let mut clock = Clock::new(dev);
        let mut v = VersionVector::new();
        v.bump(dev);
        let seg = Segment {
            device: dev,
            seq: 1,
            ops: vec![
                Op::FolderPut {
                    def: FolderDef { id: folder, name: "Рабочий стол".into(), known: Some(KnownFolder::Desktop), created_by: dev, created: clock.tick(1) },
                    hlc: clock.tick(1),
                },
                Op::Put {
                    folder,
                    path: "Отчёт.docx".into(),
                    entry: FileEntry {
                        kind: EntryKind::File,
                        size: 3,
                        mtime_ms: 5,
                        hash: "ab".into(),
                        chunks: vec![ChunkRef { id: ChunkId([1; 32]), len: 3 }],
                        readonly: false,
                        executable: false,
                    },
                    version: v.clone(),
                    hlc: clock.tick(2),
                },
                Op::Delete { folder, path: "old.txt".into(), version: v, hlc: clock.tick(3) },
            ],
        };
        let blob = seal_segment(&keys, &seg).unwrap();
        assert_eq!(open_segment(&keys, &dev, 1, &blob).unwrap(), seg);
        assert!(open_segment(&keys, &dev, 2, &blob).is_err(), "segment bound to its sequence");
        assert!(open_segment(&keys, &DeviceId::random(), 1, &blob).is_err(), "segment bound to its device");

        let head = Head { device: dev, device_name: "ПК-ДОМ".into(), seq: 1, snapshot_seq: None, updated_ms: 9, format_version: 1 };
        let hb = seal_head(&keys, &head).unwrap();
        assert_eq!(open_head(&keys, &dev, &hb).unwrap(), head);
        assert!(open_head(&keys, &DeviceId::random(), &hb).is_err());
    }

    #[test]
    fn paths_sort_lexicographically() {
        let d = DeviceId::random();
        assert!(segment_path(&d, 9) < segment_path(&d, 10));
        assert!(head_path(&d).ends_with("/head"));
    }

    #[test]
    fn entry_json_is_compact() {
        let e = FileEntry { kind: EntryKind::Dir, size: 0, mtime_ms: 0, hash: String::new(), chunks: vec![], readonly: false, executable: false };
        let j = serde_json::to_string(&e).unwrap();
        assert_eq!(j, r#"{"type":"dir","size":0,"mtime_ms":0}"#);
        assert_eq!(serde_json::from_str::<FileEntry>(&j).unwrap(), e);
    }
}

//! Packs: many sealed chunks in one storage object.
//!
//! Small objects are expensive on every provider (one request each, git trees grow), and big
//! objects hit size limits (GitHub warns at 50 MB and refuses 100 MB). Packs of ≤ 45 MB solve both.
//!
//! ```text
//! "UFSPACK1"                         8 bytes
//! blob 0 | blob 1 | …                sealed chunks, back to back
//! sealed index                        list of (chunk id, offset, length, plain length)
//! index length (u32 LE)              4 bytes
//! "UFSPEND1"                         8 bytes
//! ```
//! The index is also stored separately (in device indexes) so a reader normally needs only
//! a ranged download of one blob; the embedded index makes a pack self-describing for repair.

use crate::chunk::{ChunkId, EncodedChunk};
use crate::{FormatError, Result};
use serde::{Deserialize, Serialize};
use std::fmt;
use ufs_crypto::{Keys, open, random_bytes, seal};

pub const PACK_MAGIC: &[u8; 8] = b"UFSPACK1";
pub const PACK_END: &[u8; 8] = b"UFSPEND1";
/// Default pack size: below GitHub's 50 MB warning, below Nextcloud's 100 MiB chunking threshold.
pub const DEFAULT_PACK_TARGET: usize = 45 * 1000 * 1000;
const ENTRY_LEN: usize = 32 + 8 + 4 + 4;

/// Random pack name (16 bytes, hex).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PackId(#[serde(with = "hex16")] pub [u8; 16]);

impl PackId {
    pub fn random() -> Self {
        PackId(random_bytes())
    }
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
    pub fn from_hex(s: &str) -> Option<Self> {
        let v = hex::decode(s).ok()?;
        <[u8; 16]>::try_from(v.as_slice()).ok().map(PackId)
    }
    /// Storage path relative to the vault root: `packs/ab/ab12…ef.ufp`.
    pub fn storage_path(&self) -> String {
        let h = self.to_hex();
        format!("packs/{}/{}.ufp", &h[..2], h)
    }
}

impl fmt::Debug for PackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PackId({})", &self.to_hex()[..8])
    }
}

impl fmt::Display for PackId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

mod hex16 {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &[u8; 16], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(v))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 16], D::Error> {
        let v = hex::decode(String::deserialize(d)?).map_err(serde::de::Error::custom)?;
        <[u8; 16]>::try_from(v.as_slice()).map_err(|_| serde::de::Error::custom("expected 16 bytes"))
    }
}

/// Where a chunk lives inside a pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackEntry {
    pub id: ChunkId,
    /// Offset of the sealed blob from the start of the pack file.
    pub offset: u64,
    /// Length of the sealed blob.
    pub len: u32,
    /// Length of the chunk plaintext.
    pub plain_len: u32,
}

/// Accumulates chunks until the pack reaches its target size.
pub struct PackWriter {
    id: PackId,
    target: usize,
    buf: Vec<u8>,
    entries: Vec<PackEntry>,
}

impl PackWriter {
    pub fn new(target: usize) -> Self {
        let mut buf = Vec::with_capacity(target.min(64 * 1024 * 1024));
        buf.extend_from_slice(PACK_MAGIC);
        PackWriter { id: PackId::random(), target, buf, entries: Vec::new() }
    }

    pub fn id(&self) -> PackId {
        self.id
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len_bytes(&self) -> usize {
        self.buf.len()
    }

    pub fn contains(&self, id: &ChunkId) -> bool {
        self.entries.iter().any(|e| &e.id == id)
    }

    /// `true` if `chunk` still fits. An empty pack accepts any chunk.
    pub fn fits(&self, chunk: &EncodedChunk) -> bool {
        self.is_empty() || self.buf.len() + chunk.blob.len() + (self.entries.len() + 1) * ENTRY_LEN + 128 <= self.target
    }

    /// Appends a chunk. The caller checks [`PackWriter::fits`] first.
    pub fn add(&mut self, chunk: &EncodedChunk) {
        self.entries.push(PackEntry {
            id: chunk.id,
            offset: self.buf.len() as u64,
            len: chunk.blob.len() as u32,
            plain_len: chunk.plain_len,
        });
        self.buf.extend_from_slice(&chunk.blob);
    }

    /// Finalizes the pack: returns its id, the bytes to upload and the index entries.
    pub fn finish(mut self, keys: &Keys) -> (PackId, Vec<u8>, Vec<PackEntry>) {
        let mut raw = Vec::with_capacity(self.entries.len() * ENTRY_LEN);
        for e in &self.entries {
            raw.extend_from_slice(&e.id.0);
            raw.extend_from_slice(&e.offset.to_le_bytes());
            raw.extend_from_slice(&e.len.to_le_bytes());
            raw.extend_from_slice(&e.plain_len.to_le_bytes());
        }
        let sealed = seal(&keys.meta, &index_aad(&self.id), &raw);
        self.buf.extend_from_slice(&sealed);
        self.buf.extend_from_slice(&(sealed.len() as u32).to_le_bytes());
        self.buf.extend_from_slice(PACK_END);
        (self.id, self.buf, self.entries)
    }
}

fn index_aad(id: &PackId) -> Vec<u8> {
    let mut v = b"ufs-pack-index:".to_vec();
    v.extend_from_slice(&id.0);
    v
}

/// Reads the embedded index of a complete pack file.
pub fn read_index(keys: &Keys, id: &PackId, pack: &[u8]) -> Result<Vec<PackEntry>> {
    let damaged = |m: &str| FormatError::Damaged(format!("pack {id:?}: {m}"));
    if pack.len() < 20 || &pack[..8] != PACK_MAGIC || &pack[pack.len() - 8..] != PACK_END {
        return Err(damaged("bad magic"));
    }
    let len_pos = pack.len() - 12;
    let idx_len = u32::from_le_bytes(pack[len_pos..len_pos + 4].try_into().unwrap()) as usize;
    if idx_len > len_pos - 8 {
        return Err(damaged("bad index length"));
    }
    let raw = open(&keys.meta, &index_aad(id), &pack[len_pos - idx_len..len_pos])?;
    if raw.len() % ENTRY_LEN != 0 {
        return Err(damaged("bad index size"));
    }
    let data_end = (len_pos - idx_len) as u64;
    raw.chunks_exact(ENTRY_LEN)
        .map(|e| {
            let entry = PackEntry {
                id: ChunkId(e[..32].try_into().unwrap()),
                offset: u64::from_le_bytes(e[32..40].try_into().unwrap()),
                len: u32::from_le_bytes(e[40..44].try_into().unwrap()),
                plain_len: u32::from_le_bytes(e[44..48].try_into().unwrap()),
            };
            if entry.offset < 8 || entry.offset + entry.len as u64 > data_end {
                return Err(damaged("entry out of range"));
            }
            Ok(entry)
        })
        .collect()
}

/// The sealed blob of one entry inside a complete pack file.
pub fn blob<'a>(pack: &'a [u8], entry: &PackEntry) -> Result<&'a [u8]> {
    let start = entry.offset as usize;
    let end = start + entry.len as usize;
    pack.get(start..end).ok_or_else(|| FormatError::Damaged("pack entry out of range".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{decode_chunk, encode_chunk};
    use ufs_crypto::Key;

    #[test]
    fn write_read_pack() {
        let keys = Keys::derive(&Key::random(), b"v");
        let mut w = PackWriter::new(DEFAULT_PACK_TARGET);
        let chunks: Vec<_> = (0..20).map(|i| encode_chunk(&keys, format!("chunk {i}").as_bytes(), true)).collect();
        for c in &chunks {
            assert!(w.fits(c));
            w.add(c);
        }
        assert!(w.contains(&chunks[3].id));
        let (id, bytes, entries) = w.finish(&keys);
        let idx = read_index(&keys, &id, &bytes).unwrap();
        assert_eq!(idx, entries);
        for (i, (c, e)) in chunks.iter().zip(&idx).enumerate() {
            assert_eq!(c.id, e.id);
            assert_eq!(decode_chunk(&keys, &e.id, blob(&bytes, e).unwrap()).unwrap(), format!("chunk {i}").into_bytes());
        }
        assert!(read_index(&keys, &PackId::random(), &bytes).is_err(), "index is bound to pack id");
        assert!(id.storage_path().starts_with(&format!("packs/{}/", &id.to_hex()[..2])));
    }

    #[test]
    fn target_size_is_respected() {
        let keys = Keys::derive(&Key::random(), b"v");
        let mut w = PackWriter::new(1000);
        let c = encode_chunk(&keys, &[7u8; 600], false);
        assert!(w.fits(&c), "an empty pack accepts anything");
        w.add(&c);
        assert!(!w.fits(&c));
    }

    #[test]
    fn truncated_pack_is_rejected() {
        let keys = Keys::derive(&Key::random(), b"v");
        let mut w = PackWriter::new(DEFAULT_PACK_TARGET);
        w.add(&encode_chunk(&keys, b"x", true));
        let (id, bytes, _) = w.finish(&keys);
        assert!(read_index(&keys, &id, &bytes[..bytes.len() - 1]).is_err());
        assert!(read_index(&keys, &id, &bytes[1..]).is_err());
    }
}

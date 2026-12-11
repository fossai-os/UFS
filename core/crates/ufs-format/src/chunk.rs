//! Content-defined chunking and chunk encryption.
//!
//! Files are cut with FastCDC (v2020) into chunks of 256 KiB – 4 MiB (1 MiB on average).
//! Cut points depend on content, so inserting bytes at the start of a big file changes only
//! one or two chunks — the rest are deduplicated and are not uploaded again.
//!
//! A chunk on storage: `seal(data_key, "ufs-chunk:"+id, flag || payload)` where `flag` says
//! whether the payload is zstd-compressed.

use crate::{FormatError, Result};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::io::Read;
use ufs_crypto::{Keys, open, seal};

pub const CHUNK_MIN: u32 = 256 * 1024;
pub const CHUNK_AVG: u32 = 1024 * 1024;
pub const CHUNK_MAX: u32 = 4 * 1024 * 1024;

const FLAG_RAW: u8 = 0;
const FLAG_ZSTD: u8 = 1;
/// zstd level for file content: fast, decent ratio.
pub const DATA_ZSTD_LEVEL: i32 = 3;

/// Keyed BLAKE3 hash of the chunk plaintext.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChunkId(pub [u8; 32]);

impl ChunkId {
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }
    pub fn from_hex(s: &str) -> Option<Self> {
        let v = hex::decode(s).ok()?;
        <[u8; 32]>::try_from(v.as_slice()).ok().map(ChunkId)
    }
    fn aad(&self) -> Vec<u8> {
        let mut v = b"ufs-chunk:".to_vec();
        v.extend_from_slice(&self.0);
        v
    }
}

impl fmt::Display for ChunkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for ChunkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ChunkId({})", &self.to_hex()[..12])
    }
}

impl Serialize for ChunkId {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for ChunkId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        ChunkId::from_hex(&s).ok_or_else(|| serde::de::Error::custom("bad chunk id"))
    }
}

/// A chunk ready to be put into a pack.
#[derive(Debug, Clone)]
pub struct EncodedChunk {
    pub id: ChunkId,
    pub plain_len: u32,
    pub blob: Vec<u8>,
}

/// Extensions whose content is already compressed; zstd is not even attempted.
const INCOMPRESSIBLE_EXT: &[&str] = &[
    "zip", "7z", "rar", "gz", "tgz", "bz2", "xz", "zst", "lz4", "cab", "jpg", "jpeg", "png", "gif", "webp", "heic", "avif",
    "mp3", "aac", "ogg", "opus", "flac", "m4a", "mp4", "m4v", "mkv", "mov", "avi", "webm", "wmv", "docx", "xlsx", "pptx",
    "odt", "ods", "odp", "epub", "jar", "apk", "aab", "nupkg", "whl", "msi", "dmg",
];

/// Returns `false` for formats that are already compressed (by file extension).
pub fn worth_compressing(file_name: &str) -> bool {
    match file_name.rsplit_once('.') {
        Some((_, ext)) => !INCOMPRESSIBLE_EXT.contains(&ext.to_ascii_lowercase().as_str()),
        None => true,
    }
}

/// Compresses (if useful) and seals one chunk.
pub fn encode_chunk(keys: &Keys, plaintext: &[u8], try_compress: bool) -> EncodedChunk {
    let id = ChunkId(keys.chunk_id(plaintext));
    let mut payload = Vec::with_capacity(plaintext.len() + 1);
    let compressed = if try_compress { zstd::bulk::compress(plaintext, DATA_ZSTD_LEVEL).ok() } else { None };
    match compressed {
        // keep compression only if it saves at least 3 %
        Some(c) if (c.len() as u64) * 100 < (plaintext.len() as u64) * 97 => {
            payload.push(FLAG_ZSTD);
            payload.extend_from_slice(&c);
        }
        _ => {
            payload.push(FLAG_RAW);
            payload.extend_from_slice(plaintext);
        }
    }
    let blob = seal(&keys.data, &id.aad(), &payload);
    EncodedChunk { id, plain_len: plaintext.len() as u32, blob }
}

/// Opens a chunk and verifies that its content matches its id.
pub fn decode_chunk(keys: &Keys, id: &ChunkId, blob: &[u8]) -> Result<Vec<u8>> {
    let payload = open(&keys.data, &id.aad(), blob)?;
    let (flag, body) = payload.split_first().ok_or_else(|| FormatError::Damaged("empty chunk".into()))?;
    let plain = match *flag {
        FLAG_RAW => body.to_vec(),
        FLAG_ZSTD => zstd::stream::decode_all(body).map_err(|e| FormatError::Damaged(format!("chunk zstd: {e}")))?,
        f => return Err(FormatError::Damaged(format!("unknown chunk flag {f}"))),
    };
    if keys.chunk_id(&plain) != id.0 {
        return Err(FormatError::Damaged(format!("chunk {id:?} content does not match its id")));
    }
    Ok(plain)
}

/// Splits a stream into content-defined chunks.
pub fn chunks<R: Read>(reader: R) -> impl Iterator<Item = Result<Vec<u8>>> {
    fastcdc::v2020::StreamCDC::new(reader, CHUNK_MIN, CHUNK_AVG, CHUNK_MAX).map(|r| match r {
        Ok(c) => Ok(c.data),
        Err(fastcdc::v2020::Error::IoError(e)) => Err(FormatError::Io(e)),
        Err(e) => Err(FormatError::Damaged(format!("chunker: {e}"))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{RngCore, SeedableRng};
    use ufs_crypto::Key;

    fn keys() -> Keys {
        Keys::derive(&Key::random(), b"vault")
    }

    fn random_data(len: usize, seed: u64) -> Vec<u8> {
        let mut v = vec![0u8; len];
        rand::rngs::StdRng::seed_from_u64(seed).fill_bytes(&mut v);
        v
    }

    #[test]
    fn encode_decode_compressible_and_random() {
        let k = keys();
        let text = "строка текста\n".repeat(10_000).into_bytes();
        let e = encode_chunk(&k, &text, true);
        assert!(e.blob.len() < text.len() / 10);
        assert_eq!(decode_chunk(&k, &e.id, &e.blob).unwrap(), text);

        let rnd = random_data(100_000, 1);
        let e = encode_chunk(&k, &rnd, true);
        assert_eq!(e.blob.len(), rnd.len() + 1 + ufs_crypto::SEAL_OVERHEAD, "random data stays raw");
        assert_eq!(decode_chunk(&k, &e.id, &e.blob).unwrap(), rnd);
    }

    #[test]
    fn same_content_same_id_different_vault_different_id() {
        let k = keys();
        let a = encode_chunk(&k, b"abc", true);
        let b = encode_chunk(&k, b"abc", false);
        assert_eq!(a.id, b.id);
        assert_ne!(a.id, encode_chunk(&keys(), b"abc", true).id);
    }

    #[test]
    fn decode_rejects_swapped_blob() {
        let k = keys();
        let a = encode_chunk(&k, b"first", true);
        let b = encode_chunk(&k, b"second", true);
        assert!(decode_chunk(&k, &a.id, &b.blob).is_err());
    }

    #[test]
    fn chunk_sizes_and_reassembly() {
        let data = random_data(9 * 1024 * 1024 + 123, 7);
        let parts: Vec<Vec<u8>> = chunks(data.as_slice()).collect::<Result<_>>().unwrap();
        assert!(parts.len() >= 3);
        for p in &parts[..parts.len() - 1] {
            assert!(p.len() as u32 >= CHUNK_MIN && p.len() as u32 <= CHUNK_MAX);
        }
        assert_eq!(parts.concat(), data);
    }

    #[test]
    fn insertion_at_start_keeps_most_chunks() {
        let k = keys();
        let data = random_data(8 * 1024 * 1024, 3);
        let mut shifted = b"inserted bytes".to_vec();
        shifted.extend_from_slice(&data);
        let ids = |d: &[u8]| -> std::collections::HashSet<ChunkId> {
            chunks(d).map(|c| ChunkId(k.chunk_id(&c.unwrap()))).collect()
        };
        let a = ids(&data);
        let b = ids(&shifted);
        let common = a.intersection(&b).count();
        assert!(common + 2 >= a.len(), "only the first chunks may differ: {common} of {}", a.len());
    }

    #[test]
    fn empty_input_has_no_chunks() {
        assert_eq!(chunks(&b""[..]).count(), 0);
    }

    #[test]
    fn extension_heuristic() {
        assert!(worth_compressing("report.txt"));
        assert!(worth_compressing("Makefile"));
        assert!(!worth_compressing("photo.JPG"));
        assert!(!worth_compressing("archive.tar.gz"));
    }
}

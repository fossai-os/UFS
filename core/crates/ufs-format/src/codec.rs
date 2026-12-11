//! Sealing of metadata objects: `serde_json → zstd → XChaCha20-Poly1305`.

use crate::{FormatError, Result};
use serde::Serialize;
use serde::de::DeserializeOwned;
use ufs_crypto::{Key, open, seal};

/// zstd level for metadata (journals, snapshots, indexes).
pub const META_ZSTD_LEVEL: i32 = 6;

/// Serializes, compresses and seals `value`. `aad` binds the blob to its storage location.
pub fn seal_json<T: Serialize>(key: &Key, aad: &[u8], value: &T) -> Result<Vec<u8>> {
    let json = serde_json::to_vec(value)?;
    let packed = zstd::bulk::compress(&json, META_ZSTD_LEVEL)?;
    Ok(seal(key, aad, &packed))
}

/// Opposite of [`seal_json`].
pub fn open_json<T: DeserializeOwned>(key: &Key, aad: &[u8], blob: &[u8]) -> Result<T> {
    let packed = open(key, aad, blob)?;
    let json = zstd::stream::decode_all(packed.as_slice())
        .map_err(|e| FormatError::Damaged(format!("metadata decompression: {e}")))?;
    Ok(serde_json::from_slice(&json)?)
}

/// Lower-case hex serialization for 32-byte hashes.
pub mod hex32 {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(v: &[u8; 32], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&hex::encode(v))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 32], D::Error> {
        let s = String::deserialize(d)?;
        let v = hex::decode(&s).map_err(serde::de::Error::custom)?;
        <[u8; 32]>::try_from(v.as_slice()).map_err(|_| serde::de::Error::custom("expected 32 bytes"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    struct T {
        a: u32,
        b: String,
    }

    #[test]
    fn json_roundtrip_and_aad() {
        let k = Key::random();
        let v = T { a: 7, b: "привет".repeat(100) };
        let blob = seal_json(&k, b"here", &v).unwrap();
        assert!(blob.len() < 300, "repetitive data must be compressed");
        assert_eq!(open_json::<T>(&k, b"here", &blob).unwrap(), v);
        assert!(open_json::<T>(&k, b"there", &blob).is_err());
    }
}

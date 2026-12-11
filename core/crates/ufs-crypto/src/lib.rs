//! UFS cryptography.
//!
//! * The vault has one random 256-bit **master key**.
//! * The master key is stored in the vault header twice, each copy *wrapped* (encrypted):
//!   - by a key derived from the user's password with **Argon2id** (random per-vault salt);
//!   - by a key derived from the 24-word **recovery phrase** (256 bits of entropy).
//! * Every purpose gets its own subkey derived from the master key with **HKDF-SHA256**.
//! * Data is sealed with **XChaCha20-Poly1305** (random 192-bit nonce, associated data binds
//!   the ciphertext to its place, so blobs cannot be swapped unnoticed).
//! * Chunk identifiers are **keyed BLAKE3** hashes: the storage provider cannot recognise
//!   well-known files by their hash.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use rand::RngCore;
use rand::rngs::OsRng;
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Length of every symmetric key in UFS.
pub const KEY_LEN: usize = 32;
/// Length of an XChaCha20 nonce.
pub const NONCE_LEN: usize = 24;
/// Poly1305 tag length.
pub const TAG_LEN: usize = 16;
/// Version byte that starts every sealed blob.
pub const SEAL_VERSION: u8 = 1;
/// Overhead added by [`seal`]: version byte + nonce + tag.
pub const SEAL_OVERHEAD: usize = 1 + NONCE_LEN + TAG_LEN;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CryptoError {
    /// Wrong password / wrong key, or the data was modified.
    #[error("decryption failed: wrong key or damaged data")]
    Decrypt,
    #[error("unsupported sealed blob version {0}")]
    Version(u8),
    #[error("sealed blob is too short")]
    TooShort,
    #[error("invalid recovery phrase: {0}")]
    Recovery(String),
    #[error("invalid key derivation parameters: {0}")]
    Kdf(String),
}

pub type Result<T> = std::result::Result<T, CryptoError>;

/// A 256-bit secret key. Wiped from memory when dropped.
#[derive(Clone, Zeroize, ZeroizeOnDrop, PartialEq, Eq)]
pub struct Key([u8; KEY_LEN]);

impl Key {
    pub fn random() -> Self {
        let mut k = [0u8; KEY_LEN];
        OsRng.fill_bytes(&mut k);
        Key(k)
    }
    pub fn from_bytes(bytes: [u8; KEY_LEN]) -> Self {
        Key(bytes)
    }
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        <[u8; KEY_LEN]>::try_from(bytes).ok().map(Key)
    }
    pub fn as_bytes(&self) -> &[u8; KEY_LEN] {
        &self.0
    }
}

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(***)")
    }
}

/// Fills a buffer with cryptographically secure random bytes.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    OsRng.fill_bytes(&mut b);
    b
}

// ---------------------------------------------------------------------------------------------
// Sealing
// ---------------------------------------------------------------------------------------------

/// Encrypts and authenticates `plaintext`. `aad` is authenticated but not stored:
/// the same `aad` must be supplied to [`open`].
///
/// Layout: `version(1) || nonce(24) || ciphertext || tag(16)`.
pub fn seal(key: &Key, aad: &[u8], plaintext: &[u8]) -> Vec<u8> {
    let cipher = XChaCha20Poly1305::new(key.as_bytes().into());
    let nonce: [u8; NONCE_LEN] = random_bytes();
    let ct = cipher
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: plaintext, aad })
        .expect("XChaCha20-Poly1305 encryption cannot fail for in-memory buffers");
    let mut out = Vec::with_capacity(1 + NONCE_LEN + ct.len());
    out.push(SEAL_VERSION);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

/// Decrypts a blob produced by [`seal`].
pub fn open(key: &Key, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < SEAL_OVERHEAD {
        return Err(CryptoError::TooShort);
    }
    if sealed[0] != SEAL_VERSION {
        return Err(CryptoError::Version(sealed[0]));
    }
    let cipher = XChaCha20Poly1305::new(key.as_bytes().into());
    let nonce = XNonce::from_slice(&sealed[1..1 + NONCE_LEN]);
    cipher
        .decrypt(nonce, Payload { msg: &sealed[1 + NONCE_LEN..], aad })
        .map_err(|_| CryptoError::Decrypt)
}

// ---------------------------------------------------------------------------------------------
// Password key derivation (Argon2id)
// ---------------------------------------------------------------------------------------------

/// Argon2id parameters, stored in the vault header so they can be raised later.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfParams {
    /// Memory in KiB.
    pub m_kib: u32,
    /// Iterations.
    pub t: u32,
    /// Parallelism.
    pub p: u32,
}

impl KdfParams {
    /// Default for new vaults: 64 MiB, 3 passes, 1 lane (~0.3–0.6 s on a desktop).
    pub const DEFAULT: KdfParams = KdfParams { m_kib: 64 * 1024, t: 3, p: 1 };
    /// Cheap parameters for unit tests only.
    pub const TEST: KdfParams = KdfParams { m_kib: 64, t: 1, p: 1 };
}

impl Default for KdfParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Derives a key-encryption key from a password.
pub fn derive_password_key(password: &str, salt: &[u8], params: KdfParams) -> Result<Key> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let p = Params::new(params.m_kib, params.t, params.p, Some(KEY_LEN))
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, p);
    let mut out = [0u8; KEY_LEN];
    argon
        .hash_password_into(password.as_bytes(), salt, &mut out)
        .map_err(|e| CryptoError::Kdf(e.to_string()))?;
    let key = Key(out);
    out.zeroize();
    Ok(key)
}

// ---------------------------------------------------------------------------------------------
// Recovery phrase (24 BIP-39 English words = 256 bits + 8-bit checksum)
// ---------------------------------------------------------------------------------------------

/// The recovery secret. Shown to the user once as 24 words.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct RecoveryKey([u8; KEY_LEN]);

impl RecoveryKey {
    pub fn random() -> Self {
        RecoveryKey(random_bytes())
    }

    /// 24 space-separated English words.
    pub fn to_phrase(&self) -> String {
        bip39::Mnemonic::from_entropy(&self.0)
            .expect("32 bytes is a valid BIP-39 entropy length")
            .to_string()
    }

    /// Parses a phrase typed by the user: case, extra spaces and line breaks are ignored.
    pub fn from_phrase(phrase: &str) -> Result<Self> {
        let normalized = phrase.split_whitespace().map(|w| w.to_lowercase()).collect::<Vec<_>>().join(" ");
        let m = bip39::Mnemonic::parse_normalized(&normalized).map_err(|e| CryptoError::Recovery(e.to_string()))?;
        let entropy = m.to_entropy();
        let bytes = <[u8; KEY_LEN]>::try_from(entropy.as_slice())
            .map_err(|_| CryptoError::Recovery("a UFS recovery phrase has exactly 24 words".into()))?;
        Ok(RecoveryKey(bytes))
    }

    /// Key-encryption key derived from the recovery secret (already full-entropy, so HKDF is enough).
    pub fn wrapping_key(&self) -> Key {
        hkdf_key(&self.0, b"ufs-recovery-salt-v1", b"ufs recovery kek v1")
    }
}

impl std::fmt::Debug for RecoveryKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryKey(***)")
    }
}

// ---------------------------------------------------------------------------------------------
// Subkeys
// ---------------------------------------------------------------------------------------------

fn hkdf_key(ikm: &[u8], salt: &[u8], info: &[u8]) -> Key {
    let hk = Hkdf::<Sha256>::new(Some(salt), ikm);
    let mut okm = [0u8; KEY_LEN];
    hk.expand(info, &mut okm).expect("32 bytes is a valid HKDF-SHA256 output length");
    let k = Key(okm);
    okm.zeroize();
    k
}

/// What a subkey is used for. Each purpose gets an independent key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// File content chunks.
    Data,
    /// Journals, snapshots, indexes, folder list.
    Meta,
    /// Keyed hash that names chunks.
    ChunkId,
    /// Small per-device head markers.
    Head,
}

impl Purpose {
    fn info(self) -> &'static [u8] {
        match self {
            Purpose::Data => b"ufs data v1",
            Purpose::Meta => b"ufs meta v1",
            Purpose::ChunkId => b"ufs chunk-id v1",
            Purpose::Head => b"ufs head v1",
        }
    }
}

/// All keys of an unlocked vault.
#[derive(Clone)]
pub struct Keys {
    pub data: Key,
    pub meta: Key,
    pub chunk_id: Key,
    pub head: Key,
}

impl Keys {
    /// Derives the subkeys. `vault_id` is used as HKDF salt so two vaults never share subkeys.
    pub fn derive(master: &Key, vault_id: &[u8]) -> Self {
        let d = |p: Purpose| hkdf_key(master.as_bytes(), vault_id, p.info());
        Keys { data: d(Purpose::Data), meta: d(Purpose::Meta), chunk_id: d(Purpose::ChunkId), head: d(Purpose::Head) }
    }

    /// Names a chunk by its content without revealing the plain hash.
    pub fn chunk_id(&self, plaintext: &[u8]) -> [u8; 32] {
        *blake3::keyed_hash(self.chunk_id.as_bytes(), plaintext).as_bytes()
    }

    /// Streaming variant of [`Keys::chunk_id`] for whole-file hashes.
    pub fn content_hasher(&self) -> blake3::Hasher {
        blake3::Hasher::new_keyed(self.chunk_id.as_bytes())
    }
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Keys(***)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_roundtrip() {
        let k = Key::random();
        let blob = seal(&k, b"ctx", b"hello");
        assert_eq!(blob.len(), 5 + SEAL_OVERHEAD);
        assert_eq!(open(&k, b"ctx", &blob).unwrap(), b"hello");
    }

    #[test]
    fn seal_is_randomized() {
        let k = Key::random();
        assert_ne!(seal(&k, b"", b"same"), seal(&k, b"", b"same"));
    }

    #[test]
    fn open_rejects_wrong_key_aad_and_tampering() {
        let k = Key::random();
        let blob = seal(&k, b"ctx", b"secret");
        assert_eq!(open(&Key::random(), b"ctx", &blob), Err(CryptoError::Decrypt));
        assert_eq!(open(&k, b"other", &blob), Err(CryptoError::Decrypt));
        let mut bad = blob.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(open(&k, b"ctx", &bad), Err(CryptoError::Decrypt));
        assert_eq!(open(&k, b"ctx", &blob[..10]), Err(CryptoError::TooShort));
        let mut v = blob;
        v[0] = 9;
        assert_eq!(open(&k, b"ctx", &v), Err(CryptoError::Version(9)));
    }

    #[test]
    fn password_kdf_is_deterministic_and_salted() {
        let a = derive_password_key("pass", b"salt-salt-salt-1", KdfParams::TEST).unwrap();
        let b = derive_password_key("pass", b"salt-salt-salt-1", KdfParams::TEST).unwrap();
        let c = derive_password_key("pass", b"salt-salt-salt-2", KdfParams::TEST).unwrap();
        let d = derive_password_key("Pass", b"salt-salt-salt-1", KdfParams::TEST).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
    }

    #[test]
    fn recovery_phrase_roundtrip_and_normalization() {
        let r = RecoveryKey::random();
        let phrase = r.to_phrase();
        assert_eq!(phrase.split(' ').count(), 24);
        let messy = format!("  {}\n", phrase.to_uppercase().replace(' ', "   "));
        let back = RecoveryKey::from_phrase(&messy).unwrap();
        assert_eq!(back.wrapping_key(), r.wrapping_key());
    }

    #[test]
    fn recovery_phrase_rejects_typos() {
        let phrase = RecoveryKey::random().to_phrase();
        let mut words: Vec<&str> = phrase.split(' ').collect();
        words.swap(0, 1);
        // Swapping words almost always breaks the checksum; changing a word to a non-word always does.
        words[2] = "notaword";
        assert!(RecoveryKey::from_phrase(&words.join(" ")).is_err());
        assert!(RecoveryKey::from_phrase("abandon abandon").is_err());
    }

    #[test]
    fn subkeys_are_distinct_and_vault_bound() {
        let m = Key::random();
        let k1 = Keys::derive(&m, b"vault-1");
        let k2 = Keys::derive(&m, b"vault-2");
        assert_ne!(k1.data, k1.meta);
        assert_ne!(k1.data, k1.chunk_id);
        assert_ne!(k1.meta, k1.head);
        assert_ne!(k1.data, k2.data);
        assert_ne!(k1.chunk_id(b"x"), k2.chunk_id(b"x"));
        assert_eq!(k1.chunk_id(b"x"), Keys::derive(&m, b"vault-1").chunk_id(b"x"));
    }
}

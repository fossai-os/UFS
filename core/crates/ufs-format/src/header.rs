//! `ufs.json` — the only unencrypted object of a vault.
//!
//! It contains no file names and no data, only what is needed to unlock the vault:
//! Argon2id parameters with a random salt and two wrapped copies of the master key.

use crate::{FORMAT_VERSION, FormatError, Result, VaultId};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde::{Deserialize, Serialize};
use ufs_crypto::{CryptoError, KdfParams, Key, Keys, RecoveryKey, derive_password_key, open, random_bytes, seal};

pub const MAGIC: &str = "UFS-VAULT";
/// File name of the header in the vault root.
pub const HEADER_FILE: &str = "ufs.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfSpec {
    pub alg: String,
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
    /// Base64, 16 random bytes.
    pub salt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultHeader {
    pub magic: String,
    pub format_version: u32,
    pub vault_id: VaultId,
    /// Unix time in milliseconds.
    pub created_ms: u64,
    /// Human-readable vault name chosen by the user (not secret, e.g. "Дом и работа").
    #[serde(default)]
    pub name: String,
    pub kdf: KdfSpec,
    /// Master key sealed with the Argon2id(password) key, base64.
    pub wrapped_by_password: String,
    /// Master key sealed with the recovery-phrase key, base64.
    pub wrapped_by_recovery: String,
}

/// Result of creating a new vault. The recovery phrase must be shown to the user exactly once.
pub struct NewVault {
    pub header: VaultHeader,
    pub master: Key,
    pub recovery: RecoveryKey,
}

fn aad(vault_id: &VaultId, what: &str) -> Vec<u8> {
    let mut v = format!("ufs-wrap-{what}-v1:").into_bytes();
    v.extend_from_slice(vault_id.as_bytes());
    v
}

impl VaultHeader {
    /// Creates a header for a brand-new vault.
    pub fn create(name: &str, password: &str, params: KdfParams, now_ms: u64) -> Result<NewVault> {
        let vault_id = VaultId::random();
        let master = Key::random();
        let recovery = RecoveryKey::random();
        let salt: [u8; 16] = random_bytes();
        let pw_key = derive_password_key(password, &salt, params)?;
        let header = VaultHeader {
            magic: MAGIC.into(),
            format_version: FORMAT_VERSION,
            vault_id,
            created_ms: now_ms,
            name: name.into(),
            kdf: KdfSpec { alg: "argon2id".into(), m_kib: params.m_kib, t: params.t, p: params.p, salt: B64.encode(salt) },
            wrapped_by_password: B64.encode(seal(&pw_key, &aad(&vault_id, "password"), master.as_bytes())),
            wrapped_by_recovery: B64.encode(seal(&recovery.wrapping_key(), &aad(&vault_id, "recovery"), master.as_bytes())),
        };
        Ok(NewVault { header, master, recovery })
    }

    /// Parses and validates `ufs.json`.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let h: VaultHeader = serde_json::from_slice(bytes).map_err(|e| FormatError::NotUfs(e.to_string()))?;
        if h.magic != MAGIC {
            return Err(FormatError::NotUfs(format!("magic is {:?}", h.magic)));
        }
        if h.format_version > FORMAT_VERSION {
            return Err(FormatError::TooNew { found: h.format_version, supported: FORMAT_VERSION });
        }
        if h.kdf.alg != "argon2id" {
            return Err(FormatError::NotUfs(format!("unknown kdf {}", h.kdf.alg)));
        }
        Ok(h)
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).expect("header serialization cannot fail")
    }

    pub fn kdf_params(&self) -> KdfParams {
        KdfParams { m_kib: self.kdf.m_kib, t: self.kdf.t, p: self.kdf.p }
    }

    fn salt(&self) -> Result<Vec<u8>> {
        B64.decode(&self.kdf.salt).map_err(|e| FormatError::Damaged(format!("salt: {e}")))
    }

    fn unwrap(&self, key: &Key, what: &str, wrapped_b64: &str) -> Result<Key> {
        let wrapped = B64.decode(wrapped_b64).map_err(|e| FormatError::Damaged(format!("wrapped key: {e}")))?;
        match open(key, &aad(&self.vault_id, what), &wrapped) {
            Ok(bytes) => Key::from_slice(&bytes).ok_or_else(|| FormatError::Damaged("master key length".into())),
            Err(CryptoError::Decrypt) => Err(FormatError::WrongSecret),
            Err(e) => Err(e.into()),
        }
    }

    /// Unlocks the master key with the password.
    pub fn unlock_with_password(&self, password: &str) -> Result<Key> {
        let k = derive_password_key(password, &self.salt()?, self.kdf_params())?;
        self.unwrap(&k, "password", &self.wrapped_by_password)
    }

    /// Unlocks the master key with the 24-word recovery phrase.
    pub fn unlock_with_recovery(&self, phrase: &str) -> Result<Key> {
        let r = RecoveryKey::from_phrase(phrase).map_err(|_| FormatError::WrongSecret)?;
        self.unwrap(&r.wrapping_key(), "recovery", &self.wrapped_by_recovery)
    }

    /// Sets a new password (only the wrapping changes; no data is re-encrypted).
    /// A new salt is generated every time.
    pub fn change_password(&mut self, master: &Key, new_password: &str, params: KdfParams) -> Result<()> {
        let salt: [u8; 16] = random_bytes();
        let k = derive_password_key(new_password, &salt, params)?;
        self.kdf = KdfSpec { alg: "argon2id".into(), m_kib: params.m_kib, t: params.t, p: params.p, salt: B64.encode(salt) };
        self.wrapped_by_password = B64.encode(seal(&k, &aad(&self.vault_id, "password"), master.as_bytes()));
        Ok(())
    }

    /// Issues a new recovery phrase; the old one stops working.
    pub fn renew_recovery(&mut self, master: &Key) -> RecoveryKey {
        let r = RecoveryKey::random();
        self.wrapped_by_recovery = B64.encode(seal(&r.wrapping_key(), &aad(&self.vault_id, "recovery"), master.as_bytes()));
        r
    }

    /// Subkeys of this vault.
    pub fn keys(&self, master: &Key) -> Keys {
        Keys::derive(master, self.vault_id.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> NewVault {
        VaultHeader::create("Дом и работа", "correct horse", KdfParams::TEST, 1_700_000_000_000).unwrap()
    }

    #[test]
    fn create_and_unlock() {
        let v = new();
        let parsed = VaultHeader::from_json(&v.header.to_json()).unwrap();
        assert_eq!(parsed, v.header);
        assert_eq!(parsed.unlock_with_password("correct horse").unwrap(), v.master);
        assert_eq!(parsed.unlock_with_recovery(&v.recovery.to_phrase()).unwrap(), v.master);
    }

    #[test]
    fn wrong_secrets() {
        let v = new();
        assert!(matches!(v.header.unlock_with_password("wrong"), Err(FormatError::WrongSecret)));
        let other = RecoveryKey::random().to_phrase();
        assert!(matches!(v.header.unlock_with_recovery(&other), Err(FormatError::WrongSecret)));
        assert!(matches!(v.header.unlock_with_recovery("not words"), Err(FormatError::WrongSecret)));
    }

    #[test]
    fn change_password_and_recovery() {
        let mut v = new();
        let old_salt = v.header.kdf.salt.clone();
        v.header.change_password(&v.master, "new pass", KdfParams::TEST).unwrap();
        assert_ne!(v.header.kdf.salt, old_salt);
        assert!(v.header.unlock_with_password("correct horse").is_err());
        assert_eq!(v.header.unlock_with_password("new pass").unwrap(), v.master);
        // the recovery phrase is unaffected by a password change
        assert_eq!(v.header.unlock_with_recovery(&v.recovery.to_phrase()).unwrap(), v.master);
        let r2 = v.header.renew_recovery(&v.master);
        assert!(v.header.unlock_with_recovery(&v.recovery.to_phrase()).is_err());
        assert_eq!(v.header.unlock_with_recovery(&r2.to_phrase()).unwrap(), v.master);
    }

    #[test]
    fn rejects_foreign_and_future() {
        assert!(matches!(VaultHeader::from_json(b"{}"), Err(FormatError::NotUfs(_))));
        let v = new();
        let mut h = v.header.clone();
        h.magic = "X".into();
        assert!(matches!(VaultHeader::from_json(&h.to_json()), Err(FormatError::NotUfs(_))));
        let mut h = v.header.clone();
        h.format_version = 99;
        assert!(matches!(VaultHeader::from_json(&h.to_json()), Err(FormatError::TooNew { .. })));
    }

    #[test]
    fn wrapped_key_is_bound_to_vault_id() {
        let v = new();
        let mut h = v.header.clone();
        h.vault_id = VaultId::random();
        assert!(h.unlock_with_password("correct horse").is_err());
    }

    #[test]
    fn header_contains_no_secrets() {
        let v = new();
        let text = String::from_utf8(v.header.to_json()).unwrap();
        assert!(!text.contains(&hex::encode(v.master.as_bytes())));
        assert!(!text.contains("correct horse"));
    }
}

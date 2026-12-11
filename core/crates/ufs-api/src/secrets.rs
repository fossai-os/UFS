//! Where UFS keeps secrets of this computer: storage passwords/tokens and the vault master keys
//! (so the user does not type the password after every restart).
//!
//! * Windows — `secrets.dpapi` in the data folder, encrypted with DPAPI (the same protection
//!   browsers use for saved passwords: only this Windows user can decrypt it). Credential
//!   Manager is not used: its total size is limited and often almost full.
//! * macOS — Keychain;
//! * Linux and tests — a file readable only by the user (`secrets.json`, mode 600).

use crate::protocol::{ApiError, ApiResult, codes};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> ApiResult<Option<String>>;
    fn set(&self, key: &str, value: &str) -> ApiResult<()>;
    fn delete(&self, key: &str) -> ApiResult<()>;
    /// For messages: "Windows Credential Manager", "file C:\...".
    fn describe(&self) -> String;
}

fn serr(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(codes::SECRETS, e.to_string())
}

/// JSON file with owner-only permissions; on Windows optionally encrypted with DPAPI.
pub struct FileSecretStore {
    path: PathBuf,
    lock: Mutex<()>,
    dpapi: bool,
}

impl FileSecretStore {
    /// Plain JSON file (permissions 600 on Unix).
    pub fn new(path: PathBuf) -> Self {
        FileSecretStore { path, lock: Mutex::new(()), dpapi: false }
    }

    /// File encrypted for the current Windows user (DPAPI).
    #[cfg(windows)]
    pub fn dpapi(path: PathBuf) -> Self {
        FileSecretStore { path, lock: Mutex::new(()), dpapi: true }
    }

    fn load(&self) -> ApiResult<BTreeMap<String, String>> {
        match std::fs::read(&self.path) {
            Ok(b) => {
                let b = if self.dpapi { unprotect(&b)? } else { b };
                serde_json::from_slice(&b).map_err(serr)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(serr(e)),
        }
    }

    fn save(&self, m: &BTreeMap<String, String>) -> ApiResult<()> {
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d).map_err(serr)?;
        }
        let tmp = self.path.with_extension("tmp");
        let json = serde_json::to_vec_pretty(m).map_err(serr)?;
        let data = if self.dpapi { protect(&json)? } else { json };
        std::fs::write(&tmp, data).map_err(serr)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(serr)?;
        }
        std::fs::rename(&tmp, &self.path).map_err(serr)
    }
}

impl SecretStore for FileSecretStore {
    fn get(&self, key: &str) -> ApiResult<Option<String>> {
        let _g = self.lock.lock().unwrap();
        Ok(self.load()?.get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> ApiResult<()> {
        let _g = self.lock.lock().unwrap();
        let mut m = self.load()?;
        m.insert(key.to_string(), value.to_string());
        self.save(&m)
    }
    fn delete(&self, key: &str) -> ApiResult<()> {
        let _g = self.lock.lock().unwrap();
        let mut m = self.load()?;
        if m.remove(key).is_some() {
            self.save(&m)?;
        }
        Ok(())
    }
    fn describe(&self) -> String {
        if self.dpapi { format!("file {} (Windows DPAPI)", self.path.display()) } else { format!("file {}", self.path.display()) }
    }
}

#[cfg(windows)]
mod dpapi {
    use super::serr;
    use crate::protocol::ApiResult;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};

    const ENTROPY: &[u8] = b"UFS secret store v1";

    fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 }
    }

    fn run(data: &[u8], encrypt: bool) -> ApiResult<Vec<u8>> {
        let input = blob(data);
        let entropy = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let ok = unsafe {
            if encrypt {
                CryptProtectData(&input, std::ptr::null(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(&input, std::ptr::null_mut(), &entropy, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            }
        };
        if ok == 0 {
            return Err(serr(format!(
                "DPAPI {} failed: {} (was the file copied from another Windows user?)",
                if encrypt { "encryption" } else { "decryption" },
                std::io::Error::last_os_error()
            )));
        }
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(out.pbData as _) };
        Ok(v)
    }

    pub fn protect(d: &[u8]) -> ApiResult<Vec<u8>> {
        run(d, true)
    }
    pub fn unprotect(d: &[u8]) -> ApiResult<Vec<u8>> {
        run(d, false)
    }
}

#[cfg(windows)]
use dpapi::{protect, unprotect};

#[cfg(not(windows))]
fn protect(_: &[u8]) -> ApiResult<Vec<u8>> {
    Err(serr("DPAPI is only available on Windows"))
}
#[cfg(not(windows))]
fn unprotect(_: &[u8]) -> ApiResult<Vec<u8>> {
    Err(serr("DPAPI is only available on Windows"))
}

/// macOS Keychain. Long values are split into parts.
#[cfg(target_os = "macos")]
pub struct OsSecretStore {
    service: String,
}

#[cfg(target_os = "macos")]
impl OsSecretStore {
    const PART: usize = 1000;

    pub fn new(service: &str) -> Self {
        OsSecretStore { service: service.to_string() }
    }

    fn entry(&self, key: &str) -> ApiResult<keyring::Entry> {
        keyring::Entry::new(&self.service, key).map_err(serr)
    }

    fn read(&self, key: &str) -> ApiResult<Option<String>> {
        match self.entry(key)?.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(serr(e)),
        }
    }

    fn remove(&self, key: &str) -> ApiResult<()> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(serr(e)),
        }
    }
}

#[cfg(target_os = "macos")]
impl SecretStore for OsSecretStore {
    fn get(&self, key: &str) -> ApiResult<Option<String>> {
        let Some(head) = self.read(key)? else { return Ok(None) };
        let Some(n) = head.strip_prefix("ufs-parts:").and_then(|n| n.parse::<usize>().ok()) else { return Ok(Some(head)) };
        let mut out = String::new();
        for i in 0..n {
            out.push_str(&self.read(&format!("{key}#{i}"))?.ok_or_else(|| serr(format!("secret {key} is damaged (part {i} missing)")))?);
        }
        Ok(Some(out))
    }

    fn set(&self, key: &str, value: &str) -> ApiResult<()> {
        self.delete(key)?;
        if value.len() <= Self::PART {
            return self.entry(key)?.set_password(value).map_err(serr);
        }
        let chars: Vec<char> = value.chars().collect();
        let parts: Vec<String> = chars.chunks(Self::PART).map(|c| c.iter().collect()).collect();
        for (i, p) in parts.iter().enumerate() {
            self.entry(&format!("{key}#{i}"))?.set_password(p).map_err(serr)?;
        }
        self.entry(key)?.set_password(&format!("ufs-parts:{}", parts.len())).map_err(serr)
    }

    fn delete(&self, key: &str) -> ApiResult<()> {
        if let Some(head) = self.read(key)? {
            if let Some(n) = head.strip_prefix("ufs-parts:").and_then(|n| n.parse::<usize>().ok()) {
                for i in 0..n {
                    self.remove(&format!("{key}#{i}"))?;
                }
            }
        }
        self.remove(key)
    }

    fn describe(&self) -> String {
        "macOS Keychain".into()
    }
}

/// The best store available on this OS.
pub fn default_store(data_dir: &std::path::Path, service: &str) -> Box<dyn SecretStore> {
    #[cfg(target_os = "macos")]
    {
        let _ = data_dir;
        Box::new(OsSecretStore::new(service))
    }
    #[cfg(windows)]
    {
        let _ = service;
        Box::new(FileSecretStore::dpapi(data_dir.join("secrets.dpapi")))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = service;
        Box::new(FileSecretStore::new(data_dir.join("secrets.json")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(s: &dyn SecretStore, prefix: &str) {
        let k = format!("{prefix}/test-{:08x}", rand::random::<u32>());
        assert_eq!(s.get(&k).unwrap(), None);
        s.set(&k, "short").unwrap();
        assert_eq!(s.get(&k).unwrap().as_deref(), Some("short"));
        let long: String = (0..3500).map(|i| char::from(b'a' + (i % 26) as u8)).collect::<String>() + "ёж";
        s.set(&k, &long).unwrap();
        assert_eq!(s.get(&k).unwrap().as_deref(), Some(long.as_str()));
        s.delete(&k).unwrap();
        assert_eq!(s.get(&k).unwrap(), None);
        s.delete(&k).unwrap();
    }

    #[test]
    fn file_store() {
        let d = std::env::temp_dir().join(format!("ufs-secrets-{:08x}", rand::random::<u32>()));
        check(&FileSecretStore::new(d.join("secrets.json")), "t");
    }

    /// Touches the real OS keychain (creates and deletes `UFS-test/...` entries).
    #[cfg(target_os = "macos")]
    #[test]
    fn os_store() {
        check(&OsSecretStore::new("UFS-test"), "t");
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_store() {
        let d = std::env::temp_dir().join(format!("ufs-dpapi-{:08x}", rand::random::<u32>()));
        let s = FileSecretStore::dpapi(d.join("secrets.dpapi"));
        check(&s, "t");
        s.set("k", "секрет").unwrap();
        let raw = std::fs::read(d.join("secrets.dpapi")).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains("секрет"), "stored encrypted");
        assert_eq!(FileSecretStore::dpapi(d.join("secrets.dpapi")).get("k").unwrap().as_deref(), Some("секрет"));
    }
}

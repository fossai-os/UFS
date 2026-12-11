//! Яндекс.Диск through the REST API (works on the free plan; WebDAV needs Яндекс 360).
//!
//! The vault lives in the application folder `app:/` (OAuth scope `cloud_api:disk.app_folder`:
//! UFS sees only its own folder, «Приложения/<имя приложения>» in the user's disk) or in any
//! folder `disk:/…` with full access.

use crate::http::{Http, Response, encode_segment};
use crate::oauth::OAuthToken;
use crate::{Backend, BackendError, Capacity, Change, ObjectInfo, Result, check_path};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Mutex;

const API: &str = "https://cloud-api.yandex.net/v1/disk";

#[derive(Clone)]
pub struct YandexConfig {
    /// `app:/` (recommended) or e.g. `disk:/UFS`.
    pub root: String,
    pub token: OAuthToken,
}

pub struct YandexDiskBackend {
    cfg: YandexConfig,
    http: Http,
    dirs: Mutex<HashSet<String>>,
}

fn q(s: &str) -> String {
    encode_segment(s)
}

impl YandexDiskBackend {
    pub fn new(cfg: YandexConfig) -> Self {
        YandexDiskBackend { cfg, http: Http::new(), dirs: Mutex::new(HashSet::new()) }
    }

    fn full(&self, path: &str) -> String {
        let root = self.cfg.root.trim_end_matches('/');
        match (path.is_empty(), root.ends_with(':')) {
            (true, true) => format!("{root}/"),
            (true, false) => root.to_string(),
            (false, _) => format!("{root}/{path}"),
        }
    }

    /// Creates the vault folder itself (`app:/sub/dir`, `disk:/UFS`) once; `app:/` is created by
    /// Yandex on first use.
    fn ensure_root(&self) -> Result<()> {
        if self.dirs.lock().unwrap().contains("") {
            return Ok(());
        }
        let root = self.cfg.root.trim_end_matches('/');
        if let Some((scheme, rest)) = root.split_once(":/") {
            let mut cur = format!("{scheme}:");
            for part in rest.split('/').filter(|p| !p.is_empty()) {
                cur = format!("{cur}/{part}");
                let r = self.api("PUT", &format!("{API}/resources?path={}", q(&cur)))?;
                if !(r.status == 201 || r.status == 409) {
                    return Err(r.error(&format!("create folder {cur}")));
                }
            }
        }
        self.dirs.lock().unwrap().insert(String::new());
        Ok(())
    }

    /// API call with OAuth; refreshes the token once on 401.
    fn api(&self, method: &str, url: &str) -> Result<Response> {
        for attempt in 0..2 {
            let auth = format!("OAuth {}", self.cfg.token.access());
            let r = self.http.send(method, url, &[("Authorization", &auth), ("Accept", "application/json")], None)?;
            if r.status == 401 && attempt == 0 && self.cfg.token.can_refresh() {
                self.cfg.token.refresh(&self.http)?;
                continue;
            }
            return Ok(r);
        }
        unreachable!()
    }

    /// Follows a download/upload link (and its redirects) without the OAuth header.
    fn transfer(&self, method: &str, mut url: String, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Response> {
        for _ in 0..5 {
            let r = self.http.send(method, &url, headers, body)?;
            if matches!(r.status, 301 | 302 | 303 | 307 | 308) {
                url = r.header("location").ok_or_else(|| BackendError::Other("redirect without location".into()))?.to_string();
                continue;
            }
            return Ok(r);
        }
        Err(BackendError::Other("too many redirects".into()))
    }

    fn mkdir(&self, dir: &str) -> Result<()> {
        if dir.is_empty() || self.dirs.lock().unwrap().contains(dir) {
            return Ok(());
        }
        if let Some((parent, _)) = dir.rsplit_once('/') {
            self.mkdir(parent)?;
        }
        let r = self.api("PUT", &format!("{API}/resources?path={}", q(&self.full(dir))))?;
        if !(r.status == 201 || r.status == 409) {
            return Err(r.error(&format!("create folder {dir}")));
        }
        self.dirs.lock().unwrap().insert(dir.to_string());
        Ok(())
    }

    fn download(&self, path: &str, range: Option<(u64, u64)>) -> Result<Option<Vec<u8>>> {
        let r = self.api("GET", &format!("{API}/resources/download?path={}", q(&self.full(path))))?;
        if r.status == 404 {
            return Ok(None);
        }
        if !r.ok() {
            return Err(r.error(&format!("download link {path}")));
        }
        let href = r.json()?["href"].as_str().ok_or_else(|| BackendError::Other("no download href".into()))?.to_string();
        let rng = range.map(|(o, l)| format!("bytes={}-{}", o, o + l - 1));
        let h: Vec<(&str, &str)> = rng.as_deref().map(|v| vec![("Range", v)]).unwrap_or_default();
        let r = self.transfer("GET", href, &h, None)?;
        if !r.ok() {
            return Err(r.error(&format!("download {path}")));
        }
        Ok(Some(match range {
            Some((o, l)) if r.status == 200 => r.body.get(o as usize..(o + l) as usize).map(|b| b.to_vec()).ok_or_else(|| BackendError::Other("range".into()))?,
            Some((_, l)) if r.body.len() as u64 != l => return Err(BackendError::Other(format!("range outside {path}"))),
            _ => r.body,
        }))
    }

    /// Items of one folder (paged).
    fn items(&self, dir: &str) -> Result<Option<Vec<Value>>> {
        let mut out = Vec::new();
        let mut offset = 0;
        loop {
            let url = format!(
                "{API}/resources?path={}&limit=1000&offset={offset}&fields=_embedded.items.name,_embedded.items.type,_embedded.items.size,_embedded.items.md5,_embedded.total",
                q(&self.full(dir))
            );
            let r = self.api("GET", &url)?;
            if r.status == 404 {
                return Ok(None);
            }
            if !r.ok() {
                return Err(r.error(&format!("list {dir}")));
            }
            let v = r.json()?;
            let items = v["_embedded"]["items"].as_array().cloned().unwrap_or_default();
            let n = items.len();
            out.extend(items);
            let total = v["_embedded"]["total"].as_u64().unwrap_or(0) as usize;
            offset += n;
            if n == 0 || offset >= total {
                return Ok(Some(out));
            }
        }
    }
}

impl Backend for YandexDiskBackend {
    fn kind(&self) -> &'static str {
        "yandex"
    }

    fn describe(&self) -> String {
        format!("Яндекс.Диск {}", self.cfg.root)
    }

    fn get(&self, path: &str) -> Result<Option<Vec<u8>>> {
        check_path(path)?;
        self.download(path, None)
    }

    fn get_range(&self, path: &str, offset: u64, len: u64) -> Result<Vec<u8>> {
        check_path(path)?;
        self.download(path, Some((offset, len)))?.ok_or_else(|| BackendError::NotFound(path.into()))
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>> {
        let start = prefix.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();
        let mut out = Vec::new();
        let mut todo = vec![start];
        while let Some(dir) = todo.pop() {
            let Some(items) = self.items(&dir)? else { continue };
            for it in items {
                let name = it["name"].as_str().unwrap_or_default();
                let rel = if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
                if it["type"] == "dir" {
                    if prefix.starts_with(&format!("{rel}/")) || rel.starts_with(prefix.trim_end_matches('/')) {
                        todo.push(rel);
                    }
                } else if rel.starts_with(prefix) {
                    out.push(ObjectInfo { path: rel, size: it["size"].as_u64().unwrap_or(0), etag: it["md5"].as_str().unwrap_or_default().to_string() });
                }
            }
        }
        Ok(out)
    }

    // Yandex limits every upload connection to ~128 KB/s; the total grows with the number of
    // parallel uploads (measured: 1 → 0.12 MB/s, 4 → 0.49, 8 → 0.96).
    fn upload_streams(&self) -> usize {
        16
    }

    fn pack_size_hint(&self) -> Option<usize> {
        Some(4 * 1024 * 1024)
    }

    fn apply(&self, changes: Vec<Change>) -> Result<()> {
        for c in &changes {
            check_path(c.path())?;
        }
        self.ensure_root()?;
        for c in changes {
            match c {
                Change::Put { path, data } => {
                    if let Some((dir, _)) = path.rsplit_once('/') {
                        self.mkdir(dir)?;
                    }
                    let r = self.api("GET", &format!("{API}/resources/upload?path={}&overwrite=true", q(&self.full(&path))))?;
                    if !r.ok() {
                        return Err(r.error(&format!("upload link {path}")));
                    }
                    let href = r.json()?["href"].as_str().ok_or_else(|| BackendError::Other("no upload href".into()))?.to_string();
                    let up = self.transfer("PUT", href, &[("Content-Type", "application/octet-stream")], Some(&data))?;
                    if !up.ok() {
                        return Err(up.error(&format!("upload {path}")));
                    }
                }
                Change::Delete { path } => {
                    let r = self.api("DELETE", &format!("{API}/resources?path={}&permanently=true", q(&self.full(&path))))?;
                    if !(r.ok() || r.status == 404) {
                        return Err(r.error(&format!("delete {path}")));
                    }
                }
            }
        }
        Ok(())
    }

    /// One listing of `devices/` plus one metadata request per computer (MD5 of each head).
    fn change_marker(&self) -> Result<String> {
        let mut h = blake3::Hasher::new();
        if let Some(devs) = self.items("devices")? {
            let mut names: Vec<String> = devs.iter().filter(|d| d["type"] == "dir").filter_map(|d| d["name"].as_str().map(String::from)).collect();
            names.sort();
            for d in names {
                let r = self.api("GET", &format!("{API}/resources?path={}&fields=md5,size", q(&self.full(&format!("devices/{d}/head")))))?;
                if r.ok() {
                    let v = r.json()?;
                    h.update(d.as_bytes());
                    h.update(v["md5"].as_str().unwrap_or_default().as_bytes());
                }
            }
        }
        Ok(h.finalize().to_hex()[..16].to_string())
    }

    fn capacity(&self) -> Result<Capacity> {
        let r = self.api("GET", &format!("{API}/?fields=total_space,used_space,max_file_size,paid_max_file_size,is_paid"))?;
        if !r.ok() {
            return Err(r.error("disk info"));
        }
        let v = r.json()?;
        let total = v["total_space"].as_u64();
        let used = v["used_space"].as_u64();
        let mut notes = vec!["Объём и максимальный размер файла получены от Яндекс.Диска.".to_string()];
        if v["is_paid"].as_bool() == Some(false) {
            notes.push("Бесплатный тариф: с подпиской Яндекс 360 объём и размер файла больше.".into());
        }
        Ok(Capacity {
            total,
            used,
            free: total.zip(used).map(|(t, u)| t.saturating_sub(u)),
            max_object: v["max_file_size"].as_u64(),
            notes,
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths() {
        let b = YandexDiskBackend::new(YandexConfig { root: "app:/".into(), token: OAuthToken::fixed("t") });
        assert_eq!(b.full("devices/x/head"), "app:/devices/x/head");
        let b = YandexDiskBackend::new(YandexConfig { root: "disk:/UFS/".into(), token: OAuthToken::fixed("t") });
        assert_eq!(b.full(""), "disk:/UFS");
        assert_eq!(q("app:/a b"), "app%3A%2Fa%20b");
    }

    /// Live test: UFS_TEST_YANDEX_TOKEN (OAuth token with app folder access).
    #[test]
    #[ignore]
    fn live_conformance() {
        let token = std::env::var("UFS_TEST_YANDEX_TOKEN").expect("UFS_TEST_YANDEX_TOKEN");
        let b = YandexDiskBackend::new(YandexConfig { root: format!("app:/ufs-test-{:08x}", rand::random::<u32>()), token: OAuthToken::fixed(&token) });
        crate::tests::conformance(&b);
        let _ = b.api("DELETE", &format!("{API}/resources?path={}&permanently=true", q(&b.full(""))));
    }
}

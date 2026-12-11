//! WebDAV: Nextcloud, ownCloud, Облако Mail.ru (webdav.cloud.mail.ru), Яндекс.Диск for
//! Яндекс 360 subscribers (webdav.yandex.ru), Synology/QNAP NAS, Apache mod_dav, SVN servers with
//! `SVNAutoversioning on`, and any other WebDAV server.

use crate::http::{Http, Response, basic_auth, decode_percent, encode_path};
use crate::{Backend, BackendError, Capacity, Change, ObjectInfo, Result, check_path};
use std::collections::HashSet;
use std::sync::Mutex;

/// Flavour: only changes small details (how changes are detected cheaply, default notes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebDavFlavor {
    Generic,
    /// Nextcloud / ownCloud: folder ETags change when anything inside changes.
    Nextcloud,
    MailRu,
    YandexWebDav,
}

#[derive(Debug, Clone)]
pub struct WebDavConfig {
    /// URL of the folder that holds the vault, e.g.
    /// `https://cloud.example.com/remote.php/dav/files/roman/UFS`.
    pub url: String,
    pub user: String,
    /// Password or (better) an app password.
    pub password: String,
    pub flavor: WebDavFlavor,
}

pub struct WebDavBackend {
    cfg: WebDavConfig,
    base: String,
    auth: String,
    http: Http,
    known_dirs: Mutex<HashSet<String>>,
}

#[derive(Debug, Default, Clone)]
struct DavEntry {
    href: String,
    is_dir: bool,
    size: u64,
    etag: String,
    quota_available: Option<i64>,
    quota_used: Option<i64>,
}

fn parse_multistatus(xml: &[u8]) -> Result<Vec<DavEntry>> {
    use quick_xml::Reader;
    use quick_xml::events::Event;
    let mut r = Reader::from_reader(xml);
    r.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    let mut cur: Option<DavEntry> = None;
    let mut elem = String::new();
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_ascii_lowercase();
                if name == "response" {
                    cur = Some(DavEntry::default());
                } else if name == "collection" {
                    if let Some(c) = cur.as_mut() {
                        c.is_dir = true;
                    }
                }
                elem = name;
            }
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref().eq_ignore_ascii_case(b"collection") {
                    if let Some(c) = cur.as_mut() {
                        c.is_dir = true;
                    }
                }
            }
            Ok(Event::Text(t)) => {
                let text = t.unescape().map(|c| c.into_owned()).unwrap_or_default();
                if let Some(c) = cur.as_mut() {
                    match elem.as_str() {
                        "href" => c.href = text,
                        "getcontentlength" => c.size = text.trim().parse().unwrap_or(0),
                        "getetag" => c.etag = text.trim().trim_matches('"').to_string(),
                        "quota-available-bytes" => c.quota_available = text.trim().parse().ok(),
                        "quota-used-bytes" => c.quota_used = text.trim().parse().ok(),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                if e.local_name().as_ref().eq_ignore_ascii_case(b"response") {
                    if let Some(c) = cur.take() {
                        out.push(c);
                    }
                }
                elem.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(BackendError::Other(format!("WebDAV XML: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

const PROPFIND_BODY: &[u8] = br#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getetag/></d:prop></d:propfind>"#;

const QUOTA_BODY: &[u8] = br#"<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:"><d:prop><d:quota-available-bytes/><d:quota-used-bytes/></d:prop></d:propfind>"#;

impl WebDavBackend {
    pub fn new(cfg: WebDavConfig) -> Self {
        let mut base = cfg.url.trim_end_matches('/').to_string();
        base.push('/');
        let auth = basic_auth(&cfg.user, &cfg.password);
        WebDavBackend { cfg, base, auth, http: Http::new(), known_dirs: Mutex::new(HashSet::new()) }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, encode_path(path))
    }

    fn req(&self, method: &str, url: &str, extra: &[(&str, &str)], body: Option<&[u8]>) -> Result<Response> {
        let mut h: Vec<(&str, &str)> = vec![("Authorization", &self.auth)];
        h.extend_from_slice(extra);
        self.http.send(method, url, &h, body)
    }

    /// Path of the vault root as the server writes it in `href`s (decoded, with trailing slash).
    fn base_path(&self) -> String {
        let after_scheme = self.base.split_once("://").map(|(_, r)| r).unwrap_or(&self.base);
        let p = after_scheme.find('/').map(|i| &after_scheme[i..]).unwrap_or("/");
        decode_percent(p)
    }

    fn rel_from_href(&self, href: &str) -> Option<String> {
        let decoded = decode_percent(href);
        let path = match decoded.split_once("://") {
            Some((_, rest)) => rest.find('/').map(|i| rest[i..].to_string()).unwrap_or_default(),
            None => decoded,
        };
        path.strip_prefix(&self.base_path()).map(|s| s.trim_end_matches('/').to_string())
    }

    fn propfind(&self, dir: &str, depth: &str, body: &[u8]) -> Result<Option<Vec<DavEntry>>> {
        let url = if dir.is_empty() { self.base.clone() } else { format!("{}/", self.url(dir)) };
        let r = self.req("PROPFIND", &url, &[("Depth", depth), ("Content-Type", "application/xml; charset=utf-8")], Some(body))?;
        match r.status {
            207 => Ok(Some(parse_multistatus(&r.body)?)),
            404 => Ok(None),
            _ => Err(r.error(&format!("PROPFIND {dir}"))),
        }
    }

    fn ensure_dirs(&self, path: &str) -> Result<()> {
        let parts: Vec<&str> = path.split('/').collect();
        let mut cur = String::new();
        for p in &parts[..parts.len() - 1] {
            if !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(p);
            if self.known_dirs.lock().unwrap().contains(&cur) {
                continue;
            }
            let r = self.req("MKCOL", &format!("{}/", self.url(&cur)), &[], None)?;
            // 201 created, 405 already exists; some servers answer 301/409 for existing paths
            if !(r.ok() || r.status == 405 || r.status == 301) {
                return Err(r.error(&format!("MKCOL {cur}")));
            }
            self.known_dirs.lock().unwrap().insert(cur.clone());
        }
        Ok(())
    }

    /// Creates the vault folder itself (and parents) if needed.
    pub fn ensure_root(&self) -> Result<()> {
        let r = self.req("MKCOL", &self.base, &[], None)?;
        if r.ok() || r.status == 405 || r.status == 301 {
            Ok(())
        } else {
            Err(r.error("MKCOL vault folder"))
        }
    }
}

impl Backend for WebDavBackend {
    fn upload_streams(&self) -> usize {
        match self.cfg.flavor {
            // the same per-connection limit as the REST API
            WebDavFlavor::YandexWebDav => 16,
            _ => 4,
        }
    }

    fn pack_size_hint(&self) -> Option<usize> {
        match self.cfg.flavor {
            WebDavFlavor::YandexWebDav => Some(4 * 1024 * 1024),
            _ => Some(16 * 1024 * 1024),
        }
    }

    fn kind(&self) -> &'static str {
        match self.cfg.flavor {
            WebDavFlavor::Generic => "webdav",
            WebDavFlavor::Nextcloud => "nextcloud",
            WebDavFlavor::MailRu => "mailru",
            WebDavFlavor::YandexWebDav => "yandex-webdav",
        }
    }

    fn describe(&self) -> String {
        self.cfg.url.clone()
    }

    fn get(&self, path: &str) -> Result<Option<Vec<u8>>> {
        check_path(path)?;
        let r = self.req("GET", &self.url(path), &[], None)?;
        match r.status {
            200 => Ok(Some(r.body)),
            404 => Ok(None),
            _ => Err(r.error(&format!("GET {path}"))),
        }
    }

    fn get_range(&self, path: &str, offset: u64, len: u64) -> Result<Vec<u8>> {
        check_path(path)?;
        if len == 0 {
            return Ok(vec![]);
        }
        let range = format!("bytes={}-{}", offset, offset + len - 1);
        let r = self.req("GET", &self.url(path), &[("Range", &range)], None)?;
        match r.status {
            206 if r.body.len() as u64 == len => Ok(r.body),
            200 => {
                // the server ignored Range
                let (s, e) = (offset as usize, (offset + len) as usize);
                r.body.get(s..e).map(|b| b.to_vec()).ok_or_else(|| BackendError::Other(format!("range outside {path}")))
            }
            404 => Err(BackendError::NotFound(path.into())),
            _ => Err(r.error(&format!("GET {path} (range)"))),
        }
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>> {
        let start = prefix.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let mut out = Vec::new();
        let mut todo = vec![start.to_string()];
        let mut seen = HashSet::new();
        while let Some(dir) = todo.pop() {
            if !seen.insert(dir.clone()) {
                continue;
            }
            let Some(entries) = self.propfind(&dir, "1", PROPFIND_BODY)? else { continue };
            for e in entries {
                let Some(rel) = self.rel_from_href(&e.href) else { continue };
                if rel == dir || rel.is_empty() {
                    continue;
                }
                if e.is_dir {
                    if prefix.starts_with(&format!("{rel}/")) || rel.starts_with(prefix.trim_end_matches('/')) {
                        todo.push(rel);
                    }
                } else if rel.starts_with(prefix) {
                    out.push(ObjectInfo { path: rel, size: e.size, etag: e.etag });
                }
            }
        }
        Ok(out)
    }

    fn apply(&self, changes: Vec<Change>) -> Result<()> {
        for c in &changes {
            check_path(c.path())?;
        }
        for c in changes {
            match c {
                Change::Put { path, data } => {
                    self.ensure_dirs(&path)?;
                    let r = self.req("PUT", &self.url(&path), &[("Content-Type", "application/octet-stream")], Some(&data))?;
                    if !r.ok() {
                        return Err(r.error(&format!("PUT {path}")));
                    }
                }
                Change::Delete { path } => {
                    let r = self.req("DELETE", &self.url(&path), &[], None)?;
                    if !(r.ok() || r.status == 404) {
                        return Err(r.error(&format!("DELETE {path}")));
                    }
                }
            }
        }
        Ok(())
    }

    fn change_marker(&self) -> Result<String> {
        if self.cfg.flavor == WebDavFlavor::Nextcloud {
            // one request: Nextcloud propagates ETags up to the parent folders
            return Ok(match self.propfind("devices", "0", PROPFIND_BODY)? {
                Some(v) => v.first().map(|e| e.etag.clone()).unwrap_or_default(),
                None => String::new(),
            });
        }
        // generic servers often build ETags from mtime with 1-second resolution, so two writes in
        // the same second look identical. Heads are tiny: hash their content
        // (1 listing + 1 small GET per computer).
        let mut h = blake3::Hasher::new();
        if let Some(devs) = self.propfind("devices", "1", PROPFIND_BODY)? {
            let mut dirs: Vec<String> = devs.into_iter().filter(|e| e.is_dir).filter_map(|e| self.rel_from_href(&e.href)).filter(|r| r != "devices").collect();
            dirs.sort();
            for d in dirs {
                if let Some(data) = self.get(&format!("{d}/head"))? {
                    h.update(d.as_bytes());
                    h.update(blake3::hash(&data).as_bytes());
                }
            }
        }
        Ok(h.finalize().to_hex()[..16].to_string())
    }

    fn capacity(&self) -> Result<Capacity> {
        let mut c = Capacity { max_object: None, ..Default::default() };
        if let Some(v) = self.propfind("", "0", QUOTA_BODY)? {
            if let Some(e) = v.first() {
                c.used = e.quota_used.filter(|v| *v >= 0).map(|v| v as u64);
                c.free = e.quota_available.filter(|v| *v >= 0).map(|v| v as u64);
                if let (Some(u), Some(f)) = (c.used, c.free) {
                    c.total = Some(u + f);
                }
            }
        }
        match self.cfg.flavor {
            WebDavFlavor::MailRu => c.notes.push("Облако Mail.ru: доступ по WebDAV с паролем приложения; поддержка экспериментальная.".into()),
            WebDavFlavor::YandexWebDav => c.notes.push("WebDAV Яндекс.Диска доступен только с подпиской Яндекс 360.".into()),
            _ => {}
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xml version="1.0"?>
<d:multistatus xmlns:d="DAV:" xmlns:oc="http://owncloud.org/ns">
 <d:response><d:href>/remote.php/dav/files/u/UFS/devices/</d:href>
  <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype><d:getetag>"abc"</d:getetag></d:prop></d:propstat></d:response>
 <d:response><d:href>/remote.php/dav/files/u/UFS/devices/%D0%B0%20b/head</d:href>
  <d:propstat><d:prop><d:resourcetype/><d:getcontentlength>42</d:getcontentlength><d:getetag>&quot;e1&quot;</d:getetag></d:prop></d:propstat></d:response>
</d:multistatus>"#;

    #[test]
    fn parses_multistatus_and_hrefs() {
        let v = parse_multistatus(SAMPLE.as_bytes()).unwrap();
        assert_eq!(v.len(), 2);
        assert!(v[0].is_dir);
        assert_eq!(v[0].etag, "abc");
        assert!(!v[1].is_dir);
        assert_eq!(v[1].size, 42);
        assert_eq!(v[1].etag, "e1");
        let b = WebDavBackend::new(WebDavConfig {
            url: "https://cloud.example.com/remote.php/dav/files/u/UFS".into(),
            user: "u".into(),
            password: "p".into(),
            flavor: WebDavFlavor::Nextcloud,
        });
        assert_eq!(b.rel_from_href(&v[1].href).as_deref(), Some("devices/а b/head"));
        assert_eq!(b.rel_from_href("https://cloud.example.com/remote.php/dav/files/u/UFS/packs/").as_deref(), Some("packs"));
        assert_eq!(b.url("devices/а b/head"), "https://cloud.example.com/remote.php/dav/files/u/UFS/devices/%D0%B0%20b/head");
    }

    /// Live test against a real server: set UFS_TEST_WEBDAV_URL, _USER, _PASSWORD.
    #[test]
    #[ignore]
    fn live_conformance() {
        let url = std::env::var("UFS_TEST_WEBDAV_URL").expect("UFS_TEST_WEBDAV_URL");
        let b = WebDavBackend::new(WebDavConfig {
            url: format!("{}/ufs-test-{:08x}", url.trim_end_matches('/'), rand::random::<u32>()),
            user: std::env::var("UFS_TEST_WEBDAV_USER").unwrap_or_default(),
            password: std::env::var("UFS_TEST_WEBDAV_PASSWORD").unwrap_or_default(),
            flavor: WebDavFlavor::Generic,
        });
        b.ensure_root().unwrap();
        crate::tests::conformance(&b);
    }
}

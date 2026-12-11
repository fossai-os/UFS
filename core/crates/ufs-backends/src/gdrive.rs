//! Google Drive (API v3, scope `drive.file`: UFS sees only files it created).
//!
//! Drive has no paths, only file ids and parents; the backend resolves paths through a cache.
//! Polling uses the Changes API: one `changes.list` request tells whether anything changed.

use crate::http::{Http, Response, encode_segment};
use crate::oauth::OAuthToken;
use crate::{Backend, BackendError, Capacity, Change, ObjectInfo, Result, check_path};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

const API: &str = "https://www.googleapis.com/drive/v3";
const UPLOAD: &str = "https://www.googleapis.com/upload/drive/v3";
const FOLDER: &str = "application/vnd.google-apps.folder";

#[derive(Clone)]
pub struct GDriveConfig {
    /// Name of the vault folder in "My Drive" (created if missing), e.g. `UFS`.
    pub folder_name: String,
    pub token: OAuthToken,
}

#[derive(Default)]
struct State {
    root: Option<String>,
    /// stored path (files and folders) → file id
    ids: HashMap<String, String>,
    page_token: Option<String>,
    marker: u64,
}

pub struct GDriveBackend {
    cfg: GDriveConfig,
    http: Http,
    st: Mutex<State>,
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

impl GDriveBackend {
    pub fn new(cfg: GDriveConfig) -> Self {
        GDriveBackend { cfg, http: Http::new(), st: Mutex::new(State::default()) }
    }

    fn call(&self, method: &str, url: &str, ctype: Option<&str>, body: Option<&[u8]>, extra: &[(&str, &str)]) -> Result<Response> {
        for attempt in 0..2 {
            let auth = format!("Bearer {}", self.cfg.token.access());
            let mut h: Vec<(&str, &str)> = vec![("Authorization", &auth)];
            if let Some(c) = ctype {
                h.push(("Content-Type", c));
            }
            h.extend_from_slice(extra);
            let r = self.http.send(method, url, &h, body)?;
            if r.status == 401 && attempt == 0 && self.cfg.token.can_refresh() {
                self.cfg.token.refresh(&self.http)?;
                continue;
            }
            return Ok(r);
        }
        unreachable!()
    }

    fn json(&self, method: &str, url: &str, body: Option<&Value>, what: &str) -> Result<Value> {
        let data = body.map(|b| serde_json::to_vec(b).unwrap());
        let r = self.call(method, url, data.as_ref().map(|_| "application/json; charset=UTF-8"), data.as_deref(), &[])?;
        if !r.ok() {
            return Err(r.error(what));
        }
        r.json()
    }

    fn find_child(&self, parent: &str, name: &str) -> Result<Option<(String, bool)>> {
        let q = format!("'{}' in parents and name = '{}' and trashed = false", esc(parent), esc(name));
        let v = self.json("GET", &format!("{API}/files?q={}&fields=files(id,mimeType)&pageSize=10&spaces=drive", encode_segment(&q)), None, "find file")?;
        Ok(v["files"].as_array().and_then(|a| a.first()).map(|f| (f["id"].as_str().unwrap_or_default().to_string(), f["mimeType"] == FOLDER)))
    }

    fn create_folder(&self, parent: &str, name: &str) -> Result<String> {
        let v = self.json("POST", &format!("{API}/files?fields=id"), Some(&json!({"name": name, "mimeType": FOLDER, "parents": [parent]})), "create folder")?;
        v["id"].as_str().map(String::from).ok_or_else(|| BackendError::Other("folder without id".into()))
    }

    fn root(&self) -> Result<String> {
        if let Some(r) = self.st.lock().unwrap().root.clone() {
            return Ok(r);
        }
        let id = match self.find_child("root", &self.cfg.folder_name)? {
            Some((id, true)) => id,
            _ => self.create_folder("root", &self.cfg.folder_name)?,
        };
        self.st.lock().unwrap().root = Some(id.clone());
        Ok(id)
    }

    /// File id of a stored path; with `create_dirs` missing parent folders are created.
    fn resolve(&self, path: &str, create_dirs: bool) -> Result<Option<String>> {
        if let Some(id) = self.st.lock().unwrap().ids.get(path).cloned() {
            return Ok(Some(id));
        }
        let mut parent = self.root()?;
        let parts: Vec<&str> = path.split('/').collect();
        let mut cur = String::new();
        for (i, p) in parts.iter().enumerate() {
            if !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(p);
            let cached = self.st.lock().unwrap().ids.get(&cur).cloned();
            let id = match cached {
                Some(id) => id,
                None => match self.find_child(&parent, p)? {
                    Some((id, _)) => id,
                    None if create_dirs && i + 1 < parts.len() => self.create_folder(&parent, p)?,
                    None => return Ok(None),
                },
            };
            self.st.lock().unwrap().ids.insert(cur.clone(), id.clone());
            parent = id;
        }
        Ok(Some(parent))
    }

    /// Id of a folder path, creating missing folders.
    fn dir_id(&self, dir: &str) -> Result<String> {
        let mut parent = self.root()?;
        let mut cur = String::new();
        for p in dir.split('/') {
            if !cur.is_empty() {
                cur.push('/');
            }
            cur.push_str(p);
            let cached = self.st.lock().unwrap().ids.get(&cur).cloned();
            let id = match cached {
                Some(id) => id,
                None => match self.find_child(&parent, p)? {
                    Some((id, _)) => id,
                    None => self.create_folder(&parent, p)?,
                },
            };
            self.st.lock().unwrap().ids.insert(cur.clone(), id.clone());
            parent = id;
        }
        Ok(parent)
    }

    fn children(&self, folder: &str) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let q = format!("'{}' in parents and trashed = false", esc(folder));
            let mut url = format!("{API}/files?q={}&fields=nextPageToken,files(id,name,mimeType,size,md5Checksum)&pageSize=1000&spaces=drive", encode_segment(&q));
            if let Some(t) = &token {
                url.push_str(&format!("&pageToken={}", encode_segment(t)));
            }
            let v = self.json("GET", &url, None, "list folder")?;
            out.extend(v["files"].as_array().cloned().unwrap_or_default());
            match v["nextPageToken"].as_str() {
                Some(t) => token = Some(t.to_string()),
                None => return Ok(out),
            }
        }
    }

    fn download(&self, path: &str, range: Option<(u64, u64)>) -> Result<Option<Vec<u8>>> {
        let Some(id) = self.resolve(path, false)? else { return Ok(None) };
        let rng = range.map(|(o, l)| format!("bytes={}-{}", o, o + l - 1));
        let extra: Vec<(&str, &str)> = rng.as_deref().map(|v| vec![("Range", v)]).unwrap_or_default();
        let r = self.call("GET", &format!("{API}/files/{id}?alt=media"), None, None, &extra)?;
        if r.status == 404 {
            self.st.lock().unwrap().ids.remove(path);
            return Ok(None);
        }
        if !r.ok() {
            return Err(r.error(&format!("download {path}")));
        }
        Ok(Some(match range {
            Some((o, l)) if r.status == 200 => r.body.get(o as usize..(o + l) as usize).map(|b| b.to_vec()).ok_or_else(|| BackendError::Other("range".into()))?,
            Some((_, l)) if r.body.len() as u64 != l => return Err(BackendError::Other(format!("range outside {path}"))),
            _ => r.body,
        }))
    }

    fn upload(&self, path: &str, data: &[u8]) -> Result<()> {
        let existing = self.resolve(path, true)?;
        let name = path.rsplit('/').next().unwrap_or(path);
        // resumable session: works for any size up to 5 TB
        let (method, url, meta) = match &existing {
            Some(id) => ("PATCH", format!("{UPLOAD}/files/{id}?uploadType=resumable&fields=id"), json!({})),
            None => {
                let parent = match path.rsplit_once('/') {
                    Some((dir, _)) => self.dir_id(dir)?,
                    None => self.root()?,
                };
                ("POST", format!("{UPLOAD}/files?uploadType=resumable&fields=id"), json!({"name": name, "parents": [parent]}))
            }
        };
        let body = serde_json::to_vec(&meta).unwrap();
        let len = data.len().to_string();
        let r = self.call(method, &url, Some("application/json; charset=UTF-8"), Some(&body), &[("X-Upload-Content-Type", "application/octet-stream"), ("X-Upload-Content-Length", &len)])?;
        if !r.ok() {
            return Err(r.error(&format!("start upload {path}")));
        }
        let session = r.header("location").ok_or_else(|| BackendError::Other("no upload session".into()))?.to_string();
        let up = self.call("PUT", &session, Some("application/octet-stream"), Some(data), &[])?;
        if !up.ok() {
            return Err(up.error(&format!("upload {path}")));
        }
        if let Some(id) = up.json().ok().and_then(|v| v["id"].as_str().map(String::from)) {
            self.st.lock().unwrap().ids.insert(path.to_string(), id);
        }
        Ok(())
    }
}

impl Backend for GDriveBackend {
    fn kind(&self) -> &'static str {
        "gdrive"
    }

    fn describe(&self) -> String {
        format!("Google Drive: {}", self.cfg.folder_name)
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
        let start_id = if start.is_empty() { Some(self.root()?) } else { self.resolve(&start, false)? };
        let Some(start_id) = start_id else { return Ok(vec![]) };
        let mut out = Vec::new();
        let mut todo = vec![(start, start_id)];
        while let Some((dir, id)) = todo.pop() {
            for f in self.children(&id)? {
                let name = f["name"].as_str().unwrap_or_default();
                let fid = f["id"].as_str().unwrap_or_default().to_string();
                let rel = if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") };
                self.st.lock().unwrap().ids.insert(rel.clone(), fid.clone());
                if f["mimeType"] == FOLDER {
                    if prefix.starts_with(&format!("{rel}/")) || rel.starts_with(prefix.trim_end_matches('/')) {
                        todo.push((rel, fid));
                    }
                } else if rel.starts_with(prefix) {
                    let size = f["size"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
                    out.push(ObjectInfo { path: rel, size, etag: f["md5Checksum"].as_str().unwrap_or_default().to_string() });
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
                Change::Put { path, data } => self.upload(&path, &data)?,
                Change::Delete { path } => {
                    if let Some(id) = self.resolve(&path, false)? {
                        let r = self.call("DELETE", &format!("{API}/files/{id}"), None, None, &[])?;
                        if !(r.ok() || r.status == 404) {
                            return Err(r.error(&format!("delete {path}")));
                        }
                        self.st.lock().unwrap().ids.remove(&path);
                    }
                }
            }
        }
        Ok(())
    }

    /// One `changes.list` request: the marker changes when any UFS file changed.
    fn change_marker(&self) -> Result<String> {
        let token = self.st.lock().unwrap().page_token.clone();
        let token = match token {
            Some(t) => t,
            None => {
                let v = self.json("GET", &format!("{API}/changes/startPageToken"), None, "start token")?;
                let t = v["startPageToken"].as_str().unwrap_or_default().to_string();
                let mut st = self.st.lock().unwrap();
                st.page_token = Some(t.clone());
                st.marker += 1; // first call: report "changed" so the engine reads everything
                return Ok(format!("{}-{}", st.marker, t));
            }
        };
        let mut t = token;
        let mut changed = false;
        loop {
            let v = self.json("GET", &format!("{API}/changes?pageToken={}&fields=nextPageToken,newStartPageToken,changes(fileId)&pageSize=1000&spaces=drive", encode_segment(&t)), None, "changes")?;
            if v["changes"].as_array().is_some_and(|a| !a.is_empty()) {
                changed = true;
            }
            if let Some(n) = v["nextPageToken"].as_str() {
                t = n.to_string();
                continue;
            }
            if let Some(n) = v["newStartPageToken"].as_str() {
                t = n.to_string();
            }
            break;
        }
        let mut st = self.st.lock().unwrap();
        st.page_token = Some(t);
        if changed {
            st.marker += 1;
        }
        Ok(st.marker.to_string())
    }

    fn capacity(&self) -> Result<Capacity> {
        let v = self.json("GET", &format!("{API}/about?fields=storageQuota,maxUploadSize"), None, "about")?;
        let num = |x: &Value| x.as_str().and_then(|s| s.parse::<u64>().ok());
        let total = num(&v["storageQuota"]["limit"]);
        let used = num(&v["storageQuota"]["usage"]);
        Ok(Capacity {
            total,
            used,
            free: total.zip(used).map(|(t, u)| t.saturating_sub(u)),
            max_object: num(&v["maxUploadSize"]),
            daily_upload: Some(750 * 1024 * 1024 * 1024),
            notes: vec!["Место Google Drive общее с Gmail и Google Фото. Загрузка — до 750 ГБ в сутки.".into()],
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_escaping() {
        assert_eq!(esc("it's"), "it\\'s");
    }

    /// Live test: UFS_TEST_GDRIVE_TOKEN (OAuth access token with drive.file scope).
    #[test]
    #[ignore]
    fn live_conformance() {
        let token = std::env::var("UFS_TEST_GDRIVE_TOKEN").expect("UFS_TEST_GDRIVE_TOKEN");
        let b = GDriveBackend::new(GDriveConfig { folder_name: format!("ufs-test-{:08x}", rand::random::<u32>()), token: OAuthToken::fixed(&token) });
        crate::tests::conformance(&b);
    }
}

//! GitHub: a (private) repository, branch `ufs`.
//!
//! * Small objects and packs live in git, written with the Git Data API: one batch = one commit,
//!   the branch is moved with a non-forced ref update (atomic; on a race we rebuild and retry).
//! * When the repository grows above `releases_after` bytes (GitHub asks to keep repositories
//!   under 1–5 GB), new packs go to assets of **draft releases** instead (2 GiB per file, total
//!   size not limited, deletable). Git then stores only a tiny pointer to the asset.
//! * Polling costs one `GET …/git/ref/heads/ufs` with `If-None-Match`.

use crate::http::{Http, Response, encode_path};
use crate::{Backend, BackendError, Capacity, Change, ObjectInfo, Result, check_path};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Prefix of a git blob that points to a release asset instead of holding the data.
const ASSET_POINTER: &str = "UFS-ASSET-POINTER v1 ";
const MB: u64 = 1024 * 1024;

#[derive(Debug, Clone)]
pub struct GitHubConfig {
    /// `https://api.github.com` (or `https://HOST/api/v3` for GitHub Enterprise Server).
    pub api: String,
    /// Upload host for release assets (`https://uploads.github.com`).
    pub uploads: String,
    pub owner: String,
    pub repo: String,
    pub branch: String,
    pub token: String,
    /// Repository size after which new packs go to release assets.
    pub releases_after: u64,
    /// Prefer release assets for packs right away.
    pub packs_in_releases: bool,
}

impl GitHubConfig {
    pub fn new(owner: &str, repo: &str, token: &str) -> Self {
        GitHubConfig {
            api: "https://api.github.com".into(),
            uploads: "https://uploads.github.com".into(),
            owner: owner.into(),
            repo: repo.into(),
            branch: "ufs".into(),
            token: token.into(),
            releases_after: 1024 * MB,
            packs_in_releases: false,
        }
    }
}

#[derive(Default)]
struct Cache {
    /// commit whose tree is loaded into `files`
    commit: Option<String>,
    /// last known head of the branch and the ETag of that response
    ref_sha: Option<String>,
    ref_etag: Option<String>,
    /// path → (blob sha, size)
    files: BTreeMap<String, (String, u64)>,
    repo_size: Option<u64>,
    release: Option<(u64, String)>,
    /// last downloaded big object (packs are read chunk by chunk)
    last_blob: Option<(String, Vec<u8>)>,
}

pub struct GitHubBackend {
    cfg: GitHubConfig,
    http: Http,
    auth: String,
    cache: Mutex<Cache>,
}

impl GitHubBackend {
    pub fn new(cfg: GitHubConfig) -> Self {
        let auth = format!("Bearer {}", cfg.token);
        GitHubBackend { cfg, http: Http::new(), auth, cache: Mutex::new(Cache::default()) }
    }

    fn repo_url(&self, rest: &str) -> String {
        format!("{}/repos/{}/{}{}", self.cfg.api, self.cfg.owner, self.cfg.repo, rest)
    }

    fn call(&self, method: &str, url: &str, accept: &str, body: Option<&Value>) -> Result<Response> {
        let data = body.map(|b| serde_json::to_vec(b).expect("json"));
        let mut h = vec![("Authorization", self.auth.as_str()), ("Accept", accept), ("X-GitHub-Api-Version", "2022-11-28")];
        if data.is_some() {
            h.push(("Content-Type", "application/json"));
        }
        self.http.send(method, url, &h, data.as_deref())
    }

    fn json(&self, method: &str, url: &str, body: Option<&Value>, what: &str) -> Result<Value> {
        let r = self.call(method, url, "application/vnd.github+json", body)?;
        if !r.ok() {
            return Err(r.error(what));
        }
        r.json()
    }

    /// Creates a private repository for a vault (the token needs the `repo` scope).
    pub fn create_repository(cfg: &GitHubConfig, description: &str) -> Result<()> {
        let b = GitHubBackend::new(cfg.clone());
        let me = b.json("GET", &format!("{}/user", cfg.api), None, "who am I")?;
        let login = me["login"].as_str().unwrap_or_default();
        let url = if login.eq_ignore_ascii_case(&cfg.owner) { format!("{}/user/repos", cfg.api) } else { format!("{}/orgs/{}/repos", cfg.api, cfg.owner) };
        let body = json!({"name": cfg.repo, "private": true, "auto_init": true, "description": description});
        let r = b.call("POST", &url, "application/vnd.github+json", Some(&body))?;
        if r.ok() || r.status == 422 && r.text().contains("already exists") {
            Ok(())
        } else {
            Err(r.error("create repository"))
        }
    }

    /// Head commit of the branch (`None` if the branch does not exist yet).
    fn head(&self) -> Result<Option<String>> {
        let etag = self.cache.lock().unwrap().ref_etag.clone();
        let url = self.repo_url(&format!("/git/ref/heads/{}", self.cfg.branch));
        let mut h = vec![("Authorization", self.auth.as_str()), ("Accept", "application/vnd.github+json"), ("X-GitHub-Api-Version", "2022-11-28")];
        if let Some(e) = etag.as_deref() {
            h.push(("If-None-Match", e));
        }
        let r = self.http.send("GET", &url, &h, None)?;
        match r.status {
            304 => Ok(self.cache.lock().unwrap().ref_sha.clone()),
            200 => {
                let v = r.json()?;
                let sha = v["object"]["sha"].as_str().map(String::from);
                let mut c = self.cache.lock().unwrap();
                c.ref_etag = r.header("etag").map(String::from);
                c.ref_sha = sha.clone();
                Ok(sha)
            }
            404 | 409 => {
                let mut c = self.cache.lock().unwrap();
                c.ref_etag = None;
                c.ref_sha = None;
                Ok(None)
            }
            _ => Err(r.error("read branch")),
        }
    }

    /// Makes sure the cached tree matches the branch head.
    fn refresh(&self) -> Result<Option<String>> {
        let head = self.head()?;
        let Some(sha) = head.clone() else {
            let mut c = self.cache.lock().unwrap();
            c.files.clear();
            c.commit = None;
            return Ok(None);
        };
        if self.cache.lock().unwrap().commit.as_deref() == Some(sha.as_str()) {
            return Ok(head);
        }
        let commit = self.json("GET", &self.repo_url(&format!("/git/commits/{sha}")), None, "read commit")?;
        let tree = commit["tree"]["sha"].as_str().ok_or_else(|| BackendError::Other("commit without tree".into()))?;
        let t = self.json("GET", &self.repo_url(&format!("/git/trees/{tree}?recursive=1")), None, "read tree")?;
        if t["truncated"].as_bool() == Some(true) {
            return Err(BackendError::Other("repository tree is too large for the GitHub API; run maintenance".into()));
        }
        let mut files = BTreeMap::new();
        for e in t["tree"].as_array().into_iter().flatten() {
            if e["type"] == "blob" {
                if let (Some(p), Some(s)) = (e["path"].as_str(), e["sha"].as_str()) {
                    files.insert(p.to_string(), (s.to_string(), e["size"].as_u64().unwrap_or(0)));
                }
            }
        }
        let mut c = self.cache.lock().unwrap();
        c.files = files;
        c.commit = Some(sha);
        Ok(head)
    }

    fn blob(&self, sha: &str) -> Result<Vec<u8>> {
        if let Some((s, d)) = &self.cache.lock().unwrap().last_blob {
            if s == sha {
                return Ok(d.clone());
            }
        }
        let r = self.call("GET", &self.repo_url(&format!("/git/blobs/{sha}")), "application/vnd.github.raw", None)?;
        if !r.ok() {
            return Err(r.error("read blob"));
        }
        if r.body.len() as u64 > MB {
            self.cache.lock().unwrap().last_blob = Some((sha.to_string(), r.body.clone()));
        }
        Ok(r.body)
    }

    fn asset_id(pointer: &[u8]) -> Option<u64> {
        std::str::from_utf8(pointer).ok()?.strip_prefix(ASSET_POINTER)?.trim().parse().ok()
    }

    /// Downloads (part of) a release asset: the API answers with a redirect to a storage URL,
    /// which is fetched without our token.
    fn asset(&self, id: u64, range: Option<(u64, u64)>) -> Result<Vec<u8>> {
        let r = self.call("GET", &self.repo_url(&format!("/releases/assets/{id}")), "application/octet-stream", None)?;
        let r = match r.status {
            302 | 301 | 307 => {
                let loc = r.header("location").ok_or_else(|| BackendError::Other("asset redirect without location".into()))?.to_string();
                let rng = range.map(|(o, l)| format!("bytes={}-{}", o, o + l - 1));
                let h: Vec<(&str, &str)> = rng.as_deref().map(|v| vec![("Range", v)]).unwrap_or_default();
                self.http.send("GET", &loc, &h, None)?
            }
            _ => r,
        };
        if !r.ok() {
            return Err(r.error("download release asset"));
        }
        match range {
            Some((o, l)) if r.status == 200 => r.body.get(o as usize..(o + l) as usize).map(|b| b.to_vec()).ok_or_else(|| BackendError::Other("asset range".into())),
            // storage servers truncate ranges that run past the end instead of failing
            Some((_, l)) if r.body.len() as u64 != l => Err(BackendError::Other("range outside release asset".into())),
            _ => Ok(r.body),
        }
    }

    fn repo_size(&self) -> Result<u64> {
        if let Some(s) = self.cache.lock().unwrap().repo_size {
            return Ok(s);
        }
        let v = self.json("GET", &self.repo_url(""), None, "read repository")?;
        let size = v["size"].as_u64().unwrap_or(0) * 1024;
        self.cache.lock().unwrap().repo_size = Some(size);
        Ok(size)
    }

    /// Draft release that receives new pack assets (created on demand; a new one when full).
    fn release(&self, force_new: bool) -> Result<(u64, String)> {
        if !force_new {
            if let Some(r) = self.cache.lock().unwrap().release.clone() {
                return Ok(r);
            }
        }
        let list = self.json("GET", &self.repo_url("/releases?per_page=100"), None, "list releases")?;
        let mut best: Option<(u32, u64, String)> = None;
        for r in list.as_array().into_iter().flatten() {
            let name = r["name"].as_str().unwrap_or_default();
            if let Some(n) = name.strip_prefix("ufs-packs-").and_then(|n| n.parse::<u32>().ok()) {
                let upload = r["upload_url"].as_str().unwrap_or_default().split('{').next().unwrap_or_default().to_string();
                if best.as_ref().is_none_or(|b| n > b.0) {
                    best = Some((n, r["id"].as_u64().unwrap_or(0), upload));
                }
            }
        }
        let rel = match best {
            Some((_, id, up)) if !force_new => (id, up),
            other => {
                let n = other.map(|b| b.0 + 1).unwrap_or(1);
                let name = format!("ufs-packs-{n:04}");
                let body = json!({"tag_name": name, "name": name, "draft": true, "prerelease": true,
                                  "body": "UFS: зашифрованные пакеты данных. Не удаляйте этот черновик релиза."});
                let v = self.json("POST", &self.repo_url("/releases"), Some(&body), "create release")?;
                let up = v["upload_url"].as_str().unwrap_or_default().split('{').next().unwrap_or_default().to_string();
                (v["id"].as_u64().unwrap_or(0), up)
            }
        };
        self.cache.lock().unwrap().release = Some(rel.clone());
        Ok(rel)
    }

    fn upload_asset(&self, path: &str, data: &[u8]) -> Result<u64> {
        let name = path.replace('/', "_");
        for force_new in [false, true] {
            let (_, upload) = self.release(force_new)?;
            let url = format!("{upload}?name={}", crate::http::encode_segment(&name));
            let r = self.http.send(
                "POST",
                &url,
                &[("Authorization", self.auth.as_str()), ("Accept", "application/vnd.github+json"), ("Content-Type", "application/octet-stream")],
                Some(data),
            )?;
            if r.ok() {
                return r.json()?["id"].as_u64().ok_or_else(|| BackendError::Other("asset without id".into()));
            }
            if r.status != 422 || force_new {
                return Err(r.error("upload release asset"));
            }
            // 422: the release is full (1000 assets) or a name clash → next release
        }
        unreachable!()
    }

    /// Creates the branch if the repository has none yet.
    fn ensure_branch(&self) -> Result<String> {
        if let Some(h) = self.refresh()? {
            return Ok(h);
        }
        let repo = self.json("GET", &self.repo_url(""), None, "read repository")?;
        let default = repo["default_branch"].as_str().unwrap_or("main").to_string();
        let r = self.call("GET", &self.repo_url(&format!("/git/ref/heads/{default}")), "application/vnd.github+json", None)?;
        let base = if r.ok() {
            r.json()?["object"]["sha"].as_str().map(String::from)
        } else {
            // empty repository: create the first commit through the contents API
            let body = json!({"message": "UFS vault", "content": B64.encode("UFS vault — encrypted data, managed by UFS.\n"), "branch": default});
            let v = self.json("PUT", &self.repo_url("/contents/README.md"), Some(&body), "initialize repository")?;
            v["commit"]["sha"].as_str().map(String::from)
        };
        let base = base.ok_or_else(|| BackendError::Other("cannot find a base commit".into()))?;
        let body = json!({"ref": format!("refs/heads/{}", self.cfg.branch), "sha": base});
        let r = self.call("POST", &self.repo_url("/git/refs"), "application/vnd.github+json", Some(&body))?;
        if !(r.ok() || r.status == 422) {
            return Err(r.error("create branch"));
        }
        self.cache.lock().unwrap().ref_etag = None;
        self.refresh()?.ok_or_else(|| BackendError::Other("branch was not created".into()))
    }
}

impl Backend for GitHubBackend {
    fn kind(&self) -> &'static str {
        "github"
    }

    fn describe(&self) -> String {
        format!("github.com/{}/{} (ветка {})", self.cfg.owner, self.cfg.repo, self.cfg.branch)
    }

    fn get(&self, path: &str) -> Result<Option<Vec<u8>>> {
        check_path(path)?;
        self.refresh()?;
        let Some((sha, _)) = self.cache.lock().unwrap().files.get(path).cloned() else { return Ok(None) };
        let data = self.blob(&sha)?;
        match Self::asset_id(&data) {
            Some(id) => Ok(Some(self.asset(id, None)?)),
            None => Ok(Some(data)),
        }
    }

    fn get_range(&self, path: &str, offset: u64, len: u64) -> Result<Vec<u8>> {
        check_path(path)?;
        let entry = self.cache.lock().unwrap().files.get(path).cloned();
        let entry = match entry {
            Some(e) => Some(e),
            None => {
                self.refresh()?;
                self.cache.lock().unwrap().files.get(path).cloned()
            }
        };
        let (sha, _) = entry.ok_or_else(|| BackendError::NotFound(path.into()))?;
        let data = self.blob(&sha)?;
        if let Some(id) = Self::asset_id(&data) {
            return self.asset(id, Some((offset, len)));
        }
        data.get(offset as usize..(offset + len) as usize).map(|b| b.to_vec()).ok_or_else(|| BackendError::Other(format!("range outside {path}")))
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>> {
        self.refresh()?;
        let c = self.cache.lock().unwrap();
        Ok(c.files
            .range(prefix.to_string()..)
            .take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, (sha, size))| ObjectInfo { path: k.clone(), size: *size, etag: sha.clone() })
            .collect())
    }

    fn apply(&self, changes: Vec<Change>) -> Result<()> {
        for c in &changes {
            check_path(c.path())?;
        }
        if changes.is_empty() {
            return Ok(());
        }
        self.ensure_branch()?;
        let to_releases = self.cfg.packs_in_releases || self.repo_size()? >= self.cfg.releases_after;
        // 1. blobs (uploaded once, reused on retries)
        let mut entries: Vec<Value> = Vec::new();
        let mut deleted_assets = Vec::new();
        for c in &changes {
            match c {
                Change::Put { path, data } => {
                    let is_pack = path.starts_with("packs/");
                    if is_pack && data.len() as u64 > 95 * MB && !to_releases {
                        return Err(BackendError::TooLarge(format!("{path}: {} bytes > GitHub 100 MB limit", data.len())));
                    }
                    let content: Vec<u8> = if is_pack && to_releases {
                        let id = self.upload_asset(path, data)?;
                        format!("{ASSET_POINTER}{id}\n").into_bytes()
                    } else {
                        data.clone()
                    };
                    let v = self.json("POST", &self.repo_url("/git/blobs"), Some(&json!({"content": B64.encode(&content), "encoding": "base64"})), "upload blob")?;
                    let sha = v["sha"].as_str().ok_or_else(|| BackendError::Other("blob without sha".into()))?;
                    entries.push(json!({"path": path, "mode": "100644", "type": "blob", "sha": sha}));
                }
                Change::Delete { path } => {
                    let known = self.cache.lock().unwrap().files.get(path).cloned();
                    if let Some((sha, size)) = known {
                        if path.starts_with("packs/") && size < 200 {
                            if let Some(id) = Self::asset_id(&self.blob(&sha)?) {
                                deleted_assets.push(id);
                            }
                        }
                        entries.push(json!({"path": path, "mode": "100644", "type": "blob", "sha": Value::Null}));
                    }
                }
            }
        }
        if entries.is_empty() {
            return Ok(());
        }
        // 2. tree + commit + non-forced ref update; on a race, rebuild on the new head
        for attempt in 0..6 {
            let head = self.refresh()?.ok_or_else(|| BackendError::Other("branch disappeared".into()))?;
            let commit = self.json("GET", &self.repo_url(&format!("/git/commits/{head}")), None, "read commit")?;
            let base_tree = commit["tree"]["sha"].as_str().unwrap_or_default().to_string();
            // deletions of paths that are already gone would fail the tree request
            let live: Vec<Value> = {
                let c = self.cache.lock().unwrap();
                entries.iter().filter(|e| !e["sha"].is_null() || c.files.contains_key(e["path"].as_str().unwrap_or_default())).cloned().collect()
            };
            if live.is_empty() {
                return Ok(());
            }
            let tree = self.json("POST", &self.repo_url("/git/trees"), Some(&json!({"base_tree": base_tree, "tree": live})), "create tree")?;
            let msg = format!("UFS: {} change(s)", live.len());
            let commit = self.json("POST", &self.repo_url("/git/commits"), Some(&json!({"message": msg, "tree": tree["sha"], "parents": [head]})), "create commit")?;
            let new_sha = commit["sha"].as_str().unwrap_or_default().to_string();
            let r = self.call(
                "PATCH",
                &self.repo_url(&format!("/git/refs/heads/{}", encode_path(&self.cfg.branch))),
                "application/vnd.github+json",
                Some(&json!({"sha": new_sha, "force": false})),
            )?;
            if r.ok() {
                let mut c = self.cache.lock().unwrap();
                c.ref_etag = None;
                c.commit = None;
                c.repo_size = None;
                drop(c);
                for id in deleted_assets {
                    let _ = self.call("DELETE", &self.repo_url(&format!("/releases/assets/{id}")), "application/vnd.github+json", None);
                }
                return Ok(());
            }
            if r.status != 422 && r.status != 409 {
                return Err(r.error("update branch"));
            }
            log::info!("github: branch moved concurrently, retry {attempt}");
            self.cache.lock().unwrap().ref_etag = None;
            std::thread::sleep(std::time::Duration::from_millis(300 * (attempt + 1)));
        }
        Err(BackendError::Conflict("the branch keeps changing; try again later".into()))
    }

    fn change_marker(&self) -> Result<String> {
        Ok(self.head()?.unwrap_or_default())
    }

    fn capacity(&self) -> Result<Capacity> {
        let size = self.repo_size()?;
        Ok(Capacity {
            used: Some(size),
            max_object: Some(if self.cfg.packs_in_releases || size >= self.cfg.releases_after { 2 * 1024 * MB } else { 95 * MB }),
            soft_limit: Some(1024 * MB),
            hard_limit: Some(5 * 1024 * MB),
            api_per_hour: Some(5000),
            notes: vec![
                "GitHub рекомендует держать репозиторий меньше 1 ГБ (строго — меньше 5 ГБ); после порога UFS кладёт пакеты во вложения черновиков релизов (до 2 ГБ на файл).".into(),
                "GitHub — хостинг кода, а не файлов: для больших объёмов надёжнее Яндекс.Диск, Google Drive или Nextcloud.".into(),
            ],
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_roundtrip() {
        assert_eq!(GitHubBackend::asset_id(format!("{ASSET_POINTER}123\n").as_bytes()), Some(123));
        assert_eq!(GitHubBackend::asset_id(b"UFSPACK1..."), None);
    }

    /// Live test: UFS_TEST_GITHUB_REPO=owner/repo, UFS_TEST_GITHUB_TOKEN=token.
    /// The repository is created (private) if it does not exist; a random branch is used.
    #[test]
    #[ignore]
    fn live_conformance() {
        let repo = std::env::var("UFS_TEST_GITHUB_REPO").expect("UFS_TEST_GITHUB_REPO");
        let token = std::env::var("UFS_TEST_GITHUB_TOKEN").expect("UFS_TEST_GITHUB_TOKEN");
        let (owner, name) = repo.split_once('/').unwrap();
        let mut cfg = GitHubConfig::new(owner, name, &token);
        cfg.branch = format!("ufs-test-{:08x}", rand::random::<u32>());
        GitHubBackend::create_repository(&cfg, "UFS test vault").unwrap();
        for releases in [false, true] {
            cfg.packs_in_releases = releases;
            cfg.branch = format!("ufs-test-{:08x}", rand::random::<u32>());
            let b = GitHubBackend::new(cfg.clone());
            crate::tests::conformance(&b);
            // clean up the test branch
            let _ = b.call("DELETE", &b.repo_url(&format!("/git/refs/heads/{}", cfg.branch)), "application/vnd.github+json", None);
        }
    }
}

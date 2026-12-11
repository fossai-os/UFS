//! Any git server over the git protocol (HTTPS or SSH): self-hosted GitLab and gitlab.com,
//! Gitea, Forgejo, Gogs, Bitbucket, a bare repository on your own server
//! (`ssh://user@host/srv/ufs.git`) or a local/network path.
//!
//! UFS keeps a bare mirror in a cache folder. Polling is one "ls-remote" (the server lists its
//! refs); data is fetched only when the branch moved. A write batch becomes one commit that is
//! pushed without force: if another computer pushed first, the server rejects the push, UFS
//! fetches and retries — the same atomicity as the GitHub backend.

use crate::{Backend, BackendError, Capacity, Change, ObjectInfo, Result, check_path};
use git2::build::TreeUpdateBuilder;
use git2::{Cred, CredentialType, FetchOptions, FileMode, Oid, PushOptions, RemoteCallbacks, Repository, Signature};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub enum GitAuth {
    /// Public repository or a local path.
    None,
    /// HTTPS: login + password / access token (GitLab: user `oauth2` + token; Bitbucket: app password).
    UserPassword { user: String, password: String },
    /// SSH with a private key file.
    SshKey { user: String, private_key: PathBuf, passphrase: Option<String> },
    /// SSH through the running ssh-agent / Pageant.
    SshAgent { user: String },
}

#[derive(Debug, Clone)]
pub struct GitConfig {
    pub url: String,
    pub branch: String,
    pub auth: GitAuth,
    /// Folder for the local mirror (inside the UFS data folder).
    pub cache_dir: PathBuf,
    /// Label for messages: `gitlab`, `gitea`, `gogs`, `bitbucket`, `git`.
    pub label: &'static str,
    /// Recommended maximum repository size (provider limits), for warnings.
    pub soft_limit: Option<u64>,
    pub hard_limit: Option<u64>,
}

impl GitConfig {
    pub fn new(url: &str, auth: GitAuth, cache_dir: PathBuf) -> Self {
        GitConfig { url: url.into(), branch: "ufs".into(), auth, cache_dir, label: "git", soft_limit: None, hard_limit: None }
    }
}

struct State {
    repo: Repository,
    /// commit of the remote branch we have locally (None = never fetched / branch absent)
    fetched: Option<Oid>,
    synced_once: bool,
}

pub struct GitBackend {
    cfg: GitConfig,
    state: Mutex<State>,
}

fn gerr(e: git2::Error) -> BackendError {
    use git2::ErrorClass as C;
    let msg = e.message().to_string();
    match e.class() {
        C::Http | C::Net | C::Ssh | C::Os if msg.contains("401") || msg.contains("403") || msg.to_lowercase().contains("auth") => BackendError::Auth(msg),
        C::Http | C::Net | C::Ssh | C::Os => BackendError::Network(msg),
        _ if e.code() == git2::ErrorCode::Auth => BackendError::Auth(msg),
        _ => BackendError::Other(format!("git: {msg}")),
    }
}

fn callbacks(auth: &GitAuth) -> RemoteCallbacks<'_> {
    let mut cb = RemoteCallbacks::new();
    let tries = Cell::new(0);
    cb.credentials(move |_url, user_from_url, allowed| {
        tries.set(tries.get() + 1);
        if tries.get() > 3 {
            return Err(git2::Error::from_str("authentication failed: check the login, password/token or SSH key"));
        }
        match auth {
            GitAuth::UserPassword { user, password } if allowed.contains(CredentialType::USER_PASS_PLAINTEXT) => {
                Cred::userpass_plaintext(user, password)
            }
            GitAuth::SshKey { user, private_key, passphrase } => {
                let u = user_from_url.unwrap_or(user);
                if allowed.contains(CredentialType::USERNAME) {
                    return Cred::username(u);
                }
                Cred::ssh_key(u, None, private_key, passphrase.as_deref())
            }
            GitAuth::SshAgent { user } => {
                let u = user_from_url.unwrap_or(user);
                if allowed.contains(CredentialType::USERNAME) {
                    return Cred::username(u);
                }
                Cred::ssh_key_from_agent(u)
            }
            _ => Cred::default(),
        }
    });
    cb
}

impl GitBackend {
    pub fn new(cfg: GitConfig) -> Result<Self> {
        let key = blake3::hash(format!("{}\n{}", cfg.url, cfg.branch).as_bytes()).to_hex()[..16].to_string();
        let dir = cfg.cache_dir.join(format!("git-{key}.git"));
        let repo = match Repository::open_bare(&dir) {
            Ok(r) => r,
            Err(_) => {
                std::fs::create_dir_all(&dir)?;
                Repository::init_bare(&dir).map_err(gerr)?
            }
        };
        let fetched = repo.refname_to_id(&format!("refs/remotes/origin/{}", cfg.branch)).ok();
        Ok(GitBackend { cfg, state: Mutex::new(State { repo, fetched, synced_once: false }) })
    }

    fn tracking_ref(&self) -> String {
        format!("refs/remotes/origin/{}", self.cfg.branch)
    }

    // Note: `Remote::list()` ("ls-remote") is not used — git2 0.20 hits undefined behaviour on
    // empty remotes. A fetch costs the same single negotiation and transfers nothing when the
    // branch did not move.
    fn fetch(&self, st: &mut State) -> Result<()> {
        let mut remote = st.repo.remote_anonymous(&self.cfg.url).map_err(gerr)?;
        let mut fo = FetchOptions::new();
        fo.remote_callbacks(callbacks(&self.cfg.auth));
        let spec = format!("+refs/heads/{0}:refs/remotes/origin/{0}", self.cfg.branch);
        remote.fetch(&[spec.as_str()], Some(&mut fo), None).map_err(gerr)?;
        st.fetched = st.repo.refname_to_id(&self.tracking_ref()).ok();
        st.synced_once = true;
        Ok(())
    }

    /// Brings the mirror up to date if the remote branch moved (or on first use).
    fn sync_mirror(&self, st: &mut State, force_check: bool) -> Result<()> {
        if st.synced_once && !force_check {
            return Ok(());
        }
        self.fetch(st)
    }

    fn find(&self, st: &State, path: &str) -> Result<Option<Vec<u8>>> {
        let Some(c) = st.fetched else { return Ok(None) };
        let commit = st.repo.find_commit(c).map_err(gerr)?;
        let tree = commit.tree().map_err(gerr)?;
        match tree.get_path(std::path::Path::new(path)) {
            Ok(e) => {
                let blob = st.repo.find_blob(e.id()).map_err(gerr)?;
                Ok(Some(blob.content().to_vec()))
            }
            Err(e) if e.code() == git2::ErrorCode::NotFound => Ok(None),
            Err(e) => Err(gerr(e)),
        }
    }
}

impl Backend for GitBackend {
    fn kind(&self) -> &'static str {
        self.cfg.label
    }

    fn describe(&self) -> String {
        format!("{} (ветка {})", self.cfg.url, self.cfg.branch)
    }

    fn get(&self, path: &str) -> Result<Option<Vec<u8>>> {
        check_path(path)?;
        let mut st = self.state.lock().unwrap();
        self.sync_mirror(&mut st, false)?;
        self.find(&st, path)
    }

    fn get_range(&self, path: &str, offset: u64, len: u64) -> Result<Vec<u8>> {
        let data = self.get(path)?.ok_or_else(|| BackendError::NotFound(path.into()))?;
        data.get(offset as usize..(offset + len) as usize).map(|b| b.to_vec()).ok_or_else(|| BackendError::Other(format!("range outside {path}")))
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>> {
        let mut st = self.state.lock().unwrap();
        self.sync_mirror(&mut st, false)?;
        let Some(c) = st.fetched else { return Ok(vec![]) };
        let tree = st.repo.find_commit(c).and_then(|c| c.tree()).map_err(gerr)?;
        let odb = st.repo.odb().map_err(gerr)?;
        let mut out = Vec::new();
        tree.walk(git2::TreeWalkMode::PreOrder, |root, e| {
            if e.kind() == Some(git2::ObjectType::Blob) {
                let path = format!("{root}{}", e.name().unwrap_or_default());
                if path.starts_with(prefix) {
                    let size = odb.read_header(e.id()).map(|(s, _)| s as u64).unwrap_or(0);
                    out.push(ObjectInfo { path, size, etag: e.id().to_string() });
                }
            }
            git2::TreeWalkResult::Ok
        })
        .map_err(gerr)?;
        Ok(out)
    }

    fn apply(&self, changes: Vec<Change>) -> Result<()> {
        for c in &changes {
            check_path(c.path())?;
        }
        if changes.is_empty() {
            return Ok(());
        }
        let mut st = self.state.lock().unwrap();
        self.sync_mirror(&mut st, false)?;
        let blobs: Vec<Option<Oid>> = changes
            .iter()
            .map(|c| match c {
                Change::Put { data, .. } => st.repo.blob(data).map(Some).map_err(gerr),
                Change::Delete { .. } => Ok(None),
            })
            .collect::<Result<_>>()?;
        let push_ref = "refs/ufs/push";
        for attempt in 0..6 {
            let commit = {
            let repo = &st.repo;
            let parent = match st.fetched {
                Some(c) => Some(repo.find_commit(c).map_err(gerr)?),
                None => None,
            };
            let base_tree = match &parent {
                Some(p) => p.tree().map_err(gerr)?,
                None => repo.find_tree(repo.treebuilder(None).and_then(|b| b.write()).map_err(gerr)?).map_err(gerr)?,
            };
            let mut upd = TreeUpdateBuilder::new();
            let mut any = false;
            for (c, b) in changes.iter().zip(&blobs) {
                match (c, b) {
                    (Change::Put { path, .. }, Some(oid)) => {
                        upd.upsert(path.as_str(), *oid, FileMode::Blob);
                        any = true;
                    }
                    (Change::Delete { path }, _) => {
                        if base_tree.get_path(std::path::Path::new(path)).is_ok() {
                            upd.remove(path.as_str());
                            any = true;
                        }
                    }
                    _ => {}
                }
            }
            if !any {
                return Ok(());
            }
            let tree_id = upd.create_updated(repo, &base_tree).map_err(gerr)?;
            let tree = repo.find_tree(tree_id).map_err(gerr)?;
            let sig = Signature::now("UFS", "ufs@localhost").map_err(gerr)?;
            let parents: Vec<&git2::Commit> = parent.iter().collect();
            let commit = repo.commit(None, &sig, &sig, &format!("UFS: {} change(s)", changes.len()), &tree, &parents).map_err(gerr)?;
            repo.reference(push_ref, commit, true, "ufs push").map_err(gerr)?;
            commit
            };

            let rejected = std::cell::RefCell::new(None::<String>);
            {
                let mut remote = st.repo.remote_anonymous(&self.cfg.url).map_err(gerr)?;
                let mut cb = callbacks(&self.cfg.auth);
                cb.push_update_reference(|_r, status| {
                    if let Some(s) = status {
                        *rejected.borrow_mut() = Some(s.to_string());
                    }
                    Ok(())
                });
                let mut po = PushOptions::new();
                po.remote_callbacks(cb);
                let spec = format!("{push_ref}:refs/heads/{}", self.cfg.branch);
                if let Err(e) = remote.push(&[spec.as_str()], Some(&mut po)) {
                    let m = e.message().to_lowercase();
                    let race = ["non-fast-forward", "fetch first", "rejected", "not present locally", "stale info"];
                    if !race.iter().any(|w| m.contains(w)) {
                        return Err(gerr(e));
                    }
                    *rejected.borrow_mut() = Some(e.message().to_string());
                }
            }
            match rejected.into_inner() {
                None => {
                    let tr = self.tracking_ref();
                    st.repo.reference(&tr, commit, true, "ufs pushed").map_err(gerr)?;
                    st.fetched = Some(commit);
                    return Ok(());
                }
                Some(why) => {
                    log::info!("git push rejected ({why}), retry {attempt}");
                    self.fetch(&mut st)?;
                    std::thread::sleep(std::time::Duration::from_millis(200 * (attempt + 1)));
                }
            }
        }
        Err(BackendError::Conflict("the branch keeps changing; try again later".into()))
    }

    fn change_marker(&self) -> Result<String> {
        let mut st = self.state.lock().unwrap();
        self.sync_mirror(&mut st, true)?;
        Ok(st.fetched.map(|o| o.to_string()).unwrap_or_default())
    }

    fn capacity(&self) -> Result<Capacity> {
        let st = self.state.lock().unwrap();
        let used = walkdir::WalkDir::new(st.repo.path()).into_iter().filter_map(|e| e.ok()).filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
        Ok(Capacity {
            used: Some(used),
            soft_limit: self.cfg.soft_limit,
            hard_limit: self.cfg.hard_limit,
            max_object: Some(95 * 1024 * 1024),
            notes: vec![
                "Размер — по локальной копии репозитория. Старые версии остаются в истории git, пока UFS не сожмёт историю; место на сервере освобождается после `git gc` на сервере.".into(),
            ],
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ufs-git-{tag}-{:08x}", rand::random::<u32>()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn conformance_with_local_bare_repository() {
        let remote = tmp("remote");
        Repository::init_bare(&remote).unwrap();
        let b = GitBackend::new(GitConfig::new(remote.to_str().unwrap(), GitAuth::None, tmp("cache"))).unwrap();
        crate::tests::conformance(&b);
    }

    /// Live test over HTTPS: UFS_TEST_GIT_URL, UFS_TEST_GIT_USER, UFS_TEST_GIT_PASSWORD (token).
    #[test]
    #[ignore]
    fn live_conformance() {
        let mut cfg = GitConfig::new(
            &std::env::var("UFS_TEST_GIT_URL").expect("UFS_TEST_GIT_URL"),
            GitAuth::UserPassword {
                user: std::env::var("UFS_TEST_GIT_USER").unwrap_or_else(|_| "git".into()),
                password: std::env::var("UFS_TEST_GIT_PASSWORD").unwrap_or_default(),
            },
            tmp("live"),
        );
        cfg.branch = format!("ufs-git-test-{:08x}", rand::random::<u32>());
        crate::tests::conformance(&GitBackend::new(cfg).unwrap());
    }

    #[test]
    fn two_mirrors_race_and_converge() {
        let remote = tmp("remote2");
        Repository::init_bare(&remote).unwrap();
        let url = remote.to_str().unwrap().to_string();
        let a = GitBackend::new(GitConfig::new(&url, GitAuth::None, tmp("ca"))).unwrap();
        let b = GitBackend::new(GitConfig::new(&url, GitAuth::None, tmp("cb"))).unwrap();
        b.get("x").unwrap(); // b looks at the (empty) remote first
        a.apply(vec![Change::Put { path: "devices/a/head".into(), data: b"a1".to_vec() }]).unwrap();
        // b has not seen a's commit: its push is rejected, it refetches and retries
        b.apply(vec![Change::Put { path: "devices/b/head".into(), data: b"b1".to_vec() }]).unwrap();
        let m = a.change_marker().unwrap();
        assert_eq!(a.get("devices/b/head").unwrap().unwrap(), b"b1");
        assert_eq!(b.get("devices/a/head").unwrap().unwrap(), b"a1");
        assert_eq!(a.change_marker().unwrap(), m);
    }
}

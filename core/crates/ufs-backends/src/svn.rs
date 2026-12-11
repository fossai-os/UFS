//! Subversion (SVN) repository: your own `svnserve`, Apache `mod_dav_svn`, VisualSVN Server,
//! Assembla, a `file:///` repository on a network share.
//!
//! UFS talks to SVN through the official command-line tools (`svn` and `svnmucc`, both are part of
//! every Subversion distribution) and does not keep a working copy:
//! * polling is one `svn info` (the last revision that touched the vault folder);
//! * reading is `svn list` / `svn cat`;
//! * a write batch is one `svnmucc` call, i.e. one atomic revision. Every computer writes only its
//!   own files, so two computers committing at the same time do not conflict; if both create the
//!   same folder at once, the loser refreshes and retries.
//!
//! The password is passed through standard input, never on the command line.

use crate::{Backend, BackendError, Capacity, Change, ObjectInfo, Result, check_path};
use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Debug, Clone)]
pub struct SvnConfig {
    /// URL of the vault folder inside the repository, e.g. `https://svn.example.com/repos/main/ufs`,
    /// `svn://server/repo/ufs`, `file:///F:/svn/repo/ufs`. The folder is created on first write.
    pub url: String,
    pub user: Option<String>,
    pub password: Option<String>,
    /// Folder with `svn` and `svnmucc`. `None` = environment variable `UFS_SVN_DIR`, then `PATH`.
    pub tools_dir: Option<PathBuf>,
    /// Folder for temporary files of a write batch.
    pub work_dir: PathBuf,
    /// Accept a self-signed / unknown-CA HTTPS certificate (own server without a public certificate).
    pub trust_unknown_ca: bool,
}

impl SvnConfig {
    pub fn new(url: &str, work_dir: PathBuf) -> Self {
        SvnConfig { url: url.trim_end_matches('/').to_string(), user: None, password: None, tools_dir: None, work_dir, trust_unknown_ca: false }
    }
}

pub struct SvnBackend {
    cfg: SvnConfig,
}

#[derive(Debug, Clone)]
struct Entry {
    path: String,
    is_dir: bool,
    size: u64,
    rev: String,
}

/// SVN error codes we react to (messages may be translated, codes are not).
fn classify(stderr: &str) -> BackendError {
    let s = stderr.trim().to_string();
    let has = |codes: &[&str]| codes.iter().any(|c| s.contains(c));
    if has(&["E170001", "E215004"]) {
        BackendError::Auth(s)
    } else if has(&["E160024", "E160028", "E160020", "E155011", "E160042", "E175005", "E195016"]) {
        BackendError::Conflict(s)
    } else if has(&["E170013", "E175002", "E175012", "E120108", "E120171", "E731001", "E730060", "E210002", "E120106"]) {
        BackendError::Network(s)
    } else if has(&["E200005", "E160013", "W160013", "E170000", "W170000", "E200009"]) {
        BackendError::NotFound(s)
    } else if s.to_lowercase().contains("authoriz") || s.contains("403") || s.contains("401") {
        BackendError::Auth(s)
    } else {
        BackendError::Other(format!("svn: {s}"))
    }
}

impl SvnBackend {
    pub fn new(cfg: SvnConfig) -> Result<Self> {
        std::fs::create_dir_all(&cfg.work_dir)?;
        let b = SvnBackend { cfg };
        // Fail early with a clear message when the tools are missing.
        b.tool("svn").arg("--version").arg("--quiet").output().map_err(|e| {
            BackendError::Other(format!("Subversion command-line tools (svn, svnmucc) not found ({e}). Install them or set the tools folder."))
        })?;
        Ok(b)
    }

    fn tool(&self, name: &str) -> Command {
        let dir = self.cfg.tools_dir.clone().or_else(|| std::env::var_os("UFS_SVN_DIR").map(PathBuf::from));
        let exe = match dir {
            Some(d) => d.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }),
            None => PathBuf::from(name),
        };
        let mut c = Command::new(exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        c.env("LC_ALL", "C").env("LANG", "C");
        c
    }

    fn common(&self, c: &mut Command) {
        c.arg("--non-interactive").arg("--no-auth-cache");
        if self.cfg.trust_unknown_ca {
            c.arg("--trust-server-cert-failures=unknown-ca,cn-mismatch");
        }
        if let Some(u) = &self.cfg.user {
            c.arg("--username").arg(u);
        }
        if self.cfg.password.is_some() {
            c.arg("--password-from-stdin");
        }
    }

    /// Runs a command, feeding the password to stdin. Returns stdout or the classified error.
    fn run(&self, mut c: Command) -> Result<Vec<u8>> {
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| BackendError::Other(format!("cannot start svn: {e}")))?;
        {
            let mut stdin = child.stdin.take().expect("stdin");
            if let Some(p) = &self.cfg.password {
                let _ = stdin.write_all(p.as_bytes());
                let _ = stdin.write_all(b"\n");
            }
        }
        let out = child.wait_with_output()?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(classify(&String::from_utf8_lossy(&out.stderr)))
        }
    }

    fn url(&self, path: &str) -> String {
        if path.is_empty() { self.cfg.url.clone() } else { format!("{}/{}", self.cfg.url, path) }
    }

    /// Recursive listing of the vault folder; `None` if the folder does not exist yet.
    fn listing(&self) -> Result<Option<Vec<Entry>>> {
        let mut c = self.tool("svn");
        c.arg("list").arg("--recursive").arg("--xml");
        self.common(&mut c);
        c.arg(self.url(""));
        match self.run(c) {
            Ok(xml) => parse_list(&xml).map(Some),
            Err(BackendError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

fn parse_list(xml: &[u8]) -> Result<Vec<Entry>> {
    use quick_xml::Reader;
    use quick_xml::events::Event;
    let mut r = Reader::from_reader(xml);
    r.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    let mut cur: Option<Entry> = None;
    let mut elem = String::new();
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                match name.as_str() {
                    "entry" => {
                        let is_dir = e.attributes().flatten().any(|a| a.key.as_ref() == b"kind" && a.value.as_ref() == b"dir");
                        cur = Some(Entry { path: String::new(), is_dir, size: 0, rev: String::new() });
                    }
                    "commit" => {
                        if let Some(c) = cur.as_mut() {
                            if let Some(a) = e.attributes().flatten().find(|a| a.key.as_ref() == b"revision") {
                                c.rev = String::from_utf8_lossy(&a.value).to_string();
                            }
                        }
                    }
                    _ => {}
                }
                elem = name;
            }
            Ok(Event::Text(t)) => {
                let text = t.unescape().map(|c| c.into_owned()).unwrap_or_default();
                if let Some(c) = cur.as_mut() {
                    match elem.as_str() {
                        "name" => c.path = text,
                        "size" => c.size = text.trim().parse().unwrap_or(0),
                        _ => {}
                    }
                }
            }
            Ok(Event::End(e)) => {
                if e.local_name().as_ref() == b"entry" {
                    if let Some(c) = cur.take() {
                        out.push(c);
                    }
                }
                elem.clear();
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(BackendError::Other(format!("svn list XML: {e}"))),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

/// Every ancestor folder of `path` ("a/b/c" → "a", "a/b").
fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(move |(i, _)| &path[..i])
}

impl Backend for SvnBackend {
    fn kind(&self) -> &'static str {
        "svn"
    }

    fn describe(&self) -> String {
        self.cfg.url.clone()
    }

    fn get(&self, path: &str) -> Result<Option<Vec<u8>>> {
        check_path(path)?;
        let mut c = self.tool("svn");
        c.arg("cat");
        self.common(&mut c);
        c.arg(self.url(path));
        match self.run(c) {
            Ok(d) => Ok(Some(d)),
            Err(BackendError::NotFound(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>> {
        Ok(self
            .listing()?
            .unwrap_or_default()
            .into_iter()
            .filter(|e| !e.is_dir && e.path.starts_with(prefix))
            .map(|e| ObjectInfo { path: e.path, size: e.size, etag: e.rev })
            .collect())
    }

    fn apply(&self, changes: Vec<Change>) -> Result<()> {
        for c in &changes {
            check_path(c.path())?;
        }
        if changes.is_empty() {
            return Ok(());
        }
        let batch = self.cfg.work_dir.join(format!("svn-batch-{:016x}", rand::random::<u64>()));
        std::fs::create_dir_all(&batch)?;
        let result = (|| {
            // Contents go to temporary files once; the action list is rebuilt on every attempt.
            let mut files = Vec::new();
            for (i, c) in changes.iter().enumerate() {
                if let Change::Put { data, .. } = c {
                    let f = batch.join(format!("{i}.bin"));
                    std::fs::write(&f, data)?;
                    files.push(Some(f));
                } else {
                    files.push(None);
                }
            }
            let mut last = None;
            for attempt in 0..6u64 {
                let listing = self.listing()?;
                let root_exists = listing.is_some();
                let entries = listing.unwrap_or_default();
                let dirs: BTreeSet<&str> = entries.iter().filter(|e| e.is_dir).map(|e| e.path.as_str()).collect();
                let existing: BTreeSet<&str> = entries.iter().filter(|e| !e.is_dir).map(|e| e.path.as_str()).collect();
                let mut actions: Vec<String> = Vec::new();
                let mut made: BTreeSet<String> = BTreeSet::new();
                if !root_exists {
                    actions.extend(["mkdir".into(), self.url("")]);
                }
                let mut alive: BTreeSet<String> = existing.iter().map(|s| s.to_string()).collect();
                for (c, f) in changes.iter().zip(&files) {
                    match c {
                        Change::Put { path, .. } => {
                            for d in ancestors(path) {
                                if !dirs.contains(d) && made.insert(d.to_string()) {
                                    actions.extend(["mkdir".into(), self.url(d)]);
                                }
                            }
                            actions.extend(["put".into(), f.as_ref().unwrap().to_string_lossy().into_owned(), self.url(path)]);
                            alive.insert(path.clone());
                        }
                        Change::Delete { path } => {
                            if alive.remove(path) {
                                actions.extend(["rm".into(), self.url(path)]);
                            }
                        }
                    }
                }
                if actions.is_empty() {
                    return Ok(());
                }
                let args_file = batch.join("actions.txt");
                std::fs::write(&args_file, actions.join("\n") + "\n")?;
                let mut c = self.tool("svnmucc");
                c.arg("-m").arg(format!("UFS: {} change(s)", changes.len()));
                self.common(&mut c);
                c.arg("-X").arg(&args_file);
                match self.run(c) {
                    Ok(_) => return Ok(()),
                    // Another computer created the same folder / moved on: refresh and retry.
                    Err(e @ (BackendError::Conflict(_) | BackendError::NotFound(_))) => {
                        log::info!("svn commit raced ({e}), retry {attempt}");
                        last = Some(e);
                        std::thread::sleep(std::time::Duration::from_millis(200 * (attempt + 1)));
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(last.unwrap_or_else(|| BackendError::Conflict("the repository keeps changing; try again later".into())))
        })();
        let _ = std::fs::remove_dir_all(&batch);
        result
    }

    fn change_marker(&self) -> Result<String> {
        let mut c = self.tool("svn");
        c.arg("info").arg("--show-item").arg("last-changed-revision").arg("--no-newline");
        self.common(&mut c);
        c.arg(self.url(""));
        match self.run(c) {
            Ok(o) => Ok(String::from_utf8_lossy(&o).trim().to_string()),
            Err(BackendError::NotFound(_)) => Ok(String::new()),
            Err(e) => Err(e),
        }
    }

    fn capacity(&self) -> Result<Capacity> {
        Ok(Capacity {
            notes: vec![
                "SVN не сообщает свободное место: ограничение задаёт администратор сервера. Удалённые файлы остаются в истории репозитория и место не освобождают.".into(),
            ],
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ufs-svn-{tag}-{:08x}", rand::random::<u32>()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn svnadmin() -> Option<Command> {
        let dir = std::env::var_os("UFS_SVN_DIR").map(PathBuf::from);
        let exe = match dir {
            Some(d) => d.join(if cfg!(windows) { "svnadmin.exe" } else { "svnadmin" }),
            None => PathBuf::from("svnadmin"),
        };
        Command::new(&exe).arg("--version").output().ok().filter(|o| o.status.success()).map(|_| Command::new(exe))
    }

    /// A fresh `file://` repository; `None` when Subversion is not installed (test is skipped).
    fn repo() -> Option<String> {
        let mut admin = svnadmin().or_else(|| {
            eprintln!("svnadmin not found (set UFS_SVN_DIR) — SVN test skipped");
            None
        })?;
        let dir = tmp("repo");
        assert!(admin.arg("create").arg(&dir).status().unwrap().success());
        let p = dir.to_string_lossy().replace('\\', "/");
        Some(if p.starts_with('/') { format!("file://{p}/vault") } else { format!("file:///{p}/vault") })
    }

    #[test]
    fn list_xml() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<lists><list path="file:///r/vault">
<entry kind="dir"><name>devices</name><commit revision="2"><author>u</author><date>x</date></commit></entry>
<entry kind="file"><name>devices/a/head</name><size>12</size><commit revision="3"><author>u</author><date>x</date></commit></entry>
</list></lists>"#;
        let e = parse_list(xml).unwrap();
        assert_eq!(e.len(), 2);
        assert!(e[0].is_dir);
        assert_eq!((e[1].path.as_str(), e[1].size, e[1].rev.as_str()), ("devices/a/head", 12, "3"));
        assert_eq!(ancestors("a/b/c").collect::<Vec<_>>(), vec!["a", "a/b"]);
    }

    #[test]
    fn conformance_with_local_repository() {
        let Some(url) = repo() else { return };
        let b = SvnBackend::new(SvnConfig::new(&url, tmp("work"))).unwrap();
        crate::tests::conformance(&b);
    }

    #[test]
    fn two_computers_write_at_once() {
        let Some(url) = repo() else { return };
        let a = std::sync::Arc::new(SvnBackend::new(SvnConfig::new(&url, tmp("wa"))).unwrap());
        let b = std::sync::Arc::new(SvnBackend::new(SvnConfig::new(&url, tmp("wb"))).unwrap());
        let ta = {
            let a = a.clone();
            std::thread::spawn(move || {
                a.apply(vec![
                    Change::Put { path: "packs/aa/a.ufp".into(), data: b"A".to_vec() },
                    Change::Put { path: "devices/a/head".into(), data: b"a1".to_vec() },
                ])
            })
        };
        let tb = {
            let b = b.clone();
            std::thread::spawn(move || {
                b.apply(vec![
                    Change::Put { path: "packs/aa/b.ufp".into(), data: b"B".to_vec() },
                    Change::Put { path: "devices/b/head".into(), data: b"b1".to_vec() },
                ])
            })
        };
        ta.join().unwrap().unwrap();
        tb.join().unwrap().unwrap();
        assert_eq!(a.get("devices/b/head").unwrap().unwrap(), b"b1");
        assert_eq!(b.get("packs/aa/a.ufp").unwrap().unwrap(), b"A");
        assert_eq!(b.list("packs/").unwrap().len(), 2);
    }
}

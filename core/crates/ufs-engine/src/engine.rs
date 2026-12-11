//! The engine: one vault on one computer.
//!
//! A synchronization pass ([`Engine::sync_now`]) runs these phases:
//! 1. **ingest** — if the storage changed, read new journal segments of other devices into the
//!    local index (inbox), learn chunk locations and folder definitions;
//! 2. **answers** — carry out questions the user has answered;
//! 3. **scan** — find local changes, upload new content, prepare operations;
//! 4. **commit** — publish one journal segment + head (local changes become visible to others);
//! 5. **inbox** — compare incoming versions with ours: apply, merge or ask the user;
//! 6. **materialize** — write downloaded files to disk, delete files deleted elsewhere
//!    (old local versions always go to the UFS history first).

use crate::content::{Uploader, assemble, hash_file};
use crate::db::{Db, HistoryRow};
use crate::model::{FileRow, FolderRow, FolderState, ProgressCell, RemoteVersion, SyncProgress, SyncReport, now_ms, same_content};
use crate::questions::{
    CompareStats, DeleteOrigin, LIST_CAP, Question, QuestionData, QuestionRow, QuestionState, VersionInfo, keep_both_name, render,
};
use crate::scan::{DiskEntry, DiskKind, Rules, os_path, scan, stat};
use crate::settings::{Direction, EngineOptions, FolderSettings};
use crate::{EngineError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};
use ufs_backends::{Backend, Change};
use ufs_crypto::{KdfParams, Key, Keys};
use ufs_format::header::{HEADER_FILE, VaultHeader};
use ufs_format::journal::{
    EntryKind, FileEntry, FolderDef, Head, KnownFolder, Op, Segment, head_path, open_head, open_segment, seal_head, seal_segment,
    segment_path,
};
use ufs_format::{Causality, Clock, DeviceId, FORMAT_VERSION, FolderId, Hlc, QuestionId, VaultId, VersionVector};

/// How to unlock a vault.
pub enum Secret {
    Password(String),
    RecoveryPhrase(String),
    /// Master key previously obtained from [`Engine::master_key`] and kept in the OS keychain.
    MasterKey(Key),
}

pub struct CreateOptions {
    /// Name of the vault shown to the user ("Дом и работа").
    pub vault_name: String,
    pub password: String,
    /// Name of this computer as other computers will see it ("ПК-ДОМ").
    pub device_name: String,
    pub kdf: KdfParams,
}

/// Result of connecting a vault folder to a local folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum ConnectOutcome {
    /// Connected; files will be downloaded by the next pass.
    Connected,
    /// The local folder is not empty: the user must choose what to do.
    NeedsAnswer { question: QuestionId },
}

/// A synchronized folder as shown to the user.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FolderInfo {
    pub id: FolderId,
    pub name: String,
    pub known: Option<KnownFolder>,
    pub local_path: Option<PathBuf>,
    pub state: FolderState,
    pub settings: FolderSettings,
    pub files: usize,
    pub bytes: u64,
    pub open_questions: usize,
}

pub struct Engine {
    /// The synchronization pass and commands that talk to the storage.
    inner: Mutex<Inner>,
    /// Quick local commands (lists, adding folders, questions, history) use their own index
    /// connection, so they never wait for a running pass, which may upload for hours.
    side: Mutex<Side>,
    progress: Arc<ProgressCell>,
}

/// Local-only part of the engine for quick commands (second SQLite connection, shared clock).
struct Side {
    db: Db,
    keys: Keys,
    device: DeviceId,
    clock: Arc<Mutex<Clock>>,
    opts: EngineOptions,
}

impl Side {
    fn tick(&self) -> Hlc {
        self.clock.lock().unwrap_or_else(|p| p.into_inner()).tick(now_ms())
    }
    fn render(&self, q: &QuestionRow) -> Result<Question> {
        render_question(&self.db, q, self.opts.lang)
    }
}

/// Publish what is ready at least this often while a big folder is being uploaded, so an
/// interrupted upload continues where it stopped (packs per upload stream).
const PUBLISH_EVERY_PACKS: usize = 4;
const PUBLISH_EVERY: Duration = Duration::from_secs(120);

struct Inner {
    backend: Arc<dyn Backend>,
    header: VaultHeader,
    master: Key,
    keys: Keys,
    db: Db,
    device: DeviceId,
    device_name: String,
    clock: Arc<Mutex<Clock>>,
    progress: Arc<ProgressCell>,
    vault_dir: PathBuf,
    opts: EngineOptions,
    last_marker: Option<String>,
    approved_local_deletes: HashSet<FolderId>,
    approved_remote_deletes: HashSet<FolderId>,
}

/// Changes prepared during a pass, applied to the index only after a successful commit.
#[derive(Default)]
struct Pending {
    ops: Vec<Op>,
    rows: Vec<FileRow>,
    close: Vec<QuestionRow>,
    /// How many ops at the start of `ops` came from the outbox (removed from it on publish).
    outbox_taken: usize,
}

impl Engine {
    /// Creates a new vault in an empty storage. Returns the engine and the 24-word recovery
    /// phrase, which must be shown to the user once.
    pub fn create(backend: Arc<dyn Backend>, data_dir: &Path, o: CreateOptions, opts: EngineOptions) -> Result<(Engine, String)> {
        if backend.get(HEADER_FILE)?.is_some() {
            return Err(EngineError::VaultExists);
        }
        let nv = VaultHeader::create(&o.vault_name, &o.password, o.kdf, now_ms())?;
        backend.apply(vec![Change::Put { path: HEADER_FILE.into(), data: nv.header.to_json() }])?;
        let phrase = nv.recovery.to_phrase();
        let inner = Inner::init(backend, nv.header, nv.master, data_dir, &o.device_name, opts)?;
        Ok((Engine::from_inner(inner)?, phrase))
    }

    /// Opens an existing vault: on a new computer (joins it) or again on a known one.
    pub fn open(backend: Arc<dyn Backend>, data_dir: &Path, secret: Secret, device_name: &str, opts: EngineOptions) -> Result<Engine> {
        let raw = backend.get(HEADER_FILE)?.ok_or(EngineError::NoVault)?;
        let header = VaultHeader::from_json(&raw)?;
        let master = match secret {
            Secret::Password(p) => header.unlock_with_password(&p)?,
            Secret::RecoveryPhrase(r) => header.unlock_with_recovery(&r)?,
            // checked in Inner::init: an existing own head must open with it
            Secret::MasterKey(k) => k,
        };
        let inner = Inner::init(backend, header, master, data_dir, device_name, opts)?;
        Engine::from_inner(inner)
    }

    fn from_inner(inner: Inner) -> Result<Engine> {
        let side = Side {
            db: Db::open(&inner.vault_dir.join("index.db"))?,
            keys: inner.keys.clone(),
            device: inner.device,
            clock: inner.clock.clone(),
            opts: inner.opts.clone(),
        };
        let progress = inner.progress.clone();
        Ok(Engine { inner: Mutex::new(inner), side: Mutex::new(side), progress })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn side(&self) -> MutexGuard<'_, Side> {
        self.side.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Where the running pass is (phase `idle` when none runs). Never waits for the pass.
    pub fn progress(&self) -> SyncProgress {
        self.progress.get()
    }

    /// Called (from the pass thread, at most ~3 times a second) as the pass advances.
    pub fn set_progress_hook(&self, hook: Option<Arc<dyn Fn(&SyncProgress) + Send + Sync>>) {
        self.progress.set_hook(hook);
    }

    pub fn vault_id(&self) -> VaultId {
        self.lock().header.vault_id
    }
    pub fn vault_name(&self) -> String {
        self.lock().header.name.clone()
    }
    pub fn device_id(&self) -> DeviceId {
        self.lock().device
    }
    pub fn device_name(&self) -> String {
        self.lock().device_name.clone()
    }
    /// Master key for storing in the OS keychain (so the password is not asked at every start).
    pub fn master_key(&self) -> Key {
        self.lock().master.clone()
    }

    pub fn change_password(&self, new_password: &str, kdf: KdfParams) -> Result<()> {
        let mut g = self.lock();
        let master = g.master.clone();
        g.header.change_password(&master, new_password, kdf)?;
        let data = g.header.to_json();
        g.backend.apply(vec![Change::Put { path: HEADER_FILE.into(), data }])?;
        Ok(())
    }

    /// Issues a new recovery phrase (the old one stops working) and returns it.
    pub fn renew_recovery_phrase(&self) -> Result<String> {
        let mut g = self.lock();
        let master = g.master.clone();
        let r = g.header.renew_recovery(&master);
        let data = g.header.to_json();
        g.backend.apply(vec![Change::Put { path: HEADER_FILE.into(), data }])?;
        Ok(r.to_phrase())
    }

    /// Adds a new folder to the vault, connected to `local_path` on this computer.
    pub fn add_folder(&self, name: &str, known: Option<KnownFolder>, local_path: &Path, settings: FolderSettings) -> Result<FolderId> {
        let g = self.side();
        fs::create_dir_all(local_path)?;
        let hlc = g.tick();
        let def = FolderDef { id: FolderId::random(), name: name.into(), known, created_by: g.device, created: hlc };
        g.db.tx(|db| {
            db.put_folder_def(&def)?;
            db.set_folder_local(&def.id, Some(local_path), FolderState::Active, &settings)?;
            push_outbox(db, Op::FolderPut { def: def.clone(), hlc })
        })?;
        Ok(def.id)
    }

    /// Connects a folder that already exists in the vault (created on another computer).
    pub fn connect_folder(&self, folder: FolderId, local_path: &Path, settings: FolderSettings) -> Result<ConnectOutcome> {
        let g = self.side();
        connect_folder(&g.db, &g.keys, folder, local_path, settings)
    }

    /// Stops synchronizing a folder on this computer. Local files and the vault folder stay.
    pub fn disconnect_folder(&self, folder: FolderId) -> Result<()> {
        let g = self.lock();
        let f = g.db.folder(&folder)?.ok_or_else(|| EngineError::NotFound(format!("folder {folder}")))?;
        g.db.tx(|db| {
            db.set_folder_local(&folder, None, FolderState::Unconnected, &f.settings)?;
            for mut r in db.files(&folder)? {
                r.local_present = false;
                r.local_size = None;
                r.local_mtime = None;
                r.need_download = false;
                db.put_file(&r)?;
            }
            Ok(())
        })
    }

    pub fn set_folder_settings(&self, folder: FolderId, settings: FolderSettings) -> Result<()> {
        let g = self.side();
        let f = g.db.folder(&folder)?.ok_or_else(|| EngineError::NotFound(format!("folder {folder}")))?;
        g.db.set_folder_local(&folder, f.local_path.as_deref(), f.state, &settings)
    }

    pub fn pause_folder(&self, folder: FolderId, paused: bool) -> Result<()> {
        let g = self.side();
        let f = g.db.folder(&folder)?.ok_or_else(|| EngineError::NotFound(format!("folder {folder}")))?;
        let state = match (paused, f.state) {
            (true, FolderState::Active | FolderState::Unavailable) => FolderState::Paused,
            (false, FolderState::Paused) => FolderState::Active,
            (_, s) => s,
        };
        g.db.set_folder_state(&folder, state)
    }

    pub fn folders(&self) -> Result<Vec<FolderInfo>> {
        let g = self.side();
        let open = g.db.questions(&[QuestionState::Open])?;
        g.db.folders()?
            .into_iter()
            .filter(|f| !f.removed)
            .map(|f| {
                let rows = g.db.files(&f.def.id)?;
                let files: Vec<&FileEntry> = rows.iter().filter_map(|r| r.entry.as_ref()).filter(|e| e.kind == EntryKind::File).collect();
                Ok(FolderInfo {
                    id: f.def.id,
                    name: f.def.name.clone(),
                    known: f.def.known,
                    local_path: f.local_path.clone(),
                    state: f.state,
                    settings: f.settings.clone(),
                    files: files.len(),
                    bytes: files.iter().map(|e| e.size).sum(),
                    open_questions: open.iter().filter(|q| q.folder == Some(f.def.id)).count(),
                })
            })
            .collect()
    }

    /// Other computers of this vault: (id, name, last activity ms).
    pub fn devices(&self) -> Result<Vec<(DeviceId, String, u64)>> {
        let g = self.side();
        Ok(g.db.devices()?.into_iter().filter(|(d, _, _)| *d != g.device).collect())
    }

    /// Cheap check whether other computers published something since the last pass.
    pub fn remote_changed(&self) -> Result<bool> {
        let g = self.lock();
        let m = g.backend.change_marker()?;
        Ok(g.last_marker.as_deref() != Some(m.as_str()))
    }

    /// Runs one synchronization pass.
    pub fn sync_now(&self) -> Result<SyncReport> {
        self.lock().sync()
    }

    /// Open and answered-but-not-yet-applied questions, rendered in the engine language.
    pub fn questions(&self) -> Result<Vec<Question>> {
        let g = self.side();
        g.db.questions(&[QuestionState::Open, QuestionState::Answered])?.iter().map(|q| g.render(q)).collect()
    }

    pub fn question(&self, id: QuestionId) -> Result<Question> {
        let g = self.side();
        let q = g.db.question(&id)?.ok_or_else(|| EngineError::NotFound(format!("question {id}")))?;
        g.render(&q)
    }

    /// Answers a question. With `apply_to_similar`, the same choice is applied to all open
    /// questions of the same kind in the same folder. Then a synchronization pass is run.
    pub fn answer(&self, id: QuestionId, choice: &str, apply_to_similar: bool) -> Result<SyncReport> {
        self.record_answer(id, choice, apply_to_similar)?;
        // Carry it out now, unless a pass is running: then the next pass does (the caller should
        // ask for one; the report says `deferred`).
        match self.inner.try_lock() {
            Ok(mut g) => g.sync(),
            Err(TryLockError::Poisoned(p)) => p.into_inner().sync(),
            Err(TryLockError::WouldBlock) => Ok(SyncReport { idle: true, deferred: true, ..Default::default() }),
        }
    }

    fn record_answer(&self, id: QuestionId, choice: &str, apply_to_similar: bool) -> Result<()> {
        let g = self.side();
        let q = g.db.question(&id)?.ok_or_else(|| EngineError::NotFound(format!("question {id}")))?;
        if q.state != QuestionState::Open {
            return Err(EngineError::InvalidAnswer("the question is already answered".into()));
        }
        if !q.data.choice_ids().contains(&choice) {
            return Err(EngineError::InvalidAnswer(format!("{choice:?} is not one of {:?}", q.data.choice_ids())));
        }
        let mut targets = vec![q.clone()];
        if apply_to_similar {
            for o in g.db.questions(&[QuestionState::Open])? {
                if o.id != q.id && o.folder == q.folder && o.data.kind() == q.data.kind() && o.data.choice_ids().contains(&choice) {
                    targets.push(o);
                }
            }
        }
        g.db.tx(|db| {
            for mut t in targets {
                t.state = QuestionState::Answered;
                t.answer = Some(choice.to_string());
                db.put_question(&t)?;
            }
            Ok(())
        })
    }

    /// Local versions kept by UFS before they were replaced or deleted.
    pub fn history(&self, folder: Option<FolderId>, path: Option<&str>) -> Result<Vec<HistoryRow>> {
        self.side().db.history(folder.as_ref(), path)
    }

    /// Copies a history version back into its folder (as `name (восстановлено …).ext` if the
    /// original name is taken). Returns the restored path.
    pub fn restore_history(&self, id: i64) -> Result<PathBuf> {
        let g = self.side();
        let h = g.db.history(None, None)?.into_iter().find(|h| h.id == id).ok_or_else(|| EngineError::NotFound(format!("history {id}")))?;
        let f = g.db.folder(&h.folder)?.ok_or_else(|| EngineError::NotFound("folder".into()))?;
        let root = f.local_path.ok_or_else(|| EngineError::Other("the folder is not connected on this computer".into()))?;
        let mut target = os_path(&root, &h.path);
        if target.exists() {
            let name = ufs_format::path::file_name(&h.path);
            let tag = match g.opts.lang {
                crate::Lang::Ru => "восстановлено",
                crate::Lang::En => "restored",
            };
            let alt = keep_both_name(name, tag, h.time_ms as i64, g.opts.lang).replace(&format!("с {tag}"), tag).replace(&format!("from {tag}"), tag);
            target = target.with_file_name(alt);
        }
        if let Some(p) = target.parent() {
            fs::create_dir_all(p)?;
        }
        fs::copy(&h.stored, &target)?;
        Ok(target)
    }

    /// Removes history versions older than the configured retention.
    pub fn prune_history(&self) -> Result<usize> {
        let g = self.side();
        let limit = now_ms().saturating_sub(g.opts.keep_versions_days as u64 * 86_400_000);
        let mut n = 0;
        for h in g.db.history(None, None)? {
            if h.time_ms < limit {
                let _ = fs::remove_file(&h.stored);
                g.db.delete_history(h.id)?;
                n += 1;
            }
        }
        Ok(n)
    }
}

// =============================================================================================
// Inner
// =============================================================================================

fn stat_matches(r: &FileRow, d: &DiskEntry) -> bool {
    match d.kind {
        DiskKind::Dir => r.entry.as_ref().is_some_and(|e| e.kind == EntryKind::Dir),
        DiskKind::File => r.local_size == Some(d.size as i64) && r.local_mtime == Some(d.mtime_ms),
    }
}

fn set_local(r: &mut FileRow, d: Option<&DiskEntry>) {
    r.local_present = d.is_some();
    r.local_size = d.map(|d| d.size as i64);
    r.local_mtime = d.map(|d| d.mtime_ms);
}

fn info_from_disk(d: Option<&DiskEntry>, device_name: &str) -> VersionInfo {
    VersionInfo { exists: d.is_some(), size: d.map(|d| d.size).unwrap_or(0), mtime_ms: d.map(|d| d.mtime_ms).unwrap_or(0), device_name: device_name.into() }
}

fn info_from_entry(e: Option<&FileEntry>, device_name: &str) -> VersionInfo {
    VersionInfo { exists: e.is_some(), size: e.map(|e| e.size).unwrap_or(0), mtime_ms: e.map(|e| e.mtime_ms).unwrap_or(0), device_name: device_name.into() }
}

impl Inner {
    fn init(backend: Arc<dyn Backend>, header: VaultHeader, master: Key, data_dir: &Path, device_name: &str, opts: EngineOptions) -> Result<Inner> {
        let vault_dir = data_dir.join("vaults").join(header.vault_id.to_hex());
        fs::create_dir_all(vault_dir.join("versions"))?;
        let db = Db::open(&vault_dir.join("index.db"))?;
        let keys = header.keys(&master);
        let device = match db.meta("device_id")? {
            Some(s) => s.parse().map_err(|_| EngineError::Damaged("device id".into()))?,
            None => {
                let d = DeviceId::random();
                db.set_meta("device_id", &d.to_hex())?;
                d
            }
        };
        db.set_meta("device_name", device_name)?;
        db.set_meta("vault_id", &header.vault_id.to_hex())?;
        db.set_device(&device, device_name, now_ms())?;
        let mut clock = Clock::new(device);
        clock.observe(&Hlc { wall_ms: db.meta_u64("clock_wall")?, counter: db.meta_u64("clock_counter")? as u32, device });
        let clock = Arc::new(Mutex::new(clock));
        let inner = Inner {
            backend,
            header,
            master,
            keys,
            db,
            device,
            device_name: device_name.into(),
            clock,
            progress: Arc::new(ProgressCell::default()),
            vault_dir,
            opts,
            last_marker: None,
            approved_local_deletes: HashSet::new(),
            approved_remote_deletes: HashSet::new(),
        };
        // Make this computer visible to the others (and check that the key is right:
        // an existing own head must open with it).
        let own = inner.backend.get(&head_path(&device))?;
        match own {
            Some(blob) => {
                open_head(&inner.keys, &device, &blob).map_err(|_| EngineError::WrongSecret)?;
            }
            None => {
                // a new computer: the key must open the head of another computer, if there is one
                let other = inner.backend.list("devices/")?.into_iter().find_map(|o| {
                    let d: DeviceId = o.path.strip_prefix("devices/")?.strip_suffix("/head")?.parse().ok()?;
                    (d != device).then_some(d)
                });
                if let Some(d) = other {
                    if let Some(blob) = inner.backend.get(&head_path(&d))? {
                        open_head(&inner.keys, &d, &blob).map_err(|_| EngineError::WrongSecret)?;
                    }
                }
                inner.write_head(inner.db.meta_u64("own_seq")?)?
            }
        }
        if inner.db.meta("own_seq")?.is_none() {
            inner.db.set_meta("own_seq", "0")?;
        }
        Ok(inner)
    }

    fn tick(&self) -> Hlc {
        self.clock.lock().unwrap_or_else(|p| p.into_inner()).tick(now_ms())
    }

    fn device_label(&self, d: &DeviceId) -> String {
        if *d == self.device {
            return self.device_name.clone();
        }
        self.db.device_name(d).ok().flatten().unwrap_or_else(|| format!("#{}", d.short()))
    }

    fn head(&self, seq: u64) -> Head {
        Head { device: self.device, device_name: self.device_name.clone(), seq, snapshot_seq: None, updated_ms: now_ms(), format_version: FORMAT_VERSION }
    }

    fn write_head(&self, seq: u64) -> Result<()> {
        let blob = seal_head(&self.keys, &self.head(seq))?;
        self.backend.apply(vec![Change::Put { path: head_path(&self.device), data: blob }])?;
        Ok(())
    }

    fn outbox(&self) -> Result<Vec<Op>> {
        read_outbox(&self.db)
    }

    fn new_question(&self, folder: Option<FolderId>, path: &str, data: QuestionData) -> Result<QuestionRow> {
        new_question(&self.db, folder, path, data)
    }

    fn close_question(&self, mut q: QuestionRow, note: Option<String>) -> Result<()> {
        q.state = QuestionState::Closed;
        if note.is_some() {
            q.note = note;
        }
        self.db.put_question(&q)
    }

    /// Paths frozen by not-yet-closed questions, per folder.
    fn frozen(&self, folder: &FolderId) -> Result<HashMap<String, QuestionRow>> {
        Ok(self
            .db
            .questions(&[QuestionState::Open, QuestionState::Answered])?
            .into_iter()
            .filter(|q| q.folder.as_ref() == Some(folder) && matches!(q.data, QuestionData::FileConflict { .. } | QuestionData::BadName { .. }))
            .map(|q| (q.path.clone(), q))
            .collect())
    }

    // ------------------------------------------------------------------------------------------
    // the pass
    // ------------------------------------------------------------------------------------------

    fn sync(&mut self) -> Result<SyncReport> {
        let r = self.sync_pass();
        self.progress.idle();
        r
    }

    fn sync_pass(&mut self) -> Result<SyncReport> {
        let mut rep = SyncReport::default();
        self.approved_local_deletes.clear();
        self.approved_remote_deletes.clear();
        let questions_before = self.db.questions(&[QuestionState::Open])?.len();

        self.progress.phase("checking", 0, 0);
        self.ingest(&mut rep)?;

        let mut up = Uploader::new(self.keys.clone(), self.backend.clone(), self.opts.pack_target, self.progress.clone());
        let outbox = self.outbox()?;
        let mut pend = Pending { outbox_taken: outbox.len(), ops: outbox, ..Default::default() };
        self.execute_answers(&mut up, &mut pend, &mut rep)?;

        let folders: Vec<FolderRow> =
            self.db.folders()?.into_iter().filter(|f| !f.removed && matches!(f.state, FolderState::Active | FolderState::Unavailable)).collect();
        let (files, bytes) = self.upload_estimate(&folders)?;
        self.progress.phase("uploading", files, bytes);
        let mut last_publish = Instant::now();
        for f in &folders {
            self.scan_folder(f, &mut up, &mut pend, &mut rep, &mut last_publish)?;
        }
        self.publish(&mut up, &mut pend, &mut rep)?;
        rep.uploaded_bytes = up.uploaded_bytes;

        let folders: Vec<FolderRow> = self.db.folders()?.into_iter().filter(|f| !f.removed).collect();
        for f in &folders {
            self.process_inbox(f, &mut rep)?;
        }
        let folders: Vec<FolderRow> = self
            .db
            .folders()?
            .into_iter()
            .filter(|f| !f.removed && f.state == FolderState::Active && f.settings.direction != Direction::UploadOnly)
            .collect();
        let (files, bytes) = self.download_estimate(&folders)?;
        self.progress.phase("downloading", files, bytes);
        for f in &folders {
            self.materialize(f, &mut rep)?;
        }
        let questions_after = self.db.questions(&[QuestionState::Open])?.len();
        rep.new_questions = questions_after.saturating_sub(questions_before);
        rep.idle = rep.uploaded_files == 0
            && rep.downloaded_files == 0
            && rep.deleted_local == 0
            && rep.published_ops == 0
            && rep.remote_segments == 0
            && rep.new_questions == 0;
        Ok(rep)
    }

    // ----- 1. ingest --------------------------------------------------------------------------

    fn ingest(&mut self, rep: &mut SyncReport) -> Result<()> {
        let marker = self.backend.change_marker()?;
        if self.last_marker.as_deref() == Some(marker.as_str()) {
            return Ok(());
        }
        let devices: Vec<DeviceId> = self
            .backend
            .list("devices/")?
            .into_iter()
            .filter_map(|o| o.path.strip_prefix("devices/")?.strip_suffix("/head")?.parse().ok())
            .collect();
        for dev in devices.into_iter().filter(|d| *d != self.device) {
            let Some(blob) = self.backend.get(&head_path(&dev))? else { continue };
            let head = match open_head(&self.keys, &dev, &blob) {
                Ok(h) => h,
                Err(e) => {
                    rep.errors.push(format!("head of device {}: {e}", dev.short()));
                    continue;
                }
            };
            self.db.set_device(&dev, &head.device_name, head.updated_ms)?;
            let seen = self.db.device_seen(&dev)?;
            for seq in seen + 1..=head.seq {
                let Some(blob) = self.backend.get(&segment_path(&dev, seq))? else {
                    rep.errors.push(format!("segment {seq} of {} is missing", head.device_name));
                    break;
                };
                let seg: Segment = open_segment(&self.keys, &dev, seq, &blob)?;
                for op in &seg.ops {
                    self.clock.lock().unwrap_or_else(|p| p.into_inner()).observe(op.hlc());
                }
                self.db.tx(|db| {
                    for op in seg.ops {
                        apply_remote_op(db, dev, op)?;
                    }
                    db.set_device_seen(&dev, seq)?;
                    Ok(())
                })?;
                rep.remote_segments += 1;
            }
        }
        self.last_marker = Some(marker);
        Ok(())
    }

    // ----- 2. answers --------------------------------------------------------------------------

    fn execute_answers(&mut self, up: &mut Uploader, pend: &mut Pending, rep: &mut SyncReport) -> Result<()> {
        for q in self.db.questions(&[QuestionState::Answered])? {
            let choice = q.answer.clone().unwrap_or_default();
            let r = self.execute_answer(&q, &choice, up, pend);
            if let Err(e) = r {
                rep.errors.push(format!("answer to {}: {e}", q.path));
            }
        }
        Ok(())
    }

    fn folder_row(&self, f: &FolderId) -> Result<FolderRow> {
        folder_row(&self.db, f)
    }

    fn execute_answer(&mut self, q: &QuestionRow, choice: &str, up: &mut Uploader, pend: &mut Pending) -> Result<()> {
        let fid = q.folder.ok_or_else(|| EngineError::Damaged("question without folder".into()))?;
        let folder = self.folder_row(&fid)?;
        match &q.data {
            QuestionData::FileConflict { remote_version: rv, .. } => {
                let root = folder.local_path.clone().ok_or_else(|| EngineError::Other("folder not connected".into()))?;
                let os = os_path(&root, &q.path);
                let disk = stat(&os);
                let mut row = self.db.file(&fid, &q.path)?.unwrap_or_else(|| FileRow::new(fid, q.path.clone(), rv.hlc));
                let mut vv = row.vv.clone();
                vv.merge(&rv.vv);
                vv.bump(self.device);
                let hlc = self.tick();
                if choice == "keep_both" {
                    if let Some(e) = &rv.entry {
                        let name = keep_both_name(ufs_format::path::file_name(&q.path), &self.device_label(&rv.device), e.mtime_ms, self.opts.lang);
                        let mut target = os.with_file_name(&name);
                        let mut n = 2;
                        while target.exists() {
                            target = os.with_file_name(format!("{n} {name}"));
                            n += 1;
                        }
                        self.write_entry(e, &target)?;
                    }
                }
                match choice {
                    "keep_local" | "keep_both" => match disk {
                        Some(d) if d.kind == DiskKind::File => {
                            let c = up.add_file(&self.db, &os)?;
                            let entry = file_entry(&d, c.hash, c.chunks);
                            pend.ops.push(Op::Put { folder: fid, path: q.path.clone(), entry: entry.clone(), version: vv.clone(), hlc });
                            row.entry = Some(entry);
                            set_local(&mut row, Some(&d));
                        }
                        Some(d) => {
                            let entry = dir_entry(&d);
                            pend.ops.push(Op::Put { folder: fid, path: q.path.clone(), entry: entry.clone(), version: vv.clone(), hlc });
                            row.entry = Some(entry);
                            set_local(&mut row, Some(&d));
                        }
                        None => {
                            pend.ops.push(Op::Delete { folder: fid, path: q.path.clone(), version: vv.clone(), hlc });
                            row.entry = None;
                            set_local(&mut row, None);
                        }
                    },
                    "keep_remote" => {
                        match &rv.entry {
                            Some(e) => pend.ops.push(Op::Put { folder: fid, path: q.path.clone(), entry: e.clone(), version: vv.clone(), hlc }),
                            None => pend.ops.push(Op::Delete { folder: fid, path: q.path.clone(), version: vv.clone(), hlc }),
                        }
                        row.entry = rv.entry.clone();
                        // record the current disk state so that materialize may replace it
                        set_local(&mut row, disk.as_ref());
                        row.need_download = disk.is_some() || row.entry.is_some();
                    }
                    _ => unreachable!("validated choice"),
                }
                row.vv = vv;
                row.hlc = hlc;
                row.force_put = false;
                if choice != "keep_remote" {
                    row.need_download = false;
                }
                pend.rows.push(row);
                pend.close.push(q.clone());
            }
            QuestionData::MassDelete { origin: DeleteOrigin::Local, paths, .. } => {
                match choice {
                    "delete_everywhere" => {
                        self.approved_local_deletes.insert(fid);
                        pend.close.push(q.clone());
                    }
                    _ => {
                        self.db.tx(|db| {
                            for p in paths {
                                if let Some(mut r) = db.file(&fid, p)? {
                                    if r.entry.is_some() {
                                        set_local(&mut r, None);
                                        r.need_download = true;
                                        db.put_file(&r)?;
                                    }
                                }
                            }
                            Ok(())
                        })?;
                        self.close_question(q.clone(), None)?;
                    }
                }
            }
            QuestionData::MassDelete { origin: DeleteOrigin::Remote, paths, held, .. } => match choice {
                "delete_here" => {
                    self.db.tx(|db| {
                        for (p, v) in paths.iter().zip(held) {
                            db.put_inbox(&fid, p, v)?;
                        }
                        Ok(())
                    })?;
                    self.approved_remote_deletes.insert(fid);
                    self.close_question(q.clone(), None)?;
                }
                _ => {
                    for (p, v) in paths.iter().zip(held) {
                        let Some(mut r) = self.db.file(&fid, p)? else { continue };
                        let Some(entry) = r.entry.clone() else { continue };
                        r.vv.merge(&v.vv);
                        r.vv.bump(self.device);
                        r.hlc = self.tick();
                        pend.ops.push(Op::Put { folder: fid, path: p.clone(), entry, version: r.vv.clone(), hlc: r.hlc });
                        pend.rows.push(r);
                    }
                    pend.close.push(q.clone());
                }
            },
            QuestionData::FirstConnect { .. } => {
                let root = folder.local_path.clone().ok_or_else(|| EngineError::Other("folder has no local path".into()))?;
                match choice {
                    "cancel" => {
                        self.db.set_folder_local(&fid, None, FolderState::Unconnected, &folder.settings)?;
                    }
                    "merge" => {
                        self.db.set_folder_state(&fid, FolderState::Active)?;
                        self.db.mark_missing_for_download(&fid)?;
                    }
                    "take_remote" => {
                        let rules = Rules::build(&root, &folder.settings);
                        let disk = scan(&root, &rules);
                        let rows: HashMap<String, FileRow> = self.db.files(&fid)?.into_iter().map(|r| (r.path.clone(), r)).collect();
                        for (p, d) in disk.entries.iter().filter(|(_, d)| d.kind == DiskKind::File) {
                            let os = os_path(&root, p);
                            let same = match rows.get(p).and_then(|r| r.entry.as_ref()) {
                                Some(e) if e.kind == EntryKind::File && e.size == d.size => hash_file(&self.keys, &os)? == e.hash,
                                _ => false,
                            };
                            if !same {
                                self.move_to_history(&fid, p, &os, "first_connect_take_remote")?;
                            }
                        }
                        self.db.set_folder_state(&fid, FolderState::Active)?;
                        self.db.mark_missing_for_download(&fid)?;
                    }
                    "take_local" => {
                        self.db.tx(|db| {
                            for mut r in db.files(&fid)? {
                                if r.entry.is_some() {
                                    r.local_present = true;
                                    r.local_size = None;
                                    r.local_mtime = None;
                                    r.need_download = false;
                                    db.put_file(&r)?;
                                }
                            }
                            db.set_folder_state(&fid, FolderState::Active)?;
                            Ok(())
                        })?;
                        self.approved_local_deletes.insert(fid);
                    }
                    _ => unreachable!("validated choice"),
                }
                self.close_question(q.clone(), None)?;
            }
            QuestionData::BadName { suggested, .. } => {
                let mut row = self.db.file(&fid, &q.path)?.ok_or_else(|| EngineError::NotFound(q.path.clone()))?;
                if choice == "rename" {
                    if let (Some(root), Some(e)) = (folder.local_path.as_ref(), row.entry.as_ref()) {
                        let parent = ufs_format::path::parent(&q.path).map(|p| os_path(root, p)).unwrap_or_else(|| root.clone());
                        fs::create_dir_all(&parent)?;
                        self.write_entry(e, &parent.join(suggested))?;
                    }
                }
                row.skip = true;
                row.need_download = false;
                self.db.put_file(&row)?;
                self.close_question(q.clone(), None)?;
            }
        }
        Ok(())
    }

    // ----- 3. scan -----------------------------------------------------------------------------

    /// Files (and their bytes) the scan will have to read: new or changed since the last pass.
    fn upload_estimate(&self, folders: &[FolderRow]) -> Result<(u64, u64)> {
        let (mut files, mut bytes) = (0u64, 0u64);
        for f in folders {
            let Some(root) = f.local_path.as_ref() else { continue };
            if !root.is_dir() || f.settings.direction == Direction::DownloadOnly {
                continue;
            }
            let disk = scan(root, &Rules::build(root, &f.settings));
            let rows: HashMap<String, FileRow> = self.db.files(&f.def.id)?.into_iter().map(|r| (r.path.clone(), r)).collect();
            for (path, d) in &disk.entries {
                if d.kind != DiskKind::File {
                    continue;
                }
                if let Some(r) = rows.get(path) {
                    if r.skip || (r.local_present && r.entry.is_some() && !r.need_download && !r.force_put && stat_matches(r, d)) {
                        continue;
                    }
                }
                files += 1;
                bytes += d.size;
            }
        }
        Ok((files, bytes))
    }

    /// Files (and bytes) waiting to be downloaded.
    fn download_estimate(&self, folders: &[FolderRow]) -> Result<(u64, u64)> {
        let (mut files, mut bytes) = (0u64, 0u64);
        for f in folders {
            for r in self.db.files(&f.def.id)? {
                if let Some(e) = r.entry.as_ref().filter(|e| r.need_download && !r.skip && e.kind == EntryKind::File) {
                    files += 1;
                    bytes += e.size;
                }
            }
        }
        Ok((files, bytes))
    }

    fn scan_folder(&mut self, f: &FolderRow, up: &mut Uploader, pend: &mut Pending, rep: &mut SyncReport, last_publish: &mut Instant) -> Result<()> {
        let fid = f.def.id;
        let Some(root) = f.local_path.clone() else { return Ok(()) };
        if !root.is_dir() {
            if f.state != FolderState::Unavailable {
                self.db.set_folder_state(&fid, FolderState::Unavailable)?;
            }
            rep.errors.push(format!("folder «{}» is unavailable: {}", f.def.name, root.display()));
            return Ok(());
        }
        if f.state == FolderState::Unavailable {
            self.db.set_folder_state(&fid, FolderState::Active)?;
        }
        if f.settings.direction == Direction::DownloadOnly {
            return Ok(());
        }
        let upload_only = f.settings.direction == Direction::UploadOnly;
        let rules = Rules::build(&root, &f.settings);
        let disk = scan(&root, &rules);
        rep.errors.extend(disk.problems.iter().cloned());
        let rows: HashMap<String, FileRow> = self.db.files(&fid)?.into_iter().map(|r| (r.path.clone(), r)).collect();
        let frozen = self.frozen(&fid)?;

        for (path, d) in &disk.entries {
            if frozen.contains_key(path) {
                continue;
            }
            // Publish what is ready from time to time: an interrupted upload then goes on from here.
            // (publishing waits for the running uploads: with parallel uploads publish less often)
            let unpublished = up.unpublished_packs();
            if unpublished >= PUBLISH_EVERY_PACKS * up.streams() || (unpublished > 0 && last_publish.elapsed() >= PUBLISH_EVERY) {
                self.publish(up, pend, rep)?;
                *last_publish = Instant::now();
            }
            let os = os_path(&root, path);
            let row = rows.get(path);
            let r = match row {
                Some(r) if r.skip => continue,
                Some(r) => r.clone(),
                None => FileRow::new(fid, path.clone(), self.tick()),
            };
            let known_local = r.local_present && r.entry.is_some();
            if known_local && !r.need_download && !r.force_put && stat_matches(&r, d) {
                continue; // unchanged
            }
            // counted in the progress estimate: report it as done whichever way it ends
            let mut counted = (d.kind == DiskKind::File).then(|| FileProgress::new(self.progress.clone(), path, d.size));
            // Disk has content this device has not synchronized yet while a different version is known
            // (first connection, file created on two computers, local edit while a download was pending).
            let unsynced_vs_known = r.entry.is_some() && (!r.local_present || (r.need_download && !stat_matches(&r, d)));
            if unsynced_vs_known && !upload_only {
                let e = r.entry.as_ref().unwrap();
                let same = match (d.kind, &e.kind) {
                    (DiskKind::Dir, EntryKind::Dir) => true,
                    (DiskKind::File, EntryKind::File) => e.size == d.size && hash_file(&self.keys, &os)? == e.hash,
                    _ => false,
                };
                let mut r = r;
                if same {
                    set_local(&mut r, Some(d));
                    r.need_download = false;
                    self.db.put_file(&r)?;
                } else {
                    let remote_dev = r.hlc.device;
                    self.new_question(
                        Some(fid),
                        path,
                        QuestionData::FileConflict {
                            local: info_from_disk(Some(d), &self.device_name),
                            remote: info_from_entry(r.entry.as_ref(), &self.device_label(&remote_dev)),
                            remote_version: r.as_remote(remote_dev),
                        },
                    )?;
                }
                continue;
            }
            if r.need_download && !upload_only && stat_matches(&r, d) && !r.force_put {
                continue; // a download is pending and the local file was not touched: materialize will replace it
            }
            // local addition or modification
            let entry = match d.kind {
                DiskKind::Dir => {
                    if r.entry.as_ref().is_some_and(|e| e.kind == EntryKind::Dir) && !r.force_put {
                        let mut r = r;
                        set_local(&mut r, Some(d));
                        self.db.put_file(&r)?;
                        continue;
                    }
                    dir_entry(d)
                }
                DiskKind::File => {
                    if let Some(c) = counted.as_mut() {
                        c.read_by_uploader = true;
                    }
                    let c = match up.add_file(&self.db, &os) {
                        Ok(c) => c,
                        Err(e) => {
                            rep.errors.push(format!("{}: {e}", os.display()));
                            continue;
                        }
                    };
                    // the file changed while it was being read: try again next pass
                    if stat(&os).as_ref() != Some(d) {
                        rep.errors.push(format!("{}: is being changed, will retry", os.display()));
                        continue;
                    }
                    let same = r.entry.as_ref().is_some_and(|e| e.kind == EntryKind::File && e.hash == c.hash);
                    if same && !r.force_put && r.local_present {
                        let mut r = r;
                        set_local(&mut r, Some(d));
                        r.need_download = false;
                        self.db.put_file(&r)?;
                        continue;
                    }
                    rep.uploaded_files += 1;
                    file_entry(d, c.hash, c.chunks)
                }
            };
            let mut r = r;
            r.vv.bump(self.device);
            r.hlc = self.tick();
            pend.ops.push(Op::Put { folder: fid, path: path.clone(), entry: entry.clone(), version: r.vv.clone(), hlc: r.hlc });
            r.entry = Some(entry);
            set_local(&mut r, Some(d));
            r.need_download = false;
            r.force_put = false;
            pend.rows.push(r);
        }

        // local deletions
        let mut deletes: Vec<FileRow> = Vec::new();
        for r in rows.values() {
            if !r.local_present || r.entry.is_none() || r.skip || disk.entries.contains_key(&r.path) || frozen.contains_key(&r.path) {
                continue;
            }
            if r.need_download && !upload_only {
                // changed elsewhere, deleted here
                let remote_dev = r.hlc.device;
                self.new_question(
                    Some(fid),
                    &r.path,
                    QuestionData::FileConflict {
                        local: info_from_disk(None, &self.device_name),
                        remote: info_from_entry(r.entry.as_ref(), &self.device_label(&remote_dev)),
                        remote_version: r.as_remote(remote_dev),
                    },
                )?;
                continue;
            }
            deletes.push(r.clone());
        }
        if deletes.is_empty() {
            return Ok(());
        }
        let total = rows.values().filter(|r| r.local_present && r.entry.as_ref().is_some_and(|e| e.kind == EntryKind::File)).count();
        let file_deletes = deletes.iter().filter(|r| r.entry.as_ref().is_some_and(|e| e.kind == EntryKind::File)).count();
        if self.opts.is_mass_delete(file_deletes, total) && !self.approved_local_deletes.contains(&fid) {
            if self.db.active_questions_of(&fid, "mass_delete")?.iter().all(|q| !matches!(q.data, QuestionData::MassDelete { origin: DeleteOrigin::Local, .. })) {
                let mut paths: Vec<String> = deletes.iter().map(|r| r.path.clone()).collect();
                paths.sort();
                self.new_question(
                    Some(fid),
                    "",
                    QuestionData::MassDelete { origin: DeleteOrigin::Local, device_name: self.device_name.clone(), paths, folder_total: total, held: vec![] },
                )?;
            }
            return Ok(());
        }
        // children before parents
        deletes.sort_by(|a, b| b.path.cmp(&a.path));
        for mut r in deletes {
            r.vv.bump(self.device);
            r.hlc = self.tick();
            pend.ops.push(Op::Delete { folder: fid, path: r.path.clone(), version: r.vv.clone(), hlc: r.hlc });
            r.entry = None;
            set_local(&mut r, None);
            r.need_download = false;
            pend.rows.push(r);
        }
        Ok(())
    }

    // ----- 4. commit ---------------------------------------------------------------------------

    /// Uploads the pack being filled and publishes one journal segment with everything prepared
    /// so far (new packs and operations); then records it in the index. Called at the end of the
    /// scan and from time to time during a long upload.
    fn publish(&mut self, up: &mut Uploader, pend: &mut Pending, rep: &mut SyncReport) -> Result<()> {
        up.flush()?;
        let ops = std::mem::take(&mut pend.ops);
        let rows = std::mem::take(&mut pend.rows);
        let close = std::mem::take(&mut pend.close);
        let taken = std::mem::replace(&mut pend.outbox_taken, 0);
        let packs = std::mem::take(&mut up.packs);
        if ops.is_empty() && packs.is_empty() {
            self.db.tx(|db| {
                for r in &rows {
                    db.put_file(r)?;
                }
                for mut q in close {
                    q.state = QuestionState::Closed;
                    db.put_question(&q)?;
                }
                drop_outbox(db, taken)
            })?;
            return Ok(());
        }
        let seq = self.db.meta_u64("own_seq")? + 1;
        let hlc = self.tick();
        let mut all: Vec<Op> = packs.iter().map(|(p, e)| Op::Pack { pack: *p, entries: e.clone(), hlc }).collect();
        let n_ops = ops.len();
        all.extend(ops);
        let seg = Segment { device: self.device, seq, ops: all };
        let seg_blob = seal_segment(&self.keys, &seg)?;
        let head_blob = seal_head(&self.keys, &self.head(seq))?;
        self.backend.apply(vec![
            Change::Put { path: segment_path(&self.device, seq), data: seg_blob },
            Change::Put { path: head_path(&self.device), data: head_blob },
        ])?;
        let clock_now = self.tick();
        self.db.tx(|db| {
            db.set_meta("own_seq", &seq.to_string())?;
            db.set_meta("clock_wall", &clock_now.wall_ms.to_string())?;
            db.set_meta("clock_counter", &clock_now.counter.to_string())?;
            for (p, entries) in &packs {
                for e in entries {
                    db.put_chunk(p, e)?;
                }
            }
            for r in &rows {
                db.put_file(r)?;
            }
            for mut q in close {
                q.state = QuestionState::Closed;
                db.put_question(&q)?;
            }
            drop_outbox(db, taken)
        })?;
        up.forget_published();
        rep.published_ops += n_ops;
        // our own head changed the marker; refresh it so the next poll does not re-read everything
        if let Ok(m) = self.backend.change_marker() {
            if self.last_marker.is_some() {
                self.last_marker = Some(m);
            }
        }
        Ok(())
    }

    // ----- 5. inbox ----------------------------------------------------------------------------

    fn process_inbox(&mut self, f: &FolderRow, rep: &mut SyncReport) -> Result<()> {
        let fid = f.def.id;
        let items = self.db.inbox(&fid)?;
        if items.is_empty() {
            return Ok(());
        }
        let active = f.state == FolderState::Active && f.settings.direction != Direction::UploadOnly;
        let local_root = f.local_path.clone().filter(|_| f.state == FolderState::Active);
        let frozen = self.frozen(&fid)?;
        let mut by_path: BTreeMap<String, Vec<RemoteVersion>> = BTreeMap::new();
        for (p, v) in items {
            by_path.entry(p).or_default().push(v);
        }
        let mut held_deletes: Vec<(String, RemoteVersion)> = Vec::new();
        for (path, mut versions) in by_path {
            versions.sort_by(|a, b| a.hlc.cmp(&b.hlc));
            for v in versions {
                let mut row = match self.db.file(&fid, &path)? {
                    Some(r) => r,
                    None => {
                        let mut r = FileRow::new(fid, path.clone(), v.hlc);
                        r.entry = v.entry.clone();
                        r.vv = v.vv.clone();
                        r.need_download = active && v.entry.is_some();
                        self.db.tx(|db| {
                            db.put_file(&r)?;
                            db.delete_inbox(&fid, &path, &v.device)
                        })?;
                        continue;
                    }
                };
                match v.vv.compare(&row.vv) {
                    Causality::Before | Causality::Equal => {
                        self.db.delete_inbox(&fid, &path, &v.device)?;
                    }
                    Causality::After => {
                        if let Some(q) = frozen.get(&path) {
                            let settled = match &q.data {
                                QuestionData::FileConflict { remote_version, .. } => {
                                    matches!(v.vv.compare(&remote_version.vv), Causality::After | Causality::Equal)
                                }
                                _ => false,
                            };
                            if settled && q.state == QuestionState::Open {
                                // somebody resolved the conflict on another computer
                                let note = format!("resolved on {}", self.device_label(&v.device));
                                self.close_question(q.clone(), Some(note))?;
                            } else {
                                self.update_conflict_remote(q, &v)?;
                                self.db.delete_inbox(&fid, &path, &v.device)?;
                                continue;
                            }
                        }
                        let deletes_local = active && v.entry.is_none() && row.local_present && row.entry.is_some();
                        if deletes_local && !self.approved_remote_deletes.contains(&fid) {
                            held_deletes.push((path.clone(), v));
                            continue;
                        }
                        let local_content = if row.local_present { row.entry.clone() } else { None };
                        row.need_download = active && !row.skip && !same_content(&local_content, &v.entry);
                        row.entry = v.entry.clone();
                        row.vv = v.vv.clone();
                        row.hlc = v.hlc;
                        self.db.tx(|db| {
                            db.put_file(&row)?;
                            db.delete_inbox(&fid, &path, &v.device)
                        })?;
                    }
                    Causality::Concurrent => {
                        if same_content(&row.entry, &v.entry) {
                            row.vv.merge(&v.vv);
                            self.db.tx(|db| {
                                db.put_file(&row)?;
                                db.delete_inbox(&fid, &path, &v.device)
                            })?;
                        } else if !active {
                            // no local copy here (folder not connected / backup only): keep the newest
                            // version visible, the computers that own the copies will settle it
                            if v.hlc > row.hlc && local_root.is_none() {
                                row.entry = v.entry.clone();
                                row.hlc = v.hlc;
                                self.db.put_file(&row)?;
                            }
                            if f.settings.direction == Direction::UploadOnly && f.state == FolderState::Active {
                                // backup mode: the local version wins
                                row.vv.merge(&v.vv);
                                row.force_put = true;
                                self.db.put_file(&row)?;
                                self.db.delete_inbox(&fid, &path, &v.device)?;
                            }
                        } else if let Some(q) = frozen.get(&path) {
                            self.update_conflict_remote(q, &v)?;
                            self.db.delete_inbox(&fid, &path, &v.device)?;
                        } else {
                            let root = local_root.clone().expect("active folder has a path");
                            let disk = stat(&os_path(&root, &path));
                            let local_info = if row.local_present && row.entry.is_some() {
                                info_from_disk(disk.as_ref(), &self.device_name)
                            } else {
                                info_from_entry(None, &self.device_name)
                            };
                            self.new_question(
                                Some(fid),
                                &path,
                                QuestionData::FileConflict {
                                    local: local_info,
                                    remote: info_from_entry(v.entry.as_ref(), &self.device_label(&v.device)),
                                    remote_version: v.clone(),
                                },
                            )?;
                            self.db.delete_inbox(&fid, &path, &v.device)?;
                        }
                    }
                }
            }
        }
        if held_deletes.is_empty() {
            return Ok(());
        }
        let rows = self.db.files(&fid)?;
        let total = rows.iter().filter(|r| r.local_present && r.entry.as_ref().is_some_and(|e| e.kind == EntryKind::File)).count();
        let file_count = held_deletes.iter().filter(|(p, _)| rows.iter().any(|r| &r.path == p && r.entry.as_ref().is_some_and(|e| e.kind == EntryKind::File))).count();
        if self.opts.is_mass_delete(file_count, total) {
            let device = held_deletes[0].1.device;
            let (paths, held): (Vec<String>, Vec<RemoteVersion>) = held_deletes.into_iter().unzip();
            self.db.tx(|db| {
                for (p, v) in paths.iter().zip(&held) {
                    db.delete_inbox(&fid, p, &v.device)?;
                }
                Ok(())
            })?;
            self.new_question(
                Some(fid),
                "",
                QuestionData::MassDelete { origin: DeleteOrigin::Remote, device_name: self.device_label(&device), paths, folder_total: total, held },
            )?;
        } else {
            // a few deletions: apply them right away
            self.approved_remote_deletes.insert(fid);
            let f2 = f.clone();
            self.process_inbox(&f2, rep)?;
            self.approved_remote_deletes.remove(&fid);
        }
        Ok(())
    }

    fn update_conflict_remote(&self, q: &QuestionRow, v: &RemoteVersion) -> Result<()> {
        if let QuestionData::FileConflict { local, remote_version, .. } = &q.data {
            if matches!(v.vv.compare(&remote_version.vv), Causality::After) {
                let mut q2 = q.clone();
                q2.data = QuestionData::FileConflict {
                    local: local.clone(),
                    remote: info_from_entry(v.entry.as_ref(), &self.device_label(&v.device)),
                    remote_version: v.clone(),
                };
                self.db.put_question(&q2)?;
            }
        }
        Ok(())
    }

    // ----- 6. materialize ----------------------------------------------------------------------

    fn materialize(&mut self, f: &FolderRow, rep: &mut SyncReport) -> Result<()> {
        let fid = f.def.id;
        let Some(root) = f.local_path.clone() else { return Ok(()) };
        if !root.is_dir() {
            return Ok(());
        }
        let frozen = self.frozen(&fid)?;
        let mut todo: Vec<FileRow> = self.db.files(&fid)?.into_iter().filter(|r| r.need_download && !r.skip && !frozen.contains_key(&r.path)).collect();
        // creations parents-first, deletions children-first
        let (mut creates, mut deletes): (Vec<FileRow>, Vec<FileRow>) = todo.drain(..).partition(|r| r.entry.is_some());
        creates.sort_by(|a, b| a.path.cmp(&b.path));
        deletes.sort_by(|a, b| b.path.cmp(&a.path));
        for mut r in deletes.into_iter().chain(creates) {
            let os = os_path(&root, &r.path);
            let disk = stat(&os);
            let unchanged = match (&disk, r.local_present) {
                (None, false) => true,
                (Some(d), true) => d.kind == DiskKind::Dir || (r.local_size == Some(d.size as i64) && r.local_mtime == Some(d.mtime_ms)),
                (Some(d), false) => d.kind == DiskKind::Dir && r.entry.as_ref().is_some_and(|e| e.kind == EntryKind::Dir),
                (None, true) => false,
            };
            if !unchanged {
                continue; // touched locally since the last scan; the next scan decides (or asks)
            }
            let res: Result<()> = (|| {
                match r.entry.clone() {
                    Some(e) if e.kind == EntryKind::Dir => {
                        fs::create_dir_all(&os)?;
                        set_local(&mut r, stat(&os).as_ref());
                    }
                    Some(e) => {
                        if cfg!(windows) {
                            if let Some(problem) = r.path.split('/').find_map(ufs_format::path::windows_name_problem) {
                                let suggested = ufs_format::path::windows_safe_name(ufs_format::path::file_name(&r.path));
                                if self.db.active_question_for(&fid, &r.path)?.is_none() {
                                    self.new_question(Some(fid), &r.path, QuestionData::BadName { problem: problem.into(), suggested })?;
                                }
                                return Ok(());
                            }
                        }
                        if disk.is_some() {
                            self.move_to_history(&fid, &r.path, &os, "replaced")?;
                        }
                        self.progress.current(&r.path);
                        let n = self.write_entry(&e, &os)?;
                        self.progress.file_done();
                        rep.downloaded_files += 1;
                        rep.downloaded_bytes += n;
                        set_local(&mut r, stat(&os).as_ref());
                    }
                    None => {
                        match &disk {
                            Some(d) if d.kind == DiskKind::Dir => {
                                // only empty directories are removed; anything left inside is synchronized again
                                let _ = fs::remove_dir(&os);
                            }
                            Some(_) => {
                                self.move_to_history(&fid, &r.path, &os, "deleted_elsewhere")?;
                                rep.deleted_local += 1;
                            }
                            None => {}
                        }
                        set_local(&mut r, stat(&os).as_ref());
                    }
                }
                r.need_download = false;
                self.db.put_file(&r)?;
                Ok(())
            })();
            if let Err(e) = res {
                rep.errors.push(format!("{}: {e}", os.display()));
            }
        }
        Ok(())
    }

    /// Writes a file version to `target` atomically (temporary file + rename). Returns its size.
    fn write_entry(&self, e: &FileEntry, target: &Path) -> Result<u64> {
        let parent = target.parent().ok_or_else(|| EngineError::Other("no parent".into()))?;
        fs::create_dir_all(parent)?;
        let tmp = parent.join(format!(".ufs-tmp-{:016x}", rand_u64()));
        let n = match assemble(&self.keys, self.backend.as_ref(), &self.db, &e.chunks, &e.hash, &tmp, &self.progress) {
            Ok(n) => n,
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }
        };
        let mtime = if e.mtime_ms >= 0 {
            std::time::UNIX_EPOCH + std::time::Duration::from_millis(e.mtime_ms as u64)
        } else {
            std::time::UNIX_EPOCH - std::time::Duration::from_millis(e.mtime_ms.unsigned_abs())
        };
        fs::File::options().write(true).open(&tmp)?.set_times(fs::FileTimes::new().set_modified(mtime))?;
        #[cfg(unix)]
        if e.executable {
            use std::os::unix::fs::PermissionsExt;
            let mut p = fs::metadata(&tmp)?.permissions();
            p.set_mode(p.mode() | 0o111);
            fs::set_permissions(&tmp, p)?;
        }
        if let Err(err) = fs::rename(&tmp, target) {
            let _ = fs::remove_file(&tmp);
            return Err(err.into());
        }
        if e.readonly {
            let mut p = fs::metadata(target)?.permissions();
            p.set_readonly(true);
            fs::set_permissions(target, p)?;
        }
        Ok(n)
    }

    /// Moves a local file into the UFS history (so nothing is ever lost).
    fn move_to_history(&self, f: &FolderId, rel: &str, os: &Path, reason: &str) -> Result<()> {
        let now = now_ms();
        let day = chrono::Local::now().format("%Y-%m-%d").to_string();
        let mut dest = self.vault_dir.join("versions").join(f.short()).join(day);
        for part in rel.split('/') {
            dest = dest.join(part);
        }
        let dest = dest.with_file_name(format!("{}~{now}", ufs_format::path::file_name(rel)));
        if let Some(p) = dest.parent() {
            fs::create_dir_all(p)?;
        }
        let size = fs::metadata(os).map(|m| m.len()).unwrap_or(0);
        if fs::rename(os, &dest).is_err() {
            // different volumes: copy, then delete (clearing read-only first)
            fs::copy(os, &dest)?;
            if let Ok(m) = fs::metadata(os) {
                let mut p = m.permissions();
                if p.readonly() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    p.set_readonly(false);
                    let _ = fs::set_permissions(os, p);
                }
            }
            fs::remove_file(os)?;
        }
        self.db.add_history(f, rel, &dest, reason, now, size)
    }

}

// =============================================================================================
// shared by the pass and the quick commands (each with its own index connection)
// =============================================================================================

fn read_outbox(db: &Db) -> Result<Vec<Op>> {
    Ok(match db.meta("outbox")? {
        Some(s) => serde_json::from_str(&s).map_err(|e| EngineError::Damaged(format!("outbox: {e}")))?,
        None => vec![],
    })
}

/// Adds an operation to publish with the next segment (call inside a transaction).
fn push_outbox(db: &Db, op: Op) -> Result<()> {
    let mut v = read_outbox(db)?;
    v.push(op);
    db.set_meta("outbox", &serde_json::to_string(&v).expect("ops serialize"))
}

/// Removes the first `n` operations (published); ones added meanwhile stay.
fn drop_outbox(db: &Db, n: usize) -> Result<()> {
    if n == 0 {
        return Ok(());
    }
    let mut v = read_outbox(db)?;
    v.drain(..n.min(v.len()));
    db.set_meta("outbox", &serde_json::to_string(&v).expect("ops serialize"))
}

fn new_question(db: &Db, folder: Option<FolderId>, path: &str, data: QuestionData) -> Result<QuestionRow> {
    let q = QuestionRow {
        id: QuestionId::random(),
        folder,
        path: path.into(),
        data,
        created_ms: now_ms(),
        state: QuestionState::Open,
        answer: None,
        note: None,
    };
    db.put_question(&q)?;
    log::info!("question {} ({}) for {path}", q.id.short(), q.data.kind());
    Ok(q)
}

fn render_question(db: &Db, q: &QuestionRow, lang: crate::Lang) -> Result<Question> {
    let folder_name = match q.folder {
        Some(f) => db.folder(&f)?.map(|f| f.def.name).unwrap_or_default(),
        None => String::new(),
    };
    Ok(render(q, &folder_name, lang))
}

fn folder_row(db: &Db, f: &FolderId) -> Result<FolderRow> {
    db.folder(f)?.ok_or_else(|| EngineError::NotFound(format!("folder {f}")))
}

/// Progress of one file of the scan: reported as done when dropped (whichever way it ended).
struct FileProgress {
    progress: Arc<ProgressCell>,
    size: u64,
    /// The uploader reads it and counts its bytes itself.
    read_by_uploader: bool,
}

impl FileProgress {
    fn new(progress: Arc<ProgressCell>, path: &str, size: u64) -> Self {
        progress.current(path);
        FileProgress { progress, size, read_by_uploader: false }
    }
}

impl Drop for FileProgress {
    fn drop(&mut self) {
        if !self.read_by_uploader {
            self.progress.processed(self.size);
        }
        self.progress.file_done();
    }
}

fn connect_folder(db: &Db, keys: &Keys, fid: FolderId, local_path: &Path, settings: FolderSettings) -> Result<ConnectOutcome> {
    let folder = folder_row(db, &fid)?;
    if folder.state == FolderState::Active {
        return Err(EngineError::Other("the folder is already connected".into()));
    }
    fs::create_dir_all(local_path)?;
    let rules = Rules::build(local_path, &settings);
    let disk = scan(local_path, &rules);
    let rows = db.files(&fid)?;
    let remote: HashMap<&str, &FileEntry> =
        rows.iter().filter_map(|r| r.entry.as_ref().map(|e| (r.path.as_str(), e))).filter(|(_, e)| e.kind == EntryKind::File).collect();
    let local_files: Vec<(&String, &DiskEntry)> = disk.entries.iter().filter(|(_, d)| d.kind == DiskKind::File).collect();
    if local_files.is_empty() || remote.is_empty() {
        db.set_folder_local(&fid, Some(local_path), FolderState::Active, &settings)?;
        db.mark_missing_for_download(&fid)?;
        return Ok(ConnectOutcome::Connected);
    }
    let mut s = CompareStats {
        local_files: local_files.len(),
        local_bytes: local_files.iter().map(|(_, d)| d.size).sum(),
        remote_files: remote.len(),
        remote_bytes: remote.values().map(|e| e.size).sum(),
        ..Default::default()
    };
    for (p, d) in &local_files {
        match remote.get(p.as_str()) {
            Some(e) => {
                let same = e.size == d.size && hash_file(keys, &os_path(local_path, p))? == e.hash;
                if same {
                    s.same += 1;
                } else {
                    s.different += 1;
                    if s.different_paths.len() < LIST_CAP {
                        s.different_paths.push((*p).clone());
                    }
                }
            }
            None => {
                s.only_local += 1;
                if s.only_local_paths.len() < LIST_CAP {
                    s.only_local_paths.push((*p).clone());
                }
            }
        }
    }
    for p in remote.keys() {
        if !disk.entries.contains_key(*p) {
            s.only_remote += 1;
            if s.only_remote_paths.len() < LIST_CAP {
                s.only_remote_paths.push(p.to_string());
            }
        }
    }
    db.set_folder_local(&fid, Some(local_path), FolderState::AwaitingFirstConnect, &settings)?;
    let q = new_question(db, Some(fid), "", QuestionData::FirstConnect { local_path: local_path.display().to_string(), stats: s })?;
    Ok(ConnectOutcome::NeedsAnswer { question: q.id })
}

/// Records one remote operation in the index (inside the ingest transaction).
fn apply_remote_op(db: &Db, dev: DeviceId, op: Op) -> Result<()> {
    match op {
        Op::Pack { pack, entries, .. } => {
            for e in &entries {
                db.put_chunk(&pack, e)?;
            }
        }
        Op::FolderPut { def, .. } => db.put_folder_def(&def)?,
        Op::FolderRemove { folder, .. } => db.set_folder_removed(&folder)?,
        Op::Put { folder, path, entry, version, hlc } => {
            db.put_inbox(&folder, &path, &RemoteVersion { device: dev, entry: Some(entry), vv: version, hlc })?;
        }
        Op::Delete { folder, path, version, hlc } => {
            db.put_inbox(&folder, &path, &RemoteVersion { device: dev, entry: None, vv: version, hlc })?;
        }
        Op::Resolve { .. } => {}
    }
    Ok(())
}

fn file_entry(d: &DiskEntry, hash: String, chunks: Vec<ufs_format::journal::ChunkRef>) -> FileEntry {
    FileEntry { kind: EntryKind::File, size: d.size, mtime_ms: d.mtime_ms, hash, chunks, readonly: d.readonly, executable: d.executable }
}

fn dir_entry(d: &DiskEntry) -> FileEntry {
    FileEntry { kind: EntryKind::Dir, size: 0, mtime_ms: d.mtime_ms, hash: String::new(), chunks: vec![], readonly: false, executable: false }
}

fn rand_u64() -> u64 {
    u64::from_le_bytes(ufs_crypto::random_bytes::<8>())
}

#[allow(dead_code)]
fn _assert_send() {
    fn is_send<T: Send + Sync>() {}
    is_send::<Engine>();
    let _ = VersionVector::new();
}

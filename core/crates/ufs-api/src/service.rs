//! The service: vault registry, command dispatcher, events.

use crate::protocol::{ApiError, ApiResult, Event, Request, Response, codes};
use crate::secrets::{FileSecretStore, SecretStore, default_store};
use crate::storage::StorageSpec;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, Weak};
use std::thread::JoinHandle;
use ufs_backends::oauth::TokenSink;
use ufs_crypto::{KdfParams, Key};
use ufs_engine::model::now_ms;
use ufs_engine::{ConnectOutcome, CreateOptions, Engine, EngineOptions, FolderSettings, Lang, QuestionState, Secret, SyncReport};
use ufs_format::journal::KnownFolder;
use ufs_format::{FolderId, QuestionId, VaultId};

pub type EventSink = Arc<dyn Fn(&Event) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretStoreKind {
    /// OS keychain where available (Windows, macOS), otherwise a private file.
    #[default]
    Os,
    /// `secrets.json` in the data folder (portable installs, tests).
    File,
}

/// How the library is started (`ufs_init` argument, `ufsd` options).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ServiceConfig {
    /// Data folder (local indexes, history, caches). Default: `%LOCALAPPDATA%\UFS`, `~/.local/share/UFS`.
    pub data_dir: Option<PathBuf>,
    pub secret_store: SecretStoreKind,
    /// Keychain service name; change it to run several independent instances (tests).
    pub keychain_service: Option<String>,
    /// Name of this computer for new vaults (default: the computer name). Saved in settings.
    pub device_name: Option<String>,
    pub lang: Option<Lang>,
    /// Start background synchronization right away.
    pub start_sync: bool,
}

/// Settings of this computer (saved in `service.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub lang: Lang,
    pub device_name: String,
    /// Poll interval right after changes (seconds).
    pub poll_fast_s: u64,
    pub poll_normal_s: u64,
    /// Poll interval after a long quiet period.
    pub poll_slow_s: u64,
    /// How long after a change the fast interval is used.
    pub fast_window_s: u64,
    /// Quiet time after which the slow interval is used.
    pub slow_after_s: u64,
    /// Full local rescan even without change notifications (safety net).
    pub rescan_s: u64,
    /// Wait this long after the last local change before uploading.
    pub debounce_ms: u64,
    /// Background synchronization paused by the user.
    pub paused: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            lang: Lang::Ru,
            device_name: default_device_name(),
            poll_fast_s: 10,
            poll_normal_s: 30,
            poll_slow_s: 300,
            fast_window_s: 300,
            slow_after_s: 3600,
            rescan_s: 600,
            debounce_ms: 2000,
            paused: false,
        }
    }
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "computer".into())
}

/// A vault known to this computer (no secrets here).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultRecord {
    pub vault: VaultId,
    pub name: String,
    pub device_name: String,
    pub kind: String,
    /// Storage description without secrets.
    pub storage: StorageSpec,
    pub added_ms: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    settings: Settings,
    vaults: Vec<VaultRecord>,
}

/// Runtime state of one vault used by the scheduler and for status.
pub(crate) struct Runtime {
    pub last_sync_ms: u64,
    pub last_change_ms: u64,
    pub next_poll_ms: u64,
    /// Time of the last local file event not yet synchronized.
    pub dirty_since: Arc<Mutex<Option<u64>>>,
    pub watchers: Vec<notify::RecommendedWatcher>,
    pub syncing: bool,
    pub failures: u32,
    pub last_report: Option<SyncReport>,
    pub last_error: Option<ApiError>,
    pub folders: usize,
    pub open_questions: usize,
    /// When old versions were last removed from the history (once a day).
    pub last_prune_ms: u64,
}

impl Runtime {
    fn new() -> Self {
        let now = now_ms();
        Runtime {
            last_sync_ms: 0,
            last_change_ms: now,
            next_poll_ms: now,
            dirty_since: Arc::new(Mutex::new(Some(now))),
            watchers: vec![],
            syncing: false,
            failures: 0,
            last_report: None,
            last_error: None,
            folders: 0,
            open_questions: 0,
            last_prune_ms: 0,
        }
    }
}

pub(crate) struct Slot {
    pub rec: VaultRecord,
    pub engine: Option<Arc<Engine>>,
    /// Keeps other UFS processes away from this vault's local index.
    _lock: Option<File>,
    /// Why the vault is not open (no saved key, storage unreachable…).
    pub open_error: Option<ApiError>,
    pub rt: Runtime,
}

pub(crate) struct State {
    pub settings: Settings,
    pub slots: BTreeMap<VaultId, Slot>,
}

pub(crate) struct Shared {
    pub data_dir: PathBuf,
    pub secrets: Box<dyn SecretStore>,
    pub events: Mutex<Option<EventSink>>,
    pub state: Mutex<State>,
    pub wake: Condvar,
    pub stop: AtomicBool,
    pub scheduler: Mutex<Option<JoinHandle<()>>>,
}

impl Shared {
    pub fn emit(&self, event: &str, vault: Option<VaultId>, data: Value) {
        let sink = self.events.lock().unwrap().clone();
        if let Some(s) = sink {
            s(&Event { event: event.into(), vault, data });
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn save(&self, st: &State) -> ApiResult<()> {
        let saved = Saved { settings: st.settings.clone(), vaults: st.slots.values().map(|s| s.rec.clone()).collect() };
        let path = self.data_dir.join("service.json");
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&saved)?)?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn engine_opts(st: &State) -> EngineOptions {
        EngineOptions { lang: st.settings.lang, ..Default::default() }
    }

    /// Refreshes the cached counters shown in `vault.list` (cheap engine calls).
    pub fn refresh_counts(&self, vault: VaultId, engine: &Engine) {
        let folders = engine.folders().map(|f| f.len()).unwrap_or(0);
        let open = engine.questions().map(|q| q.iter().filter(|q| q.state == QuestionState::Open).count()).unwrap_or(0);
        let mut st = self.lock();
        if let Some(s) = st.slots.get_mut(&vault) {
            let changed = s.rt.open_questions != open;
            s.rt.folders = folders;
            s.rt.open_questions = open;
            drop(st);
            if changed {
                self.emit("questions.changed", Some(vault), json!({ "open": open }));
            }
        }
    }
}

fn secret_key(vault: VaultId, what: &str) -> String {
    format!("vault/{}/{what}", vault.to_hex())
}

fn args<T: DeserializeOwned>(v: &Value) -> ApiResult<T> {
    let v = if v.is_null() { json!({}) } else { v.clone() };
    serde_json::from_value(v).map_err(|e| ApiError::bad_request(format!("invalid arguments: {e}")))
}

fn to_value<T: Serialize>(v: T) -> ApiResult<Value> {
    serde_json::to_value(v).map_err(|e| ApiError::new(codes::INTERNAL, e.to_string()))
}

fn lock_vault(data_dir: &Path, vault: VaultId) -> ApiResult<File> {
    let dir = data_dir.join("vaults").join(vault.to_hex());
    std::fs::create_dir_all(&dir)?;
    let f = File::options().create(true).truncate(false).write(true).open(dir.join("service.lock"))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err(ApiError::new(codes::IN_USE, "this vault is already open in another UFS program on this computer"))
        }
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

/// Saves refreshed OAuth tokens of a vault's storage.
fn token_sink(shared: Weak<Shared>, spec: StorageSpec, vault: Arc<OnceLock<VaultId>>) -> TokenSink {
    Arc::new(move |access: &str, refresh: &str| {
        let (Some(sh), Some(v)) = (shared.upgrade(), vault.get()) else { return };
        let mut s = spec.clone();
        s.set_tokens(access, refresh);
        match serde_json::to_string(&s) {
            Ok(j) => {
                if let Err(e) = sh.secrets.set(&secret_key(*v, "storage"), &j) {
                    log::warn!("cannot save refreshed token: {e}");
                }
            }
            Err(e) => log::warn!("cannot save refreshed token: {e}"),
        }
    })
}

/// The UFS service. Cheap to clone (shared state).
#[derive(Clone)]
pub struct Service {
    pub(crate) shared: Arc<Shared>,
}

// ------------------------------------------------------------------------------------------------
// Arguments of commands
// ------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct VaultArg {
    vault: VaultId,
}

#[derive(Deserialize)]
struct StorageArg {
    storage: StorageSpec,
}

#[derive(Deserialize)]
struct CreateArgs {
    storage: StorageSpec,
    name: String,
    password: String,
    #[serde(default)]
    device_name: Option<String>,
    /// Weak, fast key derivation — only for automated tests.
    #[serde(default)]
    insecure_fast_kdf: bool,
}

#[derive(Deserialize)]
struct SecretArgs {
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    recovery_phrase: Option<String>,
}

impl SecretArgs {
    fn secret(self) -> ApiResult<Secret> {
        match (self.password, self.recovery_phrase) {
            (Some(p), None) => Ok(Secret::Password(p)),
            (None, Some(r)) => Ok(Secret::RecoveryPhrase(r)),
            _ => Err(ApiError::bad_request("give either `password` or `recovery_phrase`")),
        }
    }
}

#[derive(Deserialize)]
struct OpenArgs {
    storage: StorageSpec,
    #[serde(flatten)]
    secret: SecretArgs,
    #[serde(default)]
    device_name: Option<String>,
}

#[derive(Deserialize)]
struct OAuthStartArgs {
    provider: String,
}

#[derive(Deserialize)]
struct OAuthPollArgs {
    provider: String,
    device_code: String,
}

#[derive(Deserialize)]
struct SetStorageArgs {
    vault: VaultId,
    storage: StorageSpec,
}

#[derive(Deserialize)]
struct UnlockArgs {
    vault: VaultId,
    #[serde(flatten)]
    secret: SecretArgs,
}

#[derive(Deserialize)]
struct PasswordArgs {
    vault: VaultId,
    new_password: String,
    #[serde(default)]
    insecure_fast_kdf: bool,
}

#[derive(Deserialize)]
struct FolderAddArgs {
    vault: VaultId,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    known: Option<KnownFolder>,
    #[serde(default)]
    local_path: Option<PathBuf>,
    #[serde(default)]
    settings: FolderSettings,
}

#[derive(Deserialize)]
struct FolderConnectArgs {
    vault: VaultId,
    folder: FolderId,
    #[serde(default)]
    local_path: Option<PathBuf>,
    #[serde(default)]
    settings: FolderSettings,
}

#[derive(Deserialize)]
struct FolderArg {
    vault: VaultId,
    folder: FolderId,
}

#[derive(Deserialize)]
struct FolderSettingsArgs {
    vault: VaultId,
    folder: FolderId,
    settings: FolderSettings,
}

#[derive(Deserialize)]
struct FolderPauseArgs {
    vault: VaultId,
    folder: FolderId,
    paused: bool,
}

#[derive(Deserialize)]
struct OptVaultArg {
    #[serde(default)]
    vault: Option<VaultId>,
}

#[derive(Deserialize)]
struct QuestionArg {
    vault: VaultId,
    question: QuestionId,
}

#[derive(Deserialize)]
struct AnswerArgs {
    vault: VaultId,
    question: QuestionId,
    choice: String,
    #[serde(default)]
    apply_to_similar: bool,
}

#[derive(Deserialize)]
struct HistoryArgs {
    vault: VaultId,
    #[serde(default)]
    folder: Option<FolderId>,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize)]
struct RestoreArgs {
    vault: VaultId,
    id: i64,
}

const KNOWN: [KnownFolder; 6] =
    [KnownFolder::Desktop, KnownFolder::Documents, KnownFolder::Downloads, KnownFolder::Pictures, KnownFolder::Music, KnownFolder::Videos];

fn known_name(k: KnownFolder, lang: Lang) -> &'static str {
    match (k, lang) {
        (KnownFolder::Desktop, Lang::Ru) => "Рабочий стол",
        (KnownFolder::Documents, Lang::Ru) => "Документы",
        (KnownFolder::Downloads, Lang::Ru) => "Загрузки",
        (KnownFolder::Pictures, Lang::Ru) => "Изображения",
        (KnownFolder::Music, Lang::Ru) => "Музыка",
        (KnownFolder::Videos, Lang::Ru) => "Видео",
        (KnownFolder::Desktop, Lang::En) => "Desktop",
        (KnownFolder::Documents, Lang::En) => "Documents",
        (KnownFolder::Downloads, Lang::En) => "Downloads",
        (KnownFolder::Pictures, Lang::En) => "Pictures",
        (KnownFolder::Music, Lang::En) => "Music",
        (KnownFolder::Videos, Lang::En) => "Videos",
    }
}

impl Service {
    /// Starts the service: loads the saved vaults and opens those whose keys are in the keychain.
    pub fn start(cfg: ServiceConfig) -> ApiResult<Service> {
        let data_dir = match &cfg.data_dir {
            Some(d) => d.clone(),
            None => dirs::data_local_dir().ok_or_else(|| ApiError::new(codes::IO, "cannot find the user data folder"))?.join("UFS"),
        };
        std::fs::create_dir_all(&data_dir)?;
        let keychain = cfg.keychain_service.clone().unwrap_or_else(|| "UFS".into());
        let secrets: Box<dyn SecretStore> = match cfg.secret_store {
            SecretStoreKind::Os => default_store(&data_dir, &keychain),
            SecretStoreKind::File => Box::new(FileSecretStore::new(data_dir.join("secrets.json"))),
        };
        let saved: Saved = match std::fs::read(data_dir.join("service.json")) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| ApiError::new(codes::DAMAGED, format!("service.json: {e}")))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::default(),
            Err(e) => return Err(e.into()),
        };
        let mut settings = saved.settings;
        if let Some(n) = cfg.device_name.filter(|n| !n.trim().is_empty()) {
            settings.device_name = n;
        }
        if let Some(l) = cfg.lang {
            settings.lang = l;
        }
        let shared = Arc::new(Shared {
            data_dir,
            secrets,
            events: Mutex::new(None),
            state: Mutex::new(State { settings, slots: BTreeMap::new() }),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            scheduler: Mutex::new(None),
        });
        let svc = Service { shared };
        for rec in saved.vaults {
            let vault = rec.vault;
            let slot = Slot { rec, engine: None, _lock: None, open_error: None, rt: Runtime::new() };
            svc.shared.lock().slots.insert(vault, slot);
            if let Err(e) = svc.reopen(vault) {
                log::warn!("vault {vault:?} not opened: {e}");
            }
        }
        if cfg.start_sync {
            svc.start_sync();
        }
        Ok(svc)
    }

    /// Where events go. Called from background threads.
    pub fn set_event_sink(&self, sink: Option<EventSink>) {
        *self.shared.events.lock().unwrap() = sink;
    }

    pub fn data_dir(&self) -> PathBuf {
        self.shared.data_dir.clone()
    }

    /// Stops background work and closes all vaults.
    pub fn shutdown(&self) {
        self.stop_sync();
        let mut st = self.shared.lock();
        for s in st.slots.values_mut() {
            s.rt.watchers.clear();
            s.engine = None;
            s._lock = None;
        }
    }

    /// Handles one request given as JSON text; always returns a JSON response.
    pub fn call_json(&self, request: &str) -> String {
        let resp = match serde_json::from_str::<Request>(request) {
            Ok(r) => self.call(r),
            Err(e) => Response::err(Value::Null, ApiError::bad_request(format!("request is not valid JSON: {e}"))),
        };
        serde_json::to_string(&resp).unwrap_or_else(|e| format!(r#"{{"id":null,"ok":false,"error":{{"code":"internal","message":"{e}"}}}}"#))
    }

    pub fn call(&self, r: Request) -> Response {
        let id = r.id.clone();
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.dispatch(&r.cmd, &r.args))) {
            Ok(Ok(v)) => Response::ok(id, v),
            Ok(Err(e)) => Response::err(id, e),
            Err(_) => Response::err(id, ApiError::new(codes::INTERNAL, format!("internal error while running {}", r.cmd))),
        }
    }

    fn dispatch(&self, cmd: &str, a: &Value) -> ApiResult<Value> {
        match cmd {
            "version" => Ok(json!({
                "version": crate::VERSION,
                "protocol": crate::PROTOCOL_VERSION,
                "format": ufs_format::FORMAT_VERSION,
            })),
            "service.info" => Ok(json!({
                "data_dir": self.shared.data_dir,
                "secret_store": self.shared.secrets.describe(),
                "sync_running": self.sync_running(),
            })),
            "settings.get" => to_value(self.shared.lock().settings.clone()),
            "settings.set" => {
                let mut cur = to_value(self.shared.lock().settings.clone())?;
                let patch = a.as_object().ok_or_else(|| ApiError::bad_request("settings.set expects an object"))?;
                for (k, v) in patch {
                    if cur.get(k).is_none() {
                        return Err(ApiError::bad_request(format!("unknown setting {k}")));
                    }
                    cur[k] = v.clone();
                }
                let new: Settings = args(&cur)?;
                let mut st = self.shared.lock();
                st.settings = new.clone();
                self.shared.save(&st)?;
                drop(st);
                self.shared.wake.notify_all();
                to_value(new)
            }
            "known_folders.list" => {
                let lang = self.shared.lock().settings.lang;
                Ok(Value::Array(
                    KNOWN
                        .iter()
                        .map(|k| json!({ "known": k, "name": known_name(*k, lang), "path": ufs_engine::known_folder_path(*k) }))
                        .collect(),
                ))
            }
            "storage.test" => {
                let s: StorageArg = args(a)?;
                let b = s.storage.open(&self.shared.data_dir.join("cache"), None)?;
                let has_vault = b.get(ufs_format::header::HEADER_FILE)?.is_some();
                let cap = b.capacity().ok();
                Ok(json!({
                    "kind": b.kind(),
                    "location": b.describe(),
                    "has_vault": has_vault,
                    "capacity": cap.map(capacity_json),
                }))
            }
            "oauth.start" => {
                let o: OAuthStartArgs = args(a)?;
                match o.provider.as_str() {
                    "yandex" => {
                        let device_id = format!("ufs-{}", hex::encode(ufs_crypto::random_bytes::<8>()));
                        let name = self.shared.lock().settings.device_name.clone();
                        let c = ufs_backends::oauth::yandex_device_start(&device_id, &name)?;
                        Ok(json!({
                            "provider": "yandex",
                            "device_code": c.device_code,
                            "user_code": c.user_code,
                            "verification_url": c.verification_url,
                            "interval": c.interval,
                            "expires_in": c.expires_in,
                        }))
                    }
                    p => Err(ApiError::bad_request(format!("signing in through the browser is not available for {p:?}"))),
                }
            }
            "oauth.poll" => {
                let o: OAuthPollArgs = args(a)?;
                if o.provider != "yandex" {
                    return Err(ApiError::bad_request(format!("signing in through the browser is not available for {:?}", o.provider)));
                }
                use ufs_backends::oauth::{DevicePoll, YANDEX_CLIENT_ID, YANDEX_CLIENT_SECRET, yandex_device_poll};
                Ok(match yandex_device_poll(&o.device_code)? {
                    DevicePoll::Pending => json!({ "status": "pending" }),
                    DevicePoll::Done { access_token, refresh_token } => json!({
                        "status": "done",
                        "storage": {
                            "type": "yandex",
                            "access_token": access_token,
                            "refresh_token": refresh_token,
                            "client_id": YANDEX_CLIENT_ID,
                            "client_secret": YANDEX_CLIENT_SECRET,
                        },
                    }),
                })
            }
            "vault.create" => self.vault_create(args(a)?),
            "vault.open" => self.vault_open(args(a)?),
            "vault.unlock" => {
                let u: UnlockArgs = args(a)?;
                self.unlock(u.vault, u.secret.secret()?)?;
                Ok(json!({ "vault": u.vault }))
            }
            "vault.set_storage" => {
                let a: SetStorageArgs = args(a)?;
                self.set_storage(a.vault, a.storage)?;
                Ok(json!({ "vault": a.vault }))
            }
            "vault.list" => Ok(Value::Array(self.shared.lock().slots.values().map(slot_json).collect())),
            "vault.get" => {
                let v: VaultArg = args(a)?;
                let st = self.shared.lock();
                st.slots.get(&v.vault).map(slot_json).ok_or_else(|| ApiError::not_found("no such vault on this computer"))
            }
            "vault.forget" => {
                let v: VaultArg = args(a)?;
                let mut st = self.shared.lock();
                if st.slots.remove(&v.vault).is_none() {
                    return Err(ApiError::not_found("no such vault on this computer"));
                }
                self.shared.save(&st)?;
                drop(st);
                let _ = self.shared.secrets.delete(&secret_key(v.vault, "master"));
                let _ = self.shared.secrets.delete(&secret_key(v.vault, "storage"));
                self.shared.emit("vault.removed", Some(v.vault), json!({}));
                Ok(json!({}))
            }
            "vault.change_password" => {
                let p: PasswordArgs = args(a)?;
                let kdf = if p.insecure_fast_kdf { KdfParams::TEST } else { KdfParams::DEFAULT };
                self.engine(p.vault)?.change_password(&p.new_password, kdf)?;
                Ok(json!({}))
            }
            "vault.renew_recovery" => {
                let v: VaultArg = args(a)?;
                let phrase = self.engine(v.vault)?.renew_recovery_phrase()?;
                Ok(json!({ "recovery_phrase": phrase }))
            }
            "vault.devices" => {
                let v: VaultArg = args(a)?;
                let e = self.engine(v.vault)?;
                let me = e.device_id();
                let mut list = vec![json!({ "device": me, "name": e.device_name(), "last_seen_ms": now_ms(), "this_computer": true })];
                list.extend(
                    e.devices()?
                        .into_iter()
                        .map(|(id, name, seen)| json!({ "device": id, "name": name, "last_seen_ms": seen, "this_computer": false })),
                );
                Ok(Value::Array(list))
            }
            "vault.capacity" => {
                let v: VaultArg = args(a)?;
                let spec = self.storage_spec(v.vault)?;
                let b = spec.open(&self.shared.data_dir.join("cache"), None)?;
                Ok(capacity_json(b.capacity()?))
            }
            "folder.list" => {
                let v: VaultArg = args(a)?;
                to_value(self.engine(v.vault)?.folders()?)
            }
            "folder.add" => {
                let f: FolderAddArgs = args(a)?;
                let lang = self.shared.lock().settings.lang;
                let path = match (&f.local_path, f.known) {
                    (Some(p), _) => p.clone(),
                    (None, Some(k)) => ufs_engine::known_folder_path(k)
                        .ok_or_else(|| ApiError::not_found("this computer has no such standard folder; give local_path"))?,
                    (None, None) => return Err(ApiError::bad_request("give `known` or `local_path`")),
                };
                let name = f
                    .name
                    .clone()
                    .or_else(|| f.known.map(|k| known_name(k, lang).to_string()))
                    .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "Folder".into());
                let e = self.engine(f.vault)?;
                let id = e.add_folder(&name, f.known, &path, f.settings)?;
                self.folders_changed(f.vault, &e);
                Ok(json!({ "folder": id, "name": name, "local_path": path }))
            }
            "folder.connect" => {
                let f: FolderConnectArgs = args(a)?;
                let e = self.engine(f.vault)?;
                let path = match f.local_path {
                    Some(p) => p,
                    None => {
                        let info = e.folders()?.into_iter().find(|x| x.id == f.folder).ok_or_else(|| ApiError::not_found("no such folder"))?;
                        info.known
                            .and_then(ufs_engine::known_folder_path)
                            .ok_or_else(|| ApiError::bad_request("give local_path: this folder is not a standard folder"))?
                    }
                };
                let out = e.connect_folder(f.folder, &path, f.settings)?;
                self.folders_changed(f.vault, &e);
                let mut v = to_value(&out)?;
                v["local_path"] = to_value(&path)?;
                if let ConnectOutcome::NeedsAnswer { question } = out {
                    v["question_details"] = to_value(e.question(question)?)?;
                }
                Ok(v)
            }
            "folder.disconnect" => {
                let f: FolderArg = args(a)?;
                let e = self.engine(f.vault)?;
                e.disconnect_folder(f.folder)?;
                self.folders_changed(f.vault, &e);
                Ok(json!({}))
            }
            "folder.settings" => {
                let f: FolderSettingsArgs = args(a)?;
                let e = self.engine(f.vault)?;
                e.set_folder_settings(f.folder, f.settings)?;
                self.folders_changed(f.vault, &e);
                Ok(json!({}))
            }
            "folder.pause" => {
                let f: FolderPauseArgs = args(a)?;
                let e = self.engine(f.vault)?;
                e.pause_folder(f.folder, f.paused)?;
                self.folders_changed(f.vault, &e);
                Ok(json!({}))
            }
            "sync.now" => {
                let v: OptVaultArg = args(a)?;
                let vaults: Vec<VaultId> = match v.vault {
                    Some(v) => vec![v],
                    None => self.shared.lock().slots.iter().filter(|(_, s)| s.engine.is_some()).map(|(k, _)| *k).collect(),
                };
                let mut out = serde_json::Map::new();
                for vault in vaults {
                    let r = crate::scheduler::run_sync(&self.shared, vault, true);
                    out.insert(vault.to_hex(), match r {
                        Ok(rep) => json!({ "ok": true, "report": rep }),
                        Err(e) => json!({ "ok": false, "error": e }),
                    });
                }
                Ok(Value::Object(out))
            }
            "sync.start" => {
                self.start_sync();
                Ok(json!({ "running": true }))
            }
            "sync.stop" => {
                self.stop_sync();
                Ok(json!({ "running": false }))
            }
            "sync.status" => {
                let st = self.shared.lock();
                Ok(json!({
                    "running": self.sync_running(),
                    "paused": st.settings.paused,
                    "vaults": st.slots.values().map(slot_json).collect::<Vec<_>>(),
                }))
            }
            "questions.list" => {
                let v: OptVaultArg = args(a)?;
                let vaults: Vec<(VaultId, Arc<Engine>)> = {
                    let st = self.shared.lock();
                    st.slots.iter().filter(|(k, _)| v.vault.is_none_or(|x| x == **k)).filter_map(|(k, s)| s.engine.clone().map(|e| (*k, e))).collect()
                };
                if let Some(x) = v.vault {
                    if vaults.is_empty() {
                        self.engine(x)?;
                    }
                }
                let mut out = Vec::new();
                for (vault, e) in vaults {
                    for q in e.questions()? {
                        let mut j = to_value(q)?;
                        j["vault"] = to_value(vault)?;
                        out.push(j);
                    }
                }
                Ok(Value::Array(out))
            }
            "questions.get" => {
                let q: QuestionArg = args(a)?;
                let mut j = to_value(self.engine(q.vault)?.question(q.question)?)?;
                j["vault"] = to_value(q.vault)?;
                Ok(j)
            }
            "questions.answer" => {
                let q: AnswerArgs = args(a)?;
                let e = self.engine(q.vault)?;
                let rep = e.answer(q.question, &q.choice, q.apply_to_similar)?;
                self.shared.refresh_counts(q.vault, &e);
                if rep.deferred {
                    // a pass was running: run another one right after it to carry the answer out
                    if let Some(s) = self.shared.lock().slots.get(&q.vault) {
                        *s.rt.dirty_since.lock().unwrap() = Some(0);
                    }
                }
                self.shared.wake.notify_all();
                to_value(rep)
            }
            "history.list" => {
                let h: HistoryArgs = args(a)?;
                to_value(self.engine(h.vault)?.history(h.folder, h.path.as_deref())?)
            }
            "history.restore" => {
                let r: RestoreArgs = args(a)?;
                let p = self.engine(r.vault)?.restore_history(r.id)?;
                Ok(json!({ "path": p }))
            }
            "history.prune" => {
                let v: VaultArg = args(a)?;
                let n = self.engine(v.vault)?.prune_history()?;
                Ok(json!({ "removed": n }))
            }
            other => Err(ApiError::new(codes::UNKNOWN_COMMAND, format!("unknown command {other:?}"))),
        }
    }

    // --------------------------------------------------------------------------------------------

    pub(crate) fn engine(&self, vault: VaultId) -> ApiResult<Arc<Engine>> {
        let st = self.shared.lock();
        let s = st.slots.get(&vault).ok_or_else(|| ApiError::not_found("no such vault on this computer"))?;
        s.engine.clone().ok_or_else(|| {
            s.open_error.clone().unwrap_or_else(|| ApiError::new(codes::LOCKED, "the vault is locked: enter the password (vault.unlock)"))
        })
    }

    fn storage_spec(&self, vault: VaultId) -> ApiResult<StorageSpec> {
        let j = self
            .shared
            .secrets
            .get(&secret_key(vault, "storage"))?
            .ok_or_else(|| ApiError::new(codes::LOCKED, "storage access data is missing on this computer: open the vault again"))?;
        serde_json::from_str(&j).map_err(|e| ApiError::new(codes::DAMAGED, format!("saved storage description: {e}")))
    }

    fn folders_changed(&self, vault: VaultId, e: &Engine) {
        self.shared.refresh_counts(vault, e);
        crate::scheduler::rewatch(&self.shared, vault);
        if let Some(s) = self.shared.lock().slots.get(&vault) {
            *s.rt.dirty_since.lock().unwrap() = Some(0);
        }
        self.shared.wake.notify_all();
        self.shared.emit("folders.changed", Some(vault), json!({}));
    }

    /// Registers an opened engine: lock, secrets, record, events.
    fn attach(&self, engine: Engine, spec: StorageSpec, cell: Arc<OnceLock<VaultId>>) -> ApiResult<VaultId> {
        let vault = engine.vault_id();
        let lock = lock_vault(&self.shared.data_dir, vault)?;
        let _ = cell.set(vault);
        self.shared.secrets.set(&secret_key(vault, "storage"), &serde_json::to_string(&spec)?)?;
        self.shared.secrets.set(&secret_key(vault, "master"), &hex::encode(engine.master_key().as_bytes()))?;
        let rec = VaultRecord {
            vault,
            name: engine.vault_name(),
            device_name: engine.device_name(),
            kind: spec.kind().into(),
            storage: spec.redacted(),
            added_ms: now_ms(),
        };
        let engine = Arc::new(engine);
        // Progress of long passes: `sync.progress` events (a few per second at most).
        let weak = Arc::downgrade(&self.shared);
        engine.set_progress_hook(Some(Arc::new(move |p: &ufs_engine::SyncProgress| {
            if let Some(sh) = weak.upgrade() {
                sh.emit("sync.progress", Some(vault), serde_json::to_value(p).unwrap_or_default());
            }
        })));
        {
            let mut st = self.shared.lock();
            let rt = st.slots.remove(&vault).map(|s| s.rt).unwrap_or_else(Runtime::new);
            st.slots.insert(vault, Slot { rec, engine: Some(engine.clone()), _lock: Some(lock), open_error: None, rt });
            self.shared.save(&st)?;
        }
        self.shared.refresh_counts(vault, &engine);
        crate::scheduler::rewatch(&self.shared, vault);
        self.shared.wake.notify_all();
        self.shared.emit("vault.opened", Some(vault), json!({}));
        Ok(vault)
    }

    fn already_open(&self, vault: VaultId) -> bool {
        self.shared.lock().slots.get(&vault).is_some_and(|s| s.engine.is_some())
    }

    fn vault_create(&self, c: CreateArgs) -> ApiResult<Value> {
        let cell = Arc::new(OnceLock::new());
        let backend = c.storage.open(&self.shared.data_dir.join("cache"), Some(token_sink(Arc::downgrade(&self.shared), c.storage.clone(), cell.clone())))?;
        let (device_name, opts) = {
            let st = self.shared.lock();
            (c.device_name.clone().unwrap_or_else(|| st.settings.device_name.clone()), Shared::engine_opts(&st))
        };
        let o = CreateOptions {
            vault_name: c.name.clone(),
            password: c.password.clone(),
            device_name,
            kdf: if c.insecure_fast_kdf { KdfParams::TEST } else { KdfParams::DEFAULT },
        };
        let (engine, phrase) = Engine::create(backend, &self.shared.data_dir, o, opts)?;
        let vault = self.attach(engine, c.storage, cell)?;
        Ok(json!({ "vault": vault, "recovery_phrase": phrase }))
    }

    fn vault_open(&self, o: OpenArgs) -> ApiResult<Value> {
        let cell = Arc::new(OnceLock::new());
        let backend = o.storage.open(&self.shared.data_dir.join("cache"), Some(token_sink(Arc::downgrade(&self.shared), o.storage.clone(), cell.clone())))?;
        let (device_name, opts) = {
            let st = self.shared.lock();
            (o.device_name.clone().unwrap_or_else(|| st.settings.device_name.clone()), Shared::engine_opts(&st))
        };
        let engine = Engine::open(backend, &self.shared.data_dir, o.secret.secret()?, &device_name, opts)?;
        if self.already_open(engine.vault_id()) {
            return Err(ApiError::new(codes::IN_USE, "this vault is already connected on this computer"));
        }
        let name = engine.vault_name();
        let vault = self.attach(engine, o.storage, cell)?;
        // Read the journals right away so folders of the vault are visible immediately.
        if let Err(e) = crate::scheduler::run_sync(&self.shared, vault, true) {
            log::warn!("first synchronization of {vault:?} failed: {e}");
        }
        Ok(json!({ "vault": vault, "name": name }))
    }

    /// Opens a registered vault with the master key from the keychain.
    fn reopen(&self, vault: VaultId) -> ApiResult<()> {
        let r = (|| {
            let master = self
                .shared
                .secrets
                .get(&secret_key(vault, "master"))?
                .and_then(|h| hex::decode(h).ok())
                .and_then(|b| Key::from_slice(&b))
                .ok_or_else(|| ApiError::new(codes::LOCKED, "the vault is locked: enter the password (vault.unlock)"))?;
            self.open_registered(vault, Secret::MasterKey(master))
        })();
        if let Err(e) = &r {
            if let Some(s) = self.shared.lock().slots.get_mut(&vault) {
                s.open_error = Some(e.clone());
            }
        }
        r
    }

    /// Replaces the access data of a connected vault (new token, new app password, moved server).
    /// The new description is kept only if it opens the same vault; otherwise nothing changes.
    fn set_storage(&self, vault: VaultId, spec: StorageSpec) -> ApiResult<()> {
        let old = self.storage_spec(vault)?;
        let master = self
            .shared
            .secrets
            .get(&secret_key(vault, "master"))?
            .and_then(|h| hex::decode(h).ok())
            .and_then(|b| Key::from_slice(&b))
            .ok_or_else(|| ApiError::new(codes::LOCKED, "the vault is locked: enter the password first (vault.unlock)"))?;
        // Stop using the old connection; wait for a running synchronization to finish.
        let deadline = now_ms() + 120_000;
        loop {
            {
                let mut st = self.shared.lock();
                let s = st.slots.get_mut(&vault).ok_or_else(|| ApiError::not_found("no such vault on this computer"))?;
                if !s.rt.syncing {
                    s.engine = None;
                    s._lock = None;
                    break;
                }
            }
            if now_ms() > deadline {
                return Err(ApiError::new(codes::IN_USE, "synchronization is still running, try again later"));
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        self.shared.secrets.set(&secret_key(vault, "storage"), &serde_json::to_string(&spec)?)?;
        match self.open_registered(vault, Secret::MasterKey(master.clone())) {
            Ok(()) => Ok(()),
            Err(e) => {
                self.shared.secrets.set(&secret_key(vault, "storage"), &serde_json::to_string(&old)?)?;
                let _ = self.open_registered(vault, Secret::MasterKey(master));
                if let Some(s) = self.shared.lock().slots.get_mut(&vault) {
                    if s.engine.is_none() {
                        s.open_error = Some(e.clone());
                    }
                }
                Err(e)
            }
        }
    }

    fn unlock(&self, vault: VaultId, secret: Secret) -> ApiResult<()> {
        if self.already_open(vault) {
            return Ok(());
        }
        self.open_registered(vault, secret)
    }

    fn open_registered(&self, vault: VaultId, secret: Secret) -> ApiResult<()> {
        let spec = self.storage_spec(vault)?;
        let (device_name, opts) = {
            let st = self.shared.lock();
            let s = st.slots.get(&vault).ok_or_else(|| ApiError::not_found("no such vault on this computer"))?;
            (s.rec.device_name.clone(), Shared::engine_opts(&st))
        };
        let cell = Arc::new(OnceLock::new());
        let _ = cell.set(vault);
        let backend = spec.open(&self.shared.data_dir.join("cache"), Some(token_sink(Arc::downgrade(&self.shared), spec.clone(), cell.clone())))?;
        let engine = Engine::open(backend, &self.shared.data_dir, secret, &device_name, opts)?;
        if engine.vault_id() != vault {
            return Err(ApiError::new(codes::DAMAGED, "the storage now contains a different vault"));
        }
        self.attach(engine, spec, cell)?;
        Ok(())
    }

    // --------------------------------------------------------------------------------------------

    pub fn start_sync(&self) {
        crate::scheduler::start(&self.shared);
    }

    pub fn stop_sync(&self) {
        crate::scheduler::stop(&self.shared);
    }

    pub fn sync_running(&self) -> bool {
        self.shared.scheduler.lock().unwrap().is_some()
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn capacity_json(c: ufs_backends::Capacity) -> Value {
    json!({
        "total": c.total, "used": c.used, "free": c.free, "max_object": c.max_object,
        "soft_limit": c.soft_limit, "hard_limit": c.hard_limit, "api_per_hour": c.api_per_hour,
        "daily_upload": c.daily_upload, "notes": c.notes,
    })
}

fn slot_json(s: &Slot) -> Value {
    json!({
        "vault": s.rec.vault,
        "name": s.rec.name,
        "device_name": s.rec.device_name,
        "kind": s.rec.kind,
        "storage": s.rec.storage,
        "open": s.engine.is_some(),
        "open_error": s.open_error,
        "folders": s.rt.folders,
        "open_questions": s.rt.open_questions,
        "syncing": s.rt.syncing,
        "progress": s.engine.as_ref().map(|e| e.progress()).filter(|p| p.phase != "idle"),
        "last_sync_ms": s.rt.last_sync_ms,
        "last_change_ms": s.rt.last_change_ms,
        "next_poll_ms": s.rt.next_poll_ms,
        "last_report": s.rt.last_report,
        "last_error": s.rt.last_error,
    })
}

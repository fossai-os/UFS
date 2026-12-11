//! End-to-end scenarios: several "computers" (engines with their own data dirs and folders)
//! sharing one storage.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use ufs_backends::{Backend, MemoryBackend};
use ufs_crypto::KdfParams;
use ufs_engine::{ConnectOutcome, CreateOptions, Engine, EngineOptions, FolderSettings, QuestionData, Secret};
use ufs_format::FolderId;
use ufs_format::journal::KnownFolder;

struct Pc {
    engine: Engine,
    root: PathBuf,
}

fn base_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ufs-scn-{tag}-{:08x}", rand::random::<u32>()));
    fs::create_dir_all(&d).unwrap();
    d
}

/// Writes a file and moves its mtime forward so that the change is always visible.
fn write(path: &Path, content: &str) {
    let old = fs::metadata(path).ok().and_then(|m| m.modified().ok());
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(path, content).unwrap();
    let t = match old {
        Some(o) => o + std::time::Duration::from_secs(2),
        None => std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + rand::random::<u16>() as u64),
    };
    fs::File::options().write(true).open(path).unwrap().set_times(fs::FileTimes::new().set_modified(t)).unwrap();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn create(backend: &MemoryBackend, name: &str) -> (Pc, FolderId) {
    let base = base_dir(name);
    let root = base.join("Desktop");
    fs::create_dir_all(&root).unwrap();
    let (engine, phrase) = Engine::create(
        Arc::new(backend.clone()),
        &base.join("data"),
        CreateOptions { vault_name: "Дом и работа".into(), password: "пароль".into(), device_name: name.into(), kdf: KdfParams::TEST },
        EngineOptions::default(),
    )
    .unwrap();
    assert_eq!(phrase.split(' ').count(), 24);
    let fid = engine.add_folder("Рабочий стол", Some(KnownFolder::Desktop), &root, FolderSettings::default()).unwrap();
    (Pc { engine, root }, fid)
}

fn join(backend: &MemoryBackend, name: &str) -> Pc {
    let base = base_dir(name);
    let root = base.join("Desktop");
    let engine = Engine::open(Arc::new(backend.clone()), &base.join("data"), Secret::Password("пароль".into()), name, EngineOptions::default()).unwrap();
    Pc { engine, root }
}

fn connect(pc: &Pc, fid: FolderId) -> ConnectOutcome {
    pc.engine.sync_now().unwrap(); // learn about the folder
    pc.engine.connect_folder(fid, &pc.root, FolderSettings::default()).unwrap()
}

fn sync(pc: &Pc) -> ufs_engine::SyncReport {
    let r = pc.engine.sync_now().unwrap();
    assert!(r.errors.is_empty(), "errors: {:?}", r.errors);
    r
}

#[test]
fn files_travel_between_two_computers() {
    let storage = MemoryBackend::new();
    let (home, fid) = create(&storage, "ПК-ДОМ");
    write(&home.root.join("Отчёт.txt"), "версия 1");
    write(&home.root.join("Проекты/план.md"), "# план");
    let big: String = (0..300_000).map(|i| format!("{i},")).collect();
    write(&home.root.join("big.csv"), &big);
    let r = sync(&home);
    assert_eq!(r.uploaded_files, 3);

    let work = join(&storage, "ПК-РАБОТА");
    assert_eq!(connect(&work, fid), ConnectOutcome::Connected);
    let r = sync(&work);
    assert_eq!(r.downloaded_files, 3);
    assert_eq!(read(&work.root.join("Отчёт.txt")), "версия 1");
    assert_eq!(read(&work.root.join("Проекты/план.md")), "# план");
    assert_eq!(read(&work.root.join("big.csv")), big);

    // edit at work → appears at home
    write(&work.root.join("Отчёт.txt"), "версия 2 с работы");
    sync(&work);
    let r = sync(&home);
    assert_eq!(r.downloaded_files, 1);
    assert_eq!(read(&home.root.join("Отчёт.txt")), "версия 2 с работы");
    // the replaced home version is kept in history
    let h = home.engine.history(Some(fid), Some("Отчёт.txt")).unwrap();
    assert_eq!(h.len(), 1);
    assert_eq!(read(&h[0].stored), "версия 1");

    // a deletion travels too (a single file is not a mass deletion)
    fs::remove_file(home.root.join("Проекты/план.md")).unwrap();
    sync(&home);
    let r = sync(&work);
    assert_eq!(r.deleted_local, 1);
    assert!(!work.root.join("Проекты/план.md").exists());

    // nothing to do: idle and cheap
    sync(&home);
    sync(&work);
    let before = storage.requests();
    let r = sync(&work);
    assert!(r.idle, "{r:?}");
    assert!(storage.requests() - before <= 2, "an idle pass must cost at most a listing");
}

#[test]
fn conflict_asks_and_keep_both_loses_nothing() {
    let storage = MemoryBackend::new();
    let (home, fid) = create(&storage, "ДОМ");
    write(&home.root.join("a.txt"), "base");
    sync(&home);
    let work = join(&storage, "РАБОТА");
    connect(&work, fid);
    sync(&work);

    write(&home.root.join("a.txt"), "home edit");
    write(&work.root.join("a.txt"), "work edit, longer");
    sync(&home);
    let r = sync(&work);
    assert_eq!(r.new_questions, 1);
    // nothing was overwritten
    assert_eq!(read(&work.root.join("a.txt")), "work edit, longer");
    let qs = work.engine.questions().unwrap();
    assert_eq!(qs.len(), 1);
    let q = &qs[0];
    assert_eq!(q.kind, "file_conflict");
    assert!(q.explanation.contains("ДОМ"), "{}", q.explanation);
    assert_eq!(q.choices.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["keep_local", "keep_remote", "keep_both"]);

    // home also sees the conflict
    sync(&home);
    assert_eq!(home.engine.questions().unwrap().len(), 1);
    assert_eq!(read(&home.root.join("a.txt")), "home edit");

    // answered at work: keep both
    let r = work.engine.answer(q.id, "keep_both", false).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert!(work.engine.questions().unwrap().is_empty());
    let copies: Vec<String> = fs::read_dir(&work.root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(copies.len(), 2, "{copies:?}");
    let copy = copies.iter().find(|n| n.starts_with("a (с ДОМ")).expect("copy of the home version").clone();
    assert_eq!(read(&work.root.join(&copy)), "home edit");
    assert_eq!(read(&work.root.join("a.txt")), "work edit, longer");
    sync(&work);

    // home: its question closes by itself, files converge
    sync(&home);
    sync(&home);
    assert!(home.engine.questions().unwrap().is_empty());
    assert_eq!(read(&home.root.join("a.txt")), "work edit, longer");
    assert_eq!(read(&home.root.join(&copy)), "home edit");
}

#[test]
fn conflict_keep_remote_and_keep_local() {
    let storage = MemoryBackend::new();
    let (a, fid) = create(&storage, "A");
    write(&a.root.join("x.txt"), "0");
    write(&a.root.join("y.txt"), "0");
    sync(&a);
    let b = join(&storage, "B");
    connect(&b, fid);
    sync(&b);
    write(&a.root.join("x.txt"), "A1");
    write(&a.root.join("y.txt"), "A1");
    write(&b.root.join("x.txt"), "B1!");
    write(&b.root.join("y.txt"), "B1!");
    sync(&a);
    sync(&b);
    let qs = b.engine.questions().unwrap();
    assert_eq!(qs.len(), 2);
    let qx = qs.iter().find(|q| q.path == "x.txt").unwrap();
    let qy = qs.iter().find(|q| q.path == "y.txt").unwrap();
    b.engine.answer(qx.id, "keep_remote", false).unwrap();
    b.engine.answer(qy.id, "keep_local", false).unwrap();
    assert_eq!(read(&b.root.join("x.txt")), "A1");
    assert_eq!(read(&b.root.join("y.txt")), "B1!");
    sync(&a);
    sync(&a);
    assert!(a.engine.questions().unwrap().is_empty());
    assert_eq!(read(&a.root.join("x.txt")), "A1");
    assert_eq!(read(&a.root.join("y.txt")), "B1!");
    // B's replaced version is in B's history
    assert_eq!(read(&b.engine.history(Some(fid), Some("x.txt")).unwrap()[0].stored), "B1!");
}

#[test]
fn edit_versus_delete_is_a_question() {
    let storage = MemoryBackend::new();
    let (a, fid) = create(&storage, "A");
    write(&a.root.join("doc.txt"), "v1");
    sync(&a);
    let b = join(&storage, "B");
    connect(&b, fid);
    sync(&b);
    fs::remove_file(a.root.join("doc.txt")).unwrap();
    write(&b.root.join("doc.txt"), "v2 by B");
    sync(&a);
    sync(&b);
    let qs = b.engine.questions().unwrap();
    assert_eq!(qs.len(), 1);
    assert_eq!(qs[0].choices.len(), 2, "no 'keep both' when one side is deleted");
    assert!(b.root.join("doc.txt").exists());
    b.engine.answer(qs[0].id, "keep_local", false).unwrap();
    sync(&a);
    sync(&a);
    assert_eq!(read(&a.root.join("doc.txt")), "v2 by B");
}

#[test]
fn second_computer_with_non_empty_folder_is_asked() {
    let storage = MemoryBackend::new();
    let (a, fid) = create(&storage, "A");
    write(&a.root.join("same.txt"), "same");
    write(&a.root.join("only-a.txt"), "a");
    write(&a.root.join("diff.txt"), "from A");
    sync(&a);

    let b = join(&storage, "B");
    write(&b.root.join("same.txt"), "same");
    write(&b.root.join("only-b.txt"), "b");
    write(&b.root.join("diff.txt"), "from B!!");
    let qid = match connect(&b, fid) {
        ConnectOutcome::NeedsAnswer { question } => question,
        o => panic!("{o:?}"),
    };
    let q = b.engine.question(qid).unwrap();
    match &q.data {
        QuestionData::FirstConnect { stats, .. } => {
            assert_eq!((stats.same, stats.only_local, stats.only_remote, stats.different), (1, 1, 1, 1));
            assert_eq!(stats.different_paths, vec!["diff.txt".to_string()]);
        }
        d => panic!("{d:?}"),
    }
    // nothing happens before the answer
    let r = sync(&b);
    assert_eq!(r.downloaded_files + r.uploaded_files, 0);
    assert!(!b.root.join("only-a.txt").exists());

    b.engine.answer(qid, "merge", false).unwrap();
    assert_eq!(read(&b.root.join("only-a.txt")), "a");
    assert_eq!(read(&b.root.join("diff.txt")), "from B!!", "different file is not overwritten");
    let qs = b.engine.questions().unwrap();
    assert_eq!(qs.len(), 1);
    assert_eq!(qs[0].path, "diff.txt");
    b.engine.answer(qs[0].id, "keep_remote", false).unwrap();
    assert_eq!(read(&b.root.join("diff.txt")), "from A");
    sync(&a);
    assert_eq!(read(&a.root.join("only-b.txt")), "b");
    assert_eq!(read(&a.root.join("diff.txt")), "from A");
    assert!(a.engine.questions().unwrap().is_empty());
}

#[test]
fn first_connect_take_remote_moves_local_files_to_history() {
    let storage = MemoryBackend::new();
    let (a, fid) = create(&storage, "A");
    write(&a.root.join("x.txt"), "A");
    sync(&a);
    let b = join(&storage, "B");
    write(&b.root.join("x.txt"), "B");
    write(&b.root.join("junk.txt"), "junk");
    let ConnectOutcome::NeedsAnswer { question } = connect(&b, fid) else { panic!() };
    b.engine.answer(question, "take_remote", false).unwrap();
    assert_eq!(read(&b.root.join("x.txt")), "A");
    assert!(!b.root.join("junk.txt").exists());
    assert_eq!(b.engine.history(Some(fid), None).unwrap().len(), 2);
    assert!(b.engine.questions().unwrap().is_empty());
}

#[test]
fn local_mass_deletion_waits_for_confirmation() {
    let storage = MemoryBackend::new();
    let (a, fid) = create(&storage, "A");
    for i in 0..20 {
        write(&a.root.join(format!("f{i:02}.txt")), &format!("{i}"));
    }
    sync(&a);
    let b = join(&storage, "B");
    connect(&b, fid);
    sync(&b);

    for i in 0..12 {
        fs::remove_file(a.root.join(format!("f{i:02}.txt"))).unwrap();
    }
    let r = sync(&a);
    assert_eq!(r.published_ops, 0, "nothing is deleted elsewhere yet");
    let qs = a.engine.questions().unwrap();
    assert_eq!(qs.len(), 1);
    assert!(matches!(qs[0].data, QuestionData::MassDelete { .. }));
    assert!(qs[0].title.contains("12"));
    // asked once, not at every pass
    sync(&a);
    assert_eq!(a.engine.questions().unwrap().len(), 1);

    a.engine.answer(qs[0].id, "restore", false).unwrap();
    assert_eq!(read(&a.root.join("f03.txt")), "3");
    sync(&b);
    assert!(b.root.join("f03.txt").exists());
}

#[test]
fn remote_mass_deletion_is_held_until_answered() {
    let storage = MemoryBackend::new();
    let (a, fid) = create(&storage, "A");
    for i in 0..20 {
        write(&a.root.join(format!("f{i:02}.txt")), &format!("{i}"));
    }
    sync(&a);
    let b = join(&storage, "B");
    connect(&b, fid);
    sync(&b);
    for i in 0..15 {
        fs::remove_file(a.root.join(format!("f{i:02}.txt"))).unwrap();
    }
    sync(&a);
    let q = a.engine.questions().unwrap().remove(0);
    a.engine.answer(q.id, "delete_everywhere", false).unwrap();

    let r = sync(&b);
    assert_eq!(r.deleted_local, 0);
    assert!(b.root.join("f00.txt").exists());
    let qs = b.engine.questions().unwrap();
    assert_eq!(qs.len(), 1);
    assert!(qs[0].title.starts_with("A "), "{}", qs[0].title);
    b.engine.answer(qs[0].id, "keep", false).unwrap();
    sync(&a);
    sync(&a);
    assert_eq!(read(&a.root.join("f00.txt")), "0", "kept files come back to A");
    assert_eq!(fs::read_dir(&a.root).unwrap().count(), 20);
}

#[test]
fn interrupted_upload_is_retried_without_damage() {
    let storage = MemoryBackend::new();
    let (a, fid) = create(&storage, "A");
    sync(&a);
    write(&a.root.join("one.txt"), "1");
    write(&a.root.join("two.txt"), "2");
    storage.fail_write_after(1); // the pack is written, the journal segment is not
    assert!(a.engine.sync_now().is_err());
    sync(&a);
    let b = join(&storage, "B");
    connect(&b, fid);
    sync(&b);
    assert_eq!(read(&b.root.join("one.txt")), "1");
    assert_eq!(read(&b.root.join("two.txt")), "2");
}

#[test]
fn wrong_password_and_recovery_phrase() {
    let storage = MemoryBackend::new();
    let base = base_dir("pw");
    let (_e, phrase) = Engine::create(
        Arc::new(storage.clone()),
        &base.join("d1"),
        CreateOptions { vault_name: "V".into(), password: "right".into(), device_name: "A".into(), kdf: KdfParams::TEST },
        EngineOptions::default(),
    )
    .unwrap();
    let err = Engine::open(Arc::new(storage.clone()), &base.join("d2"), Secret::Password("wrong".into()), "B", EngineOptions::default());
    assert!(matches!(err, Err(ufs_engine::EngineError::WrongSecret)));
    let ok = Engine::open(Arc::new(storage.clone()), &base.join("d3"), Secret::RecoveryPhrase(phrase), "C", EngineOptions::default());
    assert!(ok.is_ok());
    let again = Engine::create(
        Arc::new(storage.clone()),
        &base.join("d4"),
        CreateOptions { vault_name: "V".into(), password: "x".into(), device_name: "D".into(), kdf: KdfParams::TEST },
        EngineOptions::default(),
    );
    assert!(matches!(again, Err(ufs_engine::EngineError::VaultExists)));
    let bad_key = Engine::open(Arc::new(storage.clone()), &base.join("d5"), Secret::MasterKey(ufs_crypto::Key::random()), "E", EngineOptions::default());
    assert!(matches!(bad_key, Err(ufs_engine::EngineError::WrongSecret)));
}

#[test]
fn storage_contains_no_plaintext() {
    let storage = MemoryBackend::new();
    let (a, _fid) = create(&storage, "A");
    write(&a.root.join("Секретный план.txt"), "совершенно секретное содержимое");
    sync(&a);
    for p in storage.paths() {
        let data = storage.get(&p).unwrap().unwrap();
        let text = String::from_utf8_lossy(&data);
        assert!(!text.contains("секрет") && !text.contains("Секрет"), "plaintext leaked into {p}");
        assert!(!p.contains("Секрет"));
    }
}

/// Two computers through a real storage, chosen by environment variables:
/// UFS_TEST_WEBDAV_URL (+_USER/_PASSWORD) or UFS_TEST_GITHUB_REPO + UFS_TEST_GITHUB_TOKEN.
#[test]
#[ignore]
fn live_storage_end_to_end() {
    let tag = format!("{:08x}", rand::random::<u32>());
    let backend: Arc<dyn Backend> = if let Ok(url) = std::env::var("UFS_TEST_WEBDAV_URL") {
        let b = ufs_backends::WebDavBackend::new(ufs_backends::WebDavConfig {
            url: format!("{}/ufs-e2e-{tag}", url.trim_end_matches('/')),
            user: std::env::var("UFS_TEST_WEBDAV_USER").unwrap_or_default(),
            password: std::env::var("UFS_TEST_WEBDAV_PASSWORD").unwrap_or_default(),
            flavor: ufs_backends::WebDavFlavor::Generic,
        });
        b.ensure_root().unwrap();
        Arc::new(b)
    } else {
        let repo = std::env::var("UFS_TEST_GITHUB_REPO").expect("set UFS_TEST_WEBDAV_URL or UFS_TEST_GITHUB_REPO");
        let (owner, name) = repo.split_once('/').unwrap();
        let mut cfg = ufs_backends::GitHubConfig::new(owner, name, &std::env::var("UFS_TEST_GITHUB_TOKEN").unwrap());
        cfg.branch = format!("ufs-e2e-{tag}");
        Arc::new(ufs_backends::GitHubBackend::new(cfg))
    };
    let base = base_dir("live");
    let (ra, rb) = (base.join("a"), base.join("b"));
    fs::create_dir_all(&ra).unwrap();
    let (a, _) = Engine::create(
        backend.clone(),
        &base.join("da"),
        CreateOptions { vault_name: "live".into(), password: "p".into(), device_name: "A".into(), kdf: KdfParams::TEST },
        EngineOptions::default(),
    )
    .unwrap();
    let fid = a.add_folder("Документы", Some(KnownFolder::Documents), &ra, FolderSettings::default()).unwrap();
    let big: String = (0..400_000).map(|i| format!("{i};")).collect();
    write(&ra.join("Отчёт.txt"), "из A");
    write(&ra.join("data/big.csv"), &big);
    let r = a.sync_now().unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);

    let b = Engine::open(backend.clone(), &base.join("db"), Secret::Password("p".into()), "B", EngineOptions::default()).unwrap();
    b.sync_now().unwrap();
    b.connect_folder(fid, &rb, FolderSettings::default()).unwrap();
    assert!(b.sync_now().unwrap().errors.is_empty());
    assert_eq!(read(&rb.join("Отчёт.txt")), "из A");
    assert_eq!(read(&rb.join("data/big.csv")), big);

    write(&rb.join("Отчёт.txt"), "правка B");
    b.sync_now().unwrap();
    assert!(a.remote_changed().unwrap());
    a.sync_now().unwrap();
    assert_eq!(read(&ra.join("Отчёт.txt")), "правка B");

    write(&ra.join("Отчёт.txt"), "A снова");
    write(&rb.join("Отчёт.txt"), "B снова, длиннее");
    a.sync_now().unwrap();
    b.sync_now().unwrap();
    let qs = b.engine_questions();
    assert_eq!(qs.len(), 1);
    b.answer(qs[0].id, "keep_both", false).unwrap();
    a.sync_now().unwrap();
    a.sync_now().unwrap();
    assert_eq!(read(&ra.join("Отчёт.txt")), "B снова, длиннее");
    assert_eq!(fs::read_dir(&ra).unwrap().count(), 3, "original, copy and data/");
}

trait Q {
    fn engine_questions(&self) -> Vec<ufs_engine::Question>;
}
impl Q for Engine {
    fn engine_questions(&self) -> Vec<ufs_engine::Question> {
        self.questions().unwrap()
    }
}

#[test]
fn local_folder_backend_works_end_to_end() {
    let base = base_dir("localvault");
    let vault: Arc<dyn Backend> = Arc::new(ufs_backends::LocalFolderBackend::new(base.join("vault")).unwrap());
    let root_a = base.join("a");
    fs::create_dir_all(&root_a).unwrap();
    let (a, _) = Engine::create(
        vault.clone(),
        &base.join("da"),
        CreateOptions { vault_name: "USB".into(), password: "p".into(), device_name: "A".into(), kdf: KdfParams::TEST },
        EngineOptions::default(),
    )
    .unwrap();
    let fid = a.add_folder("Документы", Some(KnownFolder::Documents), &root_a, FolderSettings::default()).unwrap();
    write(&root_a.join("x/y.txt"), "через флешку");
    assert!(a.sync_now().unwrap().errors.is_empty());
    let b = Engine::open(vault, &base.join("db"), Secret::Password("p".into()), "B", EngineOptions::default()).unwrap();
    b.sync_now().unwrap();
    let root_b = base.join("b");
    b.connect_folder(fid, &root_b, FolderSettings::default()).unwrap();
    assert!(b.sync_now().unwrap().errors.is_empty());
    assert_eq!(read(&root_b.join("x/y.txt")), "через флешку");
}

/// A storage that answers slowly, like a throttled cloud (Yandex Disk over WebDAV).
struct Slow(MemoryBackend, std::time::Duration);

impl Backend for Slow {
    fn kind(&self) -> &'static str {
        "slow"
    }
    fn describe(&self) -> String {
        "slow memory".into()
    }
    fn get(&self, path: &str) -> ufs_backends::Result<Option<Vec<u8>>> {
        self.0.get(path)
    }
    fn list(&self, prefix: &str) -> ufs_backends::Result<Vec<ufs_backends::ObjectInfo>> {
        self.0.list(prefix)
    }
    fn apply(&self, changes: Vec<ufs_backends::Change>) -> ufs_backends::Result<()> {
        std::thread::sleep(self.1);
        self.0.apply(changes)
    }
}

#[test]
fn long_upload_does_not_block_commands_and_is_published_in_parts() {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    let storage = MemoryBackend::new();
    let base = base_dir("slow");
    let root = base.join("Desktop");
    fs::create_dir_all(&root).unwrap();
    for i in 0..12 {
        let data: Vec<u8> = (0..100_000).map(|_| rand::random::<u8>()).collect();
        fs::write(root.join(format!("f{i}.bin")), data).unwrap();
    }
    // tiny packs: one file per pack, so the pass publishes in parts
    let opts = EngineOptions { pack_target: 64 * 1024, ..Default::default() };
    let (engine, _) = Engine::create(
        Arc::new(Slow(storage.clone(), Duration::from_millis(150))),
        &base.join("data"),
        CreateOptions { vault_name: "V".into(), password: "пароль".into(), device_name: "A".into(), kdf: KdfParams::TEST },
        opts,
    )
    .unwrap();
    let engine = Arc::new(engine);
    engine.add_folder("Рабочий стол", Some(KnownFolder::Desktop), &root, FolderSettings::default()).unwrap();
    let events: Arc<Mutex<Vec<ufs_engine::SyncProgress>>> = Arc::default();
    let ev = events.clone();
    engine.set_progress_hook(Some(Arc::new(move |p: &ufs_engine::SyncProgress| ev.lock().unwrap().push(p.clone()))));

    let e2 = engine.clone();
    let pass = std::thread::spawn(move || e2.sync_now());
    let t = Instant::now();
    while engine.progress().phase != "uploading" {
        assert!(t.elapsed() < Duration::from_secs(10), "the pass did not start uploading");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));

    // While the pass uploads, quick commands answer at once.
    let t0 = Instant::now();
    let docs = base.join("Docs");
    engine.add_folder("Документы", None, &docs, FolderSettings::default()).unwrap();
    assert_eq!(engine.folders().unwrap().len(), 2);
    engine.questions().unwrap();
    engine.history(None, None).unwrap();
    assert!(t0.elapsed() < Duration::from_millis(500), "commands waited for the pass: {:?}", t0.elapsed());
    let p = engine.progress();
    assert_eq!(p.phase, "uploading");
    assert_eq!((p.files_total, p.bytes_total), (12, 1_200_000));

    let rep = pass.join().unwrap().unwrap();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    assert_eq!(rep.uploaded_files, 12);
    assert_eq!(engine.progress().phase, "idle");
    // published in parts: an interrupted upload would keep what was already sent
    let segments = storage.list("devices/").unwrap().into_iter().filter(|o| o.path.contains("/log/")).count();
    assert!(segments >= 3, "segments: {segments}");
    {
        let ev = events.lock().unwrap();
        let up: Vec<_> = ev.iter().filter(|p| p.phase == "uploading").collect();
        assert!(up.len() >= 3, "progress events: {}", up.len());
        assert!(up.windows(2).all(|w| w[1].bytes_done >= w[0].bytes_done || w[1].files_done > w[0].files_done));
        assert!(up.last().unwrap().bytes_done > 0);
    }

    // the folder added during the pass goes out with the next one
    engine.sync_now().unwrap();
    let b = join(&storage, "B");
    b.engine.sync_now().unwrap();
    let names: Vec<String> = b.engine.folders().unwrap().into_iter().map(|f| f.name).collect();
    assert!(names.contains(&"Документы".to_string()) && names.contains(&"Рабочий стол".to_string()), "{names:?}");
}

#[test]
fn answer_during_a_pass_is_carried_out_by_the_next_one() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    /// Memory storage whose writes take `delay` ms.
    struct Delayed(MemoryBackend, Arc<AtomicU64>);
    impl Backend for Delayed {
        fn kind(&self) -> &'static str {
            "delayed"
        }
        fn describe(&self) -> String {
            "delayed memory".into()
        }
        fn get(&self, path: &str) -> ufs_backends::Result<Option<Vec<u8>>> {
            self.0.get(path)
        }
        fn list(&self, prefix: &str) -> ufs_backends::Result<Vec<ufs_backends::ObjectInfo>> {
            self.0.list(prefix)
        }
        fn apply(&self, changes: Vec<ufs_backends::Change>) -> ufs_backends::Result<()> {
            std::thread::sleep(Duration::from_millis(self.1.load(Ordering::SeqCst)));
            self.0.apply(changes)
        }
    }

    let storage = MemoryBackend::new();
    let (a, fid) = create(&storage, "A");
    write(&a.root.join("x.txt"), "a");
    sync(&a);
    let delay = Arc::new(AtomicU64::new(0));
    let base = base_dir("B");
    let b = Pc {
        engine: Engine::open(Arc::new(Delayed(storage.clone(), delay.clone())), &base.join("data"), Secret::Password("пароль".into()), "B", EngineOptions::default())
            .unwrap(),
        root: base.join("Desktop"),
    };
    connect(&b, fid);
    sync(&b);
    write(&a.root.join("x.txt"), "from A");
    write(&b.root.join("x.txt"), "from B");
    sync(&a);
    sync(&b);
    let q = b.engine.questions().unwrap().into_iter().next().expect("a conflict question");

    // a slow pass is running on B (it publishes a new file)
    write(&b.root.join("y.txt"), "y");
    delay.store(800, Ordering::SeqCst);
    let b = Arc::new(b);
    let b2 = b.clone();
    let pass = std::thread::spawn(move || b2.engine.sync_now());
    while b.engine.progress().phase == "idle" {
        std::thread::sleep(Duration::from_millis(10));
    }
    let rep = b.engine.answer(q.id, "keep_both", false).unwrap();
    assert!(rep.deferred, "the answer must not wait for the running pass");
    pass.join().unwrap().unwrap();
    delay.store(0, Ordering::SeqCst);

    // the next pass carries the answer out
    sync(&b);
    assert!(b.engine.questions().unwrap().is_empty());
    let names: Vec<String> = fs::read_dir(&b.root).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 3, "{names:?}"); // x.txt, its copy, y.txt
}

/// Like a throttled cloud: every write takes 200 ms, but 8 may run at the same time.
struct Throttled(MemoryBackend);

impl Backend for Throttled {
    fn kind(&self) -> &'static str {
        "throttled"
    }
    fn describe(&self) -> String {
        "throttled memory".into()
    }
    fn get(&self, path: &str) -> ufs_backends::Result<Option<Vec<u8>>> {
        self.0.get(path)
    }
    fn list(&self, prefix: &str) -> ufs_backends::Result<Vec<ufs_backends::ObjectInfo>> {
        self.0.list(prefix)
    }
    fn apply(&self, changes: Vec<ufs_backends::Change>) -> ufs_backends::Result<()> {
        std::thread::sleep(std::time::Duration::from_millis(200));
        self.0.apply(changes)
    }
    fn upload_streams(&self) -> usize {
        8
    }
    fn pack_size_hint(&self) -> Option<usize> {
        Some(64 * 1024)
    }
}

#[test]
fn packs_are_uploaded_in_parallel_for_throttled_clouds() {
    use std::time::{Duration, Instant};
    let storage = MemoryBackend::new();
    let base = base_dir("par");
    let root = base.join("Desktop");
    fs::create_dir_all(&root).unwrap();
    let mut originals = Vec::new();
    for i in 0..16 {
        let data: Vec<u8> = (0..100_000).map(|_| rand::random::<u8>()).collect();
        fs::write(root.join(format!("f{i}.bin")), &data).unwrap();
        originals.push(data);
    }
    let (engine, _) = Engine::create(
        Arc::new(Throttled(storage.clone())),
        &base.join("data"),
        CreateOptions { vault_name: "V".into(), password: "пароль".into(), device_name: "A".into(), kdf: KdfParams::TEST },
        EngineOptions::default(),
    )
    .unwrap();
    let fid = engine.add_folder("Рабочий стол", Some(KnownFolder::Desktop), &root, FolderSettings::default()).unwrap();
    let t = Instant::now();
    let rep = engine.sync_now().unwrap();
    let took = t.elapsed();
    assert!(rep.errors.is_empty(), "{:?}", rep.errors);
    assert_eq!(rep.uploaded_files, 16);
    // 16 packs one after another would take 16 × 200 ms plus the journal; in parallel far less
    assert!(took < Duration::from_millis(2000), "took {took:?}");

    let b = join(&storage, "B");
    connect(&b, fid);
    sync(&b);
    for (i, data) in originals.iter().enumerate() {
        assert_eq!(&fs::read(b.root.join(format!("f{i}.bin"))).unwrap(), data, "f{i}.bin");
    }
}

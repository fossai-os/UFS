//! Local SQLite index of one device.

use crate::Result;
use crate::model::{FileRow, FolderRow, FolderState, RemoteVersion};
use crate::questions::{QuestionData, QuestionRow, QuestionState};
use crate::settings::FolderSettings;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
use ufs_format::journal::{FileEntry, FolderDef};
use ufs_format::pack::{PackEntry, PackId};
use ufs_format::{ChunkId, DeviceId, FolderId, Hlc, QuestionId, VersionVector};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS devices(
    id TEXT PRIMARY KEY, name TEXT NOT NULL DEFAULT '', seen_seq INTEGER NOT NULL DEFAULT 0, updated_ms INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS folders(
    id TEXT PRIMARY KEY, def_json TEXT NOT NULL, removed INTEGER NOT NULL DEFAULT 0,
    local_path TEXT, state TEXT NOT NULL DEFAULT 'unconnected', settings_json TEXT NOT NULL DEFAULT '{}');
CREATE TABLE IF NOT EXISTS files(
    folder TEXT NOT NULL, path TEXT NOT NULL, entry_json TEXT, vv_json TEXT NOT NULL, hlc_json TEXT NOT NULL,
    local_present INTEGER NOT NULL DEFAULT 0, local_size INTEGER, local_mtime INTEGER,
    need_download INTEGER NOT NULL DEFAULT 0, force_put INTEGER NOT NULL DEFAULT 0, skip INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(folder, path));
CREATE TABLE IF NOT EXISTS inbox(
    folder TEXT NOT NULL, path TEXT NOT NULL, device TEXT NOT NULL, version_json TEXT NOT NULL,
    PRIMARY KEY(folder, path, device));
CREATE TABLE IF NOT EXISTS chunks(
    id TEXT PRIMARY KEY, pack TEXT NOT NULL, offset INTEGER NOT NULL, len INTEGER NOT NULL, plain_len INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS questions(
    id TEXT PRIMARY KEY, folder TEXT, path TEXT NOT NULL, kind TEXT NOT NULL, data_json TEXT NOT NULL,
    created_ms INTEGER NOT NULL, state TEXT NOT NULL, answer TEXT, note TEXT);
CREATE INDEX IF NOT EXISTS questions_open ON questions(state, folder, path);
CREATE TABLE IF NOT EXISTS history(
    id INTEGER PRIMARY KEY AUTOINCREMENT, folder TEXT NOT NULL, path TEXT NOT NULL, stored TEXT NOT NULL,
    reason TEXT NOT NULL, time_ms INTEGER NOT NULL, size INTEGER NOT NULL);
"#;

pub struct Db {
    conn: Connection,
}

fn js<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).expect("serialization of engine types cannot fail")
}

fn jd<T: serde::de::DeserializeOwned>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_str(s).map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

fn id<T: std::str::FromStr>(s: &str) -> rusqlite::Result<T>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    s.parse::<T>().map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

/// History record: a local file version kept by UFS before it was replaced or deleted.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryRow {
    pub id: i64,
    pub folder: FolderId,
    pub path: String,
    pub stored: PathBuf,
    pub reason: String,
    pub time_ms: u64,
    pub size: u64,
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        let conn = Connection::open(path)?;
        // The pass and the quick commands use separate connections: wait for each other briefly.
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=OFF;")?;
        conn.execute_batch(SCHEMA)?;
        Ok(Db { conn })
    }

    /// Runs `f` in one SQLite transaction.
    pub fn tx<T>(&self, f: impl FnOnce(&Db) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match f(self) {
            Ok(v) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(v)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    // ----- meta ------------------------------------------------------------------------------

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute("INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [key, value])?;
        Ok(())
    }

    pub fn meta_u64(&self, key: &str) -> Result<u64> {
        Ok(self.meta(key)?.and_then(|v| v.parse().ok()).unwrap_or(0))
    }

    // ----- devices -----------------------------------------------------------------------------

    pub fn device_seen(&self, d: &DeviceId) -> Result<u64> {
        Ok(self.conn.query_row("SELECT seen_seq FROM devices WHERE id=?1", [d.to_hex()], |r| r.get::<_, i64>(0)).optional()?.unwrap_or(0) as u64)
    }

    pub fn set_device(&self, d: &DeviceId, name: &str, updated_ms: u64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO devices(id,name,updated_ms) VALUES(?1,?2,?3) ON CONFLICT(id) DO UPDATE SET name=excluded.name, updated_ms=excluded.updated_ms",
            params![d.to_hex(), name, updated_ms as i64],
        )?;
        Ok(())
    }

    pub fn set_device_seen(&self, d: &DeviceId, seq: u64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO devices(id,seen_seq) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET seen_seq=excluded.seen_seq",
            params![d.to_hex(), seq as i64],
        )?;
        Ok(())
    }

    pub fn device_name(&self, d: &DeviceId) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT name FROM devices WHERE id=?1", [d.to_hex()], |r| r.get(0)).optional()?.filter(|n: &String| !n.is_empty()))
    }

    pub fn devices(&self) -> Result<Vec<(DeviceId, String, u64)>> {
        let mut st = self.conn.prepare("SELECT id,name,updated_ms FROM devices ORDER BY name")?;
        let rows = st.query_map([], |r| Ok((id(&r.get::<_, String>(0)?)?, r.get(1)?, r.get::<_, i64>(2)? as u64)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ----- folders -----------------------------------------------------------------------------

    fn folder_from_row(r: &rusqlite::Row) -> rusqlite::Result<FolderRow> {
        Ok(FolderRow {
            def: jd::<FolderDef>(&r.get::<_, String>(0)?)?,
            removed: r.get::<_, i64>(1)? != 0,
            local_path: r.get::<_, Option<String>>(2)?.map(PathBuf::from),
            state: FolderState::parse(&r.get::<_, String>(3)?),
            settings: jd::<FolderSettings>(&r.get::<_, String>(4)?)?,
        })
    }

    pub fn folder(&self, f: &FolderId) -> Result<Option<FolderRow>> {
        Ok(self
            .conn
            .query_row("SELECT def_json,removed,local_path,state,settings_json FROM folders WHERE id=?1", [f.to_hex()], Self::folder_from_row)
            .optional()?)
    }

    pub fn folders(&self) -> Result<Vec<FolderRow>> {
        let mut st = self.conn.prepare("SELECT def_json,removed,local_path,state,settings_json FROM folders")?;
        let rows = st.query_map([], Self::folder_from_row)?;
        let mut v: Vec<FolderRow> = rows.collect::<rusqlite::Result<_>>()?;
        v.sort_by(|a, b| a.def.name.cmp(&b.def.name));
        Ok(v)
    }

    /// Inserts or updates the shared definition, keeping local settings.
    pub fn put_folder_def(&self, def: &FolderDef) -> Result<()> {
        self.conn.execute(
            "INSERT INTO folders(id,def_json) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET def_json=excluded.def_json, removed=0",
            params![def.id.to_hex(), js(def)],
        )?;
        Ok(())
    }

    pub fn set_folder_removed(&self, f: &FolderId) -> Result<()> {
        self.conn.execute("UPDATE folders SET removed=1, state='unconnected' WHERE id=?1", [f.to_hex()])?;
        Ok(())
    }

    pub fn set_folder_local(&self, f: &FolderId, path: Option<&Path>, state: FolderState, settings: &FolderSettings) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET local_path=?2, state=?3, settings_json=?4 WHERE id=?1",
            params![f.to_hex(), path.map(|p| p.to_string_lossy().to_string()), state.as_str(), js(settings)],
        )?;
        Ok(())
    }

    pub fn set_folder_state(&self, f: &FolderId, state: FolderState) -> Result<()> {
        self.conn.execute("UPDATE folders SET state=?2 WHERE id=?1", params![f.to_hex(), state.as_str()])?;
        Ok(())
    }

    // ----- files -------------------------------------------------------------------------------

    fn file_from_row(r: &rusqlite::Row) -> rusqlite::Result<FileRow> {
        Ok(FileRow {
            folder: id(&r.get::<_, String>(0)?)?,
            path: r.get(1)?,
            entry: match r.get::<_, Option<String>>(2)? {
                Some(s) => Some(jd::<FileEntry>(&s)?),
                None => None,
            },
            vv: jd::<VersionVector>(&r.get::<_, String>(3)?)?,
            hlc: jd::<Hlc>(&r.get::<_, String>(4)?)?,
            local_present: r.get::<_, i64>(5)? != 0,
            local_size: r.get(6)?,
            local_mtime: r.get(7)?,
            need_download: r.get::<_, i64>(8)? != 0,
            force_put: r.get::<_, i64>(9)? != 0,
            skip: r.get::<_, i64>(10)? != 0,
        })
    }

    const FILE_COLS: &'static str =
        "folder,path,entry_json,vv_json,hlc_json,local_present,local_size,local_mtime,need_download,force_put,skip";

    pub fn file(&self, f: &FolderId, path: &str) -> Result<Option<FileRow>> {
        Ok(self
            .conn
            .query_row(&format!("SELECT {} FROM files WHERE folder=?1 AND path=?2", Self::FILE_COLS), params![f.to_hex(), path], Self::file_from_row)
            .optional()?)
    }

    pub fn files(&self, f: &FolderId) -> Result<Vec<FileRow>> {
        let mut st = self.conn.prepare(&format!("SELECT {} FROM files WHERE folder=?1 ORDER BY path", Self::FILE_COLS))?;
        let rows = st.query_map([f.to_hex()], Self::file_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn put_file(&self, r: &FileRow) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO files({}) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11) ON CONFLICT(folder,path) DO UPDATE SET
                 entry_json=excluded.entry_json, vv_json=excluded.vv_json, hlc_json=excluded.hlc_json,
                 local_present=excluded.local_present, local_size=excluded.local_size, local_mtime=excluded.local_mtime,
                 need_download=excluded.need_download, force_put=excluded.force_put, skip=excluded.skip",
                Self::FILE_COLS
            ),
            params![
                r.folder.to_hex(),
                r.path,
                r.entry.as_ref().map(js),
                js(&r.vv),
                js(&r.hlc),
                r.local_present as i64,
                r.local_size,
                r.local_mtime,
                r.need_download as i64,
                r.force_put as i64,
                r.skip as i64
            ],
        )?;
        Ok(())
    }

    /// After connecting a folder: everything known in the vault but absent here must be downloaded.
    pub fn mark_missing_for_download(&self, f: &FolderId) -> Result<()> {
        self.conn.execute(
            "UPDATE files SET need_download=1 WHERE folder=?1 AND entry_json IS NOT NULL AND local_present=0 AND skip=0",
            [f.to_hex()],
        )?;
        Ok(())
    }

    // ----- inbox ------------------------------------------------------------------------------

    pub fn put_inbox(&self, f: &FolderId, path: &str, v: &RemoteVersion) -> Result<()> {
        self.conn.execute(
            "INSERT INTO inbox(folder,path,device,version_json) VALUES(?1,?2,?3,?4)
             ON CONFLICT(folder,path,device) DO UPDATE SET version_json=excluded.version_json",
            params![f.to_hex(), path, v.device.to_hex(), js(v)],
        )?;
        Ok(())
    }

    pub fn inbox(&self, f: &FolderId) -> Result<Vec<(String, RemoteVersion)>> {
        let mut st = self.conn.prepare("SELECT path,version_json FROM inbox WHERE folder=?1 ORDER BY path")?;
        let rows = st.query_map([f.to_hex()], |r| Ok((r.get(0)?, jd::<RemoteVersion>(&r.get::<_, String>(1)?)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_inbox(&self, f: &FolderId, path: &str, device: &DeviceId) -> Result<()> {
        self.conn.execute("DELETE FROM inbox WHERE folder=?1 AND path=?2 AND device=?3", params![f.to_hex(), path, device.to_hex()])?;
        Ok(())
    }

    // ----- chunks ------------------------------------------------------------------------------

    pub fn put_chunk(&self, pack: &PackId, e: &PackEntry) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO chunks(id,pack,offset,len,plain_len) VALUES(?1,?2,?3,?4,?5)",
            params![e.id.to_hex(), pack.to_hex(), e.offset as i64, e.len as i64, e.plain_len as i64],
        )?;
        Ok(())
    }

    pub fn chunk(&self, c: &ChunkId) -> Result<Option<(PackId, PackEntry)>> {
        Ok(self
            .conn
            .query_row("SELECT pack,offset,len,plain_len FROM chunks WHERE id=?1", [c.to_hex()], |r| {
                let pack = PackId::from_hex(&r.get::<_, String>(0)?).ok_or(rusqlite::Error::InvalidQuery)?;
                Ok((pack, PackEntry { id: *c, offset: r.get::<_, i64>(1)? as u64, len: r.get::<_, i64>(2)? as u32, plain_len: r.get::<_, i64>(3)? as u32 }))
            })
            .optional()?)
    }

    pub fn has_chunk(&self, c: &ChunkId) -> Result<bool> {
        Ok(self.conn.query_row("SELECT 1 FROM chunks WHERE id=?1", [c.to_hex()], |_| Ok(())).optional()?.is_some())
    }

    // ----- questions ---------------------------------------------------------------------------

    fn question_from_row(r: &rusqlite::Row) -> rusqlite::Result<QuestionRow> {
        Ok(QuestionRow {
            id: id(&r.get::<_, String>(0)?)?,
            folder: match r.get::<_, Option<String>>(1)? {
                Some(s) => Some(id(&s)?),
                None => None,
            },
            path: r.get(2)?,
            data: jd::<QuestionData>(&r.get::<_, String>(3)?)?,
            created_ms: r.get::<_, i64>(4)? as u64,
            state: QuestionState::parse(&r.get::<_, String>(5)?),
            answer: r.get(6)?,
            note: r.get(7)?,
        })
    }

    const Q_COLS: &'static str = "id,folder,path,data_json,created_ms,state,answer,note";

    pub fn put_question(&self, q: &QuestionRow) -> Result<()> {
        self.conn.execute(
            "INSERT INTO questions(id,folder,path,kind,data_json,created_ms,state,answer,note) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(id) DO UPDATE SET data_json=excluded.data_json, state=excluded.state, answer=excluded.answer, note=excluded.note",
            params![
                q.id.to_hex(),
                q.folder.map(|f| f.to_hex()),
                q.path,
                q.data.kind(),
                js(&q.data),
                q.created_ms as i64,
                q.state.as_str(),
                q.answer,
                q.note
            ],
        )?;
        Ok(())
    }

    pub fn question(&self, q: &QuestionId) -> Result<Option<QuestionRow>> {
        Ok(self.conn.query_row(&format!("SELECT {} FROM questions WHERE id=?1", Self::Q_COLS), [q.to_hex()], Self::question_from_row).optional()?)
    }

    /// Questions in the given states, oldest first.
    pub fn questions(&self, states: &[QuestionState]) -> Result<Vec<QuestionRow>> {
        let mut st = self.conn.prepare(&format!("SELECT {} FROM questions ORDER BY created_ms, id", Self::Q_COLS))?;
        let rows = st.query_map([], Self::question_from_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().filter(|q| states.contains(&q.state)).collect())
    }

    /// The not-yet-closed question that freezes this path, if any.
    pub fn active_question_for(&self, f: &FolderId, path: &str) -> Result<Option<QuestionRow>> {
        Ok(self
            .conn
            .query_row(
                &format!("SELECT {} FROM questions WHERE folder=?1 AND path=?2 AND state IN ('open','answered') ORDER BY created_ms LIMIT 1", Self::Q_COLS),
                params![f.to_hex(), path],
                Self::question_from_row,
            )
            .optional()?)
    }

    /// Not-yet-closed questions of a kind in a folder.
    pub fn active_questions_of(&self, f: &FolderId, kind: &str) -> Result<Vec<QuestionRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {} FROM questions WHERE folder=?1 AND kind=?2 AND state IN ('open','answered') ORDER BY created_ms",
            Self::Q_COLS
        ))?;
        let rows = st.query_map(params![f.to_hex(), kind], Self::question_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ----- history -----------------------------------------------------------------------------

    pub fn add_history(&self, f: &FolderId, path: &str, stored: &Path, reason: &str, time_ms: u64, size: u64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO history(folder,path,stored,reason,time_ms,size) VALUES(?1,?2,?3,?4,?5,?6)",
            params![f.to_hex(), path, stored.to_string_lossy(), reason, time_ms as i64, size as i64],
        )?;
        Ok(())
    }

    pub fn history(&self, f: Option<&FolderId>, path: Option<&str>) -> Result<Vec<HistoryRow>> {
        let mut st = self.conn.prepare("SELECT id,folder,path,stored,reason,time_ms,size FROM history ORDER BY time_ms DESC, id DESC")?;
        let rows = st.query_map([], |r| {
            Ok(HistoryRow {
                id: r.get(0)?,
                folder: id(&r.get::<_, String>(1)?)?,
                path: r.get(2)?,
                stored: PathBuf::from(r.get::<_, String>(3)?),
                reason: r.get(4)?,
                time_ms: r.get::<_, i64>(5)? as u64,
                size: r.get::<_, i64>(6)? as u64,
            })
        })?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter(|h| f.is_none_or(|f| &h.folder == f) && path.is_none_or(|p| h.path == p))
            .collect())
    }

    pub fn delete_history(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM history WHERE id=?1", [id])?;
        Ok(())
    }
}

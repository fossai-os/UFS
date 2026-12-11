//! Reading files into chunks/packs (upload) and assembling files from chunks (download).

use crate::db::Db;
use crate::model::ProgressCell;
use crate::{EngineError, Result};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use ufs_backends::{Backend, BackendError, Change};
use ufs_crypto::Keys;
use ufs_format::ChunkId;
use ufs_format::chunk::{chunks, decode_chunk, encode_chunk, worth_compressing};
use ufs_format::journal::ChunkRef;
use ufs_format::pack::{PackEntry, PackId, PackWriter};

/// Collects new chunks into packs and uploads full packs right away — on several threads for
/// providers that throttle every connection (see [`Backend::upload_streams`]).
pub struct Uploader {
    keys: Keys,
    backend: Arc<dyn Backend>,
    target: usize,
    writer: Option<PackWriter>,
    /// Chunks uploaded or buffered during this pass (not yet announced in a segment).
    fresh: HashMap<ChunkId, ()>,
    /// Packs uploaded during this pass; announced by `Op::Pack` in the next segment.
    pub packs: Vec<(PackId, Vec<PackEntry>)>,
    pub uploaded_bytes: u64,
    progress: Arc<ProgressCell>,
    /// File bytes in the pack being filled (not in the storage yet).
    writer_raw: u64,
    streams: usize,
    pool: Option<Pool>,
    /// Number of the last pack handed to an upload (progress part).
    seq: u64,
    /// First failed parallel upload, reported by `flush`.
    failed: Option<EngineError>,
}

/// Content description of a file.
pub struct FileContent {
    pub hash: String,
    pub chunks: Vec<ChunkRef>,
    pub size: u64,
}

struct Job {
    part: u64,
    raw: u64,
    id: PackId,
    bytes: Vec<u8>,
    entries: Vec<PackEntry>,
}

type Done = (PackId, Vec<PackEntry>, std::result::Result<(), BackendError>);

/// Upload threads of one pass.
struct Pool {
    tx: Option<SyncSender<Job>>,
    done: Receiver<Done>,
    in_flight: usize,
}

impl Pool {
    fn new(streams: usize, backend: Arc<dyn Backend>, progress: Arc<ProgressCell>) -> Pool {
        // rendezvous channel: at most `streams` packs are in memory besides the one being filled
        let (tx, rx) = sync_channel::<Job>(0);
        let rx = Arc::new(Mutex::new(rx));
        let (dtx, done) = channel::<Done>();
        for _ in 0..streams {
            let (rx, dtx, backend, progress) = (rx.clone(), dtx.clone(), backend.clone(), progress.clone());
            std::thread::Builder::new()
                .name("ufs-upload".into())
                .spawn(move || {
                    loop {
                        let job = match rx.lock().unwrap_or_else(|p| p.into_inner()).recv() {
                            Ok(j) => j,
                            Err(_) => return, // the pass is over
                        };
                        let r = put_pack(backend.as_ref(), &progress, job.part, job.raw, job.id, job.bytes);
                        if dtx.send((job.id, job.entries, r)).is_err() {
                            return;
                        }
                    }
                })
                .expect("upload thread");
        }
        Pool { tx: Some(tx), done, in_flight: 0 }
    }
}

/// Uploads one pack; meanwhile the progress moves with the bytes on the wire.
fn put_pack(backend: &dyn Backend, progress: &Arc<ProgressCell>, part: u64, raw: u64, id: PackId, bytes: Vec<u8>) -> std::result::Result<(), BackendError> {
    progress.unsent(part, raw);
    let p = progress.clone();
    let r = ufs_backends::http::with_send_progress(
        move |sent, total| p.unsent(part, raw - raw * sent / total.max(1)),
        || backend.apply(vec![Change::Put { path: id.storage_path(), data: bytes }]),
    );
    progress.unsent(part, 0);
    r
}

impl Uploader {
    pub fn new(keys: Keys, backend: Arc<dyn Backend>, target: usize, progress: Arc<ProgressCell>) -> Self {
        let streams = backend.upload_streams().max(1);
        let target = backend.pack_size_hint().unwrap_or(target);
        Uploader {
            keys,
            backend,
            target,
            writer: None,
            fresh: HashMap::new(),
            packs: vec![],
            uploaded_bytes: 0,
            progress,
            writer_raw: 0,
            streams,
            pool: None,
            seq: 0,
            failed: None,
        }
    }

    fn upload_current(&mut self) -> Result<()> {
        let Some(w) = self.writer.take() else { return Ok(()) };
        if w.is_empty() {
            return Ok(());
        }
        let (id, bytes, entries) = w.finish(&self.keys);
        self.uploaded_bytes += bytes.len() as u64;
        self.seq += 1;
        let (part, raw) = (self.seq, std::mem::take(&mut self.writer_raw));
        self.progress.unsent(0, 0);
        if self.streams == 1 {
            put_pack(self.backend.as_ref(), &self.progress, part, raw, id, bytes)?;
            self.packs.push((id, entries));
            return Ok(());
        }
        let (streams, backend, progress) = (self.streams, self.backend.clone(), self.progress.clone());
        let pool = self.pool.get_or_insert_with(|| Pool::new(streams, backend, progress));
        // the pack waits here (not in memory twice) until a thread is free
        pool.tx.as_ref().expect("pool open").send(Job { part, raw, id, bytes, entries }).map_err(|_| EngineError::Other("upload threads stopped".into()))?;
        pool.in_flight += 1;
        self.collect(false);
        Ok(())
    }

    /// Takes finished uploads (all of them with `wait`).
    fn collect(&mut self, wait: bool) {
        let Some(pool) = self.pool.as_mut() else { return };
        while pool.in_flight > 0 {
            let r = if wait { pool.done.recv().ok() } else { pool.done.try_recv().ok() };
            let Some((id, entries, r)) = r else { break };
            pool.in_flight -= 1;
            match r {
                Ok(()) => self.packs.push((id, entries)),
                Err(e) => {
                    if self.failed.is_none() {
                        self.failed = Some(e.into());
                    }
                }
            }
        }
    }

    /// Packs uploaded or being uploaded and not published yet.
    pub fn unpublished_packs(&self) -> usize {
        self.packs.len() + self.pool.as_ref().map_or(0, |p| p.in_flight)
    }

    /// Parallel uploads of this storage.
    pub fn streams(&self) -> usize {
        self.streams
    }

    /// Chunks added during this pass that are already announced in a published segment.
    pub fn forget_published(&mut self) {
        self.fresh.clear();
    }

    /// Uploads the partially filled pack, if any, and waits for all uploads of this pass.
    pub fn flush(&mut self) -> Result<()> {
        let r = self.upload_current();
        self.collect(true);
        r?;
        match self.failed.take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Reads a file, uploads chunks the storage does not have yet, returns its content description.
    pub fn add_file(&mut self, db: &Db, path: &Path) -> Result<FileContent> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let compress = worth_compressing(&name);
        let file = fs::File::open(path)?;
        let mut hasher = self.keys.content_hasher();
        let mut refs = Vec::new();
        let mut size = 0u64;
        for chunk in chunks(std::io::BufReader::with_capacity(1 << 20, file)) {
            let chunk = chunk?;
            hasher.update(&chunk);
            size += chunk.len() as u64;
            let id = ChunkId(self.keys.chunk_id(&chunk));
            refs.push(ChunkRef { id, len: chunk.len() as u32 });
            if self.fresh.contains_key(&id) || db.has_chunk(&id)? {
                self.progress.processed(chunk.len() as u64);
                continue;
            }
            let enc = encode_chunk(&self.keys, &chunk, compress);
            if self.writer.as_ref().is_some_and(|w| !w.fits(&enc)) {
                self.upload_current()?;
            }
            self.writer.get_or_insert_with(|| PackWriter::new(self.target)).add(&enc);
            self.fresh.insert(id, ());
            self.writer_raw += chunk.len() as u64;
            self.progress.unsent(0, self.writer_raw);
            self.progress.processed(chunk.len() as u64);
        }
        Ok(FileContent { hash: hasher.finalize().to_hex().to_string(), chunks: refs, size })
    }
}

/// Keyed hash of a local file (without uploading anything).
pub fn hash_file(keys: &Keys, path: &Path) -> Result<String> {
    let mut hasher = keys.content_hasher();
    let mut f = fs::File::open(path)?;
    std::io::copy(&mut f, &mut hasher)?;
    Ok(hasher.finalize().to_hex().to_string())
}

/// Fetches and decrypts one chunk.
pub fn fetch_chunk(keys: &Keys, backend: &dyn Backend, db: &Db, id: &ChunkId) -> Result<Vec<u8>> {
    let (pack, e) = db.chunk(id)?.ok_or_else(|| EngineError::Damaged(format!("location of chunk {id:?} is unknown")))?;
    let blob = backend.get_range(&pack.storage_path(), e.offset, e.len as u64)?;
    Ok(decode_chunk(keys, id, &blob)?)
}

/// Writes the content described by `chunks` to `tmp`, verifying the whole-file hash.
/// Returns the number of bytes written.
pub fn assemble(keys: &Keys, backend: &dyn Backend, db: &Db, chunks: &[ChunkRef], expected_hash: &str, tmp: &Path, progress: &ProgressCell) -> Result<u64> {
    let mut hasher = keys.content_hasher();
    let mut out = std::io::BufWriter::new(fs::File::create(tmp)?);
    let mut written = 0u64;
    // the same chunk can repeat inside a file: keep the last one to avoid refetching runs of zeros etc.
    let mut last: Option<(ChunkId, Vec<u8>)> = None;
    for r in chunks {
        let data = match &last {
            Some((id, d)) if *id == r.id => d.clone(),
            _ => fetch_chunk(keys, backend, db, &r.id)?,
        };
        hasher.update(&data);
        out.write_all(&data)?;
        written += data.len() as u64;
        progress.processed(data.len() as u64);
        last = Some((r.id, data));
    }
    out.flush()?;
    out.into_inner().map_err(|e| EngineError::Io(e.into_error()))?.sync_all()?;
    let got = hasher.finalize().to_hex().to_string();
    if got != expected_hash {
        let _ = fs::remove_file(tmp);
        return Err(EngineError::Damaged(format!("downloaded content hash mismatch ({got} != {expected_hash})")));
    }
    Ok(written)
}

impl Drop for Uploader {
    fn drop(&mut self) {
        // closing the channel lets the upload threads finish their current pack and exit
        if let Some(p) = self.pool.as_mut() {
            p.tx = None;
        }
    }
}

//! Reading files into chunks/packs (upload) and assembling files from chunks (download).

use crate::db::Db;
use crate::model::ProgressCell;
use crate::{EngineError, Result};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use ufs_backends::{Backend, Change};
use ufs_crypto::Keys;
use ufs_format::ChunkId;
use ufs_format::chunk::{chunks, decode_chunk, encode_chunk, worth_compressing};
use ufs_format::journal::ChunkRef;
use ufs_format::pack::{PackEntry, PackId, PackWriter};

/// Collects new chunks into packs and uploads full packs immediately.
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
}

/// Content description of a file.
pub struct FileContent {
    pub hash: String,
    pub chunks: Vec<ChunkRef>,
    pub size: u64,
}

impl Uploader {
    pub fn new(keys: Keys, backend: Arc<dyn Backend>, target: usize, progress: Arc<ProgressCell>) -> Self {
        Uploader { keys, backend, target, writer: None, fresh: HashMap::new(), packs: vec![], uploaded_bytes: 0, progress, writer_raw: 0 }
    }

    fn upload_current(&mut self) -> Result<()> {
        if let Some(w) = self.writer.take() {
            if w.is_empty() {
                return Ok(());
            }
            let (id, bytes, entries) = w.finish(&self.keys);
            self.uploaded_bytes += bytes.len() as u64;
            // While the pack is being sent, the progress moves with the bytes on the wire.
            let raw = self.writer_raw;
            let p = self.progress.clone();
            let backend = self.backend.clone();
            let r = ufs_backends::http::with_send_progress(
                move |sent, total| p.unsent(raw - raw * sent / total.max(1)),
                || backend.apply(vec![Change::Put { path: id.storage_path(), data: bytes }]),
            );
            if let Err(e) = r {
                // put back what was in the pack: the next pass reads these files again
                self.writer_raw = 0;
                self.progress.unsent(0);
                return Err(e.into());
            }
            self.writer_raw = 0;
            self.progress.unsent(0);
            self.packs.push((id, entries));
        }
        Ok(())
    }

    /// Chunks added during this pass that are already announced in a published segment.
    pub fn forget_published(&mut self) {
        self.fresh.clear();
    }

    /// Uploads the partially filled pack, if any.
    pub fn flush(&mut self) -> Result<()> {
        self.upload_current()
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
            self.progress.unsent(self.writer_raw);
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

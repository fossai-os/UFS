//! Vault in a local or network folder: USB stick, NAS share (`\\nas\ufs`), second disk.

use crate::{Backend, BackendError, Capacity, Change, ObjectInfo, Result, check_path};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub struct LocalFolderBackend {
    root: PathBuf,
}

impl LocalFolderBackend {
    /// `root` is created if it does not exist.
    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(LocalFolderBackend { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn full(&self, path: &str) -> Result<PathBuf> {
        check_path(path)?;
        Ok(path.split('/').fold(self.root.clone(), |p, part| p.join(part)))
    }
}

fn etag(meta: &fs::Metadata) -> String {
    let m = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{m:x}-{:x}", meta.len())
}

impl Backend for LocalFolderBackend {
    fn kind(&self) -> &'static str {
        "local"
    }

    fn describe(&self) -> String {
        self.root.display().to_string()
    }

    fn get(&self, path: &str) -> Result<Option<Vec<u8>>> {
        match fs::read(self.full(path)?) {
            Ok(d) => Ok(Some(d)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn get_range(&self, path: &str, offset: u64, len: u64) -> Result<Vec<u8>> {
        let mut f = match fs::File::open(self.full(path)?) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(BackendError::NotFound(path.into())),
            Err(e) => return Err(e.into()),
        };
        if offset + len > f.metadata()?.len() {
            return Err(BackendError::Other(format!("range {offset}+{len} outside {path}")));
        }
        f.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; len as usize];
        f.read_exact(&mut buf)?;
        Ok(buf)
    }

    fn list(&self, prefix: &str) -> Result<Vec<ObjectInfo>> {
        // Walk the deepest existing directory that contains the prefix.
        let dir_part = prefix.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let start = if dir_part.is_empty() { self.root.clone() } else { self.full(dir_part)? };
        if !start.exists() {
            return Ok(vec![]);
        }
        let mut out = Vec::new();
        for e in walkdir::WalkDir::new(&start) {
            let e = e.map_err(|e| BackendError::Other(e.to_string()))?;
            if !e.file_type().is_file() {
                continue;
            }
            let rel = e.path().strip_prefix(&self.root).map_err(|e| BackendError::Other(e.to_string()))?;
            let rel = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            if rel.starts_with(prefix) && !rel.contains(".ufs-part-") {
                let meta = e.metadata().map_err(|e| BackendError::Other(e.to_string()))?;
                out.push(ObjectInfo { path: rel, size: meta.len(), etag: etag(&meta) });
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
                Change::Put { path, data } => {
                    let target = self.full(&path)?;
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    // write to a temporary file and rename: readers never see half-written objects
                    let tmp = target.with_file_name(format!(
                        "{}.ufs-part-{:08x}",
                        target.file_name().unwrap().to_string_lossy(),
                        rand::random::<u32>()
                    ));
                    {
                        let mut f = fs::File::create(&tmp)?;
                        f.write_all(&data)?;
                        f.sync_all()?;
                    }
                    if let Err(e) = fs::rename(&tmp, &target) {
                        let _ = fs::remove_file(&tmp);
                        return Err(e.into());
                    }
                }
                Change::Delete { path } => match fs::remove_file(self.full(&path)?) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                },
            }
        }
        Ok(())
    }

    fn capacity(&self) -> Result<Capacity> {
        Ok(Capacity { notes: vec![format!("folder {}", self.root.display())], ..Default::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conformance() {
        let dir = std::env::temp_dir().join(format!("ufs-local-backend-{:08x}", rand::random::<u32>()));
        let b = LocalFolderBackend::new(&dir).unwrap();
        crate::tests::conformance(&b);
        fs::remove_dir_all(&dir).unwrap();
    }
}

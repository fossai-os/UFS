//! Walking a local folder and applying exclusion rules.

use crate::settings::{DEFAULT_IGNORES, DEVELOPER_IGNORES, FolderSettings, INTERNAL_IGNORES};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Name of the per-folder exclusion file (gitignore syntax). It is synchronized itself.
pub const IGNORE_FILE: &str = ".ufsignore";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiskKind {
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskEntry {
    pub kind: DiskKind,
    pub size: u64,
    pub mtime_ms: i64,
    pub readonly: bool,
    pub executable: bool,
}

/// Exclusion rules of one folder.
pub struct Rules {
    gi: Gitignore,
    max_file_size: Option<u64>,
}

impl Rules {
    pub fn build(root: &Path, s: &FolderSettings) -> Rules {
        let mut b = GitignoreBuilder::new(root);
        let mut lines: Vec<&str> = INTERNAL_IGNORES.to_vec();
        if s.default_ignores {
            lines.extend_from_slice(DEFAULT_IGNORES);
        }
        if s.developer_ignores {
            lines.extend_from_slice(DEVELOPER_IGNORES);
        }
        if s.exclude_shortcuts {
            lines.push("*.lnk");
        }
        for l in lines.iter().copied().chain(s.ignore.iter().map(String::as_str)) {
            if let Err(e) = b.add_line(None, l) {
                log::warn!("bad ignore rule {l:?}: {e}");
            }
        }
        let user_file = root.join(IGNORE_FILE);
        if user_file.is_file() {
            if let Some(e) = b.add(&user_file) {
                log::warn!("problem in {}: {e}", user_file.display());
            }
        }
        let gi = b.build().unwrap_or_else(|e| {
            log::warn!("ignore rules: {e}");
            Gitignore::empty()
        });
        Rules { gi, max_file_size: s.max_file_size }
    }

    /// `rel` is a stored path (`a/b/c.txt`).
    pub fn ignored(&self, rel: &str, is_dir: bool) -> bool {
        self.gi.matched_path_or_any_parents(Path::new(rel), is_dir).is_ignore()
    }

    pub fn too_big(&self, size: u64) -> bool {
        self.max_file_size.is_some_and(|m| size > m)
    }
}

fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .map(|t| match t.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_millis() as i64,
            Err(e) => -(e.duration().as_millis() as i64),
        })
        .unwrap_or(0)
}

#[cfg(unix)]
fn executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_meta: &fs::Metadata) -> bool {
    false
}

pub fn entry_from_meta(meta: &fs::Metadata) -> Option<DiskEntry> {
    let kind = if meta.is_file() {
        DiskKind::File
    } else if meta.is_dir() {
        DiskKind::Dir
    } else {
        return None; // symlinks and special files are not synchronized
    };
    Some(DiskEntry {
        kind,
        size: if kind == DiskKind::File { meta.len() } else { 0 },
        mtime_ms: mtime_ms(meta),
        readonly: meta.permissions().readonly(),
        executable: kind == DiskKind::File && executable(meta),
    })
}

/// Current state of one path (without following symlinks). `None` if absent or unsupported.
pub fn stat(path: &Path) -> Option<DiskEntry> {
    fs::symlink_metadata(path).ok().and_then(|m| entry_from_meta(&m))
}

/// OS path of a stored path inside `root`.
pub fn os_path(root: &Path, rel: &str) -> PathBuf {
    rel.split('/').fold(root.to_path_buf(), |p, part| p.join(part))
}

/// Result of walking a folder.
#[derive(Debug, Default)]
pub struct ScanResult {
    pub entries: BTreeMap<String, DiskEntry>,
    /// Paths skipped because they could not be read or named.
    pub problems: Vec<String>,
}

/// Walks `root` and returns everything that is not excluded.
pub fn scan(root: &Path, rules: &Rules) -> ScanResult {
    let mut out = ScanResult::default();
    let walker = walkdir::WalkDir::new(root).min_depth(1).follow_links(false).into_iter();
    let mut it = walker.filter_entry(|e| {
        let Ok(rel) = e.path().strip_prefix(root) else { return false };
        let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        !rules.ignored(&rel.join("/"), e.file_type().is_dir())
    });
    while let Some(item) = it.next() {
        let e = match item {
            Ok(e) => e,
            Err(err) => {
                out.problems.push(err.to_string());
                continue;
            }
        };
        let Ok(rel) = e.path().strip_prefix(root) else { continue };
        let mut parts = Vec::new();
        let mut ok = true;
        for c in rel.components() {
            match c.as_os_str().to_str() {
                Some(s) => parts.push(s.to_string()),
                None => ok = false,
            }
        }
        if !ok {
            out.problems.push(format!("{}: name is not valid Unicode", e.path().display()));
            if e.file_type().is_dir() {
                it.skip_current_dir();
            }
            continue;
        }
        let Ok(stored) = ufs_format::path::normalize(&parts.join("/")) else { continue };
        let meta = match e.metadata() {
            Ok(m) => m,
            Err(err) => {
                out.problems.push(format!("{}: {err}", e.path().display()));
                continue;
            }
        };
        let Some(entry) = entry_from_meta(&meta) else { continue };
        if entry.kind == DiskKind::File && rules.too_big(entry.size) {
            continue;
        }
        out.entries.insert(stored, entry);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("ufs-scan-{:08x}", rand::random::<u32>()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn scan_with_rules() {
        let root = tmp();
        fs::create_dir_all(root.join("docs/sub")).unwrap();
        fs::create_dir_all(root.join("proj/node_modules/x")).unwrap();
        fs::write(root.join("docs/a.txt"), "a").unwrap();
        fs::write(root.join("docs/sub/b.txt"), "bb").unwrap();
        fs::write(root.join("desktop.ini"), "x").unwrap();
        fs::write(root.join("~$report.docx"), "x").unwrap();
        fs::write(root.join("proj/node_modules/x/y.js"), "x").unwrap();
        fs::write(root.join("big.bin"), vec![0u8; 2000]).unwrap();
        fs::write(root.join("secret.key"), "x").unwrap();
        fs::write(root.join(IGNORE_FILE), "*.key\n").unwrap();
        fs::write(root.join(".ufs-tmp-123"), "x").unwrap();

        let s = FolderSettings { developer_ignores: true, max_file_size: Some(1000), ..Default::default() };
        let r = scan(&root, &Rules::build(&root, &s));
        let keys: Vec<&str> = r.entries.keys().map(String::as_str).collect();
        assert_eq!(keys, vec![".ufsignore", "docs", "docs/a.txt", "docs/sub", "docs/sub/b.txt", "proj"]);
        assert_eq!(r.entries["docs/sub/b.txt"].size, 2);
        assert_eq!(r.entries["docs"].kind, DiskKind::Dir);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn os_paths() {
        assert_eq!(os_path(Path::new("root"), "a/b"), Path::new("root").join("a").join("b"));
    }
}

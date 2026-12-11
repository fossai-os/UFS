//! Settings of the engine and of each synchronized folder (per device).

use serde::{Deserialize, Serialize};

/// Language of texts the engine generates for the user (questions, explanations).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    #[default]
    Ru,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Changes go both ways.
    #[default]
    TwoWay,
    /// Backup: local changes are uploaded, nothing is written to this computer.
    UploadOnly,
    /// Mirror: remote changes are written here, local changes are not uploaded.
    DownloadOnly,
}

/// Per-device settings of one synchronized folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderSettings {
    pub direction: Direction,
    /// Extra exclusion rules in .gitignore syntax (added to the defaults and to `.ufsignore`).
    pub ignore: Vec<String>,
    /// Use the built-in exclusions (desktop.ini, Thumbs.db, ~$*, *.tmp, .DS_Store…).
    pub default_ignores: bool,
    /// Also exclude typical developer build folders (node_modules, bin, obj, target…).
    pub developer_ignores: bool,
    /// Files bigger than this are not synchronized (`None` = no limit).
    pub max_file_size: Option<u64>,
    /// Exclude Windows shortcuts (*.lnk) — programs they point to may not exist on another computer.
    pub exclude_shortcuts: bool,
}

impl Default for FolderSettings {
    fn default() -> Self {
        FolderSettings {
            direction: Direction::TwoWay,
            ignore: vec![],
            default_ignores: true,
            developer_ignores: false,
            max_file_size: None,
            exclude_shortcuts: false,
        }
    }
}

/// Always excluded: UFS's own temporary files.
pub const INTERNAL_IGNORES: &[&str] = &[".ufs-tmp-*", "*.ufs-part-*", ".ufs/"];

pub const DEFAULT_IGNORES: &[&str] = &[
    "desktop.ini",
    "Thumbs.db",
    "ehthumbs.db",
    "~$*",
    "*.tmp",
    "*.temp",
    ".~lock.*#",
    ".DS_Store",
    "._*",
    ".Spotlight-V100/",
    ".Trashes/",
    "$RECYCLE.BIN/",
    "System Volume Information/",
];

pub const DEVELOPER_IGNORES: &[&str] =
    &["node_modules/", "bin/", "obj/", "target/", ".vs/", ".gradle/", "__pycache__/", ".venv/", "build/", "dist/", ".dart_tool/"];

/// Engine-wide options.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineOptions {
    pub lang: Lang,
    /// Deleting at least this many files at once always asks.
    pub mass_delete_count: usize,
    /// Deleting at least `mass_delete_small_count` files that are at least this share (%) of the folder asks too.
    pub mass_delete_percent: u32,
    pub mass_delete_small_count: usize,
    /// Target size of packs uploaded to the storage.
    pub pack_target: usize,
    /// How long replaced/deleted local files are kept in the UFS history.
    pub keep_versions_days: u32,
}

impl Default for EngineOptions {
    fn default() -> Self {
        EngineOptions {
            lang: Lang::Ru,
            mass_delete_count: 50,
            mass_delete_percent: 30,
            mass_delete_small_count: 10,
            pack_target: ufs_format::pack::DEFAULT_PACK_TARGET,
            keep_versions_days: 30,
        }
    }
}

impl EngineOptions {
    /// Is deleting `count` of `total` files a "mass deletion" that needs confirmation?
    pub fn is_mass_delete(&self, count: usize, total: usize) -> bool {
        count >= self.mass_delete_count
            || (count >= self.mass_delete_small_count && (count as u64) * 100 >= (total.max(1) as u64) * self.mass_delete_percent as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mass_delete_rule() {
        let o = EngineOptions::default();
        assert!(!o.is_mass_delete(5, 10));
        assert!(o.is_mass_delete(10, 20));
        assert!(!o.is_mass_delete(10, 1000));
        assert!(o.is_mass_delete(50, 100_000));
    }

    #[test]
    fn settings_json_defaults() {
        let s: FolderSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, FolderSettings::default());
        let s: FolderSettings = serde_json::from_str(r#"{"direction":"upload_only"}"#).unwrap();
        assert_eq!(s.direction, Direction::UploadOnly);
    }
}

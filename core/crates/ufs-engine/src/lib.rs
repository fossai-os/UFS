//! UFS synchronization engine.
//!
//! One [`Engine`] = one vault on one computer. It keeps a local SQLite index, scans the
//! connected folders, publishes local changes, applies changes of other computers and turns
//! every situation it must not decide alone into a [`Question`] for the user.

pub mod content;
pub mod db;
pub mod engine;
pub mod model;
pub mod questions;
pub mod scan;
pub mod settings;

pub use engine::{ConnectOutcome, CreateOptions, Engine, FolderInfo, Secret};
pub use model::{FolderState, ProgressCell, SyncProgress, SyncReport};
pub use questions::{Choice, Question, QuestionData, QuestionState};
pub use settings::{Direction, EngineOptions, FolderSettings, Lang};

use ufs_format::journal::KnownFolder;

/// Where a well-known folder lives on this computer (Windows known folders, XDG user dirs on
/// Linux, the usual folders on macOS). Used to connect "Рабочий стол" to the local desktop.
pub fn known_folder_path(k: KnownFolder) -> Option<std::path::PathBuf> {
    match k {
        KnownFolder::Desktop => dirs::desktop_dir(),
        KnownFolder::Documents => dirs::document_dir(),
        KnownFolder::Downloads => dirs::download_dir(),
        KnownFolder::Pictures => dirs::picture_dir(),
        KnownFolder::Music => dirs::audio_dir(),
        KnownFolder::Videos => dirs::video_dir(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("wrong password or recovery phrase")]
    WrongSecret,
    #[error("this storage already contains a UFS vault")]
    VaultExists,
    #[error("this storage does not contain a UFS vault")]
    NoVault,
    #[error("storage: {0}")]
    Backend(#[from] ufs_backends::BackendError),
    #[error("format: {0}")]
    Format(ufs_format::FormatError),
    #[error("local index: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("damaged data: {0}")]
    Damaged(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid answer: {0}")]
    InvalidAnswer(String),
    #[error("{0}")]
    Other(String),
}

impl From<ufs_format::FormatError> for EngineError {
    fn from(e: ufs_format::FormatError) -> Self {
        match e {
            ufs_format::FormatError::WrongSecret => EngineError::WrongSecret,
            other => EngineError::Format(other),
        }
    }
}

impl From<ufs_crypto::CryptoError> for EngineError {
    fn from(e: ufs_crypto::CryptoError) -> Self {
        EngineError::Format(e.into())
    }
}

pub type Result<T> = std::result::Result<T, EngineError>;

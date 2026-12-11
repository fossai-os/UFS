//! UFS on-storage format (version 1).
//!
//! Layout of a vault on any storage provider (see `docs/format-spec.md`):
//!
//! ```text
//! UFS/
//!   ufs.json                  VaultHeader: open JSON, master key wrapped by password and recovery phrase
//!   devices/<dev>/head        sealed Head: latest journal sequence of that device (the object others poll)
//!   devices/<dev>/log/<seq>   sealed journal Segment (operations of that device only)
//!   devices/<dev>/snap/<n>    sealed snapshot (compacted journal)
//!   packs/<xx>/<pack>.ufp     packs of sealed content chunks
//! ```
//!
//! Every device writes **only** into its own `devices/<dev>/` folder and into new, never-rewritten
//! packs. Therefore no storage-side locking is needed, whatever the provider.

pub mod chunk;
pub mod codec;
pub mod header;
pub mod hlc;
pub mod ids;
pub mod journal;
pub mod pack;
pub mod path;
pub mod version;

pub use chunk::{ChunkId, EncodedChunk};
pub use header::VaultHeader;
pub use hlc::{Clock, Hlc};
pub use ids::{DeviceId, FolderId, QuestionId, VaultId};
pub use version::{Causality, VersionVector};

/// Current format version written by this library.
pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum FormatError {
    #[error("wrong password or recovery phrase")]
    WrongSecret,
    #[error(transparent)]
    Crypto(#[from] ufs_crypto::CryptoError),
    #[error("not a UFS vault: {0}")]
    NotUfs(String),
    #[error("vault format version {found} is newer than supported {supported}; update UFS")]
    TooNew { found: u32, supported: u32 },
    #[error("damaged data: {0}")]
    Damaged(String),
    #[error("invalid path {path:?}: {reason}")]
    Path { path: String, reason: &'static str },
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, FormatError>;

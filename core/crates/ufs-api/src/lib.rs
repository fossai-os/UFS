//! UFS command API.
//!
//! One [`Service`] per process manages every vault of this computer: it opens them with the
//! master keys kept in the OS keychain, runs the background synchronization (adaptive polling of
//! the storage + watching local folders) and answers JSON commands. The C ABI (`ufs-ffi`), the
//! service process (`ufsd`) and all SDKs speak exactly this protocol — see `docs/api.md`.

pub mod protocol;
mod scheduler;
pub mod secrets;
mod service;
pub mod storage;

pub use protocol::{ApiError, ApiResult, Event, Request, Response, codes};
pub use secrets::{FileSecretStore, SecretStore};
pub use service::{EventSink, SecretStoreKind, Service, ServiceConfig, Settings, VaultRecord};
pub use storage::StorageSpec;
pub use ufs_engine::{Direction, FolderSettings, Lang};

/// Version of this library (also returned by the `version` command).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Version of the JSON protocol. Bumped only on incompatible changes.
pub const PROTOCOL_VERSION: u32 = 1;

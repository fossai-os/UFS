//! Wire format shared by every binding.
//!
//! Request:  `{"id": 7, "cmd": "folder.add", "args": {...}}`
//! Response: `{"id": 7, "ok": true, "result": ...}` or
//!           `{"id": 7, "ok": false, "error": {"code": "wrong_secret", "message": "..."}}`
//! Event:    `{"event": "sync.finished", "vault": "<id>", "data": {...}}`
//!
//! `id` is any JSON value chosen by the caller and echoed back unchanged.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ufs_backends::BackendError;
use ufs_engine::EngineError;
use ufs_format::VaultId;

#[derive(Debug, Clone, Deserialize)]
pub struct Request {
    #[serde(default)]
    pub id: Value,
    pub cmd: String,
    #[serde(default)]
    pub args: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Response {
    pub id: Value,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

impl Response {
    pub fn ok(id: Value, result: Value) -> Self {
        Response { id, ok: true, result: Some(result), error: None }
    }
    pub fn err(id: Value, e: ApiError) -> Self {
        Response { id, ok: false, result: None, error: Some(e) }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vault: Option<VaultId>,
    #[serde(default)]
    pub data: Value,
}

/// Error with a stable machine-readable code (SDKs map codes to exception types).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiError {
    pub code: String,
    pub message: String,
}

/// All error codes. Keep in sync with `docs/api.md` and the SDKs.
pub mod codes {
    pub const BAD_REQUEST: &str = "bad_request";
    pub const UNKNOWN_COMMAND: &str = "unknown_command";
    pub const WRONG_SECRET: &str = "wrong_secret";
    pub const VAULT_EXISTS: &str = "vault_exists";
    pub const NO_VAULT: &str = "no_vault";
    pub const NOT_FOUND: &str = "not_found";
    pub const LOCKED: &str = "vault_locked";
    pub const IN_USE: &str = "vault_in_use";
    pub const INVALID_ANSWER: &str = "invalid_answer";
    pub const STORAGE_AUTH: &str = "storage_auth";
    pub const STORAGE_QUOTA: &str = "storage_quota";
    pub const STORAGE_RATE_LIMIT: &str = "storage_rate_limit";
    pub const STORAGE_TOO_LARGE: &str = "storage_too_large";
    pub const STORAGE_CONFLICT: &str = "storage_conflict";
    pub const STORAGE_NETWORK: &str = "storage_network";
    pub const STORAGE: &str = "storage_error";
    pub const IO: &str = "io_error";
    pub const DAMAGED: &str = "damaged";
    pub const SECRETS: &str = "secret_store";
    pub const INTERNAL: &str = "internal";
}

impl ApiError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        ApiError { code: code.into(), message: message.into() }
    }
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(codes::BAD_REQUEST, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(codes::NOT_FOUND, message)
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<BackendError> for ApiError {
    fn from(e: BackendError) -> Self {
        let code = match &e {
            BackendError::NotFound(_) => codes::NOT_FOUND,
            BackendError::Auth(_) => codes::STORAGE_AUTH,
            BackendError::Quota(_) => codes::STORAGE_QUOTA,
            BackendError::RateLimited { .. } => codes::STORAGE_RATE_LIMIT,
            BackendError::TooLarge(_) => codes::STORAGE_TOO_LARGE,
            BackendError::Conflict(_) => codes::STORAGE_CONFLICT,
            BackendError::Network(_) => codes::STORAGE_NETWORK,
            BackendError::Io(_) => codes::IO,
            BackendError::Other(_) => codes::STORAGE,
        };
        ApiError::new(code, e.to_string())
    }
}

impl From<EngineError> for ApiError {
    fn from(e: EngineError) -> Self {
        match e {
            EngineError::Backend(b) => b.into(),
            EngineError::WrongSecret => ApiError::new(codes::WRONG_SECRET, e.to_string()),
            EngineError::VaultExists => ApiError::new(codes::VAULT_EXISTS, e.to_string()),
            EngineError::NoVault => ApiError::new(codes::NO_VAULT, e.to_string()),
            EngineError::NotFound(_) => ApiError::new(codes::NOT_FOUND, e.to_string()),
            EngineError::InvalidAnswer(_) => ApiError::new(codes::INVALID_ANSWER, e.to_string()),
            EngineError::Io(_) => ApiError::new(codes::IO, e.to_string()),
            EngineError::Damaged(_) | EngineError::Format(_) => ApiError::new(codes::DAMAGED, e.to_string()),
            EngineError::Db(_) | EngineError::Other(_) => ApiError::new(codes::INTERNAL, e.to_string()),
        }
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        ApiError::new(codes::IO, e.to_string())
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self {
        ApiError::bad_request(e.to_string())
    }
}

pub type ApiResult<T> = std::result::Result<T, ApiError>;

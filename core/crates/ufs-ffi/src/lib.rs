//! C ABI of UFS. Everything goes through JSON text (UTF-8, NUL-terminated):
//!
//! ```c
//! ufs_handle *h = ufs_init("{\"data_dir\":\"C:/Users/me/AppData/Local/UFS\"}", on_event, ctx);
//! char *r = ufs_call(h, "{\"id\":1,\"cmd\":\"vault.list\"}");
//! /* ... use r ... */
//! ufs_free(r);
//! ufs_shutdown(h);
//! ```
//!
//! Callbacks run on UFS background threads; the JSON passed to them is valid only during the
//! call (copy it). See `include/ufs.h` and `docs/api.md`.

use std::ffi::{CStr, CString, c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::Arc;
use ufs_api::{Service, ServiceConfig};

/// `void callback(void *user_data, const char *json)`
pub type UfsCallback = Option<unsafe extern "C" fn(user_data: *mut c_void, json: *const c_char)>;

pub struct UfsHandle {
    svc: Service,
    /// `callback_owns_strings`: callbacks receive heap strings and must free them with `ufs_free`
    /// (for runtimes that handle callbacks asynchronously, e.g. Dart `NativeCallable.listener`).
    owned: bool,
}

std::thread_local! {
    static LAST_ERROR: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Pointer that may cross threads; the C side promises it stays valid.
#[derive(Clone, Copy)]
struct UserPtr(*mut c_void);
unsafe impl Send for UserPtr {}
unsafe impl Sync for UserPtr {}

fn to_c(s: String) -> *mut c_char {
    // JSON never contains raw NUL bytes (they are escaped), but be safe.
    CString::new(s.replace('\0', "\\u0000")).map(|c| c.into_raw()).unwrap_or(ptr::null_mut())
}

unsafe fn from_c<'a>(s: *const c_char) -> Result<&'a str, String> {
    if s.is_null() {
        return Err("null string".into());
    }
    unsafe { CStr::from_ptr(s) }.to_str().map_err(|_| "string is not valid UTF-8".to_string())
}

fn invoke(cb: UfsCallback, user: UserPtr, json: &str, owned: bool) {
    if let Some(f) = cb {
        if let Ok(c) = CString::new(json.replace('\0', "\\u0000")) {
            if owned {
                unsafe { f(user.0, c.into_raw()) };
            } else {
                unsafe { f(user.0, c.as_ptr()) };
            }
        }
    }
}

fn error_response(message: &str) -> String {
    serde_json::json!({ "id": null, "ok": false, "error": { "code": "bad_request", "message": message } }).to_string()
}

/// Library version, e.g. `"0.1.0"`. Static string — do not free.
#[unsafe(no_mangle)]
pub extern "C" fn ufs_version() -> *const c_char {
    static V: &str = concat!(env!("CARGO_PKG_VERSION"), "\0");
    V.as_ptr() as *const c_char
}

/// Starts UFS. `config_json` may be NULL or `{}` for defaults. `on_event` (may be NULL) receives
/// events `{"event":...,"vault":...,"data":...}`. Returns NULL on failure — see [`ufs_last_error`].
///
/// # Safety
/// `config_json` must be NULL or a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ufs_init(config_json: *const c_char, on_event: UfsCallback, user_data: *mut c_void) -> *mut UfsHandle {
    let user = UserPtr(user_data);
    let r = catch_unwind(AssertUnwindSafe(|| -> Result<*mut UfsHandle, String> {
        let raw: serde_json::Value = if config_json.is_null() {
            serde_json::json!({})
        } else {
            let s = unsafe { from_c(config_json) }?;
            if s.trim().is_empty() { serde_json::json!({}) } else { serde_json::from_str(s).map_err(|e| format!("invalid config: {e}"))? }
        };
        let owned = raw.get("callback_owns_strings").and_then(|v| v.as_bool()).unwrap_or(false);
        let cfg: ServiceConfig = serde_json::from_value(raw).map_err(|e| format!("invalid config: {e}"))?;
        let svc = Service::start(cfg).map_err(|e| e.to_string())?;
        if on_event.is_some() {
            svc.set_event_sink(Some(Arc::new(move |e: &ufs_api::Event| {
                if let Ok(j) = serde_json::to_string(e) {
                    invoke(on_event, user, &j, owned);
                }
            })));
        }
        Ok(Box::into_raw(Box::new(UfsHandle { svc, owned })))
    }));
    let r = r.unwrap_or_else(|_| Err("internal error while starting".into()));
    match r {
        Ok(h) => {
            LAST_ERROR.with(|e| *e.borrow_mut() = None);
            h
        }
        Err(msg) => {
            LAST_ERROR.with(|e| *e.borrow_mut() = Some(msg));
            ptr::null_mut()
        }
    }
}

/// Error message of the last failed [`ufs_init`] on this thread, or NULL. Free with [`ufs_free`].
#[unsafe(no_mangle)]
pub extern "C" fn ufs_last_error() -> *mut c_char {
    LAST_ERROR.with(|e| e.borrow().clone()).map(to_c).unwrap_or(ptr::null_mut())
}

/// Runs a command and returns the JSON response (never NULL unless out of memory).
/// The result must be freed with [`ufs_free`]. Blocks until the command finishes.
///
/// # Safety
/// `h` must come from [`ufs_init`] and not be shut down; `request_json` must be a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ufs_call(h: *mut UfsHandle, request_json: *const c_char) -> *mut c_char {
    if h.is_null() {
        return to_c(error_response("ufs_call: handle is NULL"));
    }
    let svc = unsafe { &(*h).svc };
    let out = match unsafe { from_c(request_json) } {
        Ok(req) => catch_unwind(AssertUnwindSafe(|| svc.call_json(req))).unwrap_or_else(|_| error_response("internal error")),
        Err(e) => error_response(&e),
    };
    to_c(out)
}

/// Runs a command on a background thread; `on_done(user_data, response_json)` is called once.
///
/// # Safety
/// As for [`ufs_call`]; `user_data` must stay valid until `on_done` is called.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ufs_call_async(h: *mut UfsHandle, request_json: *const c_char, on_done: UfsCallback, user_data: *mut c_void) {
    let user = UserPtr(user_data);
    if h.is_null() {
        invoke(on_done, user, &error_response("ufs_call_async: handle is NULL"), false);
        return;
    }
    let svc = unsafe { (*h).svc.clone() };
    let owned = unsafe { (*h).owned };
    let req = match unsafe { from_c(request_json) } {
        Ok(r) => r.to_string(),
        Err(e) => {
            invoke(on_done, user, &error_response(&e), owned);
            return;
        }
    };
    let spawned = std::thread::Builder::new().name("ufs-call".into()).spawn(move || {
        let user = user;
        let out = catch_unwind(AssertUnwindSafe(|| svc.call_json(&req))).unwrap_or_else(|_| error_response("internal error"));
        invoke(on_done, user, &out, owned);
    });
    if spawned.is_err() {
        invoke(on_done, user, &error_response("cannot start a thread"), owned);
    }
}

/// Frees a string returned by UFS. NULL is ignored.
///
/// # Safety
/// `s` must come from [`ufs_call`], [`ufs_last_error`] or an owned callback string, and not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ufs_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

/// Stops background synchronization, closes vaults and frees the handle.
/// Asynchronous calls still running finish normally.
///
/// # Safety
/// `h` must come from [`ufs_init`]; do not use it afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ufs_shutdown(h: *mut UfsHandle) {
    if h.is_null() {
        return;
    }
    let b = unsafe { Box::from_raw(h) };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        b.svc.set_event_sink(None);
        b.svc.shutdown();
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::mpsc;

    unsafe extern "C" fn collect(user: *mut c_void, json: *const c_char) {
        let tx = unsafe { &*(user as *const Mutex<mpsc::Sender<String>>) };
        let s = unsafe { CStr::from_ptr(json) }.to_str().unwrap().to_string();
        let _ = tx.lock().unwrap().send(s);
    }

    fn call(h: *mut UfsHandle, req: &str) -> serde_json::Value {
        let c = CString::new(req).unwrap();
        let r = unsafe { ufs_call(h, c.as_ptr()) };
        let v = serde_json::from_str(unsafe { CStr::from_ptr(r) }.to_str().unwrap()).unwrap();
        unsafe { ufs_free(r) };
        v
    }

    #[test]
    fn abi_roundtrip() {
        assert_eq!(unsafe { CStr::from_ptr(ufs_version()) }.to_str().unwrap(), env!("CARGO_PKG_VERSION"));
        let dir = std::env::temp_dir().join(format!("ufs-ffi-{:08x}", rand::random::<u32>()));
        let cfg = CString::new(serde_json::json!({ "data_dir": dir, "secret_store": "file" }).to_string()).unwrap();
        let (tx, rx) = mpsc::channel::<String>();
        let events = Box::leak(Box::new(Mutex::new(tx)));
        let h = unsafe { ufs_init(cfg.as_ptr(), Some(collect), events as *mut _ as *mut c_void) };
        assert!(!h.is_null());

        assert_eq!(call(h, r#"{"id":"x","cmd":"version"}"#)["result"]["protocol"], 1);
        let bad = call(h, "not json");
        assert_eq!(bad["error"]["code"], "bad_request");

        let storage = format!(r#"{{"type":"memory","name":"ffi-{:08x}"}}"#, rand::random::<u32>());
        let r = call(h, &format!(r#"{{"id":1,"cmd":"vault.create","args":{{"storage":{storage},"name":"V","password":"p","insecure_fast_kdf":true}}}}"#));
        assert_eq!(r["ok"], true, "{r}");
        assert!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap().contains("vault.opened"));

        let (dtx, drx) = mpsc::channel::<String>();
        let done = Box::leak(Box::new(Mutex::new(dtx)));
        let req = CString::new(r#"{"id":5,"cmd":"vault.list"}"#).unwrap();
        unsafe { ufs_call_async(h, req.as_ptr(), Some(collect), done as *mut _ as *mut c_void) };
        let resp: serde_json::Value = serde_json::from_str(&drx.recv_timeout(std::time::Duration::from_secs(10)).unwrap()).unwrap();
        assert_eq!(resp["id"], 5);
        assert_eq!(resp["result"].as_array().unwrap().len(), 1);

        unsafe { ufs_shutdown(h) };

        let bad_cfg = CString::new("{\"secret_store\": 5}").unwrap();
        assert!(unsafe { ufs_init(bad_cfg.as_ptr(), None, ptr::null_mut()) }.is_null());
        let e = ufs_last_error();
        assert!(unsafe { CStr::from_ptr(e) }.to_str().unwrap().contains("invalid config"));
        unsafe { ufs_free(e) };
    }
}

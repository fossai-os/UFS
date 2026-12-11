//! Small blocking HTTP layer shared by the cloud backends: retries, Retry-After, error mapping.

use crate::{BackendError, Result};
use std::cell::RefCell;
use std::io::Read;
use std::time::Duration;

type SendHook = Box<dyn FnMut(u64, u64)>;

thread_local! {
    static SEND_PROGRESS: RefCell<Option<SendHook>> = const { RefCell::new(None) };
}

/// Runs `f`; while it runs, `hook(sent, total)` is called as request bodies of this thread are
/// sent (bodies of 256 KiB and more). A retried request starts again from 0.
pub fn with_send_progress<T>(hook: impl FnMut(u64, u64) + 'static, f: impl FnOnce() -> T) -> T {
    let prev = SEND_PROGRESS.with(|p| p.replace(Some(Box::new(hook))));
    let r = f();
    SEND_PROGRESS.with(|p| *p.borrow_mut() = prev);
    r
}

/// Request body that reports how much of it has been sent.
struct Counting<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Read for Counting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(64 * 1024).min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        let (sent, total) = (self.pos as u64, self.data.len() as u64);
        SEND_PROGRESS.with(|p| {
            if let Some(h) = p.borrow_mut().as_mut() {
                h(sent, total);
            }
        });
        Ok(n)
    }
}

pub const USER_AGENT: &str = concat!("UFS/", env!("CARGO_PKG_VERSION"), " (+https://github.com/fossai-os/UFS)");

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn json(&self) -> Result<serde_json::Value> {
        serde_json::from_slice(&self.body).map_err(|e| BackendError::Other(format!("bad JSON from server: {e}")))
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Converts a non-success response into a typed error.
    pub fn error(&self, what: &str) -> BackendError {
        let body = self.text();
        let short: String = body.chars().take(300).collect();
        let msg = format!("{what}: HTTP {} {short}", self.status);
        match self.status {
            401 => BackendError::Auth(msg),
            403 if self.header("x-ratelimit-remaining") == Some("0") || body.contains("rate limit") => {
                BackendError::RateLimited { retry_after: self.retry_after() }
            }
            403 => BackendError::Auth(msg),
            404 | 410 => BackendError::NotFound(msg),
            409 | 412 | 422 => BackendError::Conflict(msg),
            413 => BackendError::TooLarge(msg),
            429 => BackendError::RateLimited { retry_after: self.retry_after() },
            507 => BackendError::Quota(msg),
            500..=599 => BackendError::Network(msg),
            _ => BackendError::Other(msg),
        }
    }

    pub fn retry_after(&self) -> Option<Duration> {
        if let Some(s) = self.header("retry-after").and_then(|v| v.trim().parse::<u64>().ok()) {
            return Some(Duration::from_secs(s));
        }
        // GitHub: x-ratelimit-reset = unix seconds
        let reset = self.header("x-ratelimit-reset")?.parse::<u64>().ok()?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        Some(Duration::from_secs(reset.saturating_sub(now) + 1))
    }
}

/// Blocking HTTP client. Redirects are not followed automatically (some providers redirect to
/// storage hosts that must not receive our Authorization header).
#[derive(Clone)]
pub struct Http {
    agent: ureq::Agent,
    retries: u32,
}

impl Default for Http {
    fn default() -> Self {
        Self::new()
    }
}

impl Http {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(300))
            .timeout_write(Duration::from_secs(300))
            .redirects(0)
            .user_agent(USER_AGENT)
            .build();
        Http { agent, retries: 3 }
    }

    /// Sends a request; transport errors, 5xx and 429 are retried with backoff.
    /// Any HTTP status is returned as a [`Response`] (the caller decides what is an error).
    pub fn send(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Response> {
        let mut attempt = 0;
        loop {
            let r = self.send_once(method, url, headers, body);
            let retry_in = match &r {
                Err(BackendError::Network(_)) => Some(Duration::from_millis(500 * 2u64.pow(attempt))),
                Ok(resp) if resp.status == 429 || resp.status >= 500 => {
                    Some(resp.retry_after().unwrap_or(Duration::from_millis(1000 * 2u64.pow(attempt))))
                }
                _ => None,
            };
            match retry_in {
                Some(d) if attempt < self.retries && d <= Duration::from_secs(60) => {
                    log::debug!("{method} {url}: retry in {d:?}");
                    std::thread::sleep(d);
                    attempt += 1;
                }
                _ => return r,
            }
        }
    }

    fn send_once(&self, method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Response> {
        let mut req = self.agent.request(method, url);
        for (k, v) in headers {
            req = req.set(k, v);
        }
        let watched = SEND_PROGRESS.with(|p| p.borrow().is_some());
        let res = match body {
            Some(b) if watched && b.len() >= 256 * 1024 => {
                req.set("Content-Length", &b.len().to_string()).send(Counting { data: b, pos: 0 })
            }
            Some(b) => req.send_bytes(b),
            None => req.call(),
        };
        let resp = match res {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(ureq::Error::Transport(t)) => return Err(BackendError::Network(format!("{method} {url}: {t}"))),
        };
        let status = resp.status();
        if std::env::var_os("UFS_DEBUG_HTTP").is_some() {
            eprintln!("[http] {method} {url} -> {status}");
        }
        let headers = resp.headers_names().into_iter().filter_map(|n| resp.header(&n).map(|v| (n.clone(), v.to_string()))).collect();
        let mut body = Vec::new();
        resp.into_reader().read_to_end(&mut body).map_err(|e| BackendError::Network(format!("{method} {url}: reading body: {e}")))?;
        Ok(Response { status, headers, body })
    }
}

/// Percent-encodes one path segment (RFC 3986 unreserved characters stay as they are).
pub fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Percent-encodes a `/`-separated path, keeping the slashes.
pub fn encode_path(p: &str) -> String {
    p.split('/').map(encode_segment).collect::<Vec<_>>().join("/")
}

/// Decodes `%XX` escapes.
pub fn decode_percent(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn basic_auth(user: &str, password: &str) -> String {
    use base64::Engine;
    format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding() {
        assert_eq!(encode_path("UFS/devices/ab/head"), "UFS/devices/ab/head");
        assert_eq!(encode_segment("Рабочий стол"), "%D0%A0%D0%B0%D0%B1%D0%BE%D1%87%D0%B8%D0%B9%20%D1%81%D1%82%D0%BE%D0%BB");
        assert_eq!(decode_percent(&encode_segment("Рабочий стол #1")), "Рабочий стол #1");
        assert_eq!(decode_percent("a%2"), "a%2");
        assert_eq!(basic_auth("u", "p"), "Basic dTpw");
    }

    #[test]
    fn error_mapping() {
        let r = |status, headers: Vec<(&str, &str)>| Response {
            status,
            headers: headers.into_iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            body: vec![],
        };
        assert!(matches!(r(401, vec![]).error("x"), BackendError::Auth(_)));
        assert!(matches!(r(403, vec![("X-RateLimit-Remaining", "0")]).error("x"), BackendError::RateLimited { .. }));
        assert!(matches!(r(404, vec![]).error("x"), BackendError::NotFound(_)));
        assert!(matches!(r(507, vec![]).error("x"), BackendError::Quota(_)));
        assert_eq!(r(429, vec![("Retry-After", "7")]).retry_after(), Some(Duration::from_secs(7)));
    }
}

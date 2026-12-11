//! OAuth 2.0 access tokens with automatic refresh (Яндекс, Google; later GitLab/Bitbucket OAuth).

use crate::http::Http;
use crate::{BackendError, Result};
use std::sync::{Arc, Mutex};

/// Called with (access_token, refresh_token) after a refresh, so the client can store them
/// in the OS keychain.
pub type TokenSink = Arc<dyn Fn(&str, &str) + Send + Sync>;

#[derive(Clone)]
pub struct OAuthToken {
    inner: Arc<Mutex<Tokens>>,
    token_url: String,
    client_id: String,
    client_secret: Option<String>,
    sink: Option<TokenSink>,
}

struct Tokens {
    access: String,
    refresh: Option<String>,
}

impl OAuthToken {
    /// `token_url`: `https://oauth.yandex.ru/token` or `https://oauth2.googleapis.com/token`.
    pub fn new(access: &str, refresh: Option<&str>, token_url: &str, client_id: &str, client_secret: Option<&str>) -> Self {
        OAuthToken {
            inner: Arc::new(Mutex::new(Tokens { access: access.into(), refresh: refresh.map(String::from) })),
            token_url: token_url.into(),
            client_id: client_id.into(),
            client_secret: client_secret.map(String::from),
            sink: None,
        }
    }

    /// A fixed token without refresh (e.g. a Яндекс debug token, tests).
    pub fn fixed(access: &str) -> Self {
        Self::new(access, None, "", "", None)
    }

    pub fn on_refresh(mut self, sink: TokenSink) -> Self {
        self.sink = Some(sink);
        self
    }

    pub fn access(&self) -> String {
        self.inner.lock().unwrap().access.clone()
    }

    pub fn can_refresh(&self) -> bool {
        self.inner.lock().unwrap().refresh.is_some() && !self.token_url.is_empty()
    }

    /// Exchanges the refresh token for a new access token.
    pub fn refresh(&self, http: &Http) -> Result<()> {
        let refresh = self.inner.lock().unwrap().refresh.clone().ok_or_else(|| BackendError::Auth("access expired and there is no refresh token: sign in again".into()))?;
        let mut form = format!("grant_type=refresh_token&refresh_token={}&client_id={}", form_enc(&refresh), form_enc(&self.client_id));
        if let Some(s) = &self.client_secret {
            form.push_str(&format!("&client_secret={}", form_enc(s)));
        }
        let r = http.send("POST", &self.token_url, &[("Content-Type", "application/x-www-form-urlencoded")], Some(form.as_bytes()))?;
        if !r.ok() {
            return Err(BackendError::Auth(format!("token refresh failed: HTTP {} {}", r.status, r.text())));
        }
        let v = r.json()?;
        let access = v["access_token"].as_str().ok_or_else(|| BackendError::Auth("no access_token in refresh answer".into()))?.to_string();
        let new_refresh = v["refresh_token"].as_str().map(String::from).unwrap_or(refresh);
        {
            let mut t = self.inner.lock().unwrap();
            t.access = access.clone();
            t.refresh = Some(new_refresh.clone());
        }
        if let Some(s) = &self.sink {
            s(&access, &new_refresh);
        }
        Ok(())
    }
}

pub fn form_enc(s: &str) -> String {
    crate::http::encode_segment(s)
}

// ---------------------------------------------------------------------------------------------
// Signing in on this device: the user confirms a short code in any browser
// ---------------------------------------------------------------------------------------------

/// The UFS application at oauth.yandex.ru. It may only use its own folder on the Disk
/// ("Приложения/UFS - Unattended File Sync") and read the Disk size. A desktop program cannot
/// keep a secret; Yandex still requires one for token requests, so it is public here (access is
/// only ever granted by the user confirming the sign-in in their browser).
pub const YANDEX_CLIENT_ID: &str = "9a1daa8423ee4d43a063c7792c286e11";
pub const YANDEX_CLIENT_SECRET: &str = "4b22da0766eb41f9b786c006ff1815d9";
pub const YANDEX_TOKEN_URL: &str = "https://oauth.yandex.ru/token";

/// What to show the user: open `verification_url` and enter `user_code`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    /// Seconds between polls.
    pub interval: u64,
    /// Seconds until the code expires.
    pub expires_in: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DevicePoll {
    /// The user has not confirmed yet: poll again after `interval`.
    Pending,
    Done { access_token: String, refresh_token: Option<String> },
}

/// Starts signing in to Yandex Disk. `device_id`: 6–50 ASCII characters, stable for this computer.
pub fn yandex_device_start(device_id: &str, device_name: &str) -> Result<DeviceCode> {
    let form = format!(
        "client_id={}&device_id={}&device_name={}",
        form_enc(YANDEX_CLIENT_ID),
        form_enc(device_id),
        form_enc(&device_name.chars().take(100).collect::<String>())
    );
    let r = Http::new().send("POST", "https://oauth.yandex.ru/device/code", &[("Content-Type", "application/x-www-form-urlencoded")], Some(form.as_bytes()))?;
    if !r.ok() {
        return Err(r.error("Yandex sign-in"));
    }
    let v = r.json()?;
    let s = |k: &str| v[k].as_str().map(String::from).ok_or_else(|| BackendError::Other(format!("Yandex sign-in: no {k} in the answer")));
    Ok(DeviceCode {
        device_code: s("device_code")?,
        user_code: s("user_code")?,
        verification_url: s("verification_url")?,
        interval: v["interval"].as_u64().unwrap_or(5).max(1),
        expires_in: v["expires_in"].as_u64().unwrap_or(300),
    })
}

/// Asks whether the user has confirmed the code.
pub fn yandex_device_poll(device_code: &str) -> Result<DevicePoll> {
    let form = format!(
        "grant_type=device_code&code={}&client_id={}&client_secret={}",
        form_enc(device_code),
        form_enc(YANDEX_CLIENT_ID),
        form_enc(YANDEX_CLIENT_SECRET)
    );
    let r = Http::new().send("POST", YANDEX_TOKEN_URL, &[("Content-Type", "application/x-www-form-urlencoded")], Some(form.as_bytes()))?;
    let v = r.json().unwrap_or_default();
    if r.ok() {
        let access = v["access_token"].as_str().ok_or_else(|| BackendError::Auth("no access_token in the answer".into()))?;
        return Ok(DevicePoll::Done { access_token: access.into(), refresh_token: v["refresh_token"].as_str().map(String::from) });
    }
    match v["error"].as_str().unwrap_or_default() {
        "authorization_pending" | "slow_down" => Ok(DevicePoll::Pending),
        "invalid_grant" | "expired_token" | "access_denied" => {
            Err(BackendError::Auth("the sign-in code expired or was declined: start signing in again".into()))
        }
        _ => Err(r.error("Yandex sign-in")),
    }
}

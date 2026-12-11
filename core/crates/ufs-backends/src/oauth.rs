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

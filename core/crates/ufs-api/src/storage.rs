//! Storage descriptions as the user (or a client) enters them, and how they become backends.
//!
//! A [`StorageSpec`] contains secrets (passwords, tokens); the service keeps it in the secret
//! store (OS keychain), never in plain configuration files.

use crate::protocol::ApiResult;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use ufs_backends::oauth::TokenSink;
use ufs_backends::{
    Backend, GDriveBackend, GDriveConfig, GitAuth, GitBackend, GitConfig, GitHubBackend, GitHubConfig, LocalFolderBackend, MemoryBackend,
    OAuthToken, SvnBackend, SvnConfig, WebDavBackend, WebDavConfig, WebDavFlavor, YandexConfig, YandexDiskBackend,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DavFlavor {
    #[default]
    Generic,
    Nextcloud,
    Owncloud,
    MailRu,
    Yandex,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GitAuthSpec {
    None,
    Password { user: String, password: String },
    SshKey { user: String, private_key: PathBuf, #[serde(default)] passphrase: Option<String> },
    SshAgent { user: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OAuthSpec {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
}

fn default_branch() -> String {
    "ufs".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum StorageSpec {
    /// In-process storage that lives while the program runs. For tests and SDK examples.
    Memory { name: String },
    /// A folder: USB stick, network share, a folder synchronized by another program.
    Local { path: PathBuf },
    /// Nextcloud, ownCloud, Mail.ru Cloud, Yandex Disk WebDAV, any WebDAV server.
    Webdav {
        url: String,
        user: String,
        password: String,
        #[serde(default)]
        flavor: DavFlavor,
    },
    /// github.com (or GitHub Enterprise) through the REST API.
    Github {
        owner: String,
        repo: String,
        token: String,
        #[serde(default = "default_branch")]
        branch: String,
        #[serde(default)]
        api: Option<String>,
        #[serde(default)]
        uploads: Option<String>,
        #[serde(default)]
        releases_after: Option<u64>,
        #[serde(default)]
        packs_in_releases: bool,
        /// Create the (private) repository if it does not exist.
        #[serde(default)]
        create_repo: bool,
    },
    /// Any git server: GitLab (own or gitlab.com), Gitea, Forgejo, Gogs, Bitbucket, ssh.
    Git {
        url: String,
        #[serde(default = "default_branch")]
        branch: String,
        auth: GitAuthSpec,
        /// `gitlab`, `gitea`, `forgejo`, `gogs`, `bitbucket` or `git` (only changes messages and limits).
        #[serde(default)]
        provider: Option<String>,
    },
    /// Subversion repository folder.
    Svn {
        url: String,
        #[serde(default)]
        user: Option<String>,
        #[serde(default)]
        password: Option<String>,
        #[serde(default)]
        tools_dir: Option<PathBuf>,
        #[serde(default)]
        trust_unknown_ca: bool,
    },
    /// Yandex Disk REST API (application folder by default).
    Yandex {
        #[serde(default)]
        root: Option<String>,
        #[serde(flatten)]
        oauth: OAuthSpec,
    },
    /// Google Drive (access only to files created by UFS).
    Gdrive {
        #[serde(default)]
        folder_name: Option<String>,
        #[serde(flatten)]
        oauth: OAuthSpec,
    },
}

const MB: u64 = 1024 * 1024;

fn memory_registry() -> &'static Mutex<HashMap<String, Arc<MemoryBackend>>> {
    static R: OnceLock<Mutex<HashMap<String, Arc<MemoryBackend>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

impl StorageSpec {
    pub fn kind(&self) -> &'static str {
        match self {
            StorageSpec::Memory { .. } => "memory",
            StorageSpec::Local { .. } => "local",
            StorageSpec::Webdav { .. } => "webdav",
            StorageSpec::Github { .. } => "github",
            StorageSpec::Git { .. } => "git",
            StorageSpec::Svn { .. } => "svn",
            StorageSpec::Yandex { .. } => "yandex",
            StorageSpec::Gdrive { .. } => "gdrive",
        }
    }

    /// The same description without secrets, safe to show and to log.
    pub fn redacted(&self) -> StorageSpec {
        let hide = |s: &str| if s.is_empty() { String::new() } else { "***".to_string() };
        let mut s = self.clone();
        match &mut s {
            StorageSpec::Webdav { password, .. } => *password = hide(password),
            StorageSpec::Github { token, .. } => *token = hide(token),
            StorageSpec::Git { auth, .. } => match auth {
                GitAuthSpec::Password { password, .. } => *password = hide(password),
                GitAuthSpec::SshKey { passphrase, .. } => *passphrase = passphrase.as_ref().map(|p| hide(p)),
                _ => {}
            },
            StorageSpec::Svn { password, .. } => *password = password.as_ref().map(|p| hide(p)),
            StorageSpec::Yandex { oauth, .. } | StorageSpec::Gdrive { oauth, .. } => {
                oauth.access_token = hide(&oauth.access_token);
                oauth.refresh_token = oauth.refresh_token.as_ref().map(|p| hide(p));
                oauth.client_secret = oauth.client_secret.as_ref().map(|p| hide(p));
            }
            _ => {}
        }
        s
    }

    /// Replaces OAuth tokens after a refresh (so the new ones can be saved).
    pub fn set_tokens(&mut self, access: &str, refresh: &str) {
        if let StorageSpec::Yandex { oauth, .. } | StorageSpec::Gdrive { oauth, .. } = self {
            oauth.access_token = access.to_string();
            if !refresh.is_empty() {
                oauth.refresh_token = Some(refresh.to_string());
            }
        }
    }

    /// Creates the backend. `cache_dir` holds local mirrors/temporary files; `on_tokens` is called
    /// when OAuth tokens were refreshed.
    pub fn open(&self, cache_dir: &Path, on_tokens: Option<TokenSink>) -> ApiResult<Arc<dyn Backend>> {
        let oauth = |o: &OAuthSpec, token_url: &str| {
            let t = match (&o.refresh_token, &o.client_id) {
                (Some(r), Some(id)) => OAuthToken::new(&o.access_token, Some(r), token_url, id, o.client_secret.as_deref()),
                _ => OAuthToken::fixed(&o.access_token),
            };
            match &on_tokens {
                Some(s) => t.on_refresh(s.clone()),
                None => t,
            }
        };
        Ok(match self {
            StorageSpec::Memory { name } => {
                let mut r = memory_registry().lock().unwrap();
                r.entry(name.clone()).or_insert_with(|| Arc::new(MemoryBackend::new())).clone() as Arc<dyn Backend>
            }
            StorageSpec::Local { path } => Arc::new(LocalFolderBackend::new(path.clone())?),
            StorageSpec::Webdav { url, user, password, flavor } => {
                let flavor = match flavor {
                    DavFlavor::Generic => WebDavFlavor::Generic,
                    DavFlavor::Nextcloud | DavFlavor::Owncloud => WebDavFlavor::Nextcloud,
                    DavFlavor::MailRu => WebDavFlavor::MailRu,
                    DavFlavor::Yandex => WebDavFlavor::YandexWebDav,
                };
                let b = WebDavBackend::new(WebDavConfig { url: url.clone(), user: user.clone(), password: password.clone(), flavor });
                b.ensure_root()?;
                Arc::new(b)
            }
            StorageSpec::Github { owner, repo, token, branch, api, uploads, releases_after, packs_in_releases, create_repo } => {
                let mut c = GitHubConfig::new(owner, repo, token);
                c.branch = branch.clone();
                if let Some(a) = api {
                    c.api = a.trim_end_matches('/').to_string();
                }
                if let Some(u) = uploads {
                    c.uploads = u.trim_end_matches('/').to_string();
                }
                if let Some(r) = releases_after {
                    c.releases_after = *r;
                }
                c.packs_in_releases = *packs_in_releases;
                if *create_repo {
                    // Fails harmlessly when the repository already exists.
                    if let Err(e) = GitHubBackend::create_repository(&c, "UFS vault (encrypted)") {
                        log::info!("create repository {owner}/{repo}: {e}");
                    }
                }
                Arc::new(GitHubBackend::new(c))
            }
            StorageSpec::Git { url, branch, auth, provider } => {
                let auth = match auth {
                    GitAuthSpec::None => GitAuth::None,
                    GitAuthSpec::Password { user, password } => GitAuth::UserPassword { user: user.clone(), password: password.clone() },
                    GitAuthSpec::SshKey { user, private_key, passphrase } => {
                        GitAuth::SshKey { user: user.clone(), private_key: private_key.clone(), passphrase: passphrase.clone() }
                    }
                    GitAuthSpec::SshAgent { user } => GitAuth::SshAgent { user: user.clone() },
                };
                let mut c = GitConfig::new(url, auth, cache_dir.join("git"));
                c.branch = branch.clone();
                let (label, soft, hard): (&'static str, Option<u64>, Option<u64>) = match provider.as_deref().unwrap_or("git") {
                    "gitlab" => ("gitlab", Some(5 * 1024 * MB), Some(10 * 1024 * MB)),
                    "bitbucket" => ("bitbucket", Some(2 * 1024 * MB), Some(4 * 1024 * MB)),
                    "gitea" => ("gitea", None, None),
                    "forgejo" => ("forgejo", None, None),
                    "gogs" => ("gogs", None, None),
                    _ => ("git", None, None),
                };
                c.label = label;
                c.soft_limit = soft;
                c.hard_limit = hard;
                Arc::new(GitBackend::new(c)?)
            }
            StorageSpec::Svn { url, user, password, tools_dir, trust_unknown_ca } => {
                let mut c = SvnConfig::new(url, cache_dir.join("svn"));
                c.user = user.clone();
                c.password = password.clone();
                c.tools_dir = tools_dir.clone();
                c.trust_unknown_ca = *trust_unknown_ca;
                Arc::new(SvnBackend::new(c)?)
            }
            StorageSpec::Yandex { root, oauth: o } => Arc::new(YandexDiskBackend::new(YandexConfig {
                root: root.clone().unwrap_or_else(|| "app:/".into()),
                token: oauth(o, "https://oauth.yandex.ru/token"),
            })),
            StorageSpec::Gdrive { folder_name, oauth: o } => Arc::new(GDriveBackend::new(GDriveConfig {
                folder_name: folder_name.clone().unwrap_or_else(|| "UFS".into()),
                token: oauth(o, "https://oauth2.googleapis.com/token"),
            })),
        })
    }
}

/// Forgets an in-process memory storage (tests).
pub fn drop_memory_storage(name: &str) {
    memory_registry().lock().unwrap().remove(name);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_forms() {
        let s: StorageSpec = serde_json::from_str(r#"{"type":"webdav","url":"https://x/dav","user":"u","password":"p","flavor":"nextcloud"}"#).unwrap();
        assert_eq!(s.kind(), "webdav");
        let r = serde_json::to_value(s.redacted()).unwrap();
        assert_eq!(r["password"], "***");
        let g: StorageSpec =
            serde_json::from_str(r#"{"type":"git","url":"https://gitlab.com/me/v.git","auth":{"type":"password","user":"oauth2","password":"t"},"provider":"gitlab"}"#)
                .unwrap();
        assert!(matches!(g, StorageSpec::Git { ref branch, .. } if branch == "ufs"));
        let mut y: StorageSpec = serde_json::from_str(r#"{"type":"yandex","access_token":"a","refresh_token":"r","client_id":"c"}"#).unwrap();
        y.set_tokens("a2", "r2");
        assert!(matches!(y, StorageSpec::Yandex { ref oauth, .. } if oauth.access_token == "a2" && oauth.refresh_token.as_deref() == Some("r2")));
    }
}

"""Storage descriptions for ``Client.create_vault`` / ``Client.open_vault`` (see docs/api.md)."""

from __future__ import annotations

from typing import Optional


def _clean(d: dict) -> dict:
    return {k: v for k, v in d.items() if v is not None}


def local(path: str) -> dict:
    """A folder: USB stick, network share."""
    return {"type": "local", "path": str(path)}


def webdav(url: str, user: str, password: str, flavor: str = "generic") -> dict:
    """flavor: generic, nextcloud, owncloud, mail_ru, yandex."""
    return {"type": "webdav", "url": url, "user": user, "password": password, "flavor": flavor}


def github(owner: str, repo: str, token: str, create_repo: bool = True) -> dict:
    return {"type": "github", "owner": owner, "repo": repo, "token": token, "create_repo": create_repo}


def git(url: str, user: str = "git", password: Optional[str] = None, provider: str = "git",
        ssh_key: Optional[str] = None) -> dict:
    """provider: gitlab, gitea, forgejo, gogs, bitbucket, git. Give ``password`` (token) or ``ssh_key``."""
    if ssh_key:
        auth = {"type": "ssh_key", "user": user, "private_key": str(ssh_key)}
    elif password:
        auth = {"type": "password", "user": user, "password": password}
    else:
        auth = {"type": "none"}
    return {"type": "git", "url": url, "provider": provider, "auth": auth}


def git_ssh(url: str, user: str, private_key_path: str, provider: str = "git") -> dict:
    """Git over SSH with a private key file. provider: gitlab, gitea, forgejo, gogs, bitbucket, git."""
    return {"type": "git", "url": url, "provider": provider,
            "auth": {"type": "ssh_key", "user": user, "private_key": str(private_key_path)}}


def svn(url: str, user: Optional[str] = None, password: Optional[str] = None) -> dict:
    return _clean({"type": "svn", "url": url, "user": user, "password": password})


def yandex(access_token: str, refresh_token: Optional[str] = None, client_id: Optional[str] = None) -> dict:
    return _clean({"type": "yandex", "access_token": access_token, "refresh_token": refresh_token, "client_id": client_id})


def gdrive(access_token: str, refresh_token: Optional[str] = None, client_id: Optional[str] = None,
           client_secret: Optional[str] = None) -> dict:
    return _clean({"type": "gdrive", "access_token": access_token, "refresh_token": refresh_token,
                   "client_id": client_id, "client_secret": client_secret})


google_drive = gdrive


def memory(name: str) -> dict:
    """In-process storage for tests and examples."""
    return {"type": "memory", "name": name}

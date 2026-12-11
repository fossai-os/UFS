"""UFS (Unattended File Sync) for Python.

Encrypted folder synchronization through GitHub, GitLab, WebDAV (Nextcloud, Mail.ru),
Yandex Disk, Google Drive, SVN and other storages. This package talks to the UFS core
library (``ufs.dll`` / ``libufs.so`` / ``libufs.dylib``) through its C interface.

    import ufs
    with ufs.Client(start_sync=True) as u:
        v = u.create_vault(ufs.storage.webdav(url, user, app_password), "Home", password)
        print("Write down:", v["recovery_phrase"])
        u.add_folder(v["vault"], known="desktop")

All commands are listed in docs/api.md; ``Client.call(cmd, **args)`` runs any of them.
"""

from __future__ import annotations

import ctypes
import itertools
import json
import os
import sys
import threading
from pathlib import Path
from typing import Any, Callable, Optional

from . import storage

__all__ = ["Client", "UfsError", "Event", "storage", "native_version"]
__version__ = "0.1.0"

_CALLBACK = ctypes.CFUNCTYPE(None, ctypes.c_void_p, ctypes.c_char_p)


class UfsError(Exception):
    """Error reported by UFS; ``code`` is stable (see docs/api.md)."""

    def __init__(self, code: str, message: str):
        super().__init__(f"{code}: {message}")
        self.code = code
        self.message = message


class Event(dict):
    """Background event: ``name`` (``sync.finished``…), ``vault`` and ``data``."""

    @property
    def name(self) -> str:
        return self["event"]

    @property
    def vault(self) -> Optional[str]:
        return self.get("vault")

    @property
    def data(self) -> Any:
        return self.get("data")


def _library_names() -> list[str]:
    if sys.platform == "win32":
        return ["ufs.dll"]
    if sys.platform == "darwin":
        return ["libufs.dylib"]
    return ["libufs.so"]


_lib = None
_lib_lock = threading.Lock()


def _load():
    global _lib
    with _lib_lock:
        if _lib is not None:
            return _lib
        candidates = []
        if os.environ.get("UFS_LIB"):
            candidates.append(os.environ["UFS_LIB"])
        here = Path(__file__).parent
        for n in _library_names():
            candidates += [str(here / "native" / n), n]
        last = None
        for c in candidates:
            try:
                lib = ctypes.CDLL(c)
                break
            except OSError as e:
                last = e
        else:
            raise OSError(f"UFS core library not found (set UFS_LIB): {last}")
        lib.ufs_version.restype = ctypes.c_char_p
        lib.ufs_init.restype = ctypes.c_void_p
        lib.ufs_init.argtypes = [ctypes.c_char_p, _CALLBACK, ctypes.c_void_p]
        lib.ufs_last_error.restype = ctypes.c_void_p
        lib.ufs_call.restype = ctypes.c_void_p
        lib.ufs_call.argtypes = [ctypes.c_void_p, ctypes.c_char_p]
        lib.ufs_call_async.argtypes = [ctypes.c_void_p, ctypes.c_char_p, _CALLBACK, ctypes.c_void_p]
        lib.ufs_free.argtypes = [ctypes.c_void_p]
        lib.ufs_shutdown.argtypes = [ctypes.c_void_p]
        _lib = lib
        return lib


def _take(lib, ptr) -> Optional[str]:
    if not ptr:
        return None
    try:
        return ctypes.string_at(ptr).decode("utf-8")
    finally:
        lib.ufs_free(ptr)


def native_version() -> str:
    return _load().ufs_version().decode()


def _one_secret(password: Optional[str], recovery_phrase: Optional[str]) -> None:
    if (password is None) == (recovery_phrase is None):
        raise ValueError("give exactly one of password / recovery_phrase")


class Client:
    """UFS running inside this process. Thread-safe; close it (or use ``with``) to stop."""

    def __init__(
        self,
        data_dir: Optional[str] = None,
        secret_store: Optional[str] = None,
        device_name: Optional[str] = None,
        lang: Optional[str] = None,
        start_sync: bool = False,
        on_event: Optional[Callable[[Event], None]] = None,
    ):
        self._lib = _load()
        self._ids = itertools.count(1)
        self._handlers: list[Callable[[Event], None]] = [on_event] if on_event else []
        self._handlers_lock = threading.Lock()
        self._h = None
        cfg = {k: v for k, v in dict(
            data_dir=str(data_dir) if data_dir else None,
            secret_store=secret_store, device_name=device_name, lang=lang,
        ).items() if v is not None}
        cfg["start_sync"] = start_sync
        # Callbacks must live as long as the handle.
        self._event_cb = _CALLBACK(self._on_event)
        self._done_cb = _CALLBACK(self._on_done)
        self._pending: dict[int, tuple[threading.Event, list]] = {}
        self._pending_ids = itertools.count(1)
        h = self._lib.ufs_init(json.dumps(cfg).encode(), self._event_cb, None)
        if not h:
            raise UfsError("init_failed", _take(self._lib, self._lib.ufs_last_error()) or "UFS failed to start")
        self._h = h

    # -- events -------------------------------------------------------------------------------

    def on_event(self, handler: Callable[[Event], None]) -> Callable[[Event], None]:
        """Adds an event handler and returns it (usable as a decorator).

        Handlers run on a UFS background thread; remove one with :meth:`remove_event_handler`.
        """
        with self._handlers_lock:
            self._handlers.append(handler)
        return handler

    def remove_event_handler(self, handler: Callable[[Event], None]) -> bool:
        """Removes a handler added by :meth:`on_event` (or the constructor). ``False`` if it was not there."""
        with self._handlers_lock:
            try:
                self._handlers.remove(handler)
                return True
            except ValueError:
                return False

    def _on_event(self, _user, raw):
        try:
            ev = Event(json.loads(raw.decode("utf-8")))
            with self._handlers_lock:
                handlers = list(self._handlers)
        except Exception:  # never propagate into native code
            return
        for h in handlers:
            try:
                h(ev)
            except Exception:  # one failing handler must not hide the event from the others
                pass

    def _on_done(self, user, raw):
        slot = self._pending.pop(user or 0, None)
        if slot:
            slot[1].append(raw.decode("utf-8"))
            slot[0].set()

    # -- commands -----------------------------------------------------------------------------

    def _request(self, cmd: str, args: dict) -> bytes:
        args = {k: v for k, v in args.items() if v is not None}
        return json.dumps({"id": next(self._ids), "cmd": cmd, "args": args}, ensure_ascii=False).encode("utf-8")

    @staticmethod
    def _unwrap(text: str) -> Any:
        r = json.loads(text)
        if r.get("ok"):
            return r.get("result")
        e = r.get("error") or {}
        raise UfsError(e.get("code", "internal"), e.get("message", text))

    def call(self, cmd: str, **args) -> Any:
        """Runs any command from docs/api.md; ``None`` arguments are omitted."""
        if not self._h:
            raise UfsError("closed", "client is closed")
        return self._unwrap(_take(self._lib, self._lib.ufs_call(self._h, self._request(cmd, args))))

    def call_in_background(self, cmd: str, **args) -> Callable[[Optional[float]], Any]:
        """Starts a command without blocking; returns ``wait(timeout)`` that gives the result."""
        if not self._h:
            raise UfsError("closed", "client is closed")
        key = next(self._pending_ids)
        done, box = threading.Event(), []
        self._pending[key] = (done, box)
        self._lib.ufs_call_async(self._h, self._request(cmd, args), self._done_cb, ctypes.c_void_p(key))

        def wait(timeout: Optional[float] = None) -> Any:
            if not done.wait(timeout):
                raise TimeoutError(cmd)
            return self._unwrap(box[0])

        return wait

    # -- convenience (one method per command of docs/api.md) ----------------------------------

    def version(self) -> dict:
        """``{version, protocol, format}``."""
        return self.call("version")

    # vaults

    def create_vault(self, storage: dict, name: str, password: str, device_name: Optional[str] = None) -> dict:
        """Returns ``{"vault", "recovery_phrase"}`` — show the 24 words and ask to write them down."""
        return self.call("vault.create", storage=storage, name=name, password=password, device_name=device_name)

    def open_vault(self, storage: dict, password: Optional[str] = None, recovery_phrase: Optional[str] = None,
                   device_name: Optional[str] = None) -> str:
        """Connects an existing vault (second computer). Give exactly one of ``password`` / ``recovery_phrase``.
        Returns the vault id."""
        _one_secret(password, recovery_phrase)
        return self.call("vault.open", storage=storage, password=password, recovery_phrase=recovery_phrase,
                         device_name=device_name)["vault"]

    def unlock_vault(self, vault: str, password: Optional[str] = None, recovery_phrase: Optional[str] = None) -> None:
        """Unlocks a vault whose key was lost on this computer. Exactly one of ``password`` / ``recovery_phrase``."""
        _one_secret(password, recovery_phrase)
        self.call("vault.unlock", vault=vault, password=password, recovery_phrase=recovery_phrase)

    def vaults(self) -> list:
        return self.call("vault.list")

    def get_vault(self, vault: str) -> dict:
        """One element of :meth:`vaults`."""
        return self.call("vault.get", vault=vault)

    def set_storage(self, vault: str, storage: dict) -> None:
        """New access data (token, app password, moved server). Kept only if they open the same vault."""
        self.call("vault.set_storage", vault=vault, storage=storage)

    def forget_vault(self, vault: str) -> None:
        """Disconnects this computer; data in the storage is not touched."""
        self.call("vault.forget", vault=vault)

    def change_password(self, vault: str, new_password: str) -> None:
        self.call("vault.change_password", vault=vault, new_password=new_password)

    def renew_recovery_phrase(self, vault: str) -> str:
        """Returns the new 24-word phrase; the old one stops working."""
        return self.call("vault.renew_recovery", vault=vault)["recovery_phrase"]

    def devices(self, vault: str) -> list:
        """``[{device, name, last_seen_ms, this_computer}]``."""
        return self.call("vault.devices", vault=vault)

    def capacity(self, vault: str) -> dict:
        return self.call("vault.capacity", vault=vault)

    def test_storage(self, storage: dict) -> dict:
        """``{kind, location, has_vault, capacity}`` — check access before creating a vault."""
        return self.call("storage.test", storage=storage)

    # folders

    def known_folders(self) -> list:
        """``[{known, name, path}]``: desktop, documents, downloads, pictures, music, videos."""
        return self.call("known_folders.list")

    def folders(self, vault: str) -> list:
        return self.call("folder.list", vault=vault)

    def add_folder(self, vault: str, local_path: Optional[str] = None, known: Optional[str] = None,
                   name: Optional[str] = None, settings: Optional[dict] = None) -> str:
        """``known``: desktop, documents, downloads, pictures, music, videos. Returns the folder id."""
        return self.call("folder.add", vault=vault, local_path=str(local_path) if local_path else None,
                         known=known, name=name, settings=settings)["folder"]

    def add_known_folder(self, vault: str, known: str, name: Optional[str] = None) -> str:
        """``known``: desktop, documents, downloads, pictures, music, videos. Returns the folder id."""
        return self.call("folder.add", vault=vault, known=known, name=name)["folder"]

    def connect_folder(self, vault: str, folder: str, local_path: Optional[str] = None) -> Optional[str]:
        """Returns a question id when the local folder already has files, otherwise ``None``."""
        r = self.call("folder.connect", vault=vault, folder=folder, local_path=str(local_path) if local_path else None)
        return r.get("question") if r.get("result") == "needs_answer" else None

    def disconnect_folder(self, vault: str, folder: str) -> None:
        """Stops syncing the folder on this computer; local files stay."""
        self.call("folder.disconnect", vault=vault, folder=folder)

    def pause_folder(self, vault: str, folder: str, paused: bool = True) -> None:
        self.call("folder.pause", vault=vault, folder=folder, paused=paused)

    def set_folder_settings(self, vault: str, folder: str, settings: dict) -> None:
        """``settings``: direction, ignore, default_ignores, developer_ignores, max_file_size, exclude_shortcuts."""
        self.call("folder.settings", vault=vault, folder=folder, settings=settings)

    # sync and settings

    def sync_now(self, vault: Optional[str] = None) -> dict:
        """``{"<vault>": {ok, report | error}}``."""
        return self.call("sync.now", vault=vault)

    def start_sync(self) -> None:
        self.call("sync.start")

    def stop_sync(self) -> None:
        self.call("sync.stop")

    def sync_status(self) -> dict:
        """``{running, paused, vaults}``."""
        return self.call("sync.status")

    def settings(self) -> dict:
        return self.call("settings.get")

    def set_settings(self, changes: Optional[dict] = None, **fields) -> dict:
        """``set_settings({"poll_normal_s": 60})`` or ``set_settings(poll_normal_s=60)``; returns the new settings."""
        return self.call("settings.set", **{**(changes or {}), **fields})

    # questions

    def questions(self, vault: Optional[str] = None) -> list:
        return self.call("questions.list", vault=vault)

    def answer(self, vault: str, question: str, choice: str, apply_to_similar: bool = False) -> dict:
        return self.call("questions.answer", vault=vault, question=question, choice=choice,
                         apply_to_similar=apply_to_similar)

    # history

    def history(self, vault: str, folder: Optional[str] = None, path: Optional[str] = None) -> list:
        """``[{id, folder, path, reason, time_ms, size}]``."""
        return self.call("history.list", vault=vault, folder=folder, path=path)

    def restore(self, vault: str, version_id: int) -> str:
        """Restores a version (``id`` from :meth:`history`) into its folder and returns the restored path.
        If the original name is taken, the copy is saved next to it under a new name."""
        return self.call("history.restore", vault=vault, id=version_id)["path"]

    # -- lifetime -----------------------------------------------------------------------------

    def close(self) -> None:
        h, self._h = self._h, None
        if h:
            self._lib.ufs_shutdown(h)

    def __enter__(self) -> "Client":
        return self

    def __exit__(self, *exc) -> None:
        self.close()

    def __del__(self):
        try:
            self.close()
        except Exception:
            pass

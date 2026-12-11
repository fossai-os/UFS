"""Where commands go: a running ufs-agent (HTTP on 127.0.0.1) or the UFS core inside this process."""

from __future__ import annotations

import json
import os
import sys
import threading
import urllib.error
import urllib.request
from pathlib import Path
from typing import Any, Callable, Optional

import ufs
from ufs import Event, UfsError

from .i18n import t


def default_data_dir() -> Path:
    """The same folder the core, ufs-agent and the desktop client use."""
    if os.environ.get("UFS_DATA_DIR"):
        return Path(os.environ["UFS_DATA_DIR"])
    if sys.platform == "win32":
        return Path(os.environ.get("LOCALAPPDATA", Path.home() / "AppData" / "Local")) / "UFS"
    if sys.platform == "darwin":
        return Path.home() / "Library" / "Application Support" / "UFS"
    if os.environ.get("XDG_DATA_HOME"):
        return Path(os.environ["XDG_DATA_HOME"]) / "UFS"
    return Path.home() / ".local" / "share" / "UFS"


# The agent listens on 127.0.0.1 only: never send that through a system proxy.
_direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))


class AgentUnavailable(Exception):
    """No running ufs-agent for this data folder."""


class Backend:
    mode = "?"
    where = ""

    def call(self, cmd: str, **args) -> Any:
        raise NotImplementedError

    def on_event(self, handler: Callable[[Event], None]) -> None:
        raise NotImplementedError

    def close(self) -> None:
        pass

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()


class AgentBackend(Backend):
    """Talks to ``ufs-agent run`` / the UFS service through ``<data_dir>/agent.json``."""

    mode = "agent"

    def __init__(self, data_dir: Path, timeout: float = 600.0):
        info_path = Path(data_dir) / "agent.json"
        try:
            info = json.loads(info_path.read_text(encoding="utf-8"))
        except FileNotFoundError:
            raise AgentUnavailable(str(info_path)) from None
        except (OSError, ValueError) as e:
            raise AgentUnavailable(f"{info_path}: {e}") from None
        self._base = "http://" + info["addr"]
        self._token = info["token"]
        self._timeout = timeout
        self.where = t("where_agent", info.get("version", ""), info["addr"], info.get("pid", "?"))
        self._stop = threading.Event()
        self._streams: list = []
        # A stale agent.json (agent killed) must not be taken for a running agent.
        try:
            self._post("version", {}, timeout=3)
        except urllib.error.URLError as e:
            if isinstance(e, urllib.error.HTTPError) and e.code == 401:
                raise UfsError("agent_auth", "ufs-agent rejected the token in agent.json") from None
            raise AgentUnavailable(f"{self._base}: {e.reason}") from None
        except OSError as e:
            raise AgentUnavailable(f"{self._base}: {e}") from None

    def _request(self, path: str, body: Optional[bytes]) -> urllib.request.Request:
        req = urllib.request.Request(self._base + path, data=body, method="POST" if body is not None else "GET")
        req.add_header("Authorization", "Bearer " + self._token)
        if body is not None:
            req.add_header("Content-Type", "application/json")
        return req

    def _post(self, cmd: str, args: dict, timeout: Optional[float] = None) -> Any:
        body = json.dumps({"cmd": cmd, "args": args}, ensure_ascii=False).encode("utf-8")
        try:
            with _direct.open(self._request("/v1/call", body), timeout=timeout or self._timeout) as r:
                text = r.read().decode("utf-8")
        except urllib.error.HTTPError as e:
            text = e.read().decode("utf-8", "replace")
            if e.code == 401:
                raise
            try:
                json.loads(text)
            except ValueError:
                raise UfsError("agent_error", f"HTTP {e.code}: {text.strip()}") from None
        r = json.loads(text)
        if r.get("ok"):
            return r.get("result")
        err = r.get("error") or {}
        raise UfsError(err.get("code", "internal"), err.get("message", text))

    def call(self, cmd: str, **args) -> Any:
        args = {k: v for k, v in args.items() if v is not None}
        try:
            return self._post(cmd, args)
        except urllib.error.URLError as e:
            raise UfsError("agent_unreachable", f"ufs-agent does not answer: {e.reason}") from None

    def on_event(self, handler: Callable[[Event], None]) -> None:
        """Reads the server-sent event stream on a background thread."""

        def pump():
            while not self._stop.is_set():
                try:
                    resp = _direct.open(self._request("/v1/events", None), timeout=None)
                except OSError:
                    if self._stop.wait(3):
                        return
                    continue
                self._streams.append(resp)
                try:
                    for raw in resp:
                        line = raw.decode("utf-8", "replace").rstrip("\r\n")
                        if line.startswith("data: "):
                            try:
                                handler(Event(json.loads(line[6:])))
                            except Exception:
                                pass
                except OSError:
                    pass
                finally:
                    try:
                        resp.close()
                    except OSError:
                        pass
                if self._stop.wait(1):
                    return

        threading.Thread(target=pump, name="ufs-events", daemon=True).start()

    def close(self) -> None:
        self._stop.set()
        for s in self._streams:
            try:
                s.close()
            except OSError:
                pass


class EmbeddedBackend(Backend):
    """The UFS core loaded into this Python process (``ufs.dll`` / ``libufs``)."""

    mode = "embedded"

    def __init__(self, data_dir: Path, start_sync: bool = False, device_name: Optional[str] = None,
                 lang: Optional[str] = None):
        self._client = ufs.Client(data_dir=str(data_dir), start_sync=start_sync, device_name=device_name, lang=lang)
        self.where = t("where_embedded", ufs.native_version())

    def call(self, cmd: str, **args) -> Any:
        return self._client.call(cmd, **args)

    def on_event(self, handler: Callable[[Event], None]) -> None:
        self._client.on_event(handler)

    def close(self) -> None:
        self._client.close()


def connect(data_dir: Optional[Path] = None, mode: str = "auto", start_sync: bool = False,
            lang: Optional[str] = None) -> Backend:
    """``auto``: the running agent if there is one, otherwise the core in this process."""
    data_dir = Path(data_dir) if data_dir else default_data_dir()
    if mode in ("auto", "agent"):
        try:
            return AgentBackend(data_dir)
        except AgentUnavailable:
            if mode == "agent":
                raise
    return EmbeddedBackend(data_dir, start_sync=start_sync, lang=lang)

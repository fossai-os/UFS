"""Full-screen console interface without extra packages: status refreshes by itself, one key per action."""

from __future__ import annotations

import collections
import sys
import threading
import time
from pathlib import Path
from typing import Optional

from ufs import UfsError

from .backend import Backend
from .cli import (CliError, answer_interactively, ask, format_folders, format_progress, format_question, format_report,
                  format_status, history_reason, human_size, open_questions, short, table, when)
from .i18n import t

CLEAR = "\x1b[2J\x1b[H"
BOLD, DIM, YELLOW, RED, RESET = "\x1b[1m", "\x1b[2m", "\x1b[33m", "\x1b[31m", "\x1b[0m"


def _enable_ansi() -> None:
    if sys.platform != "win32":
        return
    import ctypes
    k = ctypes.windll.kernel32
    h = k.GetStdHandle(-11)
    mode = ctypes.c_uint32()
    if k.GetConsoleMode(h, ctypes.byref(mode)):
        k.SetConsoleMode(h, mode.value | 0x0004)  # ENABLE_VIRTUAL_TERMINAL_PROCESSING


class Keys:
    """Reads one key with a timeout (Windows: msvcrt, elsewhere: raw terminal + select)."""

    def __enter__(self):
        self._old = None
        if sys.platform != "win32":
            import termios
            import tty
            self._fd = sys.stdin.fileno()
            self._old = termios.tcgetattr(self._fd)
            tty.setcbreak(self._fd)
        return self

    def __exit__(self, *exc):
        self.cooked()

    def cooked(self):
        if self._old is not None:
            import termios
            termios.tcsetattr(self._fd, termios.TCSADRAIN, self._old)

    def raw(self):
        if self._old is not None:
            import tty
            tty.setcbreak(self._fd)

    def get(self, timeout: float) -> Optional[str]:
        if sys.platform == "win32":
            import msvcrt
            end = time.monotonic() + timeout
            while time.monotonic() < end:
                if msvcrt.kbhit():
                    ch = msvcrt.getwch()
                    if ch in ("\x00", "\xe0"):  # arrows, F-keys
                        msvcrt.getwch()
                        return None
                    return ch
                time.sleep(0.05)
            return None
        import select
        r, _, _ = select.select([sys.stdin], [], [], timeout)
        return sys.stdin.read(1) if r else None


# Russian keyboard layout: the same physical keys work without switching.
_LAYOUT = {"ы": "s", "й": "q", "а": "f", "ф": "a", "р": "h", "в": "d", "з": "p", "ч": "x", "к": "r"}


class Tui:
    def __init__(self, b: Backend):
        self.b = b
        self.events: collections.deque[str] = collections.deque(maxlen=6)
        self.dirty = threading.Event()
        self.vaults: list[dict] = []
        self.paused = False
        self.message = ""
        self.progress: dict = {}

    def on_event(self, ev) -> None:
        name = next((v["name"] for v in self.vaults if v["vault"] == ev.vault), short(ev.vault or ""))
        line = None
        if ev.name == "sync.finished":
            rep = (ev.data or {}).get("report") or {}
            if not rep.get("idle"):
                line = format_report(name, {"ok": True, "report": rep})
        elif ev.name == "sync.failed":
            line = format_report(name, {"ok": False, "error": (ev.data or {}).get("error")})
        elif ev.name == "sync.progress":
            self.progress[ev.vault] = format_progress(ev.data, long=True)
            if (ev.data or {}).get("phase") == "idle":
                self.progress.pop(ev.vault, None)
        elif ev.name in ("vault.opened", "vault.removed", "folders.changed"):
            line = f"{ev.name} {name}"
        if line:
            self.events.append(f"{time.strftime('%H:%M:%S')} {line}")
        self.dirty.set()

    # -- screen ---------------------------------------------------------------------------------

    def refresh(self) -> None:
        try:
            self.vaults = self.b.call("vault.list") or []
            self.paused = bool((self.b.call("settings.get") or {}).get("paused"))
        except UfsError as e:
            self.message = f"{RED}{e.message}{RESET}"

    def draw(self) -> None:
        out = [CLEAR, f"{BOLD}{t('tui_title')}{RESET}   {DIM}{self.b.where}{RESET}", ""]
        if self.paused:
            out += [f"{YELLOW}{t('tui_paused_all')}{RESET}", ""]
        out += [format_status(self.vaults), ""]
        for v in self.vaults:
            line = self.progress.get(v["vault"]) if v.get("syncing") else None
            if line:
                out += [f"{BOLD}{v['name']}{RESET}: {line}", ""]
        waiting = sum(v.get("open_questions", 0) for v in self.vaults)
        if waiting:
            out += [f"{YELLOW}{BOLD}{t('tui_questions_waiting', waiting)}{RESET}", ""]
        if self.events:
            out += [f"{DIM}{t('tui_events')}{RESET}"] + [f"  {e}" for e in self.events] + [""]
        if self.message:
            out += [self.message, ""]
        out.append(f"{BOLD}{t('tui_keys')}{RESET}")
        sys.stdout.write("\n".join(out) + "\n")
        sys.stdout.flush()

    # -- actions --------------------------------------------------------------------------------

    def pick_vault(self) -> Optional[dict]:
        if len(self.vaults) == 1:
            return self.vaults[0]
        if not self.vaults:
            self.message = t("no_vaults")
            return None
        for i, v in enumerate(self.vaults, 1):
            print(f"  {i}. {v['name']} ({short(v['vault'])})")
        try:
            return self.vaults[int(ask(t("tui_pick_vault"))) - 1]
        except (ValueError, IndexError):
            return None

    def pause_screen(self, keys: Keys) -> None:
        print()
        print(t("tui_press"))
        keys.raw()
        while keys.get(1.0) is None:
            pass

    def action(self, key: str, keys: Keys) -> bool:
        """Runs one action; False means exit."""
        key = _LAYOUT.get(key.lower(), key.lower())
        self.message = ""
        if key in ("x", "\x1b", "\x03"):
            return False
        if key == "r":
            return True
        keys.cooked()
        sys.stdout.write(CLEAR)
        try:
            if key == "s":
                r = self.b.call("sync.now") or {}
                names = {v["vault"]: v["name"] for v in self.vaults}
                self.message = "\n".join(format_report(names.get(k, short(k)), v) for k, v in r.items())
            elif key == "q":
                qs = open_questions(self.b)
                if not qs:
                    self.message = t("no_questions")
                else:
                    answer_interactively(self.b, qs)
            elif key == "f":
                v = self.pick_vault()
                if v:
                    print(format_folders(self.b.call("folder.list", vault=v["vault"]) or []))
                    self.pause_screen(keys)
            elif key == "a":
                v = self.pick_vault()
                if v:
                    known = [k for k in self.b.call("known_folders.list") or [] if k.get("path")]
                    print(f"  0. {t('user_files')}")
                    for i, k in enumerate(known, 1):
                        print(f"  {i}. {k.get('name')}  {DIM}{k.get('path')}{RESET}")
                    s = ask(t("tui_add_how"))
                    if s == "0":
                        have = {f.get("known") for f in self.b.call("folder.list", vault=v["vault"]) or []}
                        names = [self.b.call("folder.add", vault=v["vault"], known=k["known"]).get("name")
                                 for k in known if k["known"] not in have]
                        self.message = t("folder_added", ", ".join(names), "…") if names else t("user_files_present")
                    elif s:
                        if s.isdigit() and 0 < int(s) <= len(known):
                            r = self.b.call("folder.add", vault=v["vault"], known=known[int(s) - 1]["known"])
                        else:
                            r = self.b.call("folder.add", vault=v["vault"], local_path=str(Path(s).expanduser().resolve()))
                        self.message = t("folder_added", r.get("name"), r.get("local_path"))
            elif key == "h":
                v = self.pick_vault()
                if v:
                    items = self.b.call("history.list", vault=v["vault"]) or []
                    if not items:
                        self.message = t("no_history")
                    else:
                        items = items[:40]
                        rows = [[i, when(h.get("time_ms")), history_reason(h.get("reason")), human_size(h.get("size")), h.get("path")]
                                for i, h in enumerate(items, 1)]
                        print(table(rows, ["#", t("col_time"), t("col_reason"), t("col_size"), t("col_path")]))
                        s = ask(t("tui_restore"))
                        if s.isdigit() and 0 < int(s) <= len(items):
                            r = self.b.call("history.restore", vault=v["vault"], id=items[int(s) - 1]["id"])
                            self.message = t("restored", r.get("path"))
            elif key == "d":
                v = self.pick_vault()
                if v:
                    ds = self.b.call("vault.devices", vault=v["vault"]) or []
                    print(table([[d.get("name"), t("this_pc") if d.get("this_computer") else when(d.get("last_seen_ms"))]
                                 for d in ds], [t("col_device"), t("col_seen")]))
                    self.pause_screen(keys)
            elif key == "p":
                self.b.call("settings.set", paused=not self.paused)
                self.message = t("resumed") if self.paused else t("paused")
        except (UfsError, CliError) as e:
            self.message = f"{RED}{getattr(e, 'message', e)}{RESET}"
        finally:
            keys.raw()
        self.refresh()
        return True

    def run(self) -> int:
        _enable_ansi()
        self.b.on_event(self.on_event)
        self.refresh()
        last = time.monotonic()
        with Keys() as keys:
            self.draw()
            while True:
                k = keys.get(0.5)
                if k is not None:
                    if not self.action(k, keys):
                        break
                    self.draw()
                    last = time.monotonic()
                elif self.dirty.is_set() or time.monotonic() - last > 5:
                    self.dirty.clear()
                    self.refresh()
                    self.draw()
                    last = time.monotonic()
        sys.stdout.write(CLEAR)
        return 0


def run_tui(b: Backend) -> int:
    if not (sys.stdin.isatty() and sys.stdout.isatty()):
        print("ufs tui needs a terminal", file=sys.stderr)
        return 2
    try:
        return Tui(b).run()
    except KeyboardInterrupt:
        sys.stdout.write(CLEAR)
        return 0

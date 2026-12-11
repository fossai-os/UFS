"""``ufs`` — command line for UFS (Unattended File Sync).

Talks to a running ufs-agent if there is one for the data folder, otherwise loads the UFS core
into this process. Every command of docs/api.md is reachable through ``ufs call``.
"""

from __future__ import annotations

import argparse
import shutil
import textwrap
import getpass
import json
import os
import signal
import sys
import threading
import time
from pathlib import Path
from typing import Any, Optional

from ufs import UfsError

from . import __version__
from .backend import AgentUnavailable, Backend, connect, default_data_dir
from .i18n import set_lang, t

EXIT_USAGE = 2
EXIT_UFS = 3


class CliError(Exception):
    """A message for the user, no traceback."""


# -- formatting ---------------------------------------------------------------------------------


def human_size(n: Optional[int]) -> str:
    if n is None:
        return ""
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if n < 1024 or unit == "TB":
            return f"{n:.0f} {unit}" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024
    return str(n)


def when(ms: Optional[int]) -> str:
    if not ms:
        return t("never")
    return time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(ms / 1000))


def table(rows: list[list[Any]], header: list[str]) -> str:
    cells = [header] + [["" if c is None else str(c) for c in r] for r in rows]
    widths = [max(len(r[i]) for r in cells) for i in range(len(header))]
    lines = ["  ".join(c.ljust(widths[i]) for i, c in enumerate(r)).rstrip() for r in cells]
    return "\n".join(lines)


def vault_state(v: dict) -> str:
    if not v.get("open"):
        err = (v.get("open_error") or {}).get("message")
        return t("st_locked") + (f": {err}" if err else "")
    if v.get("syncing"):
        return format_progress(v.get("progress")) or t("st_sync")
    if v.get("last_error"):
        return t("st_error") + ": " + (v["last_error"].get("message") or "")
    return t("st_ok")


def format_progress(p: Optional[dict], long: bool = False) -> str:
    """`sync.progress` / vault.list "progress": "отправка 56.5%" (long: with sizes and files)."""
    if not p or p.get("phase") in (None, "idle"):
        return ""
    label = {"uploading": t("ph_up"), "downloading": t("ph_down")}.get(p["phase"], t("ph_check"))
    bt, bd, ft, fd = (p.get(k, 0) or 0 for k in ("bytes_total", "bytes_done", "files_total", "files_done"))
    if not bt and not ft:
        return label + "…"
    pct = bd * 100 / bt if bt else fd * 100 / ft
    out = f"{label} {pct:.1f}%"
    if long:
        if bt:
            out += f" — {human_size(min(bd, bt))} {t('of')} {human_size(bt)}"
        if ft:
            out += f" · {fd} {t('of')} {ft} {t('files')}"
    return out


def short(s: str, n: int = 8) -> str:
    return s[:n] if s else ""


def print_json(v: Any) -> None:
    print(json.dumps(v, ensure_ascii=False, indent=2))


# -- input --------------------------------------------------------------------------------------


def ask(prompt: str) -> str:
    sys.stderr.write(prompt)
    sys.stderr.flush()
    line = sys.stdin.readline()
    if not line:
        raise CliError(t("cancelled"))
    return line.strip()


def ask_password(prompt: str, new: bool = False) -> str:
    env = os.environ.get("UFS_PASSWORD")
    if env:
        return env
    read = getpass.getpass if sys.stdin.isatty() else ask
    while True:
        pw = read(prompt)
        if not new:
            return pw
        if len(pw) < 8:
            print(t("pw_short"), file=sys.stderr)
            continue
        if read(t("ask_pw_again")) != pw:
            print(t("pw_mismatch"), file=sys.stderr)
            continue
        return pw


def parse_storage(s: str) -> dict:
    """JSON, ``@file.json`` or ``local:PATH``."""
    if s.startswith("local:"):
        return {"type": "local", "path": s[len("local:"):]}
    if s.startswith("@"):
        s = Path(s[1:]).read_text(encoding="utf-8-sig")
    try:
        v = json.loads(s)
    except ValueError as e:
        raise CliError(t("bad_storage", e)) from None
    if not isinstance(v, dict) or "type" not in v:
        raise CliError(t("bad_storage", "{\"type\": …}"))
    return v


def yandex_sign_in(b: Backend) -> dict:
    """Signing in to Yandex Disk: the user confirms a code in any browser (this computer or a phone)."""
    import webbrowser
    c = b.call("oauth.start", provider="yandex")
    print(t("ya_steps", c["verification_url"]), file=sys.stderr)
    print(f"\n    {c['user_code']}\n", file=sys.stderr)
    try:
        webbrowser.open(c["verification_url"])
    except Exception:
        pass
    deadline = time.time() + int(c.get("expires_in", 300))
    while time.time() < deadline:
        time.sleep(max(2, int(c.get("interval", 5))))
        r = b.call("oauth.poll", provider="yandex", device_code=c["device_code"])
        if r.get("status") == "done":
            print(t("ya_done"), file=sys.stderr)
            return r["storage"]
    raise CliError(t("ya_expired"))


def get_storage(b: Backend, spec: Optional[str]) -> dict:
    """--storage value, `yandex` (sign in through the browser) or the step-by-step questions."""
    if spec == "yandex":
        return yandex_sign_in(b)
    if spec:
        return parse_storage(spec)
    st = storage_wizard()
    return yandex_sign_in(b) if st.get("type") == "yandex-signin" else st


def storage_wizard() -> dict:
    """Asks step by step where the data should live."""
    print(t("wiz_title"), file=sys.stderr)
    for line in t("wiz_kinds"):
        print("  " + line, file=sys.stderr)
    print("  " + t("wiz_oauth"), file=sys.stderr)
    kind = ask(t("wiz_pick"))
    if kind == "1":
        return {"type": "local", "path": ask(t("wiz_path"))}
    if kind in ("2", "3", "4"):
        flavor = {"2": "nextcloud", "3": "mail_ru", "4": "generic"}[kind]
        url = "https://webdav.cloud.mail.ru/" if kind == "3" else ask(t("wiz_url"))
        return {"type": "webdav", "url": url, "user": ask(t("wiz_user")),
                "password": getpass.getpass(t("wiz_pass")) if sys.stdin.isatty() else ask(t("wiz_pass")),
                "flavor": flavor}
    if kind == "5":
        owner = ask(t("wiz_owner"))
        repo = ask(t("wiz_repo")) or "ufs-data"
        token = getpass.getpass(t("wiz_token")) if sys.stdin.isatty() else ask(t("wiz_token"))
        return {"type": "github", "owner": owner, "repo": repo, "token": token, "create_repo": True}
    if kind == "6":
        provider = ask(t("wiz_provider")) or "gitlab"
        url = ask(t("wiz_url"))
        user = ask(t("wiz_user"))
        token = getpass.getpass(t("wiz_pass")) if sys.stdin.isatty() else ask(t("wiz_pass"))
        return {"type": "git", "url": url, "provider": provider,
                "auth": {"type": "password", "user": user or "git", "password": token}}
    if kind == "8":
        return {"type": "yandex-signin"}
    if kind == "7":
        url = ask(t("wiz_url"))
        user = ask(t("wiz_user"))
        pw = getpass.getpass(t("wiz_pass")) if sys.stdin.isatty() else ask(t("wiz_pass"))
        st = {"type": "svn", "url": url}
        if user:
            st.update(user=user, password=pw)
        return st
    raise CliError(t("cancelled"))


# -- lookups (id, id prefix or name) ------------------------------------------------------------


def _match(items: list[dict], key: str, needle: str, names=("name",)) -> list[dict]:
    exact = [i for i in items if i.get(key) == needle]
    if exact:
        return exact
    low = needle.lower()
    by_name = [i for i in items if any((i.get(n) or "").lower() == low for n in names)]
    if by_name:
        return by_name
    return [i for i in items if (i.get(key) or "").startswith(needle)]


def resolve_vault(b: Backend, needle: Optional[str]) -> dict:
    vaults = b.call("vault.list") or []
    if needle is None:
        if len(vaults) == 1:
            return vaults[0]
        if not vaults:
            raise CliError(t("no_vaults"))
        raise CliError(t("need_vault", ", ".join(f"{v['name']} ({short(v['vault'])})" for v in vaults)))
    found = _match(vaults, "vault", needle)
    if not found:
        raise CliError(t("not_found_vault", needle))
    if len(found) > 1:
        raise CliError(t("ambiguous", needle, ", ".join(f"{v['name']} ({short(v['vault'])})" for v in found)))
    return found[0]


def resolve_folder(b: Backend, vault: str, needle: str) -> dict:
    found = _match(b.call("folder.list", vault=vault) or [], "id", needle)
    if not found:
        raise CliError(t("not_found_folder", needle))
    if len(found) > 1:
        raise CliError(t("ambiguous", needle, ", ".join(f"{f['name']} ({short(f['id'])})" for f in found)))
    return found[0]


def open_questions(b: Backend, vault: Optional[str] = None) -> list[dict]:
    return [q for q in (b.call("questions.list", vault=vault) or []) if q.get("state", "open") == "open"]


# -- printing blocks shared with the TUI ---------------------------------------------------------


def format_status(vaults: list[dict]) -> str:
    if not vaults:
        return t("no_vaults")
    rows = [[short(v["vault"]), v.get("name"), v.get("kind"), vault_state(v), v.get("folders", 0),
             v.get("open_questions", 0), when(v.get("last_sync_ms"))] for v in vaults]
    return table(rows, [t("col_vault"), t("col_name"), t("col_type"), t("col_state"), t("col_folders"),
                        t("col_questions"), t("col_last")])


def format_folders(folders: list[dict]) -> str:
    if not folders:
        return t("no_folders")
    rows = [[short(f["id"]), f.get("name"), folder_state(f.get("state")), f.get("files"), human_size(f.get("bytes")),
             f.get("local_path") or ""] for f in folders]
    return table(rows, [t("col_folder"), t("col_name"), t("col_state"), t("col_files"), t("col_size"), t("col_path")])


def history_reason(r: Optional[str]) -> str:
    keys = {"replaced": "reason_replaced", "deleted_elsewhere": "reason_deleted",
            "first_connect_take_remote": "reason_take_remote"}
    return t(keys[r]) if r in keys else (r or "")


def folder_state(s: Optional[str]) -> str:
    keys = {"active": "fs_active", "paused": "fs_paused", "unconnected": "fs_unconnected",
            "awaiting_first_connect": "fs_awaiting", "unavailable": "fs_unavailable"}
    return t(keys[s]) if s in keys else (s or "")


def _wrap(text: str, indent: str, first: Optional[str] = None) -> list[str]:
    """Wraps by words to the terminal width (long explanations must not break mid-word)."""
    width = max(40, min(shutil.get_terminal_size((100, 24)).columns, 120) - 1)
    out = []
    for para in text.splitlines() or [""]:
        out += textwrap.wrap(para, width, initial_indent=first or indent, subsequent_indent=indent) or [indent]
        first = None
    return out


def format_question(q: dict, numbered: bool = False) -> str:
    where = " · ".join(x for x in (q.get("folder_name"), q.get("path")) if x)
    out = [f"── {q.get('title')}"]
    if where:
        out.append(f"   {where}")
    out += _wrap(q.get("explanation") or "", "   ")
    for i, c in enumerate(q.get("choices") or [], 1):
        label = f"{i}." if numbered else "•"
        out += _wrap(f"{c['label']} [{c['id']}] — {c.get('description', '')}", "     ", f"   {label} ")
    return "\n".join(out)


def format_report(vault_name: str, r: dict) -> str:
    if not r.get("ok", True):
        return t("sync_fail", vault_name, (r.get("error") or {}).get("message"))
    rep = r.get("report") or {}
    return t("sync_done", vault_name, rep.get("uploaded_files", 0), rep.get("downloaded_files", 0),
             rep.get("new_questions", 0))


def answer_interactively(b: Backend, questions: list[dict]) -> int:
    """Walks through the questions; returns how many were answered."""
    answered = 0
    for q in questions:
        print()
        print(format_question(q, numbered=True))
        choices = q.get("choices") or []
        pick = ask(t("pick"))
        if not pick:
            continue
        try:
            choice = choices[int(pick) - 1]["id"]
        except (ValueError, IndexError):
            choice = pick
        similar = ask(t("pick_all")).lower() in ("y", "yes", "д", "да")
        b.call("questions.answer", vault=q["vault"], question=q["id"], choice=choice, apply_to_similar=similar)
        print(t("answered"))
        answered += 1
        if similar:
            break  # the remaining list may already be answered
    return answered


# -- commands -----------------------------------------------------------------------------------


def cmd_status(b: Backend, a) -> None:
    vaults = b.call("vault.list") or []
    if a.json:
        return print_json(vaults)
    print(f"{t('via')}: {b.where}")
    print(format_status(vaults))
    n = sum(v.get("open_questions", 0) for v in vaults)
    if n:
        print("\n" + t("tui_questions_waiting", n).split(" — ")[0] + " → ufs questions")


def cmd_create(b: Backend, a) -> None:
    st = get_storage(b, a.storage)
    print(t("testing"), file=sys.stderr)
    test = b.call("storage.test", storage=st)
    if test.get("has_vault"):
        raise CliError(t("test_has_vault"))
    print(t("test_ok", test.get("location") or test.get("kind")), file=sys.stderr)
    name = a.name or ask(t("ask_name"))
    pw = ask_password(t("ask_pw_new"), new=True)
    r = b.call("vault.create", storage=st, name=name, password=pw, device_name=a.device_name)
    if a.json:
        return print_json(r)
    print(t("created", r["vault"]))
    print()
    print(t("phrase_title"))
    print()
    words = r["recovery_phrase"].split()
    for i in range(0, len(words), 6):
        print("   " + "  ".join(f"{i + j + 1:>2}. {w:<10}" for j, w in enumerate(words[i:i + 6])).rstrip())
    print()


def cmd_open(b: Backend, a) -> None:
    st = get_storage(b, a.storage)
    if a.recovery_phrase:
        r = b.call("vault.open", storage=st, recovery_phrase=ask(t("ask_phrase")), device_name=a.device_name)
    else:
        r = b.call("vault.open", storage=st, password=ask_password(t("ask_pw")), device_name=a.device_name)
    if a.json:
        return print_json(r)
    print(t("opened", f"{r.get('name', '')} ({r['vault']})"))
    folders = b.call("folder.list", vault=r["vault"]) or []
    if folders:
        print(format_folders(folders))


def cmd_unlock(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    if a.recovery_phrase:
        b.call("vault.unlock", vault=v["vault"], recovery_phrase=ask(t("ask_phrase")))
    else:
        b.call("vault.unlock", vault=v["vault"], password=ask_password(t("ask_pw")))
    print(t("unlocked"))


def cmd_set_storage(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    st = get_storage(b, a.storage)
    b.call("vault.set_storage", vault=v["vault"], storage=st)
    print(t("storage_updated"))


def cmd_forget(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    if not a.yes and ask(t("confirm_forget", v["name"])).lower() not in ("yes", "y", "да", "д"):
        raise CliError(t("cancelled"))
    b.call("vault.forget", vault=v["vault"])
    print(t("forgot"))


def cmd_password(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    b.call("vault.change_password", vault=v["vault"], new_password=ask_password(t("ask_pw_new"), new=True))
    print(t("pw_changed"))


def cmd_folders(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    folders = b.call("folder.list", vault=v["vault"]) or []
    print_json(folders) if a.json else print(format_folders(folders))


def cmd_add_folder(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    if a.target in ("user-files", "all"):
        # All standard folders of this computer that are not in the storage yet.
        have = {f.get("known") for f in b.call("folder.list", vault=v["vault"]) or []}
        added = []
        for k in b.call("known_folders.list") or []:
            if k.get("path") and k["known"] not in have:
                r = b.call("folder.add", vault=v["vault"], known=k["known"])
                added.append(r)
                if not a.json:
                    print(t("folder_added", r.get("name"), r.get("local_path")))
        if a.json:
            print_json(added)
        elif not added:
            print(t("user_files_present"))
        return
    known = a.target if a.target in ("desktop", "documents", "downloads", "pictures", "music", "videos") else None
    r = b.call("folder.add", vault=v["vault"], known=known,
               local_path=None if known else str(Path(a.target).resolve()), name=a.name)
    print_json(r) if a.json else print(t("folder_added", r.get("name"), r.get("local_path")))


def cmd_connect(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    f = resolve_folder(b, v["vault"], a.folder)
    path = str(Path(a.path).resolve()) if a.path else None
    r = b.call("folder.connect", vault=v["vault"], folder=f["id"], local_path=path)
    if a.json:
        return print_json(r)
    if r.get("result") == "needs_answer":
        print(t("needs_answer"))
        q = r.get("question_details") or b.call("questions.get", vault=v["vault"], question=r["question"])
        if sys.stdin.isatty():
            answer_interactively(b, [q])
        else:
            print(format_question(q))
            print("   " + t("answer_hint", short(q["id"])))
    else:
        print(t("connected"))


def cmd_disconnect(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    f = resolve_folder(b, v["vault"], a.folder)
    b.call("folder.disconnect", vault=v["vault"], folder=f["id"])
    print(t("disconnected"))


def cmd_pause(b: Backend, a, paused: bool) -> None:
    if a.vault is None:
        b.call("settings.set", paused=paused)
    else:
        v = resolve_vault(b, a.vault)
        f = resolve_folder(b, v["vault"], a.folder) if a.folder else None
        if f is None:
            for f in b.call("folder.list", vault=v["vault"]) or []:
                b.call("folder.pause", vault=v["vault"], folder=f["id"], paused=paused)
        else:
            b.call("folder.pause", vault=v["vault"], folder=f["id"], paused=paused)
    print(t("paused") if paused else t("resumed"))


def cmd_sync(b: Backend, a) -> None:
    vault = resolve_vault(b, a.vault)["vault"] if a.vault else None
    live = sys.stderr.isatty() and not a.json
    if live:
        # one line that updates while the pass runs: "отправка 56.5% — 1.2 GB из 2.1 GB · 340 из 600 файлов"
        width = [0]

        def show(ev):
            if ev.name == "sync.progress" and (vault is None or ev.vault == vault):
                line = format_progress(ev.data, long=True)
                sys.stderr.write("\r" + line.ljust(width[0]))
                width[0] = max(width[0], len(line))
                sys.stderr.flush()
        b.on_event(show)
    r = b.call("sync.now", vault=vault) or {}
    if live:
        sys.stderr.write("\r" + " " * width[0] + "\r")
        sys.stderr.flush()
    if a.json:
        return print_json(r)
    names = {v["vault"]: v["name"] for v in b.call("vault.list") or []}
    for vid, rep in r.items():
        print(format_report(names.get(vid, short(vid)), rep))


def cmd_questions(b: Backend, a) -> None:
    vault = resolve_vault(b, a.vault)["vault"] if a.vault else None
    qs = open_questions(b, vault)
    if a.json:
        return print_json(qs)
    if not qs:
        print(t("no_questions"))
        return
    if a.interactive:
        answer_interactively(b, qs)
        return
    for q in qs:
        print(format_question(q))
        print("   " + t("answer_hint", short(q["id"])))
        print()


def cmd_answer(b: Backend, a) -> None:
    if not a.question:
        qs = open_questions(b)
        if not qs:
            print(t("no_questions"))
        else:
            answer_interactively(b, qs)
        return
    qs = _match(open_questions(b), "id", a.question, names=())
    if not qs:
        raise CliError(t("not_found_question", a.question))
    if len(qs) > 1:
        raise CliError(t("ambiguous", a.question, ", ".join(short(q["id"], 12) for q in qs)))
    q = qs[0]
    if not a.choice:
        answer_interactively(b, [q])
        return
    choice = a.choice
    if choice.isdigit() and 0 < int(choice) <= len(q.get("choices") or []):
        choice = q["choices"][int(choice) - 1]["id"]
    r = b.call("questions.answer", vault=q["vault"], question=q["id"], choice=choice, apply_to_similar=a.all)
    print_json(r) if a.json else print(t("answered"))


def cmd_history(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    folder = resolve_folder(b, v["vault"], a.folder)["id"] if a.folder else None
    items = b.call("history.list", vault=v["vault"], folder=folder, path=a.path) or []
    if a.json:
        return print_json(items)
    if not items:
        print(t("no_history"))
        return
    rows = [[short(h["id"], 12), when(h.get("time_ms")), history_reason(h.get("reason")),
             human_size(h.get("size")), h.get("path")] for h in items]
    print(table(rows, ["ID", t("col_time"), t("col_reason"), t("col_size"), t("col_path")]))


def cmd_restore(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    items = _match(b.call("history.list", vault=v["vault"]) or [], "id", a.version, names=())
    if len(items) != 1:
        raise CliError(t("ambiguous" if items else "not_found_question", a.version,
                         ", ".join(short(i["id"], 12) for i in items)) if items else t("no_history"))
    r = b.call("history.restore", vault=v["vault"], id=items[0]["id"])
    print(t("restored", r.get("path")))


def cmd_devices(b: Backend, a) -> None:
    v = resolve_vault(b, a.vault)
    ds = b.call("vault.devices", vault=v["vault"]) or []
    if a.json:
        return print_json(ds)
    rows = [[d.get("name"), t("this_pc") if d.get("this_computer") else when(d.get("last_seen_ms"))] for d in ds]
    print(table(rows, [t("col_device"), t("col_seen")]))


def _coerce(v: str) -> Any:
    try:
        return json.loads(v)
    except ValueError:
        return v


def cmd_settings(b: Backend, a) -> None:
    if a.values:
        changes = {}
        for kv in a.values:
            if "=" not in kv:
                raise CliError(f"key=value: {kv}")
            k, v = kv.split("=", 1)
            changes[k.strip()] = _coerce(v.strip())
        print_json(b.call("settings.set", **changes))
    else:
        print_json(b.call("settings.get"))


def cmd_events(b: Backend, a) -> None:
    def show(ev):
        print(time.strftime("%H:%M:%S"), ev.name, short(ev.vault or ""),
              json.dumps(ev.data, ensure_ascii=False) if ev.data not in (None, {}) else "", flush=True)

    b.on_event(show)
    _wait_forever()


def cmd_call(b: Backend, a) -> None:
    args = {}
    if a.args:
        raw = Path(a.args[1:]).read_text(encoding="utf-8-sig") if a.args.startswith("@") else a.args
        try:
            args = json.loads(raw)
        except ValueError as e:
            raise CliError(f"JSON: {e}") from None
    print_json(b.call(a.cmd, **args))


def cmd_known(b: Backend, a) -> None:
    ks = b.call("known_folders.list") or []
    print_json(ks) if a.json else print(table([[k["known"], k.get("name"), k.get("path")] for k in ks],
                                              ["KNOWN", t("col_name"), t("col_path")]))


def _wait_forever() -> None:
    stop = threading.Event()
    try:
        signal.signal(signal.SIGTERM, lambda *_: stop.set())
    except (ValueError, OSError):
        pass
    try:
        while not stop.wait(0.5):
            pass
    except KeyboardInterrupt:
        pass


COMMANDS = {
    "status": cmd_status, "vaults": cmd_status, "create": cmd_create, "open": cmd_open,
    "unlock": cmd_unlock, "set-storage": cmd_set_storage, "forget": cmd_forget, "password": cmd_password, "folders": cmd_folders,
    "add-folder": cmd_add_folder, "connect": cmd_connect, "disconnect": cmd_disconnect,
    "pause": lambda b, a: cmd_pause(b, a, True), "resume": lambda b, a: cmd_pause(b, a, False),
    "sync": cmd_sync, "questions": cmd_questions, "answer": cmd_answer, "history": cmd_history,
    "restore": cmd_restore, "devices": cmd_devices, "settings": cmd_settings, "events": cmd_events,
    "call": cmd_call, "known": cmd_known,
}


def _common(top: bool) -> argparse.ArgumentParser:
    # Global options work before and after the command; in subcommands they must not reset
    # what was given before the command, hence SUPPRESS there.
    d = {} if top else {"default": argparse.SUPPRESS}
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument("--data-dir", type=Path, help="UFS data folder (default: as the desktop app; or UFS_DATA_DIR)", **d)
    common.add_argument("--json", action="store_true", help="machine-readable output", **d)
    common.add_argument("--lang", choices=["ru", "en"], help="language of messages (or UFS_LANG)", **d)
    mode = common.add_mutually_exclusive_group()
    mode.add_argument("--agent", dest="mode", action="store_const", const="agent",
                      help="only through a running ufs-agent", **d)
    mode.add_argument("--embedded", dest="mode", action="store_const", const="embedded",
                      help="load the UFS core into this process even if an agent runs", **d)
    return common


def build_parser() -> argparse.ArgumentParser:
    common = _common(top=False)
    p = argparse.ArgumentParser(
        prog="ufs", parents=[_common(top=True)],
        description="UFS — encrypted folder sync through your own storage. "
                    "Uses the running ufs-agent if there is one, otherwise the UFS core directly.",
        epilog="Storage (--storage): JSON, @file.json or local:PATH. Without --storage, asks step by step. "
               "Passwords are typed hidden or taken from UFS_PASSWORD. Full command list: docs/api.md.")
    p.add_argument("--version", action="version", version=f"ufs {__version__}")
    sub = p.add_subparsers(dest="command", metavar="COMMAND")

    def add(name, help_, *args):
        sp = sub.add_parser(name, help=help_, parents=[common])
        for spec in args:
            sp.add_argument(*spec[0], **spec[1])
        return sp

    V = (["vault"], dict(nargs="?", help="storage: name, id or the start of the id"))
    VREQ = (["vault"], dict(help="storage: name, id or the start of the id"))
    add("status", "state of every storage")
    add("vaults", "same as status")
    add("create", "create a storage (shows the 24-word recovery phrase)",
        (["--storage"], dict()), (["--name"], dict()), (["--device-name"], dict()))
    add("open", "connect an existing storage (second computer)",
        (["--storage"], dict()), (["--recovery-phrase"], dict(action="store_true")), (["--device-name"], dict()))
    add("unlock", "enter the password of a locked storage", V, (["--recovery-phrase"], dict(action="store_true")))
    add("set-storage", "new access data for a storage: new token or app password, moved server", VREQ,
        (["--storage"], dict()))
    add("forget", "disconnect this computer from a storage (nothing is deleted)", VREQ,
        (["--yes", "-y"], dict(action="store_true")))
    add("password", "change the storage password", V)
    add("folders", "folders of a storage", V)
    add("add-folder", "start synchronizing a folder (desktop, documents, … or a path)", VREQ,
        (["target"], dict(help="user-files (all standard folders) | desktop | documents | downloads | pictures | music | videos | PATH")),
        (["--name"], dict()))
    add("connect", "connect a folder of the storage to a local folder (second computer)", VREQ,
        (["folder"], dict()), (["path"], dict(nargs="?")))
    add("disconnect", "stop synchronizing a folder on this computer (files stay)", VREQ, (["folder"], dict()))
    add("pause", "pause: everything, a storage or one folder", V, (["folder"], dict(nargs="?")))
    add("resume", "resume after pause", V, (["folder"], dict(nargs="?")))
    add("sync", "synchronize now", V)
    add("questions", "questions about conflicts waiting for you", V,
        (["--interactive", "-i"], dict(action="store_true", help="answer them one by one")))
    add("answer", "answer a question (without arguments: one by one)",
        (["question"], dict(nargs="?")), (["choice"], dict(nargs="?", help="choice id or its number")),
        (["--all"], dict(action="store_true", help="do the same for all similar questions")))
    add("history", "saved old versions of files", V, (["--folder"], dict()), (["--path"], dict()))
    add("restore", "restore a saved version", VREQ, (["version"], dict()))
    add("devices", "computers connected to a storage", V)
    add("settings", "show or change settings: ufs settings poll_normal_s=60", (["values"], dict(nargs="*")))
    add("known", "known folders of this computer (desktop, documents, …)")
    add("events", "print events as they happen")
    add("call", "run any command of docs/api.md", (["cmd"], dict()), (["args"], dict(nargs="?", help="JSON or @file.json")))
    # Always embedded (see run_foreground). No set_defaults here: subcommands share the action
    # objects of the global options, so it would change the default of every command.
    add("run", "run synchronization in this window (when no ufs-agent is installed)",
        (["--device-name"], dict()))
    add("tui", "full-screen console interface")
    return p


def run_foreground(a) -> int:
    """``ufs run``: the core with background sync in this process until Ctrl+C."""
    data_dir = a.data_dir or default_data_dir()
    try:
        from .backend import AgentBackend
        AgentBackend(data_dir).close()
        print(t("run_agent_running"))
        return 1
    except AgentUnavailable:
        pass
    from .backend import EmbeddedBackend
    with EmbeddedBackend(data_dir, start_sync=True, device_name=a.device_name, lang=a.lang) as b:
        names = {v["vault"]: v["name"] for v in b.call("vault.list") or []}

        def log(ev):
            name = names.get(ev.vault or "", short(ev.vault or ""))
            if ev.name == "sync.finished":
                rep = (ev.data or {}).get("report") or {}
                if not rep.get("idle"):
                    print(time.strftime("%H:%M:%S"), format_report(name, {"ok": True, "report": rep}), flush=True)
            elif ev.name == "sync.failed":
                print(time.strftime("%H:%M:%S"), format_report(name, {"ok": False, "error": (ev.data or {}).get("error")}),
                      flush=True)
            elif ev.name == "questions.changed" and (ev.data or {}).get("open"):
                print(time.strftime("%H:%M:%S"), t("tui_questions_waiting", ev.data["open"]).split(" — ")[0]
                      + " → ufs questions -i", flush=True)

        b.on_event(log)
        print(t("run_started", b.where), flush=True)
        _wait_forever()
        print(t("stopping"))
    return 0


def main(argv: Optional[list[str]] = None) -> int:
    for stream in (sys.stdout, sys.stderr):
        try:
            stream.reconfigure(encoding="utf-8", errors="replace")
        except (AttributeError, ValueError):
            pass
    parser = build_parser()
    a = parser.parse_args(argv)
    set_lang(a.lang)
    if not a.command:
        a.command = "tui" if sys.stdin.isatty() and sys.stdout.isatty() else "status"
    try:
        if a.command == "run":
            return run_foreground(a)
        # The console interface stays open, so without an agent it synchronizes by itself.
        b = connect(a.data_dir, mode=a.mode or "auto", lang=a.lang, start_sync=a.command == "tui")
        try:
            if a.command == "tui":
                from .tui import run_tui
                return run_tui(b)
            COMMANDS[a.command](b, a)
        finally:
            b.close()
        return 0
    except CliError as e:
        print(f"{t('err')}: {e}", file=sys.stderr)
        return 1
    except AgentUnavailable:
        print(f"{t('err')}: {t('agent_required', a.data_dir or default_data_dir())}", file=sys.stderr)
        return 1
    except UfsError as e:
        print(f"{t('err')}: {e.message} [{e.code}]", file=sys.stderr)
        return EXIT_UFS
    except OSError as e:
        if "UFS core library" in str(e):
            print(f"{t('err')}: {t('lib_missing', e)}", file=sys.stderr)
            return 1
        raise
    except KeyboardInterrupt:
        return 130

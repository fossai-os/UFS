"""Needs the core library: set UFS_LIB to ufs.dll / libufs.so / libufs.dylib."""

import os
import sys
import tempfile
import threading
import unittest
import uuid
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import ufs  # noqa: E402


def tmp(tag: str) -> Path:
    return Path(tempfile.mkdtemp(prefix=f"ufs-py-{tag}-"))


def client(name: str, **kw) -> ufs.Client:
    return ufs.Client(data_dir=tmp("d"), secret_store="file", device_name=name, **kw)


class ClientTest(unittest.TestCase):
    def test_version_and_errors(self):
        self.assertTrue(ufs.native_version())
        with client("PC") as u:
            self.assertEqual(u.version()["protocol"], 1)
            with self.assertRaises(ufs.UfsError) as e:
                u.call("no.such.command")
            self.assertEqual(e.exception.code, "unknown_command")

    def test_two_computers(self):
        st = ufs.storage.memory("py-" + uuid.uuid4().hex)
        fa, fb = tmp("fa"), tmp("fb")
        events = []
        a = client("PC-A", on_event=events.append)
        b = client("PC-B")
        try:
            v = a.call("vault.create", storage=st, name="Дом", password="pw", insecure_fast_kdf=True)
            vault = v["vault"]
            self.assertEqual(len(v["recovery_phrase"].split()), 24)
            folder = a.add_folder(vault, local_path=fa, name="Docs")
            (fa / "hello.txt").write_text("привет", encoding="utf-8")
            wait = a.call_in_background("sync.now", vault=vault)
            self.assertTrue(wait(30)[vault]["ok"])

            with self.assertRaises(ufs.UfsError) as e:
                b.open_vault(st, password="bad")
            self.assertEqual(e.exception.code, "wrong_secret")
            self.assertEqual(b.open_vault(st, password="pw"), vault)
            self.assertEqual(b.folders(vault)[0]["name"], "Docs")
            self.assertIsNone(b.connect_folder(vault, folder, fb))
            b.sync_now(vault)
            self.assertEqual((fb / "hello.txt").read_text(encoding="utf-8"), "привет")

            (fa / "hello.txt").write_text("A")
            (fb / "hello.txt").write_text("BB")
            a.sync_now(vault)
            b.sync_now(vault)
            q = b.questions()[0]
            self.assertEqual(q["kind"], "file_conflict")
            b.answer(vault, q["id"], "keep_both")
            b.sync_now(vault)
            self.assertEqual(len(list(fb.iterdir())), 2)
            self.assertTrue(any(e.name == "vault.opened" for e in events))

            # Devices: both computers are registered in the vault.
            self.assertEqual(len(b.devices(vault)), 2)
            self.assertEqual(b.get_vault(vault)["vault"], vault)

            # History: B's copy is replaced by A's new version; the old one can be restored.
            a.sync_now(vault)  # A takes the answer made on B first
            old = (fb / "hello.txt").read_text(encoding="utf-8")
            (fa / "hello.txt").write_text("version two", encoding="utf-8")
            a.sync_now(vault)
            b.sync_now(vault)
            self.assertEqual((fb / "hello.txt").read_text(encoding="utf-8"), "version two")
            versions = [h for h in b.history(vault, folder=folder) if h["path"] == "hello.txt"]
            self.assertTrue(versions, b.history(vault))
            restored = b.restore(vault, versions[0]["id"])
            # The name is taken, so the version comes back next to it ("hello (восстановлено …).txt").
            self.assertEqual(Path(restored).read_text(encoding="utf-8"), old)

            # New access data must open the same vault.
            with self.assertRaises(ufs.UfsError):
                b.set_storage(vault, ufs.storage.memory("py-other-" + uuid.uuid4().hex))
            b.set_storage(vault, st)

            # New recovery phrase: 24 words, and it opens the vault on a third computer.
            phrase = a.renew_recovery_phrase(vault)
            self.assertEqual(len(phrase.split()), 24)
            c = client("PC-C")
            try:
                self.assertEqual(c.open_vault(st, recovery_phrase=phrase), vault)
                c.unlock_vault(vault, password="pw")
            finally:
                c.close()
            with self.assertRaises(ValueError):
                b.open_vault(st)
        finally:
            a.close()
            b.close()

    def test_event_handlers(self):
        got = []
        with client("PC-E") as u:
            h = u.on_event(got.append)
            self.assertEqual(h, got.append)
            self.assertTrue(u.remove_event_handler(h))
            self.assertFalse(u.remove_event_handler(h))
            u.call("vault.create", storage=ufs.storage.memory("py-" + uuid.uuid4().hex), name="E",
                   password="pw", insecure_fast_kdf=True)
        self.assertEqual(got, [])

    def test_storage_helpers(self):
        s = ufs.storage
        self.assertEqual(s.git_ssh("git@host:me/r.git", "git", "C:/k/id_ed25519", provider="gitea"),
                         {"type": "git", "url": "git@host:me/r.git", "provider": "gitea",
                          "auth": {"type": "ssh_key", "user": "git", "private_key": "C:/k/id_ed25519"}})
        self.assertEqual(s.git("u", "me", "tok")["auth"], {"type": "password", "user": "me", "password": "tok"})
        self.assertEqual(s.svn("u"), {"type": "svn", "url": "u"})
        self.assertEqual(s.google_drive("t"), {"type": "gdrive", "access_token": "t"})
        self.assertFalse(s.github("o", "r", "t", create_repo=False)["create_repo"])


if __name__ == "__main__":
    unittest.main()

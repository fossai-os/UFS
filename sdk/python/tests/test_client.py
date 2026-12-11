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
        finally:
            a.close()
            b.close()


if __name__ == "__main__":
    unittest.main()

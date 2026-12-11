"""Two computers through the ``ufs`` command line (core in-process) and the agent channel (fake agent).

Run: python -m unittest discover -s tests   (UFS_LIB = path to the core library, PYTHONPATH = sdk/python;.)
"""

from __future__ import annotations

import contextlib
import io
import json
import os
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "sdk" / "python"))

from ufs_cli.cli import main  # noqa: E402

os.environ["UFS_PASSWORD"] = "correct horse battery"
os.environ["UFS_LANG"] = "en"
os.environ.pop("UFS_DATA_DIR", None)


def run(*argv) -> tuple[int, str, str]:
    out, err = io.StringIO(), io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
        code = main(list(argv))
    return code, out.getvalue(), err.getvalue()


def ufs(data: Path, *args) -> tuple[int, str]:
    code, out, err = run("--data-dir", str(data), "--embedded", *args)
    return code, out + err


def ufs_json(data: Path, *args):
    code, out, err = run("--data-dir", str(data), "--embedded", *args, "--json")
    assert code == 0, out + err
    return json.loads(out)


class CliTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)

    def tearDown(self):
        self._tmp.cleanup()

    def test_two_computers_and_a_conflict(self):
        tmp = self.tmp
        store, pc1, pc2 = tmp / "store", tmp / "pc1", tmp / "pc2"
        docs1, docs2 = tmp / "docs1" / "Docs", tmp / "docs2" / "Docs"
        store.mkdir()
        docs1.mkdir(parents=True)
        docs2.mkdir(parents=True)
        (docs1 / "hello.txt").write_text("from the first computer", encoding="utf-8")

        code, out = ufs(pc1, "create", "--storage", f"local:{store}", "--name", "Home")
        self.assertEqual(code, 0, out)
        self.assertIn("RECOVERY PHRASE", out)
        self.assertIn("24.", out)

        code, out = ufs(pc1, "add-folder", "Home", str(docs1))
        self.assertEqual(code, 0, out)
        self.assertIn("Folder added: Docs", out)
        self.assertEqual(ufs(pc1, "sync")[0], 0)

        code, out = ufs(pc2, "open", "--storage", f"local:{store}")
        self.assertEqual(code, 0, out)
        self.assertIn("Storage connected", out)
        code, out = ufs(pc2, "connect", "Home", "Docs", str(docs2))
        self.assertEqual(code, 0, out)
        self.assertIn("Folder connected", out)
        self.assertEqual(ufs(pc2, "sync")[0], 0)
        self.assertEqual((docs2 / "hello.txt").read_text(encoding="utf-8"), "from the first computer")

        code, out = ufs(pc2, "status")
        self.assertEqual(code, 0, out)
        self.assertIn("Home", out)
        self.assertIn("up to date", out)
        self.assertEqual(len(ufs_json(pc2, "devices", "Home")), 2)

        # The same file changed on both computers: UFS asks instead of choosing.
        (docs1 / "hello.txt").write_text("first edit", encoding="utf-8")
        (docs2 / "hello.txt").write_text("second edit", encoding="utf-8")
        self.assertEqual(ufs(pc1, "sync")[0], 0)
        self.assertEqual(ufs(pc2, "sync")[0], 0)
        qs = ufs_json(pc2, "questions")
        self.assertEqual([q["kind"] for q in qs], ["file_conflict"])
        code, out = ufs(pc2, "questions")
        self.assertIn("keep_both", out)
        self.assertIn("ufs answer", out)

        number = 1 + [c["id"] for c in qs[0]["choices"]].index("keep_both")
        code, out = ufs(pc2, "answer", qs[0]["id"][:10], str(number))
        self.assertEqual(code, 0, out)
        names = sorted(p.name for p in docs2.iterdir())
        self.assertIn("hello.txt", names)
        self.assertEqual(len(names), 2, names)
        self.assertEqual(ufs_json(pc2, "questions"), [])

    def test_new_access_data(self):
        import shutil
        store, moved, pc = self.tmp / "store", self.tmp / "moved", self.tmp / "pc"
        store.mkdir()
        self.assertEqual(ufs(pc, "create", "--storage", f"local:{store}", "--name", "Home")[0], 0)
        code, out = ufs(pc, "set-storage", "Home", "--storage", f"local:{self.tmp / 'empty'}")
        self.assertEqual(code, 3, out)
        shutil.copytree(store, moved)
        code, out = ufs(pc, "set-storage", "Home", "--storage", f"local:{moved}")
        self.assertEqual(code, 0, out)
        self.assertIn("access data is saved", out)
        self.assertIn("moved", json.dumps(ufs_json(pc, "status")[0]["storage"]))

    def test_errors_are_readable(self):
        code, out = ufs(self.tmp / "pc", "folders", "Nope")
        self.assertEqual(code, 1, out)
        self.assertIn("No storage", out)
        code, out = ufs(self.tmp / "pc", "call", "no.such.command")
        self.assertEqual(code, 3, out)
        self.assertIn("unknown_command", out)
        code, out = ufs(self.tmp / "pc", "create", "--storage", "{oops", "--name", "X")
        self.assertEqual(code, 1, out)
        self.assertIn("Cannot read the storage description", out)

    def test_uses_running_agent(self):
        tmp = self.tmp
        srv = ThreadingHTTPServer(("127.0.0.1", 0), FakeAgent)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        info = {"addr": f"127.0.0.1:{srv.server_address[1]}", "token": FakeAgent.token, "pid": os.getpid(),
                "version": "0.1.0"}
        try:
            (tmp / "agent.json").write_text(json.dumps(info), encoding="utf-8")
            code, out, err = run("--data-dir", str(tmp), "status")
            self.assertEqual(code, 0, err)
            self.assertIn("ufs-agent service 0.1.0", out)
            self.assertIn("Office", out)
            self.assertIn("abcdef01", out)
            self.assertTrue(any(c["cmd"] == "vault.list" for c in FakeAgent.calls))

            (tmp / "agent.json").write_text(json.dumps(dict(info, token="wrong")), encoding="utf-8")
            code, out, err = run("--data-dir", str(tmp), "status")
            self.assertEqual(code, 3)
            self.assertIn("agent_auth", err)
        finally:
            srv.shutdown()
            srv.server_close()

        # The agent is gone but agent.json stayed: --agent says so instead of hanging.
        (tmp / "agent.json").write_text(json.dumps(info), encoding="utf-8")
        code, out, err = run("--data-dir", str(tmp), "--agent", "status")
        self.assertEqual(code, 1)
        self.assertIn("not running", err)


class FakeAgent(BaseHTTPRequestHandler):
    token = "secret-token"
    calls: list = []

    def log_message(self, *a):
        pass

    def _auth(self) -> bool:
        if self.headers.get("Authorization") != "Bearer " + self.token:
            self.send_response(401)
            self.end_headers()
            self.wfile.write(b"unauthorized")
            return False
        return True

    def do_POST(self):
        if not self._auth():
            return
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        FakeAgent.calls.append(req)
        if req["cmd"] == "vault.list":
            body = {"ok": True, "result": [{"vault": "abcdef0123", "name": "Office", "kind": "webdav", "open": True,
                                            "folders": 2, "open_questions": 1, "last_sync_ms": 0}]}
        elif req["cmd"] == "version":
            body = {"ok": True, "result": {"version": "test"}}
        else:
            body = {"ok": False, "error": {"code": "unknown_command", "message": req["cmd"]}}
        data = json.dumps(body).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)



if __name__ == "__main__":
    unittest.main()

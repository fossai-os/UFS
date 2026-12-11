// Needs the core library: set UFS_LIB to ufs.dll / libufs.so / libufs.dylib.
const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const crypto = require("crypto");
const { Ufs, UfsError, storage, nativeVersion } = require("../dist/index.js");

const tmp = (tag) => fs.mkdtempSync(path.join(os.tmpdir(), `ufs-node-${tag}-`));
const open = (name) => Ufs.open({ dataDir: tmp("d"), secretStore: "file", deviceName: name });

test("version and errors", () => {
  assert.ok(nativeVersion());
  const u = open("PC");
  try {
    assert.strictEqual(u.call("version").protocol, 1);
    assert.throws(() => u.call("no.such"), (e) => e instanceof UfsError && e.code === "unknown_command");
  } finally {
    u.close();
  }
});

test("two computers", async () => {
  const st = storage.memory("node-" + crypto.randomUUID());
  const fa = tmp("fa"), fb = tmp("fb");
  const a = open("PC-A"), b = open("PC-B");
  const events = [];
  a.on("*", (e) => events.push(e));
  try {
    const v = await a.callAsync("vault.create", { storage: st, name: "Дом", password: "pw", insecure_fast_kdf: true });
    assert.strictEqual(v.recovery_phrase.split(" ").length, 24);
    const { folder } = a.call("folder.add", { vault: v.vault, local_path: fa, name: "Docs" });
    fs.writeFileSync(path.join(fa, "hello.txt"), "привет");
    await a.callAsync("sync.now", { vault: v.vault });

    await assert.rejects(b.callAsync("vault.open", { storage: st, password: "bad" }), (e) => e.code === "wrong_secret");
    assert.strictEqual((await b.callAsync("vault.open", { storage: st, password: "pw" })).vault, v.vault);
    assert.strictEqual(b.call("folder.list", { vault: v.vault })[0].name, "Docs");
    assert.strictEqual(b.call("folder.connect", { vault: v.vault, folder, local_path: fb }).result, "connected");
    await b.callAsync("sync.now", { vault: v.vault });
    assert.strictEqual(fs.readFileSync(path.join(fb, "hello.txt"), "utf8"), "привет");

    fs.writeFileSync(path.join(fa, "hello.txt"), "A");
    fs.writeFileSync(path.join(fb, "hello.txt"), "BB");
    await a.callAsync("sync.now", { vault: v.vault });
    await b.callAsync("sync.now", { vault: v.vault });
    const [q] = b.call("questions.list");
    assert.strictEqual(q.kind, "file_conflict");
    await b.callAsync("questions.answer", { vault: v.vault, question: q.id, choice: "keep_both" });
    await b.callAsync("sync.now", { vault: v.vault });
    assert.strictEqual(fs.readdirSync(fb).length, 2);
    await new Promise((r) => setTimeout(r, 50));
    assert.ok(events.some((e) => e.event === "vault.opened"));
  } finally {
    a.close();
    b.close();
  }
});

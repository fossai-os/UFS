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
  let removedCalls = 0;
  const removed = () => removedCalls++;
  a.on("*", removed).off("*", removed);
  let c;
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
    assert.strictEqual((await b.syncNow(v.vault))[v.vault].ok, true);
    assert.strictEqual(fs.readFileSync(path.join(fb, "hello.txt"), "utf8"), "привет");
    const devices = await b.devices(v.vault);
    assert.strictEqual(devices.length, 2);
    assert.ok(devices[0].this_computer);

    // History: the file on B is replaced by a download, the old text goes to history.
    fs.writeFileSync(path.join(fa, "hello.txt"), "v2");
    await a.syncNow(v.vault);
    await b.syncNow(v.vault);
    assert.strictEqual(fs.readFileSync(path.join(fb, "hello.txt"), "utf8"), "v2");
    const versions = await b.history(v.vault, folder);
    assert.strictEqual(versions.length, 1);
    assert.strictEqual(versions[0].path, "hello.txt");
    assert.strictEqual(versions[0].reason, "replaced");
    const restored = await b.restore(v.vault, versions[0].id);
    assert.strictEqual(fs.readFileSync(restored, "utf8"), "привет");
    fs.unlinkSync(restored);

    // New access data must open the same vault.
    await assert.rejects(b.setStorage(v.vault, storage.memory("node-other-" + crypto.randomUUID())), (e) => e instanceof UfsError);

    // Recovery phrase: renew, then open on a third computer with the new one.
    const phrase = await a.renewRecoveryPhrase(v.vault);
    assert.strictEqual(phrase.split(" ").length, 24);
    assert.notStrictEqual(phrase, v.recovery_phrase);
    c = open("PC-C");
    await assert.rejects(c.openVault(st, { recoveryPhrase: v.recovery_phrase }), (e) => e.code === "wrong_secret");
    assert.strictEqual(await c.openVault(st, { recoveryPhrase: phrase }, "PC-C2"), v.vault);
    assert.strictEqual((await c.folders(v.vault))[0].name, "Docs");

    fs.writeFileSync(path.join(fa, "hello.txt"), "A");
    fs.writeFileSync(path.join(fb, "hello.txt"), "BB");
    await a.callAsync("sync.now", { vault: v.vault });
    await b.callAsync("sync.now", { vault: v.vault });
    const [q] = await b.questions(v.vault);
    assert.strictEqual(q.kind, "file_conflict");
    assert.strictEqual(q.choices.length, 3);
    await b.answer(v.vault, q.id, "keep_both");
    await b.callAsync("sync.now", { vault: v.vault });
    assert.strictEqual(fs.readdirSync(fb).length, 2);
    await new Promise((r) => setTimeout(r, 50));
    assert.ok(events.some((e) => e.event === "vault.opened" && e.name === "vault.opened"));
    assert.strictEqual(removedCalls, 0);
  } finally {
    a.close();
    b.close();
    c?.close();
  }
});

test("typed wrappers on one computer", async () => {
  const u = open("PC");
  try {
    const v = await u.callAsync("vault.create", { storage: storage.memory("node-" + crypto.randomUUID()), name: "One", password: "pw", insecure_fast_kdf: true });
    assert.strictEqual((await u.vaults()).length, 1);
    assert.strictEqual((await u.getVault(v.vault)).name, "One");
    assert.strictEqual((await u.knownFolders()).length, 6);
    const id = await u.addFolder(v.vault, tmp("one"), "One");
    await u.pauseFolder(v.vault, id, true);
    await u.setFolderSettings(v.vault, id, { direction: "upload_only" });
    assert.strictEqual((await u.folders(v.vault))[0].settings.direction, "upload_only");
    assert.strictEqual(typeof (await u.syncStatus()).running, "boolean");
    await u.forgetVault(v.vault);
    assert.strictEqual((await u.vaults()).length, 0);
  } finally {
    u.close();
  }
});

test("storage helpers omit empty values", () => {
  assert.deepStrictEqual(storage.svn("https://x/svn"), { type: "svn", url: "https://x/svn" });
  assert.deepStrictEqual(storage.googleDrive("t", undefined, "id"), { type: "gdrive", access_token: "t", client_id: "id" });
  assert.strictEqual(storage.github("me", "r", "t", false).create_repo, false);
});

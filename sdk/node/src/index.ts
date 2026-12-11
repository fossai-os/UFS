/**
 * UFS (Unattended File Sync) for Node.js.
 *
 * ```ts
 * import { Ufs, storage } from "ufs-sync";
 * const ufs = Ufs.open({ startSync: true });
 * const v = await ufs.callAsync("vault.create", { storage: storage.webdav(url, user, appPassword, "nextcloud"), name: "Home", password });
 * ufs.on("questions.changed", (e) => console.log("open questions:", e.data.open));
 * ```
 *
 * Every command of docs/api.md is available through `call` / `callAsync`.
 * The core library is found through UFS_LIB, then `native/` next to this package.
 */
import koffi from "koffi";
import * as fs from "fs";
import * as path from "path";

export class UfsError extends Error {
  constructor(public readonly code: string, message: string) {
    super(`${code}: ${message}`);
    this.name = "UfsError";
  }
}

export interface UfsEvent {
  /** Event name (`sync.finished`, `questions.changed`, …). Same value as `event`. */
  name: string;
  /** Event name as sent by the core; kept for compatibility, prefer `name`. */
  event: string;
  vault?: string;
  data?: any;
}

/** A storage description (see docs/api.md, "storage"); build it with `storage.*`. */
export type Storage = Record<string, unknown>;

/** Vault secret: the password or the 24-word recovery phrase (exactly one). A string is a password. */
export type VaultSecret = string | { password: string } | { recoveryPhrase: string };

export interface CreatedVault {
  vault: string;
  /** 24 words: show them to the user and ask to write them down. */
  recovery_phrase: string;
}

export interface Device {
  device: string;
  name: string;
  last_seen_ms: number;
  this_computer: boolean;
}

export interface KnownFolder {
  known: string;
  name: string;
  path: string;
}

export interface Folder {
  id: string;
  name: string;
  known?: string | null;
  local_path?: string | null;
  state: string;
  settings: Record<string, any>;
  files: number;
  bytes: number;
  open_questions: number;
}

export interface Choice {
  id: string;
  label: string;
  description: string;
}

export interface Question {
  id: string;
  vault: string;
  kind: "file_conflict" | "mass_delete" | "first_connect" | "bad_name" | string;
  title: string;
  explanation: string;
  choices: Choice[];
  data?: any;
  [field: string]: any;
}

export interface Version {
  id: number;
  folder: string;
  path: string;
  reason: string;
  time_ms: number;
  size: number;
}

export interface SyncOutcome {
  ok: boolean;
  report?: any;
  error?: { code: string; message: string };
}

function secretArgs(secret: VaultSecret): Record<string, unknown> {
  if (typeof secret === "string") return { password: secret };
  if ("password" in secret) return { password: secret.password };
  return { recovery_phrase: secret.recoveryPhrase };
}

/** Drops undefined / null fields (never send empty optional values). */
function clean<T extends Record<string, unknown>>(o: T): T {
  for (const k of Object.keys(o)) if (o[k] === undefined || o[k] === null) delete o[k];
  return o;
}

export interface UfsConfig {
  /** Data folder (indexes, history). Default: %LOCALAPPDATA%\UFS, ~/.local/share/UFS. */
  dataDir?: string;
  /** "os" (DPAPI / Keychain) or "file". */
  secretStore?: "os" | "file";
  deviceName?: string;
  lang?: "ru" | "en";
  startSync?: boolean;
}

interface Lib {
  version: () => string;
  init: (cfg: string, cb: unknown, user: number) => unknown;
  lastError: () => unknown;
  call: (h: unknown, req: string) => unknown;
  callAsync: (h: unknown, req: string, cb: unknown, user: number) => void;
  free: (p: unknown) => void;
  shutdown: (h: unknown) => void;
  cbType: koffi.IKoffiCType;
}

let lib: Lib | undefined;

function libFile(): string {
  if (process.env.UFS_LIB) return process.env.UFS_LIB;
  const name = process.platform === "win32" ? "ufs.dll" : process.platform === "darwin" ? "libufs.dylib" : "libufs.so";
  const bundled = path.join(__dirname, "..", "native", name);
  return fs.existsSync(bundled) ? bundled : name;
}

function load(): Lib {
  if (lib) return lib;
  const l = koffi.load(libFile());
  const proto = koffi.proto("void ufs_callback(intptr_t user, const char *json)");
  lib = {
    version: l.func("const char *ufs_version()"),
    init: l.func("void *ufs_init(const char *cfg, ufs_callback *cb, intptr_t user)"),
    lastError: l.func("void *ufs_last_error()"),
    call: l.func("void *ufs_call(void *h, const char *req)"),
    callAsync: l.func("void ufs_call_async(void *h, const char *req, ufs_callback *cb, intptr_t user)"),
    free: l.func("void ufs_free(void *s)"),
    shutdown: l.func("void ufs_shutdown(void *h)"),
    cbType: koffi.pointer(proto),
  };
  return lib;
}

function take(l: Lib, p: unknown): string | null {
  if (!p) return null;
  try {
    return koffi.decode(p, "char", -1) as string;
  } finally {
    l.free(p);
  }
}

/** Version of the native library. */
export function nativeVersion(): string {
  return load().version();
}

const clients = new Map<number, Ufs>();
const pending = new Map<number, (text: string) => void>();
let nextKey = 0;
let eventCb: unknown;
let doneCb: unknown;

function callbacks(l: Lib) {
  if (!eventCb) {
    eventCb = koffi.register((user: number, json: string) => {
      const c = clients.get(Number(user));
      if (!c) return;
      try {
        c.dispatch(JSON.parse(json));
      } catch {
        /* never throw into native code */
      }
    }, l.cbType);
    doneCb = koffi.register((user: number, json: string) => {
      const k = Number(user);
      const r = pending.get(k);
      pending.delete(k);
      r?.(json);
    }, l.cbType);
  }
}

function unwrap(text: string): any {
  const r = JSON.parse(text);
  if (r.ok) return r.result;
  throw new UfsError(r.error?.code ?? "internal", r.error?.message ?? text);
}

/** UFS running inside this process. Call `close()` to stop synchronization. */
export class Ufs {
  private handle: unknown;
  private ids = 0;
  private readonly key: number;
  private readonly handlers = new Map<string, Set<(e: UfsEvent) => void>>();

  private constructor(key: number) {
    this.key = key;
  }

  static open(config: UfsConfig = {}): Ufs {
    const l = load();
    callbacks(l);
    const cfg: Record<string, unknown> = { start_sync: !!config.startSync };
    if (config.dataDir) cfg.data_dir = config.dataDir;
    if (config.secretStore) cfg.secret_store = config.secretStore;
    if (config.deviceName) cfg.device_name = config.deviceName;
    if (config.lang) cfg.lang = config.lang;
    const key = ++nextKey;
    const u = new Ufs(key);
    clients.set(key, u);
    const h = l.init(JSON.stringify(cfg), eventCb, key);
    if (!h) {
      clients.delete(key);
      throw new UfsError("init_failed", take(l, l.lastError()) ?? "UFS failed to start");
    }
    u.handle = h;
    return u;
  }

  /**
   * Subscribes to an event name (`sync.finished`, `questions.changed`, …) or `*` for all.
   * Handlers run on the Node.js main thread (koffi queues the native call to the event loop).
   * Unsubscribe with `off(event, handler)`.
   */
  on(event: string, handler: (e: UfsEvent) => void): this {
    if (!this.handlers.has(event)) this.handlers.set(event, new Set());
    this.handlers.get(event)!.add(handler);
    return this;
  }

  off(event: string, handler: (e: UfsEvent) => void): this {
    this.handlers.get(event)?.delete(handler);
    return this;
  }

  /** @internal */
  dispatch(e: UfsEvent) {
    e.name = e.event;
    for (const k of [e.event, "*"])
      for (const h of [...(this.handlers.get(k) ?? [])]) {
        try {
          h(e);
        } catch {
          /* one failing handler must not stop the others */
        }
      }
  }

  private request(cmd: string, args?: Record<string, unknown>): string {
    if (!this.handle) throw new UfsError("closed", "client is closed");
    const a: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(args ?? {})) if (v !== undefined && v !== null) a[k] = v;
    return JSON.stringify({ id: ++this.ids, cmd, args: a });
  }

  /** Runs a command and blocks until it finishes (fine for quick commands). */
  call(cmd: string, args?: Record<string, unknown>): any {
    const l = load();
    return unwrap(take(l, l.call(this.handle, this.request(cmd, args)))!);
  }

  /** Runs a command on a UFS thread; use it for sync and anything touching the network. */
  callAsync(cmd: string, args?: Record<string, unknown>): Promise<any> {
    const l = load();
    const req = this.request(cmd, args);
    return new Promise((resolve, reject) => {
      const k = ++nextKey;
      pending.set(k, (text) => {
        try {
          resolve(unwrap(text));
        } catch (e) {
          reject(e);
        }
      });
      l.callAsync(this.handle, req, doneCb, k);
    });
  }

  // ------------------------------------------------------------------------------------------
  // Typed commands. They return Promises (run on a UFS thread through callAsync) and reject
  // with UfsError. Field names of results are as in docs/api.md.

  /** vault.create. Returns the vault id and the recovery phrase (show it to the user). */
  createVault(storage: Storage, name: string, password: string, deviceName?: string): Promise<CreatedVault> {
    return this.callAsync("vault.create", { storage, name, password, device_name: deviceName });
  }

  /** vault.open: connects this computer to an existing vault. Returns the vault id. */
  async openVault(storage: Storage, secret: VaultSecret, deviceName?: string): Promise<string> {
    return (await this.callAsync("vault.open", { storage, ...secretArgs(secret), device_name: deviceName })).vault;
  }

  /** vault.unlock: enter the password / recovery phrase again when the key on this computer is lost. */
  async unlockVault(vault: string, secret: VaultSecret): Promise<void> {
    await this.callAsync("vault.unlock", { vault, ...secretArgs(secret) });
  }

  /** vault.list */
  vaults(): Promise<any[]> {
    return this.callAsync("vault.list");
  }

  /** vault.get */
  getVault(vault: string): Promise<any> {
    return this.callAsync("vault.get", { vault });
  }

  /** vault.set_storage: new access data; kept only if it opens the same vault, otherwise rejects. */
  async setStorage(vault: string, storage: Storage): Promise<void> {
    await this.callAsync("vault.set_storage", { vault, storage });
  }

  /** vault.forget: disconnects this computer (data in the storage stays). */
  async forgetVault(vault: string): Promise<void> {
    await this.callAsync("vault.forget", { vault });
  }

  /** vault.change_password */
  async changePassword(vault: string, newPassword: string): Promise<void> {
    await this.callAsync("vault.change_password", { vault, new_password: newPassword });
  }

  /** vault.renew_recovery: returns the new 24-word phrase; the old one stops working. */
  async renewRecoveryPhrase(vault: string): Promise<string> {
    return (await this.callAsync("vault.renew_recovery", { vault })).recovery_phrase;
  }

  /** vault.devices: this computer first. */
  devices(vault: string): Promise<Device[]> {
    return this.callAsync("vault.devices", { vault });
  }

  /** vault.capacity: {total, used, free, max_object, soft_limit, hard_limit, notes} */
  capacity(vault: string): Promise<any> {
    return this.callAsync("vault.capacity", { vault });
  }

  /** storage.test: {kind, location, has_vault, capacity} */
  testStorage(storage: Storage): Promise<any> {
    return this.callAsync("storage.test", { storage });
  }

  /** known_folders.list */
  knownFolders(): Promise<KnownFolder[]> {
    return this.callAsync("known_folders.list");
  }

  /** folder.list */
  folders(vault: string): Promise<Folder[]> {
    return this.callAsync("folder.list", { vault });
  }

  /** folder.add with a local path. Returns the folder id. */
  async addFolder(vault: string, localPath: string, name?: string, settings?: Record<string, unknown>): Promise<string> {
    return (await this.callAsync("folder.add", { vault, local_path: localPath, name, settings })).folder;
  }

  /** folder.add with a known folder: desktop, documents, downloads, pictures, music, videos. Returns the folder id. */
  async addKnownFolder(vault: string, known: string, name?: string): Promise<string> {
    return (await this.callAsync("folder.add", { vault, known, name })).folder;
  }

  /**
   * folder.connect. Returns the question id when the local folder already has files
   * (`needs_answer`: answer it with `answer`), `null` when the folder is connected.
   */
  async connectFolder(vault: string, folder: string, localPath?: string): Promise<string | null> {
    const r = await this.callAsync("folder.connect", { vault, folder, local_path: localPath });
    return r?.result === "needs_answer" ? r.question : null;
  }

  /** folder.disconnect: stops syncing on this computer (files stay). */
  async disconnectFolder(vault: string, folder: string): Promise<void> {
    await this.callAsync("folder.disconnect", { vault, folder });
  }

  /** folder.pause */
  async pauseFolder(vault: string, folder: string, paused: boolean): Promise<void> {
    await this.callAsync("folder.pause", { vault, folder, paused });
  }

  /** folder.settings: direction, ignore, default_ignores, developer_ignores, max_file_size, exclude_shortcuts. */
  async setFolderSettings(vault: string, folder: string, settings: Record<string, unknown>): Promise<void> {
    await this.callAsync("folder.settings", { vault, folder, settings });
  }

  /** sync.now: one vault or all; outcomes keyed by vault id. */
  syncNow(vault?: string): Promise<Record<string, SyncOutcome>> {
    return this.callAsync("sync.now", { vault });
  }

  /** sync.start: background sync (folder watching and storage polling). */
  async startSync(): Promise<void> {
    await this.callAsync("sync.start");
  }

  /** sync.stop */
  async stopSync(): Promise<void> {
    await this.callAsync("sync.stop");
  }

  /** sync.status: {running, paused, vaults} */
  syncStatus(): Promise<any> {
    return this.callAsync("sync.status");
  }

  /** settings.get */
  settings(): Promise<any> {
    return this.callAsync("settings.get");
  }

  /** settings.set: the given fields; returns the new settings. */
  setSettings(changes: Record<string, unknown>): Promise<any> {
    return this.callAsync("settings.set", changes);
  }

  /** questions.list: one vault or all. */
  questions(vault?: string): Promise<Question[]> {
    return this.callAsync("questions.list", { vault });
  }

  /** questions.answer with a choice id of the question. */
  answer(vault: string, question: string, choice: string, applyToSimilar = false): Promise<any> {
    return this.callAsync("questions.answer", { vault, question, choice, apply_to_similar: applyToSimilar });
  }

  /** history.list: saved earlier versions. */
  history(vault: string, folder?: string, path?: string): Promise<Version[]> {
    return this.callAsync("history.list", { vault, folder, path });
  }

  /** history.restore: copies the version back; returns the restored file path. */
  async restore(vault: string, versionId: number): Promise<string> {
    return (await this.callAsync("history.restore", { vault, id: versionId })).path;
  }

  close(): void {
    const h = this.handle;
    this.handle = undefined;
    if (h) {
      load().shutdown(h);
      clients.delete(this.key);
    }
  }
}

const gdrive = (access_token: string, refresh_token?: string, client_id?: string, client_secret?: string): Storage =>
  clean({ type: "gdrive", access_token, refresh_token, client_id, client_secret });

/** Storage descriptions for vault.create / vault.open (see docs/api.md). */
export const storage = {
  local: (p: string): Storage => ({ type: "local", path: p }),
  /** flavor: generic, nextcloud, owncloud, mail_ru, yandex */
  webdav: (url: string, user: string, password: string, flavor = "generic"): Storage => ({ type: "webdav", url, user, password, flavor }),
  github: (owner: string, repo: string, token: string, createRepo = true): Storage => ({ type: "github", owner, repo, token, create_repo: createRepo }),
  /** provider: gitlab, gitea, forgejo, gogs, bitbucket, git */
  git: (url: string, user: string, passwordOrToken: string, provider = "git"): Storage => ({
    type: "git", url, provider, auth: { type: "password", user, password: passwordOrToken },
  }),
  /** privateKeyPath: path to the private key file. */
  gitSsh: (url: string, user: string, privateKeyPath: string, provider = "git"): Storage => ({
    type: "git", url, provider, auth: { type: "ssh_key", user, private_key: privateKeyPath },
  }),
  svn: (url: string, user?: string, password?: string): Storage => clean({ type: "svn", url, user, password }),
  yandex: (access_token: string, refresh_token?: string, client_id?: string): Storage =>
    clean({ type: "yandex", access_token, refresh_token, client_id }),
  gdrive,
  googleDrive: gdrive,
  /** In-process storage for tests and examples. */
  memory: (name: string): Storage => ({ type: "memory", name }),
};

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
  event: string;
  vault?: string;
  data?: any;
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

  /** Subscribes to an event name (`sync.finished`, `questions.changed`, …) or `*` for all. */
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
    for (const k of [e.event, "*"]) for (const h of this.handlers.get(k) ?? []) h(e);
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

  close(): void {
    const h = this.handle;
    this.handle = undefined;
    if (h) {
      load().shutdown(h);
      clients.delete(this.key);
    }
  }
}

/** Storage descriptions for vault.create / vault.open (see docs/api.md). */
export const storage = {
  local: (p: string) => ({ type: "local", path: p }),
  /** flavor: generic, nextcloud, owncloud, mail_ru, yandex */
  webdav: (url: string, user: string, password: string, flavor = "generic") => ({ type: "webdav", url, user, password, flavor }),
  github: (owner: string, repo: string, token: string) => ({ type: "github", owner, repo, token, create_repo: true }),
  /** provider: gitlab, gitea, forgejo, gogs, bitbucket, git */
  git: (url: string, user: string, passwordOrToken: string, provider = "git") => ({
    type: "git", url, provider, auth: { type: "password", user, password: passwordOrToken },
  }),
  gitSsh: (url: string, user: string, privateKey: string, provider = "git") => ({
    type: "git", url, provider, auth: { type: "ssh_key", user, private_key: privateKey },
  }),
  svn: (url: string, user?: string, password?: string) => ({ type: "svn", url, user, password }),
  yandex: (access_token: string, refresh_token?: string, client_id?: string) => ({ type: "yandex", access_token, refresh_token, client_id }),
  gdrive: (access_token: string, refresh_token?: string, client_id?: string, client_secret?: string) => ({
    type: "gdrive", access_token, refresh_token, client_id, client_secret,
  }),
  /** In-process storage for tests and examples. */
  memory: (name: string) => ({ type: "memory", name }),
};

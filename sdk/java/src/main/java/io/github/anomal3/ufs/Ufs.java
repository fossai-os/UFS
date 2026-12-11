package io.github.anomal3.ufs;

import com.google.gson.Gson;
import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.sun.jna.Pointer;

import java.util.List;
import java.util.Map;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.Consumer;

/**
 * UFS running inside this process. Thread-safe; close it to stop synchronization.
 *
 * <pre>{@code
 * try (Ufs ufs = Ufs.open(new Ufs.Config().startSync(true))) {
 *     JsonObject v = ufs.createVault(Storage.webdav(url, user, appPassword, "nextcloud"), "Home", password);
 *     ufs.addKnownFolder(v.get("vault").getAsString(), "desktop");
 * }
 * }</pre>
 *
 * Every command of docs/api.md is available through {@link #call(String, JsonObject)}.
 */
public final class Ufs implements AutoCloseable {
    /** Background event: name ({@code sync.finished}…), vault id or null, data. */
    public record Event(String name, String vault, JsonElement data) {}

    /** How to start UFS; unset values use defaults. */
    public static final class Config {
        final JsonObject json = new JsonObject();

        public Config dataDir(String v) { json.addProperty("data_dir", v); return this; }
        /** "os" (DPAPI / Keychain) or "file". */
        public Config secretStore(String v) { json.addProperty("secret_store", v); return this; }
        public Config deviceName(String v) { json.addProperty("device_name", v); return this; }
        /** "ru" or "en". */
        public Config lang(String v) { json.addProperty("lang", v); return this; }
        public Config startSync(boolean v) { json.addProperty("start_sync", v); return this; }
    }

    private static NativeUfs lib;
    private static final Map<Long, Ufs> CLIENTS = new ConcurrentHashMap<>();
    private static final Map<Long, CompletableFuture<String>> PENDING = new ConcurrentHashMap<>();
    private static final AtomicLong KEYS = new AtomicLong();
    // Kept in static fields so they are never garbage-collected while native code holds them.
    private static final NativeUfs.Cb EVENT_CB = (user, json) -> onEvent(Pointer.nativeValue(user), NativeUfs.str(json));
    private static final NativeUfs.Cb DONE_CB = (user, json) -> {
        CompletableFuture<String> f = PENDING.remove(Pointer.nativeValue(user));
        if (f != null) f.complete(NativeUfs.str(json));
    };

    private final long key;
    private final AtomicLong ids = new AtomicLong();
    private final List<Consumer<Event>> handlers = new CopyOnWriteArrayList<>();
    private volatile Pointer handle;

    private static synchronized NativeUfs lib() {
        if (lib == null) lib = NativeUfs.load();
        return lib;
    }

    /** Version of the native library. */
    public static String nativeVersion() {
        return NativeUfs.str(lib().ufs_version());
    }

    private Ufs(long key) {
        this.key = key;
    }

    public static Ufs open(Config config) {
        NativeUfs l = lib();
        long key = KEYS.incrementAndGet();
        Ufs u = new Ufs(key);
        CLIENTS.put(key, u);
        Pointer h = l.ufs_init(NativeUfs.utf8z((config == null ? new Config() : config).json.toString()), EVENT_CB, new Pointer(key));
        if (h == null) {
            CLIENTS.remove(key);
            Pointer e = l.ufs_last_error();
            String msg = NativeUfs.str(e);
            if (e != null) l.ufs_free(e);
            throw new UfsException("init_failed", msg == null ? "UFS failed to start" : msg);
        }
        u.handle = h;
        return u;
    }

    /** Adds an event handler; it runs on a UFS background thread. Remove it with {@link #removeEventHandler}. */
    public void onEvent(Consumer<Event> handler) {
        handlers.add(handler);
    }

    /** Removes a handler added by {@link #onEvent}; returns false if it was not registered. */
    public boolean removeEventHandler(Consumer<Event> handler) {
        return handlers.remove(handler);
    }

    private static void onEvent(long key, String json) {
        Ufs u = CLIENTS.get(key);
        if (u == null || json == null) return;
        try {
            JsonObject o = JsonParser.parseString(json).getAsJsonObject();
            Event e = new Event(o.get("event").getAsString(), o.has("vault") && !o.get("vault").isJsonNull() ? o.get("vault").getAsString() : null, o.get("data"));
            for (Consumer<Event> h : u.handlers) h.accept(e);
        } catch (RuntimeException ignored) {
            // never throw into native code
        }
    }

    private byte[] request(String cmd, JsonObject args) {
        JsonObject r = new JsonObject();
        r.addProperty("id", ids.incrementAndGet());
        r.addProperty("cmd", cmd);
        r.add("args", args == null ? new JsonObject() : args);
        return NativeUfs.utf8z(r.toString());
    }

    private static JsonElement unwrap(String text) {
        JsonObject r = JsonParser.parseString(text).getAsJsonObject();
        if (r.get("ok").getAsBoolean()) return r.get("result");
        JsonObject e = r.getAsJsonObject("error");
        throw new UfsException(e.get("code").getAsString(), e.get("message").getAsString());
    }

    private Pointer h() {
        Pointer h = handle;
        if (h == null) throw new UfsException("closed", "client is closed");
        return h;
    }

    /** Runs any command from docs/api.md and returns its result. */
    public JsonElement call(String cmd, JsonObject args) {
        Pointer p = lib.ufs_call(h(), request(cmd, args));
        try {
            return unwrap(NativeUfs.str(p));
        } finally {
            lib.ufs_free(p);
        }
    }

    public JsonElement call(String cmd) {
        return call(cmd, null);
    }

    /** Runs a command on a UFS thread without blocking the caller. */
    public CompletableFuture<JsonElement> callAsync(String cmd, JsonObject args) {
        long k = KEYS.incrementAndGet();
        CompletableFuture<String> f = new CompletableFuture<>();
        PENDING.put(k, f);
        lib.ufs_call_async(h(), request(cmd, args), DONE_CB, new Pointer(k));
        return f.thenApply(Ufs::unwrap);
    }

    // ---- convenience ------------------------------------------------------------------------

    private static final Gson GSON = new Gson();

    static JsonObject args(Object... kv) {
        JsonObject o = new JsonObject();
        for (int i = 0; i + 1 < kv.length; i += 2) {
            Object v = kv[i + 1];
            if (v == null) continue;
            o.add((String) kv[i], v instanceof JsonElement je ? je : GSON.toJsonTree(v));
        }
        return o;
    }

    private static JsonObject obj(JsonElement e) {
        return e == null || e.isJsonNull() ? new JsonObject() : e.getAsJsonObject();
    }

    private static JsonArray arr(JsonElement e) {
        return e == null || e.isJsonNull() ? new JsonArray() : e.getAsJsonArray();
    }

    private static JsonObject secret(String password, String recoveryPhrase) {
        if ((password == null) == (recoveryPhrase == null))
            throw new IllegalArgumentException("give exactly one of password / recoveryPhrase");
        return args("password", password, "recovery_phrase", recoveryPhrase);
    }

    private static JsonObject with(JsonObject base, Object... kv) {
        JsonObject o = args(kv);
        for (Map.Entry<String, JsonElement> e : base.entrySet()) o.add(e.getKey(), e.getValue());
        return o;
    }

    // ---- vaults ---------------------------------------------------------------------------------

    /** Returns {vault, recovery_phrase}: show the 24 words and ask the user to write them down. */
    public JsonObject createVault(JsonObject storage, String name, String password) {
        return createVault(storage, name, password, null);
    }

    /** Like {@link #createVault(JsonObject, String, String)}; deviceName may be null (computer name). */
    public JsonObject createVault(JsonObject storage, String name, String password, String deviceName) {
        return call("vault.create", args("storage", storage, "name", name, "password", password, "device_name", deviceName)).getAsJsonObject();
    }

    /** Connects this computer to an existing vault; returns its id. */
    public String openVault(JsonObject storage, String password) {
        return openVault(storage, password, null, null);
    }

    /**
     * Connects this computer to an existing vault with the password or the 24-word recovery phrase
     * (exactly one of them, the other is null); returns the vault id. deviceName may be null.
     */
    public String openVault(JsonObject storage, String password, String recoveryPhrase, String deviceName) {
        JsonObject a = with(secret(password, recoveryPhrase), "storage", storage, "device_name", deviceName);
        return call("vault.open", a).getAsJsonObject().get("vault").getAsString();
    }

    /** Connects this computer to an existing vault with the 24-word recovery phrase; returns its id. */
    public String openVaultWithRecoveryPhrase(JsonObject storage, String recoveryPhrase) {
        return openVault(storage, null, recoveryPhrase, null);
    }

    /** Unlocks a registered vault whose key is lost on this computer. */
    public void unlockVault(String vault, String password) {
        unlockVault(vault, password, null);
    }

    /** Unlocks with the password or the recovery phrase (exactly one, the other is null). */
    public void unlockVault(String vault, String password, String recoveryPhrase) {
        call("vault.unlock", with(secret(password, recoveryPhrase), "vault", vault));
    }

    public JsonArray vaults() { return call("vault.list").getAsJsonArray(); }

    /** One element of {@link #vaults()}. */
    public JsonObject vault(String vault) { return call("vault.get", args("vault", vault)).getAsJsonObject(); }

    /** New access data (token, app password, moved server); kept only if it opens the same vault. */
    public void setStorage(String vault, JsonObject storage) { call("vault.set_storage", args("vault", vault, "storage", storage)); }

    /** Disconnects this computer from the vault (data in the storage is not touched). */
    public void forgetVault(String vault) { call("vault.forget", args("vault", vault)); }

    public void changePassword(String vault, String newPassword) {
        call("vault.change_password", args("vault", vault, "new_password", newPassword));
    }

    /** Returns the new 24-word recovery phrase; the old one stops working. */
    public String renewRecoveryPhrase(String vault) {
        return call("vault.renew_recovery", args("vault", vault)).getAsJsonObject().get("recovery_phrase").getAsString();
    }

    /** [{device, name, last_seen_ms, this_computer}]. */
    public JsonArray devices(String vault) { return call("vault.devices", args("vault", vault)).getAsJsonArray(); }

    /** {total, used, free, max_object, soft_limit, hard_limit, notes}. */
    public JsonObject capacity(String vault) { return call("vault.capacity", args("vault", vault)).getAsJsonObject(); }

    /** {kind, location, has_vault, capacity}: checks access before creating a vault. */
    public JsonObject testStorage(JsonObject storage) { return call("storage.test", args("storage", storage)).getAsJsonObject(); }

    // ---- folders --------------------------------------------------------------------------------

    /** [{known, name, path}]. */
    public JsonArray knownFolders() { return call("known_folders.list").getAsJsonArray(); }

    public JsonArray folders(String vault) { return call("folder.list", args("vault", vault)).getAsJsonArray(); }

    public String addFolder(String vault, String localPath) {
        return addFolder(vault, localPath, null, null);
    }

    public String addFolder(String vault, String localPath, String name) {
        return addFolder(vault, localPath, name, null);
    }

    /** name and settings may be null. Returns the folder id. */
    public String addFolder(String vault, String localPath, String name, JsonObject settings) {
        return call("folder.add", args("vault", vault, "local_path", localPath, "name", name, "settings", settings))
                .getAsJsonObject().get("folder").getAsString();
    }

    /** desktop, documents, downloads, pictures, music, videos. */
    public String addKnownFolder(String vault, String known) {
        return addKnownFolder(vault, known, null);
    }

    public String addKnownFolder(String vault, String known, String name) {
        return call("folder.add", args("vault", vault, "known", known, "name", name)).getAsJsonObject().get("folder").getAsString();
    }

    /** Connects to the default place for the folder; see {@link #connectFolder(String, String, String)}. */
    public String connectFolder(String vault, String folder) {
        return connectFolder(vault, folder, null);
    }

    /** Returns a question id when the local folder already has files, otherwise null. localPath may be null. */
    public String connectFolder(String vault, String folder, String localPath) {
        JsonObject r = call("folder.connect", args("vault", vault, "folder", folder, "local_path", localPath)).getAsJsonObject();
        return "needs_answer".equals(r.get("result").getAsString()) ? r.get("question").getAsString() : null;
    }

    /** Stops synchronizing the folder on this computer (files stay). */
    public void disconnectFolder(String vault, String folder) {
        call("folder.disconnect", args("vault", vault, "folder", folder));
    }

    public void pauseFolder(String vault, String folder, boolean paused) {
        call("folder.pause", args("vault", vault, "folder", folder, "paused", paused));
    }

    /** settings: direction, ignore, default_ignores, developer_ignores, max_file_size, exclude_shortcuts. */
    public void setFolderSettings(String vault, String folder, JsonObject settings) {
        call("folder.settings", args("vault", vault, "folder", folder, "settings", settings));
    }

    // ---- sync and settings ----------------------------------------------------------------------

    /** Synchronizes every vault now; result is keyed by vault id. */
    public JsonElement syncNow() { return syncNow(null); }

    /** vault may be null (all vaults). Result is keyed by vault id: {ok, report | error}. */
    public JsonElement syncNow(String vault) { return call("sync.now", args("vault", vault)); }
    public void startSync() { call("sync.start"); }
    public void stopSync() { call("sync.stop"); }

    /** {running, paused, vaults}. */
    public JsonObject syncStatus() { return obj(call("sync.status")); }

    /** Settings of this computer. */
    public JsonObject settings() { return obj(call("settings.get")); }

    /** Changes the given settings fields; returns the new settings. */
    public JsonObject setSettings(Map<String, ?> changes) {
        JsonObject a = new JsonObject();
        for (Map.Entry<String, ?> e : changes.entrySet()) {
            Object v = e.getValue();
            if (v != null) a.add(e.getKey(), v instanceof JsonElement je ? je : GSON.toJsonTree(v));
        }
        return setSettings(a);
    }

    public JsonObject setSettings(JsonObject changes) { return obj(call("settings.set", changes)); }

    // ---- questions ------------------------------------------------------------------------------

    public JsonArray questions() { return questions(null); }

    /** vault may be null (all vaults). */
    public JsonArray questions(String vault) { return arr(call("questions.list", args("vault", vault))); }

    public JsonElement answer(String vault, String question, String choice) {
        return answer(vault, question, choice, false);
    }

    public JsonElement answer(String vault, String question, String choice, boolean applyToSimilar) {
        return call("questions.answer", args("vault", vault, "question", question, "choice", choice, "apply_to_similar", applyToSimilar));
    }

    // ---- history --------------------------------------------------------------------------------

    public JsonArray history(String vault) { return history(vault, null, null); }

    /** [{id, folder, path, reason, time_ms, size}]; folder and path may be null. */
    public JsonArray history(String vault, String folder, String path) {
        return arr(call("history.list", args("vault", vault, "folder", folder, "path", path)));
    }

    /** Copies a version back into its folder; returns the restored path. */
    public String restore(String vault, long versionId) {
        return call("history.restore", args("vault", vault, "id", versionId)).getAsJsonObject().get("path").getAsString();
    }

    @Override
    public void close() {
        Pointer h;
        synchronized (this) {
            h = handle;
            handle = null;
        }
        if (h != null) {
            lib.ufs_shutdown(h);
            CLIENTS.remove(key);
        }
    }
}

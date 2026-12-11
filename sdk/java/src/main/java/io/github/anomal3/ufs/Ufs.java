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

    /** Adds an event handler; it runs on a UFS background thread. */
    public void onEvent(Consumer<Event> handler) {
        handlers.add(handler);
    }

    private static void onEvent(long key, String json) {
        Ufs u = CLIENTS.get(key);
        if (u == null || json == null) return;
        try {
            JsonObject o = JsonParser.parseString(json).getAsJsonObject();
            Event e = new Event(o.get("event").getAsString(), o.has("vault") ? o.get("vault").getAsString() : null, o.get("data"));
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

    /** Returns {vault, recovery_phrase}: show the 24 words and ask the user to write them down. */
    public JsonObject createVault(JsonObject storage, String name, String password) {
        return call("vault.create", args("storage", storage, "name", name, "password", password)).getAsJsonObject();
    }

    /** Connects this computer to an existing vault; returns its id. */
    public String openVault(JsonObject storage, String password) {
        return call("vault.open", args("storage", storage, "password", password)).getAsJsonObject().get("vault").getAsString();
    }

    public JsonArray vaults() { return call("vault.list").getAsJsonArray(); }

    public JsonArray folders(String vault) { return call("folder.list", args("vault", vault)).getAsJsonArray(); }

    public String addFolder(String vault, String localPath, String name) {
        return call("folder.add", args("vault", vault, "local_path", localPath, "name", name)).getAsJsonObject().get("folder").getAsString();
    }

    /** desktop, documents, downloads, pictures, music, videos. */
    public String addKnownFolder(String vault, String known) {
        return call("folder.add", args("vault", vault, "known", known)).getAsJsonObject().get("folder").getAsString();
    }

    /** Returns a question id when the local folder already has files, otherwise null. */
    public String connectFolder(String vault, String folder, String localPath) {
        JsonObject r = call("folder.connect", args("vault", vault, "folder", folder, "local_path", localPath)).getAsJsonObject();
        return "needs_answer".equals(r.get("result").getAsString()) ? r.get("question").getAsString() : null;
    }

    public JsonElement syncNow(String vault) { return call("sync.now", args("vault", vault)); }
    public void startSync() { call("sync.start"); }
    public void stopSync() { call("sync.stop"); }

    public JsonArray questions() { return call("questions.list").getAsJsonArray(); }

    public JsonElement answer(String vault, String question, String choice, boolean applyToSimilar) {
        return call("questions.answer", args("vault", vault, "question", question, "choice", choice, "apply_to_similar", applyToSimilar));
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

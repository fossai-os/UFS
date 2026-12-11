using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Ufs;

/// <summary>An error reported by UFS. <see cref="Code"/> is stable (see docs/api.md).</summary>
public sealed class UfsException : Exception
{
    /// <summary>Error code: <c>wrong_secret</c>, <c>vault_locked</c>, <c>storage_auth</c>… (docs/api.md).</summary>
    public string Code { get; }
    /// <summary>Creates an error with a code and a message.</summary>
    public UfsException(string code, string message) : base(message) => Code = code;
}

/// <summary>Event from UFS background work: <c>sync.finished</c>, <c>questions.changed</c>…</summary>
public sealed record UfsEvent(string Name, string? Vault, JsonNode? Data);

/// <summary>How to start UFS. Unset values use defaults.</summary>
public sealed class UfsConfig
{
    /// <summary>Data folder (indexes, history). Default: %LOCALAPPDATA%\UFS.</summary>
    public string? DataDir { get; set; }
    /// <summary><c>os</c> (DPAPI / Keychain) or <c>file</c>.</summary>
    public string? SecretStore { get; set; }
    /// <summary>How other computers see this one. Default: computer name.</summary>
    public string? DeviceName { get; set; }
    /// <summary><c>ru</c> or <c>en</c>: language of questions.</summary>
    public string? Lang { get; set; }
    /// <summary>Start background synchronization right away.</summary>
    public bool StartSync { get; set; }

    internal string ToJson()
    {
        var o = new JsonObject();
        if (DataDir != null) o["data_dir"] = DataDir;
        if (SecretStore != null) o["secret_store"] = SecretStore;
        if (DeviceName != null) o["device_name"] = DeviceName;
        if (Lang != null) o["lang"] = Lang;
        o["start_sync"] = StartSync;
        return o.ToJsonString();
    }
}

/// <summary>
/// UFS running inside this process. Thread-safe. Dispose it to stop synchronization.
/// <code>
/// using var ufs = UfsClient.Open(new UfsConfig { StartSync = true });
/// var v = ufs.CreateVault(Storage.WebDav(url, user, appPassword), "Дом", password);
/// ufs.AddKnownFolder(v.Vault, "desktop");
/// </code>
/// </summary>
public sealed class UfsClient : IDisposable
{
    private IntPtr _handle;
    private long _nextId;
    private readonly GCHandle _self;
    // Delegates must stay alive while native code may call them.
    private static readonly Native.Callback EventThunk = OnEvent;
    private static readonly Native.Callback DoneThunk = OnDone;
    private static readonly ConcurrentDictionary<long, TaskCompletionSource<string>> Pending = new();
    private static long _nextPending;

    /// <summary>Raised on a UFS background thread (not the UI thread). Unsubscribe with <c>-=</c>.</summary>
    public event EventHandler<UfsEvent>? Event;

    /// <summary>Version of the native library.</summary>
    public static string NativeVersion => Native.Take(Native.ufs_version(), false) ?? "";

    private UfsClient()
    {
        _self = GCHandle.Alloc(this, GCHandleType.Weak);
    }

    /// <summary>Starts UFS in this process.</summary>
    /// <exception cref="UfsException">Code <c>init_failed</c> when the core cannot start.</exception>
    public static UfsClient Open(UfsConfig? config = null)
    {
        var c = new UfsClient();
        var h = Native.ufs_init(Native.Utf8Z((config ?? new UfsConfig()).ToJson()), EventThunk, GCHandle.ToIntPtr(c._self));
        if (h == IntPtr.Zero)
        {
            c._self.Free();
            throw new UfsException("init_failed", Native.Take(Native.ufs_last_error(), true) ?? "UFS failed to start");
        }
        c._handle = h;
        return c;
    }

    private static void OnEvent(IntPtr user, IntPtr json)
    {
        var text = Marshal.PtrToStringUTF8(json);
        if (text == null) return;
        if (GCHandle.FromIntPtr(user).Target is not UfsClient c) return;
        var e = JsonNode.Parse(text)!.AsObject();
        try
        {
            c.Event?.Invoke(c, new UfsEvent((string)e["event"]!, (string?)e["vault"], e["data"]));
        }
        catch
        {
            // Never let an exception cross into native code.
        }
    }

    private static void OnDone(IntPtr user, IntPtr json)
    {
        var text = Marshal.PtrToStringUTF8(json) ?? "";
        if (Pending.TryRemove(user.ToInt64(), out var tcs)) tcs.TrySetResult(text);
    }

    private string Request(string cmd, object? args) => BuildRequest(Interlocked.Increment(ref _nextId), cmd, args);

    /// <summary>
    /// Builds <c>{"id","cmd","args"}</c>. Null-valued top-level arguments are omitted (UFS treats a missing
    /// optional argument and <c>null</c> differently in some commands); no arguments → no <c>args</c> field.
    /// </summary>
    internal static string BuildRequest(long id, string cmd, object? args)
    {
        var req = new JsonObject { ["id"] = id, ["cmd"] = cmd };
        var a = args switch
        {
            null => null,
            JsonNode n => n.DeepClone(),
            _ => JsonSerializer.SerializeToNode(args),
        };
        if (a is JsonObject o) RemoveNulls(o);
        if (a != null) req["args"] = a;
        return req.ToJsonString();
    }

    internal static JsonObject RemoveNulls(JsonObject o)
    {
        foreach (var k in o.Where(p => p.Value is null).Select(p => p.Key).ToList()) o.Remove(k);
        return o;
    }

    private static JsonNode? Unwrap(string response)
    {
        var r = JsonNode.Parse(response)!.AsObject();
        if ((bool?)r["ok"] == true) return r["result"];
        var e = r["error"];
        throw new UfsException((string?)e?["code"] ?? "internal", (string?)e?["message"] ?? response);
    }

    /// <summary>Runs any command from docs/api.md and returns its <c>result</c>.</summary>
    public JsonNode? Call(string cmd, object? args = null)
    {
        ObjectDisposedException.ThrowIf(_handle == IntPtr.Zero, this);
        var resp = Native.Take(Native.ufs_call(_handle, Native.Utf8Z(Request(cmd, args))), true)!;
        return Unwrap(resp);
    }

    /// <summary>Same as <see cref="Call"/>, without blocking the calling thread.</summary>
    public async Task<JsonNode?> CallAsync(string cmd, object? args = null)
    {
        ObjectDisposedException.ThrowIf(_handle == IntPtr.Zero, this);
        var key = Interlocked.Increment(ref _nextPending);
        var tcs = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        Pending[key] = tcs;
        Native.ufs_call_async(_handle, Native.Utf8Z(Request(cmd, args)), DoneThunk, new IntPtr(key));
        return Unwrap(await tcs.Task.ConfigureAwait(false));
    }

    // ---- Convenience wrappers (all of them are just Call with the right command) -------------

    /// <summary>Result of <see cref="CreateVault"/>.</summary>
    /// <param name="Vault">Id of the new vault.</param>
    /// <param name="RecoveryPhrase">24 words; show them to the user once and ask to write them down.</param>
    public sealed record CreatedVault(string Vault, string RecoveryPhrase);

    private static JsonObject V(string vault) => new() { ["vault"] = vault };

    private static void Secret(JsonObject a, string? password, string? recoveryPhrase)
    {
        if ((password == null) == (recoveryPhrase == null))
            throw new ArgumentException("Give exactly one of password / recoveryPhrase.");
        a["password"] = password;
        a["recovery_phrase"] = recoveryPhrase;
    }

    // Vaults

    /// <summary><c>vault.create</c>: creates a new vault. Show <see cref="CreatedVault.RecoveryPhrase"/> to the user and ask to write it down.</summary>
    /// <param name="storage">Storage description, see <see cref="Storage"/>.</param>
    /// <param name="deviceName">How other computers see this one; default: the configured device name.</param>
    public CreatedVault CreateVault(JsonObject storage, string name, string password, string? deviceName = null)
    {
        var r = Call("vault.create", new JsonObject { ["storage"] = storage.DeepClone(), ["name"] = name, ["password"] = password, ["device_name"] = deviceName })!;
        return new CreatedVault((string)r["vault"]!, (string)r["recovery_phrase"]!);
    }

    /// <summary><c>vault.open</c>: connects this computer to an existing vault. Give exactly one of
    /// <paramref name="password"/> / <paramref name="recoveryPhrase"/> (24 words). Returns the vault id.</summary>
    /// <exception cref="ArgumentException">Both or neither secret given.</exception>
    public string OpenVault(JsonObject storage, string? password = null, string? recoveryPhrase = null, string? deviceName = null)
    {
        var a = new JsonObject { ["storage"] = storage.DeepClone(), ["device_name"] = deviceName };
        Secret(a, password, recoveryPhrase);
        return (string)Call("vault.open", a)!["vault"]!;
    }

    /// <summary><c>vault.unlock</c>: unlocks a known vault whose key is lost on this computer (code <c>vault_locked</c>).
    /// Give exactly one of <paramref name="password"/> / <paramref name="recoveryPhrase"/>.</summary>
    /// <exception cref="ArgumentException">Both or neither secret given.</exception>
    public void UnlockVault(string vault, string? password = null, string? recoveryPhrase = null)
    {
        var a = V(vault);
        Secret(a, password, recoveryPhrase);
        Call("vault.unlock", a);
    }

    /// <summary><c>vault.list</c>: vaults known on this computer (secrets masked as <c>***</c>).</summary>
    public JsonArray Vaults() => Call("vault.list")!.AsArray();

    /// <summary><c>vault.get</c>: one element of <see cref="Vaults"/>.</summary>
    public JsonObject Vault(string vault) => Call("vault.get", V(vault))!.AsObject();

    /// <summary><c>vault.set_storage</c>: new access data (new token, app password, moved server). Saved only if
    /// the same vault opens with them; otherwise throws and the old data stays.</summary>
    public void SetStorage(string vault, JsonObject storage) =>
        Call("vault.set_storage", new JsonObject { ["vault"] = vault, ["storage"] = storage.DeepClone() });

    /// <summary><c>vault.forget</c>: disconnects this computer from the vault (cloud data is not touched).</summary>
    public void ForgetVault(string vault) => Call("vault.forget", V(vault));

    /// <summary><c>vault.change_password</c>.</summary>
    public void ChangePassword(string vault, string newPassword) =>
        Call("vault.change_password", new JsonObject { ["vault"] = vault, ["new_password"] = newPassword });

    /// <summary><c>vault.renew_recovery</c>: makes a new 24-word recovery phrase (the old one stops working) and returns it.</summary>
    public string RenewRecoveryPhrase(string vault) => (string)Call("vault.renew_recovery", V(vault))!["recovery_phrase"]!;

    /// <summary><c>vault.devices</c>: <c>[{device, name, last_seen_ms, this_computer}]</c>.</summary>
    public JsonArray Devices(string vault) => Call("vault.devices", V(vault))!.AsArray();

    /// <summary><c>vault.capacity</c>: <c>{total, used, free, max_object, soft_limit, hard_limit, notes}</c>.</summary>
    public JsonObject Capacity(string vault) => Call("vault.capacity", V(vault))!.AsObject();

    /// <summary><c>storage.test</c>: checks access before creating/opening: <c>{kind, location, has_vault, capacity}</c>.</summary>
    public JsonObject TestStorage(JsonObject storage) =>
        Call("storage.test", new JsonObject { ["storage"] = storage.DeepClone() })!.AsObject();

    // Folders

    /// <summary><c>known_folders.list</c>: <c>[{known, name, path}]</c> (desktop, documents, downloads, pictures, music, videos).</summary>
    public JsonArray KnownFolders() => Call("known_folders.list")!.AsArray();

    /// <summary><c>folder.list</c>: folders of a vault.</summary>
    public JsonArray Folders(string vault) => Call("folder.list", V(vault))!.AsArray();

    /// <summary><c>folder.add</c>: adds a standard folder: desktop, documents, downloads, pictures, music, videos. Returns the folder id.</summary>
    public string AddKnownFolder(string vault, string known) => AddKnownFolder(vault, known, null);

    /// <summary><c>folder.add</c>: adds a standard folder under the given display name. Returns the folder id.</summary>
    public string AddKnownFolder(string vault, string known, string? name) =>
        (string)Call("folder.add", new JsonObject { ["vault"] = vault, ["known"] = known, ["name"] = name })!["folder"]!;

    /// <summary><c>folder.add</c>: adds any local folder. Returns the folder id.</summary>
    public string AddFolder(string vault, string localPath, string? name = null) => AddFolder(vault, localPath, name, null);

    /// <summary><c>folder.add</c>: adds any local folder with settings (<c>direction</c>, <c>ignore</c>, … see docs/api.md). Returns the folder id.</summary>
    public string AddFolder(string vault, string localPath, string? name, JsonObject? settings) =>
        (string)Call("folder.add", new JsonObject
        {
            ["vault"] = vault, ["local_path"] = localPath, ["name"] = name, ["settings"] = settings?.DeepClone(),
        })!["folder"]!;

    /// <summary><c>folder.connect</c>: connects a vault folder on this computer. Returns a question id
    /// (<c>first_connect</c>, answer it with <see cref="Answer"/>) when the local folder is not empty, else null.</summary>
    public string? ConnectFolder(string vault, string folder, string? localPath = null) => ConnectFolder(vault, folder, localPath, null);

    /// <summary><c>folder.connect</c> with folder settings. See <see cref="ConnectFolder(string, string, string?)"/>.</summary>
    public string? ConnectFolder(string vault, string folder, string? localPath, JsonObject? settings)
    {
        var r = Call("folder.connect", new JsonObject
        {
            ["vault"] = vault, ["folder"] = folder, ["local_path"] = localPath, ["settings"] = settings?.DeepClone(),
        })!;
        return (string?)r["result"] == "needs_answer" ? (string?)r["question"] : null;
    }

    /// <summary><c>folder.disconnect</c>: stops synchronizing the folder on this computer (files stay).</summary>
    public void DisconnectFolder(string vault, string folder) =>
        Call("folder.disconnect", new JsonObject { ["vault"] = vault, ["folder"] = folder });

    /// <summary><c>folder.pause</c>.</summary>
    public void PauseFolder(string vault, string folder, bool paused) =>
        Call("folder.pause", new JsonObject { ["vault"] = vault, ["folder"] = folder, ["paused"] = paused });

    /// <summary><c>folder.settings</c>: <c>direction</c>, <c>ignore</c>, <c>default_ignores</c>, <c>developer_ignores</c>, <c>max_file_size</c>, <c>exclude_shortcuts</c>.</summary>
    public void SetFolderSettings(string vault, string folder, JsonObject settings) =>
        Call("folder.settings", new JsonObject { ["vault"] = vault, ["folder"] = folder, ["settings"] = settings.DeepClone() });

    // Sync and settings

    /// <summary><c>sync.now</c>: synchronizes one vault (or all). Result: <c>{"&lt;vault&gt;": {ok, report | error}}</c>.</summary>
    public JsonNode? SyncNow(string? vault = null) => Call("sync.now", new JsonObject { ["vault"] = vault });

    /// <summary><c>sync.start</c>: background synchronization (folder watching, cloud polling).</summary>
    public void StartSync() => Call("sync.start");

    /// <summary><c>sync.stop</c>.</summary>
    public void StopSync() => Call("sync.stop");

    /// <summary><c>sync.status</c>: <c>{running, paused, vaults}</c>.</summary>
    public JsonObject SyncStatus() => Call("sync.status")!.AsObject();

    /// <summary><c>settings.get</c>: settings of this computer (<c>lang</c>, <c>device_name</c>, <c>poll_*_s</c>, <c>paused</c>…).</summary>
    public JsonObject Settings() => Call("settings.get")!.AsObject();

    /// <summary><c>settings.set</c>: changes the given fields; returns the new settings.</summary>
    public JsonObject SetSettings(JsonObject changes) => Call("settings.set", changes)!.AsObject();

    // Questions

    /// <summary><c>questions.list</c>: questions (conflicts, first connection, mass deletion…), of one vault or all.</summary>
    public JsonArray Questions(string? vault = null) => Call("questions.list", new JsonObject { ["vault"] = vault })!.AsArray();

    /// <summary><c>questions.answer</c>: <paramref name="choice"/> is one of the question's <c>choices[].id</c>.</summary>
    public JsonNode? Answer(string vault, string question, string choice, bool applyToSimilar = false) =>
        Call("questions.answer", new JsonObject { ["vault"] = vault, ["question"] = question, ["choice"] = choice, ["apply_to_similar"] = applyToSimilar });

    // History

    /// <summary><c>history.list</c>: replaced/deleted versions kept for 30 days: <c>[{id, folder, path, reason, time_ms, size}]</c>.</summary>
    public JsonArray History(string vault, string? folder = null, string? path = null) =>
        Call("history.list", new JsonObject { ["vault"] = vault, ["folder"] = folder, ["path"] = path })!.AsArray();

    /// <summary><c>history.restore</c>: copies a version back into its folder (under a new name if the original is taken).
    /// <paramref name="versionId"/> is <c>id</c> from <see cref="History"/>. Returns the restored file path.</summary>
    public string Restore(string vault, long versionId) =>
        (string)Call("history.restore", new JsonObject { ["vault"] = vault, ["id"] = versionId })!["path"]!;

    /// <summary>Stops synchronization and releases the core.</summary>
    public void Dispose()
    {
        var h = Interlocked.Exchange(ref _handle, IntPtr.Zero);
        if (h != IntPtr.Zero)
        {
            Native.ufs_shutdown(h);
            _self.Free();
        }
    }
}

/// <summary>Storage descriptions for <see cref="UfsClient.CreateVault"/> / <see cref="UfsClient.OpenVault"/>.</summary>
public static class Storage
{
    /// <summary>A folder: USB stick, network share.</summary>
    public static JsonObject Local(string path) => new() { ["type"] = "local", ["path"] = path };

    /// <summary>WebDAV server (Nextcloud, ownCloud, Mail.ru Cloud, Yandex Disk WebDAV…).</summary>
    /// <param name="flavor">generic, nextcloud, owncloud, mail_ru, yandex</param>
    public static JsonObject WebDav(string url, string user, string password, string flavor = "generic") =>
        new() { ["type"] = "webdav", ["url"] = url, ["user"] = user, ["password"] = password, ["flavor"] = flavor };

    /// <summary>GitHub repository (created when <paramref name="createRepo"/> and missing).</summary>
    public static JsonObject GitHub(string owner, string repo, string token, bool createRepo = true) =>
        new() { ["type"] = "github", ["owner"] = owner, ["repo"] = repo, ["token"] = token, ["create_repo"] = createRepo };

    /// <summary>Git repository over HTTPS with a login and password/token.</summary>
    /// <param name="provider">gitlab, gitea, forgejo, gogs, bitbucket, git</param>
    public static JsonObject Git(string url, string user, string passwordOrToken, string provider = "git") =>
        new() { ["type"] = "git", ["url"] = url, ["provider"] = provider, ["auth"] = new JsonObject { ["type"] = "password", ["user"] = user, ["password"] = passwordOrToken } };

    /// <summary>Git repository over SSH with a private key file.</summary>
    /// <param name="provider">gitlab, gitea, forgejo, gogs, bitbucket, git</param>
    public static JsonObject GitSsh(string url, string user, string privateKeyPath, string provider = "git") =>
        new() { ["type"] = "git", ["url"] = url, ["provider"] = provider, ["auth"] = new JsonObject { ["type"] = "ssh_key", ["user"] = user, ["private_key"] = privateKeyPath } };

    /// <summary>Subversion repository; <c>user</c>/<c>password</c> are omitted when null.</summary>
    public static JsonObject Svn(string url, string? user = null, string? password = null) =>
        UfsClient.RemoveNulls(new() { ["type"] = "svn", ["url"] = url, ["user"] = user, ["password"] = password });

    /// <summary>Yandex Disk REST API (OAuth); optional values are omitted when null.</summary>
    public static JsonObject Yandex(string accessToken, string? refreshToken = null, string? clientId = null) =>
        UfsClient.RemoveNulls(new() { ["type"] = "yandex", ["access_token"] = accessToken, ["refresh_token"] = refreshToken, ["client_id"] = clientId });

    /// <summary>Google Drive (OAuth); optional values are omitted when null.</summary>
    public static JsonObject GoogleDrive(string accessToken, string? refreshToken = null, string? clientId = null, string? clientSecret = null) =>
        UfsClient.RemoveNulls(new() { ["type"] = "gdrive", ["access_token"] = accessToken, ["refresh_token"] = refreshToken, ["client_id"] = clientId, ["client_secret"] = clientSecret });

    /// <summary>Same as <see cref="GoogleDrive"/>.</summary>
    public static JsonObject GDrive(string accessToken, string? refreshToken = null, string? clientId = null, string? clientSecret = null) =>
        GoogleDrive(accessToken, refreshToken, clientId, clientSecret);

    /// <summary>In-process storage for tests and examples.</summary>
    public static JsonObject Memory(string name) => new() { ["type"] = "memory", ["name"] = name };
}

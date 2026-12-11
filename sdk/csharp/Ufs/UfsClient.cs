using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Ufs;

/// <summary>An error reported by UFS. <see cref="Code"/> is stable (see docs/api.md).</summary>
public sealed class UfsException : Exception
{
    public string Code { get; }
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

    /// <summary>Raised on a UFS background thread.</summary>
    public event EventHandler<UfsEvent>? Event;

    /// <summary>Version of the native library.</summary>
    public static string NativeVersion => Native.Take(Native.ufs_version(), false) ?? "";

    private UfsClient()
    {
        _self = GCHandle.Alloc(this, GCHandleType.Weak);
    }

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

    private string Request(string cmd, object? args)
    {
        var req = new JsonObject
        {
            ["id"] = Interlocked.Increment(ref _nextId),
            ["cmd"] = cmd,
            ["args"] = args switch
            {
                null => null,
                JsonNode n => n.DeepClone(),
                _ => JsonSerializer.SerializeToNode(args),
            },
        };
        return req.ToJsonString();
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

    public sealed record CreatedVault(string Vault, string RecoveryPhrase);

    /// <summary>Creates a new vault. Show <see cref="CreatedVault.RecoveryPhrase"/> to the user and ask to write it down.</summary>
    public CreatedVault CreateVault(JsonObject storage, string name, string password, string? deviceName = null)
    {
        var r = Call("vault.create", new JsonObject { ["storage"] = storage.DeepClone(), ["name"] = name, ["password"] = password, ["device_name"] = deviceName })!;
        return new CreatedVault((string)r["vault"]!, (string)r["recovery_phrase"]!);
    }

    /// <summary>Connects this computer to an existing vault (password or 24-word recovery phrase).</summary>
    public string OpenVault(JsonObject storage, string? password = null, string? recoveryPhrase = null)
    {
        var a = new JsonObject { ["storage"] = storage.DeepClone() };
        if (password != null) a["password"] = password;
        if (recoveryPhrase != null) a["recovery_phrase"] = recoveryPhrase;
        return (string)Call("vault.open", a)!["vault"]!;
    }

    public JsonArray Vaults() => Call("vault.list")!.AsArray();

    public JsonArray Folders(string vault) => Call("folder.list", new JsonObject { ["vault"] = vault })!.AsArray();

    /// <summary>Adds a standard folder: desktop, documents, downloads, pictures, music, videos.</summary>
    public string AddKnownFolder(string vault, string known) =>
        (string)Call("folder.add", new JsonObject { ["vault"] = vault, ["known"] = known })!["folder"]!;

    public string AddFolder(string vault, string localPath, string? name = null) =>
        (string)Call("folder.add", new JsonObject { ["vault"] = vault, ["local_path"] = localPath, ["name"] = name })!["folder"]!;

    /// <summary>Connects a vault folder here. Returns a question id when the local folder is not empty.</summary>
    public string? ConnectFolder(string vault, string folder, string? localPath = null)
    {
        var r = Call("folder.connect", new JsonObject { ["vault"] = vault, ["folder"] = folder, ["local_path"] = localPath })!;
        return (string?)r["result"] == "needs_answer" ? (string?)r["question"] : null;
    }

    public JsonNode? SyncNow(string? vault = null) => Call("sync.now", new JsonObject { ["vault"] = vault });
    public void StartSync() => Call("sync.start");
    public void StopSync() => Call("sync.stop");

    /// <summary>Open and answered questions (conflicts, first connection, mass deletion…).</summary>
    public JsonArray Questions(string? vault = null) => Call("questions.list", new JsonObject { ["vault"] = vault })!.AsArray();

    public JsonNode? Answer(string vault, string question, string choice, bool applyToSimilar = false) =>
        Call("questions.answer", new JsonObject { ["vault"] = vault, ["question"] = question, ["choice"] = choice, ["apply_to_similar"] = applyToSimilar });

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
    public static JsonObject Local(string path) => new() { ["type"] = "local", ["path"] = path };

    /// <param name="flavor">generic, nextcloud, owncloud, mail_ru, yandex</param>
    public static JsonObject WebDav(string url, string user, string password, string flavor = "generic") =>
        new() { ["type"] = "webdav", ["url"] = url, ["user"] = user, ["password"] = password, ["flavor"] = flavor };

    public static JsonObject GitHub(string owner, string repo, string token, bool createRepo = true) =>
        new() { ["type"] = "github", ["owner"] = owner, ["repo"] = repo, ["token"] = token, ["create_repo"] = createRepo };

    /// <param name="provider">gitlab, gitea, forgejo, gogs, bitbucket, git</param>
    public static JsonObject Git(string url, string user, string passwordOrToken, string provider = "git") =>
        new() { ["type"] = "git", ["url"] = url, ["provider"] = provider, ["auth"] = new JsonObject { ["type"] = "password", ["user"] = user, ["password"] = passwordOrToken } };

    public static JsonObject GitSsh(string url, string user, string privateKeyPath, string provider = "git") =>
        new() { ["type"] = "git", ["url"] = url, ["provider"] = provider, ["auth"] = new JsonObject { ["type"] = "ssh_key", ["user"] = user, ["private_key"] = privateKeyPath } };

    public static JsonObject Svn(string url, string? user = null, string? password = null) =>
        new() { ["type"] = "svn", ["url"] = url, ["user"] = user, ["password"] = password };

    public static JsonObject Yandex(string accessToken, string? refreshToken = null, string? clientId = null) =>
        new() { ["type"] = "yandex", ["access_token"] = accessToken, ["refresh_token"] = refreshToken, ["client_id"] = clientId };

    public static JsonObject GoogleDrive(string accessToken, string? refreshToken = null, string? clientId = null, string? clientSecret = null) =>
        new() { ["type"] = "gdrive", ["access_token"] = accessToken, ["refresh_token"] = refreshToken, ["client_id"] = clientId, ["client_secret"] = clientSecret };

    /// <summary>In-process storage for tests and examples.</summary>
    public static JsonObject Memory(string name) => new() { ["type"] = "memory", ["name"] = name };
}

using System.Collections.Concurrent;
using System.Text.Json.Nodes;
using Ufs;
using Xunit;

namespace Ufs.Tests;

// Needs the native library: set UFS_LIB to ufs.dll / libufs.so / libufs.dylib.
public class ClientTests
{
    private static string Temp(string tag)
    {
        var d = Path.Combine(Path.GetTempPath(), $"ufs-cs-{tag}-{Guid.NewGuid():N}");
        Directory.CreateDirectory(d);
        return d;
    }

    private static UfsClient Open(string dataDir, string name) =>
        UfsClient.Open(new UfsConfig { DataDir = dataDir, SecretStore = "file", DeviceName = name });

    [Fact]
    public void VersionAndErrors()
    {
        Assert.False(string.IsNullOrEmpty(UfsClient.NativeVersion));
        using var u = Open(Temp("v"), "PC");
        Assert.Equal(1, (int)u.Call("version")!["protocol"]!);
        var e = Assert.Throws<UfsException>(() => u.Call("no.such.command"));
        Assert.Equal("unknown_command", e.Code);
    }

    [Fact]
    public async Task TwoComputers()
    {
        var storage = Storage.Memory("cs-" + Guid.NewGuid().ToString("N"));
        var (fa, fb) = (Temp("fa"), Temp("fb"));
        var events = new ConcurrentQueue<UfsEvent>();

        using var a = Open(Temp("a"), "PC-A");
        a.Event += (_, e) => events.Enqueue(e);
        var created = a.Call("vault.create", new JsonObject
        {
            ["storage"] = storage.DeepClone(), ["name"] = "Дом", ["password"] = "pw", ["insecure_fast_kdf"] = true,
        })!;
        var vault = (string)created["vault"]!;
        Assert.Equal(24, ((string)created["recovery_phrase"]!).Split(' ').Length);
        var folder = a.AddFolder(vault, fa, "Docs");
        File.WriteAllText(Path.Combine(fa, "hello.txt"), "привет");
        await a.CallAsync("sync.now", new JsonObject { ["vault"] = vault });

        using var b = Open(Temp("b"), "PC-B");
        Assert.Equal("wrong_secret", Assert.Throws<UfsException>(() => b.OpenVault(storage, password: "bad")).Code);
        Assert.Equal(vault, b.OpenVault(storage, password: "pw"));
        Assert.Equal("Docs", (string)b.Folders(vault)[0]!["name"]!);
        Assert.Null(b.ConnectFolder(vault, folder, fb));
        b.SyncNow(vault);
        Assert.Equal("привет", File.ReadAllText(Path.Combine(fb, "hello.txt")));

        // Conflict → question → answer.
        File.WriteAllText(Path.Combine(fa, "hello.txt"), "A");
        File.WriteAllText(Path.Combine(fb, "hello.txt"), "BB");
        a.SyncNow(vault);
        b.SyncNow(vault);
        var q = b.Questions()[0]!;
        Assert.Equal("file_conflict", (string)q["kind"]!);
        b.Answer(vault, (string)q["id"]!, "keep_both");
        b.SyncNow(vault);
        Assert.Equal(2, Directory.GetFiles(fb).Length);
        Assert.Contains(events, e => e.Name == "vault.opened");

        // History: a file replaced by a newer version from A is kept on B and can be restored.
        File.WriteAllText(Path.Combine(fa, "report.txt"), "v1");
        a.SyncNow(vault);
        b.SyncNow(vault);
        Assert.Equal("v1", File.ReadAllText(Path.Combine(fb, "report.txt")));
        File.WriteAllText(Path.Combine(fa, "report.txt"), "version 2");
        a.SyncNow(vault);
        b.SyncNow(vault);
        Assert.Equal("version 2", File.ReadAllText(Path.Combine(fb, "report.txt")));
        var hist = b.History(vault, folder, "report.txt");
        Assert.NotEmpty(hist);
        var restored = b.Restore(vault, (long)hist[0]!["id"]!);
        Assert.Equal("v1", File.ReadAllText(restored));
        Assert.NotEqual(Path.GetFullPath(Path.Combine(fb, "report.txt")), Path.GetFullPath(restored));

        // Vault info, devices, storage checks.
        Assert.Equal(2, b.Devices(vault).Count);
        Assert.Equal("Дом", (string)b.Vault(vault)["name"]!);
        Assert.True((bool)b.TestStorage(storage)["has_vault"]!);
        Assert.NotNull(b.Capacity(vault));
        b.SetStorage(vault, storage);
        Assert.ThrowsAny<UfsException>(() => b.SetStorage(vault, Storage.Memory("cs-other-" + Guid.NewGuid().ToString("N"))));
        Assert.Contains(b.Vaults(), v => (string)v!["vault"]! == vault);

        // Unlock of an already open vault is a no-op; a third computer opens with the recovery phrase.
        b.UnlockVault(vault, password: "pw");
        var phrase = (string)created["recovery_phrase"]!;
        b.UnlockVault(vault, recoveryPhrase: phrase);
        Assert.Throws<ArgumentException>(() => b.UnlockVault(vault));
        using (var c = Open(Temp("c"), "PC-C"))
            Assert.Equal(vault, c.OpenVault(storage, recoveryPhrase: phrase, deviceName: "PC-C"));

        // A new recovery phrase replaces the old one.
        var renewed = a.RenewRecoveryPhrase(vault);
        Assert.Equal(24, renewed.Split(' ').Length);
        Assert.NotEqual(phrase, renewed);

        // Folder controls and settings.
        a.PauseFolder(vault, folder, true);
        a.PauseFolder(vault, folder, false);
        a.SetFolderSettings(vault, folder, new JsonObject { ["ignore"] = new JsonArray("*.tmp") });
        Assert.True(a.SyncStatus().ContainsKey("running"));
        Assert.Equal("PC-A", (string)a.Settings()["device_name"]!);
        Assert.Equal(600, (int)a.SetSettings(new JsonObject { ["rescan_s"] = 600 })["rescan_s"]!);
        Assert.NotNull(a.KnownFolders());
        b.DisconnectFolder(vault, folder);
        b.ForgetVault(vault);
        Assert.DoesNotContain(b.Vaults(), v => (string)v!["vault"]! == vault);
    }

    [Fact]
    public void NullArgumentsAreOmitted()
    {
        var req = JsonNode.Parse(UfsClient.BuildRequest(1, "vault.create", new JsonObject
        {
            ["storage"] = Storage.Svn("https://svn.example.com/x"), ["name"] = "V", ["password"] = "pw", ["device_name"] = null,
        }))!;
        var args = req["args"]!.AsObject();
        Assert.False(args.ContainsKey("device_name"));
        Assert.False(args["storage"]!.AsObject().ContainsKey("user"));
        Assert.False(JsonNode.Parse(UfsClient.BuildRequest(2, "vault.list", null))!.AsObject().ContainsKey("args"));
        Assert.Equal("gdrive", (string)Storage.GDrive("t")["type"]!);
        Assert.Equal(new[] { "type", "access_token" }, Storage.Yandex("t").Select(p => p.Key));
    }
}

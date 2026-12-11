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
    }
}

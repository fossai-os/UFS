using System.Collections.ObjectModel;
using System.Text.Json.Nodes;
using Avalonia.Threading;
using CommunityToolkit.Mvvm.ComponentModel;
using Ufs;

namespace UfsDesktop;

public partial class FolderVm : ObservableObject
{
    public required string Vault { get; init; }
    public required string Id { get; init; }
    [ObservableProperty] private string _name = "";
    [ObservableProperty] private string? _localPath;
    [ObservableProperty] private string _state = "";
    [ObservableProperty] private string _details = "";
    [ObservableProperty] private int _openQuestions;

    public bool Connected => LocalPath != null && State != "unconnected";
    public bool Paused => State == "paused";
    public string PauseLabel => Paused ? Loc.T("Продолжить", "Resume") : Loc.T("Пауза", "Pause");

    public string StateText => State switch
    {
        "active" => Loc.T("синхронизация включена", "synchronization on"),
        "paused" => Loc.T("на паузе", "paused"),
        "unconnected" => Loc.T("не подключена на этом компьютере", "not connected on this computer"),
        "awaiting_first_connect" => Loc.T("ждёт вашего решения", "waiting for your decision"),
        "unavailable" => Loc.T("папка недоступна (диск отключён?)", "folder unavailable (disk unplugged?)"),
        _ => State,
    };

    /// <summary>Re-evaluates the computed properties.</summary>
    public void Touch()
    {
        OnPropertyChanged(nameof(StateText));
        OnPropertyChanged(nameof(Connected));
        OnPropertyChanged(nameof(Paused));
        OnPropertyChanged(nameof(PauseLabel));
    }
}

public partial class VaultVm : ObservableObject
{
    public required string Id { get; init; }
    [ObservableProperty] private string _name = "";
    [ObservableProperty] private string _location = "";
    [ObservableProperty] private bool _open;
    [ObservableProperty] private string? _problem;
    [ObservableProperty] private string _syncInfo = "";
    [ObservableProperty] private bool _syncing;
    /// <summary>Share of the current phase of a pass, 0–100 (when the totals are known).</summary>
    [ObservableProperty] private double _percent;
    [ObservableProperty] private bool _percentKnown;
    [ObservableProperty] private string _progressText = "";
    public ObservableCollection<FolderVm> Folders { get; } = new();
    public bool Locked => !Open;

    public void Touch() => OnPropertyChanged(nameof(Locked));

    /// <summary>Shows a `sync.progress` event: "Отправка: 56,5% — 1,2 ГБ из 2,1 ГБ · 340 из 600 файлов".</summary>
    public void ShowProgress(JsonNode? p)
    {
        var phase = (string?)p?["phase"] ?? "idle";
        if (phase == "idle")
        {
            PercentKnown = false;
            ProgressText = "";
            return;
        }
        long Num(string k) => (long?)p?[k] ?? 0;
        long bytesTotal = Num("bytes_total"), bytesDone = Num("bytes_done"), filesTotal = Num("files_total"), filesDone = Num("files_done");
        var label = phase switch
        {
            "uploading" => Loc.T("Отправка", "Uploading"),
            "downloading" => Loc.T("Получение", "Downloading"),
            _ => Loc.T("Проверка изменений", "Checking for changes"),
        };
        PercentKnown = bytesTotal > 0 || filesTotal > 0;
        if (!PercentKnown)
        {
            ProgressText = label + "…";
            return;
        }
        Percent = Math.Clamp(bytesTotal > 0 ? bytesDone * 100.0 / bytesTotal : filesDone * 100.0 / filesTotal, 0, 100);
        var text = $"{label}: {Percent.ToString("0.0", System.Globalization.CultureInfo.CurrentCulture)}%";
        if (bytesTotal > 0) text += $" — {Loc.Size(Math.Min(bytesDone, bytesTotal))} {Loc.T("из", "of")} {Loc.Size(bytesTotal)}";
        if (filesTotal > 0) text += $" · {filesDone} {Loc.T("из", "of")} {filesTotal} {Loc.T("файлов", "files")}";
        if ((string?)p?["current"] is { Length: > 0 } cur) text += "\n" + cur;
        ProgressText = text;
    }
}

/// <summary>Owns the UFS core for the whole application and keeps the view models up to date.</summary>
public sealed partial class UfsHost : ObservableObject
{
    public static UfsHost Instance { get; } = new();

    public UfsClient Client { get; private set; } = null!;
    public ObservableCollection<VaultVm> Vaults { get; } = new();

    [ObservableProperty] private int _openQuestions;
    [ObservableProperty] private bool _syncing;
    [ObservableProperty] private bool _paused;
    [ObservableProperty] private string? _lastError;
    [ObservableProperty] private string _statusText = "";

    /// <summary>Raised on the UI thread when the number of open questions grows.</summary>
    public event Action<int>? NewQuestions;

    private int _refreshing;
    private bool _refreshAgain;

    public void Start()
    {
        // UFS_DATA_DIR: separate data folder (tests, portable installs).
        var dataDir = Environment.GetEnvironmentVariable("UFS_DATA_DIR");
        Client = UfsClient.Open(new UfsConfig { StartSync = true, DataDir = string.IsNullOrEmpty(dataDir) ? null : dataDir });
        var s = Client.Call("settings.get")!;
        if (Client.Vaults().Count == 0)
        {
            // First start: language of the questions follows Windows.
            Client.Call("settings.set", new JsonObject { ["lang"] = Loc.Ru ? "ru" : "en" });
        }
        else
        {
            Loc.Ru = (string?)s["lang"] != "en";
        }
        Paused = (bool?)s["paused"] ?? false;
        Client.Event += (_, e) => Dispatcher.UIThread.Post(() => OnEvent(e));
        _ = Refresh();
    }

    private void OnEvent(UfsEvent e)
    {
        switch (e.Name)
        {
            case "sync.started":
                SetSyncing(e.Vault, true);
                break;
            case "sync.progress":
                // also covers a pass that started before this window subscribed to events
                foreach (var v in Vaults)
                    if (v.Id == e.Vault)
                    {
                        v.Syncing = (string?)e.Data?["phase"] is { } ph && ph != "idle";
                        v.ShowProgress(e.Data);
                    }
                Syncing = Vaults.Any(v => v.Syncing);
                UpdateStatus();
                break;
            case "sync.finished":
                SetSyncing(e.Vault, false);
                LastError = null;
                _ = Refresh();
                break;
            case "sync.failed":
                SetSyncing(e.Vault, false);
                LastError = (string?)e.Data?["error"]?["message"];
                _ = Refresh();
                break;
            default:
                _ = Refresh();
                break;
        }
    }

    private void SetSyncing(string? vault, bool on)
    {
        foreach (var v in Vaults)
            if (v.Id == vault)
            {
                v.Syncing = on;
                if (!on) v.ShowProgress(null);
            }
        Syncing = Vaults.Any(v => v.Syncing);
        UpdateStatus();
    }

    /// <summary>Reloads vaults and folders (coalesces concurrent requests).</summary>
    public async Task Refresh()
    {
        if (Interlocked.Exchange(ref _refreshing, 1) == 1)
        {
            _refreshAgain = true;
            return;
        }
        try
        {
            do
            {
                _refreshAgain = false;
                await RefreshOnce();
            } while (_refreshAgain);
        }
        catch (Exception ex)
        {
            LastError = ex.Message;
        }
        finally
        {
            _refreshing = 0;
            UpdateStatus();
        }
    }

    private async Task RefreshOnce()
    {
        var list = (await Client.CallAsync("vault.list"))!.AsArray();
        var questions = 0;
        var seen = new HashSet<string>();
        foreach (var n in list)
        {
            var id = (string)n!["vault"]!;
            seen.Add(id);
            var vm = Vaults.FirstOrDefault(v => v.Id == id);
            if (vm == null)
            {
                vm = new VaultVm { Id = id };
                Vaults.Add(vm);
            }
            vm.Name = (string?)n["name"] ?? "";
            vm.Location = Describe(n["storage"]);
            vm.Open = (bool?)n["open"] ?? false;
            vm.Problem = (string?)n["open_error"]?["message"] ?? (string?)n["last_error"]?["message"];
            var last = (long?)n["last_sync_ms"] ?? 0;
            vm.SyncInfo = Loc.T("Последняя синхронизация: ", "Last sync: ") + Loc.Ago(last);
            vm.Syncing = (bool?)n["syncing"] ?? false;
            vm.ShowProgress(vm.Syncing ? n["progress"] : null);
            questions += (int?)n["open_questions"] ?? 0;
            if (!vm.Open)
            {
                vm.Folders.Clear();
                vm.Touch();
                continue;
            }
            var folders = (await Client.CallAsync("folder.list", new JsonObject { ["vault"] = id }))!.AsArray();
            var fseen = new HashSet<string>();
            foreach (var f in folders)
            {
                var fid = (string)f!["id"]!;
                fseen.Add(fid);
                var fvm = vm.Folders.FirstOrDefault(x => x.Id == fid);
                if (fvm == null)
                {
                    fvm = new FolderVm { Vault = id, Id = fid };
                    vm.Folders.Add(fvm);
                }
                fvm.Name = (string?)f["name"] ?? "";
                fvm.LocalPath = (string?)f["local_path"];
                fvm.State = (string?)f["state"] ?? "";
                fvm.OpenQuestions = (int?)f["open_questions"] ?? 0;
                var files = (long?)f["files"] ?? 0;
                fvm.Details = Loc.T($"{files} файл(ов), {Loc.Size((long?)f["bytes"] ?? 0)}", $"{files} file(s), {Loc.Size((long?)f["bytes"] ?? 0)}");
                fvm.Touch();
            }
            foreach (var gone in vm.Folders.Where(x => !fseen.Contains(x.Id)).ToList()) vm.Folders.Remove(gone);
            vm.Touch();
        }
        foreach (var gone in Vaults.Where(v => !seen.Contains(v.Id)).ToList()) Vaults.Remove(gone);
        var before = OpenQuestions;
        OpenQuestions = questions;
        if (questions > before) NewQuestions?.Invoke(questions);
    }

    private void UpdateStatus()
    {
        StatusText = Paused ? Loc.T("Синхронизация на паузе", "Synchronization paused")
            : Syncing ? Loc.T("Синхронизация", "Synchronizing")
                + (Vaults.FirstOrDefault(v => v.Syncing && v.PercentKnown) is { } pv
                    ? ": " + pv.Percent.ToString("0.0", System.Globalization.CultureInfo.CurrentCulture) + "%" : "…")
            : OpenQuestions > 0 ? Loc.T($"Нужен ваш ответ: {OpenQuestions}", $"Your answer is needed: {OpenQuestions}")
            : LastError != null ? Loc.T("Ошибка: ", "Error: ") + LastError
            : Vaults.Count == 0 ? Loc.T("Хранилище ещё не подключено", "No storage connected yet")
            : Loc.T("Всё синхронизировано", "Everything is in sync");
    }

    public static string Describe(JsonNode? s)
    {
        if (s == null) return "";
        var t = (string?)s["type"];
        return t switch
        {
            "webdav" => $"WebDAV · {(string?)s["url"]}",
            "github" => $"GitHub · {(string?)s["owner"]}/{(string?)s["repo"]}",
            "git" => $"{(string?)s["provider"] ?? "git"} · {(string?)s["url"]}",
            "svn" => $"SVN · {(string?)s["url"]}",
            "local" => Loc.T("Папка · ", "Folder · ") + (string?)s["path"],
            "yandex" => Loc.T("Яндекс.Диск", "Yandex Disk"),
            "gdrive" => "Google Drive",
            _ => t ?? "",
        };
    }

    public async Task SetPaused(bool paused)
    {
        await Client.CallAsync("settings.set", new JsonObject { ["paused"] = paused });
        Paused = paused;
        UpdateStatus();
    }

    public async Task SyncAll()
    {
        Syncing = true;
        UpdateStatus();
        try
        {
            await Client.CallAsync("sync.now");
        }
        catch (UfsException ex)
        {
            LastError = ex.Message;
        }
        finally
        {
            Syncing = false;
            await Refresh();
        }
    }

    public void Stop()
    {
        try
        {
            Client?.Dispose();
        }
        catch
        {
            // closing anyway
        }
    }
}

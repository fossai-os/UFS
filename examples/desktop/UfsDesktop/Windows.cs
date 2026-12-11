using System.Diagnostics;
using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Ufs;

namespace UfsDesktop;

/// <summary>Base for small code-built dialogs with OK/Cancel.</summary>
public abstract class FormWindow : Window
{
    protected readonly StackPanel Body = new() { Spacing = 6 };
    protected readonly TextBlock Error = new() { Foreground = Brushes.IndianRed, TextWrapping = TextWrapping.Wrap };
    protected readonly Button Ok = new() { Content = "OK", Classes = { "accent" }, IsDefault = true };
    protected UfsHost Host => UfsHost.Instance;

    protected FormWindow(string title, double width = 520)
    {
        Title = title;
        Width = width;
        SizeToContent = SizeToContent.Height;
        MaxHeight = 760;
        WindowStartupLocation = WindowStartupLocation.CenterOwner;
        ShowInTaskbar = false;
        var cancel = new Button { Content = Loc.T("Отмена", "Cancel"), IsCancel = true };
        cancel.Click += (_, _) => Close();
        Ok.Click += async (_, _) =>
        {
            Error.Text = "";
            Ok.IsEnabled = false;
            try
            {
                if (await Save()) Close();
            }
            catch (UfsException ex)
            {
                Error.Text = Errors.Explain(ex);
            }
            catch (Exception ex)
            {
                Error.Text = ex.Message;
            }
            finally
            {
                Ok.IsEnabled = true;
            }
        };
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, HorizontalAlignment = HorizontalAlignment.Right, Children = { Ok, cancel } };
        Content = new ScrollViewer
        {
            Content = new StackPanel { Margin = new Thickness(20), Spacing = 10, Children = { Body, Error, buttons } },
        };
    }

    protected abstract Task<bool> Save();

    protected static TextBlock Label(string s) => new() { Text = s, Margin = new Thickness(0, 6, 0, 0), TextWrapping = TextWrapping.Wrap };
}

/// <summary>Adds a folder to a vault: a standard folder or any folder.</summary>
public sealed class AddFolderWindow : FormWindow
{
    private readonly string _vault;
    private readonly ComboBox _known = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly TextBox _path = new();
    private readonly TextBox _name = new() { Watermark = Loc.T("необязательно", "optional") };
    private List<(string? known, string label, string? path)> _items = new();
    /// <summary>Marker of the "User files" item: all standard folders at once.</summary>
    private const string UserFiles = "*user-files*";

    public AddFolderWindow(string vault) : base(Loc.T("Добавить папку", "Add a folder"))
    {
        _vault = vault;
        var browse = new Button { Content = Loc.T("Выбрать…", "Browse…") };
        browse.Click += async (_, _) =>
        {
            var r = await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions { Title = Loc.T("Папка для синхронизации", "Folder to synchronize") });
            if (r.FirstOrDefault()?.TryGetLocalPath() is { } p)
            {
                _path.Text = p;
                _known.SelectedIndex = _items.Count - 1;
            }
        };
        var row = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), Children = { _path } };
        Grid.SetColumn(browse, 1);
        row.Children.Add(browse);
        Body.Children.Add(Dialogs.Text(Loc.T(
            "Стандартные папки (рабочий стол, документы…) на каждом компьютере подключаются к его собственной такой папке. Любую другую папку на втором компьютере вы выберете сами.",
            "Standard folders (desktop, documents…) connect to the same folder on each computer. For any other folder you choose the place on the second computer."), true));
        Body.Children.Add(Label(Loc.T("Папка", "Folder")));
        Body.Children.Add(_known);
        Body.Children.Add(row);
        Body.Children.Add(Label(Loc.T("Название в хранилище", "Name in the storage")));
        Body.Children.Add(_name);
        _known.SelectionChanged += (_, _) =>
        {
            var i = _known.SelectedIndex;
            if (i >= 0 && i < _items.Count && _items[i].known != null) _path.Text = _items[i].path;
            _path.IsEnabled = i == _items.Count - 1;
            _name.IsEnabled = i < 0 || i >= _items.Count || _items[i].known != UserFiles;
        };
        Opened += async (_, _) =>
        {
            var known = (await Host.Client.CallAsync("known_folders.list"))!.AsArray();
            _items = known.Where(k => k!["path"] != null).Select(k => ((string?)k!["known"], (string)k["name"]!, (string?)k["path"])).ToList();
            _items.Insert(0, (UserFiles, Loc.T("Файлы пользователя — все стандартные папки сразу", "User files — all standard folders at once"),
                string.Join(", ", _items.Select(x => x.label))));
            _items.Add((null, Loc.T("Другая папка…", "Another folder…"), null));
            _known.ItemsSource = _items.Select(x => x.label).ToList();
            _known.SelectedIndex = 0;
        };
    }

    protected override async Task<bool> Save()
    {
        var i = _known.SelectedIndex;
        var known = i >= 0 && i < _items.Count ? _items[i].known : null;
        if (known == UserFiles)
        {
            // Every standard folder that is not in this storage yet.
            var existing = (await Host.Client.CallAsync("folder.list", new JsonObject { ["vault"] = _vault }))!.AsArray()
                .Select(f => (string?)f!["known"]).Where(k => k != null).ToHashSet();
            var added = 0;
            foreach (var (k, _, _) in _items.Where(x => x.known != null && x.known != UserFiles && !existing.Contains(x.known)))
            {
                await Host.Client.CallAsync("folder.add", new JsonObject { ["vault"] = _vault, ["known"] = k });
                added++;
            }
            if (added == 0) { Error.Text = Loc.T("Все стандартные папки уже добавлены.", "All standard folders are already added."); return false; }
            _ = Host.Refresh();
            _ = Host.SyncAll();
            return true;
        }
        var path = known == null ? _path.Text?.Trim() : null;
        if (known == null && string.IsNullOrEmpty(path)) { Error.Text = Loc.T("Выберите папку.", "Choose a folder."); return false; }
        await Host.Client.CallAsync("folder.add", new JsonObject
        {
            ["vault"] = _vault, ["known"] = known, ["local_path"] = path, ["name"] = string.IsNullOrWhiteSpace(_name.Text) ? null : _name.Text.Trim(),
        });
        _ = Host.Refresh();
        _ = Host.SyncAll();
        return true;
    }
}

/// <summary>Per-computer settings of one folder.</summary>
public sealed class FolderSettingsWindow : FormWindow
{
    private readonly FolderVm _f;
    private readonly ComboBox _direction = new() { HorizontalAlignment = HorizontalAlignment.Stretch };
    private readonly CheckBox _defaults = new() { Content = Loc.T("Не синхронизировать служебные файлы (Thumbs.db, desktop.ini, ~$…, *.tmp)", "Skip system files (Thumbs.db, desktop.ini, ~$…, *.tmp)") };
    private readonly CheckBox _dev = new() { Content = Loc.T("Не синхронизировать папки сборки программистов (node_modules, bin, obj, target…)", "Skip developer build folders (node_modules, bin, obj, target…)") };
    private readonly CheckBox _lnk = new() { Content = Loc.T("Не синхронизировать ярлыки (*.lnk)", "Skip shortcuts (*.lnk)") };
    private readonly NumericUpDown _max = new() { Minimum = 0, Maximum = 1_000_000, Increment = 100, FormatString = "0" };
    private readonly TextBox _ignore = new() { AcceptsReturn = true, Height = 100, TextWrapping = TextWrapping.NoWrap };
    private static readonly string[] Directions = { "two_way", "upload_only", "download_only" };

    public FolderSettingsWindow(FolderVm f) : base(Loc.T($"Настройки папки «{f.Name}»", $"Settings of \"{f.Name}\""))
    {
        _f = f;
        _direction.ItemsSource = new[]
        {
            Loc.T("В обе стороны (обычная синхронизация)", "Both ways (normal synchronization)"),
            Loc.T("Только отправлять (резервная копия этого компьютера)", "Upload only (backup of this computer)"),
            Loc.T("Только получать (копия с других компьютеров)", "Download only (copy from other computers)"),
        };
        Body.Children.Add(Label(Loc.T("Направление", "Direction")));
        Body.Children.Add(_direction);
        Body.Children.Add(_defaults);
        Body.Children.Add(_dev);
        Body.Children.Add(_lnk);
        Body.Children.Add(Label(Loc.T("Не синхронизировать файлы больше (МБ, 0 — без ограничения)", "Skip files larger than (MB, 0 — no limit)")));
        Body.Children.Add(_max);
        Body.Children.Add(Label(Loc.T("Исключения — по одному правилу в строке, как в .gitignore (например: *.iso или Видео/)", "Exclusions — one rule per line, as in .gitignore (e.g. *.iso or Videos/)")));
        Body.Children.Add(_ignore);
        Opened += async (_, _) =>
        {
            var list = (await Host.Client.CallAsync("folder.list", new JsonObject { ["vault"] = f.Vault }))!.AsArray();
            var s = list.FirstOrDefault(x => (string?)x!["id"] == f.Id)?["settings"];
            if (s == null) return;
            _direction.SelectedIndex = Math.Max(0, Array.IndexOf(Directions, (string?)s["direction"] ?? "two_way"));
            _defaults.IsChecked = (bool?)s["default_ignores"] ?? true;
            _dev.IsChecked = (bool?)s["developer_ignores"] ?? false;
            _lnk.IsChecked = (bool?)s["exclude_shortcuts"] ?? false;
            _max.Value = s["max_file_size"] is JsonNode m ? (long)m / (1024 * 1024) : 0;
            _ignore.Text = string.Join("\n", s["ignore"]?.AsArray().Select(x => (string?)x) ?? Array.Empty<string>());
        };
    }

    protected override async Task<bool> Save()
    {
        var mb = (long)(_max.Value ?? 0);
        var settings = new JsonObject
        {
            ["direction"] = Directions[Math.Max(0, _direction.SelectedIndex)],
            ["default_ignores"] = _defaults.IsChecked == true,
            ["developer_ignores"] = _dev.IsChecked == true,
            ["exclude_shortcuts"] = _lnk.IsChecked == true,
            ["max_file_size"] = mb > 0 ? mb * 1024 * 1024 : null,
            ["ignore"] = new JsonArray((_ignore.Text ?? "").Split('\n').Select(x => x.Trim()).Where(x => x.Length > 0).Select(x => (JsonNode)x!).ToArray()),
        };
        await Host.Client.CallAsync("folder.settings", new JsonObject { ["vault"] = _f.Vault, ["folder"] = _f.Id, ["settings"] = settings });
        _ = Host.Refresh();
        return true;
    }
}

/// <summary>Old versions of files kept by UFS before they were replaced or deleted.</summary>
public sealed class HistoryWindow : Window
{
    public HistoryWindow(FolderVm f)
    {
        Title = Loc.T($"История версий — {f.Name}", $"Version history — {f.Name}");
        Width = 720;
        Height = 560;
        WindowStartupLocation = WindowStartupLocation.CenterOwner;
        var list = new StackPanel { Spacing = 6 };
        var intro = Dialogs.Text(Loc.T("Перед тем как заменить или удалить файл, UFS кладёт старую версию сюда. Версии хранятся 30 дней.",
            "Before replacing or deleting a file, UFS keeps the old version here for 30 days."), true);
        DockPanel.SetDock(intro, Dock.Top);
        intro.Margin = new Thickness(0, 0, 0, 10);
        Content = new DockPanel { Margin = new Thickness(20), Children = { intro, new ScrollViewer { Content = list } } };
        Opened += async (_, _) =>
        {
            var rows = (await UfsHost.Instance.Client.CallAsync("history.list", new JsonObject { ["vault"] = f.Vault, ["folder"] = f.Id }))!.AsArray();
            if (rows.Count == 0) list.Children.Add(Dialogs.Text(Loc.T("Пока пусто.", "Empty so far.")));
            foreach (var r in rows.OrderByDescending(r => (long?)r!["time_ms"] ?? 0))
            {
                var id = (long)r!["id"]!;
                var restore = new Button { Content = Loc.T("Восстановить", "Restore") };
                restore.Click += async (_, _) =>
                {
                    try
                    {
                        var res = await UfsHost.Instance.Client.CallAsync("history.restore", new JsonObject { ["vault"] = f.Vault, ["id"] = id });
                        await Dialogs.Info(this, Loc.T("Восстановлено", "Restored"), Loc.T("Файл восстановлен: ", "File restored: ") + (string?)res?["path"]);
                    }
                    catch (UfsException ex)
                    {
                        await Dialogs.Info(this, Loc.T("Не получилось", "Something went wrong"), Errors.Explain(ex));
                    }
                };
                var text = new StackPanel
                {
                    Children =
                    {
                        new TextBlock { Text = (string?)r["path"], FontWeight = FontWeight.SemiBold, TextWrapping = TextWrapping.Wrap },
                        new TextBlock
                        {
                            Opacity = 0.7,
                            Text = $"{DateTimeOffset.FromUnixTimeMilliseconds((long?)r["time_ms"] ?? 0).ToLocalTime():g} · {Loc.Size((long?)r["size"] ?? 0)} · {Reason((string?)r["reason"])}",
                        },
                    },
                };
                var g = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), Children = { text } };
                Grid.SetColumn(restore, 1);
                g.Children.Add(restore);
                list.Children.Add(g);
            }
        };
    }

    private static string Reason(string? r) => r switch
    {
        "replaced" => Loc.T("заменён версией с другого компьютера", "replaced by a version from another computer"),
        "deleted_elsewhere" => Loc.T("удалён на другом компьютере", "deleted on another computer"),
        "first_connect_take_remote" => Loc.T("заменён при подключении папки", "replaced when the folder was connected"),
        _ => r ?? "",
    };
}

/// <summary>Settings of this computer.</summary>
public sealed class SettingsWindow : FormWindow
{
    private readonly ComboBox _lang = new() { ItemsSource = new[] { "Русский", "English" } };
    private readonly TextBox _device = new();
    private readonly NumericUpDown _poll = new() { Minimum = 5, Maximum = 3600, Increment = 5, FormatString = "0" };
    private readonly CheckBox _autostart = new() { Content = Loc.T("Запускать UFS при входе в систему", "Start UFS when I sign in") };
    private JsonNode? _initial;

    public SettingsWindow() : base(Loc.T("Настройки UFS", "UFS settings"))
    {
        Body.Children.Add(Label(Loc.T("Язык (полностью применится после перезапуска)", "Language (fully applies after restart)")));
        Body.Children.Add(_lang);
        Body.Children.Add(Label(Loc.T("Имя этого компьютера (его видят другие компьютеры)", "Name of this computer (shown to other computers)")));
        Body.Children.Add(_device);
        Body.Children.Add(Label(Loc.T("Как часто проверять облако, секунд (после изменений UFS проверяет чаще, в простое — реже)", "How often to check the cloud, seconds (more often after changes, less often when idle)")));
        Body.Children.Add(_poll);
        Body.Children.Add(_autostart);
        var data = new Button { Content = Loc.T("Открыть папку данных UFS", "Open the UFS data folder"), Margin = new Thickness(0, 8, 0, 0) };
        data.Click += async (_, _) =>
        {
            var info = await Host.Client.CallAsync("service.info");
            if ((string?)info?["data_dir"] is { } d && Directory.Exists(d)) Process.Start(new ProcessStartInfo(d) { UseShellExecute = true });
        };
        Body.Children.Add(data);
        Body.Children.Add(Dialogs.Text($"UFS {typeof(SettingsWindow).Assembly.GetName().Version?.ToString(3)} · core {Ufs.UfsClient.NativeVersion}", true));
        Opened += async (_, _) =>
        {
            _initial = await Host.Client.CallAsync("settings.get");
            _lang.SelectedIndex = (string?)_initial?["lang"] == "en" ? 1 : 0;
            _device.Text = (string?)_initial?["device_name"];
            _poll.Value = (long?)_initial?["poll_normal_s"] ?? 30;
            _autostart.IsChecked = Autostart.Enabled;
        };
    }

    protected override async Task<bool> Save()
    {
        var poll = (long)(_poll.Value ?? 30);
        await Host.Client.CallAsync("settings.set", new JsonObject
        {
            ["lang"] = _lang.SelectedIndex == 1 ? "en" : "ru",
            ["device_name"] = string.IsNullOrWhiteSpace(_device.Text) ? (string?)_initial?["device_name"] : _device.Text.Trim(),
            ["poll_normal_s"] = poll,
            ["poll_fast_s"] = Math.Max(5, Math.Min(10, poll)),
        });
        Autostart.Enabled = _autostart.IsChecked == true;
        return true;
    }
}

/// <summary>Start with the user session (Windows Run key, Linux XDG autostart, macOS LaunchAgent).</summary>
public static class Autostart
{
    private static string Exe => Environment.ProcessPath ?? "";

    public static bool Enabled
    {
        get
        {
            try
            {
                if (OperatingSystem.IsWindows())
                {
                    using var k = Microsoft.Win32.Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run");
                    return k?.GetValue("UFS") != null;
                }
                return File.Exists(UnixFile);
            }
            catch
            {
                return false;
            }
        }
        set
        {
            if (OperatingSystem.IsWindows())
            {
                using var k = Microsoft.Win32.Registry.CurrentUser.CreateSubKey(@"Software\Microsoft\Windows\CurrentVersion\Run");
                if (value) k.SetValue("UFS", $"\"{Exe}\" --tray");
                else k.DeleteValue("UFS", false);
                return;
            }
            if (!value)
            {
                if (File.Exists(UnixFile)) File.Delete(UnixFile);
                return;
            }
            Directory.CreateDirectory(Path.GetDirectoryName(UnixFile)!);
            File.WriteAllText(UnixFile, OperatingSystem.IsMacOS()
                ? $"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>org.ufs.desktop</string><key>ProgramArguments</key><array><string>{Exe}</string><string>--tray</string></array><key>RunAtLoad</key><true/></dict></plist>\n"
                : $"[Desktop Entry]\nType=Application\nName=UFS\nExec=\"{Exe}\" --tray\nX-GNOME-Autostart-enabled=true\n");
        }
    }

    private static string UnixFile
    {
        get
        {
            var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
            return OperatingSystem.IsMacOS()
                ? Path.Combine(home, "Library", "LaunchAgents", "org.ufs.desktop.plist")
                : Path.Combine(home, ".config", "autostart", "ufs.desktop");
        }
    }
}

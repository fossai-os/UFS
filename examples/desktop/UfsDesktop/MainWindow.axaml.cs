using System.ComponentModel;
using System.Diagnostics;
using System.Text.Json.Nodes;
using Avalonia.Controls;
using Avalonia.Interactivity;
using Avalonia.Platform.Storage;
using Ufs;

namespace UfsDesktop;

public partial class MainWindow : Window
{
    private UfsHost Host => UfsHost.Instance;

    public MainWindow()
    {
        InitializeComponent();
        DataContext = Host;
        Host.PropertyChanged += OnHostChanged;
        Host.Vaults.CollectionChanged += (_, _) => UpdateHeader();
        UpdateHeader();
    }

    private void OnHostChanged(object? s, PropertyChangedEventArgs e) => UpdateHeader();

    private void UpdateHeader()
    {
        QuestionsButton.IsVisible = Host.OpenQuestions > 0;
        PauseButton.Content = Host.Paused ? Loc.T("Продолжить", "Resume") : Loc.T("Пауза", "Pause");
        EmptyPanel.IsVisible = Host.Vaults.Count == 0;
        VaultScroll.IsVisible = Host.Vaults.Count > 0;
        AddStorageButton.IsVisible = Host.Vaults.Count > 0;
    }

    protected override void OnClosing(WindowClosingEventArgs e)
    {
        // Closing the window keeps UFS running in the tray.
        if (!App.Quitting)
        {
            e.Cancel = true;
            Hide();
        }
        base.OnClosing(e);
    }

    private static T Ctx<T>(object? sender) where T : class => (T)((Control)sender!).DataContext!;

    private async Task Run(Func<Task> action)
    {
        try
        {
            await action();
        }
        catch (UfsException ex)
        {
            await Dialogs.Info(this, Loc.T("Не получилось", "Something went wrong"), Errors.Explain(ex));
        }
        await Host.Refresh();
    }

    private void OnQuestions(object? s, RoutedEventArgs e) => App.Current2.ShowQuestions();
    private void OnSyncNow(object? s, RoutedEventArgs e) => _ = Host.SyncAll();
    private void OnPause(object? s, RoutedEventArgs e) => _ = Host.SetPaused(!Host.Paused);
    private void OnSettings(object? s, RoutedEventArgs e) => new SettingsWindow().ShowDialog(this);
    private void OnAddStorage(object? s, RoutedEventArgs e) => new WizardWindow().ShowDialog(this);

    private void OnAddFolder(object? s, RoutedEventArgs e)
    {
        var v = Ctx<VaultVm>(s);
        new AddFolderWindow(v.Id).ShowDialog(this);
    }

    private async void OnUnlock(object? s, RoutedEventArgs e)
    {
        var v = Ctx<VaultVm>(s);
        var pw = await Dialogs.Prompt(this, Loc.T("Пароль хранилища", "Storage password"),
            Loc.T($"Введите пароль хранилища «{v.Name}» (или 24 слова ключа восстановления).", $"Enter the password of \"{v.Name}\" (or the 24-word recovery phrase)."), secret: true);
        if (string.IsNullOrEmpty(pw)) return;
        var isPhrase = pw.Trim().Split(' ', StringSplitOptions.RemoveEmptyEntries).Length >= 12;
        await Run(() => Host.Client.CallAsync("vault.unlock", new JsonObject
        {
            ["vault"] = v.Id,
            [isPhrase ? "recovery_phrase" : "password"] = pw.Trim(),
        }));
    }

    private void OnOpenFolder(object? s, RoutedEventArgs e)
    {
        var f = Ctx<FolderVm>(s);
        if (f.LocalPath != null && Directory.Exists(f.LocalPath))
            Process.Start(new ProcessStartInfo(f.LocalPath) { UseShellExecute = true });
    }

    private async void OnConnectFolder(object? s, RoutedEventArgs e)
    {
        var f = Ctx<FolderVm>(s);
        var picked = await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions
        {
            Title = Loc.T($"Куда положить папку «{f.Name}» на этом компьютере?", $"Where should \"{f.Name}\" be on this computer?"),
        });
        var path = picked.FirstOrDefault()?.TryGetLocalPath();
        if (path == null) return;
        await Run(async () =>
        {
            var r = await Host.Client.CallAsync("folder.connect", new JsonObject { ["vault"] = f.Vault, ["folder"] = f.Id, ["local_path"] = path });
            if ((string?)r?["result"] == "needs_answer") App.Current2.ShowQuestions();
            else _ = Host.SyncAll();
        });
    }

    private async void OnPauseFolder(object? s, RoutedEventArgs e)
    {
        var f = Ctx<FolderVm>(s);
        await Run(() => Host.Client.CallAsync("folder.pause", new JsonObject { ["vault"] = f.Vault, ["folder"] = f.Id, ["paused"] = !f.Paused }));
    }

    private void OnFolderMenu(object? s, RoutedEventArgs e)
    {
        var f = Ctx<FolderVm>(s);
        var menu = new MenuFlyout();
        menu.Items.Add(MenuItem(Loc.T("Настройки папки…", "Folder settings…"), () => new FolderSettingsWindow(f).ShowDialog(this)));
        menu.Items.Add(MenuItem(Loc.T("История версий…", "Version history…"), () => new HistoryWindow(f).ShowDialog(this)));
        if (f.Connected)
        {
            menu.Items.Add(MenuItem(Loc.T("Отключить на этом компьютере…", "Disconnect on this computer…"), async () =>
            {
                if (await Dialogs.Confirm(this, Loc.T("Отключить папку?", "Disconnect the folder?"),
                        Loc.T($"Папка «{f.Name}» перестанет синхронизироваться на этом компьютере. Файлы останутся на месте, на других компьютерах ничего не изменится.",
                              $"\"{f.Name}\" will stop synchronizing on this computer. Files stay where they are; other computers are not affected.")))
                    await Run(() => Host.Client.CallAsync("folder.disconnect", new JsonObject { ["vault"] = f.Vault, ["folder"] = f.Id }));
            }));
        }
        menu.ShowAt((Control)s!);
    }

    private void OnVaultMenu(object? s, RoutedEventArgs e)
    {
        var v = Ctx<VaultVm>(s);
        var menu = new MenuFlyout();
        if (v.Open)
        {
            menu.Items.Add(MenuItem(Loc.T("Компьютеры…", "Computers…"), async () =>
            {
                var list = (await Host.Client.CallAsync("vault.devices", new JsonObject { ["vault"] = v.Id }))!.AsArray();
                var text = string.Join("\n", list.Select(d => $"• {(string?)d!["name"]}" +
                    ((bool?)d["this_computer"] == true ? Loc.T(" (этот компьютер)", " (this computer)") : " — " + Loc.Ago((long?)d["last_seen_ms"] ?? 0))));
                await Dialogs.Info(this, Loc.T("Компьютеры этого хранилища", "Computers of this storage"), text);
            }));
            menu.Items.Add(MenuItem(Loc.T("Место в хранилище…", "Storage space…"), async () => await Run(async () =>
            {
                var c = (await Host.Client.CallAsync("vault.capacity", new JsonObject { ["vault"] = v.Id }))!;
                await Dialogs.Info(this, Loc.T("Место в хранилище", "Storage space"), Capacity(c));
            })));
            menu.Items.Add(MenuItem(Loc.T("Сменить пароль…", "Change password…"), async () =>
            {
                var pw = await Dialogs.NewPassword(this);
                if (pw != null) await Run(() => Host.Client.CallAsync("vault.change_password", new JsonObject { ["vault"] = v.Id, ["new_password"] = pw }));
            }));
            menu.Items.Add(MenuItem(Loc.T("Новый ключ восстановления…", "New recovery phrase…"), async () =>
            {
                if (!await Dialogs.Confirm(this, Loc.T("Создать новый ключ?", "Create a new phrase?"),
                        Loc.T("Старые 24 слова перестанут работать. Новые нужно будет записать.", "The old 24 words stop working. You will need to write down the new ones."))) return;
                await Run(async () =>
                {
                    var r = await Host.Client.CallAsync("vault.renew_recovery", new JsonObject { ["vault"] = v.Id });
                    await new RecoveryPhraseWindow((string)r!["recovery_phrase"]!).ShowDialog(this);
                });
            }));
        }
        menu.Items.Add(MenuItem(Loc.T("Изменить данные доступа…", "Change access data…"),
            () => new WizardWindow(v.Id, v.Name).ShowDialog(this)));
        menu.Items.Add(MenuItem(Loc.T("Отключить хранилище от этого компьютера…", "Remove from this computer…"), async () =>
        {
            if (await Dialogs.Confirm(this, Loc.T("Отключить хранилище?", "Remove the storage?"),
                    Loc.T($"«{v.Name}» перестанет синхронизироваться на этом компьютере, сохранённый ключ будет удалён. Файлы на диске и данные в облаке не удаляются; подключить снова можно паролем.",
                          $"\"{v.Name}\" will stop synchronizing on this computer and its saved key is removed. Files on disk and data in the cloud are not deleted; you can connect again with the password.")))
                await Run(() => Host.Client.CallAsync("vault.forget", new JsonObject { ["vault"] = v.Id }));
        }));
        menu.ShowAt((Control)s!);
    }

    private static MenuItem MenuItem(string header, Action action)
    {
        var m = new MenuItem { Header = header };
        m.Click += (_, _) => action();
        return m;
    }

    private static string Capacity(JsonNode c)
    {
        string? Sz(string k) => c[k] is JsonNode n ? Loc.Size((long)n) : null;
        var lines = new List<string>();
        if (Sz("used") is { } u) lines.Add(Loc.T("Занято: ", "Used: ") + u);
        if (Sz("free") is { } f) lines.Add(Loc.T("Свободно: ", "Free: ") + f);
        if (Sz("total") is { } t) lines.Add(Loc.T("Всего: ", "Total: ") + t);
        if (Sz("soft_limit") is { } sl) lines.Add(Loc.T("Рекомендуемый предел: ", "Recommended limit: ") + sl);
        if (Sz("max_object") is { } mo) lines.Add(Loc.T("Самый большой объект: ", "Largest object: ") + mo);
        foreach (var n in c["notes"]?.AsArray() ?? new JsonArray()) lines.Add("• " + (string?)n);
        return lines.Count == 0 ? Loc.T("Хранилище не сообщает сведений о месте.", "The storage reports no space information.") : string.Join("\n", lines);
    }
}

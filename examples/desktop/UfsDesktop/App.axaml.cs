using System.ComponentModel;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.ApplicationLifetimes;
using Avalonia.Markup.Xaml;
using Avalonia.Platform;
using Avalonia.Threading;

namespace UfsDesktop;

public partial class App : Application
{
    private TrayIcon? _tray;
    private NativeMenuItem? _pauseItem;
    private MainWindow? _main;
    private QuestionsWindow? _questions;
    public static bool Quitting { get; private set; }

    public static App Current2 => (App)Current!;

    public override void Initialize() => AvaloniaXamlLoader.Load(this);

    public override void OnFrameworkInitializationCompleted()
    {
        if (ApplicationLifetime is IClassicDesktopStyleApplicationLifetime)
        {
            var host = UfsHost.Instance;
            try
            {
                host.Start();
            }
            catch (Exception ex)
            {
                var w = new MessageWindow(Loc.T("UFS не запустился", "UFS could not start"), ex.Message);
                w.Closed += (_, _) => Quit();
                w.Show();
                base.OnFrameworkInitializationCompleted();
                return;
            }
            CreateTray();
            host.PropertyChanged += OnHostChanged;
            host.NewQuestions += n =>
            {
                if (_main is not { IsVisible: true } && _questions is not { IsVisible: true }) NotifyWindow.ShowQuestions(n);
            };
            SingleInstance.Listen(() => Dispatcher.UIThread.Post(ShowMain));
            if (!Program.StartHidden) ShowMain();
            if (host.Client.Vaults().Count == 0) ShowWizard();
            // new versions from the GitHub releases (installed copies only)
            DispatcherTimer.RunOnce(() => _ = Updates.CheckAsync(MainForDialogs, manual: false), TimeSpan.FromSeconds(10));
        }
        base.OnFrameworkInitializationCompleted();
    }

    private static WindowIcon Icon(string name) => new(AssetLoader.Open(new Uri($"avares://UfsDesktop/Assets/{name}.png")));

    private void CreateTray()
    {
        var menu = new NativeMenu();
        menu.Add(Item(Loc.T("Открыть UFS", "Open UFS"), ShowMain));
        menu.Add(Item(Loc.T("Синхронизировать сейчас", "Sync now"), () => _ = UfsHost.Instance.SyncAll()));
        menu.Add(Item(Loc.T("Вопросы…", "Questions…"), ShowQuestions));
        _pauseItem = Item("", () => _ = UfsHost.Instance.SetPaused(!UfsHost.Instance.Paused));
        menu.Add(_pauseItem);
        menu.Add(Item(Loc.T("Проверить обновления…", "Check for updates…"), () => _ = Updates.CheckAsync(MainForDialogs, manual: true)));
        menu.Add(new NativeMenuItemSeparator());
        menu.Add(Item(Loc.T("Выход", "Quit"), Quit));
        _tray = new TrayIcon { Menu = menu, Icon = Icon("tray-idle"), ToolTipText = "UFS", IsVisible = true };
        _tray.Clicked += (_, _) => ShowMain();
        TrayIcon.SetIcons(this, new TrayIcons { _tray });
        UpdateTray();
    }

    private static NativeMenuItem Item(string header, Action action)
    {
        var i = new NativeMenuItem(header);
        i.Click += (_, _) => action();
        return i;
    }

    private void OnHostChanged(object? sender, PropertyChangedEventArgs e) => UpdateTray();

    private void UpdateTray()
    {
        if (_tray == null) return;
        var h = UfsHost.Instance;
        var icon = h.Paused ? "tray-paused" : h.OpenQuestions > 0 ? "tray-attention" : h.LastError != null ? "tray-error" : h.Syncing ? "tray-sync" : "tray-idle";
        _tray.Icon = Icon(icon);
        _tray.ToolTipText = "UFS — " + h.StatusText;
        if (_pauseItem != null) _pauseItem.Header = h.Paused ? Loc.T("Продолжить синхронизацию", "Resume sync") : Loc.T("Приостановить синхронизацию", "Pause sync");
    }

    public void ShowMain()
    {
        _main ??= new MainWindow();
        _main.Show();
        if (_main.WindowState == WindowState.Minimized) _main.WindowState = WindowState.Normal;
        _main.Activate();
    }

    public void ShowQuestions()
    {
        if (_questions is not { IsVisible: true })
        {
            _questions = new QuestionsWindow();
            _questions.Show();
        }
        _questions.Activate();
    }

    public void ShowWizard()
    {
        var w = new WizardWindow();
        if (_main is { IsVisible: true }) w.ShowDialog(_main);
        else w.Show();
    }

    /// <summary>Owner for update dialogs: the main window, shown if it was in the tray.</summary>
    private Window MainForDialogs()
    {
        ShowMain();
        return _main!;
    }

    /// <summary>Stops UFS before an update restarts the program (releases the storages).</summary>
    public static void PrepareForRestart()
    {
        Quitting = true;
        if (Current2._tray != null) Current2._tray.IsVisible = false;
        UfsHost.Instance.Stop();
    }

    public void Quit()
    {
        Quitting = true;
        if (_tray != null) _tray.IsVisible = false;
        UfsHost.Instance.Stop();
        (ApplicationLifetime as IClassicDesktopStyleApplicationLifetime)?.Shutdown();
    }
}

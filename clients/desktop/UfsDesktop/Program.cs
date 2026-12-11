using Avalonia;

namespace UfsDesktop;

internal static class Program
{
    /// <summary>Started with --tray (autostart): stay in the tray, do not open the window.</summary>
    public static bool StartHidden { get; private set; }

    [STAThread]
    public static int Main(string[] args)
    {
        StartHidden = args.Contains("--tray");
        // One copy per user: a second copy would find the vaults locked.
        using var single = new Mutex(true, "Local\\UFS-Desktop-" + Environment.UserName, out var first);
        if (!first)
        {
            SingleInstance.SignalFirst();
            return 0;
        }
        return BuildAvaloniaApp().StartWithClassicDesktopLifetime(args, Avalonia.Controls.ShutdownMode.OnExplicitShutdown);
    }

    public static AppBuilder BuildAvaloniaApp() =>
        AppBuilder.Configure<App>().UsePlatformDetect().WithInterFont().LogToTrace();
}

/// <summary>A second start shows the window of the running copy.</summary>
internal static class SingleInstance
{
    private static string Name => "UFS-Desktop-Show-" + Environment.UserName;

    public static void SignalFirst()
    {
        try
        {
            if (EventWaitHandle.TryOpenExisting(Name, out var ev)) ev.Set();
        }
        catch
        {
            // ignore
        }
    }

    public static void Listen(Action onShow)
    {
        var ev = new EventWaitHandle(false, EventResetMode.AutoReset, Name);
        var t = new Thread(() =>
        {
            while (true)
            {
                ev.WaitOne();
                onShow();
            }
        }) { IsBackground = true, Name = "ufs-show" };
        t.Start();
    }
}

using Avalonia;

namespace UfsDesktop;

internal static class Program
{
    /// <summary>Started with --tray (autostart): stay in the tray, do not open the window.</summary>
    public static bool StartHidden { get; private set; }

    [STAThread]
    public static int Main(string[] args)
    {
        // Installer and update hooks (Velopack): must run before anything else.
        Velopack.VelopackApp.Build().Run();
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

/// <summary>A second start shows the window of the running copy (named pipe: works on Windows, macOS and Linux).</summary>
internal static class SingleInstance
{
    private static string Name => "UFS-Desktop-Show-" + Environment.UserName;

    public static void SignalFirst()
    {
        try
        {
            using var c = new System.IO.Pipes.NamedPipeClientStream(".", Name, System.IO.Pipes.PipeDirection.Out);
            c.Connect(2000);
            c.WriteByte(1);
        }
        catch
        {
            // the first copy is closing or not listening yet
        }
    }

    public static void Listen(Action onShow)
    {
        var t = new Thread(() =>
        {
            while (true)
            {
                try
                {
                    using var s = new System.IO.Pipes.NamedPipeServerStream(Name, System.IO.Pipes.PipeDirection.In, 1,
                        System.IO.Pipes.PipeTransmissionMode.Byte, System.IO.Pipes.PipeOptions.CurrentUserOnly);
                    s.WaitForConnection();
                    s.ReadByte();
                    onShow();
                }
                catch
                {
                    Thread.Sleep(1000);
                }
            }
        }) { IsBackground = true, Name = "ufs-show" };
        t.Start();
    }
}

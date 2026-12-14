using Avalonia.Controls;
using Velopack;
using Velopack.Sources;

namespace UfsDesktop;

/// <summary>Updates of the installed program from the GitHub releases (Velopack).</summary>
internal static class Updates
{
    public const string Repository = "https://github.com/fossai-os/UFS";

    private static bool _busy;

    /// <summary>
    /// Looks for a newer release; asks "Обновить / Позже". Quiet (no messages) unless
    /// <paramref name="manual"/>: no network, no releases or a portable copy are not errors.
    /// </summary>
    public static async Task CheckAsync(Func<Window> owner, bool manual)
    {
        if (_busy) return;
        _busy = true;
        try
        {
            var mgr = new UpdateManager(new GithubSource(Repository, null, true));
            if (!mgr.IsInstalled)
            {
                if (manual)
                    await Dialogs.Info(owner(), Loc.T("Обновления", "Updates"),
                        Loc.T("Эта копия UFS не установлена (переносная версия). Новые версии — на странице выпусков:\n" + Repository + "/releases",
                              "This copy of UFS is not installed (portable). New versions are on the releases page:\n" + Repository + "/releases"));
                return;
            }
            var info = await mgr.CheckForUpdatesAsync();
            if (info == null)
            {
                if (manual)
                    await Dialogs.Info(owner(), Loc.T("Обновления", "Updates"), Loc.T("У вас последняя версия UFS.", "You have the latest version of UFS."));
                return;
            }
            var version = info.TargetFullRelease.Version.ToString();
            if (!await Dialogs.Confirm(owner(), Loc.T("Есть новая версия UFS", "A new version of UFS"),
                    Loc.T($"Доступна версия {version}. Обновить сейчас? UFS перезапустится, синхронизация продолжится сама.",
                          $"Version {version} is available. Update now? UFS restarts and synchronization goes on by itself."),
                    Loc.T("Обновить", "Update"), Loc.T("Позже", "Later")))
                return;
            await mgr.DownloadUpdatesAsync(info);
            App.PrepareForRestart();
            mgr.ApplyUpdatesAndRestart(info.TargetFullRelease);
        }
        catch (Exception ex)
        {
            if (manual)
                await Dialogs.Info(owner(), Loc.T("Обновления", "Updates"), Loc.T("Не удалось проверить обновления: ", "Could not check for updates: ") + ex.Message);
        }
        finally
        {
            _busy = false;
        }
    }
}

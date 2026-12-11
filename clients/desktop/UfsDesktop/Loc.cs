using System.Globalization;
using Avalonia.Markup.Xaml;

namespace UfsDesktop;

/// <summary>Interface language: Russian or English (from the settings, else from Windows).</summary>
public static class Loc
{
    public static bool Ru { get; set; } = CultureInfo.CurrentUICulture.TwoLetterISOLanguageName is "ru" or "uk" or "be" or "kk";

    public static string T(string ru, string en) => Ru ? ru : en;

    public static string Size(long bytes)
    {
        string[] u = Ru ? ["Б", "КБ", "МБ", "ГБ", "ТБ"] : ["B", "KB", "MB", "GB", "TB"];
        double v = bytes;
        var i = 0;
        while (v >= 1024 && i < u.Length - 1)
        {
            v /= 1024;
            i++;
        }
        return i == 0 ? $"{bytes} {u[0]}" : $"{v:0.#} {u[i]}";
    }

    public static string Ago(long ms)
    {
        if (ms <= 0) return T("ещё не было", "never");
        var d = DateTimeOffset.UtcNow - DateTimeOffset.FromUnixTimeMilliseconds(ms);
        if (d.TotalSeconds < 60) return T("только что", "just now");
        if (d.TotalMinutes < 60) return T($"{(int)d.TotalMinutes} мин назад", $"{(int)d.TotalMinutes} min ago");
        if (d.TotalHours < 24) return T($"{(int)d.TotalHours} ч назад", $"{(int)d.TotalHours} h ago");
        return DateTimeOffset.FromUnixTimeMilliseconds(ms).ToLocalTime().ToString("g");
    }
}

/// <summary>XAML: Text="{l:T Ru='Добавить', En='Add'}".</summary>
public sealed class T : MarkupExtension
{
    public string Ru { get; set; } = "";
    public string En { get; set; } = "";
    public override object ProvideValue(IServiceProvider serviceProvider) => Loc.Ru ? Ru : En;
}

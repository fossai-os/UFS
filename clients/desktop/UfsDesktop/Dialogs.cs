using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Layout;
using Avalonia.Media;
using Ufs;

namespace UfsDesktop;

/// <summary>Human explanations of UFS error codes.</summary>
public static class Errors
{
    public static string Explain(UfsException e) => Explain(e.Code, e.Message);

    public static string Explain(string code, string details)
    {
        var text = code switch
        {
            "wrong_secret" => Loc.T("Неверный пароль или ключ восстановления.", "Wrong password or recovery phrase."),
            "storage_auth" => Loc.T("Хранилище не приняло логин, пароль или токен. Проверьте их; для Nextcloud, Яндекса и Mail.ru нужен «пароль приложения», для GitHub/GitLab — токен с правом записи в репозиторий.",
                "The storage rejected the login, password or token. For Nextcloud, Yandex and Mail.ru use an \"app password\"; for GitHub/GitLab a token with write access to the repository."),
            "storage_network" => Loc.T("Нет связи с хранилищем. Проверьте интернет и адрес. UFS повторит попытку сам.", "Cannot reach the storage. Check the internet connection and the address. UFS will retry by itself."),
            "storage_quota" => Loc.T("В хранилище закончилось место.", "The storage is full."),
            "storage_rate_limit" => Loc.T("Хранилище просит подождать (слишком много запросов). UFS продолжит позже.", "The storage asks to wait (too many requests). UFS will continue later."),
            "storage_too_large" => Loc.T("Файл слишком большой для этого хранилища.", "The file is too large for this storage."),
            "vault_exists" => Loc.T("В этом месте уже есть хранилище UFS. Чтобы использовать его, выберите «Подключить существующее».", "This place already contains a UFS storage. Choose \"Connect an existing one\" to use it."),
            "no_vault" => Loc.T("В этом месте нет хранилища UFS. Проверьте адрес или создайте новое хранилище.", "There is no UFS storage here. Check the address or create a new storage."),
            "vault_locked" => Loc.T("Хранилище заблокировано на этом компьютере: введите пароль.", "The storage is locked on this computer: enter the password."),
            "vault_in_use" => Loc.T("Это хранилище уже подключено (возможно, открыта ещё одна копия UFS).", "This storage is already connected (maybe another copy of UFS is running)."),
            "io_error" => Loc.T("Ошибка доступа к файлам на этом компьютере.", "A file access error on this computer."),
            _ => Loc.T("Ошибка UFS.", "UFS error."),
        };
        return text + "\n\n" + Loc.T("Подробности: ", "Details: ") + details;
    }
}

/// <summary>Small dialogs built in code.</summary>
public static class Dialogs
{
    private static Window Make(string title, Control content, double width = 460) => new()
    {
        Title = title,
        Width = width,
        SizeToContent = SizeToContent.Height,
        CanResize = false,
        WindowStartupLocation = WindowStartupLocation.CenterOwner,
        Content = new Border { Padding = new Thickness(20), Child = content },
        ShowInTaskbar = false,
    };

    private static StackPanel Buttons(params Button[] b)
    {
        var p = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, HorizontalAlignment = HorizontalAlignment.Right, Margin = new Thickness(0, 12, 0, 0) };
        foreach (var x in b) p.Children.Add(x);
        return p;
    }

    public static TextBlock Text(string s, bool hint = false) => new() { Text = s, TextWrapping = TextWrapping.Wrap, Opacity = hint ? 0.7 : 1 };

    public static async Task Info(Window owner, string title, string text)
    {
        var ok = new Button { Content = "OK", IsDefault = true };
        var w = Make(title, new StackPanel { Spacing = 8, Children = { new SelectableTextBlock { Text = text, TextWrapping = TextWrapping.Wrap }, Buttons(ok) } });
        ok.Click += (_, _) => w.Close();
        await w.ShowDialog(owner);
    }

    public static async Task<bool> Confirm(Window owner, string title, string text, string? yes = null, string? no = null)
    {
        var y = new Button { Content = yes ?? Loc.T("Да", "Yes"), IsDefault = true, Classes = { "accent" } };
        var n = new Button { Content = no ?? Loc.T("Отмена", "Cancel"), IsCancel = true };
        var w = Make(title, new StackPanel { Spacing = 8, Children = { Text(text), Buttons(y, n) } });
        var result = false;
        y.Click += (_, _) => { result = true; w.Close(); };
        n.Click += (_, _) => w.Close();
        await w.ShowDialog(owner);
        return result;
    }

    public static async Task<string?> Prompt(Window owner, string title, string text, bool secret = false, string initial = "")
    {
        var box = new TextBox { Text = initial, PasswordChar = secret ? '●' : '\0', RevealPassword = false };
        var ok = new Button { Content = "OK", IsDefault = true, Classes = { "accent" } };
        var cancel = new Button { Content = Loc.T("Отмена", "Cancel"), IsCancel = true };
        var w = Make(title, new StackPanel { Spacing = 8, Children = { Text(text), box, Buttons(ok, cancel) } });
        string? result = null;
        ok.Click += (_, _) => { result = box.Text; w.Close(); };
        cancel.Click += (_, _) => w.Close();
        w.Opened += (_, _) => box.Focus();
        await w.ShowDialog(owner);
        return result;
    }

    /// <summary>New password typed twice; null when cancelled.</summary>
    public static async Task<string?> NewPassword(Window owner)
    {
        var a = new TextBox { PasswordChar = '●', Watermark = Loc.T("Новый пароль", "New password") };
        var b = new TextBox { PasswordChar = '●', Watermark = Loc.T("Ещё раз", "Again") };
        var err = new TextBlock { Foreground = Brushes.IndianRed, TextWrapping = TextWrapping.Wrap };
        var ok = new Button { Content = "OK", IsDefault = true, Classes = { "accent" } };
        var cancel = new Button { Content = Loc.T("Отмена", "Cancel"), IsCancel = true };
        var w = Make(Loc.T("Новый пароль", "New password"), new StackPanel
        {
            Spacing = 8,
            Children = { Text(PasswordRules.Hint, true), a, b, err, Buttons(ok, cancel) },
        });
        string? result = null;
        ok.Click += (_, _) =>
        {
            var problem = PasswordRules.Check(a.Text, b.Text);
            if (problem != null) { err.Text = problem; return; }
            result = a.Text;
            w.Close();
        };
        cancel.Click += (_, _) => w.Close();
        await w.ShowDialog(owner);
        return result;
    }
}

public static class PasswordRules
{
    public static string Hint => Loc.T(
        "Пароль шифрует все ваши файлы. Его не знает никто, кроме вас: ни облако, ни разработчики UFS. Минимум 8 символов; лучше фраза из нескольких слов.",
        "The password encrypts all your files. Nobody else knows it: not the cloud, not the UFS developers. At least 8 characters; a phrase of several words is best.");

    public static string? Check(string? a, string? b)
    {
        if (string.IsNullOrEmpty(a) || a.Length < 8) return Loc.T("Пароль слишком короткий: нужно не меньше 8 символов.", "The password is too short: at least 8 characters.");
        if (a != b) return Loc.T("Пароли не совпадают.", "Passwords do not match.");
        return null;
    }
}

/// <summary>Standalone message window (used when nothing else is open).</summary>
public sealed class MessageWindow : Window
{
    public MessageWindow(string title, string text)
    {
        Title = title;
        Width = 460;
        SizeToContent = SizeToContent.Height;
        WindowStartupLocation = WindowStartupLocation.CenterScreen;
        var ok = new Button { Content = "OK", HorizontalAlignment = HorizontalAlignment.Right };
        ok.Click += (_, _) => Close();
        Content = new StackPanel { Margin = new Thickness(20), Spacing = 12, Children = { new SelectableTextBlock { Text = text, TextWrapping = TextWrapping.Wrap }, ok } };
    }
}

/// <summary>Shows the 24 words once and asks to confirm they are written down.</summary>
public sealed class RecoveryPhraseWindow : Window
{
    public RecoveryPhraseWindow(string phrase)
    {
        Title = Loc.T("Ключ восстановления", "Recovery phrase");
        Width = 560;
        SizeToContent = SizeToContent.Height;
        CanResize = false;
        WindowStartupLocation = WindowStartupLocation.CenterOwner;
        Content = new Border { Padding = new Thickness(20), Child = RecoveryPhrasePanel.Build(phrase, () => Close(), this) };
    }

    protected override void OnClosing(WindowClosingEventArgs e)
    {
        if (!RecoveryPhrasePanel.Confirmed(this)) e.Cancel = true;
        base.OnClosing(e);
    }
}

public static class RecoveryPhrasePanel
{
    private static readonly AttachedProperty<bool> ConfirmedProperty =
        AvaloniaProperty.RegisterAttached<Window, Window, bool>("UfsConfirmed");

    public static bool Confirmed(Window w) => w.GetValue(ConfirmedProperty);

    /// <summary>Words in a 4×6 grid, copy button, "I wrote it down" checkbox and Continue.</summary>
    public static Control Build(string phrase, Action onDone, Window? owner)
    {
        var words = phrase.Split(' ', StringSplitOptions.RemoveEmptyEntries);
        var grid = new UniformGrid { Columns = 4, Margin = new Thickness(0, 8) };
        for (var i = 0; i < words.Length; i++)
        {
            grid.Children.Add(new Border
            {
                Margin = new Thickness(3),
                Padding = new Thickness(8, 6),
                CornerRadius = new CornerRadius(6),
                Background = new SolidColorBrush(Color.FromArgb(30, 37, 99, 235)),
                Child = new TextBlock { Text = $"{i + 1}. {words[i]}", FontFamily = new FontFamily("Consolas,monospace") },
            });
        }
        var copy = new Button { Content = Loc.T("Скопировать", "Copy") };
        copy.Click += async (_, _) =>
        {
            var top = owner ?? TopLevel.GetTopLevel(copy) as Window;
            if (top?.Clipboard != null) await top.Clipboard.SetTextAsync(phrase);
        };
        var check = new CheckBox { Content = Loc.T("Я записал(а) эти 24 слова и храню их в надёжном месте", "I have written down these 24 words and keep them in a safe place") };
        var next = new Button { Content = Loc.T("Продолжить", "Continue"), IsEnabled = false, Classes = { "accent" }, HorizontalAlignment = HorizontalAlignment.Right };
        AutomationProperties.SetAutomationId(check, "PhraseWritten");
        AutomationProperties.SetAutomationId(next, "PhraseContinue");
        AutomationProperties.SetAutomationId(copy, "PhraseCopy");
        check.IsCheckedChanged += (_, _) => next.IsEnabled = check.IsChecked == true;
        next.Click += (_, _) =>
        {
            owner?.SetValue(ConfirmedProperty, true);
            onDone();
        };
        return new StackPanel
        {
            Spacing = 8,
            Children =
            {
                new TextBlock { Text = Loc.T("Запишите ключ восстановления", "Write down the recovery phrase"), FontSize = 18, FontWeight = FontWeight.SemiBold },
                Dialogs.Text(Loc.T(
                    "Если вы забудете пароль, эти 24 слова — единственный способ открыть ваши файлы. Запишите их на бумаге (или сохраните в менеджере паролей) и никому не показывайте. Восстановить их не сможет никто, в том числе разработчики UFS.",
                    "If you forget the password, these 24 words are the only way to open your files. Write them on paper (or keep them in a password manager) and never show them to anyone. Nobody can restore them, including the UFS developers.")),
                grid,
                copy,
                check,
                next,
            },
        };
    }
}

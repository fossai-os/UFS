using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Ufs;

namespace UfsDesktop;

/// <summary>Questions from UFS: conflicts, first connection, mass deletion, bad names.</summary>
public sealed class QuestionsWindow : Window
{
    private readonly StackPanel _list = new() { Spacing = 12 };
    private UfsHost Host => UfsHost.Instance;

    public QuestionsWindow()
    {
        Title = Loc.T("UFS — нужен ваш ответ", "UFS — your answer is needed");
        Width = 720;
        Height = 640;
        Icon = new WindowIcon(Avalonia.Platform.AssetLoader.Open(new Uri("avares://UfsDesktop/Assets/ufs.png")));
        WindowStartupLocation = WindowStartupLocation.CenterScreen;
        var intro = Dialogs.Text(Loc.T(
            "UFS никогда не решает спорные случаи сам. Пока вы не ответите, обе версии файлов сохранены и ничего не удаляется.",
            "UFS never decides disputed cases on its own. Until you answer, both versions are kept and nothing is deleted."), true);
        DockPanel.SetDock(intro, Dock.Top);
        intro.Margin = new Thickness(0, 0, 0, 12);
        Content = new DockPanel { Margin = new Thickness(20), Children = { intro, new ScrollViewer { Content = _list } } };
        Opened += async (_, _) => await Reload();
        Host.PropertyChanged += OnHost;
        Closed += (_, _) => Host.PropertyChanged -= OnHost;
    }

    private async void OnHost(object? s, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(UfsHost.OpenQuestions)) await Reload();
    }

    private async Task Reload()
    {
        JsonArray qs;
        try
        {
            qs = (await Host.Client.CallAsync("questions.list"))!.AsArray();
        }
        catch (UfsException ex)
        {
            _list.Children.Clear();
            _list.Children.Add(Dialogs.Text(Errors.Explain(ex)));
            return;
        }
        _list.Children.Clear();
        var open = qs.Where(q => (string?)q!["state"] == "open").ToList();
        if (open.Count == 0)
        {
            _list.Children.Add(new TextBlock { Text = Loc.T("Вопросов нет — всё в порядке.", "No questions — everything is fine."), FontSize = 16 });
            return;
        }
        foreach (var q in open) _list.Children.Add(Card(q!));
    }

    private Control Card(JsonNode q)
    {
        var vault = (string)q["vault"]!;
        var id = (string)q["id"]!;
        var kind = (string?)q["kind"];
        var similar = new CheckBox
        {
            Content = Loc.T("Так же поступить со всеми похожими вопросами", "Do the same for all similar questions"),
            IsVisible = kind == "file_conflict",
        };
        var buttons = new WrapPanel { Orientation = Orientation.Horizontal };
        var first = true;
        foreach (var c in q["choices"]!.AsArray())
        {
            var b = new Button
            {
                Content = (string?)c!["label"],
                Margin = new Thickness(0, 4, 8, 0),
            };
            if (first) b.Classes.Add("accent");
            first = false;
            ToolTip.SetTip(b, (string?)c["description"]);
            var choice = (string)c["id"]!;
            b.Click += async (_, _) =>
            {
                if (choice is "delete_everywhere" or "delete_here" or "take_remote" or "take_local")
                {
                    var desc = (string?)c["description"] ?? "";
                    if (!await Dialogs.Confirm(this, Loc.T("Подтвердите", "Confirm"), desc + "\n\n" + Loc.T("Заменённые и удалённые файлы попадут в историю версий UFS.", "Replaced and deleted files go to the UFS version history."))) return;
                }
                try
                {
                    await Host.Client.CallAsync("questions.answer", new JsonObject
                    {
                        ["vault"] = vault, ["question"] = id, ["choice"] = choice, ["apply_to_similar"] = similar.IsChecked == true,
                    });
                }
                catch (UfsException ex)
                {
                    await Dialogs.Info(this, Loc.T("Не получилось", "Something went wrong"), Errors.Explain(ex));
                }
                await Host.Refresh();
                await Reload();
                _ = Host.SyncAll();
            };
            buttons.Children.Add(b);
        }
        var where = $"{(string?)q["folder_name"]}{((string?)q["path"] is { Length: > 0 } p ? " · " + p : "")}";
        var descriptions = new StackPanel { Spacing = 2, Margin = new Thickness(0, 4, 0, 0) };
        foreach (var c in q["choices"]!.AsArray())
            descriptions.Children.Add(new TextBlock { Text = $"• {(string?)c!["label"]}: {(string?)c["description"]}", TextWrapping = TextWrapping.Wrap, Opacity = 0.75, FontSize = 12 });
        return new Border
        {
            Classes = { "card" },
            Child = new StackPanel
            {
                Spacing = 6,
                Children =
                {
                    new TextBlock { Text = (string?)q["title"], FontSize = 16, FontWeight = FontWeight.SemiBold, TextWrapping = TextWrapping.Wrap },
                    new TextBlock { Text = where, Opacity = 0.7, TextWrapping = TextWrapping.Wrap },
                    new SelectableTextBlock { Text = (string?)q["explanation"], TextWrapping = TextWrapping.Wrap },
                    descriptions,
                    buttons,
                    similar,
                },
            },
        };
    }
}

/// <summary>Small popup in the corner when questions appear while the window is hidden.</summary>
public sealed class NotifyWindow : Window
{
    private static NotifyWindow? _current;

    public static void ShowQuestions(int count)
    {
        _current?.Close();
        _current = new NotifyWindow(Loc.T($"UFS: нужен ваш ответ ({count})", $"UFS: your answer is needed ({count})"),
            Loc.T("Файл изменили на двух компьютерах или нужно подтвердить действие. Нажмите, чтобы посмотреть.",
                  "A file was changed on two computers or an action needs confirmation. Click to see."));
        _current.Show();
    }

    private NotifyWindow(string title, string text)
    {
        SystemDecorations = SystemDecorations.None;
        Topmost = true;
        ShowInTaskbar = false;
        Width = 340;
        SizeToContent = SizeToContent.Height;
        CanResize = false;
        Content = new Border
        {
            Padding = new Thickness(14),
            BorderThickness = new Thickness(1),
            BorderBrush = new SolidColorBrush(Color.FromRgb(245, 158, 11)),
            Child = new StackPanel
            {
                Spacing = 4,
                Children =
                {
                    new TextBlock { Text = title, FontWeight = FontWeight.SemiBold },
                    new TextBlock { Text = text, TextWrapping = TextWrapping.Wrap, Opacity = 0.8 },
                },
            },
        };
        PointerPressed += (_, _) =>
        {
            Close();
            App.Current2.ShowQuestions();
        };
        Opened += (_, _) =>
        {
            var screen = Screens.Primary?.WorkingArea ?? new PixelRect(0, 0, 1280, 800);
            var scale = Screens.Primary?.Scaling ?? 1;
            Position = new PixelPoint(screen.Right - (int)((Width + 16) * scale), screen.Bottom - (int)((Bounds.Height + 16) * scale));
        };
        DispatcherTimerClose();
    }

    private void DispatcherTimerClose()
    {
        var t = new Avalonia.Threading.DispatcherTimer { Interval = TimeSpan.FromSeconds(15) };
        t.Tick += (_, _) => { t.Stop(); Close(); };
        t.Start();
    }
}

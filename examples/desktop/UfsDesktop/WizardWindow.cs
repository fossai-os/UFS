using System.Text.Json.Nodes;
using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Layout;
using Avalonia.Media;
using Avalonia.Platform.Storage;
using Ufs;

namespace UfsDesktop;

/// <summary>Kinds of storage offered in the wizard.</summary>
internal sealed record StorageKind(string Id, string Title, string Subtitle, string Help, string[] Fields);

/// <summary>Step-by-step: create or connect a storage, password, recovery phrase, folders.</summary>
public sealed class WizardWindow : Window
{
    private static StorageKind[] Kinds => new StorageKind[]
    {
        new("nextcloud", "Nextcloud / ownCloud", Loc.T("свой или арендованный облачный сервер", "your own or hosted cloud server"),
            Loc.T("Адрес — то, что вы открываете в браузере, например https://cloud.example.com.\nПароль лучше создать отдельный: в Nextcloud откройте «Настройки → Безопасность → Пароли приложений», введите имя «UFS» и нажмите «Создать новый пароль приложения».",
                  "The address is what you open in the browser, e.g. https://cloud.example.com.\nCreate a separate password: in Nextcloud open Settings → Security → App passwords, type \"UFS\" and press \"Create new app password\"."),
            new[] { "server", "user", "password", "folder" }),
        new("yandex", Loc.T("Яндекс.Диск", "Yandex Disk"), Loc.T("вход через браузер, без паролей", "sign in through the browser, no passwords"),
            Loc.T("1. Откройте id.yandex.ru → «Безопасность» → «Пароли приложений».\n2. Выберите «Файлы (WebDAV)», назовите его «UFS» и нажмите «Создать».\n3. Скопируйте пароль сюда. Логин — ваш логин Яндекса (без @yandex.ru).\nВнимание: Яндекс ограничивает скорость каждого соединения, через WebDAV UFS работает медленнее, чем со входом через браузер.",
                  "1. Open id.yandex.ru → Security → App passwords.\n2. Choose \"Files (WebDAV)\", name it \"UFS\" and press Create.\n3. Paste the password here. The login is your Yandex login.\nNote: Yandex limits every connection; over WebDAV UFS is slower than with the browser sign-in."),
            new[] { "user", "password", "folder" }),
        new("mailru", Loc.T("Облако Mail.ru", "Mail.ru Cloud"), Loc.T("через WebDAV, нужен пароль приложения", "via WebDAV, needs an app password"),
            Loc.T("1. Откройте настройки почты Mail.ru → «Безопасность» → «Пароли для внешних приложений».\n2. Нажмите «Добавить», назовите «UFS», в доступе выберите «Облако» (WebDAV).\n3. Логин — ваш адрес почты целиком.",
                  "1. Open Mail.ru settings → Security → Passwords for external apps.\n2. Press Add, name it \"UFS\", allow access to Cloud (WebDAV).\n3. The login is your full e-mail address."),
            new[] { "user", "password", "folder" }),
        new("github", "GitHub", Loc.T("бесплатно до ~1 ГБ в репозитории, дальше — в релизах", "free, ~1 GB in the repository, then release assets"),
            Loc.T("1. Войдите на github.com → нажмите аватар → Settings → Developer settings → Personal access tokens → Fine-grained tokens → Generate new token.\n2. Имя «UFS», срок — на ваше усмотрение, Repository access: «All repositories» (или выберите заранее созданный репозиторий).\n3. Permissions → Repository permissions → Contents: «Read and write», Administration: «Read and write» (чтобы UFS сам создал закрытый репозиторий).\n4. Нажмите Generate token и скопируйте его сюда. Репозиторий будет закрытым (private).",
                  "1. On github.com: avatar → Settings → Developer settings → Personal access tokens → Fine-grained tokens → Generate new token.\n2. Name \"UFS\", Repository access: All repositories (or a repository you created).\n3. Repository permissions: Contents \"Read and write\", Administration \"Read and write\" (so UFS can create a private repository).\n4. Generate the token and paste it here. The repository will be private."),
            new[] { "owner", "repo", "token" }),
        new("gitlab", "GitLab", Loc.T("gitlab.com или свой сервер GitLab", "gitlab.com or your own GitLab"),
            Loc.T("1. Создайте пустой закрытый проект (New project → Create blank project, Visibility: Private), например ufs-vault.\n2. В проекте: Settings → Access tokens → Add new token, роль Maintainer, права write_repository.\n3. Адрес — ссылка «Clone with HTTPS», например https://gitlab.com/ivan/ufs-vault.git.",
                  "1. Create an empty private project (New project → Create blank project, Private), e.g. ufs-vault.\n2. In the project: Settings → Access tokens → Add new token, role Maintainer, scope write_repository.\n3. The address is the \"Clone with HTTPS\" link, e.g. https://gitlab.com/ivan/ufs-vault.git."),
            new[] { "giturl", "token" }),
        new("gitea", "Gitea / Forgejo / Gogs", Loc.T("свой git-сервер", "your own git server"),
            Loc.T("Создайте пустой закрытый репозиторий. Адрес — ссылка для клонирования по HTTPS. Вместо пароля можно указать токен доступа (Настройки → Приложения → Создать токен, права на запись в репозиторий).",
                  "Create an empty private repository. The address is the HTTPS clone link. Instead of the password you can use an access token (Settings → Applications → Generate token with repository write access)."),
            new[] { "giturl", "user", "password" }),
        new("bitbucket", "Bitbucket", Loc.T("bitbucket.org", "bitbucket.org"),
            Loc.T("Создайте пустой закрытый репозиторий. Пароль — App password (Personal settings → App passwords → Create, права Repositories: Write). Адрес — ссылка «Clone» по HTTPS.",
                  "Create an empty private repository. Password: an App password (Personal settings → App passwords → Create, Repositories: Write). The address is the HTTPS clone link."),
            new[] { "giturl", "user", "password" }),
        new("gitssh", Loc.T("Git-сервер по SSH", "Git server over SSH"), Loc.T("свой сервер с ключом SSH", "your server with an SSH key"),
            Loc.T("Адрес вида ssh://git@server/srv/ufs.git или git@server:ufs.git. Пустой репозиторий на сервере создаётся командой: git init --bare ufs.git. Ключ — ваш закрытый ключ SSH (обычно C:\\Users\\вы\\.ssh\\id_ed25519).",
                  "Address like ssh://git@server/srv/ufs.git or git@server:ufs.git. Create an empty repository on the server with: git init --bare ufs.git. The key is your private SSH key (usually ~/.ssh/id_ed25519)."),
            new[] { "giturl", "sshuser", "sshkey" }),
        new("svn", "Subversion (SVN)", Loc.T("свой сервер SVN", "your SVN server"),
            Loc.T("Адрес папки в репозитории, например https://svn.example.com/repos/main/ufs (папка будет создана). Нужны программы Subversion (svn и svnmucc) на этом компьютере.",
                  "Address of a folder in the repository, e.g. https://svn.example.com/repos/main/ufs (it will be created). Subversion tools (svn and svnmucc) must be installed on this computer."),
            new[] { "url", "user", "password" }),
        new("webdav", Loc.T("Другой WebDAV", "Other WebDAV"), Loc.T("любой сервер с WebDAV", "any WebDAV server"),
            Loc.T("Полный адрес папки на сервере WebDAV, логин и пароль.", "Full address of a folder on the WebDAV server, login and password."),
            new[] { "url", "user", "password" }),
        new("local", Loc.T("Папка, флешка или сетевой диск", "Folder, USB stick or network drive"), Loc.T("например \\\\NAS\\share\\UFS или E:\\UFS", "e.g. \\\\NAS\\share\\UFS or E:\\UFS"),
            Loc.T("Подходит для домашнего NAS, общей сетевой папки или флешки, которую вы переносите между компьютерами. Подойдёт и папка, которую синхронизирует другая программа.",
                  "Good for a home NAS, a shared network folder or a USB stick you carry between computers, or a folder synchronized by another program."),
            new[] { "path" }),
    };

    private readonly ContentControl _body = new();
    private readonly TextBlock _error = new() { Foreground = Brushes.IndianRed, TextWrapping = TextWrapping.Wrap };
    private readonly ProgressBar _progress = new() { IsIndeterminate = true, IsVisible = false, Margin = new Thickness(0, 6) };
    private readonly Button _back = new() { Content = Loc.T("Назад", "Back") };
    private readonly Button _next = new() { Content = Loc.T("Далее", "Next"), Classes = { "accent" }, IsDefault = true };
    private Func<Task>? _onNext;
    private Action? _onBack;

    private bool _create = true;
    private StorageKind? _kind;
    private readonly Dictionary<string, TextBox> _fields = new();
    private JsonObject? _storage;
    private string? _vault;
    private bool _finished;
    /// Set when only the access data of an already connected vault is replaced.
    private readonly string? _updateVault;

    private UfsHost Host => UfsHost.Instance;

    public WizardWindow()
    {
        Title = Loc.T("Подключение хранилища", "Connect a storage");
        Width = 680;
        Height = 620;
        MinWidth = 560;
        MinHeight = 480;
        Icon = new WindowIcon(Avalonia.Platform.AssetLoader.Open(new Uri("avares://UfsDesktop/Assets/ufs.png")));
        WindowStartupLocation = WindowStartupLocation.CenterOwner;
        var buttons = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, HorizontalAlignment = HorizontalAlignment.Right };
        buttons.Children.Add(_back);
        buttons.Children.Add(_next);
        var bottom = new StackPanel { Spacing = 4, Children = { _error, _progress, buttons } };
        DockPanel.SetDock(bottom, Dock.Bottom);
        Content = new DockPanel { Margin = new Thickness(22), Children = { bottom, new ScrollViewer { Content = _body } } };
        AutomationProperties.SetAutomationId(_next, "Next");
        AutomationProperties.SetAutomationId(_back, "Back");
        _next.Click += async (_, _) => await Next();
        _back.Click += (_, _) => _onBack?.Invoke();
        StepMode();
    }

    /// Replaces the access data of a connected vault: a new token or app password, a moved server.
    public WizardWindow(string vault, string vaultName) : this()
    {
        _updateVault = vault;
        _create = false;
        Title = Loc.T($"Доступ к хранилищу «{vaultName}»", $"Access to \"{vaultName}\"");
        StepKind();
    }

    private async Task Next()
    {
        if (_onNext == null) return;
        _error.Text = "";
        _next.IsEnabled = _back.IsEnabled = false;
        _progress.IsVisible = true;
        try
        {
            await _onNext();
        }
        catch (UfsException ex)
        {
            _error.Text = Errors.Explain(ex);
        }
        catch (Exception ex)
        {
            _error.Text = ex.Message;
        }
        finally
        {
            _next.IsEnabled = _back.IsEnabled = true;
            _progress.IsVisible = false;
        }
    }

    private void Show(string title, string? intro, Control content, Func<Task> next, Action? back, string? nextText = null)
    {
        var p = new StackPanel { Spacing = 10 };
        p.Children.Add(new TextBlock { Text = title, FontSize = 20, FontWeight = FontWeight.SemiBold, TextWrapping = TextWrapping.Wrap });
        if (intro != null) p.Children.Add(Dialogs.Text(intro, true));
        p.Children.Add(content);
        _body.Content = p;
        _onNext = next;
        _onBack = back;
        _back.IsVisible = back != null;
        _next.Content = nextText ?? Loc.T("Далее", "Next");
        _error.Text = "";
    }

    private static RadioButton Choice(string group, string title, string subtitle, bool isChecked, string? id = null)
    {
        var r = MakeChoice(group, title, subtitle, isChecked);
        AutomationProperties.SetName(r, title);
        if (id != null) AutomationProperties.SetAutomationId(r, id);
        return r;
    }

    private static RadioButton MakeChoice(string group, string title, string subtitle, bool isChecked) => new()
    {
        GroupName = group,
        IsChecked = isChecked,
        Margin = new Thickness(0, 4),
        Content = new StackPanel
        {
            Children =
            {
                new TextBlock { Text = title, FontWeight = FontWeight.SemiBold },
                new TextBlock { Text = subtitle, Opacity = 0.7, TextWrapping = TextWrapping.Wrap },
            },
        },
    };

    // ---- 1. Create or connect ------------------------------------------------------------------

    private void StepMode()
    {
        var create = Choice("mode", Loc.T("Создать новое хранилище", "Create a new storage"),
            Loc.T("Это первый компьютер: UFS создаст пустое зашифрованное хранилище в выбранном облаке.", "This is the first computer: UFS creates an empty encrypted storage in the chosen cloud."), _create, "mode-create");
        var connect = Choice("mode", Loc.T("Подключить существующее хранилище", "Connect an existing storage"),
            Loc.T("Хранилище уже создано на другом компьютере. Понадобится его пароль или 24 слова ключа восстановления.", "The storage was created on another computer. You need its password or the 24-word recovery phrase."), !_create, "mode-connect");
        Show(Loc.T("Что сделать?", "What do you want to do?"),
            Loc.T("UFS синхронизирует папки между вашими компьютерами через облако или сервер, который выберете вы. Всё шифруется на компьютере.",
                  "UFS synchronizes folders between your computers through a cloud or server you choose. Everything is encrypted on the computer."),
            new StackPanel { Children = { create, connect } },
            () => { _create = create.IsChecked == true; StepKind(); return Task.CompletedTask; }, null);
    }

    // ---- 2. Kind of storage --------------------------------------------------------------------

    private void StepKind()
    {
        var list = new StackPanel();
        var radios = new List<(RadioButton, StorageKind)>();
        foreach (var k in Kinds)
        {
            var r = Choice("kind", k.Title, k.Subtitle, _kind?.Id == k.Id, "kind-" + k.Id);
            radios.Add((r, k));
            list.Children.Add(r);
        }
        if (_kind == null) radios[0].Item1.IsChecked = true;
        list.Children.Add(Dialogs.Text(Loc.T("Google Drive со входом через браузер появится в следующей версии.",
            "Google Drive with browser sign-in comes in the next version."), true));
        Show(Loc.T("Где хранить?", "Where to store?"),
            Loc.T("Выберите облако или сервер. Данные будут лежать там в зашифрованном виде: прочитать их без вашего пароля нельзя.",
                  "Choose a cloud or server. Data is stored there encrypted and cannot be read without your password."),
            list,
            () => { _kind = radios.First(x => x.Item1.IsChecked == true).Item2; StepConnection(); return Task.CompletedTask; },
            _updateVault == null ? StepMode : null);
    }

    // ---- 3. Connection data --------------------------------------------------------------------

    private TextBox Field(string key, string label, string watermark, bool secret, StackPanel into, string initial = "")
    {
        if (!_fields.TryGetValue(key, out var box))
        {
            box = new TextBox { Watermark = watermark, Text = initial };
            AutomationProperties.SetAutomationId(box, key);
            AutomationProperties.SetName(box, label);
            _fields[key] = box;
        }
        if (secret) box.PasswordChar = '●';
        into.Children.Add(new TextBlock { Text = label, Margin = new Thickness(0, 6, 0, 0) });
        into.Children.Add(box);
        return box;
    }

    private string F(string key) => _fields.TryGetValue(key, out var b) ? (b.Text ?? "").Trim() : "";

    private bool _yandexBrowser = true;

    private void StepConnection()
    {
        var k = _kind!;
        var outer = new StackPanel { Spacing = 6 };
        RadioButton? viaBrowser = null;
        if (k.Id == "yandex")
        {
            viaBrowser = Choice("ya", Loc.T("Войти через браузер (рекомендуется)", "Sign in through the browser (recommended)"),
                Loc.T("Откроется страница Яндекса, вы подтвердите вход. UFS получит доступ только к своей папке «Приложения/UFS» на Диске. Быстро: файлы отправляются в много потоков.",
                      "A Yandex page opens and you confirm the sign-in. UFS gets access only to its own folder \"Apps/UFS\" on the Disk. Fast: files are sent over many connections."),
                _yandexBrowser, "ya-browser");
            var viaPassword = Choice("ya", Loc.T("Пароль приложения (WebDAV)", "App password (WebDAV)"),
                Loc.T("Если вход через браузер недоступен. Работает медленнее.", "If the browser sign-in is not possible. Slower."), !_yandexBrowser, "ya-webdav");
            outer.Children.Add(viaBrowser);
            outer.Children.Add(viaPassword);
        }
        var p = new StackPanel();
        outer.Children.Add(p);
        if (viaBrowser != null)
        {
            p.IsVisible = viaBrowser.IsChecked != true;
            viaBrowser.IsCheckedChanged += (_, _) => p.IsVisible = viaBrowser.IsChecked != true;
        }
        p.Children.Add(new Border
        {
            Background = new SolidColorBrush(Color.FromArgb(25, 37, 99, 235)),
            CornerRadius = new CornerRadius(8),
            Padding = new Thickness(12),
            Child = new SelectableTextBlock { Text = k.Help, TextWrapping = TextWrapping.Wrap },
        });
        foreach (var f in k.Fields)
        {
            switch (f)
            {
                case "server": Field(f, Loc.T("Адрес сервера", "Server address"), "https://cloud.example.com", false, p); break;
                case "url": Field(f, Loc.T("Адрес", "Address"), "https://…", false, p); break;
                case "giturl": Field(f, Loc.T("Адрес репозитория", "Repository address"), k.Id == "gitssh" ? "ssh://git@server/srv/ufs.git" : "https://gitlab.com/ivan/ufs-vault.git", false, p); break;
                case "user": Field(f, k.Id == "mailru" ? Loc.T("Адрес почты", "E-mail") : Loc.T("Логин", "Login"), "", false, p); break;
                case "password": Field(f, k.Id is "nextcloud" or "yandex" or "mailru" or "bitbucket" ? Loc.T("Пароль приложения", "App password") : Loc.T("Пароль или токен", "Password or token"), "", true, p); break;
                case "token": Field(f, Loc.T("Токен доступа", "Access token"), "", true, p); break;
                case "owner": Field(f, Loc.T("Ваш логин GitHub", "Your GitHub login"), "ivan", false, p); break;
                case "repo": Field(f, Loc.T("Имя репозитория (будет создан закрытым)", "Repository name (created as private)"), "", false, p, "ufs-vault"); break;
                case "folder": Field(f, Loc.T("Папка в облаке для UFS", "Folder in the cloud for UFS"), "", false, p, "UFS"); break;
                case "sshuser": Field(f, Loc.T("Пользователь SSH", "SSH user"), "", false, p, "git"); break;
                case "sshkey":
                {
                    var home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
                    var def = new[] { "id_ed25519", "id_rsa" }.Select(n => Path.Combine(home, ".ssh", n)).FirstOrDefault(File.Exists) ?? "";
                    Field(f, Loc.T("Файл закрытого ключа SSH", "SSH private key file"), "", false, p, def);
                    break;
                }
                case "path":
                {
                    var box = Field(f, Loc.T("Папка", "Folder"), @"\\NAS\share\UFS", false, p);
                    var browse = new Button { Content = Loc.T("Выбрать…", "Browse…"), Margin = new Thickness(0, 6, 0, 0) };
                    browse.Click += async (_, _) =>
                    {
                        var r = await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions { Title = Loc.T("Папка хранилища", "Storage folder") });
                        if (r.FirstOrDefault()?.TryGetLocalPath() is { } path) box.Text = path;
                    };
                    p.Children.Add(browse);
                    break;
                }
            }
        }
        Show(k.Title, Loc.T("Введите данные для подключения. Пароль от облака сохраняется только на этом компьютере в зашифрованном виде.",
                "Enter the connection details. The cloud password is kept only on this computer, encrypted."),
            outer, () =>
            {
                _yandexBrowser = viaBrowser?.IsChecked == true;
                if (_yandexBrowser) return StepYandexSignIn();
                return TestConnection();
            }, StepKind, Loc.T("Проверить и продолжить", "Check and continue"));
    }

    // ---- 3a. Yandex: signing in through the browser ----------------------------------------------

    private CancellationTokenSource? _signIn;

    private async Task StepYandexSignIn()
    {
        _signIn?.Cancel();
        var cts = _signIn = new CancellationTokenSource();
        var c = (await Host.Client.CallAsync("oauth.start", new JsonObject { ["provider"] = "yandex" }))!;
        var code = (string)c["user_code"]!;
        var url = (string)c["verification_url"]!;
        var interval = Math.Max(2, (int?)c["interval"] ?? 5);
        var expires = DateTime.UtcNow.AddSeconds((int?)c["expires_in"] ?? 300);
        var status = Dialogs.Text(Loc.T("Ждём подтверждения на странице Яндекса…", "Waiting for the confirmation on the Yandex page…"), true);
        var open = new Button { Content = Loc.T("Открыть страницу Яндекса", "Open the Yandex page"), Classes = { "accent" } };
        AutomationProperties.SetAutomationId(open, "ya-open");
        void OpenPage()
        {
            try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo(url) { UseShellExecute = true }); }
            catch { /* the address is shown below */ }
        }
        open.Click += (_, _) => OpenPage();
        var codeBox = new SelectableTextBlock { Text = code, FontSize = 34, FontWeight = FontWeight.Bold, LetterSpacing = 4, Margin = new Thickness(0, 4) };
        AutomationProperties.SetAutomationId(codeBox, "ya-code");
        var p = new StackPanel
        {
            Spacing = 8,
            Children =
            {
                Dialogs.Text(Loc.T($"1. Откройте страницу {url} (кнопка ниже откроет её в браузере).\n2. Если нужно, войдите в свой аккаунт Яндекса.\n3. Введите код и нажмите «Принять».",
                                   $"1. Open {url} (the button below opens it in the browser).\n2. Sign in to your Yandex account if asked.\n3. Enter the code and press \"Allow\"."), true),
                codeBox,
                open,
                status,
            },
        };
        Show(Loc.T("Вход в Яндекс.Диск", "Signing in to Yandex Disk"), null, p,
            () => PollYandex(cts.Token, c, status, once: true),
            () => { cts.Cancel(); StepConnection(); }, Loc.T("Я подтвердил", "I have confirmed"));
        OpenPage();
        // keep asking in the background (the wizard buttons stay usable) until confirmed,
        // cancelled or expired
        _ = WaitForYandex(cts, c, status, interval, expires);
    }

    private async Task WaitForYandex(CancellationTokenSource cts, JsonNode start, TextBlock status, int interval, DateTime expires)
    {
        try
        {
            while (!cts.IsCancellationRequested && DateTime.UtcNow < expires)
            {
                await Task.Delay(TimeSpan.FromSeconds(interval), cts.Token);
                if (await PollYandex(cts.Token, start, status, once: false)) return;
            }
            if (!cts.IsCancellationRequested)
                status.Text = Loc.T("Время на ввод кода вышло. Нажмите «Назад» и начните вход заново.", "The code has expired. Press Back and sign in again.");
        }
        catch (TaskCanceledException)
        {
        }
        catch (Exception ex)
        {
            status.Text = ex.Message;
        }
    }

    private bool _polling;

    /// Asks UFS whether the sign-in is confirmed; when it is, continues with the storage check.
    private async Task<bool> PollYandex(CancellationToken ct, JsonNode start, TextBlock status, bool once)
    {
        if (_polling || ct.IsCancellationRequested) return false;
        _polling = true;
        try
        {
            var r = (await Host.Client.CallAsync("oauth.poll", new JsonObject { ["provider"] = "yandex", ["device_code"] = (string)start["device_code"]! }))!;
            if ((string?)r["status"] != "done")
            {
                if (once) status.Text = Loc.T("Яндекс ещё не получил подтверждение. Введите код на странице и нажмите «Принять».", "Yandex has not received the confirmation yet. Enter the code on the page and press \"Allow\".");
                return false;
            }
            _signIn?.Cancel();
            _storage = r["storage"]!.AsObject();
            status.Text = Loc.T("Вход выполнен. Проверяю доступ…", "Signed in. Checking access…");
            await CheckStorage();
            return true;
        }
        catch (Exception ex) when (!once)
        {
            status.Text = ex is UfsException u ? Errors.Explain(u) : ex.Message;
            return false;
        }
        finally
        {
            _polling = false;
        }
    }

    private JsonObject BuildStorage()
    {
        string Need(string key, string what)
        {
            var v = F(key);
            if (v.Length == 0) throw new Exception(Loc.T($"Заполните поле «{what}».", $"Fill in \"{what}\"."));
            return v;
        }
        var folder = F("folder").Trim('/', ' ');
        if (folder.Length == 0) folder = "UFS";
        switch (_kind!.Id)
        {
            case "nextcloud":
            {
                var server = Need("server", Loc.T("Адрес сервера", "Server address")).TrimEnd('/');
                if (!server.StartsWith("http")) server = "https://" + server;
                var user = Need("user", Loc.T("Логин", "Login"));
                var url = server.Contains("/remote.php/") ? server : $"{server}/remote.php/dav/files/{Uri.EscapeDataString(user)}/{folder}";
                return Storage.WebDav(url, user, Need("password", Loc.T("Пароль", "Password")), "nextcloud");
            }
            case "yandex":
                return Storage.WebDav($"https://webdav.yandex.ru/{folder}", Need("user", Loc.T("Логин", "Login")), Need("password", Loc.T("Пароль", "Password")), "yandex");
            case "mailru":
                return Storage.WebDav($"https://webdav.cloud.mail.ru/{folder}", Need("user", Loc.T("Адрес почты", "E-mail")), Need("password", Loc.T("Пароль", "Password")), "mail_ru");
            case "github":
                return Storage.GitHub(Need("owner", Loc.T("Логин", "Login")), Need("repo", Loc.T("Репозиторий", "Repository")), Need("token", Loc.T("Токен", "Token")));
            case "gitlab":
                return Storage.Git(Need("giturl", Loc.T("Адрес", "Address")), "oauth2", Need("token", Loc.T("Токен", "Token")), "gitlab");
            case "gitea":
                return Storage.Git(Need("giturl", Loc.T("Адрес", "Address")), Need("user", Loc.T("Логин", "Login")), Need("password", Loc.T("Пароль", "Password")), "gitea");
            case "bitbucket":
                return Storage.Git(Need("giturl", Loc.T("Адрес", "Address")), Need("user", Loc.T("Логин", "Login")), Need("password", Loc.T("Пароль", "Password")), "bitbucket");
            case "gitssh":
                return Storage.GitSsh(Need("giturl", Loc.T("Адрес", "Address")), F("sshuser") is { Length: > 0 } u ? u : "git", Need("sshkey", Loc.T("Ключ", "Key")));
            case "svn":
                return Storage.Svn(Need("url", Loc.T("Адрес", "Address")), F("user") is { Length: > 0 } su ? su : null, F("password") is { Length: > 0 } sp ? sp : null);
            case "webdav":
                return Storage.WebDav(Need("url", Loc.T("Адрес", "Address")), F("user"), F("password"));
            default:
                return Storage.Local(Need("path", Loc.T("Папка", "Folder")));
        }
    }

    private async Task TestConnection()
    {
        _storage = BuildStorage();
        await CheckStorage();
    }

    /// Checks `_storage` and goes on: replace access data, create, or connect.
    private async Task CheckStorage()
    {
        if (_storage == null) return;
        var r = (await Host.Client.CallAsync("storage.test", new JsonObject { ["storage"] = _storage.DeepClone() }))!;
        var has = (bool?)r["has_vault"] ?? false;
        if (_updateVault != null)
        {
            if (!has)
            {
                _error.Text = Errors.Explain("no_vault", Loc.T("хранилище UFS не найдено по этому адресу", "no UFS storage at this address"));
                return;
            }
            await Host.Client.CallAsync("vault.set_storage", new JsonObject { ["vault"] = _updateVault, ["storage"] = _storage.DeepClone() });
            _finished = true;
            await Host.Refresh();
            await Dialogs.Info(this, Loc.T("Готово", "Done"),
                Loc.T("Новые данные доступа сохранены, синхронизация продолжается.", "The new access data is saved; synchronization continues."));
            Close();
            return;
        }
        if (_create && has)
        {
            if (await Dialogs.Confirm(this, Loc.T("Хранилище уже есть", "A storage already exists"),
                    Loc.T("В этом месте уже есть хранилище UFS (видимо, созданное на другом компьютере). Подключиться к нему?", "This place already contains a UFS storage (probably created on another computer). Connect to it?"),
                    Loc.T("Подключиться", "Connect")))
            {
                _create = false;
                StepSecret();
            }
            return;
        }
        if (!_create && !has)
        {
            _error.Text = Errors.Explain("no_vault", Loc.T("хранилище UFS не найдено по этому адресу", "no UFS storage at this address"));
            return;
        }
        StepSecret();
    }

    // ---- 4. Password ---------------------------------------------------------------------------

    private void StepSecret()
    {
        var p = new StackPanel();
        if (_create)
        {
            var name = Field("vaultname", Loc.T("Название (видно только вам)", "Name (only you see it)"), "", false, p, Loc.T("Мои файлы", "My files"));
            var a = Field("pw1", Loc.T("Пароль шифрования", "Encryption password"), "", true, p);
            var b = Field("pw2", Loc.T("Пароль ещё раз", "Password again"), "", true, p);
            p.Children.Add(Dialogs.Text(PasswordRules.Hint, true));
            Show(Loc.T("Пароль хранилища", "Storage password"), null, p, async () =>
            {
                if (PasswordRules.Check(a.Text, b.Text) is { } problem) { _error.Text = problem; return; }
                var r = (await Host.Client.CallAsync("vault.create", new JsonObject
                {
                    ["storage"] = _storage!.DeepClone(), ["name"] = string.IsNullOrWhiteSpace(name.Text) ? "UFS" : name.Text.Trim(), ["password"] = a.Text,
                }))!;
                _vault = (string)r["vault"]!;
                StepPhrase((string)r["recovery_phrase"]!);
            }, StepConnection, Loc.T("Создать хранилище", "Create the storage"));
        }
        else
        {
            var usePhrase = new CheckBox { Content = Loc.T("Я не помню пароль — введу 24 слова ключа восстановления", "I don't remember the password — I'll enter the 24-word phrase") };
            var pw = Field("pwopen", Loc.T("Пароль хранилища", "Storage password"), "", true, p);
            var phrase = new TextBox { AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, Height = 90, IsVisible = false, Watermark = Loc.T("слово1 слово2 … слово24", "word1 word2 … word24") };
            usePhrase.IsCheckedChanged += (_, _) => { phrase.IsVisible = usePhrase.IsChecked == true; pw.IsEnabled = !phrase.IsVisible; };
            p.Children.Add(usePhrase);
            p.Children.Add(phrase);
            Show(Loc.T("Пароль хранилища", "Storage password"),
                Loc.T("Тот же пароль, что вы задали на первом компьютере.", "The same password you set on the first computer."), p, async () =>
                {
                    var args = new JsonObject { ["storage"] = _storage!.DeepClone() };
                    if (usePhrase.IsChecked == true) args["recovery_phrase"] = phrase.Text?.Trim();
                    else args["password"] = pw.Text;
                    var r = (await Host.Client.CallAsync("vault.open", args))!;
                    _vault = (string)r["vault"]!;
                    await StepFoldersConnect();
                }, StepConnection, Loc.T("Подключить", "Connect"));
        }
    }

    // ---- 5. Recovery phrase --------------------------------------------------------------------

    private void StepPhrase(string phrase)
    {
        _body.Content = RecoveryPhrasePanel.Build(phrase, () => _ = StepFoldersCreate(), null);
        _onNext = null;
        _next.IsVisible = false;
        _back.IsVisible = false;
    }

    // ---- 6. Folders ----------------------------------------------------------------------------

    /// <summary>"User files": one checkbox for all standard folders (desktop, documents, downloads…).</summary>
    private static CheckBox UserFilesCheckBox(List<(CheckBox box, string? known, string? path)> checks)
    {
        var all = new CheckBox
        {
            Content = new StackPanel
            {
                Children =
                {
                    new TextBlock { Text = Loc.T("Файлы пользователя", "User files"), FontWeight = FontWeight.SemiBold },
                    new TextBlock { Text = Loc.T("все стандартные папки сразу: рабочий стол, документы, загрузки, изображения, музыка, видео",
                        "all standard folders at once: desktop, documents, downloads, pictures, music, videos"), Opacity = 0.7, TextWrapping = TextWrapping.Wrap },
                },
            },
            Margin = new Thickness(0, 0, 0, 4),
        };
        AutomationProperties.SetAutomationId(all, "user-files");
        AutomationProperties.SetName(all, Loc.T("Файлы пользователя", "User files"));
        all.Click += (_, _) =>
        {
            // Partly or nothing selected → select all; everything selected → clear.
            var std = checks.Where(x => x.known != null).ToList();
            var on = !std.All(x => x.box.IsChecked == true);
            foreach (var c in std) c.box.IsChecked = on;
            all.IsChecked = on;
        };
        return all;
    }

    private static void SyncUserFiles(CheckBox all, List<(CheckBox box, string? known, string? path)> checks)
    {
        var std = checks.Where(x => x.known != null).ToList();
        var n = std.Count(x => x.box.IsChecked == true);
        all.IsChecked = n == 0 ? false : n == std.Count ? true : null;
    }

    private async Task StepFoldersCreate()
    {
        _next.IsVisible = true;
        var known = (await Host.Client.CallAsync("known_folders.list"))!.AsArray();
        var p = new StackPanel();
        var checks = new List<(CheckBox, string?, string?)>(); // (box, known, path)
        var all = UserFilesCheckBox(checks);
        p.Children.Add(all);
        foreach (var k in known)
        {
            if ((string?)k!["path"] is not { } path) continue;
            var id = (string)k["known"]!;
            var c = new CheckBox
            {
                IsChecked = id is "desktop" or "documents",
                Content = new StackPanel { Children = { new TextBlock { Text = (string?)k["name"], FontWeight = FontWeight.SemiBold }, new TextBlock { Text = path, Opacity = 0.7 } } },
            };
            AutomationProperties.SetAutomationId(c, "known-" + id);
            AutomationProperties.SetName(c, (string?)k["name"] ?? id);
            c.Margin = new Thickness(24, 0, 0, 0);
            c.IsCheckedChanged += (_, _) => SyncUserFiles(all, checks);
            checks.Add((c, id, null));
            p.Children.Add(c);
        }
        SyncUserFiles(all, checks);
        var other = new Button { Content = Loc.T("+ Другая папка…", "+ Another folder…"), Margin = new Thickness(0, 8, 0, 0) };
        other.Click += async (_, _) =>
        {
            var r = await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions { Title = Loc.T("Папка для синхронизации", "Folder to synchronize") });
            if (r.FirstOrDefault()?.TryGetLocalPath() is not { } path) return;
            var c = new CheckBox { IsChecked = true, Content = new TextBlock { Text = path } };
            checks.Add((c, null, path));
            p.Children.Insert(p.Children.Count - 1, c);
        };
        p.Children.Add(other);
        Show(Loc.T("Какие папки синхронизировать?", "Which folders to synchronize?"),
            Loc.T("На другом компьютере эти папки подключатся к его собственным «Рабочему столу», «Документам» и т. д. Добавить или убрать папки можно и позже.",
                  "On another computer these folders connect to its own Desktop, Documents, etc. You can add or remove folders later."),
            p, async () =>
            {
                foreach (var (c, k, path) in checks.Where(x => x.Item1.IsChecked == true))
                    await Host.Client.CallAsync("folder.add", new JsonObject { ["vault"] = _vault, ["known"] = k, ["local_path"] = path });
                Finish(false);
            }, null, Loc.T("Готово", "Done"));
    }

    private async Task StepFoldersConnect()
    {
        var folders = (await Host.Client.CallAsync("folder.list", new JsonObject { ["vault"] = _vault }))!.AsArray();
        var known = (await Host.Client.CallAsync("known_folders.list"))!.AsArray()
            .ToDictionary(k => (string)k!["known"]!, k => (string?)k!["path"]);
        var p = new StackPanel { Spacing = 6 };
        var rows = new List<(CheckBox, TextBox, string)>();
        foreach (var f in folders)
        {
            if ((string?)f!["state"] != "unconnected") continue;
            var id = (string)f["id"]!;
            var name = (string?)f["name"] ?? "";
            var k = (string?)f["known"];
            var def = k != null && known.TryGetValue(k, out var kp) && kp != null ? kp
                : Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), "UFS", name);
            var c = new CheckBox { IsChecked = true, Content = new TextBlock { Text = name, FontWeight = FontWeight.SemiBold } };
            var box = new TextBox { Text = def };
            AutomationProperties.SetAutomationId(box, "fpath-" + rows.Count);
            AutomationProperties.SetName(box, name);
            var browse = new Button { Content = "…" };
            browse.Click += async (_, _) =>
            {
                var r = await StorageProvider.OpenFolderPickerAsync(new FolderPickerOpenOptions { Title = name });
                if (r.FirstOrDefault()?.TryGetLocalPath() is { } path) box.Text = path;
            };
            var row = new Grid { ColumnDefinitions = new ColumnDefinitions("*,Auto"), Children = { box } };
            Grid.SetColumn(browse, 1);
            row.Children.Add(browse);
            p.Children.Add(c);
            p.Children.Add(row);
            rows.Add((c, box, id));
        }
        if (rows.Count == 0) p.Children.Add(Dialogs.Text(Loc.T("В хранилище пока нет папок. Их можно добавить позже кнопкой «+ Папка».", "The storage has no folders yet. Add them later with \"+ Folder\".")));
        Show(Loc.T("Куда положить папки на этом компьютере?", "Where to put the folders on this computer?"),
            Loc.T("Если в выбранной папке уже есть файлы (например, свой рабочий стол), UFS ничего не перезапишет: сначала покажет сравнение и спросит, как поступить.",
                  "If the chosen folder already has files (e.g. your own desktop), UFS overwrites nothing: it shows a comparison and asks what to do."),
            p, async () =>
            {
                var ask = false;
                foreach (var (c, box, id) in rows.Where(x => x.Item1.IsChecked == true))
                {
                    var path = box.Text?.Trim();
                    if (string.IsNullOrEmpty(path)) continue;
                    Directory.CreateDirectory(path);
                    var r = await Host.Client.CallAsync("folder.connect", new JsonObject { ["vault"] = _vault, ["folder"] = id, ["local_path"] = path });
                    ask |= (string?)r?["result"] == "needs_answer";
                }
                Finish(ask);
            }, null, Loc.T("Готово", "Done"));
    }

    private void Finish(bool showQuestions)
    {
        _finished = true;
        _ = Host.Refresh();
        _ = Host.SyncAll();
        Close();
        if (showQuestions) App.Current2.ShowQuestions();
    }

    protected override void OnClosing(WindowClosingEventArgs e)
    {
        // After the vault exists, leaving mid-way is fine: folders can be added later.
        if (!_finished && _vault != null) _ = Host.Refresh();
        base.OnClosing(e);
    }
}

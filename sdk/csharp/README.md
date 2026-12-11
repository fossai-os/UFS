# UFS для .NET (C#)

Обёртка над ядром UFS (Unattended File Sync): зашифрованная синхронизация папок через GitHub, GitLab,
WebDAV, Яндекс Диск, Google Drive, SVN, флешку. Ядро работает внутри вашего процесса; SDK — тонкий слой
над командным API (`docs/api.md`). Целевая платформа: .NET 8+.

## Установка

Пакет: `Ufs` (проект `sdk/csharp/Ufs/Ufs.csproj`, сборка `Ufs.Net.dll`, пространство имён `Ufs`).

```xml
<ItemGroup>
  <ProjectReference Include="..\UFS\sdk\csharp\Ufs\Ufs.csproj" />
  <!-- или, после dotnet pack: <PackageReference Include="Ufs" Version="0.1.0" /> -->
</ItemGroup>
```

Нужна нативная библиотека ядра: `ufs.dll` (Windows), `libufs.so` (Linux), `libufs.dylib` (macOS).

- собрать самому: `cd core && cargo build --release -p ufs-ffi` → `core/target/release/`;
- или взять из релизов проекта.

Положите её рядом с исполняемым файлом приложения (например, `<None Include="ufs.dll" CopyToOutputDirectory="PreserveNewest" />`)
или укажите полный путь в переменной окружения `UFS_LIB`.

## Быстрый старт

```csharp
using System.Text.Json.Nodes;
using Ufs;

using var ufs = UfsClient.Open(new UfsConfig { StartSync = true, Lang = "ru" });
ufs.Event += (_, e) => Console.WriteLine($"{e.Name} {e.Vault} {e.Data?.ToJsonString()}");

var storage = Storage.GitHub("me", "ufs-vault", "github_pat_…");
Console.WriteLine(ufs.TestStorage(storage)["location"]);     // проверить доступ заранее

var v = ufs.CreateVault(storage, "Дом", "надёжный пароль");
Console.WriteLine("Запишите фразу восстановления: " + v.RecoveryPhrase);   // 24 слова, показать один раз

ufs.AddKnownFolder(v.Vault, "desktop");                       // desktop, documents, downloads, pictures, music, videos
ufs.AddFolder(v.Vault, @"D:\Проекты", "Проекты",
    new JsonObject { ["ignore"] = new JsonArray("bin/", "obj/") });
ufs.SyncNow(v.Vault);                                         // фоновая синхронизация уже идёт (StartSync = true)
```

## Второй компьютер

```csharp
using var ufs = UfsClient.Open();
var vault = ufs.OpenVault(storage, password: "надёжный пароль");   // или recoveryPhrase: "24 слова …"
foreach (var f in ufs.Folders(vault))
{
    var folderId = (string)f!["id"]!;
    var question = ufs.ConnectFolder(vault, folderId, @"C:\Users\me\" + (string)f["name"]!);
    if (question != null)                                     // локальная папка не пуста → вопрос first_connect
        ufs.Answer(vault, question, "merge");                 // merge | take_remote | take_local | cancel
}
ufs.StartSync();
```

## Вопросы о конфликтах

UFS сам конфликты не решает: каждый спорный случай становится вопросом, обе версии файла хранятся до ответа.

```csharp
foreach (var q in ufs.Questions(vault))
{
    Console.WriteLine($"{q!["title"]}\n{q["explanation"]}");
    foreach (var c in q["choices"]!.AsArray())
        Console.WriteLine($"  [{c!["id"]}] {c["label"]} — {c["description"]}");
}
// file_conflict: keep_local | keep_remote | keep_both; mass_delete, first_connect, bad_name — см. docs/api.md
ufs.Answer(vault, questionId, "keep_both", applyToSimilar: true);
```

Событие `questions.changed` (`Data["open"]`) — сигнал показать пользователю уведомление.

## История версий

Заменённые и удалённые файлы хранятся 30 дней.

```csharp
foreach (var h in ufs.History(vault, folderId, "Отчёт.docx"))
    Console.WriteLine($"{h!["id"]} {h["reason"]} {h["time_ms"]} {h["size"]}");
string path = ufs.Restore(vault, versionId);   // если имя занято — «Отчёт (восстановлено …).docx»
```

## Новые данные доступа

Токен истёк, сменился пароль приложения, сервер переехал:

```csharp
ufs.SetStorage(vault, Storage.GitHub("me", "ufs-vault", "новый_токен"));
```

Данные сохраняются, только если по ним открывается это же хранилище; иначе — `UfsException`, старые остаются.

## Ошибки

Все ошибки ядра — `UfsException` со стабильным кодом `Code` и текстом `Message`:

```csharp
try { ufs.OpenVault(storage, password: pw); }
catch (UfsException e) when (e.Code == "wrong_secret") { /* неверный пароль */ }
```

Коды: `bad_request`, `unknown_command`, `wrong_secret`, `vault_exists`, `no_vault`, `not_found`, `vault_locked`,
`vault_in_use`, `invalid_answer`, `storage_auth`, `storage_quota`, `storage_rate_limit`, `storage_too_large`,
`storage_conflict`, `storage_network`, `storage_error`, `io_error`, `damaged`, `secret_store`, `internal`
(описание — `docs/api.md`). `UfsClient.Open` бросает код `init_failed`, если ядро не запустилось.
`OpenVault`/`UnlockVault` бросают `ArgumentException`, если не задан ровно один из `password` / `recoveryPhrase`.

## Потоки и события

- `UfsClient` потокобезопасен; один экземпляр на процесс и папку данных (`DataDir`).
- Методы-обёртки синхронные и могут ждать сеть. В GUI вызывайте `CallAsync(cmd, args)` (не блокирует поток)
  или оборачивайте в `Task.Run`. Продолжение после `await CallAsync` идёт в пуле потоков.
- `Event` вызывается в фоновом потоке ядра, не в UI-потоке: переходите в UI-поток сами
  (`Dispatcher.UIThread.Post`, `SynchronizationContext.Post`). Исключения обработчика глотаются.
  Отписка — `ufs.Event -= handler`.
- `UfsEvent` — `Name`, `Vault`, `Data`; события: `vault.opened`, `vault.removed`, `folders.changed`,
  `sync.running`, `sync.started`, `sync.finished`, `sync.failed`, `questions.changed`.
- Аргументы со значением `null` в запрос не попадают. Любую команду можно вызвать напрямую: `Call(cmd, args)`.

## Справочник методов

| Метод | Команда |
|---|---|
| `CreateVault(storage, name, password, deviceName?)` → `CreatedVault(Vault, RecoveryPhrase)` | `vault.create` |
| `OpenVault(storage, password? \| recoveryPhrase?, deviceName?)` → id | `vault.open` |
| `UnlockVault(vault, password? \| recoveryPhrase?)` | `vault.unlock` |
| `Vaults()` | `vault.list` |
| `Vault(vault)` | `vault.get` |
| `SetStorage(vault, storage)` | `vault.set_storage` |
| `ForgetVault(vault)` | `vault.forget` |
| `ChangePassword(vault, newPassword)` | `vault.change_password` |
| `RenewRecoveryPhrase(vault)` → фраза | `vault.renew_recovery` |
| `Devices(vault)` | `vault.devices` |
| `Capacity(vault)` | `vault.capacity` |
| `TestStorage(storage)` | `storage.test` |
| `KnownFolders()` | `known_folders.list` |
| `Folders(vault)` | `folder.list` |
| `AddFolder(vault, localPath, name?, settings?)` → id | `folder.add` |
| `AddKnownFolder(vault, known, name?)` → id | `folder.add` |
| `ConnectFolder(vault, folder, localPath?, settings?)` → id вопроса или `null` | `folder.connect` |
| `DisconnectFolder(vault, folder)` | `folder.disconnect` |
| `PauseFolder(vault, folder, paused)` | `folder.pause` |
| `SetFolderSettings(vault, folder, settings)` | `folder.settings` |
| `SyncNow(vault?)` | `sync.now` |
| `StartSync()` / `StopSync()` | `sync.start` / `sync.stop` |
| `SyncStatus()` | `sync.status` |
| `Settings()` / `SetSettings(changes)` | `settings.get` / `settings.set` |
| `Questions(vault?)` | `questions.list` |
| `Answer(vault, question, choice, applyToSimilar = false)` | `questions.answer` |
| `History(vault, folder?, path?)` | `history.list` |
| `Restore(vault, versionId)` → путь | `history.restore` |
| `Call(cmd, args)` / `CallAsync(cmd, args)` | любая |
| `UfsClient.NativeVersion` | версия библиотеки ядра |

Описания хранилищ (`Storage`): `Local(path)`, `WebDav(url, user, password, flavor = "generic")`,
`GitHub(owner, repo, token, createRepo = true)`, `Git(url, user, passwordOrToken, provider = "git")`,
`GitSsh(url, user, privateKeyPath, provider = "git")`, `Svn(url, user?, password?)`,
`Yandex(accessToken, refreshToken?, clientId?)`, `GoogleDrive(...)` / `GDrive(...)`, `Memory(name)` (только тесты).

Тесты: `set UFS_LIB=…\ufs.dll` и `dotnet test Ufs.slnx` в `sdk/csharp`.

---

**English summary.** .NET 8 SDK for UFS. Reference `sdk/csharp/Ufs/Ufs.csproj` (package `Ufs`, assembly `Ufs.Net`),
put `ufs.dll` / `libufs.so` / `libufs.dylib` (`cargo build --release -p ufs-ffi`) next to your app or set `UFS_LIB`.
`UfsClient.Open(config)` starts the core in-process; typed wrappers map 1:1 to the commands in `docs/api.md`
(table above), `Call`/`CallAsync` run any command. Errors are `UfsException` with a stable `Code`. Events arrive on a
background thread via the `Event` event (`-=` to unsubscribe). Null arguments are never sent.

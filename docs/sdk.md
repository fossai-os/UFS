# Встраивание UFS в свою программу

*Руководство для разработчиков. Пользовательская инструкция — [guide.md](guide.md).*

UFS — это библиотека. Ядро на Rust делает всё: шифрует, складывает файлы в пакеты, ведёт журнал,
следит за папками, опрашивает хранилище и превращает спорные ситуации в вопросы. Обёртки (SDK)
дают к нему удобный доступ из девяти языков. Ваша программа решает только, **как показать** UFS
пользователю: окно, служба, командная строка, плагин.

```
 ваша программа ──► SDK (C#, Python, Go, …) ──► C ABI (ufs.h) ──► ядро UFS ──► хранилище
                  ◄── события, вопросы ◄──────────────────────────┘
```

## 1. Выбор SDK

| Язык | Папка | Подходит для |
|---|---|---|
| C# / .NET 8 | [sdk/csharp](../sdk/csharp/README.md) | программы для Windows, Avalonia/WPF/MAUI ([пример](../examples/desktop/README.md)) |
| Python ≥ 3.9 | [sdk/python](../sdk/python/README.md) | скрипты, утилиты, серверы ([пример](../examples/cli-python/README.md)) |
| Go ≥ 1.25 | [sdk/go](../sdk/go/README.md) | службы, без cgo ([пример](../examples/agent-go/README.md)) |
| Java 21 | [sdk/java](../sdk/java/README.md) | JVM-приложения |
| Kotlin | [sdk/kotlin](../sdk/kotlin/README.md) | корутины и Flow поверх Java SDK |
| Node.js / TypeScript | [sdk/node](../sdk/node/README.md) | Electron, серверы на Node |
| Dart / Flutter | [sdk/dart](../sdk/dart/README.md) | мобильные и настольные приложения на Flutter |
| C / C++17 | [sdk/cpp](../sdk/cpp/README.md) | любые языки с FFI, нативные приложения |
| Swift | [sdk/swift](../sdk/swift/README.md) | macOS / iOS (пока не проверен на Mac) |

Во всех SDK одни и те же методы (имена — по правилам языка: `create_vault` в Python, `CreateVault`
в C# и Go, `createVault` в Java, Kotlin, Node, Dart и Swift). Таблица — в [разделе 10](#10-справочник-методов).
Любую команду из [api.md](api.md) можно вызвать и напрямую: `call("команда", аргументы)`.

## 2. Библиотека ядра

Сборка (Rust ≥ 1.89):

```
cd core
cargo build --release -p ufs-ffi
```

| ОС | Файл | Статическая |
|---|---|---|
| Windows | `ufs.dll` (+ `ufs.dll.lib` для линковки) | `ufs.lib` |
| Linux | `libufs.so` | `libufs.a` |
| macOS | `libufs.dylib` | `libufs.a` |

Где SDK ищут библиотеку: переменная `UFS_LIB` (полный путь), затем рядом с программой или в папке
`native/` пакета, затем системные пути. Поставляйте библиотеку **вместе со своей программой** — так
же, как это делает пример для рабочего стола (`UfsNativeDir` в его `.csproj`).

## 3. Жизненный цикл

```python
import ufs
u = ufs.Client(data_dir=None, start_sync=True)   # открыть
...
u.close()                                         # закрыть (или with ufs.Client(...) as u)
```

Параметры открытия (во всех SDK одинаковые):

| Параметр | По умолчанию | Что значит |
|---|---|---|
| `data_dir` | `%LOCALAPPDATA%\UFS`, `~/Library/Application Support/UFS`, `~/.local/share/UFS` | папка данных: список хранилищ, локальная база, кэш |
| `secret_store` | `os` | где хранить ключи и токены: `os` — защищённое хранилище системы (Windows DPAPI, связка ключей macOS; в Linux — файл с правами 600), `file` — обычный файл (для тестов) |
| `device_name` | имя компьютера | как этот компьютер видят другие |
| `lang` | язык системы | язык вопросов и объяснений: `ru` или `en` |
| `start_sync` | `false` | сразу включить фоновую синхронизацию (слежение за папками и опрос хранилища) |

**Одна папка данных — один процесс.** Каждое хранилище блокируется файлом `service.lock`: второй
процесс с той же папкой данных получит ошибку `vault_in_use`. Поэтому программа для рабочего стола
запускается в одном экземпляре, а служба и командная строка договариваются через
[ufs-agent](../examples/agent-go/README.md) (HTTP на 127.0.0.1). Своей программе с отдельной
папкой данных это не мешает.

## 4. Хранилища

Хранилище описывается объектом JSON. В каждом SDK есть помощники:

```python
ufs.storage.local(r"\\NAS\share\UFS")
ufs.storage.webdav("https://cloud.example.com/remote.php/dav/files/ivan/UFS", "ivan", app_password, "nextcloud")
ufs.storage.github("ivan", "ufs-vault", token)                    # создаст закрытый репозиторий
ufs.storage.git("https://gitlab.com/ivan/ufs-vault.git", "ivan", token, provider="gitlab")
ufs.storage.git_ssh("git@server:ufs.git", "git", "~/.ssh/id_ed25519")
ufs.storage.svn("https://svn.example.com/repos/main/ufs", "ivan", password)
```

Перед созданием проверьте доступ: `test_storage(storage)` вернёт `{kind, location, has_vault,
capacity}`. Если `has_vault` = true — там уже есть хранилище UFS, его нужно не создавать, а
подключать. Тексты-подсказки «где взять токен» для каждого сервиса можно взять из
[guide.md](guide.md#4-подключение-хранилища) или из мастера примера для рабочего стола.

**Яндекс.Диск без паролей** — вход через браузер: `call("oauth.start", provider="yandex")` даёт код
и адрес страницы; покажите код, откройте страницу и спрашивайте `call("oauth.poll", provider="yandex",
device_code=…)` раз в `interval` секунд — когда пользователь нажмёт «Принять», придёт готовое
описание хранилища (`storage`). Так сделано в мастере примера для рабочего стола и в `ufs create
--storage yandex`.

Токен истёк или сервер переехал — `set_storage(vault, новое_описание)`. Новые данные сохраняются,
только если по ним открывается то же самое хранилище.

## 5. Первый и второй компьютер

```python
# Первый компьютер
v = u.create_vault(storage, "Дом", password)
show_to_user(v["recovery_phrase"])          # 24 слова: обязательно попросите записать
u.add_known_folder(v["vault"], "desktop")
u.add_folder(v["vault"], r"D:\Проекты")

# Второй компьютер
vault = u.open_vault(storage, password=password)          # или recovery_phrase=…
for f in u.folders(vault):
    q = u.connect_folder(vault, f["id"], local_path)      # для стандартных папок путь можно не давать
    if q:                                                 # локальная папка не пуста — UFS спрашивает
        show_question(u.questions(vault))
```

Пароль нужен только при создании и подключении: ключ хранилища UFS сохраняет сам (`secret_store`).
Если ключ потерян (переустановка системы), хранилище в `vaults()` будет с `open: false` — попросите
пароль и вызовите `unlock_vault`.

## 6. События

События приходят из фонового потока UFS:

| Событие | Когда | Что сделать в интерфейсе |
|---|---|---|
| `sync.started` / `sync.finished` / `sync.failed` | начало и конец синхронизации; в `data.report` — сколько отправлено и получено | обновить состояние, значок |
| `sync.progress` | ход прохода (до ~3 раз в секунду): `phase` (`checking`, `uploading`, `downloading`, `idle`), `bytes_done`/`bytes_total`, `files_done`/`files_total`, `current` | полоса и текст «Отправка: 56,5% — 1,2 ГБ из 2,1 ГБ · 340 из 600 файлов» |
| `questions.changed` | изменилось число открытых вопросов (`data.open`) | показать уведомление и окно вопросов |
| `folders.changed` | добавлена или отключена папка | обновить список |
| `vault.opened` / `vault.removed` | хранилище подключено или отключено | обновить список |
| `sync.running` | фоновая синхронизация включена или выключена | — |

Пока идёт долгая выгрузка, все остальные команды (списки, добавление папок, вопросы, история)
отвечают сразу: они не ждут синхронизацию. Выгрузка большой папки записывается в хранилище частями
(примерно каждые 180 МБ или 2 минуты), поэтому прерванная выгрузка продолжается с того же места.

**Потоки.** Обработчики вызываются из потока UFS. В программах с интерфейсом передавайте работу в
поток интерфейса (`Dispatcher.UIThread.Post` в Avalonia, `runOnUiThread`, `DispatchQueue.main` и
т. п.). Долгие команды (`sync_now`, `create_vault`, `open_vault` — они ходят в сеть) вызывайте
асинхронно: `CallAsync` / `callAsync` / `call_in_background` / `Future` в Dart.

## 7. Вопросы о конфликтах — обязательная часть интерфейса

UFS **никогда не решает спорные случаи сам**. Пока пользователь не ответил, обе версии файла
сохранены, а остальные файлы синхронизируются дальше. Программа на UFS обязана показывать вопросы.

У вопроса есть всё, чтобы показать его без своих текстов:

```json
{
  "id": "…", "vault": "…", "kind": "file_conflict", "state": "open",
  "title": "Конфликт: «Отчёт за ноябрь.txt»",
  "folder_name": "Документы", "path": "Отчёт за ноябрь.txt",
  "explanation": "Файл … изменили и на этом компьютере, и на компьютере ПК-ОФИС …",
  "choices": [
    {"id": "keep_local",  "label": "Оставить версию этого компьютера", "description": "…"},
    {"id": "keep_remote", "label": "Оставить версию с ПК-ОФИС",        "description": "…"},
    {"id": "keep_both",   "label": "Оставить обе",                     "description": "…"}
  ]
}
```

Покажите `title`, `explanation` и кнопки из `choices` (`label` на кнопке, `description` рядом), затем
`answer(vault, id, choice_id, apply_to_similar)`. Виды вопросов и варианты — в [api.md](api.md#вопросы-пользователю).
Тексты приходят на языке `lang`.

![Так вопрос показывает пример для рабочего стола](images/desktop-questions.ru.png)

## 8. История версий

`history(vault, folder?, path?)` — сохранённые старые версии (`id`, `path`, `reason`, `time_ms`,
`size`); `restore(vault, id)` возвращает путь восстановленного файла. Если файл с таким именем уже
есть, рядом появится копия с пометкой «восстановлено» — текущий файл не перезаписывается. Версии
хранятся 30 дней, фоновая синхронизация удаляет более старые сама.

## 9. Ошибки

Ошибка UFS — исключение (или значение ошибки в Go) со стабильным **кодом**: `UfsException.Code`,
`UfsError.code`, `*ufs.Error.Code`. Полный список — в [api.md](api.md#коды-ошибок).

| Код | Что показать пользователю |
|---|---|
| `wrong_secret` | неверный пароль или фраза восстановления |
| `storage_auth` | хранилище не приняло логин, пароль или токен — предложить «Изменить данные доступа» (`set_storage`) |
| `storage_network`, `storage_rate_limit`, `storage_conflict` | временно: фоновая синхронизация повторит сама |
| `storage_quota` | в хранилище кончилось место |
| `vault_locked` | нужен пароль: `unlock_vault` |
| `vault_in_use` | хранилище уже открыто другим процессом с той же папкой данных |
| `no_vault` | по этому адресу нет хранилища UFS |
| `vault_exists` | хранилище там уже есть — подключать, а не создавать |

Готовые русские и английские тексты для всех кодов есть в примере для рабочего стола
(`Errors.Explain` в [Dialogs.cs](../examples/desktop/UfsDesktop/Dialogs.cs)).

## 10. Справочник методов

| Действие | Python | C# / Go | Java, Kotlin, Node, Dart, Swift | Команда |
|---|---|---|---|---|
| создать хранилище | `create_vault` | `CreateVault` | `createVault` | `vault.create` |
| подключить | `open_vault` | `OpenVault` (Go: `OpenVaultWithPhrase` для фразы) | `openVault` | `vault.open` |
| ввести пароль | `unlock_vault` | `UnlockVault` (Go: `UnlockVaultWithPhrase` для фразы) | `unlockVault` | `vault.unlock` |
| список / одно | `vaults`, `get_vault` | `Vaults`, `Vault` (Go: `GetVault`) | `vaults`; одно — `vault` (Java, Kotlin), `getVault` (Node, Dart) | `vault.list`, `vault.get` |
| новые данные доступа | `set_storage` | `SetStorage` | `setStorage` | `vault.set_storage` |
| отключить компьютер | `forget_vault` | `ForgetVault` | `forgetVault` | `vault.forget` |
| сменить пароль | `change_password` | `ChangePassword` | `changePassword` | `vault.change_password` |
| новая фраза | `renew_recovery_phrase` | `RenewRecoveryPhrase` | `renewRecoveryPhrase` | `vault.renew_recovery` |
| компьютеры, место | `devices`, `capacity` | `Devices`, `Capacity` | `devices`, `capacity` | `vault.devices`, `vault.capacity` |
| проверить доступ | `test_storage` | `TestStorage` | `testStorage` | `storage.test` |
| стандартные папки | `known_folders` | `KnownFolders` | `knownFolders` | `known_folders.list` |
| папки | `folders`, `add_folder`, `add_known_folder` | `Folders`, `AddFolder`, `AddKnownFolder` | `folders`, `addFolder`, `addKnownFolder` | `folder.list`, `folder.add` |
| подключить папку | `connect_folder` | `ConnectFolder` | `connectFolder` | `folder.connect` |
| отключить, пауза, настройки | `disconnect_folder`, `pause_folder`, `set_folder_settings` | `DisconnectFolder`, `PauseFolder`, `SetFolderSettings` | `disconnectFolder`, `pauseFolder`, `setFolderSettings` | `folder.disconnect`, `folder.pause`, `folder.settings` |
| синхронизация | `sync_now`, `start_sync`, `stop_sync`, `sync_status` | `SyncNow`, `StartSync`, `StopSync`, `SyncStatus` | `syncNow`, `startSync`, `stopSync`, `syncStatus` | `sync.*` |
| настройки | `settings`, `set_settings` | `Settings`, `SetSettings` | `settings`, `setSettings` | `settings.get`, `settings.set` |
| вопросы | `questions`, `answer` | `Questions`, `Answer` | `questions`, `answer` | `questions.list`, `questions.answer` |
| история | `history`, `restore` | `History`, `Restore` | `history`, `restore` | `history.list`, `history.restore` |
| любая команда | `call` | `Call` / `CallAsync` | `call` / `callAsync` | — |

Точные сигнатуры, типы и примеры — в README каждого SDK. В C/C++ те же команды вызываются через
`ufs::Client::request("команда", "{аргументы JSON}")`.

---

*English summary: UFS is a library; the SDKs are thin wrappers over the C ABI and the JSON protocol
([api.md](api.md)). Open one client per data folder, create or open a storage, add folders, react to
events on a background thread and **always show conflict questions** — UFS never resolves them by
itself. Every SDK has the same methods (table above); see each SDK's README for signatures.*

# UFS для Java

Java-обёртка над ядром UFS (C ABI через JNA, JSON через Gson). Java 21+. Пакет `io.github.anomal3.ufs`,
артефакт `io.github.anomal3:ufs`. Для Kotlin есть надстройка с корутинами: [sdk/kotlin](../kotlin/README.md).

## Установка

```kotlin
// build.gradle.kts
dependencies { implementation("io.github.anomal3:ufs:0.1.0") }
```

Пока артефакт не опубликован, подключите исходники: `includeBuild("путь/к/UFS/sdk/java")` в `settings.gradle.kts`.

Нужна библиотека ядра `ufs.dll` / `libufs.so` / `libufs.dylib`: соберите её
(`cargo build --release -p ufs-ffi`, результат в `target/release/`) или возьмите из релизов проекта.
Где SDK её ищет:

- переменная окружения `UFS_LIB` — полный путь к файлу;
- иначе имя `ufs` по правилам JNA: `jna.library.path`, `java.library.path`, PATH (Windows),
  `LD_LIBRARY_PATH` (Linux), `DYLD_LIBRARY_PATH` (macOS), а также ресурсы `win32-x86-64/ufs.dll` и т. п. в jar.

## Быстрый старт

```java
import com.google.gson.JsonObject;
import io.github.anomal3.ufs.Storage;
import io.github.anomal3.ufs.Ufs;

try (Ufs ufs = Ufs.open(new Ufs.Config().startSync(true))) {
    ufs.onEvent(e -> System.out.println(e.name() + " " + e.vault() + " " + e.data()));

    JsonObject storage = Storage.webdav("https://cloud.example.com/remote.php/dav/files/me/UFS",
            "me", "app-password", "nextcloud");
    JsonObject v = ufs.createVault(storage, "Дом", password);
    String vault = v.get("vault").getAsString();
    System.out.println("Запишите 24 слова: " + v.get("recovery_phrase").getAsString());

    ufs.addKnownFolder(vault, "desktop");   // desktop, documents, downloads, pictures, music, videos
    ufs.startSync();                        // уже запущено через Config.startSync(true); повтор не вредит
}
```

Другие хранилища: `Storage.local(path)`, `github(owner, repo, token[, createRepo])`,
`git(url, user, token[, provider])`, `gitSsh(url, user, privateKeyPath[, provider])`, `svn(url[, user, password])`,
`yandex(accessToken[, refreshToken, clientId])`, `googleDrive(...)` / `gdrive(...)`, `memory(name)` (только для тестов).
Необязательные значения `null` в JSON не попадают.

## Второй компьютер

```java
String vault = ufs.openVault(storage, password);
// или по фразе восстановления: ufs.openVaultWithRecoveryPhrase(storage, phrase);
for (var f : ufs.folders(vault)) {
    JsonObject folder = f.getAsJsonObject();
    String question = ufs.connectFolder(vault, folder.get("id").getAsString(), "D:/Документы");
    if (question != null) {
        // локальная папка не пуста: вопрос first_connect, варианты merge, take_remote, take_local, cancel
        ufs.answer(vault, question, "merge");
    }
}
ufs.syncNow(vault);
```

Если ключ на этом компьютере потерян (`vault_locked`): `ufs.unlockVault(vault, password)` или
`ufs.unlockVault(vault, null, recoveryPhrase)`.

## Вопросы о конфликтах

UFS не решает спорные случаи сам: он задаёт вопрос, а обе версии файла сохраняются до ответа.

```java
for (var it : ufs.questions(vault)) {          // ufs.questions() — по всем хранилищам
    JsonObject q = it.getAsJsonObject();
    System.out.println(q.get("title").getAsString());
    System.out.println(q.get("explanation").getAsString());
    for (var c : q.getAsJsonArray("choices")) {
        JsonObject ch = c.getAsJsonObject();
        System.out.println("  " + ch.get("id").getAsString() + ": " + ch.get("label").getAsString());
    }
    ufs.answer(vault, q.get("id").getAsString(), "keep_both", /* applyToSimilar */ false);
}
```

## История версий

Заменённые и удалённые на этом компьютере файлы сначала попадают в историю (30 дней).

```java
JsonArray versions = ufs.history(vault, folderId, "Отчёт.docx");  // folder и path могут быть null
long id = versions.get(0).getAsJsonObject().get("id").getAsLong();
String restoredPath = ufs.restore(vault, id);   // если имя занято — «Отчёт (восстановлено …).docx»
```

## Новые данные доступа

Сменился токен, пароль приложения или адрес сервера:

```java
ufs.setStorage(vault, Storage.webdav(newUrl, "me", "new-app-password", "nextcloud"));
```

Новые данные сохраняются, только если по ним открывается это же хранилище; иначе `UfsException`,
а старые данные остаются.

## Ошибки

Любая ошибка ядра — непроверяемое `UfsException`; `e.code()` — стабильный код:
`bad_request`, `unknown_command`, `wrong_secret`, `vault_exists`, `no_vault`, `not_found`, `vault_locked`,
`vault_in_use`, `invalid_answer`, `storage_auth`, `storage_quota`, `storage_rate_limit`, `storage_too_large`,
`storage_conflict`, `storage_network`, `storage_error`, `io_error`, `damaged`, `secret_store`, `internal`
(описание — [docs/api.md](../../docs/api.md)). SDK добавляет `init_failed` (ядро не запустилось) и `closed`
(клиент закрыт). Неверные аргументы обёрток (например, и пароль, и фраза сразу) — `IllegalArgumentException`.

## Потоки и события

- `Ufs` потокобезопасен. Обычные методы блокируют вызывающий поток до ответа; в GUI вызывайте их не из
  потока интерфейса или используйте `callAsync(cmd, args)` → `CompletableFuture<JsonElement>`
  (завершается на фоновом потоке UFS).
- Обработчики `onEvent(handler)` вызываются на фоновом потоке UFS; не блокируйте их надолго и переносите
  работу с интерфейсом в его поток. Исключения из обработчика глушатся.
- Отписка: `removeEventHandler(handler)` (передайте тот же объект, что и в `onEvent`).
- Событие — `Ufs.Event(name, vault, data)`; `vault` может быть `null`.

## Справочник методов

| Метод | Команда |
|---|---|
| `call(cmd, args)` / `callAsync(cmd, args)` | любая команда |
| `nativeVersion()` (static) | `ufs_version()` |
| `createVault(storage, name, password[, deviceName])` | `vault.create` → `{vault, recovery_phrase}` |
| `openVault(storage, password)`, `openVault(storage, password, recoveryPhrase, deviceName)`, `openVaultWithRecoveryPhrase(storage, phrase)` | `vault.open` → id |
| `unlockVault(vault, password[, recoveryPhrase])` | `vault.unlock` |
| `vaults()` | `vault.list` |
| `vault(vault)` | `vault.get` |
| `setStorage(vault, storage)` | `vault.set_storage` |
| `forgetVault(vault)` | `vault.forget` |
| `changePassword(vault, newPassword)` | `vault.change_password` |
| `renewRecoveryPhrase(vault)` | `vault.renew_recovery` → фраза |
| `devices(vault)` | `vault.devices` |
| `capacity(vault)` | `vault.capacity` |
| `testStorage(storage)` | `storage.test` |
| `knownFolders()` | `known_folders.list` |
| `folders(vault)` | `folder.list` |
| `addFolder(vault, localPath[, name[, settings]])` | `folder.add` → id папки |
| `addKnownFolder(vault, known[, name])` | `folder.add` → id папки |
| `connectFolder(vault, folder[, localPath])` | `folder.connect` → id вопроса или `null` |
| `disconnectFolder(vault, folder)` | `folder.disconnect` |
| `pauseFolder(vault, folder, paused)` | `folder.pause` |
| `setFolderSettings(vault, folder, settings)` | `folder.settings` |
| `syncNow([vault])` | `sync.now` |
| `startSync()` / `stopSync()` | `sync.start` / `sync.stop` |
| `syncStatus()` | `sync.status` |
| `settings()` / `setSettings(Map или JsonObject)` | `settings.get` / `settings.set` |
| `questions([vault])` | `questions.list` |
| `answer(vault, question, choice[, applyToSimilar])` | `questions.answer` |
| `history(vault[, folder, path])` | `history.list` |
| `restore(vault, versionId)` | `history.restore` → путь |

Тесты: `UFS_LIB=…/ufs.dll gradle test`.

---

**English summary.** Java SDK for UFS (package `io.github.anomal3.ufs`, Java 21, JNA + Gson). Point `UFS_LIB` to the
core library (`cargo build --release -p ufs-ffi` or a release download). `Ufs.open(config)` starts the core in-process;
typed blocking methods cover every command of docs/api.md (table above), `call`/`callAsync` run any command.
Errors are `UfsException` with a stable `code()`. Event handlers (`onEvent` / `removeEventHandler`) and `callAsync`
completions run on UFS background threads. Storage helpers live in `Storage`.

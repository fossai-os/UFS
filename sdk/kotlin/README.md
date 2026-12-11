# UFS для Kotlin

Надстройка над [Java SDK](../java/README.md) для Kotlin/JVM и Android: suspend-функции и `Flow` событий.
Пакет `io.github.anomal3.ufs.kt`, артефакт `io.github.anomal3:ufs-kotlin` (тянет `io.github.anomal3:ufs` и
`kotlinx-coroutines-core`).

## Установка

```kotlin
// build.gradle.kts
dependencies { implementation("io.github.anomal3:ufs-kotlin:0.1.0") }
```

Пока артефакты не опубликованы: в `settings.gradle.kts` добавьте `includeBuild("путь/к/UFS/sdk/java")` и
подключите исходники `sdk/kotlin`.

Нужна библиотека ядра `ufs.dll` / `libufs.so` / `libufs.dylib`: `cargo build --release -p ufs-ffi`
(результат в `target/release/`) или из релизов проекта. Укажите путь в `UFS_LIB` либо положите библиотеку
туда, где её найдёт JNA (`jna.library.path`, PATH / `LD_LIBRARY_PATH`; на Android — `jniLibs/<abi>/libufs.so`).

## Быстрый старт

```kotlin
import io.github.anomal3.ufs.kt.UfsClient
import io.github.anomal3.ufs.kt.UfsStorage
import kotlinx.coroutines.launch

UfsClient.open { startSync(true) }.use { ufs ->
    val job = scope.launch { ufs.events.collect { println("${it.name()} ${it.vault()} ${it.data()}") } }

    val storage = UfsStorage.webdav("https://cloud.example.com/remote.php/dav/files/me/UFS",
        "me", "app-password", "nextcloud")
    val v = ufs.createVault(storage, "Дом", password)
    val vault = v["vault"].asString
    println("Запишите 24 слова: ${v["recovery_phrase"].asString}")

    ufs.addKnownFolder(vault, "desktop")   // desktop, documents, downloads, pictures, music, videos
    ufs.startSync()
    // …
    job.cancel()
}
```

`UfsStorage` — это Java-класс `Storage`: `local`, `webdav`, `github`, `git`, `gitSsh`, `svn`, `yandex`,
`googleDrive` / `gdrive`, `memory` (только для тестов). Необязательные значения `null` в JSON не попадают.

## Второй компьютер

```kotlin
val vault = ufs.openVault(storage, password = password)
// или: ufs.openVault(storage, recoveryPhrase = phrase)
for (f in ufs.folders(vault)) {
    val folderId = f.asJsonObject["id"].asString
    val question = ufs.connectFolder(vault, folderId, "D:/Документы")
    if (question != null) {
        // локальная папка не пуста: first_connect, варианты merge, take_remote, take_local, cancel
        ufs.answer(vault, question, "merge")
    }
}
ufs.syncNow(vault)
```

Если ключ на этом компьютере потерян (`vault_locked`): `ufs.unlockVault(vault, password = …)` или
`ufs.unlockVault(vault, recoveryPhrase = …)`.

## Вопросы о конфликтах

```kotlin
for (it in ufs.questions(vault)) {            // questions() — по всем хранилищам
    val q = it.asJsonObject
    println(q["title"].asString)
    println(q["explanation"].asString)
    for (c in q["choices"].asJsonArray) println("  ${c.asJsonObject["id"].asString}: ${c.asJsonObject["label"].asString}")
    ufs.answer(vault, q["id"].asString, "keep_both", applyToSimilar = false)
}
```

## История версий

```kotlin
val versions = ufs.history(vault, folder = folderId, path = "Отчёт.docx")
val restored: String = ufs.restore(vault, versions[0].asJsonObject["id"].asLong)
```

Если имя занято, файл восстанавливается как «Отчёт (восстановлено …).docx».

## Новые данные доступа

```kotlin
ufs.setStorage(vault, UfsStorage.webdav(newUrl, "me", "new-app-password", "nextcloud"))
```

Сохраняются, только если по ним открывается это же хранилище; иначе `UfsException`, старые данные остаются.

## Ошибки

`io.github.anomal3.ufs.UfsException` с кодом `e.code()`: `bad_request`, `unknown_command`, `wrong_secret`,
`vault_exists`, `no_vault`, `not_found`, `vault_locked`, `vault_in_use`, `invalid_answer`, `storage_auth`,
`storage_quota`, `storage_rate_limit`, `storage_too_large`, `storage_conflict`, `storage_network`, `storage_error`,
`io_error`, `damaged`, `secret_store`, `internal` (см. [docs/api.md](../../docs/api.md)); плюс `init_failed` и `closed`
от SDK. Неверные аргументы (и пароль, и фраза сразу или ни одного) — `IllegalArgumentException`.

## Потоки и события

- Все методы `UfsClient` — suspend: команда выполняется на потоке UFS (`callAsync`), вызывающий поток не блокируется,
  поэтому их можно звать хоть из `Dispatchers.Main`. `callBlocking(cmd, …)` блокирует — только для быстрых команд.
- `events` — холодный `Flow<Ufs.Event>`: каждый сбор подписывается на события, отмена сбора отписывается
  (обработчик в Java-клиенте удаляется). Элементы приходят из фонового потока UFS через буфер `callbackFlow`;
  если сборщик не успевает и буфер полон, событие отбрасывается. Используйте `flowOn`/`collect` в нужном контексте.
- Java-клиент доступен как `ufs.inner` (например, `inner.onEvent` / `inner.removeEventHandler`).

## Справочник методов

| Метод | Команда |
|---|---|
| `call(cmd, vararg args)` / `callBlocking(...)` | любая команда |
| `UfsClient.nativeVersion` | `ufs_version()` |
| `createVault(storage, name, password, deviceName = null)` | `vault.create` → `{vault, recovery_phrase}` |
| `openVault(storage, password = null, recoveryPhrase = null, deviceName = null)` | `vault.open` → id |
| `unlockVault(vault, password = null, recoveryPhrase = null)` | `vault.unlock` |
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
| `addFolder(vault, localPath, name = null, settings = null)` | `folder.add` → id папки |
| `addKnownFolder(vault, known, name = null)` | `folder.add` → id папки |
| `connectFolder(vault, folder, localPath = null)` | `folder.connect` → id вопроса или `null` |
| `disconnectFolder(vault, folder)` | `folder.disconnect` |
| `pauseFolder(vault, folder, paused)` | `folder.pause` |
| `setFolderSettings(vault, folder, settings)` | `folder.settings` |
| `syncNow(vault = null)` | `sync.now` |
| `startSync()` / `stopSync()` | `sync.start` / `sync.stop` |
| `syncStatus()` | `sync.status` |
| `settings()` / `setSettings(map)` | `settings.get` / `settings.set` |
| `questions(vault = null)` | `questions.list` |
| `answer(vault, question, choice, applyToSimilar = false)` | `questions.answer` |
| `history(vault, folder = null, path = null)` | `history.list` |
| `restore(vault, versionId)` | `history.restore` → путь |
| `events` | поток событий |

Тесты: `UFS_LIB=…/ufs.dll gradle test` (Java SDK подключается через `includeBuild("../java")`).

---

**English summary.** Kotlin SDK for UFS (package `io.github.anomal3.ufs.kt`): `UfsClient` wraps the Java SDK with
suspend functions for every command of docs/api.md (table above), `call` for any command, `callBlocking` for quick
ones, and a cold `events: Flow<Ufs.Event>` that unsubscribes when collection stops. Point `UFS_LIB` at the core
library. Errors are `UfsException` with a stable `code()`; storage helpers are `UfsStorage` (= Java `Storage`).

# UFS для Swift (macOS, iOS)

Зашифрованная синхронизация папок через ваше собственное хранилище: GitHub, GitLab и другой git,
WebDAV (Nextcloud, ownCloud, Облако Mail.ru, Яндекс Диск), API Яндекс Диска, Google Drive, SVN,
флешка или сетевая папка. Пакет Swift Package Manager `Ufs` (модуль `Ufs`) поверх C-интерфейса ядра
(`core/crates/ufs-ffi/include/ufs.h`); Swift 5.9+, macOS 12+, iOS 15+.

> Статус: пакет написан, но ещё не собирался на Mac (на компьютере разработки нет компилятора Swift).
> Код и тесты не проверены.

## Установка

```swift
// Package.swift вашего приложения
dependencies: [.package(path: "../UFS/sdk/swift")],     // или url репозитория
targets: [.target(name: "App", dependencies: [.product(name: "Ufs", package: "Ufs")])]
```

Нужна библиотека ядра. Возьмите её из релизов проекта или соберите сами:

```
cd core && cargo build --release -p ufs-ffi          # libufs.dylib и libufs.a
cd ../sdk/swift && swift test -Xlinker -L../../core/target/release
```

Компоновщик ищет библиотеку `ufs` (`module.modulemap`: `link "ufs"`): передайте каталог через
`-Xlinker -L<каталог>` или добавьте `libufs.a` / `libufs.dylib` в проект Xcode. Переменная `UFS_LIB`
пакету не нужна. Для iOS ядро собирается статически (`cargo build --target aarch64-apple-ios -p ufs-ffi`)
и подключается как XCFramework.

## Быстрый старт

```swift
import Ufs

let ufs = try UfsClient(config: ["start_sync": true])   // data_dir, secret_store, device_name, lang, start_sync
ufs.onEvent { e in print("событие:", e.name, e.vault ?? "", e.data ?? "") }

let st = UfsStorage.webdav("https://cloud.example.com/remote.php/dav/files/me/UFS",
                           "me", "app-password", flavor: "nextcloud")
print(try await ufs.testStorage(st))                    // проверить доступ до создания

let created = try await ufs.createVault(storage: st, name: "Дом", password: "надёжный пароль")
let vault = created["vault"] as! String
print("Запишите ключ восстановления (24 слова):", created["recovery_phrase"] as! String)

let desktop = try await ufs.addKnownFolder(vault, known: "desktop")   // desktop, documents, downloads, pictures, music, videos
// своя папка: try await ufs.addFolder(vault, localPath: "/Users/me/Projects", name: "Проекты")
_ = try await ufs.syncNow(vault)                        // первая синхронизация сразу; дальше её ведёт фоновая
```

Результаты — естественные для `JSONSerialization` типы: `[String: Any]`, `[[String: Any]]`, `String`.
Необязательные параметры со значением `nil` в запрос не попадают.

Описания хранилищ (`UfsStorage`):

| Функция | Что получается |
|---|---|
| `local(_ path)` | `{type: local, path}` — флешка, сетевая папка |
| `webdav(_ url, _ user, _ password, flavor: "generic")` | flavor: `generic`, `nextcloud`, `owncloud`, `mail_ru`, `yandex` |
| `github(owner:repo:token:createRepo: true)` | репозиторий GitHub |
| `git(_ url, user:, password:, provider: "git")` | git по HTTPS; provider: `gitlab`, `gitea`, `forgejo`, `gogs`, `bitbucket`, `git` |
| `gitSsh(_ url, user:, privateKeyPath:, provider: "git")` | git по SSH с ключом |
| `svn(_ url, user: nil, password: nil)` | Subversion |
| `yandex(accessToken:refreshToken:clientId:)` | API Яндекс Диска |
| `gdrive(...)` / `googleDrive(...)` | Google Drive: `accessToken`, `refreshToken`, `clientId`, `clientSecret` |
| `memory(_ name)` | хранилище в памяти процесса — только для тестов и примеров |

## Второй компьютер

```swift
let ufs = try UfsClient(config: ["start_sync": true])
let st = UfsStorage.webdav("https://cloud.example.com/remote.php/dav/files/me/UFS",
                           "me", "app-password", flavor: "nextcloud")
let vault = try await ufs.openVault(storage: st, password: "надёжный пароль")
// или по ключу восстановления: try await ufs.openVault(storage: st, recoveryPhrase: "слово1 слово2 …")

for f in try await ufs.folders(vault) {
    let id = f["id"] as! String, name = f["name"] as! String
    if let question = try await ufs.connectFolder(vault, folder: id, localPath: "/Users/me/\(name)") {
        // локальная папка не пуста: спросить пользователя (merge, take_remote, take_local, cancel)
        try await ufs.answer(vault, question: question, choice: "merge")
    }
}
_ = try await ufs.syncNow(vault)
```

Если ключ на этом компьютере потерян, хранилище остаётся в списке, но закрыто:
`try await ufs.unlockVault(vault, password: "…")` или `unlockVault(vault, recoveryPhrase: "…")`.
Пароль и фразу одновременно передавать нельзя (ошибка `bad_request`).

## Вопросы о конфликтах

UFS сам не решает конфликты: спорные случаи становятся вопросами, обе версии файла сохраняются
до ответа. О новых вопросах сообщает событие `questions.changed`.

```swift
for q in try await ufs.questions() {
    print(q["title"] as? String ?? "", q["explanation"] as? String ?? "")
    for c in q["choices"] as? [[String: Any]] ?? [] {
        print(" ", c["id"] as? String ?? "", c["label"] as? String ?? "")
    }
    try await ufs.answer(q["vault"] as! String, question: q["id"] as! String, choice: "keep_both", applyToSimilar: false)
}
```

Виды (`kind`) и варианты: `file_conflict` → `keep_local`, `keep_remote`, `keep_both`; `mass_delete` →
`delete_everywhere`, `restore` / `delete_here`, `keep`; `first_connect` → `merge`, `take_remote`,
`take_local`, `cancel`; `bad_name` → `rename`, `skip`.

## История версий

Файлы, которые синхронизация заменила или удалила, хранятся 30 дней.

```swift
let versions = try await ufs.history(vault, path: "отчёт.docx")
if let v = versions.first, let id = (v["id"] as? NSNumber)?.int64Value {
    let path = try await ufs.restore(vault, versionId: id)
    // если имя занято, файл восстанавливается рядом: «имя (восстановлено …).ext»
}
```

## Новые данные доступа

```swift
do {
    try await ufs.setStorage(vault, storage: UfsStorage.github(owner: "me", repo: "ufs-vault", token: "github_pat_new…"))
} catch let e as UfsError {
    // новые данные не открывают это же хранилище — остались старые
}
```

## Ошибки

Все неудачи — `UfsError` с полями `code` и `message`. Коды протокола: `bad_request`, `unknown_command`,
`wrong_secret`, `vault_exists`, `no_vault`, `not_found`, `vault_locked`, `vault_in_use`, `invalid_answer`,
`storage_auth`, `storage_quota`, `storage_rate_limit`, `storage_too_large`, `storage_conflict`,
`storage_network`, `storage_error`, `io_error`, `damaged`, `secret_store`, `internal`
(описание — [docs/api.md](../../docs/api.md)). Свои коды обёртки: `init_failed`, `closed`, `internal`.

```swift
do {
    _ = try await ufs.openVault(storage: st, password: "неверный")
} catch let e as UfsError where e.code == "wrong_secret" {
    // спросить пароль ещё раз
}
```

## Потоки и события

* `UfsClient` можно использовать из любых потоков.
* У каждого метода две версии с одним именем: блокирующая (`try ufs.vaults()`) и асинхронная
  (`try await ufs.vaults()`); в асинхронном коде Swift выбирает вторую. Асинхронная выполняется в потоке
  UFS и не занимает поток Swift Concurrency.
* Обработчики `onEvent` вызываются в фоновых потоках UFS; для интерфейса переходите на главный поток
  (`DispatchQueue.main.async`, `@MainActor`). `onEvent` возвращает номер, `removeEventHandler(номер)`
  отписывает.
* Любая команда без отдельного метода: `try await ufs.call("questions.get", ["vault": v, "question": q])`
  или блокирующий `ufs.callSync(...)`.
* `close()` (или освобождение объекта) останавливает синхронизацию и закрывает хранилища.

## Справочник методов

| Метод `UfsClient` | Команда | Возвращает |
|---|---|---|
| `call(_:_:)` (async) / `callSync(_:_:)` | любая | `result` (`Any?`) |
| `createVault(storage:name:password:deviceName:)` | `vault.create` | `[vault, recovery_phrase]` |
| `openVault(storage:password:recoveryPhrase:deviceName:)` | `vault.open` | id хранилища |
| `unlockVault(_:password:recoveryPhrase:)` | `vault.unlock` | — |
| `vaults()` | `vault.list` | `[[String: Any]]` |
| `vault(_:)` | `vault.get` | `[String: Any]` |
| `setStorage(_:storage:)` | `vault.set_storage` | — |
| `forgetVault(_:)` | `vault.forget` | — |
| `changePassword(_:newPassword:)` | `vault.change_password` | — |
| `renewRecoveryPhrase(_:)` | `vault.renew_recovery` | новая фраза |
| `devices(_:)` | `vault.devices` | `[[String: Any]]` |
| `capacity(_:)` | `vault.capacity` | `[String: Any]` |
| `testStorage(_:)` | `storage.test` | `[kind, location, has_vault, capacity]` |
| `knownFolders()` | `known_folders.list` | `[[String: Any]]` |
| `folders(_:)` | `folder.list` | `[[String: Any]]` |
| `addFolder(_:localPath:name:settings:)` | `folder.add` | id папки |
| `addKnownFolder(_:known:name:)` | `folder.add` | id папки |
| `connectFolder(_:folder:localPath:)` | `folder.connect` | id вопроса или `nil` |
| `disconnectFolder(_:folder:)` | `folder.disconnect` | — |
| `pauseFolder(_:folder:paused:)` | `folder.pause` | — |
| `setFolderSettings(_:folder:settings:)` | `folder.settings` | — |
| `syncNow(_:)` | `sync.now` | `["<vault>": [ok, report \| error]]` |
| `startSync()` / `stopSync()` | `sync.start` / `sync.stop` | — |
| `syncStatus()` | `sync.status` | `[String: Any]` |
| `settings()` / `setSettings(_:)` | `settings.get` / `settings.set` | настройки |
| `questions(_:)` | `questions.list` | `[[String: Any]]` |
| `answer(_:question:choice:applyToSimilar:)` | `questions.answer` | отчёт |
| `history(_:folder:path:)` | `history.list` | `[[String: Any]]` |
| `restore(_:versionId:)` | `history.restore` | путь восстановленного файла |
| `onEvent(_:)` / `removeEventHandler(_:)` | события | номер / `Bool` |
| `close()` | — | — |

`UfsClient.nativeVersion` — версия библиотеки ядра.

---

**English summary.** SwiftPM package `Ufs` over the UFS C ABI. `UfsClient` keeps `callSync` / `call`
(async) and adds camelCase typed methods for every command in docs/api.md, each in a blocking and an
`async` overload with the same name; results are `JSONSerialization` types, nil optionals are omitted.
`onEvent` returns a token for `removeEventHandler`; handlers run on UFS background threads. `UfsStorage`
builds storage descriptions (local, webdav, github, git, gitSsh, svn, yandex, gdrive/googleDrive, memory).
Errors are `UfsError(code, message)`. **Not compiled or tested yet** (no Swift toolchain on the dev PC).

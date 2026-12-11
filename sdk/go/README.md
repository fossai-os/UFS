# UFS для Go

Привязка UFS (Unattended File Sync) для Go: зашифрованная синхронизация папок через GitHub, GitLab,
WebDAV (Nextcloud, Mail.ru), Яндекс Диск, Google Drive, SVN и другие хранилища. Без cgo: ядро
загружается во время работы через [purego](https://github.com/ebitengine/purego).

Протокол, аргументы, поля результатов и коды ошибок: [docs/api.md](../../docs/api.md).

## Установка

```sh
go get github.com/fossai-os/UFS/sdk/go
```

```go
import ufs "github.com/fossai-os/UFS/sdk/go"
```

Нужна библиотека ядра: `ufs.dll` (Windows), `libufs.so` (Linux) или `libufs.dylib` (macOS).
Возьмите её из релизов проекта или соберите сами:

```sh
cd core
cargo build --release -p ufs-ffi   # результат в target/release/
```

Где SDK ищет библиотеку (по порядку):

1. путь из переменной окружения `UFS_LIB`;
2. рядом с исполняемым файлом программы;
3. стандартный поиск библиотек ОС (`PATH` / `LD_LIBRARY_PATH` / `DYLD_LIBRARY_PATH`).

Сборка с `CGO_ENABLED=0` работает.

## Быстрый старт

```go
package main

import (
	"fmt"
	"log"

	ufs "github.com/fossai-os/UFS/sdk/go"
)

func main() {
	c, err := ufs.Open(ufs.Config{StartSync: false})
	if err != nil {
		log.Fatal(err)
	}
	defer c.Close()

	// События приходят в фоновом потоке UFS.
	stop := c.OnEvent(func(e ufs.Event) {
		fmt.Println("событие:", e.Name, e.Vault, string(e.Data))
	})
	defer stop()

	st := ufs.WebDAV("https://cloud.example.com/remote.php/dav/files/me/UFS", "me", "app-password", "nextcloud")
	v, err := c.CreateVault(st, "Дом", "пароль хранилища")
	if err != nil {
		log.Fatal(err)
	}
	// 24 слова: показать пользователю и попросить записать.
	fmt.Println("Фраза восстановления:", v.RecoveryPhrase)

	if _, err := c.AddKnownFolder(v.Vault, "desktop"); err != nil {
		log.Fatal(err)
	}
	if err := c.StartSync(); err != nil { // фоновая синхронизация: слежение за папками и опрос облака
		log.Fatal(err)
	}
	select {} // программа работает, синхронизация идёт в фоне
}
```

`ufs.Config{StartSync: true}` запускает фоновую синхронизацию сразу при открытии.

## Второй компьютер

```go
vaultID, err := c.OpenVault(st, "пароль хранилища")
// или по фразе восстановления:
// vaultID, err := c.OpenVaultWithPhrase(st, phrase)
// или с именем компьютера:
// vaultID, err := c.OpenVaultWith(st, ufs.OpenOptions{Password: pw, DeviceName: "Ноутбук"})
if err != nil {
	log.Fatal(err)
}
folders, _ := c.Folders(vaultID)
for _, f := range folders {
	// localPath "" — та же стандартная папка (для рабочего стола, документов…)
	question, err := c.ConnectFolder(vaultID, f.ID, "")
	if err != nil {
		log.Fatal(err)
	}
	if question != "" {
		// Локальная папка не пуста: спросить пользователя (merge, take_remote, take_local, cancel).
		if err := c.Answer(vaultID, question, "merge", false); err != nil {
			log.Fatal(err)
		}
	}
}
c.SyncNow(vaultID)
```

## Вопросы о конфликтах

UFS сам не решает спорные случаи: он задаёт вопрос и до ответа хранит обе версии.

```go
qs, err := c.VaultQuestions(vaultID) // c.Questions() — по всем хранилищам
if err != nil {
	log.Fatal(err)
}
for _, q := range qs {
	fmt.Println(q.Title)
	fmt.Println(q.Explanation)
	for _, ch := range q.Choices {
		fmt.Printf("  [%s] %s — %s\n", ch.ID, ch.Label, ch.Description)
	}
}
if len(qs) > 0 {
	// applyToSimilar=true — так же ответить на похожие вопросы этой папки
	err = c.Answer(vaultID, qs[0].ID, qs[0].Choices[0].ID, false)
}
```

Виды вопросов (`Kind`): `file_conflict`, `mass_delete`, `first_connect`, `bad_name`.
Событие `questions.changed` сообщает, что число открытых вопросов изменилось.

## История версий

Когда синхронизация заменяет или удаляет локальный файл, прежняя версия сохраняется (30 дней).

```go
versions, err := c.History(vaultID, "", "") // папка и путь — необязательные фильтры
if err != nil {
	log.Fatal(err)
}
for _, v := range versions {
	fmt.Println(v.ID, v.Path, v.Reason, v.TimeMs, v.Size)
}
if len(versions) > 0 {
	path, err := c.Restore(vaultID, versions[0].ID) // если файл существует — рядом под новым именем
	fmt.Println(path, err)
}
```

## Новые данные доступа

Если сменился токен, пароль приложения или сервер переехал:

```go
err := c.SetStorage(vaultID, ufs.WebDAV(newURL, "me", "new-app-password", "nextcloud"))
```

Новые данные сохраняются, только если по ним открывается это же хранилище; иначе возвращается
ошибка, а старые данные остаются.

## Ошибки

Ошибки ядра имеют тип `*ufs.Error` с полями `Code` (стабильный код) и `Message`:

```go
_, err := c.OpenVault(st, "неверный")
var ue *ufs.Error
if errors.As(err, &ue) && ue.Code == "wrong_secret" {
	fmt.Println("неверный пароль")
}
```

Коды: `bad_request`, `unknown_command`, `wrong_secret`, `vault_exists`, `no_vault`, `not_found`,
`vault_locked`, `vault_in_use`, `invalid_answer`, `storage_auth`, `storage_quota`,
`storage_rate_limit`, `storage_too_large`, `storage_conflict`, `storage_network`, `storage_error`,
`io_error`, `damaged`, `secret_store`, `internal` (см. [docs/api.md](../../docs/api.md)).
`Open` возвращает код `init_failed`, если ядро не запустилось. После `Close` вызовы возвращают
обычную ошибку `ufs: client is closed`.

## Потоки и события

- `Client` безопасен для одновременного использования из разных горутин.
- `Call`, `CallInto` и типизированные методы блокируют вызывающую горутину до ответа.
  `CallAsync(cmd, args)` возвращает канал `<-chan ufs.Result` и не блокирует.
- `OnEvent(h)` возвращает функцию отписки (повторный вызов безопасен). Обработчики вызываются
  в фоновом потоке ядра, а не в горутине, открывшей клиент; паника в обработчике перехватывается.
  Делайте обработчики короткими, долгую работу передавайте в другую горутину.
- `Event`: `Name` (`sync.finished`, `sync.failed`, `questions.changed`, `vault.opened`…),
  `Vault`, `Data` (сырой JSON).

```go
r := <-c.CallAsync("sync.now", map[string]any{"vault": vaultID})
if r.Err != nil {
	log.Println(r.Err)
}
```

## Справочник методов

| Метод | Команда |
|---|---|
| `Call(cmd, args)`, `CallInto(cmd, args, &out)`, `CallAsync(cmd, args)` | любая команда |
| `CreateVault(s, name, password)`, `CreateVaultAs(s, name, password, deviceName)` | `vault.create` |
| `OpenVault(s, password)`, `OpenVaultWithPhrase(s, phrase)`, `OpenVaultWith(s, OpenOptions)` | `vault.open` |
| `UnlockVault(vault, password)`, `UnlockVaultWithPhrase(vault, phrase)` | `vault.unlock` |
| `Vaults()` | `vault.list` |
| `GetVault(vault)` | `vault.get` |
| `SetStorage(vault, s)` | `vault.set_storage` |
| `ForgetVault(vault)` | `vault.forget` |
| `ChangePassword(vault, newPassword)` | `vault.change_password` |
| `RenewRecoveryPhrase(vault)` | `vault.renew_recovery` |
| `Devices(vault)` | `vault.devices` |
| `Capacity(vault)` | `vault.capacity` |
| `TestStorage(s)` | `storage.test` |
| `KnownFolders()` | `known_folders.list` |
| `Folders(vault)` | `folder.list` |
| `AddFolder(vault, localPath, name)`, `AddFolderWith(vault, localPath, name, settings)` | `folder.add` |
| `AddKnownFolder(vault, known)`, `AddKnownFolderNamed(vault, known, name)` | `folder.add` |
| `ConnectFolder(vault, folder, localPath)` | `folder.connect` |
| `DisconnectFolder(vault, folder)` | `folder.disconnect` |
| `PauseFolder(vault, folder, paused)` | `folder.pause` |
| `SetFolderSettings(vault, folder, settings)` | `folder.settings` |
| `SyncNow(vault)`, `SyncReport(vault)` | `sync.now` |
| `StartSync()`, `StopSync()` | `sync.start`, `sync.stop` |
| `SyncStatus()` | `sync.status` |
| `Settings()`, `SetSettings(changes)` | `settings.get`, `settings.set` |
| `Questions()`, `VaultQuestions(vault)` | `questions.list` |
| `Answer(vault, question, choice, applyToSimilar)` | `questions.answer` |
| `History(vault, folder, path)` | `history.list` |
| `Restore(vault, versionID)` | `history.restore` |
| `NativeVersion()` | `ufs_version()` |

Описания хранилищ: `Local(path)`, `WebDAV(url, user, password, flavor)`, `GitHub(owner, repo, token)`,
`GitHubRepo(owner, repo, token, createRepo)`, `Git(url, user, passwordOrToken, provider)`,
`GitSSH(url, user, privateKeyPath, provider)`, `SVN(url, user, password)`,
`Yandex(accessToken, refreshToken, clientID)`, `GoogleDrive(...)` / `GDrive(...)`, `Memory(name)` (тесты).
Пустые необязательные строки в запрос не попадают.

## English summary

Go binding of UFS (no cgo, uses purego). `go get github.com/fossai-os/UFS/sdk/go`; put the core
library (`ufs.dll` / `libufs.so` / `libufs.dylib`, from releases or `cargo build --release -p ufs-ffi`)
next to the program or point `UFS_LIB` to it. `ufs.Open(Config)` starts the core; typed methods
(`CreateVault`, `OpenVault` / `OpenVaultWithPhrase`, `AddKnownFolder`, `ConnectFolder`, `Questions`,
`Answer`, `History`, `Restore`, `SetStorage`, …) wrap the commands of docs/api.md, and `Call` /
`CallInto` / `CallAsync` run any command. Errors are `*ufs.Error` with a stable `Code`. `OnEvent`
returns an unsubscribe function; handlers run on a UFS background thread.

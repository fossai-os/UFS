# UFS для Node.js

Пакет `ufs-sync`: UFS (Unattended File Sync) для Node.js и TypeScript — зашифрованная синхронизация
папок через GitHub, GitLab, WebDAV (Nextcloud, Mail.ru), Яндекс Диск, Google Drive, SVN и другие
хранилища. Ядро вызывается через [koffi](https://koffi.dev), без компиляции нативных модулей.

Протокол, аргументы, поля результатов и коды ошибок: [docs/api.md](../../docs/api.md).

## Установка

```sh
npm install ufs-sync
```

Нужна библиотека ядра: `ufs.dll` (Windows), `libufs.so` (Linux) или `libufs.dylib` (macOS).
Возьмите её из релизов проекта или соберите сами:

```sh
cd core
cargo build --release -p ufs-ffi   # результат в target/release/
```

Где пакет ищет библиотеку (по порядку):

1. путь из переменной окружения `UFS_LIB`;
2. папка `native/` пакета (`node_modules/ufs-sync/native/ufs.dll` и т. п.);
3. стандартный поиск библиотек ОС.

Сборка пакета и тесты: `npm test` (запускает `tsc` и `node --test`; нужен `UFS_LIB`).

## Быстрый старт

```ts
import { Ufs, storage } from "ufs-sync";

const ufs = Ufs.open();
ufs.on("*", (e) => console.log("событие:", e.name, e.vault ?? "", e.data ?? ""));

const st = storage.webdav("https://cloud.example.com/remote.php/dav/files/me/UFS", "me", "app-password", "nextcloud");
const v = await ufs.createVault(st, "Дом", "пароль хранилища");
// 24 слова: показать пользователю и попросить записать.
console.log("Фраза восстановления:", v.recovery_phrase);

await ufs.addKnownFolder(v.vault, "desktop");
await ufs.startSync(); // фоновая синхронизация: слежение за папками и опрос облака

process.on("SIGINT", () => {
  ufs.close();
  process.exit();
});
```

`Ufs.open({ startSync: true })` запускает фоновую синхронизацию сразу.

## Второй компьютер

```ts
const vaultId = await ufs.openVault(st, "пароль хранилища");
// или по фразе восстановления: await ufs.openVault(st, { recoveryPhrase: phrase });
// с именем компьютера:         await ufs.openVault(st, { password }, "Ноутбук");

for (const f of await ufs.folders(vaultId)) {
  // без localPath — та же стандартная папка (рабочий стол, документы…)
  const question = await ufs.connectFolder(vaultId, f.id);
  if (question) {
    // Локальная папка не пуста: спросить пользователя (merge, take_remote, take_local, cancel).
    await ufs.answer(vaultId, question, "merge");
  }
}
await ufs.syncNow(vaultId);
```

## Вопросы о конфликтах

UFS сам не решает спорные случаи: он задаёт вопрос и до ответа хранит обе версии.

```ts
ufs.on("questions.changed", (e) => console.log("открытых вопросов:", e.data.open));

const questions = await ufs.questions(vaultId); // без аргумента — по всем хранилищам
for (const q of questions) {
  console.log(q.title);
  console.log(q.explanation);
  for (const c of q.choices) console.log(`  [${c.id}] ${c.label} — ${c.description}`);
}
if (questions.length) {
  // applyToSimilar=true — так же ответить на похожие вопросы этой папки
  await ufs.answer(vaultId, questions[0].id, questions[0].choices[0].id, false);
}
```

Виды вопросов (`kind`): `file_conflict`, `mass_delete`, `first_connect`, `bad_name`.

## История версий

Когда синхронизация заменяет или удаляет локальный файл, прежняя версия сохраняется (30 дней).

```ts
const versions = await ufs.history(vaultId); // необязательно: folder, path
for (const v of versions) console.log(v.id, v.path, v.reason, new Date(v.time_ms), v.size);
if (versions.length) {
  const path = await ufs.restore(vaultId, versions[0].id); // если файл существует — рядом под новым именем
  console.log("восстановлено:", path);
}
```

## Новые данные доступа

Если сменился токен, пароль приложения или сервер переехал:

```ts
await ufs.setStorage(vaultId, storage.webdav(newUrl, "me", "new-app-password", "nextcloud"));
```

Новые данные сохраняются, только если по ним открывается это же хранилище; иначе Promise
отклоняется с ошибкой, а старые данные остаются.

## Ошибки

Ошибки ядра — `UfsError` с полем `code` (стабильный код) и текстом в `message`:

```ts
import { UfsError } from "ufs-sync";

try {
  await ufs.openVault(st, "неверный");
} catch (e) {
  if (e instanceof UfsError && e.code === "wrong_secret") console.log("неверный пароль");
  else throw e;
}
```

Коды: `bad_request`, `unknown_command`, `wrong_secret`, `vault_exists`, `no_vault`, `not_found`,
`vault_locked`, `vault_in_use`, `invalid_answer`, `storage_auth`, `storage_quota`,
`storage_rate_limit`, `storage_too_large`, `storage_conflict`, `storage_network`, `storage_error`,
`io_error`, `damaged`, `secret_store`, `internal` (см. [docs/api.md](../../docs/api.md)).
Кроме них: `init_failed` (ядро не запустилось в `Ufs.open`) и `closed` (вызов после `close()`).

## Потоки и события

- Типизированные методы (`createVault`, `syncNow`, `history`…) возвращают Promise: команда
  выполняется в потоке UFS через `callAsync` и не блокирует цикл событий Node.js.
- `call(cmd, args)` — синхронный вызов любой команды; блокирует поток JS до ответа, годится только
  для быстрых команд (`version`, `folder.list`). `callAsync(cmd, args)` — то же с Promise.
- `on(name, handler)` подписывает на событие по имени или на все (`"*"`), `off(name, handler)`
  отписывает. Обработчики вызываются в главном потоке JS (koffi передаёт вызов из потока ядра
  в цикл событий). Исключение в обработчике не мешает остальным обработчикам.
- Событие `UfsEvent`: `name` (`sync.finished`, `sync.failed`, `questions.changed`, `vault.opened`…),
  `event` (то же значение, оставлено для совместимости), `vault`, `data`.
- По окончании работы вызывайте `close()`: он останавливает синхронизацию и освобождает ядро.

## Справочник методов

| Метод | Команда |
|---|---|
| `call(cmd, args?)`, `callAsync(cmd, args?)` | любая команда |
| `createVault(storage, name, password, deviceName?)` | `vault.create` |
| `openVault(storage, password \| {password} \| {recoveryPhrase}, deviceName?)` | `vault.open` |
| `unlockVault(vault, password \| {password} \| {recoveryPhrase})` | `vault.unlock` |
| `vaults()` | `vault.list` |
| `getVault(vault)` | `vault.get` |
| `setStorage(vault, storage)` | `vault.set_storage` |
| `forgetVault(vault)` | `vault.forget` |
| `changePassword(vault, newPassword)` | `vault.change_password` |
| `renewRecoveryPhrase(vault)` | `vault.renew_recovery` |
| `devices(vault)` | `vault.devices` |
| `capacity(vault)` | `vault.capacity` |
| `testStorage(storage)` | `storage.test` |
| `knownFolders()` | `known_folders.list` |
| `folders(vault)` | `folder.list` |
| `addFolder(vault, localPath, name?, settings?)` | `folder.add` |
| `addKnownFolder(vault, known, name?)` | `folder.add` |
| `connectFolder(vault, folder, localPath?)` | `folder.connect` |
| `disconnectFolder(vault, folder)` | `folder.disconnect` |
| `pauseFolder(vault, folder, paused)` | `folder.pause` |
| `setFolderSettings(vault, folder, settings)` | `folder.settings` |
| `syncNow(vault?)` | `sync.now` |
| `startSync()`, `stopSync()` | `sync.start`, `sync.stop` |
| `syncStatus()` | `sync.status` |
| `settings()`, `setSettings(changes)` | `settings.get`, `settings.set` |
| `questions(vault?)` | `questions.list` |
| `answer(vault, question, choice, applyToSimilar = false)` | `questions.answer` |
| `history(vault, folder?, path?)` | `history.list` |
| `restore(vault, versionId)` | `history.restore` |
| `nativeVersion()` | `ufs_version()` |

Описания хранилищ (`storage.*`): `local(path)`, `webdav(url, user, password, flavor = "generic")`,
`github(owner, repo, token, createRepo = true)`, `git(url, user, passwordOrToken, provider = "git")`,
`gitSsh(url, user, privateKeyPath, provider = "git")`, `svn(url, user?, password?)`,
`yandex(accessToken, refreshToken?, clientId?)`, `gdrive(...)` / `googleDrive(...)`, `memory(name)` (тесты).
Пустые необязательные поля в запрос не попадают.

## English summary

`ufs-sync` is the Node.js/TypeScript binding of UFS (via koffi). Install it and provide the core
library (`ufs.dll` / `libufs.so` / `libufs.dylib`, from releases or `cargo build --release -p ufs-ffi`)
through `UFS_LIB` or the package's `native/` folder. `Ufs.open()` starts the core; typed async methods
(`createVault`, `openVault` with password or `{recoveryPhrase}`, `addKnownFolder`, `connectFolder`,
`questions`, `answer`, `history`, `restore`, `setStorage`, …) return Promises, and `call` /
`callAsync` run any command of docs/api.md. Errors are `UfsError` with a stable `code`. Events
(`on` / `off`, `"*"` for all) carry `name` (and the legacy `event`), `vault`, `data`; handlers run
on the JS main thread.

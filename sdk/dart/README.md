# ufs_sync — UFS для Dart и Flutter

Зашифрованная синхронизация папок через ваше собственное хранилище: GitHub, GitLab и другой git,
WebDAV (Nextcloud, ownCloud, Облако Mail.ru, Яндекс Диск), API Яндекс Диска, Google Drive, SVN,
флешка или сетевая папка. Пакет подключает ядро UFS (`ufs.dll` / `libufs.so` / `libufs.dylib`)
через `dart:ffi`; нужен Dart 3.3+.

## Установка

```yaml
# pubspec.yaml
dependencies:
  ufs_sync: ^0.1.0
```

Нужна библиотека ядра. Возьмите её из релизов проекта или соберите сами:

```bash
cd core
cargo build --release -p ufs-ffi    # → target/release/ufs.dll | libufs.so | libufs.dylib
```

Где пакет ищет библиотеку: путь из переменной окружения `UFS_LIB`, иначе обычное имя
(`ufs.dll`, `libufs.so`, `libufs.dylib`) в системных путях поиска (рядом с исполняемым файлом,
`PATH`, `LD_LIBRARY_PATH`…). Во Flutter положите библиотеку в сборку приложения
(Windows — рядом с `.exe`, Linux — в `lib/` бандла, macOS — в `Frameworks`).

```dart
import 'package:ufs_sync/ufs_sync.dart';

void main() => print(nativeVersion()); // библиотека найдена
```

## Быстрый старт

```dart
import 'package:ufs_sync/ufs_sync.dart';

Future<void> main() async {
  final ufs = Ufs.open(const UfsConfig(startSync: true));
  final sub = ufs.events.listen((e) => print('событие: ${e.name} ${e.vault} ${e.data}'));

  final st = Storage.webdav('https://cloud.example.com/remote.php/dav/files/me/UFS', 'me', 'app-password',
      flavor: 'nextcloud');
  print(await ufs.testStorage(st)); // проверить доступ до создания

  final v = await ufs.createVault(st, 'Дом', 'надёжный пароль');
  print('Запишите ключ восстановления (24 слова): ${v['recovery_phrase']}');
  final vault = v['vault'] as String;

  await ufs.addKnownFolder(vault, 'desktop'); // desktop, documents, downloads, pictures, music, videos
  // своя папка: await ufs.addFolder(vault, 'D:/Проекты', name: 'Проекты');
  await ufs.syncNow(vault); // первая синхронизация сразу; дальше её ведёт фоновая

  // … когда приложение завершается:
  await sub.cancel();
  await ufs.close();
}
```

`UfsConfig` принимает `dataDir`, `secretStore` (`os` | `file`), `deviceName`, `lang` (`ru` | `en`),
`startSync`. Пароли и токены из описания хранилища сохраняются только в защищённом хранилище
секретов системы.

Описания хранилищ (`Storage`):

| Метод | Что получается |
|---|---|
| `local(path)` | `{type: local, path}` — флешка, сетевая папка |
| `webdav(url, user, password, {flavor = 'generic'})` | flavor: `generic`, `nextcloud`, `owncloud`, `mail_ru`, `yandex` |
| `github(owner, repo, token, {createRepo = true})` | репозиторий GitHub |
| `git(url, user, passwordOrToken, {provider = 'git'})` | git по HTTPS; provider: `gitlab`, `gitea`, `forgejo`, `gogs`, `bitbucket`, `git` |
| `gitSsh(url, user, privateKeyPath, {provider = 'git'})` | git по SSH с ключом |
| `svn(url, {user, password})` | Subversion |
| `yandex(accessToken, {refreshToken, clientId})` | API Яндекс Диска |
| `gdrive(...)` / `googleDrive(...)` | Google Drive: `accessToken`, `refreshToken`, `clientId`, `clientSecret` |
| `memory(name)` | хранилище в памяти процесса — только для тестов и примеров |

## Второй компьютер

```dart
final st = Storage.webdav('https://cloud.example.com/remote.php/dav/files/me/UFS', 'me', 'app-password',
    flavor: 'nextcloud');
final vault = await ufs.openVault(st, password: 'надёжный пароль');
// или по ключу восстановления: await ufs.openVault(st, recoveryPhrase: 'слово1 слово2 …');

for (final f in await ufs.folders(vault)) {
  final question = await ufs.connectFolder(vault, f['id'] as String, localPath: 'D:/UFS/${f['name']}');
  if (question != null) {
    // локальная папка не пуста — UFS спрашивает, как объединить
    final q = (await ufs.questions(vault)).firstWhere((x) => x['id'] == question);
    print('${q['title']}\n${q['explanation']}');
    await ufs.answer(vault, question, 'merge'); // merge | take_remote | take_local | cancel
  }
}
await ufs.syncNow(vault);
```

Если на этом компьютере потерян ключ хранилища, откройте его снова:
`await ufs.unlockVault(vault, password: '…')` или `recoveryPhrase: '…'`. В `openVault` и
`unlockVault` нужно передать ровно одно из двух, иначе `ArgumentError`.

## Вопросы о конфликтах

UFS сам не решает конфликты: каждый спорный случай становится вопросом с объяснением и
вариантами ответа, а до ответа сохраняются обе версии файла.

```dart
for (final q in await ufs.questions()) { // все хранилища; или ufs.questions(vault)
  print('[${q['kind']}] ${q['title']}\n${q['explanation']}');
  for (final c in q['choices'] as List) {
    print('  ${c['id']}: ${c['label']} — ${c['description']}');
  }
  await ufs.answer(q['vault'] as String, q['id'] as String, 'keep_both', applyToSimilar: true);
}
```

Виды: `file_conflict` (`keep_local`, `keep_remote`, `keep_both`), `mass_delete`,
`first_connect`, `bad_name` — подробно в [docs/api.md](../../docs/api.md). О новых вопросах
сообщает событие `questions.changed`.

## История версий

Перед тем как заменить или удалить локальный файл, UFS сохраняет его прежнюю версию (30 дней).

```dart
final versions = await ufs.history(vault, path: 'Отчёт.docx'); // или folder: …, или всё хранилище
for (final h in versions) {
  print('${h['id']} ${h['path']} ${h['reason']} ${h['time_ms']} ${h['size']}');
}
final path = await ufs.restore(vault, versions.first['id'] as int);
print('Восстановлено в $path'); // если имя занято — рядом: «Отчёт (восстановлено …).docx»
```

## Новые данные доступа

Токен истёк, пароль приложения сменили, сервер переехал — передайте новое описание хранилища:

```dart
await ufs.setStorage(vault, Storage.github('me', 'ufs-vault', 'github_pat_НОВЫЙ'));
```

Новые данные сохраняются, только если по ним открывается то же самое хранилище; иначе
`UfsError`, а старые данные остаются.

## Ошибки

Все ошибки ядра — исключение `UfsError` с полями `code` (стабильный код) и `message` (текст).
У асинхронных методов оно приходит через `Future`.

```dart
try {
  await ufs.openVault(st, password: 'не тот');
} on UfsError catch (e) {
  if (e.code != 'wrong_secret') rethrow;
  print('Неверный пароль');
}
```

Коды ядра: `bad_request`, `unknown_command`, `wrong_secret`, `vault_exists`, `no_vault`,
`not_found`, `vault_locked`, `vault_in_use`, `invalid_answer`, `storage_auth`, `storage_quota`,
`storage_rate_limit`, `storage_too_large`, `storage_conflict`, `storage_network`, `storage_error`,
`io_error`, `damaged`, `secret_store`, `internal` — значения в [docs/api.md](../../docs/api.md).
Коды самого пакета: `init_failed` (ядро не запустилось), `closed` (клиент уже закрыт).
Библиотека не найдена — `ArgumentError` из `DynamicLibrary.open`.

## Потоки и события

- Все методы `Ufs` возвращают `Future`: команда выполняется в потоке ядра UFS, UI-изолят не
  блокируется. `callSync(cmd, args)` — синхронный вызов для быстрых команд (блокирует изолят).
- События (`ufs.events`, широковещательный `Stream<UfsEvent>`) приходят **в изолят, который
  вызвал `Ufs.open`**, через его очередь событий — во Flutter можно сразу обновлять состояние.
  Отписка — `StreamSubscription.cancel()`.
- Событие `UfsEvent`: `name` (`sync.finished`, `questions.changed`…), `vault`, `data`.
- `close()` дожидается выполняющихся команд, останавливает синхронизацию и закрывает поток событий.
  Объект `Ufs` нельзя передавать в другой изолят.

## Справочник методов

Любую команду из [docs/api.md](../../docs/api.md) можно вызвать напрямую:
`await ufs.call('команда', {'аргумент': …})`; аргументы `null` не передаются.

| Метод `Ufs` | Команда |
|---|---|
| `version()` | `version` |
| `createVault(storage, name, password, {deviceName})` → `{vault, recovery_phrase}` | `vault.create` |
| `openVault(storage, {password, recoveryPhrase, deviceName})` → id | `vault.open` |
| `unlockVault(vault, {password, recoveryPhrase})` | `vault.unlock` |
| `vaults()` | `vault.list` |
| `getVault(vault)` | `vault.get` |
| `setStorage(vault, storage)` | `vault.set_storage` |
| `forgetVault(vault)` | `vault.forget` |
| `changePassword(vault, newPassword)` | `vault.change_password` |
| `renewRecoveryPhrase(vault)` → фраза | `vault.renew_recovery` |
| `devices(vault)` | `vault.devices` |
| `capacity(vault)` | `vault.capacity` |
| `testStorage(storage)` | `storage.test` |
| `knownFolders()` | `known_folders.list` |
| `folders(vault)` | `folder.list` |
| `addFolder(vault, localPath, {name, settings})` → id | `folder.add` |
| `addKnownFolder(vault, known, {name})` → id | `folder.add` |
| `connectFolder(vault, folder, {localPath})` → id вопроса или `null` | `folder.connect` |
| `disconnectFolder(vault, folder)` | `folder.disconnect` |
| `pauseFolder(vault, folder, paused)` | `folder.pause` |
| `setFolderSettings(vault, folder, settings)` | `folder.settings` |
| `syncNow([vault])` | `sync.now` |
| `startSync()` / `stopSync()` | `sync.start` / `sync.stop` |
| `syncStatus()` | `sync.status` |
| `settings()` | `settings.get` |
| `setSettings(changes)` | `settings.set` |
| `questions([vault])` | `questions.list` |
| `answer(vault, question, choice, {applyToSimilar = false})` | `questions.answer` |
| `history(vault, {folder, path})` | `history.list` |
| `restore(vault, versionId)` → путь | `history.restore` |
| `call(cmd, [args])` / `callSync(cmd, [args])` | любая |

Тесты (нужна библиотека ядра): `UFS_LIB=/path/to/libufs.so dart test`.

## English summary

`ufs_sync` embeds the UFS core library into a Dart/Flutter app via `dart:ffi`. Set `UFS_LIB` or
ship `ufs.dll` / `libufs.so` / `libufs.dylib` with the app (build it with
`cargo build --release -p ufs-ffi`). `Ufs.open(UfsConfig(...))` starts the core; every command
of `docs/api.md` has a `Future`-returning method (`createVault`, `openVault`, `addKnownFolder`,
`connectFolder`, `questions`/`answer`, `history`/`restore`, `setStorage`, …), plus the generic
`call()` / `callSync()`. `Storage` builds storage descriptions (including `gitSsh`). Errors are
`UfsError` with a stable `.code`. Events arrive as a broadcast `Stream<UfsEvent>` on the isolate
that opened UFS; cancel the subscription to unsubscribe.

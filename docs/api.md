# Командный API UFS

Все обёртки (C ABI, процесс `ufsd`, SDK для C#, Go, Python, Java, Kotlin, Swift, Node.js, Dart,
C/C++) говорят на одном протоколе: JSON-запрос → JSON-ответ, плюс поток событий.

## Как подключиться

| Способ | Когда |
|---|---|
| C ABI — библиотека `ufs.dll` / `libufs.so` / `libufs.dylib`, заголовок `core/crates/ufs-ffi/include/ufs.h` | приложение само держит ядро в своём процессе (GUI, служба) |
| `ufsd` — отдельный процесс, JSON по строкам через stdin/stdout | скрипты, языки без удобного FFI, отладка |

```c
ufs_handle *h = ufs_init("{\"data_dir\":\"D:/UFS-data\"}", on_event, ctx); // NULL → ufs_last_error()
char *r = ufs_call(h, "{\"id\":1,\"cmd\":\"vault.list\"}");
ufs_free(r);
ufs_call_async(h, "{\"id\":2,\"cmd\":\"sync.now\"}", on_done, ctx);       // ответ придёт в on_done
ufs_shutdown(h);
```

```text
> ufsd --data-dir D:/UFS-data --sync
< {"event":"ready","data":{"version":"0.1.0","protocol":1}}
> {"id":1,"cmd":"vault.list"}
< {"id":1,"ok":true,"result":[]}
```

Запросы в `ufsd` выполняются параллельно, поэтому ответы сопоставляйте по `id`. Процесс завершается,
когда закрыт stdin.

### Настройки запуска (`ufs_init`, ключи `ufsd`)

| Поле | По умолчанию | Смысл |
|---|---|---|
| `data_dir` | `%LOCALAPPDATA%\UFS`, `~/.local/share/UFS`, `~/Library/Application Support/UFS` | индексы, история версий, кэши |
| `secret_store` | `os` | `os`: на Windows файл `secrets.dpapi` (DPAPI), на macOS Связка ключей, на Linux `secrets.json` (600). `file`: всегда `secrets.json` |
| `device_name` | имя компьютера | как этот компьютер видят другие |
| `lang` | `ru` | язык текстов вопросов (`ru`, `en`) |
| `start_sync` | `false` | сразу запустить фоновую синхронизацию |
| `callback_owns_strings` | `false` | `true`: строки в обратных вызовах принадлежат получателю, освобождать через `ufs_free` (для сред с асинхронными обратными вызовами, например Dart) |

## Формат

```json
{"id": 7, "cmd": "folder.add", "args": {"vault": "…", "known": "desktop"}}
{"id": 7, "ok": true, "result": {"folder": "…", "name": "Рабочий стол", "local_path": "C:\\Users\\me\\Desktop"}}
{"id": 7, "ok": false, "error": {"code": "vault_locked", "message": "…"}}
{"event": "sync.finished", "vault": "…", "data": {"report": {…}}}
```

`id` — любое JSON-значение; оно возвращается без изменений. Идентификаторы хранилищ, папок,
вопросов и устройств — строки из 32 шестнадцатеричных символов.

## Описание хранилища (`storage`)

Пароли и токены из описания сохраняются только в защищённом хранилище секретов. В `vault.list`
они приходят замаскированными (`***`).

```jsonc
{"type": "local",  "path": "E:/UFS"}                                   // флешка, сетевая папка
{"type": "webdav", "url": "https://cloud.example.com/remote.php/dav/files/me/UFS",
                   "user": "me", "password": "app-password", "flavor": "nextcloud"} // generic | nextcloud | owncloud | mail_ru | yandex
{"type": "github", "owner": "me", "repo": "ufs-vault", "token": "github_pat_…",
                   "create_repo": true}                                // + branch, api, uploads, releases_after, packs_in_releases
{"type": "git",    "url": "https://gitlab.com/me/ufs-vault.git", "provider": "gitlab",
                   "auth": {"type": "password", "user": "oauth2", "password": "glpat-…"}}
                   // auth: none | password{user,password} | ssh_key{user,private_key,passphrase?} | ssh_agent{user}
                   // provider: gitlab | gitea | forgejo | gogs | bitbucket | git
{"type": "svn",    "url": "https://svn.example.com/repos/main/ufs", "user": "me", "password": "…"}
                   // + tools_dir (папка с svn/svnmucc), trust_unknown_ca
{"type": "yandex", "access_token": "…", "refresh_token": "…", "client_id": "…"}   // + root (по умолчанию app:/)
{"type": "gdrive", "access_token": "…", "refresh_token": "…", "client_id": "…", "client_secret": "…"} // + folder_name
{"type": "memory", "name": "test"}                                     // только для тестов и примеров
```

## Команды

### Общие

| Команда | Аргументы | Результат |
|---|---|---|
| `version` | — | `{version, protocol, format}` |
| `service.info` | — | `{data_dir, secret_store, sync_running}` |
| `settings.get` | — | настройки компьютера (см. ниже) |
| `settings.set` | любые поля настроек | новые настройки |
| `known_folders.list` | — | `[{known, name, path}]`: рабочий стол, документы, загрузки, изображения, музыка, видео |
| `storage.test` | `{storage}` | `{kind, location, has_vault, capacity}`: проверка доступа до создания |
| `oauth.start` | `{provider: "yandex"}` | `{device_code, user_code, verification_url, interval, expires_in}`: вход через браузер. Покажите пользователю `user_code` и откройте `verification_url`; пользователь вводит код и нажимает «Принять» (на любом устройстве) |
| `oauth.poll` | `{provider, device_code}` | `{status: "pending"}` или `{status: "done", storage}`: спрашивайте раз в `interval` секунд, пока не `done`; `storage` — готовое описание хранилища для `vault.create` / `vault.open` / `vault.set_storage`. Код живёт `expires_in` секунд |

Настройки: `lang`, `device_name`, `poll_fast_s` (10), `poll_normal_s` (30), `poll_slow_s` (300),
`fast_window_s` (300), `slow_after_s` (3600), `rescan_s` (600), `debounce_ms` (2000), `paused`.

### Хранилища (vault)

| Команда | Аргументы | Результат |
|---|---|---|
| `vault.create` | `{storage, name, password, device_name?}` | `{vault, recovery_phrase}`: **24 слова показать пользователю и попросить записать** |
| `vault.open` | `{storage, password \| recovery_phrase, device_name?}` | `{vault, name}`: подключить существующее хранилище (второй компьютер) |
| `vault.unlock` | `{vault, password \| recovery_phrase}` | — : если ключ на этом компьютере потерян |
| `vault.list` | — | `[{vault, name, kind, storage, open, open_error, folders, open_questions, syncing, progress, last_sync_ms, last_report, last_error, …}]`; `progress` — как в событии `sync.progress`, пока идёт синхронизация, иначе `null` |
| `vault.get` | `{vault}` | один элемент из `vault.list` |
| `vault.set_storage` | `{vault, storage}` | — : новые данные доступа (новый токен, пароль приложения, сервер переехал). Сохраняются, только если по ним открывается это же хранилище; иначе ошибка, старые остаются |
| `vault.forget` | `{vault}` | — : отключить этот компьютер (данные в облаке не трогаются) |
| `vault.change_password` | `{vault, new_password}` | — |
| `vault.renew_recovery` | `{vault}` | `{recovery_phrase}`: новая фраза, старая перестаёт работать |
| `vault.devices` | `{vault}` | `[{device, name, last_seen_ms, this_computer}]` |
| `vault.capacity` | `{vault}` | `{total, used, free, max_object, soft_limit, hard_limit, notes}` |

### Папки

| Команда | Аргументы | Результат |
|---|---|---|
| `folder.list` | `{vault}` | `[{id, name, known, local_path, state, settings, files, bytes, open_questions}]` |
| `folder.add` | `{vault, known? \| local_path?, name?, settings?}` | `{folder, name, local_path}` |
| `folder.connect` | `{vault, folder, local_path?, settings?}` | `{result: "connected"}` или `{result: "needs_answer", question, question_details}`, если локальная папка не пуста |
| `folder.disconnect` | `{vault, folder}` | — : перестать синхронизировать на этом компьютере (файлы остаются) |
| `folder.settings` | `{vault, folder, settings}` | — |
| `folder.pause` | `{vault, folder, paused}` | — |

`settings`: `direction` (`two_way` \| `upload_only` \| `download_only`), `ignore` (правила как в
.gitignore), `default_ignores`, `developer_ignores`, `max_file_size`, `exclude_shortcuts`.

### Синхронизация

| Команда | Аргументы | Результат |
|---|---|---|
| `sync.now` | `{vault?}` | `{"<vault>": {ok, report \| error}}` |
| `sync.start` / `sync.stop` | — | фоновая синхронизация: слежение за папками и опрос облака |
| `sync.status` | — | `{running, paused, vaults: [...]}` |

### Вопросы пользователю

UFS сам не решает конфликты. Все спорные случаи превращаются в вопросы с понятным объяснением и
вариантами ответа; до ответа обе версии файла сохраняются.

| Команда | Аргументы | Результат |
|---|---|---|
| `questions.list` | `{vault?}` | `[{id, vault, kind, title, explanation, choices: [{id, label, description}], data, …}]` |
| `questions.get` | `{vault, question}` | один вопрос |
| `questions.answer` | `{vault, question, choice, apply_to_similar?}` | отчёт о выполнении; если в этот момент идёт синхронизация, ответ записывается, `deferred: true`, и его выполнит следующий проход (он запускается сам сразу после текущего) |

Виды вопросов (`kind`) и варианты ответа:

| `kind` | Когда | Варианты |
|---|---|---|
| `file_conflict` | файл изменён на двух компьютерах | `keep_local`, `keep_remote`, `keep_both` |
| `mass_delete` | удалено много файлов сразу | на этом компьютере: `delete_everywhere`, `restore`; на другом: `delete_here`, `keep` |
| `first_connect` | папка подключается к непустой локальной папке | `merge`, `take_remote`, `take_local`, `cancel` |
| `bad_name` | имя файла недопустимо в этой ОС | `rename`, `skip` |

### История версий

| Команда | Аргументы | Результат |
|---|---|---|
| `history.list` | `{vault, folder?, path?}` | `[{id, folder, path, reason, time_ms, size}]` |
| `history.restore` | `{vault, id}` | `{path}` |
| `history.prune` | `{vault}` | `{removed}`: удалить версии старше срока хранения (30 дней). Фоновая синхронизация делает это сама раз в сутки |

## События

| `event` | `data` |
|---|---|
| `vault.opened`, `vault.removed` | — |
| `folders.changed` | — |
| `sync.running` | `{running}` |
| `sync.started` | — |
| `sync.progress` | `{phase, files_total, files_done, bytes_total, bytes_done, current?}`: ход прохода, не чаще ~3 раз в секунду. `phase`: `checking` (чтение изменений других компьютеров), `uploading`, `downloading`, `idle` (проход закончен). Доля этапа — `bytes_done / bytes_total` (или по файлам, если байтов нет); при отправке байты считаются по мере передачи по сети |
| `sync.finished` | `{report: {uploaded_files, uploaded_bytes, downloaded_files, downloaded_bytes, deleted_local, new_questions, errors, idle, …}}` |
| `sync.failed` | `{error: {code, message}}` |
| `questions.changed` | `{open}`: число открытых вопросов изменилось; клиент показывает уведомление |

## Коды ошибок

`bad_request`, `unknown_command`, `wrong_secret`, `vault_exists`, `no_vault`, `not_found`,
`vault_locked`, `vault_in_use`, `invalid_answer`, `storage_auth`, `storage_quota`,
`storage_rate_limit`, `storage_too_large`, `storage_conflict`, `storage_network`, `storage_error`,
`io_error`, `damaged`, `secret_store`, `internal`.

Сетевые ошибки (`storage_network`, `storage_rate_limit`, `storage_conflict`) временные: фоновая
синхронизация повторяет попытку сама, с паузами 15 с, 30 с, 1 мин … до 5 мин.

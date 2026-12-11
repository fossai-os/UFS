# ufs-sync — UFS для Python

Зашифрованная синхронизация папок через ваше собственное хранилище: GitHub, GitLab и другой git,
WebDAV (Nextcloud, ownCloud, Облако Mail.ru, Яндекс Диск), API Яндекс Диска, Google Drive, SVN,
флешка или сетевая папка. Пакет загружает ядро UFS (`ufs.dll` / `libufs.so` / `libufs.dylib`)
в ваш процесс через `ctypes`; зависимостей нет, нужен Python 3.9+.

## Установка

```bash
pip install ufs-sync          # пакет ufs-sync, модуль ufs
```

Нужна библиотека ядра. Возьмите её из релизов проекта или соберите сами:

```bash
cd core
cargo build --release -p ufs-ffi    # → target/release/ufs.dll | libufs.so | libufs.dylib
```

Где пакет ищет библиотеку (по порядку):

1. путь из переменной окружения `UFS_LIB`;
2. папка `ufs/native/` внутри установленного пакета (туда её кладут при сборке колеса);
3. системные пути поиска библиотек (рядом с `python.exe`, `PATH`, `LD_LIBRARY_PATH`…).

```python
import ufs
print(ufs.native_version())   # библиотека найдена
```

## Быстрый старт

```python
import ufs

with ufs.Client(start_sync=True) as u:
    u.on_event(lambda e: print("событие:", e.name, e.vault, e.data))

    st = ufs.storage.webdav("https://cloud.example.com/remote.php/dav/files/me/UFS",
                            "me", "app-password", flavor="nextcloud")
    print(u.test_storage(st))            # проверить доступ до создания

    v = u.create_vault(st, "Дом", "надёжный пароль")
    print("Запишите ключ восстановления (24 слова):", v["recovery_phrase"])

    desktop = u.add_known_folder(v["vault"], "desktop")   # desktop, documents, downloads, pictures, music, videos
    # своя папка: u.add_folder(v["vault"], "D:/Проекты", name="Проекты")
    u.sync_now(v["vault"])               # первая синхронизация сразу; дальше её ведёт фоновая
    input("Синхронизация работает. Enter — выход\n")
```

`Client(...)` принимает `data_dir`, `secret_store` (`os` | `file`), `device_name`, `lang` (`ru` | `en`),
`start_sync`, `on_event`. Пароли и токены из описания хранилища сохраняются только в защищённом
хранилище секретов системы.

Описания хранилищ (`ufs.storage`):

| Функция | Что получается |
|---|---|
| `local(path)` | `{type: local, path}` — флешка, сетевая папка |
| `webdav(url, user, password, flavor="generic")` | flavor: `generic`, `nextcloud`, `owncloud`, `mail_ru`, `yandex` |
| `github(owner, repo, token, create_repo=True)` | репозиторий GitHub |
| `git(url, user, password, provider="git")` | git по HTTPS с паролем или токеном; provider: `gitlab`, `gitea`, `forgejo`, `gogs`, `bitbucket`, `git` |
| `git_ssh(url, user, private_key_path, provider="git")` | git по SSH с ключом |
| `svn(url, user=None, password=None)` | Subversion |
| `yandex(access_token, refresh_token=None, client_id=None)` | API Яндекс Диска |
| `gdrive(...)` / `google_drive(...)` | Google Drive: `access_token`, `refresh_token`, `client_id`, `client_secret` |
| `memory(name)` | хранилище в памяти процесса — только для тестов и примеров |

## Второй компьютер

```python
import ufs

with ufs.Client(start_sync=True) as u:
    st = ufs.storage.webdav("https://cloud.example.com/remote.php/dav/files/me/UFS",
                            "me", "app-password", flavor="nextcloud")
    vault = u.open_vault(st, password="надёжный пароль")
    # или по ключу восстановления: u.open_vault(st, recovery_phrase="слово1 слово2 …")

    for f in u.folders(vault):
        question = u.connect_folder(vault, f["id"], local_path=f"D:/UFS/{f['name']}")
        if question:   # локальная папка не пуста — UFS спрашивает, как объединить
            q = next(x for x in u.questions(vault) if x["id"] == question)
            print(q["title"], q["explanation"], sep="\n")
            u.answer(vault, question, "merge")      # merge | take_remote | take_local | cancel
    u.sync_now(vault)
```

Если на этом компьютере потерян ключ хранилища (например, переустановили систему, а данные UFS
остались), откройте его снова: `u.unlock_vault(vault, password="…")` или `recovery_phrase="…"`.
В `open_vault` и `unlock_vault` нужно передать ровно одно из двух, иначе `ValueError`.

## Вопросы о конфликтах

UFS сам не решает конфликты: каждый спорный случай становится вопросом с объяснением и
вариантами ответа, а до ответа сохраняются обе версии файла.

```python
for q in u.questions():                    # все хранилища; или u.questions(vault)
    print(f"[{q['kind']}] {q['title']}\n{q['explanation']}")
    for c in q["choices"]:
        print(f"  {c['id']}: {c['label']} — {c['description']}")
    u.answer(q["vault"], q["id"], "keep_both", apply_to_similar=True)
```

Виды: `file_conflict` (`keep_local`, `keep_remote`, `keep_both`), `mass_delete`,
`first_connect`, `bad_name` — подробно в [docs/api.md](../../docs/api.md). О новых вопросах
сообщает событие `questions.changed`.

## История версий

Перед тем как заменить или удалить локальный файл, UFS сохраняет его прежнюю версию (30 дней).

```python
versions = u.history(vault, path="Отчёт.docx")      # или folder=…, или всё хранилище
for h in versions:
    print(h["id"], h["path"], h["reason"], h["time_ms"], h["size"])
path = u.restore(vault, versions[0]["id"])
print("Восстановлено в", path)   # если имя занято — рядом: «Отчёт (восстановлено …).docx»
```

## Новые данные доступа

Токен истёк, пароль приложения сменили, сервер переехал — передайте новое описание хранилища:

```python
u.set_storage(vault, ufs.storage.github("me", "ufs-vault", "github_pat_НОВЫЙ"))
```

Новые данные сохраняются, только если по ним открывается то же самое хранилище; иначе
`UfsError`, а старые данные остаются.

## Ошибки

Все ошибки ядра — исключение `ufs.UfsError` с полями `code` (стабильный код) и `message` (текст).

```python
try:
    u.open_vault(st, password="не тот")
except ufs.UfsError as e:
    if e.code == "wrong_secret":
        print("Неверный пароль")
    else:
        raise
```

Коды ядра: `bad_request`, `unknown_command`, `wrong_secret`, `vault_exists`, `no_vault`,
`not_found`, `vault_locked`, `vault_in_use`, `invalid_answer`, `storage_auth`, `storage_quota`,
`storage_rate_limit`, `storage_too_large`, `storage_conflict`, `storage_network`, `storage_error`,
`io_error`, `damaged`, `secret_store`, `internal` — значения в [docs/api.md](../../docs/api.md).
Коды самого пакета: `init_failed` (ядро не запустилось), `closed` (клиент уже закрыт).
Библиотека не найдена — `OSError`; неверные аргументы обёрток — `ValueError`.

## Потоки и события

- `Client` потокобезопасен. Все методы синхронные: блокируют вызывающий поток до ответа ядра.
- Долгую команду можно запустить без ожидания: `wait = u.call_in_background("sync.now", vault=v)`,
  потом `wait(30)` вернёт результат (или `TimeoutError`). В asyncio — `await asyncio.to_thread(u.sync_now, v)`.
- Обработчики событий вызываются **в фоновом потоке ядра UFS**, а не в вашем главном потоке:
  в GUI передавайте данные в свой поток (очередь, `root.after`, сигнал Qt). Исключения
  обработчиков перехватываются и не мешают другим обработчикам.
- `on_event(handler)` возвращает `handler` (можно использовать как декоратор),
  `remove_event_handler(handler)` отписывает его (`True`, если он был).
- Событие `ufs.Event`: `name` (`sync.finished`, `questions.changed`…), `vault`, `data`.
- `close()` (или выход из `with`) останавливает синхронизацию и освобождает ядро.

## Справочник методов

Любую команду из [docs/api.md](../../docs/api.md) можно вызвать напрямую:
`u.call("команда", аргумент=…)`; аргументы `None` не передаются.

| Метод `Client` | Команда |
|---|---|
| `version()` | `version` |
| `create_vault(storage, name, password, device_name=None)` → `{vault, recovery_phrase}` | `vault.create` |
| `open_vault(storage, password=None, recovery_phrase=None, device_name=None)` → id | `vault.open` |
| `unlock_vault(vault, password=None, recovery_phrase=None)` | `vault.unlock` |
| `vaults()` | `vault.list` |
| `get_vault(vault)` | `vault.get` |
| `set_storage(vault, storage)` | `vault.set_storage` |
| `forget_vault(vault)` | `vault.forget` |
| `change_password(vault, new_password)` | `vault.change_password` |
| `renew_recovery_phrase(vault)` → фраза | `vault.renew_recovery` |
| `devices(vault)` | `vault.devices` |
| `capacity(vault)` | `vault.capacity` |
| `test_storage(storage)` | `storage.test` |
| `known_folders()` | `known_folders.list` |
| `folders(vault)` | `folder.list` |
| `add_folder(vault, local_path=None, known=None, name=None, settings=None)` → id | `folder.add` |
| `add_known_folder(vault, known, name=None)` → id | `folder.add` |
| `connect_folder(vault, folder, local_path=None)` → id вопроса или `None` | `folder.connect` |
| `disconnect_folder(vault, folder)` | `folder.disconnect` |
| `pause_folder(vault, folder, paused=True)` | `folder.pause` |
| `set_folder_settings(vault, folder, settings)` | `folder.settings` |
| `sync_now(vault=None)` | `sync.now` |
| `start_sync()` / `stop_sync()` | `sync.start` / `sync.stop` |
| `sync_status()` | `sync.status` |
| `settings()` | `settings.get` |
| `set_settings(changes=None, **fields)` | `settings.set` |
| `questions(vault=None)` | `questions.list` |
| `answer(vault, question, choice, apply_to_similar=False)` | `questions.answer` |
| `history(vault, folder=None, path=None)` | `history.list` |
| `restore(vault, version_id)` → путь | `history.restore` |
| `call(cmd, **args)` / `call_in_background(cmd, **args)` | любая |

Тесты (нужна библиотека ядра):

```bash
UFS_LIB=/path/to/libufs.so python -m unittest discover -s tests
```

## English summary

`ufs-sync` (module `ufs`) embeds the UFS core library into a Python process via `ctypes`.
Set `UFS_LIB` or put `ufs.dll` / `libufs.so` / `libufs.dylib` into `ufs/native/` (build it with
`cargo build --release -p ufs-ffi`). `ufs.Client` is thread-safe and has one blocking method per
command of `docs/api.md` (`create_vault`, `open_vault`, `add_known_folder`, `connect_folder`,
`questions`/`answer`, `history`/`restore`, `set_storage`, …) plus the generic `call()` and
`call_in_background()`. `ufs.storage` builds storage descriptions. Errors raise `ufs.UfsError`
with a stable `.code`. Event handlers (`on_event` / `remove_event_handler`) run on a UFS
background thread.

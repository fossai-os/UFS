# UFS для C и C++

Зашифрованная синхронизация папок через ваше собственное хранилище: GitHub, GitLab и другой git,
WebDAV (Nextcloud, ownCloud, Облако Mail.ru, Яндекс Диск), API Яндекс Диска, Google Drive, SVN,
флешка или сетевая папка. Ядро UFS работает внутри вашего процесса.

* **C**: заголовок [`core/crates/ufs-ffi/include/ufs.h`](../../core/crates/ufs-ffi/include/ufs.h) — пять функций,
  запросы и ответы в виде JSON-текста (протокол — [docs/api.md](../../docs/api.md)).
* **C++17**: обёртка из одного заголовка [`include/ufs.hpp`](include/ufs.hpp) без внешних зависимостей:
  класс `ufs::Client` (RAII), типизированные методы для всех команд, исключение `ufs::Error` с кодом,
  описания хранилищ `ufs::storage::*` и маленькие помощники для JSON.

## Установка

Пакета нет: добавьте в проект два каталога заголовков и библиотеку ядра.

```
include:  core/crates/ufs-ffi/include   (ufs.h)
          sdk/cpp/include               (ufs.hpp)
link:     ufs.dll.lib + ufs.dll (Windows) | libufs.so (Linux) | libufs.dylib (macOS)
          или статически: ufs.lib | libufs.a
```

Библиотеку ядра возьмите из релизов проекта или соберите сами:

```
cd core
cargo build --release -p ufs-ffi     # → target/release/ufs.dll, ufs.dll.lib, libufs.so, libufs.dylib, ufs.lib, libufs.a
```

Во время работы динамическая библиотека должна лежать рядом с программой (Windows) или в путях
поиска (`LD_LIBRARY_PATH`, `DYLD_LIBRARY_PATH`, rpath). Переменная `UFS_LIB` для C++ не нужна:
библиотека подключается компоновщиком.

Сборка теста:

```
clang++ -std=c++17 -I core/crates/ufs-ffi/include -I sdk/cpp/include sdk/cpp/test/test.cpp ^
        core/target/release/ufs.dll.lib -o ufs-cpp-test.exe
g++ -std=c++17 -I core/crates/ufs-ffi/include -I sdk/cpp/include sdk/cpp/test/test.cpp \
    -L core/target/release -lufs -o ufs-cpp-test                # Linux
```

## Быстрый старт

```cpp
#include "ufs.hpp"
#include <iostream>

int main() {
    ufs::Client u(R"({"start_sync": true})");        // data_dir, secret_store, device_name, lang, start_sync
    u.on_event([](const std::string& e) {            // {"event":"sync.finished","vault":"…","data":{…}}
        std::cout << "событие: " << ufs::json_string(ufs::json_field(e, "event")) << "\n";
    });

    std::string st = ufs::storage::webdav("https://cloud.example.com/remote.php/dav/files/me/UFS",
                                          "me", "app-password", "nextcloud");
    std::cout << u.test_storage(st) << "\n";          // проверить доступ до создания

    std::string created = u.create_vault(st, "Дом", "надёжный пароль");
    std::string vault = ufs::json_string(ufs::json_field(created, "vault"));
    std::cout << "Запишите ключ восстановления (24 слова): "
              << ufs::json_string(ufs::json_field(created, "recovery_phrase")) << "\n";

    std::string desktop = u.add_known_folder(vault, "desktop");   // desktop, documents, downloads, pictures, music, videos
    // своя папка: u.add_folder(vault, "D:/Проекты", "Проекты");
    u.sync_now(vault);                                // первая синхронизация сразу; дальше её ведёт фоновая
    std::cin.get();
}
```

Методы принимают и возвращают JSON-текст (`result` из ответа). Разбирайте его любой библиотекой
(nlohmann::json, RapidJSON, QJsonDocument…) или помощниками из `ufs.hpp`:

| Помощник | Что делает |
|---|---|
| `json_quote(s)` | строка → строковый литерал JSON с кавычками |
| `json_field(obj, key)` | сырой JSON поля объекта или `""` |
| `json_string(json)` | строковый литерал JSON → строка (`""` для null и не строк) |
| `json_items(arr)` | сырые JSON-элементы массива |
| `unwrap_response(resp)` | конверт ответа → `result` или исключение `ufs::Error` |

Необязательные строковые аргументы методов: пустая строка значит «не передавать» (null в запрос
не попадает).

Описания хранилищ (`ufs::storage`, возвращают JSON-текст):

| Функция | Что получается |
|---|---|
| `local(path)` | `{type: local, path}` — флешка, сетевая папка |
| `webdav(url, user, password, flavor = "generic")` | flavor: `generic`, `nextcloud`, `owncloud`, `mail_ru`, `yandex` |
| `github(owner, repo, token, create_repo = true)` | репозиторий GitHub |
| `git(url, user, password_or_token, provider = "git")` | git по HTTPS; provider: `gitlab`, `gitea`, `forgejo`, `gogs`, `bitbucket`, `git` |
| `git_ssh(url, user, private_key_path, provider = "git")` | git по SSH с ключом |
| `svn(url, user = "", password = "")` | Subversion |
| `yandex(access_token, refresh_token = "", client_id = "")` | API Яндекс Диска |
| `gdrive(...)` / `google_drive(...)` | Google Drive: `access_token`, `refresh_token`, `client_id`, `client_secret` |
| `memory(name)` | хранилище в памяти процесса — только для тестов и примеров |

## Второй компьютер

```cpp
ufs::Client u(R"({"start_sync": true})");
std::string st = ufs::storage::webdav("https://cloud.example.com/remote.php/dav/files/me/UFS",
                                      "me", "app-password", "nextcloud");
std::string vault = u.open_vault(st, "надёжный пароль");
// или по ключу восстановления: u.open_vault_with_phrase(st, "слово1 слово2 …");

for (const std::string& f : ufs::json_items(u.folders(vault))) {
    std::string id = ufs::json_string(ufs::json_field(f, "id"));
    std::string name = ufs::json_string(ufs::json_field(f, "name"));
    std::string question = u.connect_folder(vault, id, "D:/" + name);
    if (!question.empty()) {
        // локальная папка не пуста: спросить пользователя (merge, take_remote, take_local, cancel)
        u.answer(vault, question, "merge");
    }
}
u.sync_now(vault);
```

Если ключ на этом компьютере потерян (переустановка системы, смена учётной записи), хранилище
остаётся в списке, но закрыто: `u.unlock_vault(vault, password)` или
`u.unlock_vault_with_phrase(vault, phrase)`.

## Вопросы о конфликтах

UFS сам не решает конфликты: спорные случаи становятся вопросами, обе версии файла сохраняются
до ответа. О новых вопросах сообщает событие `questions.changed`.

```cpp
for (const std::string& q : ufs::json_items(u.questions())) {
    std::cout << ufs::json_string(ufs::json_field(q, "title")) << "\n"
              << ufs::json_string(ufs::json_field(q, "explanation")) << "\n";
    for (const std::string& c : ufs::json_items(ufs::json_field(q, "choices")))
        std::cout << "  " << ufs::json_string(ufs::json_field(c, "id")) << ": "
                  << ufs::json_string(ufs::json_field(c, "label")) << "\n";
    u.answer(ufs::json_string(ufs::json_field(q, "vault")), ufs::json_string(ufs::json_field(q, "id")),
             "keep_both", /*apply_to_similar=*/false);
}
```

Виды (`kind`) и варианты: `file_conflict` → `keep_local`, `keep_remote`, `keep_both`; `mass_delete` →
`delete_everywhere`, `restore` / `delete_here`, `keep`; `first_connect` → `merge`, `take_remote`,
`take_local`, `cancel`; `bad_name` → `rename`, `skip`.

## История версий

Файлы, которые синхронизация заменила или удалила, хранятся 30 дней.

```cpp
for (const std::string& h : ufs::json_items(u.history(vault, folder, "отчёт.docx"))) {
    std::cout << ufs::json_field(h, "time_ms") << " " << ufs::json_string(ufs::json_field(h, "reason")) << "\n";
}
auto versions = ufs::json_items(u.history(vault));
if (!versions.empty()) {
    std::string path = u.restore(vault, std::stoll(ufs::json_field(versions[0], "id")));
    // если имя занято, файл восстанавливается рядом: «имя (восстановлено …).ext»
}
```

## Новые данные доступа

Токен истёк, пароль приложения сменился, сервер переехал:

```cpp
try {
    u.set_storage(vault, ufs::storage::github("me", "ufs-vault", "github_pat_new…"));
} catch (const ufs::Error& e) {
    // новые данные не открывают это же хранилище — остались старые
}
```

## Ошибки

Все неудачи — исключение `ufs::Error` (наследник `std::runtime_error`): `code()` — код,
`message()` / `what()` — текст. Коды протокола: `bad_request`, `unknown_command`, `wrong_secret`,
`vault_exists`, `no_vault`, `not_found`, `vault_locked`, `vault_in_use`, `invalid_answer`,
`storage_auth`, `storage_quota`, `storage_rate_limit`, `storage_too_large`, `storage_conflict`,
`storage_network`, `storage_error`, `io_error`, `damaged`, `secret_store`, `internal`
(описание — [docs/api.md](../../docs/api.md)). Свои коды обёртки: `init_failed` (не запустилось ядро,
например неверная конфигурация), `closed` (клиент закрыт), `internal` (испорченный ответ).

```cpp
try {
    u.open_vault(st, "неверный пароль");
} catch (const ufs::Error& e) {
    if (e.code() == "wrong_secret") { /* спросить пароль ещё раз */ }
}
```

`call()` и `call_async()` исключений по ответу не бросают: они возвращают полный конверт
`{"id","ok","result"|"error"}` как есть.

## Потоки и события

* Все методы `ufs::Client` можно вызывать из любых потоков; синхронные методы блокируют вызывающий
  поток до конца команды.
* Обработчики `on_event` вызываются в фоновых потоках UFS. Не держите их долго и передавайте работу
  в свой поток (очередь, `QMetaObject::invokeMethod`, `PostMessage`…). Исключения из обработчиков
  гасятся. `on_event` возвращает номер, `off_event(номер)` отписывает.
* Асинхронно: `request_async(cmd, args)` возвращает `std::future<std::string>` (результат или
  `ufs::Error` при `get()`); `call_async(json, done)` вызывает `done` с конвертом ответа в потоке UFS.
* Любая команда без отдельного метода: `u.request("questions.get", R"({"vault":"…","question":"…"})")`.
* `close()` (или деструктор) останавливает синхронизацию и закрывает хранилища; не вызывайте его из
  обработчика событий.

## Справочник методов

| Метод `ufs::Client` | Команда | Возвращает |
|---|---|---|
| `call(json)` / `call_async(json, done)` | любая | конверт ответа |
| `request(cmd, args = "{}")` / `request_async(...)` | любая | `result` / `std::future` |
| `create_vault(storage, name, password, device_name = "")` | `vault.create` | `{vault, recovery_phrase}` |
| `open_vault(storage, password, device_name = "")` | `vault.open` | id хранилища |
| `open_vault_with_phrase(storage, phrase, device_name = "")` | `vault.open` | id хранилища |
| `unlock_vault(vault, password)` / `unlock_vault_with_phrase(vault, phrase)` | `vault.unlock` | — |
| `vaults()` | `vault.list` | массив |
| `get_vault(vault)` | `vault.get` | объект |
| `set_storage(vault, storage)` | `vault.set_storage` | — |
| `forget_vault(vault)` | `vault.forget` | — |
| `change_password(vault, new_password)` | `vault.change_password` | — |
| `renew_recovery_phrase(vault)` | `vault.renew_recovery` | новая фраза |
| `devices(vault)` | `vault.devices` | массив |
| `capacity(vault)` | `vault.capacity` | объект |
| `test_storage(storage)` | `storage.test` | `{kind, location, has_vault, capacity}` |
| `known_folders()` | `known_folders.list` | массив |
| `folders(vault)` | `folder.list` | массив |
| `add_folder(vault, local_path, name = "", settings = "")` | `folder.add` | id папки |
| `add_known_folder(vault, known, name = "")` | `folder.add` | id папки |
| `connect_folder(vault, folder, local_path = "")` | `folder.connect` | id вопроса или `""` |
| `disconnect_folder(vault, folder)` | `folder.disconnect` | — |
| `pause_folder(vault, folder, paused)` | `folder.pause` | — |
| `set_folder_settings(vault, folder, settings)` | `folder.settings` | — |
| `sync_now(vault = "")` | `sync.now` | `{"<vault>": {ok, report \| error}}` |
| `start_sync()` / `stop_sync()` | `sync.start` / `sync.stop` | — |
| `sync_status()` | `sync.status` | объект |
| `settings()` / `set_settings(changes)` | `settings.get` / `settings.set` | настройки |
| `questions(vault = "")` | `questions.list` | массив |
| `answer(vault, question, choice, apply_to_similar = false)` | `questions.answer` | отчёт |
| `history(vault, folder = "", path = "")` | `history.list` | массив |
| `restore(vault, id)` | `history.restore` | путь восстановленного файла |
| `on_event(handler)` / `off_event(token)` | события | номер / `bool` |
| `close()` | — | — |

Свободные функции: `ufs::version()` — версия библиотеки ядра.

---

**English summary.** Header-only C++17 wrapper (`sdk/cpp/include/ufs.hpp`) over the UFS C ABI
(`ufs.h`), no external dependencies. `ufs::Client` keeps the raw `call` / `call_async` (full response
envelope) and adds `request(cmd, args_json)` returning the `result` JSON text and throwing
`ufs::Error` (with `code()`) on `ok:false`, `request_async` returning `std::future`, typed snake_case
methods for every command in docs/api.md (JSON strings in/out; empty optional strings are omitted),
`on_event` / `off_event`, storage builders in `ufs::storage`, and small JSON helpers (`json_quote`,
`json_field`, `json_string`, `json_items`). Event handlers run on UFS background threads.
Link against `ufs.dll.lib` / `libufs.so` / `libufs.dylib` built with `cargo build --release -p ufs-ffi`.

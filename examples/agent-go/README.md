# ufs-agent — UFS как служба

Пример готовой программы на [Go SDK](../../sdk/go). Синхронизация без входа пользователя в систему:
сервер, NAS, домашний компьютер, который работает круглые сутки. Одна программа и служба, и
командная строка для управления ею.

```
ufs-agent service install            # Windows: служба «UFS» (от администратора), данные в C:\ProgramData\UFS
sudo ufs-agent service install       # Linux: systemd, данные в /var/lib/ufs
ufs-agent service install --user     # Linux: служба пользователя; macOS: LaunchAgent

ufs-agent --data-dir C:\ProgramData\UFS create --storage local:\\NAS\ufs --name "Дом"
ufs-agent --data-dir C:\ProgramData\UFS add-folder VAULT D:\Shared --name Shared
ufs-agent --data-dir C:\ProgramData\UFS status
```

Без установки службы: `ufs-agent run` запускает UFS в этом окне, Ctrl+C останавливает.

| Команда | Что делает |
|---|---|
| `status` / `vaults` | хранилища и их состояние |
| `create --storage S --name N` | создать хранилище (пароль спросит скрыто или возьмёт из `UFS_PASSWORD`) |
| `open --storage S [--recovery-phrase]` | подключить существующее хранилище |
| `unlock VAULT` | ввести пароль, если сохранённый ключ потерян |
| `folders VAULT`, `add-folder VAULT PATH`, `connect VAULT FOLDER PATH` | папки |
| `sync [VAULT]` | синхронизировать сейчас |
| `questions`, `answer VAULT QUESTION CHOICE [--all]` | вопросы о конфликтах |
| `events` | события в реальном времени |
| `call CMD [JSON]` | любая команда из [docs/api.md](../../docs/api.md) |

Значение `--storage`: JSON-описание, `@файл.json`, `local:ПУТЬ` или `yandex` (вход в Яндекс.Диск:
ufs-agent покажет код, его вводят на странице Яндекса с любого устройства — удобно для сервера без
браузера).

## Как устроено управление

Запущенный агент слушает только `127.0.0.1` на случайном порту. Адрес и случайный токен
он записывает в `<data_dir>/agent.json` с правами только для владельца. Команды
(`POST /v1/call`) и поток событий (`GET /v1/events`, server-sent events) принимаются только
с этим токеном. Тем же каналом может пользоваться любая программа.

Библиотека ядра (`ufs.dll` / `libufs.so` / `libufs.dylib`) должна лежать рядом с `ufs-agent`
или задаваться переменной `UFS_LIB`. Сборка: `CGO_ENABLED=0 go build` (компилятор C не нужен).

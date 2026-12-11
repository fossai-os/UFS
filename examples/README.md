# Примеры: готовые программы на UFS

UFS — это прежде всего библиотека (ядро на Rust) и обёртки для девяти языков ([sdk/](../sdk/README.md)).
Здесь лежат три программы, построенные на этих обёртках. Ими можно пользоваться как обычными
программами, а можно читать как образец: как встроить UFS в своё приложение, службу или утилиту.

| Пример | На чём | Что показывает |
|---|---|---|
| [desktop](desktop/README.md) — программа для рабочего стола | [C# SDK](../sdk/csharp) + Avalonia | мастер подключения, значок в трее, вопросы о конфликтах, история версий, настройки |
| [agent-go](agent-go/README.md) — служба `ufs-agent` | [Go SDK](../sdk/go) | синхронизация без входа пользователя (служба Windows, systemd, launchd), управление по HTTP на 127.0.0.1 |
| [cli-python](cli-python/README.md) — командная строка `ufs` | [Python SDK](../sdk/python) | все команды, ответы на вопросы, консольный интерфейс; работает через службу или со своим ядром |

| Программа для рабочего стола | Консольный интерфейс |
|---|---|
| ![](../docs/images/desktop-main.ru.png) | ![](../docs/images/tui.ru.png) |

Как пользоваться программами — в [пошаговой инструкции](../docs/guide.md).

---

*Examples: ready-to-use programs built on the UFS SDKs — a desktop app (C# + Avalonia), a service
(`ufs-agent`, Go) and a command line with a console UI (`ufs`, Python). Use them as they are or as a
reference for embedding UFS. See the [guide](../docs/guide.en.md).*

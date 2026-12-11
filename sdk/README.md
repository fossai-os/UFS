# UFS SDK

Обёртки над ядром UFS для девяти языков. Все они загружают библиотеку ядра (C ABI,
[`core/crates/ufs-ffi/include/ufs.h`](../core/crates/ufs-ffi/include/ufs.h)) и говорят на одном JSON-протоколе
[`docs/api.md`](../docs/api.md). У всех один и тот же набор методов: хранилища, папки,
синхронизация, вопросы о конфликтах, история версий, настройки, события — плюс общий `call` для
любой команды и помощники для описания хранилищ.

📖 **Как встроить UFS в свою программу — [docs/sdk.md](../docs/sdk.md)** (жизненный цикл, события и
потоки, вопросы, ошибки, таблица методов по языкам). Готовые программы на этих SDK —
[examples/](../examples/README.md).

| SDK | Язык | Подключение к ядру | Документация | Статус |
|---|---|---|---|---|
| [`csharp/`](csharp) | C# / .NET 8+ | P/Invoke | [README](csharp/README.md) | тесты проходят |
| [`python/`](python) | Python 3.9+ | ctypes | [README](python/README.md) | тесты проходят |
| [`go/`](go) | Go 1.25+ | purego (без cgo и компилятора C) | [README](go/README.md) | тесты проходят |
| [`java/`](java) | Java 21+ | JNA | [README](java/README.md) | тесты проходят |
| [`kotlin/`](kotlin) | Kotlin (JVM, Android) | Java SDK + корутины и Flow | [README](kotlin/README.md) | тесты проходят |
| [`node/`](node) | Node.js 18+ / TypeScript | koffi | [README](node/README.md) | тесты проходят |
| [`dart/`](dart) | Dart 3 / Flutter | dart:ffi | [README](dart/README.md) | тесты проходят |
| [`cpp/`](cpp) | C / C++17 | заголовки `ufs.h` + `ufs.hpp` | [README](cpp/README.md) | тест проходит |
| [`swift/`](swift) | Swift (macOS, iOS) | Swift Package + module map | [README](swift/README.md) | написан, не собирался на Mac |

Тесты каждого SDK проверяют один и тот же сценарий на двух-трёх «компьютерах» внутри процесса:
создание хранилища, передача файла, неверный пароль, подключение по фразе восстановления,
конфликт и ответ на вопрос, история версий и восстановление, новые данные доступа, новая фраза
восстановления, события и отписка от них.

## Где взять библиотеку ядра

```
cd core
cargo build --release -p ufs-ffi
```

Результат: `target/release/ufs.dll` (Windows), `libufs.so` (Linux), `libufs.dylib` (macOS);
статическая версия — `ufs.lib` / `libufs.a`. SDK ищут её по переменной окружения `UFS_LIB`,
затем рядом с программой или в папке `native/` пакета, затем в системных путях.

## Запуск тестов (Windows)

```
set UFS_LIB=…\target\debug\ufs.dll
cd sdk\csharp && dotnet test Ufs.slnx
cd sdk\python && python -m unittest discover -s tests
cd sdk\go     && go test ./...
cd sdk\java   && gradle test
cd sdk\kotlin && gradle test
cd sdk\node   && npm install && npm test
cd sdk\dart   && dart pub get && dart test
```

C++ и Swift — см. их README.

---

*English: SDKs for nine languages with the same set of methods over the UFS C ABI and JSON protocol.
How to embed UFS: [docs/sdk.md](../docs/sdk.md) (English summary at the end); every SDK README ends
with an English summary.*

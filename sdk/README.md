# UFS SDK

Обёртки над ядром UFS для разных языков. Все они загружают библиотеку ядра (C ABI,
[`core/crates/ufs-ffi/include/ufs.h`](../core/crates/ufs-ffi/include/ufs.h)) и говорят на одном JSON-протоколе:
[`docs/api.md`](../docs/api.md). Любую команду из справочника можно вызвать через общий метод `call`.
Для частых действий есть удобные методы, для описания хранилищ — вспомогательные функции.

| Папка | Язык | Подключение к ядру | Статус |
|---|---|---|---|
| `csharp/` | C# / .NET 8+ | P/Invoke | тесты проходят |
| `python/` | Python 3.9+ | ctypes | тесты проходят |
| `go/` | Go 1.22+ | purego (без cgo и компилятора C) | тесты проходят |
| `java/` | Java 21+ | JNA | тесты проходят |
| `kotlin/` | Kotlin (JVM, Android) | Java SDK + корутины и Flow | тесты проходят |
| `node/` | Node.js 18+ / TypeScript | koffi | тесты проходят |
| `dart/` | Dart 3 / Flutter | dart:ffi | тесты проходят |
| `cpp/` | C / C++17 | заголовки `ufs.h` + `ufs.hpp` | тест проходит |
| `swift/` | Swift (macOS, iOS) | Swift Package + module map | написан, не собирался на Mac |

Тесты каждого SDK проверяют один и тот же сценарий на двух «компьютерах» внутри процесса:
создание хранилища, передачу файла, неверный пароль, конфликт, ответ на вопрос и события.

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

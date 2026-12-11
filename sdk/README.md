# UFS SDK

Обёртки над ядром UFS для разных языков. Все они говорят на одном протоколе — см. [`docs/api.md`](../docs/api.md):
загружают библиотеку `ufs` (C ABI, `core/crates/ufs-ffi/include/ufs.h`) и обмениваются JSON.

| Папка | Язык | Как подключается к ядру |
|---|---|---|
| `csharp/` | C# / .NET 8+ | P/Invoke к `ufs.dll` / `libufs.so` / `libufs.dylib` |
| `go/` | Go | cgo |
| `python/` | Python 3.9+ | ctypes |
| `java/` | Java 21+ | Foreign Function & Memory API (Panama) |

Библиотеку ядра собирают так:

```
cd core
cargo build --release -p ufs-ffi
```

Готовый файл: `target/release/ufs.dll` (Windows), `libufs.so` (Linux), `libufs.dylib` (macOS).
Путь к нему можно задать переменной окружения `UFS_LIB`.

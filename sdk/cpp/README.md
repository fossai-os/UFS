# UFS для C и C++

* **C**: заголовок [`core/crates/ufs-ffi/include/ufs.h`](../../core/crates/ufs-ffi/include/ufs.h) и библиотека
  `ufs.dll` + `ufs.dll.lib` (Windows), `libufs.so` (Linux), `libufs.dylib` (macOS). Есть и статическая версия: `ufs.lib` / `libufs.a`.
* **C++17**: обёртка из одного заголовка [`include/ufs.hpp`](include/ufs.hpp): класс `ufs::Client` с RAII,
  обработчики событий и асинхронные вызовы через `std::function`.

JSON можно разбирать любой библиотекой. Список команд — в [docs/api.md](../../docs/api.md).

Сборка теста (Windows, clang):

```
cd core && cargo build --release -p ufs-ffi
clang++ -std=c++17 -I core/crates/ufs-ffi/include -I sdk/cpp/include sdk/cpp/test/test.cpp ^
        core/target/release/ufs.dll.lib -o ufs-cpp-test.exe
```

Linux: `g++ -std=c++17 … test.cpp -L core/target/release -lufs -o ufs-cpp-test`.

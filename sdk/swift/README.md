# UFS для Swift (macOS, iOS)

Пакет Swift Package Manager поверх C-интерфейса ядра.

```
cd core && cargo build --release -p ufs-ffi          # libufs.dylib и libufs.a
cd ../sdk/swift && swift test -Xlinker -L../../core/target/release
```

Для iOS ядро собирается как статическая библиотека (`cargo build --target aarch64-apple-ios -p ufs-ffi`)
и подключается в XCFramework. Пример использования — в начале `Sources/Ufs/Ufs.swift`.

> Статус: пакет написан, но ещё не собирался на Mac. Проверка — в вехе В8.

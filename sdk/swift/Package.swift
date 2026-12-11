// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "Ufs",
    platforms: [.macOS(.v12), .iOS(.v15)],
    products: [.library(name: "Ufs", targets: ["Ufs"])],
    targets: [
        // The UFS core library (libufs.dylib / libufs.a / ufs.dll) must be on the linker path:
        // swift build -Xlinker -L/path/to/core/target/release
        .systemLibrary(name: "CUfs", path: "Sources/CUfs"),
        .target(name: "Ufs", dependencies: ["CUfs"]),
        .testTarget(name: "UfsTests", dependencies: ["Ufs"]),
    ]
)

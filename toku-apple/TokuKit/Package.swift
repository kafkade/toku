// swift-tools-version: 5.10
import PackageDescription

// The Rust core is consumed as an XCFramework (iOS device, iOS simulator, macOS) built
// with SQLCipher on Apple's CommonCrypto. Build it first:
//   ../build-xcframework.sh
let package = Package(
    name: "TokuKit",
    platforms: [.macOS("26.0"), .iOS("26.0")],
    products: [
        .library(name: "TokuKit", targets: ["TokuKit"]),
        .library(name: "TokuKitUI", targets: ["TokuKitUI"]),
    ],
    // The binding proof for kafkade-core spec 002 only. Never merged.
    dependencies: [
        .package(url: "https://github.com/kafkade/kafkade-core", branch: "proof/kafkadekit-types"),
    ],
    targets: [
        .binaryTarget(
            name: "CTokuFFI",
            path: "../build/TokuFFI.xcframework"
        ),
        .target(
            name: "TokuKit",
            dependencies: ["CTokuFFI", .product(name: "KafkadeProof", package: "kafkade-core")],
            path: "Sources/TokuKit",
            linkerSettings: [
                // SQLCipher's CommonCrypto backend and the Rust core's keychain access.
                .linkedFramework("Security"),
                .linkedFramework("CoreFoundation"),
            ]
        ),
        .target(
            name: "TokuKitUI",
            dependencies: ["TokuKit"],
            path: "Sources/TokuKitUI"
        ),
        .testTarget(
            name: "TokuKitTests",
            dependencies: ["TokuKit", "CTokuFFI", .product(name: "KafkadeProof", package: "kafkade-core")],
            path: "Tests/TokuKitTests"
        ),
    ]
)

// swift-tools-version: 6.0
//
// Link-and-run smoke test for the toku-ffi XCFramework (SQLCipher via
// CommonCrypto). Build the framework first: ../build-xcframework.sh
//
//   swift test                                             # macOS
//   xcodebuild test -scheme FFISmoke \
//     -destination 'platform=iOS Simulator,name=iPhone 17 Pro'   # iOS Simulator
import PackageDescription

let package = Package(
    name: "FFISmoke",
    platforms: [.iOS("26.0"), .macOS("26.0")],
    targets: [
        .binaryTarget(name: "CTokuFFI", path: "../build/TokuFFI.xcframework"),
        .testTarget(
            name: "FFISmokeTests",
            dependencies: ["CTokuFFI"],
            linkerSettings: [
                .linkedFramework("Security"),
                .linkedFramework("CoreFoundation"),
            ]
        ),
    ]
)

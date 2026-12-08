// swift-tools-version: 5.10
import PackageDescription

let package = Package(
    name: "BetterIndexApp",
    platforms: [
        .macOS(.v14)
    ],
    products: [
        .executable(name: "BetterIndexApp", targets: ["BetterIndexApp"])
    ],
    targets: [
        .executableTarget(
            name: "BetterIndexApp",
            path: "Sources/BetterIndexApp",
            linkerSettings: [
                .linkedFramework("Carbon"),
                .linkedFramework("Quartz"),
                .linkedFramework("AppKit")
            ]
        )
    ]
)

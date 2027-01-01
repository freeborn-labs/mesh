// swift-tools-version:5.9

import PackageDescription

let package = Package(
    name: "tauri-plugin-weave-vpn",
    platforms: [
        .iOS(.v15),
    ],
    products: [
        .library(
            name: "tauri-plugin-weave-vpn",
            type: .static,
            targets: ["tauri-plugin-weave-vpn"]
        ),
    ],
    dependencies: [
        .package(name: "Tauri", path: "../.tauri/tauri-api"),
    ],
    targets: [
        .target(
            name: "tauri-plugin-weave-vpn",
            dependencies: [
                .byName(name: "Tauri"),
            ],
            path: "Sources"
        ),
    ]
)

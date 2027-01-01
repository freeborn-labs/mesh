// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "FreebornMesh",
    platforms: [
        .iOS(.v16)
    ],
    products: [
        .library(
            name: "FreebornMesh",
            targets: ["FreebornMesh"]
        )
    ],
    targets: [
        .target(
            name: "FreebornMesh",
            path: "FreebornMesh",
            exclude: [
                "Direct",
                "Info.plist",
                "FreebornMesh.entitlements"
            ]
        )
    ]
)

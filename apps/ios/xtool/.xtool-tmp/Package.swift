// swift-tools-version: 6.0
import PackageDescription
let package = Package(
    name: "FreebornMesh-Builder",
    platforms: [
        .iOS("16.0"),
    ],
    dependencies: [
        .package(name: "RootPackage", path: "../.."),
    ],
    targets: [
        .executableTarget(
    name: "FreebornMesh-App",
    dependencies: [
        .product(name: "FreebornMesh", package: "RootPackage"),
    ],
    linkerSettings: [
    .unsafeFlags([
        "-Xlinker", "-rpath", "-Xlinker", "@executable_path/Frameworks",
    ]),
]
)
    ]
)

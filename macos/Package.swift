// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "LATO",
    platforms: [
        .macOS(.v14),
    ],
    products: [
        .library(name: "LATOCore", targets: ["LATOCore"]),
        .executable(name: "LATO", targets: ["LATOApp"]),
    ],
    targets: [
        .target(
            name: "LATOCore",
            path: "LATO",
            exclude: [
                "App/LATOApp.swift",
                "MenuBar",
                "Views",
                "ViewModels",
                "Resources",
            ],
            sources: [
                "App/AppNavigation.swift",
                "IPC",
                "Services",
            ]
        ),
        .executableTarget(
            name: "LATOApp",
            dependencies: ["LATOCore"],
            path: "LATO",
            exclude: [
                "App/AppNavigation.swift",
                "IPC",
                "Services",
                "Resources",
            ],
            sources: [
                "App/LATOApp.swift",
                "MenuBar",
                "Views",
                "ViewModels",
            ]
        ),
        .testTarget(
            name: "LATOTests",
            dependencies: ["LATOCore"],
            path: "LATOTests"
        ),
    ],
    swiftLanguageModes: [.v6]
)

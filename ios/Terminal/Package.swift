// swift-tools-version: 6.2
// iPhone のアプリでターミナルを描く部品。SwiftTerm(MIT)のソースは scripts/swiftterm.sh が SwiftTerm/ に置く(git には入れない)。
import PackageDescription

let package = Package(
    name: "Terminal",
    platforms: [.macOS("26.0"), .iOS("26.0")],
    products: [.library(name: "SwiftTerm", targets: ["SwiftTerm"])],
    targets: [
        .target(
            name: "SwiftTerm",
            path: ".",
            exclude: [
                "Tests",
                "SwiftTerm/LICENSE",
                "SwiftTerm/Sources/SwiftTerm/Documentation.docc",
                "SwiftTerm/Sources/SwiftTerm/Mac/README.md",
                "SwiftTerm/Sources/SwiftTerm/Apple/Metal/Shaders.metal",
            ],
            sources: ["SwiftTerm/Sources/SwiftTerm", "Generated"]
        ),
        .testTarget(name: "TerminalTests", dependencies: ["SwiftTerm"], path: "Tests"),
    ],
    swiftLanguageModes: [.v6]
)

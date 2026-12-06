// swift-tools-version: 6.2
// garenne の画面(試作)。libghostty(GhosttyKit)でターミナルを1枚出し、PTY の持ち手につなぐ。
// GhosttyKit は scripts/ghosttykit.sh で app/Frameworks に置く。
import PackageDescription

let package = Package(
    name: "Garenne",
    platforms: [.macOS("26.0")],
    targets: [
        .binaryTarget(name: "GhosttyKit", path: "Frameworks/GhosttyKit.xcframework"),
        .executableTarget(
            name: "Garenne",
            dependencies: ["GhosttyKit"],
            // libghostty の C の呼び返しを多く扱うので、試作では Swift 5 の言語モードにする
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [
                // libghostty の静的ライブラリが使うもの(Ghostty の macOS アプリと同じ)
                .linkedFramework("Carbon"),
                .linkedLibrary("c++"),
            ]
        ),
    ]
)

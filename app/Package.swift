// swift-tools-version: 6.2
// garenne の画面(試作)。libghostty(GhosttyKit)でターミナルを1枚出し、PTY の持ち手につなぐ。
// GhosttyKit は scripts/ghosttykit.sh で app/Frameworks に置く。
import PackageDescription

let package = Package(
    name: "Garenne",
    platforms: [.macOS("26.0")],
    // アプリには繋がず、scripts/verify.sh app が、試しのアプリにだけ読み込ませる
    products: [.library(name: "hush", type: .dynamic, targets: ["Hush"])],
    targets: [
        .binaryTarget(name: "GhosttyKit", path: "Frameworks/GhosttyKit.xcframework"),
        // 画面のうち、ウィンドウに触らずに決まるところ(判定・文の組み立て)。swift test で確かめる
        .target(name: "GarenneLogic"),
        .testTarget(name: "GarenneLogicTests", dependencies: ["GarenneLogic"]),
        // 自分の窓を画像にする部品。garenne のことは知らない。中身はデバッグのビルドにだけ入る
        .target(name: "WindowShot"),
        // 試しのアプリを、人の画面の裏だけで動かす部品。中身はデバッグのビルドにだけ入る
        .target(name: "Backstage"),
        // 裏にいるかを、外から見張る道具(scripts/verify.sh app が使う)
        .executableTarget(name: "trialwatch"),
        // 試しのアプリに、macOS の警告音を鳴らさせない部品
        .target(name: "Hush", linkerSettings: [.linkedFramework("AudioToolbox")]),
        // Hush の試験が動かす、警告音の鳴ることだけをするもの
        .executableTarget(name: "hushcheck", dependencies: ["Backstage"]),
        .testTarget(name: "WindowShotTests", dependencies: ["WindowShot", "Backstage", "hushcheck"]),
        // 画面と組になっている本体を探す部品。ウィンドウには触らない
        .target(name: "Packaging"),
        .testTarget(name: "PackagingTests", dependencies: ["Packaging"]),
        // 下のバーに、どの利用枠を並べるかを決める部品。ウィンドウには触らない
        .target(name: "UsageBar"),
        .testTarget(name: "UsageBarTests", dependencies: ["UsageBar"]),
        .executableTarget(
            name: "Garenne",
            dependencies: ["GhosttyKit", "GarenneLogic", "WindowShot", "Backstage", "Packaging", "UsageBar"],
            // libghostty の C の呼び返しを多く扱うので、試作では Swift 5 の言語モードにする
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [
                // libghostty の静的ライブラリが使うもの(Ghostty の macOS アプリと同じ)
                .linkedFramework("Carbon"),
                .linkedLibrary("c++"),
                // Ghostty の中のクラッシュ報告の部品(breakpad)は、アプリが立てた子が落ちた知らせも受け取り、libsystem がこの関数を
                // 名前で探して呼ぶ。コードからは呼ばないので、release のビルドでは使われていないものとして消え、見つからないと
                // libsystem がアプリごと exit(1) で終わらせる。消さずに残す
                .unsafeFlags(["-Xlinker", "-u", "-Xlinker", "_catch_exception_raise"]),
            ]
        ),
    ]
)

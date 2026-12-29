// swift-tools-version: 6.2
// iPhone のアプリの、画面を持たないところ(つなぎ・登録・やり取りの型)。
// アプリは Sources/GarenneKit をそのまま一緒に組み立てる。ここは、シミュレーター無しで Mac の上で試験するためのもの
// (`swift test --package-path ios/Kit`)。
import PackageDescription

let package = Package(
    name: "GarenneKit",
    platforms: [.macOS("26.0"), .iOS("26.0")],
    targets: [
        .target(name: "GarenneKit"),
        .testTarget(name: "GarenneKitTests", dependencies: ["GarenneKit"]),
    ]
)

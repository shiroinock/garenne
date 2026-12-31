#if DEBUG
import Foundation
import Testing

/// 試しのアプリが、macOS の警告音を鳴らさないか。どれも、音のサーバーに届かない箱(sandbox-exec)の中で動かすので、
/// 止める部品が壊れていても、人の Mac では鳴らない
struct HushTests {
    private final class Here {}
    private static let box = """
    (version 1)(allow default)
    (deny mach-lookup (global-name "com.apple.audio.SystemSoundServer-OSX") (global-name-regex #"^com\\.apple\\.audio\\."))
    """
    private static let root = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../..").standardizedFileURL

    /// `hushcheck` に `what` をさせ、出たものを返す。`trial` なら、試しのアプリと同じ印を付ける
    private func check(_ what: String, trial: Bool, hush: Bool = true, exit: Int32 = 0) throws -> String {
        // 試験の束と同じフォルダに、ビルドしたものが並ぶ
        let bin = Bundle(for: Here.self).bundleURL.deletingLastPathComponent()
        let p = Process(), out = Pipe()
        p.executableURL = URL(filePath: "/usr/bin/sandbox-exec")
        // 途中のコマンド(sandbox-exec・env)は DYLD_ で始まる変数を受け継がないので、最後の env で付ける
        let load = hush ? ["DYLD_INSERT_LIBRARIES=\(bin.appending(path: "libhush.dylib").path())"] : []
        p.arguments = ["-p", Self.box, "/usr/bin/env"] + load + [bin.appending(path: "hushcheck").path(), what]
        p.environment = ["GARENNE_HUSH_CHECK": "boxed", "HOME": NSHomeDirectory()].merging(trial ? ["GARENNE_SELFTEST": "x"] : [:]) { $1 }
        p.standardOutput = out
        p.standardError = out
        try p.run()
        let text = String(decoding: out.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        p.waitUntilExit()
        #expect(p.terminationStatus == exit, "\(text)")
        return text
    }

    private func stops(_ text: String) -> [Substring] { text.split(separator: "\n").filter { $0.hasPrefix("BACKSTAGE 止めた 音 ") } }

    @Test func a_test_app_never_plays_the_alert_sound() throws {
        for what in ["beep", "key", "app", "menu"] {
            let text = try check(what, trial: true)
            #expect(text.contains("裏=true 止める部品=true"), "\(text)")
            #expect(stops(text).count == 1, "\(what): \(text)")
        }
        // 部品が無ければ、試しのアプリは、窓を作る前に終わる
        #expect(try check("need", trial: true, hush: false, exit: 1).contains("音を止める部品が無いので動かさない"))
        #expect(try check("need", trial: true).contains("動き続けた"))
        let app = try String(contentsOf: Self.root.appending(path: "Sources/Garenne/GarenneApp.swift"), encoding: .utf8)
        #expect(app.contains("Backstage.enter()\n        Backstage.needHush()"))
        let script = try String(contentsOf: Self.root.appending(path: "../scripts/verify.sh"), encoding: .utf8)
        #expect(script.contains("DYLD_INSERT_LIBRARIES=") && script.contains("libhush.dylib"))
    }

    @Test func an_unhandled_key_in_a_test_app_is_recorded() throws {
        // どこから鳴ったかも残る
        for (what, from) in [("key", "-[NSWindow keyDown:]"), ("app", "-[NSApplication(NSEventRouting) sendEvent:]"), ("menu", "performKeyEquivalent")] {
            let text = try check(what, trial: true)
            #expect(stops(text).contains { $0.contains(from) }, "\(what): \(text)")
        }
    }

    @Test func the_real_app_still_beeps() throws {
        // 試しの印が無ければ、Backstage は音に触らない(音を出す関数まで届く。ここでは、届いたことを部品で数える)
        for what in ["beep", "key", "app", "menu"] {
            let text = try check(what, trial: false)
            #expect(text.contains("裏=false") && stops(text).count == 1, "\(what): \(text)")
        }
        // 人が動かすものは、部品が無くても終わらない
        #expect(try check("need", trial: false, hush: false).contains("動き続けた"))
        // 人が使うアプリには、部品を繋がず、入れない
        let package = try String(contentsOf: Self.root.appending(path: "Package.swift"), encoding: .utf8)
        let app = try #require(package.firstMatch(of: /\.executableTarget\(\s*name: "Garenne",\s*dependencies: \[([^\]]*)\]/), "アプリの依存が読めない")
        #expect(app.1.contains("Backstage") && !app.1.contains("Hush"), "\(app.1)")
        let bundle = try String(contentsOf: Self.root.appending(path: "../scripts/app-bundle.sh"), encoding: .utf8)
        #expect(!bundle.contains("libhush"))
    }
}
#endif

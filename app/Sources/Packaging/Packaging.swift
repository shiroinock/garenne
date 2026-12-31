import CryptoKit
import Foundation

/// 配布版(GitHub のリリース)の画面と組になっている本体を探す。ウィンドウにもアプリの状態にも触らない。
///
/// 手元で包んだものは、本体の場所が Info.plist に書いてある。配布版には書いていないので、次の順に見る。
/// 1. アプリと同じフォルダの `core`(ダウンロードして展開したまま使うとき)
/// 2. `<データの置き場>/apps/<版の印>/core`(`~/Applications` などに入れたとき。scripts/app-swap.sh が置く)
public enum Packaging {
    /// 版の印。`<CFBundleVersion>-<Info.plist と実行ファイルの SHA-256 の頭 6 文字>`。scripts/app-swap.sh の key_of と同じもの
    public static func key(build: String, infoPlist: Data, executable: Data) -> String? {
        guard !build.isEmpty, build.allSatisfy({ $0.isASCII && ($0.isNumber || $0 == ".") }) else { return nil }
        var sum = SHA256()
        sum.update(data: infoPlist)
        sum.update(data: executable)
        return build + "-" + sum.finalize().map { String(format: "%02x", $0) }.joined().prefix(6)
    }

    /// 本体のデータの置き場(crates/garenne の決まりと、scripts/app-swap.sh の data と同じ)。`home` は、`HOME` が無いときのホーム
    /// (絶対でない XDG_DATA_HOME は、本体と同じに使わない。NSHomeDirectory は `HOME` を見ないので、台本や本体と食い違わないように、先に `HOME` を見る)
    public static func dataFolder(env: [String: String], home: String) -> String {
        if let d = env["GARENNE_DATA_DIR"], !d.isEmpty { return d.hasPrefix("/") ? d : FileManager.default.currentDirectoryPath + "/" + d }
        if let d = env["XDG_DATA_HOME"], d.hasPrefix("/") { return d + "/garenne" }
        return (env["HOME"].flatMap { $0.isEmpty ? nil : $0 } ?? home) + "/.local/share/garenne"
    }

    /// 本体のフォルダの候補(先に見る順)
    public static func cores(app: URL, key: String?, data: String) -> [URL] {
        guard app.pathExtension == "app" else { return [] }
        let beside = app.standardizedFileURL.deletingLastPathComponent().appendingPathComponent("core")
        return [beside] + (key.map { [URL(fileURLWithPath: data).appendingPathComponent("apps/\($0)/core")] } ?? [])
    }

    /// `core` の本体が、版 `build` のものか
    public static func matches(core: URL, build: String) -> Bool {
        guard let text = try? String(contentsOf: core.appendingPathComponent("share/garenne/build"), encoding: .utf8) else { return false }
        return text.trimmingCharacters(in: .whitespacesAndNewlines) == build
    }

    /// 画面 `app` と組になっている本体のフォルダ。無ければ nil
    public static func core(app: URL, env: [String: String], home: String) -> URL? {
        let plist = app.appendingPathComponent("Contents/Info.plist")
        guard let info = try? Data(contentsOf: plist),
              let dict = try? PropertyListSerialization.propertyList(from: info, format: nil) as? [String: Any],
              let build = dict["CFBundleVersion"] as? String, let name = dict["CFBundleExecutable"] as? String,
              let exe = try? Data(contentsOf: app.appendingPathComponent("Contents/MacOS/\(name)"), options: .mappedIfSafe) else { return nil }
        return cores(app: app, key: key(build: build, infoPlist: info, executable: exe), data: dataFolder(env: env, home: home))
            .first { matches(core: $0, build: build) }
    }
}

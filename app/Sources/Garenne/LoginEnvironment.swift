import Foundation

/// Finder や Dock から立ち上げたときの環境を、ターミナルに近づける。
///
/// launchd から立ち上がったアプリの PATH は `/usr/bin:/bin:/usr/sbin:/sbin` だけで、Nix や Homebrew で入れた
/// `garenne`・`claude`・`gh` などが見つからず、シェルの設定で入れる環境変数も無い。画面が立てる本体も、その環境を
/// 受け継いでエージェントを立てるので、ログインシェルの環境(ターミナルの名残と `GARENNE_*` を除く)を引いて使う。
/// `.app` として立ち上げたときだけ動く(`swift run` は呼んだ側の環境のまま)。ターミナルから `open` したとき
/// (`TERM` があり、呼んだ側の環境を受け継ぐ)は環境を引かない。作業フォルダは、どちらでも `/` ならホームに移る。
enum LoginEnvironment {
    /// ログインシェルから引かないもの(ターミナルやシェルの名残、garenne が自分で渡すもの)
    private static let skipped: Set<String> = [
        "TERM", "TERM_PROGRAM", "TERM_PROGRAM_VERSION", "TERM_SESSION_ID", "COLORTERM", "SHLVL", "PWD", "OLDPWD", "_",
    ]

    static func adopt() {
        guard Bundle.main.bundleURL.pathExtension == "app" else { return }
        if FileManager.default.currentDirectoryPath == "/" {
            _ = FileManager.default.changeCurrentDirectoryPath(NSHomeDirectory())
        }
        guard ProcessInfo.processInfo.environment["TERM"] == nil else { return }
        guard let env = loginEnvironment() else {
            log("ログインシェルの環境を引けなかった。launchd の環境のまま動く(PATH に Nix や Homebrew のものが無い)")
            return
        }
        for (k, v) in env where !skipped.contains(k) && !k.hasPrefix("GARENNE_") {
            setenv(k, v, 1)
        }
    }

    private static func log(_ s: String) {
        FileHandle.standardError.write(Data(("garenne: " + s + "\n").utf8))
        NSLog("%@", s)
    }

    /// ログインシェルが組み立てる環境(引けなければ nil)。ターミナルと同じく `.zshrc` なども読むように、対話の
    /// ログインシェルで引く。シェルの設定が何か出しても混ざらないように、印のあとを読む
    private static func loginEnvironment() -> [String: String]? {
        let marker = "__GARENNE_LOGIN_ENV__"
        let end = "__GARENNE_LOGIN_ENV_END__"
        let p = Process()
        p.executableURL = URL(fileURLWithPath: shell())
        p.arguments = ["-l", "-i", "-c", "printf '\\n\(marker)'; /usr/bin/env -0; printf '\(end)'"]
        p.standardInput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        let out = Pipe()
        p.standardOutput = out
        let ended = DispatchSemaphore(value: 0)
        p.terminationHandler = { _ in ended.signal() }
        do { try p.run() } catch { return nil }
        // 待つあいだも読む(出力がパイプの大きさを超えても、シェルが書けずに止まらないように)
        let reader = Reader(out.fileHandleForReading)
        // シェルの設定が止まっても、画面の立ち上がりを止めない(5秒まで待つ。対話シェルは SIGTERM を無視するので SIGKILL)
        if ended.wait(timeout: .now() + .seconds(5)) == .timedOut {
            kill(p.processIdentifier, SIGKILL)
            return nil
        }
        guard p.terminationReason == .exit, p.terminationStatus == 0 else { return nil }
        // シェルが書いた分は、もうパイプにある。裏で立てた子が出力を開いたままでも待たないように、少しだけ待って読む
        let text = String(decoding: reader.take(within: .milliseconds(300)), as: UTF8.self)
        // 2つの印のあいだだけを読む(終わるときの .zlogout などの出力が混ざらないように)
        guard let r = text.range(of: marker, options: .backwards),
              let e = text.range(of: end, range: r.upperBound..<text.endIndex) else { return nil }
        var env: [String: String] = [:]
        for entry in text[r.upperBound..<e.lowerBound].split(separator: "\0") {
            guard let eq = entry.firstIndex(of: "=") else { continue }
            env[String(entry[..<eq])] = String(entry[entry.index(after: eq)...])
        }
        return env["PATH"] == nil ? nil : env
    }

    /// パイプを裏で読み続ける。`take` は、書き手が閉じるか、期限が来たときまでに読めた分を返す
    private final class Reader: @unchecked Sendable {
        private let lock = NSLock()
        private var data = Data()
        private let done = DispatchSemaphore(value: 0)

        init(_ handle: FileHandle) {
            Thread.detachNewThread { [self] in
                while true {
                    let chunk = handle.availableData
                    if chunk.isEmpty { break }
                    lock.lock(); data.append(chunk); lock.unlock()
                }
                done.signal()
            }
        }

        func take(within: DispatchTimeInterval) -> Data {
            _ = done.wait(timeout: .now() + within)
            lock.lock(); defer { lock.unlock() }
            return data
        }
    }

    /// 利用者のログインシェル(SHELL、無ければアカウントの設定、無ければ zsh)
    private static func shell() -> String {
        if let s = ProcessInfo.processInfo.environment["SHELL"], s.hasPrefix("/") { return s }
        if let pw = getpwuid(getuid()), let s = pw.pointee.pw_shell, let shell = String(validatingCString: s), shell.hasPrefix("/") {
            return shell
        }
        return "/bin/zsh"
    }
}

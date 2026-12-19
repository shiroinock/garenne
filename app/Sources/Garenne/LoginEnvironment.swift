import Foundation

/// Finder や Dock から立ち上げたときの環境を、ターミナルに近づける。
///
/// launchd から立ち上がったアプリの PATH は `/usr/bin:/bin:/usr/sbin:/sbin` だけで、Nix や Homebrew で入れた
/// `garenne`・`claude`・`gh` などが見つからない。画面が立てる本体も、その環境を受け継いでエージェントを立てるので、
/// PATH と XDG の置き場(`XDG_*`)をログインシェルのものにそろえる。作業フォルダは `/` なので、ホームに移る。
/// `.app` として立ち上げたときだけ動き、そのうちターミナルから `open` したとき(`TERM` があり、呼んだ側の環境を
/// 受け継ぐ)は、何もしない(`swift run` は `.app` でないので、呼んだ側の PATH のまま)。
enum LoginEnvironment {
    static func adopt() {
        guard Bundle.main.bundleURL.pathExtension == "app",
              ProcessInfo.processInfo.environment["TERM"] == nil else { return }
        if FileManager.default.currentDirectoryPath == "/" {
            _ = FileManager.default.changeCurrentDirectoryPath(NSHomeDirectory())
        }
        guard let env = loginEnvironment() else { return }
        for (k, v) in env where k == "PATH" || k.hasPrefix("XDG_") {
            if !v.isEmpty { setenv(k, v, 1) }
        }
    }

    /// ログインシェルが組み立てる環境(引けなければ nil)。ターミナルと同じく `.zshrc` なども読むように、対話の
    /// ログインシェルで引く。シェルの設定が何か出しても混ざらないように、印のあとを読む
    private static func loginEnvironment() -> [String: String]? {
        let marker = "__GARENNE_LOGIN_PATH__"
        let p = Process()
        p.executableURL = URL(fileURLWithPath: shell())
        p.arguments = ["-l", "-i", "-c", "printf '\\n\(marker)'; /usr/bin/env -0"]
        p.standardInput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        let out = Pipe()
        p.standardOutput = out
        let ended = DispatchSemaphore(value: 0)
        p.terminationHandler = { _ in ended.signal() }
        // 待つあいだも読む(出力がパイプの大きさを超えても、シェルが書けずに止まらないように)
        let reader = Reader(out.fileHandleForReading)
        do { try p.run() } catch { return nil }
        // シェルの設定が止まっても、画面の立ち上がりを止めない(5秒まで待つ。対話シェルは SIGTERM を無視するので SIGKILL)
        if ended.wait(timeout: .now() + .seconds(5)) == .timedOut {
            kill(p.processIdentifier, SIGKILL)
            return nil
        }
        guard p.terminationReason == .exit, p.terminationStatus == 0 else { return nil }
        // シェルが書いた分は、もうパイプにある。裏で立てた子が出力を開いたままでも待たないように、少しだけ待って読む
        let text = String(decoding: reader.take(within: .milliseconds(300)), as: UTF8.self)
        guard let r = text.range(of: marker, options: .backwards) else { return nil }
        var env: [String: String] = [:]
        for entry in text[r.upperBound...].split(separator: "\0") {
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

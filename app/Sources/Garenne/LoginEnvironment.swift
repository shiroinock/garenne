import Foundation

/// Finder や Dock から立ち上げたときの PATH を、ログインシェルのものにする。
///
/// launchd から立ち上がったアプリの PATH は `/usr/bin:/bin:/usr/sbin:/sbin` だけで、Nix や Homebrew で入れた
/// `garenne`・`claude`・`gh` などが見つからない。画面が立てる本体も、その PATH を受け継いでエージェントを立てるので、
/// ターミナルから立ち上げたときと同じ PATH にそろえる。ターミナルから立ち上げたとき(`TERM` がある)は、何もしない。
enum LoginEnvironment {
    static func adopt() {
        let env = ProcessInfo.processInfo.environment
        guard env["TERM"] == nil, let path = loginPath(), !path.isEmpty else { return }
        setenv("PATH", path, 1)
    }

    /// ログインシェルが組み立てる PATH(引けなければ nil)。シェルの設定が何か出しても混ざらないように、印のあとを読む
    private static func loginPath() -> String? {
        let marker = "__GARENNE_LOGIN_PATH__"
        let p = Process()
        p.executableURL = URL(fileURLWithPath: shell())
        p.arguments = ["-l", "-c", "printf '\\n\(marker)%s' \"$PATH\""]
        p.standardInput = FileHandle.nullDevice
        p.standardError = FileHandle.nullDevice
        let out = Pipe()
        p.standardOutput = out
        do { try p.run() } catch { return nil }
        // シェルの設定が止まっても、画面の立ち上がりを止めない
        let deadline = DispatchTime.now() + .seconds(5)
        DispatchQueue.global().asyncAfter(deadline: deadline) { if p.isRunning { p.terminate() } }
        let data = out.fileHandleForReading.readDataToEndOfFile()
        p.waitUntilExit()
        guard p.terminationReason == .exit, p.terminationStatus == 0 else { return nil }
        let text = String(decoding: data, as: UTF8.self)
        guard let r = text.range(of: marker, options: .backwards) else { return nil }
        return String(text[r.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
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

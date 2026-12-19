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
        // 端末から決まるもの(引くシェルは端末を持たないので、意味の無い値になる)
        "GPG_TTY", "TTY", "SSH_TTY",
    ]

    /// これで始まるものも引かない。`_` で始まるものは、シェルの初期化の「もう済んだ」の印が多い
    /// (`__NIX_DARWIN_SET_ENVIRONMENT_DONE` など。受け継ぐと、ペインのシェルが nix-darwin などの設定を飛ばす)。
    /// プロンプトの道具が、そのシェルのために置くものも引かない
    private static let skippedPrefixes = ["_", "GARENNE_", "STARSHIP_", "P9K_"]

    static func adopt() {
        guard Bundle.main.bundleURL.pathExtension == "app" else { return }
        if FileManager.default.currentDirectoryPath == "/" {
            _ = FileManager.default.changeCurrentDirectoryPath(NSHomeDirectory())
        }
        guard ProcessInfo.processInfo.environment["TERM"] == nil else { return }
        // 対話のログインシェルで引けなければ、`.zshrc` を読まない、軽いログインシェルで引き直す
        guard let env = loginEnvironment(interactive: true) ?? loginEnvironment(interactive: false) else {
            log("ログインシェルの環境を引けなかった。launchd の環境のまま動く(PATH に Nix や Homebrew のものが無い)")
            return
        }
        for (k, v) in env where !skipped.contains(k) && !skippedPrefixes.contains(where: { k.hasPrefix($0) }) {
            setenv(k, v, 1)
        }
    }

    private static func log(_ s: String) {
        FileHandle.standardError.write(Data(("garenne: " + s + "\n").utf8))
        NSLog("%@", s)
    }

    /// ログインシェルが組み立てる環境(引けなければ nil)。`interactive` なら、ターミナルと同じく `.zshrc` なども読む
    /// 対話のログインシェルで引く。シェルの設定が何か出しても混ざらないように、印のあいだを読む
    private static func loginEnvironment(interactive: Bool) -> [String: String]? {
        let marker = "__GARENNE_LOGIN_ENV__"
        let end = "__GARENNE_LOGIN_ENV_END__"
        let script = "printf '\\n\(marker)'; /usr/bin/env -0; printf '\(end)'"
        let args = [shell(), "-l"] + (interactive ? ["-i"] : []) + ["-c", script]
        var fds: [Int32] = [0, 0]
        guard pipe(&fds) == 0 else { return nil }
        let (readFd, writeFd) = (fds[0], fds[1])
        // シェルは自分のプロセスグループで立てる(期限が来たら、シェルが立てた子ごと止められるように)
        var actions: posix_spawn_file_actions_t?
        var attr: posix_spawnattr_t?
        posix_spawn_file_actions_init(&actions)
        posix_spawnattr_init(&attr)
        defer {
            posix_spawn_file_actions_destroy(&actions)
            posix_spawnattr_destroy(&attr)
        }
        posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
        posix_spawn_file_actions_adddup2(&actions, writeFd, 1)
        posix_spawn_file_actions_addopen(&actions, 2, "/dev/null", O_WRONLY, 0)
        posix_spawn_file_actions_addclose(&actions, readFd)
        posix_spawn_file_actions_addclose(&actions, writeFd)
        posix_spawnattr_setflags(&attr, Int16(POSIX_SPAWN_SETPGROUP))
        posix_spawnattr_setpgroup(&attr, 0)
        var pid: pid_t = 0
        let cargs = args.map { strdup($0) } + [nil]
        defer { cargs.forEach { free($0) } }
        let spawned = posix_spawn(&pid, args[0], &actions, &attr, cargs, environ)
        close(writeFd)
        guard spawned == 0 else {
            close(readFd)
            return nil
        }
        // 待つあいだも読む(出力がパイプの大きさを超えても、シェルが書けずに止まらないように)
        let reader = Reader(FileHandle(fileDescriptor: readFd, closeOnDealloc: true))
        let ended = DispatchSemaphore(value: 0)
        var status: Int32 = 0
        var reaped = false
        Thread.detachNewThread {
            var r: pid_t
            repeat { r = waitpid(pid, &status, 0) } while r < 0 && errno == EINTR
            reaped = r == pid
            ended.signal()
        }
        // シェルの設定が止まっても、画面の立ち上がりを止めない(対話は5秒、引き直しは2秒まで待つ。グループごと SIGKILL で止める。
        // 対話シェルは SIGTERM を無視する)
        if ended.wait(timeout: .now() + (interactive ? .seconds(5) : .seconds(2))) == .timedOut {
            kill(-pid, SIGKILL)
            return nil
        }
        // 正しく終わったときは、シェルが裏で立てた子(ssh-agent など)を止めない
        // 終わったことを確かに受け取れなければ(waitpid の失敗)、引けなかったとする
        guard reaped, (status & 0x7f) == 0, (status >> 8) & 0xff == 0 else { return nil }
        // シェルが書いた分は、もうパイプにある。少しだけ待って読む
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

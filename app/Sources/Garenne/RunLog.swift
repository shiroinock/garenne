import Foundation

/// アプリの始まりと終わりの記録(`$XDG_STATE_HOME/garenne/screen/runs.jsonl`)。突然終わったものは、自分では書けないことがある
/// (シグナルや `_exit` は、終わるときの処理を通らない)ので、始まりだけで終わりの無いものを、次に開いたときに
/// `vanished` と書く。わけは、その時刻の macOS の記録(`log show`)と、下の標準エラーで調べる
enum RunLog {
    static let file = "runs.jsonl"
    private static let maxStderr = 1 << 20

    static func start() {
        try? Launch.privateDir(Launch.stateDir())
        keepStderr()
        for (pid, at) in vanished() {
            write("vanished", ["pid": pid, "started_ms": at])
            FileHandle.standardError.write(Data("garenne: 前回(pid \(pid))は、突然終わった。わけは \(Launch.stateDir())/\(file) の時刻で、macOS の記録を見る\n".utf8))
        }
        let version = Bundle.main.object(forInfoDictionaryKey: "GarenneVersion") as? String
        write("started", ["pid": Int(getpid()), "version": version ?? "-"])
    }

    static func end() { write("ended", ["pid": Int(getpid())]) }

    /// 始まったまま、終わりが書かれず、もう動いていないもの(pid と始まった時刻)
    private static func vanished() -> [(Int, Int)] {
        guard let text = try? String(contentsOfFile: Launch.stateDir() + "/" + file, encoding: .utf8) else { return [] }
        var open: [Int: Int] = [:]
        for l in text.split(separator: "\n") {
            guard let v = try? JSONSerialization.jsonObject(with: Data(l.utf8)) as? [String: Any],
                  let pid = v["pid"] as? Int, let at = v["at_ms"] as? Int else { continue }
            open[pid] = v["t"] as? String == "started" ? at : nil
        }
        // 番号が自分に使い回されたものは、前のものが終わっている
        return open.filter { $0.key == Int(getpid()) || kill(pid_t($0.key), 0) != 0 }.sorted { $0.value < $1.value }
    }

    private static func write(_ t: String, _ fields: [String: Any]) {
        ViewerLog.append(t, to: file, fields)
    }

    /// Finder や Dock から開くと標準エラーは捨てられるので、`stderr.log` に残す(大きくなったら、立ち上がるときに1つ前へ回す)。
    /// 端末やファイルにつないで立てたときは、そのままにする
    private static func keepStderr() {
        var err = stat(), null = stat()
        guard fstat(2, &err) == 0, stat("/dev/null", &null) == 0, err.st_rdev == null.st_rdev,
              err.st_mode & S_IFMT == S_IFCHR else { return }
        let path = Launch.stateDir() + "/stderr.log"
        var s = stat()
        if stat(path, &s) == 0, s.st_size > maxStderr { rename(path, path + ".old") }
        let fd = open(path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0o600)
        guard fd >= 0 else { return }
        dup2(fd, 2)
        close(fd)
    }
}

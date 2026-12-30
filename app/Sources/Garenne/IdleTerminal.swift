import Foundation

/// どのペインにも出ていないターミナルを見分けるための様子。取れないものは nil
struct IdleTerminal {
    /// いまの作業フォルダ(ホームは ~)
    var folder: String?
    /// いま手前で動いているもの(シェルが待っているだけなら nil)
    var running: String?
    /// 裏で動いているものも無く、シェルが待っているだけ(確かめられたときだけ true)
    var unused = false
    /// 最後に打ったか、何か出た時刻
    var used: Date?

    /// 持ち手に1度だけ聞き、残りは macOS のプロセスの記録から読む。主スレッドで答える
    static func look(_ keys: [String], answer: @escaping @MainActor ([String: IdleTerminal]) -> Void) {
        guard !keys.isEmpty else {
            MainActor.assumeIsolated { answer([:]) }
            return
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let pids = Launch.shellPids()
            var got: [String: IdleTerminal] = [:]
            for k in keys {
                if let pid = Launch.shellPty(k).flatMap({ pids[$0] }) { got[k] = IdleTerminal(shell: pid) }
            }
            let result = got
            DispatchQueue.main.async { MainActor.assumeIsolated { answer(result) } }
        }
    }

    private init(shell pid: Int32) {
        folder = Launch.workingFolder(of: pid).map { ($0 as NSString).abbreviatingWithTildeInPath }
        var info = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size else { return }
        let front = Int32(bitPattern: info.e_tpgid)
        // シェルが `exec vi` のように置き換わると、番号も手前のグループも変わらないので、動いているものの名前も見る
        let waiting = front > 0 && front == Int32(bitPattern: info.pbi_pgid) && Self.isShell(pid)
        if front > 0, !waiting { running = Self.command(of: front) }
        // 子がいれば(& で裏に回したもの・止めてあるもの)、使っているとみなす
        var children = [pid_t](repeating: 0, count: 16)
        unused = waiting && proc_listchildpids(pid, &children, Int32(MemoryLayout<pid_t>.size * children.count)) == 0
        // 端末のファイルは、打つと読んだ時刻が、何か出ると書いた時刻が変わる(`w` の IDLE と同じ見方)
        if let name = devname(dev_t(bitPattern: info.e_tdev), S_IFCHR) {
            var s = stat()
            if stat("/dev/" + String(cString: name), &s) == 0 {
                used = Date(timeIntervalSince1970: TimeInterval(max(s.st_atimespec.tv_sec, s.st_mtimespec.tv_sec)))
            }
        }
    }

    /// 動いているものが、シェルか。知らないものはシェルとみなさない(使っているとみなして、止める前に聞く)
    private static func isShell(_ pid: Int32) -> Bool {
        var path = [CChar](repeating: 0, count: 4096)
        guard proc_pidpath(pid, &path, UInt32(path.count)) > 0 else { return false }
        let shells = ["zsh", "bash", "sh", "dash", "fish", "ksh", "tcsh", "csh", "nu", "elvish", "xonsh", "pwsh"]
        return shells.contains((String(cString: path) as NSString).lastPathComponent)
    }

    /// 見せてよい形の引数だけを、2つまで並べる(`npm run dev` など)。トークンやヘッダーを渡されていることがあるので、オプションや
    /// 長いものが来たら、そこから先は「…」にする
    static func shown(_ program: String, _ args: [String]) -> String {
        let plain = args.prefix(2).prefix { $0.count <= 16 && $0.wholeMatch(of: #/[A-Za-z0-9._/][A-Za-z0-9._/-]*/#) != nil }
        return ([(program as NSString).lastPathComponent] + plain + (plain.count < args.count ? ["…"] : [])).joined(separator: " ")
    }

    /// 動いているものの1行(プログラムは名前だけ)
    private static func command(of pid: Int32) -> String? {
        var mib = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = 0
        guard sysctl(&mib, 3, nil, &size, nil, 0) == 0, size > 4 else { return nil }
        var buf = [UInt8](repeating: 0, count: size)
        guard sysctl(&mib, 3, &buf, &size, nil, 0) == 0, size > 4 else { return nil }
        let count = Int(buf.withUnsafeBytes { $0.loadUnaligned(as: Int32.self) })
        // 引数の数・プログラムの場所・0 の詰めもの・引数、の順に並ぶ。その後ろの環境変数は読まない
        var rest = buf[4..<size].drop { $0 != 0 }.drop { $0 == 0 }
        var args: [String] = []
        while args.count < count, !rest.isEmpty {
            let a = rest.prefix { $0 != 0 }
            args.append(String(decoding: a, as: UTF8.self))
            rest = rest.dropFirst(a.count + 1)
        }
        guard let program = args.first else { return nil }
        return String(shown(program, Array(args.dropFirst())).map { $0.isNewline ? " " : $0 }.prefix(80))
    }
}

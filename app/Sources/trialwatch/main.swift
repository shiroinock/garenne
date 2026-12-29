// 試しのアプリが、人の画面に出ていないかを、外から見張る(scripts/verify.sh app が、アプリより先に立てる)。
//
// 使い方:trialwatch <アプリの実行ファイルの場所>
// 短い間で、出ている窓の並びと、手前のアプリを見る。次のどれかを見たら `WATCH BAD` を出し、その場でアプリを止める。
// - アプリ(とその子)の窓が、壁紙の段か、それより前にある
// - アプリ(とその子)が手前のアプリになった
// - 見張りを始めたあとに、シミュレーターや、許可を求める画面が手前に来た
// SIGTERM を受けたら、見たことをまとめて終わる(BAD があれば 1)。画面収録の許可は要らない(窓の題は読まない)。
import AppKit

setvbuf(stdout, nil, _IOLBF, 0)
guard CommandLine.arguments.count == 2 else {
    print("使い方: trialwatch <アプリの実行ファイルの場所>")
    exit(2)
}
let target = URL(fileURLWithPath: CommandLine.arguments[1]).resolvingSymlinksInPath().path
let desktop = Int(CGWindowLevelForKey(.desktopWindow))
/// 試しが呼び出しうる、手前に来るもの
let guests: Set<String> = ["com.apple.iphonesimulator", "com.apple.ScriptEditor2", "com.apple.UserNotificationCenter",
                           "com.apple.SecurityAgent", "com.apple.accessibility.universalAccessAuthWarn", "com.apple.quicklook.qlmanage"]

@MainActor
final class Watch {
    private var family: [pid_t: Bool] = [:]
    private var bad: Set<String> = []
    private var looks = 0, seen = 0, highest = Int.min, slowest = 0.0, last = 0.0
    private var front: pid_t = 0, fronts = 0
    private let since = Date()

    /// 実行ファイルか、親をたどった先が、見張るアプリか
    private func ours(_ pid: pid_t) -> Bool {
        if let known = family[pid] { return known }
        var p = pid, answer = false
        for _ in 0..<16 where p > 1 {
            var path = [CChar](repeating: 0, count: 4096)
            if proc_pidpath(p, &path, UInt32(path.count)) > 0, URL(fileURLWithPath: String(cString: path)).resolvingSymlinksInPath().path == target {
                answer = true
                break
            }
            var info = proc_bsdinfo()
            guard proc_pidinfo(p, PROC_PIDTBSDINFO, 0, &info, Int32(MemoryLayout<proc_bsdinfo>.size)) > 0 else { break }
            p = pid_t(info.pbi_ppid)
        }
        family[pid] = answer
        return answer
    }

    private func fail(_ what: String, _ pid: pid_t) {
        guard bad.insert(what).inserted else { return }
        print("WATCH BAD \(what)")
        // 人の目に触れている時間を短くする。止めるのは、見張るアプリだけ
        if ours(pid) { kill(pid, SIGKILL) }
    }

    func look() {
        let now = ProcessInfo.processInfo.systemUptime
        if last > 0 { slowest = max(slowest, now - last) }
        last = now
        looks += 1
        let list = CGWindowListCopyWindowInfo(.optionOnScreenOnly, kCGNullWindowID) as? [[CFString: Any]] ?? []
        for w in list {
            guard let pid = w[kCGWindowOwnerPID] as? pid_t, ours(pid), let layer = w[kCGWindowLayer] as? Int else { continue }
            seen += 1
            highest = max(highest, layer)
            if layer >= desktop { fail("窓が前に出た 段=\(layer) 大きさ=\(w[kCGWindowBounds] ?? "-")", pid) }
        }
        guard let f = NSWorkspace.shared.frontmostApplication, f.processIdentifier != front else { return }
        if front != 0 {
            fronts += 1
            print("WATCH 手前のアプリが替わった:\(f.bundleIdentifier ?? "名前の無いもの")(始めてから \(String(format: "%.1f", Date().timeIntervalSince(since))) 秒)")
        }
        front = f.processIdentifier
        if ours(front) { fail("手前のアプリになった", front) }
        if let id = f.bundleIdentifier, guests.contains(id), let at = f.launchDate, at > since { fail("試しの途中で、\(id) が手前に来た", front) }
    }

    func end() -> Never {
        // 1度も窓を見ていなければ、見張れていない
        if seen == 0 { print("WATCH BAD 試しの窓を1度も見ていない") }
        print("WATCH end 見た回数=\(looks) 間の最長=\(Int(slowest * 1000))ms 窓=\(seen) いちばん前の段=\(seen > 0 ? "\(highest)" : "-")(壁紙=\(desktop)) 手前のアプリが替わった=\(fronts)回(人が替えたものも含む)")
        exit(bad.isEmpty && seen > 0 ? 0 : 1)
    }
}

// 混んでいても、見る間が空かないように
let awake = ProcessInfo.processInfo.beginActivity(options: [.userInitiatedAllowingIdleSystemSleep, .latencyCritical], reason: "見張り")
let watch = Watch()
signal(SIGTERM, SIG_IGN)
let term = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
term.setEventHandler { MainActor.assumeIsolated { watch.end() } }
term.resume()
let timer = Timer(timeInterval: 0.01, repeats: true) { _ in MainActor.assumeIsolated { watch.look() } }
RunLoop.main.add(timer, forMode: .common)
watch.look()
print("WATCH ready")
RunLoop.main.run()

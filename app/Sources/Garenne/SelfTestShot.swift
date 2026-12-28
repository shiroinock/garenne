#if DEBUG
import AppKit
import ImageIO
import WindowShot
import os

/// 試しの手順が、自分の窓を PNG に書き出すところ
extension SelfTest {
    /// 撮っている途中の数と、撮り終わるのを待っている終わりの印
    private nonisolated static let taking = OSAllocatedUnfairLock(initialState: (count: 0, held: [String]()))

    /// 人の前に出さずに試しを流しているか(GARENNE_SELFTEST_FRONT を付けると、前に出す)
    static let isQuiet: Bool = {
        let env = ProcessInfo.processInfo.environment
        return env["GARENNE_SELFTEST"] != nil && env["GARENNE_SELFTEST_FRONT"] == nil
    }()

    static func front(_ w: NSWindow? = nil) {
        if isQuiet { return }
        NSApp.activate(ignoringOtherApps: true)
        w?.makeKeyAndOrderFront(nil)
    }

    private static var signal: DispatchSourceSignal?

    /// SIGUSR1 を受けたら、出ている窓を全部 `now-<何回目>-<窓>.png` に撮る(scripts/verify.sh shot)
    static func shootOnSignal() {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        Darwin.signal(SIGUSR1, SIG_IGN)
        let s = DispatchSource.makeSignalSource(signal: SIGUSR1, queue: .main)
        var n = 0
        s.setEventHandler {
            MainActor.assumeIsolated {
                n += 1
                let windows = NSApp.windows.filter(\.isVisible), k = n
                Task {
                    for (i, w) in windows.enumerated() { await shot(w, "\(shots)/now-\(k)-\(i).png") }
                    log("SELFTEST now \(k) windows=\(windows.count)")
                }
            }
        }
        s.resume()
        signal = s
    }

    /// 窓を `path` に撮る。撮れなかったら、どの画面かを `SELFTEST BAD` で記録に出す。
    /// 続けて画面を変える手順でも変わる前が写るように、撮り終わるまで主スレッドを止める。動きの途中を撮るときは、動きが止まるので
    /// `wait` を false にする
    static func shoot(_ w: NSWindow?, _ path: String, behind: [NSWindow] = [], wait: Bool = true) {
        guard let w else { return log("SELFTEST BAD shot \(name(path)) 窓が出ていない") }
        shoot(WindowShot(w, behind: behind), path, in: wait ? w : nil)
    }

    /// view のところだけを `path` に撮る
    static func shoot(view: NSView?, _ path: String) {
        guard let shot = view.flatMap(WindowShot.init), let w = view?.window else { return log("SELFTEST BAD shot \(name(path)) 窓に出ていない") }
        shoot(shot, path, in: w)
    }

    /// `w` があれば、そこに溜まっている変更を画面に出してから撮り、終わるまで主スレッドを止める
    private static func shoot(_ shot: WindowShot, _ path: String, in w: NSWindow?) {
        let done = DispatchSemaphore(value: 0), wait = w != nil
        // 主スレッドを止めると、このあと描くはずだったものが出なくなるので、先に送り出す
        w?.contentView?.superview?.layoutSubtreeIfNeeded()
        w?.displayIfNeeded()
        CATransaction.flush()
        taking.withLock { $0.count += 1 }
        Task.detached(priority: .userInitiated) {
            // 送り出したものが画面に出るまで(数コマ)
            if wait { try? await Task.sleep(for: .milliseconds(50)) }
            await save(shot, path)
            finish()
            done.signal()
        }
        if wait { done.wait() }
    }

    /// 窓を `path` に撮り、書き終わるまで待つ
    static func shot(_ w: NSWindow?, _ path: String) async {
        guard let w else { return log("SELFTEST BAD shot \(name(path)) 窓が出ていない") }
        await save(WindowShot(w), path)
    }

    /// 終わりの印(`SELFTEST done`)を、撮っているものを書き終えるまで預かる。撮っていなければ false
    nonisolated static func hold(_ s: String) -> Bool {
        guard s.contains("SELFTEST done") else { return false }
        return taking.withLock {
            if $0.count > 0 { $0.held.append(s) }
            return $0.count > 0
        }
    }

    private nonisolated static func finish() {
        let held = taking.withLock { t -> [String] in
            t.count -= 1
            guard t.count == 0 else { return [] }
            defer { t.held = [] }
            return t.held
        }
        held.forEach(log)
    }

    private nonisolated static func save(_ shot: WindowShot, _ path: String) async {
        do {
            let image = try await shot.image()
            guard let to = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, "public.png" as CFString, 1, nil) else {
                return log("SELFTEST BAD shot \(name(path)) 書き出せない: \(path)")
            }
            CGImageDestinationAddImage(to, image, nil)
            if !CGImageDestinationFinalize(to) { log("SELFTEST BAD shot \(name(path)) 書き出せない: \(path)") }
        } catch {
            log("SELFTEST BAD shot \(name(path)) 撮れない: \(error)")
        }
    }

    private nonisolated static func name(_ path: String) -> String { ((path as NSString).lastPathComponent as NSString).deletingPathExtension }
}
#endif

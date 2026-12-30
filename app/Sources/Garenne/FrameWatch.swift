#if DEBUG
import AppKit
import QuartzCore

extension SelfTest {
    /// 画面の描き直しの間を測る
    @MainActor final class FrameWatch: NSObject {
        private var link: CADisplayLink?
        private var times: [CFTimeInterval] = []
        /// 主スレッドが続けてふさがったところ(始まりと長さ。画面がロックされていても分かる)
        private var blocks: [(at: CFTimeInterval, for: CFTimeInterval)] = []
        private var observer: CFRunLoopObserver?
        func start(_ w: NSWindow?) {
            (times, blocks) = ([], [])
            var woke = CACurrentMediaTime()
            let o = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity([.afterWaiting, .beforeWaiting]).rawValue, true, .max) { [weak self] _, a in
                let now = CACurrentMediaTime()
                if a == .afterWaiting { woke = now } else { MainActor.assumeIsolated { self?.blocks.append((woke, now - woke)) } }
            }
            CFRunLoopAddObserver(CFRunLoopGetMain(), o, .commonModes)
            observer = o
            link = w?.contentView?.displayLink(target: self, selector: #selector(tick))
            link?.add(to: .main, forMode: .common)
        }
        @objc private func tick(_ l: CADisplayLink) {
            times.append(CACurrentMediaTime())
            period = l.targetTimestamp - l.timestamp
        }
        /// 1コマの長さ
        private var period = 1.0 / 60
        /// その時刻から後ろで落ちたコマの数
        func late(_ from: CFTimeInterval) -> Int {
            zip(times.dropFirst(), times).filter { $0.0 > from }.reduce(0) { $0 + max(0, Int((($1.0 - $1.1) / period).rounded()) - 1) }
        }
        /// その時刻から後ろで始まり、`to` より前に始まった、いちばん長いコマの間(ミリ秒)
        func longest(_ from: CFTimeInterval, _ to: CFTimeInterval) -> Int {
            Int((zip(times.dropFirst(), times).filter { $0.0 > from && $0.1 < to }.map { $0 - $1 }.max() ?? 0) * 1000)
        }
        /// `from` から `to` までに終わらず続いた、いちばん長いふさがり(ミリ秒)
        func blocked(_ from: CFTimeInterval, _ to: CFTimeInterval) -> Int {
            Int((blocks.filter { $0.at + $0.for > from && $0.at < to }.map(\.for).max() ?? 0) * 1000)
        }
        func stop() -> String {
            link?.invalidate()
            if let observer { CFRunLoopObserverInvalidate(observer) }
            let gaps = zip(times.dropFirst(), times).map { ($0 - $1) * 1000 }
            return "n=\(gaps.count) max=\(Int(gaps.max() ?? 0))ms over25=\(gaps.count { $0 > 25 })"
        }
    }
}
#endif

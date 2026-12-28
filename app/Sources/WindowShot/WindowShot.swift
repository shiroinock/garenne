// 試しのビルドだけに入れる(release では空になり、ScreenCaptureKit も呼ばない)
#if DEBUG
import AppKit
import ScreenCaptureKit
import os

/// 自分の窓か view を、画面に出るとおりの画像にする。画面収録の許可は要らず、ほかの窓に隠れていても撮れる。
///
/// 自分のプロセスの窓だけを扱う口(`SCShareableContent.currentProcess`)を使う。合成し終えたものを受け取るので、
/// `cacheDisplay` では抜ける Metal・Liquid Glass・別のプロセスが描く中身も写る。
///
/// .app に包んでいない実行ファイルは、macOS が実行ファイルの場所で見分ける。同じ場所のものを2つ同時に動かすと、先のほうに
/// 答えが返らなくなる(`noAnswer`)ので、並べて動かすときは、別の場所に写してから立てる。
public struct WindowShot: Sendable {
    public enum Failure: Error { case notOnScreen, empty, noAnswer }

    private let window: CGWindowID
    private let behind: [CGWindowID]
    /// 窓の左上からの、切り出すところ(ポイント)。nil なら窓の全体
    private let area: CGRect?

    /// `behind` に、後ろに敷いた自分の窓を渡すと、窓の後ろに透けるものも一緒に写る(渡さなければ、後ろは写らない)
    @MainActor public init(_ window: NSWindow, behind: [NSWindow] = []) {
        self.window = Self.id(window)
        self.behind = behind.map(Self.id)
        area = nil
    }

    /// まだ一度も出していない窓は、番号が 0 以下になる。0(撮れない)にそろえる
    @MainActor private static func id(_ w: NSWindow) -> CGWindowID { CGWindowID(exactly: w.windowNumber) ?? 0 }

    /// 窓に出ていない view なら nil
    @MainActor public init?(_ view: NSView) {
        guard let w = view.window else { return nil }
        let r = view.convert(view.bounds, to: nil)
        window = Self.id(w)
        behind = []
        area = CGRect(x: r.minX, y: w.frame.height - r.maxY, width: r.width, height: r.height)
    }

    /// 呼んだあとの、いちばん新しい絵。主スレッドを使わないので、主スレッドを止めて待ってもよい
    public func image(within limit: Duration = .seconds(5)) async throws -> CGImage {
        try await withCheckedThrowingContinuation { c in
            let waiting = OSAllocatedUnfairLock<CheckedContinuation<CGImage, any Error>?>(initialState: c)
            @Sendable func answer(_ r: Result<CGImage, any Error>) {
                waiting.withLock { w in
                    defer { w = nil }
                    return w
                }?.resume(with: r)
            }
            Task.detached {
                do { answer(.success(try await take())) } catch { answer(.failure(error)) }
            }
            // ScreenCaptureKit は、つなぎが切れると答えないままになる(取り消しも効かない)
            Task.detached {
                try? await Task.sleep(for: limit)
                answer(.failure(Failure.noAnswer))
            }
        }
    }

    private func take() async throws -> CGImage {
        guard window != 0, !behind.contains(0) else { throw Failure.notOnScreen }
        let all = try await SCShareableContent.currentProcess
        func find(_ id: CGWindowID) throws -> SCWindow {
            guard let w = all.windows.first(where: { $0.windowID == id }) else { throw Failure.notOnScreen }
            return w
        }
        let target = try find(window), c = SCStreamConfiguration(), filter: SCContentFilter
        if behind.isEmpty {
            filter = SCContentFilter(desktopIndependentWindow: target)
        } else {
            guard let d = all.displays.first(where: { $0.frame.contains(CGPoint(x: target.frame.midX, y: target.frame.midY)) }) else { throw Failure.notOnScreen }
            filter = SCContentFilter(display: d, including: try behind.map(find) + [target])
            c.sourceRect = target.frame.offsetBy(dx: -d.frame.minX, dy: -d.frame.minY)
        }
        let scale = CGFloat(filter.pointPixelScale)
        (c.width, c.height) = (Int(target.frame.width * scale), Int(target.frame.height * scale))
        c.showsCursor = false
        c.ignoreShadowsSingleWindow = true
        // 切らないと、吹き出しを撮ったときに、親の窓ごと縮めて入る
        c.includeChildWindows = false
        let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: c)
        guard let area else { return image }
        guard let cut = image.cropping(to: area.applying(CGAffineTransform(scaleX: scale, y: scale)).integral) else { throw Failure.empty }
        return cut
    }
}
#endif

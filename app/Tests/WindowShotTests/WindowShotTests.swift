#if DEBUG
import AppKit
import Backstage
import Testing
import WindowShot

/// 撮れない窓を渡したときのこと(どれも、ScreenCaptureKit を呼ぶ前に断る)
@MainActor
struct WindowShotTests {
    /// まだ一度も出していない窓(番号が 0 以下)
    private func unshown() -> NSWindow {
        Backstage.enter()
        _ = NSApplication.shared
        let w = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 100, height: 100), styleMask: [.titled], backing: .buffered, defer: true)
        w.isReleasedWhenClosed = false
        return w
    }

    private func refuses(_ shot: WindowShot) async {
        do {
            _ = try await shot.image()
            Issue.record("撮れてしまった")
        } catch WindowShot.Failure.notOnScreen {
        } catch {
            Issue.record("違うわけで断った: \(error)")
        }
    }

    @Test func aWindowNeverShownIsRefusedWithoutCrashing() async {
        let w = unshown()
        #expect(w.windowNumber <= 0)
        await refuses(WindowShot(w))
        await refuses(WindowShot(w, behind: [unshown()]))
    }

    @Test func aViewInAWindowNeverShownIsRefused() async throws {
        let w = unshown(), v = NSView(frame: NSRect(x: 0, y: 0, width: 10, height: 10))
        #expect(WindowShot(v) == nil)
        w.contentView?.addSubview(v)
        await refuses(try #require(WindowShot(v)))
    }
}
#endif

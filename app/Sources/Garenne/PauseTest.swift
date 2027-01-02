#if DEBUG
import AppKit
import GarenneLogic

/// タスクリードを止めるときに、タスクを中断するかを聞くところ(`GARENNE_SELFTEST=pause`)。文と、聞くかどうかは単体テストで見る。ここで見るのは、
/// 札が出ること・ボタンが効くこと・一覧に「中断中」と出ること
@MainActor
enum PauseTest {
    static func run() { Task { await steps() } }

    private static func steps() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let m = SessionsModel.shared, st = SwitcherState.shared, ask = PauseAsk.shared
        func window() -> NSWindow? { NSApp.windows.first { AppDelegate.isMain($0) && $0.isVisible } }
        func wait(_ ms: Int) async { try? await Task.sleep(for: .milliseconds(ms)) }
        func until(_ what: String, _ ok: () -> Bool) async {
            for _ in 0..<400 where !ok() { await wait(100) }
            SelfTest.log("SELFTEST \(ok() ? "ok" : "BAD") \(what)" + (ok() ? "" : " error=\(m.error ?? "-")"))
        }
        func buttons(_ v: NSView?) -> [NSButton] { (v as? NSButton).map { [$0] } ?? v?.subviews.flatMap { buttons($0) } ?? [] }
        func press(_ title: String) {
            guard let b = buttons(window()?.attachedSheet?.contentView).first(where: { $0.title == title }) else { return SelfTest.log("SELFTEST BAD no-button \(title)") }
            b.performClick(nil)
        }
        func task(_ id: String) -> TaskView? { m.tasks.first { $0.id == id } }

        await until("list") { m.sessions.contains { m.pausing($0) != nil } }
        guard let lead = m.sessions.first(where: { m.pausing($0) != nil }), let id = m.openTasks(of: lead.id).first?.id else { return SelfTest.log("SELFTEST done") }
        var stopped = 0
        // やめると、何も起きない
        ask.stop(lead) { stopped += 1 }
        await until("asks") { window()?.attachedSheet != nil }
        await wait(800)
        SelfTest.shoot(window()?.attachedSheet, "\(shots)/1-ask.png")
        press(StopLead.cancel)
        await until("cancelled") { window()?.attachedSheet == nil }
        SelfTest.log("SELFTEST \(stopped == 0 && task(id)?.paused == nil ? "ok" : "BAD") cancel-does-nothing")
        // 止めるだけ
        ask.stop(lead) { stopped += 1 }
        await until("asks-again") { window()?.attachedSheet != nil }
        await wait(500)
        press(StopLead.stopOnly)
        await until("stop-only") { stopped == 1 && task(id)?.paused == nil }
        await wait(500)
        // 開いたままのペインが、始め直したあとにつなぎ直るように、先に開いておく
        m.show(lead)
        await wait(2000)
        func pane() -> UUID? { Workspace.shared.panes.first { $0.content == .session(lead.id) }?.id }
        let before = pane()
        // わけを添えて中断する
        ask.stop(lead) { stopped += 1 }
        await until("asks-to-pause") { window()?.attachedSheet != nil }
        ask.reason = "来週まで待つ"
        await wait(500)
        SelfTest.shoot(window()?.attachedSheet, "\(shots)/2-reason.png")
        press(StopLead.pause)
        await until("paused") { task(id)?.paused?.reason == "来週まで待つ" && !m.leadRuns(task(id)!) }
        SelfTest.log("SELFTEST \(stopped == 1 ? "ok" : "BAD") pause-does-not-stop-twice")
        st.toggle()
        await wait(1500)
        SelfTest.shoot(window(), "\(shots)/3-paused.png")
        m.resume(task: id)
        await until("resumed") { task(id)?.paused == nil && m.leadRuns(task(id)!) && m.resuming.isEmpty }
        await wait(1000)
        SelfTest.log("SELFTEST \(before != nil && pane() != nil && pane() != before ? "ok" : "BAD") pane-is-connected-again")
        SelfTest.shoot(window(), "\(shots)/4-resumed.png")
        // 一覧から外したあとに始めたものは、一覧に戻る
        _ = await m.pause([id], reason: nil)
        await until("paused-again") { task(id)?.paused != nil && !m.leadRuns(task(id)!) }
        m.hide(lead.id)
        m.resume(task: id)
        await until("listed-again") { m.resuming.isEmpty && m.sessions.contains { $0.id == lead.id && !$0.isEnded } }
        SelfTest.log("SELFTEST done")
    }
}
#endif

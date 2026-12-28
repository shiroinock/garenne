#if DEBUG
import AppKit
import SwiftUI

extension SelfTest {
    /// 人の前に出さずに流すか(窓を画面の外に置き、絵は画面収録を使わずに自分で描いて書き出す)
    static var quiet: Bool { ProcessInfo.processInfo.environment["GARENNE_SELFTEST"] == "kanban" }

    /// 看板の試し(GARENNE_SELFTEST=kanban)。中身は、先に `scripts/verify.sh kanban <置き場>` で用意しておく(docs/verify/app.md)
    static func kanban() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = KanbanState.shared, ws = Workspace.shared, model = SessionsModel.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func size(_ w: CGFloat, _ h: CGFloat) { window()?.setFrame(NSRect(x: -9000, y: 0, width: w, height: h), display: true) }
        /// 窓の中身を、そのまま描いて書き出す(ガラスとターミナルは写らない。看板は、窓の色で塗ってあるので写る)
        func shot(_ name: String) {
            guard let v = window()?.contentView, let r = v.bitmapImageRepForCachingDisplay(in: v.bounds) else { return log("SELFTEST BAD shot \(name)") }
            v.cacheDisplay(in: v.bounds, to: r)
            try? r.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: "\(shots)/\(name).png"))
        }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            if flags.contains(.command) { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
        }
        func responder() -> String { window()?.firstResponder.map { "\(type(of: $0))" } ?? "-" }
        func check(_ name: String, _ ok: Bool) {
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) open=\(st.isOpen) item=\(st.item ?? "-") shown=\(st.shown ?? "-") responder=\(responder())")
        }
        func items() -> [KanbanItem] { KanbanItem.all(BoardState.shared.board, model) }
        func first(_ l: KanbanColumn.Lane, _ ok: (KanbanItem) -> Bool = { _ in true }) -> KanbanItem? { items().first { $0.lane == l && ok($0) } }
        func pick(_ prefix: String) async -> Bool {
            guard let e = st.entries.first(where: { $0.hasPrefix(prefix) }) else { return false }
            st.entry = e
            await rest(0.8)
            return st.shown == e
        }

        log("SELFTEST start")
        await rest(1.5)
        size(1440, 900)
        SidebarState.shared.close()
        await rest(2)
        key("j", 38, [.command, .shift])
        await rest(0.8)
        log("SELFTEST lanes \(KanbanColumn.all.map { c in "\(c.name)=\(items().count { $0.lane == c.lane })" })")
        check("open", st.isOpen && responder() == "KeyView" && KanbanColumn.all.allSatisfy { first($0.lane) != nil })
        shot("1-board")

        // あなたの番は、開くと質問から見せ、その場で答えられる。答えても、キーは看板が持つ
        if let i = first(.mine, { $0.ticket != nil && !$0.asks.isEmpty }), let a = i.asks.first {
            st.select(i.id)
            await rest(1.5)
            check("ask-first", st.shown == "ask-\(a.id)" && st.entries.count > 3)
            shot("2-ask")
            if let f = field() { window()?.makeFirstResponder(f) } else { check("no-field", false) }
            model.drafts[a.id] = AskDraft(choice: a.choices.first?.key, note: "看板から答えた")
            model.answer(a)
            await rest(2)
            check("answered", !model.asks.contains { $0.id == a.id } && first(.mine) { $0.id == i.id } == nil && responder() == "KeyView")
            let ran = await pick("run-3"); check("run", ran); shot("3-run")
            let reported = await pick("report-"); check("report", reported); shot("4-report")
            let requested = await pick("request"); check("request", requested); shot("5-request")
            key("", 125)
            await rest(0.3)
            check("down", st.shown == st.entries.dropFirst().first)
            // esc で看板に戻り、もう一度で閉じる。閉じたら、ペインがキーを受ける
            key("\u{1b}", 53)
            check("esc", st.isOpen && st.item == nil)
            await rest(0.3)
            key("\u{1b}", 53)
            await rest(0.3)
            check("esc-again", !st.isOpen && responder() == "TerminalNSView")
            // 窓の上の題から
            if let t = i.task {
                st.toggle(task: t)
                await rest(0.6)
                check("strip", st.isOpen && st.item == i.id)
                let e = KanbanEntry.all(i, TaskPageState.shared.page).sure.last { if case .report = $0.what { true } else { false } }
                e?.toPane(i, TaskPageState.shared.page)
                await rest(1.5)
                check("pane", !st.isOpen && ws.panes.contains { if case .viewer(let v) = $0.content { v.file?.hasSuffix(".md") ?? false } else { false } })
            }
        } else { check("no-ask", false) }
        // チケット無しのタスクと、担当が2枚持つときの、分からないもの
        for (name, i) in [("6-loose", first(.doing) { $0.ticket == nil }), ("7-two", first(.doing) { $0.ticket != nil && $0.ticket?.sole != true })] {
            guard let i else { check("no-\(name)", false); continue }
            st.open(i.id)
            await rest(1)
            let all = KanbanEntry.all(i, TaskPageState.shared.page)
            check(name, st.item == i.id && (name == "6-loose" || !all.unsure.isEmpty))
            shot(name)
            st.escape()
        }
        st.unfolded = true
        await rest(0.4); shot("8-unfolded")
        size(640, 600)
        await rest(0.6); shot("9-narrow")
        if let i = first(.done) { st.open(i.id); await rest(0.8); shot("10-narrow-detail") }
        st.close()
        size(1440, 900)
        await rest(0.8)
        // 並べ替え(引く動きそのものは試せないので、置いたことにする)・候補を選ぶ・書き足す
        func todo() -> [String] { items().filter { $0.lane == .todo }.map(\.id) }
        st.open()
        let before = todo()
        st.drop(before[0], on: before[2])
        let want = [before[1], before[2], before[0]] + before.dropFirst(3)
        check("moved-at-once", todo() == want)
        await rest(1)
        check("moved", todo() == want && BoardState.shared.errors.isEmpty)
        st.shift(before[0], -.max / 2)
        await rest(1)
        check("back", todo() == before)
        if let c = first(.candidate) {
            st.drop(c.id, on: before[1])
            await rest(1.5)
            check("picked", todo().prefix(3) == [before[0], c.id, before[1]] && BoardState.shared.errors.isEmpty)
        }
        check("not-doing", !st.drop(first(.doing)?.id ?? "", on: before[0]))
        BoardState.shared.adding = true
        await rest(0.8)
        // 書く窓は別の窓なので、それだけを描いて書き出す
        if let v = NSApp.windows.first(where: { $0.isVisible && !$0.styleMask.contains(.titled) && $0.contentView.map { $0.bounds.height > 100 } ?? false })?.contentView, let r = v.bitmapImageRepForCachingDisplay(in: v.bounds) {
            v.cacheDisplay(in: v.bounds, to: r)
            try? r.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: "\(shots)/11-write.png"))
        } else { check("no-popover", false) }
        BoardState.shared.draft.title = "看板から書いたもの"
        BoardState.shared.add()
        await rest(1.5)
        check("added", !BoardState.shared.adding && items().contains { $0.lane == .todo && $0.title == "看板から書いたもの" })
        shot("12-ordered")
        st.close()
        await rest(0.5)
        // 開け閉めで、主スレッドがふさがる長さと、コマの間(窓が画面の外だと、コマは測れない)
        let frames = FrameWatch()
        for i in 0..<8 {
            let from = CACurrentMediaTime()
            frames.start(window())
            key("j", 38, [.command, .shift])
            await rest(0.5)
            log("SELFTEST frames \(i % 2 == 0 ? "open" : "close") blocked=\(frames.blocked(from, from + 0.5))ms \(frames.stop())")
        }
        // 詳細への行き来
        st.open()
        await rest(0.5)
        for _ in 0..<2 {
            let from = CACurrentMediaTime()
            frames.start(window())
            if let i = first(.doing) { st.select(i.id) }
            await rest(0.5)
            log("SELFTEST frames detail blocked=\(frames.blocked(from, from + 0.5))ms \(frames.stop())")
            st.escape()
            await rest(0.3)
        }
        // 比べるため、ワークスペースの一覧(⌘⇧E)も同じ測り方で
        st.close()
        await rest(0.5)
        for i in 0..<4 {
            let from = CACurrentMediaTime()
            frames.start(window())
            OverviewState.shared.toggle()
            await rest(0.6)
            log("SELFTEST frames overview-\(i % 2 == 0 ? "open" : "close") blocked=\(frames.blocked(from, from + 0.6))ms \(frames.stop())")
        }
        st.open()
        await rest(0.5)
        // ほかの画面を開くと閉じ、⌘W は看板だけを閉じる
        let panes = ws.panes.count
        key("w", 13, [.command])
        await rest(0.3)
        check("cmd-w", !st.isOpen && ws.panes.count == panes)
        st.open(); OverviewState.shared.open()
        check("overview", !st.isOpen)
        OverviewState.shared.close()
        await rest(0.5)
        log("SELFTEST done")
    }

    /// 窓の中の、書ける欄
    private static func field() -> NSView? {
        func find(_ v: NSView) -> NSView? { (v as? NSTextField).flatMap { $0.isEditable && $0.window != nil ? $0 : nil } ?? v.subviews.lazy.compactMap(find).first }
        return NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) }?.contentView.flatMap(find)
    }
}
#endif

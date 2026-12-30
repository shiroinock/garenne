#if DEBUG
import AppKit

extension SelfTest {
    /// 組み立てた(描き直した)看板の札の数
    static var kanbanCards = 0

    /// 看板の速さの試し(GARENNE_SELFTEST=kanban-speed)。中身は、先に `scripts/verify.sh many <置き場>` で用意しておく。
    /// 開く・閉じる・列を送る・詳細への行き来・1件が変わる・ほかのことが変わる、のそれぞれを測る
    /// `loop`(GARENNE_SELFTEST=kanban-loop)なら、開け閉めだけを繰り返す(外から `sample` で、どこに時間がかかるかを見るため)
    static func kanbanSpeed(loop: Bool = false) async {
        let st = KanbanState.shared, board = BoardState.shared, model = SessionsModel.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        /// `f` を始めてから `s` 秒のあいだの、ふさがり・落ちたコマ・組み立てた札
        func measure(_ name: String, _ s: Double = 0.7, _ f: () async -> Void) async {
            let frames = FrameWatch()
            frames.start(window())
            await rest(0.1)
            let from = CACurrentMediaTime(), cards = kanbanCards
            await f()
            await rest(s)
            log("SELFTEST kanban-speed \(name) blocked=\(frames.blocked(from, .infinity)) longest-frame=\(frames.longest(from, .infinity)) late=\(frames.late(from)) cards=\(kanbanCards - cards) \(frames.stop())")
        }
        /// 縦に送れる列(左から)
        func columns() -> [NSScrollView] {
            var found: [NSScrollView] = []
            func walk(_ v: NSView) {
                if let s = v as? NSScrollView, let d = s.documentView, s.frame.width < 400, d.frame.height > s.contentView.bounds.height + 20 { found.append(s) }
                v.subviews.forEach(walk)
            }
            window()?.contentView.map(walk)
            return found.sorted { $0.convert($0.bounds, to: nil).minX < $1.convert($1.bounds, to: nil).minX }
        }
        func cli(_ args: [String], as id: String? = nil) async {
            do { _ = try await GarenneCLI.run(args, env: id.map { ["GARENNE_SESSION_ID": $0] } ?? [:]) } catch { log("SELFTEST BAD cli \(args.first ?? "") \(error.localizedDescription)") }
        }
        log("SELFTEST start")
        SidebarState.shared.close()
        await rest(1)
        window()?.setFrame(NSRect(x: 60, y: 60, width: 1440, height: 900), display: true)
        await rest(4)
        let items = KanbanItem.all(board.board, model)
        log("SELFTEST have \(KanbanColumn.all.map { c in "\(c.name)=\(items.count { $0.lane == c.lane })" })")
        if loop {
            log("SELFTEST loop pid=\(getpid())")
            for _ in 0..<40 { st.open(); await rest(0.2); st.close(); await rest(0.2) }
            return log("SELFTEST done")
        }
        for i in 1...4 {
            await measure("open-\(i)") { st.open() }
            await measure("close-\(i)") { st.close() }
        }
        // 閉じているあいだの重さ(見えていない看板を、描き直していないか)。中身は、変わってから1秒ほど待って取り直される
        for i in 1...3 {
            await measure("closed-other", 2.5) { await cli(["notify", "--up", "--kind", "report", "閉じているあいだの報告 \(i)"], as: model.sessions.first { $0.role == .lead }?.id) }
            // 開けば見える札
            guard let t = (board.board?.tickets ?? []).first(where: { $0.state == .todo }) else { log("SELFTEST BAD no-ticket"); break }
            let title = "閉じて変えた \(i)"
            await measure("closed-edit", 2.5) { await cli(["ticket", "edit", t.id, "--title", title]) }
            if board.board?.tickets.first(where: { $0.id == t.id })?.title != title { log("SELFTEST BAD closed-edit") }
            await measure("open-changed") { st.open() }
            st.close()
            await rest(0.7)
        }
        st.open()
        await rest(1)
        for (i, s) in columns().enumerated() {
            guard let doc = s.documentView else { continue }
            for back in [false, true] {
                await measure("scroll-\(i)-\(back ? "up" : "down")", 0.2) {
                    let from = CACurrentMediaTime(), end = max(0, doc.frame.height - s.contentView.bounds.height)
                    var y = s.contentView.bounds.minY
                    while back ? y > 0 : y < end, CACurrentMediaTime() - from < 3 {
                        y = back ? max(0, y - 40) : min(end, y + 40)
                        s.contentView.scroll(to: NSPoint(x: 0, y: y))
                        s.reflectScrolledClipView(s.contentView)
                        try? await Task.sleep(for: .milliseconds(16))
                    }
                }
            }
        }
        if columns().isEmpty { log("SELFTEST BAD no-columns") }
        for i in 0..<3 {
            let todo = (board.board?.tickets ?? []).filter { $0.state == .todo }
            guard todo.indices.contains(i) else { log("SELFTEST BAD no-ticket"); break }
            // 並びの変わらない、見えている札の題を変える
            let id = todo[i].id, title = "変えた \(todo[i].title)"
            await measure("edit-one", 1) { await cli(["ticket", "edit", id, "--title", title]) }
            if board.board?.tickets.first(where: { $0.id == id })?.title != title { log("SELFTEST BAD edit-one") }
        }
        // チケットは変わらない(知らせとセッションの様子だけが変わる)
        let lead = model.sessions.first { $0.role == .lead }?.id
        for i in 1...3 { await measure("other-change", 1) { await cli(["notify", "--up", "--kind", "report", "測っているあいだの報告 \(i)"], as: lead) } }
        for _ in 1...8 {
            guard let i = items.first(where: { $0.lane == .doing }) else { log("SELFTEST BAD no-doing"); break }
            await measure("detail") { st.select(i.id) }
            await measure("detail-back") { st.escape() }
        }
        // 列を送ってあっても、詳細を見ていても、閉じて開けば看板の頭から(閉じてすぐ開いても)
        for (name, wait) in [("reopened-at-top", 0.6), ("reopened-soon-at-top", 0.1)] {
            for s in columns() {
                s.contentView.scroll(to: NSPoint(x: 0, y: s.contentView.bounds.minY + 60))
                s.reflectScrolledClipView(s.contentView)
            }
            await rest(0.4)
            let sent = columns().map { Int($0.contentView.bounds.minY) }
            if let i = items.first(where: { $0.lane == .doing }) { st.select(i.id) }
            await rest(0.3)
            st.close()
            await rest(wait)
            st.open()
            await rest(0.6)
            let off = columns().map { Int($0.contentView.bounds.minY) }
            let ok = st.item == nil && !sent.isEmpty && sent.allSatisfy { $0 > 0 } && off.count == sent.count && off.allSatisfy { $0 <= 0 }
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) \(sent) → \(off)")
        }
        st.close()
        await rest(0.5)
        log("SELFTEST done")
    }
}
#endif

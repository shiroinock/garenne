#if DEBUG
import AppKit
import Backstage
import SwiftUI

extension SelfTest {
    /// 看板の試し(GARENNE_SELFTEST=kanban)。中身は、先に `scripts/verify.sh kanban <置き場>` で用意しておく(docs/verify/app.md)
    static func kanban() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = KanbanState.shared, ws = Workspace.shared, model = SessionsModel.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func size(_ w: CGFloat, _ h: CGFloat) { window()?.setFrame(NSRect(x: 60, y: 60, width: w, height: h), display: true) }
        func shot(_ name: String) { SelfTest.shoot(window(), "\(shots)/\(name).png") }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            if flags.contains(.command) { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
        }
        func responder() -> String { window()?.firstResponder.map { "\(type(of: $0))" } ?? "-" }
        func check(_ name: String, _ ok: Bool) {
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) open=\(st.isOpen) item=\(st.item ?? "-") shown=\(st.shown ?? "-") responder=\(responder())")
        }
        /// 捨てずに残してある、看板の入れ物が隠れているか(外から順に。隠れていれば、押す・引く・Tab のどれも受けない)
        func tucked() -> [Bool] {
            func walk(_ v: NSView) -> [Bool] { (v is any TuckedHost ? [v.isHidden] : []) + v.subviews.flatMap(walk) }
            return window()?.contentView.map(walk) ?? []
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
        await rest(2)
        check("tucked-before", tucked() == [true, false])
        key("j", 38, [.command, .shift])
        await rest(0.8)
        check("untucked", tucked() == [false, false])
        log("SELFTEST lanes \(KanbanColumn.all.map { c in "\(c.name)=\(items().count { $0.lane == c.lane })" })")
        check("open", st.isOpen && responder() == "KeyView" && KanbanColumn.all.allSatisfy { first($0.lane) != nil })
        shot("1-board")

        // あなたの番は、開くと質問から見せ、その場で答えられる。答えても、キーは看板が持つ
        if let i = first(.mine, { $0.ticket != nil && !$0.asks.isEmpty }), let a = i.asks.first {
            st.select(i.id)
            await rest(1.5)
            check("ask-first", st.shown == "ask-\(a.id)" && st.entries.count > 3)
            // 詳細の後ろの札は、隠れている
            check("tucked-behind", tucked() == [false, true])
            // 閉じてすぐ同じものを開いても、詳細の中身を読み続ける
            st.close()
            await rest(0.1)
            st.open(i.id)
            await rest(0.5)
            check("reopened-soon", st.item == i.id && TaskPageState.shared.watching && tucked() == [false, true])
            shot("2-ask")
            // 質問の説明の文を押して選び、⌘⇧C で引用する(このワークスペースにエージェントのペインが無いので、入れる先が無いと断る)
            if let w = window() {
                func mouse(_ t: NSEvent.EventType) -> NSEvent? {
                    NSEvent.mouseEvent(with: t, location: NSPoint(x: 417, y: w.frame.height - 296), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                       windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)
                }
                // 文は、押すと離すまで中で待つので、離すほうを先に列に入れておく
                let up = mouse(.leftMouseUp), down = mouse(.leftMouseDown)
                up.map { NSApp.postEvent($0, atStart: false) }
                down.map(w.sendEvent)
                await rest(0.3)
                (w.firstResponder as? NSText)?.selectAll(nil)
                await rest(0.2)
                let picked = Quote.shared.picked
                // 字から作ると「コピー」(⌘C)に当たるので、本物のキーと同じに、キーの番号から作る
                if let c = CGEvent(keyboardEventSource: nil, virtualKey: 8, keyDown: true) {
                    c.flags = [.maskCommand, .maskShift]
                    if NSEvent(cgEvent: c).map({ NSApp.mainMenu?.performKeyEquivalent(with: $0) ?? false }) != true { log("SELFTEST BAD quote-menu") }
                }
                await rest(0.5)
                check("quote-text picked=\(picked?.count ?? 0) error=\(model.error ?? "-")", picked?.contains("一覧が短くなる") == true && model.error?.contains("引用を入れるエージェント") == true)
                model.error = nil
            }
            if let f = field() { window()?.makeFirstResponder(f) } else { check("no-field", false) }
            model.drafts[a.id] = AskDraft(choice: a.choices.first?.key, note: "看板から答えた")
            model.answer(a)
            await rest(2)
            check("answered", !model.asks.contains { $0.id == a.id } && first(.mine) { $0.id == i.id } == nil && responder() == "KeyView")
            let ran = await pick("run-3"); check("run", ran); shot("3-run")
            // 実機チェックの画像は、押すと選べて、ほかの項目に移ると、入れるものから外れる
            if let w = window() {
                await DragTest.click(w, CGPoint(x: 471, y: 284))
                await rest(0.5)
                check("pick-shot", PicturePick.shared.shown.count == 1 && st.isOpen)
                _ = await pick("request")
                check("pick-gone", PicturePick.shared.shown.isEmpty)
                PicturePick.shared.clear()
            }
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
            check("esc-again", !st.isOpen && responder() == "TerminalNSView" && tucked().first == true)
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
        // 定期の作業:⌘⇧T で直に開き、↑↓ で選び、中身を読んでからオンにする。オフにし、esc で看板に戻る
        func routines() -> [RoutineCard] { BoardState.shared.board?.routines ?? [] }
        if routines().count >= 2 {
            key("t", 17, [.command, .shift])
            await rest(0.8)
            check("routines", st.isOpen && st.routines && st.item == nil && tucked() == [false, true] && responder() == "KeyView")
            shot("11-routines")
            let was = st.pickedRoutine(routines())?.name
            // はじめに見せたものが、選んだものになる(読めないものが先)
            check("routine-first", was != nil && st.routine == was && routines().first { $0.name == was }?.trouble != nil)
            key("", 125)
            await rest(0.3)
            if was == routines().last?.name { key("", 126); await rest(0.3) }
            check("routine-picked", st.pickedRoutine(routines())?.name != was)
            if let r = routines().first(where: { !$0.on && $0.config != nil }), let c = r.config {
                st.routine = r.name
                await rest(0.4)
                BoardState.shared.turnOn(r, c)
                await rest(1.5)
                check("routine-on", routines().first { $0.name == r.name }?.on == true && BoardState.shared.errors[r.name] == nil)
                shot("12-routine-on")
                if let now = routines().first(where: { $0.name == r.name }) { BoardState.shared.turnOff(now) }
                await rest(1.5)
                check("routine-off", routines().first { $0.name == r.name }?.on == false)
            } else { check("no-off-routine", false) }
            // 長い中身を末尾まで読んでいるあいだに設定が変わったら、見せた中身ではオンにできず、読み直すと先頭から見せる
            func scroll(_ v: NSView) -> NSScrollView? {
                if v.isHidden { return nil }
                if let s = v as? NSScrollView, let h = window()?.frame.height, s.convert(s.bounds, to: nil).contains(NSPoint(x: 700, y: h - 300)) { return s }
                return v.subviews.lazy.compactMap(scroll).first
            }
            func place() -> CGFloat { window()?.contentView.flatMap(scroll)?.contentView.bounds.origin.y ?? -1 }
            if let old = routines().first(where: { !$0.on && $0.config != nil }), let c = old.config, let home = ProcessInfo.processInfo.environment["XDG_CONFIG_HOME"] {
                let file = "\(home)/garenne/routines/\(old.name).toml", text = (try? String(contentsOfFile: file, encoding: .utf8)) ?? ""
                func write(_ first: String) {
                    let goal = ([first] + (1...80).map { "見本の行 \($0)" }).joined(separator: "\\n")
                    let lines = text.split(separator: "\n").map { $0.hasPrefix("goal") ? "goal = \"\(goal)\"" : String($0) }
                    try? (lines.joined(separator: "\n") + "\n").write(toFile: file, atomically: true, encoding: .utf8)
                }
                func now() -> RoutineCard? { routines().first { $0.name == old.name } }
                write("前の中身")
                // 見せた中身と違うので断られ、一覧が読み直される
                BoardState.shared.turnOn(old, c)
                await rest(1.5)
                BoardState.shared.forget(old.name)
                st.routine = routines().first { $0.name != old.name }?.name
                await rest(0.3)
                st.routine = old.name
                await rest(0.5)
                if let s = window()?.contentView.flatMap(scroll), let seen = now()?.config, let w = window() {
                    s.contentView.scroll(to: NSPoint(x: 0, y: (s.documentView?.frame.height ?? 0) - s.contentView.bounds.height))
                    s.reflectScrolledClipView(s.contentView)
                    await rest(0.4)
                    let down = place()
                    write("変わった中身")
                    BoardState.shared.turnOn(old, seen)
                    await rest(1.5)
                    let refused = now()?.on == false && BoardState.shared.errors[old.name] != nil && place() > 100
                    shot("12-routine-changed")
                    // 末尾の「変わった中身を見る」を、下から探して押す
                    for y in stride(from: w.frame.height - 16, to: w.frame.height - 160, by: -10) where place() > 1 { await DragTest.click(w, CGPoint(x: 1120, y: y)); await rest(0.25) }
                    check("routine-reread \(Int(down))→\(Int(place()))", down > 100 && refused && abs(place()) < 1 && now()?.on == false && BoardState.shared.errors[old.name] == nil
                        && now()?.config?.goal.hasPrefix("変わった中身") == true)
                    shot("12-routine-reread")
                } else { check("no-detail", false) }
            } else { check("no-long-routine", false) }
            size(640, 600)
            await rest(0.6); shot("13-routines-narrow")
            size(1440, 900)
            await rest(0.6)
            key("\u{1b}", 53)
            await rest(0.4)
            check("routines-esc", st.isOpen && !st.routines && tucked() == [false, false])
            st.showRoutines()
            await rest(0.3)
            key("t", 17, [.command, .shift])
            await rest(0.5)
            check("routines-closed", !st.isOpen)
            // 閉じて開けば、看板から
            st.open()
            await rest(0.5)
            check("routines-reset", st.isOpen && !st.routines)
            st.close()
            await rest(0.4)
        } else { check("no-routines", false) }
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
        // 2枚持つ担当がペインで待つと、どちらのチケットも動かさず、1枚の札にする
        let two = first(.doing) { $0.ticket != nil && $0.ticket?.sole != true }?.task
        if let t = model.tasks.first(where: { $0.id == two }), let s = t.sessions.first {
            let mine = KanbanItem.all(BoardState.shared.board, asks: [], blocked: [s], tasks: model.tasks).filter { $0.lane == .mine }
            check("pane-card", mine.map(\.id) == ["pane-\(s)"] && mine.first?.title == KanbanText.blocked(t.title))
        } else { check("no-two", false) }
        st.unfolded = true
        await rest(0.4); shot("8-unfolded")
        size(640, 600)
        await rest(0.6); shot("9-narrow")
        if let i = first(.done) { st.open(i.id); await rest(0.8); shot("10-narrow-detail") }
        st.close()
        size(1440, 900)
        await rest(0.8)
        // 並べ替え・候補を選ぶ・書き足す
        func todo() -> [String] { items().filter { $0.lane == .todo }.map(\.id) }
        st.open()
        let before = todo()
        await rest(0.8)
        // どの列の札も、窓が手前に無くても、1回のクリックで詳細が開く(幅 1440 の窓での、それぞれの列の1枚目)
        for (lane, x, y) in [(KanbanColumn.Lane.candidate, 150.0, 180.0), (.todo, 430, 180), (.doing, 720, 180), (.done, 1230, 158)] {
            guard let w = window(), let want = first(lane) else { check("no-card-\(lane)", false); continue }
            await DragTest.click(w, CGPoint(x: x, y: y))
            await rest(0.4)
            check("click-\(lane)", st.item == want.id)
            if st.item != nil { st.escape() }
            await rest(0.3)
        }
        // 札をマウスで引く(幅 1440 の窓での、TODO の1枚目から3枚目へ)
        if let w = window() {
            // 引き始めない Mac があるので、わけを見分ける:押す所が画面の外にあるか、奥の口をわざと通したあとか
            let card = CGPoint(x: 430, y: 180)
            var began: [String] = []
            func attempt(_ name: String) async {
                began.append("\(name)=\(await DragTest.begins(w, card, name))")
                await rest(0.5)
                if st.item != nil { st.escape(); await rest(0.3) }
            }
            await attempt("いまの所")
            DragTest.onScreen(w)
            await rest(0.3)
            await attempt("画面の中")
            check("drag-held", DragTest.holds(w))
            await attempt("わざと通したあと")
            log("SELFTEST drag-why \(began)")
            let d = await DragTest.drag(w, CGPoint(x: 430, y: 180), CGPoint(x: 430, y: 360))
            await rest(1)
            log("SELFTEST drag \(d) order=\(todo().prefix(4).map { before.firstIndex(of: $0) ?? -1 })")
            check("dragged", d.began && d.dropped && st.item == nil && todo().prefix(3) == [before[1], before[2], before[0]])
            st.shift(before[0], -.max / 2)
            await rest(1)
        }
        st.drop(before[0], on: before[2])
        let want = [before[1], before[2], before[0]] + before.dropFirst(3)
        check("moved-at-once", todo() == want)
        await rest(1)
        check("moved", todo() == want && BoardState.shared.errors.isEmpty)
        st.shift(before[0], -.max / 2)
        await rest(1)
        check("back", todo() == before)
        // 送っている途中に続けて動かしても、あとの順が残る
        st.drop(before[0], on: before[1])
        st.drop(before[2], on: before[1])
        await rest(1.5)
        BoardState.shared.wake()
        await rest(0.5)
        check("moved-twice", todo() == [before[2], before[1], before[0]] + before.dropFirst(3) && BoardState.shared.errors.isEmpty)
        st.drop(before[2], on: before[0])
        await rest(1)
        st.drop(before[0], on: before[1])
        await rest(1)
        check("back-again", todo() == before)
        if let c = first(.candidate) {
            st.drop(c.id, on: before[1])
            await rest(1.5)
            check("picked", todo().prefix(3) == [before[0], c.id, before[1]] && BoardState.shared.errors.isEmpty)
        }
        check("not-doing", !st.drop(first(.doing)?.id ?? "", on: before[0]))
        // 続けて選んでも、置いた順に入る
        let both = items().filter { $0.lane == .candidate }.prefix(2).map(\.id)
        for id in both { st.drop(id, on: before[0]) }
        check("picked-at-once", todo().prefix(3) == both + [before[0]])
        await rest(2)
        check("picked-twice", todo().prefix(3) == both + [before[0]] && BoardState.shared.errors.isEmpty)
        // 候補に戻す(TODO の1枚目を引いて、候補の列に置く)
        if let w = window(), let id = todo().first {
            let d = await DragTest.drag(w, CGPoint(x: 430, y: 180), CGPoint(x: 150, y: 180))
            await rest(1.5)
            check("withdrawn", d.began && d.dropped && !todo().contains(id) && items().contains { $0.id == id && $0.lane == .candidate } && BoardState.shared.errors.isEmpty)
        }
        // 右クリックと、詳細のボタンでも戻せる
        if let w = window(), let id = todo().first {
            let found = DragTest.choose(w, CGPoint(x: 430, y: 180), KanbanText.unpick)
            await rest(1.5)
            check("withdrawn-menu", found && !todo().contains(id) && items().contains { $0.id == id && $0.lane == .candidate })
        }
        if let w = window(), let id = todo().first {
            st.select(id)
            await rest(0.8)
            // 題のすぐ下のボタン
            await DragTest.click(w, CGPoint(x: 379, y: 167))
            await rest(1.5)
            check("withdrawn-button", st.item == id && !todo().contains(id) && items().contains { $0.id == id && $0.lane == .candidate })
            st.escape()
            await rest(0.5)
        }
        // 取りやめる:確かめを出してから。詳細を離れると、確かめは引っ込む。取りやめたら、看板に戻る
        if let i = items().last(where: { $0.lane == .candidate }), let t = i.ticket {
            let board = BoardState.shared
            st.select(i.id)
            await rest(0.5)
            board.cancelling = t
            await rest(0.3); shot("14-cancel")
            st.escape()
            let left = board.cancelling == nil
            // 定期の作業へ移っても、引っ込む
            st.select(i.id)
            board.cancelling = t
            st.showRoutines()
            check("cancel-left", left && board.cancelling == nil)
            st.escape()
            st.select(i.id)
            await rest(0.4)
            board.cancel(t)
            await rest(1.5)
            check("cancelled", st.isOpen && st.item == nil && !items().contains { $0.id == i.id } && board.errors[t.id] == nil)
        } else { check("no-candidate", false) }
        st.writing = true
        await rest(0.8)
        BoardState.shared.draft.title = "看板から書いたもの"
        await rest(0.5)
        // 書く窓は別の窓なので、それだけを書き出す
        SelfTest.shoot(NSApp.windows.first { $0.isVisible && !$0.styleMask.contains(.titled) && $0.contentView.map { $0.bounds.height > 100 } ?? false }, "\(shots)/11-write.png")
        BoardState.shared.add()
        await rest(1.5)
        check("added", !st.writing && items().contains { $0.lane == .todo && $0.title == "看板から書いたもの" })
        shot("12-ordered")
        st.close()
        await rest(0.5)
        // 開け閉めで、主スレッドがふさがる長さと、コマの間(窓が隠れていると、コマは測れないことがある)
        let frames = FrameWatch()
        for i in 0..<8 {
            let from = CACurrentMediaTime()
            frames.start(window())
            key("j", 38, [.command, .shift])
            await rest(0.5)
            log("SELFTEST frames \(i % 2 == 0 ? "open" : "close") blocked=\(frames.blocked(from, from + 0.5))ms \(frames.stop())")
        }
        // 何度開け閉めしても(閉じかけで開き直しても)、閉じたらペインがキーを受ける
        var lost: [String] = []
        for i in 0..<24 {
            st.open(i % 3 == 0 ? items().first?.id : nil)
            await rest(i % 2 == 0 ? 0.05 : 0.25)
            st.close()
            if i % 4 == 3 { await rest(0.04); st.open(); await rest(0.04); st.close() }
            await rest(0.4)
            if let w = window(), w.firstResponder === w { lost.append("\(i):\(responder())") }
        }
        log("SELFTEST \(lost.isEmpty ? "ok" : "BAD") keys-back lost=\(lost)")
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
        check("no-real-drag", Backstage.escaped.isEmpty)
        log("SELFTEST done")
    }

    /// 窓の中の、書ける欄
    private static func field() -> NSView? {
        func find(_ v: NSView) -> NSView? { (v as? NSTextField).flatMap { $0.isEditable && $0.window != nil ? $0 : nil } ?? v.subviews.lazy.compactMap(find).first }
        return NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) }?.contentView.flatMap(find)
    }
}
#endif

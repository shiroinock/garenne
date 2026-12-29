#if DEBUG
import AppKit

/// コマンドパレットの試し(GARENNE_SELFTEST=palette)
@MainActor
enum PaletteTest {
    static func run() { Task { await steps() } }
    /// 切り替えの画面の2つのビューと大きさ(GARENNE_SELFTEST=views)
    static func views() { Task { await viewSteps() } }

    private static func steps() async {
        let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"]
        let st = PaletteState.shared, ws = Workspace.shared
        func window() -> NSWindow? { NSApp.windows.first { AppDelegate.isMain($0) && $0.isVisible } }
        func wait(_ ms: Int) async { try? await Task.sleep(for: .milliseconds(ms)) }
        func check(_ what: String, _ ok: Bool) {
            SelfTest.log("SELFTEST \(ok ? "ok" : "BAD") \(what)"
                + (ok ? "" : " open=\(st.isOpen) query=\(st.query) selected=\(st.selected ?? "-") panes=\(ws.panes.count) responder=\(String(describing: window()?.firstResponder))"))
        }
        func shot(_ name: String) { if let shots { SelfTest.shoot(window(), "\(shots)/\(name).png") } }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            // 作ったキーは、⇧ 付きのときの字が本物と違い、別のメニューに当たる。本物と同じ作り方をする(ほかのアプリには送らない)
            if flags.contains([.command, .shift]) {
                guard let c = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true) else { return }
                c.flags = [.maskCommand, .maskShift]
                if NSEvent(cgEvent: c).map({ NSApp.mainMenu?.performKeyEquivalent(with: $0) ?? false }) != true { SelfTest.log("SELFTEST BAD menu \(chars)") }
                return
            }
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0,
                                                            windowNumber: w.windowNumber, context: nil, characters: chars,
                                                            charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            if flags.contains(.command) { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
        }
        func field() -> NSTextView? { window()?.firstResponder as? NSTextView }
        func open() async {
            key("p", 35, [.command, .shift])
            for _ in 0..<40 where field() == nil { await wait(50) }
            await wait(300)
        }
        func type(_ s: String) async {
            field()?.insertText(s, replacementRange: NSRange(location: NSNotFound, length: 0))
            await wait(200)
        }

        await wait(4000)
        SelfTest.front(window())
        // メニューに出ているものが、キーごと一覧と揃っているか
        var items: [String: NSMenuItem] = [:]
        func walk(_ m: NSMenu?) { for i in m?.items ?? [] { items[i.title] = i; walk(i.submenu) } }
        walk(NSApp.mainMenu)
        for c in Commands.all where c.place != nil {
            let i = items[c.title]
            check("menu \(c.id)", i != nil && (i?.keyEquivalent.isEmpty ?? true) == (c.key == nil))
        }
        check("ids", Set(Commands.all.map(\.id)).count == Commands.all.count)
        let keys = Commands.all.compactMap(\.key?.label)
        check("keys", Set(keys).count == keys.count)

        await open()
        check("opened", st.isOpen && field() != nil && st.selected != nil)
        shot("1-open")
        key(String(UnicodeScalar(NSDownArrowFunctionKey)!), 125)
        await wait(200)
        let second = st.selected
        key(String(UnicodeScalar(NSUpArrowFunctionKey)!), 126)
        await wait(200)
        check("moves", second != nil && st.selected != second)

        // 英語・ローマ字・ひらがな・変換中の字で当たる
        for (q, want) in [("split", "split-right"), ("migi", "split-right"), ("sitani", "split-down"), ("shitani", "split-down"),
                          ("わける", "split-right"), ("wa-kusupe-su", "overview"), ("ko-dekkusu", "start-codex"), ("innyou", "quote"), ("ワーク", "overview"), ("看板", "kanban"), ("close pane", "close-pane")] {
            field()?.selectAll(nil)
            await type(q)
            check("query \(q)", st.query == q && st.selected == want)
        }
        shot("2-filter")
        field()?.selectAll(nil)
        field()?.setMarkedText("みぎ", selectedRange: NSRange(location: 2, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        await wait(200)
        check("composing", st.query == "みぎ" && st.selected == "split-right" && field()?.hasMarkedText() == true)
        field()?.unmarkText()
        field()?.selectAll(nil)
        await type("zzz")
        check("nothing", st.selected == nil)
        key("\r", 36)
        await wait(200)
        check("nothing-runs", st.isOpen)

        // 使えないものは、キーでも選べない
        field()?.selectAll(nil)
        await type("next pane")
        check("not-ready", ws.panes.count > 1 || st.selected == nil)
        shot("3-not-ready")

        // 使うと閉じて、ペインにキーが戻り、次に開くと上に出る
        field()?.selectAll(nil)
        await type("migi")
        let before = ws.panes.count
        key("\r", 36)
        await wait(1500)
        check("ran", !st.isOpen && ws.panes.count == before + 1 && window()?.firstResponder is TerminalNSView)
        await open()
        check("recent", st.recent.first == "split-right" && st.selected == "split-right" && st.query.isEmpty)
        shot("4-recent")
        // ⌘W は、後ろのペインでなくパレットを閉じる
        key("w", 13, .command)
        await wait(500)
        check("close-keeps-pane", !st.isOpen && ws.panes.count == before + 1)
        // ⌘P と入れ替わる
        await open()
        key("p", 35, .command)
        await wait(500)
        check("switcher", !st.isOpen && SwitcherState.shared.isOpen)
        shot("5-switcher")
        await open()
        check("back", st.isOpen && !SwitcherState.shared.isOpen)
        key("\u{1b}", 53)
        await wait(500)
        check("escaped", !st.isOpen && window()?.firstResponder is TerminalNSView)
        // 開いたまま、キーでほかの画面を出したら、パレットは閉じる
        for (name, c, code, shown) in [("board", "t", UInt16(17), { SidebarState.shared.isOpen }), ("kanban", "j", 38, { KanbanState.shared.isOpen }),
                                       ("overview", "e", 14, { OverviewState.shared.isOpen }), ("answer", "a", 0, { AnswerState.shared.isOpen })] as [(String, String, UInt16, () -> Bool)] {
            await open()
            key(c, code, [.command, .shift])
            await wait(900)
            check("over-\(name)", !st.isOpen && shown())
            SidebarState.shared.close()
            KanbanState.shared.close()
            OverviewState.shared.close()
            AnswerState.shared.close()
            await wait(900)
        }
        // 後ろの画面は閉じず、パレットだけを閉じると、その画面にキーが戻る
        for (name, show, shown, hide) in [
            ("answer", { AnswerState.shared.open() }, { AnswerState.shared.isOpen }, { AnswerState.shared.close() }),
            ("kanban", { KanbanState.shared.open() }, { KanbanState.shared.isOpen }, { KanbanState.shared.close() }),
            ("overview", { OverviewState.shared.open() }, { OverviewState.shared.isOpen }, { OverviewState.shared.close() }),
        ] as [(String, @MainActor () -> Void, @MainActor () -> Bool, @MainActor () -> Void)] {
            show()
            await wait(1200)
            let had = window()?.firstResponder
            await open()
            check("behind-\(name)", st.isOpen && shown() && field() != nil)
            key("\u{1b}", 53)
            await wait(500)
            check("back-to-\(name)", !st.isOpen && shown() && had != nil && window()?.firstResponder === had)
            hide()
            await wait(900)
        }
        // 答えるモードの上から「ペインを閉じる」を使うと、メニューと同じく、答えるモードだけが閉じる
        AnswerState.shared.open()
        await wait(1200)
        let panes = ws.panes.count
        await open()
        shot("6-over-answer")
        check("next-ready", Commands.all.first { $0.id == "next-pane" }?.isReady() == true)
        await type("close pane")
        key("\r", 36)
        await wait(1200)
        check("close-over-answer", !AnswerState.shared.isOpen && ws.panes.count == panes)
        // 選んであった文は、パレットから引用しても読める
        if let content = window()?.contentView {
            let text = NSTextView(frame: NSRect(x: 0, y: 0, width: 80, height: 20))
            text.string = "選んだ文"
            content.addSubview(text)
            window()?.makeFirstResponder(text)
            text.selectAll(nil)
            await open()
            text.setSelectedRange(NSRange(location: 0, length: 0))
            key("\u{1b}", 53)
            check("held", Quote.shared.picked == "選んだ文")
            text.removeFromSuperview()
            await wait(900)
            check("released", Quote.shared.picked != "選んだ文")
        }
        // 看板を開いて書き足す欄を出す。すぐに題を打てる(ペインからでも、看板の上からでも)
        let draft = BoardState.shared.draft
        for name in ["pane", "kanban"] {
            await open()
            await type("add todo")
            key("\r", 36)
            await wait(1500)
            check("write-todo-\(name)", KanbanState.shared.isOpen && KanbanState.shared.writing)
            let editing = NSApp.windows.filter { !AppDelegate.isMain($0) }.compactMap { $0.firstResponder as? NSTextView }.first { $0.isEditable }
            editing?.insertText("abc", replacementRange: NSRange(location: NSNotFound, length: 0))
            await wait(300)
            check("write-todo-typed-\(name)", editing != nil && BoardState.shared.draft.title == "abc")
            shot("7-write-\(name)")
            BoardState.shared.draft = draft
            KanbanState.shared.writing = false
            await wait(700)
        }
        KanbanState.shared.close()
        await wait(500)
        SelfTest.log("SELFTEST done")
    }

    private static func viewSteps() async {
        let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"]
        let st = SwitcherState.shared, ws = Workspace.shared
        func window() -> NSWindow? { NSApp.windows.first { AppDelegate.isMain($0) && $0.isVisible } }
        func wait(_ ms: Int) async { try? await Task.sleep(for: .milliseconds(ms)) }
        func check(_ what: String, _ ok: Bool) {
            SelfTest.log("SELFTEST \(ok ? "ok" : "BAD") \(what)" + (ok ? "" : " open=\(st.isOpen) view=\(st.view) query=\(st.query) selected=\(st.selected ?? "-") infos=\(st.terminals)"))
        }
        func shot(_ name: String) { if let shots { SelfTest.shoot(window(), "\(shots)/\(name).png") } }
        func field() -> NSTextView? { window()?.firstResponder as? NSTextView }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                            context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            w.sendEvent(e)
        }
        let left = String(UnicodeScalar(NSLeftArrowFunctionKey)!)
        func open() async {
            st.open()
            for _ in 0..<40 where field() == nil { await wait(50) }
            await wait(700)
        }

        await wait(4000)
        // 何かを動かしているシェルと、待っているシェルを、1つずつデタッチする
        for line in ["cd /tmp && sleep 600\n", nil] {
            ws.split(.horizontal)
            await wait(3000)
            if let line { (window()?.firstResponder as? TerminalNSView)?.insertText(line, replacementRange: NSRange(location: NSNotFound, length: 0)) }
            await wait(1000)
            ws.detachFocused()
        }
        check("detached", ws.detached.count == 2)
        await open()
        check("agents-first", st.view == .agents && field() != nil)
        shot("1-agents")
        // ← → では移らない
        key(left, 123)
        await wait(300)
        check("arrow-stays", st.view == .agents)
        key("\t", 48)
        await wait(300)
        check("tab-terminals", st.view == .terminals && st.selected?.hasPrefix("#detached-") == true)
        check("infos", ws.detached.allSatisfy { st.terminals[$0]?.folder != nil && st.terminals[$0]?.used != nil }
            && st.terminals.values.filter { $0.running == "sleep 600" }.count == 1)
        shot("2-terminals")
        key("\u{19}", 48, .shift)
        await wait(300)
        check("back-tab", st.view == .agents)
        // ← は、文の中を動く。tab は移り、打った文字は残る
        field()?.insertText("sleep", replacementRange: NSRange(location: NSNotFound, length: 0))
        await wait(300)
        key(left, 123)
        await wait(200)
        check("caret", st.view == .agents && field()?.selectedRange().location == 4)
        shot("3-counts")
        key("\t", 48)
        await wait(300)
        check("tab", st.view == .terminals && st.query == "sleep" && st.selected != nil)
        // 変換中は奪わない
        field()?.selectAll(nil)
        field()?.setMarkedText("たん", selectedRange: NSRange(location: 2, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
        await wait(200)
        check("composing", st.query == "たん" && field()?.hasMarkedText() == true)
        field()?.unmarkText()
        field()?.selectAll(nil)
        field()?.insertText("sleep", replacementRange: NSRange(location: NSNotFound, length: 0))
        await wait(300)
        let panes = ws.panes.count
        key("\r", 36)
        await wait(1500)
        check("attached", !st.isOpen && ws.panes.count == panes + 1 && ws.detached.count == 1)
        await open()
        check("reopened", st.view == .agents && st.query.isEmpty)
        // 大きさの見本と、いちばん狭い窓
        for (name, size) in [("a-60-70", PickerSize()), ("b-50-60", PickerSize(width: 0.5, height: 0.6))] {
            st.close()
            PickerSize.current = size
            await open()
            shot("4-size-\(name)")
        }
        PickerSize.current = PickerSize()
        if let w = window() {
            w.setContentSize(NSSize(width: 420, height: 360))
            await wait(800)
            let fit = PickerSize.current.fit(w.contentLayoutRect.size)
            check("narrow", fit.width + PickerSize.margin * 2 <= w.contentLayoutRect.width && fit.height + PickerSize.top <= w.contentLayoutRect.height)
            shot("5-narrow")
        }
        SelfTest.log("SELFTEST done")
    }
}
#endif

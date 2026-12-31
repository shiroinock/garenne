#if DEBUG
import AppKit
import GhosttyKit

/// コマンドパレットの試し(GARENNE_SELFTEST=palette)
@MainActor
enum PaletteTest {
    static func run() { Task { await steps() } }
    /// 切り替えの画面の2つのビューと大きさ(GARENNE_SELFTEST=views)
    static func views() { Task {
 await viewSteps() } }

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
        // 絞り込んでも、並びと見出しは変わらず、合わないものだけが消える。選ばれるのは、上とは限らない、いちばんよく合う行
        let every = PaletteOverlay.sections("", recent: st.recent)
        await type("ぺいん")
        let left = PaletteOverlay.sections(st.query, recent: st.recent)
        let kept = Set(left.flatMap(\.commands).map(\.id))
        check("filter-keeps-order", left.count > 1 && kept.count < every.flatMap(\.commands).count
            && left.map(\.title) == every.filter { $0.commands.contains { kept.contains($0.id) } }.map(\.title)
            && left.flatMap(\.commands).map(\.id) == every.flatMap(\.commands).map(\.id).filter { kept.contains($0) })
        check("filter-best", st.selected == "close-pane" && left.first?.commands.first?.id != "close-pane")
        shot("4-recent-filter")
        field()?.selectAll(nil)
        field()?.deleteBackward(nil)
        await wait(200)
        check("filter-cleared", st.query.isEmpty && st.selected == "split-right")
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
        for (name, c, code, shown) in [("routines", "t", UInt16(17), { KanbanState.shared.isOpen && KanbanState.shared.routines }), ("kanban", "j", 38, { KanbanState.shared.isOpen }),
                                       ("overview", "e", 14, { OverviewState.shared.isOpen }), ("answer", "a", 0, { AnswerState.shared.isOpen })] as [(String, String, UInt16, () -> Bool)] {
            await open()
            key(c, code, [.command, .shift])
            await wait(900)
            check("over-\(name)", !st.isOpen && shown())
            KanbanState.shared.close()
            OverviewState.shared.close()
            AnswerState.shared.close()
            await wait(900)
        }
        // 看板の上に載っていても、⌘⇧T でパレットが閉じ、看板が定期の作業に替わる
        KanbanState.shared.open()
        await wait(600)
        await open()
        key("t", 17, [.command, .shift])
        await wait(900)
        check("routines-behind", !st.isOpen && KanbanState.shared.isOpen && KanbanState.shared.routines)
        KanbanState.shared.close()
        await wait(900)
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
        // 答えるモードの上に重ねたまま、⌘[ ⌘] で後ろの列に移ると、パレットは閉じる(開いたままキーだけ取られないように)
        AnswerState.shared.open()
        await wait(1200)
        for (name, c, code) in [("back", "[", UInt16(33)), ("next", "]", 30)] {
            await open()
            key(c, code, .command)
            await wait(600)
            // 行き先が無ければ(質問の相手のターミナルが無い)、何も起きず、パレットがキーを受けたまま
            let stays = name == "next" && AnswerState.shared.partner == nil
            check("answer-\(name)-closes", AnswerState.shared.isOpen && (stays ? st.isOpen && field() != nil : !st.isOpen))
            st.close()
        }
        // パレットを閉じる呼び出しを忘れた移り方が無いか(質問が無い置き場でも見る)
        for (name, go) in [("list", { AnswerState.shared.toList() }), ("question", { AnswerState.shared.toQuestion() }), ("terminal", { AnswerState.shared.toTerminal() })] as [(String, @MainActor () -> Void)] {
            await open()
            go()
            await wait(300)
            check("answer-to-\(name)-closes", !st.isOpen || (name == "terminal" && AnswerState.shared.partner == nil && field() != nil))
            st.close()
        }
        AnswerState.shared.close()
        await wait(900)
        // 答えるモードの上から「右に分ける」を使うと、メニューと同じく、見ている質問をペインに出す。⌘D を押しても、パレットは残らない
        for by in ["palette", "key"] {
            AnswerState.shared.open()
            await wait(1200)
            check("ask-ready-\(by)", AnswerState.shared.canMove)
            await open()
            if by == "palette" {
                await type("split right")
                key("\r", 36)
            } else { key("d", 2, .command) }
            await wait(2500)
            func asks() -> [Pane] { ws.panes.filter { if case .ask = $0.content { true } else { false } } }
            check("ask-out-\(by)", !st.isOpen && !AnswerState.shared.isOpen && asks().count == 1)
            // 質問のペインには止めるものが無いので、⌘W でも ⌘⇧W でも聞かずに閉じ、質問は残る
            if let p = asks().first {
                let away = ws.detached.count, left = SessionsModel.shared.asks.count
                ws.focus(space: ws.current, pane: p.id)
                await wait(300)
                by == "palette" ? ws.closeFocused() : StopAsk.shared.pane()
                await wait(900)
                check("ask-closed-\(by)", asks().isEmpty && !StopAsk.shared.isOpen && ws.detached.count == away && SessionsModel.shared.asks.count == left && left > 0)
            }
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
        // キーの無い操作も、選んだとおりに動く
        func use(_ query: String) async {
            await open()
            await type(query)
            key("\r", 36)
            await wait(600)
        }
        for (query, id) in [("status bar", "status-bar"), ("notifications", "notify")] {
            let was = Commands.all.first { $0.id == id }?.isOn?()
            await use(query)
            check("toggle-\(id)", was != nil && Commands.all.first { $0.id == id }?.isOn?() == was.map { !$0 })
            await use(query)
            check("toggle-back-\(id)", Commands.all.first { $0.id == id }?.isOn?() == was)
        }
        await use("rename workspace")
        await wait(900)
        let box = window()?.attachedSheet?.firstResponder as? NSTextView
        check("rename-asks", box != nil)
        box?.selectAll(nil)
        box?.insertText("新しい名前", replacementRange: box?.selectedRange() ?? NSRange(location: 0, length: 0))
        await wait(300)
        check("rename-press", press("変える"))
        await wait(900)
        check("renamed", ws.space.name == "新しい名前")
        // 重ねた画面の上から立てたエージェントが、後ろに隠れない
        for (query, agent, over) in [("start claude", Agent.claude, { KanbanState.shared.open() }), ("start codex", .codex, { OverviewState.shared.open() })] as [(String, Agent, @MainActor () -> Void)] {
            let before = Set(SessionsModel.shared.sessions.map(\.id))
            over()
            await wait(1200)
            await use(query)
            func made() -> String? { SessionsModel.shared.sessions.first { !before.contains($0.id) && $0.agent == agent }?.id }
            for _ in 0..<40 where made() == nil { await wait(250) }
            await wait(1500)
            check("started-\(agent.rawValue)", made() != nil && ws.panes.contains { $0.content == .session(made() ?? "-") } && !KanbanState.shared.isOpen && !OverviewState.shared.isOpen)
        }
        // 看板を開いて書き足す欄を出す。すぐに題を打てる(ペインからでも、看板の上からでも)
        let draft = BoardState.shared.draft
        for name in ["pane", "kanban", "detail"] {
            if name == "detail" {
                // 詳細を見ていても、列に戻って欄が出る
                let item = KanbanItem.all(BoardState.shared.board, SessionsModel.shared).first?.id
                KanbanState.shared.open(item)
                await wait(1200)
                check("detail-open", item != nil && KanbanState.shared.item == item)
            }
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
        // 10 個目からのワークスペースも、名前で探せる
        let spaces = ws.spaces.count
        while ws.spaces.count < 10 { ws.newSpace() }
        ws.rename(ws.spaces[9].id, "とおばんめ")
        ws.switchTo(index: 0)
        await wait(3000)
        await open()
        await type("とおばんめ")
        key("\r", 36)
        await wait(1000)
        check("tenth", ws.current == ws.spaces[9].id)
        while ws.spaces.count > spaces, let last = ws.spaces.last { ws.closeSpace(last.id) }
        await wait(500)
        await SheetTest.steps()
        SelfTest.log("SELFTEST done")
    }

    /// 出ている札の、名前のボタンを押す(人と同じ道で閉じる。値を書き換えて消すと、SwiftUI が画面を組み直している途中で閉じる
    /// 動きが始まり、AppKit の中で落ちることがある)
    private static func press(_ title: String) -> Bool {
        func find(_ v: NSView) -> NSButton? { (v as? NSButton).flatMap { $0.title == title ? $0 : nil } ?? v.subviews.lazy.compactMap(find).first }
        guard let b = NSApp.windows.first(where: { AppDelegate.isMain($0) })?.attachedSheet?.contentView.flatMap(find) else { return false }
        b.performClick(nil)
        return true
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
            if let line, let p = ws.focusedPane, let surface = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface {
                line.withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
            }
            await wait(1000)
            ws.closeFocused()
        }
        check("detached", ws.detached.count == 2)
        await open()
        check("agents-first", st.view == .agents && field() != nil)
        // 行にポインタを置いたときの説明(窓は裏では出せないので、文で見る)
        let hints = SessionsModel.shared.sessions.filter { $0.picked != nil }.map { ($0.picked ?? "-", SessionRow(session: $0, name: $0.name).hint) }
        let launched = SessionsModel.shared.sessions.filter { !$0.isPane }
        check("picked", !hints.isEmpty && hints.count == launched.count && hints.allSatisfy { $1.contains($0) })
        for h in hints { SelfTest.log("SELFTEST picked-text \(h.1.replacingOccurrences(of: "\n", with: " / "))") }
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
        SelfTest.log("SELFTEST composing string=\(field()?.string ?? "-") marked=\(field()?.hasMarkedText() == true)")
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
        // エージェントがいるペイン:本体が立てたものも、シェルで人が立てたものも、⌘W では止まらず、エージェントのビューに出る
        st.close()
        await wait(700)
        let m = SessionsModel.shared
        func runs(_ id: String) -> Bool { m.sessions.contains { $0.id == id && $0.state == "running" && !$0.isStopped } }
        func listed(_ id: String) -> Bool { SwitchTree.make(m.sessions, tasks: m.tasks, query: "").contains { $0.id == id } }
        if let s = m.sessions.first(where: { $0.role == .implement && !$0.isEnded }) {
            ws.split(.horizontal)
            await wait(2500)
            m.show(s)
            await wait(1500)
            check("agent-shown", ws.focusedPane?.content == .session(s.id))
            ws.closeFocused()
            await wait(2500)
            check("agent-kept", !ws.panes.contains { $0.content == .session(s.id) } && runs(s.id) && listed(s.id))
            m.show(s)
            await wait(1500)
            check("agent-back", ws.focusedPane?.content == .session(s.id))
            ws.closeFocused()
            await wait(1000)
        } else { check("agent", false) }
        ws.split(.horizontal)
        await wait(3000)
        if let p = ws.focusedPane, let surface = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface {
            // 試しのシェルは PATH を作り直すので、ラッパーを名指しする
            "\"$GARENNE_WRAP_DIR/claude\" || claude\n".withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
        }
        for _ in 0..<40 where !m.sessions.contains(where: { $0.isPane && !$0.isEnded }) { await wait(250) }
        if let s = m.sessions.first(where: { $0.isPane && !$0.isEnded }) {
            let had = ws.detached.count
            ws.closeFocused()
            await wait(2500)
            check("shell-agent-kept", ws.detached.count == had + 1 && ws.detachedShell(of: s) != nil && runs(s.id) && listed(s.id))
            // エージェントがいるものは、ターミナルのビューには出ない
            check("shell-agent-not-idle", !SwitchTree.terminals(m.sessions, detached: ws.detached, infos: [:], query: "").contains { $0.id == "#detached-\(ws.detachedShell(of: s) ?? "-")" })
            // デタッチしたものを右クリックから止めるときも、エージェントの名前を見せて聞く
            if let key = ws.detachedShell(of: s) { StopAsk.shared.detached(key) }
            await wait(1000)
            check("detached-asks", window()?.attachedSheet != nil && StopAsk.shared.lines == [m.fullName(of: s.id)])
            check("detached-cancel", press("やめる"))
            await wait(800)
            check("detached-kept", runs(s.id))
            // 止めて閉じるときは、エージェントの名前を見せて聞く
            m.show(s)
            await wait(2000)
            StopAsk.shared.pane()
            await wait(1000)
            check("shell-agent-asks", window()?.attachedSheet != nil && StopAsk.shared.isOpen && StopAsk.shared.lines == [m.fullName(of: s.id)])
            check("shell-agent-press", press("止めて閉じる"))
            await wait(2500)
            check("shell-agent-stopped", !runs(s.id))
        } else { check("shell-agent", false) }
        await open()
        // 残った1つは何も動いていない:一覧を見せてから止める
        key("\t", 48)
        await wait(300)
        st.stopping = ws.detached.filter { st.terminals[$0]?.unused == true }
        check("unused", st.stopping.count == 1)
        await wait(800)
        if let shots { SelfTest.shoot(window()?.attachedSheet ?? window(), "\(shots)/3-stop-unused.png") }
        // 札を出したまま切り替えの画面を閉じ、開き直しても、札は消えない
        for _ in 0..<2 {
            SwitcherState.shared.toggle()
            await wait(500)
            check("unused-stays", window()?.attachedSheet != nil && !st.stopping.isEmpty)
        }
        check("press-unused", press("止める"))
        await wait(1500)
        check("stopped", ws.detached.isEmpty)
        // ワークスペースの最後のペインを閉じても、中のものは止まらない
        ws.newSpace()
        await wait(3000)
        let spaces = ws.spaces.count
        ws.closeFocused()
        await wait(500)
        check("last-pane", ws.spaces.count == spaces - 1 && ws.detached.count == 1 && ws.notice != nil)
        shot("3-notice")
        if let k = ws.detached.first { Launch.shellState(k) { check("last-alive", $0 == .running) } }
        await wait(1000)
        // 止めて閉じると、残らない
        ws.split(.horizontal)
        await wait(3000)
        var had = ws.panes.count
        StopAsk.shared.pane()
        await wait(1000)
        check("stop-idle", !StopAsk.shared.isOpen && ws.panes.count == had - 1 && ws.detached.count == 1)
        // 何か動いていれば、何が止まるかを見せてから
        ws.split(.horizontal)
        await wait(3000)
        if let p = ws.focusedPane, let surface = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface {
            "sleep 601\n".withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
        }
        await wait(1000)
        had = ws.panes.count
        StopAsk.shared.pane()
        await wait(1000)
        check("stop-asks", window()?.attachedSheet != nil && StopAsk.shared.isOpen && ws.panes.count == had && StopAsk.shared.lines.first?.contains("sleep 601") == true)
        if let shots { SelfTest.shoot(window()?.attachedSheet ?? window(), "\(shots)/3-stop-pane.png") }
        check("press", press("止めて閉じる"))
        await wait(800)
        check("stop-ran", ws.panes.count == had - 1 && ws.detached.count == 1)
        // シェルが、ほかのものに置き換わっていても聞く
        ws.split(.horizontal)
        await wait(3000)
        if let p = ws.focusedPane, let surface = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface {
            "exec sleep 602\n".withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
        }
        await wait(1000)
        StopAsk.shared.pane()
        await wait(1000)
        check("exec-asks", window()?.attachedSheet != nil && StopAsk.shared.lines.first?.contains("sleep 602") == true)
        check("press", press("止めて閉じる"))
        await wait(800)
        // デタッチしたターミナル(エージェントのいないもの)でも、動いていれば聞き、押すと止まる
        ws.split(.horizontal)
        await wait(3000)
        if let p = ws.focusedPane, case .shell(let key) = p.content, let surface = (TerminalStore.shared.view(for: p) as? TerminalNSView)?.surface {
            "sleep 603\n".withCString { ghostty_surface_text(surface, $0, UInt(strlen($0))) }
            await wait(1000)
            ws.closeFocused()
            await wait(800)
            StopAsk.shared.detached(key)
            await wait(1000)
            check("detached-shell-asks", window()?.attachedSheet != nil && ws.detached.contains(key) && StopAsk.shared.lines.first?.contains("sleep 603") == true)
            check("press", press("止める"))
            await wait(800)
            check("detached-shell-stopped", !ws.detached.contains(key))
        }
        // 引数に渡されたトークンなどは、一覧に出さない
        check("args", IdleTerminal.shown("/usr/bin/curl", ["-H", "Authorization: Bearer x"]) == "curl …"
            && IdleTerminal.shown("npm", ["run", "dev"]) == "npm run dev"
            && IdleTerminal.shown("gh", ["login", "ghp_0123456789012345678901234567890123456"]) == "gh login …")
        // ワークスペースを閉じても止まらず、いくつ残るかを出す
        ws.newSpace()
        await wait(3000)
        ws.split(.horizontal)
        await wait(3000)
        let away = ws.detached.count
        ws.closeSpaceKeeping(ws.current)
        await wait(500)
        check("space-kept", ws.detached.count == away + 2 && ws.notice?.hasPrefix("2 個") == true)
        // 止めて閉じる前に、一覧を見せる
        ws.newSpace()
        await wait(3000)
        StopAsk.shared.askSpace()
        await wait(1200)
        check("space-asks", window()?.attachedSheet != nil && StopAsk.shared.isOpen && StopAsk.shared.lines.count == 1)
        if let shots { SelfTest.shoot(window()?.attachedSheet ?? window(), "\(shots)/3-stop-space.png") }
        let all = ws.spaces.count
        check("press", press("止めて閉じる"))
        await wait(800)
        check("space-stopped", ws.spaces.count == all - 1 && ws.detached.count == away + 2)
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
            st.close()
            PaletteState.shared.open()
            await wait(900)
            shot("5-narrow-palette")
            PaletteState.shared.close()
            // ツールバーの項目が「>>」に畳まれていても、札は出る
            ws.newSpace()
            await wait(2500)
            StopAsk.shared.askSpace()
            await wait(1200)
            check("narrow-asks", StopAsk.shared.isOpen && window()?.attachedSheet != nil)
            if let shots { SelfTest.shoot(window()?.attachedSheet ?? window(), "\(shots)/5-narrow-stop.png") }
            check("narrow-cancel", press("やめる"))
            await wait(900)
            RenameSpace.shared.begin()
            await wait(1200)
            check("narrow-rename", window()?.attachedSheet != nil)
            check("narrow-rename-cancel", press("やめる"))
            await wait(900)
        }
        SelfTest.log("SELFTEST done")
    }
}
#endif

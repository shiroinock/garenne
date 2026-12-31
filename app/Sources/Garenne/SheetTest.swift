#if DEBUG
import AppKit
import GarenneLogic

/// ショートカットの一覧の試し(GARENNE_SELFTEST=shortcuts。`palette` の終わりにも動く)
@MainActor
enum SheetTest {
    static func run() { Task {
        try? await Task.sleep(for: .seconds(4))
        await steps()
        SelfTest.log("SELFTEST done")
    } }

    static func steps() async {
        let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"]
        let st = SheetState.shared, ws = Workspace.shared
        func window() -> NSWindow? { KeyReturn.window }
        func wait(_ ms: Int) async { try? await Task.sleep(for: .milliseconds(ms)) }
        func check(_ what: String, _ ok: Bool) {
            SelfTest.log("SELFTEST \(ok ? "ok" : "BAD") sheet-\(what)"
                + (ok ? "" : " open=\(st.isOpen) here=\(st.here) panes=\(ws.panes.count) responder=\(String(describing: window()?.firstResponder))"))
        }
        func shot(_ name: String) { if let shots { SelfTest.shoot(window(), "\(shots)/sheet-\(name).png") } }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) async {
            if let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber, context: nil,
                                                          characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) {
                if flags.contains(.command) { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
            }
            await wait(600)
        }
        func toggle() async { await key("/", 44, .command) }

        /// アプリの入り口から送る(窓に届く前に受けるところも通る)
        func post(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = [], repeats: Int = 0) async {
            for (i, type) in ([.keyDown] + Array(repeating: .keyDown, count: repeats) + [.keyUp] as [NSEvent.EventType]).enumerated() {
                NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: window()?.windowNumber ?? 0, context: nil,
                                 characters: chars, charactersIgnoringModifiers: chars, isARepeat: type == .keyDown && i > 0, keyCode: code).map { NSApp.postEvent($0, atStart: false) }
            }
            await wait(600)
        }

        func click(_ x: CGFloat, _ y: CGFloat) {
            for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                NSEvent.mouseEvent(with: type, location: NSPoint(x: x, y: y), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window()?.windowNumber ?? 0,
                                   context: nil, eventNumber: 0, clickCount: 1, pressure: type == .leftMouseDown ? 1 : 0).map { NSApp.postEvent($0, atStart: false) }
            }
        }

        /// 一覧の左のすき間(窓の幅で、枠の位置が変わる)
        func clickOutside() { click(st.frame.minX / 2, (window()?.contentView?.bounds.height ?? 0) - st.frame.midY) }

        SelfTest.front(window())
        ws.focus(space: ws.current, pane: ws.panes.first { if case .shell = $0.content { true } else { false } }?.id ?? ws.focused)
        await wait(500)
        let terminal = window()?.firstResponder as? TerminalNSView
        check("terminal", terminal != nil)
        await toggle()
        check("opened", st.isOpen && st.here == .terminal && window()?.firstResponder !== terminal)
        shot("1-terminal")
        let typed = terminal?.typed
        await key("x", 7)
        await key("\r", 36)
        check("keys-stay", st.isOpen && terminal?.typed == typed)
        await key("\u{1b}", 53)
        check("escaped", !st.isOpen && window()?.firstResponder === terminal && terminal?.typed == typed)
        await toggle()
        await toggle()
        check("toggled", !st.isOpen && window()?.firstResponder === terminal)
        // 中を押しても閉じず、外を押すと閉じる
        await toggle()
        click(st.frame.midX, (window()?.contentView?.bounds.height ?? 0) - st.frame.midY)
        await wait(500)
        check("click-inside", st.isOpen)
        clickOutside()
        await wait(500)
        check("click-outside", !st.isOpen && window()?.firstResponder === terminal)
        // ⌘W は、後ろのペインでなく一覧を閉じる。ペインの操作は、閉じてから動く
        let panes = ws.panes.count
        await toggle()
        await key("w", 13, .command)
        check("close-keeps-pane", !st.isOpen && ws.panes.count == panes)
        await toggle()
        await key("d", 2, .command)
        check("runs", !st.isOpen && ws.panes.count == panes + 1)
        await wait(1200)
        // ⌘P と入れ替わる
        await toggle()
        await key("p", 35, .command)
        check("switcher", !st.isOpen && SwitcherState.shared.isOpen)
        await toggle()
        check("from-switcher", st.isOpen && !SwitcherState.shared.isOpen)
        await toggle()
        PaletteState.shared.open()
        await wait(600)
        await toggle()
        check("from-palette", st.isOpen && !PaletteState.shared.isOpen)
        await toggle()
        check("back", window()?.firstResponder is TerminalNSView)

        // 重ねた画面の上では、その画面のキーが先に出て、閉じると、その画面にキーが戻る
        for (spot, show, shown, hide) in [
            (.answer, { AnswerState.shared.open() }, { AnswerState.shared.isOpen }, { AnswerState.shared.close() }),
            (.slides, { SlidesState.shared.open() }, { SlidesState.shared.isOpen }, { SlidesState.shared.close() }),
            (.kanban, { KanbanState.shared.open() }, { KanbanState.shared.isOpen }, { KanbanState.shared.close() }),
            (.overview, { OverviewState.shared.open() }, { OverviewState.shared.isOpen }, { OverviewState.shared.close() }),
        ] as [(AppSpot, @MainActor () -> Void, @MainActor () -> Bool, @MainActor () -> Void)] {
            show()
            await wait(1200)
            // 答えられるところまで選んでおく(後ろに ⌘↩ が届けば、送られる)
            if spot == .answer { AnswerState.shared.choose(1) }
            if spot == .slides { SlidesState.shared.choose(1) }
            await wait(300)
            let had = window()?.firstResponder, picked = AnswerState.shared.picked, asks = SessionsModel.shared.asks.count
            await toggle()
            check("on-\(spot)", st.isOpen && st.here == spot && shown())
            shot("2-\(spot)")
            // 答えるモードで別のことをするキーは、そのときの名前で出る
            let names = Set(st.sections.flatMap(\.rows).map(\.title)), other: Set = [AnswerText.moveToPane, AnswerText.moveToSpace, AnswerText.talkKey, AnswerText.backKey]
            check("names-\(spot)", spot == .answer ? other.isSubset(of: names) && !names.contains("右に分ける") : other.isDisjoint(with: names) && names.contains("右に分ける"))
            // 後ろの画面には、キーが届かない
            await key("1", 18)
            await key("\r", 36)
            await post("\r", 36, .command)
            check("behind-\(spot)", st.isOpen && shown() && AnswerState.shared.picked == picked && AnswerState.shared.pending == nil && SessionsModel.shared.asks.count == asks)
            // 押し続けても、後ろの画面までは閉じない
            await post("\u{1b}", 53, repeats: 3)
            check("back-to-\(spot)", !st.isOpen && shown() && had != nil && window()?.firstResponder === had)
            // 後ろの画面のキーで閉じると、一覧も閉じる
            await toggle()
            spot == .answer ? AnswerState.shared.toggle() : spot == .slides ? SlidesState.shared.toggle() : spot == .kanban ? KanbanState.shared.toggle() : OverviewState.shared.toggle()
            await wait(900)
            check("with-\(spot)", !st.isOpen && !shown())
            hide()
            await wait(300)
        }

        // 書いている途中で開いて閉じても、カーソルは元のところで、続きを書ける
        KanbanState.shared.openWriting()
        await wait(1500)
        func editor() -> NSTextView? { (window()?.firstResponder as? NSTextView).flatMap { $0.isFieldEditor ? $0 : nil } }
        editor()?.insertText("あいう", replacementRange: NSRange(location: NSNotFound, length: 0))
        editor()?.setSelectedRange(NSRange(location: 2, length: 0))
        await wait(300)
        check("writing", editor()?.string == "あいう")
        await toggle()
        let form = window()?.childWindows?.first
        check("over-writing", st.isOpen && editor() == nil && form?.alphaValue == 0)
        shot("5-writing")
        await toggle()
        check("cursor-back", editor()?.string == "あいう" && editor()?.selectedRange() == NSRange(location: 2, length: 0) && form?.alphaValue == 1)
        // 外を押して閉じても同じ
        await toggle()
        clickOutside()
        await wait(1200)
        check("cursor-back-by-click", !st.isOpen && KanbanState.shared.writing && editor()?.selectedRange() == NSRange(location: 2, length: 0))
        editor()?.selectAll(nil)
        editor()?.insertText("", replacementRange: NSRange(location: NSNotFound, length: 0))
        KanbanState.shared.close()
        await wait(900)

        ws.openViewer()
        await wait(1500)
        await toggle()
        check("viewer", st.isOpen && st.here == .viewer)
        shot("3-viewer")
        // 狭い窓では、ほかの所のものを外す
        if let w = window() {
            let was = w.frame
            w.setContentSize(NSSize(width: 700, height: 620))
            await wait(800)
            shot("4-narrow")
            w.setFrame(was, display: true)
            await wait(500)
        }
        await toggle()
        check("viewer-back", !st.isOpen && ViewerView.contains(window()?.firstResponder))
    }
}
#endif

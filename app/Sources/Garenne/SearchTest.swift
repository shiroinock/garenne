#if DEBUG
import AppKit
import GarenneLogic
import GhosttyKit

/// ペインの中の検索の試し(GARENNE_SELFTEST=search)
@MainActor
enum SearchTest {
    static func run() async {
        let ws = Workspace.shared, shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"]
        func window() -> NSWindow? { KeyReturn.window }
        func wait(_ ms: Int) async { try? await Task.sleep(for: .milliseconds(ms)) }
        func until(_ what: String, _ ok: () -> Bool) async {
            for _ in 0..<60 where !ok() { await wait(50) }
            SelfTest.log("SELFTEST \(ok() ? "ok" : "BAD") search-\(what)" + (ok() ? "" : " responder=\(window()?.firstResponder.map { String(describing: Swift.type(of: $0)) } ?? "-") bar=\(SearchBarHost.holding(window()?.firstResponder) != nil) panes=\(ws.panes.count)"))
        }
        func terminal() -> TerminalNSView? { ws.focusedPane.flatMap { TerminalStore.shared.view(for: $0) as? TerminalNSView } }
        func shot(_ name: String) { if let shots { SelfTest.shoot(window(), "\(shots)/\(name).png") } }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber, context: nil,
                                                             characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            if flags.contains(.command) { _ = w.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
        }
        func type(_ s: String) { (window()?.firstResponder as? NSTextView)?.insertText(s, replacementRange: NSRange(location: NSNotFound, length: 0)) }
        func send(_ s: String) {
            guard let surface = terminal()?.surface else { return }
            s.withCString { ghostty_surface_text(surface, $0, UInt(s.utf8.count)) }
            key("\r", 36)
        }
        func seen() -> String {
            guard let surface = terminal()?.surface else { return "" }
            func point(_ c: ghostty_point_coord_e) -> ghostty_point_s { ghostty_point_s(tag: GHOSTTY_POINT_VIEWPORT, coord: c, x: 0, y: 0) }
            var t = ghostty_text_s()
            guard ghostty_surface_read_text(surface, ghostty_selection_s(top_left: point(GHOSTTY_POINT_COORD_TOP_LEFT), bottom_right: point(GHOSTTY_POINT_COORD_BOTTOM_RIGHT), rectangle: false), &t) else { return "" }
            defer { ghostty_surface_free_text(surface, &t) }
            return t.text.map { String(decoding: UnsafeRawBufferPointer(start: $0, count: Int(t.text_len)), as: UTF8.self) } ?? ""
        }

        await wait(1500)
        SelfTest.front(window())
        await until("shell") { terminal()?.hasOutput == true && window()?.firstResponder === terminal() }
        send("i=1; while [ $i -le 400 ]; do case $i in 30|210|396) echo \"$i error: ビルドに失敗した\";; *) echo \"$i ok: ファイルを読んだ\";; esac; i=$((i+1)); done")
        await until("output") { seen().contains("400 ok") }
        await wait(300)
        let size = terminal()?.frame
        key("f", 3, .command)
        // 続けて打った字が、中のプログラムに届かない
        SelfTest.log("SELFTEST \(SearchBarHost.holding(window()?.firstResponder) != nil ? "ok" : "BAD") search-at-once")
        await until("opened") { terminal()?.search != nil && window()?.firstResponder is NSTextView }
        shot("1-open")
        type("error: ビルド")
        // 打ったコマンドの行にも1つある
        await until("total") { terminal()?.search?.state.total == 4 }
        SelfTest.log("SELFTEST label \(terminal()?.search?.state.label ?? "-")")
        key("\r", 36)
        await until("first") { terminal()?.search?.state.selected == 0 }
        shot("2-found")
        key("g", 5, .command)
        await until("older") { terminal()?.search?.state.selected == 1 && seen().contains("211 ok") && !seen().contains("396 error") }
        await wait(200)
        shot("3-older")
        key("g", 5, [.command, .shift])
        await until("newer") { terminal()?.search?.state.selected == 0 && seen().contains("396 error") }
        SelfTest.log("SELFTEST \(size == terminal()?.frame ? "ok" : "BAD") search-same-size")
        key("\u{1b}", 53)
        await until("closed") { terminal()?.search == nil && window()?.firstResponder === terminal() }
        // 閉じてすぐ開いても、遅れて届く「終えた」で閉じない
        key("f", 3, .command)
        await until("reopened") { terminal()?.search != nil && window()?.firstResponder is NSTextView }
        await wait(300)
        SelfTest.log("SELFTEST \(terminal()?.search != nil ? "ok" : "BAD") search-stays")
        // 分けて狭くなっても、ペインからはみ出さず、ほかのペインにはキーを渡せる
        let first = terminal()
        type("error: ビルド")
        ws.split(.horizontal)
        await until("split") { ws.panes.count == 2 && window()?.firstResponder === terminal() && terminal() !== first }
        await wait(700)
        // 載せ替えると作り直されるので、そのつど探す
        func bar() -> SearchBarHost? { first?.superview?.subviews.compactMap { $0 as? SearchBarHost }.first }
        SelfTest.log("SELFTEST \(bar().map { b in b.superview!.bounds.contains(b.frame) } == true ? "ok" : "BAD") search-inside \(bar()?.frame ?? .zero)")
        shot("5-narrow")
        // ほかのペインから × で閉じても、閉じたペインがキーを受ける
        first?.search?.onClose()
        await until("close-button") { terminal() === first && first?.search == nil && window()?.firstResponder === first }
        key("f", 3, .command)
        type("error: ビルド")
        await until("typed-again") { first?.search?.state.total == 4 }
        // ターミナルに移ってから cmd+F で戻っても、キーを戻すときは欄に戻る
        _ = first?.window?.makeFirstResponder(first)
        key("f", 3, .command)
        ws.refocus()
        await wait(300)
        SelfTest.log("SELFTEST \(SearchBarHost.holding(window()?.firstResponder) === bar() ? "ok" : "BAD") search-refocus")
        // tab では、欄から出ない
        key("\t", 48)
        await wait(100)
        SelfTest.log("SELFTEST \(SearchBarHost.holding(window()?.firstResponder) === bar() ? "ok" : "BAD") search-tab-stays")
        // 打っている途中で、ほかのペインが閉じて並べ替わっても、続きは欄に入る
        if let other = ws.panes.first(where: { TerminalStore.shared.existing($0.id) !== first }) { ws.close(pane: other.id) }
        await until("closed-other") { ws.panes.count == 1 && bar() != nil && SearchBarHost.holding(window()?.firstResponder) === bar() }
        await wait(300)
        type("に")
        await until("goes-on") { first?.search?.state.text == "error: ビルドに" }
        key("\u{1b}", 53)
        key("f", 3, .command)
        type("error: ビルド")
        ws.split(.horizontal)
        await until("split-again") { ws.panes.count == 2 && terminal() !== first && window()?.firstResponder === terminal() }
        await wait(500)
        // 奥のペインの欄を押すと、そのペインが手前になる
        bar()?.onPress()
        await until("press-focuses") { terminal() === first && SearchBarHost.holding(window()?.firstResponder) === bar() }
        // 押した欄がもうキーを受けていても(字を打つところを押したとき)、手前のペインは移る
        if let other = ws.panes.first(where: { TerminalStore.shared.existing($0.id) !== first }) { ws.noteFocus(pane: other.id) }
        bar()?.onPress()
        await until("press-field") { terminal() === first && SearchBarHost.holding(window()?.firstResponder) === bar() }
        // 欄を出したまま、ほかのペインに移って並べ替わっても、キーを奪わない
        ws.moveFocus(1)
        await until("moved") { terminal() !== first && window()?.firstResponder === terminal() }
        if let first, let c = first.superview { first.removeFromSuperview(); (c as? TerminalContainer)?.adopt(first) }
        await wait(300)
        SelfTest.log("SELFTEST \(bar() != nil && first?.search?.state.total == 4 && window()?.firstResponder === terminal() ? "ok" : "BAD") search-keeps-out")
        ws.moveFocus(1)
        await wait(300)
        first.map { v in _ = v.window?.makeFirstResponder(v) }
        let typed = first?.typed
        key("\u{1b}", 53)
        await until("terminal-esc") { first?.search == nil && first?.typed == typed }
        // 別画面(Claude Code と同じ)では、出ている分だけ
        send("printf '\\033[?1049h\\033[2J\\033[Hscreen only'; sleep 6; printf '\\033[?1049l'")
        await until("alternate") { seen().hasPrefix("screen only") }
        key("f", 3, .command)
        await until("alt-opened") { window()?.firstResponder is NSTextView }
        type("error: ビルド")
        await until("alt-none") { terminal()?.search?.state.total == 0 }
        shot("4-alternate")
        key("\u{1b}", 53)
        await wait(300)
        // エージェントのペインで、さかのぼる分が無ければ、見えている分だけだと書く
        SessionsModel.shared.showDesk()
        await until("agent") { terminal()?.isAgent() == true && terminal()?.hasOutput == true && window()?.firstResponder === terminal() }
        key("f", 3, .command)
        await until("agent-visible") { terminal()?.search?.state.scope == .visible }
        await wait(200)
        shot("6-agent")
        type("error: ビルド")
        await until("agent-none") { terminal()?.search?.state.label == PaneSearch.Scope.visible.nothing }
        shot("7-agent-none")
        key("\u{1b}", 53)
        await wait(300)
        SelfTest.log("SELFTEST done")
    }
}
#endif

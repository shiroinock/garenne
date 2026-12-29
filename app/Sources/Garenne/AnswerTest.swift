#if DEBUG
import AppKit
import SwiftUI

extension SelfTest {
    /// 答えるモードの試し(GARENNE_SELFTEST=answer)。中身は、先に `scripts/verify.sh answer <置き場>` で用意しておく(docs/verify/app.md)
    static func answer() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = AnswerState.shared, ws = Workspace.shared, model = SessionsModel.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func size(_ w: CGFloat, _ h: CGFloat) { window()?.setFrame(NSRect(x: 60, y: 60, width: w, height: h), display: true) }
        func shot(_ name: String) { SelfTest.shoot(window(), "\(shots)/\(name).png") }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            // 窓の中のボタンのキー(⌘↩・⌘Z)は窓が先、メニューのキーはメニューに渡す
            let inside = ["\r", "z"].contains(chars)
            if flags.contains(.command) { if !(inside && w.performKeyEquivalent(with: e)) { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) } } else { w.sendEvent(e) }
        }
        func responder() -> String { window()?.firstResponder.map { "\(type(of: $0))" } ?? "-" }
        func check(_ name: String, _ ok: Bool) {
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) open=\(st.isOpen) picked=\(st.picked ?? "-") fresh=\(st.fresh.count) later=\(st.later.count) typing=\(st.typing) responder=\(responder())")
        }
        /// 前に出ているターミナルの器
        func front() -> TerminalContainer? {
            func find(_ v: NSView) -> TerminalContainer? {
                if let c = v as? TerminalContainer, c.front, c.terminal?.superview === c { return c }
                return v.subviews.lazy.compactMap(find).first
            }
            return window()?.contentView.flatMap(find)
        }
        /// ⌘⇧A。作った文字のイベントだと「すべてを選択」(⌘A)と取り違えられるので、OS の作るキーのイベントにする
        func toggle() {
            guard let c = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: true) else { return }
            c.flags = [.maskCommand, .maskShift]
            let e = NSEvent(cgEvent: c), done = e.map { NSApp.mainMenu?.performKeyEquivalent(with: $0) ?? false }
            log("SELFTEST toggle chars=\(e?.characters ?? "-")/\(e?.charactersIgnoringModifiers ?? "-") menu=\(done ?? false) open=\(st.isOpen)")
        }

        log("SELFTEST start")
        await rest(1.5)
        size(1440, 900)
        SidebarState.shared.close()
        await rest(2)
        let asks = model.asks.filter(\.onlyHuman)
        check("asks", asks.count >= 3)
        guard asks.count >= 3 else { return log("SELFTEST done") }
        // 1つめの質問を書いたリードを、先にペインに開いておく(借りて、戻るのを見る)
        let lead = asks[0].from ?? "-"
        ws.open(.session(lead))
        await rest(1.5)
        let home = ws.focusedPane.flatMap { TerminalStore.shared.existing($0.id) }, box = home?.superview
        check("home", home?.superview != nil && responder() == "TerminalNSView")

        toggle()
        await rest(1)
        check("open", st.isOpen && st.picked == asks[0].id && responder() == "KeyView")
        check("borrow", home != nil && front()?.terminal === home && home?.superview !== box)
        shot("1-open")
        // 数字は選ぶだけ。↑↓ で移る
        key("2", 19)
        await rest(0.2)
        check("choose", model.drafts[asks[0].id]?.choice == asks[0].choices[1].key && model.asks.count >= 3)
        key("", 125)
        await rest(0.8)
        check("down", st.picked == asks[1].id)
        key("", 126)
        await rest(0.8)
        // ターミナルに打つ・戻る。打っているあいだの esc と数字は、ターミナルのもの
        key("]", 30, .command)
        await rest(0.5)
        check("terminal", st.typing && responder() == "TerminalNSView" && window()?.firstResponder === home)
        key("\u{1b}", 53); key("1", 18)
        await rest(0.3)
        check("keys-go-to-terminal", st.isOpen && model.drafts[asks[0].id]?.choice == asks[0].choices[1].key)
        key("[", 33, .command)
        await rest(0.4)
        check("back", !st.typing && responder() == "KeyView")
        // 答えると次へ進む。取り消せる間は送らない
        key("\r", 36, .command)
        await rest(0.8)
        check("answered", st.pending?.ask.id == asks[0].id && st.picked == asks[1].id && model.asks.contains { $0.id == asks[0].id } && model.drafts[asks[0].id]?.sending == false)
        shot("2-undo")
        key("z", 6, .command)
        await rest(0.4)
        check("undone", st.pending == nil && st.picked == asks[0].id && model.drafts[asks[0].id]?.choice == asks[0].choices[1].key)
        key("\r", 36, .command)
        await rest(AnswerState.grace + 2)
        check("sent", st.pending == nil && !model.asks.contains { $0.id == asks[0].id })
        // あとで
        let second = st.picked
        st.skip()
        await rest(0.5)
        check("later", st.later.map(\.id) == [second] && st.picked != second && st.picked != nil)
        shot("3-later")
        // 見ている質問が、ほかで答えられても、画面とターミナルは残る
        if let a = st.shown, a.id.hasPrefix("q-") {
            _ = try? await GarenneCLI.run(["answer", a.id, a.choices[0].key, "--human", "話で決めた"])
            await rest(1.5)
            check("gone", st.shown?.id == a.id && !st.stillAsked && front() != nil)
            shot("4-gone")
        } else { check("no-gone", false) }
        // 閉じたら、借りたターミナルは元のペインに戻り、キーも戻る
        toggle()
        await rest(0.8)
        check("close", !st.isOpen && home?.window != nil && (home?.superview as? TerminalContainer)?.front == false && responder() == "TerminalNSView")
        // 狭い窓
        size(900, 640)
        await rest(0.5)
        toggle()
        await rest(0.8)
        check("narrow", st.isOpen && front() == nil)
        shot("5-narrow")
        if st.picked == nil, let id = st.later.first?.id { st.pick(id) }
        key("]", 30, .command)
        await rest(1)
        check("narrow-talk", st.talking && st.typing && front() != nil)
        shot("6-narrow-talk")
        key("w", 13, .command)
        await rest(0.6)
        check("cmd-w", !st.isOpen && ws.openSessions.contains(lead))
        log("SELFTEST done")
    }
}
#endif

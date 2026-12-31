#if DEBUG
import AppKit
import GhosttyKit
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
        /// メニューのキー。作った文字のイベントだと「すべてを選択」(⌘A)と取り違えられるので、OS の作るキーのイベントにする
        func press(_ code: CGKeyCode, _ flags: CGEventFlags) {
            guard let c = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true) else { return }
            c.flags = flags
            if NSEvent(cgEvent: c).map({ NSApp.mainMenu?.performKeyEquivalent(with: $0) ?? false }) != true { log("SELFTEST BAD menu") }
        }
        func toggle() { press(0, [.maskCommand, .maskShift]) }

        log("SELFTEST start")
        await rest(1.5)
        size(1440, 900)
        await rest(2)
        let asks = model.asks.filter(\.onlyHuman)
        check("asks", asks.count >= 3)
        guard asks.count >= 3 else { return log("SELFTEST done") }
        // 1つめの質問を書いたリードを、先にペインに開いておく(借りて、戻るのを見る)
        let lead = asks[0].from ?? "-"
        ws.open(.session(lead))
        await rest(1.5)
        let home = ws.focusedPane.flatMap { TerminalStore.shared.existing($0.id) }
        // 手前は、ほかのペインにしておく(閉じたら、そこに戻るのを見る)
        ws.split(.horizontal)
        await rest(1.5)
        let box = home?.superview, came = ws.focused
        check("home", home?.superview != nil && responder() == "TerminalNSView")

        toggle()
        await rest(1)
        check("open", st.isOpen && st.picked == asks[0].id && responder() == "KeyView")
        check("the_answer_screen_shows_no_lead_pane_by_default", !st.talking && st.listShown && front() == nil && home?.superview === box)
        shot("1-open")
        // 聞き直すと、右にターミナルが出るだけで、一覧と質問の左の端は動かない。書きかけの答えも変わらない
        let left = st.left
        model.drafts[asks[0].id] = AskDraft(choice: asks[0].choices[1].key, note: "書きかけ")
        func talks() -> [String] {
            ((try? String(contentsOfFile: Launch.stateDir() + "/answer.jsonl", encoding: .utf8)) ?? "").split(separator: "\n").map(String.init).filter { $0.contains("\"ask-lead\"") }
        }
        let talked = talks().count
        key("]", 30, .command)
        // Mac が混んでいると載るまで間があるので、載るまで待ち、かかった時間を書く
        var waited = 1.0
        while front()?.terminal !== home, waited < 4 {
            await rest(0.1)
            waited += 0.1
        }
        check("borrow \(String(format: "%.1f", waited))s", home != nil && front()?.terminal === home && home?.superview !== box)
        await rest(0.5)
        check("asking_the_lead_shows_the_question_beside_its_pane", st.talking && st.typing && st.shown?.id == asks[0].id)
        check("asking_the_lead_keeps_the_list_and_the_question_where_they_were \(Int(left)) \(Int(st.left))", left > 0 && st.left == left && st.listShown)
        shot("1-asked")
        let line = talks().last.flatMap { try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? [String: Any] }
        check("the_switch_count_is_recorded_without_any_text", talks().count == talked + 1 && line.map { Set($0.keys) } == ["t", "at_ms"])
        key("[", 33, .command)
        await rest(0.6)
        check("switching_keeps_the_draft_answer", !st.talking && front() == nil && st.left == left && model.drafts[asks[0].id]?.note == "書きかけ" && model.drafts[asks[0].id]?.choice == asks[0].choices[1].key)
        // 出したまま質問に移っても、⌘[ で閉じる
        key("]", 30, .command)
        for _ in 0..<40 where !st.typing { await rest(0.1) }
        st.toQuestion(keepTalking: true)
        await rest(0.3)
        let kept = st.talking && st.column == .question
        key("[", 33, .command)
        await rest(0.3)
        check("close-from-question", kept && !st.talking && st.column == .question)
        model.drafts[asks[0].id] = nil
        st.go(.choice(0))
        await rest(0.3)
        // いる列は、いつも1つだけ。開いたときは質問にいて、1つ目の選択肢に枠がある(選んだことにはならない)
        func at(_ c: AnswerState.Column, _ s: AnswerState.Spot) -> Bool { st.column == c && st.spot == s }
        check("spot", at(.question, .choice(0)) && model.drafts[asks[0].id]?.choice == nil)
        // 選択肢が画面の外にあるあいだは、選ばずに、まず見せる
        size(1440, 440)
        await rest(0.8)
        key(" ", 49)
        await rest(0.5)
        check("unseen", model.drafts[asks[0].id]?.choice == nil && at(.question, .choice(0)))
        shot("k0-short")
        key(" ", 49)
        await rest(0.4)
        check("seen", model.drafts[asks[0].id]?.choice == asks[0].choices[0].key)
        model.drafts[asks[0].id] = nil
        size(1440, 900)
        await rest(0.8)
        key("", 125)
        await rest(0.3)
        check("arrow", at(.question, .choice(1)) && model.drafts[asks[0].id]?.choice == nil && st.picked == asks[0].id)
        shot("k1-arrow")
        key(" ", 49)
        await rest(0.3)
        check("space", model.drafts[asks[0].id]?.choice == asks[0].choices[1].key && at(.question, .choice(1)))
        shot("k2-space")
        // tab で、選択肢 → ひとこと → 答える。shift+tab で逆に
        key("\t", 48)
        await rest(0.4)
        check("tab-note", at(.question, .note) && st.writing)
        shot("k3-note")
        key("\t", 48)
        await rest(0.4)
        check("tab-send", at(.question, .send) && responder() == "KeyView")
        shot("k4-send")
        key("\u{19}", 48, .shift)
        await rest(0.4)
        check("back-note", at(.question, .note) && st.writing)
        key("\u{19}", 48, .shift)
        await rest(0.4)
        check("back-choice", at(.question, .choice(1)))
        // ← で一覧へ。一覧では、↑↓ で質問を移る
        key("", 123)
        await rest(0.3)
        check("list", st.column == .list && st.picked == asks[0].id)
        key("", 125)
        await rest(0.8)
        check("down", st.picked == asks[1].id && st.column == .list)
        shot("k5-list")
        key("", 126)
        await rest(0.8)
        key("", 124)
        await rest(0.3)
        check("enter", st.picked == asks[0].id && at(.question, .choice(1)))
        // 数字は、そのまま選ぶ
        key("2", 19)
        await rest(0.2)
        check("choose", model.drafts[asks[0].id]?.choice == asks[0].choices[1].key && model.asks.count >= 3)
        // ターミナルに打つ・戻る。打っているあいだの esc と数字は、ターミナルのもの
        key("]", 30, .command)
        for _ in 0..<40 where !(st.typing && responder() == "TerminalNSView") { await rest(0.1) }
        check("terminal", st.typing && responder() == "TerminalNSView" && window()?.firstResponder === home)
        key("\u{1b}", 53); key("1", 18)
        await rest(0.3)
        check("keys-go-to-terminal", st.isOpen && model.drafts[asks[0].id]?.choice == asks[0].choices[1].key)
        // ターミナルの中の検索の欄にいるあいだも、質問のほうへキーを取り戻さない
        _ = (home as? TerminalNSView)?.search(.find)
        await rest(0.5)
        check("search-keeps-keys", st.typing && SearchBarHost.holding(window()?.firstResponder)?.superview === home?.superview)
        key("\u{1b}", 53)
        await rest(0.3)
        check("search-closed", st.isOpen && st.typing && window()?.firstResponder === home)
        key("[", 33, .command)
        await rest(0.4)
        check("back", at(.question, .choice(1)) && responder() == "KeyView")
        // 書く欄や一覧から、質問の文を押したら、質問の選択肢にいることになる
        if let w = window() {
            func mouse(_ t: NSEvent.EventType) -> NSEvent? {
                NSEvent.mouseEvent(with: t, location: NSPoint(x: 420, y: w.frame.height - 162), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1)
            }
            for (name, from) in [("list", { st.toList() }), ("note", { st.go(.note) })] as [(String, () -> Void)] {
                from()
                await rest(0.4)
                // 文は、押すと離すまで中で待つので、離すほうを先に列に入れておく
                let up = mouse(.leftMouseUp), down = mouse(.leftMouseDown)
                up.map { NSApp.postEvent($0, atStart: false) }
                down.map(w.sendEvent)
                await rest(0.4)
                let t = w.firstResponder as? NSText
                check("text-from-\(name) text=\(t != nil) editable=\(t?.isEditable ?? false)", t?.isEditable == false && at(.question, .choice(1)))
                // 数字で選んでも、選んでいる文は残る
                key("2", 19)
                await rest(0.3)
                check("kept-text", w.firstResponder === t && model.drafts[asks[0].id]?.choice == asks[0].choices[1].key)
            }
            // 書く欄にいたあと、上に戻って文を押しても、読んでいるところは動かない
            size(1440, 440)
            await rest(0.6)
            st.go(.note)
            await rest(0.5)
            func scroll(_ v: NSView) -> NSScrollView? {
                // 後ろに隠してある看板の列は、見ない
                if v.isHidden { return nil }
                if let s = v as? NSScrollView, s.convert(s.bounds, to: nil).contains(NSPoint(x: 420, y: w.frame.height - 162)) { return s }
                return v.subviews.lazy.compactMap(scroll).first
            }
            if let s = w.contentView.flatMap(scroll) {
                let down = s.contentView.bounds.origin.y
                s.contentView.scroll(to: .zero)
                s.reflectScrolledClipView(s.contentView)
                await rest(0.4)
                let up = mouse(.leftMouseUp)
                up.map { NSApp.postEvent($0, atStart: false) }
                mouse(.leftMouseDown).map(w.sendEvent)
                await rest(0.6)
                let now = s.contentView.bounds.origin.y
                check("kept-place was=\(Int(down)) now=\(Int(now))", down > 20 && abs(now) < 2 && (w.firstResponder as? NSText)?.isEditable == false && at(.question, .choice(1)))
            } else { check("no-scroll", false) }
            size(1440, 900)
            await rest(0.6)
            // 書いている欄が、キーを受けなくなったら(つなぎが切れて欄が消えるなど)、枠は選択肢に戻る
            st.go(.note)
            await rest(0.4)
            w.makeFirstResponder(nil)
            await rest(0.4)
            check("field-gone", at(.question, .choice(1)) && responder() == "KeyView")
            // 知らせの順が逆でも戻る(見張りが先・欄が消えた知らせが後)
            st.go(.note)
            await rest(0.4)
            st.landed()
            let still = st.spot == .note
            st.wrote(nil)
            check("field-gone-late", still && at(.question, .choice(1)))
            st.toQuestion(keepTalking: true)
            await rest(0.3)
        }
        // もう一度 cmd+[ で、一覧まで戻る。cmd+return は、一覧からでも効く
        key("[", 33, .command)
        await rest(0.3)
        check("back-list", st.column == .list)
        // ターミナルに移ってすぐ戻ったら、あとからターミナルにキーを取られない
        key("]", 30, .command)
        key("[", 33, .command)
        key("[", 33, .command)
        await rest(0.8)
        check("no-late-terminal", st.column == .list && responder() == "KeyView")
        // 承認を待っているものの上で space を押し続けても、ターミナルに移ったあとの続きは、ターミナルに届かない
        if let i = model.sessions.firstIndex(where: { $0.id == st.partner?.id }), let w = window() {
            let before = model.sessions[i].activity, id = model.sessions[i].id
            func find(_ v: NSView) -> AnswerKeys.KeyView? { v as? AnswerKeys.KeyView ?? v.subviews.lazy.compactMap(find).first }
            let keys = w.contentView.flatMap(find)
            func post(_ type: NSEvent.EventType, _ c: String, _ code: UInt16, again: Bool = false) {
                NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: w.windowNumber, context: nil,
                                 characters: c, charactersIgnoringModifiers: c, isARepeat: again, keyCode: code)
                    // 裏の窓には、アプリの列を通したキーが届かない。見張りに聞いてから、窓に直に送る
                    .map { if keys?.takes($0) != true { w.sendEvent($0) } }
            }
            func text() -> String {
                guard let v = window()?.firstResponder as? TerminalNSView, let s = v.surface else { return "" }
                _ = ghostty_surface_binding_action(s, "select_all", 10)
                return v.selectedText ?? ""
            }
            model.sessions[i].activity = AgentStatus(state: "blocked")
            let asked = talks().count
            st.pick(id)
            await rest(0.3)
            // 承認などを待っているものは、選ぶと右に出る。⌘[ で閉じられ、質問に移ると閉じる。聞き直した回数には数えない
            let shown = st.talking
            key("[", 33, .command)
            await rest(0.3)
            let closed = !st.talking
            st.pick(id)
            await rest(0.3)
            model.sessions[i].activity = before
            await rest(0.3)
            let stays = st.talking
            model.sessions[i].activity = AgentStatus(state: "blocked")
            st.pick(asks[0].id)
            await rest(0.3)
            check("waiting-opens \(shown) \(closed) \(stays)", shown && closed && stays && !st.talking)
            st.pick(id)
            await rest(0.6)
            post(.keyDown, " ", 49)
            for _ in 0..<5 { await rest(0.1); post(.keyDown, "w", 49, again: true) }
            await rest(0.3)
            let went = st.typing, held = text()
            post(.keyUp, " ", 49)
            post(.keyDown, "v", 9); post(.keyUp, "v", 9)
            await rest(0.4)
            let after = text()
            check("waiting-not-counted", talks().count == asked)
            check("held keys=\(keys != nil) went=\(went) kept=\(!held.contains("w")) typed=\(after.contains("v"))", went && !held.contains("w") && after.contains("v"))
            // 選択肢の無いものを見ているときの ↑↓ は、前後のものへ
            st.pick(id)
            await rest(0.3)
            key("", 126)
            await rest(0.4)
            check("up-from-waiting", st.picked != id && st.picked != nil)
            model.sessions[i].activity = before
            st.pick(asks[0].id)
            await rest(0.4)
            st.toList()
            await rest(0.3)
        } else { check("no-partner", false) }
        // 一覧より左は無い。狭くして一覧が隠れたら、質問に移る
        key("[", 33, .command)
        await rest(0.3)
        check("back-end", st.column == .list)
        size(700, 700)
        await rest(0.6)
        check("hidden-list", st.column == .question && !st.listShown && !st.talking)
        // 一覧が無いあいだは、← と → で前後の質問へ
        key("", 124)
        await rest(0.5)
        check("next-narrow", st.picked == asks[1].id && st.column == .question)
        key("", 123)
        await rest(0.5)
        check("prev-narrow", st.picked == asks[0].id)
        size(1440, 900)
        await rest(0.6)
        key("", 123)
        await rest(0.3)
        // 答えると次へ進む。取り消せる間は送らない
        key("\r", 36, .command)
        await rest(0.8)
        check("answered", st.pending?.ask.id == asks[0].id && st.picked == asks[1].id && at(.question, .choice(0)) && model.asks.contains { $0.id == asks[0].id } && model.drafts[asks[0].id]?.sending == false)
        shot("2-undo")
        // 待つあいだに書きかけが片付けられていても、選んだものと枠が戻る
        model.drafts[asks[0].id] = nil
        key("z", 6, .command)
        await rest(0.4)
        check("undone", at(.question, .choice(1)) && st.pending == nil && st.picked == asks[0].id && model.drafts[asks[0].id]?.choice == asks[0].choices[1].key)
        key("\r", 36, .command)
        await rest(AnswerState.grace + 2)
        check("sent", st.pending == nil && !model.asks.contains { $0.id == asks[0].id })
        // 答えたものを押すと、質問の全部と、選んだものを読み返せる。答え直すことはできない
        if let last = model.answered.first {
            let was = st.picked
            st.answeredOpen = true
            st.read(last)
            await rest(0.6)
            check("read-answered", st.shown == asks[0] && last.key == asks[0].choices[1].key && !st.stillAsked)
            shot("2-read")
            key("1", 18)
            await rest(0.3)
            check("read-only", model.drafts[asks[0].id]?.choice != asks[0].choices[0].key && st.past != nil)
            st.pick(was)
            await rest(0.5)
            check("read-back", st.past == nil && st.picked == was)
            st.answeredOpen = false
        } else { check("no-answered", false) }
        // 一覧の出ない窓でも、答えた跡は質問の下に出る(絵で見る)
        size(700, 900)
        await rest(0.8)
        // 送りの中で、跡は質問の下に続く(重ならない)
        check("trail", model.answered.first?.question == asks[0].question && !st.listShown)
        shot("2-trail")
        size(1440, 900)
        await rest(0.6)
        // あとで
        let second = st.picked
        st.skip()
        await rest(0.5)
        check("later", st.later.map(\.id) == [second] && st.picked != second && st.picked != nil)
        shot("3-later")
        // tab で書く欄に移り、選んだ文を、右のターミナルに引用する。このセッションはペインに無いので、このモードだけのターミナルに入る
        if let a = st.shown {
            key("\t", 48)
            await rest(0.4)
            let field = window()?.firstResponder as? NSText
            field?.insertText("引用する文")
            await rest(0.3)
            check("write", field != nil && model.drafts[a.id]?.note == "引用する文" && model.drafts[a.id]?.choice == AskDraft.other)
            field?.selectAll(nil)
            press(8, [.maskCommand, .maskShift])
            await rest(1.6)
            check("quote error=\(model.error ?? "-")", model.error == nil && st.typing && !ws.openSessions.contains(st.partner?.id ?? "-"))
            shot("4-quote")
            // このモードだけのターミナルのつなぎが、一覧にいるあいだに終わっても、いる列は変わらず、つなぎ直す
            st.toList()
            await rest(0.4)
            if let was = front()?.terminal, let p = st.partner.flatMap(st.pane(of:)) {
                let mine = st.ended(p.id)
                var back = 0.0
                while back < 6, front()?.terminal == nil || front()?.terminal === was {
                    await rest(0.1)
                    back += 0.1
                }
                check("reattached \(String(format: "%.1f", back))s", mine && back < 6 && st.column == .list)
            } else { check("no-own-terminal", false) }
            // 新しいターミナルに文が入れられるようになるまで
            await rest(1.5)
        }
        // 並んだ画像を押して選び、⌘⇧C で場所を入れる(1枚ずつの貼り付けになる)。文は、選び直さなければ入れない
        let pick = PicturePick.shared
        if let w = window() {
            key("[", 33, .command)
            await rest(0.4)
            await DragTest.click(w, CGPoint(x: 372, y: 314))
            await rest(0.5)
            check("pick n=\(pick.items.count)", pick.items.map { ($0 as NSString).lastPathComponent } == ["絵 の 1.png"])
            if let i = pick.items.first { pick.press((i as NSString).deletingLastPathComponent + "/window.png", adding: true) }
            await rest(0.3)
            shot("4-pick")
            // 2枚めも、本物のクリックで選べる(足さなければ、選び直しになる)
            await DragTest.click(w, CGPoint(x: 900, y: 314))
            await rest(0.6)
            check("pick-other", pick.items.map { ($0 as NSString).lastPathComponent } == ["window.png"])
            if let i = pick.items.first { pick.press((i as NSString).deletingLastPathComponent + "/絵 の 1.png", adding: true) }
            press(8, [.maskCommand, .maskShift])
            await rest(1.2)
            check("quote-images error=\(model.error ?? "-")", model.error == nil && pick.items.isEmpty && st.typing)
            shot("4-pasted")
            // 右クリックの「プロンプトに入れる」
            key("[", 33, .command)
            await rest(0.4)
            let menu = DragTest.choose(w, CGPoint(x: 372, y: 314), PickText.put)
            await rest(1.2)
            check("menu error=\(model.error ?? "-")", menu && model.error == nil && st.typing)
        }
        // 見ている質問が、ほかで答えられても、画面とターミナルは残る
        if let a = st.shown, a.id.hasPrefix("q-") {
            _ = try? await GarenneCLI.run(["answer", a.id, a.choices[0].key, "--human", "話で決めた"])
            await rest(1.5)
            check("gone", st.shown?.id == a.id && !st.stillAsked && front() != nil)
            shot("5-gone")
        } else { check("no-gone", false) }
        // 閉じたら、借りたターミナルは元のペインに戻り、キーも戻る
        toggle()
        await rest(0.8)
        check("close", !st.isOpen && home?.window != nil && (home?.superview as? TerminalContainer)?.front == false && ws.focused == came && responder() == "TerminalNSView")
        // 狭い窓
        size(900, 640)
        await rest(0.5)
        toggle()
        await rest(0.8)
        check("narrow", st.isOpen && front() == nil)
        shot("6-narrow")
        if st.picked == nil, let id = st.later.first?.id { st.pick(id) }
        key("]", 30, .command)
        // このモードだけのターミナルを新しく立てる。混んでいると間があるので、立つまで待ち、かかった時間を書く
        var stood = 0.0
        while !st.typing, stood < 6 {
            await rest(0.1)
            stood += 0.1
        }
        check("narrow-talk \(String(format: "%.1f", stood))s", st.talking && st.typing && front() != nil)
        shot("7-narrow-talk")
        key("w", 13, .command)
        await rest(0.6)
        check("cmd-w", !st.isOpen && ws.openSessions.contains(lead))
        // 離したシェルの中で待っているものは、return でシェルをペインに戻して、そこへ移る
        if st.isOpen { toggle() }
        size(1440, 900)
        await rest(0.8)
        ws.split(.horizontal)
        await rest(2.5)
        if case .shell(let key2) = ws.focusedPane?.content, let pty = Launch.shellPty(key2), !pty.isEmpty,
           let i = model.sessions.firstIndex(where: { !$0.isEnded && $0.role != .desk && !ws.openSessions.contains($0.id) }) {
            ws.closeFocused()
            let before = model.sessions[i]
            (model.sessions[i].pane, model.sessions[i].pty) = (true, pty)
            model.sessions[i].activity = AgentStatus(state: "blocked")
            let left = ws.detached.contains(key2)
            toggle()
            st.pick(before.id)
            await rest(0.8)
            shot("8-away")
            // 一覧の出ない窓でも、答えた跡は見える(絵で見る)
            size(700, 900)
            await rest(0.6)
            shot("8-away-narrow")
            // 押し続けた return は、閉じたあとも、ペインに届かない
            func post(_ type: NSEvent.EventType, _ c: String, again: Bool = false) -> Bool {
                guard let w = window(), let e = NSEvent.keyEvent(with: type, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: w.windowNumber, context: nil,
                                                                characters: c, charactersIgnoringModifiers: c, isARepeat: again, keyCode: 36) else { return false }
                let taken = HeldKey.takes(e)
                if !taken { w.sendEvent(e) }
                return taken
            }
            _ = post(.keyDown, "\r")
            var swallowed = 0
            for _ in 0..<8 {
                await rest(0.1)
                if post(.keyDown, "w", again: true) { swallowed += 1 }
            }
            _ = post(.keyUp, "\r")
            check("bring-back-held \(swallowed)", swallowed == 8 && !post(.keyDown, "\r", again: true))
            await rest(0.5)
            size(1440, 900)
            let there = if case .shell(let k) = ws.focusedPane?.content { k == key2 } else { false }
            check("bring-back left=\(left)", left && !st.isOpen && there && !ws.detached.contains(key2) && model.error == nil)
            model.sessions[i] = before
        } else { check("no-shell", false) }
        log("SELFTEST done")
    }

    /// 答えたものが並んだ一覧を撮る(GARENNE_SELFTEST=answer-list)。用意は `answer` と同じ
    static func answerList() async {
        let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] ?? "."
        let st = AnswerState.shared, model = SessionsModel.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible } }
        await rest(4)
        window()?.setFrame(NSRect(x: 60, y: 60, width: 1440, height: 900), display: true)
        let now = UInt64(Date().timeIntervalSince1970 * 1000)
        func one(_ q: String, _ c: String?, _ said: String?, _ min: UInt64) -> AnsweredAsk { AnsweredAsk(ask: q, question: q, choice: c, key: "1", said: said, atMs: now - min * 60_000, full: model.asks[0]) }
        model.show(answered: [
            one("GitHub の検査に、Mac のアプリのテストを足していいですか?", "いいよ:警告音が鳴るなどの不具合を、マージの前に GitHub が見つける。ただし、Mac の検査が1分ほど長くなる(いまは10〜12分)", nil, 12),
            one("許しを聞くツールを main に入れていいですか?", "いいよ", nil, 40),
            one("右のサイドバーの行を、どの高さにしますか?", "詰める", "ただ、名前が切れないようにして", 65),
            one("質問の画面の並べ方を、どうしますか?", nil, "答えるときは質問に集中したいので、ターミナルは聞き直すときだけ出して", 90),
            one("スマホの通知を、入れ替えまで止めておいていいですか?", "いいよ", nil, 130),
        ])
        st.open()
        await rest(2)
        shoot(window(), "\(shots)/2-folded.png")
        st.answeredOpen = true
        await rest(0.8)
        shoot(window(), "\(shots)/1-open.png")
        SelfTest.log("SELFTEST done")
    }

    /// 質問を、答えるモードからペインとワークスペースに移す試し(GARENNE_SELFTEST=answer-out)。用意は `answer` と同じ
    static func answerOut() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = AnswerState.shared, ws = Workspace.shared, model = SessionsModel.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func responder() -> String { window()?.firstResponder.map { "\(type(of: $0))" } ?? "-" }
        func asked(_ id: String) -> [Pane] { ws.spaces.flatMap(\.root.panes).filter { $0.content == .ask(id) } }
        func check(_ name: String, _ ok: Bool) {
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) open=\(st.isOpen) spaces=\(ws.spaces.count) panes=\(ws.panes.map(\.content.title)) focused=\(ws.focusedPane?.content.title ?? "-") responder=\(responder())")
        }
        func until(_ s: Double = 6, _ ok: () -> Bool) async {
            var t = 0.0
            while !ok(), t < s { await rest(0.1); t += 0.1 }
        }
        func menu(_ code: CGKeyCode, _ flags: CGEventFlags) {
            guard let c = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: true) else { return }
            c.flags = flags
            if NSEvent(cgEvent: c).map({ NSApp.mainMenu?.performKeyEquivalent(with: $0) ?? false }) != true { log("SELFTEST BAD menu") }
        }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = [], again: Bool = false) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: again, keyCode: code) else { return }
            if flags.contains(.command) { _ = w.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
        }

        log("SELFTEST start")
        await rest(1.5)
        window()?.setFrame(NSRect(x: 60, y: 60, width: 1440, height: 900), display: true)
        await until { model.asks.contains { $0.onlyHuman && $0.from != nil } }
        guard let ask = model.asks.first(where: { $0.onlyHuman && $0.from != nil }), let lead = ask.from else { return log("SELFTEST BAD no-ask") }
        func terminal() -> NSView? { ws.spaces.flatMap(\.root.panes).first { $0.content == .session(lead) }.flatMap { TerminalStore.shared.existing($0.id) } }

        // このモードだけのターミナルごと、ペインに移す
        st.open(ask.id)
        await rest(0.3)
        st.toTerminal()
        await until { st.partner.flatMap { st.pane(of: $0) }.flatMap { TerminalStore.shared.existing($0.id) }?.window != nil }
        let mine = st.partner.flatMap { st.pane(of: $0) }.flatMap { TerminalStore.shared.existing($0.id) }
        model.drafts[ask.id] = AskDraft(note: "書きかけ")
        menu(2, .maskCommand)
        await rest(1.2)
        check("pane", !st.isOpen && asked(ask.id).count == 1 && ws.focusedPane?.content == .ask(ask.id) && ws.panes.count == 3 && ws.spaces.count == 1)
        check("same-terminal", mine != nil && terminal() === mine && mine?.window != nil && (mine?.superview as? TerminalContainer)?.front == false)
        check("keys", responder() == "AskPaneView" && model.drafts[ask.id]?.note == "書きかけ")
        shoot(window(), "\(shots)/1-pane.png")
        key("1", 18)
        await rest(0.3)
        // 画像の下に隠れている選択肢は、1回目では選ばずに見せ、もう一度押すと選ぶ
        check("reveal-first", model.drafts[ask.id]?.choice == nil)
        shoot(window(), "\(shots)/1-revealed.png")
        key("1", 18)
        await rest(0.3)
        check("choose", model.drafts[ask.id]?.choice == ask.choices[0].key)

        // ターミナルにいるときに質問のペインを押すと、キーもそこへ移る(枠だけが移って、打ったものがターミナルに届かないように)
        if let w = window(), let box = ws.focusedPane.flatMap({ TerminalStore.shared.existing($0.id) }) {
            func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint { let p = box.convert(NSPoint(x: x, y: box.isFlipped ? y : box.bounds.height - y), to: nil); return CGPoint(x: p.x, y: w.frame.height - p.y) }
            // 本物の押下と同じに、イベントの列に入れる(文の欄は、離すまでの続きを自分で列から取る)
            func click(_ w: NSWindow, _ p: CGPoint) {
                for t in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                    NSEvent.mouseEvent(with: t, location: NSPoint(x: p.x, y: w.frame.height - p.y), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                       windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: t == .leftMouseUp ? 0 : 1).map { NSApp.postEvent($0, atStart: false) }
                }
            }
            /// 文を書く欄の真ん中(部品の大きさは macOS の版で違うので、場所は聞く)
            func note() -> CGPoint {
                func find(_ v: NSView) -> NSView? { (v as? NSTextField).flatMap { $0.isEditable && !$0.isHiddenOrHasHiddenAncestor ? $0 : nil } ?? v.subviews.lazy.compactMap(find).first }
                guard let f = find(box) else { log("SELFTEST BAD 文の欄が見つからない"); return .zero }
                let p = f.convert(NSPoint(x: f.bounds.midX, y: f.bounds.midY), to: nil)
                return CGPoint(x: p.x, y: w.frame.height - p.y)
            }
            func toTerminal() async { w.makeFirstResponder(mine); await rest(0.4) }
            await toTerminal()
            let away = ws.focusedPane?.content == .session(lead)
            click(w, at(4, box.bounds.height - 6))
            await rest(0.5)
            check("click-margin", away && responder() == "AskPaneView" && ws.focusedPane?.content == .ask(ask.id))
            await toTerminal()
            click(w, note())
            await rest(0.6)
            check("click-note", (w.firstResponder as? NSTextView)?.isEditable == true && ws.focusedPane?.content == .ask(ask.id))
            click(w, at(4, box.bounds.height - 6))
            await rest(0.5)
            // 書いていた欄からターミナルに移り、余白を押すと、欄でなく選択肢に戻る
            click(w, note())
            await rest(0.6)
            await toTerminal()
            click(w, at(4, box.bounds.height - 6))
            await rest(0.6)
            check("margin-again", responder() == "AskPaneView")
            // 選択肢までスクロールしているので、頭に戻してから
            func scroll(_ v: NSView) -> NSScrollView? { (v as? NSScrollView).flatMap { $0.documentView is NSText ? nil : $0 } ?? v.subviews.lazy.compactMap(scroll).first }
            if let s = scroll(box) { s.contentView.scroll(to: .zero); s.reflectScrolledClipView(s.contentView) } else { log("SELFTEST BAD no-scroll") }
            await rest(0.4)
            // 質問の文を引いて選ぶと、選んだままになり、引用は、質問を書いたリードに入る
            let (from, to) = (at(26, 57), at(150, 57))
            for (t, p) in [(NSEvent.EventType.leftMouseDown, from), (.leftMouseDragged, CGPoint(x: (from.x + to.x) / 2, y: from.y)), (.leftMouseDragged, to), (.leftMouseUp, to)] {
                NSEvent.mouseEvent(with: t, location: NSPoint(x: p.x, y: w.frame.height - p.y), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: t == .leftMouseUp ? 0 : 1).map { NSApp.postEvent($0, atStart: false) }
            }
            await rest(0.8)
            let picked = w.firstResponder as? NSText
            check("drag-select \(picked?.selectedRange.length ?? -1)", picked?.isEditable == false && (picked?.selectedRange.length ?? 0) > 0)
            Quote.shared.run()
            // 偽のリードは貼り付けを受けられないので、断る文に出る名前で、入れる先を確かめる
            await until { model.error != nil }
            check("quote error=\(model.error ?? "-")", model.error?.contains(model.name(of: lead)) == true)
            model.error = nil
            click(w, at(4, box.bounds.height - 6))
            await rest(0.6)
            // 「どれでもない」を数字で選ぶと、そのまま書ける(頭に戻して選択肢が隠れたので、1回目は見せるだけ)
            key("\(ask.choices.count)", 18)
            await rest(0.6)
            key("\(ask.choices.count)", 18, again: true)
            await rest(0.3)
            check("reveal-again", model.drafts[ask.id]?.choice == ask.choices[0].key)
            key("\(ask.choices.count)", 18)
            await rest(0.6)
            check("write-other", model.drafts[ask.id]?.choice == AskDraft.other && (w.firstResponder as? NSTextView)?.isEditable == true)
            // 切り替えの画面を開いて戻っても、書いていた欄の終わりから続けられる
            SwitcherState.shared.toggle()
            await rest(0.6)
            SwitcherState.shared.close()
            ws.refocus()
            await rest(0.8)
            let t = w.firstResponder as? NSTextView
            check("resume at=\(t?.selectedRange() ?? NSRange()) text=\(t?.string ?? "-")", t?.isEditable == true && t?.string == "書きかけ" && t?.selectedRange() == NSRange(location: 4, length: 0))
            key("\u{1b}", 53)
            await rest(0.5)
            check("esc", responder() == "AskPaneView" && !st.isOpen)
            // 看板の後ろに隠れているあいだは、受け手にならず、答えもしない
            let before = model.drafts[ask.id]
            KanbanState.shared.toggle()
            await rest(0.8)
            w.makeFirstResponder(box)
            key("1", 18)
            key("\r", 36, .command)
            await rest(0.6)
            check("hidden", !AskPaneView.contains(w.firstResponder) && model.drafts[ask.id] == before && model.asks.contains { $0.id == ask.id })
            KanbanState.shared.close()
            await rest(0.6)
            click(w, at(4, box.bounds.height - 6))
            await rest(0.5)
            key("1", 18)
            await rest(0.3)
        }

        // 質問のペインから答えるモードに戻ると、同じ質問が選ばれている。もう一度、新しいワークスペースへ
        menu(0, [.maskCommand, .maskShift])
        await rest(1)
        check("back", st.isOpen && st.picked == ask.id)
        menu(45, .maskCommand)
        await rest(1.5)
        check("space", !st.isOpen && ws.spaces.count == 2 && asked(ask.id).count == 1 && ws.panes.count == 2 && ws.focusedPane?.content == .ask(ask.id))
        check("moved-terminal", terminal() === mine && mine?.window != nil && ws.spaces[0].root.panes.count == 1)
        shoot(window(), "\(shots)/2-space.png")

        // 答えると、何と答えたかが残り、閉じるとターミナルだけになる
        if ask.choices[0].text != nil { model.drafts[ask.id]?.text = "試し" }
        key("\r", 36, .command)
        await until { !model.asks.contains { $0.id == ask.id } }
        await rest(0.5)
        check("answered error=\(model.drafts[ask.id]?.error ?? "-")", !model.asks.contains { $0.id == ask.id } && asked(ask.id).count == 1 && model.answered.first?.question == ask.question)
        shoot(window(), "\(shots)/3-answered.png")
        // 答え終えたあとに選んだ文の引用も、同じリードに向かう
        if let w = window(), let box = ws.focusedPane.flatMap({ TerminalStore.shared.existing($0.id) }) {
            let (from, to) = (NSPoint(x: 16, y: box.isFlipped ? 21 : box.bounds.height - 21), NSPoint(x: 150, y: box.isFlipped ? 21 : box.bounds.height - 21))
            for (t, p) in [(NSEvent.EventType.leftMouseDown, from), (.leftMouseDragged, NSPoint(x: 80, y: from.y)), (.leftMouseDragged, to), (.leftMouseUp, to)] {
                NSEvent.mouseEvent(with: t, location: box.convert(p, to: nil), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: t == .leftMouseUp ? 0 : 1).map { NSApp.postEvent($0, atStart: false) }
            }
            await rest(0.8)
            Quote.shared.run()
            await until { model.error != nil }
            check("quote-after error=\(model.error ?? "-")", model.error?.contains(model.name(of: lead)) == true)
            model.error = nil
            // キーがほかへ移っていても、質問の画像は、同じリードに向かう
            let other = NSTextField(frame: NSRect(x: 0, y: 0, width: 20, height: 20))
            w.contentView?.addSubview(other)
            w.makeFirstResponder(other)
            await rest(0.4)
            Quote.shared.run(images: ["\(shots)/1-pane.png"])
            await until { model.error != nil }
            check("quote-picture responder-in=\(AskPaneView.contains(w.firstResponder)) error=\(model.error ?? "-")", !AskPaneView.contains(w.firstResponder) && model.error?.contains(model.name(of: lead)) == true)
            other.removeFromSuperview()
            model.error = nil
        }
        // ほかのワークスペースを見て戻っても、答えた跡は残る
        let here = ws.current
        ws.switchTo(ws.spaces[0].id)
        await rest(0.6)
        ws.switchTo(here)
        await rest(0.8)
        let kept = asked(ask.id).first.flatMap { TerminalStore.shared.existing($0.id) as? AskPaneView }?.memory
        check("answered-again", kept?.last?.id == ask.id && kept?.answered?.choice == ask.choices[0].label)
        shoot(window(), "\(shots)/4-answered-again.png")
        ws.closeAsk(ask.id)
        await rest(0.8)
        check("closed", asked(ask.id).isEmpty && ws.focusedPane?.content == .session(lead) && responder() == "TerminalNSView")
        // 別につないだターミナルを渡しても、同じセッションのペインは1つのまま。移せる質問が無ければ、⌘N はふだんの動き
        if let other = model.asks.first(where: { $0.onlyHuman }) {
            ws.openAsk(other.id, name: "試し", talk: Pane(content: .session(lead)), newSpace: false, wide: true)
            await rest(1)
            check("one-terminal", ws.spaces.flatMap(\.root.panes).filter { $0.content == .session(lead) }.count == 1 && asked(other.id).count == 1)
        }
        let n = ws.spaces.count
        st.open()
        st.pick(nil)
        await rest(0.5)
        menu(45, .maskCommand)
        await rest(0.8)
        check("plain-new-space", !st.isOpen && ws.spaces.count == n + 1)
        log("SELFTEST done")
    }
}
#endif

#if DEBUG
import AppKit
import SwiftUI

extension SelfTest {
    /// 読んでいない出来事の紙芝居の試し(GARENNE_SELFTEST=slides)。はじめに本体に聞いたものを1度出し、あとは作りものでめくる
    static func slides() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = SlidesState.shared, model = SessionsModel.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func size(_ w: CGFloat, _ h: CGFloat) { window()?.setFrame(NSRect(x: 60, y: 60, width: w, height: h), display: true) }
        func shot(_ name: String) { shoot(window(), "\(shots)/\(name).png") }
        func key(_ code: UInt16, _ flags: NSEvent.ModifierFlags = [], _ chars: String = "", again: Bool = false) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: again, keyCode: code) else { return }
            if flags.contains(.command) { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
        }
        func check(_ name: String, _ ok: Bool) {
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) open=\(st.isOpen) at=\(st.run.at)/\(st.deck.count) done=\(st.run.done.count) responder=\(window()?.firstResponder.map { "\(type(of: $0))" } ?? "-")")
        }
        let left: UInt16 = 123, right: UInt16 = 124, down: UInt16 = 125, esc: UInt16 = 53

        log("SELFTEST start")
        await rest(2)
        size(1280, 820)
        await rest(2)
        key(32, [.command, .shift], "u")
        for _ in 0..<100 where st.loading || !st.isOpen { await rest(0.1) }
        check("real-open", st.isOpen && !st.loading && st.error == nil)
        await rest(0.5)
        shot("0-real")
        key(32, [.command, .shift], "u")
        await rest(0.5)
        check("key-closes", !st.isOpen && window()?.firstResponder !== window())

        // ここからは作りもの。本体には何も頼まない
        st.held = true
        let now = UInt64(Date().timeIntervalSince1970 * 1000)
        func at(_ min: UInt64) -> UInt64 { now - min * 60_000 }
        var n = 0
        func ev(_ min: UInt64, _ text: String, _ note: String? = nil) -> SlideEvent {
            n += 1
            return SlideEvent(atMs: at(min), key: "x:\(n).0", note: note, text: text)
        }
        let url = "https://github.com/example/sample/pull/45"
        let asked = Ask(background: "書き出したものを、表計算で開くか、ほかのプログラムに渡すかで決まる。",
                        brief: "利用者が、一覧を外に書き出せるようにする。形式を1つに決めないと、書き出しの部分を作り始められない。",
                        choices: [Choice(effect: "表計算でそのまま開ける。入れ子の項目は、1つの欄にまとまる", key: "1", label: "CSV"),
                                  Choice(effect: "入れ子の項目も、そのまま残る。表計算では、開く前に変換が要る", key: "2", label: "JSON"), Choice(key: "other", label: "どれでもない(文で答える)", text: "答え")],
                        detail: "書き出す項目は 12 個。そのうち、入れ子は「ラベル」と「担当した人」の2つ。",
                        human: true, id: "q-sample", question: "書き出しの形式を、どちらにしますか?", task: "t-a", title: "書き出しを足す")
        let steps = (0..<14).map { i in SlideItem(events: [ev(UInt64(90 - i), "始めた"), ev(UInt64(89 - i), "通った", "見本の結果 \(i)")], id: "step:\(i)", label: "ステップ", stand: .done, title: "確かめること \(i)") }
        let deck = [
            Slide(ask: asked.id, id: "ask:q", items: [SlideItem(events: [ev(12, "人に聞いた")], id: "ask:q", label: "質問", stand: .waiting, title: asked.question)],
                  repo: "sample", stand: .waiting, task: "t-a", title: asked.question, work: "書き出しを足す"),
            Slide(id: "pr:48", items: [SlideItem(events: [ev(70, "開いた"), ev(40, "CI が落ちた"), ev(20, "CI が落ちた")], id: "pr:48", label: "PR sample #48", stand: .failed, title: "検索の結果を、日付の順に並べる", url: url)],
                  repo: "sample", stand: .failed, task: "t-b", title: "検索の結果を、日付の順に並べる", work: "検索を使いやすくする"),
            Slide(id: "task:b", items: [
                SlideItem(events: [ev(80, "開いた"), ev(50, "CI が通った"), ev(30, "マージされた")], id: "pr:45", label: "PR sample #45", stand: .done, title: "絞り込みを足す", url: url),
                SlideItem(events: [ev(60, "人に聞いた"), ev(55, "答えた", "はじめは、全部を出す")], id: "ask:b", label: "質問", stand: .done, title: "絞り込みの、はじめの値"),
                SlideItem(events: [ev(25, "開いた")], id: "pr:9", label: "PR other-repo #9", stand: .going, title: "共通の部分を、ほかのリポジトリに移す", url: url),
            ], repo: "sample", stand: .going, task: "t-b", work: "検索を使いやすくする"),
            Slide(id: "task:c", items: steps, repo: "sample", stand: .done, task: "t-c", work: "とても長い題の付いた仕事で、1行には収まらないので折り返して、下のものがその分だけ下がるもの"),
        ]
        // どのリポジトリの、どの仕事の話かが、どの1枚にもある
        check("work-named", deck.allSatisfy { $0.repo != nil && $0.work != nil })
        model.asks = [asked]
        st.open()
        st.show(Unread(count: 39, missing: "リリースと、クラウドに出した仕事は、本体に記録が無いので出ない", slides: deck, unknown: []))
        await rest(0.8)
        check("first", st.slide?.id == "ask:q" && st.run.done.isEmpty)
        shot("1-question")
        // 開いただけ・前へ・下へ・押しっぱなしでは、読んだことにならない
        key(left)
        key(down)
        await rest(0.4)
        key(right, again: true)
        key(right, [.option])
        await rest(0.4)
        check("nothing-read", st.run.at == 0 && st.run.done.isEmpty && st.run.detailed)
        key(esc)
        await rest(0.3)
        check("esc-folds", st.isOpen && !st.run.detailed)
        key(right)
        await rest(0.6)
        check("next-reads-one", st.run.at == 1 && st.run.done == ["ask:q"])
        shot("2-failed")
        key(right)
        await rest(0.6)
        shot("3-work")
        key(down)
        await rest(0.6)
        check("detail", st.run.detailed && st.run.at == 2)
        shot("4-events")
        key(left)
        await rest(0.6)
        check("back-keeps", st.run.at == 1 && st.run.done == ["ask:q", "pr:48"])
        st.putBack()
        check("put-back", st.run.done == ["ask:q"])
        await rest(0.3)
        key(right)
        key(right)
        await rest(0.6)
        // 戻した1枚は、通っても読んだことにならない
        check("long", st.run.at == 3 && st.run.done == ["ask:q", "task:b"])
        shot("5-long")
        key(down)
        await rest(0.3)
        (0..<4).forEach { _ in key(down) }
        await rest(0.8)
        shot("6-long-scrolled")
        size(620, 560)
        await rest(0.8)
        shot("7-narrow")
        size(1280, 820)
        key(right)
        await rest(0.6)
        check("end", st.slide == nil && st.run.done.count == 3)
        shot("8-end")
        // 残りも全部読んだ・取り消す
        st.rewind()
        key(right)
        await rest(0.4)
        st.readAll()
        await rest(0.5)
        check("all", st.slide == nil && st.run.done.count == 4 && st.run.swept.count == 3)
        shot("9-all")
        st.undoAll()
        await rest(0.5)
        check("undo-all", st.run.at == 1 && st.run.done == ["ask:q"])
        // 答えたら、質問の1枚は「もう待っていない」になる
        model.asks = []
        st.rewind()
        await rest(0.5)
        shot("10-answered")
        // 閉じたあとに届いたキーでは、めくらない。ペインの操作は、閉じてから動く
        SwitcherState.command {}
        key(right)
        await rest(0.5)
        check("command-closes", !st.isOpen && st.run.done.isEmpty)
        // ほかの全面の画面とは、同時に出さない
        KanbanState.shared.open()
        await rest(0.5)
        check("kanban-replaces", !st.isOpen && KanbanState.shared.isOpen)
        st.open()
        await rest(0.5)
        check("replaces-kanban", st.isOpen && !KanbanState.shared.isOpen)
        key(esc)
        await rest(0.5)
        check("esc-closes", !st.isOpen)
        st.held = false
        log("SELFTEST done")
    }

    /// 紙芝居の1枚の上で、質問に答える試し(GARENNE_SELFTEST=slides-answer)。テスト用のサーバーに出した質問に、マウスで選んで答える
    static func slidesAnswer() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = SlidesState.shared, model = SessionsModel.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func shot(_ name: String) { shoot(window(), "\(shots)/\(name).png") }
        func check(_ name: String, _ ok: Bool) {
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) at=\(st.run.at)/\(st.deck.count) done=\(st.run.done.count) responder=\(window()?.firstResponder.map { "\(type(of: $0))" } ?? "-")")
        }
        func right() {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: "", charactersIgnoringModifiers: "", isARepeat: false, keyCode: 124) else { return }
            w.sendEvent(e)
        }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            // 裏で動くアプリでは、アプリの入り口に送った ⌘ のキーが、ウィンドウに届かないことがある
            if flags.contains(.command) { _ = w.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
        }
        func controls() -> [NSControl] {
            func all(_ v: NSView) -> [NSControl] { ((v as? NSControl).map { [$0] } ?? []) + v.subviews.flatMap(all) }
            return window()?.contentView.map(all)?.filter { !$0.isHiddenOrHasHiddenAncestor && !$0.visibleRect.isEmpty } ?? []
        }
        /// 見える所まで送ってから、マウスで1回押す。`off` は、左端のまん中からのずれ(下が正)。見つからないか、送っても見えなければ false
        func click(_ v: NSView?, _ off: CGPoint = CGPoint(x: 8, y: 0)) async -> Bool {
            guard let v, let w = window() else { return false }
            v.scrollToVisible(v.bounds.insetBy(dx: 0, dy: -60))
            await rest(0.4)
            let r = v.convert(v.bounds, to: nil), clip = v.enclosingScrollView.map { $0.convert($0.bounds, to: nil) }
            let p = CGPoint(x: r.minX + off.x, y: r.midY - off.y)
            guard clip?.contains(p) == true else { return false }
            // 文の欄は、押すと離されるまで待つので、離したことを先に並べておく
            func mouse(_ t: NSEvent.EventType) -> NSEvent? {
                NSEvent.mouseEvent(with: t, location: p, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                   windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: t == .leftMouseUp ? 0 : 1)
            }
            guard let down = mouse(.leftMouseDown), let up = mouse(.leftMouseUp) else { return false }
            NSApp.postEvent(up, atStart: false)
            w.sendEvent(down)
            await rest(0.6)
            return true
        }
        /// 選択肢のラジオボタン(上から)と、ひとことの欄。カードの中のものだけ
        func radios() -> [NSControl] {
            controls().filter { $0 is NSButton && $0.enclosingScrollView != nil && $0.frame.width < 20 }.sorted { $0.convert($0.bounds, to: nil).midY > $1.convert($1.bounds, to: nil).midY }
        }
        func note() -> NSTextField? { controls().compactMap { $0 as? NSTextField }.first(where: \.isEditable) }

        log("SELFTEST start")
        await rest(2)
        window()?.setFrame(NSRect(x: 60, y: 60, width: 1280, height: 820), display: true)
        await rest(2)
        st.open()
        for _ in 0..<100 where st.loading { await rest(0.1) }
        // 「効果」と「くわしく」のある質問の1枚まで、めくる
        func asked() -> Ask? { st.slide?.ask.flatMap { id in model.asks.first { $0.id == id } } }
        for _ in 0..<st.deck.count where asked()?.detail == nil || asked()?.choices.first?.effect == nil {
            right()
            await rest(0.5)
        }
        guard let ask = asked(), ask.detail != nil else {
            check("question-with-effect-and-detail", false)
            return log("SELFTEST done")
        }
        let at = st.run.at, id = st.slide?.id
        check("named", st.slide?.repo != nil && st.slide?.work != nil)
        shot("1-question")
        // 画像のある質問でも、開いたときに、選択肢の全部が見えている
        check("choices-visible-at-once", radios().allSatisfy { r in r.enclosingScrollView.map { $0.convert($0.bounds, to: nil).contains(r.convert(r.bounds, to: nil)) } == true })
        check("radios", radios().count == ask.choices.count)
        // 「くわしく」は、1つ目の選択肢のすぐ上の行。閉じていて、押すと開き、下のものが下がる
        func gap() -> CGFloat? {
            guard let a = note(), let top = a.enclosingScrollView?.documentView else { return nil }
            return a.convert(a.bounds, to: top).midY
        }
        _ = radios().first?.scrollToVisible(NSRect(x: 0, y: -200, width: 16, height: 400))
        await rest(0.5)
        shot("2-effect")
        let folded = gap()
        let opened = await click(radios().first, CGPoint(x: 4, y: -33))
        await rest(0.5)
        check("detail-opens", opened && folded != nil && gap().map { abs($0 - folded!) > 20 } == true)
        shot("3-detail")
        // ひとことを書いているあいだの → では、めくらない
        let wrote = await click(note())
        right()
        await rest(0.4)
        check("arrow-in-the-note-does-not-turn", wrote && st.run.at == at && !st.run.done.contains(id ?? ""))
        let choice = ask.choices[0]
        let picked = await click(radios().first)
        check("click-picks", picked && model.drafts[ask.id]?.choice == choice.key)
        shot("4-picked")
        // 「答える」は、ひとことの欄のすぐ右
        let sent = await click(note(), CGPoint(x: (note()?.bounds.width ?? 0) + 38, y: 0))
        for _ in 0..<50 where model.asks.contains(where: { $0.id == ask.id }) { await rest(0.1) }
        await rest(0.5)
        check("answered", sent && !model.asks.contains { $0.id == ask.id } && model.answered.first?.ask == ask.id && model.answered.first?.key == choice.key)
        // 答えても、見ている1枚は動かず、めくるまでは読んだことにならない
        check("answering-keeps-the-slide", st.slide?.id == id && st.run.at == at && !st.run.done.contains(id ?? "") && st.error == nil)
        shot("5-answered")
        check("the-answer-is-shown", model.answered.first { $0.ask == st.slide?.ask }?.choice == choice.label)
        right()
        await rest(0.6)
        check("then-turns", st.run.at == at + 1 && st.run.done.contains(id ?? "") && st.error == nil)
        // 次の質問は、キーだけで答える
        if let next = asked() {
            key("2", 19)
            await rest(0.5)
            check("number-picks", model.drafts[next.id]?.choice == next.choices[1].key && model.asks.contains { $0.id == next.id })
            shot("6-keys")
            key("0", 29)
            await rest(0.4)
            let unfolded = st.unfolded == next.id
            // 手前にパレットが重なっているあいだは、後ろの質問に答えない
            PaletteState.shared.open()
            await rest(0.6)
            key("\r", 36, .command)
            await rest(1)
            check("not-behind-the-palette", st.isOpen && model.asks.contains { $0.id == next.id } && model.drafts[next.id]?.sending != true)
            PaletteState.shared.close()
            await rest(0.5)
            // 文の要るものを番号で選ぶと、そのまま書ける
            key("\(next.choices.count)", 20)
            await rest(0.6)
            check("text-choice-moves-to-the-field", window()?.firstResponder is NSTextView && model.drafts[next.id]?.choice == AskDraft.other)
            window()?.makeFirstResponder(nil)
            await rest(0.4)
            key("2", 19)
            await rest(0.4)
            check("back-to-numbers", unfolded && model.drafts[next.id]?.choice == next.choices[1].key)
            // 変換の途中では送らない
            if await click(note()), let t = window()?.firstResponder as? NSTextView {
                t.setMarkedText("いそぎ", selectedRange: NSRange(location: 3, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
                key("\r", 36, .command)
                await rest(0.8)
                check("not-while-composing", model.asks.contains { $0.id == next.id } && model.drafts[next.id]?.sending != true)
                // 日本語入力が確定するときと同じに、文を入れて変換を終える
                t.insertText("急ぎません", replacementRange: NSRange(location: NSNotFound, length: 0))
                await rest(0.4)
                check("composed \(t.hasMarkedText()) \(model.drafts[next.id]?.note ?? "-")", !t.hasMarkedText() && model.drafts[next.id]?.note == "急ぎません")
            } else { check("note-focus", false) }
            await rest(0.4)
            key("\r", 36, .command)
            // 質問が一覧から消えるのと、答えの記録が入るのは、どちらが先になることもある
            for _ in 0..<50 where model.asks.contains(where: { $0.id == next.id }) || model.answered.first?.ask != next.id { await rest(0.1) }
            // 書く欄にいるままでも、ひとことごと送られる
            check("cmd-return-answers \(model.answered.first?.choice ?? "-") \(model.answered.first?.said ?? "-")", model.answered.first?.ask == next.id && model.answered.first?.key == next.choices[1].key && model.answered.first?.said == "急ぎません")
            // 「くわしく」を開いたまま閉じても、次に開いたときは閉じている
            let left = st.unfolded == next.id
            st.close()
            check("unfolded-is-forgotten", left && st.unfolded == nil)
        } else { check("next-question", false) }
        log("SELFTEST done")
    }
}
#endif

#if DEBUG
import AppKit

extension SelfTest {
    /// 渡された資料の試し(GARENNE_SELFTEST=handed)。先に `scripts/verify.sh handed <置き場>` を流す(窓口と、作り物を答える terrier を用意する)
    static func handed() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"], let files = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_FILES"] else { return }
        let model = SessionsModel.shared, ws = Workspace.shared, home = (files as NSString).deletingLastPathComponent
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func check(_ name: String, _ ok: Bool) { log("SELFTEST \(ok ? "ok" : "BAD") \(name) error=\(model.error ?? "-")") }
        /// 本物と同じに、Apple event で届ける(自分に送る)
        func send(_ link: String) {
            let e = NSAppleEventDescriptor(eventClass: AEEventClass(kInternetEventClass), eventID: AEEventID(kAEGetURL), targetDescriptor: .currentProcess(),
                                           returnID: AEReturnID(kAutoGenerateReturnID), transactionID: AETransactionID(kAnyTransactionID))
            e.setParam(NSAppleEventDescriptor(string: link), forKeyword: keyDirectObject)
            do { _ = try e.sendEvent(options: .noReply, timeout: 5) } catch { log("SELFTEST BAD send \(error)") }
        }
        /// 窓口の入力欄に届いたもの
        func got() -> String {
            let all = (try? FileManager.default.contentsOfDirectory(atPath: home)) ?? []
            return all.filter { $0.hasPrefix("got-") }.compactMap { FileManager.default.contents(atPath: home + "/" + $0) }.map { String(decoding: $0, as: UTF8.self) }.joined()
        }
        let a = "01" + String(repeating: "a", count: 24), b = "01" + String(repeating: "b", count: 24), c = "01" + String(repeating: "c", count: 24), none = "01" + String(repeating: "z", count: 24)
        log("SELFTEST start")
        let many = (0...Handed.limit).map { "terrier=01" + String(repeating: "\($0 % 10)", count: 23) + ($0 > 9 ? "1" : "0") }.joined(separator: "&")
        let links: [(String, String, [String]?)] = [
            ("one", "garenne://quote?terrier=\(a)", [a]), ("two", "garenne://quote?terrier=\(a)&terrier=\(b)", [a, b]), ("twice", "garenne://quote?terrier=\(a)&terrier=\(a)", [a]),
            ("empty", "garenne://quote", nil), ("host", "garenne://run?terrier=\(a)", nil), ("path", "garenne://quote/x?terrier=\(a)", nil), ("other", "garenne://quote?terrier=\(a)&text=x", nil),
            ("upper", "garenne://quote?terrier=\(a.uppercased())", nil), ("flag", "garenne://quote?terrier=--root", nil), ("scheme", "https://quote?terrier=\(a)", nil),
            ("many", "garenne://quote?\(many)", nil),
        ]
        for (name, link, want) in links { check("ids-\(name)", Handed.ids(link) == want) }
        check("why-denied", HandedText.refused("terrier: 置き場を読めない: open /x: operation not permitted").contains("macOS"))
        check("why-old", HandedText.refused("terrier: 知らないコマンド: show\n使い方:").contains("古く"))
        check("why-other", HandedText.refused("terrier: 見本のわけ\n使い方:") == "terrier の資料を入れられない:見本のわけ")
        func line(_ url: String) -> String { Handed.lines([Handed.Shown.Item(id: a, title: "題", url: url)])[1] }
        check("url-japanese", line("https://example.com/日本語") == "題 https://example.com/%E6%97%A5%E6%9C%AC%E8%AA%9E (\(a))")
        check("url-mixed", line("https://example.com/%20a/日本?q=%26x&r=@$") == "題 https://example.com/%20a/%E6%97%A5%E6%9C%AC?q=%26x&r=%40%24 (\(a))")
        check("url-loose", line("https://example.com/list?ids[]=1&q=100%") == "題 https://example.com/list?ids%5B%5D=1&q=100%25 (\(a))")
        check("url-bad", ["javascript:alert(1)", "https://a@example.com/", "https://example.com/ x", "https://example.com/\u{200B}x"].allSatisfy { line($0) == "題 \(HandedText.noUrl) (\(a))" })
        check("protected", GhosttyRuntime.shared.protectsPaste)
        await rest(3)
        window()?.setFrame(NSRect(x: 60, y: 60, width: 1200, height: 760), display: true)
        guard let desk = model.desk else { return log("SELFTEST BAD no-desk") }
        // 看板を見ていても、窓口のペインが出て、その入力欄に入る
        KanbanState.shared.open()
        await rest(0.8)
        send("garenne://quote?terrier=\(a)&terrier=\(b)")
        await rest(5)
        let first = got(), marks = first.components(separatedBy: "\u{1b}[200~").count - 1
        check("shown", !KanbanState.shared.isOpen && ws.focusedPane?.content == .session(desk.id))
        check("quoted \(marks)", model.error == nil && marks == 4 && first.contains("> " + HandedText.head(2)) && first.contains("https://example.com/%40a/%24skill (\(a))") && first.contains("(\(b))"))
        // 題は1行で、囲みの外に出ない。ファイルを指す @ は残らない。URL の形でないものは載せない
        check("clean", !first.contains("@") && !first.contains("$") && !first.contains("\u{202E}") && !first.contains("javascript:") && first.contains("> 見本 > 二行め") && first.contains("…")
            && !first.unicodeScalars.contains { $0 == "\u{200B}" || (0xE0000...0xE007F).contains($0.value) })
        // 囲みの中の行は、入れた数だけ。見出しがいつも先頭で、題の中の「改行と >」が、別の行に見えない
        let rows = first.replacing(#/\u{1b}\[20[01]~/#, with: "").split(whereSeparator: \.isNewline)
        check("rows \(rows.count)", rows.count == 3 && rows[0] == "> " + HandedText.head(2) && rows[1].hasPrefix("> 見本 > 二行め"))
        let outside = first.replacing(#/\u{1b}\[200~[\s\S]*?\u{1b}\[201~/#, with: "")
        check("not-sent", !outside.contains("\r") && !outside.contains("\n"))
        SelfTest.shoot(window(), "\(shots)/1-quoted.png")
        // 続けて渡すと、両方を順に扱う:URL の無いものは入り、無いものを断ったわけは、最後まで残る。結合文字を連ねた題も切る
        send("garenne://quote?terrier=\(none)")
        send("garenne://quote?terrier=\(c)")
        await rest(4)
        let second = got()
        check("in-turn", second.contains("> e\u{301}\u{301} (\(c))") && second.utf8.count - first.utf8.count < 1000 && model.error?.contains("見つからない") == true)
        // 断るとき:何も入れず、わけを出す
        func refused(_ name: String, _ link: String, _ why: String) async {
            let before = got()
            model.error = nil
            send(link)
            await rest(2)
            check(name, model.error?.contains(why) == true && got() == before)
        }
        await refused("missing", "garenne://quote?terrier=\(none)", "見つからない")
        SelfTest.shoot(window(), "\(shots)/2-missing.png")
        await refused("bad-link", "garenne://run?terrier=\(a)", HandedText.bad)
        if let i = model.sessions.firstIndex(where: { $0.id == desk.id }) {
            let was = model.sessions[i].activity
            model.sessions[i].activity = AgentStatus(state: "blocked")
            await refused("blocked", "garenne://quote?terrier=\(a)", "人の答えを待っている")
            model.sessions[i].activity = was
        }
        // 待つあいだに人が打つと、入れない(打った字だけが届く)
        model.error = nil
        send("garenne://quote?terrier=\(a)")
        // 待っていた2つめも、入れない
        send("garenne://quote?terrier=\(b)")
        try? await Task.sleep(for: .milliseconds(30))
        if let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: w.windowNumber, context: nil,
                                                      characters: "k", charactersIgnoringModifiers: "k", isARepeat: false, keyCode: 40) { w.sendEvent(e) }
        await rest(2)
        let third = got()
        check("typed", model.error == HandedText.moved && third.count == second.count + 1)
        // 打っている途中に届いても、窓口に切り替えない
        if let other = ws.panes.first(where: { $0.content != .session(desk.id) }) {
            ws.focus(space: ws.current, pane: other.id)
            await rest(0.5)
            model.error = nil
            HandedInbox.strokes += 1
            send("garenne://quote?terrier=\(a)")
            await rest(1.5)
            check("typing", model.error == HandedText.moved && ws.focused == other.id && got() == third)
            // 名前を変える窓が開いているとき
            RenameSpace.shared.begin()
            await rest(1.2)
            model.error = nil
            send("garenne://quote?terrier=\(a)")
            await rest(1.5)
            check("asking", model.error == HandedText.asking && ws.focused == other.id && got() == third)
            RenameSpace.shared.isOpen = false
            await rest(0.8)
            window()?.makeFirstResponder(TerminalStore.shared.existing(other.id))
            await rest(0.3)
            // かな漢字の変換の途中で、手を止めているとき
            if let v = window()?.firstResponder as? TerminalNSView {
                v.setMarkedText("しりょう", selectedRange: NSRange(location: 4, length: 0), replacementRange: NSRange(location: NSNotFound, length: 0))
                model.error = nil
                send("garenne://quote?terrier=\(a)")
                await rest(1.5)
                check("converting", v.hasMarkedText() && model.error == HandedText.moved && ws.focused == other.id && got() == third)
                v.unmarkText()
            } else { check("no-terminal", false) }
        } else { check("no-other", false) }
        // 続けて渡しすぎたら、あとのものは断る
        for _ in 0..<8 { send("garenne://run") }
        await rest(1.5)
        check("too-many", model.error == HandedText.tooMany && got() == third)
        let all = model.sessions
        model.sessions.removeAll { $0.id == desk.id }
        await refused("no-desk", "garenne://quote?terrier=\(a)", HandedText.noDesk)
        model.sessions = all
        log("SELFTEST done")
    }
}
#endif

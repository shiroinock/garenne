import AppKit
import Combine
import GhosttyKit

/// 選んだ文を、引用の形で、エージェントの入力欄に入れる(⌘⇧C)。送信はしない。書きかけにも触らない
@MainActor
final class Quote {
    static let shared = Quote()
    /// これより長い文は入れない(大きなファイルを全部選んだときに、入力欄が固まらないように)
    static let limit = 100_000
    /// 手前だったペイン(新しい順)
    private var recent: [UUID] = []
    private var watch: AnyCancellable?

    /// 手前のペインの移り変わりを見始める
    func start() {
        let ws = Workspace.shared
        watch = ws.$spaces.combineLatest(ws.$current).compactMap { spaces, id in spaces.first { $0.id == id }?.focused }
            .removeDuplicates()
            .sink { [weak self] id in self?.recent = [id] + (self?.recent ?? []).filter { $0 != id }.prefix(30) }
    }

    func run() {
        // 答えるモードでは、右のターミナルに入れる
        if AnswerState.shared.isOpen { return answer() }
        // 窓に重ねた画面が出ているあいだは、見えているのが選んだ文でも入れる先でもない
        guard !SwitcherState.takesKeys else { return }
        guard let (text, count) = picked() else { return }
        let model = SessionsModel.shared, ws = Workspace.shared
        guard let (pane, session) = target() else { return refuse("引用を入れるエージェントのペインが、このワークスペースに無い", "no-agent", count) }
        guard put(text, session, TerminalStore.shared.existing(pane) as? TerminalNSView, count) else { return }
        // 重ねて出しているサイドバーは、入れた先を隠すので閉じる
        SidebarState.shared.yield()
        ws.focus(space: ws.current, pane: pane)
    }

    /// 答えるモードの中:質問の文などを、出しているターミナルに入れて、そこに移る
    private func answer() {
        let state = AnswerState.shared
        guard let (text, count) = picked() else { return }
        guard let to = state.partner else { return refuse(AnswerText.nobody, "no-agent", count) }
        let at = state.picked
        Task {
            let v = await state.openTerminal()
            // 待つあいだに閉じたか、ほかの質問に移った
            guard state.isOpen, state.picked == at, let now = state.partner, now.id == to.id else { return }
            // 待つあいだに、承認の画面になっていることがあるので、今の様子で見る
            if put(text, now, v, count) { state.toTerminal() } else { state.toQuestion(keepTalking: true) }
        }
    }

    /// 選んだ文を引用の形にしたものと、記録に残す数。入れられなければ、断って nil
    private func picked() -> (String, [String: Any])? {
        guard let from = source() else {
            refuse("選んだ文が無い(ターミナルの中のプログラムがマウスを受けているときは、⇧ を押しながら引くと選べる)", "empty", nil)
            return nil
        }
        var count = ["from": from.kind, "chars": from.text.count] as [String: Any]
        guard from.text.count <= Self.limit else {
            refuse("選んだ文が長すぎる(\(from.text.count) 文字。\(Self.limit) 文字まで)", "long", count)
            return nil
        }
        let text = Self.format(from.text)
        guard !text.isEmpty else {
            refuse("選んだ文が無い", "empty", count)
            return nil
        }
        count["lines"] = text.split(separator: "\n").count
        return (text, count)
    }

    /// そのセッションの入力欄に入れる。入れられなければ、断って false
    private func put(_ text: String, _ session: SessionView, _ view: TerminalNSView?, _ count: [String: Any]) -> Bool {
        let model = SessionsModel.shared, name = model.fullName(of: session.id)
        // 選択肢の画面に入れると、文が消えるか、答えとして受け取られかねない
        guard session.activity?.state != "blocked" else {
            refuse("\(name) は人の答えを待っているので、引用を入れられない", "blocked", count)
            return false
        }
        guard let v = view, let surface = v.surface else {
            refuse("\(name) のペインにつながっていない", "detached", count)
            return false
        }
        // 人の貼り付けと同じ道。プログラムが bracketed paste を使っていなければ(改行で送信されうるので)、Ghostty が確かめを求めるので、断る
        v.quoting = true
        text.withCString { ghostty_surface_paste_text(surface, $0, UInt(text.utf8.count)) }
        guard v.quoting else {
            refuse("\(name) の入力欄は、複数行の貼り付けを受けられる形になっていない", "unsafe", count)
            return false
        }
        v.quoting = false
        model.error = nil
        ViewerLog.write("quoted", to: "quote.jsonl", count.merging(["to": session.agent.rawValue]) { a, _ in a })
        return true
    }

    /// 断る。わけを画面に出し、記録にも残す(文は書かない)
    private func refuse(_ message: String, _ why: String, _ fields: [String: Any]?) {
        SessionsModel.shared.error = message
        ViewerLog.write("refused", to: "quote.jsonl", (fields ?? [:]).merging(["why": why]) { a, _ in a })
    }

    /// 選んだ文と、どこで選んだか。キーを受けているところのものを読む
    private func source() -> (text: String, kind: String)? {
        guard let r = (NSApp.keyWindow ?? NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) })?.firstResponder else { return nil }
        if let t = r as? TerminalNSView { return t.selectedText.map { ($0, "terminal") } }
        let kind = AnswerState.shared.isOpen ? "answer" : SidebarState.shared.hasKeys ? "sidebar" : "viewer"
        if let t = r as? NSText {
            // ⌘ や ⌥ を押しながら引くと、離れたところも選べる
            let ranges = (t as? NSTextView)?.selectedRanges.map(\.rangeValue) ?? [t.selectedRange]
            let text = ranges.map { (t.string as NSString).substring(with: $0) }.joined(separator: "\n")
            return text.isEmpty ? nil : (text, kind)
        }
        // ほか(Quick Look の中など)は、macOS の「サービス」に渡すのと同じ口で読む(クリップボードを変えないように)。この口は、型として
        // 名乗っていないものも多いので、答えるかどうかで見る
        guard let from = r.validRequestor(forSendType: .string, returnType: nil) as? NSObject,
              from.responds(to: #selector(NSServicesMenuRequestor.writeSelection(to:types:))) else { return nil }
        let pb = NSPasteboard.withUniqueName()
        defer { pb.releaseGlobally() }
        guard unsafeBitCast(from, to: NSServicesMenuRequestor.self).writeSelection?(to: pb, types: [.string]) == true,
              let text = pb.string(forType: .string) else { return nil }
        return (text, kind)
    }

    /// 入れる先:手前がエージェントならそのペイン、そうでなければ、見えているもののうち最後に手前だったエージェント
    private func target() -> (UUID, SessionView)? {
        let ws = Workspace.shared, agents = ws.panes.compactMap { p in Self.agent(in: p).map { (p.id, $0) } }
        return ([ws.focused] + recent).lazy.compactMap { id in agents.first { $0.0 == id } }.first ?? agents.first
    }

    /// ペインで動いているエージェント(シェルのペインで立てたものも)
    private static func agent(in p: Pane) -> SessionView? {
        SessionsModel.shared.sessions.first { s in
            guard s.state == "running", !s.isStopped else { return false }
            return switch p.content {
            case .session(let id): s.id == id
            case .shell(let key): s.isPane && s.pty == Launch.shellPty(key)
            case .viewer: false
            }
        }
    }

    /// 引用の形。前後の改行は、書きかけや、そのあとに打つ文と、行が混ざらないようにするため
    nonisolated static func format(_ raw: String) -> String {
        // 見た目をごまかせるもの(制御文字、表示の向きを変える字)は取り除く
        let turns: ClosedRange<UInt32> = 0x202A...0x202E, isolates: ClosedRange<UInt32> = 0x2066...0x2069
        var clean = String.UnicodeScalarView()
        for u in raw.replacingOccurrences(of: "\r\n", with: "\n").unicodeScalars {
            switch u {
            case "\n", "\r", "\u{2028}", "\u{2029}", "\u{85}": clean.append("\n")
            case "\t": clean.append(u)
            default:
                if u.properties.generalCategory != .control, !turns.contains(u.value), !isolates.contains(u.value) { clean.append(u) }
            }
        }
        var lines = String(clean).components(separatedBy: "\n").map { l in
            String(l.reversed().drop { $0 == " " || $0 == "\t" }.reversed())
        }
        while lines.first?.isEmpty == true { lines.removeFirst() }
        while lines.last?.isEmpty == true { lines.removeLast() }
        guard !lines.isEmpty else { return "" }
        // TUI の本文の字下げなど、どの行にもある頭の空白は落とす
        let indent = lines.filter { !$0.isEmpty }.map { $0.prefix { $0 == " " }.count }.min() ?? 0
        return "\n" + lines.map { $0.isEmpty ? ">" : "> " + $0.dropFirst(indent) }.joined(separator: "\n") + "\n"
    }
}

#if DEBUG
extension SelfTest {
    /// 引用の試し(GARENNE_SELFTEST=quote)。ターミナル・ビューワー・サイドバー・マウスを受けるプログラムの中で選んで ⌘⇧C を押し、入れた
    /// 先のペインと、断るときを見る。入った文そのものは、偽のエージェントが書き残したもので確かめる(docs/verify/app.md)
    static func quote() async {
        let ws = Workspace.shared, model = SessionsModel.shared
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"],
              let files = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_FILES"] else { return }
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func main() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func shot(_ name: String) {
            SelfTest.shoot(main(), "\(shots)/\(name).png")
        }
        func press() {
            // 字まで本物のキーと同じになるように、キーの番号から作る
            guard let c = CGEvent(keyboardEventSource: nil, virtualKey: 8, keyDown: true) else { return }
            c.flags = [.maskCommand, .maskShift]
            guard let e = NSEvent(cgEvent: c) else { return }
            if NSApp.mainMenu?.performKeyEquivalent(with: e) != true { log("SELFTEST BAD menu") }
        }
        /// 引いて選ぶ。`into` があれば、その view に直に渡す(ほかのアプリが手前だと、窓への最初のクリックは窓を起こすのに使われるので)
        func drag(_ from: NSPoint, _ to: NSPoint, into v: NSView? = nil) async {
            guard let w = main() else { return }
            func send(_ t: NSEvent.EventType, _ p: NSPoint) {
                NSEvent.mouseEvent(with: t, location: p, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: w.windowNumber,
                                   context: nil, eventNumber: 0, clickCount: 1, pressure: 1).map { e in
                    guard let v else { return NSApp.postEvent(e, atStart: false) }
                    switch t {
                    case .leftMouseDown: v.mouseDown(with: e)
                    case .leftMouseUp: v.mouseUp(with: e)
                    default: v.mouseDragged(with: e)
                    }
                }
            }
            send(.leftMouseDown, from)
            for i in 1...8 { send(.leftMouseDragged, NSPoint(x: from.x + (to.x - from.x) * CGFloat(i) / 8, y: from.y + (to.y - from.y) * CGFloat(i) / 8)) }
            send(.leftMouseUp, to)
            await rest(1.3)
        }
        func terminal(_ id: UUID) -> TerminalNSView? { TerminalStore.shared.existing(id) as? TerminalNSView }
        func check(_ name: String, _ ok: Bool) {
            log("SELFTEST \(ok ? "ok" : "BAD") \(name) focused=\(ws.focusedPane?.content.title ?? "-") responder=\(main()?.firstResponder.map { "\(Swift.type(of: $0))" } ?? "-") error=\(model.error ?? "-")")
        }
        func say(_ text: String, _ id: UUID) {
            guard let s = terminal(id)?.surface else { return }
            text.withCString { ghostty_surface_text(s, $0, UInt(strlen($0))) }
        }
        // 人のクリップボードを写しておき、終わりに戻す
        let board = NSPasteboard.general
        let kept = (board.pasteboardItems ?? []).map { i in
            let n = NSPasteboardItem()
            for t in i.types { if let d = i.data(forType: t) { n.setData(d, forType: t) } }
            return n
        }
        log("SELFTEST start")
        for (name, got, want) in [
            ("indent", Quote.format("  一\n\n    二  \n\n"), "\n> 一\n>\n>   二\n"),
            ("control", Quote.format("a\u{1b}[201~b\r\nc\rd\u{202E}e"), "\n> a[201~b\n> c\n> de\n"),
            ("blank", Quote.format(" \n\n"), ""),
        ] { log("SELFTEST \(got == want ? "ok" : "BAD") format-\(name)") }
        await rest(3)
        SelfTest.front()
        SidebarState.shared.close()
        main()?.setFrame(NSRect(x: 80, y: 100, width: 1400, height: 800), display: true)
        await rest(1)
        press()
        await rest(0.3)
        check("nothing-selected", model.error?.hasPrefix("選んだ文が無い") == true)
        guard let agent = model.sessions.first(where: { $0.role == .implement && $0.state == "running" }) else { return log("SELFTEST BAD no-agent\nSELFTEST done") }
        let shell = ws.focused
        say("clear; echo 'シェルの1行目'; echo '  2行目'\n", shell)
        await rest(1)
        _ = terminal(shell).flatMap(\.surface).map { ghostty_surface_binding_action($0, "select_all", 10) }
        press()
        await rest(0.3)
        check("no-agent-pane", model.error?.hasPrefix("引用を入れるエージェント") == true && ws.focused == shell)
        ws.split(.horizontal)
        await rest(0.5)
        let gone = ws.focused
        ws.open(.session(agent.id))
        await rest(2)
        ws.close(pane: gone)
        await rest(1)
        guard let pane = ws.panes.first(where: { $0.content == .session(agent.id) })?.id else { return log("SELFTEST BAD no-pane\nSELFTEST done") }
        say("書きかけ", pane)
        ws.focus(space: ws.current, pane: shell)
        await rest(0.5)
        _ = terminal(shell).flatMap(\.surface).map { ghostty_surface_binding_action($0, "select_all", 10) }
        press()
        await rest(1)
        check("terminal", model.error == nil && ws.focused == pane && main()?.firstResponder === terminal(pane))
        shot("1-terminal")
        // ビューワー
        let path = files + "/quote.txt"
        try? "ビューワーの1行目\nビューワーの2行目\n3行目は選ばない\n".write(toFile: path, atomically: true, encoding: .utf8)
        ws.openLink(path, in: files)
        await rest(1.5)
        func text(in v: NSView) -> NSTextView? { (v as? NSTextView) ?? v.subviews.lazy.compactMap { text(in: $0) }.first }
        if let p = ws.focusedPane, let v = TerminalStore.shared.viewer(in: p), let t = text(in: v) {
            main()?.makeFirstResponder(t)
            t.selectedRanges = [NSRange(location: 0, length: 9), NSRange(location: 10, length: 9)].map { NSValue(range: $0) }
        } else { log("SELFTEST BAD viewer-text") }
        shot("2-viewer")
        press()
        await rest(1)
        check("viewer", model.error == nil && ws.focused == pane)
        if let v = ws.panes.first(where: { if case .viewer = $0.content { true } else { false } }) { ws.close(pane: v.id) }
        // 知らせの一覧:文の上を引いて選ぶ
        SidebarState.shared.open(.inbox)
        await rest(1.5)
        if let w = main(), let c = w.contentView {
            let x = c.bounds.width - SidebarState.shared.panel + 30
            for y in stride(from: c.bounds.height - 150, to: c.bounds.height - 420, by: -14) {
                await drag(NSPoint(x: x, y: y), NSPoint(x: x + 260, y: y - 3))
                if let t = w.firstResponder as? NSText, t.selectedRange.length > 0 { break }
            }
        }
        shot("3-sidebar")
        press()
        await rest(1)
        check("sidebar", model.error == nil && ws.focused == pane)
        SidebarState.shared.close()
        await rest(0.5)
        // マウスを受けるプログラム:放したあとにクリップボードへ写される
        if let v = terminal(pane) {
            let r = v.convert(v.bounds, to: nil)
            await drag(NSPoint(x: r.minX + 30, y: r.maxY - 30), NSPoint(x: r.minX + 200, y: r.maxY - 30), into: v)
            shot("5-captured")
            press()
            await rest(1)
            check("captured", model.error == nil && ws.focused == pane && v.selectedText != nil)
            // 打ち始めたら、選んだ文とはみなさない
            NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: main()?.windowNumber ?? 0, context: nil,
                             characters: "z", charactersIgnoringModifiers: "z", isARepeat: false, keyCode: 6).map { v.keyDown(with: $0) }
            press()
            await rest(0.3)
            check("typed", model.error?.hasPrefix("選んだ文が無い") == true)
        }
        // 答えを待っているエージェントには入れない
        ws.focus(space: ws.current, pane: shell)
        await rest(0.3)
        if let i = model.sessions.firstIndex(where: { $0.id == agent.id }) {
            let before = model.sessions[i].activity
            _ = terminal(shell).flatMap(\.surface).map { ghostty_surface_binding_action($0, "select_all", 10) }
            model.sessions[i].activity = AgentStatus(state: "blocked")
            press()
            check("blocked", model.error?.contains("答えを待っている") == true && ws.focused == shell)
            model.sessions[i].activity = before
        } else { log("SELFTEST BAD no-activity") }
        await rest(0.3)
        shot("4-blocked")
        // bracketed paste を使っていない入力欄には入れない(偽のエージェントは、この文を受けると使うのをやめる)
        say("NOBRACKET", pane)
        await rest(0.5)
        press()
        await rest(0.5)
        check("unsafe", model.error?.contains("複数行の貼り付け") == true && ws.focused == shell)
        board.clearContents()
        if !kept.isEmpty { board.writeObjects(kept) }
        log("SELFTEST done")
    }
}
#endif

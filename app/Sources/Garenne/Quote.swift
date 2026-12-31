import AppKit
import Combine
import GhosttyKit

/// 選んだ文を引用の形で、選んだ画像をファイルの場所で、エージェントの入力欄に入れる(⌘⇧C)。送信はしない。書きかけにも触らない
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

    /// 入れるもの
    private struct Material {
        var text: String?
        /// `text` を1行ずつ分けて貼るときの、1つずつ(まとめて貼ると、入力欄で「[Pasted text]」に畳まれて読めないので)
        var parts: [String]?
        var images: [String] = []
        /// 記録に残す数
        var count: [String: Any]
        /// 右クリックなどで、画像を名指しした
        var given = false
        /// 画像より前に選んであった文を、外した
        var older = false
    }

    /// いま選んである文。重ねた画面を開くとキーの受け手が移るので、手前のペインのものも見る
    var standing: Set<String> {
        let at = [window?.firstResponder, TerminalStore.shared.existing(Workspace.shared.focused).map { ($0 as? ViewerView)?.focusTarget ?? $0 }]
        return Set(at.compactMap { source($0)?.text })
    }

    /// キーを受けているビューワーが出している画像
    var viewedImage: String? { ViewerView.holding(window?.firstResponder)?.shownImage }

    /// 入れている途中(もう一度押されても、二重に入れない)
    private var busy = false

    /// `images` があれば、選んでいるものの代わりに、その画像を入れる
    func run(images: [String]? = nil) {
        guard !busy else { return }
        // 答えるモードでは、右のターミナルに入れる
        let state = AnswerState.shared
        if state.isOpen, !SwitcherState.searching {
            guard let m = material(images) else { return }
            guard let to = state.partner else { return refuse(AnswerText.nobody, "no-agent", m.count) }
            guard accepts(to, m) else { return }
            busy = true
            let at = state.picked
            Task {
                defer { busy = false }
                guard let files = await ready(m), state.isOpen, state.picked == at, state.partner?.id == to.id else { return }
                let v = await state.openTerminal()
                // 待つあいだに閉じたか、ほかの質問に移った
                guard state.isOpen, let now = state.partner, state.picked == at, now.id == to.id else { return }
                // 待つあいだに、承認の画面になっていることがあるので、今の様子で見る
                // 貼っているあいだに、ほかの質問に移っていれば、キーは動かさない
                let done = await put(m, files, now, v)
                guard state.isOpen, state.picked == at, state.partner?.id == to.id else { return }
                // 貼っているあいだに人がターミナルを閉じたら、開き直さない
                if done { if state.talking { state.toTerminal() } } else if !state.typing, state.narrow || !state.writing { state.toQuestion(keepTalking: true) }
            }
            return
        }
        // 窓に重ねた画面が出ているあいだは、見えているのが選んだ文でも入れる先でもない(看板の画像と文だけは、選んだものが見えている)
        let r = window?.firstResponder
        let onKanban = KanbanState.shared.isOpen && !SwitcherState.searching && !OverviewState.shared.isOpen
            && (!(images ?? PicturePick.shared.shown).isEmpty || !(r is TerminalNSView) && !PaneContent.holds(r) && (source(r) != nil || held?.kind == "kanban"))
        guard !SwitcherState.takesKeys || onKanban else { return }
        guard let m = material(images) else { return }
        let ws = Workspace.shared
        // 画像は、選んだあとにキーがほかへ移っていることがある
        guard let (pane, session) = target(pictures: !m.images.isEmpty && !onKanban) else { return refuse("引用を入れるエージェントのペインが、このワークスペースに無い", "no-agent", m.count) }
        guard accepts(session, m) else { return }
        // 入れているあいだに、人がほかへ移ったかを見る
        func place() -> [String] { [ws.current.uuidString, ws.focused.uuidString, "\(state.isOpen)", "\(KanbanState.shared.isOpen)", "\(SwitcherState.takesKeys)"] }
        let was = place()
        busy = true
        Task {
            defer { busy = false }
            // 待つあいだに、人が検索の欄を開くか打つかしたら、続きを奪わない
            @MainActor func searching() -> [String?] { (TerminalStore.shared.existing(pane) as? TerminalNSView).map { [$0.searchHasKeys ? "" : nil, $0.search?.state.text] } ?? [] }
            let before = searching()
            guard let files = await ready(m) else { return }
            // 待つあいだに、終わったか、承認の画面になっていることがあるので、今の様子で見る
            guard let now = SessionsModel.shared.sessions.first(where: { $0.id == session.id }), !now.isEnded else {
                return refuse("\(SessionsModel.shared.fullName(of: session.id)) は終わったので、引用を入れられない", "ended", m.count)
            }
            guard await put(m, files, now, TerminalStore.shared.existing(pane) as? TerminalNSView), ws.panes.contains(where: { $0.id == pane }), place() == was else { return }
            // 看板は、入れた先を隠すので閉じる
            Overlays.yield()
            guard searching() == before else { return }
            // 続きは、検索の欄でなく、引用を入れた入力欄に打つ
            (TerminalStore.shared.existing(pane) as? TerminalNSView)?.searchHasKeys = false
            ws.focus(space: ws.current, pane: pane)
        }
    }

    /// かな漢字の変換の途中か(手を止めていても、受け手を移すと、書きかけの字がどうなるか分からない)
    private var converting: Bool { (window?.firstResponder as? NSTextInputClient)?.hasMarkedText() ?? false }

    /// 渡された資料を入れる前に、窓口のペインを手前に出す。入れられない窓口なら、断って nil
    /// `at` は、リンクが届いたときのもの。待つあいだに人が打つか、窓口でないところへ移っていたら、受け手を移さない(打った文と Enter が、窓口に入るので)
    func openDesk(at: HandedInbox.Link, count: [String: Any]) -> SessionView? {
        let model = SessionsModel.shared
        func no(_ message: String, _ why: String) -> SessionView? {
            refuse(message, why, count)
            return nil
        }
        guard let desk = model.desk, !desk.isEnded else { return no(HandedText.noDesk, "no-desk") }
        guard accepts(desk, Material(count: count)) else { return nil }
        guard !busy else { return no(HandedText.busy, "busy") }
        let there = { Workspace.shared.focusedPane.flatMap(Self.agent(in:))?.id == desk.id }
        guard !at.typing, !converting, HandedInbox.strokes == at.strokes else { return no(HandedText.moved, "typed") }
        // 答えるモードを閉じると、まだ取り消せる答えが送られる。リンクに、ものを送らせない
        guard AnswerState.shared.pending == nil else { return no(HandedText.answering, "answering") }
        // 名前を変える窓などは、押したときに手前のワークスペースに効くので、後ろで替えない
        guard !NSApp.windows.contains(where: { AppDelegate.isMain($0) && $0.attachedSheet != nil }) else { return no(HandedText.asking, "asking") }
        guard at.pane == nil || at.pane == Workspace.shared.focused || there() else { return no(HandedText.moved, "moved") }
        // 離しておいたシェルのペインは、持ち手に確かめてから戻り、そのときに受け手が替わる。そのあいだに打たれた文が窓口に入らないように、先に出してもらう
        guard !desk.isPane || Workspace.shared.spaces.flatMap(\.root.panes).contains(where: { Self.agent(in: $0)?.id == desk.id }) else { return no(HandedText.away, "away") }
        SwitcherState.command { model.showDesk() }
        // 開けなければ、わけは showDesk が書いている
        guard there() else { return no(model.error ?? "\(model.fullName(of: desk.id)) のペインにつながっていない", "detached") }
        return desk
    }

    /// 出してある窓口の入力欄に、渡された文を引用として入れる(送らない)。待つあいだに人が打つか、ほかへ移ったら入れない。入れられなければ、断って false
    func hand(_ lines: [String], to desk: SessionView, at: HandedInbox.Link, count: [String: Any]) async -> Bool {
        let model = SessionsModel.shared, ws = Workspace.shared
        func no(_ message: String, _ why: String) -> Bool {
            refuse(message, why, count)
            return false
        }
        guard !busy else { return no(HandedText.busy, "busy") }
        busy = true
        defer { busy = false }
        let parts = lines.map { "> \($0)" }
        func ready() -> TerminalNSView? {
            guard let p = ws.focusedPane, Self.agent(in: p)?.id == desk.id, let v = TerminalStore.shared.existing(p.id) as? TerminalNSView, v.hasOutput else { return nil }
            return v
        }
        // つないだばかりで、まだ何も出ていないあいだだけ待つ(人が打つか移ったら、すぐ断る)
        for _ in 0..<100 where ready() == nil {
            guard HandedInbox.strokes == at.strokes, ws.focusedPane.flatMap(Self.agent(in:))?.id == desk.id else { break }
            try? await Task.sleep(for: .milliseconds(100))
        }
        // つないだばかりなら、貼り付けの受け方が伝わるまで待つ
        if let v = ready() {
            let young = 1.5 + v.made.timeIntervalSinceNow
            if young > 0 { try? await Task.sleep(for: .seconds(young)) }
        }
        // 待つあいだに変わっていることがあるので、今の様子で見る
        guard let now = model.desk, now.id == desk.id, !now.isEnded else { return no(HandedText.noDesk, "ended") }
        guard !converting, HandedInbox.strokes == at.strokes else { return no(HandedText.moved, "typed") }
        guard let v = ready(), !SwitcherState.takesKeys else {
            let there = ws.focusedPane.flatMap(Self.agent(in:))?.id == desk.id && !SwitcherState.takesKeys
            return there ? no("\(model.fullName(of: desk.id)) のペインにつながっていない", "detached") : no(HandedText.moved, "moved")
        }
        return await put(Material(text: parts.joined(separator: "\n"), parts: parts, count: count, given: true), [], now, v)
    }

    /// 選んだもの。入れられなければ、断って nil
    private func material(_ given: [String]?) -> Material? {
        if let given { return Material(images: given, count: ["from": "menu", "images": given.count], given: true) }
        let pick = PicturePick.shared
        var from = source(), images = pick.shown
        // キーがビューワーにあれば(並んだ画像を押すと、キーはそちらに移る)、見ている画像のほうを入れる
        if from == nil, let p = viewedImage, !SwitcherState.takesKeys { images = [p] }
        // 画像より前に選んであった文は、画像を選んだときに、選び終えたものとみなす
        var older = false
        if !images.isEmpty, let t = from?.text, pick.before.contains(t) { (from, older) = (nil, true) }
        guard let from else {
            if !images.isEmpty { return Material(images: images, count: ["from": "image", "images": images.count], older: older) }
            guard pick.items.isEmpty else {
                refuse(PickText.hidden(pick.items.count), "hidden", nil)
                return nil
            }
            refuse("選んだ文が無い(ターミナルの中のプログラムがマウスを受けているときは、⇧ を押しながら引くと選べる)", "empty", nil)
            return nil
        }
        var count = ["from": from.kind, "chars": from.text.count, "images": images.count] as [String: Any]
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
        return Material(text: text, images: images, count: count)
    }

    /// 画像を、エージェントが読める形にする。1枚でも読めなければ、断って nil
    private func ready(_ m: Material) async -> [String]? {
        guard !m.images.isEmpty else { return [] }
        let images = m.images
        let files = await Task.detached(priority: .userInitiated) { images.map(PictureFile.ready) }.value
        if let bad = files.firstIndex(of: nil) {
            refuse(PickText.unreadable((images[bad] as NSString).lastPathComponent), "unreadable", m.count)
            return nil
        }
        return files.compactMap { $0 }
    }

    /// 承認などの選択肢の画面を出していれば、断って false(入れると、文が消えるか、答えとして受け取られかねない)
    private func accepts(_ session: SessionView, _ m: Material) -> Bool {
        guard session.activity?.state == "blocked" else {
            // 切ってあると、改行を送信とみなすところでも、確かめずに貼ってしまう
            if GhosttyRuntime.shared.protectsPaste { return true }
            refuse("Ghostty の設定で貼り付けの守り(clipboard-paste-protection)が切ってあり、改行で送られることがあるので、引用を入れない", "unprotected", m.count)
            return false
        }
        refuse("\(SessionsModel.shared.fullName(of: session.id)) は人の答えを待っているので、引用を入れられない", "blocked", m.count)
        return false
    }

    /// そのセッションの入力欄に入れる。入れられなければ、断って false
    private func put(_ m: Material, _ files: [String], _ session: SessionView, _ view: TerminalNSView?) async -> Bool {
        let model = SessionsModel.shared, name = model.fullName(of: session.id)
        guard accepts(session, m) else { return false }
        guard let v = view, v.surface != nil else {
            refuse("\(name) のペインにつながっていない", "detached", m.count)
            return false
        }
        func paste(_ s: String) -> Bool {
            guard let surface = v.surface else { return false }
            // 人の貼り付けと同じ道。プログラムが bracketed paste を使っていなければ(改行で送信されうるので)、Ghostty が確かめを求めるので、断る
            v.quoting = true
            defer { v.quoting = false }
            v.touched = Date()
            s.withCString { ghostty_surface_paste_text(surface, $0, UInt(s.utf8.count)) }
            return v.quoting
        }
        let typed = v.typed
        if let text = m.text, !Self.pieces(m.parts ?? [text], at: v.isEmptyInput ? .empty : v.isAfterGap ? .gap : .draft, gap: files.isEmpty).allSatisfy(paste) {
            refuse("\(name) の入力欄は、複数行の貼り付けを受けられる形になっていない", "unsafe", m.count)
            return false
        }
        if m.text != nil, files.isEmpty { v.leftGap = v.touched }
        // 途中で止まっても、入れた文は、もう一度は入れない
        // (渡された文は、選んだものではないので、選んであるものには触らない)
        if m.text != nil, m.parts == nil { PicturePick.shared.mark() }
        // Codex は、1回の貼り付けを1つの場所として読むので、1枚ずつ、間を空けて貼る
        for (i, f) in files.enumerated() {
            if i > 0 || m.text != nil {
                try? await Task.sleep(for: .milliseconds(150))
                // 待つあいだに、承認の画面になったか、終わった
                // 送ったあとの、次の文に混ざらないように
                guard v.typed == typed else {
                    refuse("貼っているあいだにキーが打たれたので、途中で止めた(入れたのは\(m.text == nil ? "" : "文と、")画像 \(i) 枚。残りは選んだまま)", "typed", m.count)
                    return false
                }
                guard let now = model.sessions.first(where: { $0.id == session.id }), !now.isEnded, now.activity?.state != "blocked" else {
                    refuse("\(name) が答えを待ち始めたか、終わったので、途中で止めた(入れたのは\(m.text == nil ? "" : "文と、")画像 \(i) 枚。残りは選んだまま)", "partway", m.count)
                    return false
                }
            }
            // SVG は文字のまま残るので、前後の文とくっつかないようにする
            let path = TerminalNSView.shellEscape(f), svg = (f as NSString).pathExtension.lowercased() == "svg"
            // 終わりの改行は、bracketed paste を使っていない画面(less など)に打ち込まないように、Ghostty に確かめさせるため(どちらの
            // エージェントも、改行が付いていても画像として読む)
            guard paste((svg ? " \(path) " : path) + "\n") else {
                refuse("\(name) は、貼り付けを受けられる画面になっていない", "unsafe", m.count)
                return false
            }
            PicturePick.shared.used(m.images[i])
            PicturePick.shared.mark()
        }
        // 文と一緒に入れた画像のあとも、空行を1行はさんで、行の頭から打てるように(画像だけなら、打っている文の中に置けるように、改行しない)。
        // どちらのエージェントも、20MB の画像でも、届いた順に入れる(Claude Code 2.1.358・Codex 0.180.0 で見た)
        if m.text != nil, !files.isEmpty {
            try? await Task.sleep(for: .milliseconds(150))
            // 待つあいだに承認の画面になっていたら、貼らない(答えとして受け取られかねない)
            if v.typed == typed, let now = model.sessions.first(where: { $0.id == session.id }), !now.isEnded, now.activity?.state != "blocked" {
                // SVG の場所は文字のまま残り、付けた改行も残る(ほかの画像は、改行ごと1つの印になる)
                let svg = files.last.map { ($0 as NSString).pathExtension.lowercased() == "svg" } ?? false
                if paste("\n"), svg || paste("\n") { v.leftGap = v.touched }
            }
        }
        // 選んだあとで見えなくなった画像は、入れずに、そう伝える
        let pick = PicturePick.shared, hidden = m.given ? 0 : pick.items.count - pick.shown.count
        model.error = hidden > 0 ? PickText.hidden(hidden) : m.older ? PickText.older : nil
        if hidden > 0 { pick.clear() }
        ViewerLog.write("quoted", to: "quote.jsonl", m.count.merging(["to": session.agent.rawValue]) { a, _ in a })
        return true
    }

    /// 断る。わけを画面に出し、記録にも残す(文は書かない)
    func refuse(_ message: String, _ why: String, _ fields: [String: Any]?) {
        SessionsModel.shared.error = message
        ViewerLog.write("refused", to: "quote.jsonl", (fields ?? [:]).merging(["why": why]) { a, _ in a })
    }

    private var window: NSWindow? { NSApp.keyWindow ?? NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }

    /// 選んだ文と、どこで選んだか。キーを受けているところのものを読む
    /// コマンドパレットを開いたときに選んであった文。パレットの検索欄にキーが移ると、ほかの画面の選択は外れるので、先に読んでおく
    private var held: (text: String, kind: String)?
    /// `keeping`:重ねたものから別の重ねたものへ直に移った。選択はもう外れているので、前に読んだものを残す
    func hold(keeping: Bool) { held = source(window?.firstResponder) ?? (keeping ? held : nil) }
    func release() { held = nil }
    #if DEBUG
    /// 試しが見る、いま引用に使う文
    var picked: String? { source()?.text }
    #endif

    private func source() -> (text: String, kind: String)? { source(window?.firstResponder) ?? held }

    private func source(_ r: NSResponder?) -> (text: String, kind: String)? {
        guard let r else { return nil }
        // 検索の欄にいるときは、欄に打った言葉でなく、そのターミナルで選んだ文
        if let t = r as? TerminalNSView ?? SearchBarHost.holding(r)?.terminal { return t.selectedText.map { ($0, "terminal") } }
        let kind = AnswerState.shared.isOpen ? "answer" : KanbanState.shared.isOpen ? "kanban" : "viewer"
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
    /// `pictures` は、ペインの画像を入れるときか(ほかで選んだ文と一緒でも)
    private func target(pictures: Bool) -> (UUID, SessionView)? {
        let ws = Workspace.shared, agents = ws.panes.compactMap { p in Self.agent(in: p).map { (p.id, $0) } }
        // 質問のペインの文と画像なら、答えるモードと同じに、その質問の相手へ(答え終えたあとも、覚えている質問から引く)。相手のターミナルが
        // 見えていなければ、ほかのエージェントには入れない
        if let v = ws.focusedPane.flatMap({ TerminalStore.shared.existing($0.id) }) as? AskPaneView,
           pictures || AskPaneView.contains(v.window?.firstResponder) {
            let s = v.memory.last.flatMap(AnswerState.partner(of:))
            return agents.first { $0.1.id == s?.id }
        }
        return ([ws.focused] + recent).lazy.compactMap { id in agents.first { $0.0 == id } }.first ?? agents.first
    }

    /// ペインで動いているエージェント(シェルのペインで立てたものも)
    static func agent(in p: Pane) -> SessionView? {
        SessionsModel.shared.sessions.first { s in
            guard s.state == "running", !s.isStopped else { return false }
            return switch p.content {
            case .session(let id): s.id == id
            case .shell(let key): s.isPane && s.pty == Launch.shellPty(key)
            case .viewer, .ask: false
            }
        }
    }

    /// 貼り付けの並び。頭と終わりの改行は、本文と分けて貼る。一緒に貼ると、長いものが `[Pasted text]` や `[Pasted Content]` に畳まれたとき、
    /// 改行も中に入り、続けて打つ文が同じ行に続く(Claude Code 2.1.358・Codex 0.180.0 で見た)。改行も貼り付けなので、送信にはならない
    /// (`fresh` は、入力欄が空か。長い1行は、改行の無いものを先に貼ることになり、貼り付けを受けない画面でも Ghostty が確かめずに通すので、空でも先に改行する)
    /// 引用のあとには空行を1行はさむ(`gap`。画像を続けるときは、画像のあとに付ける)
    nonisolated static func pieces(_ blocks: [String], at place: Place, gap: Bool = true) -> [String] {
        // 畳まれない長さ(Claude Code は 800 字まで)の1行か
        func short(_ b: String) -> Bool { !b.contains("\n") && b.utf16.count <= 750 }
        func long(_ b: String) -> Bool { !b.contains("\n") && !short(b) }
        // 頭の改行は、書きかけと行が混ざらないようにするため。空の入力欄と、空行のあとの行の頭には要らない
        let head = switch place {
        case .empty, .gap: blocks.first.map(long) ?? false
        case .draft: true
        }
        return (head ? ["\n"] : []) + blocks.flatMap { short($0) ? [$0 + "\n"] : [$0, "\n"] } + (gap ? ["\n"] : [])
    }

    /// 入れる先:空の入力欄・空行のあとの行の頭(続けて引用したときなど)・書きかけの途中
    enum Place { case empty, gap, draft }

    /// 引用の形。前後の改行は付けない(貼るときに `pieces` が付ける)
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
        return lines.map { $0.isEmpty ? ">" : "> " + $0.dropFirst(indent) }.joined(separator: "\n")
    }
}

#if DEBUG
extension SelfTest {
    /// 本物の入力欄が空かを見分ける試し(GARENNE_SELFTEST=prompt)。置き場の files/prompt に、立てるコマンドを1行ずつ書いておく。送信はしない
    static func prompt() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"], let files = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_FILES"] else { return }
        let ws = Workspace.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        log("SELFTEST start")
        await rest(2)
        window()?.setFrame(NSRect(x: 60, y: 60, width: 1200, height: 760), display: true)
        let commands = ((try? String(contentsOfFile: files + "/prompt", encoding: .utf8)) ?? "").split(separator: "\n").map(String.init)
        if commands.isEmpty { log("SELFTEST BAD no-commands") }
        for (n, command) in commands.enumerated() {
            if n > 0 { ws.newSpace() }
            await rest(1.5)
            guard let v = TerminalStore.shared.existing(ws.focused) as? TerminalNSView, let surface = v.surface else { log("SELFTEST BAD no-terminal"); continue }
            func say(_ s: String) { s.withCString { ghostty_surface_text(surface, $0, UInt(s.utf8.count)) } }
            func paste(_ s: String) { s.withCString { ghostty_surface_paste_text(surface, $0, UInt(s.utf8.count)) } }
            func check(_ name: String, _ ok: Bool) { log("SELFTEST \(ok ? "ok" : "BAD") \(n + 1)-\(name)") }
            func key(_ chars: String, _ code: UInt16) {
                NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: window()?.windowNumber ?? 0, context: nil,
                                 characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code).map { v.keyDown(with: $0) }
            }
            say(command + "\n")
            await rest(12)
            SelfTest.shoot(window(), "\(shots)/\(n + 1)-0-empty.png")
            check("empty", v.atPrompt)
            // 立ち上がっていなければ、シェルのコマンドとして動きうるので、何も貼らない
            guard v.atPrompt, GhosttyRuntime.shared.protectsPaste else { continue }
            for p in Quote.pieces(["> 1行だけ"], at: .empty) { paste(p) }
            await rest(1)
            check("gap", v.afterGap)
            for p in Quote.pieces(["> 続けて"], at: v.afterGap ? .gap : .draft) { paste(p) }
            await rest(1)
            check("gap-again", v.afterGap)
            SelfTest.shoot(window(), "\(shots)/\(n + 1)-1-line.png")
            check("after", !v.atPrompt)
            for _ in 0..<24 { key("\u{7f}", 51) }
            await rest(0.8)
            check("emptied", v.atPrompt)
            key("k", 40)
            await rest(0.8)
            check("draft", !v.atPrompt && !v.afterGap)
            for p in Quote.pieces([(1...12).map { "> 行 \($0)" }.joined(separator: "\n")], at: .draft) { paste(p) }
            await rest(1)
            check("folded-gap", v.afterGap)
            SelfTest.shoot(window(), "\(shots)/\(n + 1)-2-long.png")
        }
        log("SELFTEST done")
    }

    /// 引用の試し(GARENNE_SELFTEST=quote)。ターミナル・ビューワー・マウスを受けるプログラムの中で選んで ⌘⇧C を押し、入れた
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
            ("indent", Quote.format("  一\n\n    二  \n\n"), "> 一\n>\n>   二"),
            ("control", Quote.format("a\u{1b}[201~b\r\nc\rd\u{202E}e"), "> a[201~b\n> c\n> de"),
            ("blank", Quote.format(" \n\n"), ""),
        ] { log("SELFTEST \(got == want ? "ok" : "BAD") format-\(name)") }
        let long = String(repeating: "あ", count: 751)
        for (name, got, want) in [
            ("one", Quote.pieces(["> 一"], at: .draft), ["\n", "> 一\n", "\n"]), ("one-empty", Quote.pieces(["> 一"], at: .empty), ["> 一\n", "\n"]),
            ("two", Quote.pieces(["> 一\n> 二"], at: .draft), ["\n", "> 一\n> 二", "\n", "\n"]), ("two-empty", Quote.pieces(["> 一\n> 二"], at: .empty), ["> 一\n> 二", "\n", "\n"]),
            ("two-gap", Quote.pieces(["> 一\n> 二"], at: .gap), ["> 一\n> 二", "\n", "\n"]), ("pictures", Quote.pieces(["> 一"], at: .empty, gap: false), ["> 一\n"]),
            ("long", Quote.pieces([long], at: .empty), ["\n", long, "\n", "\n"]), ("long-gap", Quote.pieces([long], at: .gap), ["\n", long, "\n", "\n"]),
            ("lines", Quote.pieces(["> 一", "> 二"], at: .empty), ["> 一\n", "> 二\n", "\n"]),
        ] { log("SELFTEST \(got == want ? "ok" : "BAD") pieces-\(name)") }
        /// 入力欄に届いたもの(ESC を ^ に、改行を / にして見る)
        func got() -> String {
            let home = (files as NSString).deletingLastPathComponent, all = (try? FileManager.default.contentsOfDirectory(atPath: home)) ?? []
            return all.filter { $0.hasPrefix("got-") }.compactMap { FileManager.default.contents(atPath: home + "/" + $0) }.map { String(decoding: $0, as: UTF8.self) }.joined()
                .replacingOccurrences(of: "\u{1b}[200~", with: "《").replacingOccurrences(of: "\u{1b}[201~", with: "》").replacingOccurrences(of: "\r", with: "\n").replacingOccurrences(of: "\n", with: "/")
        }
        await rest(3)
        SelfTest.front()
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
        // 空の入力欄:頭に改行を入れない。終わりの改行は、別の貼り付け
        ws.focus(space: ws.current, pane: shell)
        await rest(0.5)
        check("at-prompt", terminal(pane)?.atPrompt == true && terminal(shell)?.atPrompt == false)
        _ = terminal(shell).flatMap(\.surface).map { ghostty_surface_binding_action($0, "select_all", 10) }
        // 打ったばかりなら、画面がまだ追い付いていないかもしれないので、空とみなさない
        check("just-touched", terminal(pane).map { v in v.touched = Date(); return v.atPrompt && !v.isEmptyInput } == true)
        await rest(1.2)
        press()
        await rest(1)
        let empty = got()
        check("empty \(empty.prefix(8))…\(empty.suffix(8))", empty.hasPrefix("《> ") && empty.hasSuffix("》《/》《/》"))
        shot("0-empty")
        // 続けて引用する:頭に改行を足さない(あいだの空行は、1行だけ)
        ws.focus(space: ws.current, pane: shell)
        await rest(1.2)
        check("after-gap", terminal(pane)?.isAfterGap == true)
        _ = terminal(shell).flatMap(\.surface).map { ghostty_surface_binding_action($0, "select_all", 10) }
        press()
        await rest(1)
        let twice = String(got().dropFirst(empty.count))
        // 間を空けずに引用しても、同じ
        ws.focus(space: ws.current, pane: shell)
        await rest(0.5)
        _ = terminal(shell).flatMap(\.surface).map { ghostty_surface_binding_action($0, "select_all", 10) }
        press()
        await rest(0.2)
        ws.focus(space: ws.current, pane: shell)
        await rest(0.3)
        _ = terminal(shell).flatMap(\.surface).map { ghostty_surface_binding_action($0, "select_all", 10) }
        press()
        await rest(1)
        let quick = String(got().dropFirst(empty.count + twice.count))
        check("quick", quick.hasPrefix("《> ") && quick.components(separatedBy: "《/》《/》《> ").count == 2 && !quick.contains("《/》《/》《/》"))
        check("twice \(twice.prefix(8))…\(twice.suffix(8))", twice.hasPrefix("《> ") && twice.hasSuffix("》《/》《/》"))
        shot("0-twice")
        // 書きかけがある入力欄:先に改行する
        say("書きかけ", pane)
        // 検索の欄を出したままのペインに引用しても、続きは入力欄に打てる(下の terminal)
        _ = terminal(pane)?.search(.find)
        check("search-open", terminal(pane)?.searchHasKeys == true)
        ws.focus(space: ws.current, pane: shell)
        await rest(0.5)
        check("not-at-prompt", terminal(pane)?.atPrompt == false && terminal(pane)?.afterGap == false)
        _ = terminal(shell).flatMap(\.surface).map { ghostty_surface_binding_action($0, "select_all", 10) }
        press()
        await rest(1)
        let after = String(got().dropFirst(empty.count + twice.count + quick.count))
        check("draft \(after.prefix(12))…\(after.suffix(8))", after.hasPrefix("《書きかけ》《/》《> ") && after.hasSuffix("》《/》《/》"))
        check("terminal", model.error == nil && ws.focused == pane && main()?.firstResponder === terminal(pane))
        terminal(pane)?.search?.onClose()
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
        // 画像を続けて入れているあいだに検索を打ち始めたら、続きは検索の欄に入る(入力欄に移ると、return で送ってしまう)
        ws.focus(space: ws.current, pane: pane)
        await rest(0.5)
        if let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] {
            let pictures = ["0-empty", "0-twice", "1-terminal"].map { "\(shots)/\($0).png" }, was = got().count
            Quote.shared.run(images: pictures)
            for _ in 0..<200 where got().count == was { await rest(0.01) }
            let early = !got().contains("1-terminal.png")
            _ = terminal(pane)?.search(.find)
            (main()?.firstResponder as? NSTextView)?.insertText("探す", replacementRange: NSRange(location: NSNotFound, length: 0))
            for _ in 0..<40 where !got().contains("1-terminal.png") { await rest(0.1) }
            await rest(0.5)
            check("search-while-quoting early=\(early) all=\(got().contains("1-terminal.png"))", early && got().contains("1-terminal.png")
                && SearchBarHost.holding(main()?.firstResponder) != nil && terminal(pane)?.search?.state.text == "探す")
            terminal(pane)?.search?.onClose()
        }
        ws.focus(space: ws.current, pane: shell)
        await rest(0.5)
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

import AppKit
import SwiftUI

// チケットと routine の一覧(設計の文書(非公開)の「5. 画面」)。ツールバーの印か ⌘⇧T で、窓口に届いた知らせと同じく窓の右に重ねて出す。
// ここからの操作は、画面用の口を通り、人がしたこととして本体に残る。

extension TicketView: Identifiable {}
extension RoutineCard: Identifiable { var id: String { name } }

extension TicketState {
    var label: String {
        switch self {
        case .candidate: "候補"
        case .todo: "未着手"
        case .assigned: "担当あり"
        case .done: "済み"
        case .cancelled: "取りやめ"
        }
    }

    var color: Color {
        switch self {
        case .candidate: .orange
        case .todo: .blue
        case .assigned: .green
        case .done, .cancelled: .secondary
        }
    }
}

extension TicketPriority {
    var label: String {
        switch self {
        case .high: "高"
        case .normal: "中"
        case .low: "低"
        }
    }
}

/// 書きかけのチケット。一覧を閉じても残す
struct TicketDraft: Equatable {
    var title = ""
    var body = ""
    var repo: String?
    var priority = TicketPriority.normal
}

@MainActor
final class BoardState: ObservableObject {
    static let shared = BoardState()
    enum Tab { case tickets, routines }

    @Published private(set) var isOpen = false
    @Published var tab = Tab.tickets
    @Published private(set) var board: Board?
    /// 一覧を読めなかった理由
    @Published private(set) var loadError: String?
    /// 人が選ぶのを待っている候補の数
    @Published private(set) var candidates: UInt32 = 0
    /// 全部を出している、長い説明
    @Published var expanded: Set<String> = []
    @Published var showsClosed = false

    @Published var adding = false { didSet { if adding { keepRepo() } else { keyMoves += 1 } } }
    @Published var draft = TicketDraft()
    /// 取りやめてよいかを確かめているチケットの、確かめ始めたときの様子(そのあと担当が付くなどしたら、確かめ直す)
    @Published var cancelling: TicketView?
    /// オンにする前に中身を見せている routine と、見せた中身(見せたものを、そのまま本体に渡す)
    @Published private(set) var reviewing: (name: String, when: String, config: RoutineConfig)?
    /// 頼んでいる途中のものと、断られた理由(チケットの ID・routine の名前・書きかけは "add")
    @Published private(set) var busy: Set<String> = []
    @Published private(set) var errors: [String: String] = [:]
    /// 増えるたびに、一覧がキーを受け直す(文を書く欄が消えたあとも、esc で閉じられるように)
    @Published private(set) var keyMoves = 0

    private var ask: ((ScreenRequestOp, TimeInterval) async throws -> Reply)?
    private var mark: BoardMark?
    private var loaded: BoardMark?
    private var loading = false

    /// 本体から一覧が届いた。開いていて、中身が変わっていれば読み直す
    func sync(_ mark: BoardMark?, ask: @escaping (ScreenRequestOp, TimeInterval) async throws -> Reply) {
        self.ask = ask
        self.mark = mark
        if candidates != mark?.candidates ?? 0 { candidates = mark?.candidates ?? 0 }
        if isOpen { load() }
    }

    private func load() {
        guard let ask, !loading, board == nil || loaded != mark || loadError != nil else { return }
        loading = true
        let at = mark
        Task {
            do {
                let got = try await ask(.board, 10).board
                (board, loaded, loadError) = (got, at, nil)
                if adding { keepRepo() }
                if let c = cancelling, !(got?.tickets.contains { asks(c, $0) } ?? false) { cancelling = nil }
            } catch {
                loadError = error.localizedDescription
            }
            loading = false
            if !isOpen { return }
            // 読んでいるあいだに変わっていれば、もう一度読む。読めなければ、間を置いて読み直す
            if loadError != nil { try? await Task.sleep(nanoseconds: 2_000_000_000) }
            if isOpen, loadError != nil || loaded != mark { load() }
        }
    }

    /// 本体に頼む。`key` は、途中の印と断られた理由を出すところ
    private func send(_ op: ScreenRequestOp, _ key: String, then: @escaping @MainActor () -> Void = {}) {
        guard !busy.contains(key) else { return }
        guard let ask else { return errors[key] = "本体につながっていない" }
        busy.insert(key)
        errors[key] = nil
        Task {
            do {
                // タスクを立てている途中なら、本体はそれが済むのを待つ
                _ = try await ask(op, 120)
                then()
            } catch {
                errors[key] = error.localizedDescription
            }
            busy.remove(key)
            loaded = nil
            if isOpen { load() }
        }
    }

    var repo: String? { draft.repo ?? board?.repos.first }

    /// はじめに見せたリポジトリを、書いているあいだに替えない(一覧は最近使った順なので、ほかで使われると先頭が替わる)
    private func keepRepo() { if draft.repo == nil { draft.repo = board?.repos.first } }

    /// `c` の様子で確かめているのが、いまの `t` のことか
    func asks(_ c: TicketView?, _ t: TicketView) -> Bool { c?.id == t.id && c?.state == t.state && c?.movedMs == t.movedMs }

    var canAdd: Bool { !draft.title.trimmingCharacters(in: .whitespaces).isEmpty && repo != nil && !busy.contains("add") }

    func add() {
        guard canAdd, let repo else { return }
        let sent = draft
        let body = sent.body.trimmingCharacters(in: .whitespacesAndNewlines)
        send(.ticketAdd(ScreenRequestTicketAdd(body: body.isEmpty ? nil : body, priority: sent.priority, repo: repo, title: sent.title)), "add") { [self] in
            draft = TicketDraft(repo: sent.repo)
            adding = false
        }
    }

    func pick(_ t: TicketView) { send(.ticketPick(ScreenRequestTicketPick(seen: t.state, ticket: t.id)), t.id) }

    func cancel(_ t: TicketView) {
        cancelling = nil
        send(.ticketCancel(ScreenRequestTicketCancel(seen: t.state, ticket: t.id)), t.id)
    }

    func review(_ r: RoutineCard?) {
        reviewing = r.flatMap { r in r.config.map { (r.name, r.when ?? $0.when, $0) } }
        if let r { errors[r.name] = nil }
    }

    func turnOn() {
        guard let r = reviewing else { return }
        reviewing = nil
        send(.routineOn(ScreenRequestRoutineOn(config: r.config, name: r.name)), r.name)
    }

    func turnOff(_ r: RoutineCard) { send(.routineOff(ScreenRequestRoutineOff(name: r.name)), r.name) }

    /// 一覧に無いリポジトリを選ぶ
    func chooseRepo() {
        let p = NSOpenPanel()
        (p.canChooseDirectories, p.canChooseFiles) = (true, false)
        p.prompt = "このリポジトリにする"
        p.begin { [weak self] r in
            guard r == .OK, let url = p.url else { return }
            MainActor.assumeIsolated { self?.draft.repo = url.path }
        }
    }

    func toggle() { isOpen ? close() : open() }

    func open() {
        guard !isOpen else { return }
        SwitcherState.shared.close()
        OverviewState.shared.close()
        InboxState.shared.close()
        WaitingState.shared.isOpen = false
        isOpen = true
        load()
        // キーの扱いは、窓口に届いた知らせ(InboxState.open)と同じ
        SwitcherState.releaseKeys()
        TerminalStore.shared.focusHandled = Workspace.shared.focusMoves
    }

    func close() {
        guard isOpen else { return }
        isOpen = false
        expanded = []
        errors = [:]
        cancelling = nil
        reviewing = nil
        Workspace.shared.refocus()
    }
}

/// ツールバーの、チケットの印。数は、人が選ぶのを待っている候補
struct BoardBadge: View {
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        Button { state.toggle() } label: {
            if state.candidates > 0 {
                Label("\(state.candidates)", systemImage: "checklist").labelStyle(.titleAndIcon).foregroundStyle(.tint)
            } else {
                Label("チケットと routine", systemImage: "checklist")
            }
        }
        .help(state.candidates > 0 ? "チケットと routine(選ぶのを待っている候補 \(state.candidates) 件)⌘⇧T" : "チケットと routine(⌘⇧T)")
    }
}

struct BoardOverlay: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        if state.isOpen {
            SidePanel(close: { state.close() }, keyMoves: state.keyMoves) { BoardPanel(model: model) }
        }
    }
}

private struct BoardPanel: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Picker("出すもの", selection: $state.tab) {
                    Text("チケット").tag(BoardState.Tab.tickets)
                    Text("routine").tag(BoardState.Tab.routines)
                }
                .pickerStyle(.segmented).labelsHidden().fixedSize()
                Spacer(minLength: 0)
                if state.tab == .tickets, !state.adding {
                    Button { state.adding = true } label: { Label("チケットを書く", systemImage: "plus") }.controlSize(.small)
                }
                Button { state.close() } label: { Image(systemName: "xmark") }.buttonStyle(.plain).help("閉じる(esc)")
            }
            .padding(12)
            Divider()
            if let e = state.loadError {
                Text("一覧を読めない(\(e))").font(.caption).foregroundStyle(.red).padding(8)
            }
            if let b = state.board {
                ScrollView {
                    // LazyVStack だと、状態が変わって別の組に移った札が、前の状態の絵のまま残る
                    VStack(alignment: .leading, spacing: 10) {
                        if state.tab == .tickets { tickets(b) } else { routines(b) }
                    }
                    .padding(12)
                }
            } else {
                Text("読んでいる…").foregroundStyle(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    @ViewBuilder private func tickets(_ b: Board) -> some View {
        if state.adding { TicketForm(repos: b.repos) }
        if b.tickets.isEmpty && !state.adding { empty("チケットはまだ無い") }
        ForEach([TicketState.candidate, .todo, .assigned], id: \.self) { s in
            let list = b.tickets.filter { $0.state == s }
            if !list.isEmpty {
                header(s == .candidate ? "候補 · \(list.count) 件(選ぶまで、始まらない)" : "\(s.label) · \(list.count) 件")
                ForEach(list) { TicketCard(ticket: $0, model: model) }
            }
        }
        let closed = b.tickets.filter { $0.state == .done || $0.state == .cancelled }
        if !closed.isEmpty {
            Button { state.showsClosed.toggle() } label: {
                Label("最近終わったもの · \(closed.count) 件", systemImage: state.showsClosed ? "chevron.down" : "chevron.right").font(.callout.bold())
            }
            .buttonStyle(.plain).padding(.top, 6)
            if state.showsClosed { ForEach(closed) { TicketCard(ticket: $0, model: model) } }
        }
    }

    @ViewBuilder private func routines(_ b: Board) -> some View {
        if b.routines.isEmpty { empty("routine はまだ無い。設定の置き場の routines/<名前>.toml に書くと、ここに出る") }
        ForEach(b.routines) { RoutineRow(routine: $0) }
    }

    private func header(_ s: String) -> some View { Text(s).font(.callout.bold()).padding(.top, 6) }

    private func empty(_ s: String) -> some View {
        Text(s).foregroundStyle(.secondary).frame(maxWidth: .infinity).padding(.top, 40)
    }
}

/// 題と説明を書いて足す
private struct TicketForm: View {
    let repos: [String]
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            AskField("題", text: $state.draft.title)
            TextEditor(text: $state.draft.body)
                .font(.body).scrollContentBackground(.hidden)
                .frame(height: 120)
                .overlay(alignment: .topLeading) {
                    if state.draft.body.isEmpty {
                        Text("説明(任意)。どうなっていてほしいかを書く").foregroundStyle(.placeholder).padding(.leading, 5).allowsHitTesting(false)
                    }
                }
                .padding(.vertical, 4)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color(nsColor: .textBackgroundColor)))
                .accessibilityLabel("説明")
            HStack {
                Menu {
                    ForEach(repos, id: \.self) { r in Button(Self.name(r)) { state.draft.repo = r }.help(r) }
                    Divider()
                    Button("ほかのフォルダ…") { state.chooseRepo() }
                } label: { Text(state.repo.map(Self.name) ?? "リポジトリを選ぶ") }
                    .fixedSize().help(state.repo ?? "どのリポジトリの仕事か")
                Picker("優先度", selection: $state.draft.priority) {
                    ForEach([TicketPriority.high, .normal, .low], id: \.self) { Text($0.label).tag($0) }
                }
                .fixedSize()
                Spacer(minLength: 0)
                Button("やめる") { state.adding = false }
                Button(state.busy.contains("add") ? "書いている…" : "足す") { state.add() }
                    .keyboardShortcut(.return, modifiers: .command).disabled(!state.canAdd).help("未着手で足す(⌘⏎)")
            }
            .controlSize(.small)
            FailText(key: "add")
        }
        .disabled(state.busy.contains("add"))
        .boardCard()
    }

    static func name(_ path: String) -> String { (path as NSString).lastPathComponent }
}

private struct FailText: View {
    let key: String
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        if let e = state.errors[key] {
            Text(e).font(.caption).foregroundStyle(.red).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        }
    }
}

private struct TicketCard: View {
    let ticket: TicketView
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        let t = ticket, closed = t.state == .done || t.state == .cancelled
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(t.state.label).font(.caption.bold()).foregroundStyle(t.state.color)
                if t.priority != .normal {
                    Text("優先度 \(t.priority.label)").font(.caption).foregroundStyle(t.priority == .high ? .red : .secondary)
                }
                Text(TicketForm.name(t.repo)).font(.caption).foregroundStyle(.secondary).lineLimit(1).help(t.repo)
                Spacer(minLength: 0)
                Text(InboxTime.text(t.movedMs)).font(.caption).foregroundStyle(.secondary).fixedSize().help("今の状態になった時刻")
            }
            Text(t.title).font(.callout.weight(.semibold)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let who = t.taskTitle {
                line("person.fill", "\(t.state == .done ? "担当した仕事" : "担当"):「\(who)」")
            }
            if !t.waiting.isEmpty {
                line("hourglass", "先に要るもの:" + t.waiting.map { "「\($0)」" }.joined(separator: "、"))
            }
            if let b = t.body {
                let long = b.count > 200 || b.count(where: \.isNewline) > 3
                let open = state.expanded.contains(t.id)
                NoticeBody(text: b, cwd: t.repo, expand: long && !open ? { state.expanded.insert(t.id) } : nil, lines: 3).id(b)
                if long {
                    Button(open ? "たたむ" : "全部を出す") {
                        if open { state.expanded.remove(t.id) } else { state.expanded.insert(t.id) }
                    }
                    .buttonStyle(.link).font(.caption)
                }
            }
            HStack(spacing: 8) {
                Text("\(t.by)が書いた").font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(t.by)
                Spacer(minLength: 0)
                if state.busy.contains(t.id) {
                    ProgressView().controlSize(.small)
                } else if state.asks(state.cancelling, t) {
                    Text(t.state == .assigned ? "担当のリードに伝えて、取りやめる?" : "取りやめる?").font(.caption).fixedSize()
                    Button("取りやめる", role: .destructive) { state.cancel(t) }.tint(.red)
                    Button("残す") { state.cancelling = nil }
                } else {
                    if t.state == .assigned, let s = lead { Button("ペインに移る") { state.close(); model.show(s) } }
                    if t.state == .cancelled { Button("未着手に戻す") { state.pick(t) } }
                    if !closed { Button("取りやめる…") { state.cancelling = t } }
                    if t.state == .candidate { Button("選ぶ") { state.pick(t) }.buttonStyle(.borderedProminent).help("未着手にする。窓口がリードに渡せるようになる") }
                }
            }
            .controlSize(.small)
            FailText(key: t.id)
        }
        .boardCard(ticket.state == .candidate ? .orange : nil)
        .opacity(closed ? 0.75 : 1)
        .contextMenu {
            Button("ID をコピー") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(t.id, forType: .string)
            }
        }
    }

    private var lead: SessionView? {
        let id = model.tasks.first { $0.id == ticket.task }?.lead
        return model.sessions.first { $0.id == id && !$0.isEnded }
    }

    private func line(_ symbol: String, _ s: String) -> some View {
        Label(s, systemImage: symbol).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
    }
}

private struct RoutineRow: View {
    let routine: RoutineCard
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        let r = routine
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(r.on ? "オン" : "オフ").font(.caption.bold()).foregroundStyle(r.on ? .green : .secondary)
                Text(r.name).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 0)
                if let w = r.when { Text(w).font(.caption).foregroundStyle(.secondary).fixedSize() }
            }
            Text(r.config?.title ?? r.name).font(.callout.weight(.semibold)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let e = r.error { Text("設定を読めない:\(e.trimmingCharacters(in: .whitespacesAndNewlines))").font(.caption).foregroundStyle(.red).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
            row("次", r.nextMs.map(InboxTime.text) ?? "オフなので動かない")
            if let l = r.last {
                row("前の回", "\(InboxTime.text(l.atMs)) · \(l.state.label)" + (l.state == .done && l.merged?.isEmpty ?? false ? "(マージした PR は無い)" : ""))
                ForEach(l.merged ?? [], id: \.self.title) { p in
                    HStack(spacing: 4) {
                        Image(systemName: "arrow.triangle.merge")
                        if let u = p.url.flatMap(WebLink.url) { Button(p.title) { WebLink.open(u) }.buttonStyle(.link) } else { Text(p.title) }
                    }
                    .font(.caption).foregroundStyle(.secondary).padding(.leading, 52)
                }
            } else {
                row("前の回", "まだ無い")
            }
            if let s = r.skipped { row("飛ばした", "\(InboxTime.text(s.atMs)) · \(s.why)") }
            if let w = r.offWhy, r.error == nil { row("オフの訳", w) }
            if let v = state.reviewing, v.name == r.name { review(v.config, when: v.when) } else {
                HStack {
                    Spacer(minLength: 0)
                    if state.busy.contains(r.name) {
                        ProgressView().controlSize(.small)
                    } else if r.on {
                        Button("オフにする") { state.turnOff(r) }
                    } else if r.config != nil {
                        Button("中身を見てオンにする…") { state.review(r) }
                    }
                }
                .controlSize(.small)
            }
            FailText(key: r.name)
        }
        .boardCard()
    }

    /// オンにする前に、頼む中身の全部を見せる
    private func review(_ c: RoutineConfig, when: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Divider()
            Text("オンにすると、書いてある時刻が来るたびに、確かめずに次のチケットを書く。中身が変わったら、オフに戻る。")
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            row("題", c.title)
            row("いつ", when)
            row("場所", c.repo)
            Text(c.goal).font(.callout).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                .padding(8).frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color(nsColor: .textBackgroundColor)))
            HStack {
                Spacer(minLength: 0)
                Button("やめる") { state.review(nil) }
                Button("この中身でオンにする") { state.turnOn() }.buttonStyle(.borderedProminent)
            }
            .controlSize(.small)
        }
    }

    private func row(_ k: String, _ v: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(k).foregroundStyle(.secondary).frame(width: 46, alignment: .leading)
            Text(v).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        }
        .font(.caption)
    }
}

private extension View {
    func boardCard(_ tint: Color? = nil) -> some View {
        padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(tint.map { AnyShapeStyle($0.opacity(0.10)) } ?? AnyShapeStyle(.quaternary.opacity(0.5))))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(tint?.opacity(0.5) ?? .clear))
    }
}

#if DEBUG
extension SelfTest {
    /// チケットと routine の試し(GARENNE_SELFTEST=board)。候補と routine は、先に CLI で用意しておく(docs/verify/app.md)
    static func board() {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let st = BoardState.shared
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            Timer.scheduledTimer(withTimeInterval: t, repeats: false) { _ in MainActor.assumeIsolated { f() } }.tolerance = 0
        }
        func window() -> NSWindow? { NSApp.windows.first(where: \.isVisible) }
        func note(_ name: String) {
            log("SELFTEST \(name) open=\(st.isOpen) candidates=\(st.candidates) tickets=\((st.board?.tickets ?? []).map { "\($0.title):\($0.state.rawValue)" }) "
                + "routines=\((st.board?.routines ?? []).map { "\($0.name):\($0.on)" }) errors=\(st.errors) "
                + "responder=\(window()?.firstResponder.map { "\(type(of: $0))" } ?? "-")")
        }
        func shot(_ name: String) {
            guard let w = window() else { return }
            note(name)
            let p = Process()
            p.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
            p.arguments = ["-x", "-o", "-l", "\(w.windowNumber)", "\(shots)/\(name).png"]
            try? p.run()
        }
        func key(_ chars: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = []) {
            guard let w = window(), let e = NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags, timestamp: 0, windowNumber: w.windowNumber,
                                                             context: nil, characters: chars, charactersIgnoringModifiers: chars, isARepeat: false, keyCode: code) else { return }
            if flags.contains(.command) { _ = NSApp.mainMenu?.performKeyEquivalent(with: e) } else { w.sendEvent(e) }
        }
        /// 文を書く欄にキーを移す
        func write() {
            func find(_ v: NSView) -> NSTextView? { (v as? NSTextView).flatMap { $0.isEditable ? $0 : nil } ?? v.subviews.lazy.compactMap(find).first }
            guard let w = window(), let v = w.contentView.flatMap(find) else { return log("SELFTEST BAD no-field") }
            w.makeFirstResponder(v)
        }
        log("SELFTEST start")
        step(2) { window()?.setFrame(NSRect(x: 60, y: 120, width: 1200, height: 800), display: true) }
        step(3) { note("before"); key("t", 17, [.command, .shift]) }
        // 撮るのは裏で進むので、次の操作は少し間を空ける
        step(4) { shot("1-tickets") }
        step(4.6) { st.adding = true; st.draft.title = "画面から書いたもの"; st.draft.body = "説明の1行目\n2行目" }
        step(5) { write() }
        step(5.3) { shot("2-form") }
        step(5.9) { st.add() }
        step(6.5) { if let t = st.board?.tickets.first(where: { $0.state == .candidate }) { st.pick(t) } else { log("SELFTEST BAD no-candidate") } }
        step(7.2) { shot("3-picked") }
        step(7.8) { st.cancelling = st.board?.tickets.first { $0.title == "画面から書いたもの" } }
        step(8.2) { shot("4-confirm") }
        step(8.8) { if let t = st.cancelling { st.cancel(t) } else { log("SELFTEST BAD not-cancelling") }; st.showsClosed = true }
        step(9.5) { shot("5-cancelled") }
        step(10.1) { st.tab = .routines }
        step(10.5) { shot("6-routines") }
        step(11.1) { st.review(st.board?.routines.first { !$0.on && $0.config != nil }) }
        step(11.5) { shot("7-review") }
        step(12.1) { st.turnOn() }
        step(12.8) { shot("8-on") }
        step(13.4) { if let r = st.board?.routines.first(where: \.on) { st.turnOff(r) } else { log("SELFTEST BAD not-on") } }
        // 欄に書いている途中でも esc で閉じ、書きかけは残る
        step(14.2) { note("off"); st.tab = .tickets; st.adding = true; st.draft.title = "書きかけ" }
        step(14.6) { write() }
        step(15) { note("writing"); key("\u{1b}", 53) }
        step(15.4) { note("esc"); if st.isOpen || st.draft.title != "書きかけ" { log("SELFTEST BAD esc") }; st.open() }
        // 欄を閉じたあとも esc が効く
        step(15.8) { st.adding = false }
        step(16.2) { key("\u{1b}", 53) }
        step(16.6) { note("esc-again"); if st.isOpen { log("SELFTEST BAD esc-again") }; st.open() }
        step(17) { key("w", 13, .command) }
        step(17.4) { note("cmd-w"); if st.isOpen { log("SELFTEST BAD cmd-w") } }
        // 重ねた画面を行き来しても、開いているものがキーを受ける
        step(17.6) { st.open() }
        step(18) { InboxState.shared.open() }
        step(18.4) { note("inbox"); if st.isOpen { log("SELFTEST BAD inbox") }; st.open() }
        step(18.8) { note("from-inbox"); if !st.isOpen || InboxState.shared.isOpen || window()?.firstResponder is TerminalNSView { log("SELFTEST BAD from-inbox") } }
        step(19) { window()?.setFrame(NSRect(x: 60, y: 120, width: 460, height: 500), display: true) }
        step(19.8) { shot("9-narrow") }
        step(20.5) { log("SELFTEST done") }
    }
}
#endif

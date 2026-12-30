import AppKit
import SwiftUI

// チケットと routine の一覧(設計の文書(非公開)の「5. 画面」)。ツールバーの印から、右のサイドバーに出す。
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

    @Published var adding = false { didSet { if adding { keepRepo() } } }
    @Published var draft = TicketDraft()
    /// 取りやめてよいかを確かめているチケットの、確かめ始めたときの様子(そのあと担当が付くなどしたら、確かめ直す)
    @Published var cancelling: TicketView?
    /// オンにする前に中身を見せている routine と、見せた中身(見せたものを、そのまま本体に渡す)
    @Published private(set) var reviewing: (name: String, when: String, config: RoutineConfig)?
    /// 頼んでいる途中のものと、断られた理由(チケットの ID・routine の名前・書きかけは "add")
    @Published private(set) var busy: Set<String> = []
    @Published private(set) var errors: [String: String] = [:]

    private var ask: ((ScreenRequestOp, TimeInterval) async throws -> Reply)?
    private var mark: BoardMark?
    private var loaded: BoardMark?
    private var loading = false
    private var later: Task<Void, Never>?
    /// 本体の答えを待たずに、手元の一覧を先に変えた回数(そのあいだに読んだ古い一覧で、上書きしないように)
    private var edits = 0

    /// 本体から一覧が届いた。中身が変わっていれば読み直す。閉じているあいだも読んでおく(開いてから読むと、届いたものを組み立てるのが、
    /// 滑っている途中に重なる)。続けて変わるときは、少し待ってまとめる
    func sync(_ mark: BoardMark?, ask: @escaping (ScreenRequestOp, TimeInterval) async throws -> Reply) {
        self.ask = ask
        self.mark = mark
        if candidates != mark?.candidates ?? 0 { candidates = mark?.candidates ?? 0 }
        if live { load() } else { loadLater() }
    }

    /// 見せているか(サイドバーか、看板で)
    private var live: Bool { isOpen || KanbanState.shared.isOpen }

    /// 看板を開いた。変わっていれば、すぐ読み直す
    func wake() { load() }

    private func loadLater() {
        guard later == nil, board == nil || loaded != mark || loadError != nil else { return }
        later = Task {
            try? await Task.sleep(for: .seconds(board == nil ? 0 : 1))
            later = nil
            load()
        }
    }

    private func load() {
        // 置いたものを送っているあいだは読まない(済んだら読む)
        guard let ask, !loading, !settling, board == nil || loaded != mark || loadError != nil else { return }
        loading = true
        let at = mark, was = edits
        Task {
            do {
                let got = try await ask(.board, 10).board
                // 滑っている途中に届いたら、着いてから入れ替える
                await SidebarState.shared.rest()
                if edits == was { (board, loaded) = (got, at) } else { loaded = nil }
                if loadError != nil { loadError = nil }
                if adding || KanbanState.shared.writing { keepRepo() }
                if let c = cancelling, !(got?.tickets.contains { asks(c, $0) } ?? false) { cancelling = nil }
            } catch {
                loadError = error.localizedDescription
            }
            loading = false
            // 閉じているあいだに読めなかったら、次に届いたときか、開いたときに読み直す
            if !live { return loadError == nil ? loadLater() : () }
            // 読んでいるあいだに変わっていれば、もう一度読む。読めなければ、間を置いて読み直す
            if loadError != nil { try? await Task.sleep(nanoseconds: 2_000_000_000) }
            if live, loadError != nil || loaded != mark { load() }
        }
    }

    /// 本体に頼む。`key` は、途中の印と断られた理由を出すところ
    /// 頼めたか(前の頼みの途中と、つながっていないときは、頼まない)
    @discardableResult
    private func send(_ op: ScreenRequestOp, _ key: String, then: @escaping @MainActor () -> Void = {}) -> Bool {
        guard !busy.contains(key) else { return false }
        guard let ask else {
            errors[key] = "本体につながっていない"
            return false
        }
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
            picking.remove(key)
            loaded = nil
            if !settling, let next = nextOrder {
                nextOrder = nil
                return order(next)
            }
            if live { load() } else { loadLater() }
        }
        return true
    }

    var repo: String? { draft.repo ?? board?.repos.first }

    /// はじめに見せたリポジトリを、書いているあいだに替えない(一覧は最近使った順なので、ほかで使われると先頭が替わる)
    func keepRepo() { if draft.repo == nil { draft.repo = board?.repos.first } }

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
            KanbanState.shared.writing = false
        }
    }

    func pick(_ t: TicketView) { send(.ticketPick(ScreenRequestTicketPick(seen: t.state, ticket: t.id)), t.id) }

    /// 並べ替えの断られた理由を出すところ
    static let ordering = "order"
    /// 選ぶのと、候補に戻すのを頼んでいるもの
    private var picking: Set<String> = []
    /// 頼んだものが済んだら送る並び(待つあいだに動かしても、いちばん新しい順だけを送る)
    private var nextOrder: [String]?
    /// 置いたものを、まだ送り終えていないか
    private var settling: Bool { busy.contains(Self.ordering) || !picking.isEmpty }

    /// 候補を選んで、未着手をこの順に並べる。並びは、選ぶのが全部済んでから送る(返事の届く順で、並びが変わらないように)
    func pick(_ t: TicketView, into ids: [String]) {
        guard send(.ticketPick(ScreenRequestTicketPick(seen: t.state, ticket: t.id)), t.id) else { return }
        picking.insert(t.id)
        if let i = board?.tickets.firstIndex(where: { $0.id == t.id }) { board?.tickets[i].state = .todo }
        order(ids)
    }

    /// 候補に戻す(着手してよいと言ったのを、取り消す)
    func unpick(_ t: TicketView) {
        guard send(.ticketUnpick(ScreenRequestTicketUnpick(seen: t.state, ticket: t.id)), t.id) else { return }
        picking.insert(t.id)
        if let i = board?.tickets.firstIndex(where: { $0.id == t.id }) { board?.tickets[i].state = .candidate }
        edits += 1
    }

    /// 未着手を、この順に並べ替える。本体の答えを待たずに、先に並べておく
    func order(_ ids: [String]) {
        if var b = board {
            let todo = ids.compactMap { id in b.tickets.first { $0.id == id && $0.state == .todo } }
            b.tickets = todo + b.tickets.filter { t in !todo.contains { $0.id == t.id } }
            board = b
            edits += 1
        }
        if settling { return nextOrder = ids }
        send(.ticketOrder(ScreenRequestTicketOrder(tickets: ids)), Self.ordering)
    }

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

    /// 看板で見せた中身 `config` で、オンにする
    func turnOn(_ r: RoutineCard, _ config: RoutineConfig) { send(.routineOn(ScreenRequestRoutineOn(config: config, name: r.name)), r.name) }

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

    /// サイドバーに出した・隠した。書きかけと、広げた説明は残す
    func setOpen(_ open: Bool) {
        guard isOpen != open else { return }
        isOpen = open
        if open { return load() }
        errors = [:]
        cancelling = nil
        reviewing = nil
    }
}

/// ツールバーの、チケットの印。数は、人が選ぶのを待っている候補
struct BoardBadge: View {
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        Button { SidebarState.shared.toggle(.board) } label: {
            if state.candidates > 0 {
                Label("\(state.candidates)", systemImage: "checklist").labelStyle(.titleAndIcon).foregroundStyle(.tint)
            } else {
                Label("チケットと routine", systemImage: "checklist")
            }
        }
        .help(state.candidates > 0 ? "チケットと routine(選ぶのを待っている候補 \(state.candidates) 件)" : "チケットと routine")
    }
}

struct BoardPanel: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = BoardState.shared
    /// いま出している札の数。見える分から先に出し、残りは少しずつ足す(一度に組み立てると、数百ミリ秒止まる)
    @State private var limit = 6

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
                    Button { state.adding = true } label: { Label("チケットを書く", systemImage: "plus") }
                }
            }
            .padding(12)
            Divider()
            if let e = state.loadError {
                Text("一覧を読めない(\(e))").foregroundStyle(.red).padding(8)
            }
            if let b = state.board {
                ScrollView {
                    // LazyVStack だと、状態が変わって別の組に移った札が、前の状態の絵のまま残る
                    VStack(alignment: .leading, spacing: 10) {
                        if state.tab == .tickets { tickets(b) } else { routines(b) }
                    }
                    .padding(12)
                }
                .task {
                    while limit < b.tickets.count {
                        try? await Task.sleep(for: .milliseconds(16))
                        if Task.isCancelled { return }
                        await SidebarState.shared.rest()
                        limit += 3
                    }
                    // 出し終えたら、あとから増えたものはそのまま出す
                    limit = .max
                }
            } else {
                SidebarSkeleton()
            }
        }
    }

    @ViewBuilder private func tickets(_ b: Board) -> some View {
        if state.adding { TicketForm(repos: b.repos) }
        if b.tickets.isEmpty && !state.adding { ContentUnavailableView("チケットはまだ無い", systemImage: "checklist", description: Text("「チケットを書く」で足すか、リードが候補を書くと、ここに出る")) }
        ForEach([TicketState.candidate, .todo, .assigned], id: \.self) { s in
            let list = b.tickets.filter { $0.state == s }, before = b.tickets.count { Self.order($0) < Self.order(s) }
            if !list.isEmpty, before < limit {
                header(s == .candidate ? "候補 · \(list.count) 件(選ぶまで、始まらない)" : s == .todo ? "未着手 · \(list.count) 件(着手してよいもの)" : "\(s.label) · \(list.count) 件")
                ForEach(list.prefix(limit - before)) { TicketCard(ticket: $0, lead: lead($0), model: model).equatable() }
            }
        }
        let closed = b.tickets.filter { $0.state == .done || $0.state == .cancelled }
        if !closed.isEmpty, b.tickets.count - closed.count < limit {
            DisclosureGroup("最近終わったもの · \(closed.count) 件", isExpanded: $state.showsClosed) {
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(closed.prefix(limit - b.tickets.count + closed.count)) { TicketCard(ticket: $0, lead: lead($0), model: model).equatable() }
                }
                .padding(.top, 6)
            }
            .font(.headline).padding(.top, 6)
        }
    }

    /// 出す順
    private static func order(_ s: TicketState) -> Int {
        switch s {
        case .candidate: 0
        case .todo: 1
        case .assigned: 2
        case .done, .cancelled: 3
        }
    }

    private static func order(_ t: TicketView) -> Int { order(t.state) }

    /// 担当しているリードの、動いているセッション
    private func lead(_ t: TicketView) -> String? {
        let id = model.tasks.first { $0.id == t.task }?.lead
        return model.sessions.first { $0.id == id && !$0.isEnded }?.id
    }

    @ViewBuilder private func routines(_ b: Board) -> some View {
        if b.routines.isEmpty { ContentUnavailableView("routine はまだ無い", systemImage: "clock.arrow.circlepath", description: Text("設定の置き場の routines/<名前>.toml に書くと、ここに出る")) }
        ForEach(b.routines) { RoutineRow(routine: $0) }
    }

    private func header(_ s: String) -> some View { Text(s).font(.headline).padding(.top, 6) }
}

/// 題と説明を書いて足す
struct TicketForm: View {
    let repos: [String]
    /// 欄だけの窓で出しているときの、閉じ方(⌘⏎ を、いつも受ける)
    var close: (() -> Void)?
    @ObservedObject private var side = SidebarState.shared
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            let sending = state.busy.contains("add")
            AskField("題", text: $state.draft.title, locked: sending)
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
                .disabled(sending)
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
                Button("やめる") { if let close { close() } else { state.adding = false } }
                Button(state.busy.contains("add") ? "書いている…" : "足す") { state.add() }.buttonStyle(.borderedProminent)
                    // 窓のどこで押しても届くので、ペインで打っているときの ⌘⏎ は受けない
                    .keyboardShortcut(side.typing || close != nil ? KeyboardShortcut(.return, modifiers: .command) : nil).disabled(!state.canAdd).help("着手してよいものとして足す(⌘⏎)")
            }
            .disabled(sending)
            FailText(key: "add")
        }
        .card()
    }

    static func name(_ path: String) -> String { (path as NSString).lastPathComponent }
}

struct FailText: View {
    let key: String
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        if let e = state.errors[key] {
            Text(e).foregroundStyle(.red).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        }
    }
}

private struct TicketCard: View, Equatable {
    let ticket: TicketView
    /// 担当しているリードのセッション
    let lead: String?
    /// どちらも見張らない(一覧のほうが見張り、下の値が変わった札だけを描き直す)
    let model: SessionsModel
    private let state = BoardState.shared
    private let expanded: Bool, busy: Bool, asking: Bool, error: String?, time: String

    @MainActor init(ticket t: TicketView, lead: String?, model: SessionsModel) {
        (ticket, self.lead, self.model) = (t, lead, model)
        (expanded, busy, asking) = (state.expanded.contains(t.id), state.busy.contains(t.id), state.asks(state.cancelling, t))
        (error, time) = (state.errors[t.id], ShortTime.text(t.movedMs))
    }

    nonisolated static func == (a: Self, b: Self) -> Bool {
        a.ticket == b.ticket && a.lead == b.lead && a.expanded == b.expanded && a.busy == b.busy && a.asking == b.asking && a.error == b.error && a.time == b.time
    }

    var body: some View {
        let t = ticket, closed = t.state == .done || t.state == .cancelled
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(t.state.label).font(.callout.bold()).foregroundStyle(t.state.color)
                if t.priority != .normal {
                    Text("優先度 \(t.priority.label)").font(.callout).foregroundStyle(t.priority == .high ? .red : .secondary)
                }
                Text(TicketForm.name(t.repo)).font(.callout).foregroundStyle(.secondary).lineLimit(1).help(t.repo)
                Spacer(minLength: 0)
                Text(time).font(.caption).foregroundStyle(.secondary).fixedSize().help("今の状態になった時刻")
            }
            Text(t.title).font(.headline).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let who = t.taskTitle {
                line("person.fill", "\(t.state == .done ? "担当した仕事" : "担当"):「\(who)」")
            }
            if !t.waiting.isEmpty {
                line("hourglass", "先に要るもの:" + t.waiting.map { "「\($0)」" }.joined(separator: "、"))
            }
            if let b = t.body {
                let long = b.count > 200 || b.count(where: \.isNewline) > 3
                let open = expanded
                NoticeBody(text: b, cwd: t.repo, expand: long && !open ? { state.expanded.insert(t.id) } : nil, lines: 3).id(b)
                if long {
                    Button(open ? "たたむ" : "全部を出す") {
                        if open { state.expanded.remove(t.id) } else { state.expanded.insert(t.id) }
                    }
                }
            }
            Text("\(t.by)が書いた").font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(t.by)
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                if busy {
                    ProgressView().controlSize(.small)
                } else if asking {
                    Text(t.state == .assigned ? "リードに伝えて取りやめる?" : "取りやめる?").lineLimit(1)
                    Button("取りやめる", role: .destructive) { state.cancel(t) }.tint(.red)
                    Button("残す") { state.cancelling = nil }
                } else {
                    if t.state == .assigned, let lead { Button("ペインに移る") { if let s = model.sessions.first(where: { $0.id == lead }) { SidebarState.shared.yield(); model.show(s) } } }
                    if t.state != .cancelled { Button(KanbanText.openHere) { KanbanState.shared.open(t.id) }.help(KanbanText.openHereHelp) }
                    if t.state == .cancelled { Button("未着手に戻す") { state.pick(t) } }
                    if t.state == .done { Button(KanbanText.undo) { state.pick(t) }.help(KanbanText.undoHelp) }
                    if !closed { Button("取りやめる…") { state.cancelling = t } }
                    if t.state == .candidate { Button("選ぶ") { state.pick(t) }.buttonStyle(.borderedProminent).help(KanbanText.pickHelp) }
                    if t.state == .todo { Button(KanbanText.unpick) { state.unpick(t) }.help(KanbanText.unpickHelp) }
                }
            }
            if error != nil { FailText(key: t.id) }
        }
        .card()
        .opacity(closed ? 0.75 : 1)
        .contextMenu {
            Button("ID をコピー") {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(t.id, forType: .string)
            }
        }
    }

    private func line(_ symbol: String, _ s: String) -> some View {
        Label(s, systemImage: symbol).font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
    }
}

private struct RoutineRow: View {
    let routine: RoutineCard
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        let r = routine
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(r.on ? "オン" : "オフ").font(.callout.bold()).foregroundStyle(r.on ? .green : .secondary)
                Text(r.name).font(.callout).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 0)
                if let w = r.when { Text(w).font(.callout).foregroundStyle(.secondary).fixedSize() }
            }
            Text(r.config?.title ?? r.name).font(.headline).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let e = r.error { Text("設定を読めない:\(e.trimmingCharacters(in: .whitespacesAndNewlines))").foregroundStyle(.red).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
            if let c = r.condition { row("条件", c) }
            row("次", r.nextMs.map(ShortTime.text) ?? "オフなので動かない")
            if let l = r.last {
                row("前の回", "\(ShortTime.text(l.atMs)) · \(l.state.label)" + (l.state == .done && l.merged?.isEmpty ?? false ? "(マージした PR は無い)" : ""))
                ForEach(l.merged ?? [], id: \.self.title) { p in
                    HStack(spacing: 4) {
                        Image(systemName: "arrow.triangle.merge")
                        if let u = p.url.flatMap(WebLink.url) { Button(p.title) { WebLink.open(u) }.buttonStyle(.link) } else { Text(p.title) }
                    }
                    .padding(.leading, 70)
                }
            } else {
                row("前の回", "まだ無い")
            }
            if let s = r.skipped { row("飛ばした", "\(ShortTime.text(s.atMs)) · \(s.why)") }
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
            }
            FailText(key: r.name)
        }
        .card()
    }

    /// オンにする前に、頼む中身の全部を見せる
    private func review(_ c: RoutineConfig, when: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Divider()
            Text("オンにすると、書いてある時刻が来るたびに、確かめずに次のチケットを書く。中身が変わったら、オフに戻る。")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            row("題", c.title)
            row("いつ", when)
            if let c = routine.condition { row("条件", c) }
            row("場所", c.repo)
            Text(c.goal).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                .padding(8).frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color(nsColor: .textBackgroundColor)))
            HStack {
                Spacer(minLength: 0)
                Button("やめる") { state.review(nil) }
                Button("この中身でオンにする") { state.turnOn() }.buttonStyle(.borderedProminent)
            }
        }
    }

    private func row(_ k: String, _ v: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(k).foregroundStyle(.secondary).frame(width: 64, alignment: .leading)
            Text(v).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        }
    }
}

extension View {
    /// 一覧の1件を入れる枠
    func card() -> some View {
        GroupBox { padding(6).frame(maxWidth: .infinity, alignment: .leading) }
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
            note(name)
            SelfTest.shoot(window(), "\(shots)/\(name).png")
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
        step(3) { note("before"); SidebarState.shared.open(.board) }
        // 撮るのは裏で進むので、次の操作は少し間を空ける
        step(4) { shot("1-tickets") }
        step(4.6) { st.adding = true; st.draft.title = "画面から書いたもの"; st.draft.body = "説明の1行目\n2行目" }
        step(5) { write() }
        step(5.3) { shot("2-form") }
        step(5.9) { st.add() }
        step(6.5) { if let t = st.board?.tickets.first(where: { $0.state == .candidate }) { st.pick(t) } else { log("SELFTEST BAD no-candidate") } }
        step(7.2) { shot("3-picked") }
        // いちばん上の未着手の札のボタンで、候補に戻す(説明の長さで位置が変わるので、ボタンの列を上から順に押す。候補が残っていると、
        // 上に候補の札が並ぶので、試さない)
        step(7.3) {
            Task {
                @MainActor func candidates() -> Int { st.board?.tickets.count { $0.state == .candidate } ?? 0 }
                guard let w = window(), candidates() == 0 else { return log("SELFTEST skip unpick") }
                for y in stride(from: 250.0, through: 400, by: 12) where candidates() == 0 { await DragTest.click(w, CGPoint(x: 1128, y: y)) }
                log("SELFTEST \(candidates() == 1 ? "ok" : "BAD") unpick")
            }
        }
        step(8.4) { st.cancelling = st.board?.tickets.first { $0.title == "画面から書いたもの" } }
        step(9.2) { shot("4-confirm") }
        step(9.8) { if let t = st.cancelling { st.cancel(t) } else { log("SELFTEST BAD not-cancelling") }; st.showsClosed = true }
        step(10.5) { shot("5-cancelled") }
        step(11.1) { st.tab = .routines }
        step(11.5) { shot("6-routines") }
        step(12.1) { st.review(st.board?.routines.first { !$0.on && $0.config != nil }) }
        step(12.5) { shot("7-review") }
        step(13.1) { st.turnOn() }
        step(13.8) { shot("8-on") }
        step(14.4) { if let r = st.board?.routines.first(where: \.on) { st.turnOff(r) } else { log("SELFTEST BAD not-on") } }
        // 欄に書いている途中でも esc で閉じ、書きかけは残る
        step(15.2) { note("off"); st.tab = .tickets; st.adding = true; st.draft.title = "書きかけ" }
        step(15.6) { write() }
        step(16) { note("writing"); key("\u{1b}", 53) }
        step(16.4) { note("esc"); if st.isOpen || st.draft.title != "書きかけ" { log("SELFTEST BAD esc") }; SidebarState.shared.open(.board) }
        // 書いている欄を閉じたあとも、サイドバーがキーを持ち続け、esc が効く
        step(16.8) { write() }
        step(17) { st.adding = false }
        step(17.4) { key("\u{1b}", 53) }
        step(17.8) { note("esc-again"); if st.isOpen { log("SELFTEST BAD esc-again") }; SidebarState.shared.open(.board) }
        step(20) { window()?.setFrame(NSRect(x: 60, y: 120, width: 460, height: 500), display: true) }
        step(20.8) { shot("9-narrow") }
        step(21.5) { log("SELFTEST done") }
    }
}
#endif

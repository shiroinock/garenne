import AppKit
import SwiftUI

// 看板(チケットと routine)の中身と、頼むこと(設計の文書(非公開)の「5. 画面」)。
// ここからの操作は、画面用の口を通り、人がしたこととして本体に残る。

extension TicketView: Identifiable {}
extension RoutineCard: Identifiable { var id: String { name } }

extension TicketState {
    var label: String {
        switch self {
        case .candidate: "候補"
        case .todo: "未着手"
        case .assigned: "タスクリードあり"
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

    @Published private(set) var board: Board?
    /// 一覧を読めなかった理由
    @Published private(set) var loadError: String?
    /// 人が選ぶのを待っている候補の数
    @Published private(set) var candidates: UInt32 = 0
    @Published var draft = TicketDraft()
    /// 取りやめてよいかを確かめているチケットの、確かめ始めたときの様子(そのあと担当が付くなどしたら、確かめ直す)
    @Published var cancelling: TicketView?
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

    /// 見せているか
    private var live: Bool { KanbanState.shared.isOpen }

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
                if edits == was { (board, loaded) = (got, at) } else { loaded = nil }
                if loadError != nil { loadError = nil }
                if KanbanState.shared.writing { keepRepo() }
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

    /// 断られた理由を消す
    func forget(_ key: String) { if errors[key] != nil { errors[key] = nil } }

    /// 看板を閉じた。書きかけは残す
    func closed() {
        if !errors.isEmpty { errors = [:] }
        if cancelling != nil { cancelling = nil }
    }
}

/// ツールバーの、看板の印。数は、人が選ぶのを待っている候補
struct BoardBadge: View {
    @ObservedObject private var state = BoardState.shared

    var body: some View {
        Button { KanbanState.shared.toggle() } label: {
            if state.candidates > 0 {
                Label("\(state.candidates)", systemImage: "checklist").labelStyle(.titleAndIcon).foregroundStyle(.tint)
            } else {
                Label(KanbanText.title, systemImage: "checklist")
            }
        }
        .help(state.candidates > 0 ? "\(KanbanText.title)(選ぶのを待っている候補 \(state.candidates) 件)⌘⇧J" : "\(KanbanText.title)(⌘⇧J)")
    }
}

/// 題と説明を書いて足す
struct TicketForm: View {
    let repos: [String]
    let close: () -> Void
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
                Button("やめる") { close() }
                Button(state.busy.contains("add") ? "書いている…" : "足す") { state.add() }.buttonStyle(.borderedProminent)
                    .keyboardShortcut(.return, modifiers: .command).disabled(!state.canAdd).help("着手してよいものとして足す(⌘⏎)")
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

extension View {
    /// 一覧の1件を入れる枠
    func card() -> some View {
        GroupBox { padding(6).frame(maxWidth: .infinity, alignment: .leading) }
    }
}

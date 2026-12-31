import AppKit
import Combine
import GarenneLogic
import SwiftUI

// 看板(設計の文書(非公開)の「5. 画面」):チケットを、窓いっぱいに重ねた5列で見る。⌘⇧J で開く。札を押すと、同じ画面の中で
// 詳細(KanbanDetail.swift)に替わり、esc で戻る。

/// 看板で見せる言葉(ほかのところに直に書かない)
enum KanbanText {
    static let title = "看板"
    static let candidate = "候補", todo = "TODO", doing = "作業中", mine = "あなたの番", done = "済み"
    static let empty = "無し", nothingForYou = "待っているものは無い"
    static let running = "動いている"
    static let mergeWait = "マージ待ち", mergeWaitHelp = "PR は全部出してあり、CI かマージを待っている"
    static let close = "看板を閉じる", back = "看板", backHelp = "看板に戻る(esc)"
    static func more(_ n: Int) -> String { "もっと見る(残り \(n) 件)" }
    static let less = "たたむ"
    static func unread(_ e: String) -> String { "読めない(\(e))" }
    static let reading = "読んでいる"
    static let write = "TODO を書き足す", pick = "TODO にする", pickHelp = "着手してよいことにする。空きができしだい、メインエージェントがタスクリードに渡す"
    static let unpick = "候補に戻す", unpickHelp = "着手してよいと言ったのを取り消す。もう一度選ぶまで、始まらない"
    static let said = "人の言葉"
    static let cancel = "取りやめる…", cancelNow = "取りやめる", keep = "残す", copyId = "ID をコピー"
    static let cancelHelp = "このチケットをやめる。戻すときは、メインエージェントに頼む"
    static func askCancel(_ s: TicketState) -> String { s == .assigned ? "タスクリードに伝えて取りやめる?" : "取りやめる?" }
    static let first = "いちばん上へ", up = "上へ", down = "下へ", last = "いちばん下へ"
    static let openHere = "看板で開く", openHereHelp = "頼んだこと・PR・工程・決めたこと・報告を、時の順に見る"

    // 詳細
    static let toPane = "横のペインに出す", toPaneHelp = "選んでいるものを、手前のペインの右に出す"
    static let toLead = "タスクリードのペインに移る"
    static let undo = "元に戻す", undoHelp = "済みを取り消す。渡す前に PR を根拠に済みにしたものは、その前の候補か TODO に、ほかは TODO に戻る"
    static let unsure = "どのチケットのものか分からない"
    static let unsureHelp = "タスクリードがチケットを2枚以上受けていて、記録に書いてないもの"
    static let choose = "左から選ぶ"
    static let ask = "あなたの番", blocked = "ペインで答えを待っている", toBlocked = "そのペインに移る"
    static let request = "頼んだこと", noBody = "説明は無い"
    static let pr = "PR", report = "報告", decision = "決めたこと"
    static func wrote(_ by: String) -> String { "\(by)が書いた" }
    static func started(_ by: String) -> String { "\(by)が立てた" }
    static func moved(_ s: TicketState, _ by: String) -> String {
        switch s {
        case .candidate: "\(by)が候補に戻した"
        case .todo: "\(by)が TODO にした"
        case .assigned: "\(by)が渡した"
        case .done: "済んだ"
        case .cancelled: "\(by)が取りやめた"
        }
    }
    static let finisher = "済みにした人"
    static let owner = "渡した先", author = "書いた人", priority = "優先度", after = "先に要るもの", repo = "リポジトリ", why = "わけ"
    static func blocked(_ task: String) -> String { "「\(task)」のセッションが、ペインで答えを待っている" }
    static func lead(_ task: String) -> String { "「\(task)」のタスクリード" }
    static func opened(_ pr: String) -> String { "\(pr) を出した" }
    static func settled(_ pr: String, _ s: PrState) -> String {
        switch s {
        case .merged: "\(pr) をマージした"
        case .closed: "\(pr) をマージせずに閉じた"
        case .superseded: "\(pr) をほかの PR に置き換えた"
        default: "\(pr) を取りやめた"
        }
    }
    static func planned(_ title: String) -> String { "まだ出していない:\(title)" }
    static let openPr = "GitHub で開く"
    static let log = "ログを見る"
    static let picked = "進めたもの:"
    static let checks = "流した検査:", heavy = "重い指摘", light = "軽い指摘", accepted = "採用", rejected = "却下"
    static let notEnded = "まだ終わっていない"
    static let older = "これより古い報告は省いた"
}

/// 列と、その出し方。見た目を替えるときは、この表だけを変える
struct KanbanColumn {
    enum Lane { case candidate, todo, doing, mine, done }
    enum Look { case card, line }
    /// 題のほかに載せるもの
    enum Field { case marks, time }

    let lane: Lane
    let name: String
    var look = Look.card
    var fields: [Field] = [.marks, .time]
    /// はじめに出す数(無ければ全部)
    var fold: Int?
    var empty = KanbanText.empty

    static let all: [KanbanColumn] = [
        KanbanColumn(lane: .candidate, name: KanbanText.candidate),
        KanbanColumn(lane: .todo, name: KanbanText.todo),
        KanbanColumn(lane: .doing, name: KanbanText.doing),
        KanbanColumn(lane: .mine, name: KanbanText.mine, empty: KanbanText.nothingForYou),
        KanbanColumn(lane: .done, name: KanbanText.done, look: .line, fields: [.time], fold: 15),
    ]
}

/// 札1枚:チケットか、チケット無しで始めたタスクか、どのチケットのものか分からない質問と、ペインでの待ち
struct KanbanItem: Identifiable, Equatable {
    enum Source: Equatable { case ticket(TicketView), loose(LooseTask), ask(Ask), pane(String, TaskView) }
    let source: Source
    let lane: KanbanColumn.Lane
    /// 人が決める質問
    var asks: [Ask] = []
    /// 承認や答えを、ペインで待っているセッション
    var blocked: [String] = []

    var id: String {
        switch source {
        case .ticket(let t): t.id
        case .loose(let t): t.id
        case .ask(let a): a.id
        case .pane(let s, _): "pane-\(s)"
        }
    }
    var title: String {
        switch source {
        case .ticket(let t): t.title
        case .loose(let t): t.title
        case .ask(let a): a.question
        case .pane(_, let t): KanbanText.blocked(t.title)
        }
    }
    /// 担当のタスク
    var task: String? {
        switch source {
        case .ticket(let t): t.task
        case .loose(let t): t.id
        case .ask(let a): a.task
        case .pane(_, let t): t.id
        }
    }
    var ticket: TicketView? { if case .ticket(let t) = source { t } else { nil } }
    var movedMs: UInt64? {
        switch source {
        case .ticket(let t): t.movedMs
        case .loose(let t): t.movedMs
        case .ask, .pane: nil
        }
    }
    var steps: [StepView] {
        switch source {
        case .ticket(let t): t.steps ?? []
        case .loose(let t): t.steps
        case .ask, .pane: []
        }
    }
    /// 取りやめたものと、置き換えたものは数えない
    var prs: [PrView] {
        let all = switch source {
        case .ticket(let t): t.prs ?? []
        case .loose(let t): t.prs
        case .ask, .pane: [PrView]()
        }
        return all.filter { $0.state != .cancelled && $0.state != .superseded }
    }

    @MainActor static func all(_ b: Board?, _ model: SessionsModel) -> [KanbanItem] {
        all(b, asks: model.asks.filter(\.onlyHuman), blocked: model.waiting.map(\.id), tasks: model.tasks)
    }

    /// 並びは、本体が返した順(済みだけは、新しいものから)
    static func all(_ b: Board?, asks: [Ask], blocked: [String], tasks: [TaskView]) -> [KanbanItem] {
        guard let b else { return [] }
        var left = asks
        func take(_ mine: (Ask) -> Bool) -> [Ask] {
            defer { left.removeAll(where: mine) }
            return left.filter(mine)
        }
        func stuck(_ task: String?) -> [String] { tasks.first { $0.id == task }?.sessions.filter(blocked.contains) ?? [] }
        func turn(_ a: [Ask], _ s: [String], else lane: KanbanColumn.Lane) -> KanbanColumn.Lane { a.isEmpty && s.isEmpty ? lane : .mine }

        var out = b.tickets.compactMap { t -> KanbanItem? in
            // 書いてない質問は、ほかのチケットを受けていないタスクのときだけ、そのチケットのものとする
            let asks = take { a in a.ticket.map { $0 == t.id } ?? (t.sole == true && a.task != nil && a.task == t.task) }
            let lane: KanbanColumn.Lane
            switch t.state {
            case .candidate: lane = .candidate
            case .todo: lane = .todo
            case .assigned: lane = .doing
            case .done: lane = .done
            // 取りやめたものは、質問が残っていなければ出さない
            case .cancelled: if asks.isEmpty { return nil } else { lane = .mine }
            }
            // 同じ担当がいま何枚も持っていれば、どれのための待ちかは分からない(下で、1枚の札にする)
            let alone = t.state == .assigned && b.tickets.count { $0.state == .assigned && $0.task == t.task } == 1
            let stuck = alone ? stuck(t.task) : []
            return KanbanItem(source: .ticket(t), lane: turn(asks, stuck, else: lane), asks: asks, blocked: stuck)
        }
        out += (b.loose ?? []).map { t in
            let asks = take { $0.ticket == nil && $0.task == t.id }, stuck = t.closed ? [] : stuck(t.id)
            return KanbanItem(source: .loose(t), lane: turn(asks, stuck, else: t.closed ? .done : .doing), asks: asks, blocked: stuck)
        }
        out += left.map { KanbanItem(source: .ask($0), lane: .mine, asks: [$0]) }
        let told = Set(out.flatMap(\.blocked))
        for t in tasks where t.closed != true {
            out += t.sessions.filter { blocked.contains($0) && !told.contains($0) }.map { KanbanItem(source: .pane($0, t), lane: .mine, blocked: [$0]) }
        }
        let done = out.filter { $0.lane == .done }.sorted { ($0.movedMs ?? 0, $1.id) > ($1.movedMs ?? 0, $0.id) }
        return out.filter { $0.lane != .done } + done
    }
}

/// 看板を出しているか。メニューの命令からも触るので、共有の1つを使う
@MainActor
final class KanbanState: ObservableObject {
    static let shared = KanbanState()
    @Published private(set) var isOpen = false
    /// 詳細を出している札
    @Published private(set) var item: String? {
        // 別のものを見たら、取りやめてよいかの確かめは引っ込める(あとで開いたときに、いきなり出ないように)
        didSet { if item != oldValue, BoardState.shared.cancelling != nil { BoardState.shared.cancelling = nil } }
    }
    /// 詳細の中で選んでいるもの(選んでいなければ、いちばん見せたいもの)
    @Published var entry: String?
    /// 定期の作業を出しているか(札の詳細とは、どちらか1つ)と、その中で選んでいるもの
    @Published private(set) var routines = false
    @Published var routine: String?
    /// 畳んだ列の全部を出しているか
    @Published var unfolded = false
    /// TODO を書き足す窓を出しているか
    @Published var writing = false { didSet { if writing { BoardState.shared.keepRepo() } } }
    /// 閉じたあと、列を頭まで送り直す
    let rewind = PassthroughSubject<Void, Never>()
    /// 閉じたあと、まだ姿を戻していない
    private var used = false
    /// 詳細の流れの並び(↑↓ で動く先。描くたびに決まる)
    var entries: [String] = []
    /// いま選ばれて見えているもの
    var shown: String?
    static let duration = 0.12
    static var motion: Animation? {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? nil : .easeOut(duration: duration)
    }
    private var opened = Date()

    /// 上に重ねたもの(ショートカットの一覧など)だけが残らないように、先に閉じる
    func toggle() {
        SwitcherState.closeSearch()
        isOpen ? close() : open()
    }

    /// `item` があれば、その詳細から見せる(閉じるまでは、戻ると看板になる)
    func open(_ item: String? = nil) {
        if !isOpen {
            SwitcherState.closeSearch()
            OverviewState.shared.close()
            AnswerState.shared.close()
            SlidesState.shared.close()
            // 閉じてすぐ開いたときは、まだ戻していない
            reset()
            isOpen = true
            // 隠れたところで選んであった画像を、入れないように
            PicturePick.shared.clear()
            SwitcherState.releaseKeys()
            BoardState.shared.wake()
            opened = Date()
            ViewerLog.write("open", to: "kanban.jsonl", ["detail": item != nil])
        }
        if let item { select(item) }
    }

    /// 看板がキーを受けたら、書き足す欄を出す
    private var writes = false

    /// 看板を開いて、TODO を書き足す欄を出す。看板が載るのと同時に出すと、載った看板が、欄からキーを取ってしまう
    func openWriting() {
        guard isOpen else {
            writes = true
            return open()
        }
        // 欄は列の上のボタンから出るので、詳細を見ていれば、先に列へ戻す
        guard item != nil || routines else { return writing = true }
        escape()
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.duration + 0.1) { [self] in if isOpen, item == nil, !routines { writing = true } }
    }

    /// 看板が載って、キーを受けた
    func landed() {
        guard writes else { return }
        writes = false
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.duration + 0.1) { [self] in if isOpen { writing = true } }
    }

    func close() {
        guard isOpen else { return }
        (isOpen, writing, writes) = (false, false, false)
        PicturePick.shared.clear()
        TaskPageState.shared.watch(nil)
        BoardState.shared.closed()
        ViewerLog.write("close", to: "kanban.jsonl", began: opened, [:])
        Workspace.shared.refocus()
        // 消えきってから、次に開くときの姿(看板の頭)に戻しておく
        used = true
        Task {
            try? await Task.sleep(for: .seconds(Self.duration + 0.1))
            if !isOpen { reset() }
        }
    }

    /// 前に見ていた姿が残っていれば、看板の頭に戻す
    private func reset() {
        guard used else { return }
        used = false
        // 同じ値を入れても描き直しになるので、変わったものだけ
        if item != nil { item = nil }
        if entry != nil { entry = nil }
        if routines { routines = false }
        if routine != nil { routine = nil }
        if unfolded { unfolded = false }
        rewind.send()
    }

    func select(_ id: String) {
        if routines { routines = false }
        guard item != id else { return }
        (item, entry) = (id, nil)
        ViewerLog.write("detail", to: "kanban.jsonl", [:])
    }

    /// 詳細なら看板に、看板なら閉じる
    func escape() {
        if routines {
            routines = false
            // チケットの操作が断られた理由は、看板の見出しに出すので残す
            for r in BoardState.shared.board?.routines ?? [] { BoardState.shared.forget(r.name) }
        } else if item != nil {
            (item, entry) = (nil, nil)
            TaskPageState.shared.watch(nil)
        } else {
            close()
        }
    }

    /// 定期の作業を見せる
    func showRoutines() {
        // 看板の上に、パレットなどが載っていることがある
        SwitcherState.closeSearch()
        open()
        guard !routines else { return }
        // 開くたびに、人が見たほうがよいものから見せる
        routine = nil
        if item != nil { (item, entry) = (nil, nil); TaskPageState.shared.watch(nil) }
        writing = false
        routines = true
        ViewerLog.write("routines", to: "kanban.jsonl", [:])
    }

    /// ⌘⇧T:定期の作業を直に開く。もう出ていれば閉じる
    func toggleRoutines() {
        SwitcherState.closeSearch()
        if isOpen, routines { close() } else { showRoutines() }
    }

    /// 選んでいるもの。選んでいなければ、人が見たほうがよいもの、無ければいちばん上
    func pickedRoutine(_ all: [RoutineCard]) -> RoutineCard? { all.first { $0.name == routine } ?? all.first { $0.trouble != nil } ?? all.first }

    /// 窓の上の題から:そのタスクが、いま受けているチケット(無ければ、最後に受けたもの)の詳細。もう出ていれば閉じる
    func toggle(task: String) {
        SwitcherState.closeSearch()
        let b = BoardState.shared.board
        let mine = (b?.tickets ?? []).filter { $0.task == task }.sorted { $0.movedMs > $1.movedMs }
        let id = (mine.first { $0.state == .assigned } ?? mine.first)?.id ?? b?.loose?.first { $0.id == task }?.id
        if isOpen, item == id { return close() }
        open(id)
    }

    /// `id` の札を、TODO の `target` の場所に置く(無ければ、いちばん下)。候補なら、選んでから置く。ほかの列のものは動かせない
    @discardableResult func drop(_ id: String, on target: String?) -> Bool {
        let b = BoardState.shared, all = b.board?.tickets ?? []
        guard id != target, let t = all.first(where: { $0.id == id }), t.state == .todo || t.state == .candidate else { return false }
        var ids = all.filter { $0.state == .todo }.map(\.id)
        // 下へ動かすときは、置いた先のものが上へずれる
        let to = target.flatMap { ids.firstIndex(of: $0) }
        if target != nil, to == nil { return false }
        ids.removeAll { $0 == id }
        ids.insert(id, at: min(to ?? ids.count, ids.count))
        ViewerLog.write(t.state == .candidate ? "pick" : "order", to: "kanban.jsonl", [:])
        if t.state == .candidate { b.pick(t, into: ids) } else { b.order(ids) }
        return true
    }

    /// TODO の札を、候補に戻す
    @discardableResult func withdraw(_ id: String) -> Bool {
        guard let t = BoardState.shared.board?.tickets.first(where: { $0.id == id && $0.state == .todo }) else { return false }
        ViewerLog.write("unpick", to: "kanban.jsonl", [:])
        BoardState.shared.unpick(t)
        return true
    }

    /// TODO の中で、`step` だけ動かす
    func shift(_ id: String, _ step: Int) {
        let ids = (BoardState.shared.board?.tickets ?? []).filter { $0.state == .todo }.map(\.id)
        guard let at = ids.firstIndex(of: id) else { return }
        drop(id, on: ids[min(max(at + step, 0), ids.count - 1)])
    }

    /// 詳細の流れの中で、前後のものに移る
    func move(_ step: Int) {
        if routines {
            let all = BoardState.shared.board?.routines ?? []
            guard let now = pickedRoutine(all), let at = all.firstIndex(where: { $0.name == now.name }), all.indices.contains(at + step) else { return }
            routine = all[at + step].name
            return
        }
        guard item != nil, let at = entries.firstIndex(where: { $0 == shown }), entries.indices.contains(at + step) else { return }
        entry = entries[at + step]
    }
}

/// 窓に重ねる看板。開くたびに組み立てると、札の多い Mac で 0.1 秒を超えるので、捨てずに隠しておく
struct KanbanOverlay: View {
    let model: SessionsModel
    @ObservedObject private var state = KanbanState.shared

    var body: some View {
        Tucked(shown: state.isOpen, linger: KanbanState.duration + 0.05) { KanbanView(model: model).environment(\.pictureLayer, .kanban) }
            .opacity(state.isOpen ? 1 : 0)
            .animation(KanbanState.motion, value: state.isOpen)
            // 閉じていくあいだは、下のペインを押せる
            .allowsHitTesting(state.isOpen)
    }
}

struct KanbanView: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = KanbanState.shared
    @ObservedObject private var board = BoardState.shared
    @State private var last = Last()
    /// 描くたびに作ると、中身が同じでも変わったと見なされ、下の部品が全部見直される
    private static let links = OpenURLAction { url in
        NoticeText.open(url)
        return .handled
    }

    /// 隠れているあいだは、最後に見せたもののままにする(見えない札を、変わるたびに描き直さないように)。開いたときに、変わった札だけを描き直す
    @MainActor private final class Last {
        private var items: [KanbanItem] = [], ready = false
        /// 見せるものと、最後のままか
        func take(_ open: Bool, _ board: Board?, _ model: SessionsModel) -> (items: [KanbanItem], frozen: Bool) {
            // はじめの1回は、開く前に組み立てておく
            guard open || !ready else { return (items, true) }
            (items, ready) = (KanbanItem.all(board, model), board != nil)
            return (items, false)
        }
    }

    var body: some View {
        let (items, frozen) = last.take(state.isOpen, board.board, model)
        let item = items.first { $0.id == state.item }
        ZStack {
            // 詳細を見ているあいだも、捨てずに隠しておく(戻るときに、組み立て直さない)
            Tucked(shown: item == nil && !state.routines, frozen: frozen) {
                VStack(spacing: 0) {
                    HStack(spacing: 10) {
                        Text(KanbanText.title).font(.title3.bold())
                        if let e = board.errors[BoardState.ordering] ?? items.lazy.compactMap({ board.errors[$0.id] }).first { Text(e).foregroundStyle(.red).lineLimit(1).help(e) }
                        if let e = board.loadError { Text(KanbanText.unread(e)).foregroundStyle(.red).lineLimit(1).help(e) }
                        Spacer(minLength: 0)
                        KanbanRoutineButton()
                        KanbanCloseButton()
                    }
                    .padding(.horizontal, 16).padding(.vertical, 12)
                    Divider()
                    if board.board == nil, board.loadError == nil {
                        ProgressView(KanbanText.reading).frame(maxWidth: .infinity, maxHeight: .infinity)
                    } else {
                        KanbanColumns(items: items, unfolded: state.unfolded).equatable()
                    }
                }
                .environment(\.pictureLayer, .kanban)
            }
            if state.routines { KanbanRoutines() } else if let item { KanbanDetail(model: model, item: item).id(item.id) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(Color(nsColor: .windowBackgroundColor))
        // 隠れているあいだは、キーを受けない
        .background { if state.isOpen { KanbanKeys().frame(width: 0, height: 0) } }
        // 見ていた札が無くなったら(質問だけの札に答えた、など)、看板に戻る
        .onChange(of: state.item != nil && item == nil && board.board != nil) { _, gone in if gone { state.escape() } }
        // すき間を押しても、後ろのペインに届かないように
        .contentShape(Rectangle())
        .onTapGesture {}
        // 欄に書いている途中の esc
        .onExitCommand { state.escape() }
        .environment(\.openURL, Self.links)
    }
}

struct KanbanCloseButton: View {
    var body: some View {
        Button(KanbanText.close, systemImage: "xmark") { KanbanState.shared.close() }.labelStyle(.iconOnly).help("\(KanbanText.close)(⌘⇧J)")
    }
}

/// 5列。狭い窓では、列を細くしすぎずに横に送る
private struct KanbanColumns: View, Equatable {
    let items: [KanbanItem]
    let unfolded: Bool
    private static let gap: CGFloat = 14, narrow: CGFloat = 180
    /// 書き直す時刻の起点。描くたびに `.now` から数え直すと、時刻も毎回変わり、全部の札が描き直される
    private static let start = Date()
    @State private var at = ScrollPosition(edge: .leading)

    nonisolated static func == (a: Self, b: Self) -> Bool { a.items == b.items && a.unfolded == b.unfolded }

    var body: some View {
        GeometryReader { geo in
            let n = CGFloat(KanbanColumn.all.count)
            let width = max(Self.narrow, ((geo.size.width - 2 * 16 - (n - 1) * Self.gap) / n).rounded(.down))
            // 経った時間は、1分ごとに書き直す
            TimelineView(.periodic(from: Self.start, by: 60)) { now in
                ScrollView(.horizontal) {
                    HStack(alignment: .top, spacing: Self.gap) {
                        ForEach(KanbanColumn.all, id: \.lane) { c in
                            KanbanColumnView(column: c, items: items.filter { $0.lane == c.lane }, unfolded: unfolded, now: now.date).frame(width: width)
                        }
                    }
                    .padding(.horizontal, 16).padding(.top, 12)
                    .frame(height: geo.size.height, alignment: .top)
                }
                .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
                .scrollPosition($at)
                .onReceive(KanbanState.shared.rewind) { at.scrollTo(edge: .leading) }
            }
        }
    }
}

private struct KanbanColumnView: View {
    let column: KanbanColumn
    let items: [KanbanItem]
    let unfolded: Bool
    let now: Date
    /// 見張らない(開け閉めなどのたびに、全部の列を見直さないように)
    private let state = KanbanState.shared
    /// 引いている札が上に来ている札(列の余白なら空の文字)
    @State private var over: String?
    @State private var at = ScrollPosition(edge: .top)

    var body: some View {
        let hot = column.lane == .mine && !items.isEmpty
        let shown = unfolded ? items : Array(items.prefix(column.fold ?? items.count)), rest = items.count - shown.count
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text(column.name).font(.headline).foregroundStyle(hot ? AnyShapeStyle(.orange) : AnyShapeStyle(.primary))
                Text("\(items.count)").font(.headline).monospacedDigit().foregroundStyle(.secondary)
                if column.lane == .todo {
                    Spacer(minLength: 0)
                    KanbanWriteButton()
                }
            }
            // 「+」のある列だけ、見出しが下がらないように
            .frame(minHeight: 24)
            .padding(.horizontal, 4)
            if items.isEmpty {
                Text(column.empty).font(.callout).foregroundStyle(.tertiary).frame(maxWidth: .infinity, minHeight: 60)
                    .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(.quaternary, style: StrokeStyle(lineWidth: 1, dash: [4])))
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: column.look == .card ? 8 : 0) {
                        ForEach(shown) { KanbanRow(item: $0, column: column, now: now, over: $over).equatable() }
                        if rest > 0 || (unfolded && items.count > column.fold ?? items.count) {
                            Button(rest > 0 ? KanbanText.more(rest) : KanbanText.less) { state.unfolded.toggle() }.padding(.top, 8)
                        }
                    }
                    .padding(.bottom, 12)
                }
                // いつも出るスクロールバーの分だけ、送れる列の札が細くならないように
                .scrollIndicators(.never)
                .scrollBounceBehavior(.basedOnSize)
                .scrollPosition($at)
                .onReceive(state.rewind) { at.scrollTo(edge: .top) }
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .contentShape(Rectangle())
        .modifier(DropPlace(on: column.lane == .todo || column.lane == .candidate, over: $over) { column.lane == .todo ? state.drop($0, on: nil) : state.withdraw($0) })
        .overlay { if over == "" { RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(.tint.opacity(0.5), lineWidth: 1.5).padding(-6).allowsHitTesting(false) } }
    }

}

/// TODO を書き足すボタン
private struct KanbanWriteButton: View {
    @ObservedObject private var sheet = SheetState.shared
    @ObservedObject private var state = KanbanState.shared
    @ObservedObject private var board = BoardState.shared

    var body: some View {
        Button(KanbanText.write, systemImage: "plus") { state.writing = true }.labelStyle(.iconOnly).help(KanbanText.write)
            .popover(isPresented: $state.writing, arrowEdge: .bottom) {
                TicketForm(repos: board.board?.repos ?? [], close: { state.writing = false }).padding(10).frame(width: 460)
                    // ショートカットの一覧を、外を押して閉じたときに、書きかけまで閉じない
                    .interactiveDismissDisabled(sheet.isOpen)
            }
    }
}

/// 札1枚と、押す・引く・右クリックの受け手。見せるものが同じなら描き直さない(看板は、どこかの1件が変わるたびに、全部の列を見直すので)
private struct KanbanRow: View, Equatable {
    let item: KanbanItem
    let column: KanbanColumn
    /// 今の状態になってからの時間(時刻のまま持つと、毎分ではなく毎回変わる)
    private let time: String?
    /// 引いている札が、この札の上に来ているか
    private let hot: Bool
    @Binding private var over: String?
    /// 見張らない(描くのに要る値は、上に写してある)
    private let state = KanbanState.shared, board = BoardState.shared

    @MainActor init(item: KanbanItem, column: KanbanColumn, now: Date, over: Binding<String?>) {
        (self.item, self.column, _over) = (item, column, over)
        time = column.fields.contains(.time) ? item.movedMs.map { KanbanCard.elapsed($0, now) } : nil
        hot = item.ticket.map { over.wrappedValue == $0.id } ?? false
    }

    nonisolated static func == (a: Self, b: Self) -> Bool {
        a.item == b.item && a.column.lane == b.column.lane && a.time == b.time && a.hot == b.hot
    }

    var body: some View { card(item) }

    /// 候補と TODO の札は、引いて動かせる。Button だと、押したところから引けないので、引ける札だけは押すのを自分で受ける
    /// (引けない札でも自分で受けると、窓が手前に無いときの1回目のクリックが効かない)
    @ViewBuilder private func card(_ i: KanbanItem) -> some View {
        let face = KanbanCard(item: i, column: column, time: time).contentShape(Rectangle())
        if let t = i.ticket, t.state == .todo || t.state == .candidate, i.lane != .mine {
            face.onTapGesture { state.select(i.id) }
                .help(i.title)
                .accessibilityElement(children: .combine).accessibilityAddTraits(.isButton).accessibilityAction { state.select(i.id) }
                .draggable(t.id)
                .modifier(DropPlace(on: t.state == .todo, target: t.id, over: $over) { state.drop($0, on: t.id) })
                .overlay { if hot { RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(.tint, lineWidth: 2) } }
                .contextMenu {
                    if t.state == .candidate {
                        Button(KanbanText.pick) { board.pick(t) }
                    } else {
                        Button(KanbanText.first) { state.shift(t.id, -.max / 2) }
                        Button(KanbanText.up) { state.shift(t.id, -1) }
                        Button(KanbanText.down) { state.shift(t.id, 1) }
                        Button(KanbanText.last) { state.shift(t.id, .max / 2) }
                        Divider()
                        Button(KanbanText.unpick) { state.withdraw(t.id) }
                    }
                    Divider()
                    copy(t)
                }
        } else {
            Button { state.select(i.id) } label: { face }.buttonStyle(.plain).help(i.title)
                .contextMenu { if let t = i.ticket { copy(t) } }
        }
    }

    private func copy(_ t: TicketView) -> some View {
        Button(KanbanText.copyId) {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(t.id, forType: .string)
        }
    }
}

/// 札を置けるところ(`target` は、置く先の札。無ければ、列のすき間)
private struct DropPlace: ViewModifier {
    let on: Bool
    var target: String?
    @Binding var over: String?
    let take: (String) -> Bool

    func body(content: Content) -> some View {
        if on {
            content.dropDestination(for: String.self) { ids, _ in ids.first.map(take) ?? false } isTargeted: { inside in
                if inside { over = target ?? "" } else if over == target ?? "" { over = nil }
            }
        } else {
            content
        }
    }
}

/// 札(か、1行)。載せるものは、列の表(KanbanColumn.all)で決める
private struct KanbanCard: View {
    let item: KanbanItem
    let column: KanbanColumn
    let time: String?

    var body: some View {
        #if DEBUG
        let _ = SelfTest.kanbanCards += 1
        #endif
        switch column.look {
        case .card:
            VStack(alignment: .leading, spacing: 6) {
                Text(item.title).font(.body.weight(.medium)).multilineTextAlignment(.leading).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                let marks = column.fields.contains(.marks) && KanbanMarks.shows(item)
                if marks || time != nil {
                    HStack(spacing: 6) {
                        if marks { KanbanMarks(item: item) }
                        Spacer(minLength: 0)
                        if let time { elapsed(time) }
                    }
                }
            }
            .padding(10).frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Color(nsColor: .quaternarySystemFill)))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(item.lane == .mine ? .orange : .clear, lineWidth: 1.5))
        case .line:
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(item.title).font(.callout).lineLimit(1)
                Spacer(minLength: 0)
                if let time { elapsed(time) }
            }
            .padding(.horizontal, 4).padding(.vertical, 5)
        }
    }

    private func elapsed(_ s: String) -> Text { Text(s).font(.callout).monospacedDigit().foregroundStyle(.secondary) }

    /// `47分`・`3時間`・`2日`
    static func elapsed(_ ms: UInt64, _ now: Date) -> String {
        let m = max(1, Int(now.timeIntervalSince1970 * 1000 - Double(ms)) / 60000)
        return m < 60 ? "\(m)分" : m < 1440 ? "\(m / 60)時間" : "\(m / 1440)日"
    }
}

/// 工程の丸。工程が無ければ PR の印、PR もまだなら「動いている」。担当が最初の頼みを受け取っていなければ、それだけを出す
private struct KanbanMarks: View {
    let item: KanbanItem
    @ObservedObject private var model = SessionsModel.shared

    private var notBegun: Bool {
        guard let lead = model.tasks.first(where: { $0.id == item.task })?.lead else { return false }
        return model.sessions.first { $0.id == lead }?.notBegun ?? false
    }

    static func shows(_ i: KanbanItem) -> Bool { !i.steps.isEmpty || i.ticket?.state == .assigned || { if case .loose = i.source { true } else { false } }() }

    var body: some View {
        let prs = item.prs
        if notBegun {
            Label(SessionView.notBegunText, systemImage: "hourglass").font(.callout).foregroundStyle(.orange).lineLimit(1).help(SessionView.notBegunHelp)
        } else if !item.steps.isEmpty {
            // 工程が多くて細い札に入らなければ、いまのところ(済んだあとは、終わりのもの)と数だけにする
            ViewThatFits(in: .horizontal) {
                StepDots(steps: item.steps)
                HStack(spacing: 4) {
                    if let at = item.steps.firstIndex(where: { $0.state == .current }) ?? item.steps.lastIndex(where: { $0.state != .later }) {
                        StepDots(steps: [item.steps[at]])
                        Text("\(at + 1)/\(item.steps.count)").font(.callout).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
            }
            .help(item.steps.first { $0.state == .current }?.name ?? "")
        } else if prs.contains(where: { $0.state != .notCreated }) {
            HStack(spacing: 5) {
                ForEach(prs, id: \.n) { p in
                    Image(systemName: p.state.look.symbol).foregroundStyle(p.state.look.color).help("\(p.title)(\(p.state.label))").accessibilityLabel("\(KanbanText.pr) \(p.state.label)")
                }
            }
            .font(.callout)
        } else {
            Label(KanbanText.running, systemImage: "circle.dotted").font(.callout).foregroundStyle(.green).lineLimit(1)
        }
        if item.ticket?.mergeWait == true {
            Label(KanbanText.mergeWait, systemImage: "arrow.triangle.merge").font(.callout).foregroundStyle(.secondary).lineLimit(1).help(KanbanText.mergeWaitHelp)
        }
    }
}

/// 工程の丸の並び
struct StepDots: View {
    let steps: [StepView]
    var body: some View {
        HStack(spacing: 3) {
            ForEach(steps, id: \.id) { s in
                let look = TaskProgress.look(s.state)
                Image(systemName: look.symbol)
                    .foregroundStyle(s.state == .later ? AnyShapeStyle(.tertiary) : s.state == .current || s.state == .passed ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                    .fontWeight(s.state == .current ? .bold : .regular)
            }
        }
        .font(.callout).fixedSize()
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(steps.first { $0.state == .current }?.name ?? "")
    }
}

/// 看板を開いているあいだの、キーの受け手
private struct KanbanKeys: NSViewRepresentable {
    func makeNSView(context: Context) -> KeyView { KeyView() }
    func updateNSView(_ v: KeyView, context: Context) {}

    final class KeyView: NSView {
        private var watch: NSKeyValueObservation?
        /// 載っていた窓
        private weak var left: NSWindow?
        override var acceptsFirstResponder: Bool { true }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            watch = nil
            guard let window else {
                // 消えていく動きの終わりに、受け手のまま外れたら、ペインに受け直させる(ほかが受けていれば、奪わない)
                DispatchQueue.main.async { [weak left] in
                    if let left, left.firstResponder === left, !SwitcherState.takesKeys { Workspace.shared.refocus() }
                }
                return
            }
            // 閉じていくあいだに載せ直されても、ペインから受け手を取り返さない
            left = window
            guard KanbanState.shared.isOpen else { return }
            window.makeFirstResponder(self)
            KanbanState.shared.landed()
            // 書いていた欄が消えたときと、Tab で後ろのペインに移ったときは、受け直す(見えないターミナルに字が入らないように)
            watch = window.observe(\.firstResponder) { [weak self] _, _ in
                MainActor.assumeIsolated {
                    DispatchQueue.main.async {
                        guard let self, KanbanState.shared.isOpen, !SwitcherState.searching, let w = self.window else { return }
                        let r = w.firstResponder
                        if r == nil || r === w || r is TerminalNSView || r is FocusSink.SinkView || PaneContent.holds(r) { w.makeFirstResponder(self) }
                    }
                }
            }
        }

        override func keyDown(with event: NSEvent) {
            switch KanbanKey(code: event.keyCode) {
            case .close: KanbanState.shared.escape()
            case .down: KanbanState.shared.move(1)
            case .up: KanbanState.shared.move(-1)
            case nil: break
            }
        }
    }
}

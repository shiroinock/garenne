import AppKit
import GarenneLogic
import SwiftUI

// 切り替えの画面(設計の文書(非公開)の「5. 画面」の「普段は窓口だけ」)。作業の窓には普段ペインだけを出し、
// ほかのセッションは、ここで役から選んで呼び出す(Rex のセッションの切り替えの見た目)。

/// 切り替えの画面を出しているか。メニューの命令からも触るので、共有の1つを使う
@MainActor
final class SwitcherState: ObservableObject {
    static let shared = SwitcherState()
    @Published var isOpen = false
    /// 絞り込みの言葉と、選んでいる行(試しの手順からも読むので、ここに持つ)
    @Published var query = ""
    @Published var selected: String?
    /// 見ているほう。⌘P で開くと、いつもエージェント
    @Published var view = SwitchView.agents
    /// 空いているターミナルの様子(開くたびに調べる)
    @Published var terminals: [String: IdleTerminal] = [:]
    /// まとめて止めるかを聞いているターミナル
    @Published var stopping: [String] = []

    /// 聞いているあいだに使い始めたものは止めないよう、止める直前にもう一度見る
    func stopUnused() {
        let keys = stopping
        stopping = []
        IdleTerminal.look(keys) { now in
            let unused = keys.filter { now[$0]?.unused == true }
            unused.forEach(Workspace.shared.stopDetached)
            ViewerLog.write("stop-unused", to: "switcher.jsonl", ["asked": keys.count, "stopped": unused.count])
        }
    }

    func toggle() { isOpen ? close() : open() }

    /// どの画面の上にも重ねるもの(切り替えの画面・コマンドパレット・ショートカットの一覧)のどれかが、ほかの画面の手前に出ているか
    static var searching: Bool { shared.isOpen || PaletteState.shared.isOpen || SheetState.shared.isOpen }

    static func closeSearch() {
        shared.close()
        PaletteState.shared.close()
        SheetState.shared.close()
    }

    /// 窓に重ねた画面(切り替えの画面・コマンドパレット・ワークスペースの一覧・看板)がキーを受けているか。そのあいだ、ペインは受け手を取らない
    static var takesKeys: Bool { searching || OverviewState.shared.isOpen || KanbanState.shared.isOpen || SlidesState.shared.isOpen || AnswerState.shared.isOpen }

    /// そのターミナルが、重ねた画面の後ろに隠れているか
    static func hides(_ v: NSView) -> Bool {
        guard takesKeys else { return false }
        let front = AnswerState.shared.isOpen && (v.superview as? TerminalContainer)?.front == true
        return !front || searching || OverviewState.shared.isOpen || KanbanState.shared.isOpen || SlidesState.shared.isOpen
    }

    /// ペインからキーの受け手を外す(重ねた画面を開くとき)
    static func releaseKeys() {
        // 重ねた画面(検索欄など)に受け手が移るまでの合間に打った字が、下のターミナルやビューワーに入らないよう、先に外す
        // (アプリが手前に無いあいだは keyWindow が空なので、ターミナルが受け手の窓を探す)
        for w in NSApp.windows where w.firstResponder is TerminalNSView || w.firstResponder is FocusSink.SinkView
            || PaneContent.holds(w.firstResponder) {
            w.makeFirstResponder(nil)
        }
    }

    func open() {
        guard !isOpen else { return }
        PaletteState.shared.close()
        SheetState.shared.close()
        OverviewState.shared.close()
        Overlays.yield()
        view = .agents
        isOpen = true
        IdleTerminal.look(Workspace.shared.detached) { self.terminals = $0 }
        Self.releaseKeys()
    }

    /// ペインを閉じる命令:スマホの口の窓が手前か、コマンドパレットかワークスペースの一覧か看板が開いているあいだは、そちらだけを閉じる(後ろのペインの
    /// シェルを止めないように)
    static func closeOr(_ f: () -> Void) {
        if let w = NSApp.keyWindow, AppDelegate.isSide(w.sheetParent ?? w) {
            // 確かめる札が出ているあいだは、何も閉じない(札は Esc で閉じる)
            if w.sheetParent == nil { w.performClose(nil) }
        } else if SheetState.shared.isOpen { SheetState.shared.close() } else if PaletteState.shared.isOpen { PaletteState.shared.close() } else if AnswerState.shared.isOpen { AnswerState.shared.close() } else if OverviewState.shared.isOpen { OverviewState.shared.close() } else if KanbanState.shared.isOpen { KanbanState.shared.close() } else if SlidesState.shared.isOpen { SlidesState.shared.close() }
        else { command(f) }
    }

    /// 手前のペインを動かす命令(メニュー・ツールバー)。切り替えの画面を閉じてから動く(開いたままだと、キーが
    /// 下のターミナルに移ったのに画面が残るので)。画面の外で起きたこと(裏のシェルが終わった、など)では閉じない
    static func command(_ f: () -> Void) {
        closeSearch()
        KanbanState.shared.close()
        SlidesState.shared.close()
        AnswerState.shared.close()
        OverviewState.shared.leave(f)
    }

    func close() {
        guard isOpen else { return }
        isOpen = false
        // 次に開いたとき、前の絞り込みが残らないように
        query = ""
        // 手前のペインのターミナルに、キーを戻す
        Workspace.shared.refocus()
    }
}

/// 切り替えの画面の、左右に並ぶ2つ
enum SwitchView: String, CaseIterable {
    /// 仕事ごとの木
    case agents = "エージェント"
    /// エージェントがいなくて、どのペインにも出ていないターミナル
    case terminals = "ターミナル"

    /// 左右の隣(端では反対側へ)
    func next(_ step: Int) -> SwitchView {
        let all = Self.allCases, i = all.firstIndex(of: self) ?? 0
        return all[(i + step + all.count) % all.count]
    }
}

/// 切り替えの画面の1行
enum SwitchItem: Identifiable, Equatable {
    case session(SessionView)
    /// デタッチした、エージェントのいないシェル(エージェントがいるものは、その行から戻す)
    case detached(String)

    var id: String {
        switch self {
        case .session(let s): s.id
        case .detached(let key): "#detached-\(key)"
        }
    }

    static func == (a: SwitchItem, b: SwitchItem) -> Bool { a.id == b.id }
}

/// 切り替えの画面の木の1行
struct TreeRow: Identifiable {
    enum Kind {
        /// 組の見出し(窓口・タスクの外)
        case header(String)
        case task(TaskView)
        case item(SwitchItem)
        /// セッションの中で動いている副エージェント(選べない)
        case sub(Subagent, of: String)
        /// もう1つのタスクの下に出ているリード(同じ行を2度出すと、選んでいる行が決まらないので、選べない)
        case shared(task: String, with: String)
    }

    let kind: Kind
    /// 字下げの深さ
    let depth: Int

    var id: String {
        switch kind {
        case .header(let t): "#header-\(t)"
        case .task(let t): "#task-\(t.id)"
        case .item(let i): i.id
        case .sub(let a, let session): "#sub-\(session)-\(a.id)"
        case .shared(let task, _): "#shared-\(task)"
        }
    }

    var item: SwitchItem? { if case .item(let i) = kind { i } else { nil } }
}

/// 窓口 → タスク(子のタスクは親の下)→ その中のセッション、の木。タスクに入っていないものは、最後にまとめる
enum SwitchTree {
    static let roles: [Role?] = [.desk, .lead, .implement, .review, nil]

    /// 絞り込みの言葉(空白で区切った語をすべて含むもの)に合う行だけで作る。タスクの題と ID は、その中のセッションの
    /// 言葉としても数える
    @MainActor static func make(_ sessions: [SessionView], tasks: [TaskView], query: String) -> [TreeRow] {
        let ws = Workspace.shared
        let words = query.lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
        func hits(_ text: String) -> Bool { words.allSatisfy { text.lowercased().contains($0) } }
        func hits(_ s: SessionView, _ t: TaskView? = nil) -> Bool {
            hits([ws.detachedShell(of: s) == nil ? "" : "デタッチ中 detached", t.map { "\($0.title) \($0.id)" } ?? "",
                  s.id, s.agent.rawValue, s.cwd, s.shownRole?.rawValue ?? "none", s.shownRole.map(RoleName.label) ?? "役なし",
                  (s.subagents ?? []).map { "\($0.title) \($0.kind)" }.joined(separator: " ")].joined(separator: " "))
        }
        /// 動いているものを先に、役の順に並べる(同じなら元の順)
        func sorted(_ list: [SessionView]) -> [SessionView] {
            list.enumerated().sorted { a, b in
                func key(_ x: (offset: Int, element: SessionView)) -> (Int, Int, Int) {
                    (x.element.isEnded ? 1 : 0, roles.firstIndex(of: x.element.shownRole) ?? roles.count, x.offset)
                }
                return key(a) < key(b)
            }.map(\.element)
        }

        /// セッションの行と、その下で動いている副エージェント
        func row(_ s: SessionView, _ depth: Int) -> [TreeRow] {
            [TreeRow(kind: .item(.session(s)), depth: depth)] + subs(s, depth + 1)
        }

        var rows: [TreeRow] = []
        let desks = sessions.filter { $0.role == .desk }
        let shownDesks = desks.filter { hits($0) }
        if !shownDesks.isEmpty {
            rows.append(TreeRow(kind: .header("メインエージェント"), depth: 0))
            rows += shownDesks.flatMap { row($0, 0) }
        }

        let open = tasks.filter { t in !(t.closed ?? false) }
        let openIDs = Set(open.map(\.id))
        // セッションごとの、終わったタスク(その題でも探せるように)
        let done = Dictionary(tasks.filter { $0.closed ?? false }.flatMap { t in t.sessions.map { ($0, t) } }, uniquingKeysWith: { $1 })
        /// 終わったタスクの題で当たったか(開いているタスクの題で当たれば、そちらで出す)
        func byDone(_ s: SessionView) -> Bool {
            hits(s, done[s.id]) && !open.contains { $0.sessions.contains(s.id) && hits(s, $0) }
        }
        var placed = Set(desks.map(\.id))
        func add(_ t: TaskView, _ depth: Int) -> [TreeRow] {
            // 絞り込みに当たらなかったものは出したと数えない(もう1つのタスクの題で当たれば、そちらの下に出す)
            let mine = sessions.filter { t.sessions.contains($0.id) && !placed.contains($0.id) && (hits($0, t) || byDone($0)) }
            // リードが、もう1つのタスクも持っていて、先にそちらの下に出した
            let other = t.lead.flatMap { l in placed.contains(l) ? open.first { $0.id != t.id && $0.lead == l } : nil }
            placed.formUnion(mine.map(\.id))
            var out = sorted(mine).flatMap { row($0, depth + 1) }
            for c in open where c.parent == t.id { out += add(c, depth + 1) }
            // セッションがいないタスクも、題が合えば出す(リードがいないと気付けるように)
            guard !out.isEmpty || hits("\(t.title) \(t.id)") else { return [] }
            if let other { out.insert(TreeRow(kind: .shared(task: t.id, with: other.title), depth: depth + 1), at: 0) }
            return [TreeRow(kind: .task(t), depth: depth)] + out
        }
        // 親がもう終わっているタスクは、いちばん上に出す
        for t in open where !(t.parent.map(openIDs.contains) ?? false) { rows += add(t, 0) }

        // 片付いたタスクの、終わったセッションは、探したときだけ出す(済んでいない知らせが残るものは出す)
        // 開いているタスクのものは、絞り込みに当たらなくても、外にいるとは見せない
        let inside = placed.union(open.flatMap(\.sessions))
        let rest = sessions.filter {
            !inside.contains($0.id) && hits($0, done[$0.id]) && !(words.isEmpty && done[$0.id] != nil && $0.isEnded && $0.unread == 0)
        }
        if !rest.isEmpty {
            rows.append(TreeRow(kind: .header("タスクの外"), depth: 0))
            rows += sorted(rest).flatMap { row($0, 0) }
        }
        return rows
    }

    /// 空いているターミナル(最後に使ったものから)。エージェントがいるものは、エージェントのほうに出る
    @MainActor static func terminals(_ sessions: [SessionView], detached: [String], infos: [String: IdleTerminal], query: String) -> [TreeRow] {
        let agents = Set(sessions.filter(\.isPane).map(\.pty))
        let words = query.lowercased().split(whereSeparator: \.isWhitespace).map(String.init)
        return detached.filter { k in !(Launch.shellPty(k).map(agents.contains) ?? false) }
            .filter { k in
                let text = "シェル shell デタッチ中 detached \(k) \(infos[k]?.folder ?? "") \(infos[k]?.running ?? "")".lowercased()
                return words.allSatisfy(text.contains)
            }
            .sorted { (infos[$0]?.used ?? .distantPast) > (infos[$1]?.used ?? .distantPast) }
            .map { TreeRow(kind: .item(.detached($0)), depth: 0) }
    }

    /// 副エージェントの行。副エージェントが立てたものは、その下に1段下げる(立てたものがもう終わっていれば、いちばん上に出す)
    static func subs(_ s: SessionView, _ depth: Int) -> [TreeRow] {
        let all = s.subagents ?? []
        let ids = Set(all.map(\.id))
        var seen = Set<String>()
        func add(_ a: Subagent, _ depth: Int) -> [TreeRow] {
            guard seen.insert(a.id).inserted else { return [] }
            return [TreeRow(kind: .sub(a, of: s.id), depth: depth)] + all.filter { $0.parent == a.id }.flatMap { add($0, depth + 1) }
        }
        return all.filter { !($0.parent.map(ids.contains) ?? false) }.flatMap { add($0, depth) }
    }
}

/// 窓の上に重ねる、切り替えの画面
struct SwitcherOverlay: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = SwitcherState.shared
    @ObservedObject private var ws = Workspace.shared

    @ViewBuilder var body: some View {
        if state.isOpen {
            let agents = SwitchTree.make(model.sessions, tasks: model.tasks, query: state.query)
            let terminals = SwitchTree.terminals(model.sessions, detached: ws.detached, infos: state.terminals, query: state.query)
            let tree = state.view == .agents ? agents : terminals
            let flat = tree.compactMap(\.item)
            // セッションのいないタスクだけが当たったときも、その行を出す
            PickerOverlay(query: $state.query, selected: $state.selected, ids: flat.map(\.id), isEmpty: tree.isEmpty,
                          // 副エージェントの行が増えた・減った・高さが変わったときも、下の行が動く
                          layout: tree.map { r in if case .sub(let a, _) = r.kind { "\(r.id)\(a.doing == nil ? "" : "+")" } else { r.id } },
                          placeholder: state.view == .agents ? "セッションを探す(タスク・ID・役・エージェント・場所)" : "ターミナルを探す(場所・動いているもの)",
                          hint: state.view == .agents ? "↑↓ で選ぶ · ⏎ で出す · esc で閉じる · 右クリックで役を付ける"
                              : "↑↓ で選ぶ · ⏎ でペインに戻す · esc で閉じる · 右クリックで止める",
                          initial: {
                              // 選びは、絞り込みの無い一覧から決める(この回の描き方は、前の絞り込みのまま作られていることがある)
                              state.query = ""
                              ws.pruneDetached()
                              return initialSelection(SwitchTree.make(model.sessions, tasks: model.tasks, query: "").compactMap(\.item))
                          },
                          onSubmit: { id in pick(flat.first { $0.id == id }) },
                          onCancel: { state.close() },
                          onSide: { state.view = state.view.next($0) },
                          header: {
                              // 件数は、打った文字に当たったもの(もう片方に当たりがあると分かるように)
                              HStack(spacing: 8) {
                                  Picker("見るもの", selection: $state.view) {
                                      Text("\(SwitchView.agents.rawValue) \(agents.compactMap(\.item).count)").tag(SwitchView.agents)
                                      Text("\(SwitchView.terminals.rawValue) \(terminals.count)").tag(SwitchView.terminals)
                                  }
                                  .pickerStyle(.segmented).labelsHidden()
                                  Text("tab で移る").font(.caption).foregroundStyle(.secondary).fixedSize()
                              }
                              .padding(.horizontal, 16).padding(.bottom, 12)
                          }, footer: {
                              if state.view == .terminals {
                                  // 絞り込みに関わらず、使っていないものの全部
                                  let unused = SwitchTree.terminals(model.sessions, detached: ws.detached, infos: state.terminals, query: "")
                                      .compactMap { r in if case .detached(let k) = r.item { k } else { nil } }.filter { state.terminals[$0]?.unused == true }
                                  Button("使っていないものをまとめて止める…(\(unused.count))") { state.stopping = unused }
                                      .disabled(unused.isEmpty)
                                      .help("何も動いていないターミナルの一覧を見せてから止める")
                              }
                          }) { rows(tree, $0) }
        }
    }

    /// 止めるものの一覧(場所と、最後に使った時刻)。多ければ、残りは数だけ
    static func list(_ keys: [String], _ infos: [String: IdleTerminal]) -> String {
        let most = 15
        let lines = keys.prefix(most).map { k in
            (infos[k]?.folder ?? "シェル \(k)") + (infos[k]?.used.map { "(\($0.formatted(.relative(presentation: .named))))" } ?? "")
        }
        return (lines + (keys.count > most ? ["ほか \(keys.count - most) 個"] : [])).joined(separator: "\n")
    }

    private func rows(_ tree: [TreeRow], _ pointer: PickerPointer) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            ForEach(tree) { r in
                Group {
                    switch r.kind {
                    case .header(let title):
                        Text(title).font(.caption.bold()).foregroundStyle(.secondary)
                            .padding(.horizontal, 10).padding(.top, 8).padding(.bottom, 2)
                    case .task(let t):
                        TaskRow(task: t, asks: model.asks.filter { $0.task == t.id },
                                leadRuns: model.leadRuns(t))
                            .padding(.horizontal, 10).padding(.top, 8).padding(.bottom, 2)
                    case .item(let item):
                        row(item, pointer)
                    case .sub(let a, _):
                        SubagentRow(agent: a).padding(.horizontal, 10).padding(.vertical, 2)
                    case .shared(_, let title):
                        Text("タスクリードは「\(title)」と同じ").font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            .padding(.horizontal, 10).padding(.vertical, 2)
                    }
                }
                .padding(.leading, CGFloat(r.depth) * 18)
                // どのタスクの中かが分かるように、深さごとに縦の線を引く
                .overlay(alignment: .leading) {
                    HStack(spacing: 17) {
                        ForEach(0..<r.depth, id: \.self) { _ in Rectangle().fill(.quaternary).frame(width: 1) }
                    }
                    .padding(.leading, 16)
                }
            }
        }
        .padding(8)
    }

    private func row(_ item: SwitchItem, _ pointer: PickerPointer) -> some View {
        Group {
            switch item {
            case .session(let s):
                HStack {
                    SessionRow(session: s, name: model.name(of: s.id)).opacity(s.isEnded ? 0.5 : 1)
                    if isCurrent(item) { Text("出ている").font(.caption).foregroundStyle(.secondary) }
                    if ws.detachedShell(of: s) != nil {
                        Text("デタッチ中").font(.caption).foregroundStyle(.secondary)
                    }
                }
                .contextMenu { SessionMenu(model: model, session: s) }
            case .detached(let key):
                let t = state.terminals[key]
                HStack {
                    Image(systemName: "terminal").frame(width: 16)
                    VStack(alignment: .leading, spacing: 1) {
                        // 場所が分かるまでと、分からないときは、キーで見分ける
                        Text(t?.folder ?? "シェル \(key)").lineLimit(1).truncationMode(.middle)
                        if let r = t?.running { Text(r).font(.subheadline).foregroundStyle(.secondary).lineLimit(1) }
                    }
                    Spacer()
                    if let used = t?.used {
                        Text(used, format: .relative(presentation: .named)).font(.caption).foregroundStyle(.secondary).fixedSize()
                    }
                }
                .padding(.vertical, 4)
                .contextMenu { Button("シェルを止める") { StopAsk.shared.detached(key) } }
            }
        }
        .pickerRow(id: item.id, selected: $state.selected, pointer: pointer) { pick(item) }
    }

    /// 手前のペインに出ているか
    private func isCurrent(_ item: SwitchItem) -> Bool {
        switch (item, ws.focusedPane?.content) {
        case (.session(let s), .session(let id)): s.id == id
        // シェルのペインで立てたエージェントは、そのシェルのペインが手前なら出ている
        case (.session(let s), .shell(let key)): s.isPane && Launch.shellPty(key) == s.pty
        default: false
        }
    }

    /// 開いたときに選んでおく行:手前に出ていない、いちばん上のもの(すぐ ⏎ で行き来できるように)
    private func initialSelection(_ flat: [SwitchItem]) -> String? {
        (flat.first { !isCurrent($0) } ?? flat.first)?.id
    }

    private func pick(_ item: SwitchItem?) {
        guard let item else { return }
        // どちらから開いたか(何を開いたかの中身は残さない)
        ViewerLog.write("open", to: "switcher.jsonl", ["view": state.view == .agents ? "agents" : "terminals", "filtered": !state.query.isEmpty])
        state.close()
        AnswerState.shared.close()
        switch item {
        case .session(let s): model.show(s)
        case .detached(let key): ws.attach(key)
        }
    }
}

/// 木の、副エージェントの行:題・種類と、立ってからの時間。選べない(ペインに出せる画面を持たないので)
struct SubagentRow: View {
    let agent: Subagent

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: agent.waiting ?? false ? "hourglass" : "bolt.fill")
                .foregroundStyle(.secondary).frame(width: 16)
            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(agent.title.isEmpty ? agent.kind : agent.title).lineLimit(1)
                    if !agent.title.isEmpty { Text(agent.kind).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                }
                if let doing = agent.doing {
                    Text(doing).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                }
            }
            Spacer()
            Text(Date(timeIntervalSince1970: Double(agent.startedMs) / 1000), style: .timer)
                .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                .multilineTextAlignment(.trailing).fixedSize()
        }
        .help(agent.waiting ?? false ? "副エージェント。裏の仕事か通知を待っている" : "動いている副エージェント")
    }
}

/// 木の、タスクの行:題と、その下に工程の並び(FlowStrip.swift)。選べない(移る先は、下のセッション)
struct TaskRow: View {
    @ObservedObject private var model = SessionsModel.shared
    let task: TaskView
    let asks: [Ask]
    let leadRuns: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Image(systemName: "checklist").foregroundStyle(.secondary)
                    Text(task.title).font(.callout.bold()).lineLimit(1)
                    Spacer()
                }
                .help("\(task.title)(\(task.id))")
                if let p = task.paused {
                    Label(model.resuming.contains(task.id) ? "始めている…" : StopLead.mark(reason: p.reason), systemImage: "pause.circle")
                        .font(.caption).foregroundStyle(.secondary).lineLimit(2).padding(.leading, 22)
                        .help(Date(timeIntervalSince1970: Double(p.atMs) / 1000).formatted(date: .abbreviated, time: .shortened) + " に中断した" + (p.reason.map { "\n\($0)" } ?? ""))
                }
            }
            .contentShape(Rectangle())
            .contextMenu {
                if task.paused != nil { Button(StopLead.resume) { model.resume(task: task.id) }.disabled(model.resuming.contains(task.id)) }
                if model.hasRest(task) { Button(StopLead.stopRest) { Task { _ = await model.pause([task.id], reason: nil) } }.disabled(model.resuming.contains(task.id)) }
                Button("ID をコピー") { copyID(task.id) }
            }
            if task.flow != nil || task.prs != nil || !asks.isEmpty {
                TaskProgress(task: task, asks: asks, leadRuns: leadRuns).padding(.leading, 22)
            }
        }
    }
}

/// ID をクリップボードに置く(CLI に渡すときのため)
@MainActor private func copyID(_ id: String) {
    NSPasteboard.general.clearContents()
    NSPasteboard.general.setString(id, forType: .string)
}

/// セッションの右クリックのメニュー
struct SessionMenu: View {
    @ObservedObject var model: SessionsModel
    let session: SessionView

    var body: some View {
        let s = session
        // 動いているものにだけ付ける(本体も、持ち手で動いていないものは断る)
        if !s.isStopped && s.state == "running" {
            Menu("役") {
                ForEach(RoleName.assignable, id: \.self) { r in
                    Button(RoleName.label(r)) { model.setRole(s.id, r) }.disabled(s.role == r)
                }
                // レビューは読むだけの設定で立て直してから付けるので、画面からはまだ付けられない(CLI の --relaunch で頼む)
                Button(RoleName.label(.review)) {}.disabled(true)
                if s.role != nil {
                    Divider()
                    Button("外す") { model.setRole(s.id, nil) }
                }
            }
        }
        // シェルのペインのエージェントは、本体からは止めない(出ているペインを、シェルごと止めて閉じる)
        if s.isPane, let pane = Workspace.shared.pane(ofShell: s.pty) {
            Button("シェルごと止めて閉じる") { StopAsk.shared.pane(pane) }
        }
        if !s.isPane { Button("止める") { PauseAsk.shared.stop(s) { model.stop(s.id) } } }
        // デタッチしたものは、止めるペインが無いので、ここからシェルごと止める
        if let key = Workspace.shared.detachedShell(of: s) {
            Button("シェルごと止める") { StopAsk.shared.detached(key) }
        }
        // シェルのペインのエージェントは、終わりを本体に知らせられなかったとき止まった印が付かないので、
        // 持ち手で動いていなければ外せるようにする
        // (シェルが動いていれば running と出るので、様子によらず外せるようにする)
        if (s.isStopped && s.state != "running") || s.isPane {
            // 済ませるエージェントがもういないので、人が画面の一覧から外す(記録は残る)
            Button("一覧から外す") { model.hide(s.id) }
        }
        Divider()
        Button("ID をコピー") { copyID(s.id) }
    }
}

/// ワークスペースの名前を変える札(ツールバーのメニューと、コマンドパレットから出す)
@MainActor
final class RenameSpace: ObservableObject {
    static let shared = RenameSpace()
    @Published var isOpen = false
    @Published var draft = ""

    func begin() { (draft, isOpen) = (Workspace.shared.space.name, true) }
}

/// 中のものを止めて閉じる前に、止めるものの一覧を見せる札
@MainActor
final class StopAsk: ObservableObject {
    static let shared = StopAsk()
    @Published var isOpen = false
    private(set) var title = "", lines: [String] = []
    /// return で止めてよいか(ペイン1つだけのとき)
    private(set) var quick = false
    var message: String {
        switch lines.count {
        case 0: "止めるものは無い"
        case 1: lines[0] + " が止まります"
        default: "次の \(lines.count) 個が止まります\n" + lines.joined(separator: "\n")
        }
    }
    /// 見せたペインと、ワークスペースごとなら、その ID
    private var panes: [UUID] = [], space: UUID?
    /// 見せた、デタッチしたシェル
    private var shell: String?
    /// 止めるボタン
    var button: String { shell == nil ? "止めて閉じる" : "止める" }

    /// 手前のペイン(⌘⇧W)。シェルが待っているだけと分かったときと、止めるものが無いときは、聞かずに閉じる
    func pane() { if let p = Workspace.shared.focusedPane { pane(p.id) } }

    /// 切り替えの画面の右クリックから、デタッチしたシェル
    func detached(_ key: String) {
        if let s = agent(key), PauseAsk.shared.asks(s, after: { [self] in stopShell(of: s) }, stop: { Workspace.shared.stopDetached(key) }) { return }
        look([Pane(content: .shell(key))]) { [self] lines, idle in
            if idle { return Workspace.shared.stopDetached(key) }
            (title, self.lines, quick, panes, space, shell) = ("シェルごと止める", lines, true, [], nil, key)
            isOpen = true
        }
    }

    func pane(_ id: UUID) {
        let ws = Workspace.shared
        guard let p = ws.spaces.flatMap(\.root.panes).first(where: { $0.id == id }) else { return }
        let inside: SessionView? = switch p.content {
        case .session(let id): SessionsModel.shared.sessions.first { $0.id == id }
        case .shell(let key): agent(key)
        case .viewer, .ask: nil
        }
        // 中断すると、サーバーが始めたものはもう止まっているので、ペインを閉じるだけにする(もう一度止めると、出したわけも消える)。
        // シェルの中のものはサーバーが止めないので、シェルごと止める
        if let s = inside, PauseAsk.shared.asks(s, after: { [self] in s.isPane ? stopShell(of: s) : ws.close(pane: p.id) }, stop: { ws.stopPane(p.id) }) { return }
        look([p]) { [self] lines, idle in
            if lines.isEmpty || idle { return ws.stopPane(p.id) }
            (title, self.lines, quick, panes, space, shell) = ("中のものを止めて、ペインを閉じる", lines, true, [p.id], nil, nil)
            isOpen = true
        }
    }

    /// いまのワークスペース。いつも聞く
    func askSpace() {
        let s = Workspace.shared.space
        guard Workspace.shared.spaces.count > 1 else { return }
        look(s.root.panes) { [self] lines, _ in
            (title, self.lines, quick) = ("「\(s.name)」の中のものを止めて閉じる", lines, false)
            (panes, space, shell) = (s.root.panes.map(\.id), s.id, nil)
            isOpen = true
        }
    }

    func run() {
        let ws = Workspace.shared
        if let shell { return ws.stopDetached(shell) }
        guard let space else { return panes.forEach(ws.stopPane) }
        guard let s = ws.spaces.first(where: { $0.id == space }) else { return }
        // 見せたあとにペインが変わっていたら、止めずに、見せ直す
        guard s.root.panes.map(\.id) == panes else {
            if ws.current == space { DispatchQueue.main.async { MainActor.assumeIsolated { self.askSpace() } } }
            return
        }
        ws.stopSpace(space)
    }

    /// シェルの中で動いているエージェント(一覧から外したものも。シェルを止めれば止まるので)
    private func agent(_ key: String) -> SessionView? {
        SessionsModel.shared.all.first { $0.isPane && !$0.isEnded && $0.pty == Launch.shellPty(key) }
    }

    /// 聞いたタスクリードのシェルを止める。中断を待つあいだに、終わって別のものが始まっていれば止めない。デタッチしたり、戻したり
    /// していることもあるので、いまある所で止める
    private func stopShell(of s: SessionView) {
        let ws = Workspace.shared
        guard SessionsModel.shared.all.contains(where: { $0.id == s.id && $0.startedMs == s.startedMs && !$0.isEnded }) else { return }
        if let pane = ws.pane(ofShell: s.pty) { ws.stopPane(pane) } else if let key = ws.detachedShell(of: s) { ws.stopDetached(key) }
    }

    /// 止まるものの行と、シェルが待っているだけか(確かめられなければ false)
    private func look(_ list: [Pane], _ answer: @escaping @MainActor ([String], Bool) -> Void) {
        let keys = list.compactMap { p in if case .shell(let k) = p.content { k } else { nil } }
        IdleTerminal.look(keys) { infos in
            let m = SessionsModel.shared
            let lines = list.compactMap { p -> String? in
                switch p.content {
                case .session(let id): return m.sessions.contains { $0.id == id && !$0.isEnded } ? m.fullName(of: id) : nil
                case .shell(let k):
                    // エージェントがいれば、その名前で示す
                    if let s = m.sessions.first(where: { $0.isPane && !$0.isEnded && $0.pty == Launch.shellPty(k) }) { return m.fullName(of: s.id) }
                    return "\(infos[k]?.running.map { String($0.prefix(60)) } ?? "シェル")(\(infos[k]?.folder ?? k))"
                case .viewer, .ask: return nil
                }
            }
            answer(lines, keys.count == lines.count && keys.allSatisfy { infos[$0]?.unused == true })
        }
    }
}

/// タスクリードを止めるときに、タスクを中断するかを聞く
@MainActor
final class PauseAsk: ObservableObject {
    static let shared = PauseAsk()
    @Published var isOpen = false
    @Published var reason = ""
    private(set) var ask: StopLead?
    /// 止めるだけのときの操作と、中断できたあとの操作
    private var stop: () -> Void = {}, after: () -> Void = {}
    /// 中断できなかったときの、書いたわけ
    private var failed: (tasks: [String], reason: String)?

    /// 右クリックの「止める」。聞くことが無ければ、そのまま止める
    func stop(_ s: SessionView, _ stop: @escaping () -> Void) {
        if !asks(s, after: {}, stop: stop) { stop() }
    }

    /// 中断するかを聞く。聞くことが無ければ、何もせずに false
    func asks(_ s: SessionView, after: @escaping () -> Void, stop: @escaping () -> Void) -> Bool {
        guard let a = SessionsModel.shared.pausing(s) else { return false }
        // 前に中断できなかったときは、書いたわけを残す
        (ask, self.stop, self.after, reason) = (a, stop, after, failed.map { Set($0.tasks).isDisjoint(with: a.ids) ? "" : $0.reason } ?? "")
        isOpen = true
        return true
    }

    func pause() {
        guard let ask else { return }
        let (written, after) = (reason, after)
        Task {
            let ok = await SessionsModel.shared.pause(ask.ids, reason: StopLead.line(written))
            failed = ok ? nil : (ask.ids, written)
            if ok { after() }
        }
    }

    func stopOnly() { stop() }
}

/// ツールバーのワークスペースのメニュー:切り替え・新しく作る・名前を変える・閉じる
struct WorkspaceMenu: View {
    @ObservedObject private var ws = Workspace.shared
    @ObservedObject private var rename = RenameSpace.shared
    @ObservedObject private var stop = StopAsk.shared

    var body: some View {
        Menu {
            ForEach(ws.spaces) { s in
                Button {
                    SwitcherState.command { ws.switchTo(s.id) }
                } label: {
                    if s.id == ws.current { Label(s.name, systemImage: "checkmark") } else { Text(s.name) }
                }
            }
            Divider()
            Button("新しいワークスペース") { SwitcherState.command { ws.newSpace() } }
            Button("名前を変える…") { SwitcherState.command { rename.begin() } }
            if ws.spaces.count > 1 {
                Button("閉じる") { SwitcherState.command { ws.closeSpaceKeeping(ws.current) } }
                Button("中のものを止めて閉じる…") { SwitcherState.command { stop.askSpace() } }
            }
        } label: {
            // 長い名前は切る(ツールバーが足りなくなると、macOS がほかのボタンを隠すので)
            Label(ws.space.name.count > 10 ? ws.space.name.prefix(9) + "…" : ws.space.name, systemImage: "square.split.2x1")
                .labelStyle(.titleAndIcon)
        }
        .help("ワークスペース")
    }
}

/// ワークスペースの名前と、止めるときの札。ツールバーの項目に付けると、狭い窓で「>>」に畳まれたときに出ない。切り替えの画面に付けると、
/// 札を出したまま画面を閉じたときに札ごと消え、AppKit の中で落ちることがある。どちらも、いつもある窓の中身に付け、値を書き換えて消さない
struct WorkspaceAlerts: View {
    @ObservedObject private var rename = RenameSpace.shared
    @ObservedObject private var stop = StopAsk.shared
    @ObservedObject private var switcher = SwitcherState.shared
    @ObservedObject private var pause = PauseAsk.shared

    var body: some View {
        let ws = Workspace.shared
        Color.clear
        .alert(StopLead.title, isPresented: $pause.isOpen) {
            TextField(StopLead.reason, text: $pause.reason)
            Button(StopLead.pause) { pause.pause() }.keyboardShortcut(.defaultAction)
            Button(StopLead.stopOnly, role: .destructive) { pause.stopOnly() }
            Button(StopLead.cancel, role: .cancel) {}
        } message: {
            Text(pause.ask?.message ?? "")
        }
        .alert("使っていないターミナルを \(switcher.stopping.count) 個止める", isPresented: Binding(get: { !switcher.stopping.isEmpty }, set: { if !$0 { switcher.stopping = [] } })) {
            Button("止める", role: .destructive) { switcher.stopUnused() }
            Button("やめる", role: .cancel) {}
        } message: {
            Text(SwitcherOverlay.list(switcher.stopping, switcher.terminals))
        }
        .alert("ワークスペースの名前", isPresented: $rename.isOpen) {
            TextField("名前", text: $rename.draft)
            Button("変える") { ws.rename(ws.current, rename.draft) }
            Button("やめる", role: .cancel) {}
        }
        .alert(stop.title, isPresented: $stop.isOpen) {
            Button(stop.button, role: .destructive) { stop.run() }.keyboardShortcut(stop.quick ? .defaultAction : nil)
            Button("やめる", role: .cancel) {}
        } message: {
            Text(stop.message)
        }
    }
}

/// ツールバーの、切り替えの画面を出すボタン
struct SwitcherButton: View {
    var body: some View {
        Button {
            SwitcherState.shared.toggle()
        } label: {
            Label("切り替える", systemImage: "rectangle.stack")
        }
        .help("セッションを切り替える(⌘P)")
    }
}

/// 切り替えの画面の検索欄(AppKit の NSTextField)。窓に載ったらすぐ受け手を取る(SwiftUI のフォーカスは移る時機が
/// 定まらず、開いた直後に打った字が落ちるので)。↑↓・⏎・esc は欄の命令として受ける(IME で組み立て中のキーは、
/// AppKit が先に IME に回すので、候補を選ぶ・組み立てをやめるのに使える)
struct SearchField: NSViewRepresentable {
    @Binding var text: String
    let placeholder: String
    let onMove: (Int) -> Void
    let onSubmit: () -> Void
    let onCancel: () -> Void
    var onSide: ((Int) -> Void)?
    var font = NSFont.preferredFont(forTextStyle: .title3)
    /// 窓に載ったら受け手を取るか(ペインの検索の欄は、載せた側が移す)
    var takes = true

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeNSView(context: Context) -> Field {
        let f = Field()
        f.isBordered = false
        f.drawsBackground = false
        f.focusRingType = .none
        f.font = font
        f.takes = takes
        f.hint = placeholder
        f.delegate = context.coordinator
        f.stringValue = text
        context.coordinator.seen = text
        return f
    }

    func updateNSView(_ f: Field, context: Context) {
        context.coordinator.parent = self
        if f.hint != placeholder { f.hint = placeholder }
        // 外から変えられたときだけ入れる(欄の字と比べて入れると、変換の途中で遅れて届いた描き直しが、変換を終わらせる)
        if context.coordinator.seen != text {
            context.coordinator.seen = text
            f.stringValue = text
        }
    }

    final class Field: NSTextField {
        var takes = true

        /// 欄の案内。狭ければ「…」で切る(欄そのものを切る設定にすると、長く打った字が送られなくなる)
        var hint = "" {
            didSet {
                let style = NSMutableParagraphStyle()
                style.lineBreakMode = .byTruncatingTail
                placeholderAttributedString = NSAttributedString(string: hint, attributes: [
                    .font: font ?? .systemFont(ofSize: NSFont.systemFontSize), .foregroundColor: NSColor.placeholderTextColor, .paragraphStyle: style])
            }
        }

        /// 打ってある字(変換中のものも)。stringValue を読むと、AppKit が変換を終わらせてしまうので、打っているところから直に読む
        var typed: String { currentEditor()?.string ?? stringValue }
        private var watching: NSObjectProtocol?

        func report() { (delegate as? Coordinator)?.typed(self) }

        deinit { watching.map(NotificationCenter.default.removeObserver) }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            watching.map(NotificationCenter.default.removeObserver)
            watching = nil
            guard window != nil else { return }
            // 変換中の字は、確定するまで controlTextDidChange に来ないことがあるので、打っているところの中身を直に見る。
            // 編集は途中でいったん終わって続くことがあるので、窓に載っているあいだ見続ける
            watching = NotificationCenter.default.addObserver(forName: NSTextStorage.didProcessEditingNotification, object: nil, queue: nil) { [weak self] n in
                let from = (n.object as AnyObject?).map(ObjectIdentifier.init)
                MainActor.assumeIsolated {
                    guard let self, let mine = (self.currentEditor() as? NSTextView)?.textStorage, from == ObjectIdentifier(mine) else { return }
                    // 書き換えの途中なので、済んでから読む
                    DispatchQueue.main.async { MainActor.assumeIsolated { self.report() } }
                }
            }
            guard takes else { return }
            DispatchQueue.main.async { [weak self] in
                guard let self, let w = self.window else { return }
                w.makeFirstResponder(self)
            }
        }
    }

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var parent: SearchField
        /// 欄とこちらで、最後にそろえた字
        var seen = ""
        init(_ parent: SearchField) { self.parent = parent }

        func typed(_ f: Field) {
            let now = f.typed
            guard now != seen else { return }
            seen = now
            parent.text = now
        }

        func controlTextDidChange(_ n: Notification) {
            if let f = n.object as? Field { typed(f) }
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy sel: Selector) -> Bool {
            switch sel {
            case #selector(NSResponder.moveDown(_:)): parent.onMove(1)
            case #selector(NSResponder.moveUp(_:)): parent.onMove(-1)
            case #selector(NSResponder.insertNewline(_:)): parent.onSubmit()
            case #selector(NSResponder.cancelOperation(_:)): parent.onCancel()
            // 変換中の tab は IME が先に受ける(候補の送りに使う)ので、ここには来ない
            case #selector(NSResponder.insertBacktab(_:)) where parent.onSide != nil: parent.onSide?(-1)
            case #selector(NSResponder.insertTab(_:)) where parent.onSide != nil: parent.onSide?(1)
            default: return false
            }
            return true
        }
    }
}

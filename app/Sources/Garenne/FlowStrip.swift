import SwiftUI

// タスクがどこまで進んだか:ワークフローの工程の並び(無ければ、出す予定の PR の数)。窓の上(手前のペインのタスク)と、
// 切り替えの画面のタスクの行の、2か所で使う。

/// 工程の並びと、待っていること。幅に合わせて、題・ほかの工程の名前・印の順に省く。いまの工程の名前と「3/8」はいつも残す
struct TaskProgress: View {
    let task: TaskView
    let asks: [Ask]
    /// 今もリードの役で動いているリードがいるか(いなければ、質問は窓口に届く。本体の `contact_lead` と同じ)
    let leadRuns: Bool
    /// タスクの題も出すか(窓の上)
    var showsTitle = false

    private var steps: [StepView] { task.flow?.steps ?? [] }
    private var now: Int? { steps.firstIndex { $0.state == .current } }
    private var waitsHuman: Bool { asks.contains(where: \.onlyHuman) }
    private var tint: Color { waitsHuman ? .orange : .accentColor }

    /// 待っていること
    private var note: String? {
        if waitsHuman { return "あなたの答え待ち" }
        if !asks.isEmpty { return leadRuns ? "リードが対応中" : "窓口の答え待ち" }
        return switch task.flow?.state {
        case .judging: "指摘の判定待ち"
        case .asking: task.flow?.waiting.map { "\($0)を待っている" } ?? "止まっている"
        default: task.flow?.waiting.map { "\($0)を待っている" }
        }
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            if let now {
                if showsTitle {
                    line { title(220); track(now, names: true); count(now); trailing }
                    line { title(220); track(now, names: false); count(now); trailing }
                    line { title(110); track(now, names: false); count(now); trailing }
                    line { title(76); track(now, names: false); count(now); trailing }
                } else {
                    line { track(now, names: true); count(now); trailing }
                }
                line { track(now, names: false); count(now); trailing }
                if showsTitle { line { title(76); mark(steps[now]); count(now); trailing } }
                line { mark(steps[now]); count(now); trailing }
                line { mark(steps[now]); count(now) }
            } else {
                let p = plain
                if showsTitle {
                    line { title(260); if let p { Text(p.long).lineLimit(1).frame(maxWidth: 320) }; trailing }
                    line { title(180); if let p { Text(p.short) }; trailing }
                    line { title(110); if let p { Text(p.short) }; trailing }
                    line { title(76); if let p { Text(p.short) }; trailing }
                } else {
                    line { if let p { Text(p.long) }; trailing }
                    line { if let p { Text(p.short) }; trailing }
                }
                // 待っていることがあれば、数より先に出す
                if note != nil { line { trailing } } else { line { if let p { Text(p.short) } } }
            }
        }
        .font(.system(size: 11))
        .foregroundStyle(.secondary)
        .help(help)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(help)
    }

    private func line(@ViewBuilder _ c: () -> some View) -> some View {
        HStack(spacing: 8, content: c).fixedSize()
    }

    private func title(_ width: CGFloat) -> some View {
        // 短い題には、その分の幅だけを使う
        Text(task.title).font(.system(size: 12, weight: .semibold)).foregroundStyle(.primary)
            .lineLimit(1).truncationMode(.tail)
            .frame(maxWidth: width, alignment: .leading)
    }

    // MARK: 工程

    private func track(_ now: Int, names: Bool) -> some View {
        HStack(spacing: 3) {
            ForEach(Array(steps.enumerated()), id: \.element.id) { i, s in
                if i > 0 {
                    Rectangle().fill(i <= now ? AnyShapeStyle(tint.opacity(0.6)) : AnyShapeStyle(.quaternary))
                        .frame(width: names ? 10 : 6, height: 1.5)
                }
                if names || i == now { mark(s) } else { symbol(s) }
            }
        }
    }

    /// 印と名前。いまの工程は、大きめの太字にする
    private func mark(_ s: StepView) -> some View {
        let current = s.state == .current
        return HStack(spacing: 3) {
            symbol(s)
            Text(s.name)
                .font(.system(size: current ? 13 : 11, weight: current ? .bold : .regular))
                .foregroundStyle(current ? AnyShapeStyle(tint) : s.state == .later ? AnyShapeStyle(.tertiary) : AnyShapeStyle(.secondary))
        }
    }

    /// 工程の印。色が見分けられなくても、形で分かるようにする
    private func symbol(_ s: StepView) -> some View {
        let current = s.state == .current
        return Image(systemName: Self.look(s.state).symbol)
            .font(.system(size: current ? 14 : 11, weight: current ? .bold : .regular))
            .foregroundStyle(current ? AnyShapeStyle(tint) : s.state == .later ? AnyShapeStyle(.tertiary)
                : s.state == .passed ? AnyShapeStyle(tint.opacity(0.8)) : AnyShapeStyle(.secondary))
    }

    private static func look(_ s: StepState) -> (symbol: String, label: String) {
        switch s {
        case .passed: ("checkmark.circle.fill", "済んだ")
        case .skipped: ("arrow.right.circle", "飛ばした")
        case .waived: ("hand.raised.circle", "通っていないが、人がこのまま進めると決めた")
        case .current: ("record.circle", "いま")
        case .later: ("circle", "これから")
        }
    }

    private func count(_ now: Int) -> some View {
        HStack(spacing: 6) {
            Text("\(now + 1)/\(steps.count)").monospacedDigit()
            if let v = task.flow?.visit, v > 1 { Text("\(v)回目").bold().foregroundStyle(.primary) }
        }
    }

    @ViewBuilder private var trailing: some View {
        if let note { Text(note).bold(waitsHuman).foregroundStyle(waitsHuman ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary)) }
    }

    // MARK: 工程が無いとき

    /// 段の並びが届いていないワークフローなら段の ID、ワークフローが無ければ PR の進み具合
    private var plain: (long: String, short: String)? {
        if let f = task.flow { return ("段 \(f.step)", "段 \(f.step)") }
        guard let p = task.prs else { return nil }
        let short = "PR \(p.total)本中\(p.merged)本マージ済み"
        return (p.open.isEmpty ? short : "\(short) · 開いている: \(p.open.joined(separator: "、"))", short)
    }

    private var help: String {
        var out = ["\(task.title)(\(task.id))"]
        if let f = task.flow { out.append("ワークフロー \(f.name)") }
        for (i, s) in steps.enumerated() {
            let again = s.state == .current ? (task.flow?.visit).flatMap { $0 > 1 ? "(\($0)回目)" : nil } ?? "" : ""
            out.append("\(i + 1). \(s.name):\(Self.look(s.state).label)\(again)")
        }
        if steps.isEmpty, let p = plain { out.append(p.long) }
        if let note { out.append(note) }
        return out.joined(separator: "\n")
    }
}

/// 手前のペインのタスクの進み具合。窓の上に置く。押すと、その仕事の中身をサイドバーに出す
struct FocusedTaskProgress: View {
    @ObservedObject var model: SessionsModel
    let task: TaskView

    var body: some View {
        Button { TaskPageState.shared.toggle(task.id) } label: {
            TaskProgress(task: task, asks: model.asks.filter { $0.task == task.id }, leadRuns: model.leadRuns(task), showsTitle: true)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

extension SessionsModel {
    func leadRuns(_ t: TaskView) -> Bool {
        sessions.contains { $0.id == t.lead && $0.role == .lead && !$0.isEnded }
    }

    /// そのペインのセッション(シェルのペインなら、そこで動いているエージェント)が入っている、開いているタスク
    func task(of pane: PaneContent?) -> TaskView? {
        // 一覧に載る前でも、タスクに入っていれば出せるように、セッションは ID のまま見る
        if case .session(let id) = pane { return openTask(of: id) }
        return pane.flatMap(session(in:)).flatMap { openTask(of: $0.id) }
    }

    /// そのペインのセッション(シェルのペインなら、そこで動いているエージェント)
    func session(in pane: PaneContent) -> SessionView? {
        switch pane {
        case .session(let id): sessions.first { $0.id == id }
        case .shell(let key):
            Launch.shellPty(key).flatMap { pty in sessions.first { $0.isPane && $0.pty == pty && !$0.isEnded } }
        case .viewer: nil
        }
    }
}

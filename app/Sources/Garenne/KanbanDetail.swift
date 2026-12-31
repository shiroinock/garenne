import AppKit
import SwiftUI

// 看板の詳細:左に、頼んでから済むまでの流れを時の順に1行ずつ。右に、選んだもの1つ。

/// 流れの1行
struct KanbanEntry: Identifiable {
    enum What {
        case request(KanbanItem), moved(MoveView), pr(PrView), run(RunView), decision(DecisionView), report(ReportView)
        case ask(Ask), blocked(String)
    }
    let id: String
    /// まだのもの(出していない PR など)は無し
    let atMs: UInt64?
    let symbol: String
    let color: Color
    let line: String
    let what: What

    /// 流れと、どのチケットのものか分からないもの(時刻などから推し量らず、分けて出す)
    static func all(_ item: KanbanItem, _ page: TaskPage?) -> (sure: [KanbanEntry], unsure: [KanbanEntry]) {
        let t = item.ticket
        var sure: [KanbanEntry] = [], unsure: [KanbanEntry] = []
        func add(_ of: String?, _ e: KanbanEntry) {
            switch (t, of) {
            case (nil, _): sure.append(e)
            case (let t?, let of?): if of == t.id { sure.append(e) }
            case (let t?, nil): if t.sole == true { sure.append(e) } else { unsure.append(e) }
            }
        }
        if let t {
            sure.append(KanbanEntry(id: "request", atMs: t.createdMs, symbol: "text.bubble", color: .secondary, line: KanbanText.wrote(t.by), what: .request(item)))
            for (i, m) in (t.moves ?? []).enumerated() {
                let symbol = switch m.state {
                case .candidate, .todo: "tray"
                case .assigned: "person.fill"
                case .done: "checkmark.circle.fill"
                case .cancelled: "minus.circle"
                }
                sure.append(KanbanEntry(id: "move-\(i)", atMs: m.atMs, symbol: symbol, color: m.state == .done ? .green : .secondary, line: KanbanText.moved(m.state, m.by), what: .moved(m)))
            }
        } else if case .loose = item.source, let p = page {
            sure.append(KanbanEntry(id: "request", atMs: p.createdMs, symbol: "text.bubble", color: .secondary, line: KanbanText.started(p.by), what: .request(item)))
        }
        // チケットを渡していないうちは、タスクの中身は無い
        for p in page?.prs ?? [] {
            let name = p.url.flatMap(Self.number) ?? "\(KanbanText.pr) \(p.n)"
            if let at = p.openedMs {
                add(p.ticket, KanbanEntry(id: "pr-\(p.n)", atMs: at, symbol: PrState.open.look.symbol, color: PrState.open.look.color, line: KanbanText.opened(name), what: .pr(p)))
            }
            if let at = p.settledMs {
                add(p.ticket, KanbanEntry(id: "pr-\(p.n)-end", atMs: at, symbol: p.state.look.symbol, color: p.state.look.color, line: KanbanText.settled(name, p.state), what: .pr(p)))
            }
            if p.openedMs == nil, p.settledMs == nil {
                add(p.ticket, KanbanEntry(id: "pr-\(p.n)", atMs: nil, symbol: p.state.look.symbol, color: p.state.look.color, line: KanbanText.planned(p.title), what: .pr(p)))
            }
        }
        for r in page?.runs ?? [] {
            let look = r.look
            add(r.ticket, KanbanEntry(id: "run-\(r.n)", atMs: r.startedMs, symbol: look.symbol, color: look.color, line: r.name, what: .run(r)))
        }
        for d in page?.decisions ?? [] {
            add(nil, KanbanEntry(id: "decision-\(d.id)", atMs: d.atMs, symbol: "signpost.right", color: .secondary, line: d.title, what: .decision(d)))
        }
        for r in page?.reports ?? [] {
            add(r.ticket, KanbanEntry(id: "report-\(r.atMs)-\(r.by)", atMs: r.atMs, symbol: "doc.text", color: .secondary, line: Self.head(r.body), what: .report(r)))
        }
        func sorted(_ list: [KanbanEntry]) -> [KanbanEntry] {
            list.enumerated().sorted { ($0.element.atMs ?? .max, $0.offset) < ($1.element.atMs ?? .max, $1.offset) }.map(\.element)
        }
        var out = sorted(sure)
        out += item.blocked.map { KanbanEntry(id: "blocked-\($0)", atMs: nil, symbol: "hand.raised.fill", color: .orange, line: KanbanText.blocked, what: .blocked($0)) }
        out += item.asks.map { KanbanEntry(id: "ask-\($0.id)", atMs: nil, symbol: "hand.raised.fill", color: .orange, line: $0.question, what: .ask($0)) }
        return (out, sorted(unsure))
    }

    /// 本文の、はじめの行
    private static func head(_ body: String) -> String {
        let l = body.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: CharacterSet(charactersIn: "#*-・ ").union(.whitespaces)) }.first { !$0.isEmpty }
        return l ?? KanbanText.report
    }

    /// `#97`
    static func number(_ url: String) -> String? {
        guard let r = url.range(of: "/pull/[0-9]+", options: .regularExpression) else { return nil }
        return "#" + url[r].dropFirst("/pull/".count)
    }

    /// 横のペインに出すときの文
    @MainActor func markdown(_ page: TaskPage?) -> String {
        var out = ["# \(line)"]
        if let atMs { out.append(ShortTime.text(atMs)) }
        switch what {
        case .request(let i): out += [i.title, i.ticket?.body ?? page?.body ?? KanbanText.noBody]
        case .moved(let m): out += [m.why.map { "\(KanbanText.why):\($0)" }, m.said.map { "\(KanbanText.said):「\($0)」" }].compactMap { $0 }
        case .pr(let p): out += [p.title, p.state.label] + [p.url].compactMap { $0 }
        case .run(let r):
            out.append(r.look.label)
            out += [r.note].compactMap { $0 }
            if !r.checks.isEmpty { out.append(KanbanText.checks + r.checks.joined(separator: "、")) }
            out += r.findings.map { f in
                let head = [f.severity == .important ? KanbanText.heavy : KanbanText.light, f.accepted.map { $0 ? KanbanText.accepted : KanbanText.rejected }].compactMap { $0 }.joined(separator: " · ")
                return (["- \(head) `\(f.file)\(f.line.map { ":\($0)" } ?? "")`", "  \(f.summary)", "  \(f.scenario)"] + [f.reason.map { "  \(KanbanText.why):\($0)" }].compactMap { $0 }).joined(separator: "\n")
            }
            out += r.verified.map { v in ["- \(v.result.look.label):\(v.did)", v.note.map { "  \($0)" }].compactMap { $0 }.joined(separator: "\n") }
        case .decision(let d): out += [d.by] + [d.body].compactMap { $0 }
        case .report(let r): out += [r.by, r.body]
        case .ask(let a): out += [a.brief ?? a.background, a.detail].compactMap { $0 } + [a.choices.map { c in "- \(c.label)\(c.effect.map { ":\($0)" } ?? "")" }.joined(separator: "\n")]
        case .blocked: break
        }
        return out.joined(separator: "\n\n") + "\n"
    }

    /// ファイルにして、手前のペインの右のビューワーで開く
    @MainActor func toPane(_ item: KanbanItem, _ page: TaskPage?) {
        let dir = Launch.stateDir() + "/kanban"
        let path = "\(dir)/\(item.id.replacingOccurrences(of: "/", with: "-")).md"
        do {
            try Launch.privateDir(dir)
            try markdown(page).write(toFile: path, atomically: true, encoding: .utf8)
        } catch { return SessionsModel.shared.error = KanbanText.unread(error.localizedDescription) }
        ViewerLog.write("pane", to: "kanban.jsonl", [:])
        Overlays.yield()
        Workspace.shared.openLink(path, in: dir)
    }
}

extension RunView {
    var look: (label: String, symbol: String, color: Color) {
        // GitHub で見る分が残っているものは、手元の結果だけで済んだように見せない
        if let resultText { return (resultText, "arrow.up.right.circle", .secondary) }
        return result?.look ?? (KanbanText.notEnded, "record.circle", .accentColor)
    }
}

struct KanbanDetail: View {
    @ObservedObject var model: SessionsModel
    let item: KanbanItem
    @ObservedObject private var state = KanbanState.shared
    @ObservedObject private var pages = TaskPageState.shared
    @State private var showsUnsure = false

    var body: some View {
        let page = pages.id == item.task ? pages.page : nil
        let all = KanbanEntry.all(item, page)
        let list = all.sure + (showsUnsure ? all.unsure : [])
        // 選んでいなければ、質問、無ければいちばん新しい中身のあるもの。まだ始まっていなければ、頼んだこと
        let shown = list.first { $0.id == state.entry } ?? preferred(all.sure)
        let _ = (state.entries, state.shown) = (list.map(\.id), shown?.id)
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Button { state.escape() } label: { Label(KanbanText.back, systemImage: "chevron.left") }.help(KanbanText.backHelp).fixedSize()
                Text(item.title).font(.title3.bold()).lineLimit(1).help(item.title)
                Spacer(minLength: 0)
                if let shown {
                    Button { shown.toPane(item, page) } label: { Label(KanbanText.toPane, systemImage: "rectangle.righthalf.inset.filled") }.help(KanbanText.toPaneHelp).fixedSize()
                }
                if let s = lead { Button(KanbanText.toLead) { go(s) }.fixedSize() }
                KanbanCloseButton()
            }
            .padding(.horizontal, 16).padding(.vertical, 12)
            Divider()
            if let e = pages.loadError, item.task != nil { Text(KanbanText.unread(e)).foregroundStyle(.red).textSelection(.enabled).padding(8) }
            GeometryReader { geo in
                HStack(spacing: 0) {
                    flow(all, page, shown).frame(width: min(320, geo.size.width * 0.4))
                    Divider()
                    ScrollView {
                        Group {
                            if let shown { KanbanEntryView(model: model, item: item, entry: shown, page: page) }
                            else if item.task != nil, page == nil { ProgressView(KanbanText.reading) } else { Text(KanbanText.choose).foregroundStyle(.secondary) }
                        }
                        .padding(16).frame(maxWidth: 860, alignment: .leading).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    // 別のものを選んだら、先頭から見せる
                    .id(shown?.id)
                }
            }
        }
        .onAppear { pages.watch(item.task) }
        // 閉じてすぐ同じものを開くと、作り直されずに残っている
        .onChange(of: state.isOpen) { _, on in if on { pages.watch(item.task) } }
        .onChange(of: item.task) { _, t in pages.watch(t) }
    }

    private func preferred(_ list: [KanbanEntry]) -> KanbanEntry? {
        if let a = list.first(where: { if case .ask = $0.what { true } else { false } }) ?? list.first(where: { if case .blocked = $0.what { true } else { false } }) { return a }
        if case .ticket(let t) = item.source, t.state == .candidate || t.state == .todo { return list.first }
        // 状態を変えただけの行は、見るものが少ないので選ばない
        return list.last { if case .moved = $0.what { false } else { $0.atMs != nil } }
    }

    /// 担当のリードの、動いているセッション
    private var lead: SessionView? {
        guard let id = model.tasks.first(where: { $0.id == item.task })?.lead else { return nil }
        return model.sessions.first { $0.id == id && !$0.isEnded }
    }

    private func go(_ s: SessionView) {
        Overlays.yield()
        model.show(s)
    }

    private func flow(_ all: (sure: [KanbanEntry], unsure: [KanbanEntry]), _ page: TaskPage?, _ shown: KanbanEntry?) -> some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    if page?.moreReports ?? false { Text(KanbanText.older).font(.callout).foregroundStyle(.secondary).padding(8) }
                    ForEach(all.sure) { row($0, on: $0.id == shown?.id) }
                    if !all.unsure.isEmpty {
                        DisclosureGroup("\(KanbanText.unsure) \(all.unsure.count)", isExpanded: $showsUnsure) {
                            VStack(alignment: .leading, spacing: 2) { ForEach(all.unsure) { row($0, on: $0.id == shown?.id) } }
                        }
                        .font(.callout).padding(8).help(KanbanText.unsureHelp)
                    }
                }
                .padding(8)
            }
            .scrollBounceBehavior(.basedOnSize)
            .onChange(of: shown?.id, initial: true) { _, id in if let id { DispatchQueue.main.async { proxy.scrollTo(id) } } }
        }
    }

    private func row(_ e: KanbanEntry, on: Bool) -> some View {
        Button { state.entry = e.id } label: {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: e.symbol).foregroundStyle(on ? .white : e.color).frame(width: 18)
                Text(e.line).font(.body).lineLimit(1)
                Spacer(minLength: 0)
                if let at = e.atMs { Text(ShortTime.text(at)).font(.callout).monospacedDigit().foregroundStyle(on ? AnyShapeStyle(.white.opacity(0.8)) : AnyShapeStyle(.secondary)).fixedSize() }
            }
            .foregroundStyle(on ? .white : .primary)
            .padding(.horizontal, 8).padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(on ? Color.accentColor : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain).help(e.line).id(e.id)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// チケットを、選ぶ・候補に戻す・取りやめる(取りやめるのは、もう一度確かめてから)
private struct TicketActions: View {
    let ticket: TicketView
    @ObservedObject private var board = BoardState.shared

    var body: some View {
        let t = ticket
        HStack(spacing: 8) {
            if board.busy.contains(t.id) {
                ProgressView().controlSize(.small)
            } else if board.asks(board.cancelling, t) {
                Text(KanbanText.askCancel(t.state))
                Button(KanbanText.cancelNow, role: .destructive) { board.cancel(t) }.tint(.red)
                Button(KanbanText.keep) { board.cancelling = nil }
            } else {
                if t.state == .candidate { Button(KanbanText.pick) { board.pick(t) }.buttonStyle(.borderedProminent).help(KanbanText.pickHelp) }
                if t.state == .todo { Button(KanbanText.unpick) { KanbanState.shared.withdraw(t.id) }.help(KanbanText.unpickHelp) }
                if t.state != .done, t.state != .cancelled { Button(KanbanText.cancel) { board.cancelling = t }.help(KanbanText.cancelHelp) }
            }
        }
    }
}

/// 選んだもの1つの中身
private struct KanbanEntryView: View {
    @ObservedObject var model: SessionsModel
    let item: KanbanItem
    let entry: KanbanEntry
    let page: TaskPage?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            switch entry.what {
            case .ask(let a): AskCard(model: model, ask: a, answersFirst: true)
            case .blocked(let id):
                title(KanbanText.blocked)
                if let s = model.sessions.first(where: { $0.id == id }) {
                    SessionRow(session: s, name: model.name(of: s.id))
                    Button(KanbanText.toBlocked) { Overlays.yield(); model.show(s) }.buttonStyle(.borderedProminent)
                }
            case .request:
                title(item.title)
                if let t = item.ticket {
                    TicketActions(ticket: t)
                    FailText(key: t.id)
                    facts(t)
                }
                if let b = item.ticket?.body ?? page?.body { NoticeBody(text: b, cwd: item.ticket?.repo ?? page?.repo).id(b) } else { Text(KanbanText.noBody).foregroundStyle(.secondary) }
            case .moved(let m):
                title(entry.line)
                if m.state == .assigned, let who = m.to { fact(KanbanText.owner, KanbanText.lead(who)) }
                if let w = m.why { fact(KanbanText.why, w) }
                if let s = m.said { fact(KanbanText.said, "「\(s)」") }
                if m.state == .done { fact(KanbanText.finisher, m.by) }
                if let t = item.ticket, t.state == .done, m == t.moves?.last {
                    Button(KanbanText.undo) { BoardState.shared.pick(t) }.help(KanbanText.undoHelp)
                    FailText(key: t.id)
                }
            case .pr(let p):
                title(p.title)
                Label([p.url.flatMap(KanbanEntry.number), p.state.label].compactMap { $0 }.joined(separator: " · "), systemImage: p.state.look.symbol).foregroundStyle(p.state.look.color)
                if let u = p.url.flatMap(WebLink.url) { Button(KanbanText.openPr) { WebLink.open(u) }.help(u.absoluteString) }
            case .run(let r):
                title(r.name)
                HStack(spacing: 6) {
                    Label(r.look.label, systemImage: r.look.symbol).foregroundStyle(r.look.color)
                    if let e = r.endedMs { Text(RunDetail.took(e - min(e, r.startedMs))).monospacedDigit().foregroundStyle(.secondary) }
                }
                RunDetail(run: r)
            case .decision(let d):
                title(d.title)
                Text(d.by).foregroundStyle(.secondary)
                if let b = d.body { NoticeBody(text: b, cwd: page?.repo).id(b) }
            case .report(let r):
                Text(r.by).foregroundStyle(.secondary)
                NoticeBody(text: r.body, cwd: r.cwd).id(r.body)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func title(_ s: String) -> some View {
        Text(s).font(.title2.bold()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private func facts(_ t: TicketView) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if let who = t.taskTitle { fact(KanbanText.owner, KanbanText.lead(who)) }
            fact(KanbanText.author, t.by)
            if let s = allowed(t) { fact(KanbanText.said, "「\(s)」") }
            fact(KanbanText.priority, t.priority.label)
            fact(KanbanText.repo, (t.repo as NSString).lastPathComponent).help(t.repo)
            if !t.waiting.isEmpty { fact(KanbanText.after, t.waiting.map { "「\($0)」" }.joined(separator: "、")) }
        }
    }

    /// 着手してよいと言った言葉(書いたときか、最後に未着手にしたとき)。候補に戻していれば、その前の言葉は出さない
    private func allowed(_ t: TicketView) -> String? {
        guard t.state != .candidate else { return nil }
        let moves = t.moves ?? [], from = moves.lastIndex { $0.state == .candidate }
        return moves[(from.map { $0 + 1 } ?? 0)...].last { $0.state == .todo && $0.said != nil }?.said ?? (from == nil ? t.said : nil)
    }

    private func fact(_ k: String, _ v: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(k).foregroundStyle(.secondary).frame(width: 90, alignment: .leading)
            Text(v).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// 工程の1回分の中身
private struct RunDetail: View {
    let run: RunView
    /// 読めた画像のファイル
    @State private var files: Set<String> = []

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let p = run.picked { Text(KanbanText.picked + p).foregroundStyle(.secondary).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
            if let n = run.note { Text(n).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
            if !run.checks.isEmpty { Text(KanbanText.checks + run.checks.joined(separator: "、")).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            ForEach(Array(run.findings.enumerated()), id: \.offset) { _, f in
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(f.severity == .important ? KanbanText.heavy : KanbanText.light).bold().foregroundStyle(f.severity == .important ? .orange : .secondary)
                        if let a = f.accepted { Text(a ? KanbanText.accepted : KanbanText.rejected).foregroundStyle(.secondary) }
                        Text((f.file as NSString).lastPathComponent + (f.line.map { ":\($0)" } ?? "")).foregroundStyle(.secondary).lineLimit(1).help(f.file)
                    }
                    .font(.callout)
                    Text(f.summary)
                    Text(f.scenario).font(.callout).foregroundStyle(.secondary)
                    if let r = f.reason { Text("\(KanbanText.why):\(r)").font(.callout).foregroundStyle(.secondary) }
                }
                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            // 画像は、まとめて先に見せる
            let shots = run.verified.flatMap(\.evidence).filter { Shot.isMedia($0.name) }
            if !shots.isEmpty {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 200), spacing: 10, alignment: .top)], alignment: .leading, spacing: 10) {
                    ForEach(Array(shots.enumerated()), id: \.offset) { _, e in ShotTile(shot: .evidence(e.blob, e.name), name: (e.name as NSString).lastPathComponent) { files.insert($0) }.id("\(e.blob)/\(e.name)") }
                }
                .background(PictureMark(paths: files))
            }
            ForEach(Array(run.verified.enumerated()), id: \.offset) { _, v in
                VStack(alignment: .leading, spacing: 2) {
                    Text(v.result.look.label).font(.callout.bold()).foregroundStyle(v.result.look.color)
                    Text(v.did).textSelection(.enabled)
                    if let n = v.note { Text(n).font(.callout).foregroundStyle(.secondary).textSelection(.enabled) }
                    ForEach(Array(v.evidence.filter { !Shot.isMedia($0.name) }.enumerated()), id: \.offset) { _, e in
                        Button { TaskPageState.shared.open(.evidence(e.blob, e.name), kind: "evidence") } label: { Label(e.name, systemImage: "doc.text") }.buttonStyle(.link)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
            }
            if let o = run.output { Button(KanbanText.log) { TaskPageState.shared.open(.output(o), kind: "log") } }
        }
    }

    /// `3分12秒`
    static func took(_ ms: UInt64) -> String {
        let s = ms / 1000
        return s < 60 ? "\(s)秒" : s < 3600 ? "\(s / 60)分\(s % 60)秒" : "\(s / 3600)時間\(s % 3600 / 60)分"
    }
}

/// 実機チェックの画像か動画。画像は押すと選び、ダブルクリックでビューワーに開く。動画は、押すと開く
private struct ShotTile: View {
    let shot: Shot
    let name: String
    /// 画像を読めた
    let found: (String) -> Void
    @State private var image: CGImage?
    @State private var failed = false
    /// 読めた画像のファイル(動画には無い)
    @State private var file: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            ZStack {
                RoundedRectangle(cornerRadius: 6, style: .continuous).fill(.quaternary)
                if let image {
                    Image(decorative: image, scale: 2).resizable().scaledToFit().padding(2)
                } else if failed {
                    Image(systemName: "photo").font(.title2).foregroundStyle(.secondary)
                }
            }
            .frame(height: 150)
            Text(name).font(.callout).lineLimit(1).truncationMode(.middle)
        }
        .modifier(Pickable(path: file) { TaskPageState.shared.open(shot, kind: "shot") })
        .help(file == nil ? name : "\(name)\n\(PickText.help)")
        .task(id: shot) {
            guard image == nil, let p = try? await TaskPageState.shared.path(shot) else { return failed = image == nil }
            image = await Task.detached(priority: .utility) { Picture.thumbnail(p) }.value
            failed = image == nil
            if image != nil {
                file = p
                found(p)
            }
        }
    }
}

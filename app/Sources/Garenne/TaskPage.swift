import AppKit
import SwiftUI

// 1つの仕事の中身(設計の文書(非公開)の「5. 画面」):頼んだこと・PR・工程の結果・決めたこと・実機チェックの画像・報告を、右のサイドバーで
// まとめて見る。見るだけ。ファイルや画像は、横のペインのビューワーで開く。

extension PrState {
    var label: String {
        switch self {
        case .notCreated: "まだ出していない"
        case .open: "開いている"
        case .merged: "マージ済み"
        case .closed: "マージせずに閉じた"
        case .superseded: "ほかの PR に置き換えた"
        case .cancelled: "取りやめた"
        }
    }

    var look: (symbol: String, color: Color) {
        switch self {
        case .notCreated: ("circle.dotted", .secondary)
        case .open: ("arrow.triangle.pull", .green)
        case .merged: ("arrow.triangle.merge", .purple)
        case .closed: ("xmark.circle", .red)
        case .superseded, .cancelled: ("minus.circle", .secondary)
        }
    }
}

extension RunResult {
    var look: (label: String, symbol: String, color: Color) {
        switch self {
        case .passed: ("通った", "checkmark.circle.fill", .green)
        case .failed: ("落ちた", "xmark.circle.fill", .red)
        case .interrupted: ("途中で止まった", "stop.circle", .secondary)
        case .void: ("結果が決まらなかった", "questionmark.circle", .orange)
        case .skipped: ("飛ばした", "arrow.right.circle", .secondary)
        case .waived: ("通っていないが、人が進めると決めた", "hand.raised.circle", .orange)
        }
    }
}

extension Outcome {
    var look: (label: String, color: Color) {
        switch self {
        case .passed: ("通った", .green)
        case .failed: ("落ちた", .red)
        case .noticed: ("気付いたこと", .secondary)
        case .unverified: ("確かめられなかった", .orange)
        }
    }
}

/// 実機チェックの画像か動画
struct Shot: Identifiable, Equatable {
    enum Source: Hashable {
        /// 工程の証拠(成果物の置き場の名前と、証拠の名前)
        case evidence(String, String)
        /// 工程の出力
        case output(String)
        /// 報告に書いてあった場所
        case file(String)
    }
    let source: Source
    let name: String
    /// どこで残したものか
    let from: String
    let atMs: UInt64
    var id: Source { source }

    private static let kinds: Set<String> = ["png", "jpg", "jpeg", "gif", "webp", "heic", "tiff", "mov", "mp4", "m4v"]
    static func isMedia(_ name: String) -> Bool { kinds.contains((name as NSString).pathExtension.lowercased()) }

    /// 仕事の中の画像を、新しいものから。同じものは1度だけ。もう無いファイルは入れない(ファイルを見るので、主スレッドの外で呼ぶ)
    static func all(_ p: TaskPage) -> [Shot] {
        var out: [Shot] = []
        for r in p.runs {
            for e in r.verified.flatMap(\.evidence) where isMedia(e.name) {
                out.append(Shot(source: .evidence(e.blob, e.name), name: (e.name as NSString).lastPathComponent, from: r.name, atMs: r.endedMs ?? r.startedMs))
            }
        }
        for r in p.reports {
            for (_, t) in NoticeText.found(r.body) where t.hasPrefix("/") || t.hasPrefix("~/") {
                let path = (t as NSString).expandingTildeInPath
                guard isMedia(path), (try? URL(fileURLWithPath: path).resourceValues(forKeys: [.isRegularFileKey]))?.isRegularFile ?? false else { continue }
                out.append(Shot(source: .file(path), name: (path as NSString).lastPathComponent, from: "報告", atMs: r.atMs))
            }
        }
        var seen: Set<Source> = []
        return out.sorted { $0.atMs > $1.atMs }.filter { seen.insert($0.source).inserted }
    }
}

@MainActor
final class TaskPageState: ObservableObject {
    static let shared = TaskPageState()

    /// 見ている仕事
    @Published private(set) var id: String?
    @Published private(set) var page: TaskPage?
    @Published private(set) var shots: [Shot] = []
    @Published private(set) var loadError: String?
    /// 全部を出している、長い文と一覧
    @Published var expanded: Set<String> = []

    private var ask: ((ScreenRequestOp, TimeInterval) async throws -> Reply)?
    private var isOpen = false
    private var loading = false
    private var stale = false

    /// 本体から一覧が届いた。出していれば読み直す
    func sync(ask: @escaping (ScreenRequestOp, TimeInterval) async throws -> Reply) {
        self.ask = ask
        guard isOpen else { return }
        // 立ち上げたときや、仕事が無いときに出したなら、まだ選べていない
        if id == nil, choose(), let id { ViewerLog.write("open", to: "task.jsonl", ["task": id]) }
        load()
    }

    /// その仕事を出す。もう出ていれば閉じる
    func toggle(_ task: String) {
        if SidebarState.shared.isOpen, SidebarState.shared.tab == .task, id == task { return SidebarState.shared.close() }
        show(task)
        SidebarState.shared.open(.task)
    }

    func show(_ task: String) {
        guard id != task else { return }
        if isOpen, let id { ViewerLog.write("close", to: "task.jsonl", ["task": id]) }
        (id, page, shots, loadError, expanded) = (task, nil, [], nil, [])
        if isOpen {
            ViewerLog.write("open", to: "task.jsonl", ["task": task])
            load()
        }
    }

    func setOpen(_ open: Bool) {
        guard isOpen != open else { return }
        isOpen = open
        if open, id == nil { choose() }
        guard let id else { return }
        ViewerLog.write(open ? "open" : "close", to: "task.jsonl", ["task": id])
        if open { load() }
    }

    /// 手前のペインの仕事(無ければ、いちばん新しい開いている仕事)を選ぶ
    @discardableResult private func choose() -> Bool {
        let m = SessionsModel.shared
        id = (m.task(of: Workspace.shared.focusedPane?.content) ?? m.tasks.last { !($0.closed ?? false) })?.id
        return id != nil
    }

    /// 報告などの本文のリンクから開いた
    func noteLink() { if let id { ViewerLog.write("file", to: "task.jsonl", ["task": id, "kind": "link"]) } }

    private func load() {
        guard let ask, let id else { return }
        guard !loading else { return stale = true }
        (loading, stale) = (true, false)
        let began = Date()
        Task {
            var got: TaskPage?, found: [Shot] = [], failed: String?
            do {
                got = try await ask(.task(ScreenRequestTask(task: id)), 10).task
                if let p = got { found = await Task.detached(priority: .userInitiated) { Shot.all(p) }.value }
            } catch {
                failed = error.localizedDescription
            }
            await SidebarState.shared.rest()
            if self.id == id {
                if failed == nil {
                    if page == nil {
                        ViewerLog.write("loaded", to: "task.jsonl", began: began, ["task": id, "prs": got?.prs.count ?? 0, "runs": got?.runs.count ?? 0,
                                                                                  "decisions": got?.decisions.count ?? 0, "reports": got?.reports.count ?? 0, "shots": found.count])
                    }
                    // 変わっていなければ、描き直さない
                    if page != got { page = got }
                    if shots != found { shots = found }
                }
                if loadError != failed { loadError = failed }
                // 静かなあいだは一覧も届かないので、自分で読み直す
                if failed != nil { stale = true }
            } else {
                stale = true
            }
            // 続けて変わるあいだは、間を空ける(別の仕事に替わったときは、待たない)
            if self.id == id { try? await Task.sleep(for: .seconds(failed == nil ? 1 : 2)) }
            loading = false
            if isOpen, stale { load() }
        }
    }

    /// 開けるファイルの場所(工程の証拠と出力は、本体に名前の付いた写しを置いてもらう)
    func path(_ s: Shot.Source) async throws -> String? {
        switch s {
        case .file(let p): return p
        case .evidence(let blob, let name): return try await copy(blob, name)
        case .output(let blob): return try await copy(blob, nil)
        }
    }

    private func copy(_ blob: String, _ name: String?) async throws -> String? {
        guard let ask, let id else { return nil }
        return try await ask(.taskFile(ScreenRequestTaskFile(blob: blob, name: name, task: id)), 30).path
    }

    /// 横のペインのビューワーで開く
    func open(_ s: Shot.Source, kind: String) {
        Task {
            do {
                guard let p = try await path(s) else { return }
                ViewerLog.write("file", to: "task.jsonl", ["task": id ?? "", "kind": kind])
                SidebarState.shared.yield()
                Workspace.shared.openLink(p, in: (p as NSString).deletingLastPathComponent)
            } catch {
                SessionsModel.shared.error = "ファイルを開けない: \(error.localizedDescription)"
            }
        }
    }
}

struct TaskPanel: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = TaskPageState.shared
    @ObservedObject private var board = BoardState.shared

    /// はじめに出す数
    private static let reports = 3, shots = 6

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Menu {
                    ForEach(open, id: \.id) { t in Button(t.title) { state.show(t.id) } }
                    if !past.isEmpty { Menu("終わった仕事") { ForEach(past, id: \.id) { t in Button(t.title) { state.show(t.id) } } } }
                } label: { Text(state.page?.title ?? model.tasks.first { $0.id == state.id }?.title ?? "仕事を選ぶ").lineLimit(1) }
                    .disabled(open.isEmpty && past.isEmpty)
                    .help("見る仕事を替える")
                Spacer(minLength: 0)
                if let s = lead { Button("ペインに移る") { SidebarState.shared.yield(); model.show(s) }.fixedSize().help("リードのペインに移る") }
            }
            .padding(12)
            Divider()
            if let e = state.loadError {
                Text("仕事の中身を読めない(\(e))").foregroundStyle(.red).textSelection(.enabled).padding(8)
            }
            if let p = state.page {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        asked(p)
                        prs(p)
                        runs(p)
                        shots(p)
                        decisions(p)
                        reports(p)
                    }
                    .padding(12)
                }
                .id(p.id)
            } else if state.id == nil {
                ContentUnavailableView("開いている仕事が無い", systemImage: "folder", description: Text("終わった仕事は、上のメニューか、チケットの札の「仕事を見る」から開ける"))
            } else if state.loadError == nil {
                SidebarSkeleton()
            }
        }
    }

    private var open: [TaskView] { model.tasks.filter { !($0.closed ?? false) } }

    private var past: [TaskRef] { board.board?.closedTasks ?? [] }

    /// 動いているリード
    private var lead: SessionView? {
        let id = model.tasks.first { $0.id == state.id }?.lead
        return model.sessions.first { $0.id == id && !$0.isEnded }
    }

    // MARK: 頼んだこと

    @ViewBuilder private func asked(_ p: TaskPage) -> some View {
        header("頼んだこと")
        if p.body != nil || p.tickets.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                caption("\(p.by)が立てた", p.createdMs)
                Text(p.title).font(.headline).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                if let b = p.body { Folded(text: b, cwd: p.repo, key: "body") }
            }
            .card()
        }
        ForEach(p.tickets) { t in
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Text(t.state.label).font(.callout.bold()).foregroundStyle(t.state.color)
                    caption("\(t.by)が書いた", t.createdMs)
                }
                Text(t.title).font(.headline).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                if let b = t.body { Folded(text: b, cwd: t.repo, key: t.id) }
            }
            .card()
        }
    }

    // MARK: PR

    @ViewBuilder private func prs(_ p: TaskPage) -> some View {
        if !p.prs.isEmpty {
            header("PR · \(p.prs.count) 本")
            VStack(alignment: .leading, spacing: 8) {
                ForEach(p.prs, id: \.n) { pr in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Image(systemName: pr.state.look.symbol).foregroundStyle(pr.state.look.color).frame(width: 18)
                        VStack(alignment: .leading, spacing: 2) {
                            if let u = pr.url.flatMap(WebLink.url) {
                                Button { WebLink.open(u) } label: { Text(pr.title).multilineTextAlignment(.leading) }.buttonStyle(.link).help(u.absoluteString)
                            } else {
                                Text(pr.title)
                            }
                            Text([pr.url.flatMap(Self.number), pr.state.label].compactMap { $0 }.joined(separator: " · ")).font(.callout).foregroundStyle(.secondary)
                        }
                        .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            .card()
        }
    }

    /// `#97`
    private static func number(_ url: String) -> String? {
        guard let r = url.range(of: "/pull/[0-9]+", options: .regularExpression) else { return nil }
        return "#" + url[r].dropFirst("/pull/".count)
    }

    // MARK: 工程

    @ViewBuilder private func runs(_ p: TaskPage) -> some View {
        if !p.runs.isEmpty {
            header("工程の結果 · \(p.runs.count) 回")
            VStack(alignment: .leading, spacing: 10) { ForEach(p.runs, id: \.n) { RunRow(run: $0) } }.card()
        }
    }

    // MARK: 画像

    @ViewBuilder private func shots(_ p: TaskPage) -> some View {
        if !state.shots.isEmpty {
            header("実機チェックの画像 · \(state.shots.count) 枚")
            let all = state.expanded.contains("shots")
            VStack(alignment: .leading, spacing: 8) {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 120), spacing: 8, alignment: .top)], alignment: .leading, spacing: 8) {
                    ForEach(all ? state.shots : Array(state.shots.prefix(Self.shots))) { ShotTile(shot: $0) }
                }
                more("shots", state.shots.count - Self.shots, "枚")
            }
            .card()
        }
    }

    // MARK: 決めたこと

    @ViewBuilder private func decisions(_ p: TaskPage) -> some View {
        if !p.decisions.isEmpty {
            header("決めたこと · \(p.decisions.count) 件")
            ForEach(p.decisions, id: \.id) { d in
                VStack(alignment: .leading, spacing: 6) {
                    caption(d.by, d.atMs)
                    Text(d.title).font(.headline).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    if let b = d.body { Folded(text: b, cwd: p.repo, key: d.id) }
                }
                .card()
            }
        }
    }

    // MARK: 報告

    @ViewBuilder private func reports(_ p: TaskPage) -> some View {
        if !p.reports.isEmpty {
            header("報告 · \(p.reports.count) 件" + (p.moreReports ? "(古いものは省いた)" : ""))
            let all = state.expanded.contains("reports")
            ForEach(Array((all ? p.reports : Array(p.reports.prefix(Self.reports))).enumerated()), id: \.element.key) { _, r in
                VStack(alignment: .leading, spacing: 6) {
                    caption(r.by, r.atMs)
                    Folded(text: r.body, cwd: r.cwd, key: r.key)
                }
                .card()
            }
            more("reports", p.reports.count - Self.reports, "件")
        }
    }

    @ViewBuilder private func more(_ key: String, _ rest: Int, _ unit: String) -> some View {
        if rest > 0 {
            let all = state.expanded.contains(key)
            Button(all ? "たたむ" : "残りの \(rest) \(unit)も出す") { if all { state.expanded.remove(key) } else { state.expanded.insert(key) } }
        }
    }

    private func header(_ s: String) -> some View { Text(s).font(.headline).padding(.top, 6) }

    private func caption(_ s: String, _ at: UInt64) -> some View {
        HStack(spacing: 6) {
            Text(s).font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle).help(s)
            Spacer(minLength: 0)
            Text(InboxTime.text(at)).font(.caption).foregroundStyle(.secondary).fixedSize()
        }
    }
}

private extension ReportView {
    var key: String { "report-\(atMs)-\(body.hashValue)" }
}

/// 長ければ、はじめの数行だけを出す本文
private struct Folded: View {
    let text: String
    let cwd: String?
    let key: String
    @ObservedObject private var state = TaskPageState.shared

    var body: some View {
        let long = text.count > 200 || text.count(where: \.isNewline) > 3
        let open = state.expanded.contains(key)
        NoticeBody(text: text, cwd: cwd, expand: long && !open ? { state.expanded.insert(key) } : nil, lines: 4).id(text)
        if long {
            Button(open ? "たたむ" : "全部を出す") { if open { state.expanded.remove(key) } else { state.expanded.insert(key) } }
        }
    }
}

/// 工程の1回分。印・名前・かかった時間と、開くと中身
private struct RunRow: View {
    let run: RunView
    @ObservedObject private var state = TaskPageState.shared

    var body: some View {
        let r = run, key = "run-\(r.n)"
        let look = r.result?.look ?? ("まだ終わっていない", "record.circle", .accentColor)
        let shut = r.note == nil && r.checks.isEmpty && r.findings.isEmpty && r.verified.isEmpty && r.output == nil
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: look.symbol).foregroundStyle(look.color).frame(width: 18)
                Text(r.name).font(.headline).lineLimit(1)
                Text(look.label).font(.callout).foregroundStyle(.secondary).lineLimit(1)
                Spacer(minLength: 0)
                if let e = r.endedMs { Text(Self.took(e - min(e, r.startedMs))).font(.callout).monospacedDigit().foregroundStyle(.secondary).fixedSize() }
                if !shut {
                    Button(state.expanded.contains(key) ? "たたむ" : "中身") {
                        if state.expanded.contains(key) { state.expanded.remove(key) } else { state.expanded.insert(key) }
                    }
                }
            }
            .help("\(InboxTime.text(r.startedMs)) に始めた")
            if state.expanded.contains(key) { detail.padding(.leading, 24) }
        }
    }

    private var detail: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let n = run.note { Text(n).textSelection(.enabled).fixedSize(horizontal: false, vertical: true) }
            if !run.checks.isEmpty { Text("流した検査:" + run.checks.joined(separator: "、")).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
            ForEach(Array(run.findings.enumerated()), id: \.offset) { _, f in
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(f.severity == .important ? "重い指摘" : "軽い指摘").bold().foregroundStyle(f.severity == .important ? .orange : .secondary)
                        if let a = f.accepted { Text(a ? "採用" : "却下").foregroundStyle(.secondary) }
                        Text((f.file as NSString).lastPathComponent + (f.line.map { ":\($0)" } ?? "")).foregroundStyle(.secondary).lineLimit(1).help(f.file)
                    }
                    .font(.callout)
                    Text(f.summary).help(f.scenario)
                    if let r = f.reason { Text("わけ:\(r)").font(.callout).foregroundStyle(.secondary) }
                }
                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            ForEach(Array(run.verified.enumerated()), id: \.offset) { _, v in
                VStack(alignment: .leading, spacing: 2) {
                    Text(v.result.look.label).font(.callout.bold()).foregroundStyle(v.result.look.color)
                    Text(v.did).textSelection(.enabled)
                    if let n = v.note { Text(n).font(.callout).foregroundStyle(.secondary).textSelection(.enabled) }
                    ForEach(Array(v.evidence.enumerated()), id: \.offset) { _, e in
                        Button { state.open(.evidence(e.blob, e.name), kind: "evidence") } label: { Label(e.name, systemImage: Shot.isMedia(e.name) ? "photo" : "doc.text") }.buttonStyle(.link)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
            }
            if let o = run.output { Button("ログを見る") { state.open(.output(o), kind: "log") } }
        }
    }

    /// `3分12秒`
    static func took(_ ms: UInt64) -> String {
        let s = ms / 1000
        return s < 60 ? "\(s)秒" : s < 3600 ? "\(s / 60)分\(s % 60)秒" : "\(s / 3600)時間\(s % 3600 / 60)分"
    }
}

private struct ShotTile: View {
    let shot: Shot
    @State private var image: CGImage?
    @State private var failed = false

    var body: some View {
        Button { TaskPageState.shared.open(shot.source, kind: "shot") } label: {
            VStack(alignment: .leading, spacing: 4) {
                ZStack {
                    RoundedRectangle(cornerRadius: 6, style: .continuous).fill(.quaternary)
                    if let image {
                        Image(decorative: image, scale: 2).resizable().scaledToFit().padding(2)
                    } else if failed {
                        Image(systemName: "photo").font(.title2).foregroundStyle(.secondary)
                    }
                }
                .frame(height: 90)
                Text(shot.name).font(.callout).lineLimit(1).truncationMode(.middle)
                Text("\(shot.from) · \(InboxTime.text(shot.atMs))").font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("\(shot.name) をビューワーで開く")
        .task(id: shot.id) {
            guard image == nil, let p = try? await TaskPageState.shared.path(shot.source) else { return failed = image == nil }
            image = await Task.detached(priority: .utility) { Self.thumbnail(p) }.value
            failed = image == nil
        }
    }

    nonisolated private static func thumbnail(_ path: String) -> CGImage? {
        guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil) else { return nil }
        return CGImageSourceCreateThumbnailAtIndex(src, 0, [
            kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true, kCGImageSourceThumbnailMaxPixelSize: 480,
        ] as CFDictionary)
    }
}

#if DEBUG
extension TaskPageState {
    /// 仕事の中身の試し(GARENNE_SELFTEST=task)。PR・工程・画像のある仕事は、先に用意しておく(docs/verify/app.md)
    func selfTest() {
        let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] ?? "."
        func step(_ t: Double, _ f: @escaping @MainActor () -> Void) {
            DispatchQueue.main.asyncAfter(deadline: .now() + t) { MainActor.assumeIsolated { f() } }
        }
        func window() -> NSWindow? { NSApp.windows.first(where: \.isVisible) }
        func shot(_ name: String) {
            guard let w = window() else { return }
            let p = Process()
            p.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
            p.arguments = ["-x", "-o", "-l", "\(w.windowNumber)", "\(shots)/\(name).png"]
            try? p.run()
        }
        func check(_ name: String, _ ok: Bool) { if !ok { SelfTest.log("SELFTEST BAD \(name)") } }
        func scroll(_ to: CGFloat) {
            func find(_ v: NSView) -> [NSScrollView] { ((v as? NSScrollView).map { [$0] } ?? []) + v.subviews.flatMap(find) }
            guard let area = SidebarState.shared.area, let root = window()?.contentView else { return }
            let column = area.convert(area.bounds, to: nil)
            for s in find(root) where column.intersects(s.convert(s.bounds, to: nil)) {
                guard let d = s.documentView, d.frame.height > s.contentSize.height + 1 else { continue }
                s.contentView.scroll(to: NSPoint(x: 0, y: (d.frame.height - s.contentSize.height) * to))
                s.reflectScrolledClipView(s.contentView)
            }
        }
        step(2) { window()?.setFrame(NSRect(x: 60, y: 60, width: 1300, height: 900), display: true) }
        step(3) {
            guard let t = SessionsModel.shared.tasks.last(where: { !($0.closed ?? false) }) else { return SelfTest.log("SELFTEST BAD no-task\nSELFTEST done") }
            self.toggle(t.id)
        }
        step(5) { [self] in
            SelfTest.log("SELFTEST page prs=\(page?.prs.count ?? -1) runs=\(page?.runs.count ?? -1) decisions=\(page?.decisions.count ?? -1) reports=\(page?.reports.count ?? -1) shots=\(self.shots.count) error=\(loadError ?? "-")")
            check("closed", SidebarState.shared.isOpen && SidebarState.shared.tab == .task)
            check("no-page", page != nil)
            shot("1-top")
        }
        step(6) { [self] in for r in page?.runs ?? [] { expanded.insert("run-\(r.n)") } }
        step(6.6) { shot("2-runs") }
        step(7.2) { scroll(1) }
        step(8) { shot("3-bottom") }
        // 証拠の画像と、報告の画像を、横のペインのビューワーで開く
        step(8.6) { [self] in
            if let s = self.shots.first(where: { if case .evidence = $0.source { true } else { false } }) { open(s.source, kind: "shot") } else { check("no-evidence", false) }
        }
        step(10.5) {
            check("viewer", Workspace.shared.panes.contains { if case .viewer(let v) = $0.content { v.file?.hasSuffix(".png") ?? false } else { false } })
            check("error", SessionsModel.shared.error == nil)
            shot("4-viewer")
        }
        step(11.2) { [self] in id.map(toggle); check("still-open", !SidebarState.shared.isOpen) }
        // 窓の上の、仕事の題と進み具合を押す
        step(11.6) { [self] in
            let m = SessionsModel.shared, lead = m.tasks.first { $0.id == id }?.lead
            if let s = m.sessions.first(where: { $0.id == lead }) { m.show(s) } else { check("no-lead", false) }
        }
        step(12.6) {
            guard let w = window() else { return }
            for t in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                if let e = NSEvent.mouseEvent(with: t, location: NSPoint(x: w.frame.width / 2, y: w.frame.height - 26), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                                              windowNumber: w.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1) { NSApp.postEvent(e, atStart: false) }
            }
        }
        step(13.6) { check("strip", SidebarState.shared.isOpen && SidebarState.shared.tab == .task); shot("5-strip") }
        step(14.4) { SidebarState.shared.open(.task); window()?.setFrame(NSRect(x: 60, y: 120, width: 460, height: 600), display: true) }
        step(15.6) { shot("6-narrow") }
        step(16.4) { SelfTest.log("SELFTEST done") }
    }
}
#endif

import AppKit
import SwiftUI

// 人がまだ読んでいない出来事を、紙芝居のように1枚ずつめくって見せる(⌘⇧U)。1枚は仕事1つ。答えを待っている質問と、失敗して
// 止まっているものは、仕事に入れずに先に出す。
//
// 読んだことになるのは、人が次へめくった1枚だけ。開いた・見えていた・下へ送った、では、読んだことにしない。本体に送るのは、めくった
// 1枚の出来事の名前だけで、どのキーか・いつかは、送らず、記録にも残さない(だから、ほかの画面と違って ViewerLog にも書かない)。

enum SlidesText {
    static let title = "読んでいない出来事"
    static let close = "閉じる(esc か ⌘⇧U)"
    static let next = "次へ(この1枚を読んだ)", previous = "前へ"
    static let events = "1件ずつの記録", fewer = "記録をたたむ"
    static let unread = "読んでいないに戻す", all = "残りも全部読んだ", undoAll = "全部読んだのを取り消す"
    static let toLead = "タスクリードのペインを開く", openPr = "PR を開く"
    static let none = "読んでいない出来事は無い", finished = "ここまで全部読んだ"
    static let noRepo = "リポジトリの分からないもの", noWork = "チケットの無いもの"
    static let answered = "この質問は、もう答えを待っていない"
    static func more(_ n: Int) -> String { "読んでいるあいだに起きた \(n) 件を見る" }
    static func failed(_ e: String) -> String { "読んだことを記録できなかった(\(e))。次に開くと、また出る" }
    static func unreadable(_ n: Int) -> String { "読めない記録が \(n) つある。そこの出来事は、ここに出ていない" }

    static func stand(_ s: Stand) -> String {
        switch s {
        case .waiting: "あなたの答えを待っている"
        case .failed: "失敗して止まっている"
        case .done: "終わった"
        case .going: "進んでいる"
        }
    }

    static func color(_ s: Stand) -> Color {
        switch s {
        case .waiting: .orange
        case .failed: .red
        case .done: .green
        case .going: .secondary
        }
    }
}

extension Slide {
    var keys: [String] { items.flatMap { $0.events.map(\.key) } }
}

@MainActor final class SlidesState: ObservableObject {
    static let shared = SlidesState()
    @Published private(set) var isOpen = false
    /// めくっている1組。開いているあいだは、届いたものを差し込まない(見ている1枚の位置が動かないように)
    @Published private(set) var deck: [Slide] = []
    /// 何枚目か。`deck` の数と同じなら、終わりの1枚
    @Published private(set) var at = 0
    /// この回に読んだとした1枚
    @Published private(set) var done: Set<String> = []
    /// 1件ずつの記録を出しているか
    @Published private(set) var detailed = false
    /// 読んでいない出来事の数(ツールバー)
    @Published private(set) var count = 0
    @Published private(set) var loading = false
    @Published private(set) var error: String?
    /// 読めなかった記録・出せないもの
    @Published private(set) var unknown: [String] = []
    @Published private(set) var missing = ""
    /// 「全部読んだ」で読んだとしたもの(取り消せるように)
    @Published private(set) var swept: [Slide] = []
    /// めくった向き(動きの向き)
    @Published private(set) var forward = true
    /// 中身を上下に送る頼み
    let scroll = PassthroughSubjectBox()

    var ask: ((ScreenRequestOp) async throws -> Reply)?
    /// 本体に聞かない(試しが、作りものに差し替えるため)
    var held = false
    private var dirty = false, polling: Task<Void, Never>?
    /// 続けてめくったときに、答えの順が入れ替わらないように、1つずつ送る
    private var sending: Task<Void, Never>?
    /// 開き直すたびに増やす(前の回の答えを、いまの1組に当てないように)
    private var turn = 0

    var slide: Slide? { deck.indices.contains(at) ? deck[at] : nil }

    // MARK: 数

    /// 本体から一覧が届いた。何かが変わったかもしれないので、数を聞き直す。
    /// 時間で決めるわけ:数えるには記録を全部読むので、続けて変わるあいだは、20 秒に1度にまとめる。数が少し遅れるだけで、読んだ印は動かない
    func sync(ask: @escaping (ScreenRequestOp) async throws -> Reply) {
        self.ask = ask
        dirty = true
        guard polling == nil, !held else { return }
        polling = Task {
            while dirty {
                dirty = false
                if !isOpen, let u = try? await ask(.unread).unread, !isOpen { count = Int(u.count) }
                try? await Task.sleep(for: .seconds(20))
            }
            polling = nil
        }
    }

    // MARK: 開け閉め

    func toggle() { isOpen ? close() : open() }

    func open() {
        guard !isOpen else { return }
        SwitcherState.closeSearch()
        OverviewState.shared.close()
        KanbanState.shared.close()
        AnswerState.shared.close()
        PicturePick.shared.clear()
        isOpen = true
        SwitcherState.releaseKeys()
        load()
    }

    func close() {
        guard isOpen else { return }
        isOpen = false
        turn += 1
        PicturePick.shared.clear()
        Workspace.shared.refocus()
    }

    /// esc:記録を出していればたたみ、でなければ閉じる
    func escape() {
        if detailed { detailed = false } else { close() }
    }

    /// 読んでいない最初の1枚から見せる
    func load() {
        guard !held else { return }
        turn += 1
        let mine = turn
        (loading, error, deck, at, done, detailed, swept) = (true, nil, [], 0, [], false, [])
        Task {
            // 前の回にめくった分を送り終えてから読む(読んだばかりの1枚が、また出ないように)
            await sending?.value
            do {
                guard let ask else { throw SlidesError.offline }
                guard let u = try await ask(.unread).unread else { throw SlidesError.old }
                guard mine == turn else { return }
                show(u)
            } catch {
                guard mine == turn else { return }
                self.error = error.localizedDescription
            }
            loading = false
        }
    }

    func show(_ u: Unread) {
        (deck, count, unknown, missing) = (u.slides, Int(u.count), u.unknown, u.missing)
    }

    // MARK: めくる

    /// 次へ。見ていた1枚を読んだとする
    func next() {
        guard let s = slide else { return }
        read([s])
        turn(to: at + 1)
    }

    /// 前へ。印は動かさない
    func previous() {
        if at > 0 { turn(to: at - 1) }
    }

    private func turn(to i: Int) {
        (forward, at, detailed) = (i > at, i, false)
    }

    /// 残りも全部読んだ
    func readAll() {
        let rest = deck[min(at, deck.count)...].filter { !done.contains($0.id) }
        guard !rest.isEmpty else { return }
        swept = Array(rest)
        read(swept)
        turn(to: deck.count)
    }

    func undoAll() {
        guard let first = swept.first, let i = deck.firstIndex(where: { $0.id == first.id }) else { return }
        unread(swept)
        swept = []
        turn(to: i)
    }

    /// いまの1枚を、読んでいないに戻す
    func putBack() {
        if let s = slide, done.contains(s.id) { unread([s]) }
    }

    private func read(_ list: [Slide]) {
        let new = list.filter { !done.contains($0.id) }
        guard !new.isEmpty else { return }
        done.formUnion(new.map(\.id))
        send(.unreadRead(ScreenRequestUnreadRead(keys: new.flatMap(\.keys)))) { $0.done.subtract(new.map(\.id)) }
    }

    private func unread(_ list: [Slide]) {
        done.subtract(list.map(\.id))
        send(.unreadBack(ScreenRequestUnreadBack(keys: list.flatMap(\.keys)))) { $0.done.formUnion(list.map(\.id)) }
    }

    private func send(_ op: ScreenRequestOp, failed: @escaping @MainActor (SlidesState) -> Void) {
        guard !held else { return }
        let before = sending, mine = turn
        sending = Task {
            await before?.value
            do {
                guard let ask else { throw SlidesError.offline }
                if let u = try await ask(op).unread { count = Int(u.count) }
            } catch {
                guard mine == turn else { return }
                self.error = SlidesText.failed(error.localizedDescription)
                failed(self)
            }
        }
    }

    // MARK: 1枚の中

    /// ↓:1件ずつの記録を出す。出ていれば、下に送る
    func down() {
        guard slide != nil else { return }
        if detailed { scroll.send(1) } else { detailed = true }
    }

    func up() { scroll.send(-1) }

    func toggleDetail() { detailed.toggle() }

    #if DEBUG
    /// 試しで、頭の1枚に戻す
    func rewind() { (at, done, detailed, swept, error) = (0, [], false, [], nil) }
    #endif
}

/// 上下に送る頼み(1つ下へが 1、上へが -1)
@MainActor final class PassthroughSubjectBox {
    var take: ((Int) -> Void)?
    func send(_ by: Int) { take?(by) }
}

enum SlidesError: LocalizedError {
    case offline, old
    var errorDescription: String? {
        switch self {
        case .offline: "本体につながっていない"
        case .old: "本体が古い版で、読んでいない出来事を返せない"
        }
    }
}

/// ツールバーの印。数を小さく出すだけで、知らせも音も出さない
struct SlidesBadge: View {
    @ObservedObject private var state = SlidesState.shared

    var body: some View {
        Button { state.toggle() } label: {
            if state.count > 0 {
                Label("\(state.count)", systemImage: "tray.full").labelStyle(.titleAndIcon).monospacedDigit()
            } else {
                Label(SlidesText.title, systemImage: "tray")
            }
        }
        .help(state.count > 0 ? "\(SlidesText.title) \(state.count) 件(⌘⇧U)" : "\(SlidesText.none)(⌘⇧U)")
    }
}

/// 窓に重ねる紙芝居。会話と入れ替わりに、窓いっぱいに出す
struct SlidesOverlay: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = SlidesState.shared

    var body: some View {
        ZStack {
            if state.isOpen { SlidesView(model: model).transition(.opacity) }
        }
        .animation(KanbanState.motion, value: state.isOpen)
        .allowsHitTesting(state.isOpen)
    }
}

struct SlidesView: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = SlidesState.shared

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let e = state.error {
                Label(e, systemImage: "exclamationmark.triangle").foregroundStyle(.orange).textSelection(.enabled).padding(.top, 10).padding(.horizontal, 16)
            }
            HStack(spacing: 12) {
                turner("chevron.left", SlidesText.previous + "(←)", state.at > 0) { state.previous() }
                ZStack {
                    if state.loading {
                        ProgressView().controlSize(.small)
                    } else if let s = state.slide {
                        SlideCard(model: model, slide: s).id(s.id).transition(move)
                    } else if state.error == nil || !state.deck.isEmpty {
                        SlidesEnd().transition(move)
                    }
                }
                .frame(maxWidth: 960, maxHeight: .infinity)
                .animation(KanbanState.motion, value: state.at)
                turner("chevron.right", SlidesText.next + "(→)", state.slide != nil) { state.next() }
            }
            .padding(16)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(Color(nsColor: .windowBackgroundColor))
        .background { SlidesKeys().frame(width: 0, height: 0) }
        // すき間を押しても、後ろのペインに届かないように
        .contentShape(Rectangle())
        .onTapGesture {}
        .onExitCommand { state.escape() }
    }

    private var move: AnyTransition {
        .asymmetric(insertion: .move(edge: state.forward ? .trailing : .leading).combined(with: .opacity), removal: .opacity)
    }

    private var header: some View {
        HStack(spacing: 10) {
            Text(SlidesText.title).font(.title3.bold())
            if state.slide != nil { Text("\(state.at + 1) / \(state.deck.count) 枚").foregroundStyle(.secondary).monospacedDigit() }
            if !state.unknown.isEmpty {
                Label(SlidesText.unreadable(state.unknown.count), systemImage: "exclamationmark.triangle").foregroundStyle(.orange).lineLimit(1)
                    .help(state.unknown.joined(separator: "\n"))
            }
            Spacer(minLength: 0)
            if state.slide != nil { Button(SlidesText.all) { state.readAll() }.fixedSize() }
            Button(SlidesText.close, systemImage: "xmark") { state.close() }.labelStyle(.iconOnly).help(SlidesText.close)
        }
        .padding(.horizontal, 16).padding(.vertical, 12)
    }

    private func turner(_ image: String, _ help: String, _ on: Bool, _ act: @escaping () -> Void) -> some View {
        Button(help, systemImage: image, action: act).labelStyle(.iconOnly).buttonStyle(.borderless).controlSize(.extraLarge)
            .font(.title).disabled(!on).help(help)
    }
}

/// 1枚
private struct SlideCard: View {
    @ObservedObject var model: SessionsModel
    let slide: Slide
    @ObservedObject private var state = SlidesState.shared
    @State private var place = ScrollPosition(edge: .top)
    @State private var offset: CGFloat = 0

    /// 答えを待っている質問(答えたら、本体の一覧から消える)
    private var ask: Ask? { slide.ask.flatMap { id in model.asks.first { $0.id == id } } }
    private var lead: SessionView? {
        slide.task.flatMap { t in model.tasks.first { $0.id == t }?.lead }.flatMap { id in model.sessions.first { $0.id == id } }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            // どのリポジトリの、どの仕事の話か。どの1枚でも、同じ所に、同じ大きさで出す
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Label(slide.repo ?? SlidesText.noRepo, systemImage: "folder").foregroundStyle(.secondary).fixedSize()
                Text("›").foregroundStyle(.secondary)
                Text(slide.work ?? SlidesText.noWork).fontWeight(.bold).foregroundStyle(slide.work == nil ? .secondary : .primary)
                    .lineLimit(2).textSelection(.enabled)
                Spacer(minLength: 0)
            }
            .font(.title2)
            HStack(spacing: 8) {
                Text(SlidesText.stand(slide.stand)).font(.title3.bold()).foregroundStyle(SlidesText.color(slide.stand))
                Spacer(minLength: 0)
                if state.done.contains(slide.id) { Button(SlidesText.unread) { state.putBack() }.fixedSize() }
                if let s = lead { Button(SlidesText.toLead) { state.close(); model.show(s) }.fixedSize() }
            }
            if ask == nil, let t = slide.title, !t.isEmpty {
                Text(t).font(.title.bold()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    if let ask { AskCard(model: model, ask: ask) } else if slide.ask != nil { Text(SlidesText.answered).foregroundStyle(.secondary) }
                    // 質問そのものを出していれば、「人に聞いた」だけの行は要らない
                    ForEach(ask != nil && !state.detailed ? [] : slide.items, id: \.id) { SlideItemView(item: $0, alone: slide.title != nil, detailed: state.detailed) }
                }
                .frame(maxWidth: .infinity, alignment: .topLeading)
            }
            .scrollPosition($place)
            .onScrollGeometryChange(for: CGFloat.self) { $0.contentOffset.y } action: { offset = $1 }
            HStack(spacing: 16) {
                hint("→", SlidesText.next)
                hint("←", SlidesText.previous)
                Spacer(minLength: 0)
                Button { state.toggleDetail() } label: { state.detailed ? hint("esc", SlidesText.fewer) : hint("↓", SlidesText.events) }.buttonStyle(.plain)
            }
            .font(.callout)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(Color(nsColor: .controlBackgroundColor)))
        .environment(\.openURL, OpenURLAction { url in
            NoticeText.open(url)
            return .handled
        })
        .onAppear { state.scroll.take = { by in place.scrollTo(y: max(0, offset + CGFloat(by) * 120)) } }
    }

    private func hint(_ key: String, _ what: String) -> some View {
        HStack(spacing: 6) {
            Text(key).fontWeight(.semibold).padding(.horizontal, 7).padding(.vertical, 2)
                .background(RoundedRectangle(cornerRadius: 5, style: .continuous).fill(.quaternary))
            Text(what).foregroundStyle(.secondary)
        }
        .contentShape(Rectangle())
    }
}

/// 1枚の中の、PR・質問・チケット・ステップなど1つ
private struct SlideItemView: View {
    let item: SlideItem
    /// 1枚の題と同じなので、題を繰り返さない
    let alone: Bool
    let detailed: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Circle().fill(SlidesText.color(item.stand)).frame(width: 8, height: 8).accessibilityLabel(SlidesText.stand(item.stand))
                Text(item.label).foregroundStyle(.secondary).fixedSize()
                if !alone { Text(item.title).fontWeight(.medium).lineLimit(2).textSelection(.enabled) }
                Spacer(minLength: 8)
                if let url = item.url.flatMap(URL.init(string:)) { Link(SlidesText.openPr, destination: url).fixedSize() }
                if let last = item.events.last { Text(ShortTime.text(last.atMs)).foregroundStyle(.secondary).monospacedDigit().fixedSize() }
            }
            if detailed {
                ForEach(item.events, id: \.key) { e in
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Text(ShortTime.text(e.atMs)).foregroundStyle(.secondary).monospacedDigit().fixedSize()
                        Text(e.text).fixedSize()
                        if let n = e.note { Text(n).foregroundStyle(.secondary).textSelection(.enabled) }
                    }
                    .padding(.leading, 16)
                }
            } else {
                Text(Self.trail(item)).foregroundStyle(.secondary).padding(.leading, 16)
                // 知らせと答えは、中身が無いと何のことか分からない
                if let n = item.events.last?.note { Text(n).lineLimit(3).textSelection(.enabled).padding(.leading, 16) }
            }
        }
        // 1枚だけを大きく見せる画面なので、一覧より大きい字にする
        .font(.title3)
    }

    /// 起きたことの並び(「開いた → CI が通った」)。続けて同じなら、回数を添える
    static func trail(_ item: SlideItem) -> String {
        var out: [(String, Int)] = []
        for e in item.events {
            if out.last?.0 == e.text { out[out.count - 1].1 += 1 } else { out.append((e.text, 1)) }
        }
        return out.map { $1 > 1 ? "\($0)(\($1) 回)" : $0 }.joined(separator: " → ")
    }
}

/// 終わりの1枚
private struct SlidesEnd: View {
    @ObservedObject private var state = SlidesState.shared

    var body: some View {
        VStack(spacing: 14) {
            Image(systemName: "tray").font(.largeTitle).foregroundStyle(.secondary)
            Text(state.deck.isEmpty ? SlidesText.none : SlidesText.finished).font(.title2.bold())
            if !state.swept.isEmpty { Button(SlidesText.undoAll) { state.undoAll() } }
            // 読み終えたのに残っているのは、開いたあとに起きたもの
            else if state.count > 0, !state.deck.isEmpty { Button(SlidesText.more(state.count)) { state.load() }.buttonStyle(.borderedProminent) }
            if !state.missing.isEmpty { Text(state.missing).font(.callout).foregroundStyle(.secondary) }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// 開いているあいだの、キーの受け手(答えの欄に書いているあいだは、欄が受ける)
private struct SlidesKeys: NSViewRepresentable {
    func makeNSView(context: Context) -> KeyView { KeyView() }
    func updateNSView(_ v: KeyView, context: Context) {}

    final class KeyView: NSView {
        private var watch: NSKeyValueObservation?
        override var acceptsFirstResponder: Bool { true }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            watch = nil
            guard let window, SlidesState.shared.isOpen else { return }
            window.makeFirstResponder(self)
            // 書いていた欄が消えたときと、Tab で後ろのペインに移ったときは、受け直す(見えないターミナルに字が入らないように)
            watch = window.observe(\.firstResponder) { [weak self] _, _ in
                MainActor.assumeIsolated {
                    DispatchQueue.main.async {
                        guard let self, SlidesState.shared.isOpen, !SwitcherState.searching, let w = self.window else { return }
                        let r = w.firstResponder
                        if r == nil || r === w || r is TerminalNSView || r is FocusSink.SinkView || PaneContent.holds(r) { w.makeFirstResponder(self) }
                    }
                }
            }
        }

        override func keyDown(with event: NSEvent) {
            let state = SlidesState.shared
            switch event.keyCode {
            case 53: state.escape()
            // 押しっぱなしで、読んでいない何枚もを、読んだことにしない
            case 124: if !event.isARepeat { state.next() }
            case 123: state.previous()
            case 125: state.down()
            case 126: state.up()
            default: break
            }
        }
    }
}

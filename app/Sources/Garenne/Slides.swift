import AppKit
import GarenneLogic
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
    static let replied = "答えた", closed = "答えを待っていない"
    static let choose = "選ぶ", send = "答える"
    static let events = "1件ずつの記録", fewer = "記録をたたむ"
    static let unread = "読んでいないに戻す", all = "残りも全部読んだ", undoAll = "全部読んだのを取り消す"
    static let toLead = "タスクリードのペインを開く", openPr = "PR を開く"
    static let none = "読んでいない出来事は無い", finished = "ここまで全部読んだ"
    static let answered = "この質問は、もう答えを待っていない", lost = "本体とつながっていないので、いまは答えられない(まだ待っているかも分からない)"
    static func left(_ n: Int) -> String { "ここまで。読んでいないものが \(n) 枚残っている" }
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
    /// 何枚目を見ていて、どれを読んだとしたか(めくり方の決まりは SlideDeck)
    @Published private(set) var run = SlideDeck()
    /// 読んでいない出来事の数(ツールバー)
    @Published private(set) var count = 0
    @Published private(set) var loading = false
    @Published private(set) var error: String?
    /// 読めなかった記録・出せないもの
    @Published private(set) var unknown: [String] = []
    @Published private(set) var missing = ""
    /// 「くわしく」を開いている質問(めくると閉じる)
    @Published var unfolded: String?
    /// 質問ごとの、ここで答えたものと、書く欄(聞き直されたら、前の答えは消える)
    private(set) var memories: [String: AskMemory] = [:]
    /// 番号で選ぶたびに増える。選んだ所が見えるまで送る
    @Published private(set) var chosen = 0
    /// 中身を上下に送る頼み
    let scroll = PassthroughSubjectBox()

    var ask: ((ScreenRequestOp) async throws -> Reply)?
    /// 本体に聞かない(試しが、作りものに差し替えるため)
    var held = false
    private var dirty = false, polling: Task<Void, Never>?
    /// 続けてめくったときに、答えの順が入れ替わらないように、1つずつ送る
    private var sending: Task<Void, Never>?
    /// 送って、答えを待っている印の数
    @Published private var waiting = 0
    /// 開き直すたびに増やす(前の回の答えを、いまの1組に当てないように)
    private var turn = 0

    var slide: Slide? { run.page == nil ? nil : deck[run.at] }

    /// 開いたあとに起きた、ここに無い出来事の数
    var newer: Int { run.newer(count: count, settled: waiting == 0) }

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
                // 開いているあいだも、数だけは直す(終わりの1枚で、新しく起きたものを出せるように)。めくった印を送っている途中なら、その答えに任せる
                if let u = try? await ask(.unread).unread, waiting == 0 { count = Int(u.count) }
                try? await Task.sleep(for: .seconds(20))
            }
            polling = nil
        }
    }

    // MARK: 開け閉め

    /// 上に重ねたもの(ショートカットの一覧など)だけが残らないように、先に閉じる
    func toggle() {
        SwitcherState.closeSearch()
        isOpen ? close() : open()
    }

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
        unfolded = nil
        turn += 1
        PicturePick.shared.clear()
        Workspace.shared.refocus()
    }

    /// esc:記録を出していればたたみ、でなければ閉じる
    func escape() {
        if run.escape() { close() }
    }

    /// 読んでいない最初の1枚から見せる
    func load() {
        guard !held else { return }
        turn += 1
        let mine = turn
        (loading, error, deck, run, unfolded) = (true, nil, [], SlideDeck(), nil)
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
        run = SlideDeck(deck.map { .init(id: $0.id, keys: $0.keys) })
        memories = Dictionary(deck.compactMap(\.ask).map { ($0, AskMemory($0, .shared)) }) { a, _ in a }
    }

    // MARK: めくる

    func next(held: Bool = false) {
        let at = run.at
        send(run.next(held: held))
        if run.at != at { unfolded = nil }
    }
    func previous() {
        run.previous()
        unfolded = nil
    }
    func readAll() {
        send(run.readAll())
        unfolded = nil
    }
    func undoAll() {
        send(run.undoAll())
        unfolded = nil
    }
    func putBack() { send(run.putBack()) }

    private func send(_ m: SlideDeck.Mark?) {
        guard let m, !held else { return }
        let before = sending, mine = turn
        waiting += 1
        sending = Task {
            await before?.value
            defer { waiting -= 1 }
            do {
                guard let ask else { throw SlidesError.offline }
                let op: ScreenRequestOp = m.read ? .unreadRead(ScreenRequestUnreadRead(keys: m.keys)) : .unreadBack(ScreenRequestUnreadBack(keys: m.keys))
                if let u = try await ask(op).unread { count = Int(u.count) }
            } catch {
                guard mine == turn else { return }
                self.error = SlidesText.failed(error.localizedDescription)
                run.revert(m)
            }
        }
    }

    // MARK: 1枚の中

    /// ↓:1件ずつの記録を出す。出ていれば、下に送る
    func down() { if run.down() { scroll.send(1) } }
    func up() { scroll.send(-1) }
    /// 見ている1枚の質問の、`n` 番目を選ぶ(答えるまでは送らない)
    func choose(_ n: Int) {
        let model = SessionsModel.shared
        guard let a = model.asks.first(where: { $0.id == slide?.ask }), a.choices.indices.contains(n - 1), model.drafts[a.id]?.sending != true else { return }
        let c = a.choices[n - 1]
        model.drafts[a.id, default: AskDraft()].choice = c.key
        // 文の要るものは、そのまま書けるように
        if let m = memories[a.id], c.text != nil {
            m.field = c.key == AskDraft.other ? .note : .text
            m.writes += 1
        }
        chosen += 1
    }
    /// 見ている1枚の質問に、選んだもので答える
    func answer() {
        let model = SessionsModel.shared
        guard let a = model.asks.first(where: { $0.id == slide?.ask }), AnswerState.ready(a, model.drafts[a.id]) else { return }
        answer(a)
    }
    /// 答える。通らなかったときに、その質問の1枚が見えていなければ、ここか、窓の下に出す(1枚の中には、質問のほうが出す)
    func answer(_ a: Ask) {
        let model = SessionsModel.shared
        model.answer(a) { [weak self] why in
            guard let self, !(isOpen && slide?.ask == a.id) else { return }
            if isOpen { error = AnswerText.again(why) } else { model.error = AnswerText.again(why) }
        }
    }
    /// 見ている1枚の質問の「くわしく」を、開く・閉じる
    func toggleUnfolded() {
        guard let id = slide?.ask else { return }
        unfolded = unfolded == id ? nil : id
    }
    func toggleDetail() { run.toggleDetail() }

    #if DEBUG
    /// 試しで、頭の1枚に戻す
    func rewind() { (run, error) = (SlideDeck(run.pages), nil) }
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

/// ツールバーの印。数を小さく出すだけで、通知も音も出さない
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
                turner("chevron.left", SlidesText.previous + "(←)", state.run.canGoBack) { state.previous() }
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
                .animation(KanbanState.motion, value: state.run.at)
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
        .asymmetric(insertion: .move(edge: state.run.forward ? .trailing : .leading).combined(with: .opacity), removal: .opacity)
    }

    private var header: some View {
        HStack(spacing: 10) {
            Text(SlidesText.title).font(.title3.bold())
            if let n = SlideWords.position(state.run) { Text(n).foregroundStyle(.secondary).monospacedDigit() }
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
    @State private var spot = ScrollPosition(edge: .top)
    @State private var offset: CGFloat = 0
    /// 中身を出しているところの高さ
    @State private var height: CGFloat = 0

    /// 答えを待っている質問(答えたら、本体の一覧から消える)
    private var ask: Ask? { slide.ask.flatMap { id in model.asks.first { $0.id == id } } }
    /// 質問の1枚で、もう答えていれば、その答え
    private var past: AnsweredAsk? { ask == nil ? slide.ask.flatMap { state.memories[$0]?.answered } : nil }
    /// 自分で答えたものは、つながりが切れても、答えたと分かっている
    private var asking: SlideAsk { past != nil ? .gone : .of(asks: slide.ask != nil, listed: ask != nil, linked: model.linked) }
    private var lead: SessionView? {
        slide.task.flatMap { t in model.tasks.first { $0.id == t }?.lead }.flatMap { id in model.sessions.first { $0.id == id } }
    }

    var body: some View {
        let place = SlideWords.place(repo: slide.repo, work: slide.work)
        VStack(alignment: .leading, spacing: 12) {
            // どのリポジトリの、どの仕事の話か。どの1枚でも、同じ所に、同じ大きさで出す
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Label(place.repo, systemImage: "folder").foregroundStyle(.secondary).fixedSize()
                Text("›").foregroundStyle(.secondary)
                Text(place.work).fontWeight(.bold).foregroundStyle(slide.work == nil ? .secondary : .primary)
                    .lineLimit(2).textSelection(.enabled)
                Spacer(minLength: 0)
            }
            .font(.title2)
            HStack(spacing: 8) {
                // 質問の1枚は、めくったときでなく、いま待っているかで書く
                let gone = asking == .gone
                Text(gone ? (past == nil ? SlidesText.closed : SlidesText.replied) : SlidesText.stand(slide.stand))
                    .font(.title3.bold()).foregroundStyle(gone ? (past == nil ? .secondary : .green) : SlidesText.color(slide.stand))
                Spacer(minLength: 0)
                if state.run.isDone { Button(SlidesText.unread) { state.putBack() }.fixedSize() }
                if let s = lead { Button(SlidesText.toLead) { state.close(); model.show(s) }.fixedSize() }
            }
            if ask == nil, past == nil, let t = slide.title, !t.isEmpty {
                Text(t).font(.title.bold()).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
            ScrollViewReader { proxy in ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    switch asking {
                    case .open: if let ask { AskCard(model: model, ask: ask, memory: state.memories[ask.id], writes: state.memories[ask.id]?.writes ?? 0, send: { state.answer(ask) }, large: true,
                                                             unfolded: Binding(get: { state.unfolded == ask.id }, set: { state.unfolded = $0 ? ask.id : nil })) }
                    case .gone:
                        if let past {
                            // 答える前と同じ所に、同じ大きさで残す
                            VStack(alignment: .leading, spacing: 12) {
                                Text(past.question).font(.title2.weight(.semibold)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                                if let b = past.full.brief ?? past.full.background { NoticeBody(text: b, cwd: model.cwd(of: past.full)) }
                                AnsweredChoices(one: past)
                            }
                        } else { Text(SlidesText.answered).foregroundStyle(.secondary) }
                    case .unknown: Text(SlidesText.lost).foregroundStyle(.orange)
                    case .none: EmptyView()
                    }
                    // 質問そのものを出していれば、「人に聞いた」だけの行は要らない
                    ForEach((ask != nil || past != nil) && !state.run.detailed ? [] : slide.items, id: \.id) { SlideItemView(item: $0, alone: slide.title != nil, detailed: state.run.detailed) }
                }
                .frame(maxWidth: .infinity, alignment: .topLeading)
            }
            .scrollPosition($spot)
            .onScrollGeometryChange(for: CGFloat.self) { $0.contentOffset.y } action: { offset = $1 }
            // 開いたときに、選択肢と「答える」まで見えるくらいの大きさにする(画像は、押すと大きく見られる)
            .environment(\.pictureCap, height * 0.4)
            .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { height = $0 }
            .onChange(of: state.chosen) { proxy.scrollTo(AskCard.choicesID) }
            }
            HStack(spacing: 16) {
                hint("→", SlidesText.next)
                hint("←", SlidesText.previous)
                if ask != nil {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 16) {
                            hint("1〜9", SlidesText.choose)
                            hint(CommandKey.send.label, SlidesText.send)
                        }
                        Color.clear.frame(width: 0, height: 0)
                    }
                }
                Spacer(minLength: 0)
                Button { state.toggleDetail() } label: { state.run.detailed ? hint("esc", SlidesText.fewer) : hint("↓", SlidesText.events) }.buttonStyle(.plain)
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
        .onAppear { state.scroll.take = { by in spot.scrollTo(y: max(0, offset + CGFloat(by) * 120)) } }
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
                Text(SlideWords.trail(item.events.map(\.text))).foregroundStyle(.secondary).padding(.leading, 16)
                // 通知と答えは、中身が無いと何のことか分からない
                if let n = item.events.last?.note { Text(n).lineLimit(3).textSelection(.enabled).padding(.leading, 16) }
            }
        }
        // 1枚だけを大きく見せる画面なので、一覧より大きい字にする
        .font(.title3)
    }
}

/// 終わりの1枚
private struct SlidesEnd: View {
    @ObservedObject private var state = SlidesState.shared

    var body: some View {
        VStack(spacing: 14) {
            Image(systemName: "tray").font(.largeTitle).foregroundStyle(.secondary)
            Text(state.deck.isEmpty ? SlidesText.none : state.run.left > 0 ? SlidesText.left(state.run.left) : SlidesText.finished).font(.title2.bold())
            if !state.run.swept.isEmpty { Button(SlidesText.undoAll) { state.undoAll() } }
            if state.newer > 0 { Button(SlidesText.more(state.newer)) { state.load() }.buttonStyle(.borderedProminent) }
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
        private var keys: Any?
        /// 載っていた窓
        private weak var left: NSWindow?
        override var acceptsFirstResponder: Bool { true }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            watch = nil
            keys.map(NSEvent.removeMonitor)
            keys = nil
            guard let window else {
                // 消えていく動きの終わりに、受け手のまま外れたら、ペインに受け直させる(ほかが受けていれば、奪わない)
                DispatchQueue.main.async { [weak left] in
                    if let left, left.firstResponder === left, !SwitcherState.takesKeys { Workspace.shared.refocus() }
                }
                return
            }
            left = window
            guard SlidesState.shared.isOpen else { return }
            window.makeFirstResponder(self)
            // 文を選んでいるあいだは、その文がキーを受けている。そのときも、めくるキーは効くようにする
            keys = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] e in
                MainActor.assumeIsolated { self?.reading(e) ?? false } ? nil : e
            }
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

        /// 書けない文を選んでいるあいだのキーか(⇧ と一緒なら、選ぶところを伸ばすので、文に任せる)
        private func reading(_ e: NSEvent) -> Bool {
            guard SlidesState.shared.isOpen, !SwitcherState.searching, let w = window, e.window === w,
                  w.attachedSheet == nil, let r = w.firstResponder as? NSView, r !== self, !(r is TerminalNSView), !(r is NSControl),
                  (r as? NSText)?.isEditable != true, !(r is NSTextInputClient && !(r is NSText)) else { return false }
            return Self.take(e)
        }

        override func keyDown(with event: NSEvent) { _ = Self.take(event) }

        /// ⌘↩:ひとことを書いている途中でも、答える
        override func performKeyEquivalent(with e: NSEvent) -> Bool {
            // 手前にほかの画面が重なっているあいだは、後ろの質問に答えない
            guard SlidesState.shared.isOpen, !SwitcherState.searching,
                  AskKey(chars: e.charactersIgnoringModifiers, modifiers: e.modifierFlags) == .send else { return super.performKeyEquivalent(with: e) }
            // 変換の途中の文は、まだ書きかけに入っていない。欠けたまま送らないように、変換を終えるのを待つ
            if (window?.firstResponder as? NSTextView)?.hasMarkedText() == true { return false }
            if !e.isARepeat { SlidesState.shared.answer() }
            return true
        }

        /// 閉じていくあいだに届いたキーでは、めくらない
        private static func take(_ e: NSEvent) -> Bool {
            let state = SlidesState.shared
            let modified = !e.modifierFlags.isDisjoint(with: [.command, .control, .option, .shift])
            guard state.isOpen, let k = SlideKey(code: e.keyCode, chars: e.charactersIgnoringModifiers, held: e.isARepeat, modified: modified) else { return false }
            switch k {
            case .next(let held): state.next(held: held)
            case .previous: state.previous()
            case .down: state.down()
            case .up: state.up()
            case .choose(let n): state.choose(n)
            case .detail: state.toggleUnfolded()
            case .escape: state.escape()
            }
            return true
        }
    }
}

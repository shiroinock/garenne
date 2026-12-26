import AppKit
import SwiftUI

// 窓口に届いた知らせの一覧(設計の文書(非公開)の「5. 画面」)。どのペインを見ていても、ツールバーの印か ⌘⇧I で窓の右に重ねて出す。
// 見せるだけで、窓口が読んだか(本体の記録)は変えない。人が見たかは、画面が別に覚える。

extension RecentNotice: Identifiable {
    var id: UInt64 { seq }
    var isQuestion: Bool { kind == .question }

    var kindName: String {
        switch kind {
        case .report: "報告"
        case .question: "質問"
        case .info: "知らせ"
        }
    }

    /// 誰からか。ID は出さない(終わって一覧から外れたものも、本体が添えた役と題で示す)
    @MainActor func sender(_ model: SessionsModel) -> String {
        guard let role else { return title.map { "「\($0)」の\(model.name(of: from))" } ?? model.name(of: from) }
        return title.map { "「\($0)」の\(RoleName.label(role))" } ?? RoleName.label(role)
    }

    /// 本文の頭の1行(印を外したもの)
    var headline: String {
        let line = body.split(whereSeparator: \.isNewline).first { $0.contains { !$0.isWhitespace && $0 != "#" } }
        return line.map { String(NoticeText.make(String($0), links: false).characters) } ?? ""
    }
}

/// 窓口に届いた知らせと、一覧を出しているか
@MainActor
final class InboxState: ObservableObject {
    static let shared = InboxState()
    @Published private(set) var isOpen = false
    /// 新しいものから
    @Published private(set) var items: [RecentNotice] = []
    /// 人も窓口も、まだ読んでいない件数(窓口が読めば、要ることは窓口が人に伝えるので、数えない)
    @Published private(set) var unseen: UInt64 = 0
    /// 届いたばかりで、小さく出しているもの
    @Published private(set) var toast: RecentNotice?
    /// 一覧を開いたときに、まだ見ていなかったもの(ここから後ろに「新しい」の印を付ける)
    @Published private(set) var freshFrom: UInt64 = 0
    /// タスクごとにまとめるか
    @Published var grouped = false
    /// 全部を出している、長い本文
    @Published var expanded: Set<UInt64> = []

    /// 画面の側で覚えること
    private struct Saved: Codable {
        /// いちばん新しい窓口(窓口がいなくなっても、届いていたものを見せ続ける)
        var desk: String?
        /// 宛て先ごとの、人が見たところ(この番号より前は見た)
        var seen: [String: UInt64] = [:]
    }

    private var saved: Saved
    private var status: Status?
    private var retry: Task<Void, Never>?
    private var hide: Task<Void, Never>?
    /// 小さく出すのは、この番号から後ろ(画面を立ち上げる前に届いていたものは出さない)
    private var toastFrom: UInt64?
    private static var file: String { Launch.stateDir() + "/inbox-seen.json" }
    private static let limit: UInt32 = 100

    private init() {
        saved = FileManager.default.contents(atPath: Self.file).flatMap { try? JSONDecoder().decode(Saved.self, from: $0) } ?? Saved()
    }

    private func save() {
        guard let d = try? JSONEncoder().encode(saved) else { return }
        try? Launch.privateDir(Launch.stateDir())
        try? d.write(to: URL(fileURLWithPath: Self.file), options: .atomic)
    }

    /// 本体から一覧が届いた。窓口の知らせの様子が変わっていれば読み直す
    func sync(_ sessions: [SessionView], ask: @escaping (ScreenRequestOp) async throws -> Reply) {
        guard let id = sessions.first(where: { $0.role == .desk })?.id ?? saved.desk else { return }
        if saved.desk != id {
            saved.desk = id
            save()
        }
        // 記録から外れた窓口は、数が分からないので、覚えているところまでにする
        let st = sessions.first { $0.id == id }?.status
            ?? Status(arrived: 0, given: 0, held: false, read: 0, session: id)
        guard st != status || retry != nil else { return }
        if status?.session != id {
            items = []
            expanded = []
            toast = nil
            toastFrom = nil
        }
        status = st
        // 初めて見る窓口は、窓口が読んだところまでを、見たものとする
        if saved.seen[id] == nil {
            saved.seen[id] = st.read
            save()
        }
        count()
        retry?.cancel()
        retry = nil
        Task {
            do {
                let r = try await ask(.recent(ScreenRequestRecent(limit: Self.limit, session: id)))
                // 読んでいるあいだに変わっていれば、あとの答えを使う
                guard status == st, let got = r.recent else { return }
                show(got, id)
            } catch {
                guard status == st else { return }
                // 一覧は変わったときにしか届かないので、間を置いて読み直す
                retry = Task {
                    try? await Task.sleep(nanoseconds: 2_000_000_000)
                    if !Task.isCancelled { sync(sessions, ask: ask) }
                }
            }
        }
    }

    private func show(_ got: [RecentNotice], _ id: String) {
        items = got
        let next = (got.first?.seq).map { $0 + 1 } ?? 0
        if let from = toastFrom, !isOpen, let n = got.first(where: { $0.seq >= from && $0.from != "human" }) {
            pop(n)
        }
        toastFrom = max(toastFrom ?? 0, next)
        if isOpen { markSeen() }
        count()
    }

    private func count() {
        guard let status else { return }
        // 一覧にあるもの(最近の分)だけを数える。全部の数から引く形にすると、窓口が終わって数が分からないときに、読んだものまで戻る
        let from = saved.seen[status.session] ?? 0
        unseen = UInt64(items.count { $0.seq >= from && !$0.read })
    }

    private func markSeen() {
        guard let status, let n = items.first, n.seq + 1 > saved.seen[status.session] ?? 0 else { return }
        saved.seen[status.session] = n.seq + 1
        save()
        count()
    }

    /// 数秒だけ小さく出す(続けて届いたら、新しいものに替える)
    private func pop(_ n: RecentNotice) {
        toast = n
        hide?.cancel()
        hide = Task {
            try? await Task.sleep(nanoseconds: 6_000_000_000)
            if !Task.isCancelled { toast = nil }
        }
    }

    func toggle() { isOpen ? close() : open() }

    func open() {
        guard !isOpen else { return }
        SwitcherState.shared.close()
        OverviewState.shared.close()
        BoardState.shared.close()
        WaitingState.shared.isOpen = false
        toast = nil
        freshFrom = status.flatMap { saved.seen[$0.session] } ?? 0
        isOpen = true
        markSeen()
        // esc で閉じられるように、キーは一覧が受ける(esc が、後ろのエージェントを割り込まないように)。ペインを押せば、
        // 一覧を出したまま、そのペインで打てる
        SwitcherState.releaseKeys()
        // 閉じた画面がペインに戻そうとした受け手は、もう戻したことにする(あとからターミナルが、一覧からキーを奪わないように)
        TerminalStore.shared.focusHandled = Workspace.shared.focusMoves
    }

    func close() {
        guard isOpen else { return }
        isOpen = false
        expanded = []
        Workspace.shared.refocus()
    }
}

/// ツールバーの、窓口に届いた知らせの印
struct InboxBadge: View {
    @ObservedObject private var state = InboxState.shared

    var body: some View {
        Button { state.toggle() } label: {
            if state.unseen > 0 {
                Label("\(state.unseen)", systemImage: "tray.full.fill").labelStyle(.titleAndIcon).foregroundStyle(.tint)
            } else {
                Label("窓口に届いた知らせ", systemImage: "tray")
            }
        }
        .help(state.unseen > 0 ? "窓口に届いた知らせ(まだ読んでいないもの \(state.unseen) 件)⌘⇧I" : "窓口に届いた知らせ(⌘⇧I)")
    }
}

/// 窓に重ねる、届いたばかりの知らせと、一覧
struct InboxOverlay: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = InboxState.shared

    var body: some View {
        if state.isOpen {
            SidePanel(close: { state.close() }) { InboxPanel(model: model) }
        } else if let n = state.toast {
            VStack {
                HStack {
                    Spacer(minLength: 0)
                    InboxToast(notice: n, model: model)
                }
                Spacer(minLength: 0)
            }
            .padding(12)
        }
    }
}

/// 届いたばかりの知らせ。押すと一覧を開く
private struct InboxToast: View {
    let notice: RecentNotice
    @ObservedObject var model: SessionsModel

    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: notice.isQuestion ? "questionmark.bubble.fill" : "tray.and.arrow.down.fill")
                .foregroundStyle(notice.isQuestion ? AnyShapeStyle(.orange) : AnyShapeStyle(.tint))
            VStack(alignment: .leading, spacing: 2) {
                Text("\(notice.sender(model))から\(notice.kindName)").font(.callout.bold()).lineLimit(1).truncationMode(.middle)
                Text(notice.headline).font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
        .frame(maxWidth: 380, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(.regularMaterial))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color(nsColor: .separatorColor)))
        .contentShape(Rectangle())
        .onTapGesture { InboxState.shared.open() }
    }
}

/// 窓の右に重ねる一覧の枠(窓口に届いた知らせと、チケット)
struct SidePanel<Content: View>: View {
    let close: @MainActor () -> Void
    /// 増えるたびに、キーを受け直す
    var keyMoves = 0
    @ViewBuilder let content: Content

    var body: some View {
        GeometryReader { geo in
            content
                .background(PanelKeys(close: close, moves: keyMoves).frame(width: 0, height: 0))
                .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(.regularMaterial))
                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Color(nsColor: .separatorColor)))
                .shadow(radius: 12, y: 4)
                // 隙間を押しても、後ろのペインに届かないように
                .contentShape(Rectangle())
                .onTapGesture {}
                .onExitCommand(perform: close)
                .environment(\.openURL, OpenURLAction { url in
                    NoticeText.open(url)
                    return .handled
                })
                .frame(width: min(500, geo.size.width - 16), height: geo.size.height - 16)
                .frame(maxWidth: .infinity, alignment: .trailing)
                .padding(8)
        }
    }
}

private struct InboxPanel: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = InboxState.shared

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Text("窓口に届いた知らせ").font(.headline)
                Spacer(minLength: 0)
                Toggle("タスクごと", isOn: $state.grouped).toggleStyle(.button).controlSize(.small)
                Button { state.close() } label: { Image(systemName: "xmark") }.buttonStyle(.plain).help("閉じる(esc)")
            }
            .padding(12)
            Divider()
            if state.items.isEmpty {
                Text("まだ届いていない").foregroundStyle(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        if state.grouped {
                            ForEach(groups, id: \.key) { g in
                                Text("\(g.title) · \(g.items.count) 件").font(.callout.bold()).padding(.top, 6)
                                ForEach(g.items) { InboxCard(notice: $0, model: model) }
                            }
                        } else {
                            ForEach(state.items) { InboxCard(notice: $0, model: model) }
                        }
                    }
                    .padding(12)
                }
            }
        }
    }

    /// タスクごと(新しい知らせのあったタスクから)。タスクの外のものは、まとめて1つ
    private var groups: [(key: String, title: String, items: [RecentNotice])] {
        var out: [(key: String, title: String, items: [RecentNotice])] = []
        for n in state.items {
            let key = n.task ?? ""
            if let i = out.firstIndex(where: { $0.key == key }) { out[i].items.append(n) } else {
                out.append((key, n.title ?? "タスクの外", [n]))
            }
        }
        return out
    }
}

private struct InboxCard: View {
    let notice: RecentNotice
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = InboxState.shared

    var body: some View {
        let long = notice.body.count > 400 || notice.body.count(where: \.isNewline) > 7
        let open = state.expanded.contains(notice.seq)
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                if notice.seq >= state.freshFrom { Circle().fill(.tint).frame(width: 7, height: 7).help("前に開いたあとに届いた") }
                Label(notice.kindName, systemImage: notice.isQuestion ? "questionmark.bubble.fill" : notice.kind == .report ? "doc.text" : "info.circle")
                    .font(.caption.bold()).foregroundStyle(notice.isQuestion ? .orange : .secondary).fixedSize()
                Text(notice.sender(model)).font(.callout.weight(.semibold)).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                Text(InboxTime.text(notice.atMs)).font(.caption).foregroundStyle(.secondary).fixedSize()
            }
            NoticeBody(text: notice.body, cwd: notice.cwd, expand: long && !open ? { state.expanded.insert(notice.seq) } : nil)
            HStack(spacing: 12) {
                if long {
                    Button(open ? "たたむ" : "全部を出す") {
                        if open { state.expanded.remove(notice.seq) } else { state.expanded.insert(notice.seq) }
                    }
                }
                if let s = model.sessions.first(where: { $0.id == notice.from }) {
                    Button("ペインに移る") {
                        state.close()
                        model.show(s)
                    }
                }
                Spacer(minLength: 0)
                Text(notice.read ? "窓口が読んだ" : "窓口はまだ読んでいない").foregroundStyle(.secondary)
            }
            .buttonStyle(.link).font(.caption)
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous)
            .fill(notice.isQuestion ? AnyShapeStyle(Color.orange.opacity(0.14)) : AnyShapeStyle(.quaternary.opacity(0.5))))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous)
            .strokeBorder(notice.isQuestion ? Color.orange.opacity(0.6) : .clear))
    }
}

enum InboxTime {
    /// 今日なら時刻だけ、ほかは日付も
    static func text(_ ms: UInt64) -> String {
        let d = Date(timeIntervalSince1970: Double(ms) / 1000)
        return Calendar.current.isDateInToday(d) ? d.formatted(date: .omitted, time: .shortened)
            : d.formatted(.dateTime.month().day().hour().minute())
    }
}

/// 本文。見やすく直すのは1度だけにする(一覧は、知らせが届くたびに描き直すので)
struct NoticeBody: View {
    let text: String
    let cwd: String?
    /// たたんでいるときだけ渡す。押すと全部を出す
    var expand: (() -> Void)? = nil
    /// たたんでいるときの行数
    var lines = 6
    @State private var made: AttributedString?

    var body: some View {
        let shown = Text(made ?? AttributedString(text)).font(.callout)
        Group {
            // 選べる文字は、押すと行数の限りを無視して全部を描き、下のボタンに重なる。たたんでいるあいだは選べないようにする
            if let expand {
                shown.lineLimit(lines).contentShape(Rectangle()).onTapGesture(perform: expand).help("押すと全部を出す")
            } else {
                shown.textSelection(.enabled)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .onAppear { if made == nil { made = NoticeText.make(text, cwd: cwd) } }
    }
}

/// 知らせの本文を、読みやすい形にする。Markdown は、見出し・箇条書き・太字・コードだけを見る。`[文字](URL)` は、行き先が隠れない
/// ように、書いてあるまま出す
enum NoticeText {
    /// ファイルのリンクの scheme(この画面の中だけで使う)
    private static let scheme = "garenne-file"

    static func make(_ body: String, cwd: String? = nil, links: Bool = true) -> AttributedString {
        var out = AttributedString()
        var code = false
        for (i, raw) in body.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).enumerated() {
            if i > 0 { out += AttributedString("\n") }
            var line = String(raw)
            if line.drop(while: \.isWhitespace).hasPrefix("```") {
                code.toggle()
                var a = AttributedString(line)
                a.foregroundColor = .secondary
                out += a
                continue
            }
            if code {
                out += mono(line)
                continue
            }
            var heading = false
            if let r = line.range(of: "^#{1,6} +", options: .regularExpression) {
                line.removeSubrange(r)
                heading = true
            } else if let r = line.range(of: "^\\s*[-*+] +", options: .regularExpression) {
                let indent = line[r].prefix { $0.isWhitespace }
                line.replaceSubrange(r, with: indent + "• ")
            }
            var a = inline(line)
            if heading { a.font = .callout.bold() }
            out += a
        }
        if links { link(&out, cwd: cwd) }
        return out
    }

    private static func mono(_ s: String) -> AttributedString {
        var a = AttributedString(s)
        a.font = .callout.monospaced()
        return a
    }

    private static let marks = try! NSRegularExpression(pattern: "\\*\\*([^*\n]+)\\*\\*|`([^`\n]+)`")

    private static func inline(_ line: String) -> AttributedString {
        let s = line as NSString
        var out = AttributedString(), at = 0
        for m in marks.matches(in: line, range: NSRange(location: 0, length: s.length)) {
            out += AttributedString(s.substring(with: NSRange(location: at, length: m.range.location - at)))
            if m.range(at: 1).location != NSNotFound {
                var b = AttributedString(s.substring(with: m.range(at: 1)))
                b.font = .callout.bold()
                out += b
            } else {
                out += mono(s.substring(with: m.range(at: 2)))
            }
            at = m.range.upperBound
        }
        return out + AttributedString(s.substring(from: at))
    }

    /// URL か、ファイルの場所。場所は、絶対のもの・`~/`・`./`・`../` か、拡張子のある相対のもの(`owner/repo` や `/clear` を
    /// 場所と取り違えないように)。日本語の文に続けて書くことが多いので、URL も場所も ASCII の範囲だけを拾う
    private static let targets = try! NSRegularExpression(pattern:
        "https?://[A-Za-z0-9._~:/?#\\[\\]@!$&'()*+,;=%-]+"
            + "|(?<![A-Za-z0-9/._~@-])(?:(?:~|\\.{1,2})/[A-Za-z0-9_.@+%/-]+|/[A-Za-z0-9_.@+%-]+/[A-Za-z0-9_.@+%/-]+"
            + "|[A-Za-z0-9_.@+-]+/(?:[A-Za-z0-9_.@+%-]+/)*[A-Za-z0-9_.@+%-]*\\.[A-Za-z][A-Za-z0-9]{0,7}(?![A-Za-z0-9_@+%/-]|\\.[A-Za-z0-9]))"
            + "(?::[0-9]+(?::[0-9]+)?|#L[0-9]+(?:-L[0-9]+)?)?")

    /// 本文のリンク(試しの手順からも読む)
    static func found(_ text: String) -> [(NSRange, String)] {
        let s = text as NSString
        return targets.matches(in: text, range: NSRange(location: 0, length: s.length)).map { m in
            var t = s.substring(with: m.range)
            // `URL(説明)` と続けて書いたものは、括弧の前までにする(`A_(b)` のような URL は残す)
            if let r = t.range(of: "(?<!_)\\(", options: .regularExpression) { t = String(t[..<r.lowerBound]) }
            // 文の終わりの記号と、開きの無い閉じ括弧は外す
            while let c = t.last, ".,;:!?'".contains(c) || (c == ")" && t.count(where: { $0 == ")" }) > t.count(where: { $0 == "(" }))
                || (c == "]" && !t.contains("[")) { t.removeLast() }
            return (NSRange(location: m.range.location, length: (t as NSString).length), t)
        }
    }

    private static func link(_ a: inout AttributedString, cwd: String?) {
        for (r, t) in found(String(a.characters)) {
            guard let range = Range(r, in: a) else { continue }
            if t.hasPrefix("http") {
                a[range].link = WebLink.url(t)
            } else {
                var c = URLComponents()
                c.scheme = scheme
                c.host = ""
                c.path = "/"
                c.queryItems = [URLQueryItem(name: "p", value: t), URLQueryItem(name: "in", value: cwd)]
                a[range].link = c.url
            }
        }
    }

    /// リンクを開く。ターミナルのリンクと同じく、ファイルはビューワーで、URL は既定のアプリで
    @MainActor static func open(_ url: URL) {
        guard url.scheme == scheme else {
            if let u = WebLink.url(url.absoluteString) { WebLink.open(u) }
            return
        }
        let q = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
        guard let path = q.first(where: { $0.name == "p" })?.value else { return }
        // ビューワーは手前のペインの右に開くので、一覧に隠れないように閉じる
        InboxState.shared.close()
        BoardState.shared.close()
        WaitingState.shared.isOpen = false
        Workspace.shared.openLink(path, in: q.first { $0.name == "in" }?.value ?? NSHomeDirectory())
    }
}

/// 一覧を開いたときの、キーの受け手(esc で閉じる)
private struct PanelKeys: NSViewRepresentable {
    let close: @MainActor () -> Void
    let moves: Int

    func makeNSView(context: Context) -> KeyView {
        let v = KeyView()
        (v.close, v.moves) = (close, moves)
        return v
    }

    func updateNSView(_ v: KeyView, context: Context) {
        guard v.moves != moves else { return }
        v.moves = moves
        // 一覧を出したままペインで打っているなら、奪わない
        guard let w = v.window, !(w.firstResponder is TerminalNSView), !ViewerView.contains(w.firstResponder) else { return }
        w.makeFirstResponder(v)
    }

    final class KeyView: NSView {
        var close: (@MainActor () -> Void)?
        var moves = 0
        override var acceptsFirstResponder: Bool { true }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            window?.makeFirstResponder(self)
        }

        override func keyDown(with event: NSEvent) {
            if event.keyCode == 53 { close?() }
        }
    }
}

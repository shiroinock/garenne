import AppKit
import SwiftUI

// 窓口に届いた知らせの一覧(設計の文書(非公開)の「5. 画面」)。どのペインを見ていても、ツールバーの印か ⌘⇧I で右のサイドバーに出す。
// 見せるだけで、窓口が読んだか(本体の記録)は変えない。人が見たかは、画面が別に覚える。

extension RecentNotice: Identifiable {
    var id: UInt64 { seq }
    var isQuestion: Bool { kind == .question }
    /// 人が自分で送ったもの・答えたもの(届いたと小さく出しても、本人には新しくない)
    var isOwnAnswer: Bool { from == "human" || echo == true }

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
    /// 一覧をまだ1度も読めていない(窓口がいるのに、空だと見せないように)
    @Published private(set) var isWaiting = false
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
    private(set) var status: Status?
    private var retry: Task<Void, Never>?
    private var hide: Task<Void, Never>?
    /// 小さく出すのは、この番号から後ろ(画面を立ち上げる前に届いていたものは出さない)
    private var toastFrom: UInt64?
    private static var file: String { Launch.stateDir() + "/inbox-seen.json" }
    private static let limit: UInt32 = 100

    private init() {
        saved = FileManager.default.contents(atPath: Self.file).flatMap { try? JSONDecoder().decode(Saved.self, from: $0) } ?? Saved()
        // 出したまま離れているあいだに届いたものは、戻ってきたときに見たものとする
        NotificationCenter.default.addObserver(forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { InboxState.shared.look() }
        }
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
            isWaiting = true
            expanded = []
            toast = nil
            toastFrom = nil
        }
        let first = status?.session != id
        status = st
        // 初めて見る窓口は、窓口が読んだところまでを、見たものとする
        if saved.seen[id] == nil {
            saved.seen[id] = st.read
            save()
        }
        if first { freshFrom = saved.seen[id] ?? 0 }
        count()
        retry?.cancel()
        retry = nil
        Task {
            do {
                let r = try await ask(.recent(ScreenRequestRecent(limit: Self.limit, session: id)))
                // 滑っている途中に届いたら、着いてから入れ替える
                await SidebarState.shared.rest()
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
        isWaiting = false
        let next = (got.first?.seq).map { $0 + 1 } ?? 0
        if let from = toastFrom, !isOpen || AnswerState.shared.isOpen, let n = got.first(where: { $0.seq >= from && !$0.isOwnAnswer }) {
            pop(n)
        }
        toastFrom = max(toastFrom ?? 0, next)
        // 答えるモードの後ろに隠れているあいだは、見たことにしない(閉じたときに look が見る)
        if isOpen, !AnswerState.shared.isOpen, NSApp.isActive { markSeen() }
        count()
    }

    private func count() {
        guard let status else { return }
        // 一覧にあるもの(最近の分)だけを数える。全部の数から引く形にすると、窓口が終わって数が分からないときに、読んだものまで戻る
        let from = saved.seen[status.session] ?? 0
        unseen = UInt64(items.count { $0.seq >= from && !$0.read && $0.echo != true })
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

    /// サイドバーに出した・隠した
    func setOpen(_ open: Bool) {
        guard isOpen != open else { return }
        isOpen = open
        if open {
            toast = nil
            freshFrom = status.flatMap { saved.seen[$0.session] } ?? 0
            markSeen()
        }
    }

    /// 人が見た:ここまでに届いていたものは見たものとし、「新しい」の印は、前に見たところから後ろに付ける
    func look() {
        // 新しいものが無ければ、印はそのまま(ほかのアプリに移って戻っただけで消さない)
        guard isOpen, !AnswerState.shared.isOpen, let status, let n = items.first, n.seq >= saved.seen[status.session] ?? 0 else { return }
        freshFrom = saved.seen[status.session] ?? 0
        markSeen()
    }
}

/// ツールバーの、窓口に届いた知らせの印
struct InboxBadge: View {
    @ObservedObject private var state = InboxState.shared

    var body: some View {
        Button { SidebarState.shared.toggle(.inbox) } label: {
            if state.unseen > 0 {
                Label("\(state.unseen)", systemImage: "tray.full.fill").labelStyle(.titleAndIcon).foregroundStyle(.tint)
            } else {
                Label("窓口に届いた知らせ", systemImage: "tray")
            }
        }
        .help(state.unseen > 0 ? "窓口に届いた知らせ(まだ読んでいないもの \(state.unseen) 件)⌘⇧I" : "窓口に届いた知らせ(⌘⇧I)")
    }
}

/// 窓に重ねる、届いたばかりの知らせ
struct InboxOverlay: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = InboxState.shared

    var body: some View {
        if let n = state.toast {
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
                Text("\(notice.sender(model))から\(notice.kindName)").font(.headline).lineLimit(1).truncationMode(.middle)
                Text(notice.headline).font(.callout).foregroundStyle(.secondary).lineLimit(1)
            }
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
        .frame(maxWidth: 380, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(.regularMaterial))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color(nsColor: .separatorColor)))
        .contentShape(Rectangle())
        .onTapGesture { SidebarState.shared.open(.inbox) }
    }
}

struct InboxPanel: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var state = InboxState.shared
    /// 知らせごとの、並んでいる画像(送って見えなくなった札は片付けられるので、ここで覚える)
    @State private var pictures: [UInt64: Set<String>] = [:]

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Text("窓口に届いた知らせ").font(.headline)
                Spacer(minLength: 0)
                Toggle("タスクごと", isOn: $state.grouped).toggleStyle(.button)
            }
            .padding(12)
            Divider()
            if state.items.isEmpty, state.isWaiting {
                SidebarSkeleton()
            } else if state.items.isEmpty {
                ContentUnavailableView("まだ届いていない", systemImage: "tray")
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        if state.grouped {
                            ForEach(groups, id: \.key) { g in
                                Text("\(g.title) · \(g.items.count) 件").font(.headline).padding(.top, 6)
                                ForEach(g.items) { card($0) }
                            }
                        } else {
                            ForEach(state.items) { card($0) }
                        }
                    }
                    .padding(12)
                }
                .background(PictureMark(paths: state.items.reduce(into: []) { $0.formUnion(pictures[$1.seq] ?? []) }))
                // 窓口が替わると、番号が付け直される
                .onChange(of: state.status?.session) { pictures = [:] }
            }
        }
    }

    private func card(_ n: RecentNotice) -> some View {
        InboxCard(notice: n, model: model)
            .environment(\.pictured) { pictures[n.seq, default: []].formUnion($0) }
            .onChange(of: state.expanded.contains(n.seq)) { _, open in if !open { pictures[n.seq] = nil } }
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
                    .font(.callout.bold()).foregroundStyle(notice.isQuestion ? .orange : .secondary).fixedSize()
                Text(notice.sender(model)).font(.headline).lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                Text(InboxTime.text(notice.atMs)).font(.caption).foregroundStyle(.secondary).fixedSize()
            }
            NoticeBody(text: notice.body, cwd: notice.cwd, expand: long && !open ? { state.expanded.insert(notice.seq) } : nil)
            HStack(spacing: 8) {
                if long {
                    Button(open ? "たたむ" : "全部を出す") {
                        if open { state.expanded.remove(notice.seq) } else { state.expanded.insert(notice.seq) }
                    }
                }
                if let s = model.sessions.first(where: { $0.id == notice.from }) {
                    Button("ペインに移る") {
                        SidebarState.shared.yield()
                        model.show(s)
                    }
                }
                Spacer(minLength: 0)
                Text(notice.read ? "窓口が読んだ" : "窓口はまだ読んでいない").font(.callout).foregroundStyle(.secondary)
            }
        }
        .card()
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
    var expand: (() -> Void)?
    /// たたんでいるときの行数
    var lines = 6
    @State private var made: AttributedString?
    /// 本文の画像(読めたものがあるときだけ)。たたんでいるあいだは出さない
    @State private var pictured: PicturedText?
    /// 画像を読み終えた
    @State private var looked = false

    var body: some View {
        let shown = Text(made ?? AttributedString(text))
        Group {
            // 選べる文字は、押すと行数の限りを無視して全部を描き、下のボタンに重なる。たたんでいるあいだは選べないようにする
            if let expand {
                shown.lineLimit(lines).contentShape(Rectangle()).onTapGesture(perform: expand).help("押すと全部を出す")
            } else if let pictured {
                PicturedBody(text: pictured, cwd: cwd)
            } else {
                shown.textSelection(.enabled)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .onAppear {
            if made == nil { made = NoticeText.make(text, cwd: cwd) }
            if expand == nil, pictured == nil { pictured = PicturedText.draft(text) }
        }
        // サイドバーが滑り込む動きに乗せない(前の文と重なって見えるので)
        .animation(nil, value: made)
        .task(id: expand == nil) {
            guard expand == nil, !looked else { return }
            if pictured == nil { pictured = PicturedText.draft(text) }
            let t = text
            let got = await Task.detached(priority: .userInitiated) { PicturedText.make(t) }.value
            await SidebarState.shared.rest()
            if Task.isCancelled { return }
            (pictured, looked) = (got, true)
        }
    }
}

/// 知らせの本文を、読みやすい形にする。Markdown は、見出し・箇条書き・太字・コードだけを見る。`[文字](URL)` は、行き先が隠れない
/// ように、書いてあるまま出す
enum NoticeText {
    /// ファイルのリンクの scheme(この画面の中だけで使う)
    private static let scheme = "garenne-file"

    /// `names` は、場所の代わりに見せる名前(画像を並べて出したもの)
    static func make(_ body: String, cwd: String? = nil, links: Bool = true, names: [String: String] = [:]) -> AttributedString {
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
            if heading { a.font = .body.bold() }
            out += a
        }
        if links { link(&out, cwd: cwd, names: names) }
        return out
    }

    private static func mono(_ s: String) -> AttributedString {
        var a = AttributedString(s)
        a.font = .body.monospaced()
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
                b.font = .body.bold()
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

    private static func link(_ a: inout AttributedString, cwd: String?, names: [String: String]) {
        // 名前に替えると後ろがずれるので、後ろから
        for (r, t) in found(String(a.characters)).reversed() {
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
                // 打つためのコマンドの中の場所は、書いてあるまま残す(場所だけを ` で囲んだものは替える)
                if let name = names[t], !inCommand(a, range) { a.characters.replaceSubrange(range, with: name) }
            }
        }
    }

    /// コード(` か ```)の中で、ほかの文字と並んでいるか
    private static func inCommand(_ a: AttributedString, _ r: Range<AttributedString.Index>) -> Bool {
        guard let run = a.runs[\.font].first(where: { $0.1.contains(r.lowerBound) }), run.0 == .body.monospaced() else { return false }
        return run.1 != r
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
        SidebarState.shared.yield(link: true)
        Workspace.shared.openLink(path, in: q.first { $0.name == "in" }?.value ?? NSHomeDirectory())
    }
}

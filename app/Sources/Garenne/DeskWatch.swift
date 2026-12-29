import SwiftUI

// 窓口が知らせを受け取れていないときだけ、人に知らせる(設計の文書(非公開)の「5. 画面」)。届いた知らせは窓口が自分で起きて
// 読むので、ふだんは何も出さない。

/// 窓口が受け取れていないわけ
enum DeskTrouble: Equatable {
    /// 窓口の役のセッションが無い・終わっている
    case missing, ended
    /// `count` 件が、いちばん古いもので `since`(UNIX のミリ秒)から読まれていない
    case unread(count: Int, since: UInt64)

    /// 狭い窓でも切れないように、短くする
    func text(_ now: Date) -> String {
        switch self {
        case .missing: "窓口がいない"
        case .ended: "窓口が終わっている"
        case .unread(let n, let at): "窓口の未読 \(n) 件(\(Self.minutes(at, now))分)"
        }
    }

    func help(_ now: Date) -> String {
        switch self {
        case .missing, .ended: "\(text(now))ので、届いた知らせが読まれない"
        case .unread(let n, let at): "窓口が読んでいない知らせが \(n) 件ある。いちばん古いものは \(Self.minutes(at, now)) 分前に届いた。話しかけると読む"
        }
    }

    private static func minutes(_ at: UInt64, _ now: Date) -> Int { max(1, Int(now.timeIntervalSince1970 - Double(at) / 1000) / 60) }

    /// 記録に書く名前
    var kind: String {
        switch self {
        case .missing: "missing"
        case .ended: "ended"
        case .unread: "unread"
        }
    }
}

@MainActor
final class DeskWatch: ObservableObject {
    static let shared = DeskWatch()

    @Published private(set) var trouble: DeskTrouble?

    /// 読まれないまま、これだけたったら知らせる(秒)
    static var patience = 600.0
    /// 窓口がいない・手が空いたのが、これだけ続いてから言う(立て直している途中や、これから読むところで騒がないように。秒)
    static var grace = 60.0

    private var sessions: [SessionView] = [], tasks: [TaskView] = []
    /// 本体から一覧が届いているか(セッションが1つも無いことと、つながっていないことを分ける)
    private var linked = false
    /// 窓口の、まだ読まれていない知らせ(いつの様子のものか)
    private var unread: [Notice] = []
    private var status: Status?
    /// 読み直しに失敗して、もう一度聞くところか(前に読めた分は、そのあいだも見せ続ける)
    private var stale = false
    private var retry: Task<Void, Never>?
    /// 窓口が動いていない・いない状態が始まった時刻
    private var quiet: (id: String?, ended: Bool, at: Date)?
    /// 出し始めた時刻(記録のため)
    private var shown: Date?
    private var timer: Timer?

    private init() {
        // 何も届かなくても、時間がたてば変わる
        timer = Timer.scheduledTimer(withTimeInterval: 15, repeats: true) { _ in MainActor.assumeIsolated { DeskWatch.shared.look() } }
    }

    /// 本体から一覧が届いた。窓口の知らせの様子が変わっていれば、読まれていないものを読み直す
    func sync(_ sessions: [SessionView], _ tasks: [TaskView], ask: @escaping (ScreenRequestOp) async throws -> Reply) {
        (self.sessions, self.tasks, linked) = (sessions, tasks, true)
        look()
        guard let desk = Self.desk(sessions), let st = desk.status else {
            (status, unread, stale) = (nil, [], false)
            return
        }
        guard st != status || stale else { return }
        stale = false
        if status?.session != st.session { unread = [] }
        status = st
        retry?.cancel()
        retry = nil
        // 全部読まれていれば、聞くまでもない
        if desk.unread == 0 {
            unread = []
            return look()
        }
        Task {
            let got = try? await ask(.peek(ScreenRequestPeek(session: st.session)))
            // 聞いているあいだに変わっていれば、あとの答えを使う
            guard status == st else { return }
            if let got {
                unread = got.notices ?? []
                return look()
            }
            // 一覧は変わったときにしか届かないので、間を置いて読み直す
            retry = Task {
                try? await Task.sleep(for: .seconds(2))
                guard !Task.isCancelled, status == st else { return }
                stale = true
                sync(self.sessions, self.tasks, ask: ask)
            }
        }
    }

    /// 本体につなげないあいだは、分からないので何も言わない
    func unlink() {
        (sessions, tasks, unread, status, quiet, linked) = ([], [], [], nil, nil, false)
        set(nil)
    }

    /// 印が押された:窓口のペインに移る。終わっていれば、終わったもののペインに(わけを読めるように)。1度もいなければ、役の付け方を
    /// 窓の下に出す
    func press() {
        ViewerLog.write("pressed", to: "desk.jsonl", began: shown, ["why": trouble?.kind ?? "-"])
        let model = SessionsModel.shared
        // 重ねて出しているサイドバーの後ろで、ペインだけが替わらないように
        SidebarState.shared.yield()
        guard model.desk == nil, let last = Self.desk(sessions) else { return model.showDesk() }
        // 画面の一覧からも外れたものは、出しても中身が無い
        if model.sessions.contains(where: { $0.id == last.id }) { model.show(last) } else {
            model.error = "窓口は終わっていて、見られるペインはもう無い。新しく立てて、⌘P の切り替えの画面の右クリックで窓口の役を付ける"
        }
    }

    func look() {
        let now = Date(), desk = Self.desk(sessions)
        // 窓口が替わったか、終わったか、動いているあいだは、数え直す
        let ended = desk?.isEnded ?? false
        if quiet == nil || quiet?.id != desk?.id || quiet?.ended != ended || desk.map(Self.busy) == true { quiet = (desk?.id, ended, now) }
        set(!linked ? nil : Self.judge(sessions, needed: needed, unread, quiet: now.timeIntervalSince(quiet?.at ?? now), now: now))
    }

    /// 窓口のすることがあるか:開いているタスクか、渡せるチケットがある(窓口を使わずに、セッションだけを立てているあいだは言わない)
    private var needed: Bool {
        tasks.contains { $0.closed != true } || BoardState.shared.board?.tickets.contains { $0.state == .todo && $0.waiting.isEmpty } == true
    }

    private func set(_ t: DeskTrouble?) {
        guard t != trouble else { return }
        // 件数が変わっただけでは、書かない
        if t?.kind != trouble?.kind {
            if let was = trouble { ViewerLog.write("cleared", to: "desk.jsonl", began: shown, ["why": was.kind]) }
            shown = t == nil ? nil : Date()
            if let t { ViewerLog.write("shown", to: "desk.jsonl", ["why": t.kind]) }
        }
        trouble = t
    }

    /// 窓口。いなければ、最後に窓口だったもの(終わると役が外れる)
    static func desk(_ s: [SessionView]) -> SessionView? {
        s.first { $0.role == .desk } ?? s.filter { $0.role == nil && $0.lastRole == .desk && $0.isEnded }.max { $0.startedMs < $1.startedMs }
    }

    private static func busy(_ s: SessionView) -> Bool { !s.isEnded && s.activity?.state == "working" }

    /// `quiet` は、窓口がいない・動いていない状態が続いている長さ(秒)
    static func judge(_ sessions: [SessionView], needed: Bool, _ unread: [Notice], quiet: Double, now: Date) -> DeskTrouble? {
        guard quiet >= grace else { return nil }
        let waiting = unread.filter { $0.pending == true }
        guard let d = desk(sessions) else { return needed ? .missing : nil }
        if d.isEnded { return needed || !waiting.isEmpty ? .ended : nil }
        // 動いているかが分からないあいだは、何も言わない
        guard d.state == "running", !busy(d) else { return nil }
        guard let since = waiting.map(\.atMs).min(), now.timeIntervalSince1970 - Double(since) / 1000 >= patience else { return nil }
        return .unread(count: waiting.count, since: since)
    }
}

/// 窓口が受け取れていないときだけ出る印。押すと、窓口のペインに移る
struct DeskBadge: View {
    let now: Date
    @ObservedObject private var watch = DeskWatch.shared

    var body: some View {
        if let t = watch.trouble {
            Button { watch.press() } label: {
                Label(t.text(now), systemImage: "tray.full.fill").labelStyle(.titleAndIcon).monospacedDigit()
                    .foregroundStyle(.orange).lineLimit(1).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("\(t.help(now))。押すと、窓口のペインに移る")
        }
    }
}

/// ステータスバーを消しているときに、代わりに窓の下に出す
struct DeskOverlay: View {
    @ObservedObject private var watch = DeskWatch.shared

    var body: some View {
        if watch.trouble != nil {
            TimelineView(.periodic(from: .now, by: 30)) { now in
                DeskBadge(now: now.date).font(.subheadline).padding(.horizontal, 12).padding(.vertical, 6).glassEffect(.regular, in: Capsule())
            }
        }
    }
}

#if DEBUG
extension SelfTest {
    /// 窓口が受け取れていないときの印と、答えたものの跡(GARENNE_SELFTEST=desk)。先に `scripts/verify.sh task <置き場>` で、報告を1つ
    /// 読んでいない窓口と、人への質問を1つ用意しておく(docs/verify/app.md)
    static func desk() async {
        guard let shots = ProcessInfo.processInfo.environment["GARENNE_SELFTEST_SHOTS"] else { return }
        let model = SessionsModel.shared, w = DeskWatch.shared
        func rest(_ s: Double) async { try? await Task.sleep(for: .seconds(s)) }
        func window() -> NSWindow? { NSApp.windows.first { $0.isVisible && $0.styleMask.contains(.titled) } }
        func check(_ name: String, _ ok: Bool) { log("SELFTEST \(ok ? "ok" : "BAD") \(name) trouble=\(w.trouble.map { "\($0)" } ?? "-")") }
        func shot(_ name: String) { SelfTest.shoot(window(), "\(shots)/\(name).png") }
        log("SELFTEST start")
        foundLinks()
        let bar = UserDefaults.standard, kept = bar.object(forKey: StatusBarState.key)
        bar.set(true, forKey: StatusBarState.key)
        await rest(2)
        window()?.setFrame(NSRect(x: 60, y: 120, width: 1200, height: 760), display: true)
        await rest(1)
        // 決まりごと(時刻と様子は、見本)
        if let real = model.sessions.first(where: { $0.role == .desk }) {
            let now = Date(), ms = { (min: Double) in UInt64((now.timeIntervalSince1970 - min * 60) * 1000) }
            func notice(_ min: Double, pending: Bool? = true) -> Notice { Notice(atMs: ms(min), body: "x", from: "claude-x", kind: .report, pending: pending, seq: 0) }
            func with(_ f: (inout SessionView) -> Void) -> SessionView { var s = real; f(&s); return s }
            let idle = with { $0.activity = nil }, busy = with { $0.activity = AgentStatus(state: "working") }
            let ended = with { ($0.role, $0.lastRole, $0.stopped, $0.state) = (nil, .desk, true, "gone") }
            func judge(_ s: [SessionView], _ n: [Notice], quiet: Double = 120) -> DeskTrouble? { DeskWatch.judge(s, needed: true, n, quiet: quiet, now: now) }
            let old = notice(12)
            check("rule-old", judge([idle], [old, notice(3)]) == .unread(count: 2, since: old.atMs))
            check("rule-new", judge([idle], [notice(9)]) == nil)
            check("rule-busy", judge([busy], [old]) == nil)
            check("rule-just-stopped", judge([idle], [old], quiet: 20) == nil)
            // 答えの写しには、本体が印を付けない
            check("rule-not-pending", judge([idle], [notice(30, pending: nil)]) == nil)
            check("rule-ended", judge([ended], []) == .ended)
            check("rule-ended-long-ago", DeskWatch.judge([ended], needed: false, [], quiet: 120, now: now) == nil && DeskWatch.judge([ended], needed: false, [old], quiet: 120, now: now) == .ended)
            check("rule-missing", judge([], []) == .missing && DeskWatch.judge([], needed: false, [], quiet: 120, now: now) == nil)
        } else { check("no-desk", false) }
        // 本物の窓口が、読んでいない報告を1つ持っている。まだ待つあいだは出ない
        check("quiet", w.trouble == nil)
        shot("1-quiet")
        (DeskWatch.patience, DeskWatch.grace) = (1, 0)
        w.look()
        check("unread", w.trouble?.kind == "unread")
        await rest(0.5)
        shot("2-unread")
        window()?.setFrame(NSRect(x: 60, y: 120, width: 440, height: 600), display: true)
        await rest(0.6)
        check("narrow", SidebarState.shared.windowWidth <= 441)
        shot("3-narrow")
        // 重ねて出しているサイドバーは、押すと閉じて、窓口のペインが見える
        SidebarState.shared.open(.board)
        await rest(0.5)
        let covered = SidebarState.shared.overlaid && SidebarState.shared.isOpen
        w.press()
        await rest(0.5)
        check("pressed-narrow", covered && !SidebarState.shared.isOpen && model.desk.map { Workspace.shared.focusedPane?.content == .session($0.id) } ?? false)
        window()?.setFrame(NSRect(x: 60, y: 120, width: 1200, height: 760), display: true)
        bar.set(false, forKey: StatusBarState.key)
        await rest(0.6)
        shot("4-no-bar")
        bar.set(true, forKey: StatusBarState.key)
        w.press()
        await rest(1)
        check("pressed", model.desk.map { Workspace.shared.openSessions.contains($0.id) } ?? false)
        // 答えると、答えるモードの一覧の下に跡が残る
        AnswerState.shared.toggle()
        await rest(0.6)
        if let a = model.asks.first(where: \.onlyHuman), let c = a.choices.first {
            model.drafts[a.id] = AskDraft(choice: c.key, note: "ひとこと")
            model.answer(a)
            await rest(2)
            check("answered", model.answered.first?.question == a.question && model.answered.first?.choice == c.label && !model.asks.contains { $0.id == a.id })
            shot("5-answered")
            AnswerState.shared.close()
            await rest(0.5)
        } else { check("no-ask", false) }
        // 窓口が知らせを読むと、消える
        if let id = model.desk?.id {
            _ = try? await GarenneCLI.run(["inbox"], env: ["GARENNE_SESSION_ID": id])
            await rest(1.5)
            check("read", w.trouble == nil)
            shot("6-read")
            // 窓口が終わる。終わってすぐは出さない(立て直している途中のことがある)
            DeskWatch.grace = 2
            model.stop(id)
            for _ in 0..<100 where model.desk != nil { await rest(0.05) }
            w.look()
            check("just-ended", w.trouble == nil)
            await rest(2.5)
            w.look()
            check("ended", w.trouble == .ended)
            shot("7-ended")
            // 終わった窓口のペインに移れる
            for p in Workspace.shared.panes where p.content == .session(id) { Workspace.shared.close(pane: p.id) }
            await rest(0.5)
            w.press()
            await rest(0.8)
            check("pressed-ended", Workspace.shared.openSessions.contains(id) && model.error == nil)
        }
        bar.set(kept, forKey: StatusBarState.key)
        log("SELFTEST done")
    }

    /// 文の中のリンクの見つけ方
    private static func foundLinks() {
        for (text, want) in [("見て https://github.com/a/b/pull/3(#2 の上)。", ["https://github.com/a/b/pull/3"]), ("app/x.swift:12 と /tmp/a.md を", ["app/x.swift:12", "/tmp/a.md"]),
                             ("a/b/register.test.ts:27 と x/y.tar.gz。schema/screen.json. a/b.c/d", ["a/b/register.test.ts:27", "x/y.tar.gz", "schema/screen.json"]),
                             ("(https://en.wikipedia.org/wiki/A_(b)) owner/repo#3 /clear 1/2 main...HEAD", ["https://en.wikipedia.org/wiki/A_(b)"]),
                             ("画像:/private/tmp/s/1-open.png・~/a/b と ../c", ["/private/tmp/s/1-open.png", "~/a/b", "../c"])]
            where NoticeText.found(text).map(\.1) != want { log("SELFTEST BAD links \(NoticeText.found(text).map(\.1))") }
    }
}
#endif

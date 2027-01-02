import Foundation
import GarenneLogic
import SwiftUI

// SessionView・Notice などの型は、画面用の口の Schema から書き出したもの(ScreenProtocol.swift)

extension SessionView: Identifiable {
    var unread: UInt64 { status.map { $0.arrived - $0.read - ($0.given ?? 0) } ?? 0 }
    var held: Bool { status?.held ?? false }
    var isStopped: Bool { stopped ?? false }
    var isPane: Bool { pane ?? false }
    /// 終わっている(シェルのペインのエージェントは、終わってもシェルが動いて見えるので、記録で見る)
    var isEnded: Bool { isStopped || state == "exited" || state == "gone" }
    /// 立てたが、最初の頼みをまだ受け取っていない(ログインや、フォルダを信用するかの確かめで止まっていることがある)
    var notBegun: Bool { stage != nil && state == "running" && !isStopped }
    static let notBegunText = "まだ始まっていない"
    static let notBegunHelp = "最初の頼みを、まだ受け取っていない。ターミナルを開くと、何を待っているかが見える"
}

extension Notice: Identifiable {
    var id: UInt64 { seq }
}

/// garenne の CLI を呼ぶ
enum GarenneCLI {
    /// 始めるセッションやコマンドに渡す環境。画面は人の入り口なので、セッションの印を受け継がない(画面をエージェントの中から立てても、人の頼みとして届くように)
    static var env: [String: String] {
        ProcessInfo.processInfo.environment.filter { !["GARENNE_SESSION_ID", "GARENNE_AGENT", "GARENNE_STATUS_TOKEN"].contains($0.key) }
    }

    static let terrierKey = "GARENNE_TERRIER_BIN"
    /// 走らせて、標準出力を返す。失敗したら標準エラーを投げる。`program` が garenne-pty か terrier なら、そちらを呼ぶ。
    /// `env` は足す環境変数
    static func run(_ args: [String], timeout: TimeInterval = 10, program: String = "garenne",
                    env extra: [String: String] = [:]) async throws -> Data {
        let key = switch program {
        case "garenne": "GARENNE_BIN"
        case "terrier": terrierKey
        default: "GARENNE_PTY"
        }
        guard let bin = Launch.binary(program, envKey: key) else {
            throw CLIError.message(Launch.notFound(program, envKey: key))
        }
        return try await withCheckedThrowingContinuation { cont in
            DispatchQueue.global().async {
                let p = Process()
                p.executableURL = URL(fileURLWithPath: bin)
                p.arguments = args
                var env = Self.env
                env.merge(extra) { _, new in new }
                p.environment = env
                let out = Pipe(), err = Pipe()
                p.standardOutput = out
                p.standardError = err
                p.standardInput = FileHandle.nullDevice
                do {
                    try p.run()
                    // 本体が固まっても待ち続けないよう、期限で止める
                    var timedOut = false
                    let deadline = DispatchWorkItem {
                        if p.isRunning {
                            timedOut = true
                            p.terminate()
                        }
                    }
                    DispatchQueue.global().asyncAfter(deadline: .now() + timeout, execute: deadline)
                    // 標準出力と標準エラーを並べて読み切ってから待つ(どちらかが溜まって止まらないように)
                    var e = Data()
                    let errDone = DispatchSemaphore(value: 0)
                    DispatchQueue.global().async {
                        e = err.fileHandleForReading.readDataToEndOfFile()
                        errDone.signal()
                    }
                    let o = out.fileHandleForReading.readDataToEndOfFile()
                    errDone.wait()
                    p.waitUntilExit()
                    deadline.cancel()
                    if timedOut {
                        cont.resume(throwing: CLIError.message("\(program) \(args.first ?? "") が \(Int(timeout)) 秒で終わらなかった"))
                    } else if p.terminationStatus == 0 {
                        cont.resume(returning: o)
                    } else {
                        let msg = String(decoding: e, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                        cont.resume(throwing: CLIError.message(msg))
                    }
                } catch {
                    cont.resume(throwing: error)
                }
            }
        }
    }

    enum CLIError: LocalizedError {
        case message(String)
        var errorDescription: String? { if case .message(let m) = self { m } else { nil } }
    }
}

/// 本体が立てたセッションの一覧と、ペインに開いているセッションの済んでいない知らせ。一覧は本体の画面用の口から
/// 押し出しで受け取る(本体につなげないあいだは、持ち手に直に聞いて、動いているかだけを直す)
@MainActor
final class SessionsModel: ObservableObject {
    /// 窓は1枚だけなので、共有の1つを使う(メニューの命令からも触る)
    static let shared = SessionsModel()

    @Published var sessions: [SessionView] = []
    /// ペインに開いているセッションごとの、済んでいない知らせ
    @Published var notices: [String: [Notice]] = [:]
    /// タスクが答えを待っていること(本体につなげないあいだは空)
    @Published var asks: [Ask] = []
    /// タスク(切り替えの画面の木に使う。本体につなげないあいだは、前のものを残す)
    @Published var tasks: [TaskView] = []
    /// 重い処理の列の数(本体につなげないあいだは無し)
    @Published var queue: QueueCount?
    /// Claude と Codex の使用量(本体につなげないあいだは、前のものを残す。いつの数字かは一緒に出す)
    @Published var usage: [AgentUsage] = []
    /// 使用量の枠ごとの、期間の進み具合と終わりの見込み(計算は本体がする)
    @Published var paces: [UsagePace] = []
    /// いまスマホから操作しているもの
    @Published var operating: [OperatingView] = []
    /// 本体とのつなぎが切れていて、操作が続いているかが分からない
    @Published var operatingUnsure = false
    /// 書きかけの答え(質問の ID ごと)
    @Published var drafts: [String: AskDraft] = [:]
    /// この画面で答えたもの(新しいものから。答えた所に、跡を残すため)
    @Published private(set) var answered: [AnsweredAsk] = []
    #if DEBUG
    /// 画面テストで、答えたものを並べる
    func show(answered: [AnsweredAsk]) { self.answered = answered }
    #endif
    @Published var error: String?
    /// 中断を解いて始めているところのタスク
    @Published var resuming: Set<String> = []
    /// ペインに開いているセッション
    var watched: Set<String> = [] {
        didSet {
            if oldValue != watched {
                // 閉じたペインのつなぎは忘れる(開き直したときに、動いているかを確かめ直すように)
                attached.formIntersection(watched)
                notices = notices.filter { watched.contains($0.key) }
                // 開き直したときに読み直すよう、閉じたものの読んだ印も消す
                peeked = peeked.filter { watched.contains($0.key) }
                syncAttached()
                loadNotices()
            }
        }
    }

    /// 見えているワークスペースのペインに開いているセッション。つなぐと決めるのは、見えているものだけ
    /// (裏のワークスペースで、見る前に終わったセッションにつながないように)
    var visible: Set<String> = [] {
        didSet { if oldValue != visible { syncAttached() } }
    }

    /// ターミナルをつなぐセッション。開いたときに動いていれば、つなぐ。つないだあとは、一覧の様子が
    /// 変わっても外さない(終わったあとの出力が読めるように。持ち手の答えが遅れて unknown になっても切らない)
    @Published var attached: Set<String> = []
    /// ペインの上の知らせを広げているセッション(ワークスペースの一覧の絵も、同じ形で見せる)
    @Published var openNotices: Set<String> = []

    private func syncAttached() {
        // ペインに開いているもの(watched)と見えているもの(visible)の両方に入っているものだけ(入れ替えの途中で、
        // 外したセッションをつなぎ直さないように)
        for s in sessions where visible.contains(s.id) && watched.contains(s.id) && s.state == "running"
            && !attached.contains(s.id) {
            attached.insert(s.id)
        }
    }

    /// 画面の一覧から外したもの(止めて持ち手からも外れたのに、済んでいない知らせが残るもの)
    @Published private var hidden: Set<String> = Set(UserDefaults.standard.stringArray(forKey: "hiddenSessions") ?? [])

    func hide(_ id: String) {
        hidden.insert(id)
        UserDefaults.standard.set(Array(hidden), forKey: "hiddenSessions")
        Workspace.shared.closeSession(id)
        sessions.removeAll { $0.id == id }
    }

    /// 始め直したものを、画面の一覧に戻し、開いたままのペインをつなぎ直す
    fileprivate func back(_ id: String) {
        if hidden.remove(id) != nil {
            UserDefaults.standard.set(Array(hidden), forKey: "hiddenSessions")
            // 始め直したあとの一覧は、もう届いていることがある
            show()
        }
        Workspace.shared.reattach(id)
    }

    private let screen = ScreenClient()
    /// 本体につながっていて、質問の一覧も届いているか
    @Published private(set) var linked = false
    /// 本体から最後に届いた一覧(外したものも含む)
    private(set) var all: [SessionView] = []
    /// 知らせを読んだときの、セッションごとの知らせの状態(変わっていなければ読み直さない)
    private var peeked: [String: Status] = [:]
    private var fallback: Timer?

    private init() {
        screen.onSnapshot = { [weak self] list in self?.received(list) }
        screen.onLink = { [weak self] reason in self?.linkChanged(reason) }
        screen.start()
    }

    /// 始まりごとに変わるもの(続きから始めたものは同じ ID で時刻が、起動し直したものはロールが変わる)
    private static func started(_ s: SessionView) -> String { "\(s.id) \(s.startedMs) \(s.role?.rawValue ?? "")" }

    private func received(_ snap: Snapshot) {
        // 新しく始まったものに skill を渡せなかったら、ツールバーに出る
        let fresh = Set(snap.sessions.map(Self.started)).subtracting(all.map(Self.started))
        all = snap.sessions
        if linked, !fresh.isEmpty { SkillsState.shared.refresh() }
        // 変わったものだけを入れる(入れるたびに、見張っている画面が描き直されるので)
        if asks != snap.asks { asks = snap.asks }
        let back = !linked
        linked = true
        // つながらない、という断りを消す(下で、送れなかった答えのわけを出すことがある)
        if back { error = nil }
        if tasks != snap.tasks { tasks = snap.tasks }
        if queue != snap.queue { queue = snap.queue }
        if let u = snap.usage, u != usage { usage = u }
        if let p = snap.paces, p != paces { paces = p }
        if (snap.operating ?? []) != operating { operating = snap.operating ?? [] }
        if operatingUnsure { operatingUnsure = false }
        settleDrafts()
        if back, error == nil { remindUnsent() }
        show()
        Notifier.shared.sync(self)
        loadNotices()
        DeskWatch.shared.sync(all, tasks) { [screen] in try await screen.ask($0) }
        // 止めるのは、後始末を待つので長くかかる
        MonitorState.shared.ask = { [screen] in try await screen.ask($0, timeout: 20) }
        BoardState.shared.sync(snap.board) { [screen] in try await screen.ask($0, timeout: $1) }
        SlidesState.shared.sync { [screen] in try await screen.ask($0, timeout: 20) }
        PhoneState.shared.ask = { [screen] in try await screen.ask($0, timeout: $1) }
        if back { SkillsState.shared.sync { [screen] in try await screen.ask($0, timeout: $1) } }
        TaskPageState.shared.sync { [screen] in try await screen.ask($0, timeout: $1) }
    }

    private func show() {
        // 止めて持ち手からも外れたものと、終わったシェルのペインのエージェント(シェルは残るので、持ち手からは
        // 外れない)は出さない(済んでいない知らせが残るものは出す)
        let shown = all.filter {
            let done = $0.isStopped && ($0.state == "gone" || $0.isPane)
            return (!done || $0.unread > 0) && !hidden.contains($0.id)
        }
        if sessions != shown { sessions = shown }
        syncAttached()
    }

    private func linkChanged(_ reason: String?) {
        // つながったとみなすのは、一覧が届いてから(received)
        if reason != nil { linked = false }
        if let reason {
            error = "本体につなげない(\(reason))。持ち手に直に聞いて、動いているかだけを出す"
            // 古い知らせは見せない(済んだかどうか分からないので)
            notices = [:]
            peeked = [:]
            // 答えようが無いので、聞いていることも出さない(書きかけは、つながり直すまで残す)
            asks = []
            queue = nil
            // 操作は、画面とは別のつなぎなので、続いているかもしれない。消さずに、分からないと出す
            operatingUnsure = true
            DeskWatch.shared.unlink()
            if fallback == nil {
                let t = Timer(timeInterval: 2, repeats: true) { [weak self] _ in
                    Task { @MainActor in await self?.askHolders() }
                }
                RunLoop.main.add(t, forMode: .common)
                fallback = t
                Task { await askHolders() }
            }
        } else {
            // 一覧が先に届いていれば、もう消してある
            if !linked { error = nil }
            fallback?.invalidate()
            fallback = nil
            // 最初の一覧は、つながったと決まる前に届くことがあるので、ここでも読む
            loadNotices()
            if !all.isEmpty { DeskWatch.shared.sync(all, tasks) { [screen] in try await screen.ask($0) } }
        }
    }

    /// 本体につなげないあいだ:前の一覧のセッションの、持ち手での様子とエージェントの状態だけを、持ち手に直に聞いて直す
    private func askHolders() async {
        struct Info: Decodable {
            let id: String
            let pid: UInt32?
            let exit: UInt32?
            let status: AgentStatus?
        }
        var lists: [String: [Info]?] = [:]
        for sock in Set(all.map(\.ptySock)) {
            let got = try? await GarenneCLI.run(["list"], timeout: 3, program: "garenne-pty",
                                                env: ["GARENNE_PTY_SOCK": sock])
            lists[sock] = got.flatMap { try? JSONDecoder().decode([Info].self, from: $0) }
        }
        // 聞いているあいだに本体につながっていれば、本体の一覧を使う
        guard !screen.linked else { return }
        all = all.map { s in
            // シェルのペインのエージェントは、終わってもシェルが残るので、記録で見る(本体と同じ)
            if s.isPane && s.isStopped { return s }
            var s = s
            guard let list = lists[s.ptySock] ?? nil else {
                s.state = "unknown"
                s.activity = nil
                return s
            }
            if let i = list.first(where: { $0.id == s.pty }) {
                let ended = i.exit != nil || i.pid == nil
                s.exit = ended ? i.exit : nil
                if ended {
                    s.state = "exited"
                    s.activity = i.status
                } else if s.isPane {
                    // シェルのペインのエージェントは、動いて見えるのがシェルなので、エージェントが動いているかは分からない
                    // (本体はラッパーがいるかで見分ける)
                    s.state = "unknown"
                    s.activity = nil
                } else {
                    s.state = "running"
                    s.activity = i.status
                    // 始まったかは本体が持つので、持ち手には分からない。作業中と届いていれば、始まっている
                    if i.status?.state == "working" { s.stage = nil }
                }
            } else {
                s.state = "gone"
                s.activity = nil
            }
            return s
        }
        show()
    }

    /// ペインに開いているセッションの済んでいない知らせを読む(知らせの状態が変わったものだけ)
    private func loadNotices() {
        guard screen.linked else { return }
        for s in all where watched.contains(s.id) {
            guard s.unread > 0, let st = s.status else {
                if notices[s.id] != nil { notices[s.id] = nil }
                peeked[s.id] = nil
                continue
            }
            if peeked[s.id] == st { continue }
            peeked[s.id] = st
            let id = s.id
            Task {
                do {
                    let r = try await screen.ask(.peek(ScreenRequestPeek(session: id)))
                    // 読んでいるあいだに閉じたペインの分と、知らせの状態が変わった(あとの一覧で済んだ・増えた)ものは捨てる
                    if watched.contains(id), peeked[id] == st { notices[id] = r.notices ?? [] }
                } catch {
                    // 読めなかったものは、前に読めた分を見せ続ける(済んでいない知らせが消えて見えないように)。
                    // 一覧は変わったときにしか届かないので、間を置いて読み直す
                    if peeked[id] == st {
                        peeked[id] = nil
                        try? await Task.sleep(nanoseconds: 2_000_000_000)
                        loadNotices()
                    }
                }
            }
        }
        if notices.contains(where: { !watched.contains($0.key) }) { notices = notices.filter { watched.contains($0.key) } }
    }

    /// 窓口のセッション
    var desk: SessionView? { sessions.first { $0.role == .desk } }

    /// 人を待っているセッション(承認・答え・ログイン)。動いていないものは数えない
    /// (本体につなげないあいだ、終わったものに前の状態が残るので)
    var waiting: [SessionView] {
        sessions.filter { !$0.isStopped && $0.state == "running" && $0.activity?.state == "blocked" }
    }

    /// そのセッションを手前のペインに出す。シェルのペインで立てたエージェントは、そのシェルのペインに移る
    /// (持ち手に二重につながないように)
    func show(_ s: SessionView) {
        if s.isPane {
            if !Workspace.shared.showShell(pty: s.pty) { error = "\(fullName(of: s.id)) のシェルのペインはもう閉じている" }
        } else {
            Workspace.shared.open(.session(s.id))
        }
    }

    /// 窓口に戻る
    func showDesk() {
        guard let d = desk else {
            error = "メインエージェントのセッションがまだ無い。⌘P の切り替えの画面で、セッションを右クリックして役を付ける"
            return
        }
        error = nil
        show(d)
    }

    /// 前のバージョンの skill で動いているもの
    var oldSkills: [SkillRelaunch] {
        sessions.compactMap {
            SkillRelaunch(id: $0.id, name: fullName(of: $0.id), old: $0.oldSkills ?? false, activity: $0.activity?.state,
                          subagents: $0.subagents?.count ?? 0, relaunching: $0.relaunching ?? false)
        }
    }

    func start(_ agent: Agent) {
        // 立てたものは後ろのペインに出るので、重ねた画面(答えるモード・看板・ワークスペースの一覧)は、頼んだときに閉じる
        SwitcherState.command {}
        Task {
            do {
                // 本体が持ち手を立てるところから始まることがあるので、期限は長めにする
                let r = try await screen.ask(
                    .start(ScreenRequestStart(agent: agent, cols: 80, cwd: NSHomeDirectory(), env: GarenneCLI.env, rows: 24)),
                    timeout: 60)
                error = nil
                guard let id = r.session else { return }
                // 立てた本人が開くので、一覧に載るのを待たずにつなぐ(すぐ終わっても、そのエラーの出力が見られる)
                attached.insert(id)
                Workspace.shared.open(.session(id), later: true)
            } catch {
                self.error = error.localizedDescription
            }
        }
    }

    /// 送った答えの結果。書きかけは、質問が無くなると片付くので、終えるときに見るものは別に覚える
    private(set) var answering: Set<String> = []
    private(set) var unanswered: [String: String] = [:]
    /// 答えが通っていないので、終わるのを一度やめたもの
    var quitStopped: Set<String> = [] {
        didSet { if quitStopped.isEmpty != oldValue.isEmpty { Launch.noteQuitStopped(!quitStopped.isEmpty) } }
    }

    /// つながり直したとき:切れているあいだに送れなかった答えがあれば、そう伝える(つながりの断りは、つながると消えるので)
    private func remindUnsent() {
        if let why = asks.lazy.compactMap({ self.unanswered[$0.id] }).first { error = AnswerText.again(why) }
    }

    /// 送る前に、送れないと分かった
    func noteUnanswered(_ id: String, _ why: String) {
        unanswered[id] = why
        quitStopped.remove(id)
        Notifier.shared.again(ask: id)
    }

    /// 聞かれたことに、書きかけのとおり答える。答えたものは、次に届く一覧から消える。`failed` は、通らなかったときに呼ぶ
    func answer(_ ask: Ask, failed report: ((String) -> Void)? = nil) {
        guard var d = drafts[ask.id], !d.sending, let c = ask.choices.first(where: { $0.key == d.choice }) else { return }
        d.sending = true
        d.error = nil
        drafts[ask.id] = d
        answering.insert(ask.id)
        unanswered[ask.id] = nil
        quitStopped.remove(ask.id)
        let note = d.note.trimmingCharacters(in: .whitespaces)
        let op = ScreenRequestAnswer(ask: ask.id, choice: c.key, note: c.key == AskDraft.other || note.isEmpty ? nil : note,
                                     text: c.text == nil ? nil : d.said(c))
        Task {
            var failed: String?
            // GitHub や origin に聞き直してから答えるものがあるので、期限は長めにする
            do { try await screen.ask(.answer(op), timeout: 120) } catch { failed = error.localizedDescription }
            answering.remove(ask.id)
            unanswered[ask.id] = failed
            // 答えが通ったものは、一覧から消えるまで、もう押せないままにする
            if let failed {
                drafts[ask.id]?.sending = false
                drafts[ask.id]?.error = failed
                report?(failed)
                Notifier.shared.again(ask: ask.id)
            } else {
                drafts[ask.id]?.sent = true
                let said = [op.text, op.note].compactMap { $0 }.joined(separator: " · ")
                let one = AnsweredAsk(ask: ask.id, question: ask.question, choice: c.key == AskDraft.other ? nil : c.label, key: c.key, said: said.isEmpty ? nil : said,
                                      atMs: UInt64(Date().timeIntervalSince1970 * 1000), full: ask)
                answered = Array(([one] + answered).prefix(AnsweredAsk.kept))
            }
            if screen.linked { settleDrafts() }
        }
    }

    /// もう聞いていないものの書きかけを片付ける(送っている途中のものは、答えが返るまで残す)。聞き直されて ID が
    /// 変わったなら、わけとひとことを新しい質問に移す。質問ごと無くなったのに断られていれば、わけを窓の下に出す
    private func settleDrafts() {
        for (id, d) in drafts where !asks.contains(where: { $0.id == id }) && (!d.sending || d.sent) {
            // 直しがコミットされるなどで引っ込んだ質問は、同じ ID でまた出ることがある。書きかけは残しておく
            let kind = id.prefix(through: id.lastIndex(of: "-") ?? id.startIndex)
            if id.contains("/"), !d.sent, d.error == nil, !d.note.isEmpty, !asks.contains(where: { $0.id.hasPrefix(kind) }) { continue }
            drafts[id] = nil
            if d.sent { continue }
            // `<タスク>/<種類>-<回>`。閉じた PR(pr)の番号は PR の番号で、回ではないので移さない
            // エージェントが聞いたもの(q-…)は、どれも別の質問なので移さない
            if id.contains("/"), !kind.hasSuffix("/pr-"), let next = asks.first(where: { $0.id.hasPrefix(kind) }) {
                if d.error == nil && d.note.isEmpty { continue }
                var moved = drafts[next.id] ?? AskDraft()
                if moved.note.isEmpty { moved.note = d.note }
                moved.error = moved.error ?? "聞くことが変わったので、答え直す" + (d.error.map { "(\($0))" } ?? "")
                drafts[next.id] = moved
            } else if let e = d.error {
                error = "答えようとしたことは、もう聞いていない(\(e))"
            }
        }
    }

    /// 役を付ける(nil は外す)。窓口は1つだけで、付けるとほかのセッションから移る(本体が決める)
    func setRole(_ id: String, _ role: Role?) {
        Task {
            do {
                try await screen.ask(.setRole(ScreenRequestSetRole(role: role, session: id)))
                error = nil
            } catch {
                self.error = error.localizedDescription
            }
        }
    }

    func stop(_ id: String) {
        Task {
            do {
                // 選んでいるものは外さない(止まるまでの出力を、つないだターミナルで見られるように)
                try await screen.ask(.stop(ScreenRequestStop(session: id)))
                error = nil
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

extension SessionsModel {
    /// `session` を止めるときに、中断するかを聞くこと(タスクリードでないか、中断するタスクが無ければ nil)
    func pausing(_ session: SessionView) -> StopLead? {
        guard session.role == .lead, !session.isEnded else { return nil }
        return StopLead(openTasks(of: session.id).filter { $0.lead == session.id }.map {
            .init(id: $0.id, title: $0.title, repo: $0.repo, tickets: $0.tickets ?? [], paused: $0.paused != nil)
        })
    }

    /// タスクを中断する。1つできなくても、残りも頼む(タスクリードが止まると、もう一度は頼めないので)。全部できたら true
    func pause(_ ids: [String], reason: String?) async -> Bool {
        var told: [String] = [], ok = true
        for id in ids {
            do {
                // エージェントを1つずつ止め、終わるのを待つので、期限は長めにする
                if let h = try await screen.ask(.taskPause(ScreenRequestTaskPause(reason: reason, task: id)), timeout: 90).hint { told.append(h) }
            } catch {
                ok = false
                told.append(error.localizedDescription)
            }
        }
        error = told.isEmpty ? nil : told.joined(separator: "\n")
        return ok
    }

    /// 中断したのに、止められずに残ったエージェントがいるか
    func hasRest(_ task: TaskView) -> Bool {
        StopLead.hasRest(paused: task.paused != nil, all.filter { task.sessions.contains($0.id) }.map { .init(ended: $0.isEnded, pane: $0.isPane) })
    }

    /// 中断を解いて、タスクリードを会話の続きから始める
    func resume(task id: String) {
        guard !resuming.contains(id) else { return }
        resuming.insert(id)
        let task = tasks.first { $0.id == id }
        // もう動いているものは、中断が解けるだけ
        let ended = task.flatMap { leadRuns($0) ? nil : $0.lead }
        Task {
            do {
                error = try await screen.ask(.taskResume(ScreenRequestTaskResume(cols: 80, env: GarenneCLI.env, rows: 24, task: id)), timeout: 90).hint
                if let ended { back(ended) }
            } catch {
                self.error = error.localizedDescription
            }
            resuming.remove(id)
        }
    }
}

/// 人に見せるセッションの名前。ID は人には見分けがつかないので出さず、役とエージェントで示す(ID は、ポインタを置いたときの
/// 説明と、右クリックの「ID をコピー」に残す)
extension SessionView {
    /// 人に見せる役。終わると役が外れるので、終わったものは外れた役で示す
    var shownRole: Role? { role ?? (isEnded ? lastRole : nil) }

    var name: String {
        [shownRole.map(RoleName.label), Self.label(agent)].compactMap { $0 }.joined(separator: " · ")
    }

    static func label(_ agent: Agent) -> String {
        switch agent {
        case .claude: "Claude"
        case .codex: "Codex"
        }
    }
}

extension SessionsModel {
    /// そのセッションの名前。同じタスクの中か、タスクの外どうしで同じ名前のものが並ぶときは、作業フォルダの名前も、それも
    /// 同じなら立てた時刻も添える
    func name(of id: String) -> String {
        // 終わって一覧から外れたもの(知らせの送り手など)も、本体の記録が残っているあいだは、役まで分かる
        guard let s = sessions.first(where: { $0.id == id }) ?? all.first(where: { $0.id == id }) else {
            // 一覧に無い(知らせの送り手など)。本体が決めた ID は、頭がエージェントの名前。ほかは、人が決めた ID なのでそのまま出す
            if id == "human" { return "人" }
            if id.hasPrefix("garenne:") { return "garenne" }
            return id.split(separator: "-").first.flatMap { Agent(rawValue: String($0)) }.map(SessionView.label) ?? id
        }
        // 同じタスクに並ぶもの(どちらもタスクの外にいるものも)と見分ける
        let mine = Set(openTasks(of: id).map(\.id))
        let same = sessions.filter { o in
            guard o.id != id, o.name == s.name else { return false }
            let theirs = openTasks(of: o.id).map(\.id)
            return mine.isEmpty ? theirs.isEmpty : !mine.isDisjoint(with: theirs)
        }
        guard !same.isEmpty else { return s.name }
        let folder = (s.cwd as NSString).lastPathComponent
        let twins = same.contains { ($0.cwd as NSString).lastPathComponent == folder }
        let started = Date(timeIntervalSince1970: Double(s.startedMs) / 1000).formatted(date: .numeric, time: .standard)
        return "\(s.name)(\(folder)\(twins ? "、\(started) に開始" : ""))"
    }

    /// タスクの題も添えた名前(どのタスクのものかが、まわりから分からないところで使う)
    func fullName(of id: String) -> String {
        name(of: id) + openTasks(of: id).map { "「\($0.title)」" }.joined()
    }

    /// 質問の背景に出る相対パスの基準:聞いたセッションの場所。本体が聞いたものは、そのタスクのセッションの場所(worktree)
    func cwd(of ask: Ask) -> String? {
        let t = tasks.first { $0.id == ask.task }
        let ids = [ask.from, t?.lead].compactMap { $0 } + (t?.sessions ?? [])
        return ids.lazy.compactMap { id in self.all.first { $0.id == id }?.cwd }.first
    }

    /// そのセッションの入っている、開いているタスク(リードは、2つ持つことがある)
    func openTasks(of id: String) -> [TaskView] {
        tasks.filter { !($0.closed ?? false) && $0.sessions.contains(id) }
    }

    /// 1つだけ選ぶなら、人の答えを待っているもの、無ければはじめのもの
    func openTask(of id: String) -> TaskView? {
        let mine = openTasks(of: id)
        return mine.first { t in asks.contains { $0.task == t.id && $0.onlyHuman } } ?? mine.first
    }

    /// 開いているタスクの題(2つ持つなら、並べる)
    func openTitle(of id: String) -> String? {
        let mine = openTasks(of: id).map(\.title)
        return mine.isEmpty ? nil : mine.joined(separator: "・")
    }
}

struct SessionRow: View {
    let session: SessionView
    let name: String
    /// どのタスクのものか(タスクの下に並べないところで添える)
    var task: String?

    var body: some View {
        HStack {
            Circle().fill(color).frame(width: 7, height: 7)
            VStack(alignment: .leading, spacing: 1) {
                Text(name).font(.body.weight(.medium)).lineLimit(1)
                Text(subtitle).font(.subheadline).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                // エージェントの状態の説明は、ポインタを置かなくても見えるよう、行に出す
                if let a = ActivityBadge(activity: session.activity) {
                    Text(a.help).font(.subheadline).foregroundStyle(a.color).lineLimit(2)
                }
            }
            Spacer()
            if let a = ActivityBadge(activity: session.activity) {
                a
            }
            if session.held {
                Image(systemName: "pause.circle").foregroundStyle(.orange).help("割り込みのあと、人の次の1行を待っている")
            }
            if session.unread > 0 {
                Text("\(session.unread)").font(.caption.bold()).padding(.horizontal, 6).padding(.vertical, 1)
                    .background(Capsule().fill(.tint)).foregroundStyle(.white)
                    .help("済んでいない通知")
            }
        }
        .help(hint)
    }

    /// ポインタを置いたときの説明
    var hint: String { [name, session.notBegun ? SessionView.notBegunHelp : nil, session.picked, session.id, session.cwd].compactMap { $0 }.joined(separator: "\n") }

    private var color: Color {
        switch session.state {
        case "running": session.isStopped || session.notBegun ? .orange : .green
        case "exited": .gray
        default: .secondary.opacity(0.4)
        }
    }

    private var subtitle: String {
        let state = switch session.state {
        case "running": session.notBegun ? SessionView.notBegunText : "動いている"
        case "exited": session.exit.map { $0 == 0 ? "終わった" : "終わった(終了コード \($0))" } ?? "終わった"
        case "gone": "もう無い"
        case "unknown": "様子が分からない"
        default: session.state
        }
        return [task, state, session.cwd].compactMap { $0 }.joined(separator: " · ")
    }
}

/// 役の名前(本体の値と、画面に出す言葉)
enum RoleName {
    /// いま付けられる役(レビューはまだ)
    static let assignable: [Role] = [.desk, .lead, .implement]

    static func label(_ role: Role) -> String {
        switch role {
        case .desk: "メインエージェント"
        case .lead: "タスクリード"
        case .implement: "実装"
        case .review: "レビュー"
        }
    }
}

/// エージェントの状態の印。動いている・承認や答えを待っている・終わった・失敗した
struct ActivityBadge: View {
    let state: String
    let kind: String?
    let msg: String?

    init?(activity: AgentStatus?) {
        // 待っている(idle)は、説明があるときだけ出す
        guard let a = activity, a.state != "idle" || a.msg != nil else { return nil }
        state = a.state
        kind = a.kind
        msg = a.msg
    }

    var body: some View {
        Image(systemName: symbol).foregroundStyle(color)
    }

    private var symbol: String {
        switch state {
        case "working": "bolt.fill"
        case "blocked": kind == "question" ? "questionmark.bubble.fill" : "hand.raised.fill"
        case "done": "checkmark.circle"
        case "error": "xmark.octagon.fill"
        case "idle": "moon.zzz"
        default: "circle.dotted"
        }
    }

    var color: Color {
        switch state {
        case "working": .blue
        case "blocked": .orange
        case "error": .red
        default: .secondary
        }
    }

    var help: String {
        let what = switch (state, kind) {
        case ("working", _): "動いている"
        case ("blocked", "permission"): "承認を待っている"
        case ("blocked", "question"): "答えを待っている"
        case ("blocked", "auth"): "ログインを待っている"
        case ("blocked", _): "人を待っている"
        case ("done", _): "終わった"
        case ("error", _): "失敗した"
        case ("idle", _): "待っている"
        default: state
        }
        return msg.map { "\(what):\($0)" } ?? what
    }
}

/// 選んだセッションの済んでいない知らせ。済ませるのはエージェント(`garenne inbox`)なので、ここでは見せるだけ
struct NoticeBanner: View {
    let session: String
    @ObservedObject var model: SessionsModel
    /// 一覧の絵として、本物の上に重ねるときの、地の濃さ。本物に重なるにつれて消し、半透明の地が二重にならないようにする
    var cover: Double?
    @ObservedObject private var overview = OverviewState.shared

    var body: some View {
        let notices = model.notices[session] ?? [], open = model.openNotices.contains(session)
        // 上に一覧の絵が重なっているあいだは、本物の字を隠す(絵の地が透けたとき、字が二重に見えないように)
        let covered = cover == nil && overview.flying && overview.solid == 1
        if !notices.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Button {
                    if open { model.openNotices.remove(session) } else { model.openNotices.insert(session) }
                } label: {
                    Label("済んでいない通知 \(notices.count) 件", systemImage: open ? "chevron.down" : "chevron.right")
                        .font(.callout.bold())
                }
                .buttonStyle(.plain)
                if open {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(notices) { n in
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("#\(n.seq) \(model.fullName(of: n.from)) から(\(n.kind.rawValue))").font(.caption).foregroundStyle(.secondary)
                                        .help(n.from)
                                    Text(n.body).font(.callout).textSelection(.enabled)
                                }
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 200)
                }
            }
            .opacity(covered ? 0 : 1)
            .padding(10)
            .background {
                ZStack {
                    if cover != nil { Color(nsColor: .windowBackgroundColor) }
                    Color.yellow.opacity(0.15)
                }
                .opacity(cover ?? 1)
                .animation(cover == nil ? nil : OverviewState.coverOut, value: cover)
            }
        }
    }
}

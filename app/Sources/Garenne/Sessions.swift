import Foundation
import SwiftUI

/// 本体が立てたセッション(`garenne sessions --json` の1つ)
struct SessionView: Codable, Identifiable, Equatable {
    let id: String
    let agent: String
    let cwd: String
    let stopped: Bool
    /// 持ち手での様子:running・exited・gone・unknown
    let state: String
    let exit: UInt32?
    let status: InboxStatus?
    /// エージェントの状態(hook が持ち手に送ったもの。state・kind・msg・title)
    let activity: [String: String]?
    /// 人がシェルのペインで立てたエージェント。`pty` はそのシェルの持ち手のセッション
    let pane: Bool?
    let pty: String
    /// 人が付けた役(desk・lead・implement・review)
    let role: String?

    var unread: UInt64 { status.map { $0.arrived - $0.read } ?? 0 }
    var held: Bool { status?.held ?? false }
}

struct InboxStatus: Codable, Equatable {
    let arrived: UInt64
    let read: UInt64
    let held: Bool
}

/// 届いた知らせ(`garenne inbox --peek --json` の1つ)
struct Notice: Codable, Identifiable, Equatable {
    let seq: UInt64
    let from: String
    let kind: String
    let body: String
    let at_ms: UInt64
    var id: UInt64 { seq }
}

/// garenne の CLI を呼ぶ
enum GarenneCLI {
    /// 走らせて、標準出力を返す。失敗したら標準エラーを投げる
    static func run(_ args: [String], timeout: TimeInterval = 10) async throws -> Data {
        guard let bin = Launch.binary("garenne", envKey: "GARENNE_BIN") else {
            throw CLIError.message("garenne が見つからない。nix build .#garenne を流すか、GARENNE_BIN を付けて起動する")
        }
        return try await withCheckedThrowingContinuation { cont in
            DispatchQueue.global().async {
                let p = Process()
                p.executableURL = URL(fileURLWithPath: bin)
                p.arguments = args
                // 画面は人の入り口なので、セッションの印を受け継がない(画面をエージェントの中から立てても、人の頼みとして届くように)
                var env = ProcessInfo.processInfo.environment
                for k in ["GARENNE_SESSION_ID", "GARENNE_AGENT", "GARENNE_STATUS_TOKEN"] { env.removeValue(forKey: k) }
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
                        cont.resume(throwing: CLIError.message("garenne \(args.first ?? "") が \(Int(timeout)) 秒で終わらなかった"))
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

/// 本体が立てたセッションの一覧と、ペインに開いているセッションの済んでいない知らせ。1 秒おきに本体に聞き直す
@MainActor
final class SessionsModel: ObservableObject {
    @Published var sessions: [SessionView] = []
    /// ペインに開いているセッションごとの、済んでいない知らせ
    @Published var notices: [String: [Notice]] = [:]
    @Published var error: String?
    /// ペインに開いているセッション
    var watched: Set<String> = [] {
        didSet {
            if oldValue != watched {
                // 閉じたペインのつなぎは忘れる(開き直したときに、動いているかを確かめ直すように)
                attached.formIntersection(watched)
                notices = notices.filter { watched.contains($0.key) }
                syncAttached()
                refresh()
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

    private var timer: Timer?
    private var busy = false
    /// 読み直している最中に、もう一度読み直すよう頼まれた
    private var again = false

    init() {
        refresh()
        // 状態(承認待ちなど)の変わり目に遅れすぎないよう、1 秒おきに読む(本体から押し出す形は、あとで足す)
        let t = Timer(timeInterval: 1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
        // メニューを開いているあいだや、分割を引いているあいだも読み直す
        RunLoop.main.add(t, forMode: .common)
        timer = t
    }

    func refresh() {
        // 読み直している最中なら、終わってからもう一度読む(選び替えた直後の知らせを落とさないように)
        guard !busy else {
            again = true
            return
        }
        busy = true
        again = false
        let open = watched
        Task {
            defer {
                busy = false
                if again { refresh() }
            }
            do {
                let data = try await GarenneCLI.run(["sessions", "--json"])
                let list = try JSONDecoder().decode([SessionView].self, from: data)
                // 止めて持ち手からも外れたものと、終わったシェルのペインのエージェント(シェルは残るので、持ち手からは
                // 外れない)は出さない(済んでいない知らせが残るものは出す)
                sessions = list.filter {
                    let done = $0.stopped && ($0.state == "gone" || $0.pane == true)
                    return (!done || $0.unread > 0) && !hidden.contains($0.id)
                }
                syncAttached()
                error = nil
                // セッションごとに読む(1つ読めなくても、ほかのペインの知らせは消さない)
                var fresh: [String: [Notice]] = [:]
                for s in list where open.contains(s.id) && s.unread > 0 {
                    if let d = try? await GarenneCLI.run(["inbox", "--peek", "--session", s.id, "--json"]),
                       let n = try? JSONDecoder().decode([Notice].self, from: d) {
                        fresh[s.id] = n
                    } else {
                        // 読めなかったものは、前に読めた分を見せ続ける(済んでいない知らせが消えて見えないように)
                        fresh[s.id] = notices[s.id]
                    }
                }
                // 読んでいるあいだに閉じたペインの分は捨てる
                notices = fresh.filter { watched.contains($0.key) }
            } catch {
                self.error = error.localizedDescription
                // 読めなかった知らせは、古いまま見せない
                notices = [:]
            }
        }
    }

    func start(_ agent: String) {
        Task {
            do {
                // 本体を立てるところから始まることがあるので、期限は長めにする
                let data = try await GarenneCLI.run(["start", agent, "--cwd", NSHomeDirectory()], timeout: 60)
                let id = String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
                // 立てた本人が開くので、一覧に載るのを待たずにつなぐ(すぐ終わっても、そのエラーの出力が見られる)
                attached.insert(id)
                Workspace.shared.open(.session(id))
                refresh()
            } catch {
                self.error = error.localizedDescription
            }
        }
    }

    /// 役を付ける(`none` は外す)。窓口は1つだけで、付けるとほかのセッションから移る(本体が決める)
    func setRole(_ id: String, _ role: String) {
        Task {
            do {
                _ = try await GarenneCLI.run(["role", id, role])
                refresh()
            } catch {
                self.error = error.localizedDescription
            }
        }
    }

    func stop(_ id: String) {
        Task {
            do {
                // 選んでいるものは外さない(止まるまでの出力を、つないだターミナルで見られるように)
                _ = try await GarenneCLI.run(["stop", id])
                refresh()
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

/// 左の一覧
struct SessionList: View {
    @ObservedObject var model: SessionsModel
    @ObservedObject private var ws = Workspace.shared
    /// シェルの行の印(セッションの ID は小文字と数字と . _ - だけなので重ならない)
    static let shellTag = "#shell"

    var body: some View {
        // 選んでいるのは、手前のペインの中身。選ぶと、手前のペインで開く(どこかに開いていればそこへ移る)。
        // シェルの行には専用の印を当てる(nil は、空きをクリックして選びを外したときにも書かれるので使わない)
        let picked = Binding<String?>(
            get: {
                switch ws.focusedPane?.content {
                case .session(let id): id
                default: SessionList.shellTag
                }
            },
            set: { v in
                guard let v else { return }
                if v == SessionList.shellTag {
                    ws.showShell()
                } else if let s = model.sessions.first(where: { $0.id == v }), s.pane == true {
                    // シェルのペインのエージェントは、そのシェルのペインに移る(持ち手に二重につながないように)
                    if !ws.showShell(pty: s.pty) {
                        model.error = "\(s.id) のシェルのペインはもう閉じている"
                    }
                } else {
                    ws.open(.session(v))
                }
            }
        )
        List(selection: picked) {
            WorkspaceBar()
            Label("シェル", systemImage: "terminal").tag(String?.some(SessionList.shellTag))
            Section("セッション") {
                ForEach(model.sessions) { s in
                    SessionRow(session: s).tag(String?.some(s.id))
                        .contextMenu {
                            // 動いているものにだけ付ける(本体も、持ち手で動いていないものは断る)
                            if !s.stopped && s.state == "running" {
                                Menu("役") {
                                    ForEach(RoleName.assignable, id: \.self) { r in
                                        Button(RoleName.label(r)) { model.setRole(s.id, r) }.disabled(s.role == r)
                                    }
                                    // レビューは読むだけの設定で立て直してから付けるので、まだ付けられない
                                    Button(RoleName.label("review")) {}.disabled(true)
                                    if s.role != nil {
                                        Divider()
                                        Button("外す") { model.setRole(s.id, "none") }
                                    }
                                }
                            }
                            // シェルのペインのエージェントは、本体からは止めない(ペインで止める)
                            if s.pane != true { Button("止める") { model.stop(s.id) } }
                            // シェルのペインのエージェントは、終わりを本体に知らせられなかったとき止まった印が付かないので、
                            // 持ち手で動いていなければ外せるようにする
                            // (シェルが動いていれば running と出るので、様子によらず外せるようにする)
                            if (s.stopped && s.state != "running") || s.pane == true {
                                // 済ませるエージェントがもういないので、人が画面の一覧から外す(記録は残る)
                                Button("一覧から外す") { model.hide(s.id) }
                            }
                        }
                }
            }
        }
        .listStyle(.sidebar)
        .toolbar {
            Menu {
                Button("Claude Code") { model.start("claude") }
                Button("Codex") { model.start("codex") }
            } label: {
                Label("立てる", systemImage: "plus")
            }
        }
        .safeAreaInset(edge: .bottom) {
            if let e = model.error {
                Text(e).font(.caption).foregroundStyle(.red).padding(8).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

struct SessionRow: View {
    let session: SessionView

    var body: some View {
        HStack {
            Circle().fill(color).frame(width: 7, height: 7)
            VStack(alignment: .leading, spacing: 1) {
                Text(session.id).font(.body.monospaced())
                Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                // エージェントの状態の説明は、ポインタを置かなくても見えるよう、行に出す
                if let a = ActivityBadge(activity: session.activity) {
                    Text(a.help).font(.caption).foregroundStyle(a.color).lineLimit(2)
                }
            }
            Spacer()
            if let r = session.role {
                Text(RoleName.label(r)).font(.caption.bold()).padding(.horizontal, 6).padding(.vertical, 1)
                    .background(Capsule().strokeBorder(.secondary.opacity(0.6)))
                    .help("役")
            }
            if let a = ActivityBadge(activity: session.activity) {
                a
            }
            if session.held {
                Image(systemName: "pause.circle").foregroundStyle(.orange).help("割り込みのあと、人の次の1行を待っている")
            }
            if session.unread > 0 {
                Text("\(session.unread)").font(.caption.bold()).padding(.horizontal, 6).padding(.vertical, 1)
                    .background(Capsule().fill(.tint)).foregroundStyle(.white)
                    .help("済んでいない知らせ")
            }
        }
    }

    private var color: Color {
        switch session.state {
        case "running": session.stopped ? .orange : .green
        case "exited": .gray
        default: .secondary.opacity(0.4)
        }
    }

    private var subtitle: String {
        let state = session.state == "exited" ? "exited(\(session.exit.map(String.init) ?? "?"))" : session.state
        return "\(session.agent) · \(state) · \(session.cwd)"
    }
}

/// 役の名前(本体の値と、画面に出す言葉)
enum RoleName {
    /// いま付けられる役(レビューはまだ)
    static let assignable = ["desk", "lead", "implement"]

    static func label(_ role: String) -> String {
        switch role {
        case "desk": "窓口"
        case "lead": "リード"
        case "implement": "実装"
        case "review": "レビュー"
        default: role
        }
    }
}

/// エージェントの状態の印。動いている・承認や答えを待っている・終わった・失敗した
struct ActivityBadge: View {
    let state: String
    let kind: String?
    let msg: String?

    init?(activity: [String: String]?) {
        // 待っている(idle)は、説明があるときだけ出す
        guard let a = activity, let state = a["state"], state != "idle" || a["msg"] != nil else { return nil }
        self.state = state
        kind = a["kind"]
        msg = a["msg"]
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
    let notices: [Notice]
    @State private var open = false

    var body: some View {
        if !notices.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Button {
                    open.toggle()
                } label: {
                    Label("済んでいない知らせ \(notices.count) 件", systemImage: open ? "chevron.down" : "chevron.right")
                        .font(.callout.bold())
                }
                .buttonStyle(.plain)
                if open {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(notices) { n in
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("#\(n.seq) \(n.from) から(\(n.kind))").font(.caption).foregroundStyle(.secondary)
                                    Text(n.body).font(.callout).textSelection(.enabled)
                                }
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 200)
                }
            }
            .padding(10)
            .background(.yellow.opacity(0.15))
        }
    }
}

import SwiftUI

/// 人の番の質問の一覧
struct AsksView: View {
    let mac: Mac
    let round: Round
    let board: Board
    let remote: Remote
    /// 開いている画面。`navigationDestination(isPresented:)` だと、質問の画面を作り直し続けて CPU を使い切る
    @State private var path: [Page] = []
    @State private var parting = false
    @State private var licenses = false
    @Environment(\.scenePhase) private var phase
    @State private var failed: String?

    var body: some View {
        NavigationStack(path: $path) {
            content
                .navigationTitle("質問")
                .toolbar {
                    Menu("Mac", systemImage: "desktopcomputer") {
                        Section(mac.registration?.at.text ?? "") {
                            Button("この iPhone の登録を外す…", systemImage: "xmark.circle", role: .destructive) { parting = true }
                        }
                        Button("使っているソフトウェア", systemImage: "doc.text") { licenses = true }
                    }
                }
                .safeAreaInset(edge: .bottom, spacing: 0) { Foot(mac: mac, round: round) }
                .navigationDestination(for: Page.self) { page in
                    switch page {
                    case .run: RunView(mac: mac, round: round)
                    case .candidates: CandidatesView(board: board)
                    case .candidate(let id): CandidateView(id: id, board: board, mac: mac)
                    case .remote: RemoteView(mac: mac, remote: remote)
                    case .terminal(let id, let name):
                        TerminalPage(remote: remote, session: id, name: name) {
                            if case .terminal(id, _) = path.last { path.removeLast() }
                        }
                    }
                }
                // 取り消すと、答えた質問に戻る
                .onChange(of: round.current?.id) { if round.current != nil, path.isEmpty { path = [.run] } }
                .onChange(of: path) {
                    if path.isEmpty { round.leave() }
                    // 画面を離れたら閉じ、一覧も離れたら切る
                    if case .terminal = path.last {} else { remote.close() }
                    if !path.contains(.remote) { remote.stop() }
                }
                #if DEBUG
                // 試しの撮影で、いちばん上の質問を開く
                .task(id: mac.state != nil) {
                    let show = ProcessInfo.processInfo.environment["GARENNE_TRIAL_SHOW"]
                    guard let show, !show.isEmpty, mac.state != nil, path.isEmpty else { return }
                    round.start()
                    if show == "later" {
                        try? await Task.sleep(for: .seconds(2))
                        round.postpone()
                    }
                    // 答えてから回す(両方の取り消しが並ぶ)
                    if show == "both", let ask = round.current, let c = ask.choices.first {
                        try? await Task.sleep(for: .seconds(1))
                        round.answer(c, to: ask)
                        try? await Task.sleep(for: .seconds(1.5))
                        round.postpone()
                    }
                    if show == "answer", let ask = round.current, let c = ask.choices.first {
                        try? await Task.sleep(for: .seconds(1))
                        round.answer(c, to: ask)
                    }
                }
                #endif
        }
        // 候補を見ているあいだだけ、看板を読む。中の画面に付けると、次の画面に隠れたときに止まるので、外に付ける
        .task(id: Reading(on: phase == .active && path.contains(.candidates), registration: mac.registration)) {
            guard phase == .active, path.contains(.candidates) else { return }
            await board.watch()
        }
        .confirmationDialog("この iPhone の登録を外す?", isPresented: $parting, titleVisibility: .visible) {
            Button("登録を外す", role: .destructive) {
                do { try mac.part() } catch { failed = error.localizedDescription }
            }
        } message: {
            Text("もう一度見るには、登録し直す。Mac の側の登録は、Mac の「スマホにつなぐ…」で取り消す。")
        }
        .sheet(isPresented: $licenses) { LicensesView() }
        .alert("登録を外せない", isPresented: .init(get: { failed != nil }, set: { if !$0 { failed = nil } })) {
        } message: {
            Text(failed ?? "")
        }
    }

    enum Page: Hashable { case run, candidates, candidate(String), remote, terminal(String, String) }

    private struct Reading: Equatable {
        let on: Bool
        let registration: Registration?
    }

    @ViewBuilder private var content: some View {
        if mac.state != nil {
            List {
                // ターミナルの行がいつもあるので、一覧の上に重ねずに、1つの行で出す
                if round.todo.isEmpty, round.postponed.isEmpty {
                    Section { Label("答えを待っているものは無い", systemImage: "checkmark.circle").foregroundStyle(.secondary) }
                }
                if !round.todo.isEmpty {
                    Section {
                        Button {
                            round.start()
                        } label: {
                            Text(round.todo.count > 1 ? "\(round.todo.count)件をまとめて答える" : "答える").frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.borderedProminent)
                        .controlSize(.large)
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                    }
                    Section { ForEach(round.todo, id: \.id, content: row) }
                }
                if !round.postponed.isEmpty {
                    Section("あとで") { ForEach(round.postponed, id: \.id, content: row) }
                }
                if let n = mac.state?.candidates, n > 0 {
                    Section {
                        NavigationLink(value: Page.candidates) { LabeledContent("候補のチケット", value: "\(n)件") }
                    } footer: {
                        Text("着手してよいものを選べる。")
                    }
                }
                Section { NavigationLink(value: Page.remote) { Label("ターミナル", systemImage: "terminal") } }
            }
            .refreshable { await mac.refresh() }
        } else if let t = mac.trouble {
            ScrollView {
                ContentUnavailableView(t.title, systemImage: "wifi.exclamationmark", description: Text(t.hint))
                    .containerRelativeFrame(.vertical)
            }
            .refreshable { await mac.refresh() }
        } else {
            ProgressView("読んでいる…").frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func row(_ ask: AskShown) -> some View {
        Button {
            round.start(ask)
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                Text(ask.question).font(.headline).foregroundStyle(.primary)
                if !ask.source.isEmpty { Text(ask.source).font(.subheadline).foregroundStyle(.secondary) }
                if let why = round.failures[ask.id] { Text(why).font(.footnote).foregroundStyle(.orange) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}

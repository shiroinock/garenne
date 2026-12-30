import SwiftUI

@main
struct GarenneApp: App {
    @UIApplicationDelegateAdaptor private var bell: Bell
    @State private var mac: Mac
    @State private var round: Round
    @State private var board: Board
    @State private var remote = Remote(hand: FaceHand())

    init() {
        let mac = Mac(keep: KeychainKeep(), seal: Seal.make)
        _mac = State(initialValue: mac)
        _round = State(initialValue: Round(mac: mac))
        _board = State(initialValue: Board(mac: mac))
    }

    var body: some Scene {
        WindowGroup { RootView(mac: mac, round: round, board: board, remote: remote, bell: bell) }
    }
}

struct RootView: View {
    let mac: Mac
    let round: Round
    let board: Board
    let remote: Remote
    let bell: Bell
    @Environment(\.scenePhase) private var phase

    var body: some View {
        Group {
            if mac.registration == nil {
                PairView(mac: mac)
            } else {
                AsksView(mac: mac, round: round, board: board, remote: remote)
            }
        }
        .veiled()
        .alert("届かなかった文がある", isPresented: .init(get: { round.lost != nil }, set: { if !$0 { round.lost = nil } }), presenting: round.lost) { l in
            Button("文を写す") { UIPasteboard.general.string = l.text }
            Button("閉じる", role: .cancel) {}
        } message: { l in
            Text("「\(l.question)」は、送る前に閉じていた(ほかで答えたか、取り下げられた)。\n\n\(l.text)")
        }
        .onChange(of: mac.registration) {
            round.reset()
            board.reset()
            remote.stop()
            if mac.registration == nil { bell.stop() }
        }
        .onChange(of: mac.state) { round.tidy() }
        // いま読めた数だけを使う(読めないときに、古い数で通知を片付けない)
        .onChange(of: mac.readAt) { if mac.readAt != nil, phase == .active { bell.show(mac.asks.count) } }
        // 閉じたら、取り消しを待っている答えも送る
        .onChange(of: phase) { if phase == .background { remote.stop(); sendAndSleep(); bell.leave() } }
        // 前に出ているあいだだけ読む。登録し直したら、読み直す
        .task(id: Watching(on: phase == .active, registration: mac.registration)) {
            guard phase == .active else { return }
            mac.wake()
            await mac.watch()
        }
        .task(id: Watching(on: phase == .active, registration: mac.registration)) {
            guard phase == .active, mac.registration != nil else { return }
            await bell.ask()
        }
        .task(id: Telling(watching: Watching(on: phase == .active, registration: mac.registration), token: bell.token, decided: bell.decided)) {
            guard phase == .active, bell.decided, let topic = Bundle.main.bundleIdentifier else { return }
            // 許しを取り下げたことも、つながり次第伝える
            while !Task.isCancelled, await !mac.tell(PushReq(token: bell.token, topic: topic)) {
                try? await Task.sleep(for: .seconds(10))
            }
        }
    }

    /// 裏に回ってからも、送り終わるまでは止められないようにする
    private func sendAndSleep() {
        let app = UIApplication.shared
        var id = UIBackgroundTaskIdentifier.invalid
        func end() {
            app.endBackgroundTask(id)
            id = .invalid
        }
        id = app.beginBackgroundTask { end() }
        Task {
            await round.settle()
            end()
        }
    }

    private struct Telling: Equatable {
        let watching: Watching
        let token: String?
        let decided: Bool
    }

    private struct Watching: Equatable {
        let on: Bool
        let registration: Registration?
    }
}

extension View {
    /// アプリの切り替えの絵に、質問や登録の番号を残さない。シートは別に重なるので、シートの中身にも付ける
    func veiled() -> some View { modifier(Veil()) }
}

private struct Veil: ViewModifier {
    @Environment(\.scenePhase) private var phase

    func body(content: Content) -> some View {
        content.overlay {
            if phase != .active {
                Rectangle().fill(.background).ignoresSafeArea()
                    .overlay { Image(systemName: "eye.slash").font(.largeTitle).foregroundStyle(.secondary) }
            }
        }
    }
}

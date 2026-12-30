import Foundation
import Observation

/// つないでいる Mac の様子。登録と、質問の一覧を持つ
@MainActor @Observable
final class Mac {
    private(set) var registration: Registration?
    /// 最後に読めた一覧(まだなら nil)。つながらなくなっても、読めたところまでは出しておく
    private(set) var state: Shown?
    private(set) var readAt: Date?
    /// いま読めていないわけ
    private(set) var trouble: Trouble?
    /// 登録を外したわけ(登録の画面に出す)
    private(set) var parted: String?

    /// 登録があるかを、まだ読めていない
    @ObservationIgnored private var unreadable = false
    @ObservationIgnored private var stamp: String?
    /// 渡し終えた、通知の届け先
    @ObservationIgnored private var told: (Registration, String?)?
    /// 読みに行った回の番号と、最後に使った答えの番号(引いて更新と取り直しが重なって、古い答えがあとから届いても使わない)
    @ObservationIgnored private var asked = 0
    @ObservationIgnored private var used = 0
    private let keep: any Keep
    private let door: @Sendable (Address) -> Door
    private let seal: @Sendable () -> Seal?

    init(keep: any Keep, seal: @escaping @Sendable () -> Seal? = { nil }, door: @escaping @Sendable (Address) -> Door = { Door(at: $0) }) {
        self.seal = seal
        self.keep = keep
        self.door = door
        wake()
    }

    /// 登録を読む。ロックしているあいだに立ち上がると、キーチェーンを読めないので、前に出るたびに呼ぶ
    func wake() {
        guard registration == nil else { return }
        do {
            registration = try keep.load()
            if unreadable || registration != nil { parted = nil }
            unreadable = false
        } catch {
            unreadable = true
            parted = error.localizedDescription
        }
    }

    /// 人の番の質問
    var asks: [AskShown] { state?.asks.filter(\.mine) ?? [] }

    func pair(_ link: PairLink) async throws {
        let seal = self.seal()
        let got = try await door(link.at).pair(code: link.code, key: seal?.open)
        // ID を返さない前の版の Mac は、鍵も受け取っていない
        let r = Registration(at: link.at, token: got.token, id: got.id, seal: got.id == nil ? nil : seal?.blob)
        try keep.save(r)
        forget()
        parted = nil
        registration = r
    }

    /// この端末から登録を外す(Mac の側の登録は、Mac の画面で取り消す)
    func part() throws {
        try keep.clear()
        forget()
        registration = nil
    }

    /// 一覧を読む
    func refresh() async {
        guard let r = registration else { return }
        asked += 1
        let n = asked
        /// 待つあいだに、登録し直したか外したか、もっと新しい答えを使っていたら、使わない
        func stale() -> Bool {
            if registration != r || Task.isCancelled || n < used { return true }
            used = n
            return false
        }
        do {
            let got = try await door(r.at).state(token: r.token, since: stamp)
            if stale() { return }
            if let got {
                stamp = got.stamp
                if state != got.state { state = got.state }
            }
            readAt = .now
            if trouble != nil { trouble = nil }
        } catch {
            if stale() { return }
            if error == .unregistered {
                // もう使えないトークンは残さない
                try? keep.clear()
                forget()
                registration = nil
                parted = "この iPhone の登録は、Mac で取り消されている。もう一度登録する。"
            } else if trouble != error {
                trouble = error
            }
        }
    }

    /// 答えを `to`(答えたときの登録先)に送る
    func answer(_ a: AnswerReq, to: Registration) async throws(Trouble) {
        try await door(to.at).answer(a, token: to.token)
    }

    /// 通知の届け先を Mac に渡す(token が無ければ、もう送らないでもらう)。同じものは、立ち上がってから1度だけ。
    /// 届かなかったので、また渡すべきなら false
    @discardableResult func tell(_ p: PushReq) async -> Bool {
        guard let r = registration else { return true }
        let now = (r, p.token)
        if let told, told == now { return true }
        do {
            try await door(r.at).push(p, token: r.token)
        } catch {
            // 断られたもの(通知を知らない古い Mac も含む)は、くり返しても同じ。次に前に出たときに、また渡す
            if case .refused = error { return true }
            return error == .unregistered
        }
        if registration == r { told = now }
        return true
    }

    /// 看板を `from` から読む
    func board(since: String?, from: Registration) async throws(Trouble) -> BoardReply? {
        try await door(from.at).board(token: from.token, since: since)
    }

    /// 候補を、着手してよいにする
    func pick(_ ticket: String, to: Registration) async throws(Trouble) {
        try await door(to.at).pick(ticket, token: to.token)
    }

    /// 背景に書かれた画像
    func image(_ key: String) async throws(Trouble) -> Data {
        guard let r = registration else { throw .unregistered }
        return try await door(r.at).image(key, token: r.token)
    }

    /// 開いているあいだ、読み続ける
    func watch() async {
        while !Task.isCancelled, registration != nil {
            await refresh()
            try? await Task.sleep(for: .seconds(3))
        }
    }

    private func forget() {
        state = nil
        readAt = nil
        stamp = nil
        trouble = nil
        told = nil
    }
}

extension Trouble {
    var title: String {
        switch self {
        case .offline: "ネットにつながっていない"
        case .noTailnet: "Tailscale がつながっていない"
        case .unreachable: "Mac に届かない"
        case .closed: "Mac の garenne が待っていない"
        case .unregistered: "登録が無い"
        case .gone: "もう聞いていない"
        case .refused: "Mac に断られた"
        case .mismatch: "Mac の garenne と版が合わない"
        }
    }

    var hint: String {
        switch self {
        case .offline: "Wi-Fi かモバイル通信を確かめる。"
        case .noTailnet: "Tailscale のアプリを開いて、つなぐ。つながるまで、Mac には何も送らない。"
        case .unreachable: "Mac が起きているか、Mac の Tailscale がつながっているかを確かめる。"
        case .closed: "Mac で garenne が動いていて、「スマホのアプリからつなげるようにする」が入っているかを確かめる。"
        case .unregistered: "Mac の画面で番号を出して、登録する。"
        case .gone: "ほかで答えたか、取り下げられた。"
        case .refused(let why): why
        case .mismatch: "Mac とこのアプリの、古いほうを新しくする。"
        }
    }
}

extension Trouble: LocalizedError {
    var errorDescription: String? { title }
    var recoverySuggestion: String? { hint }
}

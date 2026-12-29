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

    @ObservationIgnored private var stamp: String?
    private let keep: any Keep
    private let door: @Sendable (Address) -> Door

    init(keep: any Keep, door: @escaping @Sendable (Address) -> Door = { Door(at: $0) }) {
        self.keep = keep
        self.door = door
        do { registration = try keep.load() } catch { parted = error.localizedDescription }
    }

    /// 人の番の質問
    var asks: [AskShown] { state?.asks.filter(\.mine) ?? [] }

    func pair(_ link: PairLink) async throws {
        let token = try await door(link.at).pair(code: link.code)
        let r = Registration(at: link.at, token: token)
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
        do {
            let got = try await door(r.at).state(token: r.token, since: stamp)
            // 待つあいだに、登録し直したか外したなら、前のものの答えは使わない
            guard registration == r, !Task.isCancelled else { return }
            if let got {
                stamp = got.stamp
                if state != got.state { state = got.state }
            }
            readAt = .now
            if trouble != nil { trouble = nil }
        } catch {
            guard registration == r, !Task.isCancelled else { return }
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
    }
}

extension Trouble {
    var title: String {
        switch self {
        case .offline: "ネットにつながっていない"
        case .unreachable: "Mac に届かない"
        case .closed: "Mac の garenne が待っていない"
        case .unregistered: "登録が無い"
        case .refused: "Mac に断られた"
        case .mismatch: "Mac の garenne と版が合わない"
        }
    }

    var hint: String {
        switch self {
        case .offline: "Wi-Fi かモバイル通信を確かめる。"
        case .unreachable: "Tailscale のアプリで、つながっているかを確かめる。つながっていれば、Mac が眠っているか、切れている。"
        case .closed: "Mac で garenne が動いていて、「スマホのアプリからつなげるようにする」が入っているかを確かめる。"
        case .unregistered: "Mac の画面で番号を出して、登録する。"
        case .refused(let why): why
        case .mismatch: "Mac とこのアプリの、古いほうを新しくする。"
        }
    }
}

extension Trouble: LocalizedError {
    var errorDescription: String? { title }
    var recoverySuggestion: String? { hint }
}

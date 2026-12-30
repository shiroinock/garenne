import Foundation
import Observation

/// 人が選ぶのを待っている候補のチケット。見ているあいだだけ読む
@MainActor @Observable
final class Board {
    /// 着手してよいにするところ
    enum Pick: Equatable {
        case sending
        case done
        /// できなかったか、届いたか分からない。わけ
        case failed(String)
    }

    /// 読めた候補(優先度の高いものから。まだなら nil)
    private(set) var candidates: [TicketShown]?
    private(set) var trouble: Trouble?
    private(set) var picks: [String: Pick] = [:]

    @ObservationIgnored private var stamp: String?
    @ObservationIgnored private var of: Registration?
    /// 読みに行った回と、最後に使った答えの回(古い答えがあとから届いても使わない)
    @ObservationIgnored private var asked = 0
    @ObservationIgnored private var used = 0
    private let mac: Mac

    init(mac: Mac) { self.mac = mac }

    func refresh() async {
        guard let r = mac.registration else { return reset() }
        if of != r {
            reset()
            of = r
        }
        asked += 1
        let n = asked
        func stale() -> Bool {
            if mac.registration != r || of != r || Task.isCancelled || n < used { return true }
            used = n
            return false
        }
        do {
            let got = try await mac.board(since: stamp, from: r)
            if stale() { return }
            trouble = nil
            guard let got else { return }
            stamp = got.stamp
            let all = got.state.tickets.filter { $0.state == .candidate }
            // 同じ優先度のものは、本体の並びのまま
            candidates = [.high, .normal, .low].flatMap { p in all.filter { ($0.priority ?? .normal) == p } }
            // また候補に戻ったものは、もう一度選べる
            let ids = Set(all.map(\.id))
            picks = picks.filter { $0.value != .done || !ids.contains($0.key) }
        } catch {
            if stale() { return }
            trouble = error
            // 登録が取り消されていたら、登録の画面に戻す
            if error == .unregistered { await mac.refresh() }
        }
    }

    func watch() async {
        while !Task.isCancelled, mac.registration != nil {
            await refresh()
            try? await Task.sleep(for: .seconds(5))
        }
    }

    /// 着手してよいにする。続けて押しても、送るのは1回
    func pick(_ id: String) async {
        guard let r = mac.registration, r == of, picks[id] != .sending, picks[id] != .done else { return }
        picks[id] = .sending
        let result: Pick
        do {
            try await mac.pick(id, to: r)
            result = .done
        } catch {
            switch error {
            case .unreachable, .mismatch: result = .failed("届いたか分からない。\(error.hint)まだ候補に残っていれば、もう一度押す。")
            default: result = .failed([error.title, error.hint].filter { !$0.isEmpty }.joined(separator: "。"))
            }
        }
        guard mac.registration == r, of == r else { return }
        picks[id] = result
        if result == .done {
            candidates?.removeAll { $0.id == id }
            // 押す前に読み始めた答えには、まだ候補として載っている
            used = asked + 1
            asked += 1
            stamp = nil
        }
        await mac.refresh()
    }

    /// 登録が替わったか外れた。前の Mac の中身を残さない
    func reset() {
        candidates = nil
        trouble = nil
        picks = [:]
        stamp = nil
        of = nil
    }
}

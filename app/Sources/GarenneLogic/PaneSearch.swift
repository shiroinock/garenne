/// ペインの中の検索の様子と、GhosttyKit に頼むときの文。ウィンドウには触らない
public struct PaneSearch: Equatable, Sendable {
    /// 移る向き。番号は、いちばん下(新しい)の一致から数える
    public enum Move: Sendable {
        case older, newer
        public var action: String { self == .older ? "navigate_search:next" : "navigate_search:previous" }
    }

    /// 探せる範囲
    public enum Scope: Sendable {
        /// さかのぼった分も
        case everything
        /// いま見えている分だけ(エージェントが画面全体を自分で描いていて、流れた会話がターミナルに無い)
        case visible

        /// `isAgent` はエージェントのペインか。`total` と `shown` は、ターミナルが持っている行と、見えている行の数
        public init(isAgent: Bool, total: Int, shown: Int) { self = isAgent && total <= shown ? .visible : .everything }

        public var placeholder: String { self == .visible ? "見えている分だけを検索" : "ペインの中を検索" }
        public var nothing: String { self == .visible ? "見える分には無い" : "見つからない" }
    }

    public var scope = Scope.everything
    /// 欄の中身
    public var text = ""
    /// 一致の数(まだ分からなければ nil)
    public var total: Int?
    /// いまいる一致(0 から)
    public var selected: Int?

    public init(text: String = "", total: Int? = nil, selected: Int? = nil, scope: Scope = .everything) {
        (self.text, self.total, self.selected, self.scope) = (text, total, selected, scope)
    }

    /// 言葉を打ち替えたあとの様子。英字の大文字・小文字だけの違いは、GhosttyKit が同じ検索とみなし、数を送り直さないので、数を残す
    public func typing(_ now: String) -> PaneSearch {
        func folded(_ s: String) -> [UInt8] { s.utf8.map { (0x41...0x5A).contains($0) ? $0 + 0x20 : $0 } }
        var next = PaneSearch(text: now, scope: scope)
        if folded(now) == folded(text) { (next.total, next.selected) = (total, selected) }
        return next
    }

    /// GhosttyKit から来た数(負なら、無い)
    public static func count(_ n: Int) -> Int? { n < 0 ? nil : n }

    /// 空なら、検索をやめる(強調が消える)
    public static func find(_ text: String) -> String { "search:" + text }
    public static let end = "end_search"

    public var canMove: Bool { !text.isEmpty && (total ?? 0) > 0 }

    /// 欄の横に出す数
    public var label: String {
        guard !text.isEmpty, let total else { return "" }
        if total == 0 { return scope.nothing }
        guard let selected, selected < total else { return "\(total)件" }
        return "\(selected + 1)/\(total)"
    }
}

// 画面のうち、入れたものと出るものだけで決まるところ。ウィンドウ・アプリの状態・時刻・ファイルに触らないので、`swift test` だけで
// 確かめられる(app/Tests/GarenneLogicTests)。

/// 読んでいない出来事の紙芝居の、めくり方。読んだことになるのは、次へめくった1枚だけ
public struct SlideDeck: Equatable, Sendable {
    /// 1枚の名前と、中の出来事の名前
    public struct Page: Equatable, Sendable {
        public let id: String, keys: [String]
        public init(id: String, keys: [String]) { (self.id, self.keys) = (id, keys) }
    }

    /// 本体に頼む、印の動かし方
    public struct Mark: Equatable, Sendable {
        public let read: Bool, pages: [Page]
        public var keys: [String] { pages.flatMap(\.keys) }
    }

    public private(set) var pages: [Page]
    /// 何枚目か。`pages` の数と同じなら、終わりの1枚
    public private(set) var at = 0
    /// この回に読んだとした1枚
    public private(set) var done: Set<String> = []
    /// 「全部読んだ」で読んだとしたもの(取り消せるように)
    public private(set) var swept: [Page] = []
    /// そのうち、人が「読んでいない」に戻してあったもの
    private var sweptKept: Set<String> = []
    /// 人が「読んでいない」に戻したもの。もう1度めくって通っても、読んだとしない
    public private(set) var kept: Set<String> = []
    /// 1件ずつの記録を出しているか
    public private(set) var detailed = false
    /// めくった向き
    public private(set) var forward = true

    public init(_ pages: [Page] = []) { self.pages = pages }

    public var page: Page? { pages.indices.contains(at) ? pages[at] : nil }
    /// まだ読んだとしていない枚数
    public var left: Int { pages.filter { !done.contains($0.id) }.count }
    public var canGoBack: Bool { at > 0 }
    /// いまの1枚を、読んだとしてあるか
    public var isDone: Bool { page.map { done.contains($0.id) } ?? false }

    /// 次へ。見ていた1枚を読んだとする。`held`(押しっぱなし)では動かない(読んでいない何枚もを、読んだとしないように)
    public mutating func next(held: Bool = false) -> Mark? {
        guard !held, let p = page else { return nil }
        turn(to: at + 1)
        return kept.contains(p.id) ? nil : read([p])
    }

    /// 前へ。印は動かさない
    public mutating func previous() { if canGoBack { turn(to: at - 1) } }

    /// いまの1枚から後の、まだ読んでいないものを、全部読んだとする
    public mutating func readAll() -> Mark? {
        let rest = pages.dropFirst(at).filter { !done.contains($0.id) }
        guard !rest.isEmpty else { return nil }
        swept = rest
        sweptKept = kept.intersection(rest.map(\.id))
        kept.subtract(sweptKept)
        turn(to: pages.count)
        return read(rest)
    }

    /// 「全部読んだ」を取り消して、その前に見ていたところへ戻る
    public mutating func undoAll() -> Mark? {
        guard let first = swept.first, let i = pages.firstIndex(of: first) else { return nil }
        let back = swept
        swept = []
        kept.formUnion(sweptKept)
        turn(to: i)
        return unread(back)
    }

    /// いまの1枚を、読んでいないに戻す
    public mutating func putBack() -> Mark? {
        guard isDone, let p = page else { return nil }
        kept.insert(p.id)
        return unread([p])
    }

    /// 開いたあとに起きた、ここに無い出来事の数。`count` は、本体が数えた、読んでいないものの全部。送った印の答えを待っているあいだ
    /// (`settled` でない)は、`count` が古いので、分からないものとして 0 にする
    public func newer(count: Int, settled: Bool) -> Int {
        guard settled else { return 0 }
        return max(0, count - pages.filter { !done.contains($0.id) }.reduce(0) { $0 + $1.keys.count })
    }

    /// 記録できなかった印を、頼む前に戻す
    public mutating func revert(_ m: Mark) {
        if m.read { done.subtract(m.pages.map(\.id)) } else { done.formUnion(m.pages.map(\.id)) }
    }

    /// ↓。記録を出す。もう出ていれば true(下へ送る)
    public mutating func down() -> Bool {
        guard page != nil else { return false }
        defer { detailed = true }
        return detailed
    }

    public mutating func toggleDetail() { detailed.toggle() }

    /// esc。記録を出していればたたむ。でなければ true(閉じる)
    public mutating func escape() -> Bool {
        defer { detailed = false }
        return !detailed
    }

    private mutating func turn(to i: Int) { (forward, at, detailed) = (i > at, i, false) }

    private mutating func read(_ list: [Page]) -> Mark? {
        let new = list.filter { !done.contains($0.id) }
        guard !new.isEmpty else { return nil }
        done.formUnion(new.map(\.id))
        return Mark(read: true, pages: new)
    }

    private mutating func unread(_ list: [Page]) -> Mark {
        done.subtract(list.map(\.id))
        return Mark(read: false, pages: list)
    }
}

/// 紙芝居のキー
public enum SlideKey: CaseIterable, Hashable, Sendable {
    case next(held: Bool), previous, down, up, escape
    /// 質問の1枚で、選択肢を番号で選ぶ・「くわしく」を開け閉めする
    case choose(Int), detail

    /// 修飾キーを押しているものは、ほかの操作のつもりなので受けない
    public init?(code: UInt16, chars: String? = nil, held: Bool, modified: Bool) {
        guard !modified else { return nil }
        switch code {
        case 124: self = .next(held: held)
        case 123: self = .previous
        case 125: self = .down
        case 126: self = .up
        case 53: self = .escape
        default:
            guard let n = chars.flatMap({ Int($0) }), (0...9).contains(n) else { return nil }
            self = n == 0 ? .detail : .choose(n)
        }
    }

    /// ショートカットの一覧に出す順
    public static let allCases: [SlideKey] = [.next(held: false), .previous, .down, .up, .choose(1), .detail, .escape]

    public var line: KeyLine {
        switch self {
        case .next: KeyLine("次へ(見ていた1枚を読んだ)", "→")
        case .previous: KeyLine("前へ", "←")
        case .down: KeyLine("1件ずつの記録を出す・下に送る", "↓")
        case .up: KeyLine("上に送る", "↑")
        case .choose: KeyLine("質問の選択肢を番号で選ぶ", "1〜9")
        case .detail: KeyLine("質問の「くわしく」を開く・閉じる", "0")
        case .escape: KeyLine("記録をたたむ・閉じる", "esc")
        }
    }
}

/// 質問の1枚に出すもの
public enum SlideAsk: Equatable, Sendable {
    /// 答えるところを出す
    case open
    /// もう待っていない
    case gone
    /// 本体とつながっていないので、分からない
    case unknown
    /// 質問の1枚でない
    case none

    public static func of(asks: Bool, listed: Bool, linked: Bool) -> SlideAsk {
        !asks ? .none : listed ? .open : linked ? .gone : .unknown
    }
}

/// 紙芝居に出す文
public enum SlideWords {
    /// 起きたことの並び(「開いた → CI が通った」)。続けて同じなら、回数を添える
    public static func trail(_ events: [String]) -> String {
        var out: [(String, Int)] = []
        for e in events {
            if out.last?.0 == e { out[out.count - 1].1 += 1 } else { out.append((e, 1)) }
        }
        return out.map { $1 > 1 ? "\($0)(\($1) 回)" : $0 }.joined(separator: " → ")
    }

    /// 「3 / 8 枚」。終わりの1枚では出さない
    public static func position(_ deck: SlideDeck) -> String? { deck.page == nil ? nil : "\(deck.at + 1) / \(deck.pages.count) 枚" }

    /// どの1枚でも、同じ所に出すもの。分からなければ、分からないと書く(ほかの仕事の名前で代えない)
    public static func place(repo: String?, work: String?) -> (repo: String, work: String) {
        func or(_ s: String?, _ none: String) -> String { s.flatMap { $0.isEmpty ? nil : $0 } ?? none }
        return (or(repo, "リポジトリの分からないもの"), or(work, "チケットの無いもの"))
    }
}

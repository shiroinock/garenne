import CoreGraphics

/// 一覧に出す、メニューの操作の1つ
public struct SheetCommand: Sendable {
    let title: String, keys: String, group: String
    let spots: Set<AppSpot>
    let isReady: Bool
    /// 同じ名前のものを1行にまとめる(ワークスペース 1〜9)
    let series: String?

    public init(title: String, keys: String, group: String, spots: Set<AppSpot>, isReady: Bool, series: String? = nil) {
        (self.title, self.keys, self.group, self.spots, self.isReady, self.series) = (title, keys, group, spots, isReady, series)
    }
}

public struct SheetRow: Hashable, Sendable {
    public let title: String
    public let keys: String
    /// いまは使えない
    public let isDim: Bool
}

public struct SheetSection: Equatable, Sendable {
    public enum Kind: Sendable {
        /// いまいる所だけのキー
        case here
        /// どこでも使う、メニューの操作
        case common
        /// ほかの所だけのキー
        case elsewhere
    }

    public let kind: Kind
    public let title: String
    public let rows: [SheetRow]
}

public struct SheetPlan: Sendable {
    /// 左の列から、上から順に
    public let columns: [[SheetSection]]
    /// false なら、入りきらないのでスクロールにする
    public let fits: Bool
}

/// ショートカットの一覧(⌘/)の中身と、並べ方
public enum CheatSheet {
    // MARK: 中身

    /// その所だけのキーと、キーだけでない技
    public static func lines(_ spot: AppSpot) -> [KeyLine] {
        var seen = Set<KeyLine>()
        return all(spot).filter { seen.insert($0).inserted }
    }

    private static func all(_ spot: AppSpot) -> [KeyLine] {
        switch spot {
        case .terminal: TerminalKey.allCases.map(\.line) + [
                KeyLine("Codex などの画面の文を、引いて選ぶ", "⇧ドラッグ"),
                KeyLine("リンクやファイルを開く", "⌘クリック"),
            ]
        case .viewer: ViewerKey.allCases.map(\.line) + [KeyLine("画像を拡大・縮小する", "ピンチ")]
        case .ask: AskKey.allCases.map(\.line)
        case .answer: [AnswerKey.up, .left, .press, .choose, .detail, .nextStop].map(\.line)
            + [KeyLine("答えて次へ", CommandKey.send.label), KeyLine("答えたのを取り消す", CommandKey.undo.label)]
            // 上に並べていないものがあれば、終わりに出す
            + AnswerKey.allCases.map(\.line).filter { $0 != AnswerKey.close.line } + [AnswerKey.close.line]
        case .slides: SlideKey.allCases.map(\.line) + [KeyLine("質問に答える", CommandKey.send.label)]
        case .kanban: [KanbanKey.up, .down, .close].map(\.line)
        case .overview: [OverviewKey.left, .open, .go].map(\.line) + OverviewKey.allCases.map(\.line)
        }
    }

    /// いまいる所 → どこでも使う操作 → ほかの所
    public static func sections(at here: AppSpot, commands: [SheetCommand]) -> [SheetSection] {
        func section(_ kind: SheetSection.Kind, _ title: String, _ spot: AppSpot) -> SheetSection {
            SheetSection(kind: kind, title: title, rows: lines(spot).map { SheetRow(title: $0.title, keys: $0.keys, isDim: false) })
        }
        var groups: [String] = []
        for c in commands where !groups.contains(c.group) { groups.append(c.group) }
        return [section(.here, "いまいる所:\(here.rawValue)", here)]
            + groups.map { g in SheetSection(kind: .common, title: g, rows: rows(commands.filter { $0.group == g }, here)) }
            + AppSpot.allCases.filter { $0 != here && !lines($0).isEmpty }.map { section(.elsewhere, $0.rawValue, $0) }
    }

    private static func rows(_ commands: [SheetCommand], _ here: AppSpot) -> [SheetRow] {
        var done = Set<String>()
        return commands.compactMap { c in
            var same = [c]
            if let s = c.series {
                guard done.insert(s).inserted else { return nil }
                same = commands.filter { $0.series == s }
            }
            let last = same[same.count - 1]
            return SheetRow(title: same.count > 1 ? "\(c.title)〜\(number(last.title))" : c.title,
                            keys: same.count > 1 ? "\(c.keys) 〜 \(last.keys)" : c.keys,
                            isDim: !same.contains { $0.isReady && $0.spots.contains(here) })
        }
    }

    /// 終わりに付いた番号
    private static func number(_ title: String) -> String { String(title.reversed().prefix(while: \.isNumber).reversed()) }

    // MARK: 並べ方

    public static let rowHeight: CGFloat = 24, headerHeight: CGFloat = 26, sectionGap: CGFloat = 14, columnGap: CGFloat = 28
    /// 1列の幅
    public static let narrowest: CGFloat = 290, widest: CGFloat = 370

    /// 見出しと行と、下に空ける所
    public static func height(_ s: SheetSection) -> CGFloat { headerHeight + rowHeight * CGFloat(s.rows.count) + sectionGap }

    /// 順番のまま `count` 列までに分け、いちばん高い列をなるべく低くする
    public static func columns(_ heights: [CGFloat], count: Int) -> [[Int]] {
        // いちばん高い列の高さは、続いた並びのどれかの合計になる
        let caps = heights.indices.flatMap { i in
            heights[i...].reduce(into: [CGFloat]()) { $0.append(($0.last ?? 0) + $1) }
        }.sorted()
        for cap in caps {
            var out: [[Int]] = [], used: CGFloat = 0
            for (i, h) in heights.enumerated() {
                if out.isEmpty || used + h > cap {
                    out.append([i])
                    used = h
                } else {
                    out[out.count - 1].append(i)
                    used += h
                }
            }
            if out.count <= count, heights.allSatisfy({ $0 <= cap }) { return out }
        }
        return []
    }

    /// `size` に入る並べ方。3列までで入らなければ、4列にする。それでも全部が入らなければ、ほかの所のものを外す
    public static func plan(_ sections: [SheetSection], in size: CGSize) -> SheetPlan {
        let most = max(1, min(4, Int((size.width + columnGap) / (narrowest + columnGap))))
        let kept = sections.filter { $0.kind != .elsewhere }
        func split(_ s: [SheetSection], _ count: Int) -> [[SheetSection]] { columns(s.map(height), count: count).map { $0.map { s[$0] } } }
        for s in [sections, kept] {
            for count in Set([min(3, most), most]).sorted() {
                let c = split(s, count)
                if c.allSatisfy({ $0.map(height).reduce(0, +) <= size.height }) { return SheetPlan(columns: c, fits: true) }
            }
        }
        return SheetPlan(columns: split(kept, min(3, most)), fits: false)
    }
}

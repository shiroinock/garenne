import Foundation

// コマンドパレットの、並べ方と絞り込み。ウィンドウにもアプリの状態にも触らない。

/// パレットの1行分
public struct PaletteItem: Identifiable, Equatable, Sendable {
    public let id: String
    public let title: String
    /// 名前のほかに、絞り込みに当てる言葉(読み・英語の名前・いまの様子)
    public let words: String
    /// 分け方の名前(「ペイン」など)
    public let group: String
    /// いま使えるか
    public let ready: Bool

    public init(id: String, title: String, words: String, group: String, ready: Bool) {
        (self.id, self.title, self.words, self.group, self.ready) = (id, title, words, group, ready)
    }

    func hits(_ query: String) -> Bool { PaletteSearch.hits([title, words, group].joined(separator: " "), query) }
}

public enum PaletteList {
    public struct Section: Identifiable, Equatable, Sendable {
        public let title: String
        public let items: [PaletteItem]
        /// いろいろな分け方のものが並ぶので、行に分け方の名前を添える
        public let mixed: Bool
        public var id: String { title }
    }

    /// 最近使ったものが `atMost` 個まで上で、残りは `groups` の順。絞り込んでも、並びと見出しは変えずに、合わない行と、空になった
    /// 見出しだけを消す
    public static func sections(_ all: [PaletteItem], groups: [String], recent: [String], atMost: Int, _ query: String) -> [Section] {
        let used = Array(recent.compactMap { id in all.first { $0.id == id } }.prefix(atMost)), ids = Set(used.map(\.id))
        let every = [(title: "最近使ったもの", items: used, mixed: true)]
            + groups.map { g in (title: g, items: all.filter { $0.group == g && !ids.contains($0.id) }, mixed: false) }
        return every.map { Section(title: $0.title, items: $0.items.filter { $0.hits(query) }, mixed: $0.mixed) }.filter { !$0.items.isEmpty }
    }

    /// 絞り込んだときに選んでおく行:使えるもののうち、題の頭に当たるもの。無ければ、メニューの順で初めに当たるもの
    /// (並べ替えないので、上にあるとは限らない)。絞り込んでいなければ nil
    public static func best(_ all: [PaletteItem], _ query: String) -> String? {
        let q = PaletteSearch.fold(query).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !q.isEmpty else { return nil }
        let ready = all.filter { $0.ready && $0.hits(query) }
        return (ready.first { PaletteSearch.fold($0.title).hasPrefix(q) } ?? ready.first)?.id
    }
}

/// 絞り込み:大文字と小文字・全角と半角・カタカナとひらがなを区別せず、ローマ字は読みにも当てる
public enum PaletteSearch {
    public static func fold(_ s: String) -> String {
        let half = s.folding(options: [.caseInsensitive, .widthInsensitive], locale: nil)
        return half.applyingTransform(.hiraganaToKatakana, reverse: true) ?? half
    }

    /// ローマ字の書き方の違い(shi と si、tsu と tu、長音の - と母音の重ね、n と nn と n' など)を、1つに揃える
    public static func romaji(_ s: String) -> String {
        [("-", ""), ("'", ""), ("tch", "tty"), ("cch", "tty"), ("ch", "ty"), ("sh", "sy"), ("ts", "t"), ("j", "zy"), ("yi", "i"), ("fu", "hu"),
         ("nn", "n"), ("aa", "a"), ("ii", "i"), ("uu", "u"), ("ee", "e"), ("oo", "o"), ("ou", "o")]
            .reduce(s) { $0.replacingOccurrences(of: $1.0, with: $1.1) }
    }

    /// `text` に、空白で区切った語が全部あるか。`text` は題・別名・様子をつないだもの
    public static func hits(_ text: String, _ query: String) -> Bool {
        let hay = fold(text)
        let latin = romaji(hay.applyingTransform(.latinToHiragana, reverse: true) ?? "")
        return fold(query).split(whereSeparator: \.isWhitespace).map(String.init).allSatisfy {
            let r = romaji($0)
            return hay.contains($0) || (!r.isEmpty && latin.contains(r))
        }
    }
}

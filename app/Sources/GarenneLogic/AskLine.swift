/// 質問の一覧と見出しに出す、短い行
public enum AskLine {
    /// どこの、何の話か(例:「garenne · 質問の画像を読める大きさで出す」)。どちらも分からなければ `from`(だれからか)
    public static func about(repo: String?, about: String?, from: String?) -> String {
        let known = [repo, about].compactMap { $0 }.filter { !$0.isEmpty }
        return known.isEmpty ? from ?? "" : known.joined(separator: " · ")
    }

    /// 答えたものの2行めに出す、選んだものの名前。名前のあとに「:」で長い説明まで書かれていれば、説明は出さない。
    /// 「16:9 で撮る」「表示:一覧」のように、名前の中の「:」では切らない
    public static func answer(_ choice: String?) -> String {
        guard let choice else { return "文で答えた" }
        let s = Array(choice)
        for i in s.indices where s[i] == ":" || s[i] == "\u{ff1a}" {
            let between = i > 0 && i + 1 < s.count && s[i - 1].isNumber && s[i + 1].isNumber
            let name = String(s[..<i])
            if !between, s.count - i - 1 >= long, !name.allSatisfy(\.isWhitespace) { return name }
        }
        return choice
    }

    /// これより短いものは、説明でなく、名前の続きとみなす
    private static let long = 10
}

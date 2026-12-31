/// 質問の一覧と見出しに出す、短い行
public enum AskLine {
    /// どこの、何の話か(例:「garenne · 質問の画像を読める大きさで出す」)。どちらも分からなければ `from`(だれからか)
    public static func about(repo: String?, about: String?, from: String?) -> String {
        let known = [repo, about].compactMap { $0 }.filter { !$0.isEmpty }
        return known.isEmpty ? from ?? "" : known.joined(separator: " · ")
    }

    /// 答えたものの2行めに出す、選んだものの名前。名前のあとに「:」で説明まで書かれていれば、説明は出さない。
    /// 「16:9 で撮る」のように、数字の間の「:」では切らない
    public static func answer(_ choice: String?) -> String {
        guard let choice else { return "文で答えた" }
        var end = choice.endIndex
        for i in choice.indices where choice[i] == ":" || choice[i] == "\u{ff1a}" {
            if i > choice.startIndex, choice[choice.index(before: i)].isNumber { continue }
            end = i
            break
        }
        let name = choice[..<end]
        return name.allSatisfy(\.isWhitespace) ? choice : String(name)
    }
}

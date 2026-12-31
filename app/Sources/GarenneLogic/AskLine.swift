/// 質問の一覧と見出しに出す、短い行
public enum AskLine {
    /// どこの、何の話か(例:「garenne · 質問の画像を読める大きさで出す」)。どちらも分からなければ `from`(だれからか)
    public static func about(repo: String?, about: String?, from: String?) -> String {
        let known = [repo, about].compactMap { $0 }.filter { !$0.isEmpty }
        return known.isEmpty ? from ?? "" : known.joined(separator: " · ")
    }

    /// 答えたものの2行め(例:「いいよ · 8:45」)。選んだものは名前だけにし、「:」の後ろの説明は出さない
    public static func answered(_ choice: String?, at: String) -> String {
        let name = choice?.split(whereSeparator: { $0 == ":" || $0 == "\u{ff1a}" }).first.map { $0.trimmed }
        return "\(name.flatMap { $0.isEmpty ? nil : $0 } ?? "文で答えた") · \(at)"
    }
}

private extension Substring {
    var trimmed: String {
        String(drop { $0.isWhitespace }.reversed().drop { $0.isWhitespace }.reversed())
    }
}

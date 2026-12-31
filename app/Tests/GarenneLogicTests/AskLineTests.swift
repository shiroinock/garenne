import GarenneLogic
import Testing

/// 質問の一覧と見出しの行
struct AskLineTests {
    @Test func the_header_names_the_repo_and_the_ticket() {
        #expect(AskLine.about(repo: "garenne", about: "質問の画像を読める大きさで出す", from: "Claude から") == "garenne · 質問の画像を読める大きさで出す")
        #expect(AskLine.about(repo: nil, about: "一覧の画面", from: "Claude から") == "一覧の画面")
        #expect(AskLine.about(repo: "garenne", about: "", from: nil) == "garenne")
        #expect(AskLine.about(repo: nil, about: nil, from: "Claude から") == "Claude から")
        #expect(AskLine.about(repo: nil, about: nil, from: nil).isEmpty)
    }

    /// 答えは、選んだものの名前だけ
    @Test func an_answer_is_shown_by_its_name_only() {
        #expect(AskLine.answered("いいよ:警告音が鳴るなどの不具合を、マージの前に見つける", at: "8:45") == "いいよ · 8:45")
        #expect(AskLine.answered("1列: 下まで送って探す", at: "8:45") == "1列 · 8:45")
        #expect(AskLine.answered("だめ\u{ff1a}いまのまま", at: "8:45") == "だめ · 8:45")
        #expect(AskLine.answered("左に分類", at: "12/30 8:45") == "左に分類 · 12/30 8:45")
        #expect(AskLine.answered(nil, at: "8:45") == "文で答えた · 8:45")
        #expect(AskLine.answered(":", at: "8:45") == "文で答えた · 8:45")
    }
}

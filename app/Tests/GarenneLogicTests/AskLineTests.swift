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
        #expect(AskLine.answer("いいよ:警告音が鳴るなどの不具合を、マージの前に見つける") == "いいよ")
        #expect(AskLine.answer("だめ\u{ff1a}いまのまま。気付くのは、人が聞いたとき") == "だめ")
        #expect(AskLine.answer("案1:左の一覧を広げて、右を詰める") == "案1")
        #expect(AskLine.answer("左に分類") == "左に分類")
        #expect(AskLine.answer(nil) == "文で答えた")
        #expect(AskLine.answer(":") == ":")
    }

    /// 名前の中の「:」では切らない
    @Test func a_colon_inside_the_name_is_kept() {
        #expect(AskLine.answer("16:9 で、画面いっぱいに撮る") == "16:9 で、画面いっぱいに撮る")
        #expect(AskLine.answer("9:30 に始める:朝の会のあとで、全員がそろう") == "9:30 に始める")
        #expect(AskLine.answer("表示:一覧") == "表示:一覧")
    }
}

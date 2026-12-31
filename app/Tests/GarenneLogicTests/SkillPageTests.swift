import GarenneLogic
import Testing

/// インストールの画面の、見出し・ボタン・ツールバーに出すか
struct SkillPageTests {
    private func page(_ s: SkillPage.State, trouble: String? = nil) -> SkillPage {
        SkillPage(s, count: 5, since: "12月31日", trouble: trouble)
    }

    @Test func the_toolbar_shows_only_when_there_is_something_to_do() {
        #expect(SkillPage.State.allCases.filter { page($0).badge == nil } == [.latest])
    }

    @Test func only_the_latest_one_can_be_removed() {
        #expect(SkillPage.State.allCases.filter { page($0).act == .remove } == [.latest])
    }

    @Test func the_day_it_was_installed_is_shown() {
        #expect(page(.outdated).detail.contains("12月31日") && page(.latest).detail.contains("12月31日"))
        #expect(SkillPage(.latest, count: 5, since: nil, trouble: nil).detail.hasPrefix("外すと"))
    }

    @Test func a_broken_one_says_why() {
        // 何をすれば直るかを先に、わけを後に
        let d = page(.broken, trouble: "場所が無い").detail
        #expect(d.contains("インストールし直すと直る") && d.hasSuffix("\n場所が無い"))
        #expect(!page(.broken).detail.hasSuffix("\n"))
    }
}

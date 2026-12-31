import GarenneLogic
import Testing

/// インストールの画面の、見出し・ボタン・ツールバーに出すか
struct SkillPageTests {
    private func page(_ s: SkillPage.State, trouble: String? = nil) -> SkillPage {
        SkillPage(s, count: 5, version: "aaa", bundled: "bbb", trouble: trouble)
    }

    @Test func the_toolbar_shows_only_when_there_is_something_to_do() {
        #expect(SkillPage.State.allCases.filter { page($0).badge == nil } == [.latest])
    }

    @Test func only_the_latest_one_can_be_removed() {
        #expect(SkillPage.State.allCases.filter { page($0).act == .remove } == [.latest])
    }

    @Test func an_update_names_both_versions() {
        let d = page(.outdated).detail
        #expect(d.contains("aaa") && d.contains("bbb"))
    }

    @Test func a_broken_one_says_why() {
        #expect(page(.broken, trouble: "場所が無い").detail == "場所が無い")
        #expect(!page(.broken).detail.isEmpty)
    }
}

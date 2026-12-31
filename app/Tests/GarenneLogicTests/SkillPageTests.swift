import GarenneLogic
import Testing

/// インストールの画面の、見出し・ボタン・ツールバーに出すか
struct SkillPageTests {
    private func page(_ s: SkillPage.State, trouble: String? = nil) -> SkillPage {
        SkillPage(s, count: 5, since: "12月31日", trouble: trouble)
    }

    @Test func toolbarButtonShowsOnlyWhenThereIsSomethingToDo() {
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

    @Test func screenListsWhatIsInstalledAndWhere() {
        let skill = SkillList.Row(title: "許可を聞く", about: "マージの前に使う", roles: "メインエージェント")
        let command = SkillList.Row(title: "garenne のコマンド", about: "hook を動かす", path: "/bin/garenne")
        func list(_ version: String?, _ path: String?) -> SkillList {
            SkillList(version: version, bundled: "bbb", path: path, skills: [skill], always: [command])
        }
        // 入っていれば、場所とバージョンが先に出る
        let latest = list("bbb", "/presets/bbb")
        #expect(latest.skills.map(\.title) == ["入っている場所", "許可を聞く"])
        #expect(latest.skills[0].path == "/presets/bbb" && latest.skills[0].about == "バージョン bbb")
        #expect(latest.skills[1] == skill && latest.always == [command])
        // 更新があれば、どちらのバージョンも分かる
        let old = list("aaa", "/presets/aaa").skills[0].about
        #expect(old.contains("aaa") && old.contains("bbb"))
        // 入っていなければ、インストールすると入るものだけ
        #expect(list(nil, nil).skills == [skill])
    }
}

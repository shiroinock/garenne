import GarenneLogic
import Testing

private func item(_ id: String, _ title: String, _ words: String, _ group: String, ready: Bool = true) -> PaletteItem {
    PaletteItem(id: id, title: title, words: words, group: group, ready: ready)
}

private let all = [
    item("switch", "セッションを切り替える…", "きりかえる switch", "セッション"),
    item("split-right", "右に分割", "みぎにぶんかつ ぺいん split pane", "ペイン"),
    item("close-pane", "ペインを閉じる", "ぺいんをとじる close pane", "ペイン"),
    item("zoom-pane", "ペインを広げる", "ぺいんをひろげる zoom", "ペイン", ready: false),
    item("new-space", "新しいワークスペース", "あたらしい new workspace", "ワークスペース"),
]
private let groups = ["セッション", "ペイン", "ワークスペース"]

private func shown(_ query: String, recent: [String] = []) -> [String: [String]] {
    Dictionary(uniqueKeysWithValues: sections(query, recent).map { ($0.title, $0.items.map(\.id)) })
}

private func sections(_ query: String, _ recent: [String]) -> [PaletteList.Section] {
    PaletteList.sections(all, groups: groups, recent: recent, atMost: 2, query)
}

struct PaletteListTests {
    @Test func recent_ones_come_first_and_are_not_repeated() {
        let got = sections("", ["new-space", "gone", "split-right", "switch"])
        #expect(got.map(\.title) == ["最近使ったもの", "セッション", "ペイン"])
        // 無くなったものは数えず、2つまで。分け方の混ざる見出しだけ、行に分け方を添える
        #expect(got[0].items.map(\.id) == ["new-space", "split-right"])
        #expect(got.map(\.mixed) == [true, false, false])
        #expect(sections("", []).map(\.title) == groups)
    }

    @Test func filtering_keeps_the_order_and_the_headings() {
        #expect(shown("ぺいん", recent: ["new-space", "split-right"]) == ["最近使ったもの": ["split-right"], "ペイン": ["close-pane", "zoom-pane"]])
        #expect(sections("ぺいん", ["new-space", "split-right"]).map(\.title) == ["最近使ったもの", "ペイン"])
        #expect(sections("無い言葉", []).isEmpty)
    }

    @Test func the_best_row_is_chosen_wherever_it_is() {
        // 上にあるのは split-right だが、題の頭に当たるのは close-pane
        #expect(PaletteList.best(all, "ぺいん") == "close-pane")
        // 題の頭に当たるものが無ければ、初めに当たるもの。使えないものは選ばない
        #expect(PaletteList.best(all, "split") == "split-right")
        #expect(PaletteList.best(all, "zoom") == nil)
        #expect(PaletteList.best(all, " ") == nil)
    }

    @Test func readings_and_spelling_variants_match() {
        for q in ["ペイン", "ぺいん", "PANE", "pein", "とじる", "tojiru close"] {
            #expect(shown(q)["ペイン"]?.contains("close-pane") == true, "\(q)")
        }
        #expect(PaletteSearch.romaji("shinbun") == PaletteSearch.romaji("sinbun"))
    }
}

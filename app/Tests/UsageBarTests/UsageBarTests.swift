import Testing
import UsageBar

private func slots(_ all: [(String, Int)]) -> [Slot] { all.map { Slot(name: $0.0, used: $0.1) } }

struct UsageBarTests {
    @Test func the_bar_lists_every_live_window() {
        #expect(UsageBar.names(slots([("5時間", 12), ("週", 63), ("週(Fable)", 3)])) == ["5時間", "週", "Fable"])
        // 何も省かなければ、全部残る
        #expect(UsageBar.kept([slots([("5時間", 12), ("週", 63)]), slots([("週", 18)]), []], drop: 0) == [[0, 1], [0], []])
    }

    @Test func a_narrow_bar_drops_the_least_used_first() {
        let one = [slots([("5時間", 12), ("週", 63), ("週(Fable)", 3)])]
        #expect(UsageBar.kept(one, drop: 1) == [[0, 1]])
        #expect(UsageBar.kept(one, drop: 2) == [[1]])
        // エージェントをまたいで、低いものから省く
        let two = [slots([("5時間", 90), ("週", 80)]), slots([("5時間", 10), ("週", 5)])]
        #expect(UsageBar.kept(two, drop: 1) == [[0, 1], [0]])
        #expect(UsageBar.kept(two, drop: 2) == [[0], [0]])
        // どのエージェントにも、1つは残す
        #expect(UsageBar.spare(two) == 2)
        #expect(UsageBar.kept(two, drop: 9) == [[0], [0]])
        #expect(UsageBar.spare([[], slots([("週", 1)])]) == 0)
        // 同じなら、後ろから
        #expect(UsageBar.kept([slots([("5時間", 5), ("週", 5)])], drop: 1) == [[0]])
    }

    @Test func a_dropped_window_keeps_its_warning() {
        #expect(UsageBar.cells(kept: [0], over: [false, true, false], warnings: true) == [.full(0), .warning(1)])
        // 残したものの警告は、その横に出す
        #expect(UsageBar.cells(kept: [1], over: [false, true], warnings: true) == [.full(1)])
        // いちばん狭いときは、警告も省く
        #expect(UsageBar.cells(kept: [0], over: [false, true], warnings: false) == [.full(0)])
    }

    @Test func same_short_names_are_kept_apart() {
        #expect(UsageBar.names(slots([("5時間(Fable)", 1), ("週(Fable)", 3)])) == ["5時間(Fable)", "週(Fable)"])
        #expect(UsageBar.names(slots([("週(Spark)", 1)])) == ["Spark"])
        #expect(UsageBar.names(slots([("週()", 1)])) == ["週()"])
    }
}

import Foundation
import Testing
import UsageBar

private func slots(_ all: [(String, Int)]) -> [Slot] { all.map { Slot(name: $0.0, used: $0.1) } }

struct UsageBarTests {
    // 2027/1/1(金) 9:00 日本時間
    private let nowMs: UInt64 = 1_798_761_600_000
    private var now: Date { Date(timeIntervalSince1970: Double(nowMs) / 1000) }
    private let zone = TimeZone(secondsFromGMT: 9 * 3600)!
    private var calendar: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        return calendar
    }

    @Test func the_bar_has_no_reset_time_or_age_text() {
        let expired = Slot(name: "5時間", used: 92, resetsMs: nowMs)
        let bar = UsageBar.bar(agent: "Claude", slots: [
            expired, Slot(name: "週", used: 63, resetsMs: nowMs + 300_000), Slot(name: "週(Fable)", used: 3)
        ], now: now)
        #expect(bar.agent == "Claude")
        #expect(bar.slots.map { $0.name } == ["週", "Fable"])
        #expect(bar.slots.map { $0.percent } == ["63%", "3%"])
        #expect(bar.unknown == nil)
        let empty = UsageBar.bar(agent: "Claude", slots: [expired], now: now)
        #expect(empty.slots.isEmpty)
        #expect(empty.unknown == "不明")
        for row in [bar, empty] {
            let words = [row.agent, row.unknown ?? ""] + row.slots.flatMap { [$0.name, $0.percent] }
            for word in words {
                for forbidden in ["リセット", "分前", "気味", ":"] {
                    #expect(!word.contains(forbidden))
                }
            }
        }
    }

    @Test func the_popover_still_shows_reset_and_fetch_time() {
        let detail = UsageBar.detail(agent: "Claude", atMs: nowMs - 40 * 60_000, why: "時間切れ",
                                     now: now, calendar: calendar, timeZone: zone)
        #expect(detail.heading == "Claude の使用量")
        #expect(detail.reason == "いまは取れない:時間切れ")
        #expect(detail.fetched == "8:20 に取った数字")
        let live = detail.slot(Slot(name: "週(Fable)", used: 63, resetsMs: nowMs + 300_000))
        #expect(live.name == "週(Fable)")
        #expect(live.used == "63% 使った")
        #expect(live.reset == "9:05 にリセット")
        let expired = detail.slot(Slot(name: "5時間", used: 92, resetsMs: nowMs))
        #expect(expired.used == "不明")
        #expect(expired.reset == "9:00 にリセットされたはず。次に取れるまで分からない")
        #expect(detail.slot(Slot(name: "週", used: 1)).reset == nil)
    }

    @Test func the_popover_includes_dates_on_other_days() {
        let detail = UsageBar.detail(agent: "Codex", atMs: nowMs - 10 * 3_600_000, why: nil,
                                     now: now, calendar: calendar, timeZone: zone)
        #expect(detail.reason == nil)
        #expect(detail.fetched == "12/31(木) 23:00 に取った数字")
        let next = detail.slot(Slot(name: "週", used: 18, resetsMs: nowMs + 15 * 3_600_000))
        #expect(next.reset == "1/2(土) 0:00 にリセット")
    }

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

import Foundation
import Testing
import UsageBar

private let utc = TimeZone(identifier: "UTC")!
/// 2026-12-30 12:00 UTC(水)
private let now = Date(timeIntervalSince1970: 1_798_632_000)
private func after(_ hours: Double) -> Date { now.addingTimeInterval(hours * 3600) }

struct BankedTests {
    @Test func a_banked_reset_is_told_with_its_expiry() {
        #expect(Stock(count: 2, expires: [after(192), after(480)]).text(now, utc) == "リセット 2 回分(早いものは 1/7 まで)")
        #expect(Stock(count: 1, expires: [after(192)]).text(now, utc) == "リセット 1 回分(1/7 まで)")
        // 期限が近ければ、時刻まで
        #expect(Stock(count: 1, expires: [after(24)]).text(now, utc) == "リセット 1 回分(12/31(木) 12:00 まで)")
        // 期限が分からなくても、数は出す。無ければ、何も出さない
        #expect(Stock(count: 3, expires: []).text(now, utc) == "リセット 3 回分")
        #expect(Stock(count: 0, expires: []).text(now, utc) == nil)
        // 一部の期限しか分からなければ、全部がその日までのようには書かない。過ぎた期限は出さない
        #expect(Stock(count: 2, expires: [after(192)]).text(now, utc) == "リセット 2 回分(期限が分かる 1 回分は 1/7 まで)")
        #expect(Stock(count: 1, expires: [after(-1)]).text(now, utc) == "リセット 1 回分")
    }

    @Test func only_what_expires_within_two_days_is_urgent() {
        #expect(Stock(count: 1, expires: [after(48)]).expiring(now))
        #expect(!Stock(count: 1, expires: [after(49)]).expiring(now))
        #expect(!Stock(count: 1, expires: [after(-1)]).expiring(now))
    }

    @Test func the_forecast_is_told_as_one_time_or_a_span() {
        #expect(Times.span([after(1), nil], utc) == "12/30(水) 13時ごろ")
        #expect(Times.span([after(3), after(1)], utc) == "12/30(水) 13時ごろ〜15時ごろ")
        #expect(Times.span([after(1), after(24)], utc) == "12/30(水) 13時ごろ〜12/31(木) 12時ごろ")
        #expect(Times.withStock([after(1), after(1)], utc) == "リセットを使うと、12/30(水) 13時ごろまで使える")
        #expect(Times.withStock([nil, nil], utc) == "リセットを使えば、使い切らない")
    }
}

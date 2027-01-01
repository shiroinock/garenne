import Foundation
import Testing
import UsageBar

private let utc = TimeZone(identifier: "UTC")!
/// 2026-12-30 12:00 UTC(水)
private let now = Date(timeIntervalSince1970: 1_798_632_000)
private func after(_ hours: Double) -> Date { now.addingTimeInterval(hours * 3600) }

private func stock(_ count: Int, _ expires: [Date]) -> Stock? { Stock(count: count, expires: expires, now: now) }

struct BankedTests {
    @Test func a_banked_reset_is_told_with_its_expiry() {
        #expect(stock(2, [after(192), after(480)])?.text(now, utc) == "リセット 2 回分(早いものは 1/7 まで)")
        #expect(stock(1, [after(192)])?.text(now, utc) == "リセット 1 回分(1/7 まで)")
        // 期限が近ければ、時刻まで
        #expect(stock(1, [after(24)])?.text(now, utc) == "リセット 1 回分(12/31(木) 12:00 まで)")
        // 期限が分からなくても、数は出す。無ければ、何も出さない
        #expect(stock(3, [])?.text(now, utc) == "リセット 3 回分")
        #expect(stock(0, [])?.text(now, utc) == nil)
        // 一部の期限しか分からなければ、全部がその日までのようには書かない。過ぎた期限は出さない
        #expect(stock(2, [after(192)])?.text(now, utc) == "リセット 2 回分(期限が分かる 1 回分は 1/7 まで)")
    }

    @Test func an_expired_reset_is_not_counted() {
        #expect(stock(1, [after(-1)]) == nil)
        #expect(stock(3, [after(-1), after(192)])?.text(now, utc) == "リセット 2 回分(期限が分かる 1 回分は 1/7 まで)")
        #expect(stock(2, [after(-1), after(192)])?.text(now, utc) == "リセット 1 回分(1/7 まで)")
    }

    @Test func only_what_expires_within_two_days_is_urgent() {
        #expect(stock(1, [after(48)])?.expiring(now) == true)
        #expect(stock(1, [after(49)])?.expiring(now) == false)
    }

    @Test func the_forecast_is_told_as_one_time_or_a_span() {
        #expect(Times.span([after(1), nil], utc) == "12/30(水) 13時ごろ")
        #expect(Times.span([after(3), after(1)], utc) == "12/30(水) 13時ごろ〜15時ごろ")
        #expect(Times.span([after(1), after(24)], utc) == "12/30(水) 13時ごろ〜12/31(木) 12時ごろ")
        let over = { (until: Date?) in Speed(known: true, out: true, until: until) }
        #expect(Times.withStock([over(after(1)), over(after(1))], utc) == "リセットを使うと、12/30(水) 13時ごろまで使える")
        #expect(Times.withStock([over(nil), over(nil)], utc) == "リセットを使えば、使い切らない")
        // 使い切らない速さは、見込みに入れない
        let fine = Speed(known: true, out: false, until: nil)
        #expect(Times.withStock([over(after(1)), fine], utc) == "リセットを使うと、12/30(水) 13時ごろまで使える")
        #expect(Times.withStock([fine, fine], utc) == nil)
        // もう使い切っていても、速さが分からなければ、使い切らないとは言わない
        let unknown = Speed(known: false, out: true, until: nil)
        #expect(Times.withStock([unknown, unknown], utc) == nil)
        #expect(Times.withStock([unknown, over(after(1))], utc) == "リセットを使うと、12/30(水) 13時ごろまで使える")
    }
}

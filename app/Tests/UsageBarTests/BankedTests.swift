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

    @Test func a_banked_reset_is_spoken_even_when_the_limits_are_unknown() {
        #expect(UsageBar.spoken(limits: ["週 63%"], stock: nil, old: nil) == "週 63%")
        #expect(UsageBar.spoken(limits: ["5時間 12%", "週 63%"], stock: "リセット 2 回分", old: "40分前") == "5時間 12%、週 63%、リセット 2 回分、40分前の数字")
        #expect(UsageBar.spoken(limits: [], stock: "リセット 2 回分", old: "40分前") == "不明、リセット 2 回分")
        #expect(UsageBar.spoken(limits: [], stock: nil, old: "40分前") == "不明")
    }
}

import Foundation

// ためてあるリセット(使うと、利用枠の使用率が 0% に戻る)の、画面に出す文。ウィンドウにもアプリの状態にも触らない。

public struct Stock: Equatable, Sendable {
    /// 使える数
    public let count: Int
    /// 分かっている期限(早いものから)
    public let expires: [Date]

    public init(count: Int, expires: [Date]) {
        self.count = count
        self.expires = expires
    }

    /// 期限の近い(48時間より短い)ものがあるか。サーバーの `usage.rs` の `EXPIRES_SOON` と同じ
    public func expiring(_ now: Date) -> Bool {
        expires.contains { $0 > now && $0.timeIntervalSince(now) <= 48 * 3600 }
    }

    /// 「リセット 2 回分(早いものは 1/7 まで)」。無ければ nil。期限は、全部の分が分かるとは限らない
    public func text(_ now: Date, _ zone: TimeZone = .current) -> String? {
        guard count > 0 else { return nil }
        let left = expires.filter { $0 > now }
        guard let first = left.first else { return "リセット \(count) 回分" }
        // 期限の近いものは、時刻まで書く
        let at = Times.text(first, expiring(now) ? "M/d(E) H:mm" : "M/d", zone)
        let which = count == 1 ? "" : left.count > 1 ? "早いものは " : "期限が分かる 1 回分は "
        return "リセット \(count) 回分(\(which)\(at) まで)"
    }
}

public enum Times {
    static func text(_ d: Date, _ format: String, _ zone: TimeZone) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "ja_JP")
        f.timeZone = zone
        f.dateFormat = format
        return f.string(from: d)
    }

    /// 見込みの時刻。違うものがあれば「2/5(金) 13時ごろ〜2/6(土) 2時ごろ」。1つも無ければ nil
    public static func span(_ times: [Date?], _ zone: TimeZone = .current) -> String? {
        let at = times.compactMap { $0 }.sorted()
        guard let first = at.first, let last = at.last else { return nil }
        let long = "M/d(E) H時ごろ", from = text(first, long, zone)
        if from == text(last, long, zone) { return from }
        var days = Calendar(identifier: .gregorian)
        days.timeZone = zone
        return "\(from)〜\(text(last, days.isDate(first, inSameDayAs: last) ? "H時ごろ" : long, zone))"
    }

    /// 使い切りそうなときに、リセットを使った場合の見込み。`until` は、使い切る速さごとの、いつまで持つか(使い切らなくなるなら nil)
    public static func withStock(_ until: [Date?], _ zone: TimeZone = .current) -> String {
        span(until, zone).map { "リセットを使うと、\($0)まで使える" } ?? "リセットを使えば、使い切らない"
    }
}

import Foundation

// ウィンドウの下のバーに、どの利用枠を、どの名前で並べるか。ウィンドウにもアプリの状態にも触らない。

/// 1つの利用枠
public struct Slot: Equatable, Sendable {
    /// 「5時間」「週」「週(Fable)」
    public let name: String
    /// 使った割合(%)
    public let used: Int
    /// リセットの時刻(ミリ秒)。分からないときは nil
    public let resetsMs: UInt64?

    public init(name: String, used: Int, resetsMs: UInt64? = nil) {
        self.name = name
        self.used = used
        self.resetsMs = resetsMs
    }

    /// もう戻ったはずの枠の数字は、当てにならない
    public func isOver(_ now: Date) -> Bool {
        resetsMs.map { Double($0) / 1000 <= now.timeIntervalSince1970 } ?? false
    }
}

/// 1つのエージェントの並びの、1つ分
public enum Cell: Hashable, Sendable {
    /// 名前・ゲージ・使用率
    case full(Int)
    /// 省いたが、使い切りそうなもの。名前と三角のアイコンだけ
    case warning(Int)
}

public enum UsageBar {
    /// 残す番号 `kept` と、使い切りそうかの並び `over` から、出すものを元の順に返す。省いたものも、使い切りそうなら警告だけ残す
    public static func cells(kept: [Int], over: [Bool], warnings: Bool) -> [Cell] {
        over.indices.compactMap { kept.contains($0) ? .full($0) : warnings && over[$0] ? .warning($0) : nil }
    }

    /// 1つのエージェントの利用枠 `slots` の、バーに出す名前。モデル別のもの(「週(Fable)」)は、モデルの名前だけにする。
    /// 同じ名前が2つになるなら、短くしない
    public static func names(_ slots: [Slot]) -> [String] {
        let cut = slots.map { short($0.name) }
        return zip(slots, cut).map { slot, name in cut.count { $0 == name } > 1 ? slot.name : name }
    }

    private static func short(_ s: String) -> String {
        guard let from = s.firstIndex(of: "("), s.hasSuffix(")") else { return s }
        let inner = s[s.index(after: from)...].dropLast()
        return inner.isEmpty ? s : String(inner)
    }

    /// 省ける数。どのエージェントにも、1つは残す
    public static func spare(_ agents: [[Slot]]) -> Int { agents.reduce(0) { $0 + max($1.count - 1, 0) } }

    /// 幅が足りないときに残すものの番号を、エージェントごとに返す(並びは元のまま)。バー全体で使用率の低いものから `drop` 個省く。
    /// 同じなら、後ろのものから省く
    public static func kept(_ agents: [[Slot]], drop: Int) -> [[Int]] {
        var left = agents.map { Array($0.indices) }
        for _ in 0..<max(drop, 0) {
            var least: (agent: Int, at: Int, used: Int)?
            for (a, ids) in left.enumerated() where ids.count > 1 {
                for (at, i) in ids.enumerated() where agents[a][i].used <= least?.used ?? .max {
                    least = (a, at, agents[a][i].used)
                }
            }
            guard let least else { break }
            left[least.agent].remove(at: least.at)
        }
        return left
    }
}

extension UsageBar {
    /// バーに見せる文。古さや使いすぎの注意は読み上げだけに入れる
    public static func bar(agent: String, slots: [Slot], now: Date)
        -> (agent: String, slots: [(name: String, percent: String)], unknown: String?) {
        let live = slots.filter { !$0.isOver(now) }
        let rows = zip(names(live), live).map { name, slot in (name: name, percent: "\(slot.used)%") }
        return (agent, rows, live.isEmpty ? "不明" : nil)
    }

    /// 「1/1(金) 23:00」。今日のものは時刻だけ
    public static func label(_ date: Date, _ now: Date, calendar: Calendar? = nil, timeZone: TimeZone = .current) -> String {
        var local = calendar ?? .current
        local.timeZone = timeZone
        let f = DateFormatter()
        f.locale = Locale(identifier: "ja_JP")
        // 暦の指定がなければ、表示には従来どおり ja_JP の既定を使う
        if calendar != nil { f.calendar = local }
        f.timeZone = timeZone
        f.dateFormat = local.isDate(date, inSameDayAs: now) ? "H:mm" : "M/d(E) H:mm"
        return f.string(from: date)
    }

    public struct Detail {
        public let heading: String
        public let reason: String?
        public let fetched: String?
        public let staleReason = "使用量の数字が古いため"
        fileprivate let now: Date
        fileprivate let calendar: Calendar?
        fileprivate let timeZone: TimeZone

        public func slot(_ slot: Slot) -> (name: String, used: String, reset: String?) {
            let expired = slot.isOver(now)
            let reset = slot.resetsMs.map { ms in
                let at = UsageBar.label(Date(timeIntervalSince1970: Double(ms) / 1000), now, calendar: calendar, timeZone: timeZone)
                return expired ? "\(at) にリセットされたはず。次に取れるまで分からない" : "\(at) にリセット"
            }
            return (slot.name, expired ? "不明" : "\(slot.used)% 使った", reset)
        }
    }

    public static func detail(agent: String, atMs: UInt64?, why: String?, now: Date,
                              calendar: Calendar? = nil, timeZone: TimeZone = .current) -> Detail {
        let fetched = atMs.map { ms in
            let at = label(Date(timeIntervalSince1970: Double(ms) / 1000), now, calendar: calendar, timeZone: timeZone)
            return "\(at) に取った数字"
        }
        return Detail(heading: "\(agent) の使用量", reason: why.map { "いまは取れない:\($0)" }, fetched: fetched,
                      now: now, calendar: calendar, timeZone: timeZone)
    }
}

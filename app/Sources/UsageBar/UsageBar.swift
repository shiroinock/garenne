// ウィンドウの下のバーに、どの利用枠を、どの名前で並べるか。ウィンドウにもアプリの状態にも触らない。

/// 1つの利用枠
public struct Slot: Equatable, Sendable {
    /// 「5時間」「週」「週(Fable)」
    public let name: String
    /// 使った割合(%)
    public let used: Int

    public init(name: String, used: Int) {
        self.name = name
        self.used = used
    }
}

public enum UsageBar {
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

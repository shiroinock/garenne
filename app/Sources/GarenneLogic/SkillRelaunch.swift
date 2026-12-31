/// 前のバージョンの skill で動いているセッションの、1行。ボタンを押せるのは、手が空いているときだけ
public struct SkillRelaunch: Equatable, Sendable, Identifiable {
    public static let header = "前のバージョンの skill で動いているセッション"
    public static let footer = "起動し直すと、会話を続けたまま、いまのバージョンの skill が渡る。裏で動いているコマンドは止まり、入力欄に書きかけた文は消える。モデルは、始めたときに選んだものになる。"
    public static let button = "起動し直す"

    public let id: String
    public let name: String
    public let note: String
    public let enabled: Bool

    /// `old` は前のバージョンで動いているか、`activity` はエージェントの状態(届いていなければ nil)。出さないものなら nil
    public init?(id: String, name: String, old: Bool, activity: String?, subagents: Int, relaunching: Bool) {
        guard old || relaunching else { return nil }
        (self.id, self.name) = (id, name)
        enabled = !relaunching && activity == "idle" && subagents == 0
        note = if relaunching { "起動し直している" } else if enabled { "手が空いている" } else { "作業中か、答えを待っている。終わると押せる" }
    }
}

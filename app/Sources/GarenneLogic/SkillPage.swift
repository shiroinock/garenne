/// インストールの画面(「エージェントに入れるもの」)の、見出し・ボタン・ツールバーに出すか
public struct SkillPage: Equatable, Sendable {
    public enum State: Sendable, CaseIterable { case absent, outdated, latest, broken }
    public enum Act: Sendable { case install, remove }

    public let title: String
    public let detail: String
    public let button: String
    public let act: Act
    /// ツールバーに出す文。することが無ければ nil
    public let badge: String?
    /// 場所の前に付ける文
    public let place: String

    /// `count` は skill の数、`since` はインストールした日、`trouble` は渡せないわけ
    public init(_ state: State, count: Int, since: String?, trouble: String?) {
        switch state {
        case .absent:
            (title, detail) = ("skill は、まだ入っていない", "インストールすると、下の \(count) つのうち、ロールに合うものが、次に始める Claude Code のセッションに渡る。")
            (button, act, badge, place) = ("インストール", .install, "skill をインストール", "入る場所")
        case .outdated:
            (title, detail) = ("skill の更新がある", "いま渡しているのは、\(since.map { "\($0)にインストールしたもの" } ?? "前のもの")。更新すると、次に始めるセッションから新しいものが渡る。動いているセッションは変わらない。")
            (button, act, badge, place) = ("更新", .install, "skill の更新がある", "入っている場所")
        case .latest:
            (title, detail) = ("skill は最新", (since.map { "\($0)にインストールした。" } ?? "") + "外すと、次に始めるセッションから渡らなくなる。動いているセッションは変わらない。")
            (button, act, badge, place) = ("外す", .remove, nil, "入っている場所")
        case .broken:
            (title, detail) = ("skill を渡せない", "入れたものが、無くなったか、変わっている。インストールし直すと直る。それまで、次に始めるセッションには渡らない。" + (trouble.map { "\n\($0)" } ?? ""))
            (button, act, badge, place) = ("インストールし直す", .install, "skill を渡せない", "入る場所")
        }
    }
}

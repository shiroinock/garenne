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

    /// `count` は skill の数、`since` はインストールした日、`trouble` は渡せないわけ
    public init(_ state: State, count: Int, since: String?, trouble: String?) {
        switch state {
        case .absent:
            (title, detail) = ("skill は、まだ入っていない", "インストールすると、下の \(count) つのうち、ロールに合うものが、次に始める Claude Code のセッションに渡る。")
            (button, act, badge) = ("インストール", .install, "skill をインストール")
        case .outdated:
            (title, detail) = ("skill の更新がある", "いま渡しているのは、\(since.map { "\($0)にインストールしたもの" } ?? "前のもの")。更新すると、次に始めるセッションから新しいものが渡る。動いているセッションは変わらない。")
            (button, act, badge) = ("更新", .install, "skill の更新がある")
        case .latest:
            (title, detail) = ("skill は最新", (since.map { "\($0)にインストールした。" } ?? "") + "外すと、次に始めるセッションから渡らなくなる。動いているセッションは変わらない。")
            (button, act, badge) = ("外す", .remove, nil)
        case .broken:
            (title, detail) = ("skill を渡せない", "入れたものが、無くなったか、変わっている。インストールし直すと直る。それまで、次に始めるセッションには渡らない。" + (trouble.map { "\n\($0)" } ?? ""))
            (button, act, badge) = ("インストールし直す", .install, "skill を渡せない")
        }
    }
}

/// インストールの画面に並べるもの:どこに、何が、どのバージョンで入っているか
public struct SkillList: Equatable, Sendable {
    public struct Row: Equatable, Sendable, Identifiable {
        public let title: String
        public let about: String
        /// 渡るロール
        public let roles: String?
        /// 入っている場所
        public let path: String?
        public var id: String { title }

        public init(title: String, about: String, roles: String? = nil, path: String? = nil) {
            (self.title, self.about, self.roles, self.path) = (title, about, roles, path)
        }
    }

    /// 場所とバージョン(入っていれば)、そのあとに skill
    public let skills: [Row]
    /// インストールしなくても入っているもの
    public let always: [Row]

    /// `version` と `path` は入っているもの、`bundled` はアプリにあるバージョン
    public init(version: String?, bundled: String, path: String?, skills: [Row], always: [Row]) {
        var place: [Row] = []
        if let version, let path {
            let new = version == bundled ? "" : "。アプリにある新しいものは、バージョン \(bundled)"
            place = [Row(title: "入っている場所", about: "バージョン \(version)\(new)", path: path)]
        }
        (self.skills, self.always) = (place + skills, always)
    }
}

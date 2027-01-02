/// タスクリードを止めるときに、タスクを中断するかを聞く文。中断は、タスクに記録が残り、まとめて戻すときに始まらない
public struct StopLead: Equatable, Sendable {
    /// タスクリードが持つ、開いているタスク
    public struct Work: Equatable, Sendable {
        public let id: String
        public let title: String
        public let repo: String?
        public let tickets: [String]
        public let paused: Bool

        public init(id: String, title: String, repo: String?, tickets: [String], paused: Bool) {
            (self.id, self.title, self.repo, self.tickets, self.paused) = (id, title, repo, tickets, paused)
        }
    }

    public static let title = "タスクを中断しますか?"
    public static let reason = "わけ(書かなくてもよい)"
    public static let pause = "タスクを中断する"
    public static let stopOnly = "止めるだけ"
    public static let cancel = "キャンセル"
    public static let resume = "続きから始める"
    public static let stopRest = "まだ動いているエージェントを止める"
    /// 1つのタスクで、名前を並べるチケットの数
    static let most = 4

    /// 中断するタスク
    public let ids: [String]
    public let message: String

    /// 聞かずに止めてよければ nil(タスクを持っていないか、どれももう中断している)
    public init?(_ works: [Work]) {
        let going = works.filter { !$0.paused }
        guard !going.isEmpty else { return nil }
        ids = going.map(\.id)
        message = """
        \(going.map(Self.lines).joined(separator: "\n"))

        「\(Self.pause)」:実装やレビューをしているエージェントも全部止まる(シェルのペインで動いているものは、自分で終わらせる)。Mac を再起動しても、まとめて戻すときに始まらない。続けるときは、セッションの一覧でタスクの行を右クリックして「\(Self.resume)」を選ぶ。

        「\(Self.stopOnly)」:タスクリードだけが止まる。ほかのエージェントは動き続け、中断したことは残らない。
        """
    }

    /// どのリポジトリの、何の仕事か。チケットが無ければ、そのことと、タスクの題
    private static func lines(_ w: Work) -> String {
        let more = w.tickets.count - most
        let names = w.tickets.isEmpty
            ? ["(チケット無し)\(w.title)"]
            : w.tickets.prefix(most).map { "・\($0)" } + (more > 0 ? ["・ほか \(more) 件"] : [])
        return ([w.repo.map { "\($0) の仕事" } ?? "リポジトリの分からない仕事"] + names).joined(separator: "\n")
    }

    /// 入力欄のわけを、1行にする(空なら無し)
    public static func line(_ s: String) -> String? {
        let one = s.split(whereSeparator: \.isNewline).joined(separator: " ")
        let words = one.split(separator: " ", omittingEmptySubsequences: true).joined(separator: " ")
        return words.isEmpty ? nil : words
    }

    /// 中断したタスクのエージェント
    public struct Member: Equatable, Sendable {
        public let ended: Bool
        /// シェルのペインで動いているか(サーバーは止めない)
        public let pane: Bool

        public init(ended: Bool, pane: Bool) { (self.ended, self.pane) = (ended, pane) }
    }

    /// 中断したのに、サーバーが止められなかったものが残っているか(もう一度頼める)
    public static func hasRest(paused: Bool, _ members: [Member]) -> Bool {
        paused && members.contains { !$0.ended && !$0.pane }
    }

    /// タスクの行に出す、中断中の印の文
    public static func mark(reason: String?) -> String {
        "中断中" + (reason.map { ":\($0)" } ?? "")
    }
}

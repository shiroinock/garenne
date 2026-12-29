// schema/phone.json から書き出したもの。手で直さない。
// 書き出し直すには、リポジトリで GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema を流す。

import Foundation

struct AgentShown: Codable, Equatable, Sendable {
    var msg: String?
    /// working・idle・done・blocked・error か、立っていなければ stopped、分からなければ unknown
    var state: String
}

struct AnswerReq: Codable, Equatable, Sendable {
    var ask: String
    var choice: String
    var note: String?
    var text: String?
}

struct AskShown: Codable, Equatable, Sendable {
    /// ひとことを受け取るのが、聞いたエージェントか(でなければ、リード)
    var agent: Bool
    var background: String?
    var choices: [Choice]
    var id: String
    var images: [ImageShown]
    /// 人の番(でなければ、リードが対応中)
    var mine: Bool
    var question: String
    /// 何についての、誰からのものか
    var source: String
}

/// `/api/board` の答え
struct BoardReply: Codable, Equatable, Sendable {
    /// 次に `since` に付けると、変わっていなければ中身の無い 204 を返す
    var stamp: String
    var state: BoardShown
}

/// スマホに見せる看板。セッションとタスクの ID は出さない
struct BoardShown: Codable, Equatable, Sendable {
    /// チケット無しで始めた、開いているタスク
    var loose: [TicketShown]
    var tickets: [TicketShown]
}

/// 選べること
struct Choice: Codable, Equatable, Sendable {
    var key: String
    var label: String
    /// 選ぶときに添える文が要るなら、その名前
    var text: String?
}

enum FlowState: String, Codable, Equatable, Sendable, CaseIterable {
    /// これから始める
    case ready
    /// エージェントが段を終えるのを待っている
    case agent
    /// 本体がコマンドかレビューを流している
    case command
    /// レビューの指摘の、採用か却下を待っている
    case judging
    /// 止まって、答えを待っている
    case asking
}

/// 背景に書かれた画像
struct ImageShown: Codable, Equatable, Sendable {
    /// `/api/image/` に続ける名前
    var key: String
    var name: String
    /// 書いてあったとおりの場所
    var text: String
}

struct LeadShown: Codable, Equatable, Sendable {
    var agent: AgentShown
    var flow: FlowState?
    var prs: PrsView?
    /// 今の工程の名前
    var step: String?
    /// 工程の並び(ワークフローを進めていなければ空)
    var steps: [StepState]
    var title: String
    /// 待っているもの
    var waiting: String?
}

struct PairReq: Codable, Equatable, Sendable {
    var code: String
}

/// 登録できた答え
struct Paired: Codable, Equatable, Sendable {
    var token: String
}

struct PickReq: Codable, Equatable, Sendable {
    var ticket: String
}

/// 出す予定の PR の進み具合(取りやめたものと、置き換えたものは数えない)
struct PrsView: Codable, Equatable, Sendable {
    var merged: UInt32
    /// いま開いている PR の題
    var open: [String]
    var total: UInt32
}

/// 通知の届け先
struct PushReq: Codable, Equatable, Sendable {
    /// Apple が端末に渡した番号(16進)。無ければ、もう送らない
    var token: String?
    /// アプリの ID
    var topic: String
}

/// 断るときの答え
struct Refused: Codable, Equatable, Sendable {
    /// 人に見せるわけ
    var error: String
}

/// スマホに見せる一覧。セッションの ID は、役と仕事の題に直す
struct Shown: Codable, Equatable, Sendable {
    var asks: [AskShown]
    /// 人が選ぶのを待っている候補の数(分からなければ無し)
    var candidates: UInt32?
    /// 窓口の様子(いなければ無し)
    var desk: AgentShown?
    var leads: [LeadShown]
}

/// `/api/state` の答え
struct StateReply: Codable, Equatable, Sendable {
    /// 次に `since` に付けると、変わっていなければ中身の無い 204 を返す
    var stamp: String
    var state: Shown
}

enum StepState: String, Codable, Equatable, Sendable, CaseIterable {
    /// 通った
    case passed
    /// 流さずに通した
    case skipped
    /// 通っていないが、人がこのまま進めると決めた
    case waived
    /// 今の段
    case current
    /// これから(前に流したことがあっても、戻ったあとはこれ)
    case later
}

enum TicketPriority: String, Codable, Equatable, Sendable, CaseIterable {
    case high
    case normal
    case low
}

struct TicketShown: Codable, Equatable, Sendable {
    var body: String?
    var by: String?
    var id: String
    var movedMs: UInt64
    var priority: TicketPriority?
    /// リポジトリのフォルダの名前
    var repo: String?
    var state: TicketState
    /// 今の工程の名前
    var step: String?
    var steps: [StepState]
    var title: String
    /// 先に済ませるもの
    var waiting: [String]

    enum CodingKeys: String, CodingKey {
        case body
        case by
        case id
        case movedMs = "moved_ms"
        case priority
        case repo
        case state
        case step
        case steps
        case title
        case waiting
    }
}

enum TicketState: String, Codable, Equatable, Sendable, CaseIterable {
    /// 人が着手してよいと言っていない。人が選ぶまで渡せない
    case candidate
    /// 未着手。人が着手してよいと言ったもの(人が書いた・選んだ・窓口が人の言葉を添えた・人がオンにした routine が書いた)
    case todo
    /// 渡した
    case assigned
    /// 済み
    case done
    /// 取りやめた
    case cancelled
}

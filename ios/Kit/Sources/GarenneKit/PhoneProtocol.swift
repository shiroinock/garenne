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
    /// ひとことを受け取るのが、聞いたエージェントか(でなければ、タスクリード)
    var agent: Bool
    var background: String?
    /// 選ぶ所の上に出す、短い本文(あれば `background` の代わりに出す。`background` には全部が入っている)
    var brief: String?
    var choices: [Choice]
    /// 閉じておき、開けば読めるようにする、くわしいこと
    var detail: String?
    var id: String
    var images: [ImageShown]
    /// 人の番(でなければ、タスクリードが対応中)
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
    /// 選ぶと何が起きるか(困ることも)。選ぶ所のすぐ横に出す
    var effect: String?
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
    var height: UInt32?
    /// `/api/image/` に続ける名前
    var key: String
    var name: String
    /// 書いてあったとおりの場所
    var text: String
    /// 縦横の画素の数(PNG だけ)。読み込む前から場所を取り、読み込んだときに選ぶところがずれて、押し間違えないように
    var width: UInt32?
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

/// 端末から本体へ。打ったものは、これとは別に、バイナリの1通で送る(1通は 16 KB まで。長い貼り付けは分ける)
enum OperateIn: Codable, Equatable, Sendable {
    /// `garenne-operate-v1`・つなぐ先(`アドレス:ポート`)・端末の ID・乱数を、改行でつないだ文への署名(ECDSA P-256、SHA-256。
    /// r と s を並べた 64 バイトを base64 に)
    case proof(OperateInProof)
    /// 人が触った(キーを打った・押した・動かした)。15 分を数え直し、開いているターミナルの大きさを、この端末に合わせる。端末が
    /// 自分で返す応答(問い合わせへの返事など)では送らない
    case touch
    case list
    /// ターミナルを開く。前に開いていたものは、開けても開けなくても閉じる(`closed` が先に届く)
    case open(OperateInOpen)
    /// この端末で見せられる大きさが変わった
    case resize(OperateInResize)
    /// 開いているターミナルを閉じる(中のものは動き続ける)
    case close

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: TagKey.self)
        let tag = try c.decode(String.self, forKey: TagKey("t"))
        switch tag {
        case "proof": self = .proof(try OperateInProof(from: decoder))
        case "touch": self = .touch
        case "list": self = .list
        case "open": self = .open(try OperateInOpen(from: decoder))
        case "resize": self = .resize(try OperateInResize(from: decoder))
        case "close": self = .close
        default:
            throw DecodingError.dataCorruptedError(forKey: TagKey("t"), in: c, debugDescription: "知らない t: \(tag)")
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: TagKey.self)
        switch self {
        case .proof(let v):
            try c.encode("proof", forKey: TagKey("t"))
            try v.encode(to: encoder)
        case .touch:
            try c.encode("touch", forKey: TagKey("t"))
        case .list:
            try c.encode("list", forKey: TagKey("t"))
        case .open(let v):
            try c.encode("open", forKey: TagKey("t"))
            try v.encode(to: encoder)
        case .resize(let v):
            try c.encode("resize", forKey: TagKey("t"))
            try v.encode(to: encoder)
        case .close:
            try c.encode("close", forKey: TagKey("t"))
        }
    }
}

/// `garenne-operate-v1`・つなぐ先(`アドレス:ポート`)・端末の ID・乱数を、改行でつないだ文への署名(ECDSA P-256、SHA-256。
/// r と s を並べた 64 バイトを base64 に)
struct OperateInProof: Codable, Equatable, Sendable {
    var signature: String
}

/// ターミナルを開く。前に開いていたものは、開けても開けなくても閉じる(`closed` が先に届く)
struct OperateInOpen: Codable, Equatable, Sendable {
    var cols: UInt16
    var rows: UInt16
    var session: String
}

/// この端末で見せられる大きさが変わった
struct OperateInResize: Codable, Equatable, Sendable {
    var cols: UInt16
    var rows: UInt16
}

/// 本体から端末へ。ターミナルに出たものは、これとは別に、バイナリの1通で流す
enum OperateOut: Codable, Equatable, Sendable {
    /// つないだらすぐ送る。乱数(32 バイトの16進)を入れた文に、端末の鍵で署名して返す
    case prove(OperateOutProve)
    /// 確かめが通った
    case ready
    /// 開けるセッション(`list` の答え)
    case sessions(OperateOutSessions)
    /// 開いた。このあとのバイナリは、このターミナルのもの。はじめに、いまの画面と履歴を戻すものが届く
    case opened(OperateOutOpened)
    /// 端末の大きさか、大きさを決める画面が替わった。`mine` でなければ、この大きさのまま見せる
    case size(OperateOutSize)
    /// 開いていたターミナルが終わったか、切れた(つなぎは続く)
    case closed(OperateOutClosed)
    /// 頼みを断った(つなぎは続く)
    case refused(OperateOutRefused)

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: TagKey.self)
        let tag = try c.decode(String.self, forKey: TagKey("t"))
        switch tag {
        case "prove": self = .prove(try OperateOutProve(from: decoder))
        case "ready": self = .ready
        case "sessions": self = .sessions(try OperateOutSessions(from: decoder))
        case "opened": self = .opened(try OperateOutOpened(from: decoder))
        case "size": self = .size(try OperateOutSize(from: decoder))
        case "closed": self = .closed(try OperateOutClosed(from: decoder))
        case "refused": self = .refused(try OperateOutRefused(from: decoder))
        default:
            throw DecodingError.dataCorruptedError(forKey: TagKey("t"), in: c, debugDescription: "知らない t: \(tag)")
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: TagKey.self)
        switch self {
        case .prove(let v):
            try c.encode("prove", forKey: TagKey("t"))
            try v.encode(to: encoder)
        case .ready:
            try c.encode("ready", forKey: TagKey("t"))
        case .sessions(let v):
            try c.encode("sessions", forKey: TagKey("t"))
            try v.encode(to: encoder)
        case .opened(let v):
            try c.encode("opened", forKey: TagKey("t"))
            try v.encode(to: encoder)
        case .size(let v):
            try c.encode("size", forKey: TagKey("t"))
            try v.encode(to: encoder)
        case .closed(let v):
            try c.encode("closed", forKey: TagKey("t"))
            try v.encode(to: encoder)
        case .refused(let v):
            try c.encode("refused", forKey: TagKey("t"))
            try v.encode(to: encoder)
        }
    }
}

/// つないだらすぐ送る。乱数(32 バイトの16進)を入れた文に、端末の鍵で署名して返す
struct OperateOutProve: Codable, Equatable, Sendable {
    var nonce: String
}

/// 開けるセッション(`list` の答え)
struct OperateOutSessions: Codable, Equatable, Sendable {
    var sessions: [OperateSession]
}

/// 開いた。このあとのバイナリは、このターミナルのもの。はじめに、いまの画面と履歴を戻すものが届く
struct OperateOutOpened: Codable, Equatable, Sendable {
    var cols: UInt16
    var rows: UInt16
    var session: String
}

/// 端末の大きさか、大きさを決める画面が替わった。`mine` でなければ、この大きさのまま見せる
struct OperateOutSize: Codable, Equatable, Sendable {
    var cols: UInt16
    var mine: Bool
    var rows: UInt16
}

/// 開いていたターミナルが終わったか、切れた(つなぎは続く)
struct OperateOutClosed: Codable, Equatable, Sendable {
    var code: UInt32?
}

/// 頼みを断った(つなぎは続く)
struct OperateOutRefused: Codable, Equatable, Sendable {
    var error: String
}

/// 開けるセッション
struct OperateSession: Codable, Equatable, Sendable {
    var id: String
    /// 役と、している仕事
    var name: String
    /// working・idle・blocked など(分からなければ無し)
    var state: String?
}

struct PairReq: Codable, Equatable, Sendable {
    var code: String
    /// 端末の中の鍵の、公開鍵(P-256。X9.63 の圧縮しない形を base64 に)。付けると、Mac の画面で「操作もできる」に上げられる。あとからは
    /// 足せない
    var key: String?
}

/// 登録できた答え
struct Paired: Codable, Equatable, Sendable {
    /// 端末の ID(操作の確かめで署名する文に入れる。前の版の本体は付けない)
    var id: String?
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
    /// メインエージェントの様子(いなければ無し)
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
    /// 未着手。人が着手してよいと言ったもの(人が書いた・選んだ・メインエージェントが人の言葉を添えた・人がオンにした routine が書いた)
    case todo
    /// 渡した
    case assigned
    /// 済み
    case done
    /// 取りやめた
    case cancelled
}

/// タグ付きの union のタグを読み書きする鍵
private struct TagKey: CodingKey {
    var stringValue: String
    var intValue: Int? { nil }
    init(_ s: String) { stringValue = s }
    init?(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { nil }
}

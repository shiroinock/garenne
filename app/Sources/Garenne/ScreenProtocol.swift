// schema/screen.json から書き出したもの。手で直さない。
// 書き出し直すには、リポジトリで GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema を流す。

import Foundation

/// 画面用の口の版(画面が hello で伝える)
let screenRevision: UInt32 = 39

/// 立てられるエージェント
enum Agent: String, Codable, Equatable, Sendable, CaseIterable {
    case claude
    case codex
}

/// エージェントの状態(ターミナルの Program Status(OSC 7501)にそろえる)。`state` は idle・working・done・blocked・error と、
/// 記録を消す clear。blocked には `kind`(permission・question・auth)が要る。`msg`・`title` は1行の短い文
struct AgentStatus: Codable, Equatable, Sendable {
    var kind: String?
    var msg: String?
    var state: String
    var title: String?
}

/// エージェントごとの使用量
struct AgentUsage: Codable, Equatable, Sendable {
    var agent: Agent
    /// その数字を取った時刻
    var atMs: UInt64?
    /// ためてあるリセット(答えに無ければ無し。0 件なら `count` が 0)
    var banked: BankedResets?
    /// 最後に聞いたときに取れなかったわけ(取れたなら無し)
    var why: String?
    /// 最後に取れた数字(まだ取れたことが無ければ空)
    var windows: [UsageWindow]

    enum CodingKeys: String, CodingKey {
        case agent
        case atMs = "at_ms"
        case banked
        case why
        case windows
    }
}

/// 答えを待っていること
struct Ask: Codable, Equatable, Sendable {
    /// 何の話か:チケットの題。チケットが無ければ、聞いた側が書いた「止まるもの」。タスクがはじめに受けた仕事の題では代えない
    var about: String?
    var background: String?
    /// 選ぶ所の上に出す、短い本文。あれば `background` の代わりに出し、案ごとの `effect` は選ぶ所の横に、`detail` は閉じて出す
    /// (`background` には、これらを知らない画面のために、全部が入っている)
    var brief: String?
    var choices: [Choice]
    /// 人の言葉を伝えて許せるのは、メインエージェントだけ
    var desk: Bool?
    /// 閉じておき、開けば読めるようにする、くわしいこと
    var detail: String?
    /// 人が自分で(画面か、人のターミナルから)答える。人の言葉を伝えて許すことはできない
    var direct: Bool?
    /// 聞いたセッション(本体が聞いたものには無い)
    var from: String?
    /// 人が決める。CLI からは、人に言われたことを添えたときだけ答えられる(無ければ、タスクリードとメインエージェントが決めてよい)
    var human: Bool?
    /// エージェントが聞いたものは `q-<英数字>`、ほかは `<タスクの ID>/<種類>-<印>`。聞き直すたびに変わる(遅れて届いた答えが、次に聞いたことに当たらないように。
    /// 閉じた PR は、何度聞いても同じことなので変わらない)
    var id: String
    var question: String
    /// どのリポジトリの話か(名前だけ。分からなければ無し)
    var repo: String?
    /// タスクリードだけでは片付かないので、人にも出した(人の番だと見せ、件数と通知にも入れる)。`human` と違い、直せたら
    /// タスクリードも答えられる
    var stuck: Bool?
    /// 何についてのものか(タスクの外のエージェントが聞いたものには無い)と、その題
    var task: String?
    /// どのチケットのものか(分からなければ無し)
    var ticket: String?
    var title: String?
}

/// ためてあるリセットの、数と期限
struct BankedResets: Codable, Equatable, Sendable {
    var count: UInt32
    /// 期限の分かっているものの、期限(早いものから)
    var expiresMs: [UInt64]?

    enum CodingKeys: String, CodingKey {
        case count
        case expiresMs = "expires_ms"
    }
}

/// チケットと routine の一覧
struct Board: Codable, Equatable, Sendable {
    /// 終わったタスク(立てたのが新しいものから)
    var closedTasks: [TaskRef]?
    /// チケット無しで始めたタスク。終わっていないものと、最近終わったもの(新しいものから。版 17 から)
    var loose: [LooseTask]?
    /// チケットを書く先に選べるリポジトリ(最近使ったものから)
    var repos: [String]
    var routines: [RoutineCard]
    /// 済んでいないもの(未着手は人が並べた順、ほかは優先度の高いもの、古いものから)と、最近終わったもの(新しいものから)
    var tickets: [TicketView]

    enum CodingKeys: String, CodingKey {
        case closedTasks = "closed_tasks"
        case loose
        case repos
        case routines
        case tickets
    }
}

/// 一覧に添える、チケットと routine の様子
struct BoardMark: Codable, Equatable, Sendable {
    /// 人が選ぶのを待っている候補の数
    var candidates: UInt32
    /// `board` の中身が変わると変わる印
    var stamp: UInt32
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

struct DecisionView: Codable, Equatable, Sendable {
    var atMs: UInt64
    var body: String?
    /// 決めたのは誰か
    var by: String
    var id: String
    var title: String

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case body
        case by
        case id
        case title
    }
}

struct Describe: Codable, Equatable, Sendable {
    /// 受け付ける最も古い版
    var minRevision: UInt32
    /// 本体の口の版
    var revision: UInt32
    /// この口の JSON Schema(`schema/screen.json` と同じもの)
    var schema: JSONValue

    enum CodingKeys: String, CodingKey {
        case minRevision = "min_revision"
        case revision
        case schema
    }
}

/// 証拠のファイル
struct Evidence: Codable, Equatable, Sendable {
    /// 成果物の置き場の名前
    var blob: String
    /// 置いたときの名前(証拠のフォルダからの相対パス)
    var name: String
    var size: UInt64
}

struct FindingView: Codable, Equatable, Sendable {
    /// 採用したか(判定がまだか、要らないものなら無し)
    var accepted: Bool?
    var file: String
    var line: UInt32?
    var reason: String?
    var scenario: String
    var severity: Severity
    var summary: String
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

struct FlowView: Codable, Equatable, Sendable {
    var name: String
    var state: FlowState
    /// 今の段
    var step: String
    /// 段の並び(始めから終わりまで)。定義を読めなければ空
    var steps: [StepView]?
    /// 今の段に来たのが何回目か(後ろの段で落ちて戻ると増える)
    var visit: UInt32?
    /// 関門で待っているもの(「〜を待っている」と見せる)
    var waiting: String?
}

/// 知らせの種類。`report` と `question` は、セッションからしか意味が無いので、ID の無い呼び手からは断る
enum Kind: String, Codable, Equatable, Sendable, CaseIterable {
    case info
    case report
    case question
}

struct LoadBand: Codable, Equatable, Sendable {
    /// まだ動いていれば無し
    var endMs: UInt64?
    /// 重いものか(軽いものは、薄く見せる)
    var heavy: Bool
    var startMs: UInt64

    enum CodingKeys: String, CodingKey {
        case endMs = "end_ms"
        case heavy
        case startMs = "start_ms"
    }
}

/// 重さの持ち主の種類(印を選ぶため)
enum LoadKind: String, Codable, Equatable, Sendable, CaseIterable {
    case simulator
    case system
    case app
    /// 列で流しているものと、ワークフローの段
    case work
    /// エージェントのセッション
    case session
}

struct LoadPoint: Codable, Equatable, Sendable {
    var atMs: UInt64
    /// 全部のコアのうち、使っている割合(%)
    var cpu: UInt32?
    /// 1分の平均の負荷
    var load: Double
    /// 使っているメモリの割合(%)
    var memory: UInt32
    var swapMb: UInt64

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case cpu
        case load
        case memory
        case swapMb = "swap_mb"
    }
}

struct LoadSpike: Codable, Equatable, Sendable {
    var atMs: UInt64
    var load: Double
    var tops: [LoadTop]

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case load
        case tops
    }
}

struct LoadTop: Codable, Equatable, Sendable {
    /// 1コアを使い切ると 100
    var cpu: UInt32
    var kind: LoadKind
    var memoryMb: UInt64
    /// 仕事の題か、アプリの名前
    var name: String
    /// 何をしているか(コマンド・段の名前など)
    var what: String?

    enum CodingKeys: String, CodingKey {
        case cpu
        case kind
        case memoryMb = "memory_mb"
        case name
        case what
    }
}

/// チケット無しで始めたタスク
struct LooseTask: Codable, Equatable, Sendable {
    var closed: Bool
    var id: String
    /// 立てた(終わったものなら、終わった)時刻
    var movedMs: UInt64
    var prs: [PrView]
    var steps: [StepView]
    var title: String

    enum CodingKeys: String, CodingKey {
        case closed
        case id
        case movedMs = "moved_ms"
        case prs
        case steps
        case title
    }
}

struct MergedPr: Codable, Equatable, Sendable {
    var title: String
    var url: String?
}

struct Monitor: Codable, Equatable, Sendable {
    /// 列で流していたものが、動いていた時間(古いものから。いま動いているものも)
    var bands: [LoadBand]
    /// コアの数。負荷がこれを大きく超えると、重く感じる(記録がまだ無ければ 0)
    var cores: UInt32
    /// 本体の時計で、作った時刻
    var nowMs: UInt64
    /// 重さの移り変わり(古いものから)
    var points: [LoadPoint]
    /// メモリの圧力(1 ふつう・2 注意・4 危ない。記録がまだ無ければ 0)
    var pressure: UInt32
    /// 重い処理の列(動いているもの、流す順の待っているもの)
    var running: [QueueItem]
    /// 続けて重かったところの、いちばん高いとき
    var spikes: [LoadSpike]
    /// いま重いもの(CPU の多い順)と、それを見た時刻
    var tops: [LoadTop]
    var topsMs: UInt64?
    var waiting: [QueueItem]
    /// 列の設定が使えない、など
    var warning: String?

    enum CodingKeys: String, CodingKey {
        case bands
        case cores
        case nowMs = "now_ms"
        case points
        case pressure
        case running
        case spikes
        case tops
        case topsMs = "tops_ms"
        case waiting
        case warning
    }
}

/// チケットの状態を変えた記録
struct MoveView: Codable, Equatable, Sendable {
    var atMs: UInt64
    /// 変えたのは誰か
    var by: String
    /// 添えた人の言葉(版 19 から)
    var said: String?
    var state: TicketState
    /// 渡した先のタスクの題(そのときのもの。あとで渡し直しても変わらない)
    var to: String?
    /// 渡す先を選んだ理由など
    var why: String?

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case by
        case said
        case state
        case to
        case why
    }
}

/// 届いた知らせ
struct Notice: Codable, Equatable, Sendable {
    /// 届いた時刻(UNIX のミリ秒)
    var atMs: UInt64
    var body: String
    /// ほかが聞いたことに人が答えたのを、メインエージェントにも伝えるもの。付けるのは本体だけ。答えた本人には新しくないので、画面は、
    /// 小さく出すことと件数から外す
    var echo: Bool?
    /// 送り手のセッションの ID。人なら "human"
    var from: String
    var kind: Kind
    /// 宛て先が読むべきなのに、まだ読んでいないもの(済んでいない知らせを見せるときに、本体が付ける。記録には書かない)。答えの
    /// 写しには付けない(版 21 から)
    var pending: Bool?
    /// 宛て先ごとの通し番号(0 から)
    var seq: UInt64

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case body
        case echo
        case from
        case kind
        case pending
        case seq
    }
}

/// スマホからの操作1つ
struct OperatingView: Codable, Equatable, Sendable {
    /// 端末の ID(`phone_stage` で下げると、その場で切れる)
    var device: String
    /// 端末の名前
    var name: String
    /// 開いているターミナルのセッション(まだ開いていなければ無し)
    var session: String?
    var sinceMs: UInt64
    /// そのセッションの呼び名(例:「看板の速さ」のタスクリード)
    var who: String?

    enum CodingKeys: String, CodingKey {
        case device
        case name
        case session
        case sinceMs = "since_ms"
        case who
    }
}

/// 確かめたことの結果
enum Outcome: String, Codable, Equatable, Sendable, CaseIterable {
    case passed
    /// 変更の目的を満たしていないか、この変更で新しく壊れた
    case failed
    /// 変更の前からの動きや、範囲の外で気付いたこと。段の結果には数えない
    case noticed
    /// 道具や許可が足りないなどで、通ったとも落ちたとも言えない
    case unverified
}

/// 枠が戻って終わった、前の期間
struct PastRound: Codable, Equatable, Sendable {
    /// 枠が戻ったのを見た時刻
    var endedMs: UInt64
    var points: [UsagePoint]

    enum CodingKeys: String, CodingKey {
        case endedMs = "ended_ms"
        case points
    }
}

/// タスクの中断
struct PausedView: Codable, Equatable, Sendable {
    var atMs: UInt64
    var reason: String?

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case reason
    }
}

struct PhoneDevice: Codable, Equatable, Sendable {
    /// 操作もできるようにできる(端末の鍵がある)
    var canOperate: Bool?
    var id: String
    var name: String
    /// 操作もできるようにしてある
    var operate: Bool?
    /// 登録した時刻
    var pairedMs: UInt64
    /// 最後に使った時刻(本体が立ち上がってから使っていなければ無し)
    var seenMs: UInt64?

    enum CodingKeys: String, CodingKey {
        case canOperate = "can_operate"
        case id
        case name
        case operate
        case pairedMs = "paired_ms"
        case seenMs = "seen_ms"
    }
}

/// 登録の番号。1回きりで、期限が切れるか、次の番号を出すと使えなくなる
struct PhonePairing: Codable, Equatable, Sendable {
    var code: String
    var expiresMs: UInt64
    /// QR にする中身。スマホのアプリが読む(`garenne://pair?at=<待ち受けているアドレス:ポート>&code=<番号>`)
    var url: String

    enum CodingKeys: String, CodingKey {
        case code
        case expiresMs = "expires_ms"
        case url
    }
}

/// 画面に見せる、スマホの口の様子
struct PhoneView: Codable, Equatable, Sendable {
    /// 登録した端末(登録した順)
    var devices: [PhoneDevice]
    /// 入れたのに待ち受けられない理由
    var error: String?
    /// 人が入れた
    var on: Bool
    /// 出したばかりの登録の番号(`phone_pair` の答えにだけ付く)
    var pairing: PhonePairing?
    /// 待ち受けている場所(待ち受けていなければ無し)
    var url: String?
}

struct Placed: Codable, Equatable, Sendable {
    var about: String
    var path: String
    var title: String
}

/// 出す予定の PR の状態(設計の文書の「3.」の「束ね役を本体にした理由」、`spec/task_cleanup.qnt`)
enum PrState: String, Codable, Equatable, Sendable, CaseIterable {
    case open
    case merged
    /// まだ作っていない
    case notCreated = "not_created"
    /// マージされずに閉じた。置き換えるか取りやめるかの答えを待つ
    case closed
    /// 置き換えた(置き換え先を、出す予定に足した)
    case superseded
    /// 取りやめた
    case cancelled
}

struct PrView: Codable, Equatable, Sendable {
    var n: UInt32
    /// 出した時刻と、マージした・閉じた・取りやめた時刻(版 17 から)
    var openedMs: UInt64?
    var settledMs: UInt64?
    var state: PrState
    /// どのチケットのものか(分からなければ無し。版 15 から)
    var ticket: String?
    var title: String
    var url: String?

    enum CodingKeys: String, CodingKey {
        case n
        case openedMs = "opened_ms"
        case settledMs = "settled_ms"
        case state
        case ticket
        case title
        case url
    }
}

/// 出す予定の PR の進み具合(取りやめたものと、置き換えたものは数えない)
struct PrsView: Codable, Equatable, Sendable {
    var merged: UInt32
    /// いま開いている PR の題
    var open: [String]
    var total: UInt32
}

/// 重い処理の列で、動いているものと待っているものの数(中身は `garenne queue` で見る)
struct QueueCount: Codable, Equatable, Sendable {
    var running: UInt32
    var waiting: UInt32
}

struct QueueItem: Codable, Equatable, Sendable {
    var cmd: String
    /// 終わる時刻の見込み(分からないか、いつもより長引いていれば無し)
    var endsMs: UInt64?
    var heavy: Bool
    var id: UInt64
    /// 動いていて、いつもより長引いている
    var late: Bool?
    /// 仕事の題か、頼んだもの(「メインエージェント」など)
    var name: String
    var queuedMs: UInt64
    var startedMs: UInt64?
    /// 流し始める時刻の見込み(待っているものだけ。分からなければ無し)
    var startsMs: UInt64?
    /// ワークフローの段(ここからは、取り下げることも止めることもできない)
    var step: Bool?

    enum CodingKeys: String, CodingKey {
        case cmd
        case endsMs = "ends_ms"
        case heavy
        case id
        case late
        case name
        case queuedMs = "queued_ms"
        case startedMs = "started_ms"
        case startsMs = "starts_ms"
        case step
    }
}

/// 人に見せる知らせ。送り手が一覧から外れたあとも誰からかが分かるように、本体の記録から添える
struct RecentNotice: Codable, Equatable, Sendable {
    /// 届いた時刻(UNIX のミリ秒)
    var atMs: UInt64
    var body: String
    /// 送り手の作業フォルダ
    var cwd: String?
    /// ほかが聞いたことに人が答えたのを、メインエージェントにも伝えるもの。付けるのは本体だけ。答えた本人には新しくないので、画面は、
    /// 小さく出すことと件数から外す
    var echo: Bool?
    /// 送り手のセッションの ID。人なら "human"
    var from: String
    var kind: Kind
    /// 宛て先が読むべきなのに、まだ読んでいないもの(済んでいない知らせを見せるときに、本体が付ける。記録には書かない)。答えの
    /// 写しには付けない(版 21 から)
    var pending: Bool?
    /// 宛て先が読んだ(中身を渡し終えたものも)
    var read: Bool
    /// 送り手の役(終わって外れたなら、外れた役)
    var role: Role?
    /// 宛て先ごとの通し番号(0 から)
    var seq: UInt64
    /// 送り手のタスクと、その題(終わったタスクも)
    var task: String?
    var title: String?

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case body
        case cwd
        case echo
        case from
        case kind
        case pending
        case read
        case role
        case seq
        case task
        case title
    }
}

struct Reply: Codable, Equatable, Sendable {
    /// board の答え
    var board: Board?
    /// describe の答え
    var describe: Describe?
    var error: String?
    /// できたが、人に伝えること(API の 37 から)
    var hint: String?
    var id: UInt64
    /// monitor の答え
    var monitor: Monitor?
    /// peek の答え
    var notices: [Notice]?
    var ok: Bool
    /// task_file の答え
    var path: String?
    /// phone と、スマホの口を変える頼みの答え
    var phone: PhoneView?
    /// recent の答え(新しいものから)
    var recent: [RecentNotice]?
    /// start の答え:付けた役
    var role: Role?
    /// start の答え:立てたセッションの ID
    var session: String?
    /// skills と、入れる・外す頼みの答え
    var skills: SkillsView?
    /// task の答え
    var task: TaskPage?
    /// start と set_role の答え:メインエージェントを付けたときに、メインエージェントから外れたセッション
    var unassigned: String?
    /// unread・unread_read・unread_back の答え
    var unread: Unread?
}

struct ReportView: Codable, Equatable, Sendable {
    var atMs: UInt64
    var body: String
    var by: String
    /// 送り手の作業フォルダ(本文のリンクを開くときの元)
    var cwd: String?
    /// どのチケットのことか(分からなければ無し。版 15 から)
    var ticket: String?

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case body
        case by
        case cwd
        case ticket
    }
}

/// セッションに人が付ける役(設計の文書の「5. 画面」の「エージェントを見つけて、役を付ける」)
enum Role: String, Codable, Equatable, Sendable, CaseIterable {
    /// メインエージェント。人がやり取りするセッション。本体に1つだけ
    case desk
    /// タスクリード
    case lead
    /// 実装
    case implement
    /// レビュー。読むだけの設定で立て直してから付けるので、まだ付けられない
    case review
}

/// 人に見せる routine
struct RoutineCard: Codable, Equatable, Sendable {
    /// その時刻に確かめる条件(「週の枠が余りそうなときだけ」など)
    var condition: String?
    /// 頼む中身(読めなければ無し)
    var config: RoutineConfig?
    /// 設定を読めない理由
    var error: String?
    /// 前の回
    var last: RoutineRun?
    var name: String
    /// 次に書く時刻(オンのときだけ)
    var nextMs: UInt64?
    /// 本体がオフに戻した理由
    var offWhy: String?
    var on: Bool
    /// 最後の回を飛ばしたなら、その時刻と理由
    var skipped: Skipped?
    /// 「毎週土 10:00」のような、いつ
    var when: String?

    enum CodingKeys: String, CodingKey {
        case condition
        case config
        case error
        case last
        case name
        case nextMs = "next_ms"
        case offWhy = "off_why"
        case on
        case skipped
        case when
    }
}

/// 頼む中身
struct RoutineConfig: Codable, Equatable, Sendable {
    /// どうなっていてほしいか(チケットの説明になる)
    var goal: String
    /// 手元のリポジトリの場所(絶対パスか `~/`)
    var repo: String
    /// 枠が余りそうなときだけ書く(無ければ、時刻が来たらいつも書く)
    var spare: RoutineSpare?
    /// チケットの題
    var title: String
    /// いつ(rrule のうち、毎日と曜日だけ)
    var when: String
}

/// routine の回の結果
struct RoutineRun: Codable, Equatable, Sendable {
    var atMs: UInt64
    /// その仕事でマージした PR。動いていたタスクに続けて頼んだものは、前の仕事の PR と見分けられないので無し
    var merged: [MergedPr]?
    var movedMs: UInt64
    /// 書いたチケットの状態
    var state: TicketState

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case merged
        case movedMs = "moved_ms"
        case state
    }
}

/// 枠が余りそうなときだけ始める条件
struct RoutineSpare: Codable, Equatable, Sendable {
    /// 枠を見るエージェント。先に書いたものから見て、余りそうなものに渡す
    var agents: [Agent]
    /// 人の分として残す割合(%)。週の終わりの見込みの余りが、これと、始める仕事の分(10%)の合計より少なければ始めない
    var keep: UInt32?
}

enum RunResult: String, Codable, Equatable, Sendable, CaseIterable {
    case passed
    case failed
    /// 本体が止まった・やめたので、終わりまで動かなかった
    case interrupted
    /// 通ったとも落ちたとも言えない(流しているあいだに worktree が変わった、答えが使えない、確かめられなかった)
    case void
    /// 流さずに通した(上限まで流したあとの `on_limit = "pass"` か、確かめる手順が無い)
    case skipped
    /// 上限のあとや、動かして確かめられなかったときに、人がこのまま進めると決めた(通ったのではない。効くのは、記録した commit だけ)
    case waived
}

/// 工程を1回動かした結果
struct RunView: Codable, Equatable, Sendable {
    /// 流した検査
    var checks: [String]
    var endedMs: UInt64?
    /// レビューの指摘
    var findings: [FindingView]
    var n: UInt32
    /// 工程の、人に見せる名前
    var name: String
    var note: String?
    /// 出力(`task_file` で開く)
    var output: String?
    /// だれが(エージェント・モデル・重さ)、どうして選ばれて進めたか。人に見せる文(記録が無ければ無し。版 29 から)
    var picked: String?
    /// まだ終わっていなければ無し
    var result: RunResult?
    /// `result` の代わりに見せる文(GitHub で見る分がある検査。無ければ `result` のとおり。版 32 から)
    var resultText: String?
    var startedMs: UInt64
    /// どのチケットのものか(分からなければ無し。版 17 から)
    var ticket: String?
    /// 動かして確かめたこと
    var verified: [VerifiedView]

    enum CodingKeys: String, CodingKey {
        case checks
        case endedMs = "ended_ms"
        case findings
        case n
        case name
        case note
        case output
        case picked
        case result
        case resultText = "result_text"
        case startedMs = "started_ms"
        case ticket
        case verified
    }
}

/// 本体から流すもの
enum ScreenMessage: Codable, Equatable, Sendable {
    /// 頼み `id` への答え
    case reply(Reply)
    /// 一覧の全体(`subscribe` のあと、変わるたびに)。差分ではないので、取りこぼしても次の1つで揃う
    case snapshot(Snapshot)

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: TagKey.self)
        let tag = try c.decode(String.self, forKey: TagKey("t"))
        switch tag {
        case "reply": self = .reply(try Reply(from: decoder))
        case "snapshot": self = .snapshot(try Snapshot(from: decoder))
        default:
            throw DecodingError.dataCorruptedError(forKey: TagKey("t"), in: c, debugDescription: "知らない t: \(tag)")
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: TagKey.self)
        switch self {
        case .reply(let v):
            try c.encode("reply", forKey: TagKey("t"))
            try v.encode(to: encoder)
        case .snapshot(let v):
            try c.encode("snapshot", forKey: TagKey("t"))
            try v.encode(to: encoder)
        }
    }
}

/// 画面からの頼み
struct ScreenRequest: Codable, Equatable, Sendable {
    /// 呼び手が決める番号。答えの `reply` に同じものが付く
    var id: UInt64
    var op: ScreenRequestOp

    init(id: UInt64, op: ScreenRequestOp) {
        self.id = id
        self.op = op
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: TagKey.self)
        id = try c.decode(UInt64.self, forKey: TagKey("id"))
        op = try ScreenRequestOp(from: decoder)
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: TagKey.self)
        try c.encode(id, forKey: TagKey("id"))
        try op.encode(to: encoder)
    }
}

/// `ScreenRequest` の `op` と、選びごとの項目
enum ScreenRequestOp: Codable, Equatable, Sendable {
    /// 口の版の幅と、この口の JSON Schema を返す(`hello` の前でも答える)
    case describe
    /// 使う版を伝える。`MIN_REVISION` から `REVISION` の外なら断る。ほかの頼みは、これが通ってから
    case hello(ScreenRequestHello)
    /// 一覧を流し始める(最初の1つは今の一覧。あとは変わるたびに)
    case subscribe
    /// エージェントのセッションを立てる(CLI の `start` と同じ。`env` は画面の環境で、本体はここから認証の変数を外す)
    case start(ScreenRequestStart)
    /// 本体が立てたセッションを止める
    case stop(ScreenRequestStop)
    /// 動いているセッションを、同じ会話・同じロールのまま起動し直す(手が空いているときだけ。`env` は画面の環境)
    case relaunch(ScreenRequestRelaunch)
    /// タスクを中断する:中断したことを記録して、そのタスクのエージェントを全部止める。シェルのペインのものなど、止めていないものは
    /// `hint` に出る(版 39 から。`task_resume` も)
    case taskPause(ScreenRequestTaskPause)
    /// 中断を解いて、タスクリードを会話の続きから始める(`env` は画面の環境)。始められなければ、中断したまま
    /// 同じタスクリードが持つ、ほかのタスクの中断も解ける
    case taskResume(ScreenRequestTaskResume)
    /// 役を付ける(`role` が無ければ外す)
    case setRole(ScreenRequestSetRole)
    /// `session` 宛ての済んでいない知らせを返す。済んだことにはしない
    case peek(ScreenRequestPeek)
    /// `session` 宛ての最近の知らせを、済んだものも含めて、新しいものから `limit` 件まで返す(本文が長ければ、それより
    /// 少ないことがある)。済んだことにはしない
    case recent(ScreenRequestRecent)
    /// 聞いていること(一覧の `asks`)に、人が答える。答えとひとことは、タスクリード(いなければメインエージェント)か、聞いたセッションに知らせる
    case answer(ScreenRequestAnswer)
    /// チケットと routine の一覧を返す(版 10 から。下の頼みも)。一覧の `board` の印が変わったら読み直す
    case board
    /// リソースモニターに見せるもの(Mac の重さと、重い処理の列)を返す(版 24 から)
    case monitor
    /// 人がまだ読んでいない出来事を、1枚ずつ見せる形で返す(版 32 から。下の2つも)
    case unread
    /// 指した出来事(めくった1枚のもの)を読んだとして、残りを返す。人が1枚めくるごとに頼む
    case unreadRead(ScreenRequestUnreadRead)
    /// 指した出来事を、読んでいないことに戻して、残りを返す
    case unreadBack(ScreenRequestUnreadBack)
    /// 列で待っているものを、先頭に出す(版 25 から。下の2つも)。`job` と `queued_ms` は、
    /// `monitor` の `running`・`waiting` のもの(番号は本体を立て直すと振り直されるので、両方で見分ける)
    case queueFirst(ScreenRequestQueueFirst)
    /// 列で待っているものを取り下げ、頼んだセッションに伝える
    case queueWithdraw(ScreenRequestQueueWithdraw)
    /// 列で動いているものを止め、頼んだセッションに伝える
    case queueStop(ScreenRequestQueueStop)
    /// 1つの仕事の中身を返す(版 13 から。`task_file` も)。終わった仕事のものも
    case task(ScreenRequestTask)
    /// 仕事の記録にある成果物(証拠と出力)を、名前の付いた読むだけのファイルにして、場所を返す
    case taskFile(ScreenRequestTaskFile)
    /// チケットを書く(未着手から始まる)
    case ticketAdd(ScreenRequestTicketAdd)
    /// チケットを未着手にする(候補を選ぶ、取りやめから戻す)。`seen` は人が見ていた状態で、もう変わっていれば断る
    case ticketPick(ScreenRequestTicketPick)
    /// 未着手のチケットを候補に戻す(着手してよいと言ったのを、取り消す。版 19 から)
    case ticketUnpick(ScreenRequestTicketUnpick)
    /// 未着手のチケットを、この順に並べ替える(見えている順の全部。版 18 から)
    case ticketOrder(ScreenRequestTicketOrder)
    /// チケットを取りやめる
    case ticketCancel(ScreenRequestTicketCancel)
    /// routine をオンにする。`config` は人が見て確かめた中身で、今の中身と違えば断る
    case routineOn(ScreenRequestRoutineOn)
    /// routine をオフにする
    case routineOff(ScreenRequestRoutineOff)
    /// スマホの口の様子を返す(版 20 から。下の頼みも、変えたあとの様子を返す)
    case phone
    /// スマホの口を入れる・切る
    case phoneSwitch(ScreenRequestPhoneSwitch)
    /// 端末の登録の番号を出す(1回きりで、短い期限で切れる)
    case phonePair
    /// 出した番号を使えなくする
    case phoneUnpair
    /// 端末の登録を取り消す
    case phoneRemove(ScreenRequestPhoneRemove)
    /// 端末で操作もできるようにする(`operate` が false なら、答えるだけに戻し、操作しているつなぎをその場で切る)
    case phoneStage(ScreenRequestPhoneStage)
    /// エージェントに入れるもの(版 35 から。下の頼みも、変えたあとの様子を返す)
    case skills
    /// skill をインストールする。更新も同じ
    case skillsInstall
    /// これから始めるセッションに、skill を渡さないようにする
    case skillsRemove

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: TagKey.self)
        let tag = try c.decode(String.self, forKey: TagKey("op"))
        switch tag {
        case "describe": self = .describe
        case "hello": self = .hello(try ScreenRequestHello(from: decoder))
        case "subscribe": self = .subscribe
        case "start": self = .start(try ScreenRequestStart(from: decoder))
        case "stop": self = .stop(try ScreenRequestStop(from: decoder))
        case "relaunch": self = .relaunch(try ScreenRequestRelaunch(from: decoder))
        case "task_pause": self = .taskPause(try ScreenRequestTaskPause(from: decoder))
        case "task_resume": self = .taskResume(try ScreenRequestTaskResume(from: decoder))
        case "set_role": self = .setRole(try ScreenRequestSetRole(from: decoder))
        case "peek": self = .peek(try ScreenRequestPeek(from: decoder))
        case "recent": self = .recent(try ScreenRequestRecent(from: decoder))
        case "answer": self = .answer(try ScreenRequestAnswer(from: decoder))
        case "board": self = .board
        case "monitor": self = .monitor
        case "unread": self = .unread
        case "unread_read": self = .unreadRead(try ScreenRequestUnreadRead(from: decoder))
        case "unread_back": self = .unreadBack(try ScreenRequestUnreadBack(from: decoder))
        case "queue_first": self = .queueFirst(try ScreenRequestQueueFirst(from: decoder))
        case "queue_withdraw": self = .queueWithdraw(try ScreenRequestQueueWithdraw(from: decoder))
        case "queue_stop": self = .queueStop(try ScreenRequestQueueStop(from: decoder))
        case "task": self = .task(try ScreenRequestTask(from: decoder))
        case "task_file": self = .taskFile(try ScreenRequestTaskFile(from: decoder))
        case "ticket_add": self = .ticketAdd(try ScreenRequestTicketAdd(from: decoder))
        case "ticket_pick": self = .ticketPick(try ScreenRequestTicketPick(from: decoder))
        case "ticket_unpick": self = .ticketUnpick(try ScreenRequestTicketUnpick(from: decoder))
        case "ticket_order": self = .ticketOrder(try ScreenRequestTicketOrder(from: decoder))
        case "ticket_cancel": self = .ticketCancel(try ScreenRequestTicketCancel(from: decoder))
        case "routine_on": self = .routineOn(try ScreenRequestRoutineOn(from: decoder))
        case "routine_off": self = .routineOff(try ScreenRequestRoutineOff(from: decoder))
        case "phone": self = .phone
        case "phone_switch": self = .phoneSwitch(try ScreenRequestPhoneSwitch(from: decoder))
        case "phone_pair": self = .phonePair
        case "phone_unpair": self = .phoneUnpair
        case "phone_remove": self = .phoneRemove(try ScreenRequestPhoneRemove(from: decoder))
        case "phone_stage": self = .phoneStage(try ScreenRequestPhoneStage(from: decoder))
        case "skills": self = .skills
        case "skills_install": self = .skillsInstall
        case "skills_remove": self = .skillsRemove
        default:
            throw DecodingError.dataCorruptedError(forKey: TagKey("op"), in: c, debugDescription: "知らない op: \(tag)")
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: TagKey.self)
        switch self {
        case .describe:
            try c.encode("describe", forKey: TagKey("op"))
        case .hello(let v):
            try c.encode("hello", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .subscribe:
            try c.encode("subscribe", forKey: TagKey("op"))
        case .start(let v):
            try c.encode("start", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .stop(let v):
            try c.encode("stop", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .relaunch(let v):
            try c.encode("relaunch", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .taskPause(let v):
            try c.encode("task_pause", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .taskResume(let v):
            try c.encode("task_resume", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .setRole(let v):
            try c.encode("set_role", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .peek(let v):
            try c.encode("peek", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .recent(let v):
            try c.encode("recent", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .answer(let v):
            try c.encode("answer", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .board:
            try c.encode("board", forKey: TagKey("op"))
        case .monitor:
            try c.encode("monitor", forKey: TagKey("op"))
        case .unread:
            try c.encode("unread", forKey: TagKey("op"))
        case .unreadRead(let v):
            try c.encode("unread_read", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .unreadBack(let v):
            try c.encode("unread_back", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .queueFirst(let v):
            try c.encode("queue_first", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .queueWithdraw(let v):
            try c.encode("queue_withdraw", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .queueStop(let v):
            try c.encode("queue_stop", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .task(let v):
            try c.encode("task", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .taskFile(let v):
            try c.encode("task_file", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .ticketAdd(let v):
            try c.encode("ticket_add", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .ticketPick(let v):
            try c.encode("ticket_pick", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .ticketUnpick(let v):
            try c.encode("ticket_unpick", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .ticketOrder(let v):
            try c.encode("ticket_order", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .ticketCancel(let v):
            try c.encode("ticket_cancel", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .routineOn(let v):
            try c.encode("routine_on", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .routineOff(let v):
            try c.encode("routine_off", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .phone:
            try c.encode("phone", forKey: TagKey("op"))
        case .phoneSwitch(let v):
            try c.encode("phone_switch", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .phonePair:
            try c.encode("phone_pair", forKey: TagKey("op"))
        case .phoneUnpair:
            try c.encode("phone_unpair", forKey: TagKey("op"))
        case .phoneRemove(let v):
            try c.encode("phone_remove", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .phoneStage(let v):
            try c.encode("phone_stage", forKey: TagKey("op"))
            try v.encode(to: encoder)
        case .skills:
            try c.encode("skills", forKey: TagKey("op"))
        case .skillsInstall:
            try c.encode("skills_install", forKey: TagKey("op"))
        case .skillsRemove:
            try c.encode("skills_remove", forKey: TagKey("op"))
        }
    }
}

/// 使う版を伝える。`MIN_REVISION` から `REVISION` の外なら断る。ほかの頼みは、これが通ってから
struct ScreenRequestHello: Codable, Equatable, Sendable {
    var revision: UInt32
}

/// エージェントのセッションを立てる(CLI の `start` と同じ。`env` は画面の環境で、本体はここから認証の変数を外す)
struct ScreenRequestStart: Codable, Equatable, Sendable {
    var agent: Agent
    var cols: UInt16
    var cwd: String
    var effort: String?
    var env: [String: String]
    var model: String?
    var noRole: Bool?
    var prompt: String?
    /// 付ける役。無ければ、動いているメインエージェントがまだ無いときにメインエージェントにする(`no_role` で付けない)
    var role: Role?
    var rows: UInt16

    enum CodingKeys: String, CodingKey {
        case agent
        case cols
        case cwd
        case effort
        case env
        case model
        case noRole = "no_role"
        case prompt
        case role
        case rows
    }
}

/// 本体が立てたセッションを止める
struct ScreenRequestStop: Codable, Equatable, Sendable {
    var session: String
}

/// 動いているセッションを、同じ会話・同じロールのまま起動し直す(手が空いているときだけ。`env` は画面の環境)
struct ScreenRequestRelaunch: Codable, Equatable, Sendable {
    var cols: UInt16
    var env: [String: String]
    var rows: UInt16
    var session: String
}

/// タスクを中断する:中断したことを記録して、そのタスクのエージェントを全部止める。シェルのペインのものなど、止めていないものは
/// `hint` に出る(版 39 から。`task_resume` も)
struct ScreenRequestTaskPause: Codable, Equatable, Sendable {
    /// 中断するわけ(1行)
    var reason: String?
    var task: String
}

/// 中断を解いて、タスクリードを会話の続きから始める(`env` は画面の環境)。始められなければ、中断したまま
/// 同じタスクリードが持つ、ほかのタスクの中断も解ける
struct ScreenRequestTaskResume: Codable, Equatable, Sendable {
    var cols: UInt16
    var env: [String: String]
    var rows: UInt16
    var task: String
}

/// 役を付ける(`role` が無ければ外す)
struct ScreenRequestSetRole: Codable, Equatable, Sendable {
    var role: Role?
    var session: String
}

/// `session` 宛ての済んでいない知らせを返す。済んだことにはしない
struct ScreenRequestPeek: Codable, Equatable, Sendable {
    var session: String
}

/// `session` 宛ての最近の知らせを、済んだものも含めて、新しいものから `limit` 件まで返す(本文が長ければ、それより
/// 少ないことがある)。済んだことにはしない
struct ScreenRequestRecent: Codable, Equatable, Sendable {
    var limit: UInt32
    var session: String
}

/// 聞いていること(一覧の `asks`)に、人が答える。答えとひとことは、タスクリード(いなければメインエージェント)か、聞いたセッションに知らせる
struct ScreenRequestAnswer: Codable, Equatable, Sendable {
    var ask: String
    /// 選んだものの `key`
    var choice: String
    /// タスクリードへのひとこと
    var note: String?
    /// 選ぶものに `text` があるときに添える文
    var text: String?
}

/// 指した出来事(めくった1枚のもの)を読んだとして、残りを返す。人が1枚めくるごとに頼む
struct ScreenRequestUnreadRead: Codable, Equatable, Sendable {
    var keys: [String]
}

/// 指した出来事を、読んでいないことに戻して、残りを返す
struct ScreenRequestUnreadBack: Codable, Equatable, Sendable {
    var keys: [String]
}

/// 列で待っているものを、先頭に出す(版 25 から。下の2つも)。`job` と `queued_ms` は、
/// `monitor` の `running`・`waiting` のもの(番号は本体を立て直すと振り直されるので、両方で見分ける)
struct ScreenRequestQueueFirst: Codable, Equatable, Sendable {
    var job: UInt64
    var queuedMs: UInt64

    enum CodingKeys: String, CodingKey {
        case job
        case queuedMs = "queued_ms"
    }
}

/// 列で待っているものを取り下げ、頼んだセッションに伝える
struct ScreenRequestQueueWithdraw: Codable, Equatable, Sendable {
    var job: UInt64
    var queuedMs: UInt64

    enum CodingKeys: String, CodingKey {
        case job
        case queuedMs = "queued_ms"
    }
}

/// 列で動いているものを止め、頼んだセッションに伝える
struct ScreenRequestQueueStop: Codable, Equatable, Sendable {
    var job: UInt64
    var queuedMs: UInt64

    enum CodingKeys: String, CodingKey {
        case job
        case queuedMs = "queued_ms"
    }
}

/// 1つの仕事の中身を返す(版 13 から。`task_file` も)。終わった仕事のものも
struct ScreenRequestTask: Codable, Equatable, Sendable {
    var task: String
}

/// 仕事の記録にある成果物(証拠と出力)を、名前の付いた読むだけのファイルにして、場所を返す
struct ScreenRequestTaskFile: Codable, Equatable, Sendable {
    var blob: String
    /// 証拠の名前(出力なら無し)
    var name: String?
    var task: String
}

/// チケットを書く(未着手から始まる)
struct ScreenRequestTicketAdd: Codable, Equatable, Sendable {
    var body: String?
    var priority: TicketPriority
    /// リポジトリの中のフォルダ(絶対パス)
    var repo: String
    var title: String
}

/// チケットを未着手にする(候補を選ぶ、取りやめから戻す)。`seen` は人が見ていた状態で、もう変わっていれば断る
struct ScreenRequestTicketPick: Codable, Equatable, Sendable {
    var seen: TicketState
    var ticket: String
}

/// 未着手のチケットを候補に戻す(着手してよいと言ったのを、取り消す。版 19 から)
struct ScreenRequestTicketUnpick: Codable, Equatable, Sendable {
    var seen: TicketState
    var ticket: String
}

/// 未着手のチケットを、この順に並べ替える(見えている順の全部。版 18 から)
struct ScreenRequestTicketOrder: Codable, Equatable, Sendable {
    var tickets: [String]
}

/// チケットを取りやめる
struct ScreenRequestTicketCancel: Codable, Equatable, Sendable {
    var seen: TicketState
    var ticket: String
}

/// routine をオンにする。`config` は人が見て確かめた中身で、今の中身と違えば断る
struct ScreenRequestRoutineOn: Codable, Equatable, Sendable {
    var config: RoutineConfig
    var name: String
}

/// routine をオフにする
struct ScreenRequestRoutineOff: Codable, Equatable, Sendable {
    var name: String
}

/// スマホの口を入れる・切る
struct ScreenRequestPhoneSwitch: Codable, Equatable, Sendable {
    var on: Bool
}

/// 端末の登録を取り消す
struct ScreenRequestPhoneRemove: Codable, Equatable, Sendable {
    var device: String
}

/// 端末で操作もできるようにする(`operate` が false なら、答えるだけに戻し、操作しているつなぎをその場で切る)
struct ScreenRequestPhoneStage: Codable, Equatable, Sendable {
    var device: String
    var operate: Bool
}

/// 本体が立てたセッションの一覧の1つ
struct SessionView: Codable, Equatable, Sendable {
    /// エージェントの状態(hook が持ち手に送ったもの。`state` は idle・working・done・blocked・error。
    /// blocked には `kind`)
    var activity: AgentStatus?
    var agent: Agent
    /// いまの会話の ID(Claude Code のセッションの ID、Codex のスレッドの ID)。resume で立て直したときに、同じ
    /// garenne の ID を引き直すのに使う
    var conversation: String?
    var cwd: String
    var exit: UInt32?
    var id: String
    /// エージェントが終わって外れた役(resume で立て直したときに戻す)。人が外したり付け替えたりしたら無くなる
    var lastRole: Role?
    /// いま使うものより前の skill のバージョンで動いている(画面の API の 37 から)
    var oldSkills: Bool?
    /// 人がシェルのペインで立てたエージェント(ラッパーが届け出た)。持ち手のセッションはシェルのもので、
    /// エージェントが終わってもシェルは残る。本体はこのセッションを止めない(止めるとシェルごと止まる)
    var pane: Bool?
    /// 立てたときに選んだモデル・重さと、そのわけ。人に見せる文(記録が無ければ無し。画面の口の版 29 から)
    var picked: String?
    /// 持ち手のセッションの ID と、持ち手のソケット
    var pty: String
    var ptySock: String
    /// 読むだけの道具(READ_ONLY_TOOLS)で立っている。役を外しても縛りは残るので、役とは別に持つ
    var readOnly: Bool?
    /// シェルのペインのラッパーが、本体の頼みで本物を立て直せる(SIGUSR1 を受ける)。前の版のラッパーは受けないので、
    /// 送ると終わってしまう。立て直しは、これがあるものにだけ頼む
    var relaunchable: Bool?
    /// 起動し直している途中(画面の API の 37 から)
    var relaunching: Bool?
    /// 人が付けた役
    var role: Role?
    /// 最初の頼みをまだ受け取っていないなら、立ち上がりのどこまで来たか。無ければ始まっている(前の版が書いたものは、分からない
    /// ので始まっているとみなす)。時間では決めず、エージェントの hook が届いたことだけで進める
    var stage: Stage?
    var startedMs: UInt64
    /// 持ち手での様子:running・exited・gone(持ち手が知らない)・unknown(持ち手に聞けない)
    var state: String
    /// 知らせの状態(届いた数・済んだ位置・割り込みの待ち)
    var status: Status?
    /// シェルのペインのエージェントに付けた、状態の印(終わったときに、自分の付けた印だけを外すため)
    var statusToken: String?
    var stopped: Bool?
    /// 中で動いている副エージェント(立った順。終わったものは入らない)
    var subagents: [Subagent]?
    /// シェルのペインのエージェントのラッパーの PID
    var wrapperPid: UInt32?
    /// ラッパーのプロセスが立った時刻(届け出のときに本体が読んだ、そのままの値)。立て直しを頼む前に、同じ PID が
    /// 同じプロセスかを確かめる(使い回された PID のほかのプロセスに、SIGUSR1 を送らないように)
    var wrapperStart: UInt64?

    enum CodingKeys: String, CodingKey {
        case activity
        case agent
        case conversation
        case cwd
        case exit
        case id
        case lastRole = "last_role"
        case oldSkills = "old_skills"
        case pane
        case picked
        case pty
        case ptySock = "pty_sock"
        case readOnly = "read_only"
        case relaunchable
        case relaunching
        case role
        case stage
        case startedMs = "started_ms"
        case state
        case status
        case statusToken = "status_token"
        case stopped
        case subagents
        case wrapperPid = "wrapper_pid"
        case wrapperStart = "wrapper_start"
    }
}

/// 指摘の重さ
enum Severity: String, Codable, Equatable, Sendable, CaseIterable {
    /// 直さないと、実際に壊れる・決まりを破る
    case important
    /// 直した方がよいが、このままでも困らない
    case nit
}

struct SkillItem: Codable, Equatable, Sendable {
    /// いつ使うか
    var about: String
    /// 渡るロール(人が読む名前。全部なら「全部のロール」)
    var roles: String
    /// 人が読む名前
    var title: String
}

enum SkillState: String, Codable, Equatable, Sendable, CaseIterable {
    case latest
    /// まだインストールしていない
    case absent
    /// アプリに、入っているものと違うバージョンがある
    case outdated
    /// インストールしたはずのものを、渡せない(わけは `trouble`)
    case broken
}

struct SkillsView: Codable, Equatable, Sendable {
    /// インストールしなくても、いつも入っているもの
    var always: [Placed]
    /// アプリにあるバージョン
    var bundled: String
    /// インストールした時刻
    var installedMs: UInt64?
    /// 入っている場所
    var path: String?
    /// 入っている skill。入っていなければ、インストールすると入るもの
    var skills: [SkillItem]
    var state: SkillState
    var trouble: String?
    /// 入っているバージョン
    var version: String?

    enum CodingKeys: String, CodingKey {
        case always
        case bundled
        case installedMs = "installed_ms"
        case path
        case skills
        case state
        case trouble
        case version
    }
}

struct Skipped: Codable, Equatable, Sendable {
    var atMs: UInt64
    var why: String

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case why
    }
}

/// 1枚:仕事1つか、仕事に入れずに出すもの1つ
struct Slide: Codable, Equatable, Sendable {
    /// 答えを待っている質問の ID
    var ask: String?
    var id: String
    var items: [SlideItem]
    /// どのリポジトリの、どの仕事(チケット)の話か。画面は、どの1枚でも、同じ所に出す
    var repo: String?
    var stand: Stand
    /// どのタスクのものか
    var task: String?
    /// 仕事に入れずに出すものの題(仕事をまとめた1枚なら無し)
    var title: String?
    var work: String?
}

struct SlideEvent: Codable, Equatable, Sendable {
    var atMs: UInt64
    var key: String
    var note: String?
    var text: String

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case key
        case note
        case text
    }
}

/// 1枚の中の、PR・質問・チケット・ステップなど1つ
struct SlideItem: Codable, Equatable, Sendable {
    /// もとの出来事の全部(起きた順)
    var events: [SlideEvent]
    var id: String
    /// 種類(PR は、リポジトリと番号も)
    var label: String
    var stand: Stand
    var title: String
    var url: String?
}

struct Snapshot: Codable, Equatable, Sendable {
    /// 答えを待っていること(タスクのものと、エージェントが聞いたもの)
    var asks: [Ask]
    /// チケットと routine の様子(版 10 から)
    var board: BoardMark?
    /// いまスマホから操作しているもの(版 28 から。無ければ付けない)
    var operating: [OperatingView]?
    /// 使用量の枠ごとの、期間の進み具合と終わりの見込み(版 23 から)
    var paces: [UsagePace]?
    /// 重い処理の列の数(版 9 から)
    var queue: QueueCount?
    /// 本体が立てた・届け出られたセッション(`garenne sessions --json` と同じ形。知らせの数は `status` に)
    var sessions: [SessionView]
    /// 開いているタスクと、終わったがセッションが一覧に残っているタスク(古いものから)
    var tasks: [TaskView]
    /// Claude と Codex の使用量(版 11 から。まだ聞いていないか、CLI が入っていないものは入れない)
    var usage: [AgentUsage]?
}

/// 最初の頼みを受け取るまでの段
enum Stage: String, Codable, Equatable, Sendable, CaseIterable {
    /// プロセスを立てた(ログインや、フォルダを信用するかの確かめで止まっていることがある。Codex は、最初の頼みを受け取るまで
    /// 何も届けないので、入力欄が開いて待っていても、これのまま)
    case spawned
    /// エージェントが始まり、最初の頼みを待っている
    case ready
}

/// いまの様子。並べる順
enum Stand: String, Codable, Equatable, Sendable, CaseIterable {
    case done
    /// 人の答えを待っている
    case waiting
    /// 失敗して止まっている
    case failed
    /// 進んでいる(通知も)
    case going
}

/// 宛て先の状態。`read` より前は済んだ。`arrived` は届いた数。`given` は、`read` より後ろで、もう中身をメインエージェントに渡し終えた数
/// (済んでいないのは `arrived - read - given`)。`held` は割り込みのあとの待ち
struct Status: Codable, Equatable, Sendable {
    var arrived: UInt64
    var given: UInt64?
    var held: Bool
    var read: UInt64
    var session: String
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

struct StepView: Codable, Equatable, Sendable {
    var id: String
    /// 人に見せる名前
    var name: String
    var state: StepState
}

/// 動いている副エージェントの1つ
struct Subagent: Codable, Equatable, Sendable {
    /// いましていること(分かるときだけ。記録には残さない)
    var doing: String?
    var id: String
    /// 種類(general-purpose・Explore など)
    var kind: String
    /// 副エージェントの中から立てられたなら、立てたもの
    var parent: String?
    var startedMs: UInt64
    /// 頼みの短い題
    var title: String
    /// 自分のターンは終わり、裏の仕事や知らせを待っている
    var waiting: Bool?

    enum CodingKeys: String, CodingKey {
        case doing
        case id
        case kind
        case parent
        case startedMs = "started_ms"
        case title
        case waiting
    }
}

struct TaskPage: Codable, Equatable, Sendable {
    /// 立てたときの説明(チケットから立てたなら、チケットの写しなので無し)
    var body: String?
    var branch: String
    /// 立てたのは誰か
    var by: String
    var closed: Bool
    var createdMs: UInt64
    /// 決めたこと(決めた順)
    var decisions: [DecisionView]
    var id: String
    /// 出し切れなかった、古い報告がある
    var moreReports: Bool
    var prs: [PrView]
    var repo: String
    /// この仕事のセッションが上げた報告(新しいものから)
    var reports: [ReportView]
    /// 動かした工程(動かした順)
    var runs: [RunView]
    /// 工程が、どのチケットのものか(分からなければ無し。版 15 から)
    var runsTicket: String?
    /// 渡したチケット(渡した順)
    var tickets: [TicketView]
    var title: String

    enum CodingKeys: String, CodingKey {
        case body
        case branch
        case by
        case closed
        case createdMs = "created_ms"
        case decisions
        case id
        case moreReports = "more_reports"
        case prs
        case repo
        case reports
        case runs
        case runsTicket = "runs_ticket"
        case tickets
        case title
    }
}

struct TaskRef: Codable, Equatable, Sendable {
    var id: String
    var title: String
}

/// タスクの、どのセッションが何をしているかを見せるための姿
struct TaskView: Codable, Equatable, Sendable {
    /// もう終わった
    var closed: Bool?
    /// 進めているワークフロー
    var flow: FlowView?
    var id: String
    var lead: String?
    var parent: String?
    /// 人が中断した(版 39 から)
    var paused: PausedView?
    /// 出す予定の PR(予定が無ければ無し)
    var prs: PrsView?
    /// どのリポジトリの仕事か(名前だけ。版 39 から)
    var repo: String?
    /// タスクリードも含めた、タスクのセッション
    var sessions: [String]
    /// 記録が変わると変わる印(版 13 から)
    var stamp: UInt32?
    /// いま受け持っているチケットの題(版 39 から)
    var tickets: [String]?
    var title: String
}

enum TicketPriority: String, Codable, Equatable, Sendable, CaseIterable {
    case high
    case normal
    case low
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

/// 人に見せるチケット。書いた人とタスクリードは、セッションの ID でなく、役と仕事の題で示す
struct TicketView: Codable, Equatable, Sendable {
    var body: String?
    /// 書いたのは誰か
    var by: String
    var createdMs: UInt64
    var id: String
    /// あとはマージを待つだけ:このチケットの PR を最後まで出してあり、CI かマージを待っている(CI が落ちた・下書き・ぶつかっているものは除く。版 22 から)
    var mergeWait: Bool?
    /// 今の状態になった時刻
    var movedMs: UInt64
    /// 状態を変えた記録(古いものから。版 17 から)
    var moves: [MoveView]?
    var priority: TicketPriority
    /// タスクリードがいるあいだの、このチケットの PR と工程の並び(分からなければ空。版 17 から)
    var prs: [PrView]?
    var repo: String
    /// 書いたときに添えた、着手してよいという人の言葉(版 19 から)
    var said: String?
    /// 短い名前(まだ付いていなければ無し。版 26 から)
    var short: String?
    /// 担当するタスクが受けたチケットは、これだけ(版 17 から)。タスクの PR・工程・質問・報告のうち、どのチケットのものか
    /// 書いてないものも、このチケットのものと言える
    var sole: Bool?
    var state: TicketState
    var steps: [StepView]?
    /// 担当するタスクと、その題
    var task: String?
    var taskTitle: String?
    var title: String
    /// 先に済ませるもののうち、残っているものの題
    var waiting: [String]

    enum CodingKeys: String, CodingKey {
        case body
        case by
        case createdMs = "created_ms"
        case id
        case mergeWait = "merge_wait"
        case movedMs = "moved_ms"
        case moves
        case priority
        case prs
        case repo
        case said
        case short
        case sole
        case state
        case steps
        case task
        case taskTitle = "task_title"
        case title
        case waiting
    }
}

/// 画面に、1枚ずつめくって見せるもの
struct Unread: Codable, Equatable, Sendable {
    /// 読んでいない出来事の数
    var count: UInt32
    /// 記録に無いので、出せないもの
    var missing: String
    /// 見せる順(答えを待っているもの・失敗して止まっているもの・終わったもの・進んでいるもの)
    var slides: [Slide]
    /// 読めなかった記録(ここの出来事は、上に入っていない)
    var unknown: [String]
}

/// 画面に見せる、枠ごとのペース。見込みがあるのは週の枠だけで、ほかの枠は期間の始まりだけを入れる
struct UsagePace: Codable, Equatable, Sendable {
    var agent: Agent
    /// 前の期間の、これまでの数字(古いものから。枠が戻るたびに1つに分ける)。いまの期間が始まって間もないときだけ(版 30 から)
    var before: [PastRound]?
    /// 期間の平均の速さで、終わりに使っている見込み(%。100 を越えることもある)
    var endMean: UInt32?
    /// 直近24時間の速さで、終わりに使っている見込み(%)
    var endRecent: UInt32?
    /// 枠の名前(`usage` の `windows` の `name` と同じ)
    var name: String
    /// それぞれの速さで、リセットの前に使い切る時刻(使い切らないなら無し)
    var outMeanMs: UInt64?
    var outRecentMs: UInt64?
    /// この期間の、これまでの数字(古いものから。間を空けて選ぶ)
    var points: [UsagePoint]?
    /// 期間の始まり(分からなければ無し)
    var startMs: UInt64?
    /// 見込みがまだ分からないわけ(週の枠だけ)
    var why: String?

    enum CodingKeys: String, CodingKey {
        case agent
        case before
        case endMean = "end_mean"
        case endRecent = "end_recent"
        case name
        case outMeanMs = "out_mean_ms"
        case outRecentMs = "out_recent_ms"
        case points
        case startMs = "start_ms"
        case why
    }
}

struct UsagePoint: Codable, Equatable, Sendable {
    var atMs: UInt64
    var used: UInt32

    enum CodingKeys: String, CodingKey {
        case atMs = "at_ms"
        case used
    }
}

/// 使用量の枠の1つ
struct UsageWindow: Codable, Equatable, Sendable {
    /// 人に見せる名前(「週」「5時間」「週(Fable)」など)
    var name: String
    /// 0% に戻る時刻(分からなければ無し)
    var resetsMs: UInt64?
    /// 使った割合(%)
    var used: UInt32

    enum CodingKeys: String, CodingKey {
        case name
        case resetsMs = "resets_ms"
        case used
    }
}

struct VerifiedView: Codable, Equatable, Sendable {
    var did: String
    /// 証拠(`task_file` で開く)
    var evidence: [Evidence]
    var note: String?
    var result: Outcome
}

/// 型の決まっていない JSON の値
indirect enum JSONValue: Codable, Equatable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() {
            self = .null
        } else if let v = try? c.decode(Bool.self) {
            self = .bool(v)
        } else if let v = try? c.decode(Double.self) {
            self = .number(v)
        } else if let v = try? c.decode(String.self) {
            self = .string(v)
        } else if let v = try? c.decode([JSONValue].self) {
            self = .array(v)
        } else {
            self = .object(try c.decode([String: JSONValue].self))
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .null: try c.encodeNil()
        case .bool(let v): try c.encode(v)
        case .number(let v): try c.encode(v)
        case .string(let v): try c.encode(v)
        case .array(let v): try c.encode(v)
        case .object(let v): try c.encode(v)
        }
    }
}

/// タグ付きの union のタグを読み書きする鍵
private struct TagKey: CodingKey {
    var stringValue: String
    var intValue: Int? { nil }
    init(_ s: String) { stringValue = s }
    init?(stringValue: String) { self.stringValue = stringValue }
    init?(intValue: Int) { nil }
}

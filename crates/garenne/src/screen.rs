//! 画面用の口(CLI の口と別のソケット)。画面が本体につなぎ、一覧を押し出しで受け取り、人の頼みを送る。
//!
//! 1つのつなぎで、頼みを何度でも送れる。頼みも、本体から流すものも、JSON の1行ずつ。型は下の Rust の型で決め、
//! そこから書き出した JSON Schema(`schema/screen.json`)と、Schema から書き出した画面の Swift の型
//! (`app/Sources/Garenne/ScreenProtocol.swift`)をリポジトリに置く。
//!
//! - 呼び手は、まず `hello` で使う版を伝える(`describe` だけは、その前でも答える)。
//! - 頼みには呼び手が決めた `id` を付け、本体は同じ `id` の `reply` で答える(答えの順は、頼みの順と限らない)。
//! - `subscribe` のあとは、一覧が変わるたびに、一覧の全体(`snapshot`)を流す。最初の1つは今の一覧。
//! - この口からの頼みは、人の頼みとして扱う(画面は人の入り口なので)。
//!
//! # 画面の型
//! - `swift` — テストで `schema` の結果から Swift の型を `swift::generate` で書き出す

use crate::page::PrView;
use crate::proto::{Notice, SessionView};
use crate::routine::{Config, Skipped};
use crate::session::{Agent, Role};
use crate::ticket::{Priority, State};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// 口の版。形を変えたら上げる(上げ忘れと、ほかの枝との番号の重なりは、`schema/revisions.txt` と試験で見つける)
pub const REVISION: u32 = 39;
/// 受け付ける最も古い版(足しただけの変更なら、前の版の画面もそのまま受け付ける)。ただし、列挙(Agent・Role・Kind
/// など)に値を足すのは、足しただけに見えても前の版の画面が読めなくなるので、ここも上げる
pub const MIN_REVISION: u32 = 5;

/// 画面からの頼み
#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct ScreenRequest {
    /// 呼び手が決める番号。答えの `reply` に同じものが付く
    pub id: u64,
    #[serde(flatten)]
    pub op: ScreenOp,
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ScreenOp {
    /// 口の版の幅と、この口の JSON Schema を返す(`hello` の前でも答える)
    Describe,
    /// 使う版を伝える。`MIN_REVISION` から `REVISION` の外なら断る。ほかの頼みは、これが通ってから
    Hello { revision: u32 },
    /// 一覧を流し始める(最初の1つは今の一覧。あとは変わるたびに)
    Subscribe,
    /// エージェントのセッションを立てる(CLI の `start` と同じ。`env` は画面の環境で、本体はここから認証の変数を外す)
    Start {
        agent: Agent,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        cwd: String,
        env: BTreeMap<String, String>,
        cols: u16,
        rows: u16,
        /// 付ける役。無ければ、動いているメインエージェントがまだ無いときにメインエージェントにする(`no_role` で付けない)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<Role>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_role: bool,
    },
    /// 本体が立てたセッションを止める
    Stop { session: String },
    /// 動いているセッションを、同じ会話・同じロールのまま起動し直す(手が空いているときだけ。`env` は画面の環境)
    Relaunch { session: String, env: BTreeMap<String, String>, cols: u16, rows: u16 },
    /// タスクを中断する:中断したことを記録して、そのタスクのエージェントを全部止める。シェルのペインのものなど、止めていないものは
    /// `hint` に出る(版 39 から。`task_resume` も)
    TaskPause {
        task: String,
        /// 中断するわけ(1行)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// 中断を解いて、タスクリードを会話の続きから始める(`env` は画面の環境)。始められなければ、中断したまま
    /// 同じタスクリードが持つ、ほかのタスクの中断も解ける
    TaskResume { task: String, env: BTreeMap<String, String>, cols: u16, rows: u16 },
    /// 役を付ける(`role` が無ければ外す)
    SetRole {
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<Role>,
    },
    /// `session` 宛ての済んでいない知らせを返す。済んだことにはしない
    Peek { session: String },
    /// `session` 宛ての最近の知らせを、済んだものも含めて、新しいものから `limit` 件まで返す(本文が長ければ、それより
    /// 少ないことがある)。済んだことにはしない
    Recent { session: String, limit: u32 },
    /// 聞いていること(一覧の `asks`)に、人が答える。答えとひとことは、タスクリード(いなければメインエージェント)か、聞いたセッションに知らせる
    Answer {
        ask: String,
        /// 選んだものの `key`
        choice: String,
        /// 選ぶものに `text` があるときに添える文
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// タスクリードへのひとこと
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    /// チケットと routine の一覧を返す(版 10 から。下の頼みも)。一覧の `board` の印が変わったら読み直す
    Board,
    /// リソースモニターに見せるもの(Mac の重さと、重い処理の列)を返す(版 24 から)
    Monitor,
    /// 人がまだ読んでいない出来事を、1枚ずつ見せる形で返す(版 32 から。下の2つも)
    Unread,
    /// 指した出来事(めくった1枚のもの)を読んだとして、残りを返す。人が1枚めくるごとに頼む
    UnreadRead { keys: Vec<String> },
    /// 指した出来事を、読んでいないことに戻して、残りを返す
    UnreadBack { keys: Vec<String> },
    /// 列で待っているものを、先頭に出す(版 25 から。下の2つも)。`job` と `queued_ms` は、
    /// `monitor` の `running`・`waiting` のもの(番号は本体を立て直すと振り直されるので、両方で見分ける)
    QueueFirst { job: u64, queued_ms: u64 },
    /// 列で待っているものを取り下げ、頼んだセッションに伝える
    QueueWithdraw { job: u64, queued_ms: u64 },
    /// 列で動いているものを止め、頼んだセッションに伝える
    QueueStop { job: u64, queued_ms: u64 },
    /// 1つの仕事の中身を返す(版 13 から。`task_file` も)。終わった仕事のものも
    Task { task: String },
    /// 仕事の記録にある成果物(証拠と出力)を、名前の付いた読むだけのファイルにして、場所を返す
    TaskFile {
        task: String,
        blob: String,
        /// 証拠の名前(出力なら無し)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// チケットを書く(未着手から始まる)
    TicketAdd {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        /// リポジトリの中のフォルダ(絶対パス)
        repo: String,
        priority: Priority,
    },
    /// チケットを未着手にする(候補を選ぶ、取りやめから戻す)。`seen` は人が見ていた状態で、もう変わっていれば断る
    TicketPick { ticket: String, seen: State },
    /// 未着手のチケットを候補に戻す(着手してよいと言ったのを、取り消す。版 19 から)
    TicketUnpick { ticket: String, seen: State },
    /// 未着手のチケットを、この順に並べ替える(見えている順の全部。版 18 から)
    TicketOrder { tickets: Vec<String> },
    /// チケットを取りやめる
    TicketCancel { ticket: String, seen: State },
    /// routine をオンにする。`config` は人が見て確かめた中身で、今の中身と違えば断る
    RoutineOn { name: String, config: Config },
    /// routine をオフにする
    RoutineOff { name: String },
    /// スマホの口の様子を返す(版 20 から。下の頼みも、変えたあとの様子を返す)
    Phone,
    /// スマホの口を入れる・切る
    PhoneSwitch { on: bool },
    /// 端末の登録の番号を出す(1回きりで、短い期限で切れる)
    PhonePair,
    /// 出した番号を使えなくする
    PhoneUnpair,
    /// 端末の登録を取り消す
    PhoneRemove { device: String },
    /// 端末で操作もできるようにする(`operate` が false なら、答えるだけに戻し、操作しているつなぎをその場で切る)
    PhoneStage { device: String, operate: bool },
    /// エージェントに入れるもの(版 35 から。下の頼みも、変えたあとの様子を返す)
    Skills,
    /// skill をインストールする。更新も同じ
    SkillsInstall,
    /// これから始めるセッションに、skill を渡さないようにする
    SkillsRemove,
}

/// 本体から流すもの
#[derive(Serialize, Deserialize, Debug, JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ScreenMessage {
    /// 頼み `id` への答え
    Reply(Reply),
    /// 一覧の全体(`subscribe` のあと、変わるたびに)。差分ではないので、取りこぼしても次の1つで揃う
    Snapshot(Snapshot),
}

#[derive(Serialize, Deserialize, Debug, Default, JsonSchema)]
pub struct Reply {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// できたが、人に伝えること(API の 37 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// describe の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub describe: Option<Describe>,
    /// start の答え:立てたセッションの ID
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// start の答え:付けた役
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// start と set_role の答え:メインエージェントを付けたときに、メインエージェントから外れたセッション
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unassigned: Option<String>,
    /// peek の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notices: Option<Vec<Notice>>,
    /// recent の答え(新しいものから)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recent: Option<Vec<RecentNotice>>,
    /// board の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<Box<Board>>,
    /// monitor の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<Box<crate::monitor::Monitor>>,
    /// unread・unread_read・unread_back の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread: Option<Box<crate::since::Unread>>,
    /// task の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<Box<crate::page::TaskPage>>,
    /// task_file の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// phone と、スマホの口を変える頼みの答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<Box<crate::phone::PhoneView>>,
    /// skills と、入れる・外す頼みの答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<Box<crate::skills_view::SkillsView>>,
}

/// チケットと routine の一覧
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct Board {
    /// 済んでいないもの(未着手は人が並べた順、ほかは優先度の高いもの、古いものから)と、最近終わったもの(新しいものから)
    pub tickets: Vec<TicketView>,
    pub routines: Vec<RoutineCard>,
    /// 終わったタスク(立てたのが新しいものから)
    #[serde(default)]
    pub closed_tasks: Vec<TaskRef>,
    /// チケットを書く先に選べるリポジトリ(最近使ったものから)
    pub repos: Vec<String>,
    /// チケット無しで始めたタスク。終わっていないものと、最近終わったもの(新しいものから。版 17 から)
    #[serde(default)]
    pub loose: Vec<LooseTask>,
}

/// チケット無しで始めたタスク
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct LooseTask {
    pub id: String,
    pub title: String,
    pub closed: bool,
    /// 立てた(終わったものなら、終わった)時刻
    pub moved_ms: u64,
    pub prs: Vec<PrView>,
    pub steps: Vec<StepView>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct TaskRef {
    pub id: String,
    pub title: String,
}

/// 人に見せるチケット。書いた人とタスクリードは、セッションの ID でなく、役と仕事の題で示す
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct TicketView {
    pub id: String,
    pub title: String,
    /// 短い名前(まだ付いていなければ無し。版 26 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub repo: String,
    pub priority: Priority,
    pub state: State,
    /// 書いたのは誰か
    pub by: String,
    /// 書いたときに添えた、着手してよいという人の言葉(版 19 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// 担当するタスクと、その題
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_title: Option<String>,
    /// 先に済ませるもののうち、残っているものの題
    pub waiting: Vec<String>,
    pub created_ms: u64,
    /// 今の状態になった時刻
    pub moved_ms: u64,
    /// 担当するタスクが受けたチケットは、これだけ(版 17 から)。タスクの PR・工程・質問・報告のうち、どのチケットのものか
    /// 書いてないものも、このチケットのものと言える
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sole: bool,
    /// あとはマージを待つだけ:このチケットの PR を最後まで出してあり、CI かマージを待っている(CI が落ちた・下書き・ぶつかっているものは除く。版 22 から)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merge_wait: bool,
    /// タスクリードがいるあいだの、このチケットの PR と工程の並び(分からなければ空。版 17 から)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<PrView>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<StepView>,
    /// 状態を変えた記録(古いものから。版 17 から)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moves: Vec<MoveView>,
}

/// チケットの状態を変えた記録
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct MoveView {
    pub state: State,
    /// 変えたのは誰か
    pub by: String,
    /// 渡した先のタスクの題(そのときのもの。あとで渡し直しても変わらない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// 渡す先を選んだ理由など
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// 添えた人の言葉(版 19 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    pub at_ms: u64,
}

/// 人に見せる routine
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct RoutineCard {
    pub name: String,
    pub on: bool,
    /// 頼む中身(読めなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Config>,
    /// 「毎週土 10:00」のような、いつ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<String>,
    /// その時刻に確かめる条件(「週の枠が余りそうなときだけ」など)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// 設定を読めない理由
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 次に書く時刻(オンのときだけ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_ms: Option<u64>,
    /// 本体がオフに戻した理由
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_why: Option<String>,
    /// 前の回
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<RoutineRun>,
    /// 最後の回を飛ばしたなら、その時刻と理由
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<Skipped>,
}

/// routine の回の結果
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct RoutineRun {
    pub at_ms: u64,
    /// 書いたチケットの状態
    pub state: State,
    pub moved_ms: u64,
    /// その仕事でマージした PR。動いていたタスクに続けて頼んだものは、前の仕事の PR と見分けられないので無し
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged: Option<Vec<MergedPr>>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct MergedPr {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// 一覧に添える、チケットと routine の様子
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, JsonSchema)]
pub struct BoardMark {
    /// 人が選ぶのを待っている候補の数
    pub candidates: u32,
    /// `board` の中身が変わると変わる印
    pub stamp: u32,
}

/// 人に見せる知らせ。送り手が一覧から外れたあとも誰からかが分かるように、本体の記録から添える
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct RecentNotice {
    #[serde(flatten)]
    pub notice: Notice,
    /// 宛て先が読んだ(中身を渡し終えたものも)
    pub read: bool,
    /// 送り手の役(終わって外れたなら、外れた役)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    /// 送り手の作業フォルダ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// 送り手のタスクと、その題(終わったタスクも)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl Reply {
    pub fn err(id: u64, e: impl std::fmt::Display) -> Self {
        Reply { id, ok: false, error: Some(e.to_string()), ..Default::default() }
    }
}

#[derive(Serialize, Deserialize, Debug, JsonSchema)]
pub struct Describe {
    /// 本体の口の版
    pub revision: u32,
    /// 受け付ける最も古い版
    pub min_revision: u32,
    /// この口の JSON Schema(`schema/screen.json` と同じもの)
    pub schema: serde_json::Value,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct Snapshot {
    /// 本体が立てた・届け出られたセッション(`garenne sessions --json` と同じ形。知らせの数は `status` に)
    pub sessions: Vec<SessionView>,
    /// 答えを待っていること(タスクのものと、エージェントが聞いたもの)
    pub asks: Vec<crate::ask::Ask>,
    /// 開いているタスクと、終わったがセッションが一覧に残っているタスク(古いものから)
    pub tasks: Vec<TaskView>,
    /// 重い処理の列の数(版 9 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<QueueCount>,
    /// チケットと routine の様子(版 10 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub board: Option<BoardMark>,
    /// Claude と Codex の使用量(版 11 から。まだ聞いていないか、CLI が入っていないものは入れない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Vec<crate::usage::AgentUsage>>,
    /// 使用量の枠ごとの、期間の進み具合と終わりの見込み(版 23 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paces: Option<Vec<crate::pace::UsagePace>>,
    /// いまスマホから操作しているもの(版 28 から。無ければ付けない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operating: Option<Vec<OperatingView>>,
}

/// スマホからの操作1つ
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct OperatingView {
    /// 端末の ID(`phone_stage` で下げると、その場で切れる)
    pub device: String,
    /// 端末の名前
    pub name: String,
    pub since_ms: u64,
    /// 開いているターミナルのセッション(まだ開いていなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// そのセッションの呼び名(例:「看板の速さ」のタスクリード)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<String>,
}

/// 重い処理の列で、動いているものと待っているものの数(中身は `garenne queue` で見る)
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, JsonSchema)]
pub struct QueueCount {
    pub running: u32,
    pub waiting: u32,
}

/// タスクの、どのセッションが何をしているかを見せるための姿
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct TaskView {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// タスクリードも含めた、タスクのセッション
    pub sessions: Vec<String>,
    /// もう終わった
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// 進めているワークフロー
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<FlowView>,
    /// 出す予定の PR(予定が無ければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prs: Option<PrsView>,
    /// どのリポジトリの仕事か(名前だけ。版 39 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// いま受け持っているチケットの題(版 39 から)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tickets: Vec<String>,
    /// 人が中断した(版 39 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<PausedView>,
    /// 記録が変わると変わる印(版 13 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<u32>,
}

/// タスクの中断
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct PausedView {
    pub at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 出す予定の PR の進み具合(取りやめたものと、置き換えたものは数えない)
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct PrsView {
    pub total: u32,
    pub merged: u32,
    /// いま開いている PR の題
    pub open: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct FlowView {
    pub name: String,
    /// 今の段
    pub step: String,
    pub state: FlowState,
    /// 段の並び(始めから終わりまで)。定義を読めなければ空
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<StepView>,
    /// 関門で待っているもの(「〜を待っている」と見せる)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    /// 今の段に来たのが何回目か(後ろの段で落ちて戻ると増える)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visit: Option<u32>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct StepView {
    pub id: String,
    /// 人に見せる名前
    pub name: String,
    pub state: StepState,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    /// 通った
    Passed,
    /// 流さずに通した
    Skipped,
    /// 通っていないが、人がこのまま進めると決めた
    Waived,
    /// 今の段
    Current,
    /// これから(前に流したことがあっても、戻ったあとはこれ)
    Later,
}

/// 段の並びと、それぞれの様子
pub fn steps(f: &crate::flow::Flow) -> Vec<StepView> {
    use crate::flow::{FlowStatus, RunResult};
    let Ok(wf) = crate::workflow::parse(&f.def) else { return Vec::new() };
    let done = matches!(f.status, FlowStatus::Done { .. });
    let now = if done { Some(wf.steps.len()) } else { wf.steps.iter().position(|s| s.id == f.at) };
    let state = |i: usize, id: &str| match now {
        Some(n) if i == n => StepState::Current,
        // 前の段は、いちばん新しい結果で見る
        Some(n) if i < n => match f.runs.iter().rev().find(|r| r.step == id).and_then(|r| r.result) {
            Some(RunResult::Passed) => StepState::Passed,
            Some(RunResult::Skipped) => StepState::Skipped,
            Some(RunResult::Waived) => StepState::Waived,
            _ => StepState::Later,
        },
        _ => StepState::Later,
    };
    let view = |(i, s): (usize, crate::workflow::Step)| StepView {
        state: state(i, &s.id),
        name: {
            let last = f.runs.iter().rev().find(|r| r.step == s.id);
            // 飛ばしたのでなく、あとで GitHub の結果を見る(前の版の画面でも分かるように、名前に添える)
            s.label.unwrap_or_else(|| s.id.clone()) + last.map_or("", |r| r.on_ci_mark())
        },
        id: s.id,
    };
    wf.steps.into_iter().enumerate().map(view).collect()
}

/// 今の段に来たのが何回目か。続けて流した分(途中で止まった・その場でやり直した)は1回と数える
fn visit(f: &crate::flow::Flow) -> u32 {
    let mut n = 0;
    let mut before = None;
    // まだ流していない今の段も、来た回に数える
    for step in f.runs.iter().map(|r| &r.step).chain([&f.at]) {
        if *step == f.at && before != Some(step) {
            n += 1;
        }
        before = Some(step);
    }
    n
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FlowState {
    /// これから始める
    Ready,
    /// エージェントが段を終えるのを待っている
    Agent,
    /// 本体がコマンドかレビューを流している
    Command,
    /// レビューの指摘の、採用か却下を待っている
    Judging,
    /// 止まって、答えを待っている
    Asking,
}

/// 中身が同じなら同じになる印
pub fn stamp(v: &impl Serialize) -> u32 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    serde_json::to_string(v).unwrap_or_default().hash(&mut h);
    h.finish() as u32
}

impl TaskView {
    pub fn of(t: &crate::task::TaskRec) -> Self {
        use crate::flow::FlowStatus;
        let flow = t.flow.as_ref().filter(|_| !t.closed).and_then(|f| {
            let state = match &f.status {
                FlowStatus::Ready => FlowState::Ready,
                FlowStatus::Running { .. } if f.agent().is_some() => FlowState::Agent,
                FlowStatus::Running { .. } => FlowState::Command,
                FlowStatus::Judging { .. } => FlowState::Judging,
                FlowStatus::Asking { .. } => FlowState::Asking,
                FlowStatus::Done { .. } | FlowStatus::Stopped => return None,
            };
            Some(FlowView {
                name: f.name.clone(),
                step: f.at.clone(),
                state,
                steps: steps(f),
                waiting: match state {
                    FlowState::Asking => t.quiet(&crate::ask::flow_id(&t.id, f.asked)),
                    _ => f.waits_on().map(Into::into),
                },
                visit: Some(visit(f)),
            })
        });
        use crate::task::PrState;
        let count = |s: PrState| t.prs.iter().filter(|p| p.state == s).count() as u32;
        let total = t.prs.len() as u32 - count(PrState::Cancelled) - count(PrState::Superseded);
        let prs = (total > 0).then(|| PrsView {
            total,
            merged: count(PrState::Merged),
            open: t.prs.iter().filter(|p| p.state == PrState::Open).map(|p| p.title.clone()).collect(),
        });
        TaskView {
            id: t.id.clone(),
            title: t.title.clone(),
            parent: t.parent.clone(),
            lead: t.lead.clone(),
            sessions: t.sessions.clone(),
            closed: t.closed,
            flow,
            prs,
            repo: std::path::Path::new(&t.repo).file_name().and_then(|n| Some(n.to_str()?.to_string())),
            tickets: Vec::new(),
            paused: t.paused.as_ref().map(|p| PausedView { at_ms: p.at_ms, reason: p.reason.clone() }),
            stamp: Some(stamp(t)),
        }
    }
}

/// Schema の根。画面からの頼みと、本体から流すものの両方を持つ(どちらの向きの型も、ここから作れるように)
#[derive(JsonSchema)]
#[schemars(title = "garenne の画面用の口")]
#[allow(dead_code)]
struct ScreenProtocol {
    request: ScreenRequest,
    message: ScreenMessage,
}

/// この口の JSON Schema
pub fn schema() -> serde_json::Value {
    crate::records::without_record_only(schemars::schema_for!(ScreenProtocol).to_value())
}

#[cfg(test)]
pub(crate) mod swift;

/// 書き出したものが、リポジトリのファイルと同じか(型を変えて書き出し忘れたら落ちる)。
/// `GARENNE_WRITE_SCHEMA=1` で流すと書き出す
#[cfg(test)]
pub(crate) fn check_file(rel: &str, want: &str) {
    let path = format!("{}/../../{rel}", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("GARENNE_WRITE_SCHEMA").is_some() {
        std::fs::write(&path, want).unwrap();
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(have == want, "{rel} が型と合わない。GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema で書き出し直す");
}

#[cfg(test)]
mod tests {
    use super::StepState::{self, Current, Later, Passed, Skipped, Waived};
    use super::check_file;
    use crate::flow::{Flow, FlowEvent, Next, RunResult, apply};

    /// 工程の並びの様子と、何回目か。戻ったら、先の段の前の結果は見せない
    #[test]
    fn flow_steps_show_where_it_is() {
        let def = "description = \"x\"\n\
            [[step]]\nid = \"impl\"\nlabel = \"実装\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
            [[step]]\nid = \"test\"\nkind = \"script\"\nrun = [\"make\"]\non_fail = \"impl\"\n\
            [[step]]\nid = \"last\"\nkind = \"script\"\nrun = [\"true\"]\non_fail = \"impl\"\n";
        let mut flow: Option<Flow> = None;
        apply(
            &mut flow,
            1,
            FlowEvent::Started {
                name: "x".into(),
                def: def.into(),
                first: "impl".into(),
                ticket: None,
                named: false,
                work: None,
            },
        );
        let seen = |f: &Option<Flow>| {
            let f = f.as_ref().unwrap();
            (super::steps(f).iter().map(|s| s.state).collect::<Vec<StepState>>(), super::visit(f))
        };
        let end = |f: &mut Option<Flow>, result, to: &str| {
            let n = f.as_ref().unwrap().next_run();
            let next = Next::Step { step: to.into() };
            apply(f, 1, FlowEvent::Passed { n, result, head: "h".into(), note: None, next });
        };
        assert_eq!(super::steps(flow.as_ref().unwrap())[0].name, "実装");
        assert_eq!(super::steps(flow.as_ref().unwrap())[1].name, "test");
        assert_eq!(seen(&flow), (vec![Current, Later, Later], 1));
        end(&mut flow, RunResult::Passed, "test");
        end(&mut flow, RunResult::Skipped, "last");
        assert_eq!(seen(&flow), (vec![Passed, Skipped, Current], 1));
        // 動かしているあいだも、来た回は同じ
        apply(&mut flow, 1, FlowEvent::Run { n: 3, head: "h".into(), to: None });
        assert_eq!(seen(&flow), (vec![Passed, Skipped, Current], 1));
        end(&mut flow, RunResult::Failed, "impl");
        assert_eq!(seen(&flow), (vec![Current, Later, Later], 2));
        end(&mut flow, RunResult::Passed, "test");
        end(&mut flow, RunResult::Waived, "last");
        assert_eq!(seen(&flow), (vec![Passed, Waived, Current], 2));
    }

    /// Schema(`schema/screen.json`)
    #[test]
    fn schema_file_is_up_to_date() {
        check_file("schema/screen.json", &(serde_json::to_string_pretty(&super::schema()).unwrap() + "\n"));
    }

    /// 画面の Swift の型(Schema から書き出す)
    #[test]
    fn schema_swift_types_are_up_to_date() {
        check_file(
            "app/Sources/Garenne/ScreenProtocol.swift",
            &super::swift::generate(&super::schema(), "schema/screen.json", Some(super::REVISION)),
        );
    }

    /// 説明を除いた Schema のハッシュ(説明を直しただけでは、版を上げなくてよいように)
    fn shape_hash() -> String {
        use sha2::{Digest, Sha256};
        fn strip(v: &mut serde_json::Value) {
            match v {
                serde_json::Value::Object(m) => {
                    // 値が文字列のものだけが説明(`description` という名前の項目なら、値は Schema)
                    if m.get("description").is_some_and(|d| d.is_string()) {
                        m.remove("description");
                    }
                    m.values_mut().for_each(strip);
                }
                serde_json::Value::Array(a) => a.iter_mut().for_each(strip),
                _ => {}
            }
        }
        let mut v = serde_json::to_value(super::schema()).unwrap();
        strip(&mut v);
        let digest = Sha256::digest(serde_json::to_vec(&v).unwrap());
        digest.iter().take(8).map(|b| format!("{b:02x}")).collect()
    }

    /// 版ごとのハッシュ(`#` の行は飛ばす)。同じ版が2つあるか、並びが小さい順でなければ、わけを返す
    fn revisions(text: &str) -> Result<Vec<(u32, String)>, String> {
        let mut out: Vec<(u32, String)> = Vec::new();
        for l in text.lines().filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let got = l.split_once(' ').and_then(|(n, h)| Some((n.parse().ok()?, h.to_string())));
            let (n, h) = got.ok_or(format!("読めない行: {l}"))?;
            if out.last().is_some_and(|(last, _)| *last >= n) {
                return Err(format!("版 {n} が重なっているか、並びが違う。あとからの枝の版を、次の番号に上げる"));
            }
            out.push((n, h));
        }
        Ok(out)
    }

    const REVISIONS: &str = "schema/revisions.txt";

    /// 口の形を変えたのに版を上げていないか、ほかの枝と同じ番号にしたら落ちる。
    ///
    /// Nix の組み立ての中からは main を読めないので、版ごとのハッシュを1行ずつ並べたファイルを置く。2つの枝が同じ番号を
    /// 足すと、このファイルの同じ所がぶつかる。手元のリポジトリの中で流すときは、`origin/main` の行とも比べる
    #[test]
    fn schema_revision_is_not_reused() {
        let root = format!("{}/../..", env!("CARGO_MANIFEST_DIR"));
        let path = format!("{root}/{REVISIONS}");
        let (rev, hash) = (super::REVISION, shape_hash());
        // git が無い・リポジトリの外(Nix の中)・main にまだ無いときは、比べない
        let main = std::process::Command::new("git")
            .args(["-C", &root, "show", &format!("origin/main:{REVISIONS}")])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| revisions(&String::from_utf8_lossy(&o.stdout)).unwrap());
        for (n, h) in main.iter().flatten() {
            assert!(
                *n != rev || *h == hash,
                "口の形が main と違うのに、版が main と同じ {rev}。REVISION を上げてから、書き出し直す"
            );
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let mut have = revisions(&text).unwrap();
        if std::env::var_os("GARENNE_WRITE_SCHEMA").is_some() && have.last() != Some(&(rev, hash.clone())) {
            // 今ある行は書き換えない(元の枝から積んだ枝が、元の枝の版の形を黙って変えると、git ではぶつからないので)
            assert!(
                have.last().is_none_or(|(n, _)| *n < rev),
                "{REVISIONS} に版 {rev} の行がもうある。REVISION を次の番号に上げてから流す(この枝だけで足した行なら、\
                 その行を消してから流してもよい)"
            );
            have.push((rev, hash.clone()));
            let head = text.lines().filter(|l| l.starts_with('#')).map(str::to_string);
            let all: Vec<String> = head.chain(have.iter().map(|(n, h)| format!("{n} {h}"))).collect();
            std::fs::write(&path, all.join("\n") + "\n").unwrap();
        }
        assert!(
            have.last() == Some(&(rev, hash.clone())),
            "{REVISIONS} の最後の行が、いまの口({rev} {hash})と違う。形を変えたなら REVISION を上げ、\
             GARENNE_WRITE_SCHEMA=1 cargo test -p garenne schema で書き出し直す"
        );
    }

    #[test]
    fn schema_revisions_refuse_the_same_number_twice() {
        assert_eq!(revisions("# 説明\n16 a\n17 b\n").unwrap(), [(16, "a".into()), (17, "b".into())]);
        assert!(revisions("16 a\n17 b\n17 c\n").unwrap_err().contains("重なって"));
        assert!(revisions("17 b\n16 a\n").is_err());
        assert!(revisions("<<<<<<< HEAD\n").is_err());
    }
}

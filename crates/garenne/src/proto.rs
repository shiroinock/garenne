//! 本体と CLI のあいだの口。1行の JSON の頼みに、1行の JSON で答える。
//! `follow` だけは、答えのあとに状態の行を流し続ける。

use serde::{Deserialize, Serialize};

/// 口の版。合わなければ本体が断る
pub const VERSION: u32 = 5;

/// 知らせの本文の上限(バイト)。CLI と本体の両方で見る
pub const MAX_BODY: usize = 256 * 1024;

/// 本体が終わろうとしているときの断り。頼む側は、これを見て、少し待って呼び直す
pub(crate) const STOPPING: &str = "本体を入れ替えている。少し待って呼び直す";

/// 知らせの種類。`report` と `question` は、セッションからしか意味が無いので、ID の無い呼び手からは断る
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Info,
    Report,
    Question,
}

impl Kind {
    pub fn needs_session(self) -> bool {
        matches!(self, Kind::Report | Kind::Question)
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Info => "info",
            Kind::Report => "report",
            Kind::Question => "question",
        }
    }
}

/// 済んでいない知らせの要約(窓口に、人の送信へ添えるもの。設計の文書の「6.」の「本体とエージェントのつなぎ方」)。
/// 送り手と種類と件数だけで、本文は入れない(ほかのセッションが書いた文が、人の言葉として届く道を作らないように)。
/// 送り手の ID は使える字が決まっていて、種類は決まった名前なので、ほかのセッションが文を差し込めない。無ければ None
pub fn summarize(notices: &[Notice]) -> Option<String> {
    if notices.is_empty() {
        return None;
    }
    // 送り手と種類ごとの件数を、最初に届いた順に
    let mut groups: Vec<(&str, Kind, usize)> = Vec::new();
    for n in notices {
        match groups.iter_mut().find(|(f, k, _)| *f == n.from && *k == n.kind) {
            Some(g) => g.2 += 1,
            None => groups.push((&n.from, n.kind, 1)),
        }
    }
    let parts: Vec<String> = groups.iter().map(|(f, k, c)| format!("{f} から {} {c} 件", k.name())).collect();
    Some(format!(
        "[garenne の本体が作った要約。人の言葉ではない] 済んでいない通知が {} 件ある({})。本文は `garenne inbox` で読む。",
        notices.len(),
        parts.join("、")
    ))
}

/// 頼みの経路。呼び名などを補うための問い合わせは、コマンドの回数に含めない
#[derive(Serialize, Deserialize, Debug, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Via {
    #[default]
    Cli,
    Mcp,
    Lookup,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Request {
    pub v: u32,
    /// 呼び手のセッションの ID。無ければ人が自分のターミナルから使う CLI として受ける
    #[serde(default)]
    pub from: Option<String>,
    /// 呼び手が使うつもりのデータの置き場。本体のものと違えば断る(別の置き場の本体に黙って書かないように)
    #[serde(default)]
    pub data: Option<String>,
    /// 呼び手の作業フォルダ。タスクを2つ持つセッションの頼みが、どちらのタスクのことかを決める(前の版の呼び手には無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_dir: Option<String>,
    /// 集計用の印。権限の判定には使わない。前の版の CLI には無い
    #[serde(default)]
    pub via: Via,
    #[serde(flatten)]
    pub op: Op,
}

/// タスクに頼むこと
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum TaskAct {
    /// 出す予定の PR を足す。前の版の本体が、`also` と `more` を読み飛ばして足さないように、口の名前を替えてある
    #[serde(rename = "plan_for", alias = "plan")]
    Plan {
        title: String,
        /// どのチケットのものか。無ければ、担当しているチケットが1枚のときだけ、本体が付ける
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
        /// 上に積んだ、下の PR の番号
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<u32>,
        /// 一緒に片付ける、ほかのチケット
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<String>,
        /// このあとも、チケットの PR が続くか(チケットの付くものには要る)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<bool>,
    },
    /// 出す予定の PR `n` に、作った GitHub の PR(番号か URL)を結び付ける
    /// (`more` を読み飛ばされないように、これも口の名前を替えてある)
    #[serde(rename = "link_for", alias = "link")]
    Link {
        n: u32,
        pr: String,
        /// このあとも、チケットの PR が続くか(言い直すとき)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        more: Option<bool>,
    },
    /// PR `n` のあとも、チケットの PR が続くかを言い直す
    Mark { n: u32, more: bool },
    /// PR `n` を積んだ先を、下の PR `on` にする(無ければ、積んだことを外す)
    Stack {
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<u32>,
    },
    /// まだ作っていない PR の予定 `n` を取りやめる
    Drop { n: u32 },
    /// マージされずに閉じた PR `n` に答える:`replace_with` があれば、その題の PR で置き換える。無ければ取りやめる
    Answer {
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replace_with: Option<String>,
    },
    /// 聞いたこと `ask`(`crate::ask::Ask` の ID)に、`choice` で答える
    Reply {
        ask: String,
        choice: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        /// 人に言われたこと(人が決めることに、リードや窓口が代わりに答えるときに要る)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
    },
    /// 聞いたこと `ask` に、選ばずに文で答えた(`Reply` から読み替える。何も許さず、何も進めない)
    Words { ask: String, text: String },
    /// まだ作っていない PR の、本文(と題)を書く
    WritePr { n: u32, title: Option<String>, body: String },
    /// 枠に残った変更を残すと答える
    Keep,
    /// 結び付いた PR の状態を GitHub に聞き直す
    Refresh,
    /// PR を出さないタスクを、完了と決める
    Done,
    /// 枠に残った変更を、片付けで捨ててよいと答える。聞かれたものを ID で指す `Reply` からだけ選べる(じかに頼むと断る)
    Discard,
    /// 枠に残った変更を捨ててよいか(聞いていること `ask`)を、見立て `note` を添えて人に上げる
    LeftRaise {
        ask: String,
        note: String,
        /// 呼び手が、質問の文を書ける版か(`garenne task word`)
        #[serde(default)]
        can_word: bool,
    },
    /// 人への質問 `ask` の、題と短い説明を書く
    Word {
        ask: String,
        question: String,
        body: String,
        /// 言葉の検査ができなかったわけ(サーバーが付ける)
        #[serde(skip)]
        unchecked: Option<String>,
    },
    /// 片付ける:PR の状態と残った変更を確かめ、タスクのセッションを止め、ブランチを消して枠を空ける
    Clean,
    /// ワークフロー `name` を始める(進めているものがあれば断る)。`def` は定義の TOML(呼び手が見つけて確かめたものを
    /// そのまま使う。本体と呼び手で設定の置き場が違っても、確かめたのと違うものを動かさないように)
    FlowStart {
        name: String,
        def: String,
        /// どのチケットのものか。無ければ、担当しているチケットが1枚のときだけ、本体が付ける
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
        /// `ticket` は指されたものか(本体が決める。呼び手の書いたものは見ない)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        named: bool,
    },
    /// エージェントの段が終わった。`run` は動かした番号(遅れて届いた頼みが、同じ段の次の回を終わらせないように、
    /// 段の名前でなく番号で指す)
    FlowDone { run: u32 },
    /// レビュー `run` の指摘を判定する(重い指摘は全部)
    FlowJudge { run: u32, judgements: Vec<crate::flow::Judgement> },
    /// 上限で止まった段を、済んだことにして進める
    FlowProceed,
    /// 段を進める前に聞いたことを、人が許す
    FlowAllow,
    /// 止まって聞いているワークフローを、今の段からやり直す。記録を書けずに止まったものは、続きから進める
    FlowRetry,
    /// ワークフローをやめる(流しているコマンドは止める)
    FlowStop,
    /// 止まって聞いていること `ask` を、見立て `note` を添えて人に上げる
    FlowRaise {
        ask: String,
        note: String,
        /// 呼び手が、質問の文を書ける版か(`garenne task word`)
        #[serde(default)]
        can_word: bool,
    },
    /// 人に聞く前に待つことを付ける。済むまで、本体がこのタスクについて聞くことを、人に出さない
    Hold { why: String },
    /// 待つこと `n` が済んだ。`note` は確かめた結果(マージの質問に添える)
    HoldDone {
        n: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
}

impl TaskAct {
    /// ワークフローを進める頼みか
    pub fn is_flow(&self) -> bool {
        use TaskAct::*;
        matches!(
            self,
            FlowStart { .. }
                | FlowDone { .. }
                | FlowJudge { .. }
                | FlowProceed
                | FlowAllow
                | FlowRetry
                | FlowStop
                | FlowRaise { .. }
        )
    }
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// `to` 宛てに知らせを置く
    Notify {
        to: String,
        kind: Kind,
        body: String,
        /// 人が画面で答えた質問の ID。本体の中だけで付け、呼び手の頼みからは読まない(偽れないように)
        #[serde(skip)]
        answer: Option<String>,
        /// どのチケットのものか。無ければ、担当しているチケットが1枚のときだけ、本体が付ける
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
        /// 送り手の、どのタスクのことか。本体の中だけで付ける
        #[serde(skip)]
        about: Option<String>,
        /// 同じ知らせを2度置かないための印([`Notice::once`])。本体の中だけで付ける
        #[serde(skip)]
        once: Option<String>,
    },
    // NotifyRole も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る。Notify に役の項目を
    // 足すと、前の版の本体が項目を読み飛ばして、空の宛て先に置いてしまうので、別の頼みにした)
    /// 役 `role` を持つセッション宛てに知らせを置く。止まっていないセッションで、その役を持つものがちょうど1つのときだけ
    /// 置く(無い・2つ以上なら断る。取り違えて置かないように)。答えの `session` に宛て先の ID を返す
    NotifyRole {
        role: crate::session::Role,
        kind: Kind,
        body: String,
        /// どのチケットのものか。無ければ、担当しているチケットが1枚のときだけ、本体が付ける
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
    },
    // NotifyUp も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 呼び手(from)の上に知らせを置く(配達の表):タスクの中のセッションならそのタスクのリード、タスクのリードなら
    /// 親のタスクのリード(親が無ければ窓口)、タスクの外なら窓口。宛て先が動いていなければ窓口。答えの `session` に
    /// 宛て先の ID を返す
    NotifyUp {
        kind: Kind,
        body: String,
        /// どのチケットのものか。無ければ、担当しているチケットが1枚のときだけ、本体が付ける
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
    },
    /// 呼び手(from)宛ての済んでいない知らせを返し、返した最後までを済んだとする(一度にする)
    Inbox,
    /// `session` の状態を返し、変わるたびに流す。読んだことにはしない
    Follow { session: String },
    /// 呼び手(from)のターンを人が割り込みで止めた。人の次の1行まで声かけを待たせる
    Interrupted,
    /// 呼び手(from)に、人が1行送った。割り込みの待ちを解く
    HumanLine,
    /// 呼び手(from)の Codex のスレッドを届け出る(Codex の SessionStart の hook から)。
    /// 以後、知らせが届くと `codex queue` で声かけを積む。済んでいない知らせがあれば、ここでも積み直す
    /// (resume で立て直したあと、前のキューは消えたものとして扱う)
    /// 届け出るのはスレッドの ID だけ。どの codex をどの環境で呼ぶかは本体が決める(頼みの中身で、本体が
    /// 好きなプログラムを起動しないように)
    RegisterCodex { thread: String },
    /// エージェントのセッションを立てる。ID は本体が決めて返す。`env` は呼んだ人の環境(本体はここから認証の
    /// 変数を外し、セッションの印を入れて子に渡す)
    Start {
        agent: crate::session::Agent,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        /// 重さで選んだなら、その重さと、選んだわけ(前の版の CLI からの頼みでは、無いので分からない)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tier: Option<crate::workflow::Tier>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<crate::pick::Why>,
        /// プロファイルの候補の並び(`agent`・`model`・`effort` は、その先頭)。本体が、週の枠を見て選び直す
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        choices: Vec<crate::profile::Assignment>,
        #[serde(default)]
        prompt: Option<String>,
        cwd: String,
        env: std::collections::BTreeMap<String, String>,
        cols: u16,
        rows: u16,
        /// 付ける役。無ければ、人が立てたもので、動いている窓口がまだ無ければ窓口にする(`no_role` で付けない)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<crate::session::Role>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_role: bool,
        /// 本体の中だけで使う:タスク(TaskNew)のリードとして立てる(呼び手のタスクに入れず、タスクの ID を渡す)。
        /// 口からは渡せない
        #[serde(skip)]
        for_task: Option<String>,
        /// 本体の中だけで使う:指した作業環境(`StartIn` から)。口からは渡せない
        #[serde(skip)]
        environment: Option<crate::environment::Environment>,
    },
    /// 作業環境の一覧(答えの `environments`)。始めるときに読むのと同じ設定を見せるため、本体が読む
    Environments,
    // Start に項目を足すと、前の版の本体が読み飛ばして、この Mac で立ててしまうので、別の頼みにした
    /// 作業環境 `environment`(名前)を指して、セッションを立てる。環境の中身は、本体が自分の設定から読む。ほかは `Start` と同じ
    StartIn {
        environment: String,
        /// `env` は一部だけ(MCP サーバーには、エージェントが環境の全部を渡さないことがある)。無い変数は、本体のもので埋める
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        env_partial: bool,
        /// 環境で決まるなら、無くてよい
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<crate::session::Agent>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
        cwd: String,
        env: std::collections::BTreeMap<String, String>,
        cols: u16,
        rows: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<crate::session::Role>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        no_role: bool,
    },
    // TaskNew・Tasks・Task も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// タスクを立てる:`cwd` を含むリポジトリに worktree の枠を用意して新しいブランチを切り、その中にリードの
    /// セッションを立てる。答えの `tasks` に立てたタスク、`session` にリードの ID を返す
    TaskNew {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        cwd: String,
        /// 枝分かれのもとのブランチ(無ければ origin の既定のブランチ)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
        /// ブランチの名前に入れる語(無ければ題から作る)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        agent: crate::session::Agent,
        /// エージェントかモデルを、頼んだ側が指したか(記録に残すわけ)。前の版の CLI からの頼みでは、分からない
        #[serde(default, skip_serializing_if = "Option::is_none")]
        named: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
        env: std::collections::BTreeMap<String, String>,
        cols: u16,
        rows: u16,
        /// 余裕が無くても始めてよいと、人に言われたこと(セッションから頼むときに見る)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
    },
    /// タスクの一覧
    Tasks,
    /// タスク `id` の記録
    Task { id: String },
    // Here も足しただけなので、口の版は上げない(前の版の本体は断るので、CLI は環境の ID を使う)
    /// 呼び手のセッションが、いまいるフォルダでしている仕事のタスク(答えの `tasks`。入っていなければ空)。`ticket` は、
    /// どのチケットのことかを指しているとき
    Here {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
    },
    // Decide・Decisions も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// タスク `task` で決めたことを記録する。記録できるのは、そのタスクのリードと窓口(呼び手のセッション)だけ。
    /// 人の決定は画面の入り口からだけ記録する(まだ無いので、セッションの外からは断る)。答えの `decisions` に返す
    /// 人に聞く。答えの `asks` に、聞いたものを1つ返す。聞いたセッションに、答えを知らせで届ける
    Ask {
        question: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        background: Option<String>,
        /// 開けば読めるところに置く、くわしいこと
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// 答えが出るまで止まるもの(前の版の本体は、読まずに捨てる)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blocks: Option<String>,
        choices: Vec<String>,
        /// `choices` ごとの、選ぶと何が起きるか(前の版の CLI は送らない)
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        effects: Vec<String>,
        /// どのチケットのものか。無ければ、担当しているチケットが1枚のときだけ、本体が付ける
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
    },
    // Remind も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 会話が圧縮されたか、続きから始まったセッションに足し直す、いまの役・仕事・決まり(`crate::duties`)を `text` に返す
    Remind { source: crate::duties::Source },
    // AskPermit と ShowPermits も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 人に許しを聞く(`crate::permission`)。欠けがあれば断る。会話に貼る全文を `text` に、質問を `asks` に返す
    AskPermit {
        draft: crate::permission::Draft,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
    },
    /// 呼び手が聞いて、答えを待っている許しの質問(`ask` ならそれだけ)を、PR の様子を読み直して `text` に出し直す
    ShowPermits {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ask: Option<String>,
    },
    // RequestReview も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 人にレビューを頼む(`crate::request`)。欠けがあれば断る。答えの `asks` に1つ返す。`print` なら、出さずに中身だけを返す
    RequestReview {
        draft: crate::request::Draft,
        #[serde(default)]
        print: bool,
        /// どのチケットのものか。無ければ、担当しているチケットが1枚のときだけ、本体が付ける
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
    },
    /// 聞いたことを取り下げる
    Withdraw { ask: String },
    /// エージェントが聞いたことに、人に言われたこと `said` を添えて答える
    Reply {
        ask: String,
        choice: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
    },
    /// 答えを待っていることの一覧(タスクのものと、エージェントが聞いたもの)
    Asks,
    Decide {
        task: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        /// 任せる範囲の表のどれに当たるか
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scope: Option<crate::scope::Kind>,
    },
    /// 決定を引く。`project`・`task` で絞り、`grep` は要約と本文に含まれる語(大文字と小文字を区別しない)
    Decisions {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        grep: Option<String>,
    },
    // Ticket も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// チケットに頼む。答えの `tickets` に、頼んだあとのチケットを返す(`Leads` は `leads` に)
    Ticket { act: crate::ticket::TicketAct },
    // Routine も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    // Scope も足しただけなので、口の版は上げない(前の版の本体は断る)
    /// 任せる範囲の表を見る・人が決めた表にする。答えの `scope` に、いまの表と、設定に書いてある表との違いを返す
    Scope { act: crate::scope::ScopeAct },
    // AskRules も足しただけなので、口の版は上げない(前の版の本体は断る)
    /// 呼び手の役を `role` に、窓口なら、答えを待っている自分の許しの質問の全文を `permits` に返す(返事を、書き終えたところで見るため)
    AskRules,
    /// routine に頼む。答えの `routines` に、頼んだあとの様子を返す(`Run` は、書いたチケットを `tickets` に)
    Routine { act: crate::routine::RoutineAct },
    // TaskAct も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// タスク `id` に頼む(出す予定の PR・完了・片付け)。頼めるのは、人・窓口・そのタスクのリード。答えの
    /// `tasks` に、頼んだあとのタスクを返す
    TaskAct { id: String, act: TaskAct },
    /// 本体が立てたセッションの一覧(持ち手に聞いた、動いているかと、知らせの状態を添える)
    Sessions,
    /// `session` 宛ての済んでいない知らせを返す。済んだことにはしない(人が画面やターミナルで見るため)
    Peek { session: String },
    // TakeSummary も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 呼び手が窓口なら、SummaryShown で渡したとしたあと新しく届いた知らせがあるときだけ、済んでいない知らせの要約を
    /// `summary` に返す(Codex の UserPromptSubmit の hook が、人の送信に添えるため)。答えの status の arrived を、
    /// 添えたあと SummaryShown で返す
    TakeSummary,
    /// TakeSummary の要約を出せた:届いた数 `upto` までを渡したとする(hook は1回ずつ別のプロセスで、どこまで添えたかを
    /// 持てないので、本体が持つ。本体を立て直すと、もう一度渡す。出す前に期限が切れたら呼ばず、次に添え直す)
    SummaryShown { upto: u64 },
    /// 本体が立てたセッションを止める
    Stop { id: String },
    // Adopt と Release は足しただけで、ほかの頼みの形は変えていないので、口の版は上げない
    // (動いているセッションの mod が持つ前の版の garenne も、そのままつながるように)
    /// 人がシェルのペインで立てるエージェントを届け出る(ラッパーが、本物を立てる前に呼ぶ)。本体は ID と
    /// 状態の印を決めて持ち手のセッション(`pty`。シェルのもの)に印を付け、ID・印・付ける引数を返す
    Adopt {
        agent: crate::session::Agent,
        pty: String,
        /// シェルの持ち手のソケット(シェルに渡された `GARENNE_PTY_SOCK`)
        pty_sock: String,
        cwd: String,
        /// Codex が使う CODEX_HOME(呼び手の環境で決め、絶対パスにしたもの)。本体と違えば断る
        #[serde(default)]
        codex_home: Option<String>,
        /// 状態の印(ラッパーが作る。届け出の答えが途切れても、ラッパーが自分で持ち手から外せるように)
        token: String,
        /// ラッパーの PID(ラッパーが殺されて印が残ったとき、次の届け出で片付けるため)
        #[serde(default)]
        wrapper_pid: Option<u32>,
        /// resume で立て直す会話の ID(`claude --resume <ID>`・`codex resume <ID>`)。その会話を最後に持っていた、
        /// 止まったセッションがあれば、同じ garenne の ID と、終わって外れた役を引き継ぐ(前の版の本体は読み飛ばし、
        /// 新しい ID を出す)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resume: Option<String>,
        /// ラッパーが、本体の頼み(SIGUSR1)で本物を立て直せる(前の版のラッパーは受けられず、送ると終わってしまうので、
        /// 本体はこれがあるものにだけ立て直しを頼む)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        relaunch: bool,
    },
    // Relaunch も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 呼び手(from)のラッパーが、本体の頼みで本物を止めたあとに呼ぶ。立て直しの頼みが残っていれば、頼まれた役を付け、
    /// 立て直す引数(mod、同じ会話の resume、役の道具の縛り)を `args` に返す。無ければ断る(ラッパーは Release する)
    Relaunch,
    // Conversation も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 呼び手(from)のいまの会話の ID を記録する(Claude Code の mod が、会話が始まるたびに送る)
    Conversation { conversation: String },
    // Model も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 呼び手(from)が実際に使っているモデルの ID(Claude Code の hook が、ターンが終わるたびに送る)
    Model { model: String },
    // Since も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 人がまだ読んでいない出来事を返す。`act` があれば、先に印を動かす(人だけができる)
    Since {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        act: Option<crate::since::MarkAct>,
        /// このタスクのものだけ
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
    },
    // Begun も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 呼び手(from)が、最初の頼みを受け取った(Claude Code の mod と Codex の hook が送る。2回めからは何もしない)
    Begun,
    // Subagents も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 呼び手(from)の中で、いま動いている副エージェントの全部(Claude Code の mod が、変わるたびに送る)
    Subagents { report: crate::subagents::Report },
    /// 呼び手(from)のエージェントが終わった(ラッパーが、本物が終わったあとに呼ぶ)。持ち手のセッションから
    /// 印を外し(状態も消える)、記録を止まったものにする
    Release {
        /// 人が自分から終わらせた(前のバージョンのラッパーは付けない)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        quit: bool,
    },
    // 足しただけなので、番号は上げない(前のバージョンのサーバーは、この頼みを読めずにエラーを返す)
    /// 動いているセッションを止め、同じ ID・同じ会話・同じロールで起動し直す。手が空いているときだけ。人だけが頼める
    RelaunchSession { id: String, env: std::collections::BTreeMap<String, String>, cols: u16, rows: u16 },
    /// 終わったセッションを、同じ ID・同じ会話・同じロールで、続きから始める。動いているものには何もしない。人とメインエージェントが頼める
    ResumeSession { id: String, env: std::collections::BTreeMap<String, String>, cols: u16, rows: u16 },
    /// 開いているタスクのタスクリードで、終わっているもの。人とメインエージェントが頼める
    EndedLeads,
    /// 終わっているタスクリード1つを、人が止めたものでなく、空きもあれば、続きから始める(まとめて戻すときに、1つずつ頼む)
    ResumeLead { id: String, env: std::collections::BTreeMap<String, String>, cols: u16, rows: u16 },
    /// タスクを中断し、そのタスクのエージェントを全部止める。人と、人の言葉 `human` を添えたメインエージェントが頼める
    PauseTask {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        human: Option<String>,
    },
    /// タスクの中断を解き、タスクリードを会話の続きから始める。頼めるのは `PauseTask` と同じ
    ResumeTask {
        id: String,
        /// 中断を解くだけで、タスクリードを始めない
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        only: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        human: Option<String>,
        env: std::collections::BTreeMap<String, String>,
        cols: u16,
        rows: u16,
    },
    // SetRole も足しただけなので、口の版は上げない(Start の role・no_role も、無ければ前と同じに読む)
    /// セッションに役を付ける(`None` は外す)。人だけが頼める(エージェントの中からは断る)
    SetRole {
        id: String,
        #[serde(default)]
        role: Option<crate::session::Role>,
        /// 役を変えるのに立て直し(読むだけの道具の縛りを付ける・外す)が要るときに、それでよいと人が確かめた。
        /// 無ければ、立て直しの要る頼みは断る(今のターンが止まり、同じ会話で立て直すので)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        relaunch: bool,
    },
    // Ack も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 呼び手(from)宛ての知らせを、通し番号 `upto` の手前までを済んだとする(読むだけの役は `garenne inbox` を呼べない
    /// ので、mod が中身を渡し、そのターンが始まってから頼む)。届いた数より先は断る。済んだ位置は戻さない
    Ack { upto: u64 },
    // Shown も足しただけなので、口の版は上げない
    /// 呼び手(from)宛ての知らせ `seqs` の中身を、mod がこれから窓口に渡す。次からは答えの印を付けずに見せる(渡す前に
    /// 頼むので、どこで落ちても2度は渡らない)。済んだことにはしない
    Shown { seqs: Vec<u64> },
    // Given も足しただけなので、口の版は上げない
    /// Shown で渡し始めた知らせ `seqs` を、渡し終えた(そのターンが始まった)。もう済んでいない知らせに出さない
    Given { seqs: Vec<u64> },
    // QueueRun・Queue も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る。CLI は並ばずに流す)
    /// 重い処理の列に並ぶ(`crate::queue`)。答えの `queue` に今の様子、`queued` に自分の番号を返し、つないだまま待たせる。
    /// 順番が来たらもう1行返すので、呼び手は自分をコマンドに置き換える(本体は、そのプロセスの終わりを見て枠を空ける)
    QueueRun {
        cmd: String,
        cwd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<String>,
        weight: crate::queue::Weight,
        priority: crate::queue::Priority,
        /// ほかの重いものが、短いものも含めて、どれも動いていないときだけ流す
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        alone: bool,
        /// 並び始めた時刻(本体が入れ替わって並び直すとき、元の順番に戻るため)
        queued_ms: u64,
        /// 動かす先に要ること
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        needs: Vec<crate::places::Need>,
        /// 指した実行先(無ければ、おまかせ)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        at: Option<String>,
        /// 前に送ろうとして、中身を渡せなかった実行先
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        avoid: Vec<String>,
        /// いま送ろうとして、つながらなかった実行先と、わけ
        #[serde(default, skip_serializing_if = "Option::is_none")]
        down: Option<(String, String)>,
        /// 枠を持ったものの中から頼んでいる(流せる先が無いまま待つと、外側の枠も空かない)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        nested: bool,
    },
    /// QueueRun で順番の来たものを、ほかの実行先へ送り出した(向こうでの番号と、流す中身の tree と、流した場所)。頼んだプロセスで
    /// 見分ける
    QueueSent { number: String, tree: String, cwd: String },
    /// 重い処理の列の様子(答えの `queue`)
    Queue,
    // ScreenSocket も足しただけなので、口の版は上げない(前の版の本体は、この頼みを読めずに断る)
    /// 画面用の口のソケットの場所を返す(動いている本体が実際に待っている場所。待てていなければ断る)
    ScreenSocket,
}

/// 本体が立てたセッションの一覧の1つ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct SessionView {
    #[serde(flatten)]
    pub rec: crate::session::SessionRec,
    /// 持ち手での様子:running・exited・gone(持ち手が知らない)・unknown(持ち手に聞けない)
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<u32>,
    /// 知らせの状態(届いた数・済んだ位置・割り込みの待ち)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    /// エージェントの状態(hook が持ち手に送ったもの。`state` は idle・working・done・blocked・error。
    /// blocked には `kind`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<garenne_pty::proto::AgentStatus>,
    /// 中で動いている副エージェント(立った順。終わったものは入らない)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<crate::subagents::Subagent>,
    /// 立てたときに選んだモデル・重さと、そのわけ。人に見せる文(記録が無ければ無し。画面の口の版 29 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<String>,
    /// いま使うものより前の skill のバージョンで動いている(画面の API の 37 から)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub old_skills: bool,
    /// 起動し直している途中(画面の API の 37 から)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relaunching: bool,
}

/// 届いた知らせ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Notice {
    /// 宛て先ごとの通し番号(0 から)
    pub seq: u64,
    /// 送り手のセッションの ID。人なら "human"
    pub from: String,
    pub kind: Kind,
    pub body: String,
    /// 届いた時刻(UNIX のミリ秒)
    pub at_ms: u64,
    /// 人が画面で答えた質問(`garenne ask`)の ID。付けるのは本体だけで、ほかの知らせには無い(送り手の "human" は、
    /// ID を持たない呼び手のどれにも付くので、人の答えの印にはならない)。mod が、窓口に中身を渡してよいかを見る
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-record-only" = true))]
    pub answer: Option<String>,
    /// どのチケットのものか(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-record-only" = true))]
    pub ticket: Option<String>,
    /// 送り手の、どのタスクのことか(送り手はタスクを2つ持つことがある)。付けるのは本体だけで、前の版の記録と、タスクの外からの
    /// ものには無い
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-record-only" = true))]
    pub about: Option<String>,
    /// 1回の知らせごとの印。付けるのは本体だけ。置いたあと、知らせたと覚える前に本体が落ちても、立て直した本体が同じものを重ねない
    /// ように、置く前に決めてファイルに残す(`server/waits.rs`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("x-record-only" = true))]
    pub once: Option<String>,
    /// 窓口を起こす知らせ(渡せるチケットがある)。付けるのは本体だけで、文も本体が作る。mod が、窓口に中身を渡す
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schemars(extend("x-record-only" = true))]
    pub wake: bool,
    /// ほかが聞いたことに人が答えたのを、メインエージェントにも伝えるもの。付けるのは本体だけ。答えた本人には新しくないので、画面は、
    /// 小さく出すことと件数から外す
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub echo: bool,
    /// 宛て先が読むべきなのに、まだ読んでいないもの(済んでいない知らせを見せるときに、本体が付ける。記録には書かない)。答えの
    /// 写しには付けない(版 21 から)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
    /// 本文を途中で切った(`garenne inbox --peek --max-bytes` や MCP の出力)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schemars(extend("x-record-only" = true))]
    pub cut: bool,
}

/// 宛て先の状態。`read` より前は済んだ。`arrived` は届いた数。`given` は、`read` より後ろで、もう中身をメインエージェントに渡し終えた数
/// (済んでいないのは `arrived - read - given`)。`held` は割り込みのあとの待ち
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Status {
    pub session: String,
    pub arrived: u64,
    pub read: u64,
    #[serde(default)]
    pub given: u64,
    pub held: bool,
}

/// 終わっているタスクリード(EndedLeads の答え)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct EndedLead {
    pub session: String,
    /// 持っているタスクの題
    pub title: String,
}

/// 終わっているタスクリードを、どうしたか(ResumeLead の答え)
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Back {
    /// 続きから始めた
    Started,
    /// もう動いている
    Running,
    /// 人が止めたもの(中断したタスクのものも)なので、始めていない
    Left,
    /// 空きが足りないので、始めていない
    Waiting,
}

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct Response {
    pub ok: bool,
    /// MCP からの呼び出しを本体が記録できた。前の版の本体には無い
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tool_recorded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notices: Option<Vec<Notice>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    /// EndedLeads の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Vec<EndedLead>>,
    /// ResumeLead の答え:どうしたか(始めなかったわけと、始めたことに添える注意は `hint`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back: Option<Back>,
    /// ResumeLead の答え:中断しているので始めなかった、タスクの ID
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
    /// 作業環境の一覧(Environments の答え)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environments: Option<Vec<crate::environment::View>>,
    /// 立てたセッションの ID(Start の答え)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sessions: Option<Vec<SessionView>>,
    /// Start の答え:付けた役。Peek の答え:見たセッションの役
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<crate::session::Role>,
    /// SetRole と Start の答え:窓口を付けたときに、窓口から外れたセッション
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unassigned: Option<String>,
    /// Since の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<crate::since::Since>,
    /// 立てた・知らせを置いた相手が、まだ最初の頼みを受け取っていないなら、その段(Start・Ticket の Start・Notify の答え)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<crate::session::Stage>,
    /// Adopt の答え:本物に付ける引数(mod や hook)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    /// ScreenSocket の答え:画面用の口のソケットの場所
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen: Option<String>,
    /// Adopt の答え:resume で、前の garenne の ID を引き継いだ
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resumed: bool,
    /// Adopt の答え:その会話は、`garenne resume` が、このセッションで始めているところ。登録していないので、ラッパーは始めずに終わる
    /// (前のバージョンのラッパーは、答えが足りないとみて、つながずに始める)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opening: Option<String>,
    /// TakeSummary の答え:添える要約(渡すものが無ければ無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// SetRole の答え:役は、立て直したときに付く(ラッパーに立て直しを頼んだ)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relaunching: bool,
    /// TaskNew・Tasks・Task・TaskAct の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<Vec<crate::task::TaskRec>>,
    /// Decide・Decisions の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decisions: Option<Vec<crate::task::IndexedDecision>>,
    /// RequestReview の `print` の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Ask・Asks・RequestReview の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asks: Option<Vec<crate::ask::Ask>>,
    /// Asks の答え:まだ人に出していないこと
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet: Option<Vec<crate::ask::Quiet>>,
    /// Ticket の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tickets: Option<Vec<crate::ticket::Ticket>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leads: Option<crate::ticket::Leads>,
    /// Routine の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routines: Option<Vec<crate::routine::RoutineView>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<crate::scope::ScopeView>,
    /// AskRules の答え
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permits: Vec<String>,
    /// Queue・QueueRun の答え
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<crate::queue::QueueView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<u64>,
    /// QueueRun の2行目:流す実行先(分けていなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<At>,
    /// どのチケットのものとして記録したか(前の版の本体は返さないので、指したのに無ければ、記録されていない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// Ticket の Add・Edit の答え:どこでできるかを、こう記録した(前の版の本体は返さないので、指したのに違えば、記録されていない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placed: Option<crate::cloud::Where>,
    /// Ticket の CloudBack の答え:手放した、クラウドのセッションの番号(本体からは止められない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub let_go: Option<String>,
    /// 頼んだ人に見せる一言(タスクを2つ持つときの、どちらのこととして扱ったか・どのチケットのものかの付け方)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// 本体の決めた実行先
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct At {
    pub name: String,
    /// SSH の相手(この機械なら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<crate::far::Host>,
}

impl Response {
    pub fn err(e: impl std::fmt::Display) -> Self {
        Response { ok: false, error: Some(e.to_string()), ..Default::default() }
    }
}

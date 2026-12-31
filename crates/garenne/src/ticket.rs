//! この Mac の中だけのチケット(これからやる作業の書き置き)。`<データの置き場>/tickets.jsonl` に出来事を追記し、本体が
//! 立ち上がるときに読み直す。外(GitHub など)には出さない。
//!
//! 未着手は、人が着手してよいと言ったものだけ。人が書いたものは未着手から始まり、ほかは候補で、人が選ぶまで渡せない。

use crate::store::{append_json, now_ms, read_repaired};
use anyhow::{Context, Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const LINE_VERSION: u32 = 1;

/// チケットの ID の頭
const PREFIX: &str = "tk-";

/// 説明の上限(バイト)。渡すときに、知らせやリードの最初のプロンプトに入れるので、知らせの上限より小さくする
pub const MAX_BODY: usize = 64 * 1024;

#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "TicketPriority")]
pub enum Priority {
    High,
    #[default]
    Normal,
    Low,
}

impl Priority {
    pub fn label(self) -> &'static str {
        match self {
            Priority::High => "高",
            Priority::Normal => "中",
            Priority::Low => "低",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "TicketState")]
pub enum State {
    /// 人が着手してよいと言っていない。人が選ぶまで渡せない
    Candidate,
    /// 未着手。人が着手してよいと言ったもの(人が書いた・選んだ・窓口が人の言葉を添えた・人がオンにした routine が書いた)
    Todo,
    /// 渡した
    Assigned,
    /// 済み
    Done,
    /// 取りやめた
    Cancelled,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Candidate => "候補",
            State::Todo => "未着手",
            State::Assigned => "担当あり",
            State::Done => "済み",
            State::Cancelled => "取りやめ",
        }
    }

    pub fn closed(self) -> bool {
        matches!(self, State::Done | State::Cancelled)
    }
}

/// 渡した先
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Assignee {
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// もう動いていたタスクに、続けて頼んだ(このチケットのために立てたタスクでない)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub added: bool,
}

/// 状態を変えた記録
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Move {
    pub to: State,
    /// 変えたセッション(人なら無し。本体なら `garenne:task`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// 人が画面で変えた
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub screen: bool,
    /// 渡す先を選んだ理由など
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// 人に言われたこと
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<Assignee>,
    /// 渡さないうちに、マージ済みの PR を根拠に済みにした
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by_pr: Option<ByPr>,
    /// 済みにした根拠の、このチケットの PR(本体が、マージされたのを見て済みにしたとき)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merged: Vec<String>,
    #[serde(default)]
    pub at_ms: u64,
}

/// 済みにした根拠の PR と、その前の状態(人が戻すときに使う)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct ByPr {
    pub url: String,
    pub was: State,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Ticket {
    pub id: String,
    pub title: String,
    /// 短い名前(12字まで。一覧やリードの呼び名で、題の代わりに見せる)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    /// `short` は、本体が付けた(題を直したら付け直す。人・窓口・リードが書いたものは変えない)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub short_auto: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// 済むと、人にとって何が変わるか(1文。人への質問で、何の作業かを言うのに使う)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    /// 元のチェックアウトの場所
    pub repo: String,
    #[serde(default)]
    pub priority: Priority,
    /// 先に済ませるチケット
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    /// 書いたセッション(人なら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    /// 人が画面で書いた
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub screen: bool,
    /// 書いたときに添えた、着手してよいという人の言葉
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    /// 書いた routine の名前(`by` は本体の印になる)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine: Option<String>,
    /// 週の枠が余りそうなので書いた。余っているエージェント(新しいリードは、これで立てる)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spare: Option<crate::session::Agent>,
    pub state: State,
    #[serde(default)]
    pub created_ms: u64,
    /// 状態を変えた記録(古いものから)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moves: Vec<Move>,
}

/// 短い名前の長さ(文字)
const MAX_SHORT: usize = 12;
/// 短い名前が無いときに、題を切る長さ
const CUT_TITLE: usize = 14;

/// 短い名前として使えるか。前後の空白は、呼び手が落とす
pub fn check_short(s: &str) -> Result<()> {
    let n = s.chars().count();
    if n == 0 || n > MAX_SHORT || s.chars().any(char::is_control) || s.trim() != s {
        bail!("短い名前は、制御文字を含まない 1〜{MAX_SHORT} 文字にする({n} 文字ある)");
    }
    Ok(())
}

/// 題の頭(「:」か「(」の前。長ければ切る)。短い名前がまだ無いときに見せる
pub fn cut_title(title: &str) -> String {
    let title = title.trim();
    // 「garenne: …」「fix: …」「看板:…」のような前置きだけでは、何の仕事か分からない
    let vague = |head: &str| head.is_ascii() || head.chars().count() < 5;
    let head = match title.split_once([':', '：', '(', '（']) {
        Some((head, _)) if !vague(head.trim()) => head.trim(),
        // 前置きのあとの文を使う(「(」なら、題をそのまま)
        Some((head, rest)) if title[head.len()..].starts_with([':', '：']) && !rest.trim().is_empty() => {
            return cut_title(rest);
        }
        _ => title,
    };
    if head.chars().count() <= CUT_TITLE {
        return head.into();
    }
    format!("{}…", head.chars().take(CUT_TITLE - 1).collect::<String>())
}

impl Ticket {
    /// 短い呼び名。まだ無ければ、題の頭
    pub fn label(&self) -> String {
        self.short.clone().unwrap_or_else(|| cut_title(&self.title))
    }

    /// いま渡してある先
    pub fn assignee(&self) -> Option<&Assignee> {
        self.moves.last().filter(|_| self.state == State::Assigned)?.assignee.as_ref()
    }

    /// 時刻 `at` に、タスク `task` の担当だったか
    pub fn held_at(&self, task: &str, at: u64) -> bool {
        let last = self.moves.iter().rfind(|m| m.at_ms <= at);
        last.and_then(|m| m.assignee.as_ref()).is_some_and(|a| a.task == task)
    }

    /// タスク `task` は、このチケットのために立てたものか(あとから足したのでなく)
    pub fn made(&self, task: &str) -> bool {
        self.moves.iter().filter_map(|m| m.assignee.as_ref()).any(|a| a.task == task && !a.added)
    }

    /// 人が着手してよいと言ったことが、記録にあるか。あとで候補に戻していれば、無いとみなす
    pub fn allowed(&self) -> bool {
        let human = |by: &Option<String>, screen, said: &Option<String>| by.is_none() || screen || said.is_some();
        let first = human(&self.by, self.screen, &self.said) || self.routine.is_some();
        self.moves.iter().fold(first, |ok, m| match m.to {
            State::Candidate => false,
            State::Todo | State::Assigned => ok || human(&m.by, m.screen, &m.said),
            State::Done | State::Cancelled => ok,
        })
    }

    /// 人が戻したときの状態。PR を根拠に済みにしたものは、その前の状態(候補か未着手)、ほかは未着手
    pub fn back(&self) -> State {
        let last = self.moves.last().filter(|_| self.state == State::Done);
        last.and_then(|m| m.by_pr.as_ref()).map_or(State::Todo, |p| p.was)
    }
}

/// チケットの PR の様子から分かる、チケットの行き先
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    /// 結び付いた PR が無いか、担当になってからマージされたものが無い
    Nothing,
    /// 片付いていない PR がある(題か URL)
    Open(Vec<String>),
    /// 全部片付いたが、続きがあると言ってある
    More,
    /// 全部片付いたが、最後かどうかを言っていない(前の版で足した予定)
    Unsaid,
    /// 最後の PR まで片付いた(マージされた PR。済んだあとに足した予定を取りやめて、済みに戻すときは空)
    Finished(Vec<String>),
}

/// `prs` はチケットの PR(予定に足した順。置き換えた先は、元の予定のところ)と、いまの担当のタスクのものか、`since` は担当になった時刻。前に渡したときにマージされたものだけでは、済んだとしない
pub fn fate(prs: &[(&crate::task::PlannedPr, bool)], since: u64) -> Fate {
    use crate::task::PrState;
    let name =
        |p: &crate::task::PlannedPr| p.url.clone().unwrap_or_else(|| format!("「{}」(まだ出していない)", p.title));
    let open: Vec<_> = prs.iter().filter(|(p, _)| !p.state.terminal()).map(|(p, _)| name(p)).collect();
    if !open.is_empty() {
        return Fate::Open(open);
    }
    // 前の担当が言った「最後」「続きがある」は、いまの担当には効かない
    let merged = || prs.iter().filter(|(p, mine)| *mine && p.state == PrState::Merged).map(|(p, _)| *p);
    // 置き換えた・取りやめたものは飛ばして、いちばん後の予定で決める
    let more = merged().next_back().and_then(|p| p.more);
    if more == Some(true) {
        return Fate::More;
    }
    if !merged().any(|p| p.settled_ms.is_some_and(|at| at >= since)) {
        return Fate::Nothing;
    }
    match more {
        Some(_) => Fate::Finished(merged().map(|p| name(p)).collect()),
        None => Fate::Unsaid,
    }
}

/// マージを待つだけか:チケットの PR `prs`(予定に足した順)を全部出してあり、最後だと言ってあり、まだ開いているものがある
pub fn only_merges_left(prs: &[&crate::task::PlannedPr]) -> bool {
    use crate::task::PrState;
    let live: Vec<_> = prs.iter().filter(|p| !matches!(p.state, PrState::Superseded | PrState::Cancelled)).collect();
    live.iter().all(|p| matches!(p.state, PrState::Open | PrState::Merged))
        && live.iter().any(|p| p.state == PrState::Open)
        && live.last().is_some_and(|p| p.more == Some(false))
}

/// 窓口を起こしたきっかけ
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Written,
    Picked,
    Edited,
    /// 先に済ませるものが済んだ(取りやめた)
    Unblocked,
    /// リードがチケットを済ませて手が空いたか、タスクが片付いて枠が空いた
    Freed,
    /// 渡せるチケットがあるのに始める余裕が無かったあと、余裕ができた
    Room,
}

impl Cause {
    pub fn label(self) -> &'static str {
        match self {
            Cause::Written => "チケットが書かれた",
            Cause::Picked => "候補が選ばれた",
            Cause::Edited => "チケットが直された",
            Cause::Unblocked => "先に済ませるものが済んだ",
            Cause::Freed => "リードの手か、枠が空いた",
            Cause::Room => "新しいリードを始める余裕ができた",
        }
    }
}

/// 直すこと(無いものは変えない)
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, schemars::JsonSchema)]
pub struct Edit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 空なら消す(本体が付け直す)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<Vec<String>>,
}

/// チケットに頼むこと
#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum TicketAct {
    /// 書く。`cwd` を含むリポジトリのチケットになる
    Add {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        short: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        change: Option<String>,
        cwd: String,
        #[serde(default)]
        priority: Priority,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        after: Vec<String>,
        /// 着手してよいという人の言葉(窓口が添える。無ければ候補になる)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
    },
    List,
    Edit {
        id: String,
        edit: Edit,
    },
    /// 未着手にする:候補を選ぶ、担当を外す、済み・取りやめから戻す(PR を根拠に済みにしたものは、その前の状態に戻す)
    Pick {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
        /// 頼んだ人が見ていた状態。もう変わっていれば断る(無ければ見ない)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<State>,
    },
    /// 未着手のものを候補に戻す(着手してよいと言ったのを、取り消す)
    Unpick {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<State>,
    },
    /// 開いているタスクのリードに、続けて頼む
    Give {
        id: String,
        task: String,
        why: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
    },
    /// 待っているリードが、もう1つのタスクとして自分で始める(前の版の本体は、読めずに断る)
    Take {
        id: String,
        why: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// 新しいタスクを立てて渡す
    Start {
        id: String,
        why: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        base: Option<String>,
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
        env: BTreeMap<String, String>,
        cols: u16,
        rows: u16,
    },
    /// 済んだと伝える。前の版の本体が、根拠を読み飛ばし、PR を見ずに済みにしないように、口の名前を替えてある
    #[serde(rename = "finish", alias = "done")]
    Done {
        id: String,
        /// 何を根拠に済んだとするか(セッションが頼むときは要る)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        /// 片付いていない PR があっても済みにする(人だけ)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        anyway: bool,
    },
    /// まだ渡していないチケットを、マージ済みの PR を根拠に済みにする(人の言葉は要らない)。`Done` に項目を足すと、前の版の
    /// 本体が根拠を読み飛ばして済みにするので、分けてある
    DoneByPr {
        id: String,
        /// PR の URL
        pr: String,
    },
    Cancel {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        said: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<State>,
    },
    /// 未着手のものを、人がこの順に並べ替える(いま見えている順の全部を渡す)
    Order {
        ids: Vec<String>,
    },
    /// 渡す先を決める材料
    Leads,
}

/// 渡す先を決める材料
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Leads {
    /// 作業中のリードの上限と、いま動いている数(待っているだけのものも入る)
    pub max: u32,
    pub running: u32,
    pub tasks: Vec<LeadView>,
    /// いま渡せるチケット(人が並べ替えた順。並べていないものは、その後ろに、優先度の高いもの、古いものから)
    pub ready: Vec<Ticket>,
    /// 新しいリードを始めてよいか(始めるのが claude のとき)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<crate::room::Look>,
    /// 渡せるチケットの題か説明に、同じリポジトリのリードが変えているファイルが出てくるもの
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlaps: Vec<Overlap>,
}

/// 渡せるチケットと、開いているタスクの重なり
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Overlap {
    pub ticket: String,
    pub task: String,
    pub files: Vec<String>,
}

/// `text` に、`path` か、そのファイルの名前が出てくるか。名前だけでは分からないもの(README.md・mod.rs など、よくあるもの)は、
/// パスの全部で見る
pub fn mentions(text: &str, path: &str) -> bool {
    const COMMON: [&str; 6] = ["README.md", "AGENTS.md", "CLAUDE.md", "mod.rs", "lib.rs", "main.rs"];
    let part = |c: char| c.is_ascii_alphanumeric() || "_-./".contains(c);
    let name = path.rsplit('/').next().unwrap_or(path);
    // 英数字でない名前は、前後の文と切り分けられないので、そのまま探す
    if !name.is_ascii() {
        return text.contains(name);
    }
    let by_name = name.contains('.') && !COMMON.contains(&name);
    text.split(|c: char| !part(c))
        .map(|w| w.trim_end_matches('.'))
        .any(|w| w == path || (by_name && (w == name || w.contains('/') && path.ends_with(&format!("/{w}")))))
}

/// 開いているタスクと、そのリードの様子
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LeadView {
    pub task: String,
    pub title: String,
    pub repo: String,
    pub branch: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// リードが動いているか
    pub running: bool,
    /// リードが、まだ最初の頼みを受け取っていないなら、その段
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<crate::session::Stage>,
    /// 手が空いているか(リードが動いていて、タスクのセッションがどれも待っていて、読んでいない頼みも無い)
    pub free: bool,
    /// リードの、済んでいない知らせの数
    pub unread: u64,
    /// 抱えているチケット
    pub tickets: Vec<Held>,
    /// ブランチで変えているファイル
    pub files: Vec<ChangedFile>,
    /// ファイルを調べられなかった理由
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files_error: Option<String>,
    /// 開いている PR(本体が最後に見た様子)
    pub prs: Vec<OpenPr>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub id: String,
    pub title: String,
    pub priority: Priority,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub committed: bool,
    pub uncommitted: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct OpenPr {
    pub title: String,
    pub url: String,
}

/// 前の版の未着手を、候補に移したわけ
const SWEPT: &str = "未着手を「人が着手してよいと言ったもの」だけにしたので、人の言葉が記録に無いものを候補に移した";

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    Created {
        ticket: Ticket,
    },
    Edited {
        id: String,
        edit: Edit,
    },
    /// 本体が短い名前を付けた
    Named {
        id: String,
        short: String,
    },
    Moved {
        id: String,
        moved: Move,
    },
    /// 人が未着手のものを並べ替えた(手で決めた、頭からの並び)
    Ordered {
        ids: Vec<String>,
    },
    /// 人の言葉が記録に無い未着手を候補に移し、窓口に知らせた(1回だけ)
    Swept {
        ids: Vec<String>,
    },
    /// 窓口を起こした(`tickets` は、そのとき渡せたものと、状態を変えた回数)。多すぎるかを、あとで数える
    Woke {
        to: String,
        causes: Vec<Cause>,
        tickets: Vec<(String, usize)>,
    },
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

/// 記録から、チケットの出来事を読み出す([`crate::since`])。`works` に、チケットごとの題とリポジトリの名前を、
/// `made` に、タスクごとの、そのために立てたチケットを足す
pub(crate) fn facts(
    raw: &[u8],
    works: &mut BTreeMap<String, crate::since::Work>,
    made: &mut BTreeMap<String, String>,
) -> Vec<crate::since::Fact> {
    use crate::since::{Did, Fact, Thing, Within};
    let mut titles: BTreeMap<String, String> = BTreeMap::new();
    let mut states: BTreeMap<String, State> = BTreeMap::new();
    let mut out = Vec::new();
    for (line, l) in crate::since::rows::<Line>("tickets", raw, LINE_VERSION, &mut out) {
        let mut within = Within::default();
        let (id, did, note) = match l.ev {
            Event::Created { ticket: t } => {
                titles.insert(t.id.clone(), t.title);
                states.insert(t.id.clone(), t.state);
                let repo = crate::since::repo_name(&t.repo);
                works.insert(t.id.clone(), crate::since::Work { title: String::new(), repo });
                (t.id, Did::TicketWritten, Some(t.state.label().to_string()))
            }
            Event::Edited { id, edit } => {
                if let Some(title) = edit.title {
                    titles.insert(id.clone(), title);
                }
                (id, Did::TicketEdited, None)
            }
            Event::Moved { id, moved } => {
                if let Some(a) = moved.assignee {
                    if !a.added {
                        made.insert(a.task.clone(), id.clone());
                    }
                    within.task = Some(a.task);
                }
                let why = moved.said.or(moved.why);
                let was = states.insert(id.clone(), moved.to);
                let did = match moved.to {
                    State::Candidate => Did::TicketBack,
                    // 担当が終わらずに戻ったもの・済みを開き直したものは、人が選んだのとは違う
                    State::Todo if was.is_some_and(|w| w != State::Candidate) => Did::TicketReturned,
                    State::Todo => Did::TicketPicked,
                    State::Assigned => Did::TicketGiven,
                    State::Done => Did::TicketDone,
                    State::Cancelled => Did::TicketCancelled,
                };
                (id, did, why)
            }
            // 並べ替え・短い名前・起こした数は、仕事の様子を変えない。候補への1回だけの移し替えは、そのときに知らせてある
            Event::Named { .. } | Event::Ordered { .. } | Event::Swept { .. } | Event::Woke { .. } => continue,
        };
        within.ticket = Some(id.clone());
        let title = titles.get(&id).cloned().unwrap_or_default();
        out.push(Fact { line, at_ms: l.at_ms, thing: Thing::Ticket(id), did, title, note, within });
    }
    for (id, title) in titles {
        if let Some(w) = works.get_mut(&id) {
            w.title = title;
        }
    }
    out
}

/// タスクの、短い呼び名(そのために立てたチケットの呼び名。チケットの無いタスクは入れない)
pub fn task_names<'a>(tickets: impl IntoIterator<Item = &'a Ticket>) -> BTreeMap<String, String> {
    let tickets: Vec<&Ticket> = tickets.into_iter().collect();
    // 同じ呼び名の数(終わっていないものだけと、全部)
    let mut used: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for t in &tickets {
        let n = used.entry(t.label()).or_default();
        *n = (n.0 + usize::from(!t.state.closed()), n.1 + 1);
    }
    let mut out = BTreeMap::new();
    for t in tickets {
        // 呼び名が重なるなら(題の頭が同じ・人が同じ名前を書いた)、見分けられるように題をそのまま使う。
        // 終わったものと重なるだけなら、終わっていないほうは短いままにする
        let (open, all) = used[&t.label()];
        let same = if t.state.closed() { all } else { open };
        let name = if same > 1 { t.title.clone() } else { t.label() };
        // 担当を外して、また別のタスクで始めることもある
        let made = t.moves.iter().filter_map(|m| m.assignee.as_ref()).filter(|a| !a.added);
        out.extend(made.map(|a| (a.task.clone(), name.clone())));
    }
    out
}

pub struct Tickets {
    path: PathBuf,
    list: BTreeMap<String, Ticket>,
    /// 短い名前を消して、付け直すように頼まれた回数
    again: BTreeMap<String, u32>,
    /// 人が決めた、未着手の頭からの並び
    order: Vec<String>,
    /// 人の言葉が記録に無い未着手を、候補に移して知らせ終えたか
    swept: bool,
    /// 窓口に知らせたもの(状態を変えた回数と組。同じ様子のものを、何度も知らせないように)と、最後に知らせた時刻
    woken: std::collections::BTreeSet<(String, usize)>,
    last_woke: u64,
}

/// 説明は、のちにリードの起動引数になる。CLI の標準入力も JSON の文字列も NUL を含みうる
pub fn check_description(text: Option<&str>) -> Result<()> {
    if text.is_some_and(|t| t.contains('\0')) {
        bail!("説明に、NUL が入っている");
    }
    Ok(())
}

fn check_body(body: Option<String>) -> Result<Option<String>> {
    let body = body.map(|b| b.trim().to_string()).filter(|b| !b.is_empty());
    if body.as_ref().is_some_and(|b| b.len() > MAX_BODY) {
        bail!("説明が長すぎる({MAX_BODY} バイトまで)。長いものはファイルに書き、その場所を書く");
    }
    Ok(body)
}

impl Tickets {
    pub fn load(data_dir: &Path) -> Result<Self> {
        let mut t = Tickets {
            path: data_dir.join("tickets.jsonl"),
            list: BTreeMap::new(),
            again: BTreeMap::new(),
            order: Vec::new(),
            swept: false,
            woken: Default::default(),
            last_woke: 0,
        };
        let Some(buf) = read_repaired(&t.path)? else { return Ok(t) };
        for (i, raw) in buf.split(|&c| c == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
            // 読めない行と版の違う行は飛ばす(質問の記録と同じ)
            match serde_json::from_slice::<Line>(raw) {
                Ok(l) if l.v == LINE_VERSION => t.apply(l.at_ms, l.ev),
                Ok(l) => {
                    eprintln!("garenne: {} の {} 行目は版が違うので飛ばす: {}", t.path.display(), i + 1, l.v)
                }
                Err(e) => eprintln!("garenne: {} の {} 行目を飛ばす: {e}", t.path.display(), i + 1),
            }
        }
        Ok(t)
    }

    fn apply(&mut self, at_ms: u64, ev: Event) {
        match ev {
            Event::Created { ticket } => {
                self.list.insert(ticket.id.clone(), Ticket { created_ms: at_ms, ..ticket });
            }
            Event::Edited { id, edit } => {
                let Some(t) = self.list.get_mut(&id) else { return };
                if let Some(v) = edit.title {
                    // 本体が付けた名前は、題が変われば合わなくなる
                    if v != t.title && t.short_auto {
                        (t.short, t.short_auto) = (None, false);
                    }
                    t.title = v;
                }
                if let Some(v) = edit.short {
                    if v.is_empty() {
                        *self.again.entry(id).or_default() += 1;
                    }
                    (t.short, t.short_auto) = (Some(v).filter(|s| !s.is_empty()), false);
                }
                if let Some(v) = edit.body {
                    t.body = Some(v).filter(|b| !b.is_empty());
                }
                if let Some(v) = edit.change {
                    t.change = Some(v).filter(|b| !b.is_empty());
                }
                if let Some(v) = edit.priority {
                    t.priority = v;
                }
                if let Some(v) = edit.after {
                    t.after = v;
                }
            }
            Event::Named { id, short } => {
                if let Some(t) = self.list.get_mut(&id) {
                    (t.short, t.short_auto) = (Some(short), true);
                }
            }
            Event::Moved { id, moved } => {
                let Some(t) = self.list.get_mut(&id) else { return };
                t.state = moved.to;
                // 未着手から離れたら、並びからも外れる(戻ってきたら、並べ直すまでは優先度の順)
                self.order.retain(|o| *o != id);
                t.moves.push(Move { at_ms, ..moved });
            }
            Event::Ordered { ids } => self.order = ids,
            Event::Swept { .. } => self.swept = true,
            Event::Woke { tickets, .. } => {
                self.woken.extend(tickets);
                self.last_woke = at_ms;
            }
        }
    }

    /// 書いてから、メモリの姿に当てる
    fn record(&mut self, id: &str, ev: Event) -> Result<Ticket> {
        self.write(ev)?;
        self.get(id).cloned()
    }

    fn write(&mut self, ev: Event) -> Result<()> {
        let line = Line { v: LINE_VERSION, at_ms: now_ms(), ev };
        append_json(&self.path, &line)?;
        self.apply(line.at_ms, line.ev);
        Ok(())
    }

    /// 渡せるチケット `ready` があると、窓口 `to` に知らせた
    pub fn woke(&mut self, to: &str, causes: Vec<Cause>, ready: &[Ticket]) -> Result<()> {
        let tickets = ready.iter().map(|t| (t.id.clone(), t.moves.len())).collect();
        self.write(Event::Woke { to: to.into(), causes, tickets })
    }

    /// 今の様子のまま、もう窓口に知らせたか
    pub fn woken(&self, t: &Ticket) -> bool {
        self.woken.contains(&(t.id.clone(), t.moves.len()))
    }

    pub fn last_woke(&self) -> u64 {
        self.last_woke
    }

    pub fn get(&self, id: &str) -> Result<&Ticket> {
        self.list.get(id).with_context(|| format!("チケット {id} が無い。`garenne ticket list --all` で見る"))
    }

    /// 古いものから
    pub fn all(&self) -> Vec<&Ticket> {
        let mut v: Vec<_> = self.list.values().collect();
        v.sort_by_key(|t| t.created_ms);
        v
    }

    /// 先に済ませるもののうち、まだ残っているもの(取りやめたものは待たない)
    pub fn waiting(&self, t: &Ticket) -> Vec<String> {
        let left = |id: &&String| self.list.get(*id).is_none_or(|a| !a.state.closed());
        t.after.iter().filter(left).cloned().collect()
    }

    /// 並べる順:人が並べたもの、残りは優先度の高いものから(同じなら古いものから。`all` の順のまま、並べ替える)
    pub fn rank(&self, t: &Ticket) -> (usize, Priority) {
        (self.order.iter().position(|o| *o == t.id).unwrap_or(usize::MAX), t.priority)
    }

    /// 未着手のものを、`ids` の順に並べ替える。並べたあとに増えたもの(`ids` に無い)は、後ろに付く
    pub fn arrange(&mut self, ids: Vec<String>) -> Result<()> {
        let mut todo = self.all();
        todo.retain(|t| t.state == State::Todo);
        todo.sort_by_key(|t| self.rank(t));
        let seen = |t: &&&Ticket| ids.contains(&t.id);
        let mut want: Vec<&Ticket> = Vec::new();
        for id in &ids {
            // 見ているあいだに未着手でなくなったものは、飛ばす
            want.extend(todo.iter().find(|t| t.id == *id && !want.iter().any(|w| w.id == *id)));
        }
        want.extend(todo.iter().filter(|t| !seen(t)));
        // 終わりのほうで、優先度の順のままのところは決めない(あとから書いた急ぎのものが、そこに入れるように)
        let plain = |t: &Ticket| (t.priority, t.created_ms, t.id.clone());
        let mut n = want.len();
        while n > 0 && want.get(n).is_none_or(|next| plain(want[n - 1]) <= plain(next)) {
            n -= 1;
        }
        let ids: Vec<String> = want[..n].iter().map(|t| t.id.clone()).collect();
        if ids == self.order { Ok(()) } else { self.write(Event::Ordered { ids }) }
    }

    /// いま渡せるもの(人が並べた順。残りは優先度の高いもの、古いものから)
    pub fn ready(&self) -> Vec<&Ticket> {
        let mut v = self.all();
        v.retain(|t| t.state == State::Todo && self.waiting(t).is_empty());
        v.sort_by_key(|t| self.rank(t));
        v
    }

    /// タスク `task` が抱えているもの
    pub fn held(&self, task: &str) -> Vec<&Ticket> {
        let mut v = self.all();
        v.retain(|t| t.assignee().is_some_and(|a| a.task == task));
        v
    }

    /// `id` の先に済ませるものに `after` を置けるか。並びを崩さず重なりを除いて返す
    fn check_after(&self, id: Option<&str>, after: Vec<String>) -> Result<Vec<String>> {
        let mut out: Vec<String> = Vec::new();
        for a in after {
            self.get(&a)?;
            if !out.contains(&a) {
                out.push(a);
            }
        }
        let Some(id) = id else { return Ok(out) };
        // たどって自分に戻るなら、どちらも渡せなくなる
        let (mut left, mut seen) = (out.clone(), std::collections::BTreeSet::new());
        while let Some(a) = left.pop() {
            if a == id {
                bail!("先に済ませるものが、{id} 自身に戻ってくる");
            }
            if seen.insert(a.clone()) {
                left.extend(self.list.get(&a).into_iter().flat_map(|t| t.after.clone()));
            }
        }
        Ok(out)
    }

    /// 書く。題は呼び手が確かめたもの
    pub fn add(&mut self, t: Ticket) -> Result<Ticket> {
        let (body, after) = (check_body(t.body)?, self.check_after(None, t.after)?);
        let id = loop {
            let id = format!("{PREFIX}{}", crate::session::random_base36(6)?);
            if !self.list.contains_key(&id) {
                break id;
            }
        };
        self.record(&id, Event::Created { ticket: Ticket { id: id.clone(), body, after, ..t } })
    }

    pub fn edit(&mut self, id: &str, edit: Edit) -> Result<Ticket> {
        self.get(id)?;
        let body = match edit.body {
            Some(b) => Some(check_body(Some(b))?.unwrap_or_default()),
            None => None,
        };
        let after = edit.after.map(|a| self.check_after(Some(id), a)).transpose()?;
        self.record(id, Event::Edited { id: id.into(), edit: Edit { body, after, ..edit } })
    }

    fn want(&self, t: &Ticket) -> crate::naming::Want {
        let again = self.again.get(&t.id).copied().unwrap_or(0);
        crate::naming::Want { again, ..crate::naming::Want::new(&t.id, &t.title, t.body.as_deref()) }
    }

    /// 短い名前を付けるもの(終わっていないもの)と、もう使われている名前
    pub fn unnamed(&self) -> (Vec<crate::naming::Want>, std::collections::BTreeSet<String>) {
        let open = || self.list.values().filter(|t| !t.state.closed());
        let want = open().filter(|t| t.short.is_none());
        let want = want.map(|t| self.want(t)).collect();
        (want, open().filter_map(|t| t.short.clone()).collect())
    }

    /// 本体が付けた短い名前を入れる。頼んでいるあいだに、題か説明が変わった・人が書いた・ほかで使われたなら、入れない
    pub fn name(&mut self, w: &crate::naming::Want, short: &str) -> Result<()> {
        let free = !self.list.values().any(|t| !t.state.closed() && t.short.as_deref() == Some(short));
        let same = |t: &Ticket| self.want(t) == *w;
        if self.list.get(&w.id).is_some_and(|t| same(t) && t.short.is_none()) && free {
            self.write(Event::Named { id: w.id.clone(), short: short.into() })?;
        }
        Ok(())
    }

    pub fn task_names(&self) -> BTreeMap<String, String> {
        task_names(self.all())
    }

    pub fn shift(&mut self, id: &str, moved: Move) -> Result<Ticket> {
        self.get(id)?;
        self.record(id, Event::Moved { id: id.into(), moved })
    }

    /// 前の版では、窓口が書いたものは人の言葉が無くても未着手だった。まだ知らせ終えていなければ、それを候補に移す
    pub fn sweep(&mut self) -> Result<()> {
        if self.swept {
            return Ok(());
        }
        let old = self.all().into_iter().filter(|t| t.state == State::Todo && !t.allowed());
        for id in old.map(|t| t.id.clone()).collect::<Vec<_>>() {
            let moved = Move {
                to: State::Candidate,
                by: Some(crate::TASK_SENDER.into()),
                screen: false,
                why: Some(SWEPT.into()),
                said: None,
                assignee: None,
                by_pr: None,
                merged: Vec::new(),
                at_ms: 0,
            };
            self.shift(&id, moved)?;
        }
        Ok(())
    }

    /// 候補に移して、まだ窓口に知らせていないもの(知らせ終えていれば無し)
    pub fn to_tell(&self) -> Option<Vec<&Ticket>> {
        let moved = |t: &&Ticket| t.moves.iter().any(|m| m.why.as_deref() == Some(SWEPT));
        (!self.swept).then(|| self.all().into_iter().filter(moved).collect())
    }

    pub fn told(&mut self, ids: Vec<String>) -> Result<()> {
        self.write(Event::Swept { ids })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticket(title: &str, priority: Priority, after: &[&str]) -> Ticket {
        Ticket {
            id: String::new(),
            title: title.into(),
            body: None,
            change: None,
            repo: "/r".into(),
            priority,
            after: after.iter().map(|s| s.to_string()).collect(),
            by: None,
            screen: false,
            said: None,
            routine: None,
            spare: None,
            short: None,
            short_auto: false,
            state: State::Todo,
            created_ms: 0,
            moves: Vec::new(),
        }
    }

    fn to(state: State, assignee: Option<Assignee>) -> Move {
        Move {
            to: state,
            by: None,
            screen: false,
            why: None,
            said: None,
            assignee,
            by_pr: None,
            merged: Vec::new(),
            at_ms: 0,
        }
    }

    #[test]
    fn a_task_is_called_by_a_name_that_tells_it_from_the_others() {
        let given = |title: &str, tasks: &[(&str, bool)]| {
            let who = |(t, added): &(&str, bool)| Assignee { task: (*t).into(), lead: None, added: *added };
            let moves = tasks.iter().map(|t| to(State::Assigned, Some(who(t)))).collect();
            Ticket { moves, ..ticket(title, Priority::Normal, &[]) }
        };
        let named =
            Ticket { short: Some("列の操作".into()), ..given("garenne: 列を動かす", &[("t-d", false)]) };
        let all = [
            given("一覧を速くする(計測)", &[("t-a", false)]),
            given("一覧を速くする(実装)", &[("t-b", false), ("t-c", false), ("t-a", true)]),
            given("看板を軽くする:描き直しを減らす", &[("t-e", false)]),
            named.clone(),
        ];
        let names = task_names(&all);
        let names: Vec<_> = names.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let b = "一覧を速くする(実装)";
        assert_eq!(
            names,
            [("t-a", "一覧を速くする(計測)"), ("t-b", b), ("t-c", b), ("t-d", "列の操作"), ("t-e", "看板を軽くする")]
        );
        // 同じ名前を書いたら、どちらも題。片方が終われば、残ったほうは短い名前
        let twin = Ticket { short: named.short.clone(), ..given("列の幅", &[("t-f", false)]) };
        let of = |a: &Ticket, b: &Ticket| task_names([a, b]).into_values().collect::<Vec<_>>();
        assert_eq!(of(&named, &twin), ["garenne: 列を動かす", "列の幅"]);
        assert_eq!(of(&Ticket { state: State::Done, ..named }, &twin), ["garenne: 列を動かす", "列の操作"]);
    }

    #[test]
    fn a_long_title_is_cut_at_its_head_until_it_has_a_short_name() {
        assert_eq!(cut_title("看板を軽くする:変わった札だけを描き直す"), "看板を軽くする");
        assert_eq!(cut_title("⌘⇧P のコマンドパレット(ショートカットも)"), "⌘⇧P のコマンドパレット");
        assert_eq!(cut_title("サイドバーの知らせを無くして印だけにする"), "サイドバーの知らせを無くし…");
        assert_eq!(cut_title("(仮)"), "(仮)");
        assert_eq!(cut_title("garenne: 一覧を速くする(まず測る)"), "一覧を速くする");
        assert_eq!(cut_title("看板:札の並べ替え"), "札の並べ替え");
        assert_eq!(cut_title("CI(遅い)を直す"), "CI(遅い)を直す");
        assert_eq!(cut_title("fix:"), "fix:");
        assert!(
            check_short("十二文字までは使える名前").is_ok() && check_short("").is_err() && check_short(" 前").is_err()
        );
        assert!(check_short("十三文字になると使えない名前").is_err());
    }

    #[test]
    fn a_file_is_mentioned_by_its_path_or_name() {
        let path = "crates/garenne/src/server/room.rs";
        for text in ["room.rs を直す", "(server/room.rs)を", "crates/garenne/src/server/room.rs.", "見る:room.rs、ほか"]
        {
            assert!(mentions(text, path), "{text}");
        }
        for text in ["bathroom.rs", "room", "other/room.rs", ""] {
            assert!(!mentions(text, path), "{text}");
        }
        assert!(!mentions("README.md に書く", "docs/README.md") && mentions("README.md に書く", "README.md"));
        assert!(mentions("docs/設定.md を直す", "docs/設定.md"));
    }

    #[test]
    fn tickets_wait_for_what_comes_first_and_survive_a_reload() {
        let dir = std::env::temp_dir().join(format!("garenne-tickets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut t = Tickets::load(&dir).unwrap();
        let a = t.add(ticket("a", Priority::Low, &[])).unwrap().id;
        let b = t.add(ticket("b", Priority::High, &[&a, &a])).unwrap().id;
        let c = t.add(ticket("c", Priority::Normal, &[])).unwrap().id;
        assert!(t.add(ticket("d", Priority::Normal, &["tk-none"])).is_err());
        let ready = |t: &Tickets| t.ready().iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ready(&t), [c.clone(), a.clone()]);
        assert_eq!(t.waiting(t.get(&b).unwrap()), std::slice::from_ref(&a));
        // 輪になるもの・自分自身は断る
        for after in [&a, &b] {
            assert!(t.edit(&a, Edit { after: Some(vec![after.clone()]), ..Default::default() }).is_err());
        }
        t.edit(&c, Edit { body: Some("説明".into()), priority: Some(Priority::Low), ..Default::default() }).unwrap();
        let who = Assignee { task: "t-1".into(), lead: None, added: false };
        t.shift(&a, to(State::Assigned, Some(who.clone()))).unwrap();
        assert_eq!((t.held("t-1").len(), ready(&t)), (1, vec![c.clone()]));
        t.shift(&a, to(State::Done, None)).unwrap();
        assert_eq!((t.held("t-1").len(), ready(&t)), (0, vec![b.clone(), c.clone()]));

        // 人が並べた順は、優先度より勝つ。並べていないところに、急ぎのものが入る
        let low = t.add(ticket("low", Priority::Low, &[])).unwrap().id;
        t.arrange(vec![low.clone(), b.clone(), c.clone()]).unwrap();
        assert_eq!(t.order, std::slice::from_ref(&low));
        assert_eq!(ready(&t), [low.clone(), b.clone(), c.clone()]);
        // 同じミリ秒に作られると、順は書いた順でなく ID で決まる(立て直しても変わらない)ので、b より後の時刻にする
        std::thread::sleep(std::time::Duration::from_millis(2));
        let high = t.add(ticket("high", Priority::High, &[])).unwrap().id;
        assert_eq!(ready(&t), [low.clone(), b.clone(), high.clone(), c.clone()]);
        // 見ていなかったもの(high)は後ろに付き、もう無いもの・重なりは飛ばす
        t.arrange(vec![c.clone(), "tk-none".into(), c.clone(), low.clone(), b.clone()]).unwrap();
        assert_eq!(ready(&t), [c.clone(), low.clone(), b.clone(), high.clone()]);
        t.shift(&c, to(State::Cancelled, None)).unwrap();
        t.shift(&c, to(State::Todo, None)).unwrap();
        assert_eq!(ready(&t), [low.clone(), b.clone(), high.clone(), c.clone()]);

        // 書いた時刻まで同じものどうしの並べ替えも、残る
        let other = dir.join("same");
        std::fs::create_dir_all(&other).unwrap();
        let mut same = Tickets::load(&other).unwrap();
        for _ in 0..2 {
            same.add(ticket("same", Priority::Normal, &[])).unwrap();
        }
        same.list.values_mut().for_each(|t| t.created_ms = 1);
        let turned: Vec<String> = ready(&same).into_iter().rev().collect();
        same.arrange(turned.clone()).unwrap();
        assert_eq!(ready(&same), turned);

        // 途中で切れた行があっても、読み直して同じ姿に戻る
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("tickets.jsonl")).unwrap();
        f.write_all(b"{\"v\":1,\"at_ms\"").unwrap();
        let again = Tickets::load(&dir).unwrap();
        assert_eq!((&again.list, ready(&again)), (&t.list, ready(&t)));
        assert_eq!(again.get(&a).unwrap().moves[0].assignee, Some(who));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

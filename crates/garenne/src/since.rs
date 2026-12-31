//! 人が最後に読んだ所から後の出来事(`garenne since`)。
//!
//! 出来事は、本体の記録(タスク・チケット・質問・通知・PR の CI)から、そのたびに読み出す。同じものを別に書き写さない。
//! 読んだ印は `read.json` に、いまの様子だけを持つ(上書きする)。**いつ読んだかは書かない**(人がいつ席にいたかの記録にしない)。
//! 印を動かせるのは人だけ:一覧で行を指したときと、そのものに直に手を付けたとき(質問に答えた・チケットを選んだ)。画面に出ていた・
//! スクロールした・文字を打った、は、読んだ証拠にしない(目がどこで止まったかは分からない)。受け取るのも残すのも、出来事の名前だけで、
//! 打った文字・キー・座標は、ここに来ない。

use crate::store::read_only;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// 何についての出来事か。同じものの出来事は、1つにまとめて見せる
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, schemars::JsonSchema)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Thing {
    /// PR の URL。まだ結び付いていなければ、`<タスク>#<予定の番号>`
    Pr(String),
    Ticket(String),
    Ask(String),
    /// ワークフローの段(`<タスク>/<段>`。何度流しても同じもの)
    Step(String),
    Task(String),
    /// どれのことか分からない通知(宛て先の箱と通し番号)
    Notice(String),
    /// 記録の、この版では読めない行
    Row(String),
}

/// 起きたこと
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Did {
    PrOpened,
    PrMerged,
    /// マージされずに閉じた
    PrClosed,
    /// 置き換えた・取りやめた
    PrDropped,
    CiPassed,
    /// 通ったが、GitHub がマージを止めている
    CiBlocked,
    CiFailed,
    TicketWritten,
    TicketEdited,
    /// 着手してよいと決めた
    TicketPicked,
    /// 候補に戻した
    TicketBack,
    /// タスクリードに渡したものか済みのものが、未着手に戻った(人が新しく決めたのではない)
    TicketReturned,
    /// タスクリードに渡した
    TicketGiven,
    TicketDone,
    TicketCancelled,
    /// クラウドに出すと決めた(まだ頼んでいない)
    CloudPlanned,
    /// クラウドに頼む文を渡した
    CloudHanded,
    CloudStarted,
    /// クラウドに出すのを取りやめた
    CloudBack,
    /// 人に聞いた
    Asked,
    /// 人でなく、エージェントが答えるものを聞いた
    AskedAgent,
    Answered,
    /// 答えが要らなくなった(取り下げた・古くなった)
    AskGone,
    StepStarted,
    StepPassed,
    StepFailed,
    /// 流さずに進めた
    StepSkipped,
    /// 途中で止まったか、結果が使えなかった
    StepCut,
    TaskStarted,
    /// 済んだと決めた(PR を出さない仕事)
    TaskDone,
    TaskClosed,
    Noticed,
    /// この版では読めない(新しい版が書いた、壊れている)。何が起きたかは分からないが、黙って抜かさない
    Unreadable,
}

impl Thing {
    /// 種類の名前
    pub fn label(&self) -> &'static str {
        match self {
            Thing::Pr(_) => "PR",
            Thing::Ticket(_) => "チケット",
            Thing::Ask(_) => "質問",
            Thing::Step(_) => "ステップ",
            Thing::Task(_) => "仕事",
            Thing::Notice(_) => "通知",
            Thing::Row(_) => "記録",
        }
    }
}

impl Did {
    pub fn label(self) -> &'static str {
        match self {
            Did::PrOpened => "開いた",
            Did::PrMerged => "マージされた",
            Did::PrClosed => "マージされずに閉じた",
            Did::PrDropped => "取りやめたか、置き換えた",
            Did::CiPassed => "CI が通った",
            Did::CiBlocked => "CI は通ったが、GitHub がマージを止めている",
            Did::CiFailed => "CI が落ちた",
            Did::TicketWritten => "書いた",
            Did::TicketEdited => "書き直した",
            Did::TicketPicked => "着手してよいと決めた",
            Did::TicketBack => "候補に戻した",
            Did::TicketReturned => "未着手に戻った",
            Did::TicketGiven => "タスクリードに渡した",
            Did::TicketDone => "済んだ",
            Did::TicketCancelled => "取りやめた",
            Did::CloudPlanned => "クラウドに出すと決めた",
            Did::CloudHanded => "クラウドに頼む文を渡した",
            Did::CloudStarted => "クラウドで始めた",
            Did::CloudBack => "クラウドに出すのを取りやめた",
            Did::Asked => "人に聞いた",
            Did::AskedAgent => "エージェントに聞いた",
            Did::Answered => "答えた",
            Did::AskGone => "答えが要らなくなった",
            Did::StepStarted => "始めた",
            Did::StepPassed => "通った",
            Did::StepFailed => "落ちた",
            Did::StepSkipped => "流さずに進めた",
            Did::StepCut => "結果が出なかった",
            Did::TaskStarted => "始めた",
            Did::TaskDone => "済んだ",
            Did::TaskClosed => "片付けた",
            Did::Noticed => "通知が届いた",
            Did::Unreadable => "この版では読めない行がある",
        }
    }
}

/// 出来事が、どのタスクの、どのチケットのものか(分からなければ無し)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Within {
    pub task: Option<String>,
    pub ticket: Option<String>,
}

impl Within {
    pub(crate) fn of(task: Option<String>, ticket: Option<String>) -> Within {
        Within { task, ticket }
    }
}

/// 記録の1つから読み出した出来事
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fact {
    /// ファイルの何行目か(0 から)
    pub line: u64,
    pub at_ms: u64,
    pub thing: Thing,
    pub did: Did,
    /// そのものの、そのときの題
    pub title: String,
    /// 添えること(答え・移った先・落ちたわけなど)
    pub note: Option<String>,
    pub within: Within,
}

/// 出来事を指す名前:どの記録の、何行目の、何番目か。記録は後ろに足すだけなので、変わらない
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub file: String,
    pub line: u64,
    pub nth: u32,
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}:{}.{}", self.file, self.line, self.nth)
    }
}

impl std::str::FromStr for Key {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Key> {
        let parse = || {
            let (file, at) = s.rsplit_once(':')?;
            let (line, nth) = at.split_once('.')?;
            Some(Key { file: file.into(), line: line.parse().ok()?, nth: nth.parse().ok()? })
        };
        parse().filter(|k| !k.file.is_empty()).with_context(|| format!("出来事の名前でない: {s:?}"))
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Event {
    /// [`Key`] を文字にしたもの
    pub key: String,
    pub at_ms: u64,
    pub thing: Thing,
    pub did: Did,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// どのタスクのものか(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// どのチケットのものか(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// リポジトリの名前(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// そのものの、いまの様子(もう読んだ出来事も入れて決める)
    pub stand: Stand,
}

/// 仕事(タスク)の題と、リポジトリの名前
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Work {
    pub title: String,
    pub repo: String,
}

/// 元のチェックアウトの場所から、人に見せるリポジトリの名前
pub(crate) fn repo_name(path: &str) -> String {
    Path::new(path).file_name().map_or(path, |n| n.to_str().unwrap_or(path)).to_string()
}

/// PR の URL から、リポジトリの名前と番号
fn pr_of(url: &str) -> Option<(&str, &str)> {
    let mut p = url.trim_end_matches('/').rsplit('/');
    let (n, pull, repo) = (p.next()?, p.next()?, p.next()?);
    (pull == "pull" && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some((repo, n))
}

/// どのチケットのものか分からないときに、名前の代わりに出す文
const UNSURE: &str = "どのチケットのものか分からない";

/// まだ読んでいない出来事
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Since {
    /// 起きた順
    pub unread: Vec<Event>,
    /// `unread` に出るタスク
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tasks: BTreeMap<String, Work>,
    /// `unread` に出るチケット
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tickets: BTreeMap<String, Work>,
    /// この一覧の番号(行の名前の終わりに付ける。人に返したものだけ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<u64>,
    /// 今の頼みで読んだとしたうちの、いちばん古い出来事(間違えたときに、ここから戻せる)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<String>,
    /// 読めなかった記録(ここの出来事は、数に入っていない)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<String>,
}

/// いまの様子。並べる順
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stand {
    /// 人の答えを待っている
    Waiting,
    /// 失敗して止まっている
    Failed,
    Done,
    /// 進んでいる(通知も)
    Going,
}

impl Stand {
    pub fn label(self) -> &'static str {
        match self {
            Stand::Waiting => "あなたの答えを待っている",
            Stand::Failed => "失敗して止まっている",
            Stand::Done => "終わった",
            Stand::Going => "進んでいる",
        }
    }

    /// いちばん新しい出来事から決める。届いた通知と書き直しは、様子を変えないので見ない(済んだものに報告が届いても、済んだまま)
    fn of(dids: &[Did]) -> Stand {
        // 閉じた PR の CI の終わりは、あとから書かれることがある。開き直すまで、閉じた様子のまま
        let ended = |d: &&Did| matches!(d, Did::PrOpened | Did::PrMerged | Did::PrDropped | Did::PrClosed);
        let ended = dids.iter().rev().find(ended).is_some_and(|d| *d != Did::PrOpened);
        let ci = |d: &Did| matches!(d, Did::CiPassed | Did::CiBlocked | Did::CiFailed);
        let changes = |d: &&Did| !matches!(d, Did::Noticed | Did::TicketEdited) && !(ended && ci(d));
        let Some(last) = dids.iter().rev().find(changes) else { return Stand::Going };
        match last {
            Did::Asked => Stand::Waiting,
            Did::CiFailed | Did::PrClosed => Stand::Failed,
            Did::StepPassed | Did::StepSkipped | Did::TaskDone | Did::TaskClosed => Stand::Done,
            Did::PrMerged | Did::PrDropped | Did::TicketDone | Did::TicketCancelled | Did::Answered | Did::AskGone => {
                Stand::Done
            }
            Did::PrOpened
            | Did::CiPassed
            | Did::CiBlocked
            | Did::TicketWritten
            | Did::TicketEdited
            | Did::TicketPicked
            | Did::TicketBack
            | Did::TicketReturned
            | Did::TicketGiven
            | Did::CloudPlanned
            | Did::CloudHanded
            | Did::CloudStarted
            | Did::CloudBack
            | Did::AskedAgent
            // 段が落ちても、直してまた流す。人が決めないと進まなくなったときは、質問が出る
            | Did::StepStarted
            | Did::TaskStarted
            | Did::StepFailed
            | Did::StepCut
            | Did::Noticed
            | Did::Unreadable => Stand::Going,
        }
    }
}

/// 同じものの出来事を集めた1行
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Row {
    pub thing: Thing,
    pub title: String,
    pub stand: Stand,
    /// もとの出来事の全部(起きた順)
    pub events: Vec<Event>,
}

impl Row {
    /// 人に見せる、ものの種類。PR は、どのリポジトリの何番かも(「PR garenne #45」)
    pub fn label(&self) -> String {
        let repo = self.events.iter().rev().find_map(|e| e.repo.as_deref());
        match &self.thing {
            Thing::Pr(url) => match (pr_of(url), repo) {
                (Some((repo, n)), _) => format!("PR {repo} #{n}"),
                (None, Some(repo)) => format!("PR {repo}"),
                (None, None) => "PR".into(),
            },
            t => t.label().into(),
        }
    }

    /// 行の名前(CLI で指すためのもの)
    pub fn name(&self) -> String {
        match &self.thing {
            Thing::Pr(id) => format!("pr:{id}"),
            Thing::Ticket(id) => format!("ticket:{id}"),
            Thing::Ask(id) => format!("ask:{id}"),
            Thing::Step(id) => format!("step:{id}"),
            Thing::Task(id) => format!("work:{id}"),
            Thing::Notice(id) => format!("notice:{id}"),
            Thing::Row(id) => format!("row:{id}"),
        }
    }
}

/// 起きた順の出来事を、同じものごとに1行に集める。要約しない:どの出来事も、ちょうど1つの行に入る。行は、人の答えを待っているもの・
/// 失敗して止まっているもの・終わったもの・進んでいるものの順で、その中は、いちばん新しい出来事が起きた順
pub fn fold(unread: &[Event]) -> Vec<Row> {
    let mut by: BTreeMap<&Thing, Vec<(usize, &Event)>> = BTreeMap::new();
    for (i, e) in unread.iter().enumerate() {
        by.entry(&e.thing).or_default().push((i, e));
    }
    let mut rows: Vec<(usize, Row)> = Vec::new();
    for (thing, events) in by {
        let Some((at, _)) = events.last().copied() else { continue };
        // 題は、直されていれば新しいほう
        let title = events.iter().rev().map(|(_, e)| &e.title).find(|t| !t.is_empty()).cloned().unwrap_or_default();
        let events: Vec<Event> = events.into_iter().map(|(_, e)| e.clone()).collect();
        let stand = events.last().map_or(Stand::Going, |e| e.stand);
        rows.push((at, Row { thing: thing.clone(), title, stand, events }));
    }
    rows.sort_by_key(|(at, r)| (r.stand, *at));
    rows.into_iter().map(|(_, r)| r).collect()
}

/// いちばん上の深さの1行:仕事1つか、まとめない行1つ。仕事は、チケット1枚(チケットが分からなければ、タスク1つ)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Group {
    /// 仕事としてまとめた行か
    pub folded: bool,
    /// どのタスクの、どのチケットのものか(まとめない行にも付く)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// まとめた行なら仕事の名前、でなければ、そのものの題
    pub title: String,
    pub stand: Stand,
    /// まとめない行なら、1つだけ
    pub rows: Vec<Row>,
}

impl Group {
    pub fn name(&self) -> String {
        match (self.folded, &self.ticket, &self.task) {
            (true, Some(k), _) => format!("job:{k}"),
            (true, None, Some(t)) => format!("task:{t}"),
            _ => self.rows.first().map(Row::name).unwrap_or_default(),
        }
    }

    pub fn events(&self) -> impl Iterator<Item = &Event> {
        self.rows.iter().flat_map(|r| &r.events)
    }

    /// 中にあるものの数と、いちばん新しい段の様子(「PR 2・質問 1・レビュー:始めた」)。1つだけなら、それに起きたこと
    pub fn summary(&self) -> String {
        if let [r] = self.rows.as_slice() {
            let did: Vec<_> = r.events.iter().map(|e| e.did.label()).collect();
            return format!("{}:{}", r.label(), did.join(" → "));
        }
        let mut n: BTreeMap<&str, usize> = BTreeMap::new();
        for r in self.rows.iter().filter(|r| !matches!(r.thing, Thing::Step(_) | Thing::Task(_))) {
            *n.entry(r.thing.label()).or_default() += 1;
        }
        let step = |r: &&Row| matches!(r.thing, Thing::Step(_));
        let step = self.rows.iter().filter(step).max_by_key(|r| r.events.last().map(|e| e.at_ms));
        let step = step.and_then(|r| Some(format!("{}:{}", r.title, r.events.last()?.did.label())));
        n.into_iter().map(|(k, n)| format!("{k} {n}")).chain(step).collect::<Vec<_>>().join("・")
    }
}

impl Since {
    /// 仕事の名前とリポジトリ:チケットの題か、チケットが分からなければタスクの題
    fn work(&self, ticket: Option<&String>, task: Option<&String>) -> Option<&Work> {
        ticket.and_then(|k| self.tickets.get(k)).or_else(|| self.tasks.get(task?))
    }
}

/// まとめ。全体(`task` 無し)では、仕事1つを1行にする。答えを待っているものと、失敗して止まっているものは、タスクの行に入れず、いつも
/// 別の行にする(タスクの行を読んだとしても残るように)。`task` があれば、そのタスクの行を開いたもの(どれもまとめない)
pub fn digest(s: &Since, task: Option<&str>) -> Vec<Group> {
    let mine: Vec<Event> = s.unread.iter().filter(|e| task.is_none() || e.task.as_deref() == task).cloned().collect();
    let mut out: Vec<Group> = Vec::new();
    let mut jobs: BTreeMap<(Option<String>, Option<String>), Vec<Row>> = BTreeMap::new();
    for r in fold(&mine) {
        let of = r.events.last().map(|e| (e.ticket.clone(), e.task.clone())).unwrap_or_default();
        let known = of.0.is_some() || of.1.is_some();
        if known && task.is_none() && matches!(r.stand, Stand::Done | Stand::Going) {
            // 同じチケットなら、別のタスクで続けていても1つにする
            let key = if of.0.is_some() { (of.0, None) } else { of };
            jobs.entry(key).or_default().push(r);
        } else {
            let (title, stand) = (r.title.clone(), r.stand);
            out.push(Group { folded: false, ticket: of.0, task: of.1, title, stand, rows: vec![r] });
        }
    }
    for ((ticket, _), mut rows) in jobs {
        // 中は、起きた順
        rows.sort_by_key(|r| r.events.last().map(|e| e.at_ms));
        let stand = if rows.iter().all(|r| r.stand == Stand::Done) { Stand::Done } else { Stand::Going };
        let task = rows.iter().rev().flat_map(|r| r.events.last()).find_map(|e| e.task.clone());
        let title = s.work(ticket.as_ref(), task.as_ref()).map(|w| w.title.clone()).unwrap_or_default();
        out.push(Group { folded: true, ticket, task, title, stand, rows });
    }
    out.sort_by_key(|g| (g.stand, g.events().map(|e| e.at_ms).max(), g.name()));
    out
}

fn keys<'a>(events: impl IntoIterator<Item = &'a Event>) -> Vec<String> {
    events.into_iter().map(|e| e.key.clone()).collect()
}

impl Since {
    /// `task` のものだけにする(無しなら、全部のまま)
    pub fn only(&mut self, task: Option<&str>) {
        if let Some(t) = task {
            self.unread.retain(|e| e.task.as_deref() == Some(t));
            self.tasks.retain(|id, _| id == t);
            let mine: BTreeSet<_> = self.unread.iter().filter_map(|e| e.ticket.as_ref()).collect();
            self.tickets.retain(|id, _| mine.contains(id));
        }
    }

    /// 質問の様子を、いま人に出しているもの `asks` に合わせる。引っ込めた・聞いたセッションが終わった・だれも動かないので人に出した、は
    /// 記録に無いので、画面の質問の一覧と同じものを見る
    pub fn asked(&mut self, asks: &BTreeSet<String>) {
        for e in &mut self.unread {
            let Thing::Ask(id) = &e.thing else { continue };
            if asks.contains(id) {
                e.stand = Stand::Waiting;
            } else if e.stand == Stand::Waiting {
                e.stand = Stand::Going;
            }
        }
    }
}

/// 覚えておく一覧の数
const LISTS: usize = 20;

/// 人に見せた一覧。行の名前で読んだとするときに、見せたとおりの中身と順番を使う(あとから作り直すと、そのあいだに変わった行まで
/// 読んだとしてしまう)。いつ見せたかが残らないように、メモリにだけ持つ
#[derive(Default)]
pub struct Shown {
    lists: std::collections::VecDeque<(u64, Vec<Group>)>,
}

impl Shown {
    /// 見せる一覧を覚えて、番号を返す。番号は、本体を立て直しても前のものと重ならない
    pub fn add(&mut self, groups: Vec<Group>) -> u64 {
        let n = self.lists.back().map_or(0, |(n, _)| n + 1).max(crate::store::now_ms());
        self.lists.push_back((n, groups));
        if self.lists.len() > LISTS {
            self.lists.pop_front();
        }
        n
    }

    /// 一覧に出した名前 `<行の名前>@<一覧の番号>` の出来事。`upto` なら、見せた順に、その行までの全部
    fn keys(&self, names: &[String], upto: bool) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for full in names {
            let at = full.rsplit_once('@').and_then(|(n, at)| Some((n, at.parse::<u64>().ok()?)));
            let (name, at) =
                at.with_context(|| format!("一覧の行の終わりに出た名前を、@ の後ろまで、そのまま書く: {full}"))?;
            let list = self.lists.iter().find(|(n, _)| *n == at);
            let (_, groups) = list.context("その一覧は古い。`garenne since` で出し直して、新しい名前を書く")?;
            if let Some(i) = groups.iter().position(|g| g.name() == name) {
                out.extend(keys(groups[if upto { 0 } else { i }..=i].iter().flat_map(Group::events)));
                continue;
            }
            let rows: Vec<&Row> = groups.iter().flat_map(|g| &g.rows).collect();
            let i = rows.iter().position(|r| r.name() == name).with_context(|| format!("その行は無い: {name}"))?;
            out.extend(keys(rows[if upto { 0 } else { i }..=i].iter().flat_map(|r| &r.events)));
        }
        Ok(out)
    }

    /// 行で指した頼みを、出来事で指した頼みに直す
    pub fn resolve(&self, act: MarkAct) -> Result<MarkAct> {
        Ok(match act {
            MarkAct::Rows { names, upto } => MarkAct::Read { keys: self.keys(&names, upto)? },
            act => act,
        })
    }
}

/// 画面に、1枚ずつめくって見せるもの
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Unread {
    /// 読んでいない出来事の数
    pub count: u32,
    /// 見せる順(答えを待っているもの・失敗して止まっているもの・終わったもの・進んでいるもの)
    pub slides: Vec<Slide>,
    /// 読めなかった記録(ここの出来事は、上に入っていない)
    pub unknown: Vec<String>,
    /// 記録に無いので、出せないもの
    pub missing: String,
}

/// 1枚:仕事1つか、仕事に入れずに出すもの1つ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Slide {
    pub id: String,
    pub stand: Stand,
    /// どのリポジトリの、どの仕事(チケット)の話か。画面は、どの1枚でも、同じ所に出す
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    /// 仕事に入れずに出すものの題(仕事をまとめた1枚なら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// どのタスクのものか
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// 答えを待っている質問の ID
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    pub items: Vec<SlideItem>,
}

/// 1枚の中の、PR・質問・チケット・ステップなど1つ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct SlideItem {
    pub id: String,
    /// 種類(PR は、リポジトリと番号も)
    pub label: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub stand: Stand,
    /// もとの出来事の全部(起きた順)
    pub events: Vec<SlideEvent>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct SlideEvent {
    pub key: String,
    pub at_ms: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// まとめを、1枚ずつにする
pub fn slides(s: &Since) -> Unread {
    let item = |r: &Row| SlideItem {
        id: r.name(),
        label: r.label(),
        title: r.title.clone(),
        url: if let Thing::Pr(u) = &r.thing { pr_of(u).map(|_| u.clone()) } else { None },
        stand: r.stand,
        events: r
            .events
            .iter()
            .map(|e| SlideEvent {
                key: e.key.clone(),
                at_ms: e.at_ms,
                text: e.did.label().into(),
                note: e.note.clone(),
            })
            .collect(),
    };
    let slide = |g: &Group| {
        let work = s.work(g.ticket.as_ref(), g.task.as_ref());
        let own = g.events().filter(|_| !g.folded).find_map(|e| e.repo.clone());
        let ask = g.rows.iter().find_map(|r| match &r.thing {
            Thing::Ask(id) if r.stand == Stand::Waiting => Some(id.clone()),
            _ => None,
        });
        Slide {
            id: g.name(),
            stand: g.stand,
            title: (!g.folded).then(|| g.title.clone()),
            repo: own.or(work.map(|w| w.repo.clone())),
            work: work.map(|w| w.title.clone()),
            task: g.task.clone(),
            ask,
            items: g.rows.iter().map(item).collect(),
        }
    };
    Unread {
        count: s.unread.len() as u32,
        slides: digest(s, None).iter().map(slide).collect(),
        unknown: s.unknown.clone(),
        missing: MISSING.into(),
    }
}

/// 記録に無いので、まだ出せないもの
pub const MISSING: &str = "リリースと、クラウドに出した仕事の進み具合は、本体に記録が無いので出ない";

/// 印を動かす頼み。人だけができる
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarkAct {
    /// 指した出来事を読んだ
    Read { keys: Vec<String> },
    /// 指した出来事だけを、読んでいないことに戻す
    Unread { keys: Vec<String> },
    /// 人に見せた一覧の行を読んだ(名前は `<行の名前>@<一覧の番号>`)。`upto` なら、見せた順に、その行までの全部
    Rows { names: Vec<String>, upto: bool },
    /// 指した出来事までを(起きた順)、全部読んだ
    ReadTo { key: String },
    /// 指した出来事から後(起きた順)を、読んでいないことにする
    UnreadFrom { key: String },
}

/// 記録ごとの、読んだ所
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, schemars::JsonSchema)]
struct File {
    /// これより前の行は、全部読んだ
    upto: u64,
    /// それより後ろで読んだもの(行と、その行の何番目か)
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    more: BTreeSet<(u64, u32)>,
}

/// 読んだ印の全部。時刻は持たない
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, schemars::JsonSchema)]
pub struct Marks {
    files: BTreeMap<String, File>,
    /// 使い始めたときに読めなかった記録と、使い始めた時刻(人が読んだ時刻ではない)。読めるようになったら、その時刻までの出来事を
    /// 読んだとする(古いものが、一度に出ないように)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    late: BTreeMap<String, u64>,
    /// この印を書いた版が数えていた、出来事の種類([`KINDS`])
    #[serde(default)]
    kinds: u32,
}

/// 数える出来事の種類を足したら上げ、[`added`] に足す。前の版の印には、足した種類の古い出来事が読んだと書いてないので、上げた版で
/// 初めて読むときに、それまでのものを読んだとする(昔の分が、一度に出ないように)。
/// 出来事の名前は「何行目の何番目か」なので、足す種類は、1行の中で、前からある種類の後ろに並べる
const KINDS: u32 = 2;

/// その種類を数え始めた版
fn added(d: Did) -> u32 {
    match d {
        Did::StepStarted | Did::StepPassed | Did::StepFailed | Did::StepSkipped | Did::StepCut => 2,
        _ => 0,
    }
}

pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Marks>(0)
}

const FILE: &str = "read.json";

impl Marks {
    /// 読む。まだ無ければ None
    pub fn load(data: &Path) -> Result<Option<Marks>> {
        let Some(raw) = read_only(&data.join(FILE))? else { return Ok(None) };
        // 読めないまま書き直すと、読んだ所を失うので、断る
        serde_json::from_slice(&raw).map(Some).with_context(|| format!("{FILE} が読めない"))
    }

    pub fn save(&self, data: &Path) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = data.join(FILE);
        let tmp = path.with_extension("json.tmp");
        let _ = crate::discard::file(&tmp);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(&serde_json::to_vec(self)?)?;
        f.sync_all()?;
        crate::discard::swap(&tmp, &path).with_context(|| format!("{FILE} を書けない"))
    }

    /// `old` にだけある記録(いまは読めないもの)の印を、前のまま残す
    fn with(mut self, old: Marks) -> Marks {
        for (file, f) in old.files {
            self.files.entry(file).or_insert(f);
        }
        self.late.extend(old.late);
        self
    }

    fn has(&self, k: &Key) -> bool {
        self.files.get(&k.file).is_some_and(|f| k.line < f.upto || f.more.contains(&(k.line, k.nth)))
    }

    /// `all`(いまある出来事の全部)のうち、`read` が真のものだけを読んだとする印
    fn of(all: &[Key], read: impl Fn(&Key) -> bool) -> Marks {
        let mut by: BTreeMap<&str, Vec<&Key>> = BTreeMap::new();
        for k in all {
            by.entry(&k.file).or_default().push(k);
        }
        let mut files = BTreeMap::new();
        for (file, mut keys) in by {
            keys.sort();
            // 初めの読んでいないものの行まで。無ければ、最後の行の次
            let upto = keys.iter().find(|k| !read(k)).or(keys.last()).map_or(0, |k| k.line + u64::from(read(k)));
            let more = keys.iter().filter(|k| k.line >= upto && read(k)).map(|k| (k.line, k.nth)).collect();
            files.insert(file.to_string(), File { upto, more });
        }
        Marks { files, late: BTreeMap::new(), kinds: KINDS }
    }

    /// 頼まれたとおりに動かす。`all` は、いまある出来事の全部を、起きた順に
    fn act(&self, all: &[Key], act: &MarkAct) -> Result<Marks> {
        let known = |s: &str| -> Result<Key> {
            let k: Key = s.parse()?;
            all.contains(&k).then_some(k).with_context(|| format!("その出来事は無い: {s}"))
        };
        let place = |key: &str| -> Result<usize> {
            let k = known(key)?;
            all.iter().position(|a| *a == k).context("その出来事は無い")
        };
        Ok(match act {
            MarkAct::Read { keys } => {
                let more: BTreeSet<Key> = keys.iter().map(|k| known(k)).collect::<Result<_>>()?;
                Marks::of(all, |k| self.has(k) || more.contains(k))
            }
            MarkAct::Unread { keys } => {
                let back: BTreeSet<Key> = keys.iter().map(|k| known(k)).collect::<Result<_>>()?;
                Marks::of(all, |k| self.has(k) && !back.contains(k))
            }
            // 先に [`Shown::resolve`] で直す
            MarkAct::Rows { .. } => anyhow::bail!("行の名前を、出来事に直していない"),
            MarkAct::UnreadFrom { key } => {
                let after: BTreeSet<&Key> = all[place(key)?..].iter().collect();
                Marks::of(all, |k| self.has(k) && !after.contains(k))
            }
            MarkAct::ReadTo { key } => {
                let before: BTreeSet<&Key> = all[..=place(key)?].iter().collect();
                Marks::of(all, |k| self.has(k) || before.contains(k))
            }
        })
    }
}

/// 記録から読み出した出来事の全部(起きた順)と、読めなかった記録
pub struct All {
    list: Vec<(Key, Fact)>,
    /// 記録の名前と、読めないわけ
    unknown: Vec<(String, String)>,
    /// ものごとの、どのタスクのものか
    within: BTreeMap<Thing, Within>,
    /// タスクの題
    names: BTreeMap<String, Work>,
    /// チケットの題
    tickets: BTreeMap<String, Work>,
}

impl All {
    pub fn load(data: &Path) -> All {
        let (mut list, mut unknown) = (Vec::new(), Vec::new());
        let mut add = |file: String, facts: Result<Vec<Fact>>| match facts {
            Ok(facts) => {
                let mut before = (u64::MAX, 0);
                for f in facts {
                    before = if before.0 == f.line { (f.line, before.1 + 1) } else { (f.line, 0) };
                    list.push((Key { file: file.clone(), line: f.line, nth: before.1 }, f));
                }
            }
            Err(e) => unknown.push((file, format!("{e:#}"))),
        };
        let read = |p: &str| -> Result<Vec<u8>> {
            let mut raw = read_only(&data.join(p))?.unwrap_or_default();
            // 書きかけの最後の行は、書き終わってから数える
            raw.truncate(raw.iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1));
            Ok(raw)
        };
        let mut titles = Titles::default();
        let (mut copies, mut tasks) = (Copies::new(), BTreeMap::new());
        match names(&data.join("tasks"), "") {
            Ok(ids) => {
                for id in ids.into_iter().filter(|n| crate::task::valid_task_id(n)) {
                    let file = format!("tasks/{id}");
                    let raw = read(&format!("{file}/events.jsonl"));
                    let got = raw.and_then(|raw| crate::task::facts(&id, &raw, &mut copies, &mut tasks));
                    titles.learn(got.as_deref().unwrap_or_default());
                    add(file, got);
                }
            }
            Err(e) => add("tasks".into(), Err(e)),
        }
        let (mut works, mut made) = (BTreeMap::new(), BTreeMap::new());
        let tickets = read("tickets.jsonl").map(|raw| crate::ticket::facts(&raw, &mut works, &mut made));
        titles.learn(tickets.as_deref().unwrap_or_default());
        add("tickets".into(), tickets);
        let questions = read("questions.jsonl").map(|raw| crate::question::facts(&raw, &mut copies));
        add("questions".into(), questions);
        add("waits".into(), read("waits.jsonl").map(|raw| crate::waits::facts(&raw)));
        // 通知は、メインエージェントに、その役のあいだに届いたものだけ(ほかは、人に向けたものでない)
        let mut lost = Vec::new();
        let desks = read("sessions.jsonl").map(|raw| crate::session::desks(&raw, &mut lost));
        add("sessions".into(), desks.as_ref().map(|_| lost).map_err(|e| anyhow::anyhow!("{e:#}")));
        for (id, times) in desks.unwrap_or_default() {
            let raw = read(&format!("inbox/{id}.jsonl"));
            let got = raw.map(|raw| crate::store::facts(&id, &raw, &copies));
            // 読めない行は、いつのものか分からないことがあるので、役のあいだかを問わない
            let mine =
                |f: &Fact| f.did == Did::Unreadable || times.iter().any(|(from, to)| (*from..*to).contains(&f.at_ms));
            add(format!("inbox/{id}"), got.map(|v| v.into_iter().filter(mine).collect()));
        }
        // CI と通知の行には題が無いので、ほかの記録から足す
        for (_, f) in list.iter_mut().filter(|(_, f)| f.title.is_empty()) {
            f.title = titles.0.get(&f.thing).cloned().unwrap_or_default();
        }
        // 同じ時刻のものは、記録の名前と行の順(読むたびに並びが変わらないように)
        list.sort_by(|(a, x), (b, y)| (x.at_ms, a).cmp(&(y.at_ms, b)));
        let within = within(&list, &made);
        // チケットを受けたことのあるタスクの、どのチケットのものか分からない出来事を、はじめの仕事の名前で出さない(続けて別のチケットを
        // 進めていることがある)
        for t in within.values().filter(|w| w.ticket.is_some()).filter_map(|w| w.task.as_ref()) {
            if let Some(w) = tasks.get_mut(t) {
                w.title = UNSURE.into();
            }
        }
        All { within, names: tasks, tickets: works, list, unknown }
    }

    fn keys(&self) -> Vec<Key> {
        self.list.iter().map(|(k, _)| k.clone()).collect()
    }

    fn repo(&self, t: &Thing) -> Option<String> {
        let own = match t {
            // PR は、仕事とは別のリポジトリのこともあるので、URL を見る
            Thing::Pr(url) => pr_of(url).map(|(repo, _)| repo.to_string()),
            _ => None,
        };
        let w = self.within.get(t);
        let ticket = || Some(self.tickets.get(w?.ticket.as_ref()?)?.repo.clone());
        own.or_else(ticket).or_else(|| Some(self.names.get(w?.task.as_ref()?)?.repo.clone()))
    }

    pub fn since(&self, m: &Marks) -> Since {
        let mut dids: BTreeMap<&Thing, Vec<Did>> = BTreeMap::new();
        for (_, f) in &self.list {
            dids.entry(&f.thing).or_default().push(f.did);
        }
        let stands: BTreeMap<&Thing, Stand> = dids.into_iter().map(|(t, d)| (t, Stand::of(&d))).collect();
        let unread = self.list.iter().filter(|(k, _)| !m.has(k)).map(|(k, f)| Event {
            key: k.to_string(),
            at_ms: f.at_ms,
            thing: f.thing.clone(),
            did: f.did,
            title: f.title.clone(),
            note: f.note.clone(),
            task: self.within[&f.thing].task.clone(),
            ticket: self.within[&f.thing].ticket.clone(),
            repo: self.repo(&f.thing),
            stand: stands[&f.thing],
        });
        let unread: Vec<Event> = unread.collect();
        let of = |e: &Event| Some((e.task.clone()?, self.names.get(e.task.as_ref()?)?.clone()));
        let tasks = unread.iter().filter_map(of).collect();
        let of = |e: &Event| Some((e.ticket.clone()?, self.tickets.get(e.ticket.as_ref()?)?.clone()));
        let tickets = unread.iter().filter_map(of).collect();
        Since {
            unread,
            tasks,
            tickets,
            list: None,
            undo: None,
            unknown: self.unknown.iter().map(|(f, e)| format!("{f}: {e}")).collect(),
        }
    }
}

/// ものごとの、いちばん新しい題
#[derive(Default)]
struct Titles(BTreeMap<Thing, String>);

impl Titles {
    fn learn(&mut self, facts: &[Fact]) {
        self.0.extend(facts.iter().filter(|f| !f.title.is_empty()).map(|f| (f.thing.clone(), f.title.clone())));
    }
}

/// 人の答えを知らせる文(答えた出来事と同じことなので、通知としては数えない)
pub(crate) type Copies = BTreeSet<String>;

/// ものごとの、どのタスクの、どのチケットのものか。`made` は、タスクごとの、そのために立てたチケット
fn within(list: &[(Key, Fact)], made: &BTreeMap<String, String>) -> BTreeMap<Thing, Within> {
    let mut out: BTreeMap<Thing, Within> = BTreeMap::new();
    for (_, f) in list {
        let w = out.entry(f.thing.clone()).or_default();
        // 書いてない行(答え・CI の終わりなど)では、前の行で分かったことを消さない
        w.task = f.within.task.clone().or(w.task.take());
        w.ticket = f.within.ticket.clone().or(w.ticket.take());
    }
    let given: BTreeMap<String, String> = out
        .iter()
        .filter_map(|(t, w)| if let Thing::Ticket(id) = t { Some((id.clone(), w.task.clone()?)) } else { None })
        .collect();
    for (t, w) in &mut out {
        if let Thing::Task(id) = t {
            w.ticket = made.get(id).cloned();
        }
        w.task = w.task.take().or_else(|| given.get(w.ticket.as_ref()?).cloned());
    }
    out
}

/// フォルダの中のものの名前(`end` で終わるものから、`end` を取る)
fn names(dir: &Path, end: &str) -> Result<BTreeSet<String>> {
    let all = match std::fs::read_dir(dir) {
        Ok(all) => all.collect::<std::io::Result<Vec<_>>>()?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    Ok(all.iter().filter_map(|e| e.file_name().to_str()?.strip_suffix(end).map(str::to_string)).collect())
}

/// 記録 `file` の行(番号と中身)。版が `version` でない行と読めない行は、[`Did::Unreadable`] として `lost` に足す
pub(crate) fn rows<T: serde::de::DeserializeOwned>(
    file: &str,
    raw: &[u8],
    version: u32,
    lost: &mut Vec<Fact>,
) -> Vec<(u64, T)> {
    let (mut out, mut last) = (Vec::new(), 0);
    for (l, line) in raw.split(|&c| c == b'\n').zip(0..).filter(|(l, _)| !l.is_empty()) {
        // 時刻も読めなければ、前の行と同じとする
        let v: serde_json::Value = serde_json::from_slice(l).unwrap_or_default();
        last = v["at_ms"].as_u64().unwrap_or(last);
        let known = v["v"] == version;
        match serde_json::from_slice(l).ok().filter(|_| known) {
            Some(one) => out.push((line, one)),
            None => lost.push(Fact {
                line,
                at_ms: last,
                thing: Thing::Row(format!("{file}:{line}")),
                did: Did::Unreadable,
                title: String::new(),
                note: None,
                within: Within::default(),
            }),
        }
    }
    out
}

/// まだ読んでいない出来事。印がまだ無ければ、いまあるものは全部読んだとして始める(これまでの全部が、一度に出ないように)
pub fn look(data: &Path) -> Result<Since> {
    let all = All::load(data);
    Ok(all.since(&marks(data, &all)?))
}

fn marks(data: &Path, all: &All) -> Result<Marks> {
    let bad = |name: &str| all.unknown.iter().any(|(f, _)| f == name);
    let m = match Marks::load(data)? {
        Some(m) if m.kinds >= KINDS && m.late.keys().all(|f| bad(f)) => return Ok(m),
        Some(mut m) => {
            // 使い始めたときに読めなかったものが、読めるようになった。フォルダごと読めなかったなら、その中の全部
            let (late, ready): (BTreeMap<_, _>, BTreeMap<_, _>) =
                std::mem::take(&mut m.late).into_iter().partition(|(f, _)| bad(f));
            let begun = |f: &str| {
                let dir = if f.starts_with("inbox/") { "sessions" } else { f.split('/').next().unwrap_or(f) };
                ready.get(f).or(ready.get(dir)).copied()
            };
            let new_kind = |f: &Fact| added(f.did) > m.kinds;
            let old = all.list.iter().filter(|(k, f)| new_kind(f) || begun(&k.file).is_some_and(|at| f.at_ms <= at));
            let old: BTreeSet<&Key> = old.map(|(k, _)| k).collect();
            let new = Marks::of(&all.keys(), |k| m.has(k) || old.contains(k));
            Marks { late, ..new.with(m) }
        }
        None => {
            let now = crate::store::now_ms();
            let late = all.unknown.iter().map(|(f, _)| (f.clone(), now)).collect();
            Marks { late, ..Marks::of(&all.keys(), |_| true) }
        }
    };
    m.save(data)?;
    Ok(m)
}

/// 印を動かして、残ったものを返す
pub fn mark(data: &Path, act: &MarkAct) -> Result<Since> {
    let all = All::load(data);
    let old = marks(data, &all)?;
    let now = old.act(&all.keys(), act)?;
    let undo = all.list.iter().find(|(k, _)| !old.has(k) && now.has(k)).map(|(k, _)| k.to_string());
    Ok(Since { undo, ..keep(data, &all, old, now)? })
}

/// 人が `thing` に直に手を付けた(答えた・選んだ・取りやめた)。そこまでの、そのものの出来事を読んだとする。質問は、答えたところまで
/// (そのあとに聞き直したものは残す)。同じチケットのことで届いた通知は、見たとは限らないので残す
pub fn touched(data: &Path, thing: &Thing) -> Result<Since> {
    let all = All::load(data);
    let old = marks(data, &all)?;
    let mut mine: Vec<&(Key, Fact)> =
        all.list.iter().filter(|(_, f)| f.thing == *thing && f.did != Did::Noticed).collect();
    if let Thing::Ask(_) = thing {
        mine.truncate(mine.iter().rposition(|(_, f)| f.did == Did::Answered).map_or(0, |i| i + 1));
    }
    let mine: BTreeSet<&Key> = mine.into_iter().map(|(k, _)| k).collect();
    let now = Marks::of(&all.keys(), |k| old.has(k) || mine.contains(k));
    keep(data, &all, old, now)
}

fn keep(data: &Path, all: &All, old: Marks, now: Marks) -> Result<Since> {
    let now = now.with(old);
    now.save(data)?;
    Ok(all.since(&now))
}

/// 人に見せる。`task` があれば、そのタスクのものだけを出す。`open` なら、まとめた行の中と、もとの出来事の全部も出す
pub fn print(s: &Since, task: Option<&str>, open: bool) {
    use crate::visible_line;
    let groups = digest(s, task);
    let all: usize = groups.iter().map(|g| g.events().count()).sum();
    println!("読んでいない出来事: {all} 件({} 行にまとめた)", groups.len());
    let quoted = |t: &str| if t.is_empty() { String::new() } else { format!("「{}」", visible_line(t)) };
    let named = |n: String| s.list.map_or(n.clone(), |at| format!("{n}@{at}"));
    let line = |e: &Event| {
        let note = e.note.as_ref().map(|n| format!(" — {}", visible_line(n))).unwrap_or_default();
        // 出来事の名前は、--unread-from で戻すときに使う
        let key = if open { format!("\t{}", e.key) } else { String::new() };
        format!("{} {}{note}{key}", crate::routine::clock(e.at_ms), e.did.label())
    };
    let row = |r: &Row, pad: &str, of: Option<&Work>| {
        let of = of.map(|t| format!("({} の{})", visible_line(&t.repo), quoted(&t.title))).unwrap_or_default();
        println!("{pad}- {}{}{of}\t{}", visible_line(&r.label()), quoted(&r.title), named(r.name()));
        let (n, last) = (r.events.len(), r.events.last());
        if open || n == 1 {
            r.events.iter().for_each(|e| println!("{pad}    {}", line(e)));
        } else if let Some(last) = last {
            // 起きたことは、数でなく並びで見せる
            let did: Vec<_> = r.events.iter().map(|e| e.did.label()).collect();
            println!("{pad}    {n} 件: {}\n{pad}    いちばん新しい: {}", did.join(" → "), line(last));
        }
    };
    let mut stand = None;
    for g in &groups {
        if stand != Some(g.stand) {
            println!("\n{}", g.stand.label());
            stand = Some(g.stand);
        }
        let work = s.work(g.ticket.as_ref(), g.task.as_ref());
        if !g.folded {
            // 仕事に入れずに出す行は、どの仕事のものかを添える
            let of = work.filter(|w| task.is_none() && w.title != g.title);
            g.rows.iter().for_each(|r| row(r, "", of));
            continue;
        }
        let repo = work.map(|w| format!("({})", visible_line(&w.repo)));
        println!("- 仕事{}{}\t{}", quoted(&g.title), repo.unwrap_or_default(), named(g.name()));
        println!("    {} 件: {}", g.events().count(), visible_line(&g.summary()));
        if open {
            g.rows.iter().for_each(|r| row(r, "    ", None));
        }
    }
    println!();
    for u in &s.unknown {
        println!("読めない記録(ここの出来事は、上に入っていない): {}", visible_line(u));
    }
    println!("({MISSING})");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-since-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("tasks/t-1")).unwrap();
        d
    }

    fn add(d: &Path, file: &str, lines: &[serde_json::Value]) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(d.join(file)).unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
    }

    const PR: &str = "https://github.com/o/r/pull/7";

    fn sample(d: &Path) {
        add(
            d,
            "tasks/t-1/events.jsonl",
            &[
                json!({"v": 1, "at_ms": 1, "t": "created", "title": "仕事", "repo": "/r", "base": "main",
                    "start": "origin/main", "branch": "b", "worktree": "/w"}),
                json!({"v": 1, "at_ms": 2, "t": "pr_planned", "n": 1, "title": "直す"}),
                json!({"v": 1, "at_ms": 3, "t": "pr_linked", "n": 1, "url": PR, "state": "open", "head": "a"}),
                // head が動いただけのものは、開いたとは言わない
                json!({"v": 1, "at_ms": 4, "t": "pr_seen", "n": 1, "state": "open", "head": "b"}),
                json!({"v": 1, "at_ms": 9, "t": "pr_seen", "n": 1, "state": "merged"}),
            ],
        );
        add(
            d,
            "waits.jsonl",
            &[
                json!({"v": 1, "at_ms": 5, "t": "waiting", "task": "t-1", "on": []}),
                json!({"v": 1, "at_ms": 6, "t": "ci_ended", "url": PR, "end": "failed", "mark": "a ng []"}),
                json!({"v": 1, "at_ms": 7, "t": "ci_ended", "url": PR, "end": "passed", "mark": "b ok"}),
            ],
        );
    }

    fn seen(s: &Since) -> Vec<(u64, Did)> {
        s.unread.iter().map(|e| (e.at_ms, e.did)).collect()
    }

    #[test]
    fn events_are_read_from_the_records_in_order_with_a_failed_ci() {
        let d = tmp("order");
        sample(&d);
        let all = All::load(&d).since(&Marks::default());
        use Did::*;
        assert_eq!(seen(&all), [(1, TaskStarted), (3, PrOpened), (6, CiFailed), (7, CiPassed), (9, PrMerged)]);
        // CI の行には題が無いので、タスクの記録から足す
        assert!(all.unread[1..].iter().all(|e| e.title == "直す" && e.thing == Thing::Pr(PR.into())), "{all:?}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn nothing_is_ever_marked_read_without_a_row_level_act() {
        let d = tmp("acts");
        // 入れたばかりのときは、それまでの全部を読んだとして始める
        sample(&d);
        assert_eq!(look(&d).unwrap().unread, []);
        add(&d, "waits.jsonl", &[1, 2, 3].map(|i| {
            json!({"v": 1, "at_ms": 10 + i, "t": "ci_ended", "url": PR, "end": "passed", "mark": i.to_string()})
        }));
        // 何度見ても、減らない
        let first = look(&d).unwrap();
        assert_eq!((first.unread.len(), look(&d).unwrap()), (3, first.clone()));
        let key = |i: usize| first.unread[i].key.clone();
        // 飛び飛びに読んだら、間のものは残る
        let left = mark(&d, &MarkAct::Read { keys: vec![key(0), key(2)] }).unwrap();
        assert_eq!(left.unread, [first.unread[1].clone()]);
        assert_eq!((look(&d).unwrap().unread, left.undo), (left.unread, Some(key(0))));
        // ここから読んでいないことに戻す
        assert_eq!(mark(&d, &MarkAct::UnreadFrom { key: key(1) }).unwrap().unread, first.unread[1..]);
        assert_eq!(mark(&d, &MarkAct::ReadTo { key: key(1) }).unwrap().unread, first.unread[2..]);
        assert!(mark(&d, &MarkAct::ReadTo { key: "waits:99.0".into() }).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_read_mark_file_holds_only_event_ids() {
        let d = tmp("history");
        sample(&d);
        look(&d).unwrap();
        let read = || std::fs::read_to_string(d.join(FILE)).unwrap();
        // 行の番号だけで、時刻は無い。読んだり戻したりしても、増えない
        let start = read();
        assert_eq!(start, r#"{"files":{"tasks/t-1":{"upto":5},"waits":{"upto":3}},"kinds":2}"#);
        let all = All::load(&d).keys();
        for _ in 0..3 {
            mark(&d, &MarkAct::UnreadFrom { key: all[0].to_string() }).unwrap();
            mark(&d, &MarkAct::ReadTo { key: all.last().unwrap().to_string() }).unwrap();
        }
        assert_eq!(read(), start);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_half_written_line_waits_and_an_unreadable_record_is_told() {
        let d = tmp("half");
        sample(&d);
        look(&d).unwrap();
        // 書きかけの行は、書き終わってから出る
        let line = json!({"v": 1, "at_ms": 20, "t": "ci_ended", "url": PR, "end": "failed", "mark": "z"}).to_string();
        let path = d.join("waits.jsonl");
        let was = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{was}{line}")).unwrap();
        assert_eq!(look(&d).unwrap().unread, []);
        std::fs::write(&path, format!("{was}{line}\n")).unwrap();
        assert_eq!(seen(&look(&d).unwrap()), [(20, Did::CiFailed)]);
        // 作る前の行がある壊れた記録は、黙って抜かさず、読めないと言う
        std::fs::create_dir_all(d.join("tasks/t-2")).unwrap();
        add(&d, "tasks/t-2/events.jsonl", &[json!({"v": 1, "at_ms": 1, "t": "done"})]);
        let s = look(&d).unwrap();
        assert!(s.unknown.len() == 1 && s.unknown[0].starts_with("tasks/t-2"), "{s:?}");
        // 印のファイルが壊れていれば、書き直さずに断る
        std::fs::write(d.join(FILE), "{").unwrap();
        assert!(look(&d).is_err() && std::fs::read_to_string(d.join(FILE)).unwrap() == "{");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 役 `role`(無しなら外す)を付けた行
    fn role(at_ms: u64, id: &str, role: serde_json::Value) -> serde_json::Value {
        json!({"v": 1, "at_ms": at_ms, "t": "role", "id": id, "role": role})
    }

    fn notice(seq: u64, at_ms: u64, from: &str, body: &str) -> serde_json::Value {
        json!({"v": 1, "t": "notice", "seq": seq, "from": from, "kind": "info", "body": body, "at_ms": at_ms})
    }

    #[test]
    fn only_notices_that_came_while_it_was_the_main_agent_count() {
        let d = tmp("roles");
        std::fs::create_dir_all(d.join("inbox")).unwrap();
        let desk = json!("desk");
        let rows = [
            role(10, "a", desk.clone()),
            role(20, "b", json!("lead")),
            role(30, "b", desk),
            role(50, "c", json!("lead")),
        ];
        add(&d, "sessions.jsonl", &rows);
        let told =
            |at: &[u64]| -> Vec<_> { at.iter().zip(0..).map(|(at, i)| notice(i, *at, "x", "済んだ")).collect() };
        add(&d, "inbox/a.jsonl", &told(&[5, 15, 35]));
        add(&d, "inbox/b.jsonl", &told(&[15, 25, 35, 55]));
        add(&d, "inbox/c.jsonl", &told(&[55]));
        let got = All::load(&d).since(&Marks::default());
        assert_eq!(
            got.unread.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(),
            ["inbox/a:1.0", "inbox/b:2.0", "inbox/b:3.0"]
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_line_this_version_cannot_read_is_told_once() {
        let d = tmp("newer");
        sample(&d);
        look(&d).unwrap();
        let newer =
            [json!({"v": 1, "at_ms": 30, "t": "from_the_future"}), json!({"v": 99, "at_ms": 31, "t": "waiting"})];
        add(&d, "waits.jsonl", &newer);
        let s = look(&d).unwrap();
        assert_eq!(seen(&s), [(30, Did::Unreadable), (31, Did::Unreadable)]);
        assert_eq!(mark(&d, &MarkAct::ReadTo { key: s.unread[1].key.clone() }).unwrap().unread, []);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_answer_and_its_copy_are_one_event() {
        let d = tmp("copy");
        std::fs::create_dir_all(d.join("inbox")).unwrap();
        add(&d, "sessions.jsonl", &[role(1, "a", json!("desk"))]);
        let ask = |id: &str| json!({"v": 1, "at_ms": 2, "t": "asked", "id": id, "by": "a", "question": "どちら", "choices": []});
        let answer = |id: &str| {
            json!({"v": 1, "at_ms": 3, "t": "answered", "id": id,
                "answer": {"ask": id, "question": "どちら", "choice": "1", "label": "あ", "screen": true}})
        };
        let told = json!({"v": 1, "at_ms": 4, "t": "told", "id": "q-1", "told": {"to": "a", "upto": 4}});
        add(&d, "questions.jsonl", &[ask("q-1"), ask("q-2"), answer("q-1"), answer("q-2"), told]);
        // 0 と 1 は、答えから作った文と同じ写し。2 は、答えていない質問のもの。3 は、伝えた番号(`upto`)がずれて指した、別の報告
        let body = |id: &str| format!("聞いたこと({id})に、人が答えた。\n聞いたこと:どちら\n答え:あ");
        let rows = [
            notice(0, 4, "human", &body("q-1")),
            notice(1, 5, "human", &body("q-2")),
            notice(2, 6, "human", &body("q-3")),
            notice(3, 7, "claude-b", "報告"),
        ];
        add(&d, "inbox/a.jsonl", &rows);
        let got = All::load(&d).since(&Marks::default());
        let kinds: Vec<Did> = got.unread.iter().map(|e| e.did).collect();
        assert_eq!(kinds, [Did::Asked, Did::Asked, Did::Answered, Did::Answered, Did::Noticed, Did::Noticed]);
        assert_eq!([&got.unread[4].key, &got.unread[5].key], ["inbox/a:2.0", "inbox/a:3.0"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_question_put_back_to_the_human_is_a_new_event() {
        let d = tmp("again");
        sample(&d);
        look(&d).unwrap();
        // マージされずに閉じた PR のことは、はじめはタスクリードが決める
        let ask = "t-1/pr-2";
        let rows = [
            json!({"v": 1, "at_ms": 20, "t": "pr_planned", "n": 2, "title": "次"}),
            json!({"v": 1, "at_ms": 21, "t": "pr_linked", "n": 2, "url": "u", "state": "closed"}),
            json!({"v": 1, "at_ms": 22, "t": "answered",
                "answer": {"ask": ask, "question": "どうする", "choice": "other", "label": "文", "text": "何のため?", "screen": true},
                "then": [{"t": "heard", "ask": ask, "text": "何のため?"}]}),
        ];
        add(&d, "tasks/t-1/events.jsonl", &rows);
        use Did::*;
        assert_eq!(seen(&look(&d).unwrap()), [(21, PrClosed), (21, AskedAgent), (22, Answered)]);
        // 返事を添えて出し直したら、同じ ID でも、また聞いたことになる。前の答えに付ける印では、読んだことにならない
        add(
            &d,
            "tasks/t-1/events.jsonl",
            &[json!({"v": 1, "at_ms": 23, "t": "replied", "ask": ask, "note": "こうです"})],
        );
        let left = touched(&d, &Thing::Ask(ask.into())).unwrap();
        assert_eq!(seen(&left), [(21, PrClosed), (23, Asked)]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn touching_a_ticket_leaves_the_reports_about_it_unread() {
        let d = tmp("reports");
        std::fs::create_dir_all(d.join("inbox")).unwrap();
        add(&d, "sessions.jsonl", &[role(1, "a", json!("desk"))]);
        look(&d).unwrap();
        let mut report = notice(0, 5, "claude-b", "データが消えるおそれがある");
        // チケットの無い報告は、送ったタスクのものとする
        let mut other = notice(1, 5, "claude-b", "済んだ");
        other["about"] = json!("t-1");
        report["ticket"] = json!("tk-1");
        add(&d, "inbox/a.jsonl", &[report, other]);
        let left = touched(&d, &Thing::Ticket("tk-1".into())).unwrap();
        assert_eq!(seen(&left), [(5, Did::Noticed), (5, Did::Noticed)]);
        assert_eq!(left.unread[1].task.as_deref(), Some("t-1"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_record_unreadable_at_the_start_does_not_block_the_rest() {
        let d = tmp("late");
        sample(&d);
        let path = d.join("tasks/t-1/events.jsonl");
        let good = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, "{\"v\": 1, \"at_ms\": 1, \"t\": \"done\"}\n").unwrap();
        // 読めないものがあっても始められ、ほかの出来事は出る
        let s = look(&d).unwrap();
        assert_eq!((s.unread.len(), s.unknown.len()), (0, 1));
        let end = json!({"v": 1, "at_ms": 20, "t": "ci_ended", "url": PR, "end": "failed", "mark": "z"});
        add(&d, "waits.jsonl", &[end]);
        assert_eq!(seen(&look(&d).unwrap()), [(20, Did::CiFailed)]);
        // 読めるようになっても、使い始める前のものは出さない。使い始めたあと、読めないあいだに起きたものは出る
        let after = json!({"v": 1, "at_ms": u64::MAX / 2, "t": "done"});
        let good = format!("{good}{after}\n");
        std::fs::write(&path, good).unwrap();
        assert_eq!(seen(&look(&d).unwrap()), [(20, Did::CiFailed), (u64::MAX / 2, Did::TaskDone)]);
        add(&d, "tasks/t-1/events.jsonl", &[json!({"v": 1, "at_ms": 21, "t": "pr_seen", "n": 1, "state": "closed"})]);
        assert!(look(&d).unwrap().unread.iter().any(|e| e.did == Did::PrClosed));
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn ev(i: usize, thing: Thing, did: Did) -> Event {
        Event {
            key: format!("f:{i}.0"),
            at_ms: i as u64,
            thing,
            did,
            title: format!("題 {i}"),
            note: None,
            task: None,
            ticket: None,
            repo: None,
            stand: Stand::Going,
        }
    }

    /// 決まった並びで、ものと起きたことを混ぜた出来事
    fn mixed() -> Vec<Event> {
        use Did::*;
        let all = [
            PrOpened,
            CiFailed,
            CiPassed,
            CiBlocked,
            PrMerged,
            PrClosed,
            PrDropped,
            TicketWritten,
            TicketEdited,
            TicketPicked,
            TicketBack,
            TicketReturned,
            TicketGiven,
            TicketDone,
            TicketCancelled,
            Asked,
            AskedAgent,
            Answered,
            AskGone,
            StepStarted,
            StepPassed,
            StepFailed,
            StepSkipped,
            StepCut,
            TaskStarted,
            TaskDone,
            TaskClosed,
            Noticed,
            Unreadable,
        ];
        let thing = |n: usize| match n % 5 {
            0 => Thing::Pr((n % 3).to_string()),
            1 => Thing::Ticket((n % 4).to_string()),
            2 => Thing::Ask((n % 2).to_string()),
            3 => Thing::Notice(n.to_string()),
            _ => Thing::Row(n.to_string()),
        };
        stood((0..400).map(|i| ev(i, thing(i * 7 + i / 11), all[(i * 13 + i / 7) % all.len()])).collect())
    }

    #[test]
    fn every_event_since_the_last_read_appears_exactly_once() {
        let all = mixed();
        let rows = fold(&all);
        assert!(rows.len() < all.len() / 2, "まとまっていない: {}", rows.len());
        let mut out: Vec<Event> = rows.iter().flat_map(|r| r.events.clone()).collect();
        out.sort_by_key(|e| e.at_ms);
        assert_eq!(out, all);
        // 同じものは、2行に分かれない
        let things: BTreeSet<_> = rows.iter().map(|r| &r.thing).collect();
        assert_eq!(things.len(), rows.len());
        assert_eq!(fold(&[]), []);
    }

    #[test]
    fn events_about_one_pr_are_folded_into_one_row_in_order() {
        use Did::*;
        let (pr, other) = (Thing::Pr("7".into()), Thing::Ticket("a".into()));
        let all = [
            ev(1, pr.clone(), PrOpened),
            ev(2, other, TicketGiven),
            ev(3, pr.clone(), CiFailed),
            ev(4, pr.clone(), CiPassed),
        ];
        let rows = fold(&stood(all.into()));
        let row = rows.iter().find(|r| r.thing == pr).unwrap();
        assert_eq!(row.events.iter().map(|e| e.did).collect::<Vec<_>>(), [PrOpened, CiFailed, CiPassed]);
        // 題は新しいほう。落ちたあとに通っていれば、失敗とは言わない
        assert_eq!((row.title.as_str(), row.stand, rows.len()), ("題 4", Stand::Going, 2));
    }

    #[test]
    fn a_folded_row_opens_to_every_original_event() {
        let all = mixed();
        let s = since(all.clone());
        let mut shown = Shown::default();
        let n = shown.add(digest(&s, None));
        let at = |name: String| format!("{name}@{n}");
        for r in &fold(&all) {
            let mine: Vec<Event> = all.iter().filter(|e| e.thing == r.thing).cloned().collect();
            assert_eq!(r.events, mine);
            assert_eq!(shown.keys(&[at(r.name())], false).unwrap(), keys(&mine));
        }
        // 「ここまで」は、出した順
        let groups = digest(&s, None);
        let upto = keys(groups[..3].iter().flat_map(Group::events));
        assert_eq!(shown.keys(&[at(groups[2].name())], true).unwrap(), upto);
        assert!(shown.keys(&[at("pr:無い".into())], false).is_err());
    }

    #[test]
    fn what_happened_after_the_list_was_shown_stays_unread() {
        use Did::*;
        let (x, y) = (Thing::Pr("x".into()), Thing::Pr("y".into()));
        let mut all = vec![ev(1, y.clone(), PrOpened), ev(2, x.clone(), PrOpened), ev(3, x, PrMerged)];
        let mut shown = Shown::default();
        // 終わった x、進んでいる y の順に見せた
        let first = shown.add(digest(&since(all.clone()), None));
        // そのあと y もマージされ、上に出る質問が来た。いま並べ直すと y が先になっても、見せた順のまま
        all.extend([ev(4, y, PrMerged), ev(5, Thing::Ask("q".into()), Asked)]);
        let second = shown.add(digest(&since(all), None));
        let name = |n: &str, at: u64| [format!("{n}@{at}")];
        assert_eq!(shown.keys(&name("pr:x", first), true).unwrap(), ["f:2.0", "f:3.0"]);
        assert_eq!(shown.keys(&name("pr:y", first), false).unwrap(), ["f:1.0"]);
        assert_eq!(shown.keys(&name("pr:y", second), false).unwrap(), ["f:1.0", "f:4.0"]);
        // いつの一覧か分からない名前と、もう覚えていない一覧の名前は断る
        assert!(shown.keys(&["pr:y".into()], false).is_err());
        for _ in 0..LISTS {
            shown.add(Vec::new());
        }
        assert!(shown.keys(&name("pr:x", first), false).is_err());
    }

    #[test]
    fn a_question_no_longer_shown_to_the_human_is_not_waiting() {
        let mut s = two_tasks();
        s.asked(&["q".to_string()].into());
        assert_eq!(digest(&s, None)[0].stand, Stand::Waiting);
        // 引っ込めた・聞いたセッションが終わった
        s.asked(&BTreeSet::new());
        assert!(digest(&s, None).iter().all(|g| g.stand != Stand::Waiting));
        // 記録では人の番でなくても、画面で人に出していれば、待っている
        s.asked(&["q".to_string()].into());
        assert_eq!(digest(&s, None)[0].name(), "ask:q");
    }

    #[test]
    fn a_ci_end_written_after_the_merge_does_not_reopen_the_pr() {
        use Did::*;
        assert_eq!(Stand::of(&[PrOpened, PrMerged, CiFailed]), Stand::Done);
        assert_eq!(Stand::of(&[PrOpened, PrClosed, CiPassed]), Stand::Failed);
        assert_eq!(Stand::of(&[PrOpened, PrClosed, PrOpened, CiPassed]), Stand::Going);
        assert_eq!(Stand::of(&[CiFailed]), Stand::Failed);
    }

    #[test]
    fn a_finished_thing_stays_finished_after_its_end_is_read() {
        let d = tmp("ended");
        std::fs::create_dir_all(d.join("inbox")).unwrap();
        add(&d, "sessions.jsonl", &[role(1, "a", json!("desk"))]);
        let ticket = json!({"id": "tk-1", "title": "題", "repo": "/r", "state": "todo", "by": "a", "priority": "normal", "at_ms": 2, "created_ms": 2});
        let moved = |at: u64, to: &str| json!({"v": 1, "at_ms": at, "t": "moved", "id": "tk-1", "moved": {"to": to, "at_ms": at}});
        let rows = [
            json!({"v": 1, "at_ms": 2, "t": "created", "ticket": ticket}),
            moved(3, "assigned"),
            moved(4, "todo"),
            moved(5, "done"),
        ];
        add(&d, "tickets.jsonl", &rows);
        let all = All::load(&d).since(&Marks::default());
        // タスクリードから戻ったものを、人が決めたことにしない
        assert_eq!(seen(&all)[1..], [(3, Did::TicketGiven), (4, Did::TicketReturned), (5, Did::TicketDone)]);
        look(&d).unwrap();
        let mut report = notice(0, 6, "claude-b", "済んだ");
        report["ticket"] = json!("tk-1");
        add(&d, "inbox/a.jsonl", &[report]);
        let s = look(&d).unwrap();
        assert_eq!((seen(&s), s.unread[0].stand), (vec![(6, Did::Noticed)], Stand::Done));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn waiting_for_the_human_comes_first() {
        use Did::*;
        let t = |n: &str| Thing::Ask(n.into());
        let all = [
            ev(1, t("進む"), AskedAgent),
            ev(2, t("済み"), Answered),
            ev(3, t("失敗"), CiFailed),
            ev(4, t("待ち"), Asked),
            ev(5, t("済み2"), PrMerged),
            ev(6, t("待ち2"), Asked),
        ];
        let order: Vec<Thing> = fold(&stood(all.into())).into_iter().map(|r| r.thing).collect();
        assert_eq!(order, ["待ち", "待ち2", "失敗", "済み", "済み2", "進む"].map(t));
        // 済んだものにあとから報告が届いても、済んだまま
        let done = [ev(1, t("a"), TicketDone), ev(2, t("a"), Noticed), ev(3, t("b"), Noticed)];
        assert_eq!(fold(&stood(done.into())).iter().map(|r| r.stand).collect::<Vec<_>>(), [Stand::Done, Stand::Going]);
        let mixed = fold(&mixed());
        assert!(mixed.is_sorted_by_key(|r| r.stand));
    }

    /// いまの様子を、本体と同じに、起きた全部から付ける
    fn stood(mut all: Vec<Event>) -> Vec<Event> {
        for i in 0..all.len() {
            let dids: Vec<Did> = all.iter().filter(|e| e.thing == all[i].thing).map(|e| e.did).collect();
            all[i].stand = Stand::of(&dids);
        }
        all
    }

    fn since(unread: Vec<Event>) -> Since {
        let unread = stood(unread);
        let work = |title: &str| Work { title: title.into(), repo: "app".into() };
        let tasks = [("t-1".to_string(), work("検索")), ("t-2".into(), work("片付け"))];
        Since { unread, tasks: tasks.into(), tickets: BTreeMap::new(), list: None, undo: None, unknown: Vec::new() }
    }

    #[test]
    fn one_task_carries_no_ticket_of_another() {
        let of = |i, t: &str, k: &str| Event {
            task: Some(t.into()),
            ticket: Some(k.into()),
            ..ev(i, Thing::Pr(k.into()), Did::PrOpened)
        };
        let mut s = since(vec![of(1, "t-1", "tk-1"), of(2, "t-2", "tk-2")]);
        let work = |title: &str| Work { title: title.into(), repo: "app".into() };
        s.tickets = [("tk-1".to_string(), work("検索")), ("tk-2".into(), work("片付け"))].into();
        s.only(Some("t-1"));
        assert_eq!(s.tickets.keys().collect::<Vec<_>>(), ["tk-1"]);
        assert_eq!(s.tasks.keys().collect::<Vec<_>>(), ["t-1"]);
        assert_eq!(s.unread.len(), 1);
    }

    /// 2つのタスクと、どのタスクのものでもない通知
    fn two_tasks() -> Since {
        use Did::*;
        let of = |i, thing, did, t: &str| Event { task: Some(t.into()), ..ev(i, thing, did) };
        let (pr, step, ask) =
            (|n: &str| Thing::Pr(n.into()), |n: &str| Thing::Step(n.into()), |n: &str| Thing::Ask(n.into()));
        since(vec![
            of(1, pr("ok"), PrOpened, "t-1"),
            of(2, step("t-1/impl"), StepPassed, "t-1"),
            of(3, pr("bad"), PrOpened, "t-1"),
            of(4, pr("bad"), CiFailed, "t-1"),
            of(5, ask("q"), Asked, "t-1"),
            of(6, pr("ok"), PrMerged, "t-1"),
            of(7, pr("other"), PrMerged, "t-2"),
            ev(8, Thing::Notice("n".into()), Noticed),
            of(9, step("t-1/review"), StepStarted, "t-1"),
        ])
    }

    #[test]
    fn a_task_is_one_row_at_the_top_level() {
        let s = two_tasks();
        let g = digest(&s, None);
        let names: Vec<String> = g.iter().map(Group::name).collect();
        assert_eq!(names, ["ask:q", "pr:bad", "task:t-2", "notice:n", "task:t-1"]);
        assert_eq!((g[4].title.as_str(), g[4].summary().as_str()), ("検索", "PR 1・題 9:始めた"));
        // どの出来事も、ちょうど1つの行にある
        let mut at: Vec<u64> = g.iter().flat_map(Group::events).map(|e| e.at_ms).collect();
        at.sort();
        assert_eq!(at, (1..=9).collect::<Vec<_>>());
        // タスクだけを見るときは、開いたものと同じ行が並ぶ
        let one = digest(&s, Some("t-1"));
        assert!(one.iter().all(|g| !g.folded && g.rows.len() == 1));
        let names: Vec<String> = one.iter().map(Group::name).collect();
        assert_eq!(names, ["ask:q", "pr:bad", "step:t-1/impl", "pr:ok", "step:t-1/review"]);
    }

    #[test]
    fn waiting_and_failed_events_are_never_inside_a_folded_row() {
        for g in digest(&two_tasks(), None).iter().filter(|g| g.folded) {
            assert!(g.rows.iter().all(|r| matches!(r.stand, Stand::Done | Stand::Going)), "{g:?}");
        }
        // タスクの数を変えても、答えを待つものと失敗は、必ず別の行で、いちばん上
        let mut all = mixed();
        all.iter_mut().enumerate().for_each(|(i, e)| e.task = (i % 4 > 0).then(|| format!("t-{}", i % 4)));
        let g = digest(&since(all.clone()), None);
        assert_eq!(g.iter().map(|g| g.events().count()).sum::<usize>(), all.len());
        assert!(g.is_sorted_by_key(|g| g.stand));
        assert!(g.iter().all(|g| !g.folded || g.stand > Stand::Failed));
    }

    #[test]
    fn marking_a_folded_row_marks_its_events() {
        let mut shown = Shown::default();
        let n = shown.add(digest(&two_tasks(), None));
        let mut keys = shown.keys(&[format!("task:t-1@{n}")], false).unwrap();
        keys.sort();
        assert_eq!(keys, ["f:1.0", "f:2.0", "f:6.0", "f:9.0"]);
        // 中の1行だけを指すこともできる
        assert_eq!(shown.keys(&[format!("step:t-1/impl@{n}")], false).unwrap(), ["f:2.0"]);
    }

    #[test]
    fn marking_a_task_row_leaves_its_waiting_events_unread() {
        let mut s = two_tasks();
        let mut shown = Shown::default();
        let n = shown.add(digest(&s, None));
        let keys = shown.keys(&[format!("task:t-1@{n}")], false).unwrap();
        s.unread.retain(|e| !keys.contains(&e.key));
        let left: Vec<String> = digest(&s, None).iter().map(Group::name).collect();
        assert_eq!(left, ["ask:q", "pr:bad", "task:t-2", "notice:n"]);
    }

    #[test]
    fn the_steps_of_a_task_and_its_ticket_belong_to_it() {
        let d = tmp("steps");
        sample(&d);
        let def = "[[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n";
        let flow = |at: u64, flow: serde_json::Value| json!({"v": 1, "at_ms": at, "t": "flow", "flow": flow});
        let next = json!({"to": "finish"});
        let rows = [
            flow(20, json!({"k": "started", "name": "w", "def": def, "first": "impl"})),
            flow(21, json!({"k": "run", "n": 1, "head": "a"})),
            flow(22, json!({"k": "ended", "n": 1, "result": "passed", "next": next})),
        ];
        add(&d, "tasks/t-1/events.jsonl", &rows);
        let s = All::load(&d).since(&Marks::default());
        let steps: Vec<&Event> = s.unread.iter().filter(|e| matches!(e.thing, Thing::Step(_))).collect();
        assert_eq!(
            steps.iter().map(|e| (e.at_ms, e.did)).collect::<Vec<_>>(),
            [(21, Did::StepStarted), (22, Did::StepPassed)]
        );
        assert_eq!(s.tasks["t-1"], Work { title: "仕事".into(), repo: "r".into() });
        // CI の終わりの行には無いが、PR から分かる
        assert!(s.unread.iter().all(|e| e.task.as_deref() == Some("t-1")), "{:?}", s.unread);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_broken_first_line_in_the_inbox_is_told() {
        let d = tmp("broken");
        std::fs::create_dir_all(d.join("inbox")).unwrap();
        add(&d, "sessions.jsonl", &[role(10, "a", json!("desk"))]);
        look(&d).unwrap();
        std::fs::write(d.join("inbox/a.jsonl"), "{壊れた\n").unwrap();
        assert_eq!(look(&d).unwrap().unread.iter().map(|e| e.did).collect::<Vec<_>>(), [Did::Unreadable]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_slide_holds_every_event_once_and_names_the_repository_of_each_pr() {
        let mut s = two_tasks();
        s.asked(&["q".to_string()].into());
        let url = |repo: &str| format!("https://github.com/o/{repo}/pull/7");
        for e in &mut s.unread {
            if e.thing == Thing::Pr("bad".into()) {
                (e.thing, e.repo) = (Thing::Pr(url("site")), Some("site".into()));
            }
        }
        let u = slides(&s);
        // 答えを待つ質問と失敗が先。仕事は1枚ずつ
        let ids: Vec<&str> = u.slides.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["ask:q", &format!("pr:{}", url("site")), "task:t-2", "notice:n", "task:t-1"]);
        assert_eq!((u.slides[0].ask.as_deref(), u.slides[0].work.as_deref()), (Some("q"), Some("検索")));
        assert_eq!((u.slides[0].title.as_deref(), u.slides[4].title.as_deref()), (Some("題 5"), None));
        // PR は、仕事のリポジトリでなく、その PR のリポジトリを言う
        let bad = &u.slides[1];
        assert_eq!((bad.repo.as_deref(), bad.items[0].label.as_str()), (Some("site"), "PR site #7"));
        assert_eq!((u.slides[4].repo.as_deref(), u.slides[4].work.as_deref()), (Some("app"), Some("検索")));
        let mut keys: Vec<&str> =
            u.slides.iter().flat_map(|s| &s.items).flat_map(|i| &i.events).map(|e| e.key.as_str()).collect();
        keys.sort();
        let all: Vec<&str> = s.unread.iter().map(|e| e.key.as_str()).collect();
        assert_eq!((keys, u.count), (all, 9));
    }

    #[test]
    fn a_slide_can_be_put_back_as_unread() {
        let d = tmp("back");
        look(&d).unwrap();
        sample(&d);
        let all = look(&d).unwrap().unread;
        let keys = |r: std::ops::Range<usize>| all[r].iter().map(|e| e.key.clone()).collect::<Vec<_>>();
        assert_eq!(mark(&d, &MarkAct::Read { keys: keys(0..3) }).unwrap().unread, all[3..]);
        assert_eq!(mark(&d, &MarkAct::Unread { keys: keys(1..2) }).unwrap().unread[0], all[1]);
        assert_eq!(look(&d).unwrap().unread.len(), all.len() - 2);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn work_is_named_after_its_own_ticket_not_the_first_one_of_the_task() {
        let d = tmp("tickets");
        sample(&d);
        let ticket = |id: &str, title: &str, repo: &str| {
            json!({"v": 1, "at_ms": 1, "t": "created", "ticket": {"id": id, "title": title, "repo": repo, "state": "todo",
                "by": "a", "priority": "normal", "at_ms": 1, "created_ms": 1}})
        };
        let give = |at: u64, id: &str, added: bool| {
            json!({"v": 1, "at_ms": at, "t": "moved", "id": id,
                "moved": {"to": "assigned", "at_ms": at, "assignee": {"task": "t-1", "added": added}}})
        };
        let rows = [
            ticket("tk-1", "はじめの仕事", "/w/app"),
            ticket("tk-2", "続けて受けた仕事", "/w/site"),
            give(2, "tk-1", false),
            give(20, "tk-2", true),
        ];
        add(&d, "tickets.jsonl", &rows);
        let rows = [
            json!({"v": 1, "at_ms": 21, "t": "pr_planned", "n": 2, "title": "次", "ticket": "tk-2"}),
            json!({"v": 1, "at_ms": 22, "t": "pr_linked", "n": 2, "url": "https://github.com/o/site/pull/9", "state": "open", "head": "a"}),
        ];
        add(&d, "tasks/t-1/events.jsonl", &rows);
        let u = slides(&All::load(&d).since(&Marks::default()));
        let of = |id: &str| u.slides.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("{id} が無い: {u:?}"));
        let name = |s: &Slide| (s.repo.clone().unwrap(), s.work.clone().unwrap());
        assert_eq!(name(of("job:tk-2")), ("site".into(), "続けて受けた仕事".into()));
        assert!(of("job:tk-2").items.iter().any(|i| i.label == "PR site #9"));
        // タスクの始まりは、そのために立てたチケットのもの
        assert_eq!(name(of("job:tk-1")), ("app".into(), "はじめの仕事".into()));
        // どのチケットのものか書いてない PR を、はじめの仕事の名前で出さない
        assert_eq!(name(of("task:t-1")).1, UNSURE);
        assert_eq!(u.slides.len(), 3);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn steps_from_before_the_update_are_not_shown_all_at_once() {
        let d = tmp("kinds");
        sample(&d);
        let flow = |at: u64, flow: serde_json::Value| json!({"v": 1, "at_ms": at, "t": "flow", "flow": flow});
        let run = |at: u64, n: u32| flow(at, json!({"k": "run", "n": n, "head": "a"}));
        let started = flow(20, json!({"k": "started", "name": "w", "def": "", "first": "impl"}));
        add(&d, "tasks/t-1/events.jsonl", &[started, run(21, 1)]);
        // 段を数えない版が書いた印:PR のマージ(5行目)までを読んである
        let old = r#"{"files":{"tasks/t-1":{"upto":4},"waits":{"upto":3}}}"#;
        std::fs::write(d.join(FILE), old).unwrap();
        // 読んでいなかったものは残り、昔の段は出ない。上げたあとの段は出る
        assert_eq!(seen(&look(&d).unwrap()), [(9, Did::PrMerged)]);
        add(&d, "tasks/t-1/events.jsonl", &[run(30, 2)]);
        let now = seen(&look(&d).unwrap());
        assert_eq!(now, [(9, Did::PrMerged), (30, Did::StepCut), (30, Did::StepStarted)]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}

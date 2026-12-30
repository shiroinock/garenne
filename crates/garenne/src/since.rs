//! 人が最後に読んだ所から後の出来事(`garenne since`)。
//!
//! 出来事は、本体の記録(タスク・チケット・質問・知らせ・PR の CI)から、そのたびに読み出す。同じものを別に書き写さない。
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
    /// どれのことか分からない知らせ(宛て先の箱と通し番号)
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
    /// 担当に渡した
    TicketGiven,
    TicketDone,
    TicketCancelled,
    /// 人に聞いた
    Asked,
    /// 人でなく、エージェントが答えるものを聞いた
    AskedAgent,
    Answered,
    /// 答えが要らなくなった(取り下げた・古くなった)
    AskGone,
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
            Thing::Notice(_) => "知らせ",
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
            Did::TicketGiven => "担当に渡した",
            Did::TicketDone => "済んだ",
            Did::TicketCancelled => "取りやめた",
            Did::Asked => "人に聞いた",
            Did::AskedAgent => "エージェントに聞いた",
            Did::Answered => "答えた",
            Did::AskGone => "答えが要らなくなった",
            Did::Noticed => "知らせが届いた",
            Did::Unreadable => "この版では読めない行がある",
        }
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
}

/// まだ読んでいない出来事
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Since {
    /// 起きた順
    pub unread: Vec<Event>,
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
    /// 進んでいる(知らせも)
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

    /// いちばん新しい出来事から決める。届いた知らせと書き直しは、様子を変えないので見ない(済んだものに報告が届いても、済んだまま)
    fn of(events: &[Event]) -> Stand {
        let changes = |d: &Did| !matches!(d, Did::Noticed | Did::TicketEdited);
        let Some(last) = events.iter().rev().map(|e| e.did).find(changes) else { return Stand::Going };
        match last {
            Did::Asked => Stand::Waiting,
            Did::CiFailed | Did::PrClosed => Stand::Failed,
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
            | Did::TicketGiven
            | Did::AskedAgent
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
    /// 行の名前(CLI で指すためのもの)
    pub fn name(&self) -> String {
        match &self.thing {
            Thing::Pr(id) => format!("pr:{id}"),
            Thing::Ticket(id) => format!("ticket:{id}"),
            Thing::Ask(id) => format!("ask:{id}"),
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
        let stand = Stand::of(&events);
        rows.push((at, Row { thing: thing.clone(), title, stand, events }));
    }
    rows.sort_by_key(|(at, r)| (r.stand, *at));
    rows.into_iter().map(|(_, r)| r).collect()
}

/// 指した行(か出来事)を読んだとする頼み。出来事の名前が合っているかは、本体が確かめる
pub fn read(rows: &[Row], names: &[String]) -> MarkAct {
    let keys = |name: &String| match rows.iter().find(|r| r.name() == *name) {
        Some(r) => r.events.iter().map(|e| e.key.clone()).collect(),
        None => vec![name.clone()],
    };
    MarkAct::Read { keys: names.iter().flat_map(keys).collect() }
}

/// 指した行までを、出している順に、全部読んだとする頼み。出来事の名前なら、起きた順にそこまで
pub fn read_to(rows: &[Row], name: String) -> MarkAct {
    match rows.iter().position(|r| r.name() == name) {
        Some(at) => MarkAct::Read { keys: rows[..=at].iter().flat_map(|r| &r.events).map(|e| e.key.clone()).collect() },
        None => MarkAct::ReadTo { key: name },
    }
}

/// 記録に無いので、まだ出せないもの
pub const MISSING: &str = "リリースと、クラウドに出した仕事は、本体に記録が無いので出ない";

/// 印を動かす頼み。人だけができる
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarkAct {
    /// 指した出来事を読んだ
    Read { keys: Vec<String> },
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
    /// 使い始めたときに読めなかった記録。読めるようになったら、そこまでを読んだとする(古いものが、一度に出ないように)
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    late: BTreeSet<String>,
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
        Marks { files, late: BTreeSet::new() }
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
        let mut copies = Copies::new();
        match names(&data.join("tasks"), "") {
            Ok(ids) => {
                for id in ids.into_iter().filter(|n| crate::task::valid_task_id(n)) {
                    let file = format!("tasks/{id}");
                    let raw = read(&format!("{file}/events.jsonl"));
                    let got = raw.and_then(|raw| crate::task::facts(&id, &raw, &mut copies));
                    titles.learn(got.as_deref().unwrap_or_default());
                    add(file, got);
                }
            }
            Err(e) => add("tasks".into(), Err(e)),
        }
        let tickets = read("tickets.jsonl").map(|raw| crate::ticket::facts(&raw));
        titles.learn(tickets.as_deref().unwrap_or_default());
        add("tickets".into(), tickets);
        let questions = read("questions.jsonl").map(|raw| crate::question::facts(&raw, &mut copies));
        add("questions".into(), questions);
        add("waits".into(), read("waits.jsonl").map(|raw| crate::waits::facts(&raw)));
        // 知らせは、メインエージェントに、その役のあいだに届いたものだけ(ほかは、人に向けたものでない)
        let mut lost = Vec::new();
        let desks = read("sessions.jsonl").map(|raw| crate::session::desks(&raw, &mut lost));
        add("sessions".into(), desks.as_ref().map(|_| lost).map_err(|e| anyhow::anyhow!("{e:#}")));
        for (id, times) in desks.unwrap_or_default() {
            let raw = read(&format!("inbox/{id}.jsonl"));
            let got = raw.map(|raw| crate::store::facts(&id, &raw, &copies));
            let mine = |f: &Fact| times.iter().any(|(from, to)| (*from..*to).contains(&f.at_ms));
            add(format!("inbox/{id}"), got.map(|v| v.into_iter().filter(mine).collect()));
        }
        // CI と知らせの行には題が無いので、ほかの記録から足す
        for (_, f) in list.iter_mut().filter(|(_, f)| f.title.is_empty()) {
            f.title = titles.0.get(&f.thing).cloned().unwrap_or_default();
        }
        // 同じ時刻のものは、記録の名前と行の順(読むたびに並びが変わらないように)
        list.sort_by(|(a, x), (b, y)| (x.at_ms, a).cmp(&(y.at_ms, b)));
        All { list, unknown }
    }

    fn keys(&self) -> Vec<Key> {
        self.list.iter().map(|(k, _)| k.clone()).collect()
    }

    pub fn since(&self, m: &Marks) -> Since {
        let unread = self.list.iter().filter(|(k, _)| !m.has(k)).map(|(k, f)| Event {
            key: k.to_string(),
            at_ms: f.at_ms,
            thing: f.thing.clone(),
            did: f.did,
            title: f.title.clone(),
            note: f.note.clone(),
        });
        Since { unread: unread.collect(), unknown: self.unknown.iter().map(|(f, e)| format!("{f}: {e}")).collect() }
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

/// 人の答えを知らせる文(答えた出来事と同じことなので、知らせとしては数えない)
pub(crate) type Copies = BTreeSet<String>;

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
        Some(m) if m.late.iter().all(|f| bad(f)) => return Ok(m),
        Some(mut m) => {
            // 使い始めたときに読めなかったものが、読めるようになった。フォルダごと読めなかったなら、その中の全部
            let (late, ready) = std::mem::take(&mut m.late).into_iter().partition(|f| bad(f));
            let ready: BTreeSet<String> = ready;
            let in_ready = |f: &str| {
                let dir = if f.starts_with("inbox/") { "sessions" } else { f.split('/').next().unwrap_or(f) };
                ready.contains(f) || ready.contains(dir)
            };
            let new = Marks::of(&all.keys(), |k| m.has(k) || in_ready(&k.file));
            Marks { late, ..new.with(m) }
        }
        None => {
            let late = all.unknown.iter().map(|(f, _)| f.clone()).collect();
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
    keep(data, &all, old, now)
}

/// 人が `thing` に直に手を付けた(答えた・選んだ・取りやめた)。そこまでの、そのものの出来事を読んだとする。質問は、答えたところまで
/// (そのあとに聞き直したものは残す)。同じチケットのことで届いた知らせは、見たとは限らないので残す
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

/// 人に見せる。同じものは1行にまとめ、`open` なら、行ごとに、もとの出来事の全部を下に出す
pub fn print(s: &Since, open: bool) {
    use crate::visible_line;
    let rows = fold(&s.unread);
    println!("読んでいない出来事: {} 件({} 行にまとめた)", s.unread.len(), rows.len());
    let line = |e: &Event| {
        let note = e.note.as_ref().map(|n| format!(" — {}", visible_line(n))).unwrap_or_default();
        format!("{} {}{note}", crate::routine::clock(e.at_ms), e.did.label())
    };
    let mut stand = None;
    for r in &rows {
        if stand != Some(r.stand) {
            println!("\n{}", r.stand.label());
            stand = Some(r.stand);
        }
        let title = if r.title.is_empty() { String::new() } else { format!("「{}」", visible_line(&r.title)) };
        println!("- {}{title}\t{}", r.thing.label(), r.name());
        let (n, last) = (r.events.len(), r.events.last());
        if open || n == 1 {
            r.events.iter().for_each(|e| println!("    {}", line(e)));
        } else if let Some(last) = last {
            // 起きたことは、数でなく並びで見せる
            let did: Vec<_> = r.events.iter().map(|e| e.did.label()).collect();
            println!("    {} 件: {}\n    いちばん新しい: {}", n, did.join(" → "), line(last));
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
        assert_eq!(seen(&all), [(3, PrOpened), (6, CiFailed), (7, CiPassed), (9, PrMerged)]);
        // CI の行には題が無いので、タスクの記録から足す
        assert!(all.unread.iter().all(|e| e.title == "直す" && e.thing == Thing::Pr(PR.into())), "{all:?}");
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
        assert_eq!(look(&d).unwrap(), left);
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
        assert_eq!(start, r#"{"files":{"tasks/t-1":{"upto":5},"waits":{"upto":3}}}"#);
        let all = All::load(&d).keys();
        for _ in 0..3 {
            mark(&d, &MarkAct::UnreadFrom { key: all[0].to_string() }).unwrap();
            mark(&d, &MarkAct::ReadTo { key: all[3].to_string() }).unwrap();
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
        report["ticket"] = json!("tk-1");
        add(&d, "inbox/a.jsonl", &[report]);
        assert_eq!(seen(&touched(&d, &Thing::Ticket("tk-1".into())).unwrap()), [(5, Did::Noticed)]);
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
        // 読めるようになっても、使い始める前のものは出さない。そのあとのものは出る
        std::fs::write(&path, good).unwrap();
        assert_eq!(seen(&look(&d).unwrap()), [(20, Did::CiFailed)]);
        add(&d, "tasks/t-1/events.jsonl", &[json!({"v": 1, "at_ms": 21, "t": "pr_seen", "n": 1, "state": "closed"})]);
        assert!(look(&d).unwrap().unread.iter().any(|e| e.did == Did::PrClosed));
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn ev(i: usize, thing: Thing, did: Did) -> Event {
        Event { key: format!("f:{i}.0"), at_ms: i as u64, thing, did, title: format!("題 {i}"), note: None }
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
            TicketGiven,
            TicketDone,
            TicketCancelled,
            Asked,
            AskedAgent,
            Answered,
            AskGone,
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
        (0..400).map(|i| ev(i, thing(i * 7 + i / 11), all[(i * 13 + i / 7) % all.len()])).collect()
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
        let rows = fold(&all);
        let row = rows.iter().find(|r| r.thing == pr).unwrap();
        assert_eq!(row.events.iter().map(|e| e.did).collect::<Vec<_>>(), [PrOpened, CiFailed, CiPassed]);
        // 題は新しいほう。落ちたあとに通っていれば、失敗とは言わない
        assert_eq!((row.title.as_str(), row.stand, rows.len()), ("題 4", Stand::Going, 2));
    }

    #[test]
    fn a_folded_row_opens_to_every_original_event() {
        let all = mixed();
        let rows = fold(&all);
        for r in &rows {
            let mine: Vec<Event> = all.iter().filter(|e| e.thing == r.thing).cloned().collect();
            assert_eq!(r.events, mine);
            let keys: Vec<String> = mine.iter().map(|e| e.key.clone()).collect();
            assert_eq!(read(&rows, &[r.name()]), MarkAct::Read { keys });
        }
        // 「ここまで」は、出している順
        let upto = rows[..3].iter().flat_map(|r| &r.events).map(|e| e.key.clone()).collect();
        assert_eq!(read_to(&rows, rows[2].name()), MarkAct::Read { keys: upto });
        // 出来事の名前なら、そのまま渡す
        assert_eq!(read_to(&rows, "waits:3.0".into()), MarkAct::ReadTo { key: "waits:3.0".into() });
        assert_eq!(read(&rows, &["waits:3.0".into()]), MarkAct::Read { keys: vec!["waits:3.0".into()] });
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
        let order: Vec<Thing> = fold(&all).into_iter().map(|r| r.thing).collect();
        assert_eq!(order, ["待ち", "待ち2", "失敗", "済み", "済み2", "進む"].map(t));
        // 済んだものにあとから報告が届いても、済んだまま
        let done = [ev(1, t("a"), TicketDone), ev(2, t("a"), Noticed), ev(3, t("b"), Noticed)];
        assert_eq!(fold(&done).iter().map(|r| r.stand).collect::<Vec<_>>(), [Stand::Done, Stand::Going]);
        let mixed = fold(&mixed());
        assert!(mixed.is_sorted_by_key(|r| r.stand));
    }
}

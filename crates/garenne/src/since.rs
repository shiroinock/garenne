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
    TicketMoved,
    Asked,
    Answered,
    /// 答えが要らなくなった(取り下げた・古くなった)
    AskGone,
    Noticed,
}

impl Thing {
    /// 種類の名前
    pub fn label(&self) -> &'static str {
        match self {
            Thing::Pr(_) => "PR",
            Thing::Ticket(_) => "チケット",
            Thing::Ask(_) => "質問",
            Thing::Notice(_) => "知らせ",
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
            Did::TicketMoved => "状態が変わった",
            Did::Asked => "聞いた",
            Did::Answered => "答えた",
            Did::AskGone => "答えが要らなくなった",
            Did::Noticed => "知らせが届いた",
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
        Marks { files }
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
    unknown: Vec<String>,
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
            Err(e) => unknown.push(format!("{file}: {e:#}")),
        };
        let read = |p: &str| -> Result<Vec<u8>> {
            let mut raw = read_only(&data.join(p))?.unwrap_or_default();
            // 書きかけの最後の行は、書き終わってから数える
            raw.truncate(raw.iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1));
            Ok(raw)
        };
        let mut titles = Titles::default();
        for id in names(&data.join("tasks"), "").into_iter().filter(|n| crate::task::valid_task_id(n)) {
            let file = format!("tasks/{id}");
            let got = read(&format!("{file}/events.jsonl")).and_then(|raw| crate::task::facts(&id, &raw));
            titles.learn(got.as_deref().unwrap_or_default());
            add(file, got);
        }
        let tickets = read("tickets.jsonl").map(|raw| crate::ticket::facts(&raw));
        titles.learn(tickets.as_deref().unwrap_or_default());
        add("tickets".into(), tickets);
        let questions = read("questions.jsonl").map(|raw| crate::question::facts(&raw));
        let answered = questions.iter().flatten().filter(|f| f.did == Did::Answered);
        let answered = answered.filter_map(|f| if let Thing::Ask(q) = &f.thing { Some(q.clone()) } else { None });
        let answered: BTreeSet<String> = answered.collect();
        add("questions".into(), questions);
        add("waits".into(), read("waits.jsonl").map(|raw| crate::waits::facts(&raw)));
        match read("sessions.jsonl").map(|raw| crate::session::desks(&raw)) {
            // 知らせは、メインエージェントに届いたものだけ(ほかのセッションどうしのものは、人に向けたものでない)
            Ok(desks) => {
                for id in names(&data.join("inbox"), ".jsonl").into_iter().filter(|n| desks.contains(n)) {
                    let got = read(&format!("inbox/{id}.jsonl")).map(|raw| crate::store::facts(&id, &raw, &answered));
                    add(format!("inbox/{id}"), got);
                }
            }
            Err(e) => add("sessions".into(), Err(e)),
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
        Since { unread: unread.collect(), unknown: self.unknown.clone() }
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

/// フォルダの中のものの名前(`end` で終わるものから、`end` を取る)
fn names(dir: &Path, end: &str) -> BTreeSet<String> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.filter_map(|e| e.file_name().to_str()?.strip_suffix(end).map(str::to_string)).collect()
}

/// 記録の行(番号と中身)。読めない行は飛ばすが、番号は数える
pub(crate) fn rows<T: serde::de::DeserializeOwned>(raw: &[u8]) -> impl Iterator<Item = (u64, T)> + '_ {
    let lines = raw.split(|&c| c == b'\n').zip(0..);
    lines.filter_map(|(l, i)| Some((i, serde_json::from_slice(l).ok()?)))
}

/// まだ読んでいない出来事。印がまだ無ければ、いまあるものは全部読んだとして始める(これまでの全部が、一度に出ないように)
pub fn look(data: &Path) -> Result<Since> {
    let all = All::load(data);
    Ok(all.since(&marks(data, &all)?))
}

fn marks(data: &Path, all: &All) -> Result<Marks> {
    if let Some(m) = Marks::load(data)? {
        return Ok(m);
    }
    // 読めない記録があるまま始めると、読めるようになったときに、古いものが全部出る
    if !all.unknown.is_empty() {
        anyhow::bail!("読めない記録があるので、読んだ所を決められない: {}", all.unknown.join("、"));
    }
    let m = Marks::of(&all.keys(), |_| true);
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

/// 人が `thing` に直に手を付けた(答えた・選んだ・取りやめた)。そこまでの、そのものの出来事を読んだとする
pub fn touched(data: &Path, thing: &Thing) -> Result<Since> {
    let all = All::load(data);
    let old = marks(data, &all)?;
    let mine: BTreeSet<&Key> = all.list.iter().filter(|(_, f)| f.thing == *thing).map(|(k, _)| k).collect();
    let now = Marks::of(&all.keys(), |k| old.has(k) || mine.contains(k));
    keep(data, &all, old, now)
}

fn keep(data: &Path, all: &All, old: Marks, mut now: Marks) -> Result<Since> {
    // 読めなかった記録の印は、前のまま残す
    for (file, f) in old.files {
        now.files.entry(file).or_insert(f);
    }
    now.save(data)?;
    Ok(all.since(&now))
}

/// 人に見せる
pub fn print(s: &Since) {
    use crate::visible_line;
    println!("読んでいない出来事: {} 件", s.unread.len());
    for e in &s.unread {
        let note = e.note.as_ref().map(|n| format!(" — {}", visible_line(n))).unwrap_or_default();
        let title = if e.title.is_empty() { String::new() } else { format!("「{}」", visible_line(&e.title)) };
        let at = crate::routine::clock(e.at_ms);
        println!("{at}\t{}{title} {}{note}\t{}", e.thing.label(), e.did.label(), e.key);
    }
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
}

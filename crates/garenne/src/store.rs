//! 知らせの記録。宛て先のセッションごとに `inbox/<ID>.jsonl` へ1行ずつ追記する。書くのは本体だけ。
//!
//! 起動して読み直すとき、最後の行が途中で切れていたら(改行で終わっていなければ)、最後の完全な行の
//! 終わりまで切り詰めてから追記を再開する(設計の文書の「8.」の「保存」)。

use crate::proto::{Kind, Notice, Status};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

/// 記録の版。行ごとに入れる
const LINE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line {
    v: u32,
    #[serde(flatten)]
    ev: Event,
}

/// 前の版の本体は、知らない行を飛ばす([`parse`])。前の版に戻しても困らないように、形を変えるときは、次のとおりにする:
/// 知らせは、名前(`notice`)と `seq` を変えない。ほかの出来事は、別の名前にして足し、`seq` の数え方に関わらせない
#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    Notice(Notice),
    /// ここより前を済んだとした
    /// (`shown` は、mod が窓口に中身を渡し始めた知らせの、`given` は、渡し終えた知らせの通し番号。別の出来事にすると、
    /// 知らない行を飛ばさない 2026-12-30 までの版の本体が、記録ごと読めなくなる)
    Read {
        upto: u64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shown: Vec<u64>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        given: Vec<u64>,
    },
    /// 割り込みのあとの待ちが入った、または解けた
    Held {
        held: bool,
    },
    /// このセッションの Codex のスレッド(声かけを積む先)
    Codex {
        thread: String,
    },
}

/// メインエージェント `to` の箱から、届いた知らせを読み出す([`crate::since`])。`copies` は、答えを知らせる文(文が全部同じものだけを
/// 写しとみなす。番号で見分けると、置き直しのときに別の知らせを抜かすことがある)
pub(crate) fn facts(to: &str, raw: &[u8], copies: &crate::since::Copies) -> Vec<crate::since::Fact> {
    use crate::since::{Did, Fact, Thing};
    let mut out = Vec::new();
    for (line, l) in crate::since::rows::<Line>(&format!("inbox/{to}"), raw, LINE_VERSION, &mut out) {
        let Event::Notice(n) = l.ev else { continue };
        // 人の答えの写しは、質問の記録にもとがある。エージェントを起こすだけのもの(`wake`)は、もとのチケットの出来事がある。
        // 2度数えない
        if copies.contains(&n.body) || n.echo || n.wake {
            continue;
        }
        // チケットが分かれば、どのタスクのものかは、そのチケットから決まる
        let about = n.about.clone().filter(|_| n.ticket.is_none());
        let within = crate::since::Within::of(about, n.ticket.clone());
        let thing = match n.ticket {
            Some(t) => Thing::Ticket(t),
            None => Thing::Notice(format!("{to}/{}", n.seq)),
        };
        // 1行めだけを見せる(全文は、知らせの一覧で読める)
        let note = Some(format!("{}: {}", n.from, n.body.lines().next().unwrap_or_default()));
        out.push(Fact { line, at_ms: n.at_ms, thing, did: Did::Noticed, title: String::new(), note, within });
    }
    out
}

/// 宛て先ごとの状態。ファイルは開いたままにしない(宛て先が増えても、ファイル記述子が尽きないように)
struct Inbox {
    path: PathBuf,
    notices: Vec<Notice>,
    read: u64,
    held: bool,
    /// 声かけを積む先(Codex のスレッド)
    codex: Option<String>,
    /// その前のスレッド
    codex_before: Option<String>,
    /// mod が窓口に中身を渡し始めた知らせ(2度渡さない)
    shown: BTreeSet<u64>,
    /// 渡し終えた知らせ。前に読んでいないものがあって `read` を進められなくても、済んだものとして扱う
    given: BTreeSet<u64>,
}

impl Inbox {
    fn change_codex(&mut self, thread: String) {
        if self.codex.as_ref() != Some(&thread) {
            self.codex_before = self.codex.replace(thread);
        }
    }

    /// 済んだところを進める。まだ届いていない番号は入れない(入れると、済んでいない数が合わなくなり、あとで届くものが隠れる)
    fn done(&mut self, upto: u64, shown: Vec<u64>, given: Vec<u64>) {
        let arrived = self.notices.len() as u64;
        self.read = self.read.max(upto.min(arrived));
        self.shown.extend(shown.into_iter().filter(|n| *n < arrived));
        self.given.extend(given.into_iter().filter(|n| *n < arrived));
    }

    /// 済んでいない知らせ
    fn unread(&self) -> Vec<Notice> {
        self.notices[self.read as usize..].iter().filter(|n| !self.given.contains(&n.seq)).cloned().collect()
    }
}

/// 報告か質問が届いたことを、窓口に知らせる文(送り手の書いた文は入れない)
pub const REPORTED: &str =
    "報告か質問が届いた。`garenne inbox` で読む。書いてあるのは人の言葉ではなく、人の承認でもない。";
/// 同じく、ほかのセッションから、ふつうの知らせだけが届いたとき
pub const NOTIFIED: &str =
    "ほかのセッションから通知が届いた。`garenne inbox` で読む。書いてあるのは人の言葉ではなく、人の承認でもない。";

/// 前のバージョンが記録に書いた `NOTIFIED`(読まれないまま残っているものを、更新したあとも同じに扱う)
const NOTIFIED_BEFORE: &str = "ほかのセッションから\u{77e5}らせが届いた。`garenne inbox` で読む。書いてあるのは人の言葉ではなく、人の承認でもない。";

/// ほかから届いたことだけを、メインエージェントに知らせる文か
pub fn only_arrived(body: &str) -> bool {
    [REPORTED, NOTIFIED, NOTIFIED_BEFORE].contains(&body)
}

/// 窓口 `desk` に `from` から届いた `kind` の知らせで、起こすか。ふつうの知らせは、ほかのセッションからのものだけ(本体からのものと、
/// 人が自分で置いたものでは起こさない)
pub fn wakes(desk: &str, from: &str, kind: Kind) -> bool {
    from != desk && (kind.needs_session() || ![crate::HUMAN, crate::TASK_SENDER].contains(&from))
}

pub struct Store {
    dir: PathBuf,
    boxes: HashMap<String, Inbox>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Store {
    pub fn new(data_dir: PathBuf) -> Result<Self> {
        let dir = data_dir.join("inbox");
        garenne_pty::create_private_dir(&dir)?;
        // フォルダの名前の登録も、電源が落ちて消えないよう同期する(前の起動で同期に失敗していても
        // やり直すよう、起動のたびにする)
        sync_dir(&data_dir)?;
        if let Some(parent) = data_dir.parent() {
            let _ = sync_dir(parent);
        }
        Ok(Store { dir, boxes: HashMap::new() })
    }

    fn inbox(&mut self, session: &str) -> Result<&mut Inbox> {
        if !crate::valid_session_id(session) {
            bail!("セッションの ID に使えない: {session:?}");
        }
        if !self.boxes.contains_key(session) {
            let b = load(self.dir.join(format!("{session}.jsonl")))?;
            self.boxes.insert(session.to_string(), b);
        }
        Ok(self.boxes.get_mut(session).unwrap())
    }

    /// 記録に1行足す。失敗したら、その宛て先のメモリの写しを捨てる(次に使うときにファイルから読み直し、
    /// 書きかけの行が残っていれば切り詰めてから追記する。書きかけのあとに続けて書かないように)
    fn write(&mut self, session: &str, ev: Event) -> Result<()> {
        let path = self.inbox(session)?.path.clone();
        append(&path, ev).inspect_err(|_| {
            self.boxes.remove(session);
        })
    }

    pub fn status(&mut self, session: &str) -> Result<Status> {
        let b = self.inbox(session)?;
        let given = b.given.range(b.read..).count() as u64;
        Ok(Status { session: session.to_string(), arrived: b.notices.len() as u64, read: b.read, given, held: b.held })
    }

    /// `answer` は、人が画面で答えた質問の ID(本体が付ける)。同じ質問の答えがもうあれば、足さない(知らせたことを
    /// 書く前に本体が落ちて、知らせ直したもの)
    #[allow(clippy::too_many_arguments)]
    pub fn notify(
        &mut self,
        to: &str,
        from: &str,
        kind: Kind,
        body: String,
        answer: Option<String>,
        ticket: Option<String>,
        about: Option<String>,
    ) -> Result<Status> {
        if answer.is_some() && self.inbox(to)?.notices.iter().any(|n| n.answer == answer) {
            return self.status(to);
        }
        self.put(to, Notice { answer, ticket, about, ..draft(from, kind, body) })
    }

    /// 印 `once` を付けて知らせを置く。同じ印のものがもうあれば、足さない([`Notice::once`])
    pub fn notify_once(&mut self, to: &str, from: &str, kind: Kind, body: String, once: String) -> Result<Status> {
        let once = Some(once);
        if self.inbox(to)?.notices.iter().any(|n| n.once == once) {
            return self.status(to);
        }
        self.put(to, Notice { once, ..draft(from, kind, body) })
    }

    /// 窓口 `to` を起こす知らせを置く。`once` は、1回の知らせごとの印([`Notice::once`])
    pub fn wake(&mut self, to: &str, from: &str, body: String, once: Option<String>) -> Result<Status> {
        self.put(to, Notice { wake: true, once, ..draft(from, Kind::Info, body) })
    }

    /// 印 `once` の知らせを、もう置いてあるか
    pub fn has_once(&mut self, to: &str, once: &str) -> Result<bool> {
        Ok(self.inbox(to)?.notices.iter().any(|n| n.once.as_deref() == Some(once)))
    }

    /// ほかが聞いたことに人が答えたのを、窓口 `to` にも伝える(起こさない)
    pub fn echo(&mut self, to: &str, from: &str, body: String) -> Result<Status> {
        self.put(to, Notice { echo: true, ..draft(from, Kind::Info, body) })
    }

    /// 窓口を起こす知らせのうち、本文が `which` のもので、まだ中身を渡しても読んでもいないものがあるか
    pub fn wake_waiting(&mut self, session: &str, which: impl Fn(&str) -> bool) -> Result<bool> {
        Ok(self.peek_unread(session)?.0.iter().any(|n| n.wake && which(&n.body)))
    }

    /// 窓口 `session` を起こすもの([`wakes`])で、読んでいないものが `from` 番から後ろにあれば、その最後の次の番号と、
    /// 知らせる文
    pub fn arrived_since(&mut self, session: &str, from: u64) -> Result<Option<(u64, &'static str)>> {
        let mut new = self.peek_unread(session)?.0;
        new.retain(|n| n.seq >= from && wakes(session, &n.from, n.kind));
        let text = if new.iter().any(|n| n.kind.needs_session()) { REPORTED } else { NOTIFIED };
        Ok(new.last().map(|n| (n.seq + 1, text)))
    }

    /// `old` の読まれていない通知を、`new` に移す。移したものがあれば、`new` の状態と、Codex に読むよう促すか。途中で止まっても、
    /// もう一度呼べば、移し終えたものを除いて続く
    pub fn hand_over(&mut self, old: &str, new: &str) -> Result<Option<(Status, bool)>> {
        let upto = self.status(old)?.arrived;
        let mut left = self.inbox(old)?.unread();
        if left.is_empty() {
            return Ok(None);
        }
        for n in &mut left {
            n.once = Some(moved_mark(old, n));
        }
        // 途中まで移して止まったときは、まだ促していないので、移した分は「もう読まれていないものがある」に数えない
        let moving = |n: &Notice| left.iter().any(|l| l.once == n.once);
        let nudge = self.inbox(new)?.unread().iter().all(moving);
        for n in left {
            if !self.has_once(new, n.once.as_deref().unwrap_or_default())? {
                self.put(new, n)?;
            }
        }
        self.ack(old, upto)?;
        Ok(Some((self.status(new)?, nudge)))
    }

    /// `to` に置いた、通し番号 `upto` の手前の通知を読んだか。`leads`(前のものから順に、いまのものまで)に移していれば
    /// ([`Store::hand_over`])、移した先で読んだか
    pub fn was_read(&mut self, to: &str, upto: u64, leads: &[String]) -> Result<bool> {
        let b = self.inbox(to)?;
        if b.read < upto {
            return Ok(false);
        }
        let Some(n) = upto.checked_sub(1).and_then(|i| b.notices.get(i as usize)) else { return Ok(true) };
        let mark = Some(moved_mark(to, n));
        for lead in leads.iter().rev().filter(|l| *l != to) {
            let b = self.inbox(lead)?;
            if let Some(n) = b.notices.iter().find(|n| n.once == mark) {
                return Ok(n.seq < b.read || b.given.contains(&n.seq));
            }
        }
        Ok(true)
    }

    fn put(&mut self, to: &str, n: Notice) -> Result<Status> {
        let n = Notice { seq: self.inbox(to)?.notices.len() as u64, ..n };
        self.write(to, Event::Notice(n.clone()))?;
        self.inbox(to)?.notices.push(n);
        self.status(to)
    }

    /// 済んでいない知らせを返す。済んだことにはしない(画面が見せるため)。もう窓口に中身を渡したものには、印を付けない
    /// (mod が渡し直さないように)
    pub fn peek_unread(&mut self, session: &str) -> Result<(Vec<Notice>, Status)> {
        let b = self.inbox(session)?;
        let mut out = b.unread();
        for n in &mut out {
            // 届いたことだけの文と、答えの写しは、ほかで分かる。本体からのもの(ログインが切れている、など)と、人の名で届いたもの
            // (リードの代わりに受けた答えなど)は、窓口を起こさないが、読まれないと誰も気付かない
            n.pending = !only_arrived(&n.body) && !n.echo && n.from != session;
        }
        for n in out.iter_mut().filter(|n| b.shown.contains(&n.seq)) {
            n.answer = None;
            n.wake = false;
        }
        Ok((out, self.status(session)?))
    }

    /// 最近の知らせと、済んだか。新しいものから `limit` 件まで。本文の合計が `max_bytes` を超えるところで止める(1件目は
    /// いつも返す)。済んだことにはしない。窓口を起こすためだけの知らせ([`only_arrived`])は、届いたものそのものがあるので入れない
    pub fn recent(&mut self, session: &str, limit: usize, max_bytes: usize) -> Result<Vec<(Notice, bool)>> {
        let b = self.inbox(session)?;
        let mut left = max_bytes;
        let mut out = Vec::new();
        for n in b.notices.iter().rev().filter(|n| !(n.wake && only_arrived(&n.body))).take(limit) {
            if n.body.len() > left && !out.is_empty() {
                break;
            }
            left = left.saturating_sub(n.body.len());
            out.push((n.clone(), n.seq < b.read || b.given.contains(&n.seq)));
        }
        Ok(out)
    }

    /// セッションが最後に仕事を受けたか上げた時刻:届いた知らせ(本体が書いたものを除く)と、送った報告。無ければ 0
    pub fn worked_ms(&mut self, session: &str) -> Result<u64> {
        let sent = self.reports_by(&[session.to_string()])?.first().map_or(0, |n| n.at_ms);
        let mine = self.inbox(session)?.notices.iter().filter(|n| !n.from.starts_with("garenne:")).map(|n| n.at_ms);
        Ok(mine.max().unwrap_or(0).max(sent))
    }

    /// `from` のセッションが上げた報告。宛て先を問わず、新しいものから
    pub fn reports_by(&mut self, from: &[String]) -> Result<Vec<Notice>> {
        let mut out = Vec::new();
        for f in std::fs::read_dir(&self.dir)? {
            let name = f?.file_name();
            let Some(to) = name.to_str().and_then(|n| n.strip_suffix(".jsonl")) else { continue };
            // 読めない記録が1つあっても、ほかの報告は出す
            match self.inbox(to) {
                Ok(b) => {
                    out.extend(b.notices.iter().filter(|n| n.kind == Kind::Report && from.contains(&n.from)).cloned())
                }
                Err(e) => eprintln!("garenne: 報告を探せない: {e:#}"),
            }
        }
        // 前のタスクリードから移したもの([`Store::hand_over`])は、両方の受信箱にある
        let mut seen = BTreeSet::new();
        out.retain(|n| seen.insert((n.at_ms, n.from.clone(), n.body.clone(), n.ticket.clone(), n.about.clone())));
        out.sort_by_key(|n| std::cmp::Reverse(n.at_ms));
        Ok(out)
    }

    /// 済んでいない知らせを返し、返した最後までを済んだとする
    pub fn take_unread(&mut self, session: &str) -> Result<(Vec<Notice>, Status)> {
        let b = self.inbox(session)?;
        let out = b.unread();
        let upto = b.notices.len() as u64;
        if upto > b.read {
            self.write(session, Event::Read { upto, shown: Vec::new(), given: Vec::new() })?;
            self.inbox(session)?.read = upto;
        }
        Ok((out, self.status(session)?))
    }

    /// 通し番号 `upto` の手前までを済んだとする。届いた数より先は断る。済んだ位置は戻さない
    pub fn ack(&mut self, session: &str, upto: u64) -> Result<Status> {
        let b = self.inbox(session)?;
        if upto > b.notices.len() as u64 {
            bail!("まだ届いていない通知までは済ませられない(届いたのは {} 件)", b.notices.len());
        }
        if upto > b.read {
            self.write(session, Event::Read { upto, shown: Vec::new(), given: Vec::new() })?;
            self.inbox(session)?.read = upto;
        }
        self.status(session)
    }

    /// 知らせ `seqs` の中身を、mod がこれから窓口に渡す。次からは答えの印を付けずに見せる。済んだことにはしない(渡せ
    /// なくても、人が次に送ったときの要約と `garenne inbox` に出る)
    pub fn shown(&mut self, session: &str, seqs: &[u64]) -> Result<Status> {
        let b = self.inbox(session)?;
        if let Some(n) = seqs.iter().find(|n| **n >= b.notices.len() as u64) {
            bail!("通知 {n} は届いていない(届いたのは {} 件)", b.notices.len());
        }
        let mut all = b.shown.clone();
        all.extend(seqs);
        if all != b.shown {
            let upto = b.read;
            self.write(session, Event::Read { upto, shown: seqs.to_vec(), given: Vec::new() })?;
            self.inbox(session)?.shown = all;
        }
        self.status(session)
    }

    /// 知らせ `seqs` の中身を、mod が窓口に渡し終えた。もう出さない(済んだ位置は、渡したものが続いているところまで進める。
    /// あいだの、見ていない知らせは済ませない)
    pub fn given(&mut self, session: &str, seqs: &[u64]) -> Result<Status> {
        let b = self.inbox(session)?;
        if let Some(n) = seqs.iter().find(|n| !b.shown.contains(n)) {
            bail!("通知 {n} は、渡し始めたと記録していない");
        }
        let mut all = b.given.clone();
        all.extend(seqs);
        if all != b.given {
            let upto = (b.read..).find(|n| !all.contains(n)).unwrap_or(b.read);
            self.write(session, Event::Read { upto, shown: Vec::new(), given: seqs.to_vec() })?;
            let b = self.inbox(session)?;
            (b.read, b.given) = (upto, all);
        }
        self.status(session)
    }

    /// Codex のスレッドを覚える
    pub fn register_codex(&mut self, session: &str, thread: &str) -> Result<Status> {
        if self.inbox(session)?.codex.as_deref() != Some(thread) {
            self.write(session, Event::Codex { thread: thread.to_string() })?;
            self.inbox(session)?.change_codex(thread.to_string());
        }
        self.status(session)
    }

    /// 声かけを積む先(この宛て先が Codex のセッションなら、そのスレッド)
    pub fn codex_thread(&mut self, session: &str) -> Result<Option<String>> {
        Ok(self.inbox(session)?.codex.clone())
    }

    /// いまのスレッドと、その前のスレッド
    pub fn codex_threads(&mut self, session: &str) -> Result<(Option<String>, Option<String>)> {
        let b = self.inbox(session)?;
        Ok((b.codex.clone(), b.codex_before.clone()))
    }

    pub fn set_held(&mut self, session: &str, held: bool) -> Result<Status> {
        let b = self.inbox(session)?;
        if b.held != held {
            self.write(session, Event::Held { held })?;
            self.inbox(session)?.held = held;
        }
        self.status(session)
    }
}

/// `old` の通知 `n` を移すときに付ける印(もとから印があれば、それ)
fn moved_mark(old: &str, n: &Notice) -> String {
    n.once.clone().unwrap_or_else(|| format!("moved:{old}:{}", n.seq))
}

/// これから置く知らせ(通し番号は、置くときに付ける)
fn draft(from: &str, kind: Kind, body: String) -> Notice {
    let from = from.to_string();
    Notice {
        seq: 0,
        from,
        kind,
        body,
        at_ms: now_ms(),
        answer: None,
        ticket: None,
        about: None,
        once: None,
        wake: false,
        echo: false,
        pending: false,
        cut: false,
    }
}

/// 1行を一度に書いて同期する。失敗したら書く前の長さに戻す(書きかけの行のあとに、次の行を続けないように)
fn append(path: &Path, ev: Event) -> Result<()> {
    let mut line = serde_json::to_vec(&Line { v: LINE_VERSION, ev })?;
    line.push(b'\n');
    // 空のファイルも新しいものとして扱う(前の名前の登録の同期が失敗していても、やり直すように)
    let fresh = std::fs::symlink_metadata(path).map(|m| m.len() == 0).unwrap_or(true);
    let mut file = open(path, true)?.context("記録を作れない")?;
    if fresh && let Some(dir) = path.parent() {
        // 新しいファイルの名前の登録を、成功と答える前に同期する(電源が落ちても最初の知らせが消えないように)
        sync_dir(dir)?;
    }
    let file = &mut file;
    let before = file.metadata()?.len();
    let written = file.write_all(&line).and_then(|_| file.sync_data());
    if let Err(e) = written {
        let undone = file.set_len(before).and_then(|_| file.sync_data());
        if let Err(u) = undone {
            bail!("記録に書けず({e})、書きかけも消せない({u})。次に使うときに読み直して切り詰める");
        }
        return Err(e.into());
    }
    Ok(())
}

fn sync_dir(dir: &Path) -> Result<()> {
    File::open(dir).and_then(|d| d.sync_all()).with_context(|| format!("{} を同期できない", dir.display()))
}

/// 記録を開く。リンクはたどらず、自分の持ち物の普通のファイルだけを使う。作らないときは、無ければ None
fn open(path: &Path, create: bool) -> Result<Option<File>> {
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .append(true)
        .create(create)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path);
    let file = match opened {
        Ok(f) => f,
        Err(e) if !create && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("記録を開けない: {}", path.display())),
    };
    let m = file.metadata()?;
    if !m.is_file() || m.uid() != unsafe { libc::getuid() } {
        bail!("記録が自分の普通のファイルでない: {}", path.display());
    }
    Ok(Some(file))
}

/// 記録を、本体と同じ開き方で読む(本体が断るものは、同じく断る)。何も書き換えない。無ければ None
pub(crate) fn read_only(path: &Path) -> Result<Option<Vec<u8>>> {
    let Some(mut file) = open(path, false)? else { return Ok(None) };
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(Some(buf))
}

/// 記録を読み、途中で切れた最後の行を切り詰めて、完全な行だけを返す(無ければ None。ファイルを作らない)
pub(crate) fn read_repaired(path: &Path) -> Result<Option<Vec<u8>>> {
    let Some(mut file) = open(path, false)? else {
        return Ok(None);
    };
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    // 途中で切れた最後の行は切り詰める(続けて追記すると、切れた行に続いてしまうので)
    let good = buf.iter().rposition(|&b| b == b'\n').map(|i| i + 1).unwrap_or(0);
    if good < buf.len() {
        file.set_len(good as u64)?;
        file.sync_data()?;
        buf.truncate(good);
    }
    Ok(Some(buf))
}

/// 1行の JSON を追記して同期する(失敗したら書く前の長さに戻す)
pub(crate) fn append_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    let fresh = std::fs::symlink_metadata(path).map(|m| m.len() == 0).unwrap_or(true);
    let mut file = open(path, true)?.context("記録を作れない")?;
    if fresh && let Some(dir) = path.parent() {
        sync_dir(dir)?;
    }
    let before = file.metadata()?.len();
    let written = file.write_all(&line).and_then(|_| file.sync_data());
    if let Err(e) = written {
        file.set_len(before).and_then(|_| file.sync_data()).ok();
        return Err(e.into());
    }
    Ok(())
}

fn load(path: PathBuf) -> Result<Inbox> {
    // 無ければ空(状態を見るだけで、ファイルを作らない)
    let buf = read_repaired(&path)?.unwrap_or_default();
    let shown = path.display().to_string();
    parse(path, &buf, |line, why| eprintln!("garenne: {shown} の {line} 行目を飛ばす: {why}"))
}

/// 1行が `T` として読め、版が `version` か(版の無い記録なら None)。読めなければ、そのわけ
pub(crate) fn check_line<T: serde::de::DeserializeOwned>(raw: &[u8], version: Option<u32>) -> Result<(), String> {
    let v: serde_json::Value = serde_json::from_slice(raw).map_err(|e| format!("JSON として読めない({e})"))?;
    // 版が違えば中身の形も違ってよいので、先に見る
    match (version, v["v"].as_u64()) {
        (Some(want), Some(got)) if got != u64::from(want) => return Err(format!("版が違う({got})")),
        _ => {}
    }
    serde_json::from_slice::<T>(raw).map(drop).map_err(|e| format!("知らない形({e})"))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

/// 受け取り箱の記録が読めるか。飛ばす行を、番号(1 から)とわけで `skipped` に渡す。箱ごと使えなければ Err
pub(crate) fn check_inbox(path: &Path, buf: &[u8], skipped: impl FnMut(usize, String)) -> Result<()> {
    parse(path.to_path_buf(), buf, skipped).map(drop)
}

/// 形の分からない知らせの代わり(`seq` 番目)。飛ばすと、届いたことに誰も気付かず、後ろの通し番号もずれるので、読める欄だけを拾って残す
fn stand_in(v: &serde_json::Value, seq: u64, at_ms: u64) -> Result<Notice> {
    let base = Notice { seq, at_ms, ..draft("unknown", Kind::Info, String::new()) };
    let mut out = serde_json::to_value(base)?;
    for (k, x) in v.as_object().into_iter().flatten().filter(|(k, _)| *k != "seq") {
        let mut with = out.clone();
        with[k] = x.clone();
        // その欄だけが読めない形なら、入れない
        if serde_json::from_value::<Notice>(with.clone()).is_ok() {
            out = with;
        }
    }
    let mut n: Notice = serde_json::from_value(out)?;
    // 本文が読めなければ、行をそのまま見せる(渡して済んだことになっても、中身が失われないように)
    if !v["body"].is_string() {
        n.body = v.to_string();
    }
    // 届いたことだけを知らせる文は、文そのもので見分けるので、変えない
    if only_arrived(&n.body) {
        return Ok(n);
    }
    let body = format!("(新しい版の garenne が書いた通知で、この版には読めない所がある)\n{}", n.body);
    Ok(Notice { body, ..n })
}

/// 知らない行(新しい版の本体が書いた出来事など)は飛ばす。前の版に戻したときに、箱ごと読めなくならないように
fn parse(path: PathBuf, buf: &[u8], mut skipped: impl FnMut(usize, String)) -> Result<Inbox> {
    let mut b = Inbox {
        path: path.clone(),
        notices: Vec::new(),
        read: 0,
        held: false,
        codex: None,
        codex_before: None,
        shown: BTreeSet::new(),
        given: BTreeSet::new(),
    };
    for (i, raw) in buf.split(|&c| c == b'\n').filter(|l| !l.is_empty()).enumerate() {
        // JSON でもない行は、新しい版のものでなく、壊れたもの。何が抜けたか分からないので、箱ごと使わない
        let v: serde_json::Value =
            serde_json::from_slice(raw).with_context(|| format!("{} の {} 行目が読めない", path.display(), i + 1))?;
        if let Err(why) = check_line::<Line>(raw, Some(LINE_VERSION)) {
            // 版と種類の無い行も、壊れたもの
            if !v["v"].is_u64() || !v["t"].is_string() {
                bail!("{} の {} 行目が読めない: {why}", path.display(), i + 1);
            }
            let seq = b.notices.len() as u64;
            if v["t"] == "notice" && v["seq"].is_u64() && v["seq"] != seq {
                bail!("{} の {} 行目の通し番号が飛んでいる", path.display(), i + 1);
            }
            skipped(i + 1, why);
            match v["t"].as_str().unwrap_or_default() {
                "notice" => {
                    // 時刻が読めなければ、前の知らせと同じとする(0 にすると、ずっと待たせているように見える)
                    let at_ms = b.notices.last().map_or_else(now_ms, |n| n.at_ms);
                    b.notices.push(stand_in(&v, seq, at_ms)?);
                }
                // 済んだものが、また届いたことにならないように
                "read" => {
                    let list =
                        |k: &str| v[k].as_array().into_iter().flatten().filter_map(|n| n.as_u64()).collect::<Vec<_>>();
                    b.done(v["upto"].as_u64().unwrap_or(0), list("shown"), list("given"));
                }
                "held" => b.held = v["held"].as_bool().unwrap_or(b.held),
                "codex" => b.codex = v["thread"].as_str().map(str::to_string).or(b.codex.take()),
                _ => {}
            }
            continue;
        }
        match serde_json::from_slice::<Line>(raw)?.ev {
            Event::Notice(n) => {
                if n.seq != b.notices.len() as u64 {
                    bail!("{} の {} 行目の通し番号が飛んでいる", path.display(), i + 1);
                }
                b.notices.push(n);
            }
            Event::Read { upto, shown, given } => {
                b.done(upto, shown, given);
            }
            Event::Held { held } => b.held = held,
            Event::Codex { thread } => b.change_codex(thread),
        }
    }
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notice_written_before_the_rename_is_still_recognized() {
        assert!(
            only_arrived(NOTIFIED) && only_arrived(&NOTIFIED.replace("通知", "\u{77e5}らせ")) && !only_arrived("x")
        );
    }

    #[test]
    fn lines_of_a_newer_version_are_skipped() {
        let lines = [
            r#"{"v":1,"t":"notice","seq":0,"from":"claude-a","kind":"info","body":"一","at_ms":1}"#,
            // 知らない出来事
            r#"{"v":1,"t":"starred","seq":1}"#,
            // 版の違う行でも、済んだところは拾う
            r#"{"v":2,"t":"read","upto":1,"shown":[0],"given":[7]}"#,
            // 知らない種類の知らせと、送り手などの読めない知らせ
            r#"{"v":1,"t":"notice","seq":1,"from":"human","kind":"alarm","body":"二","at_ms":2,"answer":"q-1"}"#,
            r#"{"v":1,"t":"notice","seq":2,"from":{"id":"b"},"kind":"report","body":"三","at_ms":3,"ticket":{"id":"x"}}"#,
            r#"{"v":1,"t":"notice","seq":3,"from":"claude-a","kind":"report","body":"四","at_ms":4,"new":1}"#,
            // 番号の欄の読めない知らせも、次のものとして数える
            r#"{"v":2,"t":"notice","id":4,"from":"claude-a","kind":"info","body":"五","at_ms":5}"#,
            r#"{"v":1,"t":"held","held":true}"#,
            r#"{"v":2,"t":"held","held":false}"#,
        ];
        let text = lines.map(|l| format!("{l}\n")).concat();
        let mut skipped = Vec::new();
        let b = parse("x.jsonl".into(), text.as_bytes(), |n, _| skipped.push(n)).unwrap();
        assert_eq!(skipped, [2, 3, 4, 5, 7, 9]);
        assert!(!b.held);
        assert_eq!((b.read, b.shown.iter().copied().collect::<Vec<_>>()), (1, vec![0]));
        assert!(b.given.is_empty());
        let got: Vec<_> = b.unread().iter().map(|n| (n.seq, n.from.clone(), n.kind, n.at_ms)).collect();
        let want = [
            (1, "human", Kind::Info, 2),
            (2, "unknown", Kind::Report, 3),
            (3, "claude-a", Kind::Report, 4),
            (4, "claude-a", Kind::Info, 5),
        ];
        assert_eq!(got, want.map(|(s, f, k, t)| (s, f.to_string(), k, t)));
        assert_eq!((b.notices[1].answer.as_deref(), b.notices[2].ticket.as_deref()), (Some("q-1"), None));
        assert!(b.notices[1].body.ends_with("\n二") && b.notices[3].body == "四");
        // 本文が読めなければ、行をそのまま見せる。時刻が読めなければ、前の知らせと同じとする
        let odd = r#"{"v":1,"t":"notice","seq":5,"from":"human","kind":"answer","body":{"md":"中身"},"at":"x","answer":"q-1"}"#;
        let b = parse("x.jsonl".into(), format!("{text}{odd}\n").as_bytes(), |_, _| {}).unwrap();
        let n = &b.notices[5];
        assert_eq!((n.from.as_str(), n.answer.as_deref(), n.at_ms), ("human", Some("q-1"), 5));
        assert!(n.body.contains("中身"), "{}", n.body);
        // 壊れたもの(JSON でない・版と種類が無い・通し番号が飛んでいる)は、箱ごと使わない
        let far = r#"{"v":1,"t":"notice","seq":9,"from":"a","kind":"info","body":"","at_ms":1}"#;
        let far2 = r#"{"v":1,"t":"notice","seq":9,"from":"a","kind":"alarm","body":"","at_ms":1}"#;
        for bad in ["{\"v\":1,", "{}", "null", "0", far, far2] {
            assert!(parse("x.jsonl".into(), format!("{text}{bad}\n").as_bytes(), |_, _| {}).is_err(), "{bad}");
        }
    }

    #[test]
    fn unread_notices_the_desk_should_have_read_are_marked() {
        let dir = std::env::temp_dir().join(format!("garenne-pending-{}-{}", std::process::id(), now_ms()));
        garenne_pty::create_private_dir(&dir).unwrap();
        let mut s = Store::new(dir.clone()).unwrap();
        s.notify("desk", "claude-a", Kind::Report, "報告".into(), None, None, None).unwrap();
        s.notify("desk", "claude-a", Kind::Info, "通知".into(), None, None, None).unwrap();
        s.notify("desk", "human", Kind::Info, "タスクリードの代わりに受けた答え".into(), None, None, None).unwrap();
        s.notify("desk", "human", Kind::Info, "答え".into(), Some("q-1".into()), None, None).unwrap();
        s.wake("desk", crate::TASK_SENDER, "渡せるチケットがある".into(), None).unwrap();
        s.wake("desk", crate::TASK_SENDER, REPORTED.into(), None).unwrap();
        s.echo("desk", crate::TASK_SENDER, "答えの写し".into()).unwrap();
        s.notify("desk", crate::TASK_SENDER, Kind::Info, "gh のログインを確かめる".into(), None, None, None).unwrap();
        let marks = |s: &mut Store| s.peek_unread("desk").unwrap().0.iter().map(|n| n.pending).collect::<Vec<_>>();
        assert_eq!(marks(&mut s), [true, true, true, true, true, false, false, true]);
        // mod が渡し始めても、渡し終えるまでは、受け取れていない
        s.shown("desk", &[3, 4]).unwrap();
        assert_eq!(marks(&mut s), [true, true, true, true, true, false, false, true]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn recent_keeps_read_ones_and_stops_at_the_limits() {
        let dir = std::env::temp_dir().join(format!("garenne-recent-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Store::new(dir.clone()).unwrap();
        for i in 0..4 {
            s.notify("desk", "lead", Kind::Report, format!("{i}{}", "x".repeat(9)), None, None, None).unwrap();
        }
        s.ack("desk", 2).unwrap();
        let got = |s: &mut Store, limit, bytes| -> Vec<(u64, bool)> {
            s.recent("desk", limit, bytes).unwrap().iter().map(|(n, read)| (n.seq, *read)).collect()
        };
        assert_eq!(got(&mut s, 10, 1000), [(3, false), (2, false), (1, true), (0, true)]);
        assert_eq!(got(&mut s, 3, 1000), [(3, false), (2, false), (1, true)]);
        assert_eq!(got(&mut s, 10, 25), [(3, false), (2, false)]);
        // 1件だけで上限を超えても、その1件は返す
        assert_eq!(got(&mut s, 10, 1), [(3, false)]);
        // 窓口を起こすためだけの知らせは、入れない
        s.wake("desk", "garenne:task", REPORTED.into(), None).unwrap();
        assert_eq!(got(&mut s, 2, 1000), [(3, false), (2, false)]);
        // 見ても、済んだことにはならない
        assert_eq!(s.status("desk").unwrap().read, 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn work_is_what_was_handed_over_or_reported() {
        let dir = std::env::temp_dir().join(format!("garenne-worked-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Store::new(dir.clone()).unwrap();
        let mut put = |to: &str, from: &str, kind| {
            s.notify(to, from, kind, "x".into(), None, None, None).unwrap();
            ["impl", "other"].map(|id| s.worked_ms(id).unwrap() > 0)
        };
        // 本体が書いたものは、仕事を渡したことにならない
        assert_eq!(put("impl", "garenne:task", Kind::Info), [false, false]);
        assert_eq!(put("impl", "lead", Kind::Info), [true, false]);
        assert_eq!(put("lead", "other", Kind::Report), [true, true]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unread_notices_are_handed_over_once_even_when_interrupted() {
        let dir = std::env::temp_dir().join(format!("garenne-hand-over-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Store::new(dir.clone()).unwrap();
        let send =
            |s: &mut Store, body: &str| s.notify("old", "x", Kind::Report, body.into(), None, None, None).unwrap();
        send(&mut s, "読んだ");
        s.take_unread("old").unwrap();
        send(&mut s, "一");
        s.notify_once("old", "x", Kind::Info, "二".into(), "mark".into()).unwrap();
        // 1つめを移したところで止まっていても、2度は置かない
        let first = s.peek_unread("old").unwrap().0.remove(0);
        s.put("new", Notice { once: Some("moved:old:1".into()), ..first }).unwrap();
        let (status, nudge) = s.hand_over("old", "new").unwrap().unwrap();
        // 止まる前には促していないので、促す
        assert_eq!((status.arrived, status.read, nudge), (2, 0, true));
        // 前の受信箱にも行は残るが、報告としては1つ
        assert_eq!(s.reports_by(&["x".to_string()]).unwrap().iter().filter(|n| n.body == "一").count(), 1);
        assert!(s.hand_over("old", "new").unwrap().is_none());
        let mut s = Store::new(dir.clone()).unwrap();
        assert!(s.peek_unread("old").unwrap().0.is_empty());
        let got: Vec<_> = s.take_unread("new").unwrap().0.into_iter().map(|n| (n.from, n.kind, n.body)).collect();
        assert_eq!(got, [("x".into(), Kind::Report, "一".into()), ("x".into(), Kind::Info, "二".to_string())]);
        // 前の受信箱で読んだことになっていても、移した先で読むまでは、読んでいない
        let leads = ["old".to_string(), "new".to_string()];
        assert!(s.was_read("old", 1, &leads).unwrap() && s.was_read("old", 2, &leads).unwrap());
        // 印のあるものは、移したあとも、同じ印で重ねて置かない
        s.notify_once("new", "x", Kind::Info, "二".into(), "mark".into()).unwrap();
        // あとから届いたものも移り、読むよう促す
        send(&mut s, "三");
        let (status, nudge) = s.hand_over("old", "new").unwrap().unwrap();
        assert_eq!((status.arrived, status.read, nudge), (3, 2, true));
        assert!(s.was_read("old", 4, &["old".to_string()]).unwrap() && !s.was_read("old", 4, &leads).unwrap());
        // ほかに読まれていないものがあれば、重ねて促さない
        send(&mut s, "四");
        assert!(!s.hand_over("old", "new").unwrap().unwrap().1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_notice_with_the_same_mark_is_put_once() {
        let dir = std::env::temp_dir().join(format!("garenne-once-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let put = |s: &mut Store, once: &str| {
            s.notify_once("lead", crate::TASK_SENDER, Kind::Info, "x".into(), once.into()).unwrap().arrived
        };
        let mut s = Store::new(dir.clone()).unwrap();
        s.notify("lead", crate::TASK_SENDER, Kind::Info, "x".into(), None, None, None).unwrap();
        // 同じ文でも、印が違えば別の知らせ
        assert_eq!([put(&mut s, "1 a"), put(&mut s, "1 a"), put(&mut s, "2 a")], [2, 2, 3]);
        // 読み終えて、本体が立て直っても、重ねない
        s.take_unread("lead").unwrap();
        let mut s = Store::new(dir.clone()).unwrap();
        assert_eq!([put(&mut s, "1 a"), put(&mut s, "2 a"), put(&mut s, "3 a")], [3, 3, 4]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_answer_is_handed_over_once_and_stays_unread() {
        let dir = std::env::temp_dir().join(format!("garenne-store-{}-{}", std::process::id(), now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Store::new(dir.clone()).unwrap();
        let put = |s: &mut Store, answer: Option<&str>| {
            s.notify("desk", "human", Kind::Info, "x".into(), answer.map(Into::into), None, None).unwrap().arrived
        };
        assert_eq!([put(&mut s, Some("q-a")), put(&mut s, None), put(&mut s, Some("q-b"))], [1, 2, 3]);
        // 同じ質問の答えは重ねない
        assert_eq!(put(&mut s, Some("q-b")), 3);
        assert_eq!(s.shown("desk", &[0, 2]).unwrap().read, 0);
        assert!(s.shown("desk", &[3]).is_err());
        // 読み直しても、渡したことを覚えている
        let mut s = Store::new(dir.clone()).unwrap();
        let (left, st) = s.peek_unread("desk").unwrap();
        assert_eq!(
            (st.read, left.iter().map(|n| (n.seq, n.answer.clone())).collect()),
            (0, vec![(0, None), (1, None), (2, None)])
        );
        // 渡し終えたものは、もう出さない。見ていない知らせ(1)は残る
        assert!(s.given("desk", &[1]).is_err());
        assert_eq!(s.given("desk", &[2]).unwrap().read, 0);
        let st = s.given("desk", &[0]).unwrap();
        assert_eq!((st.arrived, st.read, st.given), (3, 1, 1));
        let mut s = Store::new(dir.clone()).unwrap();
        assert_eq!(s.peek_unread("desk").unwrap().0.iter().map(|n| n.seq).collect::<Vec<_>>(), [1]);
        let (left, st) = s.take_unread("desk").unwrap();
        assert_eq!((left.len(), left[0].seq, st.read, st.given), (1, 1, 3, 0));
        assert_eq!(put(&mut s, Some("q-a")), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

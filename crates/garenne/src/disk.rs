//! garenne の作業が使っているディスクの量と、この Mac の空き。
//!
//! 量るのは、garenne が始めた仕事の分(枠・試しの置き場・Claude の一時フォルダ)と、見るだけのもの(Claude と Codex の設定と記録の
//! フォルダ)。予算に数えるのは、始めた仕事の分だけ。全部のファイルを見るので時間がかかる。続けては量らず([`EVERY_MS`])、答えは
//! `<データの置き場>/disk.jsonl` に時刻つきで残し、ふだんは最後に量ったものを見せる。空きだけは、いつもその場で見る。
//!
//! 線を越えているか([`Level`])と、そのとき何をどれだけ残すか([`Keep`])も、ここで決める。消すのは、それぞれの片付け。

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// 続けて量らない長さ
const EVERY_MS: u64 = 3 * 3_600_000;
const GB: u64 = 1_000_000_000;

/// 線(`$XDG_CONFIG_HOME/garenne/disk.toml`)。Mac ごとに違ってよい
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// garenne の作業に割り当てる量(GB)
    pub budget_gb: u64,
    /// この Mac に残しておく空き(GB)
    pub free_gb: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { budget_gb: 100, free_gb: 30 }
    }
}

impl Limits {
    pub fn load() -> Result<Limits> {
        let Some(p) = crate::config_dir().map(|d| d.join("disk.toml")) else { return Ok(Limits::default()) };
        let what = || format!("{} が読めない", p.display());
        let Some(text) = crate::read_setting(&p).with_context(what)? else { return Ok(Limits::default()) };
        Self::parse(&text).with_context(what)
    }

    fn parse(text: &str) -> Result<Limits> {
        let l: Limits = toml::from_str(text)?;
        // 0 だと、いつも越えていることになる
        ensure!(l.budget_gb > 0, "budget_gb は 1 以上にする");
        Ok(l)
    }
}

/// いまの具合
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Fine,
    /// garenne の作業が、割り当てを越えている
    Over,
    /// この Mac の空きが足りない
    Low,
}

/// 片付けで残すもの
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keep {
    /// 枠の組み立ての、種類ごとの世代と、差分の組み立ての控え
    pub units: usize,
    pub incremental: usize,
    /// 組み立ててから、数によらず残す長さ(枠・試しの置き場・一時フォルダ)
    pub built: std::time::Duration,
}

impl Level {
    /// 数を取れなければ、越えていないとみなす(分からないのに、きつく消さない)。空きが分からなければ、量だけでは決めない
    fn of(used: Option<u64>, free: Option<u64>, l: &Limits) -> Level {
        let Some(free) = free else { return Level::Fine };
        if free < l.free_gb * GB {
            Level::Low
        } else if used.is_some_and(|u| u > l.budget_gb * GB) {
            Level::Over
        } else {
            Level::Fine
        }
    }

    pub fn keep(self) -> Keep {
        let hours = |h: u64| std::time::Duration::from_secs(h * 3600);
        match self {
            Level::Fine => Keep { units: 4, incremental: 8, built: hours(6) },
            Level::Over => Keep { units: 2, incremental: 3, built: hours(3) },
            Level::Low => Keep { units: 1, incremental: 1, built: hours(1) },
        }
    }
}

/// 設定(`disk.toml`)が読めないわけ
pub fn bad_config() -> Option<String> {
    let e = Limits::load().err()?;
    Some(format!(
        "ディスクの線が分からないので、空きが足りなくても待たせず、片付けもきつくしない: {}",
        crate::visible_line(&format!("{e:#}"))
    ))
}

/// いまの具合。使っている量は、最後に量ったもの(古すぎれば使わない)、空きは、いまのもの
pub fn level_now(data: &Path) -> Level {
    if every().is_none() {
        return Level::Fine;
    }
    let fresh = |l: &Look| crate::store::now_ms().saturating_sub(l.at_ms) < 2 * EVERY_MS;
    judge(Limits::load(), last(data).filter(fresh).map(|l| l.used()), least_free(data))
}

/// 設定が読めなければ、越えていないとみなす(人の決めた線が分からないのに、きつく消さない。設定が無いのは、既定の線)
fn judge(limits: Result<Limits>, used: Option<u64>, free: Option<u64>) -> Level {
    match limits {
        Ok(l) => Level::of(used, free, &l),
        Err(e) => {
            // 列が待つあいだ何度も見るので、同じわけは1度だけ書く
            static SAID: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
            let why = format!("{e:#}");
            let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
            if *said != why {
                eprintln!("garenne: ディスクの線が分からないので、片付けをきつくしない: {why}");
                *said = why;
            }
            Level::Fine
        }
    }
}

/// 空きが足りなければ、新しい重い仕事を待たせるわけ(あと何 GB 要るかを添える)
pub fn short(data: &Path) -> Option<String> {
    if level_now(data) != Level::Low {
        return None;
    }
    Some(short_text(least_free(data)?, Limits::load().ok()?.free_gb))
}

fn short_text(free: u64, free_gb: u64) -> String {
    let gb = |b: u64| b as f64 / GB as f64;
    let need = (free_gb * GB).saturating_sub(free);
    format!(
        "ディスクの空きが足りないので、重いものを新しく始めずに待たせている(空き {:.1} GB。あと {:.1} GB 空けば始める)。動いているものは\
         止めない。作り直せるものは、garenne が片付けている。使っている量は `garenne disk`、線は disk.toml の free_gb",
        gb(free),
        gb(need).max(0.1)
    )
}

/// 重い処理を待たせた記録の1行(`<データの置き場>/disk-wait.jsonl`)。待たせ始めと、待たせ終わりに1行ずつ
#[derive(Serialize, Deserialize, Debug)]
struct Wait {
    v: u32,
    at_ms: u64,
    /// 列での番号(本体を立て直すと、同じものでも変わる)
    id: u64,
    /// 頼んだプロセス(本体を立て直して並び直しても、同じ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proc: Option<(u32, u64)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cmd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task: Option<String>,
    /// 待たせ始めたわけ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    /// 待たせ終わったとき、どうなったかと、待たせた長さ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    end: Option<WaitEnd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    held_ms: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WaitEnd {
    Started,
    /// 空きは戻ったが、枠が空くのを待っている
    Freed,
    /// 待つのをやめた
    Left,
}

fn note_wait(data: &Path, line: &Wait) {
    if let Err(e) = crate::store::append_json(&data.join("disk-wait.jsonl"), line) {
        eprintln!("garenne: 待たせた記録を書けない: {e:#}");
    }
}

pub fn wait_begun(data: &Path, job: &crate::queue::Job, why: &str) {
    let (cmd, why, task) = (Some(job.cmd.clone()), Some(why.into()), job.task.clone());
    let at_ms = crate::store::now_ms();
    note_wait(data, &Wait { v: 1, at_ms, id: job.id, proc: job.proc, cmd, task, why, end: None, held_ms: None });
}

pub fn wait_ended(data: &Path, id: u64, since: u64, end: WaitEnd) {
    let at_ms = crate::store::now_ms();
    let held_ms = Some(at_ms.saturating_sub(since));
    note_wait(data, &Wait { v: 1, at_ms, id, proc: None, cmd: None, task: None, why: None, end: Some(end), held_ms });
}

/// `from` からあとに、重い処理を待たせた回数と、合わせた長さ(まだ待っている分の長さは入らない)
pub fn waits_since(data: &Path, from: u64) -> (usize, u64) {
    let text = std::fs::read_to_string(data.join("disk-wait.jsonl")).unwrap_or_default();
    waits_in(&text, from)
}

fn waits_in(text: &str, from: u64) -> (usize, u64) {
    /// 並び直しても同じもの。本体が流す段には、プロセスが無いので、タスクとコマンドで見分ける
    #[derive(PartialEq)]
    enum Who {
        Proc((u32, u64)),
        Step(Option<String>, Option<String>),
    }
    struct Held {
        id: u64,
        who: Who,
        from: u64,
        to: Option<u64>,
    }
    let mut all: Vec<Held> = Vec::new();
    for w in text.lines().filter_map(|l| serde_json::from_str::<Wait>(l).ok()) {
        let mut open = all.iter_mut().rev().filter(|h| h.to.is_none());
        let who = w.proc.map_or_else(|| Who::Step(w.task.clone(), w.cmd.clone()), Who::Proc);
        if w.end.is_some() {
            if let Some(h) = open.find(|h| h.id == w.id) {
                h.to = Some(w.at_ms);
            }
        } else if let Some(h) = open.find(|h| h.who == who) {
            // 待っているあいだに本体が替わり、並び直した
            h.id = w.id;
        } else {
            all.push(Held { id: w.id, who, from: w.at_ms, to: None });
        }
    }
    let all: Vec<_> = all.iter().filter(|h| h.to.unwrap_or(h.from) >= from).collect();
    (all.len(), all.iter().filter_map(|h| Some(h.to?.saturating_sub(h.from.max(from)))).sum())
}

/// きつく片付けた記録の1行(`<データの置き場>/tight.jsonl`)
#[derive(Serialize, Deserialize, Debug)]
struct Tight {
    v: u32,
    at_ms: u64,
    took_ms: u64,
    level: Level,
    free_before: Option<u64>,
    free_after: Option<u64>,
    used_before: Option<u64>,
    used_after: u64,
    /// 片付けても空きが足りないことを、窓口に知らせた
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    told: bool,
}

/// 空きが足りないことを、続けて知らせない長さ
const TELL_AGAIN_MS: u64 = 7 * 86_400_000;

/// 空きが足りないことを、このあいだ知らせたか
pub fn told_lately(data: &Path) -> bool {
    let text = std::fs::read_to_string(data.join("tight.jsonl")).unwrap_or_default();
    let from = crate::store::now_ms().saturating_sub(TELL_AGAIN_MS);
    text.lines().filter_map(|l| serde_json::from_str::<Tight>(l).ok()).any(|t| t.told && t.at_ms >= from)
}

/// 片付けても空きが足りないときの、知らせの文。`idle` は、使っていない枠の `target` と量(分からなければ None)
pub fn low_text(idle: Option<Vec<(PathBuf, u64)>>, free: u64, limits: &Limits) -> String {
    let gb = |b: u64| format!("{:.1} GB", b as f64 / GB as f64);
    let mut out = format!(
        "ディスクの空きが足りない(空き {}。残しておく {} GB)。作り直せる古い組み立ては片付けたが、足りないまま。",
        gb(free),
        limits.free_gb
    );
    let Some(mut idle) = idle else {
        return out + "使っていない枠は、確かめられなかった(`garenne doctor` で見る)。";
    };
    idle.sort_by_key(|(_, b)| std::cmp::Reverse(*b));
    if idle.is_empty() {
        return out + "使っていない枠の target は無い。";
    }
    out.push_str("使っていない枠の target は、次のとおり(大きい順)。丸ごと消すかは、中を見て、人に聞いてから決める。自動では消さない。");
    for (p, b) in idle {
        out.push_str(&format!("\n- {}\t{}", gb(b), crate::visible_line(&p.to_string_lossy())));
    }
    out
}

/// きつく片付けたあとに、量り直して、前後を残す
pub fn tightened(data: &Path, level: Level, free_before: Option<u64>, took: std::time::Duration, told: bool) {
    let used_before = last(data).map(|l| l.used());
    let look = measure(data);
    let (at_ms, took_ms) = (crate::store::now_ms(), took.as_millis() as u64);
    let (free_after, used_after) = (look.free, look.used());
    let line = Tight { v: 1, at_ms, took_ms, level, free_before, free_after, used_before, used_after, told };
    if let Err(e) = crate::store::append_json(&data.join("tight.jsonl"), &line) {
        eprintln!("garenne: 片付けた記録を書けない: {e:#}");
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// 仕事の枠
    Slot,
    /// 試しの置き場
    Trials,
    /// garenne が立てた Claude の一時フォルダ
    ClaudeTmp,
    /// Claude の設定と会話の記録(見るだけ)
    Claude,
    /// Codex の設定と会話の記録(見るだけ)
    Codex,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Slot => "仕事の枠",
            Kind::Trials => "試しの置き場",
            Kind::ClaudeTmp => "Claude の一時フォルダ",
            Kind::Claude => "Claude の設定と記録",
            Kind::Codex => "Codex の設定と記録",
        }
    }

    /// 予算に数えるか
    pub fn counts(self) -> bool {
        matches!(self, Kind::Slot | Kind::Trials | Kind::ClaudeTmp)
    }
}

/// 1か所の量
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub kind: Kind,
    pub path: PathBuf,
    pub bytes: u64,
    /// 読めなかったフォルダとファイルの数(その分は、量に入っていない)
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unread: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// 量った記録の1行
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Look {
    v: u32,
    pub at_ms: u64,
    pub took_ms: u64,
    /// 量ったときの空き(取れなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free: Option<u64>,
    pub places: Vec<Place>,
}

impl Look {
    /// 予算に数える量
    pub fn used(&self) -> u64 {
        self.places.iter().filter(|p| p.kind.counts()).map(|p| p.bytes).sum()
    }
}

/// `p` のあるディスクの空き(ふつうの利用者が使える分)
pub fn free(p: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    // 幅は OS で違う
    #[allow(clippy::unnecessary_cast)]
    (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
}

/// garenne の作業が書くところのうち、いちばん少ない空き(枠だけ別のディスクに置いてあることがある)。1つでも分からなければ、None
pub fn least_free(data: &Path) -> Option<u64> {
    let own = [crate::worktree::root().ok(), Some(crate::trial::root()), crate::claude_tmp::root()];
    least_of(own.iter().flatten().map(PathBuf::as_path).chain([data]))
}

fn least_of<'a>(all: impl Iterator<Item = &'a Path>) -> Option<u64> {
    // まだ無いフォルダは、できるところのディスクで見る
    let there = |p: &'a Path| p.ancestors().find(|p| !matches!(p.try_exists(), Ok(false)));
    all.map(|p| free(there(p)?)).collect::<Option<Vec<_>>>()?.into_iter().min()
}

/// 量るところ(あるものだけ)。リンクなら、本当の場所
fn places() -> Vec<(Kind, PathBuf)> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = |own: &str, name: &str| env(own).or_else(|| Some(env("HOME")?.join(name)));
    let mut all: Vec<_> = crate::worktree::root().map(|r| slots(&r)).unwrap_or_default();
    all.sort();
    let mut all: Vec<_> = all.into_iter().map(|p| (Kind::Slot, p)).collect();
    all.push((Kind::Trials, crate::trial::root()));
    all.extend(crate::claude_tmp::root().map(|p| (Kind::ClaudeTmp, p)));
    all.extend(home("CLAUDE_CONFIG_DIR", ".claude").map(|p| (Kind::Claude, p)));
    all.extend(home("CODEX_HOME", ".codex").map(|p| (Kind::Codex, p)));
    let mut seen = HashSet::new();
    let real = all.into_iter().filter_map(|(k, p)| Some((k, std::fs::canonicalize(p).ok().filter(|p| p.is_dir())?)));
    real.filter(|(_, p)| seen.insert(p.clone())).collect()
}

/// 枠の置き場所 `root` の、`<リポジトリ>/slot-<番号>`(人が置いたほかのものは数えない)
fn slots(root: &Path) -> Vec<PathBuf> {
    let all = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let slot = |p: &PathBuf| {
        let n = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("slot-"));
        n.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    // リポジトリのフォルダは、リンクでもよい(枠の一覧と同じ)。枠そのものは、本物のフォルダだけ
    let real = |p: &PathBuf| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    all(root).iter().filter(|p| p.is_dir()).flat_map(|r| all(r)).filter(|p| slot(p) && real(p)).collect()
}

/// 中のファイルが、ディスクで使っている量。リンクはたどらず、同じ実体(ハードリンク)は1度だけ数える。写しと実体を分け合っている
/// もの(APFS の clone)は見分けられないので、消して空く量より多く出ることがある
///
/// 2つ目は、読めなかった数
fn size(p: &Path, seen: &mut HashSet<(u64, u64)>) -> (u64, u32) {
    let (mut sum, mut unread) = (0, 0);
    let mut left = vec![p.to_path_buf()];
    // 量っているあいだに消えたものは、読めなかったのではない
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    while let Some(p) = left.pop() {
        let m = match std::fs::symlink_metadata(&p) {
            Ok(m) => m,
            Err(e) => {
                unread += u32::from(!gone(&e));
                continue;
            }
        };
        if m.is_dir() {
            match std::fs::read_dir(&p) {
                Ok(d) => left.extend(d.flatten().map(|e| e.path())),
                Err(e) => unread += u32::from(!gone(&e)),
            }
        } else if m.nlink() > 1 && !seen.insert((m.dev(), m.ino())) {
            continue;
        }
        sum += m.blocks() * 512;
    }
    (sum, unread)
}

/// `p` の中のファイルが、ディスクで使っている量と、読めずに数えられなかった数
pub fn size_of(p: &Path) -> (u64, u32) {
    size(p, &mut HashSet::new())
}

/// いまの量を量り、記録に残す。書けなくても(ディスクが一杯のときなど)、量ったものは返す
pub fn measure(data: &Path) -> Look {
    let look = Look { free: least_free(data), ..measure_at(places()) };
    if let Err(e) = crate::store::append_json(&data.join("disk.jsonl"), &look) {
        eprintln!("garenne: ディスクの量を記録できない: {e:#}");
    }
    look
}

fn measure_at(all: Vec<(Kind, PathBuf)>) -> Look {
    let (at_ms, from) = (crate::store::now_ms(), std::time::Instant::now());
    let mut seen = HashSet::new();
    let places = all
        .into_iter()
        .map(|(kind, path)| {
            let (bytes, unread) = size(&path, &mut seen);
            Place { kind, path, bytes, unread }
        })
        .collect();
    Look { v: 1, at_ms, took_ms: from.elapsed().as_millis() as u64, free: None, places }
}

/// 最後に量ったもの
pub fn last(data: &Path) -> Option<Look> {
    let text = std::fs::read_to_string(data.join("disk.jsonl")).ok()?;
    text.lines().rev().find_map(|l| serde_json::from_str(l).ok())
}

/// 量る間(`GARENNE_DISK_POLL_MS`。0 なら無し:量らず、片付けもきつくしない。試しの本体が、人の Mac の具合で動きを変えないように)
pub fn every() -> Option<u64> {
    let ms = std::env::var("GARENNE_DISK_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(EVERY_MS);
    (ms > 0).then_some(ms)
}

/// しばらく量っていなければ、量る。記録を書けないときも、続けては量らない
pub fn note(data: &Path) {
    static TRIED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
    let Some(every) = every() else { return };
    let mut tried = TRIED.lock().unwrap_or_else(|e| e.into_inner());
    let just = tried.is_some_and(|t| t.elapsed().as_millis() < u128::from(every));
    let fresh = |l: &Look| crate::store::now_ms().saturating_sub(l.at_ms) < every;
    if just || last(data).as_ref().is_some_and(fresh) {
        return;
    }
    *tried = Some(std::time::Instant::now());
    drop(tried);
    measure(data);
}

/// 人に見せる文。`free` は、いまの空き
pub fn text(look: &Look, limits: &Limits, free: Option<u64>, now: u64) -> String {
    let gb = |b: u64| format!("{:.1} GB", b as f64 / GB as f64);
    let over = |bad: bool| if bad { "(越えている)" } else { "" };
    let used = look.used();
    let mut out = format!(
        "garenne の作業: {}(割り当て {} GB){}\n",
        gb(used),
        limits.budget_gb,
        over(used > limits.budget_gb * GB)
    );
    out.push_str(&match free {
        Some(f) => {
            let low = if f < limits.free_gb * GB { "(足りない)" } else { "" };
            format!("この Mac の空き: {}(残しておく {} GB){low}\n", gb(f), limits.free_gb)
        }
        None => "この Mac の空き: 分からない\n".into(),
    });
    for counts in [true, false] {
        out.push_str(if counts { "\n予算に数えるもの:\n" } else { "\n見るだけのもの:\n" });
        let mut all: Vec<_> = look.places.iter().filter(|p| p.kind.counts() == counts).collect();
        all.sort_by_key(|p| std::cmp::Reverse(p.bytes));
        for p in all {
            let path = crate::visible_line(&p.path.to_string_lossy());
            let less = if p.unread > 0 {
                format!("(ほかに、読めない所が {} か所)", p.unread)
            } else {
                String::new()
            };
            out.push_str(&format!("  {}\t{}\t{path}{less}\n", gb(p.bytes), p.kind.label()));
        }
    }
    let ago = now.saturating_sub(look.at_ms) / 60_000;
    out.push_str(&format!(
        "\n{ago} 分前に量った({} 秒かかった)。量り直すなら: garenne disk --now\n",
        look.took_ms.div_ceil(1000)
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-disk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 枠だけを数え、リンクの先と、同じ実体の2つ目は数えない
    #[test]
    fn what_is_counted() {
        let d = dir("size");
        let write = |p: &str, n: usize| {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), vec![1; n]).unwrap();
        };
        write("repo/slot-1/target/a", 400_000);
        write("repo/slot-2/b", 100_000);
        write("repo/slot-x/c", 100_000);
        write("mine/notes/d", 100_000);
        write("far/e", 900_000);
        std::fs::hard_link(d.join("repo/slot-1/target/a"), d.join("repo/slot-1/again")).unwrap();
        std::os::unix::fs::symlink(d.join("far"), d.join("repo/slot-2/link")).unwrap();
        std::os::unix::fs::symlink(d.join("far"), d.join("repo/slot-3")).unwrap();
        // リポジトリのフォルダは、リンクでも数える
        write("other/slot-7/f", 100_000);
        std::os::unix::fs::symlink(d.join("other"), d.join("mine/linked")).unwrap();
        assert_eq!(slots(&d.join("mine")), [d.join("mine/linked/slot-7")]);
        std::fs::remove_dir_all(d.join("other")).unwrap();
        let mut all = slots(&d);
        all.sort();
        assert_eq!(all, [d.join("repo/slot-1"), d.join("repo/slot-2")]);
        let all = all.into_iter().map(|p| (Kind::Slot, p)).chain([(Kind::Claude, d.join("far"))]).collect();
        let look = measure_at(all);
        let near = |got: u64, want: u64| got >= want && got < want + 100_000;
        assert!(near(look.places[0].bytes, 400_000) && near(look.places[1].bytes, 100_000), "{look:?}");
        // 読めないフォルダは、数を出す(root は何でも読めるので、見ない)
        use std::os::unix::fs::PermissionsExt;
        let shut = d.join("far/shut");
        std::fs::create_dir(&shut).unwrap();
        std::fs::set_permissions(&shut, PermissionsExt::from_mode(0)).unwrap();
        if unsafe { libc::getuid() } != 0 {
            let got = measure_at(vec![(Kind::Slot, d.join("far"))]);
            assert_eq!(got.places[0].unread, 1);
            assert!(text(&got, &Limits::default(), None, 0).contains("読めない所が 1 か所"));
        }
        std::fs::set_permissions(&shut, PermissionsExt::from_mode(0o700)).unwrap();
        assert!(near(look.used(), 500_000) && look.places[2].bytes >= 900_000 && least_free(&d).unwrap() > 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_last_look_is_kept_and_reused() {
        let d = dir("last");
        assert!(last(&d).is_none());
        let old = Look { v: 1, at_ms: 5, took_ms: 1, free: None, places: vec![] };
        let new = Look { at_ms: crate::store::now_ms(), ..old.clone() };
        let file = d.join("disk.jsonl");
        crate::store::append_json(&file, &new).unwrap();
        assert_eq!(last(&d), Some(new));
        // 量ったばかりなら、量り直さない
        note(&d);
        assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), 1);
        // 記録を書けなくても、量ったものは返る
        assert_eq!(measure(&d.join("none")).v, 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 空きを1つでも取れなければ、分からないとする。まだ無いフォルダは、できるところのディスクで見る
    #[test]
    fn free_space_is_unknown_unless_every_place_answers() {
        let d = dir("least");
        let (new, bad) = (d.join("not/yet"), PathBuf::from("a\0b"));
        assert!(least_of([d.as_path(), &new].into_iter()).is_some());
        assert_eq!(least_of([d.as_path(), &bad].into_iter()), None, "分からない場所があるのに、空きを答えた");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 設定があるのに読めなければ、きつくしない
    #[test]
    fn an_unreadable_config_does_not_tighten() {
        let low = |l| judge(l, Some(500 * GB), Some(GB));
        assert_eq!(low(Limits::parse("")), Level::Low);
        assert_eq!(low(Limits::parse("free_gb = \"10\"")), Level::Fine, "読めない設定で、きつくした");
    }

    /// 線ちょうどは越えていない。空きが足りないほうが先。分からなければ、きつくしない。きついほど、残すものが少ない
    #[test]
    fn how_tight_it_is() {
        let of = |used: Option<u64>, free: Option<u64>| {
            Level::of(used.map(|g| g * GB), free.map(|g| g * GB), &Limits::default())
        };
        assert_eq!(of(Some(100), Some(30)), Level::Fine);
        assert_eq!(of(Some(101), Some(30)), Level::Over);
        assert_eq!(of(Some(101), Some(29)), Level::Low);
        assert_eq!(of(None, Some(29)), Level::Low);
        assert_eq!(
            (of(None, None), of(Some(101), None)),
            (Level::Fine, Level::Fine),
            "空きが分からないのに、きつくした"
        );
        let [a, b, c] = [Level::Fine, Level::Over, Level::Low].map(Level::keep);
        for (more, less) in [(a, b), (b, c)] {
            assert!(more.units > less.units && more.incremental > less.incremental);
            assert!(more.built > less.built);
        }
        assert!(c.units >= 1 && c.incremental >= 1);
        let t = short_text(29 * GB, 30);
        assert!(t.contains("空き 29.0 GB。あと 1.0 GB 空けば"), "{t}");
    }

    /// 本体が替わっても1回と数え、長さは、見ている期間に入る分だけ
    #[test]
    fn waits_are_counted_once() {
        let begin = |at: u64, id: u64, pid: u32| {
            format!("{{\"v\":1,\"at_ms\":{at},\"id\":{id},\"proc\":[{pid},1],\"cmd\":\"c\"}}\n")
        };
        let end =
            |at: u64, id: u64| format!("{{\"v\":1,\"at_ms\":{at},\"id\":{id},\"end\":\"started\",\"held_ms\":1}}\n");
        let text = [begin(100, 1, 7), begin(200, 5, 7), begin(210, 6, 8), end(250, 5), end(260, 6)].concat();
        assert_eq!(waits_in(&text, 0), (2, 150 + 50));
        assert_eq!(waits_in(&text, 240), (2, 10 + 20));
        assert_eq!(waits_in(&text, 255), (1, 5));
        // 段は、プロセスが無くても、同じタスクの同じコマンドなら続き
        let step = |at: u64, id: u64, cmd: &str| {
            format!("{{\"v\":1,\"at_ms\":{at},\"id\":{id},\"task\":\"t\",\"cmd\":\"{cmd}\"}}\n")
        };
        let text = [step(100, 1, "a"), step(200, 5, "a"), end(250, 5), step(300, 6, "b"), end(310, 6)].concat();
        assert_eq!(waits_in(&text, 0), (2, 150 + 10));
        assert_eq!((waits_in(&begin(100, 1, 7), 0), waits_in(&begin(100, 1, 7), 101)), ((1, 0), (0, 0)));
    }

    #[test]
    fn limits_and_the_text() {
        assert_eq!(Limits::parse("").unwrap(), Limits { budget_gb: 100, free_gb: 30 });
        assert_eq!(Limits::parse("budget_gb = 60").unwrap(), Limits { budget_gb: 60, free_gb: 30 });
        assert!(Limits::parse("budget_gb = 0").is_err() && Limits::parse("budget = 1").is_err());
        let place = |kind, gb: u64| Place { kind, path: "/p".into(), bytes: gb * GB, unread: 0 };
        let places = vec![place(Kind::Slot, 70), place(Kind::Trials, 31), place(Kind::Claude, 500)];
        let look = Look { v: 1, at_ms: 0, took_ms: 1500, free: None, places };
        let t = |free| text(&look, &Limits::default(), free, 600_000);
        assert!(t(Some(29 * GB)).contains("101.0 GB(割り当て 100 GB)(越えている)"), "{}", t(None));
        assert!(t(Some(29 * GB)).contains("29.0 GB(残しておく 30 GB)(足りない)"));
        assert!(!t(Some(30 * GB)).contains("足りない") && t(None).contains("分からない"));
        assert!(t(None).contains("10 分前に量った(2 秒かかった)"));
    }
}

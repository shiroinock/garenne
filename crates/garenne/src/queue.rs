//! 重い処理(ビルド・試験・検査)の列。この Mac で同時に流す量を決め、待つものに順番を付ける。
//!
//! `garenne queue run` は、順番が来ると自分をそのコマンドに置き換える(exec)。本体は、そのプロセス(PID と立った時刻)が
//! いなくなったら枠を空ける。流し始めと終わりを `<データの置き場>/queue.jsonl` に追記し、本体が立ち上がるときに読み直す
//! (流しているものの枠を戻すため。待っているものは、呼び手が元の順番でつなぎ直す)。

use crate::places::{self, HERE, Hold, Need, Offer, Space};
use crate::process::{ExitWatch, proc_gone};
use crate::store::{append_json, now_ms, read_repaired};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use tokio::sync::oneshot;

const LINE_VERSION: u32 = 1;

/// 流すコマンドに渡す印:列の枠をもう持っている(値は、枠を出した本体のソケット)。中から `queue run` を呼んでも、自分を
/// 待って止まらないように
pub const HELD_ENV: &str = "GARENNE_QUEUE_HELD";

/// 持っている枠の重さ。軽い枠の中から重いものを頼まれたら、重い枠も待つ(並ばずに流したときは、付けない)
pub const WEIGHT_ENV: &str = "GARENNE_QUEUE_WEIGHT";

/// 優先度の1段の差を、これだけ早く来たのと同じに数える(長く待ったものが、いつまでも追い越されないように)。見込みの差
/// (いちばん大きくて 20 分)がどうでも、20 分早く来るまでは、上の段を追い越さない
const STEP_MS: u64 = 40 * 60 * 1000;

/// 見込みの何倍だけ、遅く来たのと同じに数えるか(短いものを先に流す)。この数と下の2つは、2026-12-29 までの記録を流し直して、
/// 待ちの合計がいちばん小さくなったもの
const LENGTH_WEIGHT: u64 = 2;

/// 並びに使う見込みの上限(長いものが、いつまでも後回しにならないように)
const LONGEST_MS: u64 = 10 * 60 * 1000;

/// 初めてのものの、並びに使う見込み
const UNKNOWN_MS: u64 = 5 * 60 * 1000;

/// 見込みに使う、前に流した長さの数
const PAST: usize = 5;

/// これより早く終わるものを短いとみなす。並べて流したものがこれを超えたら、重い枠も使っていると数える
pub const SHORT_MS: u64 = 60 * 1000;

/// 短いかを見るのに使う、前に流した長さの数。nix の検査はキャッシュが効くと数秒で終わるので、数秒が何回か続いただけで
/// 短いとみなさないように、長めに見る
const SHORT_PAST: usize = 20;

/// 短いとみなすのに要る、前に流した回数
const SHORT_RUNS: usize = 3;

/// 重さ。重さごとに、同時に流す数が決まっている
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Weight {
    /// 重い(ビルド・試験や検査の全部)
    Heavy,
    /// 軽い(試験を1つ2つ、など)
    Light,
}

impl Weight {
    /// [`WEIGHT_ENV`] に書く名前
    pub fn name(self) -> &'static str {
        match self {
            Weight::Heavy => "heavy",
            Weight::Light => "light",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Weight::Heavy => "重い",
            Weight::Light => "軽い",
        }
    }
}

/// 優先度(先に流す順)
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    /// マージ待ちの検査
    Merge,
    Normal,
    /// 試しの確認
    Trial,
}

impl Priority {
    pub fn label(self) -> &'static str {
        match self {
            Priority::Merge => "マージ待ち",
            Priority::Normal => "ふつう",
            Priority::Trial => "試し",
        }
    }
}

/// 同時に流す数(`$XDG_CONFIG_HOME/garenne/queue.toml`)
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub heavy: usize,
    pub light: usize,
    /// 重い枠が空いていないときに、並べて流す短いものの数(0 なら並べない)
    pub short: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { heavy: 1, light: 2, short: 1 }
    }
}

impl Limits {
    fn of(&self, w: Weight) -> usize {
        match w {
            Weight::Heavy => self.heavy,
            Weight::Light => self.light,
        }
    }

    /// 設定を読む。読めなければ既定の数にし、そのわけも返す(設定の間違いで、仕事を止めないように)
    pub fn load() -> (Limits, Option<String>) {
        let Some(p) = crate::config_dir().map(|d| d.join("queue.toml")) else { return Default::default() };
        let read = || -> Result<Limits> {
            let Some(text) = crate::read_setting(&p)? else { return Ok(Limits::default()) };
            Self::parse(&text)
        };
        match read() {
            Ok(l) => (l, None),
            Err(e) => (Limits::default(), Some(format!("{} が使えないので、既定の数で流す: {e:#}", p.display()))),
        }
    }

    fn parse(text: &str) -> Result<Limits> {
        let l: Limits = toml::from_str(text)?;
        if l.heavy == 0 || l.light == 0 {
            bail!("heavy と light は 1 以上にする");
        }
        Ok(l)
    }
}

/// 列に入れたもの
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Job {
    pub id: u64,
    /// 頼んだセッション(人なら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// リポジトリ(タスクの外なら作業フォルダ)。前に流した長さを、同じ所の同じコマンドから引く
    pub place: String,
    pub cmd: String,
    pub weight: Weight,
    pub priority: Priority,
    pub queued_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<u64>,
    /// 流しているプロセスの PID と立った時刻
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proc: Option<(u32, u64)>,
    /// 流し始めたときに、いつも短いとみなしたか
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub short: bool,
    /// 重い枠の外で、重いものと並べて流したか
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub aside: bool,
    /// 流し始めたときの、流す長さの見込み(近い何回かの真ん中)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guess_ms: Option<u64>,
    /// ほかの重いものが、短いものも含めて、どれも動いていないときだけ流す(長さを測るときなど)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alone: bool,
    /// 人が「先に流す」を押した時刻(待っているあいだだけ。あとで押したものほど先)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_ms: Option<u64>,
    /// 動かす先に要ること([`crate::places`])
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<Need>,
    /// 頼んだ側が指した実行先(無ければ、おまかせ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wish: Option<String>,
    /// 送ろうとして、中身を渡せなかった実行先
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub avoid: Vec<String>,
    /// どこで流すか。実行先を分けていなければ無し(この機械)
    #[serde(default, rename = "at", skip_serializing_if = "Option::is_none")]
    pub sent: Option<crate::places::Ran>,
    /// 選んだときの、送る相手(SSH のとき)。あとで設定が変わっても、選んだ相手に送る
    #[serde(skip)]
    pub host: Option<crate::far::Host>,
}

/// 人が画面で指したもの。本体を立て直すと、待っているものの番号は振り直されるので、並んだ時刻も合わせて見る
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Which {
    pub id: u64,
    pub queued_ms: u64,
}

impl Which {
    fn is(&self, j: &Job) -> bool {
        (j.id, j.queued_ms) == (self.id, self.queued_ms)
    }
}

impl Job {
    pub fn new(place: String, cmd: String, weight: Weight, priority: Priority, queued_ms: u64) -> Self {
        Self {
            id: 0,
            by: None,
            task: None,
            place,
            cmd,
            weight,
            priority,
            queued_ms,
            started_ms: None,
            proc: None,
            short: false,
            aside: false,
            guess_ms: None,
            alone: false,
            first_ms: None,
            needs: Vec::new(),
            wish: None,
            avoid: Vec::new(),
            sent: None,
            host: None,
        }
    }

    /// 前に流した長さを引くためのキー。ほかの実行先での長さを、この機械のものと混ぜない
    fn key(&self) -> (String, String) {
        let cmd = match &self.sent {
            Some(s) if s.at != HERE => format!("{}\0{}", s.at, self.cmd),
            _ => self.cmd.clone(),
        };
        (self.place.clone(), cmd)
    }

    /// この機械で流しているか(ほかで流しているものは、この機械の枠を使わない)
    pub fn is_here(&self) -> bool {
        self.sent.as_ref().is_none_or(|s| s.at == HERE)
    }

    /// 小さいものから流す。`length` は、流す長さの見込み(初めてなら無い)
    fn turn(&self, length: Option<u64>) -> (u64, u64, u64) {
        let length = length.unwrap_or(UNKNOWN_MS).min(LONGEST_MS) * LENGTH_WEIGHT;
        let first = u64::MAX - self.first_ms.unwrap_or(0);
        (first, self.queued_ms.saturating_add(self.priority as u64 * STEP_MS + length), self.id)
    }

    /// 流し始めてから、短いとみなす長さを超えたか
    fn is_long(&self, now: u64) -> bool {
        now.saturating_sub(self.started_ms.unwrap_or(now)) > SHORT_MS
    }

    /// 重い枠を使っているか。並べて流したものも、長引いたら数える
    fn takes_heavy(&self, now: u64) -> bool {
        self.is_here() && self.weight == Weight::Heavy && (!self.aside || self.is_long(now))
    }
}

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
    Started(Job),
    /// 終わった。`waited_ms` は待った長さ、`ran_ms` は流した長さ(本体のいないあいだに終わったものは、分からないので無い)
    Ended {
        #[serde(flatten)]
        job: Job,
        waited_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ran_ms: Option<u64>,
        /// 終了コードか、終わらせたシグナル(どちらも無ければ、分からない。本体が流した段のものは、タスクの記録にある)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signal: Option<i32>,
        /// どの commit のきれいな checkout で流したか(変更があった・流すあいだに変わった・根で流していないなら無い)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
        /// 人が途中で止めた(流す長さの見込みにも、通ったかの記録にも使わない)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stopped: bool,
    },
    /// 人が、待っているものを先頭に出した(本体が入れ替わって並び直しても、同じところに戻す)
    First {
        proc: (u32, u64),
        first_ms: u64,
    },
    /// ほかの実行先へ送り出した(向こうでの番号と、流す中身の番号)
    Sent {
        id: u64,
        #[serde(rename = "ref")]
        number: String,
        tree: String,
    },
    /// 順番が来る前に、待つのをやめた
    Left {
        #[serde(flatten)]
        job: Job,
        waited_ms: u64,
    },
}

/// commit `head` のきれいな checkout で流し終えた記録(人へのレビュー依頼の「確かめたこと」に使う)
#[derive(Clone, Debug, PartialEq)]
pub struct Ran {
    pub cmd: String,
    pub head: String,
    pub at_ms: u64,
    pub ok: bool,
}

/// 終わったものが動いていた時間
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub start_ms: u64,
    pub end_ms: u64,
    pub heavy: bool,
}

/// `dir` がリポジトリの根で、コミットしていない変更が無ければ、今の commit
pub fn commit_at(dir: &Path) -> Option<String> {
    let git = |args: &[&str]| crate::worktree::git(dir, args).ok();
    let top = std::fs::canonicalize(git(&["rev-parse", "--show-toplevel"])?).ok()?;
    if top != std::fs::canonicalize(dir).ok()? {
        return None;
    }
    // エージェントの git とぶつからないように、index の鍵を取らない
    let clean = git(&["--no-optional-locks", "status", "--porcelain", "--untracked-files=all"])?.is_empty();
    clean.then(|| git(&["rev-parse", "HEAD"])).flatten()
}

/// 列の様子
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct QueueView {
    pub running: Vec<JobView>,
    /// 流す順
    pub waiting: Vec<JobView>,
    /// 重いもの・軽いものを、同時に流す数
    pub heavy: usize,
    pub light: usize,
    /// 重いものと並べて流す、短いものの数
    #[serde(default)]
    pub short: usize,
    /// 設定が使えない、など
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct JobView {
    #[serde(flatten)]
    pub job: Job,
    /// タスクの短い呼び名(チケットの無いタスクは、題)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// 頼んだセッションの役
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<crate::session::Role>,
    /// 前に流した長さ(近い何回かの真ん中)。初めてなら無い
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usual_ms: Option<u64>,
    /// 流し始めるまでの見込み(待っているものだけ。前にいるものの長さが分からなければ無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta_ms: Option<u64>,
    /// 終わる時刻の見込み(流し始めの見込みか、流す長さが分からなければ無い。いつもより長引いているものにも無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_ms: Option<u64>,
    /// この機械のディスクの空きを待つもの(空きが足りないときだけ)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disk: bool,
    /// 流せる先が決まらないわけ(待っているものだけ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<String>,
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

pub struct Queue {
    /// ディスクの空きが足りないので、この機械では、重いものを新しく始めない(動いているものは、そのまま)
    pub full: bool,
    /// ディスクの空きを待っているもの(ID と、待ち始めた時刻)
    pub held: BTreeMap<u64, u64>,
    /// 動いている軽いものの中から頼まれた、待っているもの(ID と、外側の ID)
    pub inside: BTreeMap<u64, u64>,
    path: PathBuf,
    next: u64,
    /// 待っているものと、順番が来たと伝える口
    waiting: Vec<(Job, oneshot::Sender<()>)>,
    running: Vec<Job>,
    /// 前に流した長さと、通ったか(分からなければ None)
    past: HashMap<(String, String), VecDeque<(u64, Option<bool>)>>,
    /// 終わり方の見張り。流し始めてすぐ終わるものも見られるように、並んだときに付ける
    exits: HashMap<u64, ExitWatch>,
    /// 流し始めたときの、きれいな checkout の場所と commit(本体を立て直すと忘れる)
    heads: HashMap<u64, (PathBuf, String)>,
    ran: Vec<Ran>,
    /// 最近終わったものの、動いていた時間(古いものから)
    done: VecDeque<Done>,
    /// 人が取り下げて、まだ頼んだ側に伝えていないもの
    withdrawn: BTreeSet<u64>,
    /// 人が止めているもの
    stopped: BTreeSet<u64>,
    /// 長引いて、人が止めたコマンド。あとこの回数を流し終えるまで、短いものとは見なさない
    hung: HashMap<(String, String), usize>,
    /// 人が先頭に出した、待っているもののプロセスと、押した時刻
    firsts: HashMap<(u32, u64), u64>,
}

impl Queue {
    /// 記録を読む。本体のいないあいだに終わったものは、終わったと書く
    pub fn load(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join("queue.jsonl");
        let mut q = Queue {
            full: false,
            held: BTreeMap::new(),
            inside: BTreeMap::new(),
            path,
            next: 1,
            waiting: Vec::new(),
            running: Vec::new(),
            past: HashMap::new(),
            exits: HashMap::new(),
            heads: HashMap::new(),
            ran: Vec::new(),
            done: VecDeque::new(),
            withdrawn: BTreeSet::new(),
            stopped: BTreeSet::new(),
            hung: HashMap::new(),
            firsts: HashMap::new(),
        };
        let Some(buf) = read_repaired(&q.path)? else { return Ok(q) };
        for (i, raw) in buf.split(|&c| c == b'\n').filter(|l| !l.is_empty()).enumerate() {
            match serde_json::from_slice::<Line>(raw) {
                Ok(l) if l.v == LINE_VERSION => q.apply(l.at_ms, l.ev),
                Ok(l) => eprintln!("garenne: {} の {} 行目は版が違うので飛ばす: {}", q.path.display(), i + 1, l.v),
                Err(e) => eprintln!("garenne: {} の {} 行目を飛ばす: {e}", q.path.display(), i + 1),
            }
        }
        let gone = |j: &&Job| j.proc.is_none_or(|(pid, start)| proc_gone(pid, start));
        for id in q.running.iter().filter(gone).map(|j| j.id).collect::<Vec<_>>() {
            q.end(id, None, None);
        }
        for j in q.running.clone() {
            q.watch_exit(&j);
        }
        Ok(q)
    }

    fn watch_exit(&mut self, job: &Job) {
        self.exits.extend(job.proc.and_then(|(pid, start)| Some((job.id, ExitWatch::new(pid, start)?))));
    }

    fn apply(&mut self, at_ms: u64, ev: Event) {
        match ev {
            Event::Started(job) => {
                self.next = self.next.max(job.id + 1);
                self.running.push(job);
            }
            Event::Ended { job, ran_ms, exit, signal, head, stopped, .. } => {
                self.running.retain(|j| j.id != job.id);
                self.firsts.retain(|p, _| Some(*p) != job.proc);
                // 終わり方の分からないものは、通ったとも落ちたとも言えない
                if let Some(head) = head.filter(|_| !stopped && (exit.is_some() || signal.is_some())) {
                    self.ran.push(Ran { cmd: job.cmd.clone(), head, at_ms, ok: exit == Some(0) });
                }
                if let Some(ms) = ran_ms {
                    let start_ms = job.started_ms.unwrap_or(at_ms.saturating_sub(ms));
                    // この機械の重さと並べて見せるものなので、ほかで流したものは入れない
                    if job.is_here() {
                        let heavy = job.weight == Weight::Heavy;
                        self.done.push_back(Done { start_ms, end_ms: start_ms + ms, heavy });
                    }
                    while self.done.front().is_some_and(|d| d.end_ms + 2 * crate::monitor::SPAN_MS < at_ms) {
                        self.done.pop_front();
                    }
                    let key = job.key();
                    if stopped {
                        if ms > SHORT_MS {
                            self.hung.insert(key, SHORT_PAST);
                        }
                        return;
                    }
                    if let Some(n) = self.hung.get_mut(&key) {
                        *n -= 1;
                        if *n == 0 {
                            self.hung.remove(&key);
                        }
                    }
                    let past = self.past.entry(job.key()).or_default();
                    past.push_back((ms, exit.map(|c| c == 0).or(signal.map(|_| false))));
                    if past.len() > SHORT_PAST {
                        past.pop_front();
                    }
                }
            }
            Event::First { proc, first_ms } => _ = self.firsts.insert(proc, first_ms),
            Event::Sent { id, number, tree } => {
                if let Some(s) = self.running.iter_mut().find(|j| j.id == id).and_then(|j| j.sent.as_mut()) {
                    (s.sent, s.tree) = (Some(number), Some(tree));
                }
            }
            Event::Left { job, .. } => {
                self.stopped.remove(&job.id);
                self.next = self.next.max(job.id + 1);
                self.firsts.retain(|p, _| Some(*p) != job.proc);
            }
        }
    }

    /// 記録して、メモリの姿に当てる。書けなくても列は進める(仕事を止めないように)
    fn record(&mut self, ev: Event) {
        let line = Line { v: LINE_VERSION, at_ms: now_ms(), ev };
        if let Err(e) = append_json(&self.path, &line) {
            eprintln!("garenne: 列の記録を書けない: {e:#}");
        }
        self.apply(line.at_ms, line.ev);
    }

    /// 列に入れる。`job` の `id` はここで決める。返す口に、順番が来たら届く
    pub fn add(&mut self, mut job: Job) -> (u64, oneshot::Receiver<()>) {
        let first = job.proc.and_then(|p| Some((p, *self.firsts.get(&p)?)));
        // 順番が来たと伝える前に本体が入れ替わったものは、同じプロセスが並び直す。流し始めたことにした枠を戻す
        for id in
            self.running.iter().filter(|j| j.proc.is_some() && j.proc == job.proc).map(|j| j.id).collect::<Vec<_>>()
        {
            self.end(id, None, None);
        }
        if let Some((proc, first_ms)) = first {
            job.first_ms = Some(first_ms);
            // 枠を戻したときに消えていれば、もう一度書く
            if !self.firsts.contains_key(&proc) {
                self.record(Event::First { proc, first_ms });
            }
        }
        job.id = self.next;
        self.next += 1;
        let (tx, rx) = oneshot::channel();
        let id = job.id;
        self.watch_exit(&job);
        self.waiting.push((job, tx));
        self.sort();
        (id, rx)
    }

    /// 待っているものを、流す順に並べる(見込みは、ほかが終わると変わる)
    fn sort(&mut self) {
        let mut waiting = std::mem::take(&mut self.waiting);
        waiting.sort_by_cached_key(|(j, _)| j.turn(self.longest(j)));
        self.waiting = waiting;
    }

    /// 人が、待っているものを先頭に出す
    pub fn first(&mut self, w: Which) -> Result<()> {
        // 同じミリ秒に2つ押しても、あとのものが先になるように
        let last = self.waiting.iter().filter_map(|(j, _)| j.first_ms).max().unwrap_or(0);
        let at = now_ms().max(last + 1);
        let job = self.waiting_mut(w)?;
        job.first_ms = Some(at);
        if let Some(proc) = job.proc {
            self.record(Event::First { proc, first_ms: at });
        }
        self.sort();
        Ok(())
    }

    /// 人が、待っているものを取り下げる(待っている側には、口が閉じて伝わる)。取り下げたものを返す
    pub fn withdraw(&mut self, w: Which) -> Result<Job> {
        let job = self.waiting_mut(w)?.clone();
        if job.proc.is_none() {
            bail!("ワークフローの段は、ここからは取り下げられない(タスクのほうで止める)");
        }
        self.withdrawn.insert(w.id);
        self.leave(w.id);
        Ok(job)
    }

    /// 人が取り下げたものか(1度だけ答える)
    pub fn was_withdrawn(&mut self, id: u64) -> bool {
        self.withdrawn.remove(&id)
    }

    /// 人が止めてよい、動いているもの
    pub fn stoppable(&self, w: Which) -> Result<(Job, (u32, u64))> {
        let job = self.running.iter().find(|j| w.is(j)).context("もう終わっている")?.clone();
        let Some((pid, start)) = job.proc else {
            bail!("ワークフローの段は、ここからは止められない(タスクのほうで止める)");
        };
        // 終わったと気付く前に押したもの。通った検査を、止めたことにしない
        if proc_gone(pid, start) {
            bail!("もう終わっている");
        }
        Ok((job, (pid, start)))
    }

    /// シグナルを送る直前に、止めたと印を付ける(早く付けると、自分で終わったものまで、止めたことになる)
    pub fn stopping(&mut self, w: Which) -> Result<()> {
        let (_, proc) = self.stoppable(w)?;
        // 一緒に止まるもの(軽いものの中の重いもの、など)にも付ける。止めているあいだに順番が来るかもしれないので、待っているものにも
        let family = crate::process::Family::whole(proc);
        let jobs = self.running.iter().chain(self.waiting.iter().map(|(j, _)| j));
        let all: Vec<u64> = jobs.filter(|j| j.proc.is_some_and(|p| family.has(p.0))).map(|j| j.id).collect();
        self.stopped.extend(all);
        self.stopped.insert(w.id);
        Ok(())
    }

    fn waiting_mut(&mut self, w: Which) -> Result<&mut Job> {
        if self.running.iter().any(|j| w.is(j)) {
            bail!("もう流し始めている");
        }
        self.waiting.iter_mut().find(|(j, _)| w.is(j)).map(|(j, _)| j).context("もう列に無い")
    }

    /// 待つのをやめたものを外す
    pub fn leave(&mut self, id: u64) {
        self.give_up(|j| j.id == id);
    }

    /// セッション `by` の頼んだ、待っているものを全部外す(待っている側には、口が閉じて伝わる)
    pub fn leave_all(&mut self, by: &str) {
        self.give_up(|j| j.by.as_deref() == Some(by));
    }

    fn give_up(&mut self, who: impl Fn(&Job) -> bool) {
        let (left, waiting) = std::mem::take(&mut self.waiting).into_iter().partition(|(j, _)| who(j));
        self.waiting = waiting;
        for (job, _) in left {
            self.record_left(job);
        }
    }

    fn record_left(&mut self, job: Job) {
        self.exits.remove(&job.id);
        self.record(Event::Left { waited_ms: now_ms().saturating_sub(job.queued_ms), job });
    }

    /// 枠の空いているだけ流し始め、流し始めたものを返す。`room` は、短いものを重いものと並べる余裕があるか(要るときだけ呼ぶ)
    pub fn start_ready(&mut self, limits: Limits, sites: &[Site], room: impl FnOnce() -> bool) -> Vec<Job> {
        let room = std::cell::LazyCell::new(room);
        let mut started = Vec::new();
        while let Some((i, aside, sent)) = self.next_ready(limits, sites, || *room, now_ms()) {
            let (mut job, tx) = self.waiting.remove(i);
            // もう待っていない
            if tx.is_closed() {
                self.record_left(job);
                continue;
            }
            job.started_ms = Some(now_ms());
            (job.short, job.aside, job.guess_ms) = (self.is_short(&job), aside, self.usual(&job));
            job.host = sent.as_ref().and_then(|s| sites.iter().find(|x| x.offer.name == s.at)?.host.clone());
            job.sent = sent;
            self.record(Event::Started(job.clone()));
            let _ = tx.send(());
            started.push(job);
        }
        started
    }

    /// ディスクの空きが足りていれば、いま始まっていたもの(枠の空きを待っているだけのものは入れない)
    pub fn held_now(&mut self, limits: Limits, sites: &[Site], room: impl Fn() -> bool) -> Vec<Job> {
        if !std::mem::take(&mut self.full) {
            return Vec::new();
        }
        // 始まったことにしながら、次を見る。見終えたら、元に戻す
        let (now, before) = (now_ms(), self.running.len());
        let mut taken = Vec::new();
        while let Some((i, aside, sent)) = self.next_ready(limits, sites, &room, now_ms()) {
            let got = self.waiting.remove(i);
            self.running.push(Job { started_ms: Some(now), aside, sent, ..got.0.clone() });
            taken.push((i, got));
        }
        let next = self.running.split_off(before);
        for (i, got) in taken.into_iter().rev() {
            self.waiting.insert(i, got);
        }
        self.full = true;
        next.into_iter().filter(|j| j.is_here() && j.weight == Weight::Heavy).collect()
    }

    /// この機械のディスクの空きを待つものか(ほかの実行先でしか流せないものは、待たない)
    pub fn needs_disk(&self, j: &Job, sites: &[Site]) -> bool {
        let at = self.pick(j, sites, true, &BTreeSet::new());
        j.weight == Weight::Heavy && at.is_ok_and(|s| s.is_none_or(|s| s.at == HERE))
    }

    /// 待っている `id` を頼んだ、動いている軽いものを覚える(外側が枠を返して並び直したものなら、もう動いていない)
    pub fn note_outer(&mut self, id: u64) {
        let Some(pid) = self.waiting.iter().find(|(j, _)| j.id == id).and_then(|(j, _)| Some(j.proc?.0)) else {
            return;
        };
        let holds =
            |j: &&Job| j.weight == Weight::Light && j.proc.is_some_and(|p| crate::process::Family::whole(p).has(pid));
        if let Some(outer) = self.running.iter().find(holds).map(|j| j.id) {
            self.inside.insert(id, outer);
        }
    }

    pub fn is_waiting(&self, id: u64) -> bool {
        self.waiting.iter().any(|(j, _)| j.id == id)
    }

    /// 次に流せるもの(待っている中での位置)と、重いものと並べて流すか、どこで流すか(実行先を分けていなければ無し)
    fn next_ready(
        &self,
        limits: Limits,
        sites: &[Site],
        room: impl Fn() -> bool,
        now: u64,
    ) -> Option<(usize, bool, Option<places::Ran>)> {
        let count = |f: &dyn Fn(&Job) -> bool| self.running.iter().filter(|j| f(j)).count();
        let heavy = count(&|j| j.takes_heavy(now)) < limits.heavy;
        let lights = count(&|j| j.is_here() && j.weight == Weight::Light);
        // 軽いものが、中から頼んだ重いものを待っているだけなら、その軽い枠は空いているとみなす(ディスクの空きは、いつ戻るか分からない)
        let heavy_waits = self.waiting.iter().filter(|(j, _)| self.full && j.weight == Weight::Heavy);
        let outer: BTreeSet<u64> = heavy_waits.filter_map(|(j, _)| self.inside.get(&j.id).copied()).collect();
        let stuck = count(&|j| j.is_here() && j.weight == Weight::Light && outer.contains(&j.id));
        let light = lights - stuck < limits.light;
        let asides = count(&|j| j.aside);
        let short = asides < limits.short;
        let alone = self.alone_running();
        // 並べないものの番が来たら、流れるまで、後ろの重いものを始めない(追い越され続けないように)
        let mut held = false;
        // 同じく、ほかの実行先で
        let mut closed: BTreeSet<&str> = BTreeSet::new();
        for (i, (j, _)) in self.waiting.iter().enumerate() {
            // この機械で流せなければ、この機械の枠の順番には入れない
            let here = self.pick(j, sites, true, &closed);
            if !here.as_ref().is_ok_and(|s| s.as_ref().is_none_or(|s| s.at == HERE)) {
                if let Ok(sent) = here {
                    return Some((i, false, sent));
                }
                if j.alone && j.weight == Weight::Heavy {
                    let fits = |s: &&Site| s.offer.space == Space::Free && self.may_run(j, s);
                    closed.extend(sites.iter().filter(fits).map(|s| s.offer.name.as_str()));
                }
                continue;
            }
            let go = match j.weight {
                Weight::Light => light.then_some(false),
                Weight::Heavy if self.full => None,
                Weight::Heavy if alone || held => None,
                Weight::Heavy if j.alone => {
                    held = self.alone_is_next(limits);
                    (count(&|r| r.is_here() && r.weight == Weight::Heavy) == 0).then_some(false)
                }
                // 並べた短いものが残っているうちは、次の重いものを始めるのも、並べることになる
                Weight::Heavy if heavy => (asides == 0 || room()).then_some(false),
                Weight::Heavy => (short && self.is_short(j) && room()).then_some(true),
            };
            if let Some(aside) = go {
                return Some((i, aside, here.ok().flatten()));
            }
            // この機械は混んでいる。ほかに満たす先が空いていれば、そちらで流す
            if let Ok(Some(sent)) = self.pick(j, sites, false, &closed) {
                return Some((i, false, Some(sent)));
            }
        }
        None
    }

    /// `j` を、いずれ `s` で流せるか(枠の空きは見ない)
    fn may_run(&self, j: &Job, s: &Site) -> bool {
        j.wish.as_ref().is_none_or(|w| *w == s.offer.name)
            && !j.avoid.contains(&s.offer.name)
            && places::choose(&j.needs, std::slice::from_ref(&s.offer), None).is_ok()
    }

    /// 待っているもの `id` を、いまは流せる先が無いわけ(空くのを待っているだけなら None)
    pub fn stuck(&self, id: u64, sites: &[Site]) -> Option<String> {
        let (j, _) = self.waiting.iter().find(|(j, _)| j.id == id)?;
        self.pick(j, sites, true, &BTreeSet::new()).err().filter(|h| !h.passing).map(|h| h.why)
    }

    /// `j` をどこで流すか。`free` は、この機械の枠が空いているとみなすか。`closed` は、先に待っているもののために空けておく先。
    /// 実行先を分けていなければ `Ok(None)`
    fn pick(
        &self,
        j: &Job,
        sites: &[Site],
        free: bool,
        closed: &BTreeSet<&str>,
    ) -> std::result::Result<Option<places::Ran>, Hold> {
        let wish = j.wish.as_deref();
        if sites.is_empty() {
            return match wish {
                Some(w) if w != HERE => {
                    Err(Hold { passing: false, why: format!("{w}:places.toml に無い"), not: vec![] })
                }
                _ => Ok(None),
            };
        }
        // ワークフローの段と、前の版の呼び手。要ることを言わず、いつもこの機械で流す(設定が読めなくても、止めない)
        if j.needs.is_empty() {
            if !free {
                return Err(Hold { passing: true, why: "枠が空くのを待っている".into(), not: vec![] });
            }
            let why = "まだ、この機械だけで流す".to_string();
            return Ok(Some(places::Ran {
                at: HERE.into(),
                by: places::By::Auto,
                why,
                at_ms: None,
                sent: None,
                tree: None,
            }));
        }
        let offers: Vec<Offer> = sites
            .iter()
            .map(|s| {
                let mut o = s.offer.clone();
                let there: Vec<_> =
                    self.running.iter().filter(|r| r.sent.as_ref().is_some_and(|r| r.at == o.name)).collect();
                let busy = there.len();
                if o.name == HERE {
                    if !free {
                        o.space = Space::Busy("枠が空くのを待っている".into());
                    }
                    // はっきり指されたときだけ、させないことにしたものも流す
                    if j.wish.as_deref() == Some(HERE) {
                        o.facts.extend(s.lifted.clone());
                    }
                    // 道具は、呼び手の環境にあるものを使う。本体からは見えないので、あるとみなす(無ければ、流して落ちる)
                    let tools = j.needs.iter().filter(|n| n.word.starts_with("tool."));
                    o.facts.extend(tools.map(|n| (n.word.clone(), "9999".to_string())));
                    // Xcode のある先がほかに無ければ、`swift` のための `xcode >= 1` も同じ(コマンドラインツールだけで足りる
                    // こともある)。`scripts/ios.sh check` の `xcode >= 26` は満たさない
                    if !sites.iter().any(|s| s.offer.name != HERE && self.may_run(j, s)) {
                        o.facts.entry("xcode".into()).or_insert_with(|| "1".into());
                    }
                } else if j.avoid.contains(&o.name) {
                    o.space = Space::Down("この中身を送れなかったか、ディスクの空きが足りなかった".into());
                } else if o.space == Space::Free && closed.contains(o.name.as_str()) {
                    o.space = Space::Busy("ほかと並べないものが先に待っている".into());
                } else if o.space == Space::Free && busy > 0 && (j.alone || there.iter().any(|r| r.alone)) {
                    o.space = Space::Busy("ほかと並べないので、空くのを待っている".into());
                } else if o.space == Space::Free && busy >= s.slots {
                    o.space = Space::Busy(format!("{busy} つ流していて、枠が空くのを待っている"));
                }
                o
            })
            .collect();
        // 指した先が混んでいれば、空くのを待つ(人の指した仕事と違い、処理は枠の数を守る)
        if let Some(Space::Busy(why)) = offers.iter().find(|o| Some(o.name.as_str()) == wish).map(|o| &o.space) {
            let why = format!("{}:{why}", wish.unwrap_or_default());
            return Err(Hold { passing: true, why, not: vec![] });
        }
        let c = places::choose(&j.needs, &offers, wish)?;
        Ok(Some(places::Ran { at: c.at, by: c.by, why: c.why, at_ms: None, sent: None, tree: None }))
    }

    /// 送り出したものの、向こうでの番号と中身を残す。呼び手のプロセスで見分ける
    pub fn sent(&mut self, proc: (u32, u64), number: String, tree: String) -> Option<u64> {
        let id = self.running.iter().find(|j| j.proc == Some(proc) && !j.is_here())?.id;
        self.record(Event::Sent { id, number, tree });
        Some(id)
    }

    /// 待っている中で先頭の重いものが、ほかと並べないものなら、その番が来ているか(並べたものが長引いて重い枠も使っている
    /// あいだも、来ているとみなす)
    fn alone_is_next(&self, limits: Limits) -> bool {
        self.running.iter().filter(|r| r.is_here() && r.weight == Weight::Heavy && !r.aside).count() < limits.heavy
    }

    /// ほかの重いものと並べないものが、動いているか
    fn alone_running(&self) -> bool {
        self.running.iter().any(|j| j.is_here() && j.alone && j.weight == Weight::Heavy)
    }

    /// 流していたものが終わった
    pub fn finish(&mut self, id: u64) {
        self.finish_at(id, None);
    }

    /// 同じく。`head` は、流し始めから終わりまで変わらなかった commit
    pub fn finish_at(&mut self, id: u64, head: Option<String>) {
        self.end(id, Some(now_ms()), head);
    }

    /// 流し始めるもの `id` の、きれいな checkout の場所と commit を覚える
    pub fn starts_at(&mut self, id: u64, dir: PathBuf, head: String) {
        self.heads.insert(id, (dir, head));
    }

    pub fn started_at(&mut self, id: u64) -> Option<(PathBuf, String)> {
        self.heads.remove(&id)
    }

    /// 終わったのに、まだ記録していないものがあるか
    pub fn settling(&self) -> bool {
        self.running.iter().any(|j| j.proc.is_some_and(|(pid, start)| proc_gone(pid, start)))
    }

    /// commit `head` で流し終えたもの(古いものから)
    pub fn ran_at(&self, head: &str) -> Vec<Ran> {
        self.ran.iter().filter(|r| r.head == head).cloned().collect()
    }

    fn end(&mut self, id: u64, now: Option<u64>, head: Option<String>) {
        use std::os::unix::process::ExitStatusExt;
        let Some(job) = self.running.iter().find(|j| j.id == id).cloned() else { return };
        let started = job.started_ms.unwrap_or(job.queued_ms);
        let status = self.exits.remove(&id).filter(|_| now.is_some()).and_then(|w| w.status());
        // 中から流していたものを人が止めて、外側が落ちたときは、落ちたと残す。止めたせいか、あとで本当に落ちたのかは見分けられず、
        // 本当の失敗を隠すより、流し直すほうがよい
        let stopped = self.stopped.remove(&id);
        self.record(Event::Ended {
            waited_ms: started.saturating_sub(job.queued_ms),
            ran_ms: now.map(|n| n.saturating_sub(started)),
            exit: status.and_then(|s| s.code()),
            signal: status.and_then(|s| s.signal()),
            head,
            stopped,
            job,
        });
        self.sort();
    }

    /// `from_ms` より後ろまで動いていて、もう終わったもの
    pub fn done_since(&self, from_ms: u64) -> Vec<Done> {
        self.done.iter().filter(|d| d.end_ms > from_ms).cloned().collect()
    }

    pub fn running(&self) -> &[Job] {
        &self.running
    }

    pub fn count(&self) -> crate::screen::QueueCount {
        crate::screen::QueueCount { running: self.running.len() as u32, waiting: self.waiting.len() as u32 }
    }

    /// 待っているものと、動いているものを頼んだタスク
    pub fn tasks(&self) -> (BTreeSet<String>, BTreeSet<String>) {
        (
            self.waiting.iter().filter_map(|(j, _)| j.task.clone()).collect(),
            self.running.iter().filter_map(|j| j.task.clone()).collect(),
        )
    }

    /// 重いものの、この機械で動いている数と、待っている数
    pub fn heavy(&self) -> (usize, usize) {
        let of = |all: &mut dyn Iterator<Item = &Job>| all.filter(|j| j.is_here() && j.weight == Weight::Heavy).count();
        (of(&mut self.running.iter()), of(&mut self.waiting.iter().map(|(j, _)| j)))
    }

    /// 前に流した長さの、近い何回か(短いものから)
    fn recent(&self, j: &Job) -> Vec<u64> {
        let past = self.past.get(&j.key());
        let mut past: Vec<u64> = past.into_iter().flatten().rev().take(PAST).map(|(ms, _)| *ms).collect();
        past.sort_unstable();
        past
    }

    fn usual(&self, j: &Job) -> Option<u64> {
        let past = self.recent(j);
        past.get(past.len() / 2).copied()
    }

    /// 並びに使う見込み。キャッシュが効くかで長さが大きく変わるものを短いと見誤らないように、近い何回かの最長にする。
    /// すぐ落ちた回は、ほかに記録が無いときだけ使う
    fn longest(&self, j: &Job) -> Option<u64> {
        let past = self.past.get(&j.key())?;
        let told = past
            .iter()
            .rev()
            .filter(|(ms, ok)| *ok != Some(false) || *ms > SHORT_MS)
            .take(PAST)
            .map(|(ms, _)| *ms)
            .max();
        told.or_else(|| self.recent(j).last().copied())
    }

    /// 重いもののうち、いつも短いか。初めてのもの・回数の少ないもの・長いことがあったものは、短いとみなさない
    fn is_short(&self, j: &Job) -> bool {
        if self.hung.contains_key(&j.key()) {
            return false;
        }
        let Some(past) = self.past.get(&j.key()) else { return false };
        let now = now_ms();
        let long_now = |r: &Job| r.key() == j.key() && r.is_long(now);
        if j.weight != Weight::Heavy || self.running.iter().any(long_now) {
            return false;
        }
        past.iter().all(|(ms, _)| *ms <= SHORT_MS)
            && past.iter().filter(|(_, ok)| *ok == Some(true)).count() >= SHORT_RUNS
    }

    /// 今の様子(題と役は、呼び手が入れる)
    pub fn view(&self, limits: Limits, sites: &[Site], warning: Option<String>) -> QueueView {
        let now = now_ms();
        let ends = |job: &Job, eta_ms: Option<u64>| {
            let start = job.started_ms.or(eta_ms.map(|e| now + e))?;
            Some(start + self.usual(job)?).filter(|at| *at > now)
        };
        let show = |job: &Job, eta_ms| JobView {
            // 待っているものは、今流すとしたらどうみなすか
            job: Job { short: if job.started_ms.is_some() { job.short } else { self.is_short(job) }, ..job.clone() },
            title: None,
            role: None,
            usual_ms: self.usual(job),
            eta_ms,
            ends_ms: ends(job, eta_ms),
            disk: false,
            hold: None,
        };
        // 枠ごとの、空くまでの見込み(分からなければ None)
        let mut lanes: HashMap<bool, Vec<Option<u64>>> = HashMap::new();
        for w in [Weight::Heavy, Weight::Light] {
            let mut v: Vec<Option<u64>> = self
                .running
                .iter()
                .filter(|j| if w == Weight::Heavy { j.takes_heavy(now) } else { j.is_here() && j.weight == w })
                .map(|j| Some(self.usual(j)?.saturating_sub(now.saturating_sub(j.started_ms?))))
                .collect();
            // 流しているものが枠より多ければ(並べたものが長引いた・数を減らした)、先に終わるものの後ろでは始まらない
            v.sort_by_key(|l| std::cmp::Reverse(l.unwrap_or(u64::MAX)));
            v.resize(limits.of(w), Some(0));
            // 並べた短いものが残っているうちは、次の重いものが始まるとは限らない
            for a in self.running.iter().filter(|a| w == Weight::Heavy && a.aside) {
                let left = self.usual(a).unwrap_or(0).saturating_sub(now.saturating_sub(a.started_ms.unwrap_or(now)));
                v.iter_mut().flatten().for_each(|l| *l = (*l).max(left));
            }
            // ほかと並べないものが終わるまで、どの枠も使えない
            if w == Weight::Heavy && self.alone_running() {
                let last = v.iter().map(|l| l.unwrap_or(u64::MAX)).max().filter(|ms| *ms < u64::MAX);
                v.fill(last);
            }
            lanes.insert(w == Weight::Heavy, v);
        }
        // 並べないものの後ろでは、短いものも並べない
        let mut behind_alone = self.alone_running();
        let waiting = self
            .waiting
            .iter()
            .map(|(j, _)| {
                // この機械では流せないものの始まる時刻は、見込めない
                match self.pick(j, sites, true, &BTreeSet::new()) {
                    Err(h) => return JobView { hold: Some(h.why), ..show(j, None) },
                    Ok(Some(s)) if s.at != HERE => return show(j, None),
                    _ => {}
                }
                if j.alone
                    && j.weight == Weight::Heavy
                    && let Some(v) = lanes.get_mut(&true)
                {
                    let at = v.iter().map(|l| l.unwrap_or(u64::MAX)).max().filter(|ms| *ms < u64::MAX);
                    v.fill(at.zip(self.usual(j)).map(|(a, u)| a + u));
                    behind_alone |= self.alone_is_next(limits);
                    return show(j, at);
                }
                let lane = lanes.get_mut(&(j.weight == Weight::Heavy)).and_then(|v| {
                    // 見込みの分かる、いちばん早く空く枠
                    v.iter_mut().min_by_key(|l| l.unwrap_or(u64::MAX))
                });
                let eta = lane.and_then(|l| {
                    let at = *l;
                    *l = at.zip(self.usual(j)).map(|(a, u)| a + u);
                    at
                });
                // 並べられるものは、余裕ができしだい流すので、枠の空きでは見込めない(後ろのものの見込みには入れておく)
                let may_aside = limits.short > 0 && !behind_alone && self.is_short(j);
                show(j, eta.filter(|_| !may_aside))
            })
            .collect();
        QueueView {
            running: self.running.iter().map(|j| show(j, None)).collect(),
            waiting,
            heavy: limits.heavy,
            light: limits.light,
            short: limits.short,
            warning,
        }
    }
}

/// コマンドの文から、動かす先に要ることを決める。いまと同じ種類の機械で流すのは、いつも要る。渡すものは、いつも非公開とみなす
/// (リポジトリが公開かは見ない)。
///
/// ほかへ送ってよいのは、文の全部が、良し悪しだけを見る検査と組み立てと分かるときだけ(できたものは、こちらには戻らない)。1つでも
/// 分からないものがあれば `human-files` を付け、この機械で流す
pub fn needs_of(cmd: &str) -> Vec<Need> {
    let known = Known::of_line(cmd).filter(|k| k.build || k.cargo);
    let k = known.unwrap_or_default();
    let mut needs = vec![
        "data = private".to_string(),
        format!("os = {}", std::env::consts::OS),
        format!("arch = {}", std::env::consts::ARCH),
    ];
    needs.extend((k.build || seems_to_build(cmd)).then(|| "build".into()));
    // Mac では、コマンドラインツールだけの `swift` に、テストのライブラリも、アプリ向けの SDK の一部も無い。Nix の開発環境の
    // 中でも、Xcode のものを使う
    let swift = (k.swift && cfg!(target_os = "macos")).then(|| "xcode >= 1".into());
    needs.extend(k.xcode.then(|| "xcode >= 26".into()).or(swift));
    needs.extend(k.nix.then(|| "tool.nix >= 2".into()));
    needs.extend(k.cargo.then(|| "tool.cargo >= 1".into()));
    needs.extend(known.is_none().then(|| "human-files".into()));
    needs.iter().map(|n| n.parse().expect("決まった言葉")).collect()
}

/// 中に、組み立てらしいものが見えるか。何をするか分からない文でも、ここではさせないと決めたことを見落とさないように、緩く見る
fn seems_to_build(cmd: &str) -> bool {
    const CARGO: [&str; 21] = [
        "test",
        "t",
        "check",
        "c",
        "clippy",
        "nextest",
        "build",
        "b",
        "run",
        "r",
        "bench",
        "install",
        "doc",
        "rustc",
        "fix",
        "llvm-cov",
        "miri",
        "watch",
        "hack",
        "expand",
        "tarpaulin",
    ];
    let words: Vec<&str> =
        cmd.split(|c: char| c.is_whitespace() || "'\"\\;()<>|&`".contains(c)).filter(|w| !w.is_empty()).collect();
    words.iter().enumerate().any(|(i, w)| {
        // 指定(`+nightly`・`-q`)を飛ばした、次の言葉
        let next = words[i + 1..].iter().copied().find(|n| !n.starts_with(['-', '+'])).unwrap_or_default();
        match w.rsplit('/').next().unwrap_or(w) {
            "cargo" => CARGO.contains(&next),
            "nix" => ["build", "run", "develop", "shell", "flake"].contains(&next),
            "swift" => ["build", "test", "run"].contains(&next),
            "ios.sh" => next == "check",
            "xcodebuild" | "make" | "cmake" | "ninja" => true,
            _ => false,
        }
    })
}

/// 検査と組み立てだけと分かった文が、使うもの
#[derive(Clone, Copy, Default)]
struct Known {
    build: bool,
    cargo: bool,
    nix: bool,
    swift: bool,
    xcode: bool,
}

impl Known {
    /// シェルの文。1つでも分からないものがあれば None
    fn of_line(line: &str) -> Option<Known> {
        let mut all = Known::default();
        for c in simple_commands(line)? {
            let k = Known::of(&c.iter().map(String::as_str).collect::<Vec<_>>())?;
            all.build |= k.build;
            all.cargo |= k.cargo;
            all.nix |= k.nix;
            all.swift |= k.swift;
            all.xcode |= k.xcode;
        }
        Some(all)
    }

    /// 1つのコマンド
    fn of(words: &[&str]) -> Option<Known> {
        let none = Known::default();
        let assigns = |w: &&&str| {
            w.split_once('=')
                .is_some_and(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        };
        let (sets, words) = words.split_at(words.iter().take_while(assigns).count());
        // リポジトリの外を指すもの
        let outside = |w: &&str| {
            (w.starts_with('/') && *w != "/dev/null")
                || w.starts_with('~')
                || w.split(['=', ':']).skip(1).any(|p| p.starts_with(['/', '~']))
                || w.split(['/', '=', ':']).any(|p| p == "..")
        };
        let Some((name, args)) = words.split_first() else { return Some(none) };
        // シェルに渡す文は、中で見る
        if let ("sh" | "bash" | "zsh", ["-c" | "-ec" | "-euc", line]) = (*name, args) {
            return if sets.iter().any(outside) { None } else { Known::of_line(line) };
        }
        if ["nix", "timeout"].contains(name) {
            let at = match *name {
                "timeout" => args.first().is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit())).then_some(1),
                _ if args.first() == Some(&"develop") => {
                    args.iter().position(|a| ["-c", "--command"].contains(a)).map(|i| i + 1)
                }
                _ => None,
            };
            if let Some(at) = at {
                let (own, rest) = args.split_at(at);
                if own.iter().chain(sets).any(outside) || rest.is_empty() {
                    return None;
                }
                let k = Known::of(rest)?;
                // 開発環境の中のものは、Nix が用意する
                return Some(if *name == "nix" { Known { nix: true, cargo: false, build: true, ..k } } else { k });
            }
        }
        if words.iter().chain(sets).any(outside) {
            return None;
        }
        let has = |w: &[&str]| args.iter().any(|a| w.contains(&a.split('=').next().unwrap_or(a)));
        let build = Known { build: true, ..none };
        match *name {
            "cargo" => {
                let args = if args.first().is_some_and(|a| a.starts_with('+')) { &args[1..] } else { args };
                match *args.first()? {
                    "test" | "check" | "clippy" | "nextest" if !has(&["--fix"]) => Some(Known { cargo: true, ..build }),
                    "fmt" if has(&["--check"]) => Some(Known { cargo: true, ..none }),
                    _ => None,
                }
            }
            "nix" if !has(&["-o", "--out-link", "--profile"]) => match args {
                ["flake", "check", ..] | ["build", ..] => Some(Known { nix: true, ..build }),
                _ => None,
            },
            "swift" if matches!(args, ["build" | "test", ..]) => Some(Known { swift: true, ..build }),
            "scripts/ios.sh" | "./scripts/ios.sh" if args == ["check"] => Some(Known { xcode: true, ..build }),
            // 読むだけのもの
            "echo" | "printf" | "pwd" | "true" | "false" | "cat" | "ls" | "exit" | "cd" | "set" | "test" | "head"
            | "tail" | "grep" | "wc" => Some(none),
            _ => None,
        }
    }
}

/// シェルの文を、1つずつのコマンドの言葉に分ける。変数・置き換え・ファイルへの出力・括弧など、読み切れないものがあれば None
fn simple_commands(line: &str) -> Option<Vec<Vec<String>>> {
    let mut all = vec![vec![]];
    let mut word: Option<String> = None;
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\'' => {
                let w = word.get_or_insert_default();
                loop {
                    match it.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_default();
                loop {
                    match it.next()? {
                        '"' => break,
                        '$' | '`' => return None,
                        '\\' => match it.next()? {
                            c @ ('"' | '\\' | '$' | '`') => w.push(c),
                            '\n' => {}
                            c => w.extend(['\\', c]),
                        },
                        c => w.push(c),
                    }
                }
            }
            '\\' => match it.next()? {
                '\n' => {}
                c => word.get_or_insert_default().push(c),
            },
            ' ' | '\t' => all.last_mut()?.extend(word.take()),
            '\n' | ';' | '|' | '&' => {
                // 裏で流すものは、読み切れない
                if c == '&' && it.next_if_eq(&'&').is_none() {
                    return None;
                }
                if c == '|' {
                    it.next_if_eq(&'|');
                }
                all.last_mut()?.extend(word.take());
                all.push(vec![]);
            }
            '>' => {
                // 捨てるか、もう一方に混ぜるだけのもの
                if word.take_if(|w| ["1", "2"].contains(&w.as_str())).is_none() {
                    all.last_mut()?.extend(word.take());
                }
                while it.next_if_eq(&' ').is_some() {}
                let mut to = String::new();
                while let Some(c) = it.next_if(|c| !c.is_whitespace() && !";|)".contains(*c)) {
                    to.push(c);
                }
                if !["/dev/null", "&1", "&2"].contains(&to.as_str()) {
                    return None;
                }
            }
            '#' if word.is_none() => return None,
            '$' | '`' | '(' | ')' | '{' | '}' | '<' | '*' | '?' | '[' | ']' | '!' => return None,
            c => word.get_or_insert_default().push(c),
        }
    }
    all.last_mut()?.extend(word.take());
    all.retain(|c| !c.is_empty());
    Some(all)
}

/// 引数の並びを、シェルに貼れる1行にする
pub fn command_line(argv: &[String]) -> String {
    let safe = |a: &str| {
        !a.is_empty() && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./:=@%+,#~".contains(&b)) && a != "~"
    };
    let quoted = argv.iter().map(|a| if safe(a) { a.clone() } else { format!("'{}'", a.replace('\'', "'\\''")) });
    quoted.collect::<Vec<_>>().join(" ")
}

/// 長さを、人の読む形にする
pub fn length(ms: u64) -> String {
    let s = ms / 1000;
    match (s / 3600, s / 60 % 60, s % 60) {
        (0, 0, s) => format!("{s}秒"),
        (0, m, s) if m < 10 => format!("{m}分{s:02}秒"),
        (0, m, _) => format!("{m}分"),
        (h, m, _) => format!("{h}時間{m:02}分"),
    }
}

/// 順番を待つ頼み
pub struct Ask {
    pub argv: Vec<std::ffi::OsString>,
    pub weight: Weight,
    pub priority: Priority,
    pub alone: bool,
    /// 指した実行先
    pub at: Option<String>,
}

impl Ask {
    fn cmd(&self) -> String {
        command_line(&self.argv.iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>())
    }

    fn needs(&self) -> Vec<Need> {
        let mut needs = needs_of(&self.cmd());
        // 標準入力と環境変数は、ほかの先へは渡らない
        // 向こうで効かないと、違うものを確かめることになるもの(`_` で終わるものは、その先が何でも)
        const ENVS: [&str; 14] = [
            "RUSTFLAGS",
            "RUSTDOCFLAGS",
            "RUSTC",
            "RUSTC_WRAPPER",
            "RUSTC_WORKSPACE_WRAPPER",
            "RUSTC_BOOTSTRAP",
            "RUSTUP_TOOLCHAIN",
            "RUST_TEST_",
            "CARGO_ENCODED_",
            "CARGO_BUILD_",
            "CARGO_PROFILE_",
            "CARGO_UNSTABLE_",
            "CARGO_INCREMENTAL",
            "NIX_CONFIG",
        ];
        let matters = |name: &str| {
            // できたファイルの置き場は、送れば関係ない
            (name.starts_with("CARGO_TARGET_") && name != "CARGO_TARGET_DIR")
                || ENVS.iter().any(|e| name == *e || (e.ends_with('_') && name.starts_with(e)))
        };
        if stdin_may_have_data() || std::env::vars_os().any(|(k, _)| k.to_str().is_some_and(matters)) {
            let own: Need = "human-files".parse().expect("決まった言葉");
            if !needs.contains(&own) {
                needs.push(own);
            }
        }
        needs
    }
}

/// 標準入力に、読めるものがありうるか(ファイルか、書く側の開いているパイプ)
fn stdin_may_have_data() -> bool {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(libc::STDIN_FILENO, &mut st) } != 0 {
        return false;
    }
    let mut n: libc::c_int = 0;
    match st.st_mode & libc::S_IFMT {
        libc::S_IFREG => true,
        libc::S_IFIFO | libc::S_IFSOCK => {
            let mut p = libc::pollfd { fd: libc::STDIN_FILENO, events: libc::POLLIN, revents: 0 };
            let ended = unsafe { libc::poll(&raw mut p, 1, 0) } > 0 && p.revents & libc::POLLHUP != 0;
            // 中身を残したまま、書く側が閉じていることもある
            !ended || unsafe { libc::ioctl(libc::STDIN_FILENO, libc::FIONREAD, &raw mut n) != 0 || n > 0 }
        }
        _ => false,
    }
}

/// 並び直すときに、前にだめだったことを伝える
#[derive(Default)]
struct Tried {
    avoid: Vec<String>,
    down: Option<(String, String)>,
    /// 始められなかった回数。つながるのに何度も始められないものを、いつまでも繰り返さない
    fails: u32,
    /// 枠を持ったものの中から頼んでいる
    nested: bool,
}

/// 実行先の様子と、流せる数
#[derive(Clone, Debug)]
pub struct Site {
    pub offer: Offer,
    pub slots: usize,
    /// 送る相手(SSH のとき)
    pub host: Option<crate::far::Host>,
    /// はっきり指されたときに、元へ戻すもの(設定の `except` で外した事実)
    pub lifted: places::Facts,
}

/// `garenne queue run`:順番を待ち、自分を `argv` に置き換える。戻るのは、流せなかったときだけ。列を使えなければ、
/// 一言出してそのまま流す
pub async fn run(sock: &Path, data: &Path, ask: Ask) -> Result<()> {
    use std::os::unix::process::CommandExt;
    let (bin, args) = ask.argv.split_first().context("流すコマンドが無い")?;
    let mut cmd = std::process::Command::new(bin);
    cmd.args(args);
    // もう枠を持っているものの中なら、並ばない。軽い枠しか持っていないのに重いものを流すときは、重い枠を待つ(重いものは軽い枠を
    // 待たないので、持ったまま待っても止まらない)
    let held = std::env::var_os(HELD_ENV).is_some_and(|s| s == sock.as_os_str());
    let light = std::env::var_os(WEIGHT_ENV).is_some_and(|w| w == Weight::Light.name());
    // 中から呼んだものも、ここではさせないことや、指した先があれば、決め直す(ほかの先の枠を待っても、互いに待ち合わない)
    let elsewhere =
        held && ask.at.as_deref() != Some(HERE) && (ask.at.is_some() || places::kept_from_here(&ask.needs()));
    if !held || (light && ask.weight == Weight::Heavy) || elsewhere {
        let queued_ms = now_ms();
        let mut tried = Tried { nested: held, ..Default::default() };
        loop {
            match wait_turn(sock, data, &ask, queued_ms, &tried).await? {
                Turn::Alone(why) => {
                    // 実行先を分けているのに黙ってここで流すと、ここではさせないと決めたことを始めてしまう
                    if ask.at.as_deref() != Some(HERE) && (ask.at.is_some() || !places::only_here()) {
                        bail!(
                            "列を使えないので、どこで流すかを決められない({})。この機械で流してよければ --at {HERE} を付ける",
                            crate::visible_line(&why)
                        );
                    }
                    eprintln!("garenne: 重い処理の列を使えないので、並ばずに流す({})", crate::visible_line(&why));
                    cmd.env_remove(WEIGHT_ENV);
                }
                Turn::Here => _ = cmd.env(WEIGHT_ENV, ask.weight.name()),
                Turn::At(at) => {
                    let name = at.name.clone();
                    let shown = crate::visible_line(&name);
                    // すぐ並び直して、使っていた枠を空ける
                    tried.down = None;
                    match run_at(sock, at, &ask).await? {
                        Missed::Down(why) => {
                            tried.fails += 1;
                            if tried.fails >= 5 {
                                let why = format!("{shown} で、{} 回続けて始められない: {why}", tried.fails);
                                crate::far::finish(crate::far::Outcome::NotStarted(why))
                            }
                            eprintln!("garenne: {shown} につながらない({why})。列に戻って待つ");
                            tried.down = Some((name, why));
                        }
                        Missed::Refused(why) if ask.at.is_some() => {
                            crate::far::finish(crate::far::Outcome::Refused(why))
                        }
                        Missed::Refused(why) => {
                            eprintln!("garenne: {shown} には送れない({why})。ほかで流せるのを待つ");
                            tried.avoid.push(name);
                        }
                    }
                    continue;
                }
            }
            break;
        }
        cmd.env(HELD_ENV, sock);
    }
    let e = cmd.exec();
    eprintln!("garenne: {} を流せない: {e}", crate::visible_line(&bin.to_string_lossy()));
    // シェルと同じ終了コード
    std::process::exit(if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 });
}

/// 送って流せなかったわけ(コマンドは動いていない)
enum Missed {
    /// つながらないか、向こうで始められない
    Down(String),
    /// この中身は送れないか、向こうのディスクの空きが足りない
    Refused(String),
}

/// 本体の決めた実行先 `to` に送って流し、同じ終わり方で終わる(戻らない)。始められなかったときだけ、わけを返す。相手は、本体が選んだ
/// ときのものを使う(設定を読み直すと、選んだあとに書き換わった別の相手へ送りうる)
async fn run_at(sock: &Path, to: crate::proto::At, ask: &Ask) -> Result<Missed> {
    use crate::far;
    let argv = ask.argv.iter().map(|a| a.to_str().map(String::from).context("コマンドが UTF-8 でない"));
    let argv: Vec<String> = argv.collect::<Result<_>>()?;
    let host = to.host.context("本体が、送る相手を返さなかった")?;
    let cwd_text = std::env::current_dir()?.to_string_lossy().into_owned();
    let cwd = std::env::current_dir()?;
    let (sock, rt) = (sock.to_path_buf(), tokio::runtime::Handle::current());
    let sent = move |s: &far::Start| {
        let op = crate::proto::Op::QueueSent { number: s.job.clone(), tree: s.tree.clone(), cwd: cwd_text };
        // 伝わらなくても流す(関門で数えられないだけ)
        let told = rt.block_on(async {
            let ask = crate::client::request(&sock, op);
            tokio::time::timeout(std::time::Duration::from_secs(10), ask).await.context("本体が答えない")?
        });
        if let Err(e) = told {
            eprintln!("garenne: 流す中身の番号を、本体に残せない: {}", crate::visible_line(&format!("{e:#}")));
        }
    };
    match tokio::task::spawn_blocking(move || far::run(&host, &cwd, &argv, sent)).await? {
        far::Outcome::Offline(why) | far::Outcome::NotStarted(why) => Ok(Missed::Down(why)),
        // 同じ先に頼み直すと、片付けを何度もくり返すので、送れないときと同じに、ほかの先を選ぶ
        far::Outcome::Refused(why) | far::Outcome::Full(why) => Ok(Missed::Refused(why)),
        o => far::finish(o),
    }
}

/// 順番が来たあと、どう流すか
enum Turn {
    /// この機械で流す
    Here,
    /// ほかの実行先で流す
    At(crate::proto::At),
    /// 列を使えない(わけ)
    Alone(String),
}

/// 順番を待つ
async fn wait_turn(sock: &Path, data: &Path, ask: &Ask, queued_ms: u64, tried: &Tried) -> Result<Turn> {
    use crate::client;
    use std::time::Duration;
    use tokio::io::AsyncBufReadExt;
    use tokio::time::{Instant, sleep, timeout};
    let (cmd, needs) = (ask.cmd(), ask.needs());
    let op = || crate::proto::Op::QueueRun {
        cmd: cmd.clone(),
        cwd: std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
        task: std::env::var(crate::task::TASK_ENV).ok().filter(|t| !t.is_empty()),
        weight: ask.weight,
        priority: ask.priority,
        alone: ask.alone,
        queued_ms,
        needs: needs.clone(),
        at: ask.at.clone(),
        avoid: tried.avoid.clone(),
        down: tried.down.clone(),
        nested: tried.nested,
    };
    if let Err(e) = client::ensure_server(sock, data).await {
        return Ok(Turn::Alone(format!("{e:#}")));
    }
    // 本体が入れ替わっているあいだは、つながらなくても待つ
    let mut swapping: Option<Instant> = None;
    let mut told = false;
    loop {
        let got = match timeout(Duration::from_secs(10), client::request(sock, op())).await {
            Ok(r) => r,
            Err(_) => Err(anyhow::anyhow!("本体が答えない")),
        };
        let (res, mut stream) = match got {
            Ok(x) => x,
            Err(e) => {
                let why = format!("{e:#}");
                if why.contains(crate::proto::STOPPING) {
                    swapping.get_or_insert_with(Instant::now);
                }
                match swapping {
                    Some(at) if at.elapsed() < Duration::from_secs(60) => {
                        // 誰も立て直さなければ、自分で立てる
                        if at.elapsed() > Duration::from_secs(10) {
                            let _ = client::ensure_server(sock, data).await;
                        }
                        sleep(Duration::from_millis(500)).await;
                        continue;
                    }
                    _ => return Ok(Turn::Alone(why)),
                }
            }
        };
        let mut line = String::new();
        let mut next = std::pin::pin!(stream.read_line(&mut line));
        let read = match timeout(Duration::from_millis(500), &mut next).await {
            Ok(r) => r,
            Err(_) => {
                if !told {
                    told = true;
                    tell_waiting(&res);
                }
                next.await
            }
        };
        if read.unwrap_or(0) == 0 {
            // 本体が入れ替わった。元の順番で並び直す
            swapping = Some(Instant::now());
            sleep(Duration::from_millis(500)).await;
            continue;
        }
        let go: crate::proto::Response = serde_json::from_str(&line).context("本体の答えが読めない")?;
        if !go.ok {
            bail!("{}", go.error.unwrap_or_default());
        }
        if told {
            eprintln!("garenne: 順番が来たので流す({}待った)", length(now_ms().saturating_sub(queued_ms)));
        }
        let asked_here = ask.at.as_deref() == Some(HERE);
        return match go.at {
            Some(at) if at.name != HERE => {
                eprintln!("garenne: {} で流す(できたファイルは、こちらには戻らない)", crate::visible_line(&at.name));
                Ok(Turn::At(at))
            }
            // 前の版の本体は、要ることも指した先も読まずに、ここで流させようとする
            None if !asked_here && (ask.at.is_some() || !places::only_here()) => {
                bail!("動いている本体が、実行先の設定を見ていない(版が古いか、設定の置き場が違う)。本体を立て直す")
            }
            _ => Ok(Turn::Here),
        };
    }
}

fn tell_waiting(res: &crate::proto::Response) {
    let Some((q, me)) = res.queue.as_ref().zip(res.queued) else { return };
    let Some(i) = q.waiting.iter().position(|j| j.job.id == me) else { return };
    let same = |j: &&JobView| j.job.weight == q.waiting[i].job.weight;
    let eta = q.waiting[i].eta_ms.map(|ms| format!("。あと{}くらい", length(ms))).unwrap_or_default();
    eprintln!(
        "garenne: 重い処理の列で待つ({}ものが、動いている {} 件・前に {} 件{eta})。様子は `garenne queue` で見る",
        q.waiting[i].job.weight.label(),
        q.running.iter().filter(same).count(),
        q.waiting[..i].iter().filter(same).count(),
    );
    if let Some(w) = q.warning.as_ref().filter(|_| q.waiting[i].disk) {
        eprintln!("garenne: 注意:{}", crate::visible(w));
    }
}

/// `garenne queue` の出力
pub fn print(q: &QueueView) {
    let who = |j: &JobView| match (&j.title, j.role, &j.job.by) {
        (Some(t), ..) => format!("タスク「{}」", crate::visible_line(t)),
        (None, Some(crate::session::Role::Desk), _) => "メインエージェント".into(),
        (None, _, Some(_)) => "タスクの外のセッション".into(),
        (None, _, None) => "人".into(),
    };
    let what = |j: &JobView| {
        let cmd = crate::visible_line(&j.job.cmd);
        let cut: String = cmd.chars().take(100).collect();
        if cut.len() < cmd.len() { format!("{cut}…") } else { cut }
    };
    let now = now_ms();
    let since = |at: u64| length(now.saturating_sub(at));
    let ends = |j: &JobView| match j.ends_ms {
        Some(at) => format!("{}ごろ終わる", crate::routine::clock_label(at)),
        None if j.usual_ms.is_some() && j.job.started_ms.is_some() => "いつもより長い".into(),
        None => "終わりは分からない".into(),
    };
    println!(
        "動いているもの({}。重いものは {} つ、軽いものは {} つ、重いものと並べる短いものは {} つまで)",
        q.running.len(),
        q.heavy,
        q.light,
        q.short
    );
    let weight = |j: &Job| match (j.aside, j.short) {
        (true, _) => "短い(並べて流す)",
        (false, true) => "短い",
        _ => j.weight.label(),
    };
    for j in &q.running {
        let usual = j.usual_ms.map(|ms| format!("(いつもは{})", length(ms))).unwrap_or_default();
        let ran = since(j.job.started_ms.unwrap_or(now));
        let at = j.job.sent.as_ref().map(|s| format!("@{}", crate::visible_line(&s.at))).unwrap_or_default();
        println!("  {}{at}\t{ran}{usual}\t{}\t{}\t{}", weight(&j.job), ends(j), who(j), what(j));
    }
    println!("待っているもの({}。流す順)", q.waiting.len());
    for j in &q.waiting {
        let eta = j.eta_ms.map(|ms| format!("(あと{}くらい)", length(ms))).unwrap_or_default();
        let kind = format!("{}・{}", weight(&j.job), j.job.priority.label());
        println!("  {kind}\t{}待った{eta}\t{}\t{}\t{}", since(j.job.queued_ms), ends(j), who(j), what(j));
        if let Some(why) = &j.hold {
            println!("    流せる先が無い:{}", crate::visible_line(why));
        }
    }
    if let Some(w) = &q.warning {
        eprintln!("garenne: 注意:{}", crate::visible(w));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(name: &str) -> (Queue, PathBuf) {
        let dir = std::env::temp_dir().join(format!("garenne-queue-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (Queue::load(&dir).unwrap(), dir)
    }

    fn job(cmd: &str, weight: Weight, priority: Priority, queued_ms: u64) -> Job {
        Job {
            id: 0,
            by: None,
            task: None,
            place: "/r".into(),
            cmd: cmd.into(),
            weight,
            priority,
            queued_ms,
            started_ms: None,
            proc: None,
            short: false,
            aside: false,
            guess_ms: None,
            alone: false,
            first_ms: None,
            needs: vec![],
            wish: None,
            avoid: vec![],
            sent: None,
            host: None,
        }
    }

    fn names(jobs: &[Job]) -> Vec<&str> {
        jobs.iter().map(|j| j.cmd.as_str()).collect()
    }

    #[test]
    fn a_place_elsewhere_keeps_its_own_turns() {
        let (mut q, dir) = queue("elsewhere");
        let site = |name: &str, slots, facts: &[(&str, &str)]| Site {
            offer: Offer {
                name: name.into(),
                facts: facts.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
                space: Space::Free,
            },
            slots,
            host: None,
            lifted: Default::default(),
        };
        let sites = [site(HERE, 1, &[]), site("studio", 2, &[("build", "true")])];
        let build = |cmd: &str, at| {
            let needs = vec!["build".parse().unwrap()];
            Job { needs, ..job(cmd, Weight::Heavy, Priority::Normal, at) }
        };
        let one = Limits { heavy: 1, light: 1, short: 0 };
        let start = |q: &mut Queue| -> Vec<String> {
            q.start_ready(one, &sites, || false).into_iter().map(|j| j.cmd).collect()
        };
        // 要ることを言わないものは、いつもこの機械で、枠の数を守る
        let a = q.add(job("step", Weight::Heavy, Priority::Normal, 1));
        let b = q.add(job("step2", Weight::Heavy, Priority::Normal, 2));
        assert_eq!(start(&mut q), ["step"]);
        assert!(q.running()[0].is_here());
        // ここの枠が埋まっていても、向こうで流せるものは始まる
        let c = q.add(build("far1", 3));
        assert_eq!(start(&mut q), ["far1"]);
        assert!(!q.running()[1].is_here());
        // 並べないものが待っていれば、あとから来たものに追い越されない
        let d = q.add(Job { alone: true, ..build("alone", 4) });
        let e = q.add(build("far2", 5));
        assert_eq!(start(&mut q), Vec::<String>::new());
        assert!(q.stuck(d.0, &sites).is_none());
        q.finish(c.0);
        assert_eq!(start(&mut q), ["alone"]);
        // どこも満たさないものは、わけが分かる
        let f = q.add(Job { needs: vec!["display".parse().unwrap()], ..build("no", 6) });
        assert!(q.stuck(f.0, &sites).is_some());
        // Xcode の無い機械どうしでも、`swift` はここで流せる。版の要るものは流せない
        let at = |need: &str, sites: &[Site]| {
            let j = Job { needs: vec![need.parse().unwrap()], ..build("swift", 7) };
            q.pick(&j, sites, true, &BTreeSet::new()).ok().map(|r| r.unwrap().at)
        };
        assert_eq!(at("xcode >= 1", &sites).as_deref(), Some(HERE));
        assert_eq!(at("xcode >= 26", &sites), None);
        // Xcode のある先があれば、そちらで流す
        let with = [site(HERE, 1, &[]), site("mini", 1, &[("xcode", "26.1")])];
        assert_eq!(at("xcode >= 1", &with).as_deref(), Some("mini"));
        drop((a, b, e));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_what_is_known_to_be_a_check_can_be_sent() {
        let has = |cmd: &str, w: &str| needs_of(cmd).iter().any(|n| n.to_string().split(' ').next() == Some(w));
        for cmd in [
            "cargo test -q -p garenne --lib",
            "cargo +nightly clippy",
            "nix flake check --print-build-logs",
            "nix build --no-link",
            "nix develop --max-jobs 1 -c bash -c 'cargo fmt --check && cargo test 2>/dev/null'",
            "swift build --package-path app",
            "scripts/ios.sh check",
            "timeout 90 cargo test -- --skip stale_core",
            "sh -c 'cd app && RUST_LOG=info cargo test 2>&1 | tail -5'",
        ] {
            assert!(has(cmd, "build") && !has(cmd, "human-files"), "{cmd}: {:?}", needs_of(cmd));
        }
        // 書き換えるもの・この機械のものに触れるもの・分からないもの
        for cmd in [
            "cargo build --release",
            "nix develop -c bash -c 'cargo fmt; cargo test'",
            "cargo test --manifest-path ../other/Cargo.toml",
            "cargo run -- ${HOME}/data.json",
            "cargo test > /tmp/log",
            "cargo test --target-dir=$TMPDIR/t",
            "cargo update",
            "nix run .#tool",
            "make test",
            "scripts/verify.sh app x",
            "./check.sh",
            "rg cargo",
            "cargo clippy --fix --allow-dirty",
            "sh -c 'python3 gen.py && cargo test'",
            "sh -c 'cargo test > result.txt'",
            "sh -c 'cargo test && git push'",
            "sh -c 'cargo test --features \"$FEATURES\"'",
            "sh -c 'cargo test $(cat list)'",
            "sh -c 'cargo test &'",
            "nix build -o out",
            "nix flake check --override-input lib path:../lib",
            "nix build git+file:///abs",
            "nix develop",
        ] {
            assert!(has(cmd, "human-files"), "{cmd}: {:?}", needs_of(cmd));
        }
        for cmd in ["nix run .#tool", "swift run Foo", "cargo llvm-cov", "sh -c 'x; cargo +nightly -q test'"] {
            assert!(has(cmd, "build"), "{cmd}");
        }
        assert!(has("make test", "build") && has("cargo build", "build") && !has("rg cargo", "build"));
        assert!(has("cargo test", "tool.cargo") && !has("nix develop -c cargo test", "tool.cargo"));
        assert!(has("scripts/ios.sh check", "xcode") && !has("cargo test", "xcode"));
        for cmd in ["swift test", "swift build --package-path app", "nix develop -c swift test"] {
            assert_eq!(has(cmd, "xcode"), cfg!(target_os = "macos"), "{cmd}");
        }
    }

    #[test]
    fn a_person_can_move_one_to_the_front_or_take_it_back() {
        let (mut q, dir) = queue("ops");
        let add = |q: &mut Queue, cmd: &str, at, proc| {
            let (id, rx) = q.add(Job { proc, ..job(cmd, Weight::Heavy, Priority::Normal, at) });
            (Which { id, queued_ms: at }, rx)
        };
        // 同じプロセスが並び直すと、前の分は終わったことになるので、別々にする
        let me = |n| Some((std::process::id(), n));
        let alive = |pid| Some((pid, crate::process::process_start(pid).unwrap()));
        // 読み直したときに、終わったものとされないように、生きているプロセスを使う
        let (mine, parent) = (alive(std::process::id()), alive(std::os::unix::process::parent_id()));
        let (now, _rx) = add(&mut q, "now", 0, mine);
        assert_eq!(names(&q.start_ready(Limits { heavy: 1, light: 1, short: 0 }, &[], || false)), ["now"]);
        let (a, _a) = add(&mut q, "a", 1, me(2));
        let (b, mut b_rx) = add(&mut q, "b", 2, parent);
        let (step, _s) = add(&mut q, "step", 3, None);
        let order = |q: &Queue| q.waiting.iter().map(|(j, _)| j.cmd.clone()).collect::<Vec<_>>();
        q.first(b).unwrap();
        assert_eq!(order(&q), ["b", "a", "step"]);
        q.first(step).unwrap();
        assert_eq!(order(&q), ["step", "b", "a"]);
        // 本体が入れ替わって並び直しても、先頭のまま
        let mut next = Queue::load(&dir).unwrap();
        let (_, _a2) = add(&mut next, "a", 1, me(2));
        let (_, _b2) = add(&mut next, "b", 2, parent);
        assert_eq!(order(&next), ["b", "a"]);
        // 流し始めたと書いたあと、伝える前に入れ替わっても
        assert_eq!(names(&next.start_ready(Limits { heavy: 2, light: 1, short: 0 }, &[], || false)), ["b"]);
        for _ in 0..2 {
            let mut next = Queue::load(&dir).unwrap();
            let (_, _a3) = add(&mut next, "a", 1, me(2));
            let (_, _b3) = add(&mut next, "b", 2, parent);
            assert_eq!(order(&next), ["b", "a"]);
        }
        drop(next);
        // 番号だけ同じ、別のもの
        assert!(q.withdraw(Which { queued_ms: 9, ..b }).is_err());
        assert_eq!(q.withdraw(b).unwrap().cmd, "b");
        assert!(b_rx.try_recv().is_err() && order(&q) == ["step", "a"]);
        assert!(q.was_withdrawn(b.id) && !q.was_withdrawn(b.id) && !q.was_withdrawn(a.id));
        // 段・動いているもの・もう無いものは、断る
        assert!(q.withdraw(step).is_err() && q.first(now).is_err() && q.first(b).is_err() && q.stopping(a).is_err());
        // 止めたものは、流す長さの見込みに入れない
        assert_eq!(q.stoppable(now).unwrap().0.cmd, "now");
        assert!(q.stopped.is_empty());
        q.stopping(now).unwrap();
        q.finish(now.id);
        assert!(q.past.is_empty() && q.ran.is_empty() && q.done.len() == 1);
        // 長引いて止めたものは、いつも短くても、しばらく短いものと見なさない
        let short = || job("short", Weight::Heavy, Priority::Normal, 0);
        let end = |q: &mut Queue, ms, stopped| {
            let (exit, signal) = if stopped { (None, Some(9)) } else { (Some(0), None) };
            q.apply(0, Event::Ended { job: short(), waited_ms: 0, ran_ms: Some(ms), exit, signal, head: None, stopped })
        };
        (0..SHORT_PAST).for_each(|_| end(&mut q, 1000, false));
        assert!(q.is_short(&short()));
        end(&mut q, 1000, true);
        assert!(q.is_short(&short()));
        end(&mut q, SHORT_MS + 1, true);
        assert!(!q.is_short(&short()) && q.usual(&short()) == Some(1000));
        (0..SHORT_PAST).for_each(|_| end(&mut q, 1000, false));
        assert!(q.is_short(&short()) && q.hung.is_empty());
        assert!(Queue::load(&dir).unwrap().past.is_empty());
        // もう終わっているのに、本体がまだ気付いていないもの
        q.running.push(Job {
            proc: me(5),
            started_ms: Some(1),
            id: 99,
            ..job("gone", Weight::Heavy, Priority::Normal, 7)
        });
        assert!(q.stopping(Which { id: 99, queued_ms: 7 }).is_err() && !q.stopped.contains(&99));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn heavy_ones_run_one_at_a_time_in_order_of_priority_and_arrival() {
        use Priority::*;
        let (mut q, dir) = queue("order");
        let min = 60 * 1000;
        let mut keep = Vec::new();
        for (cmd, w, p, at) in [
            ("first", Weight::Heavy, Normal, 0),
            ("trial", Weight::Heavy, Trial, 0),
            ("normal", Weight::Heavy, Normal, min),
            ("merge", Weight::Heavy, Merge, 2 * min),
            // 長く待った試しのもの(80 分より前)は、あとから来たマージ待ちに追い越されない
            ("late-merge", Weight::Heavy, Merge, 81 * min),
            ("light-1", Weight::Light, Trial, 0),
            ("light-2", Weight::Light, Normal, min),
            ("light-3", Weight::Light, Normal, 2 * min),
        ] {
            keep.push(q.add(job(cmd, w, p, at)));
            if cmd == "first" {
                assert_eq!(names(&q.start_ready(Limits::default(), &[], || true)), ["first"]);
            }
        }
        // 軽いものは、重いものと別に、2つまで並ぶ
        let light = q.start_ready(Limits::default(), &[], || true);
        assert_eq!(names(&light), ["light-2", "light-3"]);
        // 待つのをやめたものは飛ばす
        let left = keep.iter().find(|(id, _)| *id == 3).unwrap().0;
        q.leave(left);
        let mut order = Vec::new();
        for _ in 0..3 {
            let id = q.running().iter().find(|j| j.weight == Weight::Heavy).unwrap().id;
            q.finish(id);
            order.extend(q.start_ready(Limits::default(), &[], || true).into_iter().map(|j| j.cmd));
        }
        assert_eq!(order, ["merge", "trial", "late-merge"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_was_running_is_kept_over_a_restart_and_lengths_are_learned() {
        let (mut q, dir) = queue("restart");
        let me = std::process::id();
        let proc = Some((me, crate::process::process_start(me).unwrap()));
        let two = Limits { heavy: 3, light: 1, short: 1 };
        let mut keep = Vec::new();
        for (cmd, proc) in [("alive", proc), ("dead", Some((me, 1))), ("done", None)] {
            keep.push(q.add(Job { proc, ..job(cmd, Weight::Heavy, Priority::Normal, now_ms()) }));
        }
        let ids: Vec<u64> = q.start_ready(two, &[], || true).iter().map(|j| j.id).collect();
        q.finish(ids[2]);
        let mut q = Queue::load(&dir).unwrap();
        assert_eq!(names(q.running()), ["alive"]);
        // 終わりを見たものだけ、長さを覚えている
        let known = |q: &Queue, cmd| q.usual(&job(cmd, Weight::Heavy, Priority::Normal, 0)).is_some();
        assert_eq!([known(&q, "done"), known(&q, "dead")], [true, false]);
        // 流し始めたと伝わらなかったものが並び直したら、前の枠を戻す
        let (_, _rx) = q.add(Job { proc, ..job("alive", Weight::Heavy, Priority::Normal, 0) });
        assert!(q.running().is_empty());
        assert_eq!(names(&q.start_ready(Limits::default(), &[], || true)), ["alive"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_wait_is_estimated_from_past_lengths() {
        let (mut q, dir) = queue("eta");
        for ms in [1000, 600_000, 500_000] {
            let j = Job { started_ms: Some(0), ..job("a", Weight::Heavy, Priority::Normal, 0) };
            q.apply(
                0,
                Event::Ended {
                    job: j,
                    waited_ms: 0,
                    ran_ms: Some(ms),
                    exit: None,
                    signal: None,
                    head: None,
                    stopped: false,
                },
            );
        }
        let _a = q.add(job("a", Weight::Heavy, Priority::Normal, 0));
        q.start_ready(Limits::default(), &[], || true);
        let _b = q.add(job("a", Weight::Heavy, Priority::Normal, 1));
        let _c = q.add(job("new", Weight::Heavy, Priority::Normal, 11 * 60_000));
        let _d = q.add(job("a", Weight::Heavy, Priority::Normal, 2 * 60_000));
        let v = q.view(Limits::default(), &[], None);
        assert_eq!(v.running[0].usual_ms, Some(500_000));
        let eta: Vec<_> = v.waiting.iter().map(|j| j.eta_ms).collect();
        assert!(eta[0].is_some_and(|ms| (490_000..=500_000).contains(&ms)), "{eta:?}");
        assert!(eta[1].is_some_and(|ms| (990_000..=1_000_000).contains(&ms)), "{eta:?}");
        // 前に、初めて流すものがいる
        assert_eq!(eta[2], None);
        let now = now_ms();
        let ends = |j: &JobView| j.ends_ms.map(|at| (at.saturating_sub(now) + 5000) / 10_000);
        assert_eq!((ends(&v.running[0]), ends(&v.waiting[0]), ends(&v.waiting[2])), (Some(50), Some(100), None));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `cmd` を前に流した長さを覚えさせる
    fn learn(q: &mut Queue, cmd: &str, ran: &[u64], exit: i32) {
        for ms in ran {
            let job = job(cmd, Weight::Heavy, Priority::Normal, 0);
            q.apply(
                0,
                Event::Ended {
                    job,
                    waited_ms: 0,
                    ran_ms: Some(*ms),
                    exit: Some(exit),
                    signal: None,
                    head: None,
                    stopped: false,
                },
            );
        }
    }

    #[test]
    fn shorter_ones_go_first_within_a_priority_until_the_others_have_waited() {
        use Priority::*;
        let (mut q, dir) = queue("length");
        let min = 60 * 1000;
        learn(&mut q, "2min", &[2 * min; 2], 0);
        learn(&mut q, "9min", &[9 * min], 0);
        learn(&mut q, "hours", &[300 * min], 0);
        // ほとんどは速くても、長いことがあれば長いとみなす
        learn(&mut q, "varies", &[8 * min, 2000, 2000, 2000], 0);
        // すぐ落ちた回が続いても、短いとみなさない
        learn(&mut q, "varies", &[1000; 9], 1);
        // 終わり方の分からないものは、近い5回だけで見る
        for ran in [8 * min, 2000, 2000, 2000, 2000, 2000] {
            let job = job("steps", Weight::Heavy, Normal, 0);
            q.apply(
                0,
                Event::Ended {
                    job,
                    waited_ms: 0,
                    ran_ms: Some(ran),
                    exit: None,
                    signal: None,
                    head: None,
                    stopped: false,
                },
            );
        }
        assert_eq!(q.longest(&job("steps", Weight::Heavy, Normal, 0)), Some(2000));
        let mut keep = Vec::new();
        for (cmd, p, at) in [
            ("hours", Normal, 0),
            ("9min", Normal, 0),
            ("varies", Normal, 0),
            ("new", Normal, 0),
            ("2min", Normal, min),
            // マージ待ちは、長くても、先に来た短いものより先
            ("hours", Merge, 15 * min),
            // 待った長さが見込みの差の2倍を超えたら、短いものにも追い越されない
            ("2min", Normal, 18 * min),
        ] {
            keep.push(q.add(job(cmd, Weight::Heavy, p, at)));
        }
        let order: Vec<_> = q.waiting.iter().map(|(j, _)| (j.cmd.as_str(), j.queued_ms / min)).collect();
        let want = [("hours", 15), ("2min", 1), ("new", 0), ("varies", 0), ("9min", 0), ("hours", 0), ("2min", 18)];
        assert_eq!(order, want);
        let first = q.start_ready(Limits::default(), &[], || false).remove(0);
        assert_eq!(first.guess_ms, Some(300 * min));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_what_is_always_short_counts_as_short() {
        let (mut q, dir) = queue("short");
        let is = |q: &Queue, cmd| q.is_short(&job(cmd, Weight::Heavy, Priority::Normal, 0));
        learn(&mut q, "twice", &[5000; 2], 0);
        learn(&mut q, "always", &[5000, 25_000, SHORT_MS], 0);
        // キャッシュが効いて数秒の回が続いても、前に長かったものは短くない
        learn(&mut q, "cached", &[200_000], 0);
        learn(&mut q, "cached", &[2000; SHORT_PAST - 1], 0);
        learn(&mut q, "broken", &[10; 9], 1);
        assert_eq!(
            ["new", "twice", "always", "cached", "broken"].map(|c| is(&q, c)),
            [false, false, true, false, false]
        );
        // 1回長引いたら、次からは重い
        learn(&mut q, "always", &[SHORT_MS + 1], 1);
        assert!(!is(&q, "always"));
        // 終わり方の分からないものは、証しにしない
        for _ in 0..3 {
            let job = job("unknown", Weight::Heavy, Priority::Normal, 0);
            q.apply(
                0,
                Event::Ended {
                    job,
                    waited_ms: 0,
                    ran_ms: Some(9),
                    exit: None,
                    signal: None,
                    head: None,
                    stopped: false,
                },
            );
        }
        assert!(!is(&q, "unknown"));
        // 軽いものは、短いものとして扱わない。同じものがいま長引いていれば、短くない
        learn(&mut q, "now", &[5000; 3], 0);
        assert!(is(&q, "now") && !q.is_short(&job("now", Weight::Light, Priority::Normal, 0)));
        q.running
            .push(Job { started_ms: Some(now_ms() - SHORT_MS - 1), ..job("now", Weight::Heavy, Priority::Normal, 0) });
        assert!(!is(&q, "now"));
        q.running.clear();
        learn(&mut q, "cached", &[2000], 0);
        assert!(is(&q, "cached"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_short_one_runs_beside_a_heavy_one_when_there_is_room() {
        use Priority::*;
        let (mut q, dir) = queue("aside");
        learn(&mut q, "s", &[5000; 3], 0);
        let mut keep = Vec::new();
        let mut add = |q: &mut Queue, cmd: &str, at| keep.push(q.add(job(cmd, Weight::Heavy, Normal, at)));
        for (cmd, at) in [("a", 0), ("b", 1), ("s", 2), ("s", 3)] {
            add(&mut q, cmd, at);
        }
        let some = Limits::default();
        // 余裕が無ければ並べない。それでも、重い枠が空けば先に流す
        let first = q.start_ready(some, &[], || false);
        assert_eq!((names(&first), first[0].short, first[0].aside), (vec!["s"], true, false));
        q.finish(first[0].id);
        let next = q.start_ready(some, &[], || false);
        assert_eq!(names(&next), ["s"]);
        q.finish(next[0].id);
        assert_eq!(names(&q.start_ready(some, &[], || panic!("重い枠が空いていれば、余裕は見ない"))), ["a"]);
        add(&mut q, "s", 4);
        add(&mut q, "s", 5);
        assert!(q.start_ready(some, &[], || false).is_empty());
        assert!(q.start_ready(Limits { short: 0, ..some }, &[], || true).is_empty());
        // 並べるのは1つまでで、重いもの(b)は、短いものが動いていても1つずつ
        let aside = q.start_ready(some, &[], || true);
        assert_eq!((names(&aside), aside[0].aside), (vec!["s"], true));
        assert!(q.start_ready(some, &[], || true).is_empty());
        // 並べたものが長引いたら、先の重いものが終わっても、次の重いものを始めない
        q.running.iter_mut().find(|j| j.aside).unwrap().started_ms = Some(now_ms() - SHORT_MS - 1);
        let a = q.running().iter().find(|j| j.cmd == "a").unwrap().id;
        q.finish(a);
        assert!(q.start_ready(some, &[], || true).is_empty());
        q.finish(aside[0].id);
        // 長引いたので、もう並べない
        assert_eq!((q.start_ready(some, &[], || true).len(), q.waiting.len()), (1, 1));
        // 本体を立て直しても、並べて流したことは残る
        let log = std::fs::read_to_string(dir.join("queue.jsonl")).unwrap();
        assert!(log.lines().any(|l| l.contains(r#""t":"ended""#) && l.contains(r#""aside":true"#)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_heavy_one_does_not_join_a_short_one_without_room() {
        use Priority::*;
        let (mut q, dir) = queue("join");
        learn(&mut q, "s", &[5000; 3], 0);
        learn(&mut q, "a", &[600_000; 3], 0);
        let some = Limits::default();
        let mut keep = vec![q.add(job("a", Weight::Heavy, Normal, 0))];
        q.start_ready(some, &[], || true);
        keep.push(q.add(job("s", Weight::Heavy, Normal, 1)));
        assert_eq!(names(&q.start_ready(some, &[], || true)), ["s"]);
        keep.push(q.add(job("b", Weight::Heavy, Normal, 2)));
        q.finish(keep[0].0);
        assert!(q.start_ready(some, &[], || false).is_empty());
        assert_eq!(names(&q.start_ready(some, &[], || true)), ["b"]);
        q.finish(keep[1].0);
        q.finish(keep[2].0);
        // ほかと並べないもの
        keep.push(q.add(Job { alone: true, ..job("a", Weight::Heavy, Normal, 3) }));
        assert_eq!(names(&q.start_ready(some, &[], || true)), ["a"]);
        keep.push(q.add(job("s", Weight::Heavy, Normal, 4)));
        keep.push(q.add(job("b", Weight::Heavy, Normal, 5)));
        assert!(q.start_ready(some, &[], || true).is_empty());
        assert!(q.start_ready(Limits { heavy: 2, ..some }, &[], || true).is_empty());
        let v = q.view(Limits { heavy: 2, ..some }, &[], None);
        assert!(v.waiting.iter().all(|j| j.eta_ms.is_none_or(|ms| ms > 500_000)), "{v:?}");
        // 並べた短いものが長引いているなら、次の重いものは、遅いほうが終わるまで始まらない
        q.running[0].alone = false;
        assert_eq!(names(&q.start_ready(some, &[], || true)), ["s"]);
        q.running[1].started_ms = Some(now_ms() - SHORT_MS - 1);
        let v = q.view(some, &[], None);
        assert!(v.waiting[0].eta_ms.is_some_and(|ms| ms > 500_000), "{v:?}");
        // 並べないものの番が来たら、短いものが終わるのを待つあいだ、後ろのものに追い越されない
        q.running[1].started_ms = Some(now_ms());
        keep.push(q.add(Job { alone: true, ..job("m", Weight::Heavy, Merge, 0) }));
        let a = q.running[0].id;
        q.finish(a);
        assert!(q.start_ready(some, &[], || true).is_empty());
        assert!(q.view(some, &[], None).waiting[0].eta_ms.is_some_and(|ms| ms > 1000));
        q.running[0].started_ms = Some(now_ms() - SHORT_MS - 1);
        keep.push(q.add(job("s2", Weight::Heavy, Normal, 6)));
        learn(&mut q, "s2", &[5000; 3], 0);
        assert!(q.start_ready(Limits { short: 2, ..some }, &[], || true).is_empty());
        learn(&mut q, "m", &[90_000; 3], 0);
        let eta = |q: &Queue| q.view(some, &[], None).waiting.iter().find(|j| j.job.cmd == "s2").unwrap().eta_ms;
        assert!(eta(&q).is_some_and(|ms| ms >= 90_000));
        // 先の重いものが動いているあいだは、並べないものの後ろでも並べられるので、見込みを出さない
        q.running[0].aside = false;
        assert_eq!(eta(&q), None);
        let s = q.running[0].id;
        q.finish(s);
        assert_eq!(names(&q.start_ready(some, &[], || true)), ["m"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn settings_and_words() {
        assert_eq!(Limits::parse("light = 4").unwrap(), Limits { heavy: 1, light: 4, short: 1 });
        assert_eq!(Limits::parse("short = 0").unwrap(), Limits { short: 0, ..Limits::default() });
        for bad in ["heavy = 0", "havy = 2", "heavy = -1"] {
            assert!(Limits::parse(bad).is_err(), "{bad}");
        }
        let argv: Vec<String> = ["sh", "-c", "echo 'a' b", ""].map(Into::into).into();
        assert_eq!(command_line(&argv), r"sh -c 'echo '\''a'\'' b' ''");
        let shown = [5_000, 65_000, 660_000, 3_900_000].map(length);
        assert_eq!(shown, ["5秒", "1分05秒", "11分", "1時間05分"]);
    }

    /// ディスクの空きが足りないあいだ:始まっていたはずのものを全部数え、列は元のまま。軽い枠を持って待つものがあっても、軽いものは始まる
    #[test]
    fn a_full_disk_holds_heavy_work_but_never_light() {
        let (mut q, dir) = queue("full");
        q.full = true;
        let two = Limits { heavy: 2, light: 1, short: 0 };
        let (ids, _turns): (Vec<u64>, Vec<_>) =
            ["a", "b", "c"].iter().zip(1..).map(|(c, n)| q.add(job(c, Weight::Heavy, Priority::Normal, n))).unzip();
        assert!(q.start_ready(two, &[], || true).is_empty());
        assert_eq!(names(&q.held_now(two, &[], || true)), ["a", "b"]);
        assert!(q.full && q.running().is_empty() && ids.iter().all(|id| q.is_waiting(*id)));
        let (outer, _turn) = q.add(job("outer", Weight::Light, Priority::Normal, 10));
        assert_eq!(names(&q.start_ready(two, &[], || true)), ["outer"]);
        let (_light, _wait) = q.add(job("light", Weight::Light, Priority::Normal, 11));
        assert!(q.start_ready(two, &[], || true).is_empty());
        // 1つの軽いものが、中から2つ頼んでも、空いたとみなす枠は1つ
        q.inside.extend([(ids[0], outer), (ids[1], outer)]);
        assert_eq!(names(&q.start_ready(two, &[], || true)), ["light"]);
        let (_more, _wait) = q.add(job("more", Weight::Light, Priority::Normal, 12));
        assert!(q.start_ready(two, &[], || true).is_empty());
        q.finish(outer);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

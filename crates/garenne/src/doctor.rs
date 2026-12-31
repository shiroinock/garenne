//! `garenne doctor`:記録の点検。記録の壊れ・残ったプロセス・使っていない枠・使っていないのに残っている設定を見つけて出す。
//!
//! 見るだけで、直しも消しもしない(片付け方のコマンドを添えるので、人が選んで流す)。本体が立たないときにも使えるよう、
//! 本体を通さず、記録を直に読む。題・本文・コマンドの引数は出さない。流した時刻と見つけた数は
//! `<データの置き場>/doctor.jsonl` に1行ずつ残す。

use crate::process::Seen;
use crate::queue::length;
use crate::session::SessionRec;
use crate::store::{append_json, now_ms, read_repaired};
use crate::task::TaskRec;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 記録の壊れ
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Broken {
    pub file: PathBuf,
    /// 1から数えた行(ファイルごと使えないものと、成果物には無い)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    pub why: String,
    /// 1か所の壊れで、ファイルごと使えなくなっている
    pub whole: bool,
}

/// 残ったプロセス(片付けるときにまとめて止めるもの)
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub kind: LeftKind,
    pub pids: Vec<u32>,
    /// プログラムの種類(引数は出さない)
    pub programs: Vec<String>,
    /// いちばん長く動いているものの、立ってからの長さ
    pub age_ms: u64,
    /// ほかの置き場のものなら、その場所。終わったセッションのものなら、セッションの作業フォルダ
    pub places: Vec<PathBuf>,
    /// 立てた仕事の題(分かれば)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum LeftKind {
    /// 終わった仕事が試しに立てた、ほかの置き場の本体・持ち手・画面
    Finished,
    /// ほかの置き場の本体・持ち手・画面で、つなぐソケットがもう無い
    Unreachable,
    /// 終わったセッションが残したもの
    Ended,
    /// ほかの置き場の本体・持ち手・画面(試しの途中かもしれない)
    Elsewhere,
}

/// 使っていない枠
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub path: PathBuf,
    /// 元のチェックアウト
    pub repo: PathBuf,
    pub bytes: u64,
    /// 空いていると言い切れない(消すと、使っているものや commit を失いかねない)わけ
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// 元のチェックアウトがもう無い
    pub orphan: bool,
}

#[derive(Serialize, Debug, Default)]
pub struct Report {
    /// この garenne の版
    pub version: &'static str,
    pub broken: Vec<Broken>,
    pub left: Vec<Left>,
    /// この7日に、本体が止めた、終わったセッションの残りもの
    pub swept: usize,
    pub slots: Vec<Slot>,
    /// 使っていないのに残っている、手で作った設定
    pub setups: Vec<crate::setup::Unused>,
    /// 残っている試しの置き場
    pub trials: Vec<crate::trial::Trial>,
    /// クラウドに未依頼のまま、決めた時間を過ぎたチケット
    pub cloud: Vec<LateTurn>,
    /// プロファイルに固定してあり、もっと新しいものが出ているモデル
    pub models: Vec<String>,
    /// 確かめられなかったこと
    pub unknown: Vec<String>,
}

/// クラウドに未依頼のまま、決めた時間を過ぎたチケット
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct LateTurn {
    pub ticket: String,
    pub age_ms: u64,
}

/// 点検の記録の1行
#[derive(Serialize, Deserialize)]
struct Line {
    v: u32,
    /// 始めた時刻
    at_ms: u64,
    ran_ms: u64,
    broken: usize,
    left: usize,
    /// 残ったプロセスのうち、終わったセッションが残したもの(本体が止めるので、増えないはず)
    #[serde(default)]
    ended: usize,
    slots: usize,
    slot_bytes: u64,
    #[serde(default)]
    setups: usize,
    #[serde(default)]
    trials: usize,
    #[serde(default)]
    trial_bytes: u64,
    #[serde(default)]
    cloud: usize,
    unknown: usize,
}

const LINE_VERSION: u32 = 1;

/// 1行を確かめる。だめなら、そのわけ
type Check = fn(&[u8]) -> Result<(), String>;

fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

fn check_period(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<crate::stats::Period>(raw, None)
}

/// 置き場の頭にある記録
const FILES: &[(&str, Check)] = &[
    ("sessions.jsonl", crate::session::check_line),
    ("questions.jsonl", crate::question::check_line),
    ("tickets.jsonl", crate::ticket::check_line),
    ("routines.jsonl", crate::routine::check_line),
    ("scope.jsonl", crate::scope::check_line),
    ("starts.jsonl", crate::room::check_line),
    ("queue.jsonl", crate::queue::check_line),
    ("waits.jsonl", crate::waits::check_line),
    ("subagents.jsonl", crate::subagents::check_line),
    ("phone.jsonl", crate::phone::check_line),
    ("operate.jsonl", crate::operate::check_line),
    ("usage.jsonl", crate::usage::check_line),
    ("names.jsonl", crate::naming::check_line),
    ("windows.jsonl", crate::windows::check_line),
    (crate::leftover::FILE, crate::leftover::check_line),
    (crate::duties::FILE, crate::duties::check_line),
    ("window-gates.jsonl", crate::windows::check_gate_line),
    ("codex-gates.jsonl", crate::windows::check_gate_line),
    (crate::ask_stop::FILE, crate::ask_stop::check_line),
    ("stats.jsonl", check_period),
    ("doctor.jsonl", check_line),
];

pub async fn run(data: &Path) -> Result<Report> {
    let at_ms = now_ms();
    let mut r = Report { version: crate::version(), ..Default::default() };
    let known = records(data, &mut r, true);
    let alive = alive(&known.sessions, &mut r.unknown).await;
    let pty = garenne_pty::socket_path();
    let ptys: BTreeSet<PathBuf> = known.sessions.values().map(|s| PathBuf::from(&s.pty_sock)).chain([pty]).collect();
    let seen = crate::process::seen();
    r.left = left(&seen, data, &ptys, &known, &alive);
    if let Ok(Some(raw)) = crate::store::read_only(&data.join(crate::leftover::FILE)) {
        r.swept = crate::leftover::count_since(&raw, at_ms.saturating_sub(7 * 86_400_000));
    }
    match crate::worktree::root() {
        Ok(root) => slots(&root, data, &seen, &known, &alive, &mut r),
        Err(e) => r.unknown.push(format!("枠の置き場が分からない: {e:#}")),
    }
    match crate::setup::look(data) {
        Ok(u) => r.setups = u,
        Err(e) => r.unknown.push(format!("手で作った設定の残りを見られない: {e:#}")),
    }
    match crate::trial::list(true) {
        Ok(v) => r.trials = v,
        Err(e) => r.unknown.push(format!("試しの置き場を調べられない: {e:#}")),
    }
    match crate::cloud::Limits::load() {
        Ok(s) => {
            let late = known.turns.late(at_ms, s.remind_ms()).into_iter().filter(|t| t.2);
            r.cloud = late.map(|(ticket, at, _)| LateTurn { ticket, age_ms: at_ms.saturating_sub(at) }).collect();
        }
        Err(e) => r.unknown.push(format!("クラウドに未依頼のチケットを見られない: {e:#}")),
    }
    match crate::profile::load() {
        Ok(Some(all)) => {
            let old =
                crate::models::outdated(&all, crate::models::own_codex_home().as_deref(), &crate::models::seen(data));
            r.models = old.found;
            r.unknown.extend(old.unknown);
        }
        Ok(None) => {}
        Err(e) => r.unknown.push(format!("固定したモデルが最新かを見られない: {e:#}")),
    }
    if data.is_dir() {
        let line = Line {
            v: LINE_VERSION,
            at_ms,
            ran_ms: now_ms().saturating_sub(at_ms),
            broken: r.broken.len(),
            left: r.left.len(),
            ended: r.left.iter().filter(|l| l.kind == LeftKind::Ended).map(|l| l.pids.len()).sum(),
            slots: r.slots.len(),
            slot_bytes: r.slots.iter().map(|s| s.bytes).sum(),
            setups: r.setups.iter().filter(|u| u.kept.is_none()).count(),
            trials: r.trials.len(),
            trial_bytes: r.trials.iter().map(|t| t.bytes).sum(),
            cloud: r.cloud.len(),
            unknown: r.unknown.len(),
        };
        let file = data.join("doctor.jsonl");
        // 点検の記録を書けなくても、見つけたものは出す
        if let Err(e) = read_repaired(&file).and_then(|_| append_json(&file, &line)) {
            r.unknown.push(format!("点検した記録を残せない: {e:#}"));
        }
    } else {
        r.unknown.push(format!("データの置き場が無い(点検した記録も残していない): {}", data.display()));
    }
    Ok(r)
}

/// 使っていないと確かめられた枠の `target` と、その大きさ(使っているかもしれないものは入れない)。確かめきれなければ None
pub(crate) async fn idle_targets(data: &Path) -> Option<Vec<(PathBuf, u64)>> {
    let mut r = Report::default();
    let known = records(data, &mut r, false);
    let alive = alive(&known.sessions, &mut r.unknown).await;
    if known.tasks_broken {
        return None;
    }
    slots(&crate::worktree::root().ok()?, data, &crate::process::seen(), &known, &alive, &mut r);
    let idle = r.slots.into_iter().filter(|s| s.blocked.is_none()).map(|s| s.path.join("target"));
    Some(idle.filter(|t| t.is_dir()).map(|t| (size(&t), t)).map(|(b, t)| (t, b)).collect())
}

/// 記録から分かったこと
#[derive(Default)]
struct Known {
    sessions: BTreeMap<String, SessionRec>,
    turns: crate::ticket::Tickets,
    tasks: BTreeMap<String, TaskRec>,
    /// タスクの記録に、読めないものがある(枠が使われていないと言い切れない)
    tasks_broken: bool,
}

/// ファイルを読む。無ければ None。書いている途中の行を、壊れと間違えないように、改行で終わっていなければ少し待って読み直す
fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    for _ in 0..3 {
        let got = crate::store::read_only(path)?;
        if got.as_ref().is_none_or(|b| b.last().is_none_or(|c| *c == b'\n')) {
            return Ok(got);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    crate::store::read_only(path)
}

/// 記録を読み、読めない行を `out` に足す。返すのは、完全な行だけの中身
fn file(path: &Path, check: Option<Check>, out: &mut Vec<Broken>) -> Option<Vec<u8>> {
    let mut buf = match read(path) {
        Ok(b) => b?,
        Err(e) => {
            out.push(Broken {
                file: path.into(), line: None, why: format!("本体が開けない({e:#})"), whole: true
            });
            return None;
        }
    };
    let good = buf.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    if let Some(check) = check {
        for (i, raw) in buf[..good].split(|&c| c == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
            if let Err(why) = check(raw) {
                out.push(Broken { file: path.into(), line: Some(i + 1), why, whole: false });
            }
        }
    }
    if good < buf.len() {
        let line = buf[..good].iter().filter(|&&b| b == b'\n').count() + 1;
        let why = "途中で切れている(本体が次に読むときに切り詰める)".into();
        out.push(Broken { file: path.into(), line: Some(line), why, whole: false });
        buf.truncate(good);
    }
    Some(buf)
}

/// フォルダの中身(名前の順)。無ければ空
fn entries(dir: &Path, unknown: &mut Vec<String>) -> Vec<PathBuf> {
    match std::fs::read_dir(dir) {
        Ok(d) => {
            let mut v: Vec<_> = d.filter_map(|e| Some(e.ok()?.path())).collect();
            v.sort();
            v
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            unknown.push(format!("{} を読めない: {e}", dir.display()));
            Vec::new()
        }
    }
}

/// 記録を読む。`deep` なら、段の出力と証拠の中身まで確かめる
fn records(data: &Path, r: &mut Report, deep: bool) -> Known {
    let mut known = Known::default();
    let whole = |path: &Path, e: anyhow::Error| Broken {
        file: path.into(),
        line: None,
        why: format!("ファイルごと使えない({e:#})"),
        whole: true,
    };
    for &(name, check) in FILES {
        let path = data.join(name);
        let buf = file(&path, Some(check), &mut r.broken);
        match name {
            "sessions.jsonl" => known.sessions = crate::session::parse(&path, &buf.unwrap_or_default(), |_| {}),
            "tickets.jsonl" => known.turns = crate::ticket::Tickets::parse(&buf.unwrap_or_default()),
            _ => {}
        }
    }
    for path in entries(&data.join("inbox"), &mut r.unknown) {
        if path.extension().is_some_and(|e| e == "jsonl")
            && let Some(buf) = file(&path, None, &mut r.broken)
        {
            let skipped = |n, why| r.broken.push(Broken { file: path.clone(), line: Some(n), why, whole: false });
            if let Err(e) = crate::store::check_inbox(&path, &buf, skipped) {
                r.broken.push(whole(&path, e));
            }
        }
    }
    let mut blobs: BTreeSet<String> = BTreeSet::new();
    let unknown = r.unknown.len();
    for dir in entries(&data.join("tasks"), &mut r.unknown) {
        let Some(id) = dir.file_name().and_then(|n| n.to_str()).filter(|n| crate::task::valid_task_id(n)) else {
            continue;
        };
        let path = dir.join("events.jsonl");
        let before = r.broken.len();
        if let Some(buf) = file(&path, Some(crate::task::check_line), &mut r.broken) {
            for l in buf.split(|&c| c == b'\n').filter_map(|l| serde_json::from_slice(l).ok()) {
                blob_names(&l, &mut blobs);
            }
            match crate::task::parse(id, &path, &buf, |_| {}) {
                Ok(t) => known.tasks.extend(t.map(|t| (id.to_string(), t))),
                Err(e) => r.broken.push(whole(&path, e)),
            }
        }
        known.tasks_broken |= r.broken.len() > before;
    }
    known.tasks_broken |= r.unknown.len() > unknown;
    for dir in entries(&data.join("projects"), &mut r.unknown) {
        file(&dir.join("decisions.jsonl"), Some(crate::task::check_decision), &mut r.broken);
    }
    for name in blobs.into_iter().filter(|_| deep) {
        if let Err(e) = crate::blob::get(data, &name) {
            let file =
                data.join("blobs/sha256").join(&name["sha256:".len()..][..2]).join(&name["sha256:".len()..][2..]);
            r.broken.push(Broken {
                file, line: None, why: format!("段の出力か証拠が使えない({e:#})"), whole: true
            });
        }
    }
    known
}

/// 記録の中の、成果物の名前(`sha256:<16進>` だけの文字列)を集める
fn blob_names(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::String(s) => {
            let hex = s.strip_prefix("sha256:").unwrap_or_default();
            if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                out.insert(s.clone());
            }
        }
        Value::Array(a) => a.iter().for_each(|v| blob_names(v, out)),
        Value::Object(o) => o.values().for_each(|v| blob_names(v, out)),
        _ => {}
    }
}

/// セッションが動いているか(分からないものは入れない)
async fn alive(sessions: &BTreeMap<String, SessionRec>, unknown: &mut Vec<String>) -> BTreeMap<String, bool> {
    let mut running: BTreeMap<&str, Option<BTreeSet<String>>> = BTreeMap::new();
    let mut out = BTreeMap::new();
    for s in sessions.values() {
        if s.stopped {
            out.insert(s.id.clone(), false);
            continue;
        }
        // シェルのペインで人が立てたものは、エージェントが終わってもシェルが残るので、ラッパーで見る
        if let (true, Some(pid), Some(start)) = (s.pane, s.wrapper_pid, s.wrapper_start) {
            out.insert(s.id.clone(), !crate::process::proc_gone(pid, start));
            continue;
        }
        if !running.contains_key(s.pty_sock.as_str()) {
            let ask = garenne_pty::client::request(Path::new(&s.pty_sock), garenne_pty::proto::Op::List);
            let got = match tokio::time::timeout(Duration::from_secs(3), ask).await {
                Ok(Ok((res, _))) => Some(
                    res.sessions.unwrap_or_default().into_iter().filter(|s| s.exit.is_none()).map(|s| s.id).collect(),
                ),
                // 持ち手がもういないなら、そのセッションも終わっている
                Ok(Err(e)) if gone(&e) => Some(BTreeSet::new()),
                _ => {
                    unknown.push(format!("持ち手に聞けないので、そのセッションの残りものは見ていない: {}", s.pty_sock));
                    None
                }
            };
            running.insert(&s.pty_sock, got);
        }
        if let Some(Some(ids)) = running.get(s.pty_sock.as_str()) {
            out.insert(s.id.clone(), ids.contains(&s.pty));
        }
    }
    out
}

/// ソケットで、だれも待っていない
fn gone(e: &anyhow::Error) -> bool {
    use std::io::ErrorKind::{ConnectionRefused, NotFound};
    e.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.kind(), NotFound | ConnectionRefused))
}

/// リンクをたどった場所(無ければそのまま)。`/tmp` と `/private/tmp` のような違いで、別の場所と見なさないため
fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.into())
}

/// garenne の本体・持ち手・画面なら、つなぐソケットと、置き場(分かれば。持ち手には無い)
fn serving(p: &Seen) -> Option<(PathBuf, Option<PathBuf>)> {
    let sub = p.argv.get(1).map(String::as_str);
    match (name(&p.argv), sub) {
        ("garenne", Some("serve")) | ("Garenne", _) => Some((p.path("GARENNE_CORE_SOCK")?, p.path("GARENNE_DATA_DIR"))),
        ("garenne-pty", Some("serve")) | ("garenne", Some("pty-serve")) => Some((p.path("GARENNE_PTY_SOCK")?, None)),
        _ => None,
    }
}

/// ふつうに使うときの場所か(環境で変えていないとき)。試しの置き場から点検しても、人の本体を残りものと言わないため
fn usual(p: &Seen, sock: &Path) -> bool {
    let home = p.env("HOME").map(|h| h.join(".local/state/garenne"));
    home.is_some_and(|h| sock.starts_with(h)) || sock.starts_with("/run/user")
}

/// まとめて出すプロセスと、その場所・仕事
type Group<'a> = (Vec<&'a Seen>, BTreeSet<PathBuf>, Option<&'a TaskRec>);

fn left(
    all: &[Seen],
    data: &Path,
    ptys: &BTreeSet<PathBuf>,
    known: &Known,
    alive: &BTreeMap<String, bool>,
) -> Vec<Left> {
    let data = real(data);
    let mine: BTreeSet<PathBuf> = ptys.iter().chain([&crate::socket_path()]).map(|p| real(p)).collect();
    let me = std::process::id();
    // 仕事が分かれば仕事ごと、分からなければ場所ごとにまとめる(1つの仕事が、試しをいくつも残すことがある)
    let mut groups: BTreeMap<(LeftKind, String), Group> = BTreeMap::new();
    let mut add = |kind, key: String, p, place, task| {
        let g = groups.entry((kind, key)).or_insert_with(|| (Vec::new(), BTreeSet::new(), task));
        g.0.push(p);
        g.1.insert(place);
    };
    let text = |p: &Seen, name: &str| p.env(name)?.into_os_string().into_string().ok();
    for p in all.iter().filter(|p| p.pid != me) {
        if let Some((sock, place)) = serving(p) {
            if mine.contains(&real(&sock)) || place.is_some_and(|d| real(&d) == data) || usual(p, &sock) {
                continue;
            }
            let task = text(p, "GARENNE_TASK_ID").and_then(|t| known.tasks.get(&t));
            let kind = match task {
                Some(t) if t.closed => LeftKind::Finished,
                _ if !sock.exists() => LeftKind::Unreachable,
                _ => LeftKind::Elsewhere,
            };
            // 本体と持ち手は、たいてい同じフォルダにソケットを置く
            let dir = sock.parent().unwrap_or(&sock).to_path_buf();
            let key = task.map_or_else(|| dir.to_string_lossy().into_owned(), |t| t.id.clone());
            add(kind, key, p, dir, task);
            continue;
        }
        // `open` で立てたアプリ(人のブラウザなど)も環境を受け継ぐが、セッションのものではない
        if p.argv.first().is_some_and(|a| a.contains(".app/Contents/")) {
            continue;
        }
        let session = text(p, crate::SESSION_ENV).and_then(|s| known.sessions.get(&s));
        if let Some(s) = session.filter(|s| alive.get(&s.id) == Some(&false)) {
            let task = known.tasks.values().find(|t| t.sessions.contains(&s.id));
            add(LeftKind::Ended, s.id.clone(), p, PathBuf::from(&s.cwd), task);
        }
    }
    let mut out: Vec<Left> = groups
        .into_iter()
        .map(|((kind, _), (ps, places, task))| Left {
            kind,
            pids: ps.iter().map(|p| p.pid).collect(),
            programs: ps.iter().map(|p| program(&p.argv)).collect::<BTreeSet<_>>().into_iter().collect(),
            age_ms: ps.iter().map(|p| p.age_ms).max().unwrap_or(0),
            places: places.into_iter().collect(),
            task: task.map(|t| t.title.clone()),
        })
        .collect();
    out.sort_by_key(|l| (l.kind, std::cmp::Reverse(l.age_ms)));
    out
}

/// プログラムの名前(Nix で包んだものは `.garenne-wrapped`)
pub(crate) fn name(argv: &[String]) -> &str {
    let name = argv.first().and_then(|s| s.rsplit('/').next()).unwrap_or("");
    name.strip_prefix('.').and_then(|n| n.strip_suffix("-wrapped")).unwrap_or(name)
}

/// 出してよいプログラムの名前(引数は、秘密が入りうるので写さない。garenne だけは、続く語まで)
pub(crate) fn program(argv: &[String]) -> String {
    match (name(argv), argv.get(1)) {
        ("garenne", Some(_)) => crate::stats::kind(&format!("garenne {}", argv[1])),
        (n, _) => n.to_string(),
    }
}

/// 開いているタスクの枠
fn used(tasks: &BTreeMap<String, TaskRec>) -> BTreeSet<PathBuf> {
    tasks.values().filter(|t| !t.closed).map(|t| real(Path::new(&t.worktree))).collect()
}

fn slots(root: &Path, data: &Path, seen: &[Seen], known: &Known, alive: &BTreeMap<String, bool>, r: &mut Report) {
    if known.tasks_broken {
        r.unknown.push(
            "読めないタスクの記録があるので、使っていない枠は見ていない(使っている枠を、使っていないと言いかねない)"
                .into(),
        );
        return;
    }
    for t in known.tasks.values().filter(|t| !t.closed && !Path::new(&t.worktree).is_dir()) {
        r.unknown.push(format!("進めている仕事の枠が無い: {}({})", t.worktree, t.title));
    }
    let ours: BTreeSet<PathBuf> = known.tasks.values().map(|t| real(Path::new(&t.worktree))).collect();
    // 中で動いているもの:プロセスの作業フォルダと、終わったと言えないセッションのフォルダ
    let sessions =
        known.sessions.values().filter(|s| alive.get(&s.id) != Some(&false)).map(|s| real(Path::new(&s.cwd)));
    let inside: BTreeSet<PathBuf> = seen.iter().filter_map(|p| Some(real(p.cwd.as_ref()?))).chain(sessions).collect();
    let open = used(&known.tasks);
    let mut found = Vec::new();
    for dir in entries(&real(root), &mut r.unknown) {
        // 印のあるフォルダだけが、garenne の枠の置き場
        let Ok(top) = std::fs::read_to_string(dir.join(".garenne-repo")) else { continue };
        let repo = PathBuf::from(top.trim_end());
        let orphan = !repo.is_dir();
        for path in entries(&dir, &mut r.unknown) {
            let name = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("slot-"));
            if name.is_none_or(|n| n.parse::<u32>().is_err()) || open.contains(&path) {
                continue;
            }
            let blocked = if inside.iter().any(|d| d.starts_with(&path)) {
                Some("中で動いているものがある".into())
            } else if !ours.contains(&path) {
                Some("この置き場の記録に無い(ほかの置き場の仕事が使っているかもしれない)".into())
            } else if orphan {
                None
            } else {
                blocked(&path)
            };
            found.push(Slot { bytes: size(&path), repo: repo.clone(), blocked, orphan, path });
        }
    }
    // 見ているあいだに仕事が使い始めた枠を外す
    let mut now = Report::default();
    let open = used(&records(data, &mut now, false).tasks);
    found.retain(|s| !open.contains(&s.path));
    found.sort_by_key(|s| std::cmp::Reverse(s.bytes));
    r.slots = found;
}

/// 空いていると言い切れないわけ
fn blocked(slot: &Path) -> Option<String> {
    let git = |args: &[&str]| crate::worktree::git_within(slot, args, Some(Duration::from_secs(60)));
    // 枠そのものが worktree でないと、外側のリポジトリの様子を答えてしまう
    let top = git(&["rev-parse", "--show-toplevel"]);
    if top.is_ok_and(|t| real(Path::new(&t)) != real(slot)) {
        return Some("git の worktree でない".into());
    }
    match git(&["--no-optional-locks", "status", "--porcelain", "--untracked-files=all"]) {
        Ok(s) if !s.is_empty() => return Some(format!("commit していない変更が {} 件ある", s.lines().count())),
        Ok(_) => {}
        Err(e) => return Some(format!("git で様子を見られない({})", e.to_string().lines().next().unwrap_or(""))),
    }
    if !crate::worktree::in_progress(slot).is_empty() {
        return Some("rebase や merge の途中".into());
    }
    // 片付けた枠は、どのブランチにもいない。いるなら、仕事を立てている途中か、人が使っている
    if let Ok(b) = git(&["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        return Some(format!("ブランチ {b} にいる"));
    }
    // 枠を消すと、どこからもたどれなくなる commit
    match git(&["rev-list", "--count", "HEAD", "--not", "--branches", "--remotes", "--tags"]) {
        Ok(n) if n == "0" => None,
        Ok(n) => Some(format!("どのブランチにも無い commit が {n} 件ある")),
        Err(_) => Some("commit がどこかに残っているかを確かめられない".into()),
    }
}

/// フォルダが使っているディスクの大きさ(リンクはたどらない。読めないところは飛ばす)
fn size(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let mut seen = BTreeSet::new();
    let (mut sum, mut todo) = (0, vec![dir.to_path_buf()]);
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            // ハードリンクは1度だけ数える
            if m.is_dir() || m.nlink() < 2 || seen.insert((m.dev(), m.ino())) {
                sum += m.blocks() * 512;
            }
            if m.is_dir() {
                todo.push(e.path());
            }
        }
    }
    sum
}

fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GB", n as f64 / (1u64 << 30) as f64),
        n => format!("{} MB", n.div_ceil(1 << 20)),
    }
}

/// シェルに貼れる形にする
fn quoted(p: &Path) -> String {
    let s = p.to_string_lossy();
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b)) {
        return s.into_owned();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// 人が読む形で出す
pub fn print(r: &Report) {
    let line = |s: String| println!("{}", garenne_pty::visible_line(&s));
    line(format!("版: {}", r.version));
    line(format!("記録の壊れ: {} 件", r.broken.len()));
    for b in &r.broken {
        let at = b.line.map(|n| format!(" の {n} 行目")).unwrap_or_default();
        line(format!("  {}{at}: {}", b.file.display(), b.why));
    }
    let scope = |b: &Broken| b.file.file_name().is_some_and(|n| n == "scope.jsonl");
    if r.broken.iter().any(&scope) {
        line(
            "  scope.jsonl は、読めない行のあとに人が決め直していなければ、任せる範囲を慎重にしている。いまの表は `garenne scope` で見る"
                .into(),
        );
    }
    if r.broken.iter().any(|b| !b.whole && !scope(b)) {
        line(
            "  行の壊れは、その行だけが飛ばされる。「版が違う」「知らない形」は、新しい版の本体が書いた行のこともある"
                .into(),
        );
    }

    let swept = if r.swept > 0 {
        format!("(ほかに、本体がこの7日に {} 個止めた)", r.swept)
    } else {
        String::new()
    };
    line(format!("残ったプロセス: {} 組{swept}", r.left.len()));
    for l in &r.left {
        let what = match l.kind {
            LeftKind::Finished => "終わった仕事の試しが残したもの",
            LeftKind::Unreachable => "つなぐソケットがもう無いもの(誰も使えない)",
            LeftKind::Ended => "終わったセッションが残したもの",
            LeftKind::Elsewhere => "ほかの置き場のもの(試しの途中かもしれない)",
        };
        let task = l.task.as_ref().map(|t| format!(" 「{t}」")).unwrap_or_default();
        line(format!("  {what}:{task}"));
        let more = if l.places.len() > 1 { format!(" など {} か所", l.places.len()) } else { String::new() };
        line(format!("    場所: {}{more}", l.places.first().map(|p| p.display().to_string()).unwrap_or_default()));
        line(format!("    {} が {} 個。いちばん長いもので {}", l.programs.join("・"), l.pids.len(), length(l.age_ms)));
        let pids: Vec<_> = l.pids.iter().map(u32::to_string).collect();
        let when = if l.kind == LeftKind::Elsewhere {
            "使っていないと確かめてから止めるなら"
        } else {
            "止めるなら"
        };
        line(format!("    {when}: kill {}", pids.join(" ")));
    }

    let sum = r.slots.iter().map(|s| s.bytes).sum();
    line(format!("使っていない枠: {} 個(合わせて {})", r.slots.len(), bytes(sum)));
    for s in &r.slots {
        let state = match (&s.blocked, s.orphan) {
            (Some(why), _) => format!("使っているかもしれない:{why}"),
            (_, true) => format!("元のリポジトリが無い({})", s.repo.display()),
            _ => "空いている".into(),
        };
        line(format!("  {}: {}、{state}", s.path.display(), bytes(s.bytes)));
        match (&s.blocked, s.orphan) {
            (None, false) => {
                line(format!("    消すなら: git -C {} worktree remove {}", quoted(&s.repo), quoted(&s.path)))
            }
            _ => line("    中身を確かめてから決める".into()),
        }
    }
    if r.slots.iter().any(|s| s.blocked.is_none() && !s.orphan) {
        line("  空いた枠を残しておくと、次の仕事が依存とビルドの結果を使える。消すと、git が無視しているファイル(.env など)も消える".into());
    }

    let kept = r.setups.iter().filter(|u| u.kept.is_some()).count();
    let more = if kept > 0 { format!("(ほかに、残すと決めたものが {kept} 件)") } else { String::new() };
    line(format!("使っていないのに残っている設定: {} 件{more}", r.setups.len() - kept));
    for l in r.setups.iter().flat_map(crate::setup::lines) {
        line(format!("  {l}"));
    }

    let sum = r.trials.iter().map(|t| t.bytes).sum();
    line(format!("試しの置き場: {} 個(合わせて {})", r.trials.len(), bytes(sum)));
    if !r.trials.is_empty() {
        line("  一覧は `garenne trials`。止まっていて2日より古いものを消すなら: garenne trials sweep".into());
    }

    line(format!("クラウドに未依頼のまま残っているチケット: {} 件", r.cloud.len()));
    for t in &r.cloud {
        line(format!("  {}: 未依頼になって {}", t.ticket, length(t.age_ms)));
    }
    if !r.cloud.is_empty() {
        line("  出すなら `garenne ticket cloud <ID>`、手元に戻すなら `--back --why <わけ>` を付ける".into());
    }

    if !r.models.is_empty() {
        line(format!("最新でないモデルに固定してある設定: {} 件(このままでも動く)", r.models.len()));
        for m in &r.models {
            line(format!("  {m}"));
        }
    }
    if !r.unknown.is_empty() {
        line(format!("確かめられなかったこと: {} 件", r.unknown.len()));
        for u in &r.unknown {
            line(format!("  {u}"));
        }
    }
    line("何も直さず、消していない。片付けるものは、人が選ぶ".into());
}

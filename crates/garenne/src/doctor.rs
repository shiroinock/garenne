//! `garenne doctor`:記録の点検。記録の壊れ・残ったプロセス・使っていない枠を見つけて出す。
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
    /// 次の仕事に使い回せないわけ(使い回せるなら無し)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// 元のチェックアウトがもう無い
    pub orphan: bool,
}

#[derive(Serialize, Debug, Default)]
pub struct Report {
    pub broken: Vec<Broken>,
    pub left: Vec<Left>,
    pub slots: Vec<Slot>,
    /// 確かめられなかったこと
    pub unknown: Vec<String>,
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
    slots: usize,
    slot_bytes: u64,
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
const FILES: [(&str, Check); 9] = [
    ("sessions.jsonl", crate::session::check_line),
    ("questions.jsonl", crate::question::check_line),
    ("tickets.jsonl", crate::ticket::check_line),
    ("routines.jsonl", crate::routine::check_line),
    ("queue.jsonl", crate::queue::check_line),
    ("subagents.jsonl", crate::subagents::check_line),
    ("usage.jsonl", crate::usage::check_line),
    ("stats.jsonl", check_period),
    ("doctor.jsonl", check_line),
];

pub async fn run(data: &Path) -> Result<Report> {
    let at_ms = now_ms();
    let mut r = Report::default();
    let known = records(data, &mut r);
    let alive = alive(&known.sessions, &mut r.unknown).await;
    let pty = garenne_pty::socket_path();
    let ptys: BTreeSet<PathBuf> = known.sessions.values().map(|s| PathBuf::from(&s.pty_sock)).chain([pty]).collect();
    r.left = left(&crate::process::seen(), data, &ptys, &known, &alive);
    match crate::worktree::root() {
        Ok(root) => slots(&root, &known, &mut r),
        Err(e) => r.unknown.push(format!("枠の置き場が分からない: {e:#}")),
    }
    if data.is_dir() {
        let line = Line {
            v: LINE_VERSION,
            at_ms,
            ran_ms: now_ms().saturating_sub(at_ms),
            broken: r.broken.len(),
            left: r.left.len(),
            slots: r.slots.len(),
            slot_bytes: r.slots.iter().map(|s| s.bytes).sum(),
            unknown: r.unknown.len(),
        };
        let file = data.join("doctor.jsonl");
        // 点検の記録を書けなくても、見つけたものは出す
        if let Err(e) = read_repaired(&file).and_then(|_| append_json(&file, &line)) {
            r.unknown.push(format!("点検した記録を残せない: {e:#}"));
        }
    }
    Ok(r)
}

/// 記録から分かったこと
#[derive(Default)]
struct Known {
    sessions: BTreeMap<String, SessionRec>,
    tasks: BTreeMap<String, TaskRec>,
    /// タスクの記録に、読めないものがある(枠が使われていないと言い切れない)
    tasks_broken: bool,
}

/// ファイルを読む。無ければ None。書いている途中の行を、壊れと間違えないように、改行で終わっていなければ少し待って読み直す
fn read(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let mut last = 0;
    loop {
        match std::fs::read(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Ok(b) if last < 3 && b.last().is_some_and(|c| *c != b'\n') => {
                last += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            got => return got.map(Some),
        }
    }
}

/// 記録を読み、読めない行を `out` に足す。返すのは、完全な行だけの中身
fn file(path: &Path, check: Option<Check>, out: &mut Vec<Broken>) -> Option<Vec<u8>> {
    let mut buf = match read(path) {
        Ok(b) => b?,
        Err(e) => {
            out.push(Broken { file: path.into(), line: None, why: format!("読めない({e})"), whole: true });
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

fn records(data: &Path, r: &mut Report) -> Known {
    let mut known = Known::default();
    let whole = |path: &Path, e: anyhow::Error| Broken {
        file: path.into(),
        line: None,
        why: format!("ファイルごと使えない({e:#})"),
        whole: true,
    };
    for (name, check) in FILES {
        let path = data.join(name);
        let buf = file(&path, Some(check), &mut r.broken);
        if name == "sessions.jsonl" {
            known.sessions = crate::session::parse(&path, &buf.unwrap_or_default(), |_| {});
        }
    }
    for path in entries(&data.join("inbox"), &mut r.unknown) {
        if path.extension().is_some_and(|e| e == "jsonl")
            && let Some(buf) = file(&path, None, &mut r.broken)
            && let Err(e) = crate::store::check_inbox(&path, &buf)
        {
            r.broken.push(whole(&path, e));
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
    for name in blobs {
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

/// リンクをたどった場所(無ければそのまま)。`/tmp` と `/private/tmp` のような違いで、別の場所と見なさないため
fn real(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.into())
}

/// garenne の本体・持ち手・画面なら、つなぐソケットと、置き場を言うときの場所
fn serving(p: &Seen) -> Option<(PathBuf, PathBuf)> {
    let sub = p.argv.get(1).map(String::as_str);
    let core = |p: &Seen| {
        let sock = p.env("GARENNE_CORE_SOCK")?;
        let place = p.env("GARENNE_DATA_DIR").unwrap_or_else(|| sock.clone());
        Some((sock, place))
    };
    match (name(&p.argv), sub) {
        ("garenne", Some("serve")) | ("Garenne", _) => core(p),
        ("garenne-pty", Some("serve")) | ("garenne", Some("pty-serve")) => {
            let sock = p.env("GARENNE_PTY_SOCK")?;
            Some((sock.clone(), sock))
        }
        _ => None,
    }
}

/// ふつうに使うときの置き場(環境で変えていないとき)。試しの置き場から点検しても、人の本体を残りものと言わないため
fn usual(p: &Seen, place: &Path) -> bool {
    let Some(home) = p.env("HOME") else { return false };
    [".local/share/garenne", ".local/state/garenne"].iter().any(|d| place.starts_with(home.join(d)))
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
    let (data, ptys) = (real(data), ptys.iter().map(|p| real(p)).collect::<BTreeSet<_>>());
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
            let mine = real(&place) == data || ptys.contains(&real(&place));
            if mine || usual(p, &place) {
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
fn name(argv: &[String]) -> &str {
    let name = argv.first().and_then(|s| s.rsplit('/').next()).unwrap_or("");
    name.strip_prefix('.').and_then(|n| n.strip_suffix("-wrapped")).unwrap_or(name)
}

/// プログラムの種類(引数は写さない。秘密が入りうるので)
fn program(argv: &[String]) -> String {
    let words: Vec<&str> = [name(argv)].into_iter().chain(argv.iter().skip(1).map(String::as_str)).collect();
    crate::stats::kind(&words.join(" "))
}

fn slots(root: &Path, known: &Known, r: &mut Report) {
    if known.tasks_broken {
        r.unknown.push(
            "読めないタスクの記録があるので、使っていない枠は見ていない(使っている枠を、使っていないと言いかねない)"
                .into(),
        );
        return;
    }
    let used: BTreeSet<PathBuf> =
        known.tasks.values().filter(|t| !t.closed).map(|t| real(Path::new(&t.worktree))).collect();
    for t in known.tasks.values().filter(|t| !t.closed && !Path::new(&t.worktree).is_dir()) {
        r.unknown.push(format!("進めている仕事の枠が無い: {}({})", t.worktree, t.title));
    }
    for dir in entries(&real(root), &mut r.unknown) {
        // 印のあるフォルダだけが、garenne の枠の置き場
        let Ok(top) = std::fs::read_to_string(dir.join(".garenne-repo")) else { continue };
        let repo = PathBuf::from(top.trim_end());
        let orphan = !repo.is_dir();
        for path in entries(&dir, &mut r.unknown) {
            let name = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_prefix("slot-"));
            if name.is_none_or(|n| n.parse::<u32>().is_err()) || used.contains(&real(&path)) {
                continue;
            }
            let blocked = if orphan { None } else { blocked(&path) };
            r.slots.push(Slot { bytes: size(&path), repo: repo.clone(), blocked, orphan, path });
        }
    }
    r.slots.sort_by_key(|s| std::cmp::Reverse(s.bytes));
}

/// 次の仕事に使い回せないわけ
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
    (!crate::worktree::in_progress(slot).is_empty()).then(|| "rebase や merge の途中".into())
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
    line(format!("記録の壊れ: {} 件", r.broken.len()));
    for b in &r.broken {
        let at = b.line.map(|n| format!(" の {n} 行目")).unwrap_or_default();
        line(format!("  {}{at}: {}", b.file.display(), b.why));
    }
    if r.broken.iter().any(|b| !b.whole) {
        line(
            "  行の壊れは、その行だけが飛ばされる。「版が違う」「知らない形」は、新しい版の本体が書いた行のこともある"
                .into(),
        );
    }

    line(format!("残ったプロセス: {} 組", r.left.len()));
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
        line(format!("    止めるなら: kill {}", pids.join(" ")));
    }

    let sum = r.slots.iter().map(|s| s.bytes).sum();
    line(format!("使っていない枠: {} 個(合わせて {})", r.slots.len(), bytes(sum)));
    for s in &r.slots {
        let state = match (&s.blocked, s.orphan) {
            (_, true) => format!("元のリポジトリが無い({})", s.repo.display()),
            (Some(why), _) => format!("次の仕事に使い回せない:{why}"),
            _ => "次の仕事に使い回せる".into(),
        };
        line(format!("  {}: {}、{state}", s.path.display(), bytes(s.bytes)));
        match (&s.blocked, s.orphan) {
            (_, true) => line("    中身を確かめてから、フォルダを消す".into()),
            (Some(_), _) => line("    中身を確かめて、要るものを commit するか捨てる".into()),
            _ => line(format!("    消すなら: git -C {} worktree remove {}", quoted(&s.repo), quoted(&s.path))),
        }
    }
    if r.slots.iter().any(|s| s.blocked.is_none() && !s.orphan) {
        line("  空いた枠を残しておくと、次の仕事が依存とビルドの結果を使える。消すと、git が無視しているファイル(.env など)も消える".into());
    }

    if !r.unknown.is_empty() {
        line(format!("確かめられなかったこと: {} 件", r.unknown.len()));
        for u in &r.unknown {
            line(format!("  {u}"));
        }
    }
    line("何も直さず、消していない。片付けるものは、人が選ぶ".into());
}

//! garenne が立てる Claude Code の、一時フォルダの置き場。
//!
//! Claude Code は、メモ・画面の写し・背景の作業の出力などを `/tmp/claude-<uid>` に書き、だれも片付けないので膨らみ続ける。garenne が
//! 立てる分は、公式の環境変数 [`ENV`] で管理下([`root`])に移し、立てた Claude ごとに1つのフォルダにする(どの仕事のものか分かるように)。
//! 人が直接開いた Claude には付けない。続きを開いた会話は、フォルダがあればそれを使い、無ければ([`ENV`] を付ける前から続いている
//! 会話など)前からの場所のままにする(会話の中に、前の場所が書いてあるので)。立てた Claude が Bash から呼ぶ `claude -p` などは、
//! 同じ仕事のものなので、同じフォルダに入る。
//!
//! 片付けるのは本体([`tidy`])で、止まった Claude の分だけ。組み立てたもの(作り直せる)は早めに、そのほか(メモ・画面の写し・
//! 書きかけ)は、仕事が閉じてしばらく経ち、ほかに無い git の変更が無いと確かめたときだけ消す。確かめられないものは残す。

use crate::trial;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const ENV: &str = "CLAUDE_CODE_TMPDIR";
/// 段のエージェントなど、1回で終わるものが使うフォルダ
pub const ONCE: &str = "once";
/// macOS の Unix ソケットの場所の上限(終わりの NUL を除く)。Linux は 107 だが、同じにする
const SOCKET_MAX: usize = 103;
/// Claude Code が、この下に作るソケット(PID は7桁までみる)
const SOCKET: &str = "cc-socks/1234567.sock";

/// 置き場:`$XDG_STATE_HOME/garenne/claude-tmp`、無ければ `~/.local/state/garenne/claude-tmp`
fn root() -> Option<PathBuf> {
    Some(crate::state_home()?.join("garenne/claude-tmp"))
}

/// `name` のフォルダを作って、`env` に入れる。作れないか、ソケットの場所が長くなりすぎるなら、付けない(前からの場所を使う)
pub fn give(env: &mut BTreeMap<String, String>, name: &str) {
    match root().map(|r| make(&r, name)) {
        Some(Ok(dir)) => _ = env.insert(ENV.into(), dir),
        Some(Err(e)) => eprintln!("garenne: Claude の一時フォルダを移さない({name}): {e:#}"),
        None => {}
    }
}

fn make(root: &Path, name: &str) -> anyhow::Result<String> {
    let dir = root.join(name);
    let s = dir.to_str().ok_or_else(|| anyhow::anyhow!("場所が UTF-8 でない"))?;
    let long = s.len() + 1 + SOCKET.len();
    anyhow::ensure!(long <= SOCKET_MAX, "場所が長く、ソケットを作れない({long} バイト): {s}");
    garenne_pty::create_private_dir(root)?;
    garenne_pty::create_private_dir(&dir)?;
    anyhow::ensure!(dir.is_dir(), "フォルダでない: {s}");
    Ok(s.into())
}

/// 人がペインで開く Claude に渡すもの:garenne が立てた会話の続きなら、そのフォルダ。`id` は garenne の ID、`resume` は、続きを開く
/// 会話の ID(`garenne stop` を通さずに終えたものは、ID が新しくなるので、会話で引く)
pub fn of(id: &str, resume: Option<&str>) -> Option<PathBuf> {
    find(&root()?, id, resume)
}

fn find(root: &Path, id: &str, resume: Option<&str>) -> Option<PathBuf> {
    let mine = root.join(id);
    if mine.is_dir() {
        return Some(mine);
    }
    let talk = resume.filter(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))?;
    // `<フォルダ>/claude-<uid>/<プロジェクト>/<会話の ID>`
    let kids = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    // 片付けの途中のもの(`.` で始まる)は、渡さない
    let whole = |d: &PathBuf| d.file_name().and_then(|n| n.to_str()).is_some_and(|n| !n.starts_with('.'));
    kids(root).into_iter().filter(whole).find(|d| kids(d).iter().flat_map(|u| kids(u)).any(|p| p.join(talk).is_dir()))
}

/// garenne が付けたものか(garenne の中から立てるほかのものに、受け継がせないために見る。人が自分で付けたものは残す)
pub fn ours(value: &str) -> bool {
    Path::new(value).parent().is_some_and(|p| p.ends_with("garenne/claude-tmp"))
}

/// 止まってから、組み立てたものを残す長さ
const BUILT_MS: u64 = 6 * 3_600_000;
/// 止まってから、そのほかを残す長さ
const KEEP_MS: u64 = 14 * 86_400_000;
/// 組み立てたものを探す深さ(`claude-<uid>/s/<番号>/scratchpad/<写し>/<部品>/target` より深くまで)
const DEPTH: usize = 10;
/// git に聞いて待つ上限
const GIT: Duration = Duration::from_secs(20);
/// 残したものを、また確かめるまでの長さ
const AGAIN_MS: u64 = 86_400_000;
/// 消す前に、脇に置いたもの(動いていれば戻す)
const HELD: &str = ".held-";
/// 脇に置いたものの、元の場所を指すリンクの名前の終わり
const FROM: &str = ".from";
/// 消すと決めたもの
const GONE: &str = ".gone-";
/// git に聞くときに付けるもの:リポジトリの設定に書いてあるコマンドを動かさず、中のファイルも書き換えない
const SAFE: [&str; 5] = ["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"];

/// 片付けてよいかを決めるのに使う、garenne の記録
#[derive(Default)]
pub struct Known {
    /// もう動いていないと確かめたセッション(続きを開いて ID が変わったものも、みんな動いていないもの)
    pub ended: BTreeSet<String>,
    /// そのうち、入っていた仕事が全部閉じているもの(どの仕事にも入っていないものは含まない)
    pub done: BTreeSet<String>,
}

/// 片付けた記録の1行
#[derive(Serialize, Deserialize, Debug)]
struct Line {
    v: u32,
    at_ms: u64,
    path: PathBuf,
    /// 組み立てたものだけを消した(偽なら、フォルダごと)
    built_only: bool,
    bytes: u64,
    /// 前にも消した場所(また組み立てられていた。多ければ、消すのが早すぎる)
    #[serde(default)]
    back: bool,
    /// 消さずに残したわけ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kept: Option<String>,
}

/// 決まりのとおりに片付ける(人にもエージェントにも頼まない)
pub fn tidy(known: &Known) {
    if let Some(root) = root().filter(|r| r.is_dir())
        && let Err(e) = tidy_in(&root, known, crate::store::now_ms())
    {
        eprintln!("garenne: Claude の一時フォルダを片付けられない: {e:#}");
    }
}

fn tidy_in(root: &Path, known: &Known, now: u64) -> Result<()> {
    let names: Vec<PathBuf> = std::fs::read_dir(root)?.flatten().map(|e| e.path()).collect();
    let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    put_back(root)?;
    // 前に、消している途中で終わったもの
    for p in names.iter().filter(|p| name(p).starts_with(GONE)) {
        if alive(p, &Running::now()?) {
            continue;
        }
        if let Err(e) = trial::remove(p) {
            eprintln!("garenne: {e:#}");
        }
    }
    let log = root.join("cleaned.jsonl");
    let lines: Vec<Line> = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let note = |path: &Path, built_only: bool, bytes: u64, kept: Option<String>| {
        let back = kept.is_none() && lines.iter().any(|l| l.kept.is_none() && l.path == path);
        let line = Line { v: 1, at_ms: now, path: path.into(), built_only, bytes, back, kept };
        if let Err(e) = crate::store::append_json(&log, &line) {
            eprintln!("garenne: 片付けた記録を書けない: {e:#}");
        }
    };
    for dir in names.iter().filter(|p| known.ended.contains(&name(p))) {
        // 1つ片付けられなくても、残りは片付ける
        let mut all = Vec::new();
        built(dir, DEPTH, &mut all);
        for b in all {
            match drop_built(root, dir, &b, now) {
                Ok(0) => {}
                Ok(bytes) => note(&b, true, bytes, None),
                Err(e) => eprintln!("garenne: {} を片付けられない: {e:#}", b.display()),
            }
        }
        let just = |l: &&Line| l.kept.is_some() && l.path == *dir && l.at_ms > now.saturating_sub(AGAIN_MS);
        if !known.done.contains(&name(dir)) || lines.iter().any(|l| just(&l)) {
            continue;
        }
        match drop_all(root, dir, now) {
            Ok(None) => {}
            Ok(Some(bytes)) => note(dir, false, bytes, None),
            // 毎回確かめ直さないように、残したわけを書いておく
            Err(e) => note(dir, false, 0, Some(format!("{e:#}"))),
        }
    }
    Ok(())
}

/// 会話のフォルダ `dir` の中の、組み立てたもの `b` を、しばらく使っていなければ消し、減った量を返す(消さなければ 0)
fn drop_built(root: &Path, dir: &Path, b: &Path, now: u64) -> Result<u64> {
    let old = now.saturating_sub(BUILT_MS);
    if used_ms(dir, false).is_none_or(|at| at >= old) || !only_built(dir, b)? {
        return Ok(0);
    }
    let bytes = trial::bytes(b);
    Ok(if take(root, dir, b)? { bytes } else { 0 })
}

/// 会話のフォルダを、長く使っておらず、ほかに無い変更も無ければ、丸ごと消す。残すわけがあれば Err
fn drop_all(root: &Path, dir: &Path, now: u64) -> Result<Option<u64>> {
    let old = now.saturating_sub(KEEP_MS);
    // 中のファイルまで見るのは時間がかかるので、上のほうだけで分かるなら、それで済ませる
    if used_ms(dir, false).is_none_or(|at| at >= old) || used_ms(dir, true).is_none_or(|at| at >= old) {
        return Ok(None);
    }
    saved(dir)?;
    let bytes = trial::bytes(dir);
    // 確かめているあいだに、書き足したかもしれない
    if used_ms(dir, true).is_none_or(|at| at >= old) {
        return Ok(None);
    }
    Ok(take(root, dir, dir)?.then_some(bytes))
}

/// `p`(会話のフォルダ `dir` か、その中のもの)を消す。動いていれば、消さずに false を返す。
///
/// 先に脇へ置いて(続きを開いた Claude から見えなくして)から、もう一度確かめ、消すと決めたものだけを消す。確かめられないものと、
/// 戻せないものは、脇に残す
fn take(root: &Path, dir: &Path, p: &Path) -> Result<bool> {
    if alive(dir, &Running::now()?) {
        return Ok(false);
    }
    let mark = crate::session::random_base36(8)?;
    let (held, gone) = (root.join(format!("{HELD}{mark}")), root.join(format!("{GONE}{mark}")));
    // 確かめているあいだに本体が終わっても、次の回に戻せるように、元の場所を指すリンクを置いておく(ディスクが
    // 一杯でも作れるように、中身のあるファイルにしない)
    let from = root.join(format!("{HELD}{mark}{FROM}"));
    std::os::unix::fs::symlink(p, &from)?;
    std::fs::rename(p, &held)?;
    // 中を作業フォルダにしたものは、脇の名前で見える
    let used = Running::now().map(|now| alive(dir, &now) || alive(&held, &now));
    if matches!(used, Ok(false)) && !p.exists() {
        std::fs::rename(&held, &gone)?;
        let _ = std::fs::remove_file(&from);
        trial::remove(&gone)?;
        return Ok(true);
    }
    ensure!(!p.exists(), "片付けているあいだに作り直されたので、前のものを {} に残した", held.display());
    std::fs::rename(&held, p)?;
    let _ = std::fs::remove_file(&from);
    used.map(|_| false)
}

/// 脇に置いたまま本体が終わったものを、元の場所に戻す(元の場所がふさがっていれば、触らない)
fn put_back(root: &Path) -> Result<()> {
    for from in std::fs::read_dir(root)?.flatten().map(|e| e.path()) {
        let name = from.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let Some(held) = name.strip_suffix(FROM).filter(|n| n.starts_with(HELD)).map(|n| root.join(n)) else {
            continue;
        };
        let Ok(to) = std::fs::read_link(&from) else { continue };
        if held.exists() && (to.exists() || !to.starts_with(root) || std::fs::rename(&held, &to).is_err()) {
            eprintln!("garenne: 片付けの途中のものを戻せない: {}(元は {})", held.display(), to.display());
            continue;
        }
        std::fs::remove_file(&from)?;
    }
    Ok(())
}

/// garenne のセッション `id` のフォルダに入っている、会話の ID
pub fn talks(id: &str) -> BTreeSet<String> {
    let of = |dir: PathBuf| dirs(&dir).iter().flat_map(|u| dirs(u)).flat_map(|p| dirs(&p)).collect::<Vec<_>>();
    let all = self::of(id, None).map(of).unwrap_or_default();
    all.iter().filter_map(|p| Some(p.file_name()?.to_str()?.to_string())).collect()
}

/// 自分の、リンクでないフォルダなら、最後に使った時刻。`deep` でなければ、上の3段だけを見る(Claude Code が、立つときと終わるときに
/// 出し入れするソケットと、会話ごとのフォルダ)
fn used_ms(dir: &Path, deep: bool) -> Option<u64> {
    let m = std::fs::symlink_metadata(dir).ok()?;
    if !m.is_dir() || m.uid() != unsafe { libc::getuid() } {
        return None;
    }
    fn newest(p: &Path, depth: usize) -> i64 {
        let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
        let inner = (m.is_dir() && depth > 0).then(|| std::fs::read_dir(p).ok()).flatten();
        inner.into_iter().flatten().flatten().map(|e| newest(&e.path(), depth - 1)).fold(m.mtime(), i64::max)
    }
    u64::try_from(newest(dir, if deep { usize::MAX } else { 3 })).ok()?.checked_mul(1000)
}

/// いま動いているもの
struct Running {
    /// コマンドの行と、作業フォルダ
    text: String,
    /// 渡された一時フォルダ
    given: BTreeSet<PathBuf>,
}

impl Running {
    fn now() -> Result<Running> {
        let given = crate::process::seen().iter().filter_map(|p| p.env(ENV)).collect();
        Ok(Running { text: trial::commands()?, given })
    }
}

/// 渡されたもの(Claude と、その子)・中を指すもの・中で動いているものがあるか、ソケットを待っている Claude がいる
fn alive(dir: &Path, running: &Running) -> bool {
    let real = std::fs::canonicalize(dir).unwrap_or(dir.into());
    let named =
        [dir, &real].iter().any(|p| running.given.contains(*p) || running.text.contains(&format!("{}/", p.display())));
    let socks = std::fs::read_dir(dir.join("cc-socks")).into_iter().flatten().flatten();
    named || socks.map(|e| e.path()).any(|s| std::os::unix::net::UnixStream::connect(s).is_ok())
}

/// 作り直せるもの:cargo の組み立て(cargo が印のファイルを置く)と、元になるファイルの隣にある、swift・zig・npm のもの
fn rebuildable(p: &Path) -> bool {
    let beside = |f: &str| p.parent().is_some_and(|d| d.join(f).is_file());
    p.join("CACHEDIR.TAG").is_file()
        || match p.file_name().and_then(|n| n.to_str()) {
            Some(".build") => beside("Package.swift"),
            Some(".zig-cache") => beside("build.zig"),
            Some("node_modules") => beside("package.json"),
            _ => false,
        }
}

fn dirs(p: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(p).into_iter().flatten().flatten();
    all.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}

fn built(p: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for d in dirs(p) {
        match rebuildable(&d) {
            true => out.push(d),
            false if depth > 1 => built(&d, depth - 1, out),
            false => {}
        }
    }
}

/// 会話のフォルダ `dir` の中の `b` に、人やエージェントが置いたもの(git のリポジトリや作業場所、git で管理しているファイル)が無いか
fn only_built(dir: &Path, b: &Path) -> Result<bool> {
    fn has_git(p: &Path) -> Result<bool> {
        for e in std::fs::read_dir(p)? {
            let e = e?;
            let bare = || p.join("HEAD").is_file() && p.join("objects").is_dir();
            if e.file_name() == ".git" || (e.file_name() == "HEAD" && bare()) {
                return Ok(true);
            }
            if e.file_type()?.is_dir() && has_git(&e.path())? {
                return Ok(true);
            }
        }
        Ok(false)
    }
    // swift が取ってきた依存も git の形で入っているが、中を直したものと見分けにくいので、残すほうに倒す
    if has_git(b)? {
        return Ok(false);
    }
    let mut up = b.ancestors().skip(1).take_while(|a| a.starts_with(dir));
    let Some(repo) = up.find(|a| a.join(".git").exists()) else { return Ok(true) };
    let path = b.strip_prefix(repo)?.to_str().context("名前が UTF-8 でない")?;
    let mine = ask_git(repo, false, &["ls-files", "--", &format!(":(top,literal){path}")])?;
    Ok(mine.trim().is_empty())
}

/// `p` の中に、ほかに無い git の変更が無いことを確かめる。見分けられないものは、あるとみなす
fn saved(p: &Path) -> Result<()> {
    let git = p.join(".git");
    // 外のリポジトリの作業場所か、サブモジュール。中の変更は、外のリポジトリとつながっている
    ensure!(!git.is_file(), "git の作業場所がある: {}", p.display());
    if git.is_dir() {
        pushed(p, false)?;
    } else if p.join("HEAD").is_file() && p.join("objects").is_dir() {
        return pushed(p, true);
    }
    // 読めないフォルダの中は、分からない
    for e in std::fs::read_dir(p)? {
        let e = e?;
        if e.file_type()?.is_dir() && e.file_name() != ".git" {
            saved(&e.path())?;
        }
    }
    Ok(())
}

/// リポジトリ `p` に聞く。中が壊れていると、git は黙って上のフォルダのリポジトリを見に行くので、どれを見るかをいつも指す
fn ask_git(p: &Path, bare: bool, args: &[&str]) -> Result<String> {
    let at = if bare { p.to_path_buf() } else { p.join(".git") };
    let (at, top) = (at.to_str().context("場所が UTF-8 でない")?, p.to_str().context("場所が UTF-8 でない")?);
    let mut all = SAFE.to_vec();
    all.extend(["--git-dir", at]);
    if !bare {
        all.extend(["--work-tree", top]);
    }
    all.extend(args);
    crate::worktree::git_within(p, &all, Some(GIT))
}

/// リポジトリ `p` の変更が、全部コミットされ、外の置き場に送ってある
fn pushed(p: &Path, bare: bool) -> Result<()> {
    let ask = |args: &[&str]| ask_git(p, bare, args);
    let none = |args: &[&str], what: &str| -> Result<()> {
        ensure!(ask(args)?.trim().is_empty(), "{what}: {}", p.display());
        Ok(())
    };
    // 外に作業場所を足してあると、消したときに、そちらが使えなくなる
    let trees = ask(&["worktree", "list", "--porcelain"])?;
    let trees = trees.lines().filter(|l| l.starts_with("worktree ")).count();
    ensure!(trees <= 1, "ほかの作業場所がある: {}", p.display());
    // 中身を比べるときにコマンドを動かすもの(filter)と、作業フォルダが別の場所のものは、確かめない
    let set = ask(&["config", "--local", "--includes", "--name-only", "--list"])?;
    let odd = |k: &str| k.starts_with("filter.") || k == "core.worktree";
    ensure!(!set.lines().any(odd), "設定のせいで、変更を確かめられない: {}", p.display());
    // 作業フォルダを外したサブモジュールの、送っていないコミットが残っていることがある
    let modules = if bare { p.join("modules") } else { p.join(".git/modules") };
    ensure!(!modules.exists(), "サブモジュールがある: {}", p.display());
    if !bare {
        // 「変更を見ない」印の付いたファイルの変更は、status に出ない
        let quiet = |l: &str| l.starts_with(|c: char| c == 'S' || c.is_ascii_lowercase());
        ensure!(!ask(&["ls-files", "-v"])?.lines().any(quiet), "変更を見ない印がある: {}", p.display());
        none(&["status", "--porcelain", "--untracked-files=all"], "コミットしていない変更がある")?;
        none(&["stash", "list"], "stash がある")?;
    }
    none(&["log", "--all", "HEAD", "--not", "--remotes=origin", "-1", "--format=%H"], "送っていないコミットがある")?;
    let urls = ask(&["remote", "get-url", "--all", "origin"])?;
    // この Mac の中だけのものは、送ったことにならない(一緒に消えるかもしれない)
    let outside = |u: &str| u.starts_with("https://") || u.starts_with("ssh://") || u.starts_with("git@");
    if urls.trim().is_empty() || !urls.lines().all(outside) {
        bail!("送り先が、この Mac の外でない: {}", p.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn each_conversation_gets_its_own_private_folder() {
        let base = PathBuf::from("/tmp").join(format!("gct-{}", std::process::id()));
        let root = base.join("garenne/claude-tmp");
        std::fs::create_dir_all(base.join("garenne")).unwrap();
        let a = make(&root, "claude-abc123").unwrap();
        assert_eq!(a, make(&root, "claude-abc123").unwrap());
        assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        assert!(ours(&a) && !ours("/tmp") && !ours("/tmp/mine"));
        // 長すぎると、ソケットを作れずに落ちるので、付けない
        let far = base.join("x".repeat(60)).join("garenne/claude-tmp");
        assert!(make(&far, "claude-abc123").is_err() && !far.exists());
        // 同じ名前のファイルがあれば、付けない
        std::fs::write(root.join(ONCE), "").unwrap();
        assert!(make(&root, ONCE).is_err());
        // 続きを開いた会話は、garenne の ID が新しくなっていても、会話で引く
        std::fs::create_dir_all(Path::new(&a).join("claude-501/-w/31211364-3c64")).unwrap();
        let at = |id: &str, r: Option<&str>| find(&root, id, r).map(|p| p.to_str().unwrap().to_string());
        assert_eq!(at("claude-abc123", None), Some(a.clone()));
        assert_eq!(at("claude-new000", Some("31211364-3c64")), Some(a));
        assert_eq!((at("claude-new000", Some("other")), at("claude-new000", Some("../.."))), (None, None));
        assert_eq!(at("claude-new000", None), None);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 立てた Claude のフォルダ `name` を、`hours` 時間前に使い終えた形で作る
    fn used(root: &Path, name: &str) -> PathBuf {
        let d = root.join(name);
        let pad = d.join("claude-501/s/1/scratchpad");
        for (dir, tag) in [("wt/target", "CACHEDIR.TAG"), ("web/node_modules", "x"), ("notes/node_modules", "x")] {
            std::fs::create_dir_all(pad.join(dir)).unwrap();
            std::fs::write(pad.join(dir).join(tag), "x").unwrap();
        }
        std::fs::write(pad.join("web/package.json"), "{}").unwrap();
        std::fs::write(pad.join("memo.md"), "x").unwrap();
        d
    }

    /// 下の試験が、動いている Claude の代わりに立てる
    #[test]
    #[ignore]
    fn waits_for_the_parent() {
        let _ = std::io::stdin().read_line(&mut String::new());
    }

    /// 終わった会話の、閉じた仕事のものだけを、段を追って消す
    #[test]
    fn only_finished_work_is_cleaned() {
        let root = PathBuf::from("/tmp").join(format!("gcc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let names = ["run", "open", "done", "live", "given", "tree", "local", "other"];
        let all: BTreeMap<&str, PathBuf> = names.iter().map(|n| (*n, used(&root, n))).collect();
        let pad = |n: &str| all[n].join("claude-501/s/1/scratchpad");
        std::fs::create_dir_all(all["live"].join("cc-socks")).unwrap();
        let _sock = std::os::unix::net::UnixListener::bind(all["live"].join("cc-socks/1.sock")).unwrap();
        // ソケットが無くても、渡されたものが動いていれば残す
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "claude_tmp::tests::waits_for_the_parent", "--ignored"])
            .env(ENV, &all["given"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        std::fs::write(pad("tree").join("wt/.git"), "gitdir: /r/.git/worktrees/wt\n").unwrap();
        let git = |args: &[&str]| crate::worktree::git(&pad("local").join("wt"), args).unwrap();
        git(&["init", "-q"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "x"]);

        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let known = Known {
            ended: set(&["open", "done", "live", "given", "tree", "local"]),
            done: set(&["done", "live", "given", "tree", "local"]),
        };
        let now = crate::store::now_ms();
        let built = |n: &str| pad(n).join("wt/target").exists() || pad(n).join("web/node_modules").exists();
        let left = |f: &dyn Fn(&str) -> bool| names.into_iter().filter(|n| f(n)).collect::<Vec<_>>();
        // 止まってすぐは、何も消さない
        tidy_in(&root, &known, now).unwrap();
        assert_eq!(left(&built), names);
        // 6時間で、止まったものの組み立てたものだけ。作り直せると言い切れないものは残す
        tidy_in(&root, &known, now + BUILT_MS + 5000).unwrap();
        // git に聞けないところ(指す先の無い作業場所)のものも残す
        assert_eq!(left(&built), ["run", "live", "given", "tree", "other"]);
        assert!(names.iter().all(|n| pad(n).join("memo.md").exists() && pad(n).join("notes/node_modules").exists()));
        // あとから書き足したメモがあれば、まだ使っているとみなす
        let memo = std::fs::File::options().write(true).open(pad("done").join("memo.md")).unwrap();
        let at = |ms: u64| std::time::UNIX_EPOCH + Duration::from_millis(ms);
        memo.set_modified(at(now + KEEP_MS)).unwrap();
        tidy_in(&root, &known, now + KEEP_MS + 60_000).unwrap();
        assert!(all["done"].exists());
        memo.set_modified(at(now)).unwrap();
        // 14日で、閉じた仕事の、ほかに無い変更の無いものを丸ごと
        tidy_in(&root, &known, now + KEEP_MS + 60_000).unwrap();
        assert_eq!(left(&|n| all[n].exists()), ["run", "open", "live", "given", "tree", "local", "other"]);
        let log = std::fs::read_to_string(root.join("cleaned.jsonl")).unwrap();
        let count = |w: &str| log.matches(w).count();
        assert_eq!((count("\"built_only\":true"), count("\"kept\":")), (7, 2), "{log}");
        assert_eq!(log.lines().count(), 10, "{log}");
        // 残したものは、1日のあいだ確かめ直さない
        tidy_in(&root, &known, now + KEEP_MS + 120_000).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("cleaned.jsonl")).unwrap(), log);
        assert!(
            !std::fs::read_dir(&root).unwrap().flatten().any(|e| e.file_name().to_str().unwrap().starts_with(GONE))
        );
        drop(child.stdin.take());
        child.wait().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 外に送ってあるものだけを、保存済みとみなす
    #[test]
    fn a_repository_counts_as_saved_only_when_everything_is_outside() {
        let d = PathBuf::from("/tmp").join(format!("gcs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let r = d.join("a/b/repo");
        std::fs::create_dir_all(&r).unwrap();
        assert!(saved(&d).is_ok());
        let git = |args: &[&str]| crate::worktree::git(&r, args).unwrap();
        let commit = || {
            git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "x"])
        };
        git(&["init", "-q"]);
        commit();
        assert!(saved(&d).is_err(), "送り先が無い");
        git(&["remote", "add", "origin", "https://example.com/r.git"]);
        assert!(saved(&d).is_err(), "送っていない");
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert!(saved(&d).is_ok());
        std::fs::write(r.join("new"), "x").unwrap();
        assert!(saved(&d).is_err(), "足しただけのファイル");
        std::fs::remove_file(r.join("new")).unwrap();
        git(&["tag", "t"]);
        assert!(saved(&d).is_ok());
        commit();
        assert!(saved(&d).is_err(), "あとのコミット");
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        // origin でない送り先は、数えない
        commit();
        git(&["update-ref", "refs/remotes/here/main", "HEAD"]);
        assert!(saved(&d).is_err(), "origin に無い");
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert!(saved(&d).is_ok());
        git(&["config", "filter.x.clean", "touch /tmp/never"]);
        assert!(saved(&d).is_err(), "コマンドを動かす設定");
        git(&["config", "--unset", "filter.x.clean"]);
        let out = PathBuf::from("/tmp").join(format!("gcw-{}", std::process::id()));
        git(&["worktree", "add", "-q", "--detach", out.to_str().unwrap()]);
        assert!(saved(&d).is_err(), "外に作業場所がある");
        git(&["worktree", "remove", "--force", out.to_str().unwrap()]);
        assert!(saved(&d).is_ok());
        git(&["remote", "set-url", "origin", "/tmp/r.git"]);
        assert!(saved(&d).is_err(), "この Mac の中だけ");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 組み立てたものの形をしていても、人やエージェントが置いたものが入っていれば、消さない
    #[test]
    fn built_folders_with_work_inside_are_kept() {
        let d = PathBuf::from("/tmp").join(format!("gcb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let r = d.join("repo");
        let put = |p: &str| {
            std::fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
            std::fs::write(r.join(p), "x").unwrap();
        };
        ["target/CACHEDIR.TAG", "target/debug/a", ".build/tool.ts"].iter().for_each(|p| put(p));
        // Package.swift が隣に無い .build は、組み立てたものと言い切れない
        let mut all = Vec::new();
        built(&d, DEPTH, &mut all);
        assert_eq!(all, [r.join("target")]);
        let ok = || only_built(&d, &r.join("target")).unwrap();
        assert!(ok());
        crate::worktree::git(&r, &["init", "-q"]).unwrap();
        assert!(ok());
        crate::worktree::git(&r, &["add", "-f", "target/debug/a"]).unwrap();
        assert!(!ok(), "git で管理している");
        crate::worktree::git(&r, &["rm", "-q", "--cached", "target/debug/a"]).unwrap();
        assert!(ok());
        put("target/wt/deep/.git");
        assert!(!ok(), "中に作業場所がある");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 起きうる組み合わせの全部で、消したものが、決めた範囲とちょうど同じになる(下の決まりは、本文と別に書いてある)
    #[test]
    fn every_combination_removes_exactly_what_the_rules_allow() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Work {
            Notes,
            Sent,
            Changed,
            Unsent,
            Tree,
            InBuilt,
            Hidden,
            Module,
        }
        use Work::*;
        let base = PathBuf::from("/tmp").join(format!("gcm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let kinds = [Notes, Sent, Changed, Unsent, Tree, InBuilt, Hidden, Module];
        for w in kinds {
            let r = base.join(format!("{w:?}"));
            std::fs::create_dir_all(r.join("target/debug")).unwrap();
            std::fs::write(r.join("target/CACHEDIR.TAG"), "x").unwrap();
            if w == Notes {
                continue;
            }
            std::fs::write(r.join(".gitignore"), "target\n").unwrap();
            let git = |args: &[&str]| crate::worktree::git(&r, args).unwrap();
            git(&["init", "-q"]);
            git(&["add", "."]);
            git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "x"]);
            git(&["remote", "add", "origin", "https://example.com/r.git"]);
            if w != Unsent {
                git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
            }
            match w {
                Changed => std::fs::write(r.join("new"), "x").unwrap(),
                Tree => _ = git(&["worktree", "add", "-q", "--detach", base.join("out").to_str().unwrap()]),
                Hidden => {
                    git(&["update-index", "--assume-unchanged", ".gitignore"]);
                    std::fs::write(r.join(".gitignore"), "target\nmine\n").unwrap();
                }
                Module => std::fs::create_dir_all(r.join(".git/modules/sub")).unwrap(),
                InBuilt => std::fs::create_dir_all(r.join("target/debug/wt/.git")).unwrap(),
                _ => {}
            }
        }
        for hours in [1, 7, 15 * 24] {
            let root = base.join(format!("r{hours}"));
            std::fs::create_dir(&root).unwrap();
            let (mut known, mut all, mut socks) = (Known::default(), Vec::new(), Vec::new());
            for (bits, w) in (0..8).flat_map(|b| kinds.map(|w| (b, w))) {
                let (ended, done, live) = (bits & 1 > 0, bits & 2 > 0, bits & 4 > 0);
                let name = format!("c{}", all.len());
                let dir = root.join(&name);
                std::fs::create_dir_all(dir.join("claude-501/s/1/scratchpad")).unwrap();
                std::fs::create_dir(dir.join("cc-socks")).unwrap();
                let at = dir.join("claude-501/s/1/scratchpad/repo");
                let from = base.join(format!("{w:?}"));
                assert!(std::process::Command::new("cp").arg("-R").args([&from, &at]).status().unwrap().success());
                if live {
                    socks.push(std::os::unix::net::UnixListener::bind(dir.join("cc-socks/1.sock")).unwrap());
                }
                if ended {
                    known.ended.insert(name.clone());
                }
                if done {
                    known.done.insert(name);
                }
                all.push((ended, done, live, w, dir, at));
            }
            tidy_in(&root, &known, crate::store::now_ms() + hours * 3_600_000).unwrap();
            for (ended, done, live, w, dir, at) in &all {
                let idle = *ended && !live;
                let whole = idle && *done && hours >= 14 * 24 && matches!(w, Notes | Sent);
                let built = whole || idle && hours >= 6 && *w != InBuilt;
                let got = (!dir.exists(), !at.join("target").exists());
                assert_eq!(
                    got,
                    (whole, built),
                    "{hours} 時間・終わった {ended}・閉じた {done}・動いている {live}・{w:?}"
                );
                assert!(whole || at.exists());
            }
            // 途中のものを残さない
            let odd = |n: &str| n.starts_with(HELD) || n.starts_with(GONE);
            assert!(!std::fs::read_dir(&root).unwrap().flatten().any(|e| odd(e.file_name().to_str().unwrap())));
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 脇に置いたあとで動いていると分かれば戻し、消せないものが残っていても、ほかは片付ける
    #[test]
    fn what_is_in_use_is_put_back_and_one_failure_does_not_stop_the_rest() {
        let root = PathBuf::from("/tmp").join(format!("gch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let d = used(&root, "a");
        // 確かめる前に中へ入ったもの
        let mut c = std::process::Command::new("sleep").arg("60").current_dir(&d).spawn().unwrap();
        assert!(!take(&root, &d, &d).unwrap() && d.join("claude-501/s/1/scratchpad/memo.md").exists());
        c.kill().unwrap();
        c.wait().unwrap();
        // 脇に残したものは、次の回にも消さない。元の場所が分かれば、戻す
        std::fs::create_dir(root.join(format!("{HELD}x"))).unwrap();
        std::fs::create_dir_all(root.join(format!("{HELD}y/claude-501/-w/31211364-3c64"))).unwrap();
        std::os::unix::fs::symlink(root.join("b"), root.join(format!("{HELD}y{FROM}"))).unwrap();
        // 途中のものは、続きの会話に渡さない
        assert_eq!(find(&root, "new", Some("31211364-3c64")), None);
        // 消せない、前の残り(ファイルなので、フォルダとして消せない)
        std::fs::write(root.join(format!("{GONE}x")), "").unwrap();
        let known = Known { ended: ["a".to_string()].into(), done: ["a".to_string()].into() };
        tidy_in(&root, &known, crate::store::now_ms() + KEEP_MS + 60_000).unwrap();
        assert!(!d.exists() && root.join(format!("{HELD}x")).exists());
        assert!(root.join("b/claude-501").exists() && !root.join(format!("{HELD}y{FROM}")).exists());
        assert_eq!(find(&root, "new", Some("31211364-3c64")), Some(root.join("b")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}

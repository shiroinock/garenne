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
use anyhow::{Result, bail, ensure};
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
    kids(root).into_iter().find(|d| kids(d).iter().flat_map(|u| kids(u)).any(|p| p.join(talk).is_dir()))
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

/// 片付けてよいかを決めるのに使う、garenne の記録
#[derive(Default)]
pub struct Known {
    /// もう動いていないと確かめたセッション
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
    let old: Vec<(PathBuf, u64)> = std::fs::read_dir(root)?
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| known.ended.contains(n)))
        .filter_map(|e| Some((e.path(), used_ms(&e.path())?)))
        .filter(|(_, at)| *at < now.saturating_sub(BUILT_MS))
        .collect();
    if old.is_empty() {
        return Ok(());
    }
    let running = Running::now()?;
    let log = root.join("cleaned.jsonl");
    let before: BTreeSet<PathBuf> = std::fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Line>(l).ok())
        .map(|l| l.path)
        .collect();
    let note = |path: &Path, built_only: bool, bytes: u64| {
        let back = before.contains(path);
        let line = Line { v: 1, at_ms: now, path: path.into(), built_only, bytes, back };
        if let Err(e) = crate::store::append_json(&log, &line) {
            eprintln!("garenne: 片付けた記録を書けない: {e:#}");
        }
    };
    for (dir, at) in old.iter().filter(|(d, _)| !alive(d, &running)) {
        let mut all = Vec::new();
        built(dir, DEPTH, &mut all);
        for b in all {
            let bytes = trial::bytes(&b);
            // 1つ消せなくても、残りは片付ける
            match trial::remove(&b) {
                Ok(()) => note(&b, true, bytes),
                Err(e) => eprintln!("garenne: {e:#}"),
            }
        }
        let done = dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| known.done.contains(n));
        if !done || *at >= now.saturating_sub(KEEP_MS) {
            continue;
        }
        // 残すわけは、毎回同じものになるので、記録には出さない
        if saved(dir).is_err() {
            continue;
        }
        // 確かめているあいだに、続きを開いたかもしれない
        if used_ms(dir) != Some(*at) || alive(dir, &Running::now()?) {
            continue;
        }
        let bytes = trial::bytes(dir);
        match trial::remove(dir) {
            Ok(()) => note(dir, false, bytes),
            Err(e) => eprintln!("garenne: {e:#}"),
        }
    }
    Ok(())
}

/// 自分の、リンクでないフォルダなら、最後に使った時刻。Claude Code は、立つときと終わるときにソケットを出し入れし、会話ごとの
/// フォルダを足すので、その時刻で見る
fn used_ms(dir: &Path) -> Option<u64> {
    let m = std::fs::symlink_metadata(dir).ok()?;
    if !m.is_dir() || m.uid() != unsafe { libc::getuid() } {
        return None;
    }
    let kids = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let mut all = vec![dir.to_path_buf()];
    for _ in 0..3 {
        let next: Vec<_> = all.iter().flat_map(|p| kids(p)).filter(|p| !all.contains(p)).collect();
        all.extend(next);
    }
    let at = |p: &PathBuf| std::fs::symlink_metadata(p).ok().map(|m| m.mtime());
    u64::try_from(all.iter().filter_map(at).max()?).ok()?.checked_mul(1000)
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

/// 作り直せるもの:cargo と swift の組み立て([`trial::is_built`])・zig の控え・`package.json` の隣の `node_modules`
fn rebuildable(p: &Path) -> bool {
    let beside = |f: &str| p.parent().is_some_and(|d| d.join(f).is_file());
    trial::is_built(p)
        || match p.file_name().and_then(|n| n.to_str()) {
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

/// リポジトリ `p` の変更が、全部コミットされ、外の置き場に送ってある
fn pushed(p: &Path, bare: bool) -> Result<()> {
    // リポジトリの設定に書いてあるコマンドを動かさない
    let ask = |args: &[&str]| {
        let safe = ["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"];
        crate::worktree::git_within(p, &[&safe, args].concat(), Some(GIT))
    };
    let none = |args: &[&str], what: &str| -> Result<()> {
        ensure!(ask(args)?.trim().is_empty(), "{what}: {}", p.display());
        Ok(())
    };
    if !bare {
        none(&["status", "--porcelain", "--untracked-files=all"], "コミットしていない変更がある")?;
        none(&["stash", "list"], "stash がある")?;
    }
    none(&["log", "--all", "HEAD", "--not", "--remotes", "-1", "--format=%H"], "送っていないコミットがある")?;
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
        assert_eq!(left(&built), ["run", "live", "given", "other"]);
        assert!(names.iter().all(|n| pad(n).join("memo.md").exists() && pad(n).join("notes/node_modules").exists()));
        // 14日で、閉じた仕事の、ほかに無い変更の無いものを丸ごと
        tidy_in(&root, &known, now + KEEP_MS + 60_000).unwrap();
        assert_eq!(left(&|n| all[n].exists()), ["run", "open", "live", "given", "tree", "local", "other"]);
        let log = std::fs::read_to_string(root.join("cleaned.jsonl")).unwrap();
        assert_eq!((log.lines().count(), log.matches("\"built_only\":false").count()), (9, 1), "{log}");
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
        git(&["remote", "set-url", "origin", "/tmp/r.git"]);
        assert!(saved(&d).is_err(), "この Mac の中だけ");
        std::fs::remove_dir_all(&d).unwrap();
    }
}

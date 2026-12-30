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

use crate::discard;
use crate::trial;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub const ENV: &str = "CLAUDE_CODE_TMPDIR";
/// 段のエージェントなど、1回で終わるものが使うフォルダ
pub const ONCE: &str = "once";
/// macOS の Unix ソケットの場所の上限(終わりの NUL を除く)。Linux は 107 だが、同じにする
const SOCKET_MAX: usize = 103;
/// Claude Code が、この下に作るソケット(PID は7桁までみる)
const SOCKET: &str = "cc-socks/1234567.sock";

/// 置き場:`$XDG_STATE_HOME/garenne/claude-tmp`、無ければ `~/.local/state/garenne/claude-tmp`
pub(crate) fn root() -> Option<PathBuf> {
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

/// 止まってから、そのほかを残す長さ
const KEEP_MS: u64 = 14 * 86_400_000;
/// 組み立てたものを探す深さ(`claude-<uid>/s/<番号>/scratchpad/<写し>/<部品>/target` より深くまで)
const DEPTH: usize = 10;
/// 残したものを、また確かめるまでの長さ
const AGAIN_MS: u64 = 86_400_000;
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
pub fn tidy(known: &Known, keep: crate::disk::Keep) {
    if let Some(root) = root().filter(|r| r.is_dir())
        && let Err(e) = tidy_in(&root, known, crate::store::now_ms(), keep.built.as_millis() as u64)
    {
        eprintln!("garenne: Claude の一時フォルダを片付けられない: {e:#}");
    }
}

fn tidy_in(root: &Path, known: &Known, now: u64, built_ms: u64) -> Result<()> {
    let names: Vec<PathBuf> = std::fs::read_dir(root)?.flatten().map(|e| e.path()).collect();
    let name = |p: &Path| p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
    discard::resume(root, |p| Ok(alive(p, &Running::now()?)))?;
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
        // 消すたびに上のフォルダの時刻が進むので、新しさを見るのは、消し始める前の1回だけにする
        let mut all = Vec::new();
        if used_ms(dir, false).is_some_and(|at| at < now.saturating_sub(built_ms)) {
            built(dir, DEPTH, &mut all);
        }
        for b in all {
            match drop_built(root, dir, &b) {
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

/// 会話のフォルダ `dir` の中の、組み立てたもの `b` を、使っていなければ消し、減った量を返す(消さなければ 0)
fn drop_built(root: &Path, dir: &Path, b: &Path) -> Result<u64> {
    let bytes = trial::bytes(b);
    let busy = |at: &Path| Running::now().map(|now| alive(dir, &now) || alive(at, &now));
    Ok(if discard::built(root, dir, b, busy)? { bytes } else { 0 })
}

/// 会話のフォルダを、長く使っておらず、ほかに無い変更も無ければ、丸ごと消す。残すわけがあれば Err
fn drop_all(root: &Path, dir: &Path, now: u64) -> Result<Option<u64>> {
    let fresh = |at: &Path, deep| used_ms(at, deep).is_none_or(|at| at >= now.saturating_sub(KEEP_MS));
    // 中のファイルまで見るのは時間がかかるので、上のほうだけで分かるなら、それで済ませる
    if fresh(dir, false) || fresh(dir, true) {
        return Ok(None);
    }
    let bytes = trial::bytes(dir);
    // 中を作業フォルダにしたものは、脇に置いたあとの名前で見える。確かめているあいだに書き足したものも見る
    let busy = |at: &Path| Running::now().map(|now| alive(dir, &now) || alive(at, &now) || fresh(at, true));
    Ok(discard::work(root, dir, busy)?.then_some(bytes))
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

fn dirs(p: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(p).into_iter().flatten().flatten();
    all.filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}

fn built(p: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for d in dirs(p) {
        match discard::rebuildable(&d) {
            true => out.push(d),
            false if depth > 1 => built(&d, depth - 1, out),
            false => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ふだんの、組み立てたものを残す長さ
    const BUILT_MS: u64 = 6 * 3_600_000;
    use crate::discard::{FROM, GONE, HELD};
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
        // 浅いところのもの(消すと、上のほうのフォルダの時刻が進む)
        std::fs::create_dir_all(d.join("target")).unwrap();
        std::fs::write(d.join("target/CACHEDIR.TAG"), "x").unwrap();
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
        let built = |n: &str| {
            pad(n).join("wt/target").exists()
                || pad(n).join("web/node_modules").exists()
                || all[n].join("target").exists()
        };
        let left = |f: &dyn Fn(&str) -> bool| names.into_iter().filter(|n| f(n)).collect::<Vec<_>>();
        // 止まってすぐは、何も消さない
        tidy_in(&root, &known, now, BUILT_MS).unwrap();
        assert_eq!(left(&built), names);
        // 6時間で、止まったものの組み立てたものだけ。作り直せると言い切れないものは残す
        tidy_in(&root, &known, now + BUILT_MS + 60_000, BUILT_MS).unwrap();
        // git に聞けないところ(指す先の無い作業場所)のものも残す
        assert_eq!(left(&built), ["run", "live", "given", "tree", "other"]);
        assert!(names.iter().all(|n| pad(n).join("memo.md").exists() && pad(n).join("notes/node_modules").exists()));
        // あとから書き足したメモがあれば、まだ使っているとみなす
        let memo = std::fs::File::options().write(true).open(pad("done").join("memo.md")).unwrap();
        let at = |ms: u64| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms);
        memo.set_modified(at(now + KEEP_MS)).unwrap();
        tidy_in(&root, &known, now + KEEP_MS + 60_000, BUILT_MS).unwrap();
        assert!(all["done"].exists());
        memo.set_modified(at(now)).unwrap();
        // 14日で、閉じた仕事の、ほかに無い変更の無いものを丸ごと
        tidy_in(&root, &known, now + KEEP_MS + 60_000, BUILT_MS).unwrap();
        assert_eq!(left(&|n| all[n].exists()), ["run", "open", "live", "given", "tree", "local", "other"]);
        let log = std::fs::read_to_string(root.join("cleaned.jsonl")).unwrap();
        let count = |w: &str| log.matches(w).count();
        assert_eq!((count("\"built_only\":true"), count("\"kept\":")), (11, 2), "{log}");
        assert_eq!(log.lines().count(), 14, "{log}");
        // 残したものは、1日のあいだ確かめ直さない
        tidy_in(&root, &known, now + KEEP_MS + 120_000, BUILT_MS).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("cleaned.jsonl")).unwrap(), log);
        assert!(
            !std::fs::read_dir(&root).unwrap().flatten().any(|e| e.file_name().to_str().unwrap().starts_with(GONE))
        );
        drop(child.stdin.take());
        child.wait().unwrap();
        std::fs::remove_dir_all(&root).unwrap();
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
            tidy_in(&root, &known, crate::store::now_ms() + hours * 3_600_000, BUILT_MS).unwrap();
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
        let busy = |at: &Path| Running::now().map(|now| alive(&d, &now) || alive(at, &now));
        assert!(!discard::work(&root, &d, busy).unwrap() && d.join("claude-501/s/1/scratchpad/memo.md").exists());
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
        std::os::unix::fs::symlink(root.join("c"), root.join(format!("{GONE}x{FROM}"))).unwrap();
        let known = Known { ended: ["a".to_string()].into(), done: ["a".to_string()].into() };
        tidy_in(&root, &known, crate::store::now_ms() + KEEP_MS + 60_000, BUILT_MS).unwrap();
        assert!(!d.exists() && root.join(format!("{HELD}x")).exists());
        assert!(root.join("b/claude-501").exists() && !root.join(format!("{HELD}y{FROM}")).exists());
        assert_eq!(find(&root, "new", Some("31211364-3c64")), Some(root.join("b")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}

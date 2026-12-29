//! 試しの置き場(`scripts/verify.sh new` が作る `/tmp/gv.??????`)の片付け。
//!
//! 置き場は、記録や画面の写しを見返せるように、止めても残す。組み立てたもの(cargo の target など)は大きいので、止めたとき・
//! 段が終わったとき・古くなったときに消す。印([`MADE`])が置き場の中にあるものだけを扱い、動いているものと、git の作業場所には
//! 触らない。消した量は `<データの置き場>/trials.jsonl` に残す。

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// 置き場の頭。長さに上限のあるソケットを中に置くので、短い場所にしてある
const ROOT: &str = "/tmp";
const PREFIX: &str = "gv.";
/// 置き場の印のファイル。1行目は [`MAGIC`]、2行目は作ったチェックアウト、3行目は作った段の印(段の外なら空)。試しが作る
/// ファイルと取り違えると、消してはいけないものまで消すので、名前だけでは信じない
const MADE: &str = ".garenne-trial";
const MAGIC: &str = "garenne trial 1";
/// 組み立てたものを探す深さ(`base/app/.build` など)
const DEPTH: usize = 4;

/// 試しの置き場
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct Trial {
    pub path: PathBuf,
    /// 作ったチェックアウト
    pub root: PathBuf,
    /// 作った段の印
    #[serde(skip_serializing)]
    mark: String,
    pub made_ms: u64,
    pub bytes: u64,
    /// 動いているものがある
    pub alive: bool,
}

/// 片付けた記録の1行
#[derive(Serialize, Deserialize, Debug)]
struct Line {
    v: u32,
    at_ms: u64,
    path: PathBuf,
    /// 組み立てたものだけを消した(偽なら、置き場ごと)
    built_only: bool,
    bytes: u64,
}

const LINE_VERSION: u32 = 1;

/// 置き場の一覧(古いものから)。大きさは `measure` のときだけ測る
pub fn list(measure: bool) -> Result<Vec<Trial>> {
    list_in(Path::new(ROOT), measure)
}

fn list_in(root: &Path, measure: bool) -> Result<Vec<Trial>> {
    let running = commands()?;
    let mut out = Vec::new();
    for e in std::fs::read_dir(root)?.flatten() {
        let Some(mut t) = read(&e.path()) else { continue };
        t.alive = alive(&t.path, &running);
        if measure {
            t.bytes = bytes(&t.path);
        }
        out.push(t);
    }
    out.sort_by_key(|t| t.made_ms);
    Ok(out)
}

/// 自分の置き場で、印のあるものだけを読む(リンクはたどらない)
fn read(p: &Path) -> Option<Trial> {
    let name = p.file_name()?.to_str()?.strip_prefix(PREFIX)?;
    let m = std::fs::symlink_metadata(p).ok()?;
    let ours = name.len() == 6 && m.is_dir() && m.uid() == unsafe { libc::getuid() };
    let made = ours.then(|| std::fs::read_to_string(p.join(MADE)).ok())??;
    let at = std::fs::metadata(p.join(MADE)).ok()?.mtime();
    let mut lines = made.lines();
    if lines.next() != Some(MAGIC) {
        return None;
    }
    let root = lines.next().map(PathBuf::from).filter(|r| r.is_absolute())?;
    let mark = lines.next().unwrap_or_default().to_string();
    let made_ms = u64::try_from(at).ok()? * 1000;
    Some(Trial { path: p.into(), root, mark, made_ms, bytes: 0, alive: false })
}

/// 動いているプロセスの、コマンドの行
fn commands() -> Result<String> {
    let o = std::process::Command::new("ps").args(["-axo", "command="]).output().context("ps を流せない")?;
    if !o.status.success() {
        bail!("動いているものを調べられない(ps が落ちた)");
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// 置き場の中のものを指すコマンドがあるか(置き場そのものを渡して片付けを頼む、`verify.sh stop` などは数えない)、置き場のソケットを待っているものがあれば、動いている
fn alive(p: &Path, running: &str) -> bool {
    let inside = format!("{}/", p.display());
    let listens = |s: &str| std::os::unix::net::UnixStream::connect(p.join(s)).is_ok();
    running.contains(&inside) || ["core.sock", "pty.sock", "tailscaled.sock"].iter().any(|s| listens(s))
}

/// フォルダの中の、ディスクで使っている大きさ(リンクはたどらない)
pub(crate) fn bytes(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    let inner = m.is_dir().then(|| std::fs::read_dir(p).ok()).flatten();
    m.blocks() * 512 + inner.into_iter().flatten().flatten().map(|e| bytes(&e.path())).sum::<u64>()
}

/// 組み立てたもののフォルダか(cargo は印のファイルを置く。swift build は `.build`)
fn is_built(p: &Path) -> bool {
    p.join("CACHEDIR.TAG").is_file() || p.file_name().is_some_and(|n| n == ".build")
}

/// `p` の中の、組み立てたものを集める
fn built(p: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(dir) = std::fs::read_dir(p) else { return };
    for e in dir.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
        match is_built(&e.path()) {
            true => out.push(e.path()),
            false if depth > 1 => built(&e.path(), depth - 1, out),
            false => {}
        }
    }
}

/// 組み立てたものだけを消し、減った量を返す。動いていれば断る
pub fn trim(data: &Path, p: &Path) -> Result<u64> {
    let t = read(p).with_context(|| format!("試しの置き場でない(印が無い): {}", p.display()))?;
    if alive(&t.path, &commands()?) {
        bail!("{} は、まだ動いている", t.path.display());
    }
    let mut dirs = Vec::new();
    built(&t.path, DEPTH, &mut dirs);
    // 試しの画面の写し(アプリの実行ファイル)も、組み立て直せる
    let app = t.path.join("app/Garenne");
    let sum = dirs.iter().chain([&app]).map(|d| bytes(d)).sum();
    for d in &dirs {
        std::fs::remove_dir_all(d).with_context(|| format!("消せない: {}", d.display()))?;
    }
    let _ = std::fs::remove_file(app);
    note(data, &t.path, true, sum);
    Ok(sum)
}

/// 段 `mark` が作った置き場の、組み立てたものを消す(段の後始末に頼らない。消せなくても、段の結果は変えない)
pub fn trim_step(data: &Path, mark: &str) {
    let mine = |t: &Trial| !mark.is_empty() && t.mark == mark;
    for t in list(false).unwrap_or_default().iter().filter(|t| mine(t)) {
        if let Err(e) = trim(data, &t.path) {
            eprintln!("garenne: 段の試しの置き場を片付けられない: {e:#}");
        }
    }
}

/// `before_ms` より前に作られ、動いていない置き場を、丸ごと消す。消したものと、残したもの(わけ)を返す
pub fn sweep(data: &Path, before_ms: u64) -> Result<(Vec<Trial>, Vec<(Trial, String)>)> {
    sweep_in(Path::new(ROOT), data, before_ms)
}

fn sweep_in(root: &Path, data: &Path, before_ms: u64) -> Result<(Vec<Trial>, Vec<(Trial, String)>)> {
    let (mut gone, mut kept) = (Vec::new(), Vec::new());
    for t in list_in(root, true)?.into_iter().filter(|t| t.made_ms < before_ms) {
        // 測っているあいだに動き出したものを消さないように、消す直前に見る
        let why = if alive(&t.path, &commands()?) {
            Some("動いている".to_string())
        } else {
            linked(&t.path, DEPTH).map(|w| format!("git の作業場所がある: {}", w.display()))
        };
        let why = why.or_else(|| remove(&t.path).err().map(|e| format!("{e:#}")));
        match why {
            Some(w) => kept.push((t, w)),
            None => {
                note(data, &t.path, false, t.bytes);
                gone.push(t);
            }
        }
    }
    Ok((gone, kept))
}

/// 置き場の外のリポジトリの、git の作業場所(`git worktree add` で足したもの。`.git` がファイルで、置き場の外を指す)
fn linked(p: &Path, depth: usize) -> Option<PathBuf> {
    let git = p.join(".git");
    if git.is_file() {
        let to = std::fs::read_to_string(&git).unwrap_or_default();
        let to = PathBuf::from(to.trim().trim_start_matches("gitdir: "));
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or(p.into());
        // 置き場ごと消えるもの(試しのリポジトリの枠)は、残さなくてよい
        let top = p.ancestors().find(|a| a.join(MADE).is_file())?;
        return (!real(&to).starts_with(real(top))).then(|| p.into());
    }
    if depth == 0 {
        return None;
    }
    let dirs = std::fs::read_dir(p).ok()?.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir()));
    dirs.map(|e| e.path()).filter(|d| !is_built(d)).find_map(|d| linked(&d, depth - 1))
}

/// 読むだけにしてあるフォルダ(証拠の写しなど)も消す
fn remove(p: &Path) -> Result<()> {
    fn open(p: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let Ok(m) = std::fs::symlink_metadata(p) else { return };
        if !m.is_dir() {
            return;
        }
        if m.permissions().mode() & 0o700 != 0o700 {
            let _ = std::fs::set_permissions(p, PermissionsExt::from_mode(0o700));
        }
        std::fs::read_dir(p).into_iter().flatten().flatten().for_each(|e| open(&e.path()));
    }
    open(p);
    std::fs::remove_dir_all(p).with_context(|| format!("消せない: {}", p.display()))
}

/// 消した量を記録する(書けなくても、片付けは済んでいる)
fn note(data: &Path, path: &Path, built_only: bool, bytes: u64) {
    if bytes == 0 {
        return;
    }
    let line = Line { v: LINE_VERSION, at_ms: crate::store::now_ms(), path: path.into(), built_only, bytes };
    if let Err(e) = crate::store::append_json(&data.join("trials.jsonl"), &line) {
        eprintln!("garenne: 片付けた記録を書けない: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 置き場を作る。`made` が無ければ、印を付けない
    fn place(root: &Path, name: &str, made: Option<&str>) -> PathBuf {
        let p = root.join(format!("{PREFIX}{name}"));
        std::fs::create_dir_all(p.join("base/target/debug")).unwrap();
        std::fs::write(p.join("base/target/CACHEDIR.TAG"), "x").unwrap();
        std::fs::write(p.join("base/target/debug/big"), vec![1; 100_000]).unwrap();
        std::fs::create_dir_all(p.join("shots")).unwrap();
        std::fs::write(p.join("shots/1.png"), "x").unwrap();
        if let Some(m) = made {
            std::fs::write(p.join(MADE), format!("{MAGIC}\n{m}")).unwrap();
        }
        p
    }

    #[test]
    fn only_marked_and_stopped_places_are_cleaned() {
        let dir = std::env::temp_dir().join(format!("garenne-trial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        let old = place(&dir, "aaaaaa", Some("/r\nm1\n"));
        let plain = place(&dir, "bbbbbb", None);
        // 試しが、たまたま同じような名前のファイルを作ったもの
        std::fs::write(plain.join(MADE), "x\n").unwrap();
        std::fs::write(plain.join("made"), "/r\n").unwrap();
        let live = place(&dir, "cccccc", Some("/r\n\n"));
        let tree = place(&dir, "dddddd", Some("/r\n\n"));
        let own = place(&dir, "eeeeee", Some("/r\n\n"));
        // 動いている本体の振り
        let _sock = std::os::unix::net::UnixListener::bind(live.join("core.sock")).unwrap();
        // 外のリポジトリの作業場所と、置き場の中で閉じている作業場所
        std::fs::write(tree.join("base/.git"), "gitdir: /r/.git/worktrees/base\n").unwrap();
        std::fs::create_dir_all(own.join("repo/.git/worktrees/w")).unwrap();
        std::fs::write(own.join("base/.git"), format!("gitdir: {}\n", own.join("repo/.git/worktrees/w").display()))
            .unwrap();
        std::os::unix::fs::symlink(&old, dir.join("gv.ffffff")).unwrap();

        let all = list_in(&dir, true).unwrap();
        let names: Vec<_> = all.iter().map(|t| (t.path.clone(), t.alive)).collect();
        assert_eq!(names.len(), 4, "{names:?}");
        assert!(all.iter().all(|t| t.alive == (t.path == live) && t.bytes >= 100_000));
        assert_eq!(all.iter().find(|t| t.path == old).unwrap().mark, "m1");

        // 止めたときは、組み立てたものだけを消す
        assert!(trim(&dir, &plain).is_err() && trim(&dir, &live).is_err());
        assert!(trim(&dir, &old).unwrap() >= 100_000);
        assert!(!old.join("base/target").exists() && old.join("shots/1.png").exists());

        // 新しいものは残し、古いものは丸ごと消す
        assert!(sweep_in(&dir, &dir, 0).unwrap().0.is_empty());
        let (gone, kept) = sweep_in(&dir, &dir, u64::MAX).unwrap();
        let gone: Vec<_> = gone.into_iter().map(|t| t.path).collect();
        assert!(gone.len() == 2 && gone.contains(&old) && gone.contains(&own), "{gone:?}");
        let kept: Vec<_> = kept.into_iter().map(|(t, _)| t.path).collect();
        assert!(kept.len() == 2 && kept.contains(&live) && kept.contains(&tree), "{kept:?}");
        assert!(plain.exists() && live.exists() && tree.exists() && !own.exists());
        assert_eq!(std::fs::read_to_string(dir.join("trials.jsonl")).unwrap().lines().count(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

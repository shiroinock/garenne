//! 試しの置き場(`scripts/verify.sh new` が作る)の片付け。
//!
//! 置き場は、いつも garenne の管理下([`root`])に作る。その下のフォルダは garenne が作ったものなので、古さと量で片付けられる。
//! 組み立てたもの(cargo の target など)は大きいので、止めたとき・段が終わったとき・しばらく経ったときに消し、記録や画面の写しは、
//! 見返せるように長めに残す。動いているものと、外のリポジトリの git の作業場所には触らない。消した量は
//! `<データの置き場>/trials.jsonl` に残す。

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// 置き場に入れる、作ったチェックアウトと段の印のファイル。1行目は [`MAGIC`]、2行目はチェックアウト、3行目は段の印(段の外なら空)
const MADE: &str = ".garenne-trial";
const MAGIC: &str = "garenne trial 1";
/// 組み立てたものを残す長さ(比べるのに、続けて使うことがある)
const BUILT_MS: u64 = 6 * 3_600_000;
/// 記録と画面の写しを残す長さ
const KEEP_MS: u64 = 14 * 86_400_000;
/// 全部で使ってよい量。超えたら、1日より古いものから消す
const MAX_BYTES: u64 = 5 << 30;
const DAY_MS: u64 = 86_400_000;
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

/// 置き場を作るところ。`scripts/verify.sh` と同じ場所(置き場の中では、外と同じところを `GARENNE_TRIALS` で指す)
pub fn root() -> PathBuf {
    let abs = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let state = || abs("XDG_STATE_HOME").or_else(|| abs("HOME").map(|h| h.join(".local/state")));
    abs("GARENNE_TRIALS").or_else(|| state().map(|s| s.join("garenne/trials"))).unwrap_or_else(|| "/nonexistent".into())
}

/// 同じところを指す、短い別名(ソケットの場所の長さに上限があるので、`scripts/verify.sh` が作ることがある)
fn short() -> PathBuf {
    PathBuf::from(format!("/tmp/garenne-{}-trials", unsafe { libc::getuid() }))
}

/// 置き場の一覧(古いものから)。大きさは `measure` のときだけ測る
pub fn list(measure: bool) -> Result<Vec<Trial>> {
    list_in(&root(), measure)
}

fn list_in(root: &Path, measure: bool) -> Result<Vec<Trial>> {
    let running = commands()?;
    let mut out = Vec::new();
    let dir = match std::fs::read_dir(root) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e).with_context(|| format!("{} を読めない", root.display())),
    };
    for e in dir.flatten() {
        let Some(mut t) = read(root, &e.path()) else { continue };
        t.alive = alive(&t.path, &running);
        if measure {
            t.bytes = bytes(&t.path);
        }
        out.push(t);
    }
    out.sort_by_key(|t| t.made_ms);
    Ok(out)
}

/// `root` のすぐ下の、`verify.sh` が作った形の名前(6文字)のフォルダだけを読む(リンクはたどらない)
fn read(root: &Path, p: &Path) -> Option<Trial> {
    let name = p.file_name()?.to_str().filter(|n| n.len() == 6 && n.bytes().all(|b| b.is_ascii_alphanumeric()))?;
    // 短い別名で渡されても、本当の場所で扱う
    let real = std::fs::canonicalize(root).ok()?;
    if std::fs::canonicalize(p.parent()?).ok()? != real {
        return None;
    }
    let path = real.join(name);
    let m = std::fs::symlink_metadata(&path).ok()?;
    if !m.is_dir() || m.uid() != unsafe { libc::getuid() } {
        return None;
    }
    // 作りかけで印の無いものも、garenne のもの
    let made = std::fs::read_to_string(path.join(MADE)).unwrap_or_default();
    let mut lines = made.lines().skip_while(|l| *l != MAGIC).skip(1);
    let checkout = lines.next().map(PathBuf::from).unwrap_or_default();
    let mark = lines.next().unwrap_or_default().to_string();
    let at = std::fs::metadata(path.join(MADE)).unwrap_or(m).mtime();
    Some(Trial { path, root: checkout, mark, made_ms: u64::try_from(at).ok()? * 1000, bytes: 0, alive: false })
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
    // 短い別名で立てたものは、そちらの名前で動いている
    let other = p.file_name().map(|n| short().join(n)).filter(|o| std::fs::canonicalize(o).is_ok_and(|o| o == p));
    [Some(p.to_path_buf()), other].into_iter().flatten().any(|p| {
        let listens = |s: &str| std::os::unix::net::UnixStream::connect(p.join(s)).is_ok();
        let inside = format!("{}/", p.display());
        running.contains(&inside) || ["core.sock", "pty.sock", "tailscaled.sock"].iter().any(|s| listens(s))
    })
}

/// フォルダの中の、ディスクで使っている大きさ(リンクはたどらない)
fn bytes(p: &Path) -> u64 {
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
    trim_in(&root(), data, p)
}

fn trim_in(root: &Path, data: &Path, p: &Path) -> Result<u64> {
    let t = read(root, p).with_context(|| format!("試しの置き場でない: {}", p.display()))?;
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

/// 段の外で作った分と、片付けそこねた分を、決まりのとおりに片付ける(人にもエージェントにも頼まない)
pub fn tidy(data: &Path) {
    if let Err(e) = tidy_in(&root(), data, crate::store::now_ms()) {
        eprintln!("garenne: 試しの置き場を片付けられない: {e:#}");
    }
}

fn tidy_in(root: &Path, data: &Path, now: u64) -> Result<()> {
    sweep_in(root, data, now.saturating_sub(KEEP_MS))?;
    for t in list_in(root, false)?.iter().filter(|t| !t.alive && t.made_ms < now.saturating_sub(BUILT_MS)) {
        trim_in(root, data, &t.path)?;
    }
    let all = list_in(root, true)?;
    let mut over = all.iter().map(|t| t.bytes).sum::<u64>().saturating_sub(MAX_BYTES);
    // 古いものから、収まるところまで
    let until = all.iter().take_while(|t| {
        let more = over > 0;
        over = over.saturating_sub(t.bytes);
        more
    });
    if let Some(last) = until.last() {
        sweep_in(root, data, (last.made_ms + 1).min(now.saturating_sub(DAY_MS)))?;
    }
    Ok(())
}

/// `before_ms` より前に作られ、動いていない置き場を、丸ごと消す。消したものと、残したもの(わけ)を返す
pub fn sweep(data: &Path, before_ms: u64) -> Result<(Vec<Trial>, Vec<(Trial, String)>)> {
    sweep_in(&root(), data, before_ms)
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
pub(crate) fn note(data: &Path, path: &Path, built_only: bool, bytes: u64) {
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

    /// 置き場 `name` を、`hours` 時間前に作る
    fn place(root: &Path, name: &str, mark: &str, hours: u64) -> PathBuf {
        let p = root.join(name);
        std::fs::create_dir_all(p.join("base/target/debug")).unwrap();
        std::fs::write(p.join("base/target/CACHEDIR.TAG"), "x").unwrap();
        std::fs::write(p.join("base/target/debug/big"), vec![1; 100_000]).unwrap();
        std::fs::create_dir_all(p.join("shots")).unwrap();
        std::fs::write(p.join("shots/1.png"), "x").unwrap();
        std::fs::write(p.join(MADE), format!("{MAGIC}\n/r\n{mark}\n")).unwrap();
        let at = std::time::SystemTime::now() - std::time::Duration::from_secs(hours * 3600);
        std::fs::File::options().write(true).open(p.join(MADE)).unwrap().set_modified(at).unwrap();
        p
    }

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("garenne-trial-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::canonicalize(dir).unwrap()
    }

    /// 組み立てたものは早めに、記録は長めに残して消す。動いているもの・外のリポジトリの作業場所・置き場の形でないものは残す
    #[test]
    fn places_are_cleaned_by_age_without_asking() {
        let d = dir("age");
        let new = place(&d, "aaaaaa", "", 1);
        let day = place(&d, "bbbbbb", "", 24);
        let old = place(&d, "cccccc", "", 24 * 15);
        let live = place(&d, "dddddd", "", 24 * 15);
        let tree = place(&d, "eeeeee", "", 24 * 15);
        let own = place(&d, "ffffff", "", 24 * 15);
        let _sock = std::os::unix::net::UnixListener::bind(live.join("core.sock")).unwrap();
        // 外のリポジトリの作業場所と、置き場の中で閉じている作業場所
        std::fs::write(tree.join("base/.git"), "gitdir: /r/.git/worktrees/base\n").unwrap();
        std::fs::create_dir_all(own.join("repo/.git/worktrees/w")).unwrap();
        std::fs::write(own.join("base/.git"), format!("gitdir: {}\n", own.join("repo/.git/worktrees/w").display()))
            .unwrap();
        let other = place(&d, "not-a-place", "", 24 * 15);
        std::os::unix::fs::symlink(&other, d.join("gggggg")).unwrap();

        tidy_in(&d, &d, crate::store::now_ms()).unwrap();
        let built = |p: &Path| p.join("base/target").exists();
        assert!(built(&new) && built(&live) && built(&other));
        assert!(!built(&day) && day.join("shots/1.png").exists());
        assert!(!old.exists() && !own.exists());
        // 作業場所は、組み立てたものだけを消す
        assert!(!built(&tree) && tree.join("base/.git").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// 段の終わりには、その段の分の組み立てたものを、古さによらず消す。別の場所は、置き場とみなさない
    #[test]
    fn a_place_is_trimmed_only_under_the_root() {
        let d = dir("trim");
        let p = place(&d, "aaaaaa", "m1", 0);
        assert_eq!(list_in(&d, true).unwrap()[0].mark, "m1");
        assert!(trim_in(&d, &d, &d.join("aaaaaa/base")).is_err());
        let link = d.join("link");
        std::os::unix::fs::symlink(&d, &link).unwrap();
        // 短い別名で渡しても、同じもの
        assert!(trim_in(&d, &d, &link.join("aaaaaa")).unwrap() >= 100_000);
        assert!(!p.join("base/target").exists() && p.join("shots/1.png").exists());
        assert!(list_in(&d.join("none"), false).unwrap().is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }
}

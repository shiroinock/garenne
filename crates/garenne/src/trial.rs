//! 試しの置き場(`scripts/verify.sh new` が作る)の片付け。
//!
//! 置き場は、いつも garenne の管理下([`root`])に作る。その下のフォルダは garenne が作ったものなので、古さと量で片付けられる。
//! 組み立てたもの(cargo の target など)は大きいので、止めたとき・段が終わったとき・しばらく経ったときに消し、記録や画面の写しは、
//! 見返せるように長めに残す。動いているものと、外のリポジトリの git の作業場所には触らない。消した量は
//! [`root`] の `trials.jsonl` に残す(置き場の中から流しても、同じところに書く)。

use crate::discard::{self, Own};
use crate::process::Now;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// 置き場に入れる、作ったチェックアウトと段の印のファイル。1行目は [`MAGIC`]、2行目はチェックアウト、3行目は段の印(段の外なら空)
const MADE: &str = ".garenne-trial";
const MAGIC: &str = "garenne trial 1";
/// 全部で使ってよい量。超えたら、1日より古いものから、記録と写しごと消す(作り直せないので、ディスクが足りなくても下げない)
const MAX_BYTES: u64 = 5 << 30;
/// 記録と画面の写しを残す長さ
const KEEP_MS: u64 = 14 * 86_400_000;
/// 印の無い置き場の、組み立てたものを残す長さ。garenne が作ったと言い切れないので、ディスクが足りなくても短くしない
const UNMARKED_MS: u64 = 6 * 3_600_000;
const DAY_MS: u64 = 86_400_000;
/// 試しの画面の写し(アプリの実行ファイル)
const APP: &str = "app/Garenne";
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
    // ほかのフォルダを指していると、関係の無いものまで消しうるので、この形の場所だけを使う
    let set = abs("GARENNE_TRIALS").filter(|p| p.ends_with("garenne/trials"));
    set.or_else(|| crate::state_home().map(|s| s.join("garenne/trials"))).unwrap_or_else(|| "/nonexistent".into())
}

/// 置き場の一覧(古いものから)。大きさは `measure` のときだけ測る
pub fn list(measure: bool) -> Result<Vec<Trial>> {
    list_in(&root(), measure)
}

fn list_in(root: &Path, measure: bool) -> Result<Vec<Trial>> {
    let running = Now::look()?;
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

/// 置き場 `p` の中のものを指すコマンドか、中を作業フォルダにしたプロセスがあるか(置き場そのものを渡して片付けを頼む
/// `verify.sh stop` などは数えない)、置き場のソケットを待っているものがあれば、動いている
fn alive(p: &Path, running: &Now) -> bool {
    // 短い別名で立てたものは、そちらの名前で動いている
    let short = p.parent().and_then(|r| std::fs::read_to_string(r.join(".short")).ok());
    let other = short.zip(p.file_name()).map(|(s, n)| Path::new(s.trim()).join(n));
    let other = other.filter(|o| std::fs::canonicalize(o).is_ok_and(|o| o == p));
    [Some(p.to_path_buf()), other].into_iter().flatten().any(|p| {
        let listens = |s: &str| std::os::unix::net::UnixStream::connect(p.join(s)).is_ok();
        running.uses(&p) || ["core.sock", "pty.sock", "tailscaled.sock"].iter().any(|s| listens(s))
    })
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
pub fn trim(p: &Path) -> Result<u64> {
    trim_in(&root(), p)
}

fn trim_in(root: &Path, p: &Path) -> Result<u64> {
    let t = read(root, p).with_context(|| format!("試しの置き場でない: {}", p.display()))?;
    if alive(&t.path, &Now::look()?) {
        bail!("{} は、まだ動いている", t.path.display());
    }
    let mut dirs = Vec::new();
    built(&t.path, DEPTH, &mut dirs);
    // 試しの画面の写し(アプリの実行ファイル)も、組み立て直せる
    let app = t.path.join(APP);
    let mut sum = bytes(&app);
    let _ = discard::file(&app);
    let real = std::fs::canonicalize(root)?;
    // 脇に置いたものは、置いた場所の名前で見る
    let busy = |at: &Path| Now::look().map(|now| alive(&t.path, &now) || now.uses(at));
    for d in &dirs {
        let size = bytes(d);
        // 中に作業が入っていれば、残す
        if discard::built(&real, &t.path, d, busy).with_context(|| format!("消せない: {}", d.display()))? {
            sum += size;
        }
    }
    note(root, &t.path, true, sum);
    Ok(sum)
}

/// 段 `mark` が作った置き場の、組み立てたものを消す(段の後始末に頼らない。消せなくても、段の結果は変えない)
pub fn trim_step(mark: &str) {
    let mine = |t: &Trial| !mark.is_empty() && t.mark == mark;
    for t in list(false).unwrap_or_default().iter().filter(|t| mine(t)) {
        if let Err(e) = trim(&t.path) {
            eprintln!("garenne: 段の試しの置き場を片付けられない: {e:#}");
        }
    }
}

/// 段の外で作った分と、片付けそこねた分を、決まりのとおりに片付ける(人にもエージェントにも頼まない)
pub fn tidy(keep: crate::disk::Keep) {
    if let Err(e) = tidy_in(&root(), crate::store::now_ms(), keep.built.as_millis() as u64, MAX_BYTES) {
        eprintln!("garenne: 試しの置き場を片付けられない: {e:#}");
    }
}

fn tidy_in(root: &Path, now: u64, built_ms: u64, max: u64) -> Result<()> {
    // 前に、消している途中で本体が終わったもの
    if let Ok(real) = std::fs::canonicalize(root) {
        discard::resume(&real, |p| Now::look().map(|now| now.uses(p)))?;
    }
    sweep_in(root, now.saturating_sub(KEEP_MS))?;
    // 中身のあるものだけ(ほとんどは、もう片付いている)
    let left = |t: &Trial| {
        let mut dirs = Vec::new();
        built(&t.path, DEPTH, &mut dirs);
        !dirs.is_empty() || t.path.join(APP).exists()
    };
    // 元の checkout は、印から読む。無ければ、印が無い
    let keep = |t: &Trial| if t.root.as_os_str().is_empty() { built_ms.max(UNMARKED_MS) } else { built_ms };
    let old = |t: &Trial| t.made_ms < now.saturating_sub(keep(t));
    for t in list_in(root, false)?.iter().filter(|t| !t.alive && old(t)) {
        // 1つ消せなくても、残りは片付ける
        if left(t)
            && let Err(e) = trim_in(root, &t.path)
        {
            eprintln!("garenne: 試しの置き場を片付けられない: {e:#}");
        }
    }
    // 量が多ければ、消せるものを、古いものから、収まるところまで
    let all = list_in(root, true)?;
    let mut sum = all.iter().map(|t| t.bytes).sum::<u64>();
    for t in all.into_iter().filter(|t| t.made_ms < now.saturating_sub(DAY_MS)) {
        if sum <= max {
            break;
        }
        let bytes = t.bytes;
        if drop_place(root, &t).is_ok() {
            sum = sum.saturating_sub(bytes);
        }
    }
    Ok(())
}

/// 置き場を丸ごと消す。残すなら、わけを返す
fn drop_place(root: &Path, t: &Trial) -> Result<()> {
    // 測っているあいだに動き出したものを消さないように、消す直前に見る
    if alive(&t.path, &Now::look()?) {
        bail!("動いている");
    }
    if let Some(w) = linked(&t.path) {
        bail!("git の作業場所がある: {}", w.display());
    }
    discard::own(root, &root.join(t.path.file_name().context("名前が無い")?), Own::Trial)?;
    note(root, &t.path, false, t.bytes);
    Ok(())
}

/// `before_ms` より前に作られ、動いていない置き場を、丸ごと消す。消したものと、残したもの(わけ)を返す
pub fn sweep(before_ms: u64) -> Result<(Vec<Trial>, Vec<(Trial, String)>)> {
    sweep_in(&root(), before_ms)
}

fn sweep_in(root: &Path, before_ms: u64) -> Result<(Vec<Trial>, Vec<(Trial, String)>)> {
    let (mut gone, mut kept) = (Vec::new(), Vec::new());
    for t in list_in(root, true)?.into_iter().filter(|t| t.made_ms < before_ms) {
        match drop_place(root, &t) {
            Err(e) => kept.push((t, format!("{e:#}"))),
            Ok(()) => gone.push(t),
        }
    }
    Ok((gone, kept))
}

/// 置き場の外のリポジトリの、git の作業場所(`git worktree add` で足したもの。`.git` がファイルで、置き場の外を指す)
fn linked(p: &Path) -> Option<PathBuf> {
    let git = p.join(".git");
    if git.is_file() {
        let to = std::fs::read_to_string(&git).unwrap_or_default();
        let to = PathBuf::from(to.trim().trim_start_matches("gitdir: "));
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or(p.into());
        // 置き場ごと消えるもの(試しのリポジトリの枠)は、残さなくてよい
        let top = p.ancestors().find(|a| a.join(MADE).is_file())?;
        return (!real(&to).starts_with(real(top))).then(|| p.into());
    }
    // どれだけ深くても見る(見落とすと、外のリポジトリの、コミットしていない変更が消える)
    let dirs = std::fs::read_dir(p).ok()?.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir()));
    dirs.map(|e| e.path()).filter(|d| !is_built(d)).find_map(|d| linked(&d))
}

/// 消した量を記録する(書けなくても、片付けは済んでいる)
fn note(root: &Path, path: &Path, built_only: bool, bytes: u64) {
    if bytes == 0 {
        return;
    }
    let line = Line { v: LINE_VERSION, at_ms: crate::store::now_ms(), path: path.into(), built_only, bytes };
    if let Err(e) = crate::store::append_json(&root.join("trials.jsonl"), &line) {
        eprintln!("garenne: 片付けた記録を書けない: {e:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ふだんの、組み立てたものを残す長さ
    const BUILT_MS: u64 = 6 * 3_600_000;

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
        // ソケットの場所の長さに上限があるので、短い場所にする
        let dir = PathBuf::from(format!("/tmp/gtr-{name}-{}/garenne/trials", std::process::id()));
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
        let deep = tree.join("work/a/b/c/d/e");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join(".git"), "gitdir: /r/.git/worktrees/base\n").unwrap();
        std::fs::create_dir_all(own.join("repo/.git/worktrees/w")).unwrap();
        std::fs::write(own.join("base/.git"), format!("gitdir: {}\n", own.join("repo/.git/worktrees/w").display()))
            .unwrap();
        let other = place(&d, "not-a-place", "", 24 * 15);
        std::os::unix::fs::symlink(&other, d.join("gggggg")).unwrap();

        let (now, much) = (crate::store::now_ms(), u64::MAX);
        tidy_in(&d, now, BUILT_MS, much).unwrap();
        let built = |p: &Path| p.join("base/target").exists();
        assert!(built(&new) && built(&live) && built(&other));
        assert!(!built(&day) && day.join("shots/1.png").exists());
        assert!(!old.exists() && !own.exists());
        // 作業場所は、組み立てたものだけを消す
        assert!(!built(&tree) && deep.join(".git").exists());
        assert_eq!(std::fs::read_to_string(d.join("trials.jsonl")).unwrap().lines().count(), 4);

        // 量の上限:消せないものを数えに入れても、消せるものが残っていれば消す。新しいものは残す
        tidy_in(&d, now, BUILT_MS, 1).unwrap();
        assert!(!day.exists() && new.exists() && live.exists() && tree.exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// 中で組み立てているだけのもの(コマンドにも、ソケットにも出ない)も、動いているとみなす
    #[test]
    fn a_process_working_inside_keeps_the_place() {
        let d = dir("cwd");
        let p = place(&d, "aaaaaa", "", 24 * 15);
        let mut c = std::process::Command::new("sleep").arg("60").current_dir(p.join("base")).spawn().unwrap();
        tidy_in(&d, crate::store::now_ms(), BUILT_MS, 1).unwrap();
        let kept = p.join("base/target").exists();
        c.kill().unwrap();
        c.wait().unwrap();
        assert!(kept);
        tidy_in(&d, crate::store::now_ms(), BUILT_MS, 1).unwrap();
        assert!(!p.exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// 段の終わりには、その段の分の組み立てたものを、古さによらず消す。別の場所は、置き場とみなさない
    #[test]
    fn a_place_is_trimmed_only_under_the_root() {
        let d = dir("trim");
        let p = place(&d, "aaaaaa", "m1", 0);
        assert_eq!(list_in(&d, true).unwrap()[0].mark, "m1");
        assert!(trim_in(&d, &d.join("aaaaaa/base")).is_err());
        let link = d.join("link");
        std::os::unix::fs::symlink(&d, &link).unwrap();
        // 短い別名で渡しても、同じもの
        assert!(trim_in(&d, &link.join("aaaaaa")).unwrap() >= 100_000);
        assert!(!p.join("base/target").exists() && p.join("shots/1.png").exists());
        assert!(list_in(&d.join("none"), false).unwrap().is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// 消している途中で本体が終わっても、次の回に片付く。管理下のフォルダが、別の名前の場所へのリンクでも消せる
    #[test]
    fn leftovers_and_linked_roots_are_cleaned_too() {
        let d = dir("left");
        let p = place(&d, "aaaaaa", "", 24);
        // 脇に置いただけのものと、消すと決めたもの
        std::fs::rename(p.join("base/target"), d.join(".held-x")).unwrap();
        std::os::unix::fs::symlink(p.join("base/target"), d.join(".held-x.from")).unwrap();
        std::fs::create_dir_all(d.join(".gone-y/in")).unwrap();
        std::os::unix::fs::symlink(p.join("base/target"), d.join(".gone-y.from")).unwrap();
        tidy_in(&d, crate::store::now_ms(), BUILT_MS, u64::MAX).unwrap();
        let names: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name()).collect();
        assert!(!names.iter().any(|n| n.to_str().unwrap().starts_with('.')), "{names:?}");
        assert!(p.join("shots/1.png").exists() && !p.join("base/target").exists());

        let to = d.parent().unwrap().parent().unwrap().join("elsewhere");
        std::fs::rename(d.parent().unwrap(), &to).unwrap();
        std::os::unix::fs::symlink(&to, d.parent().unwrap()).unwrap();
        tidy_in(&d, crate::store::now_ms() + KEEP_MS, BUILT_MS, u64::MAX).unwrap();
        assert!(!to.join("trials/aaaaaa").exists());
        std::fs::remove_dir_all(d.parent().unwrap().parent().unwrap()).unwrap();
    }

    /// 置き場の外から、別の名前のリンク越しに動かしているものがあれば、動いている。終われば、片付けられる
    #[test]
    fn a_place_run_through_a_link_is_alive() {
        let d = dir("linkrun");
        let p = place(&d, "aaaaaa", "", 24);
        let exe = p.join("base/target/tool");
        crate::process::tests::copy_exe(&std::env::current_exe().unwrap(), &exe);
        let link = d.parent().unwrap().join("tool");
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        let kid = crate::process::tests::Kid::waiting(&link, &[]);
        tidy_in(&d, crate::store::now_ms(), BUILT_MS, u64::MAX).unwrap();
        assert!(exe.exists(), "動かしているのに、消した");
        drop(kid);
        tidy_in(&d, crate::store::now_ms(), BUILT_MS, u64::MAX).unwrap();
        assert!(!exe.exists());
    }

    /// 印の無い置き場は、ディスクが足りなくても、残す長さを短くしない
    #[test]
    fn a_trial_without_a_mark_keeps_its_old_time() {
        let d = dir("nomark");
        let (marked, bare) = (place(&d, "aaaaaa", "", 2), place(&d, "bbbbbb", "", 2));
        std::fs::remove_file(bare.join(MADE)).unwrap();
        let tidy = |hours: u64| tidy_in(&d, crate::store::now_ms() + hours * 3_600_000, 3_600_000, u64::MAX).unwrap();
        tidy(2);
        assert!(!marked.join("base/target").exists());
        assert!(bare.join("base/target").exists(), "印の無いものを、早く消した");
        tidy(7);
        assert!(!bare.join("base/target").exists());
        std::fs::remove_dir_all(d.parent().unwrap().parent().unwrap()).unwrap();
    }
}

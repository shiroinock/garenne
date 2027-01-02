//! フォルダを消す、ただ1つの部品。
//!
//! 本体のほかのところは、フォルダを直接には消さない。ここの関数が、消してよいかをその場で確かめ、すぐに消す(確かめた結果を持ち回ると、
//! 消すころには古くなるので)。消してよいものは、次の種類だけ:
//!
//! - [`Made`]:自分が作ったフォルダ。作ったときに受け取り、手を放すと消える
//! - [`own`]:本体が管理する場所の、決まった名前のもの([`Own`] に並べたものだけ)
//! - [`unit`]:cargo の組み立ての、部品1つ分の控え
//! - [`built`]:作り直せるもの。中に git の作業も、git で管理しているファイルも無い
//! - [`work`]:作業の入りうるもの。ほかに無い git の変更が無い
//!
//! ファイル1つは、[`file`](自分が書いた控えと、人が名指しで消すと言ったもの)・[`socket`]・[`swap`](書き終えた控えを、本番に差し替える)だけで扱う。どれもフォルダには効かない。
//!
//! ほかのファイルで直接に消したり名前を変えたりすると、`tests/deletes.rs` が落ちる。
//!
//! どれも、リンクをたどらず、自分の持ち物だけを消す。見分けられないものは残す。

use anyhow::{Context, Result, bail, ensure};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// git に聞いて待つ上限
const GIT: Duration = Duration::from_secs(20);
/// 消す前に、脇に置いたもの(動いていれば戻す)
pub(crate) const HELD: &str = ".held-";
/// 脇に置いたものの、元の場所を指すリンクの名前の終わり
pub(crate) const FROM: &str = ".from";
/// 消すと決めたもの
pub(crate) const GONE: &str = ".gone-";
/// git に聞くときに付けるもの:リポジトリの設定に書いてあるコマンドを動かさず、中のファイルも書き換えない
const SAFE: [&str; 5] = ["--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"];

/// 自分が書いた控えか、人が名指しで消すと言ったファイル `p` を消す(リンクなら、リンクだけを外す)
pub fn file(p: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(p)?.is_dir() {
        return Err(std::io::Error::other(format!("ファイルでない: {}", p.display())));
    }
    std::fs::remove_file(p)
}

/// もう待っている人のいないソケット `p` を消す
pub fn socket(p: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::FileTypeExt;
    if !std::fs::symlink_metadata(p)?.file_type().is_socket() {
        return Err(std::io::Error::other(format!("ソケットでない: {}", p.display())));
    }
    std::fs::remove_file(p)
}

/// 書き終えた控えのファイル `tmp` を、`to` に差し替える(読む人に、書きかけを見せない)
pub fn swap(tmp: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(tmp)?.is_dir() {
        return Err(std::io::Error::other(format!("ファイルでない: {}", tmp.display())));
    }
    std::fs::rename(tmp, to)
}

/// 作り終えたフォルダ `tmp` に、`to` の名前を付ける(読む人に、書きかけを見せない)。`to` があれば、断る
pub fn place(tmp: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(to).is_ok() {
        return Err(std::io::Error::other(format!("もうある: {}", to.display())));
    }
    std::fs::rename(tmp, to)
}

/// 自分が作ったフォルダ。手を放すと、中身ごと消える(見られるように残すなら [`Made::keep`])
#[derive(Debug)]
pub struct Made(Option<PathBuf>);

impl Made {
    /// `parent` の下に、`name` で始まる名前の、本人だけが読める新しいフォルダを作る(もうあるものは、使わない)
    pub fn new(parent: &Path, name: &str) -> Result<Made> {
        let at = parent.join(format!("{name}-{}", crate::session::random_base36(8)?));
        let made = std::fs::DirBuilder::new().mode(0o700).create(&at);
        made.with_context(|| format!("フォルダを作れない: {}", at.display()))?;
        Ok(Made(Some(at)))
    }

    pub fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or(Path::new("/nonexistent"))
    }

    /// 消さずに残す
    pub fn keep(mut self) -> PathBuf {
        self.0.take().unwrap_or_default()
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        if let Some(p) = self.0.take()
            && let Err(e) = remove(&p)
        {
            eprintln!("garenne: {e:#}");
        }
    }
}

/// 本体が管理する場所の、決まった名前のもの。ここに無いものは、[`own`] では消せない
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Own {
    /// 流しかけた段の材料と出力:`…/blobs/tmp`
    StepTmp,
    /// 試しの置き場:`…/garenne/trials/<6文字>`
    Trial,
    /// ほかの Mac から頼まれた仕事の記録:`…/jobs/<16進の番号>`
    FarJob,
    /// 頼まれた仕事を流す作業場所:`…/slots/<番号>`
    FarSlot,
    /// 頼まれた仕事を流す作業場所の、git の設定の一部:`…/slots/<番号>/.git/hooks`・`info`
    FarSlotGit,
}

impl Own {
    /// `p` の終わりのほうの名前が、この種類の形か
    fn fits(self, p: &Path) -> bool {
        let mut names = p.components().rev().map(|c| c.as_os_str().to_str().unwrap_or_default());
        let mut next = || names.next().unwrap_or_default();
        let number = |n: &str| !n.is_empty() && n.len() <= 3 && n.bytes().all(|b| b.is_ascii_digit());
        match self {
            Own::StepTmp => next() == "tmp" && next() == "blobs",
            Own::Trial => {
                let name = next();
                let six = name.len() == 6 && name.bytes().all(|b| b.is_ascii_alphanumeric());
                six && next() == "trials" && next() == "garenne"
            }
            Own::FarJob => {
                let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
                let name = next();
                (8..=40).contains(&name.len()) && name.bytes().all(hex) && next() == "jobs"
            }
            Own::FarSlot => number(next()) && next() == "slots",
            Own::FarSlotGit => {
                ["hooks", "info"].contains(&next()) && next() == ".git" && number(next()) && next() == "slots"
            }
        }
    }
}

/// 本体が管理する場所 `root` の中の、決まった名前のもの `p` を消す。中の作業は見ないので、動いているか・外のリポジトリの作業場所が
/// 無いかは、呼ぶ側が先に見る
pub fn own(root: &Path, p: &Path, what: Own) -> Result<()> {
    ensure!(what.fits(p), "{what:?} の場所でない: {}", p.display());
    let up = p.parent().context("親が無い")?;
    if up != root {
        inside(root, up)?;
    }
    // リンクに替えられていれば、リンクだけを外す(先のものには触らない)
    if std::fs::symlink_metadata(p)?.is_symlink() {
        return std::fs::remove_file(p).with_context(|| format!("消せない: {}", p.display()));
    }
    inside(root, p)?;
    if matches!(what, Own::FarSlot) {
        // 書けないフォルダが残っていても、消せるように。場所を確かめたあとにだけ変える
        let _ = std::process::Command::new("chmod").args(["-R", "u+rwX"]).arg(p).output();
    }
    remove(p)
}

/// cargo の組み立ての置き場 `target` の中の、部品1つ分の控え `p`(`.fingerprint` か `incremental` のすぐ下の、`名前-印`)を消す
pub fn unit(target: &Path, p: &Path) -> Result<()> {
    ensure!(target.join("CACHEDIR.TAG").is_file(), "cargo の置き場でない: {}", target.display());
    inside(target, p)?;
    let name = |p: Option<&Path>| p.and_then(Path::file_name).and_then(|n| n.to_str()).unwrap_or_default().to_string();
    let parent = name(p.parent());
    ensure!([".fingerprint", "incremental"].contains(&parent.as_str()), "部品の控えでない: {}", p.display());
    let mark = name(Some(p)).rsplit_once('-').map(|(_, m)| m.to_string()).unwrap_or_default();
    let ok = mark.len() >= 8 && mark.bytes().all(|b| b.is_ascii_alphanumeric());
    ensure!(ok, "部品の控えの名前でない: {}", p.display());
    remove(p)
}

/// `root` の下の `top` にある、組み立てたもの `p` を消す。使っている(`busy`)か、組み立てたものと言い切れなければ、消さずに false
///
/// `busy` には、いまの場所を渡す(消す直前には、脇に置いた場所になる)
pub fn built(root: &Path, top: &Path, p: &Path, busy: impl Fn(&Path) -> Result<bool>) -> Result<bool> {
    inside(root, top)?;
    inside(top, p)?;
    if !rebuildable(p) || busy(p)? || !only_built(p)? {
        return Ok(false);
    }
    take(root, p, busy)
}

/// `root` のすぐ下の `p` を、丸ごと消す。使っていれば(`busy`)、消さずに false。ほかに無い git の変更があるか、見分けられなければ、
/// わけを Err で返す
pub fn work(root: &Path, p: &Path, busy: impl Fn(&Path) -> Result<bool>) -> Result<bool> {
    inside(root, p)?;
    ensure!(p.parent() == Some(root), "{} のすぐ下でない: {}", root.display(), p.display());
    if busy(p)? {
        return Ok(false);
    }
    // 上のリポジトリの作業の一部なら、中だけを見ても分からない
    let ours = known_above(p, &["ls-files", "--cached", "--others", "--exclude-standard"])?;
    ensure!(!ours, "上の git のリポジトリの作業が入っている: {}", p.display());
    saved(p)?;
    take(root, p, busy)
}

/// `p` が、`root` の中(そのものは含まない)にあり、途中にリンクが無い
fn inside(root: &Path, p: &Path) -> Result<()> {
    let rest = p.strip_prefix(root).ok().filter(|r| r.components().next().is_some());
    let rest = rest.with_context(|| format!("{} の中でない: {}", root.display(), p.display()))?;
    let mut at = root.to_path_buf();
    for c in rest.components() {
        ensure!(matches!(c, std::path::Component::Normal(_)), "場所の書き方がおかしい: {}", p.display());
        at.push(c);
        ensure!(std::fs::symlink_metadata(&at)?.is_dir(), "フォルダでない: {}", at.display());
    }
    Ok(())
}

/// `p` を消す。使っていれば、消さずに false。
///
/// 先に脇へ置いて(あとから使おうとしたものから見えなくして)から、もう一度確かめ、消すと決めたものだけを消す。確かめられないものと、
/// 戻せないものは、脇に残す
fn take(root: &Path, p: &Path, busy: impl Fn(&Path) -> Result<bool>) -> Result<bool> {
    if busy(p)? {
        return Ok(false);
    }
    // 済むまで、続きを片付けるもの([`resume`])に触らせない(本体が落ちれば、この鍵は外れる)
    let _turn = Turn::with(root)?;
    let mark = crate::session::random_base36(8)?;
    let (held, gone) = (root.join(format!("{HELD}{mark}")), root.join(format!("{GONE}{mark}")));
    // 確かめているあいだに本体が終わっても、次の回に戻せるように、元の場所を指すリンクを置いておく(ディスクが
    // 一杯でも作れるように、中身のあるファイルにしない)
    let from = root.join(format!("{HELD}{mark}{FROM}"));
    std::os::unix::fs::symlink(p, &from)?;
    std::fs::rename(p, &held)?;
    let used = busy(&held);
    if matches!(used, Ok(false)) && !p.exists() {
        std::fs::rename(&held, &gone)?;
        // 印も付け替える。途中で本体が終わったとき、印のあるものだけを、続きとして消す(名前だけでは、人の置いたものかもしれない)
        let mine = root.join(format!("{GONE}{mark}{FROM}"));
        std::fs::rename(&from, &mine)?;
        remove(&gone)?;
        let _ = std::fs::remove_file(&mine);
        return Ok(true);
    }
    ensure!(!p.exists(), "片付けているあいだに作り直されたので、前のものを {} に残した", held.display());
    std::fs::rename(&held, p)?;
    let _ = std::fs::remove_file(&from);
    used.map(|_| false)
}

/// フォルダ `root` の、片付けの順番(ほかの本体とも)。放すか、プロセスが終わるまで持つ
struct Turn(std::fs::File);

impl Turn {
    /// 脇に置く側。同時に何人いてもよい
    fn with(root: &Path) -> Result<Turn> {
        let f = std::fs::File::open(root)?;
        f.lock_shared()?;
        Ok(Turn(f))
    }

    /// 続きを片付ける側。ほかにだれかいれば None
    fn alone(root: &Path) -> Result<Option<Turn>> {
        let f = std::fs::File::open(root)?;
        match f.try_lock() {
            Ok(()) => Ok(Some(Turn(f))),
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // 閉じるだけだと、ちょうど立てている途中の子が、鍵を持ったままになることがある
        let _ = self.0.unlock();
    }
}

/// 前に、消している途中で本体が終わったものを片付ける:脇に置いただけのものは元の場所に戻し(ふさがっていれば、触らない)、消すと決めた
/// ものは消す。どちらも、脇に置いたときの印(元の場所を指すリンク)があるものだけ。`busy` は、いま使っているものか
pub fn resume(root: &Path, busy: impl Fn(&Path) -> Result<bool>) -> Result<()> {
    // いま脇に置いているところのものは、途中で止まったものではない。次の回にする
    let Some(_turn) = Turn::alone(root)? else { return Ok(()) };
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
        // 消すと決めたあと、印を付け替える前に終わった
        let mark = name.trim_start_matches(HELD).trim_end_matches(FROM);
        if !held.exists() && root.join(format!("{GONE}{mark}")).exists() {
            std::fs::rename(&from, root.join(format!("{GONE}{mark}{FROM}")))?;
            continue;
        }
        std::fs::remove_file(&from)?;
    }
    for mine in std::fs::read_dir(root)?.flatten().map(|e| e.path()) {
        let name = mine.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let Some(p) = name.strip_suffix(FROM).filter(|n| n.starts_with(GONE)).map(|n| root.join(n)) else { continue };
        if !std::fs::read_link(&mine).is_ok_and(|to| to.starts_with(root)) {
            continue;
        }
        // 1つ消せなくても、残りは片付ける
        if std::fs::symlink_metadata(&p).is_ok() {
            if busy(&p)? {
                continue;
            }
            if let Err(e) = remove(&p) {
                eprintln!("garenne: {e:#}");
                continue;
            }
        }
        std::fs::remove_file(&mine)?;
    }
    Ok(())
}

/// 作り直せるもの:cargo の組み立て(cargo が印のファイルを置く)と、元になるファイルの隣にある、swift・zig・npm のもの
pub fn rebuildable(p: &Path) -> bool {
    let beside = |f: &str| p.parent().is_some_and(|d| d.join(f).is_file());
    p.join("CACHEDIR.TAG").is_file()
        || match p.file_name().and_then(|n| n.to_str()) {
            Some(".build") => beside("Package.swift"),
            Some(".zig-cache") => beside("build.zig"),
            Some("node_modules") => beside("package.json"),
            _ => false,
        }
}

/// `b` の中に、人やエージェントが置いたもの(git のリポジトリや作業場所、git で管理しているファイル)が無いか
fn only_built(b: &Path) -> Result<bool> {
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
    // 組み立てたものは、ふつう git が無視しているので、管理しているファイルだけを見る
    Ok(!known_above(b, &["ls-files", "--cached"])?)
}

/// `p` が、上にあるリポジトリの一部か:リポジトリそのものの中(`.git` か bare)か、`list` で聞いて、`p` の中のファイルが出る。呼ぶ側が
/// 渡した範囲によらず、いちばん上まで、全部のリポジトリに聞く
fn known_above(p: &Path, list: &[&str]) -> Result<bool> {
    let real = std::fs::canonicalize(p)?;
    let bare = |a: &Path| a.join("HEAD").is_file() && a.join("objects").is_dir();
    if real.components().any(|c| c.as_os_str() == ".git") || real.ancestors().skip(1).any(bare) {
        return Ok(true);
    }
    for repo in real.ancestors().skip(1).filter(|a| a.join(".git").exists()) {
        let path = real.strip_prefix(repo)?.to_str().context("名前が UTF-8 でない")?;
        // 名前の大文字と小文字だけを変えてあっても見つける
        let path = format!(":(top,literal,icase){path}");
        if !ask_git(repo, false, &[list, &["--", &path]].concat())?.trim().is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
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

/// 読むだけにしてあるフォルダ(証拠の写しなど)も消す
fn remove(p: &Path) -> Result<()> {
    // リンクの先は、ほかの人のものかもしれない
    let m = std::fs::symlink_metadata(p).with_context(|| format!("消せない: {}", p.display()))?;
    ensure!(m.is_dir() && m.uid() == unsafe { libc::getuid() }, "自分のフォルダでない: {}", p.display());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-discard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(d).unwrap()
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

    /// 途中で本体が終わったものの続きは、印のあるものだけ。名前が似ているだけの、人が置いたものは消さない
    #[test]
    fn only_marked_leftovers_are_finished() {
        let d = dir("marked");
        let put = |n: &str| {
            std::fs::create_dir_all(d.join(n)).unwrap();
            std::fs::write(d.join(n).join("src.rs"), "x").unwrap();
        };
        let mark = |n: &str| std::os::unix::fs::symlink(d.join("slot/target"), d.join(n)).unwrap();
        [".gone-backup", ".gone-a", ".gone-b"].into_iter().for_each(put);
        mark(".gone-a.from");
        // 消すと決めて、印を付け替える前に終わった
        mark(".held-b.from");
        resume(&d, |_| Ok(false)).unwrap();
        let mut left: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name()).collect();
        left.sort();
        assert_eq!(left, [".gone-backup"], "印の無いものを消したか、印のあるものが残った");
        assert!(d.join(".gone-backup/src.rs").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 脇に置いているあいだに、続きを片付けるものが流れても、途中で止まったものと間違えない
    #[test]
    fn a_removal_in_progress_is_not_taken_for_a_leftover() {
        let d = dir("turn");
        let p = d.join("slot");
        std::fs::create_dir(&p).unwrap();
        let asked = std::cell::Cell::new(0);
        let got = take(&d, &p, |_| {
            asked.set(asked.get() + 1);
            resume(&d, |_| Ok(false))?;
            Ok(false)
        });
        assert_eq!((got.ok(), asked.get()), (Some(true), 2), "脇に置いたものを、続きの片付けが戻した");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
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
        assert!(rebuildable(&r.join("target")) && !rebuildable(&r.join(".build")));
        let ok = || only_built(&r.join("target")).unwrap();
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

    /// 自分が作ったものだけが、手を放すと消える。読むだけにしたものも消し、残すと言ったものは残す
    #[test]
    fn what_was_made_here_goes_away_when_let_go() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("made");
        let (a, b) = (Made::new(&d, "x").unwrap(), Made::new(&d, "x").unwrap());
        let (at, kept) = (a.path().to_path_buf(), b.keep());
        assert!(at != kept && std::fs::metadata(&at).unwrap().permissions().mode() & 0o777 == 0o700);
        std::fs::create_dir(at.join("in")).unwrap();
        std::fs::write(at.join("in/f"), "x").unwrap();
        std::fs::set_permissions(at.join("in"), PermissionsExt::from_mode(0o500)).unwrap();
        drop(a);
        assert!(!at.exists() && kept.exists());
        // 作ったあとで、リンクに替えられていれば、先のものも消さない
        let c = Made::new(&d, "x").unwrap();
        std::fs::remove_dir(c.path()).unwrap();
        std::os::unix::fs::symlink(&kept, c.path()).unwrap();
        drop(c);
        assert!(kept.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 決めた場所の外・リンクの先・使っているものは、どの関数からも消えない
    #[test]
    fn nothing_outside_the_root_is_removed() {
        let d = dir("out");
        let root = d.join("root");
        let put = |p: PathBuf| {
            std::fs::create_dir_all(p.join("target")).unwrap();
            std::fs::write(p.join("target/CACHEDIR.TAG"), "x").unwrap();
        };
        [root.join("a"), root.join("b/in"), d.join("other"), d.join("rootish")].into_iter().for_each(put);
        std::os::unix::fs::symlink(d.join("other"), root.join("link")).unwrap();
        let (free, used) = (|_: &Path| Ok(false), |_: &Path| Ok(true));
        let up = root.join("a/../../other");
        for p in [&root, &d, &d.join("other"), &d.join("rootish"), &root.join("link"), &up, &root.join("b/in")] {
            assert!(work(&root, p, free).is_err(), "{}", p.display());
        }
        for top in [&root, &d.join("other"), &root.join("link"), &up] {
            assert!(built(&root, top, &top.join("target"), free).is_err(), "{}", top.display());
        }
        let a = root.join("a");
        assert!(built(&root, &a, &root.join("b/in/target"), free).is_err());
        assert!(!built(&root, &a, &a.join("target"), used).unwrap() && !work(&root, &a, used).unwrap());
        // 確かめられないものも消さない
        assert!(work(&root, &a, |_: &Path| bail!("分からない")).is_err());
        assert!(
            [d.join("other"), d.join("rootish"), a.clone(), root.join("b/in")]
                .iter()
                .all(|p| p.join("target").exists())
        );
        assert!(built(&root, &a, &a.join("target"), free).unwrap() && a.exists());
        assert!(work(&root, &a, free).unwrap() && !a.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 渡した範囲の外(上)にあるリポジトリの作業も、消さない
    #[test]
    fn work_of_a_repository_above_is_kept() {
        let d = dir("above");
        let r = d.join("repo");
        let git = |args: &[&str]| crate::worktree::git(&r, args).unwrap();
        for p in ["crates/x/target/CACHEDIR.TAG", "crates/x/target/mine", "src/a.rs", "new/b.rs", "old/c"] {
            std::fs::create_dir_all(r.join(p).parent().unwrap()).unwrap();
            std::fs::write(r.join(p), "x").unwrap();
        }
        std::fs::write(r.join(".gitignore"), "target\nold\n").unwrap();
        git(&["init", "-q"]);
        git(&["add", "src", ".gitignore"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "x"]);
        let free = |_: &Path| Ok(false);
        assert!(work(&r, &r.join("src"), free).is_err(), "管理している");
        assert!(work(&r, &r.join("new"), free).is_err(), "足しただけ");
        let (top, target) = (r.join("crates"), r.join("crates/x/target"));
        git(&["add", "-f", "crates/x/target/mine"]);
        assert!(!built(&d, &top, &target, free).unwrap() && target.exists());
        git(&["rm", "-q", "--cached", "crates/x/target/mine"]);
        // 作業場所(.git がファイル)でも、同じに聞ける
        let w = d.join("wt");
        git(&["worktree", "add", "-q", "--detach", w.to_str().unwrap()]);
        assert!(work(&w, &w.join("src"), free).is_err());
        assert!(built(&d, &top, &target, free).unwrap() && !target.exists());
        // リポジトリそのものの中
        assert!(work(&r.join(".git"), &r.join(".git/objects"), free).is_err());
        git(&["clone", "-q", "--bare", ".", d.join("x.git").to_str().unwrap()]);
        assert!(work(&d.join("x.git"), &d.join("x.git/objects"), free).is_err());
        // 外側のリポジトリだけが管理しているもの
        let inner = r.join("in");
        std::fs::create_dir_all(inner.join("old2")).unwrap();
        std::fs::write(inner.join("old2/c"), "x").unwrap();
        git(&["add", "in/old2/c"]);
        crate::worktree::git(&inner, &["init", "-q"]).unwrap();
        std::fs::write(inner.join(".gitignore"), "old2\n").unwrap();
        assert!(work(&inner, &inner.join("old2"), free).is_err());
        // 名前の大文字と小文字だけが、git の記録と違うもの
        std::fs::rename(r.join("src"), r.join("SRC")).unwrap();
        assert!(work(&r, &r.join("SRC"), free).is_err());
        // 無視しているものは、作業でない
        assert!(work(&r, &r.join("old"), free).unwrap());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 決まった名前のものだけを消す。名前・深さ・親のどれか1つでも違えば断る
    #[test]
    fn only_the_listed_places_are_removed() {
        let d = dir("own");
        let make = |p: &str| {
            let at = d.join(p);
            std::fs::create_dir_all(at.join("in")).unwrap();
            at
        };
        let good = [
            (Own::StepTmp, "blobs/tmp"),
            (Own::Trial, "garenne/trials/aB3xYz"),
            (Own::FarJob, "jobs/0123abcd"),
            (Own::FarSlotGit, "slots/0/.git/hooks"),
            (Own::FarSlot, "slots/0"),
        ];
        let bad = [
            "blobs",
            "blobs/tmp/x",
            "tmp",
            "garenne/trials",
            "garenne/trials/aB3xY",
            "garenne/trials/aB3x-z",
            "trials/aB3xYz",
            "garenne/trials/aB3xYz/in",
            "jobs",
            "jobs/0123abc",
            "jobs/0123ABCD",
            "jobs/.",
            "slots",
            "slots/x",
            "slots/0000",
            "slots/0/.git",
            "slots/0/.git/objects",
            "slots/0/hooks",
            "work",
        ];
        for (what, p) in good {
            let at = make(p);
            // ほかの種類としては、消せない
            for (other, _) in good.iter().filter(|(o, _)| *o != what) {
                assert!(own(&d, &at, *other).is_err() && at.exists(), "{other:?} {p}");
            }
            for b in bad {
                let b = make(b);
                assert!(own(&d, &b, what).is_err() && b.exists(), "{what:?} {}", b.display());
            }
            // 決めた場所の外のものは、名前が合っていても消せない
            assert!(own(&make("elsewhere"), &at, what).is_err() && own(&at, &at, what).is_err());
            own(&d, &at, what).unwrap();
            assert!(!at.exists());
            // リンクに替えられていれば、先のものは残す
            let far = make("far");
            std::os::unix::fs::symlink(&far, &at).unwrap();
            own(&d, &at, what).unwrap();
            assert!(std::fs::symlink_metadata(&at).is_err() && far.join("in").exists());
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// cargo の置き場の、部品の控えだけを消す
    #[test]
    fn only_cargo_units_are_removed() {
        let d = dir("unit");
        let t = d.join("target");
        let make = |p: &str| {
            std::fs::create_dir_all(t.join(p)).unwrap();
            t.join(p)
        };
        let (a, b) = (make("debug/.fingerprint/x-0123456789abcdef"), make("debug/incremental/x-2k3j4h5g6f7d"));
        assert!(unit(&t, &a).is_err(), "cargo の印が無い");
        std::fs::write(t.join("CACHEDIR.TAG"), "x").unwrap();
        for p in [
            "debug",
            "debug/deps/x-0123456789abcdef",
            "debug/incremental",
            "debug/incremental/x",
            "debug/incremental/my-work",
        ] {
            assert!(unit(&t, &make(p)).is_err(), "{p}");
        }
        assert!(unit(&t, &d).is_err() && unit(&t, &t).is_err());
        unit(&t, &a).unwrap();
        unit(&t, &b).unwrap();
        assert!(!a.exists() && !b.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// ファイル1つの関数は、フォルダにも、種類の違うものにも、リンクの先にも効かない
    #[test]
    fn single_files_only() {
        let d = dir("file");
        let write = |n: &str| {
            std::fs::write(d.join(n), n).unwrap();
            d.join(n)
        };
        let (a, b) = (write("a"), write("b"));
        let sub = d.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let link = d.join("link");
        std::os::unix::fs::symlink(&b, &link).unwrap();
        assert!(file(&sub).is_err() && socket(&sub).is_err() && swap(&sub, &d.join("x")).is_err());
        assert!(swap(&a, &sub).is_err() && socket(&a).is_err() && a.exists() && sub.exists());
        file(&link).unwrap();
        assert!(b.exists() && std::fs::symlink_metadata(&link).is_err());
        swap(&a, &b).unwrap();
        assert!(!a.exists() && std::fs::read_to_string(&b).unwrap() == "a");
        assert_eq!(file(&a).unwrap_err().kind(), std::io::ErrorKind::NotFound);
        let s = PathBuf::from(format!("/tmp/gds-{}", std::process::id()));
        drop(std::os::unix::net::UnixListener::bind(&s).unwrap());
        socket(&s).unwrap();
        assert!(!s.exists());
        std::fs::remove_dir_all(&d).unwrap();
    }
}

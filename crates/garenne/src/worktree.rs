//! タスクの worktree の枠(slot)。
//!
//! 枠は `~/garenne/<リポジトリ>/slot-<N>` に置き、片付けで消さずに使い回す(無視しているファイル、つまり
//! node_modules や target などの依存とビルドの結果を、次のタスクがそのまま使えるように)。次のタスクは、
//! 空いていて、追跡しているファイルにも無視していない新しいファイルにも変更の無い枠を選び、そこで新しい
//! ブランチに切り替える。使える枠が無ければ、新しい枠を `git worktree add` で足す。
//!
//! 置き場所の頭は `GARENNE_WORKTREES` で変えられる(既定は `$HOME/garenne`)。git は `GARENNE_GIT`、無ければ
//! `PATH` の `git` を使う。

use anyhow::{Context, Result, bail};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// git を動かして、標準出力(終わりの改行を除く)を返す。失敗したら標準エラーを添えて返す
pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let bin = std::env::var_os("GARENNE_GIT").unwrap_or_else(|| "git".into());
    let out = Command::new(&bin)
        .arg("-C")
        .arg(dir)
        .args(args)
        // 人の設定の言葉に左右されないよう、出力を読むものは英語にする
        .env("LC_ALL", "C")
        // 認証を対話で聞かない(本体は端末を持たないので、聞かれると止まる)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("git を動かせない({})", Path::new(&bin).display()))?;
    if !out.status.success() {
        bail!("git {} が失敗した: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string())
}

/// タスクを立てるリポジトリ
#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    /// 元のチェックアウト(worktree でなく、.git を持つほう)の場所
    pub top: PathBuf,
    /// 枠の置き場所の名前(元のチェックアウトのフォルダの名前)
    pub name: String,
    /// git の共有の置き場所(`.git`)。枠がこのリポジトリのものかを、これで見分ける
    pub common: PathBuf,
}

impl Repo {
    /// `dir` を含むリポジトリ(dir が worktree の中でも、元のチェックアウトを返す)
    pub fn find(dir: &Path) -> Result<Repo> {
        let common = git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .with_context(|| format!("{} は git のリポジトリの中でない", dir.display()))?;
        let common = std::fs::canonicalize(&common).with_context(|| format!("{common} が無い"))?;
        if git(dir, &["rev-parse", "--is-bare-repository"])? == "true" {
            bail!("中身の無いリポジトリ(bare)には、タスクを立てられない");
        }
        // 元のチェックアウトは、共有の置き場所(.git)の親
        if common.file_name().is_none_or(|n| n != ".git") {
            bail!("元のチェックアウトが分からない(git の置き場所が {} にある)", common.display());
        }
        let top = common.parent().context("元のチェックアウトが分からない")?.to_path_buf();
        let name = top.file_name().and_then(|n| n.to_str()).context("リポジトリのフォルダの名前が UTF-8 でない")?;
        Ok(Repo { name: name.to_string(), top: top.clone(), common })
    }

    /// 枠を置くフォルダ。同じ名前の別のリポジトリと重ならないよう、フォルダに元のチェックアウトの場所を
    /// 書いておき、違えば `<名前>-2` などにずらす
    pub fn slots_dir(&self, root: &Path) -> Result<PathBuf> {
        let me = self.top.to_string_lossy().into_owned();
        // 記録や git が返す場所と比べられるよう、リンクをたどった場所にする(/tmp と /private/tmp など)
        std::fs::create_dir_all(root).with_context(|| format!("{} を作れない", root.display()))?;
        let root = &std::fs::canonicalize(root)?;
        for n in 1..100 {
            let dir = if n == 1 { root.join(&self.name) } else { root.join(format!("{}-{n}", self.name)) };
            let mark = dir.join(".garenne-repo");
            match std::fs::read_to_string(&mark) {
                Ok(s) if s.trim_end() == me => return Ok(dir),
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    // 印の無いフォルダに、ほかのものが入っていれば使わない(人が置いたものに混ぜないように)
                    if dir.read_dir().map(|mut d| d.next().is_some()).unwrap_or(false) {
                        continue;
                    }
                    std::fs::create_dir_all(&dir).with_context(|| format!("{} を作れない", dir.display()))?;
                    std::fs::write(&mark, format!("{me}\n"))?;
                    return Ok(dir);
                }
                Err(e) => return Err(e).with_context(|| format!("{} を読めない", mark.display())),
            }
        }
        bail!("{} の下に、枠を置くフォルダを決められない", root.display())
    }

    /// 作るブランチの頭:origin の持ち主(GitHub の `owner/repo` の owner)、無ければ git の user.name
    pub fn branch_owner(&self) -> Option<String> {
        let from_remote = git(&self.top, &["remote", "get-url", "origin"]).ok().and_then(|u| owner_of(&u));
        from_remote
            .or_else(|| git(&self.top, &["config", "user.name"]).ok().map(|n| slug(&n)).filter(|s| !s.is_empty()))
    }

    /// 枝分かれのもと:`base` を指せばそれ、無ければ origin の既定のブランチ、無ければ今のブランチ。
    /// origin があれば先に取ってきて、`origin/<base>` から分ける。返すのは (ブランチの名前, 分ける元)
    pub fn start_point(&self, base: Option<&str>) -> Result<(String, String)> {
        let has_origin = git(&self.top, &["remote", "get-url", "origin"]).is_ok();
        let base = match base {
            Some(b) => b.to_string(),
            None => {
                let head = has_origin
                    .then(|| git(&self.top, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).ok())
                    .flatten()
                    .and_then(|r| r.strip_prefix("origin/").map(str::to_string));
                match head {
                    Some(h) => h,
                    None => git(&self.top, &["symbolic-ref", "--short", "HEAD"]).context("今のブランチが分からない")?,
                }
            }
        };
        if base.starts_with('-') {
            bail!("ブランチの名前に使えない: {base}");
        }
        if has_origin {
            // 取ってこられなくても(ネットワークが無い、など)、手元にある origin のものから分ける
            let _ = git(&self.top, &["fetch", "--quiet", "origin", "--", &base]);
            let remote = format!("origin/{base}");
            if git(&self.top, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{remote}")]).is_ok() {
                return Ok((base, remote));
            }
        }
        git(&self.top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{base}")])
            .with_context(|| format!("分ける元のブランチ {base} が無い"))?;
        Ok((base.clone(), base))
    }

    /// 枠を用意して、新しいブランチ `branch` を `start` から切る。`used` は開いているタスクが使っている枠
    /// (使わない)。使い回せる枠が無ければ、新しい枠を足す。返すのは枠の場所
    pub fn prepare_slot(&self, root: &Path, used: &BTreeSet<PathBuf>, branch: &str, start: &str) -> Result<PathBuf> {
        if git(&self.top, &["check-ref-format", "--branch", branch]).is_err() || branch.starts_with('-') {
            bail!("ブランチの名前に使えない: {branch}");
        }
        if git(&self.top, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{branch}")]).is_ok() {
            bail!("ブランチ {branch} はもうある");
        }
        let dir = self.slots_dir(root)?;
        let mut taken = BTreeSet::new();
        for n in 1.. {
            let slot = dir.join(format!("slot-{n}"));
            if !slot.exists() {
                break;
            }
            taken.insert(n);
            if used.contains(&slot) || !self.reusable(&slot) {
                continue;
            }
            // 使い回す:今の中身のまま(無視しているファイルは残る)、新しいブランチに切り替える
            git(&slot, &["switch", "--quiet", "--no-track", "-c", branch, start])?;
            return Ok(slot);
        }
        let n = (1..).find(|n| !taken.contains(n)).unwrap();
        let slot = dir.join(format!("slot-{n}"));
        let s = slot.to_str().context("枠の場所が UTF-8 でない")?;
        git(&self.top, &["worktree", "add", "--quiet", "--no-track", "-b", branch, s, start])?;
        Ok(slot)
    }

    /// 使い回せる枠か:このリポジトリの worktree で、変更(追跡しているファイルと、無視していない新しいファイル)が
    /// 無く、操作の途中(rebase・merge など)でもない
    fn reusable(&self, slot: &Path) -> bool {
        let mine = git(slot, &["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .ok()
            .and_then(|c| std::fs::canonicalize(c).ok())
            .is_some_and(|c| c == self.common);
        // 枠の中に、さらに git のリポジトリを置いていない(worktree の頭が枠そのもの)
        let top = git(slot, &["rev-parse", "--show-toplevel"])
            .ok()
            .and_then(|t| std::fs::canonicalize(t).ok())
            .zip(std::fs::canonicalize(slot).ok())
            .is_some_and(|(t, s)| t == s);
        let clean = git(slot, &["status", "--porcelain", "--untracked-files=all"]).is_ok_and(|s| s.is_empty());
        let busy = ["rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "BISECT_LOG"]
            .iter()
            .any(|f| {
                git(slot, &["rev-parse", "--path-format=absolute", "--git-path", f])
                    .is_ok_and(|p| Path::new(&p).exists())
            });
        mine && top && clean && !busy
    }
}

/// 枠の置き場所の頭(`GARENNE_WORKTREES`、無ければ `$HOME/garenne`)
pub fn root() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("GARENNE_WORKTREES").map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Ok(p);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).context("HOME が分からない")?;
    Ok(home.join("garenne"))
}

/// git の remote の URL から、持ち主(`owner/repo` の owner)を取り出す
fn owner_of(url: &str) -> Option<String> {
    let path = url.trim_end_matches('/').trim_end_matches(".git");
    // https://host/owner/repo、ssh://git@host/owner/repo、git@host:owner/repo
    let path = path.rsplit_once(':').map(|(a, b)| if a.contains("//") { path } else { b }).unwrap_or(path);
    let mut parts = path.rsplit('/');
    let _repo = parts.next()?;
    let owner = parts.next()?;
    let s = slug(owner);
    (!s.is_empty()).then_some(s)
}

/// ブランチの名前に使う形(英小文字・数字・- だけ。続く - は1つにまとめ、40 文字まで)
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    out.trim_end_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_comes_from_the_remote_url() {
        assert_eq!(owner_of("https://github.com/shiroinock/garenne.git").as_deref(), Some("shiroinock"));
        assert_eq!(owner_of("git@github.com:shiroinock/garenne.git").as_deref(), Some("shiroinock"));
        assert_eq!(owner_of("ssh://git@github.com/Shiroinock/garenne").as_deref(), Some("shiroinock"));
        assert_eq!(owner_of("garenne"), None);
    }

    #[test]
    fn slug_keeps_ascii_words() {
        assert_eq!(slug("Fix the Task cleanup!"), "fix-the-task-cleanup");
        assert_eq!(slug("タスクの片付け"), "");
        assert_eq!(slug("片付け: cleanup 2"), "cleanup-2");
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-wt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(&d).unwrap()
    }

    fn repo(dir: &Path) -> Repo {
        let top = dir.join("proj");
        std::fs::create_dir_all(&top).unwrap();
        for args in [
            &["init", "--quiet", "-b", "main"][..],
            &["config", "user.name", "Tester"],
            &["config", "user.email", "t@example.com"],
            &["config", "commit.gpgsign", "false"],
        ] {
            git(&top, args).unwrap();
        }
        std::fs::write(top.join(".gitignore"), "deps/\n").unwrap();
        std::fs::write(top.join("a.txt"), "a\n").unwrap();
        git(&top, &["add", "."]).unwrap();
        git(&top, &["commit", "--quiet", "-m", "first"]).unwrap();
        Repo::find(&top).unwrap()
    }

    #[test]
    fn slots_are_reused_with_their_ignored_files() {
        let d = scratch("reuse");
        let r = repo(&d);
        assert_eq!(r.name, "proj");
        // worktree の中からでも、元のチェックアウトが分かる
        let root = d.join("slots");
        let (base, start) = r.start_point(None).unwrap();
        assert_eq!((base.as_str(), start.as_str()), ("main", "main"));
        assert_eq!(r.branch_owner().as_deref(), Some("tester"));

        let s1 = r.prepare_slot(&root, &BTreeSet::new(), "tester/one-aaaa", &start).unwrap();
        assert_eq!(s1, root.join("proj/slot-1"));
        assert_eq!(Repo::find(&s1).unwrap(), r);
        assert_eq!(git(&s1, &["branch", "--show-current"]).unwrap(), "tester/one-aaaa");
        // 依存(無視しているファイル)を置く
        std::fs::create_dir_all(s1.join("deps")).unwrap();
        std::fs::write(s1.join("deps/lib"), "built\n").unwrap();

        // 使っている枠は使わず、新しい枠を足す
        let used: BTreeSet<PathBuf> = [s1.clone()].into();
        let s2 = r.prepare_slot(&root, &used, "tester/two-bbbb", &start).unwrap();
        assert_eq!(s2, root.join("proj/slot-2"));

        // 空いた枠は、依存を残したまま使い回す
        let s = r.prepare_slot(&root, &[s2.clone()].into(), "tester/three-cccc", &start).unwrap();
        assert_eq!(s, s1);
        assert_eq!(git(&s1, &["branch", "--show-current"]).unwrap(), "tester/three-cccc");
        assert_eq!(std::fs::read_to_string(s1.join("deps/lib")).unwrap(), "built\n");

        // 変更の残る枠(無視していない新しいファイル)は使い回さない
        std::fs::write(s1.join("new.txt"), "x\n").unwrap();
        let s3 = r.prepare_slot(&root, &[s2.clone()].into(), "tester/four-dddd", &start).unwrap();
        assert_eq!(s3, root.join("proj/slot-3"));

        // 同じブランチは作り直さない
        let err = r.prepare_slot(&root, &BTreeSet::new(), "tester/four-dddd", &start).unwrap_err();
        assert!(err.to_string().contains("もうある"), "{err:#}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_same_named_repo_gets_its_own_folder() {
        let d = scratch("names");
        let a = repo(&d.join("a"));
        let b = repo(&d.join("b"));
        let root = d.join("slots");
        assert_eq!(a.slots_dir(&root).unwrap(), root.join("proj"));
        assert_eq!(b.slots_dir(&root).unwrap(), root.join("proj-2"));
        assert_eq!(a.slots_dir(&root).unwrap(), root.join("proj"));
        let _ = std::fs::remove_dir_all(&d);
    }
}

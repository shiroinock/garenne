//! worktree で共用しているもの(元のチェックアウトの `.git/config` と、既定ブランチの位置)が、段のあいだに変わっていないかを見る。
//!
//! エージェントの git の包み([`crate::git_gate`])は、ファイルを直に書くもの・hook の中・場所を直に指した git を止められない。
//! すり抜けたものは、ここで見つけて知らせる。勝手には戻さない(人が変えたのかもしれないため)。

use crate::worktree::git;
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::Path;

/// ある時の様子
pub(crate) struct Shared {
    /// 共用の設定(名前ごとの値)。ふだんの仕事で変わるもの([`crate::git_gate::harmless`])は除く
    config: BTreeMap<String, Vec<String>>,
    /// 既定ブランチと、手元のものと origin のものの位置
    base: String,
    local: Option<String>,
    remote: Option<String>,
}

impl Shared {
    pub(crate) fn look(dir: &Path, base: &str) -> Result<Shared> {
        let common = git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let file = format!("{common}/config");
        let mut config: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for one in git(dir, &["config", "--file", &file, "--null", "--list"])?.split('\0').filter(|l| !l.is_empty()) {
            let (key, value) = one.split_once('\n').unwrap_or((one, ""));
            if !crate::git_gate::harmless(key) {
                config.entry(key.into()).or_default().push(value.into());
            }
        }
        let at = |name: String| git(dir, &["rev-parse", "--verify", "--quiet", &name]).ok();
        Ok(Shared {
            config,
            base: base.into(),
            local: at(format!("refs/heads/{base}")),
            remote: at(format!("refs/remotes/origin/{base}")),
        })
    }

    /// 前の様子 `self` から変わったもの。値は、ログインの情報が入りうるので載せない。既定ブランチが先へ進んだだけ
    /// (ほかの PR のマージを取り込んだ)なら、変わったとはみなさない
    pub(crate) fn changed(&self, dir: &Path, now: &Shared) -> Vec<String> {
        let keys: std::collections::BTreeSet<&String> = self.config.keys().chain(now.config.keys()).collect();
        let differs = keys.into_iter().filter(|k| self.config.get(*k) != now.config.get(*k));
        let mut out: Vec<String> = differs.map(|k| format!("設定 {}", crate::visible_line(k))).collect();
        let follows = |old: &str, new: &str| git(dir, &["merge-base", "--is-ancestor", old, new]).is_ok();
        let ahead = |old: &Option<String>, new: &Option<String>| match (old, new) {
            (Some(o), Some(n)) => o == n || follows(o, n),
            // 前に無かったものができるのは、初めて取ってきたとき
            (None, _) => true,
            (Some(_), None) => false,
        };
        if !ahead(&self.remote, &now.remote) {
            out.push(format!("origin/{} の位置", self.base));
        }
        // 手元のものは、origin にあるところまでしか進まない
        let known = |l: &str| now.remote.as_ref().is_none_or(|r| l == r || follows(l, r));
        let moved = self.local != now.local && now.local.as_deref().is_some_and(|l| !known(l));
        if !ahead(&self.local, &now.local) || moved {
            out.push(format!("手元の {} の位置", self.base));
        }
        out
    }
}

/// 窓口に伝える文
pub(crate) fn told(task: &str, step: &str, repo: &str, changed: &[String]) -> String {
    format!(
        "タスク {task} の段 {step} を流しているあいだに、worktree で共用しているもの({})が変わった:{}。\n\
         段の中の試しが書き換えたのかもしれないが、人やほかのタスクが変えたのかもしれない。段は、確かめられなかったものとして止めた。\n\
         送り先が違うまま push・マージすると、別のところへ行く。いまの値を `git -C '{}' config --show-origin --list` で見て、\
         戻すかを決める(本体は戻さない)。",
        crate::visible_line(repo),
        changed.join("・"),
        crate::visible_line(repo),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_worktrees_share_is_watched() {
        let d = std::env::temp_dir().join(format!("garenne shared {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let run = |dir: &Path, args: &[&str]| {
            git(dir, &[&["-c", "user.name=t", "-c", "user.email=t@example.com"], args].concat()).unwrap()
        };
        run(&d, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        run(&d, &["init", "-q", "-b", "main", "r"]);
        let r = d.join("r");
        run(&r, &["commit", "-q", "--allow-empty", "-m", "1"]);
        run(&r, &["remote", "add", "origin", d.join("origin.git").to_str().unwrap()]);
        run(&r, &["push", "-q", "origin", "main"]);
        run(&r, &["worktree", "add", "-q", "-b", "work", "../w"]);
        let w = d.join("w");
        let look = || Shared::look(&w, "main").unwrap();
        let since = |old: &Shared| old.changed(&w, &look());
        let old = look();
        // ふだんの仕事:commit・追跡の設定・push と、ほかの PR のマージの取り込み
        run(&w, &["commit", "-q", "--allow-empty", "-m", "2"]);
        run(&w, &["push", "-q", "-u", "origin", "work"]);
        run(&w, &["push", "-q", "origin", "work:main"]);
        run(&r, &["merge", "-q", "--ff-only", "work"]);
        assert_eq!(since(&old), Vec::<String>::new());
        // 送り先と、設定
        let old = look();
        run(&w, &["remote", "set-url", "origin", "/tmp/x"]);
        run(&w, &["config", "url./tmp/x.insteadOf", "https://token@example.com/"]);
        assert_eq!(since(&old), ["設定 remote.origin.url", "設定 url./tmp/x.insteadof"]);
        // push していない commit が載る・巻き戻る
        let old = look();
        run(&r, &["commit", "-q", "--allow-empty", "-m", "3"]);
        assert_eq!(since(&old), ["手元の main の位置"]);
        let old = look();
        run(&r, &["reset", "-q", "--hard", "HEAD~2"]);
        run(&r, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert_eq!(since(&old), ["origin/main の位置", "手元の main の位置"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}

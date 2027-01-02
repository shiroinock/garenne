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
    /// 既定ブランチ(手元の `origin/HEAD` から。無ければ、位置は比べない)と、手元のものと origin のものの位置
    base: Option<String>,
    local: Option<String>,
    remote: Option<String>,
}

impl Shared {
    /// `since` は前の様子。同じブランチの位置を見る(段のあいだに `origin/HEAD` が替わっても、比べられるように)
    pub(crate) fn look(dir: &Path, since: Option<&Shared>) -> Result<Shared> {
        // origin には聞かない(聞くと、取ってきて、見ているものが動く)。タスクの分けた元は、ほかのタスクの作業のブランチの
        // こともあるので使わない
        let base = match since {
            Some(s) => s.base.clone(),
            None => crate::worktree::Repo::find(dir)?.default_tip(true).ok().map(|t| t.branch),
        };
        let common = git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let file = format!("{common}/config");
        let mut config: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for one in git(dir, &["config", "--file", &file, "--null", "--list"])?.split('\0').filter(|l| !l.is_empty()) {
            let (key, value) = one.split_once('\n').unwrap_or((one, ""));
            if !crate::git_gate::harmless(key) {
                config.entry(key.into()).or_default().push(value.into());
            }
        }
        let at = |under: &str| {
            let name = format!("{under}/{}", base.as_ref()?);
            git(dir, &["rev-parse", "--verify", "--quiet", &name]).ok()
        };
        let (local, remote) = (at("refs/heads"), at("refs/remotes/origin"));
        Ok(Shared { config, base, local, remote })
    }

    /// 前の様子 `self` から変わったもの。値は、ログインの情報が入りうるので載せない。既定ブランチが先へ進んだだけ
    /// (ほかの PR のマージを取り込んだ)なら、変わったとはみなさない
    pub(crate) fn changed(&self, dir: &Path, now: &Shared) -> Vec<String> {
        let keys: std::collections::BTreeSet<&String> = self.config.keys().chain(now.config.keys()).collect();
        // `git submodule update --init` は、初めてのときに `submodule.<名前>.url` などを写す
        let first = |k: &str| k.starts_with("submodule.") && !self.config.contains_key(k);
        let differs = keys.into_iter().filter(|k| self.config.get(*k) != now.config.get(*k) && !first(k));
        // 名前にも、URL が入ることがある(`url.<base>.insteadOf`)
        let shown = |k: &String| format!("設定 {}", crate::visible_line(&crate::worktree::without_login(k)));
        let mut out: Vec<String> = differs.map(shown).collect();
        let Some(base) = &self.base else { return out };
        let follows = |old: &str, new: &str| git(dir, &["merge-base", "--is-ancestor", old, new]).is_ok();
        let ahead = |old: &Option<String>, new: &Option<String>| match (old, new) {
            (Some(o), Some(n)) => o == n || follows(o, n),
            // 前に無かったものができるのは、初めて取ってきたとき
            (None, _) => true,
            (Some(_), None) => false,
        };
        if !ahead(&self.remote, &now.remote) {
            out.push(format!("origin/{base} の位置"));
        }
        // 手元のものは、origin にあるところまでしか進まない
        let known = |l: &str| now.remote.as_ref().is_none_or(|r| l == r || follows(l, r));
        let moved = self.local != now.local && now.local.as_deref().is_some_and(|l| !known(l));
        if !ahead(&self.local, &now.local) || moved {
            out.push(format!("手元の {base} の位置"));
        }
        out
    }
}

/// 窓口に伝える文
pub(crate) fn told(task: &str, step: &str, repo: &str, changed: &[String]) -> String {
    format!(
        "タスク {task} の段 {step} を流しているあいだに、worktree で共用しているもの({})が変わった:{}。\n\
         段の中の試しが書き換えたのかもしれないが、人やほかのタスクが変えたのかもしれない。段は、確かめられなかったものとして止めた。\n\
         送り先が違うまま push・マージすると、別のところへ行く。変わった名前の値を `git -C '{}' config --get-all <名前>` で見て、\
         戻すかを決める(本体は戻さない)。値には、ログインの情報が入っていることがある。",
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
        let d = std::env::temp_dir().join(format!("garenne git drift {}", std::process::id()));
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
        run(&r, &["remote", "set-head", "origin", "main"]);
        let look = || Shared::look(&w, None).unwrap();
        let since = |old: &Shared| old.changed(&w, &Shared::look(&w, Some(old)).unwrap());
        let old = look();
        // ふだんの仕事:commit・追跡の設定・push と、ほかの PR のマージの取り込み
        run(&w, &["commit", "-q", "--allow-empty", "-m", "2"]);
        run(&w, &["push", "-q", "-u", "origin", "work"]);
        run(&w, &["config", "submodule.lib.url", "https://example.com/lib"]);
        run(&w, &["push", "-q", "origin", "work:main"]);
        run(&r, &["merge", "-q", "--ff-only", "work"]);
        assert_eq!(since(&old), Vec::<String>::new());
        // 送り先と、設定
        let old = look();
        run(&w, &["remote", "set-url", "origin", "/tmp/x"]);
        run(&w, &["config", "url.https://me:token@example.com/.insteadOf", "https://token@example.com/"]);
        run(&w, &["config", "submodule.lib.url", "/tmp/x"]);
        let what = since(&old);
        assert_eq!(what[..2], ["設定 remote.origin.url", "設定 submodule.lib.url"]);
        assert!(what.len() == 3 && what[2].contains("example.com") && !what[2].contains("token"), "{what:?}");
        // push していない commit が載る・巻き戻る
        let old = look();
        run(&r, &["commit", "-q", "--allow-empty", "-m", "3"]);
        assert_eq!(since(&old), ["手元の main の位置"]);
        let old = look();
        run(&r, &["reset", "-q", "--hard", "HEAD~2"]);
        run(&r, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert_eq!(since(&old), ["origin/main の位置", "手元の main の位置"]);
        // 見ているブランチの記録ごと消えても、気付く
        let old = look();
        run(&r, &["remote", "set-head", "origin", "-d"]);
        run(&r, &["update-ref", "-d", "refs/remotes/origin/main"]);
        assert_eq!(since(&old), ["origin/main の位置"]);
        let _ = std::fs::remove_dir_all(&d);
    }
}

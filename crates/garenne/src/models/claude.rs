//! Claude Code のモデルについて、garenne が知っていること。Claude Code の仕様が変わったら、直すのはここ
//! (2.1.358 で確かめた)。

use super::{Env, Maker, bare, parts, var};
use std::path::{Path, PathBuf};

pub struct Claude;

/// `cwd` が worktree の一番上なら、元のチェックアウト(`.git` は `gitdir: <元>/.git/worktrees/<名前>` と書いたファイル)
fn main_checkout(cwd: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(cwd.join(".git")).ok()?;
    let dir = Path::new(text.strip_prefix("gitdir:")?.trim());
    let (all, git) = (dir.parent()?, dir.ancestors().nth(2)?);
    (all.file_name()? == "worktrees" && git.file_name()? == ".git").then(|| git.parent().map(PathBuf::from))?
}

impl Maker for Claude {
    /// ID は `claude-opus-5-6` の形
    fn prefix(&self) -> &'static str {
        "claude-"
    }

    /// 系列の名前(`opus`)を `--model` でそのまま受け付け、自分で最新のものにする。モデルの一覧を出すコマンドは無い
    fn list(&self, _: Env) -> Option<anyhow::Result<Vec<String>>> {
        None
    }

    /// 設定の `model` のほかは読まない。優先順位をぜんぶはまねしない(違うことがあると、知らせる文に書く。実際のものは hook で届く)。worktree では、元のチェックアウトの `settings.local.json` も効く
    fn default_model(&self, env: Env, cwd: &Path) -> Option<(String, String)> {
        let json = |p: PathBuf| {
            let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
            Some((v["model"].as_str()?.to_string(), p.display().to_string()))
        };
        // リポジトリの中のフォルダから始めたときは、根の設定も効く
        let root = cwd.ancestors().find(|d| d.join(".git").exists()).unwrap_or(cwd);
        let user = var(env, "CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| var(env, "HOME").map(|h| PathBuf::from(h).join(".claude")));
        var(env, "ANTHROPIC_MODEL")
            .map(|m| (m, "環境変数 ANTHROPIC_MODEL".into()))
            .or_else(|| json(cwd.join(".claude/settings.local.json")))
            .or_else(|| json(root.join(".claude/settings.local.json")))
            .or_else(|| json(main_checkout(root)?.join(".claude/settings.local.json")))
            .or_else(|| json(cwd.join(".claude/settings.json")))
            .or_else(|| json(root.join(".claude/settings.json")))
            .or_else(|| json(user?.join("settings.json")))
    }

    /// 答えの JSON(`result`)の `modelUsage` を読む。手伝いに使った小さいモデルも並ぶので、頼んだ系列のもの、無ければ
    /// いちばん多く書いたものにする
    fn used(&self, result: &serde_json::Value, asked: Option<&str>) -> Option<String> {
        let all = result["modelUsage"].as_object()?;
        // ID で固定したときは、その系列
        let family = asked.map(|a| parts(self, a).map_or_else(|| bare(a).to_string(), |(f, _)| f));
        let same = |id: &str| family.is_some() && parts(self, id).map(|(f, _)| f) == family;
        let wrote = |v: &serde_json::Value| v["outputTokens"].as_u64().unwrap_or(0);
        Some(all.iter().max_by_key(|(id, v)| (same(id), wrote(v)))?.0.clone())
    }
}

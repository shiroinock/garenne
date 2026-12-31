//! Claude Code のモデルについて、garenne が知っていること。Claude Code の仕様が変わったら、直すのはここ
//! (2.1.358 で確かめた)。

use super::{Env, Maker, bare, parts, var};
use std::path::PathBuf;

pub struct Claude;

impl Maker for Claude {
    /// ID は `claude-opus-5-6` の形
    fn prefix(&self) -> &'static str {
        "claude-"
    }

    /// 系列の名前(`opus`)を `--model` でそのまま受け付け、自分で最新のものにする。モデルの一覧を出すコマンドは無い
    fn list(&self, _: Env) -> Option<anyhow::Result<Vec<String>>> {
        None
    }

    /// 設定の `model` のほかは読まない
    fn default_model(&self, env: Env, cwd: &std::path::Path) -> Option<(String, String)> {
        let json = |p: PathBuf| {
            let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
            Some((v["model"].as_str()?.to_string(), p.display().to_string()))
        };
        let user = var(env, "CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| var(env, "HOME").map(|h| PathBuf::from(h).join(".claude")));
        var(env, "ANTHROPIC_MODEL")
            .map(|m| (m, "環境変数 ANTHROPIC_MODEL".into()))
            .or_else(|| json(cwd.join(".claude/settings.local.json")))
            .or_else(|| json(cwd.join(".claude/settings.json")))
            .or_else(|| json(user?.join("settings.json")))
    }

    /// 答えの JSON(`result`)の `modelUsage` を読む。手伝いに使った小さいモデルも並ぶので、頼んだ系列のもの、無ければ
    /// いちばん多く書いたものにする
    fn used(&self, result: &serde_json::Value, asked: Option<&str>) -> Option<String> {
        let all = result["modelUsage"].as_object()?;
        let same = |id: &str| asked.is_some_and(|a| parts(self, id).is_some_and(|(f, _)| f == bare(a)));
        let wrote = |v: &serde_json::Value| v["outputTokens"].as_u64().unwrap_or(0);
        Some(all.iter().max_by_key(|(id, v)| (same(id), wrote(v)))?.0.clone())
    }
}

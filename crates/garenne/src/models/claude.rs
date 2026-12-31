//! Claude Code のモデルについて、garenne が知っていること。Claude Code の仕様が変わったら、直すのはここ
//! (2.1.358 で確かめた)。

use super::{Env, Maker, bare, parts};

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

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

    /// 答えの JSON(`result`)の `modelUsage` を読む。手伝いに使った小さいモデルも並び、どれが答えを書いたかは書いてないので、
    /// 頼んだ ID か系列のものが1つに決まるときと、1つしか無いときだけ答える(多く書いたものを、答えたものとみなさない)
    fn used(&self, result: &serde_json::Value, asked: Option<&str>) -> Option<String> {
        let all: Vec<&String> = result["modelUsage"].as_object()?.keys().collect();
        let only = |ids: Vec<&String>| (ids.len() == 1).then(|| ids[0].clone());
        let Some(asked) = asked.map(bare) else { return only(all) };
        // ID で固定したときは、その系列
        let family = parts(self, asked).map_or_else(|| asked.to_string(), |(f, _)| f);
        let of = |test: &dyn Fn(&str) -> bool| all.iter().copied().filter(|id| test(id)).collect::<Vec<_>>();
        only(of(&|id| bare(id) == asked))
            .or_else(|| only(of(&|id| parts(self, id).is_some_and(|(f, _)| f == family))))
            .or_else(|| only(all.clone()))
    }
}

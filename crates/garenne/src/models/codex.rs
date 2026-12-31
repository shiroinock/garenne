//! Codex のモデルについて、garenne が知っていること。Codex の仕様が変わったら、直すのはここ(0.180.0 で確かめた)。

use super::{Env, Maker, var};
use anyhow::{Context, Result};
use std::path::PathBuf;

pub struct Codex;

fn home(env: Env) -> Option<PathBuf> {
    crate::session::codex_home(var(env, "CODEX_HOME"), var(env, "HOME")).map(PathBuf::from)
}

fn read(env: Env) -> Result<Vec<String>> {
    let at = home(env).context("Codex の設定の場所が決まらない(HOME か CODEX_HOME が要る)")?.join("models_cache.json");
    let what = || {
        format!(
            "Codex のモデルの一覧 {} を読めない(`codex` を1度開くと新しくなる。すぐに始めるなら、バージョン付きの ID を書く)",
            at.display()
        )
    };
    let text = std::fs::read(&at).with_context(what)?;
    let v: serde_json::Value =
        serde_json::from_slice(&text).map_err(|_| anyhow::anyhow!("JSON でない")).with_context(what)?;
    let all = v["models"].as_array().context("models が無い").with_context(what)?;
    // 選ぶ画面に出さないものは除く
    let shown = all.iter().filter(|m| m["visibility"] != "hide").filter_map(|m| m["slug"].as_str());
    Ok(shown.map(String::from).collect())
}

impl Maker for Codex {
    /// ID は `gpt-6.2-sol` の形
    fn prefix(&self) -> &'static str {
        "gpt-"
    }

    /// 系列の名前を受け付けないので、Codex が書く `models_cache.json` を読む
    fn list(&self, env: Env) -> Option<Result<Vec<String>>> {
        Some(read(env))
    }

    /// 作業フォルダの設定と、ユーザーの設定だけを見る(信用していないフォルダの設定は使われないなど、違うことがあると、
    /// 知らせる文に書く。実際のものは hook で届く)
    fn default_model(&self, env: Env, cwd: &std::path::Path) -> Option<(String, String)> {
        let read = |p: PathBuf| {
            let t: toml::Table = toml::from_str(&std::fs::read_to_string(&p).ok()?).ok()?;
            // 選んだプロファイルに書いてあれば、そちら
            let chosen = t.get("profile").and_then(|n| t.get("profiles")?.get(n.as_str()?)?.get("model"));
            Some((chosen.or_else(|| t.get("model"))?.as_str()?.to_string(), p.display().to_string()))
        };
        read(cwd.join(".codex/config.toml")).or_else(|| read(home(env)?.join("config.toml")))
    }

    /// 答えには書かれない(始めるときに決めたものを使う)
    fn used(&self, _: &serde_json::Value, _: Option<&str>) -> Option<String> {
        None
    }
}

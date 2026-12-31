//! Codex のモデルについて、garenne が知っていること。Codex の仕様が変わったら、直すのはここ(0.180.0 で確かめた)。

use super::{Env, Maker, var};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;

pub struct Codex;

fn home(env: Env) -> Option<PathBuf> {
    crate::session::codex_home(var(env, "CODEX_HOME"), var(env, "HOME")).map(PathBuf::from)
}

fn read(env: Env) -> Result<Vec<String>> {
    let home = home(env).context("Codex の設定の場所が決まらない(HOME か CODEX_HOME が要る)")?;
    // 作業フォルダによって違う所を指すので、Codex が見るものと同じか分からない
    if !home.is_absolute() {
        bail!("CODEX_HOME が絶対パスでないので、Codex のモデルの一覧を読めない: {}", home.display());
    }
    let at = home.join("models_cache.json");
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
    // Codex の選ぶ画面に出るのは list だけ(ほかに hide と none がある)
    let shown = all.iter().filter(|m| m["visibility"] == "list").filter_map(|m| m["slug"].as_str());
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

    /// 答えには書かれない(始めるときに決めたものと、`rerouted` を使う)
    fn used(&self, _: &serde_json::Value, _: Option<&str>) -> Option<String> {
        None
    }

    /// 途中で別のモデルに替えると、標準エラーに `model rerouted: 前 -> 後` の行が出る。標準エラーには、読んだファイルの中身も
    /// 混ざるので、頼んだものから順にたどれる行だけを使う
    fn rerouted(&self, log: &str, sent: &str) -> Option<String> {
        let mut now = sent;
        for l in log.lines() {
            let Some((from, to)) = l.strip_prefix("model rerouted: ").and_then(|l| l.split_once(" -> ")) else {
                continue;
            };
            if from == now {
                now = to.trim_end();
            }
        }
        (now != sent).then(|| now.to_string())
    }
}

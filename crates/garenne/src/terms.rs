//! 使わないと決めた言葉が、人への質問に無いかを、外のコマンド(term-check)に聞く。
//!
//! コマンドと言葉の一覧の場所は、`$XDG_CONFIG_HOME/garenne/terms.toml` に人が書く。無ければ、検査しない。判定はコマンドがする。garenne は、
//! 一覧も、言葉の見分け方も持たない。呼ぶのは、サーバーが質問を受け取る所だけ。

use crate::proto::{Op, TaskAct};
use crate::setup::{Feature, Step, made};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 時間で決めるわけ:止まったコマンドは、待っても終わるか分からない。ふつうは 0.3 秒もかからない
const WAIT: Duration = Duration::from_secs(5);

/// 読む答えの長さ。途中で切れると、見つかったのに判定できないことになるので、質問の長さの上限より、ずっと長くする
const MAX: u64 = 4 << 20;

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Setting {
    /// term-check の実行ファイル
    command: String,
    /// 使わない言葉の一覧(Markdown)
    list: String,
}

pub fn setup() -> Feature {
    Feature {
        id: "terms".into(),
        name: "人への質問の、言葉の検査".into(),
        files: vec!["terms.toml".into()],
        data: vec![],
        by_hand: None,
        made: vec![made(
            "command",
            "term-check のコマンド",
            "設定に `command` で書いた場所",
            "`nix build` の `--out-link` で作ったリンクなら、リンクを消す(中身は、次の Nix の掃除で消える)。言葉の一覧は、ほかでも使っているなら消さない。",
        )],
    }
}

/// 用意の手順(`docs/setup/terms.md` に書き出す)
pub const STEPS: &[Step] = &[
    Step {
        makes: &["command"],
        how: "検査のコマンドを作る。リンクの場所は、消えないところなら、どこでもよい。

```sh
nix build github:shiroinock/agent-plugins#term-check --out-link ~/.local/share/term-check
```",
    },
    Step {
        makes: &["terms.toml"],
        how: "`~/.config/garenne/terms.toml` に、コマンドと、使わない言葉の一覧の場所を書く。一覧は `- 言葉 → 代わり` を並べた Markdown。次の質問から検査する。

```toml
command = \"~/.local/share/term-check/bin/term-check\"
list = \"~/.claude/terms.md\"
```",
    },
];

/// 設定に書いてある、コマンドの場所
pub fn places(text: &str) -> Vec<String> {
    let set = toml::from_str::<Setting>(text).ok();
    set.map(|s| s.command).filter(|c| crate::setup::is_path(c)).into_iter().collect()
}

/// 人への質問なら、使わない言葉が無いかを見る。あれば、代わりの言葉を示して断る。判定できなければ、質問は通し、そのわけを返す
pub async fn check(op: &Op, data: &Path) -> Result<Option<String>> {
    let parts = texts(op);
    let Some(path) = crate::config_dir().map(|d| d.join("terms.toml")).filter(|_| !parts.is_empty()) else {
        return Ok(None);
    };
    let text = match crate::read_setting(&path) {
        Ok(Some(t)) => t,
        Ok(None) => return Ok(None),
        Err(e) => return Ok(Some(told(&format!("設定の terms.toml を{e:#}")))),
    };
    let data = data.to_path_buf();
    let asked = {
        let input = joined(&parts);
        tokio::task::spawn_blocking(move || ask(&text, &input, &data)).await?
    };
    match asked {
        Err(why) => Ok(Some(told(&format!("{why:#}")))),
        Ok(found) if found.is_empty() => Ok(None),
        Ok(found) => {
            let line = |f: &Found| format!("- {}の「{}」→ {}", place(&parts, f.start), f.term, f.instead);
            bail!(
                "質問を出していない。使わないと決めた言葉がある:\n{}\n書き直して、もう一度聞く。言葉そのものを指すときは、その言葉だけを「」で引用する",
                found.iter().map(line).collect::<Vec<_>>().join("\n")
            )
        }
    }
}

fn told(why: &str) -> String {
    let why: String = crate::visible_line(why).chars().take(300).collect();
    format!("言葉の検査ができなかった({why})")
}

/// 人が読む文と、その項目の名前。人への質問でなければ、空
fn texts(op: &Op) -> Vec<(&'static str, String)> {
    let own = |v: Vec<(&'static str, &String)>| v.into_iter().map(|(n, t)| (n, t.clone())).collect();
    match op {
        Op::Ask { question, background, detail, blocks, choices, effects, .. } => own([("質問", question)]
            .into_iter()
            .chain(choices.iter().map(|c| ("選択肢", c)))
            .chain(effects.iter().map(|e| ("効果", e)))
            .chain(blocks.iter().map(|b| ("止まるもの", b)))
            .chain(background.iter().map(|b| ("背景", b)))
            .chain(detail.iter().map(|d| ("くわしいこと", d)))
            .collect()),
        Op::AskPermit { draft, .. } => draft.texts().map(|(n, t)| (n, t.to_string())).into(),
        // ワークフローが止まったことを人に聞く文(`garenne task word`)
        Op::TaskAct { act: TaskAct::Word { question, body, .. }, .. } => own(vec![("質問", question), ("説明", body)]),
        _ => Vec::new(),
    }
}

/// 項目のあいだ。段落を分けて、前の項目の言葉とつながらないように
const GAP: &str = "\n\n";

/// 1回で聞けるように、1つの文にする
fn joined(parts: &[(&'static str, String)]) -> String {
    parts.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join(GAP)
}

/// 先頭から `at` 文字目が、どの項目か
fn place(parts: &[(&'static str, String)], at: usize) -> &'static str {
    let mut end = 0;
    for (name, t) in parts {
        end += t.chars().count() + GAP.len();
        if at < end {
            return name;
        }
    }
    parts.last().map_or("", |(n, _)| n)
}

#[derive(Deserialize)]
struct Found {
    term: String,
    instead: String,
    /// 文字の位置(バイトではない)
    start: usize,
}

/// コマンドに聞く。判定できなければ、そのわけ
fn ask(setting: &str, input: &str, data: &Path) -> Result<Vec<Found>> {
    #[derive(Deserialize)]
    struct Answer {
        findings: Vec<Found>,
    }
    let set: Setting = toml::from_str(setting).context("terms.toml の形が違う")?;
    let (command, list) = (home(&set.command)?, home(&set.list)?);
    if !command.is_file() {
        bail!("コマンドが無い:{}", command.display());
    }
    let mut cmd = std::process::Command::new(command);
    cmd.arg("--terms").arg(list).arg("--json");
    let a = crate::auth::ask_with(cmd, input.as_bytes(), data, crate::auth::Limit::new(WAIT).long(MAX))
        .map_err(anyhow::Error::msg)?;
    // 0 は無い、1 はある、ほかは判定できない
    let found = serde_json::from_slice::<Answer>(&a.out).map(|v| v.findings);
    match (a.code, found) {
        (Some(0), Ok(v)) if v.is_empty() => Ok(v),
        (Some(1), Ok(v)) if !v.is_empty() => Ok(v),
        (Some(0 | 1), _) => bail!("コマンドの答えの形が違う"),
        (code, _) => {
            let code = code.map_or("シグナル".into(), |c| c.to_string());
            bail!("コマンドが失敗した(終了コード {code}):{}", String::from_utf8_lossy(&a.err).trim())
        }
    }
}

fn home(path: &str) -> Result<PathBuf> {
    let full = match path.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var_os("HOME").context("HOME が無い")?).join(rest),
        None => path.into(),
    };
    if !full.is_absolute() {
        bail!("場所は、絶対パスか ~/ で書く:{path}");
    }
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finding_is_told_by_the_item_it_is_in() {
        let parts = vec![("質問", "色は".to_string()), ("選択肢", "赤".to_string()), ("背景", "長い話".to_string())];
        let all = joined(&parts);
        for (word, name) in [("色", "質問"), ("赤", "選択肢"), ("長い", "背景"), ("話", "背景")] {
            let at = all[..all.find(word).unwrap()].chars().count();
            assert_eq!(place(&parts, at), name, "{word}");
        }
    }
}

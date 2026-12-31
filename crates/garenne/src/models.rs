//! 設定や頼みに書いたモデルの名前を、いま使うモデルにする。
//!
//! 書けるのは、系列の名前(Claude Code の `opus`・`fable`、Codex の `sol`・`astra` など)か、バージョン付きの ID
//! (`claude-opus-5-6`・`gpt-6.2-sol`)。系列からの解決は、始めるたびに行う(新しいモデルが出ても、設定を書き直さずに済むように)。
//!
//! - Claude Code:系列の名前をそのまま `--model` に渡す。どのモデルになったかは、始まったあとに hook と答えの JSON で分かる。
//! - Codex:系列の名前を受け付けないので、Codex が書く `models_cache.json` から、その系列でいちばん新しいものを選ぶ。読めなければ
//!   始めない(古いモデルで黙って始めない)。
//!
//! 系列の名前の一覧は持たない(新しい系列が出るたびに、書き足すことになるので)。

use crate::profile::Profiles;
use crate::session::Agent;
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

/// 長い文脈の指定(`opus[1m]`)を除いた名前
fn bare(name: &str) -> &str {
    name.split('[').next().unwrap_or(name)
}

/// 系列の名前か(数字も `-` も無いもの)。違えば、バージョン付きの ID とみなす
pub fn is_family(name: &str) -> bool {
    let b = bare(name);
    !b.is_empty() && b.bytes().all(|c| c.is_ascii_lowercase())
}

/// ID を、系列とバージョンに分ける(`gpt-6.2-sol` は sol と 6.2、`claude-opus-5-6` は opus と 5.6)。読めない形なら None
fn parts(agent: Agent, id: &str) -> Option<(String, Vec<u32>)> {
    let rest = bare(id).strip_prefix(match agent {
        Agent::Claude => "claude-",
        Agent::Codex => "gpt-",
    })?;
    let (mut family, mut version) = (None, Vec::new());
    for s in rest.split('-') {
        if is_family(s) {
            // 系列の名前が2つあるものは、知らない形
            if family.replace(s.to_string()).is_some() {
                return None;
            }
            continue;
        }
        // 後ろに付く日付は、バージョンではない
        if s.len() >= 6 && s.bytes().all(|c| c.is_ascii_digit()) {
            continue;
        }
        for n in s.split('.') {
            version.push(n.parse().ok()?);
        }
    }
    Some((family?, version)).filter(|(_, v)| !v.is_empty())
}

/// `ids` のうち、系列 `family` でいちばん新しいもの
fn newest<'a>(agent: Agent, family: &str, ids: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let of = |id: &'a str| parts(agent, id).filter(|(f, _)| f == family).map(|(_, v)| (v, id));
    ids.filter_map(of).max_by(|a, b| a.0.cmp(&b.0)).map(|(_, id)| id)
}

/// Codex の設定の場所(環境 `get` から)
pub fn codex_home(get: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    crate::session::codex_home(get("CODEX_HOME"), get("HOME")).map(PathBuf::from)
}

/// 自分の環境での、Codex の設定の場所
pub fn own_codex_home() -> Option<PathBuf> {
    codex_home(|k| std::env::var(k).ok())
}

/// Codex が書いた、使えるモデルの ID の一覧(選ぶ画面に出さないものは除く)
fn codex_models(home: Option<&Path>) -> Result<Vec<String>> {
    let at = home.context("Codex の設定の場所が決まらない(HOME か CODEX_HOME が要る)")?.join("models_cache.json");
    let what = || format!("Codex のモデルの一覧 {} を読めない", at.display());
    let text = std::fs::read(&at).with_context(what)?;
    let v: serde_json::Value =
        serde_json::from_slice(&text).map_err(|_| anyhow::anyhow!("JSON でない")).with_context(what)?;
    let all = v["models"].as_array().context("models が無い").with_context(what)?;
    let shown = all.iter().filter(|m| m["visibility"] != "hide").filter_map(|m| m["slug"].as_str());
    Ok(shown.map(String::from).collect())
}

/// `model` を、Codex に渡す ID にする。系列の名前でなければ、そのまま渡すので None。Claude Code には、系列の名前をそのまま渡す
pub fn resolve(agent: Agent, model: &str, codex_home: Option<&Path>) -> Result<Option<String>> {
    if agent == Agent::Claude || !is_family(model) {
        return Ok(None);
    }
    let hint = "`codex` を1度開くと一覧が新しくなる。すぐに始めるなら、バージョン付きの ID(gpt-6.2-sol など)を書く";
    let all = codex_models(codex_home).with_context(|| format!("モデル {model:?} がどれかを決められない({hint})"))?;
    let Some(id) = newest(agent, model, all.iter().map(String::as_str)) else {
        bail!("Codex のモデルの一覧に、系列 {model:?} が無い(あるのは {})。{hint}", all.join("・"));
    };
    if !crate::adapter::usable_value(id) {
        bail!("Codex のモデルの一覧にある名前を、使えない: {id:?}");
    }
    Ok(Some(id.into()))
}

/// Claude Code が答えの JSON(`result`)に書いた、実際に使ったモデル。手伝いに使った小さいモデルも並ぶので、頼んだ系列のもの、
/// 無ければいちばん多く書いたものにする
pub fn used(result: &serde_json::Value, asked: Option<&str>) -> Option<String> {
    let all = result["modelUsage"].as_object()?;
    let same = |id: &str| asked.is_some_and(|a| parts(Agent::Claude, id).is_some_and(|(f, _)| f == bare(a)));
    let wrote = |v: &serde_json::Value| v["outputTokens"].as_u64().unwrap_or(0);
    let id = all.iter().max_by_key(|(id, v)| (same(id), wrote(v)))?.0;
    crate::adapter::usable_value(id).then(|| id.clone())
}

/// モデルを指さずに始めたときに使われる、CLI の既定のモデルと、それを決めている場所(人に見せる文)。設定の `model` のほかは読まない
pub fn default_text(agent: Agent, get: impl Fn(&str) -> Option<String>, cwd: &Path) -> String {
    let get = |k: &str| get(k).filter(|v| !v.is_empty());
    let home = get("HOME").map(PathBuf::from);
    let found = match agent {
        Agent::Claude => {
            let json = |p: PathBuf| {
                let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).ok()?).ok()?;
                Some((v["model"].as_str()?.to_string(), p.display().to_string()))
            };
            let user = get("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| home.map(|h| h.join(".claude")));
            get("ANTHROPIC_MODEL")
                .map(|m| (m, "環境変数 ANTHROPIC_MODEL".into()))
                .or_else(|| json(cwd.join(".claude/settings.local.json")))
                .or_else(|| json(cwd.join(".claude/settings.json")))
                .or_else(|| json(user?.join("settings.json")))
        }
        Agent::Codex => codex_home(get).and_then(|h| {
            let p = h.join("config.toml");
            let t: toml::Table = toml::from_str(&std::fs::read_to_string(&p).ok()?).ok()?;
            Some((t.get("model")?.as_str()?.to_string(), p.display().to_string()))
        }),
    };
    match found {
        Some((m, at)) => format!("{} の既定のモデル {}({at} に書いてある)", agent.name(), crate::visible_line(&m)),
        None => format!("{} の既定のモデル(設定に書いていないので、どれかは分からない)", agent.name()),
    }
}

/// バージョン付きの ID で固定したもののうち、同じ系列に、もっと新しいものがあるもの(人に見せる文)
pub struct Outdated {
    pub found: Vec<String>,
    /// 比べられなかったわけ
    pub unknown: Option<String>,
}

/// 設定 `all` に固定したモデルが、その系列の最新かを見る。Codex は `models_cache.json` と、Claude は `seen`(garenne の記録に
/// ある、実際に使われたモデル)と比べる。Claude Code には、モデルの一覧を出すコマンドが無いため
pub fn outdated(all: &Profiles, codex_home: Option<&Path>, seen: &[String]) -> Outdated {
    // 系列とバージョンを読めない ID は、比べられない
    let pinned: Vec<_> = all.assignments().filter_map(|(at, a)| Some((at, a, parts(a.agent, &a.model)?))).collect();
    let mut unknown = None;
    let codex = match pinned.iter().any(|(_, a, _)| a.agent == Agent::Codex) {
        true => codex_models(codex_home).unwrap_or_else(|e| {
            unknown = Some(format!("固定した Codex のモデルが最新かを、確かめられない: {e:#}"));
            Vec::new()
        }),
        false => Vec::new(),
    };
    let mut found = Vec::new();
    for (at, a, (family, version)) in pinned {
        let ids = match a.agent {
            Agent::Claude => seen,
            Agent::Codex => &codex,
        };
        let best = newest(a.agent, &family, ids.iter().map(String::as_str));
        if let Some(best) = best.filter(|b| parts(a.agent, b).is_some_and(|(_, v)| v > version)) {
            found.push(crate::visible_line(&format!(
                "{at}: {} に固定してある。{family} には、もっと新しい {} がある(いつも最新にするなら \"{family}\" と書く)",
                a.model,
                bare(best)
            )));
        }
    }
    Outdated { found, unknown }
}

/// garenne の記録(データの置き場 `data`)にある、Claude Code が実際に使ったモデル
pub fn seen(data: &Path) -> Vec<String> {
    let path = data.join("sessions.jsonl");
    let Ok(buf) = std::fs::read(&path) else { return Vec::new() };
    let list = crate::session::parse(&path, &buf, |_| {});
    let all: std::collections::BTreeSet<String> =
        list.into_values().filter(|r| r.agent == Agent::Claude).filter_map(|r| r.model).collect();
    all.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(name: &str, cache: Option<&str>) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("garenne-models-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        match cache {
            Some(c) => std::fs::write(dir.join("models_cache.json"), c).unwrap(),
            None => assert!(!dir.join("models_cache.json").exists()),
        }
        dir
    }

    const CACHE: &str = r#"{"models": [
        {"slug": "gpt-6.2-astra", "visibility": "list"}, {"slug": "gpt-6.9-sol", "visibility": "list"},
        {"slug": "gpt-6.10-sol", "visibility": "list"}, {"slug": "gpt-7-sol", "visibility": "hide"},
        {"slug": "gpt-6-luna", "visibility": "list"}, {"slug": "gpt-5.6-luna", "visibility": "list"},
        {"slug": "gpt-reserve", "visibility": "list"}, {"slug": "codex-auto-review", "visibility": "list"}]}"#;

    #[test]
    fn a_family_resolves_to_the_newest_codex_model() {
        let h = home("newest", Some(CACHE));
        let got = |m: &str| resolve(Agent::Codex, m, Some(&h));
        // 6.10 は 6.9 より新しい。選ぶ画面に出ないものは選ばない
        assert_eq!(got("sol").unwrap().as_deref(), Some("gpt-6.10-sol"));
        assert_eq!(got("luna").unwrap().as_deref(), Some("gpt-6-luna"));
        // バージョン付きの ID は、そのまま渡す(一覧に無くても断らない)
        assert_eq!(got("gpt-6.9-sol").unwrap(), None);
        assert_eq!(got("gpt-9-sol").unwrap(), None);
        let e = got("terra").unwrap_err().to_string();
        assert!(e.contains("系列 \"terra\" が無い") && e.contains("gpt-6.10-sol"), "{e}");
        // Claude Code は、自分で解決する
        assert_eq!(resolve(Agent::Claude, "opus", None).unwrap(), None);
    }

    #[test]
    fn an_unreadable_model_list_fails_instead_of_using_an_old_model() {
        for (name, cache) in [("none", None), ("broken", Some("{")), ("shape", Some("{}"))] {
            let h = home(name, cache);
            let e = format!("{:#}", resolve(Agent::Codex, "sol", Some(&h)).unwrap_err());
            assert!(e.contains("models_cache.json"), "{name}: {e}");
        }
        assert!(resolve(Agent::Codex, "sol", None).is_err());
    }

    #[test]
    fn a_pinned_model_that_is_no_longer_newest_is_reported() {
        let h = home("pinned", Some(CACHE));
        let text = r#"
default = "p"
[profile.p]
light    = { agent = "codex", model = "luna" }
standard = [{ agent = "codex", model = "gpt-6.9-sol" }, { agent = "claude", model = "claude-opus-5-5" }]
heavy    = [{ agent = "codex", model = "gpt-6.10-sol" }, { agent = "claude", model = "claude-fable-5-2" }]
[profile.p.start]
lead = { agent = "claude", model = "claude-sonnet-5-20260101" }
"#;
        let all = crate::profile::parse(text).unwrap();
        let seen = ["claude-opus-5-6[1m]", "claude-sonnet-5", "claude-fable-5-1"].map(String::from);
        let got = outdated(&all, Some(&h), &seen);
        assert!(got.unknown.is_none());
        assert_eq!(got.found.len(), 2, "{:?}", got.found);
        assert!(got.found.iter().any(|l| l.contains("gpt-6.9-sol") && l.contains("gpt-6.10-sol")));
        assert!(got.found.iter().any(|l| l.contains("claude-opus-5-5") && l.contains("新しい claude-opus-5-6 ")));
        // 一覧を読めなければ、最新だとは言わない
        assert!(outdated(&all, None, &seen).unknown.is_some());
    }

    #[test]
    fn names_are_read_by_their_parts() {
        let c = |id: &str| parts(Agent::Claude, id);
        assert_eq!(c("claude-haiku-4-5-20251001"), Some(("haiku".into(), vec![4, 5])));
        assert_eq!(c("claude-3-5-sonnet-20241022"), Some(("sonnet".into(), vec![3, 5])));
        assert_eq!(c("claude-opus-5-6[1m]"), Some(("opus".into(), vec![5, 6])));
        assert_eq!((c("opus"), c("claude-opus")), (None, None));
        assert!(
            is_family("opus[1m]") && is_family("sol") && !is_family("gpt-reserve") && !is_family("claude-opus-5-6")
        );
    }

    #[test]
    fn the_model_that_wrote_the_answer_is_read() {
        let v = serde_json::json!({"modelUsage": {
            "claude-haiku-5-5": {"outputTokens": 900}, "claude-opus-5-6": {"outputTokens": 100}}});
        assert_eq!(used(&v, Some("opus")).as_deref(), Some("claude-opus-5-6"));
        assert_eq!(used(&v, None).as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(used(&serde_json::json!({}), Some("opus")), None);
    }

    #[test]
    fn the_default_is_told_with_the_place_it_is_written() {
        let h = home("default", None);
        std::fs::create_dir_all(h.join(".claude")).unwrap();
        std::fs::write(h.join(".claude/settings.json"), r#"{"model": "fable"}"#).unwrap();
        std::fs::create_dir_all(h.join(".codex")).unwrap();
        std::fs::write(h.join(".codex/config.toml"), "model = \"gpt-6.3-astra\"\n").unwrap();
        let env = |k: &str| (k == "HOME").then(|| h.display().to_string());
        let cwd = h.join("repo");
        let t = default_text(Agent::Claude, env, &cwd);
        assert!(t.contains("fable") && t.contains(".claude/settings.json"), "{t}");
        assert!(default_text(Agent::Codex, env, &cwd).contains("gpt-6.3-astra"));
        let with = |k: &str| if k == "ANTHROPIC_MODEL" { Some("opus".into()) } else { env(k) };
        assert!(default_text(Agent::Claude, with, &cwd).contains("ANTHROPIC_MODEL"));
        assert!(default_text(Agent::Claude, |_| None, &cwd).contains("分からない"));
    }
}

//! 設定や頼みに書いたモデルの名前を、いま使うモデルにする。
//!
//! 書けるのは、系列の名前(`opus`・`sol` など)か、バージョン付きの ID(`claude-opus-5-6`・`gpt-6.2-sol`)。系列からの解決は、
//! 始めるたびに行う(新しいモデルが出ても、設定を書き直さずに済むように)。一覧を読めなければ始めない(古いモデルで黙って
//! 始めない)。系列の名前の一覧は持たない(新しい系列が出るたびに、書き足すことになるので)。
//!
//! エージェントごとに違うこと(ID の形・一覧の取り方・答えの形)は、`models/claude.rs` と `models/codex.rs`
//! だけに書く。ここと呼ぶ側は、どのエージェントかで分けない。

mod claude;
mod codex;

use crate::session::Agent;
use anyhow::{Context, Result, bail};

/// 環境変数の引き方(始めるセッションの環境か、自分の環境)
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// 自分の環境
pub fn own_env(k: &str) -> Option<String> {
    std::env::var(k).ok()
}

/// 空でない環境変数
fn var(env: Env, k: &str) -> Option<String> {
    env(k).filter(|v| !v.is_empty())
}

/// エージェントごとに違うこと
trait Maker: Sync {
    /// バージョン付きの ID の、頭に付くもの
    fn prefix(&self) -> &'static str;
    /// いま使えるモデルの ID の一覧。CLI が系列の名前をそのまま受け付け、一覧を出さないなら None
    fn list(&self, env: Env) -> Option<Result<Vec<String>>>;
    /// 答えに書いてある、実際に使ったモデル
    fn used(&self, answer: &serde_json::Value, asked: Option<&str>) -> Option<String>;
    /// `sent` を渡して始めたあとに CLI が別のモデルに替えたと、標準エラー `log` に書いてあれば、替えた先
    fn rerouted(&self, _log: &str, _sent: &str) -> Option<String> {
        None
    }
}

fn maker(agent: Agent) -> &'static dyn Maker {
    match agent {
        Agent::Claude => &claude::Claude,
        Agent::Codex => &codex::Codex,
    }
}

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
fn parts(of: &dyn Maker, id: &str) -> Option<(String, Vec<u32>)> {
    let rest = bare(id).strip_prefix(of.prefix())?;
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
fn newest<'a>(of: &dyn Maker, family: &str, ids: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let read = |id: &'a str| parts(of, id).filter(|(f, _)| f == family).map(|(_, v)| (v, id));
    ids.filter_map(read).max_by(|a, b| a.0.cmp(&b.0)).map(|(_, id)| id)
}

/// `model` を、`agent` の CLI に渡す ID にする。そのまま渡すもの(バージョン付きの ID と、CLI が自分で解決する系列の名前)は None
pub fn resolve(agent: Agent, model: &str, env: Env) -> Result<Option<String>> {
    let of = maker(agent);
    let Some(all) = Some(model).filter(|m| is_family(m)).and_then(|_| of.list(env)) else { return Ok(None) };
    let all = all.with_context(|| format!("モデル {model:?} がどれかを決められない"))?;
    let name = agent.name();
    let Some(id) = newest(of, model, all.iter().map(String::as_str)) else {
        bail!(
            "{name} のモデルの一覧に、系列 {model:?} が無い(あるのは {})。`{name}` を1度開くと、一覧が新しくなる",
            all.join("・")
        );
    };
    if !crate::adapter::usable_value(id) {
        bail!("{name} のモデルの一覧にある名前を、使えない: {id:?}");
    }
    Ok(Some(id.into()))
}

/// 答え `answer` に書いてある、実際に使ったモデル
pub fn used(agent: Agent, answer: &serde_json::Value, asked: Option<&str>) -> Option<String> {
    maker(agent).used(answer, asked).filter(|id| crate::adapter::usable_value(id))
}

/// `sent` を渡して始めたあとに、CLI が別のモデルに替えたなら、替えた先
pub fn rerouted(agent: Agent, log: &[u8], sent: &str) -> Option<String> {
    maker(agent).rerouted(&String::from_utf8_lossy(log), sent).filter(|id| crate::adapter::usable_value(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// CODEX_HOME だけがある環境
    fn at(h: &Path) -> impl Fn(&str) -> Option<String> {
        let h = h.display().to_string();
        move |k| (k == "CODEX_HOME").then(|| h.clone())
    }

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
        {"slug": "gpt-6.10-sol", "visibility": "list"}, {"slug": "gpt-7-sol", "visibility": "hide"}, {"slug": "gpt-8-sol", "visibility": "none"},
        {"slug": "gpt-6-luna", "visibility": "list"}, {"slug": "gpt-5.6-luna", "visibility": "list"},
        {"slug": "gpt-reserve", "visibility": "list"}, {"slug": "codex-auto-review", "visibility": "list"}]}"#;

    #[test]
    fn a_family_resolves_to_the_newest_codex_model() {
        let h = home("newest", Some(CACHE));
        let got = |m: &str| resolve(Agent::Codex, m, &at(&h));
        // 6.10 は 6.9 より新しい。選ぶ画面に出ないものは選ばない
        assert_eq!(got("sol").unwrap().as_deref(), Some("gpt-6.10-sol"));
        assert_eq!(got("luna").unwrap().as_deref(), Some("gpt-6-luna"));
        // バージョン付きの ID は、そのまま渡す(一覧に無くても断らない)
        assert_eq!(got("gpt-6.9-sol").unwrap(), None);
        assert_eq!(got("gpt-9-sol").unwrap(), None);
        let e = got("terra").unwrap_err().to_string();
        assert!(e.contains("系列 \"terra\" が無い") && e.contains("gpt-6.10-sol"), "{e}");
        // Claude Code は、自分で解決する
        assert_eq!(resolve(Agent::Claude, "opus", &|_| None).unwrap(), None);
    }

    #[test]
    fn an_unreadable_model_list_fails_instead_of_using_an_old_model() {
        for (name, cache) in [("none", None), ("broken", Some("{")), ("shape", Some("{}"))] {
            let h = home(name, cache);
            let e = format!("{:#}", resolve(Agent::Codex, "sol", &at(&h)).unwrap_err());
            assert!(e.contains("models_cache.json"), "{name}: {e}");
        }
        assert!(resolve(Agent::Codex, "sol", &|_| None).is_err());
        let relative = |k: &str| (k == "CODEX_HOME").then(|| ".codex".to_string());
        assert!(format!("{:#}", resolve(Agent::Codex, "sol", &relative).unwrap_err()).contains("絶対パス"));
    }

    #[test]
    fn a_model_codex_switched_to_is_read() {
        let line = |from: &str, to: &str| format!("model rerouted: {from} -> {to}\n");
        let got = |log: String| rerouted(Agent::Codex, log.as_bytes(), "gpt-a");
        assert_eq!(got("考えている\n".into()), None);
        assert_eq!(got(format!("x\n{}y\n", line("gpt-a", "gpt-b"))).as_deref(), Some("gpt-b"));
        assert_eq!(got(line("gpt-a", "gpt-b") + &line("gpt-b", "gpt-c")).as_deref(), Some("gpt-c"));
        // 頼んだものから替わっていない行と、行の途中のもの(読んだファイルの中身)、名前に使えないものは使わない
        assert_eq!(got(line("gpt-z", "gpt-b")), None);
        assert_eq!(got(format!("+{}", line("gpt-a", "gpt-b"))), None);
        assert_eq!(got(line("gpt-a", "--x y")), None);
        assert_eq!(rerouted(Agent::Claude, line("opus", "x").as_bytes(), "opus"), None);
    }

    #[test]
    fn names_are_read_by_their_parts() {
        let c = |id: &str| parts(maker(Agent::Claude), id);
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
        assert_eq!(used(Agent::Claude, &v, Some("opus")).as_deref(), Some("claude-opus-5-6"));
        // ID で固定しても、手伝いのモデルを選ばない
        assert_eq!(used(Agent::Claude, &v, Some("claude-opus-5-6")).as_deref(), Some("claude-opus-5-6"));
        // 頼んでいないか、頼んだものが無いときは、当てない。1つしか無ければ、それ
        assert_eq!(used(Agent::Claude, &v, None), None);
        assert_eq!(used(Agent::Claude, &v, Some("fable")), None);
        let one = serde_json::json!({"modelUsage": {"claude-fable-5-2": {"outputTokens": 1}}});
        for asked in [None, Some("fable"), Some("opus")] {
            assert_eq!(used(Agent::Claude, &one, asked).as_deref(), Some("claude-fable-5-2"));
        }
        // 同じ系列が2つあるときは、ID で頼んだものだけが決まる
        let two = serde_json::json!({"modelUsage": {"claude-opus-5-5": {}, "claude-opus-5-6[1m]": {}}});
        assert_eq!(used(Agent::Claude, &two, Some("opus")), None);
        assert_eq!(used(Agent::Claude, &two, Some("claude-opus-5-6")).as_deref(), Some("claude-opus-5-6[1m]"));
        assert_eq!(used(Agent::Claude, &serde_json::json!({}), Some("opus")), None);
    }
}

//! 設定や頼みに書いたモデルの名前を、いま使うモデルにする。
//!
//! 書けるのは、系列の名前(`opus`・`sol` など)か、バージョン付きの ID(`claude-opus-5-6`・`gpt-6.2-sol`)。系列からの解決は、
//! 始めるたびに行う(新しいモデルが出ても、設定を書き直さずに済むように)。一覧を読めなければ始めない(古いモデルで黙って
//! 始めない)。系列の名前の一覧は持たない(新しい系列が出るたびに、書き足すことになるので)。
//!
//! エージェントごとに違うこと(ID の形・一覧の取り方・設定ファイルの形・答えの形)は、`models/claude.rs` と `models/codex.rs`
//! だけに書く。ここと呼ぶ側は、どのエージェントかで分けない。

mod claude;
mod codex;

use crate::profile::Profiles;
use crate::session::Agent;
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::path::Path;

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
    /// モデルを指さないときに使われるものと、それを決めている場所
    fn default_model(&self, env: Env, cwd: &Path) -> Option<(String, String)>;
    /// 答えに書いてある、実際に使ったモデル
    fn used(&self, answer: &serde_json::Value, asked: Option<&str>) -> Option<String>;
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

/// モデルを指さずに始めたときに使われる、CLI の既定のモデルと、それを決めている場所
pub fn default_model(agent: Agent, env: Env, cwd: &Path) -> Option<(String, String)> {
    maker(agent).default_model(env, cwd).filter(|(m, _)| crate::adapter::usable_value(m))
}

/// `default_model` を、人に見せる文にする
pub fn default_text(agent: Agent, found: Option<&(String, String)>) -> String {
    match found {
        Some((m, at)) => format!(
            "{} の既定のモデル {}({at} に書いてある。ほかの設定が優先されることがある)",
            agent.name(),
            crate::visible_line(m)
        ),
        None => format!("{} の既定のモデル(設定に書いていないので、どれかは分からない)", agent.name()),
    }
}

/// バージョン付きの ID で固定したもののうち、同じ系列に、もっと新しいものがあるもの(人に見せる文)
#[derive(Default)]
pub struct Outdated {
    pub found: Vec<String>,
    /// 比べられなかったわけ
    pub unknown: Vec<String>,
}

/// 設定 `all` に固定したモデルが、その系列の最新かを見る。CLI の一覧と比べ、一覧の無いものは `seen`(garenne の記録にある、
/// 実際に使われたモデル)と、設定に書いてあるほかのものと比べる。
/// 一覧が無いのに、もっと新しいものが見つからなければ、最新とは言わず、確かめられないと言う
pub fn outdated(all: &Profiles, env: Env, seen: &[(Agent, String)]) -> Outdated {
    let mut out = Outdated::default();
    let mut lists: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for (at, a) in all.assignments() {
        // 系列とバージョンを読めない ID は、比べられない
        let of = maker(a.agent);
        let Some((family, version)) = parts(of, &a.model) else { continue };
        let listed = of.list(env).is_some();
        let ids = lists.entry(a.agent.name()).or_insert_with(|| match of.list(env) {
            Some(Ok(ids)) => ids,
            Some(Err(e)) => {
                out.unknown.push(format!("固定した {} のモデルが最新かを、確かめられない: {e:#}", a.agent.name()));
                Vec::new()
            }
            None => {
                let used = seen.iter().filter(|(s, _)| *s == a.agent).map(|(_, id)| id.clone());
                used.chain(all.assignments().filter(|(_, b)| b.agent == a.agent).map(|(_, b)| b.model.clone()))
                    .collect()
            }
        });
        let best = newest(of, &family, ids.iter().map(String::as_str));
        if let Some(best) = best.filter(|b| parts(of, b).is_some_and(|(_, v)| v > version)) {
            out.found.push(crate::visible_line(&format!(
                "{at}: {} に固定してある。{family} には、もっと新しい {} がある(いつも最新にするなら \"{family}\" と書く)",
                a.model,
                bare(best)
            )));
        } else if !listed {
            // 一覧が無ければ、見つからないのは、まだ使っていないだけかもしれない
            out.unknown.push(crate::visible_line(&format!(
                "{at}: 固定した {} が {family} の最新かを、確かめられない({} はモデルの一覧を出さず、garenne でもっと新しい {family} を使った記録も無い)",
                a.model,
                a.agent.name()
            )));
        }
    }
    out
}

/// garenne の記録(データの置き場 `data`)にある、実際に使われたモデル(セッションと、レビュー・動かして確かめる段)
pub fn seen(data: &Path) -> Vec<(Agent, String)> {
    let sessions = std::fs::read(data.join("sessions.jsonl")).unwrap_or_default();
    let mut all: Vec<_> = crate::session::models(&sessions)
        .into_values()
        .flat_map(|(a, l)| l.into_iter().map(move |(_, m)| (a, m)))
        .collect();
    let tasks = std::fs::read_dir(data.join("tasks")).into_iter().flatten().flatten();
    for text in tasks.filter_map(|d| std::fs::read(d.path().join("events.jsonl")).ok()) {
        // モデルを書いた行だけを読む
        for l in text.split(|&c| c == b'\n').filter(|l| l.windows(6).any(|w| w == b"\"ran\":")) {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(l) else { continue };
            for of in ["review", "verify", "made"].map(|k| &v["flow"][k]) {
                let agent = serde_json::from_value::<Agent>(of["agent"].clone());
                all.extend(agent.ok().zip(of["pick"]["ran"].as_str().map(String::from)));
            }
        }
    }
    all.sort_by(|a, b| a.1.cmp(&b.1));
    all.dedup();
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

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
        {"slug": "gpt-6.10-sol", "visibility": "list"}, {"slug": "gpt-7-sol", "visibility": "hide"},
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
        let seen =
            ["claude-opus-5-6[1m]", "claude-sonnet-5", "claude-fable-5-1"].map(|m| (Agent::Claude, m.to_string()));
        let got = outdated(&all, &at(&h), &seen);
        // もっと新しいものを使っていない fable と sonnet は、最新か分からない
        assert!(
            got.unknown.len() == 2 && got.unknown.iter().all(|l| l.contains("確かめられない")),
            "{:?}",
            got.unknown
        );
        // 一覧の無いものは、設定のほかの所に書いたものとも比べる。何も無ければ、最新だとは言わない
        let text = |light: &str, heavy: &str| {
            let one = |m: &str| format!("{{ agent = \"claude\", model = \"{m}\" }}");
            let all = format!(
                "default = \"p\"\n[profile.p]\nlight = {}\nstandard = {}\nheavy = {}\n",
                one(light),
                one("haiku"),
                one(heavy)
            );
            outdated(&crate::profile::parse(&all).unwrap(), &|_| None, &[])
        };
        let both = text("claude-opus-4-1", "claude-opus-5-5");
        assert!(both.found.len() == 1 && both.found[0].contains("新しい claude-opus-5-5"), "{:?}", both.found);
        let alone = text("claude-opus-4-1", "fable");
        assert!(alone.found.is_empty() && alone.unknown.len() == 1 && alone.unknown[0].contains("確かめられない"));
        assert_eq!(got.found.len(), 2, "{:?}", got.found);
        assert!(got.found.iter().any(|l| l.contains("gpt-6.9-sol") && l.contains("gpt-6.10-sol")));
        assert!(got.found.iter().any(|l| l.contains("claude-opus-5-5") && l.contains("新しい claude-opus-5-6 ")));
        // 一覧を読めなければ、最新だとは言わない
        assert!(!outdated(&all, &|_| None, &seen).unknown.is_empty());
    }

    /// 一覧を出さない Claude は、使った記録から分かることだけを言う。一覧のある Codex は、一覧だけで決まる
    #[test]
    fn what_can_be_said_about_a_pinned_model_depends_on_what_is_known() {
        #[derive(Debug, PartialEq)]
        enum Told {
            Newer(&'static str),
            Unknown,
            Nothing,
        }
        use Told::{Newer, Nothing, Unknown};
        let told = |agent: &str, pin: &str, env: Env, seen: &[&str], newer: &'static str| {
            let one = format!("{{ agent = \"{agent}\", model = \"{pin}\" }}");
            let text = format!("default = \"p\"\n[profile.p]\nlight = {one}\nstandard = {one}\nheavy = {one}\n");
            let seen: Vec<_> = seen.iter().map(|m| (Agent::Claude, m.to_string())).collect();
            let got = outdated(&crate::profile::parse(&text).unwrap(), env, &seen);
            // 同じものを3か所に書いてあるので、どちらか一方に3つ並ぶ
            match (got.found.len(), got.unknown.len()) {
                (3, 0) if got.found.iter().all(|l| l.contains(&format!("新しい {newer} "))) => Newer(newer),
                (0, 3) => Unknown,
                (0, 0) => Nothing,
                _ => panic!("{pin}: {:?} {:?}", got.found, got.unknown),
            }
        };
        let (older, same, new, other) = ("claude-opus-5-5", "claude-opus-5-6", "claude-opus-5-7", "claude-fable-5-9");
        for (seen, want) in [
            (&[][..], Unknown),
            (&[older], Unknown),
            (&[same], Unknown),
            (&[older, same], Unknown),
            (&[other], Unknown),
            (&[new], Newer(new)),
            (&[older, new], Newer(new)),
            (&[same, new], Newer(new)),
            (&[older, same, new, other], Newer(new)),
        ] {
            assert_eq!(told("claude", same, &|_| None, seen, new), want, "{seen:?}");
        }
        let h = home("table", Some(CACHE));
        for (pin, want) in [
            ("gpt-6.9-sol", Newer("gpt-6.10-sol")),
            ("gpt-6.10-sol", Nothing),
            ("gpt-6.11-sol", Nothing),
            ("gpt-6.2-terra", Nothing),
        ] {
            assert_eq!(told("codex", pin, &at(&h), &[], "gpt-6.10-sol"), want, "{pin}");
        }
    }

    /// レビューや動かして確かめる段だけで使ったモデルも、使ったものに数える
    #[test]
    fn models_used_only_in_steps_are_seen() {
        let h = home("seen", None);
        std::fs::create_dir_all(h.join("tasks/t-a")).unwrap();
        let of = |k: &str, agent: &str, ran: &str| {
            let pick = serde_json::json!({"model": "opus", "ran": ran});
            serde_json::json!({"t": "flow", "flow": {"k": "x", k: {"agent": agent, "pick": pick}}}).to_string()
        };
        let lines = [
            of("review", "claude", "claude-opus-5-6"),
            "{".into(),
            of("verify", "claude", "claude-opus-5-7"),
            of("made", "codex", "gpt-6.2-sol"),
        ];
        std::fs::write(h.join("tasks/t-a/events.jsonl"), lines.join("\n")).unwrap();
        let want =
            [(Agent::Claude, "claude-opus-5-6"), (Agent::Claude, "claude-opus-5-7"), (Agent::Codex, "gpt-6.2-sol")];
        assert_eq!(seen(&h), want.map(|(a, m)| (a, m.to_string())));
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
        assert_eq!(used(Agent::Claude, &v, None).as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(used(Agent::Claude, &serde_json::json!({}), Some("opus")), None);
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
        let default_text = |a: Agent, env: Env, cwd: &Path| default_text(a, default_model(a, env, cwd).as_ref());
        let t = default_text(Agent::Claude, &env, &cwd);
        assert!(t.contains("fable") && t.contains(".claude/settings.json"), "{t}");
        assert!(default_text(Agent::Codex, &env, &cwd).contains("gpt-6.3-astra"));
        let with = |k: &str| if k == "ANTHROPIC_MODEL" { Some("opus".into()) } else { env(k) };
        assert!(default_text(Agent::Claude, &with, &cwd).contains("ANTHROPIC_MODEL"));
        assert!(default_text(Agent::Claude, &|_| None, &cwd).contains("分からない"));
        // worktree から始めても、元のチェックアウトのローカルの設定が効く(本物の 2.1.358 で確かめた)
        let (main, tree) = (h.join("main"), h.join("tree"));
        std::fs::create_dir_all(main.join(".claude")).unwrap();
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::write(main.join(".claude/settings.local.json"), r#"{"model": "haiku"}"#).unwrap();
        std::fs::write(tree.join(".git"), format!("gitdir: {}\n", main.join(".git/worktrees/tree").display())).unwrap();
        assert!(default_text(Agent::Claude, &env, &tree).contains("haiku"));
        // リポジトリの中のフォルダから始めても、根の設定が効く
        std::fs::create_dir_all(main.join(".git")).unwrap();
        std::fs::create_dir_all(main.join("sub")).unwrap();
        assert!(default_text(Agent::Claude, &env, &main.join("sub")).contains("haiku"));
        // Codex のプロファイル
        let conf = "model = \"gpt-6.3-astra\"\nprofile = \"x\"\n[profiles.x]\nmodel = \"gpt-6.2-sol\"\n";
        std::fs::write(h.join(".codex/config.toml"), conf).unwrap();
        assert!(default_text(Agent::Codex, &env, &cwd).contains("gpt-6.2-sol"));
        // 作業フォルダの設定があれば、そちら
        std::fs::create_dir_all(tree.join(".codex")).unwrap();
        std::fs::write(tree.join(".codex/config.toml"), "model = \"gpt-6-luna\"\n").unwrap();
        assert!(default_text(Agent::Codex, &env, &tree).contains("gpt-6-luna"));
    }
}

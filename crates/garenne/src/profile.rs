//! プロファイル:重さの段階を、エージェントとモデルに当てる(設計の文書(非公開)の「6. エージェントの持ち込み」)。
//!
//! 置き場所は `$XDG_CONFIG_HOME/garenne/profiles.toml`。無ければプロファイルを使わない(起動も知らせも、無かったときと
//! 同じ)。間違いは読み込みのときに、見つかったものを全部まとめて断る。基本の割り当ては3つの段階を全部書かせる(抜けると、
//! 上書きの無い役でその段階が決まらないので)。役ごとの上書きは段階ごとに置き換え、無い段階は基本に当たる。
//!
//! 重さで選ばない役(メインエージェントとタスクリード)が、モデルを指さずに始まるときのものは、`[profile.<名前>.start]` に書く。
//! モデルには、系列の名前(`opus`・`sol`)か、バージョン付きの ID を書く([`crate::models`])。
//!
//! 1つの段階に、候補を並べて書ける。先頭が、初めの割り当て。ほかのエージェントの週の枠がはっきり余っていれば、そちらに替える
//! ([`crate::split`])。先頭では役に合わないとき(実装と別のエージェントに見せるレビュー、Claude Code でしか立てられない
//! レビューの役、実機チェック)は、並びの順に探す。

use crate::adapter::usable_value;
use crate::session::{Agent, Role};
use crate::workflow::Tier;
use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use toml::{Table, Value};

/// 段階に当てるもの
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Assignment {
    pub agent: Agent,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

impl std::fmt::Display for Assignment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}(モデル {}", self.agent.name(), self.model)?;
        if let Some(e) = &self.effort {
            write!(f, "、effort {e}")?;
        }
        write!(f, ")")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    name: String,
    /// 基本の割り当ての候補(`Tier` の順)。どれも1つ以上ある
    base: [Vec<Assignment>; 3],
    overrides: Vec<(Role, Tier, Vec<Assignment>)>,
    /// モデルを指さずに始めたときのもの([`STARTS`] の役だけ。エージェントごとに1つまで)
    start: Vec<(Role, Vec<Assignment>)>,
}

/// `start` に書ける役
pub const STARTS: [Role; 2] = [Role::Desk, Role::Lead];

impl Profile {
    /// 役と段階に当たる候補(1つ以上)。役の上書きが無ければ(役が無いときも)基本のもの
    pub fn candidates(&self, role: Option<Role>, tier: Tier) -> &[Assignment] {
        self.over(role, tier).unwrap_or(&self.base[tier as usize])
    }

    /// 役と段階に当たるもの(候補の先頭)
    pub fn get(&self, role: Option<Role>, tier: Tier) -> &Assignment {
        &self.candidates(role, tier)[0]
    }

    /// 候補のうち、`agent` の最初のもの。無ければ先頭
    pub fn prefer(&self, role: Option<Role>, tier: Tier, agent: Agent) -> &Assignment {
        let all = self.candidates(role, tier);
        all.iter().find(|a| a.agent == agent).unwrap_or(&all[0])
    }

    /// `garenne start` で立てるもの。対話のレビューは Claude Code でしか立てられないので、候補にあればそれにする
    pub fn to_start(&self, role: Option<Role>, tier: Tier) -> &Assignment {
        match role {
            Some(Role::Review) => self.prefer(role, tier, Agent::Claude),
            _ => self.get(role, tier),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// 役 `role` を `agent` で、モデルを指さずに始めるときのもの(書いていなければ None)
    pub fn starting(&self, role: Role, agent: Agent) -> Option<&Assignment> {
        self.starts(role).iter().find(|a| a.agent == agent)
    }

    /// 役 `role` を、モデルを指さずに始めるときのものの全部
    pub fn starts(&self, role: Role) -> &[Assignment] {
        self.start.iter().find(|(r, _)| *r == role).map_or(&[], |(_, a)| a)
    }

    /// 書いてある割り当ての全部と、書いてある場所
    fn assignments(&self) -> impl Iterator<Item = (String, &Assignment)> {
        let base = Tier::value_variants().iter().map(|t| (t.name().to_string(), &self.base[*t as usize]));
        let over = self.overrides.iter().map(|(r, t, a)| (format!("{}.{}", r.name(), t.name()), a));
        let start = self.start.iter().map(|(r, a)| (format!("start.{}", r.name()), a));
        let all = base.chain(over).chain(start);
        all.flat_map(move |(at, list)| list.iter().map(move |a| (format!("profile.{}.{at}", self.name), a)))
    }

    /// 引いたもの `a` を選んだわけ
    pub fn why(&self, role: Option<Role>, tier: Tier, a: &Assignment) -> crate::pick::Why {
        let profile = self.name.clone();
        match a == self.get(role, tier) {
            true => crate::pick::Why::First { profile },
            false => crate::pick::Why::Fit { profile },
        }
    }

    fn over(&self, role: Option<Role>, tier: Tier) -> Option<&[Assignment]> {
        self.overrides.iter().find(|(r, t, _)| Some(*r) == role && *t == tier).map(|(_, _, a)| a.as_slice())
    }

    /// レビューの役の候補に Claude Code が無い段階(対話のレビューは Claude Code でしか立てられないので、`garenne start` は断る)
    pub fn unstartable_reviews(&self) -> Vec<Tier> {
        let review = |t: &&Tier| self.to_start(Some(Role::Review), **t).agent != Agent::Claude;
        Tier::value_variants().iter().filter(review).copied().collect()
    }

    /// この段階を、役が上書きしているか
    pub fn overridden(&self, role: Role, tier: Tier) -> bool {
        self.over(Some(role), tier).is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profiles {
    pub default: String,
    profiles: BTreeMap<String, Profile>,
}

impl Profiles {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.profiles.keys().map(String::as_str)
    }

    /// どのプロファイルにも書いてある割り当ての全部と、書いてある場所
    pub fn assignments(&self) -> impl Iterator<Item = (String, &Assignment)> {
        self.profiles.values().flat_map(Profile::assignments)
    }

    /// 名前のプロファイル(無ければ既定のもの)
    pub fn pick(&self, name: Option<&str>) -> Result<(&str, &Profile)> {
        let name = name.unwrap_or(&self.default);
        let names = || self.names().collect::<Vec<_>>().join("・");
        let (n, p) = self
            .profiles
            .get_key_value(name)
            .with_context(|| format!("プロファイル {name:?} が無い(あるのは {})", names()))?;
        Ok((n, p))
    }
}

/// プロファイルのファイル(設定の置き場が決まらなければ None)
pub fn user_file() -> Option<PathBuf> {
    Some(crate::config_dir()?.join("profiles.toml"))
}

/// 自分のプロファイルを読んで確かめる。ファイルが無ければ None
pub fn load() -> Result<Option<Profiles>> {
    user_file().map_or(Ok(None), |p| read_file(&p))
}

/// 呼んだ人の環境 `env` で探したもの。`XDG_CONFIG_HOME` も違う `HOME` も書いてなければ、自分の環境と同じ
pub fn load_as(env: &std::collections::BTreeMap<String, String>) -> Result<Option<Profiles>> {
    let dir = |k: &str| env.get(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = dir("HOME").filter(|h| std::env::var_os("HOME").is_none_or(|own| own != h.as_os_str()));
    match dir("XDG_CONFIG_HOME").or_else(|| home.map(|h| h.join(".config"))) {
        Some(d) => read_file(&d.join("garenne/profiles.toml")),
        None => load(),
    }
}

/// ファイルを読んで確かめる。無ければ None
pub fn read_file(p: &Path) -> Result<Option<Profiles>> {
    let what = || format!("プロファイル {} が使えない", p.display());
    let text = crate::read_setting(p).with_context(what)?;
    text.map(|t| parse(&t)).transpose().with_context(what)
}

/// 見つけた間違い。場所(`profile.both.light` など)を付けて貯める
#[derive(Default)]
struct Errors(Vec<String>);

impl Errors {
    fn add(&mut self, at: &str, why: impl std::fmt::Display) {
        self.0.push(crate::visible(&format!("{at}: {why}")).replace('\n', "\\n"));
    }
}

/// 書いてある文を読んで確かめる。間違いは、見つかったものを全部まとめて(1行に1つ)返す
pub fn parse(text: &str) -> Result<Profiles> {
    let top: Table = toml::from_str(text).map_err(|e: toml::de::Error| {
        // エラーをそのまま出すと、書いてある行(キーそのものを書いているかもしれない)まで出るので、行の番号だけにする
        let line = e.span().map(|s| text.bytes().take(s.start).filter(|b| *b == b'\n').count() + 1);
        let at = line.map(|n| format!("{n} 行目: ")).unwrap_or_default();
        anyhow::anyhow!("{at}TOML として読めない: {}", crate::visible(e.message()))
    })?;
    let mut errs = Errors::default();
    let mut profiles = BTreeMap::new();
    // 間違いのあるプロファイルも、名前は書いてあるものとして数える(default の間違いと重ねて言わないように)
    let mut names = Vec::new();
    for (k, v) in &top {
        match (k.as_str(), v) {
            ("default", _) => {}
            ("profile", Value::Table(all)) => {
                for (name, v) in all {
                    names.push(name.as_str());
                    let at = format!("profile.{name}");
                    if !crate::workflow::valid_name(name) {
                        errs.add(&at, "名前は、小文字の英字で始め、小文字の英字・数字・- だけで 32 文字まで");
                    }
                    if let Some(p) = profile(&at, v, &mut errs) {
                        profiles.insert(name.clone(), Profile { name: name.clone(), ..p });
                    }
                }
            }
            ("profile", _) => errs.add(k, "[profile.<名前>] で書く"),
            _ => errs.add(k, "書けない(書けるのは default と [profile.<名前>])"),
        }
    }
    let default = match top.get("default") {
        Some(Value::String(d)) if names.contains(&d.as_str()) => d.clone(),
        Some(Value::String(d)) => {
            errs.add("default", format!("プロファイル {d:?} が無い"));
            String::new()
        }
        Some(_) => {
            errs.add("default", "プロファイルの名前を文字列で書く");
            String::new()
        }
        None => {
            errs.add("default", "いつも使うプロファイルの名前を書く");
            String::new()
        }
    };
    if !errs.0.is_empty() {
        bail!("{}", errs.0.join("\n"));
    }
    Ok(Profiles { default, profiles })
}

fn profile(at: &str, v: &Value, errs: &mut Errors) -> Option<Profile> {
    let Value::Table(t) = v else {
        errs.add(at, "表([profile.<名前>])で書く");
        return None;
    };
    let mut base = [None, None, None];
    let (mut overrides, mut start) = (Vec::new(), Vec::new());
    for (k, v) in t {
        let at = format!("{at}.{k}");
        if k == "start" {
            start = starts(&at, v, errs);
        } else if let Ok(tier) = Tier::from_str(k, false) {
            base[tier as usize] = assignments(&at, v, errs);
        } else if let Some(role) = Role::from_str(k, false).ok().filter(|r| r.name() == k) {
            let Value::Table(t) = v else {
                errs.add(&at, "役の上書きは、段階ごとの表で書く");
                continue;
            };
            for (k, v) in t {
                let at = format!("{at}.{k}");
                match Tier::from_str(k, false) {
                    Ok(tier) => overrides.extend(assignments(&at, v, errs).map(|a| (role, tier, a))),
                    Err(_) => errs.add(&at, format!("段階でない(書けるのは {})", words::<Tier>())),
                }
            }
        } else {
            errs.add(&at, format!("段階({})でも役({})でも start でもない", words::<Tier>(), words::<Role>()));
        }
    }
    let missing: Vec<_> = Tier::value_variants().iter().map(|t| t.name()).filter(|k| !t.contains_key(*k)).collect();
    if !missing.is_empty() {
        errs.add(at, format!("段階 {} の割り当てが無い(3つとも書く)", missing.join("・")));
    }
    let [Some(light), Some(standard), Some(heavy)] = base else { return None };
    Some(Profile { name: String::new(), base: [light, standard, heavy], overrides, start })
}

/// モデルを指さずに始めたときのもの:役ごとに、エージェントごとの割り当て
fn starts(at: &str, v: &Value, errs: &mut Errors) -> Vec<(Role, Vec<Assignment>)> {
    let Value::Table(t) = v else {
        errs.add(at, "役ごとの表で書く");
        return Vec::new();
    };
    let mut all = Vec::new();
    for (k, v) in t {
        let at = format!("{at}.{k}");
        let Some(role) = STARTS.into_iter().find(|r| r.name() == k) else {
            errs.add(&at, format!("書けるのは {}(ほかの役は、重さの段階で選ぶ)", STARTS.map(|r| r.name()).join("・")));
            continue;
        };
        let Some(list) = assignments(&at, v, errs) else { continue };
        if (1..list.len()).any(|i| list[..i].iter().any(|a| a.agent == list[i].agent)) {
            errs.add(&at, "同じエージェントは1つだけ書く(始めるエージェントに合うものを使うので)");
        }
        all.push((role, list));
    }
    all
}

/// 選べる言葉を並べる
fn words<T: ValueEnum>() -> String {
    let all = T::value_variants().iter().filter_map(|v| v.to_possible_value());
    all.map(|v| v.get_name().to_string()).collect::<Vec<_>>().join("・")
}

/// 段階に書いたもの:1つの割り当てか、候補の並び
fn assignments(at: &str, v: &Value, errs: &mut Errors) -> Option<Vec<Assignment>> {
    let Value::Array(list) = v else { return assignment(at, v, errs).map(|a| vec![a]) };
    if list.is_empty() {
        errs.add(at, "候補を1つ以上書く");
        return None;
    }
    let mut all: Vec<Option<Assignment>> = Vec::new();
    for (i, v) in list.iter().enumerate() {
        let at = format!("{at} の {} 番目", i + 1);
        let a = assignment(&at, v, errs);
        if a.is_some() && all.contains(&a) {
            errs.add(&at, "同じ候補が、前にもある");
        }
        all.push(a);
    }
    all.into_iter().collect()
}

fn assignment(at: &str, v: &Value, errs: &mut Errors) -> Option<Assignment> {
    let Value::Table(t) = v else {
        errs.add(at, "{ agent = \"…\", model = \"…\" } の形で書く");
        return None;
    };
    let (mut agent, mut model, mut effort) = (None, None, None);
    for (k, v) in t {
        let at = format!("{at}.{k}");
        match (k.as_str(), v.as_str()) {
            ("agent", Some(s)) => match Agent::from_str(s, false) {
                Ok(a) => agent = Some(a),
                Err(_) => errs.add(&at, format!("知らないエージェント {s:?}(使えるのは {})", words::<Agent>())),
            },
            ("model" | "effort", Some(s)) if !usable_value(s) => errs.add(&at, format!("使えない値 {s:?}")),
            ("model", Some(s)) => model = Some(s.to_string()),
            ("effort", Some(s)) => effort = Some(s.to_string()),
            ("auth", Some("subscription")) => {}
            // 値にキーそのものを書いていても出さない
            ("auth", _) => errs.add(&at, "使えるのは \"subscription\" だけ(API キーの割り当ては、まだ使えない)"),
            ("agent" | "model" | "effort", None) => errs.add(&at, "文字列で書く"),
            _ => errs.add(&at, "書けない(書けるのは agent・model・effort・auth)"),
        }
    }
    for k in ["agent", "model"] {
        if !t.contains_key(k) {
            errs.add(at, format!("{k} が無い"));
        }
    }
    Some(Assignment { agent: agent?, model: model?, effort })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
default = "both"
[profile.both]
light    = { agent = "claude", model = "haiku" }
standard = { agent = "claude", model = "sonnet", auth = "subscription" }
heavy    = { agent = "claude", model = "opus" }
[profile.both.implement]
heavy    = { agent = "codex", model = "gpt", effort = "high" }
[profile.codex-only]
light    = { agent = "codex", model = "gpt", effort = "low" }
standard = { agent = "codex", model = "gpt" }
heavy    = { agent = "codex", model = "gpt" }
"#;

    #[test]
    fn tiers_resolve_with_role_overrides() {
        let all = parse(GOOD).unwrap();
        assert_eq!(all.names().collect::<Vec<_>>(), ["both", "codex-only"]);
        let (name, both) = all.pick(None).unwrap();
        assert_eq!(name, "both");
        let got = |r, t| both.get(r, t).to_string();
        // 上書きの無い段階と役は、基本に当たる
        assert_eq!(got(None, Tier::Heavy), "claude(モデル opus)");
        assert_eq!(got(Some(Role::Review), Tier::Heavy), "claude(モデル opus)");
        assert_eq!(got(Some(Role::Implement), Tier::Light), "claude(モデル haiku)");
        assert_eq!(got(Some(Role::Implement), Tier::Standard), "claude(モデル sonnet)");
        assert_eq!(got(Some(Role::Implement), Tier::Heavy), "codex(モデル gpt、effort high)");
        assert!(both.overridden(Role::Implement, Tier::Heavy) && !both.overridden(Role::Implement, Tier::Light));
        assert_eq!(all.pick(Some("codex-only")).unwrap().1.get(None, Tier::Light).agent, Agent::Codex);
        assert_eq!(both.unstartable_reviews(), []);
        assert_eq!(all.pick(Some("codex-only")).unwrap().1.unstartable_reviews().len(), 3);
        assert!(all.pick(Some("nai")).unwrap_err().to_string().contains("both・codex-only"));
    }

    #[test]
    fn the_first_candidate_is_used_and_the_sample_can_be_read() {
        let all = parse(include_str!("../profiles/pace.toml")).unwrap();
        let (name, p) = all.pick(None).unwrap();
        assert_eq!(name, "pace");
        for &t in Tier::value_variants() {
            let list = p.candidates(None, t);
            assert_eq!(p.get(None, t), &list[0]);
            // どの重さにも両方のエージェントがあるので、実装と違うほうに見せられる
            assert!([Agent::Claude, Agent::Codex].iter().all(|a| p.prefer(None, t, *a).agent == *a), "{list:?}");
        }
        // 上書きは、候補の並びごと置き換える
        let text = r#"
default = "p"
[profile.p]
light    = [{ agent = "codex", model = "x" }, { agent = "claude", model = "c" }]
standard = { agent = "codex", model = "y" }
heavy    = [{ agent = "codex", model = "z" }]
review.heavy = [{ agent = "codex", model = "r" }, { agent = "claude", model = "s" }]
"#;
        let all = parse(text).unwrap();
        let p = all.pick(None).unwrap().1;
        assert_eq!((p.candidates(None, Tier::Light).len(), p.candidates(None, Tier::Heavy).len()), (2, 1));
        assert_eq!(p.candidates(Some(Role::Review), Tier::Heavy).len(), 2);
        // 対話のレビューだけ、候補の中の Claude Code を立てる
        assert_eq!(p.to_start(Some(Role::Implement), Tier::Light).model, "x");
        assert_eq!(p.to_start(Some(Role::Review), Tier::Light).model, "c");
        assert_eq!(p.unstartable_reviews(), [Tier::Standard]);
    }

    #[test]
    fn mistakes_are_refused_with_their_place() {
        let base = |light: &str| {
            format!(
                "default = \"p\"\n[profile.p]\nlight = {light}\nstandard = {{ agent = \"claude\", model = \"m\" }}\nheavy = {{ agent = \"claude\", model = \"m\" }}\n"
            )
        };
        let ok = "{ agent = \"claude\", model = \"m\" }";
        parse(&base(ok)).unwrap();
        for (text, want) in [
            ("a = ".to_string(), "TOML として読めない"),
            ("".into(), "default: いつも使う"),
            ("default = 1".into(), "default: プロファイルの名前を"),
            (base(ok).replace("default = \"p\"", "default = \"q\""), "default: プロファイル \"q\" が無い"),
            (format!("x = 1\n{}", base(ok)), "x: 書けない"),
            ("default = \"p\"\nprofile = 1".into(), "profile: [profile.<名前>] で書く"),
            ("default = \"p\"\nprofile.p = 1".into(), "profile.p: 表"),
            ("default = \"P\"\n[profile.P]".into(), "profile.P: 名前は"),
            (format!("default = \"p\"\n[profile.p]\nlight = {ok}"), "profile.p: 段階 standard・heavy の割り当てが無い"),
            (base("1"), "profile.p.light: { agent"),
            (base("[]"), "profile.p.light: 候補を1つ以上"),
            (base(&format!("[{ok}, {{ agent = \"codex\" }}]")), "profile.p.light の 2 番目: model が無い"),
            (base(&format!("[{ok}, {ok}]")), "profile.p.light の 2 番目: 同じ候補"),
            (base("{ agent = \"claude\" }"), "profile.p.light: model が無い"),
            (base("{ model = \"m\" }"), "profile.p.light: agent が無い"),
            (
                base("{ agent = \"gemini\", model = \"m\" }"),
                "profile.p.light.agent: 知らないエージェント \"gemini\"(使えるのは claude・codex)",
            ),
            (base("{ agent = \"claude\", model = \"-x\" }"), "profile.p.light.model: 使えない値"),
            (base("{ agent = \"claude\", model = 1 }"), "profile.p.light.model: 文字列で書く"),
            (base("{ agent = \"claude\", model = \"m\", effort = \"\" }"), "profile.p.light.effort: 使えない値"),
            (base("{ agent = \"claude\", model = \"m\", efort = \"x\" }"), "profile.p.light.efort: 書けない"),
            (base("{ agent = \"claude\", model = \"m\", auth = \"api-key\" }"), "まだ使えない"),
            (format!("{}mid = {ok}", base(ok)), "profile.p.mid: 段階(light・standard・heavy)でも役"),
            (format!("{}start = 1", base(ok)), "profile.p.start: 役ごとの表"),
            (format!("{}start.review = {ok}", base(ok)), "profile.p.start.review: 書けるのは desk・lead"),
            (
                format!("{}start.lead = [{ok}, {{ agent = \"claude\", model = \"n\" }}]", base(ok)),
                "profile.p.start.lead: 同じエージェントは1つだけ",
            ),
            (format!("{}implement = 1", base(ok)), "profile.p.implement: 役の上書きは"),
            (format!("{}implement.mid = {ok}", base(ok)), "profile.p.implement.mid: 段階でない"),
            (
                format!("{}implement.light = {{ agent = \"x\", model = \"m\" }}", base(ok)),
                "profile.p.implement.light.agent: ",
            ),
        ] {
            let got = parse(&text).map(|_| "通った".to_string()).unwrap_or_else(|e| e.to_string());
            assert!(got.contains(want), "{want:?} が無い: {got}\n{text}");
        }
        // 1度に全部言う。壊れたプロファイルを指す default は、間違いに数えない。キーらしい値は出さない
        let two = base("{ agent = \"x\", model = \"m\", auth = \"sk-secret\" }").replace("heavy", "hevy");
        let got = parse(&two).unwrap_err().to_string();
        assert_eq!(got.lines().count(), 4, "{got}");
        assert!(!got.contains("sk-secret") && !got.contains("default"), "{got}");
    }

    #[test]
    fn a_syntax_error_shows_the_line_number_but_not_the_line() {
        let got = parse("default = \"p\"\n[profile.p]\nlight = { auth = \"sk-secret }\n").unwrap_err().to_string();
        assert!(got.starts_with("3 行目: TOML として読めない") && !got.contains("sk-secret"), "{got}");
    }

    #[test]
    fn a_missing_file_is_not_a_mistake_but_a_dangling_link_is() {
        let dir = std::env::temp_dir().join(format!("garenne-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("profiles.toml");
        assert_eq!(read_file(&p).unwrap(), None);
        std::os::unix::fs::symlink(dir.join("nai"), &p).unwrap();
        assert!(read_file(&p).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

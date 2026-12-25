//! ワークフローの定義:読み込みと、始める前の確かめ(設計の文書の「7. ワークフローと方針」の「定義の書き方」)。
//! 段を実際に進める部分は、まだ無い。
//!
//! 定義は、段を上から並べた TOML。書けることは「順に進む」「落ちたら前の段に戻る」「上限に達したら人に聞く」だけで、
//! 条件式や入れ子は持たない。間違いはタスクを始める前に、見つかったものを全部まとめて断る。
//!
//! 置き場所は、同梱のもの(`workflows/*.toml`)と `$XDG_CONFIG_HOME/garenne/workflows/*.toml`。同じ名前なら、後の方が
//! 勝つ。リポジトリの中のものは読まない(リポジトリごとの違いは方針に書く)。

use crate::session::Role;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// 関門が見る、段ではないもの:PR の CI
pub const CI: &str = "ci";
/// 落ちてよい回数・レビューの回数を書いていないときの上限
pub const DEFAULT_LIMIT: u32 = 3;

/// 同梱する定義(名前と中身)
const BUNDLED: &[(&str, &str)] = &[("change", include_str!("../workflows/change.toml"))];

/// 重さの段階。どのエージェントとモデルに当てるかは、プロファイルが決める
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Light,
    Standard,
    Heavy,
}

/// 本体が持つスクリプト
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Builtin {
    /// 方針から集めた検査を流す
    Checks,
    /// push して PR を作る
    OpenPr,
    /// PR をマージする(すぐ前の関門を通った head だけ)
    Merge,
}

/// レビューの上限に達したときの扱い
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnLimit {
    /// 止めて人に聞く
    Ask,
    /// 指摘があれば直しに戻るが、次に来たときは流さずに通る(関門には使えない)
    Pass,
}

/// 落ちたときの戻り先
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Back {
    /// 戻る段(前にあるエージェントの段)
    pub to: String,
    /// この回数だけ落ちたら、戻らずに人に聞く
    pub max_failures: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Script {
    Builtin(Builtin),
    /// コマンドと引数(シェルは通さない)
    Run(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// 対話のエージェントのセッション
    Agent { role: Role, tier: Tier },
    /// コマンド。`back` が無ければ、落ちたら人に聞く
    Script { script: Script, back: Option<Back> },
    /// 読むだけの非対話のレビュー。重さ付きの指摘の一覧を返し、リードが採用した重い指摘があれば `on_fail` に戻る
    Review {
        tier: Tier,
        /// 実装と別のエージェントに見せる
        other_agent: bool,
        on_fail: String,
        /// 流す回数の上限(通った回も数える)
        max_rounds: u32,
        on_limit: OnLimit,
    },
    /// 並べたものが、どれも今の head で通っていることを確かめる
    Gate { require: Vec<String>, back: Option<Back> },
    /// 人の承認。`back` が無ければ、断られたらそこで止まる
    Approval { back: Option<Back> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub kind: StepKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workflow {
    pub description: String,
    pub steps: Vec<Step>,
}

// ---- 読み込み ----

/// TOML のままの形。段は1つずつ `RawStep` に読む(1つの段の型の間違いで、ほかの段の間違いを隠さないように)
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    description: String,
    #[serde(default)]
    step: Vec<toml::Table>,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum RawKind {
    Agent,
    Script,
    Review,
    Gate,
    Approval,
}

/// 種類ごとに使える項目が違うのは `step` で確かめる(どの段の何が違うのかを、段の名前で言うため)
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    id: String,
    kind: RawKind,
    role: Option<Role>,
    tier: Option<Tier>,
    builtin: Option<Builtin>,
    run: Option<Vec<String>>,
    other_agent: Option<bool>,
    require: Option<Vec<String>>,
    on_fail: Option<String>,
    max_failures: Option<u32>,
    max_rounds: Option<u32>,
    on_limit: Option<OnLimit>,
}

/// 段の ID と定義の名前に使える形
fn valid_name(s: &str) -> bool {
    s.len() <= 32
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 段を1つ読む。間違いは `errs` に足す(要る項目が無ければ None)
fn step(r: RawStep, errs: &mut Vec<String>) -> Option<Step> {
    let id = r.id;
    let mut err = |m: String| errs.push(format!("段 {id:?}: {m}"));
    // その種類で使わない項目が書いてあれば断る(効くと思って書いたものを、黙って読み飛ばさないように)
    use RawKind::*;
    let review = r.kind == Review;
    for (name, set, ok) in [
        ("role", r.role.is_some(), r.kind == Agent),
        ("tier", r.tier.is_some(), matches!(r.kind, Agent | Review)),
        ("builtin", r.builtin.is_some(), r.kind == Script),
        ("run", r.run.is_some(), r.kind == Script),
        ("other_agent", r.other_agent.is_some(), review),
        ("require", r.require.is_some(), r.kind == Gate),
        ("on_fail", r.on_fail.is_some(), r.kind != Agent),
        ("max_failures", r.max_failures.is_some(), matches!(r.kind, Script | Gate | Approval)),
        ("max_rounds", r.max_rounds.is_some(), review),
        ("on_limit", r.on_limit.is_some(), review),
    ] {
        if set && !ok {
            err(format!("この種類の段に {name} は書けない"));
        }
    }
    for (name, v) in [("max_failures", r.max_failures), ("max_rounds", r.max_rounds)] {
        if v == Some(0) {
            err(format!("{name} は 1 以上"));
        }
    }
    if !review && r.max_failures.is_some() && r.on_fail.is_none() {
        err("max_failures は on_fail と一緒に書く".into());
    }
    let back = r.on_fail.clone().map(|to| Back { to, max_failures: r.max_failures.unwrap_or(DEFAULT_LIMIT) });
    let mut need = |name: &str| err(format!("{name} が無い"));
    let kind = match r.kind {
        Agent => {
            if r.role.is_none() {
                need("role");
            }
            if r.tier.is_none() {
                need("tier");
            }
            let (role, tier) = (r.role?, r.tier?);
            if !matches!(role, Role::Lead | Role::Implement) {
                err(format!("エージェントの段の役は lead か implement({} は使えない)", role.name()));
            }
            StepKind::Agent { role, tier }
        }
        Script => {
            let script = match (r.builtin, r.run) {
                (Some(b), None) => self::Script::Builtin(b),
                (None, Some(run)) => {
                    if run.first().is_none_or(|c| c.is_empty()) {
                        err("run の最初に、流すコマンドを書く".into());
                    }
                    self::Script::Run(run)
                }
                _ => {
                    err("builtin か run の、どちらか1つを書く".into());
                    return None;
                }
            };
            StepKind::Script { script, back }
        }
        Review => {
            if r.tier.is_none() {
                need("tier");
            }
            if r.on_fail.is_none() {
                need("on_fail");
            }
            StepKind::Review {
                tier: r.tier?,
                other_agent: r.other_agent.unwrap_or(false),
                on_fail: r.on_fail?,
                max_rounds: r.max_rounds.unwrap_or(DEFAULT_LIMIT),
                on_limit: r.on_limit.unwrap_or(OnLimit::Ask),
            }
        }
        Gate => {
            let require = r.require.unwrap_or_default();
            if require.is_empty() {
                need("require");
            }
            StepKind::Gate { require, back }
        }
        Approval => StepKind::Approval { back },
    };
    Some(Step { id, kind })
}

/// 段どうしのつながりを確かめる。`steps` は、読めなかった段を None で残したもの。`ids` は同じ並びの ID
fn check_links(ids: &[String], steps: &[Option<Step>], errs: &mut Vec<String>) {
    let find = |id: &str| ids.iter().position(|s| s == id);
    // 種類。読めなかった段は None で、その段の種類による間違いは言わない
    let kind = |j: usize| steps[j].as_ref().map(|s| &s.kind);
    for (i, s) in steps.iter().enumerate().filter_map(|(i, s)| Some((i, s.as_ref()?))) {
        let mut err = |m: String| errs.push(format!("段 {:?}: {m}", s.id));
        let on_fail = match &s.kind {
            StepKind::Review { on_fail, .. } => Some(on_fail),
            StepKind::Script { back, .. } | StepKind::Gate { back, .. } | StepKind::Approval { back } => {
                back.as_ref().map(|b| &b.to)
            }
            StepKind::Agent { .. } => None,
        };
        if let Some(to) = on_fail {
            match find(to) {
                None => err(format!("on_fail の {to:?} という段が無い")),
                Some(j) if j >= i => err(format!("on_fail の {to:?} は、この段より前に無い")),
                // 直せる段に戻らないと、同じものがまた落ちるだけなので
                Some(j) if kind(j).is_some_and(|k| !matches!(k, StepKind::Agent { .. })) => {
                    err(format!("on_fail の {to:?} は、エージェントの段でない"))
                }
                Some(_) => {}
            }
        }
        if let StepKind::Gate { require, .. } = &s.kind {
            let mut seen = BTreeSet::new();
            for r in require {
                if !seen.insert(r) {
                    err(format!("require に {r:?} が2回ある"));
                } else if r != CI {
                    match find(r).map(|j| (j, kind(j))) {
                        None => err(format!("require の {r:?} という段が無い")),
                        Some((j, _)) if j >= i => err(format!("require の {r:?} は、この段より前に無い")),
                        Some((_, Some(StepKind::Agent { .. } | StepKind::Gate { .. }))) => {
                            err(format!("require の {r:?} は、通ったかどうかを持つ段(script・review・approval)でない"))
                        }
                        Some((_, Some(StepKind::Review { on_limit: OnLimit::Pass, .. }))) => err(format!(
                            "require の {r:?} は、上限のあと流さずに通る(on_limit = \"pass\")ので、関門に使えない"
                        )),
                        // あいだのエージェントが head を進めると、流し直されないまま古い head で通ったものになり、
                        // 関門を通れない
                        Some((j, _)) => {
                            if let Some(a) = (j + 1..i).find(|&a| matches!(kind(a), Some(StepKind::Agent { .. }))) {
                                err(format!(
                                    "require の {r:?} とこの段のあいだに、エージェントの段 {:?} がある({r:?} のあとで head が進むので、通ったことにならない)",
                                    ids[a]
                                ));
                            }
                        }
                    }
                }
            }
        }
        // 関門を通った head だけをマージする。あいだに段があると、そこで head が進みうる
        if matches!(s.kind, StepKind::Script { script: Script::Builtin(Builtin::Merge), .. }) {
            let before = i.checked_sub(1);
            // すぐ前が読めなかった段なら、関門かどうか分からないので言わない
            if before.is_none_or(|j| kind(j).is_some_and(|k| !matches!(k, StepKind::Gate { .. }))) {
                err("merge のすぐ前に、関門の段(kind = \"gate\")が要る".into());
            }
        }
    }
}

/// 定義を読んで確かめる。間違いは、見つかったものを全部まとめて返す(TOML として読めないときは、そこだけ)
pub fn parse(text: &str) -> Result<Workflow> {
    let raw: Raw = toml::from_str(text).map_err(|e| anyhow::anyhow!("{}", e.to_string().trim_end()))?;
    let mut errs = Vec::new();
    if raw.description.trim().is_empty() {
        errs.push("description が空".to_string());
    }
    if raw.step.is_empty() {
        errs.push("段([[step]])が1つも無い".to_string());
    }
    let mut ids: Vec<String> = Vec::new();
    let mut steps = Vec::new();
    for (i, t) in raw.step.into_iter().enumerate() {
        let id = t.get("id").and_then(|v| v.as_str()).map(str::to_string);
        if let Some(id) = &id {
            if !valid_name(id) {
                errs.push(format!("段 {id:?}: ID は小文字の英字で始め、小文字の英字・数字・- だけで 32 文字まで"));
            } else if id == CI {
                errs.push(format!("段 {CI:?}: この名前は、関門の require で PR の CI を指すので使えない"));
            }
            if ids.contains(id) {
                errs.push(format!("段 {id:?}: 同じ ID の段が2つある"));
            }
        }
        steps.push(match t.try_into::<RawStep>() {
            Ok(r) => step(r, &mut errs),
            Err(e) => {
                let what = id.as_ref().map_or_else(|| format!("{} 番目の段", i + 1), |id| format!("段 {id:?}"));
                errs.push(format!("{what}: {}", e.to_string().trim_end().replace('\n', " ")));
                None
            }
        });
        // ID が読めない段は、どこからも指せない空の名前で並びだけ残す
        ids.push(id.unwrap_or_default());
    }
    check_links(&ids, &steps, &mut errs);
    if !errs.is_empty() {
        bail!("{}", errs.join("\n"));
    }
    Ok(Workflow { description: raw.description, steps: steps.into_iter().flatten().collect() })
}

// ---- 置き場所 ----

/// 定義の出どころ
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Bundled,
    File(PathBuf),
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Source::Bundled => write!(f, "同梱"),
            Source::File(p) => write!(f, "{}", p.display()),
        }
    }
}

/// 自分の定義を置くフォルダ(設定の置き場が決まらなければ None で、同梱のものだけを使う)
pub fn user_dir() -> Option<PathBuf> {
    Some(crate::config_dir()?.join("workflows"))
}

/// 使える定義の名前と出どころ(名前の順)。`dir` のものが、同じ名前の同梱のものに勝つ
pub fn list(dir: Option<&Path>) -> Result<Vec<(String, Source)>> {
    let mut all: std::collections::BTreeMap<String, Source> =
        BUNDLED.iter().map(|(n, _)| (n.to_string(), Source::Bundled)).collect();
    let Some(dir) = dir else { return Ok(all.into_iter().collect()) };
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(all.into_iter().collect()),
        Err(e) => return Err(e).with_context(|| format!("{} を読めない", dir.display())),
    };
    for e in entries {
        let p = e.with_context(|| format!("{} を読めない", dir.display()))?.path();
        if p.extension().is_some_and(|x| x == "toml")
            && let Some(name) = p.file_stem()
        {
            all.insert(name.to_string_lossy().into_owned(), Source::File(p));
        }
    }
    Ok(all.into_iter().collect())
}

/// 名前の定義を読んで確かめる。自分の定義が壊れていれば断る(黙って同梱のものに落とさない)
pub fn load(dir: Option<&Path>, name: &str) -> Result<(Source, Workflow)> {
    let (_, src) = list(dir)?
        .into_iter()
        .find(|(n, _)| n == name)
        .with_context(|| format!("ワークフロー {name:?} が無い(garenne workflow list で見る)"))?;
    let wf = read(name, &src).with_context(|| format!("ワークフロー {name:?}({src})が使えない"))?;
    Ok((src, wf))
}

fn read(name: &str, src: &Source) -> Result<Workflow> {
    match src {
        Source::Bundled => {
            let (_, text) = BUNDLED.iter().find(|(n, _)| *n == name).context("同梱に無い")?;
            parse(text)
        }
        Source::File(p) => read_file(p),
    }
}

/// ファイルの定義を読んで確かめる
pub fn read_file(p: &Path) -> Result<Workflow> {
    let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !valid_name(&name) {
        bail!("ファイルの名前(拡張子の前)は、小文字の英字で始め、小文字の英字・数字・- だけで 32 文字まで: {name:?}");
    }
    parse(&std::fs::read_to_string(p).context("読めない")?)
}

// ---- 見せる ----

impl Tier {
    fn name(self) -> &'static str {
        match self {
            Tier::Light => "light",
            Tier::Standard => "standard",
            Tier::Heavy => "heavy",
        }
    }
}

impl std::fmt::Display for StepKind {
    /// 1行の説明。書いていない項目の既定も出す
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let back = |f: &mut std::fmt::Formatter<'_>, b: &Option<Back>| match b {
            Some(b) => write!(f, "。落ちたら {} に戻り、{} 回落ちたら人に聞く", b.to, b.max_failures),
            None => write!(f, "。落ちたら人に聞く"),
        };
        match self {
            StepKind::Agent { role, tier } => write!(f, "エージェント({}、{})", role.name(), tier.name()),
            StepKind::Script { script, back: b } => {
                match script {
                    Script::Builtin(Builtin::Checks) => write!(f, "方針の検査を流す")?,
                    Script::Builtin(Builtin::OpenPr) => write!(f, "PR を作る")?,
                    Script::Builtin(Builtin::Merge) => write!(f, "PR をマージする")?,
                    Script::Run(argv) => write!(f, "コマンド {argv:?}")?,
                }
                back(f, b)
            }
            StepKind::Review { tier, other_agent, on_fail, max_rounds, on_limit } => {
                let who = if *other_agent { "、実装と別のエージェント" } else { "" };
                write!(
                    f,
                    "レビュー({}{who})。採用した重い指摘があれば {on_fail} に戻る。{max_rounds} 回まで",
                    tier.name()
                )?;
                match on_limit {
                    OnLimit::Ask => write!(f, "で、超えるなら人に聞く"),
                    OnLimit::Pass => write!(f, "で、そのあとは流さずに通る"),
                }
            }
            StepKind::Gate { require, back: b } => {
                write!(f, "関門({} が今の head で通っている)", require.join("・"))?;
                back(f, b)
            }
            StepKind::Approval { back: b } => match b {
                Some(b) => write!(f, "人の承認。断られたら {} に戻り、{} 回断られたら止まる", b.to, b.max_failures),
                None => write!(f, "人の承認。断られたら止まる"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "description = \"x\"\n";
    const IMPL: &str = "[[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n";

    fn errs(steps: &str) -> String {
        format!("{:#}", parse(&format!("{HEAD}{steps}")).expect_err(steps))
    }

    #[test]
    fn bundled_ones_are_valid() {
        for (name, text) in BUNDLED {
            assert!(valid_name(name));
            parse(text).unwrap_or_else(|e| panic!("{name}: {e:#}"));
        }
    }

    #[test]
    fn change_stops_after_three_reviews() {
        let wf = parse(BUNDLED[0].1).unwrap();
        let ids: Vec<&str> = wf.steps.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["implement", "checks", "second-eye", "review", "open-pr", "gate", "merge"]);
        assert!(matches!(wf.steps[3].kind, StepKind::Review { max_rounds: 3, on_limit: OnLimit::Ask, .. }));
    }

    #[test]
    fn defaults_are_filled() {
        let wf = parse(&format!(
            "{HEAD}{IMPL}[[step]]\nid = \"r\"\nkind = \"review\"\ntier = \"heavy\"\non_fail = \"impl\"\n\
             [[step]]\nid = \"t\"\nkind = \"script\"\nrun = [\"make\"]\non_fail = \"impl\"\n"
        ))
        .unwrap();
        assert_eq!(
            wf.steps[1].kind,
            StepKind::Review {
                tier: Tier::Heavy,
                other_agent: false,
                on_fail: "impl".into(),
                max_rounds: DEFAULT_LIMIT,
                on_limit: OnLimit::Ask
            }
        );
        let StepKind::Script { back: Some(b), .. } = &wf.steps[2].kind else { panic!() };
        assert_eq!(b.max_failures, DEFAULT_LIMIT);
    }

    #[test]
    fn wrong_definitions_are_refused() {
        let script =
            |id: &str, rest: &str| format!("[[step]]\nid = \"{id}\"\nkind = \"script\"\nrun = [\"a\"]\n{rest}");
        let gate = |req: &str| format!("[[step]]\nid = \"g\"\nkind = \"gate\"\nrequire = {req}\n");
        let pass =
            "[[step]]\nid = \"r\"\nkind = \"review\"\ntier = \"light\"\non_fail = \"impl\"\non_limit = \"pass\"\n";
        for (steps, want) in [
            (String::new(), "1つも無い"),
            (format!("{IMPL}{IMPL}"), "同じ ID"),
            (script("ci", ""), "使えない"),
            (script("A", ""), "小文字"),
            (script("a", "on_fail = \"no\""), "という段が無い"),
            (script("a", "on_fail = \"a\""), "より前に無い"),
            (format!("{}{IMPL}", script("a", "on_fail = \"impl\"\n")), "より前に無い"),
            (format!("{}{}", script("a", ""), script("b", "on_fail = \"a\"")), "エージェントの段でない"),
            (format!("{IMPL}{}", script("a", "on_fail = \"impl\"\nmax_failures = 0")), "1 以上"),
            (script("a", "max_failures = 2"), "on_fail と一緒"),
            (script("a", "builtin = \"checks\""), "どちらか1つ"),
            ("[[step]]\nid = \"a\"\nkind = \"script\"\n".into(), "どちらか1つ"),
            ("[[step]]\nid = \"a\"\nkind = \"script\"\nrun = []\n".into(), "流すコマンド"),
            (script("a", "tier = \"light\""), "tier は書けない"),
            (script("a", "typo = 1"), "typo"),
            (IMPL.replace("implement", "desk"), "desk は使えない"),
            (IMPL.replace("tier = \"light\"", ""), "tier が無い"),
            (gate("[]"), "require が無い"),
            (gate("[\"ci\", \"ci\"]"), "2回ある"),
            (gate("[\"no\"]"), "という段が無い"),
            (format!("{IMPL}{}", gate("[\"impl\"]")), "通ったかどうかを持つ段"),
            (format!("{IMPL}{pass}{}", gate("[\"r\"]")), "関門に使えない"),
            (format!("{}{IMPL}{}", script("a", ""), gate("[\"ci\", \"a\"]")), "あいだに、エージェントの段 \"impl\""),
            ("[[step]]\nid = \"m\"\nkind = \"script\"\nbuiltin = \"merge\"\n".into(), "関門の段"),
            (
                format!(
                    "{}{}[[step]]\nid = \"m\"\nkind = \"script\"\nbuiltin = \"merge\"\n",
                    gate("[\"ci\"]"),
                    script("a", "")
                ),
                "関門の段",
            ),
        ] {
            let got = errs(&steps);
            assert!(got.contains(want), "{want:?} が無い: {got}\n{steps}");
        }
    }

    #[test]
    fn all_mistakes_are_told_at_once() {
        let got = errs(
            "[[step]]\nid = \"a\"\nkind = \"script\"\nrun = [\"x\"]\non_fail = \"no\"\n\
             [[step]]\nid = \"g\"\nkind = \"gate\"\nrequire = [\"nai\"]\n",
        );
        assert_eq!(got.lines().count(), 2, "{got}");
        // 型の間違い・足りない項目がある段があっても、ほかの段の間違いと、段どうしのつながりの間違いを言う
        let got = errs(&format!(
            "{IMPL}[[step]]\nid = \"a\"\nkind = \"review\"\ntier = \"hevy\"\non_fail = \"impl\"\n\
             [[step]]\nid = \"b\"\nkind = \"review\"\non_fail = \"impl\"\n\
             [[step]]\nkind = \"script\"\nrun = [\"x\"]\n\
             [[step]]\nid = \"g\"\nkind = \"gate\"\nrequire = [\"a\", \"b\", \"cheks\"]\non_fail = \"implment\"\n"
        ));
        let lines: Vec<&str> = got.lines().collect();
        assert_eq!(lines.len(), 5, "{got}");
        for (l, want) in lines.iter().zip(["hevy", "\"b\": tier が無い", "4 番目の段", "implment", "cheks"]) {
            assert!(l.contains(want), "{want:?} が無い: {l}");
        }
    }

    #[test]
    fn own_definitions_win_and_broken_ones_do_not_fall_back() {
        let dir = std::env::temp_dir().join(format!("garenne-workflow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // フォルダが無いか、決まらなければ、同梱のものだけ
        assert_eq!(list(None).unwrap(), [("change".to_string(), Source::Bundled)]);
        assert_eq!(list(Some(&dir)).unwrap(), [("change".to_string(), Source::Bundled)]);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("change.toml"), format!("{HEAD}{IMPL}")).unwrap();
        std::fs::write(dir.join("memo.txt"), "読まない").unwrap();
        let (src, wf) = load(Some(&dir), "change").unwrap();
        assert_eq!((src, wf.steps.len()), (Source::File(dir.join("change.toml")), 1));
        std::fs::write(dir.join("change.toml"), "こわれている").unwrap();
        assert!(load(Some(&dir), "change").is_err());
        assert!(load(Some(&dir), "nai").is_err());
        std::fs::write(dir.join("Bad.toml"), format!("{HEAD}{IMPL}")).unwrap();
        assert!(format!("{:#}", load(Some(&dir), "Bad").unwrap_err()).contains("ファイルの名前"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

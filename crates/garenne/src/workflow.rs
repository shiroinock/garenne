//! ワークフローの定義:読み込みと、始める前の確かめ(設計の文書の「7. ワークフローと方針」の「定義の書き方」)。
//! 進めている様子は `flow.rs`、段を実際に動かすのは本体(`server/flows.rs`)。
//!
//! 定義は、段を上から並べた TOML。書けることは「順に進む」「落ちたら前の段に戻る」「上限に達したら人に聞く」だけで、
//! 条件式や入れ子は持たない。間違いはタスクを始める前に、見つかったものを全部まとめて断る。
//!
//! 置き場所は、同梱のもの(`workflows/*.toml`)と `$XDG_CONFIG_HOME/garenne/workflows/*.toml`。同じ名前なら、後の方が
//! 勝つ。リポジトリの中のものは読まない(リポジトリごとの違いは方針に書く)。

use crate::session::Role;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// 関門が見る、段ではないもの:PR の CI
pub const CI: &str = "ci";
/// 落ちてよい回数・レビューの回数を書いていないときの上限
pub const DEFAULT_LIMIT: u32 = 3;

/// 段の数の上限(進み方をたどるとき、段の番号を u64 のビットで持つので、64 まで)
const MAX_STEPS: usize = 64;

/// 同梱する定義(名前と中身)
const BUNDLED: &[(&str, &str)] = &[("change", include_str!("../workflows/change.toml"))];

/// 重さの段階。どのエージェントとモデルに当てるかは、プロファイルが決める
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    Light,
    Standard,
    Heavy,
}

/// 本体が持つスクリプト
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Builtin {
    /// 方針から集めた検査を流す
    Checks,
    /// push して PR を作る
    OpenPr,
    /// PR をマージする(すぐ前の関門を通った head だけ)
    Merge,
    /// 下書きの PR に付いた CI が通るのを待つ
    DraftCi,
    /// PR の下書きを外す。この段のあるワークフローは、PR を下書きで出す
    Ready,
    /// 採用しなかった小さい指摘を、設定で名指しした issue に残す
    Nits,
}

/// レビューの上限に達したときの扱い
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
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
    /// 方針の手順で、変更を実際に動かして確かめ、結果と証拠を残す。落ちたら `back` に戻る
    Verify { tier: Tier, back: Back },
    /// 並べたものが、どれも今の head で通っていることを確かめる
    Gate { require: Vec<String>, back: Option<Back> },
    /// 人の承認。`back` が無ければ、断られたらそこで止まる
    Approval { back: Option<Back> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    /// 人に見せる名前。書いていなければ ID を見せる
    pub label: Option<String>,
    pub kind: StepKind,
}

impl Step {
    /// GitHub の様子を見て進む段か(下書きの CI・下書きを外す・関門・マージ。人が、済んだことにはできない)
    pub fn guards(&self) -> bool {
        let of = |b: Builtin| matches!(&self.kind, StepKind::Script { script: Script::Builtin(x), .. } if *x == b);
        self.sees_policy_ci() || of(Builtin::DraftCi) || of(Builtin::Ready)
    }

    /// 方針が GitHub で見るとした検査(`ci`)を、名前で全部確かめる段か(関門・マージ。下書きの CI を待つ段は、下書きで流れた分だけを見る)
    pub fn sees_policy_ci(&self) -> bool {
        matches!(self.kind, StepKind::Gate { .. } | StepKind::Script { script: Script::Builtin(Builtin::Merge), .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workflow {
    pub description: String,
    pub steps: Vec<Step>,
}

impl Workflow {
    /// 段 `b` の ID(無ければ None)
    pub fn builtin(&self, b: Builtin) -> Option<&str> {
        let is = |s: &&Step| matches!(&s.kind, StepKind::Script { script: Script::Builtin(x), .. } if *x == b);
        self.steps.iter().find(is).map(|s| s.id.as_str())
    }

    /// PR を下書きで出すか
    pub fn drafts(&self) -> bool {
        self.builtin(Builtin::Ready).is_some()
    }
}

// ---- 読み込み ----

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum RawKind {
    Agent,
    Script,
    Review,
    Verify,
    Gate,
    Approval,
}

/// 定義の形([`crate::records`])。定義は、始めたときのものがタスクの記録に入る
pub(crate) fn shape() -> crate::records::Form {
    crate::records::read_as_written::<RawDef>()
}

/// 定義の全体の形([`parse`] が確かめるものと同じ)
#[derive(schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct RawDef {
    description: String,
    step: Vec<RawStep>,
}

/// 段の TOML のままの形。種類ごとに使える項目が違うのは `step` で確かめる(どの段の何が違うのかを、段の名前で言うため)
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct RawStep {
    id: String,
    label: Option<String>,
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
pub(crate) fn valid_name(s: &str) -> bool {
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
    // 画面で工程を横に並べるので、短い1行だけ
    if r.label.as_ref().is_some_and(|l| l.trim().is_empty() || l.chars().count() > 16 || l.contains(char::is_control)) {
        err("label は、16 字までの1行".into());
    }
    for (name, set, ok) in [
        ("role", r.role.is_some(), r.kind == Agent),
        ("tier", r.tier.is_some(), matches!(r.kind, Agent | Review | Verify)),
        ("builtin", r.builtin.is_some(), r.kind == Script),
        ("run", r.run.is_some(), r.kind == Script),
        ("other_agent", r.other_agent.is_some(), review),
        ("require", r.require.is_some(), r.kind == Gate),
        ("on_fail", r.on_fail.is_some(), r.kind != Agent),
        ("max_failures", r.max_failures.is_some(), matches!(r.kind, Script | Verify | Gate | Approval)),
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
        Verify => {
            if r.tier.is_none() {
                need("tier");
            }
            if back.is_none() {
                need("on_fail");
            }
            StepKind::Verify { tier: r.tier?, back: back? }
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
    Some(Step { id, label: r.label, kind })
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
            StepKind::Verify { back, .. } => Some(&back.to),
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
                        Some((_, Some(StepKind::Agent { .. } | StepKind::Gate { .. }))) => err(format!(
                            "require の {r:?} は、通ったかどうかを持つ段(script・verify・review・approval)でない"
                        )),
                        Some((_, Some(StepKind::Review { on_limit: OnLimit::Pass, .. }))) => err(format!(
                            "require の {r:?} は、上限のあと流さずに通る(on_limit = \"pass\")ので、関門に使えない"
                        )),
                        Some(_) => {}
                    }
                }
            }
        }
    }
}

/// 段を進めている途中の様子(進み方を変えるものだけ)
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct At {
    step: usize,
    /// 今の head で通っている段(関門が求めるものだけ。段の番号のビット)
    passed: u64,
    /// 今の head が PR に入っている
    pushed: bool,
    /// すぐ前の関門を、今の head で通った
    gated: bool,
    /// 今の head がマージ済み
    merged: bool,
    /// PR が下書き
    draft: bool,
}

/// 実際に進めたときの行き詰まりを探す。段ごとに通る・落ちるの両方をたどり、あり得る様子を全部見る。
///
/// 写したこと:エージェントの段は head を進め、それまでに通ったものは今の head では通っていないことになる。ほかの段は
/// head を進めない(`run` のコマンドがコミットすることは考えない)。エージェントの段がまだ来ていないうちは、PR が先に
/// あるとみなす(依存の更新のように、できている PR から始める流れのため)。回数の上限は見ない(上限に達したら人に
/// 聞くだけで、進み方は増えないので)。
fn check_flow(steps: &[Step], errs: &mut Vec<String>) {
    let find = |id: &str| steps.iter().position(|s| s.id == id);
    let bit = |i: usize| 1u64 << i;
    let needed = steps.iter().fold(0, |n, s| match &s.kind {
        StepKind::Gate { require, .. } => require.iter().filter_map(|r| find(r)).fold(n, |n, j| n | bit(j)),
        _ => n,
    });
    let is_merge = |s: &Step| matches!(s.kind, StepKind::Script { script: Script::Builtin(Builtin::Merge), .. });
    let merges = steps.iter().any(is_merge);
    let builtin =
        |s: &Step, b: Builtin| matches!(&s.kind, StepKind::Script { script: Script::Builtin(x), .. } if *x == b);
    let drafts = steps.iter().any(|s| builtin(s, Builtin::Ready));

    let start = At { step: 0, passed: 0, pushed: true, gated: false, merged: false, draft: false };
    let mut seen = std::collections::HashSet::from([start]);
    // 幅優先でたどるので、見つかるのは一番短い進み方
    let mut queue = std::collections::VecDeque::from([(start, Vec::new())]);
    let mut told = BTreeSet::new();
    while let Some((at, mut path)) = queue.pop_front() {
        let mut tell = |key: String, path: &[usize], why: String| {
            if told.insert(key) {
                let way: Vec<&str> = path.iter().map(|&i| steps[i].id.as_str()).collect();
                errs.push(format!("{} と進むと、{why}", way.join(" → ")));
            }
        };
        let Some(s) = steps.get(at.step) else {
            if merges && !at.merged {
                tell("end".into(), &path, "最後まで進んでも、マージされていない分が残る".into());
            }
            continue;
        };
        path.push(at.step);
        let next = At { step: at.step + 1, gated: false, ..at };
        let pass = At { passed: at.passed | (bit(at.step) & needed), ..next };
        // 落ちたときに戻る先(通ったものは、戻った先のエージェントの段が head を進めるときに消える)
        let back = |to: &str| find(to).map(|step| At { step, ..next });
        let mut go = Vec::new();
        match &s.kind {
            StepKind::Agent { .. } => go.push(At { passed: 0, pushed: false, merged: false, ..next }),
            StepKind::Script { script, back: b } => {
                go.extend(b.as_ref().and_then(|b| back(&b.to)));
                if *script == Script::Builtin(Builtin::OpenPr) {
                    go.push(At { pushed: true, draft: drafts, ..pass });
                } else if builtin(s, Builtin::DraftCi) || builtin(s, Builtin::Ready) {
                    if !at.pushed {
                        tell(format!("{}/pr", s.id), &path, format!("PR に入っていない分を残して {} に来る", s.id));
                    }
                    go.push(At { draft: at.draft && !builtin(s, Builtin::Ready), ..pass });
                } else if is_merge(s) {
                    // 関門を通ってからマージまでのあいだに段があると、そこで PR が変わりうるので、すぐ前に求める
                    if at.merged {
                        tell(
                            format!("{}/merged", s.id),
                            &path,
                            format!("もうマージした head のまま、また {} に来る", s.id),
                        );
                    } else if !at.gated {
                        tell(format!("{}/gate", s.id), &path, format!("関門をすぐ前に通らずに {} に来る", s.id));
                    } else if !at.pushed {
                        tell(format!("{}/pr", s.id), &path, format!("PR に入っていない分を残して {} に来る", s.id));
                    }
                    go.push(At { merged: true, ..pass });
                } else {
                    go.push(pass);
                }
            }
            StepKind::Review { on_fail, on_limit, .. } => {
                go.extend(back(on_fail));
                go.push(pass);
                // 上限のあとは、流さずに通る
                if *on_limit == OnLimit::Pass {
                    go.push(next);
                }
            }
            StepKind::Verify { back: b, .. } => {
                go.extend(back(&b.to));
                go.push(pass);
            }
            StepKind::Approval { back: b } => {
                go.extend(b.as_ref().and_then(|b| back(&b.to)));
                go.push(pass);
            }
            StepKind::Gate { require, back: b } => {
                let mut open = true;
                if at.draft {
                    open = false;
                    tell(format!("{}/draft", s.id), &path, format!("PR が下書きのまま {} に来る", s.id));
                }
                for r in require {
                    let (ok, why) = match find(r) {
                        Some(j) => (at.passed & bit(j) != 0, format!("{r} が、今の head では通っていない")),
                        None => (at.pushed, format!("今の head が PR に入っていないので、{CI} が流れない")),
                    };
                    if !ok {
                        open = false;
                        tell(format!("{}/{r}", s.id), &path, format!("{} の関門を通れない({why})", s.id));
                    }
                }
                go.extend(b.as_ref().and_then(|b| back(&b.to)));
                if open {
                    go.push(At { gated: true, ..pass });
                }
            }
        }
        for n in go {
            if seen.insert(n) {
                queue.push_back((n, path.clone()));
            }
        }
    }
}

/// 定義を読んで確かめる。間違いは、見つかったものを全部まとめて返す(TOML として読めないときは、そこだけ)
pub fn parse(text: &str) -> Result<Workflow> {
    // 最上位の項目も段も1つずつ読む(1つの間違いで、ほかの間違いを隠さないように)
    let mut top: toml::Table = toml::from_str(text).map_err(|e| anyhow::anyhow!("{}", e.to_string().trim_end()))?;
    let mut errs = Vec::new();
    let description = match top.remove("description") {
        Some(toml::Value::String(d)) if !d.trim().is_empty() => d,
        Some(toml::Value::String(_)) => {
            errs.push("description が空".to_string());
            String::new()
        }
        Some(_) => {
            errs.push("description は文字列で書く".to_string());
            String::new()
        }
        None => {
            errs.push("description が無い".to_string());
            String::new()
        }
    };
    let raw_steps = match top.remove("step").map(toml::Value::try_into::<Vec<toml::Table>>) {
        Some(Ok(v)) if !v.is_empty() => v,
        Some(Err(_)) => {
            errs.push("段は [[step]] で書く".to_string());
            Vec::new()
        }
        _ => {
            errs.push("段([[step]])が1つも無い".to_string());
            Vec::new()
        }
    };
    errs.extend(top.keys().map(|k| format!("最上位に {k:?} は書けない(書けるのは description と [[step]])")));
    let mut ids: Vec<String> = Vec::new();
    let mut steps = Vec::new();
    for (i, t) in raw_steps.into_iter().enumerate() {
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
    if steps.len() > MAX_STEPS {
        errs.push(format!("段が多すぎる({} 個。{MAX_STEPS} 個まで)", steps.len()));
    }
    check_links(&ids, &steps, &mut errs);
    let steps: Vec<Step> = steps.into_iter().flatten().collect();
    // 進み方は、段とつながりが正しいときだけたどれる
    if errs.is_empty() {
        check_flow(&steps, &mut errs);
    }
    if !errs.is_empty() {
        bail!("{}", errs.join("\n"));
    }
    Ok(Workflow { description, steps })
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
    let (_, src) = find(dir, name)?;
    let wf = read(name, &src).with_context(|| format!("ワークフロー {name:?}({src})が使えない"))?;
    Ok((src, wf))
}

fn read(name: &str, src: &Source) -> Result<Workflow> {
    parse(&text(name, src)?)
}

fn text(name: &str, src: &Source) -> Result<String> {
    match src {
        Source::Bundled => {
            let (_, text) = BUNDLED.iter().find(|(n, _)| *n == name).context("同梱に無い")?;
            Ok(text.to_string())
        }
        Source::File(p) => file_text(p),
    }
}

/// 名前の定義を、確かめたうえで TOML のまま返す(タスクの記録に写すため)
pub fn load_text(dir: Option<&Path>, name: &str) -> Result<(String, Workflow)> {
    let (_, src) = find(dir, name)?;
    let def = text(name, &src).with_context(|| format!("ワークフロー {name:?}({src})が使えない"))?;
    let wf = parse(&def).with_context(|| format!("ワークフロー {name:?}({src})が使えない"))?;
    Ok((def, wf))
}

fn find(dir: Option<&Path>, name: &str) -> Result<(String, Source)> {
    list(dir)?
        .into_iter()
        .find(|(n, _)| n == name)
        .with_context(|| format!("ワークフロー {name:?} が無い(garenne workflow list で見る)"))
}

/// ファイルの定義を読んで確かめる
pub fn read_file(p: &Path) -> Result<Workflow> {
    parse(&file_text(p)?)
}

fn file_text(p: &Path) -> Result<String> {
    let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !valid_name(&name) {
        bail!("ファイルの名前(拡張子の前)は、小文字の英字で始め、小文字の英字・数字・- だけで 32 文字まで: {name:?}");
    }
    std::fs::read_to_string(p).context("読めない")
}

// ---- 見せる ----

impl Tier {
    pub fn name(self) -> &'static str {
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
                    Script::Builtin(Builtin::DraftCi) => write!(f, "下書きの PR に付いた CI が通るのを待つ")?,
                    Script::Builtin(Builtin::Ready) => write!(f, "PR の下書きを外す")?,
                    Script::Builtin(Builtin::Nits) => write!(f, "採用しなかった小さい指摘を issue に残す")?,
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
            StepKind::Verify { tier, back: b } => write!(
                f,
                "方針の手順で、動かして確かめる({})。落ちたら {} に戻り、{} 回落ちたら人に聞く。手順が無ければ飛ばす",
                tier.name(),
                b.to,
                b.max_failures
            ),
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
        assert_eq!(
            ids,
            [
                "implement",
                "checks",
                "second-eye",
                "review",
                "open-pr",
                "draft-ci",
                "verify",
                "ready",
                "gate",
                "merge",
                "nits"
            ]
        );
        assert!(matches!(wf.steps[3].kind, StepKind::Review { max_rounds: 3, on_limit: OnLimit::Ask, .. }));
    }

    #[test]
    fn a_draft_must_be_lifted_before_the_gate() {
        let one = |id: &str| format!("[[step]]\nid = \"{id}\"\nkind = \"script\"\nbuiltin = \"{id}\"\n");
        let gate = "[[step]]\nid = \"g\"\nkind = \"gate\"\nrequire = [\"ci\"]\n";
        let (pr, ci, ready) = (one("open-pr"), one("draft-ci"), one("ready"));
        let good = parse(&format!("{HEAD}{IMPL}{pr}{ci}{ready}{gate}")).unwrap();
        assert!(good.drafts() && good.builtin(Builtin::DraftCi) == Some("draft-ci"));
        assert!(errs(&format!("{IMPL}{pr}{gate}{ready}")).contains("下書きのまま g に来る"));
        assert!(errs(&format!("{IMPL}{ci}{pr}{ready}{gate}")).contains("PR に入っていない分を残して draft-ci"));
        // 下書きを使わなくてもよい
        assert!(!parse(&format!("{HEAD}{IMPL}{pr}{gate}")).unwrap().drafts());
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
            ("[[step]]\nid = \"v\"\nkind = \"verify\"\ntier = \"light\"\n".into(), "on_fail が無い"),
            (gate("[]"), "require が無い"),
            (gate("[\"ci\", \"ci\"]"), "2回ある"),
            (gate("[\"no\"]"), "という段が無い"),
            (format!("{IMPL}{}", gate("[\"impl\"]")), "通ったかどうかを持つ段"),
            (format!("{IMPL}{pass}{}", gate("[\"r\"]")), "関門に使えない"),
        ] {
            let got = errs(&steps);
            assert!(got.contains(want), "{want:?} が無い: {got}\n{steps}");
        }
    }

    /// 段の並びを短い記法で書く:a=実装 c=検査 r=レビュー(1回で通す) v=動かして確かめる p=open-pr g=関門(前の c と ci) m=merge。
    /// 落ちたら、最初の実装の段に戻る
    fn flow(s: &str) -> String {
        let first = s.find('a');
        let mut out = String::new();
        for (i, c) in s.char_indices() {
            let back = first.filter(|f| *f < i).map(|f| format!("on_fail = \"a{f}\"\n")).unwrap_or_default();
            out += &format!("[[step]]\nid = \"{c}{i}\"\n");
            out += &match c {
                'a' => "kind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n".to_string(),
                'c' => format!("kind = \"script\"\nbuiltin = \"checks\"\n{back}"),
                'v' => format!("kind = \"verify\"\ntier = \"light\"\n{back}"),
                'r' => format!("kind = \"review\"\ntier = \"light\"\nmax_rounds = 1\non_limit = \"pass\"\n{back}"),
                'p' => "kind = \"script\"\nbuiltin = \"open-pr\"\n".to_string(),
                'g' => {
                    let req = s[..i].rfind('c').map(|j| format!("\"c{j}\", ")).unwrap_or_default();
                    format!("kind = \"gate\"\nrequire = [{req}\"ci\"]\n{back}")
                }
                'm' => "kind = \"script\"\nbuiltin = \"merge\"\n".to_string(),
                _ => unreachable!(),
            };
        }
        out
    }

    #[test]
    fn dead_ends_are_told_with_the_way_there() {
        // できている PR から始める流れ・マージまで行かない流れも通す
        for ok in ["a", "ac", "acpgm", "arcpgm", "gm", "cgm", "aacpgm", "acpg", "pgm", "apgmapgm", "acvpgm"] {
            let got = parse(&format!("{HEAD}{}", flow(ok)));
            assert!(got.is_ok(), "{ok}: {:#}", got.unwrap_err());
        }
        for (steps, want) in [
            // PR を作ったあとに実装が進む
            ("apagm", "a0 → p1 → a2 → g3 と進むと、g3 の関門を通れない(今の head が PR に入っていない"),
            ("agm", "a0 → g1 と進むと、g1 の関門を通れない(今の head が PR に入っていない"),
            // 検査のあとに実装が進む
            ("acapgm", "g4 の関門を通れない(c1 が、今の head では通っていない)"),
            ("m", "m0 と進むと、関門をすぐ前に通らずに m0 に来る"),
            ("acpgcm", "関門をすぐ前に通らずに m5 に来る"),
            ("acpgma", "マージされていない分が残る"),
            ("acpgmgm", "もうマージした head のまま、また m6 に来る"),
        ] {
            let got = errs(&flow(steps));
            assert!(got.contains(want), "{steps}: {want:?} が無い: {got}");
        }
        // 関門が ci を求めなくても、PR に入っていない分があればマージに進めない
        let got = errs(&flow("acgm").replace(", \"ci\"", ""));
        assert!(got.contains("PR に入っていない分を残して m3 に来る"), "{got}");
    }

    /// 6 段までの並びを全部作り、受け付けたものが、どう落ちても行き詰まらず、正しい head だけをマージすることを、
    /// コミットの番号を実際に進めて確かめる(`check_flow` の写し方とは別の書き方で見る)
    #[test]
    fn accepted_flows_never_merge_the_wrong_head() {
        let mut accepted = 0;
        for n in 1..=6u32 {
            for mut k in 0..6usize.pow(n) {
                let s: String = (0..n)
                    .map(|_| {
                        let c = b"acrpgm"[k % 6] as char;
                        k /= 6;
                        c
                    })
                    .collect();
                // レビューは戻る先の実装の段が要る
                if s.find('r').is_some_and(|r| s.find('a').is_none_or(|a| a > r)) {
                    continue;
                }
                let ok = parse(&format!("{HEAD}{}", flow(&s))).is_ok();
                accepted += u32::from(ok);
                // `fails` のビットで、落ちうる段に来るたびに落とすかを決める
                let bad = (0..32u32).any(|fails| !runs_well(s.as_bytes(), fails));
                assert_eq!(ok, !bad, "{s}");
            }
        }
        assert!(accepted > 100, "{accepted}");
    }

    /// 並びを1回動かす。行き詰まる・違う head をマージする・マージし残すなら false
    fn runs_well(s: &[u8], mut fails: u32) -> bool {
        let first = s.iter().position(|c| *c == b'a');
        let (mut head, mut pr, mut merged, mut gated) = (0, 0, None, None);
        let mut checked = vec![None; s.len()];
        let mut i = 0;
        while i < s.len() {
            let was_gated = gated.take();
            let mut fail = || {
                let f = fails & 1 == 1;
                fails >>= 1;
                f && first.is_some_and(|f| f < i)
            };
            match s[i] {
                b'a' => head += 1,
                b'c' if fail() => {
                    i = first.unwrap();
                    continue;
                }
                b'c' => checked[i] = Some(head),
                b'r' if fail() => {
                    i = first.unwrap();
                    continue;
                }
                b'r' => {}
                b'p' => pr = head,
                b'g' => {
                    let c = s[..i].iter().rposition(|c| *c == b'c');
                    if pr != head || c.is_some_and(|c| checked[c] != Some(head)) {
                        return false;
                    }
                    if fail() {
                        i = first.unwrap();
                        continue;
                    }
                    gated = Some(head);
                }
                b'm' if was_gated != Some(head) || pr != head || merged == Some(head) => return false,
                b'm' => merged = Some(head),
                _ => unreachable!(),
            }
            i += 1;
        }
        !s.contains(&b'm') || merged == Some(head)
    }

    #[test]
    fn all_mistakes_are_told_at_once() {
        let got = errs(
            "[[step]]\nid = \"a\"\nkind = \"script\"\nrun = [\"x\"]\non_fail = \"no\"\n\
             [[step]]\nid = \"g\"\nkind = \"gate\"\nrequire = [\"nai\"]\n",
        );
        assert_eq!(got.lines().count(), 2, "{got}");
        // 最上位の間違いがあっても、段の間違いを言う
        let got = format!("{:#}", parse("namae = 1\n[[step]]\nid = \"a\"\nkind = \"nai\"\n").unwrap_err());
        let lines: Vec<&str> = got.lines().collect();
        assert_eq!(lines.len(), 3, "{got}");
        for (l, want) in lines.iter().zip(["description が無い", "namae", "段 \"a\""]) {
            assert!(l.contains(want), "{want:?} が無い: {l}");
        }
        assert!(format!("{:#}", parse("description = \"x\"\nstep = 1").unwrap_err()).contains("[[step]] で書く"));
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

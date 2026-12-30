//! マージを頼んでよいという許し。
//!
//! 許し([`Permit`])は、ここでしか作れず、マージを頼む関数は、これが無いと呼べない。作り方は2つだけ:人が、その commit の
//! マージをよいと言った([`Permit::human`])か、任せる範囲の表で任せてあると示せた([`Left`])。[`Left`] は、ふつうのマージの条件が
//! 全部そろっているときだけ、表の `merge` に従う。1つでも欠けるか、分からなければ、`merge_other` と慎重なほうに合わせる
//! (初めの表では、必ず人に聞く)。段を「このまま進める」・CI が無くても関門を通してよい、と人が答えたことは、マージの許しに
//! 数えない。

use crate::flow::{Consent, Flow, RunResult, StepRun};
use crate::github::{Seen, one_line};
use crate::review::Severity;
use crate::scope::Level;
use crate::workflow::{Builtin, Script, Step, StepKind};

/// ふつうのマージかを決める事実。`pr` は、頼む直前に GitHub から読んだもの
#[derive(Clone, Copy)]
pub struct Facts<'a> {
    pub head: &'a str,
    pub pr: &'a Seen,
    pub flow: &'a Flow,
    /// マージの段より前の段
    pub steps: &'a [Step],
    /// 変えたファイル(分からなければ無し)
    pub files: Option<&'a [String]>,
    /// 残した小さい指摘を、マージのあとに issue に書く
    pub nits_kept: bool,
    /// マージは人が決める、となったわけ(`TaskRec::human_merges`)
    pub words: Option<&'a str>,
    /// 人が、エージェントの質問に添えた言葉があるか、まだ答えていない質問がある(だれも読まずには進めない)
    pub said: bool,
}

/// 任せてあると示せたもの
#[derive(Debug)]
pub struct Left {
    head: String,
    level: Level,
    odd: Vec<String>,
    /// 通っている CI の数
    ci: usize,
}

/// マージを頼んでよいという許し(その commit だけ)
#[derive(Debug)]
pub struct Permit {
    head: String,
    why: String,
}

/// 見分けた結果
#[derive(Debug)]
pub enum Judged {
    Left(Left),
    /// 人に聞く。ふつうのマージの条件から外れるところ(無ければ、表で人に聞くことにしてある)
    Human(Vec<String>),
}

impl Permit {
    /// 人が、`head` のマージをよいと言っている
    pub fn human(f: &Flow, head: &str) -> Option<Permit> {
        f.consented(Consent::Merge, head)
            .then(|| Permit { head: head.into(), why: "人が、マージしてよいと答えた".into() })
    }

    pub fn head(&self) -> &str {
        &self.head
    }

    /// 許しになった、わけ(記録に残す)
    pub fn why(&self) -> &str {
        &self.why
    }
}

impl Left {
    /// 窓口が決めるのを待つか(偽なら、聞かずに進めてよい)
    pub fn asks_desk(&self) -> bool {
        self.level == Level::Tell
    }

    /// ふつうのマージの条件から外れるところ(人が、それでも任せると表で決めてあるもの)
    pub fn odd(&self) -> &[String] {
        &self.odd
    }

    /// 頼んでよいか。待つこと(`held`)が残っているあいだは、任せてあっても進めない。`why` は、いま窓口に見せるわけ(窓口が
    /// 決めたときに見せたものと違えば、その許しは使わない)
    pub fn permit(self, f: &Flow, held: bool, why: &str) -> Option<Permit> {
        let ok = match self.level {
            Level::Go => true,
            Level::Tell => f.desk_ok.iter().any(|d| d.on == self.head && d.seen == why),
            Level::Ask => false,
        };
        let who = match self.level {
            Level::Go => "任せる範囲の表で、聞かずに進めることにしてある",
            _ => "任せる範囲の表で窓口に任せてあり、窓口が決めた",
        };
        let how = match self.odd.is_empty() {
            true => format!("CI {} 件が全部緑・直していない重い指摘 0 件・守りに関わるファイルの変更なし", self.ci),
            false => format!("ふつうのマージと違うところ: {}", self.odd.join("、")),
        };
        (ok && !held).then(|| Permit { head: self.head, why: format!("{who}({how})") })
    }
}

/// 表の `merge` と `merge_other` から、だれが決めるかを見分ける
pub fn judge(facts: &Facts, merge: Level, other: Level) -> Judged {
    let mut odd = odd(facts);
    // 表をどう決めてあっても、人が口を出したか、人に上げたものは、人が決める
    if let Some(w) = facts.words {
        odd.insert(0, format!("{}。そのあと、人はまだマージしてよいと言っていない", one_line(w)));
        return Judged::Human(odd);
    }
    let level = if odd.is_empty() { merge } else { merge.max(other) };
    // 言葉にマージのことが書いてあるかは、本体には分からない。聞かずに進めることにしてあっても、窓口が読む
    let level = if facts.said { level.max(Level::Tell) } else { level };
    match level {
        Level::Ask => Judged::Human(odd),
        level => Judged::Left(Left { head: facts.head.into(), level, odd, ci: facts.pr.checks.len() }),
    }
}

/// ふつうのマージの条件のうち、そろったと示せないもの。どの条件も、そろったと言えるときだけ外す
fn odd(x: &Facts) -> Vec<String> {
    let mut out = Vec::new();
    if x.pr.head != x.head {
        out.push("確かめた中身と、PR の中身が違う".into());
    }
    // CI:1つ以上付いていて、必須でないものも含めて、全部が通っている
    if x.pr.checks.is_empty() {
        out.push("PR に CI が付いていない".into());
    }
    let open = x.pr.checks.iter().filter(|c| c.ok != Some(true));
    out.extend(open.map(|c| format!("CI が通っていない: {}", one_line(&c.name))));
    if x.pr.running > 0 {
        out.push("CI が、まだ終わっていない".into());
    }
    // 段:いまの commit で通っている。流さなかったと決まりで言えるものは、レビューのほかなら、よい
    let mut reviewed = false;
    for s in x.steps {
        let name = one_line(s.label.as_deref().unwrap_or(&s.id));
        let mut runs = x.flow.runs.iter().rev().filter(|r| r.step == s.id && r.head == x.head && r.result.is_some());
        let last = runs.next();
        let result = last.and_then(|r| r.result);
        let before = runs.find(|r| r.result != Some(RunResult::Waived));
        match &s.kind {
            StepKind::Review { .. } => {
                let seen = last.filter(|r| r.review.is_some()).or(before);
                out.extend(seen.into_iter().flat_map(unfixed));
                match result {
                    Some(RunResult::Passed) if last.is_some_and(|r| r.review.is_some()) => reviewed = true,
                    // 決めた回数を流したあとの、別の目のレビュー
                    Some(RunResult::Skipped) => {}
                    _ => out.push(format!("{name}が、いまの中身で通っていない")),
                }
            }
            // 人が飛ばすと決めたもの(確かめ残しだけのときも)は、通ったことにしない
            StepKind::Verify { .. }
            | StepKind::Script { script: Script::Run(_) | Script::Builtin(Builtin::Checks), .. } => match result {
                Some(RunResult::Passed | RunResult::Skipped) => {}
                _ => out.push(format!("{name}が、いまの中身で通っていない")),
            },
            _ => {}
        }
    }
    if !reviewed {
        out.push("いまの中身を見て通ったレビューが無い".into());
    }
    // 残した小さい指摘は、忘れないように書き残せる
    let nits = crate::merge::nits(x.flow).len();
    if nits > 0 && !x.nits_kept {
        out.push(format!(
            "小さい指摘 {nits} 件が、issue に書き残されない(書く先が決まっていないか、表で人に聞くことにしてある)"
        ));
    }
    // 守り
    match x.files {
        None => out.push("変えたファイルが分からない".into()),
        Some(files) => {
            let guards = files.iter().filter(|f| f.starts_with(".github/workflows/") || *f == "docs/SECURITY.md");
            out.extend(guards.map(|f| format!("守りに関わるファイルを変えている: {}", one_line(f))));
        }
    }
    out
}

/// 直すと決めたか、まだ決めていない重い指摘。見送ったものは、わけを添えて窓口に出す(窓口が、わけを読んで決める)
fn unfixed(r: &StepRun) -> Vec<String> {
    let Some(v) = &r.review else { return Vec::new() };
    let rejected = |n: u32| v.judgements.iter().any(|j| j.finding == n && !j.accept);
    let open = v.numbered().filter(|(n, f)| f.severity == Severity::Important && !rejected(*n));
    open.map(|(_, f)| format!("直していない重い指摘: {}", one_line(&f.summary))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::Check;
    use serde_json::json;

    const DEF: &str = "description = \"x\"\n\
        [[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
        [[step]]\nid = \"checks\"\nkind = \"script\"\nbuiltin = \"checks\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"verify\"\nkind = \"verify\"\ntier = \"light\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"review\"\nkind = \"review\"\ntier = \"heavy\"\non_fail = \"impl\"\n\
        [[step]]\nid = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
        [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"ci\", \"checks\", \"verify\", \"review\"]\non_fail = \"impl\"\n";

    /// 事実の1つの値と、ふつうのマージの条件を満たすか
    type Case<T> = (&'static str, T, bool);

    fn run(step: &str, head: &str, result: &str, more: serde_json::Value) -> serde_json::Value {
        let mut r = json!({"n": 1, "step": step, "head": head, "started_ms": 0, "ended_ms": 1, "result": result});
        r.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        r
    }

    /// CI・検査・実機・レビュー・ファイル・人のほかの答えの、全部の組み合わせで、1つでも欠けたら窓口にも本体にも任せない
    #[test]
    fn nothing_is_left_unless_every_condition_is_shown() {
        let check = |name: &str, required, ok| Check { name: name.into(), required, ok, started: None };
        let (yes, no) = (Some(true), Some(false));
        let ci: [Case<(Vec<Check>, usize)>; 8] = [
            ("緑", (vec![check("a", true, yes), check("b", false, yes)], 0), true),
            ("必須が無く緑", (vec![check("a", false, yes)], 0), true),
            ("赤", (vec![check("a", true, no)], 0), false),
            ("必須でないものが赤", (vec![check("a", true, yes), check("b", false, no)], 0), false),
            ("途中", (vec![check("a", true, None)], 0), false),
            ("必須でないものが途中", (vec![check("a", true, yes), check("b", false, None)], 0), false),
            ("これから付く", (vec![check("a", true, yes)], 1), false),
            ("無し", (vec![], 0), false),
        ];
        let review = |judged: Option<bool>, important: bool| {
            let severity = if important { "important" } else { "nit" };
            let judgements: Vec<_> = judged.iter().map(|a| json!({"finding": 1, "accept": a, "reason": "r"})).collect();
            json!({"review": {"agent": "claude", "tier": "heavy", "judgements": judgements,
                "findings": [{"severity": severity, "file": "a", "summary": "s", "scenario": "x"}]}})
        };
        let none = json!({"review": {"agent": "claude", "tier": "heavy"}});
        let reviews: [Case<Vec<serde_json::Value>>; 10] = [
            ("指摘なし", vec![run("review", "h", "passed", none.clone())], true),
            ("小さい指摘だけ", vec![run("review", "h", "passed", review(None, false))], true),
            ("重い指摘を見送った", vec![run("review", "h", "passed", review(Some(false), true))], true),
            ("重い指摘を判定していない", vec![run("review", "h", "passed", review(None, true))], false),
            ("採用したまま通った印", vec![run("review", "h", "passed", review(Some(true), true))], false),
            (
                "採用したまま、人が進めた",
                vec![run("review", "h", "failed", review(Some(true), true)), run("review", "h", "waived", json!({}))],
                false,
            ),
            ("前の commit だけ", vec![run("review", "old", "passed", none.clone())], false),
            ("流さずに通した", vec![run("review", "h", "skipped", json!({}))], false),
            ("結果を受け取れない", vec![run("review", "h", "void", json!({}))], false),
            ("無し", vec![], false),
        ];
        let seen = |results: &[&str]| {
            let checks: Vec<_> = results.iter().map(|r| json!({"procedure": 1, "did": "d", "result": r})).collect();
            json!({"verify": {"agent": "claude", "tier": "light", "procedures": ["v.md"], "checks": checks}})
        };
        let waived = || run("verify", "h", "waived", json!({}));
        let verify: [Case<Vec<serde_json::Value>>; 7] = [
            ("通った", vec![run("verify", "h", "passed", seen(&["passed"]))], true),
            ("手順が無い", vec![run("verify", "h", "skipped", json!({}))], true),
            (
                "確かめ残しを人が飛ばした",
                vec![run("verify", "h", "void", seen(&["passed", "unverified"])), waived()],
                false,
            ),
            ("落ちたまま人が進めた", vec![run("verify", "h", "failed", seen(&["failed"])), waived()], false),
            ("結果が無いまま人が進めた", vec![run("verify", "h", "void", json!({})), waived()], false),
            ("前の commit だけ", vec![run("verify", "old", "passed", seen(&["passed"]))], false),
            ("無し", vec![], false),
        ];
        let checks: [Case<Vec<serde_json::Value>>; 4] = [
            ("通った", vec![run("checks", "h", "passed", json!({}))], true),
            (
                "落ちたまま人が進めた",
                vec![run("checks", "h", "failed", json!({})), run("checks", "h", "waived", json!({}))],
                false,
            ),
            ("前の commit だけ", vec![run("checks", "old", "passed", json!({}))], false),
            ("無し", vec![], false),
        ];
        let files: [Case<Option<Vec<String>>>; 4] = [
            ("ふつう", Some(vec!["src/a.rs".into(), "docs/x.md".into()]), true),
            ("CI の設定", Some(vec![".github/workflows/ci.yml".into()]), false),
            ("守りの文書", Some(vec!["a".into(), "docs/SECURITY.md".into()]), false),
            ("分からない", None, false),
        ];
        // ほかの問いへの答えと、別の commit への許しは、数えない
        let consents = [json!([]), json!([["no_ci", "h"], ["policy", "h"], ["merge", "old"], ["resend", "h"]])];
        let steps = crate::workflow::parse(DEF).unwrap().steps;
        let (mut plain, mut all) = (0, 0);
        for (cn, (list, running), c_ok) in &ci {
            for (rn, r, r_ok) in &reviews {
                for (vn, v, v_ok) in &verify {
                    for (kn, k, k_ok) in &checks {
                        let runs: Vec<_> = [&k[..], v, r].concat();
                        for (consent, (fnm, f, f_ok)) in consents.iter().flat_map(|c| files.iter().map(move |f| (c, f)))
                        {
                            for (pr_head, kept) in [("h", true), ("new", true), ("h", false), ("new", false)] {
                                let flow: Flow = serde_json::from_value(json!({"name": "x", "def": DEF, "at": "merge",
                                    "status": {"state": "ready"}, "runs": runs, "consents": consent}))
                                .unwrap();
                                let pr = Seen {
                                    state: crate::task::PrState::Open,
                                    head: pr_head.into(),
                                    base: "main".into(),
                                    draft: false,
                                    mergeable: "MERGEABLE".into(),
                                    merge_state: "CLEAN".into(),
                                    checks: list.clone(),
                                    queue: false,
                                    running: *running,
                                };
                                let x = Facts {
                                    head: "h",
                                    pr: &pr,
                                    flow: &flow,
                                    steps: &steps,
                                    files: f.as_deref(),
                                    nits_kept: kept,
                                    words: None,
                                    said: false,
                                };
                                let noted = kept || *rn != "小さい指摘だけ";
                                let want = noted && *c_ok && *r_ok && *v_ok && *k_ok && *f_ok && pr_head == "h";
                                let what = format!(
                                    "CI {cn}・レビュー {rn}・実機 {vn}・検査 {kn}・ファイル {fnm}・PR {pr_head}"
                                );
                                all += 1;
                                plain += usize::from(want);
                                // 人が文で口を出していれば、ほかが全部そろっていて、表でどう決めてあっても、人が決める
                                for (merge, other) in Level::ALL.into_iter().flat_map(|m| Level::ALL.map(|o| (m, o))) {
                                    let read = Facts { said: true, ..x };
                                    if let Judged::Left(l) = judge(&read, merge, other) {
                                        assert!(l.asks_desk(), "{what}: だれも読まずに進む");
                                    }
                                    let said = Facts { words: Some("まだ"), ..x };
                                    assert!(
                                        matches!(judge(&said, merge, other), Judged::Human(o) if o[0].contains("まだ")),
                                        "{what}"
                                    );
                                }
                                for merge in Level::ALL {
                                    match judge(&x, merge, Level::Ask) {
                                        Judged::Human(odd) => {
                                            assert!(!want || merge == Level::Ask, "{what}: {odd:?}");
                                            assert!(want || !odd.is_empty(), "{what}: わけが無い");
                                        }
                                        Judged::Left(l) => {
                                            assert!(want && merge != Level::Ask, "{what}: 任せてしまう");
                                            // 窓口が決めるまでは、許しにならない
                                            let got = l.permit(&flow, false, "").is_some();
                                            assert_eq!(got, merge == Level::Go, "{what}");
                                        }
                                    }
                                }
                                assert!(Permit::human(&flow, "h").is_none(), "{what}");
                            }
                        }
                    }
                }
            }
        }
        assert!(all == 8 * 10 * 7 * 4 * 2 * 4 * 4 && plain == 2 * 5 * 2 * 2, "{all} {plain}");
    }
}

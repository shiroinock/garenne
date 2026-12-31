//! マージの関門:見えているものから、通すか・待つか・戻すか・聞くかを決める(外には触らない)。
//! 決まりは `spec/workflow_restart.qnt` に合わせる:どの結果も、PR の今の head のものだけを数える。

use crate::flow::{Consent, Flow, RunResult};
use crate::github::Seen;
use crate::task::PrState;

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Pass,
    /// 手などで、もうマージされていた
    Merged,
    /// 待っているもの(人に見せる)
    Wait(String),
    /// 直しに戻す
    Fail(String),
    /// 確かめたものと、PR の head が違う(落ちたのではないので、回数に数えずに直しに戻す)
    Moved(String),
    /// 人の答えが要る
    Ask(Consent, String),
    /// 人かリードが何とかするまで、進めない
    Stuck(String),
}

/// 関門を始めてから、これだけ待ってもよいか
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Waited {
    /// push したものが、PR に映るまで
    pub push: bool,
    /// CI が1つも付かないとき
    pub ci: bool,
}

/// 段 `step` が、commit `head` で通っているか。飛ばしたものと、人がその head で進めると決めたものも数える
pub fn passed(f: &Flow, step: &str, head: &str) -> bool {
    // いちばん新しい結果だけを見る(前に通っていても、あとで落ちたなら通っていない)
    let last = f.runs.iter().rev().find(|r| r.step == step && r.result.is_some());
    last.is_some_and(|r| {
        r.head == head && matches!(r.result, Some(RunResult::Passed | RunResult::Skipped | RunResult::Waived))
    })
}

/// 下書きの PR に付いた CI が、commit `head` で通ったか。CI が1つも付かなければ、待ってから進む(関門が、CI なしで進めてよいかを
/// 人に聞く)
pub fn draft_ci(f: &Flow, pr: &Seen, base: &str, head: &str, waited: Waited) -> Verdict {
    if let Some(v) = apart(pr, base, head, waited) {
        return v;
    }
    if pr.mergeable == "CONFLICTING" || pr.merge_state == "DIRTY" {
        return Verdict::Fail(format!("{base} とぶつかっている。取り込んで直す"));
    }
    match ci(f, pr, head, waited) {
        // これから必須の検査が付くかもしれない
        Verdict::Pass if pr.running > 0 => Verdict::Wait("CI(これから付くもの)".into()),
        Verdict::Ask(..) => Verdict::Pass,
        v => v,
    }
}

/// 今の段より前に下書きの CI を待つ段があるのに、commit `head` では、まだ通っていないか(止まっているあいだに直した、など)
pub fn before_draft_ci(f: &Flow, head: &str) -> bool {
    let Ok(wf) = crate::workflow::parse(&f.def) else { return false };
    let before = wf
        .steps
        .iter()
        .take_while(|s| s.id != f.at)
        .any(|s| Some(s.id.as_str()) == wf.builtin(crate::workflow::Builtin::DraftCi));
    before && wf.builtin(crate::workflow::Builtin::DraftCi).is_some_and(|id| !passed(f, id, head))
}

/// 確かめた commit の、開いている PR でなければ、そのこと
fn apart(pr: &Seen, base: &str, head: &str, waited: Waited) -> Option<Verdict> {
    match pr.state {
        PrState::Merged => return Some(Verdict::Merged),
        PrState::Open => {}
        _ => return Some(Verdict::Stuck("PR が、マージされずに閉じている".into())),
    }
    if pr.base != base {
        let to = crate::github::one_line(&pr.base);
        return Some(Verdict::Stuck(format!("PR の向き先が、既定ブランチ {base} でなく {to}")));
    }
    if pr.head == head {
        return None;
    }
    Some(match waited.push {
        false => Verdict::Wait("push したものが PR に映るの".into()),
        true => Verdict::Moved(format!("PR の head({})が、確かめた commit({head})と違う", pr.head)),
    })
}

/// GitHub と段の結果だけで決まるところ。`base` は既定ブランチ、`head` は関門を始めたときの commit
pub fn judge(f: &Flow, require: &[String], pr: &Seen, base: &str, head: &str, waited: Waited) -> Verdict {
    if let Some(v) = apart(pr, base, head, waited) {
        return v;
    }
    let missing: Vec<&str> =
        require.iter().filter(|r| *r != crate::workflow::CI && !passed(f, r, head)).map(String::as_str).collect();
    if !missing.is_empty() {
        return Verdict::Moved(format!("段 {} が、今の commit({head})では通っていない", missing.join("・")));
    }
    if pr.mergeable == "CONFLICTING" || pr.merge_state == "DIRTY" {
        return Verdict::Fail(format!("{base} とぶつかっている。取り込んで直す"));
    }
    if pr.merge_state == "BEHIND" {
        return Verdict::Fail(format!("GitHub が、{base} の新しい分を取り込むことを求めている"));
    }
    if require.iter().any(|r| r == crate::workflow::CI) {
        match ci(f, pr, head, waited) {
            Verdict::Pass => {}
            v => return v,
        }
        // 下書きを外すと、残りの検査が流れる。外した直後は、下書きのときの緑だけが見える
        if let Some(at) = f.readied(head).and_then(crate::github::stamp) {
            let (_, want) = wanted(pr);
            let after = |c: &crate::github::Check| c.started.as_ref().is_some_and(|s| *s >= at);
            if let Some(c) = want.iter().find(|c| c.required && c.skipped) {
                // 下書きのあいだだけ飛ばす検査なら、外したあとの回が、これから付く
                if !after(c) && (!waited.ci || pr.running > 0) {
                    return Verdict::Wait("下書きを外したあとの CI が付くの".into());
                }
                return Verdict::Stuck(format!("必須の検査「{}」を、GitHub が流さずに飛ばした", c.name));
            }
            if !want.iter().any(|c| after(c)) && !waited.ci {
                return Verdict::Wait("下書きを外したあとの CI が付くの".into());
            }
        }
    }
    if pr.draft {
        return Verdict::Wait("PR の下書き(draft)が外れるの".into());
    }
    if pr.mergeable != "MERGEABLE" {
        return Verdict::Wait("GitHub が、マージできるかを調べるの".into());
    }
    match pr.merge_state.as_str() {
        "CLEAN" | "HAS_HOOKS" | "UNSTABLE" => Verdict::Pass,
        "BLOCKED" => Verdict::Wait("GitHub がマージを許すの(必須の検査か、レビューの承認が足りない)".into()),
        _ => Verdict::Wait("GitHub が、マージできるかを調べるの".into()),
    }
}

/// CI のうち、見るもの:必須の検査があれば、その全部。1つも無ければ、付いた CI の全部
fn wanted(pr: &Seen) -> (bool, Vec<&crate::github::Check>) {
    let required = pr.checks.iter().any(|c| c.required);
    (required, pr.checks.iter().filter(|c| c.required || !required).collect())
}

/// CI が通ったか、落ちたか。まだなら(1つも付いていないときも)None
pub fn ci_passed(pr: &Seen) -> Option<bool> {
    let (required, want) = wanted(pr);
    if want.iter().any(|c| c.ok == Some(false)) {
        return Some(false);
    }
    let left = want.is_empty() || want.iter().any(|c| c.ok.is_none()) || (!required && pr.running > 0);
    (!left).then_some(true)
}

/// 1回の CI で見た検査の、名前と始まった時刻
pub type Ran = Vec<(String, Option<String>)>;

/// 見る CI が落ちて、いま付いているものが終わっていれば、見た検査。まだ残っていれば None
pub fn ci_failed(pr: &Seen) -> Option<Ran> {
    let (required, want) = wanted(pr);
    let left = want.iter().any(|c| c.ok.is_none()) || (!required && pr.running > 0);
    if left || want.iter().all(|c| c.ok == Some(true)) {
        return None;
    }
    Some(ran(pr))
}

/// 見る CI の、いま付いているもの(どの回か)
pub fn ran(pr: &Seen) -> Ran {
    let mut ran: Ran = wanted(pr).1.iter().map(|c| (c.name.clone(), c.started.clone())).collect();
    ran.sort();
    ran
}

/// 前に見たものと同じ回か:前に見た検査が、どれも始まり直していない(あとから検査が足されただけなら、同じ回)
pub fn same_run(before: &Ran, now: &Ran) -> bool {
    before.iter().all(|c| now.contains(c))
}

/// 見る CI が、全部通っていること
fn ci(f: &Flow, pr: &Seen, head: &str, waited: Waited) -> Verdict {
    let (required, want) = wanted(pr);
    // 取り消されたものは、新しい回が付くまで、しばらく待つ
    let ok = |c: &crate::github::Check| if c.cancelled && !waited.ci { None } else { c.ok };
    let names = |now: Option<bool>| {
        want.iter().filter(|c| ok(c) == now).map(|c| c.name.as_str()).collect::<Vec<_>>().join("・")
    };
    let failed = names(Some(false));
    if !failed.is_empty() {
        return Verdict::Fail(format!("CI が落ちた: {failed}"));
    }
    let left = names(None);
    if !left.is_empty() {
        return Verdict::Wait(format!("CI({left})"));
    }
    if !required && pr.running > 0 {
        return Verdict::Wait("CI(これから付くもの)".into());
    }
    if want.is_empty() && !f.consented(Consent::NoCi, head) {
        if !waited.ci {
            return Verdict::Wait("CI が付くの".into());
        }
        return Verdict::Ask(Consent::NoCi, "PR に、CI が1つも付いていない".into());
    }
    Verdict::Pass
}

/// 手元で流さずに GitHub で見ることにした検査 `names`(方針の `ci`)が、PR の今の head で本当に通っているか。必須の検査かに
/// よらずに見る。GitHub は、飛ばしたものも通ったものとして返すので、ここでは通りと数えない
pub fn on_ci(names: &[String], pr: &Seen, waited: Waited) -> Verdict {
    let mut wait = Vec::new();
    for name in names {
        // 同じ名前の検査が2つ以上あれば、その全部
        let shown = crate::github::one_line(name);
        // 検査の名前は、見せる形に切り詰めて持っている。長い名前は、末尾だけ違う別の検査と見分けられない
        if shown != *name {
            return Verdict::Stuck(format!(
                "方針が GitHub で見るとした検査「{shown}」は、名前が長すぎるか、見えない文字があって、見分けられない(100 字まで)"
            ));
        }
        let same: Vec<_> = pr.checks.iter().filter(|c| c.name == shown).collect();
        if same.is_empty() {
            // これから付くかもしれない
            if !waited.ci || pr.running > 0 {
                wait.push(shown);
                continue;
            }
            return Verdict::Stuck(format!(
                "方針が GitHub で見るとした検査「{shown}」が、PR に無い(方針の ci の名前が違うか、検査が流れていない)"
            ));
        }
        // 取り消されたものは、新しい回が付くまで、しばらく待つ
        if !waited.ci && same.iter().any(|c| c.cancelled) {
            wait.push(shown);
            continue;
        }
        if same.iter().any(|c| c.ok == Some(false)) {
            return Verdict::Fail(format!("GitHub で見るとした検査「{shown}」が落ちた"));
        }
        if same.iter().any(|c| c.ok.is_none()) {
            wait.push(shown);
        } else if same.iter().any(|c| c.skipped) && (!waited.ci || pr.running > 0) {
            // 下書きを外した・流し直したあとの回が、これから付くかもしれない
            wait.push(shown);
        } else if same.iter().any(|c| c.skipped) {
            return Verdict::Stuck(format!("方針が GitHub で見るとした検査「{shown}」を、GitHub が流さずに飛ばした"));
        }
    }
    match wait.is_empty() {
        true => Verdict::Pass,
        false => Verdict::Wait(format!("CI({})", wait.join("・"))),
    }
}

/// 下書きの PR で、方針が GitHub で見るとした検査 `names` が通ったか。下書きでは流さない検査があってよい(関門が、全部を見る)。
/// ただし、流れたものは全部通っていて、1つは本当に通っていること。1つも無ければ、何も確かめないまま先に進まない
pub fn draft_on_ci(names: &[String], pr: &Seen, waited: Waited) -> Verdict {
    let (mut ran, mut wait, mut absent) = (false, Vec::new(), None);
    for name in names {
        match on_ci(std::slice::from_ref(name), pr, waited) {
            Verdict::Pass => ran = true,
            Verdict::Wait(_) => wait.push(crate::github::one_line(name)),
            Verdict::Stuck(why) => absent = absent.or(Some(why)),
            v => return v,
        }
    }
    match absent {
        _ if !wait.is_empty() => Verdict::Wait(format!("CI({})", wait.join("・"))),
        Some(why) if !ran => Verdict::Stuck(format!(
            "{why}。下書きの PR で通ったものが、方針の ci に1つも無い。1つは下書きでも流すように CI を変えるか、下書きの CI を待たないワークフローを使う"
        )),
        _ => Verdict::Pass,
    }
}

/// GitHub で見るとした検査のうち、今の方針 `on_ci` には無いもの。手元でも GitHub でも見ないまま、見たことに
/// しないように、検査の段からやり直す
pub fn dropped(f: &Flow, on_ci: &[String], head: &str) -> Option<String> {
    use crate::workflow::{Builtin, Script, StepKind};
    let wf = crate::workflow::parse(&f.def).ok()?;
    let checks =
        wf.steps.iter().filter(|s| matches!(s.kind, StepKind::Script { script: Script::Builtin(Builtin::Checks), .. }));
    let last = checks.filter_map(|s| f.runs.iter().rev().find(|r| r.step == s.id && r.result.is_some()));
    let done = [Some(RunResult::Skipped), Some(RunResult::Passed)];
    // 前の commit で決めたことは、今の中身には関わらない
    let mut left = last.filter(|r| r.head == head && done.contains(&r.result)).flat_map(|r| &r.on_ci);
    let gone = left.find(|name| !on_ci.contains(name))?;
    Some(format!("GitHub で見るとした検査「{}」が、今の方針には無い", crate::github::one_line(gone)))
}

/// 流したときより方針が増えて、足りなくなったもの(検査と、動かして確かめる手順)。`all` は PR に入る変更の全部の、
/// `own` はこのタスクの変更の、今の方針(実機チェックは、タスクの変更だけを確かめるので)
pub fn lacking(
    f: &Flow,
    require: &[String],
    all: &[crate::policy::Effect],
    own: &[crate::policy::Effect],
) -> Option<String> {
    use crate::policy::VerifyEffect;
    use crate::workflow::{Builtin, Script, StepKind};
    let wf = crate::workflow::parse(&f.def).ok()?;
    for s in wf.steps.iter().filter(|s| require.contains(&s.id)) {
        let Some(run) = f.runs.iter().rev().find(|r| r.step == s.id && r.result.is_some()) else { continue };
        if run.result == Some(RunResult::Waived) {
            continue;
        }
        match s.kind {
            StepKind::Script { script: Script::Builtin(Builtin::Checks), .. } => {
                let new = all.iter().flat_map(|e| &e.checks).find(|c| !run.checks.contains(&c.value));
                if let Some(c) = new {
                    return Some(format!("方針に、流していない検査がある: {}", c.value));
                }
            }
            StepKind::Verify { .. } => {
                let done: &[String] = run.verify.as_ref().map_or(&[], |v| &v.procedures);
                let steps = own.iter().filter_map(|e| match &e.verify {
                    VerifyEffect::Steps { steps } => Some(steps),
                    _ => None,
                });
                if let Some(p) = steps.flatten().find(|p| !done.contains(&p.value)) {
                    return Some(format!("方針に、段 {} で確かめていない手順がある: {}", s.id, p.value));
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{FlowEvent, Next, apply};
    use crate::github::Check;

    const DONE: Waited = Waited { push: true, ci: true };

    fn flow(results: &[(&str, &str, RunResult)]) -> Flow {
        let mut f = None;
        apply(
            &mut f,
            1,
            FlowEvent::Started {
                name: "x".into(),
                def: "".into(),
                first: "impl".into(),
                ticket: None,
                named: false,
                work: None,
            },
        );
        for (i, (step, head, result)) in results.iter().enumerate() {
            f.as_mut().unwrap().at = step.to_string();
            let ev = FlowEvent::Passed {
                n: i as u32 + 1,
                result: *result,
                head: head.to_string(),
                note: None,
                next: Next::Step { step: "gate".into() },
            };
            apply(&mut f, 1, ev);
        }
        f.unwrap()
    }

    fn pr(checks: &[(&str, bool, Option<bool>)]) -> Seen {
        Seen {
            state: PrState::Open,
            head: "h".into(),
            base: "main".into(),
            draft: false,
            mergeable: "MERGEABLE".into(),
            merge_state: "CLEAN".into(),
            checks: checks
                .iter()
                .map(|(n, r, ok)| Check {
                    name: n.to_string(),
                    required: *r,
                    ok: *ok,
                    skipped: false,
                    cancelled: false,
                    started: None,
                })
                .collect(),
            queue: false,
            running: 0,
        }
    }

    fn of(f: &Flow, pr: &Seen) -> Verdict {
        judge(f, &["ci".into(), "checks".into()], pr, "main", "h", DONE)
    }

    #[test]
    fn only_results_at_the_current_head_count() {
        use RunResult::*;
        let green = pr(&[("a", false, Some(true))]);
        for ok in [Passed, Skipped, Waived] {
            assert_eq!(of(&flow(&[("checks", "h", ok)]), &green), Verdict::Pass);
            assert!(matches!(of(&flow(&[("checks", "old", ok)]), &green), Verdict::Moved(_)));
        }
        assert!(matches!(of(&flow(&[]), &green), Verdict::Moved(_)));
        // 前に通っていても、あとで落ちたら通らない
        for bad in [Failed, Void, Interrupted] {
            assert!(matches!(of(&flow(&[("checks", "h", Passed), ("checks", "h", bad)]), &green), Verdict::Moved(_)));
        }
        let f = flow(&[("checks", "h", Passed)]);
        let moved = Seen { head: "new".into(), ..green.clone() };
        assert!(matches!(of(&f, &moved), Verdict::Moved(_)));
        let soon = judge(&f, &["ci".into()], &moved, "main", "h", Waited { push: false, ci: false });
        assert!(matches!(soon, Verdict::Wait(_)));
        assert!(matches!(of(&f, &Seen { base: "other".into(), ..green.clone() }), Verdict::Stuck(_)));
        assert!(matches!(of(&f, &Seen { state: PrState::Closed, ..green.clone() }), Verdict::Stuck(_)));
        assert_eq!(of(&f, &Seen { state: PrState::Merged, ..moved }), Verdict::Merged);
    }

    #[test]
    fn a_failed_ci_is_told_apart_by_its_run() {
        let (yes, no) = (Some(true), Some(false));
        // 名前・必須か・結果・始まった時刻
        let ran = |checks: &[(&str, bool, Option<bool>, &str)], running| {
            let mut p = pr(&checks.iter().map(|(n, r, ok, _)| (*n, *r, *ok)).collect::<Vec<_>>());
            p.running = running;
            for (c, (.., at)) in p.checks.iter_mut().zip(checks) {
                c.started = Some(at.to_string());
            }
            ci_failed(&p)
        };
        // 落ちていない・まだ残っているうちは無し。必須のものが無ければ、ワークフローが終わるまで待つ
        assert_eq!(ran(&[("a", true, yes, "1")], 0), None);
        assert_eq!(ran(&[("a", true, no, "1"), ("b", true, None, "2")], 0), None);
        assert_eq!(ran(&[("a", false, no, "1")], 1), None);
        assert!(ran(&[("a", false, no, "1")], 0).is_some());
        // 必須があれば、ほかの検査とワークフローは待たない
        let first = ran(&[("a", true, no, "10:00"), ("b", true, no, "10:05"), ("c", false, None, "11:00")], 1).unwrap();
        let same = |checks: &[(&str, bool, Option<bool>, &str)]| same_run(&first, &ran(checks, 1).unwrap());
        // 必須でないものが落ちても、必須のものがあとから足されても、同じ回
        assert!(same(&[("b", true, no, "10:05"), ("a", true, no, "10:00"), ("c", false, no, "11:00")]));
        assert!(same(&[("a", true, no, "10:00"), ("b", true, no, "10:05"), ("d", true, yes, "10:30")]));
        // 一部でも流し直して、まだ落ちていれば、別の回
        assert!(!same(&[("a", true, yes, "10:20"), ("b", true, no, "10:05")]));
        assert!(!same(&[("a", true, no, "10:20"), ("b", true, no, "10:05")]));
    }

    #[test]
    fn a_draft_waits_for_its_own_ci() {
        let f = flow(&[]);
        let yes = Some(true);
        let of = |pr: Seen, waited| draft_ci(&f, &Seen { draft: true, ..pr }, "main", "h", waited);
        assert_eq!(of(pr(&[("linux", true, yes)]), DONE), Verdict::Pass);
        assert!(matches!(of(pr(&[("linux", true, None)]), DONE), Verdict::Wait(_)));
        assert!(matches!(of(pr(&[("linux", true, Some(false))]), DONE), Verdict::Fail(_)));
        // 先に済んだものだけを見て進まない
        assert!(matches!(of(Seen { running: 1, ..pr(&[("pin", true, yes)]) }, DONE), Verdict::Wait(_)));
        // 取り消されたものは、新しい回に置き換わるのを待つ
        let mut cut = pr(&[("linux", true, Some(false))]);
        cut.checks[0].cancelled = true;
        assert!(matches!(of(cut.clone(), Waited { push: true, ci: false }), Verdict::Wait(_)));
        assert!(matches!(of(cut, DONE), Verdict::Fail(_)));
        // CI の無いリポジトリでは、しばらく待ってから進む
        assert!(matches!(of(pr(&[]), Waited { push: true, ci: false }), Verdict::Wait(_)));
        assert_eq!(of(pr(&[]), DONE), Verdict::Pass);
    }

    /// 方針が GitHub で見るとした検査は、下書きで流さないものがあってもよいが、落ちたまま・1つも通らないままでは進まない
    #[test]
    fn a_draft_sees_the_checks_left_to_github() {
        let of = |checks: &[(&str, bool, Option<bool>)], skipped: &[&str], waited| {
            let mut p = pr(checks);
            p.checks.iter_mut().for_each(|c| c.skipped = skipped.contains(&c.name.as_str()));
            draft_on_ci(&["linux".into(), "mac".into()], &p, waited)
        };
        let yes = Some(true);
        let soon = Waited { push: true, ci: false };
        // 必須でなくても、落ちていれば戻る。まだのものは待つ
        assert!(matches!(of(&[("pin", true, yes), ("linux", false, Some(false))], &[], DONE), Verdict::Fail(_)));
        assert!(matches!(of(&[("linux", false, None), ("mac", false, Some(false))], &[], DONE), Verdict::Fail(_)));
        assert!(matches!(of(&[("linux", false, yes), ("mac", false, None)], &[], DONE), Verdict::Wait(_)));
        // 下書きで流さないものは、関門に任せる
        assert_eq!(of(&[("linux", false, yes)], &[], DONE), Verdict::Pass);
        assert_eq!(of(&[("linux", false, yes), ("mac", false, yes)], &["mac"], DONE), Verdict::Pass);
        // 1つも通っていなければ、しばらく待ってから止める
        for (checks, skipped) in [(vec![("pin", true, yes)], vec![]), (vec![("linux", true, yes)], vec!["linux"])] {
            assert!(matches!(of(&checks, &skipped, soon), Verdict::Wait(_)));
            assert!(matches!(of(&checks, &skipped, DONE), Verdict::Stuck(_)));
        }
        assert_eq!(draft_on_ci(&[], &pr(&[]), DONE), Verdict::Pass);
    }

    /// 下書きを外した直後は、下書きのときの緑だけが見えている
    #[test]
    fn what_ran_on_the_draft_is_not_enough() {
        let mut f = flow(&[("ready", "h", RunResult::Passed)]);
        f.def = "description = \"x\"\n[[step]]\nid = \"ready\"\nkind = \"script\"\nbuiltin = \"ready\"\n".into();
        // 2027-01-15 08:00:00 UTC
        f.runs[0].ended_ms = Some(1_800_000_000_000);
        let ran = |at: &str, skipped| {
            let mut p = pr(&[("linux", true, Some(true))]);
            (p.checks[0].started, p.checks[0].skipped) = (Some(at.into()), skipped);
            p
        };
        let of = |p: &Seen, ci| judge(&f, &[crate::workflow::CI.into()], p, "main", "h", Waited { push: true, ci });
        assert!(matches!(of(&ran("2027-01-15T07:59:59Z", false), false), Verdict::Wait(_)));
        assert_eq!(of(&ran("2027-01-15T08:00:05Z", false), false), Verdict::Pass);
        // 下書きを外しても流れ直さないリポジトリでは、待ってから GitHub の判断に任せる
        assert_eq!(of(&ran("2027-01-15T07:59:59Z", false), true), Verdict::Pass);
        assert!(matches!(of(&ran("2027-01-15T08:00:05Z", true), true), Verdict::Stuck(_)));
        // 下書きのあいだだけ飛ばす検査は、外したあとの回が付くまで待つ。付かなければ、飛ばされたまま通さない
        assert!(matches!(of(&ran("2027-01-15T07:59:59Z", true), false), Verdict::Wait(_)));
        assert!(matches!(of(&ran("2027-01-15T07:59:59Z", true), true), Verdict::Stuck(_)));
    }

    #[test]
    fn what_is_left_to_github_must_have_really_passed() {
        let check = |name: &str, ok, skipped| Check {
            name: name.into(),
            required: true,
            ok,
            skipped,
            cancelled: false,
            started: None,
        };
        let of = |checks: Vec<Check>, running, waited| {
            on_ci(&["test".into(), "lint".into()], &Seen { checks, running, ..pr(&[]) }, waited)
        };
        let lint = || check("lint", Some(true), false);
        assert_eq!(of(vec![check("test", Some(true), false), lint()], 0, DONE), Verdict::Pass);
        assert!(matches!(of(vec![check("test", Some(false), false), lint()], 0, DONE), Verdict::Fail(_)));
        assert!(matches!(of(vec![check("test", None, false), lint()], 0, DONE), Verdict::Wait(_)));
        // 飛ばしたものは、GitHub では通ったものとして返る
        assert!(matches!(of(vec![check("test", Some(true), true), lint()], 0, DONE), Verdict::Stuck(_)));
        let early = Waited { push: true, ci: false };
        assert!(matches!(of(vec![check("test", Some(true), true), lint()], 0, early), Verdict::Wait(_)));
        assert!(matches!(of(vec![check("test", Some(true), true), lint()], 1, DONE), Verdict::Wait(_)));
        // 取り消されたものは、新しい回が付くまで待ち、付かなければ落ちたと見る
        let cut = || vec![Check { cancelled: true, ..check("test", Some(false), false) }, lint()];
        assert!(matches!(of(cut(), 0, early), Verdict::Wait(_)));
        assert!(matches!(of(cut(), 0, DONE), Verdict::Fail(_)));
        // 名前の違うものは、待ってから止める。まだ付くかもしれないうちは待つ
        let typo = || vec![check("tset", Some(true), false), lint()];
        assert!(matches!(of(typo(), 0, DONE), Verdict::Stuck(w) if w.contains("「test」")));
        assert!(matches!(of(typo(), 1, DONE), Verdict::Wait(_)));
        assert!(matches!(of(typo(), 0, Waited { push: true, ci: false }), Verdict::Wait(_)));
        // 同じ名前のものが2つあれば、どちらも通っていること
        let two = vec![check("test", Some(true), false), check("test", None, false), lint()];
        assert!(matches!(of(two, 0, DONE), Verdict::Wait(_)));
        // 切り詰めると同じになる名前は、ほかの検査の結果で通さない
        let long = "x".repeat(100);
        let seen = Seen { checks: vec![check(&long, Some(true), false)], ..pr(&[]) };
        assert!(matches!(on_ci(&[format!("{long}-a")], &seen, DONE), Verdict::Stuck(w) if w.contains("長すぎる")));
        assert_eq!(on_ci(&[long], &seen, DONE), Verdict::Pass);
        let odd = Seen { checks: vec![check("nix x…", Some(true), false)], ..pr(&[]) };
        assert!(matches!(on_ci(&["nix x".into()], &odd, DONE), Verdict::Stuck(_)));
        // 方針に何も無ければ、見ない
        assert_eq!(on_ci(&[], &pr(&[]), DONE), Verdict::Pass);
    }

    #[test]
    fn a_check_left_to_github_cannot_vanish_from_the_policy() {
        let def = "description = \"x\"\n[[step]]\nid = \"checks\"\nkind = \"script\"\nbuiltin = \"checks\"\n";
        let of = |result, left: &[&str], now: &[&str]| {
            let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            let mut f = flow(&[("checks", "h", result)]);
            f.def = def.into();
            f.runs[0].on_ci = names(left);
            assert_eq!(dropped(&f, &names(now), "new"), None);
            dropped(&f, &names(now), "h")
        };
        let skipped = RunResult::Skipped;
        assert_eq!(of(skipped, &["test"], &["test", "lint"]), None);
        assert!(of(skipped, &["test"], &[]).unwrap().contains("「test」"));
        assert!(of(skipped, &["test", "lint"], &["test"]).unwrap().contains("「lint」"));
        // 手元で流す検査が別にあって、そちらが通っていても同じ
        assert!(of(RunResult::Passed, &["test"], &[]).is_some());
        // 人がこのまま進めると決めたもの・もともと無いものは、やり直さない
        assert_eq!(of(RunResult::Waived, &["test"], &[]), None);
        assert_eq!(of(skipped, &[], &[]), None);
    }

    #[test]
    fn ci_is_all_of_it_unless_some_are_required() {
        let f = flow(&[("checks", "h", RunResult::Passed)]);
        let (yes, no) = (Some(true), Some(false));
        assert!(matches!(of(&f, &pr(&[("a", false, yes), ("b", false, no)])), Verdict::Fail(s) if s.contains('b')));
        assert_eq!(of(&f, &pr(&[("a", true, yes), ("b", false, no)])), Verdict::Pass);
        assert!(matches!(of(&f, &pr(&[("a", true, None), ("b", false, yes)])), Verdict::Wait(s) if s == "CI(a)"));
        let passed = |checks: &[(&str, bool, Option<bool>)]| ci_passed(&pr(checks));
        assert_eq!(passed(&[("a", true, yes), ("b", false, no)]), yes);
        assert_eq!((passed(&[("a", false, yes), ("b", false, no)]), passed(&[("a", true, None)])), (no, None));
        assert_eq!((passed(&[]), ci_passed(&Seen { running: 1, ..pr(&[("a", false, yes)]) })), (None, None));
        // 1つも無ければ、待ってから聞く。これから付くものがあれば待つ
        assert!(matches!(of(&f, &pr(&[])), Verdict::Ask(Consent::NoCi, _)));
        let early = Waited { push: true, ci: false };
        assert!(matches!(judge(&f, &["ci".into()], &pr(&[]), "main", "h", early), Verdict::Wait(_)));
        assert!(matches!(of(&f, &Seen { running: 1, ..pr(&[("a", false, yes)]) }), Verdict::Wait(_)));
        // 必須の検査がまだ報告していないと、GitHub が止めている
        let green = pr(&[("a", true, yes)]);
        assert!(matches!(of(&f, &Seen { merge_state: "BLOCKED".into(), ..green.clone() }), Verdict::Wait(_)));
        assert!(matches!(of(&f, &Seen { merge_state: "BEHIND".into(), ..green.clone() }), Verdict::Fail(_)));
        assert!(matches!(of(&f, &Seen { mergeable: "CONFLICTING".into(), ..green.clone() }), Verdict::Fail(_)));
        assert!(matches!(of(&f, &Seen { mergeable: "UNKNOWN".into(), ..green.clone() }), Verdict::Wait(_)));
        assert!(matches!(of(&f, &Seen { draft: true, ..green }), Verdict::Wait(_)));
    }

    /// 段が通ったかは、その段の、終わった中でいちばん新しい結果だけで決める。ほかの段が通っても、通ったことにしない
    #[test]
    fn a_step_passes_only_by_its_own_last_result() {
        use RunResult::*;
        for (ran, want) in [
            (&[("checks", "h", Passed)][..], true),
            (&[("checks", "h", Failed), ("checks", "h", Passed)], true),
            (&[("checks", "h", Passed), ("impl", "h", Failed)], true),
            (&[("impl", "h", Passed)], false),
            (&[("checks", "h", Failed), ("impl", "h", Passed)], false),
            (&[("checks", "old", Passed), ("impl", "h", Passed)], false),
        ] {
            assert_eq!(passed(&flow(ran), "checks", "h"), want, "{ran:?}");
        }
    }

    /// 段が通ったあとに方針が増えたら、流していない検査か、確かめていない手順が残るうちは通さない。人が進めると決めた段は
    /// 聞き直さず、手順は、このタスクの変更の分だけを見る
    #[test]
    fn what_the_policy_added_later_is_not_passed_over() {
        use crate::policy::{Decided, Effect, VerifyEffect};
        use RunResult::*;
        const DEF: &str = "description = \"x\"\n\
            [[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
            [[step]]\nid = \"checks\"\nkind = \"script\"\nbuiltin = \"checks\"\non_fail = \"impl\"\n\
            [[step]]\nid = \"verify\"\nkind = \"verify\"\ntier = \"light\"\non_fail = \"impl\"\n\
            [[step]]\nid = \"open-pr\"\nkind = \"script\"\nbuiltin = \"open-pr\"\n\
            [[step]]\nid = \"gate\"\nkind = \"gate\"\nrequire = [\"ci\", \"checks\", \"verify\"]\non_fail = \"impl\"\n";
        let list = |v: &[&str]| v.iter().map(|x| Decided { value: x.to_string(), by: vec![] }).collect::<Vec<_>>();
        let effect = |checks: &[&str], steps: Option<&[&str]>| Effect {
            path: "a".into(),
            rules: vec![],
            test: None,
            review: vec![],
            checks: list(checks),
            ci: vec![],
            verify: steps.map_or(VerifyEffect::Unset, |s| VerifyEffect::Steps { steps: list(s) }),
            context: vec![],
            approval: None,
            models_review: None,
        };
        let both = ["ci", "checks", "verify"];
        // 流した検査(古い順の、結果と検査)・確かめた段の結果と手順・関門が求める段・PR 全体の検査と手順・タスクの手順・足りないもの
        type Row<'a> = (
            &'a [(RunResult, &'a [&'a str])],
            (RunResult, Option<&'a [&'a str]>),
            &'a [&'a str],
            (&'a [&'a str], &'a [&'a str]),
            &'a [&'a str],
            Option<&'a str>,
        );
        let rows: [Row; 13] = [
            // 足りている
            (
                &[(Passed, &["c1", "c2"])],
                (Passed, Some(&["v1.md"])),
                &both,
                (&["c1", "c2"], &["v1.md"]),
                &["v1.md"],
                None,
            ),
            // 検査が増えた・始めは検査が無くて飛ばした・前に流したものは、新しい回に無ければ数えない
            (&[(Passed, &["c1"])], (Passed, None), &both, (&["c1", "c2"], &[]), &[], Some("c2")),
            (&[(Skipped, &[])], (Passed, None), &both, (&["c1"], &[]), &[], Some("c1")),
            (
                &[(Passed, &["c1", "c2"]), (Passed, &["c1"])],
                (Passed, None),
                &both,
                (&["c1", "c2"], &[]),
                &[],
                Some("c2"),
            ),
            (&[(Passed, &["c1"]), (Passed, &["c1", "c2"])], (Passed, None), &both, (&["c1", "c2"], &[]), &[], None),
            // 検査が減ったのは、足りている
            (&[(Passed, &["c1", "c2"])], (Passed, None), &both, (&["c1"], &[]), &[], None),
            // 手順が増えた・始めは手順が無くて飛ばした
            (&[(Passed, &[])], (Passed, Some(&["v1.md"])), &both, (&[], &[]), &["v1.md", "v2.md"], Some("v2.md")),
            (&[(Passed, &[])], (Skipped, None), &both, (&[], &[]), &["v1.md"], Some("v1.md")),
            // 下に積んだ分などの手順は、この仕事では確かめない
            (&[(Passed, &[])], (Skipped, None), &both, (&[], &["v1.md"]), &[], None),
            // 人が進めると決めた段は、その段だけ見ない
            (&[(Waived, &[])], (Passed, None), &both, (&["c1"], &[]), &[], None),
            (&[(Waived, &[])], (Skipped, None), &both, (&["c1"], &[]), &["v1.md"], Some("v1.md")),
            (&[(Passed, &[])], (Waived, None), &both, (&["c1"], &[]), &["v1.md"], Some("c1")),
            // 関門が求めない段は見ない
            (&[(Passed, &[])], (Skipped, None), &["ci"], (&["c1"], &[]), &["v1.md"], None),
        ];
        for (i, (ran, (verified, procedures), require, (checks, all_steps), own_steps, want)) in
            rows.into_iter().enumerate()
        {
            let mut steps: Vec<_> = ran.iter().map(|(r, _)| ("checks", "h", *r)).collect();
            steps.push(("verify", "h", verified));
            let mut f = flow(&steps);
            f.def = DEF.into();
            for (run, (_, checks)) in f.runs.iter_mut().zip(ran) {
                run.checks = checks.iter().map(|c| c.to_string()).collect();
            }
            f.runs.last_mut().unwrap().verify = procedures.map(|p| {
                let v = serde_json::json!({"agent": "claude", "tier": "light", "procedures": p, "checks": []});
                serde_json::from_value(v).unwrap()
            });
            let require: Vec<String> = require.iter().map(|r| r.to_string()).collect();
            // 当たるファイルが2つあるときも、両方を見る(どちらが先でも)
            for last in [true, false] {
                let mut all = [effect(&[], None), effect(checks, Some(all_steps))];
                let mut own = [effect(&[], None), effect(&[], Some(own_steps))];
                if !last {
                    all.reverse();
                    own.reverse();
                }
                let got = lacking(&f, &require, &all, &own);
                assert_eq!(got.is_some(), want.is_some(), "{i} {last}: {got:?}");
                assert!(want.is_none_or(|w| got.as_ref().unwrap().contains(w)), "{i} {last}: {got:?}");
            }
        }
    }
}

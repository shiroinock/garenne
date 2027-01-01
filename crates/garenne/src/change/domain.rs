//! 記録だけで分かる進み具合。実際にマージするときの再確認や権限検査には使わない。
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Checks,
    DraftCi,
    Review,
    Verify,
    Gate,
    Merge,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultOf {
    Passed,
    Failed,
    Skipped,
    Waived,
    Interrupted,
    Void,
    Running,
}

/// 事実が属する作業。予定の番号はタスク内でだけ一意。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Work<'a> {
    /// 予定を立てる前の作業。次の作業に移ったら別の ID を使う。
    BeforePlan {
        id: &'a str,
    },
    Plan {
        task: &'a str,
        n: u32,
    },
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Fact<'a> {
    pub work: Work<'a>,
    pub event: Event<'a>,
}

impl<'a> Work<'a> {
    pub fn fact(self, event: Event<'a>) -> Fact<'a> {
        Fact { work: self, event }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Event<'a> {
    Requested {
        allowed: bool,
    },
    Assigned {
        task: &'a str,
    },
    CloudHanded,
    CloudSent {
        thread: &'a str,
        branch: &'a str,
    },
    CloudBack {
        thread: Option<&'a str>,
    },
    More,
    MergePending {
        head: &'a str,
    },
    DoneWithoutPr,
    PlanCancelled,
    BeforeOpen,
    Planned {
        more: Option<bool>,
    },
    Opened {
        url: &'a str,
        head: Option<&'a str>,
    },
    Run {
        step: &'a str,
        kind: Kind,
        head: &'a str,
        result: ResultOf,
        note: Option<&'a str>,
    },
    Finding {
        step: &'a str,
        head: &'a str,
        summary: &'a str,
        important: bool,
        accepted: Option<bool>,
        reason: Option<&'a str>,
    },
    Permitted {
        head: &'a str,
    },
    Stopped,
    Closed,
    Merged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Candidate,
    Requested,
    Assigned,
    Planned,
    WaitingCi,
    CiFailed,
    Fix,
    Review,
    Verify,
    Gate,
    Permission,
    Ready,
    Closed,
    Merged,
    Completed,
    Cancelled,
    Stopped,
    MergePending,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Select,
    Assign,
    Plan,
    OpenPr,
    CheckCi,
    Fix,
    Judge,
    Verify,
    CheckGate,
    AskPermission,
    Merge,
    Replace,
    Resume,
}

impl Stage {
    pub fn next(self) -> Option<Action> {
        use Action as A;
        Some(match self {
            Self::Candidate => A::Select,
            Self::Requested => A::Assign,
            Self::Assigned => A::Plan,
            Self::Planned => A::OpenPr,
            Self::WaitingCi => A::CheckCi,
            Self::CiFailed | Self::Fix => A::Fix,
            Self::Review => A::Judge,
            Self::Verify => A::Verify,
            Self::Gate => A::CheckGate,
            Self::Permission => A::AskPermission,
            Self::Ready => A::Merge,
            Self::Closed => A::Replace,
            Self::Stopped => A::Resume,
            Self::MergePending | Self::Completed | Self::Merged | Self::Cancelled => return None,
        })
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::MergePending => "マージを頼んだ結果が未確認",
            Self::Candidate => "着手の許可がない",
            Self::Requested => "まだタスクリードがいない",
            Self::Assigned => "次の PR の予定がない",
            Self::Planned => "まだ PR を出していない",
            Self::WaitingCi => "今の head で CI またはマージ前の検査を通った記録がない",
            Self::CiFailed => "CI が失敗した",
            Self::Fix => "検査の失敗または採用した重い指摘が残っている",
            Self::Review => "レビューの重い指摘の判断が残っている",
            Self::Verify => "動作確認が終わっていない",
            Self::Gate => "今の head でマージ前の検査を通っていない",
            Self::Permission => "今の head のマージ許可がない",
            Self::Ready => "記録上はマージの条件がそろっている",
            Self::Closed => "マージせずに PR を閉じた",
            Self::Stopped => "ワークフローが止まっている",
            Self::Merged => "マージ済み",
            Self::Completed => "完了済み",
            Self::Cancelled => "取りやめ済み",
        }
    }
}

/// チケットに付けた終了状態。タスクの完了や PR の取りやめとは別に扱う。
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Hand {
    Completed,
    Cancelled,
}

#[derive(Debug, Serialize)]
pub struct Steps {
    pub stage_by_events: Stage,
    pub stage: Stage,
    pub hand: Option<Hand>,
}

pub fn steps(current: Work<'_>, facts: &[Fact<'_>], hand: Option<Hand>) -> Steps {
    let stage_by_events = stage(current, facts);
    let stage = match hand {
        Some(Hand::Cancelled) => Stage::Cancelled,
        Some(Hand::Completed) if stage_by_events != Stage::Merged => Stage::Completed,
        _ => stage_by_events,
    };
    Steps { stage_by_events, stage, hand }
}

/// 進めている作業は呼び出し側が指定する。作業ごとの出来事は古い順に受け取る。
/// 他の予定のマージや取りやめが後から届いても、現在の検査結果や停止は変わらない。
pub fn stage(current: Work<'_>, facts: &[Fact<'_>]) -> Stage {
    use Event::*;
    use ResultOf as R;
    use Stage as S;
    let mut progress = S::Requested;
    // 出し直し・再開前の許可は、同じ commit でも引き継がない。
    let start =
        facts.iter().rposition(|f| f.work == current && matches!(f.event, Opened { .. } | BeforeOpen)).unwrap_or(0);
    let events = || facts[start..].iter().filter(|f| f.work == current).map(|f| f.event);
    let first = events().next();
    // PR に結び付くまでは作業中の commit、結び付いた後は記録された PR の head で見る。
    let head = match first {
        Some(Opened { head, .. }) => head,
        _ => events().rev().find_map(|f| match f {
            Run { head, .. } => Some(head),
            _ => None,
        }),
    }
    .filter(|h| !h.is_empty());
    let mut failed = std::collections::BTreeMap::new();
    let mut issues = std::collections::BTreeMap::new();
    let mut permitted = false;

    for event in events() {
        match event {
            Requested { allowed } => progress = if allowed { S::Requested } else { S::Candidate },
            Assigned { .. } | CloudHanded | CloudSent { .. } => progress = S::Assigned,
            CloudBack { .. } => progress = S::Requested,
            Planned { .. } => progress = S::Planned,
            Opened { .. } | BeforeOpen => progress = S::WaitingCi,
            Run { kind: Kind::Merge, result: R::Passed, .. } | Merged => progress = S::Merged,
            More | PlanCancelled => {
                progress = S::Assigned;
                failed.clear();
                issues.clear();
            }
            MergePending { head: h } if Some(h) == head => progress = S::MergePending,
            Run { step, kind, head: h, result, .. } if Some(h) == head => {
                if kind == Kind::Review {
                    issues.remove(step);
                }
                if result == R::Failed {
                    failed.insert(step, if kind == Kind::DraftCi { S::CiFailed } else { S::Fix });
                } else if matches!(result, R::Passed | R::Skipped | R::Waived) {
                    failed.remove(step);
                }
                progress = match (kind, result) {
                    (Kind::DraftCi, R::Passed | R::Waived) => S::Verify,
                    (Kind::DraftCi, _) => S::WaitingCi,
                    (Kind::Gate, R::Passed | R::Waived) if matches!(first, Some(Opened { .. })) => S::Permission,
                    (Kind::Verify, R::Passed | R::Skipped | R::Waived) | (Kind::Gate, _) => S::Gate,
                    (Kind::Verify, _) => S::Verify,
                    _ => progress,
                };
            }
            Finding { step, head: h, important: true, accepted, reason, .. } if Some(h) == head => match accepted {
                Some(false) if reason.is_some_and(|s| !s.trim().is_empty()) => {}
                Some(true) => {
                    issues.entry(step).or_insert(S::Fix);
                }
                _ => {
                    issues.insert(step, S::Review);
                }
            },
            Permitted { head: h } if Some(h) == head => permitted = true,
            Closed => progress = S::Closed,
            Stopped => progress = S::Stopped,
            DoneWithoutPr if progress != S::Merged => progress = S::Completed,
            _ => {}
        }
    }
    match progress {
        S::MergePending | S::Closed | S::Stopped | S::Merged | S::Completed | S::Cancelled => progress,
        _ if issues.values().any(|s| *s == S::Review) => S::Review,
        _ if failed.values().any(|s| *s == S::CiFailed) => S::CiFailed,
        _ if !issues.is_empty() || !failed.is_empty() => S::Fix,
        S::Permission if permitted => S::Ready,
        _ => progress,
    }
}

#[derive(Debug, Serialize)]
pub struct Operations {
    pub allowed: Vec<Action>,
    pub blocked: Vec<(Action, &'static str)>,
}

pub fn operations(step: Stage) -> Operations {
    use Action::*;
    let actions =
        [Select, Assign, Plan, OpenPr, CheckCi, Fix, Judge, Verify, CheckGate, AskPermission, Merge, Replace, Resume];
    let allowed: Vec<_> = step.next().into_iter().collect();
    let blocked = actions.into_iter().filter(|a| !allowed.contains(a)).map(|a| (a, step.reason())).collect();
    Operations { allowed, blocked }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Event::*;
    use Stage as S;

    const FIRST: Work = Work::Plan { task: "t-1", n: 1 };
    const SECOND: Work = Work::Plan { task: "t-1", n: 2 };
    const NEXT: Work = Work::BeforePlan { id: "next" };

    fn single(events: &[Event<'_>]) -> Stage {
        stage(FIRST, &events.iter().map(|&e| FIRST.fact(e)).collect::<Vec<_>>())
    }

    #[test]
    fn progress_and_actions() {
        let request = Requested { allowed: true };
        let pr = Opened { url: "pr", head: Some("a") };
        let run = |kind, result| Run { step: "s", kind, head: "a", result, note: None };
        let failed = run(Kind::DraftCi, ResultOf::Failed);
        let gate = Run { step: "gate", kind: Kind::Gate, head: "a", result: ResultOf::Passed, note: None };
        let yes = Permitted { head: "a" };
        let issue =
            Finding { step: "s", head: "a", important: true, summary: "壊れる", accepted: None, reason: None };
        let cases: &[(&[Event], Stage, Option<Action>)] = &[
            (&[pr, failed, gate, yes], S::CiFailed, Some(Action::Fix)),
            (&[pr, gate, yes, MergePending { head: "a" }], S::MergePending, None),
            (&[run(Kind::Review, ResultOf::Running), issue], S::Review, Some(Action::Judge)),
            (&[pr, gate, yes, pr], S::WaitingCi, Some(Action::CheckCi)),
            (&[pr, run(Kind::Verify, ResultOf::Failed), gate, yes], S::Fix, Some(Action::Fix)),
            (&[pr, run(Kind::DraftCi, ResultOf::Passed)], S::Verify, Some(Action::Verify)),
            (&[request], S::Requested, Some(Action::Assign)),
            (&[request, pr], S::WaitingCi, Some(Action::CheckCi)),
            (&[pr, failed], S::CiFailed, Some(Action::Fix)),
            (&[pr, issue, gate, yes], S::Review, Some(Action::Judge)),
            (&[pr, gate, yes], S::Ready, Some(Action::Merge)),
            (&[pr, gate, yes, Merged], S::Merged, None),
            (&[request, Assigned { task: "t-1" }, PlanCancelled], S::Assigned, Some(Action::Plan)),
            (&[pr, gate, Permitted { head: "b" }], S::Permission, Some(Action::AskPermission)),
            (&[pr, yes], S::WaitingCi, Some(Action::CheckCi)),
            (&[pr, gate, yes, Stopped], S::Stopped, Some(Action::Resume)),
            (&[pr, issue, run(Kind::Review, ResultOf::Passed), gate, yes], S::Ready, Some(Action::Merge)),
        ];
        for &(facts, expected, next) in cases {
            let got = single(facts);
            assert_eq!(got, expected, "{facts:?}");
            let ops = operations(got);
            assert_eq!(ops.allowed, next.as_slice());
            assert!(ops.blocked.iter().all(|(a, why)| Some(*a) != next && !why.is_empty()));
            assert_eq!(ops.blocked.iter().any(|(a, _)| *a == Action::Merge), got != S::Ready);
        }
    }

    #[test]
    fn ignores_old_ci_review_and_gate() {
        let pr = Opened { url: "pr", head: Some("new") };
        let old = |kind, result| Run { step: "s", kind, head: "old", result, note: None };
        let issue = Finding { step: "s", head: "old", summary: "x", important: true, accepted: None, reason: None };
        for stale in [
            old(Kind::DraftCi, ResultOf::Failed),
            old(Kind::DraftCi, ResultOf::Passed),
            old(Kind::Review, ResultOf::Failed),
            issue,
            old(Kind::Gate, ResultOf::Passed),
        ] {
            assert_eq!(single(&[pr, stale, Permitted { head: "new" }]), S::WaitingCi);
        }
    }

    #[test]
    fn permission_is_local_to_the_plan_even_on_the_same_head() {
        let other = Work::Plan { task: "t-2", n: 1 };
        let gate = Run { step: "gate", kind: Kind::Gate, head: "a", result: ResultOf::Passed, note: None };
        let facts = [
            FIRST.fact(Opened { url: "pr", head: Some("a") }),
            FIRST.fact(gate),
            SECOND.fact(Permitted { head: "a" }),
            other.fact(Permitted { head: "a" }),
        ];
        assert_eq!(stage(FIRST, &facts), S::Permission);
    }

    #[test]
    fn cancellation_keeps_the_event_stage() {
        let result = steps(NEXT, &[NEXT.fact(Stopped)], Some(Hand::Cancelled));
        assert_eq!(result.stage_by_events, S::Stopped);
        assert_eq!(result.stage, S::Cancelled);
        assert!(operations(result.stage).allowed.is_empty());
    }

    #[test]
    fn more_keeps_later_check_failure() {
        let pr = Opened { url: "pr", head: Some("a") };
        let failed = Run { step: "checks", kind: Kind::Checks, head: "a", result: ResultOf::Failed, note: None };
        let facts = [FIRST.fact(pr), NEXT.fact(failed), FIRST.fact(Merged), FIRST.fact(More)];
        assert_eq!(stage(NEXT, &facts), S::Fix);
        assert_eq!(stage(FIRST, &facts), S::Assigned);
    }

    #[test]
    fn cancelled_plan_keeps_later_finding() {
        let issue =
            Finding { step: "review", head: "a", summary: "bug", important: true, accepted: None, reason: None };
        let run = Run { step: "review", kind: Kind::Review, head: "a", result: ResultOf::Running, note: None };
        let facts = [SECOND.fact(run), SECOND.fact(issue), FIRST.fact(PlanCancelled)];
        assert_eq!(stage(SECOND, &facts), S::Review);
    }

    #[test]
    fn more_keeps_later_stop() {
        let facts = [NEXT.fact(Stopped), FIRST.fact(Merged), FIRST.fact(More)];
        assert_eq!(stage(NEXT, &facts), S::Stopped);
    }

    #[test]
    fn waived_draft_ci_advances_to_verify() {
        let pr = Opened { url: "pr", head: Some("a") };
        let waived = Run { step: "ci", kind: Kind::DraftCi, head: "a", result: ResultOf::Waived, note: None };
        assert_eq!(single(&[pr, waived]), S::Verify);
        assert_eq!(single(&[pr, waived]).next(), Some(Action::Verify));
    }
}

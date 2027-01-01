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

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Fact<'a> {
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
        n: u32,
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

pub fn steps(events: &[Fact<'_>], hand: Option<Hand>) -> Steps {
    let stage_by_events = stage(events);
    let stage = match hand {
        Some(Hand::Cancelled) => Stage::Cancelled,
        Some(Hand::Completed) if stage_by_events != Stage::Merged => Stage::Completed,
        _ => stage_by_events,
    };
    Steps { stage_by_events, stage, hand }
}

/// 一度に進める予定は一つ。同じ PR でも別の head の検査・許可は使わない。
pub fn stage(facts: &[Fact<'_>]) -> Stage {
    use Fact::*;
    use ResultOf as R;
    use Stage as S;
    let mut progress = S::Requested;
    // 出し直し・再開前の許可は、同じ commit でも引き継がない。
    let start = facts.iter().rposition(|f| matches!(f, Opened { .. } | BeforeOpen)).unwrap_or(0);
    let facts = &facts[start..];
    // PR に結び付くまでは作業中の commit、結び付いた後は記録された PR の head で見る。
    let head = match facts.first() {
        Some(Opened { head, .. }) => *head,
        _ => facts.iter().rev().find_map(|f| match f {
            Run { head, .. } => Some(*head),
            _ => None,
        }),
    }
    .filter(|h| !h.is_empty());
    let mut failed = std::collections::BTreeMap::new();
    let mut issues = std::collections::BTreeMap::new();
    let mut permitted = false;

    for &fact in facts {
        match fact {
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
                    (Kind::DraftCi, R::Passed) => S::Verify,
                    (Kind::DraftCi, _) => S::WaitingCi,
                    (Kind::Gate, R::Passed | R::Waived) if matches!(facts.first(), Some(Opened { .. })) => {
                        S::Permission
                    }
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
    use Fact::*;
    use Stage as S;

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
        let cases: &[(&[Fact], Stage, Option<Action>)] = &[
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
            let got = stage(facts);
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
            assert_eq!(stage(&[pr, stale, Permitted { head: "new" }]), S::WaitingCi);
        }
    }
}

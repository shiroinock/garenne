//! 変更全体では手で付けた終了状態、現在の作業、タスクリードへの割り当て、着手の許可の順に見る。
//! 作業ではマージ済み、閉鎖、予定の取りやめ（作業なし）、停止、マージの結果待ち、検査失敗、
//! 採用した指摘の修正、指摘の判断待ち、PR 未提出、下書き CI、動作確認、マージ前の検査、許可、
//! マージ可能の順に見る。現在時刻を取得しない。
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

/// 変更1件の中で、呼び出し側が記録順に重複しない seq を付ける。配列の順序は自由。
#[derive(Clone, Copy, Debug, Serialize)]
pub enum Fact<'a> {
    Change { seq: u64, event: Change<'a> },
    Work { seq: u64, work: Work<'a>, event: Event<'a> },
}

impl<'a> Work<'a> {
    pub fn fact(self, seq: u64, event: Event<'a>) -> Fact<'a> {
        Fact::Work { seq, work: self, event }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub enum Change<'a> {
    Requested { allowed: bool },
    Allowed,
    Assigned { task: &'a str },
    CloudHanded,
    CloudSent { thread: &'a str, branch: &'a str },
    CloudBack,
    DoneWithoutPr,
    Hand(Option<Hand>),
}

/// review はレビューの回を識別する開始時の seq（Run の started）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct FindingId<'a> {
    pub step: &'a str,
    pub review: u64,
    pub n: u32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub enum Decision<'a> {
    Accept,
    Reject { reason: &'a str },
}

#[derive(Clone, Copy, Debug, Serialize)]
pub enum Event<'a> {
    Planned {
        more: Option<bool>,
    },
    PlanCancelled,
    More,
    BeforeOpen {
        head: &'a str,
    },
    Opened {
        url: &'a str,
        head: Option<&'a str>,
    },
    /// started は実行開始時の seq。同じ回の開始と終了に同じ値を使う。
    Run {
        started: u64,
        step: &'a str,
        kind: Kind,
        head: &'a str,
        result: ResultOf,
        note: Option<&'a str>,
    },
    Finding {
        head: &'a str,
        id: FindingId<'a>,
        summary: &'a str,
        important: bool,
    },
    Judged {
        head: &'a str,
        id: FindingId<'a>,
        decision: Decision<'a>,
    },
    Permitted {
        head: &'a str,
    },
    MergePending {
        head: &'a str,
    },
    Resend {
        head: &'a str,
    },
    Stopped,
    Resumed,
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

/// 手で付けた状態は、出来事からの計算が終わってから反映する。
pub fn steps(current: Option<Work<'_>>, facts: &[Fact<'_>]) -> Steps {
    let changes = || {
        facts.iter().filter_map(|f| match *f {
            Fact::Change { seq, event } => Some((seq, event)),
            _ => None,
        })
    };
    let hand = changes()
        .filter_map(|(seq, e)| match e {
            Change::Hand(h) => Some((seq, h)),
            _ => None,
        })
        .max_by_key(|x| x.0)
        .and_then(|x| x.1);
    let work = current.and_then(|w| History::of(w, facts).stage());
    let stage_by_events = work.unwrap_or_else(|| {
        use Change::*;
        let assigned = changes()
            .filter_map(|(seq, e)| match e {
                Assigned { .. } | CloudHanded | CloudSent { .. } => Some((seq, Stage::Assigned)),
                DoneWithoutPr => Some((seq, Stage::Completed)),
                Requested { .. } | CloudBack => Some((seq, Stage::Requested)),
                _ => None,
            })
            .max_by_key(|x| x.0)
            .map(|x| x.1);
        let allowed = changes()
            .filter_map(|(seq, e)| match e {
                Requested { allowed } => Some((seq, allowed)),
                Allowed | CloudBack => Some((seq, true)),
                _ => None,
            })
            .max_by_key(|x| x.0)
            .is_some_and(|x| x.1);
        match assigned {
            Some(Stage::Assigned) => Stage::Assigned,
            Some(Stage::Completed) => Stage::Completed,
            _ if allowed => Stage::Requested,
            _ => Stage::Candidate,
        }
    });
    let stage = match hand {
        Some(Hand::Cancelled) => Stage::Cancelled,
        Some(Hand::Completed) => Stage::Completed,
        _ => stage_by_events,
    };
    Steps { stage_by_events, stage, hand }
}

struct History<'a>(Vec<(u64, Event<'a>)>);

use Event::*;

#[derive(Default)]
struct Findings {
    accepted: bool,
    unanswered: bool,
}

impl ResultOf {
    fn conclusive(self) -> bool {
        matches!(self, Self::Passed | Self::Skipped | Self::Waived | Self::Failed)
    }
}

impl<'a> History<'a> {
    fn of(current: Work<'_>, facts: &[Fact<'a>]) -> Self {
        Self(
            facts
                .iter()
                .filter_map(|f| match *f {
                    Fact::Work { seq, work, event } if work == current => Some((seq, event)),
                    _ => None,
                })
                .collect(),
        )
    }

    fn latest<T>(&self, pick: impl Fn(Event<'a>) -> Option<T>) -> Option<T> {
        self.0.iter().filter_map(|&(seq, e)| pick(e).map(|v| (seq, v))).max_by_key(|x| x.0).map(|x| x.1)
    }

    fn last(&self, matches: impl Fn(Event<'a>) -> bool) -> Option<u64> {
        self.0.iter().filter_map(|&(seq, e)| matches(e).then_some(seq)).max()
    }

    fn result(&self, head: &str, kind: Kind) -> Option<ResultOf> {
        self.latest(|e| match e {
            Event::Run { head: h, kind: k, result, .. } if head == h && kind == k && result.conclusive() => {
                Some(result)
            }
            _ => None,
        })
    }

    fn pending(&self, head: &str) -> bool {
        let sent = self.last(|e| matches!(e, MergePending { head: h } if h == head));
        let cleared = self.last(|e| match e {
            Resend { head: h } | Run { head: h, kind: Kind::Merge, result: ResultOf::Failed, .. } => h == head,
            _ => false,
        });
        sent > cleared
    }

    fn permitted(&self, head: &str) -> bool {
        self.0.iter().any(|&(_, e)| matches!(e, Permitted { head: h } if h == head))
    }

    // 実行中・中断だけでは前のレビューを置き換えない。指摘のない完了も新しい回に数える。
    fn latest_review(&self, head: &str, step: &str) -> Option<u64> {
        self.0
            .iter()
            .filter_map(|&(_, e)| match e {
                Run { started, head: h, step: s, kind: Kind::Review, result, .. }
                    if h == head && s == step && result.conclusive() =>
                {
                    Some(started)
                }
                Finding { head: h, id, .. } if h == head && id.step == step => Some(id.review),
                _ => None,
            })
            .max()
    }

    fn findings(&self, head: &str) -> Findings {
        let important = || {
            self.0.iter().filter_map(|&(_, e)| match e {
                Finding { head: h, id, important: true, .. } if h == head => Some(id),
                _ => None,
            })
        };
        let decisions = |id| {
            self.0.iter().filter_map(move |&(_, e)| match e {
                Judged { head: h, id: i, decision } if h == head && i == id => Some(decision),
                _ => None,
            })
        };
        // 採用したものは同じ head で再レビューしても解消しない。
        let accepted = important().any(|id| decisions(id).any(|d| matches!(d, Decision::Accept)));
        let unanswered = important().any(|id| {
            self.latest_review(head, id.step) == Some(id.review)
                && !decisions(id).any(|d| matches!(d, Decision::Reject { reason } if !reason.trim().is_empty()))
        });
        Findings { accepted, unanswered }
    }

    fn stage(&self) -> Option<Stage> {
        use ResultOf::Failed;
        use Stage as S;
        let has = |predicate: fn(Event<'a>) -> bool| self.last(predicate).is_some();
        let opened = self.last(|e| matches!(e, Opened { .. }));
        let has_pr = opened > self.last(|e| matches!(e, BeforeOpen { .. }));
        let head = self
            .latest(|e| match e {
                Opened { head, .. } => Some(head),
                BeforeOpen { head } => Some(Some(head)),
                _ => None,
            })
            .unwrap_or_else(|| {
                self.latest(|e| match e {
                    Run { head, .. } => Some(head),
                    _ => None,
                })
            })
            .filter(|h| !h.is_empty());
        let result = |kind| head.and_then(|h| self.result(h, kind));
        let stopped = self.last(|e| matches!(e, Stopped)) > self.last(|e| matches!(e, Run { .. } | Resumed));
        let failed = || {
            [Kind::Checks, Kind::Review, Kind::Verify, Kind::Gate, Kind::Merge, Kind::Other]
                .iter()
                .any(|&kind| result(kind) == Some(Failed))
        };
        // 同じ head でマージ前の検査を通った記録は、先行する検査の記録がない場合にも使える。
        let gate = result(Kind::Gate).is_some();
        Some(match head.map(|h| self.findings(h)).unwrap_or_default() {
            _ if has(|e| matches!(e, Merged)) => S::Merged,
            _ if self.last(|e| matches!(e, Closed)) > opened => S::Closed,
            _ if has(|e| matches!(e, PlanCancelled)) => return None,
            _ if stopped => S::Stopped,
            _ if head.is_some_and(|h| self.pending(h)) => S::MergePending,
            _ if result(Kind::DraftCi) == Some(Failed) => S::CiFailed,
            _ if failed() => S::Fix,
            Findings { accepted: true, .. } => S::Fix,
            Findings { unanswered: true, .. } => S::Review,
            _ if !has_pr && has(|e| matches!(e, Planned { .. })) => S::Planned,
            _ if !has_pr => return None,
            _ if !gate && result(Kind::DraftCi).is_none() => S::WaitingCi,
            _ if !gate && result(Kind::Verify).is_none() => S::Verify,
            _ if !gate => S::Gate,
            _ if !head.is_some_and(|h| self.permitted(h)) => S::Permission,
            _ => S::Ready,
        })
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
mod tests;

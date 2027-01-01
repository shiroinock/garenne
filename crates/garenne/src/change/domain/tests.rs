use super::*;
use ResultOf as R;
use Stage as S;

const FIRST: Work = Work::Plan { task: "t-1", n: 1 };
const SECOND: Work = Work::Plan { task: "t-1", n: 2 };
const NEXT: Work = Work::BeforePlan { id: "next" };

fn stage(work: Work<'_>, facts: &[Fact<'_>]) -> Stage {
    steps(Some(work), facts).stage_by_events
}

fn numbered<'a>(events: &[Event<'a>]) -> Vec<Fact<'a>> {
    events.iter().enumerate().map(|(i, &e)| FIRST.fact(i as u64 + 1, e)).collect()
}

fn single(events: &[Event<'_>]) -> Stage {
    stage(FIRST, &numbered(events))
}

const ASSIGNED: Fact = Fact::Change { seq: 0, event: Change::Assigned { task: "t-1" } };
const REQUEST: Fact = Fact::Change { seq: 0, event: Change::Requested { allowed: true } };
const ID: FindingId = FindingId { step: "review", review: 1, n: 1 };

#[test]
fn progress_and_actions() {
    let cases: &[(&[Event], Stage, Option<Action>)] = &[
        (&[OPEN, run(Kind::DraftCi, R::Failed), GATE, YES], S::CiFailed, Some(Action::Fix)),
        (&[OPEN, GATE, YES, PENDING], S::MergePending, None),
        (&[REVIEW, ISSUE], S::Review, Some(Action::Judge)),
        (&[OPEN, GATE, YES, Opened { url: "pr", head: Some("b") }], S::WaitingCi, Some(Action::CheckCi)),
        (&[OPEN, run(Kind::Verify, R::Failed), GATE, YES], S::Fix, Some(Action::Fix)),
        (&[OPEN, CI], S::Verify, Some(Action::Verify)),
        (&[], S::Requested, Some(Action::Assign)),
        (&[OPEN], S::WaitingCi, Some(Action::CheckCi)),
        (&[OPEN, run(Kind::DraftCi, R::Failed)], S::CiFailed, Some(Action::Fix)),
        (&[OPEN, ISSUE, GATE, YES], S::Review, Some(Action::Judge)),
        (&[OPEN, GATE, YES], S::Ready, Some(Action::Merge)),
        (&[OPEN, GATE, YES, Merged], S::Merged, None),
        (&[PlanCancelled], S::Assigned, Some(Action::Plan)),
        (&[OPEN, GATE, Permitted { head: "b" }], S::Permission, Some(Action::AskPermission)),
        (&[OPEN, YES], S::WaitingCi, Some(Action::CheckCi)),
        (&[OPEN, GATE, YES, Stopped], S::Stopped, Some(Action::Resume)),
        (&[OPEN, ISSUE, new_review(), GATE, YES], S::Ready, Some(Action::Merge)),
    ];
    for &(events, expected, next) in cases {
        let mut facts = numbered(events);
        facts.push(if matches!(events, [PlanCancelled]) { ASSIGNED } else { REQUEST });
        let got = stage(FIRST, &facts);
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
    for stale in [run(Kind::DraftCi, R::Failed), CI, run(Kind::Review, R::Failed), ISSUE, GATE] {
        assert_eq!(single(&[pr, stale, Permitted { head: "new" }]), S::WaitingCi);
    }
}

#[test]
fn permission_is_local_to_the_plan_even_on_the_same_head() {
    let other = Work::Plan { task: "t-2", n: 1 };
    let facts = [FIRST.fact(1, OPEN), FIRST.fact(2, GATE), SECOND.fact(3, YES), other.fact(4, YES)];
    assert_eq!(stage(FIRST, &facts), S::Permission);
}

#[test]
fn cancellation_keeps_the_event_stage() {
    let result = steps(
        Some(NEXT),
        &[NEXT.fact(1, Stopped), Fact::Change { seq: 2, event: Change::Hand(Some(Hand::Cancelled)) }],
    );
    assert_eq!(result.stage_by_events, S::Stopped);
    assert_eq!(result.stage, S::Cancelled);
    assert!(operations(result.stage).allowed.is_empty());
}

#[test]
fn more_keeps_later_check_failure() {
    let facts = [ASSIGNED, FIRST.fact(1, OPEN), NEXT.fact(2, FAILED), FIRST.fact(3, Merged), FIRST.fact(4, More)];
    assert_eq!(stage(NEXT, &facts), S::Fix);
    assert_eq!(stage(FIRST, &facts), S::Merged);
    assert_eq!(steps(None, &facts).stage, S::Assigned);
}

#[test]
fn cancelled_plan_keeps_later_finding() {
    let facts = [SECOND.fact(1, REVIEW), SECOND.fact(2, ISSUE), FIRST.fact(3, PlanCancelled)];
    assert_eq!(stage(SECOND, &facts), S::Review);
}

#[test]
fn more_keeps_later_stop() {
    let facts = [NEXT.fact(1, Stopped), FIRST.fact(2, Merged), FIRST.fact(3, More)];
    assert_eq!(stage(NEXT, &facts), S::Stopped);
}

#[test]
fn waived_draft_ci_advances_to_verify() {
    let waived = run(Kind::DraftCi, R::Waived);
    assert_eq!(single(&[OPEN, waived]), S::Verify);
    assert_eq!(single(&[OPEN, waived]).next(), Some(Action::Verify));
}

const OPEN: Event = Opened { url: "pr", head: Some("a") };
const YES: Event = Permitted { head: "a" };
const PENDING: Event = MergePending { head: "a" };
const ISSUE: Event = Finding { id: ID, head: "a", summary: "bug", important: true };
const GATE: Event = run(Kind::Gate, ResultOf::Passed);
const CI: Event = run(Kind::DraftCi, ResultOf::Passed);
const FAILED: Event = run(Kind::Checks, ResultOf::Failed);
const REVIEW: Event = run(Kind::Review, ResultOf::Running);
const fn run(kind: Kind, result: ResultOf) -> Event<'static> {
    Run { started: 1, step: "review", kind, head: "a", result, note: None }
}

#[test]
fn merged_before_gate_end() {
    assert_eq!(single(&[OPEN, GATE, YES, Merged, GATE]), S::Merged);
}

#[test]
fn merged_before_ci_end() {
    assert_eq!(single(&[OPEN, Merged, CI]), S::Merged);
}

#[test]
fn merged_before_stop() {
    assert_eq!(single(&[OPEN, Merged, Stopped]), S::Merged);
}

#[test]
fn closed_before_ci_end() {
    assert_eq!(single(&[OPEN, Closed, CI]), S::Closed);
}

#[test]
fn failed_merge_ends_pending() {
    assert_eq!(single(&[OPEN, GATE, YES, PENDING, run(Kind::Merge, ResultOf::Failed)]), S::Fix);
}

#[test]
fn interrupted_review_keeps_findings() {
    assert_eq!(single(&[OPEN, CI, REVIEW, ISSUE, run(Kind::Review, ResultOf::Interrupted)]), S::Review);
}

#[test]
fn later_judgement_resolves_one_finding() {
    let reject = Judged { head: "a", id: ID, decision: Decision::Reject { reason: "対象外" } };
    assert_eq!(single(&[OPEN, CI, REVIEW, ISSUE, reject]), S::Verify);
}

#[test]
fn assignment_survives_work_change() {
    let facts = [
        ASSIGNED,
        FIRST.fact(1, Merged),
        FIRST.fact(2, More),
        NEXT.fact(
            3,
            Run { started: 3, step: "checks", kind: Kind::Checks, head: "b", result: ResultOf::Passed, note: None },
        ),
    ];
    assert_eq!(stage(NEXT, &facts), S::Assigned);
}

#[test]
fn repeated_open_keeps_failures() {
    assert_eq!(single(&[OPEN, FAILED, OPEN]), S::Fix);
}

#[test]
fn repeated_open_keeps_findings() {
    assert_eq!(single(&[OPEN, REVIEW, ISSUE, OPEN]), S::Review);
}

#[test]
fn repeated_open_keeps_permission() {
    assert_eq!(single(&[OPEN, GATE, YES, OPEN]), S::Ready);
}

fn permute<T>(items: &mut [T], i: usize, check: &impl Fn(&[T])) {
    if i == items.len() {
        check(items);
        return;
    }
    for j in i..items.len() {
        items.swap(i, j);
        permute(items, i + 1, check);
        items.swap(i, j);
    }
}

fn invariant(events: &[Event<'_>], expected: Stage) {
    let mut facts = numbered(events);
    permute(&mut facts, 0, &|items| assert_eq!(stage(FIRST, items), expected, "{items:?}"));
}

#[test]
fn ready_permutations() {
    invariant(&[OPEN, CI, run(Kind::Verify, ResultOf::Passed), GATE, YES], S::Ready);
}

#[test]
fn merged_permutations() {
    invariant(&[OPEN, GATE, YES, PENDING, Merged, GATE], S::Merged);
}

#[test]
fn fix_permutations() {
    invariant(&[OPEN, CI, FAILED, GATE, YES], S::Fix);
}

#[test]
fn review_permutations() {
    invariant(&[OPEN, CI, REVIEW, ISSUE, run(Kind::Review, ResultOf::Interrupted)], S::Review);
}

#[test]
fn merged_dominates_every_event() {
    for extra in [
        OPEN,
        Closed,
        Stopped,
        More,
        PlanCancelled,
        BeforeOpen { head: "b" },
        Resumed,
        Resend { head: "a" },
        Judged { head: "a", id: ID, decision: Decision::Accept },
        Planned { more: None },
        YES,
        PENDING,
        ISSUE,
        CI,
        GATE,
        FAILED,
        REVIEW,
        Merged,
    ] {
        assert_eq!(single(&[OPEN, Merged, extra]), S::Merged, "{extra:?}");
    }
}

#[test]
fn resend_allows_a_new_attempt() {
    let resend = Resend { head: "a" };
    assert_eq!(single(&[OPEN, GATE, YES, PENDING, resend]), S::Ready);
    assert_eq!(single(&[OPEN, GATE, YES, PENDING, resend, PENDING]), S::MergePending);
    assert_eq!(single(&[OPEN, GATE, YES, PENDING, Resend { head: "b" }]), S::MergePending);
}

#[test]
fn only_conclusive_runs_replace_results() {
    for result in [R::Running, R::Interrupted, R::Void] {
        assert_eq!(single(&[OPEN, FAILED, run(Kind::Checks, result)]), S::Fix);
    }
    for result in [R::Passed, R::Skipped, R::Waived] {
        assert_eq!(single(&[OPEN, FAILED, run(Kind::Checks, result)]), S::WaitingCi);
    }
}

#[test]
fn findings_are_numbered_and_accepted_ones_stay_on_the_head() {
    let second = FindingId { n: 2, ..ID };
    let issue = Finding { head: "a", id: second, summary: "two", important: true };
    let reject = Judged { head: "a", id: ID, decision: Decision::Reject { reason: "対象外" } };
    let accept = Judged { head: "a", id: second, decision: Decision::Accept };
    assert_eq!(single(&[OPEN, CI, REVIEW, ISSUE, issue, reject]), S::Review);
    assert_eq!(single(&[OPEN, CI, REVIEW, ISSUE, issue, accept]), S::Fix);
    assert_eq!(single(&[OPEN, CI, REVIEW, issue, accept, new_review()]), S::Fix);
    assert_eq!(single(&[OPEN, CI, REVIEW, issue, accept, Opened { url: "pr", head: Some("b") }]), S::WaitingCi);
}

#[test]
fn reopened_and_resumed_use_record_order() {
    invariant(&[OPEN, Closed, OPEN, Stopped, Resumed], S::WaitingCi);
    invariant(&[OPEN, Closed, OPEN, Stopped, CI], S::Verify);
}

fn new_review() -> Event<'static> {
    Run { started: 3, step: "review", kind: Kind::Review, head: "a", result: R::Passed, note: None }
}

#[test]
fn passing_the_same_review_keeps_its_findings() {
    invariant(&[OPEN, CI, REVIEW, ISSUE, run(Kind::Review, R::Passed)], S::Review);
}

#[test]
fn change_facts_use_record_order() {
    let allowed = Fact::Change { seq: 2, event: Change::Allowed };
    let candidate = Fact::Change { seq: 1, event: Change::Requested { allowed: false } };
    assert_eq!(steps(None, &[candidate]).stage, S::Candidate);
    assert_eq!(steps(None, &[allowed, candidate]).stage, S::Requested);
    let done = Fact::Change { seq: 4, event: Change::Hand(Some(Hand::Completed)) };
    let merged = FIRST.fact(3, Merged);
    let result = steps(Some(FIRST), &[done, merged]);
    assert_eq!(result.stage, S::Completed);
    assert_eq!(result.stage_by_events, S::Merged);
    let reset = Fact::Change { seq: 5, event: Change::Hand(None) };
    assert_eq!(steps(Some(FIRST), &[reset, done, merged]).stage, S::Merged);
}

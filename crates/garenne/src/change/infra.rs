//! 本体の load は記録の末尾を修復するため、ここではメモリ上でだけ復元する。
use super::domain::{Fact, Kind, ResultOf};
use crate::cloud::Did;
use crate::flow::{Consent, Flow, FlowStatus, RunResult};
use crate::review::Severity;
use crate::task::{self, PlannedPr, TaskRec};
use crate::ticket::{Ticket, Tickets};
use crate::workflow::{self, Builtin, Script, StepKind};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

/// 既存の store::read_only は追記権限も要る。読み取り専用の記録でも、
/// 本体と同様にリンクをたどらず、自分の普通のファイルだけを読む。
fn read_only(path: &Path) -> Result<Option<Vec<u8>>> {
    let opened = std::fs::File::options().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path);
    let mut file = match opened {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => other.with_context(|| format!("記録を開けない: {}", path.display()))?,
    };
    let meta = file.metadata()?;
    anyhow::ensure!(
        meta.is_file() && meta.uid() == unsafe { libc::getuid() },
        "記録が自分の普通のファイルでない: {}",
        path.display()
    );
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(Some(buf))
}

pub(super) struct Records {
    tickets: Tickets,
    cloud: BTreeMap<String, Vec<(u64, Did)>>,
    tasks: Vec<TaskRec>,
}

pub(super) fn read(data: &Path) -> Result<Records> {
    let raw = read_only(&data.join("tickets.jsonl"))?.unwrap_or_default();
    let (tickets, cloud) = tickets_with_cloud(&raw);
    let mut tasks = Vec::new();
    let dir = data.join("tasks");
    if dir.try_exists()? {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(id) = name.to_str().filter(|id| task::valid_task_id(id)) else { continue };
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let path = entry.path().join("events.jsonl");
            if let Some(buf) = read_only(&path)?
                && let Some(t) = task::parse(id, &path, &buf, |s| eprintln!("garenne: {s}"))?
            {
                tasks.push(t);
            }
        }
    }
    tasks.sort_by(|a, b| (a.created_ms, &a.id).cmp(&(b.created_ms, &b.id)));
    Ok(Records { tickets, tasks, cloud })
}

// Back で現在の cloud が消えても、スレッドとブランチは履歴に残す。
fn tickets_with_cloud(raw: &[u8]) -> (Tickets, BTreeMap<String, Vec<(u64, Did)>>) {
    let mut cloud = BTreeMap::<String, Vec<_>>::new();
    let tickets = Tickets::parse_with_cloud(raw, |id, at, did| {
        if matches!(did, Did::Handed { .. } | Did::Sent { .. } | Did::Back { .. }) {
            cloud.entry(id.to_owned()).or_default().push((at, did.clone()));
        }
    });
    (tickets, cloud)
}

#[derive(Default)]
pub(super) struct Change<'a> {
    pub ticket: Option<&'a Ticket>,
    pub cloud: &'a [(u64, Did)],
    pub tasks: Vec<&'a str>,
    pub plans: Vec<&'a PlannedPr>,
    pub flows: Vec<&'a Flow>,
    pub done: bool,
}

impl Records {
    /// 1 枚を 1 件とし、複数のチケットを持つタスクでは PR ごとの紐付けを優先する。
    pub(super) fn changes(&self) -> BTreeMap<&str, Change<'_>> {
        let mut all = BTreeMap::new();
        let tickets = self.tickets.all();
        for &t in &tickets {
            let cloud = self.cloud.get(&t.id).map_or(&[][..], Vec::as_slice);
            all.insert(t.id.as_str(), Change { ticket: Some(t), cloud, ..Change::default() });
        }
        for task in &self.tasks {
            let mut ids: Vec<_> = tickets
                .iter()
                .filter(|t| {
                    (t.repo == task.repo && t.cloud.as_ref().and_then(|c| c.branch.as_ref()) == Some(&task.branch))
                        || t.moves.iter().any(|m| m.assignee.as_ref().is_some_and(|a| a.task == task.id))
                        || task.prs.iter().any(|p| p.is_for(&t.id))
                        || task.flow.as_ref().and_then(|f| f.ticket.as_ref()) == Some(&t.id)
                })
                .map(|t| t.id.as_str())
                .collect();
            if ids.is_empty() {
                ids.push(&task.id);
            }
            let fallback = if ids.len() == 1 { ids[0] } else { &task.id };
            for &id in &ids {
                let c = all.entry(id).or_default();
                c.tasks.push(&task.id);
                c.done |= task.done && (ids.len() == 1 || c.ticket.is_some_and(|t| t.made(&task.id)));
            }
            for p in &task.prs {
                let mut owners: Vec<_> = ids.iter().copied().filter(|id| p.is_for(id)).collect();
                if owners.is_empty() {
                    owners.push(fallback);
                }
                for id in owners {
                    let c = all.entry(id).or_default();
                    c.plans.push(p);
                    if !c.tasks.contains(&task.id.as_str()) {
                        c.tasks.push(&task.id);
                    }
                }
            }
            if let Some(f) = &task.flow {
                let plan = task.this_pr();
                let mut owners: Vec<_> = ids
                    .iter()
                    .copied()
                    .filter(|id| f.ticket.as_deref() == Some(id) || plan.is_some_and(|p| p.is_for(id)))
                    .collect();
                if owners.is_empty() {
                    owners.push(fallback);
                }
                for id in owners {
                    let c = all.entry(id).or_default();
                    c.flows.push(f);
                    if !c.tasks.contains(&task.id.as_str()) {
                        c.tasks.push(&task.id);
                    }
                }
            }
        }
        for c in all.values_mut() {
            c.plans.sort_by_key(|p| p.planned_ms);
            c.flows.sort_by_key(|f| f.started_ms);
        }
        all
    }
}

fn kind(k: &StepKind) -> Kind {
    match k {
        StepKind::Gate { .. } => Kind::Gate,
        StepKind::Review { .. } => Kind::Review,
        StepKind::Verify { .. } => Kind::Verify,
        StepKind::Script { script: Script::Builtin(b), .. } => match b {
            Builtin::DraftCi => Kind::DraftCi,
            Builtin::Checks => Kind::Checks,
            Builtin::Merge => Kind::Merge,
            _ => Kind::Other,
        },
        _ => Kind::Other,
    }
}

pub(super) fn flow_facts<'a>(f: &'a Flow, out: &mut Vec<Fact<'a>>) -> Option<Kind> {
    let wf = workflow::parse(&f.def).ok();
    for r in &f.runs {
        let step = wf.as_ref().and_then(|w| w.steps.iter().find(|s| s.id == r.step));
        let kind = step.map_or(Kind::Other, |s| kind(&s.kind));
        let result = match r.result {
            None => ResultOf::Running,
            Some(RunResult::Passed) => ResultOf::Passed,
            Some(RunResult::Failed) => ResultOf::Failed,
            Some(RunResult::Skipped) => ResultOf::Skipped,
            Some(RunResult::Waived) => ResultOf::Waived,
            Some(RunResult::Void) => ResultOf::Void,
            Some(RunResult::Interrupted) => ResultOf::Interrupted,
        };
        out.push(Fact::Run { step: &r.step, kind, head: &r.head, result, note: r.note.as_deref() });
        if let Some(review) = &r.review {
            for (n, finding) in review.numbered() {
                let j = review.judgements.iter().find(|j| j.finding == n);
                out.push(Fact::Finding {
                    step: &r.step,
                    head: &r.head,
                    summary: &finding.summary,
                    important: finding.severity == Severity::Important,
                    accepted: j.map(|j| j.accept),
                    reason: j.and_then(|j| j.reason.as_deref()),
                });
            }
        }
    }
    for (what, on) in &f.consents {
        if *what == Consent::Merge {
            out.push(Fact::Permitted { head: on });
        }
    }
    if let Some((n, head)) = &f.sent
        && !f.consented(Consent::Resend, &n.to_string())
        && !f.runs.iter().any(|r| r.n == *n && r.result == Some(RunResult::Passed))
    {
        out.push(Fact::MergePending { head });
    }
    if f.status == FlowStatus::Stopped {
        out.push(Fact::Stopped);
    }
    wf?.steps.iter().find(|s| s.id == f.at).map(|s| kind(&s.kind))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::change::domain::Stage;

    #[test]
    fn shared_task_keeps_each_tickets_pr_and_counts_an_orphan_task() {
        let tickets = Tickets::parse(
            br#"{"t":"created","v":1,"at_ms":1,"ticket":{"id":"tk-a","state":"todo","repo":"r","title":"a"}}
{"t":"created","v":1,"at_ms":1,"ticket":{"id":"tk-b","state":"todo","repo":"r","title":"b"}}"#,
        );
        let created = r#"{"v":1,"at_ms":1,"t":"created","title":"x","repo":"r","base":"main","start":"main","branch":"b","worktree":"w"}"#;
        let rows = r#"
{"v":1,"at_ms":2,"t":"pr_planned","ticket":"tk-a","n":1,"title":"a"}
{"v":1,"at_ms":3,"t":"pr_linked","n":1,"url":"a","state":"merged","head":"h"}
{"v":1,"at_ms":4,"t":"pr_planned","ticket":"tk-b","n":2,"title":"b"}"#;
        let parse = |id, events: &str| {
            task::parse(id, Path::new("events.jsonl"), events.as_bytes(), |s| panic!("{s}")).unwrap().unwrap()
        };
        let tasks = vec![parse("t-1", &format!("{created}{rows}")), parse("t-2", created)];
        let records = Records { tickets, tasks, cloud: BTreeMap::new() };
        let all = records.changes();
        assert_eq!(all.len(), 3);
        let a = all["tk-a"].inspect("tk-a").row;
        assert_eq!(a.steps.stage, Stage::Merged);
        assert_eq!(a.differences, ["open_but_all_prs_merged"]);
        assert_eq!(all["tk-b"].inspect("tk-b").row.steps.stage, Stage::Planned);
        assert_eq!(all["t-2"].inspect("t-2").row.steps.stage, Stage::Assigned);
    }
    use super::super::Check;
    use serde_json::{Value, json};

    fn records(moves: &[Value], events: &[Value]) -> Records {
        let mut lines = vec![
            json!({"v":1,"at_ms":1,"t":"created","ticket":{"id":"tk-a","state":"todo","repo":"r","title":"a"}})
                .to_string(),
        ];
        for (n, event) in moves.iter().enumerate() {
            let mut row = json!({"v":1,"at_ms":n+2,"id":"tk-a"});
            if event.get("did").is_some() {
                row["t"] = json!("edited");
                row["edit"] = json!({});
                row["cloud"] = event.clone();
            } else {
                row["t"] = json!("moved");
                row["moved"] = event.clone();
            }
            lines.push(row.to_string());
        }
        let (tickets, cloud) = tickets_with_cloud(lines.join("\n").as_bytes());
        let mut tasks = Vec::new();
        if !events.is_empty() {
            let mut rows = vec![
                json!({"v":1,"at_ms":1,"t":"created","title":"x","repo":"r",
                "base":"main","start":"main","branch":"cloud/a","worktree":"w"})
                .to_string(),
            ];
            for (n, mut event) in events.iter().cloned().enumerate() {
                event["v"] = json!(1);
                event["at_ms"] = json!(n + 10);
                rows.push(event.to_string());
            }
            let raw = rows.join("\n");
            tasks.push(
                task::parse("t-1", Path::new("events.jsonl"), raw.as_bytes(), |s| panic!("{s}")).unwrap().unwrap(),
            );
        }
        Records { tickets, cloud, tasks }
    }

    fn assigned() -> Value {
        json!({"to":"assigned","assignee":{"task":"t-1"}})
    }
    fn sent() -> Vec<Value> {
        vec![
            json!({"did":"turn","ran":{"at":"cloud","by":"human","why":"test"}}),
            json!({"did":"handed"}),
            json!({"did":"sent","session":"thread-1","branch":"cloud/a"}),
        ]
    }

    #[test]
    fn manual_done_does_not_supply_merge_evidence() {
        let records = records(&[json!({"to":"done"})], &[]);
        let all = records.changes();
        let row = all["tk-a"].inspect("tk-a").row;
        assert_eq!(row.steps.stage, Stage::Completed);
        assert_eq!(row.steps.stage_by_events, Stage::Requested);
        let report = Check::collect(vec![row]);
        assert_eq!(report.by_kind["done_without_merged_pr"].ids, ["tk-a"]);
        assert_eq!(report.mismatches, 1);
    }

    #[test]
    fn explicit_task_done_means_no_pr_by_design() {
        let records = records(&[assigned(), json!({"to":"done"})], &[json!({"t":"done"})]);
        let all = records.changes();
        let report = Check::collect(vec![all["tk-a"].inspect("tk-a").row]);
        assert_eq!(report.by_kind["done_without_pr_by_design"].count, 1);
        assert_eq!(report.by_kind["done_without_merged_pr"].count, 0);
        assert_eq!(report.mismatches, 0);
    }

    #[test]
    fn request_alone_is_not_a_mismatch() {
        let records = records(&[], &[]);
        let all = records.changes();
        let report = Check::collect(vec![all["tk-a"].inspect("tk-a").row]);
        assert_eq!(report.by_kind["no_facts"].ids, ["tk-a"]);
        assert_eq!(report.mismatches, 0);
    }

    #[test]
    fn assignment_survives_return_to_todo_and_categories_overlap() {
        let records = records(
            &[assigned(), json!({"to":"todo"})],
            &[
                json!({"t":"pr_planned","n":1,"title":"a","more":false}),
                json!({"t":"pr_linked","n":1,"url":"a","state":"merged"}),
            ],
        );
        let all = records.changes();
        let report = Check::collect(vec![all["tk-a"].inspect("tk-a").row]);
        assert_eq!(report.by_kind["assigned_but_todo"].ids, ["tk-a"]);
        assert_eq!(report.by_kind["open_but_all_prs_merged"].ids, ["tk-a"]);
        assert_eq!(report.mismatches, 1);
    }

    #[test]
    fn cancelled_plan_is_visible_even_alongside_a_merge() {
        let records = records(
            &[assigned(), json!({"to":"done"})],
            &[
                json!({"t":"pr_planned","n":1,"title":"a"}),
                json!({"t":"pr_settled","n":1,"state":"cancelled"}),
                json!({"t":"pr_planned","n":2,"title":"b"}),
                json!({"t":"pr_linked","n":2,"url":"b","state":"merged"}),
            ],
        );
        let all = records.changes();
        assert_eq!(all["tk-a"].inspect("tk-a").row.differences, ["cancelled_plan_on_done"]);
    }

    #[test]
    fn cloud_branch_can_link_a_recorded_merge_but_more_keeps_it_open() {
        for more in [true, false] {
            let records = records(
                &sent(),
                &[
                    json!({"t":"pr_planned","n":1,"title":"a","more":more}),
                    json!({"t":"pr_linked","n":1,"url":"a","state":"merged"}),
                ],
            );
            let all = records.changes();
            assert_eq!(all.len(), 1);
            let row = all["tk-a"].inspect("tk-a").row;
            assert_eq!(row.differences.contains(&"open_but_all_prs_merged"), !more);
        }
    }

    #[test]
    fn cloud_branch_alone_is_not_a_merge() {
        let records = records(&sent(), &[]);
        let all = records.changes();
        let s = all["tk-a"].inspect("tk-a");
        assert_eq!(s.row.differences, ["cloud_merge_unknown"]);
        assert_eq!(s.row.steps.stage_by_events, Stage::Assigned);
    }

    #[test]
    fn cloud_return_preserves_the_thread_and_branch() {
        let mut events = sent();
        events.push(json!({"did":"back","session":"thread-1","keep":true,"why":"test"}));
        let records = records(&events, &[]);
        let all = records.changes();
        let s = all["tk-a"].inspect("tk-a");
        assert!(matches!(
            s.facts.as_slice(),
            [
                Fact::Requested { .. },
                Fact::CloudHanded,
                Fact::CloudSent { thread: "thread-1", branch: "cloud/a" },
                Fact::CloudBack { thread: Some("thread-1") }
            ]
        ));
        assert_eq!(s.row.steps.stage_by_events, Stage::Requested);
        assert!(s.row.differences.is_empty());
    }

    #[test]
    fn ticket_merge_evidence_counts_and_manual_cancellation_is_separate() {
        let merged = records(&[json!({"to":"done","by_pr":{"url":"a","was":"todo"}})], &[]);
        let all = merged.changes();
        let row = all["tk-a"].inspect("tk-a").row;
        assert_eq!(row.steps.stage_by_events, Stage::Merged);
        assert!(row.differences.is_empty());
        let cancelled = records(&[assigned(), json!({"to":"cancelled"})], &[]);
        let all = cancelled.changes();
        let row = all["tk-a"].inspect("tk-a").row;
        assert_eq!(row.steps.stage_by_events, Stage::Assigned);
        assert_eq!(row.steps.stage, Stage::Cancelled);
        assert_eq!(row.differences, ["stage_override"]);
    }
}

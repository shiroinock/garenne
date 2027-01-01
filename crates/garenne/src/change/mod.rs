//! 変更の進み具合を、記録を書き換えずに調べる。
pub mod domain;
mod infra;

use crate::flow::FlowStatus;
use crate::task::PrState;
use crate::ticket::State;
use anyhow::Result;
use domain::{Fact, Hand, Kind, Stage, Steps};
use infra::Change;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Serialize)]
struct Row<'a> {
    id: &'a str,
    tasks: &'a [&'a str],
    #[serde(flatten)]
    steps: Steps,
    ticket_state: Option<State>,
    plans: Vec<(u32, PrState, Option<&'a str>)>,
    last_step: Option<(&'a str, Option<crate::flow::RunResult>)>,
    at: Option<&'a str>,
    differences: Vec<&'static str>,
}

#[derive(Serialize)]
struct Check<'a> {
    total: usize,
    mismatches: usize,
    unreadable_tasks: Unreadable<'a>,
    by_kind: BTreeMap<&'static str, Group<'a>>,
    changes: Vec<Row<'a>>,
}

#[derive(Serialize)]
struct Unreadable<'a> {
    count: usize,
    ids: &'a [String],
}

#[derive(Serialize)]
struct Group<'a> {
    count: usize,
    ids: Vec<&'a str>,
    description: &'static str,
    mismatch: bool,
}

impl<'a> Check<'a> {
    fn collect(changes: Vec<Row<'a>>, unreadable: &'a [String]) -> Self {
        // 0 件の種類も表示し、比較材料の不足と実際の食い違いを分ける。
        let kinds = [
            ("done_without_merged_pr", "済みだがマージ記録なし。PR が必要な仕事か不明", true),
            ("done_without_pr_by_design", "PR を出さずにタスクを完了", false),
            ("open_but_all_prs_merged", "未完了だが予定の PR はすべてマージ済み", true),
            ("assigned_but_todo", "タスクリードに渡した記録があるが未着手", true),
            ("cancelled_plan_on_done", "済みのチケットに取りやめた予定が残る", true),
            ("no_facts", "依頼以外に進み具合を示す出来事がない", false),
            ("cloud_merge_unknown", "クラウドに依頼済み。記録からはマージの有無が不明", false),
            ("stage_override", "手で付けた終了状態と出来事のステップが異なる", true),
            ("ticket", "チケットの状態と出来事が一致しない", true),
            ("pr", "PR の予定とステップが一致しない", true),
            ("workflow", "ワークフローとステップが一致しない", true),
        ];
        let mut by_kind: BTreeMap<_, _> = kinds
            .into_iter()
            .map(|(name, description, mismatch)| (name, Group { count: 0, ids: Vec::new(), description, mismatch }))
            .collect();
        let mut mismatches = 0;
        for row in &changes {
            let mut different = false;
            for kind in &row.differences {
                let group = by_kind.get_mut(kind).expect("比較の種類");
                group.ids.push(row.id);
                group.count += 1;
                different |= group.mismatch;
            }
            mismatches += usize::from(different);
        }
        let unreadable_tasks = Unreadable { count: unreadable.len(), ids: unreadable };
        Self { total: changes.len(), mismatches, by_kind, changes, unreadable_tasks }
    }
}

#[derive(Serialize)]
struct Show<'a> {
    plan_scope: &'static str,
    #[serde(flatten)]
    row: Row<'a>,
    facts: Vec<Fact<'a>>,
    operations: domain::Operations,
}

impl<'a> Change<'a> {
    fn compare(&self, facts: &[Fact<'_>], steps: &Steps) -> Vec<&'static str> {
        let Some(t) = self.ticket else { return Vec::new() };
        let mut kinds = Vec::new();
        if facts.iter().all(|f| matches!(f, Fact::Requested { .. })) {
            kinds.push("no_facts");
        }
        let merged = self.plans.iter().any(|p| p.state == PrState::Merged)
            || facts.iter().any(|f| {
                matches!(f, Fact::Merged | Fact::Run { kind: Kind::Merge, result: domain::ResultOf::Passed, .. })
            });
        let active =
            self.plans.iter().copied().filter(|p| !matches!(p.state, PrState::Cancelled | PrState::Superseded));
        let all_merged = active.clone().next_back().is_some_and(|last| last.more != Some(true))
            && active.clone().all(|p| p.state == PrState::Merged);
        if t.state == State::Done {
            if !merged {
                kinds.push(if self.done { "done_without_pr_by_design" } else { "done_without_merged_pr" });
            }
            if self.plans.iter().any(|p| p.state == PrState::Cancelled) {
                kinds.push("cancelled_plan_on_done");
            }
        } else if !t.state.closed() && all_merged {
            kinds.push("open_but_all_prs_merged");
        }
        if t.state == State::Todo && facts.iter().any(|f| matches!(f, Fact::Assigned { .. })) {
            kinds.push("assigned_but_todo");
        }
        if t.asked() && !merged && self.plans.is_empty() {
            kinds.push("cloud_merge_unknown");
        }
        if steps.stage != steps.stage_by_events && t.state != State::Done {
            kinds.push("stage_override");
        }
        // 上の具体的な名前が付かない食い違いも残す。
        let fits = match t.state {
            State::Candidate => steps.stage_by_events == Stage::Candidate,
            State::Todo => {
                steps.stage_by_events == Stage::Requested || (steps.stage_by_events == Stage::Assigned && t.asked())
            }
            State::Assigned => !matches!(
                steps.stage_by_events,
                Stage::Requested | Stage::Candidate | Stage::Completed | Stage::Cancelled | Stage::Merged
            ),
            State::Done | State::Cancelled => true,
        };
        if !fits && !kinds.contains(&"open_but_all_prs_merged") && !kinds.contains(&"assigned_but_todo") {
            kinds.push("ticket");
        }
        kinds
    }

    fn inspect(&'a self, id: &'a str) -> Show<'a> {
        let mut facts = Vec::new();
        let ticket_state = self.ticket.map(|t| t.state);
        let hand = match ticket_state {
            Some(State::Done) => Some(Hand::Completed),
            Some(State::Cancelled) => Some(Hand::Cancelled),
            _ => None,
        };
        let mut since = 0;
        if let Some(t) = self.ticket {
            let mut history = Vec::new();
            facts.push(Fact::Requested { allowed: t.allowed() });
            for m in &t.moves {
                if let Some(a) = &m.assignee {
                    since = m.at_ms;
                    history.push((m.at_ms, Fact::Assigned { task: &a.task }));
                }
                if m.by_pr.is_some() || !m.merged.is_empty() {
                    history.push((m.at_ms, Fact::Merged));
                }
                if matches!(m.to, State::Candidate | State::Todo) {
                    since = m.at_ms;
                    history.push((m.at_ms, Fact::Requested { allowed: m.to == State::Todo }));
                }
            }
            for (at, did) in self.cloud {
                use crate::cloud::Did;
                let event = match did {
                    Did::Handed { .. } => Fact::CloudHanded,
                    Did::Sent { session, branch, .. } => Fact::CloudSent { thread: session, branch },
                    Did::Back { session, .. } => Fact::CloudBack { thread: session.as_deref() },
                    _ => continue,
                };
                history.push((*at, event));
            }
            history.sort_by_key(|(at, _)| *at);
            facts.extend(history.into_iter().map(|(_, event)| event));
            // 作成時点の記録だけに cloud がある場合も拾う。
            if self.cloud.is_empty() {
                if let Some(out) = &t.cloud {
                    if out.handed_ms.is_some() {
                        facts.push(Fact::CloudHanded);
                    }
                    if let Some(thread) = &out.ran.sent {
                        facts.push(Fact::CloudSent { thread, branch: out.branch.as_deref().unwrap_or("") });
                    }
                }
                if t.returned {
                    facts.push(Fact::CloudBack { thread: None });
                }
            }
        } else {
            facts.push(Fact::Assigned { task: id });
        }

        // 一度に進める予定は1つ。未決のうち作成済みを優先し、同じ条件なら予定順に選ぶ。
        // 前のタスクリードのマージで、戻した依頼を済みにしない。
        let open =
            self.plans.iter().copied().filter(|p| !p.state.terminal()).min_by_key(|p| p.state == PrState::NotCreated);
        let plan = open.or_else(|| {
            let mut settled = self.plans.iter().copied().rev().filter(|p| p.settled_ms.unwrap_or(0) >= since);
            settled.clone().find(|p| p.state == PrState::Merged).or_else(|| settled.next())
        });
        let flow = self.flows.last().copied().filter(|f| f.started_ms == 0 || f.started_ms >= since);
        let url = plan.and_then(|p| p.url.as_deref());
        if let Some(p) = plan {
            facts.push(Fact::Planned { n: p.n, more: p.more });
        }
        if let Some(url) = url.or_else(|| flow.and_then(|f| f.pr.as_deref()).filter(|_| plan.is_none())) {
            facts.push(Fact::Opened { url, head: plan.and_then(|p| p.head.as_deref()) });
        }
        let current = flow.filter(|f| plan.is_none() || f.pr.is_none() || f.pr.as_deref() == url).and_then(|f| {
            if f.pr.is_none() && url.is_some() {
                facts.push(Fact::BeforeOpen);
            }
            infra::flow_facts(f, &mut facts)
        });
        if let Some(p) = plan {
            match p.state {
                PrState::Merged => {
                    facts.push(Fact::Merged);
                    if p.more == Some(true) {
                        facts.push(Fact::More);
                    }
                }
                PrState::Closed => facts.push(Fact::Closed),
                PrState::Cancelled | PrState::Superseded => facts.push(Fact::PlanCancelled),
                _ => {}
            }
        }
        if self.done {
            facts.push(Fact::DoneWithoutPr);
        }
        let steps = domain::steps(&facts, hand);
        let stage = steps.stage;
        let mut differences = self.compare(&facts, &steps);
        if let Some(p) = plan {
            let fits = match p.state {
                PrState::NotCreated => matches!(stage, Stage::Planned | Stage::Fix | Stage::Review | Stage::Stopped),
                PrState::Open => !matches!(
                    stage,
                    Stage::Planned | Stage::Merged | Stage::Completed | Stage::Cancelled | Stage::Closed
                ),
                PrState::Merged => stage == Stage::Merged || p.more == Some(true),
                PrState::Closed => stage == Stage::Closed,
                PrState::Cancelled | PrState::Superseded => matches!(stage, Stage::Assigned | Stage::Cancelled),
            };
            if !fits && !differences.contains(&"cancelled_plan_on_done") {
                differences.push("pr");
            }
        }
        if let Some(f) = flow {
            let finished = matches!(stage, Stage::Merged | Stage::Completed | Stage::Cancelled);
            let last_run = facts.iter().rev().find_map(|fact| match fact {
                Fact::Run { kind, result, .. } => Some((*kind, *result)),
                _ => None,
            });
            let merged = matches!(last_run, Some((domain::Kind::Merge, domain::ResultOf::Passed)));
            let behind =
                matches!(last_run, Some((domain::Kind::DraftCi | domain::Kind::Gate | domain::Kind::Verify, _)));
            let ahead = current == Some(Kind::Merge)
                && !matches!(
                    stage,
                    Stage::Permission
                        | Stage::Ready
                        | Stage::MergePending
                        | Stage::Merged
                        | Stage::Stopped
                        | Stage::Fix
                );
            if (f.active() && (ahead || (finished && behind)))
                || (merged && stage != Stage::Merged && plan.is_none_or(|p| p.more != Some(true)))
                || (matches!(f.status, FlowStatus::Done { .. }) && !finished && open.is_some())
                || (f.pr.is_some()
                    && open.is_some()
                    && f.pr.as_deref() != url
                    && !self.plans.iter().any(|p| p.url == f.pr))
            {
                differences.push("workflow");
            }
        }
        let row = Row {
            id,
            tasks: &self.tasks,
            ticket_state,
            steps,
            plans: self.plans.iter().map(|p| (p.n, p.state, p.url.as_deref())).collect(),
            last_step: flow.and_then(|f| f.runs.last()).map(|r| (r.step.as_str(), r.result)),
            at: flow.map(|f| f.at.as_str()),
            differences,
        };
        Show {
            plan_scope: "一度に進める PR の予定は1つです。未決のうち作成済みを優先し、同じ条件なら先に立てた予定を見ます。",
            row,
            facts,
            operations: domain::operations(stage),
        }
    }
}

pub fn show(data: &Path, id: &str, json: bool) -> Result<()> {
    let records = infra::read(data)?;
    let all = records.changes();
    let found: Vec<_> =
        all.iter().filter(|(key, c)| **key == id || c.tasks.contains(&id)).map(|(key, c)| c.inspect(key)).collect();
    anyhow::ensure!(!found.is_empty(), "チケットかタスク {id} が見つからない");
    if json {
        println!("{}", serde_json::to_string(&found)?);
    } else {
        for s in found {
            println!(
                "{}  出来事だけ {:?}  現在 {:?}（{}）",
                crate::visible_line(s.row.id),
                s.row.steps.stage_by_events,
                s.row.steps.stage,
                s.row.steps.stage.reason()
            );
            println!("{}", s.plan_scope);
            for fact in s.facts {
                println!("  {}", crate::visible_line(&describe(fact)));
            }
            println!("できる操作  {}", s.operations.allowed.first().copied().map(action).unwrap_or("なし"));
            let blocked: Vec<_> = s.operations.blocked.iter().map(|(op, _)| action(*op)).collect();
            println!("できない操作 {}（{}）", blocked.join("・"), s.row.steps.stage.reason());
        }
    }
    Ok(())
}

pub fn check(data: &Path, json: bool) -> Result<()> {
    let records = infra::read(data)?;
    let all = records.changes();
    let changes: Vec<_> = all.iter().map(|(id, c)| c.inspect(id).row).collect();
    let report = Check::collect(changes, &records.unreadable);
    if json {
        println!("{}", serde_json::to_string(&report)?);
    } else {
        println!("読めなかったタスク {} 件  {}", report.unreadable_tasks.count, report.unreadable_tasks.ids.join("、"));
        println!("種類  件数  例（最大3件）");
        for (kind, group) in report.by_kind {
            let examples = group.ids.iter().take(3).copied().collect::<Vec<_>>().join("、");
            let label = if group.mismatch { "食い違い" } else { "参考" };
            println!("{kind}  {}  {}  [{label}] {}", group.count, crate::visible_line(&examples), group.description);
        }
        println!("全部で {} 件、食い違い {} 件（重複を除く）", report.total, report.mismatches);
    }
    Ok(())
}

fn action(a: domain::Action) -> &'static str {
    use domain::Action::*;
    match a {
        Select => "着手を許可",
        Assign => "タスクリードに渡す",
        Plan => "次の PR を計画",
        OpenPr => "PR を提出",
        CheckCi => "CI を確認",
        Fix => "修正",
        Judge => "指摘の採否を判断",
        Verify => "動作確認",
        CheckGate => "マージ前の検査を行う",
        AskPermission => "マージ許可を求める",
        Merge => "マージ",
        Replace => "PR を置き換える",
        Resume => "再開",
    }
}

fn describe(fact: Fact<'_>) -> String {
    use Fact::*;
    match fact {
        Requested { allowed } => if allowed { "依頼（着手可）" } else { "候補" }.into(),
        Assigned { task } => format!("タスクリード {task}"),
        CloudHanded => "クラウドへの依頼文を渡した".into(),
        CloudSent { thread, branch } => format!("クラウドに依頼  スレッド {thread}  ブランチ {branch}"),
        CloudBack { thread } => format!("クラウドから戻した  {}", thread.unwrap_or("")),
        Planned { n, .. } => format!("PR の予定 {n}"),
        Opened { url, head } => format!("PR 提出 {url}  {}", head.unwrap_or("head 不明")),
        Run { step, head, result, note, .. } => format!("{step}  {head}  {result:?}  {}", note.unwrap_or("")),
        Finding { summary, important, accepted, reason, .. } => {
            let severity = if important { "重い指摘" } else { "小さい指摘" };
            let decision = match accepted {
                None => "未判断",
                Some(true) => "採用",
                Some(false) => "却下",
            };
            format!("{severity}（{decision}）{summary}  {}", reason.unwrap_or(""))
        }
        Permitted { head } => format!("マージ許可 {head}"),
        MergePending { head } => format!("マージ依頼済み {head}"),
        Stopped => "ワークフロー停止".into(),
        More => "続きあり".into(),
        Closed => "PR を閉じた".into(),
        Merged => "マージ済み".into(),
        DoneWithoutPr => "PR を出さずに完了".into(),
        BeforeOpen => "再開後、まだ PR を結び直していない".into(),
        PlanCancelled => "PR の予定を取りやめ".into(),
    }
}

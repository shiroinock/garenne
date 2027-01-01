//! 変更の進み具合を、記録を書き換えずに調べる。
pub mod domain;
mod infra;

use crate::flow::FlowStatus;
use crate::task::PrState;
use crate::ticket::State;
use anyhow::Result;
use domain::{Fact, Kind, Stage};
use infra::Change;
use serde::Serialize;
use std::path::Path;

#[derive(Serialize)]
struct Row<'a> {
    id: &'a str,
    tasks: &'a [&'a str],
    stage: Stage,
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
    changes: Vec<Row<'a>>,
}

#[derive(Serialize)]
struct Show<'a> {
    #[serde(flatten)]
    row: Row<'a>,
    facts: Vec<Fact<'a>>,
    operations: domain::Operations,
}

impl<'a> Change<'a> {
    fn inspect(&'a self, id: &'a str) -> Show<'a> {
        let mut facts = Vec::new();
        let mut end = None;
        let mut since = 0;
        if let Some(t) = self.ticket {
            facts.push(Fact::Requested { allowed: t.allowed() });
            for m in &t.moves {
                end = None;
                match m.to {
                    State::Assigned => {
                        since = m.at_ms;
                        if let Some(a) = &m.assignee {
                            facts.push(Fact::Assigned { task: &a.task });
                        }
                    }
                    State::Candidate | State::Todo => {
                        since = m.at_ms;
                        facts.push(Fact::Requested { allowed: m.to == State::Todo });
                    }
                    State::Cancelled => end = Some(Fact::Cancelled),
                    State::Done => {
                        end =
                            Some(if m.by_pr.is_some() || !m.merged.is_empty() { Fact::Merged } else { Fact::Completed })
                    }
                }
            }
            if t.asked() {
                facts.push(Fact::Cloud);
            }
        } else {
            facts.push(Fact::Assigned { task: id });
        }

        // 未決の予定を先に見る。前の担当のマージで、戻した依頼を済みにしない。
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
        let current =
            flow.filter(|f| plan.is_none() || f.pr.as_deref() == url).and_then(|f| infra::flow_facts(f, &mut facts));
        if let Some(p) = plan {
            match p.state {
                PrState::Merged => {
                    facts.push(Fact::Merged);
                    if p.more == Some(true) {
                        facts.push(Fact::More);
                    }
                }
                PrState::Closed => facts.push(Fact::Closed),
                PrState::Cancelled | PrState::Superseded => facts.push(Fact::Cancelled),
                _ => {}
            }
        }
        if self.done {
            facts.push(Fact::Completed);
        }
        if let Some(last) = end {
            facts.push(last);
        }
        let stage = domain::stage(&facts);
        let ticket_state = self.ticket.map(|t| t.state);
        // 対応する記録がある場合だけ比較する。食い違いが複数あっても件数は変更ごとに数える。
        let mut differences = Vec::new();
        if let Some(state) = ticket_state {
            let fits = match state {
                State::Candidate => stage == Stage::Candidate,
                State::Todo => {
                    stage == Stage::Requested || (stage == Stage::Assigned && self.ticket.is_some_and(|t| t.asked()))
                }
                State::Assigned => !matches!(
                    stage,
                    Stage::Requested | Stage::Candidate | Stage::Completed | Stage::Cancelled | Stage::Merged
                ),
                State::Done => matches!(stage, Stage::Completed | Stage::Merged),
                State::Cancelled => stage == Stage::Cancelled,
            };
            if !fits {
                differences.push("ticket");
            }
        }
        if let Some(p) = plan {
            let fits = match p.state {
                PrState::NotCreated => stage == Stage::Planned,
                PrState::Open => !matches!(
                    stage,
                    Stage::Planned | Stage::Merged | Stage::Completed | Stage::Cancelled | Stage::Closed
                ),
                PrState::Merged => stage == Stage::Merged || p.more == Some(true),
                PrState::Closed => stage == Stage::Closed,
                PrState::Cancelled | PrState::Superseded => stage == Stage::Cancelled,
            };
            if !fits {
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
            stage,
            plans: self.plans.iter().map(|p| (p.n, p.state, p.url.as_deref())).collect(),
            last_step: flow.and_then(|f| f.runs.last()).map(|r| (r.step.as_str(), r.result)),
            at: flow.map(|f| f.at.as_str()),
            differences,
        };
        Show { row, facts, operations: domain::operations(stage) }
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
            println!("{}  現在 {:?}（{}）", crate::visible_line(s.row.id), s.row.stage, s.row.stage.reason());
            for fact in s.facts {
                println!("  {}", crate::visible_line(&describe(fact)));
            }
            println!("できる操作  {}", s.operations.allowed.first().copied().map(action).unwrap_or("なし"));
            let blocked: Vec<_> = s.operations.blocked.iter().map(|(op, _)| action(*op)).collect();
            println!("できない操作 {}（{}）", blocked.join("・"), s.row.stage.reason());
        }
    }
    Ok(())
}

pub fn check(data: &Path, json: bool) -> Result<()> {
    let records = infra::read(data)?;
    let all = records.changes();
    let changes: Vec<_> = all.iter().map(|(id, c)| c.inspect(id).row).collect();
    let mismatches = changes.iter().filter(|r| !r.differences.is_empty()).count();
    let report = Check { total: changes.len(), mismatches, changes };
    if json {
        println!("{}", serde_json::to_string(&report)?);
    } else {
        for r in report.changes {
            let plans = r.plans.iter().map(|(n, state, _)| format!("{n} {state:?}")).collect::<Vec<_>>();
            let last = r.last_step.map(|(step, result)| {
                format!("{step} {}", result.map_or_else(|| "実行中".into(), |v| format!("{v:?}")))
            });
            println!(
                "{}",
                crate::visible_line(&format!(
                    "{}  {:?}  チケット {}  PR [{}]  最後 {}  現在 {}  食い違い [{}]",
                    r.id,
                    r.stage,
                    r.ticket_state.map_or("なし", State::label),
                    plans.join("、"),
                    last.as_deref().unwrap_or("なし"),
                    r.at.unwrap_or("なし"),
                    r.differences.join("、")
                ))
            );
        }
        println!("全部で {} 件、食い違い {} 件", report.total, mismatches);
    }
    Ok(())
}

fn action(a: domain::Action) -> &'static str {
    use domain::Action::*;
    match a {
        Select => "着手を許可",
        Assign => "担当に渡す",
        Plan => "次の PR を計画",
        OpenPr => "PR を提出",
        CheckCi => "CI を確認",
        Fix => "修正",
        Judge => "指摘の採否を判断",
        Verify => "動作確認",
        CheckGate => "関門を確認",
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
        Assigned { task } => format!("担当 {task}"),
        Cloud => "クラウドに依頼".into(),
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
        Completed => "完了".into(),
        Cancelled => "取りやめ".into(),
    }
}

//! 画面に出す、1つの仕事の中身を集める。

use super::board::{Names, last_assignee, ticket_view};
use super::*;
use crate::page::{DecisionView, PrView, ReportView, TaskPage};
use crate::task::TaskRec;
use crate::ticket::State;

/// 出す報告の数と、本文の合計の上限(1行の JSON で返すので、大きくなりすぎないように)
const REPORTS: usize = 50;
const REPORT_BYTES: usize = 512 * 1024;

pub(super) async fn task_page(core: &Arc<Core>, id: String) -> Result<TaskPage> {
    let names = Names::load(core).await?;
    let t = names.tasks.get(&id).with_context(|| format!("タスクが無い: {id}"))?;
    let tickets = {
        let id = id.clone();
        with_tickets(core, move |ts| {
            let title = |id: String| ts.get(&id).map_or(id, |t| t.title.clone());
            let mut mine: Vec<_> = ts
                .all()
                .into_iter()
                .filter_map(|t| {
                    let given = t.moves.iter().rev().find(|m| m.assignee.is_some())?.at_ms;
                    // 渡せずに戻したものと、取りやめたものは入れない
                    (matches!(t.state, State::Assigned | State::Done) && last_assignee(t)?.task == id)
                        .then(|| (given, t.clone(), ts.waiting(t).into_iter().map(title).collect::<Vec<_>>()))
                })
                .collect();
            mine.sort_by_key(|(at, ..)| *at);
            Ok(mine)
        })
        .await?
    };
    let copied = tickets.iter().any(|(_, t, _)| last_assignee(t).is_some_and(|a| !a.added));
    let c = core.clone();
    let from = t.sessions.clone();
    let sent = tokio::task::spawn_blocking(move || c.lock().reports_by(&from)).await??;
    let sent: Vec<_> =
        sent.into_iter().filter(|n| names.task_at(&n.from, n.at_ms).is_some_and(|t| t.id == id)).collect();
    let cwds: std::collections::BTreeMap<String, String> = {
        let s = core.sessions.lock().unwrap_or_else(|e| e.into_inner());
        t.sessions.iter().filter_map(|id| Some((id.clone(), s.get(id)?.cwd.clone()))).collect()
    };
    let total = sent.len();
    let mut left = REPORT_BYTES;
    let mut reports = Vec::new();
    for n in sent.into_iter().take(REPORTS) {
        if n.body.len() > left && !reports.is_empty() {
            break;
        }
        left = left.saturating_sub(n.body.len());
        reports.push(ReportView {
            by: names.who_in(t, &n.from),
            cwd: cwds.get(&n.from).cloned(),
            body: n.body,
            at_ms: n.at_ms,
            ticket: n.ticket,
        });
    }
    Ok(TaskPage {
        id: t.id.clone(),
        title: t.title.clone(),
        body: t.body.clone().filter(|_| !copied),
        repo: t.repo.clone(),
        branch: t.branch.clone(),
        by: names.who(t.by.as_deref()),
        created_ms: t.created_ms,
        closed: t.closed,
        tickets: tickets.into_iter().map(|(_, t, waiting)| ticket_view(&names, t, waiting)).collect(),
        prs: t
            .prs
            .iter()
            .map(|p| PrView {
                n: p.n,
                title: p.title.clone(),
                state: p.state,
                url: p.url.clone(),
                ticket: p.ticket.clone(),
            })
            .collect(),
        runs: t.flow.as_ref().map(crate::page::runs).unwrap_or_default(),
        runs_ticket: t.flow.as_ref().and_then(|f| f.ticket.clone()),
        decisions: t.decisions.iter().map(|d| decision(&names, t, d)).collect(),
        more_reports: reports.len() < total,
        reports,
    })
}

fn decision(names: &Names, t: &TaskRec, d: &crate::task::Decision) -> DecisionView {
    DecisionView {
        id: d.id.clone(),
        title: d.title.clone(),
        body: d.body.clone(),
        by: names.who_in(t, &d.by),
        at_ms: d.at_ms,
    }
}

/// 記録にある成果物を、名前の付いた読むだけのファイルにして、場所を返す
pub(super) async fn task_file(core: &Arc<Core>, task: String, blob: String, name: Option<String>) -> Result<String> {
    let name = {
        let blob = blob.clone();
        with_tasks(core, move |t| {
            let t = t.get(&task).with_context(|| format!("タスクが無い: {task}"))?;
            t.flow
                .as_ref()
                .and_then(|f| crate::page::file_name(f, &blob, name.as_deref()))
                .context("この仕事の記録に無いファイル")
        })
        .await?
    };
    let data = core.data_dir.clone();
    let path = tokio::task::spawn_blocking(move || crate::blob::show(&data, &blob, &name)).await??;
    Ok(path.to_string_lossy().into_owned())
}

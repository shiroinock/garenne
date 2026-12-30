//! 画面に出す、チケットと routine の一覧。セッションの ID は、役と仕事の題に直す。

use super::*;
use crate::flow::FlowStatus;
use crate::page::PrView;
use crate::screen::{
    Board, BoardMark, LooseTask, MergedPr, MoveView, RoutineCard, RoutineRun, StepView, TaskRef, TicketView,
};
use crate::session::Role;
use crate::task::{PrState, TaskRec};
use crate::ticket::{Assignee, State, Ticket};
use std::collections::{BTreeMap, BTreeSet};

/// 終わったチケットとタスクを出す数
const CLOSED: usize = 30;

/// どの仕事にも属さないセッションの呼び名
pub(super) const OTHER: &str = "ほかのセッション";

pub(super) struct Names {
    pub(super) tasks: BTreeMap<String, TaskRec>,
    roles: BTreeMap<String, Role>,
    /// タスクごとの、受けたことのあるチケット
    given: BTreeMap<String, BTreeSet<String>>,
    /// タスクの短い呼び名(チケットの無いタスクは入れない)
    shorts: BTreeMap<String, String>,
    /// リードが何かするまで進まない PR
    stuck: BTreeSet<String>,
}

impl Names {
    pub(super) async fn load(core: &Arc<Core>) -> Result<Names> {
        let tasks = with_tasks(core, |t| Ok(t.all().map(|t| (t.id.clone(), t.clone())).collect())).await?;
        let (given, shorts) = with_tickets(core, |ts| {
            let mut given: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for t in ts.all() {
                for a in t.moves.iter().filter_map(|m| m.assignee.as_ref()) {
                    given.entry(a.task.clone()).or_default().insert(t.id.clone());
                }
            }
            Ok((given, ts.task_names()))
        })
        .await?;
        let sessions = core.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let roles = sessions.all().filter_map(|r| Some((r.id.clone(), r.role.or(r.last_role)?))).collect();
        let stuck = core.stuck_prs.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Ok(Names { tasks, roles, given, shorts, stuck })
    }

    /// `who` の返した呼び名 `text` が、タスク `task` の名前を言っているか
    pub(super) fn says(&self, text: &str, task: &str) -> bool {
        self.tasks.get(task).is_some_and(|t| text.contains(&format!("「{}」", self.name(t))))
    }

    /// タスクの呼び名(短い名前。無ければ題)
    fn name<'a>(&'a self, t: &'a TaskRec) -> &'a str {
        self.shorts.get(&t.id).unwrap_or(&t.title)
    }

    pub(super) fn who(&self, by: Option<&str>) -> String {
        let Some(id) = by else { return "人".into() };
        if id == crate::TASK_SENDER {
            return "本体".into();
        }
        let role = self.roles.get(id);
        if role == Some(&Role::Desk) {
            return "メインエージェント".into();
        }
        let led = self.tasks.values().filter(|t| !t.closed && t.lead.as_deref() == Some(id));
        let led: Vec<_> = led.map(|t| format!("「{}」", self.name(t))).collect();
        if led.len() > 1 {
            return format!("{}のタスクリード", led.concat());
        }
        let mine = self.tasks.values().filter(|t| t.sessions.iter().any(|s| s == id));
        match (mine.max_by_key(|t| (!t.closed, t.created_ms)), role) {
            (Some(t), _) if t.lead.as_deref() == Some(id) => format!("「{}」のタスクリード", self.name(t)),
            (Some(t), Some(Role::Implement)) => format!("「{}」の実装", self.name(t)),
            (Some(t), Some(Role::Review)) => format!("「{}」のレビュー", self.name(t)),
            (Some(t), _) => format!("「{}」の中のセッション", self.name(t)),
            (None, _) => OTHER.into(),
        }
    }

    /// 仕事 `t` の中の人に見せる呼び名(題は、もう画面に出ているので付けない)
    pub(super) fn who_in(&self, t: &TaskRec, id: &str) -> String {
        if t.lead.as_deref() == Some(id) {
            return "タスクリード".into();
        }
        match self.roles.get(id) {
            Some(Role::Implement) if t.sessions.iter().any(|s| s == id) => "実装".into(),
            Some(Role::Review) if t.sessions.iter().any(|s| s == id) => "レビュー".into(),
            _ if t.sessions.iter().any(|s| s == id) => "この仕事のセッション".into(),
            _ => self.who((id != "human").then_some(id)),
        }
    }

    /// そのセッションが、その時刻にしていた仕事(続きの仕事を受けたセッションは、あとの仕事にも入っているので)
    pub(super) fn task_at(&self, session: &str, at_ms: u64) -> Option<&TaskRec> {
        let mine = self.tasks.values().filter(|t| t.created_ms <= at_ms && t.sessions.iter().any(|s| s == session));
        mine.max_by_key(|t| t.created_ms)
    }

    /// いちばん後に渡した先
    fn last_task(&self, t: &Ticket) -> Option<&TaskRec> {
        self.tasks.get(&last_assignee(t)?.task)
    }

    /// そのチケットのために立てたタスクでマージした PR。分からなければ無し
    fn merged(&self, t: &Ticket) -> Option<Vec<MergedPr>> {
        if !matches!(t.state, State::Assigned | State::Done) || last_assignee(t).is_some_and(|a| a.added) {
            return None;
        }
        if let Some(url) = finished_by(t) {
            let title = url.trim_start_matches("https://github.com/").replacen("/pull/", "#", 1);
            return Some(vec![MergedPr { title, url: Some(url.into()) }]);
        }
        let prs = self.last_task(t).map_or(&[][..], |t| &t.prs);
        let merged = prs.iter().filter(|p| p.state == PrState::Merged);
        Some(merged.map(|p| MergedPr { title: p.title.clone(), url: p.url.clone() }).collect())
    }
}

/// いちばん後に渡した先。渡さないうちに、ほかの仕事の PR を根拠に済みにしたものは、前に渡したことがあっても無し
pub(super) fn last_assignee(t: &Ticket) -> Option<&Assignee> {
    if finished_by(t).is_some() {
        return None;
    }
    t.moves.iter().rev().find_map(|m| m.assignee.as_ref())
}

/// 済みにした根拠の、ほかの仕事の PR
fn finished_by(t: &Ticket) -> Option<&str> {
    let last = t.moves.last().filter(|_| t.state == State::Done)?;
    last.by_pr.as_ref().map(|p| p.url.as_str())
}

fn moved_ms(t: &Ticket) -> u64 {
    t.moves.last().map_or(t.created_ms, |m| m.at_ms)
}

/// routine の一覧を読めないわけを出すカード。チケットの一覧まで出なくならないように、routine の側にだけ出す
fn unread_routines(e: &anyhow::Error) -> RoutineCard {
    RoutineCard {
        name: "routines".into(),
        on: false,
        config: None,
        when: None,
        condition: None,
        error: Some(format!("{e:#}")),
        next_ms: None,
        off_why: None,
        last: None,
        skipped: None,
    }
}

/// 進めている(か、最後まで済んだ)ワークフローの工程の並び。やめたものなら無し
fn steps<'a>(mut flows: impl DoubleEndedIterator<Item = &'a crate::flow::Flow>) -> Vec<StepView> {
    let last = flows.next_back().filter(|f| !matches!(f.status, FlowStatus::Stopped));
    last.map(crate::screen::steps).unwrap_or_default()
}

pub(super) fn ticket_view(names: &Names, t: Ticket, waiting: Vec<String>) -> TicketView {
    let task = names.last_task(&t).filter(|_| matches!(t.state, State::Assigned | State::Done));
    let sole = task.is_some_and(|task| names.given.get(&task.id).is_some_and(|g| g.len() == 1));
    // 書いてないものは、ほかのチケットを受けていないタスクのときだけ、このチケットのものとする(推し量らない)
    let mine = |of: &Option<String>| of.as_ref().map_or(sole, |of| *of == t.id);
    let busy = task.filter(|_| t.state == State::Assigned);
    let mut prs: Vec<_> = busy.iter().flat_map(|k| &k.prs).filter(|p| p.is_for(&t.id) || mine(&p.ticket)).collect();
    // 置き換えた先は、元の予定のところに入れる
    prs.sort_by_key(|p| busy.map(|k| (k.place(p), p.n)));
    let moves = t.moves.iter().map(|m| MoveView {
        state: m.to,
        by: names.who(m.by.as_deref()),
        to: m.assignee.as_ref().and_then(|a| names.tasks.get(&a.task)).map(|t| t.title.clone()),
        why: m.why.clone(),
        said: m.said.clone(),
        at_ms: m.at_ms,
    });
    TicketView {
        sole,
        merge_wait: {
            // 書いてない PR は、渡したあとに足したものだけを見る(済みの決め方と同じ)
            let given =
                t.moves.iter().find(|m| m.assignee.as_ref().is_some_and(|a| busy.is_some_and(|k| k.id == a.task)));
            let since = given.map_or(0, |m| m.at_ms);
            let own: Vec<_> = prs.iter().copied().filter(|p| p.ticket.is_some() || p.planned_ms >= since).collect();
            let stuck = |p: &&crate::task::PlannedPr| p.url.as_ref().is_some_and(|u| names.stuck.contains(u));
            crate::ticket::only_merges_left(&own) && !own.iter().any(stuck)
        },
        prs: prs.into_iter().map(PrView::of).collect(),
        steps: busy.map(|k| steps(k.flows().filter(|f| mine(&f.ticket)))).unwrap_or_default(),
        moves: moves.collect(),
        by: match &t.routine {
            Some(r) => format!("routine {r}"),
            None => names.who(t.by.as_deref()),
        },
        said: t.said.clone(),
        task: task.map(|t| t.id.clone()),
        task_title: task.map(|t| t.title.clone()),
        waiting: if t.state.closed() { Vec::new() } else { waiting },
        created_ms: t.created_ms,
        moved_ms: moved_ms(&t),
        id: t.id,
        title: t.title,
        short: t.short,
        body: t.body,
        repo: t.repo,
        priority: t.priority,
        state: t.state,
    }
}

pub(super) async fn board(core: &Arc<Core>) -> Result<Board> {
    let names = Names::load(core).await?;
    let (all, ranks): (Vec<(Ticket, Vec<String>)>, BTreeMap<String, _>) = with_tickets(core, |ts| {
        let title = |id: String| ts.get(&id).map_or(id, |t| t.title.clone());
        let ranks = ts.all().into_iter().map(|t| (t.id.clone(), ts.rank(t))).collect();
        let all = ts.all().into_iter().map(|t| (t.clone(), ts.waiting(t).into_iter().map(title).collect()));
        Ok((all.collect(), ranks))
    })
    .await?;

    let (views, unread) = match routine_views(core).await {
        Ok(v) => (v, None),
        Err(e) => (Vec::new(), Some(unread_routines(&e))),
    };
    let routines = views.into_iter().map(|r| {
        let last = r.last.and_then(|l| all.iter().find(|(t, _)| t.id == l.id)).map(|(t, _)| RoutineRun {
            at_ms: t.created_ms,
            state: t.state,
            moved_ms: moved_ms(t),
            merged: names.merged(t),
        });
        RoutineCard {
            when: r.config.as_ref().map(|c| c.when.label()),
            condition: r.config.as_ref().and_then(|c| c.spare.as_ref()).map(|s| s.label()),
            name: r.name,
            on: r.on,
            config: r.config,
            error: r.error,
            next_ms: r.next_ms,
            off_why: r.off_why,
            last,
            skipped: r.skipped,
        }
    });
    let routines: Vec<_> = routines.chain(unread).collect();

    // 最近使ったものから
    let mut used: BTreeMap<&str, u64> = BTreeMap::new();
    let by_ticket = all.iter().map(|(t, _)| (t.repo.as_str(), t.created_ms));
    for (repo, at) in by_ticket.chain(names.tasks.values().map(|t| (t.repo.as_str(), t.created_ms))) {
        let last = used.entry(repo).or_default();
        *last = at.max(*last);
    }
    let mut repos: Vec<_> = used.into_iter().collect();
    repos.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    let repos = repos.into_iter().map(|(r, _)| r.to_string()).collect();

    let mut past: Vec<_> = names.tasks.values().filter(|t| t.closed).collect();
    past.sort_by_key(|t| std::cmp::Reverse(t.created_ms));
    let past = past.into_iter().take(CLOSED).map(|t| TaskRef { id: t.id.clone(), title: t.title.clone() }).collect();

    // 開いているタスクが、チケットの札で見えているか:いま受けているチケットがあるか、受けたものを全部済ませた。
    // どちらでもなければ(TODO に戻した・ほかに渡した・取りやめた)、自分の札で出す
    let with = |state: State| -> BTreeSet<(&str, &str)> {
        let of = all.iter().filter(|(t, _)| t.state == state);
        of.filter_map(|(t, _)| Some((last_assignee(t)?.task.as_str(), t.id.as_str()))).collect()
    };
    let (busy, finished) = (with(State::Assigned), with(State::Done));
    let held = |task: &str| {
        busy.iter().any(|(t, _)| *t == task)
            || names.given.get(task).is_some_and(|g| g.iter().all(|id| finished.contains(&(task, id.as_str()))))
    };
    let mut loose: Vec<_> = names
        .tasks
        .values()
        // 立てられなかったものと、何も届けずに終わったものは出さない
        .filter(|t| !t.closed || t.done || t.prs.iter().any(|p| p.state == PrState::Merged))
        .filter(|t| if t.closed { !names.given.contains_key(&t.id) } else { !held(&t.id) })
        .map(|t| LooseTask {
            id: t.id.clone(),
            title: t.title.clone(),
            closed: t.closed,
            moved_ms: t.closed_ms.unwrap_or(t.created_ms),
            prs: t.prs.iter().filter(|_| !t.closed).map(PrView::of).collect(),
            steps: if t.closed { Vec::new() } else { steps(t.flows()) },
        })
        .collect();
    loose.sort_by_key(|t| (t.closed, std::cmp::Reverse(t.moved_ms)));
    loose.truncate(loose.iter().filter(|t| !t.closed).count() + CLOSED);

    let (mut closed, mut open): (Vec<_>, Vec<_>) = all.into_iter().partition(|(t, _)| t.state.closed());
    open.sort_by_key(|(t, _)| ranks.get(&t.id).copied());
    closed.sort_by_key(|(t, _)| std::cmp::Reverse(moved_ms(t)));
    closed.truncate(CLOSED);
    let view = |(t, waiting)| ticket_view(&names, t, waiting);
    let tickets = open.into_iter().chain(closed).map(view).collect();
    Ok(Board { tickets, routines, closed_tasks: past, repos, loose })
}

/// 一覧に添える印。中身が同じなら同じになる
pub(super) async fn board_mark(core: &Arc<Core>) -> Result<BoardMark> {
    let b = board(core).await?;
    let candidates = b.tickets.iter().filter(|t| t.state == State::Candidate).count() as u32;
    Ok(BoardMark { candidates, stamp: crate::screen::stamp(&b) })
}

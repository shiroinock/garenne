//! リードが手を止めているあいだ、何を待っているかを見て残す(記録は `crate::waits`)。

use super::*;
use crate::flow::FlowStatus;
use crate::routine::now;
use crate::task::{PrState, TaskRec};
use crate::waits::{Event, KEEP_MS, Next, On};
use std::collections::{BTreeSet, HashMap};

/// 待ちを見る間(`GARENNE_WAITS_POLL_MS`。0 なら見ない)
pub(super) fn waits_poll_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_WAITS_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// PR の CI の様子
#[derive(Clone, Copy, PartialEq)]
enum Ci {
    Running,
    Passed,
    Failed,
}

/// PR の URL ごとの、聞いた時刻・head・CI の様子
type Cis = HashMap<String, (tokio::time::Instant, String, Ci)>;

/// タスクごとの、最後に書いた時刻と、そのとき待っていたもの・渡せたチケット
type Kept = HashMap<String, (u64, BTreeSet<On>, Option<Next>)>;

pub(super) async fn watch_waits(core: Arc<Core>, every: Duration) {
    let (mut cis, mut kept) = (Cis::new(), Kept::new());
    loop {
        tokio::time::sleep(every).await;
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Err(e) = look(&core, every, &mut cis, &mut kept).await {
            eprintln!("garenne: リードの待ちを見られない: {e:#}");
        }
    }
}

async fn look(core: &Arc<Core>, every: Duration, cis: &mut Cis, kept: &mut Kept) -> Result<()> {
    let tasks = open_tasks(core).await?;
    let asks = asks(core).await?.0;
    let (queued, running) = with_queue(core, |q| q.tasks()).await?;
    let ready = with_tickets(core, |t| Ok(t.ready().iter().map(|t| t.repo.clone()).collect::<Vec<_>>())).await?;
    let urls: BTreeSet<&String> = tasks.iter().flat_map(|t| &t.prs).filter_map(|p| p.url.as_ref()).collect();
    cis.retain(|u, _| urls.contains(u));
    for t in &tasks {
        let ci = look_prs(core, every, cis, t).await;
        let mut on = BTreeSet::new();
        if let Some(lead) = contact_lead(core, t).await
            && !task_working(core, t).await
        {
            on.extend(queued.contains(&t.id).then_some(On::Queue));
            on.extend(running.contains(&t.id).then_some(On::Check));
            on.extend(flow_wait(t));
            on.extend(ci.contains(&Ci::Running).then_some(On::Ci));
            on.extend(ci.contains(&Ci::Passed).then_some(On::Merge));
            let mine = |a: &crate::ask::Ask| {
                a.task.as_ref() == Some(&t.id) || a.from.as_ref().is_some_and(|f| t.sessions.contains(f))
            };
            // 許しを待って止まっているものは、質問の一覧に出ない
            if asks.iter().any(|a| mine(a) && a.for_human()) || session_busy(core, &lead).await {
                on.insert(On::Human);
            }
            on.extend(waits_for_desk(core, &lead).await.then_some(On::Desk));
            if on.is_empty() {
                on.insert(On::Nothing);
            }
        }
        let next = match ready.contains(&t.repo) {
            _ if on.is_empty() || ready.is_empty() => None,
            true => Some(Next::Here),
            false => Some(Next::Elsewhere),
        };
        keep(core, kept, &t.id, on, next).await;
    }
    let gone: Vec<String> = kept.keys().filter(|id| !tasks.iter().any(|t| &t.id == *id)).cloned().collect();
    for id in gone {
        keep(core, kept, &id, BTreeSet::new(), None).await;
        kept.remove(&id);
    }
    Ok(())
}

/// ワークフローの段を待っているか
fn flow_wait(t: &TaskRec) -> Option<On> {
    let f = t.flow.as_ref().filter(|f| f.active())?;
    match &f.status {
        FlowStatus::Ready | FlowStatus::Running { .. } if f.gating() => Some(On::Ci),
        // エージェントの段は、リードか、任せた相手の番
        FlowStatus::Running { .. } if !f.agent_step() => Some(On::Check),
        _ => None,
    }
}

/// 開いている PR の CI の様子。聞いたばかりなら、覚えているものを使う。聞けなかったものは入れない
async fn look_prs(core: &Arc<Core>, every: Duration, cis: &mut Cis, t: &TaskRec) -> Vec<Ci> {
    let mut out = Vec::new();
    for p in t.prs.iter().filter(|p| p.state == PrState::Open) {
        let Some(url) = p.url.clone() else { continue };
        if let Some((at, _, ci)) = cis.get(&url)
            && at.elapsed() < every * 3
        {
            out.push(*ci);
            continue;
        }
        let (dir, u) = (PathBuf::from(&t.worktree), url.clone());
        let seen = tokio::task::spawn_blocking(move || crate::github::see(&dir, &crate::github::origin(&dir)?, &u));
        // 聞けないわけは、PR の見張りが残す
        let Ok(Ok(seen)) = seen.await else { continue };
        // もうマージされたか閉じたものは、見張りが次に気付く
        if seen.state != PrState::Open {
            continue;
        }
        let ci = if seen.checks.iter().any(|c| c.ok == Some(false)) {
            Ci::Failed
        } else if seen.running > 0 || seen.checks.is_empty() || seen.checks.iter().any(|c| c.ok.is_none()) {
            Ci::Running
        } else {
            Ci::Passed
        };
        out.push(ci);
        let old = cis.insert(url, (tokio::time::Instant::now(), seen.head.clone(), ci));
        if ci == Ci::Passed && old.is_none_or(|(_, head, was)| (head, was) != (seen.head.clone(), ci)) {
            save(core, Event::Ready { task: t.id.clone(), n: p.n, head: seen.head }).await;
        }
    }
    out
}

/// 窓口に聞いて、まだ何も返ってきていないか
async fn waits_for_desk(core: &Arc<Core>, lead: &str) -> bool {
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return false };
    let (c, lead) = (core.clone(), lead.to_string());
    let look = move || -> Result<bool> {
        let mut s = c.lock();
        let mut last = |to: &str, from: &str, question: bool| -> Result<Option<u64>> {
            let all = s.recent(to, 200, usize::MAX)?;
            let hit =
                |n: &crate::proto::Notice| n.from == from && (!question || n.kind == crate::proto::Kind::Question);
            Ok(all.iter().find(|(n, _)| hit(n)).map(|(n, _)| n.at_ms))
        };
        let asked = last(&desk, &lead, true)?;
        Ok(asked.is_some() && asked > last(&lead, &desk, false)?)
    };
    matches!(tokio::task::spawn_blocking(look).await, Ok(Ok(true)))
}

/// 変わったか、続いていて間が空いたら書く
async fn keep(core: &Arc<Core>, kept: &mut Kept, id: &str, on: BTreeSet<On>, next: Option<Next>) {
    let now = now();
    let same = match kept.get(id) {
        Some((at, was, had)) => (was, had) == (&on, &next) && (on.is_empty() || now.saturating_sub(*at) < KEEP_MS),
        None => on.is_empty(),
    };
    if !same {
        kept.insert(id.into(), (now, on.clone(), next));
        save(core, Event::Waiting { task: id.into(), on, next }).await;
    }
}

async fn save(core: &Arc<Core>, ev: Event) {
    let dir = core.data_dir.clone();
    let done = tokio::task::spawn_blocking(move || crate::waits::record(&dir, now(), ev)).await;
    if let Err(e) = done.map_err(Into::into).flatten() {
        eprintln!("garenne: リードの待ちを記録できない: {e:#}");
    }
}

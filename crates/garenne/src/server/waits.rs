//! リードが手を止めているあいだ、何を待っているかを見て残す(記録は `crate::waits`)。

use super::*;
use crate::flow::FlowStatus;
use crate::routine::now;
use crate::task::{PrState, TaskRec};
use crate::waits::{Event, KEEP_MS, MAX_POLL_MS, Next, On};
use std::collections::{BTreeSet, HashMap};

/// 待ちを見る間(`GARENNE_WAITS_POLL_MS`。0 なら見ない)
pub(super) fn waits_poll_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_WAITS_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// 窓口に聞いてから、これより長くは、答えを待っているとみなさない(人が端末で直に答えると、答えが記録に残らないので)
const DESK_MS: u64 = 2 * 60 * 60_000;

/// 開いている PR の様子
#[derive(Clone, Copy, PartialEq)]
enum Pr {
    /// CI を待っている
    Ci,
    /// マージできる
    Ready,
    /// リードが何かするまで進まない(CI が落ちた・下書き・ぶつかっている)
    Stuck,
}

/// PR の URL ごとの、聞いた時刻・head・様子
type Prs = HashMap<String, (tokio::time::Instant, String, Pr)>;

/// タスクごとの、最後に書いた時刻と、そのとき待っていたもの・渡せたチケット
type Kept = HashMap<String, (u64, BTreeSet<On>, Option<Next>)>;

pub(super) async fn watch_waits(core: Arc<Core>, every: Duration) {
    let every = every.min(Duration::from_millis(MAX_POLL_MS));
    let dir = core.data_dir.clone();
    // 前の本体が書いた待ちが終わっていれば、終わったと書けるように
    let mut kept = match tokio::task::spawn_blocking(move || crate::waits::last(&dir)).await {
        Ok(Ok(k)) => k,
        Ok(Err(e)) => {
            eprintln!("garenne: リードの待ちの記録を読めないので、残さない: {e:#}");
            return;
        }
        Err(_) => return,
    };
    let mut prs = Prs::new();
    loop {
        tokio::time::sleep(every).await;
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Err(e) = look(&core, every, &mut prs, &mut kept).await {
            eprintln!("garenne: リードの待ちを見られない: {e:#}");
        }
    }
}

async fn look(core: &Arc<Core>, every: Duration, prs: &mut Prs, kept: &mut Kept) -> Result<()> {
    // GitHub の答えは遅いことがあるので、先に全部聞いてから、ほかの様子を見る
    look_prs(core, every, prs).await?;
    let tasks = open_tasks(core).await?;
    let asks = asks(core).await?.0;
    let ready = with_tickets(core, |t| Ok(t.ready().iter().map(|t| t.repo.clone()).collect::<Vec<_>>())).await?;
    let (queued, running) = with_queue(core, |q| q.tasks()).await?;
    for t in &tasks {
        let mut on = BTreeSet::new();
        if let Some(lead) = contact_lead(core, t).await
            && !task_working(core, t).await
        {
            let open: Vec<_> =
                t.prs.iter().filter(|p| p.state == PrState::Open).filter_map(|p| p.url.as_ref()).collect();
            let seen: Vec<Pr> = open.iter().filter_map(|u| prs.get(*u)).map(|(.., p)| *p).collect();
            let has = |p| seen.contains(&p);
            on.extend(queued.contains(&t.id).then_some(On::Queue));
            on.extend(running.contains(&t.id).then_some(On::Check));
            on.extend(has(Pr::Ci).then_some(On::Ci));
            on.extend(has(Pr::Ready).then_some(On::Merge));
            match flow_wait(t) {
                // 段は、順番を待っているあいだも、動いていることになっている
                Some(On::Check) if queued.contains(&t.id) => {}
                // 関門は、CI のほかのもの(承認など)も待つ。PR の様子が分かっていれば、そちらを使う
                Some(On::Ci) if !seen.is_empty() => {}
                w => on.extend(w),
            }
            let mine = |a: &crate::ask::Ask| {
                a.task.as_ref() == Some(&t.id) || a.from.as_ref().is_some_and(|f| t.sessions.contains(f))
            };
            // 許しを待って止まっているものは、質問の一覧に出ない
            if asks.iter().any(|a| mine(a) && a.for_human()) || !session_not_in(core, &lead, &["blocked"]).await {
                on.insert(On::Human);
            }
            on.extend(waits_for_desk(core, &lead).await.then_some(On::Desk));
            if on.is_empty() {
                // まだ1度も GitHub に聞けていない PR があれば、何を待っているか分からないので、書かない
                if seen.len() < open.len() {
                    continue;
                }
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
        kept.retain(|k, (_, on, _)| k != &id || !on.is_empty());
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

/// 開いている PR の様子を聞く。聞いたばかりのものは聞き直さず、聞けなかったものは前の様子のままにする
async fn look_prs(core: &Arc<Core>, every: Duration, prs: &mut Prs) -> Result<()> {
    // タスク・worktree・予定の番号・URL
    let mut open: Vec<(String, PathBuf, u32, String)> = Vec::new();
    for t in open_tasks(core).await? {
        for p in t.prs.iter().filter(|p| p.state == PrState::Open) {
            open.extend(p.url.clone().map(|u| (t.id.clone(), PathBuf::from(&t.worktree), p.n, u)));
        }
    }
    prs.retain(|u, _| open.iter().any(|(.., url)| url == u));
    for (task, dir, n, url) in open {
        if prs.get(&url).is_some_and(|(at, ..)| at.elapsed() < every * 3) {
            continue;
        }
        let u = url.clone();
        let seen = tokio::task::spawn_blocking(move || crate::github::see(&dir, &crate::github::origin(&dir)?, &u));
        // 聞けないわけは、PR の見張りが残す
        let Ok(Ok(seen)) = seen.await else { continue };
        // もうマージされたか閉じたものは、見張りが次に気付く
        if seen.state != PrState::Open {
            continue;
        }
        let now = match crate::gate::ci_passed(&seen) {
            Some(false) => Pr::Stuck,
            _ if seen.draft || seen.mergeable == "CONFLICTING" => Pr::Stuck,
            Some(true) => Pr::Ready,
            None => Pr::Ci,
        };
        let known = prs.get(&url).is_some_and(|(_, head, was)| (head, *was) == (&seen.head, now));
        let ev = Event::Ready { task, n, head: seen.head.clone() };
        // 書けなければ、次に見たときに書き直す
        if now == Pr::Ready && !known && !save(core, ev).await {
            continue;
        }
        prs.insert(url, (tokio::time::Instant::now(), seen.head, now));
    }
    Ok(())
}

/// 窓口に聞いて、まだ何も返ってきていないか。窓口か人から知らせが届いたら、返ってきたとみなす
async fn waits_for_desk(core: &Arc<Core>, lead: &str) -> bool {
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return false };
    let (c, lead) = (core.clone(), lead.to_string());
    let look = move || -> Result<bool> {
        let mut s = c.lock();
        let asked = s.recent(&desk, 200, usize::MAX)?;
        let asked = asked.iter().find(|(n, _)| n.from == lead && n.kind == crate::proto::Kind::Question);
        let Some(at) = asked.map(|(n, _)| n.at_ms).filter(|at| now().saturating_sub(*at) < DESK_MS) else {
            return Ok(false);
        };
        let back = s.recent(&lead, 200, usize::MAX)?;
        Ok(!back.iter().any(|(n, _)| (n.from == desk || n.from == "human") && n.at_ms >= at))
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
    // 書けなければ、次に見たときに書き直す
    if !same && save(core, Event::Waiting { task: id.into(), on: on.clone(), next }).await {
        kept.insert(id.into(), (now, on, next));
    }
}

async fn save(core: &Arc<Core>, ev: Event) -> bool {
    let dir = core.data_dir.clone();
    let done = tokio::task::spawn_blocking(move || crate::waits::record(&dir, now(), ev)).await;
    done.map_err(Into::into).flatten().inspect_err(|e| eprintln!("garenne: リードの待ちを記録できない: {e:#}")).is_ok()
}

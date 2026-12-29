//! 空き具合を見て、新しいリードを始めてよいかを答える(決め方は `crate::room`)。空きができたら、窓口を起こす。

use super::*;
use crate::room::{Event, Kind, Lack, Look, Numbers, Settings};
use crate::routine::now;
use crate::session::Agent;

/// 決まった間ごとに数字を残す長さ
const KEEP: u64 = 10 * 60_000;

/// 空き具合を見る間(`GARENNE_ROOM_POLL_MS`。0 なら見続けない)
pub(super) fn room_poll_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_ROOM_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// いまの空き具合。`agent` は、始めるリードのエージェント
pub(super) async fn look_room(core: &Arc<Core>, agent: Agent) -> Result<Look> {
    let settings = Settings::load()?;
    let (busy, idle, prs) = lead_counts(core).await?;
    let asks = asks(core).await?.0.iter().filter(|a| a.for_human()).count();
    let last = with_tasks(core, |t| Ok(t.all().map(|t| t.created_ms).max())).await?;
    let (heavy_running, heavy_waiting) = with_queue(core, |q| q.heavy()).await?;
    let mut n = Numbers {
        heavy_running,
        heavy_waiting,
        busy,
        idle,
        asks,
        prs,
        since_ms: last.map(|at| now().saturating_sub(at)),
        ..Default::default()
    };
    let mut unknown = Vec::new();
    match tokio::task::spawn_blocking(crate::room::mac).await? {
        Ok(m) => n.mac = Some(m),
        Err(e) => unknown.push(Lack { kind: Kind::Unknown, text: format!("Mac の様子を取れない({e:#})") }),
    }
    let usage = core.usage.lock().unwrap_or_else(|e| e.into_inner()).all();
    let usage = usage_poll_interval().map(|_| &usage[..]);
    unknown.extend(crate::room::usage_into(&mut n, agent, usage, now()));
    let mut lacks = crate::room::judge(&settings, &n);
    lacks.extend(unknown);
    Ok(Look { numbers: n, lacks })
}

/// 始める直前に見る。枠の数字が古ければ、聞き直す(Mac が起きた直後に、古い数字のせいで見送らないように)
pub(super) async fn look_to_start(core: &Arc<Core>, agent: Agent) -> Result<Look> {
    let look = look_room(core, agent).await?;
    if look.numbers.week.is_none() && usage_poll_interval().is_some() {
        ask_usage(core, agent).await;
        return look_room(core, agent).await;
    }
    Ok(look)
}

/// 作業中のリードと、待っているだけのリード、待っているだけのタスクの開いた PR の数
async fn lead_counts(core: &Arc<Core>) -> Result<(u32, u32, usize)> {
    let (mut busy, mut idle, mut prs) = (0, 0, 0);
    for t in open_tasks(core).await? {
        let running = contact_lead(core, &t).await.is_some();
        if running && task_busy(core, &t).await {
            busy += 1;
            continue;
        }
        idle += running as u32;
        prs += t.prs.iter().filter(|p| p.state == crate::task::PrState::Open).count();
    }
    Ok((busy, idle, prs))
}

/// 記録に残す。残せなくても、頼みは続ける
pub(super) async fn keep_look(core: &Arc<Core>, ev: Event, look: Look) {
    let dir = core.data_dir.clone();
    let done = tokio::task::spawn_blocking(move || crate::room::record(&dir, now(), ev, look)).await;
    if let Err(e) = done.map_err(Into::into).flatten() {
        eprintln!("garenne: 空き具合を記録できない: {e:#}");
    }
}

/// 始めてよいか。よくなければ、そのわけと、どうすればよいかを返して断る。`human` は、人が始めてよいと言ったか。
/// `assigned` は、もう担当がいるか(担当を変えてよいという言葉は、余裕が無くても始めてよいという言葉ではない)。
pub(super) async fn check_room(
    core: &Arc<Core>,
    agent: Agent,
    ticket: Option<&str>,
    human: bool,
    assigned: bool,
) -> Result<Look> {
    let look = look_to_start(core, agent).await?;
    if look.open() || (human && !assigned) {
        return Ok(look);
    }
    let why = look.why();
    keep_look(core, Event::Passed { ticket: ticket.map(Into::into), routine: None }, look).await;
    core.room_short.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(id) = ticket.filter(|_| assigned) {
        bail!(
            "いまは新しいリードを始めない:{why}。人がそれでも始めてよいと言ったら、先に `garenne ticket pick {id}` で担当を外し、\
             その言葉を --human に添えて、もう一度頼む"
        );
    }
    let wait = match ticket {
        Some(_) => "空くのを待つ(チケットは未着手のまま残り、空いたら窓口に知らせる)",
        None => "空くのを待つ(`garenne ticket add` で書いておけば、渡せるチケットは、空いたら窓口に知らせる)",
    };
    bail!(
        "いまは新しいリードを始めない:{why}。今いるリードに続けて頼む(`garenne ticket give`)か、{wait}。\
         人がそれでも始めてよいと言ったら、その言葉を --human に添える"
    )
}

/// 空き具合を見続ける。渡せるチケットがあるのに余裕が無かったあと、続けて2回余裕があれば、窓口を起こす
pub(super) async fn watch_room(core: Arc<Core>, every: Duration) {
    use std::sync::atomic::Ordering::SeqCst;
    let (mut kept, mut kinds, mut open) = (0, None, 0);
    loop {
        tokio::time::sleep(every).await;
        if core.stopping.load(SeqCst) {
            return;
        }
        let seen = async {
            let ready = with_tickets(&core, |t| Ok(t.ready().into_iter().cloned().collect::<Vec<_>>())).await?;
            let agent = ready.first().and_then(|t| t.spare).unwrap_or(Agent::Claude);
            anyhow::Ok((ready.len(), look_room(&core, agent).await?))
        };
        let (ready, look) = match seen.await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("garenne: 空き具合を見られない: {e:#}");
                open = 0;
                continue;
            }
        };
        open = if look.open() { open + 1 } else { 0 };
        if ready == 0 {
            core.room_short.store(false, SeqCst);
        } else if open == 0 {
            core.room_short.store(true, SeqCst);
        } else if open >= 2 && core.room_short.swap(false, SeqCst) {
            core.wake.room();
        }
        if now().saturating_sub(kept) >= KEEP || kinds.as_ref() != Some(&look.kinds()) {
            (kept, kinds) = (now(), Some(look.kinds()));
            keep_look(&core, Event::Looked { ready }, look).await;
        }
    }
}

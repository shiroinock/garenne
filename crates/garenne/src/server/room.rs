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
    look_room_for(core, agent, None).await
}

/// 同じく、リード `me` が自分でもう1つ始めるとき(リードは増えないので、自分は数えない)
async fn look_room_for(core: &Arc<Core>, agent: Agent, me: Option<&str>) -> Result<Look> {
    let settings = Settings::load()?;
    let (busy, idle, prs) = lead_counts(core, me).await?;
    let asks = asks(core).await?.0.iter().filter(|a| a.for_human()).count();
    // リードを立て損ねたものは数えない
    let last = with_tasks(core, |t| Ok(t.all().filter(|t| t.lead.is_some()).map(|t| t.created_ms).max())).await?;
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
    if me.is_some() {
        lacks.retain(|l| !crate::room::fine_for_second(l.kind));
    }
    lacks.extend(unknown);
    Ok(Look { numbers: n, lacks })
}

/// 始める直前に見る。枠の数字が古ければ、聞き直す(Mac が起きた直後に、古い数字のせいで見送らないように)
pub(super) async fn look_to_start(core: &Arc<Core>, agent: Agent, me: Option<&str>) -> Result<Look> {
    let look = look_room_for(core, agent, me).await?;
    if look.numbers.week.is_none() && usage_poll_interval().is_some() {
        ask_usage(core, agent).await;
        return look_room_for(core, agent, me).await;
    }
    Ok(look)
}

/// 作業中のリード(`but` は数えない。開いた PR は、待っているリードのものとして数える)と、待っているだけのリード、待っているだけのリードの開いた PR の数。タスクを2つ持つリードも、1人と数える
async fn lead_counts(core: &Arc<Core>, but: Option<&str>) -> Result<(u32, u32, usize)> {
    // リードごとの、作業しているか(リードのいないタスクは、別に PR だけを数える)
    let mut leads: std::collections::BTreeMap<String, (bool, usize)> = Default::default();
    let mut prs = 0;
    for t in open_tasks(core).await? {
        let open = t.prs.iter().filter(|p| p.state == crate::task::PrState::Open).count();
        let Some(lead) = contact_lead(core, &t).await else {
            prs += open;
            continue;
        };
        if but == Some(lead.as_str()) {
            prs += open;
            continue;
        }
        let working = task_working(core, &t).await;
        let l = leads.entry(lead).or_default();
        l.0 |= working;
        l.1 += open;
    }
    let busy = leads.values().filter(|(working, _)| *working).count() as u32;
    prs += leads.values().filter(|(working, _)| !working).map(|(_, n)| n).sum::<usize>();
    Ok((busy, leads.len() as u32 - busy, prs))
}

/// 作業中のタスクリードと、読んでいない通知があって、これから作業を始めるものの数。戻した直後のものは、まだ手が空いて見えるが、
/// 戻ったことの通知が届いているので、ここに入る
async fn busy_or_waking(core: &Arc<Core>) -> Result<u32> {
    let mut busy = std::collections::BTreeSet::new();
    for t in open_tasks(core).await? {
        let Some(lead) = contact_lead(core, &t).await else { continue };
        let (c, l) = (core.clone(), lead.clone());
        let st = tokio::task::spawn_blocking(move || c.lock().status(&l)).await??;
        if (!st.held && st.arrived > st.read + st.given) || task_working(core, &t).await {
            busy.insert(lead);
        }
    }
    Ok(busy.len() as u32)
}

/// 終わったタスクリードを1つ戻すのに、足りないもの(足りていれば無し)
pub(super) async fn short_to_resume(core: &Arc<Core>, agent: Agent) -> Result<Option<String>> {
    let max = Settings::load()?.max_leads;
    let look = look_to_start(core, agent, None).await?;
    let lacks = crate::room::lacks_to_resume(&look, max, busy_or_waking(core).await?);
    let why = lacks.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("、");
    Ok((!lacks.is_empty()).then_some(why))
}

/// 記録に残す。残せなくても、頼みは続ける
pub(super) async fn keep_look(core: &Arc<Core>, ev: Event, look: Look) {
    let dir = core.data_dir.clone();
    let done = tokio::task::spawn_blocking(move || crate::room::record(&dir, now(), ev, look)).await;
    if let Err(e) = done.map_err(Into::into).flatten() {
        eprintln!("garenne: 空き具合を記録できない: {e:#}");
    }
}

/// `agent` で始める余裕があるか(`open`)を伝えたことを覚える。無いと伝えたあとに余裕ができたら、窓口を起こす
pub(super) fn told_room(core: &Core, agent: Agent, open: bool) {
    let mut short = core.room_short.lock().unwrap_or_else(|e| e.into_inner());
    short.retain(|a| *a != agent);
    if !open {
        short.push(agent);
    }
}

/// 始めてよいか。よくなければ、そのわけと、どうすればよいかを返して断る。`human` は、人が始めてよいと言ったか(空き具合が
/// 分からなくても通し、そのときは見立てを返さない)。`spent` は、その言葉が、ほかの許し(担当を変えてよい、未着手を
/// 始めてよい)として使われたとき、余裕が無くても始めるにはどうするか(余裕が無くても始めてよいという言葉ではないので)。
/// `me` は、自分でもう1つ始めるリード
pub(super) async fn check_room(
    core: &Arc<Core>,
    agent: Agent,
    ticket: Option<&str>,
    human: bool,
    spent: Option<String>,
    me: Option<&str>,
) -> Result<Option<Look>> {
    let human = human && spent.is_none();
    let what = if me.is_some() { "2つ目" } else { "新しいタスクリード" };
    let look = match look_to_start(core, agent, me).await {
        // 通しても、窓口に伝えたことの覚えは消さない(リードからの頼みかもしれず、始めた直後はまた余裕が無くなるので)
        Ok(l) if l.open() || human => return Ok(Some(l)),
        Ok(l) => l,
        Err(e) if human => {
            eprintln!("garenne: 空き具合が分からないまま、人の言葉でタスクリードを始める: {e:#}");
            return Ok(None);
        }
        Err(e) => return Err(e.context(format!("{what}を始めてよいかが分からないので、始めない"))),
    };
    let why = look.why();
    keep_look(core, Event::Passed { ticket: ticket.map(Into::into), routine: None, taken: me.is_some() }, look).await;
    told_room(core, agent, false);
    if let Some(how) = spent {
        bail!("いまは{what}を始めない:{why}。{how}");
    }
    if me.is_some() {
        bail!(
            "いまは2つ目を始めない:{why}。元の仕事の待ちが終わるのを待つか、しばらくしてから、もう一度 `garenne ticket take` で頼む\
             (チケットは未着手のまま残り、空いたらメインエージェントに知らせる)。人がそれでも始めてよいと言ったら、その言葉を --human に添える"
        );
    }
    let wait = match ticket {
        Some(_) => "空くのを待つ(チケットは未着手のまま残り、空いたらメインエージェントに知らせる)",
        None => {
            "空くのを待つ(`garenne ticket add` で書いておけば、渡せるチケットは、空いたらメインエージェントに知らせる)"
        }
    };
    bail!(
        "いまは新しいタスクリードを始めない:{why}。今いるタスクリードに続けて頼む(`garenne ticket give`)か、{wait}。\
         人がそれでも始めてよいと言ったら、その言葉を --human に添える"
    )
}

/// 空き具合を見続ける。余裕が無いと断ったか知らせたあと、渡せるチケットが残っていて、続けて2回余裕があれば、窓口を起こす
pub(super) async fn watch_room(core: Arc<Core>, every: Duration) {
    let (mut kept, mut kinds) = (0, None);
    let mut open: std::collections::HashMap<&str, u32> = Default::default();
    // 前の本体が「余裕ができたら知らせる」と伝えたまま止まったかもしれないので、1度だけ起こす
    told_room(&core, Agent::Claude, false);
    loop {
        tokio::time::sleep(every).await;
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let short = core.room_short.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let seen = async {
            let ready = ready_ids(&core).await?.len();
            let first = look_room(&core, Agent::Claude).await?;
            let mut looks = vec![(Agent::Claude, first.open())];
            if short.contains(&Agent::Codex) {
                looks.push((Agent::Codex, look_room(&core, Agent::Codex).await?.open()));
            }
            anyhow::Ok((ready, first, looks))
        };
        let (ready, look, looks) = match seen.await {
            Ok(s) => s,
            Err(e) => {
                eprintln!("garenne: 空き具合を見られない: {e:#}");
                open.clear();
                continue;
            }
        };
        let mut wake = false;
        for (agent, ok) in looks {
            let n = open.entry(agent.name()).or_default();
            *n = if ok { *n + 1 } else { 0 };
            wake |= *n >= 2 && short.contains(&agent);
        }
        // 覚えは、余裕があると伝えたときに消す(伝える前に、また余裕が無くなることがあるので)
        if ready > 0 && wake {
            core.wake.room();
        }
        if now().saturating_sub(kept) >= KEEP || kinds.as_ref() != Some(&look.kinds()) {
            (kept, kinds) = (now(), Some(look.kinds()));
            keep_look(&core, Event::Looked { ready }, look).await;
        }
    }
}

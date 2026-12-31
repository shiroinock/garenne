//! routine の時刻を見て、チケットを書く。オンとオフ・今すぐ流す・一覧の頼みも受ける。

use super::*;
use crate::routine::{Config, Event, LastTicket, RoutineAct, RoutineView, Routines, names, now, read};
use crate::session::Agent;
use crate::spare::{Look, Spare};
use crate::ticket::{Cause, State, Ticket};

async fn with_routines<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut Routines) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || f(&mut c.routines.lock().unwrap_or_else(|e| e.into_inner()))).await?
}

async fn record(core: &Arc<Core>, name: &str, ev: Event) -> Result<()> {
    record_at(core, name, now(), ev).await
}

async fn record_at(core: &Arc<Core>, name: &str, at: u64, ev: Event) -> Result<()> {
    let name = name.to_string();
    let res = with_routines(core, move |r| r.record(&name, at, ev)).await;
    core.touch();
    res
}

/// 時刻を見続ける。週が変わったら、その週の数字も残す(`crate::stats`)。長く眠らず、短い間で見直す(Mac が寝ていたら、起きてすぐ気付くように)
pub(super) async fn watch_routines(core: Arc<Core>) {
    let every =
        std::env::var("GARENNE_ROUTINE_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(30_000).max(10);
    let mut next_stats = 0;
    loop {
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Err(e) = tick(&core).await {
            eprintln!("garenne: routine を見られない: {e:#}");
        }
        if now() >= next_stats {
            let dir = core.data_dir.clone();
            let kept = tokio::task::spawn_blocking(move || crate::stats::keep_weekly(&dir, now())).await;
            next_stats = match kept.map_err(Into::into).flatten() {
                Ok(next) => next.unwrap_or(u64::MAX),
                Err(e) => {
                    eprintln!("garenne: 週の数字を残せない: {e:#}");
                    now() + 3_600_000
                }
            };
        }
        tokio::time::sleep(Duration::from_millis(every)).await;
    }
}

/// `at` までに枠を見る時刻が来た routine があり、使用量の数字が古ければ、聞き直す(Mac が起きた直後に、古い数字のせいで見送らない
/// ように)。聞いたなら true。聞いても取れなかったものは、聞いた時刻と一緒に `failed` に入れ、
/// 時刻が大きく進むまで聞かない
async fn freshen_usage(core: &Arc<Core>, at: u64, failed: &mut Vec<(Agent, u64)>) -> Result<bool> {
    if usage_poll_interval().is_none() {
        return Ok(false);
    }
    let due = with_routines(core, move |r| {
        let due = r.known().values().filter(|k| k.next_ms().is_some_and(|next| next <= at));
        Ok(due.filter_map(|k| k.on.as_ref()?.spare.clone()).flat_map(|s| s.agents).collect::<Vec<_>>())
    })
    .await?;
    let last = |agent| {
        let all = core.usage.lock().unwrap_or_else(|e| e.into_inner()).all();
        all.into_iter().find(|u| u.agent == agent)
    };
    let mut asked = false;
    for agent in [Agent::Claude, Agent::Codex].into_iter().filter(|a| due.contains(a)) {
        let old = |ms: u64| at.saturating_sub(ms) > crate::spare::FRESH;
        let just_failed = failed.iter().any(|(a, ms)| *a == agent && !old(*ms));
        if last(agent).and_then(|u| u.at_ms).is_none_or(old) && !just_failed {
            ask_usage(core, agent).await;
            asked = true;
            if last(agent).is_none_or(|u| u.why.is_some()) {
                failed.push((agent, at));
            }
        }
    }
    Ok(asked)
}

/// 使用量を続けて聞き直す回数の上限
const ASKS: usize = 3;

/// 使う時刻を決めてから、これより時刻が進んでいたら(鍵を待った、Mac が寝た、など)、決めずに次の見直しに回す
const SLACK: u64 = 60_000;

/// 古い数字が無くなるまで使用量を聞き直し、routine を見るのに使う時刻を返す。聞くたびに時刻が大きく進むなら、無し
async fn settled(core: &Arc<Core>) -> Result<Option<u64>> {
    let mut failed = Vec::new();
    for _ in 0..ASKS {
        let at = now();
        if !freshen_usage(core, at, &mut failed).await? {
            return Ok(Some(at));
        }
    }
    Ok(None)
}

/// 時刻の来た routine を見る。1回のあいだは、同じ時刻 `at` だけを使う。使用量を聞くあいだに時刻が進むと(Mac が寝て起きた、
/// など)、聞き直していない回が来たことになり、古い数字で見送ってその回を逃すため。落ち着かなければ、見送らずに次の見直しに回す
async fn tick(core: &Arc<Core>) -> Result<()> {
    let Some(at) = settled(core).await? else { return Ok(()) };
    let _one = core.giving.lock().await;
    if now().saturating_sub(at) > SLACK {
        return Ok(());
    }
    turn_off_changed(core).await?;
    let known = with_routines(core, |r| Ok(r.known().clone())).await?;
    for (name, k) in known {
        if k.untold
            && let Err(e) = tell_off(core, &name, k.off_why.as_deref().unwrap_or("-")).await
        {
            eprintln!("garenne: routine {name} をオフに戻したことをメインエージェントに知らせられない: {e:#}");
        }
        let (Some(config), Some(next)) = (&k.on, k.next_ms()) else { continue };
        if next > at {
            continue;
        }
        // 前の回が残っていれば飛ばす。書いたあと、書いたと記録する前に本体が落ちたときも、ここで飛ばして2枚にしない
        let ev = match open_ticket(core, &name).await? {
            Some(t) => {
                let why = format!("前の回のチケット {} が{}のまま", t.id, t.state.label());
                let looks = match &config.spare {
                    None => Vec::new(),
                    Some(s) => look_at(core, s, at).await.unwrap_or_default(),
                };
                Event::Skipped { why, looks }
            }
            None => {
                let (picked, looks) = match &config.spare {
                    None => (Ok(None), Vec::new()),
                    Some(s) => pick_spare(core, &name, s, at).await,
                };
                match picked {
                    Err(why) => Event::Skipped { why, looks },
                    Ok(spare) => match write_ticket(core, &name, config, spare.as_ref(), false).await {
                        Ok(t) => Event::Wrote { ticket: t.id, by_hand: false, spare: spare.map(|l| l.agent), looks },
                        Err(e) => Event::Skipped { why: format!("チケットを書けない: {e:#}"), looks },
                    },
                }
            }
        };
        if let Event::Skipped { why, .. } = &ev {
            eprintln!("garenne: routine {name} を飛ばした: {why}");
        }
        record_at(core, &name, at, ev).await?;
    }
    Ok(())
}

async fn look_at(core: &Arc<Core>, s: &Spare, at: u64) -> Result<Vec<Look>> {
    let (c, s) = (core.clone(), s.clone());
    tokio::task::spawn_blocking(move || {
        let lines = crate::usage::lines(&c.data_dir)?;
        let usage = c.usage.lock().unwrap_or_else(|e| e.into_inner()).all();
        let of = |a| usage.iter().find(|u| u.agent == a);
        Ok(s.agents.iter().map(|a| crate::spare::look(*a, s.keep, of(*a), &lines, at)).collect())
    })
    .await?
}

/// 枠の余りを見て、渡すエージェントを選ぶ(`giving` の鍵を持って呼ぶ)。始めないなら、そのわけ。分からないことがあれば始めない
async fn pick_spare(
    core: &Arc<Core>,
    name: &str,
    s: &Spare,
    at: u64,
) -> (std::result::Result<Option<Look>, String>, Vec<Look>) {
    let looks = match look_at(core, s, at).await {
        Ok(l) => l,
        Err(e) => return (Err(format!("枠の余りが分からない: {e:#}")), Vec::new()),
    };
    let busy = async {
        let (open, todo) = with_tickets(core, |ts| {
            let all = ts.all();
            let open = all.iter().find(|t| t.spare.is_some() && !t.state.closed()).map(|t| t.id.clone());
            // 先に済ませるものを待っていて、まだ渡せないものも数える。クラウドに頼んだもの・これから頼むものは、手元の枠を待たない
            Ok((open, all.iter().filter(|t| t.state == State::Todo && t.cloud.is_none()).count()))
        })
        .await?;
        if let Some(id) = open {
            return Ok(Some(format!("余った枠で始めたチケット {id} が、まだ終わっていない")));
        }
        if todo > 0 {
            return Ok(Some(format!("未着手のチケットが {todo} 件待っている")));
        }
        anyhow::Ok(None)
    };
    match busy.await {
        Err(e) => return (Err(format!("始めてよいかが分からない: {e:#}")), looks),
        Ok(Some(why)) => return (Err(why), looks),
        Ok(None) => {}
    }
    // 先に書いたものから、枠が余りそうで、始める余裕もあるもの
    let mut shut = None;
    for l in looks.iter().filter(|l| l.why.is_none()) {
        match look_to_start(core, l.agent, None).await {
            Ok(room) if room.open() => return (Ok(Some(l.clone())), looks.clone()),
            Ok(room) => shut = shut.or(Some(room)),
            Err(e) => return (Err(format!("始めてよいかが分からない: {e:#}")), looks),
        }
    }
    let why = match shut {
        None => looks.iter().map(Look::text).collect::<Vec<_>>().join("。"),
        Some(room) => {
            let why = format!("新しいタスクリードを始める余裕が無い({})", room.why());
            let ev = crate::room::Event::Passed { ticket: None, routine: Some(name.into()), taken: false };
            keep_look(core, ev, room).await;
            why
        }
    };
    (Err(why), looks)
}

/// オンにしたときと中身が変わったものを、オフに戻す
async fn turn_off_changed(core: &Arc<Core>) -> Result<()> {
    let core2 = core.clone();
    with_routines(core, move |r| {
        let on: Vec<(String, Config)> =
            r.known().iter().filter_map(|(n, k)| Some((n.clone(), k.on.clone()?))).collect();
        for (name, was) in on {
            let why = match read(&name) {
                Ok(c) if c == was => continue,
                Ok(_) => "設定の中身が、オンにしたときから変わった".into(),
                Err(e) => format!("{e:#}"),
            };
            r.record(&name, now(), Event::Off { why: Some(why), screen: false })?;
            core2.touch();
        }
        Ok(())
    })
    .await
}

/// オフに戻したことを窓口に知らせる。窓口がいなければ、次に見るときに回す
async fn tell_off(core: &Arc<Core>, name: &str, why: &str) -> Result<()> {
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return Ok(()) };
    let body = format!(
        "routine {name} をオフに戻した:{why}。\nもう一度動かすなら、人が中身を確かめて、画面の「定期の作業」(⌘⇧T)でオンにするか、ターミナルで `garenne routine on {name}` を打つ\
         (セッションの中からはオンにできない)。"
    );
    core_notify_as(core, crate::TASK_SENDER, desk, crate::proto::Kind::Info, body, None).await?;
    record(core, name, Event::Told).await
}

/// 前の回のチケット
async fn last_ticket(core: &Arc<Core>, name: &str) -> Result<Option<Ticket>> {
    let name = name.to_string();
    with_tickets(core, move |ts| {
        Ok(ts.all().into_iter().rfind(|t| t.routine.as_deref() == Some(name.as_str())).cloned())
    })
    .await
}

async fn open_ticket(core: &Arc<Core>, name: &str) -> Result<Option<Ticket>> {
    Ok(last_ticket(core, name).await?.filter(|t| !t.state.closed()))
}

/// チケットを未着手で書き、窓口を起こすきっかけにする(`giving` の鍵を持って呼ぶ)
async fn write_ticket(core: &Arc<Core>, name: &str, c: &Config, spare: Option<&Look>, by_hand: bool) -> Result<Ticket> {
    let mut body = c.goal.clone();
    if let Some(l) = spare {
        let note = format!(
            "\n\n(本体から)週の枠が余りそうなので始めた:{}。新しいタスクリードは {} で立てる。",
            l.text(),
            l.agent.name()
        );
        if body.len() + note.len() <= crate::ticket::MAX_BODY {
            body += &note;
        }
    }
    let t = Ticket {
        id: String::new(),
        title: c.title.clone(),
        body: Some(body),
        change: None,
        repo: repo_of(c).await?,
        priority: Default::default(),
        after: Vec::new(),
        by: Some(crate::TASK_SENDER.into()),
        screen: false,
        said: None,
        routine: Some(name.into()),
        short: None,
        short_auto: false,
        spare: spare.map(|l| l.agent),
        place: Default::default(),
        github: None,
        github_id: None,
        cloud: None,
        stay: None,
        returned: false,
        conditions: None,
        // 人が中身を見てオンにした(か、今すぐ流すと言った)ものなので、着手してよい
        state: State::Todo,
        created_ms: 0,
        moves: Vec::new(),
    };
    let before = ready_ids(core).await?;
    let t = with_tickets(core, move |ts| ts.add(t)).await?;
    core.wake.note(&before, &ready_ids(core).await?, Cause::Written, by_hand, false);
    Ok(t)
}

async fn repo_of(c: &Config) -> Result<String> {
    let dir = PathBuf::from(&c.repo);
    let repo = tokio::task::spawn_blocking(move || crate::worktree::Repo::find(&dir)).await??;
    Ok(repo.top.to_string_lossy().into_owned())
}

/// `screen` は、画面からの頼みか
pub(super) async fn routine_op(
    core: &Arc<Core>,
    act: RoutineAct,
    from: Option<String>,
    screen: bool,
) -> Result<Response> {
    let _one = core.giving.lock().await;
    let who = caller(core, &from).await?;
    turn_off_changed(core).await?;
    let load = |name: &str| {
        let name = name.to_string();
        tokio::task::spawn_blocking(move || read(&name))
    };
    let mut tickets = None;
    let only = match act {
        RoutineAct::List => None,
        RoutineAct::On { name, seen } => {
            access::routine_by_human(&who, "routine をオンにする")?;
            let config = load(&name).await??;
            if seen.is_some_and(|s| s != config) {
                bail!("routine {name} の中身が、見せたものから変わった。もう一度中身を確かめてからオンにする");
            }
            repo_of(&config).await?;
            let n = name.clone();
            if with_routines(core, move |r| Ok(r.get(&n).on.is_some())).await? {
                bail!("routine {name} は、もうオン");
            }
            record(core, &name, Event::On { config, screen }).await?;
            Some(name)
        }
        RoutineAct::Off { name } => {
            access::routine_off(&who)?;
            let n = name.clone();
            if with_routines(core, move |r| Ok(r.get(&n).on.is_none())).await? {
                bail!("routine {name} は、オンになっていない");
            }
            record(core, &name, Event::Off { why: None, screen }).await?;
            Some(name)
        }
        RoutineAct::Run { name } => {
            access::routine_by_human(&who, "routine を今すぐ流す")?;
            let config = load(&name).await??;
            if let Some(t) = open_ticket(core, &name).await? {
                bail!("前の回のチケット {} が{}のまま。済ませるか取りやめてから流す", t.id, t.state.label());
            }
            let t = write_ticket(core, &name, &config, None, true).await?;
            let ev = Event::Wrote { ticket: t.id.clone(), by_hand: true, spare: None, looks: Vec::new() };
            record(core, &name, ev).await?;
            tickets = Some(vec![t]);
            Some(name)
        }
    };
    let mut routines = routine_views(core).await?;
    routines.retain(|r| only.as_ref().is_none_or(|n| r.name == *n));
    Ok(Response { ok: true, tickets, routines: Some(routines), ..Default::default() })
}

pub(super) async fn routine_views(core: &Arc<Core>) -> Result<Vec<RoutineView>> {
    let mut out = Vec::new();
    for name in tokio::task::spawn_blocking(names).await?? {
        let n = name.clone();
        let (k, got) = with_routines(core, move |r| Ok((r.get(&n), read(&n)))).await?;
        let last = last_ticket(core, &name).await?;
        let (config, error) = match got {
            Ok(c) => (Some(c), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        out.push(RoutineView {
            on: k.on.is_some(),
            next_ms: k.next_ms(),
            last: last.map(|t| LastTicket { id: t.id, title: t.title, state: t.state, created_ms: t.created_ms }),
            off_why: k.off_why,
            skipped: k.skipped,
            config,
            error,
            name,
        });
    }
    Ok(out)
}

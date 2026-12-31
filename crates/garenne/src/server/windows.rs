//! エージェントの立てたアプリの見張りを回す(決め方は `crate::windows`)。

use super::*;
use crate::windows::{Found, Guard, Real, Root, What, keep, told};

/// 変わったと知らせが無くても、たどり始めるところを引き直す間
const ROOTS_EVERY: Duration = Duration::from_secs(5);
/// 1つのセッションで、この間に何度も止めたら、窓口に知らせる
const OFTEN: (usize, Duration) = (3, Duration::from_secs(60 * 60));

/// 動いているエージェントと、本体(流す段の親)。`known` は、前に見た、持ち手のセッションごとの PID と立った時刻
async fn roots(core: &Arc<Core>, known: &mut std::collections::HashMap<(String, String), (u32, u64)>) -> Vec<Root> {
    let me = std::process::id();
    let mut out: Vec<Root> = process_start(me).map(|s| (me, s, None)).into_iter().collect();
    let Ok(recs) = with_sessions(core, |s, _| Ok(s.all().filter(|r| !r.stopped).cloned().collect::<Vec<_>>())).await
    else {
        return out;
    };
    // 流している段は、そのタスクのリードのものとして見る(わけを、リードに返せるように)
    out.extend(steps(core));
    // 持ち手ごとに1度だけ聞く
    let mut lists: std::collections::HashMap<String, Option<Vec<garenne_pty::proto::SessionInfo>>> = Default::default();
    for r in recs {
        // 人のシェルのペインのエージェントは、ラッパーから。シェルからたどると、人が自分で立てたものまで入る
        if r.pane {
            out.extend(r.wrapper_pid.zip(r.wrapper_start).map(|(p, s)| (p, s, Some(r.id))));
            continue;
        }
        if !lists.contains_key(&r.pty_sock) {
            let got = pty_list(core, &r.pty_sock).await;
            lists.insert(r.pty_sock.clone(), got);
        }
        // 終わったものも、一覧には前の PID のまま残る。その番号を人のシェルが使い回していることがあるので、動いているものだけを、
        // はじめに見たときの立った時刻と組にして使う
        let Some(list) = &lists[&r.pty_sock] else { continue };
        let key = (r.pty_sock.clone(), r.pty.clone());
        let Some(pid) = list.iter().find(|i| i.id == r.pty && i.exit.is_none()).and_then(|i| i.pid) else {
            known.remove(&key);
            continue;
        };
        if known.get(&key).is_none_or(|(p, _)| *p != pid) {
            let Some(start) = process_start(pid) else { continue };
            known.insert(key.clone(), (pid, start));
        }
        out.extend(known.get(&key).map(|(p, s)| (*p, *s, Some(r.id))));
    }
    out
}

/// 流している段のコマンド(見張り役から)と、そのタスクのリード
fn steps(core: &Arc<Core>) -> Vec<Root> {
    let tasks = core.tasks.lock().unwrap_or_else(|e| e.into_inner());
    let proc = |t: &crate::task::TaskRec| {
        let p = t.flow.as_ref()?.proc.as_ref()?;
        Some((p.pid, p.start, Some(t.lead.clone()?)))
    };
    tasks.all().filter(|t| !t.closed).filter_map(proc).collect()
}

pub(super) async fn watch_windows(core: Arc<Core>, every: Duration) {
    let me = std::process::id();
    let Some(since) = process_start(me) else {
        eprintln!("garenne: 自分の立った時刻が分からないので、エージェントの立てたアプリを見張らない");
        return;
    };
    let mut guard = Guard::new(since, me);
    // 引き直しは別に回す(答えない持ち手を待つあいだも、見張りを止めないように)。セッションが立つなど、一覧が変わったらすぐ引き直す
    let (put, from) = tokio::sync::watch::channel(Vec::new());
    let c = core.clone();
    tokio::spawn(async move {
        let (mut known, mut changed) = (Default::default(), c.screen.subscribe());
        loop {
            changed.borrow_and_update();
            if put.send(roots(&c, &mut known).await).is_err() {
                return;
            }
            tokio::time::sleep(every).await;
            let _ = tokio::time::timeout(ROOTS_EVERY, changed.changed()).await;
        }
    });
    let mut stops: std::collections::HashMap<Option<String>, Vec<std::time::Instant>> = Default::default();
    let mut raised: std::collections::HashMap<Option<String>, std::time::Instant> = Default::default();
    let mut tick = tokio::time::interval(every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let (r, data): (Vec<Root>, _) = (from.borrow().clone(), core.data_dir.clone());
        let step = tokio::task::spawn_blocking(move || {
            let hits = guard.step(&r, &crate::process::running(), &Real);
            let found: Vec<Found> = hits.into_iter().map(|h| h.act(&Real)).collect();
            for f in &found {
                if let Err(e) = keep(&data, f) {
                    eprintln!("garenne: 見つけたアプリを記録できない: {e:#}");
                }
            }
            (guard, found)
        });
        let found = match step.await {
            Ok((g, f)) => {
                guard = g;
                f
            }
            Err(e) => {
                eprintln!("garenne: エージェントの立てたアプリを見張れなくなった: {e}");
                return;
            }
        };
        for f in found.into_iter().filter(|f| f.what == What::Stopped) {
            let past = stops.entry(f.session.clone()).or_default();
            past.retain(|t| t.elapsed() < OFTEN.1);
            past.push(std::time::Instant::now());
            // 窓口に知らせるのは、同じ間に1度だけ(止めるたびに起こさない)
            let often = past.len() >= OFTEN.0 && raised.get(&f.session).is_none_or(|t| t.elapsed() >= OFTEN.1);
            if often {
                raised.insert(f.session.clone(), std::time::Instant::now());
            }
            tell_stopped(&core, &f, often).await;
        }
    }
}

async fn tell_stopped(core: &Arc<Core>, f: &Found, often: bool) {
    eprintln!("garenne: エージェントの立てた {} を止めた(PID {}、立って {} ミリ秒)", f.app, f.pid, f.after_ms);
    if let Some(s) = &f.session
        && let Err(e) = core_notify(core, s.clone(), crate::proto::Kind::Info, told(f)).await
    {
        eprintln!("garenne: {} を止めたことを {s} に知らせられない: {e:#}", f.app);
    }
    if !often {
        return;
    }
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return };
    let who = f.session.clone().unwrap_or_else(|| "本体が流した段".into());
    let what = match f.app.as_str() {
        crate::windows::SIMCTL => "シミュレーターを、列の外でくり返し立てようとしている",
        _ => "人の画面に窓を出すブラウザを、くり返し立てている",
    };
    let body = format!(
        "{who} の立てた {} を、1時間に {} 回止めた。{what}。\n\
         記録: {}",
        f.app,
        OFTEN.0,
        core.data_dir.join("windows.jsonl").display()
    );
    if let Err(e) = core_notify(core, desk, crate::proto::Kind::Info, body).await {
        eprintln!("garenne: くり返し止めたことをメインエージェントに知らせられない: {e:#}");
    }
}

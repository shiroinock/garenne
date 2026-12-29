//! エージェントの立てたアプリの見張りを回す(決め方は `crate::windows`)。

use super::*;
use crate::windows::{Found, Guard, Real, Root, What, keep, told};

/// たどり始めるところを引き直す間(セッションの一覧から引くので、毎回はしない)
const ROOTS_EVERY: Duration = Duration::from_secs(1);
/// 1つのセッションで、この間に何度も止めたら、窓口に知らせる
const OFTEN: (usize, Duration) = (3, Duration::from_secs(60 * 60));

/// 動いているエージェントと、本体(流す段の親)
async fn roots(core: &Arc<Core>) -> Vec<Root> {
    let me = std::process::id();
    let mut out: Vec<Root> = process_start(me).map(|s| (me, s, None)).into_iter().collect();
    let Ok(recs) = with_sessions(core, |s, _| Ok(s.all().filter(|r| !r.stopped).cloned().collect::<Vec<_>>())).await
    else {
        return out;
    };
    for r in recs {
        // 人のシェルのペインのエージェントは、ラッパーから。シェルからたどると、人が自分で立てたものまで入る
        if r.pane {
            out.extend(r.wrapper_pid.zip(r.wrapper_start).map(|(p, s)| (p, s, Some(r.id))));
            continue;
        }
        let pid = pty_list(core, &r.pty_sock).await.and_then(|l| l.iter().find(|i| i.id == r.pty)?.pid);
        out.extend(pid.and_then(|p| Some((p, process_start(p)?, Some(r.id)))));
    }
    out
}

pub(super) async fn watch_windows(core: Arc<Core>, every: Duration) {
    let me = std::process::id();
    let Some(since) = process_start(me) else {
        eprintln!("garenne: 自分の立った時刻が分からないので、エージェントの立てたアプリを見張らない");
        return;
    };
    let mut guard = Guard::new(since, me);
    let (mut from, mut at) = (Vec::new(), None::<std::time::Instant>);
    let mut stops: std::collections::HashMap<Option<String>, Vec<std::time::Instant>> = Default::default();
    let mut tick = tokio::time::interval(every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if at.is_none_or(|t| t.elapsed() >= ROOTS_EVERY) {
            (from, at) = (roots(&core).await, Some(std::time::Instant::now()));
        }
        let (r, data) = (from.clone(), core.data_dir.clone());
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
            // ちょうど何度目かになったときだけ(止めるたびに窓口を起こさない)
            let often = past.len() == OFTEN.0;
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
    let body = format!(
        "{who} の立てた {} を、1時間に {} 回止めた。人の画面に窓を出すブラウザを、くり返し立てている。\n\
         記録: {}",
        f.app,
        OFTEN.0,
        core.data_dir.join("windows.jsonl").display()
    );
    if let Err(e) = core_notify(core, desk, crate::proto::Kind::Info, body).await {
        eprintln!("garenne: くり返し止めたことを窓口に知らせられない: {e:#}");
    }
}

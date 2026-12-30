//! 渡せるチケットがあるとき・ほかのセッションから報告・質問・知らせが届いたときに、窓口に知らせて起こす。
//!
//! 知らせには本体だけが付けられる印(`wake`)を付け、Claude Code の窓口には mod が中身を渡す。文は本体が作り、チケットの題や
//! 説明(ほかのセッションが書いた文)は入れない。起こしすぎないよう、きっかけを少しまとめ、前に起こしてから間を空ける(人が自分で
//! 書いた・選んだものは、待っている場面なので空けない)。ほかのセッションからのものは、読むべきものが届いたことだけを決まった1文で知らせ、送り手の
//! 書いた文は入れない(人の言葉と取り違えないように)。

use super::*;
use crate::store::only_arrived;
use crate::ticket::{Cause, Ticket};

/// 窓口を起こすきっかけを溜めて、まとめて知らせる
#[derive(Default)]
pub(super) struct Wake {
    /// (きっかけ, 前に起こしてからの間を空けないか)
    pending: Mutex<Vec<(Cause, bool)>>,
    bell: tokio::sync::Notify,
    /// 窓口に、ほかのセッションから報告・質問・知らせが届いた
    pub(super) reported: tokio::sync::Notify,
}

impl Wake {
    /// 渡せるチケットがあるのに始める余裕が無かったあと、余裕ができた
    pub(super) fn room(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.iter().any(|(c, _)| *c == Cause::Room) {
            return;
        }
        pending.push((Cause::Room, false));
        drop(pending);
        self.bell.notify_one();
    }

    /// 渡せるチケットが、`before` から増えたか、`freed`(チケットを持つリードの手が空いた)なら、起こすきっかけにする
    pub(super) fn note(&self, before: &[String], after: &[String], cause: Cause, now: bool, freed: bool) {
        let mut new = Vec::new();
        if after.iter().any(|a| !before.contains(a)) {
            new.push((cause, now));
        }
        if freed && !after.is_empty() {
            new.push((Cause::Freed, false));
        }
        if new.is_empty() {
            return;
        }
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).extend(new);
        self.bell.notify_one();
    }
}

fn ms(var: &str, default: u64) -> u64 {
    std::env::var(var).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// きっかけを待ち、まとめて窓口に知らせる
pub(super) async fn wake_desk(core: Arc<Core>) {
    // まとめる長さと、前に起こしてから空ける長さ
    let gather = Duration::from_millis(ms("GARENNE_WAKE_GATHER_MS", 60_000));
    let gap = ms("GARENNE_WAKE_GAP_MS", 600_000);
    loop {
        core.wake.bell.notified().await;
        tokio::time::sleep(gather).await;
        while let Some(wait) = try_wake(&core, gap).await {
            // 待つあいだに次のきっかけ(人が書いた、など)が来たら、まとめ直して試す
            tokio::select! {
                _ = tokio::time::sleep(wait.max(gather).max(Duration::from_secs(1))) => {}
                _ = core.wake.bell.notified() => tokio::time::sleep(gather).await,
            }
        }
    }
}

/// 溜まったきっかけで窓口を起こす。まだ起こせなければ、次に試すまでの間を返す
async fn try_wake(core: &Arc<Core>, gap: u64) -> Option<Duration> {
    let pending = core.wake.pending.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let n = pending.len();
    // まとめて知らせたあとに、呼び鈴だけが残っていた
    if n == 0 {
        return None;
    }
    let freed = pending.iter().any(|(c, _)| matches!(c, Cause::Freed | Cause::Room));
    // 渡せるものと、まだ知らせていないものがあるか、前に起こした時刻
    let look = with_tickets(core, |t| {
        let ready: Vec<Ticket> = t.ready().into_iter().cloned().collect();
        Ok((ready.iter().any(|r| !t.woken(r)), ready, t.last_woke()))
    });
    let settled = async {
        let (fresh, ready, last) = look.await?;
        if ready.is_empty() || !(fresh || freed) {
            return Ok(None);
        }
        // 窓口がいなければ、できるまで待つ
        let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return Ok(Some(Duration::ZERO)) };
        // 前の知らせをまだ渡せていなければ、足さない(窓口は、読んだときの様子を見て決めるので)
        let (c, d) = (core.clone(), desk.clone());
        if tokio::task::spawn_blocking(move || c.lock().wake_waiting(&d, |body| !only_arrived(body))).await?? {
            // 余裕ができたことは、前の知らせの「始めない」と食い違うので、渡ってから知らせる
            return Ok(pending.iter().any(|(c, _)| *c == Cause::Room).then_some(Duration::ZERO));
        }
        let since = crate::store::now_ms().saturating_sub(last);
        if since < gap && !pending.iter().any(|(_, now)| *now) {
            return Ok(Some(Duration::from_millis(gap - since)));
        }
        let mut causes: Vec<Cause> = pending.iter().map(|(c, _)| *c).collect();
        causes.sort();
        causes.dedup();
        // 渡せるチケットを始めるエージェントと、前に断ったエージェントを見る
        let mut agents = core.room_short.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let only_room = pending.iter().all(|(c, _)| *c == Cause::Room);
        // 待つあいだに、窓口が自分で余裕があるのを見た
        if only_room && agents.is_empty() {
            return Ok(None);
        }
        agents.extend(ready.iter().map(|t| t.spare.unwrap_or(crate::session::Agent::Claude)));
        agents.sort_by_key(|a| a.name());
        agents.dedup();
        let (mut can, mut cannot, mut seen) = (Vec::new(), Vec::new(), Vec::new());
        for a in agents {
            let look = look_room(core, a).await;
            seen.push((a, look.as_ref().is_ok_and(|l| l.open())));
            match look {
                Ok(l) if l.open() => can.push((a.name(), l.text())),
                Ok(l) => cannot
                    .push(format!("いまは、新しいタスクリードを始めない:{}。余裕ができたら、また知らせる。", l.why())),
                Err(e) => cannot.push(format!("新しいタスクリードを始めてよいかは分からない:{e:#}。")),
            }
        }
        // 間を空けるうちに、また余裕が無くなった。次に余裕ができるのを待つ
        if can.is_empty() && only_room {
            return Ok(None);
        }
        let room = match can.first() {
            Some((_, text)) => {
                let names: Vec<_> = can.iter().map(|(a, _)| *a).collect();
                format!("いまは、{} で新しいタスクリードを始める余裕がある({text})。", names.join("と "))
            }
            None => {
                causes.retain(|c| *c != Cause::Room);
                cannot.swap_remove(0)
            }
        };
        let mut ask = Vec::new();
        for t in &ready {
            if scope_of(core, crate::scope::Kind::StartTodo, &t.repo).await? == crate::scope::Level::Ask {
                ask.push(t.id.clone());
            }
        }
        let body = text(&ready, &ask, &causes, &room);
        let (c, d) = (core.clone(), desk.clone());
        let status = tokio::task::spawn_blocking(move || c.lock().wake(&d, crate::TASK_SENDER, body)).await??;
        seen.into_iter().for_each(|(a, ok)| told_room(core, a, ok));
        let _ = core.changed.send(status);
        core.touch();
        with_tickets(core, move |t| t.woke(&desk, causes, &ready)).await?;
        anyhow::Ok(None)
    };
    let wait = settled.await.unwrap_or_else(|e| {
        eprintln!("garenne: 渡せるチケットをメインエージェントに知らせられない: {e:#}");
        None
    });
    if wait.is_none() {
        core.wake.pending.lock().unwrap_or_else(|e| e.into_inner()).drain(..n);
    }
    wait
}

/// ほかのセッションから報告・質問・知らせが届いたら、少しまとめてから窓口を起こす
pub(super) async fn wake_for_reports(core: Arc<Core>) {
    let gather = Duration::from_millis(ms("GARENNE_REPORT_WAKE_MS", 3_000));
    // 前に知らせた窓口と、知らせたときに届いていたものの次の番号(まとめた分の呼び鈴が残っていても、繰り返さない)
    let mut told = (String::new(), 0);
    loop {
        core.wake.reported.notified().await;
        tokio::time::sleep(gather).await;
        if let Err(e) = tell_reported(&core, &mut told).await {
            eprintln!("garenne: 知らせが届いたことをメインエージェントに知らせられない: {e:#}");
        }
    }
}

async fn tell_reported(core: &Arc<Core>, told: &mut (String, u64)) -> Result<()> {
    // 窓口がいなくなっていれば知らせない(次の窓口には、人が送ったときの要約に出る)
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return Ok(()) };
    let from = if told.0 == desk { told.1 } else { 0 };
    let (c, d) = (core.clone(), desk.clone());
    let made = tokio::task::spawn_blocking(move || {
        let mut store = c.lock();
        // もう読んでいるか、前の知らせをまだ渡せていなければ、足さない
        let Some((upto, text)) = store.arrived_since(&d, from)? else { return anyhow::Ok(None) };
        if store.wake_waiting(&d, only_arrived)? {
            return Ok(None);
        }
        Ok(Some((upto, store.wake(&d, crate::TASK_SENDER, text.into())?)))
    })
    .await??;
    if let Some((upto, status)) = made {
        *told = (desk, upto);
        let _ = core.changed.send(status);
        core.touch();
    }
    Ok(())
}

/// 知らせに並べるチケットの数
const MAX_IDS: usize = 20;

/// `ask` は、始める前に人に聞くことにしてあるもの(任せる範囲の表)
fn text(ready: &[Ticket], ask: &[String], causes: &[Cause], room: &str) -> String {
    let ids: Vec<&str> = ready.iter().take(MAX_IDS).map(|t| t.id.as_str()).collect();
    let more = if ready.len() > MAX_IDS { " ほか" } else { "" };
    let causes: Vec<&str> = causes.iter().map(|c| c.label()).collect();
    let may = match ask {
        [] => "どれも未着手(人が着手してよいと言ったもの)なので、聞かずに渡してよい。".into(),
        _ if ask.len() == ready.len() => {
            "任せる範囲の表で、始める前に人に聞くことにしてある。人に聞き、言われたことを --human に添えて渡す。".into()
        }
        _ => format!(
            "聞かずに渡してよいが、次のものは、任せる範囲の表で、始める前に人に聞くことにしてある(言われたことを --human に\
             添える):{}{}。",
            ask.iter().take(MAX_IDS).map(String::as_str).collect::<Vec<_>>().join("・"),
            match ask.len().saturating_sub(MAX_IDS) {
                0 => String::new(),
                n => format!(" ほか {n} 件(人の言葉が要るものは、渡すときに本体が断って伝える)"),
            }
        ),
    };
    format!(
        "渡せるチケットが {} 件ある({}{more})。きっかけ:{}。\n{room}\n`garenne ticket leads` で材料を見て、続けて頼む(give)か、新しい\
         タスクリードを立てる(start)か、順番を待つかを決める。{may}並んでいる順に始める。\
         どこまで聞かずに進めてよいかは `garenne scope` で見る。",
        ready.len(),
        ids.join("・"),
        causes.join("、")
    )
}

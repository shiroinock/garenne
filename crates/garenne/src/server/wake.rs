//! 渡せるチケットがあるとき・ほかのセッションから報告・質問・知らせが届いたときに、窓口に知らせて起こす。
//!
//! 知らせには本体だけが付けられる印(`wake`)を付け、Claude Code の窓口には mod が中身を渡す。文は本体が作り、チケットの題や
//! 説明(ほかのセッションが書いた文)は入れない。起こしすぎないよう、きっかけを少しまとめ、前に起こしてから間を空ける(人が自分で
//! 書いた・選んだものは、待っている場面なので空けない)。ほかのセッションからのものは、読むべきものが届いたことだけを決まった1文で知らせ、送り手の
//! 書いた文は入れない(人の言葉と取り違えないように)。

use super::*;
use crate::store::only_arrived;
use crate::ticket::{Cause, Ticket, Woke};

/// 窓口を起こすきっかけを溜めて、まとめて知らせる
#[derive(Default)]
pub(super) struct Wake {
    /// (きっかけ, 前に起こしてからの間を空けないか)
    pending: Mutex<Vec<(Cause, bool)>>,
    bell: tokio::sync::Notify,
    /// 窓口に、ほかのセッションから報告・質問・知らせが届いた
    pub(super) reported: tokio::sync::Notify,
    /// クラウドに未依頼のものか、頼むのを取りやめたもので、まだ知らせていないものがある(どれかは、チケットの記録で決める)
    cloud: std::sync::atomic::AtomicBool,
    /// チケットが変わったので、クラウドに出すかを見直す
    pub(super) placing: tokio::sync::Notify,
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

    /// クラウドに未依頼のものと、取りやめたものを、知らせる
    pub(super) fn cloud(&self) {
        if !self.cloud.swap(true, std::sync::atomic::Ordering::SeqCst) {
            self.bell.notify_one();
        }
    }

    /// 渡せるチケットが、`before` から増えたか、`freed`(チケットを持つリードの手が空いた)なら、起こすきっかけにする
    pub(super) fn note(&self, before: &[String], after: &[String], cause: Cause, now: bool, freed: bool) {
        self.placing.notify_one();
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
    let cloud = core.wake.cloud.load(std::sync::atomic::Ordering::SeqCst);
    // まとめて知らせたあとに、呼び鈴だけが残っていた
    if n == 0 && !cloud {
        return None;
    }
    let freed = pending.iter().any(|(c, _)| matches!(c, Cause::Freed | Cause::Room));
    // 渡せるものと、まだ知らせていないものがあるか、前に起こした時刻
    let look = with_tickets(core, |t| {
        let ready: Vec<Ticket> = t.ready().into_iter().cloned().collect();
        Ok((ready.iter().any(|r| !t.woken(r)), t.withdrawn(), ready, t.last_woke()))
    });
    let turns = async {
        if !cloud {
            return Ok((Vec::new(), 0, 0));
        }
        let limits = crate::cloud::Limits::load()?;
        // 並べるのは、まだ知らせていないものだけ(1つのチケットにつき、番になったときと、時間を過ぎたときの1度ずつ)
        let turns = with_tickets(core, move |t| {
            let all = t.late(crate::store::now_ms(), limits.remind_ms());
            let (told, new): (Vec<_>, Vec<_>) = all.into_iter().partition(|x| t.told_turn(x));
            Ok((new, told.len()))
        });
        let (new, told) = turns.await?;
        anyhow::Ok((new, told, limits.remind_minutes))
    };
    let settled = async {
        finish_telling(core).await?;
        let (fresh, withdrawn, ready, last) = look.await?;
        // 設定などが読めなくても、手元に渡せるもののことは知らせる
        let (turns, told, limit) = turns.await.unwrap_or_else(|e| {
            eprintln!("garenne: クラウドに頼むチケットを、メインエージェントに知らせられない: {e:#}");
            Default::default()
        });
        // 手元のリードに渡せるもののことも知らせるか
        let mut local = withdrawn || n > 0 && !ready.is_empty() && (fresh || freed);
        if !local && turns.is_empty() {
            return Ok(None);
        }
        // 窓口がいなければ、できるまで待つ
        let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return Ok(Some(Duration::ZERO)) };
        // 前の知らせをまだ渡せていなければ、足さない(窓口は、読んだときの様子を見て決めるので)
        let (c, d) = (core.clone(), desk.clone());
        if tokio::task::spawn_blocking(move || c.lock().wake_waiting(&d, |body| !only_arrived(body))).await?? {
            // 余裕ができたことは、前の知らせの「始めない」と食い違うので、渡ってから知らせる
            // クラウドに未依頼のことと、取りやめたことも、残らず伝える
            let again = !turns.is_empty() || withdrawn || pending.iter().any(|(c, _)| *c == Cause::Room);
            return Ok(again.then_some(Duration::ZERO));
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
        let only_room = causes == [Cause::Room] && !withdrawn;
        // 待つあいだに、窓口が自分で余裕があるのを見た
        local &= !(only_room && agents.is_empty());
        if local {
            agents.extend(ready.iter().map(|t| t.spare.unwrap_or(crate::session::Agent::Claude)));
        } else {
            agents.clear();
        }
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
        local &= !(can.is_empty() && only_room);
        if !local && turns.is_empty() {
            return Ok(None);
        }
        let room = match can.first() {
            _ if !local => String::new(),
            Some((_, text)) => {
                let names: Vec<_> = can.iter().map(|(a, _)| *a).collect();
                format!("いまは、{} で新しいタスクリードを始める余裕がある({text})。", names.join("と "))
            }
            None => {
                causes.retain(|c| *c != Cause::Room);
                cannot.swap_remove(0)
            }
        };
        let mut body = Vec::new();
        if local {
            body.push(text(&ready, &to_ask(core, &ready).await?, &causes, withdrawn, &room));
            body.extend(undecided_text(&ready));
        } else {
            // 知らせていないものを、知らせたと書かない
            seen.clear();
            causes.clear();
        }
        if !turns.is_empty() {
            let ids: Vec<String> = turns.iter().map(|t| t.0.clone()).collect();
            let all =
                with_tickets(core, move |ts| ids.iter().map(|id| ts.get(id).cloned()).collect::<Result<Vec<_>>>());
            body.push(cloud_text(&turns, &to_ask(core, &all.await?).await?, limit, told));
        }
        let body = body.join("\n\n");
        let ready = if local { ready } else { Vec::new() };
        let once = format!("{} wake", crate::store::now_ms());
        let woke = Woke { withdrawn, ..Woke::of(&desk, causes, &ready, turns, once.clone()) };
        // 印を残せなければ、知らせない
        keep_file(telling_file(core), serde_json::to_vec(&woke)?).await?;
        let c = core.clone();
        let put = move || c.lock().wake(&desk, crate::TASK_SENDER, body, Some(once));
        let status = tokio::task::spawn_blocking(put).await??;
        seen.into_iter().for_each(|(a, ok)| told_room(core, a, ok));
        let _ = core.changed.send(status);
        core.touch();
        with_tickets(core, move |t| t.woke(woke)).await?;
        anyhow::Ok(None)
    };
    let wait = settled.await.unwrap_or_else(|e| {
        eprintln!("garenne: 渡せるチケットをメインエージェントに知らせられない: {e:#}");
        None
    });
    if wait.is_none() {
        core.wake.pending.lock().unwrap_or_else(|e| e.into_inner()).drain(..n);
        // 知らせられなかったものがあれば、次に見直したときに、また頼まれる
        if cloud {
            core.wake.cloud.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
    wait
}

/// 知らせかけている回の、印と中身。知らせを置く前に残す(`waits` の `tell_and_keep` と同じ)
fn telling_file(core: &Core) -> PathBuf {
    core.data_dir.join("wake-telling.json")
}

/// 知らせを置いてから、知らせたと記録するまでに本体が落ちたか、記録し損ねていれば、いま記録する(同じことを、重ねて知らせないように)
async fn finish_telling(core: &Arc<Core>) -> Result<()> {
    let (c, file) = (core.clone(), telling_file(core));
    let left = tokio::task::spawn_blocking(move || {
        let text = match std::fs::read(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        // 書きかけは残らない(置き換えて書く)。読めないのは、ほかの版のもの
        let Ok(w) = serde_json::from_slice::<Woke>(&text) else { return Ok(None) };
        let Some(once) = &w.once else { return Ok(None) };
        // 受け取り箱を読めなければ、置いていないとみなす(重なるほうが、知らせないよりよい)
        let placed = c.lock().has_once(&w.to, once).unwrap_or(false);
        anyhow::Ok(placed.then_some(w))
    });
    let Some(w) = left.await?? else { return Ok(()) };
    with_tickets(core, move |t| if t.last_once() == w.once.as_deref() { Ok(()) } else { t.woke(w) }).await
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
        Ok(Some((upto, store.wake(&d, crate::TASK_SENDER, text.into(), None)?)))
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

/// 始める前に人に聞くことにしてあるもの(任せる範囲の表)
async fn to_ask(core: &Arc<Core>, all: &[Ticket]) -> Result<Vec<String>> {
    let mut ask = Vec::new();
    for t in all {
        if scope_of(core, crate::scope::Kind::StartTodo, &t.repo).await? == crate::scope::Level::Ask {
            ask.push(t.id.clone());
        }
    }
    Ok(ask)
}

fn listed<'a>(ids: impl ExactSizeIterator<Item = &'a str>) -> String {
    let more = if ids.len() > MAX_IDS { " ほか" } else { "" };
    format!("{}{more}", ids.take(MAX_IDS).collect::<Vec<_>>().join("・"))
}

/// 渡せるもののうち、どこでできるかが決まれば、クラウドに出せるかもしれないもの(非公開のリポジトリのものは、決めても変わらないので
/// 入れない)
fn undecided_text(ready: &[Ticket]) -> Option<String> {
    let open = |t: &&Ticket| t.stay.as_ref().is_some_and(|s| s.kind == crate::cloud::StayKind::Undecided);
    let ids: Vec<&str> = ready.iter().filter(open).map(|t| t.id.as_str()).collect();
    (!ids.is_empty()).then(|| {
        format!(
            "このうち、どこでできるかが決まっていないチケットが {} 件ある({})。Linux だけで試せるなら \
             `garenne ticket edit <ID> --place anywhere`、この Mac が要るなら `--place mac` を付ける。分からなければ付けない。",
            ids.len(),
            listed(ids.iter().copied())
        )
    })
}

/// クラウドに未依頼のもので、まだ知らせていないもの。Mac の空きとは関わりなく知らせる。`told` は、前に知らせて、まだ残っている数
fn cloud_text(turns: &[crate::ticket::Turn], ask: &[String], limit: u64, told: usize) -> String {
    let ids: Vec<&str> = turns.iter().map(|t| t.0.as_str()).collect();
    let mut s = format!(
        "クラウドに未依頼のチケットが {} 件ある({})。この Mac の空きは待たなくてよい。`garenne ticket cloud <ID>` で出る文を、クラウドの\
         新しいセッションに頼み、`garenne ticket cloud <ID> --sent <セッションの番号> --branch <ブランチ>` で書く(書くまで、未依頼のまま\
         残る)。頼まないなら `garenne ticket cloud <ID> --back --why <わけ>` で手元に戻す。",
        ids.len(),
        listed(ids.iter().copied())
    );
    if told > 0 {
        s.push_str(&format!("ほかに、前に知らせたものが {told} 件残っている(`garenne ticket leads` で見る)。"));
    }
    let late: Vec<&str> = turns.iter().filter(|t| t.2).map(|t| t.0.as_str()).collect();
    if !late.is_empty() {
        s.push_str(&format!("{} は、クラウドに未依頼のまま {limit} 分を過ぎている。", listed(late.iter().copied())));
    }
    if !ask.is_empty() {
        s.push_str(&format!(
            "次のものは、任せる範囲の表で、始める前に人に聞くことにしてある(言われたことを、頼む文を取るときと --sent のときに、--human に添える):{}。",
            listed(ask.iter().map(String::as_str))
        ));
    }
    s
}

/// `ask` は、始める前に人に聞くことにしてあるもの(任せる範囲の表)
fn text(ready: &[Ticket], ask: &[String], causes: &[Cause], withdrawn: bool, room: &str) -> String {
    let ids: Vec<&str> = ready.iter().take(MAX_IDS).map(|t| t.id.as_str()).collect();
    let more = if ready.len() > MAX_IDS { " ほか" } else { "" };
    let mut causes: Vec<&str> = causes.iter().map(|c| c.label()).collect();
    causes.extend(withdrawn.then_some("クラウドに頼むのを取りやめた"));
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

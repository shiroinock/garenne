//! セッションの役を付ける・外す・移す。

use super::*;

/// 役を付ける・外す・移す
pub(super) async fn set_role(
    core: &Arc<Core>,
    id: String,
    role: Option<crate::session::Role>,
    relaunch: bool,
    from: Option<String>,
) -> Result<Response> {
    let mut in_my_task = false;
    // セッションの中から変えられるのは窓口だけで、ほかのセッションのリード・実装の役を付ける・外すことだけ。
    // 窓口の役そのものを動かす(付ける・外す・移す)のは人だけ(エージェントが窓口を取り違えて動かさないように)
    if let Some(me) = &from {
        use crate::session::Role;
        if matches!(role, Some(Role::Desk)) {
            bail!("窓口は人が付ける。セッションの中からは付けられない");
        }
        if me == &id {
            bail!("自分の役は、セッションの中からは変えられない");
        }
        let (mine, theirs) = with_sessions(core, {
            let (me, id) = (me.clone(), id.clone());
            move |s, _| Ok((s.get(&me).and_then(|r| r.role), s.get(&id).and_then(|r| r.role)))
        })
        .await?;
        // 呼び手がリードのタスクの中のセッションか(鍵の中で、リードの決まりを確かめ直すのに使う)
        let (me2, id2) = (me.clone(), id.clone());
        in_my_task = with_tasks(core, move |t| {
            Ok(t.of_session(&me2).is_some_and(|task| {
                task.lead.as_deref() == Some(me2.as_str()) && task.sessions.iter().any(|s| s == &id2)
            }))
        })
        .await?;
        // リードは、自分のタスクの中のセッションに、実装の役を付ける・外すことだけできる(タスクの外には
        // 付けられない。レビューの役は、読むだけの道具で立て直すので、人が頼む)
        if mine == Some(Role::Lead) {
            lead_may_set_role(core, me, &id, role, theirs).await?;
        } else if mine != Some(Role::Desk) {
            bail!("ほかのセッションの役を変えられるのは、窓口・人・そのタスクのリードだけ");
        }
        if theirs == Some(Role::Desk) {
            bail!("窓口の役は人が外す。セッションの中からは外せない");
        }
    }
    let rec = with_sessions(core, {
        let id = id.clone();
        move |s, _| s.get(&id).cloned().with_context(|| format!("本体が知らないセッション: {id}"))
    })
    .await?;
    // レビューの役は、読むだけの道具で立てたものにだけ付く。付ける・外すのに、道具の縛りを変える立て直しが要る
    if let Some(res) = review_switch(core, &rec, role, relaunch, from.is_some()).await? {
        return Ok(res);
    }
    // 持ち手で動いているものにだけ付ける(エージェントが自分で終わったものに、窓口を移さないように)
    if role.is_some() && !rec.stopped && !agent_running(core, &rec).await? {
        bail!("持ち手で動いていないセッションには役を付けられない: {id}");
    }
    // リードからの頼みは、片付けと重ならないよう枠の鍵を持ち、書き込む直前に、相手が今もリードのタスクの
    // 中かを確かめ直す
    let _slots = match &from {
        Some(me) if in_my_task => {
            let g = core.slots.lock().await;
            let (me2, id2) = (me.clone(), id.clone());
            in_my_task = with_tasks(core, move |t| {
                Ok(t.of_session(&me2).is_some_and(|task| {
                    task.lead.as_deref() == Some(me2.as_str()) && task.sessions.iter().any(|s| s == &id2)
                }))
            })
            .await?;
            Some(g)
        }
        _ => None,
    };
    let target = id.clone();
    let caller = from.clone();
    let (prev, unassigned) = with_sessions(core, move |s, _| {
        let prev = s.get(&id).and_then(|r| r.role);
        // 窓口からの頼みは、書き込むのと同じ鍵の中で確かめ直す(上で確かめてから、持ち手に聞くあいだに、人が
        // 窓口を移したかもしれないので)
        if let Some(me) = &caller {
            use crate::session::Role;
            let mine = s.get(me).and_then(|r| r.role);
            if mine != Some(Role::Desk) && mine != Some(Role::Lead) {
                bail!("ほかのセッションの役を変えられるのは、窓口・人・そのタスクのリードだけ");
            }
            if mine == Some(Role::Lead) && prev.is_some_and(|p| p != Role::Implement) {
                bail!("リードが変えられるのは、実装の役か役の無いセッションだけ");
            }
            if mine == Some(Role::Lead) && !matches!(role, None | Some(Role::Implement)) {
                bail!("リードが付けられるのは実装の役だけ");
            }
            if mine == Some(Role::Lead) && !in_my_task {
                bail!("リードが役を変えられるのは、自分のタスクの中のセッションだけ");
            }
            if prev == Some(Role::Desk) {
                bail!("窓口の役は人が外す。セッションの中からは外せない");
            }
        }
        Ok((prev, s.set_role(&id, role)?))
    })
    .await?;
    // ふつうの付け替えが通ったら、残っていた立て直しの頼みは捨てる(あとで立て直したときに、この役を上書きしない)
    core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(&target);
    let mut left = unassigned.clone().into_iter().collect::<Vec<_>>();
    if prev == Some(crate::session::Role::Desk) && role != Some(crate::session::Role::Desk) {
        left.push(target);
    }
    requeue_left_desk(core, left).await;
    Ok(Response { ok: true, unassigned, ..Default::default() })
}

/// リード `me` が、セッション `id` の役を `role` にしてよいか:`me` が開いているタスクのリードで、`id` がその
/// タスクの中のセッション、変えるのは実装の役を付ける・外すことだけ
pub(super) async fn lead_may_set_role(
    core: &Arc<Core>,
    me: &str,
    id: &str,
    role: Option<crate::session::Role>,
    theirs: Option<crate::session::Role>,
) -> Result<()> {
    use crate::session::Role;
    if !matches!(role, None | Some(Role::Implement)) {
        bail!("リードが付けられるのは実装の役だけ(レビューは `--role review` で立てる。リードと窓口は人が付ける)");
    }
    if !matches!(theirs, None | Some(Role::Implement)) {
        bail!("リードが変えられるのは、実装の役か役の無いセッションだけ");
    }
    let (me2, id2) = (me.to_string(), id.to_string());
    let ok = with_tasks(core, move |t| {
        Ok(t.of_session(&me2)
            .is_some_and(|task| task.lead.as_deref() == Some(me2.as_str()) && task.sessions.iter().any(|s| s == &id2)))
    })
    .await?;
    if !ok {
        bail!("リードが役を変えられるのは、自分のタスクの中のセッションだけ");
    }
    Ok(())
}

/// レビューの役を付ける・外す頼みのうち、立て直しの要るもの。シェルのペインのものは、ラッパーに立て直しを頼んで
/// 答えを返す(役は立て直したときに付く)。立て直しの要らないもの(レビューの役に関わらない、本体が読むだけで
/// 立てたものから外す)は None を返し、ふつうに付ける。立て直せないものは断る
pub(super) async fn review_switch(
    core: &Arc<Core>,
    rec: &crate::session::SessionRec,
    role: Option<crate::session::Role>,
    relaunch: bool,
    inside: bool,
) -> Result<Option<Response>> {
    use crate::session::{Agent, Role};
    let id = &rec.id;
    // 立て直しの途中は、どの役の付け替えも断る(立て直したときに付く役と、食い違わないように)。ラッパーが取りに
    // 来ないまま残ったもの(本物が SIGTERM で終わらない、など)は、しばらくしたら頼み直せる
    if core
        .relaunch
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .is_some_and(|p| crate::store::now_ms() < p.asked_ms + RELAUNCH_HOLD_MS)
    {
        bail!("{id} は立て直しの途中。済んでから頼み直す");
    }
    // 道具の縛り(立てたときに決まる)が、付ける役と合わないときだけ、立て直しが要る
    let want = role == Some(Role::Review);
    if want == rec.read_only {
        return Ok(None);
    }
    let to_review = want;
    if inside {
        bail!("レビューの役の付け外しは、立て直しが要るので人が頼む。セッションの中からは頼めない");
    }
    if rec.stopped {
        bail!("止まったセッションには役を付けられない: {id}");
    }
    if to_review && rec.agent != Agent::Claude {
        bail!("レビューの役を付けられるのは Claude Code だけ(Codex には、知らせの中身を渡す道が無い): {id}");
    }
    if !rec.pane {
        // 本体が読むだけで立てたものは、外すこともできない(外すと mod がふつうの声かけをするが、`garenne inbox` を
        // 呼べないので、知らせが済まないまま残る)
        if to_review {
            bail!(
                "本体が立てたセッションは、まだ立て直せない。`garenne start claude --role review` で、読むだけで立てる: {id}"
            );
        }
        bail!("読むだけで立てたセッションは、レビューの役を外せない(道具が絞られたままなので)。止めて立て直す: {id}");
    }
    let tools = if to_review { "読むだけの道具(Read・Grep・Glob)" } else { "普段の道具" };
    if !relaunch {
        bail!(
            "{id} は立て直しが要る(今のエージェントを止め、同じ会話を{tools}で resume する)。よければ --relaunch を付けて頼み直す"
        );
    }
    if !rec.relaunchable {
        bail!(
            "{id} のラッパーは立て直しを受けられない(前の版の garenne で立てた)。エージェントを終えて、立て直してから頼む"
        );
    }
    if rec.conversation.is_none() {
        bail!("{id} の会話の ID が届いていないので、立て直せない");
    }
    let pid = rec.wrapper_pid.with_context(|| format!("{id} のラッパーの PID が無い"))?;
    // PID が使い回されていないか(届け出のときと同じプロセスか)。ラッパーでないプロセスは SIGUSR1 で終わるので
    if rec.wrapper_start.is_none() || process_start(pid) != rec.wrapper_start {
        bail!("{id} のラッパーが見つからない(PID {pid} は、届け出たときのプロセスでない)");
    }
    if !agent_running(core, rec).await? {
        bail!("持ち手で動いていないセッションは立て直せない: {id}");
    }
    // 待っている(idle)と分かっているときだけ止める(ターンや問いを途中で切らないように。分からないときも止めない)
    let idle = pty_list(core, &rec.pty_sock)
        .await
        .and_then(|l| l.into_iter().find(|i| i.id == rec.pty))
        .and_then(|i| i.status)
        .is_some_and(|st| st.state == "idle");
    if !idle {
        bail!("{id} が待っている(idle)と分からない(動いているか、人の答えを待っている)。止まってから頼み直す");
    }
    {
        // 頼みは1つずつ(前の立て直しが済む前に重ねると、前の立て直しが後の頼みを使い切ってしまうので)。
        // ラッパーが取りに来ないまま残ったもの(本物が SIGTERM で終わらない、など)は、しばらくしたら上書きする
        let mut pending = core.relaunch.lock().unwrap_or_else(|e| e.into_inner());
        if pending.get(id).is_some_and(|p| crate::store::now_ms() < p.asked_ms + RELAUNCH_HOLD_MS) {
            bail!("{id} は立て直しの途中。済んでから頼み直す");
        }
        pending.insert(id.clone(), Relaunch { role, started_ms: rec.started_ms, asked_ms: crate::store::now_ms() });
    }
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGUSR1) } != 0 {
        let e = std::io::Error::last_os_error();
        core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        bail!("{id} のラッパーに立て直しを頼めない: {e}");
    }
    Ok(Some(Response { ok: true, session: Some(id.clone()), relaunching: true, ..Default::default() }))
}

/// 窓口から外れた Codex のセッションに、済んでいない知らせがあれば声かけを積む(窓口のあいだは積まず、外れたあとは
/// 済んでいない知らせが無い状態から届いたときにしか積まないので、ここで積まないと、知らせが残ったまま止まる)
pub(super) async fn requeue_left_desk(core: &Arc<Core>, ids: Vec<String>) {
    let Some(bin) = core.codex.clone() else { return };
    for id in ids {
        let c = core.clone();
        let got = tokio::task::spawn_blocking(move || {
            let mut store = c.lock();
            let st = store.status(&id)?;
            let thread = if st.arrived > st.read { store.codex_thread(&id)? } else { None };
            anyhow::Ok(thread.map(|t| (id, t)))
        })
        .await;
        match got {
            Ok(Ok(Some((id, thread)))) => core.queue.push(bin.clone(), id, thread),
            Ok(Ok(None)) => {}
            Ok(Err(e)) => eprintln!("garenne: 窓口から外れたセッションの知らせを確かめられない: {e:#}"),
            Err(e) => eprintln!("garenne: 窓口から外れたセッションの知らせを確かめられない: {e}"),
        }
    }
}

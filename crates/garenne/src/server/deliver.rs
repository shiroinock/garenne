//! 知らせの受け渡しと、宛て先の決め方。

use super::*;

/// タスクのことを知らせる先:タスクのリード(今もリードの役で、動いているもの)、いなければ窓口
pub(super) async fn contact(core: &Arc<Core>, t: &crate::task::TaskRec) -> Option<String> {
    if let Some(l) = contact_lead(core, t).await {
        return Some(l);
    }
    let desk = holder_of(core, crate::session::Role::Desk).await.ok();
    if desk.is_none() {
        eprintln!("garenne: タスク {} のことを知らせる先(タスクリードかメインエージェント)が無い", t.id);
    }
    desk
}

/// タスクのことを `to` に知らせる。知らせられたか
pub(super) async fn tell(
    core: &Arc<Core>,
    t: &crate::task::TaskRec,
    to: &str,
    kind: crate::proto::Kind,
    body: String,
) -> bool {
    match core_notify(core, to.to_string(), kind, body).await {
        Ok(()) => true,
        Err(e) => {
            eprintln!("garenne: タスク {} のことを {to} に知らせられない: {e:#}", t.id);
            false
        }
    }
}

/// 同じく、印 `once` を付けて知らせる(同じ印のものがもう届いていれば、重ねない)
pub(super) async fn tell_once(
    core: &Arc<Core>,
    t: &crate::task::TaskRec,
    to: &str,
    body: String,
    once: String,
) -> bool {
    match core_notify_once(core, to, crate::proto::Kind::Info, body, once).await {
        Ok(()) => true,
        Err(e) => {
            eprintln!("garenne: タスク {} のことを {to} に知らせられない: {e:#}", t.id);
            false
        }
    }
}

/// 本体から、印 `once` を付けて知らせを置く(同じ印のものがもう届いていれば、重ねない)
pub(super) async fn core_notify_once(
    core: &Arc<Core>,
    to: &str,
    kind: crate::proto::Kind,
    body: String,
    once: String,
) -> Result<()> {
    let op = Op::Notify { to: to.into(), kind, body, answer: None, ticket: None, about: None, once: Some(once) };
    let req = Request {
        v: proto::VERSION,
        from: Some(crate::TASK_SENDER.into()),
        data: None,
        from_dir: None,
        via: Default::default(),
        op,
    };
    let c = core.clone();
    tokio::task::spawn_blocking(move || answer(&c, req)).await?.map(drop)
}

/// 窓口でないところが聞いたことに人が答えたのを、窓口にも知らせる。`knows` は、答えがもう届いているセッション。
/// 窓口を起こさないよう、ふつうの知らせ(info)にし、窓口に中身を渡す印も付けない。知らせられなくても、答えは記録にあり、聞いた側には
/// 別に届くので、やり直さない
pub(super) async fn tell_desk(
    core: &Arc<Core>,
    a: &crate::ask::Answer,
    task: Option<(&str, &str)>,
    knows: Option<&str>,
) {
    if !a.from_human() {
        return;
    }
    // 人の言葉を伝えただけのものは、人が見たとは限らない(エージェントが印を動かせることにもなる)
    if a.screen || a.by.is_none() {
        super::questions::touched(core, crate::since::Thing::Ask(a.ask.clone())).await;
    }
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return };
    // 窓口が聞いた・窓口が人の言葉を伝えた・リードの代わりに窓口に届いたものは、もう知っている
    if knows == Some(desk.as_str()) || a.by.as_ref() == Some(&desk) {
        return;
    }
    let (c, body) = (core.clone(), a.desk_notice(task));
    let put = tokio::task::spawn_blocking(move || c.lock().echo(&desk, crate::TASK_SENDER, body)).await;
    match put.map_err(Into::into).flatten() {
        Ok(status) => {
            let _ = core.changed.send(status);
            core.touch();
        }
        Err(e) => eprintln!("garenne: {} に人が答えたことをメインエージェントに知らせられない: {e:#}", a.ask),
    }
}

/// 本体から知らせを置く(送り手は `TASK_SENDER`)
pub(super) async fn core_notify(core: &Arc<Core>, to: String, kind: crate::proto::Kind, body: String) -> Result<()> {
    core_notify_as(core, crate::TASK_SENDER, to, kind, body, None).await.map(drop)
}

/// 本体から、`from` を送り手として知らせを置く(`answer` は、人が画面で答えた質問の ID)。置いたあとの、宛て先の
/// 知らせの様子を返す
pub(super) async fn core_notify_as(
    core: &Arc<Core>,
    from: &str,
    to: String,
    kind: crate::proto::Kind,
    body: String,
    answered: Option<String>,
) -> Result<Option<proto::Status>> {
    let c = core.clone();
    let op = Op::Notify { to, kind, body, answer: answered, ticket: None, about: None, once: None };
    let req =
        Request { v: proto::VERSION, from: Some(from.into()), data: None, from_dir: None, via: Default::default(), op };
    Ok(tokio::task::spawn_blocking(move || answer(&c, req)).await??.status)
}

/// 呼び手 `from` からの知らせを、どのチケットのことかを付けて置く
pub(super) async fn notify_from(
    core: &Arc<Core>,
    v: u32,
    from: Option<String>,
    to: String,
    kind: crate::proto::Kind,
    body: String,
    ticket: Option<String>,
) -> Result<Response> {
    let (about, ticket, hint) = super::tickets::link_notice(core, &from, kind, ticket).await?;
    let (c, dest) = (core.clone(), to.clone());
    let req = Request {
        v,
        from,
        data: None,
        from_dir: None,
        via: Default::default(),
        op: Op::Notify { to, kind, body, answer: None, ticket: ticket.clone(), about, once: None },
    };
    let res = tokio::task::spawn_blocking(move || answer(&c, req)).await??;
    let stage = super::tickets::stage_of(core, Some(&dest)).await;
    Ok(Response { ticket, hint, stage, ..res })
}

/// タスクのリードが、今もリードの役で動いていれば、その ID
pub(super) async fn contact_lead(core: &Arc<Core>, t: &crate::task::TaskRec) -> Option<String> {
    let l = t.lead.clone()?;
    let l2 = l.clone();
    let r = with_sessions(core, move |s, _| Ok(s.get(&l2).cloned())).await.ok()??;
    (!r.stopped && r.role == Some(crate::session::Role::Lead) && !matches!(agent_running(core, &r).await, Ok(false)))
        .then_some(l)
}

/// 配達の表:セッション `me` の上(報告・質問の宛て先)。タスクの中のセッションならそのタスクのリード、タスクの
/// リードなら親のタスクのリード(親が無ければ窓口)、タスクの外なら窓口。宛て先のリードが動いていなければ窓口
/// タスクを2つ持つセッションなら、`ticket` か、いるフォルダのタスクで決める
pub(super) async fn up_of(
    core: &Arc<Core>,
    me: &str,
    kind: crate::proto::Kind,
    ticket: Option<&str>,
) -> Result<String> {
    let task = super::tickets::task_for_notice(core, me, kind, ticket).await?;
    up_from(core, me, task).await
}

/// 同じく、`task` の中から上
pub(super) async fn up_from(core: &Arc<Core>, me: &str, task: Option<crate::task::TaskRec>) -> Result<String> {
    let parent = task.as_ref().and_then(|t| t.parent.clone());
    let parent = with_tasks(core, move |t| Ok(parent.and_then(|p| t.get(&p).filter(|p| !p.closed).cloned()))).await?;
    let above = match &task {
        Some(t) if t.lead.as_deref() != Some(me) => Some(t.clone()),
        // 親も自分が持っていれば、自分には送らず、窓口に送る
        Some(_) => parent.filter(|p| p.lead.as_deref() != Some(me)),
        None => None,
    };
    if let Some(t) = above
        && let Some(l) = contact_lead(core, &t).await
    {
        return Ok(l);
    }
    holder_of(core, crate::session::Role::Desk).await.context("上に送る先(タスクリードかメインエージェント)が無い")
}

pub(super) fn need_from(from: &Option<String>, what: &str) -> Result<String> {
    from.clone().with_context(|| format!("{what}は、セッションからしか頼めない({} が無い)", crate::SESSION_ENV))
}

pub(super) fn answer(core: &Core, req: Request) -> Result<Response> {
    // 役は、知らせの記録の鍵を取る前に読む(セッションの記録の鍵と重ねて取らないように)
    let role_of = |id: &str| core.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(id).and_then(|r| r.role);
    // Peek には、見たセッションの役も添える(mod が、窓口かを知るため)
    let peek_role = match &req.op {
        Op::Peek { session } => role_of(session),
        _ => None,
    };
    // 窓口には、Codex のキューに声かけを積まない(人が次に送ったときに、要約を添える)
    let desk = match (&req.op, &req.from) {
        (Op::Notify { to, .. }, _) => role_of(to) == Some(crate::session::Role::Desk),
        (Op::TakeSummary, Some(me)) => role_of(me) == Some(crate::session::Role::Desk),
        _ => false,
    };
    // 会話の移った、前のタスクリードにも積まない(通知を移したときに、いまのタスクリードに積む)
    let moved = match &req.op {
        Op::Notify { to, .. } => core.tasks.lock().unwrap_or_else(|e| e.into_inner()).was_lead(to),
        _ => false,
    };
    // 読めないセッションに置くと、読まれないまま残るので断る
    if let Op::Notify { to, .. } = &req.op
        && let Some(name) = core.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(to).and_then(|r| r.cut_off())
    {
        bail!("{to} は作業環境 {name} で動いていて、garenne の通知を読めない。人が、ペインで直接話しかける");
    }
    let mut summary = None;
    // Codex のスレッドを、いまの会話として記録する(resume で同じ ID を引き直すため)
    let mut conversation: Option<(String, String)> = None;
    let mut began = None;
    let mut store = core.lock();
    // Codex のセッション宛てなら、知らせが届いたあとに積む先
    let mut queue: Option<(String, String)> = None;
    // 会話が替わって、要らなくなった声かけを消す先
    let mut tidy: Option<(String, String)> = None;
    // 受信箱を読んだセッションと、その会話
    let mut read: Option<(String, String)> = None;
    let (status, notices) = match req.op {
        Op::Notify { to, kind, body, answer, ticket, about, once } => {
            if body.len() > proto::MAX_BODY {
                bail!("本文が長すぎる({} バイトまで)", proto::MAX_BODY);
            }
            access::notify(req.from.as_deref(), kind)?;
            let from = req.from.unwrap_or_else(|| crate::HUMAN.into());
            let st = match once {
                Some(once) => store.notify_once(&to, &from, kind, body, once)?,
                None => store.notify(&to, &from, kind, body, answer, ticket, about)?,
            };
            // 窓口には、届いたことだけを決まった文で知らせて起こす(中身は窓口が自分で読む)
            if desk && crate::store::wakes(&to, &from, kind) {
                core.wake.reported.notify_one();
            }
            // 読まれていない知らせが無い状態から届いたときだけ積む(まとめて届いた知らせは、1回の inbox で読める。
            // 知らせごとに積むと、読むものの無いターンが続く)
            // 直前に積めなかったセッションには、次の知らせで積み直す(声かけが無いまま止まらないように)
            let first = st.arrived - st.read == 1;
            if !desk && !moved {
                queue =
                    store.codex_thread(&to)?.filter(|t| first || core.queue.failed(&to, t)).map(|t| (to.clone(), t));
            }
            (st, None)
        }
        Op::Peek { session } => {
            if !crate::valid_session_id(&session) {
                bail!("セッションの ID に使えない: {session:?}");
            }
            access::peek(req.from.as_deref(), &session)?;
            let (n, s) = store.peek_unread(&session)?;
            (s, Some(n))
        }
        Op::Inbox => {
            let me = need_from(&req.from, "inbox を読むの")?;
            let (n, s) = store.take_unread(&me)?;
            // 読むものが無かったときも消す(残っていた声かけで読みに来たなら、まだほかにも残っていることがある)
            read = store.codex_thread(&me)?.map(|t| (me, t));
            (s, Some(n))
        }
        Op::RegisterCodex { thread } => {
            if thread.is_empty()
                || thread.len() > 128
                || thread.starts_with('-')
                || thread.chars().any(|c| c.is_control())
            {
                bail!("Codex のスレッドの ID に使えない: {thread:?}");
            }
            let me = need_from(&req.from, "Codex の届け出")?;
            let before = store.codex_thread(&me)?.filter(|t| *t != thread);
            let st = store.register_codex(&me, &thread)?;
            tidy = before.map(|t| (me.clone(), t));
            began = Some(me.clone());
            conversation = Some((me.clone(), thread.clone()));
            // 読むものがあるか・窓口かは、下で動いていると覚えたあとに、作業スレッドが見る(ここで見たあとに届いた知らせを
            // 落とさないように)。読むものが無ければ、残っていた声かけを消す
            queue = Some((me, thread));
            (st, None)
        }
        Op::TakeSummary => {
            let me = need_from(&req.from, "要約を受け取るの")?;
            let (n, st) = store.peek_unread(&me)?;
            if desk {
                let mark = core.summarized.lock().unwrap_or_else(|e| e.into_inner()).get(&me).copied();
                if mark.is_none_or(|m| st.arrived > m) && !n.is_empty() {
                    summary = proto::summarize(&n);
                }
            }
            (st, None)
        }
        Op::SummaryShown { upto } => {
            let me = need_from(&req.from, "要約を渡した通知")?;
            let st = store.status(&me)?;
            let mut marks = core.summarized.lock().unwrap_or_else(|e| e.into_inner());
            let m = marks.entry(me).or_default();
            *m = (*m).max(upto.min(st.arrived));
            (st, None)
        }
        Op::Ack { upto } => {
            let me = need_from(&req.from, "通知を済ませるの")?;
            let st = store.ack(&me, upto)?;
            if st.arrived == st.read {
                read = store.codex_thread(&me)?.map(|t| (me, t));
            }
            (st, None)
        }
        Op::Shown { seqs } => {
            store.shown(&need_from(&req.from, "通知を渡したと伝えるの")?, &seqs).map(|s| (s, None))?
        }
        Op::Given { seqs } => {
            store.given(&need_from(&req.from, "通知を渡したと伝えるの")?, &seqs).map(|s| (s, None))?
        }
        Op::Interrupted => store.set_held(&need_from(&req.from, "割り込みの通知")?, true).map(|s| (s, None))?,
        Op::HumanLine => store.set_held(&need_from(&req.from, "人の送信の通知")?, false).map(|s| (s, None))?,
        Op::Follow { .. }
        | Op::NotifyRole { .. }
        | Op::NotifyUp { .. }
        | Op::Conversation { .. }
        | Op::Model { .. }
        | Op::Begun
        | Op::Since { .. }
        | Op::Subagents { .. }
        | Op::ScreenSocket
        | Op::TaskNew { .. }
        | Op::Tasks
        | Op::Task { .. }
        | Op::Here { .. }
        | Op::TaskAct { .. }
        | Op::Decide { .. }
        | Op::Ask { .. }
        | Op::Remind { .. }
        | Op::AskPermit { .. }
        | Op::ShowPermits { .. }
        | Op::RequestReview { .. }
        | Op::Withdraw { .. }
        | Op::Reply { .. }
        | Op::Asks
        | Op::Queue
        | Op::QueueRun { .. }
        | Op::QueueSent { .. }
        | Op::Decisions { .. }
        | Op::Ticket { .. }
        | Op::Scope { .. }
        | Op::AskRules
        | Op::Routine { .. }
        | Op::Start { .. }
        | Op::StartIn { .. }
        | Op::Environments
        | Op::Sessions
        | Op::Stop { .. }
        | Op::Adopt { .. }
        | Op::Release { .. }
        | Op::Relaunch
        | Op::RelaunchSession { .. }
        | Op::ResumeSession { .. }
        | Op::EndedLeads
        | Op::ResumeLead { .. }
        | Op::PauseTask { .. }
        | Op::ResumeTask { .. }
        | Op::SetRole { .. } => {
            unreachable!()
        }
    };
    drop(store);
    if let Some((me, thread)) = conversation {
        let mut sessions = core.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = sessions.set_conversation(&me, &thread)
            && sessions.get(&me).is_some()
        {
            eprintln!("garenne: 会話の ID を記録できない({me}): {e:#}");
        }
    }
    // 状態が変わったことを、follow している呼び手に流す(受け手がいなくても構わない)
    let _ = core.changed.send(status.clone());
    core.touch();
    if let Some(me) = began {
        let at = core.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(&me).map_or(0, |r| r.started_ms);
        core.queue.began(&me, at);
    }
    if let Some((session, thread)) = tidy {
        core.queue.tidy(session, thread);
    }
    if let Some((session, thread)) = read {
        core.queue.read(session, thread);
    }
    // Codex には、決まった文面の声かけを Codex 自身のキューに積む(PTY には打ち込まない。いつ取り出すかは
    // Codex が自分の本当の状態で決める)。積むのに失敗しても、知らせは記録にあり、画面に出るので、頼みは成功とする
    if let Some((session, thread)) = queue {
        match &core.codex {
            Some(_) => core.queue.push(session, thread),
            None => eprintln!("garenne: 本体の PATH に codex が無いので、リマインドを積めない({session})"),
        }
    }
    Ok(Response { ok: true, status: Some(status), notices, role: peek_role, summary, ..Default::default() })
}

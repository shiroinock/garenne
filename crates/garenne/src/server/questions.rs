//! エージェントが人に聞いたこと(`garenne ask`)への頼み:聞く・取り下げる・答える・一覧する。

use super::requests::request_review;
use super::tickets::link_ticket;
use super::*;
use crate::question::{PREFIX, Questions};

pub(super) async fn with_questions<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut Questions) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || {
        let res = f(&mut c.questions.lock().unwrap_or_else(|e| e.into_inner()));
        c.touch();
        res
    })
    .await?
}

/// 読むだけ(画面に、変わったと知らせない)
pub(super) async fn with_questions_read<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&Questions) -> T + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    Ok(tokio::task::spawn_blocking(move || f(&c.questions.lock().unwrap_or_else(|e| e.into_inner()))).await?)
}

/// 質問の ID か(タスクの、答えを待っていることの ID でなく)
pub(super) fn is_question(ask: &str) -> bool {
    ask.starts_with(PREFIX)
}

/// 聞くセッションと、聞くことの付く先
pub(super) struct Asker {
    pub me: String,
    pub role: Option<crate::session::Role>,
    /// ID と題
    pub task: Option<(String, String)>,
    pub ticket: Option<String>,
    pub hint: Option<String>,
}

pub(super) async fn asker(core: &Arc<Core>, from: &Option<String>, ticket: Option<String>) -> Result<Asker> {
    let me = need_from(from, "人に聞くの")?;
    let me2 = me.clone();
    let rec = with_sessions(core, move |s, _| Ok(s.get(&me2).cloned())).await?;
    let Some(rec) = rec.filter(|r| !r.stopped) else {
        bail!("{me} は、本体が知っている動いているセッションでない(答えを知らせる先が分からない)");
    };
    let task = super::tickets::task_for(core, &me, ticket.as_deref()).await?.map(|t| (t.id, t.title));
    let (ticket, hint) = link_ticket(core, task.as_ref().map(|t| t.0.as_str()), ticket).await?;
    let which = super::tickets::which(core, &me, task.as_ref().map(|t| t.0.as_str())).await;
    Ok(Asker { me, role: rec.role, task, ticket, hint: super::tickets::both(which, hint) })
}

/// 人が `thing` に直に手を付けたので、そこまでのその出来事は読んだとする。できなくても、読んでいないまま残るだけなので、頼みは失敗に
/// しない
pub(super) async fn touched(core: &Arc<Core>, thing: crate::since::Thing) {
    let (dir, reading) = (core.data_dir.clone(), core.reading.clone());
    let mark = move || {
        let _one = reading.lock().unwrap_or_else(|e| e.into_inner());
        crate::since::touched(&dir, &thing).map(drop)
    };
    if let Err(e) = tokio::task::spawn_blocking(mark).await.map_err(Into::into).flatten() {
        eprintln!("garenne: 人が手を付けたものを、読んだとできない: {e:#}");
    }
}

/// 人がまだ読んでいない出来事を返す。`act` があれば、先に印を動かす
pub(super) async fn since_op(
    core: &Arc<Core>,
    act: Option<crate::since::MarkAct>,
    task: Option<String>,
    from: Option<String>,
) -> Result<Response> {
    let who = caller(core, &from).await?;
    access::see_unread(&who)?;
    if act.is_some() {
        access::mark_read(&who)?;
    }
    // 覚えるのは、人に返したものだけ(エージェントが何度見ても、人が見た一覧を忘れないように)
    let since = unread(core, act, task, who.human()).await?;
    Ok(Response { ok: true, since: Some(since), ..Default::default() })
}

/// 画面で1枚ずつ見せるもの。画面からの頼みは、人の頼み
pub(super) async fn slides(core: &Arc<Core>, act: Option<crate::since::MarkAct>) -> Result<crate::since::Unread> {
    Ok(crate::since::slides(&unread(core, act, None, false).await?))
}

/// 印を動かしてから(`act` があれば)、読んでいない出来事を読む。`list` なら、行の名前で指せるように、一覧を覚える
async fn unread(
    core: &Arc<Core>,
    act: Option<crate::since::MarkAct>,
    task: Option<String>,
    list: bool,
) -> Result<crate::since::Since> {
    // 聞けなければ、記録から分かる様子のまま出す
    let asks = asks(core).await.map(|(shown, _)| shown.into_iter().map(|a| a.id).collect());
    let asks = asks.inspect_err(|e| eprintln!("garenne: 人に出している質問を見られない: {e:#}")).ok();
    let (dir, reading) = (core.data_dir.clone(), core.reading.clone());
    let look = move || {
        let mut shown = reading.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = match act {
            Some(act) => crate::since::mark(&dir, &shown.resolve(act)?)?,
            None => crate::since::look(&dir)?,
        };
        if let Some(asks) = &asks {
            s.asked(asks);
        }
        s.only(task.as_deref());
        if list {
            s.list = Some(shown.add(crate::since::digest(&s, task.as_deref())));
        }
        Ok::<_, anyhow::Error>(s)
    };
    tokio::task::spawn_blocking(look).await?
}

pub(super) async fn question_op(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    let unchecked = crate::terms::check(&op, &core.data_dir).await?;
    let ok = || Response { ok: true, ..Default::default() };
    match op {
        Op::Asks => {
            let (shown, quiet) = asks(core).await?;
            Ok(Response { asks: Some(shown), quiet: Some(quiet), ..ok() })
        }
        Op::Ask { question, background, detail, blocks, choices, effects, ticket } => {
            let Asker { me, role, task, ticket, hint } = asker(core, &from, ticket).await?;
            let hint = super::tickets::both(hint, unchecked.clone());
            // 人にも見えるように、背景の頭に出す
            let background = super::tickets::both(unchecked, background);
            let of = ticket.clone();
            let q = with_questions(core, move |q| {
                q.add(&me, task, of, &question, (background, detail), blocks, &choices, &effects)
            })
            .await?;
            // 窓口は、画面で答えたときのほかは起こされないので、そう伝えられるよう役も返す
            Ok(Response { asks: Some(vec![q.ask()]), role, ticket, hint, ..ok() })
        }
        Op::AskPermit { draft, ticket } => super::permits::ask(core, draft, ticket, from, unchecked).await,
        Op::ShowPermits { ask } => super::permits::show(core, ask, from).await,
        Op::RequestReview { draft, print, ticket } => request_review(core, draft, print, ticket, from).await,
        Op::Withdraw { ask } => {
            let me = need_from(&from, "聞いたことを取り下げるの")?;
            with_questions(core, move |q| q.withdraw(&ask, &me)).await.map(|()| ok())
        }
        Op::Reply { ask, choice, text, said } => {
            let said = crate::ask::check_note(said)?;
            let who = crate::task::Answering { by: from, said, ..Default::default() };
            answer_question(core, ask, choice, text, who).await.map(|()| ok())
        }
        _ => unreachable!(),
    }
}

/// 聞いたことに答え、聞いたセッションに知らせる
pub(super) async fn answer_question(
    core: &Arc<Core>,
    ask: String,
    choice: String,
    text: Option<String>,
    who: crate::task::Answering,
) -> Result<()> {
    let id = ask.clone();
    let q = with_questions(core, move |q| q.get_open(&id).cloned()).await?;
    // 人に言われたことを伝えられるのは、窓口・そのタスクのリード・聞いたセッション自身
    let me = caller(core, &who.by).await?;
    let task = q.task.clone();
    let task = with_tasks(core, move |t| Ok(task.and_then(|i| t.get(&i).cloned()))).await?;
    access::answer_question(&me, &q.by, task.as_ref())?;
    super::permits::fresh(core, &q, &choice).await?;
    // 残っているマージの許しを取り消す(`recall`)。断られる答えでは取り消さず、受けるものは、答えより先に書く
    let again = (ask.clone(), choice.clone(), text.clone(), who.clone());
    with_questions_read(core, move |q| q.check(&again.0, &again.1, again.2, again.3).map(drop)).await??;
    with_tasks(core, crate::recall::by_answer).await?;
    let q = with_questions(core, move |q| q.answer(&ask, &choice, text, who)).await?;
    tell_askers(core).await;
    if let Some(a) = &q.answer {
        tell_desk(core, a, q.task.as_deref().zip(q.title.as_deref()), Some(&q.by)).await;
    }
    Ok(())
}

/// 答えたのに、まだ聞いたセッションに知らせていないものを知らせる(答えはもう記録してあるので、知らせられなければ、
/// 次の答えか、見張りの次の回か、本体が立ち上がり直したときにもう一度試す)
pub(super) async fn tell_askers(core: &Arc<Core>) {
    let _one = core.telling.lock().await;
    let Ok(left) = with_questions_read(core, |q| q.untold()).await else { return };
    for (q, a) in left {
        let to = q.by.clone();
        // 聞いたセッションが自分で人の言葉を記録したなら、もう知っている
        let upto = if a.by.as_ref() == Some(&to) {
            0
        } else {
            let on_screen = a.screen.then(|| q.id.clone());
            let kind = crate::proto::Kind::Info;
            match core_notify_as(core, crate::HUMAN, to.clone(), kind, q.notice(&a), on_screen).await {
                Ok(st) => st.map_or(0, |s| s.arrived),
                Err(e) => {
                    eprintln!("garenne: {} の答えを {to} に知らせられない: {e:#}", q.id);
                    continue;
                }
            }
        };
        let id = q.id.clone();
        if let Err(e) = with_questions(core, move |q| q.told(&id, crate::ask::AnswerTold { to, upto })).await {
            eprintln!("garenne: {} の答えを知らせたことを書けない: {e:#}", q.id);
        }
    }
}

/// 答えを待っている質問。聞いたセッションが終わっているものは出さない(答えを使う相手がいないので。同じ ID で
/// 再開すれば、また出る)。持ち手に聞けず、終わったか分からないものは出す
pub(super) async fn open_questions(core: &Arc<Core>) -> Result<Vec<crate::question::Question>> {
    let open = with_questions_read(core, |q| q.open().into_iter().cloned().collect::<Vec<_>>()).await?;
    let mut out = Vec::new();
    let mut live: std::collections::BTreeMap<String, Option<Vec<garenne_pty::proto::SessionInfo>>> = Default::default();
    for q in open {
        let by = q.by.clone();
        let Some(rec) = with_sessions(core, move |s, _| Ok(s.get(&by).cloned())).await? else { continue };
        if rec.stopped || (rec.pane && !wrapper_alive(&rec)) {
            continue;
        }
        if !live.contains_key(&rec.pty_sock) {
            let got = pty_list(core, &rec.pty_sock).await;
            live.insert(rec.pty_sock.clone(), got);
        }
        let ended = match pty_state(&rec, live[&rec.pty_sock].as_deref()).0 {
            "exited" | "gone" => true,
            // 持ち手が落ちてソケットのファイルだけが残ったもの(つなげない)は、終わっている
            "unknown" => UnixStream::connect(&rec.pty_sock).await.is_err(),
            _ => false,
        };
        if !ended {
            out.push(q);
        }
    }
    Ok(out)
}

/// タスクの動いているセッションが、人の答えを待っているか、答えをまだ知らされていないか(分からなければ、待っている
/// とみなす)。本体が自分で片付けるのを見送るのに使う
pub(super) async fn task_asking(core: &Arc<Core>, t: &crate::task::TaskRec) -> bool {
    let Ok(open) = open_questions(core).await else { return true };
    // 見せた commit がもうマージされていれば、レビューの答えは待たない
    // (もう終わったタスクのものも見る)
    let heads = with_tasks(core, |t| {
        let prs = t.all().flat_map(|t| &t.prs).filter(|p| p.state == crate::task::PrState::Merged);
        Ok(prs.filter_map(|p| p.head.clone()).collect::<std::collections::BTreeSet<_>>())
    });
    let Ok(heads) = heads.await else { return true };
    let merged = |q: &crate::question::Question| q.review.as_ref().is_some_and(|r| heads.contains(&r.head));
    let Ok(others) = open_tasks(core).await else { return true };
    // ほかの開いているタスクのことを聞いたものは、そちらが待つ。もう終わったタスクのことなら、聞いたセッションを
    // 止めると質問も消えるので、こちらが待つ
    let mine = |q: &crate::question::Question| match &q.task {
        Some(id) if *id == t.id => true,
        Some(id) if others.iter().any(|o| o.id == *id) => false,
        _ => t.sessions.contains(&q.by),
    };
    if open.iter().any(|q| mine(q) && !merged(q)) {
        return true;
    }
    let Ok(untold) = with_questions_read(core, |q| q.untold()).await else { return true };
    for (q, _) in untold.into_iter().filter(|(q, _)| mine(q)) {
        let by = q.by.clone();
        match with_sessions(core, move |s, _| Ok(s.get(&by).cloned())).await {
            Ok(Some(r)) if matches!(agent_running(core, &r).await, Ok(false)) => {}
            Ok(None) => {}
            _ => return true,
        }
    }
    false
}

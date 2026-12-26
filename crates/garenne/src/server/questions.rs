//! エージェントが人に聞いたこと(`garenne ask`)への頼み:聞く・取り下げる・答える・一覧する。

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

/// 質問の ID か(タスクの、答えを待っていることの ID でなく)
pub(super) fn is_question(ask: &str) -> bool {
    ask.starts_with(PREFIX)
}

pub(super) async fn question_op(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    let ok = || Response { ok: true, ..Default::default() };
    match op {
        Op::Asks => Ok(Response { asks: Some(asks(core).await?), ..ok() }),
        Op::Ask { question, background, choices } => {
            let me = need_from(&from, "人に聞くの")?;
            let me2 = me.clone();
            if !with_sessions(core, move |s, _| Ok(s.get(&me2).is_some_and(|r| !r.stopped))).await? {
                bail!("{me} は、本体が知っている動いているセッションでない(答えを知らせる先が分からない)");
            }
            let me2 = me.clone();
            let task =
                with_tasks(core, move |t| Ok(t.of_session(&me2).map(|t| (t.id.clone(), t.title.clone())))).await?;
            let q = with_questions(core, move |q| q.add(&me, task, &question, background, &choices)).await?;
            Ok(Response { asks: Some(vec![q.ask()]), ..ok() })
        }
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
    with_questions(core, move |q| q.answer(&ask, &choice, text, who)).await?;
    tell_askers(core).await;
    Ok(())
}

/// 答えたのに、まだ聞いたセッションに知らせていないものを知らせる(答えはもう記録してあるので、知らせられなければ、
/// 次の答えか、見張りの次の回か、本体が立ち上がり直したときにもう一度試す)
pub(super) async fn tell_askers(core: &Arc<Core>) {
    let _one = core.telling.lock().await;
    let Ok(left) = with_questions(core, |q| Ok(q.untold())).await else { return };
    for (q, a) in left {
        let to = q.by.clone();
        // 聞いたセッションが自分で人の言葉を記録したなら、もう知っている
        let upto = if a.by.as_ref() == Some(&to) {
            0
        } else {
            match core_notify_as(core, crate::HUMAN, to.clone(), crate::proto::Kind::Info, q.notice(&a)).await {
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
/// 再開すれば、また出る)
pub(super) async fn open_questions(core: &Arc<Core>) -> Result<Vec<crate::ask::Ask>> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || {
        let open: Vec<_> = {
            let q = c.questions.lock().unwrap_or_else(|e| e.into_inner());
            q.open().into_iter().cloned().collect()
        };
        let s = c.sessions.lock().unwrap_or_else(|e| e.into_inner());
        Ok(open.iter().filter(|q| s.get(&q.by).is_some_and(|r| !r.stopped)).map(|q| q.ask()).collect())
    })
    .await?
}

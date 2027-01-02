//! 人が決めた、タスクの中断と、その解除。決められるのは人で、メインエージェントは人の言葉を添えたときだけ頼める。
//!
//! 中断すると、タスクリードと、そのタスクのほかのエージェントを止め、ワークフローも進めない(人が 2027-01-02 に決めた)。先にタスクに
//! 記録するので、途中で失敗しても、まとめて戻すときに始まらず、エージェントも増えない([`crate::task::Tasks::join`])。解くのは、
//! タスクリードを続きから始められたあと(始められなければ、中断したまま)。止める・起動し直す・続きから始めることは、セッションごとに
//! 1つずつにする([`Hold`])。

use super::relaunch::{Hold, Place, get, resume_session};
use super::*;
use crate::session::SessionRec;
use crate::task::TaskRec;

const BUSY: &str = "タスクリードを始めている途中か、止めている途中なので、何もしていない。少し待って、もう一度頼む";

/// 会話が別のセッションに移っていれば付け替えてから、いまのタスクリードと、ほかの操作を待たせる予約
async fn hold_lead<'a>(core: &'a Arc<Core>, id: &str) -> Result<Option<(String, Hold<'a>)>> {
    let busy = super::follow::follow(core).await;
    let Some(lead) = open_task(core, id).await?.lead else { return Ok(None) };
    // 会話を続けているのは別のセッションなので、前のタスクリードを止めても、止まらない
    if busy.contains(&lead) {
        bail!(BUSY);
    }
    let one = Hold::new(core, &lead).await.context(BUSY)?;
    // 予約するまでに付け替わったか(予約しているあいだは、付け替わらない)
    if open_task(core, id).await?.lead.as_ref() != Some(&lead) {
        bail!(BUSY);
    }
    Ok(Some((lead, one)))
}

/// タスクを中断し、そのタスクのエージェントを全部止める
pub(super) async fn pause(
    core: &Arc<Core>,
    id: String,
    reason: Option<String>,
    human: Option<String>,
    from: Option<String>,
) -> Result<Response> {
    let (reason, human) = (crate::ask::check_note(reason)?, crate::ask::check_note(human)?);
    access::ticket_by_human(&caller(core, &from).await?, human.as_deref(), "タスクを中断する")?;
    // 作っている途中のタスクには、まだいない(ここで中断すると、そのあとにタスクリードが始まる)
    let (lead, _one) = hold_lead(core, &id)
        .await?
        .context("タスクリードがまだ始まっていないので、中断していない。少し待って、もう一度頼む")?;
    let t = open_task(core, &id).await?;
    let again = t.paused.is_some().then(|| "もう中断していたので、初めの記録のまま変えていない".to_string());
    let rec = get(core, &lead).await?;
    let going = agent_running(core, &rec).await;
    if matches!(going, Ok(true)) {
        can_go_on(&rec)?;
    }
    // 始めている途中のエージェントが、記録されるのを待つ(下で止めるものから漏れないように)
    let slots = tokio::time::timeout(HALT, core.slots.lock()).await;
    let slots = slots
        .context("ほかのセッションを始めるか片付けているところなので、中断していない。少し待って、もう一度頼む")?;
    let t = with_tasks(core, move |t| t.pause(&id, from, reason, human)).await?;
    drop(slots);
    let (mut hints, mut left) = (Vec::from_iter(again), Vec::new());
    let mut note = |who: &str, got: Result<Option<String>>| match got {
        Ok(hint) => hints.extend(hint),
        Err(e) => left.push(format!("{who}: {e:#}")),
    };
    let name = format!("タスクリード {}", rec.id);
    // 終わっているものは、どう終わったかの記録を変えない
    let got = match going {
        Ok(true) => halt_lead(core, &t, rec).await,
        Ok(false) => Ok(None),
        Err(e) => Err(e),
    };
    note(&name, got);
    for s in t.sessions.iter().filter(|s| t.lead.as_ref() != Some(*s)) {
        note(s, halt_member(core, s).await);
    }
    if !left.is_empty() {
        let hints = hints.iter().map(|h| format!("\n{h}")).collect::<String>();
        bail!("中断したことは記録したが、止められていないものがある。もう一度頼む\n- {}{hints}", left.join("\n- "));
    }
    let hint = hints.into_iter().fold(None, |all, h| super::tickets::both(all, Some(h)));
    Ok(Response { ok: true, tasks: Some(vec![t]), hint, ..Default::default() })
}

/// 動いているタスクリードを止めても、続きから始められるか。最初の頼みを受け取る前に止めると、会話が残らない
fn can_go_on(rec: &SessionRec) -> Result<()> {
    let resumes = !crate::adapter::Adapter::of(rec.agent).resume_args("x").is_empty();
    if !rec.pane && resumes && (rec.conversation.is_none() || rec.stage.is_some()) {
        bail!(
            "タスクリード {0} は、始まったばかりで、会話がまだ残っていない。いま止めると続きから始められないので、中断していない。少し待って、もう一度頼む(続きが要らなければ、`garenne stop {0}` のあとで中断する)",
            rec.id
        );
    }
    Ok(())
}

/// 止めるのを待つ長さ。
/// 時間で決めるわけ:PTY ホストが答えないと、止まったかを返せないまま待ち続ける。過ぎたらエラーにする
/// (中断の記録は残るので、まとめて戻すときには始まらない)
const HALT: Duration = Duration::from_secs(10);

/// 動いているセッション `rec` を止める。シェルのペインのものは止めず、ペインで終わらせるよう返す
async fn halt(core: &Arc<Core>, rec: &SessionRec) -> Result<Option<String>> {
    if rec.pane {
        return Ok(Some(format!("{} は、シェルのペインで動いている。止めていないので、ペインで終わらせる", rec.id)));
    }
    tokio::time::timeout(HALT, super::sessions::stop(core, rec.id.clone())).await.context("PTY ホストが答えない")??;
    Ok(rec.cut_off().map(|e| {
        format!(
            "{} は作業環境 {e} で動いている。この Mac の画面は閉じたが、作業は続いていることがあるので、そちらで止める",
            rec.id
        )
    }))
}

/// タスクリードでないエージェントを、動いていれば止める
async fn halt_member(core: &Arc<Core>, id: &str) -> Result<Option<String>> {
    let s = id.to_string();
    let Some(rec) = with_sessions(core, move |t, _| Ok(t.get(&s).filter(|r| !r.stopped).cloned())).await? else {
        return Ok(None);
    };
    let _one = Hold::new(core, id).await?;
    match agent_running(core, &rec).await? {
        true => halt(core, &rec).await,
        false => Ok(None),
    }
}

/// 動いているタスクリードを止める。同じタスクリードが持つ、ほかのタスクも止まるので、その名前を返す
async fn halt_lead(core: &Arc<Core>, t: &TaskRec, rec: SessionRec) -> Result<Option<String>> {
    let kept = halt(core, &rec).await?;
    if rec.pane {
        return Ok(kept);
    }
    let lead = rec.id;
    let own = t.id.clone();
    let others = with_tasks(core, move |t| {
        let other = |t: &&TaskRec| t.id != own && t.lead.as_deref() == Some(&lead) && t.paused.is_none();
        Ok(t.held(&lead).into_iter().filter(other).map(|t| format!("「{}」", t.title)).collect::<Vec<_>>())
    })
    .await?;
    let others =
        (!others.is_empty()).then(|| format!("同じタスクリードが持つ、ほかのタスクも止まった:{}", others.join("・")));
    Ok(super::tickets::both(kept, others))
}

/// 中断を解いて、タスクリードを会話の続きから始める。もう動いているか、`only` なら、解くだけ
pub(super) async fn resume(
    core: &Arc<Core>,
    id: String,
    human: Option<String>,
    only: bool,
    at: Place,
    from: Option<String>,
    exe: PathBuf,
) -> Result<Response> {
    let human = crate::ask::check_note(human)?;
    access::ticket_by_human(&caller(core, &from).await?, human.as_deref(), "タスクの中断を解く")?;
    let t = open_task(core, &id).await?;
    if t.paused.is_none() {
        let lead = t.lead.context("このタスクには、タスクリードがいない")?;
        bail!("タスク {id} は、中断していない。終わったタスクリードを続きから始めるなら `garenne resume {lead}`");
    }
    // 止めている途中に解いて、中断の記録が無いまま止まることのないように
    let (lead, one) = hold_lead(core, &id).await?.context("このタスクには、タスクリードがいない")?;
    let rec = get(core, &lead).await?;
    let going = agent_running(core, &rec).await;
    if only || going? {
        // 始めないなら、同じタスクリードが持つ、ほかのタスクの中断は解かない
        let ids = if only { vec![id] } else { of_lead(core, &lead).await? };
        lift(core, ids, from, human).await?;
        return Ok(Response {
            ok: true,
            session: Some(lead),
            hint: (!only).then(|| "タスクリードは、もう動いている。中断だけを解いた".into()),
            ..Default::default()
        });
    }
    drop(one);
    resume_session(core, lead, at, from, exe, None, human)
        .await
        .with_context(|| format!("始められなければ、`garenne task resume {id} --no-start` で、中断だけを解ける"))
}

/// `session` が入っている、中断しているタスク
pub(super) async fn of_member(core: &Arc<Core>, session: &str) -> Result<Option<String>> {
    let s = session.to_string();
    with_tasks(core, move |t| Ok(t.held(&s).into_iter().find(|t| t.paused.is_some()).map(|t| t.id.clone()))).await
}

/// `session` がタスクリードの、中断しているタスク
pub(super) async fn of_lead(core: &Arc<Core>, session: &str) -> Result<Vec<String>> {
    let s = session.to_string();
    with_tasks(core, move |t| {
        let paused = |t: &&TaskRec| t.paused.is_some() && t.lead.as_deref() == Some(&s);
        Ok(t.held(&s).into_iter().filter(paused).map(|t| t.id.clone()).collect())
    })
    .await
}

/// タスク `ids` の中断を解く。止めていたワークフローは、続きから進める
pub(super) async fn lift(core: &Arc<Core>, ids: Vec<String>, by: Option<String>, human: Option<String>) -> Result<()> {
    for id in ids {
        let (by, human) = (by.clone(), human.clone());
        let t = with_tasks(core, move |t| t.unpause(&id, by, human)).await?;
        kick_flow(core, t.id);
    }
    Ok(())
}

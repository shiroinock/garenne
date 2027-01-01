//! 人が決めた、タスクの中断と、その解除。決められるのは人で、メインエージェントは人の言葉を添えたときだけ頼める。
//!
//! 中断は、タスクに記録してから、タスクリードを止める(途中で失敗しても、まとめて戻すときに始まらないように)。解くのは、続きから
//! 始められたあと(始められなければ、中断したまま)。止める・起動し直す・続きから始めることは、タスクリードごとに1つずつにする([`Hold`])。

use super::relaunch::{Hold, Place, get, resume_session};
use super::*;
use crate::session::SessionRec;
use crate::task::TaskRec;

const BUSY: &str = "タスクリードを始めている途中か、止めている途中なので、何もしていない。少し待って、もう一度頼む";

/// タスクを中断し、タスクリードを止める
pub(super) async fn pause(
    core: &Arc<Core>,
    id: String,
    reason: Option<String>,
    human: Option<String>,
    from: Option<String>,
) -> Result<Response> {
    let (reason, human) = (crate::ask::check_note(reason)?, crate::ask::check_note(human)?);
    access::ticket_by_human(&caller(core, &from).await?, human.as_deref(), "タスクを中断する")?;
    let t = open_task(core, &id).await?;
    let again = t.paused.is_some().then(|| "もう中断していたので、初めの記録のまま変えていない".to_string());
    // 作っている途中のタスクには、まだいない(ここで中断すると、そのあとにタスクリードが始まる)
    let lead =
        t.lead.as_ref().context("タスクリードがまだ始まっていないので、中断していない。少し待って、もう一度頼む")?;
    let _one = Hold::new(core, lead).context(BUSY)?;
    let rec = get(core, lead).await?;
    let going = agent_running(core, &rec).await;
    if matches!(going, Ok(true)) {
        can_go_on(&rec)?;
    }
    let t = with_tasks(core, move |t| t.pause(&id, from, reason, human)).await?;
    const KEPT: &str = "中断したことは記録したが、タスクリードを止められていない。もう一度頼む";
    // 終わっているものは、どう終わったかの記録を変えない
    let hint = match going.context(KEPT)? {
        true => halt(core, &t, rec).await.context(KEPT)?,
        false => None,
    };
    let hint = super::tickets::both(again, hint);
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

/// 動いているタスクリード `rec` を止める。シェルのペインのものは止めず、ペインで終わらせるよう返す
async fn halt(core: &Arc<Core>, t: &TaskRec, rec: SessionRec) -> Result<Option<String>> {
    let lead = rec.id;
    if rec.pane {
        return Ok(Some(format!(
            "タスクリード {lead} は、シェルのペインで動いている。止めていないので、ペインで終わらせる"
        )));
    }
    tokio::time::timeout(HALT, super::sessions::stop(core, lead.clone())).await.context("PTY ホストが答えない")??;
    let own = t.id.clone();
    let others = with_tasks(core, move |t| {
        let other = |t: &&TaskRec| t.id != own && t.lead.as_deref() == Some(&lead) && t.paused.is_none();
        Ok(t.held(&lead).into_iter().filter(other).map(|t| format!("「{}」", t.title)).collect::<Vec<_>>())
    })
    .await?;
    Ok((!others.is_empty()).then(|| format!("同じタスクリードが持つ、ほかのタスクも止まった:{}", others.join("・"))))
}

/// 中断を解いて、タスクリードを会話の続きから始める。もう動いていれば、解くだけ
pub(super) async fn resume(
    core: &Arc<Core>,
    id: String,
    human: Option<String>,
    at: Place,
    from: Option<String>,
    exe: PathBuf,
) -> Result<Response> {
    let human = crate::ask::check_note(human)?;
    access::ticket_by_human(&caller(core, &from).await?, human.as_deref(), "タスクの中断を解く")?;
    let t = open_task(core, &id).await?;
    let lead = t.lead.clone().context("このタスクには、タスクリードがいない")?;
    if t.paused.is_none() {
        bail!("タスク {id} は、中断していない。終わったタスクリードを続きから始めるなら `garenne resume {lead}`");
    }
    // 止めている途中に解いて、中断の記録が無いまま止まることのないように
    let one = Hold::new(core, &lead).context(BUSY)?;
    let rec = get(core, &lead).await?;
    if agent_running(core, &rec).await? {
        lift(core, &lead, from, human).await?;
        return Ok(Response {
            ok: true,
            session: Some(lead),
            hint: Some("タスクリードは、もう動いている。中断だけを解いた".into()),
            ..Default::default()
        });
    }
    drop(one);
    resume_session(core, lead, at, from, exe, None, human).await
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

/// 始まったタスクリード `session` のタスクの、中断を解く
pub(super) async fn lift(core: &Arc<Core>, session: &str, by: Option<String>, human: Option<String>) -> Result<()> {
    for id in of_lead(core, session).await? {
        let (by, human) = (by.clone(), human.clone());
        with_tasks(core, move |t| t.unpause(&id, by, human)).await?;
    }
    Ok(())
}

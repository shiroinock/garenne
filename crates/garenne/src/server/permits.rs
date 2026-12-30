//! 許しを聞く質問(`garenne ask permit`)への頼み:GitHub から様子を取って出す・出し直す・古くなったら取り下げる。

use super::questions::{Asker, asker, with_questions, with_questions_read};
use super::*;
use crate::permission::{Draft, Form, Pr, Target, YES};
use crate::question::Question;

/// 取り下げる時刻が来たかを見る間(`GARENNE_PERMITS_POLL_MS`。0 なら見ない)。PR が動いたかは、この5倍の間で見る
pub(super) fn interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_PERMITS_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// GitHub から読む。`owner/repo`(github.com のものだけ)も返す
async fn read(core: &Arc<Core>, url: String) -> Result<(Pr, Option<String>)> {
    let dir = core.data_dir.clone();
    let c = tokio::task::spawn_blocking(move || crate::github::card(&dir, &url)).await?;
    let c = c.context("「対象」の PR を、GitHub から読めない")?;
    if c.seen.state != crate::task::PrState::Open {
        bail!("「対象」の PR は、もう開いていない: {}", c.url);
    }
    let at = c.url.rsplit_once("/pull/").and_then(|(r, _)| crate::github::slug(r));
    let at = at.filter(|s| s.host == "github.com").map(|s| format!("{}/{}", s.owner, s.repo));
    Ok((Pr::new(&c), at))
}

pub(super) async fn ask(
    core: &Arc<Core>,
    draft: Draft,
    ticket: Option<String>,
    from: Option<String>,
) -> Result<Response> {
    let Asker { me, role, task, ticket, hint } = asker(core, &from, ticket).await?;
    let refuse =
        |why: Vec<String>| anyhow::anyhow!("許しの質問を送らない。足りないか、直すところ:\n- {}", why.join("\n- "));
    let (target, repo) = match draft.pr() {
        // 欠けがあれば、GitHub に聞くより先に言う
        Some(_) if !draft.missing().is_empty() => return Err(refuse(draft.missing())),
        Some(url) => read(core, url.to_string()).await.map(|(p, at)| (Target::Pr(p), at))?,
        None => {
            let d = draft.clone();
            let got = super::tickets::with_tickets(core, move |ts| Ok(d.plain(|id| ts.get(id).ok().cloned()))).await?;
            (got.map_err(|e| refuse([vec![e], draft.missing()].concat()))?, None)
        }
    };
    let table = super::scope::with_scope(core, |s| Ok(s.table().clone())).await?;
    let form = draft.check(target, &table, repo.as_deref(), crate::store::now_ms()).map_err(refuse)?;
    let (of, text) = (ticket.clone(), form.whole());
    let q = with_questions(core, move |q| q.permit(&me, task, of, form)).await?;
    Ok(Response { ok: true, asks: Some(vec![q.ask()]), text: Some(text), role, ticket, hint, ..Default::default() })
}

/// 答えを待っている許しの質問
async fn waiting(core: &Arc<Core>) -> Result<Vec<(Question, Form)>> {
    let of = |q: &Question| Some((q.clone(), q.permit.clone()?));
    with_questions_read(core, move |q| q.open().into_iter().filter_map(of).collect()).await
}

pub(super) async fn show(core: &Arc<Core>, ask: Option<String>, from: Option<String>) -> Result<Response> {
    let me = need_from(&from, "許しの質問を出し直すの")?;
    let mine = waiting(core).await?.into_iter().filter(|(q, _)| q.by == me && ask.as_ref().is_none_or(|a| *a == q.id));
    let mine: Vec<_> = mine.collect();
    if mine.is_empty() {
        bail!("答えを待っている許しの質問が無い(もう答えたか、取り下げた)。`garenne asks` で見る");
    }
    let (mut texts, mut asks) = (Vec::new(), Vec::new());
    for (mut q, mut f) in mine {
        if expired(&f) {
            lapse(core, &q, "決めた時刻まで答えが無かった").await?;
            continue;
        }
        if let Target::Pr(old) = &f.target {
            let (now, _) = read(core, old.url.clone()).await?;
            if now.head != old.head {
                lapse(core, &q, MOVED).await?;
                continue;
            }
            if let Some(why) = now.unsaid(&f.reasons) {
                lapse(core, &q, &format!("この PR は、いまは{why}ので、聞く理由が足りない")).await?;
                continue;
            }
            f.target = Target::Pr(now);
            let (id, new) = (q.id.clone(), f.clone());
            with_questions(core, move |q| q.refresh(&id, new)).await?;
            q.permit = Some(f.clone());
        }
        texts.push(f.whole());
        asks.push(q.ask());
    }
    if texts.is_empty() {
        bail!("許しの質問は、古くなったので取り下げた(わけは知らせで届く)。要るなら、聞き直す");
    }
    Ok(Response { ok: true, text: Some(texts.join("\n\n")), asks: Some(asks), ..Default::default() })
}

const MOVED: &str = "聞いたあとに、PR の中身が動いた(前の中身への許しは効かない)";

fn expired(f: &Form) -> bool {
    f.until_ms.is_some_and(|t| crate::store::now_ms() >= t)
}

/// 取り下げて、聞いたセッションに知らせる
async fn lapse(core: &Arc<Core>, q: &Question, why: &str) -> Result<()> {
    let id = q.id.clone();
    if !with_questions(core, move |q| q.lapse(&id)).await? {
        return Ok(());
    }
    let body = format!(
        "許しの質問({})を、本体が取り下げた。{why}。許しは出ていないので、進めない。要るなら、聞き直す。\n聞いたこと:{}",
        q.id, q.question
    );
    if let Err(e) = core_notify_as(core, crate::TASK_SENDER, q.by.clone(), crate::proto::Kind::Report, body, None).await
    {
        eprintln!("garenne: 許しの質問を取り下げたことを {} に知らせられない: {e:#}", q.by);
    }
    Ok(())
}

/// 答えを受ける前に見る。「いいよ」は、聞いたときの中身のままだと確かめられたときだけ受ける
pub(super) async fn fresh(core: &Arc<Core>, q: &Question, choice: &str) -> Result<()> {
    let Some(f) = &q.permit else { return Ok(()) };
    if expired(f) {
        lapse(core, q, "決めた時刻まで答えが無かった").await?;
        bail!("この質問は、決めた時刻を過ぎたので取り下げた");
    }
    let Some(pr) = f.pr().filter(|_| choice == YES) else { return Ok(()) };
    let (dir, url) = (core.data_dir.clone(), pr.url.clone());
    let now = tokio::task::spawn_blocking(move || crate::github::open_head(&dir, &url)).await?;
    let now = now.context("PR が聞いたときのままかを、GitHub に確かめられないので、「いいよ」をまだ受けられない。少し待って、もう一度答える")?;
    match now {
        Some(h) if h == pr.head => Ok(()),
        Some(_) => {
            lapse(core, q, MOVED).await?;
            bail!("{MOVED}ので、この質問は取り下げた。聞いたエージェントに知らせたので、要るなら聞き直してくる");
        }
        None => {
            lapse(core, q, "PR が、もう開いていない").await?;
            bail!("この PR は、もう開いていないので、質問を取り下げた");
        }
    }
}

/// 時刻の来たものと、動いた PR のものを取り下げる
pub(super) async fn watch(core: Arc<Core>, every: Duration) {
    let mut n = 0u32;
    loop {
        tokio::time::sleep(every).await;
        n = n.wrapping_add(1);
        for (q, f) in waiting(&core).await.unwrap_or_default() {
            let done = match f.pr() {
                _ if expired(&f) => lapse(&core, &q, "決めた時刻まで答えが無かった").await,
                Some(pr) if n.is_multiple_of(5) => {
                    let (dir, url) = (core.data_dir.clone(), pr.url.clone());
                    // 聞けなければ、次に見る(答えるときにも、もう一度見る)
                    match tokio::task::spawn_blocking(move || crate::github::open_head(&dir, &url)).await {
                        Ok(Ok(Some(h))) if h != pr.head => lapse(&core, &q, MOVED).await,
                        Ok(Ok(None)) => lapse(&core, &q, "PR が、もう開いていない").await,
                        _ => Ok(()),
                    }
                }
                _ => Ok(()),
            };
            if let Err(e) = done {
                eprintln!("garenne: 許しの質問 {} を取り下げられない: {e:#}", q.id);
            }
        }
    }
}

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

/// 任せる範囲の表での、リポジトリの名前
fn slug(at: &crate::github::Slug) -> Option<String> {
    (at.host == "github.com").then(|| format!("{}/{}", at.owner, at.repo))
}

/// GitHub から読む。`owner/repo`(github.com のものだけ)も返す
async fn read(core: &Arc<Core>, url: String) -> Result<(Pr, Option<String>)> {
    let dir = core.data_dir.clone();
    let c = tokio::task::spawn_blocking(move || crate::github::card(&dir, &url)).await?;
    let c = c.context("「対象」の PR を、GitHub から読めない")?;
    if c.seen.state != crate::task::PrState::Open {
        bail!("「対象」の PR は、もう開いていない: {}", c.url);
    }
    let at = c.url.rsplit_once("/pull/").and_then(|(r, _)| slug(&crate::github::slug(r)?));
    Ok((Pr::new(&c), at))
}

pub(super) async fn ask(
    core: &Arc<Core>,
    draft: Draft,
    ticket: Option<String>,
    from: Option<String>,
    unchecked: Option<String>,
) -> Result<Response> {
    let Asker { me, role, task, ticket, hint } = asker(core, &from, ticket).await?;
    let hint = super::tickets::both(hint, unchecked.clone());
    let refuse =
        |why: Vec<String>| anyhow::anyhow!("許しの質問を送らない。足りないか、直すところ:\n- {}", why.join("\n- "));
    let (target, repo) = match draft.pr() {
        // 欠けがあれば、GitHub に聞くより先に言う
        Some(_) if !draft.missing().is_empty() => return Err(refuse(draft.missing())),
        Some(url) => read(core, url.to_string()).await.map(|(p, at)| (Target::Pr(p), at))?,
        None => {
            let d = draft.clone();
            let got = super::tickets::with_tickets(core, move |ts| {
                let t = ts.get(d.target.trim()).ok().map(|t| t.repo.clone());
                Ok((d.plain(|id| ts.get(id).ok().cloned()), t))
            });
            let (got, dir) = got.await?;
            // チケットなら、そのリポジトリの決まりで見る
            let origin = move || crate::github::origin(Path::new(&dir?)).ok().and_then(|o| slug(&o));
            let repo = tokio::task::spawn_blocking(origin).await?;
            (got.map_err(|e| refuse([vec![e], draft.missing()].concat()))?, repo)
        }
    };
    let table = super::scope::with_scope(core, |s| Ok(s.table().clone())).await?;
    let form = draft.check(target, &table, repo.as_deref(), crate::store::now_ms()).map_err(refuse)?;
    let (of, text) = (ticket.clone(), form.whole());
    let q = with_questions(core, move |q| q.permit(&me, task, of, form, unchecked)).await?;
    Ok(Response { ok: true, asks: Some(vec![q.ask()]), text: Some(text), role, ticket, hint, ..Default::default() })
}

/// 答えを待っている許しの質問
async fn waiting(core: &Arc<Core>) -> Result<Vec<(Question, Form)>> {
    let of = |q: &Question| Some((q.clone(), q.permit.clone()?));
    with_questions_read(core, move |q| q.open().into_iter().filter_map(of).collect()).await
}

/// 呼び手の役と、窓口なら、答えを待っている自分の許しの質問の全文
pub(super) async fn ask_rules(core: &Arc<Core>, from: Option<String>) -> Result<Response> {
    let me = need_from(&from, "許しの質問を調べるの")?;
    let id = me.clone();
    let role = with_sessions(core, move |s, _| Ok(s.get(&id).and_then(|r| r.role))).await?;
    let permits = match role {
        Some(crate::session::Role::Desk) => waiting(core)
            .await?
            .into_iter()
            .filter(|(q, f)| q.by == me && !expired(f, crate::store::now_ms()))
            .map(|(_, f)| f.whole())
            .collect(),
        _ => Vec::new(),
    };
    Ok(Response { ok: true, role, permits, ..Default::default() })
}

pub(super) async fn show(core: &Arc<Core>, ask: Option<String>, from: Option<String>) -> Result<Response> {
    let me = need_from(&from, "許しの質問を出し直すの")?;
    let mine = waiting(core).await?.into_iter().filter(|(q, _)| q.by == me && ask.as_ref().is_none_or(|a| *a == q.id));
    let mine: Vec<_> = mine.collect();
    if mine.is_empty() {
        bail!("答えを待っている許しの質問が無い(もう答えたか、取り下げた)。`garenne asks` で見る");
    }
    let (mut texts, mut asks, mut why) = (Vec::new(), Vec::new(), Vec::new());
    for (q, f) in mine {
        // 1つが読めなくても、ほかは出す
        match again(core, &q, f).await {
            Ok(q) => {
                texts.extend(q.permit.as_ref().map(Form::whole));
                asks.push(q.ask());
            }
            Err(e) => why.push(format!("{}「{}」:{e:#}", q.id, q.question)),
        }
    }
    if texts.is_empty() {
        bail!("出し直せる許しの質問が無い:\n- {}", why.join("\n- "));
    }
    let hint = (!why.is_empty()).then(|| format!("出し直せなかったもの:\n- {}", why.join("\n- ")));
    Ok(Response { ok: true, text: Some(texts.join("\n\n")), asks: Some(asks), hint, ..Default::default() })
}

/// 1つを、いまの様子で出し直す。古くなっていれば取り下げて、わけを返す
async fn again(core: &Arc<Core>, q: &Question, mut f: Form) -> Result<Question> {
    if expired(&f, crate::store::now_ms()) {
        return Err(lapse(core, q, LATE).await);
    }
    if let Some(old) = f.pr() {
        let (dir, url) = (core.data_dir.clone(), old.url.clone());
        match tokio::task::spawn_blocking(move || crate::github::open_head(&dir, &url)).await?? {
            None => return Err(lapse(core, q, CLOSED).await),
            Some(h) if h != old.head => return Err(lapse(core, q, MOVED).await),
            Some(_) => {}
        }
        let (now, repo) = read(core, old.url.clone()).await?;
        if now.head != old.head {
            return Err(lapse(core, q, MOVED).await);
        }
        let table = super::scope::with_scope(core, |s| Ok(s.table().clone())).await?;
        let kind = crate::scope::Kind::MergeOther;
        let level = repo.map_or_else(|| table.careful(kind), |r| table.level(kind, Some(&r)));
        if let Some(why) = now.unsaid(&f.reasons, level) {
            return Err(lapse(core, q, &format!("この PR は、いまは{why}ので、聞く理由が足りない")).await);
        }
        f.target = Target::Pr(now);
    }
    // 読むあいだに答えが出ていれば、出し直さない
    let id = q.id.clone();
    with_questions(core, move |q| q.refresh(&id, f)).await
}

const MOVED: &str = "聞いたあとに、PR の中身が動いた(前の中身への許しは効かない)";
const CLOSED: &str = "PR が、もう開いていない";
const LATE: &str = "決めた時刻まで答えが無かった";

fn expired(f: &Form, now_ms: u64) -> bool {
    f.until_ms.is_some_and(|t| now_ms >= t)
}

/// 取り下げて、聞いたセッションに知らせる。返すのは、答えた人や出し直した人に見せるわけ
async fn lapse(core: &Arc<Core>, q: &Question, why: &str) -> anyhow::Error {
    let (id, w) = (q.id.clone(), why.to_string());
    if let Err(e) = with_questions(core, move |q| q.lapse(&id, &w)).await {
        return e.context("許しの質問を取り下げられない");
    }
    tell_lapsed(core).await;
    anyhow::anyhow!("{why}ので、この質問は取り下げた。聞いたセッションに知らせるので、要るなら聞き直す")
}

/// 取り下げたことを、まだ知らせていないセッションに知らせる。知らせられなければ、次の見張りでもう一度試す
async fn tell_lapsed(core: &Arc<Core>) {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    for q in with_questions_read(core, |q| q.lapsed()).await.unwrap_or_default() {
        let body = format!(
            "許しの質問({})を、本体が取り下げた。{}。許しは出ていないので、進めない。要るなら、聞き直す。\n聞いたこと:{}",
            q.id,
            q.lapsed.as_deref().unwrap_or_default(),
            q.question
        );
        let kind = crate::proto::Kind::Report;
        let told = core_notify_as(core, crate::TASK_SENDER, q.by.clone(), kind, body, None).await;
        let id = q.id.clone();
        let done = match told {
            Ok(_) => with_questions(core, move |q| q.lapse_told(&id)).await,
            Err(e) => Err(e),
        };
        if let Err(e) = done {
            eprintln!("garenne: 許しの質問を取り下げたことを {} に知らせられない: {e:#}", q.by);
        }
    }
}

/// 答えを受ける前に見る。「いいよ」は、聞いたときの中身のままだと確かめられたときだけ受ける
pub(super) async fn fresh(core: &Arc<Core>, q: &Question, choice: &str) -> Result<()> {
    let Some(f) = &q.permit else { return Ok(()) };
    if expired(f, crate::store::now_ms()) {
        return Err(lapse(core, q, LATE).await);
    }
    let Some(pr) = f.pr().filter(|_| choice == YES) else { return Ok(()) };
    let (dir, url) = (core.data_dir.clone(), pr.url.clone());
    let now = tokio::task::spawn_blocking(move || crate::github::open_head(&dir, &url)).await?;
    let now = now.context("PR が聞いたときのままかを、GitHub に確かめられないので、「いいよ」をまだ受けられない。少し待って、もう一度答える")?;
    match now {
        // 聞いているあいだに、時刻が来たかもしれない
        Some(_) if expired(f, crate::store::now_ms()) => Err(lapse(core, q, LATE).await),
        Some(h) if h == pr.head => Ok(()),
        Some(_) => Err(lapse(core, q, MOVED).await),
        None => Err(lapse(core, q, CLOSED).await),
    }
}

/// 時刻の来たものと、動いた PR のものを取り下げる
pub(super) async fn watch(core: Arc<Core>, every: Duration) {
    let mut n = 0u32;
    loop {
        // 前の本体が、取り下げたことを知らせる前に止まったもの
        tell_lapsed(&core).await;
        tokio::time::sleep(every).await;
        n = n.wrapping_add(1);
        for (q, f) in waiting(&core).await.unwrap_or_default() {
            let why = match f.pr() {
                _ if expired(&f, crate::store::now_ms()) => LATE,
                Some(pr) if n.is_multiple_of(5) => {
                    let (dir, url) = (core.data_dir.clone(), pr.url.clone());
                    // 聞けなければ、次に見る(答えるときにも、もう一度見る)
                    match tokio::task::spawn_blocking(move || crate::github::open_head(&dir, &url)).await {
                        Ok(Ok(Some(h))) if h != pr.head => MOVED,
                        Ok(Ok(None)) => CLOSED,
                        _ => continue,
                    }
                }
                _ => continue,
            };
            lapse(&core, &q, why).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expires_at_the_deadline() {
        let mut f = Form {
            target: Target::Text { text: String::new() },
            what: String::new(),
            reasons: Vec::new(),
            yes: String::new(),
            no: String::new(),
            until_ms: None,
            change: String::new(),
            harm: String::new(),
            trouble: String::new(),
        };
        assert!(!expired(&f, u64::MAX));
        f.until_ms = Some(100);
        assert!(!expired(&f, 99));
        assert!(expired(&f, 100));
        assert!(expired(&f, 101));
    }
}

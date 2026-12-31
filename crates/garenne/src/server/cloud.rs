//! チケットをクラウドのセッションに出すかを決めて、記録に残す(決め方は `crate::cloud`)。本体からはセッションを立てず、未依頼に
//! なったことを、窓口に知らせる(`wake`)。

use super::*;
use crate::cloud::Public;
use std::collections::BTreeMap;

/// 公開かどうかを、もう一度 GitHub に聞くまでの長さ(聞けたとき・聞けなかったとき)
const ASK_AGAIN: (u64, u64) = (10 * 60_000, 2 * 60_000);

/// リポジトリの場所ごとの、GitHub に聞いた時刻と答え(未依頼にするかを決めるときだけ使う。頼む直前には、聞き直す)
pub(super) type Asked = BTreeMap<String, (u64, Public)>;

/// 場所 `repo` の origin が、公開のリポジトリかを、いま確かめる
async fn look_public(core: &Arc<Core>, repo: &str) -> Result<Public> {
    let dir = PathBuf::from(repo);
    let ask = move || {
        let name = crate::github::on_github(&dir)?;
        let (id, public) = crate::github::identify(&dir, &name)?;
        anyhow::Ok(public.then_some(crate::github::Hub { name, id }))
    };
    let got = tokio::task::spawn_blocking(ask).await?;
    // 記録に残し、人にも見せるので、1行にする
    let got = got.map_err(|e| crate::github::one_line(&format!("{e:#}")));
    let mut asked = core.public.lock().unwrap_or_else(|e| e.into_inner());
    asked.insert(repo.into(), (crate::store::now_ms(), got.clone()));
    Ok(got)
}

/// クラウドに頼んでよい呼び手と、チケットか(手元のリードに渡すときと同じ決まりにする)
async fn may_ask(
    core: &Arc<Core>,
    from: &Option<String>,
    id: &str,
    said: Option<&str>,
) -> Result<crate::ticket::Ticket> {
    use crate::scope::{Kind, Level};
    let (who, i) = (caller(core, from).await?, id.to_string());
    access::cloud_ticket(&who)?;
    let t = with_tickets(core, move |ts| ts.in_cloud(&i).cloned()).await?;
    if !who.human() && scope_of(core, Kind::StartTodo, &t.repo).await? == Level::Ask {
        access::ticket_by_human(&who, said, "未着手のものを始める(任せる範囲の表で、必ず人に聞くことにしてある)")?;
    }
    Ok(t)
}

/// 頼む文を返す(`sent` が無いとき。前に渡していれば、`again` のときだけ)か、頼んだと書く(`sent` は、セッションの番号とブランチ)。
/// どちらも、頼んでよいかを、その場で決め直す。ただし、頼む文を渡したあとの `sent` は、もう立っている事実を書くだけなので、
/// 確かめられなくても書く
pub(super) async fn ask_cloud(
    core: &Arc<Core>,
    id: String,
    said: Option<String>,
    again: bool,
    sent: Option<(String, String)>,
    from: Option<String>,
) -> Result<Response> {
    let said = crate::ask::check_note(said)?;
    let t = may_ask(core, &from, &id, said.as_deref()).await?;
    if let Some((session, _)) = &sent {
        t.check_worker(session)?;
    }
    if let Some((session, branch)) = sent.clone().filter(|_| t.asked()) {
        let _one = core.giving.lock().await;
        // 待つあいだに手元に戻っていれば、下の決まりで決め直すように、頼み直してもらう
        if !may_ask(core, &from, &id, said.as_deref()).await?.asked() {
            bail!("待つあいだに、チケット {id} が変わった。もう一度頼む");
        }
        return record_sent(core, id, from, session, branch, said).await;
    }
    let repo = t.repo;
    // GitHub に聞くのは、鍵の外で先にする
    let public = look_public(core, &repo).await?;
    let seen = std::time::Instant::now();
    let _one = core.giving.lock().await;
    if seen.elapsed() > Duration::from_secs(30) {
        bail!("ほかの頼みを待つあいだに、公開かを確かめた答えが古くなった。もう一度頼む");
    }
    // 聞くあいだに、窓口から外れた・表が変わった・チケットが変わったかもしれない
    may_ask(core, &from, &id, said.as_deref()).await?;
    let dir = PathBuf::from(&repo);
    let now = tokio::task::spawn_blocking(move || crate::github::on_github(&dir).ok()).await?;
    let name = public.as_ref().ok().and_then(|at| at.as_ref()).map(|at| at.name.clone());
    if name.is_some() && name != now {
        bail!("確かめているあいだに origin が変わった。もう一度頼む");
    }
    let max = crate::cloud::Limits::load().context("クラウドに頼む数の上限が分からないので、頼めない")?.max;
    let (i, session) = (id.clone(), sent.as_ref().map(|s| s.0.clone()));
    let standing = session.is_some();
    let ok = with_tickets(core, move |ts| {
        if !standing {
            ts.not_handed(&i, again)?;
        }
        ts.askable(&i, session.as_deref(), Some(&public), max).cloned()
    });
    let ok = ok.await;
    let t = match ok {
        Ok(t) => t,
        Err(e) => {
            // 頼めないものを、待たせたままにしない
            core.wake.placing.notify_one();
            let stop = if standing {
                "。--sent に書いたセッションを、もう立てていれば止める"
            } else {
                ""
            };
            bail!("{e:#}{stop}");
        }
    };
    t.require_conditions()?;
    if let Some((session, _)) = &sent {
        t.check_worker(session)?;
    }
    let Some((session, branch)) = sent else {
        // 改名していれば、記録の名前でなく、いま確かめた名前
        let repo = name.as_deref().context("GitHub のリポジトリが分からない")?;
        let branch = format!("{}/cloud-{}", repo.split('/').next().unwrap_or(repo).to_lowercase(), t.id);
        let text = crate::cloud::prompt(&t, repo, &branch);
        // 残せなければ、渡さない
        with_tickets(core, move |ts| ts.hand(&id, from, said, again)).await?;
        core.touch();
        return Ok(Response { ok: true, text: Some(text), ..Default::default() });
    };
    record_sent(core, id, from, session, branch, said).await
}

/// 頼んだと書く(`giving` の鍵を持って呼ぶ)
async fn record_sent(
    core: &Arc<Core>,
    id: String,
    from: Option<String>,
    session: String,
    branch: String,
    said: Option<String>,
) -> Result<Response> {
    let t = with_tickets(core, move |ts| ts.sent(&id, from, session, branch, said)).await?;
    core.wake.placing.notify_one();
    core.touch();
    Ok(Response { ok: true, tickets: Some(vec![t]), ..Default::default() })
}

/// 出すかどうかを見直す間(`GARENNE_CLOUD_POLL_MS`。0 なら決めない)。チケットが変われば、待たずに見直す
pub(super) fn cloud_poll_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_CLOUD_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

pub(super) async fn watch_cloud(core: Arc<Core>, every: Duration) {
    loop {
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Err(e) = place(&core).await {
            eprintln!("garenne: チケットをクラウドに出すかを決められない: {e:#}");
        }
        // 取りやめたことは、知らせたと記録するまで、見るたびに頼み直す
        if with_tickets(&core, |ts| Ok(ts.withdrawn())).await.unwrap_or(false) {
            core.wake.cloud();
        }
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            _ = core.wake.placing.notified() => {}
        }
    }
}

async fn place(core: &Arc<Core>) -> Result<()> {
    let limits = crate::cloud::Limits::load()?;
    let max = limits.max;
    // GitHub に聞くのは、鍵の外で先にする
    let repos = with_tickets(core, move |ts| Ok(ts.to_verify(max))).await?;
    let mut public = BTreeMap::new();
    for repo in repos {
        let now = crate::store::now_ms();
        let known = core.public.lock().unwrap_or_else(|e| e.into_inner()).get(&repo).cloned();
        let known = known.filter(|(at, p)| now.saturating_sub(*at) < if p.is_ok() { ASK_AGAIN.0 } else { ASK_AGAIN.1 });
        let got = match known {
            Some((_, p)) => p,
            None => look_public(core, &repo).await?,
        };
        public.insert(repo, got);
    }
    // 渡している途中のチケットを、未依頼にしないように
    let one = core.giving.lock().await;
    let (changed, due) = with_tickets(core, move |ts| {
        let before = ts.unsent().len();
        ts.place(&public, max)?;
        let turns = ts.late(crate::store::now_ms(), limits.remind_ms());
        Ok((before != turns.len(), turns.iter().any(|t| !ts.told_turn(t))))
    })
    .await?;
    drop(one);
    if changed {
        core.touch();
    }
    // 知らせ終えるまで、見るたびに頼み直す
    if due {
        core.wake.cloud();
    }
    Ok(())
}

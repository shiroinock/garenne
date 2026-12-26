//! マージの段と、小さい指摘を issue に残す段。決まりは `spec/workflow_restart.qnt` に合わせる。

use super::*;
use crate::flow::{Consent, FlowEvent, RunResult};
use crate::gate::{Verdict, Waited};
use crate::github;
use crate::merge::{self, When};
use crate::task::{PrState, TaskRec};
use crate::workflow::StepKind;

/// 頼んだマージが PR に映るのを、これだけ見る
const LOOKS: u32 = 10;

/// 今の様子(もう `n` 番を動かしていなければ None)
pub(super) async fn now(s: &StepCtx<'_>, n: u32) -> Result<Option<TaskRec>> {
    let id = s.t.id.clone();
    let t = with_tasks(s.core, move |t| Ok(t.get(&id).cloned())).await?;
    Ok(t.filter(|t| running(Some(t), n)))
}

/// マージしてよいかを、頼む直前に決める
enum Ready {
    Go {
        at: github::Slug,
        url: String,
    },
    No(String, Verdict),
    /// 人に聞く(許しが効くものと、わけ)
    Ask(Consent, String, String),
}

fn ready(t: &TaskRec, head: &str, waited: Waited) -> Result<Ready> {
    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
    let wf = crate::workflow::parse(&f.def)?;
    let i = wf.steps.iter().position(|s| s.id == f.at).context("定義に今の段が無い")?;
    let Some((StepKind::Gate { require, .. }, gate)) = i.checked_sub(1).map(|i| (&wf.steps[i].kind, &wf.steps[i].id))
    else {
        bail!("マージの段のすぐ前に、関門が無い");
    };
    // 関門と同じ確かめを、もう一度する(聞いて待つあいだに、head も方針も CI も変わりうる)
    let (url, verdict) = look(t, require, head, waited)?;
    if verdict != Verdict::Pass {
        return Ok(Ready::No(url, verdict));
    }
    if !crate::gate::passed(f, gate, head) {
        return Ok(Ready::No(url, Verdict::Moved(format!("今の commit({head})では、関門を通っていない"))));
    }
    // 前に頼んだものの返事を聞いていなければ、聞かずにマージする設定でも、頼み直す前に聞く
    if let Some(sent) = f.sent.filter(|n| !f.consented(Consent::Resend, &n.to_string())) {
        let why = format!(
            "{url} のマージを頼んだが({sent} 番)、返事を確かめられなかった。GitHub では、まだマージされていない"
        );
        return Ok(Ready::Ask(Consent::Resend, sent.to_string(), why));
    }
    let at = github::origin(Path::new(&t.worktree))?;
    if merge::setting(&at)?.merge == When::Ask && !f.consented(Consent::Merge, head) {
        return Ok(Ready::Ask(Consent::Merge, head.to_string(), format!("関門を通った: {url}")));
    }
    Ok(Ready::Go { at, url })
}

pub(super) async fn merge_step(s: &StepCtx<'_>) -> Result<bool> {
    let Some((n, head)) = s.begin().await? else { return Ok(true) };
    let from = tokio::time::Instant::now();
    let mut errors = 0;
    let (at, url) = loop {
        let Some(t) = now(s, n).await? else { return Ok(true) };
        let late = from.elapsed() >= gate_grace();
        let h = head.clone();
        let wait = match blocking(move || ready(&t, &h, Waited { push: late, ci: late })).await {
            Ok(Ready::Go { at, url }) => break (at, url),
            Ok(Ready::Ask(what, on, why)) => return s.need(n, what, on, why).await,
            Ok(Ready::No(url, v)) => match settle(s, n, &head, &url, v).await? {
                Some(on) => {
                    errors = 0;
                    on
                }
                None => return Ok(true),
            },
            Err(e) => {
                errors += 1;
                if errors >= MAX_ERRORS {
                    return s.void(n, "で、マージしてよいかを確かめられない", format!("{e:#}"), None, None).await;
                }
                asking_again(&e)
            }
        };
        waiting(s, n, wait).await?;
        tokio::time::sleep(gate_poll()).await;
    };
    // やめるのと頼むのを、同じ鍵の中でする。先に「頼んだ」と書くので、ここから先で落ちても、頼んだかもしれないと分かる
    let id = s.t.id.clone();
    let sent =
        with_tasks(s.core, move |t| t.flow(&id, |t| Ok(running(Some(t), n).then_some(FlowEvent::MergeSent { n }))));
    if !running(Some(&sent.await?), n) {
        return Ok(true);
    }
    let (d, a, u, h) = (PathBuf::from(&s.t.worktree), at.clone(), url.clone(), head.clone());
    let asked = blocking(move || github::merge(&d, &a, &u, &h)).await;
    // 終了コードでなく、PR の様子で決める
    let mut why = asked.as_ref().err().map(|e| crate::visible(&format!("{e:#}"))).unwrap_or_default();
    for i in 0..LOOKS {
        if i > 0 {
            tokio::time::sleep(gate_poll().min(Duration::from_secs(3))).await;
        }
        let (d, a, u) = (PathBuf::from(&s.t.worktree), at.clone(), url.clone());
        match blocking(move || github::see(&d, &a, &u)).await {
            Ok(p) if p.state == PrState::Merged => return merged(s, n, &url, Some(p.head), "マージした").await,
            // 断られたのなら、待っても変わらない
            Ok(_) if asked.is_err() => break,
            Ok(_) => why = "頼みは通ったが、まだマージされていない(マージの順番待ちなど)".into(),
            Err(e) => why = crate::visible(&format!("{e:#}")),
        }
    }
    s.need(
        n,
        Consent::Resend,
        n.to_string(),
        format!("{url} のマージを頼んだが、マージされたのを確かめられない。{why}"),
    )
    .await
}

/// マージされたのを記録して、次の段へ進む
pub(super) async fn merged(s: &StepCtx<'_>, n: u32, url: &str, head: Option<String>, what: &str) -> Result<bool> {
    let wf = crate::workflow::parse(&s.f.def)?;
    let (id, note, url) = (s.t.id.clone(), format!("{what}: {url}"), url.to_string());
    with_tasks(s.core, move |t| {
        let plan = t.get(&id).and_then(|r| r.prs.iter().find(|p| p.url.as_deref() == Some(&url))).map(|p| p.n);
        if let Some(p) = plan {
            t.seen(&id, p, PrState::Merged, head)?;
        }
        t.flow(&id, |t| Ok(running(Some(t), n).then_some(FlowEvent::Opened { url: url.clone() })))?;
        t.flow(&id, |t| {
            let f = t.flow.as_ref().filter(|_| running(Some(t), n));
            Ok(f.map(|f| FlowEvent::ended(n, RunResult::Passed, note, f.after(&wf, true))))
        })
    })
    .await
    .map(|_| true)
}

/// 小さい指摘を残した結果
enum Left {
    Skipped(String),
    Wrote(String),
    Stopped,
}

fn leave(t: &TaskRec, going: &dyn Fn() -> bool) -> Result<Left> {
    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
    let mut nits = merge::nits(f);
    if nits.is_empty() {
        return Ok(Left::Skipped("見送った小さい指摘は無い".into()));
    }
    let dir = Path::new(&t.worktree);
    let at = github::origin(dir)?;
    let Some(issue) = merge::setting(&at)?.nits else {
        return Ok(Left::Skipped(format!(
            "小さい指摘が {} 件ある。書く issue の設定が無いので、記録に残すだけにした",
            nits.len()
        )));
    };
    let Some(pr) = &f.pr else { return Ok(Left::Skipped("このワークフローで出した PR が無い".into())) };
    // 二重に書かない(書いたあと、記録する前に落ちることがある)
    let mark = merge::mark(pr);
    if let Some(url) = github::comment_with(dir, &at, issue, &mark)? {
        return Ok(Left::Wrote(format!("もう書いてある: {url}")));
    }
    // PR に入らなかった commit(作り直したブランチなど)には、リンクが届かない。PR の head を、行を付けずに指す
    let last = github::see(dir, &at, pr)?.head;
    for n in &mut nits {
        if crate::worktree::git(dir, &["merge-base", "--is-ancestor", &n.head, &last]).is_err() {
            (n.head, n.line) = (last.clone(), None);
        }
    }
    if !going() {
        return Ok(Left::Stopped);
    }
    let url = github::comment(dir, &at, issue, &merge::comment(&at, pr, &nits))?;
    Ok(Left::Wrote(format!("小さい指摘 {} 件を書いた: {url}", nits.len())))
}

pub(super) async fn nits_step(s: &StepCtx<'_>) -> Result<bool> {
    // 作業フォルダには触らないので、コミットしていない変更があってもよい
    let d = PathBuf::from(&s.t.worktree);
    let head = blocking(move || crate::worktree::git(&d, &["rev-parse", "HEAD"])).await?;
    let n = s.f.next_run();
    let t = s.write(FlowEvent::Run { n, head, to: None }).await?;
    if !running(Some(&t), n) {
        return Ok(true);
    }
    let (core, id) = (s.core.clone(), s.t.id.clone());
    let going = move || running(core.tasks.lock().unwrap_or_else(|e| e.into_inner()).get(&id), n);
    let (result, note) = match blocking(move || leave(&t, &going)).await {
        Ok(Left::Skipped(why)) => (RunResult::Skipped, why),
        Ok(Left::Wrote(what)) => (RunResult::Passed, what),
        Ok(Left::Stopped) => return Ok(true),
        Err(e) => return s.void(n, "で、小さい指摘を issue に書けない", format!("{e:#}"), None, None).await,
    };
    let wf = crate::workflow::parse(&s.f.def)?;
    s.end(n, move |f| FlowEvent::ended(n, result, note, f.after(&wf, true))).await
}

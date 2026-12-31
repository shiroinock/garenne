//! 人へのレビュー依頼(`garenne request-review`)への頼み:記録と方針を集め、そろっていれば出す。

use super::*;
use crate::request::{self, Draft, Request};
use crate::task::{PrState, TaskRec};

pub(super) async fn request_review(
    core: &Arc<Core>,
    draft: Draft,
    print: bool,
    ticket: Option<String>,
    from: Option<String>,
) -> Result<Response> {
    let me = need_from(&from, "人にレビューを頼むの")?;
    let who = caller(core, &from).await?;
    let t = super::tickets::task_for(core, &me, ticket.as_deref()).await?;
    let t = t.filter(|t| who.leads(t)).context(
        "人にレビューを頼めるのは、タスクリードだけ(ほかのセッションは、`garenne notify --up` でタスクリードに頼む)",
    )?;
    // 流し終えたばかりの検査が記録されるのを、少し待つ
    let until = tokio::time::Instant::now() + Duration::from_secs(5);
    while with_queue(core, |q| q.settling()).await? && tokio::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let (c, t2, d) = (core.clone(), t.clone(), draft.clone());
    let got = tokio::task::spawn_blocking(move || gather(&c, &t2, d)).await??;
    let r = match got {
        Ok(r) => r,
        Err(why) => {
            if !print {
                let (by, task, why) = (me, t.id.clone(), why.clone());
                with_questions(core, move |q| q.refused(&by, &task, &draft.question, &why)).await?;
            }
            bail!("レビュー依頼に、欠けているものがある:\n- {}", why.join("\n- "));
        }
    };
    if print {
        return Ok(Response { ok: true, text: Some(r.text()), ..Default::default() });
    }
    let (ticket, hint) = super::tickets::link_ticket(core, Some(&t.id), ticket).await?;
    let hint = super::tickets::both(super::tickets::which(core, &me, Some(&t.id)).await, hint);
    let of = ticket.clone();
    let q = with_questions(core, move |q| q.request(&me, (t.id, t.title), of, r)).await?;
    Ok(Response { ok: true, ticket, hint, asks: Some(vec![q.ask()]), ..Default::default() })
}

/// 記録と方針を集める。欠けがあれば、その全部を Err に入れて返す
fn gather(core: &Core, t: &TaskRec, draft: Draft) -> Result<std::result::Result<Request, Vec<String>>> {
    let dir = Path::new(&t.worktree);
    let mut why = draft.problems();
    let head = match clean_head(dir)? {
        Ok(h) => h,
        Err(e) => {
            why.push(format!("どの commit を見せるのかが決まらない。{}", e.trim()));
            return Ok(Err(why));
        }
    };
    let change = crate::review::change(dir, &head, crate::review::Since::Main, crate::policy::user_file().as_deref())?;
    if change.files.is_empty() {
        why.push(format!("{} から変えたファイルが無い", change.tip.branch));
    }
    let places = draft.look.iter().filter(|(at, _)| !at.trim().is_empty());
    why.extend(places.filter_map(|(at, _)| request::locate(&change.repo, &head, &change.files, at.trim()).err()));
    let mut wanted: Vec<String> = Vec::new();
    for c in change.effects.iter().flat_map(|e| &e.checks) {
        if !wanted.contains(&c.value) {
            wanted.push(c.value.clone());
        }
    }
    let ran = core.heavy_queue.lock().unwrap_or_else(|e| e.into_inner()).ran_at(&head);
    let (checks, missing) = request::checked(&wanted, &head, t.flow.as_ref(), &ran);
    why.extend(missing);
    if !why.is_empty() {
        return Ok(Err(why));
    }
    let here = |p: &&crate::task::PlannedPr| p.state == PrState::Open && p.head.as_ref() == Some(&head);
    Ok(Ok(Request {
        draft,
        branch: crate::worktree::git(dir, &["branch", "--show-current"])?,
        prs: t.prs.iter().filter(here).filter_map(|p| p.url.clone()).collect(),
        files: change.files.len(),
        checks,
        on_ci: crate::review::each(&change.effects, |e| &e.ci),
        verified: request::verified(t.flow.as_ref(), &head, &change.effects),
        approvals: request::approvals(&change.effects),
        head,
    }))
}

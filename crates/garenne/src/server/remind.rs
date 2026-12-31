//! 会話が圧縮されたか、続きから始まったセッションに、いまの役・仕事・決まりを足し直す(文は `crate::duties`)。

use super::questions::with_questions_read;
use super::tickets::with_tickets;
use super::*;
use crate::duties::{DESK, LEAD, Now, OTHERS, Source, keep, short};
use crate::session::Role;
use crate::task::{PrState, TaskRec};

/// 題などを、1行の短い形にする(ほかの人やエージェントが書いたもの)
fn title(s: &str) -> String {
    let s = crate::visible_line(s);
    match s.char_indices().nth(60) {
        Some((i, _)) => format!("「{}…」", &s[..i]),
        None => format!("「{s}」"),
    }
}

pub(super) async fn remind(core: &Arc<Core>, source: Source, from: Option<String>) -> Result<Response> {
    let me = need_from(&from, "決まりを足し直すの")?;
    let id = me.clone();
    let role = with_sessions(core, move |s, _| Ok(s.get(&id).map(|r| r.role))).await?;
    let role = role.with_context(|| format!("本体が知らないセッション: {me}"))?;
    let duties = match role {
        Some(Role::Lead) => &LEAD[..],
        Some(Role::Desk) => &DESK,
        // 読むだけの道具で動くので、コマンドを使えない
        Some(Role::Review) => return Ok(Response { ok: true, ..Default::default() }),
        Some(Role::Implement) | None => &OTHERS,
    };
    // 人が自分で立てて直に使っているもの。頼んだのは目の前の人なので、窓口に報告させない
    let id = me.clone();
    if role.is_none() && with_tasks(core, move |ts| Ok(ts.held(&id).is_empty())).await? {
        return Ok(Response { ok: true, ..Default::default() });
    }
    let desk = holder_of(core, Role::Desk).await.ok().filter(|d| *d != me);
    let now = Now { role: named(role).into(), facts: facts(core, &me, role, desk).await? };
    let text = short(&now, duties, source);
    // 残せなくても、足し直す
    if let Err(e) = keep(&core.data_dir, &me, source, &text) {
        eprintln!("garenne: 決まりを足し直したことを記録できない: {e:#}");
    }
    Ok(Response { ok: true, text: Some(text), ..Default::default() })
}

fn named(role: Option<Role>) -> &'static str {
    match role {
        Some(Role::Desk) => "メインエージェント(人とやり取りする、ただ1つのセッション)",
        Some(Role::Lead) => "タスクリード",
        Some(Role::Implement) => "実装",
        Some(Role::Review) => "レビュー",
        None => "決まっていない",
    }
}

/// いまの仕事。大事なものから並べる(長すぎれば、後ろから落ちる)
async fn facts(core: &Arc<Core>, me: &str, role: Option<Role>, desk: Option<String>) -> Result<Vec<String>> {
    let mut out: Vec<String> = desk.map(|d| format!("メインエージェント:{d}")).into_iter().collect();
    let id = me.to_string();
    let tasks: Vec<TaskRec> = with_tasks(core, move |ts| Ok(ts.held(&id).into_iter().cloned().collect())).await?;
    for t in &tasks {
        out.push(format!("タスク:{} {}(worktree {}、ブランチ {})", t.id, title(&t.title), t.worktree, t.branch));
    }
    if role == Some(Role::Lead) {
        let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).collect();
        let held = with_tickets(core, move |ts| {
            Ok(ids.iter().flat_map(|t| ts.held(t)).map(|t| (t.id.clone(), t.title.clone())).collect::<Vec<_>>())
        });
        out.extend(held.await?.iter().map(|(id, t)| format!("担当しているチケット:{id} {}", title(t))));
    }
    if role == Some(Role::Lead) {
        let asks = tasks.iter().flat_map(|t| t.asks());
        out.extend(asks.map(|a| format!("このタスクで答えを待っていること:{} {}", a.id, title(&a.question))));
    }
    let by = me.to_string();
    let asked = with_questions_read(core, move |q| {
        q.open().into_iter().filter(|q| q.by == by).map(|q| (q.id.clone(), q.question.clone())).collect::<Vec<_>>()
    });
    out.extend(asked.await?.iter().map(|(id, q)| format!("人の答えを待っている質問:{id} {}", title(q))));
    if role == Some(Role::Lead) {
        for t in &tasks {
            for p in t.prs.iter().filter(|p| matches!(p.state, PrState::Open | PrState::NotCreated)) {
                let (n, name) = (p.n, title(&p.title));
                out.push(match &p.url {
                    Some(u) => format!("開いている PR:{} の {n} {u} {name}", t.id),
                    None => format!("出す予定の PR:{} の {n} {name}", t.id),
                });
            }
        }
    }
    // 端末に出すときに見える形へ直されると長くなるので、長さを数える前に直しておく
    out.iter_mut().for_each(|l| *l = crate::visible_line(l));
    Ok(out)
}

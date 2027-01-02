//! どのタスクのことかを決めて、サーバーに頼む。

use super::ticket_cmd::print_link;
use anyhow::{Context, Result, bail};
use garenne::proto::Op;
use garenne::{client, visible};

/// タスクの ID:指したもの、無ければ、このセッションがいまいるフォルダでしている仕事のもの。セッションの外か、前の版の
/// 本体なら GARENNE_TASK_ID
pub(crate) async fn task_id(sock: &std::path::Path, id: Option<String>) -> Result<String> {
    task_id_for(sock, id, None, false).await
}

/// 同じく、チケット `ticket` を指しているとき
pub(crate) async fn task_id_for(
    sock: &std::path::Path,
    id: Option<String>,
    ticket: Option<String>,
    sure: bool,
) -> Result<String> {
    if let Some(id) = id {
        return Ok(id);
    }
    // 環境の ID は、セッションを立てたときのもの。もう1つのタスクも持つことがあるので、本体に、いまいるフォルダで聞く
    if client::caller_session().is_some() {
        let named = ticket.is_some();
        match client::request(sock, Op::Here { ticket }).await {
            Ok((res, _)) => {
                // 本体は、タスクを2つ持つときだけ一言を返す。シェルが元のフォルダに戻っていることがあるので、ID も求める
                // (ID を指せば、フォルダと食い違うときに本体が断る)
                if let (true, false, Some(h)) = (sure, named, &res.hint) {
                    bail!(
                        "タスクを2つ持っているあいだは、この頼みはタスクの ID を指す(いまいるフォルダからだと、{}ことになる)",
                        visible(&h.replace("のこととして扱った", "のこととして扱う"))
                    );
                }
                print_link(&res, None);
                if let Some(t) = res.tasks.and_then(|v| v.into_iter().next()) {
                    return Ok(t.id);
                }
            }
            // 前の版の本体は、この頼みを知らない
            Err(e) if format!("{e:#}").starts_with("頼みが読めない") => {}
            Err(e) => return Err(e),
        }
    }
    let env = std::env::var(garenne::task::TASK_ENV).ok().filter(|s| !s.is_empty());
    env.with_context(|| format!("タスクの ID を指す(タスクの中のセッションなら {} から取る)", garenne::task::TASK_ENV))
}

pub(crate) async fn task_act(
    sock: &std::path::Path,
    id: String,
    act: garenne::proto::TaskAct,
) -> Result<garenne::task::TaskRec> {
    use garenne::proto::TaskAct;
    let wanted = match &act {
        TaskAct::Plan { ticket, .. } | TaskAct::FlowStart { ticket, .. } => ticket.clone(),
        _ => None,
    };
    let (res, _) = client::request(sock, Op::TaskAct { id, act }).await?;
    print_link(&res, wanted.as_deref());
    res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")
}

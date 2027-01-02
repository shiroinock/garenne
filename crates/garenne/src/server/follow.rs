//! タスクリードの会話が、別の ID のセッションに移ったら、タスクのタスクリードもそちらに替える。

use super::relaunch::Hold;
use super::*;
use crate::session::{Role, SessionRec};
use crate::task::Tasks;

/// セッションかタスクが変わるたびに見る
pub(super) async fn watch(core: Arc<Core>) {
    let mut changed = core.screen.subscribe();
    loop {
        changed.borrow_and_update();
        follow(&core).await;
        if changed.changed().await.is_err() {
            return;
        }
    }
}

/// 終わっているタスクリードの、最後の会話を持つセッションがあれば、そちらをタスクリードにする
pub(super) async fn follow(core: &Arc<Core>) {
    // ほかで付け替えている途中なら、済むのを待つ(呼んだほうが、付け替わったあとを見られるように)
    let _one = core.following.lock().await;
    let leads = |t: &mut Tasks| Ok(t.all().filter(|t| !t.closed).filter_map(|t| t.lead.clone()).collect());
    let leads: std::collections::BTreeSet<String> = match with_tasks(core, leads).await {
        Ok(l) => l,
        Err(e) => return eprintln!("garenne: 開いているタスクを読めない: {e:#}"),
    };
    let moved = with_sessions(core, move |s, _| {
        let pair = |id: &String| Some((s.get(id)?.clone(), s.heir(id)?.id.clone()));
        Ok(leads.iter().filter_map(pair).collect::<Vec<_>>())
    });
    for (old, new) in moved.await.unwrap_or_default() {
        if let Err(e) = hand_over(core, &old, &new).await {
            eprintln!("garenne: タスクリード {} の会話が {new} に移ったが、タスクを付け替えられない: {e:#}", old.id);
        }
    }
}

async fn hand_over(core: &Arc<Core>, old: &SessionRec, new: &str) -> Result<()> {
    // どちらかを中断か再開している途中なら、替えない(終わると知らされるので、また見る)
    let (Some(_old), Some(_new)) = (Hold::quiet(core, &old.id), Hold::quiet(core, new)) else { return Ok(()) };
    // PTY ホストに聞けないあいだは、動いているとみなす(次に何かが変わったときに、また見る)
    if agent_running(core, old).await.unwrap_or(true) {
        return Ok(());
    }
    let (from, to) = (old.id.clone(), new.to_string());
    let free = with_tasks(core, move |t| Ok(t.can_hand_over(&from, &to))).await?;
    // ロールを先に付ける(あいだにサーバーが止まっても、次に始まったときに、タスクの付け替えからやり直せるように)
    let (from, to) = (old.id.clone(), new.to_string());
    let took = free
        && with_sessions(core, move |s, _| {
            // 見ているあいだに、会話がさらに移ったか
            let Some(heir) = s.heir(&from).filter(|r| r.id == to).cloned() else { return Ok(false) };
            if matches!(heir.role.or(heir.last_role), Some(Role::Desk | Role::Review)) {
                return Ok(false);
            }
            s.make_lead(&to)?;
            Ok(true)
        })
        .await?;
    if took {
        let (from, to) = (old.id.clone(), new.to_string());
        let tasks = with_tasks(core, move |t| t.hand_over(&from, &to)).await?;
        for t in tasks {
            eprintln!("garenne: タスク {} のタスクリードを、会話が移ったので {} から {new} に替えた", t.id, old.id);
        }
    }
    Ok(())
}

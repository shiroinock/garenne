//! タスクリードの会話が、別の ID のセッションに移ったら、タスクのタスクリードもそちらに替える。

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

/// 終わっているタスクリードの、最後の会話を持つセッションがあれば、そちらをタスクリードにする。会話は移ったが、中断か再開の途中か、
/// 記録できずに、替えられなかったタスクリードを返す
pub(super) async fn follow(core: &Arc<Core>) -> Vec<String> {
    // ほかで付け替えている途中なら、済むのを待つ(呼んだほうが、付け替わったあとを見られるように)
    let mut told = core.following.lock().await;
    let leads = |t: &mut Tasks| Ok(t.all().filter(|t| !t.closed).filter_map(|t| t.lead.clone()).collect());
    let leads: std::collections::BTreeSet<String> = match with_tasks(core, leads).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("garenne: 開いているタスクを読めない: {e:#}");
            return Vec::new();
        }
    };
    let moved = with_sessions(core, move |s, _| {
        let pair = |id: &String| Some((s.get(id)?.clone(), s.heir(id)?.id.clone()));
        Ok(leads.iter().filter_map(pair).collect::<Vec<_>>())
    });
    let mut busy = Vec::new();
    for (old, new) in moved.await.unwrap_or_default() {
        // 終わると知らされるので、また見る。これから始める `Hold::new` は、付け替えが済むのを待つ
        let held = |id: &String| core.again.lock().unwrap_or_else(|e| e.into_inner()).contains(id);
        if held(&old.id) || held(&new) {
            busy.push(old.id);
            continue;
        }
        if let Err(e) = hand_over(core, &old, &new).await {
            eprintln!("garenne: タスクリード {} の会話が {new} に移ったが、タスクを付け替えられない: {e:#}", old.id);
            busy.push(old.id);
        }
    }
    match move_notices(core).await {
        // 何かが変わるたびに見るので、同じわけは1回だけ出す
        Ok(failed) => {
            for (old, why) in failed.iter().filter(|(old, why)| told.get(*old) != Some(*why)) {
                eprintln!("garenne: 前のタスクリード {old} への通知を、いまのタスクリードに移せない: {why}");
            }
            *told = failed;
        }
        Err(e) => eprintln!("garenne: 前のタスクリードへの通知を見られない: {e:#}"),
    }
    busy
}

/// 前のタスクリードに残っている、読まれていない通知を、いまのタスクリードに移す(付け替えたあとで届いたものも。届くたびに見る)。
/// 移せなかったものと、そのわけを返す
async fn move_notices(core: &Arc<Core>) -> Result<std::collections::BTreeMap<String, String>> {
    let pairs = with_tasks(core, |t| {
        let open = t.all().filter(|t| !t.closed);
        let pair = |t: &crate::task::TaskRec| Some((t.past_leads.clone(), t.lead.clone()?));
        Ok(open.filter_map(pair).filter(|(past, _)| !past.is_empty()).collect::<Vec<_>>())
    })
    .await?;
    let c = core.clone();
    let moved = tokio::task::spawn_blocking(move || {
        let mut failed = std::collections::BTreeMap::new();
        for (past, lead) in pairs {
            for old in past {
                if let Err(e) = move_from(&c, &old, &lead) {
                    failed.insert(old, format!("{e:#}"));
                }
            }
        }
        failed
    });
    Ok(moved.await?)
}

fn move_from(core: &Core, old: &str, lead: &str) -> Result<()> {
    let mut store = core.lock();
    let Some((status, nudge)) = store.hand_over(old, lead)? else { return Ok(()) };
    let thread = if nudge || core.queue.failed(lead) { store.codex_thread(lead)? } else { None };
    let left = store.status(old);
    let moved = store.codex_thread(old);
    drop(store);
    for status in [left?, status] {
        let _ = core.changed.send(status);
    }
    core.touch();
    if let Some(thread) = moved? {
        core.queue.tidy(old.to_string(), thread);
    }
    if let Some(thread) = thread {
        core.queue.push(lead.to_string(), thread);
    }
    Ok(())
}

async fn hand_over(core: &Arc<Core>, old: &SessionRec, new: &str) -> Result<()> {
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

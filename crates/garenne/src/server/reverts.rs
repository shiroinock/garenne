//! 済んだチケットの PR が、あとから取り消された(revert)ら、窓口に知らせる。状態は変えない:取り消したあとにどうするか
//! (やり直す・やめる)は、人と窓口が決める。

use super::*;
use crate::ticket::{State, Ticket};
use std::collections::BTreeSet;

/// 済んでから、これだけのあいだ見る
const WATCH_MS: u64 = 14 * 24 * 60 * 60 * 1000;

/// 見に行く間(`GARENNE_REVERTS_POLL_MS`。0 なら見ない)。GitHub に聞くのは、済んだチケットのあるリポジトリごとに1回
pub(super) fn interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_REVERTS_POLL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60 * 60 * 1000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

pub(super) async fn watch(core: Arc<Core>, every: Duration) {
    loop {
        tokio::time::sleep(every).await;
        if let Err(e) = look(&core).await {
            eprintln!("garenne: 取り消された PR を見られない: {e:#}");
        }
    }
}

/// 済みにした根拠の PR
fn grounds(t: &Ticket) -> Vec<&str> {
    let last = t.moves.last().filter(|_| t.state == State::Done);
    last.map(|m| m.merged.iter().chain(m.by_pr.as_ref().map(|p| &p.url)).map(String::as_str).collect())
        .unwrap_or_default()
}

async fn look(core: &Arc<Core>) -> Result<()> {
    let since = crate::store::now_ms().saturating_sub(WATCH_MS);
    let done = with_tickets(core, move |ts| {
        let fresh = |t: &&Ticket| !grounds(t).is_empty() && t.moves.last().is_some_and(|m| m.at_ms >= since);
        Ok(ts.all().into_iter().filter(fresh).cloned().collect::<Vec<_>>())
    })
    .await?;
    let repos: BTreeSet<String> = done.iter().map(|t| t.repo.clone()).collect();
    if repos.is_empty() {
        return Ok(());
    }
    // 伝える相手がいなければ、いるようになってから見る
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return Ok(()) };
    let file = core.data_dir.join("reverts-told.json");
    // 読めなければ、知らせていないとみなす(知らせ損ねるより、もう1度知らせるほうがよい)
    let mut told: BTreeSet<String> =
        std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    for repo in repos {
        let dir = PathBuf::from(&repo);
        let reverts = match tokio::task::spawn_blocking(move || crate::github::reverts(&dir)).await? {
            Ok(r) => r,
            Err(e) => {
                eprintln!("garenne: {repo} の取り消しの PR を、GitHub に聞けない: {e:#}");
                continue;
            }
        };
        for r in reverts {
            for t in done.iter().filter(|t| t.repo == repo) {
                let Some(pr) = grounds(t).into_iter().find(|u| r.undone.iter().any(|x| x == u)) else { continue };
                let key = format!("{} {}", r.url, t.id);
                if told.contains(&key) {
                    continue;
                }
                let body = format!(
                    "済みのチケット {}「{}」の PR {pr} が、{} で取り消された。チケットは済みのまま。やり直すなら、人に聞いてから \
                     `garenne ticket pick {} --human \"<言われたこと>\"` で未着手に戻す。",
                    t.id, t.title, r.url, t.id
                );
                core_notify_as(core, crate::TASK_SENDER, desk.clone(), crate::proto::Kind::Report, body, None).await?;
                told.insert(key);
                let (file, text) = (file.clone(), serde_json::to_vec(&told)?);
                tokio::task::spawn_blocking(move || {
                    let tmp = file.with_extension("tmp");
                    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &file))
                })
                .await??;
            }
        }
    }
    Ok(())
}

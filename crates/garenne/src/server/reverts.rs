//! 済んだチケットの PR が、あとから取り消された(revert)ら、窓口に知らせる。状態は変えない:取り消したあとにどうするか
//! (やり直す・やめる)は、人と窓口が決める。

use super::*;
use crate::ticket::{State, Ticket};
use std::collections::BTreeSet;

/// `reverts-told.json` の中身(伝えた取り消しの PR と、チケット)
pub(crate) type Told = BTreeSet<String>;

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

/// 済みにした根拠の PR。続きが無くなって済みに戻ったものは、前に済んだときの根拠
fn grounds(t: &Ticket) -> Vec<&str> {
    let of = |m: &'_ crate::ticket::Move| !m.merged.is_empty() || m.by_pr.is_some();
    let last = t.moves.iter().rfind(|m| of(m)).filter(|_| t.state == State::Done);
    last.map(|m| m.merged.iter().chain(m.by_pr.as_ref().map(|p| &p.url)).map(String::as_str).collect())
        .unwrap_or_default()
}

/// 取り消し `r` が、済みのチケット `t` の根拠を崩すなら、その PR。取り消したあとに出し直して済ませたものは、崩さない
fn undoes<'a>(r: &crate::github::Revert, t: &'a Ticket) -> Option<&'a str> {
    let all = grounds(t);
    let at = all.iter().position(|u| r.undone.iter().any(|x| x.eq_ignore_ascii_case(u)))?;
    let done = t.moves.last().map_or(0, |m| m.at_ms);
    (at + 1 == all.len() || r.at_ms >= done).then_some(all[at])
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
    // 知らせてから書くので、あいだで落ちると、もう1度知らせる(知らせ損ねるより、よい)
    let mut told: Told = match std::fs::read(&file) {
        Ok(b) => serde_json::from_slice(&b).with_context(|| format!("{} が壊れている", file.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Told::new(),
        Err(e) => return Err(e).with_context(|| format!("{} を読めない", file.display())),
    };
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
                let Some(pr) = undoes(&r, t) else { continue };
                let key = format!("{} {}", r.url, t.id);
                if told.contains(&key) {
                    continue;
                }
                let body = format!(
                    "済みのチケット {}「{}」の PR {pr} が、{} で取り消された。チケットは済みのまま。やり直すなら、人に聞いてから \
                     `garenne ticket pick {} --human \"<言われたこと>\"` で、済みにする前に戻す。",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_revert_counts_only_while_nothing_replaced_it() {
        let ticket = |moves: serde_json::Value| -> Ticket {
            let v = serde_json::json!({ "id": "tk-1", "title": "x", "repo": "/r", "state": "done", "moves": moves });
            serde_json::from_value(v).unwrap()
        };
        let url = |n: u32| format!("https://github.com/Me/Proj/pull/{n}");
        let revert = |n: u32, at_ms| crate::github::Revert { url: url(90), undone: vec![url(n).to_lowercase()], at_ms };
        let t = ticket(serde_json::json!([
            { "to": "done", "merged": [url(1), url(3)], "at_ms": 100 },
            { "to": "assigned", "at_ms": 110 },
            // 足した予定を取りやめて、済みに戻った
            { "to": "done", "at_ms": 120 }
        ]));
        assert_eq!(undoes(&revert(3, 50), &t), Some(url(3).as_str()));
        // 1 を取り消したあと、3 で出し直して済ませた
        assert_eq!(undoes(&revert(1, 50), &t), None);
        assert_eq!(undoes(&revert(1, 200), &t), Some(url(1).as_str()));
        assert_eq!(undoes(&revert(2, 200), &t), None);
    }
}

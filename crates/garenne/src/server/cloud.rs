//! チケットをクラウドのセッションに出すかを決めて、記録に残す(決め方は `crate::cloud`)。本体からはセッションを立てず、出す番に
//! なったことを、窓口に知らせる(`wake`)。

use super::*;
use std::collections::BTreeMap;

/// 公開かどうかを、もう一度 GitHub に聞くまでの長さ(聞けたとき・聞けなかったとき)
const ASK_AGAIN: (u64, u64) = (10 * 60_000, 2 * 60_000);

type Public = std::result::Result<bool, String>;

/// 出すかどうかを見直す間(`GARENNE_CLOUD_POLL_MS`。0 なら決めない)。チケットが変われば、待たずに見直す
pub(super) fn cloud_poll_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_CLOUD_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

pub(super) async fn watch_cloud(core: Arc<Core>, every: Duration) {
    let mut asked: BTreeMap<String, (u64, Public)> = BTreeMap::new();
    loop {
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Err(e) = place(&core, &mut asked).await {
            eprintln!("garenne: チケットをクラウドに出すかを決められない: {e:#}");
        }
        tokio::select! {
            _ = tokio::time::sleep(every) => {}
            _ = core.wake.placing.notified() => {}
        }
    }
}

async fn place(core: &Arc<Core>, asked: &mut BTreeMap<String, (u64, Public)>) -> Result<()> {
    let limits = crate::room::Settings::load()?.cloud;
    let max = limits.max;
    // GitHub に聞くのは、鍵の外で先にする
    let repos = with_tickets(core, move |ts| Ok(ts.to_verify(max))).await?;
    let mut public = BTreeMap::new();
    for repo in repos {
        let now = crate::store::now_ms();
        let known = asked
            .get(&repo)
            .filter(|(at, p)| now.saturating_sub(*at) < if p.is_ok() { ASK_AGAIN.0 } else { ASK_AGAIN.1 });
        let got = match known {
            Some((_, p)) => p.clone(),
            None => {
                let dir = PathBuf::from(&repo);
                let got = tokio::task::spawn_blocking(move || crate::github::public(&dir)).await?;
                // 記録に残し、人にも見せるので、1行にする
                let got = got.map_err(|e| crate::github::one_line(&format!("{e:#}")));
                asked.insert(repo.clone(), (now, got.clone()));
                got
            }
        };
        public.insert(repo, got);
    }
    // 渡している途中のチケットを、出す番にしないように
    let one = core.giving.lock().await;
    let (changed, due) = with_tickets(core, move |ts| {
        let before = ts.turns().len();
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

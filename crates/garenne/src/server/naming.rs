//! 短い名前の無いチケットに、Haiku で名前を付ける(頼み方と決まりは `crate::naming`)。
//!
//! 待たせない:付くまで・付かなかったときは、題を切ったものを見せる(`crate::ticket::Ticket::label`)。

use super::*;
use crate::naming::{BATCH, Want};
use std::collections::{BTreeSet, HashMap};

/// 見る間(`GARENNE_NAMES_POLL_MS`。0 なら付けない)。書いてすぐ直すこともあるので、すぐには頼まない
pub(super) fn names_poll_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_NAMES_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(15_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// 1つのチケット(の、その題)に頼む回数。使えない名前しか返らないものを、頼み続けない
const TRIES: u32 = 3;
/// 続けて答えが取れないときに、次に頼むまでの間(見る間の倍数)。枠切れなどは、しばらく続く
const REST: [u32; 3] = [4, 40, 240];

pub(super) async fn watch_names(core: Arc<Core>, every: Duration) {
    // 題を直したら、また頼めるように、題と組で数える
    let mut tried: HashMap<(String, String), u32> = HashMap::new();
    let (mut failed, mut rest) = (0usize, 0u32);
    loop {
        tokio::time::sleep(every).await;
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if rest > 0 {
            rest -= 1;
            continue;
        }
        let Ok((all, taken)) = with_tickets(&core, |ts| Ok(ts.unnamed())).await else { continue };
        tried.retain(|k, _| all.iter().any(|w| (&w.id, &w.title) == (&k.0, &k.1)));
        let key = |w: &Want| (w.id.clone(), w.title.clone());
        let want: Vec<Want> =
            all.into_iter().filter(|w| tried.get(&key(w)).is_none_or(|n| *n < TRIES)).take(BATCH).collect();
        if want.is_empty() {
            continue;
        }
        match name(&core, &want, taken).await {
            // 答えが取れなかったのは、チケットのせいではないので、回数に数えない
            Ok(false) => {
                rest = REST[failed.min(REST.len() - 1)];
                failed += 1;
            }
            Ok(true) => {
                failed = 0;
                want.iter().for_each(|w| *tried.entry(key(w)).or_default() += 1);
            }
            Err(e) => {
                eprintln!("garenne: チケットの短い名前を付けられない: {e:#}");
                rest = REST[failed.min(REST.len() - 1)];
                failed += 1;
            }
        }
    }
}

/// 頼んで、付ける。答えが取れたか
async fn name(core: &Arc<Core>, want: &[Want], taken: BTreeSet<String>) -> Result<bool> {
    let (c, asked) = (core.clone(), want.to_vec());
    let work = move || -> Result<_> {
        let env = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
        let mut env = crate::session::clean_env(&env.collect());
        env.insert("PWD".into(), c.data_dir.to_string_lossy().into_owned());
        env.remove("OLDPWD");
        let (names, log) = crate::naming::ask(&env, &c.data_dir, &asked, &taken, crate::store::now_ms());
        crate::store::append_json(&crate::naming::file(&c.data_dir), &log)?;
        Ok((names, log.why.is_none()))
    };
    let (names, answered) = tokio::task::spawn_blocking(work).await??;
    if !names.is_empty() {
        let want = want.to_vec();
        with_tickets(core, move |ts| {
            for w in &want {
                if let Some(short) = names.get(&w.id) {
                    ts.name(&w.id, &w.title, short)?;
                }
            }
            Ok(())
        })
        .await?;
        core.touch();
    }
    Ok(answered)
}

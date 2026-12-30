//! 短い名前の無いチケットに、Haiku で名前を付ける(頼み方と決まりは `crate::naming`)。
//!
//! 待たせない:付くまで・付かなかったときは、題を切ったものを見せる(`crate::ticket::Ticket::label`)。

use super::*;
use crate::naming::{BATCH, Want};
use crate::session::Agent;
use std::collections::{BTreeSet, HashMap};

/// 見る間(`GARENNE_NAMES_POLL_MS`。0 なら付けない)。書いてすぐ直すこともあるので、すぐには頼まない
pub(super) fn names_poll_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_NAMES_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(15_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// 1つのチケット(の、その題)に頼む回数。使えない名前しか返らないものを、頼み続けない
const TRIES: u32 = 3;
/// 続けて答えが取れないときに、次に頼むまでの間(見る間の倍数。1分・10分・1時間・6時間)。枠切れなどは、しばらく続く
const REST: [u32; 4] = [4, 40, 240, 1440];

pub(super) async fn watch_names(core: Arc<Core>, every: Duration) {
    // 題を直したら、また頼めるように、題と組で覚える。使えない名前しか返らなかった回数と、1つだけで頼んでも答えが取れなかった回数
    let mut tried: HashMap<(String, String), u32> = HashMap::new();
    let mut broke: HashMap<(String, String), u32> = HashMap::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let (mut failed, mut rest, mut size) = (0usize, 0u32, BATCH);
    loop {
        tokio::time::sleep(every).await;
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        rest = rest.saturating_sub(1);
        let Ok((all, taken)) = with_tickets(&core, |ts| Ok(ts.unnamed())).await else { continue };
        let key = |w: &Want| (w.id.clone(), w.title.clone());
        let now: BTreeSet<_> = all.iter().map(key).collect();
        tried.retain(|k, _| now.contains(k));
        broke.retain(|k, _| now.contains(k));
        seen.retain(|k| now.contains(k));
        // 間を置いているあいだは、まだ頼んだことの無いものだけ
        let ask = |w: &Want| tried.get(&key(w)).is_none_or(|n| *n < TRIES) && (rest == 0 || !seen.contains(&key(w)));
        let mut want: Vec<Want> = all.into_iter().filter(ask).collect();
        // 取れなかったものは後に回す
        want.sort_by_key(|w| broke.get(&key(w)).copied());
        want.truncate(size);
        if want.is_empty() {
            continue;
        }
        seen.extend(want.iter().map(key));
        let answered = name(&core, &want, taken).await.unwrap_or_else(|e| {
            eprintln!("garenne: チケットの短い名前を付けられない: {e:#}");
            false
        });
        if answered {
            (failed, rest, size) = (0, 0, (size * 2).min(BATCH));
            want.iter().for_each(|w| *tried.entry(key(w)).or_default() += 1);
        } else if let [one] = &want[..] {
            *broke.entry(key(one)).or_default() += 1;
            // 間を置いているあいだに頼んだものは、間を延ばさない(新しいものの数だけ、延びてしまう)
            if rest == 0 {
                rest = REST[failed.min(REST.len() - 1)];
                failed += 1;
            }
        } else {
            // 中の1つのせいかもしれないので、すぐに分けて頼む(1つのために、ほかのものを止めないように)
            want.iter().for_each(|w| _ = seen.remove(&key(w)));
            size = want.len() / 2;
        }
    }
}

/// 頼んで、付ける。答えが取れたか
async fn name(core: &Arc<Core>, want: &[Want], taken: BTreeSet<String>) -> Result<bool> {
    let (c, asked) = (core.clone(), want.to_vec());
    let work = move || -> Result<_> {
        let env = crate::auth::step_env(Agent::Claude, &c.data_dir.to_string_lossy()).map_err(|e| format!("{e:#}"));
        let (names, log) = crate::naming::ask(env, &c.data_dir, &asked, &taken, crate::store::now_ms());
        crate::store::append_json(&crate::naming::file(&c.data_dir), &log)?;
        Ok((names, log.why.is_none()))
    };
    let (names, answered) = tokio::task::spawn_blocking(work).await??;
    if !names.is_empty() {
        let want = want.to_vec();
        with_tickets(core, move |ts| {
            for w in &want {
                if let Some(short) = names.get(&w.id) {
                    ts.name(w, short)?;
                }
            }
            Ok(())
        })
        .await?;
        core.touch();
    }
    Ok(answered)
}

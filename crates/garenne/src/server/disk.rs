//! ディスクが線を越えたときに、片付けをきつくする。仕事は止めず、消すのは、作り直せる組み立てたものだけ

use super::*;
use crate::disk::{self, Keep, Level};
use std::collections::BTreeSet;

/// 続けてきつくしない長さ(全部の枠を見るので)
const AGAIN: Duration = Duration::from_secs(1800);

/// 段が終わったあとの片付けと、量の記録
pub(super) async fn after_step(core: Arc<Core>) {
    let c = core.clone();
    let Ok(level) = tokio::task::spawn_blocking(move || disk::level_now(&c.data_dir)).await else { return };
    steps::tidy_claude(core.clone(), level.keep(), false).await;
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    if let Ok(_one) = ONE.try_lock() {
        let c = core.clone();
        let _ = tokio::task::spawn_blocking(move || disk::note(&c.data_dir)).await;
    }
    tighten(core).await;
}

/// 段が流れていなくても、空きが減ったら片付ける(見るのは空きと、前に量ったものだけなので、軽い)
pub(super) async fn watch(core: Arc<Core>, every: Duration) {
    // 前の本体が、消している途中で終わったもの(線を越えていなくても)
    let _ = tokio::task::spawn_blocking(finish).await;
    loop {
        tokio::time::sleep(every).await;
        tighten(core.clone()).await;
    }
}

/// 線を越えていれば、全部の枠と試しの置き場を、きつめに片付ける。空きが足りないときは、使っていない枠の組み立てたものも消す
pub(super) async fn tighten(core: Arc<Core>) {
    static LAST: tokio::sync::Mutex<Option<tokio::time::Instant>> = tokio::sync::Mutex::const_new(None);
    let Ok(mut last) = LAST.try_lock() else { return };
    let again = disk::every().map_or(AGAIN, |ms| AGAIN.min(Duration::from_millis(ms)));
    if last.is_some_and(|t| t.elapsed() < again) {
        return;
    }
    let c = core.clone();
    let Ok(level) = tokio::task::spawn_blocking(move || disk::level_now(&c.data_dir)).await else { return };
    if level == Level::Fine {
        return;
    }
    *last = Some(tokio::time::Instant::now());
    let from = std::time::Instant::now();
    let before = disk::least_free(&core.data_dir);
    let mut emptied = Vec::new();
    if let Err(e) = run(&core, level, &mut emptied).await {
        eprintln!("garenne: ディスクの片付けをきつくできない: {e:#}");
    }
    let data = core.data_dir.clone();
    let write = move || disk::tightened(&data, level, before, from.elapsed(), emptied);
    let _ = tokio::task::spawn_blocking(write).await;
}

/// 枠の置き場所で、消している途中だったものの続きをする
fn finish() {
    let Some(root) = crate::worktree::root().ok().and_then(|r| std::fs::canonicalize(r).ok()) else { return };
    let busy = |p: &Path| crate::trial::commands().map(|now| now.contains(&format!("{}/", p.display())));
    if let Err(e) = crate::discard::resume(&root, busy) {
        eprintln!("garenne: 片付けの続きができない: {e:#}");
    }
}

async fn run(core: &Arc<Core>, level: Level, emptied: &mut Vec<PathBuf>) -> Result<()> {
    let keep = level.keep();
    let Some(root) = crate::worktree::root().ok().and_then(|r| std::fs::canonicalize(r).ok()) else { return Ok(()) };
    // 仕事の記録にある枠だけ(人が置いたものと、ほかの置き場の garenne の枠には触らない。リンクに替えてあれば、先は別の枠かもしれない)
    let real = |p: &PathBuf| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    let slots = |all: BTreeSet<PathBuf>| -> BTreeSet<PathBuf> {
        all.iter().filter_map(|p| std::fs::canonicalize(p).ok()).filter(|p| p.starts_with(&root)).collect()
    };
    let known: BTreeSet<PathBuf> =
        with_tasks(core, |t| Ok(t.all().map(|t| PathBuf::from(&t.worktree)).collect())).await?;
    let known = slots(known.into_iter().filter(real).collect());
    let (data, all) = (core.data_dir.clone(), known.clone());
    tokio::task::spawn_blocking(move || {
        finish();
        crate::trial::tidy(keep);
        all.iter().for_each(|s| crate::target::tidy(s, &data, keep));
    })
    .await?;
    steps::tidy_claude(core.clone(), keep, true).await;
    if level != Level::Low {
        return Ok(());
    }
    for slot in known {
        // 空きが戻れば、残りは消さない(次の仕事の組み立てが遅くなるので)
        if disk::level_now(&core.data_dir) != Level::Low {
            break;
        }
        // 見てから脇に置くまでに、仕事が枠を使い始めないように。消すのは、鍵を放してから(ほかの頼みを待たせない)
        let gone = {
            let _slots = core.slots.lock().await;
            // こちらは、リンクの先も守る
            let open = slots(with_tasks(core, |t| Ok(t.used_worktrees())).await?);
            if open.contains(&slot) {
                continue;
            }
            let (root, slot) = (root.clone(), slot.clone());
            tokio::task::spawn_blocking(move || crate::target::empty(&root, &slot)).await?
        };
        match gone {
            Ok(None) => {}
            Ok(Some(gone)) => {
                emptied.push(slot);
                // 1つ消せなくても、残りは片付ける
                if let Err(e) = tokio::task::spawn_blocking(move || gone.remove()).await? {
                    eprintln!("garenne: 使っていない枠を片付けられない: {e:#}");
                }
            }
            Err(e) => eprintln!("garenne: 使っていない枠を片付けられない: {e:#}"),
        }
    }
    Ok(())
}

/// 片付けのきつさ(段の終わりに、その場で見る)
pub(super) fn keep_now(data: &Path) -> Keep {
    disk::level_now(data).keep()
}

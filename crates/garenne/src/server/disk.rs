//! ディスクが線を越えたときに、片付けをきつくする。仕事は止めず、消すのは、cargo などが作った古いものだけ。使っていない枠でも、
//! `target` を丸ごとは消さない(人が置いたものと見分けられない)。それでも空きが足りなければ、窓口に知らせる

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
    loop {
        tokio::time::sleep(every).await;
        tighten(core.clone()).await;
    }
}

/// 線を越えていれば、全部の枠・試しの置き場・一時フォルダを、きつめに片付ける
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
    let mut told = false;
    match run(&core, level.keep()).await {
        Ok(slots) => match tell_low(&core, slots).await {
            Ok(t) => told = t,
            Err(e) => eprintln!("garenne: ディスクの空きが足りないことを知らせられない: {e:#}"),
        },
        Err(e) => eprintln!("garenne: ディスクの片付けをきつくできない: {e:#}"),
    }
    let data = core.data_dir.clone();
    let write = move || disk::tightened(&data, level, before, from.elapsed(), told);
    let _ = tokio::task::spawn_blocking(write).await;
}

/// 片付けて、見た枠を返す
async fn run(core: &Arc<Core>, keep: Keep) -> Result<BTreeSet<PathBuf>> {
    let raw = crate::worktree::root()?;
    let Ok(root) = std::fs::canonicalize(&raw) else { return Ok(BTreeSet::new()) };
    // 仕事の記録にある枠だけ(人が置いたものと、ほかの置き場の garenne の枠には触らない)。途中がリンクなら、先は別の枠かもしれない
    let known: BTreeSet<PathBuf> =
        with_tasks(core, |t| Ok(t.all().map(|t| PathBuf::from(&t.worktree)).collect())).await?;
    let real = |p: &PathBuf| {
        let rel = p.strip_prefix(&raw).or_else(|_| p.strip_prefix(&root)).ok()?;
        std::fs::canonicalize(p).ok().filter(|r| *r == root.join(rel))
    };
    let known: BTreeSet<PathBuf> = known.iter().filter_map(real).collect();
    let (data, all) = (core.data_dir.clone(), known.clone());
    tokio::task::spawn_blocking(move || {
        crate::trial::tidy(keep);
        all.iter().for_each(|s| crate::target::tidy(s, &data, keep));
    })
    .await?;
    steps::tidy_claude(core.clone(), keep, true).await;
    Ok(known)
}

/// 片付けても空きが足りなければ、使っていない枠の `target` の量を、窓口に知らせる(このあいだ知らせていれば、しない)。知らせたか
async fn tell_low(core: &Arc<Core>, slots: BTreeSet<PathBuf>) -> Result<bool> {
    if disk::level_now(&core.data_dir) != Level::Low || disk::told_lately(&core.data_dir) {
        return Ok(false);
    }
    // 伝える相手がいなければ、いるようになってから
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return Ok(false) };
    let real = |p: PathBuf| std::fs::canonicalize(&p).unwrap_or(p);
    let open: BTreeSet<PathBuf> = with_tasks(core, |t| Ok(t.used_worktrees())).await?.into_iter().map(real).collect();
    let data = core.data_dir.clone();
    let body = tokio::task::spawn_blocking(move || {
        let idle = slots.difference(&open).map(|s| s.join("target")).filter(|t| t.is_dir());
        let idle = idle.map(|t| (t.clone(), disk::size_of(&t))).collect();
        Some(disk::low_text(idle, disk::least_free(&data)?, &disk::Limits::load().unwrap_or_default()))
    });
    let Some(body) = body.await? else { return Ok(false) };
    core_notify_as(core, crate::TASK_SENDER, desk, crate::proto::Kind::Report, body, None).await?;
    Ok(true)
}

/// 片付けのきつさ(段の終わりに、その場で見る)
pub(super) fn keep_now(data: &Path) -> Keep {
    disk::level_now(data).keep()
}

//! GitHub Actions で決まった時刻に動くワークフロー(`runs.toml` に書いたもの)が成功しなかったら、メインエージェントに知らせる。
//! 1回の失敗につき1度だけ。成功した回と、動かすものが無くて飛ばした回は、知らせない。
//!
//! 時間で決めるわけ:GitHub からこの Mac には知らせが届かないので、こちらから見に行くしかない。どの回まで見たかは、時刻でなく
//! 回の番号で決める。

use super::*;
use crate::runs::{Seen, Watched, backoff, fresh};
use std::collections::HashMap;
use std::time::Instant;

fn env_ms(name: &str, or: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or)
}

/// 見に行く時刻が来たかを確かめる間(`GARENNE_RUNS_POLL_MS`。0 なら見ない)。GitHub には、時刻が来たときだけ聞く
pub(super) fn interval() -> Option<Duration> {
    let ms = env_ms("GARENNE_RUNS_POLL_MS", 60_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// 続けて読めなかった数と、次に読み直す時
type Failing = HashMap<String, (u32, Instant)>;

pub(super) async fn watch(core: Arc<Core>, every: Duration) {
    let first = Duration::from_millis(env_ms("GARENNE_RUNS_RETRY_MS", 60_000));
    let mut failing = Failing::new();
    loop {
        tokio::time::sleep(every).await;
        if let Err(e) = look(&core, first, &mut failing).await {
            eprintln!("garenne: 決まった時刻に動くワークフローの結果を見られない: {e:#}");
        }
    }
}

async fn look(core: &Arc<Core>, first: Duration, failing: &mut Failing) -> Result<()> {
    let all = tokio::task::spawn_blocking(crate::runs::load).await??;
    if all.is_empty() {
        return Ok(());
    }
    // 伝える相手がいなければ、いるようになってから見る
    if holder_of(core, crate::session::Role::Desk).await.is_err() {
        return Ok(());
    }
    let file = core.data_dir.join("runs-seen.json");
    let mut seen: Seen = match std::fs::read(&file) {
        Ok(b) => serde_json::from_slice(&b).with_context(|| format!("{} が壊れている", file.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Seen::new(),
        Err(e) => return Err(e).with_context(|| format!("{} を読めない", file.display())),
    };
    for w in all {
        let key = format!("{} {}", w.repo, w.file);
        let now = crate::store::now_ms();
        if !w.due(seen.get(&key), now) || failing.get(&key).is_some_and(|(_, again)| Instant::now() < *again) {
            continue;
        }
        match look_at(core, &w, &key, now, &mut seen, &file).await {
            Ok(()) => drop(failing.remove(&key)),
            // 1つを見られなくても、ほかを見る
            Err(e) => {
                let fails = failing.get(&key).map_or(0, |f| f.0).saturating_add(1);
                let wait = backoff(first, fails);
                failing.insert(key, (fails, Instant::now() + wait));
                let (repo, file, secs) = (&w.repo, &w.file, wait.as_secs());
                eprintln!("garenne: {repo} の {file} の結果を見られない({fails} 回目。{secs} 秒後に読み直す): {e:#}");
            }
        }
    }
    Ok(())
}

async fn look_at(
    core: &Arc<Core>,
    w: &Watched,
    key: &str,
    now: u64,
    seen: &mut Seen,
    file: &std::path::Path,
) -> Result<()> {
    let (dir, name) = (PathBuf::from(&w.repo), w.file.clone());
    let (at, runs) = tokio::task::spawn_blocking(move || crate::github::scheduled_runs(&dir, &name)).await??;
    let was = seen.get(key).map_or(0, |l| l.at_ms);
    let last = seen.get(key).filter(|l| l.repo == at.to_string());
    let (over, mut next) = fresh(runs, last, now);
    next.repo = at.to_string();
    let mut left: Vec<_> = over.into_iter().filter_map(|(r, how)| Some((r, how?))).collect();
    while !left.is_empty() {
        let (run, how) = left.remove(0);
        let url = format!("https://{at}/actions/runs/{}", run.database_id);
        let body = format!(
            "GitHub で決まった時刻に動く「{}」が、{how}:{url}\n\
             原因を調べて、人に報告する。撮った画像などは早く消えることがあるので、先に取り出す。",
            w.name
        );
        // 宛て先は、GitHub の答えを待つあいだに替わることがあるので、ここで見る
        let desk = holder_of(core, crate::session::Role::Desk).await?;
        core_notify_once(core, &desk, crate::proto::Kind::Report, body, format!("run {url}")).await?;
        // 知らせるたびに書く。残りは、終わっていない回と同じに扱い、途中で落ちても次に見る
        let mut part = next.clone();
        part.open.extend(left.iter().map(|(r, _)| r.number));
        part.at_ms = was;
        seen.insert(key.into(), part);
        write(seen, file).await?;
    }
    seen.insert(key.into(), next);
    write(seen, file).await
}

async fn write(seen: &Seen, file: &std::path::Path) -> Result<()> {
    let (to, text) = (file.to_path_buf(), serde_json::to_vec(seen)?);
    let put = move || {
        let tmp = to.with_extension("tmp");
        std::fs::write(&tmp, text).and_then(|()| crate::discard::swap(&tmp, &to))
    };
    Ok(tokio::task::spawn_blocking(put).await??)
}

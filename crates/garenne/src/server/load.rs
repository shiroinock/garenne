//! Mac の重さを、短い間で見て残す(まとめ方は `crate::load`)。

use super::*;
use crate::load::{Keeper, Known, Meter, Owner, Work};

/// 見る間(`GARENNE_LOAD_POLL_MS`。0 なら見ない)
pub(super) fn load_poll_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_LOAD_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(10_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

pub(super) async fn watch_load(core: Arc<Core>, every: Duration) {
    let (mut meter, mut keeper, mut ticks) = (Meter::default(), Keeper::default(), None);
    let mut day = 0;
    let mut told = false;
    loop {
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let known = known(&core).await;
        let c = core.clone();
        let look = tokio::task::spawn_blocking(move || {
            let now = crate::store::now_ms();
            if now / 86_400_000 != day {
                day = now / 86_400_000;
                crate::load::prune(&c.data_dir, now);
            }
            let res = look(&c.data_dir, now, &known, &mut meter, &mut keeper, &mut ticks);
            (res, meter, keeper, ticks, day)
        });
        let Ok((res, m, k, t, d)) = look.await else { return };
        (meter, keeper, ticks, day) = (m, k, t, d);
        // 続けて失敗しても、同じことを書き続けない
        match res {
            Err(e) if !told => {
                told = true;
                eprintln!("garenne: Mac の重さを残せない: {e:#}");
            }
            Err(_) => {}
            Ok(()) => told = false,
        }
        tokio::time::sleep(every).await;
    }
}

fn look(
    data_dir: &Path,
    now: u64,
    known: &Known,
    meter: &mut Meter,
    keeper: &mut Keeper,
    ticks: &mut Option<(u64, u64)>,
) -> Result<()> {
    let before = cost_us();
    let mac = crate::room::mac()?;
    let load = crate::load::load_now().context("負荷を取れない")?;
    let was = std::mem::replace(ticks, crate::load::cpu_ticks());
    let cpu = crate::load::cpu_percent(was, *ticks);
    // `ps` を使えないところ(sandbox の中など)でも、全体の数字は残す
    let tops = processes().map(|p| meter.take(now, &p, known)).unwrap_or_default();
    let cost = cost_us().saturating_sub(before);
    crate::load::append(data_dir, &keeper.line(now, load, cpu, &mac, tops, cost))
}

fn processes() -> Option<Vec<crate::load::Proc>> {
    let out = std::process::Command::new("ps")
        .args(["-axo", "pid=,ppid=,rss=,time=,comm="])
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| crate::load::parse_ps(&String::from_utf8_lossy(&out.stdout)))
}

/// このスレッドと、終わった子が使った CPU。ほかの子が同じときに終わると、その分も入る
fn cost_us() -> u64 {
    let used = |who| {
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(who, &mut u) };
        [u.ru_utime, u.ru_stime].iter().map(|t| t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64).sum::<u64>()
    };
    let mut t: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000 + used(libc::RUSAGE_CHILDREN)
}

/// プロセスを仕事に結び付けるための、今の様子
async fn known(core: &Arc<Core>) -> Known {
    let jobs = core.heavy_queue.lock().unwrap_or_else(|e| e.into_inner()).running().to_vec();
    let recs = with_sessions(core, |s, _| Ok(s.all().filter(|r| !r.stopped).cloned().collect::<Vec<_>>()));
    let recs = recs.await.unwrap_or_default();
    let ids: Vec<String> = recs.iter().map(|r| r.id.clone()).collect();
    let works = with_tasks(core, move |t| {
        let work = |r: &crate::task::TaskRec| Work { id: r.id.clone(), title: r.title.clone() };
        let job = |j: crate::queue::Job| {
            let task = j.task.and_then(|id| t.get(&id).map(work));
            Some((j.proc?.0, Owner::Job { id: j.id, cmd: j.cmd, task }))
        };
        // 2つ持つセッションは、どちらのものか分からないので、題を付けない
        let one = |id: &String| match &t.held(id)[..] {
            [one] => Some(work(one)),
            _ => None,
        };
        Ok((jobs.into_iter().filter_map(job).collect(), ids.iter().map(one).collect::<Vec<_>>()))
    });
    let (jobs, tasks) = works.await.unwrap_or_default();
    let mirror = core.mirror();
    let pid = |r: &crate::session::SessionRec| {
        // シェルのペインのエージェントは、シェルでなくラッパーから下を数える
        if r.pane {
            return r.wrapper_pid;
        }
        mirror.get(&r.pty_sock)?.list.as_ref()?.iter().find(|i| i.id == r.pty)?.pid
    };
    let tasks = tasks.into_iter().chain(std::iter::repeat(None));
    let sessions =
        recs.iter().zip(tasks).filter_map(|(r, task)| Some((pid(r)?, Owner::Session { id: r.id.clone(), task })));
    Known { jobs, sessions: sessions.collect() }
}

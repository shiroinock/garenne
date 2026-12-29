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
    let since = std::time::Instant::now();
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
            let res = look(&c.data_dir, now, since, &known, &mut meter, &mut keeper, &mut ticks);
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
    since: std::time::Instant,
    known: &Known,
    meter: &mut Meter,
    keeper: &mut Keeper,
    ticks: &mut Option<(u64, u64)>,
) -> Result<()> {
    let before = thread_us();
    let mac = crate::room::mac()?;
    let load = crate::load::load_now().context("負荷を取れない")?;
    let was = std::mem::replace(ticks, crate::load::cpu_ticks());
    let cpu = crate::load::cpu_percent(was, *ticks);
    // `ps` を使えないところ(sandbox の中など)でも、全体の数字は残す
    // 重いと `ps` の答えが遅れるので、CPU の差を割る長さは、答えた時刻どうしで取る
    let (tops, ps_us) = match processes(data_dir) {
        Some((p, us)) => (meter.take(since.elapsed().as_millis() as u64, &p, known), us),
        None => Default::default(),
    };
    let cost = thread_us().saturating_sub(before) + ps_us;
    crate::load::append(data_dir, &keeper.line(now, load, cpu, &mac, tops, cost))
}

/// `ps` の答えと、`ps` が使った CPU(マイクロ秒)
fn processes(data_dir: &Path) -> Option<(Vec<crate::load::Proc>, u64)> {
    use std::io::{Read, Seek};
    // パイプで受けると、同じときに立てたほかの子に書き口が渡ることがあり、その子が終わるまで待ち続ける(`runner.rs`)。
    // 名前を消したファイルで受ける
    let path = data_dir.join("load.ps");
    let _ = std::fs::remove_file(&path);
    let mut opts = std::fs::OpenOptions::new();
    let mut file = opts.read(true).write(true).create_new(true).mode(0o600).open(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    let child = std::process::Command::new("ps")
        .args(["-axo", "pid=,ppid=,rss=,time=,comm="])
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stdout(file.try_clone().ok()?)
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    // ほかの子の分が混ざらないように、この子だけの使った分を取る
    let mut status = 0;
    let mut used: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::wait4(child.id() as libc::pid_t, &mut status, 0, &mut used) } < 0 || status != 0 {
        return None;
    }
    let mut out = Vec::new();
    file.rewind().ok()?;
    file.read_to_end(&mut out).ok()?;
    let us = [used.ru_utime, used.ru_stime].iter().map(|t| t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64).sum();
    Some((crate::load::parse_ps(&String::from_utf8_lossy(&out)), us))
}

/// このスレッドが使った CPU(マイクロ秒)
fn thread_us() -> u64 {
    let mut t: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as u64 * 1_000_000 + t.tv_nsec as u64 / 1000
}

/// タスクのワークフローが、いちばん新しく流したコマンド(もう終わっていることもある)
fn step_proc(r: &crate::task::TaskRec) -> Option<(u32, u64)> {
    r.flow.as_ref()?.proc.as_ref().map(|p| (p.pid, p.start))
}

/// プロセスを仕事に結び付けるための、今の様子
async fn known(core: &Arc<Core>) -> Known {
    let jobs = core.heavy_queue.lock().unwrap_or_else(|e| e.into_inner()).running().to_vec();
    let recs = with_sessions(core, |s, _| Ok(s.all().filter(|r| !r.stopped).cloned().collect::<Vec<_>>()));
    let recs = recs.await.unwrap_or_default();
    let ids: Vec<String> = recs.iter().map(|r| r.id.clone()).collect();
    let works = with_tasks(core, move |t| {
        let work = |r: &crate::task::TaskRec| Work { id: r.id.clone(), title: r.title.clone() };
        let mut known = Known::default();
        for j in jobs {
            let rec = j.task.as_deref().and_then(|id| t.get(id));
            // ワークフローの段は、列にはプロセスが載らないので、タスクの記録から引く
            let proc = j.proc.or_else(|| step_proc(rec?));
            if let Some((pid, start)) = proc
                && !proc_gone(pid, start)
            {
                known.jobs.insert(pid, Owner::Job { id: j.id, cmd: j.cmd, task: rec.map(work) });
            }
        }
        // 列に載らない段(レビューなど)
        for r in t.all().filter(|r| !r.closed) {
            if let (Some(flow), Some((pid, start))) = (&r.flow, step_proc(r))
                && !proc_gone(pid, start)
            {
                known.jobs.entry(pid).or_insert_with(|| Owner::Step { step: flow.at.clone(), task: work(r) });
            }
        }
        // 2つ持つセッションは、どちらのものか分からないので、題を付けない
        let one = |id: &String| match &t.held(id)[..] {
            [one] => Some(work(one)),
            _ => None,
        };
        Ok((known, ids.iter().map(one).collect::<Vec<_>>()))
    });
    let (mut known, tasks) = works.await.unwrap_or_default();
    let mirror = core.mirror();
    let pid = |r: &crate::session::SessionRec| {
        // シェルのペインのエージェントは、シェルでなくラッパーから下を数える
        // 終わったものの番号は、ほかのプロセスに使い回されうるので使わない
        if r.pane {
            return r.wrapper_pid.filter(|p| r.wrapper_start.is_some_and(|s| !proc_gone(*p, s)));
        }
        mirror.get(&r.pty_sock)?.list.as_ref()?.iter().find(|i| i.id == r.pty && i.exit.is_none())?.pid
    };
    let tasks = tasks.into_iter().chain(std::iter::repeat(None));
    known.sessions = recs
        .iter()
        .zip(tasks)
        .filter_map(|(r, task)| Some((pid(r)?, Owner::Session { id: r.id.clone(), task })))
        .collect();
    known
}

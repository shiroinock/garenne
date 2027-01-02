//! 重い処理の列(`garenne queue`)への頼み:並ぶ・流し始める・終わりを見る・一覧する。

use super::*;
use crate::places::{Facts, Offer, Space};
use crate::queue::{Job, Limits, Queue, QueueView, Site};

/// 流しているものが終わったかを見る間
const LOOK: Duration = Duration::from_millis(200);

/// 頼んだセッションが動いているかを見る間。続けて2回いなければ、終わったとみなす
const LOOK_ASKER: Duration = Duration::from_secs(3);

/// 短いものを並べる余裕ができていないかを、待っているあいだに見る間
const LOOK_ROOM: Duration = Duration::from_secs(5);

const ASKER_ENDED: &str = "頼んだセッションが終わったので、列から外した";
const WITHDRAWN: &str = "人が画面から取り下げたので、流していない。もう一度流してよいかは、人に確かめる";

pub(super) async fn with_queue<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut Queue) -> T + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    let work = move || {
        let mut q = c.heavy_queue.lock().unwrap_or_else(|e| e.into_inner());
        let before = q.count();
        let got = f(&mut q);
        if q.count() != before {
            c.touch();
        }
        got
    };
    Ok(tokio::task::spawn_blocking(work).await?)
}

/// 実行先の様子を聞き直すまで。使えないものは、早めに聞き直す
const ASK_AGAIN: Duration = Duration::from_secs(300);
const ASK_DOWN_AGAIN: Duration = Duration::from_secs(15);

/// 使えない実行先に聞き直すまで(`GARENNE_SITE_DOWN_POLL_MS`)
fn ask_down_again() -> Duration {
    let ms = std::env::var("GARENNE_SITE_DOWN_POLL_MS").ok().and_then(|v| v.parse().ok());
    ms.map_or(ASK_DOWN_AGAIN, Duration::from_millis)
}

/// 列で流しているものの中から頼んだものと、中身を送れなかったものが、流せる先の無いまま待つ長さ
const NESTED_WAIT: Duration = Duration::from_secs(60);

/// 実行先ごとの、前に聞いた事実(だめだったなら、わけ)と、聞いた時刻
#[derive(Default)]
pub(super) struct Sites {
    known: std::collections::HashMap<crate::places::Connect, (Option<std::time::Instant>, Result<Facts, String>)>,
    /// 最後に聞けた事実(つながらなくなっても残す)
    heard: std::collections::HashMap<crate::places::Connect, Facts>,
    /// 前に設定を読んだときの、名前とつなぎ先
    at: std::collections::HashMap<String, crate::places::Connect>,
}

/// 実行先の、いまの様子(選びたい順)。分けていなければ空。設定が読めなければ、どこでも流せないものとする(ここではさせないと
/// 決めたことを、読めないあいだに始めないように)。聞きに行くのは裏でして、待たせない
async fn sites(core: &Arc<Core>) -> Vec<Site> {
    use crate::places::{self, Connect};
    let down = |name: &str, why: String| Site {
        offer: Offer { name: name.into(), facts: Facts::new(), space: Space::Down(why) },
        slots: 1,
        heard: false,
        host: None,
        lifted: Facts::new(),
    };
    let all = match tokio::task::spawn_blocking(places::load).await {
        Ok(Ok(all)) => all,
        Ok(Err(e)) => return vec![down("places.toml", crate::visible_line(&format!("{e:#}")))],
        Err(_) => return vec![down("places.toml", "読めない".into())],
    };
    if places::plain(&all) {
        return Vec::new();
    }
    let mut out = Vec::new();
    for p in all {
        // 仕事だけを任せる先
        if p.connect == Connect::Handoff {
            continue;
        }
        let (known, heard) = {
            let mut s = core.sites.lock().unwrap_or_else(|e| e.into_inner());
            s.at.insert(p.name.clone(), p.connect.clone());
            let new = || (None, Err("まだ聞いていない".to_string()));
            let (at, got) = s.known.entry(p.connect.clone()).or_insert_with(new);
            let stale = at.is_none_or(|t| t.elapsed() > if got.is_ok() { ASK_AGAIN } else { ask_down_again() });
            let got = got.clone();
            if stale {
                // 答えを待つあいだに、重ねて聞かない
                *at = Some(std::time::Instant::now());
                ask_site(core, p.connect.clone());
            }
            (got, s.heard.get(&p.connect).cloned())
        };
        out.push(site(&p, known, heard));
    }
    out
}

/// 設定に書いた `p` の、いまの様子。`known` は、いま分かっていること(使えなければ、わけ)。`heard` は、最後に聞けた事実
fn site(p: &crate::places::Place, known: Result<Facts, String>, heard: Option<Facts>) -> Site {
    use crate::places::{Connect, HERE};
    let ok = known.is_ok();
    let (mut found, space) = match known {
        Ok(found) => (found, Space::Free),
        Err(why) => (heard.clone().unwrap_or_default(), Space::Down(why)),
    };
    if ok && p.name == HERE {
        found.extend(["display", "human-files"].map(|w| (w.to_string(), "true".to_string())));
    }
    Site {
        offer: Offer { name: p.name.clone(), facts: p.facts(&found), space },
        slots: p.slots,
        heard: ok || heard.is_some(),
        host: match &p.connect {
            Connect::Ssh { host, key } if ok => Some(crate::far::Host { host: host.clone(), key: key.clone() }),
            _ => None,
        },
        lifted: p.except.iter().filter_map(|w| Some((w.clone(), found.get(w)?.clone()))).collect(),
    }
}

/// `top` を落とす前に、その中(自分も含めて)の、ほかの実行先で流しているものの呼び手に、止めるよう頼み、向こうに伝えて終わるのを待つ
/// (すぐ落とすと、向こうで流れ続ける)
async fn let_far_stop(core: &Arc<Core>, top: (u32, u64)) {
    let far = with_queue(core, move |q| {
        let far: Vec<_> = q.running().iter().filter(|j| !j.is_here()).filter_map(|j| j.proc).collect();
        if far.is_empty() {
            return far;
        }
        let family = crate::process::Family::whole(top);
        far.into_iter().filter(|p| *p == top || family.has(p.0)).collect()
    });
    let far = far.await.unwrap_or_default();
    for (pid, start) in &far {
        if !proc_gone(*pid, *start) {
            unsafe { libc::kill(*pid as i32, libc::SIGTERM) };
        }
    }
    let begun = std::time::Instant::now();
    while begun.elapsed() < Duration::from_secs(20) && !far.iter().all(|(pid, start)| proc_gone(*pid, *start)) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// 送ろうとしたら、つながらなかった。次に聞き直すまで、使わない
async fn site_is_down(core: &Arc<Core>, name: &str, why: String) {
    let mut s = core.sites.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = s.at.get(name).cloned() {
        s.known.insert(at, (Some(std::time::Instant::now()), Err(crate::visible_line(&why))));
    }
}

fn ask_site(core: &Arc<Core>, at: crate::places::Connect) {
    use crate::places::Connect;
    let core = core.clone();
    tokio::spawn(async move {
        let to = at.clone();
        let ask = move || match to {
            Connect::Ssh { host, key } => crate::far::hello(&crate::far::Host { host, key }),
            _ => Ok(crate::places::facts_here()),
        };
        let got = match tokio::task::spawn_blocking(ask).await {
            Ok(r) => r.map_err(|e| crate::visible_line(&format!("{e:#}"))),
            Err(_) => Err("聞けない".into()),
        };
        {
            let mut s = core.sites.lock().unwrap_or_else(|e| e.into_inner());
            if let Ok(facts) = &got {
                s.heard.insert(at.clone(), facts.clone());
            }
            s.known.insert(at, (Some(std::time::Instant::now()), got));
        }
        // 使えるようになっていれば、待っていたものを始める
        Box::pin(pump(&core)).await;
    });
}

/// ディスクの空きを待たせ始めたものと、待たせ終わったものを、記録に残す
fn note_held(q: &mut Queue, data: &Path, why: Option<&str>, started: &[Job], limits: Limits, sites: &[Site]) {
    use crate::disk::WaitEnd;
    for (id, since) in q.held.clone() {
        let end = if started.iter().any(|j| j.id == id) {
            WaitEnd::Started
        } else if !q.is_waiting(id) {
            WaitEnd::Left
        } else if why.is_none() {
            WaitEnd::Freed
        } else {
            continue;
        };
        q.held.remove(&id);
        crate::disk::wait_ended(data, id, since, end);
    }
    let Some(why) = why else { return };
    for j in q.held_now(limits, sites, crate::room::mac_has_room) {
        if let std::collections::btree_map::Entry::Vacant(e) = q.held.entry(j.id) {
            e.insert(crate::store::now_ms());
            crate::disk::wait_begun(data, &j, why);
        }
    }
}

/// 枠の空いているだけ流し始める
async fn pump(core: &Arc<Core>) {
    // 終わろうとしているなら始めない(待っているものは、次の本体に並び直す)
    if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let sites = sites(core).await;
    let data = core.data_dir.clone();
    let start = move |q: &mut Queue| {
        let why = crate::disk::short(&data);
        q.full = why.is_some();
        let limits = Limits::load().0;
        let started = q.start_ready(limits, &sites, crate::room::mac_has_room);
        note_held(q, &data, why.as_deref(), &started, limits, &sites);
        (started, q.full)
    };
    let (started, full) = with_queue(core, start).await.unwrap_or_default();
    if full {
        // 待たせているあいだに、作り直せるものを片付ける(続けては、しない)
        tokio::spawn(disk::tighten(core.clone()));
    }
    for job in started {
        watch_job(core, job);
    }
}

/// 前の本体が流し始めて、まだ動いているものの終わりを見る
pub(super) fn watch_running(core: &Arc<Core>) {
    let running = core.heavy_queue.lock().unwrap_or_else(|e| e.into_inner()).running().to_vec();
    for job in running {
        watch_job(core, job);
    }
}

/// 流しているものが終わったら、枠を空けて次を流す。頼んだセッションが先に終わったら、流しているものも止める
fn watch_job(core: &Arc<Core>, job: Job) {
    let Some((pid, start)) = job.proc else { return };
    let core = core.clone();
    tokio::spawn(async move {
        let asker = asker_ended(&core, job.by.clone());
        tokio::pin!(asker);
        let mut stopping = false;
        while !proc_gone(pid, start) {
            tokio::select! {
                _ = tokio::time::sleep(LOOK) => {}
                _ = &mut asker, if !stopping => {
                    stopping = true;
                    eprintln!("garenne: 頼んだセッションが終わったので、流しているものを止める(PID {pid})");
                    // 止めて空いた枠で、同じセッションの待っているものを流し始めないように、先に外す
                    if let Some(by) = job.by.clone() {
                        let _ = with_queue(&core, move |q| q.leave_all(&by)).await;
                    }
                    let_far_stop(&core, (pid, start)).await;
                    let stop = move || crate::runner::stop_left(Some((pid, start)), &[], None, false);
                    let _ = tokio::task::spawn_blocking(stop).await;
                }
            }
        }
        let started = with_queue(&core, move |q| q.started_at(job.id)).await.ok().flatten();
        // ほかで流したものは、送った中身で確かめてある([`queue_sent`])。そのあとで手元が変わっていてもよい
        let far = !job.is_here();
        let look = move || started.filter(|(dir, head)| far || crate::queue::commit_at(dir).as_ref() == Some(head));
        let head = tokio::task::spawn_blocking(look).await.ok().flatten().map(|(_, head)| head);
        let _ = with_queue(&core, move |q| q.finish_at(job.id, head)).await;
        pump(&core).await;
    });
}

/// 頼んだセッションが終わるまで待つ(人や、本体の知らないセッションなら、いつまでも待つ)
async fn asker_ended(core: &Arc<Core>, by: Option<String>) {
    let Some(by) = by else { return std::future::pending().await };
    let mut gone = 0;
    while gone < 2 {
        tokio::time::sleep(LOOK_ASKER).await;
        let id = by.clone();
        let rec = with_sessions(core, move |s, _| Ok(s.get(&id).cloned())).await.ok().flatten();
        let ended = match rec {
            Some(r) => matches!(agent_running(core, &r).await, Ok(false)),
            None => false,
        };
        gone = if ended { gone + 1 } else { 0 };
    }
}

/// 人が画面からする、列の操作
pub(super) enum QueueAct {
    First,
    Withdraw,
    Stop,
}

pub(super) async fn queue_act(core: &Arc<Core>, act: QueueAct, w: crate::queue::Which) -> Result<()> {
    match act {
        QueueAct::First => {
            with_queue(core, move |q| q.first(w)).await??;
            core.touch();
        }
        QueueAct::Withdraw => {
            let job = with_queue(core, move |q| q.withdraw(w)).await??;
            tell_asker(core, &job, "を取り下げた(まだ流していない)。流し直してよいかは、人に確かめる").await;
            // 頼んだ側が受け取って終わるまで待つ。その前に本体が入れ替わると、次の本体に並び直して流れてしまう
            // (この頼みが終わるまで、本体は入れ替わらない)
            let gone = || job.proc.is_none_or(|(pid, start)| proc_gone(pid, start));
            for _ in 0..30 {
                if gone() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        QueueAct::Stop => {
            let (job, proc) = with_queue(core, move |q| q.stoppable(w)).await??;
            // 止める前に伝える(あとだと、シグナルで落ちたのを先に見て、流し直してしまう)
            tell_asker(core, &job, "を、流している途中で止める。流し直してよいかは、人に確かめる").await;
            if let Err(e) = with_queue(core, move |q| q.stopping(w)).await? {
                tell_asker(
                    core,
                    &job,
                    "は、止める前に終わっていた。結果を見て、途中で止まっていれば、流し直してよいかを人に確かめる",
                )
                .await;
                return Err(e);
            }
            let_far_stop(core, proc).await;
            let left = tokio::task::spawn_blocking(move || crate::runner::stop_asked(proc)).await?;
            if let Some((pid, _)) = left.first() {
                anyhow::bail!("止めたが、残っているものがある(PID {pid})");
            }
            // 終わったと気付いて枠を空けるまで待つ(すぐ聞き直した画面に、まだ動いているように出ないように)
            for _ in 0..30 {
                if with_queue(core, move |q| !q.running().iter().any(|j| j.id == w.id)).await? {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
    pump(core).await;
    Ok(())
}

/// 人が列から外すことを、頼んだセッションに伝える。黙って消えると、エージェントが、落ちたと思って流し直す
async fn tell_asker(core: &Arc<Core>, job: &Job, what: &str) {
    let Some(by) = job.by.clone() else { return };
    let cmd: String = crate::visible_line(&job.cmd).chars().take(200).collect();
    let body = format!("人が、重い処理の列の「{cmd}」{what}。");
    if let Err(e) = core_notify(core, by, crate::proto::Kind::Info, body).await {
        eprintln!("garenne: 列から外したことを、頼んだセッションに伝えられない: {e:#}");
    }
}

/// リソースモニターに見せるもの
pub(super) async fn monitor(core: &Arc<Core>) -> Result<crate::monitor::Monitor> {
    // 終わったものを先に取る(あいだに終わったものが、両方に入らないように)
    let from = crate::store::now_ms().saturating_sub(crate::monitor::SPAN_MS);
    let done = with_queue(core, move |q| q.done_since(from)).await?;
    let queue = queue_view(core).await?;
    let names = with_tickets(core, |ts| Ok(ts.task_names())).await?;
    let now = crate::store::now_ms();
    let c = core.clone();
    let made = move || crate::monitor::make(&crate::load::read(&c.data_dir, from, now), &done, &queue, &names, now);
    Ok(tokio::task::spawn_blocking(made).await?)
}

pub(super) async fn queue_view(core: &Arc<Core>) -> Result<QueueView> {
    let sites = sites(core).await;
    let data = core.data_dir.clone();
    let mut v = with_queue(core, move |q| {
        let (limits, warning) = Limits::load();
        let full = crate::disk::short(&data);
        let no_room = || Some(format!("短いものを並べて流せない: {:#}", crate::room::Settings::load().err()?));
        let warning = warning.or_else(|| no_room().filter(|_| limits.short > 0));
        let all: Vec<String> = full.iter().cloned().chain(crate::disk::bad_config()).chain(warning).collect();
        let mut v = q.view(limits, &sites, (!all.is_empty()).then(|| all.join("\n")));
        // いつ空くかは分からないので、始まる見込みを出さない
        for j in v.waiting.iter_mut().filter(|j| full.is_some() && q.needs_disk(&j.job, &sites)) {
            (j.eta_ms, j.ends_ms, j.disk) = (None, None, true);
        }
        v
    })
    .await?;
    let tasks: Vec<Option<String>> = v.running.iter().chain(&v.waiting).map(|j| j.job.task.clone()).collect();
    let by: Vec<Option<String>> = v.running.iter().chain(&v.waiting).map(|j| j.job.by.clone()).collect();
    let names = with_tickets(core, |ts| Ok(ts.task_names())).await?;
    let titles = with_tasks(core, move |t| {
        let name = |r: &crate::task::TaskRec| names.get(&r.id).unwrap_or(&r.title).clone();
        Ok(tasks.iter().map(|id| t.get(id.as_deref()?).map(name)).collect::<Vec<_>>())
    })
    .await?;
    let roles =
        with_sessions(core, move |s, _| Ok(by.iter().map(|id| s.get(id.as_deref()?)?.role).collect::<Vec<_>>()))
            .await?;
    for ((j, title), role) in v.running.iter_mut().chain(&mut v.waiting).zip(titles).zip(roles) {
        (j.title, j.role) = (title, role);
    }
    Ok(v)
}

/// 並んで、順番が来たら1行返す。呼び手は、そのあと自分をコマンドに置き換えるので、`pid` の終わりを見る。
/// 待つあいだに呼び手が切れたら、列から外す
pub(super) async fn queue_run(
    mut rd: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut wr: tokio::net::unix::OwnedWriteHalf,
    core: Arc<Core>,
    from: Option<String>,
    pid: Option<i32>,
    op: Op,
) -> Result<()> {
    let Op::QueueRun { cmd, cwd, task, weight, priority, alone, queued_ms, needs, at, avoid, down, nested } = op else {
        unreachable!()
    };
    if let Some((name, why)) = down {
        site_is_down(&core, &name, why).await;
    }
    let proc = pid.and_then(|p| u32::try_from(p).ok()).and_then(|p| Some((p, process_start(p)?)));
    if proc.is_none() {
        return send(&mut wr, &Response::err("呼び手のプロセスが分からない")).await;
    }
    let dir = PathBuf::from(&cwd);
    let by = from.clone();
    let (task, place) = with_tasks(&core, move |t| {
        // 2つ持つセッションが、どちらでもないフォルダで流すなら、どのタスクのものともしない(環境の ID は、元のタスクの
        // ものなので使わない)
        let rec = match by.as_deref().filter(|s| !t.held(s).is_empty()) {
            Some(s) => t.here(s, Some(Path::new(&cwd))).unwrap_or(None),
            None => task.as_deref().and_then(|id| t.get(id)),
        };
        // タスクの中からほかのリポジトリで流したものを、このタスクのリポジトリの記録と混ぜない
        let real = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
        let here = |t: &&crate::task::TaskRec| [&t.worktree, &t.repo].iter().any(|d| real(&cwd).starts_with(real(d)));
        let repo = rec.filter(here).map(|t| t.repo.clone());
        Ok((rec.map(|t| t.id.clone()), repo.unwrap_or(cwd)))
    })
    .await?;
    let by = from.clone();
    // 時計のずれや戻りで、先頭に割り込まないように
    let queued_ms = queued_ms.min(crate::store::now_ms());
    let job = Job {
        by,
        task,
        proc,
        alone,
        needs,
        wish: at,
        avoid: avoid.clone(),
        ..Job::new(place, cmd, weight, priority, queued_ms)
    };
    let add = move |q: &mut Queue| {
        let got = q.add(job);
        if nested {
            q.note_outer(got.0);
        }
        got
    };
    let (id, mut turn) = with_queue(&core, add).await?;
    pump(&core).await;
    let first = Response { ok: true, queue: Some(queue_view(&core).await?), queued: Some(id), ..Default::default() };
    let begun = std::time::Instant::now();
    let cannot_send = !avoid.is_empty();
    let waited = async {
        send(&mut wr, &first).await?;
        let mut sink = [0u8; 64];
        let asker = asker_ended(&core, from.clone());
        tokio::pin!(asker);
        let mut look = tokio::time::interval(LOOK_ROOM);
        loop {
            tokio::select! {
                biased;
                got = &mut turn => {
                    let res = match got {
                        Ok(()) => {
                            let at = with_queue(&core, move |q| {
                                let j = q.running().iter().find(|j| j.id == id)?;
                                Some(crate::proto::At { name: j.sent.as_ref()?.at.clone(), host: j.host.clone() })
                            });
                            let at = at.await?;
                            // コマンドが何かを変える前に、どの commit で流すのかを見ておく。ほかへ送るものは、送った中身が
                            // 分かってから決める([`queue_sent`])
                            if at.as_ref().is_none_or(|a| a.name == crate::places::HERE) {
                                let d = dir.clone();
                                let head = tokio::task::spawn_blocking(move || crate::queue::commit_at(&d)).await?;
                                if let Some(head) = head {
                                    with_queue(&core, move |q| q.starts_at(id, dir, head)).await?;
                                }
                            }
                            Response { ok: true, at, ..Default::default() }
                        }
                        Err(_) if with_queue(&core, move |q| q.was_withdrawn(id)).await? => Response::err(WITHDRAWN),
                        Err(_) => Response::err(ASKER_ENDED),
                    };
                    return send(&mut wr, &res).await;
                }
                // 呼び手は何も送らないので、読めたら切れている
                n = rd.read(&mut sink) => if n.unwrap_or(0) == 0 { return Ok(()) },
                _ = &mut asker => {
                    // 後ろに並ぶ、同じセッションの待っているものを流し始めないように、一緒に外す
                    if let Some(by) = from {
                        with_queue(&core, move |q| q.leave_all(&by)).await?;
                    }
                    return send(&mut wr, &Response::err(ASKER_ENDED)).await;
                }
                _ = look.tick() => {
                    pump(&core).await;
                    // 外側の枠を持ったまま待つものと、中身を送れなかったものは、しばらく待っても流せる先が無ければ、断る
                    if (nested || cannot_send) && begun.elapsed() > NESTED_WAIT {
                        let sites = sites(&core).await;
                        if let Some(why) = with_queue(&core, move |q| q.stuck(id, &sites)).await? {
                            let why = format!("流せる先が無い({why})");
                            return send(&mut wr, &Response::err(why)).await;
                        }
                    }
                }
            }
        }
    }
    .await;
    // もう流し始めていれば、何もしない
    let left = move |q: &mut Queue| {
        q.inside.remove(&id);
        q.leave(id)
    };
    with_queue(&core, left).await?;
    // 後ろのものを待たせていたなら、始める
    pump(&core).await;
    waited
}

/// 順番の来たものを、ほかの実行先へ送り出した。流す中身 `tree` が、流した場所 `cwd`(checkout の根)の commit のものと同じとき
/// だけ、その commit で流したと数える
pub(super) async fn queue_sent(
    core: &Arc<Core>,
    pid: Option<i32>,
    number: String,
    tree: String,
    cwd: String,
) -> Result<()> {
    let proc = pid.and_then(|p| u32::try_from(p).ok()).and_then(|p| Some((p, process_start(p)?)));
    let proc = proc.context("呼び手のプロセスが分からない")?;
    let t = tree.clone();
    let id = with_queue(core, move |q| q.sent(proc, number, t)).await?.context("ほかの実行先で流しているものが無い")?;
    let dir = PathBuf::from(cwd);
    let d = dir.clone();
    let of = move || {
        let git = |args: &[&str]| crate::worktree::git(&d, args).ok().map(|t| t.trim().to_string());
        let root = git(&["rev-parse", "--show-prefix"])?.is_empty();
        let head = git(&["rev-parse", "HEAD"])?;
        let same = git(&["rev-parse", "--verify", &format!("{head}^{{tree}}")])? == tree;
        (root && same).then_some(head)
    };
    if let Some(head) = tokio::task::spawn_blocking(of).await? {
        with_queue(core, move |q| q.starts_at(id, dir, head)).await?;
    }
    Ok(())
}

/// 本体が流す段の順番。落とすと、列か枠から外れる
pub(super) struct Turn {
    core: Arc<Core>,
    id: u64,
}

impl Drop for Turn {
    fn drop(&mut self) {
        let (core, id) = (self.core.clone(), self.id);
        tokio::spawn(async move {
            let left = move |q: &mut Queue| {
                q.leave(id);
                q.finish(id);
            };
            let _ = with_queue(&core, left).await;
            pump(&core).await;
        });
    }
}

/// タスク `t` の段を列に入れ、順番を待つ。`keep` が偽になったら、待つのをやめて None を返す
pub(super) async fn step_turn(
    core: &Arc<Core>,
    t: &crate::task::TaskRec,
    name: String,
    keep: impl Fn() -> bool + Clone + Send + 'static,
) -> Result<Option<Turn>> {
    use crate::queue::{Priority, Weight};
    let job = Job {
        by: None,
        task: Some(t.id.clone()),
        // 本体が止まれば段も止まるので、立て直したあとに枠を戻さない
        proc: None,
        alone: false,
        // 段は、まだこの機械だけで流す
        needs: vec![],
        wish: Some(crate::places::HERE.into()),
        avoid: vec![],
        ..Job::new(t.repo.clone(), name, Weight::Heavy, Priority::Normal, crate::store::now_ms())
    };
    let (id, mut started) = with_queue(core, move |q| q.add(job)).await?;
    let turn = Turn { core: core.clone(), id };
    let mut look = tokio::time::interval(LOOK_ROOM);
    loop {
        tokio::select! {
            biased;
            got = &mut started => {
                let go = got.is_ok() && tokio::task::spawn_blocking(keep).await?;
                return Ok(go.then_some(turn));
            }
            _ = look.tick() => pump(core).await,
            _ = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
        if !tokio::task::spawn_blocking(keep.clone()).await? {
            return Ok(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::{Connect, Place};

    #[test]
    fn what_a_place_told_last_is_kept_while_it_is_down() {
        let written = Facts::from([("data".to_string(), "private".to_string())]);
        let connect = Connect::Ssh { host: "check@mini".into(), key: None };
        let p = Place { name: "mini".into(), connect, slots: 2, written, except: vec![] };
        let told = Facts::from([("xcode".to_string(), "26.1".to_string())]);
        let up = site(&p, Ok(told.clone()), Some(told.clone()));
        assert!(up.heard && up.host.is_some() && up.offer.space == Space::Free);
        // 事実は残るが、送る先には選ばれない
        let down = site(&p, Err("つながらない".into()), Some(told));
        assert!(down.heard && down.host.is_none() && down.offer.space == Space::Down("つながらない".into()));
        assert_eq!(down.offer.facts, up.offer.facts);
        // まだ聞いていなければ、書いてあることだけ
        let new = site(&p, Err("まだ聞いていない".into()), None);
        assert!(!new.heard && !new.offer.facts.contains_key("xcode") && new.offer.facts["data"] == "private");
    }
}

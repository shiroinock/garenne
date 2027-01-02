//! つないだままの口:知らせの購読(follow)と、画面用の口。

use super::*;

/// 状態を返し、変わるたびに流す。呼び手が切れたら終わる
pub(super) async fn follow(
    mut rd: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut wr: tokio::net::unix::OwnedWriteHalf,
    core: Arc<Core>,
    session: String,
) -> Result<()> {
    // 先に購読してから今の状態を読む(あいだの変化を落とさないように)
    let mut rx = core.changed.subscribe();
    let c = core.clone();
    let s = session.clone();
    let first = tokio::task::spawn_blocking(move || c.lock().status(&s)).await?;
    let first = match first {
        Ok(s) => s,
        Err(e) => return send(&mut wr, &Response::err(format!("{e:#}"))).await,
    };
    let mut last = Some(first.clone());
    send(&mut wr, &Response { ok: true, status: Some(first), ..Default::default() }).await?;
    let mut sink = [0u8; 64];
    loop {
        tokio::select! {
            // 呼び手が閉じたら終わる(呼び手は何も送らない)
            n = rd.read(&mut sink) => { if n.unwrap_or(0) == 0 { return Ok(()); } continue; }
            r = rx.recv() => match r {
                Ok(s) if s.session == session => {}
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
        }
        // 流れてきた値ではなく、今の状態を読んで送る(取りこぼしのあとに古い状態が届いて、済んだ位置が
        // 戻って見えないように)。前に送ったものと同じなら送らない
        let (c, s) = (core.clone(), session.clone());
        let st = tokio::task::spawn_blocking(move || c.lock().status(&s)).await??;
        if Some(&st) == last.as_ref() {
            continue;
        }
        last = Some(st.clone());
        let mut s = serde_json::to_string(&st)?;
        s.push('\n');
        if wr.write_all(s.as_bytes()).await.is_err() {
            return Ok(());
        }
    }
}

/// 画面用の口:一覧が変わったと知らされてから作り直すまで待つ間(続けて変わったものをまとめる)
pub(super) const SCREEN_SETTLE: Duration = Duration::from_millis(20);
/// 画面用の口:知らせが無くても一覧を作り直す間(ラッパーが殺されたシェルのペインのエージェントや、見張れない前の版の
/// 持ち手のセッションは、変わっても知らせが来ないので)。作り直して同じなら流さない
pub(super) const SCREEN_REFRESH: Duration = Duration::from_secs(5);

/// 別の作業で答える、画面からの頼み
enum Ask {
    /// CLI の口と同じもの
    Op(Op),
    Recent {
        session: String,
        limit: u32,
    },
    Answer {
        ask: String,
        choice: String,
        text: Option<String>,
        note: Option<String>,
    },
    Board,
    Monitor,
    Unread(Option<crate::since::MarkAct>),
    Queue(QueueAct, crate::queue::Which),
    Task(String),
    TaskFile {
        task: String,
        blob: String,
        name: Option<String>,
    },
    Ticket(crate::ticket::TicketAct),
    Routine(crate::routine::RoutineAct),
    Phone(PhoneAct),
    Skills(SkillsAct),
}

#[derive(Clone, Copy)]
enum SkillsAct {
    Show,
    Install,
    Remove,
}

async fn skills_op(core: &Core, act: SkillsAct) -> Result<crate::skills_view::SkillsView> {
    let data = core.data_dir.clone();
    let done = tokio::task::spawn_blocking(move || {
        let exe = std::env::current_exe()?;
        match act {
            SkillsAct::Show => {}
            SkillsAct::Install => _ = crate::skills::install(&data, &exe)?,
            SkillsAct::Remove => _ = crate::skills::remove(&data)?,
        }
        let view = crate::skills_view::view(&data, &exe);
        if let SkillsAct::Show = act { view } else { view.context("変えたが、いまの様子を読めない") }
    })
    .await?;
    // 使うバージョンが変わると、前のバージョンで動いているセッションも変わる
    if !matches!(act, SkillsAct::Show) {
        core.touch();
    }
    done
}

/// 画面用の口の1つのつなぎ。頼みを1行ずつ読み、答えと一覧を1行ずつ書く(書くのは1つの作業にまとめる)
pub(super) async fn screen_conn(stream: UnixStream, core: Arc<Core>) -> Result<()> {
    use crate::queue::Which;
    use crate::routine::RoutineAct;
    use crate::screen::{Describe, MIN_REVISION, REVISION, Reply, ScreenMessage, ScreenOp, ScreenRequest};
    use crate::ticket::TicketAct;
    match stream.peer_cred() {
        Ok(c) if c.uid() == unsafe { libc::getuid() } => {}
        _ => return Ok(()),
    }
    let (rd, mut wr) = stream.into_split();
    let (tx, mut out) = tokio::sync::mpsc::channel::<ScreenMessage>(64);
    tokio::spawn(async move {
        while let Some(m) = out.recv().await {
            let Ok(mut line) = serde_json::to_string(&m) else { continue };
            line.push('\n');
            if wr.write_all(line.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    let reply = |r: Reply| {
        let tx = tx.clone();
        async move {
            let _ = tx.send(ScreenMessage::Reply(r)).await;
        }
    };
    let mut rd = BufReader::new(rd);
    let mut hello = false;
    let mut sub: Option<tokio::task::JoinHandle<()>> = None;
    let res = loop {
        let mut raw = Vec::new();
        match (&mut rd).take(MAX_LINE).read_until(b'\n', &mut raw).await {
            Ok(0) => break Ok(()),
            Ok(_) if !raw.ends_with(b"\n") && raw.len() as u64 >= MAX_LINE => {
                reply(Reply::err(0, "頼みの行が長すぎる")).await;
                break Ok(());
            }
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
        let req: ScreenRequest = match serde_json::from_slice(&raw) {
            Ok(r) => r,
            Err(e) => {
                // 読めなくても、番号が読めれば番号を付けて断る
                let id = serde_json::from_slice::<serde_json::Value>(&raw).ok().and_then(|v| v.get("id")?.as_u64());
                reply(Reply::err(id.unwrap_or(0), format!("頼みが読めない: {e}"))).await;
                continue;
            }
        };
        let id = req.id;
        let ask = match req.op {
            ScreenOp::Describe => {
                let d = Describe { revision: REVISION, min_revision: MIN_REVISION, schema: crate::screen::schema() };
                reply(Reply { id, ok: true, describe: Some(d), ..Default::default() }).await;
                continue;
            }
            ScreenOp::Hello { revision } => {
                if (MIN_REVISION..=REVISION).contains(&revision) {
                    hello = true;
                    reply(Reply { id, ok: true, ..Default::default() }).await;
                } else {
                    let msg = format!("口の版が合わない(本体は {MIN_REVISION}〜{REVISION}、画面は {revision})");
                    reply(Reply::err(id, msg)).await;
                }
                continue;
            }
            _ if !hello => {
                reply(Reply::err(id, "先に hello で版を伝える")).await;
                continue;
            }
            ScreenOp::Subscribe => {
                // 答えを先に書いてから流し始める(一覧より前に、購読の答えが届くように)。もう流していれば、止めて
                // 流し直す(送り直した画面にも、最初に今の一覧が届くように)
                reply(Reply { id, ok: true, ..Default::default() }).await;
                if let Some(old) = sub.take() {
                    old.abort();
                }
                sub = Some(tokio::spawn(screen_subscribe(core.clone(), tx.clone())));
                continue;
            }
            ScreenOp::Start { agent, model, effort, prompt, cwd, env, cols, rows, role, no_role } => {
                Ask::Op(Op::Start {
                    agent,
                    model,
                    effort,
                    tier: None,
                    why: Some(crate::pick::Why::Named),
                    choices: Vec::new(),
                    prompt,
                    cwd,
                    env,
                    cols,
                    rows,
                    role,
                    no_role,
                    for_task: None,
                    environment: None,
                })
            }
            ScreenOp::Stop { session } => Ask::Op(Op::Stop { id: session }),
            ScreenOp::Relaunch { session, env, cols, rows } => {
                Ask::Op(Op::RelaunchSession { id: session, env, cols, rows })
            }
            ScreenOp::TaskPause { task, reason } => Ask::Op(Op::PauseTask { id: task, reason, human: None }),
            ScreenOp::TaskResume { task, env, cols, rows } => {
                Ask::Op(Op::ResumeTask { id: task, only: false, human: None, env, cols, rows })
            }
            ScreenOp::SetRole { session, role } => Ask::Op(Op::SetRole { id: session, role, relaunch: false }),
            ScreenOp::Peek { session } => Ask::Op(Op::Peek { session }),
            ScreenOp::Recent { session, limit } => Ask::Recent { session, limit },
            ScreenOp::Answer { ask, choice, text, note } => Ask::Answer { ask, choice, text, note },
            ScreenOp::Board => Ask::Board,
            ScreenOp::Monitor => Ask::Monitor,
            ScreenOp::Unread => Ask::Unread(None),
            ScreenOp::UnreadRead { keys } => Ask::Unread(Some(crate::since::MarkAct::Read { keys })),
            ScreenOp::UnreadBack { keys } => Ask::Unread(Some(crate::since::MarkAct::Unread { keys })),
            ScreenOp::QueueFirst { job: id, queued_ms } => Ask::Queue(QueueAct::First, Which { id, queued_ms }),
            ScreenOp::QueueWithdraw { job: id, queued_ms } => Ask::Queue(QueueAct::Withdraw, Which { id, queued_ms }),
            ScreenOp::QueueStop { job: id, queued_ms } => Ask::Queue(QueueAct::Stop, Which { id, queued_ms }),
            ScreenOp::Task { task } => Ask::Task(task),
            ScreenOp::TaskFile { task, blob, name } => Ask::TaskFile { task, blob, name },
            ScreenOp::TicketAdd { title, body, repo, priority } => Ask::Ticket(TicketAct::Add {
                title,
                short: None,
                body,
                change: None,
                cwd: repo,
                priority,
                after: Vec::new(),
                said: None,
                place: Default::default(),
            }),
            ScreenOp::TicketPick { ticket, seen } => {
                Ask::Ticket(TicketAct::Pick { id: ticket, said: None, seen: Some(seen) })
            }
            ScreenOp::TicketOrder { tickets } => Ask::Ticket(TicketAct::Order { ids: tickets }),
            ScreenOp::TicketUnpick { ticket, seen } => {
                Ask::Ticket(TicketAct::Unpick { id: ticket, said: None, seen: Some(seen) })
            }
            ScreenOp::TicketCancel { ticket, seen } => {
                Ask::Ticket(TicketAct::Cancel { id: ticket, said: None, seen: Some(seen) })
            }
            ScreenOp::RoutineOn { name, config } => Ask::Routine(RoutineAct::On { name, seen: Some(config) }),
            ScreenOp::RoutineOff { name } => Ask::Routine(RoutineAct::Off { name }),
            ScreenOp::Phone => Ask::Phone(PhoneAct::Show),
            ScreenOp::PhoneSwitch { on } => Ask::Phone(PhoneAct::Switch(on)),
            ScreenOp::PhonePair => Ask::Phone(PhoneAct::Pair),
            ScreenOp::PhoneUnpair => Ask::Phone(PhoneAct::Unpair),
            ScreenOp::PhoneRemove { device } => Ask::Phone(PhoneAct::Remove(device)),
            ScreenOp::PhoneStage { device, operate } => Ask::Phone(PhoneAct::Stage(device, operate)),
            ScreenOp::Skills => Ask::Skills(SkillsAct::Show),
            ScreenOp::SkillsInstall => Ask::Skills(SkillsAct::Install),
            ScreenOp::SkillsRemove => Ask::Skills(SkillsAct::Remove),
        };
        // 終わろうとしていれば断る。数えてから見る
        let busy = Busy::new(&core.busy);
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            reply(Reply::err(id, STOPPING)).await;
            continue;
        }
        // 立てるのは時間がかかるので、ほかの頼みを待たせないよう、別の作業で答える。画面からの頼みは人の頼み
        let (core, tx) = (core.clone(), tx.clone());
        tokio::spawn(async move {
            let _busy = busy;
            let (mut list, mut shown, mut page, mut path, mut phone) = (None, None, None, None, None);
            let (mut seen, mut unread, mut skills) = (None, None, None);
            let res = match ask {
                Ask::Recent { session, limit } => recent(&core, session, limit).await.map(|r| {
                    list = Some(r);
                    Response { ok: true, ..Default::default() }
                }),
                Ask::Answer { ask, choice, text, note } => answer_on_screen(&core, ask, choice, text, note)
                    .await
                    .map(|()| Response { ok: true, ..Default::default() }),
                Ask::Board => board(&core).await.map(|b| {
                    shown = Some(Box::new(b));
                    Response { ok: true, ..Default::default() }
                }),
                Ask::Monitor => monitor(&core).await.map(|m| {
                    seen = Some(Box::new(m));
                    Response { ok: true, ..Default::default() }
                }),
                Ask::Unread(act) => slides(&core, act).await.map(|u| {
                    unread = Some(Box::new(u));
                    Response { ok: true, ..Default::default() }
                }),
                Ask::Queue(act, w) => {
                    queue_act(&core, act, w).await.map(|()| Response { ok: true, ..Default::default() })
                }
                Ask::Task(id) => task_page(&core, id).await.map(|p| {
                    page = Some(Box::new(p));
                    Response { ok: true, ..Default::default() }
                }),
                Ask::TaskFile { task, blob, name } => task_file(&core, task, blob, name).await.map(|p| {
                    path = Some(p);
                    Response { ok: true, ..Default::default() }
                }),
                Ask::Ticket(act) => ticket_op(&core, act, None, true).await,
                Ask::Routine(act) => routine_op(&core, act, None, true).await,
                Ask::Phone(act) => phone_op(&core, act).await.map(|v| {
                    phone = Some(Box::new(v));
                    Response { ok: true, ..Default::default() }
                }),
                Ask::Skills(act) => skills_op(&core, act).await.map(|v| {
                    skills = Some(Box::new(v));
                    Response { ok: true, ..Default::default() }
                }),
                Ask::Op(op @ Op::Peek { .. }) => {
                    let c = core.clone();
                    let req = Request {
                        v: proto::VERSION,
                        from: None,
                        data: None,
                        from_dir: None,
                        via: Default::default(),
                        op,
                    };
                    match tokio::task::spawn_blocking(move || answer(&c, req)).await {
                        Ok(r) => r,
                        Err(e) => Err(anyhow::anyhow!("本体の中で失敗した: {e}")),
                    }
                }
                Ask::Op(op) => sessions_op(&core, op, None).await,
            };
            let r = match res {
                Ok(r) if r.ok => Reply {
                    id,
                    ok: true,
                    hint: r.hint,
                    session: r.session,
                    role: r.role,
                    unassigned: r.unassigned,
                    notices: r.notices,
                    recent: list,
                    board: shown,
                    monitor: seen,
                    unread,
                    task: page,
                    path,
                    phone,
                    skills,
                    ..Default::default()
                },
                Ok(r) => Reply::err(id, r.error.unwrap_or_default()),
                Err(e) => Reply::err(id, format!("{e:#}")),
            };
            let _ = tx.send(ScreenMessage::Reply(r)).await;
        });
    };
    if let Some(s) = sub {
        s.abort();
    }
    res
}

/// 最近の知らせの、返す数と本文の合計の上限(1行の JSON で返すので、大きくなりすぎないように)
const RECENT_MAX: usize = 200;
const RECENT_BYTES: usize = 512 * 1024;

/// `session` 宛ての最近の知らせに、送り手の役とタスクを添える
async fn recent(core: &Arc<Core>, session: String, limit: u32) -> Result<Vec<crate::screen::RecentNotice>> {
    let c = core.clone();
    let got =
        tokio::task::spawn_blocking(move || c.lock().recent(&session, (limit as usize).min(RECENT_MAX), RECENT_BYTES));
    let mut out: Vec<_> = {
        let got = got.await??;
        let sessions = core.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let of = |(notice, read): (proto::Notice, bool)| {
            let r = sessions.get(&notice.from);
            let role = r.as_ref().and_then(|r| r.role.or(r.last_role));
            let cwd = r.as_ref().map(|r| r.cwd.clone());
            crate::screen::RecentNotice { notice, read, role, cwd, task: None, title: None }
        };
        got.into_iter().map(of).collect()
    };
    with_tasks(core, move |t| {
        for n in &mut out {
            // 続きのタスクを受けたセッションは、開いているほうのタスクで示す
            let mine =
                || t.all().filter(|t| t.sessions.contains(&n.notice.from)).max_by_key(|t| (!t.closed, t.created_ms));
            let about = n.notice.about.as_ref().and_then(|id| t.get(id));
            n.cwd = match about {
                Some(a) => Some(a.path_base(t.all(), &n.notice.from, n.cwd.take())),
                None => n.cwd.take(),
            };
            let mine = about.or_else(mine);
            (n.task, n.title) = mine.map(|t| (t.id.clone(), t.title.clone())).unzip();
        }
        Ok(out)
    })
    .await
}

/// 画面に一覧を流し続ける。最初は今の一覧で、あとは変わったと知らされるたびに作り直し、前に流したものと違えば流す
pub(super) async fn screen_subscribe(core: Arc<Core>, tx: tokio::sync::mpsc::Sender<crate::screen::ScreenMessage>) {
    use crate::screen::{ScreenMessage, Snapshot};
    let mut changed = core.screen.subscribe();
    let mut last: Option<Snapshot> = None;
    loop {
        // 作り直す前に印を付ける(作り直しているあいだの変化は、次の回で拾う)
        changed.borrow_and_update();
        let made = async {
            let sessions = views(&core).await?;
            let ids = sessions.iter().map(|s| s.rec.id.clone()).collect();
            Ok::<_, anyhow::Error>(Snapshot {
                sessions,
                asks: asks(&core).await?.0,
                tasks: task_views(&core, ids).await?,
                operating: super::operate::shown(&core).await?,
                queue: Some(with_queue(&core, |q| q.count()).await?),
                // routine の設定が読めないときも、ほかの一覧は流す
                board: board_mark(&core)
                    .await
                    .inspect_err(|e| eprintln!("garenne: チケットと routine の様子が分からない: {e:#}"))
                    .ok(),
                usage: Some(core.usage.lock().unwrap_or_else(|e| e.into_inner()).all()),
                paces: Some(core.paces.lock().unwrap_or_else(|e| e.into_inner()).clone()),
            })
        };
        match made.await {
            Ok(snap) => {
                if last.as_ref() != Some(&snap) {
                    let msg = ScreenMessage::Snapshot(snap.clone());
                    if tx.send(msg).await.is_err() {
                        return;
                    }
                    last = Some(snap);
                }
            }
            Err(e) => eprintln!("garenne: 画面に流す一覧を作れない: {e:#}"),
        }
        tokio::select! {
            r = changed.changed() => if r.is_err() { return; },
            _ = tokio::time::sleep(SCREEN_REFRESH) => {}
        }
        tokio::time::sleep(SCREEN_SETTLE).await;
    }
}

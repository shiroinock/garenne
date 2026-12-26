//! タスクのワークフローを進める(状態の移り変わりは `crate::flow`)。

use super::*;

/// ワークフローへの頼みを記録する(進めるのは `kick_flow`)
pub(super) async fn flow_act(
    core: &Arc<Core>,
    t: &crate::task::TaskRec,
    act: crate::proto::TaskAct,
    from: &Option<String>,
    who: crate::task::Answering,
) -> Result<crate::task::TaskRec> {
    use crate::flow::{FlowEvent, FlowStatus, RunResult};
    use crate::proto::TaskAct;
    let id = t.id.clone();
    match act {
        TaskAct::FlowStart { name, def } => {
            let wf = crate::workflow::parse(&def).with_context(|| format!("ワークフロー {name} が使えない"))?;
            let not_yet = crate::flow::unsupported(&wf);
            if !not_yet.is_empty() {
                bail!(
                    "ワークフロー {name} には、まだ動かせない段がある: {}(今動かせるのは agent と、run の script だけ)",
                    not_yet.join("・")
                );
            }
            let ev = FlowEvent::Started { name, def, first: wf.steps[0].id.clone() };
            with_tasks(core, move |t| {
                t.flow(&id, |t| match &t.flow {
                    Some(f) if f.active() => {
                        bail!("タスク {} は、もうワークフロー {} を進めている(段 {})", t.id, f.name, f.at)
                    }
                    _ => Ok(Some(ev)),
                })
            })
            .await
        }
        TaskAct::FlowDone { run } => {
            let dir = PathBuf::from(&t.worktree);
            let head = tokio::task::spawn_blocking(move || clean_head(&dir)).await??.map_err(|why| {
                anyhow::anyhow!("今の worktree では、段を終えられない。直してから、もう一度頼む。{why}")
            })?;
            recheck_caller(core, from, &id).await?;
            with_tasks(core, move |t| {
                t.flow(&id, |t| {
                    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
                    let wf = crate::workflow::parse(&f.def)?;
                    let agent = wf
                        .steps
                        .iter()
                        .any(|s| s.id == f.at && matches!(s.kind, crate::workflow::StepKind::Agent { .. }));
                    match f.status {
                        FlowStatus::Running { run: now } if agent && now == run => Ok(Some(FlowEvent::Ended {
                            n: run,
                            result: RunResult::Passed,
                            head: Some(head),
                            exit: None,
                            output: None,
                            note: None,
                            next: f.after(&wf, true),
                        })),
                        _ => bail!(
                            "{run} 番のエージェントの段の終わりを待っていない(今は段 {}。`garenne task show {}` で見る)",
                            f.at,
                            t.id
                        ),
                    }
                })
            })
            .await
        }
        TaskAct::FlowRetry => {
            let c = core.clone();
            with_tasks(core, move |t| {
                // 聞かれたことへの答えなら、もう聞いていなければ断る(先に再開されたものを、動かし直さないように)
                if t.asking(&id) || who.ask.is_some() {
                    return t.answer_flow(&id, who, "retry", FlowEvent::Retried);
                }
                t.flow(&id, |t| {
                    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
                    // 記録を書けない・知らせられないで止まったもの(することが残っているのに、進める作業がいない)は、
                    // 続きから進める。`flows` の鍵は、ほかでは `tasks` より先に取るので、ここでは待たずに見る
                    if f.action().is_some() && c.flows.try_lock().is_ok_and(|w| !w.contains(&t.id)) {
                        return Ok(None);
                    }
                    bail!("やり直せるのは、止まって答えを待っているワークフローだけ")
                })
            })
            .await
        }
        TaskAct::FlowStop => {
            with_tasks(core, move |t| {
                // 聞かれたことへの答えなら、もう聞いていなければ断る(先に再開されたものを、止めないように)
                if t.asking(&id) || who.ask.is_some() {
                    return t.answer_flow(&id, who, "stop", FlowEvent::Stopped);
                }
                t.flow(&id, |t| match &t.flow {
                    Some(f) if f.active() => Ok(Some(FlowEvent::Stopped)),
                    _ => bail!("進めているワークフローが無い"),
                })
            })
            .await
        }
        _ => unreachable!(),
    }
}

/// worktree の今の commit。どの commit の中身かを言えないとき(コミットしていない変更がある、rebase などの途中、
/// ブランチにいない)は、そのわけを Err に入れて返す。ブランチの名前は問わない(1つのタスクで PR を分けることがある)
pub(super) fn clean_head(dir: &Path) -> Result<std::result::Result<String, String>> {
    let busy = crate::worktree::in_progress(dir);
    if !busy.is_empty() {
        return Ok(Err(format!("git の操作の途中({})", busy.join("・"))));
    }
    if crate::worktree::git(dir, &["branch", "--show-current"])?.is_empty() {
        return Ok(Err("どのブランチにもいない(detached HEAD)".into()));
    }
    // 人の設定(status.showUntrackedFiles)に左右されずに、新しいファイルも見る
    let dirty = crate::worktree::git(dir, &["status", "--porcelain", "--untracked-files=all"])?;
    if !dirty.is_empty() {
        let mut lines: Vec<&str> = dirty.lines().take(20).collect();
        if dirty.lines().count() > lines.len() {
            lines.push("…");
        }
        return Ok(Err(format!("コミットしていない変更がある:\n{}\n", lines.join("\n"))));
    }
    Ok(Ok(crate::worktree::git(dir, &["rev-parse", "HEAD"])?))
}

/// 流している段の出力を書くところ(データの置き場の中。終わったら `blob` に移す)
pub(super) const STEP_TMP: &str = "blobs/tmp";

/// 1つの段のコマンドを待つ長さ
pub(super) fn step_timeout() -> Duration {
    let ms = std::env::var("GARENNE_STEP_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60 * 60 * 1000);
    Duration::from_millis(ms)
}

/// タスク `id` のワークフローを、待つところまで進める(もう進めている作業があれば、それに任せる)
pub(super) fn kick_flow(core: &Arc<Core>, id: String) {
    let core = core.clone();
    tokio::spawn(async move {
        if !core.flows.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone()) {
            return;
        }
        loop {
            // 次にすることを決めるのと、することが無くて抜けるのを、`flows` の鍵の中で一度にする(出来事を書いた人は、
            // そのあとで `flows` を見るので、「まだ作業が動いている」と見て任せたのに、作業が見ずに抜けることが無い)
            let (c, i) = (core.clone(), id.clone());
            let next = tokio::task::spawn_blocking(move || {
                let mut flows = c.flows.lock().unwrap_or_else(|e| e.into_inner());
                // 終わろうとしている本体は、新しく始めない(次の本体が続きから進める)
                let next = if c.stopping.load(std::sync::atomic::Ordering::SeqCst) {
                    None
                } else {
                    let tasks = c.tasks.lock().unwrap_or_else(|e| e.into_inner());
                    tasks.get(&i).filter(|t| !t.closed).and_then(|t| Some((t.clone(), t.flow.as_ref()?.action()?)))
                };
                if next.is_none() {
                    flows.remove(&i);
                }
                next
            })
            .await;
            let Ok(Some((t, action))) = next else { return };
            let telling = action == crate::flow::Action::Tell;
            // 人が画面で答えたことを、次の段の番や質問より先に知らせる(コマンドを流すのと、聞くことを
            // 記録するのは、知らせる先がいなくてもする)
            let alone = matches!(action, crate::flow::Action::Script(_) | crate::flow::Action::Ask(_));
            let ready = tell_answers(&core, &id).await || alone;
            let stepped = if ready { flow_step(&core, &t, action).await } else { Ok(false) };
            let failed = match stepped {
                Ok(true) => continue,
                Ok(false) => None,
                Err(e) => Some(e),
            };
            if let Some(e) = failed {
                eprintln!("garenne: タスク {id} のワークフローを進められない: {e:#}");
                // 止まって聞く形にする(やめられていれば書かない)
                let (i, why) = (id.clone(), format!("段を進められない: {e:#}"));
                let asked = with_tasks(&core, move |t| {
                    t.flow(&i, |t| {
                        use crate::flow::FlowStatus::{Ready, Running};
                        let going = t.flow.as_ref().is_some_and(|f| matches!(f.status, Ready | Running { .. }));
                        Ok(going.then_some(crate::flow::FlowEvent::Asked { reason: why }))
                    })
                })
                .await;
                if !telling && asked.is_ok() {
                    continue;
                }
            }
            // 知らせる先がいないか、記録を書けない。様子が変わっていなければ抜けて、見張りの次の回か、
            // `garenne task flow retry` で続きから進める
            let (c, i) = (core.clone(), id.clone());
            let left = tokio::task::spawn_blocking(move || {
                let mut flows = c.flows.lock().unwrap_or_else(|e| e.into_inner());
                let tasks = c.tasks.lock().unwrap_or_else(|e| e.into_inner());
                let same = tasks.get(&i).is_none_or(|now| now.closed || now.flow == t.flow);
                if same {
                    flows.remove(&i);
                }
                same
            })
            .await;
            if left.unwrap_or(true) {
                return;
            }
        }
    });
}

/// 前に流したコマンドが、子も含めていなくなるのを、少し待つ。いなくならなければ、残っているものの説明を返す
pub(super) async fn command_left(p: &crate::flow::Proc) -> Option<String> {
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        // 前の本体がいなくなれば、見張り役がコマンドを止めて終わる
        let left = if !proc_gone(p.pid, p.start) {
            format!("見張り役の PID {}", p.pid)
        } else {
            let (pid, start) = p.cmd?;
            if !proc_gone(pid, start) {
                // 見張り役だけが先にいなくなった。頭が同じものだと確かめられるので、グループごと止める
                crate::runner::kill_group(pid);
            } else if process_start(pid).is_some_and(|s| s != start) || !group_alive(pid) {
                // 同じ番号の別のプロセスがいるなら、元のグループはもう無い(残っているあいだは、番号が使い回されない)
                return None;
            }
            // 頭がいなくなって子だけが残ったものは、流したものだと確かめきれないので、止めずに聞く
            format!("プロセスグループ {pid}。`ps -g {pid}` などで見て、要らなければ止める")
        };
        if tokio::time::Instant::now() >= until {
            return Some(left);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 今の様子の、`to` への知らせ(段の番・聞くこと・済んだこと)。`n` は、エージェントの段の番号
pub(super) fn flow_notice(
    t: &crate::task::TaskRec,
    f: &crate::flow::Flow,
    n: u32,
    to: &str,
) -> (crate::proto::Kind, String) {
    use crate::flow::FlowStatus;
    use crate::proto::Kind;
    let id = &t.id;
    let (name, at, hint) = (&f.name, &f.at, f.log_hint(id));
    match &f.status {
        // 聞くことは、ほかの聞くことと同じ形で送る
        FlowStatus::Asking { .. } => {
            let ask = t.asks().into_iter().find(|a| a.id == crate::ask::flow_id(id, f.asked));
            (Kind::Question, ask.map(|a| a.notice()).unwrap_or_default())
        }
        FlowStatus::Ready | FlowStatus::Running { .. } => {
            let who = f.agent().map(|(r, t)| format!("、役 {}、重さ {}", r.name(), t.name())).unwrap_or_default();
            // 立てたセッションがタスクに入るのは、タスクのリードが立てたときだけ
            let dir = (t.lead.as_deref() == Some(to)).then_some(t.worktree.as_str());
            let start = f.agent().map(|(r, tier)| start_hint(r, tier, dir, crate::profile::load())).unwrap_or_default();
            (
                Kind::Info,
                format!(
                    "タスク {id} のワークフロー {name}:段 {at} の番({n} 番{who})。{hint}{start}終わったら、変更をコミットして `garenne task flow done {n} --task {id}` で次の段に進める。"
                ),
            )
        }
        FlowStatus::Done { .. } | FlowStatus::Stopped => {
            (Kind::Info, format!("タスク {id} のワークフロー {name} が、最後まで済んだ。"))
        }
    }
}

/// 段に当たるエージェントとモデルと、それをタスクの worktree `dir` に立てるコマンド。`dir` が無ければ(タスクのリード宛てで
/// なければ)、コマンドの代わりに、立てるのはリードだと言う。プロファイルが無いときと、リードが自分で進める段には、何も
/// 言わない。引くのは本体の環境の設定なので、立てるときに引き直したものと違えば、立てるときの方が勝つ
fn start_hint(
    role: crate::session::Role,
    tier: crate::workflow::Tier,
    dir: Option<&str>,
    profiles: Result<Option<crate::profile::Profiles>>,
) -> String {
    // エージェントの段の役は、lead か implement だけ
    if role == crate::session::Role::Lead {
        return String::new();
    }
    let picked = profiles.and_then(|p| {
        p.map(|p| p.pick(None).map(|(n, p)| (n.to_string(), p.get(Some(role), tier).clone()))).transpose()
    });
    let (name, a) = match picked {
        Ok(None) => return String::new(),
        Ok(Some(x)) => x,
        // 間違いの中身は、設定の文を含みうるので出さない
        Err(_) => return "プロファイルが使えない(`garenne profile check` で間違いを見る)。".into(),
    };
    let how = match dir {
        Some(d) => format!(
            "立てるなら `garenne start --tier {} --role {} --cwd {} <頼むこと>`",
            tier.name(),
            role.name(),
            crate::wrap::sh_quote(d)
        ),
        None => "立てるのはタスクのリード(ほかのセッションが立てると、タスクに入らない)".into(),
    };
    format!("プロファイル {name} では {a}に当たる。{how}。")
}

/// 番や質問を知らせた相手がいなくなっていたら、今の宛て先に知らせ直す
pub(super) async fn retell_flow(core: &Arc<Core>, t: &crate::task::TaskRec) {
    let Some(f) = t.flow.as_ref().filter(|f| f.waiting()) else { return };
    let Some(to) = contact(core, t).await.filter(|to| f.told_to.as_ref() != Some(to)) else { return };
    let (kind, body) = flow_notice(t, f, f.runs.last().map_or(0, |r| r.n), &to);
    if !tell(core, t, &to, kind, body).await {
        return;
    }
    let (id, seen) = (t.id.clone(), f.clone());
    let told = with_tasks(core, move |t| {
        t.flow(&id, |t| Ok((t.flow.as_ref() == Some(&seen)).then_some(crate::flow::FlowEvent::Told { to })))
    });
    if let Err(e) = told.await {
        eprintln!("garenne: タスク {} のワークフローを知らせ直したことを書けない: {e:#}", t.id);
    }
}

/// ワークフローを1つ進める。知らせる先がいない・知らせられないので進めなかったら false
pub(super) async fn flow_step(core: &Arc<Core>, t: &crate::task::TaskRec, action: crate::flow::Action) -> Result<bool> {
    use crate::flow::{Action, FlowEvent, FlowStatus, Next, RunResult};
    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
    let (id, dir) = (t.id.clone(), PathBuf::from(&t.worktree));
    // 様子を見たときから変わっていなければ書く(あいだにやめられていたら、書かない)
    let write = |ev: FlowEvent| {
        let (id, seen) = (id.clone(), f.clone());
        with_tasks(core, move |t| t.flow(&id, |t| Ok((t.flow.as_ref() == Some(&seen)).then_some(ev))))
    };
    match action {
        Action::Ask(reason) => write(FlowEvent::Asked { reason }).await.map(|_| true),
        Action::Tell => {
            // 知らせられなければ、知らせたことにしない(見張りの次の回に、もう一度知らせる)
            let Some(to) = contact(core, t).await else { return Ok(false) };
            let (kind, body) = flow_notice(t, f, 0, &to);
            if !tell(core, t, &to, kind, body).await {
                return Ok(false);
            }
            write(FlowEvent::Told { to }).await.map(|_| true)
        }
        Action::Agent => {
            let d = dir.clone();
            let head = tokio::task::spawn_blocking(move || crate::worktree::git(&d, &["rev-parse", "HEAD"])).await??;
            // 先に知らせてから記録する(知らせられなければ始めず、見張りの次の回に知らせる。あいだに本体が落ちたら、
            // もう一度知らせる。知らせないまま待つことが無いように)
            let n = f.next_run();
            let Some(to) = contact(core, t).await else { return Ok(false) };
            let (kind, body) = flow_notice(t, f, n, &to);
            if !tell(core, t, &to, kind, body).await {
                return Ok(false);
            }
            write(FlowEvent::Run { n, head, to: Some(to) }).await.map(|_| true)
        }
        Action::Script(argv) => {
            // 前の本体が流したコマンドが残っていれば、いなくなるのを待つ(同じ worktree で2つ動かさないように)
            if let Some(p) = &f.proc
                && let Some(left) = command_left(p).await
            {
                bail!("前に流したコマンドが残っている({left})");
            }
            let d = dir.clone();
            let head = match tokio::task::spawn_blocking(move || clean_head(&d)).await?? {
                Ok(h) => h,
                Err(why) => {
                    let reason = format!("今の worktree では、段を流せない。{why}");
                    return write(FlowEvent::Asked { reason }).await.map(|_| true);
                }
            };
            let n = f.next_run();
            let started = write(FlowEvent::Run { n, head: head.clone(), to: None }).await?;
            // 今も、この回を動かしているか(やめられた・タスクが終わったら、流しているコマンドを止める)
            let current = move |t: Option<&crate::task::TaskRec>| {
                t.is_some_and(|t| {
                    !t.closed && t.flow.as_ref().is_some_and(|f| f.status == FlowStatus::Running { run: n })
                })
            };
            if !current(Some(&started)) {
                return Ok(true);
            }
            let (c, id2) = (core.clone(), id.clone());
            let (ended, output) = tokio::task::spawn_blocking(move || -> Result<_> {
                let tmp = c.data_dir.join(STEP_TMP);
                garenne_pty::create_private_dir(&tmp)?;
                let file = tmp.join(format!("{id2}-{n}"));
                let mut cmd = std::process::Command::new(std::env::current_exe()?);
                cmd.arg("step-run")
                    .arg("--output")
                    .arg(&file)
                    .arg("--")
                    .args(&argv)
                    .current_dir(&dir)
                    .env("PWD", &dir)
                    .env(crate::task::TASK_ENV, &id2);
                let lock = || c.tasks.lock().unwrap_or_else(|e| e.into_inner());
                let ended = crate::runner::run(
                    cmd,
                    step_timeout(),
                    |pid, command| {
                        // 書けなくても流し続ける(本体が落ちれば見張り役が止める。次の本体が、それを待てないだけ)
                        let Some(start) = process_start(pid) else { return };
                        let cmd = command.and_then(|c| Some((c, process_start(c)?)));
                        let ev = FlowEvent::Proc { proc: crate::flow::Proc { pid, start, cmd } };
                        if let Err(e) = lock().flow(&id2, |t| Ok(current(Some(t)).then_some(ev))) {
                            eprintln!("garenne: タスク {id2} の段の PID を書けない: {e:#}");
                        }
                    },
                    || current(lock().get(&id2)),
                );
                let output = crate::blob::put_output(&c.data_dir, &file);
                let _ = std::fs::remove_file(&file);
                Ok((ended, output))
            })
            .await??;
            use crate::runner::Ended;
            let mut unstarted = false;
            let (passed, exit, note) = match ended {
                Ok(Ended::Cancelled) => return Ok(true),
                Ok(Ended::Exit(c)) => (c == 0, Some(c), None),
                Ok(Ended::Signal(s)) => (false, None, Some(format!("シグナル {s} で終わった"))),
                Ok(Ended::TimedOut) => {
                    (false, None, Some(format!("{} 秒で終わらないので止めた", step_timeout().as_secs_f32())))
                }
                Ok(Ended::TooMuchOutput) => (false, None, Some("出力が多すぎるので止めた".into())),
                Ok(Ended::NotStarted(why)) => {
                    unstarted = true;
                    (false, None, Some(why))
                }
                Err(e) => {
                    unstarted = true;
                    (false, None, Some(format!("{e:#}")))
                }
            };
            let (output, lost) = match output {
                Ok(o) => (Some(o), None),
                Err(e) => (None, Some(format!("出力を残せない: {e:#}"))),
            };
            let d = PathBuf::from(&t.worktree);
            // 流しているあいだに変わっていれば、記録した commit で通ったとは言えない
            let moved = match tokio::task::spawn_blocking(move || clean_head(&d)).await? {
                Ok(Ok(now)) if now == head => None,
                Ok(Ok(now)) => Some(format!("流しているあいだに head が {head} から {now} に進んだ")),
                Ok(Err(why)) => Some(format!("流しているあいだに worktree が変わった。{why}")),
                Err(e) => Some(format!("worktree の様子を確かめられない: {e:#}")),
            };
            let wf = crate::workflow::parse(&f.def)?;
            with_tasks(core, move |t| {
                t.flow(&id, |t| {
                    if !current(Some(t)) {
                        return Ok(None);
                    }
                    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
                    let (result, next) = match moved {
                        // 流せないもの(コマンドが無い、など)は、直しに戻しても同じなので聞く
                        _ if unstarted => {
                            let why = note.as_deref().unwrap_or("");
                            let reason = format!("段 {} のコマンドを流せない: {why}", f.at);
                            (RunResult::Failed, Next::Ask { reason, limit: false })
                        }
                        // 混ざった中身で落ちたのかもしれないので、落ちたときも数えずに聞く
                        Some(moved) => {
                            let how = if passed { "通った" } else { "落ちた" };
                            let reason = format!("段 {} のコマンドは{how}が、{moved}", f.at);
                            (RunResult::Void, Next::Ask { reason, limit: false })
                        }
                        _ if passed => (RunResult::Passed, f.after(&wf, true)),
                        _ => (RunResult::Failed, f.after(&wf, false)),
                    };
                    let note = [note, lost].into_iter().flatten().collect::<Vec<_>>().join("。");
                    Ok(Some(FlowEvent::Ended {
                        n,
                        result,
                        head: None,
                        exit,
                        output,
                        note: (!note.is_empty()).then_some(note),
                        next,
                    }))
                })
            })
            .await
            .map(|_| true)
        }
    }
}

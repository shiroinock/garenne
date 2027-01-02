//! 動いているセッションの調べ方・一覧と、セッションへの頼みの振り分け。

use super::*;

/// セッションのエージェントが持ち手で動いているか。持ち手に聞けなければ失敗にする。シェルのペインのエージェントは、
/// シェルが動いていれば持ち手で動いて見えるので、ラッパーがいるかも見る(いなければ片付ける)
pub(super) async fn agent_running(core: &Arc<Core>, rec: &crate::session::SessionRec) -> Result<bool> {
    if rec.stopped {
        return Ok(false);
    }
    let asked = tokio::time::timeout(
        Duration::from_secs(3),
        garenne_pty::client::request(Path::new(&rec.pty_sock), garenne_pty::proto::Op::List),
    )
    .await;
    let running = match asked {
        Ok(Ok((res, _))) => {
            res.sessions.unwrap_or_default().iter().any(|i| i.id == rec.pty && i.exit.is_none() && i.pid.is_some())
        }
        // 持ち手ごと終わったもの(ソケットが無いか、残っていてもつなげない)は、動いていない
        _ if !Path::new(&rec.pty_sock).exists() => false,
        Ok(Err(e)) if garenne_pty::client::unreachable(&e) => false,
        _ => bail!("持ち手に聞けないので、動いているか分からない: {}", rec.id),
    };
    if running && rec.pane && !wrapper_alive(rec) {
        reclaim(core, Path::new(&rec.pty_sock), &rec.pty).await;
        return Ok(false);
    }
    Ok(running)
}

/// 役 `role` を持ち、動いているセッションの ID。ちょうど1つでなければ断る。止まった印が無くても、持ち手で終わったものや、
/// ラッパーがいなくなったシェルのペインのエージェントは数えない(役がまだ外れていない、終わったエージェントに置かないように)。
/// 持ち手に聞けないものは、動いているとみなす(一覧の unknown と同じ。持ち手が一時に聞けないだけで、窓口に届かなくならないように)
pub(super) async fn holder_of(core: &Arc<Core>, role: crate::session::Role) -> Result<String> {
    let recs: Vec<crate::session::SessionRec> =
        with_sessions(core, move |s, _| Ok(s.all().filter(|r| r.role == Some(role) && !r.stopped).cloned().collect()))
            .await?;
    let mut lists: std::collections::BTreeMap<String, Option<Vec<garenne_pty::proto::SessionInfo>>> =
        Default::default();
    let mut ids = Vec::new();
    for r in &recs {
        if !lists.contains_key(&r.pty_sock) {
            let got = pty_list(core, &r.pty_sock).await;
            lists.insert(r.pty_sock.clone(), got);
        }
        let (state, _) = pty_state(r, lists[&r.pty_sock].as_deref());
        if matches!(state, "running" | "unknown") && (!r.pane || wrapper_alive(r)) {
            ids.push(r.id.clone());
        }
    }
    match ids.as_slice() {
        [id] => Ok(id.clone()),
        [] => bail!("役 {} の、動いているセッションが無い", role.name()),
        _ => bail!("役 {} のセッションが {} つある({})。--to で ID を指す", role.name(), ids.len(), ids.join("・")),
    }
}

/// 記録の読み書き(同期を含む)を、作業スレッドの外でする
pub(super) async fn with_sessions<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut crate::session::Sessions, &Core) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || {
        let mut s = c.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let before = s.revision();
        let got = f(&mut s, &c);
        if s.revision() != before {
            c.touch();
        }
        got
    })
    .await?
}

/// 立てられなかったセッションの ID の予約を解く
pub(super) async fn release_id(core: &Arc<Core>, id: &str) -> Result<()> {
    let id = id.to_string();
    with_sessions(core, move |s, _| {
        s.release(&id);
        Ok(())
    })
    .await
}

/// 頼んだ人(セッションなら、その今の役も)
pub(super) async fn caller(core: &Arc<Core>, from: &Option<String>) -> Result<access::Caller> {
    let from = from.clone();
    let dir = caller_dir();
    with_sessions(core, move |s, _| Ok(access::Caller::of(from.as_deref(), dir, s))).await
}

/// 本体が立てた・届け出られたセッションの一覧(持ち手での様子と、知らせの状態を添える)。CLI の sessions と、
/// 画面用の口の snapshot の両方がこれを使う(突き合わせを1か所にするため)
pub(super) async fn views(core: &Arc<Core>) -> Result<Vec<proto::SessionView>> {
    use crate::session::SessionRec;
    // シェルのペインのエージェントで、ラッパーが殺されて終わりを知らせられなかったものは、先に片付ける
    // (シェルが動いていると持ち手では動いて見え、役も残って見えるので)
    let dead: Vec<(String, String)> = with_sessions(core, |s, _| {
        Ok(s.all()
            .filter(|r| r.pane && !r.stopped && !wrapper_alive(r))
            .map(|r| (r.pty_sock.clone(), r.pty.clone()))
            .collect())
    })
    .await?;
    for (sock, pty) in dead {
        reclaim(core, Path::new(&sock), &pty).await;
    }
    let recs: Vec<SessionRec> = with_sessions(core, |s, _| Ok(s.all().cloned().collect())).await?;
    // 持ち手ごとに一度だけ引く(見張っていれば写しから)
    let mut live: std::collections::BTreeMap<String, Option<Vec<garenne_pty::proto::SessionInfo>>> = Default::default();
    for r in &recs {
        if !live.contains_key(&r.pty_sock) {
            let got = pty_list(core, &r.pty_sock).await;
            live.insert(r.pty_sock.clone(), got);
        }
    }
    // 見張りを知らない持ち手(前の版)のセッションの終わりは、ここで分かる
    for (sock, list) in &live {
        if let Some(list) = list {
            note_runs(core, sock, list).await;
        }
    }
    let ids: Vec<String> = recs.iter().map(|r| r.id.clone()).collect();
    let c = core.clone();
    let mut statuses = tokio::task::spawn_blocking(move || {
        let mut store = c.lock();
        ids.iter().map(|id| store.status(id).ok()).collect::<Vec<_>>()
    })
    .await?
    .into_iter();
    let data = core.data_dir.clone();
    let skills = tokio::task::spawn_blocking(move || crate::skills::current(&data)).await?;
    let again = core.again.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut ended = Vec::new();
    let mut without = Vec::new();
    let views: Vec<proto::SessionView> = recs
        .into_iter()
        .map(|rec| {
            let (state, exit) = pty_state(&rec, live[&rec.pty_sock].as_deref());
            let activity = live[&rec.pty_sock]
                .as_ref()
                .filter(|_| !(rec.pane && rec.stopped))
                .and_then(|l| l.iter().find(|i| i.id == rec.pty))
                .and_then(|i| i.status.clone());
            // 持ち手で終わったと分かったものは、役を外す(終わったエージェントに窓口などが残って見えないように)
            let rec = if rec.role.is_some() && matches!(state, "exited" | "gone") {
                ended.push((rec.id.clone(), rec.started_ms));
                SessionRec { role: None, ..rec }
            } else {
                rec
            };
            // 終わったセッションの中では、もう何も動いていない
            let subs = core.subagents.lock().unwrap_or_else(|e| e.into_inner());
            let mut subagents = subs.of(&rec.id).to_vec();
            drop(subs);
            if !subagents.is_empty() && (rec.stopped || matches!(state, "exited" | "gone")) {
                without.push((rec.id.clone(), rec.started_ms));
                subagents.clear();
            }
            // 状態の印は出さない(読めた呼び手が、ペインのエージェントの状態を書き換えられないように)
            let rec = SessionRec { status_token: None, ..rec };
            proto::SessionView {
                relaunching: again.contains(&rec.id),
                old_skills: state == "running" && skills.is_some() && rec.skills.is_some() && rec.skills != skills,
                // 選んだ記録が無くても(シェルで始め直した、など)、実際のモデルが届いていれば出す
                picked: rec
                    .pick
                    .as_ref()
                    .map(|p| p.text(rec.agent))
                    .or_else(|| {
                        let of = |m: &String| format!("{}、実際のモデル {}", rec.agent.name(), crate::visible_line(m));
                        rec.model.as_ref().map(of)
                    })
                    .map(|p| match &rec.environment {
                        Some(e) => format!("{p}、作業環境 {}", e.name),
                        None => p,
                    }),
                rec,
                state: state.into(),
                exit,
                status: statuses.next().flatten(),
                activity,
                subagents,
            }
        })
        .collect();
    if !without.is_empty() {
        let done = with_sessions(core, move |s, c| {
            let mut subs = c.subagents.lock().unwrap_or_else(|e| e.into_inner());
            // 一覧を作るあいだに、同じ ID で立て直されたものには触らない
            let same = |(id, at): &&(String, u64)| s.get(id).is_none_or(|r| r.started_ms == *at);
            without.iter().filter(same).try_for_each(|(id, _)| subs.forget(id, crate::routine::now()))
        });
        if let Err(e) = done.await {
            eprintln!("garenne: 副エージェントの終わりを残せない: {e:#}");
        }
    }
    // 書けなくても一覧は返す(画面が一覧ごと出なくならないように。次の一覧で書き直す)
    if !ended.is_empty()
        && let Err(e) =
            with_sessions(core, move |s, _| ended.iter().try_for_each(|(id, at)| s.clear_role(id, *at))).await
    {
        eprintln!("garenne: 終わったセッションの役を外せない: {e:#}");
    }
    Ok(views)
}

/// セッションを立てる・一覧する・止める
pub(super) async fn sessions_op(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    // 使うのは一部の頼みだけだが、どの頼みでも先に調べる(立て直しを受けてエージェントを止めたあとで、分からないと
    // 気付かないように)
    let exe = std::env::current_exe()?;
    match op {
        op @ Op::Start { .. } => start(core, op, from, exe).await,
        op @ Op::StartIn { .. } => start_in(core, op, from, exe).await,
        Op::Environments => {
            let all = tokio::task::spawn_blocking(crate::environment::load).await??;
            let list = all.all().iter().map(|e| e.view()).collect();
            Ok(Response { ok: true, environments: Some(list), ..Default::default() })
        }
        Op::Sessions => Ok(Response { ok: true, sessions: Some(views(core).await?), ..Default::default() }),
        Op::Conversation { conversation } => {
            let id = from.context("会話の ID は、セッションからしか届けられない")?;
            if !valid_conversation(&conversation) {
                bail!("会話の ID に使えない: {conversation:?}");
            }
            with_sessions(core, move |s, _| s.set_conversation(&id, &conversation)).await?;
            Ok(Response { ok: true, ..Default::default() })
        }
        Op::Model { model } => {
            let id = from.context("モデルは、セッションからしか届けられない")?;
            if model.len() > 100 || !crate::adapter::usable_value(&model) {
                bail!("モデルの名前に使えない: {model:?}");
            }
            with_sessions(core, move |s, _| s.set_model(&id, &model)).await?;
            Ok(Response { ok: true, ..Default::default() })
        }
        Op::Begun => {
            let id = from.context("始まったことは、セッションからしか届けられない")?;
            let me = id.clone();
            let waiting = with_sessions(core, move |s, _| Ok(s.get(&me).is_some_and(|r| r.stage.is_some()))).await?;
            if waiting {
                // 記録する前に知らせる(あいだに本体が止まっても、次に届いたときに知らせ直せるように。同じ知らせは1つしか置かない)
                super::tickets::tell_begun(core, &id).await;
            }
            let me = id.clone();
            if with_sessions(core, move |s, _| s.reached(&me, None)).await? {
                // 上で見たあとに担当が記録されたチケットの分
                super::tickets::tell_begun(core, &id).await;
            }
            Ok(Response { ok: true, ..Default::default() })
        }
        Op::Subagents { report } => {
            let id = from.context("副エージェントは、セッションからしか届けられない")?;
            with_sessions(core, move |s, c| {
                s.get(&id).filter(|r| !r.stopped).with_context(|| format!("動いているセッションに無い: {id}"))?;
                let mut subs = c.subagents.lock().unwrap_or_else(|e| e.into_inner());
                if subs.report(&id, report, crate::routine::now())? {
                    c.touch();
                }
                Ok(())
            })
            .await?;
            Ok(Response { ok: true, ..Default::default() })
        }
        op @ Op::Adopt { .. } => adopt(core, op, from, exe).await,
        Op::Release { quit } => release(core, from, quit).await,
        Op::Relaunch => relaunch(core, from, exe).await,
        Op::RelaunchSession { id, env, cols, rows } => {
            relaunch::relaunch_session(core, id, relaunch::Place { env, cols, rows }, from, exe).await
        }
        Op::ResumeSession { id, env, cols, rows } => {
            relaunch::resume_session(core, id, relaunch::Place { env, cols, rows }, from, exe, None, None).await
        }
        Op::PauseTask { id, reason, human } => pause::pause(core, id, reason, human, from).await,
        Op::ResumeTask { id, only, human, env, cols, rows } => {
            pause::resume(core, id, human, only, relaunch::Place { env, cols, rows }, from, exe).await
        }
        Op::EndedLeads => relaunch::ended_leads(core, from).await,
        Op::ResumeLead { id, env, cols, rows } => {
            relaunch::resume_lead(core, id, relaunch::Place { env, cols, rows }, from, exe).await
        }
        Op::Stop { id } => stop(core, id).await,
        Op::SetRole { id, role, relaunch } => set_role(core, id, role, relaunch, from).await,
        _ => unreachable!(),
    }
}

/// セッションを止める
pub(super) async fn stop(core: &Arc<Core>, id: String) -> Result<Response> {
    use garenne_pty::proto::Op as PtyOp;
    let rec = with_sessions(core, {
        let id = id.clone();
        move |s, _| s.get(&id).cloned().with_context(|| format!("本体が立てたセッションに無い: {id}"))
    })
    .await?;
    if rec.pane {
        bail!(
            "シェルのペインで立てたエージェントは、本体からは止めない(止めるとシェルごと止まる)。ペインで止める: {id}"
        );
    }
    // 止まっているセッションは、もう一度送ると持ち手の一覧から外れる
    match pty_request(core, Path::new(&rec.pty_sock), PtyOp::Kill { id: rec.pty.clone() }).await {
        Ok(_) => {}
        // 持ち手が知らないセッションや、持ち手ごと終わったものは、止まったものとして書く
        Err(e) if e.to_string().starts_with("セッションが無い") => {}
        // 終わっているが、つないでいる呼び手がいるので外せない。止まったことは書く
        Err(e) if e.to_string().starts_with("つないでいる呼び手がいる") => {}
        // 持ち手がいない(ソケットが無いか、残っていてもつなげない)
        Err(e) if !Path::new(&rec.pty_sock).exists() || garenne_pty::client::unreachable(&e) => {}
        Err(e) => return Err(e.context("持ち手が止められなかった")),
    }
    if !rec.stopped {
        let id = id.clone();
        with_sessions(core, move |s, _| s.stopped(&id)).await?;
    }
    clear_nudges(core, &id, rec.started_ms).await;
    // 裏で立てて残したものは、答えを返したあとに止める(枠を空ける片付けは、別に待つ)
    let c = core.clone();
    tokio::spawn(async move { leftover::after_stop(&c, vec![id]).await });
    Ok(Response { ok: true, ..Default::default() })
}

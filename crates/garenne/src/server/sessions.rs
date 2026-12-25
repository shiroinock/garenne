//! セッションへの頼み:立てる・届け出る・止める・役を付ける。

use super::*;

/// 立て直しの頼みを、ほかの頼みより先に置いておく時間(ラッパーが取りに来ないまま残ったものを、これを過ぎたら上書きできる)
pub(super) const RELAUNCH_HOLD_MS: u64 = 30_000;

/// 頼まれた立て直し:立て直したあとに付ける役と、頼んだときの起動(あいだに立て直されたものに当てないように)
pub(super) struct Relaunch {
    pub(super) role: Option<crate::session::Role>,
    pub(super) started_ms: u64,
    /// 頼んだ時刻
    pub(super) asked_ms: u64,
}

/// 持ち手のセッション `pty` に残った、止まっていないシェルのペインのエージェントの印のうち、ラッパーがもういない
/// ものを外し、記録を止まったものにする
pub(super) async fn reclaim(core: &Arc<Core>, sock: &Path, pty: &str) {
    use garenne_pty::proto::Op as PtyOp;
    let sock_s = sock.to_string_lossy().into_owned();
    let pty_s = pty.to_string();
    let recs: Vec<crate::session::SessionRec> = with_sessions(core, move |s, _| {
        Ok(s.all().filter(|r| r.pane && !r.stopped && r.pty == pty_s && r.pty_sock == sock_s).cloned().collect())
    })
    .await
    .unwrap_or_default();
    for r in recs {
        if wrapper_alive(&r) {
            continue;
        }
        // 固まった持ち手で、一覧や届け出ごと止まらないよう、期限を付ける
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            pty_request(core, sock, PtyOp::SetToken { id: r.pty.clone(), token: None, expect: r.status_token.clone() }),
        )
        .await;
        let id = r.id.clone();
        let _ = with_sessions(core, move |s, _| s.stopped(&id)).await;
    }
}

/// シェルのペインのエージェントのラッパーが、まだいるか。PID が無い記録(前の版)は、いるとみなす
pub(super) fn wrapper_alive(r: &crate::session::SessionRec) -> bool {
    r.wrapper_pid.is_none_or(|p| {
        let ok = unsafe { libc::kill(p as libc::pid_t, 0) } == 0;
        ok || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    })
}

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
        Ok(Err(e)) if e.to_string().starts_with("持ち手につなげない") => false,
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
    let ids: Vec<String> = recs.iter().map(|r| r.id.clone()).collect();
    let c = core.clone();
    let mut statuses = tokio::task::spawn_blocking(move || {
        let mut store = c.lock();
        ids.iter().map(|id| store.status(id).ok()).collect::<Vec<_>>()
    })
    .await?
    .into_iter();
    let mut ended = Vec::new();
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
            // 状態の印は出さない(読めた呼び手が、ペインのエージェントの状態を書き換えられないように)
            let rec = SessionRec { status_token: None, ..rec };
            proto::SessionView { rec, state: state.into(), exit, status: statuses.next().flatten(), activity }
        })
        .collect();
    // 書けなくても一覧は返す(画面が一覧ごと出なくならないように。次の一覧で書き直す)
    if !ended.is_empty()
        && let Err(e) =
            with_sessions(core, move |s, _| ended.iter().try_for_each(|(id, at)| s.clear_role(id, *at))).await
    {
        eprintln!("garenne: 終わったセッションの役を外せない: {e:#}");
    }
    Ok(views)
}

/// リード `me` が、セッション `id` の役を `role` にしてよいか:`me` が開いているタスクのリードで、`id` がその
/// タスクの中のセッション、変えるのは実装の役を付ける・外すことだけ
pub(super) async fn lead_may_set_role(
    core: &Arc<Core>,
    me: &str,
    id: &str,
    role: Option<crate::session::Role>,
    theirs: Option<crate::session::Role>,
) -> Result<()> {
    use crate::session::Role;
    if !matches!(role, None | Some(Role::Implement)) {
        bail!("リードが付けられるのは実装の役だけ(レビューは `--role review` で立てる。リードと窓口は人が付ける)");
    }
    if !matches!(theirs, None | Some(Role::Implement)) {
        bail!("リードが変えられるのは、実装の役か役の無いセッションだけ");
    }
    let (me2, id2) = (me.to_string(), id.to_string());
    let ok = with_tasks(core, move |t| {
        Ok(t.of_session(&me2)
            .is_some_and(|task| task.lead.as_deref() == Some(me2.as_str()) && task.sessions.iter().any(|s| s == &id2)))
    })
    .await?;
    if !ok {
        bail!("リードが役を変えられるのは、自分のタスクの中のセッションだけ");
    }
    Ok(())
}

/// セッションを立てる・一覧する・止める
pub(super) async fn sessions_op(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    use crate::session::{self, Launch, SessionRec};
    use garenne_pty::proto::Op as PtyOp;
    let exe = std::env::current_exe()?;
    match op {
        Op::Start { agent, model, effort, prompt, cwd, env, cols, rows, role, no_role, for_task } => {
            if !Path::new(&cwd).is_absolute() || !Path::new(&cwd).is_dir() {
                bail!("作業フォルダが無い: {cwd}");
            }
            if role.is_some() && no_role {
                bail!("役を付けるのか付けないのかが、両方指してある");
            }
            // レビューの役は、読むだけの道具で立てる(対話のレビューは Claude Code だけ。Codex には、知らせの中身を
            // 渡す道が無いので)
            let read_only = role == Some(session::Role::Review);
            if read_only && agent != session::Agent::Claude {
                bail!("レビューの役で立てられるのは Claude Code だけ");
            }
            // 窓口は人が決める(エージェントが立てるセッションは、リードや実装の下で動くもの)
            if from.is_some() && role == Some(session::Role::Desk) {
                bail!("窓口は人が決める。エージェントの中からは、窓口のセッションを立てられない");
            }
            // 役を指さずに人が立てたもので、動いている窓口がまだ無ければ、窓口にする。動いていないと確かめた窓口を
            // 覚えておき、付けるときに、それ以外の窓口が増えていないかを確かめ直す(同時に立てたものが奪い合わないように)
            let mut dead_desks = std::collections::BTreeSet::new();
            let auto_desk = role.is_none() && !no_role && from.is_none();
            let role = if auto_desk {
                let desks: Vec<SessionRec> = with_sessions(core, |s, _| {
                    Ok(s.all().filter(|r| r.role == Some(session::Role::Desk)).cloned().collect())
                })
                .await?;
                let mut live = false;
                for d in &desks {
                    // 聞けないものは、動いているとみなす(窓口を勝手に移さないように)
                    if agent_running(core, d).await.unwrap_or(true) {
                        live = true;
                    } else {
                        dead_desks.insert(d.id.clone());
                    }
                }
                (!live).then_some(session::Role::Desk)
            } else {
                role
            };
            for v in [&model, &effort].into_iter().flatten() {
                if v.is_empty() || v.starts_with('-') || v.chars().any(|c| c.is_control()) {
                    bail!("モデルや effort に使えない: {v:?}");
                }
            }
            // Codex のキューは CODEX_HOME ごとにあり、声かけは本体の環境で積むので、違う所では立てない
            if agent == session::Agent::Codex {
                // 既定(`$HOME/.codex`)も含めて、実際に使う場所で比べる
                let home = session::codex_home;
                let mine = home(std::env::var("CODEX_HOME").ok(), std::env::var("HOME").ok());
                let theirs = home(env.get("CODEX_HOME").cloned(), env.get("HOME").cloned());
                if mine != theirs {
                    bail!(
                        "CODEX_HOME が本体({mine:?})と違う({theirs:?})。声かけが届かないので立てない。本体を同じ環境で立て直す"
                    );
                }
            }
            // 呼んだ人の PWD は、呼んだ人のフォルダを指しているので、作業フォルダに合わせる(PWD を読む道具が、
            // 違う所で動かないように)
            let mut env = env;
            env.insert("PWD".into(), cwd.clone());
            env.remove("OLDPWD");
            // タスクに入れるか:タスクのリードとして立てるならそのタスク(入れるのは TaskNew)、タスクのリードが
            // 立てるならリードのタスクに入れる。どちらでもなければ、呼んだ人のタスクの ID を持ち込まない
            let join = match &for_task {
                // タスクのリードとして立てる:立てる前にリードとして入れる(立ち上がってすぐのリードの頼みが、タスクの
                // リードのものとして扱われるように)
                Some(t) => {
                    env.insert(crate::task::TASK_ENV.into(), t.clone());
                    Some(t.clone())
                }
                None => {
                    // 今もリードの役のときだけ(役を外された元のリードが、タスクにセッションを足さないように)
                    let lead_task = match &from {
                        Some(me) => {
                            let me2 = me.clone();
                            let is_lead = with_sessions(core, move |s, _| {
                                Ok(s.get(&me2).and_then(|r| r.role) == Some(session::Role::Lead))
                            })
                            .await?;
                            let me = me.clone();
                            if is_lead {
                                with_tasks(core, move |t| {
                                    Ok(t.of_session(&me)
                                        .filter(|task| task.lead.as_deref() == Some(me.as_str()))
                                        .map(|task| task.id.clone()))
                                })
                                .await?
                            } else {
                                None
                            }
                        }
                        None => None,
                    };
                    match &lead_task {
                        Some(t) => env.insert(crate::task::TASK_ENV.into(), t.clone()),
                        None => env.remove(crate::task::TASK_ENV),
                    };
                    lead_task
                }
            };
            // リードが立ててタスクに入るセッションには、リードの役を付けない(リードは人がタスクを立てて付ける)
            if join.is_some() && for_task.is_none() && role == Some(session::Role::Lead) {
                bail!("タスクの中には、リードの役のセッションを立てられない。子のタスクは `garenne task new` で頼む");
            }
            let pty_bin = session::find_pty(&exe).context("PTY の持ち手(garenne-pty)が見つからない")?;
            let claude_mod = session::find_claude_mod(&exe);
            // ID を決めて、記録するまで予約する(同時に立てる頼みと、同じ ID を選ばないように)
            let pty_sock = garenne_pty::socket_path();
            let pty_sock_s = pty_sock.to_str().context("持ち手のソケットの場所が UTF-8 でない")?.to_string();
            // タスクに入っている(入っていた)ID は使わない(記録の無いままタスクに残った ID を、別のセッションが
            // 受け継がないように)
            let members = with_tasks(core, |t| Ok(t.members())).await?;
            let inbox_dir = core.data_dir.join("inbox");
            let id = with_sessions(core, move |s, _| {
                s.mint_id(agent, |id| members.contains(id) || inbox_dir.join(format!("{id}.jsonl")).exists())
            })
            .await?;
            // リードのタスクに入れるのは、立てる前(立ち上がってすぐ上に送る報告が、リードに届くように)。片付けと
            // 重ならないよう、入れてから記録するまで枠の鍵を持つ(閉じたタスクのセッションが動き続けないように)
            let token = match session::status_token() {
                Ok(t) => t,
                Err(e) => {
                    let id = id.clone();
                    with_sessions(core, move |s, _| {
                        s.release(&id);
                        Ok(())
                    })
                    .await?;
                    return Err(e);
                }
            };
            let _joining = match &join {
                Some(task) => {
                    let guard = core.slots.lock().await;
                    // 鍵を取ってから、呼び手が今もこのタスクのリードかを確かめ直す
                    let (t2, id2) = (task.clone(), id.clone());
                    let me = from.clone().unwrap_or_default();
                    let as_lead = for_task.is_some();
                    let me_is_lead = as_lead || {
                        let me = me.clone();
                        with_sessions(
                            core,
                            move |s, _| Ok(s.get(&me).and_then(|r| r.role) == Some(session::Role::Lead)),
                        )
                        .await?
                    };
                    let joined = with_tasks(core, move |t| {
                        if as_lead {
                            return t.join(&t2, &id2, true);
                        }
                        let still = t.get(&t2).is_some_and(|x| !x.closed && x.lead.as_deref() == Some(me.as_str()));
                        if !me_is_lead || !still {
                            bail!("呼び手が、もうタスク {t2} のリードでない");
                        }
                        t.join(&t2, &id2, false)
                    })
                    .await;
                    if let Err(e) = joined {
                        let id = id.clone();
                        with_sessions(core, move |s, _| {
                            s.release(&id);
                            Ok(())
                        })
                        .await?;
                        return Err(e.context(format!("タスク {task} に入れられないので、立てない")));
                    }
                    Some(guard)
                }
                None => None,
            };
            // 立てられなかった・記録できなかったら、タスクから出す
            let leave = |id: String| {
                let task = join.clone();
                async move {
                    if let Some(task) = task {
                        let t2 = task.clone();
                        if let Err(e) = with_tasks(core, move |t| t.leave(&t2, &id)).await {
                            eprintln!("garenne: 立てられなかったセッションを、タスク {task} から出せない: {e:#}");
                        }
                    }
                }
            };
            let l = Launch {
                id: &id,
                agent,
                model: model.as_deref(),
                effort: effort.as_deref(),
                prompt: prompt.as_deref(),
                exe: &exe,
                claude_mod: claude_mod.as_deref(),
                status: Some((&pty_sock_s, &token)),
                read_only,
            };
            let spawned = async {
                let cmd = session::argv(&l)?;
                let bin = session::garenne_bin_dir(&core.data_dir, &exe)?;
                let env = session::env(&env, &id, &exe, &bin, &core.sock, &core.data_dir);
                garenne_pty::client::ensure_server_with(&pty_sock, &pty_bin).await?;
                pty_request(
                    core,
                    &pty_sock,
                    PtyOp::Spawn {
                        cmd,
                        cwd: Some(cwd.clone()),
                        env: Some(env),
                        cols,
                        rows,
                        status_token: Some(token.clone()),
                    },
                )
                .await
                .context("持ち手が立てられなかった")
            }
            .await;
            let (res, _) = match spawned {
                Ok(r) => r,
                Err(e) => {
                    leave(id.clone()).await;
                    let id = id.clone();
                    with_sessions(core, move |s, _| {
                        s.release(&id);
                        Ok(())
                    })
                    .await?;
                    return Err(e);
                }
            };
            let Some(pty) = res.id else {
                leave(id.clone()).await;
                let id2 = id.clone();
                with_sessions(core, move |s, _| {
                    s.release(&id2);
                    Ok(())
                })
                .await?;
                bail!("持ち手が ID を返さなかった");
            };
            let rec = SessionRec {
                id: id.clone(),
                agent,
                pty: pty.clone(),
                pty_sock: pty_sock_s.clone(),
                cwd,
                started_ms: crate::store::now_ms(),
                stopped: false,
                pane: false,
                status_token: None,
                wrapper_pid: None,
                wrapper_start: None,
                role: None,
                conversation: None,
                last_role: None,
                relaunchable: false,
                read_only,
            };
            // タスクのリードとして立てるものは、記録するのと同じ鍵の中でリードの役を付ける(立ち上がってすぐのリードが
            // 立てたセッションが、役の付く前に頼んで、タスクの外になってしまわないように)
            let lead_now = for_task.is_some() && role == Some(session::Role::Lead);
            let id_for_role = id.clone();
            if let Err(e) = with_sessions(core, move |s, _| {
                s.started(rec)?;
                // 付けられなくても、記録は残す(このあと、ふつうの道で付け直す)
                if lead_now && let Err(e) = s.set_role(&id_for_role, Some(session::Role::Lead)) {
                    eprintln!("garenne: タスクのリード {id_for_role} に、記録と一緒に役を付けられない: {e:#}");
                }
                Ok(())
            })
            .await
            {
                // 記録できないセッションは、誰も片付けられないので止める
                let _ = pty_request(core, &pty_sock, PtyOp::Kill { id: pty }).await;
                leave(id.clone()).await;
                return Err(e.context("立てたセッションを記録できないので止めた"));
            }
            drop(_joining);
            // 役は、記録してから付ける(窓口を付けるときに、前の窓口から外す決まりを、手で付けるときと同じにするため)。
            // すぐ終わったものには付けない(動いている窓口から役を外さないように)。
            // 付けられなくても、立てたセッションは止めない(人があとから付けられる)
            let mut unassigned = None;
            let mut role = role;
            if let Some(r) = role {
                let rec = with_sessions(core, {
                    let id = id.clone();
                    move |s, _| s.get(&id).cloned().context("記録したセッションが無い")
                })
                .await?;
                let sid = id.clone();
                let got = match agent_running(core, &rec).await {
                    Ok(true) => {
                        with_sessions(core, move |s, _| {
                            // 自動で窓口にするときは、立てているあいだにほかの窓口が決まっていれば付けない
                            let taken = auto_desk
                                && s.all().any(|o| {
                                    o.id != sid
                                        && o.role == Some(session::Role::Desk)
                                        && !o.stopped
                                        && !dead_desks.contains(&o.id)
                                });
                            if taken {
                                return Ok((false, None));
                            }
                            s.set_role(&sid, Some(r)).map(|u| (true, u))
                        })
                        .await
                    }
                    Ok(false) => Err(anyhow::anyhow!("立ててすぐ終わった")),
                    Err(e) => Err(e),
                };
                match got {
                    Ok((true, u)) => unassigned = u,
                    Ok((false, _)) => role = None,
                    Err(e) => {
                        eprintln!("garenne: {id} に役を付けられない: {e:#}");
                        role = None;
                    }
                }
            }
            watch_pty(core, &pty_sock_s);
            requeue_left_desk(core, unassigned.clone().into_iter().collect()).await;
            Ok(Response { ok: true, session: Some(id), role, unassigned, ..Default::default() })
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
        Op::Adopt { agent, pty, pty_sock, cwd, codex_home, token, wrapper_pid, resume, relaunch } => {
            if from.is_some() {
                bail!("エージェントの中からは届け出られない");
            }
            if !Path::new(&cwd).is_absolute() || !Path::new(&cwd).is_dir() {
                bail!("作業フォルダが無い: {cwd}");
            }
            if !Path::new(&pty_sock).is_absolute() {
                bail!("持ち手のソケットの場所が絶対パスでない: {pty_sock}");
            }
            if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("状態の印の形が違う");
            }
            if agent == session::Agent::Codex {
                // 本体の CODEX_HOME も、相対なら本体の作業フォルダ(/)から引いた絶対パスで比べる
                let mine = session::codex_home(std::env::var("CODEX_HOME").ok(), std::env::var("HOME").ok())
                    .map(|h| std::path::absolute(&h).map(|p| p.to_string_lossy().into_owned()).unwrap_or(h));
                if codex_home != mine {
                    bail!(
                        "CODEX_HOME が本体({mine:?})と違う({codex_home:?})。声かけが届かないので、garenne につながない"
                    );
                }
            }
            // resume なら、その会話を最後に持っていた、止まったセッションの ID と、終わって外れた役を引き継ぐ
            // (済んでいない知らせは ID ごとに記録にあるので、そのまま届く)。動いているものは引き継がない
            let mut carried: Option<(SessionRec, Option<session::Role>)> = None;
            if let Some(conv) = resume.as_deref().filter(|c| valid_conversation(c)) {
                let found = with_sessions(core, {
                    let conv = conv.to_string();
                    move |s, _| Ok(s.by_conversation(agent, &conv).cloned())
                })
                .await?;
                // 終わっているとみなすのは、止まったものと、ラッパーがいなくなったシェルのペインのものだけ(本体が立てて
                // 自分で終わったものは、持ち手にセッションが残るので引き継がない。garenne stop で止めれば引き継ぐ)
                if let Some(prev) = found.filter(|p| p.stopped || (p.pane && !wrapper_alive(p))) {
                    carried = with_sessions(core, move |s, _| {
                        // 確かめたあとに、ほかの頼みが同じ ID を立て直していないか(記録が同じ起動のままか)
                        let same = s.get(&prev.id).is_some_and(|r| {
                            r.started_ms == prev.started_ms && r.pty == prev.pty && r.stopped == prev.stopped
                        });
                        if !same || !s.reserve(&prev.id) {
                            return Ok(None);
                        }
                        Ok(Some((prev, None)))
                    })
                    .await?;
                }
            }
            // ラッパーが殺されたペインの印が残っていれば、先に外す(引き継いだあとは、その記録を誰も片付けないので)
            if let Some((prev, _)) = &carried
                && prev.pane
                && !prev.stopped
            {
                let clear = PtyOp::SetToken { id: prev.pty.clone(), token: None, expect: prev.status_token.clone() };
                let _ =
                    tokio::time::timeout(Duration::from_secs(3), pty_request(core, Path::new(&prev.pty_sock), clear))
                        .await;
            }
            let resumed = carried.is_some();
            let (id, carried_role) = match carried {
                Some((prev, role)) => (prev.id, role),
                None => {
                    // タスクに入っている(入っていた)ID は使わない(記録の無いままタスクに残った ID を、別のセッションが
                    // 受け継がないように)
                    let members = with_tasks(core, |t| Ok(t.members())).await?;
                    let inbox_dir = core.data_dir.join("inbox");
                    let id = with_sessions(core, move |s, _| {
                        s.mint_id(agent, |id| members.contains(id) || inbox_dir.join(format!("{id}.jsonl")).exists())
                    })
                    .await?;
                    (id, None)
                }
            };
            let sock_path = PathBuf::from(&pty_sock);
            let got = async {
                let args = session::agent_args(
                    agent,
                    &id,
                    &exe,
                    session::find_claude_mod(&exe).as_deref(),
                    Some((&pty_sock, &token)),
                )?;
                // 印の無いセッションにだけ付ける(同じペインで動いているエージェントや、本体が立てたセッションの印を奪わない)
                let set = || {
                    pty_request(
                        core,
                        &sock_path,
                        PtyOp::SetToken { id: pty.clone(), token: Some(token.clone()), expect: None },
                    )
                };
                if set().await.is_err() {
                    // 前のエージェントのラッパーが殺されて(kill -9 など)印が残っていれば、片付けてからもう一度付ける
                    reclaim(core, &sock_path, &pty).await;
                    set().await.context("持ち手のセッションに印を付けられなかった")?;
                }
                anyhow::Ok(args)
            }
            .await;
            let args = match got {
                Ok(a) => a,
                Err(e) => {
                    let id = id.clone();
                    with_sessions(core, move |s, _| {
                        s.release(&id);
                        Ok(())
                    })
                    .await?;
                    return Err(e);
                }
            };
            let rec = SessionRec {
                id: id.clone(),
                agent,
                pty: pty.clone(),
                pty_sock,
                cwd,
                started_ms: crate::store::now_ms(),
                stopped: false,
                pane: true,
                status_token: Some(token.clone()),
                wrapper_pid,
                wrapper_start: wrapper_pid.and_then(process_start),
                role: carried_role,
                conversation: resume.filter(|_| resumed),
                last_role: None,
                relaunchable: relaunch,
                read_only: false,
            };
            // 同じペインの前のエージェントで、終わりを知らせられなかったもの(本体が止まっていた、など)を、ここで
            // 止まったものにする(持ち手の印は、もう無いと確かめてある)
            let stale: Vec<String> = with_sessions(core, {
                let (pty, sock) = (rec.pty.clone(), rec.pty_sock.clone());
                move |s, _| {
                    Ok(s.all()
                        .filter(|r| r.pane && !r.stopped && r.pty == pty && r.pty_sock == sock)
                        .map(|r| r.id.clone())
                        .collect())
                }
            })
            .await
            .unwrap_or_default();
            for old in stale {
                let _ = with_sessions(core, move |s, _| s.stopped(&old)).await;
            }
            // 戻す窓口は、記録するのと同じ鍵の中で決める(待つあいだに人がほかに窓口を付けていたら、戻さない)
            let recorded = with_sessions(core, move |s, _| {
                let mut rec = rec;
                // 戻す役は、記録する時点の前の記録から決める(あいだに人が外した役を戻さないように)
                // レビューの役は戻さない(人が立てた resume は道具を絞っていないので。読むだけで立て直すには、人が
                // `garenne role <ID> review --relaunch` で頼む)
                if resumed {
                    rec.role =
                        s.get(&rec.id).and_then(|r| r.role.or(r.last_role)).filter(|r| *r != session::Role::Review);
                }
                if rec.role == Some(session::Role::Desk)
                    && s.all().any(|r| r.id != rec.id && r.role == Some(session::Role::Desk))
                {
                    rec.role = None;
                }
                let role = rec.role;
                s.started(rec)?;
                Ok(role)
            })
            .await;
            let carried_role = match recorded {
                Ok(r) => r,
                Err(e) => {
                    let _ =
                        pty_request(core, &sock_path, PtyOp::SetToken { id: pty, token: None, expect: Some(token) })
                            .await;
                    return Err(e.context("届け出を記録できない"));
                }
            };
            // 立て直したエージェントは、前の割り込みの待ちを受け継がない(済んでいない知らせに声をかけ直せるように)
            if resumed {
                let (c, id) = (core.clone(), id.clone());
                if let Ok(Ok(st)) = tokio::task::spawn_blocking(move || c.lock().set_held(&id, false)).await {
                    let _ = core.changed.send(st);
                }
            }
            watch_pty(core, &sock_path.to_string_lossy());
            Ok(Response {
                ok: true,
                session: Some(id),
                args: Some(args),
                role: carried_role,
                resumed,
                ..Default::default()
            })
        }
        Op::Release => {
            let id = from.context("セッションの ID が無い")?;
            core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            let rec = with_sessions(core, {
                let id = id.clone();
                move |s, _| s.get(&id).cloned().with_context(|| format!("本体が知らないセッション: {id}"))
            })
            .await?;
            if !rec.pane {
                bail!("シェルのペインで立てたエージェントではない: {id}");
            }
            // 自分の付けた印のときだけ外す(シェルが先に終わっていれば、外す印も無い)
            let _ = pty_request(
                core,
                Path::new(&rec.pty_sock),
                PtyOp::SetToken { id: rec.pty, token: None, expect: rec.status_token },
            )
            .await;
            if !rec.stopped {
                with_sessions(core, move |s, _| s.stopped(&id)).await?;
            }
            Ok(Response { ok: true, ..Default::default() })
        }
        Op::Relaunch => {
            let id = from.context("セッションの ID が無い")?;
            let Some(p) = core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) else {
                bail!("立て直しの頼みが無い: {id}");
            };
            // 古い頼み(ほかの付け替えに道を譲ったあとのもの)は使わない(あとで人が付けた役を上書きしないように)
            if crate::store::now_ms() >= p.asked_ms + RELAUNCH_HOLD_MS {
                bail!("立て直しの頼みが古い: {id}");
            }
            let rec = with_sessions(core, {
                let id = id.clone();
                move |s, _| s.get(&id).cloned().with_context(|| format!("本体が知らないセッション: {id}"))
            })
            .await?;
            if !rec.pane || rec.stopped || rec.started_ms != p.started_ms {
                bail!("立て直しを頼んだときと、セッションが違う: {id}");
            }
            let conv = rec.conversation.clone().context("会話の ID が届いていないので、立て直せない")?;
            let token = rec.status_token.clone().context("状態の印が無い")?;
            let mut args = session::agent_args(
                rec.agent,
                &id,
                &exe,
                session::find_claude_mod(&exe).as_deref(),
                Some((&rec.pty_sock, &token)),
            )?;
            args.extend(["--resume".into(), conv]);
            if p.role == Some(session::Role::Review) {
                args.extend(session::read_only_args());
            }
            // 役と道具の縛りは、立て直す引数を返すのと同じときに書く(縛りの無いまま、レビューの役で知らせを受けないように)
            let (role, sid) = (p.role, id.clone());
            let (prev, unassigned) = with_sessions(core, move |s, _| {
                let prev = s.get(&sid).and_then(|r| r.role);
                s.set_read_only(&sid, role == Some(session::Role::Review))?;
                Ok((prev, s.set_role(&sid, role)?))
            })
            .await?;
            let mut left = unassigned.clone().into_iter().collect::<Vec<_>>();
            if prev == Some(session::Role::Desk) && role != Some(session::Role::Desk) {
                left.push(id.clone());
            }
            requeue_left_desk(core, left).await;
            // 止めたエージェントの状態(idle)を消す(新しいエージェントが知らせるまで、次の立て直しを通さないように)
            let clear = PtyOp::Status {
                token,
                status: garenne_pty::proto::AgentStatus { state: "clear".into(), ..Default::default() },
            };
            let _ =
                tokio::time::timeout(Duration::from_secs(3), pty_request(core, Path::new(&rec.pty_sock), clear)).await;
            Ok(Response { ok: true, session: Some(id), args: Some(args), role, unassigned, ..Default::default() })
        }
        Op::Stop { id } => {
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
                Err(e) if !Path::new(&rec.pty_sock).exists() || e.to_string().starts_with("持ち手につなげない") =>
                    {}
                Err(e) => return Err(e.context("持ち手が止められなかった")),
            }
            if !rec.stopped {
                with_sessions(core, move |s, _| s.stopped(&id)).await?;
            }
            Ok(Response { ok: true, ..Default::default() })
        }
        Op::SetRole { id, role, relaunch } => {
            let mut in_my_task = false;
            // セッションの中から変えられるのは窓口だけで、ほかのセッションのリード・実装の役を付ける・外すことだけ。
            // 窓口の役そのものを動かす(付ける・外す・移す)のは人だけ(エージェントが窓口を取り違えて動かさないように)
            if let Some(me) = &from {
                use crate::session::Role;
                if matches!(role, Some(Role::Desk)) {
                    bail!("窓口は人が付ける。セッションの中からは付けられない");
                }
                if me == &id {
                    bail!("自分の役は、セッションの中からは変えられない");
                }
                let (mine, theirs) = with_sessions(core, {
                    let (me, id) = (me.clone(), id.clone());
                    move |s, _| Ok((s.get(&me).and_then(|r| r.role), s.get(&id).and_then(|r| r.role)))
                })
                .await?;
                // 呼び手がリードのタスクの中のセッションか(鍵の中で、リードの決まりを確かめ直すのに使う)
                let (me2, id2) = (me.clone(), id.clone());
                in_my_task = with_tasks(core, move |t| {
                    Ok(t.of_session(&me2).is_some_and(|task| {
                        task.lead.as_deref() == Some(me2.as_str()) && task.sessions.iter().any(|s| s == &id2)
                    }))
                })
                .await?;
                // リードは、自分のタスクの中のセッションに、実装の役を付ける・外すことだけできる(タスクの外には
                // 付けられない。レビューの役は、読むだけの道具で立て直すので、人が頼む)
                if mine == Some(Role::Lead) {
                    lead_may_set_role(core, me, &id, role, theirs).await?;
                } else if mine != Some(Role::Desk) {
                    bail!("ほかのセッションの役を変えられるのは、窓口・人・そのタスクのリードだけ");
                }
                if theirs == Some(Role::Desk) {
                    bail!("窓口の役は人が外す。セッションの中からは外せない");
                }
            }
            let rec = with_sessions(core, {
                let id = id.clone();
                move |s, _| s.get(&id).cloned().with_context(|| format!("本体が知らないセッション: {id}"))
            })
            .await?;
            // レビューの役は、読むだけの道具で立てたものにだけ付く。付ける・外すのに、道具の縛りを変える立て直しが要る
            if let Some(res) = review_switch(core, &rec, role, relaunch, from.is_some()).await? {
                return Ok(res);
            }
            // 持ち手で動いているものにだけ付ける(エージェントが自分で終わったものに、窓口を移さないように)
            if role.is_some() && !rec.stopped && !agent_running(core, &rec).await? {
                bail!("持ち手で動いていないセッションには役を付けられない: {id}");
            }
            // リードからの頼みは、片付けと重ならないよう枠の鍵を持ち、書き込む直前に、相手が今もリードのタスクの
            // 中かを確かめ直す
            let _slots = match &from {
                Some(me) if in_my_task => {
                    let g = core.slots.lock().await;
                    let (me2, id2) = (me.clone(), id.clone());
                    in_my_task = with_tasks(core, move |t| {
                        Ok(t.of_session(&me2).is_some_and(|task| {
                            task.lead.as_deref() == Some(me2.as_str()) && task.sessions.iter().any(|s| s == &id2)
                        }))
                    })
                    .await?;
                    Some(g)
                }
                _ => None,
            };
            let target = id.clone();
            let caller = from.clone();
            let (prev, unassigned) = with_sessions(core, move |s, _| {
                let prev = s.get(&id).and_then(|r| r.role);
                // 窓口からの頼みは、書き込むのと同じ鍵の中で確かめ直す(上で確かめてから、持ち手に聞くあいだに、人が
                // 窓口を移したかもしれないので)
                if let Some(me) = &caller {
                    use crate::session::Role;
                    let mine = s.get(me).and_then(|r| r.role);
                    if mine != Some(Role::Desk) && mine != Some(Role::Lead) {
                        bail!("ほかのセッションの役を変えられるのは、窓口・人・そのタスクのリードだけ");
                    }
                    if mine == Some(Role::Lead) && prev.is_some_and(|p| p != Role::Implement) {
                        bail!("リードが変えられるのは、実装の役か役の無いセッションだけ");
                    }
                    if mine == Some(Role::Lead) && !matches!(role, None | Some(Role::Implement)) {
                        bail!("リードが付けられるのは実装の役だけ");
                    }
                    if mine == Some(Role::Lead) && !in_my_task {
                        bail!("リードが役を変えられるのは、自分のタスクの中のセッションだけ");
                    }
                    if prev == Some(Role::Desk) {
                        bail!("窓口の役は人が外す。セッションの中からは外せない");
                    }
                }
                Ok((prev, s.set_role(&id, role)?))
            })
            .await?;
            // ふつうの付け替えが通ったら、残っていた立て直しの頼みは捨てる(あとで立て直したときに、この役を上書きしない)
            core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(&target);
            let mut left = unassigned.clone().into_iter().collect::<Vec<_>>();
            if prev == Some(crate::session::Role::Desk) && role != Some(crate::session::Role::Desk) {
                left.push(target);
            }
            requeue_left_desk(core, left).await;
            Ok(Response { ok: true, unassigned, ..Default::default() })
        }
        _ => unreachable!(),
    }
}

/// レビューの役を付ける・外す頼みのうち、立て直しの要るもの。シェルのペインのものは、ラッパーに立て直しを頼んで
/// 答えを返す(役は立て直したときに付く)。立て直しの要らないもの(レビューの役に関わらない、本体が読むだけで
/// 立てたものから外す)は None を返し、ふつうに付ける。立て直せないものは断る
pub(super) async fn review_switch(
    core: &Arc<Core>,
    rec: &crate::session::SessionRec,
    role: Option<crate::session::Role>,
    relaunch: bool,
    inside: bool,
) -> Result<Option<Response>> {
    use crate::session::{Agent, Role};
    let id = &rec.id;
    // 立て直しの途中は、どの役の付け替えも断る(立て直したときに付く役と、食い違わないように)。ラッパーが取りに
    // 来ないまま残ったもの(本物が SIGTERM で終わらない、など)は、しばらくしたら頼み直せる
    if core
        .relaunch
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .is_some_and(|p| crate::store::now_ms() < p.asked_ms + RELAUNCH_HOLD_MS)
    {
        bail!("{id} は立て直しの途中。済んでから頼み直す");
    }
    // 道具の縛り(立てたときに決まる)が、付ける役と合わないときだけ、立て直しが要る
    let want = role == Some(Role::Review);
    if want == rec.read_only {
        return Ok(None);
    }
    let to_review = want;
    if inside {
        bail!("レビューの役の付け外しは、立て直しが要るので人が頼む。セッションの中からは頼めない");
    }
    if rec.stopped {
        bail!("止まったセッションには役を付けられない: {id}");
    }
    if to_review && rec.agent != Agent::Claude {
        bail!("レビューの役を付けられるのは Claude Code だけ(Codex には、知らせの中身を渡す道が無い): {id}");
    }
    if !rec.pane {
        // 本体が読むだけで立てたものは、外すこともできない(外すと mod がふつうの声かけをするが、`garenne inbox` を
        // 呼べないので、知らせが済まないまま残る)
        if to_review {
            bail!(
                "本体が立てたセッションは、まだ立て直せない。`garenne start claude --role review` で、読むだけで立てる: {id}"
            );
        }
        bail!("読むだけで立てたセッションは、レビューの役を外せない(道具が絞られたままなので)。止めて立て直す: {id}");
    }
    let tools = if to_review { "読むだけの道具(Read・Grep・Glob)" } else { "普段の道具" };
    if !relaunch {
        bail!(
            "{id} は立て直しが要る(今のエージェントを止め、同じ会話を{tools}で resume する)。よければ --relaunch を付けて頼み直す"
        );
    }
    if !rec.relaunchable {
        bail!(
            "{id} のラッパーは立て直しを受けられない(前の版の garenne で立てた)。エージェントを終えて、立て直してから頼む"
        );
    }
    if rec.conversation.is_none() {
        bail!("{id} の会話の ID が届いていないので、立て直せない");
    }
    let pid = rec.wrapper_pid.with_context(|| format!("{id} のラッパーの PID が無い"))?;
    // PID が使い回されていないか(届け出のときと同じプロセスか)。ラッパーでないプロセスは SIGUSR1 で終わるので
    if rec.wrapper_start.is_none() || process_start(pid) != rec.wrapper_start {
        bail!("{id} のラッパーが見つからない(PID {pid} は、届け出たときのプロセスでない)");
    }
    if !agent_running(core, rec).await? {
        bail!("持ち手で動いていないセッションは立て直せない: {id}");
    }
    // 待っている(idle)と分かっているときだけ止める(ターンや問いを途中で切らないように。分からないときも止めない)
    let idle = pty_list(core, &rec.pty_sock)
        .await
        .and_then(|l| l.into_iter().find(|i| i.id == rec.pty))
        .and_then(|i| i.status)
        .is_some_and(|st| st.state == "idle");
    if !idle {
        bail!("{id} が待っている(idle)と分からない(動いているか、人の答えを待っている)。止まってから頼み直す");
    }
    {
        // 頼みは1つずつ(前の立て直しが済む前に重ねると、前の立て直しが後の頼みを使い切ってしまうので)。
        // ラッパーが取りに来ないまま残ったもの(本物が SIGTERM で終わらない、など)は、しばらくしたら上書きする
        let mut pending = core.relaunch.lock().unwrap_or_else(|e| e.into_inner());
        if pending.get(id).is_some_and(|p| crate::store::now_ms() < p.asked_ms + RELAUNCH_HOLD_MS) {
            bail!("{id} は立て直しの途中。済んでから頼み直す");
        }
        pending.insert(id.clone(), Relaunch { role, started_ms: rec.started_ms, asked_ms: crate::store::now_ms() });
    }
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGUSR1) } != 0 {
        let e = std::io::Error::last_os_error();
        core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        bail!("{id} のラッパーに立て直しを頼めない: {e}");
    }
    Ok(Some(Response { ok: true, session: Some(id.clone()), relaunching: true, ..Default::default() }))
}

/// 窓口から外れた Codex のセッションに、済んでいない知らせがあれば声かけを積む(窓口のあいだは積まず、外れたあとは
/// 済んでいない知らせが無い状態から届いたときにしか積まないので、ここで積まないと、知らせが残ったまま止まる)
pub(super) async fn requeue_left_desk(core: &Arc<Core>, ids: Vec<String>) {
    let Some(bin) = core.codex.clone() else { return };
    for id in ids {
        let c = core.clone();
        let got = tokio::task::spawn_blocking(move || {
            let mut store = c.lock();
            let st = store.status(&id)?;
            let thread = if st.arrived > st.read { store.codex_thread(&id)? } else { None };
            anyhow::Ok(thread.map(|t| (id, t)))
        })
        .await;
        match got {
            Ok(Ok(Some((id, thread)))) => core.queue.push(bin.clone(), id, thread),
            Ok(Ok(None)) => {}
            Ok(Err(e)) => eprintln!("garenne: 窓口から外れたセッションの知らせを確かめられない: {e:#}"),
            Err(e) => eprintln!("garenne: 窓口から外れたセッションの知らせを確かめられない: {e}"),
        }
    }
}

/// 会話の ID に使えるか(Claude Code のセッションの ID、Codex のスレッドの ID)
pub(super) fn valid_conversation(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.starts_with('-') && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}

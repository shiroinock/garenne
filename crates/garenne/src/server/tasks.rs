//! タスクへの頼み:立てる・一覧する・見る・予定の PR・決定。

use super::*;

pub(super) async fn with_tasks<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut crate::task::Tasks) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || f(&mut c.tasks.lock().unwrap_or_else(|e| e.into_inner()))).await?
}

/// タスクを立てる・一覧する・見る
pub(super) async fn task_op(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    use crate::session::Role;
    use crate::worktree::{self, Repo};
    let tasks = |v: Vec<crate::task::TaskRec>| Response { ok: true, tasks: Some(v), ..Default::default() };
    match op {
        Op::Tasks => {
            let mut v: Vec<_> = with_tasks(core, |t| Ok(t.all().cloned().collect())).await?;
            v.sort_by_key(|t: &crate::task::TaskRec| t.created_ms);
            Ok(tasks(v))
        }
        Op::Task { id } => {
            let t =
                with_tasks(core, move |t| t.get(&id).cloned().with_context(|| format!("タスク {id} が無い"))).await?;
            Ok(tasks(vec![t]))
        }
        Op::TaskAct { id, act } => {
            let t = task_act(core, &id, act, from).await?;
            Ok(tasks(vec![t]))
        }
        Op::Decide { task, title, body } => {
            let Some(me) = from else {
                bail!(
                    "人の決定は、garenne の画面の入り口から記録する(画面には、まだ入り口が無い)。セッションの中からは、リードか窓口が記録する"
                );
            };
            let title = check_title(&title, "決定の要約")?;
            if let Some(b) = &body
                && b.len() > proto::MAX_BODY
            {
                bail!("決定の本文が長すぎる({} バイトまで)", proto::MAX_BODY);
            }
            // 記録できるのは、そのタスクのリード(今もリードの役)と窓口
            let me2 = me.clone();
            let role = with_sessions(core, move |s, _| Ok(s.get(&me2).and_then(|r| r.role))).await?;
            let t = open_task(core, &task).await?;
            let lead_here = role == Some(Role::Lead) && t.lead.as_deref() == Some(me.as_str());
            if role != Some(Role::Desk) && !lead_here {
                bail!("決定を記録できるのは、そのタスクのリードと窓口だけ");
            }
            let role_name = role.map(|r| r.name().to_string());
            let d = with_tasks(core, move |t| t.decide(&task, &title, body, &me, role_name)).await?;
            let all = with_tasks(core, |t| Ok(t.decisions())).await?;
            let one = all.into_iter().filter(|x| x.decision.id == d.id).collect();
            Ok(Response { ok: true, decisions: Some(one), ..Default::default() })
        }
        Op::Decisions { project, task, grep } => {
            let grep = grep.map(|g| g.to_lowercase());
            let all = with_tasks(core, |t| Ok(t.decisions())).await?;
            let hit = all
                .into_iter()
                .filter(|d| project.as_ref().is_none_or(|p| &d.project == p))
                .filter(|d| task.as_ref().is_none_or(|t| &d.task == t))
                .filter(|d| {
                    grep.as_ref().is_none_or(|g| {
                        d.decision.title.to_lowercase().contains(g)
                            || d.decision.body.as_ref().is_some_and(|b| b.to_lowercase().contains(g))
                    })
                })
                .collect();
            Ok(Response { ok: true, decisions: Some(hit), ..Default::default() })
        }
        Op::TaskNew { title, body, cwd, base, name, agent, model, effort, env, cols, rows } => {
            let title = check_title(&title, "タスクの題")?;
            if !Path::new(&cwd).is_absolute() {
                bail!("作業フォルダが絶対パスでない: {cwd}");
            }
            // タスクを頼めるのは、人・窓口・リード(リードが頼むと、そのタスクの子になる)
            let parent = match &from {
                None => None,
                Some(f) => {
                    let f2 = f.clone();
                    let role = with_sessions(core, move |s, _| Ok(s.get(&f2).and_then(|r| r.role))).await?;
                    match role {
                        Some(Role::Desk) => None,
                        Some(Role::Lead) => {
                            let f2 = f.clone();
                            // そのタスクのリードであるときだけ(リードの役を持つだけのタスクの中のセッションは、子を立てない)
                            let t = with_tasks(core, move |t| {
                                Ok(t.of_session(&f2)
                                    .filter(|t| t.lead.as_deref() == Some(f2.as_str()))
                                    .map(|t| t.id.clone()))
                            })
                            .await?;
                            Some(t.context(
                                "リードだが、どのタスクのリードでもない。子のタスクは、タスクのリードから頼む",
                            )?)
                        }
                        _ => bail!("タスクを頼めるのは、人・窓口・リードだけ"),
                    }
                }
            };
            let id = with_tasks(core, |t| t.mint_id()).await?;
            // リポジトリと分ける元を先に決める(ネットワークに出る fetch を、枠の鍵の外でする)
            let (id2, name2) = (id.clone(), name.clone());
            let title2 = title.clone();
            let planned = tokio::task::spawn_blocking(move || -> Result<(Repo, String, String, String)> {
                let repo = Repo::find(Path::new(&cwd))?;
                let (base, start) = repo.start_point(base.as_deref())?;
                let owner = repo.branch_owner().unwrap_or_else(|| "garenne".into());
                let word = match name2 {
                    Some(n) => {
                        let s = worktree::slug(&n);
                        if s.is_empty() {
                            bail!("ブランチの名前に入れる語には、英数字を入れる: {n:?}");
                        }
                        s
                    }
                    None => Some(worktree::slug(&title2)).filter(|s| !s.is_empty()).unwrap_or_else(|| "task".into()),
                };
                let short = id2.trim_start_matches("t-");
                Ok((repo, base, start, format!("{owner}/{word}-{short}")))
            })
            .await?;
            let (repo, base, start, branch) = match planned {
                Ok(p) => p,
                Err(e) => {
                    release_task(core, &id).await?;
                    return Err(e);
                }
            };
            // 枠の置き場の中で、止まっていない記録のセッションのうち、自分で終わったと分かったものは数えない
            // (終わっても止まった印が付かないので、記録だけで数えると、その枠がずっと使い回されなくなる)
            let root = worktree::root()?;
            let root_c = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            let root2 = root.clone();
            let near: Vec<crate::session::SessionRec> = with_sessions(core, move |s, _| {
                Ok(s.all()
                    .filter(|r| {
                        !r.stopped && (Path::new(&r.cwd).starts_with(&root2) || Path::new(&r.cwd).starts_with(&root_c))
                    })
                    .cloned()
                    .collect())
            })
            .await?;
            // 動いているかは、鍵の外でまとめて同時に聞く(記録が増えても、ほかの頼みを待たせないように)
            let mut asks = tokio::task::JoinSet::new();
            for r in near {
                let c = core.clone();
                asks.spawn(async move {
                    // 聞けないものは、動いているとみなす(動いているセッションの枠を使わないように)
                    let live = !matches!(agent_running(&c, &r).await, Ok(false));
                    live.then(|| std::fs::canonicalize(&r.cwd).unwrap_or_else(|_| r.cwd.clone().into()))
                });
            }
            let mut busy: Vec<std::path::PathBuf> = Vec::new();
            while let Some(got) = asks.join_next().await {
                busy.extend(got.ok().flatten());
            }
            // 枠を選んで記録するまでを1つずつにする(同時に頼まれても、同じ枠を選ばないように)
            let slots = core.slots.lock().await;
            // 開いているタスクの枠は使わない
            let mut used = with_tasks(core, |t| Ok(t.used_worktrees())).await?;
            let title3 = title.clone();
            let prepared = tokio::task::spawn_blocking(move || -> Result<crate::task::Created> {
                let dir = repo.slots_dir(&root)?;
                for cwd in busy {
                    // セッションの作業フォルダが枠の中なら、その枠を使っているとみなす
                    if let Ok(rest) = cwd.strip_prefix(&dir)
                        && let Some(first) = rest.components().next()
                    {
                        used.insert(dir.join(first));
                    }
                }
                let slot = repo.prepare_slot(&root, &used, &branch, &start)?;
                Ok(crate::task::Created {
                    title: title3,
                    body: None,
                    repo: repo.top.to_string_lossy().into_owned(),
                    base,
                    start,
                    branch,
                    worktree: slot.to_string_lossy().into_owned(),
                    parent: None,
                    by: None,
                })
            })
            .await?;
            let created = match prepared {
                Ok(mut c) => {
                    c.body = body.clone();
                    c.parent = parent;
                    c.by = from.clone();
                    c
                }
                Err(e) => {
                    release_task(core, &id).await?;
                    return Err(e);
                }
            };
            let id2 = id.clone();
            let rec = with_tasks(core, move |t| t.create(&id2, created)).await?;
            drop(slots);

            // リードを、枠の中に立てる
            let mut env = env;
            env.insert(crate::task::TASK_ENV.into(), id.clone());
            // 頼んだ人のフォルダの PWD を持ち込まない(Start が作業フォルダに合わせる)
            let prompt = lead_prompt(&rec);
            let started = Box::pin(sessions_op(
                core,
                Op::Start {
                    agent,
                    model,
                    effort,
                    prompt: Some(prompt),
                    cwd: rec.worktree.clone(),
                    env,
                    cols,
                    rows,
                    role: Some(Role::Lead),
                    no_role: false,
                    for_task: Some(id.clone()),
                },
                from,
            ))
            .await;
            // 立ったセッション(役が付かなくても、記録に入れられなくても、立ってはいる)
            let mut spawned: Option<String> = None;
            let joined: Result<(String, crate::task::TaskRec)> = async {
                let r = started?;
                let lead = r.session.context("リードの ID が返らなかった")?;
                spawned = Some(lead.clone());
                // 役が付かなかったら、動いているかを聞き直す。終わったと分かったものだけリードにせず、聞けなかった
                // だけなら役を付け直す(持ち手の答えが遅れただけで、動いているリードを止めないように)
                if r.role != Some(Role::Lead) {
                    let l2 = lead.clone();
                    let srec = with_sessions(core, move |s, _| s.get(&l2).cloned().context("立てたリードの記録が無い"))
                        .await?;
                    if let Ok(false) = agent_running(core, &srec).await {
                        bail!("{lead} は立ったが、すぐ終わった");
                    }
                    let l2 = lead.clone();
                    with_sessions(core, move |s, _| s.set_role(&l2, Some(Role::Lead)))
                        .await
                        .with_context(|| format!("{lead} は立ったが、リードの役を付けられない"))?;
                }
                let (id2, lead2) = (id.clone(), lead.clone());
                let rec = with_tasks(core, move |t| t.join(&id2, &lead2, true)).await?;
                Ok((lead, rec))
            }
            .await;
            match joined {
                Ok((lead, rec)) => Ok(Response {
                    ok: true,
                    session: Some(lead),
                    role: Some(Role::Lead),
                    tasks: Some(vec![rec]),
                    ..Default::default()
                }),
                Err(e) => {
                    // 立ったセッションは止める(終わりにしたタスクのリードのつもりで、枠の中で動き続けないように)
                    if let Some(s) = spawned
                        && let Err(se) = Box::pin(sessions_op(core, Op::Stop { id: s.clone() }, None)).await
                    {
                        eprintln!("garenne: タスク {id} のために立てた {s} を止められない: {se:#}");
                    }
                    let (id2, why) = (id.clone(), format!("リードを立てられなかった: {e:#}"));
                    let _ = with_tasks(core, move |t| t.close(&id2, &why)).await;
                    bail!(
                        "タスク {id} の worktree は {} に用意したが、リードを立てられなかった(タスクは終わりにした): {e:#}",
                        rec.worktree
                    )
                }
            }
        }
        _ => unreachable!(),
    }
}

/// タスクの題・PR の題に使える形か
pub(super) fn check_title(title: &str, what: &str) -> Result<String> {
    let t = title.trim().to_string();
    if t.is_empty() || t.chars().count() > 200 || t.chars().any(char::is_control) {
        bail!("{what}は、制御文字を含まない 1〜200 文字にする");
    }
    Ok(t)
}

/// 開いているタスクの記録
pub(super) async fn open_task(core: &Arc<Core>, id: &str) -> Result<crate::task::TaskRec> {
    let id = id.to_string();
    with_tasks(core, move |t| {
        let r = t.get(&id).cloned().with_context(|| format!("タスク {id} が無い"))?;
        if r.closed {
            bail!("タスク {id} はもう終わっている");
        }
        Ok(r)
    })
    .await
}

/// GitHub に聞く場所(枠が消えていれば、元のチェックアウト)
pub(super) fn gh_dir(t: &crate::task::TaskRec) -> std::path::PathBuf {
    let w = Path::new(&t.worktree);
    if w.is_dir() { w.to_path_buf() } else { Path::new(&t.repo).to_path_buf() }
}

/// 結び付いた PR(開いているか閉じたもの)の状態を GitHub に聞き直す。聞けないものがあれば失敗にする
pub(super) async fn refresh_prs(core: &Arc<Core>, id: &str) -> Result<crate::task::TaskRec> {
    let (rec, errs) = refresh_some(core, id).await?;
    if !errs.is_empty() {
        bail!("PR の状態を GitHub に聞けない:\n- {}", errs.join("\n- "));
    }
    Ok(rec)
}

/// 結び付いた PR の状態を GitHub に聞き直し、聞けたものだけ記録に入れる。聞けなかったものの理由も返す
/// (1つの PR を聞けなくても、ほかの PR の様子は捨てない)。聞いてから記録するまでを1つずつにする
pub(super) async fn refresh_some(core: &Arc<Core>, id: &str) -> Result<(crate::task::TaskRec, Vec<String>)> {
    use crate::task::PrState;
    let _one = core.refreshing.lock().await;
    let t = open_task(core, id).await?;
    let dir = gh_dir(&t);
    let ask: Vec<(u32, String)> = t
        .prs
        .iter()
        .filter(|p| matches!(p.state, PrState::Open | PrState::Closed))
        .filter_map(|p| p.url.clone().map(|u| (p.n, u)))
        .collect();
    let got = tokio::task::spawn_blocking(move || {
        ask.into_iter().map(|(n, url)| (n, crate::worktree::gh_pr(&dir, &url))).collect::<Vec<_>>()
    })
    .await?;
    let mut errs = Vec::new();
    let mut seen = Vec::new();
    for (n, g) in got {
        match g {
            Ok(g) => seen.push((n, g)),
            Err(e) => errs.push(format!("PR {n}: {e:#}")),
        }
    }
    let id = id.to_string();
    let rec = with_tasks(core, move |t| {
        for (n, g) in seen {
            t.seen(&id, n, g.state, g.head)?;
        }
        t.get(&id).cloned().context("タスクが無い")
    })
    .await?;
    Ok((rec, errs))
}

/// タスクに頼む(出す予定の PR・完了・片付け)
pub(super) async fn task_act(
    core: &Arc<Core>,
    id: &str,
    act: crate::proto::TaskAct,
    from: Option<String>,
) -> Result<crate::task::TaskRec> {
    use crate::proto::TaskAct;
    use crate::session::Role;
    let t = open_task(core, id).await?;
    // 頼めるのは、人・窓口・そのタスクのリード。呼び手は GARENNE_SESSION_ID で見分ける(取り違えを防ぐ印で、
    // 偽りは防がない。ほかの頼みと同じ)
    if let Some(f) = &from {
        let f2 = f.clone();
        let role = with_sessions(core, move |s, _| Ok(s.get(&f2).and_then(|r| r.role))).await?;
        let lead_here = role == Some(Role::Lead) && t.lead.as_deref() == Some(f.as_str());
        if role != Some(Role::Desk) && !lead_here {
            bail!("タスク {id} に頼めるのは、人・窓口・そのタスクのリードだけ");
        }
    }
    let id2 = id.to_string();
    match act {
        TaskAct::Refresh => return refresh_prs(core, id).await,
        TaskAct::Clean => return clean_task(core, id, from, false).await,
        _ => {}
    }
    // GitHub に聞くものは、先に聞いておく(ネットワークに出るものを、鍵の外でする)
    let linked = match &act {
        TaskAct::Link { pr, .. } => {
            let (dir, pr, top) = (gh_dir(&t), pr.clone(), t.repo.clone());
            Some(
                tokio::task::spawn_blocking(move || {
                    let g = crate::worktree::gh_pr(&dir, &pr)?;
                    crate::worktree::check_same_repo(Path::new(&top), &g.url)?;
                    Ok::<_, anyhow::Error>(g)
                })
                .await??,
            )
        }
        // 答えは、GitHub で開き直されていないかを聞き直してから(開き直された PR を取りやめにしないように)。
        // 捨ててよいの答えも、片付けと同じ PR の状態で様子の印を作るよう、聞き直してから
        TaskAct::Answer { .. } => {
            refresh_prs(core, id).await?;
            None
        }
        _ => None,
    };
    // 捨ててよいの答えは、片付けと同じ PR の状態と origin の様子で印を作る(聞き直しと取り直しは、鍵の外で)
    let remotes = match &act {
        TaskAct::Discard => {
            let t = refresh_prs(core, id).await?;
            sync_of(&t).await?.remotes
        }
        _ => false,
    };
    // 片付けと重ならないよう、枠の鍵を持って変える(片付けが確かめたあとに、予定を足されないように)
    let _slots = core.slots.lock().await;
    match act {
        TaskAct::Plan { title } => {
            let title = check_title(&title, "PR の題")?;
            with_tasks(core, move |t| t.plan(&id2, &title)).await
        }
        TaskAct::Link { n, .. } => {
            let g = linked.context("PR を聞いていない")?;
            with_tasks(core, move |t| t.link(&id2, n, &g.url, g.state, g.head)).await
        }
        TaskAct::Drop { n } => with_tasks(core, move |t| t.drop_plan(&id2, n)).await,
        TaskAct::Answer { n, replace_with } => {
            let title = replace_with.map(|r| check_title(&r, "置き換え先の PR の題")).transpose()?;
            with_tasks(core, move |t| t.answer(&id2, n, title.as_deref())).await
        }
        TaskAct::Done => with_tasks(core, move |t| t.done(&id2)).await,
        TaskAct::Discard => {
            let t = open_task(core, id).await?;
            let left = leftovers_of(&t, remotes).await?;
            if left.is_empty() && t.stranded().is_empty() {
                bail!("タスク {id} の枠には、捨てる変更が無い");
            }
            let digest = settle_digest(&t, &left);
            with_tasks(core, move |t| t.discard(&id2, &digest)).await
        }
        TaskAct::FlowStart { .. } | TaskAct::FlowDone { .. } | TaskAct::FlowRetry | TaskAct::FlowStop => {
            let t = flow_act(core, &t, act).await?;
            kick_flow(core, t.id.clone());
            Ok(t)
        }
        TaskAct::Refresh | TaskAct::Clean => unreachable!(),
    }
}

/// タスクの記録を読み直す。あわせて、リードのいないまま開いているタスク(立てる途中で本体が止まったもの)と、
/// 入れ直す候補のリード(枠の中でリードの役のまま止まっていない、タスクを作ったあとに立ったもののうち、いちばん
/// 新しいもの)を返す。候補が動いているかは、本体が立ち上がってから `settle_tasks` で聞く
pub(super) type Stale = Vec<(String, Option<crate::session::SessionRec>, bool)>;

pub(super) fn load_tasks(
    data: &Path,
    sessions: &Arc<Mutex<crate::session::Sessions>>,
) -> Result<(crate::task::Tasks, Stale)> {
    let tasks = crate::task::Tasks::load(data)?;
    let s = sessions.lock().unwrap_or_else(|e| e.into_inner());
    // リードがいない・リードの記録が無い(入れてから立てるまでに本体が止まった、記録が読めない)タスクは、本体が
    // 立ち上がってから、入れ直すか終わりにするかを決める。記録の無いセッションは、タスクから出さない(読めない
    // だけかもしれないので。その ID は、新しいセッションに使い回さない)
    let stale = tasks
        .all()
        .filter(|t| !t.closed && t.lead.as_ref().is_none_or(|l| s.get(l).is_none()))
        .map(|t| {
            let lead = s
                .all()
                .filter(|r| {
                    !r.stopped
                        && r.role == Some(crate::session::Role::Lead)
                        && r.cwd == t.worktree
                        && r.started_ms >= t.created_ms
                })
                .max_by_key(|r| r.started_ms)
                .cloned();
            // 終わりにしてよいのは、PR の予定もワークフローも決定も完了の印も無く、記録のあるセッションがリードのほかにいないもの
            // (枠に手が付いていないかは、本体が立ち上がってから git で確かめる)
            let fresh = t.prs.is_empty()
                && t.flow.is_none()
                && t.decisions.is_empty()
                && !t.done
                && t.sessions.iter().all(|m| t.lead.as_deref() == Some(m.as_str()) || s.get(m).is_none());
            (t.id.clone(), lead, fresh)
        })
        .collect();
    Ok((tasks, stale))
}

/// リードのいない(記録の無い)開いているタスクを直す:候補のリードが動いていれば入れ直す。無い・終わっていれば、
/// 立てる途中で止まったと確かに言えるもの(PR の予定も決定も完了の印も無く、枠に手が付いていない)だけタスクを終わりに
/// し、ほかはリードのいないまま開いておく(聞けないときは、動いているとみなして入れ直す)
pub(super) async fn settle_tasks(core: &Arc<Core>, stale: Stale) {
    for (id, lead, fresh) in stale {
        let live = match &lead {
            Some(r) => !matches!(agent_running(core, r).await, Ok(false)),
            None => false,
        };
        let id2 = id.clone();
        let candidate = lead.filter(|_| live);
        let untouched = if candidate.is_none() && fresh {
            match with_tasks(core, move |t| Ok(t.get(&id2).map(|x| (x.worktree.clone(), x.start.clone())))).await {
                Ok(Some((w, st))) => {
                    tokio::task::spawn_blocking(move || crate::worktree::untouched(Path::new(&w), &st))
                        .await
                        .unwrap_or(false)
                }
                _ => false,
            }
        } else {
            false
        };
        let id2 = id.clone();
        let done = with_tasks(core, move |t| match candidate {
            Some(l) if t.of_session(&l.id).is_none() => t.join(&id2, &l.id, true).map(|_| ()),
            _ if untouched => t.close(&id2, "リードを立てる途中で本体が止まった").map(|_| ()),
            _ => {
                eprintln!("garenne: タスク {id2} のリードが見つからない。リードのいないまま開いておく");
                Ok(())
            }
        })
        .await;
        if let Err(e) = done {
            eprintln!("garenne: タスク {id} を直せない: {e:#}");
        }
    }
}

/// 押さえたタスクの ID を放す(立てられなかったとき)
pub(super) async fn release_task(core: &Arc<Core>, id: &str) -> Result<()> {
    let id = id.to_string();
    with_tasks(core, move |t| {
        t.release(&id);
        Ok(())
    })
    .await
}

/// リードに渡す最初のプロンプト
pub(super) fn lead_prompt(t: &crate::task::TaskRec) -> String {
    let mut p = format!("garenne のタスク {} のリードとして動く。\n\n題: {}\n", t.id, t.title);
    if let Some(b) = &t.body {
        p.push_str(&format!("\n{b}\n"));
    }
    p.push_str(&format!(
        "\n作業場所はこの worktree({})で、ブランチは {}({} から切った)。タスクの記録は `garenne task show {}` で読める。\n",
        t.worktree, t.branch, t.start, t.id
    ));
    p.push_str(
        "\n設計や進め方で決めたこと(人に確かめて決まったことも)は、`garenne decision add <要約> --body <理由>` で記録する。\
         迷ったら、前に決まったことを `garenne decision list --grep <語>` で引く(ほかのタスクの決定も引ける)。\n",
    );
    p.push_str(
        "\n実装を任せるなら、`garenne start claude --role implement <頼むこと>` で立てる。立てたセッションは、\
         このタスクに入る。役はあとから `garenne role <ID> implement` \
         で付け外しできる(このタスクの中のセッションだけ)。任せたセッションには、報告と質問を \
         `garenne notify --up --kind report` で送るよう頼む(このセッションに届く)。このセッションの報告と質問も、\
         `garenne notify --up` で上(親のタスクのリードか窓口)に送る。\n",
    );
    p.push_str(
        "\n出す PR は、計画を決めたら `garenne task pr plan <題>` で1つずつ予定に足し、作ったら \
         `garenne task pr link <予定の番号> <PR の番号か URL>` で結び付ける。PR を出さないタスクなら、終わったら \
         `garenne task done`。\n",
    );
    // 本体が見張るときだけ、本体が片付けると書く(見張らないなら、自分で片付ける)
    if task_poll_interval().is_some() {
        p.push_str(
            "予定の PR がどれもマージされたら(PR を出さないタスクは done のあと)、`garenne task clean` で片付ける\
             (このセッションも止まる)。頼み忘れても、このセッションが待っているときに本体が片付ける。マージされずに\
             閉じた PR や、片付けられない理由は、本体が知らせる。\n",
        );
    } else {
        p.push_str(
            "予定の PR がどれもマージされたら(PR を出さないタスクは done のあと)、`garenne task clean` で片付ける\
             (このセッションも止まる)。閉じた PR の状態は `garenne task refresh` で聞き直せる。\n",
        );
    }
    p
}

/// タスクの中から、リードの役に宛てた知らせの宛て先:`me` が入っている開いているタスクの、動いているリード。
/// リードが動いていなければ窓口。タスクに入っていない・`me` がリード自身なら None(役で探す)
pub(super) async fn task_lead_of(core: &Arc<Core>, me: &str) -> Result<Option<String>> {
    let me2 = me.to_string();
    let task = with_tasks(core, move |t| Ok(t.of_session(&me2).cloned())).await?;
    // リード自身なら引かない(自分に送らないように。親のタスクのリードへは `--up`)
    let Some(task) = task.filter(|t| t.lead.as_deref() != Some(me)) else { return Ok(None) };
    // リードが動いていなければ窓口に(ほかのタスクのリードに届かないように)
    match contact_lead(core, &task).await {
        Some(l) => Ok(Some(l)),
        None => holder_of(core, crate::session::Role::Desk)
            .await
            .map(Some)
            .with_context(|| format!("タスク {} のリードが動いておらず、窓口も無い", task.id)),
    }
}

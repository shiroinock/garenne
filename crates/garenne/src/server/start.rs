//! セッションを立てる。

use super::*;

/// セッションを立てる(`Op::Start`)
pub(super) async fn start(core: &Arc<Core>, op: Op, from: Option<String>, exe: PathBuf) -> Result<Response> {
    use crate::session::{self, Launch, SessionRec};
    use garenne_pty::proto::Op as PtyOp;
    let Op::Start { agent, model, effort, tier, why, choices, prompt, cwd, env, cols, rows, role, no_role, for_task } =
        op
    else {
        unreachable!()
    };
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
    access::start(from.as_deref(), role)?;
    // 役を指さずに人が立てたもので、動いている窓口がまだ無ければ、窓口にする。動いていないと確かめた窓口を
    // 覚えておき、付けるときに、それ以外の窓口が増えていないかを確かめ直す(同時に立てたものが奪い合わないように)
    let mut dead_desks = std::collections::BTreeSet::new();
    let auto_desk = role.is_none() && !no_role && from.is_none();
    let role = if auto_desk {
        let desks: Vec<SessionRec> =
            with_sessions(core, |s, _| Ok(s.all().filter(|r| r.role == Some(session::Role::Desk)).cloned().collect()))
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
    // 役(自動で窓口になるときも)が決まってから、枠を見て選び直す
    let first = (agent, model, effort, why.unwrap_or(crate::pick::Why::Other));
    let ((agent, model, effort, why), rooms) = by_room(core, first, role, &choices).await?;
    for v in [&model, &effort].into_iter().flatten() {
        if !crate::adapter::usable_value(v) {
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
    check_auth(core, agent, &env, &cwd, &from).await?;
    let trust = if agent == session::Agent::Codex { check_trust(core, &env, &cwd, &from).await? } else { None };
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
            let who = caller(core, &from).await?;
            let at = PathBuf::from(&cwd);
            let lead_task = with_tasks(core, move |t| {
                // 作業するフォルダのタスクに入れる。どちらのタスクのフォルダでもなければ、頼んだフォルダで決める
                let task = who.at(at.clone()).led_task(t).or_else(|_| who.led_task(t))?;
                Ok(task.map(|t| t.id.clone()))
            })
            .await?;
            match &lead_task {
                Some(t) => env.insert(crate::task::TASK_ENV.into(), t.clone()),
                None => env.remove(crate::task::TASK_ENV),
            };
            lead_task
        }
    };
    if join.is_some() && for_task.is_none() {
        access::start_in_task(role)?;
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
            let as_lead = for_task.is_some();
            let who = caller(core, &from).await?;
            let joined = with_tasks(core, move |t| {
                if as_lead {
                    return t.join(&t2, &id2, true);
                }
                if !t.get(&t2).is_some_and(|x| !x.closed && who.leads(x)) {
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
    // 窓口には、任せる範囲の表を渡す(リードには、タスクの頼みに入れてある)
    let rules = match role {
        Some(session::Role::Desk) => {
            Some(format!("{}\n{}", scope_text(core).await?, crate::duties::long(&crate::duties::DESK)))
        }
        _ => None,
    };
    let l = Launch {
        rules: rules.as_deref(),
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
        let mut env = session::env(&env, &id, &exe, &bin, &core.sock, &core.data_dir);
        if agent == session::Agent::Claude {
            crate::claude_tmp::give(&mut env, &id);
        }
        garenne_pty::client::ensure_server_with(&pty_sock, &pty_bin).await?;
        pty_request(
            core,
            &pty_sock,
            PtyOp::Spawn { cmd, cwd: Some(cwd.clone()), env: Some(env), cols, rows, status_token: Some(token.clone()) },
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
    let pick = crate::pick::Pick { model, effort, tier, why, rooms };
    // 頼んだほうが見せた先頭と違うものになったときだけ、知らせる
    let hint =
        matches!(pick.why, crate::pick::Why::Room { .. }).then(|| format!("枠を見て、{} にした", pick.text(agent)));
    let hint = super::tickets::both(hint, trust);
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
        talks: Default::default(),
        last_role: None,
        relaunchable: false,
        read_only,
        pick: Some(pick),
        stage: Some(session::Stage::Spawned),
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
    Ok(Response { ok: true, session: Some(id), role, unassigned, hint, ..Default::default() })
}

type First = (crate::session::Agent, Option<String>, Option<String>, crate::pick::Why);

/// 候補の並び `choices` があれば、週の枠を見て選び直す。返すのは、立てるものと、見た枠
async fn by_room(
    core: &Arc<Core>,
    first: First,
    role: Option<crate::session::Role>,
    choices: &[crate::profile::Assignment],
) -> Result<(First, Vec<crate::split::Room>)> {
    use crate::pick::Why;
    use crate::session::Role;
    // レビューの役は Claude Code でしか立てられない。リードと窓口は、まだ枠で替えない(試すのは、別に決めてから)
    if matches!(role, Some(Role::Review | Role::Lead | Role::Desk)) {
        return Ok((first, Vec::new()));
    }
    // 先頭のまま決まったものだけ(役に合わせて選んだものと、名指しは、替えない)
    let Why::First { profile } = &first.3 else { return Ok((first, Vec::new())) };
    if choices.first().is_none_or(|a| a.agent != first.0 || Some(&a.model) != first.1.as_ref()) {
        return Ok((first, Vec::new()));
    }
    let c = crate::split::choose(choices, looks(core).await);
    if !c.moved {
        return Ok((first, c.rooms));
    }
    let why = Why::Room { profile: profile.clone() };
    Ok(((c.to.agent, Some(c.to.model.clone()), c.to.effort.clone(), why), c.rooms))
}

/// 立てる前に、認証がサブスクリプションかを確かめる。違えば窓口に理由を知らせて断る。ID を決める前・タスクに入れる前に
/// する(CLI の答えを待つあいだ、枠の鍵を持たないように)
async fn check_auth(
    core: &Arc<Core>,
    agent: crate::session::Agent,
    env: &std::collections::BTreeMap<String, String>,
    cwd: &str,
    from: &Option<String>,
) -> Result<()> {
    let (env, dir) = (crate::session::clean_env(env), PathBuf::from(cwd));
    let auth = tokio::task::spawn_blocking(move || crate::auth::check(agent, &env, &dir)).await?;
    let Some(why) = auth.refusal(agent) else { return Ok(()) };
    let why = format!("{} を立てなかった。{why}", agent.name());
    // 頼んだのが窓口なら、エラーで分かる
    if let Ok(desk) = holder_of(core, crate::session::Role::Desk).await
        && from.as_ref() != Some(&desk)
    {
        let who = from.as_deref().unwrap_or("人");
        let body = format!("{why}\n(頼んだのは {who}、作業フォルダは {cwd})");
        if let Err(e) = core_notify(core, desk, crate::proto::Kind::Info, body).await {
            eprintln!("garenne: 立てなかったことを窓口に知らせられない: {e:#}");
        }
    }
    bail!("{why}")
}

/// Codex が、作業フォルダを信用するかの確かめで止まるなら、立てる前に人に聞く(エージェントが立てたものは、だれもその画面を
/// 見ていないので)。人が立てたものは止めず、そうなることだけを返す。信用するのは人で、本体は Codex の設定を書き換えない
pub(super) async fn check_trust(
    core: &Arc<Core>,
    env: &std::collections::BTreeMap<String, String>,
    cwd: &str,
    from: &Option<String>,
) -> Result<Option<String>> {
    let home = crate::session::codex_home(env.get("CODEX_HOME").cloned(), env.get("HOME").cloned());
    let Some(home) = home.map(PathBuf::from) else { return Ok(None) };
    let dir = PathBuf::from(cwd);
    let folder = tokio::task::spawn_blocking(move || {
        // 元のリポジトリは、共有の git の置き場所(.git)の親。git の中でなければ無い
        let common = crate::worktree::git(&dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok();
        let common = common.map(PathBuf::from).filter(|c| c.file_name().is_some_and(|n| n == ".git"));
        crate::codex::untrusted(&home, &dir, common.as_deref().and_then(Path::parent))
    })
    .await?;
    let Some(folder) = folder.map(|f| f.display().to_string()) else { return Ok(None) };
    if from.is_none() {
        return Ok(Some(format!(
            "Codex が {folder} を信用するかを聞いて止まるので、立てた画面を開いて答える(それまで始まらない)"
        )));
    }
    let question = format!("Codex に、{folder} の中で作業させてよいですか?");
    let same = question.clone();
    let last = with_questions(core, move |q| Ok(q.last_asked(&same).cloned())).await?;
    let ask = match last {
        // 人が、出た画面に自分で答えると言った
        Some(q) if q.answer.as_ref().is_some_and(|a| a.choice == "2") => return Ok(None),
        Some(q) if q.open() => q.id,
        _ => {
            let background = format!(
                "Codex は、初めてのフォルダでは「このフォルダを信用しますか」という画面で止まります。いま始めても、その画面を見ている\
                 人がいないので、Codex に頼もうとした仕事は、まだ始めていません。\n\n\
                 信用すると、次からは聞かれずに始まり、Codex はそのフォルダに置いてある Codex 用の設定も読んで、それに従います。\
                 知らない人が書いたコードのフォルダなら、信用しないでください。\n\n\
                 信用するときは、ターミナルで `codex -C '{folder}'` を流し、出た画面で信用するほうを選んで Codex を閉じてから、\
                 1つめを選んでください。garenne が代わりに信用することはありません。\n\n\
                 答えるまで、この仕事は始まりません。ほかの仕事は進みます。"
            );
            let op = Op::Ask {
                question,
                background: Some(background),
                blocks: Some("Codex に頼もうとした仕事".into()),
                choices: vec![
                    "信用した。始めてよい".into(),
                    "そのまま始めてよい(出た画面には、自分で答える)".into(),
                    "Codex では始めない".into(),
                ],
                ticket: None,
            };
            let res = super::questions::question_op(core, op, from.clone()).await?;
            res.asks.and_then(|v| v.into_iter().next()).context("聞いたことが返らなかった")?.id
        }
    };
    bail!(
        "codex を立てなかった。{folder} を、Codex がまだ信用していない(立てると、人が答えるまで確かめの画面で止まる)。\
         人に聞いた({ask})。答えが届いたら、もう一度立てる"
    )
}

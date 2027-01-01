//! セッションを立てる。

use super::relaunch::Place;
use super::*;

/// 作業環境を指して、セッションを立てる(`Op::StartIn`)
pub(super) async fn start_in(core: &Arc<Core>, op: Op, from: Option<String>, exe: PathBuf) -> Result<Response> {
    let Op::StartIn { environment, env_partial, agent, model, effort, prompt, cwd, mut env, cols, rows, role, no_role } =
        op
    else {
        unreachable!()
    };
    if env_partial {
        for (k, v) in std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))) {
            env.entry(k).or_insert(v);
        }
        // シェルのペインのラッパーの場所は、それを指す変数が届かないと外せないので、ここで外す(ラッパーを通ると、ID が消える)
        let wrap = core.data_dir.join("wrap");
        if let Some(path) = env.get_mut("PATH") {
            *path = path.split(':').filter(|p| !Path::new(p).starts_with(&wrap)).collect::<Vec<_>>().join(":");
        }
    }
    let all = tokio::task::spawn_blocking(crate::environment::load).await??;
    let environment = all.get(&environment)?.clone();
    // この環境に渡せない頼みは、何も始めずに断る
    environment.command(model.as_deref(), effort.as_deref(), None)?;
    let op = Op::Start {
        agent: environment.agent(agent)?,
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
        environment: Some(environment),
    };
    start(core, op, from, exe).await
}

/// セッションを立てる(`Op::Start`)
pub(super) async fn start(core: &Arc<Core>, op: Op, from: Option<String>, exe: PathBuf) -> Result<Response> {
    use crate::session::{self, SessionRec};
    use garenne_pty::proto::Op as PtyOp;
    let Op::Start {
        agent,
        model,
        effort,
        tier,
        why,
        choices,
        prompt,
        cwd,
        env,
        cols,
        rows,
        role,
        no_role,
        for_task,
        environment,
    } = op
    else {
        unreachable!()
    };
    // garenne とつながるか(つながらない環境では、通知もロールも使えない)
    let connected = environment.as_ref().is_none_or(|e| e.connected());
    if let Some(e) = environment.as_ref().filter(|_| !connected && role.is_some()) {
        bail!("作業環境 {} のセッションは、garenne とつながっていないので、ロールを付けられない", e.name);
    }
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
    let auto_desk = role.is_none() && !no_role && from.is_none() && connected;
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
    // ロール(自動でメインエージェントになるときも)が決まってから、モデルを指していなければ設定のものにし、枠を見て選び直す
    let first = (agent, model, effort, why.unwrap_or(crate::pick::Why::Other));
    let first = by_role(first, role, &env)?;
    let ((agent, model, effort, why), rooms) = by_room(core, first.clone(), role, &choices).await?;
    let mut trust = None;
    // この Mac のフォルダで作業しないなら、信用するかは聞かれない
    if agent == session::Agent::Codex && connected {
        trust = Some(look_trust(&env, &cwd).await?);
    }
    // 枠を見て Codex に替えたのに、信用していないフォルダなら、頼まれたほうで立てる
    let back = first.0 != agent && trust.as_ref().is_some_and(|t| t.asks.is_some());
    let (agent, model, effort, why) = if back { first } else { (agent, model, effort, why) };
    if back {
        trust = None;
    }
    for v in [&model, &effort].into_iter().flatten() {
        if !crate::adapter::usable_value(v) {
            bail!("モデルや effort に使えない: {v:?}");
        }
    }
    // 系列の名前なら、いまのモデルにする(読めなければ始めない)
    let sent = sent_model(agent, model.as_deref(), &env)?;
    // 設定にも無いまま、CLI の既定で始まるなら、そう言う。どのモデルになるかは、CLI の設定の優先順位をまねて当てずに、hook で
    // 届いたものを出す
    let by_default = (model.is_none() && crate::profile::STARTS.iter().any(|r| Some(*r) == role)).then(|| {
        format!(
            "モデルを指していないので、{} の既定のモデルで始める(どのモデルになったかは、CLI の hook から届けば、⌘P の行の説明に出る)。決めておくなら、profiles.toml の [profile.<名前>.start] に {} を書く",
            agent.name(),
            role.map_or("", session::Role::name)
        )
    });
    // Codex のキューは CODEX_HOME ごとにあり、声かけは本体の環境で積むので、違う所では立てない
    if agent == session::Agent::Codex && connected {
        // 既定(`$HOME/.codex`)も含めて、実際に使う場所で比べる
        let home = session::codex_home;
        let mine = home(std::env::var("CODEX_HOME").ok(), std::env::var("HOME").ok());
        let theirs = home(env.get("CODEX_HOME").cloned(), env.get("HOME").cloned());
        if mine != theirs {
            bail!(
                "CODEX_HOME が本体({mine:?})と違う({theirs:?})。リマインドが届かないので立てない。本体を同じ環境で立て直す"
            );
        }
    }
    // 呼んだ人の PWD は、呼んだ人のフォルダを指しているので、作業フォルダに合わせる(PWD を読む道具が、
    // 違う所で動かないように)
    let mut env = env;
    env.insert("PWD".into(), cwd.clone());
    env.remove("OLDPWD");
    check_auth(core, agent, &env, &cwd, &from).await?;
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
    let trust = match trust {
        // 立てるために作ったばかりのタスクには、質問を結び付けない(断ると、終わりにするので)
        Some(t) => check_trust(core, t, &from, join.clone().filter(|_| for_task.is_none())).await?,
        None => None,
    };
    let pty_bin = session::find_pty(&exe).context("PTY の持ち手(garenne-pty)が見つからない")?;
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
                    bail!("呼び手が、もうタスク {t2} のタスクリードでない");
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
    let handed = match connected {
        true => super::adopt::hand(core, agent, role).await,
        false => Default::default(),
    };
    let who = Who {
        id: &id,
        agent,
        role,
        cwd: &cwd,
        model: sent.as_deref().or(model.as_deref()),
        effort: effort.as_deref(),
        prompt: prompt.as_deref(),
        resume: None,
        read_only,
        environment: environment.as_ref(),
    };
    let spawned = async {
        let ready = ready(core, who, Place { env, cols, rows }, &handed, &exe, &pty_bin).await?;
        pty_request(core, &ready.sock, ready.spawn).await.context("持ち手が立てられなかった")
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
    let pick = crate::pick::Pick { model, sent, ran: None, effort, tier, why, rooms };
    // 頼んだほうが見せた先頭と違うものになったときだけ、知らせる
    let hint =
        matches!(pick.why, crate::pick::Why::Room { .. }).then(|| format!("枠を見て、{} にした", pick.text(agent)));
    let hint = super::tickets::both(super::tickets::both(hint, by_default), trust);
    let hint = super::tickets::both(hint, handed.note());
    let rec = SessionRec {
        read_only,
        skills: handed.version,
        pick: Some(pick),
        // つながらないものは、始まったことが届かないので、付けない
        stage: connected.then_some(session::Stage::Spawned),
        environment: environment.as_ref().map(|e| e.mark()),
        ..SessionRec::new(id.clone(), agent, pty.clone(), pty_sock_s.clone(), cwd)
    };
    // タスクのリードとして立てるものは、記録するのと同じ鍵の中でリードの役を付ける(立ち上がってすぐのリードが
    // 立てたセッションが、役の付く前に頼んで、タスクの外になってしまわないように)
    let lead_now = for_task.is_some() && role == Some(session::Role::Lead);
    let id_for_role = id.clone();
    if let Err(e) = with_sessions(core, move |s, _| {
        s.started(rec)?;
        // 付けられなくても、記録は残す(このあと、ふつうの道で付け直す)
        if lead_now && let Err(e) = s.set_role(&id_for_role, Some(session::Role::Lead)) {
            eprintln!("garenne: タスクリード {id_for_role} に、記録と一緒に役を付けられない: {e:#}");
        }
        Ok(())
    })
    .await
    {
        // 記録できないセッションは、誰も片付けられないので止める
        let _ = pty_request(core, &pty_sock, PtyOp::Kill { id: pty }).await;
        leave(id.clone()).await;
        return Err(e.context(match connected {
            true => "立てたセッションを記録できないので止めた",
            // 止められるのは、この Mac の画面だけ
            false => "立てたセッションを記録できないので、画面を閉じた。頼んだ作業は、向こうで続いているかもしれない。重ねて頼む前に確かめる",
        }));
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

/// 起動するもの(PTY ホストへの頼み)
pub(super) struct Ready {
    pub spawn: garenne_pty::proto::Op,
    pub sock: PathBuf,
    /// 渡す skill のバージョン
    pub skills: Option<String>,
}

/// 起動するセッション
pub(super) struct Who<'a> {
    pub id: &'a str,
    pub agent: crate::session::Agent,
    pub role: Option<crate::session::Role>,
    pub cwd: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub prompt: Option<&'a str>,
    /// 続きから始める会話
    pub resume: Option<&'a str>,
    pub read_only: bool,
    /// 指した作業環境
    pub environment: Option<&'a crate::environment::Environment>,
}

/// 起動するコマンドと環境を作り、PTY ホスト `pty_bin` が動いているようにする(新しく始めるときも、続きから始めるときも)
pub(super) async fn ready(
    core: &Arc<Core>,
    who: Who<'_>,
    at: Place,
    handed: &crate::skills::Handed,
    exe: &Path,
    pty_bin: &Path,
) -> Result<Ready> {
    use crate::session;
    let (sock, token) = (garenne_pty::socket_path(), session::status_token()?);
    // メインエージェントには、任せる範囲の表を渡す(タスクリードには、タスクの頼みに入れてある)
    let rules = match who.role {
        Some(session::Role::Desk) => {
            Some(format!("{}\n{}", scope_text(core).await?, crate::duties::long(&crate::duties::DESK)))
        }
        _ => None,
    };
    let there = match who.environment {
        Some(e) => e.command(who.model, who.effort, who.prompt)?,
        None => None,
    };
    let cmd = match there {
        Some(cmd) => cmd,
        None => session::argv(&session::Launch {
            id: who.id,
            agent: who.agent,
            model: who.model,
            effort: who.effort,
            prompt: who.prompt,
            resume: who.resume,
            rules: rules.as_deref(),
            exe,
            claude_mod: session::find_claude_mod(exe).as_deref(),
            skills: &handed.args,
            status: Some((sock.to_str().context("PTY ホストのソケットの場所が UTF-8 でない")?, &token)),
            read_only: who.read_only,
        })?,
    };
    let bin = session::garenne_bin_dir(&core.data_dir, exe)?;
    let mut env = session::env(&at.env, who.id, exe, &bin, &core.sock, &core.data_dir);
    if who.agent == session::Agent::Claude {
        crate::claude_tmp::give(&mut env, who.id);
    }
    garenne_pty::client::ensure_server_with(&sock, pty_bin).await?;
    let spawn = garenne_pty::proto::Op::Spawn {
        cmd,
        cwd: Some(who.cwd.into()),
        env: Some(env),
        cols: at.cols,
        rows: at.rows,
        status_token: Some(token),
    };
    Ok(Ready { spawn, sock, skills: handed.version.clone() })
}

type First = (crate::session::Agent, Option<String>, Option<String>, crate::pick::Why);

/// メインエージェントかタスクリードを、モデルを指さずに始めるなら、既定のプロファイルの `start` に書いたものにする。設定が壊れて
/// いれば断る(違うモデルで黙って始めない)。設定は、呼んだ人の環境 `env` で探す(`--tier` と `profile show` と同じものを見るように)
fn by_role(
    first: First,
    role: Option<crate::session::Role>,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<First> {
    let (agent, None, effort, asked) = &first else { return Ok(first) };
    let Some(role) = role.filter(|r| crate::profile::STARTS.contains(r)) else { return Ok(first) };
    let what = || format!("{} を始めるときのモデルを、設定から決められない(--model で指せば始められる)", role.name());
    let Some(all) = crate::profile::load_as(env).with_context(what)? else { return Ok(first) };
    let (name, p) = all.pick(None)?;
    let Some(a) = p.starting(role, *agent) else { return Ok(first) };
    let why = crate::pick::Why::Start { profile: name.into(), named: asked.named() };
    Ok((*agent, Some(a.model.clone()), effort.clone().or(a.effort.clone()), why))
}

/// 系列の名前を、いまのモデルの ID にする(そのまま渡すものは None)。`env` は、始めるエージェントの環境
fn sent_model(
    agent: crate::session::Agent,
    model: Option<&str>,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<Option<String>> {
    let Some(m) = model else { return Ok(None) };
    crate::models::resolve(agent, m, &|k| env.get(k).cloned())
}

/// タスクリードを始められないと、worktree を作る前に分かるように、モデルだけを先に決めてみる
pub(super) fn check_lead_model(
    agent: crate::session::Agent,
    model: &Option<String>,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<()> {
    let first = (agent, model.clone(), None, crate::pick::Why::Other);
    let (_, model, ..) = by_role(first, Some(crate::session::Role::Lead), env)?;
    sent_model(agent, model.as_deref(), env).map(drop)
}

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
pub(super) async fn check_auth(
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
            eprintln!("garenne: 立てなかったことをメインエージェントに知らせられない: {e:#}");
        }
    }
    bail!("{why}")
}

/// Codex が見る、信用しているかのフォルダと、まだ信用していないならどれを聞かれるか
pub(super) struct Trust {
    dirs: Vec<String>,
    asks: Option<String>,
    /// 人が信用するときに流すコマンドの頭。Codex の設定の場所が既定と違えば、それも付ける(違う設定に書かれないように)
    codex: String,
}

/// フォルダ `cwd` で Codex を立てると、信用するかの確かめで止まるかを見る。git の外では聞かれない
pub(super) async fn look_trust(env: &std::collections::BTreeMap<String, String>, cwd: &str) -> Result<Trust> {
    let home = crate::session::codex_home(env.get("CODEX_HOME").cloned(), env.get("HOME").cloned());
    let dir = PathBuf::from(cwd);
    let codex = match env.get("CODEX_HOME").filter(|v| !v.is_empty()) {
        Some(h) => format!("CODEX_HOME={} codex", crate::wrap::sh_quote(h)),
        None => "codex".to_string(),
    };
    let none = Trust { dirs: Vec::new(), asks: None, codex: codex.clone() };
    let look = move || -> Option<Trust> {
        let home = PathBuf::from(home?);
        let git = |at: &Path, what: &str| {
            crate::worktree::git(at, &["rev-parse", "--path-format=absolute", what]).ok().map(PathBuf::from)
        };
        let (top, common) = (git(&dir, "--show-toplevel")?, git(&dir, "--git-common-dir")?);
        // 元のリポジトリは、共有の git の置き場所の親(親の .git が、そこを指しているとき。名前は .git と限らない)
        let real = |p: &Path| std::fs::canonicalize(p).ok();
        let up = common.parent().filter(|p| git(p, "--git-common-dir").is_some_and(|c| real(&c) == real(&common)));
        let root = up.unwrap_or(&top);
        let dirs = [dir.as_path(), &top, root];
        let asks = crate::codex::untrusted(&home, &dirs).map(|d| d.display().to_string());
        Some(Trust { dirs: dirs.iter().map(|d| d.display().to_string()).collect(), asks, codex })
    };
    Ok(tokio::task::spawn_blocking(look).await?.unwrap_or(none))
}

/// 信用の質問で選べること(これと同じものを選べる質問だけを、信用の質問とみなす)
const TRUST_CHOICES: [&str; 2] = ["信用した。始めてよい", "Codex では始めない"];

fn trust_question(folder: &str) -> String {
    format!("Codex に、{folder} の中で作業させてよいですか?")
}

/// Codex が信用するかの確かめで止まるなら、立てる前に人に聞いて断る(エージェントが立てたものは、だれもその画面を見ていない
/// ので)。人が立てたものは止めず、そうなることだけを返す。信用するのは人で、本体は Codex の設定を書き換えない。`task` は、
/// 質問を結び付けるタスクの ID
pub(super) async fn check_trust(
    core: &Arc<Core>,
    t: Trust,
    from: &Option<String>,
    task: Option<String>,
) -> Result<Option<String>> {
    let Some(me) = from.clone() else {
        return Ok(t.asks.map(|f| {
            format!("Codex が {f} を信用するかを聞いて止まるので、立てた画面を開いて答える(それまで始まらない)")
        }));
    };
    let Some(folder) = t.asks else {
        // もう信用しているなら、前に聞いたものは要らない
        return with_questions(core, move |q| {
            for d in &t.dirs {
                if let Some(id) = q.last_asked(&me, &trust_question(d)).filter(|q| q.open()).map(|q| q.id.clone()) {
                    q.withdraw(&id, &me)?;
                }
            }
            Ok(None)
        })
        .await;
    };
    let task = match task {
        Some(id) => with_tasks(core, move |t| Ok(t.get(&id).map(|r| (r.id.clone(), r.title.clone())))).await?,
        None => None,
    };
    let (question, command) = (trust_question(&folder), format!("{} -C {}", t.codex, crate::wrap::sh_quote(&folder)));
    let q = with_questions(core, move |q| {
        // 答えをもらったものと、答えを待っているものは、聞き直さない(人やほかのものが取り下げたものは、聞き直す)
        let mine = |q: &&crate::question::Question| q.choices.iter().map(|c| c.label.as_str()).take(2).eq(TRUST_CHOICES);
        let old = q.last_asked(&me, &question).filter(mine);
        // 選ばずに文だけで答えたもの(聞き返した、など)は、許したのでも断ったのでもない。その言葉を添えて、聞き直す
        let words = old.and_then(|q| q.answer.as_ref()).filter(|a| a.choice == crate::ask::OTHER);
        if let Some(old) = old.filter(|q| words.is_none() && (q.answer.is_some() || q.open())) {
            return Ok(old.clone());
        }
        let words = words.map(|a| a.said.as_ref().or(a.text.as_ref()).unwrap_or(&a.label));
        let again = words.map(|w| format!("前に聞いたときの、あなたの答え:「{w}」\n\n")).unwrap_or_default();
        let background = format!(
            "{again}Codex は、初めてのフォルダでは「このフォルダを信用しますか」という画面で止まります。いま始めても、その画面を見ている\
             人がいないので、Codex に頼もうとした仕事は、まだ始めていません。\n\n\
             信用すると、次からは聞かれずに始まり、Codex はそのフォルダに置いてある Codex 用の設定も読んで、それに従います。\
             知らない人が書いたコードのフォルダなら、信用しないでください。\n\n\
             信用するときは、ターミナルで `{command}` を流し、出た画面で信用するほうを選んで Codex を閉じてから、\
             「信用した」を選んでください。garenne が代わりに信用することはありません。\n\n\
             答えるまで、この仕事は始まりません。ほかの仕事は進みます。"
        );
        let choices = TRUST_CHOICES.map(String::from);
        let effects = [
            "Codex に頼もうとした仕事を、始められるようになる。Codex は、そのフォルダの Codex 用の設定にも従う",
            "Codex に頼もうとした仕事は、始まらない",
        ]
        .map(String::from);
        let blocks = Some("Codex に頼もうとした仕事".into());
        q.add(&me, task, None, &question, (Some(background), None), blocks, &choices, &effects, None)
    })
    .await?;
    match &q.answer {
        None => bail!(
            "codex を立てなかった。{folder} を、Codex がまだ信用していない(立てると、人が答えるまで確かめの画面で止まる)。\
             人に聞いた({})。答えが届いたら、読んでから決める:始めてよいという答えか、聞き返されて説明し終えたときだけ、もう一度立てる。\
             文で断られたなら、立てない(立てると、また人に聞くことになる)",
            q.id
        ),
        // 人の言葉を信じて立てる(設定は、本体の読まない所にもありうる)
        Some(a) if a.choice == "1" => Ok(Some(format!(
            "人は {folder} を信用したと答えたが、Codex の設定では見つからない。始まらなければ、確かめの画面で止まっている"
        ))),
        Some(a) => bail!(
            "codex を立てなかった。{folder} で Codex を使うことへの人の答え({}):{}",
            q.id,
            a.text.as_deref().unwrap_or(&a.label)
        ),
    }
}

#[cfg(test)]
mod tests {
    use crate::wrap::sh_quote;

    #[test]
    fn a_folder_name_stays_one_shell_word() {
        for name in ["/a/b", "/team's repo", "/x'; touch y; '", "/$(id) `id`"] {
            let out = std::process::Command::new("sh").arg("-c").arg(format!("printf %s {}", sh_quote(name))).output();
            assert_eq!(String::from_utf8(out.unwrap().stdout).unwrap(), name);
        }
    }
}

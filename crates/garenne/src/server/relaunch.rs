//! 動いているセッションを、同じ ID・同じ会話・同じロールのまま起動し直す(人の頼み。1回に1つ)。
//!
//! 「止める」と「同じ ID で始める([`again`])」に分ける。続きから始めるコマンドは、引数の並びと作業フォルダで持ち、シェルの文字列には
//! しない(Program Resume Protocol 0.6 の決まり)。その引数は、エージェントごとの `agents/<エージェント>.toml` にだけ書く。

use super::*;
use crate::session::{self, Role, SessionRec};
use std::collections::BTreeMap;

/// 起動し直したものが動き始めたかを見る長さ。
/// 時間で決めるわけ:始まったことが届かないまま待ち続けると、画面のボタンが戻らない。過ぎても失敗とはせず、分からないと伝える
const BEGIN: Duration = Duration::from_secs(20);

/// 起動するときに要る、頼んだ人の環境とターミナルの大きさ
pub(super) struct Place {
    pub env: BTreeMap<String, String>,
    pub cols: u16,
    pub rows: u16,
}

/// 起動し直している印。同じセッションを、2つ同時に起動し直さない
struct Hold<'a>(&'a Core, String);

impl<'a> Hold<'a> {
    fn new(core: &'a Core, id: &str) -> Result<Self> {
        if !core.again.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string()) {
            bail!("もう起動し直している: {id}");
        }
        core.touch();
        Ok(Hold(core, id.to_string()))
    }
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        self.0.again.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1);
        self.0.touch();
    }
}

pub(super) async fn relaunch_session(
    core: &Arc<Core>,
    id: String,
    mut at: Place,
    from: Option<String>,
    exe: PathBuf,
) -> Result<Response> {
    access::relaunch(from.as_deref())?;
    let _one = Hold::new(core, &id)?;
    let rec = with_sessions(core, {
        let id = id.clone();
        move |s, _| s.get(&id).cloned().with_context(|| format!("サーバーが知らないセッション: {id}"))
    })
    .await?;
    // 止める前に、始められることを全部確かめる
    let conv = resumable(&rec)?;
    if !agent_running(core, &rec).await? {
        bail!("動いていないので、起動し直せない: {id}");
    }
    if !idle(core, &rec).await {
        bail!(
            "{id} の手が空いていると確かめられない(作業中か、答えを待っているか、サブエージェントが動いている)。終わってから頼み直す"
        );
    }
    if let Some(t) = hand(core, rec.agent, rec.role).await.trouble {
        bail!("{t}");
    }
    if rec.pane {
        return ask_wrapper(core, &rec, rec.role).await;
    }
    at.env.insert("PWD".into(), rec.cwd.clone());
    at.env.remove("OLDPWD");
    super::start::check_auth(core, rec.agent, &at.env, &rec.cwd, &from).await?;
    stop(core, id.clone()).await?;
    // 前のプロセスと、それが残したものが終わるのを待つ(同じ会話を、2つのプロセスが同時に書かないように)
    leftover::after_stop(core, vec![id.clone()]).await;
    let by_hand = || {
        let argv =
            [rec.agent.name().to_string()].into_iter().chain(crate::adapter::Adapter::of(rec.agent).resume_args(&conv));
        format!(
            "{id} を止めたが、起動し直せなかった。会話は残っている。ターミナルのペインで {} に移り、`{}` を実行すると続けられる",
            rec.cwd,
            argv.collect::<Vec<_>>().join(" ")
        )
    };
    again(core, &rec, &conv, at, exe).await.with_context(by_hand)
}

/// 続きから始められるか。始められるなら、会話の ID
fn resumable(rec: &SessionRec) -> Result<String> {
    let id = &rec.id;
    if crate::adapter::Adapter::of(rec.agent).resume_args("x").is_empty() {
        bail!("{} は、まだ起動し直せない: {id}", rec.agent.name());
    }
    let conv = rec.conversation.clone().filter(|c| valid_conversation(c));
    let conv = conv.with_context(|| format!("{id} の会話の ID が届いていないので、起動し直せない"))?;
    if !Path::new(&rec.cwd).is_dir() {
        bail!("{id} の作業フォルダが無いので、起動し直せない: {}", rec.cwd);
    }
    Ok(conv)
}

/// 手が空いているか(分からなければ、空いていないとみなす)
async fn idle(core: &Core, rec: &SessionRec) -> bool {
    let busy = !core.subagents.lock().unwrap_or_else(|e| e.into_inner()).of(&rec.id).is_empty();
    let list = ask_pty(&rec.pty_sock).await;
    let state = list.and_then(|l| l.into_iter().find(|i| i.id == rec.pty)).and_then(|i| i.status);
    !busy && state.is_some_and(|s| s.state == "idle")
}

/// 止まったセッション `was`(止める前の記録)を、同じ ID・同じ会話・同じロールで始める。失敗しても繰り返さない
pub(super) async fn again(core: &Arc<Core>, was: &SessionRec, conv: &str, at: Place, exe: PathBuf) -> Result<Response> {
    use garenne_pty::proto::Op as PtyOp;
    let id = was.id.clone();
    if agent_running(core, &SessionRec { stopped: false, ..was.clone() }).await? {
        bail!("前のプロセスが、まだ終わらない");
    }
    let (sid, started) = (id.clone(), was.started_ms);
    let mine =
        with_sessions(core, move |s, _| Ok(s.get(&sid).is_some_and(|r| r.started_ms == started) && s.reserve(&sid)));
    if !mine.await? {
        bail!("ほかの所で、もう始まっている");
    }
    let sock = garenne_pty::socket_path();
    let begun = async {
        let sock_s = sock.to_str().context("PTY ホストのソケットの場所が UTF-8 でない")?.to_string();
        let token = session::status_token()?;
        let handed = hand(core, was.agent, was.role).await;
        let rules = match was.role {
            Some(Role::Desk) => {
                Some(format!("{}\n{}", scope_text(core).await?, crate::duties::long(&crate::duties::DESK)))
            }
            _ => None,
        };
        let pick = was.pick.as_ref();
        let claude_mod = session::find_claude_mod(&exe);
        let cmd = session::argv(&session::Launch {
            id: &id,
            agent: was.agent,
            model: pick.and_then(|p| p.model.as_deref()),
            effort: pick.and_then(|p| p.effort.as_deref()),
            prompt: None,
            resume: Some(conv),
            rules: rules.as_deref(),
            exe: &exe,
            claude_mod: claude_mod.as_deref(),
            skills: &handed.args,
            status: Some((&sock_s, &token)),
            read_only: was.read_only,
        })?;
        let bin = session::garenne_bin_dir(&core.data_dir, &exe)?;
        let mut env = at.env.clone();
        let sid = id.clone();
        let task = with_tasks(core, move |t| {
            Ok(t.all()
                .find(|t| !t.closed && (t.lead.as_ref() == Some(&sid) || t.sessions.contains(&sid)))
                .map(|t| t.id.clone()))
        });
        match task.await? {
            Some(t) => env.insert(crate::task::TASK_ENV.into(), t),
            None => env.remove(crate::task::TASK_ENV),
        };
        let mut env = session::env(&env, &id, &exe, &bin, &core.sock, &core.data_dir);
        if was.agent == session::Agent::Claude {
            crate::claude_tmp::give(&mut env, &id);
        }
        let pty_bin = session::find_pty(&exe).context("PTY ホスト(garenne-pty)が見つからない")?;
        garenne_pty::client::ensure_server_with(&sock, &pty_bin).await?;
        let (cwd, cols, rows) = (Some(was.cwd.clone()), at.cols, at.rows);
        let spawn = PtyOp::Spawn { cmd, cwd, env: Some(env), cols, rows, status_token: Some(token) };
        let (res, _) = pty_request(core, &sock, spawn).await.context("PTY ホストが起動できなかった")?;
        anyhow::Ok((res.id.context("PTY ホストが ID を返さなかった")?, sock_s, handed))
    };
    let (pty, pty_sock, handed) = match begun.await {
        Ok(b) => b,
        Err(e) => {
            let sid = id.clone();
            with_sessions(core, move |s, _| {
                s.release(&sid);
                Ok(())
            })
            .await?;
            return Err(e);
        }
    };
    let mut rec = SessionRec {
        pty: pty.clone(),
        pty_sock: pty_sock.clone(),
        started_ms: crate::store::now_ms().max(was.started_ms + 1),
        stopped: false,
        last_role: None,
        stage: None,
        skills: handed.version,
        conversation: Some(conv.to_string()),
        ..was.clone()
    };
    let recorded = with_sessions(core, {
        let mut rec = rec.clone();
        move |s, _| {
            // 止めているあいだに、ほかのメインエージェントが決まっていれば、戻さない
            if rec.role == Some(Role::Desk) && s.all().any(|r| r.id != rec.id && r.role == Some(Role::Desk)) {
                rec.role = None;
            }
            let role = rec.role;
            s.started(rec)?;
            Ok(role)
        }
    })
    .await;
    match recorded {
        Ok(role) => rec.role = role,
        Err(e) => {
            // 記録できないセッションは、誰も片付けられないので止める
            let _ = pty_request(core, &sock, PtyOp::Kill { id: pty }).await;
            return Err(e.context("起動したセッションを記録できないので止めた"));
        }
    }
    // 前の割り込みの待ちを受け継がない(読んでいない通知を、また知らせられるように)
    let (c, sid) = (core.clone(), id.clone());
    if let Ok(Ok(st)) = tokio::task::spawn_blocking(move || c.lock().set_held(&sid, false)).await {
        let _ = core.changed.send(st);
    }
    watch_pty(core, &pty_sock);
    let slow = begins(core, &rec).await?;
    let hint = super::tickets::both(handed.trouble, slow);
    Ok(Response { ok: true, session: Some(id), role: rec.role, hint, resumed: true, ..Default::default() })
}

/// 動き始めるのを待つ。すぐ終わったら、止まったと記録して失敗にする
async fn begins(core: &Arc<Core>, rec: &SessionRec) -> Result<Option<String>> {
    let until = tokio::time::Instant::now() + BEGIN;
    loop {
        let list = ask_pty(&rec.pty_sock).await;
        let now = list.map(|l| l.into_iter().find(|i| i.id == rec.pty));
        match now {
            Some(Some(i)) if i.exit.is_none() && i.status.is_some() => return Ok(None),
            Some(Some(i)) if i.exit.is_none() => {}
            Some(_) => {
                stop(core, rec.id.clone()).await?;
                bail!("起動したが、すぐに終わった");
            }
            None => {}
        }
        if tokio::time::Instant::now() >= until {
            return Ok(Some("起動したが、動き始めたことが、まだ届いていない".into()));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

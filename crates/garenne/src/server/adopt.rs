//! シェルのペインで人が立てたエージェントを、一覧に入れる・外す・立て直す(ラッパーからの頼み)。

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

/// シェルのペインで人が立てたエージェントを、ラッパーが届け出る(`Op::Adopt`)
pub(super) async fn adopt(core: &Arc<Core>, op: Op, from: Option<String>, exe: PathBuf) -> Result<Response> {
    use crate::session::{self, SessionRec};
    use garenne_pty::proto::Op as PtyOp;
    let Op::Adopt { agent, pty, pty_sock, cwd, codex_home, token, wrapper_pid, resume, relaunch } = op else {
        unreachable!()
    };
    access::adopt(from.as_deref())?;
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
            bail!("CODEX_HOME が本体({mine:?})と違う({codex_home:?})。リマインドが届かないので、garenne につながない");
        }
    }
    // `garenne resume` が、同じ会話を始めているところなら、登録しない
    let _claim = match resume.as_deref().map(|c| claim::pane(core, agent, c)).transpose() {
        Ok(c) => c,
        Err(id) => return Ok(Response { ok: true, opening: Some(id), ..Default::default() }),
    };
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
        // PTY ホストごと消えたもの(Mac の強制リセットなど)も、終わっている
        let over = match &found {
            Some(p) if p.stopped => true,
            Some(p) if p.pane => !wrapper_alive(p),
            Some(p) => pty_forgot(p).await,
            None => false,
        };
        if let Some(prev) = found.filter(|_| over) {
            carried = with_sessions(core, move |s, _| {
                // 確かめたあとに、ほかの頼みが同じ ID を立て直していないか(記録が同じ起動のままか)
                let same = s
                    .get(&prev.id)
                    .is_some_and(|r| r.started_ms == prev.started_ms && r.pty == prev.pty && r.stopped == prev.stopped);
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
        let _ = tokio::time::timeout(Duration::from_secs(3), pty_request(core, Path::new(&prev.pty_sock), clear)).await;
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
            pty_request(core, &sock_path, PtyOp::SetToken { id: pty.clone(), token: Some(token.clone()), expect: None })
        };
        if set().await.is_err() {
            // 前のエージェントのラッパーが殺されて(kill -9 など)印が残っていれば、片付けてからもう一度付ける
            reclaim(core, &sock_path, &pty).await;
            set().await.context("持ち手のセッションに印を付けられなかった")?;
        }
        anyhow::Ok(args)
    }
    .await;
    let mut args = match got {
        Ok(a) => a,
        Err(e) => {
            release_id(core, &id).await?;
            return Err(e);
        }
    };
    let rec = SessionRec {
        pane: true,
        status_token: Some(token.clone()),
        wrapper_pid,
        wrapper_start: wrapper_pid.and_then(process_start),
        role: carried_role,
        // 新しい ID を付けたときも、どの会話の続きかは覚えておく(会話の ID が届くのは、あとになることがある)
        talks: resume.iter().cloned().collect(),
        conversation: resume.filter(|_| resumed),
        relaunchable: relaunch,
        // 人がその画面で立てて見ているので、始まったか(`stage`)は問わない
        ..SessionRec::new(id.clone(), agent, pty.clone(), pty_sock, cwd)
    };
    // 同じペインの前のエージェントで、終わりを知らせられなかったもの(本体が止まっていた、など)を、ここで
    // 止まったものにする(持ち手の印は、もう無いと確かめてある)
    let stale: Vec<(String, u64)> = with_sessions(core, {
        let (pty, sock) = (rec.pty.clone(), rec.pty_sock.clone());
        move |s, _| {
            Ok(s.all()
                .filter(|r| r.pane && !r.stopped && r.pty == pty && r.pty_sock == sock)
                .map(|r| (r.id.clone(), r.started_ms))
                .collect())
        }
    })
    .await
    .unwrap_or_default();
    for (old, at) in stale {
        let gone = old.clone();
        let _ = with_sessions(core, move |s, _| s.stopped(&old)).await;
        clear_nudges(core, &gone, at).await;
    }
    // 戻す窓口は、記録するのと同じ鍵の中で決める(待つあいだに人がほかに窓口を付けていたら、戻さない)
    let recorded = with_sessions(core, move |s, _| {
        let mut rec = rec;
        // 戻す役は、記録する時点の前の記録から決める(あいだに人が外した役を戻さないように)
        // レビューの役は戻さない(人が立てた resume は道具を絞っていないので。読むだけで立て直すには、人が
        // `garenne role <ID> review --relaunch` で頼む)
        if resumed {
            rec.role = s.get(&rec.id).and_then(|r| r.role.or(r.last_role)).filter(|r| *r != session::Role::Review);
        }
        s.keep_desk(&mut rec);
        let role = rec.role;
        s.started(rec)?;
        Ok(role)
    })
    .await;
    let carried_role = match recorded {
        Ok(r) => r,
        Err(e) => {
            let _ = pty_request(core, &sock_path, PtyOp::SetToken { id: pty, token: None, expect: Some(token) }).await;
            return Err(e.context("届け出を記録できない"));
        }
    };
    // 引き継いだロールの手順も渡す
    let handed = hand(core, agent, carried_role).await;
    let hint = handed.note();
    args.extend(handed.args);
    let (sid, version) = (id.clone(), handed.version);
    if let Err(e) = with_sessions(core, move |s, _| s.set_skills(&sid, version)).await {
        eprintln!("garenne: 渡した skill のバージョンを記録できない({id}): {e:#}");
    }
    if resumed {
        unhold(core, &id).await;
    }
    watch_pty(core, &sock_path.to_string_lossy());
    Ok(Response {
        ok: true,
        session: Some(id),
        args: Some(args),
        role: carried_role,
        resumed,
        hint,
        ..Default::default()
    })
}

/// シェルのペインのエージェントが終わったと、ラッパーが知らせる
pub(super) async fn release(core: &Arc<Core>, from: Option<String>, quit: bool) -> Result<Response> {
    use garenne_pty::proto::Op as PtyOp;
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
    let token = rec.status_token;
    let clear = PtyOp::SetToken { id: rec.pty, token: None, expect: token.clone() };
    let _ = pty_request(core, Path::new(&rec.pty_sock), clear).await;
    // PTY ホストを待つあいだに、ほかの所([`reclaim`] など)が先に、終わり方の分からない「止まった」を記録していることがある
    let me = id.clone();
    let over = with_sessions(core, move |s, _| {
        // 待つあいだに、始め直されていれば、書かない
        let Some(r) = s.get(&id).filter(|r| r.status_token == token) else { return Ok(None) };
        let at = r.started_ms;
        if !r.stopped || quit && !r.quit {
            s.ended(&id, quit)?;
        }
        Ok(Some(at))
    })
    .await?;
    if let Some(at) = over {
        clear_nudges(core, &me, at).await;
    }
    Ok(Response { ok: true, ..Default::default() })
}

/// 始め直したエージェントが、前の割り込みの待ちを受け継がないようにする(読んでいない通知を、また知らせられるように)。
/// Codex は、最初のターンが始まるまで会話を届け出ないので、読んでいない通知の声かけも、ここで積む(終わったときに消してある)
pub(super) async fn unhold(core: &Arc<Core>, id: &str) {
    let (c, me) = (core.clone(), id.to_string());
    if let Ok(Ok(st)) = tokio::task::spawn_blocking(move || c.lock().set_held(&me, false)).await {
        let _ = core.changed.send(st);
    }
    let me = id.to_string();
    if let Ok(Some(rec)) = with_sessions(core, move |s, _| Ok(s.get(&me).cloned())).await {
        see_run(core, id, rec.started_ms).await;
        // 覚える前に終わっていると、見張りの知らせはもう済んでいるので、覚えたあとで1度聞き直す
        if let Some(list) = ask_pty(&rec.pty_sock).await {
            note_runs(core, &rec.pty_sock, &list).await;
        }
    }
}

/// 頼まれた立て直しを、ラッパーが取りに来る
pub(super) async fn relaunch(core: &Arc<Core>, from: Option<String>, exe: PathBuf) -> Result<Response> {
    use crate::session::{self};
    use garenne_pty::proto::Op as PtyOp;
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
    let handed = hand(core, rec.agent, p.role).await;
    let hint = handed.note();
    args.extend(handed.args);
    args.extend(crate::adapter::Adapter::of(rec.agent).resume_args(&conv));
    if p.role == Some(session::Role::Review) {
        args.extend(session::read_only_args());
    }
    // 役と道具の縛りは、立て直す引数を返すのと同じときに書く(縛りの無いまま、レビューの役で知らせを受けないように)
    let (role, sid, version) = (p.role, id.clone(), handed.version);
    let (prev, unassigned) = with_sessions(core, move |s, _| {
        let prev = s.get(&sid).and_then(|r| r.role);
        s.renew(&sid)?;
        s.set_read_only(&sid, role == Some(session::Role::Review))?;
        s.set_skills(&sid, version)?;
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
    let _ = tokio::time::timeout(Duration::from_secs(3), pty_request(core, Path::new(&rec.pty_sock), clear)).await;
    unhold(core, &id).await;
    core.renewed.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone());
    Ok(Response { ok: true, session: Some(id), args: Some(args), role, unassigned, hint, ..Default::default() })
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
        // Codex のキューの声かけは消さない(ラッパーだけが消えて、Codex は動き続けていることがある)
    }
}

/// シェルのペインのエージェントのラッパーが、まだいるか。PID が無い記録(前の版)は、いるとみなす
pub(super) fn wrapper_alive(r: &crate::session::SessionRec) -> bool {
    // Mac の再起動のあとなどに、別のプロセスが同じ PID を使っていることがある
    if r.wrapper_pid.zip(r.wrapper_start).is_some_and(|(pid, was)| process_start(pid).is_some_and(|now| now != was)) {
        return false;
    }
    // ラッパーは、サーバーと同じユーザーで動く。シグナルを送る権限が無いものは、ほかのユーザーのプロセス
    r.wrapper_pid.is_none_or(|p| unsafe { libc::kill(p as libc::pid_t, 0) } == 0)
}

/// 会話の ID に使えるか(Claude Code のセッションの ID、Codex のスレッドの ID)
pub(super) fn valid_conversation(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.starts_with('-') && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// セッションに渡す、場面ごとの手順
pub(super) async fn hand(
    core: &Arc<Core>,
    agent: crate::session::Agent,
    role: Option<crate::session::Role>,
) -> crate::skills::Handed {
    let data = core.data_dir.clone();
    let h = tokio::task::spawn_blocking(move || crate::skills::hand(&data, agent, role)).await.unwrap_or_default();
    if let Some(t) = h.note() {
        eprintln!("garenne: {t}");
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Agent, SessionRec};

    /// Mac の再起動のあとなどに、別のプロセスが同じ PID を使っていても、ラッパーが生きているとはみなさない
    #[test]
    fn another_process_with_the_same_pid_is_not_the_wrapper() {
        let pid = std::process::id();
        let start = process_start(pid).unwrap();
        let rec = |start| SessionRec {
            wrapper_pid: Some(pid),
            wrapper_start: start,
            ..SessionRec::new("a".into(), Agent::Claude, "p".into(), "/s".into(), "/".into())
        };
        assert!(wrapper_alive(&rec(Some(start))) && wrapper_alive(&rec(None)));
        assert!(!wrapper_alive(&rec(Some(start + 1))));
        // ほかのユーザーのプロセスは、立った時刻が読めないことがある(macOS)
        assert!(!wrapper_alive(&SessionRec { wrapper_pid: Some(1), ..rec(Some(1)) }));
    }
}

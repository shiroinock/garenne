//! 持ち手(garenne-pty)の一覧の写しと、持ち手への頼み。

use super::*;

/// 持ち手1つぶんの一覧の写し
#[derive(Default)]
pub(super) struct Mirror {
    /// 見張れているあいだの最新の一覧(見張りが切れたら None。そのあいだは持ち手に直に聞く)
    pub(super) list: Option<Vec<garenne_pty::proto::SessionInfo>>,
    /// list の世代
    pub(super) generation: u64,
    /// 本体が持ち手に頼んだこと(立てる・止める・印)の答えの世代。写しがここに追いつくまでは、写しを使わずに
    /// 直に聞く(止めた直後の一覧に、止める前の様子を出さないように)
    pub(super) need: u64,
}

/// 持ち手に頼む(本体のほかの場所からは、これを通す)。答えの世代を控え、写しが追いつくまで写しを使わない
pub(super) async fn pty_request(
    core: &Arc<Core>,
    sock: &Path,
    op: garenne_pty::proto::Op,
) -> Result<(garenne_pty::proto::Response, tokio::io::BufReader<UnixStream>)> {
    let got = garenne_pty::client::request(sock, op).await;
    if let Ok((res, _)) = &got
        && let Some(m) = core.mirror().get_mut(&*sock.to_string_lossy())
    {
        // 世代を返さない持ち手(見張りだけを持つ前の版)なら、次の1行まで写しを使わない
        m.need = m.need.max(res.generation.unwrap_or(m.generation + 1));
    }
    got
}

/// 持ち手が見張りを知らない(前の版)ときに、もう一度試すまでの間
pub(super) const WATCH_RETRY_REFUSED: Duration = Duration::from_secs(10);
/// 持ち手につなげない・見張りが切れたときに、もう一度試すまでの間
pub(super) const WATCH_RETRY: Duration = Duration::from_secs(1);

/// 持ち手 `sock` の一覧を見張り始める(もう見張っていれば何もしない)。持ち手が無いか切れたら、試し直し続ける。
/// 持ち手は立てない(立てるのは start だけ)
pub(super) fn watch_pty(core: &Arc<Core>, sock: &str) {
    {
        let mut m = core.mirror();
        if m.contains_key(sock) {
            return;
        }
        m.insert(sock.to_string(), Mirror::default());
    }
    let core = core.clone();
    let sock = sock.to_string();
    tokio::spawn(async move {
        loop {
            let path = Path::new(&sock);
            // つなぐ前に、前の世代を捨てる(持ち手が立て直されると、世代は 0 から数え直す。最初の1行はつないだあとの
            // 一覧なので、ここより前に頼んだことは入っている。つなぐあいだに頼んだことの世代は、そのまま残る)
            core.mirror().entry(sock.clone()).or_default().need = 0;
            let retry = match tokio::time::timeout(Duration::from_secs(3), garenne_pty::client::watch(path)).await {
                Ok(Ok(mut w)) => {
                    while let Ok(Some(ev)) = w.next().await {
                        {
                            let mut m = core.mirror();
                            let m = m.entry(sock.clone()).or_default();
                            m.list = Some(ev.sessions.clone());
                            m.generation = ev.generation;
                        }
                        core.touch();
                        note_runs(&core, &sock, &ev.sessions).await;
                        settle_ended(&core, &sock, ev.sessions).await;
                    }
                    WATCH_RETRY
                }
                // 前の版の持ち手は見張りを読めずに断る。そのあいだは一覧のたびに直に聞く
                Ok(Err(e))
                    if ["頼みごとが読めない", "口の版が合わない"].iter().any(|p| e.to_string().starts_with(p)) =>
                {
                    if let Some(list) = ask_pty(&sock).await {
                        note_runs(&core, &sock, &list).await;
                    }
                    WATCH_RETRY_REFUSED
                }
                _ => WATCH_RETRY,
            };
            // 写しが無くなったときだけ知らせる(つなげないあいだ、試し直すたびに一覧を作り直させないように)
            if core.mirror().entry(sock.clone()).or_default().list.take().is_some() {
                core.touch();
            }
            tokio::time::sleep(retry).await;
        }
    });
}

/// 持ち手での様子(running・exited・gone・unknown)と終了コード。`list` は持ち手の一覧(聞けなければ None)
pub(super) fn pty_state(
    rec: &crate::session::SessionRec,
    list: Option<&[garenne_pty::proto::SessionInfo]>,
) -> (&'static str, Option<u32>) {
    match list {
        // シェルのペインのエージェントは、終わってもシェルが残るので、記録で見る
        _ if rec.pane && rec.stopped => ("exited", None),
        None => ("unknown", None),
        Some(list) => match list.iter().find(|i| i.id == rec.pty) {
            None => ("gone", None),
            Some(i) if i.exit.is_some() || i.pid.is_none() => ("exited", i.exit),
            Some(_) => ("running", None),
        },
    }
}

/// 持ち手 `sock` の一覧から、動いている Codex のセッションを覚え、覚えたものが終わっていたら、Codex のキューに残った声かけを消す。
/// 動いているのをこの本体が見ていないもの(本体が止まっているあいだに終わったもの)には触らない(前から残っている文を消すかは、
/// 人が決める)。前の一覧と比べずに覚えておくので、見張りが切れているあいだに終わったものも分かる
pub(super) async fn note_runs(core: &Arc<Core>, sock: &str, list: &[garenne_pty::proto::SessionInfo]) {
    let sock_s = sock.to_string();
    // 止まったと記録するところは、それぞれで片付ける([`clear_nudges`])
    let recs = with_sessions(core, move |s, _| {
        let codex = |r: &&crate::session::SessionRec| r.agent == crate::session::Agent::Codex;
        Ok(s.all().filter(codex).filter(|r| !r.stopped && r.pty_sock == sock_s).cloned().collect::<Vec<_>>())
    })
    .await
    .unwrap_or_default();
    let (mut over, mut gone) = (Vec::new(), Vec::new());
    for r in recs {
        match pty_state(&r, Some(list)).0 {
            // シェルのペインは、エージェントが終わっても動いている。ラッパーの PID が無い記録(前の版)は、届け出るまで分からない
            "running" if !r.pane || (r.wrapper_pid.is_some() && wrapper_alive(&r)) => {
                see_run(core, &r.id, r.started_ms).await
            }
            // ラッパーだけが消えたものは、Codex が動き続けていることがあるので、終わったとしない
            "exited" => over.push(r),
            "gone" if core.queue.saw(&r.id, r.started_ms) || core.queue.is_new(&r.id, r.started_ms) => gone.push(r),
            _ => {}
        }
    }
    // 一覧に無いものは、写しが起動する前のものかもしれないので、持ち手に直に聞き直す。それでも無ければ、別の持ち手に替わっただけで
    // ないかを、プロセスの印で見る([`pty_forgot`] と同じ)
    if !gone.is_empty()
        && let Some(now) = ask_pty(sock).await
    {
        let (exited, rest): (Vec<_>, Vec<_>) = gone.into_iter().partition(|r| pty_state(r, Some(&now)).0 == "exited");
        over.extend(exited);
        let rest: Vec<_> = rest.into_iter().filter(|r| pty_state(r, Some(&now)).0 == "gone").collect();
        if !rest.is_empty()
            && let Ok(procs) = tokio::task::spawn_blocking(crate::leftover::look).await
        {
            let left = |r: &crate::session::SessionRec| {
                let mark = Some(Some((r.id.clone(), r.pty.clone())));
                procs.iter().any(|p| p.origin == mark)
            };
            over.extend(rest.into_iter().filter(|r| !left(r)));
        }
    }
    for r in over {
        clear_nudges(core, &r.id, r.started_ms).await;
    }
}

/// 起動 `started_ms` のセッション `id` が動いているのを見た。初めて見た Codex のものなら、キューにある声かけを、済んでいない通知が
/// あるかに合わせる(始め直したとき・本体が途中で止まって合っていないときのため)
pub(super) async fn see_run(core: &Arc<Core>, id: &str, started_ms: u64) {
    if !core.queue.is_new(id, started_ms) {
        return;
    }
    let (c, me) = (core.clone(), id.to_string());
    let (thread, before) =
        match tokio::task::spawn_blocking(move || c.lock().codex_threads(&me)).await.map_err(Into::into).flatten() {
            Ok(t) => t,
            // 見たことにしない(次の一覧で、また試す)
            Err(e) => return eprintln!("garenne: 動いているセッションの、Codex のキューを合わせられない({id}): {e:#}"),
        };
    if !core.queue.runs(id, started_ms) {
        return;
    }
    let me = id.to_string();
    // 覚える前に終わっていたら、終わったときの片付けは、もう済んだあと。ここで片付ける
    let over = with_sessions(core, move |s, _| {
        Ok(s.get(&me).is_some_and(|r| r.started_ms == started_ms && ended_for_sure(r)))
    });
    if over.await.unwrap_or(false) {
        clear_nudges(core, id, started_ms).await;
        return;
    }
    // 会話が替わったあと、前の会話の分を消す前に本体が止まっていることがある
    if let Some(before) = before {
        core.queue.tidy(id.to_string(), before);
    }
    if let Some(thread) = thread {
        core.queue.push(id.to_string(), thread);
    }
}

/// 起動 `started_ms` のセッション `id` が終わった。Codex のもので、動いているのをこの本体が見ていれば、Codex のキューに残った
/// 声かけを消す
pub(super) async fn clear_nudges(core: &Arc<Core>, id: &str, started_ms: u64) {
    if !core.queue.saw(id, started_ms) {
        return core.queue.ended_before(id, started_ms);
    }
    let (c, me) = (core.clone(), id.to_string());
    match tokio::task::spawn_blocking(move || c.lock().codex_thread(&me)).await.map_err(Into::into).flatten() {
        Ok(Some(thread)) => core.queue.ended(id.to_string(), started_ms, thread),
        Ok(None) => {}
        Err(e) => eprintln!("garenne: 終わったセッションの、Codex のキューに残った声かけを消せない({id}): {e:#}"),
    }
}

/// 持ち手 `sock` の一覧で終わったと分かったセッションの役を外す(終わったエージェントに窓口などが残らないように)
pub(super) async fn settle_ended(core: &Arc<Core>, sock: &str, list: Vec<garenne_pty::proto::SessionInfo>) {
    let sock_s = sock.to_string();
    let Ok(roled) = with_sessions(core, move |s, _| {
        Ok(s.all().filter(|r| r.role.is_some() && r.pty_sock == sock_s).cloned().collect::<Vec<_>>())
    })
    .await
    else {
        return;
    };
    // 一覧に無いもの(gone)は、写しが立てる前のものかもしれないので、持ち手に直に聞き直してから決める。
    // 聞けなければ、終わったと分かっているもの(exited)だけを外す
    let asked = if roled.iter().any(|r| pty_state(r, Some(&list)).0 == "gone") { ask_pty(sock).await } else { None };
    let ended: Vec<(String, u64)> = roled
        .iter()
        .filter(|r| match &asked {
            Some(l) => matches!(pty_state(r, Some(l)).0, "exited" | "gone"),
            None => pty_state(r, Some(&list)).0 == "exited",
        })
        .map(|r| (r.id.clone(), r.started_ms))
        .collect();
    if ended.is_empty() {
        return;
    }
    // あいだに外れたものは書かない(同じ外す行を重ねて記録しないように)
    let res = with_sessions(core, move |s, _| ended.iter().try_for_each(|(id, at)| s.clear_role(id, *at))).await;
    if let Err(e) = res {
        eprintln!("garenne: 終わったセッションの役を外せない: {e:#}");
    }
}

/// 持ち手 `sock` の一覧。見張れていて、写しが本体の頼んだこと(立てる・止める・印)の世代に追いついていれば写しを
/// 使う。そうでなければ直に聞く
pub(super) async fn pty_list(core: &Arc<Core>, sock: &str) -> Option<Vec<garenne_pty::proto::SessionInfo>> {
    watch_pty(core, sock);
    if let Some(list) = core.mirror().get(sock).filter(|m| m.generation >= m.need).and_then(|m| m.list.clone()) {
        return Some(list);
    }
    ask_pty(sock).await
}

/// サーバーが始めたセッション `rec` が、PTY ホストの一覧から消えて、プロセスも残っていないか。確かめられなければ false
pub(super) async fn pty_forgot(rec: &crate::session::SessionRec) -> bool {
    let ask = garenne_pty::client::request(Path::new(&rec.pty_sock), garenne_pty::proto::Op::List);
    match tokio::time::timeout(Duration::from_secs(3), ask).await {
        Ok(Ok((res, _))) if res.sessions.as_ref().is_none_or(|l| l.iter().any(|i| i.id == rec.pty)) => return false,
        Err(_) => return false,
        Ok(_) => {}
    }
    // 一覧に無い・つなげないだけでは、終わったとはみなさない(ホストが動いたまま、ソケットだけが消えたり、別のホストに替わったりする)。セッションの印の付いた
    // プロセスが、1つも無いことを見る
    let mark = Some(Some((rec.id.clone(), rec.pty.clone())));
    tokio::task::spawn_blocking(move || crate::leftover::look().iter().all(|p| p.origin != mark)).await.unwrap_or(false)
}

/// 持ち手 `sock` に一覧を直に聞く(期限付き)。ソケットが無ければ持ち手ごと終わったとして空、聞けなければ None
pub(super) async fn ask_pty(sock: &str) -> Option<Vec<garenne_pty::proto::SessionInfo>> {
    // 固まった持ち手で一覧ごと止まらないよう、期限を付ける
    let asked = tokio::time::timeout(
        Duration::from_secs(3),
        garenne_pty::client::request(Path::new(sock), garenne_pty::proto::Op::List),
    )
    .await;
    match asked {
        Ok(Ok((res, _))) => res.sessions,
        _ if !Path::new(sock).exists() => Some(Vec::new()),
        _ => None,
    }
}

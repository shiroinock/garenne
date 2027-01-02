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
                        let was = core.mirror().get(&sock).and_then(|m| m.list.clone()).unwrap_or_default();
                        {
                            let mut m = core.mirror();
                            let m = m.entry(sock.clone()).or_default();
                            m.list = Some(ev.sessions.clone());
                            m.generation = ev.generation;
                        }
                        core.touch();
                        ended_now(&core, &sock, &was, &ev.sessions).await;
                        settle_ended(&core, &sock, ev.sessions).await;
                    }
                    WATCH_RETRY
                }
                // 前の版の持ち手は見張りを読めずに断る。そのあいだは一覧のたびに直に聞く
                Ok(Err(e))
                    if ["頼みごとが読めない", "口の版が合わない"].iter().any(|p| e.to_string().starts_with(p)) =>
                {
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

/// 持ち手 `sock` の前の一覧 `was` で動いていて、いまの一覧 `now` で終わっているセッションの、Codex のキューに残った声かけを消す。
/// 本体が始まる前に終わっていたものには触らない(前から残っている文を消すかは、人が決める)
async fn ended_now(
    core: &Arc<Core>,
    sock: &str,
    was: &[garenne_pty::proto::SessionInfo],
    now: &[garenne_pty::proto::SessionInfo],
) {
    let runs = |l: &[garenne_pty::proto::SessionInfo], id: &str| {
        l.iter().any(|i| i.id == id && i.exit.is_none() && i.pid.is_some())
    };
    let ended: Vec<String> = was.iter().map(|i| &i.id).filter(|id| runs(was, id) && !runs(now, id)).cloned().collect();
    if ended.is_empty() {
        return;
    }
    let sock = sock.to_string();
    let ids = with_sessions(core, move |s, _| {
        Ok(s.all().filter(|r| r.pty_sock == sock && ended.contains(&r.pty)).map(|r| r.id.clone()).collect::<Vec<_>>())
    })
    .await;
    for id in ids.unwrap_or_default() {
        clear_nudges(core, &id).await;
    }
}

/// 終わったセッション `id` が Codex のものなら、Codex のキューに残った声かけを消す
pub(super) async fn clear_nudges(core: &Arc<Core>, id: &str) {
    let (c, me) = (core.clone(), id.to_string());
    match tokio::task::spawn_blocking(move || c.lock().codex_thread(&me)).await.map_err(Into::into).flatten() {
        Ok(Some(thread)) => core.queue.ended(id.to_string(), thread),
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

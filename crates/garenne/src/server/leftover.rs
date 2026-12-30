//! 終わったセッションの残したプロセスの見張りを回す(決め方は `crate::leftover`)。

use super::*;
use crate::leftover::{Ended, Origin, Proc};
use crate::session::SessionRec;
use std::collections::{BTreeMap, BTreeSet};

/// 見る間(`GARENNE_LEFTOVER_POLL_MS`。0 なら、セッションを止めたときと、タスクを片付けるときにだけ見る)。自分で終わったセッションと、本体が止まっていた
/// あいだに終わったものは、これで見つける
pub(super) fn interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_LEFTOVER_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(30_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

pub(super) async fn watch(core: Arc<Core>, every: Duration) {
    loop {
        tokio::time::sleep(every).await;
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        sweep(&core).await;
    }
}

/// `ids` を止めるよう頼んだあと、終わりきるのを少し待って、残したものを止める(終わりきらなければ、次の見張りに任せる)
pub(super) async fn after_stop(core: &Arc<Core>, ids: Vec<String>) {
    let recs = with_sessions(core, move |s, _| Ok(ids.iter().filter_map(|i| s.get(i).cloned()).collect())).await;
    let mut recs: Vec<SessionRec> = recs.unwrap_or_default();
    // シェルのペインのものは、エージェントが終わってもシェルが残るので、待っても終わらない
    recs.retain(|r| !r.pane);
    // 持ち手は、頼んで 3 秒で落とす
    let until = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < until {
        let mut going = false;
        for r in &recs {
            going |= holder(&r.pty_sock).await.is_some_and(|h| h.going.contains(&r.pty));
        }
        if !going {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    sweep(core).await;
}

/// 終わったセッションの残したものを、1度見て止める
pub(super) async fn sweep(core: &Arc<Core>) {
    // 1つずつ見る(同じものを2度止めて、2度書かないように)
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    // 止めるあいだに増えたものがあれば、続けて見る
    for _ in 0..3 {
        let Ok(all) = tokio::task::spawn_blocking(crate::leftover::look).await else { return };
        let ended = ended(core, &all).await;
        if ended.is_empty() {
            return;
        }
        let data = core.data_dir.clone();
        let done = tokio::task::spawn_blocking(move || {
            let targets = crate::leftover::pick(&all, &ended, std::process::id());
            let lines = crate::leftover::stop(&targets);
            for l in &lines {
                eprintln!(
                    "garenne: 終わったセッション {} の残した {} を止めた({} 個。落とした {} 個、止まらない {} 個)",
                    l.session,
                    crate::visible_line(&l.programs.join("・")),
                    l.count,
                    l.forced,
                    l.stuck
                );
                if let Err(e) = crate::leftover::keep(&data, l) {
                    eprintln!("garenne: 残ったプロセスを止めたことを記録できない: {e:#}");
                }
            }
            lines.is_empty() || lines.iter().any(|l| l.stuck > 0)
        });
        if done.await.unwrap_or(true) {
            return;
        }
    }
}

/// 持ち手に、いま直に聞いたこと
struct Holder {
    /// 動いているセッション
    going: BTreeSet<String>,
    place: Option<u64>,
    /// 立ってからの長さ
    age_ms: u64,
}

/// 聞けなければ None(ソケットが無いだけでは、終わったとはみなさない。持ち手が動いたまま、ソケットだけ消えることがある)
async fn holder(sock: &str) -> Option<Holder> {
    let ask = garenne_pty::client::request(Path::new(sock), garenne_pty::proto::Op::List);
    let (res, _) = tokio::time::timeout(Duration::from_secs(3), ask).await.ok()?.ok()?;
    let going = res.sessions?.into_iter().filter(|s| s.exit.is_none()).map(|s| s.id).collect();
    let conn = tokio::net::UnixStream::connect(sock).await.ok()?;
    let pid = u32::try_from(conn.peer_cred().ok()?.pid()?).ok()?;
    let age_ms = crate::process::age_ms(process_start(pid)?);
    Some(Holder { going, place: crate::process::coalition(pid), age_ms })
}

async fn all_sessions(core: &Arc<Core>) -> BTreeMap<String, SessionRec> {
    let all = with_sessions(core, |s, _| Ok(s.all().map(|r| (r.id.clone(), r.clone())).collect()));
    all.await.unwrap_or_default()
}

/// `all` の印のセッションのうち、終わったと確かめたもの
async fn ended(core: &Arc<Core>, all: &[Proc]) -> Ended {
    let marks: BTreeSet<&Origin> = all.iter().filter_map(|p| p.origin.as_ref()?.as_ref()).collect();
    let mut asked: BTreeMap<String, Option<Holder>> = BTreeMap::new();
    for r in all_sessions(core).await.values().filter(|r| marks.contains(&(r.id.clone(), r.pty.clone()))) {
        if !asked.contains_key(&r.pty_sock) {
            asked.insert(r.pty_sock.clone(), holder(&r.pty_sock).await);
        }
    }
    // 持ち手の答えを待つあいだに開かれた会話の続きも見えるように、記録はそのあとのもので決める
    let recs = all_sessions(core).await;
    let mut out = Ended::new();
    'marks: for mark in marks {
        // 人がシェルのペインで立てたものは、止めない(エージェントだけを終えて、立てさせたものは使い続けることがある)
        let Some(rec) = recs.get(&mark.0).filter(|r| !r.pane && r.pty == mark.1) else { continue };
        // 同じ会話を持ったことのあるセッションが動いていれば、続きから使っているかもしれない。人がペインで開いたばかりで、まだ
        // 会話が届いていないもの(`codex resume --last` など)も、続きかもしれない
        let kin = |r: &&SessionRec| {
            let new = r.pane && r.agent == rec.agent && r.talks.is_empty();
            r.id == rec.id || !r.stopped && (new || !r.talks.is_disjoint(&rec.talks))
        };
        for r in recs.values().filter(kin) {
            if !over(r, &mut asked).await {
                continue 'marks;
            }
        }
        if let Some(Some(Holder { place: Some(place), .. })) = asked.get(&rec.pty_sock) {
            out.insert(mark.clone(), *place);
        }
    }
    out
}

/// セッションが終わったと確かめられたか
async fn over(rec: &SessionRec, asked: &mut BTreeMap<String, Option<Holder>>) -> bool {
    if rec.pane {
        // 立て直しを待っているだけのこともあるので、ラッパーがいなくなったかで見る
        return rec.wrapper_pid.zip(rec.wrapper_start).is_some_and(|(p, s)| proc_gone(p, s));
    }
    if !asked.contains_key(&rec.pty_sock) {
        let got = holder(&rec.pty_sock).await;
        asked.insert(rec.pty_sock.clone(), got);
    }
    // 立て直した持ち手は、前の持ち手のセッションを知らない。このセッションより前からいる持ち手の答えだけを信じる
    let age = crate::store::now_ms().saturating_sub(rec.started_ms);
    asked[&rec.pty_sock].as_ref().is_some_and(|h| !h.going.contains(&rec.pty) && h.age_ms >= age)
}

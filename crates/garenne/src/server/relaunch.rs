//! セッションを、同じ ID・同じ会話・同じロールのまま始め直す(1回に1つ)。動いているものは止めてから([`relaunch_session`]。人の頼み)、
//! 終わったものはそのまま([`resume_session`]。人とメインエージェントの頼み)。
//!
//! 「止める」と「同じ ID で始める([`again`])」に分ける。続きから始めるコマンドは、引数の並びと作業フォルダで持ち、シェルの文字列には
//! しない(Program Resume Protocol 0.6 の決まり)。その引数は、エージェントごとの `agents/<エージェント>.toml` にだけ書く。

use super::start::{Ready, Who, ready};
use super::*;
use crate::proto::{Back, EndedLead};
use crate::session::{self, Role, SessionRec};
use std::collections::BTreeMap;

/// 起動し直したものが動き始めたかを見る長さ。
/// 時間で決めるわけ:始まったことが届かないまま待ち続けると、画面のボタンが戻らない。過ぎても失敗とはせず、分からないと伝える
const BEGIN: Duration = Duration::from_secs(20);

const STILL: &str = "前のプロセスがまだ終わらないので、起動し直せていない。ペインを開いて、様子を見る";
const SLOW: &str =
    "起動し直したが、動き始めたことが、まだ届いていない。ペインを開いて、確かめの画面などで止まっていないかを見る";

/// 続きから始めたセッションの受信箱に置く通知(人が 2027-01-02 に決めた:途中の仕事は、自分で再開する)
const RESUMED: &str = "このセッションは、いちど終わっていた(Mac の再起動など)。同じ会話の続きから始めた。
- この Mac で動いていたビルド・テスト・サブエージェントは、もう動いていない。結果を待たず、要るものはもう一度始める。
- 一時フォルダのファイルは、消えていることがある。
- まず、作業フォルダの変更(git status)と、届いている通知(garenne inbox)を見る。
- 途中の仕事があれば、そのまま続ける。無ければ、待つ。";

/// メインエージェントと、ロールの無いものへの通知。人と話して動くものなので、自分からは続けない。終わっているあいだに、ほかの
/// セッションがメインエージェントになって、ロールが外れたものも入る(前のロールの記録は消えるので、見分けられない)
const RESUMED_WAIT: &str = "このセッションは、いちど終わっていた(Mac の再起動など)。同じ会話の続きから始めた。
- この Mac で動いていたビルド・テスト・サブエージェントは、もう動いていない。
- 一時フォルダのファイルは、消えていることがある。
- 途中の仕事は、話しかけられるまで続けない。続けるときは、まず、作業フォルダの変更(git status)と、届いている通知(garenne inbox)を見る。";

/// 読むだけの道具で始めたもの(レビュー)への通知。コマンドを実行できないので、できることだけを書く
const RESUMED_READ_ONLY: &str = "このセッションは、いちど終わっていた(Mac の再起動など)。同じ会話の続きから始めた。
- 前に読んだファイルは、変わっていることがある。要るものは読み直す。
- 途中の仕事があれば、そのまま続ける。無ければ、待つ。";

/// 起動するときに要る、頼んだ人の環境とターミナルの大きさ
pub(super) struct Place {
    pub env: BTreeMap<String, String>,
    pub cols: u16,
    pub rows: u16,
}

/// 起動し直している印。同じセッションを、2つ同時に起動し直さない
pub(super) struct Hold<'a>(&'a Core, String, bool);

impl<'a> Hold<'a> {
    pub(super) async fn new(core: &'a Core, id: &str) -> Result<Self> {
        // タスクリードの付け替えも、短いあいだ印を付けるので、済むのを待つ
        let _done = core.following.lock().await;
        if !core.again.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string()) {
            bail!("もう起動し直している");
        }
        core.touch();
        Ok(Hold(core, id.to_string(), true))
    }

    /// ほかで持っていれば無し。画面には知らせない(変わったと知らされて動く処理が、自分をまた動かさないように)
    pub(super) fn quiet(core: &'a Core, id: &str) -> Option<Self> {
        let free = core.again.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string());
        free.then(|| Hold(core, id.to_string(), false))
    }
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        self.0.again.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1);
        if self.2 {
            self.0.touch();
        }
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
    let _one = Hold::new(core, &id).await?;
    unpaused(core, &id).await?;
    let rec = get(core, &id).await?;
    // 止める前に、始められることを全部確かめ、起動するコマンドまで作っておく
    let conv = resumable(&rec, &at)?;
    if !agent_running(core, &rec).await? {
        bail!("動いていないので、起動し直せない");
    }
    free(core, &rec).await?;
    let handed = hand(core, rec.agent, rec.role).await;
    if let Some(t) = &handed.trouble {
        bail!("skill を渡せないので、起動し直していない:{t}");
    }
    if rec.pane {
        session::find_claude_mod(&exe).context("Claude Code の plugin が見つからないので、起動し直していない")?;
        let rec = unchanged(core, &rec).await?;
        core.renewed.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        let res = ask_wrapper(core, &rec, rec.role).await?;
        let hint = renews(core, &rec).await.with_context(|| stopped(&rec, &conv))?;
        return Ok(Response { hint, ..res });
    }
    at.env.insert("PWD".into(), rec.cwd.clone());
    at.env.remove("OLDPWD");
    super::start::check_auth(core, rec.agent, &at.env, &rec.cwd, &from).await?;
    let ready = prepare(core, &rec, &conv, at, handed, &exe).await?;
    // 止めてから記録するまでのあいだに、作業フォルダが片付けられないように
    let slots = core.slots.lock().await;
    unpaused(core, &id).await?;
    let now = unchanged(core, &rec).await?;
    if let Err(e) = stop(core, id.clone()).await {
        // 止まったのに、記録に書けなかっただけのこともある
        return Err(match agent_running(core, &now).await {
            Ok(true) => e.context("止められなかったので、起動し直していない"),
            _ => e.context(stopped(&now, &conv)),
        });
    }
    // 前のプロセスと、それが残したものが終わるのを待つ(同じ会話を、2つのプロセスが同時に書かないように)
    leftover::after_stop(core, vec![id.clone()]).await;
    let begun = again(core, &now, &conv, ready, true, &stopped(&now, &conv)).await?;
    drop(slots);
    let slow = begins(core, &begun).await.with_context(|| stopped(&begun, &conv))?;
    let hint = super::tickets::both(lost(&now, &begun), slow);
    Ok(Response { ok: true, session: Some(id), role: begun.role, hint, resumed: true, ..Default::default() })
}

/// 終わったセッションを、同じ ID・同じ会話・同じロールで、続きから始める。`seen` は、呼び手が見たときに、止まったと記録されていたか
/// (そのあとに止められたら、始めない)
pub(super) async fn resume_session(
    core: &Arc<Core>,
    id: String,
    mut at: Place,
    from: Option<String>,
    exe: PathBuf,
    seen: Option<bool>,
    said: Option<String>,
) -> Result<Response> {
    let who = caller(core, &from).await?;
    access::resume(&who)?;
    let _one = Hold::new(core, &id).await?;
    // 人が中断すると決めたタスクを、メインエージェントが、人の言葉無しで始めない。まとめて戻すとき(`seen`)は、だれが頼んでも始めない
    if let Some(t) = pause::of_lead(core, &id).await?.first() {
        if seen.is_some() {
            bail!("用意しているあいだに、タスク {t} が中断されたので、始めていない");
        }
        access::ticket_by_human(&who, said.as_deref(), "中断しているタスクを続ける")
            .with_context(|| format!("タスク {t} を中断している。始めるなら `garenne task resume {t}`"))?;
    } else {
        unpaused(core, &id).await?;
    }
    let rec = get(core, &id).await?;
    let ended = seen.unwrap_or(rec.stopped);
    over(&rec).await?;
    in_progress(core, &id).await?;
    // シェルのペインに残った印を外す(そのペインで、あとからエージェントを始められるように)
    if rec.pane && !rec.stopped {
        reclaim(core, Path::new(&rec.pty_sock), &rec.pty).await;
    }
    let rec = get(core, &id).await?;
    // 終わると外れるロールを戻す。レビューのロールは、読むだけの道具で始めるときだけ
    let role = rec.role.or(rec.last_role).filter(|r| *r != Role::Review || rec.read_only);
    let was = SessionRec { role, ..rec };
    let conv = resumable(&SessionRec { pane: false, ..was.clone() }, &at)?;
    let _claim = claim::resume(core, &was, &conv)?;
    alone(core, &was, &conv).await?;
    at.env.insert("PWD".into(), was.cwd.clone());
    at.env.remove("OLDPWD");
    super::start::check_auth(core, was.agent, &at.env, &was.cwd, &from).await?;
    let handed = hand(core, was.agent, was.role).await;
    let options = was.pane.then(|| {
        "シェルのペインで始めたときに付けたオプション(モデル・道具の制限など)は、引き継いでいない。要るなら、終わらせて、自分で付けて始める"
            .to_string()
    });
    let note = super::tickets::both(handed.note(), options);
    let ready = prepare(core, &was, &conv, at, handed, &exe).await?;
    // 始めて記録するまでのあいだに、作業フォルダが片付けられないように
    let slots = core.slots.lock().await;
    leftover::after_stop(core, vec![id.clone()]).await;
    // 用意しているあいだに、変わっていないか。タスクリードは、`_one` があるので中断されない
    if pause::of_lead(core, &id).await?.is_empty() {
        unpaused(core, &id).await?;
    }
    in_progress(core, &id).await?;
    over(&get(core, &id).await?).await?;
    alone(core, &was, &conv).await?;
    let begun = again(core, &was, &conv, ready, ended, &unresumed(&was, &conv)).await?;
    drop(slots);
    if !was.pane {
        // 終わったものを、PTY ホストの一覧から外す。外せなくても、始めたものには関わらない
        let old = garenne_pty::proto::Op::Kill { id: was.pty.clone() };
        let _ = tokio::time::timeout(Duration::from_secs(3), pty_request(core, Path::new(&was.pty_sock), old)).await;
    }
    let slow = begins(core, &begun).await.with_context(|| unresumed(&begun, &conv))?;
    // 始まれば、このタスクリードの持つタスクは、どれも続く
    let lifted = match pause::of_lead(core, &id).await {
        Ok(ids) => pause::lift(core, ids, from, said).await,
        Err(e) => Err(e),
    };
    // 伝えられなくても、始めたものは止めない
    let text = match begun.role {
        _ if begun.read_only => RESUMED_READ_ONLY,
        None | Some(Role::Desk) => RESUMED_WAIT,
        Some(_) => RESUMED,
    };
    let untold = core_notify(core, id.clone(), crate::proto::Kind::Info, text.into())
        .await
        .err()
        .map(|e| format!("終わっていたことを、本人に伝えられなかった。ペインで伝える: {e:#}"));
    let note = super::tickets::both(note, untold);
    lifted.context("始めたが、タスクの中断を解いたことを記録できなかった。もう一度 `garenne task resume` で解く")?;
    let hint = super::tickets::both(super::tickets::both(lost(&was, &begun), slow), note);
    Ok(Response { ok: true, session: Some(id), role: begun.role, hint, resumed: true, ..Default::default() })
}

/// まとめて戻すときに、戻さないもの(人が止めたもの)のわけ。`exit` は、PTY ホストに残っている終了コード(Mac の再起動のあとは、PTY
/// ホストごと無くなるので、残っていない)
fn left_out(r: &SessionRec, exit: Option<u32>) -> Option<&'static str> {
    if r.role.or(r.last_role) != Some(Role::Lead) {
        return Some("タスクリードのロールが外れている");
    }
    let quit = exit.is_some_and(|c| session::quit_by_hand(c as i32, false));
    match (r.pane, r.stopped) {
        (true, _) if r.quit => Some("人がペインで終わらせた"),
        (false, true) => Some("`garenne stop` で止めたか、始めてすぐに終わった"),
        // サーバーが始めたものを、`garenne attach` やアプリのペインで終わらせた
        (false, false) if quit => Some("人が終わらせた"),
        _ => None,
    }
}

/// 開いているタスクのタスクリードで、終わっているもの
pub(super) async fn ended_leads(core: &Arc<Core>, from: Option<String>) -> Result<Response> {
    access::resume(&caller(core, &from).await?)?;
    super::follow::follow(core).await;
    let mut ended: Vec<EndedLead> = Vec::new();
    for t in super::tickets::open_tasks(core).await? {
        // タスクを2つ持つタスクリードも、1回だけ
        let Some(session) = t.lead.filter(|l| ended.iter().all(|e| e.session != *l)) else { continue };
        // 分からないものも入れる(始めるときに、わけを返す)
        if let Ok(rec) = get(core, &session).await
            && matches!(agent_running(core, &rec).await, Ok(true))
        {
            continue;
        }
        ended.push(EndedLead { session, title: t.title });
    }
    Ok(Response { ok: true, ended: Some(ended), ..Default::default() })
}

/// 終わっているタスクリード1つを、人が止めたものでなく、空きもあれば、続きから始める
pub(super) async fn resume_lead(
    core: &Arc<Core>,
    id: String,
    at: Place,
    from: Option<String>,
    exe: PathBuf,
) -> Result<Response> {
    access::resume(&caller(core, &from).await?)?;
    // 空きを見てから始めるまでのあいだに、ほかのタスクリードを始めさせない
    let _one = core.giving.lock().await;
    let told = |back, hint| Ok(Response { ok: true, back: Some(back), hint, ..Default::default() });
    let rec = get(core, &id).await?;
    if agent_running(core, &rec).await? {
        return told(Back::Running, None);
    }
    if let Some(t) = pause::of_lead(core, &id).await?.into_iter().next() {
        // `paused` を知らない前のバージョンの CLI には、わけだけが出る
        let why = Some("タスクを中断している".into());
        return Ok(Response { ok: true, back: Some(Back::Left), hint: why, paused: Some(t), ..Default::default() });
    }
    if let Some(why) = kept_out(&rec).await? {
        return told(Back::Left, Some(why.into()));
    }
    // 始められないものは、空きを見る前に、そのわけを返す
    resumable(&SessionRec { pane: false, ..rec.clone() }, &at)?;
    if let Some(why) = super::room::short_to_resume(core, rec.agent).await? {
        return told(Back::Waiting, Some(why));
    }
    // 空きを見ているあいだに、人が止めたか
    let rec = get(core, &id).await?;
    if let Some(why) = kept_out(&rec).await? {
        return told(Back::Left, Some(why.into()));
    }
    let res = resume_session(core, id, at, from, exe, Some(rec.stopped), None).await?;
    Ok(Response { back: Some(Back::Started), ..res })
}

/// いまの様子で [`left_out`]。PTY ホストが答えなければ、終了コードが分からないので、エラーにする(つなげないのは、Mac の再起動などで
/// PTY ホストごと無くなったもの)
async fn kept_out(rec: &SessionRec) -> Result<Option<&'static str>> {
    let mut exit = None;
    if !rec.pane {
        let ask = garenne_pty::client::request(Path::new(&rec.pty_sock), garenne_pty::proto::Op::List);
        let got = tokio::time::timeout(Duration::from_secs(3), ask).await;
        const UNKNOWN: &str = "人が終わらせたか分からないので、始めていない";
        match got.context("PTY ホストが答えない").context(UNKNOWN)? {
            Ok((res, _)) => {
                let list = res.sessions.context("PTY ホストの一覧が読めない").context(UNKNOWN)?;
                exit = list.into_iter().find(|i| i.id == rec.pty).and_then(|i| i.exit);
            }
            Err(e) if garenne_pty::client::unreachable(&e) => {}
            Err(e) => return Err(e.context(UNKNOWN)),
        }
    }
    Ok(left_out(rec, exit))
}

/// 入っているタスクを中断していれば、エラーにする。`slots` を取ってから見れば、始めて記録するまで、中断されない
async fn unpaused(core: &Arc<Core>, id: &str) -> Result<()> {
    if let Some(t) = pause::of_member(core, id).await? {
        bail!(
            "タスク {t} を中断しているので、始めることも起動し直すこともできない。続けるなら、先に `garenne task resume {t}`"
        );
    }
    Ok(())
}

/// 入っていたタスクが、もう終わっていれば断る(その worktree では、ほかのタスクが作業していることがある)
async fn in_progress(core: &Arc<Core>, id: &str) -> Result<()> {
    let id = id.to_string();
    let done = with_tasks(core, move |t| Ok(t.left_task(&id).map(|t| (t.id.clone(), t.title.clone())))).await?;
    if let Some((id, title)) = done {
        bail!("このセッションのタスク {id}「{title}」は、もう終わっているので、続きから始めない");
    }
    Ok(())
}

/// 同じ会話を、ほかのセッションが動かしていないか。会話の ID がまだ届いていない、始まったばかりのものも見る
async fn alone(core: &Arc<Core>, rec: &SessionRec, conv: &str) -> Result<()> {
    let (id, talk) = (rec.id.clone(), conv.to_string());
    let others: Vec<SessionRec> = with_sessions(core, move |s, _| {
        Ok(s.all().filter(|r| r.id != id && !r.stopped && r.talks.contains(&talk)).cloned().collect())
    })
    .await?;
    for r in others {
        // 聞けなければ、動いているとみなす
        if agent_running(core, &r).await.unwrap_or(true) {
            bail!("同じ会話を {} が使っているので、始めていない", r.id);
        }
    }
    // 人がペインで `claude --continue` などで始めて、どの会話かがまだ分からないもの。開けるのは、同じ作業フォルダの会話だけ
    let agent = rec.agent;
    let unknown: Vec<SessionRec> = with_sessions(core, move |s, _| {
        let new = |r: &&SessionRec| r.pane && !r.stopped && r.agent == agent && r.talks.is_empty();
        Ok(s.all().filter(new).cloned().collect())
    })
    .await?;
    let real = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| p.into());
    for r in unknown.iter().filter(|r| real(&r.cwd) == real(&rec.cwd)) {
        // PID の無い古い記録だけは、PTY ホストに聞く(PID だけでは、いつまでも動いているとみなすので)
        let going = match r.wrapper_pid {
            Some(_) => wrapper_alive(r),
            None => agent_running(core, r).await.unwrap_or(true),
        };
        if going {
            bail!(
                "同じ作業フォルダのペインで始まった {} が、どの会話を開いたか、まだ分からないので、始めていない。そのペインの確かめの画面を済ませるか、そこの {} を終わらせてから、頼み直す",
                r.id,
                r.agent.name()
            );
        }
    }
    Ok(())
}

/// 終わったと確かめる。動いているか、終わったか分からなければ、断る
async fn over(rec: &SessionRec) -> Result<()> {
    const GOING: &str = "動いているので、続きからは始めない。何も止めていない";
    let mut exited = false;
    if rec.pane {
        if !rec.stopped && wrapper_alive(rec) {
            bail!(GOING);
        }
    } else {
        let ask = garenne_pty::client::request(Path::new(&rec.pty_sock), garenne_pty::proto::Op::List);
        let Ok(got) = tokio::time::timeout(Duration::from_secs(3), ask).await else {
            bail!("PTY ホストが答えないので、終わったか分からない。何も始めていない");
        };
        // つなげないだけでは、終わったとはみなさない(下で、プロセスが残っていないかを見る)
        if let Ok((res, _)) = got {
            let list =
                res.sessions.context("PTY ホストの一覧が読めないので、終わったか分からない。何も始めていない")?;
            match list.iter().find(|i| i.id == rec.pty) {
                Some(i) if i.exit.is_none() && i.pid.is_some() => bail!(GOING),
                Some(_) => exited = true,
                None => {}
            }
        }
    }
    // 始めたあと、記録する前にサーバーが落ちたものは、記録に無い PTY で動いているので、セッションの ID だけで探す。
    // 終了コードまで分かっているときの、前のプロセスが残したものは、始める前に止める
    let (id, pty) = (rec.id.clone(), rec.pty.clone());
    let left = tokio::task::spawn_blocking(move || {
        let mine = |p: &crate::leftover::Proc| {
            p.origin.as_ref().and_then(Option::as_ref).is_some_and(|(i, t)| *i == id && !(exited && *t == pty))
        };
        crate::leftover::look().into_iter().filter(mine).map(|p| p.program).collect::<Vec<_>>()
    })
    .await?;
    if !left.is_empty() {
        let left = crate::visible_line(&left.join("・"));
        bail!("このセッションのプロセス({left})が残っているので、終わったか分からない。何も始めていない");
    }
    Ok(())
}

/// 始めているあいだに、ほかのメインエージェントが決まって、ロールが付かなかったときに言うこと
fn lost(was: &SessionRec, now: &SessionRec) -> Option<String> {
    (now.role != was.role).then(|| {
        "ほかのセッションがメインエージェントになっているので、このセッションにはロールが付いていない".to_string()
    })
}

/// 止める直前に見る:用意しているあいだに、作業が始まったり、ロールなどが変わったりしていないか
async fn unchanged(core: &Arc<Core>, rec: &SessionRec) -> Result<SessionRec> {
    let now = get(core, &rec.id).await?;
    if (now.started_ms, now.role, &now.conversation, now.stopped)
        != (rec.started_ms, rec.role, &rec.conversation, false)
    {
        bail!("用意しているあいだに、セッションが変わった。何も止めていない。もう一度頼む");
    }
    free(core, &now).await?;
    Ok(now)
}

pub(super) async fn get(core: &Arc<Core>, id: &str) -> Result<SessionRec> {
    let id = id.to_string();
    with_sessions(core, move |s, _| s.get(&id).cloned().with_context(|| format!("サーバーが知らないセッション: {id}")))
        .await
}

/// 止めたあとに始められなかったときに言うこと
fn stopped(rec: &SessionRec, conv: &str) -> String {
    format!("止めたが、起動し直せなかった。{}", by_hand(rec, conv))
}

/// 終わったものを始められなかったときに言うこと
fn unresumed(rec: &SessionRec, conv: &str) -> String {
    format!("続きから始められなかった。{}", by_hand(&SessionRec { pane: false, ..rec.clone() }, conv))
}

/// 人が自分で続ける方法
fn by_hand(rec: &SessionRec, conv: &str) -> String {
    let resume = crate::adapter::Adapter::of(rec.agent).resume_args(conv).join(" ");
    let place = match rec.pane {
        true => "そのペインで、".into(),
        false => format!("ターミナルのペインで {} に移り、", rec.cwd),
    };
    format!("会話は残っている。{place}`{} {resume}` を実行すると続けられる", rec.agent.name())
}

/// 手が空いていなければ、断る
async fn free(core: &Core, rec: &SessionRec) -> Result<()> {
    if !idle(core, rec).await {
        bail!(
            "手が空いていると確かめられない(作業中か、答えを待っているか、サブエージェントが動いている)。何も止めていない。終わってから頼み直す"
        );
    }
    Ok(())
}

/// 続きから始められるか。始められるなら、会話の ID。エージェントを動かす環境は、ペインのものはラッパーの、ほかは `at` のもの
fn resumable(rec: &SessionRec, at: &Place) -> Result<String> {
    if crate::adapter::Adapter::of(rec.agent).resume_args("x").is_empty() {
        bail!("{} は、まだ起動し直せない", rec.agent.name());
    }
    let conv = rec.conversation.clone().filter(|c| valid_conversation(c));
    let conv = conv.context("会話の ID が届いていないので、起動し直せない")?;
    if !Path::new(&rec.cwd).is_dir() {
        bail!("作業フォルダが無いので、起動し直せない: {}", rec.cwd);
    }
    let wrapper = match rec.pane {
        true => {
            let seen = rec.wrapper_pid.and_then(|pid| crate::process::running().into_iter().find(|r| r.pid == pid));
            Some(seen.and_then(crate::process::see).context("ペインのラッパーを確かめられないので、起動し直せない")?)
        }
        false => None,
    };
    if let Some(w) = &wrapper {
        // ラッパーは、始めたときに見つけた実行ファイルを、もう一度使う
        let agent = crate::process::running().into_iter().find(|r| r.parent == w.pid);
        let argv = agent.and_then(|r| crate::process::argv(r.pid)).unwrap_or_default();
        if let Some(gone) = argv.iter().take(2).find(|a| a.starts_with('/') && !Path::new(a).exists()) {
            bail!("実行ファイルが無くなっているので、起動し直していない: {gone}。ペインで終えて、自分で始め直す");
        }
        // `garenne wrap <エージェント> <人の引数>`
        let from = w.argv.iter().position(|a| a == "wrap").context("ペインのラッパーの引数が読めない")? + 2;
        let lost = crate::wrap::lost_args(w.argv.get(from..).unwrap_or_default());
        if !lost.is_empty() {
            bail!(
                "始めるときに付けた {} が、起動し直すと外れるので、起動し直していない。ペインで終えて、自分で始め直す",
                lost.join("・")
            );
        }
    }
    // 相対の場所は、エージェントの作業フォルダから
    let env = |k: &str| {
        let v = match &wrapper {
            Some(w) => w.env(k),
            None => at.env.get(k).filter(|v| !v.is_empty()).map(PathBuf::from),
        };
        v.map(|v| Path::new(&rec.cwd).join(v))
    };
    if rec.stage.is_some() || !crate::adapter::Adapter::of(rec.agent).has_talk(&conv, env) {
        bail!("会話の記録が見つからない(まだ1度もやり取りしていないと、残らない)ので、起動し直せない");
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

/// 会話 `conv` を続きから始めるコマンドと環境を作り、PTY ホストが動いているようにする
pub(super) async fn prepare(
    core: &Arc<Core>,
    rec: &SessionRec,
    conv: &str,
    mut at: Place,
    handed: crate::skills::Handed,
    exe: &Path,
) -> Result<Ready> {
    // 2つのタスクを持つタスクリードなら、作業フォルダのほう
    let (sid, cwd) = (rec.id.clone(), PathBuf::from(&rec.cwd));
    match with_tasks(core, move |t| Ok(t.here(&sid, Some(&cwd))?.map(|t| t.id.clone()))).await? {
        Some(t) => at.env.insert(crate::task::TASK_ENV.into(), t),
        None => at.env.remove(crate::task::TASK_ENV),
    };
    let pick = rec.pick.as_ref();
    let who = Who {
        id: &rec.id,
        agent: rec.agent,
        role: rec.role,
        cwd: &rec.cwd,
        model: pick.and_then(|p| p.model_arg()),
        effort: pick.and_then(|p| p.effort.as_deref()),
        prompt: None,
        resume: Some(conv),
        read_only: rec.read_only,
        environment: None,
    };
    let pty_bin = session::find_pty(exe).context("PTY ホスト(garenne-pty)が見つからない")?;
    ready(core, who, at, &handed, exe, &pty_bin).await
}

/// 止まったセッション `was`(止める前の記録)を、同じ ID・同じ会話・同じロールで始めて、記録する。失敗しても繰り返さない。
/// `ended` は、止まったと記録されているはずか(違えば、用意しているあいだに人が止めた)。`failed` は、始められなかったときに言うこと
pub(super) async fn again(
    core: &Arc<Core>,
    was: &SessionRec,
    conv: &str,
    ready: Ready,
    ended: bool,
    failed: &str,
) -> Result<SessionRec> {
    use garenne_pty::proto::Op as PtyOp;
    let id = was.id.clone();
    // 前のものが残っているか、ほかで始まっているなら、自分で続けるようには勧めない(同じ会話を、2つが同時に書かないように)
    // シェルのペインのものは、止まったと記録されていれば、終わっている(残っているのはシェル)
    let going = match was.pane && was.stopped {
        true => Ok(false),
        false => agent_running(core, &SessionRec { stopped: false, ..was.clone() }).await,
    };
    if going.with_context(|| failed.to_string())? {
        bail!("前のプロセスがまだ終わっていないので、始めていない");
    }
    let (sid, started, talk) = (id.clone(), was.started_ms, conv.to_string());
    // ペインのものは `garenne stop` で止められない(止まったという記録は、ラッパーがいなくなったときに付く)
    let halted = move |r: Option<&SessionRec>| r.is_some_and(|r| !r.pane && r.stopped != ended);
    let mine = with_sessions(core, move |s, _| {
        if halted(s.get(&sid)) {
            bail!("用意しているあいだに止められたので、始めていない");
        }
        let same = |r: &SessionRec| r.started_ms == started && r.conversation.as_ref() == Some(&talk);
        Ok(s.get(&sid).is_some_and(same) && s.reserve(&sid))
    });
    if !mine.await? {
        bail!("同じ会話がほかの所で始まったので、始めていない");
    }
    let Ready { spawn, sock, skills } = ready;
    let spawned = async {
        // 待つのを打ち切らない。打ち切って会話の予約を外すと、止まっていた PTY ホストが動き出したときに、同じ会話が2つ動きうる
        let (res, _) = pty_request(core, &sock, spawn).await.context("PTY ホストが起動できなかった")?;
        res.id.context("PTY ホストが ID を返さなかった")
    };
    let pty = match spawned.await {
        Ok(p) => p,
        Err(e) => {
            release_id(core, &id).await?;
            return Err(e.context(failed.to_string()));
        }
    };
    let rec = was.clone().again(pty.clone(), sock.to_string_lossy().into_owned(), conv.to_string(), skills);
    let recorded = with_sessions(core, move |s, _| {
        let mut rec = rec;
        if halted(s.get(&rec.id)) {
            s.release(&rec.id);
            bail!("起動しているあいだに止められた");
        }
        // 止めているあいだに、ほかのメインエージェントが決まっていれば、戻さない
        s.keep_desk(&mut rec);
        s.started(rec.clone())?;
        Ok(rec)
    })
    .await;
    let rec = match recorded {
        Ok(r) => r,
        Err(e) => {
            // 記録できないセッションは、誰も片付けられないので止める
            let _ = pty_request(core, &sock, PtyOp::Kill { id: pty }).await;
            return Err(e.context("起動したセッションを記録せずに止めた").context(failed.to_string()));
        }
    };
    super::adopt::unhold(core, &id).await;
    watch_pty(core, &rec.pty_sock);
    Ok(rec)
}

/// シェルのペインのラッパーが、起動し直して、動き始めるのを待つ
async fn renews(core: &Arc<Core>, rec: &SessionRec) -> Result<Option<String>> {
    let until = tokio::time::Instant::now() + BEGIN;
    loop {
        if get(core, &rec.id).await?.stopped {
            bail!("すぐに終わった");
        }
        // ラッパーが引数を取りに来たあとの状態だけを見る(取りに来たときに、前の状態は消してある)
        let renewed = core.renewed.lock().unwrap_or_else(|e| e.into_inner()).contains(&rec.id);
        let list = if renewed { ask_pty(&rec.pty_sock).await } else { None };
        if let Some(l) = list {
            // ペインごと終わると、ラッパーの知らせが届かないことがある
            match l.iter().find(|i| i.id == rec.pty) {
                Some(i) if i.exit.is_none() && i.status.is_some() => return Ok(None),
                Some(i) if i.exit.is_none() => {}
                _ => bail!("ペインが終わった"),
            }
        }
        if tokio::time::Instant::now() >= until {
            return Ok(Some(if renewed { SLOW } else { STILL }.into()));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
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
                bail!("すぐに終わった");
            }
            None => {}
        }
        if tokio::time::Instant::now() >= until {
            return Ok(Some(SLOW.into()));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_person_ended_is_left_out_of_resuming_all() {
        let new = || SessionRec {
            last_role: Some(Role::Lead),
            ..SessionRec::new("a".into(), session::Agent::Claude, "p".into(), "/s".into(), "/".into())
        };
        let out = |pane, stopped, quit, exit| left_out(&SessionRec { pane, stopped, quit, ..new() }, exit).is_some();
        // サーバーが始めたもの:Mac の再起動で終わった・エラーや TERM で終わった・人が終わらせた・`garenne stop` で止めた
        assert!(![None, Some(1), Some(143)].iter().any(|e| out(false, false, false, *e)));
        assert!(out(false, false, false, Some(0)) && out(false, false, false, Some(130)));
        assert!(out(false, true, false, None));
        // ペインで始めたもの:再起動や、前のバージョンで終わった・人が終わらせた
        assert!(!out(true, true, false, None) && out(true, true, true, None));
        // 人がロールを外した
        assert!(left_out(&SessionRec { last_role: None, ..new() }, None).is_some());
    }
}

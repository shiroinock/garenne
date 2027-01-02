//! タスクへの頼みの振り分け:一覧する・見る・予定の PR・決定。

use super::*;

pub(super) async fn with_tasks<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut crate::task::Tasks) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || {
        let mut t = c.tasks.lock().unwrap_or_else(|e| e.into_inner());
        let before = t.writes();
        let res = f(&mut t);
        // 記録が変わったら、画面に流す一覧(聞いていること)を作り直す
        if t.writes() != before {
            c.touch();
        }
        res
    })
    .await?
}

/// タスクを立てる・一覧する・見る
pub(super) async fn task_op(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    let unchecked = crate::terms::check(&op, &core.data_dir).await?;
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
        Op::Here { ticket } => {
            let me = need_from(&from, "いまいるフォルダのタスクを聞くの")?;
            let t = super::tickets::task_for(core, &me, ticket.as_deref()).await?;
            let hint = super::tickets::which(core, &me, t.as_ref().map(|t| t.id.as_str())).await;
            Ok(Response { hint, ..tasks(t.into_iter().collect()) })
        }
        Op::TaskAct { id, act } => {
            super::tickets::check_folder(core, &from, &id).await?;
            let (act, ticket, hint) = link_act(core, &id, act).await?;
            let hint = super::tickets::both(hint, unchecked.clone());
            use crate::proto::TaskAct::Word;
            let act = match act {
                Word { ask, question, body, .. } => Word { ask, question, body, unchecked },
                a => a,
            };
            let t = task_act(core, &id, act, from).await?;
            Ok(Response { ticket, hint, ..tasks(vec![t]) })
        }
        Op::Decide { task, title, body, scope } => decide(core, task, title, body, scope, from).await,
        Op::Decisions { project, task, grep } => decisions(core, project, task, grep).await,
        op @ Op::TaskNew { .. } => task_new_asked(core, op, from).await,
        _ => unreachable!(),
    }
}

/// PR の予定とワークフローに、どのチケットのものかを付ける
async fn link_act(
    core: &Arc<Core>,
    id: &str,
    mut act: crate::proto::TaskAct,
) -> Result<(crate::proto::TaskAct, Option<String>, Option<String>)> {
    use crate::proto::TaskAct;
    let (mut of, mut hint) = (None, None);
    if let TaskAct::Plan { ticket, .. } | TaskAct::FlowStart { ticket, .. } = &mut act {
        let given = ticket.is_some();
        (of, hint) = super::tickets::link_ticket(core, Some(id), ticket.take()).await?;
        // 1枚だけ受けたチケットが、もう済んでいるなら、続きの PR
        if matches!(act, TaskAct::Plan { .. }) && of.is_none() && hint.is_none() {
            of = super::tickets::sole_done(core, id).await?;
        }
        if let TaskAct::Plan { ticket, .. } | TaskAct::FlowStart { ticket, .. } = &mut act {
            ticket.clone_from(&of);
        }
        if let TaskAct::FlowStart { named, .. } = &mut act {
            *named = given;
        }
    }
    Ok((act, of, hint))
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
    super::tickets::finish_merged(core);
    Ok((rec, errs))
}

/// 聞いたこと `ask` への答えを、種類ごとの頼みに読み替える
fn reply_act(t: &crate::task::TaskRec, ask: &str, choice: &str, text: Option<String>) -> Result<crate::proto::TaskAct> {
    use crate::proto::TaskAct;
    let asks = t.asks();
    let a = asks
        .iter()
        .find(|a| a.id == ask)
        .with_context(|| format!("{ask} は聞いていない(もう答えたか、要らなくなった)。`garenne asks` で見る"))?;
    a.pick(choice, text.as_deref())?;
    if choice == crate::ask::OTHER {
        return Ok(TaskAct::Words { ask: ask.into(), text: text.unwrap_or_default() });
    }
    let pr = ask.rsplit_once("/pr-").and_then(|(_, n)| n.parse().ok());
    Ok(match (choice, pr) {
        ("replace" | "cancel", Some(n)) => TaskAct::Answer { n, replace_with: text },
        (crate::ask::DISCARD, _) => TaskAct::Discard,
        ("keep", _) => TaskAct::Keep,
        ("retry", _) => TaskAct::FlowRetry,
        (crate::ask::ALLOW, _) => TaskAct::FlowAllow,
        ("proceed", _) => TaskAct::FlowProceed,
        ("stop", _) => TaskAct::FlowStop,
        _ => bail!("答え方の分からないもの: {ask} {choice}"),
    })
}

/// 呼び手が、今もタスク `id` に頼めるか。GitHub・git・鍵を待ったあと、変える直前に呼ぶ
pub(super) async fn recheck_caller(core: &Arc<Core>, from: &Option<String>, id: &str) -> Result<()> {
    access::act_on_task(&caller(core, from).await?, &open_task(core, id).await?)
}

/// タスクに頼む(出す予定の PR・完了・片付け)
pub(super) async fn task_act(
    core: &Arc<Core>,
    id: &str,
    act: crate::proto::TaskAct,
    from: Option<String>,
) -> Result<crate::task::TaskRec> {
    task_act_as(core, id, act, crate::task::Answering { by: from, ..Default::default() }).await
}

/// リードが質問の文を書くのを、まだ待つか。書かないまま時間が過ぎたら、本体の文で出す(そのとき画面に流し直す)
async fn left_to_word(core: &Arc<Core>, t: &crate::task::TaskRec, ask: &crate::ask::Ask) -> bool {
    let wait = std::env::var("GARENNE_WORDS_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(2 * 60 * 1000);
    let Some(left) = t.quiet_since(&ask.id).and_then(|at| (at + wait).checked_sub(crate::store::now_ms())) else {
        return false;
    };
    if left == 0 || t.is_worded(&ask.id) || contact_lead(core, t).await.is_none() {
        return false;
    }
    let core = core.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(left + 50)).await;
        core.touch();
    });
    true
}

/// だれも動かないまま、ここまで待ったら窓口を起こす。人に出すのは、そのあと同じだけ待っても動かないとき
pub(super) fn idle_ms() -> u64 {
    std::env::var("GARENNE_IDLE_ASK_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60 * 60 * 1000)
}

/// 長く動かなければ人に出すものか:上限まで落ちて止まったものと、人が文で答えたもの(ほかは、リードに任せたままでよい)
pub(super) fn handed(t: &crate::task::TaskRec, ask: &str) -> bool {
    let limit = t.flow.as_ref().is_some_and(|f| f.at_limit() && ask == crate::ask::flow_id(&t.id, f.asked));
    // 待つことが残っているあいだは、それが済むのを待つ
    t.open_holds().next().is_none() && (limit || t.heard_on(ask).is_some())
}

/// `acted.json` の中身
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Acted {
    /// 本体が動いていた、最後の時刻
    alive: u64,
    /// 本体が止まっていた期間
    downs: Vec<(u64, u64)>,
    /// タスクごとの、セッションが最後に作業していた時刻
    tasks: std::collections::HashMap<String, u64>,
}

/// 覚えておく、止まっていた期間の数
const DOWNS: usize = 200;

/// `since` から `now` までのうち、本体が動いていた時間。止まっていたあいだ(Mac を切っていた夜など)は、だれも動けないので数えない
fn awake(downs: &[(u64, u64)], since: u64, now: u64) -> u64 {
    let down: u64 = downs.iter().map(|(from, to)| (*to).min(now).saturating_sub((*from).max(since))).sum();
    now.saturating_sub(since).saturating_sub(down)
}

fn acted_file(data: &Path) -> PathBuf {
    data.join("acted.json")
}

/// 前の本体が見ていた、最後に作業していた時刻と、本体が止まっていた期間。読めなければ、いままでずっと止まっていたとする
/// (立ち上がったところから数える)
pub(super) fn load_acted(data: &Path) -> (std::collections::HashMap<String, u64>, Vec<(u64, u64)>) {
    let acted: Option<Acted> = std::fs::read(acted_file(data)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let mut acted = acted.unwrap_or_default();
    acted.downs.push((acted.alive, crate::store::now_ms()));
    let old = acted.downs.len().saturating_sub(DOWNS);
    acted.downs.drain(..old);
    (acted.tasks, acted.downs)
}

/// 最後に作業していた時刻と、本体が動いていることを、1分おきに書く(終わったタスクの分は落とす。書けなくても、数え始めがずれるだけ)
pub(super) async fn keep_acted(core: Arc<Core>) {
    let every = std::env::var("GARENNE_ACTED_POLL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60_000);
    let mut failed = false;
    loop {
        tokio::time::sleep(Duration::from_millis(every)).await;
        let open = |t: &mut crate::task::Tasks| {
            Ok(t.all().filter(|t| !t.closed).map(|t| t.id.clone()).collect::<std::collections::HashSet<_>>())
        };
        let Ok(open) = with_tasks(&core, open).await else { continue };
        let tasks = {
            let mut acted = core.acted.lock().unwrap_or_else(|e| e.into_inner());
            acted.retain(|id, _| open.contains(id));
            acted.clone()
        };
        let (file, acted) =
            (acted_file(&core.data_dir), Acted { alive: crate::store::now_ms(), downs: core.downs.clone(), tasks });
        let write = move || {
            let tmp = file.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec(&acted)?)?;
            Ok::<_, anyhow::Error>(crate::discard::swap(&tmp, &file)?)
        };
        let wrote = tokio::task::spawn_blocking(write).await.map_err(anyhow::Error::from).and_then(|r| r);
        if let Err(e) = &wrote
            && !failed
        {
            eprintln!("garenne: タスクが最後に動いた時刻を書けない: {e:#}");
        }
        failed = wrote.is_err();
    }
}

/// タスクのセッション(リードと、リードが立てたもの)の様子。どれかが作業中なら `Acting`、全部が手を止めていると
/// 分かっていれば `Rested`
pub(super) async fn task_state(core: &Arc<Core>, t: &crate::task::TaskRec) -> Doing {
    let mut all = Doing::Rested;
    for id in t.lead.iter().chain(&t.sessions).collect::<std::collections::BTreeSet<_>>() {
        match session_state(core, id).await {
            Doing::Acting => return Doing::Acting,
            Doing::Unknown => all = Doing::Unknown,
            Doing::Rested => {}
        }
    }
    all
}

/// セッションが作業しているか
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Doing {
    Acting,
    /// 手を止めているか、もういない
    Rested,
    /// 状態を知らせないか、許しを待って途中で止まっている
    Unknown,
}

/// 読んでいない知らせがあるだけのもの(読まずに止まっている)は、作業中としない
async fn session_state(core: &Arc<Core>, id: &str) -> Doing {
    if !core.subagents.lock().unwrap_or_else(|e| e.into_inner()).of(id).is_empty() {
        return Doing::Acting;
    }
    let l = id.to_string();
    let rec = match with_sessions(core, move |s, _| Ok(s.get(&l).cloned())).await {
        // つながらない環境のものは、状態が届かないので数えない
        Ok(Some(rec)) if !rec.stopped && rec.cut_off().is_none() => rec,
        Ok(_) => return Doing::Rested,
        Err(_) => return Doing::Unknown,
    };
    if matches!(agent_running(core, &rec).await, Ok(false)) {
        return Doing::Rested;
    }
    match agent_state(&rec).await.as_deref() {
        Some("idle") => Doing::Rested,
        None | Some("blocked") => Doing::Unknown,
        Some(_) => Doing::Acting,
    }
}

/// リードか窓口に渡してある `ask` が、長くだれにも動かされていないなら、最後に動いてからの時間(ミリ秒)。人に出さずに
/// リードに任せたままにしてよいもの(直してやり直せるもの)は、無し
pub(super) async fn left_idle(core: &Arc<Core>, t: &crate::task::TaskRec, ask: &str) -> Option<u64> {
    let since = t.quiet_since(ask).filter(|_| handed(t, ask))?;
    // 待つことが済んだのも、動いたうち(済んだとたんに、長く動いていないことにしない)
    let held = t.holds.iter().filter_map(|h| h.done.as_ref()).map(|d| d.at_ms).max().unwrap_or(0);
    let now = crate::store::now_ms();
    // タスクのセッションが作業中なら、動いている。止まったら、そこから数える
    let acting = task_state(core, t).await == Doing::Acting;
    let seen = {
        let mut acted = core.acted.lock().unwrap_or_else(|e| e.into_inner());
        if acting {
            acted.insert(t.id.clone(), now);
        }
        acted.get(&t.id).copied().unwrap_or(0)
    };
    let since = since.max(held).max(seen);
    if awake(&core.downs, since, now) < idle_ms() {
        return None;
    }
    let dir = PathBuf::from(&t.worktree);
    let at = tokio::task::spawn_blocking(move || crate::worktree::git(&dir, &["log", "-1", "--format=%ct"])).await;
    let at = at.ok().and_then(Result::ok).and_then(|s| s.trim().parse::<u64>().ok()).map_or(0, |s| s * 1000);
    Some(awake(&core.downs, since.max(at), now)).filter(|w| *w >= idle_ms())
}

/// 前に人が文で答えていれば、その文と、そのあと何があったか(伝えたのに、また同じ質問が出たと見えないように)
async fn after_words(t: &crate::task::TaskRec, ask: &str) -> Option<String> {
    let n = |a: &str| a.rsplit_once('-').and_then(|(kind, n)| Some((kind.to_string(), n.parse::<u32>().ok()?)));
    // 聞き直して番号が進んだものにも、前の回に伝えたことを付ける(閉じた PR の番号は、回ではない)
    let next = |h: &crate::task::Heard| {
        !ask.contains("/pr-") && n(ask).zip(n(&h.ask)).is_some_and(|((k, now), (was, old))| k == was && now == old + 1)
    };
    // 始め直したワークフローの質問には、前の作業に言ったことを付けない
    let from = t.flow.as_ref().map_or(0, |f| f.started_ms);
    let old = t.heard.iter().find(|h| h.at_ms >= from && next(h));
    let h = t.heard_of(ask).or(old)?;
    let again = h.ask != ask;
    let (dir, from) = (PathBuf::from(&t.worktree), h.head.clone());
    let count = move || {
        let from = from?;
        crate::worktree::git(&dir, &["rev-list", "--count", &format!("{from}..HEAD")]).ok()?.trim().parse::<u32>().ok()
    };
    let new = tokio::task::spawn_blocking(count).await.ok().flatten();
    let then = match (new, h.back) {
        (Some(n), _) if n > 0 => format!("新しい変更が {n} 件入った"),
        (_, true) if h.reply.is_some() => "変更は入っていないが、返事がある".into(),
        (_, true) => "変更は入っていないが、返事がある(下の見立て)".into(),
        _ if again => "変更は入っていないが、もう一度流して、また止まった".into(),
        _ => "まだだれも動いていない".into(),
    };
    let min = crate::store::now_ms().saturating_sub(h.at_ms) / 60_000;
    let ago = if min < 60 { format!("{min}分前") } else { format!("{}時間前", min / 60) };
    let reply = h.reply.as_ref().map(|r| format!("\n\n返事:\n{r}")).unwrap_or_default();
    Some(format!("{ago}に「{}」と伝えています。そのあと:{then}。{reply}", h.text))
}

/// 人に出す、答えを待っていること(タスクのものを古いタスクから、そのあとにエージェントが聞いたもの)と、まだ人に
/// 出していないこと。タスクの質問を人に見せるかは、ここだけで決める
pub(super) async fn asks(core: &Arc<Core>) -> Result<(Vec<crate::ask::Ask>, Vec<crate::ask::Quiet>)> {
    let mut v = with_tasks(core, |t| Ok(t.all().filter(|t| !t.asks().is_empty()).cloned().collect::<Vec<_>>())).await?;
    v.sort_by_key(|t| t.created_ms);
    let (mut shown, mut quiet) = (Vec::new(), Vec::new());
    for t in v {
        // リードに任せるのは、知らせる先(いなければ窓口)がいるときだけ
        let mut handled = None;
        // 証拠の画像は、名前でなく、そのまま並べて見せる
        let data = core.data_dir.clone();
        let asks = tokio::task::spawn_blocking(move || {
            let show = |e: &crate::verify::Evidence| {
                let name = Path::new(&e.name);
                let ext = name.extension()?.to_str()?.to_ascii_lowercase();
                let image = ["png", "jpg", "jpeg", "gif", "webp", "heic"].contains(&ext.as_str());
                let path = image.then(|| crate::blob::show(&data, &e.blob, name.file_name()?.to_str()?).ok())??;
                path.to_str().map(String::from)
            };
            (t.asks_with(&show), t)
        });
        let (asks, t) = asks.await?;
        for mut ask in asks {
            let why = match t.quiet(&ask.id) {
                Some(why) if why == crate::ask::LEAD || why == crate::ask::REPLY => {
                    if handled.is_none() {
                        handled = Some(contact(core, &t).await.is_some());
                    }
                    let mut keep = handled.unwrap_or_default();
                    if keep && let Some(idle) = left_idle(core, &t, &ask.id).await {
                        keep = idle < 2 * idle_ms();
                    }
                    // 直し終えていて、やり直しを決める窓口がいなければ、人に聞く(直している途中のコミットでは聞かない)
                    if keep
                        && t.flow.as_ref().is_some_and(|f| ask.id == crate::ask::flow_id(&t.id, f.asked))
                        && holder_of(core, crate::session::Role::Desk).await.is_err()
                        && super::flows::fixed_now(core, &t).await.unwrap_or(false)
                        && task_state(core, &t).await == Doing::Rested
                    {
                        keep = false;
                    }
                    keep.then_some(why)
                }
                why => why,
            };
            match why {
                Some(why) => quiet.push(crate::ask::Quiet { ask, why }),
                // 直し終えていて、同じ段をやり直すだけなら、窓口が決める
                None if ask.human
                    && holder_of(core, crate::session::Role::Desk).await.is_ok()
                    && super::flows::new_head(core, &t).await.is_ok_and(|h| h.is_some())
                    && left_idle(core, &t, &ask.id).await.is_none_or(|w| w < 2 * idle_ms()) =>
                {
                    quiet.push(crate::ask::Quiet { ask, why: crate::ask::DESK.into() })
                }
                None if left_to_word(core, &t, &ask).await => {
                    quiet.push(crate::ask::Quiet { ask, why: crate::ask::WORDS.into() })
                }
                None => {
                    // 出すものは、どれも人の番だと見せる(件数と通知にも入る)
                    ask.stuck = !ask.human;
                    // 聞いた commit のあとに進んでいれば、「このまま進める」は断るので、並べない
                    if ask.choices.iter().any(|c| c.key == crate::ask::PROCEED)
                        && let Some(changed) = super::flows::moved(&t).await
                    {
                        ask.choices.retain(|c| c.key != crate::ask::PROCEED);
                        let b = ask.background.take().unwrap_or_default();
                        let note = changed && !b.contains(crate::ask::UNSEEN);
                        ask.background = Some(if note { format!("{}\n\n{b}", crate::ask::UNSEEN) } else { b });
                    }
                    if let Some(s) = after_words(&t, &ask.id).await {
                        let b = ask.background.take().unwrap_or_default();
                        ask.background = Some(format!("{s}\n\n{b}"));
                    }
                    shown.push(ask);
                }
            }
        }
    }
    // エージェントが聞いたものは、聞いた側が今要ると決めて出し、要らなくなれば取り下げる
    shown.extend(open_questions(core).await?.iter().map(|q| q.ask()));
    Ok((named(core, shown).await?, quiet))
}

/// どのリポジトリの、何のチケットの話かを付ける
async fn named(core: &Arc<Core>, asks: Vec<crate::ask::Ask>) -> Result<Vec<crate::ask::Ask>> {
    let repos = with_tasks(core, |t| {
        Ok(t.all().map(|t| (t.id.clone(), t.repo.clone())).collect::<std::collections::HashMap<_, _>>())
    })
    .await?;
    super::tickets::with_tickets(core, move |tickets| {
        Ok(asks
            .into_iter()
            .map(|mut a| {
                let ticket = a.ticket.as_ref().and_then(|id| tickets.get(id).ok());
                let repo = ticket.map(|t| t.repo.clone()).or_else(|| repos.get(a.task.as_ref()?).cloned());
                a.repo = repo.and_then(|r| Some(Path::new(&r).file_name()?.to_str()?.to_string()));
                a.about = ticket.map(|t| t.title.clone()).or(a.about);
                a
            })
            .collect())
    })
    .await
}

/// 画面に流すタスク:開いているものと、終わったがセッションが一覧(`ids`)に残っているもの(古いものから)
pub(super) async fn task_views(
    core: &Arc<Core>,
    ids: std::collections::BTreeSet<String>,
) -> Result<Vec<crate::screen::TaskView>> {
    let mut v = with_tasks(core, move |t| {
        Ok(t.all()
            .filter(|t| !t.closed || t.sessions.iter().any(|s| ids.contains(s)))
            .map(|t| (t.created_ms, crate::screen::TaskView::of(t)))
            .collect::<Vec<_>>())
    })
    .await?;
    v.sort_by_key(|(at, _)| *at);
    let mut v: Vec<_> = v.into_iter().map(|(_, t)| t).collect();
    super::tickets::with_tickets(core, move |all| {
        for k in all.all() {
            let Some(to) = k.assignee() else { continue };
            if let Some(t) = v.iter_mut().find(|t| !t.closed && t.id == to.task) {
                t.tickets.push(k.title.clone());
            }
        }
        Ok(v)
    })
    .await
}

/// 人が画面で、聞いたこと `ask` に答える
pub(super) async fn answer_on_screen(
    core: &Arc<Core>,
    ask: String,
    choice: String,
    text: Option<String>,
    note: Option<String>,
) -> Result<()> {
    let note = crate::ask::check_note(note)?;
    let who = crate::task::Answering { screen: true, note, ..Default::default() };
    let id = match crate::ask::of(&ask) {
        Some(crate::ask::Of::Question) => return answer_question(core, ask, choice, text, who).await,
        Some(crate::ask::Of::Task(id)) => id.to_string(),
        None => bail!("聞かれたことの ID でない: {ask:?}"),
    };
    task_act_as(core, &id, crate::proto::TaskAct::Reply { ask, choice, text, said: None }, who).await.map(drop)
}

/// 人が画面で答えたことのうち、まだ知らせていないものと、知らせた相手が読まないまま宛て先でなくなったものを、
/// リード(いなければ窓口)に知らせる。残らず知らせてあるか(答えはもう記録してあるので、知らせられなければ、
/// ワークフローを進めるときか見張りの次の回にもう一度試す)
pub(super) async fn tell_answers(core: &Arc<Core>, id: &str) -> bool {
    let _one = core.telling.lock().await;
    let i = id.to_string();
    let Ok(Some(t)) = with_tasks(core, move |t| Ok(t.get(&i).cloned())).await else { return false };
    for (n, a) in t.answers.iter().enumerate().filter(|(_, a)| a.to_tell()) {
        if let Some(told) = a.told.clone() {
            let (c, leads) = (core.clone(), t.past_leads.iter().chain(&t.lead).cloned().collect::<Vec<_>>());
            let read = tokio::task::spawn_blocking(move || c.lock().was_read(&told.to, told.upto, &leads));
            // 確かめられなければ、読んだとみなす(同じ答えを、見張りのたびに知らせ直さないように)
            if !matches!(read.await, Ok(Ok(false))) {
                continue;
            }
        }
        let Some(to) = contact(core, &t).await else { return false };
        // 伝えた本人(窓口が人の言葉を伝えた、など)には送り返さない
        if a.told.as_ref().is_some_and(|told| t.reaches(&told.to, &to)) {
            continue;
        }
        if a.by.as_ref() == Some(&to) {
            let (i, told) = (id.to_string(), crate::ask::AnswerTold { to, upto: 0 });
            if with_tasks(core, move |t| t.answer_told(&i, n, told)).await.is_err() {
                return false;
            }
            continue;
        }
        // ひとことのあるものは、人からの知らせとして置く(読む前に、手が空いているとみて片付けないように)
        let from = if a.note.is_some() || a.choice == crate::ask::OTHER { crate::HUMAN } else { crate::TASK_SENDER };
        let body = a.notice(&t.id, &t.title);
        // 文だけの答えは段が動かないので、窓口に届けるなら、起きる種類で送る
        let desk = holder_of(core, crate::session::Role::Desk).await.ok();
        let kind = match a.choice == crate::ask::OTHER && desk.as_ref() == Some(&to) {
            true => crate::proto::Kind::Question,
            false => crate::proto::Kind::Info,
        };
        let upto = match core_notify_as(core, from, to.clone(), kind, body, None).await {
            Ok(st) => st.map_or(0, |s| s.arrived),
            Err(e) => {
                eprintln!("garenne: タスク {id} の答えを {to} に知らせられない: {e:#}");
                return false;
            }
        };
        let (i, told) = (id.to_string(), crate::ask::AnswerTold { to, upto });
        if let Err(e) = with_tasks(core, move |t| t.answer_told(&i, n, told)).await {
            eprintln!("garenne: タスク {id} の答えを知らせたことを書けない: {e:#}");
            return false;
        }
    }
    true
}

const SAY_LAST: &str = "このチケットの PR が、これで最後なら --last、続きがあるなら --more を付ける(最後の PR がマージされたら、本体が\
    チケットを済みにする。あとで変わったら `garenne task pr mark <番号>` で言い直せる)";

/// `task_act` の中身。`who` は頼んだ人(`by` が無ければ人)と、画面で答えたか
async fn task_act_as(
    core: &Arc<Core>,
    id: &str,
    act: crate::proto::TaskAct,
    mut who: crate::task::Answering,
) -> Result<crate::task::TaskRec> {
    use crate::proto::TaskAct;
    let from = who.by.clone();
    let t = open_task(core, id).await?;
    access::act_on_task(&caller(core, &from).await?, &t)?;
    // 聞いたことへの答えは、種類ごとの頼みに読み替える(どの道から答えても、同じ確かめを通るように)
    let act = match act {
        TaskAct::Reply { ask, choice, text, said } => {
            let act = reply_act(&t, &ask, &choice, text)?;
            who.ask = Some(ask);
            who.said = crate::ask::check_note(said)?;
            act
        }
        // 枠を見る前に断る(残った変更が無い、などの関係の無いわけを返さないように)
        TaskAct::LeftRaise { ref ask, .. } if !ask.contains("/left-") && t.heard_on(ask).is_none() => bail!(
            "{ask} は、人に上げるものでない。上げられるのは、止まったワークフロー(flow-)と、片付けで消える変更(left-)。ほかは、タスクリードかメインエージェントが決めてよいか、もう人に出ている"
        ),
        // 人に出すものは、先に、読んで分かる文を書いておく(書く口の無い前の版の CLI からは、本体の文で出す)
        TaskAct::LeftRaise { ref ask, can_word: true, .. } | TaskAct::FlowRaise { ref ask, can_word: true, .. }
            if from.is_some() && t.asks().iter().any(|a| a.id == *ask) && !t.is_worded(ask) =>
        {
            bail!("人に上げる前に、質問の文を書く。{}", crate::ask::how_to_word(ask))
        }
        // どの質問への答えかが分からないと、人が見ていない変更まで捨てうる
        TaskAct::Discard => bail!(
            "捨ててよいかは人が決める。聞いていることを `garenne asks` で見て、その ID に `garenne answer <ID> discard --human \"<人に言われたこと>\"` で答える"
        ),
        act => act,
    };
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
    // 捨ててよいの答えと、それを人に上げるのは、片付けと同じ PR の状態と origin の様子で印を作る(聞き直しと取り直しは、鍵の外で)
    let remotes = match &act {
        TaskAct::Discard | TaskAct::LeftRaise { .. } => {
            let t = refresh_prs(core, id).await?;
            sync_of(&t).await?.remotes
        }
        _ => false,
    };
    // PR の予定を足すのと、マージを見てチケットを済みにするのを、重ねない
    let giving = match &act {
        TaskAct::Plan { .. } | TaskAct::Link { .. } | TaskAct::Mark { .. } => Some(core.giving.lock().await),
        _ => None,
    };
    // 片付けと重ならないよう、枠の鍵を持って変える(片付けが確かめたあとに、予定を足されないように)
    let slots = core.slots.lock().await;
    // GitHub・git・鍵を待つあいだに、呼び手の役が外されたかもしれないので、変える前に確かめ直す
    recheck_caller(core, &from, id).await?;
    let screen = who.screen;
    let flow = act.is_flow();
    let rec = match act {
        act if flow => flow_act(core, &t, act, &from, who).await,
        TaskAct::Plan { title, ticket, on, also, more } => {
            let title = check_title(&title, "PR の題")?;
            if ticket.is_none() && !also.is_empty() {
                bail!("一緒に片付けるチケットは、--ticket を何度か書いて指す");
            }
            for a in &also {
                super::tickets::link_ticket(core, Some(id), Some(a.clone())).await?;
            }
            if ticket.is_some() && more.is_none() {
                bail!("{SAY_LAST}");
            }
            let all: Vec<String> = ticket.iter().chain(&also).cloned().collect();
            let of = crate::task::For { ticket, also, more };
            let rec = with_tasks(core, move |t| t.plan_for(&id2, &title, on, of)).await?;
            super::tickets::reopen(core, all, id.to_string(), from.clone()).await?;
            Ok(rec)
        }
        TaskAct::Mark { n, more } => {
            // 先に担当ありに戻す(あいだで落ちたら、言い直しが無かったことになり、済みに戻る)
            if let Some(p) = t.prs.iter().find(|p| p.n == n).filter(|_| more) {
                let all = p.ticket.iter().chain(&p.also).cloned().collect();
                super::tickets::reopen(core, all, id.to_string(), from.clone()).await?;
            }
            with_tasks(core, move |t| t.mark(&id2, n, more)).await
        }
        TaskAct::WritePr { n, title, body } => {
            let title = title.map(|t| check_title(&t, "PR の題")).transpose()?;
            with_tasks(core, move |t| t.write_pr(&id2, n, title, body)).await
        }
        TaskAct::Link { n, more, .. } => {
            let g = linked.context("PR を聞いていない")?;
            with_tasks(core, move |t| {
                let p = t.get(&id2).and_then(|t| t.prs.iter().find(|p| p.n == n));
                if more.is_none() && p.is_some_and(|p| p.ticket.is_some() && p.more.is_none()) {
                    bail!("{SAY_LAST}");
                }
                let before = p.and_then(|p| p.more);
                // 先に言い直す(あいだで落ちても、マージ済みの PR が、前の言い方のまま済みにならないように)。結び付けられなければ、戻す
                if let Some(more) = more.filter(|_| p.is_some_and(|p| p.url.is_none())) {
                    t.mark(&id2, n, more)?;
                }
                let res = t.link(&id2, n, &g.url, g.state, g.head);
                if let (Err(_), Some(before)) = (&res, before) {
                    t.mark(&id2, n, before)?;
                }
                res
            })
            .await
        }
        TaskAct::LeftRaise { ask, note, .. } if !ask.contains("/left-") => {
            with_tasks(core, move |t| t.reply(&id2, &ask, Some(note))).await
        }
        TaskAct::Words { ask, text } => {
            // 届ける先がいなければ、答えたのに何も起きないので、断る
            if contact(core, &t).await.is_none() {
                bail!(
                    "いまは、タスクリードもメインエージェントも動いていないので、文を届けられない。選んで答えるか、メインエージェントを立ててから送る"
                );
            }
            let dir = PathBuf::from(&t.worktree);
            let head = tokio::task::spawn_blocking(move || crate::worktree::git(&dir, &["rev-parse", "HEAD"])).await?;
            with_tasks(core, move |t| t.words(&id2, &ask, &text, head.ok(), who)).await
        }
        TaskAct::Word { ask, question, body, unchecked } => {
            let of: Vec<String> =
                t.prs.iter().filter_map(|p| p.ticket.clone()).chain(t.flow.and_then(|f| f.ticket)).collect();
            let titles = with_tickets(core, move |ts| {
                Ok(of.iter().filter_map(|k| ts.get(k).ok()).map(|t| t.title.clone()).collect::<Vec<_>>())
            });
            // チケットを読めなくても、文を書くのは止めない
            let titles = titles.await.unwrap_or_default();
            with_tasks(core, move |t| t.word(&id2, crate::task::Worded { ask, question, body }, &titles, unchecked))
                .await
        }
        TaskAct::Hold { why } => with_tasks(core, move |t| t.hold(&id2, &why, from)).await,
        TaskAct::HoldDone { n, note } => {
            let dir = PathBuf::from(&t.worktree);
            let head = tokio::task::spawn_blocking(move || crate::worktree::git(&dir, &["rev-parse", "HEAD"])).await?;
            // 結果を残すなら、どの中身を確かめたのかが要る(違う commit の質問に、断り書き無しで付かないように)
            let head = match head {
                Ok(h) => Some(h),
                Err(e) if note.is_some() => return Err(e.context("どの commit で確かめたのかを読めない")),
                Err(_) => None,
            };
            with_tasks(core, move |t| t.hold_done(&id2, n, note, head, from)).await
        }
        TaskAct::Stack { n, on } => with_tasks(core, move |t| t.stack(&id2, n, on)).await,
        TaskAct::Drop { n } => with_tasks(core, move |t| t.drop_plan(&id2, n)).await,
        TaskAct::Answer { n, replace_with } => {
            let title = replace_with.map(|r| check_title(&r, "置き換え先の PR の題")).transpose()?;
            with_tasks(core, move |t| t.answer(&id2, n, title.as_deref(), who)).await
        }
        TaskAct::Done => with_tasks(core, move |t| t.done(&id2)).await,
        act @ (TaskAct::Discard | TaskAct::LeftRaise { .. }) => {
            let t = open_task(core, id).await?;
            let left = leftovers_of(&t, remotes).await?;
            if left.is_empty() && t.stranded().is_empty() {
                with_tasks(core, move |t| t.left_gone(&id2)).await?;
                bail!("タスク {id} の枠には、捨てる変更が無い");
            }
            let digest = settle_digest(&t, &left);
            // 聞いたときから変わっていれば、今の様子で聞き直す(そのうえで、下で断る。人に古い一覧を見せないように、
            // 上げるときにも見る)
            if t.left.as_ref().is_some_and(|l| l.digest != digest) {
                if !remotes {
                    bail!("origin から取ってこられないので、残った変更が聞いたときのままかを確かめられない");
                }
                note_left(core, id, digest.clone(), left_items(&t, &left), true).await?;
            }
            recheck_caller(core, &from, id).await?;
            with_tasks(core, move |t| match act {
                TaskAct::LeftRaise { ask, note, .. } => t.raise_left(&id2, &ask, Some(note)),
                _ => t.discard(&id2, &digest, who),
            })
            .await
        }
        TaskAct::Keep => with_tasks(core, move |t| t.keep(&id2, who)).await,
        _ => unreachable!(),
    }?;
    drop(slots);
    drop(giving);
    super::tickets::finish_merged(core);
    // 次の段の番より先に、人の答えを知らせる(ひとことを読んでから始められるように)
    if screen || rec.answers.last().is_some_and(|a| a.to_tell() && a.told.is_none()) {
        tell_answers(core, id).await;
    }
    if flow {
        kick_flow(core, rec.id.clone());
    }
    // どのコマンドで答えても、答えが記録に増えていれば窓口にも知らせる
    if rec.answers.len() > t.answers.len()
        && let Some(ask) = rec.answers.last().map(|a| a.ask.clone())
    {
        // 答えを誰に知らせたかは、今の記録で見る(リードがいなければ、もう窓口に届いている)
        let id = id.to_string();
        let t = with_tasks(core, move |t| Ok(t.get(&id).cloned())).await.ok().flatten();
        if let Some((t, a)) = t.as_ref().and_then(|t| Some((t, t.answers.iter().rfind(|a| a.ask == ask)?))) {
            tell_desk(core, a, Some((&t.id, &t.title)), a.told.as_ref().map(|told| told.to.as_str())).await;
        }
    }
    Ok(rec)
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
            Some(l) if t.held(&l.id).is_empty() => t.join(&id2, &l.id, true).map(|_| ()),
            _ if untouched => t.close(&id2, "タスクリードを立てる途中で本体が止まった").map(|_| ()),
            _ => {
                eprintln!("garenne: タスク {id2} のタスクリードが見つからない。タスクリードのいないまま開いておく");
                Ok(())
            }
        })
        .await;
        if let Err(e) = done {
            eprintln!("garenne: タスク {id} を直せない: {e:#}");
        }
    }
}

/// タスクの中から、リードの役に宛てた知らせの宛て先:`me` が入っている開いているタスクの、動いているリード。
/// リードが動いていなければ窓口。タスクに入っていない・`me` がリード自身なら None(役で探す)
pub(super) async fn task_lead_of(
    core: &Arc<Core>,
    me: &str,
    kind: crate::proto::Kind,
    ticket: Option<&str>,
) -> Result<Option<String>> {
    let task = super::tickets::task_for_notice(core, me, kind, ticket).await?;
    // リード自身なら引かない(自分に送らないように。親のタスクのリードへは `--up`)
    let Some(task) = task.filter(|t| t.lead.as_deref() != Some(me)) else { return Ok(None) };
    // リードが動いていなければ窓口に(ほかのタスクのリードに届かないように)
    match contact_lead(core, &task).await {
        Some(l) => Ok(Some(l)),
        None => holder_of(core, crate::session::Role::Desk)
            .await
            .map(Some)
            .with_context(|| format!("タスク {} のタスクリードが動いておらず、メインエージェントも無い", task.id)),
    }
}

/// 決定を記録する
pub(super) async fn decide(
    core: &Arc<Core>,
    task: String,
    title: String,
    body: Option<String>,
    scope: Option<crate::scope::Kind>,
    from: Option<String>,
) -> Result<Response> {
    let me = access::decider(from)?;
    let title = check_title(&title, "決定の要約")?;
    if let Some(b) = &body
        && b.len() > proto::MAX_BODY
    {
        bail!("決定の本文が長すぎる({} バイトまで)", proto::MAX_BODY);
    }
    super::tickets::check_folder(core, &Some(me.clone()), &task).await?;
    let who = caller(core, &Some(me.clone())).await?;
    access::decide(&who, &open_task(core, &task).await?)?;
    let role_name = who.role().map(|r| r.name().to_string());
    let d = with_tasks(core, move |t| t.decide(&task, &title, body, &me, role_name, scope.map(|k| k.name()))).await?;
    let all = with_tasks(core, |t| Ok(t.decisions())).await?;
    let one = all.into_iter().filter(|x| x.decision.id == d.id).collect();
    Ok(Response { ok: true, decisions: Some(one), ..Default::default() })
}

/// 決定を引く
pub(super) async fn decisions(
    core: &Arc<Core>,
    project: Option<String>,
    task: Option<String>,
    grep: Option<String>,
) -> Result<Response> {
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

#[cfg(test)]
mod acted_tests {
    use super::*;

    #[test]
    fn time_while_the_core_is_down_is_not_counted() {
        let (half, hour) = (30 * 60_000, 3_600_000);
        // 23 時から翌朝8時まで止まっていた
        let downs = [(23 * hour, 32 * hour)];
        assert_eq!(awake(&downs, 23 * hour - half, 32 * hour), half);
        // 最後に書いたあと、止まるまでのあいだに始まったもの
        assert_eq!(awake(&downs, 23 * hour + 10_000, 32 * hour + half), half);
        // 立ち上がってから始まったもの
        assert_eq!(awake(&downs, 33 * hour, 34 * hour), hour);
        // 記録が無ければ、立ち上がったところから数える
        assert_eq!(awake(&[(0, 32 * hour)], 5 * hour, 33 * hour), hour);
        // 時計が戻っていても、落ちない
        assert_eq!(awake(&[(50, 40)], 90, 45), 0);
    }
}

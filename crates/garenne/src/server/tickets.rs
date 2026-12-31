//! チケットへの頼み:書く・直す・選ぶ・渡す・済ませる・渡す先を決める材料を集める。

use super::*;
use crate::room::Event;
use crate::scope::{Kind, Level};
use crate::ticket::{
    Assignee, ByPr, Cause, ChangedFile, Fate, Held, LeadView, Leads, Move, OpenPr, Overlap, State, Ticket, TicketAct,
    Tickets,
};

pub(super) async fn with_tickets<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut Tickets) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || f(&mut c.tickets.lock().unwrap_or_else(|e| e.into_inner()))).await?
}

/// いま渡せるチケットの ID
pub(super) async fn ready_ids(core: &Arc<Core>) -> Result<Vec<String>> {
    with_tickets(core, |t| Ok(t.ready().iter().map(|t| t.id.clone()).collect())).await
}

/// タスク `task` の PR・ワークフロー・質問・報告が、どのチケットのものか。指したものがあれば確かめて使い、無ければ、担当している
/// チケットが1枚のときだけ付ける。2枚以上なら付けずに(時刻などから推し量ると間違えるので)、付け方を返す
pub(super) async fn link_ticket(
    core: &Arc<Core>,
    task: Option<&str>,
    wanted: Option<String>,
) -> Result<(Option<String>, Option<String>)> {
    let Some(task) = task.map(str::to_string) else {
        if wanted.is_some() {
            bail!("チケットを指せるのは、タスクの中だけ");
        }
        return Ok((None, None));
    };
    with_tickets(core, move |ts| {
        if let Some(id) = wanted {
            // 渡されたことのあるもの(済んだあとに報告することもある)
            let given = |m: &Move| m.assignee.as_ref().is_some_and(|a| a.task == task);
            if !ts.get(&id)?.moves.iter().any(given) {
                bail!("チケット {id} は、タスク {task} に渡されていない");
            }
            return Ok((Some(id), None));
        }
        let held = ts.held(&task);
        Ok(match held[..] {
            [] => (None, None),
            [t] => (Some(t.id.clone()), None),
            _ => {
                let all: Vec<_> = held.iter().map(|t| format!("{}「{}」", t.id, t.title)).collect();
                let hint = format!(
                    "担当しているチケットが {} 枚あるので、どれのものかを記録していない。次からは --ticket で指す: {}",
                    held.len(),
                    all.join("・")
                );
                (None, Some(hint))
            }
        })
    })
    .await
}

/// セッション `me` の頼みが、どのタスクのことか:`ticket` を指していれば、それを渡されたタスク。無ければ、呼び手のいる
/// フォルダから決める。タスクを2つ持っていて決まらなければ断る
pub(super) async fn task_for(core: &Arc<Core>, me: &str, ticket: Option<&str>) -> Result<Option<crate::task::TaskRec>> {
    let (me2, dir) = (me.to_string(), caller_dir());
    let (held, here) = with_tasks(core, move |t| {
        let held: Vec<_> = t.held(&me2).into_iter().cloned().collect();
        Ok((held, t.here(&me2, dir.as_deref()).map(|t| t.cloned())))
    })
    .await?;
    let Some(ticket) = ticket.map(str::to_string).filter(|_| held.len() > 1 || here.is_err()) else { return here };
    // 今の担当。もう済んだものなら、渡されたことのあるタスク
    let given: Vec<String> = with_tickets(core, move |ts| {
        let t = ts.get(&ticket)?;
        let ever = || t.moves.iter().filter_map(|m| Some(m.assignee.as_ref()?.task.clone())).collect();
        Ok(t.assignee().map_or_else(ever, |a| vec![a.task.clone()]))
    })
    .await?;
    let named: Vec<_> = held.into_iter().filter(|t| given.contains(&t.id)).collect();
    match (<[_; 1]>::try_from(named), here) {
        // チケットは指したものを信じるが、いるフォルダが、もう一方のタスクのものなら、取り違えとみなす
        (Ok([t]), Ok(Some(h))) if h.id != t.id => Err(mixed_up(&t, &h)),
        (Ok([t]), _) => Ok(Some(t)),
        (Err(_), here) => here,
    }
}

fn mixed_up(meant: &crate::task::TaskRec, here: &crate::task::TaskRec) -> anyhow::Error {
    anyhow::anyhow!(
        "取り違えかもしれないので断る。指しているのはタスク {}「{}」だが、いるフォルダはタスク {}「{}」のもの。そのタスクの worktree({})で頼む",
        meant.id,
        meant.title,
        here.id,
        here.title,
        meant.worktree
    )
}

/// ID で指したタスク `id` が、呼び手の持つもう一方のタスクのフォルダから頼まれていれば断る
pub(super) async fn check_folder(core: &Arc<Core>, from: &Option<String>, id: &str) -> Result<()> {
    let (Some(me), Some(dir)) = (from.clone(), caller_dir()) else { return Ok(()) };
    let id = id.to_string();
    with_tasks(core, move |t| {
        let held = t.held(&me);
        let Some(meant) = held.iter().find(|t| t.id == id).filter(|_| held.len() > 1) else { return Ok(()) };
        match t.here(&me, Some(&dir)) {
            Ok(Some(h)) if h.id != meant.id => Err(mixed_up(meant, h)),
            _ => Ok(()),
        }
    })
    .await
}

/// タスクを2つ持つセッション `me` に返す、どちらのこととして扱ったか(1つしか持たなければ無し)。シェルが元のフォルダに戻っていて、
/// つもりと違うほうに付いても、気付けるように
pub(super) async fn which(core: &Arc<Core>, me: &str, task: Option<&str>) -> Option<String> {
    let (me, id) = (me.to_string(), task?.to_string());
    let said = with_tasks(core, move |t| {
        let two = t.held(&me).len() > 1;
        Ok(t.get(&id).filter(|_| two).map(|t| format!("タスク {}「{}」のこととして扱った", t.id, t.title)))
    });
    said.await.ok().flatten()
}

/// 2つの一言を並べる
pub(super) fn both(a: Option<String>, b: Option<String>) -> Option<String> {
    let all: Vec<String> = a.into_iter().chain(b).collect();
    (!all.is_empty()).then(|| all.join("。"))
}

/// 知らせが、どのタスクのことか。ただの知らせは、分からなければ、どのタスクのものともせずに届ける
pub(super) async fn task_for_notice(
    core: &Arc<Core>,
    me: &str,
    kind: crate::proto::Kind,
    ticket: Option<&str>,
) -> Result<Option<crate::task::TaskRec>> {
    match task_for(core, me, ticket).await {
        Err(_) if !kind.needs_session() && ticket.is_none() => Ok(None),
        t => t,
    }
}

/// 知らせが、送り手のどのタスクの、どのチケットのことか
pub(super) async fn link_notice(
    core: &Arc<Core>,
    from: &Option<String>,
    kind: crate::proto::Kind,
    wanted: Option<String>,
) -> Result<(Option<String>, Option<String>, Option<String>)> {
    let task = match from {
        Some(me) => task_for_notice(core, me, kind, wanted.as_deref()).await?.map(|t| t.id),
        None => None,
    };
    let (ticket, hint) = link_ticket(core, task.as_deref(), wanted).await?;
    let which = match from {
        Some(me) => which(core, me, task.as_deref()).await,
        None => None,
    };
    // ただの知らせには、付け方までは言わない
    Ok((task, ticket, both(which, hint.filter(|_| kind.needs_session()))))
}

/// `screen` は、画面からの頼みか(人の頼みとして記録に印を残す)
pub(super) async fn ticket_op(
    core: &Arc<Core>,
    act: TicketAct,
    from: Option<String>,
    screen: bool,
) -> Result<Response> {
    if matches!(act, TicketAct::List | TicketAct::Leads) {
        return change(core, act, from.clone(), caller(core, &from).await?, screen, Origin::default()).await;
    }
    let act = match act {
        TicketAct::Check { id } => return check_conditions(core, id, from).await,
        TicketAct::CloudPrompt { id, said, again } => return ask_cloud(core, id, said, again, None, from).await,
        TicketAct::CloudSent { id, session, branch, said } => {
            let sent = (check_name(session, "セッションの番号")?, check_name(branch, "ブランチの名前")?);
            return ask_cloud(core, id, said, false, Some(sent), from).await;
        }
        act => act,
    };
    // 済みにするチケットは、いま渡されているタスクのもの
    if let TicketAct::Done { id, .. } | TicketAct::DoneByPr { id, .. } = &act
        && let Some(a) = get(core, id).await?.assignee()
    {
        check_folder(core, &from, &a.task).await?;
    }
    if let TicketAct::Order { ids } = act {
        // 渡せるものは変わらないので、窓口は起こさない
        if !caller(core, &from).await?.human() {
            bail!("未着手の並べ替えは、人が画面でする");
        }
        with_tickets(core, move |ts| ts.arrange(ids)).await?;
        core.touch();
        return Ok(Response { ok: true, ..Default::default() });
    }
    // GitHub に聞くのは、鍵の外で先にする
    let merged = match &act {
        TicketAct::DoneByPr { id, pr } => {
            let (who, t) = (caller(core, &from).await?, get(core, id).await?);
            let human = who.human();
            let repo = t.repo.clone();
            with_tasks(core, move |ts| access::finish_by_pr(&who, &t, ts)).await?;
            by_human_if_asked(core, human, &repo).await?;
            Some(merged_pr(core, id, pr.clone()).await?)
        }
        _ => None,
    };
    let act = match (act, merged) {
        (TicketAct::DoneByPr { id, .. }, Some(pr)) => TicketAct::DoneByPr { id, pr },
        (act, _) => act,
    };
    let origin = github_for(core, &act, &from).await?;
    // 変える頼みは1つずつ(渡している途中のチケットを、直したり取りやめたりしないように)
    let _one = core.giving.lock().await;
    ticket_change(core, act, from, screen, origin).await
}

/// 完了条件を origin/main で確かめて、結果を残す。時間がかかるので `giving` の鍵の外で動かし、書く前に、条件が変わっていないかを見る
async fn check_conditions(core: &Arc<Core>, id: String, from: Option<String>) -> Result<Response> {
    access::give_ticket(&caller(core, &from).await?)?;
    let t = get(core, &id).await?;
    let old = t.conditions.context("完了条件が無い")?;
    let mut next = old.clone();
    let next = tokio::task::spawn_blocking(move || -> Result<_> {
        next.check(Path::new(&t.repo))?;
        Ok(next)
    })
    .await??;
    let _one = core.giving.lock().await;
    access::give_ticket(&caller(core, &from).await?)?;
    let checked = with_tickets(core, move |ts| {
        if ts.get(&id)?.conditions.as_ref() != Some(&old) {
            bail!("実行中に完了条件が変わった。確かめ直す")
        }
        ts.conditions(&id, next)
    })
    .await?;
    core.touch();
    checked.require_conditions()?;
    Ok(Response { ok: true, ..Default::default() })
}

/// 「どこでも」を付けるときに残す、origin の GitHub の名前と番号(分からなければ無し)
pub(super) type Origin = (Option<String>, Option<u64>);

/// チケットを変える(`giving` の鍵を持って呼ぶ)。`origin` は、鍵の外で先に聞いたもの([`github_for`])
pub(super) async fn ticket_change(
    core: &Arc<Core>,
    act: TicketAct,
    from: Option<String>,
    screen: bool,
    origin: Origin,
) -> Result<Response> {
    // 役は、待ったあとに見る(待つあいだに、窓口から外れたかもしれないので)
    let who = caller(core, &from).await?;
    let cause = match act {
        TicketAct::Add { .. } => Cause::Written,
        TicketAct::Pick { .. } => Cause::Picked,
        TicketAct::Edit { .. } | TicketAct::CloudBack { .. } => Cause::Edited,
        _ => Cause::Unblocked,
    };
    let done = matches!(act, TicketAct::Done { .. });
    // 人が自分で書いた・選んだものは、待っている場面なので、間を空けずに起こす
    let now = who.human() && matches!(act, TicketAct::Add { .. } | TicketAct::Pick { .. });
    let before = ready_ids(core).await?;
    let by = taker(&who, &from);
    let res = change(core, act, from, who.clone(), screen, origin).await;
    if res.is_ok() {
        // 当てはまらなくなった未依頼のものを、窓口が出す前に取りやめる。新しく出すかは、裏で決める
        if let Err(e) = with_tickets(core, move |ts| ts.drop_turns(&by, &Default::default(), None)).await {
            eprintln!("garenne: クラウドに未依頼のチケットを見直せない: {e:#}");
        }
    }
    // 直したあとの取りやめだけを記録できなかったときも、裏で取りやめる
    core.wake.placing.notify_one();
    core.touch();
    let res = res?;
    // 人が自分で変えたものは、そこまでを見ている。`giving` の鍵のあるうちに付ける(すぐあとのほかの変更まで、読んだとしないように)
    if screen || who.human() {
        for t in res.tickets.iter().flatten() {
            super::questions::touched(core, crate::since::Thing::Ticket(t.id.clone())).await;
        }
    }
    // 窓口が自分で頼んだことでは、窓口を起こさない
    if who.role() != Some(crate::session::Role::Desk) {
        core.wake.note(&before, &ready_ids(core).await?, cause, now, done && !who.human());
    }
    Ok(res)
}

/// チケットを変えて、クラウドに頼むのを取りやめることになったときの、取りやめた者。窓口が変えたのでなければ、窓口に知らせる
fn taker(who: &access::Caller, from: &Option<String>) -> String {
    let desk = from.clone().filter(|_| who.role() == Some(crate::session::Role::Desk));
    desk.unwrap_or_else(|| crate::TASK_SENDER.into())
}

async fn change(
    core: &Arc<Core>,
    act: TicketAct,
    from: Option<String>,
    who: access::Caller,
    screen: bool,
    origin: Origin,
) -> Result<Response> {
    let one = |t: Ticket| Response { ok: true, tickets: Some(vec![t]), ..Default::default() };
    match act {
        TicketAct::Conditions { id, items, human, why } => {
            access::give_ticket(&who)?;
            if human.is_some() && !who.human() {
                bail!("条件なしでの着手を許可できるのは人だけ")
            }
            let conditions = crate::conditions::Conditions::new(items, human, from.clone(), why)?;
            let t = with_tickets(core, move |ts| {
                ts.get(&id)?.check_writer(conditions.by.as_deref())?;
                ts.conditions(&id, Box::new(conditions))
            })
            .await?;
            tell_holder(core, &t, &from, &format!("完了条件が変わった。garenne ticket show {} で確認する", t.id)).await;
            Ok(one(t))
        }
        TicketAct::List => {
            let all = with_tickets(core, |t| Ok(t.all().into_iter().cloned().collect())).await?;
            Ok(Response { ok: true, tickets: Some(all), ..Default::default() })
        }
        TicketAct::Order { .. }
        | TicketAct::Check { .. }
        | TicketAct::CloudPrompt { .. }
        | TicketAct::CloudSent { .. } => unreachable!(),
        TicketAct::Leads => {
            let l = leads(core).await?;
            // 窓口が、これを見て待つと決めることがある
            if who.role() == Some(crate::session::Role::Desk)
                && let Some(room) = &l.room
            {
                told_room(core, crate::session::Agent::Claude, room.open());
            }
            Ok(Response { ok: true, leads: Some(l), ..Default::default() })
        }
        TicketAct::Add { title, short, body, change, cwd, priority, after, said, place } => {
            let said = crate::ask::check_note(said)?;
            let state = access::written(&who, said.as_deref())?;
            if !place.undecided() {
                access::place_ticket(&who, place)?;
            }
            let title = check_title(&title, "チケットの題")?;
            let short = short.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
            short.as_deref().map(crate::ticket::check_short).transpose()?;
            let change = change.map(|c| check_title(&c, CHANGE)).transpose()?;
            if !Path::new(&cwd).is_absolute() {
                bail!("作業フォルダが絶対パスでない: {cwd}");
            }
            let repo = tokio::task::spawn_blocking(move || crate::worktree::Repo::find(Path::new(&cwd))).await??;
            let repo = repo.top.to_string_lossy().into_owned();
            let t = Ticket {
                id: String::new(),
                title,
                short,
                short_auto: false,
                body,
                change,
                repo,
                priority,
                after,
                by: from,
                screen,
                said,
                routine: None,
                spare: None,
                place,
                github: origin.0,
                github_id: origin.1,
                cloud: None,
                stay: None,
                returned: false,
                conditions: None,
                state,
                created_ms: 0,
                moves: Vec::new(),
            };
            let t = with_tickets(core, move |ts| ts.add(t)).await?;
            Ok(Response { placed: Some(t.place), ..one(t) })
        }
        TicketAct::Edit { id, mut edit } => {
            edit.title = edit.title.map(|t| check_title(&t, "チケットの題")).transpose()?;
            edit.short = edit.short.map(|s| s.trim().to_string());
            edit.short.as_deref().filter(|s| !s.is_empty()).map(crate::ticket::check_short).transpose()?;
            // 空なら消す
            edit.change = edit
                .change
                .map(|c| if c.trim().is_empty() { Ok(String::new()) } else { check_title(&c, CHANGE) })
                .transpose()?;
            let taker = taker(&who, &from);
            (edit.github, edit.github_id) = origin;
            let t = with_tickets(core, move |ts| {
                access::edit_ticket(&who, ts.get(&id)?)?;
                edit.place.map(|p| access::place_ticket(&who, p)).transpose()?;
                ts.edit(&taker, &id, edit)
            })
            .await?;
            tell_holder(
                core,
                &t,
                &from,
                &format!("チケット {} が書き直された。`garenne ticket show {}` で読む。", t.id, t.id),
            )
            .await;
            Ok(Response { placed: Some(t.place), ..one(t) })
        }
        TicketAct::Pick { id, said, seen } => {
            let said = crate::ask::check_note(said)?;
            access::ticket_by_human(&who, said.as_deref(), "チケットを未着手にする")?;
            let old = get(core, &id).await?;
            check_seen(&old, seen)?;
            if old.state == State::Todo {
                bail!("チケット {id} は、もう未着手");
            }
            let t = shift(core, &id, Move { screen, ..moved(old.back(), &from, None, said) }).await?;
            tell_holder(
                core,
                &old,
                &from,
                &format!("チケット {id} は、このタスクリードから外れた。手を付けていれば、止めて様子を伝える。"),
            )
            .await;
            Ok(one(t))
        }
        TicketAct::Unpick { id, said, seen } => {
            let said = crate::ask::check_note(said)?;
            access::ticket_by_human(&who, said.as_deref(), "チケットを候補に戻す")?;
            let old = get(core, &id).await?;
            check_seen(&old, seen)?;
            if old.state != State::Todo {
                bail!("候補に戻せるのは未着手のものだけ(チケット {id} は{})", old.state.label());
            }
            shift(core, &id, Move { screen, ..moved(State::Candidate, &from, None, said) }).await.map(one)
        }
        TicketAct::Done { id, why, anyway } => {
            let why = crate::ask::check_note(why)?;
            let old = get(core, &id).await?;
            let task = match old.assignee().map(|a| a.task.clone()) {
                Some(a) => with_tasks(core, move |t| Ok(t.get(&a).cloned())).await?,
                None => None,
            };
            access::finish_ticket(&who, &old, task.as_ref())?;
            // PR を添えずに頼んでも、同じ決まりにする
            if old.state == State::Todo {
                by_human_if_asked(core, who.human(), &old.repo).await?;
            }
            if old.state.closed() {
                bail!("チケット {id} は、もう{}", old.state.label());
            }
            if anyway && !who.human() {
                bail!("片付いていない PR があるのに済みにできるのは、人だけ");
            }
            if !anyway {
                not_open(core, &old).await?;
                if fate_of(core, &id).await? == Fate::More {
                    bail!(
                        "チケット {id} には、PR の続きがあると言ってある。もう無いなら `garenne task pr mark <番号> --last` で言い直す\
                         (最後の PR がマージ済みなら、それで済みになる)。人は、`--anyway` を付ければ、このまま済みにできる"
                    );
                }
            }
            if why.is_none() && !who.human() {
                bail!(
                    "何を根拠に済んだとするかを、1行で添える(--why)。PR を出した仕事なら、最後の PR がマージされたときに本体が済みにするので、\
                     頼まなくてよい(最後かは `garenne task pr mark <番号> --last` で言う)"
                );
            }
            shift(core, &id, moved(State::Done, &from, why, None)).await.map(one)
        }
        TicketAct::DoneByPr { id, pr } => {
            let old = get(core, &id).await?;
            let (t, human) = (old.clone(), who.human());
            not_open(core, &old).await?;
            with_tasks(core, move |ts| access::finish_by_pr(&who, &t, ts)).await?;
            // GitHub に聞いているあいだに、人が表を変えたかもしれない
            by_human_if_asked(core, human, &old.repo).await?;
            // 窓口が替わると、前の窓口が誰だったかは名簿から分からなくなるので、そのときの呼び名を書いておく
            let by = Names::load(core).await?.who(from.as_deref());
            let why = Some(format!("マージ済みの PR で片付いていたと、{by}が付けた:{pr}"));
            let by_pr = Some(ByPr { url: pr, was: old.state });
            shift(core, &id, Move { by_pr, ..moved(State::Done, &from, why, None) }).await.map(one)
        }
        TicketAct::Cancel { id, said, seen } => {
            let said = crate::ask::check_note(said)?;
            let old = get(core, &id).await?;
            access::cancel_ticket(&who, &old, said.as_deref())?;
            check_seen(&old, seen)?;
            if old.state.closed() {
                bail!("チケット {id} は、もう{}", old.state.label());
            }
            let t = shift(core, &id, Move { screen, ..moved(State::Cancelled, &from, None, said) }).await?;
            tell_holder(
                core,
                &old,
                &from,
                &format!("チケット {id} は取りやめになった。手を付けていれば、止めて様子を伝える。"),
            )
            .await;
            Ok(one(t))
        }
        TicketAct::CloudBack { id, why } => {
            access::cloud_ticket(&who)?;
            let why = crate::ask::check_note(Some(why))?.context("手元に戻すわけを、1行で書く(--why)")?;
            let back = with_tickets(core, move |ts| {
                let handed = ts.get(&id)?.asked();
                ts.bring_back(&id, from, why).map(|(t, session)| (t, session, handed))
            });
            let (t, let_go, handed) = back.await?;
            // 立てたあと、番号を書く前に戻すと、止めるものが分からないまま、手元でも始まる
            let hint = (handed && let_go.is_none()).then(|| {
                "頼む文は、もう渡してある。その文でクラウドのセッションを立てていれば、手元と二重になるので、先に止める".into()
            });
            Ok(Response { let_go, hint, ..one(t) })
        }
        TicketAct::Give { id, task, why, said } => {
            let (why, said) = (reason(why)?, crate::ask::check_note(said)?);
            let (old, asked) = givable(core, &who, &id, said.as_deref()).await?;
            if old.assignee().is_some_and(|a| a.task == task) {
                bail!("チケット {id} は、もうタスク {task} が抱えている");
            }
            let t = open_task(core, &task).await?;
            if t.repo != old.repo {
                bail!("チケット {id} のリポジトリ({})と、タスク {task} のリポジトリ({})が違う", old.repo, t.repo);
            }
            if t.done {
                bail!("タスク {task} はもう完了と決めてあり、PR を足せないので、続けて頼めない");
            }
            let Some(lead) = contact_lead(core, &t).await else {
                bail!("タスク {task} のタスクリードが動いていないので、続けて頼めない");
            };
            if let Some(a) = old.spare.filter(|_| said.is_none() || asked) {
                let of = |r: &crate::session::SessionRec| r.agent;
                let lead_agent = core.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(&lead).map(of);
                if lead_agent != Some(a) {
                    // 着手の許しとして使った言葉を、もう一度添えても通らないので、案内を分ける
                    let how = match asked {
                        true => "添えた言葉は、着手やタスクリードの変更をしてよいという許しとしてだけ扱う(任せる範囲の表)。それでもこのタスクリードに\
                                 渡すなら、人がセッションの外のターミナルで、`--human` に一言を添えて流す"
                            .to_string(),
                        false => "人がそれでよいと言ったら、その言葉を --human に添える".to_string(),
                    };
                    bail!(
                        "チケット {id} は {0} の余った枠で始めるもので、タスク {task} のタスクリードは {0} でない。新しいタスクリードを立てる\
                         (`garenne ticket start`)。{how}",
                        a.name()
                    );
                }
            }
            old.check_worker(&lead)?;
            // 先に記録する(届いたのに、誰の担当でもないままにしないように)。届けられなければ、元に戻す
            let to = Assignee { task: task.clone(), lead: Some(lead.clone()), added: true };
            let mut m = moved(State::Assigned, &from, Some(why.clone()), said);
            m.assignee = Some(to);
            let t = shift(core, &id, m).await?;
            let body = format!(
                "{}\n今の仕事の切りがよいところで始める。ほかのチケットも担当しているあいだは、\
                 PR の予定・ワークフロー・質問・報告に `--ticket {id}` を付ける。",
                brief(&t, &why)
            );
            if let Err(e) = send_as(core, &from, &lead, body).await {
                let why = Some("タスクリードに知らせられなかった".into());
                let mut m = moved(old.state, &Some(crate::TASK_SENDER.into()), why, None);
                m.assignee = old.assignee().cloned();
                shift(core, &id, m).await?;
                return Err(e.context(format!("{lead} に知らせられないので、チケット {id} は渡していない")));
            }
            tell_holder(
                core,
                &old,
                &from,
                &format!("チケット {id} は、タスク {task} に移った。手を付けていれば、止めて様子を伝える。"),
            )
            .await;
            Ok(Response { session: Some(lead), ..one(t) })
        }
        TicketAct::Take { id, why, said, base, name } => {
            let (why, said) = (reason(why)?, crate::ask::check_note(said)?);
            let me = from.clone().context("もう1つのタスクとして始められるのは、タスクリードだけ")?;
            let (old, waiting) = {
                let i = id.clone();
                with_tickets(core, move |ts| ts.get(&i).map(|t| (t.clone(), ts.waiting(t)))).await?
            };
            let (w, k) = (who.clone(), old.clone());
            with_tasks(core, move |t| access::take_ticket(&w, &k, t)).await?;
            // 未着手は人が着手してよいと言ったものだけだが、前の版から移し損ねたものを始めないように、記録も見る
            if old.state != State::Todo || !old.allowed() {
                bail!(
                    "自分で始められるのは、人が着手してよいと言った未着手のチケットだけ(チケット {id} は{})",
                    if old.state == State::Todo { "、人の言葉が記録に無い" } else { old.state.label() }
                );
            }
            not_in_cloud(&old)?;
            if !waiting.is_empty() {
                bail!("チケット {id} の前に済ませるものが残っている: {}", waiting.join("・"));
            }
            old.require_conditions()?;
            old.check_worker(&me)?;
            let me2 = me.clone();
            let agent = with_sessions(core, move |s, _| Ok(s.get(&me2).map(|r| r.agent))).await?;
            let agent = agent.with_context(|| format!("{me} の記録が無い"))?;
            if let Some(a) = old.spare.filter(|a| *a != agent) {
                bail!("チケット {id} は {} の余った枠で始めるもの", a.name());
            }
            if scope_of(core, Kind::StartTodo, &old.repo).await? == Level::Ask {
                bail!(
                    "任せる範囲の表で、未着手のものを始める前に人に聞くことにしてあるので、タスクリードが自分では始められない。メインエージェントに上げる"
                );
            }
            // 新しいリードと同じ見方で、余裕を見る
            let look = check_room(core, agent, Some(&id), said.is_some(), None, Some(&me)).await?;
            let plan = super::task_new::Plan {
                title: old.title.clone(),
                body: Some(brief(&old, &why)),
                cwd: old.repo.clone(),
                base,
                name,
                take: Some(old.clone()),
            };
            let task = super::task_new::make_task(core, plan, &from).await?.id;
            let (t2, me2) = (task.clone(), me.clone());
            let rec = match with_tasks(core, move |t| t.take(&t2, &me2)).await {
                Ok(r) => r,
                Err(e) => {
                    let why = format!("タスクリードに持たせられなかった: {e:#}");
                    let _ = with_tasks(core, move |t| t.close(&task, &why)).await;
                    return Err(e);
                }
            };
            if let Some(look) = look {
                let ev =
                    Event::Started { task: rec.id.clone(), ticket: Some(id.clone()), human: !look.open(), taken: true };
                keep_look(core, ev, look).await;
            }
            let mut m = moved(State::Assigned, &from, Some(why), said);
            m.assignee = Some(Assignee { task: rec.id.clone(), lead: Some(me), added: false });
            let t = shift(core, &id, m)
                .await
                .with_context(|| format!("タスク {} は始めたが、チケット {id} のタスクリードを記録できない", rec.id))?;
            Ok(Response { tasks: Some(vec![rec]), ..one(t) })
        }
        TicketAct::Start { id, why, said, base, name, agent, named, model, effort, env, cols, rows } => {
            let (why, said) = (reason(why)?, crate::ask::check_note(said)?);
            let (old, asked) = givable(core, &who, &id, said.as_deref()).await?;
            // 添えた言葉がほかの許しなら、余裕が無くても始めてよいとはみなさない
            let assigned = old.state == State::Assigned;
            let spent = if asked {
                let pick = if assigned {
                    format!("`garenne ticket pick {id}` でタスクリードを外してから、")
                } else {
                    String::new()
                };
                Some(format!(
                    "添えた言葉は、着手やタスクリードの変更をしてよいという許しとしてだけ扱う(任せる範囲の表)。空くのを待つか、余裕が無い\
                     ことを人に伝え、人がそれでも始めるなら、セッションの外のターミナルで、{pick}`garenne ticket start {id} --why \
                     <理由> --human <一言>` を流してもらう"
                ))
            } else {
                assigned.then(|| {
                    format!(
                        "人がそれでも始めてよいと言ったら、先に `garenne ticket pick {id}` でタスクリードを外し、その言葉を --human に\
                         添えて、もう一度頼む"
                    )
                })
            };
            let look = check_room(core, agent, Some(&id), said.is_some(), spent, None).await?;
            let op = Op::TaskNew {
                title: old.title.clone(),
                body: Some(brief(&old, &why)),
                cwd: old.repo.clone(),
                base,
                name,
                agent,
                named,
                model,
                effort,
                env,
                cols,
                rows,
                said: None,
            };
            let res = task_new(core, op, from.clone()).await?;
            let task = res.tasks.as_ref().and_then(|v| v.first()).context("タスクが返らなかった")?.id.clone();
            if let Some(look) = look {
                let ev =
                    Event::Started { task: task.clone(), ticket: Some(id.clone()), human: !look.open(), taken: false };
                keep_look(core, ev, look).await;
            }
            let mut m = moved(State::Assigned, &from, Some(why), said);
            m.assignee = Some(Assignee { task: task.clone(), lead: res.session.clone(), added: false });
            let t = shift(core, &id, m)
                .await
                .with_context(|| format!("タスク {task} は立てたが、チケット {id} のタスクリードを記録できない"))?;
            tell_holder(
                core,
                &old,
                &from,
                &format!("チケット {id} は、タスク {task} に移った。手を付けていれば、止めて様子を伝える。"),
            )
            .await;
            // 担当を記録する前に始まっていたら、そのときは頼んだ人を見つけられていないので、ここで知らせる
            if let Some(lead) = res.session.clone() {
                let id = lead.clone();
                if with_sessions(core, move |s, _| Ok(s.get(&id).is_some_and(|r| r.stage.is_none()))).await? {
                    tell_begun(core, &lead).await;
                }
            }
            let stage = stage_of(core, res.session.as_deref()).await;
            Ok(Response { tickets: Some(vec![t]), stage, ..res })
        }
    }
}

/// セッション `id` が動いていて、まだ最初の頼みを受け取っていないなら、その段
pub(super) async fn stage_of(core: &Arc<Core>, id: Option<&str>) -> Option<crate::session::Stage> {
    let id = id?.to_string();
    let rec = with_sessions(core, move |s, _| Ok(s.get(&id).cloned())).await.ok()??;
    let stage = rec.stage?;
    // 始まる前に終わったものは、待っても始まらない
    agent_running(core, &rec).await.unwrap_or(true).then_some(stage)
}

/// リード `lead` が最初の頼みを受け取ったことを、チケットを渡したセッションに、チケットごとに1回だけ知らせる(人が画面や外の
/// ターミナルで始めたものは、一覧に出るので知らせない)
pub(super) async fn tell_begun(core: &Arc<Core>, lead: &str) {
    let me = lead.to_string();
    let given = with_tickets(core, move |ts| {
        let mine = |t: &&Ticket| t.assignee().is_some_and(|a| a.lead.as_ref() == Some(&me));
        let by = |t: &Ticket| Some((t.moves.last()?.by.clone()?, t.id.clone(), t.title.clone()));
        Ok(ts.all().into_iter().filter(mine).filter_map(by).collect::<Vec<_>>())
    })
    .await;
    for (by, ticket, title) in given.unwrap_or_default() {
        if by == lead || by == crate::TASK_SENDER {
            continue;
        }
        let body = format!("「{title}」のタスクリードが、最初の頼みを受け取って始まった。");
        if let Err(e) = super::deliver::core_notify_once(
            core,
            &by,
            crate::proto::Kind::Info,
            body,
            format!("begun:{lead}:{ticket}"),
        )
        .await
        {
            eprintln!("garenne: タスクリードが始まったことを {by} に知らせられない: {e:#}");
        }
    }
}

/// まだ始めていないものを済みにするのを、任せる範囲の表で、必ず人に聞くことにしてあれば断る
async fn by_human_if_asked(core: &Arc<Core>, human: bool, repo: &str) -> Result<()> {
    if !human && scope_of(core, Kind::DoneByPr, repo).await? == Level::Ask {
        bail!("任せる範囲の表で、まだ始めていないものを済みにするのは、必ず人に聞くことにしてある。人に頼む");
    }
    Ok(())
}

/// 頼んだ人が見ていた様子から変わっていれば断る(候補のつもりで、もう渡したものの担当を外さないように)
fn check_seen(t: &Ticket, seen: Option<State>) -> Result<()> {
    if seen.is_some_and(|s| s != t.state) {
        bail!("「{}」は、もう{}になっている。見直してから、もう一度選ぶ", t.title, t.state.label());
    }
    Ok(())
}

async fn get(core: &Arc<Core>, id: &str) -> Result<Ticket> {
    let id = id.to_string();
    with_tickets(core, move |t| t.get(&id).cloned()).await
}

async fn shift(core: &Arc<Core>, id: &str, m: Move) -> Result<Ticket> {
    let key = id.to_string();
    let (old, now) = with_tickets(core, move |t| {
        let old = t.get(&key)?.clone();
        Ok((old, t.shift(&key, m)?))
    })
    .await?;
    // 動いたすぐあとに書く(担当に知らせるのを待つあいだに、マージされないように)
    let state = now.state;
    with_tasks(core, move |t| crate::recall::by_ticket(t, &old, state)).await?;
    Ok(now)
}

fn moved(to: State, by: &Option<String>, why: Option<String>, said: Option<String>) -> Move {
    Move { to, by: by.clone(), screen: false, why, said, assignee: None, by_pr: None, merged: Vec::new(), at_ms: 0 }
}

fn reason(why: String) -> Result<String> {
    crate::ask::check_note(Some(why))?.context("渡す先を選んだ理由を、1行で書く(--why)")
}

/// チケットのリポジトリの、マージ済みの PR か。`gh` が返した URL を返す
async fn merged_pr(core: &Arc<Core>, id: &str, pr: String) -> Result<String> {
    let repo = PathBuf::from(get(core, id).await?.repo);
    tokio::task::spawn_blocking(move || {
        if !pr.contains("/pull/") {
            bail!("PR は URL で指す(https://github.com/<持ち主>/<リポジトリ>/pull/<番号>)");
        }
        let got = crate::worktree::gh_pr(&repo, &pr)?;
        crate::worktree::check_same_repo(&repo, &got.url)?;
        if got.state != crate::task::PrState::Merged {
            bail!("{} は、まだマージされていない。マージされてから済みにする", got.url);
        }
        Ok(got.url)
    })
    .await?
}

/// 「どこでも」を付ける頼み `act` で、チケットに残す GitHub のリポジトリ(github.com のものでないか、聞けなければ無し。付け直すまで、クラウドには
/// 頼まない)
async fn github_for(core: &Arc<Core>, act: &TicketAct, from: &Option<String>) -> Result<Origin> {
    use crate::cloud::Where::Anywhere;
    let dir = match act {
        TicketAct::Add { cwd, place: Anywhere, .. } => PathBuf::from(cwd),
        TicketAct::Edit { id, edit } if edit.place == Some(Anywhere) => PathBuf::from(get(core, id).await?.repo),
        _ => return Ok(Origin::default()),
    };
    access::place_ticket(&caller(core, from).await?, Anywhere)?;
    let look = move || {
        let name = crate::github::on_github(&dir).ok();
        let id = name.as_deref().and_then(|n| Some(crate::github::identify(&dir, n).ok()?.0));
        (name, id)
    };
    Ok(tokio::task::spawn_blocking(look).await?)
}

/// `Ticket::change` の、断るときの呼び名
const CHANGE: &str = "人にとって何が変わるかの文";

/// 渡してよいチケットか。始める前に人に聞くことにしてある(任せる範囲の表)か、も返す(人からの頼みなら、聞かない)
async fn givable(core: &Arc<Core>, who: &access::Caller, id: &str, said: Option<&str>) -> Result<(Ticket, bool)> {
    access::give_ticket(who)?;
    let i = id.to_string();
    let (t, waiting) = with_tickets(core, move |ts| {
        let t = ts.get(&i)?;
        Ok((t.clone(), ts.waiting(t)))
    })
    .await?;
    // 終わったものに、クラウドから戻すことを案内しても、通らない
    if t.state.closed() {
        bail!("チケット {id} は、もう{}", t.state.label());
    }
    not_in_cloud(&t)?;
    let asked = !who.human() && scope_of(core, Kind::StartTodo, &t.repo).await? == Level::Ask;
    match t.state {
        State::Todo if asked => {
            access::ticket_by_human(who, said, "未着手のものを始める(任せる範囲の表で、必ず人に聞くことにしてある)")?
        }
        State::Todo => {}
        State::Assigned => access::ticket_by_human(who, said, "タスクリードを変える")?,
        State::Candidate => bail!("チケット {id} は候補。人が選ぶ(`garenne ticket pick`)まで渡せない"),
        State::Done | State::Cancelled => unreachable!(),
    }
    if !waiting.is_empty() {
        bail!("チケット {id} の前に済ませるものが残っている: {}", waiting.join("・"));
    }
    if t.state != State::Assigned || t.conditions.is_some() {
        t.require_conditions()?;
    }
    Ok((t, asked))
}

/// クラウドに未依頼か、出してあるものを、手元のリードに渡さない
fn not_in_cloud(t: &Ticket) -> Result<()> {
    let Some(o) = &t.cloud else { return Ok(()) };
    let now = match &o.ran.sent {
        _ if o.turn() => "クラウドに未依頼(これから頼む)な",
        Some(_) => "クラウドに依頼済みな",
        None => "クラウドに頼む文を渡した(セッションの番号は、まだ書かれていない)",
    };
    bail!(
        "チケット {0} は、{now}ので、手元のタスクリードには渡せない。手元でするなら、先に `garenne ticket cloud {0} --back --why <わけ>` で戻す",
        t.id
    );
}

/// 外で付いた番号や名前。空白を含まない1行にする
fn check_name(s: String, what: &str) -> Result<String> {
    let s = check_title(&s, what)?;
    if s.starts_with('-') || s.contains(char::is_whitespace) {
        bail!("{what}に、空白は使えず、「-」で始められない");
    }
    Ok(s)
}

/// リードに渡す文
fn brief(t: &Ticket, why: &str) -> String {
    let mut s = format!("チケット {}「{}」を頼む(優先度 {})。\n選んだ理由: {why}\n", t.id, t.title, t.priority.label());
    if let Some(b) = &t.body {
        s.push_str(&format!("\n{b}\n"));
    }
    s.push_str(&format!(
        "\nPR を出すなら `garenne task pr plan` で予定に足し、これで最後なら `--last`、続きがあるなら `--more` を付ける。最後の PR が\
         マージされたら、本体がこのチケットを済みにする(自分では済みにしない)。PR の無い仕事なら、済んだら \
         `garenne ticket done {} --why <何を根拠に済んだとするか>` で伝える。",
        t.id
    ));
    s
}

/// 頼んだ人を送り手にして知らせる(本体からの知らせにすると、見張りが、読む前のタスクを片付けうるので)
async fn send_as(core: &Arc<Core>, from: &Option<String>, to: &str, body: String) -> Result<()> {
    let from = from.as_deref().unwrap_or(crate::HUMAN);
    core_notify_as(core, from, to.into(), crate::proto::Kind::Info, body, None).await.map(drop)
}

/// 担当のリードが動いていて、頼んだ本人でなければ、チケットが変わったことを知らせる
async fn tell_holder(core: &Arc<Core>, t: &Ticket, from: &Option<String>, body: &str) {
    let Some(task) = t.assignee().map(|a| a.task.clone()) else { return };
    let Ok(Some(task)) = with_tasks(core, move |ts| Ok(ts.get(&task).filter(|t| !t.closed).cloned())).await else {
        return;
    };
    let Some(lead) = contact_lead(core, &task).await.filter(|l| Some(l) != from.as_ref()) else { return };
    if let Err(e) = send_as(core, from, &lead, body.into()).await {
        eprintln!("garenne: チケット {} のことを {lead} に知らせられない: {e:#}", t.id);
    }
}

pub(super) async fn open_tasks(core: &Arc<Core>) -> Result<Vec<crate::task::TaskRec>> {
    let mut v = with_tasks(core, |t| Ok(t.all().filter(|t| !t.closed).cloned().collect::<Vec<_>>())).await?;
    v.sort_by_key(|t| t.created_ms);
    Ok(v)
}

/// 渡す先を決める材料を集める
async fn leads(core: &Arc<Core>) -> Result<Leads> {
    let max = crate::room::Settings::load()?.max_leads;
    let mut tasks = Vec::new();
    for t in open_tasks(core).await? {
        let running = contact_lead(core, &t).await.is_some();
        let stage = if running { stage_of(core, t.lead.as_deref()).await } else { None };
        let (c, lead) = (core.clone(), t.lead.clone());
        let (dir, start) = (t.worktree.clone(), t.start.clone());
        let (unread, files) = tokio::task::spawn_blocking(move || {
            let st = lead.and_then(|l| c.lock().status(&l).ok());
            (st.map_or(0, |s| s.arrived - s.read - s.given), changed(Path::new(&dir), &start))
        })
        .await?;
        let (files, files_error) = match files {
            Ok(f) => (f, None),
            Err(e) => (Vec::new(), Some(format!("{e:#}"))),
        };
        let id = t.id.clone();
        let tickets = with_tickets(core, move |ts| {
            let held = |t: &Ticket| Held { id: t.id.clone(), title: t.title.clone(), priority: t.priority };
            Ok(ts.held(&id).into_iter().map(held).collect())
        })
        .await?;
        tasks.push(LeadView {
            free: running && stage.is_none() && !task_busy(core, &t).await,
            running,
            stage,
            unread,
            tickets,
            files,
            files_error,
            prs: t
                .prs
                .iter()
                .filter(|p| p.state == crate::task::PrState::Open)
                .filter_map(|p| Some(OpenPr { title: p.title.clone(), url: p.url.clone()? }))
                .collect(),
            task: t.id,
            title: t.title,
            repo: t.repo,
            branch: t.branch,
            lead: t.lead,
        });
    }
    let list = |v: Vec<&Ticket>| v.into_iter().cloned().collect::<Vec<_>>();
    let (ready, cloud) = with_tickets(core, move |t| Ok((list(t.ready()), list(t.unsent())))).await?;
    let mut overlaps = Vec::new();
    for r in &ready {
        let text = format!("{}\n{}", r.title, r.body.as_deref().unwrap_or(""));
        for t in tasks.iter().filter(|t| t.repo == r.repo) {
            let files = t.files.iter().filter(|f| crate::ticket::mentions(&text, &f.path));
            let files: Vec<_> = files.map(|f| f.path.clone()).collect();
            if !files.is_empty() {
                overlaps.push(Overlap { ticket: r.id.clone(), task: t.task.clone(), files });
            }
        }
    }
    let room = Some(look_room(core, crate::session::Agent::Claude).await?);
    // タスクを2つ持つリードも、1人と数える
    let running = tasks.iter().filter(|t| t.running).filter_map(|t| t.lead.as_ref());
    let running = running.collect::<std::collections::BTreeSet<_>>().len() as u32;
    Ok(Leads { max, running, tasks, ready, room, overlaps, cloud })
}

/// 分けた元 `start` から、ブランチで変えているファイル
fn changed(dir: &Path, start: &str) -> Result<Vec<ChangedFile>> {
    use crate::worktree::{changed_files, git, uncommitted_files};
    let base = git(dir, &["merge-base", start, "HEAD"])?;
    let mut all: std::collections::BTreeMap<String, (bool, bool)> = Default::default();
    for f in changed_files(dir, &base, "HEAD")? {
        all.entry(f.to_string_lossy().into_owned()).or_default().0 = true;
    }
    for f in uncommitted_files(dir)? {
        all.entry(f.to_string_lossy().into_owned()).or_default().1 = true;
    }
    Ok(all.into_iter().map(|(path, (committed, uncommitted))| ChangedFile { path, committed, uncommitted }).collect())
}

/// 終わったタスクの担当のままのチケットを片付ける:そのチケットのために立てて、マージされた PR があるか完了と決めたタスク
/// なら済み、ほか(取りやめた、あとから渡した、など)なら未着手(人が着手してよいと言った記録が無ければ候補)に戻す
/// `closed` は、窓口でない誰かか本体がタスクを片付けたところか(枠が空いたので、渡せるチケットがあれば窓口を起こす)
pub(super) async fn settle_tickets(core: &Arc<Core>, closed: bool) {
    let settle = async {
        let held = with_tickets(core, |t| {
            let held = |t: &&Ticket| t.assignee().map(|a| (t.id.clone(), a.task.clone(), a.added));
            Ok(t.all().iter().filter_map(held).collect::<Vec<_>>())
        })
        .await?;
        let before = ready_ids(core).await?;
        // 取りやめて戻ったもの。これだけでは起こさない(やめたばかりの作業を、また勧めないように)
        let mut returned = Vec::new();
        for (id, task, added) in held {
            let fate = fate_of(core, &id).await?;
            let tk = task.clone();
            let Some(t) = with_tasks(core, move |t| Ok(t.get(&tk).filter(|t| t.closed).cloned())).await? else {
                continue;
            };
            // あとから渡したものは、マージされた PR が渡す前の仕事のものかもしれないので、伝えられていなければ済みにしない
            // PR の様子から分かるなら、それで決める
            let finished = match &fate {
                Fate::Finished(_) => true,
                Fate::More | Fate::Open(_) => false,
                _ => !added && (t.done || t.prs.iter().any(|p| p.state == crate::task::PrState::Merged)),
            };
            let merged = if let Fate::Finished(urls) = fate { urls } else { Vec::new() };
            if !finished {
                returned.push(id.clone());
            }
            let why = format!("タスク {task} が終わった({})", t.closed_reason.as_deref().unwrap_or("-"));
            with_tickets(core, move |ts| {
                // 調べるあいだに渡し直されていれば、触らない
                let t = ts.get(&id)?;
                if t.assignee().is_some_and(|a| a.task == task) {
                    let back = if t.allowed() { State::Todo } else { State::Candidate };
                    let to = if finished { State::Done } else { back };
                    ts.shift(&id, Move { merged, ..moved(to, &Some(crate::TASK_SENDER.into()), Some(why), None) })?;
                }
                Ok(())
            })
            .await?;
            core.touch();
        }
        if closed {
            let mut ready = ready_ids(core).await?;
            ready.retain(|id| !returned.contains(id));
            core.wake.note(&before, &ready, Cause::Unblocked, false, true);
        }
        anyhow::Ok(())
    };
    if let Err(e) = settle.await {
        eprintln!("garenne: 終わったタスクのチケットを片付けられない: {e:#}");
    }
}

/// チケット `id` の PR の様子。どのチケットのものか書いてない PR は、担当のタスクが受けたチケットが1枚だけなら、そのチケットのものと
/// する(看板の札と同じ。推し量らない)
async fn fate_of(core: &Arc<Core>, id: &str) -> Result<Fate> {
    let i = id.to_string();
    // 書いてない PR は、渡したあとに足したものだけを見る(渡す前の仕事のものと取り違えないように)
    let (since, sole, reopened, holder) = with_tickets(core, move |ts| {
        let t = ts.get(&i)?;
        let last = t.moves.iter().rev().find_map(|m| m.assignee.as_ref()).map(|a| a.task.clone());
        let given =
            |t: &Ticket, task: &str| t.moves.iter().any(|m| m.assignee.as_ref().is_some_and(|a| a.task == task));
        let sole = last.filter(|task| ts.all().iter().filter(|t| given(t, task)).count() == 1);
        let sole = sole.map(|task| {
            let first = t.moves.iter().find(|m| m.assignee.as_ref().is_some_and(|a| a.task == task));
            (task, first.map_or(0, |m| m.at_ms))
        });
        // 済みからじかに担当ありになるのは、予定が足されて戻したときだけ
        let before = t.moves.iter().rev().nth(1).is_some_and(|m| m.to == State::Done);
        let holder = t.assignee().map(|a| a.task.clone());
        Ok((t.moves.last().map_or(0, |m| m.at_ms), sole, before && t.state == State::Assigned, holder))
    })
    .await?;
    let id = id.to_string();
    with_tasks(core, move |ts| {
        let mut prs: Vec<_> = ts
            .all()
            .flat_map(|t| t.prs.iter().map(move |p| (t, p)))
            // 終わったタスクで片付いていないものは、もう誰も出さない
            .filter(|(t, p)| !t.closed || p.state.terminal())
            .filter(|(t, p)| match &p.ticket {
                Some(_) => p.is_for(&id),
                None => sole.as_ref().is_some_and(|(task, from)| {
                    // 置き換えた先は、元の予定を足したときで見る
                    let root = t.prs.iter().find(|q| q.n == t.place(p)).unwrap_or(p);
                    *task == t.id && root.planned_ms >= *from
                }),
            })
            .collect();
        prs.sort_by_key(|(t, p)| (t.created_ms, t.place(p), p.n));
        let prs: Vec<_> = prs.into_iter().map(|(t, p)| (p, holder.as_ref() == Some(&t.id))).collect();
        let fate = crate::ticket::fate(&prs, since);
        // 足した予定を取りやめたら(続きは無いと言い直したら)、済みに戻す
        Ok(if reopened && fate == Fate::Nothing { Fate::Finished(Vec::new()) } else { fate })
    })
    .await
}

/// 片付いていない PR があるチケットを、済みにさせない
async fn not_open(core: &Arc<Core>, t: &Ticket) -> Result<()> {
    if let Fate::Open(prs) = fate_of(core, &t.id).await? {
        bail!(
            "チケット {} には、まだ片付いていない PR がある:\n- {}\nマージされたら、本体が済みにする。出さないことにした予定は `garenne task pr drop <番号>` で\
             取りやめる(人は、`--anyway` を付ければ、このまま済みにできる)",
            t.id,
            prs.join("\n- ")
        );
    }
    Ok(())
}

/// 最後の PR までマージされたチケットを、済みにする。鍵を待つので、呼び手を待たせずに裏でする
pub(super) fn finish_merged(core: &Arc<Core>) {
    let core = core.clone();
    tokio::spawn(async move {
        if let Err(e) = finish_all(&core).await {
            eprintln!("garenne: マージされたチケットを済みにできない: {e:#}");
        }
    });
}

async fn finish_all(core: &Arc<Core>) -> Result<()> {
    // PR の予定を足すのも、この鍵を持ってする(調べてから済みにするまでに、足されないように)
    let _one = core.giving.lock().await;
    reopen_missed(core).await?;
    let held = with_tickets(core, |ts| {
        Ok(ts.all().iter().filter(|t| t.state == State::Assigned).map(|t| t.id.clone()).collect::<Vec<_>>())
    })
    .await?;
    let before = ready_ids(core).await?;
    let mut any = false;
    for id in held {
        let Fate::Finished(merged) = fate_of(core, &id).await? else { continue };
        let why = Some(match merged.is_empty() {
            true => "済んだあとに足した続きが、無くなった".into(),
            false => format!("最後の PR がマージされた:{}", merged.join(" ")),
        });
        any |= with_tickets(core, move |ts| {
            // 片付けは、この鍵を持たずに変える
            if ts.get(&id)?.state != State::Assigned {
                return Ok(false);
            }
            // 済みに戻しただけなら、手が空いたとはみなさない
            let freed = !merged.is_empty();
            ts.shift(&id, Move { merged, ..moved(State::Done, &Some(crate::TASK_SENDER.into()), why, None) })?;
            Ok(freed)
        })
        .await?;
        core.touch();
    }
    if any {
        core.wake.note(&before, &ready_ids(core).await?, Cause::Unblocked, false, true);
    }
    Ok(())
}

/// 済んだあとに足された、片付いていない PR の予定があるのに、済みのままのチケットを、担当ありに戻す(予定を書いてから戻すまでに
/// 本体が落ちたとき・ワークフローが予定を足したとき)
async fn reopen_missed(core: &Arc<Core>) -> Result<()> {
    let left = with_tasks(core, |ts| {
        let open = ts.all().filter(|t| !t.closed).flat_map(|t| t.prs.iter().map(move |p| (t, p)));
        let left = open.filter(|(_, p)| !p.state.terminal() && p.ticket.is_some());
        Ok(left.map(|(t, p)| (t.id.clone(), p.clone())).collect::<Vec<_>>())
    })
    .await?;
    for (task, p) in left {
        let ids: Vec<String> = p.ticket.iter().chain(&p.also).cloned().collect();
        let late = with_tickets(core, move |ts| {
            // 足したあとに済みにしたもの(人が押し切ったもの)は、そのままにする
            let late = |id: &String| {
                let last = ts.get(id).ok().and_then(|t| t.moves.last());
                last.is_some_and(|m| m.to == State::Done && m.at_ms <= p.planned_ms)
            };
            Ok(ids.into_iter().filter(late).collect::<Vec<_>>())
        })
        .await?;
        if !late.is_empty() {
            reopen(core, late, task, Some(crate::TASK_SENDER.into())).await?;
        }
    }
    Ok(())
}

/// タスク `task` が前に受けて済ませたチケットのうち、PR の予定を足す先と言えるもの(受けたのが1枚だけのとき)
pub(super) async fn sole_done(core: &Arc<Core>, task: &str) -> Result<Option<String>> {
    let task = task.to_string();
    with_tickets(core, move |ts| {
        let all = ts.all();
        let mut given =
            all.iter().filter(|t| t.moves.iter().any(|m| m.assignee.as_ref().is_some_and(|a| a.task == task)));
        Ok(match (given.next(), given.next()) {
            (Some(t), None) if t.state == State::Done => Some(t.id.clone()),
            _ => None,
        })
    })
    .await
}

/// 済んだチケット `ids` に、タスク `task` が PR の予定を足した(続きがあると言った)ので、担当ありに戻す(`giving` の鍵を持って呼ぶ)
pub(super) async fn reopen(core: &Arc<Core>, ids: Vec<String>, task: String, from: Option<String>) -> Result<()> {
    with_tickets(core, move |ts| {
        for id in ids {
            let t = ts.get(&id)?;
            // 前の担当が足したなら、その担当に戻す
            let last = t.moves.iter().rev().filter_map(|m| m.assignee.clone()).find(|a| a.task == task);
            let Some(a) = last.filter(|_| t.state == State::Done) else { continue };
            let why = Some("済んだあとに、PR の続きがあると分かった".into());
            ts.shift(&id, Move { assignee: Some(a), ..moved(State::Assigned, &from, why, None) })?;
        }
        Ok(())
    })
    .await?;
    core.touch();
    Ok(())
}

/// タスクに、あとから渡したか、PR の続きがあると言ってある、まだ済んでいないチケットがあるか(前の PR がどれもマージ済みでも、
/// 本体が自分で片付けない)
pub(super) async fn holds_ticket(core: &Arc<Core>, task: &str) -> bool {
    let id = task.to_string();
    let held = with_tickets(core, move |t| {
        Ok(t.held(&id).iter().map(|t| (t.id.clone(), t.assignee().is_some_and(|a| a.added))).collect::<Vec<_>>())
    });
    let Ok(held) = held.await else { return true };
    for (id, added) in held {
        if added || !matches!(fate_of(core, &id).await, Ok(f) if !matches!(f, Fate::More | Fate::Open(_))) {
            return true;
        }
    }
    false
}

/// 前の版の未着手のうち、候補に移したものを、窓口に1回だけ知らせる(窓口がいなければ、できるまで待つ)
pub(super) async fn tell_swept(core: Arc<Core>) {
    // 知らせたあとの記録だけに失敗したとき、同じ知らせを繰り返さないように
    let mut sent = false;
    loop {
        let told = async {
            let moved = with_tickets(&core, |ts| {
                // 立ち上がりのときに移しきれなかったものがあれば、先に移す
                ts.sweep()?;
                Ok(ts.to_tell().map(|v| v.into_iter().cloned().collect::<Vec<Ticket>>()))
            })
            .await?;
            let Some(moved) = moved.filter(|m| !m.is_empty()) else { return Ok(true) };
            if !sent {
                let Ok(desk) = holder_of(&core, crate::session::Role::Desk).await else { return Ok(false) };
                let from = crate::TASK_SENDER;
                core_notify_as(&core, from, desk, crate::proto::Kind::Report, swept_text(&moved), None).await?;
                sent = true;
            }
            with_tickets(&core, move |ts| ts.told(moved.into_iter().map(|t| t.id).collect())).await?;
            anyhow::Ok(true)
        };
        match told.await {
            Ok(true) => return,
            Ok(false) => {}
            Err(e) => eprintln!("garenne: 候補に移したチケットをメインエージェントに知らせられない: {e:#}"),
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

fn swept_text(moved: &[Ticket]) -> String {
    let mut s = format!(
        "未着手(TODO)を「人が着手してよいと言ったもの」だけにした。人の言葉が記録に無かった {} 件を、候補に移した。\n\
         人が着手してよいと言ったと分かっているものは、その言葉を写して `garenne ticket pick <ID> --human \"<人の言葉>\"` で戻す\
         (言われていないのに添えない)。ほかは、人が看板で選ぶ。\n",
        moved.len()
    );
    for (i, t) in moved.iter().enumerate() {
        let line = format!("\n- {}\t{}", t.title, t.id);
        // 長すぎると送れないので、入る分だけにする
        if s.len() + line.len() + 100 > proto::MAX_BODY {
            s.push_str(&format!("\n- ほか {} 件(`garenne ticket list` で見る)", moved.len() - i));
            break;
        }
        s.push_str(&line);
    }
    s
}

//! タスクの片付け:残った変更を確かめ、セッションを止め、枠を空ける。

use super::*;

/// 片付けがセッションを止めたあとに断るときに添える
pub(super) fn after_stop(id: &str) -> String {
    format!(
        "タスク {id} のセッションは止めたが、片付けは済んでいない(タスクは開いたまま)。様子を見て、もう一度 `garenne task clean {id}` を頼めば、続きから片付ける"
    )
}

/// 捨ててよいの答えに結び付ける印:枠の様子と、マージされずに閉じて取りやめた PR
pub(super) fn settle_digest(t: &crate::task::TaskRec, left: &crate::worktree::Leftovers) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(left.digest.as_bytes());
    for p in t.stranded() {
        h.update(format!("\n{} {}", p.n, p.url.as_deref().unwrap_or("")).as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// タスクの変更を見る場所(枠が消えていれば元のチェックアウト)と、マージされた PR の (番号, head)
pub(super) fn leftover_inputs(t: &crate::task::TaskRec) -> (std::path::PathBuf, bool, Vec<(u64, String)>) {
    let slot = std::path::PathBuf::from(&t.worktree);
    let worktree = slot.is_dir();
    let dir = if worktree { slot } else { std::path::PathBuf::from(&t.repo) };
    let merged = t
        .prs
        .iter()
        .filter(|p| p.state == crate::task::PrState::Merged)
        .filter_map(|p| {
            let n = p.url.as_deref()?.rsplit('/').next()?.parse().ok()?;
            Some((n, p.head.clone()?))
        })
        .collect();
    (dir, worktree, merged)
}

/// origin を取り直す(消えたブランチの参照を落とし、マージされた PR の head を取ってくる)。ネットワークに
/// 出るので、枠の鍵の外で呼ぶ
pub(super) async fn sync_of(t: &crate::task::TaskRec) -> Result<crate::worktree::Synced> {
    let (dir, _, merged) = leftover_inputs(t);
    Ok(tokio::task::spawn_blocking(move || crate::worktree::sync_origin(&dir, &merged)).await?)
}

/// タスクの枠に残った変更。枠が消えていれば、元のチェックアウトでタスクのブランチだけを見る。origin の
/// ブランチは、`remotes` のときだけ届いた先に数える(`sync_of` で決める)
pub(super) async fn leftovers_of(t: &crate::task::TaskRec, remotes: bool) -> Result<crate::worktree::Leftovers> {
    let (dir, worktree, merged) = leftover_inputs(t);
    let (branch, start) = (t.branch.clone(), t.start.clone());
    tokio::task::spawn_blocking(move || {
        let heads: Vec<&str> = merged.iter().map(|(_, h)| h.as_str()).collect();
        crate::worktree::leftovers(&dir, worktree, &branch, &start, &heads, remotes)
    })
    .await?
}

/// 片付ける(`spec/task_cleanup.qnt` の clean)。PR の状態を聞き直し、片付けの条件と残った変更を確かめてから、
/// 聞くことに並べる、残った変更の数の上限
const MAX_LEFT_ITEMS: usize = 50;

/// 枠に残った、マージされていない変更の一覧
pub(super) fn left_items(t: &crate::task::TaskRec, left: &crate::worktree::Leftovers) -> Vec<String> {
    let mut why = Vec::new();
    for d in &left.dirty {
        why.push(format!("変更: {d}"));
    }
    for c in &left.unpushed {
        why.push(format!("どこにも届いていない commit: {c}"));
    }
    for p in t.stranded() {
        why.push(format!("マージされずに閉じて取りやめた PR {}: {}", p.n, p.url.as_deref().unwrap_or("-")));
    }
    why
}

/// 残った変更を、答えを待っていることとして記録する(多すぎれば、頭だけ)
pub(super) async fn note_left(
    core: &Arc<Core>,
    id: &str,
    digest: String,
    mut items: Vec<String>,
    again: bool,
) -> Result<crate::task::TaskRec> {
    let more = items.len().saturating_sub(MAX_LEFT_ITEMS);
    items.truncate(MAX_LEFT_ITEMS);
    if more > 0 {
        items.push(format!("ほか {more} 件"));
    }
    let id = id.to_string();
    with_tasks(core, move |t| t.found_left(&id, &digest, items, again, crate::store::now_ms())).await
}

/// 残った変更(聞いていること `ask`)をどう決めるか。捨てるのは人だけなので、リードか窓口は、中身を見てから上げる
pub(super) fn left_how(ask: &str) -> String {
    format!(
        "残すもの(PR にするなど)は、決めてよい。捨てるかは人が決める。中身を見て、捨ててよさそうなときだけ、`garenne task raise {ask} \"<何が消えるか(ファイルと変更の要約)と、見立て>\"` で人に上げる。"
    )
}

/// マージされていない変更が残っているので、片付けない(聞くこととして記録してある)
#[derive(Debug)]
pub(super) struct LeftBehind(String);

impl std::fmt::Display for LeftBehind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LeftBehind {}

/// タスクのセッションを止め、もう一度残った変更を確かめて、ブランチを消して枠を空け、タスクを終わりにする。
/// 断りうる確かめは、できるだけセッションを止める前にする(断ったときに、リードのいないタスクを残さないように)。
/// 止めたあとに断るときは、そう伝える。頼んだのがタスクの中のセッションなら、答えを返したあとに止める
pub(super) async fn clean_task(
    core: &Arc<Core>,
    id: &str,
    from: Option<String>,
    auto: bool,
) -> Result<crate::task::TaskRec> {
    // ネットワークに出る聞き直しと取り直しは、枠の鍵の外でする。見張りが頼むときは、どちらかに失敗したら
    // 一時の失敗として断る(origin のブランチを数えられないまま、届いた commit を残った変更として聞かないように)
    let t = match refresh_prs(core, id).await {
        Err(e) if auto => return Err(Transient(GH_UNREACHABLE, format!("{e:#}")).into()),
        r => r?,
    };
    let synced = sync_of(&t).await?;
    if auto && !synced.remotes {
        return Err(Transient("origin から取ってこられない", String::new()).into());
    }
    if auto && !synced.missing.is_empty() {
        let n: Vec<String> = synced.missing.iter().map(|n| format!("PR {n}")).collect();
        return Err(Transient("マージされた PR の head を取ってこられない", n.join("・")).into());
    }
    let remotes = synced.remotes;
    let slots = core.slots.lock().await;
    let t = open_task(core, id).await?;
    // GitHub・git・鍵を待つあいだに、呼び手の役が外されたかもしれないので、片付ける前に確かめ直す
    access::act_on_task(&caller(core, &from).await?, &t)?;
    let blockers = t.blockers();
    if !blockers.is_empty() {
        bail!("タスク {id} はまだ片付けられない:\n- {}", blockers.join("\n- "));
    }
    // やめたばかりのワークフローのコマンドが止まるのを待つ(枠の鍵を持っているので、新しくは始まらない)
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    let working = || core.flows.lock().unwrap_or_else(|e| e.into_inner()).contains(id);
    while working() && tokio::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let left_over = match t.flow.as_ref().and_then(|f| f.proc.as_ref()) {
        Some(p) => command_left(p).await,
        None => None,
    };
    if working() || left_over.is_some() {
        const WHY: &str = "ワークフローのコマンドが、まだ止まっていない";
        let left = left_over.map(|l| format!("({l})")).unwrap_or_default();
        if auto {
            return Err(Transient(WHY, left).into());
        }
        bail!("タスク {id} の{WHY}{left}。少し待って、もう一度頼む");
    }
    let left = leftovers_of(&t, remotes).await?;
    let stranded = t.stranded();
    let discard = !left.is_empty() || !stranded.is_empty();
    let digest = settle_digest(&t, &left);
    if !discard && t.left.is_some() {
        // このあとの確かめで断っても、もう無い変更を聞き続けないように
        let id2 = id.to_string();
        with_tasks(core, move |t| t.left_gone(&id2)).await?;
    }
    if discard && t.discarded.as_deref() != Some(digest.as_str()) {
        let why = left_items(&t, &left);
        let msg = format!(
            "タスク {id} の枠({})に、マージされていない変更が残っている:\n- {}\n",
            t.worktree,
            why.join("\n- ")
        );
        // 答えを待っていることとして記録する。origin に届かないときは、届いている commit まで残ったものに数えて
        // いるので、前に聞いたことや、残すという答えを置き換えない
        let how = if remotes {
            let t = note_left(core, id, digest, why, !auto).await?;
            t.left.as_ref().map(|l| left_how(&crate::ask::left_id(id, l.asked))).unwrap_or_default()
        } else {
            "origin から取ってこられないので、捨ててよいかはまだ聞かない。つながってから、もう一度片付けを頼む".into()
        };
        return Err(anyhow::Error::new(LeftBehind(msg + &how)));
    }
    // もう1つ開いているタスクを持つリードは、そちらの仕事が残っているので止めない
    let spared: Vec<String> = {
        let (ids, me) = (t.sessions.clone(), id.to_string());
        let other = move |t: &crate::task::Tasks, s: &String| t.held(s).iter().any(|o| o.id != me);
        with_tasks(core, move |t| Ok(ids.into_iter().filter(|s| other(t, s)).collect())).await?
    };
    // 止めずに枠を消すので、書いている途中なら片付けない。裏の副エージェントは、待っているだけのものも、起きて書きうるので
    // 数える。頼んだのがリード本人なら、副エージェントがどちらのタスクのものかを知っているので、本人の判断に任せる(ここで
    // 断ると、もう一方のタスクの副エージェントがいるあいだ、だれも片付けられない)
    let writing = async || {
        for s in spared.iter().filter(|s| from.as_ref() != Some(*s)) {
            let s2 = s.clone();
            let rec = with_sessions(core, move |t, _| Ok(t.get(&s2).cloned())).await;
            // 止まったセッションの副エージェントは、記録に残っていても動いていない
            if let Ok(Some(r)) = &rec
                && (r.stopped || matches!(agent_running(core, r).await, Ok(false)))
            {
                continue;
            }
            let subs = !core.subagents.lock().unwrap_or_else(|e| e.into_inner()).of(s).is_empty();
            if subs || session_busy(core, s).await {
                return true;
            }
        }
        false
    };
    const WRITING: &str = "タスクリードが動いていて、もう1つのタスクも持つので止められない。手が空いてから(裏の副エージェントも終わってから)片付けるか、タスクリード本人が頼む";
    if writing().await {
        if auto {
            return Err(Transient(WRITING, String::new()).into());
        }
        bail!("{WRITING}");
    }
    // タスクのセッションのうち、動いているもの。ペインのものは本体から止めないので、止めてもらう
    let recs: Vec<crate::session::SessionRec> = {
        let ids: Vec<String> = t.sessions.iter().filter(|s| !spared.contains(s)).cloned().collect();
        with_sessions(core, move |s, _| Ok(ids.iter().filter_map(|i| s.get(i).cloned()).collect())).await?
    };
    let mut running = Vec::new();
    for r in recs {
        if r.stopped || matches!(agent_running(core, &r).await, Ok(false)) {
            continue;
        }
        if r.pane {
            bail!("{} はシェルのペインで動いているので、本体からは止めない。ペインで止めてから片付けを頼む", r.id);
        }
        running.push(r.id);
    }
    // ほかに、枠の中で動いているセッションがあれば空けない(人がそこで立てたものなど)
    let slot = std::path::PathBuf::from(&t.worktree);
    let slot_c = std::fs::canonicalize(&slot).unwrap_or_else(|_| slot.clone());
    let near: Vec<crate::session::SessionRec> = {
        let (slot, slot_c, mine) = (slot.clone(), slot_c.clone(), t.sessions.clone());
        with_sessions(core, move |s, _| {
            Ok(s.all()
                .filter(|r| {
                    !r.stopped
                        && !mine.contains(&r.id)
                        && (Path::new(&r.cwd).starts_with(&slot) || Path::new(&r.cwd).starts_with(&slot_c))
                })
                .cloned()
                .collect())
        })
        .await?
    };
    for r in near {
        if !matches!(agent_running(core, &r).await, Ok(false)) {
            bail!("枠 {} の中で、ほかのセッション {} が動いている。止めてから片付けを頼む", t.worktree, r.id);
        }
    }
    // 見張りが頼んだときは、止める直前にもう一度、タスクのセッションが待っているかを確かめる(聞き直しのあいだに
    // 動き出したセッションを、作業の途中で止めないように)
    if auto && task_busy(core, &t).await {
        return Err(Transient("タスクのセッションが動いている", String::new()).into());
    }
    if auto && task_asking(core, &t).await {
        return Err(Transient("人の答えを待っている", String::new()).into());
    }
    if auto && holds_ticket(core, id).await {
        return Err(Transient("済んでいないチケットがある", String::new()).into());
    }
    // ここから先は途中でやめないので、残った変更などを調べているあいだに、呼び手の役が外されていないかも確かめる
    recheck_caller(core, &from, id).await?;
    // 止める(リードは、頼んだセッションでなければ最後。途中で断っても、リードのいないタスクを残さないように。
    // 頼んだセッションは、答えを返したあと)
    running.sort_by_key(|r| t.lead.as_deref() == Some(r.as_str()));
    let mut later = None;
    let mut stopped_any = false;
    for r in running {
        if from.as_deref() == Some(r.as_str()) {
            later = Some(r);
            continue;
        }
        // 見張りが頼んだときは、止める直前にもう一度確かめる(ほかのセッションを止めているあいだに動き出した
        // セッションを、作業の途中で止めないように)。まだどれも止めていなければ、次の見張りに回すだけ
        if auto && session_busy(core, &r).await {
            if !stopped_any {
                return Err(Transient("タスクのセッションが動いている", String::new()).into());
            }
            return Err(
                anyhow::anyhow!("タスクのセッション {r} が動き出したので、止めずにおいた").context(after_stop(id))
            );
        }
        Box::pin(sessions_op(core, Op::Stop { id: r.clone() }, None))
            .await
            .with_context(|| format!("タスクのセッション {r} を止められない"))
            .with_context(|| after_stop(id))?;
        stopped_any = true;
    }
    // 裏で立てたものが、空けた枠に書き続けないように、先に止める
    // 前に止めたと書いてあっても、終わりきっていないことがあるので、まとめて待つ
    let mine = |s: &&String| !spared.contains(s) && from.as_ref() != Some(*s);
    leftover::after_stop(core, t.sessions.iter().filter(mine).cloned().collect()).await;
    // 止めるまでのあいだに増えた変更を、答えの無いまま捨てない。止めないリードがいれば、手が空いているのを、様子を見る前と
    // 後に確かめる(見たあとに書いて、すぐ手を止めたものを見落とさないように、終わりにもう一度、様子が同じかを見る)
    let quiet = async || {
        if spared.is_empty() {
            return anyhow::Ok(());
        }
        let still = leftovers_of(&t, remotes).await?.digest == left.digest;
        if writing().await || !still {
            return Err(match auto && !stopped_any {
                true => Transient(WRITING, String::new()).into(),
                false => anyhow::anyhow!(WRITING),
            });
        }
        Ok(())
    };
    if let Err(e) = quiet().await {
        return Err(if stopped_any { e.context(after_stop(id)) } else { e });
    }
    let freed = async {
        let again = leftovers_of(&t, remotes).await?;
        if again.digest != left.digest {
            bail!("枠が、片付けの途中で変わった(セッションを止めるまでに書かれた)");
        }
        quiet().await?;
        if slot.is_dir() {
            let branch = t.branch.clone();
            let data = core.data_dir.clone();
            tokio::task::spawn_blocking(move || {
                crate::worktree::free_slot(&slot, &branch, discard)?;
                crate::target::tidy(&slot, &data, super::disk::keep_now(&data));
                anyhow::Ok(())
            })
            .await??;
        } else {
            let (top, branch) = (std::path::PathBuf::from(&t.repo), t.branch.clone());
            tokio::task::spawn_blocking(move || crate::worktree::drop_branch(&top, &branch)).await??;
        }
        anyhow::Ok(())
    };
    freed.await.with_context(|| after_stop(id))?;
    let id2 = id.to_string();
    let rec = with_tasks(core, move |t| t.close(&id2, "片付けた")).await?;
    drop(slots);
    // 止めなかったリードが、空いた枠に書き続けないように
    for s in spared.iter().filter(|s| from.as_ref() != Some(*s)) {
        let me = s.clone();
        let rest =
            with_tasks(core, move |t| Ok(t.held(&me).iter().map(|t| (t.title.clone(), t.worktree.clone())).collect()));
        let rest: Vec<(String, String)> = rest.await.unwrap_or_default();
        let rest = rest.iter().map(|(t, w)| format!("「{t}」({w})")).collect::<Vec<_>>().join("、");
        let body = format!(
            "タスク {id}「{}」を片付けた。ブランチ {} は消え、枠 {} はもうこのタスクのものではないので、そこには書かない。続きの仕事は {rest}。",
            t.title, t.branch, t.worktree
        );
        tell(core, &t, s, crate::proto::Kind::Info, body).await;
    }
    let desk = caller(core, &from).await.is_ok_and(|c| c.role() == Some(crate::session::Role::Desk));
    settle_tickets(core, !desk).await;
    if let Some(me) = later {
        // 答えが呼び手に届いてから止める
        let c = core.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if let Err(e) = Box::pin(sessions_op(&c, Op::Stop { id: me.clone() }, None)).await {
                eprintln!("garenne: 片付けたタスクのセッション {me} を止められない: {e:#}");
            }
        });
    }
    Ok(rec)
}

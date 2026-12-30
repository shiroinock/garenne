//! タスクのワークフローを進める(状態の移り変わりは `crate::flow`)。

use super::*;

/// ワークフローへの頼みを記録する(進めるのは `kick_flow`)
pub(super) async fn flow_act(
    core: &Arc<Core>,
    t: &crate::task::TaskRec,
    act: crate::proto::TaskAct,
    from: &Option<String>,
    who: crate::task::Answering,
) -> Result<crate::task::TaskRec> {
    use crate::flow::{FlowEvent, FlowStatus, RunResult};
    use crate::proto::TaskAct;
    let id = t.id.clone();
    match act {
        TaskAct::FlowStart { name, def, ticket, named } => {
            let wf = crate::workflow::parse(&def).with_context(|| format!("ワークフロー {name} が使えない"))?;
            let not_yet = crate::flow::unsupported(&wf);
            if !not_yet.is_empty() {
                bail!(
                    "ワークフロー {name} には、まだ動かせない段がある: {}(今動かせるのは agent・review・verify と、script・gate だけ)",
                    not_yet.join("・")
                );
            }
            // 質問で、何の作業かを言えるように、人にとって何が変わるか(無ければ、チケットの題)を残す(読めなくても、始めるのは止めない)
            let work = match ticket.clone() {
                Some(k) => {
                    let of = |t: &crate::ticket::Ticket| t.change.clone().unwrap_or(t.title.clone());
                    with_tickets(core, move |ts| ts.get(&k).map(of)).await.ok()
                }
                None => None,
            };
            let ev = FlowEvent::Started { name, def, first: wf.steps[0].id.clone(), ticket, named, work };
            with_tasks(core, move |t| {
                t.flow(&id, |t| match &t.flow {
                    Some(f) if f.active() => {
                        bail!("タスク {} は、もうワークフロー {} を進めている(段 {})", t.id, f.name, f.at)
                    }
                    _ => Ok(Some(ev)),
                })
            })
            .await
        }
        TaskAct::FlowDone { run } => {
            let dir = PathBuf::from(&t.worktree);
            let head = tokio::task::spawn_blocking(move || clean_head(&dir)).await??.map_err(|why| {
                anyhow::anyhow!("今の worktree では、段を終えられない。直してから、もう一度頼む。{why}")
            })?;
            recheck_caller(core, from, &id).await?;
            // だれが進めたかも残す(書けなくても、段は終える)
            if let Err(e) = keep_made(core, &t, run).await {
                eprintln!("garenne: タスク {id} の {run} 番の段を、だれが進めたかを書けない: {e:#}");
            }
            with_tasks(core, move |t| {
                t.flow(&id, |t| {
                    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
                    let wf = crate::workflow::parse(&f.def)?;
                    let agent = wf
                        .steps
                        .iter()
                        .any(|s| s.id == f.at && matches!(s.kind, crate::workflow::StepKind::Agent { .. }));
                    match f.status {
                        FlowStatus::Running { run: now } if agent && now == run => Ok(Some(FlowEvent::Ended {
                            n: run,
                            result: RunResult::Passed,
                            head: Some(head),
                            exit: None,
                            output: None,
                            note: None,
                            verify: None,
                            skip: None,
                            next: f.after(&wf, true),
                        })),
                        _ => bail!(
                            "{run} 番のエージェントの段の終わりを待っていない(今は段 {}。`garenne task show {}` で見る)",
                            f.at,
                            t.id
                        ),
                    }
                })
            })
            .await
        }
        TaskAct::FlowJudge { run, judgements } => {
            with_tasks(core, move |t| {
                t.flow(&id, |t| {
                    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
                    let Some((_, review)) = f.judging().filter(|(n, _)| *n == run) else {
                        bail!(
                            "{run} 番のレビューの判定を待っていない(今は段 {}。`garenne task show {}` で見る)",
                            f.at,
                            t.id
                        )
                    };
                    review.check(&judgements)?;
                    let wf = crate::workflow::parse(&f.def)?;
                    let mut judged = review.clone();
                    judged.judgements = judgements.clone();
                    let bad = judged.accepted_important().next().is_some();
                    let next = if bad { f.after_accepting(&wf) } else { f.after(&wf, true) };
                    Ok(Some(FlowEvent::Judged { n: run, judgements, next }))
                })
            })
            .await
        }
        TaskAct::FlowProceed => {
            // 済んだことにするのは、今の commit。どの中身のことかを言えないなら断る
            let dir = PathBuf::from(&t.worktree);
            let head = tokio::task::spawn_blocking(move || clean_head(&dir)).await??.map_err(|why| {
                anyhow::anyhow!(
                    "今の worktree では、どの commit で進めるのかを決められない。直してから、もう一度答える。{why}"
                )
            })?;
            recheck_caller(core, from, &id).await?;
            with_tasks(core, move |t| {
                let f = t.get(&id).and_then(|t| t.flow.as_ref()).context("ワークフローを進めていない")?;
                let next = f.after(&crate::workflow::parse(&f.def)?, true);
                let FlowStatus::Asking { reason, head: asked, .. } = &f.status else {
                    bail!("止まって聞いているワークフローが無い")
                };
                // 決めてよいのは、人が聞かれた commit のことだけ(そのあとに入ったものは、だれも見ていない)。直してから人に上げたなら、
                // 聞いているのは、上げたときの commit
                if let Some(asked) = f.raised_head.as_ref().or(asked.as_ref()).filter(|a| **a != head) {
                    bail!(
                        "聞いたあとに、commit が {asked} から {head} に進んだので、このまま進めるとは決められない。この段からやり直す(retry)"
                    );
                }
                let note = Some(format!("人が、このまま進めると決めた({reason})"));
                let ev = FlowEvent::Passed { n: f.next_run(), result: RunResult::Waived, head, note, next };
                t.answer_flow(&id, who, "proceed", ev)
            })
            .await
        }
        TaskAct::FlowAllow => {
            let me = caller(core, from).await?;
            with_tasks(core, move |t| {
                let f = t.get(&id).and_then(|t| t.flow.as_ref()).context("ワークフローを進めていない")?;
                // 効くのは、聞いたもの(commit か、リポジトリ)だけ。段は、はじめから確かめ直す
                let FlowStatus::Asking { consent: Some(consent), on: Some(on), reason, .. } = &f.status else {
                    bail!("人の許しを待っているワークフローが無い")
                };
                access::allow(&me, *consent, f.desk_decides())?;
                // 窓口に任せてあるものでも、人が決めたのなら、人の許しとして残す(待つことが残っていても効く)
                let human = who.by.is_none() || who.said.is_some();
                // 人が文で口を出したものは、許しではないので、窓口だけでは決めない
                let words = t.get(&id).and_then(|t| t.human_merges.as_ref());
                if let Some(w) = words.filter(|_| f.desk_decides() && !human) {
                    bail!("{w}ので、窓口だけではマージを決められない。人が決めたら、その言葉を `--human` に添える");
                }
                let ev = match f.desk_decides() && !human {
                    true => FlowEvent::DeskConsented { on: on.clone(), seen: reason.clone() },
                    false => FlowEvent::Consented {
                        consent: *consent,
                        on: on.clone(),
                        merge: *consent == crate::flow::Consent::Policy && f.before_merge(),
                    },
                };
                t.answer_flow(&id, who, crate::ask::ALLOW, ev)
            })
            .await
        }
        TaskAct::FlowRetry => {
            let mut who = who;
            who.fixed = fixed(core, from, t).await?;
            let (flow, heard) = (t.flow.clone(), t.heard.clone());
            let c = core.clone();
            with_tasks(core, move |t| {
                // 確かめたあとに、人に上げた・人が答えたなら、窓口だけでは決められない
                who.fixed &= t.get(&id).is_some_and(|t| t.flow == flow && t.heard == heard);
                // 聞かれたことへの答えなら、もう聞いていなければ断る(先に再開されたものを、動かし直さないように)
                if t.asking(&id) || who.ask.is_some() {
                    return t.answer_flow(&id, who, "retry", FlowEvent::Retried);
                }
                t.flow(&id, |t| {
                    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
                    // 記録を書けない・知らせられないで止まったもの(することが残っているのに、進める作業がいない)は、
                    // 続きから進める。`flows` の鍵は、ほかでは `tasks` より先に取るので、ここでは待たずに見る
                    if f.action().is_some() && c.flows.try_lock().is_ok_and(|w| !w.contains(&t.id)) {
                        return Ok(None);
                    }
                    bail!("やり直せるのは、止まって答えを待っているワークフローだけ")
                })
            })
            .await
        }
        TaskAct::FlowRaise { ask, note, .. } => {
            let note =
                crate::task::check_long_note(Some(note), "見立て")?.context("人が決められるように、見立てを書く")?;
            let dir = PathBuf::from(&t.worktree);
            let head =
                tokio::task::spawn_blocking(move || crate::worktree::git(&dir, &["rev-parse", "HEAD"])).await?.ok();
            with_tasks(core, move |t| {
                t.flow(&id, |t| match &t.flow {
                    // 上げるつもりのものから、止まり直していたら断る(前の見立てを、別の止まり方に付けないように)
                    Some(f) if raises(t, f) && ask != crate::ask::flow_id(&t.id, f.asked) => bail!(
                        "{ask} は、もう聞いていない(今は {})。様子を見直してから、上げ直す",
                        crate::ask::flow_id(&t.id, f.asked)
                    ),
                    Some(f) if raises(t, f) => Ok(Some(FlowEvent::Raised { note, head })),
                    _ => {
                        bail!("人に上げられるのは、リードに渡されて止まっているワークフローと、窓口に任せたマージと、人が文で答えたものだけ")
                    }
                })
            })
            .await
        }
        TaskAct::FlowStop => {
            with_tasks(core, move |t| {
                // 聞かれたことへの答えなら、もう聞いていなければ断る(先に再開されたものを、止めないように)
                if t.asking(&id) || who.ask.is_some() {
                    return t.answer_flow(&id, who, "stop", FlowEvent::Stopped);
                }
                let human = who.by.is_none() || who.screen || who.said.is_some();
                // 先に書く(あいだで本体が落ちても、人がやめたことを失わない)
                let stops = t.get(&id).and_then(|t| t.flow.as_ref()).is_some_and(|f| f.active() && !f.merging());
                if human && stops {
                    t.stop_by_human(&id)?;
                }
                t.flow(&id, |t| match &t.flow {
                    // 送ったものは取り消せないので、結果を記録してからにする
                    Some(f) if f.merging() => {
                        bail!("いま GitHub にマージを頼んでいる。結果が出てから(ふつうは数秒)、もう一度頼む")
                    }
                    Some(f) if f.active() => Ok(Some(FlowEvent::Stopped)),
                    _ => bail!("進めているワークフローが無い"),
                })
            })
            .await
        }
        _ => unreachable!(),
    }
}

/// worktree の今の commit。どの commit の中身かを言えないとき(コミットしていない変更がある、rebase などの途中、
/// ブランチにいない)は、そのわけを Err に入れて返す。ブランチの名前は問わない(1つのタスクで PR を分けることがある)
pub(super) fn clean_head(dir: &Path) -> Result<std::result::Result<String, String>> {
    let busy = crate::worktree::in_progress(dir);
    if !busy.is_empty() {
        return Ok(Err(format!("git の操作の途中({})", busy.join("・"))));
    }
    if crate::worktree::git(dir, &["branch", "--show-current"])?.is_empty() {
        return Ok(Err("どのブランチにもいない(detached HEAD)".into()));
    }
    // 人の設定(status.showUntrackedFiles)に左右されずに、新しいファイルも見る
    // 見張りからも見るので、作業中の git とぶつからないよう、index のロックを取らない
    let dirty = crate::worktree::git(dir, &["--no-optional-locks", "status", "--porcelain", "--untracked-files=all"])?;
    if !dirty.is_empty() {
        let mut lines: Vec<&str> = dirty.lines().take(20).collect();
        if dirty.lines().count() > lines.len() {
            lines.push("…");
        }
        return Ok(Err(format!("コミットしていない変更がある:\n{}\n", lines.join("\n"))));
    }
    Ok(Ok(crate::worktree::git(dir, &["rev-parse", "HEAD"])?))
}

/// タスク `id` のワークフローを、待つところまで進める(もう進めている作業があれば、それに任せる)
pub(super) fn kick_flow(core: &Arc<Core>, id: String) {
    let core = core.clone();
    tokio::spawn(async move {
        if !core.flows.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone()) {
            return;
        }
        loop {
            // 次にすることを決めるのと、することが無くて抜けるのを、`flows` の鍵の中で一度にする(出来事を書いた人は、
            // そのあとで `flows` を見るので、「まだ作業が動いている」と見て任せたのに、作業が見ずに抜けることが無い)
            let (c, i) = (core.clone(), id.clone());
            let next = tokio::task::spawn_blocking(move || {
                let mut flows = c.flows.lock().unwrap_or_else(|e| e.into_inner());
                // 終わろうとしている本体は、新しく始めない(次の本体が続きから進める)
                let next = if c.stopping.load(std::sync::atomic::Ordering::SeqCst) {
                    None
                } else {
                    let tasks = c.tasks.lock().unwrap_or_else(|e| e.into_inner());
                    tasks.get(&i).filter(|t| !t.closed).and_then(|t| Some((t.clone(), t.flow.as_ref()?.action()?)))
                };
                if next.is_none() {
                    flows.remove(&i);
                }
                next
            })
            .await;
            let Ok(Some((t, action))) = next else { return };
            let telling = action == crate::flow::Action::Tell;
            // 人が画面で答えたことを、次の段の番や質問より先に知らせる(コマンドを流すのと、聞くことを
            // 記録するのは、知らせる先がいなくてもする)
            let alone = {
                use crate::flow::Action::*;
                matches!(
                    action,
                    Script(_) | Checks | OpenPr | Gate(_) | Merge | Nits | Review(_) | Verify(_) | Skip | Ask { .. }
                )
            };
            let ready = tell_answers(&core, &id).await || alone;
            let stepped = if ready { flow_step(&core, &t, action).await } else { Ok(false) };
            let failed = match stepped {
                Ok(true) => continue,
                Ok(false) => None,
                Err(e) => Some(e),
            };
            if let Some(e) = failed {
                eprintln!("garenne: タスク {id} のワークフローを進められない: {e:#}");
                // 止まって聞く形にする(やめられていれば書かない)
                let (i, why) = (id.clone(), format!("段を進められない: {e:#}"));
                let asked = with_tasks(&core, move |t| {
                    t.flow(&i, |t| {
                        use crate::flow::FlowStatus::{Ready, Running};
                        let going = t.flow.as_ref().is_some_and(|f| matches!(f.status, Ready | Running { .. }));
                        Ok(going.then_some(crate::flow::FlowEvent::Asked { reason: why, limit: false, head: None }))
                    })
                })
                .await;
                if !telling && asked.is_ok() {
                    continue;
                }
            }
            // 知らせる先がいないか、記録を書けない。様子が変わっていなければ抜けて、見張りの次の回か、
            // `garenne task flow retry` で続きから進める
            let (c, i) = (core.clone(), id.clone());
            let left = tokio::task::spawn_blocking(move || {
                let mut flows = c.flows.lock().unwrap_or_else(|e| e.into_inner());
                let tasks = c.tasks.lock().unwrap_or_else(|e| e.into_inner());
                let same = tasks.get(&i).is_none_or(|now| now.closed || now.flow == t.flow);
                if same {
                    flows.remove(&i);
                }
                same
            })
            .await;
            if left.unwrap_or(true) {
                return;
            }
        }
    });
}

/// 今の様子の、`to` への知らせ(段の番・聞くこと・済んだこと)。`n` は、エージェントの段の番号
pub(super) fn flow_notice(
    t: &crate::task::TaskRec,
    f: &crate::flow::Flow,
    n: u32,
    to: &str,
) -> (crate::proto::Kind, String) {
    use crate::flow::FlowStatus;
    use crate::proto::Kind;
    let id = &t.id;
    let (name, at, hint) = (&f.name, &f.at, f.log_hint(id));
    match &f.status {
        // 聞くことは、ほかの聞くことと同じ形で送る
        FlowStatus::Asking { .. } => {
            let mut ask = t.asks().into_iter().find(|a| a.id == crate::ask::flow_id(id, f.asked));
            // 窓口に任せたものがリードに届くのは、窓口がいなくて、人に出しているとき
            let no_desk = f.desk_decides() && t.lead.as_deref() == Some(to);
            if let Some(a) = ask.as_mut().filter(|_| no_desk) {
                a.human = true;
            }
            let quiet = ask.as_ref().and_then(|a| t.quiet(&a.id));
            // 人に出すものは、どれも、文を書くのを待ってから出す(`left_to_word`)
            let words = quiet.is_none() && f.raised.is_none() || !f.at_limit() && ask.as_ref().is_some_and(|a| a.human);
            let mut body = ask.map(|a| a.notice(words)).unwrap_or_default();
            let aid = crate::ask::flow_id(id, f.asked);
            let raise = format!(
                "人に決めてもらうしかないもの(手元では確かめられない、など)だけ、先に `garenne task word` で質問の文を書いてから、`garenne task raise {} \"<何が足りないかと、見立て>\"` で人に上げる。",
                crate::ask::flow_id(id, f.asked)
            );
            // 直せるのは誰か・人に出しているか・何を待っているかを、組み合わせごとに書く
            body.push_str(&match (quiet, f.lead_can_fix()) {
                (Some(why), _) if why == crate::ask::REPLY => {
                    let said = t.heard_on(&aid).map(|h| h.text.as_str()).unwrap_or_default();
                    format!(
                        "\n人は「{said}」と文で答えている(許しではない)。人には、いまは出していない。直すことなら直してコミットする。返事が要るなら、`garenne task raise {aid} \"<返事>\"` で出し直す。その前に、質問の文を書く:{}",
                        crate::ask::how_to_word(&aid)
                    )
                }
                // 窓口がいなくて、リードに知らせている
                (Some(why), _) if why == crate::ask::DESK && no_desk => {
                    "\n窓口がいないので、人にも出す。決めるのは人(か、戻ってきた窓口)で、リードは決められない。".into()
                }
                (Some(why), _) if why == crate::ask::DESK => format!("\n差分が、頼まれたことに合っているかを見て決める。見送った重い指摘のわけに納得できないときと、お金・公開・守り・消すと戻せないものに関わる見送りは、`garenne task raise {aid} \"<何を決めてほしいかと、見立て>\"` で人に上げる(人が決めるまで、窓口だけではマージできなくなる)。上げる前に、{}",
 crate::ask::how_to_word(&aid)),
                (Some(why), false) if why == crate::ask::LEAD => format!(
                    "\nまだ人には出していない。落ちたわけを直してコミットすれば、やり直すかを窓口が決める。人に決めてほしいこと(直せない・確かめずに進めたい・やめたい、など)があるときだけ、`garenne task raise {aid} \"<何を決めてほしいかと、見立て>\"` で上げる(だれも動かないまま長くなれば、人にも出る)。その前に、質問の文を書く:{}",
                    crate::ask::how_to_word(&aid)
                ),
                (None, false) if f.at_limit() => {
                    "\n人にも出してある。答えを待つあいだに直せたら、コミットする(人の画面から引っ込み、やり直すかを窓口が決める)。".into()
                }
                (None, true) => "\n人にも出す。答えを待つあいだに直せたら、コミットして、やり直してよい。".into(),
                (None, false) => String::new(),
                (Some(why), true) if why == crate::ask::LEAD => {
                    format!("\n人には出していない。直してコミットし、やり直す。{raise}")
                }
                (Some(why), fix) => {
                    let first = match (fix, f.raised.is_some()) {
                        (false, _) => String::new(),
                        (true, false) => format!("直してコミットし、やり直す。{raise}"),
                        (true, true) => "見立ては、もう上げてある。直せたら、コミットして、やり直してよい。".into(),
                    };
                    format!(
                        "\n{first}「{why}」が済むまで、人の画面には出さない。済んだら `garenne task hold done <番号> --note <確かめた結果> --task {id}`(番号は `garenne task show {id}` で見る)。"
                    )
                }
            });
            (Kind::Question, body)
        }
        FlowStatus::Judging { run, .. } => {
            let review = f.judging().map(|(_, r)| r);
            let list = review.map(|r| crate::flow::cut(r.list(r.numbered()))).unwrap_or_default();
            (
                Kind::Info,
                format!(
                    "タスク {id} のワークフロー {name}:段 {at} のレビュー({run} 番)に、重い指摘がある。1つずつコードで確かめ、採用か却下を決める(成り立たない指摘は、却下するのが正しい)。\n{list}\n決めたら `garenne task flow judge {run} --accept 1,2 --reject \"3:却下の理由\" --task {id}`(重い指摘は全部。nit は書かなくてよい)。採用した重い指摘があれば直しに戻り、無ければ次の段に進む。"
                ),
            )
        }
        FlowStatus::Ready | FlowStatus::Running { .. } => {
            let who = f.agent().map(|(r, t)| format!("、役 {}、重さ {}", r.name(), t.name())).unwrap_or_default();
            // 立てたセッションがタスクに入るのは、タスクのリードが立てたときだけ
            let dir = (t.lead.as_deref() == Some(to)).then_some(t.worktree.as_str());
            let start = f.agent().map(|(r, tier)| start_hint(r, tier, dir, crate::profile::load())).unwrap_or_default();
            (
                Kind::Info,
                format!(
                    "タスク {id} のワークフロー {name}:段 {at} の番({n} 番{who})。{hint}{start}終わったら、変更をコミットして `garenne task flow done {n} --task {id}` で次の段に進める。"
                ),
            )
        }
        FlowStatus::Done { .. } | FlowStatus::Stopped => {
            // 気付いたことは段を止めないので、ここで見せないと、だれも見ないまま終わる
            let at_end = f.runs.last().map(|r| f.verified_at(&r.head)).unwrap_or_default();
            let noticed: String = at_end
                .iter()
                .filter_map(|v| Some((&v.step, v.result?.list(Some(crate::verify::Outcome::Noticed)))))
                .filter(|(_, l)| !l.is_empty())
                .map(|(step, l)| format!("\n段 {step} で動かしたときに気付いたこと(直すかどうかを決める):\n{l}"))
                .collect();
            let noticed = crate::flow::cut(noticed);
            (Kind::Info, format!("タスク {id} のワークフロー {name} が、最後まで済んだ。{noticed}"))
        }
    }
}

/// 動いているエージェントの段 `run` を、だれが進めたかを記録に残す
async fn keep_made(core: &Arc<Core>, t: &crate::task::TaskRec, run: u32) -> Result<()> {
    use crate::flow::{FlowEvent, FlowStatus};
    let Some(f) = t.flow.as_ref().filter(|f| f.agent().is_some()) else { return Ok(()) };
    let Some(since) = f.runs.iter().find(|r| r.n == run).map(|r| r.started_ms) else { return Ok(()) };
    let Some(by) = super::steps::made_by(core, t, since).await? else { return Ok(()) };
    let made = crate::pick::Made { session: Some(by.id), agent: by.agent, pick: by.pick };
    let id = t.id.clone();
    with_tasks(core, move |t| {
        t.flow(&id, |t| {
            let now = t.flow.as_ref().is_some_and(|f| matches!(f.status, FlowStatus::Running { run: r } if r == run));
            Ok(now.then_some(FlowEvent::Made { n: run, made }))
        })
    })
    .await
    .map(|_| ())
}

/// 段に当たるエージェントとモデルと、それをタスクの worktree `dir` に立てるコマンド。`dir` が無ければ(タスクのリード宛てで
/// なければ)、コマンドの代わりに、立てるのはリードだと言う。プロファイルが無いときと、リードが自分で進める段には、何も
/// 言わない。引くのは本体の環境の設定なので、立てるときに引き直したものと違えば、立てるときの方が勝つ
fn start_hint(
    role: crate::session::Role,
    tier: crate::workflow::Tier,
    dir: Option<&str>,
    profiles: Result<Option<crate::profile::Profiles>>,
) -> String {
    // エージェントの段の役は、lead か implement だけ
    if role == crate::session::Role::Lead {
        return String::new();
    }
    let picked = profiles.and_then(|p| {
        p.map(|p| p.pick(None).map(|(n, p)| (n.to_string(), p.get(Some(role), tier).clone()))).transpose()
    });
    let (name, a) = match picked {
        Ok(None) => return String::new(),
        Ok(Some(x)) => x,
        // 間違いの中身は、設定の文を含みうるので出さない
        Err(_) => return "プロファイルが使えない(`garenne profile check` で間違いを見る)。".into(),
    };
    let how = match dir {
        Some(d) => format!(
            "立てるなら `garenne start --tier {} --role {} --cwd {} <頼むこと>`",
            tier.name(),
            role.name(),
            crate::wrap::sh_quote(d)
        ),
        None => "立てるのはタスクのリード(ほかのセッションが立てると、タスクに入らない)".into(),
    };
    format!("プロファイル {name} では {a}に当たる。{how}。")
}

/// ワークフローのことを知らせる先。マージするかを窓口が決めるなら、窓口(いなければ、ほかと同じ)
async fn flow_contact(core: &Arc<Core>, t: &crate::task::TaskRec) -> Option<String> {
    if t.flow.as_ref().is_some_and(|f| f.desk_decides())
        && let Ok(desk) = holder_of(core, crate::session::Role::Desk).await
    {
        return Some(desk);
    }
    contact(core, t).await
}

/// 人に上げられるか:リードに渡されて止まっているか、窓口に任せたマージか、人が文で答えて、返事を待っている
fn raises(t: &crate::task::TaskRec, f: &crate::flow::Flow) -> bool {
    f.lead_can_fix() || f.at_limit() || f.left_to_desk() || t.heard_on(&crate::ask::flow_id(&t.id, f.asked)).is_some()
}

/// 上限まで落ちた段を、窓口が人に聞かずにやり直してよいか(窓口からの頼みか)
async fn fixed(core: &Arc<Core>, from: &Option<String>, t: &crate::task::TaskRec) -> Result<bool> {
    Ok(caller(core, from).await?.role() == Some(crate::session::Role::Desk) && fixed_now(core, t).await?)
}

/// 上限まで落ちたあとに直したものがコミットしてあり、任せる範囲の表で、やり直しを任せてあるか
pub(super) async fn fixed_now(core: &Arc<Core>, t: &crate::task::TaskRec) -> Result<bool> {
    Ok(fixed_head(core, t).await?.is_some())
}

/// 同じく、そのときの commit(コミットしていない変更が残っていれば無し)
async fn fixed_head(core: &Arc<Core>, t: &crate::task::TaskRec) -> Result<Option<String>> {
    let Some(head) = new_head(core, t).await? else { return Ok(None) };
    let dir = PathBuf::from(&t.worktree);
    Ok(tokio::task::spawn_blocking(move || clean_head(&dir)).await??.ok().filter(|h| *h == head))
}

/// 上限まで落ちたあとに、だれも見ていない commit が入ったなら、それ。直したあとで人に上げたものと、人が文で答えてから
/// まだ直していないものは、人の答えやリードの返事を待つので、入れない。人に出すかはこれで決める(続きを直しかけただけで、
/// 引っ込めた質問がまた出ないように)
pub(super) async fn new_head(core: &Arc<Core>, t: &crate::task::TaskRec) -> Result<Option<String>> {
    let Some(f) = t.flow.as_ref() else { return Ok(None) };
    let Some(asked) = f.failed_commit() else { return Ok(None) };
    if scope_of(core, crate::scope::Kind::Redo, &t.repo).await? == crate::scope::Level::Ask {
        return Ok(None);
    }
    let dir = PathBuf::from(&t.worktree);
    let from = asked.to_string();
    let look = move || {
        let head = crate::worktree::git(&dir, &["rev-parse", "HEAD"])?;
        // 中身の変わらない commit は、直したことにしない
        let tree = |c: &str| crate::worktree::git(&dir, &["rev-parse", &format!("{c}^{{tree}}")]);
        let same = head == from || tree(&head)? == tree(&from)?;
        Ok::<_, anyhow::Error>((head, same))
    };
    let (head, same) = tokio::task::spawn_blocking(look).await??;
    let raised = f.raised.is_some() && f.raised_head.as_ref() == Some(&head);
    let heard = t.heard_on(&crate::ask::flow_id(&t.id, f.asked)).is_some_and(|h| h.head.as_ref() == Some(&head));
    Ok((!same && !raised && !heard).then_some(head))
}

/// 止まって聞いた commit(直してから上げたなら、上げたときのもの)のあとに進んでいるなら、中身も変わったか。進んでいなければ無し
/// (`FlowProceed` が断る形と合わせる)
pub(super) async fn moved(t: &crate::task::TaskRec) -> Option<bool> {
    let f = t.flow.as_ref()?;
    let crate::flow::FlowStatus::Asking { head: asked, .. } = &f.status else { return None };
    let asked = f.raised_head.as_ref().or(asked.as_ref())?.clone();
    let dir = PathBuf::from(&t.worktree);
    let look = move || {
        let git = |a: &str| crate::worktree::git(&dir, &["rev-parse", a]).ok();
        let head = git("HEAD")?;
        (head != asked).then(|| git("HEAD^{tree}") != git(&format!("{asked}^{{tree}}")))
    };
    tokio::task::spawn_blocking(look).await.ok().flatten()
}

/// 上限まで落ちた段が、直してコミットされたら、やり直すかを窓口に聞く(人の画面からは引っ込める)
pub(super) async fn watch_fixed(core: Arc<Core>) {
    let every = std::env::var("GARENNE_FIXED_POLL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(5000);
    let mut told = std::collections::BTreeMap::new();
    loop {
        tokio::time::sleep(Duration::from_millis(every)).await;
        let tasks = with_tasks(&core, |t| {
            let failed =
                |t: &&crate::task::TaskRec| !t.closed && t.flow.as_ref().is_some_and(|f| f.failed_commit().is_some());
            Ok(t.all().filter(failed).cloned().collect::<Vec<_>>())
        });
        let mut now = std::collections::BTreeMap::new();
        for t in tasks.await.unwrap_or_default() {
            let Some(id) = t.flow.as_ref().map(|f| crate::ask::flow_id(&t.id, f.asked)) else { continue };
            let desk = holder_of(&core, crate::session::Role::Desk).await.ok();
            let no_desk = desk.is_none();
            let to = desk.filter(|_| t.open_holds().next().is_none());
            // コミットしていない変更が残っていても、人からは引っ込むので、窓口には知らせる。片付いたら、やり直せると知らせ直す
            let head = new_head(&core, &t).await.unwrap_or_default();
            let clean = head.is_some() && fixed_head(&core, &t).await.is_ok_and(|h| h.is_some());
            let seen = head.clone();
            let before: Option<(String, String, bool)> = told.get(&id).cloned().flatten();
            let known = |to: &String, head: &String| {
                before.as_ref().is_some_and(|(t, h, c)| (t, h) == (to, head) && (*c || !clean))
            };
            if let Some((to, head)) = to.zip(head).filter(|(to, head)| !known(to, head)) {
                let next = if clean {
                    format!("差分を見て、やり直してよければ `garenne answer {id} retry`(人の言葉は要らない)。")
                } else {
                    "ただ、コミットしていない変更が残っているので、まだやり直せない。リードに片付けてもらう(いなければ、代わりに見る)。".into()
                };
                let body = format!(
                    "タスク {}「{}」:決めた回数まで落ちて止まっていたが、直したものがコミットされた。人には出していない。{next}直っていない・頼まれたことが変わる、などがあれば、人に聞く。",
                    t.id, t.title
                );
                // 届けられなければ、次の回にもう一度
                if !tell(&core, &t, &to, crate::proto::Kind::Question, body).await {
                    continue;
                }
                now.insert(id, Some((to, head, clean)));
            } else if no_desk && let Some(head) = seen {
                // 窓口がいなければ人に出すので、画面に流し直す
                let ready = clean && super::tasks::task_state(&core, &t).await == super::tasks::Doing::Rested;
                now.insert(id, Some((String::new(), head, ready)));
            } else {
                now.insert(id, before);
            }
        }
        if now != told {
            core.touch();
            told = now;
        }
    }
}

/// 番や質問を知らせた相手がいなくなっていたら、今の宛て先に知らせ直す
pub(super) async fn retell_flow(core: &Arc<Core>, t: &crate::task::TaskRec) {
    let Some(f) = t.flow.as_ref().filter(|f| f.waiting()) else { return };
    let Some(to) = flow_contact(core, t).await.filter(|to| f.told_to.as_ref() != Some(to)) else { return };
    let (kind, body) = flow_notice(t, f, f.runs.last().map_or(0, |r| r.n), &to);
    if !tell(core, t, &to, kind, body).await {
        return;
    }
    let (id, seen) = (t.id.clone(), f.clone());
    let told = with_tasks(core, move |t| {
        t.flow(&id, |t| Ok((t.flow.as_ref() == Some(&seen)).then_some(crate::flow::FlowEvent::Told { to })))
    });
    if let Err(e) = told.await {
        eprintln!("garenne: タスク {} のワークフローを知らせ直したことを書けない: {e:#}", t.id);
    }
}

/// ワークフローを1つ進める。知らせる先がいない・知らせられないので進めなかったら false
pub(super) async fn flow_step(core: &Arc<Core>, t: &crate::task::TaskRec, action: crate::flow::Action) -> Result<bool> {
    use crate::flow::{Action, FlowEvent};
    let s = StepCtx::new(core, t)?;
    match action {
        Action::Ask { reason, limit } => {
            // 聞くのは、commit が分からなくてもする
            let d = PathBuf::from(&t.worktree);
            let head = tokio::task::spawn_blocking(move || crate::worktree::git(&d, &["rev-parse", "HEAD"]).ok());
            s.write(FlowEvent::Asked { reason, limit, head: head.await? }).await.map(|_| true)
        }
        Action::Tell => {
            // 知らせられなければ、知らせたことにしない(見張りの次の回に、もう一度知らせる)
            let Some(to) = flow_contact(core, t).await else { return Ok(false) };
            let (kind, body) = flow_notice(t, s.f, 0, &to);
            if !tell(core, t, &to, kind, body).await {
                return Ok(false);
            }
            s.write(FlowEvent::Told { to }).await.map(|_| true)
        }
        Action::Agent => agent_step(&s).await,
        Action::Script(argv) => script_step(&s, Some(argv)).await,
        Action::OpenPr => open_pr_step(&s).await,
        Action::Gate(require) => gate_step(&s, require).await,
        Action::Merge => merge_step(&s).await,
        Action::Nits => nits_step(&s).await,
        Action::Checks => script_step(&s, None).await,
        Action::Review(r) => review_step(&s, r).await,
        Action::Verify(tier) => verify_step(&s, tier).await,
        Action::Skip => skip_step(&s).await,
    }
}

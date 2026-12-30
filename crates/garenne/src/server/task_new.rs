//! タスクを立てる。

use super::*;

/// 頼まれたタスクを立てる。セッションから頼むなら、始める余裕があるかを先に見る(人が自分で頼んだものは、そのまま立てる)
pub(super) async fn task_new_asked(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    let Op::TaskNew { agent, said, .. } = &op else { unreachable!() };
    let (agent, said) = (*agent, crate::ask::check_note(said.clone())?);
    // チケットを渡すのと重なって、上限を越えないように
    let _one = core.giving.lock().await;
    let who = caller(core, &from).await?;
    let human = who.human();
    with_tasks(core, move |t| access::new_task(&who, t)).await?;
    let look = if human {
        look_room(core, agent).await.ok()
    } else {
        check_room(core, agent, None, said.is_some(), None, None).await?
    };
    let res = task_new(core, op, from).await?;
    if let (Some(look), Some(t)) = (look, res.tasks.as_ref().and_then(|v| v.first())) {
        let ev = crate::room::Event::Started {
            task: t.id.clone(),
            ticket: None,
            human: human || !look.open(),
            taken: false,
        };
        keep_look(core, ev, look).await;
    }
    Ok(res)
}

/// タスクを立てる:worktree の枠を用意し、その中にリードを立てる
pub(super) async fn task_new(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    use crate::session::Role;
    let Op::TaskNew { title, body, cwd, base, name, agent, named, model, effort, env, cols, rows, said: _ } = op else {
        unreachable!()
    };
    let rec = make_task(core, Plan { title, body, cwd, base, name, take: None }, &from).await?;
    let id = rec.id.clone();

    // リードを、枠の中に立てる
    let mut env = env;
    env.insert(crate::task::TASK_ENV.into(), id.clone());
    // 頼んだ人のフォルダの PWD を持ち込まない(Start が作業フォルダに合わせる)
    let prompt = format!("{}\n{}\n", lead_prompt(&rec), scope_text(core).await?);
    let started = Box::pin(sessions_op(
        core,
        Op::Start {
            agent,
            model,
            effort,
            tier: None,
            why: Some(crate::pick::Why::of(named)),
            choices: Vec::new(),
            prompt: Some(prompt),
            cwd: rec.worktree.clone(),
            env,
            cols,
            rows,
            role: Some(Role::Lead),
            no_role: false,
            for_task: Some(id.clone()),
        },
        from,
    ))
    .await;
    // 立ったセッション(役が付かなくても、記録に入れられなくても、立ってはいる)
    let mut spawned: Option<String> = None;
    let joined: Result<(String, crate::task::TaskRec)> = async {
        let r = started?;
        let lead = r.session.context("リードの ID が返らなかった")?;
        spawned = Some(lead.clone());
        // 役が付かなかったら、動いているかを聞き直す。終わったと分かったものだけリードにせず、聞けなかった
        // だけなら役を付け直す(持ち手の答えが遅れただけで、動いているリードを止めないように)
        if r.role != Some(Role::Lead) {
            let l2 = lead.clone();
            let srec = with_sessions(core, move |s, _| s.get(&l2).cloned().context("立てたリードの記録が無い")).await?;
            if let Ok(false) = agent_running(core, &srec).await {
                bail!("{lead} は立ったが、すぐ終わった");
            }
            let l2 = lead.clone();
            with_sessions(core, move |s, _| s.set_role(&l2, Some(Role::Lead)))
                .await
                .with_context(|| format!("{lead} は立ったが、リードの役を付けられない"))?;
        }
        let (id2, lead2) = (id.clone(), lead.clone());
        let rec = with_tasks(core, move |t| t.join(&id2, &lead2, true)).await?;
        Ok((lead, rec))
    }
    .await;
    match joined {
        Ok((lead, rec)) => Ok(Response {
            ok: true,
            session: Some(lead),
            role: Some(Role::Lead),
            tasks: Some(vec![rec]),
            ..Default::default()
        }),
        Err(e) => {
            // 立ったセッションは止める(終わりにしたタスクのリードのつもりで、枠の中で動き続けないように)
            if let Some(s) = spawned
                && let Err(se) = Box::pin(sessions_op(core, Op::Stop { id: s.clone() }, None)).await
            {
                eprintln!("garenne: タスク {id} のために立てた {s} を止められない: {se:#}");
            }
            let (id2, why) = (id.clone(), format!("リードを立てられなかった: {e:#}"));
            let _ = with_tasks(core, move |t| t.close(&id2, &why)).await;
            bail!(
                "タスク {id} の worktree は {} に用意したが、リードを立てられなかった(タスクは終わりにした): {e:#}",
                rec.worktree
            )
        }
    }
}

/// 用意するタスク。`take` は、リードがもう1つのタスクとして始めるチケット(無ければ、新しいリードを立てる)
pub(super) struct Plan {
    pub title: String,
    pub body: Option<String>,
    pub cwd: String,
    pub base: Option<String>,
    pub name: Option<String>,
    pub take: Option<crate::ticket::Ticket>,
}

/// タスクを用意してよいか。親のタスクを返す(もう1つのタスクは、今のタスクの子ではない)
async fn may_make(
    core: &Arc<Core>,
    take: &Option<crate::ticket::Ticket>,
    from: &Option<String>,
) -> Result<Option<String>> {
    let (who, take) = (caller(core, from).await?, take.clone());
    with_tasks(core, move |t| match &take {
        Some(k) => access::take_ticket(&who, k, t).map(|()| None),
        None => access::new_task(&who, t),
    })
    .await
}

/// worktree の枠を用意し、リードのいないタスクを記録する
pub(super) async fn make_task(core: &Arc<Core>, plan: Plan, from: &Option<String>) -> Result<crate::task::TaskRec> {
    use crate::worktree::{self, Repo};
    let Plan { title, body, cwd, base, name, take } = plan;
    let title = check_title(&title, "タスクの題")?;
    if !Path::new(&cwd).is_absolute() {
        bail!("作業フォルダが絶対パスでない: {cwd}");
    }
    may_make(core, &take, from).await?;
    let id = with_tasks(core, |t| t.mint_id()).await?;
    // リポジトリと分ける元を先に決める(ネットワークに出る fetch を、枠の鍵の外でする)
    let (id2, name2) = (id.clone(), name.clone());
    let title2 = title.clone();
    let planned = tokio::task::spawn_blocking(move || -> Result<(Repo, String, String, String)> {
        let repo = Repo::find(Path::new(&cwd))?;
        let (base, start) = repo.start_point(base.as_deref())?;
        let owner = repo.branch_owner().unwrap_or_else(|| "garenne".into());
        let word = match name2 {
            Some(n) => {
                let s = worktree::slug(&n);
                if s.is_empty() {
                    bail!("ブランチの名前に入れる語には、英数字を入れる: {n:?}");
                }
                s
            }
            None => Some(worktree::slug(&title2)).filter(|s| !s.is_empty()).unwrap_or_else(|| "task".into()),
        };
        let short = id2.trim_start_matches("t-");
        Ok((repo, base, start, format!("{owner}/{word}-{short}")))
    })
    .await?;
    let (repo, base, start, branch) = match planned {
        Ok(p) => p,
        Err(e) => {
            release_task(core, &id).await?;
            return Err(e);
        }
    };
    // 枠の置き場の中で、止まっていない記録のセッションのうち、自分で終わったと分かったものは数えない
    // (終わっても止まった印が付かないので、記録だけで数えると、その枠がずっと使い回されなくなる)
    let root = worktree::root()?;
    let root_c = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    let root2 = root.clone();
    let near: Vec<crate::session::SessionRec> = with_sessions(core, move |s, _| {
        Ok(s.all()
            .filter(|r| !r.stopped && (Path::new(&r.cwd).starts_with(&root2) || Path::new(&r.cwd).starts_with(&root_c)))
            .cloned()
            .collect())
    })
    .await?;
    // 動いているかは、鍵の外でまとめて同時に聞く(記録が増えても、ほかの頼みを待たせないように)
    let mut asks = tokio::task::JoinSet::new();
    for r in near {
        let c = core.clone();
        asks.spawn(async move {
            // 聞けないものは、動いているとみなす(動いているセッションの枠を使わないように)
            let live = !matches!(agent_running(&c, &r).await, Ok(false));
            live.then(|| std::fs::canonicalize(&r.cwd).unwrap_or_else(|_| r.cwd.clone().into()))
        });
    }
    let mut busy: Vec<std::path::PathBuf> = Vec::new();
    while let Some(got) = asks.join_next().await {
        busy.extend(got.ok().flatten());
    }
    // 枠を選んで記録するまでを1つずつにする(同時に頼まれても、同じ枠を選ばないように)
    let slots = core.slots.lock().await;
    // git と持ち手と鍵を待つあいだに、呼び手の役が外されたかもしれないので、枠を選ぶ前に確かめ直す
    let parent = match may_make(core, &take, from).await {
        Ok(p) => p,
        Err(e) => {
            release_task(core, &id).await?;
            return Err(e);
        }
    };
    // 開いているタスクの枠は使わない
    let mut used = with_tasks(core, |t| Ok(t.used_worktrees())).await?;
    let title3 = title.clone();
    let prepared = tokio::task::spawn_blocking(move || -> Result<crate::task::Created> {
        let dir = repo.slots_dir(&root)?;
        for cwd in busy {
            // セッションの作業フォルダが枠の中なら、その枠を使っているとみなす
            if let Ok(rest) = cwd.strip_prefix(&dir)
                && let Some(first) = rest.components().next()
            {
                used.insert(dir.join(first));
            }
        }
        let slot = repo.prepare_slot(&root, &used, &branch, &start)?;
        let origin = crate::github::destination(&slot);
        Ok(crate::task::Created {
            origin,
            title: title3,
            body: None,
            repo: repo.top.to_string_lossy().into_owned(),
            base,
            start,
            branch,
            worktree: slot.to_string_lossy().into_owned(),
            parent: None,
            by: None,
        })
    })
    .await?;
    let created = match prepared {
        Ok(mut c) => {
            c.body = body.clone();
            c.parent = parent;
            c.by = from.clone();
            c
        }
        Err(e) => {
            release_task(core, &id).await?;
            return Err(e);
        }
    };
    let id2 = id.clone();
    let rec = with_tasks(core, move |t| t.create(&id2, created)).await?;
    drop(slots);
    Ok(rec)
}

/// リードに渡す最初のプロンプト
pub(super) fn lead_prompt(t: &crate::task::TaskRec) -> String {
    let mut p = format!("garenne のタスク {} のリードとして動く。\n\n題: {}\n", t.id, t.title);
    if let Some(b) = &t.body {
        p.push_str(&format!("\n{b}\n"));
    }
    p.push_str(&format!(
        "\n作業場所はこの worktree({})で、ブランチは {}({} から切った)。タスクの記録は `garenne task show {}` で読める。\n",
        t.worktree, t.branch, t.start, t.id
    ));
    p.push_str(
        "\n設計や進め方で決めたこと(人に確かめて決まったことも)は、`garenne decision add <要約> --body <理由>` で記録する。\
         迷ったら、前に決まったことを `garenne decision list --grep <語>` で引く(ほかのタスクの決定も引ける)。\n",
    );
    p.push_str(
        "\n人に決めてもらうことがあれば、`garenne ask <聞くこと> --choice <選べること> --choice <…> --background <背景と自分の見立て>` で\
         聞く。人の画面に出て、答えは知らせで届く。人が口で答えたら、その言葉を `--human` に添えて `garenne answer` で記録する。\
         答えなくても進めることや、答えるのに要るもの(確かめの結果・画像・見立て)がそろっていないことは、まだ聞かない。\
         答えで変わるところが一部だけなら、`--blocks <止まるもの>` を足して、ほかは答えを待たずに進める。\n",
    );
    p.push_str(
        "\nマージの前などに確かめることがあれば(人が「スクショを見てから」と言ったときも)、先に `garenne task hold add <何を待つか>` で\
         付けておく。済むまで、本体はこのタスクについて人に聞かない。済んだら `garenne task hold done <番号> --note <確かめた結果>` で、\
         結果を添えて聞く。\n",
    );
    p.push_str(
        "\n変更を人に見てほしいときは、`garenne request-review <聞くこと>` で頼む(意図・妥当だと考える理由・ほかの案・見てほしいところを\
         書く。確かめたことは本体が記録から埋めるので、方針の検査を先に `garenne queue run --` で流しておく。書き方は `--help`)。\n",
    );
    p.push_str(
        "\n自分の変更をほかのエージェントに見せるときは、コミットしてから `garenne review` を流す(既定は Codex。数分かかるので、裏で流す。\
         `--purpose` に目的を書くと、目的とのずれも見る。積んだ PR なら `--base <下のブランチ>`)。`codex` を直に呼んでレビューを頼まない。\n",
    );
    p.push_str(
        "\n実装を任せるなら、`garenne start claude --role implement <頼むこと>` で立てる。立てたセッションは、\
         このタスクに入る。役はあとから `garenne role <ID> implement` \
         で付け外しできる(このタスクの中のセッションだけ)。任せたセッションには、報告と質問を \
         `garenne notify --up --kind report` で送るよう頼む(このセッションに届く)。このセッションの報告と質問も、\
         `garenne notify --up` で上(親のタスクのリードか窓口)に送る。\n",
    );
    p.push_str(
        "\n重い処理(ビルド・試験や検査の全部)は、頭に `garenne queue run --` を付けて流す(例:\
         `garenne queue run -- nix flake check`、`garenne queue run -- nix develop -c cargo test`。ほかのタスクと重ならないよう、\
         順番を待つ。待つことがあるので、裏で流すか、時間切れを長くする)。マージ待ちの検査なら `--priority merge`、試しの\
         確認なら `--priority trial`、試験を1つ2つだけなら `--weight light` を足す。実装を任せたセッションにも、そう頼む。\
         様子は `garenne queue` で見る。\n",
    );
    p.push_str(
        "\nこのタスクに入れない別の仕事に気付いたら、`garenne ticket add <題> --body <説明>` で候補として書き残す\
         (やるかどうかは人が選ぶ)。\n",
    );
    p.push_str(
        "\n検査・CI・マージ・答えを待つあいだに、このタスクで進められるところが無ければ、`garenne ticket leads` で渡せるチケットを見て、\
         同じリポジトリの未着手のもの1つを `garenne ticket take <ID> --why <選んだ理由>` で自分で始めてよい。別の worktree のもう1つの\
         タスクになる。本体は、コマンドを打ったフォルダで、どちらのタスクのことかを見分ける。シェルは、次のコマンドで元のフォルダに\
         戻ることがあるので、もう1つのタスクのコマンドには、git も含めて、毎回 `cd <その worktree> && ` を付ける。PR を結び付ける・ワークフローを\
         進める・終わりにする頼みには、タスクの ID も付ける。元のタスクの待ちが終わったら、元のほうを先に進める。会話が長くなっているなら始めず、\
         新しいリードに任せる。\n",
    );
    p.push_str(
        "\n出す PR は、計画を決めたら `garenne task pr plan <題>` で1つずつ予定に足し(このチケットの最後の PR なら `--last`、続きがあるなら `--more` を付ける。最後の PR がマージされたら、本体がチケットを済みにする)、作ったら \
         `garenne task pr link <予定の番号> <PR の番号か URL>` で結び付ける。PR を出さないタスクなら、終わったら \
         `garenne task done`。前の PR の上に積むなら `--on <下の番号>` を足す。下がマージされたら、本体が取り込みを GitHub に頼み、\
         知らせる。\n",
    );
    // 本体が見張るときだけ、本体が片付けると書く(見張らないなら、自分で片付ける)
    if task_poll_interval().is_some() {
        p.push_str(
            "予定の PR がどれもマージされたら(PR を出さないタスクは done のあと)、`garenne task clean` で片付ける\
             (このセッションも止まる)。頼み忘れても、このセッションが待っているときに本体が片付ける。マージされずに\
             閉じた PR や、片付けられない理由は、本体が知らせる。\n",
        );
    } else {
        p.push_str(
            "予定の PR がどれもマージされたら(PR を出さないタスクは done のあと)、`garenne task clean` で片付ける\
             (このセッションも止まる)。閉じた PR の状態は `garenne task refresh` で聞き直せる。\n",
        );
    }
    p
}

/// 押さえたタスクの ID を放す(立てられなかったとき)
pub(super) async fn release_task(core: &Arc<Core>, id: &str) -> Result<()> {
    let id = id.to_string();
    with_tasks(core, move |t| {
        t.release(&id);
        Ok(())
    })
    .await
}

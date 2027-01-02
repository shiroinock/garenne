use super::ask_cmd::print_asks;
use super::session_cmd::{attach_to, own_env};
use super::task_request::{task_act, task_id, task_id_for};
use super::text_arg::{description, text_of};
use super::{FlowCmd, HoldCmd, PrCmd, TaskCmd};
use anyhow::{Context, Result, bail};
use garenne::ask::Of;
use garenne::proto::Op;
use garenne::{client, data_dir, visible};

pub(crate) async fn task_cmd(sock: &std::path::Path, cmd: TaskCmd) -> Result<()> {
    match cmd {
        TaskCmd::New { title, body, base, name, agent, model, effort, cwd, human, attach } => {
            // 標準入力を読み切ると、つないだあとに人が打てない
            if attach && body.as_deref() == Some("-") {
                bail!("--body - と --attach は、一緒に使えない(立ててから `garenne attach` でつなぐ)");
            }
            let body = description(body)?;
            let cwd = match cwd {
                Some(c) => std::path::absolute(c)?,
                None => std::env::current_dir()?,
            };
            let cwd = cwd.into_os_string().into_string().map_err(|_| anyhow::anyhow!("作業フォルダが UTF-8 でない"))?;
            let env =
                std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
            let (cols, rows) = garenne_pty::client::terminal_size();
            let named = Some(agent.is_some() || model.is_some());
            let agent = agent.unwrap_or(garenne::session::Agent::Claude);
            let op =
                Op::TaskNew { title, body, cwd, base, name, agent, named, model, effort, env, cols, rows, said: human };
            let (res, _) = client::request(sock, op).await?;
            let t = res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")?;
            let lead = res.session.context("本体がタスクリードの ID を返さなかった")?;
            eprintln!(
                "garenne: タスク {} の worktree は {}(ブランチ {})",
                t.id,
                visible(&t.worktree),
                visible(&t.branch)
            );
            eprintln!("garenne: タスクリードは {lead}");
            if let Some(h) = &res.hint {
                eprintln!("garenne: {}", visible(h));
            }
            if !attach {
                println!("{}", t.id);
                return Ok(());
            }
            attach_to(sock, &lead).await
        }
        TaskCmd::List { json } => {
            let (res, _) = client::request(sock, Op::Tasks).await?;
            let list = res.tasks.unwrap_or_default();
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for t in &list {
                    let state = if t.closed { "closed" } else { "open" };
                    let lead = t.lead.as_deref().unwrap_or("-");
                    println!("{}\t{state}\t{lead}\t{}\t{}", t.id, visible(&t.branch), visible(&t.title));
                }
            }
            Ok(())
        }
        TaskCmd::Show { id, json } => {
            let (res, _) = client::request(sock, Op::Task { id }).await?;
            let t = res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")?;
            let (res, _) = client::request(sock, Op::Sessions).await?;
            let lead = res.sessions.unwrap_or_default().into_iter().find(|s| Some(&s.rec.id) == t.lead.as_ref());
            let stage = lead.filter(|s| s.state == "running").and_then(|s| s.rec.stage);
            if json {
                let mut v = serde_json::to_value(&t)?;
                if let (Some(s), Some(o)) = (stage, v.as_object_mut()) {
                    o.insert("lead_stage".into(), serde_json::to_value(s)?);
                }
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(());
            }
            // 人に出しているかは、本体が決める(知らせる先がいるかも見るので)
            let (res, _) = client::request(sock, Op::Asks).await?;
            print_task(&t, &res.quiet.unwrap_or_default(), stage);
            Ok(())
        }
        TaskCmd::Pr { cmd } => {
            use garenne::proto::TaskAct;
            let read =
                |p: &std::path::Path| std::fs::read_to_string(p).with_context(|| format!("{} を読めない", p.display()));
            let mut body = None;
            let (id, act) = match cmd {
                PrCmd::Plan { title, body_file, on, mut ticket, more, task } => {
                    body = body_file.as_deref().map(read).transpose()?;
                    // 本文の無い予定だけが残らないように、足す前に見る
                    if body.as_ref().is_some_and(|b| b.trim().is_empty()) {
                        bail!("PR の本文が空");
                    }
                    let also = ticket.split_off(ticket.len().min(1));
                    (task, TaskAct::Plan { title, ticket: ticket.pop(), on, also, more: more.said() })
                }
                PrCmd::Write { n, body_file, title, task } => {
                    (task, TaskAct::WritePr { n, title, body: read(&body_file)? })
                }
                PrCmd::Link { n, pr, more, task } => (task, TaskAct::Link { n, pr, more: more.said() }),
                PrCmd::Mark { n, more, task } => {
                    let more = more.said().context("--last か --more を付ける")?;
                    (task, TaskAct::Mark { n, more })
                }
                PrCmd::Drop { n, task } => (task, TaskAct::Drop { n }),
                PrCmd::Stack { n, on, none: _, task } => (task, TaskAct::Stack { n, on }),
                PrCmd::Answer { n, replace_with, cancel: _, task } => (task, TaskAct::Answer { n, replace_with }),
            };
            let plan = matches!(act, TaskAct::Plan { .. });
            let ticket = if let TaskAct::Plan { ticket, .. } = &act { ticket.clone() } else { None };
            // 予定と本文は直せるので、フォルダで決めてよい
            let sure = !matches!(act, TaskAct::Plan { .. } | TaskAct::WritePr { .. });
            let id = task_id_for(sock, id, ticket, sure).await?;
            let t = task_act(sock, id.clone(), act).await?;
            if plan {
                // 足した予定の番号を出す
                let n = t.prs.iter().map(|p| p.n).max().unwrap_or(0);
                println!("{n}");
                if let Some(body) = body {
                    task_act(sock, id, TaskAct::WritePr { n, title: None, body }).await?;
                }
            } else {
                print_prs(&t);
            }
            Ok(())
        }
        TaskCmd::Flow { cmd } => {
            use garenne::proto::TaskAct;
            let (id, act) = match cmd {
                FlowCmd::Start { workflow, ticket, task } => {
                    use garenne::workflow::{load_text, user_dir};
                    let (def, _) = load_text(user_dir().as_deref(), &workflow)?;
                    (task, TaskAct::FlowStart { name: workflow, def, ticket, named: false })
                }
                FlowCmd::Done { n, task } => (task, TaskAct::FlowDone { run: n }),
                FlowCmd::Judge { n, accept, reject, task } => {
                    (task, TaskAct::FlowJudge { run: n, judgements: judgements(&accept, &reject)? })
                }
                FlowCmd::Retry { task } => (task, TaskAct::FlowRetry),
                FlowCmd::Stop { task } => (task, TaskAct::FlowStop),
                FlowCmd::Log { n, task } => {
                    let res = client::lookup(sock, Op::Task { id: task_id(sock, task).await? }).await?;
                    let t = res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")?;
                    let run = t.flow.as_ref().and_then(|f| f.runs.iter().find(|r| r.n == n));
                    let run = run.with_context(|| format!("動かした段 {n} が無い"))?;
                    let out = run.output.as_ref().with_context(|| format!("段 {}({n})の出力は無い", run.step))?;
                    // 成果物は書き換わらないので、本体を通さずに読む
                    let out = garenne::blob::get(&data_dir(), out)?;
                    // 端末に出すときだけ、画面を操作する文字を通さない(ファイルやほかのコマンドには、そのまま渡す)
                    if std::io::IsTerminal::is_terminal(&std::io::stdout()) {
                        print!("{}", garenne::visible_output(&out));
                    } else {
                        std::io::Write::write_all(&mut std::io::stdout(), &out)?;
                    }
                    return Ok(());
                }
                FlowCmd::Evidence { n, to, task } => {
                    let res = client::lookup(sock, Op::Task { id: task_id(sock, task).await? }).await?;
                    let t = res.tasks.and_then(|v| v.into_iter().next()).context("本体がタスクを返さなかった")?;
                    let run = t.flow.as_ref().and_then(|f| f.runs.iter().find(|r| r.n == n));
                    let run = run.with_context(|| format!("動かした段 {n} が無い"))?;
                    let v = run.verify.as_ref().with_context(|| format!("段 {}({n})に証拠は無い", run.step))?;
                    for p in garenne::verify::write_evidence(&data_dir(), &v.checks, &to)? {
                        println!("{}", visible(&p.display().to_string()));
                    }
                    return Ok(());
                }
            };
            let ticket = if let TaskAct::FlowStart { ticket, .. } = &act { ticket.clone() } else { None };
            let t = task_act(sock, task_id_for(sock, id, ticket, true).await?, act).await?;
            print_flow(&t);
            Ok(())
        }
        TaskCmd::Hold { cmd } => {
            use garenne::proto::TaskAct;
            let (id, act) = match cmd {
                HoldCmd::Add { why, task } => (task, TaskAct::Hold { why }),
                HoldCmd::Done { n, note, task } => (
                    task,
                    TaskAct::HoldDone {
                        n, note: text_of(note, "確かめた結果", garenne::task::MAX_LONG_NOTE * 4)?
                    },
                ),
            };
            let add = matches!(act, TaskAct::Hold { .. });
            let t = task_act(sock, task_id(sock, id).await?, act).await?;
            if add {
                println!("{}", t.holds.last().map_or(0, |h| h.n));
            }
            let left: Vec<_> = t.open_holds().map(|h| h.why.as_str()).collect();
            match left.is_empty() {
                true => eprintln!("garenne: 待つことは残っていない。聞くことがあれば、人に出る"),
                false => eprintln!("garenne: 済むまで、人に出さない: {}", visible(&left.join("・"))),
            }
            Ok(())
        }
        TaskCmd::Refresh { id } => {
            let t = task_act(sock, task_id(sock, id).await?, garenne::proto::TaskAct::Refresh).await?;
            print_prs(&t);
            Ok(())
        }
        TaskCmd::Done { id } => {
            let t = task_act(sock, task_id_sure(sock, id).await?, garenne::proto::TaskAct::Done).await?;
            eprintln!("garenne: タスク {} を完了と決めた。片付けは `garenne task clean {}`", t.id, t.id);
            Ok(())
        }
        TaskCmd::Keep { id } => {
            let t = task_act(sock, task_id(sock, id).await?, garenne::proto::TaskAct::Keep).await?;
            eprintln!("garenne: タスク {} の枠に残った変更は、残す(様子が変われば、聞き直す)", t.id);
            Ok(())
        }
        TaskCmd::Word { ask, question, body } => {
            let Some(Of::Task(id)) = garenne::ask::of(&ask) else {
                bail!("聞いていることの ID でない: {ask:?}")
            };
            let id = id.to_string();
            task_act(sock, id, garenne::proto::TaskAct::Word { ask, question, body, unchecked: None }).await?;
            eprintln!("garenne: 質問の文を書いた。人には、これが題と説明として出る");
            Ok(())
        }
        TaskCmd::Raise { ask, note } => {
            let Some(Of::Task(id)) = garenne::ask::of(&ask) else {
                bail!("聞いていることの ID でない: {ask:?}")
            };
            let id = id.to_string();
            use garenne::proto::TaskAct;
            let flow = ask.contains("/flow-");
            let can_word = true;
            let act = match flow {
                true => TaskAct::FlowRaise { ask, note, can_word },
                false => TaskAct::LeftRaise { ask, note, can_word },
            };
            print_raised(&task_act(sock, id, act).await?);
            Ok(())
        }
        TaskCmd::Pause { id, reason, human } => {
            let (res, _) = client::request(sock, Op::PauseTask { id: id.clone(), reason, human }).await?;
            eprintln!("garenne: タスク {id} を中断した。続きから始めるなら `garenne task resume {id}`");
            if let Some(h) = res.hint {
                eprintln!("garenne: {}", visible(&h));
            }
            Ok(())
        }
        TaskCmd::Resume { id, no_start, human } => {
            let (env, (cols, rows)) = (own_env(), garenne_pty::client::terminal_size());
            let (res, _) =
                client::request(sock, Op::ResumeTask { id: id.clone(), only: no_start, human, env, cols, rows })
                    .await?;
            let lead = res.session.context("本体の答えが足りない")?;
            match res.resumed {
                true => eprintln!(
                    "garenne: タスク {id} の中断を解いて、会話の続きから始めた。開くなら `garenne attach {lead}`"
                ),
                false => eprintln!("garenne: タスク {id} の中断を解いた"),
            }
            if let Some(h) = res.hint {
                eprintln!("garenne: {}", visible(&h));
            }
            Ok(())
        }
        TaskCmd::Clean { id } => {
            let t = task_act(sock, task_id_sure(sock, id).await?, garenne::proto::TaskAct::Clean).await?;
            eprintln!("garenne: タスク {} を片付けた。枠 {} は空いた", t.id, visible(&t.worktree));
            Ok(())
        }
    }
}

/// `task_id` と同じく、あとから戻しにくい頼み(PR を結び付ける・ワークフローを進める・終わりにするなど)のとき。タスクを2つ持つあいだは、
/// フォルダだけでは決めない
async fn task_id_sure(sock: &std::path::Path, id: Option<String>) -> Result<String> {
    task_id_for(sock, id, None, true).await
}

fn print_task(t: &garenne::task::TaskRec, quiet: &[garenne::ask::Quiet], stage: Option<garenne::session::Stage>) {
    println!("タスク {}{}", t.id, if t.closed { "(終わった)" } else { "" });
    println!("題: {}", visible(&t.title));
    if let Some(b) = &t.body {
        println!("説明:");
        for l in b.lines() {
            println!("  {}", visible(l));
        }
    }
    println!("リポジトリ: {}", visible(&t.repo));
    println!("worktree: {}", visible(&t.worktree));
    println!("ブランチ: {}({} から)", visible(&t.branch), visible(&t.start));
    if let Some(p) = &t.parent {
        println!("親のタスク: {p}");
    }
    let at = stage.map_or(String::new(), |s| format!("({})", s.text()));
    println!("タスクリード: {}{at}", t.lead.as_deref().unwrap_or("-"));
    if !t.sessions.is_empty() {
        println!("セッション: {}", t.sessions.join(" "));
    }
    if !t.prs.is_empty() {
        println!("出す予定の PR:");
        print_prs(t);
    } else if t.done {
        println!("PR を出さずに完了と決めた");
    }
    print_flow(t);
    if !t.holds.is_empty() {
        println!("人に聞く前に待つこと:");
        for h in &t.holds {
            println!("  {}\t{}\t{}", h.n, if h.done.is_some() { "済んだ" } else { "待っている" }, visible(&h.why));
            for l in h.done.iter().flat_map(|d| &d.note).flat_map(|n| n.lines()) {
                println!("    {}", visible(l));
            }
        }
    }
    let asks = t.asks();
    if !asks.is_empty() {
        println!("答えを待っていること:");
        for a in &asks {
            if let Some(q) = quiet.iter().find(|q| q.ask.id == a.id) {
                println!("(「{}」を待っているので、まだ人に出していない)", visible(&q.why));
            }
            print_asks(std::slice::from_ref(a));
        }
    }
    if !t.answers.is_empty() {
        println!("答えたこと:");
        for a in &t.answers {
            let text = a.text.as_ref().map(|t| format!("({})", visible(t))).unwrap_or_default();
            let by = a.by.as_deref().unwrap_or(if a.screen { "人の画面" } else { "人の CLI" });
            println!("  {}\t{}{text}\t{by}", visible(&a.question), visible(&a.label));
            if let Some(n) = &a.note {
                println!("    ひとこと: {}", visible(n));
            }
            if let Some(n) = &a.said {
                println!("    人の指示: {}", visible(n));
            }
        }
    }
    if let Some(r) = &t.closed_reason {
        println!("終わった理由: {}", visible(r));
    }
}

fn print_raised(t: &garenne::task::TaskRec) {
    let left: Vec<_> = t.open_holds().map(|h| h.why.as_str()).collect();
    match left.is_empty() {
        true => eprintln!("garenne: 見立てを添えて、人に出した"),
        false => eprintln!(
            "garenne: 見立ては残したが、「{}」が済むまで人には出ない(済んだら `garenne task hold done`)",
            visible(&left.join("・"))
        ),
    }
}

/// `--accept 1,3`・`--accept 1:わけ`・`--reject 2:理由` を読む
fn judgements(accept: &[String], reject: &[String]) -> Result<Vec<garenne::flow::Judgement>> {
    let mut all = Vec::new();
    for (list, accept) in [(accept, true), (reject, false)] {
        for s in list {
            let (ns, reason) = match s.split_once([':', ':']) {
                Some((n, r)) => (n, Some(r.trim().to_string()).filter(|r| !r.is_empty())),
                None => (s.as_str(), None),
            };
            for n in ns.split(',') {
                let finding =
                    n.trim().parse().with_context(|| format!("指摘の番号でない: {n:?}(書き方は 1,3 か 2:理由)"))?;
                all.push(garenne::flow::Judgement { finding, accept, reason: reason.clone() });
            }
        }
    }
    Ok(all)
}

fn print_flow(t: &garenne::task::TaskRec) {
    use garenne::flow::{FlowStatus, RunResult};
    let Some(f) = &t.flow else { return };
    let state = match &f.status {
        FlowStatus::Ready => format!("段 {} をこれから始める", f.at),
        FlowStatus::Running { .. } if f.waits_on().is_some() => {
            format!("段 {}: {}を待っている", f.at, f.waits_on().unwrap_or(""))
        }
        FlowStatus::Running { run } => format!("段 {} を動かしている({run})", f.at),
        FlowStatus::Judging { run, .. } => format!("段 {} のレビュー({run})の、指摘の判定を待っている", f.at),
        FlowStatus::Asking { reason, .. } => format!("段 {} で止まって、答えを待っている: {reason}", f.at),
        FlowStatus::Done { .. } => "最後まで済んだ".into(),
        FlowStatus::Stopped => format!("段 {} でやめた", f.at),
    };
    println!("ワークフロー {}: {}", visible(&f.name), visible(&state));
    if f.active()
        && let Some((role, tier)) = f.agent()
    {
        println!("  今の段: 役 {}、重さ {}", role.name(), tier.name());
    }
    for r in &f.runs {
        let what = r.on_ci_text().unwrap_or_else(|| match r.result {
            None if f.judging().is_some_and(|(n, _)| n == r.n) => "指摘の判定を待っている",
            None => "動かしている",
            Some(RunResult::Passed) => "通った",
            Some(RunResult::Failed) => "落ちた",
            Some(RunResult::Interrupted) => "途中で止まった",
            Some(RunResult::Void) => "数えない",
            Some(RunResult::Skipped) => "流さずに通した",
            Some(RunResult::Waived) => "人が進めると決めた",
        });
        let why = r.exit.filter(|c| *c != 0).map(|c| format!("(終了コード {c})")).unwrap_or_default();
        let note = r.note.as_deref().map(|n| format!("\t{}", visible(n))).unwrap_or_default();
        let head = r.head.get(..7).unwrap_or(&r.head);
        let made = r.made_text().map(|m| format!("\t{}", visible(&m))).unwrap_or_default();
        println!("  {}\t{}\t{what}{why}\t{head}{made}{note}", r.n, visible(&r.step));
    }
}

fn print_prs(t: &garenne::task::TaskRec) {
    use garenne::task::PrState;
    for p in &t.prs {
        let state = match p.state {
            PrState::NotCreated => "未作成",
            PrState::Open => "開いている",
            PrState::Merged => "マージ済み",
            PrState::Closed => "閉じた(答えを待つ)",
            PrState::Superseded => "置き換えた",
            PrState::Cancelled => "取りやめ",
        };
        let rep = p.replaces.map(|r| format!("(PR {r} の置き換え)")).unwrap_or_default();
        let of = p.ticket.as_ref().map(|t| {
            let all: Vec<_> = std::iter::once(t).chain(&p.also).map(String::as_str).collect();
            let last = match p.more {
                Some(true) => "、続きがある",
                Some(false) => "、最後",
                None => "",
            };
            format!("(チケット {}{last})", all.join("・"))
        });
        let of = of.unwrap_or_default();
        println!(
            "  {}\t{state}\t{}\t{}{rep}{of}",
            p.n,
            p.url.as_deref().map(visible).unwrap_or("-".into()),
            visible(&p.title)
        );
    }
}

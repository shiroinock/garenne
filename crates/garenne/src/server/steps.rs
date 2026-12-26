//! ワークフローの段を、種類ごとに流す(どの段を流すかは `crate::flow` が決め、`flows.rs` が呼ぶ)。

use super::*;
use crate::flow::{Flow, FlowEvent, FlowStatus, Next, RunResult};
use crate::runner::Ended;
use crate::task::TaskRec;

/// 流している段の出力を書くところ(データの置き場の中。終わったら `blob` に移す)
pub(super) const STEP_TMP: &str = "blobs/tmp";

/// 1つの段のコマンドを待つ長さ
pub(super) fn step_timeout() -> Duration {
    let ms = std::env::var("GARENNE_STEP_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60 * 60 * 1000);
    Duration::from_millis(ms)
}

/// 前に流したコマンドが、子も含めていなくなるのを、少し待つ。いなくならなければ、残っているものの説明を返す
pub(super) async fn command_left(p: &crate::flow::Proc) -> Option<String> {
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        // 前の本体がいなくなれば、見張り役がコマンドを止めて終わる
        let left = if !proc_gone(p.pid, p.start) {
            format!("見張り役の PID {}", p.pid)
        } else {
            let (pid, start) = p.cmd?;
            if !proc_gone(pid, start) {
                // 見張り役だけが先にいなくなった。頭が同じものだと確かめられるので、グループごと止める
                crate::runner::kill_group(pid);
            } else if process_start(pid).is_some_and(|s| s != start) || !group_alive(pid) {
                // 同じ番号の別のプロセスがいるなら、元のグループはもう無い(残っているあいだは、番号が使い回されない)
                return None;
            }
            // 頭がいなくなって子だけが残ったものは、流したものだと確かめきれないので、止めずに聞く
            format!("プロセスグループ {pid}。`ps -g {pid}` などで見て、要らなければ止める")
        };
        if tokio::time::Instant::now() >= until {
            return Some(left);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 段を流すときに見ているタスクと、そのワークフローの様子
pub(super) struct StepCtx<'a> {
    core: &'a Arc<Core>,
    t: &'a TaskRec,
    pub(super) f: &'a Flow,
}

/// 今も `n` 番を動かしているか(やめられた・タスクが終わったら偽)
fn running(t: Option<&TaskRec>, n: u32) -> bool {
    t.is_some_and(|t| !t.closed && t.flow.as_ref().is_some_and(|f| f.status == FlowStatus::Running { run: n }))
}

impl<'a> StepCtx<'a> {
    pub(super) fn new(core: &'a Arc<Core>, t: &'a TaskRec) -> Result<Self> {
        Ok(StepCtx { core, t, f: t.flow.as_ref().context("ワークフローを進めていない")? })
    }

    fn dir(&self) -> PathBuf {
        PathBuf::from(&self.t.worktree)
    }

    /// 様子を見たときから変わっていなければ書く(あいだにやめられていたら、書かない)
    pub(super) async fn write(&self, ev: FlowEvent) -> Result<TaskRec> {
        let (id, seen) = (self.t.id.clone(), self.f.clone());
        with_tasks(self.core, move |t| t.flow(&id, |t| Ok((t.flow.as_ref() == Some(&seen)).then_some(ev)))).await
    }

    /// 本体の子として流す段を始め、番号と、流す commit を返す。流さないとき(今の worktree では流せないので聞いた・
    /// あいだにやめられた)は None
    async fn begin(&self) -> Result<Option<(u32, String)>> {
        // 前の本体が流したコマンドが残っていれば、いなくなるのを待つ(同じ worktree で2つ動かさないように)
        if let Some(p) = &self.f.proc
            && let Some(left) = command_left(p).await
        {
            bail!("前に流したコマンドが残っている({left})");
        }
        let d = self.dir();
        let head = match tokio::task::spawn_blocking(move || clean_head(&d)).await?? {
            Ok(h) => h,
            Err(why) => {
                let reason = format!("今の worktree では、段を流せない。{why}");
                self.write(FlowEvent::Asked { reason }).await?;
                return Ok(None);
            }
        };
        let n = self.f.next_run();
        let started = self.write(FlowEvent::Run { n, head: head.clone(), to: None }).await?;
        Ok(running(Some(&started), n).then_some((n, head)))
    }

    /// `n` 番のコマンドを見張り役で流し、終わり方と、残した出力の名前を返す。やめられたら止める
    async fn command(&self, n: u32, argv: Vec<String>) -> Result<(Result<Ended>, Result<String>)> {
        let (c, id, dir) = (self.core.clone(), self.t.id.clone(), self.dir());
        tokio::task::spawn_blocking(move || -> Result<_> {
            let tmp = c.data_dir.join(STEP_TMP);
            garenne_pty::create_private_dir(&tmp)?;
            let file = tmp.join(format!("{id}-{n}"));
            let mut cmd = std::process::Command::new(std::env::current_exe()?);
            cmd.arg("step-run")
                .arg("--output")
                .arg(&file)
                .arg("--")
                .args(&argv)
                .current_dir(&dir)
                .env("PWD", &dir)
                .env(crate::task::TASK_ENV, &id);
            let lock = || c.tasks.lock().unwrap_or_else(|e| e.into_inner());
            let ended = crate::runner::run(
                cmd,
                step_timeout(),
                |pid, command| {
                    // 書けなくても流し続ける(本体が落ちれば見張り役が止める。次の本体が、それを待てないだけ)
                    let Some(start) = process_start(pid) else { return };
                    let cmd = command.and_then(|c| Some((c, process_start(c)?)));
                    let ev = FlowEvent::Proc { proc: crate::flow::Proc { pid, start, cmd } };
                    if let Err(e) = lock().flow(&id, |t| Ok(running(Some(t), n).then_some(ev))) {
                        eprintln!("garenne: タスク {id} の段の PID を書けない: {e:#}");
                    }
                },
                || running(lock().get(&id), n),
            );
            let output = crate::blob::put_output(&c.data_dir, &file);
            let _ = std::fs::remove_file(&file);
            Ok((ended, output))
        })
        .await?
    }

    /// 流しているあいだに worktree が `head` から変わっていれば、そのわけ(記録した commit で通ったとは言えない)
    async fn moved(&self, head: &str) -> Result<Option<String>> {
        let d = self.dir();
        Ok(match tokio::task::spawn_blocking(move || clean_head(&d)).await? {
            Ok(Ok(now)) if now == head => None,
            Ok(Ok(now)) => Some(format!("流しているあいだに head が {head} から {now} に進んだ")),
            Ok(Err(why)) => Some(format!("流しているあいだに worktree が変わった。{why}")),
            Err(e) => Some(format!("worktree の様子を確かめられない: {e:#}")),
        })
    }
}

/// エージェントの段:番を知らせて、`garenne task flow done` を待つ
pub(super) async fn agent_step(s: &StepCtx<'_>) -> Result<bool> {
    let d = s.dir();
    let head = tokio::task::spawn_blocking(move || crate::worktree::git(&d, &["rev-parse", "HEAD"])).await??;
    // 先に知らせてから記録する(知らせられなければ始めず、見張りの次の回に知らせる。あいだに本体が落ちたら、
    // もう一度知らせる。知らせないまま待つことが無いように)
    let n = s.f.next_run();
    let Some(to) = contact(s.core, s.t).await else { return Ok(false) };
    let (kind, body) = flow_notice(s.t, s.f, n, &to);
    if !tell(s.core, s.t, &to, kind, body).await {
        return Ok(false);
    }
    s.write(FlowEvent::Run { n, head, to: Some(to) }).await.map(|_| true)
}

/// スクリプトの段:コマンドを流し、終了コードで次を決める
pub(super) async fn script_step(s: &StepCtx<'_>, argv: Vec<String>) -> Result<bool> {
    let Some((n, head)) = s.begin().await? else { return Ok(true) };
    let (ended, output) = s.command(n, argv).await?;
    let mut unstarted = false;
    let (passed, exit, note) = match ended {
        Ok(Ended::Cancelled) => return Ok(true),
        Ok(Ended::Exit(c)) => (c == 0, Some(c), None),
        Ok(Ended::Signal(s)) => (false, None, Some(format!("シグナル {s} で終わった"))),
        Ok(Ended::TimedOut) => {
            (false, None, Some(format!("{} 秒で終わらないので止めた", step_timeout().as_secs_f32())))
        }
        Ok(Ended::TooMuchOutput) => (false, None, Some("出力が多すぎるので止めた".into())),
        Ok(Ended::NotStarted(why)) => {
            unstarted = true;
            (false, None, Some(why))
        }
        Err(e) => {
            unstarted = true;
            (false, None, Some(format!("{e:#}")))
        }
    };
    let (output, lost) = match output {
        Ok(o) => (Some(o), None),
        Err(e) => (None, Some(format!("出力を残せない: {e:#}"))),
    };
    let moved = s.moved(&head).await?;
    let wf = crate::workflow::parse(&s.f.def)?;
    let id = s.t.id.clone();
    with_tasks(s.core, move |t| {
        t.flow(&id, |t| {
            if !running(Some(t), n) {
                return Ok(None);
            }
            let f = t.flow.as_ref().context("ワークフローを進めていない")?;
            let (result, next) = match moved {
                // 流せないもの(コマンドが無い、など)は、直しに戻しても同じなので聞く
                _ if unstarted => {
                    let why = note.as_deref().unwrap_or("");
                    let reason = format!("段 {} のコマンドを流せない: {why}", f.at);
                    (RunResult::Failed, Next::Ask { reason, limit: false })
                }
                // 混ざった中身で落ちたのかもしれないので、落ちたときも数えずに聞く
                Some(moved) => {
                    let how = if passed { "通った" } else { "落ちた" };
                    let reason = format!("段 {} のコマンドは{how}が、{moved}", f.at);
                    (RunResult::Void, Next::Ask { reason, limit: false })
                }
                _ if passed => (RunResult::Passed, f.after(&wf, true)),
                _ => (RunResult::Failed, f.after(&wf, false)),
            };
            let note = [note, lost].into_iter().flatten().collect::<Vec<_>>().join("。");
            Ok(Some(FlowEvent::Ended {
                n,
                result,
                head: None,
                exit,
                output,
                note: (!note.is_empty()).then_some(note),
                next,
            }))
        })
    })
    .await
    .map(|_| true)
}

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

/// 前に流したコマンドがいなくなるのを待つ長さ(`GARENNE_STEP_LEFT_MS`)
fn left_wait() -> Duration {
    let ms = std::env::var("GARENNE_STEP_LEFT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000);
    Duration::from_millis(ms)
}

/// 前に流したコマンドが、子も含めていなくなるのを、少し待つ。いなくならなければ、残っているものの説明を返す
pub(super) async fn command_left(p: &crate::flow::Proc) -> Option<String> {
    let until = tokio::time::Instant::now() + left_wait();
    loop {
        // 前の本体がいなくなれば、見張り役がコマンドを止めて終わる
        let left = if !proc_gone(p.pid, p.start) {
            format!("見張り役の PID {}", p.pid)
        } else {
            // 見張り役だけが先にいなくなった。頭が同じものだと確かめられれば、その子孫ごと止める。頭がいなくなっていても、
            // 印の付いたものは、流したものだと確かめられるので止める
            let (cmd, before, mark) = (p.cmd, p.left.clone(), p.mark.clone());
            let stop = move || crate::runner::stop_left(cmd, &before, mark.as_deref(), false);
            let stuck = tokio::task::spawn_blocking(stop).await.unwrap_or_default();
            if stuck.is_empty() {
                let (pid, start) = p.cmd?;
                if process_start(pid).is_some_and(|s| s != start) || !group_alive(pid) {
                    // 同じ番号の別のプロセスがいるなら、元のグループはもう無い(残っているあいだは、番号が使い回されない)
                    return None;
                }
                // 頭がいなくなり、印も読めない子だけが残ったものは、流したものだと確かめきれないので、止めずに聞く
                format!("プロセスグループ {pid}。`ps -g {pid}` などで見て、要らなければ止める")
            } else {
                // 終わるのに時間がかかっているだけかもしれないので、時間まで試す
                crate::runner::Left(stuck).to_string()
            }
        };
        if tokio::time::Instant::now() >= until {
            return Some(left);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 段を流すときに見ているタスクと、そのワークフローの様子
pub(super) struct StepCtx<'a> {
    pub(super) core: &'a Arc<Core>,
    pub(super) t: &'a TaskRec,
    pub(super) f: &'a Flow,
}

/// 今も `n` 番を動かしているか(やめられた・タスクが終わった・中断したら偽)。中断のときは「動かしている」という記録を残すので、解くと、
/// サーバーが落ちたときと同じく流し直す。マージを頼んだあとは取り消せないので、中断しても、結果を見届ける(そのあいだにサーバーが
/// 落ちたら、解いたあとに見る)
pub(super) fn running(t: Option<&TaskRec>, n: u32) -> bool {
    let on = |t: &TaskRec, f: &Flow| f.status == FlowStatus::Running { run: n } && (t.paused.is_none() || f.merging());
    t.is_some_and(|t| !t.closed && t.flow.as_ref().is_some_and(|f| on(t, f)))
}

/// 順番を待つあいだに worktree が変わったので、流さなかった(段が落ちたのではないので、回数に数えない)
#[derive(Debug)]
struct Changed(String);

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Changed {}

/// 流すコマンド
struct Run {
    argv: Vec<String>,
    /// 子の環境の全部(無ければ、本体のもの)
    env: Option<std::collections::BTreeMap<String, String>>,
    /// 標準入力に渡すファイルと、標準出力だけを書くファイル
    files: Option<(PathBuf, PathBuf)>,
    /// 標準出力が1行ごとの JSON なので、縮めて書く
    shrink: bool,
    /// 重い処理の列に入れるなら、そこで見せる名前
    queue: Option<String>,
}

impl<'a> StepCtx<'a> {
    pub(super) fn new(core: &'a Arc<Core>, t: &'a TaskRec) -> Result<Self> {
        Ok(StepCtx { core, t, f: t.flow.as_ref().context("ワークフローを進めていない")? })
    }

    fn dir(&self) -> PathBuf {
        PathBuf::from(&self.t.worktree)
    }

    /// 様子を見たときから変わっていなければ書く(あいだにやめられたか、中断されていたら、書かない)
    pub(super) async fn write(&self, ev: FlowEvent) -> Result<TaskRec> {
        let (id, seen) = (self.t.id.clone(), self.f.clone());
        with_tasks(self.core, move |t| {
            t.flow(&id, |t| Ok((t.goes_on() && t.flow.as_ref() == Some(&seen)).then_some(ev)))
        })
        .await
    }

    /// まだ進めてよいか(次にすることを決めたあとで、終わったか中断されたら偽)
    pub(super) fn goes_on(&self) -> bool {
        self.core.tasks.lock().unwrap_or_else(|e| e.into_inner()).get(&self.t.id).is_some_and(|t| t.goes_on())
    }

    /// 本体の子として流す段を始め、番号と、流す commit を返す。流さないとき(今の worktree では流せないので聞いた・
    /// あいだにやめられた)は None
    pub(super) async fn begin(&self) -> Result<Option<(u32, String)>> {
        // 前の本体が流したコマンドが残っていれば、いなくなるのを待つ(同じ worktree で2つ動かさないように)
        if let Some(p) = &self.f.proc
            && let Some(left) = command_left(p).await
        {
            bail!("前に流したコマンドが残っている({left})");
        }
        // 前の本体が落ちて、片付けられなかった試しの置き場
        if let Some(mark) = self.f.proc.as_ref().and_then(|p| p.mark.clone()) {
            tokio::task::spawn_blocking(move || crate::trial::trim_step(&mark)).await?;
        }
        let d = self.dir();
        let head = match tokio::task::spawn_blocking(move || clean_head(&d)).await?? {
            Ok(h) => h,
            Err(why) => {
                let reason = format!("{}{why}", crate::flow::NOT_CLEAN);
                self.write(FlowEvent::Asked { reason, limit: false, head: None }).await?;
                return Ok(None);
            }
        };
        let n = self.f.next_run();
        let started = self.write(FlowEvent::Run { n, head: head.clone(), to: None }).await?;
        Ok(running(Some(&started), n).then_some((n, head)))
    }

    /// `n` 番のコマンドを見張り役で流し、終わり方と、出力を読んだ `read` の結果を返す。やめられたら止める。
    /// 止め切れないものが残ったら、そのわけを Err で返す
    ///
    /// `before` があれば、流し始める直前の、worktree で共用しているものの様子を入れる(流さなければ、入れない。読めなければ
    /// `Some(None)`)
    async fn command<T: Send + 'static>(
        &self,
        n: u32,
        head: &str,
        run: Run,
        before: Option<&mut Option<Option<crate::shared::Shared>>>,
        read: impl FnOnce(&Path, &Path) -> T + Send + 'static,
    ) -> Result<(Result<Ended>, T)> {
        // 順番を待つ長さは、時間切れに数えない。待つあいだにやめられたか、worktree が
        // 変わっていたら流さない(流しても、どの commit の結果とも言えないので)
        let mut turn = None;
        let mut skip = None;
        if let Some(name) = run.queue.clone() {
            let (c, id) = (self.core.clone(), self.t.id.clone());
            let keep = move || running(c.tasks.lock().unwrap_or_else(|e| e.into_inner()).get(&id), n);
            turn = step_turn(self.core, self.t, name, keep).await?;
            skip = match turn {
                None => Some(Ok(Ended::Cancelled)),
                Some(_) => self.moved(head, "順番を待つあいだに").await?.map(|why| Err(Changed(why).into())),
            };
        }
        if let Some(b) = before.filter(|_| skip.is_none()) {
            *b = Some(self.shared(None).await.map(|(s, _)| s));
        }
        let (c, id, dir) = (self.core.clone(), self.t.id.clone(), self.dir());
        let got = tokio::task::spawn_blocking(move || -> Result<_> {
            let tmp = c.data_dir.join(STEP_TMP);
            garenne_pty::create_private_dir(&tmp)?;
            let file = tmp.join(format!("{id}-{n}"));
            if let Some(ended) = skip {
                return Ok((ended, read(&c.data_dir, &file)));
            }
            let exe = std::env::current_exe()?;
            let mut cmd = std::process::Command::new(&exe);
            if let Some(env) = &run.env {
                cmd.env_clear().envs(env);
            }
            // 段のコマンドとエージェントにも、人の画面に窓を出させない
            let now = |k: &str| match &run.env {
                Some(env) => env.get(k).cloned(),
                None => std::env::var(k).ok(),
            };
            let (path, node) = (now("PATH"), now("NODE_OPTIONS"));
            cmd.envs(crate::windows::step_env(&c.data_dir, &exe, path.as_deref(), node.as_deref())?);
            cmd.arg("step-run").arg("--output").arg(&file);
            if let Some((input, answer)) = &run.files {
                cmd.arg("--input").arg(input).arg("--answer").arg(answer);
                cmd.args(run.shrink.then_some("--shrink"));
            }
            cmd.arg("--").args(&run.argv).current_dir(&dir).env("PWD", &dir).env(crate::task::TASK_ENV, &id);
            // 段の中から、この本体と持ち手を立て直させない(段の終わりに、一緒に止めてしまうので)
            cmd.env(garenne_pty::STEP_SOCKS_ENV, garenne_pty::step_socks(&[&c.sock, &garenne_pty::socket_path()]));
            if run.queue.is_some() {
                // 中から `queue run` を呼んでも、自分を待って止まらないように
                cmd.env(crate::queue::HELD_ENV, &c.sock);
                cmd.env(crate::queue::WEIGHT_ENV, crate::queue::Weight::Heavy.name());
            }
            let mark = crate::process::new_mark()?;
            let lock = || c.tasks.lock().unwrap_or_else(|e| e.into_inner());
            // 用意しているあいだにやめられたか中断されたら、立てない
            if !running(lock().get(&id), n) {
                return Ok((Ok(Ended::Cancelled), read(&c.data_dir, &file)));
            }
            let ended = crate::runner::run(
                cmd,
                &mark,
                step_timeout(),
                |pid, command| {
                    // 書けなくても流し続ける(本体が落ちれば見張り役が止める。次の本体が、それを待てないだけ)
                    let Some(start) = process_start(pid) else { return };
                    let ev = FlowEvent::Proc {
                        proc: crate::flow::Proc {
                            pid,
                            start,
                            cmd: command,
                            mark: Some(mark.clone()),
                            left: Vec::new(),
                        },
                    };
                    if let Err(e) = lock().flow(&id, |t| Ok(running(Some(t), n).then_some(ev))) {
                        eprintln!("garenne: タスク {id} の段の PID を書けない: {e:#}");
                    }
                },
                || running(lock().get(&id), n),
            );
            let got = read(&c.data_dir, &file);
            let _ = crate::discard::file(&file);
            // 終わり方によらず、段が残した試しの置き場から、組み立てたものを消す(まだ動いているものは、触らずに残る)
            crate::trial::trim_step(&mark);
            let keep = super::disk::keep_now(&c.data_dir);
            crate::trial::tidy(keep);
            // 使わなくなった古い組み立ての残りを消す
            crate::target::tidy(&dir, &c.data_dir, keep);
            match ended {
                // 終わったことにしない。残ったものを記録し、次に流す前に、いなくなったかを確かめる
                Err(e) if e.is::<crate::runner::Left>() => {
                    let left = e.downcast_ref::<crate::runner::Left>().map(|l| l.0.clone()).unwrap_or_default();
                    lock().flow(&id, |t| {
                        let proc = t.flow.as_ref().and_then(|f| f.proc.clone());
                        Ok(proc.map(|p| FlowEvent::Proc { proc: crate::flow::Proc { left, ..p } }))
                    })?;
                    Err(e)
                }
                ended => Ok((ended, got)),
            }
        })
        .await?;
        drop(turn);
        // 終わった Claude の一時フォルダも片付け、量を残し、線を越えていればきつくする(段は待たせない)
        tokio::spawn(super::disk::after_step(self.core.clone()));
        got
    }

    /// worktree が `head` から変わっていれば、`when`(変わったかもしれない間)を付けて、そのわけ(記録した commit で通ったとは言えない)
    pub(super) async fn moved(&self, head: &str, when: &str) -> Result<Option<String>> {
        let d = self.dir();
        Ok(match tokio::task::spawn_blocking(move || clean_head(&d)).await? {
            Ok(Ok(now)) if now == head => None,
            Ok(Ok(now)) => Some(format!("{when} head が {head} から {now} に進んだ")),
            Ok(Err(why)) => Some(format!("{when} worktree が変わった。{why}")),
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
    if !s.goes_on() || !tell(s.core, s.t, &to, kind, body).await {
        return Ok(false);
    }
    s.write(FlowEvent::Run { n, head, to: Some(to) }).await.map(|_| true)
}

/// 検査を上から順に流し、落ちたところで止める。どれを流しているかも出力に残す
const RUN_CHECKS: &str = r#"i=0; for c in "$@"; do i=$((i+1)); printf '$ %s\n' "$c"; sh -c "$c" || { e=$?; printf '\ngarenne: 検査 %s が落ちた\n' "$i"; exit "$e"; }; done"#;

/// `RUN_CHECKS` の出力の終わりから、落ちた検査の番号(1 から)
fn failed_check(file: &Path) -> Option<usize> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(file).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(200))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    text.trim_end().lines().last()?.strip_prefix("garenne: 検査 ")?.strip_suffix(" が落ちた")?.parse().ok()
}

/// 今の段よりあとに、方針が GitHub で見るとした検査を確かめる段(関門かマージ)があるか
fn guarded(f: &Flow) -> Result<bool> {
    let wf = crate::workflow::parse(&f.def)?;
    Ok(wf.steps.iter().skip_while(|x| x.id != f.at).any(crate::workflow::Step::sees_policy_ci))
}

/// スクリプトの段:コマンドを流し、終了コードで次を決める。`argv` が無ければ、方針の `checks` を集めて流す
pub(super) async fn script_step(s: &StepCtx<'_>, argv: Option<Vec<String>>) -> Result<bool> {
    let Some((n, head)) = s.begin().await? else { return Ok(true) };
    let mut many = 0;
    let (argv, name) = match argv {
        Some(argv) => (argv.clone(), crate::queue::command_line(&argv)),
        None => {
            let (d, h) = (s.dir(), head.clone());
            let checks = tokio::task::spawn_blocking(move || {
                crate::review::checks_and_ci(&d, &h, crate::policy::user_file().as_deref())
            });
            match checks.await? {
                // 済んだあとに、だれも GitHub の結果を見ないまま終わらないように
                Ok((_, on_ci)) if !on_ci.is_empty() && !guarded(s.f)? => {
                    let why = format!(
                        "方針が GitHub で見るとした検査({})を、このワークフローは見ない。このあとに gate の段を足す",
                        on_ci.join("・")
                    );
                    return s.void(n, "を流せない", why, None, None).await;
                }
                Ok((c, on_ci)) if c.is_empty() => return s.no_checks(n, on_ci).await,
                Ok((c, on_ci)) => {
                    let name = c.join(" && ");
                    many = c.len();
                    let checks = c.clone();
                    s.end(n, move |_| FlowEvent::Checks { n, checks, on_ci }).await?;
                    let argv = ["sh", "-c", RUN_CHECKS, "checks"].map(String::from).into_iter().chain(c).collect();
                    (argv, name)
                }
                Err(e) => return s.void(n, "の検査を集められなかった", format!("{e:#}"), None, None).await,
            }
        }
    };
    let run = Run { queue: Some(name), argv, env: None, files: None, shrink: false };
    let read = |data: &Path, file: &Path| (crate::blob::put_output(data, file), failed_check(file));
    let (ended, (output, which)) = s.command(n, &head, run, None, read).await?;
    let mut unstarted = false;
    let mut changed = None;
    let (passed, exit, note) = match ended {
        Ok(Ended::Cancelled) => return Ok(true),
        Ok(Ended::Exit(c)) => {
            // いくつかを順に流したときは、どれが落ちたかを残す
            let which = which.filter(|i| c != 0 && many > 1 && *i <= many);
            (c == 0, Some(c), which.map(|i| format!("{many}つの検査のうち、{i}つ目が落ちた(終了コード {c})")))
        }
        Ok(Ended::Signal(s)) => (false, None, Some(format!("シグナル {s} で終わった"))),
        Ok(Ended::TimedOut) => {
            (false, None, Some(format!("{} 秒で終わらないので止めた", step_timeout().as_secs_f32())))
        }
        Ok(Ended::TooMuchOutput) => (false, None, Some("出力が多すぎるので止めた".into())),
        Ok(Ended::NotStarted(why)) => {
            unstarted = true;
            (false, None, Some(why))
        }
        Err(e) if e.is::<Changed>() => {
            changed = Some(e.to_string());
            (false, None, changed.clone())
        }
        Err(e) => {
            unstarted = true;
            (false, None, Some(format!("{e:#}")))
        }
    };
    let (output, lost) = match output {
        Ok(o) => (Some(o), None),
        // 流していないので、出力は無い
        Err(_) if changed.is_some() => (None, None),
        Err(e) => (None, Some(format!("出力を残せない: {e:#}"))),
    };
    let moved = s.moved(&head, "流しているあいだに").await?;
    let wf = crate::workflow::parse(&s.f.def)?;
    let id = s.t.id.clone();
    with_tasks(s.core, move |t| {
        t.flow(&id, |t| {
            if !running(Some(t), n) {
                return Ok(None);
            }
            let f = t.flow.as_ref().context("ワークフローを進めていない")?;
            let (result, next) = match moved {
                _ if changed.is_some() => {
                    let reason = format!("段 {} を流さなかった。{}", f.at, changed.as_deref().unwrap_or(""));
                    (RunResult::Void, Next::Ask { reason, limit: false })
                }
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
                verify: None,
                skip: None,
                next,
            }))
        })
    })
    .await
    .map(|_| true)
}

/// 上限まで流したレビューの段を、流さずに通す
pub(super) async fn skip_step(s: &StepCtx<'_>) -> Result<bool> {
    let d = s.dir();
    let head = tokio::task::spawn_blocking(move || crate::worktree::git(&d, &["rev-parse", "HEAD"])).await??;
    let next = s.f.after(&crate::workflow::parse(&s.f.def)?, true);
    let note = Some("決めた回数を流したあとなので、流さずに通した".into());
    let ev = FlowEvent::Passed { n: s.f.next_run(), result: RunResult::Skipped, head, note, next };
    s.write(ev).await.map(|_| true)
}

/// 段の材料を置くフォルダを作る
fn step_dir(data: &Path, name: &str) -> Result<crate::discard::Made> {
    let tmp = data.join(STEP_TMP);
    garenne_pty::create_private_dir(&tmp)?;
    crate::discard::Made::new(&tmp, name)
}

/// レビューを流す用意
struct Prepared {
    run: Run,
    reviewer: crate::review::Reviewer,
    tier: crate::workflow::Tier,
    aspects: Vec<String>,
}

/// 本体が立てた Claude のうち、もう動いていないものの一時フォルダを片付ける。動いているか分からないものには触らない
pub(super) async fn tidy_claude(core: Arc<Core>, keep: crate::disk::Keep, now: bool) {
    // 中のファイルまで見るので、続けて何度も流さない
    static LAST: tokio::sync::Mutex<Option<tokio::time::Instant>> = tokio::sync::Mutex::const_new(None);
    let Ok(mut last) = LAST.try_lock() else { return };
    if !now && last.is_some_and(|t| t.elapsed() < Duration::from_secs(1800)) {
        return;
    }
    *last = Some(tokio::time::Instant::now());
    // フォルダのあるセッションごとに、その会話の続きを開いて別の ID になったものも合わせて見る
    let got = with_sessions(&core, move |s, _| {
        let mine = s.all().filter(|r| crate::claude_tmp::of(&r.id, None).is_some());
        let group = |r: &crate::session::SessionRec| {
            let talks = crate::claude_tmp::talks(&r.id);
            let same = |o: &&crate::session::SessionRec| {
                o.id == r.id || o.conversation.as_ref().is_some_and(|c| talks.contains(c))
            };
            (r.id.clone(), s.all().filter(same).cloned().collect::<Vec<_>>())
        };
        Ok(mine.map(group).collect::<Vec<_>>())
    });
    let Ok(all) = got.await else { return };
    let mut groups = std::collections::BTreeMap::new();
    'next: for (id, recs) in all {
        for r in &recs {
            if !matches!(agent_running(&core, r).await, Ok(false)) {
                continue 'next;
            }
        }
        groups.insert(id, recs.into_iter().map(|r| r.id).collect::<std::collections::BTreeSet<_>>());
    }
    let got = with_tasks(&core, move |t| Ok((t.finished(&groups), groups.into_keys().collect()))).await;
    if let Ok((done, ended)) = got {
        let _ = tokio::task::spawn_blocking(move || {
            crate::claude_tmp::tidy(&crate::claude_tmp::Known { ended, done }, keep);
        })
        .await;
    }
}

/// `since` のあとに、タスク `t` の仕事を実際に進めたセッション。受け取り箱を読めないセッションは、立てた時刻だけで見る
pub(super) async fn made_by(core: &Arc<Core>, t: &TaskRec, since: u64) -> Result<Option<crate::session::SessionRec>> {
    let (ids, lead) = (t.sessions.clone(), t.lead.clone());
    let mine: Vec<_> =
        with_sessions(core, move |all, _| Ok(ids.iter().filter_map(|id| all.get(id).cloned()).collect())).await?;
    let core = core.clone();
    let made = tokio::task::spawn_blocking(move || {
        let mut store = core.lock();
        let worked = mine.into_iter().map(|r| {
            let ms = store.worked_ms(&r.id).unwrap_or_else(|e| {
                eprintln!("garenne: {} が仕事を受けた時刻が分からない: {e:#}", r.id);
                0
            });
            (r, ms)
        });
        crate::review::implementer(&worked.collect::<Vec<_>>(), lead.as_deref(), since).cloned()
    });
    Ok(made.await?)
}

/// レビューの段:材料を集め、読むだけのエージェントに見せて、答えを受け取る。流せなかったときは、回数に数えずに聞く
pub(super) async fn review_step(s: &StepCtx<'_>, step: crate::flow::ReviewStep) -> Result<bool> {
    let Some((n, head)) = s.begin().await? else { return Ok(true) };
    let purpose = match s.purpose().await {
        Ok(p) => p,
        Err(e) => return s.unreviewed(n, format!("{e:#}"), None).await,
    };
    let (data, t, f, h) = (s.core.data_dir.clone(), s.t.clone(), s.f.clone(), head.clone());
    // はじめに作ったものと、直したものが違うことがあるので、最後に作った段の記録を先に見る。段の外で直していれば、その段の
    // あとに仕事をしたものを見る
    let made = match s.f.maker(&head) {
        Some(a) => Some(a),
        None => made_by(s.core, s.t, s.f.made_since(&head)).await?.map(|s| s.agent),
    };
    let looks = looks(s.core).await;
    let prepared = tokio::task::spawn_blocking(move || {
        // 手を放すと消える(流せなくても、途中でやめても)
        let at = step_dir(&data, &format!("{}-{n}-review", t.id))?;
        let got = prepare_review(&data, &t, &f, &purpose, step, made, &looks, &h, at.path())?;
        Ok::<_, anyhow::Error>((got, at))
    })
    .await?;
    let (p, at) = match prepared {
        Ok(x) => x,
        Err(e) => return s.unreviewed(n, format!("{e:#}"), None).await,
    };
    s.keep_picked(n, &p.reviewer, p.tier).await;
    let (reviewer, count) = (p.reviewer.clone(), p.aspects.len());
    let read = move |data: &Path, log: &Path| {
        // 答えは標準出力にある。エラーの文も標準出力に出ることがあるので、読めなければ記録に足す
        let out = std::fs::read(at.path().join(ANSWER)).unwrap_or_default();
        let report = reviewer.answer(&out, count);
        let used = crate::review::usage(reviewer.agent, &out, &std::fs::read(log).unwrap_or_default());
        let kept = match &report {
            Ok(_) => None,
            Err(_) => {
                let add = std::fs::OpenOptions::new().append(true).open(log);
                let _ = add.and_then(|mut f| std::io::Write::write_all(&mut f, &out));
                crate::blob::put_output(data, log).ok()
            }
        };
        drop(at);
        (report, reviewer.raised(&out), kept, used, reviewer.used(&out))
    };
    let (dir, branch) = (PathBuf::from(&s.t.worktree), ["branch", "--show-current"]);
    let branch = tokio::task::spawn_blocking(move || crate::worktree::git(&dir, &branch)).await?;
    let (ended, (report, raised, kept, usage, ran)) = s.command(n, &head, p.run, None, read).await?;
    // 答えを使えなくても、実際のモデルは残す
    if ran.is_some() {
        s.keep_picked(n, &crate::review::Reviewer { ran: ran.clone(), ..p.reviewer.clone() }, p.tier).await;
    }
    // 人に聞いたほうがよいわけは、この答えを使わなくても残す(AI は足せるだけで、消せない)
    let (id, branch) = (s.t.id.clone(), branch.ok().filter(|b| !b.is_empty()));
    with_tasks(s.core, move |t| t.raise_from_review(&id, raised, branch)).await?;
    let name = p.reviewer.agent.name();
    let why = match ended {
        Ok(Ended::Cancelled) => return Ok(true),
        e => bad_end(name, e),
    };
    let report = match (why, report) {
        (Some(why), _) => return s.unreviewed(n, why, kept).await,
        (None, Err(e)) => return s.unreviewed(n, format!("{e:#}"), kept).await,
        (None, Ok(r)) => r,
    };
    let review = crate::flow::Review {
        agent: p.reviewer.agent,
        pick: Some(crate::pick::Pick { ran, ..p.reviewer.pick(p.tier) }),
        model: p.reviewer.model,
        tier: p.tier.name().into(),
        aspects: p.aspects,
        findings: report.findings,
        judgements: Vec::new(),
        ask_human: report.ask_human.clone(),
        usage,
    };
    let text = review.text();
    let (data, t2) = (s.core.data_dir.clone(), text.clone());
    let output = tokio::task::spawn_blocking(move || crate::blob::put(&data, t2.as_bytes())).await??;
    // どの commit への答えかを言えないので使わないが、中身は読めるように残す
    if let Some(moved) = s.moved(&head, "流しているあいだに").await? {
        return s.unreviewed(n, moved, Some(output)).await;
    }
    let heavy = review.findings.iter().any(|f| f.severity == crate::review::Severity::Important);
    // 判定の要らない指摘だけなら、見せるだけで先に進む(知らせられなくても、`flow log` に残る)
    if !heavy
        && (!review.findings.is_empty() || !review.asks_human().is_empty())
        && let Some(to) = contact(s.core, s.t).await
    {
        let body = format!(
            "タスク {}:段 {} のレビュー({n} 番)に、重い指摘は無かった。次の段に進む。\n{}",
            s.t.id,
            s.f.at,
            crate::flow::cut(review.asks_human() + &review.list(review.numbered()))
        );
        tell(s.core, s.t, &to, crate::proto::Kind::Info, body).await;
    }
    let wf = crate::workflow::parse(&s.f.def)?;
    s.end(n, move |f| FlowEvent::Reviewed {
        n,
        review,
        output: Some(output),
        next: (!heavy).then(|| f.after(&wf, true)),
    })
    .await
}

/// 材料のフォルダの中の、答えのスキーマ・指示・答え
const SCHEMA: &str = "schema.json";
const PROMPT: &str = "prompt.txt";
const ANSWER: &str = "answer";

fn prepare_review(
    data: &Path,
    t: &TaskRec,
    f: &Flow,
    purpose: &crate::review::Purpose,
    step: crate::flow::ReviewStep,
    made: Option<crate::session::Agent>,
    looks: &impl Fn(crate::session::Agent) -> Result<crate::pace::Look, String>,
    head: &str,
    at: &Path,
) -> Result<Prepared> {
    use crate::review;
    let choose = |profile: Option<&crate::profile::Profile>, m: &review::Material| {
        // 実装したセッションの記録が無ければ、プロファイルで実装の段に当たるもの(プロファイルも無ければ Claude)とみなす
        let known = |role, tier| {
            made.or(profile.map(|p| p.get(Some(role), tier).agent)).unwrap_or(crate::session::Agent::Claude)
        };
        match step.other_than {
            Some((role, tier)) => review::reviewer(profile, m.tier, &m.allowed, Some(known(role, tier))),
            None => {
                let made = known(crate::session::Role::Implement, crate::workflow::Tier::Standard);
                review::last(profile, m.tier, &m.allowed, made, f.seen_by_other(made, head), looks)
            }
        }
    };
    let review::Ready { material: m, who: reviewer, env } =
        review::ready(Path::new(&t.worktree), head, review::Since::Start(&t.start), step.tier, choose)?;
    m.write(at)?;
    let verified = f.verified_at(head);
    let mut text = String::new();
    for v in &verified {
        let Some(r) = v.result else { continue };
        // 段の ID は、フォルダの名前に使える形だけ
        let evidence = at.join(review::EVIDENCE);
        garenne_pty::create_private_dir(&evidence)?;
        let missing = crate::verify::show_evidence(data, &r.checks, &evidence.join(&v.step))?;
        text.push_str(&format!("# 段 {}\n{}", v.step, verified_text(r, &[])));
        if !missing.is_empty() {
            text.push_str(&format!("渡せていない証拠(無いことは指摘しない):\n- {}\n", missing.join("\n- ")));
        }
    }
    if !text.is_empty() {
        std::fs::write(at.join(review::VERIFIED), &text)?;
    }
    let waived: Vec<&str> = verified.iter().filter(|v| v.waived).map(|v| v.step.as_str()).collect();
    std::fs::write(at.join(SCHEMA), review::schema().to_string())?;
    std::fs::write(at.join(PROMPT), m.prompt(at, purpose, &f.judged(), !text.is_empty(), &waived))?;
    let argv = reviewer.argv(at, &at.join(SCHEMA))?;
    let run = Run { argv, env: Some(env), files: Some((at.join(PROMPT), at.join(ANSWER))), queue: None, shrink: false };
    let aspects = m.aspects.into_iter().map(|(a, _)| a).collect();
    Ok(Prepared { run, reviewer, tier: m.tier, aspects })
}

/// 題と説明
fn titled(title: &str, body: Option<&str>) -> String {
    [Some(title), body].into_iter().flatten().collect::<Vec<_>>().join("\n\n")
}

/// エージェントが答えを返さずに終わったなら、そのわけ
fn bad_end(name: &str, ended: Result<Ended>) -> Option<String> {
    Some(match ended {
        Ok(Ended::Exit(0)) => return None,
        Ok(Ended::Exit(c)) => format!("{name} が終了コード {c} で終わった"),
        Ok(Ended::Signal(g)) => format!("{name} がシグナル {g} で終わった"),
        Ok(Ended::TimedOut) => format!("{name} が {} 秒で終わらないので止めた", step_timeout().as_secs_f32()),
        Ok(Ended::TooMuchOutput) => format!("{name} の出力が多すぎるので止めた"),
        Ok(Ended::NotStarted(why)) => why,
        Ok(Ended::Cancelled) => "やめた".into(),
        Err(e) => format!("{e:#}"),
    })
}

/// 動かして確かめる用意(流すもの・動かすエージェント・材料)。手順が無ければ、飛ばすわけ
type ToVerify = std::result::Result<(Run, crate::review::Reviewer, crate::verify::Material), crate::verify::SkipReason>;

/// 材料のフォルダの中の、証拠を置かせるフォルダ
const EVIDENCE: &str = "evidence";

fn prepare_verify(
    t: &TaskRec,
    purpose: &crate::review::Purpose,
    tier: crate::workflow::Tier,
    head: &str,
    at: &Path,
) -> Result<ToVerify> {
    use crate::verify;
    let dir = PathBuf::from(&t.worktree);
    let m = match verify::plan(&dir, head, &t.start, crate::policy::user_file().as_deref())? {
        verify::Plan::Run(m) => m,
        verify::Plan::Skip(why) => return Ok(Err(why)),
    };
    let profiles = crate::profile::load()?;
    let mut who = verify::runner(crate::profile::default_of(profiles.as_ref())?, tier);
    let mut env = who.env(&t.worktree)?;
    env.extend(verify::ENV.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    // 回ごとに新しく作るので、前の回の証拠は混ざらない
    let evidence = at.join(EVIDENCE);
    garenne_pty::create_private_dir(&evidence)?;
    std::fs::write(at.join(SCHEMA), verify::schema().to_string())?;
    std::fs::write(at.join(PROMPT), m.prompt(&evidence, purpose))?;
    // sandbox の書ける場所に足すので、先に作っておく
    let _ = std::fs::create_dir_all(crate::trial::root());
    let argv = verify::argv(&who, &evidence, &at.join(SCHEMA))?;
    let files = Some((at.join(PROMPT), at.join(ANSWER)));
    let shrink = who.agent == crate::session::Agent::Claude;
    Ok(Ok((Run { argv, env: Some(env), files, queue: Some("(実機チェック)".into()), shrink }, who, m)))
}

/// 動かして確かめる段:手順のとおりに動かさせ、結果と証拠を受け取る。落ちたら直しに戻る。
/// 確かめられなかったとき・流せなかったとき・答えが使えないときは、回数に数えずに聞く(まずリードが直す)
pub(super) async fn verify_step(s: &StepCtx<'_>, tier: crate::workflow::Tier) -> Result<bool> {
    use crate::verify::{SkipReason, Verdict};
    let Some((n, head)) = s.begin().await? else { return Ok(true) };
    // 前の commit の CI が通ったことで、今の中身を動かし始めない
    if crate::gate::before_draft_ci(s.f, &head) {
        let wf = crate::workflow::parse(&s.f.def)?;
        let why =
            "いまの commit では、下書きの PR の CI がまだ通っていない(止まっているあいだに中身が変わった)".to_string();
        return s
            .end(n, move |f| {
                let next = match f.back(&wf) {
                    Some(step) => Next::Step { step },
                    None => Next::Ask { reason: why.clone(), limit: false },
                };
                FlowEvent::ended(n, RunResult::Void, why, next)
            })
            .await;
    }
    let purpose = match s.purpose().await {
        Ok(p) => p,
        Err(e) => return s.unverified(n, format!("{e:#}"), None, None).await,
    };
    let (data, t, h) = (s.core.data_dir.clone(), s.t.clone(), head.clone());
    let prepared = tokio::task::spawn_blocking(move || {
        let at = step_dir(&data, &format!("{}-{n}-verify", t.id))?;
        let got = prepare_verify(&t, &purpose, tier, &h, at.path())?;
        Ok::<_, anyhow::Error>(got.map(|(run, who, m)| (run, who, m, at)))
    })
    .await?;
    let wf = crate::workflow::parse(&s.f.def)?;
    let (run, who, m, tmp) = match prepared {
        Ok(Ok(x)) => x,
        Ok(Err(why)) => {
            let note = match why {
                SkipReason::Unset => "方針に、動かして確かめる手順(verify)が無いので飛ばした",
                SkipReason::None => "方針に、動かして確かめなくてよい(verify = \"none\")とあるので飛ばした",
            };
            return s
                .end(n, move |f| FlowEvent::Ended {
                    n,
                    result: RunResult::Skipped,
                    head: None,
                    exit: None,
                    output: None,
                    note: Some(note.into()),
                    verify: None,
                    skip: Some(why),
                    next: f.after(&wf, true),
                })
                .await;
        }
        Err(e) => return s.unverified(n, format!("{e:#}"), None, None).await,
    };
    s.keep_picked(n, &who, tier).await;
    let (agent, count, asked) = (who.agent, m.procedures.len(), who.clone());
    let read = move |data: &Path, log: &Path| {
        // 証拠を写す時間を、エージェントの時間に入れない
        let ended = crate::store::now_ms();
        let out = std::fs::read(tmp.path().join(ANSWER)).unwrap_or_default();
        let used = crate::review::usage(agent, &out, &std::fs::read(log).unwrap_or_default());
        let answer = crate::verify::receive(agent, &out, count, &tmp.path().join(EVIDENCE), data);
        // 読めなければ、答えのままを記録に足して残す
        let kept = answer.is_err().then(|| {
            let add = std::fs::OpenOptions::new().append(true).open(log);
            let _ = add.and_then(|mut f| std::io::Write::write_all(&mut f, &out));
            crate::blob::put_output(data, log).ok()
        });
        drop(tmp);
        (answer, kept.flatten(), used, crate::spent::read(&out, ended), asked.used(&out))
    };
    let mut before = None;
    let got = s.command(n, &head, run, Some(&mut before), read).await;
    // どう終わったときも(止め切れないものが残っても、やめても)、変わっていれば伝える
    let changed = match s.shared_changed(before).await {
        Some(what) => Some(s.tell_changed(&what).await),
        None => None,
    };
    let (ended, (answer, kept, usage, spent, ran)) = got.map_err(|e| match &changed {
        Some(what) => e.context(what.clone()),
        None => e,
    })?;
    // 答えを使えなくても、実際のモデルは残す
    if ran.is_some() {
        s.keep_picked(n, &crate::review::Reviewer { ran: ran.clone(), ..who.clone() }, tier).await;
    }
    if let Some(spent) = spent {
        // 書けなくても、確かめた結果は使う
        if let Err(e) = s.end(n, move |_| FlowEvent::Spent { n, spent }).await {
            eprintln!("garenne: タスク {} の段が使った時間を書けない: {e:#}", s.t.id);
        }
    }
    let why = match ended {
        Ok(Ended::Cancelled) => return Ok(true),
        e => bad_end(agent.name(), e),
    };
    let with = |why: String| [Some(why), changed.clone()].into_iter().flatten().collect::<Vec<_>>().join("。");
    let answer = match (why, answer) {
        (Some(why), _) => return s.unverified(n, with(why), kept, None).await,
        (None, Err(e)) => return s.unverified(n, with(format!("{e:#}")), kept, None).await,
        (None, Ok(a)) => a,
    };
    let verdict = answer.verdict();
    let mut verified = crate::flow::Verified {
        agent,
        pick: Some(crate::pick::Pick { ran, ..who.pick(tier) }),
        model: who.model,
        tier: tier.name().into(),
        procedures: m.procedures.into_iter().map(|p| p.path).collect(),
        checks: answer.checks,
        uncovered: m.uncovered,
        moved: false,
        usage,
    };
    let text = verified_text(&verified, &answer.problems);
    let data = s.core.data_dir.clone();
    let output = tokio::task::spawn_blocking(move || crate::blob::put(&data, text.as_bytes())).await??;
    // 確かめているあいだに中身が変わったなら、どの commit の結果とも言えない
    if let Some(moved) = s.moved(&head, "流しているあいだに").await? {
        verified.moved = true;
        return s.unverified(n, with(moved), Some(output), Some(verified)).await;
    }
    // 答えと証拠は残す(落ちたものがあれば、流し直さずに見られるように)
    if let Some(why) = changed {
        return s.unverified(n, why, Some(output), Some(verified)).await;
    }
    let (result, note) = match verdict {
        Verdict::Unusable(why) => return s.unverified(n, why, Some(output), Some(verified)).await,
        Verdict::Passed => {
            let n = verified.checks.iter().filter(|c| c.result == crate::verify::Outcome::Noticed).count();
            (RunResult::Passed, (n > 0).then(|| format!("気付いたことが {n} 件ある")))
        }
        Verdict::Failed => (RunResult::Failed, None),
        Verdict::Unverified => (RunResult::Void, Some("確かめられなかったものがある".to_string())),
    };
    s.end(n, move |f| {
        let next = match result {
            RunResult::Void => Next::Ask {
                reason: format!("段 {} で、動かして確かめられなかったものがある", f.at),
                limit: false,
            },
            r => f.after(&wf, r == RunResult::Passed),
        };
        let output = Some(output);
        FlowEvent::Ended { n, result, head: None, exit: None, output, note, verify: Some(verified), skip: None, next }
    })
    .await
}

/// `garenne task flow log` で見せる、動かして確かめた結果
fn verified_text(v: &crate::flow::Verified, problems: &[String]) -> String {
    let who = crate::flow::who(v.agent, v.model.as_deref(), &v.tier, v.pick.as_ref());
    let mut s = format!("動かして確かめた: {who}\n{}", v.list(None));
    if !problems.is_empty() {
        s.push_str(&format!("答えに足りないもの:\n- {}\n", problems.join("\n- ")));
    }
    if !v.uncovered.is_empty() {
        s.push_str(&format!("方針に手順の無いファイル:\n- {}\n", v.uncovered.join("\n- ")));
    }
    s
}

impl StepCtx<'_> {
    /// worktree で共用しているものの、いまの様子(分からなければ、比べない)。`since` は、比べる前の様子(一緒に返す)
    async fn shared(
        &self,
        since: Option<crate::shared::Shared>,
    ) -> Option<(crate::shared::Shared, Option<crate::shared::Shared>)> {
        let d = self.dir();
        let look = move || crate::shared::Shared::look(&d, since.as_ref()).map(|now| (now, since));
        tokio::task::spawn_blocking(look)
            .await
            .map_err(anyhow::Error::from)
            .flatten()
            .inspect_err(|e| eprintln!("garenne: タスク {} の、共用の設定を見られない: {e:#}", self.t.id))
            .ok()
    }

    /// `before` から変わったもの(変わっていないか、流していなければ None)
    async fn shared_changed(&self, before: Option<Option<crate::shared::Shared>>) -> Option<Vec<String>> {
        let Some(before) = before? else {
            return Some(vec!["分からない(流す前の共用の設定を読めなかった)".into()]);
        };
        let Some((now, Some(before))) = self.shared(Some(before)).await else {
            return Some(vec!["共用の設定が読めなくなった".into()]);
        };
        let d = self.dir();
        let changed = tokio::task::spawn_blocking(move || before.changed(&d, &now)).await.ok()?;
        (!changed.is_empty()).then_some(changed)
    }

    /// 窓口(いなければリード)に伝え、段を止めるわけを返す
    async fn tell_changed(&self, what: &[String]) -> String {
        let why = format!("流しているあいだに、worktree で共用しているものが変わった:{}", what.join("・"));
        // だれにも届かなくても、本体の記録には残す
        eprintln!("garenne: タスク {} の段 {}: {why}", self.t.id, self.f.at);
        let body = crate::shared::told(&self.t.id, &self.f.at, &self.t.repo, what);
        let desk = holder_of(self.core, crate::session::Role::Desk)
            .await
            .ok()
            .map(|d| (d, "メインエージェントに伝えた。戻すかが決まるまで、流し直さない"));
        let lead = contact_lead(self.core, self.t)
            .await
            .map(|l| (l, "メインエージェントに届かないので、タスクリードに伝えた。人かメインエージェントに伝え、戻すかが決まるまで、流し直さない"));
        for (to, said) in desk.into_iter().chain(lead) {
            let kind = crate::proto::Kind::Report;
            match core_notify_as(self.core, crate::TASK_SENDER, to, kind, body.clone(), None).await {
                Ok(_) => return format!("{why}({said})"),
                Err(e) => eprintln!("garenne: 共用の設定が変わったことを、伝えられない: {e:#}"),
            }
        }
        format!("{why}(だれにも伝えられなかった。人かメインエージェントに伝える)")
    }

    /// この変更の目的:ワークフローがどのチケットのものか指されていれば、その題と説明。分からなければ、始めたときと今の担当の
    /// 全部。タスクの題と説明は、チケットの写しでなければ(始めたときに担当が無かったなら、写しでも)足す
    async fn purpose(&self) -> Result<crate::review::Purpose> {
        let (task, f) = (self.t.id.clone(), self.f);
        let (ticket, named, started) = (f.ticket.clone(), f.named, f.started_ms);
        let own = titled(&self.t.title, self.t.body.as_deref());
        with_tickets(self.core, move |ts| {
            let copied = ts.all().iter().any(|t| t.made(&task));
            let (of, sure) = match ticket {
                // 本体が付けただけなら、チケット無しで立てたタスクの、もとの仕事のものかもしれない
                Some(id) => (vec![ts.get(&id)?], named || copied),
                None => {
                    let at_start = |t: &crate::ticket::Ticket| t.held_at(&task, started);
                    let all = ts.all();
                    let sure = copied && all.iter().any(|t| at_start(t));
                    (all.into_iter().filter(|t| at_start(t) || t.held_at(&task, u64::MAX)).collect(), sure)
                }
            };
            let own = (!sure).then_some(own);
            let of = of.into_iter().map(|t| titled(&t.title, t.body.as_deref()));
            Ok(crate::review::Purpose(own.into_iter().chain(of).collect()))
        })
        .await
    }

    /// `n` 番の終わりを書く(もう動かしていなければ書かない)
    pub(super) async fn end(&self, n: u32, ev: impl FnOnce(&Flow) -> FlowEvent + Send + 'static) -> Result<bool> {
        let id = self.t.id.clone();
        with_tasks(self.core, move |t| t.flow(&id, |t| Ok(t.flow.as_ref().filter(|_| running(Some(t), n)).map(ev))))
            .await
            .map(|_| true)
    }

    /// `n` 番のレビューを流せなかった。回数に数えずに聞く(直せば進むものなので、リードがやり直してよい)
    async fn unreviewed(&self, n: u32, why: String, output: Option<String>) -> Result<bool> {
        self.void(n, "のレビューを流せなかった", why, output, None).await
    }

    /// `n` 番で流すエージェントと、選んだわけを残す(書けなくても流す)
    async fn keep_picked(&self, n: u32, who: &crate::review::Reviewer, tier: crate::workflow::Tier) {
        let made = crate::pick::Made { session: None, agent: who.agent, pick: Some(who.pick(tier)) };
        if let Err(e) = self.end(n, move |_| FlowEvent::Made { n, made }).await {
            eprintln!("garenne: タスク {} の {n} 番に、選んだものを書けない: {e:#}", self.t.id);
        }
    }

    /// `n` 番で動かして確かめる段を流せなかったか、答えが使えない。同じく、数えずに聞く
    async fn unverified(
        &self,
        n: u32,
        why: String,
        output: Option<String>,
        verify: Option<crate::flow::Verified>,
    ) -> Result<bool> {
        self.void(n, "で、動かして確かめた答えを使えない", why, output, verify).await
    }

    /// 方針に、変えたファイルを手元で流す検査が無い。流さずに進む。GitHub で見る検査 `on_ci` があれば、関門がそれを見る
    async fn no_checks(&self, n: u32, on_ci: Vec<String>) -> Result<bool> {
        let wf = crate::workflow::parse(&self.f.def)?;
        let note = match on_ci.is_empty() {
            true => "方針に、変えたファイルの検査(checks)が無いので飛ばした".to_string(),
            false => format!("手元では流さず、マージの前に、GitHub で通ったかを見る: {}", on_ci.join("・")),
        };
        if !on_ci.is_empty() {
            self.end(n, move |_| FlowEvent::Checks { n, checks: Vec::new(), on_ci }).await?;
        }
        self.end(n, move |f| FlowEvent::Ended {
            n,
            result: RunResult::Skipped,
            head: None,
            exit: None,
            output: None,
            note: Some(note),
            verify: None,
            skip: None,
            next: f.after(&wf, true),
        })
        .await
    }

    /// `n` 番を、人に許してもらうまで止める。許しは `on`(commit か、リポジトリ)に結び付く
    pub(super) async fn need(&self, n: u32, consent: crate::flow::Consent, on: String, reason: String) -> Result<bool> {
        self.end(n, move |_| FlowEvent::Need { n, consent, on, reason }).await
    }

    pub(super) async fn void(
        &self,
        n: u32,
        what: &'static str,
        why: String,
        output: Option<String>,
        verify: Option<crate::flow::Verified>,
    ) -> Result<bool> {
        self.end(n, move |f| FlowEvent::Ended {
            n,
            result: RunResult::Void,
            head: None,
            exit: None,
            output,
            next: Next::Ask { reason: format!("段 {} {what}: {why}", f.at), limit: false },
            note: Some(why),
            verify,
            skip: None,
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn what_was_left_is_stopped_before_the_next_run() {
        // 見張り役と頭はもういない。印も無く、前に止め切れなかったことだけが残っている
        let mut c = std::process::Command::new("sleep").arg("60").spawn().unwrap();
        let left = vec![(c.id(), process_start(c.id()).unwrap())];
        let mut p = crate::flow::Proc { pid: u32::MAX / 4, start: 1, cmd: None, mark: None, left: Vec::new() };
        assert_eq!(command_left(&p).await, None);
        assert!(c.try_wait().unwrap().is_none());
        p.left = left;
        assert_eq!(command_left(&p).await, None);
        assert!(!c.wait().unwrap().success());
    }
}

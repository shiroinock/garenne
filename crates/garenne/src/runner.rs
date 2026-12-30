//! 段のコマンドを流す。
//!
//! 本体はコマンドを直に立てず、あいだに見張り役(`garenne step-run`)を置く。見張り役はコマンドを別のプロセスグループで
//! 立て、終わったとき・本体がやめると決めたとき・本体がいなくなったとき(どんな落ち方でも)に、子孫ごと止める。
//! PID の記録を頼りに後から止める形だと、記録する前に落ちたものや、先頭だけ終わって残った子を止められないため。
//! 子は別のプロセスグループに移ることがある(Claude Code は、コマンドを1つずつ別のグループで立てる)ので、グループの
//! ほかに、子孫をたどって止める([`Family`])。

use crate::process::{Family, MARK_ENV, group_alive, process_start};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 出力がこれを超えたら止める(ディスクを埋めないように)
pub const MAX_OUTPUT: u64 = 1 << 30;

const TICK: Duration = Duration::from_millis(50);

/// 子孫を見る間隔(TICK の数)。プロセスの一覧を引くので、終わったかよりは間を空ける
const LOOK: u32 = 5;

/// 残った子孫を止め切るのを待つ長さ
const STOPPING: Duration = Duration::from_secs(2);
/// 人が止めたものが、自分で後始末をして終わるのを待つ長さ
const CLEANING: Duration = Duration::from_secs(3);

/// 見張り役に止めさせるのを待つ長さ。過ぎたら、本体が直に止める
const GRACE: Duration = Duration::from_secs(5);

/// 見張り役が本体に伝えること(標準出力に、1行ずつの JSON で書く)
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Report {
    /// コマンドを立てた(PID と立った時刻)
    Started(u32, Option<u64>),
    /// 終わり方と、止め切れずに残ったものの PID と立った時刻
    Ended(Ended, Vec<(u32, u64)>),
}

/// 段のコマンドは終わったが、止め切れないものが残っている(次の段と、同じ worktree で並んで動かないように、進めない)
#[derive(Debug)]
pub struct Left(pub Vec<(u32, u64)>);

impl std::fmt::Display for Left {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let pids: Vec<String> = self.0.iter().map(|(pid, _)| pid.to_string()).collect();
        write!(f, "止めても終わらないプロセスが残っている(PID {})", pids.join("・"))
    }
}

impl std::error::Error for Left {}

/// コマンドの終わり方
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    Exit(i32),
    Signal(i32),
    TooMuchOutput,
    /// コマンドを立てられなかった
    NotStarted(String),
    /// 本体が止めた:時間切れ
    TimedOut,
    /// 本体が止めた:やめられた・タスクが終わった
    Cancelled,
}

/// コマンドの入力と出力のファイル
#[derive(Debug, Clone, Copy)]
pub struct Files<'a> {
    /// 出力(標準出力と標準エラー)を書く
    pub output: &'a Path,
    /// 標準入力に渡す(無ければ空)
    pub input: Option<&'a Path>,
    /// 標準出力だけを、`output` でなくここに書く
    pub answer: Option<&'a Path>,
    /// `answer` は1行ごとの JSON なので、縮めて書く([`crate::spent::shrink`])
    pub shrink: bool,
}

/// 縮めるときに、1行として読む長さの上限
const MAX_LINE: u64 = 64 << 20;

/// 管 `from` を1行ずつ読み、縮めて `file` に書く。`limit` は、縮めたあとの長さで見る
fn copy_lines(
    from: std::io::PipeReader,
    mut file: std::fs::File,
    limit: u64,
    over: &AtomicBool,
) -> std::io::Result<()> {
    use std::io::BufRead;
    let mut from = std::io::BufReader::new(from);
    let mut left = limit;
    loop {
        let mut line = Vec::new();
        if (&mut from).take(MAX_LINE).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let end = line.pop_if(|c| *c == b'\n').is_some();
        let Some(mut small) = crate::spent::shrink(&line) else { continue };
        small.extend(end.then_some(b'\n'));
        if small.len() as u64 > left {
            over.store(true, Ordering::SeqCst);
            continue;
        }
        left -= small.len() as u64;
        file.write_all(&small)?;
    }
}

/// 管 `from` を読み切って `file` に書く。`limit` を超えた分は捨てて、`over` を立てる
fn copy(mut from: std::io::PipeReader, mut file: std::fs::File, limit: u64, over: &AtomicBool) -> std::io::Result<()> {
    let mut buf = vec![0; 64 << 10];
    let mut left = limit;
    loop {
        match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                let take = (n as u64).min(left) as usize;
                file.write_all(&buf[..take])?;
                left -= take as u64;
                if take < n {
                    over.store(true, Ordering::SeqCst);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// 見張り役の仕事:コマンドを立て、出力を `files` に書き、終わり方を返す。`gone` が真に
/// なったら(本体がいない)、止めて Cancelled を返す。終わり方のあとに、止め切れなかったものの PID と立った時刻も返す。`started` は、立てたコマンドの PID を受け取る。`mark` は、
/// コマンドの環境に入れてある印
pub fn supervise(
    mut cmd: Command,
    files: Files,
    limit: u64,
    mark: Option<&str>,
    started: impl FnOnce(u32),
    gone: impl Fn() -> bool,
) -> Result<(Ended, Vec<(u32, u64)>)> {
    let create = |p: &Path| std::fs::File::create(p).with_context(|| format!("{} を作れない", p.display()));
    // ファイルを直に渡さず、管で受ける(コマンドが /dev/stderr などを開き直すと、ファイルの中身が消えるので)
    let (from, to) = std::io::pipe()?;
    let mut pipes = vec![(from, create(files.output)?, false)];
    let stdout = match files.answer {
        Some(p) => {
            let (from, to) = std::io::pipe()?;
            pipes.push((from, create(p)?, files.shrink));
            to
        }
        None => to.try_clone()?,
    };
    let stdin = match files.input {
        Some(p) => std::fs::File::open(p).with_context(|| format!("{} を読めない", p.display()))?.into(),
        None => Stdio::null(),
    };
    let spawned = cmd.stdin(stdin).stdout(stdout).stderr(to).process_group(0).spawn();
    let name = Path::new(cmd.get_program()).display().to_string();
    // 管の書く側を手元に残さない(残すと、コマンドが終わっても読み終わらない)
    drop(cmd);
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return Ok((Ended::NotStarted(format!("{name} を立てられない: {e}")), Vec::new())),
    };
    let pid = child.id();
    // まだ回収していないので、この番号はコマンドのもの
    let mut family = Family::new(process_start(pid).map(|s| (pid, s)), mark);
    started(child.id());
    let over = Arc::new(AtomicBool::new(false));
    let (done, finished) = std::sync::mpsc::channel::<std::io::Result<()>>();
    let copies = pipes.len();
    for (from, file, shrink) in pipes {
        let (done, flag) = (done.clone(), over.clone());
        std::thread::spawn(move || {
            let got = if shrink { copy_lines(from, file, limit, &flag) } else { copy(from, file, limit, &flag) };
            let _ = done.send(got);
        });
    }
    let mut tick = 0u32;
    let mut ended = loop {
        if let Some(st) = child.try_wait()? {
            break match st.code() {
                Some(c) => Ended::Exit(c),
                None => Ended::Signal(st.signal().unwrap_or(0)),
            };
        }
        let stop =
            if gone() { Some(Ended::Cancelled) } else { over.load(Ordering::SeqCst).then_some(Ended::TooMuchOutput) };
        if tick.is_multiple_of(LOOK) {
            family.look();
        }
        tick = tick.wrapping_add(1);
        if let Some(why) = stop {
            family.look_all();
            kill_group(child.id());
            child.wait()?;
            break why;
        }
        std::thread::sleep(TICK);
    };
    // 裏に残した子も止める(次の段と同じ worktree を触り続けないように)
    // 先に覚える(グループごと止めると、その中のものから、別のグループの子をたどれなくなる)
    family.look_all();
    kill_group(child.id());
    let left = family.stop(STOPPING);
    // 残りの出力を読み切る。見つけられなかった子が管を持ち続けることがあるので、待つのは少しだけ
    let until = Instant::now() + Duration::from_secs(2);
    for _ in 0..copies {
        if let Ok(r) = finished.recv_timeout(until.saturating_duration_since(Instant::now())) {
            r.context("出力を書けない")?;
        }
    }
    if ended != Ended::Cancelled && over.load(Ordering::SeqCst) {
        ended = Ended::TooMuchOutput;
    }
    Ok((ended, left))
}

/// 見張り役(`garenne step-run`)の本体。標準入力が閉じるか、親が変わったら、本体がいないとみなす
pub fn supervisor_main(files: Files, argv: &[String]) -> Result<()> {
    let parent = unsafe { libc::getppid() };
    let closed = Arc::new(AtomicBool::new(false));
    let flag = closed.clone();
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        flag.store(true, Ordering::SeqCst);
    });
    let (bin, args) = argv.split_first().context("流すコマンドが無い")?;
    let mut cmd = Command::new(bin);
    cmd.args(args);
    // 本体が立てる印は、コマンドに渡さない(中で garenne を呼んだとき、セッションからの頼みと取り違えないように)
    cmd.env_remove(crate::SESSION_ENV);
    let gone = || closed.load(Ordering::SeqCst) || unsafe { libc::getppid() } != parent;
    // 本体がもういなければ書けない。そのときは gone で気付くので、ここでは落ちない
    let report = |r: Report| {
        let mut line = serde_json::to_vec(&r).unwrap_or_default();
        line.push(b'\n');
        std::io::stdout().write_all(&line).and_then(|_| std::io::stdout().flush()).ok();
    };
    let mark = std::env::var(MARK_ENV).ok();
    let (ended, left) = supervise(
        cmd,
        files,
        MAX_OUTPUT,
        mark.as_deref(),
        |pid| report(Report::Started(pid, process_start(pid))),
        gone,
    )?;
    report(Report::Ended(ended, left));
    Ok(())
}

/// 見張り役 `cmd` を立てて、終わるまで待つ。`mark` は、このコマンドだけの印([`crate::process::new_mark`])。`spawned` は、見張り役の PID と、分かったらコマンドの PID を受け取る。
/// `keep` は待つあいだ時々呼び、偽なら止める。止め切れないものが残れば、終わり方の代わりに [`Left`] を返す
pub fn run(
    mut cmd: Command,
    mark: &str,
    timeout: Duration,
    spawned: impl Fn(u32, Option<(u32, u64)>),
    keep: impl Fn() -> bool,
) -> Result<Ended> {
    let mut child = cmd
        .env(MARK_ENV, mark)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()
        .context("コマンドの見張り役を立てられない")?;
    let me = child.id();
    spawned(me, None);
    let from = child.stdout.take().context("見張り役の答えを読めない")?;
    let (tx, reports) = std::sync::mpsc::channel::<Report>();
    std::thread::spawn(move || {
        for line in BufReader::new(from).lines().map_while(Result::ok) {
            if let Ok(r) = serde_json::from_str(&line) {
                let _ = tx.send(r);
            }
        }
    });
    let mut command = None;
    let mut ended = None;
    let begin = Instant::now();
    let mut tick = 0u32;
    loop {
        // 終わったかを先に見る。終わっていれば、書いたものを最後まで読む(読む糸が終わると、受け口が閉じる)
        let exited = child.try_wait()?.is_some();
        let got: Vec<Report> = if exited { reports.iter().collect() } else { reports.try_iter().collect() };
        for r in got {
            match r {
                Report::Started(pid, start) => {
                    command = start.map(|s| (pid, s));
                    spawned(me, command);
                }
                Report::Ended(e, left) => ended = Some((e, left)),
            }
        }
        if exited {
            // 見張り役だけが殺されたら、コマンドは残っているので、ここで止める
            let left = match &mut ended {
                Some((_, left)) => std::mem::take(left),
                None => stop_left(command, &[], Some(mark), true),
            };
            if !left.is_empty() {
                return Err(Left(left).into());
            }
            return ended.map(|(e, _)| e).context("コマンドの見張り役が、終わり方を返さずに終わった");
        }
        // 終わったかは細かく、ほかは 0.5 秒ごとに見る
        if tick.is_multiple_of(10) {
            if !keep() {
                return stop(child, reports, command, mark, Ended::Cancelled);
            }
            if begin.elapsed() >= timeout {
                return stop(child, reports, command, mark, Ended::TimedOut);
            }
        }
        tick += 1;
        std::thread::sleep(TICK);
    }
}

/// 標準入力を閉じて、見張り役にコマンドを止めさせる。気付かなければ(macOS では、同時に立てた別の子に管の書く側が
/// 漏れて、閉じたことが届かないことがある)、コマンドと見張り役を直に止める。
/// 止め切れないものが残れば [`Left`] を返す(`reports` は、見張り役が伝えてくること)
fn stop(
    mut child: Child,
    reports: std::sync::mpsc::Receiver<Report>,
    command: Option<(u32, u64)>,
    mark: &str,
    why: Ended,
) -> Result<Ended> {
    drop(child.stdin.take());
    let until = Instant::now() + GRACE;
    while child.try_wait()?.is_none() {
        if Instant::now() >= until {
            child.kill()?;
            child.wait()?;
            let left = stop_left(command, &[], Some(mark), true);
            if !left.is_empty() {
                return Err(Left(left).into());
            }
            break;
        }
        std::thread::sleep(TICK);
    }
    for r in reports.iter() {
        if let Report::Ended(_, left) = r
            && !left.is_empty()
        {
            return Err(Left(left).into());
        }
    }
    Ok(why)
}

/// 見張り役がいなくなったあとに残ったコマンド(分かっていれば、その頭の PID と立った時刻)と、その子孫・印 `mark` の
/// 付いたものを止め、止め切れなかったものの PID と立った時刻を返す。`before` は、
/// 前に止め切れなかったもの。頭がもういないときに同じグループに残ったものは、`fresh`(流していた本体が、
/// すぐに止める)のときだけ止める(あとからでは、流したものだと確かめきれない)
pub(crate) fn stop_left(
    command: Option<(u32, u64)>,
    before: &[(u32, u64)],
    mark: Option<&str>,
    fresh: bool,
) -> Vec<(u32, u64)> {
    let mut family = Family::new(command, mark);
    family.also(before);
    family.look_all();
    if let Some((pid, start)) = command
        && process_start(pid).map_or(fresh, |now| now == start)
    {
        kill_group(pid);
    }
    family.stop(STOPPING)
}

/// 人が止めると決めたコマンドを、その子孫と一緒に止め、止め切れなかったものを返す。初めに1度だけ終わるよう頼み、後始末(一時フォルダや
/// ロックを消す、など)をして自分で終わるのを `CLEANING` まで待つ。そのあいだに始まったもの(後始末のコマンド)には、手を出さない。
/// 親と離れて残ったものは、コマンドがグループの頭なら、同じグループから見つけて止める(頭でなければ、見つけられない)
pub(crate) fn stop_asked(command: (u32, u64)) -> Vec<(u32, u64)> {
    let mut family = Family::new(Some(command), None);
    family.look_all();
    let head = i32::try_from(command.0).ok().filter(|p| *p > 1 && unsafe { libc::getpgid(*p) } == *p);
    family.ask();
    if let Some(p) = head {
        unsafe { libc::kill(-p, libc::SIGTERM) };
    }
    let begin = Instant::now();
    while begin.elapsed() < CLEANING && (family.left() || head.is_some_and(|_| group_alive(command.0))) {
        std::thread::sleep(Duration::from_millis(20));
    }
    if head.is_some() && group_alive(command.0) {
        kill_group(command.0);
    }
    family.stop(STOPPING)
}

/// プロセスグループごと止める
pub fn kill_group(pid: u32) {
    if let Ok(p) = i32::try_from(pid)
        && p > 1
    {
        unsafe { libc::kill(-p, libc::SIGKILL) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(output: &Path) -> Files<'_> {
        Files { output, input: None, answer: None, shrink: false }
    }

    #[test]
    fn the_answer_is_kept_apart_from_the_log() {
        let at = |n: &str| std::env::temp_dir().join(format!("garenne-runner-{n}-{}", std::process::id()));
        let (output, input, answer) = (at("log"), at("in"), at("answer"));
        std::fs::write(&input, "hi\n").unwrap();
        let mut c = Command::new("sh");
        c.args(["-c", "echo log >&2; cat"]);
        let files = Files { output: &output, input: Some(&input), answer: Some(&answer), shrink: false };
        assert_eq!(supervise(c, files, 100, None, |_| {}, || false).unwrap().0, Ended::Exit(0));
        assert_eq!(std::fs::read_to_string(&output).unwrap(), "log\n");
        assert_eq!(std::fs::read_to_string(&answer).unwrap(), "hi\n");
        // 1行ごとの JSON なら、縮めてから上限を見る(読んだ画像などで、上限に届かないように)
        let big = r#"printf '{"type":"system","x":"%09000d"}\n{"type":"result"}' 0"#;
        let files = Files { shrink: true, ..files };
        let mut cmd = Command::new("sh");
        cmd.args(["-c", big]);
        let (ended, _) = supervise(cmd, files, 100, None, |_| {}, || false).unwrap();
        assert_eq!((ended, std::fs::read_to_string(&answer).unwrap()), (Ended::Exit(0), r#"{"type":"result"}"#.into()));
        for f in [&output, &input, &answer] {
            let _ = std::fs::remove_file(f);
        }
    }

    #[test]
    fn what_could_not_be_stopped_is_told_instead_of_the_end() {
        // 止め切れなかったと言う見張り役の振り
        let mut c = Command::new("sh");
        c.args(["-c", "echo '{\"ended\":[{\"exit\":0},[[12,1],[34,2]]]}'"]);
        let e = run(c, "x", Duration::from_secs(60), |_, _| {}, || true).unwrap_err();
        assert_eq!(e.downcast_ref::<Left>().unwrap().0, [(12, 1), (34, 2)]);
        assert!(e.to_string().contains("PID 12・34"), "{e}");
        // 時間切れ・中止で、見張り役に止めさせたときも同じ
        for (limit, keep) in [(Duration::ZERO, true), (Duration::from_secs(60), false)] {
            let mut c = Command::new("sh");
            c.args(["-c", "cat >/dev/null; echo '{\"ended\":[\"cancelled\",[[12,1]]]}'"]);
            let e = run(c, "x", limit, |_, _| {}, || keep).unwrap_err();
            assert_eq!(e.downcast_ref::<Left>().unwrap().0, [(12, 1)]);
        }
    }

    #[test]
    fn what_was_left_before_is_stopped_again_only_if_it_is_the_same() {
        let mut c = Command::new("sleep").arg("60").process_group(0).spawn().unwrap();
        let left = (c.id(), process_start(c.id()).unwrap());
        assert!(stop_left(None, &[(left.0, left.1 + 1)], None, false).is_empty());
        assert!(c.try_wait().unwrap().is_none());
        assert!(stop_left(None, &[left], None, false).is_empty());
        assert!(c.wait().unwrap().signal().is_some());
    }

    fn sh(name: &str, script: &str, limit: u64, gone: impl Fn() -> bool) -> (Ended, String) {
        let f = std::env::temp_dir().join(format!("garenne-runner-{name}-{}", std::process::id()));
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        let e = supervise(c, only(&f), limit, None, |_| {}, gone).unwrap().0;
        let out = std::fs::read_to_string(&f).unwrap();
        let _ = std::fs::remove_file(&f);
        (e, out)
    }

    #[test]
    fn output_and_the_way_it_ended_are_kept() {
        let (e, out) = sh("exit", "echo a; echo b >&2; exit 3", 100, || false);
        assert_eq!((e, out.as_str()), (Ended::Exit(3), "a\nb\n"));
        // 開き直して書いても、前の出力は消えない
        assert_eq!(sh("reopen", "echo a; echo b > /dev/stderr", 100, || false).1, "a\nb\n");
        assert_eq!(sh("signal", "kill -9 $$", 100, || false).0, Ended::Signal(9));
        // すぐ終わったものも、流し続けるものも、多すぎれば落ちたとする
        assert_eq!(sh("over", "echo 12345", 5, || false), (Ended::TooMuchOutput, "12345".into()));
        assert_eq!(sh("flood", "while :; do echo x; done", 1000, || false).0, Ended::TooMuchOutput);
        let f = std::env::temp_dir().join(format!("garenne-runner-none-{}", std::process::id()));
        let e = supervise(Command::new("/nai/command"), only(&f), 100, None, |_| {}, || false).unwrap().0;
        assert!(matches!(&e, Ended::NotStarted(m) if m.contains("/nai/command")), "{e:?}");
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn children_do_not_outlive_the_step() {
        // ふつうに終わっても、裏に残した子は止める
        let (e, out) = sh("bg", "sleep 60 & echo $!", 100, || false);
        assert_eq!(e, Ended::Exit(0));
        gone(out.trim().parse().unwrap());
        // 本体がいなくなったら、子や孫ごと止める(先頭は終わり、裏の子だけが残っているときも)
        let begin = Instant::now();
        let (e, out) = sh("gone", "sleep 60 & echo $!; wait", 100, || begin.elapsed() > Duration::from_secs(1));
        assert_eq!(e, Ended::Cancelled);
        gone(out.trim().parse().unwrap());
    }

    #[test]
    fn children_in_other_groups_do_not_outlive_the_step() {
        // `set -m` は、裏の子を1つずつ別のグループで立てる。見えるまで待ってから終わる
        let (e, out) = sh("moved", "set -m; sleep 60 & echo $!; sleep 1", 100, || false);
        assert_eq!(e, Ended::Exit(0));
        gone(out.trim().parse().unwrap());
        // 見る間もなく親が終わっても、印で見つける
        let mark = crate::process::new_mark().unwrap();
        let f = std::env::temp_dir().join(format!("garenne-runner-marked-{}", std::process::id()));
        let mut c = Command::new("sh");
        c.args(["-c", "set -m; (sleep 60 & echo $!)"]).env(MARK_ENV, &mark);
        assert_eq!(supervise(c, only(&f), 100, Some(&mark), |_| {}, || false).unwrap().0, Ended::Exit(0));
        gone(std::fs::read_to_string(&f).unwrap().trim().parse().unwrap());
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn what_a_dead_supervisor_left_is_stopped_from_the_head() {
        let f = std::env::temp_dir().join(format!("garenne-runner-left-{}", std::process::id()));
        // 印の無い(環境を読めないものと同じ)、別のグループの子
        let mut c = Command::new("sh");
        c.args(["-c", "set -m; sleep 60 & echo $! > \"$1\"; wait", "sh"]).arg(&f).process_group(0);
        let mut head = c.spawn().unwrap();
        let start = process_start(head.id()).unwrap();
        std::thread::sleep(Duration::from_millis(500));
        // 立った時刻が違えば、番号を使い回した別のものなので、触らない
        assert!(stop_left(Some((head.id(), start + 1)), &[], None, true).is_empty());
        assert!(head.try_wait().unwrap().is_none());
        std::thread::scope(|s| {
            s.spawn(|| assert!(stop_left(Some((head.id(), start)), &[], None, false).is_empty()));
        });
        head.wait().unwrap();
        gone(std::fs::read_to_string(&f).unwrap().trim().parse().unwrap());
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn a_child_left_in_the_group_without_its_head_is_stopped_only_right_away() {
        let mut c = Command::new("sh");
        // 頭は先に終わる。印は無い
        c.args(["-c", "sleep 60 >/dev/null & echo $!"]).process_group(0).stdout(Stdio::piped());
        let mut head = c.spawn().unwrap();
        let root = (head.id(), process_start(head.id()).unwrap());
        let mut out = String::new();
        head.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        head.wait().unwrap();
        let child: i32 = out.trim().parse().unwrap();
        assert!(stop_left(Some(root), &[], None, false).is_empty());
        assert_eq!(unsafe { libc::kill(child, 0) }, 0);
        stop_left(Some(root), &[], None, true);
        gone(child);
    }

    #[test]
    fn a_supervisor_that_does_not_notice_is_stopped_with_its_command() {
        // 標準入力が閉じても気付かない見張り役の振り。コマンドは別のグループで動いている
        let mut command = Command::new("sleep").arg("60").process_group(0).spawn().unwrap();
        let mut c = Command::new("sh");
        c.args([
            "-c",
            &format!(
                "echo '{{\"started\":[{},{}]}}'; exec sleep 60",
                command.id(),
                process_start(command.id()).unwrap()
            ),
        ]);
        let seen = AtomicBool::new(false);
        let begin = Instant::now();
        let spawned = |_, cmd: Option<(u32, u64)>| seen.store(cmd.is_some(), Ordering::SeqCst);
        let e = run(c, "x", Duration::from_secs(60), spawned, || !seen.load(Ordering::SeqCst)).unwrap();
        assert_eq!(e, Ended::Cancelled);
        assert_eq!(command.wait().unwrap().signal(), Some(libc::SIGKILL));
        assert!(begin.elapsed() < Duration::from_secs(30));
    }

    fn gone(pid: i32) {
        let until = Instant::now() + Duration::from_secs(10);
        // 親のいない子は、回収されるまで残って見えることがある(試験の場によっては、回収するものがいない)
        let zombie = || {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z')))
        };
        while unsafe { libc::kill(pid, 0) } == 0 && !zombie() {
            assert!(Instant::now() < until, "{pid} が残っている");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

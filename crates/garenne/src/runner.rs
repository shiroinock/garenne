//! 段のコマンドを流す。
//!
//! 本体はコマンドを直に立てず、あいだに見張り役(`garenne step-run`)を置く。見張り役はコマンドを別のプロセスグループで
//! 立て、終わったとき・本体がやめると決めたとき・本体がいなくなったとき(どんな落ち方でも)に、グループごと止める。
//! PID の記録を頼りに後から止める形だと、記録する前に落ちたものや、先頭だけ終わって残った子を止められないため。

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

/// 見張り役に止めさせるのを待つ長さ。過ぎたら、本体が直に止める
const GRACE: Duration = Duration::from_secs(5);

/// 見張り役が本体に伝えること(標準出力に、1行ずつの JSON で書く)
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Report {
    /// コマンドを立てた(PID)
    Started(u32),
    Ended(Ended),
}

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

/// 見張り役の仕事:コマンドを立て、出力(標準出力と標準エラー)を `output` に書き、終わり方を返す。`gone` が真に
/// なったら(本体がいない)、止めて Cancelled を返す。`started` は、立てたコマンドの PID を受け取る
pub fn supervise(
    mut cmd: Command,
    output: &Path,
    limit: u64,
    started: impl FnOnce(u32),
    gone: impl Fn() -> bool,
) -> Result<Ended> {
    let mut file = std::fs::File::create(output).with_context(|| format!("{} を作れない", output.display()))?;
    // ファイルを直に渡さず、管で受ける(コマンドが /dev/stderr などを開き直すと、ファイルの中身が消えるので)
    let (mut from, to) = std::io::pipe()?;
    let spawned = cmd.stdin(Stdio::null()).stdout(to.try_clone()?).stderr(to).process_group(0).spawn();
    let name = Path::new(cmd.get_program()).display().to_string();
    // 管の書く側を手元に残さない(残すと、コマンドが終わっても読み終わらない)
    drop(cmd);
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return Ok(Ended::NotStarted(format!("{name} を立てられない: {e}"))),
    };
    started(child.id());
    let over = Arc::new(AtomicBool::new(false));
    let (done, finished) = std::sync::mpsc::channel::<std::io::Result<()>>();
    let flag = over.clone();
    std::thread::spawn(move || {
        let mut buf = vec![0; 64 << 10];
        let mut left = limit;
        let _ = done.send(loop {
            match from.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    let take = (n as u64).min(left) as usize;
                    if let Err(e) = file.write_all(&buf[..take]) {
                        break Err(e);
                    }
                    left -= take as u64;
                    if take < n {
                        flag.store(true, Ordering::SeqCst);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        });
    });
    let mut ended = loop {
        if let Some(st) = child.try_wait()? {
            break match st.code() {
                Some(c) => Ended::Exit(c),
                None => Ended::Signal(st.signal().unwrap_or(0)),
            };
        }
        let stop =
            if gone() { Some(Ended::Cancelled) } else { over.load(Ordering::SeqCst).then_some(Ended::TooMuchOutput) };
        if let Some(why) = stop {
            kill_group(child.id());
            child.wait()?;
            break why;
        }
        std::thread::sleep(TICK);
    };
    // 裏に残した子も止める(次の段と同じ worktree を触り続けないように)
    kill_group(child.id());
    // 残りの出力を読み切る。グループを抜けた子が管を持ち続けることがあるので、待つのは少しだけ
    if let Ok(r) = finished.recv_timeout(Duration::from_secs(2)) {
        r.context("出力を書けない")?;
    }
    if ended != Ended::Cancelled && over.load(Ordering::SeqCst) {
        ended = Ended::TooMuchOutput;
    }
    Ok(ended)
}

/// 見張り役(`garenne step-run`)の本体。標準入力が閉じるか、親が変わったら、本体がいないとみなす
pub fn supervisor_main(output: &Path, argv: &[String]) -> Result<()> {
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
    let ended = supervise(cmd, output, MAX_OUTPUT, |pid| report(Report::Started(pid)), gone)?;
    report(Report::Ended(ended));
    Ok(())
}

/// 見張り役 `cmd` を立てて、終わるまで待つ。`spawned` は、見張り役の PID と、分かったらコマンドの PID を受け取る。
/// `keep` は待つあいだ時々呼び、偽なら止める
pub fn run(
    mut cmd: Command,
    timeout: Duration,
    spawned: impl Fn(u32, Option<u32>),
    keep: impl Fn() -> bool,
) -> Result<Ended> {
    let mut child = cmd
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
                Report::Started(pid) => {
                    command = Some(pid);
                    spawned(me, command);
                }
                Report::Ended(e) => ended = Some(e),
            }
        }
        if exited {
            // 見張り役だけが殺されたら、コマンドは残っているので、ここで止める
            if ended.is_none()
                && let Some(pid) = command
            {
                kill_group(pid);
            }
            return ended.context("コマンドの見張り役が、終わり方を返さずに終わった");
        }
        // 終わったかは細かく、ほかは 0.5 秒ごとに見る
        if tick.is_multiple_of(10) {
            if !keep() {
                return stop(child, command, Ended::Cancelled);
            }
            if begin.elapsed() >= timeout {
                return stop(child, command, Ended::TimedOut);
            }
        }
        tick += 1;
        std::thread::sleep(TICK);
    }
}

/// 標準入力を閉じて、見張り役にコマンドを止めさせる。気付かなければ(macOS では、同時に立てた別の子に管の書く側が
/// 漏れて、閉じたことが届かないことがある)、コマンドと見張り役を直に止める
fn stop(mut child: Child, command: Option<u32>, why: Ended) -> Result<Ended> {
    drop(child.stdin.take());
    let until = Instant::now() + GRACE;
    while child.try_wait()?.is_none() {
        if Instant::now() >= until {
            if let Some(pid) = command {
                kill_group(pid);
            }
            child.kill()?;
            child.wait()?;
            break;
        }
        std::thread::sleep(TICK);
    }
    Ok(why)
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

    fn sh(name: &str, script: &str, limit: u64, gone: impl Fn() -> bool) -> (Ended, String) {
        let f = std::env::temp_dir().join(format!("garenne-runner-{name}-{}", std::process::id()));
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        let e = supervise(c, &f, limit, |_| {}, gone).unwrap();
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
        let e = supervise(Command::new("/nai/command"), &f, 100, |_| {}, || false).unwrap();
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
    fn a_supervisor_that_does_not_notice_is_stopped_with_its_command() {
        // 標準入力が閉じても気付かない見張り役の振り。コマンドは別のグループで動いている
        let mut command = Command::new("sleep").arg("60").process_group(0).spawn().unwrap();
        let mut c = Command::new("sh");
        c.args(["-c", &format!("echo '{{\"started\":{}}}'; exec sleep 60", command.id())]);
        let seen = AtomicBool::new(false);
        let begin = Instant::now();
        let spawned = |_, cmd: Option<u32>| seen.store(cmd.is_some(), Ordering::SeqCst);
        let e = run(c, Duration::from_secs(60), spawned, || !seen.load(Ordering::SeqCst)).unwrap();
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

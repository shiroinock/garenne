//! 段のコマンドを流す。出力はファイルに書かせ、別のプロセスグループにして、止めるときは子や孫ごと止める。

use anyhow::{Context, Result};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// 出力がこれを超えたら止める(ディスクを埋めないように)
const MAX_OUTPUT: u64 = 1 << 30;

#[derive(Debug, PartialEq, Eq)]
pub enum Ended {
    Exit(i32),
    Signal(i32),
    TimedOut,
    TooMuchOutput,
    /// `keep` が偽を返したので止めた
    Cancelled,
}

/// コマンドを流して、終わるまで待つ。`spawned` は立ったすぐあとに PID を受け取る。`keep` は待つあいだ時々呼び、
/// 偽なら止める
pub fn run(
    mut cmd: Command,
    output: &Path,
    timeout: Duration,
    spawned: impl FnOnce(u32),
    keep: impl Fn() -> bool,
) -> Result<Ended> {
    let out = std::fs::File::create(output).with_context(|| format!("{} を作れない", output.display()))?;
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out)
        .process_group(0)
        .spawn()
        .with_context(|| format!("{} を立てられない", Path::new(cmd.get_program()).display()))?;
    let pid = child.id();
    spawned(pid);
    let begin = Instant::now();
    let mut tick = 0u32;
    let ended = loop {
        if let Some(st) = child.try_wait()? {
            break match st.code() {
                Some(c) => Ended::Exit(c),
                None => Ended::Signal(st.signal().unwrap_or(0)),
            };
        }
        // 終わったかは細かく、ほかは 0.5 秒ごとに見る
        if tick.is_multiple_of(10) {
            let big = std::fs::metadata(output).is_ok_and(|m| m.len() > MAX_OUTPUT);
            let why = if !keep() {
                Some(Ended::Cancelled)
            } else if begin.elapsed() >= timeout {
                Some(Ended::TimedOut)
            } else {
                big.then_some(Ended::TooMuchOutput)
            };
            if let Some(why) = why {
                kill_group(pid);
                child.wait()?;
                break why;
            }
        }
        tick += 1;
        std::thread::sleep(Duration::from_millis(50));
    };
    // 裏に残した子も止める(次の段と同じ worktree を触り続けないように)
    kill_group(pid);
    Ok(ended)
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

    fn sh(name: &str, script: &str, timeout_ms: u64, keep: impl Fn() -> bool) -> (Ended, String, Duration) {
        let f = std::env::temp_dir().join(format!("garenne-runner-{name}-{}", std::process::id()));
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        let t = Instant::now();
        let e = run(c, &f, Duration::from_millis(timeout_ms), |_| {}, keep).unwrap();
        let out = std::fs::read_to_string(&f).unwrap();
        let _ = std::fs::remove_file(&f);
        (e, out, t.elapsed())
    }

    #[test]
    fn output_and_exit_code_are_kept() {
        let (e, out, _) = sh("exit", "echo a; echo b >&2; exit 3", 10_000, || true);
        assert_eq!((e, out.as_str()), (Ended::Exit(3), "a\nb\n"));
        assert_eq!(sh("sig", "kill -9 $$", 10_000, || true).0, Ended::Signal(9));
    }

    #[test]
    fn it_is_stopped_with_its_children() {
        for (name, ms, keep, want) in
            [("time", 300, true, Ended::TimedOut), ("cancel", 60_000, false, Ended::Cancelled)]
        {
            // 孫の PID を書かせ、止めたあとに残っていないことを見る
            let (e, out, took) = sh(name, "sleep 60 & echo $!; wait", ms, || keep);
            assert_eq!(e, want);
            assert!(took < Duration::from_secs(20), "{took:?}");
            // すぐ止めたときは、まだ書いていないことがある
            if let Ok(p) = out.trim().parse::<i32>() {
                gone(p);
            }
        }
        // ふつうに終わっても、裏に残した子は止める
        let (e, out, _) = sh("bg", "sleep 60 & echo $!", 10_000, || true);
        assert_eq!(e, Ended::Exit(0));
        gone(out.trim().parse().unwrap());
    }

    fn gone(pid: i32) {
        let until = Instant::now() + Duration::from_secs(10);
        // 親のいない子は、回収されるまで残って見えることがあるので、少し待つ
        while unsafe { libc::kill(pid, 0) } == 0 && !zombie(pid) {
            assert!(Instant::now() < until, "{pid} が残っている");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 回収されていないだけか(試験の場によっては、親のいない子を回収するものがいない)
    fn zombie(pid: i32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .is_ok_and(|s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z')))
    }
}

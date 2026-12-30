//! 終わったセッションが裏に残したプロセスを、本体が止める

use crate::harness::*;
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

/// 試験の終わりに止める
struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Kill {
    fn alive(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }

    fn wait_gone(&mut self, what: &str) {
        let until = Instant::now() + Duration::from_secs(60);
        while self.alive() {
            assert!(Instant::now() < until, "{what} が止まらない");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

fn session(l: &Launcher, args: &[&str]) -> String {
    ok(&l.cli(&[&["start", "claude"], args].concat())).trim().to_string()
}

fn pty(l: &Launcher, id: &str) -> String {
    let rec = l.sessions().into_iter().find(|s| s["id"] == id).unwrap();
    rec["pty"].as_str().unwrap().to_string()
}

/// セッションの印を付けて、別のプロセスグループで裏に立てる。`stubborn` なら、SIGTERM を無視する
fn behind(l: &Launcher, id: &str, pty: &str, stubborn: bool) -> Kill {
    let mut c = garenne();
    c.args(["inbox", "--follow", "--session", "x-1"])
        .env("GARENNE_CORE_SOCK", l.core.sock())
        .env("GARENNE_DATA_DIR", l.core.data())
        .env("GARENNE_SESSION_ID", id)
        .env("GARENNE_PTY_SESSION", pty)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if stubborn {
        unsafe {
            c.pre_exec(|| {
                libc::signal(libc::SIGTERM, libc::SIG_IGN);
                Ok(())
            })
        };
    }
    Kill(c.spawn().unwrap())
}

fn kept(l: &Launcher) -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(l.core.data().join("leftovers.jsonl")).unwrap_or_default();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn stopping_a_session_stops_what_it_left_behind() {
    let l = Launcher::new();
    let (a, b) = (session(&l, &["hi"]), session(&l, &["hi"]));
    let (pa, pb) = (pty(&l, &a), pty(&l, &b));
    let mut left = [behind(&l, &a, &pa, false), behind(&l, &a, &pa, true)];
    // 動いているセッションのものと、印だけ受け継いだ、ほかのペインのもの
    let mut others = [behind(&l, &b, &pb, false), behind(&l, &a, "pty-other", false)];
    ok(&l.cli(&["stop", &a]));
    for p in &mut left {
        p.wait_gone("残したもの");
    }
    let until = Instant::now() + Duration::from_secs(60);
    while kept(&l).is_empty() {
        assert!(Instant::now() < until, "記録が残らない");
        std::thread::sleep(Duration::from_millis(30));
    }
    let k = &kept(&l)[0];
    assert_eq!(
        (k["session"].as_str(), k["count"].as_u64(), k["stuck"].as_u64()),
        (Some(&a[..]), Some(2), Some(0)),
        "{k}"
    );
    assert_eq!((k["forced"].as_u64(), &k["programs"]), (Some(1), &serde_json::json!(["garenne inbox"])), "{k}");
    assert!(others.iter_mut().all(Kill::alive));
}

#[test]
fn what_a_session_left_is_stopped_when_it_ends_by_itself() {
    let l = Launcher::with_env(&[("GARENNE_LEFTOVER_POLL_MS", "100")]);
    let id = session(&l, &["exit-soon"]);
    let mut left = behind(&l, &id, &pty(&l, &id), false);
    left.wait_gone("自分で終わったセッションの残したもの");
}

/// 会話の続きを別の ID で開いているあいだは、前のセッションが立てたものも止めない
#[test]
fn what_a_continued_conversation_may_use_is_kept() {
    let l = Launcher::with_env(&[("GARENNE_LEFTOVER_POLL_MS", "100")]);
    let (a, b) = (session(&l, &["hi"]), session(&l, &["hi"]));
    let mut left = behind(&l, &a, &pty(&l, &a), false);
    // 前のセッションが別の会話に移ったあとで、続きを開いても同じ
    for (id, conv) in [(&a, "conv-1"), (&a, "conv-2"), (&b, "conv-1"), (&b, "conv-3")] {
        ok(&l.cli_as(Some(id), &["conversation", conv]));
    }
    ok(&l.cli(&["stop", &a]));
    std::thread::sleep(Duration::from_secs(2));
    assert!(left.alive() && kept(&l).is_empty());
    ok(&l.cli(&["stop", &b]));
    left.wait_gone("続きも終わった会話の残したもの");
}

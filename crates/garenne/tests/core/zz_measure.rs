//! 試し(マージの前に消す):機械ごとの、操作1回の時間を出す

use crate::harness::*;
use std::io::Write;
use std::process::Command;
use std::time::{Duration, Instant};

fn say(s: &str) {
    // テストの出力としてためられないように、直に書く
    let _ = std::io::stderr().write_all(format!("\nMEASURE {s}\n").as_bytes());
}

fn time(name: &str, n: usize, mut f: impl FnMut(usize)) {
    let mut v: Vec<f64> = (0..n)
        .map(|i| {
            let t = Instant::now();
            f(i);
            t.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    v.sort_by(f64::total_cmp);
    say(&format!("{name}: 中央 {:.2} ms、上位1割 {:.2} ms、最大 {:.2} ms", v[n / 2], v[n * 9 / 10], v[n - 1]));
}

/// 子のプロセスで、50ms の待ちを測る(`zz_sleeps` から呼ぶ)
#[test]
#[ignore]
fn zz_child_sleeps() {
    time(&format!("子:{}", std::env::var("ZZ").unwrap()), 20, |_| std::thread::sleep(Duration::from_millis(50)));
}

fn child(name: &str, head: &[&str]) {
    let me = std::env::current_exe().unwrap();
    let all: Vec<&str> = head
        .iter()
        .copied()
        .chain([me.to_str().unwrap(), "--exact", "zz_measure::zz_child_sleeps", "--ignored"])
        .collect();
    let o = Command::new(all[0]).args(&all[1..]).env("ZZ", name).output().unwrap();
    let text = String::from_utf8_lossy(&o.stderr);
    say(text.lines().find(|l| l.contains("MEASURE")).unwrap_or("子が測れない").trim_start_matches("MEASURE "));
}

#[test]
fn zz_costs() {
    // ほかのテストと重なるところと、終わりのほうの空いたところの2度測る
    for round in ["混んでいるとき", "少しあと"] {
        say(&format!("== {round}"));
        let l = Launcher::new();
        let d = l.core.dir.clone();
        let run = |c: &mut Command| {
            c.output().unwrap();
        };
        time("sleep 1ms", 30, |_| std::thread::sleep(Duration::from_millis(1)));
        time("sleep 50ms", 20, |_| std::thread::sleep(Duration::from_millis(50)));
        child("何もしない", &[]);
        #[cfg(target_os = "macos")]
        {
            child("taskpolicy -l 0 -t 0", &["/usr/sbin/taskpolicy", "-l", "0", "-t", "0"]);
            child("taskpolicy -B", &["/usr/sbin/taskpolicy", "-B"]);
            say(&format!("優先度 {} 設定 {:?}", unsafe { libc::getpriority(libc::PRIO_DARWIN_PROCESS, 0) }, hurry()));
            time("自分に設定したあとの sleep 50ms", 20, |_| std::thread::sleep(Duration::from_millis(50)));
            child("自分に設定したあとの子", &[]);
            // 遅らせないと指定したタイマー(NOTE_CRITICAL)
            let strict = || {
                let kq = unsafe { libc::kqueue() };
                let mut e: libc::kevent = unsafe { std::mem::zeroed() };
                e.ident = 1;
                e.filter = libc::EVFILT_TIMER;
                e.flags = libc::EV_ADD | libc::EV_ONESHOT;
                e.fflags = 0x0000_0010; // NOTE_CRITICAL(単位はミリ秒)
                e.data = 50;
                let mut got: libc::kevent = unsafe { std::mem::zeroed() };
                assert_eq!(unsafe { libc::kevent(kq, &e, 1, &mut got, 1, std::ptr::null()) }, 1);
                unsafe { libc::close(kq) };
            };
            time("NOTE_CRITICAL 50ms", 20, |_| strict());
            let qos = std::thread::spawn(|| {
                let set =
                    unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
                say(&format!("QoS の設定 {set}"));
                time("USER_INTERACTIVE の sleep 50ms", 20, |_| std::thread::sleep(Duration::from_millis(50)));
            });
            qos.join().unwrap();
        }
        for spin in [1, 3] {
            let stop = std::sync::atomic::AtomicBool::new(false);
            std::thread::scope(|s| {
                for _ in 0..spin {
                    s.spawn(|| {
                        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                            std::hint::spin_loop();
                        }
                    });
                }
                let name = format!("休まないスレッドが {spin} つあるときの sleep 50ms");
                time(&name, 20, |_| std::thread::sleep(Duration::from_millis(50)));
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            });
        }
        // CPU が取り上げられているか:休まず時計を見て、あいた間を数える
        let (t, mut last, mut lost) = (Instant::now(), Instant::now(), Duration::ZERO);
        while t.elapsed() < Duration::from_secs(1) {
            let gap = last.elapsed();
            last = Instant::now();
            lost += if gap > Duration::from_millis(1) { gap } else { Duration::ZERO };
        }
        let mut load = [0.0f64; 3];
        unsafe { libc::getloadavg(load.as_mut_ptr(), 3) };
        say(&format!(
            "1秒のうち CPU を取り上げられた {:.0} ms、負荷 {:.1}、コア {}",
            lost.as_secs_f64() * 1000.0,
            load[0],
            std::thread::available_parallelism().unwrap()
        ));
        time("true の起動", 30, |_| run(&mut Command::new("true")));
        let script = |i: usize| {
            use std::os::unix::fs::PermissionsExt;
            let p = d.join(format!("new{i}"));
            std::fs::write(&p, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        time("書いたばかりのスクリプト", 15, |i| run(&mut Command::new(script(i))));
        time("同じスクリプトの2回目", 15, |i| run(&mut Command::new(d.join(format!("new{i}")))));
        time("garenne --version", 20, |_| run(garenne().arg("--version")));
        time("garenne asks(サーバーに聞く)", 20, |_| {
            ok(&l.cli(&["asks"]));
        });
        let repo = repo_with_origin(&std::fs::canonicalize(&d).unwrap());
        time("git rev-parse", 20, |_| {
            git_in(&repo, &["rev-parse", "HEAD"]);
        });
        time("git commit", 10, |_| {
            git_in(&repo, &["commit", "--quiet", "--allow-empty", "-m", "x"]);
        });
        let mut f = std::fs::File::create(d.join("sync")).unwrap();
        time("1行書いて sync_data(Rust)", 30, |_| {
            f.write_all(b"x\n").unwrap();
            f.sync_data().unwrap();
        });
        time("1行書いて fsync(2)", 30, |_| {
            use std::os::fd::AsRawFd;
            f.write_all(b"x\n").unwrap();
            assert_eq!(unsafe { libc::fsync(f.as_raw_fd()) }, 0);
        });
        time("garenne ticket add(1件書く)", 10, |i| {
            ok(&l.cli(&["ticket", "add", &format!("t{i}"), "--cwd", repo.to_str().unwrap()]));
        });
        time("サーバーの起動から答えるまで", 5, |_| {
            drop(start());
        });
        drop(l);
        std::thread::sleep(Duration::from_secs(45));
    }
}

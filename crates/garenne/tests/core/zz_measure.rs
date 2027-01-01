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
        std::thread::sleep(Duration::from_secs(60));
    }
}

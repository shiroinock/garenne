//! 本体の立ち上がりと入れ替え

use crate::harness::*;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::Command;

#[test]
fn other_data_dir_is_refused() {
    let c = start();
    let o = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .args(["notify", "--to", "lead", "x"])
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.dir.join("elsewhere"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("データの置き場"));
    assert!(inbox_json(&c, "lead").is_empty());
}

#[test]
fn screen_socket_of_other_data_dir_is_refused() {
    let c = start();
    // 画面が別の置き場の本体の口を受け取って、そのセッションを動かさないように
    let o = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .arg("screen-socket")
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.dir.join("elsewhere"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("データの置き場"), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(o.stdout.is_empty());
}

#[test]
fn version_mismatch_is_refused() {
    let c = start();
    let mut s = UnixStream::connect(c.sock()).unwrap();
    s.write_all(b"{\"v\":999,\"op\":\"inbox\"}\n").unwrap();
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).unwrap();
    assert!(line.contains("口の版が合わない"), "{line}");
}

#[test]
fn second_core_is_refused() {
    let c = start();
    // 同じデータの置き場で2つ目を立てると、待たずに断って終わる(並んで待ち続けない)
    let other = c.dir.join("other.sock");
    let out = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .arg("serve")
        .env("GARENNE_USAGE_POLL_MS", "0")
        .env("GARENNE_LOAD_POLL_MS", "0")
        .env("GARENNE_NAMES_POLL_MS", "0")
        .env("GARENNE_CORE_SOCK", &other)
        .env("GARENNE_DATA_DIR", c.data())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("もう動いている"));
    assert!(UnixStream::connect(&other).is_err());
    // 別のデータの置き場で、同じソケットに立てても、動いている本体のソケットを奪わない
    let out = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .arg("serve")
        .env("GARENNE_USAGE_POLL_MS", "0")
        .env("GARENNE_LOAD_POLL_MS", "0")
        .env("GARENNE_NAMES_POLL_MS", "0")
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.dir.join("data2"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    // 1つ目は動き続ける
    ok(&c.cli(None, &["notify", "--to", "lead", "x"]));
    assert_eq!(inbox_json(&c, "lead").len(), 1);
}

#[test]
fn core_is_started_with_the_current_garenne() {
    use std::os::unix::fs::PermissionsExt;
    // 古い版の CLI から呼ばれても、画面が決めた今の garenne(<データの置き場>/current-garenne に書いたもの)で本体を立てる
    let dir = std::env::temp_dir().join(format!("garenne-current-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    // umask に寄らないように、権限を決める
    for d in [&dir, &dir.join("data")] {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let current = dir.join("current");
    std::fs::write(
        &current,
        format!(
            "#!/bin/sh\n[ \"$1\" = serve ] && echo $$ > '{}'\nexec '{}' \"$@\"\n",
            dir.join("pid").display(),
            env!("CARGO_BIN_EXE_garenne")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mark = dir.join("data/current-garenne");
    std::fs::write(&mark, format!("999\n{}\n", current.display())).unwrap();
    std::fs::set_permissions(&mark, std::fs::Permissions::from_mode(0o600)).unwrap();
    let o = cli_at(&dir, Some("impl-a"), &["notify", "--to", "lead", "x"], None);
    let pid = std::fs::read_to_string(dir.join("pid")).ok();
    if let Some(p) = pid.as_deref().and_then(|p| p.trim().parse::<i32>().ok()) {
        unsafe { libc::kill(p, libc::SIGTERM) };
    } else if let Ok(o) = Command::new("lsof").arg("-t").arg(dir.join("core.sock")).output() {
        // 今の garenne で立たなかったときも、立った本体を残さない
        for p in String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.trim().parse::<i32>().ok()) {
            unsafe { libc::kill(p, libc::SIGTERM) };
        }
    }
    ok(&o);
    assert!(pid.is_some(), "今の garenne で本体が立っていない");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_core_is_restarted_with_the_current_garenne() {
    use std::os::unix::fs::PermissionsExt;
    // 前の版の garenne で動いている本体は、画面が立ち上げで呼ぶ restart-stale-core で、今の garenne に入れ替わる
    let dir = std::env::temp_dir().join(format!("garenne-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    for d in [&dir, &dir.join("data")] {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    // 今の garenne は、Nix の包みと同じ形にする(中身は本物の写しの .garenne-wrapped、包みはそれを呼ぶ台本)
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
    let inner = bin.join(".garenne-wrapped");
    std::fs::copy(env!("CARGO_BIN_EXE_garenne"), &inner).unwrap();
    let outer = bin.join("garenne");
    std::fs::write(
        &outer,
        format!(
            "#!/bin/sh\n[ \"$1\" = serve ] && echo $$ > '{}'\nexec '{}' \"$@\"\n",
            dir.join("pid").display(),
            inner.display()
        ),
    )
    .unwrap();
    for f in [&inner, &outer] {
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // 画面と同じく、今の garenne(包み)で呼ぶ
    let cli = |args: &[&str]| {
        Command::new(&outer)
            .args(args)
            .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
            .env("GARENNE_DATA_DIR", dir.join("data"))
            .env_remove("GARENNE_SESSION_ID")
            // 立て直した本体に、本物の CLI で使用量を聞かせない(本体を止めても、聞いている子が残る)
            .env("GARENNE_USAGE_POLL_MS", "0")
            .env("GARENNE_NAMES_POLL_MS", "0")
            .output()
            .unwrap()
    };
    // 今の garenne が決まっていなければ、何もしない
    let mut old = spawn_core(&dir);
    wait_sock(&dir.join("core.sock"));
    let o = cli(&["restart-stale-core"]);
    assert!(o.status.success() && o.stdout.is_empty(), "{o:?}");
    assert!(old.try_wait().unwrap().is_none(), "決まっていないのに止めた");
    // 今の garenne が決まっていて、本体がそれと違えば、止めて立て直す
    // 前の版の本体が立てたセッションの PATH の garenne
    std::fs::create_dir_all(dir.join("data/bin")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_garenne"), dir.join("data/bin/garenne")).unwrap();
    let mark = dir.join("data/current-garenne");
    std::fs::write(&mark, format!("{}\n{}\n", 999, inner.display())).unwrap();
    std::fs::set_permissions(&mark, std::fs::Permissions::from_mode(0o600)).unwrap();
    let o = cli(&["restart-stale-core"]);
    let pid = std::fs::read_to_string(dir.join("pid")).ok().and_then(|p| p.trim().parse::<i32>().ok());
    // SIGTERM を受けて、頼みが済むのを待ってから、ふつうに終わる
    let stopped = old.try_wait().unwrap().map(|s| s.success());
    let relinked = std::fs::canonicalize(dir.join("data/bin/garenne")).ok();
    let want = inner.canonicalize().ok();
    let _ = old.kill();
    let _ = old.wait();
    // 2回目は、今の garenne で動いているので何もしない
    let again = cli(&["restart-stale-core"]);
    if let Some(p) = pid {
        unsafe { libc::kill(p, libc::SIGTERM) };
    }
    // 落ちたときに、立て直した本体の側で何があったかも出す
    let log = std::fs::read_to_string(dir.join("core.sock.log")).unwrap_or_default();
    let log = log.lines().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n");
    let _ = std::fs::remove_dir_all(&dir);
    let log = format!("本体の記録の終わり:\n{log}");
    assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("立て直した"), "{o:?}\n{log}");
    assert_eq!(stopped, Some(true), "前の本体がふつうに終わっていない\n{log}");
    assert_eq!(relinked, want, "セッションの garenne が付け替わっていない\n{log}");
    assert!(pid.is_some(), "今の garenne で本体が立っていない\n{log}");
    assert!(again.status.success() && again.stdout.is_empty(), "{again:?}\n{log}");
}

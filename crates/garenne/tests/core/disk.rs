//! ディスクの空きが足りないときの片付け

use crate::harness::*;
use crate::queue::{queue_run, wait_queue};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// 空きが足りなければ、仕事の終わった枠の、組み立てたものだけを消す。使っている枠と、記録に無い枠には触らない
#[test]
fn a_low_disk_empties_only_idle_slots() {
    let l = Launcher::with_env(&[("GARENNE_DISK_POLL_MS", "200")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    git_in(&repo, &["config", "maintenance.auto", "false"]);
    let new = |title: &str| ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), title])).trim().to_string();
    let (done, going) = (new("終わる仕事"), new("続く仕事"));
    let slot = |id: &str| PathBuf::from(task_json(&l, id)["worktree"].as_str().unwrap());
    let (done_slot, going_slot) = (slot(&done), slot(&going));
    ok(&l.cli(&["task", "done", &done]));
    ok(&l.cli(&["task", "clean", &done]));
    let mine = going_slot.with_file_name("slot-9");
    let built = |s: &Path| {
        std::fs::create_dir_all(s.join("target/debug")).unwrap();
        std::fs::write(s.join("target/CACHEDIR.TAG"), "x").unwrap();
        std::fs::write(s.join("memo.txt"), "x").unwrap();
        std::fs::write(s.join(".gitignore"), "target\n").unwrap();
    };
    [&done_slot, &going_slot, &mine].into_iter().for_each(|s| built(s));
    std::fs::create_dir_all(dir.join("config/garenne")).unwrap();
    std::fs::write(dir.join("config/garenne/disk.toml"), "free_gb = 1000000\n").unwrap();

    let until = Instant::now() + Duration::from_secs(60);
    let log = l.core.data().join("tight.jsonl");
    let low = || std::fs::read_to_string(&log).unwrap_or_default().contains("\"level\":\"low\"");
    while done_slot.join("target").exists() || !low() {
        let said = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
        assert!(Instant::now() < until, "片付かない: {said}");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(done_slot.join("memo.txt").exists(), "組み立てたもののほかは残す");
    assert!(going_slot.join("target/CACHEDIR.TAG").exists() && mine.join("target/CACHEDIR.TAG").exists());
    // もう一度組み立てられて、また空にしたら、数に出る
    built(&done_slot);
    let back = || std::fs::read_to_string(&log).unwrap_or_default().contains("\"back\":1");
    while done_slot.join("target").exists() || !back() {
        assert!(Instant::now() < until, "{}", std::fs::read_to_string(&log).unwrap());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 空きが足りないあいだは、重いものを新しく始めず、わけを出す。動いているものは止めず、軽いものは始める。空けば始める
#[test]
fn a_low_disk_holds_only_new_heavy_work() {
    let l = Launcher::with_env(&[("GARENNE_DISK_POLL_MS", "200")]);
    let config = l.core.dir.join("config/garenne");
    std::fs::create_dir_all(&config).unwrap();
    let line = |gb: u64| std::fs::write(config.join("disk.toml"), format!("free_gb = {gb}\n")).unwrap();
    line(0);
    let mut going = queue_run(&l, None, &["--", "sleep", "601"]);
    wait_queue(&l, &["sleep 601"], &[]);
    line(1_000_000);
    let held = queue_run(&l, None, &["--", "echo", "held"]);
    wait_queue(&l, &["sleep 601"], &["echo held"]);
    let light = queue_run(&l, None, &["--weight", "light", "--", "echo", "light"]).wait_with_output().unwrap();
    assert_eq!(light.stdout, b"light\n");
    going.kill().unwrap();
    going.wait().unwrap();
    // 重い枠が空いても、始めない
    let q = wait_queue(&l, &[], &["echo held"]);
    assert!(q["warning"].as_str().unwrap().contains("ディスクの空きが足りない"), "{q}");
    assert!(q["waiting"][0]["eta_ms"].is_null(), "{q}");
    std::thread::sleep(Duration::from_secs(6));
    wait_queue(&l, &[], &["echo held"]);
    line(0);
    let o = held.wait_with_output().unwrap();
    assert_eq!(o.stdout, b"held\n");
    assert!(String::from_utf8_lossy(&o.stderr).contains("空けば始める"), "{o:?}");
    // 待たせた回数とわけが残る。枠の空きを待っていただけのあいだは、数えない
    let log = std::fs::read_to_string(l.core.data().join("disk-wait.jsonl")).unwrap();
    let lines: Vec<serde_json::Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert!(lines[0]["cmd"] == "echo held" && lines[0]["why"].as_str().unwrap().contains("空きが足りない"), "{log}");
    assert!(lines[1]["end"] == "started" && lines[1]["held_ms"].as_u64().unwrap() >= 5_000, "{log}");
}

/// 軽いものが、中から頼んだ重いものを待っているだけなら、ほかの軽いものは始まる
#[test]
fn light_work_goes_on_while_nested_heavy_work_is_held() {
    let l = Launcher::with_env(&[("GARENNE_DISK_POLL_MS", "200")]);
    let config = l.core.dir.join("config/garenne");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("queue.toml"), "light = 1\n").unwrap();
    std::fs::write(config.join("disk.toml"), "free_gb = 1000000\n").unwrap();
    let inner = format!("{} queue run -- echo inner; echo after", env!("CARGO_BIN_EXE_garenne"));
    let outer = queue_run(&l, None, &["--weight", "light", "--", "sh", "-c", &inner]);
    let until = Instant::now() + Duration::from_secs(20);
    while serde_json::from_str::<serde_json::Value>(&ok(&l.cli(&["queue", "--json"]))).unwrap()["waiting"]
        == serde_json::json!([])
    {
        assert!(Instant::now() < until, "{}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let light = queue_run(&l, None, &["--weight", "light", "--", "echo", "light"]).wait_with_output().unwrap();
    assert_eq!(light.stdout, b"light\n");
    std::fs::write(config.join("disk.toml"), "free_gb = 0\n").unwrap();
    assert_eq!(outer.wait_with_output().unwrap().stdout, b"inner\nafter\n");
}

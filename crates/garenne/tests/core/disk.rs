//! ディスクの空きが足りないときの片付け

use crate::harness::*;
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

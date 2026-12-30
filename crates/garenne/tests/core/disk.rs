//! ディスクの空きが足りないときの片付け

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// 仕事を `n` 個立てる(枠と、仕事の ID)
fn tasks(l: &Launcher, n: usize) -> Vec<(PathBuf, String)> {
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    git_in(&repo, &["config", "maintenance.auto", "false"]);
    let new = |i: usize| {
        ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), &format!("仕事{i}")])).trim().to_string()
    };
    let slot = |id: String| (PathBuf::from(task_json(l, &id)["worktree"].as_str().unwrap()), id);
    (0..n).map(new).map(slot).collect()
}

fn finish(l: &Launcher, id: &str) {
    ok(&l.cli(&["task", "done", id]));
    ok(&l.cli(&["task", "clean", id]));
}

/// 枠に、組み立てたものを置く
fn built(slot: &Path) {
    std::fs::create_dir_all(slot.join("target/debug/deps")).unwrap();
    std::fs::write(slot.join("target/CACHEDIR.TAG"), "x").unwrap();
    std::fs::write(slot.join(".gitignore"), "target\n").unwrap();
}

/// 空きの線。大きくすれば、いつも足りない
fn free_line(l: &Launcher, gb: u64) {
    let config = l.core.dir.join("config/garenne");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("disk.toml"), format!("free_gb = {gb}\n")).unwrap();
}

fn wait_until(l: &Launcher, what: &str, done: impl Fn() -> bool) {
    let until = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < until, "{what}: {}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 段の終わりに、組み立てたものを動かしているものがあれば、これから動かすかもしれない古い世代を消さない(cargo は、試験を流す
/// あいだは鍵を放している)。終われば、次の段の終わりに消す
#[test]
fn the_end_of_a_step_keeps_what_a_running_test_may_still_start() {
    let l = Launcher::with_env(&[("GARENNE_DISK_POLL_MS", "3600000")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    std::fs::create_dir_all(dir.join("config/garenne/workflows")).unwrap();
    std::fs::write(
        dir.join("config/garenne/workflows/mini.toml"),
        "description = \"試し\"\n[[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
         [[step]]\nid = \"test\"\nkind = \"script\"\nrun = [\"false\"]\non_fail = \"impl\"\nmax_failures = 5\n",
    )
    .unwrap();
    let (slot, id) = tasks(&l, 1).remove(0);
    built(&slot);
    git_in(&slot, &["add", "."]);
    git_in(&slot, &["commit", "--quiet", "-m", "無視するもの"]);
    let unit = |n: u64, hours: u64| {
        let at = SystemTime::now() - Duration::from_secs(hours * 3600);
        let f = format!("target/debug/.fingerprint/a-{n:016x}");
        std::fs::create_dir_all(slot.join(&f)).unwrap();
        let deps = |x: &str| format!("target/debug/deps/{x}");
        for (p, text) in [
            (format!("{f}/lib-a"), "h"),
            (format!("{f}/lib-a.json"), "{}"),
            (format!("{f}/dep-lib-a"), ""),
            (format!("{f}/invoked.timestamp"), ""),
            (deps(&format!("a-{n:016x}.d")), "/x/a: src/lib.rs\n"),
            (deps(&format!("liba-{n:016x}.rlib")), "x"),
        ] {
            std::fs::write(slot.join(&p), text).unwrap();
            std::fs::File::options().write(true).open(slot.join(&p)).unwrap().set_modified(at).unwrap();
        }
    };
    std::fs::write(slot.join("target/debug/.cargo-lock"), "").unwrap();
    unit(1, 10);
    unit(2, 2);
    let old = slot.join("target/debug/deps/liba-0000000000000001.rlib");
    free_line(&l, 1_000_000);
    let mut test = std::process::Command::new("sh")
        .args(["-c", "sleep 600; :", slot.join("target/debug/deps/a-test").to_str().unwrap()])
        .spawn()
        .unwrap();

    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    let at = |n: u64| crate::flows::wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"] == n);
    at(1);
    ok(&l.cli(&["task", "flow", "done", "1", "--task", &id]));
    at(3);
    let kept = old.exists();
    test.kill().unwrap();
    test.wait().unwrap();
    assert!(kept, "動かしているあいだに、古い世代を消した");
    ok(&l.cli(&["task", "flow", "done", "3", "--task", &id]));
    at(5);
    assert!(!old.exists() && slot.join("target/debug/deps/liba-0000000000000002.rlib").exists());
}

/// 片付けても空きが足りなければ、使っていない枠の `target` を、消さずに、窓口へ1度だけ知らせる
#[test]
fn a_low_disk_tells_the_desk_once_and_empties_nothing() {
    let l = Launcher::with_env(&[("GARENNE_DISK_POLL_MS", "200")]);
    let all = tasks(&l, 2);
    let [(open, _), (idle, id)] = &all[..] else { panic!() };
    finish(&l, id);
    all.iter().for_each(|(slot, _)| built(slot));
    std::fs::write(idle.join("target/notes.md"), "人が置いたもの").unwrap();
    let desk = ok(&l.cli(&["start", "claude"])).trim().to_string();
    ok(&l.cli(&["role", &desk, "desk"]));
    free_line(&l, 1_000_000);
    let log = l.core.data().join("tight.jsonl");
    let lines = || std::fs::read_to_string(&log).unwrap_or_default().lines().count();
    let inbox = || ok(&l.cli(&["inbox", "--peek", "--session", &desk]));
    wait_until(&l, "知らせが来ない", || inbox().contains("ディスクの空きが足りない"));
    let seen = lines();
    wait_until(&l, "次の回が来ない", || lines() > seen + 1);
    let text = inbox();
    assert_eq!(text.matches("ディスクの空きが足りない").count(), 1, "{text}");
    let path = |p: &Path| p.join("target").display().to_string();
    assert!(text.contains(&path(idle)) && !text.contains(&path(open)), "{text}");
    assert!(idle.join("target/notes.md").exists() && open.join("target/CACHEDIR.TAG").exists());
}

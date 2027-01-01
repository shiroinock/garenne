//! ディスクの空きが足りないときの片付け

use crate::harness::*;
use crate::queue::{queue_run, wait_queue};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// 立てたもの。手を放すと、止めて回収する(途中で試験が落ちても残らない)
struct Kid(std::process::Child);

impl Drop for Kid {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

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

/// cargo が作ったのと同じ形の、部品 `a` の世代 `n`
fn unit(slot: &Path, n: u64, hours: u64) {
    let at = SystemTime::now() - Duration::from_secs(hours * 3600);
    let f = format!("target/debug/.fingerprint/a-{n:016x}");
    std::fs::create_dir_all(slot.join(&f)).unwrap();
    let deps = |x: &str| format!("target/debug/deps/{x}");
    for (p, text) in [
        (format!("{f}/lib-a"), "h"),
        (format!("{f}/lib-a.json"), "{}"),
        (format!("{f}/dep-lib-a"), ""),
        (format!("{f}/invoked.timestamp"), ""),
        (deps(&format!("a-{n:016x}.d")), &*format!("/x/liba-{n:016x}.rlib: src/lib.rs\n")),
        (deps(&format!("liba-{n:016x}.rlib")), "x"),
    ] {
        std::fs::write(slot.join(&p), text).unwrap();
        std::fs::File::options().write(true).open(slot.join(&p)).unwrap().set_modified(at).unwrap();
    }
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
    // 設定を書き間違えたら、待たせずに、そのことを出す
    std::fs::write(config.join("disk.toml"), "free_gb = \"10\"\n").unwrap();
    let o = held.wait_with_output().unwrap();
    let q: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["queue", "--json"]))).unwrap();
    assert!(q["warning"].as_str().unwrap().contains("ディスクの線が分からない"), "{q}");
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

/// 段の終わりに、組み立てたものを動かしているものがあれば、これから動かすかもしれない古い世代を消さない(cargo は、試験を流す
/// あいだは鍵を放している)。終われば、次の段の終わりに消す
#[test]
fn the_end_of_a_step_keeps_what_a_running_test_may_still_start() {
    let l = Launcher::with_env(&[("GARENNE_DISK_POLL_MS", "3600000")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    std::fs::create_dir_all(dir.join("config/garenne/workflows")).unwrap();
    // 段は、空きが足りているうちに始まり、流しているあいだに足りなくなる
    let flow = "description = \"試し\"\n[[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
         [[step]]\nid = \"test\"\nkind = \"script\"\nrun = [\"sh\", \"-c\", \"echo free_gb = 1000000 > $LINE; false\"]\non_fail = \"impl\"\nmax_failures = 5\n";
    let line = dir.join("config/garenne/disk.toml");
    std::fs::write(dir.join("config/garenne/workflows/mini.toml"), flow.replace("$LINE", line.to_str().unwrap()))
        .unwrap();
    let (slot, id) = tasks(&l, 1).remove(0);
    built(&slot);
    git_in(&slot, &["add", "."]);
    git_in(&slot, &["commit", "--quiet", "-m", "無視するもの"]);
    let unit = |n, hours| unit(&slot, n, hours);
    std::fs::write(slot.join("target/debug/.cargo-lock"), "").unwrap();
    unit(1, 10);
    unit(2, 2);
    let old = slot.join("target/debug/deps/liba-0000000000000001.rlib");
    free_line(&l, 0);
    let bin = slot.join("target/debug/deps/a-test");
    // シェルの中で sleep を起動すると、シェルだけが止まり、sleep が残る。macOS の nix は、残ったものが出力を閉じるまで
    // ビルドを終えない(10 分待つ)ので、シェルだけで待つ
    let test = Kid(std::process::Command::new("sh")
        .args(["-c", "read _; :", bin.to_str().unwrap()])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap());

    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    let at = |n: u64| crate::flows::wait_flow(&l, &id, |f| f["at"] == "impl" && f["status"]["run"] == n);
    at(1);
    ok(&l.cli(&["task", "flow", "done", "1", "--task", &id]));
    at(3);
    // 空きが足りなければ、段や列とは別に、裏でも片付ける。それが済んでも残っているかを見る(済む前に止めると、遅れて動いた片付けが、
    // もう使われていないとみて消す)
    let tight = l.core.data().join("tight.jsonl");
    wait_until(&l, "段のあとの片付けが済まない", || {
        std::fs::read_to_string(&tight).is_ok_and(|t| t.ends_with('\n'))
    });
    let kept = old.exists();
    drop(test);
    assert!(kept, "動かしているあいだに、古い世代を消した");
    ok(&l.cli(&["task", "flow", "done", "3", "--task", &id]));
    // 足りないあいだは、次の段も始まらずに待つ。空けば始まる
    let waiting = || {
        let q: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["queue", "--json"]))).unwrap();
        q["waiting"].as_array().unwrap().iter().any(|j| j["disk"] == true)
    };
    wait_until(&l, "段が待っていない", waiting);
    std::thread::sleep(Duration::from_secs(6));
    assert!(waiting() && old.exists());
    free_line(&l, 0);
    at(5);
    assert!(!old.exists() && slot.join("target/debug/deps/liba-0000000000000002.rlib").exists());
}

/// 片付けても空きが足りなければ、使っていない枠の `target` を、消さずに、窓口へ1度だけ知らせる。使っているかもしれない枠は挙げない
#[test]
fn a_low_disk_tells_the_desk_once_and_empties_nothing() {
    let l = Launcher::with_env(&[("GARENNE_DISK_POLL_MS", "200")]);
    let all = tasks(&l, 4);
    let slot = |i: usize| all[i].0.as_path();
    let (open, idle, busy, edited) = (slot(0), slot(1), slot(2), slot(3));
    // 無視するものを、枠の外に書く(枠の中に書くと、commit していない変更になる)
    let common = PathBuf::from(git_in(open, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).trim());
    std::fs::create_dir_all(common.join("info")).unwrap();
    std::fs::write(common.join("info/exclude"), "target\n").unwrap();
    all[1..].iter().for_each(|(_, id)| finish(&l, id));
    for (slot, _) in &all {
        std::fs::create_dir_all(slot.join("target/debug")).unwrap();
        std::fs::write(slot.join("target/notes.md"), "人が置いたもの").unwrap();
    }
    let _busy = Kid(std::process::Command::new("sleep").arg("600").current_dir(busy).spawn().unwrap());
    std::fs::write(edited.join("left.txt"), "x").unwrap();
    // clean は、リードに終わりの合図を送ったら返るので、いなくなるまで待つ
    let idle_now = || {
        let r: serde_json::Value = crate::doctor::look(&l);
        r["slots"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| Path::new(s["path"].as_str().unwrap()) == idle && s["blocked"].is_null())
    };
    wait_until(&l, "枠が空かない", idle_now);
    let desk = ok(&l.cli(&["start", "claude"])).trim().to_string();
    ok(&l.cli(&["role", &desk, "desk"]));
    free_line(&l, 1_000_000);
    let log = l.core.data().join("tight.jsonl");
    let lines = || std::fs::read_to_string(&log).unwrap_or_default().lines().count();
    let inbox = || ok(&l.cli(&["inbox", "--peek", "--session", &desk]));
    wait_until(&l, "通知が来ない", || inbox().contains("ディスクの空きが足りない"));
    let seen = lines();
    wait_until(&l, "次の回が来ない", || lines() > seen + 1);
    let text = inbox();
    assert_eq!(text.matches("ディスクの空きが足りない").count(), 1, "{text}");
    let told = |p: &Path| text.contains(&p.join("target").display().to_string());
    assert!(told(idle), "{text}");
    assert_eq!([open, busy, edited].map(told), [false; 3], "使っている枠を、使っていないと知らせた: {text}");
    assert!(all.iter().all(|(s, _)| s.join("target/notes.md").exists()));
}

/// 終わった仕事の枠だった場所に、人が別のプロジェクトを置いていたら、そこは片付けない
#[test]
fn a_project_a_person_put_in_an_old_slot_is_kept() {
    let l = Launcher::with_env(&[("GARENNE_DISK_POLL_MS", "200")]);
    let all = tasks(&l, 2);
    let (mine, slot) = (&all[0].0, &all[1].0);
    all.iter().for_each(|(_, id)| finish(&l, id));
    let away = mine.with_file_name("moved");
    wait_until(&l, "枠が動かせない", || std::fs::rename(mine, &away).is_ok());
    std::fs::create_dir(mine).unwrap();
    git_in(mine, &["init", "--quiet"]);
    for s in [mine, slot] {
        built(s);
        std::fs::write(s.join("target/debug/.cargo-lock"), "").unwrap();
        unit(s, 1, 10);
        unit(s, 2, 2);
    }
    free_line(&l, 1_000_000);
    let old = |s: &Path| s.join("target/debug/deps/liba-0000000000000001.rlib").exists();
    wait_until(&l, "片付かない", || !old(slot));
    let log = l.core.data().join("tight.jsonl");
    let lines = || std::fs::read_to_string(&log).unwrap_or_default().lines().count();
    let seen = lines();
    wait_until(&l, "次の回が来ない", || lines() > seen + 1);
    assert!(old(mine), "人のプロジェクトの組み立てたものを消した");
}

//! 記録の点検

use crate::harness::*;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

/// 点検を流す。枠の置き場は、試験のものを指す
fn doctor(l: &Launcher, args: &[&str]) -> String {
    let dir = &l.core.dir;
    let o = garenne()
        .arg("doctor")
        .args(args)
        .env_remove("GARENNE_SESSION_ID")
        .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .env("GARENNE_PTY_SOCK", dir.join("pty.sock"))
        .env("GARENNE_WORKTREES", dir.join("wt"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .output()
        .unwrap();
    ok(&o)
}

pub fn look(l: &Launcher) -> serde_json::Value {
    serde_json::from_str(&doctor(l, &["--json"])).unwrap()
}

/// 試験の終わりに止める
struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// ほかの置き場の本体を、仕事 `task` の中から立てる
fn elsewhere(dir: &Path, task: &str) -> Kill {
    std::fs::create_dir_all(dir).unwrap();
    let c = garenne()
        .arg("serve")
        .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .env("GARENNE_TASK_ID", task)
        .env("GARENNE_USAGE_POLL_MS", "0")
        .env("GARENNE_LOAD_POLL_MS", "0")
        .env("GARENNE_NAMES_POLL_MS", "0")
        .env("GARENNE_CLOUD_POLL_MS", "0")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_sock(&dir.join("core.sock"));
    Kill(c)
}

/// `pid` の入っている組(この Mac で動いているほかのものも出るので、試験のものだけを見る)
fn group(r: &serde_json::Value, pid: u32) -> Option<serde_json::Value> {
    r["left"].as_array().unwrap().iter().find(|g| g["pids"].as_array().unwrap().iter().any(|p| p == pid)).cloned()
}

fn append(path: &Path, text: &str) {
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
}

#[test]
fn the_doctor_finds_broken_records_leftover_processes_and_idle_slots() {
    let mut l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    // commit のあとに git が裏で立てる手入れ(git maintenance)が枠の中に残ると、点検は、それを中で動いているものとして出す
    git_in(&repo, &["config", "maintenance.auto", "false"]);
    let new = |title: &str| ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), title])).trim().to_string();
    let (done, going) = (new("終わる仕事"), new("続く仕事"));
    let lead = task_json(&l, &done)["lead"].as_str().unwrap().to_string();
    let slot = |id: &str| task_json(&l, id)["worktree"].as_str().unwrap().to_string();
    let (done_slot, going_slot) = (slot(&done), slot(&going));

    // 動いている本体・持ち手・セッションと、使っている枠は出さない。ほかの置き場の本体は、試しの途中かもしれないとする
    let other = elsewhere(&dir.join("other"), &done);
    let mut child = garenne();
    child.args(["inbox", "--follow", "--session", &lead]).env("GARENNE_SESSION_ID", &lead);
    child.env("GARENNE_CORE_SOCK", dir.join("core.sock")).env("GARENNE_DATA_DIR", l.core.data());
    let child = Kill(child.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
    let r = look(&l);
    for what in ["broken", "slots", "unknown"] {
        assert_eq!(r[what], serde_json::json!([]), "{r}");
    }
    assert_eq!(group(&r, other.0.id()).unwrap()["kind"], "elsewhere", "{r}");
    let holder = std::fs::read_to_string(dir.join("pty.pid")).unwrap().trim().parse().unwrap();
    for pid in [l.core.child.id(), holder, child.0.id()] {
        assert!(group(&r, pid).is_none(), "{pid} {r}");
    }

    // 仕事が終わると、そのセッションが残した子と、試しに立てた本体を、残りものとして出す
    ok(&l.cli(&["task", "done", &done]));
    ok(&l.cli(&["task", "clean", &done]));
    // clean は、リードに終わりの合図を送ったら返る。終わりきるまでは枠の中で動いているので、いなくなるまで待つ
    let until = Instant::now() + Duration::from_secs(60);
    let r = loop {
        let r = look(&l);
        if r["slots"][0]["blocked"] != "中で動いているものがある" {
            break r;
        }
        assert!(Instant::now() < until, "枠の中のものが終わらない: {r}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let g = group(&r, other.0.id()).unwrap();
    assert_eq!((g["kind"].as_str(), g["task"].as_str()), (Some("finished"), Some("終わる仕事")), "{r}");
    let g = group(&r, child.0.id()).unwrap();
    assert_eq!((g["kind"].as_str(), g["task"].as_str()), (Some("ended"), Some("終わる仕事")), "{r}");
    // 空いた枠は出し、使っている枠は出さない
    let slots = r["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 1, "{r}");
    assert_eq!(slots[0]["path"], done_slot, "{r}");
    assert!(slots[0]["blocked"].is_null() && slots[0]["bytes"].as_u64() > Some(0), "{r}");
    let text = doctor(&l, &[]);
    assert!(text.contains(&format!("worktree remove {done_slot}")) && !text.contains(&going_slot), "{text}");
    // セッションの ID は、人に見せない
    assert!(!text.contains(&lead), "{text}");
    // 使っているかもしれない枠には、わけを添えて、消すコマンドを出さない
    let slot = Path::new(&done_slot);
    let blocked = |why: &str| {
        let r = look(&l);
        assert!(r["slots"][0]["blocked"].as_str().unwrap_or("").contains(why), "{why}: {r}");
        assert!(!doctor(&l, &[]).contains("worktree remove"));
    };
    std::fs::write(slot.join("left.txt"), "x").unwrap();
    blocked("変更が 1 件");
    git_in(slot, &["add", "."]);
    git_in(slot, &["commit", "--quiet", "-m", "どこにも無い"]);
    blocked("どのブランチにも無い commit が 1 件");
    git_in(slot, &["switch", "--quiet", "-c", "by-hand"]);
    blocked("ブランチ by-hand");
    git_in(slot, &["switch", "--quiet", "--detach", "origin/main"]);
    let inside = Kill(
        garenne()
            .args(["inbox", "--follow", "--session", "x-9"])
            .current_dir(slot)
            .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
            .env("GARENNE_DATA_DIR", l.core.data())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    blocked("中で動いている");
    drop(inside);
    assert!(look(&l)["slots"][0]["blocked"].is_null());
    // ほかの置き場から見ると、記録に無い枠なので、空いているとは言わない。その置き場に、フォルダも作らない
    let away = dir.join("away");
    let o = garenne()
        .arg("doctor")
        .envs([
            ("GARENNE_DATA_DIR", &away),
            ("GARENNE_WORKTREES", &dir.join("wt")),
            ("XDG_CONFIG_HOME", &dir.join("config")),
        ])
        .output()
        .unwrap();
    let text = ok(&o);
    assert!(text.contains(&going_slot) && !text.contains("worktree remove") && !away.exists(), "{text}");

    // つなぐソケットが消えたもの(仕事が分からなくても、残りものと言える)
    let lost = elsewhere(&dir.join("lost"), "t-unknown");
    std::fs::remove_file(dir.join("lost/core.sock")).unwrap();
    assert_eq!(group(&look(&l), lost.0.id()).unwrap()["kind"], "unreachable");

    // 本体が動いていなくても見られる。壊れた行を出し、記録は書き換えない
    l.crash();
    let data = l.core.data();
    let sessions = data.join("sessions.jsonl");
    let lines = std::fs::read_to_string(&sessions).unwrap().lines().count();
    append(&sessions, "{\"v\":1,\"t\":\"mystery\"}\n{\"v\":9}\nこわれた\n{\"v\":1,\"t\":\"sto");
    std::fs::write(data.join("inbox/x-1.jsonl"), "{\"v\":1,\"t\":\"held\",\"held\":true}\nこわれた\n").unwrap();
    let before = std::fs::read(&sessions).unwrap();
    let r = look(&l);
    let of = |r: &serde_json::Value, end: &str| -> Vec<(Option<u64>, bool, String)> {
        let all = r["broken"].as_array().unwrap().iter().filter(|b| b["file"].as_str().unwrap().ends_with(end));
        all.map(|b| (b["line"].as_u64(), b["whole"] == true, b["why"].as_str().unwrap().into())).collect()
    };
    let got = of(&r, "sessions.jsonl");
    for (i, why) in ["知らない形", "版が違う(9)", "JSON として読めない", "途中で切れている"].iter().enumerate()
    {
        assert_eq!(got[i].0, Some((lines + 1 + i) as u64), "{r}");
        assert!(got[i].2.contains(why) && !got[i].1, "{r}");
    }
    let inbox = of(&r, "x-1.jsonl");
    assert!(inbox.len() == 1 && inbox[0].1 && inbox[0].2.contains("2 行目"), "{r}");
    assert_eq!(std::fs::read(&sessions).unwrap(), before);

    // 段の出力の、無いものと中身の合わないもの
    let blob = format!("sha256:{}", "0".repeat(64));
    let events = data.join("tasks").join(&going).join("events.jsonl");
    append(&events, &format!("{{\"v\":1,\"at_ms\":1,\"t\":\"later\",\"output\":\"{blob}\"}}\n"));
    let r = look(&l);
    assert_eq!(of(&r, &"0".repeat(62)).len(), 1, "{r}");
    // 読めない行がタスクの記録にあるときは、枠が空いていると言わない
    assert_eq!((r["slots"].as_array().unwrap().len(), r["unknown"].as_array().unwrap().len()), (0, 1), "{r}");

    // 点検した回ごとに、時刻と見つけた数が残る
    let log = std::fs::read_to_string(data.join("doctor.jsonl")).unwrap();
    let last: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert!(
        last["at_ms"].as_u64() > Some(0)
            && last["broken"].as_u64() == Some(r["broken"].as_array().unwrap().len() as u64)
    );
    assert!(log.lines().count() > 10);

    // 本体が開けないもの(リンク)は、中身が正しくても、使えないと言う
    let tickets = data.join("tickets.jsonl");
    std::os::unix::fs::symlink("elsewhere.jsonl", &tickets).unwrap();
    std::fs::write(data.join("elsewhere.jsonl"), "").unwrap();
    assert!(of(&look(&l), "/tickets.jsonl")[0].1);
}

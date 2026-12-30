//! 重い処理の列

use crate::harness::*;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

pub fn queue_run(l: &Launcher, from: Option<&str>, args: &[&str]) -> Child {
    queue_command(l, from, args).spawn().unwrap()
}

pub fn queue_command(l: &Launcher, from: Option<&str>, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_garenne"));
    c.args(["queue", "run"]).args(args).current_dir(&l.core.dir);
    c.env("GARENNE_CORE_SOCK", l.core.sock()).env("GARENNE_DATA_DIR", l.core.data());
    c.env_remove("GARENNE_SESSION_ID").env_remove("GARENNE_TASK_ID");
    c.envs(from.map(|f| ("GARENNE_SESSION_ID", f)));
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

/// 動いているもの・待っているもののコマンドが、この並びになるまで待つ
pub fn wait_queue(l: &Launcher, running: &[&str], waiting: &[&str]) -> serde_json::Value {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let q: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["queue", "--json"]))).unwrap();
        let of = |k: &str| -> Vec<String> {
            q[k].as_array().unwrap().iter().map(|j| j["cmd"].as_str().unwrap().to_string()).collect()
        };
        if of("running") == running && of("waiting") == waiting {
            return q;
        }
        assert!(Instant::now() < until, "列が {running:?} / {waiting:?} にならない: {q}\n{}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn text(o: &Output) -> (String, String) {
    (String::from_utf8_lossy(&o.stdout).into(), String::from_utf8_lossy(&o.stderr).into())
}

#[test]
fn a_command_runs_as_it_is_after_waiting_for_its_turn() {
    use std::os::unix::process::ExitStatusExt;
    let mut l = Launcher::new();
    // 空いていれば、何も足さずに流す
    let o = queue_run(&l, None, &["--", "sh", "-c", "echo out; echo err >&2; exit 7"]).wait_with_output().unwrap();
    assert_eq!((o.status.code(), text(&o)), (Some(7), ("out\n".into(), "err\n".into())));
    let o = queue_run(&l, None, &["--", "sh", "-c", "kill -INT $$"]).wait_with_output().unwrap();
    assert_eq!(o.status.signal(), Some(libc::SIGINT));
    let o = queue_run(&l, None, &["--", "/nai/command"]).wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(127));

    let mut first = queue_run(&l, None, &["--", "sleep", "601"]);
    wait_queue(&l, &["sleep 601"], &[]);
    let trial = queue_run(&l, None, &["--priority", "trial", "--", "echo", "trial"]);
    wait_queue(&l, &["sleep 601"], &["echo trial"]);
    let mut gave_up = queue_run(&l, None, &["--", "echo", "gave-up"]);
    // 中から呼んでも、自分を待って止まらない
    let nested = [env!("CARGO_BIN_EXE_garenne"), "queue", "run", "--", "echo", "nested"];
    let merge = queue_run(&l, None, &[&["--priority", "merge", "--"][..], &nested].concat());
    let nested = nested.join(" ");
    wait_queue(&l, &["sleep 601"], &[&nested, "echo gave-up", "echo trial"]);
    // 軽いものは待たない
    let o = queue_run(&l, None, &["--weight", "light", "--", "echo", "light"]).wait_with_output().unwrap();
    assert_eq!(text(&o), ("light\n".into(), "".into()));
    // 待つのをやめたら、列から外れる
    gave_up.kill().unwrap();
    gave_up.wait().unwrap();
    wait_queue(&l, &["sleep 601"], &[&nested, "echo trial"]);
    // 本体を立て直しても、流しているものの枠と、待っているものの順番は変わらない
    l.crash_and_restart();
    wait_queue(&l, &["sleep 601"], &[&nested, "echo trial"]);
    assert!(ok(&l.cli(&["queue"])).contains("sleep 601"));
    // 流しているものが殺されたら、次が流れる
    first.kill().unwrap();
    first.wait().unwrap();
    for (c, out) in [(merge, "nested\n"), (trial, "trial\n")] {
        let o = c.wait_with_output().unwrap();
        assert_eq!((o.status.code(), text(&o).0.as_str()), (Some(0), out));
    }
    wait_queue(&l, &[], &[]);
    let log = std::fs::read_to_string(l.core.data().join("queue.jsonl")).unwrap();
    let ended = |cmd: &str| {
        let mut lines = log.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
        lines.rfind(|e| e["t"] == "ended" && e["cmd"] == cmd).unwrap()
    };
    // 終わり方は、macOS でだけ分かる。待つのをやめたものも残る
    if cfg!(target_os = "macos") {
        assert_eq!(ended("sh -c 'echo out; echo err >&2; exit 7'")["exit"], 7);
        assert_eq!(ended("sh -c 'kill -INT $$'")["signal"], libc::SIGINT);
        assert_eq!(ended("sleep 601")["signal"], libc::SIGKILL);
        assert_eq!(ended("echo trial")["exit"], 0);
    }
    let left = log.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).filter(|e| e["t"] == "left");
    assert_eq!(left.map(|e| e["cmd"].clone()).collect::<Vec<_>>(), ["echo gave-up"]);
    assert!(ended("echo trial")["waited_ms"].as_u64().unwrap() > 0);
    assert!(ended("sleep 601")["ran_ms"].as_u64().unwrap() > 0);
}

/// 終わり方は macOS でだけ分かるので、ほかでは短いとみなさない
#[cfg(target_os = "macos")]
#[test]
fn what_is_always_short_does_not_wait_for_a_heavy_one() {
    let l = Launcher::new();
    fake_mac(&l.core.dir, 1.0);
    let short = ["--", "echo", "short"];
    for _ in 0..3 {
        assert!(queue_run(&l, None, &short).wait_with_output().unwrap().status.success());
    }
    wait_queue(&l, &[], &[]);
    let mut heavy = queue_run(&l, None, &["--", "sleep", "606"]);
    wait_queue(&l, &["sleep 606"], &[]);
    // 初めてのものは待ち、いつも短いものは、あとから来ても並べて流す
    let new = queue_run(&l, None, &["--", "echo", "new"]);
    wait_queue(&l, &["sleep 606"], &["echo new"]);
    let o = queue_run(&l, None, &short).wait_with_output().unwrap();
    assert_eq!(text(&o), ("short\n".into(), "".into()));
    wait_queue(&l, &["sleep 606"], &["echo new"]);
    // この Mac に余裕が無ければ待ち、余裕ができたら、重いものが終わらなくても流す
    fake_mac(&l.core.dir, 99.0);
    let waits = queue_run(&l, None, &short);
    wait_queue(&l, &["sleep 606"], &["echo short", "echo new"]);
    fake_mac(&l.core.dir, 1.0);
    assert_eq!(text(&waits.wait_with_output().unwrap()).0, "short\n");
    wait_queue(&l, &["sleep 606"], &["echo new"]);
    heavy.kill().unwrap();
    heavy.wait().unwrap();
    assert_eq!(text(&new.wait_with_output().unwrap()).0, "new\n");
    let log = std::fs::read_to_string(l.core.data().join("queue.jsonl")).unwrap();
    let ended =
        log.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).filter(|e| e["t"] == "ended");
    assert_eq!(ended.filter(|e| e["aside"] == true).count(), 2);
}

#[test]
fn what_a_session_asked_for_ends_with_it() {
    let l = Launcher::new();
    let id = ok(&l.cli(&["start", "claude", "--role", "desk", "hi"])).trim().to_string();
    let mut running = queue_run(&l, Some(&id), &["--", "sh", "-c", "sleep 602; :"]);
    let cmd = "sh -c 'sleep 602; :'";
    wait_queue(&l, &[cmd], &[]);
    let waiting = queue_run(&l, Some(&id), &["--", "echo", "x"]);
    wait_queue(&l, &[cmd], &["echo x"]);
    assert!(ok(&l.cli(&["queue"])).contains("窓口"));
    ok(&l.cli(&["stop", &id]));
    assert!(!running.wait().unwrap().success());
    let o = waiting.wait_with_output().unwrap();
    assert_eq!((o.status.code(), text(&o).0.as_str()), (Some(1), ""), "{o:?}");
    assert!(text(&o).1.contains("列で待つ"), "{o:?}");
    wait_queue(&l, &[], &[]);
}

#[test]
fn without_the_core_it_runs_right_away() {
    // 本体のソケットを作れない場所
    let o = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .args(["queue", "run", "--", "sh", "-c", "echo ran; exit 3"])
        .env("GARENNE_CORE_SOCK", "/dev/null/core.sock")
        .env("GARENNE_DATA_DIR", "/dev/null/data")
        .output()
        .unwrap();
    let (stdout, stderr) = text(&o);
    assert_eq!((o.status.code(), stdout.as_str()), (Some(3), "ran\n"));
    assert!(stderr.contains("並ばずに流す"), "{stderr}");
}

#[test]
fn the_screen_is_told_the_counts() {
    let l = Launcher::new();
    let mut screen = Screen::subscribed(&l.core.dir);
    let mut until = |running: u32, waiting: u32| {
        let want = serde_json::json!({"running": running, "waiting": waiting});
        while screen.line()["queue"] != want {}
    };
    let mut first = queue_run(&l, None, &["--", "sleep", "604"]);
    until(1, 0);
    let second = queue_run(&l, None, &["--", "true"]);
    until(1, 1);
    first.kill().unwrap();
    first.wait().unwrap();
    second.wait_with_output().unwrap();
    until(0, 0);
}

/// 軽い枠の中から重いものを流したら、重い枠を待つ。重い枠の中からなら、自分を待たない
#[test]
fn a_heavy_one_inside_a_light_one_waits_for_a_heavy_turn() {
    let l = Launcher::new();
    let mut first = queue_run(&l, None, &["--", "sleep", "601"]);
    wait_queue(&l, &["sleep 601"], &[]);
    let me = env!("CARGO_BIN_EXE_garenne");
    let show = "echo $GARENNE_QUEUE_WEIGHT";
    let inner = [me, "queue", "run", "--", "sh", "-c", show];
    let light = queue_run(&l, None, &[&["--weight", "light", "--"][..], &inner].concat());
    let asked = garenne::queue::command_line(&["sh", "-c", show].map(String::from));
    // 同じプロセスが頼み直すので、軽い枠は返してから待つ
    wait_queue(&l, &["sleep 601"], &[&asked]);
    first.kill().unwrap();
    first.wait().unwrap();
    assert_eq!(text(&light.wait_with_output().unwrap()).0, "heavy\n");
    let o = queue_run(&l, None, &[&["--"][..], &inner].concat()).wait_with_output().unwrap();
    assert_eq!(text(&o).0, "heavy\n");
}

/// 画面から、先に流す・取り下げる・止める
#[test]
fn a_person_can_reorder_take_back_and_stop_from_the_screen() {
    let l = Launcher::new();
    let id = ok(&l.cli(&["start", "claude", "--role", "desk", "hi"])).trim().to_string();
    let mut screen = Screen::subscribed(&l.core.dir);
    let mut running = queue_run(&l, Some(&id), &["--", "sh", "-c", "sleep 605; :"]);
    let cmd = "sh -c 'sleep 605; :'";
    wait_queue(&l, &[cmd], &[]);
    let one = queue_run(&l, Some(&id), &["--", "echo", "one"]);
    wait_queue(&l, &[cmd], &["echo one"]);
    let two = queue_run(&l, None, &["--", "echo", "two"]);
    let q = wait_queue(&l, &[cmd], &["echo one", "echo two"]);
    let job = |k: &str, i: usize| q[k][i].clone();
    let mut act = |op: &str, j: serde_json::Value| {
        screen.ask(serde_json::json!({"op": op, "job": j["id"], "queued_ms": j["queued_ms"]}))
    };
    assert_eq!(act("queue_first", job("waiting", 1))["ok"], true);
    wait_queue(&l, &[cmd], &["echo two", "echo one"]);
    // 取り下げたものは、流れずに終わる
    assert_eq!(act("queue_withdraw", job("waiting", 0))["ok"], true);
    let o = one.wait_with_output().unwrap();
    assert_eq!((o.status.code(), text(&o).0.as_str()), (Some(1), ""), "{o:?}");
    assert!(text(&o).1.contains("取り下げた"), "{o:?}");
    assert_eq!(act("queue_withdraw", job("running", 0))["ok"], false);
    // 止めると、次が流れる
    assert_eq!(act("queue_stop", job("running", 0))["ok"], true);
    // 答えたときには、もう動いているものに無い
    let now: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["queue", "--json"]))).unwrap();
    assert!(!now["running"].to_string().contains("sleep 605"), "{now}");
    assert!(!running.wait().unwrap().success());
    assert_eq!(text(&two.wait_with_output().unwrap()).0, "two\n");
    assert_eq!(act("queue_stop", job("running", 0))["ok"], false);
    let told = ok(&l.cli_as(Some(&id), &["inbox", "--peek"]));
    assert!(told.contains("「echo one」を取り下げた") && told.contains("途中で止める"), "{told}");
}

/// 止めると、後始末の間を置き、中から流していたものにも、親と離れて残ったものにも届く。どれも、落ちたのでなく止めたことにする
#[test]
fn stopping_reaches_everything_inside_and_lets_it_clean_up() {
    let l = Launcher::new();
    let mut screen = Screen::subscribed(&l.core.dir);
    let me = env!("CARGO_BIN_EXE_garenne");
    let at = |n: &str| l.core.dir.join(n).display().to_string();
    // 後始末は、少しかかる外のコマンド。シグナルを受けて 0 で終わっても、通ったことにしない
    let script = format!(
        "trap 'sleep 0.5; touch {}; exit 0' TERM; (sleep 607 & echo $! > {}); ({me} queue run -- sleep 606 &); sleep 608 & wait",
        at("cleaned"),
        at("orphan"),
    );
    let mut outer = queue_command(&l, None, &["--weight", "light", "--", "sh", "-c", &script]);
    // 対話シェルのジョブのように、グループの頭にする
    let mut outer = std::os::unix::process::CommandExt::process_group(&mut outer, 0).spawn().unwrap();
    // パイプでつないだ隣のコマンドのように、同じグループの、別の親の子
    let mut beside = Command::new("sleep");
    let mut beside =
        std::os::unix::process::CommandExt::process_group(beside.arg("609"), outer.id() as i32).spawn().unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    let q: serde_json::Value = loop {
        let q: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["queue", "--json"]))).unwrap();
        if q["running"].as_array().unwrap().len() == 2 {
            break q;
        }
        assert!(Instant::now() < until, "{q}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let j = q["running"].as_array().unwrap().iter().find(|j| j["weight"] == "light").unwrap();
    // 見届けないと、終わったものが残って見える
    let wait = std::thread::spawn(move || outer.wait().unwrap());
    let got = screen.ask(serde_json::json!({"op": "queue_stop", "job": j["id"], "queued_ms": j["queued_ms"]}));
    assert_eq!(got["ok"], true, "{got}");
    wait.join().unwrap();
    wait_queue(&l, &[], &[]);
    let log = std::fs::read_to_string(l.core.data().join("queue.jsonl")).unwrap();
    let lines = log.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
    let ended: Vec<serde_json::Value> = lines.filter(|e| e["t"] == "ended").collect();
    assert!(ended.len() == 2 && ended.iter().all(|e| e["stopped"] == true), "{log}");
    assert!(l.core.dir.join("cleaned").exists());
    let orphan: i32 = std::fs::read_to_string(at("orphan")).unwrap().trim().parse().unwrap();
    assert_eq!(unsafe { libc::kill(orphan, 0) }, -1);
    assert!(beside.try_wait().unwrap().is_none());
    beside.kill().unwrap();
    beside.wait().unwrap();
}

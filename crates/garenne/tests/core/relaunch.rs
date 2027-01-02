//! 動いているセッションを、同じ ID・同じ会話・同じロールのまま起動し直す(`garenne relaunch` と、画面のボタン)

use crate::harness::*;
use crate::tickets::refused;
use garenne::proto::{Op, Request};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

const IDLE: (&str, &str) = ("GARENNE_FAKE_IDLE", "1");

/// 手の空いた振りと、会話の記録の場所(人のものを見ないように)
fn env(l: &Launcher) -> [(&'static str, String); 2] {
    [(IDLE.0, IDLE.1.into()), ("CLAUDE_CONFIG_DIR", l.core.dir.join("claude-home").to_str().unwrap().into())]
}

fn cli(l: &Launcher, session: Option<&str>, args: &[&str]) -> std::process::Output {
    let env = env(l);
    l.cli_with(session, args, &env.each_ref().map(|(k, v)| (*k, v.as_str())))
}

fn view(l: &Launcher, id: &str) -> serde_json::Value {
    l.sessions().into_iter().find(|s| s["id"] == id).unwrap()
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 会話の ID まで届き、手の空いた Claude Code の振り
fn idle(l: &Launcher, role: &str) -> String {
    let id = ok(&cli(l, None, &["start", "claude", "--role", role, "最初の頼み"])).trim().to_string();
    ready(l, &id);
    id
}

fn ready(l: &Launcher, id: &str) {
    ok(&l.cli_as(Some(id), &["conversation", &format!("conv-{id}")]));
    let talks = l.core.dir.join("claude-home/projects/work");
    std::fs::create_dir_all(&talks).unwrap();
    std::fs::write(talks.join(format!("conv-{id}.jsonl")), "").unwrap();
    until("手が空かない", || view(l, id)["activity"]["state"] == "idle");
}

/// 起動した回数を数えるため、振りが書いたものを消す
fn forget(l: &Launcher, id: &str) -> PathBuf {
    l.out_of("claude", id);
    let p = l.core.dir.join(format!("claude.out.{id}"));
    std::fs::remove_file(&p).unwrap();
    p
}

fn relaunch(l: &Launcher, id: &str) -> std::process::Output {
    cli(l, None, &["relaunch", id])
}

/// 入れてある skill を、別のバージョンに替える(アプリを更新して、入れ直した形)
fn update_skills(l: &Launcher, version: &str) {
    let data = l.core.data();
    let record = data.join("skills.json");
    let text = std::fs::read_to_string(&record).unwrap();
    let old = serde_json::from_str::<serde_json::Value>(&text).unwrap()["version"].as_str().unwrap().to_string();
    let (from, to) = (data.join("presets").join(&old), data.join("presets").join(version));
    assert!(std::process::Command::new("cp").arg("-R").args([&from, &to]).status().unwrap().success());
    let list = to.join("preset.json");
    std::fs::write(&list, std::fs::read_to_string(&list).unwrap().replace(&old, version)).unwrap();
    std::fs::write(&record, text.replace(&old, version)).unwrap();
}

#[test]
fn a_relaunched_session_keeps_its_id_conversation_role_and_task() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let task = ok(&l.cli_with(None, &["task", "new", "--cwd", repo.to_str().unwrap(), "Relaunch"], &[IDLE]));
    let task = task.trim();
    let id = task_json(&l, task)["lead"].as_str().unwrap().to_string();
    ready(&l, &id);
    // 読んでいない通知も残る
    ok(&l.cli_as(Some("impl-x"), &["notify", "--to", &id, "--kind", "report", "まだ読んでいない"]));
    let (was, tasks) = (view(&l, &id), task_json(&l, task));
    forget(&l, &id);
    ok(&relaunch(&l, &id));
    let out = l.out_of("claude", &id);
    let at = out.iter().position(|a| a == "--resume").expect("続きから始めていない");
    assert_eq!(out[at + 1], format!("conv-{id}"));
    // 最初の頼みは、もう一度渡さない。タスクの ID は渡る
    assert!(!out.iter().any(|a| a.contains("Relaunch")), "{out:?}");
    assert!(out.contains(&format!("ENV GARENNE_TASK_ID={task}")), "{out:?}");
    let now = view(&l, &id);
    for k in ["conversation", "role", "cwd", "picked"] {
        assert_eq!(now[k], was[k], "{k}");
    }
    assert_eq!((now["state"].as_str(), now["role"].as_str()), (Some("running"), Some("lead")));
    assert_ne!(now["pty"], was["pty"]);
    let t = task_json(&l, task);
    assert_eq!((&t["lead"], &t["sessions"]), (&tasks["lead"], &tasks["sessions"]));
    let peek = ok(&l.cli(&["inbox", "--peek", "--session", &id, "--json"]));
    assert!(peek.contains("まだ読んでいない"), "{peek}");
}

/// 実際に使ったモデルを、ターンの終わりの hook と同じ頼みで知らせる
fn used(l: &Launcher, id: &str, model: &str) {
    let (v, from) = (garenne::proto::VERSION, Some(id.to_string()));
    let op = Op::Model { model: model.into() };
    let r = raw(&l.core.sock(), &Request { v, from, data: None, from_dir: None, via: Default::default(), op });
    assert_eq!(r["ok"], true, "{r}");
}

/// 前のプロセスが使ったモデルを、起動し直したものの、実際のモデルとしない(知らせてきてから出す)
#[test]
fn a_relaunched_session_does_not_keep_the_model_the_old_process_used() {
    let l = Launcher::new();
    let id = ok(&cli(&l, None, &["start", "claude", "--role", "lead", "--model", "opus", "x"])).trim().to_string();
    ready(&l, &id);
    let used = |model: &str| used(&l, &id, model);
    let picked = || view(&l, &id)["picked"].as_str().unwrap().to_string();
    used("claude-opus-5-6");
    assert!(picked().contains("opus(実際は claude-opus-5-6)"), "{}", picked());
    forget(&l, &id);
    ok(&relaunch(&l, &id));
    let out = l.out_of("claude", &id);
    assert!(out.windows(2).any(|w| w == ["--model", "opus"]), "{out:?}");
    assert!(picked().contains("モデル opus") && !picked().contains("実際は"), "{}", picked());
    used("claude-opus-5-6");
    assert!(picked().contains("実際は claude-opus-5-6"), "{}", picked());
}

#[test]
fn a_relaunched_session_gets_the_installed_skill_version() {
    let l = Launcher::new();
    ok(&l.cli(&["skill", "install"]));
    let id = idle(&l, "lead");
    update_skills(&l, "aaaaaaaaaaaa");
    forget(&l, &id);
    ok(&relaunch(&l, &id));
    let out = l.out_of("claude", &id);
    assert!(out.iter().any(|a| a.contains("/presets/aaaaaaaaaaaa/") && a.ends_with("/lead")), "{out:?}");
    assert!(view(&l, &id)["old_skills"].is_null());
    // 渡せないときは、止める前に断る
    std::fs::remove_dir_all(l.core.data().join("presets/aaaaaaaaaaaa")).unwrap();
    until("手が空かない", || view(&l, &id)["activity"]["state"] == "idle");
    let pty = view(&l, &id)["pty"].clone();
    refused(relaunch(&l, &id), "起動し直していない");
    assert_eq!((&view(&l, &id)["pty"], view(&l, &id)["state"].as_str()), (&pty, Some("running")));
}

#[test]
fn relaunch_is_refused_while_the_session_is_working_and_nothing_is_stopped() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let pty = view(&l, &id)["pty"].clone();
    let same = || {
        let v = view(&l, &id);
        assert_eq!((&v["pty"], v["state"].as_str(), v["role"].as_str()), (&pty, Some("running"), Some("lead")));
    };
    // 手は空いていても、サブエージェントが動いている
    let sub = r#"{"running":[{"id":"x","title":"調べる","kind":"Explore","started_ms":1}]}"#;
    ok(&cli_at(&l.core.dir, Some(&id), &["subagents"], Some(sub)));
    refused(relaunch(&l, &id), "手が空いていると確かめられない");
    same();
    // 答えを待っている(振りは、環境が無ければ許可を待つ)
    let asking = ok(&l.cli(&["start", "claude", "--role", "implement", "x"])).trim().to_string();
    ok(&l.cli_as(Some(&asking), &["conversation", "conv-asking"]));
    ok(&l.cli_as(Some(&asking), &["turn", "begun"]));
    std::fs::write(l.core.dir.join("claude-home/projects/work/conv-asking.jsonl"), "").unwrap();
    until("待たない", || view(&l, &asking)["activity"]["state"] == "blocked");
    refused(relaunch(&l, &asking), "手が空いていると確かめられない");
    assert_eq!(view(&l, &asking)["state"], "running");
}

#[test]
fn relaunch_is_refused_without_a_conversation_id_and_nothing_is_stopped() {
    let l = Launcher::new();
    let id = ok(&l.cli_with(None, &["start", "claude", "--role", "lead", "x"], &[IDLE])).trim().to_string();
    until("手が空かない", || view(&l, &id)["activity"]["state"] == "idle");
    let pty = view(&l, &id)["pty"].clone();
    refused(relaunch(&l, &id), "会話の ID が届いていない");
    assert_eq!((&view(&l, &id)["pty"], view(&l, &id)["state"].as_str()), (&pty, Some("running")));
}

/// 続きから始めると、すぐ終わるようにする。返すのは、試した回数を書くファイル
fn fail_to_resume(l: &Launcher) -> PathBuf {
    let (bin, tries) = (l.core.dir.join("bin/claude"), l.core.dir.join("tries"));
    let text = std::fs::read_to_string(&bin).unwrap();
    let fail = format!("#!/bin/sh\ncase \"$*\" in *--resume*) echo x >> '{}'; exit 1;; esac\n", tries.display());
    // 動いているシェルが読んでいるファイルを書き換えないように、別のファイルにしてから替える
    let new = l.core.dir.join("claude.new");
    std::fs::copy(&bin, &new).unwrap();
    std::fs::write(&new, text.replacen("#!/bin/sh\n", &fail, 1)).unwrap();
    std::fs::rename(&new, &bin).unwrap();
    tries
}

#[test]
fn a_failed_relaunch_is_told_and_is_not_repeated() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let tries = fail_to_resume(&l);
    let o = relaunch(&l, &id);
    refused(o.clone(), "起動し直せなかった");
    // 自分で続ける方法が分かる
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains(&format!("claude --resume conv-{id}")), "{err}");
    let v = view(&l, &id);
    assert!(v["state"] != "running" && v["stopped"] == true, "{v}");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(std::fs::read_to_string(&tries).unwrap().lines().count(), 1);
}

#[test]
fn only_one_session_is_relaunched_per_request_and_none_automatically() {
    let l = Launcher::new();
    ok(&l.cli(&["skill", "install"]));
    let (a, b) = (idle(&l, "lead"), idle(&l, "implement"));
    let ptys = |l: &Launcher| (view(l, &a)["pty"].clone(), view(l, &b)["pty"].clone());
    let was = ptys(&l);
    // 更新しただけでは、どれも起動し直さない
    update_skills(&l, "aaaaaaaaaaaa");
    let mut s = Screen::subscribed(&l.core.dir);
    assert_eq!(s.ask(serde_json::json!({"op": "skills"}))["ok"], true);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(ptys(&l), was);
    ok(&relaunch(&l, &a));
    let now = ptys(&l);
    assert!(now.0 != was.0 && now.1 == was.1, "{now:?}");
}

#[test]
fn only_the_human_can_ask_for_a_relaunch() {
    let l = Launcher::new();
    let (desk, id) = (idle(&l, "desk"), idle(&l, "lead"));
    let pty = view(&l, &id)["pty"].clone();
    for from in [&desk, &id] {
        refused(cli(&l, Some(from), &["relaunch", &id]), "人だけ");
    }
    assert_eq!(view(&l, &id)["pty"], pty);
    // 画面からの頼みは、人の頼み
    let mut env: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    let path = format!("{}:{}", l.core.dir.join("bin").display(), std::env::var("PATH").unwrap());
    for (k, v) in [("PATH", path), ("HOME", std::env::var("HOME").unwrap_or_default())].into_iter().chain(self::env(&l))
    {
        env.insert(k.into(), v.into());
    }
    let mut s = Screen::subscribed(&l.core.dir);
    let r = s.ask(serde_json::json!({"op": "relaunch", "session": id, "env": env, "cols": 80, "rows": 24}));
    assert_eq!(r["ok"], true, "{r}");
    assert_ne!(view(&l, &id)["pty"], pty);
}

#[test]
fn asking_twice_does_not_start_two() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    forget(&l, &id);
    let (a, b) = std::thread::scope(|s| {
        let (a, b) = (s.spawn(|| relaunch(&l, &id)), s.spawn(|| relaunch(&l, &id)));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert!(a.status.success() || b.status.success(), "{a:?} {b:?}");
    // 同じ ID で動いているものは、1つだけ
    let list = raw(
        &l.core.dir.join("pty.sock"),
        &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op: garenne_pty::proto::Op::List },
    );
    let going = list["sessions"].as_array().unwrap().iter().filter(|s| s["exit"].is_null()).count();
    assert_eq!(going, 1, "{list}");
    assert_eq!(l.sessions().iter().filter(|s| s["state"] == "running").count(), 1);
}

/// PTY ホストの中のセッション `pty` の様子
fn held(sock: &Path, pty: &str) -> serde_json::Value {
    let op = garenne_pty::proto::Op::List;
    let v = raw(sock, &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op });
    v["sessions"].as_array().unwrap().iter().find(|s| s["id"] == pty).cloned().unwrap_or_default()
}

/// シェルのペインで始めたものは、ペインを残したまま、ラッパーが起動し直す
#[test]
fn a_session_in_a_shell_pane_is_relaunched_in_the_same_pane() {
    let l = Launcher::new();
    ok(&l.cli(&["skill", "install"]));
    let pane = Pane::new(&l.core.dir);
    let pty = spawn_in_pane(&l, &pane.1, &["wrap", "claude", "--model", "opus", "最初の頼み"]);
    until("始まらない", || !l.sessions().is_empty());
    let id = l.sessions()[0]["id"].as_str().unwrap().to_string();
    ready(&l, &id);
    ok(&l.cli(&["role", &id, "lead"]));
    // 人が割り込んだままでも、起動し直すと、読んでいない通知をまた知らせる
    ok(&l.cli_as(Some(&id), &["turn", "interrupted"]));
    assert_eq!(view(&l, &id)["status"]["held"], true);
    // 途中で替えたモデルは、起動し直したものの実際のモデルにしない
    used(&l, &id, "claude-sonnet-5-6");
    assert_eq!(view(&l, &id)["picked"], "claude、実際のモデル claude-sonnet-5-6");
    forget(&l, &id);
    ok(&relaunch(&l, &id));
    assert_eq!(view(&l, &id)["status"]["held"], false);
    assert!(view(&l, &id)["picked"].is_null(), "{}", view(&l, &id));
    let out = l.out_of("claude", &id);
    let has = |k: &str, v: &str| out.windows(2).any(|w| w[0] == k && w[1] == v);
    assert!(has("--resume", &format!("conv-{id}")) && has("--model", "opus"), "{out:?}");
    assert!(out.iter().any(|a| a.contains("/presets/") && a.ends_with("/lead")), "{out:?}");
    let v = view(&l, &id);
    assert_eq!(
        (v["pty"].as_str(), v["role"].as_str(), v["state"].as_str()),
        (Some(&*pty), Some("lead"), Some("running"))
    );
    // 渡したバージョンも、書き直される
    update_skills(&l, "aaaaaaaaaaaa");
    assert_eq!(view(&l, &id)["old_skills"], true);
}

/// ペインで始めたものが、起動し直してすぐ終わったら、わけと、自分で続ける方法が返る
#[test]
fn a_failed_relaunch_in_a_shell_pane_is_told() {
    let l = Launcher::new();
    let pane = Pane::new(&l.core.dir);
    spawn_in_pane(&l, &pane.1, &["wrap", "claude"]);
    until("始まらない", || !l.sessions().is_empty());
    let id = l.sessions()[0]["id"].as_str().unwrap().to_string();
    ready(&l, &id);
    fail_to_resume(&l);
    let o = relaunch(&l, &id);
    refused(o.clone(), "起動し直せなかった");
    assert!(String::from_utf8_lossy(&o.stderr).contains(&format!("claude --resume conv-{id}")), "{o:?}");
}

/// 1度もやり取りしていない会話は、記録が無くて続きから始められないので、止めない
#[test]
fn a_session_with_nothing_said_is_not_stopped() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let pty = view(&l, &id)["pty"].clone();
    std::fs::remove_file(l.core.dir.join(format!("claude-home/projects/work/conv-{id}.jsonl"))).unwrap();
    refused(relaunch(&l, &id), "会話の記録が見つからない");
    assert_eq!((&view(&l, &id)["pty"], view(&l, &id)["state"].as_str()), (&pty, Some("running")));
}

/// 人が付けた道具の制限などは、起動し直すと外れるので、止めずに断る
#[test]
fn a_pane_session_with_options_that_would_be_lost_is_not_stopped() {
    let l = Launcher::new();
    let pane = Pane::new(&l.core.dir);
    spawn_in_pane(&l, &pane.1, &["wrap", "claude", "--disallowedTools", "Bash"]);
    until("始まらない", || !l.sessions().is_empty());
    let id = l.sessions()[0]["id"].as_str().unwrap().to_string();
    ready(&l, &id);
    let out = forget(&l, &id);
    refused(relaunch(&l, &id), "--disallowedTools");
    assert!(view(&l, &id)["state"] == "running" && !out.exists());
}

/// 用意しているあいだ(認証を確かめているあいだ)に始まった作業を、途中で切らない
#[test]
fn work_that_starts_while_getting_ready_is_not_cut() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let pty = view(&l, &id)["pty"].clone();
    let (asked, go) = (l.core.dir.join("asked"), l.core.dir.join("go"));
    let wait = format!(": > '{}'; while [ ! -e '{}' ]; do sleep 0.05; done\n", asked.display(), go.display());
    std::fs::write(l.core.dir.join("auth.sh"), wait).unwrap();
    let sub = r#"{"running":[{"id":"x","title":"調べる","kind":"Explore","started_ms":1}]}"#;
    let o = std::thread::scope(|s| {
        let o = s.spawn(|| relaunch(&l, &id));
        until("認証を聞かない", || asked.exists());
        ok(&cli_at(&l.core.dir, Some(&id), &["subagents"], Some(sub)));
        std::fs::write(&go, "").unwrap();
        o.join().unwrap()
    });
    refused(o, "手が空いていると確かめられない");
    assert_eq!((&view(&l, &id)["pty"], view(&l, &id)["state"].as_str()), (&pty, Some("running")));
}

/// ソケットだけが消えて、エージェントは動いているなら、ID を引き継がない
#[test]
fn the_id_is_not_taken_over_while_the_agent_is_alive() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let pane = Pane::new(&l.core.dir);
    let (sock, away) = (l.core.dir.join("pty.sock"), l.core.dir.join("away.sock"));
    std::fs::rename(&sock, &away).unwrap();
    let v = pane.resume(&l, &format!("conv-{id}"));
    std::fs::rename(&away, &sock).unwrap();
    assert_ne!(v["session"].as_str(), Some(id.as_str()), "{v}");
}

/// 開いている画面(`garenne attach`)は、終わらずに、起動し直したほうにつなぎ直す
#[test]
fn an_attached_screen_follows_the_relaunched_session() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let (pane, sock) = (Pane::new(&l.core.dir), l.core.dir.join("pty.sock"));
    let screen = spawn_in_pane(&l, &pane.1, &["attach", &id]);
    let shown = || held(&sock, view(&l, &id)["pty"].as_str().unwrap())["attached"] == 1;
    until("つながらない", shown);
    let was = view(&l, &id)["pty"].clone();
    ok(&relaunch(&l, &id));
    assert_ne!(view(&l, &id)["pty"], was);
    until("つなぎ直さない", shown);
    // 起動し直したのでなく終わったなら、画面も終わる
    assert!(held(&pane.1, &screen)["exit"].is_null());
    ok(&l.cli(&["stop", &id]));
    until("終わらない", || !held(&pane.1, &screen)["exit"].is_null());
}

/// ペインのラッパーの届け出の振り。別の PTY ホストの中のシェルから、会話 `conv` を続きから始める
struct Pane(std::process::Child, PathBuf);

impl Pane {
    fn new(dir: &Path) -> Pane {
        let sock = dir.join("pane.sock");
        let child = garenne().arg("pty-serve").env("GARENNE_PTY_SOCK", &sock).stderr(Stdio::null()).spawn().unwrap();
        wait_sock(&sock);
        Pane(child, sock)
    }

    fn resume(&self, l: &Launcher, conv: &str) -> serde_json::Value {
        let v = self.adopt(l, Some(conv), Some(std::process::id()));
        assert_eq!(v["ok"], true, "{v}");
        v
    }

    /// `wrapper` は、ラッパーの PID(古いバージョンのラッパーは届けない)
    fn adopt(&self, l: &Launcher, conv: Option<&str>, wrapper: Option<u32>) -> serde_json::Value {
        let dir = l.core.dir.to_string_lossy().into_owned();
        let spawn = garenne_pty::proto::Op::Spawn {
            cmd: vec!["sleep".into(), "600".into()],
            cwd: Some(dir.clone()),
            env: None,
            cols: 80,
            rows: 24,
            status_token: None,
        };
        let v = raw(&self.1, &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op: spawn });
        let op = Op::Adopt {
            agent: garenne::session::Agent::Claude,
            pty: v["id"].as_str().unwrap().into(),
            pty_sock: self.1.to_string_lossy().into(),
            cwd: dir,
            codex_home: None,
            token: format!("{:032x}", 7),
            wrapper_pid: wrapper,
            resume: conv.map(String::from),
            relaunch: false,
        };
        let v = garenne::proto::VERSION;
        let req = Request { v, from: None, data: None, from_dir: None, via: Default::default(), op };
        raw(&l.core.sock(), &req)
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = std::process::Command::new("kill").arg(self.0.id().to_string()).status();
        let _ = self.0.wait();
    }
}

fn signal(l: &Launcher, sig: &str) -> i64 {
    let pid = std::fs::read_to_string(l.core.dir.join("pty.pid")).unwrap().trim().to_string();
    assert!(std::process::Command::new("kill").args([sig, &pid]).status().unwrap().success());
    pid.parse().unwrap()
}

#[test]
fn a_session_whose_pty_host_is_gone_keeps_its_id_when_resumed() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let pane = Pane::new(&l.core.dir);
    // Mac の強制リセットの形:PTY ホストが、記録を残さずに消える
    let agent = held(&l.core.dir.join("pty.sock"), view(&l, &id)["pty"].as_str().unwrap())["pid"].as_i64().unwrap();
    wait_dead(signal(&l, "-KILL"));
    wait_dead(agent);
    let v = pane.resume(&l, &format!("conv-{id}"));
    assert_eq!((v["session"].as_str(), v["role"].as_str()), (Some(id.as_str()), Some("lead")), "{v}");
}

#[test]
fn the_id_is_not_taken_over_when_the_pty_host_cannot_be_asked() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let pane = Pane::new(&l.core.dir);
    // 動いているかもしれないが、答えない
    signal(&l, "-STOP");
    let v = pane.resume(&l, &format!("conv-{id}"));
    signal(&l, "-CONT");
    assert_ne!(v["session"].as_str(), Some(id.as_str()), "{v}");
}

#[test]
fn a_session_is_not_started_in_a_folder_that_is_gone() {
    let l = Launcher::new();
    let at = l.core.dir.join("work");
    std::fs::create_dir(&at).unwrap();
    let id = ok(&l.cli_at(&at, None, &["start", "claude", "--role", "lead", "x"], &[IDLE])).trim().to_string();
    ready(&l, &id);
    let pty = view(&l, &id)["pty"].clone();
    std::fs::remove_dir_all(&at).unwrap();
    refused(relaunch(&l, &id), "作業フォルダが無い");
    assert_eq!((&view(&l, &id)["pty"], view(&l, &id)["state"].as_str()), (&pty, Some("running")));
}

#[test]
fn sessions_on_an_older_skill_version_are_listed_and_others_are_not() {
    let l = Launcher::new();
    let before = idle(&l, "lead");
    ok(&l.cli(&["skill", "install"]));
    let (old, codex) = (idle(&l, "lead"), ok(&l.cli(&["start", "codex", "--role", "lead", "x"])));
    let listed = || -> Vec<String> {
        let all = l.sessions().into_iter().filter(|s| s["old_skills"] == true);
        all.map(|s| s["id"].as_str().unwrap().to_string()).collect()
    };
    assert!(listed().is_empty());
    update_skills(&l, "aaaaaaaaaaaa");
    let new = idle(&l, "implement");
    // skill を渡さずに始めたもの・渡せないエージェント・いまのバージョンのものは出ない
    assert_eq!(listed(), [old.as_str()], "{before} {codex} {new}");
    ok(&relaunch(&l, &old));
    assert!(listed().is_empty());
    // 外したら、比べる相手が無いので出ない
    update_skills(&l, "bbbbbbbbbbbb");
    assert!(!listed().is_empty());
    ok(&l.cli(&["skill", "remove"]));
    assert!(listed().is_empty());
}

/// 止めて、終わるのを待つ
fn stop(l: &Launcher, id: &str) {
    ok(&l.cli(&["stop", id]));
    until("止まらない", || view(l, id)["state"] != "running");
}

fn resume(l: &Launcher, id: &str) -> std::process::Output {
    cli(l, None, &["resume", id])
}

/// 続きから始めて、すぐ終わったら、わけと、自分で続ける方法が返る。繰り返さない
#[test]
fn a_failed_resume_is_told_and_is_not_repeated() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    stop(&l, &id);
    let tries = fail_to_resume(&l);
    let o = resume(&l, &id);
    refused(o.clone(), "続きから始められなかった");
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains(&format!("claude --resume conv-{id}")) && !err.contains("止めたが"), "{err}");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(std::fs::read_to_string(&tries).unwrap().lines().count(), 1);
    assert_ne!(view(&l, &id)["state"], "running");
}

/// 人が止めたものも、ID を指せば戻る。そのあいだに決まったメインエージェントは、そのまま
#[test]
fn a_stopped_desk_is_resumed_without_taking_the_role_from_the_new_desk() {
    let l = Launcher::new();
    let old = idle(&l, "desk");
    stop(&l, &old);
    let new = idle(&l, "desk");
    let o = resume(&l, &old);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("ロール:無し"), "{o:?}");
    assert_eq!((view(&l, &old)["state"].as_str(), view(&l, &old)["role"].as_str()), (Some("running"), None));
    assert_eq!(view(&l, &new)["role"], "desk");
    // 同じ仕事を、2つのセッションで進めない
    let got = ok(&cli(&l, None, &["inbox", "--peek", "--session", &old, "--json"]));
    assert!(got.contains("話しかけられるまで続けない") && !got.contains("そのまま続ける"), "{got}");
}

/// シェルのペインで動いているものには、何もしない
#[test]
fn a_session_alive_in_a_shell_pane_is_not_started_twice() {
    let l = Launcher::new();
    let pane = Pane::new(&l.core.dir);
    let pty = spawn_in_pane(&l, &pane.1, &["wrap", "claude"]);
    until("始まらない", || !l.sessions().is_empty());
    let id = l.sessions()[0]["id"].as_str().unwrap().to_string();
    ready(&l, &id);
    let tries = fail_to_resume(&l);
    refused(resume(&l, &id), "動いている");
    let wrapper = held(&pane.1, &pty)["pid"].as_i64().unwrap();
    assert!(alive(wrapper));
    assert!(!tries.exists());
}

/// 会話が、ほかのセッションに引き継がれていたら、同じ会話を2つで動かさない
#[test]
fn a_session_whose_conversation_moved_to_another_is_not_resumed() {
    let l = Launcher::new();
    let (old, new) = (idle(&l, "lead"), idle(&l, "implement"));
    stop(&l, &old);
    ok(&l.cli_as(Some(&new), &["conversation", &format!("conv-{old}")]));
    refused(resume(&l, &old), "会話の ID");
    assert_ne!(view(&l, &old)["state"], "running");
}

/// 片付けたタスクのセッションは戻さない(worktree は、次のタスクが使うので)
#[test]
fn a_session_of_a_finished_task_is_not_resumed() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let task = ok(&l.cli_with(None, &["task", "new", "--cwd", repo.to_str().unwrap(), "最初の頼み"], &[IDLE]));
    let id = task_json(&l, task.trim())["lead"].as_str().unwrap().to_string();
    ready(&l, &id);
    ok(&l.cli(&["task", "done", task.trim()]));
    ok(&l.cli(&["task", "clean", task.trim()]));
    until("止まらない", || view(&l, &id)["state"] != "running");
    refused(resume(&l, &id), "もう終わっている");
    assert_ne!(view(&l, &id)["state"], "running");
}

/// ほかの所で同じ会話を開いたばかりで、会話の ID がまだ届いていなくても、2つ目を始めない
#[test]
fn a_conversation_just_opened_elsewhere_is_not_started_twice() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let pane = Pane::new(&l.core.dir);
    // 動いているあいだに開いたので、別の ID になる
    let other = pane.resume(&l, &format!("conv-{id}"))["session"].as_str().unwrap().to_string();
    assert_ne!(other, id);
    stop(&l, &id);
    refused(resume(&l, &id), "同じ会話を");
    assert_ne!(view(&l, &id)["state"], "running");
}

/// 始めてすぐ終わっても、前の終わったものが、PTY ホストの一覧に残らない
#[test]
fn the_ended_pty_is_removed_even_when_the_resumed_one_ends_at_once() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let (sock, pty) = (l.core.dir.join("pty.sock"), view(&l, &id)["pty"].as_str().unwrap().to_string());
    let pid = held(&sock, &pty)["pid"].as_i64().unwrap();
    assert!(std::process::Command::new("kill").arg(pid.to_string()).status().unwrap().success());
    until("終わらない", || view(&l, &id)["state"] == "exited");
    assert!(held(&sock, &pty)["id"].is_string());
    fail_to_resume(&l);
    refused(resume(&l, &id), "続きから始められなかった");
    assert!(held(&sock, &pty).is_null(), "{}", held(&sock, &pty));
}

/// 古いバージョンの記録(ラッパーの PID が無い)でも、止まっていれば、シェルが残っていても戻せる
#[test]
fn a_stopped_pane_session_without_a_wrapper_pid_is_resumed_while_its_shell_is_alive() {
    let l = Launcher::new();
    let pane = Pane::new(&l.core.dir);
    let id = pane.adopt(&l, Some("conv-x"), None)["session"].as_str().unwrap().to_string();
    ok(&l.cli_as(Some(&id), &["conversation", &format!("conv-{id}")]));
    let talks = l.core.dir.join("claude-home/projects/work");
    std::fs::create_dir_all(&talks).unwrap();
    std::fs::write(talks.join(format!("conv-{id}.jsonl")), "").unwrap();
    let (v, from) = (garenne::proto::VERSION, Some(id.clone()));
    let req = Request { v, from, data: None, from_dir: None, via: Default::default(), op: Op::Release { quit: false } };
    assert_eq!(raw(&l.core.sock(), &req)["ok"], true);
    ok(&resume(&l, &id));
    assert_eq!(view(&l, &id)["state"], "running");
}

/// サーバーと同じ作業フォルダで始めて、終わった、会話の記録のあるセッション
fn ended_here(l: &Launcher) -> String {
    let env = env(l);
    let env = env.each_ref().map(|(k, v)| (*k, v.as_str()));
    let id = ok(&l.cli_at(&l.core.dir, None, &["start", "claude", "--role", "lead", "x"], &env)).trim().to_string();
    ready(l, &id);
    stop(l, &id);
    id
}

/// 古いバージョンの記録(ラッパーの PID も会話も無い)が残っていても、そのペインがもう無ければ、戻せる
#[test]
fn a_pane_that_is_gone_does_not_block_a_resume_in_the_same_folder() {
    let l = Launcher::new();
    let id = ended_here(&l);
    let pane = Pane::new(&l.core.dir);
    let other = pane.adopt(&l, None, None)["session"].as_str().unwrap().to_string();
    // 動いているあいだは、どの会話か分からないので、待つ
    refused(resume(&l, &id), &other);
    drop(pane);
    ok(&resume(&l, &id));
}

/// ラッパーが生きているなら、PTY ホストのソケットだけが消えていても、ペインは動いているとみなす
#[test]
fn a_pane_whose_socket_is_gone_still_blocks_a_resume_in_the_same_folder() {
    let l = Launcher::new();
    let id = ended_here(&l);
    let pane = Pane::new(&l.core.dir);
    let other = pane.adopt(&l, None, Some(std::process::id()))["session"].as_str().unwrap().to_string();
    std::fs::remove_file(&pane.1).unwrap();
    refused(resume(&l, &id), &other);
}

/// 読むだけの道具で始めたものには、実行できないコマンドを勧めない
#[test]
fn a_resumed_read_only_session_is_not_told_to_run_commands() {
    let l = Launcher::new();
    let id = idle(&l, "review");
    ready(&l, &id);
    stop(&l, &id);
    ok(&resume(&l, &id));
    let got = ok(&cli(&l, None, &["inbox", "--peek", "--session", &id, "--json"]));
    assert!(got.contains("続きから始めた") && !got.contains("git status") && !got.contains("garenne inbox"), "{got}");
}

/// ペインのエージェントを人が終わらせたか(自分から終わったか、ラッパーに HUP が届いたか)が、記録に残る
#[test]
fn how_an_agent_in_a_shell_pane_ended_is_recorded() {
    let l = Launcher::new();
    let pane = Pane::new(&l.core.dir);
    let quit = |id: &str| {
        let log = std::fs::read_to_string(l.core.dir.join("data/sessions.jsonl")).unwrap();
        let lines = log.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
        let end = lines.filter(|v| v["t"] == "stopped" && v["id"] == id).last();
        end.map(|v| v["quit"] == true)
    };
    let start = |word: &str| {
        let pty = spawn_in_pane(&l, &pane.1, &["wrap", "claude", word]);
        let mut id = String::new();
        until("始まらない", || {
            id = l
                .sessions()
                .iter()
                .find(|s| s["pty"] == *pty)
                .map_or(String::new(), |s| s["id"].as_str().unwrap().into());
            !id.is_empty() && !l.out_of("claude", &id).is_empty()
        });
        let pid = held(&pane.1, &pty)["pid"].as_i64().unwrap();
        (id, pid, pty)
    };
    let (by_hand, ..) = start("exit-soon");
    until("終わらない", || quit(&by_hand).is_some());
    assert_eq!(quit(&by_hand), Some(true));
    // HUP を受けると、片付けて 0 で終わるエージェント。ラッパーに届いたものは、エージェントにも回る
    let (bin, new) = (l.core.dir.join("bin/claude"), l.core.dir.join("claude.new"));
    let text = std::fs::read_to_string(&bin).unwrap();
    assert!(text.contains("\nexec sleep 600\n"), "{text}");
    std::fs::copy(&bin, &new).unwrap();
    std::fs::write(&new, text.replace("\nexec sleep 600\n", "\ntrap 'exit 0' HUP\nwhile :; do sleep 0.1; done\n"))
        .unwrap();
    std::fs::rename(&new, &bin).unwrap();
    let (closed, wrapper, pty) = start("待つ");
    // 受ける用意ができるまで待つ
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(unsafe { libc::kill(wrapper as i32, libc::SIGHUP) }, 0);
    until("終わらない", || quit(&closed).is_some());
    until("ラッパーが終わらない", || !held(&pane.1, &pty)["exit"].is_null());
    assert_eq!(held(&pane.1, &pty)["exit"], 0);
    assert_eq!(quit(&closed), Some(false));
}

/// PTY ホストが答えないあいだに、サーバーが先に「止まった」と記録しても、人が終わらせたことは、あとから記録に残る
#[test]
fn how_an_agent_ended_is_recorded_even_after_it_was_found_dead() {
    struct Frozen(i32);
    impl Drop for Frozen {
        fn drop(&mut self) {
            unsafe { libc::kill(self.0, libc::SIGCONT) };
        }
    }
    let l = Launcher::new();
    let pane = Pane::new(&l.core.dir);
    let mut wrapper = std::process::Command::new("sleep").arg("600").spawn().unwrap();
    let id = pane.adopt(&l, None, Some(wrapper.id()))["session"].as_str().unwrap().to_string();
    let pid = pane.0.id() as i32;
    assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
    // 確かめに失敗しても、後片付けで待ち続けないように
    let frozen = Frozen(pid);
    let (v, from, sock) = (garenne::proto::VERSION, Some(id.clone()), l.core.sock());
    let op = Op::Release { quit: true };
    let req = Request { v, from, data: None, from_dir: None, via: Default::default(), op };
    let asked = std::thread::spawn(move || raw(&sock, &req));
    std::thread::sleep(Duration::from_millis(500));
    // ラッパーは、答えを待ちきれずに終わる
    wrapper.kill().unwrap();
    wrapper.wait().unwrap();
    let ends = || {
        let log = std::fs::read_to_string(l.core.dir.join("data/sessions.jsonl")).unwrap();
        let lines = log.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
        lines.filter(|v| v["t"] == "stopped" && v["id"] == *id).map(|v| v["quit"] == true).collect::<Vec<_>>()
    };
    until("止まったと記録されない", || {
        l.sessions();
        !ends().is_empty()
    });
    assert_eq!(ends(), [false]);
    drop(frozen);
    assert_eq!(asked.join().unwrap()["ok"], true);
    assert_eq!(ends(), [false, true]);
}

/// タスクを作り、そのタスクリードを、シグナル `sig` で終わらせる
fn ended_lead(l: &Launcher, repo: &Path, title: &str, sig: i32) -> String {
    let task = ok(&cli(l, None, &["task", "new", "--cwd", repo.to_str().unwrap(), title])).trim().to_string();
    let id = task_json(l, &task)["lead"].as_str().unwrap().to_string();
    ready(l, &id);
    let pty = view(l, &id)["pty"].as_str().unwrap().to_string();
    let pid = held(&l.core.dir.join("pty.sock"), &pty)["pid"].as_i64().unwrap();
    assert_eq!(unsafe { libc::kill(pid as i32, sig) }, 0);
    until("終わらない", || view(l, &id)["state"] == "exited");
    id
}

/// サーバーが始めたタスクリードを、人が開いて `/exit` などで終わらせたら(終了コード 0)、まとめて戻さない
#[test]
fn a_lead_that_a_person_exited_is_left_out_of_resuming_all() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let (bin, new) = (l.core.dir.join("bin/claude"), l.core.dir.join("claude.new"));
    let text = std::fs::read_to_string(&bin).unwrap();
    assert!(text.contains("\nexec sleep 600\n"), "{text}");
    std::fs::copy(&bin, &new).unwrap();
    std::fs::write(&new, text.replace("\nexec sleep 600\n", "\ntrap 'exit 0' USR1\nwhile :; do sleep 0.1; done\n"))
        .unwrap();
    std::fs::rename(&new, &bin).unwrap();
    let by_hand = ended_lead(&l, &repo, "a", libc::SIGUSR1);
    let killed = ended_lead(&l, &repo, "b", libc::SIGTERM);
    let o = cli(&l, None, &["resume", "--all"]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains(&format!("garenne resume {by_hand}")), "{o:?}");
    assert_eq!(
        (view(&l, &by_hand)["state"].as_str(), view(&l, &killed)["state"].as_str()),
        (Some("exited"), Some("running"))
    );
}

/// 戻したばかりで、まだ作業を始めていないものも、タスクリードの上限に数える
#[test]
fn resuming_all_stops_at_the_most_leads_even_before_they_begin_to_work() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let ids = ["a", "b", "c"].map(|t| ended_lead(&l, &repo, t, libc::SIGTERM));
    std::fs::write(l.core.dir.join("config/garenne/tickets.toml"), "max_leads = 2\n[room]\ngap_minutes = 0\n").unwrap();
    let o = cli(&l, None, &["resume", "--all"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert_eq!(ids.iter().filter(|id| view(&l, id)["state"] == "running").count(), 2, "{o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("上限(2 人)"), "{o:?}");
}

/// 続きから始める用意をしているあいだに `garenne stop` されたら、始めない
#[test]
fn a_lead_stopped_while_getting_ready_is_not_resumed() {
    let l = Launcher::new();
    let id = ended_lead(&l, &repo_with_origin(&l.core.dir), "a", libc::SIGTERM);
    let (asked, out) = (l.core.dir.join("asked"), forget(&l, &id));
    // 認証を聞かれたら、印を置いて、しばらく答えない
    std::fs::write(l.core.dir.join("auth.sh"), format!("echo x > '{}'; sleep 3\n", asked.display())).unwrap();
    std::thread::scope(|s| {
        let all = s.spawn(|| cli(&l, None, &["resume", "--all"]));
        until("認証を聞かない", || asked.exists());
        ok(&l.cli(&["stop", &id]));
        let o = all.join().unwrap();
        assert_eq!(o.status.code(), Some(1), "{o:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("止められた"), "{o:?}");
    });
    assert_ne!(view(&l, &id)["state"], "running");
    assert!(!out.exists(), "止めたのに、起動した");
}

/// `lead` がタスクリードのタスク
fn task_of(l: &Launcher, lead: &str) -> String {
    let all = ok(&l.cli(&["task", "list"]));
    let line = all.lines().find(|t| t.contains(lead)).unwrap_or_else(|| panic!("{lead} のタスクが無い: {all}"));
    line.split('\t').next().unwrap().to_string()
}

/// 中断しているタスクのタスクリードは、メインエージェントが、人の言葉無しでは戻せない(ID を指しても)
#[test]
fn a_desk_does_not_resume_a_paused_lead_without_the_words_of_a_person() {
    let l = Launcher::new();
    let id = ended_lead(&l, &repo_with_origin(&l.core.dir), "a", libc::SIGTERM);
    let desk = idle(&l, "desk");
    let task = task_of(&l, &id);
    let out = forget(&l, &id);
    ok(&cli(&l, None, &["task", "pause", &task]));
    refused(cli(&l, Some(&desk), &["resume", &id]), &format!("garenne task resume {task}"));
    refused(cli(&l, Some(&desk), &["task", "resume", &task]), "--human");
    assert!(!out.exists() && !task_json(&l, &task)["paused"].is_null());
    ok(&cli(&l, Some(&desk), &["task", "resume", &task, "--human", "続けて"]));
    assert_eq!(view(&l, &id)["state"], "running");
    assert!(task_json(&l, &task)["paused"].is_null());
    // 中断していないものは、いままでどおり、人の言葉が無くても戻せる
    stop(&l, &id);
    ok(&cli(&l, Some(&desk), &["resume", &id]));
}

/// 中断したあとに、人がペインで始めたものは、`garenne task resume` で中断だけが解ける(もう1つ始めない)
#[test]
fn a_paused_lead_started_again_in_a_pane_is_only_unpaused() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let task = ok(&cli(&l, None, &["task", "new", "--cwd", repo.to_str().unwrap(), "a"])).trim().to_string();
    let id = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    ready(&l, &id);
    ok(&cli(&l, None, &["task", "pause", &task]));
    until("止まらない", || view(&l, &id)["state"] != "running");
    let pane = Pane::new(&l.core.dir);
    let pty = spawn_in_pane(&l, &pane.1, &["wrap", "claude", "--resume", &format!("conv-{id}")]);
    until("始まらない", || view(&l, &id)["pty"] == *pty && view(&l, &id)["state"] == "running");
    assert!(!task_json(&l, &task)["paused"].is_null());
    refused(relaunch(&l, &id), &format!("garenne task resume {task}"));
    let o = cli(&l, None, &["task", "resume", &task]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("もう動いている"), "{o:?}");
    assert!(task_json(&l, &task)["paused"].is_null());
    assert_eq!(view(&l, &id)["pty"], *pty);
}

/// タスクを2つ持つタスクリードは、1つを中断しても止まり、ほかのタスクも止まったことが出る。始めると、両方の中断が解ける
#[test]
fn a_lead_with_two_tasks_stops_when_one_of_them_is_paused() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let at = repo.to_str().unwrap();
    let a = ok(&cli(&l, None, &["task", "new", "--cwd", at, "ひとつめ"])).trim().to_string();
    let t = task_json(&l, &a);
    let id = t["lead"].as_str().unwrap().to_string();
    ready(&l, &id);
    let more = ok(&l.cli(&["ticket", "add", "ふたつめ", "--cwd", at])).trim().to_string();
    let slot = Path::new(t["worktree"].as_str().unwrap());
    let b = ok(&l.cli_at(slot, Some(&id), &["ticket", "take", &more, "--why", "x"], &[])).trim().to_string();
    let o = cli(&l, None, &["task", "pause", &a]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("ほかのタスクも止まった:「ふたつめ」"), "{o:?}");
    until("止まらない", || view(&l, &id)["state"] != "running");
    assert!(task_json(&l, &b)["paused"].is_null());
    ok(&cli(&l, None, &["task", "pause", &b]));
    // 始めずに解くのは、指したタスクだけ
    ok(&cli(&l, None, &["task", "resume", &a, "--no-start"]));
    assert!(task_json(&l, &a)["paused"].is_null() && !task_json(&l, &b)["paused"].is_null());
    ok(&cli(&l, None, &["task", "pause", &a]));
    ok(&cli(&l, None, &["task", "resume", &a]));
    assert_eq!(view(&l, &id)["state"], "running");
    assert!([&a, &b].iter().all(|t| task_json(&l, t)["paused"].is_null()));
}

/// 会話の ID が届く前に止めると続きから始められないので、中断しない。止めず、記録も付けない
#[test]
fn a_lead_without_a_conversation_yet_is_not_paused() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let task = ok(&cli(&l, None, &["task", "new", "--cwd", repo.to_str().unwrap(), "a"])).trim().to_string();
    let id = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    assert!(view(&l, &id)["conversation"].is_null(), "{}", view(&l, &id));
    refused(cli(&l, None, &["task", "pause", &task]), "会話がまだ残っていない");
    assert_eq!(view(&l, &id)["state"], "running");
    assert!(task_json(&l, &task)["paused"].is_null());
    ready(&l, &id);
    ok(&cli(&l, None, &["task", "pause", &task]));
    // 違うわけで頼み直しても、初めの記録のまま。そのことを出す
    let o = cli(&l, None, &["task", "pause", &task, "--reason", "別のわけ"]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("初めの記録のまま"), "{o:?}");
    assert!(task_json(&l, &task)["paused"]["reason"].is_null());
}

/// 起動し直しているあいだは、中断しない(記録も付けない)。始まってから頼めば、止まる
#[test]
fn a_task_paused_while_its_lead_is_relaunched_does_not_go_on() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    // 止めても、しばらく終わらない claude
    let (bin, new) = (l.core.dir.join("bin/claude"), l.core.dir.join("claude.new"));
    let text = std::fs::read_to_string(&bin).unwrap();
    assert!(text.contains("\nexec sleep 600\n"), "{text}");
    std::fs::copy(&bin, &new).unwrap();
    std::fs::write(
        &new,
        text.replace("\nexec sleep 600\n", "\ntrap 'sleep 2; exit 0' HUP TERM\nwhile :; do sleep 0.1; done\n"),
    )
    .unwrap();
    std::fs::rename(&new, &bin).unwrap();
    let task = ok(&cli(&l, None, &["task", "new", "--cwd", repo.to_str().unwrap(), "a"])).trim().to_string();
    let id = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    ready(&l, &id);
    std::thread::scope(|s| {
        let again = s.spawn(|| cli(&l, None, &["relaunch", &id]));
        until("止まらない", || view(&l, &id)["stopped"] == true || again.is_finished());
        assert!(!again.is_finished(), "{:?}", again.join());
        refused(cli(&l, None, &["task", "pause", &task]), "少し待って、もう一度頼む");
        assert!(task_json(&l, &task)["paused"].is_null());
        ok(&again.join().unwrap());
    });
    assert_eq!(view(&l, &id)["state"], "running");
    ok(&cli(&l, None, &["task", "pause", &task]));
    until("中断したのに、動いている", || view(&l, &id)["state"] != "running");
    assert!(!task_json(&l, &task)["paused"].is_null());
}

/// 実装のセッションを続きから始める用意をしているあいだに中断されたら、始めない
#[test]
fn an_agent_is_not_resumed_into_a_task_paused_while_getting_ready() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let task = ok(&cli(&l, None, &["task", "new", "--cwd", repo.to_str().unwrap(), "a"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    ready(&l, &lead);
    let id = ok(&cli(&l, Some(&lead), &["start", "claude", "--role", "implement"])).trim().to_string();
    ready(&l, &id);
    stop(&l, &id);
    let (asked, out) = (l.core.dir.join("asked"), forget(&l, &id));
    // 認証を聞かれたら、印を置いて、しばらく答えない
    std::fs::write(l.core.dir.join("auth.sh"), format!("echo x > '{}'; sleep 3\n", asked.display())).unwrap();
    std::thread::scope(|s| {
        let again = s.spawn(|| resume(&l, &id));
        until("認証を聞かない", || asked.exists());
        ok(&cli(&l, None, &["task", "pause", &task]));
        refused(again.join().unwrap(), "中断しているので、始めることも");
    });
    assert_ne!(view(&l, &id)["state"], "running");
    assert!(!out.exists(), "中断したのに、起動した");
}

/// 会話が残っていなくて始められないタスクリードでも、中断だけを解ける
#[test]
fn a_pause_can_be_ended_without_starting_the_lead() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let task = ok(&cli(&l, None, &["task", "new", "--cwd", repo.to_str().unwrap(), "a"])).trim().to_string();
    let id = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    stop(&l, &id);
    ok(&cli(&l, None, &["task", "pause", &task]));
    refused(cli(&l, None, &["task", "resume", &task]), "--no-start");
    assert!(!task_json(&l, &task)["paused"].is_null());
    ok(&cli(&l, None, &["task", "resume", &task, "--no-start"]));
    assert!(task_json(&l, &task)["paused"].is_null());
    assert_ne!(view(&l, &id)["state"], "running");
}

/// アプリの一覧のタスクに、リポジトリと、いま受け持っているチケットの題が出る
#[test]
fn the_app_shows_what_a_task_is_working_on() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let at = repo.to_str().unwrap();
    let add = |title: &str| ok(&l.cli(&["ticket", "add", title, "--cwd", at])).trim().to_string();
    let (first, next) = (add("ひとつめ"), add("ふたつめ"));
    let task = ok(&cli(&l, None, &["ticket", "start", &first, "--why", "x"])).trim().to_string();
    let titles = || {
        let all = Screen::subscribed(&l.core.dir).until("tasks", "一覧", |_| true);
        all.iter().find(|t| t["id"] == *task).unwrap()["tickets"].clone()
    };
    assert_eq!(titles(), serde_json::json!(["ひとつめ"]));
    ok(&cli(&l, None, &["ticket", "give", &next, "--to", &task, "--why", "x"]));
    let both = titles();
    assert!(both.as_array().unwrap().len() == 2 && both.to_string().contains("ふたつめ"), "{both}");
}

/// アプリから中断すると、一覧のタスクに中断中だと出て、続きから始めると消える
#[test]
fn the_app_pauses_and_resumes_a_task() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let task = ok(&cli(&l, None, &["task", "new", "--cwd", repo.to_str().unwrap(), "a"])).trim().to_string();
    let id = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    ready(&l, &id);
    let mut s = Screen::subscribed(&l.core.dir);
    // 新しくつないだ画面に、はじめに届く一覧
    let shown = |l: &Launcher| {
        let all = Screen::subscribed(&l.core.dir).until("tasks", "一覧", |_| true);
        let t = all.iter().find(|t| t["id"] == *task).unwrap();
        assert!(t["repo"].as_str().is_some_and(|r| repo.ends_with(r)) && t["tickets"].is_null(), "{t}");
        t["paused"].clone()
    };
    assert!(shown(&l).is_null());
    let r = s.ask(serde_json::json!({"op": "task_pause", "task": task, "reason": "急ぎを先に"}));
    assert_eq!(r["ok"], true, "{r}");
    until("止まらない", || view(&l, &id)["state"] != "running");
    let p = shown(&l);
    assert!(p["reason"] == "急ぎを先に" && p["at_ms"].as_u64().unwrap() > 0, "{p}");
    let path = format!("{}:{}", l.core.dir.join("bin").display(), std::env::var("PATH").unwrap());
    let own = [("PATH", path), ("HOME", std::env::var("HOME").unwrap_or_default())];
    let env: serde_json::Map<_, _> =
        own.into_iter().chain(env(&l)).map(|(k, v)| (k.to_string(), serde_json::Value::from(v))).collect();
    let r = s.ask(serde_json::json!({"op": "task_resume", "task": task, "env": env, "cols": 80, "rows": 24}));
    assert_eq!(r["ok"], true, "{r}");
    assert_eq!(view(&l, &id)["state"], "running");
    assert!(shown(&l).is_null());
}

/// 終わったタスクリードの会話を持つセッションが、もう止まっていても、タスクリードとして覚え、始めるとロールが戻る
#[test]
fn a_stopped_session_that_took_the_conversation_comes_back_as_the_lead() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let task = ok(&cli(&l, None, &["task", "new", "--cwd", repo.to_str().unwrap(), "a"])).trim().to_string();
    let old = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    ready(&l, &old);
    let talk = view(&l, &old)["conversation"].as_str().unwrap().to_string();
    // 前のバージョンで、人がペインで続けたときのように、ロールを持たせない
    let new = idle(&l, "implement");
    ok(&l.cli(&["role", &new, "none"]));
    // 前のタスクリードが動いているあいだは、替わらない
    ok(&cli(&l, Some(&new), &["conversation", &talk]));
    stop(&l, &new);
    assert_eq!(task_json(&l, &task)["lead"], *old);
    stop(&l, &old);
    until("替わらない", || task_json(&l, &task)["lead"] == *new);
    ok(&resume(&l, &new));
    assert_eq!(view(&l, &new)["role"], "lead");
}

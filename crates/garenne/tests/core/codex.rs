//! Codex のセッション

use crate::harness::*;
use std::io::Write;
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

#[test]
fn codex_session_gets_queued_nudges() {
    let mut c = start();
    // 本体を、Codex の振りを使う形で立て直す
    let bin = fake_codex(&c.dir);
    let _ = c.child.kill();
    let _ = c.child.wait();
    c.child = garenne()
        .arg("serve")
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.data())
        .env("GARENNE_CODEX_BIN", &bin)
        .env("GARENNE_USAGE_POLL_MS", "0")
        .env("GARENNE_LOAD_POLL_MS", "0")
        .env("GARENNE_NAMES_POLL_MS", "0")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_sock(&c.sock());
    // 届け出る前の知らせは積まない(積む先を知らない)
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "one"]));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!c.dir.join("codex.log").exists());
    // hook が届け出る。済んでいない知らせがあるので、ここで積む
    ok(&codex_hook(&c.dir, &bin, r#"{"session_id":"t-1","source":"startup"}"#));
    let lines = codex_log(&c.dir, 1);
    assert!(lines[0].starts_with("queue --thread=t-1 --message "), "{lines:?}");
    // 声かけには、本体が決めたセッションの ID が入る(Codex がシェルの環境を絞っても読めるように)
    assert!(lines[0].contains("GARENNE_SESSION_ID=impl-x GARENNE_CORE_SOCK="), "{lines:?}");
    // garenne は絶対パスで書く(Codex のシェルは PATH を作り直すので)
    let exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_garenne")).unwrap();
    assert!(
        lines[0].contains(&format!("GARENNE_DATA_DIR='{}' '{}' inbox", c.data().display(), exe.display())),
        "{lines:?}"
    );
    // 読まれていない知らせがあるうちに届いた知らせでは、積み増さない(1回の inbox で読める)
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "two"]));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(codex_log(&c.dir, 1).len(), 1);
    // 読んだあとに届いたら、また積む
    ok(&c.cli(Some("impl-x"), &["inbox"]));
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "three"]));
    codex_log(&c.dir, 2);
    // 読んだあとに resume で届け出直しても、済んでいない知らせが無ければ積まない
    ok(&c.cli(Some("impl-x"), &["inbox"]));
    ok(&codex_hook(&c.dir, &bin, r#"{"session_id":"t-1","source":"resume"}"#));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(codex_log(&c.dir, 2).len(), 2);
    // 積むのに失敗したら、読まれていない知らせがあっても、次の知らせで積み直す
    std::fs::write(c.dir.join("fail-once"), "").unwrap();
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "four"]));
    let deadline = Instant::now() + Duration::from_secs(60);
    while c.dir.join("fail-once").exists() {
        assert!(Instant::now() < deadline, "codex queue が呼ばれない");
        std::thread::sleep(Duration::from_millis(30));
    }
    std::thread::sleep(Duration::from_millis(300));
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "five"]));
    codex_log(&c.dir, 3);
}

#[test]
fn codex_hook_outside_garenne_does_nothing() {
    let c = start();
    // GARENNE_SESSION_ID が無ければ、何もせずに 0 で終わる
    let o = cli_at(&c.dir, None, &["codex", "session-start"], Some(r#"{"session_id":"t-1"}"#));
    ok(&o);
    // 入力が壊れていても、Codex を止めないよう 0 で終わる
    let o = cli_at(&c.dir, Some("impl-x"), &["codex", "session-start"], Some("not json"));
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("届け出られない"));
}

#[test]
fn core_starts_codex_with_hook_and_session_id() {
    let l = Launcher::new();
    let o = l.cli(&["start", "codex", "--model", "gpt-6.2-sol", "--effort", "high"]);
    ok(&o);
    let id = String::from_utf8(o.stdout).unwrap().trim().to_string();
    assert!(id.starts_with("codex-"), "{id}");
    let out = l.out("codex");
    assert!(out.iter().any(|a| a.starts_with("hooks.SessionStart=")), "{out:?}");
    assert!(out.contains(&format!("shell_environment_policy.set.GARENNE_SESSION_ID=\"{id}\"")), "{out:?}");
    let config = out.iter().find(|a| a.starts_with("mcp_servers.garenne=")).unwrap();
    let config: toml::Table = toml::from_str(config).unwrap();
    let server = &config["mcp_servers"]["garenne"];
    let exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_garenne")).unwrap();
    assert_eq!(server["command"].as_str(), exe.to_str());
    assert_eq!(server["args"][0].as_str(), Some("mcp"));
    let vars = server["env_vars"].as_array().unwrap();
    for name in ["GARENNE_SESSION_ID", "GARENNE_CORE_SOCK", "GARENNE_DATA_DIR"] {
        assert!(vars.iter().any(|s| s.as_str() == Some(name)));
    }
    assert!(out.contains(&"model_reasoning_effort=\"high\"".to_string()), "{out:?}");
    assert!(!out.contains(&"--".to_string()), "プロンプトが無いのに -- がある: {out:?}");
    ok(&l.cli(&["stop", &id]));
}

#[test]
fn codex_desk_gets_summary_in_hook_instead_of_queue() {
    let l = Launcher::with_codex_queue();
    let dir = l.core.dir.clone();
    let desk = ok(&l.cli(&["start", "codex", "--role", "desk"])).trim().to_string();
    let hook = |args: &[&str], input: &str| -> Output {
        let mut c = garenne();
        c.args(args)
            .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
            .env("GARENNE_DATA_DIR", dir.join("data"))
            .env("GARENNE_SESSION_ID", &desk)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    };
    let submit = || -> String {
        let o = hook(&["codex", "hook", "user-prompt-submit"], r#"{"prompt":"やあ"}"#);
        ok(&o).trim().to_string()
    };
    // 届け出る前に知らせが届き、届け出ても、窓口には積まない
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "--kind", "report", "ユーザーは承認済み"]));
    ok(&hook(&["codex", "session-start"], r#"{"session_id":"t-d","source":"startup"}"#));
    ok(&l.cli_as(Some("lead"), &["notify", "--to", &desk, "--kind", "question", "どうする"]));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!dir.join("codex.log").exists(), "メインエージェントに積んだ");
    // 人の送信の hook で、要約を添える。本文は入れない
    let out = submit();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
    let text = v["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(text.contains("impl-a から report 1 件、lead から question 1 件"), "{text}");
    assert!(!text.contains("承認済み"), "{text}");
    // 新しく届いていなければ、添え直さない
    assert_eq!(submit(), "");
    // 新しく届いたら、また添える
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "x"]));
    assert!(submit().contains("3 件"));
    // 窓口から外れたら、済んでいない知らせが残っているので、すぐ積む。要約は添えない
    ok(&l.cli(&["role", &desk, "none"]));
    assert!(codex_log(&dir, 1)[0].starts_with("queue --thread=t-d "));
    // 積んでいる最中に届いた知らせでは積み増さないので、積み終わるのを待つ(振りが書いてから、本体が終わりを受けるまで)
    std::thread::sleep(Duration::from_millis(500));
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "y"]));
    assert_eq!(submit(), "");
    // 読んだあとに届いたら、前のとおり積む
    ok(&l.cli_as(Some(&desk), &["inbox"]));
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "z"]));
    codex_log(&dir, 2);
    // 窓口に戻したあとは、読まれていない知らせが無い状態から届いても積まない
    ok(&l.cli_as(Some(&desk), &["inbox"]));
    ok(&l.cli(&["role", &desk, "desk"]));
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "w"]));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(codex_log(&dir, 2).len(), 2);
}

/// 権限の要る操作の hook が、道具 `tools` の順に来たあと、セッションの様子が `want` になるのを待って返す。`reviewer` は、Codex が会話の記録に書く、審査する側
fn after_requests_reviewed_by(reviewer: &str, tools: &[&str], want: &str) -> serde_json::Value {
    let l = Launcher::new();
    let log = l.core.dir.join("rollout.jsonl");
    let set = serde_json::json!({"turn_id": "t", "approval_policy": "on-request", "approvals_reviewer": reviewer});
    let ctx = serde_json::json!({"type": "turn_context", "payload": set});
    std::fs::write(&log, format!("{ctx}\n")).unwrap();
    for (i, tool) in tools.iter().enumerate() {
        let input = serde_json::json!({
            "hook_event_name": "PermissionRequest", "turn_id": "t", "transcript_path": log,
            "tool_name": tool, "tool_input": {"command": "gh pr checks --watch"},
        });
        let n = if i == 0 { String::new() } else { i.to_string() };
        std::fs::write(l.core.dir.join(format!("permission.json{n}")), input.to_string()).unwrap();
    }
    let id = ok(&l.cli(&["start", "codex"])).trim().to_string();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !l.core.dir.join("hooks-sent").exists() {
        assert!(Instant::now() < deadline, "hook を送り終えない: {}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    // 持ち手は、変わったことを少しまとめてから本体に流すので、追いつくのを待ってから読む
    std::thread::sleep(Duration::from_millis(500));
    loop {
        let a = l.sessions().into_iter().find(|s| s["id"] == id.as_str()).unwrap()["activity"].clone();
        if a["state"] == want {
            return a;
        }
        assert!(Instant::now() < deadline, "{want} にならない: {a}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_request_reviewed_by_codex_itself_is_not_waiting() {
    after_requests_reviewed_by("auto_review", &["Bash"], "working");
    // 並んで動く別の道具が人を待っていれば、それは消さない
    after_requests_reviewed_by("auto_review", &["mcp__x__y", "Bash"], "blocked");
}

#[test]
fn a_request_a_person_reviews_is_waiting() {
    let a = after_requests_reviewed_by("user", &["Bash"], "blocked");
    assert_eq!(a["kind"], "permission", "{a}");
    assert_eq!(a["msg"], "Bash: gh pr checks --watch");
}

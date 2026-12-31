//! 本物の標準入出力と本体を通して、CLI と同じ権限で届くかを見る。

use crate::harness::*;
use serde_json::{Value, json};

fn call(l: &Launcher, session: Option<&str>, name: &str, args: Value) -> Value {
    call_with(l, session, name, args, &[])
}

fn call_with(l: &Launcher, session: Option<&str>, name: &str, args: Value, env: &[(&str, &str)]) -> Value {
    let input = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":"call","method":"tools/call","params":{"name":name,"arguments":args}}),
    ]
    .map(|v| v.to_string())
    .join("\n")
        + "\n";
    let path = l.core.dir.join("mcp-input");
    std::fs::write(&path, input).unwrap();
    let out = ok(&l.cli_input(session, &["mcp"], env, std::fs::File::open(path).unwrap()));
    let replies: Vec<Value> = out.lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    assert_eq!(replies.len(), 3, "{out}");
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.is_empty(), session.is_none());
    assert_eq!(replies[2]["id"], "call");
    replies[2]["result"].clone()
}

fn success(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn question() -> Value {
    json!({"question":"図の色は？","choices":[{"name":"赤","effect":"目立つ"},{"name":"青","effect":"印刷で濃い"}],"background":"印刷すると青のほうが濃い","blocks":"図の仕上げ"})
}

#[test]
fn a_question_reaches_the_human() {
    let l = Launcher::new();
    let me = ok(&l.cli(&["start", "claude", "--role", "none"]));
    let me = me.trim();
    let mut screen = Screen::subscribed(&l.core.dir);
    let res = success(call(&l, Some(me), "ask_human", question()));
    let asks = screen.asks_until("人への質問", |a| a.len() == 1);
    assert_eq!(asks[0]["id"], res["asks"][0]["id"]);
    assert_eq!(asks[0]["from"], me);
    assert_eq!(asks[0]["human"], true);
    assert_eq!(asks[0]["question"], question()["question"]);
}

#[test]
fn refuses_like_the_cli() {
    let l = Launcher::new();
    let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
    let task = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "図"]));
    let task = task.trim();
    let me = ok(&l.cli(&["start", "claude", "--role", "implement"]));
    let me = me.trim();
    let cases = [
        (
            me,
            vec!["notify", "--up", "--kind", "info", " "],
            "notify_desk",
            json!({"kind":"info","body":" "}),
            "本文が空",
        ),
        (
            me,
            vec!["task", "pr", "plan", "--task", task, "--last", "よそから"],
            "plan_pr",
            json!({"task":task,"action":{"kind":"add","title":"よそから","more":false}}),
            "タスクリード",
        ),
        (
            me,
            vec!["task", "pr", "drop", "--task", task, "1"],
            "plan_pr",
            json!({"task":task,"action":{"kind":"drop","n":1}}),
            "タスクリード",
        ),
        (
            me,
            vec!["task", "flow", "done", "--task", task, "1"],
            "finish_step",
            json!({"task":task,"run":1}),
            "タスクリード",
        ),
        (
            me,
            vec!["notify", "--up", "--kind", "report", "報告"],
            "notify_desk",
            json!({"kind":"report","body":"報告"}),
            "上に送る先",
        ),
        (
            "claude-zzzzzz",
            vec![
                "ask",
                "図の色は？",
                "--option",
                "赤",
                "赤になる",
                "--option",
                "青",
                "青になる",
                "--background",
                "印刷すると青のほうが濃い",
                "--blocks",
                "図の仕上げ",
            ],
            "ask_human",
            question(),
            "動いているセッションでない",
        ),
        (
            me,
            vec!["ask", "色", "--option", "赤", "赤になる", "--background", "図", "--blocks", "印刷"],
            "ask_human",
            json!({"question":"色","choices":[{"name":"赤","effect":"目立つ"}],"background":"図","blocks":"印刷"}),
            "2〜8",
        ),
    ];
    for (who, cli, tool, args, reason) in cases {
        let o = l.cli_as(Some(who), &cli);
        assert!(!o.status.success(), "{cli:?}");
        let msg = String::from_utf8(o.stderr).unwrap();
        assert!(msg.contains(reason), "{cli:?}: {msg}");
        let r = call(&l, Some(who), tool, args);
        assert_eq!(r["isError"], true, "{cli:?}: {r}");
        assert_eq!(r["content"][0]["text"], msg.trim().strip_prefix("garenne: ").unwrap(), "{cli:?}");
    }
}

#[test]
fn calls_are_recorded_as_tools() {
    let mut l = Launcher::new();
    let me = ok(&l.cli(&["start", "codex", "--role", "none"]));
    let me = me.trim();
    let asked = success(call(&l, Some(me), "ask_human", question()));
    assert_eq!(asked["tool_recorded"], true);
    l.crash();
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).open(l.core.data().join("calls.jsonl")).unwrap().write_all(b"{").unwrap();
    l.restart();
    let cli =
        ok(&l.cli_as(Some(me), &["ask", "形は？", "--option", "丸", "丸になる", "--option", "三角", "三角になる"]));
    let log = std::fs::read_to_string(l.core.data().join("calls.jsonl")).unwrap();
    assert!(!log.contains("印刷") && !log.contains("三角"));
    let rows: Vec<Value> =
        log.lines().map(|s| serde_json::from_str::<Value>(s).unwrap()).filter(|r| r["op"] == "ask").collect();
    assert_eq!(rows.len(), 2);
    for row in &rows {
        assert_eq!(row["from"], me);
        assert_eq!(row["ok"], true);
    }
    assert_eq!(rows[0]["via"], "mcp");
    assert_eq!(rows[0]["ask"], asked["asks"][0]["id"]);
    assert_eq!(rows[1]["via"], "cli");
    assert_eq!(rows[1]["ask"], cli.trim());
}

#[test]
fn cannot_supply_human_authority_or_session() {
    let l = Launcher::new();
    let me = ok(&l.cli(&["start", "claude", "--role", "none"]));
    assert_eq!(call(&l, None, "ask_human", question())["isError"], true);
    for key in ["from", "human", "anyway", "said"] {
        let mut args = question();
        args[key] = json!("x");
        let r = call(&l, Some(me.trim()), "ask_human", args);
        assert_eq!(r["isError"], true);
        assert!(r["content"][0]["text"].as_str().unwrap().contains(key));
    }
    assert!(!l.core.data().join("calls.jsonl").exists());
}

#[test]
fn notices_go_up_and_inbox_marks_them_read() {
    let l = Launcher::new();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"]));
    let me = ok(&l.cli(&["start", "codex", "--role", "implement"]));
    let r = success(call(&l, Some(me.trim()), "notify_desk", json!({"kind":"report","body":"確認済み"})));
    assert_eq!(r["session"], desk.trim());
    let read = |args| success(call(&l, Some(desk.trim()), "read_inbox", args));
    let r = read(json!({}));
    assert_eq!(r["notices"][0]["body"], "確認済み");
    assert_eq!(r["notices"][0]["from"], me.trim());
    // 返答が途中で切れても読める。途中で届いた長い知らせと、その次の知らせは済ませない
    let body = "長い文📖".repeat(1000);
    ok(&l.cli(&["notify", "--to", desk.trim(), &body]));
    ok(&l.cli(&["notify", "--to", desk.trim(), "最後"]));
    let again = read(json!({}));
    assert_eq!(again["notices"], r["notices"]);
    assert_eq!(again["ack"], 1);
    let mut page = read(json!({"ack":again["ack"]}));
    let mut seen = String::new();
    for _ in 0..10 {
        seen.push_str(page["notices"][0]["body"].as_str().unwrap());
        if page["next"].is_null() {
            break;
        }
        assert!(page["ack"].is_null());
        page = read(json!({"next":page["next"]}));
    }
    assert_eq!(seen, body);
    assert_eq!(page["notices"][1]["body"], "最後");
    assert_eq!(page["ack"], 3);
    assert_eq!(read(json!({"ack":page["ack"]}))["notices"], json!([]));
}

#[test]
fn tickets_are_candidates_and_show_returns_only_the_requested_one() {
    let l = Launcher::new();
    git_in(&l.core.dir, &["init", "--quiet", "-b", "main"]);
    let me = ok(&l.cli(&["start", "claude", "--role", "implement"]));
    let run = |name, args| success(call(&l, Some(me.trim()), name, args));
    let bad = call(&l, Some(me.trim()), "add_ticket", json!({"title":"不可","body":"x\0y"}));
    assert_eq!(bad["isError"], true);
    assert_eq!(bad["content"][0]["text"], "説明に、NUL が入っている");
    let one = run("add_ticket", json!({"title":"図","body":"色を決める"}));
    let id = &one["tickets"][0]["id"];
    assert_eq!(one["tickets"][0]["state"], "candidate");
    run("add_ticket", json!({"title":"表","body":"幅を決める"}));
    assert_eq!(run("list_tickets", json!({}))["tickets"].as_array().unwrap().len(), 2);
    let shown = run("show_ticket", json!({"id":id}));
    assert_eq!(shown["tickets"].as_array().unwrap().len(), 1);
    assert_eq!(shown["tickets"][0]["id"], *id);
    let refused = call(&l, Some(me.trim()), "finish_ticket", json!({"id":id,"why":"確認した"}));
    assert_eq!(refused["isError"], true);
    assert_eq!(run("show_ticket", json!({"id":id}))["tickets"][0]["state"], "candidate");
}

#[test]
fn an_older_core_that_drops_a_field_is_not_a_success() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::process::Stdio;
    let l = Launcher::new();
    let path = l.core.dir.join("old.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        for (mut stream, _) in std::iter::from_fn(|| listener.accept().ok()).take(2) {
            let mut line = String::new();
            BufReader::new(&stream).read_line(&mut line).unwrap();
            let op: Value = serde_json::from_str(&line).unwrap();
            let reply = if op["op"] == "ask" {
                json!({"ok":true,"asks":[{"id":"q-old","question":"図の色は？","choices":[],"background":"印刷すると青のほうが濃い"}]})
            } else {
                json!({"ok":true,"session":"desk"})
            };
            writeln!(stream, "{reply}").unwrap();
        }
    });
    let mut child = garenne()
        .env("GARENNE_CORE_SOCK", path)
        .env("GARENNE_DATA_DIR", l.core.data())
        .env("GARENNE_SESSION_ID", "impl")
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", json!({"jsonrpc":"2.0","id":0,"method":"initialize"})).unwrap();
    for (id, name, args) in
        [(1, "ask_human", question()), (2, "notify_desk", json!({"body":"報告","kind":"info","ticket":"tk-old"}))]
    {
        writeln!(
            input,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
        )
        .unwrap();
    }
    drop(input);
    let out = ok(&child.wait_with_output().unwrap());
    server.join().unwrap();
    let replies: Vec<Value> = out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    for (i, field) in [(1, "blocks"), (2, "ticket")] {
        let r = &replies[i]["result"];
        assert_eq!(r["isError"], true, "{field} が伝わらないまま成功した");
        assert!(r["content"][0]["text"].as_str().unwrap().contains(field), "{r}");
    }
}

#[test]
fn the_ticket_list_has_no_bodies() {
    let l = Launcher::new();
    git_in(&l.core.dir, &["init", "--quiet", "-b", "main"]);
    let me = ok(&l.cli(&["start", "claude", "--role", "implement"]));
    let run = |name, args| success(call(&l, Some(me.trim()), name, args));
    let added = run("add_ticket", json!({"title":"図","body":"一覧に出さない長い説明","short":"色"}));
    let id = &added["tickets"][0]["id"];
    ok(&l.cli(&["ticket", "pick", id.as_str().unwrap()]));
    let list = run("list_tickets", json!({}));
    let t = &list["tickets"][0];
    assert!(t.get("body").is_none() && t.get("moves").is_none(), "一覧に本文か経緯が残った");
    for k in ["id", "title", "short", "state", "priority", "assignee", "after"] {
        assert!(t.get(k).is_some(), "{k}: {t}");
    }
    let show = run("show_ticket", json!({"id":id}));
    assert_eq!(show["tickets"][0]["body"], "一覧に出さない長い説明");
    assert!(!show["tickets"][0]["moves"].as_array().unwrap().is_empty());
}

#[test]
fn looking_up_names_does_not_count_as_another_command() {
    let l = Launcher::new();
    git_in(&l.core.dir, &["init", "--quiet", "-b", "main"]);
    let id = ok(&l.cli(&["ticket", "add", "図"]));
    ok(&l.cli(&["ticket", "list"]));
    ok(&l.cli(&["ticket", "show", id.trim()]));
    ok(&l.cli(&["ticket", "leads"]));
    let log = std::fs::read_to_string(l.core.data().join("calls.jsonl")).unwrap();
    let count = log
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .filter(|r| r["op"] == "ticket_list" && r["via"] == "cli")
        .count();
    assert_eq!(count, 2, "{log}");
}

#[test]
fn a_permission_is_asked_in_the_fixed_form() {
    let l = Launcher::new();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"]));
    let desk = desk.trim();
    let full = json!({"target":"古いブランチ","question":"古いブランチを消していいですか?","reasons":["消すこと"],"if_yes":"消す","if_no":"残す",
                      "silence":"wait","change":"一覧が短くなる","harm":"無い","problem":"一覧が長い"});
    // 本体が、CLI と同じわけで断る(空の項目・表に無い理由)
    for (k, v, why) in [("harm", json!(" "), "困ること"), ("reasons", json!(["念のため"]), "念のため")] {
        let mut args = full.clone();
        args[k] = v;
        let r = call(&l, Some(desk), "ask_permission", args);
        assert!(r["isError"] == true && r["content"][0]["text"].as_str().unwrap().contains(why), "{r}");
    }
    let res = success(call(&l, Some(desk), "ask_permission", full));
    let text = res["text"].as_str().unwrap();
    assert!(text.contains("- 課題:一覧が長い") && text.starts_with("古いブランチを消していいですか?"), "{text}");
    let asks: Value = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
    assert_eq!((asks.as_array().unwrap().len(), &asks[0]["id"]), (1, &res["ask"]));
    // CLI で出し直しても、同じ文
    assert_eq!(ok(&l.cli_as(Some(desk), &["ask", "permit", "--show"])).trim(), text);
    let calls = std::fs::read_to_string(l.core.data().join("calls.jsonl")).unwrap();
    assert!(calls.lines().any(|c| c.contains("ask_permit") && c.contains(res["ask"].as_str().unwrap())), "{calls}");
}

#[test]
fn a_session_starts_in_an_environment() {
    let l = Launcher::new();
    let me = ok(&l.cli(&["start", "claude", "--role", "none"]));
    let me = me.trim();
    let dir = l.core.dir.join("config/garenne");
    std::fs::create_dir_all(&dir).unwrap();
    let text = "[environment.box]\nkind = \"codex-cloud\"\nrepo = \"me/tool\"\nid = \"dummy\"\n";
    std::fs::write(dir.join("environments.toml"), text).unwrap();
    let all = success(call(&l, Some(me), "list_environments", json!({})));
    assert_eq!(all["environments"][1], json!({"name":"box", "kind":"Codex のクラウド", "repo":"me/tool"}));
    assert!(!all.to_string().contains("dummy"));
    let bad = call(&l, Some(me), "start_session", json!({"environment":"nai", "prompt":"直して"}));
    assert_eq!(bad["isError"], true);
    let res = success(call(&l, Some(me), "start_session", json!({"environment":"box", "prompt":"直して"})));
    let id = res["session"].as_str().unwrap();
    let out = l.out_of("codex", id);
    assert_eq!(out[..3], ["--cloud", "--env", "dummy"]);
    assert_eq!((&res["tool_recorded"], &res["hint"]), (&json!(true), &Value::Null), "{res}");
    assert_eq!(l.sessions().len(), 2);
}

/// シェルのペインの Codex は、PATH は渡すが、ラッパーの場所を指す変数は MCP に渡さない
#[test]
fn a_pane_wrapper_on_the_path_is_not_used() {
    let l = Launcher::new();
    let me = ok(&l.cli(&["start", "codex", "--role", "none"]));
    let wrap = l.core.data().join("wrap/bin");
    std::fs::create_dir_all(&wrap).unwrap();
    let claude = wrap.join("claude");
    let real = l.core.dir.join("bin/claude");
    let body = format!("#!/bin/sh\nunset GARENNE_SESSION_ID\nexec '{}' \"$@\"\n", real.display());
    std::fs::write(&claude, body).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}:{}", wrap.display(), l.core.dir.join("bin").display(), std::env::var("PATH").unwrap());
    let args = json!({"environment":"here", "agent":"claude", "prompt":"直して"});
    let res = success(call_with(&l, Some(me.trim()), "start_session", args, &[("PATH", &path)]));
    let id = res["session"].as_str().unwrap();
    assert!(l.out_of("claude", id).contains(&format!("ENV GARENNE_SESSION_ID={id}")));
}

//! 本物の標準入出力と本体を通して、CLI と同じ権限で届くかを見る。

use crate::harness::*;
use serde_json::{Value, json};

fn call(l: &Launcher, session: Option<&str>, name: &str, args: Value) -> Value {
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
    let out = ok(&l.cli_from(session, &["mcp"], std::fs::File::open(path).unwrap()));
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
    json!({"question":"図の色は？","choices":["赤","青"],"background":"印刷すると青のほうが濃い","blocks":"図の仕上げ"})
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
            "リード",
        ),
        (
            me,
            vec!["task", "pr", "drop", "--task", task, "1"],
            "plan_pr",
            json!({"task":task,"action":{"kind":"drop","n":1}}),
            "リード",
        ),
        (me, vec!["task", "flow", "done", "--task", task, "1"], "finish_step", json!({"task":task,"run":1}), "リード"),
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
                "--choice",
                "赤",
                "--choice",
                "青",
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
            vec!["ask", "色", "--choice", "赤", "--background", "図", "--blocks", "印刷"],
            "ask_human",
            json!({"question":"色","choices":["赤"],"background":"図","blocks":"印刷"}),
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
    let l = Launcher::new();
    let me = ok(&l.cli(&["start", "codex", "--role", "none"]));
    let me = me.trim();
    let asked = success(call(&l, Some(me), "ask_human", question()));
    let cli = ok(&l.cli_as(Some(me), &["ask", "形は？", "--choice", "丸", "--choice", "三角"]));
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
    let read = || success(call(&l, Some(desk.trim()), "read_inbox", json!({})));
    let r = read();
    assert_eq!(r["notices"][0]["body"], "確認済み");
    assert_eq!(r["notices"][0]["from"], me.trim());
    assert_eq!(read()["notices"], json!([]));
}

#[test]
fn tickets_are_candidates_and_show_returns_only_the_requested_one() {
    let l = Launcher::new();
    git_in(&l.core.dir, &["init", "--quiet", "-b", "main"]);
    let me = ok(&l.cli(&["start", "claude", "--role", "implement"]));
    let run = |name, args| success(call(&l, Some(me.trim()), name, args));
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

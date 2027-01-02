//! 役

use crate::harness::*;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

#[test]
fn core_sets_roles_from_the_human_only() {
    let l = Launcher::new();
    let start = || ok(&l.cli(&["start", "claude"])).trim().to_string();
    let (a, b) = (start(), start());
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    ok(&l.cli(&["role", &a, "desk"]));
    ok(&l.cli(&["role", &b, "lead"]));
    assert_eq!(role(&a), "desk");
    assert_eq!(role(&b), "lead");
    // 窓口は1つだけ。b に付けると a から外れ、そう知らせる
    let o = l.cli(&["role", &b, "desk"]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains(&format!("{a} はメインエージェントでなくなった")), "{o:?}");
    assert_eq!(role(&a), serde_json::Value::Null);
    assert_eq!(role(&b), "desk");
    // 一覧の文字の形にも出る
    let text = ok(&l.cli(&["sessions"]));
    assert!(text.lines().any(|line| line.starts_with(&format!("{b}\tclaude\tdesk\t"))), "{text}");
    // 窓口でないエージェントの中からは変えられない
    assert!(!l.core.cli(Some(&a), &["role", &a, "desk"]).status.success());
    // 本体が立てたものに、あとからレビューの役は付けられない(読むだけで立て直せないので)。知らない ID も断る
    let o = l.cli(&["role", &a, "review", "--relaunch"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("--role review"), "{o:?}");
    assert!(!l.cli(&["role", "claude-zzzzzz", "lead"]).status.success());
    // 外せる。止めると役も外れる
    ok(&l.cli(&["role", &b, "none"]));
    assert_eq!(role(&b), serde_json::Value::Null);
    ok(&l.cli(&["role", &a, "implement"]));
    ok(&l.cli(&["stop", &a]));
    assert_eq!(role(&a), serde_json::Value::Null);
    assert!(!l.cli(&["role", &a, "lead"]).status.success());

    // 自分で終わったエージェントからは、一覧を出すときに役が外れ、もう付けられない
    let c = ok(&l.cli(&["start", "claude", "--", "exit-soon"])).trim().to_string();
    ok(&l.cli(&["role", &c, "lead"]));
    let deadline = Instant::now() + Duration::from_secs(60);
    while l.sessions().into_iter().find(|s| s["id"] == c.as_str()).unwrap()["state"] != "exited" {
        assert!(Instant::now() < deadline, "終わらない");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(role(&c), serde_json::Value::Null);
    let o = l.cli(&["role", &c, "desk"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("動いていない"), "{o:?}");
}

#[test]
fn core_gives_roles_at_start() {
    let l = Launcher::new();
    let start = |args: &[&str]| {
        let o = l.cli(&[&["start", "claude"], args].concat());
        (ok(&o).trim().to_string(), String::from_utf8_lossy(&o.stderr).into_owned())
    };
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    // 役を指さずに人が立てた最初のものは窓口。動いている窓口があれば、次は役なし
    let (a, err) = start(&[]);
    assert_eq!(role(&a), "desk", "{err}");
    assert!(err.contains("の役は desk"), "{err}");
    let (b, _) = start(&[]);
    assert_eq!(role(&b), serde_json::Value::Null);
    // 指せばその役。窓口を指せば移る
    let (c, _) = start(&["--role", "lead"]);
    assert_eq!(role(&c), "lead");
    let (d, err) = start(&["--role", "desk"]);
    assert!(err.contains(&format!("{a} はメインエージェントでなくなった")), "{err}");
    assert_eq!((role(&a), role(&d)), (serde_json::Value::Null, "desk".into()));
    // 窓口が止まれば、次に役を指さずに立てたものが窓口になる。none なら付けない
    ok(&l.cli(&["stop", &d]));
    let (e, _) = start(&["--role", "none"]);
    assert_eq!(role(&e), serde_json::Value::Null);
    let (f, _) = start(&[]);
    assert_eq!(role(&f), "desk");
    // エージェントの中から立てたものは、指さなければ役なしで、窓口は指せない
    ok(&l.cli(&["stop", &f]));
    let g = ok(&l.cli_as(Some(&c), &["start", "claude"])).trim().to_string();
    assert_eq!(role(&g), serde_json::Value::Null);
    assert!(!l.cli_as(Some(&c), &["start", "claude", "--role", "desk"]).status.success());
    let h = ok(&l.cli_as(Some(&c), &["start", "claude", "--role", "implement"])).trim().to_string();
    assert_eq!(role(&h), "implement");
}

#[test]
fn core_clears_the_role_when_the_agent_ends_without_listing() {
    let l = Launcher::new();
    let c = ok(&l.cli(&["start", "claude", "--role", "lead", "--", "exit-soon"])).trim().to_string();
    // 一覧を出さなくても、持ち手の見張りで終わりを知り、役を外して記録する
    let log = l.core.dir.join("data/sessions.jsonl");
    let cleared = || {
        std::fs::read_to_string(&log).unwrap_or_default().lines().any(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
            // 終わって外れた役は、resume で戻せるよう lapsed として記録する
            v["t"] == "lapsed" && v["id"] == c.as_str()
        })
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while !cleared() {
        assert!(Instant::now() < deadline, "役が外れない: {}", std::fs::read_to_string(&log).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(100));
    }
    // 一覧でも、終わって役が無い
    let s = l.sessions().into_iter().find(|s| s["id"] == c.as_str()).unwrap();
    assert_eq!((s["state"].as_str(), s["role"].is_null()), (Some("exited"), true));
}

#[test]
fn desk_sets_lead_and_implement_but_not_desk() {
    let l = Launcher::new();
    let start = || ok(&l.cli(&["start", "claude"])).trim().to_string();
    let (desk, b, c) = (start(), start(), start());
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    let as_ = |me: &str, args: &[&str]| l.cli_as(Some(me), args);
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    ok(&l.cli(&["role", &desk, "desk"]));
    // 窓口は、ほかのセッションのリード・実装を付け外しできる
    ok(&as_(&desk, &["role", &b, "lead"]));
    ok(&as_(&desk, &["role", &c, "implement"]));
    assert_eq!((role(&b), role(&c)), (serde_json::json!("lead"), serde_json::json!("implement")));
    ok(&as_(&desk, &["role", &c, "none"]));
    assert_eq!(role(&c), serde_json::Value::Null);
    // 窓口を付ける・移すのは人だけ
    let o = as_(&desk, &["role", &b, "desk"]);
    assert!(err(&o).contains("メインエージェントは人が付ける"), "{o:?}");
    assert_eq!(role(&desk), "desk");
    // 自分の役は変えられない(窓口を外すのも人だけ)
    let o = as_(&desk, &["role", &desk, "none"]);
    assert!(err(&o).contains("自分の役"), "{o:?}");
    // 窓口でないセッションは変えられない(リードは、自分のタスクの中のセッションだけ)
    let o = as_(&b, &["role", &c, "implement"]);
    assert!(err(&o).contains("自分のタスクの中"), "{o:?}");
    let o = as_(&c, &["role", &b, "implement"]);
    assert!(err(&o).contains("そのタスクのタスクリードだけ"), "{o:?}");
    // 窓口のセッションの役は、ほかからは外せない(人が窓口を b に移したあと、元の窓口から b を外そうとする)
    ok(&l.cli(&["role", &b, "desk"]));
    let o = as_(&desk, &["role", &b, "none"]);
    assert!(!o.status.success(), "{o:?}");
    assert_eq!(role(&b), "desk");
}

#[test]
fn review_role_relaunches_a_pane_agent_read_only() {
    use garenne::proto::{Op, Request};
    let l = Launcher::new();
    let dir = l.core.dir.clone();
    let core_sock = dir.join("core.sock");
    let pty_sock = dir.join("pty.sock");
    ok(&l.cli(&["start", "claude", "--role", "none"]));
    let shell = || -> String {
        let req = garenne_pty::proto::Request {
            v: garenne_pty::proto::VERSION,
            op: garenne_pty::proto::Op::Spawn {
                cmd: vec!["sleep".into(), "600".into()],
                cwd: Some(dir.to_string_lossy().into()),
                env: None,
                cols: 80,
                rows: 24,
                status_token: None,
            },
        };
        let v = raw(&pty_sock, &req);
        assert_eq!(v["ok"], true, "{v}");
        v["id"].as_str().unwrap().to_string()
    };
    // ラッパーの振り:SIGUSR1 を受けたら印のファイルに書く
    let usr1 = dir.join("usr1");
    // テストが途中で落ちても止める(残ると、出力の管を持ったままになり、nix のビルドが終わらない)
    struct Wrapper(std::process::Child);
    impl Drop for Wrapper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let wrapper = Wrapper(
        Command::new("sh")
            .arg("-c")
            .arg(format!("trap 'echo usr1 >> {}' USR1; while :; do sleep 0.1; done", usr1.display()))
            .spawn()
            .unwrap(),
    );
    let n = std::cell::Cell::new(0u32);
    let token = |n: u32| format!("{:032x}", n + 100);
    // mod の振り:エージェントが待っている(idle)と、持ち手に送る。本体は持ち手の一覧の写しをあとから受けるので、
    // 本体の一覧に idle が出るまで待つ(写しが追いつく前に頼むと、idle と分からずに断られる)
    let idle = |id: &str| {
        let req = garenne_pty::proto::Request {
            v: garenne_pty::proto::VERSION,
            op: garenne_pty::proto::Op::Status {
                token: token(n.get()),
                status: garenne_pty::proto::AgentStatus { state: "idle".into(), ..Default::default() },
            },
        };
        assert_eq!(raw(&pty_sock, &req)["ok"], true);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !l.sessions().iter().any(|s| s["id"] == id && s["activity"]["state"] == "idle") {
            assert!(Instant::now() < deadline, "本体の一覧に idle が出ない: {id}");
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let adopt = |pty: &str, resume: Option<&str>, relaunch: bool| -> serde_json::Value {
        n.set(n.get() + 1);
        let req = Request {
            v: garenne::proto::VERSION,
            from: None,
            data: None,
            from_dir: None,
            via: Default::default(),
            op: Op::Adopt {
                agent: garenne::session::Agent::Claude,
                pty: pty.into(),
                pty_sock: pty_sock.to_string_lossy().into(),
                cwd: dir.to_string_lossy().into(),
                codex_home: None,
                token: token(n.get()),
                wrapper_pid: Some(wrapper.0.id()),
                resume: resume.map(String::from),
                relaunch,
            },
        };
        let v = raw(&core_sock, &req);
        assert_eq!(v["ok"], true, "{v}");
        v
    };
    let as_session = |id: &str, op: Op| {
        raw(
            &core_sock,
            &Request {
                v: garenne::proto::VERSION,
                from: Some(id.into()),
                data: None,
                from_dir: None,
                via: Default::default(),
                op,
            },
        )
    };
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();

    let p1 = shell();
    let a = adopt(&p1, None, true)["session"].as_str().unwrap().to_string();
    // 立て直すことを、人が確かめてから頼む
    let o = l.cli(&["role", &a, "review"]);
    assert!(err(&o).contains("--relaunch"), "{o:?}");
    // 会話の ID が無ければ、立て直せない
    let o = l.cli(&["role", &a, "review", "--relaunch"]);
    assert!(err(&o).contains("会話の ID"), "{o:?}");
    ok(&l.cli_as(Some(&a), &["conversation", "conv-r"]));
    // 待っている(idle)と分からなければ、立て直さない
    let o = l.cli(&["role", &a, "review", "--relaunch"]);
    assert!(err(&o).contains("idle"), "{o:?}");
    idle(&a);
    // セッションの中からは頼めない(窓口でも)
    let d = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let o = l.cli_as(Some(&d), &["role", &a, "review", "--relaunch"]);
    assert!(err(&o).contains("人が頼む"), "{o:?}");
    // 頼むと、ラッパーに SIGUSR1 を送り、役は立て直したときに付く
    let o = l.cli(&["role", &a, "review", "--relaunch"]);
    assert!(err(&o).contains("立て直しを頼んだ"), "{o:?}");
    assert_eq!(role(&a), serde_json::Value::Null);
    // 済む前に重ねて頼むと断る(前の立て直しが、後の頼みを使い切らないように)
    let o = l.cli(&["role", &a, "none", "--relaunch"]);
    assert!(err(&o).contains("立て直しの途中"), "{o:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !usr1.exists() {
        assert!(Instant::now() < deadline, "SIGUSR1 が届かない");
        std::thread::sleep(Duration::from_millis(30));
    }
    // 起動し直すときに、そのときインストールしてある、新しいロールの手順を渡す
    ok(&l.cli(&["skill", "install"]));
    let v = as_session(&a, Op::Relaunch);
    assert_eq!(v["ok"], true, "{v}");
    let args: Vec<String> = serde_json::from_value(v["args"].clone()).unwrap();
    let i = args.iter().position(|x| x == "--resume").unwrap();
    assert_eq!(args[i + 1], "conv-r");
    let i = args.iter().position(|x| x == "--tools").unwrap();
    assert_eq!(args[i + 1], "Read,Grep,Glob");
    assert!(args.windows(2).any(|a| a == ["--disallowedTools", "mcp__*"]));
    assert!(args.contains(&"--plugin-dir".to_string()), "{args:?}");
    assert!(args.iter().any(|a| a.contains("/presets/") && a.ends_with("/review")), "{args:?}");
    assert_eq!(role(&a), "review");
    // 頼みは一度きり
    assert_eq!(as_session(&a, Op::Relaunch)["ok"], false);
    // 止めたエージェントの idle は消えるので、新しいエージェントが知らせるまで、次の立て直しは通らない
    let o = l.cli(&["role", &a, "none", "--relaunch"]);
    assert!(err(&o).contains("idle"), "{o:?}");
    idle(&a);

    // 読むだけの役は、mod が中身を渡したあとに、渡した分まで済ませる
    ok(&l.cli(&["notify", "--to-role", "review", "1 件目"]));
    ok(&l.cli(&["notify", "--to", &a, "2 件目"]));
    ok(&l.cli_as(Some(&a), &["inbox", "--ack", "1"]));
    let peek: Vec<serde_json::Value> =
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", &a, "--json"]))).unwrap();
    assert_eq!(peek.iter().map(|n| n["body"].as_str().unwrap()).collect::<Vec<_>>(), ["2 件目"]);
    // mod が読む形:渡し終えた位置から、上限のバイト数まで。1件目が上限を超えれば、本文を切ったと書く
    let page: Vec<serde_json::Value> = serde_json::from_str(&ok(&l.cli(&[
        "inbox",
        "--peek",
        "--session",
        &a,
        "--json",
        "--from",
        "1",
        "--max-bytes",
        "3",
    ])))
    .unwrap();
    assert_eq!(page.len(), 1);
    let body = page[0]["body"].as_str().unwrap();
    assert!(body.starts_with("2 ") && body.contains("切った"), "{body}");
    // 届いていない先までは済ませず、済んだ位置は戻さない
    assert!(!l.cli_as(Some(&a), &["inbox", "--ack", "5"]).status.success());
    ok(&l.cli_as(Some(&a), &["inbox", "--ack", "0"]));
    assert!(!l.cli(&["inbox", "--ack", "1"]).status.success());
    let peek: Vec<serde_json::Value> =
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", &a, "--json"]))).unwrap();
    assert_eq!(peek.len(), 1);

    // 外すときも、普段の道具で立て直す
    ok(&l.cli(&["role", &a, "none", "--relaunch"]));
    let v = as_session(&a, Op::Relaunch);
    let args: Vec<String> = serde_json::from_value(v["args"].clone()).unwrap();
    assert!(!args.contains(&"--tools".to_string()), "{args:?}");
    assert_eq!(role(&a), serde_json::Value::Null);
    idle(&a);

    // 立て直す前に終わったら、頼みは消える
    ok(&l.cli(&["role", &a, "review", "--relaunch"]));
    assert_eq!(as_session(&a, Op::Release { quit: false })["ok"], true);
    assert_eq!(as_session(&a, Op::Relaunch)["ok"], false);

    // 人が立てた resume では、レビューの役を戻さない(道具を絞っていないので)
    let v = adopt(&p1, None, true);
    let b = v["session"].as_str().unwrap().to_string();
    idle(&b);
    ok(&l.cli_as(Some(&b), &["conversation", "conv-b"]));
    ok(&l.cli(&["role", &b, "review", "--relaunch"]));
    assert_eq!(as_session(&b, Op::Relaunch)["ok"], true);
    idle(&b);
    assert_eq!(role(&b), "review");
    assert_eq!(as_session(&b, Op::Release { quit: false })["ok"], true);
    let v = adopt(&p1, Some("conv-b"), true);
    assert_eq!((v["session"].as_str(), v["resumed"].as_bool()), (Some(b.as_str()), Some(true)));
    assert!(v["role"].is_null(), "{v}");
    assert_eq!(as_session(&b, Op::Release { quit: false })["ok"], true);

    // 立て直しを受けられない前の版のラッパーには頼まない(送ると終わってしまうので)
    let c = adopt(&p1, None, false)["session"].as_str().unwrap().to_string();
    idle(&c);
    ok(&l.cli_as(Some(&c), &["conversation", "conv-c"]));
    let o = l.cli(&["role", &c, "review", "--relaunch"]);
    assert!(err(&o).contains("受けられない"), "{o:?}");
}

#[test]
fn core_starts_review_read_only() {
    let l = Launcher::new();
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    // レビューは、読むだけの道具で立てる(Claude Code だけ)
    let r = ok(&l.cli(&["start", "claude", "--role", "review"])).trim().to_string();
    assert_eq!(role(&r), "review");
    let out = l.out("claude");
    let i = out.iter().position(|a| a == "--tools").expect("道具を絞っていない");
    assert_eq!(out[i + 1], "Read,Grep,Glob");
    assert!(out.windows(2).any(|a| a == ["--disallowedTools", "mcp__*"]));
    assert!(!l.cli(&["start", "codex", "--role", "review"]).status.success());
    // 読むだけで立てたものは、ほかの役を付けることも、外すこともできない(外すと、読めない声かけが届くので)
    assert!(!l.cli(&["role", &r, "lead", "--relaunch"]).status.success());
    let o = l.cli(&["role", &r, "none"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("絞られたまま"), "{o:?}");
    assert_eq!(role(&r), "review");
    // 同じ役をもう一度付けるのは、そのまま通る
    ok(&l.cli(&["role", &r, "review"]));
}

#[test]
fn role_main_is_the_same_as_desk() {
    let l = Launcher::new();
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    let start = |r: &str| ok(&l.cli(&["start", "claude", "--role", r])).trim().to_string();
    let a = start("main");
    assert_eq!(role(&a), "desk");
    // 記録に書くのも desk
    let log = std::fs::read_to_string(l.core.dir.join("data/sessions.jsonl")).unwrap();
    assert!(log.contains(r#""role":"desk""#) && !log.contains(r#""role":"main""#), "{log}");
    // どちらの名前で宛てても、同じセッションに届く
    for to in ["main", "desk"] {
        assert_eq!(ok(&l.cli(&["notify", "--to-role", to, "x"])).trim(), a);
    }
    // メインエージェントは1つだけ。desk で立てても、main で付け直しても移る
    let b = start("desk");
    assert_eq!((role(&a), role(&b)), (serde_json::Value::Null, "desk".into()));
    ok(&l.cli(&["role", &a, "main"]));
    assert_eq!((role(&a), role(&b)), ("desk".into(), serde_json::Value::Null));
    // エージェントの中からは、desk と同じく指せない
    let err = |r: &str| {
        let o = l.cli_as(Some(&b), &["start", "claude", "--role", r]);
        assert!(!o.status.success(), "{o:?}");
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    assert_eq!(err("main"), err("desk"));
}

#[test]
fn role_lead_still_works() {
    let l = Launcher::new();
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    let a = ok(&l.cli(&["start", "claude", "--role", "lead"])).trim().to_string();
    let b = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    ok(&l.cli(&["role", &b, "lead"]));
    assert_eq!((role(&a), role(&b)), ("lead".into(), "lead".into()));
}

//! セッションを立てる・一覧する・立て直す

use crate::harness::*;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

/// 立てる Claude の一時フォルダは、管理下の、会話ごとのフォルダにする。Codex には付けない。作れないところでも、立てるのは止めない
#[test]
fn claude_gets_its_own_temp_folder() {
    let state = std::env::temp_dir().join(format!("gs{}", std::process::id()));
    std::fs::create_dir_all(&state).unwrap();
    let l = Launcher::with_env(&[("XDG_STATE_HOME", state.to_str().unwrap())]);
    let id = ok(&l.cli(&["start", "claude", "--", "x"])).trim().to_string();
    let dir = state.join("garenne/claude-tmp").join(&id);
    let short = dir.as_os_str().len() + "/cc-socks/1234567.sock".len() <= 103;
    let want = if short { dir.to_str().unwrap() } else { "" };
    assert!(l.out("claude").contains(&format!("ENV CLAUDE_CODE_TMPDIR={want}")), "{:?}", l.out("claude"));
    assert_eq!(dir.is_dir(), short);
    ok(&l.cli(&["start", "codex", "--", "x"]));
    assert!(l.out("codex").contains(&"ENV CLAUDE_CODE_TMPDIR=".to_string()));
    let l = Launcher::with_env(&[("XDG_STATE_HOME", "/dev/null")]);
    ok(&l.cli(&["start", "claude", "--", "x"]));
    assert!(l.out("claude").contains(&"ENV CLAUDE_CODE_TMPDIR=".to_string()));
    std::fs::remove_dir_all(&state).unwrap();
}

#[test]
fn core_starts_lists_and_stops_sessions() {
    let l = Launcher::new();
    let o = l.cli(&["start", "claude", "--model", "sonnet", "--", "-x で始まる指示"]);
    ok(&o);
    let id = String::from_utf8(o.stdout).unwrap().trim().to_string();
    assert!(id.starts_with("claude-") && id.len() == "claude-".len() + 6, "{id}");
    let out = l.out("claude");
    let i = out.iter().position(|a| a == "--plugin-dir").expect("mod が渡っていない");
    assert!(out[i + 1].ends_with("mods/garenne-claude"), "{out:?}");
    let i = out.iter().position(|a| a == "--model").unwrap();
    assert_eq!(out[i + 1], "sonnet");
    let i = out.iter().position(|a| a == "--").unwrap();
    assert_eq!(out[i + 1], "-x で始まる指示");
    assert!(out.contains(&format!("ENV GARENNE_SESSION_ID={id}")), "{out:?}");
    // 認証の変数は外す
    assert!(out.contains(&"ENV ANTHROPIC_API_KEY=".to_string()), "{out:?}");
    assert!(out.contains(&format!("ENV GARENNE_BIN={}", env!("CARGO_BIN_EXE_garenne"))), "{out:?}");
    // 声かけのとおり打つ garenne は、この本体のもの
    // (garenne だけを置いたフォルダを PATH の先頭に置き、そこから本体を指す)
    let g = out.iter().find_map(|l| l.strip_prefix("ENV GARENNE=")).unwrap();
    assert!(
        g.ends_with("/garenne") && Path::new(g).parent().unwrap().parent().unwrap().ends_with("data/bin"),
        "{out:?}"
    );
    assert_eq!(std::fs::canonicalize(g).unwrap(), std::fs::canonicalize(env!("CARGO_BIN_EXE_garenne")).unwrap());
    // 置くのは garenne と、包み(窓を出させないものは macOS だけ)だけ
    let mut placed: Vec<_> =
        std::fs::read_dir(Path::new(g).parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
    placed.sort();
    let want: &[&str] = if cfg!(target_os = "macos") {
        &[
            ".garenne-gates",
            "codex",
            "garenne",
            "garenne-headless.cjs",
            "git",
            "open",
            "osascript",
            "xcodebuild",
            "xcrun",
        ]
    } else {
        &[".garenne-gates", "codex", "garenne", "git"]
    };
    assert_eq!(placed, want);
    // 作業フォルダは呼んだ人のフォルダ
    let here = l.core.dir.canonicalize().unwrap();
    assert!(out.contains(&format!("ENV PWD={}", here.display())), "{out:?}");

    // hook のように garenne status で書いた状態が、持ち手を通って一覧に出る
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let list = l.sessions();
        if list[0]["activity"]["state"] == "blocked" {
            assert_eq!(list[0]["activity"]["kind"], "permission");
            break;
        }
        assert!(Instant::now() < deadline, "状態が出ない: {list:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    let list = l.sessions();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], id.as_str());
    assert_eq!(list[0]["agent"], "claude");
    assert_eq!(list[0]["state"], "running");

    // 立てたセッションは、知らせの宛て先になる
    ok(&l.core.cli(Some("lead"), &["notify", "--to", &id, "hello"]));
    // 一覧に知らせの状態が出る。済ませずに見ても、済んだことにならない
    assert_eq!(l.sessions()[0]["status"]["arrived"], 1);
    for _ in 0..2 {
        let o = l.cli(&["inbox", "--peek", "--session", &id, "--json"]);
        let got: Vec<serde_json::Value> = serde_json::from_str(&ok(&o)).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["body"], "hello");
    }
    assert_eq!(l.sessions()[0]["status"]["read"], 0);
    // ほかのセッション宛ては、セッションからは見られない
    assert!(!l.core.cli(Some("lead"), &["inbox", "--peek", "--session", &id]).status.success());
    // --session は --follow か --peek と使う
    assert!(!l.cli(&["inbox", "--session", &id]).status.success());

    ok(&l.cli(&["stop", &id]));
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let list = l.sessions();
        assert_eq!(list[0]["stopped"], true);
        if list[0]["state"] == "exited" {
            break;
        }
        assert!(Instant::now() < deadline, "止まらない: {list:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    // 止まったものをもう一度止めると、持ち手の一覧から外れる
    ok(&l.cli(&["stop", &id]));
    assert_eq!(l.sessions()[0]["state"], "gone");
    // 知らない ID は断る
    assert!(!l.cli(&["stop", "claude-zzzzzz"]).status.success());
}

#[test]
fn screen_socket_pushes_the_list_and_takes_requests() {
    let l = Launcher::new();
    // 画面は口の場所を CLI に聞く(本体のソケットの隣)
    let at = ok(&l.cli(&["screen-socket"]));
    assert_eq!(at.trim(), l.core.dir.join("core-screen.sock").to_str().unwrap());
    let mut s = Screen::connect(&l.core.dir);
    // describe は hello の前でも答える。版の幅と Schema を返す(Schema はリポジトリのものと同じ)
    let d = s.ask(serde_json::json!({"op": "describe"}));
    assert_eq!(d["ok"], true, "{d}");
    let (rev, min) = (d["describe"]["revision"].as_u64().unwrap(), d["describe"]["min_revision"].as_u64().unwrap());
    assert!(min <= rev, "{d}");
    let file: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schema/screen.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(d["describe"]["schema"], file);
    // ほかの頼みは hello の前は断る。幅の外の版も断る
    assert_eq!(s.ask(serde_json::json!({"op": "subscribe"}))["ok"], false);
    assert_eq!(s.ask(serde_json::json!({"op": "hello", "revision": rev + 1}))["ok"], false);
    // 読めない頼みにも、番号を付けて答え、つなぎは切らない
    let bad = s.ask(serde_json::json!({"op": "no_such_op"}));
    assert_eq!(bad["ok"], false, "{bad}");
    assert_eq!(s.ask(serde_json::json!({"op": "hello", "revision": rev}))["ok"], true);
    assert_eq!(s.ask(serde_json::json!({"op": "subscribe"}))["ok"], true);
    // 最初は今の一覧(まだ空)
    s.snapshot_until("空の一覧", |l| l.is_empty());

    // 画面から立てる(人の頼みなので、窓口がまだ無ければ窓口になる)
    let path = format!("{}:{}", l.core.dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let cwd = l.core.dir.to_string_lossy().into_owned();
    let r = s.ask(serde_json::json!({
        "op": "start", "agent": "claude", "cwd": cwd, "cols": 80, "rows": 24,
        // 人の設定を読まない
        "env": {"PATH": path, "HOME": std::env::var("HOME").unwrap_or_default(), "XDG_CONFIG_HOME": l.core.dir.join("config")},
    }));
    assert_eq!(r["ok"], true, "{r} {}", l.log());
    assert_eq!(r["role"], "desk", "{r}");
    let id = r["session"].as_str().unwrap().to_string();
    // 1秒おきに聞かなくても、状態の変わり目が押し出しで届く
    let list = s.snapshot_until("承認待ち", |l| l.len() == 1 && l[0]["activity"]["state"] == "blocked");
    assert_eq!((list[0]["id"].as_str(), list[0]["state"].as_str()), (Some(id.as_str()), Some("running")));
    assert!(list[0].get("status_token").is_none(), "{list:?}");

    // CLI から届いた知らせの数も、同じ一覧で届く。peek で中身を見ても、済んだことにならない
    ok(&l.core.cli(Some("lead"), &["notify", "--to", &id, "見て"]));
    s.snapshot_until("届いた通知", |l| l[0]["status"]["arrived"] == 1);
    let p = s.ask(serde_json::json!({"op": "peek", "session": id}));
    assert_eq!(p["notices"][0]["body"], "見て", "{p}");
    assert_eq!(l.sessions()[0]["status"]["read"], 0);
    // recent は、読んだものも新しいものから返す
    ok(&l.cli_as(Some(&id), &["inbox"]));
    ok(&l.core.cli(Some("lead"), &["notify", "--to", &id, "次"]));
    let p = s.ask(serde_json::json!({"op": "recent", "session": id, "limit": 10}));
    let got: Vec<_> = p["recent"].as_array().unwrap().iter().map(|n| (&n["body"], &n["read"], &n["from"])).collect();
    let (yes, no, lead) = (true.into(), false.into(), "lead".into());
    assert_eq!(got, [(&"次".into(), &no, &lead), (&"見て".into(), &yes, &lead)], "{p}");
    assert_eq!(l.sessions()[0]["status"]["read"], 1);

    // 役を付け替える
    let r = s.ask(serde_json::json!({"op": "set_role", "session": id, "role": "lead"}));
    assert_eq!(r["ok"], true, "{r}");
    s.snapshot_until("タスクリードの役", |l| l[0]["role"] == "lead");
    // 購読を送り直すと、変わっていなくても今の一覧がもう一度届く
    assert_eq!(s.ask(serde_json::json!({"op": "subscribe"}))["ok"], true);
    s.snaps.clear();
    s.snapshot_until("送り直した購読の一覧", |l| l.len() == 1 && l[0]["role"] == "lead");
    // 止める
    let r = s.ask(serde_json::json!({"op": "stop", "session": id}));
    assert_eq!(r["ok"], true, "{r}");
    s.snapshot_until("止まった", |l| {
        l[0]["stopped"] == true && l[0]["state"] == "exited" && l[0]["role"].is_null()
    });
    // 知らない ID は断る(つなぎは続く)
    let r = s.ask(serde_json::json!({"op": "stop", "session": "claude-zzzzzz"}));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(s.ask(serde_json::json!({"op": "describe"}))["ok"], true);
}

#[test]
fn resume_carries_the_id_role_and_unread_notices() {
    use garenne::proto::{Op, Request};
    let l = Launcher::new();
    let dir = l.core.dir.clone();
    let core_sock = dir.join("core.sock");
    let pty_sock = dir.join("pty.sock");
    // 持ち手を立たせる(本体がセッションを立てるときに立てる)
    ok(&l.cli(&["start", "claude"]));
    // シェルのペインの振り:持ち手に、印の無いセッションを立てる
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
    // ラッパーの届け出の振り
    let n = std::cell::Cell::new(0u32);
    let adopt = |pty: &str, resume: Option<&str>| -> serde_json::Value {
        n.set(n.get() + 1);
        let token = format!("{:032x}", n.get());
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
                token,
                wrapper_pid: Some(std::process::id()),
                resume: resume.map(String::from),
                relaunch: false,
            },
        };
        let v = raw(&core_sock, &req);
        assert_eq!(v["ok"], true, "{v}");
        v
    };
    let release = |id: &str| {
        let v = raw(
            &core_sock,
            &Request {
                v: garenne::proto::VERSION,
                from: Some(id.into()),
                data: None,
                from_dir: None,
                via: Default::default(),
                op: Op::Release { quit: false },
            },
        );
        assert_eq!(v["ok"], true, "{v}");
    };
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();

    // 立てて、会話の ID を届け、役を付け、知らせを受けたまま終わる
    let p1 = shell();
    let a = adopt(&p1, None)["session"].as_str().unwrap().to_string();
    // シェルから始めたものには、選んだ記録が無い。実際のモデルが届けば、説明に出す
    let mut screen = Screen::subscribed(&dir);
    let model = Op::Model { model: "claude-opus-5-6".into() };
    let from = Some(a.clone());
    let v = garenne::proto::VERSION;
    let req = Request { v, from, data: None, from_dir: None, via: Default::default(), op: model };
    assert_eq!(raw(&core_sock, &req)["ok"], true);
    screen.snapshot_until("実際のモデル", |l| {
        l.iter().any(|s| s["id"] == a.as_str() && s["picked"] == "claude、実際のモデル claude-opus-5-6")
    });
    ok(&l.cli_as(Some(&a), &["conversation", "conv-1"]));
    ok(&l.cli(&["role", &a, "lead"]));
    ok(&l.cli_as(Some("impl-x"), &["notify", "--to", &a, "--kind", "report", "途中まで"]));
    // 人が割り込んだまま終わる
    ok(&l.cli_as(Some(&a), &["turn", "interrupted"]));
    release(&a);
    assert_eq!(role(&a), serde_json::Value::Null);
    // 止まっているあいだに届いた知らせも残る
    ok(&l.cli_as(Some("impl-x"), &["notify", "--to", &a, "--kind", "report", "続き"]));

    // 同じ会話を resume で立て直すと、同じ ID と役を引き継ぐ
    ok(&l.cli(&["skill", "install"]));
    let v = adopt(&p1, Some("conv-1"));
    assert_eq!(
        (v["session"].as_str(), v["resumed"].as_bool(), v["role"].as_str()),
        (Some(a.as_str()), Some(true), Some("lead"))
    );
    // 引き継いだ役の手順も渡す
    let args: Vec<String> = serde_json::from_value(v["args"].clone()).unwrap();
    assert!(args.iter().any(|a| a.contains("/presets/") && a.ends_with("/lead")), "{args:?}");
    assert_eq!(role(&a), "lead");
    let peek: Vec<serde_json::Value> =
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", &a, "--json"]))).unwrap();
    assert_eq!(peek.len(), 2);
    // 割り込みの待ちは受け継がない(済んでいない知らせに声をかけ直せるように)
    let follow = garenne()
        .args(["inbox", "--follow", "--session", &a])
        .env("GARENNE_CORE_SOCK", &core_sock)
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .env_remove("GARENNE_SESSION_ID")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();
    let mut follow = follow;
    BufReader::new(follow.stdout.take().unwrap()).read_line(&mut first).unwrap();
    let _ = follow.kill();
    let _ = follow.wait();
    let st: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(st["held"], false, "{st}");

    // 動いているあいだに、ほかのペインで同じ会話を resume しても、引き継がない(新しい ID)
    let p2 = shell();
    let b = adopt(&p2, Some("conv-1"))["session"].as_str().unwrap().to_string();
    assert_ne!(a, b);
    release(&b);
    // 知らない会話も、新しい ID
    let p3 = shell();
    let c = adopt(&p3, Some("conv-unknown"));
    assert_ne!(c["session"].as_str(), Some(a.as_str()));
    assert!(c["resumed"].is_null());
    release(c["session"].as_str().unwrap());

    // 人が役を外したあとに終わったものは、役を戻さない
    ok(&l.cli(&["role", &a, "none"]));
    release(&a);
    let v = adopt(&p1, Some("conv-1"));
    assert_eq!(v["session"].as_str(), Some(a.as_str()));
    assert!(v["role"].is_null(), "{v}");
    release(&a);

    // 窓口は、いまほかに窓口が無いときだけ戻す
    let v = adopt(&p1, Some("conv-1"));
    assert_eq!(v["session"].as_str(), Some(a.as_str()));
    ok(&l.cli(&["role", &a, "desk"]));
    release(&a);
    let d = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let v = adopt(&p1, Some("conv-1"));
    assert_eq!(v["session"].as_str(), Some(a.as_str()));
    assert!(v["role"].is_null(), "{v}");
    assert_eq!(role(&d), "desk");
    release(&a);

    // 本体が立てたセッションは、動いているあいだは引き継がず、止めたら引き継ぐ
    let e = ok(&l.cli(&["start", "claude"])).trim().to_string();
    ok(&l.cli_as(Some(&e), &["conversation", "conv-core"]));
    let v = adopt(&p1, Some("conv-core"));
    assert_ne!(v["session"].as_str(), Some(e.as_str()));
    release(v["session"].as_str().unwrap());
    ok(&l.cli(&["stop", &e]));
    let v = adopt(&p1, Some("conv-core"));
    assert_eq!(v["session"].as_str(), Some(e.as_str()));
}

#[test]
fn wrapper_relaunches_the_agent_with_the_same_id_and_conversation() {
    let l = Launcher::new();
    let dir = l.core.dir.clone();
    // 持ち手を立たせる(本体がセッションを立てるときに立てる)。振りが書くのを待ってから消す
    ok(&l.cli(&["start", "claude", "--role", "none"]));
    l.out("claude");
    let out_file = dir.join("claude.out");
    std::fs::remove_file(&out_file).unwrap();
    // シェルのペインの代わりに、持ち手の中でラッパーを立てる
    let mut env = std::collections::BTreeMap::new();
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    for (k, v) in [
        ("PATH", path.as_str()),
        ("HOME", &std::env::var("HOME").unwrap_or_default()),
        ("GARENNE_CORE_SOCK", &dir.join("core.sock").to_string_lossy()),
        ("GARENNE_DATA_DIR", &dir.join("data").to_string_lossy()),
        ("GARENNE_FAKE_IDLE", "1"),
    ] {
        env.insert(k.to_string(), v.to_string());
    }
    let req = garenne_pty::proto::Request {
        v: garenne_pty::proto::VERSION,
        op: garenne_pty::proto::Op::Spawn {
            cmd: [env!("CARGO_BIN_EXE_garenne"), "wrap", "claude", "--model", "opus", "最初の指示"]
                .map(String::from)
                .to_vec(),
            cwd: Some(dir.to_string_lossy().into()),
            env: Some(env),
            cols: 80,
            rows: 24,
            status_token: None,
        },
    };
    let v = raw(&dir.join("pty.sock"), &req);
    assert_eq!(v["ok"], true, "{v}");
    let out = l.out("claude");
    assert!(out.contains(&"最初の指示".to_string()), "{out:?}");
    let id = out.iter().find_map(|l| l.strip_prefix("ENV GARENNE_SESSION_ID=")).unwrap().to_string();
    let rec = l.sessions().into_iter().find(|s| s["id"] == id.as_str()).unwrap();
    assert_eq!(rec["relaunchable"], true, "{rec}");
    ok(&l.cli_as(Some(&id), &["conversation", "conv-w"]));
    // 振りが待っている(idle)と送るまで待つ(立て直しは、待っていると分かっているときだけ通る)
    let deadline = Instant::now() + Duration::from_secs(60);
    while l.sessions().into_iter().find(|s| s["id"] == id.as_str()).unwrap()["activity"]["state"] != "idle" {
        assert!(Instant::now() < deadline, "idle にならない");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::remove_file(&out_file).unwrap();
    ok(&l.cli(&["role", &id, "review", "--relaunch"]));
    // ラッパーが振りを止め、同じ ID と同じ会話で、読むだけの道具で立て直す。人の引数のモデルは引き継ぎ、最初の指示は渡さない
    let out = l.out("claude");
    assert!(out.contains(&format!("ENV GARENNE_SESSION_ID={id}")), "{out:?}");
    let i = out.iter().position(|a| a == "--resume").expect("resume していない");
    assert_eq!(out[i + 1], "conv-w");
    let i = out.iter().position(|a| a == "--tools").expect("道具を絞っていない");
    assert_eq!(out[i + 1], "Read,Grep,Glob");
    let i = out.iter().position(|a| a == "--model").unwrap();
    assert_eq!(out[i + 1], "opus");
    assert!(!out.contains(&"最初の指示".to_string()), "{out:?}");
    let rec = l.sessions().into_iter().find(|s| s["id"] == id.as_str()).unwrap();
    assert_eq!((rec["role"].as_str(), rec["state"].as_str()), (Some("review"), Some("running")), "{rec}");
}

#[test]
fn subagents_are_shown_under_their_session_until_they_end() {
    let l = Launcher::new();
    let id = ok(&l.cli(&["start", "claude", "hi"])).trim().to_string();
    let mut s = Screen::subscribed(&l.core.dir);
    let titles = |s: &mut Screen, want: &[&str]| {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            let m = s.line();
            let all = m["sessions"][0]["subagents"].as_array().cloned().unwrap_or_default();
            let got: Vec<_> = all.iter().filter_map(|a| a["title"].as_str()).collect();
            if m["sessions"].is_array() && got == want {
                return;
            }
            assert!(Instant::now() < until, "{m}");
        }
    };
    let report = |from: Option<&str>, body: &str| cli_at(&l.core.dir, from, &["subagents"], Some(body));
    let a = |id: &str| format!(r#"{{"id":"{id}","title":"{id} の仕事","kind":"Explore","started_ms":1}}"#);
    ok(&report(Some(&id), &format!(r#"{{"running":[{},{}]}}"#, a("x"), a("y"))));
    titles(&mut s, &["x の仕事", "y の仕事"]);
    ok(&report(Some(&id), &format!(r#"{{"running":[{}],"ended":{{"x":"done"}}}}"#, a("y"))));
    titles(&mut s, &["y の仕事"]);
    // 人や、知らないセッションからは受けない
    assert!(!report(None, r#"{"running":[]}"#).status.success());
    assert!(!report(Some("claude-zzzzzz"), r#"{"running":[]}"#).status.success());
    // セッションが終わったら、残っていたものも消え、終わりが記録に残る
    ok(&l.cli(&["stop", &id]));
    titles(&mut s, &[]);
    assert!(!report(Some(&id), &format!(r#"{{"running":[{}]}}"#, a("z"))).status.success());
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let kept = std::fs::read_to_string(l.core.data().join("subagents.jsonl")).unwrap();
        let ended: Vec<_> = kept.lines().filter(|l| l.contains(r#""t":"ended""#)).collect();
        if ended.len() == 2 {
            assert!(ended[0].contains(r#""outcome":"done""#) && ended[1].contains(r#""outcome":"unknown""#), "{kept}");
            break;
        }
        assert!(Instant::now() < until, "{kept}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

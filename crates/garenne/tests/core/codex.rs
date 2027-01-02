//! Codex のセッション

use crate::harness::*;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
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
        .env("GARENNE_CLOUD_POLL_MS", "0")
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
        feed(&mut child, input);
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

fn session(l: &Launcher, id: &str) -> serde_json::Value {
    l.sessions().into_iter().find(|s| s["id"] == id).unwrap()
}

/// `garenne sessions` の、`id` の様子の列
fn shown_state(l: &Launcher, id: &str) -> String {
    let list = ok(&l.cli(&["sessions"]));
    let line = list.lines().find(|l| l.starts_with(id)).unwrap().to_string();
    line.split('\t').nth(3).unwrap().to_string()
}

#[test]
fn a_session_is_not_running_before_its_first_prompt() {
    let mut l = Launcher::with_codex_queue();
    let id = ok(&l.cli(&["start", "codex", "--role", "implement"])).trim().to_string();
    let hook = |l: &Launcher, args: &[&str], input: &str| {
        let f = l.core.dir.join("hook.json");
        std::fs::write(&f, input).unwrap();
        ok(&l.cli_from(Some(&id), args, std::fs::File::open(&f).unwrap()));
    };
    // プロセスはあるが、エージェントが始まったかは分からない
    assert_eq!(shown_state(&l, &id), "not-begun");
    assert_eq!(session(&l, &id)["stage"], "spawned");
    // エージェントが始まっても、最初の頼みを受け取るまでは、まだ
    hook(&l, &["codex", "session-start"], r#"{"session_id":"t-b","source":"startup"}"#);
    assert_eq!(session(&l, &id)["stage"], "ready");
    assert_eq!(shown_state(&l, &id), "not-begun");
    // 本体が起動し直しても、同じ
    l.crash_and_restart();
    assert_eq!(session(&l, &id)["stage"], "ready");
    // 最初の頼みの hook が届かなかった(本体が立て直し中だった、など)ときも、次の hook で始まったと分かる
    hook(&l, &["codex", "hook", "post-tool-use"], "{}");
    assert_eq!(shown_state(&l, &id), "running");
    hook(&l, &["codex", "hook", "user-prompt-submit"], r#"{"prompt":"やあ"}"#);
    assert_eq!(shown_state(&l, &id), "running");
    // 会話が始まり直しても、本体が起動し直しても、戻らない
    hook(&l, &["codex", "session-start"], r#"{"session_id":"t-c","source":"clear"}"#);
    l.crash_and_restart();
    assert_eq!(shown_state(&l, &id), "running");
    assert!(session(&l, &id)["stage"].is_null());
}

#[test]
fn a_notice_to_a_session_that_has_not_begun_says_so() {
    let l = Launcher::new();
    let id = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let send = || {
        let o = l.cli_as(Some("lead"), &["notify", "--to", &id, "x"]);
        ok(&o);
        String::from_utf8(o.stderr).unwrap()
    };
    let said = send();
    assert!(said.contains("まだ始まっていない"), "{said}");
    // 知らせは置いてある
    assert_eq!(session(&l, &id)["status"]["arrived"], 1);
    ok(&l.cli_as(Some(&id), &["turn", "begun"]));
    let said = send();
    assert!(!said.contains("まだ始まっていない"), "{said}");
    // 始まる前に終わったものは、待っても始まらないので、そうは言わない
    let dead = ok(&l.cli(&["start", "claude", "--role", "implement", "exit-soon"])).trim().to_string();
    let deadline = Instant::now() + Duration::from_secs(60);
    while session(&l, &dead)["state"] == "running" {
        assert!(Instant::now() < deadline, "終わらない");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(session(&l, &dead)["stage"], "spawned");
    let o = l.cli_as(Some("lead"), &["notify", "--to", &dead, "x"]);
    ok(&o);
    assert!(!String::from_utf8_lossy(&o.stderr).contains("まだ始まっていない"), "{o:?}");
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

/// Codex の設定を `config` にした本体と、中のリポジトリと、Codex を立てる頼み方
struct Trust {
    l: Launcher,
    home: std::path::PathBuf,
    repo: std::path::PathBuf,
}

impl Trust {
    fn new(name: &str, config: &str) -> Self {
        let home = std::env::temp_dir().join(format!("garenne-codex-home-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), config).unwrap();
        let l = Launcher::with_env(&[("CODEX_HOME", home.to_str().unwrap())]);
        let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
        Trust { l, home, repo }
    }

    fn start(&self, who: Option<&str>) -> Output {
        let env = [("CODEX_HOME", self.home.to_str().unwrap())];
        self.l.cli_at(&self.repo, who, &["start", "codex", "--role", "implement"], &env)
    }

    fn asks(&self) -> Vec<serde_json::Value> {
        serde_json::from_str(&ok(&self.l.cli(&["asks", "--json"]))).unwrap()
    }

    fn codexes(&self) -> usize {
        self.l.sessions().iter().filter(|s| s["agent"] == "codex").count()
    }
}

impl Drop for Trust {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[test]
fn an_untrusted_folder_is_asked_before_starting_codex() {
    let t = Trust::new("asked", "[projects.\"/elsewhere\"]\ntrust_level = \"trusted\"\n");
    let desk = ok(&t.l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let desk_ = Some(desk.as_str());
    let refused = |o: Output| {
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(!o.status.success() && err.contains("まだ信用していない"), "{err}");
    };
    // エージェントが立てるものは、立てずに人に聞く。もう一度頼んでも、質問は増えない
    refused(t.start(desk_));
    refused(t.start(desk_));
    let asks = t.asks();
    assert_eq!((asks.len(), t.codexes()), (1, 0), "{asks:?}");
    let q = asks[0]["question"].as_str().unwrap();
    assert!(q.contains(t.repo.to_str().unwrap()), "{q}");
    // 人が信用するコマンドは、立てる Codex と同じ設定に書くもの
    let how = format!("CODEX_HOME='{}' codex -C '{}'", t.home.display(), t.repo.display());
    assert!(asks[0]["background"].as_str().unwrap().contains(&how), "{asks:?}");
    // チケットから始めるときも同じ。タスクも枠も作らない
    let repo = t.repo.to_str().unwrap();
    let ticket = ok(&t.l.cli(&["ticket", "add", "Alpha", "--cwd", repo])).trim().to_string();
    let env = [("CODEX_HOME", t.home.to_str().unwrap())];
    let begin = ["ticket", "start", &ticket, "--agent", "codex", "--why", "x"];
    refused(t.l.cli_with(desk_, &begin, &env));
    assert_eq!((t.asks().len(), ok(&t.l.cli(&["task", "list"]))), (1, String::new()));
    // 人が立てるものは止めず、画面に答えるよう言う
    let o = t.start(None);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("立てた画面を開いて答える"), "{o:?}");
    // 人が信用したら、聞かずに立てる
    let trusted = format!("[projects.\"{}\"]\ntrust_level = \"trusted\"\n", t.repo.display());
    std::fs::write(t.home.join("config.toml"), trusted).unwrap();
    ok(&t.start(desk_));
    assert_eq!((t.codexes(), t.asks().len()), (2, 0));
    // 共有の git の置き場所の名前が .git でなくても、元のフォルダを信用していれば聞かない
    let bare = t.repo.parent().unwrap().join("bare");
    std::fs::create_dir(&bare).unwrap();
    let (from, to) = (t.repo.to_str().unwrap(), bare.join(".bare"));
    git_in(&bare, &["clone", "--quiet", "--bare", from, to.to_str().unwrap()]);
    std::fs::write(bare.join(".git"), "gitdir: ./.bare\n").unwrap();
    git_in(&bare, &["worktree", "add", "--quiet", "--detach", "main"]);
    let begin = ["start", "codex", "--role", "implement"];
    refused(t.l.cli_at(&bare.join("main"), desk_, &begin, &env));
    let trusted = format!("[projects.\"{}\"]\ntrust_level = \"trusted\"\n", bare.display());
    std::fs::write(t.home.join("config.toml"), trusted).unwrap();
    ok(&t.l.cli_at(&bare.join("main"), desk_, &begin, &env));
}

#[test]
fn a_free_text_answer_does_not_block_the_trust_question_forever() {
    let t = Trust::new("words", "");
    let desk = ok(&t.l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let desk_ = Some(desk.as_str());
    let id = || t.asks()[0]["id"].as_str().unwrap().to_string();
    // 答えの中身を見ずに立て直させると、文で断った人に、また聞くことになる
    let o = t.start(desk_);
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!o.status.success() && said.contains("文で断られたなら、立てない"), "{said}");
    let first = id();
    // 選ばずに文だけで答えたのは、許したのでも断ったのでもない。もう1度立てると、人の言葉を添えて聞き直す
    ok(&t.l.cli_as(desk_, &["answer", &first, "other", "どの仕事のため?", "--human", "どの仕事のため?"]));
    assert_eq!(t.asks().len(), 0);
    let o = t.start(desk_);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("人に聞いた"), "{o:?}");
    assert_eq!((t.asks().len(), t.codexes()), (1, 0));
    assert!(id() != first && t.asks()[0]["background"].as_str().unwrap().contains("どの仕事のため?"), "{:?}", t.asks());
    // 答えを待つあいだは、増やさない。選んで断られたら、もう聞き直さない
    assert!(!t.start(desk_).status.success());
    assert_eq!(t.asks().len(), 1);
    ok(&t.l.cli_as(desk_, &["answer", &id(), "2", "--human", "だめ"]));
    let o = t.start(desk_);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("Codex では始めない"), "{o:?}");
    assert_eq!((t.asks().len(), t.codexes()), (0, 0));
}

#[test]
fn the_core_never_writes_the_codex_trust() {
    let config = "# 人の設定\n[projects.\"/elsewhere\"]\ntrust_level = \"trusted\"\n";
    let t = Trust::new("kept", config);
    let desk = ok(&t.l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let desk_ = Some(desk.as_str());
    let answer = |choice: &str| {
        let id = t.asks()[0]["id"].as_str().unwrap().to_string();
        ok(&t.l.cli_as(desk_, &["answer", &id, choice, "--human", "いいよ"]));
    };
    // 「信用した」と答えたら、人の言葉どおりに立てる。設定が変わっていなくても、代わりには書かない
    assert!(!t.start(desk_).status.success());
    answer("1");
    let o = t.start(desk_);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("Codex の設定では見つからない"), "{o:?}");
    assert_eq!((t.asks().len(), t.codexes()), (0, 1));
    // ほかのセッションには、その答えは届いていないので、別に聞く。断られたら、聞き直さない
    let other = ok(&t.l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    assert!(!t.start(Some(&other)).status.success());
    answer("2");
    let o = t.start(Some(&other));
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("Codex では始めない"), "{o:?}");
    assert_eq!((t.asks().len(), t.codexes()), (0, 1));
    assert_eq!(std::fs::read_to_string(t.home.join("config.toml")).unwrap(), config);
    let files: Vec<_> = std::fs::read_dir(&t.home).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(files, ["config.toml"]);
}

/// キューの一覧と削除に答える codex の振り。どの会話のキューにも、いつも `nudge` のファイルの文が1つあると答える(無ければ空)。
/// 消した会話の ID を `deleted` に、`codex queue` が呼ばれた回数だけ `queued` に1行を残す
struct Listing(PathBuf);

impl Listing {
    fn new(name: &str) -> Listing {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("gcd-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = r#"#!/bin/sh
cd '@D@'
[ "$1" != queue ] || echo queue >> queued
[ "$1" = app-server ] || exit 0
while read -r l; do
  id=$(printf '%s' "$l" | sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  data=
  [ ! -e nudge ] || data='{"id":"q","input":[{"type":"text","text":"'"$(cat nudge)"'"}]}'
  case "$l" in
  *thread/queue/list*) printf '%s\n' '{"id":'"$id"',"result":{"data":['"$data"'],"nextCursor":null}}';;
  *thread/queue/delete*) printf '%s\n' "$l" | sed 's/.*"threadId":"\([^"]*\)".*/\1/' >> deleted; echo '{"id":'"$id"',"result":{"deleted":true}}';;
  esac
done
"#;
        std::fs::write(dir.join("codex"), script.replace("@D@", dir.to_str().unwrap())).unwrap();
        std::fs::set_permissions(dir.join("codex"), std::fs::Permissions::from_mode(0o755)).unwrap();
        Listing(dir)
    }

    fn bin(&self) -> PathBuf {
        self.0.join("codex")
    }

    /// セッション `id` あての、この本体の声かけが、キューにあることにする
    fn holds(&self, l: &Launcher, id: &str) {
        let exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_garenne")).unwrap();
        let text = format!(
            "本体から通知が届いた。`GARENNE_SESSION_ID={id} GARENNE_CORE_SOCK='{}' GARENNE_DATA_DIR='{}' '{}' inbox` で読む。",
            l.core.sock().display(),
            l.core.data().display(),
            exe.display()
        );
        std::fs::write(self.0.join("nudge"), text).unwrap();
    }

    fn read(&self, name: &str) -> Vec<String> {
        let text = std::fs::read_to_string(self.0.join(name)).unwrap_or_default();
        text.lines().map(String::from).collect()
    }

    #[track_caller]
    fn until(&self, name: &str, want: &[&str]) {
        let end = Instant::now() + Duration::from_secs(30);
        while self.read(name) != want {
            assert!(Instant::now() < end, "{name}: {:?}、期待: {want:?}", self.read(name));
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

impl Drop for Listing {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 声かけを積んだあと、`inbox --ack` で全部を済ませる・別の会話を届け出ると、前の会話のキューから声かけを消す
#[test]
fn a_nudge_is_deleted_when_notices_are_acked_or_the_conversation_changes() {
    let d = Listing::new("ack");
    let l = Launcher::with_env(&[("GARENNE_CODEX_BIN", d.bin().to_str().unwrap())]);
    d.holds(&l, "impl-x");
    ok(&codex_hook(&l.core.dir, &d.bin(), r#"{"session_id":"t-1","source":"startup"}"#));
    // 読むものが無いのに残っていたもの(読んだあと、消す前に本体が止まった、など)は、届け出たときに消す
    d.until("deleted", &["t-1"]);
    for n in ["one", "two"] {
        ok(&l.core.cli(Some("lead"), &["notify", "--to", "impl-x", n]));
    }
    // 途中までなら、まだ読むものがあるので消さない
    ok(&l.core.cli(Some("impl-x"), &["inbox", "--ack", "1"]));
    std::thread::sleep(Duration::from_millis(300));
    d.until("deleted", &["t-1"]);
    ok(&l.core.cli(Some("impl-x"), &["inbox", "--ack", "2"]));
    d.until("deleted", &["t-1", "t-1"]);
    ok(&l.core.cli(Some("lead"), &["notify", "--to", "impl-x", "three"]));
    ok(&codex_hook(&l.core.dir, &d.bin(), r#"{"session_id":"t-2","source":"clear"}"#));
    d.until("deleted", &["t-1", "t-1", "t-1"]);
}

/// セッション `id` の Codex として、会話 `thread` を届け出る
fn register(l: &Launcher, id: &str, thread: &str) {
    let mut c = garenne();
    c.args(["codex", "session-start"]).env("GARENNE_CORE_SOCK", l.core.sock()).env("GARENNE_DATA_DIR", l.core.data());
    c.env("GARENNE_SESSION_ID", id).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    feed(&mut child, &serde_json::json!({ "session_id": thread, "source": "startup" }).to_string());
    ok(&child.wait_with_output().unwrap());
}

/// 持ち手につながらず、止められなかったセッションは、Codex が動いているあいだ、声かけを消さない
#[test]
fn a_codex_that_could_not_be_stopped_keeps_its_nudge() {
    let d = Listing::new("unreachable");
    let l = Launcher::with_env(&[("GARENNE_CODEX_BIN", d.bin().to_str().unwrap())]);
    let id = ok(&l.cli(&["start", "codex", "--role", "lead", "最初の頼み"])).trim().to_string();
    l.out_of("codex", &id);
    register(&l, &id, "t-1");
    ok(&l.core.cli(Some("lead"), &["notify", "--to", &id, "one"]));
    d.until("queued", &["queue"]);
    d.holds(&l, &id);
    // ソケットだけが消えて、持ち手と Codex は動いている
    let (sock, away) = (l.core.dir.join("pty.sock"), l.core.dir.join("pty.away"));
    std::fs::rename(&sock, &away).unwrap();
    let stopped = l.cli(&["stop", &id]);
    std::thread::sleep(Duration::from_secs(1));
    let deleted = d.read("deleted");
    // 片付けられるように戻す
    std::fs::rename(&away, &sock).unwrap();
    ok(&stopped);
    assert!(deleted.is_empty(), "動いている Codex の声かけを消した: {deleted:?}");
    // 持ち手に頼めて止まれば、消す
    ok(&l.cli(&["stop", &id]));
    d.until("deleted", &["t-1"]);
}

/// ペインのラッパーだけが強制終了して、Codex が動き続けているとき、声かけを消さず、そのあと届いた通知でも積む
#[test]
fn a_codex_that_outlives_its_wrapper_keeps_its_nudge() {
    let d = Listing::new("orphan");
    let l = Launcher::with_env(&[("GARENNE_CODEX_BIN", d.bin().to_str().unwrap())]);
    let sock = l.core.dir.join("pane.sock");
    // 途中で失敗しても、持ち手を残さない
    struct Host(std::process::Child);
    impl Drop for Host {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _host = Host(
        garenne()
            .arg("pty-serve")
            .env("GARENNE_PTY_SOCK", &sock)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_sock(&sock);
    let pty = spawn_in_pane_at(&l, &sock, "/nonexistent", true, &["wrap", "codex", "最初の頼み"]);
    let view = || l.sessions().into_iter().find(|s| s["pty"] == *pty);
    let end = Instant::now() + Duration::from_secs(30);
    while view().is_none_or(|v| v["state"] != "running") {
        assert!(Instant::now() < end, "ペインで始まらない: {:?}", view());
        std::thread::sleep(Duration::from_millis(30));
    }
    let v = view().unwrap();
    let (id, wrapper) = (v["id"].as_str().unwrap().to_string(), v["wrapper_pid"].as_u64().unwrap());
    l.out_of("codex", &id);
    register(&l, &id, "t-1");
    ok(&l.core.cli(Some("lead"), &["notify", "--to", &id, "one"]));
    d.until("queued", &["queue"]);
    d.holds(&l, &id);
    assert!(Command::new("kill").args(["-KILL", &wrapper.to_string()]).status().unwrap().success());
    wait_dead_within(wrapper as i64, Duration::from_secs(10));
    // ペインは、シェルが残っているので動いている(サーバーの一覧では、ラッパーのいない記録は終わったものになる)
    let list = garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op: garenne_pty::proto::Op::List };
    let held = raw(&sock, &list)["sessions"].as_array().unwrap().iter().find(|s| s["id"] == *pty).cloned().unwrap();
    assert!(held["exit"].is_null() && !held["pid"].is_null(), "テストの用意:ペインごと終わった: {held}");
    // 一覧を作るたびに、ラッパーのいない記録を片付ける
    for _ in 0..10 {
        l.sessions();
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(d.read("deleted").is_empty(), "動いている Codex の声かけを消した: {:?}", d.read("deleted"));
    // 読んだあとに届いた通知でも、また積む
    ok(&l.core.cli(Some(&id), &["inbox"]));
    d.until("deleted", &["t-1"]);
    std::fs::remove_file(d.0.join("nudge")).unwrap();
    ok(&l.core.cli(Some("lead"), &["notify", "--to", &id, "two"]));
    d.until("queued", &["queue", "queue"]);
}

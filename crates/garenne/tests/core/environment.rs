//! 作業環境:一覧を設定から読み、環境を指してセッションを立てる

use crate::harness::*;
use serde_json::{Value, json};

/// 本物の環境の ID の形にしない
const ID: &str = "env one; $(touch x) ~";

fn write(l: &Launcher, text: &str) {
    let dir = l.core.dir.join("config/garenne");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("environments.toml"), text).unwrap();
}

fn cloud() -> String {
    format!("[environment.box]\nkind = \"codex-cloud\"\nrepo = \"me/tool\"\nid = \"{ID}\"\n")
}

fn err(l: &Launcher, session: Option<&str>, args: &[&str]) -> String {
    let o = l.cli_as(session, args);
    assert!(!o.status.success(), "{o:?}");
    String::from_utf8(o.stderr).unwrap()
}

fn start(l: &Launcher, args: &[&str]) -> String {
    ok(&l.cli(&[&["start"], args].concat())).trim().to_string()
}

/// 振りが書いた、コマンドの引数だけ
fn args_of(l: &Launcher, name: &str, id: &str) -> Vec<String> {
    l.out_of(name, id).into_iter().take_while(|a| !a.starts_with("ENV ")).collect()
}

#[test]
fn no_places_file_means_only_this_mac() {
    let l = Launcher::new();
    assert_eq!(ok(&l.cli(&["env", "list"])), "here\tこの Mac\t-\n");
    assert!(ok(&l.cli(&["env", "check"])).starts_with("無い\t"));
    let id = start(&l, &["claude", "--in", "here", "--role", "none"]);
    assert_eq!(l.sessions()[0]["id"], id);
}

#[test]
fn a_place_file_with_a_mistake_is_reported_not_ignored() {
    let l = Launcher::new();
    write(&l, &format!("{}[environment.moon]\nkind = \"moon\"\n", cloud().replace("me/tool", "tool")));
    for args in [&["env", "list"][..], &["env", "check"], &["start", "claude", "--in", "here"]] {
        let e = err(&l, None, args);
        // 間違いは全部出し、正しく書けている所があっても、そこだけを使わない
        assert!(e.contains("environment.box.repo") && e.contains("environment.moon.kind"), "{args:?}: {e}");
    }
    assert!(l.sessions().is_empty());
    let other = l.core.dir.join("other.toml");
    std::fs::write(&other, cloud()).unwrap();
    assert!(ok(&l.cli(&["env", "check", other.to_str().unwrap()])).contains("(here・box)"));
    // 作業環境を指さなければ、設定は読まない
    start(&l, &["claude", "--role", "none"]);
}

#[test]
fn an_unknown_place_name_starts_nothing() {
    let l = Launcher::new();
    write(&l, &cloud());
    assert!(err(&l, None, &["start", "--in", "nai", "--", "直して"]).contains("here・box"));
    // 環境に合わない頼みも、別の形で立てずに断る
    assert!(err(&l, None, &["start", "claude", "--in", "box"]).contains("codex だけ"));
    assert!(err(&l, None, &["start", "--in", "here", "--", "直して"]).contains("エージェント"));
    // エージェントの名前の書き間違いは、頼みの一部にしない
    assert!(err(&l, None, &["start", "cluade", "--in", "box", "直して"]).contains("知らないエージェント"));
    assert!(err(&l, None, &["start", "--in", "box", "--effort", "low"]).contains("effort"));
    for role in ["desk", "lead", "implement"] {
        assert!(err(&l, None, &["start", "--in", "box", "--role", role]).contains("ロール"));
    }
    assert!(l.sessions().is_empty());
}

#[test]
fn a_session_started_in_a_place_shows_that_place() {
    let l = Launcher::new();
    write(&l, &cloud());
    assert_eq!(ok(&l.cli(&["env", "list"])), "here\tこの Mac\t-\nbox\tCodex のクラウド\tme/tool\n");
    let there = start(&l, &["--in", "box", "--", "直して", "ください"]);
    assert!(there.starts_with("codex-"));
    // ID は1つの引数のまま渡り、この Mac の hook や MCP は渡さない
    assert_eq!(args_of(&l, "codex", &there), ["--cloud", "--env", ID, "--", "直して ください"]);
    let here = start(&l, &["claude", "--role", "none"]);

    let list = ok(&l.cli(&["sessions"]));
    let at = |id: &str| list.lines().find(|l| l.starts_with(id)).unwrap().rsplit('\t').next().unwrap().to_string();
    assert_eq!((at(&there).as_str(), at(&here).as_str()), ("box", "here"));
    let all = l.sessions();
    let rec = all.iter().find(|s| s["id"] == there).unwrap();
    assert_eq!(rec["environment"], json!({"name":"box", "connected":false}));
    assert!(rec["picked"].as_str().unwrap().contains("作業環境 box"), "{rec}");
    // 始まったことが届かないので「まだ始まっていない」とは言わず、人が立ててもメインエージェントにしない
    assert_eq!((&rec["stage"], &rec["role"], &rec["state"]), (&Value::Null, &Value::Null, &json!("running")));

    // 読めないセッションへの通知と、ロールは断る
    let e = err(&l, Some(&here), &["notify", "--to", &there, "進み具合は"]);
    assert!(e.contains("作業環境 box") && e.contains("ペイン"), "{e}");
    assert!(err(&l, None, &["role", &there, "desk"]).contains("作業環境 box"));
    // 設定から消しても、どこで始めたかは残る
    write(&l, "");
    assert!(ok(&l.cli(&["sessions"])).contains("\tbox\n"));
    ok(&l.cli(&["stop", &there]));
}

#[test]
fn this_mac_starts_the_same_way_as_before() {
    let l = Launcher::new();
    write(&l, &cloud());
    let same = |name: &str, more: &[&str]| {
        let base = [&[name][..], more, &["--role", "none"]].concat();
        let (plain, named) = (start(&l, &base), start(&l, &[&base[..], &["--in", "here"]].concat()));
        // ID・印のほかは、同じ引数
        let shape = |id: &str| {
            let of = args_of(&l, name, id).into_iter().filter(|a| !a.contains("GARENNE_STATUS_TOKEN"));
            of.map(|a| a.replace(id, "ID")).collect::<Vec<_>>()
        };
        assert_eq!(shape(&plain), shape(&named));
        assert!(!shape(&plain).contains(&"--cloud".to_string()));
        let all = l.sessions();
        let rec = |id: &str| all.iter().find(|s| s["id"] == id).unwrap().clone();
        assert!(rec(&plain).get("environment").is_none());
        assert_eq!(rec(&named)["environment"], json!({"name":"here", "connected":true}));
    };
    same("claude", &["--model", "sonnet"]);
    same("codex", &["--model", "gpt-x", "--effort", "low"]);
}

/// 状態の届かないクラウドの画面が開いたままでも、終わったタスクは自動で片付く
#[test]
fn an_open_cloud_screen_does_not_keep_its_task() {
    let l = Launcher::with_env(&[("GARENNE_FAKE_IDLE", "1"), ("GARENNE_TASK_POLL_MS", "100")]);
    write(&l, &cloud());
    // クラウドの画面の振りは、状態を送らない(本物と同じ)
    let codex = l.core.dir.join("bin/codex");
    let fake = std::fs::read_to_string(&codex).unwrap();
    std::fs::write(&codex, fake.replace("garenne turn begun; garenne status idle", ":")).unwrap();
    let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
    let env = [("GARENNE_FAKE_IDLE", "1")];
    let o = l.cli_with(None, &["task", "new", "--cwd", repo.to_str().unwrap(), "図"], &env);
    let task = ok(&o).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    let there = ok(&l.cli_with(Some(&lead), &["start", "--in", "box", "--", "直して"], &env)).trim().to_string();
    assert!(task_json(&l, &task)["sessions"].to_string().contains(&there));
    ok(&l.cli_as(Some(&lead), &["task", "done", &task]));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while task_json(&l, &task)["closed"] != true {
        assert!(std::time::Instant::now() < deadline, "片付かない: {}", l.log());
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let all = l.sessions();
    assert_eq!(all.iter().find(|s| s["id"] == there.as_str()).unwrap()["stopped"], true);
}

//! チケットの短い名前

use crate::harness::*;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

const SUBSCRIPTION: &str =
    r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max"}"#;

/// 本体の PATH の頭に置いた claude を、`auth.json` と `answer.json` の中身を答えるものに替える。頼まれたことは `asked.*` に残す。
/// 答えのファイルが無いか、渡したものに「だめ」があれば、落ちる
fn fake(dir: &Path) {
    put(dir, "auth.json", SUBSCRIPTION);
    let p = dir.join("core-bin/claude");
    let script = format!(
        "#!/bin/sh\ncd '{}'\ncase \"$*\" in *'auth status') cat auth.json; exit;; esac\n\
         printf '%s|' \"$@\" > asked.args; echo \"key=$ANTHROPIC_API_KEY\" >> asked.args; cat > asked.in\n\
         ! grep -q だめ asked.in && cat answer.json\n",
        dir.display()
    );
    std::fs::write(p.with_extension("new"), script).unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(p.with_extension("new"), mode).unwrap();
    std::fs::rename(p.with_extension("new"), p).unwrap();
}

fn put(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join("put"), text).unwrap();
    std::fs::rename(dir.join("put"), dir.join(name)).unwrap();
}

/// 次からの答え(ID と名前)。人が verbose を有効にしていると、途中のものも入った並びで返るので、その形にする
fn answer(dir: &Path, names: &[(&str, &str)]) {
    let names: Vec<Value> = names.iter().map(|(id, short)| json!({"id": id, "short": short})).collect();
    let usage = json!({"input_tokens": 7, "output_tokens": 3});
    let result = json!({"type": "result", "result": json!({"names": names}).to_string(), "usage": usage});
    put(dir, "answer.json", &json!([{"type": "system"}, result]).to_string());
}

fn show(l: &Launcher, id: &str) -> Value {
    serde_json::from_str(&ok(&l.cli(&["ticket", "show", id, "--json"]))).unwrap()
}

fn log(l: &Launcher) -> String {
    std::fs::read_to_string(l.core.data().join("names.jsonl")).unwrap_or_default()
}

fn wait(l: &Launcher, what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < end, "{what}\n{}\n{}", log(l), l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn add(l: &Launcher, args: &[&str]) -> String {
    let repo = l.core.dir.join("proj");
    let all = [&["ticket", "add"][..], args, &["--cwd", repo.to_str().unwrap()]].concat();
    ok(&l.cli(&all)).trim().to_string()
}

#[test]
fn tickets_get_short_names_without_touching_what_people_wrote() {
    let l = Launcher::with_env(&[("GARENNE_NAMES_POLL_MS", "100")]);
    let dir = l.core.dir.clone();
    repo_with_origin(&dir);
    fake(&dir);
    // 名前を書いたほうを先に作る(あとだと、もう1つを頼むときに、まだ無いことがある)
    let given = add(&l, &["使用量を出す", "--short", "使用量"]);
    let auto = add(&l, &["看板を軽くする:描き直しを減らす", "--body", "説明の文"]);
    answer(&dir, &[(&auto, "看板の軽さ"), (&given, "書き換え")]);
    wait(&l, "名前", || show(&l, &auto)["short"] == "看板の軽さ");
    assert_eq!((&show(&l, &auto)["short_auto"], &show(&l, &given)["short"]), (&true.into(), &"使用量".into()));
    let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();
    let args = read("asked.args");
    assert!(args.contains("-p|--safe-mode|") && args.contains("--tools||") && args.ends_with("key=\n"), "{args}");
    let asked: Value = serde_json::from_str(&read("asked.in")).unwrap();
    let tickets = asked["tickets"].to_string();
    assert!(tickets.contains("説明の文") && !tickets.contains(&given), "{asked}");
    assert_eq!(asked["taken"], json!(["使用量"]));
    // 長すぎるものは断る
    assert!(!l.cli(&["ticket", "edit", &auto, "--short", "とても長くて十二字に収まらない名前"]).status.success());
    // 題を直すと付け直す。人が書いたものは、題を直しても変えない
    answer(&dir, &[(&auto, "列の操作")]);
    ok(&l.cli(&["ticket", "edit", &auto, "--title", "列を動かす"]));
    wait(&l, "付け直した名前", || show(&l, &auto)["short"] == "列の操作");
    ok(&l.cli(&["ticket", "edit", &auto, "--short", "人の名前"]));
    for id in [&auto, &given] {
        ok(&l.cli(&["ticket", "edit", id, "--title", "また直した題"]));
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((&show(&l, &auto)["short"], &show(&l, &given)["short"]), (&"人の名前".into(), &"使用量".into()));
    let log = log(&l);
    assert!(log.contains("\"input\":7") && log.contains("\"output\":3"), "{log}");
}

/// サブスクリプションでなければ頼まない(API の請求にしない)。1つがいつも失敗しても、ほかには付ける
#[test]
fn names_are_asked_only_on_a_subscription_and_one_bad_ticket_does_not_stop_the_rest() {
    let l = Launcher::with_env(&[("GARENNE_NAMES_POLL_MS", "100")]);
    let dir = l.core.dir.clone();
    repo_with_origin(&dir);
    fake(&dir);
    put(&dir, "auth.json", r#"{"loggedIn":true,"authMethod":"console","apiProvider":"firstParty"}"#);
    let (bad, good) = (add(&l, &["だめなもの"]), add(&l, &["よいもの"]));
    answer(&dir, &[(&bad, "だめな名前"), (&good, "よい名前")]);
    wait(&l, "断ったわけ", || log(&l).contains("認証の種類"));
    assert!(!dir.join("asked.args").exists());
    put(&dir, "auth.json", SUBSCRIPTION);
    wait(&l, "名前", || show(&l, &good)["short"] == "よい名前");
    assert_eq!(show(&l, &bad)["short"], Value::Null);
}

/// 答えが取れないあいだは、名前の無いものがいくつあっても、間を置く。使えない名前しか返らないものは、人が頼めばまた付ける
#[test]
fn a_dead_cli_is_left_alone_and_a_person_can_ask_again() {
    let l = Launcher::with_env(&[("GARENNE_NAMES_POLL_MS", "100")]);
    let dir = l.core.dir.clone();
    repo_with_origin(&dir);
    fake(&dir);
    let id = add(&l, &["名前の付かないもの"]);
    let long = "とても長くて十二字に収まらない名前";
    answer(&dir, &[(&id, long)]);
    let tries = || log(&l).matches(long).count();
    wait(&l, "3回", || tries() == 3);
    answer(&dir, &[(&id, "よい名前")]);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!((tries(), &show(&l, &id)["short"]), (3, &Value::Null));
    ok(&l.cli(&["ticket", "edit", &id, "--short", ""]));
    wait(&l, "頼み直した名前", || show(&l, &id)["short"] == "よい名前");
    // ここから答えない
    std::fs::remove_file(dir.join("answer.json")).unwrap();
    let before = log(&l).lines().count();
    for n in 0..8 {
        add(&l, &[&format!("待っているもの {n}")]);
    }
    std::thread::sleep(Duration::from_secs(4));
    let asked = log(&l).lines().count() - before;
    // 書くごとに1回と、分けて頼む分と、間を置いたあとの分だけ(間を置かなければ、4秒で30回を超える)
    assert!((1..=14).contains(&asked), "{asked}\n{}", log(&l));
}

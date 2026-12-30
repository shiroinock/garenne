//! チケットの短い名前

use crate::harness::*;
use std::time::{Duration, Instant};

/// `auth status` に、ほかの種類のログインと答えさせる
const AUTH: &str = "d=$(dirname \"$0\"); if [ -e \"$d/api\" ]; then echo '{\"loggedIn\":true,\"authMethod\":\"console\",\"apiProvider\":\"firstParty\"}'; exit; fi";

/// 本体の PATH の頭に置いた claude の振りを、`script` に替える
fn fake(l: &Launcher, script: &str) {
    let p = l.core.dir.join("core-bin/claude");
    let tmp = p.with_extension("new");
    let auth = r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max"}"#;
    let text = format!("#!/bin/sh\ncase \"$*\" in *'auth status') {AUTH}; echo '{auth}'; exit;; esac\n{script}\n");
    std::fs::write(&tmp, text).unwrap();
    std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::rename(tmp, p).unwrap();
}

fn show(l: &Launcher, id: &str) -> serde_json::Value {
    serde_json::from_str(&ok(&l.cli(&["ticket", "show", id, "--json"]))).unwrap()
}

fn until(l: &Launcher, id: &str, short: serde_json::Value) {
    let end = Instant::now() + Duration::from_secs(60);
    while show(l, id)["short"] != short {
        assert!(Instant::now() < end, "{short}: {}\n{}", show(l, id), l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn tickets_get_short_names_without_touching_what_people_wrote() {
    let l = Launcher::with_env(&[("GARENNE_NAMES_POLL_MS", "200")]);
    let dir = l.core.dir.clone();
    // 頼まれた中身を残し、頼まれた ID の全部に、題の頭の3字と「の仕事」を返す
    let answer = format!(
        r#"printf '%s|' "$@" > '{0}/names.args'; echo "key=$ANTHROPIC_API_KEY" >> '{0}/names.args'; cat > '{0}/names.in'
python3 -c '
import json
q = json.load(open("{0}/names.in"))
names = [dict(id=t["id"], short=t["title"][:3] + "の仕事") for t in q["tickets"]]
print(json.dumps(dict(result=json.dumps(dict(names=names)), usage=dict(input_tokens=7, output_tokens=3))))'"#,
        dir.display()
    );
    fake(&l, &answer);
    let repo = repo_with_origin(&l.core.dir);
    let add = |args: &[&str]| {
        let all = [&["ticket", "add"][..], args, &["--cwd", repo.to_str().unwrap()]].concat();
        ok(&l.cli(&all)).trim().to_string()
    };
    let auto = add(&["看板を軽くする:描き直しを減らす", "--body", "説明の文"]);
    let given = add(&["使用量を出す", "--short", "使用量"]);
    until(&l, &auto, "看板をの仕事".into());
    assert_eq!((&show(&l, &auto)["short_auto"], &show(&l, &given)["short"]), (&true.into(), &"使用量".into()));
    let read = |n: &str| std::fs::read_to_string(dir.join(n)).unwrap();
    assert!(read("names.args").contains("-p|--safe-mode|") && read("names.args").contains("--tools||"));
    assert!(read("names.args").ends_with("key=\n"), "{}", read("names.args"));
    let asked: serde_json::Value = serde_json::from_str(&read("names.in")).unwrap();
    assert!(asked["tickets"].to_string().contains("説明の文") && !asked["tickets"].to_string().contains(&given));
    // 長すぎるものは断る
    assert!(!l.cli(&["ticket", "edit", &auto, "--short", "とても長くて十二字に収まらない名前"]).status.success());
    // 題を直すと付け直す。人が書いたものは、題を直しても変えない
    ok(&l.cli(&["ticket", "edit", &auto, "--title", "列を動かす"]));
    until(&l, &auto, "列を動の仕事".into());
    ok(&l.cli(&["ticket", "edit", &given, "--title", "消費のペースを出す"]));
    ok(&l.cli(&["ticket", "edit", &auto, "--short", "列の操作"]));
    ok(&l.cli(&["ticket", "edit", &auto, "--title", "また直した題"]));
    // 答えないあいだも、ほかは待たせない
    fake(&l, "echo '{\"is_error\":true,\"result\":\"枠を使い切った\"}'; exit 1");
    let later = add(&["あとで付けるもの"]);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(show(&l, &later)["short"], serde_json::Value::Null);
    assert_eq!((&show(&l, &given)["short"], &show(&l, &auto)["short"]), (&"使用量".into(), &"列の操作".into()));
    let log = std::fs::read_to_string(l.core.data().join("names.jsonl")).unwrap();
    let last: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
    assert_eq!((&last["why"], &last["named"]), (&"枠を使い切った".into(), &0.into()), "{log}");
    assert!(log.contains("\"input\":7") && log.contains("\"output\":3"), "{log}");
}

/// サブスクリプションでなければ頼まない(API の請求にしない)。1つがいつも失敗しても、ほかには付ける
#[test]
fn names_are_asked_only_on_a_subscription_and_one_bad_ticket_does_not_stop_the_rest() {
    let l = Launcher::with_env(&[("GARENNE_NAMES_POLL_MS", "100")]);
    let (dir, repo) = (l.core.dir.clone(), repo_with_origin(&l.core.dir));
    let api = dir.join("core-bin/api");
    std::fs::write(&api, "").unwrap();
    // 人が verbose を有効にしていると、途中のものも入った並びで返る
    fake(
        &l,
        &format!(
            r#"cat > '{0}/names.in'; touch '{0}/asked'
if grep -q だめ '{0}/names.in'; then exit 1; fi
python3 -c '
import json
q = json.load(open("{0}/names.in"))
names = [dict(id=t["id"], short="よい名前") for t in q["tickets"]]
print(json.dumps([dict(type="system"), dict(type="result", result=json.dumps(dict(names=names)))]))'"#,
            dir.display()
        ),
    );
    let add = |t: &str| ok(&l.cli(&["ticket", "add", t, "--cwd", repo.to_str().unwrap()])).trim().to_string();
    let (bad, good) = (add("だめなもの"), add("よいもの"));
    let log = || std::fs::read_to_string(l.core.data().join("names.jsonl")).unwrap_or_default();
    let end = Instant::now() + Duration::from_secs(20);
    while !log().contains("認証の種類") {
        assert!(Instant::now() < end, "{}\n{}", log(), l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!dir.join("asked").exists());
    std::fs::remove_file(&api).unwrap();
    until(&l, &good, "よい名前".into());
    assert_eq!(show(&l, &bad)["short"], serde_json::Value::Null);
}

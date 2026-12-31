//! 画面でのチケットと routine

use crate::harness::*;
use serde_json::{Value, json};

fn done(r: Value) -> Value {
    assert_eq!(r["ok"], true, "{r}");
    r
}

fn refused(r: Value, why: &str) {
    assert!(r["ok"] == false && r["error"].as_str().unwrap().contains(why), "{r}");
}

fn ticket(s: &mut Screen, title: &str) -> Value {
    let b = done(s.ask(json!({"op": "board"})));
    let list = b["board"]["tickets"].as_array().unwrap();
    list.iter().find(|t| t["title"] == title).unwrap_or_else(|| panic!("{title} が無い: {b}")).clone()
}

fn records(l: &Launcher, file: &str) -> Vec<Value> {
    let text = std::fs::read_to_string(l.core.dir.join("data").join(file)).unwrap();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn the_human_handles_tickets_on_the_screen() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let imp = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let mut s = Screen::subscribed(&l.core.dir);

    // 画面で書いたものは、人が書いたもの(未着手)として、画面の印を付けて残る
    let add = |title: &str, repo: &str| json!({"op": "ticket_add", "title": title, "body": "説明", "repo": repo, "priority": "high"});
    done(s.ask(add("Alpha", repo)));
    refused(s.ask(add("  ", repo)), "題");
    refused(s.ask(add("Alpha", "proj")), "絶対パス");
    let a = ticket(&mut s, "Alpha");
    assert_eq!((&a["state"], &a["by"], &a["body"]), (&"todo".into(), &"人".into(), &"説明".into()));
    let made = &records(&l, "tickets.jsonl")[0];
    assert!(made["ticket"]["screen"] == true && made["ticket"]["by"].is_null() && made["at_ms"].is_u64(), "{made}");

    // セッションが書いた候補は、数が押し出しで届き、誰が書いたかを ID でなく示す
    let c = ok(&l.cli_as(Some(&imp), &["ticket", "add", "Beta", "--cwd", repo, "--after", a["id"].as_str().unwrap()]));
    let c = c.trim();
    while s.line()["board"]["candidates"] != 1 {}
    let b = ticket(&mut s, "Beta");
    assert_eq!((&b["state"], &b["by"]), (&"candidate".into(), &"ほかのセッション".into()));
    assert_eq!(b["waiting"], json!(["Alpha"]));

    // 見ていた状態から変わっていれば断る。選ぶ・取りやめる・戻す
    refused(s.ask(json!({"op": "ticket_pick", "ticket": c, "seen": "cancelled"})), "候補になっている");
    done(s.ask(json!({"op": "ticket_pick", "ticket": c, "seen": "candidate"})));
    refused(s.ask(json!({"op": "ticket_cancel", "ticket": c, "seen": "candidate"})), "未着手になっている");
    done(s.ask(json!({"op": "ticket_cancel", "ticket": c, "seen": "todo"})));
    assert_eq!(ticket(&mut s, "Beta")["state"], "cancelled");
    done(s.ask(json!({"op": "ticket_pick", "ticket": c, "seen": "cancelled"})));
    let moves: Vec<_> = records(&l, "tickets.jsonl").into_iter().filter(|r| r["t"] == "moved").collect();
    assert!(moves.len() == 3 && moves.iter().all(|m| m["moved"]["screen"] == true && m["moved"]["by"].is_null()));

    // CLI からのものには、画面の印を付けない
    ok(&l.cli(&["ticket", "cancel", c]));
    assert!(records(&l, "tickets.jsonl").pop().unwrap()["moved"]["screen"].is_null());
}

#[test]
fn a_routine_is_turned_on_after_its_content_is_shown() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let conf = dir.join("config/garenne/routines");
    std::fs::create_dir_all(&conf).unwrap();
    let write = |goal: &str| {
        let text = format!(
            "title = \"手入れ\"\ngoal = \"{goal}\"\nwhen = \"FREQ=WEEKLY;BYDAY=SA;BYHOUR=10\"\nrepo = \"{}\"\n",
            repo.display()
        );
        std::fs::write(conf.join("care.toml"), text).unwrap();
    };
    write("直す");
    std::fs::write(conf.join("broken.toml"), "title = 1\n").unwrap();
    let mut s = Screen::subscribed(&l.core.dir);
    let mut list = || done(s.ask(json!({"op": "board"})))["board"]["routines"].clone();
    let before = list();
    assert!(before[0]["error"].is_string() && before[0]["config"].is_null(), "{before}");
    assert_eq!((&before[1]["on"], &before[1]["when"]), (&false.into(), &"毎週土 10:00".into()));

    // 見せた中身と違えば、オンにしない
    let on = |config: &Value| json!({"op": "routine_on", "name": "care", "config": config});
    let seen = before[1]["config"].clone();
    write("別のこと");
    refused(s.ask(on(&seen)), "見せたものから変わった");
    write("直す");
    done(s.ask(on(&seen)));
    let r = done(s.ask(json!({"op": "board"})))["board"]["routines"][1].clone();
    assert!(r["on"] == true && r["next_ms"].is_u64(), "{r}");
    done(s.ask(json!({"op": "routine_off", "name": "care"})));
    refused(s.ask(json!({"op": "routine_off", "name": "care"})), "オンになっていない");
    let kept = records(&l, "routines.jsonl");
    assert_eq!(
        kept.iter().map(|r| (&r["t"], &r["screen"])).collect::<Vec<_>>(),
        [(&"on".into(), &true.into()), (&"off".into(), &true.into())]
    );
    assert_eq!(kept[0]["config"], seen);

    // 流した回の結果が出る
    let id = ok(&l.cli(&["routine", "run", "care"]));
    ok(&l.cli(&["ticket", "done", id.trim()]));
    let r = done(s.ask(json!({"op": "board"})))["board"]["routines"][1].clone();
    assert_eq!(r["last"]["state"], "done", "{r}");
}

#[test]
fn tickets_are_listed_even_if_the_routines_folder_is_unreadable() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let conf = dir.join("config/garenne/routines");
    std::fs::create_dir_all(conf.parent().unwrap()).unwrap();
    std::fs::write(&conf, "").unwrap();
    let imp = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let mut s = Screen::subscribed(&l.core.dir);

    // 候補の数も一覧も出て、読めないわけは routine の側に出る
    ok(&l.cli_as(Some(&imp), &["ticket", "add", "Alpha", "--cwd", repo.to_str().unwrap()]));
    while s.line()["board"]["candidates"] != 1 {}
    assert_eq!(ticket(&mut s, "Alpha")["state"], "candidate");
    let mut list = || done(s.ask(json!({"op": "board"})))["board"]["routines"].clone();
    let r = list();
    assert!(r.as_array().unwrap().len() == 1 && r[0]["on"] == false, "{r}");
    assert!(r[0]["error"].as_str().unwrap().contains("config/garenne/routines が読めない"), "{r}");

    // 読めるようになれば、本体を立て直さなくても戻る
    std::fs::remove_file(&conf).unwrap();
    std::fs::create_dir(&conf).unwrap();
    assert_eq!(list(), json!([]));
    std::fs::write(conf.join("broken.toml"), "title = 1\n").unwrap();
    assert_eq!(list()[0]["name"], "broken");
}

#[test]
fn turning_a_slide_marks_only_that_slide() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let as_desk = |args: &[&str]| ok(&l.cli_as(Some(&desk), args)).trim().to_string();
    let q = as_desk(&["ask", "どちら", "--option", "あ", "あになる", "--option", "い", "いになる"]);
    let tickets = ["Alpha", "Beta"].map(|t| as_desk(&["ticket", "add", t, "--cwd", repo.to_str().unwrap()]));
    let mut s = Screen::subscribed(&l.core.dir);
    let mut ask = |op: serde_json::Value| done(s.ask(op))["unread"].clone();
    let ids = |u: &serde_json::Value| -> Vec<String> {
        u["slides"].as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect()
    };
    // 答えを待っている質問が先。どのリポジトリのものかも分かる。見ただけでは減らない
    let first = ask(json!({"op": "unread"}));
    let all = [format!("ask:{q}"), format!("job:{}", tickets[0]), format!("job:{}", tickets[1])];
    assert_eq!((ids(&first), &first["count"], &first["slides"][0]["ask"]), (all.to_vec(), &json!(3), &json!(q)));
    // どの1枚にも、リポジトリと仕事の名前がある
    let repo = repo.file_name().unwrap().to_str().unwrap();
    assert_eq!((&first["slides"][1]["repo"], &first["slides"][1]["work"]), (&json!(repo), &json!("Alpha")));
    assert_eq!(ids(&ask(json!({"op": "unread"}))), all);
    // めくった1枚だけを読んだとする。飛ばしたものは残る
    let keys = |i: usize| json!([first["slides"][i]["items"][0]["events"][0]["key"]]);
    let left = ask(json!({"op": "unread_read", "keys": keys(1)}));
    assert_eq!((ids(&left), &left["count"]), (vec![all[0].clone(), all[2].clone()], &json!(2)));
    // 戻すと、また出る
    assert_eq!(ids(&ask(json!({"op": "unread_back", "keys": keys(1)}))), all);
}

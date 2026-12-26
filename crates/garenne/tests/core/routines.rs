//! routine

use crate::harness::*;
use serde_json::Value;
use std::time::{Duration, Instant};

const DAY: u64 = 24 * 3_600_000;
const T: u64 = 1_798_000_000_000;

fn tickets(l: &Launcher) -> Vec<Value> {
    serde_json::from_str(&ok(&l.cli(&["ticket", "list", "--all", "--json"]))).unwrap()
}

fn routine(l: &Launcher) -> Value {
    serde_json::from_str::<Vec<Value>>(&ok(&l.cli(&["routine", "--json"]))).unwrap().remove(0)
}

fn until(l: &Launcher, what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < deadline, "{what}: {}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn refused(l: &Launcher, who: Option<&str>, args: &[&str], why: &str) {
    let o = l.cli_as(who, args);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains(why), "{o:?}");
}

#[test]
fn a_routine_writes_one_ticket_when_its_time_comes() {
    let clock = std::env::temp_dir().join(format!("garenne-clock-{}", std::process::id()));
    let set = |ms: u64| {
        // 書きかけを読まれないように、置き換える
        let new = clock.with_extension("new");
        std::fs::write(&new, ms.to_string()).unwrap();
        std::fs::rename(new, &clock).unwrap();
    };
    set(T);
    let l = Launcher::with_env(&[
        ("GARENNE_ROUTINE_CLOCK", clock.to_str().unwrap()),
        ("GARENNE_ROUTINE_POLL_MS", "50"),
        ("GARENNE_WAKE_GATHER_MS", "100"),
    ]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let conf = dir.join("config/garenne/routines");
    std::fs::create_dir_all(&conf).unwrap();
    let write = |goal: &str| {
        let repo = repo.display();
        let when = "FREQ=WEEKLY;BYDAY=SA;BYHOUR=10";
        let text = format!("title = \"手入れ\"\ngoal = \"{goal}\"\nwhen = \"{when}\"\nrepo = \"{repo}\"\n");
        std::fs::write(conf.join("care.toml"), text).unwrap();
    };
    write("直す");
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let quiet = |n: usize| {
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(tickets(&l).len(), n);
    };

    // 既定はオフ。オンにできるのは人だけ
    set(T + 8 * DAY);
    quiet(0);
    refused(&l, Some(&desk), &["routine", "on", "care"], "人だけ");
    refused(&l, Some(&desk), &["routine", "run", "care"], "人だけ");
    refused(&l, None, &["routine", "on", "nai"], "ファイルが無い");
    refused(&l, None, &["routine", "on", "Care"], "英小文字");
    let on = ok(&l.cli(&["routine", "on", "care"]));
    assert!(on.contains("オン") && on.contains("毎週土 10:00") && on.contains("直す"), "{on}");
    quiet(0);
    // 何週も過ぎていても、1枚だけ書き、窓口を起こす
    set(T + 40 * DAY);
    until(&l, "書かない", || !tickets(&l).is_empty());
    quiet(1);
    let t = &tickets(&l)[0];
    assert_eq!(
        (&t["state"], &t["title"], &t["body"], &t["routine"]),
        (&"todo".into(), &"手入れ".into(), &"直す".into(), &"care".into())
    );
    let id = t["id"].as_str().unwrap();
    let notices = || -> Vec<Value> {
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", &desk, "--json"]))).unwrap()
    };
    until(&l, "起こさない", || notices().iter().any(|n| n["wake"] == true));
    let shown = ok(&l.cli(&["ticket", "show", id]));
    assert!(shown.contains("routine care"), "{shown}");

    // 前の回が残っていれば飛ばし、次の回へ進む
    set(T + 48 * DAY);
    until(&l, "飛ばさない", || routine(&l)["skipped"]["why"].as_str().is_some_and(|w| w.contains(id)));
    assert!(routine(&l)["next_ms"].as_u64().unwrap() > T + 48 * DAY);
    refused(&l, None, &["routine", "run", "care"], "前の回のチケット");
    quiet(1);
    ok(&l.cli(&["ticket", "done", id]));
    quiet(1);
    set(T + 56 * DAY);
    until(&l, "書かない", || tickets(&l).len() == 2);
    let r = routine(&l);
    assert_eq!((&r["last"]["state"], &r["skipped"]), (&"todo".into(), &Value::Null));

    // 中身が変わったら、オフに戻して窓口に知らせる。オフのままでも、人は今すぐ流せる
    write("別のこと");
    until(&l, "知らせない", || notices().iter().any(|n| n["body"].as_str().unwrap().contains("オフに戻した")));
    let r = routine(&l);
    assert_eq!((&r["on"], &r["next_ms"]), (&false.into(), &Value::Null));
    ok(&l.cli(&["ticket", "cancel", r["last"]["id"].as_str().unwrap()]));
    let id = ok(&l.cli(&["routine", "run", "care"])).trim().to_string();
    assert_eq!(routine(&l)["last"]["id"], id.as_str());
    ok(&l.cli(&["ticket", "done", &id]));
    set(T + 80 * DAY);
    quiet(3);

    // 読めないものは、理由を出す
    std::fs::write(conf.join("care.toml"), "title = 1\n").unwrap();
    assert!(ok(&l.cli(&["routine"])).contains("読めない"));
    let _ = std::fs::remove_file(clock);
}

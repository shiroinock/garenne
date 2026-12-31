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

/// 使用量を聞いているあいだに時刻が進んでも(Mac が寝て起きた、など)、古い数字で見送って、その回を逃さない
#[test]
fn a_spare_routine_asks_again_when_time_jumps_while_it_asks_for_usage() {
    const HOUR: u64 = 3_600_000;
    let clock = std::env::temp_dir().join(format!("garenne-clock-jump-{}", std::process::id()));
    let set = |ms: u64| {
        let new = clock.with_extension("new");
        std::fs::write(&new, ms.to_string()).unwrap();
        std::fs::rename(new, &clock).unwrap();
    };
    set(T);
    let l = Launcher::with_env(&[
        ("GARENNE_ROUTINE_CLOCK", clock.to_str().unwrap()),
        ("GARENNE_ROUTINE_POLL_MS", "50"),
        // 使用量を聞くのは、routine の時刻が来たときだけにする
        ("GARENNE_USAGE_POLL_MS", "999999999999"),
    ]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let (asked, go) = (dir.join("asked"), dir.join("go"));
    let resets = (T + 7 * DAY) / 1000;
    // 聞かれたら印を置き、許しが出るまで答えない
    let script = format!(
        "#!/bin/sh\nread a; read b; read c\ntouch '{}'\nwhile [ ! -e '{}' ]; do sleep 0.05; done\necho '{{\"id\":2,\"result\":{{\"rateLimits\":{{\"primary\":{{\"usedPercent\":5,\"windowDurationMins\":10080,\"resetsAt\":{resets}}}}}}}}}'\nexec sleep 600\n",
        asked.display(),
        go.display()
    );
    let codex = dir.join("core-bin/codex");
    std::fs::write(codex.with_extension("new"), script).unwrap();
    std::fs::set_permissions(codex.with_extension("new"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::rename(codex.with_extension("new"), &codex).unwrap();
    let conf = dir.join("config/garenne/routines");
    std::fs::create_dir_all(&conf).unwrap();
    let text = format!(
        "title = \"care\"\ngoal = \"直す\"\nwhen = \"FREQ=DAILY;BYHOUR=0,6,12,18\"\nrepo = \"{}\"\n[spare]\nagents = [\"codex\"]\n",
        repo.display()
    );
    std::fs::write(conf.join("care.toml"), text).unwrap();
    set(T + 2 * DAY);
    ok(&l.cli(&["routine", "on", "care"]));
    // 1日より前の数字(余りの見込みに要る)
    let before = serde_json::json!({ "at_ms": T + 2 * DAY, "agent": "codex", "windows": [{ "name": "週", "used": 5, "resets_ms": resets * 1000 }] });
    let usage = l.core.data().join("usage.jsonl");
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&usage).unwrap();
    std::io::Write::write_all(&mut f, format!("{before}\n").as_bytes()).unwrap();
    let looked = || -> Vec<Value> {
        let text = std::fs::read_to_string(l.core.data().join("routines.jsonl")).unwrap();
        let all = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
        all.filter(|v| v["t"] != "on").collect()
    };

    let _ = std::fs::remove_file(&asked);
    set(T + 2 * DAY + 6 * HOUR);
    until(&l, "使用量を聞かない", || asked.exists());
    set(T + 5 * DAY);
    std::fs::write(&go, "").unwrap();
    // 進んだ先の時刻で聞き直してから、溜まった回をまとめて1回だけ見る
    until(&l, "見ない", || !looked().is_empty());
    let all = looked();
    assert!(all.len() == 1 && all[0]["t"] == "wrote" && tickets(&l).len() == 1, "{all:?}");
    assert!(all[0]["looks"][0]["used_ms"].as_u64().unwrap() >= T + 5 * DAY, "{all:?}");
    // 時刻が進む前に聞き始めた答えは、いつの数字か分からないので、進む前の時刻のものとして残さない
    let text = std::fs::read_to_string(usage).unwrap();
    let mut lines = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
    let jumped = (T + 2 * DAY + 6 * HOUR)..(T + 5 * DAY);
    assert!(!lines.any(|v| v["agent"] == "codex" && jumped.contains(&v["at_ms"].as_u64().unwrap())), "{text}");
    let _ = std::fs::remove_file(clock);
}

#[test]
fn a_spare_routine_starts_only_when_the_week_would_end_with_quota_left() {
    const HOUR: u64 = 3_600_000;
    let clock = std::env::temp_dir().join(format!("garenne-clock-spare-{}", std::process::id()));
    let set = |ms: u64| {
        let new = clock.with_extension("new");
        std::fs::write(&new, ms.to_string()).unwrap();
        std::fs::rename(new, &clock).unwrap();
    };
    set(T);
    let l = Launcher::with_env(&[
        ("GARENNE_ROUTINE_CLOCK", clock.to_str().unwrap()),
        ("GARENNE_ROUTINE_POLL_MS", "50"),
        ("GARENNE_USAGE_POLL_MS", "300"),
    ]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    // 週は T から始まる。claude は使い切りそうで、codex は余りそう
    let resets = (T + 7 * DAY) / 1000;
    let fake = |name: &str, script: String| {
        let p = dir.join("core-bin").join(name);
        let tmp = p.with_extension("new");
        std::fs::write(&tmp, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::rename(tmp, p).unwrap();
    };
    // 時計が `at` に来るまでは `old`、来たら `new` を答える(先に数字だけ替えると、混んでいるときに、前の時刻のものとして残る)
    let used = |old: u32, new: u32, at: u64| {
        fake("claude", "exit 1".into());
        fake(
            "codex",
            format!(
                "read a; read b; read c\nused={old}; [ \"$(cat '{}')\" -ge {at} ] && used={new}\necho '{{\"id\":2,\"result\":{{\"rateLimits\":{{\"primary\":{{\"usedPercent\":'$used',\"windowDurationMins\":10080,\"resetsAt\":{resets}}}}}}}}}'\nexec sleep 600",
                clock.display()
            ),
        );
    };
    let conf = dir.join("config/garenne/routines");
    std::fs::create_dir_all(&conf).unwrap();
    for name in ["care", "more"] {
        let text = format!(
            "title = \"{name}\"\ngoal = \"直す\"\nwhen = \"FREQ=DAILY;BYHOUR=0,6,12,18\"\nrepo = \"{}\"\n[spare]\nagents = [\"claude\", \"codex\"]\n",
            repo.display()
        );
        std::fs::write(conf.join(format!("{name}.toml")), text).unwrap();
    }
    let codex_seen = |used: u32, at: u64| {
        let seen = || {
            let text = std::fs::read_to_string(l.core.data().join("usage.jsonl")).unwrap_or_default();
            text.lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .any(|v| v["agent"] == "codex" && v["windows"][0]["used"] == used && v["at_ms"].as_u64().unwrap() >= at)
        };
        until(&l, "使用量を残さない", seen);
    };
    let looked = |name: &str| -> Vec<Value> {
        let text = std::fs::read_to_string(l.core.data().join("routines.jsonl")).unwrap();
        let all = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
        all.filter(|v| v["name"] == name && v["t"] != "on").collect()
    };
    used(5, 5, 0);
    set(T + 2 * DAY);
    codex_seen(5, T + 2 * DAY);
    assert!(
        ok(&l.cli(&["routine", "on", "care"])).contains("週の枠(claude、無ければ codex)が、人の分の 40% を残しても")
    );

    // 週の前半は始めず、見送ったわけと数字を残す
    set(T + 2 * DAY + 6 * HOUR);
    until(&l, "見送らない", || looked("care").len() == 1);
    let s = &looked("care")[0];
    assert!(s["t"] == "skipped" && s["why"].as_str().unwrap().contains("前半"), "{s}");
    assert_eq!((&s["looks"][1]["agent"], &s["looks"][1]["used"]), (&"codex".into(), &5.into()));
    assert!(tickets(&l).is_empty());

    // 後半で余りそうなら、余っているほうに渡すチケットを1枚書く。長く空いたあとでも、数字を聞き直す
    ok(&l.cli(&["routine", "on", "more"]));
    used(5, 10, T + 5 * DAY);
    set(T + 5 * DAY);
    until(&l, "書かない", || !tickets(&l).is_empty() && looked("more").len() == 1);
    let t = tickets(&l).remove(0);
    assert_eq!((&t["title"], &t["spare"], tickets(&l).len()), (&"care".into(), &"codex".into(), 1));
    assert!(t["body"].as_str().unwrap().contains("新しいタスクリードは codex で立てる"), "{t}");
    // 平均の速さなら 86% 余るが、前の数字からの 5% を1日で使ったと見て、少なめに見込む
    let wrote = looked("care").pop().unwrap();
    assert_eq!(
        (&wrote["t"], &wrote["spare"], &wrote["looks"][1]["left"]),
        (&"wrote".into(), &"codex".into(), &80.into())
    );
    // 余った枠で始めるのは、全部で1枚まで
    assert!(looked("more")[0]["why"].as_str().unwrap().contains("まだ終わっていない"), "{:?}", looked("more"));
    let id = t["id"].as_str().unwrap().to_string();
    assert!(ok(&l.cli(&["ticket", "show", &id])).contains("codex の週の枠が余りそう"));

    // 余っていないほうのモデルの名前では立てず、余っていないほうのリードにも(人の言葉が無ければ)渡さない
    crate::harness::allow_without_conditions(&l, &id);
    let start = ["ticket", "start", &id, "--why", "x", "--model", "opus"];
    refused(&l, None, &start, "--agent codex も付けて");
    let task = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "claude の仕事"])).trim().to_string();
    refused(&l, None, &["ticket", "give", &id, "--to", &task, "--why", "x"], "codex でない");

    // 人の頼んだチケットが待っていれば始めない
    ok(&l.cli(&["ticket", "done", &id]));
    let mine = ok(&l.cli(&["ticket", "add", "人の頼み", "--cwd", repo.to_str().unwrap()])).trim().to_string();
    set(T + 5 * DAY + 6 * HOUR);
    until(&l, "見送らない", || looked("more").len() == 2);
    assert!(looked("more")[1]["why"].as_str().unwrap().contains("未着手のチケットが 1 件"), "{:?}", looked("more"));
    ok(&l.cli(&["ticket", "done", &mine]));

    // この1日で急に増えたら始めない
    used(10, 60, T + 5 * DAY + 12 * HOUR);
    set(T + 5 * DAY + 12 * HOUR);
    until(&l, "見送らない", || looked("more").len() == 3);
    assert!(looked("more")[2]["why"].as_str().unwrap().contains("急に増えた"), "{:?}", looked("more"));
    assert_eq!(tickets(&l).len(), 2);
    let stats: Value = serde_json::from_str(&ok(&l.cli(&["stats", "--json"]))).unwrap();
    assert!(stats["now"]["spare"].is_object(), "{stats}");
    let _ = std::fs::remove_file(clock);
}

/// クラウドに頼んだもの・これから頼むものは、手元で待っているものに数えない(#244 の指摘 13)
#[test]
fn work_for_the_cloud_does_not_keep_a_spare_routine_from_starting() {
    let clock = std::env::temp_dir().join(format!("garenne-clock-cloud-{}", std::process::id()));
    let set = |ms: u64| {
        let new = clock.with_extension("new");
        std::fs::write(&new, ms.to_string()).unwrap();
        std::fs::rename(new, &clock).unwrap();
    };
    set(T + 2 * DAY);
    let l = Launcher::with_env(&[
        ("GARENNE_ROUTINE_CLOCK", clock.to_str().unwrap()),
        ("GARENNE_ROUTINE_POLL_MS", "50"),
        ("GARENNE_USAGE_POLL_MS", "999999999999"),
        ("GARENNE_CLOUD_POLL_MS", "200"),
    ]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    git_in(&repo, &["remote", "set-url", "origin", "https://github.com/o/pub.git"]);
    std::fs::write(dir.join("gh-prs/pub"), "PUBLIC\n").unwrap();
    let resets = (T + 7 * DAY) / 1000;
    let script = format!(
        "#!/bin/sh\nread a; read b; read c\necho '{{\"id\":2,\"result\":{{\"rateLimits\":{{\"primary\":{{\"usedPercent\":5,\"windowDurationMins\":10080,\"resetsAt\":{resets}}}}}}}}}'\nexec sleep 600\n"
    );
    let codex = dir.join("core-bin/codex");
    std::fs::write(codex.with_extension("new"), script).unwrap();
    std::fs::set_permissions(codex.with_extension("new"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::rename(codex.with_extension("new"), &codex).unwrap();
    let conf = dir.join("config/garenne/routines");
    std::fs::create_dir_all(&conf).unwrap();
    let text = format!(
        "title = \"care\"\ngoal = \"直す\"\nwhen = \"FREQ=DAILY;BYHOUR=0,6,12,18\"\nrepo = \"{}\"\n[spare]\nagents = [\"codex\"]\n",
        repo.display()
    );
    std::fs::write(conf.join("care.toml"), text).unwrap();
    // 1日より前の数字(余りの見込みに要る)
    let before = serde_json::json!({ "at_ms": T + 2 * DAY, "agent": "codex", "windows": [{ "name": "週", "used": 5, "resets_ms": resets * 1000 }] });
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(l.core.data().join("usage.jsonl")).unwrap();
    std::io::Write::write_all(&mut f, format!("{before}\n").as_bytes()).unwrap();
    // 1つは頼んであり、1つはこれから頼む
    let add = |title: &str| {
        let args = ["ticket", "add", title, "--place", "anywhere", "--cwd", repo.to_str().unwrap()];
        let id = ok(&l.cli(&args)).trim().to_string();
        until(&l, "クラウドに頼む番にならない", || {
            tickets(&l).iter().any(|t| t["id"] == id.as_str() && t["cloud"].is_object())
        });
        id
    };
    let sent = add("Alpha");
    crate::harness::allow_without_conditions(&l, &sent);
    ok(&l.cli(&["ticket", "cloud", &sent, "--sent", "s1", "--branch", "o/x"]));
    add("Beta");

    ok(&l.cli(&["routine", "on", "care"]));
    set(T + 5 * DAY);
    let looked = || {
        let text = std::fs::read_to_string(l.core.data().join("routines.jsonl")).unwrap();
        let all = text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap());
        all.filter(|v| v["t"] != "on").collect::<Vec<_>>()
    };
    until(&l, "見ない", || !looked().is_empty());
    assert_eq!(looked()[0]["t"], "wrote", "{}", looked()[0]);
    let _ = std::fs::remove_file(clock);
}

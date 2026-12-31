//! チケット

use crate::harness::*;
use serde_json::Value;
use std::process::Output;
use std::time::{Duration, Instant};

pub fn refused(o: Output, why: &str) {
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains(why), "{o:?}");
}

fn ticket(l: &Launcher, id: &str) -> Value {
    serde_json::from_str(&ok(&l.cli(&["ticket", "show", id, "--json"]))).unwrap()
}

fn leads(l: &Launcher) -> Value {
    serde_json::from_str(&ok(&l.cli(&["ticket", "leads", "--json"]))).unwrap()
}

pub fn unread(l: &Launcher, who: &str) -> Vec<Value> {
    serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", who, "--json"]))).unwrap()
}

pub fn until(l: &Launcher, what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < deadline, "{what}: {}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn tickets_are_written_picked_given_and_finished() {
    let mut l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let run = |l: &Launcher, who: Option<&str>, args: &[&str]| {
        ok(&l.cli_as(who, &[&["ticket"], args].concat())).trim().to_string()
    };
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let imp = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let (desk_, imp_) = (Some(desk.as_str()), Some(imp.as_str()));

    // 人が書いたものと、窓口が人の言葉を添えたものは未着手、ほかは候補
    let a = run(&l, None, &["add", "Alpha", "--cwd", repo, "--body", "アルファの説明"]);
    let b = run(
        &l,
        desk_,
        &["add", "Beta", "--cwd", repo, "--priority", "high", "--after", &a, "--human", "Beta もやって"],
    );
    let c = run(&l, imp_, &["add", "Gamma", "--cwd", repo]);
    assert_eq!(ticket(&l, &a)["state"], "todo");
    assert_eq!((&ticket(&l, &b)["state"], &ticket(&l, &b)["said"]), (&"todo".into(), &"Beta もやって".into()));
    let e = run(&l, desk_, &["add", "Eps", "--cwd", repo]);
    assert_eq!(ticket(&l, &e)["state"], "candidate");
    refused(l.cli_as(imp_, &["ticket", "add", "Zzz", "--cwd", repo, "--human", "よい"]), "人が決める");
    // 着手してよいと言ったのは、取り消せる
    run(&l, desk_, &["pick", &e, "--human", "Eps も"]);
    refused(l.cli_as(desk_, &["ticket", "unpick", &e]), "--human");
    run(&l, None, &["unpick", &e]);
    assert_eq!(ticket(&l, &e)["state"], "candidate");
    refused(l.cli(&["ticket", "unpick", &e]), "未着手のものだけ");
    assert_eq!((&ticket(&l, &c)["state"], &ticket(&l, &c)["by"]), (&"candidate".into(), &imp.as_str().into()));

    // 候補は、人が選ぶまで渡せない。窓口は、人の言葉を添えて選ぶ
    refused(l.cli_as(desk_, &["ticket", "start", &c, "--why", "x"]), "人が選ぶ");
    refused(l.cli_as(desk_, &["ticket", "pick", &c]), "--human");
    refused(l.cli_as(imp_, &["ticket", "pick", &c, "--human", "よい"]), "人が決める");
    run(&l, desk_, &["pick", &c, "--human", "それもやって"]);
    assert_eq!(ticket(&l, &c)["moves"][0]["said"], "それもやって");
    refused(l.cli_as(imp_, &["ticket", "edit", &c, "--title", "書き換え"]), "直せるのは");
    // 先に済ませるものが残っていれば渡せない。渡せるのは人と窓口だけで、理由が要る
    refused(l.cli_as(desk_, &["ticket", "start", &b, "--why", "x"]), "前に済ませるものが残っている");
    refused(l.cli_as(imp_, &["ticket", "start", &a, "--why", "x"]), "人とメインエージェントだけ");
    refused(l.cli_as(desk_, &["ticket", "start", &a, "--why", " "]), "理由");

    // 新しいリードに渡す
    crate::harness::allow_without_conditions(&l, &a);
    let task = run(&l, desk_, &["start", &a, "--why", "どのタスクリードとも重ならない"]);
    let t = task_json(&l, &task);
    let lead = t["lead"].as_str().unwrap().to_string();
    let lead_ = Some(lead.as_str());
    let prompt = l.out_of("claude", &lead).join("\n");
    assert!(prompt.contains("アルファの説明") && prompt.contains(&format!("garenne ticket done {a}")), "{prompt}");
    let got = ticket(&l, &a);
    assert_eq!(got["state"], "assigned");
    assert_eq!(got["moves"][0]["why"], "どのタスクリードとも重ならない");
    assert_eq!(got["moves"][0]["assignee"], serde_json::json!({ "task": task, "lead": lead }));

    // 材料:変えているファイル(コミット済みと未コミット)と、抱えているチケット、渡せるもの
    let slot = std::path::PathBuf::from(t["worktree"].as_str().unwrap());
    std::fs::write(slot.join("a.txt"), "a\n").unwrap();
    git_in(&slot, &["add", "."]);
    git_in(&slot, &["commit", "--quiet", "-m", "work"]);
    std::fs::write(slot.join("新しい.txt"), "b\n").unwrap();
    let m = leads(&l);
    assert_eq!((&m["max"], &m["running"], &m["ready"][0]["id"]), (&8.into(), &1.into(), &c.as_str().into()));
    let v = &m["tasks"][0];
    assert_eq!((&v["running"], &v["free"], &v["tickets"][0]["id"]), (&true.into(), &false.into(), &a.as_str().into()));
    assert_eq!(
        v["files"],
        serde_json::json!([
            { "path": "a.txt", "committed": true, "uncommitted": false },
            { "path": "新しい.txt", "committed": false, "uncommitted": true },
        ])
    );
    // 人向けの出力は、セッションの ID でなく、仕事と役で呼ぶ
    for args in [&["ticket", "leads"][..], &["ticket", "list"], &["ticket", "show", &a]] {
        let out = ok(&l.cli(args));
        assert!(out.contains("「Alpha」のタスクリード") && !out.contains(&lead), "{out}");
    }

    // 続けて頼む:知らせで届き、理由が残る
    crate::harness::allow_without_conditions(&l, &c);
    run(&l, desk_, &["give", &c, "--to", &task, "--why", "同じファイルを触っている"]);
    let n = unread(&l, &lead);
    assert_eq!(n[0]["from"], desk.as_str());
    let body = n[0]["body"].as_str().unwrap();
    assert!(body.contains("Gamma") && body.contains("同じファイルを触っている"), "{body}");
    assert_eq!(ticket(&l, &c)["moves"][1]["assignee"]["added"], true);

    // 画面の仕事の中身には、渡したチケットが渡した順に出る。チケットから立てた仕事の説明は写しなので付けない
    let mut s = Screen::subscribed(&l.core.dir);
    let r = s.ask(serde_json::json!({"op": "task", "task": task}));
    let titles: Vec<_> = r["task"]["tickets"].as_array().unwrap().iter().map(|t| t["title"].clone()).collect();
    assert!(titles == ["Alpha", "Gamma"] && r["task"]["body"].is_null(), "{r}");

    // 済んだと伝えられるのは、担当のリード。先のものが済めば渡せる
    refused(l.cli_as(imp_, &["ticket", "done", &a]), "担当するタスクリードだけ");
    refused(l.cli_as(lead_, &["ticket", "done", &a]), "--why");
    run(&l, lead_, &["done", &a, "--why", "調べて伝えた"]);
    assert_eq!(leads(&l)["ready"][0]["id"], b.as_str());

    // 上限を超えるなら、人の言葉が要る
    std::fs::create_dir_all(dir.join("config/garenne")).unwrap();
    std::fs::write(dir.join("config/garenne/tickets.toml"), "max_leads = 1\n[room]\ngap_minutes = 0\n").unwrap();
    crate::harness::allow_without_conditions(&l, &b);
    refused(l.cli_as(desk_, &["ticket", "start", &b, "--why", "急ぎ"]), "上限(1 人)");
    let task2 = run(&l, desk_, &["start", &b, "--why", "急ぎ", "--human", "増やしてよい"]);
    // 担当を変えてよいという言葉だけでは、上限を超えられない
    let o = l.cli_as(desk_, &["ticket", "start", &c, "--why", "x", "--human", "別のタスクリードに移して"]);
    refused(o, "タスクリードを外し");

    // 担当を変えるのは人が決める。外れたリードにも伝える
    refused(l.cli_as(desk_, &["ticket", "give", &c, "--to", &task2, "--why", "x"]), "--human");
    run(&l, None, &["give", &c, "--to", &task2, "--why", "こちらが近い"]);
    assert_eq!(ticket(&l, &c)["moves"][2]["assignee"]["task"], task2.as_str());
    assert!(unread(&l, &lead).last().unwrap()["body"].as_str().unwrap().contains("に移った"));

    // 本体を立て直しても残る
    let before = ticket(&l, &c);
    l.crash_and_restart();
    assert_eq!(ticket(&l, &c), before);

    // 書いた本人は、候補のうちは直せて取りやめられる
    let d = run(&l, imp_, &["add", "Delta", "--cwd", repo]);
    run(&l, imp_, &["edit", &d, "--title", "Delta 2"]);
    run(&l, imp_, &["cancel", &d]);
    assert!(!ok(&l.cli(&["ticket", "list"])).contains(&d));
    assert!(ok(&l.cli(&["ticket", "list", "--all"])).contains("Delta 2"));
}

/// 前の版で、人の言葉が無いまま未着手になっていたものを、1回だけ候補に移して窓口に知らせる
#[test]
fn old_tickets_without_the_human_word_become_candidates_once() {
    let mut l = Launcher::new();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    l.crash();
    let made = |id: &str, by: Option<&str>, state: &str| serde_json::json!({ "v": 1, "at_ms": 1, "t": "created", "ticket": { "id": id, "title": format!("題 {id}"), "repo": "/r", "by": by, "state": state } });
    let to =
        |id: &str, m: serde_json::Value| serde_json::json!({ "v": 1, "at_ms": 2, "t": "moved", "id": id, "moved": m });
    let lines = [
        made("tk-human", None, "todo"),
        made("tk-desk", Some(&desk), "todo"),
        made("tk-after", Some(&desk), "todo"),
        made("tk-said", Some(&desk), "candidate"),
        to("tk-said", serde_json::json!({ "to": "todo", "by": desk, "said": "やって" })),
        made("tk-held", Some(&desk), "todo"),
        to("tk-held", serde_json::json!({ "to": "assigned", "by": desk, "assignee": { "task": "t-none" } })),
    ];
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(l.core.dir.join("data/tickets.jsonl"), text).unwrap();
    l.restart();
    let states = |l: &Launcher| {
        ["tk-human", "tk-desk", "tk-after", "tk-said", "tk-held"]
            .map(|id| ticket(l, id)["state"].as_str().unwrap().to_string())
    };
    assert_eq!(states(&l), ["todo", "candidate", "candidate", "todo", "assigned"]);
    let told = |l: &Launcher| {
        let got = unread(l, &desk).into_iter().filter(|n| n["body"].as_str().unwrap().contains("候補に移した"));
        got.map(|n| n["body"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while told(&l).is_empty() {
        assert!(std::time::Instant::now() < deadline, "{}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let body = &told(&l)[0];
    assert!(body.contains("2 件") && body.contains("題 tk-desk\ttk-desk") && !body.contains("tk-human"), "{body}");

    // 人が選んだものは、立て直しても残り、もう知らせない
    ok(&l.cli(&["ticket", "pick", "tk-desk"]));
    std::thread::sleep(Duration::from_millis(300));
    l.crash_and_restart();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((states(&l)[1].as_str(), told(&l).len()), ("todo", 1));
}

/// 余裕が無ければ断り、わけと数字を残す。余裕ができたら、窓口を起こす
#[test]
fn a_new_lead_waits_until_the_mac_has_room() {
    let l = Launcher::with_env(&[
        ("GARENNE_ROOM_POLL_MS", "100"),
        ("GARENNE_WAKE_GATHER_MS", "50"),
        ("GARENNE_WAKE_GAP_MS", "0"),
    ]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let desk_ = Some(desk.as_str());
    let first = ok(&l.cli_as(desk_, &["task", "new", "--cwd", repo, "Zeta"])).trim().to_string();
    let t = task_json(&l, &first);
    let slot = std::path::PathBuf::from(t["worktree"].as_str().unwrap());
    std::fs::write(slot.join("room.rs"), "x\n").unwrap();

    fake_mac(&dir, 30.0);
    let a = ok(&l.cli(&["ticket", "add", "Alpha", "--cwd", repo, "--body", "room.rs を直す"])).trim().to_string();
    until(&l, "起きない", || {
        unread(&l, &desk).iter().any(|n| n["body"].as_str().unwrap().contains("始めない:5分の負荷"))
    });
    crate::harness::allow_without_conditions(&l, &a);
    refused(l.cli_as(desk_, &["ticket", "start", &a, "--why", "x"]), "5分の負荷が 30.0(10.0 までで始める)");
    let m = leads(&l);
    assert_eq!(m["room"]["lacks"][0]["kind"], "cpu", "{m}");
    assert_eq!(m["overlaps"], serde_json::json!([{ "ticket": a, "task": first, "files": ["room.rs"] }]));
    // リードと窓口が直に立てるときも、同じものを見る。人が言ったか、人が自分で頼んだものは通す
    let lead = t["lead"].as_str().unwrap();
    for who in [desk_, Some(lead)] {
        refused(l.cli_as(who, &["task", "new", "--cwd", repo, "Eta"]), "5分の負荷");
    }
    ok(&l.cli_as(Some(lead), &["task", "new", "--cwd", repo, "Eta", "--human", "いいよ"]));
    ok(&l.cli(&["task", "new", "--cwd", repo, "Theta"]));
    // Mac の様子が分からなければ、始めない
    std::fs::write(dir.join("mac.json"), "").unwrap();
    refused(l.cli_as(desk_, &["ticket", "start", &a, "--why", "x"]), "Mac の様子を取れない");
    // 設定が読めなければ始めないが、人の言葉があれば通す
    let settings = dir.join("config/garenne/tickets.toml");
    let was = std::fs::read(&settings).unwrap();
    std::fs::write(&settings, "[room]\nlaod = 1\n").unwrap();
    refused(l.cli_as(desk_, &["task", "new", "--cwd", repo, "Iota"]), "始めない");
    ok(&l.cli_as(desk_, &["task", "new", "--cwd", repo, "Iota", "--human", "いいよ"]));
    std::fs::write(&settings, was).unwrap();

    // 前の「始めない」をまだ読んでいなくても、余裕ができた知らせは、読んだあとに届く
    let room = || unread(&l, &desk).iter().filter(|n| n["body"].as_str().unwrap().contains("余裕ができた。")).count();
    fake_mac(&dir, 1.0);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(room(), 0, "{}", l.log());
    ok(&l.cli_as(desk_, &["inbox"]));
    until(&l, "起きない", || room() == 1);
    // 断っても知らせてもいなければ、余裕が無くなってまたできても、起こさない
    ok(&l.cli_as(desk_, &["inbox"]));
    fake_mac(&dir, 30.0);
    std::thread::sleep(Duration::from_millis(500));
    fake_mac(&dir, 1.0);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(room(), 0, "{}", l.log());
    // 窓口が材料で「始めない」を見て待ったなら、渡せるチケットができて余裕もできたときに、1度だけ起こす
    ok(&l.cli_as(desk_, &["inbox"]));
    fake_mac(&dir, 30.0);
    let seen = ok(&l.cli_as(desk_, &["ticket", "leads"]));
    assert!(seen.contains("始めない:5分の負荷"), "{seen}");
    // 知らせが届く前にリードが子を立てても、窓口への知らせは残る
    fake_mac(&dir, 1.0);
    ok(&l.cli_as(Some(lead), &["task", "new", "--cwd", repo, "Kappa"]));
    until(&l, "起きない", || room() == 1);
    ok(&l.cli_as(desk_, &["inbox"]));
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(room(), 0, "{}", l.log());
    ok(&l.cli_as(desk_, &["ticket", "start", &a, "--why", "x"]));

    let text = std::fs::read_to_string(dir.join("data/starts.jsonl")).unwrap();
    let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let of = |t: &str| lines.iter().filter(|l| l["t"] == t).collect::<Vec<_>>();
    let human: Vec<bool> = of("started").iter().map(|l| l["human"] == true).collect();
    assert_eq!((human, of("passed").len()), (vec![false, true, true, false, false], 4), "{text}");
    assert!(of("looked").iter().any(|l| l["look"]["numbers"]["mac"]["load"] == 30.0), "{text}");
    let out = ok(&l.cli(&["stats"]));
    assert!(
        out.contains("始めた 5(0)")
            && out.contains("余裕が無かったわけ:CPU")
            && out.contains("見送った:5分の負荷が 30.0"),
        "{out}"
    );
}

/// 渡していないチケットは、マージ済みの PR を根拠に、人の言葉が無くても済みにでき、人は元の状態に戻せる
#[test]
fn a_ticket_finished_by_another_pr_is_closed_with_it() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let owner = dir.file_name().unwrap().to_str().unwrap().to_string();
    let url = |repo: &str, n: u32| format!("https://github.com/{repo}/pull/{n}");
    let write_pr = |n: u32, repo: &str, state: &str| {
        let text = serde_json::json!({ "url": url(repo, n), "state": state, "headRefOid": "" }).to_string();
        std::fs::write(dir.join(format!("gh-prs/{n}")), text).unwrap();
    };
    let mine = format!("{owner}/origin");
    write_pr(1, &mine, "MERGED");
    write_pr(2, &mine, "OPEN");
    write_pr(3, "other/repo", "MERGED");
    let start = |role: &str| ok(&l.cli(&["start", "claude", "--role", role])).trim().to_string();
    let (desk, imp) = (start("desk"), start("implement"));
    let task = ok(&l.cli(&["task", "new", "--cwd", repo, "Zeta"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    let add =
        |who: &str, title: &str| ok(&l.cli_as(Some(who), &["ticket", "add", title, "--cwd", repo])).trim().to_string();
    let done = |who: &str, id: &str, pr: &str| l.cli_as(Some(who), &["ticket", "done", id, "--by-pr", pr]);
    let (a, b) = (add(&imp, "候補"), add(&desk, "未着手"));
    ok(&l.cli(&["ticket", "pick", &b]));

    // 断るときに、この方法を書く
    refused(l.cli_as(Some(&desk), &["ticket", "done", &a]), &format!("ticket done {a} --by-pr"));
    refused(l.cli_as(Some(&desk), &["ticket", "cancel", &a]), &format!("ticket done {a} --by-pr"));
    refused(l.cli_as(Some(&lead), &["ticket", "done", &b]), &format!("ticket done {b} --by-pr"));
    refused(done(&desk, &a, &url(&mine, 2)), "まだマージされていない");
    refused(done(&desk, &a, &url("other/repo", 3)), "リポジトリ");
    let o = done(&desk, &a, "https://me:hunter2@github.com/o/r");
    assert!(!String::from_utf8_lossy(&o.stderr).contains("hunter2"), "{o:?}");
    refused(o, "URL で指す");
    // リードの役だけで、どのタスクのリードでもないセッションは通さない
    refused(done(&start("lead"), &a, &url(&mine, 1)), "タスクリードだけ");
    refused(done(&imp, &a, &url(&mine, 1)), "タスクリードだけ");
    assert_eq!(ticket(&l, &a)["state"], "candidate");

    ok(&done(&desk, &a, &url(&mine, 1)));
    ok(&done(&lead, &b, &url(&mine, 1)));
    refused(done(&desk, &a, &url(&mine, 1)), "もう済み");
    let got = ticket(&l, &a);
    assert_eq!((&got["state"], &got["moves"][0]["by"]), (&"done".into(), &desk.as_str().into()));
    assert_eq!(got["moves"][0]["by_pr"], serde_json::json!({ "url": url(&mine, 1), "was": "candidate" }));
    let shown = ok(&l.cli(&["ticket", "show", &a]));
    assert!(shown.contains(&url(&mine, 1)) && shown.contains("メインエージェントが付けた"), "{shown}");

    // 戻すのは人だけ。その前の状態に戻る(もう一度選べば、未着手になる)
    refused(l.cli_as(Some(&desk), &["ticket", "pick", &a]), "--human");
    let mut s = Screen::subscribed(&l.core.dir);
    let r = s.ask(serde_json::json!({"op": "ticket_pick", "ticket": a, "seen": "done"}));
    assert_eq!(r["ok"], true, "{r}");
    ok(&l.cli(&["ticket", "pick", &b]));
    assert_eq!((&ticket(&l, &a)["state"], &ticket(&l, &b)["state"]), (&"candidate".into(), &"todo".into()));
    ok(&l.cli(&["ticket", "pick", &a]));
    assert_eq!(ticket(&l, &a)["state"], "todo");

    // 担当がいるものは、担当のリードが伝える
    crate::harness::allow_without_conditions(&l, &b);
    ok(&l.cli(&["ticket", "give", &b, "--to", &task, "--why", "x"]));
    refused(done(&desk, &b, &url(&mine, 1)), "もうタスクリードに渡してある");
    // 担当を外してから、ほかの PR で済みにしたら、前の担当の仕事とは見ず、その仕事の札も消さない
    ok(&l.cli(&["ticket", "pick", &b]));
    ok(&done(&desk, &b, &url(&mine, 1)));
    let r = s.ask(serde_json::json!({"op": "board"}));
    let card = r["board"]["tickets"].as_array().unwrap().iter().find(|t| t["id"] == b.as_str()).unwrap();
    assert!(card["state"] == "done" && card["task"].is_null(), "{card}");
    assert!(r["board"]["loose"].as_array().unwrap().iter().any(|t| t["id"] == task.as_str()), "{r}");
}

#[test]
fn a_cleaned_up_task_settles_its_tickets() {
    let l = Launcher::with_env(&[("GARENNE_TASK_POLL_MS", "200")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let start = |title: &str| {
        let id = ok(&l.cli(&["ticket", "add", title, "--cwd", repo])).trim().to_string();
        // 振りの claude は、これがあると待っている(idle)と伝える
        let mut c = garenne();
        let d = &l.core.dir;
        let path = format!("{}:{}", d.join("bin").display(), std::env::var("PATH").unwrap());
        crate::harness::allow_without_conditions(&l, &id);
        let o = c.args(["ticket", "start", &id, "--why", "試す"]).env_remove("GARENNE_SESSION_ID");
        let o = o.env("GARENNE_CORE_SOCK", d.join("core.sock")).env("GARENNE_DATA_DIR", d.join("data"));
        let o = o.env("PATH", path).env("GARENNE_FAKE_IDLE", "1").output().unwrap();
        (id, ok(&o).trim().to_string())
    };
    // 完了と決めたタスクが片付けば、済みになる
    let (a, ta) = start("Alpha");
    ok(&l.cli(&["task", "done", &ta]));
    until(&l, "片付かない", || ticket(&l, &a)["state"] == "done");
    assert_eq!(task_json(&l, &ta)["closed"], true);

    // PR を取りやめて片付けたら、未着手に戻る
    let (b, tb) = start("Beta");
    ok(&l.cli(&["task", "pr", "plan", "--last", "--task", &tb, "やめる PR"]));
    ok(&l.cli(&["task", "pr", "drop", "--task", &tb, "1"]));
    ok(&l.cli(&["task", "clean", &tb]));
    assert_eq!(ticket(&l, &b)["state"], "todo");

    // あとから渡したチケットが済むまでは、本体が自分で片付けない
    let (c, tc) = start("Gamma");
    ok(&l.cli(&["ticket", "give", &b, "--to", &tc, "--why", "続けて"]));
    let lead = task_json(&l, &tc)["lead"].as_str().unwrap().to_string();
    ok(&l.cli_as(Some(&lead), &["inbox"]));
    ok(&l.cli(&["task", "done", &tc]));
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(task_json(&l, &tc)["closed"], Value::Null);
    ok(&l.cli_as(Some(&lead), &["ticket", "done", &b, "--why", "x"]));
    until(&l, "片付かない", || ticket(&l, &c)["state"] == "done");

    // 直に立てた仕事なら、チケットを足しても、立てたときの説明が画面に残る。終わった仕事は、画面の一覧から選べる
    let t = ok(&l.cli(&["task", "new", "--cwd", repo, "Zeta", "--body", "説明"])).trim().to_string();
    let z = ok(&l.cli(&["ticket", "add", "Eta", "--cwd", repo])).trim().to_string();
    crate::harness::allow_without_conditions(&l, &z);
    ok(&l.cli(&["ticket", "give", &z, "--to", &t, "--why", "続けて"]));
    let mut s = Screen::subscribed(&l.core.dir);
    let r = s.ask(serde_json::json!({"op": "task", "task": t}));
    assert!(r["task"]["tickets"][0]["title"] == "Eta" && r["task"]["body"] == "説明", "{r}");
    let r = s.ask(serde_json::json!({"op": "board"}));
    let past: Vec<_> = r["board"]["closed_tasks"].as_array().unwrap().iter().map(|t| t["id"].clone()).collect();
    assert!(past.contains(&tc.as_str().into()) && !past.contains(&t.as_str().into()), "{r}");

    // あとから渡したものは、済ませたと伝えないまま片付ければ、未着手に戻る。完了と決めたタスクには渡せない
    let (d, td) = start("Delta");
    let e = ok(&l.cli(&["ticket", "add", "Epsilon", "--cwd", repo])).trim().to_string();
    crate::harness::allow_without_conditions(&l, &e);
    ok(&l.cli(&["ticket", "give", &e, "--to", &td, "--why", "続けて"]));
    ok(&l.cli(&["task", "done", &td]));
    refused(l.cli(&["ticket", "give", &b, "--to", &td, "--why", "x"]), "もう済み");
    let f = ok(&l.cli(&["ticket", "add", "Zeta", "--cwd", repo])).trim().to_string();
    crate::harness::allow_without_conditions(&l, &f);
    refused(l.cli(&["ticket", "give", &f, "--to", &td, "--why", "x"]), "完了と決めて");
    ok(&l.cli(&["task", "clean", &td]));
    assert_eq!((&ticket(&l, &d)["state"], &ticket(&l, &e)["state"]), (&"done".into(), &"todo".into()));
}

#[test]
fn reports_wake_the_desk_without_their_text() {
    let l = Launcher::with_env(&[("GARENNE_REPORT_WAKE_MS", "300")]);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let imp = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let send = |kind: &str, body: &str| ok(&l.cli_as(Some(&imp), &["notify", "--to", &desk, "--kind", kind, body]));
    let wakes = || unread(&l, &desk).into_iter().filter(|n| n["wake"] == true).collect::<Vec<_>>();
    let quiet = || std::thread::sleep(Duration::from_millis(900));

    // 渡したことにする
    let hand_over = || {
        let seq = wakes()[0]["seq"].to_string();
        ok(&l.cli_as(Some(&desk), &["inbox", "--shown", &seq]));
        ok(&l.cli_as(Some(&desk), &["inbox", "--given", &seq]));
    };

    // 続けて送っても、間が空けば、通知は分かれることがある。次の通知が出てよいのは、前の通知との間に届いたものがあるときだけ
    let settle = || {
        until(&l, "起こさない", || !wakes().is_empty());
        let mut woke = wakes()[0]["seq"].as_u64().unwrap();
        loop {
            hand_over();
            quiet();
            let Some(next) = wakes().first().map(|n| n["seq"].as_u64().unwrap()) else { break };
            let between = |n: &Value| n["from"] == imp.as_str() && (woke..next).contains(&n["seq"].as_u64().unwrap());
            assert!(unread(&l, &desk).iter().any(between), "同じもので繰り返した: {:?}", wakes());
            woke = next;
        }
    };

    // 人が自分で置いたもの・窓口が自分に置いたものでは起こさない
    ok(&l.cli(&["notify", "--to", &desk, "人のメモ"]));
    ok(&l.cli_as(Some(&desk), &["notify", "--to", &desk, "自分のメモ"]));
    quiet();
    assert!(wakes().is_empty(), "{:?}", wakes());
    // ほかのセッションからは、ふつうの知らせだけでも起こす。続けて届いたら1度にまとめ、同じもので繰り返さない
    send("info", "秘密のひとこと");
    send("info", "もう1つ");
    until(&l, "起こさない", || !wakes().is_empty());
    let w = wakes();
    let body = w[0]["body"].as_str().unwrap();
    assert!(w.len() == 1 && body.contains("セッションから知らせが届いた") && !body.contains("秘密"), "{w:?}");
    // 起こすための知らせは、一覧に出さない
    let seen = Screen::subscribed(&l.core.dir).ask(serde_json::json!({"op": "recent", "session": desk, "limit": 9}));
    assert!(!seen.to_string().contains("知らせが届いた"), "{seen}");
    settle();
    // 続けて届いた報告と質問は、まとめて1度だけ知らせる。送り手の文は入れない
    send("report", "秘密の報告");
    send("question", "秘密の質問");
    until(&l, "起こさない", || !wakes().is_empty());
    let w = wakes();
    assert_eq!((w.len(), &w[0]["from"]), (1, &"garenne:task".into()));
    let body = w[0]["body"].as_str().unwrap();
    assert!(body.contains("報告か質問が届いた") && !body.contains("秘密"), "{w:?}");
    // まだ渡せていなければ、足さない
    send("report", "続き");
    quiet();
    assert_eq!(wakes().len(), 1);
    // 渡し終えて、まだ読んでいないあいだは、同じ報告で繰り返さない。新しく届けば起こす
    hand_over();
    send("report", "1つ目");
    std::thread::sleep(Duration::from_millis(100));
    send("report", "2つ目");
    settle();
    // 読んだあとに届けば、また起こす。知らせる前に読まれていれば、起こさない
    ok(&l.cli_as(Some(&desk), &["inbox"]));
    send("report", "次");
    until(&l, "起こさない", || !wakes().is_empty());
    ok(&l.cli_as(Some(&desk), &["inbox"]));
    send("report", "すぐ読む");
    ok(&l.cli_as(Some(&desk), &["inbox"]));
    quiet();
    assert!(wakes().is_empty(), "{:?}", wakes());
}

#[test]
fn ready_tickets_wake_the_desk_without_nagging() {
    let l = Launcher::with_env(&[("GARENNE_WAKE_GATHER_MS", "400"), ("GARENNE_WAKE_GAP_MS", "3000")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let add = |who: Option<&str>, args: &[&str]| {
        ok(&l.cli_as(who, &[&["ticket", "add", "--cwd", repo], args].concat())).trim().to_string()
    };
    let wakes = || unread(&l, &desk).into_iter().filter(|n| n["wake"] == true).collect::<Vec<_>>();
    // mod が渡し終えたことにする
    let hand_over = || {
        let seq = wakes()[0]["seq"].to_string();
        ok(&l.cli_as(Some(&desk), &["inbox", "--shown", &seq]));
        ok(&l.cli_as(Some(&desk), &["inbox", "--given", &seq]));
    };
    let quiet = || {
        std::thread::sleep(Duration::from_millis(1200));
        assert!(wakes().is_empty(), "{:?}", wakes());
    };

    // 窓口が自分で書いたものと、候補では起こさない
    let a = add(Some(&desk), &["Alpha", "--human", "Alpha をやって"]);
    let imp = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let c = add(Some(&imp), &["秘密の題"]);
    quiet();
    // 人が続けて書いたものは、まとめて1度だけ知らせる。題は入れない
    let b = add(None, &["Beta", "--after", &a]);
    let d = add(None, &["Delta"]);
    until(&l, "起こさない", || !wakes().is_empty());
    let w = wakes();
    let body = w[0]["body"].as_str().unwrap();
    assert_eq!((w.len(), &w[0]["from"]), (1, &"garenne:task".into()));
    assert!(body.contains("2 件") && body.contains(&a) && body.contains(&d) && !body.contains("Delta"), "{body}");
    assert!(!body.contains(&b) && !body.contains(&c), "{body}");
    // まだ渡していない知らせがあれば、足さない。渡し終えても、同じチケットでは起こさない
    let e = add(None, &["Epsilon"]);
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(wakes().len(), 1);
    hand_over();
    quiet();

    // 人が選んだものは、間を空けずに起こす
    ok(&l.cli(&["ticket", "pick", &c]));
    until(&l, "起こさない", || !wakes().is_empty());
    // 通知を出した時刻で比べる(見つけるのが遅れても、間が短く見えないように)
    let at = || wakes()[0]["at_ms"].as_u64().unwrap();
    let first = at();
    assert!(wakes()[0]["body"].as_str().unwrap().contains(&e));
    hand_over();
    // リードが済ませて、先に済ませるものを待っていたチケットが渡せるようになったら、間を空けて起こす
    crate::harness::allow_without_conditions(&l, &a);
    let task = ok(&l.cli_as(Some(&desk), &["ticket", "start", &a, "--why", "x"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    ok(&l.cli_as(Some(&lead), &["ticket", "done", &a, "--why", "x"]));
    until(&l, "起こさない", || !wakes().is_empty());
    assert!(at() >= first + 2500, "{first} {}", at());
    assert!(wakes()[0]["body"].as_str().unwrap().contains(&b));
    hand_over();
    // 窓口が自分で片付けて、取りやめで戻ったものでは起こさない。ほかが片付けて枠が空いたら起こす
    let clean = |who: Option<&str>, t: &str| {
        ok(&l.cli(&["task", "pr", "plan", "--last", "--task", t, "やめる PR"]));
        ok(&l.cli(&["task", "pr", "drop", "--task", t, "1"]));
        ok(&l.cli_as(who, &["task", "clean", t]));
    };
    crate::harness::allow_without_conditions(&l, &d);
    let other = ok(&l.cli_as(Some(&desk), &["ticket", "start", &d, "--why", "x"])).trim().to_string();
    clean(Some(&desk), &other);
    assert_eq!(ticket(&l, &d)["state"], "todo");
    std::thread::sleep(Duration::from_millis(3500));
    assert!(wakes().is_empty(), "{:?}", wakes());
    clean(None, &task);
    until(&l, "起こさない", || !wakes().is_empty());
    // ほかに渡せるものが無ければ、誰が片付けても、取りやめで戻ったものだけでは起こさない
    hand_over();
    let last = ok(&l.cli_as(Some(&desk), &["ticket", "start", &d, "--why", "x"])).trim().to_string();
    for t in [&b, &c, &e] {
        ok(&l.cli(&["ticket", "cancel", t]));
    }
    clean(None, &last);
    assert_eq!(ticket(&l, &d)["state"], "todo");
    std::thread::sleep(Duration::from_millis(3500));
    assert!(wakes().is_empty(), "{:?}", wakes());
    // 起こした回数ときっかけが残る
    let log = std::fs::read_to_string(dir.join("data/tickets.jsonl")).unwrap();
    let woke: Vec<Value> =
        log.lines().map(|l| serde_json::from_str(l).unwrap()).filter(|v: &Value| v["t"] == "woke").collect();
    let causes: Vec<&Value> = woke.iter().map(|w| &w["causes"]).collect();
    assert_eq!(
        causes,
        [
            &serde_json::json!(["written"]),
            &serde_json::json!(["picked"]),
            &serde_json::json!(["unblocked", "freed"]),
            &serde_json::json!(["freed"])
        ]
    );
}

#[test]
fn work_is_linked_to_its_ticket() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    // まだ始まっていない相手だと、その一言が付くので、始まったことにしておく
    ok(&l.cli_as(Some(&desk), &["turn", "begun"]));
    let add = |title: &str| ok(&l.cli(&["ticket", "add", title, "--cwd", repo])).trim().to_string();
    let (a, b, c) = (add("Alpha"), add("Beta"), add("Gamma"));
    crate::harness::allow_without_conditions(&l, &a);
    let task = ok(&l.cli(&["ticket", "start", &a, "--why", "x"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    let me = Some(lead.as_str());
    let run = |args: &[&str]| {
        let o = l.cli_as(me, args);
        ok(&o);
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let ask = |more: &[&str]| {
        run(&[&["ask", "どちら", "--option", "あ", "あになる", "--option", "い", "いになる"], more].concat())
    };
    let tickets = |v: &Value| v.as_array().unwrap().iter().map(|x| x["ticket"].clone()).collect::<Vec<_>>();
    let asks = || tickets(&serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap());

    // 担当しているものが1枚なら、書かなくても付く
    assert!(!run(&["task", "pr", "plan", "--last", "一", "--task", &task]).contains("--ticket"));
    ask(&[]);
    run(&["notify", "--up", "--kind", "report", "済んだ"]);
    assert_eq!(tickets(&task_json(&l, &task)["prs"]), [a.as_str()]);
    assert_eq!(asks(), [a.as_str()]);

    // 2枚になったら、推し量らずに付け方を出す。指せば付く
    crate::harness::allow_without_conditions(&l, &b);
    ok(&l.cli(&["ticket", "give", &b, "--to", &task, "--why", "x"]));
    assert!(run(&["task", "pr", "plan", "--last", "二", "--task", &task]).contains("--ticket"));
    run(&["task", "pr", "plan", "--last", "三", "--task", &task, "--ticket", &b]);
    assert!(ask(&[]).contains("--ticket"));
    ask(&["--ticket", &b]);
    assert!(run(&["notify", "--up", "--kind", "report", "どちらか"]).contains("--ticket"));
    assert!(!run(&["notify", "--up", "メモ"]).contains("--ticket"));
    // 付いたものには、記録されていないとは言わない
    let quiet = run(&["notify", "--up", "--kind", "report", "--ticket", &b, "Beta のこと"]);
    assert!(quiet.is_empty(), "{quiet}");
    let none = Value::Null;
    assert_eq!(tickets(&task_json(&l, &task)["prs"]), [a.as_str().into(), none.clone(), b.as_str().into()]);
    assert_eq!(asks(), [a.as_str().into(), none.clone(), b.as_str().into()]);
    let sent: Vec<_> = unread(&l, &desk).into_iter().filter(|n| n["kind"] == "report").collect();
    assert_eq!(tickets(&sent.into()), [a.as_str().into(), none.clone(), b.as_str().into()]);

    // このタスクに渡していないもの・タスクの外からは断る。済んだものは指せる
    refused(l.cli_as(me, &["task", "pr", "plan", "--last", "四", "--task", &task, "--ticket", &c]), "渡されていない");
    refused(l.cli_as(Some(&desk), &["notify", "--to", &lead, "--ticket", &a, "x"]), "タスクの中だけ");
    run(&["task", "pr", "drop", "1", "--task", &task]);
    run(&["ticket", "done", &a, "--why", "x"]);
    run(&["notify", "--up", "--kind", "report", "--ticket", &a, "済んだあとの報告"]);

    // 画面にも出る
    let r = Screen::subscribed(&l.core.dir).ask(serde_json::json!({"op": "task", "task": task}));
    assert_eq!(tickets(&r["task"]["prs"]), [a.as_str().into(), none.clone(), b.as_str().into()]);
    assert_eq!(tickets(&r["task"]["reports"]), [a.as_str().into(), b.as_str().into(), none, a.as_str().into()]);

    // 看板の札には、そのチケットのものと言えるものだけが載る
    let r = Screen::subscribed(&l.core.dir).ask(serde_json::json!({"op": "board"}));
    let t = r["board"]["tickets"].as_array().unwrap().iter().find(|t| t["id"] == b.as_str()).unwrap();
    let prs: Vec<_> = t["prs"].as_array().unwrap().iter().map(|p| p["title"].as_str().unwrap()).collect();
    assert_eq!((prs, t.get("sole")), (vec!["三"], None), "{t}");
    assert!(r["board"]["loose"].as_array().unwrap().is_empty());
}

/// 看板の札:受けたチケットが1枚だけのタスクなら、書いてないものもそのチケットのもの。チケット無しのタスクは別に出す
#[test]
fn a_card_shows_the_steps_and_prs_of_its_ticket() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    std::fs::create_dir_all(dir.join("config/garenne/workflows")).unwrap();
    let step =
        |id: &str| format!("[[step]]\nid = \"{id}\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n");
    let def = format!("description = \"試し\"\n{}{}", step("one"), step("two"));
    std::fs::write(dir.join("config/garenne/workflows/mini.toml"), def).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let a = ok(&l.cli(&["ticket", "add", "Alpha", "--cwd", repo])).trim().to_string();
    let board = || Screen::subscribed(&l.core.dir).ask(serde_json::json!({"op": "board"}))["board"].take();
    // 頼んだタスクを、あとからチケットにすることはできないので、チケット無しのままになる
    let bare = ok(&l.cli(&["task", "new", "--cwd", repo, "Loose"])).trim().to_string();
    crate::harness::allow_without_conditions(&l, &a);
    let task = ok(&l.cli(&["ticket", "start", &a, "--why", "手が空いた"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    let run = |args: &[&str]| ok(&l.cli_as(Some(&lead), args));
    run(&["task", "pr", "plan", "--last", "一", "--task", &task]);
    run(&["task", "flow", "start", "mini", "--task", &task]);
    // 混んでいると、段が始まる前に終わりを伝えてしまう
    crate::flows::wait_flow(&l, &task, |f| f["status"]["run"] == 1);
    let slot = std::path::PathBuf::from(task_json(&l, &task)["worktree"].as_str().unwrap());
    std::fs::write(slot.join("a.txt"), "x\n").unwrap();
    git_in(&slot, &["add", "."]);
    git_in(&slot, &["commit", "--quiet", "-m", "a"]);
    run(&["task", "flow", "done", "1", "--task", &task]);
    let b = board();
    let t = &b["tickets"][0];
    let steps: Vec<_> = t["steps"].as_array().unwrap().iter().map(|s| s["state"].as_str().unwrap()).collect();
    assert_eq!(
        (steps, &t["sole"], &t["prs"][0]["title"]),
        (vec!["passed", "current"], &true.into(), &"一".into()),
        "{t}"
    );
    let moves: Vec<_> = t["moves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["state"].as_str(), m["to"].as_str(), m["why"].as_str()))
        .collect();
    assert_eq!(moves.last(), Some(&(Some("assigned"), Some("Alpha"), Some("手が空いた"))), "{t}");
    assert_eq!(
        b["loose"].as_array().unwrap().iter().map(|t| t["id"].as_str()).collect::<Vec<_>>(),
        [Some(bare.as_str())]
    );

    // 始め直しても、前の工程の結果は仕事の中身に残る
    run(&["task", "flow", "stop", "--task", &task]);
    assert!(board()["tickets"][0].get("steps").is_none());
    run(&["task", "flow", "start", "mini", "--task", &task]);
    let r = Screen::subscribed(&l.core.dir).ask(serde_json::json!({"op": "task", "task": task}));
    assert!(r["task"]["runs"].as_array().unwrap().iter().any(|r| r["n"] == 1 && r["ticket"] == a.as_str()), "{r}");

    // 担当を外しても、動いているタスクは看板から消えず、自分の札になる
    let loose = |of: &str| board()["loose"].as_array().unwrap().iter().any(|t| t["id"] == of);
    ok(&l.cli(&["ticket", "pick", &a]));
    assert!(loose(&task) && loose(&bare));
    // 受けたものを全部済ませたら、済みの札だけ。済ませていないものが外れたら、前に済ませたものがあっても、また自分の札になる
    let give = |name: &str| {
        let id = ok(&l.cli(&["ticket", "add", name, "--cwd", repo])).trim().to_string();
        crate::harness::allow_without_conditions(&l, &id);
        ok(&l.cli(&["ticket", "give", &id, "--to", &task, "--why", "続き"]));
        id
    };
    ok(&l.cli(&["ticket", "give", &a, "--to", &task, "--why", "続き"]));
    assert!(!loose(&task));
    ok(&l.cli(&["ticket", "done", &a, "--anyway"]));
    assert!(!loose(&task));
    let c = give("Beta");
    assert!(!loose(&task));
    ok(&l.cli(&["ticket", "pick", &c]));
    assert!(loose(&task));
    ok(&l.cli(&["ticket", "give", &c, "--to", &task, "--why", "続き"]));
    ok(&l.cli(&["ticket", "cancel", &c]));
    assert!(loose(&task));
}

/// 前の版の本体は `--ticket` を読み飛ばして成功を返すので、記録されていないことを CLI が知らせる
#[test]
fn an_older_core_that_drops_the_ticket_is_told() {
    let mut l = Launcher::new();
    l.crash();
    let sock = l.core.sock();
    let _ = std::fs::remove_file(&sock);
    let old = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    std::thread::spawn(move || {
        use std::io::{BufRead, Write};
        for s in old.incoming() {
            // 起動を待つ側などが、つないですぐ切ることもある
            let mut s = s.unwrap();
            let _ = std::io::BufReader::new(s.try_clone().unwrap()).read_line(&mut String::new());
            let _ = s.write_all(b"{\"ok\":true}\n");
        }
    });
    let told = |args: &[&str]| {
        let o = l.cli(&[&["notify", "--up"], args].concat());
        ok(&o);
        String::from_utf8_lossy(&o.stderr).contains("記録されていない")
    };
    assert!(told(&["--ticket", "tk-abcdef", "x"]));
    assert!(!told(&["x"]));
}

/// チケットの済みは、リードの操作でなく、結び付いた PR の事実から決まる
#[test]
fn a_ticket_is_done_when_its_last_pr_is_merged() {
    let l = Launcher::with_env(&[("GARENNE_REVERTS_POLL_MS", "200")]);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let owner = dir.file_name().unwrap().to_str().unwrap().to_string();
    let url = |n: u32| format!("https://github.com/{owner}/origin/pull/{n}");
    let gh = |n: u32, state: &str| {
        let text = serde_json::json!({ "url": url(n), "state": state, "headRefOid": "" }).to_string();
        std::fs::write(dir.join(format!("gh-prs/{n}")), text).unwrap();
    };
    let add = |title: &str| ok(&l.cli(&["ticket", "add", title, "--cwd", repo])).trim().to_string();
    let (a, b) = (add("Alpha"), add("Beta"));
    crate::harness::allow_without_conditions(&l, &a);
    let task = ok(&l.cli(&["ticket", "start", &a, "--why", "x"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    let me = Some(lead.as_str());
    let pr = |args: &[&str]| l.cli_as(me, &[&["task", "pr"], args, &["--task", &task]].concat());
    let plan = |args: &[&str]| ok(&pr(&[&["plan"], args].concat())).trim().to_string();
    let link = |n: &str, pr_n: u32| {
        gh(pr_n, "OPEN");
        ok(&pr(&["link", n, &pr_n.to_string()]));
    };
    let see = || ok(&l.cli_as(me, &["task", "refresh", &task]));
    let state = |id: &str| ticket(&l, id)["state"].as_str().unwrap().to_string();
    let done = |id: &str| l.cli_as(me, &["ticket", "done", id, "--why", "x"]);
    // 済みにするのは裏なので、変わらないことは少し待って見る
    let stays = |id: &str, want: &str| {
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(state(id), want);
    };

    // 最後かどうかを言わないと、足せない
    refused(pr(&["plan", "一"]), "--last");
    let (one, two) = (plan(&["一", "--more"]), plan(&["二", "--last"]));
    link(&one, 1);
    // 結び付けに失敗したら、言い方も変わらない
    assert!(!pr(&["link", &two, "999", "--more"]).status.success());
    assert_eq!(task_json(&l, &task)["prs"][1]["more"], false);
    // 出していないもの・開いているものがあれば、誰が頼んでも断る
    let o = done(&a);
    assert!(String::from_utf8_lossy(&o.stderr).contains(&url(1)), "{o:?}");
    refused(o, "「二」(まだ出していない)");
    refused(l.cli(&["ticket", "done", &a]), "--anyway");
    refused(l.cli_as(me, &["ticket", "done", &a, "--why", "x", "--anyway"]), "人だけ");

    // 2本のうち1本だけマージされても、済みにならない
    gh(1, "MERGED");
    see();
    stays(&a, "assigned");
    let waits = |id: &str| {
        let r = Screen::subscribed(&l.core.dir).ask(serde_json::json!({"op": "board"}));
        let t = r["board"]["tickets"].as_array().unwrap().iter().find(|t| t["id"] == id).unwrap().clone();
        t["merge_wait"] == true
    };
    assert!(!waits(&a), "まだ出していない PR がある");
    // 閉じて出し直した PR は、出し直した先がマージされるまで待つ
    link(&two, 2);
    assert!(waits(&a));
    gh(2, "CLOSED");
    see();
    refused(done(&a), &url(2));
    ok(&pr(&["answer", &two, "--replace-with", "二の出し直し"]));
    stays(&a, "assigned");
    link("3", 3);
    gh(3, "MERGED");
    see();
    until(&l, "済みにならない", || state(&a) == "done");
    let last = ticket(&l, &a)["moves"].as_array().unwrap().last().unwrap().clone();
    assert_eq!((&last["by"], &last["merged"]), (&"garenne:task".into(), &serde_json::json!([url(1), url(3)])));

    // GitHub で取り消されたら、窓口に1回だけ知らせる。状態は変えない
    let undo = serde_json::json!([{ "url": url(90), "body": "", "headRefName": "revert-3-x", "at": 1 }]);
    std::fs::write(dir.join("gh-prs/-R"), undo.to_string()).unwrap();
    // 一覧は、origin から決めた GitHub のリポジトリに聞く
    let origin = git_in(std::path::Path::new(repo), &["remote", "get-url", "origin"]);
    let github = format!("https://github.com/{owner}/origin");
    git_in(std::path::Path::new(repo), &["remote", "set-url", "origin", &github]);
    let told = || unread(&l, &desk).iter().filter(|n| n["body"].as_str().unwrap().contains(&url(90))).count();
    until(&l, "知らせない", || told() == 1);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!((told(), state(&a).as_str()), (1, "done"));
    git_in(std::path::Path::new(repo), &["remote", "set-url", "origin", &origin]);

    // 済んだあとに同じチケットの PR を足したら、担当ありに戻り、それがマージされたら、また済む
    let four = plan(&["直し", "--last"]);
    assert_eq!((state(&a).as_str(), &task_json(&l, &task)["prs"][3]["ticket"]), ("assigned", &a.as_str().into()));
    link(&four, 4);
    stays(&a, "assigned");
    gh(4, "MERGED");
    see();
    until(&l, "済みにならない", || state(&a) == "done");

    // 足した予定を取りやめたら、済みに戻る
    let extra = plan(&["やめる", "--last"]);
    assert_eq!(state(&a), "assigned");
    ok(&pr(&["drop", &extra]));
    until(&l, "済みに戻らない", || state(&a) == "done");

    // 続きがあると言ってあれば、全部マージされても担当ありのまま。最後だと言い直せば済む
    crate::harness::allow_without_conditions(&l, &b);
    ok(&l.cli(&["ticket", "give", &b, "--to", &task, "--why", "x"]));
    let five = plan(&["三", "--more"]);
    link(&five, 5);
    gh(5, "MERGED");
    see();
    stays(&b, "assigned");
    refused(done(&b), "続きがある");
    ok(&pr(&["mark", &five, "--last"]));
    until(&l, "済みにならない", || state(&b) == "done");

    // 結び付いている予定の番号を間違えても、言い方は変わらない
    refused(pr(&["link", &five, "5", "--more"]), "もう PR が結び付いている");
    stays(&b, "done");

    // 1つの PR が2枚を片付ける
    let six = plan(&["両方", "--ticket", &a, "--ticket", &b, "--last"]);
    assert_eq!((state(&a), state(&b)), ("assigned".into(), "assigned".into()));
    link(&six, 6);
    refused(done(&b), &url(6));
    gh(6, "MERGED");
    see();
    until(&l, "済みにならない", || state(&a) == "done" && state(&b) == "done");

    // 先の予定を出し直しても、最後と言ってある予定で決まる
    let first = plan(&["先", "--ticket", &b, "--more"]);
    let end = plan(&["あと", "--ticket", &b, "--last"]);
    link(&first, 7);
    link(&end, 8);
    gh(7, "CLOSED");
    see();
    ok(&pr(&["answer", &first, "--replace-with", "先の出し直し"]));
    let again = task_json(&l, &task)["prs"].as_array().unwrap().len().to_string();
    link(&again, 9);
    gh(8, "MERGED");
    see();
    stays(&b, "assigned");
    gh(9, "MERGED");
    see();
    until(&l, "済みにならない", || state(&b) == "done");

    // 人は、片付いていない PR があっても済みにできる
    plan(&["やめるかも", "--ticket", &b, "--last"]);
    ok(&l.cli(&["ticket", "done", &b, "--anyway"]));
    assert_eq!(state(&b), "done");
    see();
    stays(&b, "done");
}

/// 前の担当が「続きがある」と言ったまま終わっても、渡し直した先は、PR の無い仕事として済ませられる
#[test]
fn what_the_former_holder_said_does_not_bind_the_next() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let url = format!("https://github.com/{}/origin/pull/1", dir.file_name().unwrap().to_str().unwrap());
    let text = serde_json::json!({ "url": url, "state": "MERGED", "headRefOid": "" }).to_string();
    std::fs::write(dir.join("gh-prs/1"), text).unwrap();
    let a = ok(&l.cli(&["ticket", "add", "Alpha", "--cwd", repo])).trim().to_string();
    crate::harness::allow_without_conditions(&l, &a);
    let start = || ok(&l.cli(&["ticket", "start", &a, "--why", "x"])).trim().to_string();
    let first = start();
    ok(&l.cli(&["task", "pr", "plan", "一", "--more", "--task", &first]));
    ok(&l.cli(&["task", "pr", "link", "1", "1", "--task", &first]));
    refused(l.cli(&["ticket", "done", &a]), "続きがある");
    ok(&l.cli(&["ticket", "pick", &a]));
    let next = start();
    let lead = task_json(&l, &next)["lead"].as_str().unwrap().to_string();
    ok(&l.cli_as(Some(&lead), &["ticket", "done", &a, "--why", "調べた"]));
    // 前の担当が直しを足したら、その担当に戻る
    ok(&l.cli(&["task", "pr", "plan", "直し", "--ticket", &a, "--last", "--task", &first]));
    let t = ticket(&l, &a);
    let to = &t["moves"].as_array().unwrap().last().unwrap()["assignee"]["task"];
    assert_eq!((&t["state"], to), (&"assigned".into(), &first.as_str().into()));
}

/// 渡す前からある、チケットを書いてない PR は、あとから渡したチケットのものとしない
#[test]
fn earlier_prs_do_not_finish_a_ticket_given_later() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let owner = dir.file_name().unwrap().to_str().unwrap().to_string();
    let write = |n: u32, state: &str| {
        let url = format!("https://github.com/{owner}/origin/pull/{n}");
        let text = serde_json::json!({ "url": url, "state": state, "headRefOid": "" }).to_string();
        std::fs::write(dir.join(format!("gh-prs/{n}")), text).unwrap();
    };
    let (gh, gh2) = (|state: &str| write(1, state), |state: &str| write(2, state));
    let task = ok(&l.cli(&["task", "new", "--cwd", repo, "Zeta"])).trim().to_string();
    gh("OPEN");
    ok(&l.cli(&["task", "pr", "plan", "前の仕事", "--last", "--task", &task]));
    ok(&l.cli(&["task", "pr", "link", "1", "1", "--task", &task]));
    std::thread::sleep(Duration::from_millis(5));
    let b = ok(&l.cli(&["ticket", "add", "Beta", "--cwd", repo])).trim().to_string();
    crate::harness::allow_without_conditions(&l, &b);
    ok(&l.cli(&["ticket", "give", &b, "--to", &task, "--why", "x"]));
    // 渡したあとに出し直しても、前の仕事のまま
    gh("CLOSED");
    ok(&l.cli(&["task", "refresh", &task]));
    ok(&l.cli(&["task", "pr", "answer", "1", "--replace-with", "前の仕事の出し直し", "--task", &task]));
    gh2("MERGED");
    ok(&l.cli(&["task", "pr", "link", "2", "2", "--task", &task]));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(ticket(&l, &b)["state"], "assigned");
    ok(&l.cli(&["ticket", "done", &b]));
}

/// 予定を足したあと、担当ありに戻す前に本体が落ちても、立て直したら戻る
#[test]
fn a_done_ticket_with_a_later_plan_is_reopened_after_a_crash() {
    let mut l = Launcher::with_env(&[("GARENNE_TASK_POLL_MS", "200")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let a = ok(&l.cli(&["ticket", "add", "Alpha", "--cwd", repo.to_str().unwrap()])).trim().to_string();
    crate::harness::allow_without_conditions(&l, &a);
    let task = ok(&l.cli(&["ticket", "start", &a, "--why", "x"])).trim().to_string();
    ok(&l.cli(&["ticket", "done", &a]));
    ok(&l.cli(&["task", "pr", "plan", "続き", "--last", "--task", &task]));
    assert_eq!(ticket(&l, &a)["state"], "assigned");
    // 戻した記録だけを消して、立て直す
    l.core.child.kill().unwrap();
    l.core.child.wait().unwrap();
    let path = dir.join("data/tickets.jsonl");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    assert!(lines.pop().unwrap().contains("assigned"), "{text}");
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    l.restart_with(&[("GARENNE_TASK_POLL_MS", "200")]);
    until(&l, "戻らない", || ticket(&l, &a)["state"] == "assigned");
}

/// 公開のリポジトリの「どこでも」のものは、未依頼として残り、手元のリードには渡さず、書くか戻すまで消えない
#[test]
fn work_for_the_cloud_waits_for_the_desk_and_not_for_a_lead() {
    const CLOUD: &[(&str, &str)] = &[
        ("GARENNE_CLOUD_POLL_MS", "200"),
        ("GARENNE_WAKE_GATHER_MS", "700"),
        ("GARENNE_WAKE_GAP_MS", "0"),
        ("GARENNE_ROOM_POLL_MS", "0"),
    ];
    let mut l = Launcher::with_env(CLOUD);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    git_in(&repo, &["remote", "set-url", "origin", "https://github.com/o/pub.git"]);
    let private = dir.join("private");
    git_in(&dir, &["init", "--quiet", "-b", "main", private.to_str().unwrap()]);
    git_in(&private, &["remote", "add", "origin", "https://github.com/o/priv.git"]);
    std::fs::write(dir.join("gh-prs/pub"), "PUBLIC\n").unwrap();
    std::fs::write(dir.join("gh-prs/priv"), "PRIVATE\n").unwrap();
    let settings = dir.join("config/garenne/cloud.toml");
    std::fs::write(&settings, "max = 1\n").unwrap();
    // Mac に余裕が無くても、クラウドに未依頼のものは知らせる
    fake_mac(&dir, 30.0);
    let (repo, private) = (repo.to_str().unwrap(), private.to_str().unwrap());
    let imp = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let imp_ = Some(imp.as_str());
    let add = |l: &Launcher, who, repo: &str, args: &[&str]| {
        ok(&l.cli_as(who, &[&["ticket", "add", "--cwd", repo], args].concat())).trim().to_string()
    };
    let kind = |l: &Launcher, id: &str| ticket(l, id)["stay"]["kind"].as_str().map(String::from);
    let turn = |l: &Launcher, id: &str| {
        let c = ticket(l, id)["cloud"].clone();
        c.is_object() && c["ref"].is_null()
    };

    // 付けられるのは人と窓口だけ。この Mac が要ると付けるのは、だれでも
    refused(
        l.cli_as(imp_, &["ticket", "add", "X", "--cwd", repo, "--place", "anywhere"]),
        "人とメインエージェントだけ",
    );
    let own = add(&l, imp_, repo, &["Own", "--place", "mac"]);
    refused(l.cli_as(imp_, &["ticket", "edit", &own, "--place", "undecided"]), "人とメインエージェントだけ");
    ok(&l.cli_as(imp_, &["ticket", "cancel", &own]));

    let body = "/Users/me/x.md を読む";
    let a = add(&l, None, repo, &["Alpha", "--place", "anywhere", "--body", body, "--priority", "high"]);
    let b = add(&l, None, repo, &["Beta", "--place", "anywhere"]);
    let c = add(&l, None, repo, &["Gamma"]);
    let d = add(&l, None, private, &["Delta", "--place", "anywhere"]);
    let e = add(&l, None, repo, &["Eps", "--place", "mac"]);
    until(&l, "決めない", || turn(&l, &a) && [&b, &c, &d, &e].iter().all(|t| kind(&l, t).is_some()));
    let kinds = [&b, &c, &d, &e].map(|t| kind(&l, t).unwrap());
    assert_eq!(kinds, ["full", "undecided", "private", "needs_mac"]);

    // 書くのに時間がかかると、通知が途中で出て、残りは入らない。通知は、メインエージェントがいなければ、できるまで待つので、全部が
    // 決まってから始めて、1通にまとめる
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let desk_ = Some(desk.as_str());
    let wakes = |l: &Launcher| {
        let all = unread(l, &desk).into_iter().filter(|n| n["wake"] == true);
        all.map(|n| n["body"].as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    // 知らせは、未依頼のものと、どこでできるかが決まっていないものを分ける
    until(&l, "起こさない", || wakes(&l).iter().any(|w| w.contains("クラウドに未依頼のチケットが 1 件")));
    let all = wakes(&l).join("\n");
    assert!(all.contains(&format!("クラウドに未依頼のチケットが 1 件ある({a})")), "{all}");
    assert!(all.contains(&format!("決まっていないチケットが 1 件ある({c})")), "{all}");
    assert!(all.contains("始めない:5分の負荷"), "{all}");
    ok(&l.cli_as(desk_, &["inbox"]));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(wakes(&l).is_empty(), "{:?}", wakes(&l));

    // 未依頼のものは、手元のリードに渡さない
    let m = leads(&l);
    assert!(m["ready"].as_array().unwrap().iter().all(|t| t["id"] != a.as_str()), "{m}");
    assert_eq!(m["cloud"][0]["id"], a.as_str());
    refused(l.cli_as(desk_, &["ticket", "start", &a, "--why", "x"]), "クラウドに未依頼");
    refused(l.cli(&["ticket", "start", &a, "--why", "x"]), "クラウドに未依頼");

    // 頼む文。未依頼でないものの文は出さない
    crate::harness::allow_without_conditions(&l, &a);
    let o = l.cli_as(desk_, &["ticket", "cloud", &a]);
    let text = ok(&o);
    assert!(text.contains(body) && text.contains(&format!("o/cloud-{a}")) && text.contains("マージしない"), "{text}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("/Users/me/x.md"), "{o:?}");
    refused(l.cli_as(desk_, &["ticket", "cloud", &d]), "公開のものしか渡せない");

    // 過ぎたら、1度だけ知らせ直し、doctor にも出す。本体を立て直しても、未依頼のまま残る
    std::fs::write(&settings, "max = 1\nremind_minutes = 0\n").unwrap();
    l.crash();
    l.restart_with(CLOUD);
    until(&l, "知らせ直さない", || wakes(&l).iter().any(|w| w.contains("過ぎている")));
    ok(&l.cli_as(desk_, &["inbox"]));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(wakes(&l).iter().all(|w| !w.contains("過ぎている")), "{:?}", wakes(&l));
    assert!(turn(&l, &a));
    let r: Value = serde_json::from_str(&ok(&l.cli(&["doctor", "--json"]))).unwrap();
    assert_eq!((&r["cloud"][0]["ticket"], r["cloud"].as_array().unwrap().len()), (&a.as_str().into(), 1), "{r}");
    std::fs::write(&settings, "max = 1\n").unwrap();

    // 書いたら、未依頼でなくなるが、手元には渡さず、上限にも数える。書けるのは人と窓口だけ
    let sent = ["ticket", "cloud", &a, "--sent", "session_1", "--branch", "o/x"];
    refused(l.cli_as(imp_, &sent), "人とメインエージェントだけ");
    ok(&l.cli_as(desk_, &sent));
    let got = ticket(&l, &a);
    assert_eq!((&got["cloud"]["ref"], &got["cloud"]["branch"]), (&"session_1".into(), &"o/x".into()));
    assert!(ok(&l.cli(&["ticket", "list"])).contains("クラウドに依頼済み:session_1"));
    refused(l.cli(&["ticket", "start", &a, "--why", "x"]), "クラウドに依頼済み");
    // 候補に戻して選び直しても、二重に渡さない
    ok(&l.cli(&["ticket", "unpick", &a]));
    ok(&l.cli(&["ticket", "pick", &a]));
    refused(l.cli(&["ticket", "start", &a, "--why", "x"]), "クラウドに依頼済み");
    assert_eq!(kind(&l, &b).as_deref(), Some("full"));

    // 手元に戻すと、渡せるようになり、すぐにはまた未依頼にしない。空いた分は、次のものが未依頼になる
    ok(&l.cli_as(desk_, &["ticket", "cloud", &a, "--back", "--why", "手元で見たい"]));
    until(&l, "次が未依頼にならない", || turn(&l, &b));
    assert_eq!(kind(&l, &a).as_deref(), Some("returned"));
    assert!(leads(&l)["ready"].as_array().unwrap().iter().any(|t| t["id"] == a.as_str()));
    // 当てはまらなくなった未依頼のものは、本体が取りやめる
    ok(&l.cli_as(desk_, &["ticket", "edit", &b, "--place", "mac"]));
    assert!(ticket(&l, &b)["cloud"].is_null());

    // 出した・出さなかった・取りやめたことが、時刻とわけ付きで残る
    let log = std::fs::read_to_string(dir.join("data/tickets.jsonl")).unwrap();
    let did: Vec<Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let of = |id: &str, what: &str| {
        let of = did.iter().filter(|v| v["id"] == id && v["cloud"]["did"] == what);
        of.map(|v| (v["at_ms"].clone(), v["cloud"].clone())).collect::<Vec<_>>()
    };
    assert!(of(&a, "turn")[0].0.is_u64() && of(&a, "turn")[0].1["ran"]["why"].is_string());
    assert_eq!((of(&a, "sent").len(), &of(&a, "back")[0].1["why"]), (1, &"手元で見たい".into()));
    assert_eq!((of(&d, "stay").len(), &of(&d, "stay")[0].1["stay"]["kind"]), (1, &"private".into()), "{log}");
    assert_eq!(of(&b, "back")[0].1["by"], desk.as_str());
}

#[test]
fn starting_a_ticket_says_it_has_not_begun_yet() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let desk_ = Some(desk.as_str());
    let a = ok(&l.cli(&["ticket", "add", "Alpha", "--cwd", repo.to_str().unwrap()])).trim().to_string();
    crate::harness::allow_without_conditions(&l, &a);
    let o = l.cli_as(desk_, &["ticket", "start", &a, "--why", "x"]);
    let task = ok(&o).trim().to_string();
    let said = String::from_utf8(o.stderr).unwrap();
    assert!(said.contains("まだ始まっていない") && said.contains("始まったら知らせを置く"), "{said}");
    // どの一覧でも、始まったとは言わない
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    assert!(ok(&l.cli(&["sessions"])).lines().any(|l| l.split_whitespace().any(|w| w == lead)), "{lead}");
    let v = &leads(&l)["tasks"][0];
    assert_eq!((&v["stage"], &v["free"]), (&"spawned".into(), &false.into()), "{v}");
    assert!(ok(&l.cli(&["ticket", "leads"])).contains("まだ始まっていない"));
    assert!(ok(&l.cli(&["task", "show", &task])).contains("まだ始まっていない"));
    assert_eq!(task_json(&l, &task)["lead_stage"], "spawned");
    assert!(unread(&l, &desk).is_empty());
    // 人が始めたものは、知らせる先が無いので、見かたを言う
    let b = ok(&l.cli(&["ticket", "add", "Beta", "--cwd", repo.to_str().unwrap()])).trim().to_string();
    crate::harness::allow_without_conditions(&l, &b);
    let o = l.cli(&["ticket", "start", &b, "--why", "x"]);
    ok(&o);
    let said = String::from_utf8(o.stderr).unwrap();
    assert!(said.contains("garenne ticket leads") && !said.contains("始まったら知らせを置く"), "{said}");
    // 始まったら、頼んだ窓口に1回だけ知らせる
    for _ in 0..2 {
        ok(&l.cli_as(Some(&lead), &["turn", "begun"]));
    }
    let got = unread(&l, &desk);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0]["body"].as_str().unwrap().contains("「Alpha」のタスクリードが、最初の頼みを受け取って始まった"),
        "{got:?}"
    );
    let lead_of = |t: &str| leads(&l)["tasks"].as_array().unwrap().iter().find(|v| v["task"] == t).unwrap().clone();
    assert!(lead_of(&task)["stage"].is_null());
    assert!(task_json(&l, &task)["lead_stage"].is_null());
    // scripts/verify.sh は、ここから担当の ID を読む。始まる前も後も、ID だけが入っている
    assert_eq!(task_json(&l, &task)["lead"], lead);
    assert!(!ok(&l.cli(&["task", "show", &task])).contains("まだ始まっていない"));
}

/// `garenne since` の、`what` のある行の終わりに出た名前
fn since_row(l: &Launcher, what: &str) -> String {
    let shown = ok(&l.cli(&["since"]));
    let line = shown.lines().find(|l| l.starts_with("- ") && l.contains(what));
    line.unwrap_or_else(|| panic!("{what} が無い: {shown}")).rsplit('\t').next().unwrap().to_string()
}

#[test]
fn the_mark_survives_a_restart_of_the_server() {
    let mut l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let since = |l: &Launcher| -> Value { serde_json::from_str(&ok(&l.cli(&["since", "--json"]))).unwrap() };
    let dids = |v: &Value| v["unread"].as_array().unwrap().iter().map(|e| e["did"].clone()).collect::<Vec<_>>();
    assert_eq!(dids(&since(&l)), Vec::<Value>::new());
    for title in ["Alpha", "Beta"] {
        ok(&l.cli_as(Some(&desk), &["ticket", "add", title, "--cwd", repo]));
    }
    for q in ["どちら", "いつ"] {
        ok(&l.cli_as(Some(&desk), &["ask", q, "--option", "あ", "あになる", "--option", "い", "いになる"]));
    }
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "--kind", "report", "済んだ"]));
    let all = since(&l);
    assert_eq!(dids(&all), ["ticket_written", "ticket_written", "asked", "asked", "noticed"], "{all:#}");
    // エージェントは、見られるが、印は動かせない
    let key = |v: &Value, i: usize| v["unread"][i]["key"].as_str().unwrap().to_string();
    refused(l.cli_as(Some(&desk), &["since", "--read-to", &since_row(&l, "いつ")]), "人だけ");
    refused(l.cli_as(Some(&desk), &["since", "--unread-from", &key(&all, 0)]), "人だけ");
    refused(l.cli_as(Some(&desk), &["since", "--read"]), "人だけ");
    assert_eq!(ok(&l.cli_as(Some(&desk), &["since", "--count"])).trim(), "5");
    ok(&l.cli(&["since", "--read", &since_row(&l, "Alpha"), &since_row(&l, "Beta")]));
    ok(&l.cli(&["since", "--read", &since_row(&l, "いつ")]));
    let left = since(&l);
    assert_eq!(dids(&left), ["asked", "noticed"]);
    let old = since_row(&l, "どちら");
    l.crash_and_restart();
    assert_eq!(since(&l)["unread"], left["unread"]);
    refused(l.cli(&["since", "--read", &old]), "出し直して");
    ok(&l.cli(&["since", "--unread-from", &key(&all, 3)]));
    assert_eq!(dids(&since(&l)), ["asked", "asked", "noticed"]);
}

#[test]
fn answering_a_question_marks_that_question_as_read() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let desk_ = Some(desk.as_str());
    let left = || -> Vec<(String, String)> {
        let v: Value = serde_json::from_str(&ok(&l.cli(&["since", "--json"]))).unwrap();
        let say = |e: &Value| (e["did"].as_str().unwrap().to_string(), e["title"].as_str().unwrap().to_string());
        v["unread"].as_array().unwrap().iter().map(say).collect()
    };
    assert_eq!(left(), []);
    let ask = |q: &str| {
        ok(&l.cli_as(desk_, &["ask", q, "--option", "あ", "あになる", "--option", "い", "いになる"])).trim().to_string()
    };
    let (first, _second) = (ask("どちら"), ask("いつ"));
    let add = |t: &str| ok(&l.cli_as(desk_, &["ticket", "add", t, "--cwd", repo.to_str().unwrap()])).trim().to_string();
    let (a, _b) = (add("Alpha"), add("Beta"));
    assert_eq!(left().len(), 4);
    // 人が答えた質問と、人が選んだチケットは、そこまでを読んでいる。答えの写しの知らせも、別に出さない
    ok(&l.cli(&["answer", &first, "1", "--human", "あで"]));
    ok(&l.cli(&["ticket", "pick", &a]));
    let two = [("asked".into(), "いつ".into()), ("ticket_written".into(), "Beta".into())];
    assert_eq!(left(), two);
    // エージェントが人の言葉を伝えて答えたものは、人が見たとは限らないので残る
    let third = ask("だれ");
    ok(&l.cli_as(desk_, &["answer", &third, "1", "--human", "いいよ"]));
    let relayed = [("asked".into(), "だれ".into()), ("answered".into(), "だれ".into())];
    assert_eq!(left()[2..], relayed);
    ok(&l.cli(&["since", "--read", &since_row(&l, "だれ")]));
    assert_eq!(left(), two);
    // エージェントが変えたことは、また読んでいないものになる
    ok(&l.cli_as(desk_, &["ticket", "edit", &a, "--title", "Alpha 2"]));
    assert_eq!(left().last().unwrap(), &("ticket_edited".into(), "Alpha 2".into()));
    // 人には、同じものを1行にまとめて出す。行の名前で、その行の全部を読んだとできる
    ok(&l.cli_as(desk_, &["ticket", "edit", &a, "--title", "Alpha 3"]));
    let shown = ok(&l.cli(&["since"]));
    assert!(shown.contains("4 件(3 行にまとめた)") && shown.contains("書き直した → 書き直した"), "{shown}");
    let place = |what: &str| shown.find(what).unwrap_or_else(|| panic!("{what} が無い: {shown}"));
    assert!(
        place("あなたの答えを待っている") < place("「いつ」") && place("「いつ」") < place("「Alpha 3」"),
        "{shown}"
    );
    ok(&l.cli(&["since", "--read", &since_row(&l, "Alpha 3")]));
    assert_eq!(left(), two);
    // 1回で、いまの所まで読んだことにできる
    ok(&l.cli(&["since", "--read"]));
    assert_eq!(left(), []);
}

#[test]
fn one_act_marks_everything_up_to_now_as_read() {
    let l = Launcher::new();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let count = || ok(&l.cli(&["since", "--count"])).trim().to_string();
    for _ in 0..3 {
        ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "x"]));
    }
    // ほかのセッションには、メインエージェントに届いた知らせを見せない。使い始めるのは、だれかが見たときでなく、サーバーが立ったとき
    refused(l.cli_as(Some("impl-a"), &["since", "--json"]), "だけ");
    assert_eq!(count(), "3");
    ok(&l.cli(&["since", "--read"]));
    assert_eq!(count(), "0");
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "x"]));
    assert_eq!(count(), "1");
}

fn without_conditions() -> (Launcher, String) {
    let l = Launcher::new();
    let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
    let id = ok(&l.cli(&["ticket", "add", "調査", "--cwd", repo.to_str().unwrap()])).trim().to_string();
    (l, id)
}

#[test]
fn start_is_refused_without_conditions() {
    let (l, id) = without_conditions();
    refused(l.cli(&["ticket", "start", &id, "--why", "調査", "--human", "開始"]), "完了条件");
    assert_eq!(ticket(&l, &id)["state"], "todo");
}

#[test]
fn give_is_refused_without_conditions() {
    let (l, id) = without_conditions();
    refused(l.cli(&["ticket", "give", &id, "--to", "t-none", "--why", "調査"]), "完了条件");
}

#[test]
fn the_assignee_cannot_write_or_change_its_own_conditions() {
    let (l, id) = without_conditions();
    allow_without_conditions(&l, &id);
    let task = ok(&l.cli(&["ticket", "start", &id, "--why", "調査"]));
    let t = task_json(&l, task.trim());
    let lead = t["lead"].as_str().unwrap();
    let args = ["ticket", "conditions", &id, r#"[{"kind":"script","script":"false"}]"#, "--why", "変更"];
    refused(l.cli_as(Some(lead), &args), "人とメインエージェントだけ");
    ok(&l.cli(&args));
    assert!(ticket(&l, &id)["conditions"]["human"].is_null());
}

#[test]
fn only_the_human_can_waive_conditions() {
    let (l, id) = without_conditions();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"]));
    let args = ["ticket", "conditions", &id, "--human", "条件なしでよい", "--why", "調査"];
    refused(l.cli_as(Some(desk.trim()), &args), "人だけ");
    ok(&l.cli(&args));
    assert_eq!(ticket(&l, &id)["conditions"]["human"], "条件なしでよい");
}

#[test]
fn stats_count_what_is_not_computed() {
    let (l, id) = without_conditions();
    let items = r#"[{"kind":"ai","check":"訳の確認","reason":"自然な表現を選ぶ"},{"kind":"human","check":"色の確認","reason":"好みで選ぶ"},{"kind":"script","script":"false"}]"#;
    ok(&l.cli(&["ticket", "conditions", &id, items, "--why", "確認"]));
    let records = garenne::stats::Records::load(&l.core.dir.join("data")).unwrap();
    let counts = records.period(0, u64::MAX).numbers.auxiliary;
    assert_eq!(counts.len(), 2);
    assert!(counts.keys().any(|k| k.starts_with("ai ")));
    assert!(counts.keys().any(|k| k.starts_with("human ")));
    assert_eq!(counts.values().sum::<usize>(), 2);
}

#[test]
fn conditions_use_the_main_run_and_survive_a_restart() {
    let (mut l, id) = without_conditions();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = dir.join("proj");
    let main = git_in(&repo, &["rev-parse", "origin/main"]);
    git_in(&repo, &["remote", "set-url", "origin", "https://github.com/o/proj.git"]);
    let gh = dir.join("gh-prs");
    std::fs::write(gh.join("-R"), r#"[{"databaseId":42,"status":"completed"}]"#).unwrap();
    let set = ["ticket", "conditions", &id, r#"[{"kind":"test","name":"a::b"}]"#, "--why", "回帰の確認"];
    let check = ["ticket", "check", &id];
    let give = ["ticket", "give", &id, "--to", "t-none", "--why", "確認"];
    ok(&l.cli(&set));
    refused(l.cli(&give), "ticket check");
    std::fs::write(gh.join("42"), "test a::b ... ignored").unwrap();
    refused(l.cli(&check), "実行できない");
    std::fs::write(gh.join("42"), "test a::b ... ok").unwrap();
    refused(l.cli(&check), "すでに満たしている");
    std::fs::write(gh.join("42"), "test a::b ... FAILED").unwrap();
    ok(&l.cli(&check));
    let run = &ticket(&l, &id)["conditions"]["run"];
    assert_eq!(run["main"], main.trim());
    assert_eq!(run["hash"].as_str().unwrap().len(), 64);
    l.crash();
    l.restart_with(&[]);
    refused(l.cli(&give), "t-none");
    ok(&l.cli(&["ticket", "conditions", &id, r#"[{"kind":"script","script":"false"}]"#, "--why", "変更"]));
    refused(l.cli(&give), "ticket check");
}

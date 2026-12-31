//! タスク・片付け・決定

use crate::harness::*;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

#[test]
fn task_new_makes_a_worktree_and_starts_a_lead_in_it() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = dir.join("proj");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.name", "Tester"],
        &["config", "user.email", "t@example.com"],
        &["config", "commit.gpgsign", "false"],
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    ] {
        git_in(&repo, args);
    }
    let repo_s = repo.to_str().unwrap();

    let id =
        ok(&l.cli(&["task", "new", "--cwd", repo_s, "--body", "片付けの説明", "Fix the cleanup"])).trim().to_string();
    assert!(id.starts_with("t-"), "{id}");
    let t = task_json(&l, &id);
    let short = id.trim_start_matches("t-");
    assert_eq!(t["branch"], format!("tester/fix-the-cleanup-{short}"));
    let slot1 = dir.join("wt/proj/slot-1");
    assert_eq!(t["worktree"], slot1.to_str().unwrap());
    assert_eq!(t["repo"], repo_s);
    assert_eq!(t["base"], "main");
    assert_eq!(git_in(&slot1, &["branch", "--show-current"]), format!("tester/fix-the-cleanup-{short}"));
    // リードは枠の中で、リードの役で立ち、タスクの ID と題を受け取る
    let lead = t["lead"].as_str().unwrap().to_string();
    assert_eq!(t["sessions"], serde_json::json!([lead]));
    let out = l.out("claude");
    assert!(out.contains(&format!("ENV PWD={}", slot1.display())), "{out:?}");
    assert!(out.contains(&format!("ENV GARENNE_TASK_ID={id}")), "{out:?}");
    // 頼んだ人のフォルダの PWD を持ち込まない
    assert!(out.contains(&format!("ENV RAW_PWD={}", slot1.display())), "{out:?}");
    let all = out.join("\n");
    assert!(all.contains(&format!("タスク {id} のタスクリード")) && all.contains("題: Fix the cleanup"), "{out:?}");
    assert!(all.contains("片付けの説明"), "{out:?}");
    assert_eq!(l.sessions().into_iter().find(|v| v["id"] == lead.as_str()).unwrap()["role"], "lead");

    // 開いているタスクの枠は使わず、次の枠を足す。日本語だけの題は task にする
    std::fs::remove_file(dir.join("claude.out")).unwrap();
    let id2 = ok(&l.cli(&["task", "new", "--cwd", repo_s, "片付け"])).trim().to_string();
    let t2 = task_json(&l, &id2);
    assert_eq!(t2["worktree"], dir.join("wt/proj/slot-2").to_str().unwrap());
    assert_eq!(t2["branch"], format!("tester/task-{}", id2.trim_start_matches("t-")));
    l.out("claude");

    // タスクを頼めるのは、人・窓口・リードだけ。リードが頼むと子のタスクになる
    let imp = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let o = l.cli_as(Some(&imp), &["task", "new", "--cwd", repo_s, "実装から"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("人・メインエージェント・タスクリードだけ"), "{o:?}");
    std::fs::remove_file(dir.join("claude.out")).ok();
    let child =
        ok(&l.cli_as(Some(&lead), &["task", "new", "--cwd", repo_s, "--name", "child", "子"])).trim().to_string();
    assert_eq!(task_json(&l, &child)["parent"], id.as_str());
    assert_eq!(task_json(&l, &child)["by"], lead.as_str());

    // リポジトリの外では立てない
    let o = l.cli(&["task", "new", "--cwd", dir.to_str().unwrap(), "外"]);
    assert!(!o.status.success(), "{o:?}");

    // 本体を立て直しても、記録から戻る
    // リードを入れた記録が書けないまま本体が止まっても、立て直すと、枠の中で動いているリードを入れ直す
    let ev = dir.join("data/tasks").join(&id).join("events.jsonl");
    let text = std::fs::read_to_string(&ev).unwrap();
    let kept: Vec<&str> = text.lines().filter(|l| !l.contains("\"joined\"")).collect();
    std::fs::write(&ev, kept.join("\n") + "\n").unwrap();
    let mut l = l;
    l.core.restart();
    let list = ok(&l.cli(&["task", "list"]));
    for i in [&id, &id2, &child] {
        assert!(list.contains(i.as_str()), "{list}");
    }
    // 入れ直すのは、本体が立ち上がってから持ち手に聞いたあと
    let deadline = Instant::now() + Duration::from_secs(60);
    while task_json(&l, &id)["lead"] != lead.as_str() {
        assert!(Instant::now() < deadline, "タスクリードを入れ直さない: {}", task_json(&l, &id));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(task_json(&l, &id)["closed"], serde_json::Value::Null);
}

#[test]
fn task_clean_waits_for_the_planned_prs_and_frees_the_slot() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = dir.join("proj");
    let origin = dir.join("origin.git");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&dir, &["init", "--quiet", "--bare", origin.to_str().unwrap()]);
    std::fs::write(repo.join(".gitignore"), "deps/\n").unwrap();
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.name", "Tester"],
        &["config", "user.email", "t@example.com"],
        &["config", "commit.gpgsign", "false"],
        &["add", "."],
        &["commit", "--quiet", "-m", "first"],
        &["remote", "add", "origin", origin.to_str().unwrap()],
        &["push", "--quiet", "origin", "main"],
    ] {
        git_in(&repo, args);
    }
    let repo_s = repo.to_str().unwrap();
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    let id = ok(&l.cli(&["task", "new", "--cwd", repo_s, "--name", "work", "作業"])).trim().to_string();
    let t = task_json(&l, &id);
    let (lead, branch) = (t["lead"].as_str().unwrap().to_string(), t["branch"].as_str().unwrap().to_string());
    let slot = dir.join("wt/proj/slot-1");
    assert_eq!(t["start"], "origin/main");
    // 依存(無視しているファイル)は片付けても残る
    std::fs::create_dir_all(slot.join("deps")).unwrap();
    std::fs::write(slot.join("deps/lib"), "built\n").unwrap();

    // 出す予定の PR が無ければ、片付けない
    let o = l.cli(&["task", "clean", &id]);
    assert!(err(&o).contains("出す予定の PR が無い"), "{o:?}");
    // 予定を足せるのは、人・窓口・そのタスクのリード
    let other = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let o = l.cli_as(Some(&other), &["task", "pr", "plan", "--task", &id, "よそから"]);
    assert!(err(&o).contains("そのタスクのタスクリードだけ"), "{o:?}");
    assert_eq!(ok(&l.cli_as(Some(&lead), &["task", "pr", "plan", "--task", &id, "本体"])).trim(), "1");

    // 作業を commit して push し、PR を結び付ける
    std::fs::write(slot.join("a.txt"), "work\n").unwrap();
    git_in(&slot, &["add", "."]);
    git_in(&slot, &["commit", "--quiet", "-m", "work"]);
    git_in(&slot, &["push", "--quiet", "origin", &branch]);
    let head = git_in(&slot, &["rev-parse", "HEAD"]);
    // origin(<dir>/origin.git)と同じ owner/repo の URL にする
    let owner = dir.file_name().unwrap().to_str().unwrap().to_string();
    let write_pr = |n: u32, repo: &str, state: &str| {
        std::fs::write(
            dir.join(format!("gh-prs/{n}")),
            format!(
                "{{\"url\":\"https://github.com/{repo}/pull/{n}\",\"state\":\"{state}\",\"headRefOid\":\"{head}\"}}"
            ),
        )
        .unwrap()
    };
    let pr = |state: &str| write_pr(7, &format!("{owner}/origin"), state);
    pr("OPEN");
    let o = l.cli_as(Some(&lead), &["task", "pr", "link", "--task", &id, "1", "8"]);
    assert!(err(&o).contains("no pull requests found"), "{o:?}");
    // よそのリポジトリの PR は結び付けない
    write_pr(9, "other/repo", "MERGED");
    let o = l.cli_as(Some(&lead), &["task", "pr", "link", "--task", &id, "1", "9"]);
    assert!(err(&o).contains("このタスクのリポジトリ"), "{o:?}");
    ok(&l.cli_as(Some(&lead), &["task", "pr", "link", "--task", &id, "1", "7"]));
    assert_eq!(task_json(&l, &id)["prs"][0]["state"], "open");
    let o = l.cli(&["task", "clean", &id]);
    assert!(err(&o).contains("PR 1 は開いている"), "{o:?}");

    // squash でマージされ、リモートの枝が消えた。PR の head に入っているので、commit は届いている
    pr("MERGED");
    git_in(&slot, &["push", "--quiet", "origin", "--delete", &branch]);
    git_in(&slot, &["fetch", "--quiet", "--prune", "origin"]);
    // ただし、新しいファイルが残っていれば、捨ててよいと答えるまで片付けない
    std::fs::write(slot.join("junk.txt"), "j\n").unwrap();
    let o = l.cli(&["task", "clean", &id]);
    assert!(err(&o).contains("マージされていない変更") && err(&o).contains("junk.txt"), "{o:?}");
    assert_eq!(task_json(&l, &id)["prs"][0]["state"], "merged");
    // 捨てるのは人が決める。リードも、よそのセッションでないターミナルも、人の言葉無しでは選べない
    for from in [Some(lead.as_str()), None] {
        let o = l.cli_as(from, &["answer", &format!("{id}/left-1"), "discard"]);
        assert!(err(&o).contains("人が決める"), "{o:?}");
        assert!(!l.cli_as(from, &["task", "clean", &id]).status.success());
    }
    assert!(slot.join("junk.txt").exists());
    let discard = |n: u32| l.cli(&["answer", &format!("{id}/left-{n}"), "discard", "--human", "捨てて"]);
    // 聞いたあとに増えたものは、同じ答えでは捨てない(今の様子で聞き直し、それに答えてもらう)
    std::fs::write(slot.join("more.txt"), "m\n").unwrap();
    assert!(err(&discard(1)).contains("聞いて"), "聞いたときから変わった");
    assert_eq!(task_json(&l, &id)["discarded"], serde_json::Value::Null);
    ok(&discard(2));
    // 答えたあとに様子が変われば、答えは効かない
    std::fs::write(slot.join("junk2.txt"), "j\n").unwrap();
    let o = l.cli(&["task", "clean", &id]);
    assert!(err(&o).contains("junk2.txt"), "{o:?}");
    ok(&discard(3));
    ok(&l.cli(&["task", "clean", &id]));

    // 片付けると、リードは止まり、ブランチは消え、枠は空く(無視しているファイルは残る)
    let t = task_json(&l, &id);
    assert_eq!((t["closed"].as_bool(), t["closed_reason"].as_str()), (Some(true), Some("片付けた")));
    assert_eq!(l.sessions().into_iter().find(|s| s["id"] == lead.as_str()).unwrap()["stopped"], true);
    assert!(!slot.join("junk.txt").exists() && !slot.join("junk2.txt").exists());
    assert_eq!(std::fs::read_to_string(slot.join("deps/lib")).unwrap(), "built\n");
    assert_eq!(git_in(&slot, &["branch", "--show-current"]), "");
    let o =
        Command::new("git").arg("-C").arg(&repo).args(["rev-parse", "--verify", "--quiet", &branch]).output().unwrap();
    assert!(!o.status.success(), "ブランチが残っている");
    assert!(!l.cli(&["task", "pr", "plan", "--task", &id, "終わったあと"]).status.success());

    // 次のタスクは空いた枠を使い回す。PR を出さないタスクは、完了と決めてから片付ける
    std::fs::remove_file(dir.join("claude.out")).ok();
    let id2 = ok(&l.cli(&["task", "new", "--cwd", repo_s, "調べもの"])).trim().to_string();
    assert_eq!(task_json(&l, &id2)["worktree"], slot.to_str().unwrap());
    assert_eq!(std::fs::read_to_string(slot.join("deps/lib")).unwrap(), "built\n");
    let lead2 = task_json(&l, &id2)["lead"].as_str().unwrap().to_string();
    l.out("claude");
    assert!(!l.cli(&["task", "clean", &id2]).status.success());
    ok(&l.cli_as(Some(&lead2), &["task", "done", &id2]));
    // リードが自分で片付けを頼むと、答えを返してから止まる
    ok(&l.cli_as(Some(&lead2), &["task", "clean", &id2]));
    let deadline = Instant::now() + Duration::from_secs(60);
    while l.sessions().into_iter().find(|s| s["id"] == lead2.as_str()).unwrap()["stopped"] != true {
        assert!(Instant::now() < deadline, "片付けを頼んだタスクリードが止まらない");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(task_json(&l, &id2)["closed"], true);
}

#[test]
fn the_core_watches_task_prs_asks_about_closed_ones_and_cleans_up() {
    let l = Launcher::with_env(&[("GARENNE_TASK_POLL_MS", "200")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    std::fs::remove_file(dir.join("claude.out")).ok();
    let id =
        ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "--name", "watch", "見張り"])).trim().to_string();
    let t = task_json(&l, &id);
    let (lead, branch) = (t["lead"].as_str().unwrap().to_string(), t["branch"].as_str().unwrap().to_string());
    let slot = PathBuf::from(t["worktree"].as_str().unwrap());
    l.out("claude");
    ok(&l.cli_as(Some(&lead), &["task", "pr", "plan", "--task", &id, "本体"]));
    std::fs::write(slot.join("a.txt"), "work\n").unwrap();
    git_in(&slot, &["add", "."]);
    git_in(&slot, &["commit", "--quiet", "-m", "work"]);
    git_in(&slot, &["push", "--quiet", "origin", &branch]);
    let head = git_in(&slot, &["rev-parse", "HEAD"]);
    let owner = dir.file_name().unwrap().to_str().unwrap().to_string();
    let pr = |n: u32, state: &str| {
        std::fs::write(
            dir.join(format!("gh-prs/{n}")),
            format!(
                "{{\"url\":\"https://github.com/{owner}/origin/pull/{n}\",\"state\":\"{state}\",\"headRefOid\":\"{head}\"}}"
            ),
        )
        .unwrap()
    };
    pr(7, "OPEN");
    ok(&l.cli_as(Some(&lead), &["task", "pr", "link", "--task", &id, "1", "7"]));
    // 本体からの知らせ(送り手は garenne:task)
    let from_core = |to: &str, has: &str| -> Vec<serde_json::Value> {
        let peek: Vec<serde_json::Value> =
            serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", to, "--json"]))).unwrap();
        peek.into_iter().filter(|n| n["from"] == "garenne:task" && n["body"].as_str().unwrap().contains(has)).collect()
    };
    let wait_for = |to: &str, has: &str| -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(n) = from_core(to, has).into_iter().next() {
                return n;
            }
            assert!(Instant::now() < deadline, "{to} に「{has}」の知らせが届かない: {}", l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    // マージされずに閉じたら、リードに、置き換えるか取りやめるかを聞く(1度だけ)
    pr(7, "CLOSED");
    let q = wait_for(&lead, "マージされないまま閉じられました");
    assert_eq!(q["kind"], "question");
    assert!(q["body"].as_str().unwrap().contains(&format!("garenne answer {id}/pr-1 replace <")), "{q}");
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(from_core(&lead, "マージされないまま閉じられました").len(), 1);
    assert!(from_core(&desk, "マージされないまま閉じられました").is_empty());
    assert_eq!(task_json(&l, &id)["closed"], serde_json::Value::Null);
    // リードが答えずに終わったら、窓口に聞き直す
    ok(&l.cli(&["stop", &lead]));
    wait_for(&desk, "マージされないまま閉じられました");

    // 置き換えて、置き換え先がマージされた。残った新しいファイルがあれば、片付けられない理由を1度だけ知らせる
    let pr_ask = format!("{id}/pr-1");
    let asks = ok(&l.cli(&["asks"]));
    assert!(asks.contains(&pr_ask) && asks.contains("置き換え先の PR の題"), "{asks}");
    // 選べないもの・要る文が無いもの・よそのセッションからの答えは断る
    let refused = |o: Output, why: &str| assert!(String::from_utf8_lossy(&o.stderr).contains(why), "{o:?}");
    refused(l.cli(&["answer", &pr_ask, "retry"]), "選べるのは replace・cancel");
    refused(l.cli(&["task", "raise", &pr_ask, "x"]), "人に上げるものでない");
    refused(l.cli(&["answer", &pr_ask, "replace"]), "題を添える");
    refused(l.cli_as(Some(&lead), &["answer", &pr_ask, "cancel"]), "そのタスクのタスクリードだけ");
    // 人が文で答えたら、PR はそのまま。窓口が返事を添えて出し直すと、伝えた文と返事が付く
    ok(&l.cli(&["answer", &pr_ask, "other", "なぜ閉じたのか教えて"]));
    assert_eq!(task_json(&l, &id)["prs"][0]["state"], "closed");
    ok(&l.cli_as(Some(&desk), &["task", "word", &pr_ask, "別の PR を出してよいですか?", "起動を速くする直しです。"]));
    ok(&l.cli_as(Some(&desk), &["task", "raise", &pr_ask, "別の直しに入れ替えるため"]));
    let shown: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
    let body = shown[0]["background"].as_str().unwrap_or_default();
    assert!(body.contains("なぜ閉じたのか教えて") && body.contains("返事:\n別の直しに入れ替えるため"), "{shown}");
    let heard = task_json(&l, &id)["heard"][0].take();
    assert!(heard["back"] == true && heard["reply"] == "別の直しに入れ替えるため", "{heard}");
    // 上げ直せるのは、文で答えて返事を待っているあいだだけ
    assert!(!l.cli_as(Some(&desk), &["task", "raise", &pr_ask, "もう一度"]).status.success());
    ok(&l.cli_as(Some(&desk), &["answer", &pr_ask, "replace", "やり直し"]));
    refused(l.cli(&["answer", &pr_ask, "cancel"]), "聞いていない");
    let t = task_json(&l, &id);
    assert_eq!((&t["prs"][0]["state"], &t["prs"][1]["title"]), (&"superseded".into(), &"やり直し".into()));
    assert_eq!((&t["answers"][1]["choice"], &t["answers"][1]["by"]), (&"replace".into(), &desk.as_str().into()));
    pr(8, "OPEN");
    ok(&l.cli(&["task", "pr", "link", "--task", &id, "2", "8"]));
    std::fs::write(slot.join("junk.txt"), "j\n").unwrap();
    pr(8, "MERGED");
    let q = wait_for(&desk, "junk.txt");
    let body = q["body"].as_str().unwrap();
    assert!(body.contains("捨ててよいですか") && body.contains(&format!("garenne task raise {id}/left-1")), "{q}");
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(from_core(&desk, "junk.txt").len(), 1);
    assert_eq!(task_json(&l, &id)["closed"], serde_json::Value::Null);

    // 残すと答えたら、変わるまで聞き直さない
    let left = || -> Option<String> {
        // 窓口が中身を見て上げるまで、人には出さない
        assert_eq!(ok(&l.cli(&["asks", "--task", &id, "--json"])).trim(), "[]");
        let all = ok(&l.cli(&["asks", "--task", &id]));
        all.lines().find(|x| x.starts_with(&format!("{id}/left-"))).map(|x| x.split('\t').next().unwrap().to_string())
    };
    let first = left().unwrap();
    ok(&l.cli(&["answer", &first, "keep"]));
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!((left(), from_core(&desk, "junk.txt").len()), (None, 1));
    assert_eq!(task_json(&l, &id)["closed"], serde_json::Value::Null);
    // 同じ名前のまま中身が変わっても、新しい ID で聞き直して知らせる
    std::fs::write(slot.join("junk.txt"), "changed\n").unwrap();
    wait_for(&desk, &format!("garenne answer {id}/left-2 discard"));
    let second = left().unwrap();
    refused(l.cli(&["answer", &first, "discard", "--human", "捨てて"]), "聞いていない");

    // 窓口は、自分では捨てられない。見立てを添えて人に上げる(前に聞いたものは上げられない)
    refused(l.cli_as(Some(&desk), &["answer", &second, "discard"]), "人が決める");
    refused(l.cli_as(Some(&desk), &["task", "raise", &first, "要らない"]), "聞いていない");
    ok(&l.cli_as(
        Some(&desk),
        &["task", "word", &second, "試し書きを捨ててよいですか?", "作業のあとに、試し書きが残りました。"],
    ));
    ok(&l.cli_as(Some(&desk), &["task", "raise", &second, "junk.txt は試し書き。捨ててよいと思う"]));
    let asks: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
    let background = asks[0]["background"].as_str().unwrap();
    assert!(asks[0]["id"] == second.as_str() && background.contains("試し書き"), "{asks}");
    assert!(slot.join("junk.txt").exists());
    // 上げようとしたときに変わっていれば、古い一覧を人に見せず、聞き直す
    std::fs::write(slot.join("junk.txt"), "again\n").unwrap();
    refused(l.cli_as(Some(&desk), &["task", "raise", &second, "要らない"]), "聞いていない");
    let third = left().unwrap();
    assert_eq!(third, format!("{id}/left-3"));

    // 人が捨ててよいと答えると、本体が片付け、窓口に知らせる
    ok(&l.cli_as(Some(&desk), &["answer", &third, "discard", "--human", "いいよ"]));
    wait_for(&desk, "本体が片付けた");
    let t = task_json(&l, &id);
    assert_eq!((t["closed"].as_bool(), t["closed_reason"].as_str()), (Some(true), Some("片付けた")));
    assert!(!slot.join("junk.txt").exists());
    assert_eq!(l.sessions().into_iter().find(|s| s["id"] == lead.as_str()).unwrap()["stopped"], true);

    // 完了と決めたタスクでも、リードが待っていない(振りは許可を待つ)あいだは片付けない
    std::fs::remove_file(dir.join("claude.out")).ok();
    let id2 = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "調べもの"])).trim().to_string();
    let lead2 = task_json(&l, &id2)["lead"].as_str().unwrap().to_string();
    l.out("claude");
    ok(&l.cli_as(Some(&lead2), &["task", "done", &id2]));
    // 続けて見送ったら、窓口に1度だけ知らせる
    wait_for(&desk, "続けて片付けを見送った");
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(from_core(&desk, "続けて片付けを見送った").len(), 1);
    assert_eq!(task_json(&l, &id2)["closed"], serde_json::Value::Null);
    ok(&l.cli(&["stop", &lead2]));
    wait_for(&desk, &format!("タスク {id2}「調べもの」を、本体が片付けた"));
    assert_eq!(task_json(&l, &id2)["closed"], true);
}

#[test]
fn a_leads_sessions_join_its_task_and_report_up() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo_s = repo.to_str().unwrap();
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let other = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let id = ok(&l.cli(&["task", "new", "--cwd", repo_s, "--name", "one", "一つ目"])).trim().to_string();
    let lead = task_json(&l, &id)["lead"].as_str().unwrap().to_string();
    let slot = task_json(&l, &id)["worktree"].as_str().unwrap().to_string();

    // リードが立てたセッションは、リードのタスクに入り、タスクの ID を受け取る
    let imp = ok(&l.cli_as(Some(&lead), &["start", "claude", "--role", "implement", "--cwd", &slot, "作る"]))
        .trim()
        .to_string();
    // 前に立てたセッションが遅れて書いたものと取り違えないよう、このセッションだけのファイルを読む
    let out = l.out_of("claude", &imp);
    assert!(out.contains(&format!("ENV GARENNE_TASK_ID={id}")), "{out:?}");
    assert_eq!(task_json(&l, &id)["sessions"], serde_json::json!([lead, imp]));
    // リードの役のセッションは、タスクの中に立てられない
    let o0 = l.cli_as(Some(&lead), &["start", "claude", "--role", "lead", "--cwd", &slot]);
    assert!(err(&o0).contains("タスクリードの役のセッションを立てられない"), "{o0:?}");
    // タスクの外のセッションが立てたものは入らない
    let o = ok(&l.cli_as(Some(&other), &["start", "claude", "--role", "none"])).trim().to_string();
    assert!(!task_json(&l, &id)["sessions"].as_array().unwrap().iter().any(|s| s == o.as_str()));

    // 上に送る:タスクの中ならリード、リードなら窓口
    let peek = |to: &str| -> Vec<serde_json::Value> {
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", to, "--json"]))).unwrap()
    };
    assert_eq!(ok(&l.cli_as(Some(&imp), &["notify", "--up", "--kind", "report", "できた"])).trim(), lead);
    assert!(peek(&lead).iter().any(|n| n["from"] == imp.as_str() && n["body"] == "できた"));
    assert_eq!(ok(&l.cli_as(Some(&lead), &["notify", "--up", "--kind", "report", "済んだ"])).trim(), desk);
    // タスクの外からは窓口に
    assert_eq!(ok(&l.cli_as(Some(&other), &["notify", "--up", "外から"])).trim(), desk);
    assert!(!l.cli(&["notify", "--up", "人から"]).status.success());

    // リードが2人いても、タスクの中から lead に宛てると、そのタスクのリードに届く
    let id2 = ok(&l.cli(&["task", "new", "--cwd", repo_s, "--name", "two", "二つ目"])).trim().to_string();
    let lead2 = task_json(&l, &id2)["lead"].as_str().unwrap().to_string();
    assert_eq!(ok(&l.cli_as(Some(&imp), &["notify", "--to-role", "lead", "宛て"])).trim(), lead);
    let o2 = l.cli(&["notify", "--to-role", "lead", "人から"]);
    assert!(err(&o2).contains("2 つある"), "{o2:?}");

    // 子のタスクのリードが上に送ると、親のタスクのリードに届く
    let child =
        ok(&l.cli_as(Some(&lead), &["task", "new", "--cwd", repo_s, "--name", "child", "子"])).trim().to_string();
    let lead3 = task_json(&l, &child)["lead"].as_str().unwrap().to_string();
    assert_eq!(ok(&l.cli_as(Some(&lead3), &["notify", "--up", "子から"])).trim(), lead);

    // リードは、自分のタスクの中のセッションに、実装の役を付け外しできる
    ok(&l.cli_as(Some(&lead), &["role", &imp, "none"]));
    ok(&l.cli_as(Some(&lead), &["role", &imp, "implement"]));
    let o3 = l.cli_as(Some(&lead), &["role", &other, "implement"]);
    assert!(err(&o3).contains("自分のタスクの中"), "{o3:?}");
    let o4 = l.cli_as(Some(&lead2), &["role", &imp, "none"]);
    assert!(err(&o4).contains("自分のタスクの中"), "{o4:?}");
    let o5 = l.cli_as(Some(&lead), &["role", &imp, "review"]);
    assert!(!o5.status.success(), "{o5:?}");
    let o6 = l.cli_as(Some(&imp), &["role", &other, "implement"]);
    assert!(err(&o6).contains("そのタスクのタスクリードだけ"), "{o6:?}");

    // 片付けると、リードの立てたセッションも止まる
    ok(&l.cli_as(Some(&lead), &["task", "done", &id]));
    ok(&l.cli(&["task", "clean", &id]));
    let stopped = |s: &str| l.sessions().into_iter().find(|v| v["id"] == s).unwrap()["stopped"] == true;
    assert!(stopped(&lead) && stopped(&imp));
}

#[test]
fn leads_and_the_desk_record_decisions_and_anyone_can_look_them_up() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo_s = repo.to_str().unwrap();
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let other = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let id = ok(&l.cli(&["task", "new", "--cwd", repo_s, "--name", "dec", "決める"])).trim().to_string();
    let lead = task_json(&l, &id)["lead"].as_str().unwrap().to_string();

    // 人の決定は画面から(まだ入り口が無い)
    let o = l.cli(&["decision", "add", "--task", &id, "人から"]);
    assert!(err(&o).contains("画面の入り口"), "{o:?}");
    // そのタスクのリードと窓口だけが記録できる
    let o = l.cli_as(Some(&other), &["decision", "add", "--task", &id, "よそから"]);
    assert!(err(&o).contains("タスクリードとメインエージェントだけ"), "{o:?}");
    let d1 =
        ok(&l.cli_as(Some(&lead), &["decision", "add", "--task", &id, "--body", "依存を残すため", "枠を使い回す"]))
            .trim()
            .to_string();
    let d2 =
        ok(&l.cli_as(Some(&desk), &["decision", "add", "--task", &id, "Worktree は home の下"])).trim().to_string();
    assert!(d1.starts_with("d-") && d2.starts_with("d-"), "{d1} {d2}");

    // だれでも引ける。語で絞れる(大文字と小文字を区別しない)
    let list = |args: &[&str]| -> Vec<serde_json::Value> {
        let mut a = vec!["decision", "list", "--json"];
        a.extend_from_slice(args);
        serde_json::from_str(&ok(&l.cli_as(Some(&other), &a))).unwrap()
    };
    let all = list(&[]);
    assert_eq!(all.iter().map(|d| d["id"].as_str().unwrap()).collect::<Vec<_>>(), [d1.as_str(), d2.as_str()]);
    assert_eq!((all[0]["by"].as_str(), all[0]["role"].as_str()), (Some(lead.as_str()), Some("lead")));
    assert_eq!((all[1]["by"].as_str(), all[1]["role"].as_str()), (Some(desk.as_str()), Some("desk")));
    assert_eq!(all[0]["project"], "proj");
    assert_eq!(list(&["--grep", "WORKTREE"]).len(), 1);
    assert_eq!(list(&["--grep", "依存"]).len(), 1);
    assert_eq!(list(&["--project", "proj", "--task", &id]).len(), 2);
    assert!(list(&["--project", "nothing"]).is_empty());
    let show = ok(&l.cli(&["decision", "show", &d1]));
    assert!(show.contains("枠を使い回す") && show.contains("依存を残すため"), "{show}");

    // 索引は data/projects/<プロジェクト>/decisions.jsonl。消しても、本体を立て直すと作り直す
    let index = dir.join("data/projects/proj/decisions.jsonl");
    assert_eq!(std::fs::read_to_string(&index).unwrap().lines().count(), 2);
    std::fs::remove_file(&index).unwrap();
    let mut l = l;
    l.core.restart();
    // 頼みに答えるのは、索引を作り直したあと(ソケットは、その前に開く)
    let after: Vec<serde_json::Value> = serde_json::from_str(&ok(&l.cli(&["decision", "list", "--json"]))).unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(std::fs::read_to_string(&index).unwrap().lines().count(), 2);
}

#[test]
fn a_lead_removed_while_github_answers_can_no_longer_change_the_task() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let id = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "--name", "gone", "作業"])).trim().to_string();
    let t = task_json(&l, &id);
    let lead = t["lead"].as_str().unwrap().to_string();
    let slot = PathBuf::from(t["worktree"].as_str().unwrap());
    let owner = dir.file_name().unwrap().to_str().unwrap();
    let head = git_in(&slot, &["rev-parse", "HEAD"]);
    std::fs::write(
        dir.join("gh-prs/7"),
        format!(
            "{{\"url\":\"https://github.com/{owner}/origin/pull/7\",\"state\":\"OPEN\",\"headRefOid\":\"{head}\"}}"
        ),
    )
    .unwrap();
    ok(&l.cli_as(Some(&lead), &["task", "pr", "plan", "--task", &id, "本体"]));
    ok(&l.cli_as(Some(&lead), &["task", "pr", "link", "--task", &id, "1", "7"]));
    std::fs::write(slot.join("junk.txt"), "x\n").unwrap();

    let wait = dir.join("gh-prs/7.wait");
    let c = std::ffi::CString::new(wait.to_str().unwrap()).unwrap();
    ok(&l.cli(&["role", &lead, "lead"]));
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let o = std::thread::scope(|s| {
        let asked = s.spawn(|| l.cli_as(Some(&lead), &["task", "clean", &id]));
        // gh が読み始める(本体が答えを待っている)まで待って、役を外す
        let until = Instant::now() + Duration::from_secs(60);
        let hold = loop {
            use std::os::unix::fs::OpenOptionsExt;
            match std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&wait) {
                Ok(f) => break f,
                Err(e) => assert!(Instant::now() < until, "clean が gh を呼ばない: {e}"),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        std::fs::remove_file(&wait).unwrap();
        let off = l.cli(&["role", &lead, "none"]);
        drop(hold);
        ok(&off);
        asked.join().unwrap()
    });
    assert!(String::from_utf8_lossy(&o.stderr).contains("そのタスクのタスクリードだけ"), "{o:?}");
    assert_eq!(task_json(&l, &id)["closed"], serde_json::Value::Null);
    assert!(slot.join("junk.txt").exists());
}

#[test]
fn a_task_with_only_dropped_plans_is_cleaned_only_after_agreeing() {
    let l = Launcher::with_env(&[("GARENNE_TASK_POLL_MS", "200")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let id = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "考え直す"])).trim().to_string();
    let t = task_json(&l, &id);
    let lead = t["lead"].as_str().unwrap().to_string();
    let slot = PathBuf::from(t["worktree"].as_str().unwrap());
    ok(&l.cli(&["task", "pr", "plan", "--task", &id, "やめる予定"]));
    ok(&l.cli(&["task", "pr", "drop", "--task", &id, "1"]));
    // 予定を取りやめただけでは、片付けない(リードが止まっていても)
    ok(&l.cli(&["stop", &lead]));
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(task_json(&l, &id)["closed"], serde_json::Value::Null);

    // 片付けを頼んで聞かれ、捨ててよいと答えたら、答えたあとに変更が消えていても片付ける
    std::fs::write(slot.join("junk.txt"), "j\n").unwrap();
    assert!(!l.cli(&["task", "clean", &id]).status.success());
    // 画面で答えると、知らせる先(リードと窓口)がいなくても片付け、あとから立った窓口に知らせる
    let mut s = Screen::subscribed(&l.core.dir);
    let r = s.ask(
        serde_json::json!({"op": "answer", "ask": format!("{id}/left-1"), "choice": "discard", "note": "要らない"}),
    );
    assert_eq!(r["ok"], true, "{r}");
    std::fs::remove_file(slot.join("junk.txt")).unwrap();
    let until = Instant::now() + Duration::from_secs(60);
    while task_json(&l, &id)["closed"] != true {
        assert!(Instant::now() < until, "片付かない: {}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    while !ok(&l.cli_as(Some(&desk), &["inbox"])).contains("人のひとこと:要らない") {
        assert!(Instant::now() < until, "メインエージェントに知らせない: {}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_screen_gets_which_session_works_on_which_task() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    std::fs::create_dir_all(dir.join("config/garenne/workflows")).unwrap();
    let def =
        "description = \"試し\"\n[[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n";
    std::fs::write(dir.join("config/garenne/workflows/one.toml"), def).unwrap();
    let repo = repo_with_origin(&dir);
    let new = |from: Option<&str>, title: &str| {
        ok(&l.cli_as(from, &["task", "new", "--cwd", repo.to_str().unwrap(), title])).trim().to_string()
    };
    let mut s = Screen::subscribed(&l.core.dir);
    let a = new(None, "親");
    let lead = task_json(&l, &a)["lead"].as_str().unwrap().to_string();
    let b = new(Some(&lead), "子");
    ok(&l.cli(&["task", "flow", "start", "one", "--task", &a]));
    let got = s.until("tasks", "段の番", |t| t.len() == 2 && t[0]["flow"]["state"] == "agent");
    assert_eq!(
        (&got[0]["id"], &got[0]["lead"], &got[0]["flow"]["step"]),
        (&a.into(), &lead.as_str().into(), &"impl".into())
    );
    assert_eq!((&got[1]["id"], &got[1]["parent"]), (&b.as_str().into(), &got[0]["id"]));
    assert!(got[1]["flow"].is_null() && got[1]["sessions"][0] == got[1]["lead"], "{got:?}");
    // 窓口への知らせには、送り手の役とタスクの題が付く(終わったあとも)
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let child = got[1]["lead"].as_str().unwrap().to_string();
    ok(&l.cli_as(Some(&child), &["notify", "--to", &desk, "--kind", "report", "できた"]));
    let recent = |s: &mut Screen| {
        let r = s.ask(serde_json::json!({"op": "recent", "session": desk, "limit": 10}));
        let all = r["recent"].as_array().unwrap_or_else(|| panic!("{r}")).clone();
        let n = all.iter().find(|n| n["body"] == "できた").unwrap().clone();
        (n["role"].clone(), n["title"].clone(), n["task"].clone())
    };
    let want = ("lead".into(), "子".into(), b.as_str().into());
    assert_eq!(recent(&mut s), want);
    // 終わっても、セッションが一覧に残っているあいだは、終わったものとして届く
    ok(&l.cli(&["task", "done", &b]));
    ok(&l.cli(&["task", "clean", &b]));
    let got = s.until("tasks", "終わった", |t| t.len() == 2 && t[1]["closed"] == true);
    assert_eq!(got[1]["id"], b.as_str());
    assert_eq!(recent(&mut s), want);
}

/// タスクを2つ持つリードの頼みは、いるフォルダのタスクに結び付く。決まらなければ断り、環境の ID を当てにしない
#[test]
fn a_lead_of_two_tasks_is_told_apart_by_its_folder() {
    let mut l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let new = |title: &str| {
        let id = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), title])).trim().to_string();
        let t = task_json(&l, &id);
        (id, t["lead"].as_str().unwrap().to_string(), std::path::PathBuf::from(t["worktree"].as_str().unwrap()))
    };
    ok(&l.cli(&["start", "claude", "--role", "desk"]));
    let ((a, lead, slot_a), (b, other, slot_b)) = (new("Alpha"), new("「頼みが読めない」を調べる"));
    let ticket = |title: &str, task: &str| {
        let id = ok(&l.cli(&["ticket", "add", title, "--cwd", repo.to_str().unwrap()])).trim().to_string();
        crate::harness::allow_without_conditions(&l, &id);
        ok(&l.cli(&["ticket", "give", &id, "--to", task, "--why", "x"]));
        id
    };
    let (ta, tb) = (ticket("A の分", &a), ticket("B の分", &b));
    // Beta のリードを、Alpha のリードに替える(入り口はまだ無いので、記録に直に書く)
    ok(&l.cli(&["stop", &other]));
    l.crash();
    let file = l.core.data().join("tasks").join(&b).join("events.jsonl");
    let mut text = std::fs::read_to_string(&file).unwrap();
    for ev in [
        serde_json::json!({ "v": 1, "at_ms": 1, "t": "left", "session": other }),
        serde_json::json!({ "v": 1, "at_ms": 2, "t": "joined", "session": lead, "lead": true }),
    ] {
        text.push_str(&format!("{ev}\n"));
    }
    std::fs::write(&file, text).unwrap();
    l.restart();
    // 環境の ID は、いつも元のタスクのもの
    let at = |cwd: &std::path::Path, args: &[&str]| l.cli_at(cwd, Some(&lead), args, &[("GARENNE_TASK_ID", &a)]);
    let refused = |o: std::process::Output, why: &str| {
        let e = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(!o.status.success() && e.contains(why), "{o:?}");
    };
    let prs = |id: &str| task_json(&l, id)["prs"].as_array().map_or(0, Vec::len);

    // PR の予定・決定は、いるフォルダのタスクに付く
    ok(&at(&slot_b, &["task", "pr", "plan", "--last", "B の PR"]));
    ok(&at(&slot_a, &["task", "pr", "plan", "--last", "A の PR"]));
    assert_eq!(
        (task_json(&l, &a)["prs"][0]["title"].clone(), task_json(&l, &b)["prs"][0]["title"].clone()),
        ("A の PR".into(), "B の PR".into())
    );
    ok(&at(&slot_b, &["decision", "add", "B で決めた"]));
    assert_eq!(
        (task_json(&l, &a)["decisions"].is_null(), &task_json(&l, &b)["decisions"][0]["title"]),
        (true, &"B で決めた".into())
    );
    // どちらでもないフォルダでは断る。指せば通る
    for args in [
        &["task", "pr", "plan", "迷子"][..],
        &["task", "clean"],
        &["decision", "add", "迷子"],
        &["ask", "どちら", "--option", "x", "xになる", "--option", "y", "yになる"],
        &["notify", "--up", "--kind", "report", "迷子"],
        &["task", "new", "--cwd", repo.to_str().unwrap(), "迷子", "--human", "いいよ"],
        &["start", "claude", "--role", "implement", "迷子"],
    ] {
        refused(at(&dir, args), "どれのことか決められない");
    }
    assert_eq!((prs(&a), prs(&b)), (1, 1));
    ok(&at(&dir, &["task", "pr", "plan", "--last", "指した", "--task", &b]));
    assert_eq!((prs(&a), prs(&b)), (1, 2));

    // チケットを指しても決まる。片方のフォルダを指して立てたセッションは、そのタスクに入る
    ok(&at(&dir, &["task", "pr", "plan", "--last", "チケットで指した", "--ticket", &tb]));
    assert_eq!((prs(&a), prs(&b)), (1, 3));
    let made = ok(&at(&slot_a, &["start", "claude", "--role", "implement", "--cwd", slot_b.to_str().unwrap(), "頼む"]));
    let has = |id: &str| task_json(&l, id)["sessions"].as_array().unwrap().iter().any(|s| s == made.trim());
    assert_eq!((has(&a), has(&b)), (false, true));
    // ただの知らせは、どちらのことか分からなくても届く
    ok(&at(&dir, &["notify", "--up", "ひとこと"]));

    // もう一方のフォルダからは、ID で指しても断る
    for args in [
        &["task", "pr", "plan", "x", "--task", &b][..],
        &["task", "pr", "plan", "--last", "x", "--task", &b, "--ticket", &tb],
        &["task", "clean", &b],
        &["decision", "add", "x", "--task", &b],
        &["ticket", "done", &tb],
    ] {
        refused(at(&slot_a, args), "取り違え");
    }
    assert_eq!((prs(&a), prs(&b)), (1, 3));

    // 質問と報告は、いるフォルダのタスクと、そのチケットに付く
    let choices = ["--option", "x", "xになる", "--option", "y", "yになる"];
    let asked = |cwd: &std::path::Path, more: &[&str]| {
        let id = ok(&at(cwd, &[&["ask", "どちら"][..], &choices, more].concat())).trim().to_string();
        let all: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
        let q = all.as_array().unwrap().iter().find(|q| q["id"] == id.as_str()).unwrap().clone();
        (q["task"].as_str().unwrap().to_string(), q["ticket"].as_str().unwrap().to_string())
    };
    assert_eq!(asked(&slot_a, &[]), (a.clone(), ta.clone()));
    assert_eq!(asked(&slot_b, &[]), (b.clone(), tb.clone()));
    // チケットを指せば、どちらでもないフォルダからも決まる。フォルダと食い違えば断る
    assert_eq!(asked(&dir, &["--ticket", &tb]), (b.clone(), tb.clone()));
    refused(at(&slot_a, &[&["ask", "どちら"][..], &choices, &["--ticket", &tb]].concat()), "取り違え");
    refused(at(&slot_a, &["notify", "--up", "--kind", "report", "--ticket", &tb, "済んだ"]), "取り違え");
    ok(&at(&slot_b, &["notify", "--up", "--kind", "report", "済んだ"]));
    let desk = l.sessions().into_iter().find(|s| s["role"] == "desk").unwrap()["id"].as_str().unwrap().to_string();
    let got: serde_json::Value =
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--json", "--session", &desk]))).unwrap();
    let last = got.as_array().unwrap().iter().rfind(|n| n["kind"] == "report").unwrap().clone();
    assert_eq!((&last["body"], &last["ticket"]), (&"済んだ".into(), &tb.as_str().into()));
    // どちらのタスクのことかも残る(ページと最近の知らせは、これで分ける)
    assert_eq!(last["about"], b.as_str());
    // 列で流したものも、いるフォルダのタスクのもの。どちらでもなければ、どのタスクのものともしない
    let ran = |cwd: &std::path::Path, word: &str| {
        ok(&at(cwd, &["queue", "run", "--", "echo", word]));
        let text = std::fs::read_to_string(l.core.data().join("queue.jsonl")).unwrap();
        let all = text.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap());
        all.filter(|v| v["cmd"] == format!("echo {word}")).next_back().unwrap()["task"].clone()
    };
    assert_eq!(
        (ran(&slot_a, "a"), ran(&slot_b, "b"), ran(&dir, "c")),
        (a.as_str().into(), b.as_str().into(), serde_json::Value::Null)
    );

    // 片方を片付けても、もう一方を持つリードは止めない。片付けたフォルダからの頼みは、残ったほうのことにしない
    ok(&at(&slot_a, &["task", "pr", "drop", "1", "--task", &a]));
    // ほかから頼んでも、リードが手を動かしているあいだ(振りは、許しを待っている)は片付けない
    refused(l.cli(&["task", "clean", &a]), "手が空いてから");
    assert!(task_json(&l, &a)["closed"].is_null());
    ok(&at(&slot_a, &["task", "clean", &a]));
    assert_eq!((task_json(&l, &a)["closed"].clone(), task_json(&l, &b)["closed"].is_null()), (true.into(), true));
    std::thread::sleep(Duration::from_secs(1));
    let state = l.sessions().into_iter().find(|s| s["id"] == lead.as_str()).unwrap();
    assert!(state["state"] == "running" && state["stopped"] != true, "{state}");
    refused(at(&slot_a, &["task", "pr", "plan", "迷子"]), "もう終わったタスク");
    ok(&at(&slot_a, &["task", "pr", "plan", "--last", "チケットで指した", "--ticket", &tb]));
    assert_eq!(prs(&b), 4);
    // 1つに戻れば、どこからでもそのタスクのこと
    ok(&at(&dir, &["task", "pr", "plan", "--last", "1つだけ"]));
    assert_eq!(prs(&b), 5);
}

//! 人へのレビュー依頼(`garenne request-review`)

use crate::harness::*;

const POLICY: &str = "[[rule]]\npaths = [\"**\"]\nchecks = [\"sh check.sh\"]\n\n[[rule]]\npaths = [\"docs/**\"]\nverify = \"none\"\napproval = \"user\"\n";

#[test]
fn a_review_is_requested_in_one_shape_or_refused() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    std::fs::create_dir_all(repo.join(".garenne")).unwrap();
    std::fs::write(repo.join(".garenne/policy.toml"), POLICY).unwrap();
    std::fs::write(repo.join("check.sh"), "exit 0\n").unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "--quiet", "-m", "policy"]);
    git_in(&repo, &["push", "--quiet", "origin", "main"]);
    let task = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "見せるもの"])).trim().to_string();
    let rec = task_json(&l, &task);
    let lead = rec["lead"].as_str().unwrap().to_string();
    let slot = std::path::PathBuf::from(rec["worktree"].as_str().unwrap());
    let err = |o: std::process::Output| {
        assert!(!o.status.success(), "{o:?}");
        String::from_utf8(o.stderr).unwrap()
    };
    let full = |at: &'static str| {
        ["request-review", "出してよいか", "--intent", "説明を足す", "--why", "短い", "--instead", "書かない", "困る"]
            .into_iter()
            .chain(["--look", at, "言い方"])
            .collect::<Vec<_>>()
    };

    // 足りないものは、一度に全部並べる
    std::fs::create_dir_all(slot.join("docs")).unwrap();
    std::fs::write(slot.join("docs/a.md"), "一\n二\n").unwrap();
    let e = err(l.cli_as(Some(&lead), &["request-review", "出してよいか"]));
    for want in ["--intent", "--why", "--instead", "--look", "コミットしていない変更"] {
        assert!(e.contains(want), "{want}: {e}");
    }
    git_in(&slot, &["add", "."]);
    git_in(&slot, &["commit", "--quiet", "-m", "docs"]);
    let e = err(l.cli_as(Some(&lead), &full("docs/a.md:3")));
    assert!(e.contains("その行は無い(2 行") && e.contains("garenne queue run -- sh check.sh"), "{e}");
    assert!(err(l.cli_as(Some(&lead), &full("docs/a.md"))).contains("行が無い"));
    assert!(err(l.cli_as(Some(&lead), &full("docs/b.md:1"))).contains("に無い"));
    // 頼めるのは、リードだけ
    let other = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    assert!(err(l.cli_as(Some(&other), &full("docs/a.md:2"))).contains("リードだけ"));

    // 終了コードの分かる macOS でだけ、列の記録から検査が通ったと分かる
    if !cfg!(target_os = "macos") {
        return;
    }
    let check = |cwd: &std::path::Path| {
        let mut c = queue_run_in(&l, &lead, cwd);
        assert!(c.wait().unwrap().success());
        crate::queue::wait_queue(&l, &[], &[]);
    };
    // コミットしていない変更のあるところで流したものは、数えない
    std::fs::write(slot.join("new.txt"), "").unwrap();
    check(&slot);
    std::fs::remove_file(slot.join("new.txt")).unwrap();
    assert!(err(l.cli_as(Some(&lead), &full("docs/a.md:2"))).contains("通った記録が無い"));
    check(&slot);
    let mut print = full("docs/a.md:1-2");
    print.push("--print");
    let text = ok(&l.cli_as(Some(&lead), &print));
    for want in
        ["## 意図\n説明を足す", "- 書かない … 困る", "通った:`sh check.sh`", "リポジトリの 5 行目(docs/**):docs/a.md"]
    {
        assert!(text.contains(want), "{want}: {text}");
    }
    // 方針が、動かして確かめなくてよいとしたものだけなら、確かめていないとは書かない
    assert!(!text.contains("実機チェック"), "{text}");
    assert!(ok(&l.cli(&["asks"])).trim().is_empty(), "--print なのに出した");

    let first = ok(&l.cli_as(Some(&lead), &full("docs/a.md:2"))).trim().to_string();
    assert!(ok(&l.cli(&["asks"])).contains("## とくに見てほしいところ"));
    // 進めて頼み直すと、前のものは取り下がる
    std::fs::write(slot.join("docs/a.md"), "一\n二\n三\n").unwrap();
    git_in(&slot, &["commit", "--quiet", "-am", "more"]);
    assert!(err(l.cli_as(Some(&lead), &full("docs/a.md:3"))).contains("通った記録が無い"));
    check(&slot);
    let second = ok(&l.cli_as(Some(&lead), &full("docs/a.md:3"))).trim().to_string();
    let asks = ok(&l.cli(&["asks"]));
    assert!(!asks.contains(&first) && asks.contains(&second), "{asks}");
    ok(&l.cli_as(Some(&lead), &["answer", &second, "fix", "三を消す", "--human", "三を消して"]));
    let log = std::fs::read_to_string(l.core.data().join("questions.jsonl")).unwrap();
    assert_eq!(log.lines().filter(|l| l.contains("\"t\":\"refused\"")).count(), 6, "{log}");
}

fn queue_run_in(l: &Launcher, lead: &str, cwd: &std::path::Path) -> std::process::Child {
    crate::queue::queue_command(l, Some(lead), &["--", "sh", "check.sh"]).current_dir(cwd).spawn().unwrap()
}

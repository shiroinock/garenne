//! 決まった時刻か push で動く GitHub のワークフローが失敗したら、メインエージェントに知らせること

use crate::harness::*;
use crate::tickets::{unread, until};
use std::time::Duration;

#[test]
fn a_failed_nightly_run_is_told_once() {
    let l = Launcher::with_env(&[("GARENNE_RUNS_POLL_MS", "100"), ("GARENNE_RUNS_RETRY_MS", "100")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let repo = dir.join("night");
    git_in(&dir, &["init", "--quiet", "-b", "main", repo.to_str().unwrap()]);
    git_in(&repo, &["remote", "add", "origin", "https://github.com/o/night.git"]);
    let put = |to: std::path::PathBuf, text: String| {
        std::fs::write(to.with_extension("new"), text).unwrap();
        std::fs::rename(to.with_extension("new"), to).unwrap();
    };
    // `gh run list --workflow=night.yml …` の答え
    let runs = |all: &[(u64, &str, &str)]| {
        let one = |(n, status, how): &(u64, &str, &str)| serde_json::json!({ "number": n, "databaseId": n + 1000, "status": status, "conclusion": how });
        let all: Vec<_> = all.iter().map(one).collect();
        put(dir.join("gh-prs/--workflow=night.yml"), serde_json::Value::from(all).to_string());
    };
    let told = || -> Vec<String> {
        let all = unread(&l, &desk);
        all.iter().map(|n| n["body"].as_str().unwrap().to_string()).filter(|b| b.contains("夜のテスト")).collect()
    };
    let seen = l.core.data().join("runs-seen.json");
    let looked = |number: u64| {
        let v = std::fs::read(&seen).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
        v.is_some_and(|v| v.as_object().unwrap().values().all(|w| w["number"] == number && w["at_ms"] != 0))
    };
    // 次の朝が来たことにする
    let morning = || {
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&seen).unwrap()).unwrap();
        v.as_object_mut().unwrap().values_mut().for_each(|w| w["at_ms"] = 0.into());
        put(seen.clone(), v.to_string());
    };

    // GitHub の結果を読めないあいだは、読み直し続ける(答えのファイルを、まだ置いていない)
    let text =
        format!("[[workflow]]\nname = \"夜のテスト\"\nrepo = {:?}\nfile = \"night.yml\"\n", repo.to_str().unwrap());
    put(dir.join("config/garenne/runs.toml"), text);
    until(&l, "読み直さない", || l.log().contains("の結果を見られない(2 回目"));
    assert!(!seen.exists());

    // 前からある失敗は知らせない
    let old = [(1, "completed", "failure"), (2, "completed", "success")];
    runs(&old);
    until(&l, "見ていない", || looked(2));
    assert_eq!(told(), Vec::<String>::new());

    // 次の朝までは、失敗があっても見に行かない
    let failed =
        [old[0], old[1], (3, "completed", "failure"), (4, "completed", "success"), (5, "completed", "failure")];
    runs(&failed);
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(told(), Vec::<String>::new());

    // 見ていなかった回の失敗を、まとめて、1度ずつ知らせる
    morning();
    until(&l, "見ていない", || looked(5));
    let url = |n: u32| format!("失敗した:https://github.com/o/night/actions/runs/{n}");
    let all = told();
    assert!(all.len() == 2 && all[0].contains(&url(1003)) && all[1].contains(&url(1005)), "{all:?}");
    morning();
    until(&l, "見ていない", || looked(5));
    assert_eq!(told().len(), 2);

    // フォルダの origin が替わったら、番号を比べずに、いちばん新しい回から見る
    git_in(&repo, &["remote", "set-url", "origin", "https://github.com/o/other.git"]);
    runs(&[(3, "completed", "failure"), (4, "completed", "failure")]);
    morning();
    until(&l, "見ていない", || looked(4));
    let all = told();
    assert!(all.len() == 3 && all[2].contains("https://github.com/o/other/actions/runs/1004"), "{all:?}");
}

/// push で動いた回は、push の回として知らせる。前に見た番号は、決まった時刻の回と分けて覚える
#[test]
fn a_failed_run_of_a_push_is_told() {
    let l = Launcher::with_env(&[("GARENNE_RUNS_POLL_MS", "100"), ("GARENNE_RUNS_RETRY_MS", "100")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let repo = dir.join("pushed");
    git_in(&dir, &["init", "--quiet", "-b", "main", repo.to_str().unwrap()]);
    git_in(&repo, &["remote", "add", "origin", "https://github.com/o/pushed.git"]);
    let run = serde_json::json!([{ "number": 7, "databaseId": 1007, "status": "completed", "conclusion": "failure" }]);
    swap(&dir, dir.join("gh-prs/--workflow=ci.yml"), run.to_string());
    let one = format!("[[workflow]]\nname = \"CI\"\nrepo = {:?}\nfile = \"ci.yml\"\n", repo.to_str().unwrap());
    swap(&dir, dir.join("config/garenne/runs.toml"), format!("{one}push = \"main\"\n"));
    let told = || unread(&l, &desk).iter().map(|n| n["body"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let want = "main に push すると GitHub で動く「CI」が、失敗した:https://github.com/o/pushed/actions/runs/1007";
    until(&l, "知らせない", || told().iter().any(|b| b.contains(want)));
    let seen = || std::fs::read_to_string(l.core.data().join("runs-seen.json")).unwrap_or_default();
    until(&l, "覚えない", || seen().contains(&format!("{} ci.yml push main", repo.display())));
}

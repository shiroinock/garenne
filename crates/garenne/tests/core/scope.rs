//! 任せる範囲の表:人だけが決められ、決めた表が効いて、役に届く。

use crate::harness::*;
use crate::tickets::{refused, unread};

#[test]
fn only_the_human_can_widen_what_is_left_to_agents() {
    let mut l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let show = |l: &Launcher| -> serde_json::Value {
        serde_json::from_str(&ok(&l.cli_as(Some(&desk), &["scope", "--json"]))).unwrap()
    };
    // 窓口とリードに、初めの表を渡す
    assert!(l.out_of("claude", &desk).join("\n").contains("任せる範囲"));
    let add = |l: &Launcher, title: &str| ok(&l.cli(&["ticket", "add", title, "--cwd", repo])).trim().to_string();
    let (a, b) = (add(&l, "Alpha"), add(&l, "Beta"));
    crate::harness::allow_without_conditions(&l, &a);
    let task = ok(&l.cli_as(Some(&desk), &["ticket", "start", &a, "--why", "x"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    assert!(l.out_of("claude", &lead).join("\n").contains("公開・デプロイ"));
    assert!(show(&l)["pending"].is_null());

    // 設定に書いただけでは効かない。決めるのは人だけで、人の言葉を伝えることもできない
    let conf = dir.join("config/garenne/scope.toml");
    std::fs::write(&conf, "[all]\npublish = \"go\"\nstart_todo = \"ask\"\n").unwrap();
    let v = show(&l);
    assert!(v["table"] == serde_json::json!({}) && v["pending"]["changes"].as_array().unwrap().len() == 2, "{v}");
    let mark = v["pending"]["mark"].as_str().unwrap().to_string();
    for who in [&desk, &lead] {
        refused(l.cli_as(Some(who), &["scope", "accept", &mark]), "人だけ");
    }
    assert!(ok(&l.cli(&["scope"])).contains("注意"));
    // 見せたものから変わっていれば断る
    std::fs::write(&conf, "[all]\nstart_todo = \"ask\"\n").unwrap();
    refused(l.cli(&["scope", "accept", &mark]), "見せたものから変わった");
    let mark = show(&l)["pending"]["mark"].as_str().unwrap().to_string();
    ok(&l.cli(&["scope", "accept", &mark]));

    // 決めた表が効き、窓口とリードに届き、本体を立て直しても残る
    let told = |l: &Launcher, who: &str| {
        let got = unread(l, who).into_iter().filter(|n| n["body"].as_str().unwrap().contains("任せる範囲の表を変えた"));
        got.count()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while [&desk, &lead].iter().any(|who| told(&l, who) == 0) {
        assert!(std::time::Instant::now() < deadline, "{}", l.log());
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    crate::harness::allow_without_conditions(&l, &b);
    refused(l.cli_as(Some(&desk), &["ticket", "start", &b, "--why", "x"]), "任せる範囲");
    l.crash_and_restart();
    refused(l.cli_as(Some(&desk), &["ticket", "start", &b, "--why", "x"]), "任せる範囲");
    // 始めてよいという言葉は、余裕が無くても始めてよいという言葉ではない
    fake_mac(&dir, 100.0);
    let start = ["ticket", "start", &b, "--why", "x", "--human", "始めて"];
    refused(l.cli_as(Some(&desk), &start), "許しとしてだけ扱う");
    // 待っているリードが、自分で始めることもできない
    refused(l.cli_as(Some(&lead), &["ticket", "take", &b, "--why", "x"]), "メインエージェントに上げる");
    // 担当のいるものも、窓口には通らない道を案内しない
    let again = ["ticket", "start", &a, "--why", "x", "--human", "始めて"];
    let no = l.cli_as(Some(&desk), &again);
    let why = String::from_utf8_lossy(&no.stderr).to_string();
    assert!(!no.status.success() && why.contains("タスクリードを外してから") && !why.contains("もう一度頼む"), "{why}");
    fake_mac(&dir, 1.0);
    ok(&l.cli_as(Some(&desk), &start));

    // どのリポジトリか分からなければ(試験の origin は手元のもの)、リポジトリだけの「必ず聞く」も当てはまるとみなす
    std::fs::write(&conf, "[repo.\"me/proj\"]\nstart_todo = \"ask\"\n").unwrap();
    let mark = show(&l)["pending"]["mark"].as_str().unwrap().to_string();
    ok(&l.cli(&["scope", "accept", &mark]));
    let c = add(&l, "Gamma");
    crate::harness::allow_without_conditions(&l, &c);
    refused(l.cli_as(Some(&desk), &["ticket", "start", &c, "--why", "x"]), "任せる範囲");
    git_in(std::path::Path::new(repo), &["remote", "set-url", "origin", "https://github.com/me/other.git"]);
    refused(l.cli_as(Some(&desk), &["ticket", "give", &c, "--to", "t-none", "--why", "x"]), "t-none");
    git_in(std::path::Path::new(repo), &["remote", "set-url", "origin", "https://github.com/Me/Proj.git"]);
    refused(l.cli_as(Some(&desk), &["ticket", "give", &c, "--to", "t-none", "--why", "x"]), "任せる範囲");

    // 始めていないものを済みにするのも、PR を添えても添えなくても、同じ決まり
    std::fs::write(&conf, "[all]\ndone_by_pr = \"ask\"\n").unwrap();
    let mark = show(&l)["pending"]["mark"].as_str().unwrap().to_string();
    ok(&l.cli(&["scope", "accept", &mark]));
    let url = "https://github.com/me/proj/pull/1";
    for args in [&["ticket", "done", &c][..], &["ticket", "done", &c, "--by-pr", url]] {
        refused(l.cli_as(Some(&desk), args), "任せる範囲");
    }

    // 記録に読めない行があれば、緩めずに慎重にし、窓口に知らせる
    std::fs::remove_file(&conf).unwrap();
    let mark = show(&l)["pending"]["mark"].as_str().unwrap().to_string();
    ok(&l.cli(&["scope", "accept", &mark]));
    l.crash();
    let log = dir.join("data/scope.jsonl");
    let text = std::fs::read_to_string(&log).unwrap();
    std::fs::write(&log, text + "{\"v\":2}\n").unwrap();
    l.restart();
    refused(l.cli_as(Some(&desk), &["ticket", "give", &c, "--to", "t-none", "--why", "x"]), "任せる範囲");
    let told = || unread(&l, &desk).iter().any(|n| n["body"].as_str().unwrap().contains("決め直してもらう"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !told() {
        assert!(std::time::Instant::now() < deadline, "{}", l.log());
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // 聞かずに決めたことに、表のどれに当たるかを残す
    let args = ["decision", "add", "分け方", "--task", &task, "--body", "わけ", "--scope", "craft"];
    let d = ok(&l.cli_as(Some(&lead), &args)).trim().to_string();
    assert!(ok(&l.cli(&["decision", "show", &d])).contains("任せる範囲: 頼まれたことの中での"));
}

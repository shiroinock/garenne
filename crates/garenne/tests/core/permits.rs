//! 人に許しを聞く、項目の決まった質問(`garenne ask permit`)

use crate::harness::*;
use std::time::{Duration, Instant};

const URL: &str = "https://github.com/me/proj/pull/7";

/// GitHub の振り。`head`・`files`・`ci`・`state` のファイルで、PR の様子を決める
fn github(l: &Launcher) -> std::path::PathBuf {
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    for (f, text) in [("head", "aaaa1111aaaa1111"), ("state", "OPEN"), ("files", "[\"src/a.rs\"]\n")] {
        std::fs::write(dir.join(f), text).unwrap();
    }
    std::fs::write(dir.join("ci"), check("nix", "SUCCESS")).unwrap();
    let script = r#"#!/bin/sh
cd 'DIR'
[ -e down ] && { echo 'gh: rate limit' >&2; exit 1; }
head=$(cat head); state=$(cat state)
case "$1 $2" in
'pr view') echo "{\"url\":\"URL\",\"state\":\"$state\",\"headRefOid\":\"$head\"}";;
'api repos/me/proj/pulls/7') echo "{\"title\":\"一覧を速くする\",\"changed_files\":$(wc -l < files),\"head\":{\"sha\":\"$head\"}}";;
'api repos/me/proj/pulls/7/files?per_page=100') cat files;;
'api graphql') echo "{\"data\":{\"repository\":{\"pullRequest\":{\"state\":\"$state\",\"headRefOid\":\"$head\",\"baseRefName\":\"main\",\"isDraft\":false,\"mergeable\":\"MERGEABLE\",\"mergeStateStatus\":\"CLEAN\",\"isMergeQueueEnabled\":false,\"commits\":{\"nodes\":[{\"commit\":{\"oid\":\"$head\",\"checkSuites\":{\"pageInfo\":{\"hasNextPage\":false},\"nodes\":[]},\"statusCheckRollup\":{\"contexts\":{\"pageInfo\":{\"hasNextPage\":false},\"nodes\":[$(cat ci)]}}}}]}}}}}";;
*) echo "知らない頼み: $*" >&2; exit 1;;
esac
"#;
    std::fs::write(dir.join("gh"), script.replace("DIR", dir.to_str().unwrap()).replace("URL", URL)).unwrap();
    dir
}

fn check(name: &str, conclusion: &str) -> String {
    format!(
        r#"{{"__typename":"CheckRun","name":"{name}","status":"COMPLETED","conclusion":"{conclusion}","isRequired":true}}"#
    )
}

fn full<'a>(target: &'a str, reason: &'a str) -> Vec<&'a str> {
    let head = ["ask", "permit", "--target", target, "--question", "main に入れていいですか?", "--reason", reason];
    let rest = [
        "--if-yes",
        "マージする",
        "--if-no",
        "閉じる",
        "--silence",
        "wait",
        "--change",
        "一覧が速くなる",
        "--harm",
        "無い",
        "--problem",
        "一覧が遅い",
    ];
    head.into_iter().chain(rest).collect()
}

fn err(o: std::process::Output) -> String {
    assert!(!o.status.success(), "{o:?}");
    String::from_utf8(o.stderr).unwrap()
}

fn asks(l: &Launcher) -> Vec<serde_json::Value> {
    serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap()
}

fn notices(l: &Launcher, me: &str) -> String {
    ok(&l.cli_as(Some(me), &["inbox"]))
}

#[test]
fn permission_is_asked_in_one_shape_and_only_for_what_was_shown() {
    let l = Launcher::new();
    let dir = github(&l);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk", "hi"])).trim().to_string();
    let ask = |args: &[&str]| l.cli_as(Some(&desk), args);

    // 足りないものは、一度に全部言い、何も出さない
    let e = err(ask(&["ask", "permit"]));
    for name in [
        "対象",
        "聞くこと",
        "聞く理由",
        "「いいよ」のあとにすること",
        "「だめ」なら、読む人に起きること",
        "答えが無いまま",
        "「いいよ」なら、読む人に起きること",
        "いま困っていること",
        "「いいよ」のとき困ること",
    ] {
        assert!(e.contains(name), "{name}: {e}");
    }
    assert!(err(ask(&full(URL, "念のため"))).contains("という決まりは無い"));
    std::fs::write(dir.join("files"), "[\"src/a.rs\"]\n[\".github/workflows/ci.yml\"]\n").unwrap();
    assert!(err(ask(&full(URL, "守りを弱めること"))).contains("「注意の要るマージ」も選ぶ"));
    assert!(asks(&l).is_empty());

    // 出た文が、画面に出る中身と同じ
    let args = full(URL, "注意の要るマージ");
    // URL に付いたログインの情報は、残さない
    let text = ok(&ask(&full("https://me:himitsu@github.com/me/proj/pull/7", "注意の要るマージ")));
    assert!(
        !text.contains("himitsu")
            && !std::fs::read_to_string(l.core.data().join("questions.jsonl")).unwrap().contains("himitsu")
    );
    assert!(text.contains("main に入れていいですか?") && text.contains(&format!("- 対象:{URL}")), "{text}");
    assert!(text.contains("- 注意:守りに関わるファイルの変更 1"), "{text}");
    let a = asks(&l).remove(0);
    for want in [
        "「一覧を速くする」",
        "commit:aaaa1111aaaa",
        "1 つ通った",
        "2 個(src/a.rs・.github/workflows/ci.yml)",
        "聞く理由:注意の要るマージ",
    ] {
        assert!(a["detail"].as_str().unwrap().contains(want) && !text.contains(want), "{want}: {a}");
    }
    assert!(a["brief"].as_str().unwrap().lines().all(|l| text.contains(l)), "{a}");
    // 前の版の画面のために、本文には全部を入れておく
    for want in ["「いいよ」なら:一覧が速くなる", "「だめ」なら:閉じる", "聞く理由:注意の要るマージ"]
    {
        assert!(a["background"].as_str().unwrap().contains(want), "{want}: {a}");
    }
    // 答えごとに起きることは、会話では行に、画面では選ぶ所の横に出す
    assert_eq!((&a["choices"][0]["effect"], &a["choices"][1]["effect"]), (&"一覧が速くなる".into(), &"閉じる".into()));
    assert!(text.contains("- 「いいよ」なら:一覧が速くなる\n- 「だめ」なら:閉じる\n"), "{text}");
    let labels: Vec<_> = a["choices"].as_array().unwrap().iter().map(|c| c["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["いいよ", "だめ", "文で答える"]);

    // 出し直すと、いまの検査の結果になる。同じことを聞き直せば、前のものは取り下がる
    std::fs::write(dir.join("ci"), format!("{},{}", check("nix", "SUCCESS"), check("apps", "FAILURE"))).unwrap();
    let again = ok(&ask(&["ask", "permit", "--show"]));
    assert!(again.contains("落ちた検査 1") && asks(&l)[0]["detail"].as_str().unwrap().contains("落ちた: apps"));
    ok(&ask(&args));
    let open = asks(&l);
    assert!(open.len() == 1 && open[0]["id"] != a["id"], "{open:?}");
    let id = open[0]["id"].as_str().unwrap();

    // 聞いたときのままだと確かめられなければ、「いいよ」は受けない。動いていれば、取り下げて知らせる
    let yes = ["answer", id, "yes", "--human", "いいよ"];
    std::fs::write(dir.join("down"), "").unwrap();
    assert!(err(ask(&yes)).contains("まだ受けられない") && asks(&l).len() == 1);
    std::fs::remove_file(dir.join("down")).unwrap();
    std::fs::write(dir.join("head"), "bbbb2222bbbb2222").unwrap();
    assert!(err(ask(&yes)).contains("取り下げた"));
    assert!(asks(&l).is_empty() && notices(&l, &desk).contains("進めない"));

    // 聞き直したものは、その中身だけの許しになる
    ok(&ask(&args));
    let id = asks(&l)[0]["id"].as_str().unwrap().to_string();
    ok(&l.cli(&["answer", &id, "yes", "--human", "いいよ"]));
    let n = notices(&l, &desk);
    assert!(n.contains("答え:いいよ") && n.contains("commit bbbb2222bbbb2222 だけ"), "{n}");
}

fn gone(l: &Launcher, what: &str) {
    let until = Instant::now() + Duration::from_secs(60);
    while !asks(l).is_empty() {
        assert!(Instant::now() < until, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_question_left_alone_is_withdrawn_and_never_allowed() {
    let mut l = Launcher::with_env(&[("GARENNE_PERMITS_POLL_MS", "50")]);
    let dir = github(&l);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk", "hi"])).trim().to_string();
    ok(&l.cli_as(Some(&desk), &full(URL, "公開・デプロイ")));
    std::fs::write(dir.join("head"), "cccc").unwrap();
    gone(&l, "動いた PR の質問が残っている");
    assert!(notices(&l, &desk).contains("PR の中身が動いた"));

    // 時刻が来たもの(記録の時刻を、過ぎたものに書き換えて立て直す)
    let mut args = full("~/old を消す", "消すこと");
    let i = args.iter().position(|a| *a == "wait").unwrap();
    args[i] = "2099-01-01 09:00";
    let text = ok(&l.cli_as(Some(&desk), &args));
    assert!(asks(&l).iter().any(|a| a["detail"].as_str().unwrap().contains("に取り下げる(進めない)")), "{text}");
    l.crash();
    let file = l.core.data().join("questions.jsonl");
    let old = std::fs::read_to_string(&file).unwrap();
    let at =
        old.rsplit_once("\"until_ms\":").unwrap().1.split(|c: char| !c.is_ascii_digit()).next().unwrap().to_string();
    std::fs::write(&file, old.replace(&at, "1000")).unwrap();
    l.restart_with(&[("GARENNE_PERMITS_POLL_MS", "50")]);
    gone(&l, "時刻の来た質問が残っている");
    assert!(notices(&l, &desk).contains("答えが無かった"));
    // 取り下げたことを知らせる前に本体が止まっても、立ち上がってから知らせる
    l.crash();
    let log = std::fs::read_to_string(&file).unwrap();
    let cut = log.rfind("\"t\":\"lapse_told\"").and_then(|i| log[..i].rfind('\n')).unwrap();
    std::fs::write(&file, &log[..=cut]).unwrap();
    l.restart_with(&[("GARENNE_PERMITS_POLL_MS", "50")]);
    let until = Instant::now() + Duration::from_secs(60);
    while !notices(&l, &desk).contains("答えが無かった") {
        assert!(Instant::now() < until, "取り下げたことを知らせ直さない");
        std::thread::sleep(Duration::from_millis(50));
    }
}

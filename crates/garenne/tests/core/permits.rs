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
    let head = ["ask", "permit", "--target", target, "--do", "main に入れる", "--reason", reason];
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
        "すること",
        "聞く理由",
        "「いいよ」なら起きること",
        "「だめ」なら起きること",
        "答えが無いまま",
        "変わること",
        "悪くなること",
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
    for want in [
        "PR「一覧を速くする」",
        "commit:aaaa1111aaaa",
        "1 つ通った",
        "2 個(src/a.rs・.github/workflows/ci.yml)",
        "main に入れる。進めてよいですか?",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    let a = asks(&l).remove(0);
    assert!(text.starts_with(a["background"].as_str().unwrap()), "{a}");
    let labels: Vec<_> = a["choices"].as_array().unwrap().iter().map(|c| c["label"].as_str().unwrap()).collect();
    assert_eq!(labels, ["いいよ", "だめ", "文で答える"]);

    // 出し直すと、いまの検査の結果になる。同じことを聞き直せば、前のものは取り下がる
    std::fs::write(dir.join("ci"), format!("{},{}", check("nix", "SUCCESS"), check("apps", "FAILURE"))).unwrap();
    let again = ok(&ask(&["ask", "permit", "--show"]));
    assert!(again.contains("落ちた: apps") && asks(&l)[0]["background"].as_str().unwrap().contains("落ちた: apps"));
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
    assert!(text.contains("に取り下げる(進めない)"), "{text}");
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

/// 守りのファイルを変える PR への答えと並べて、強めるだけの変更だったかを残す。GitHub に聞けなくても、答えは受ける
#[test]
fn what_the_rule_would_have_said_is_kept_beside_the_answer() {
    let l = Launcher::new();
    let dir = github(&l);
    let sha = "3dc140bfc76c49fbd4dd958429132e3746bcb086";
    let old = format!(
        "on:\n  pull_request:\npermissions:\n  contents: read\njobs:\n  a:\n    steps:\n      - uses: a/b@{sha}\n      - run: x\n"
    );
    std::fs::write(dir.join("old.yml"), &old).unwrap();
    std::fs::write(dir.join("new.yml"), format!("{old}  b:\n    runs-on: r\n    steps:\n      - uses: a/b@{sha}\n"))
        .unwrap();
    std::fs::write(dir.join("files"), "[\".github/workflows/ci.yml\"]\n").unwrap();
    let gh = std::fs::read_to_string(dir.join("gh")).unwrap();
    let more = "case \"$2 $6\" in 'repos/me/proj/pulls/7 .base.sha') echo base; exit;; esac\ncase \"$2\" in\n\
        *compare/base...*) echo from; exit;;\n*contents/.github/workflows/ci.yml?ref=from) cat old.yml; exit;;\n\
        *contents/.github/workflows/ci.yml?ref=aaaa*) [ -e gone ] && { echo 'gh: HTTP 500' >&2; exit 1; }; cat new.yml; exit;;\nesac\n";
    std::fs::write(dir.join("gh"), gh.replacen("case \"$1 $2\" in", &format!("{more}case \"$1 $2\" in"), 1)).unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk", "hi"])).trim().to_string();
    let log = l.core.data().join("would-say.jsonl");
    let answer = |choice: &str, n: usize| -> serde_json::Value {
        ok(&l.cli_as(Some(&desk), &full(URL, "注意の要るマージ")));
        let id = asks(&l)[0]["id"].as_str().unwrap().to_string();
        ok(&l.cli(&["answer", &id, choice, "--human", "himitsu"]));
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            // 答えを受けたときの行と、GitHub に聞き終えたときの行
            if text.lines().count() == 2 * n {
                assert!(text.lines().nth(2 * n - 2).unwrap().contains("まだ見ていない"), "{text}");
                assert!(!text.contains("himitsu"), "人の言葉は写さない: {text}");
                return serde_json::from_str(text.lines().last().unwrap()).unwrap();
            }
            assert!(Instant::now() < until, "{text}\n{}", l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let got = answer("yes", 1);
    assert!(got["say"] == "go" && got["answer"] == "yes" && got["criterion"] == "guards", "{got}");
    std::fs::write(dir.join("new.yml"), old.replace("- run: x", "- run: x || true")).unwrap();
    let got = answer("no", 2);
    assert!(
        got["say"] == "ask" && got["answer"] == "no" && got["why"][0].as_str().unwrap().contains("ci.yml"),
        "{got}"
    );
    std::fs::write(dir.join("gone"), "").unwrap();
    assert_eq!(answer("yes", 3)["say"], "unknown");
}

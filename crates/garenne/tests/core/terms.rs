//! 人への質問の言葉の検査(外のコマンドに聞く)

use crate::harness::*;
use crate::tickets::refused;
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const NOT_CHECKED: &str = "言葉の検査ができなかった";

/// 検査のコマンドの振り。呼ばれるたびに `calls` に1行足し、`input` に文を写して、`answer.sh` に答えさせる。一覧が無ければ、
/// 本物と同じく 2 で終わる
struct Checker<'a>(&'a Launcher, PathBuf);

impl Checker<'_> {
    fn new(l: &Launcher) -> Checker<'_> {
        use std::os::unix::fs::PermissionsExt;
        let d = l.core.dir.join("checker");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("list.md"), "- 古い言葉 → 新しい言葉\n").unwrap();
        let sh = format!(
            "#!/bin/sh\ncd '{}'\necho x >> calls\ncat > input\n[ \"$1\" = --terms ] && [ -f \"$2\" ] || {{ echo '一覧が読めない' >&2; exit 2; }}\n. ./answer.sh\n",
            d.display()
        );
        std::fs::write(d.join("term-check"), sh).unwrap();
        std::fs::set_permissions(d.join("term-check"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let c = Checker(l, d);
        c.clean();
        c
    }

    fn set(&self, command: &str, list: &str) {
        let d = self.0.core.dir.join("config/garenne");
        std::fs::create_dir_all(&d).unwrap();
        let at = |n: &str| self.1.join(n).display().to_string();
        std::fs::write(d.join("terms.toml"), format!("command = {:?}\nlist = {:?}\n", at(command), at(list))).unwrap();
    }

    fn on(&self) {
        self.set("term-check", "list.md");
    }

    fn answer(&self, sh: &str) {
        std::fs::write(self.1.join("answer.sh"), sh).unwrap();
    }

    fn clean(&self) {
        self.answer("echo '{\"findings\":[]}'");
    }

    /// `at` 文字目に、使わない言葉がある
    fn finds(&self, at: usize) {
        let one = format!(r#"{{"term":"古い言葉","instead":"新しい言葉","text":"x","start":{at},"end":{}}}"#, at + 4);
        self.answer(&format!("echo '{{\"findings\":[{one}]}}'; exit 1"));
    }

    fn calls(&self) -> usize {
        std::fs::read_to_string(self.1.join("calls")).unwrap_or_default().lines().count()
    }
}

fn session(l: &Launcher) -> String {
    ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string()
}

fn asks(l: &Launcher) -> Vec<Value> {
    serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap()
}

const ASK: [&str; 12] = [
    "ask",
    "色は",
    "--option",
    "赤",
    "赤になる",
    "--option",
    "青",
    "青になる",
    "--background",
    "いまは白",
    "--blocks",
    "色の画面",
];

const PERMIT: [&str; 20] = [
    "ask",
    "permit",
    "--target",
    "古いブランチ",
    "--question",
    "消していいですか?",
    "--reason",
    "消すこと",
    "--if-yes",
    "消す",
    "--if-no",
    "残す",
    "--silence",
    "wait",
    "--change",
    "一覧が短くなる",
    "--harm",
    "無い",
    "--problem",
    "一覧が長い",
];

#[test]
fn questions_are_not_checked_without_a_terms_setting() {
    let l = Launcher::new();
    let (me, c) = (session(&l), Checker::new(&l));
    c.finds(0);
    let o = l.cli_as(Some(&me), &ASK);
    ok(&o);
    assert!(!String::from_utf8_lossy(&o.stderr).contains(NOT_CHECKED), "{o:?}");
    assert_eq!((c.calls(), asks(&l).len()), (0, 1));
}

#[test]
fn a_question_with_a_listed_term_is_refused_and_the_asker_is_told_what_to_write_instead() {
    let l = Launcher::new();
    let (me, c) = (session(&l), Checker::new(&l));
    c.on();
    // 聞いた文の、どの項目にあるかも言う
    c.finds(0);
    refused(l.cli_as(Some(&me), &ASK), "質問の「古い言葉」→ 新しい言葉");
    let input = std::fs::read_to_string(c.1.join("input")).unwrap();
    for (word, name) in [("赤", "選択肢"), ("青になる", "効果"), ("色の画面", "止まるもの"), ("いまは", "背景")]
    {
        c.finds(input[..input.find(word).unwrap()].chars().count());
        refused(l.cli_as(Some(&me), &ASK), &format!("{name}の「古い言葉」→ 新しい言葉"));
    }
    assert!(asks(&l).is_empty(), "出ていないこと");
    // 直せば出る
    c.clean();
    let o = l.cli_as(Some(&me), &ASK);
    ok(&o);
    assert!(!String::from_utf8_lossy(&o.stderr).contains(NOT_CHECKED) && asks(&l).len() == 1, "{o:?}");
}

#[test]
fn permission_and_stuck_workflow_questions_are_checked_too() {
    let l = Launcher::new();
    let (me, c) = (session(&l), Checker::new(&l));
    c.on();
    c.finds(0);
    refused(l.cli_as(Some(&me), &PERMIT), "「古い言葉」→ 新しい言葉");
    refused(l.cli_as(Some(&me), &["task", "word", "t-aaaaaa/flow-1", "題", "説明"]), "質問の「古い言葉」→ 新しい言葉");
    assert_eq!((c.calls(), asks(&l).len()), (2, 0));
    // 質問でない頼みでは、呼ばない
    ok(&l.cli(&["task", "list"]));
    assert_eq!(c.calls(), 2);
}

#[test]
fn a_question_goes_through_when_the_check_cannot_judge_and_both_sides_are_told_why() {
    let l = Launcher::new();
    let (me, c) = (session(&l), Checker::new(&l));
    let cases: [(&str, &str, &str, &str); 6] = [
        ("no-such-command", "list.md", "", "コマンドが無い"),
        ("term-check", "no-such-list.md", "", "一覧が読めない"),
        ("term-check", "list.md", "echo '辞書が無い' >&2; exit 2", "辞書が無い"),
        ("term-check", "list.md", "sleep 600", "時間内"),
        // 答えらしいものを出していても、2 なら判定できていない。わけが無くても、終了コードは言う
        (
            "term-check",
            "list.md",
            r#"echo '{"findings":[{"term":"a","instead":"b","start":0}]}'; exit 2"#,
            "終了コード 2",
        ),
        ("term-check", "list.md", "echo x", "答えの形が違う"),
    ];
    for (n, (command, list, sh, why)) in cases.iter().enumerate() {
        c.set(command, list);
        c.answer(sh);
        for (args, kind) in [(&ASK[..], "質問"), (&PERMIT[..], "許可")] {
            let mut args = args.to_vec();
            // 同じ文の質問を、重ねない
            let new = format!("{n}:{}", args[if kind == "質問" { 1 } else { 5 }]);
            args[if kind == "質問" { 1 } else { 5 }] = &new;
            let o = l.cli_as(Some(&me), &args);
            ok(&o);
            let told = String::from_utf8_lossy(&o.stderr).into_owned();
            assert!(told.contains(NOT_CHECKED) && told.contains(why), "{kind} {why}: {told}");
            let all = asks(&l);
            let shown = all.iter().find(|a| a["question"].as_str().unwrap().contains(&new)).unwrap();
            for k in ["brief", "background"] {
                let t = shown[k].as_str().unwrap();
                assert!(t.contains(NOT_CHECKED) && t.contains(why), "{kind} {why} {k}: {t}");
            }
        }
    }
}

/// 設定のリンクの先が無いのは、設定が無いのとは違う
#[test]
fn a_dangling_setting_is_told() {
    let l = Launcher::new();
    let me = session(&l);
    let d = l.core.dir.join("config/garenne");
    std::fs::create_dir_all(&d).unwrap();
    std::os::unix::fs::symlink("/no/such/terms.toml", d.join("terms.toml")).unwrap();
    // 背景が上限いっぱいでも、検査できなかっただけで断らない
    let long = l.core.dir.join("long");
    std::fs::write(&long, "あ".repeat(garenne::proto::MAX_BODY / 3)).unwrap();
    let mut args = ASK.to_vec();
    args[9] = "-";
    let o = l.cli_from(Some(&me), &args, std::fs::File::open(&long).unwrap());
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains(NOT_CHECKED), "{o:?}");
    assert!(asks(&l)[0]["brief"].as_str().unwrap().contains(NOT_CHECKED));
}

#[test]
fn the_checker_runs_once_per_question() {
    let l = Launcher::new();
    let (me, c) = (session(&l), Checker::new(&l));
    c.on();
    ok(&l.cli_as(Some(&me), &ASK));
    assert_eq!(c.calls(), 1);
    let input = std::fs::read_to_string(c.1.join("input")).unwrap();
    assert!(ASK[1..].iter().filter(|a| !a.starts_with("--")).all(|t| input.contains(t)), "{input}");
    ok(&l.cli_as(Some(&me), &PERMIT));
    assert_eq!(c.calls(), 2);
}

#[test]
fn the_checker_is_stopped_when_it_takes_too_long() {
    let l = Launcher::new();
    let (me, c) = (session(&l), Checker::new(&l));
    c.on();
    // 子も一緒に止める
    c.answer("sleep 600 & echo $! > child; echo $$ > parent; wait");
    let begin = Instant::now();
    ok(&l.cli_as(Some(&me), &ASK));
    assert!(begin.elapsed() < Duration::from_secs(60), "{:?}", begin.elapsed());
    for f in ["parent", "child"] {
        wait_dead(std::fs::read_to_string(c.1.join(f)).unwrap().trim().parse().unwrap());
    }
}

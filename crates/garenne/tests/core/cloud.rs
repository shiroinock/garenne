//! チケットをクラウドのセッションに出すこと(「指摘」の番号は、#244 のレビューのもの)

use crate::harness::*;
use crate::tickets::{refused, unread};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// 本体と窓口と、公開・非公開を答える `gh` の振り
struct Lab {
    l: Launcher,
    dir: PathBuf,
    desk: String,
    env: Vec<(&'static str, &'static str)>,
}

impl Lab {
    /// `env` は、足すか替える環境変数
    fn new(env: &[(&'static str, &'static str)]) -> Lab {
        let mut all =
            vec![("GARENNE_CLOUD_POLL_MS", "200"), ("GARENNE_WAKE_GATHER_MS", "300"), ("GARENNE_WAKE_GAP_MS", "0")];
        all.extend(env);
        let l = Launcher::with_env(&all);
        let dir = std::fs::canonicalize(&l.core.dir).unwrap();
        let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
        Lab { l, dir, desk, env: all }
    }

    /// origin が GitHub の `o/<name>` のリポジトリ
    fn repo(&self, name: &str, seen: &str) -> String {
        let repo = self.dir.join(name);
        git_in(&self.dir, &["init", "--quiet", "-b", "main", repo.to_str().unwrap()]);
        git_in(&repo, &["remote", "add", "origin", &format!("https://github.com/o/{name}.git")]);
        self.seen(name, seen);
        repo.to_str().unwrap().into()
    }

    /// `gh` が答える、`o/<name>` の見え方
    fn seen(&self, name: &str, seen: &str) {
        std::fs::write(self.dir.join("gh-prs").join(name), format!("{seen}\n")).unwrap();
    }

    fn setting(&self, file: &str, text: &str) {
        let to = self.dir.join("config/garenne").join(file);
        std::fs::write(to.with_extension("new"), text).unwrap();
        std::fs::rename(to.with_extension("new"), to).unwrap();
    }

    /// 人が書く
    fn add(&self, repo: &str, args: &[&str]) -> String {
        ok(&self.l.cli(&[&["ticket", "add", "--cwd", repo], args].concat())).trim().to_string()
    }

    fn desk(&self, args: &[&str]) -> std::process::Output {
        self.l.cli_as(Some(&self.desk), &[&["ticket"], args].concat())
    }

    fn ticket(&self, id: &str) -> Value {
        serde_json::from_str(&ok(&self.l.cli(&["ticket", "show", id, "--json"]))).unwrap()
    }

    fn kind(&self, id: &str) -> Option<String> {
        self.ticket(id)["stay"]["kind"].as_str().map(String::from)
    }

    fn turn(&self, id: &str) -> bool {
        let c = &self.ticket(id)["cloud"];
        c.is_object() && c["ref"].is_null()
    }

    /// 書いて、クラウドに頼む番になるまで待つ
    fn add_turn(&self, repo: &str, title: &str) -> String {
        let id = self.add(repo, &[title, "--place", "anywhere", "--body", "秘密の本文"]);
        self.until("クラウドに頼む番にならない", || self.turn(&id));
        allow_without_conditions(&self.l, &id);
        id
    }

    /// 窓口を起こす知らせで、まだ読んでいないもの
    fn wakes(&self) -> Vec<String> {
        let all = unread(&self.l, &self.desk).into_iter().filter(|n| n["wake"] == true);
        all.map(|n| n["body"].as_str().unwrap().to_string()).collect()
    }

    /// `part` のある知らせが届くまで、届いたものを読んでいく。読んだもの全部を返す。本体は、窓口が前の知らせを読むまで次を足さないので、
    /// 遅い機械で別の知らせが先に届いても、読んでから次を待つ
    fn read_wake(&self, part: &str) -> String {
        let read = std::cell::RefCell::new(String::new());
        self.until(&format!("「{part}」の知らせが無い"), || {
            if !self.wakes().is_empty() {
                read.borrow_mut().push_str(&ok(&self.l.cli_as(Some(&self.desk), &["inbox"])));
            }
            read.borrow().contains(part)
        });
        read.into_inner()
    }

    fn until(&self, what: &str, f: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !f() {
            assert!(Instant::now() < deadline, "{what}: {:?}\n{}", self.wakes(), self.l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn restart(&mut self) {
        let env = self.env.clone();
        self.l.restart_with(&env);
    }
}

/// 指摘 14
#[test]
fn a_broken_setting_does_not_drop_the_notice_of_local_tickets() {
    let lab = Lab::new(&[("GARENNE_WAKE_GATHER_MS", "2000")]);
    let repo = lab.repo("pub", "PUBLIC");
    lab.add_turn(&repo, "Alpha");
    let here = lab.add(&repo, &["Beta", "--place", "mac"]);
    for file in ["tickets.toml", "cloud.toml"] {
        lab.setting(file, "[nai]\nx = 1\n");
    }
    // 先に、クラウドに頼む前の Alpha を知らせることもある
    lab.read_wake(&format!("渡せるチケットが 1 件ある({here})"));
}

/// 指摘 11
#[test]
fn the_cloud_settings_live_in_a_file_the_previous_core_does_not_read() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    lab.setting("cloud.toml", "max = 0\n");
    let a = lab.add(&repo, &["Alpha", "--place", "anywhere"]);
    lab.until("決めない", || lab.turn(&a) || lab.kind(&a).is_some());
    assert_eq!(lab.kind(&a).as_deref(), Some("full"));
    // 書かなくても、既定で動く
    std::fs::remove_file(lab.dir.join("config/garenne/cloud.toml")).unwrap();
    lab.until("既定で動かない", || lab.turn(&a));
}

/// 指摘 1:公開でなくなったものの本文を、前に確かめた結果で出さない
#[test]
fn the_prompt_is_refused_when_the_origin_is_no_longer_public() {
    let lab = Lab::new(&[]);
    lab.setting("cloud.toml", "max = 9\n");
    lab.repo("secret", "PRIVATE");
    let closed = lab.repo("closed", "PUBLIC");
    let moved = lab.repo("moved", "PUBLIC");
    let (a, b) = (lab.add_turn(&closed, "Alpha"), lab.add_turn(&moved, "Beta"));
    // 文を渡したものは取りやめないので、出るところは、別のもので見る
    let c = lab.add_turn(&closed, "Gamma");
    let text = ok(&lab.desk(&["cloud", &c]));
    assert!(text.contains("秘密の本文") && text.contains("o/closed"), "{text}");
    // 番になったあとで、非公開に変わった・origin を非公開のものに変えた
    lab.seen("closed", "PRIVATE");
    git_in(moved.as_ref(), &["remote", "set-url", "origin", "https://github.com/o/secret.git"]);
    for id in [&a, &b] {
        let o = lab.desk(&["cloud", id]);
        assert!(!String::from_utf8_lossy(&o.stdout).contains("秘密の本文"), "本文が出た: {o:?}");
        refused(o, "公開のものしか渡せない");
    }
    // 取りやめて、手元に渡せるようになる
    lab.until("取りやめない", || lab.kind(&a).as_deref() == Some("private") && !lab.turn(&b));
}

/// 指摘 1:頼んだと書くときも、その場で確かめる
#[test]
fn sent_is_refused_when_the_origin_is_no_longer_public() {
    let lab = Lab::new(&[]);
    lab.setting("cloud.toml", "max = 9\n");
    lab.repo("secret", "PRIVATE");
    let closed = lab.repo("closed", "PUBLIC");
    let moved = lab.repo("moved", "PUBLIC");
    let (a, b) = (lab.add_turn(&closed, "Alpha"), lab.add_turn(&moved, "Beta"));
    lab.seen("closed", "PRIVATE");
    git_in(moved.as_ref(), &["remote", "set-url", "origin", "https://github.com/o/secret.git"]);
    for id in [&a, &b] {
        refused(lab.desk(&["cloud", id, "--sent", "s1", "--branch", "o/x"]), "公開のものしか渡せない");
        assert!(lab.ticket(id)["cloud"]["ref"].is_null());
    }
}

/// 指摘 2
#[test]
fn nothing_goes_out_while_github_cannot_be_asked() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let (a, b) = (lab.add_turn(&repo, "Alpha"), lab.add_turn(&repo, "Beta"));
    std::fs::remove_file(lab.dir.join("gh-prs/pub")).unwrap();
    let o = lab.desk(&["cloud", &a]);
    assert!(!String::from_utf8_lossy(&o.stdout).contains("秘密の本文"), "本文が出た: {o:?}");
    refused(o, "確かめられない");
    refused(lab.desk(&["cloud", &b, "--sent", "s1", "--branch", "o/x"]), "ない");
    lab.until("取りやめない", || lab.kind(&a).as_deref() == Some("unverified"));
}

/// 指摘 3
#[test]
fn the_prompt_needs_the_human_word_when_the_table_says_ask() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    lab.setting("scope.toml", "[all]\nstart_todo = \"ask\"\n");
    let v: Value = serde_json::from_str(&ok(&lab.l.cli(&["scope", "--json"]))).unwrap();
    ok(&lab.l.cli(&["scope", "accept", v["pending"]["mark"].as_str().unwrap()]));
    let o = lab.desk(&["cloud", &a]);
    assert!(!String::from_utf8_lossy(&o.stdout).contains("秘密の本文"), "本文が出た: {o:?}");
    refused(o, "任せる範囲");
    let sent = ["cloud", &a, "--sent", "s1", "--branch", "o/x"];
    refused(lab.desk(&sent), "任せる範囲");
    // 人の言葉を添えれば取れる。人は、添えなくてよい
    assert!(ok(&lab.desk(&["cloud", &a, "--human", "クラウドでやって"])).contains("秘密の本文"));
    assert!(ok(&lab.l.cli(&["ticket", "cloud", &a, "--again"])).contains("秘密の本文"));
    ok(&lab.desk(&[&sent[..], &["--human", "クラウドでやって"]].concat()));
}

/// 指摘 4:裏の見直しを待たずに、その場で効く
#[test]
fn a_lowered_limit_stops_what_is_already_waiting_to_go() {
    let lab = Lab::new(&[("GARENNE_CLOUD_POLL_MS", "3600000")]);
    let repo = lab.repo("pub", "PUBLIC");
    let (a, b) = (lab.add_turn(&repo, "Alpha"), lab.add_turn(&repo, "Beta"));
    let sent = |id: &str| lab.desk(&["cloud", id, "--sent", "s1", "--branch", "o/x"]);
    lab.setting("cloud.toml", "max = 0\n");
    refused(lab.desk(&["cloud", &a]), "上限(0 件)");
    lab.setting("cloud.toml", "max = 0\n# また読む\n");
    refused(sent(&a), "ない");
    assert!(lab.ticket(&a)["cloud"]["ref"].is_null());
    // 頼めないものを、待たせたままにしない
    lab.until("取りやめない", || [&a, &b].iter().all(|t| lab.kind(t).as_deref() == Some("full")));
    // 1つにしたら、並びの頭のものだけ
    lab.setting("cloud.toml", "max = 2\n");
    ok(&lab.desk(&["edit", &a, "--priority", "high"]));
    lab.until("番に戻らない", || lab.turn(&a) && lab.turn(&b));
    lab.setting("cloud.toml", "max = 1\n");
    ok(&lab.desk(&["cloud", &a]));
    refused(lab.desk(&["cloud", &b]), "上限(1 件)");
}

/// 指摘 5
#[test]
fn what_was_taken_back_stays_here_after_it_is_cancelled_and_picked_again() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    ok(&lab.desk(&["cloud", &a, "--back", "--why", "手元で見たい"]));
    ok(&lab.l.cli(&["ticket", "cancel", &a]));
    ok(&lab.l.cli(&["ticket", "pick", &a]));
    lab.until("決めない", || lab.turn(&a) || lab.kind(&a).is_some());
    assert_eq!(lab.kind(&a).as_deref(), Some("returned"));
    ok(&lab.desk(&["edit", &a, "--place", "anywhere"]));
    lab.until("付け直しても、番にならない", || lab.turn(&a));
}

/// 指摘 7
#[test]
fn the_desk_hears_when_the_core_gives_a_ticket_back() {
    let mut lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    // 先に、手元に渡せるものとして知らせてある
    let a = lab.add(&repo, &["Alpha"]);
    lab.read_wake("渡せるチケットが");
    ok(&lab.l.cli(&["ticket", "edit", &a, "--place", "anywhere"]));
    lab.read_wake("ticket cloud");
    // 裏の見直しが、非公開になったのを見る(立て直すと、覚えている答えが無くなる)
    lab.l.crash();
    lab.seen("pub", "PRIVATE");
    lab.restart();
    lab.until("取りやめない", || lab.kind(&a).as_deref() == Some("private"));
    let got = lab.read_wake("渡せるチケットが");
    assert!(got.contains(&a) && got.contains("取りやめ"), "{got}");
}

/// 指摘 8
#[test]
fn a_late_ticket_is_told_again_only_once() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    lab.setting("cloud.toml", "remind_minutes = 0\n");
    let a = lab.add_turn(&repo, "Alpha");
    let first = lab.read_wake("過ぎている");
    assert!(first.contains(&a), "{first}");
    let b = lab.add_turn(&repo, "Beta");
    let second = lab.read_wake("ticket cloud");
    assert!(second.contains(&b) && !second.contains(&a), "また {a} を知らせた: {second}");
}

/// 指摘 9:知らせを書いてから、知らせたと記録するまでに、本体が落ちた
#[test]
fn a_crash_after_telling_the_desk_does_not_tell_it_twice() {
    let mut lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    // GitHub の答えが遅いと、先に「渡せるチケット」の知らせが届く。クラウドの知らせまで読んでから落とす
    assert!(lab.read_wake("ticket cloud").contains(&a));
    let log = lab.dir.join("data/tickets.jsonl");
    // 知らせたと記録するのは、置いたあと
    let turn = format!("\"cloud\":[[\"{a}\"");
    lab.until("知らせたと記録しない", || std::fs::read_to_string(&log).unwrap().contains(&turn));
    lab.l.crash();
    let text = std::fs::read_to_string(&log).unwrap();
    let left: String = text.lines().filter(|l| !l.contains("\"t\":\"woke\"")).map(|l| format!("{l}\n")).collect();
    assert_ne!(left, text);
    std::fs::write(&log, left).unwrap();
    lab.restart();
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(lab.wakes(), Vec::<String>::new());
    // 次の新しいものは、知らせる
    let b = lab.add_turn(&repo, "Beta");
    assert!(lab.read_wake("ticket cloud").contains(&b));
}

/// 指摘 12:前の版の本体は、`--place` を読み飛ばして成功を返す
#[test]
fn an_older_core_that_drops_where_it_can_be_done_is_told() {
    let mut l = Launcher::new();
    l.crash();
    let sock = l.core.sock();
    let _ = std::fs::remove_file(&sock);
    let old = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    std::thread::spawn(move || {
        use std::io::{BufRead, Write};
        for s in old.incoming() {
            let mut s = s.unwrap();
            let _ = std::io::BufReader::new(s.try_clone().unwrap()).read_line(&mut String::new());
            let t = r#"{"ok":true,"tickets":[{"id":"tk-a","title":"x","repo":"/r","state":"todo"}]}"#;
            let _ = s.write_all(format!("{t}\n").as_bytes());
        }
    });
    let told = |args: &[&str]| {
        let o = l.cli(&[&["ticket", "edit", "tk-a"], args].concat());
        ok(&o);
        String::from_utf8_lossy(&o.stderr).contains("どこでできるかを記録していない")
    };
    assert!(told(&["--place", "anywhere"]));
    assert!(told(&["--place", "undecided"]), "undecided を読み飛ばされたのに、言わない");
    assert!(!told(&["--title", "y"]));
}

/// 指摘 15
#[test]
fn a_finished_ticket_is_told_to_be_finished_before_anything_about_the_cloud() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    ok(&lab.desk(&["cloud", &a, "--sent", "s1", "--branch", "o/x"]));
    ok(&lab.l.cli(&["ticket", "done", &a]));
    for args in [
        &["start", &a, "--why", "x"][..],
        &["give", &a, "--to", "t-none", "--why", "x"],
        &["cloud", &a],
        &["cloud", &a, "--sent", "s2", "--branch", "o/x"],
        &["cloud", &a, "--back", "--why", "x"],
    ] {
        let o = lab.desk(args);
        assert!(!String::from_utf8_lossy(&o.stderr).contains("--back"), "通らない案内が出た: {o:?}");
        refused(o, "もう済み");
    }
}

impl Lab {
    /// 頼む文も、頼んだと書くことも、`why` と言って断る
    fn not_sent(&self, id: &str, why: &str) {
        let o = self.desk(&["cloud", id]);
        assert!(!String::from_utf8_lossy(&o.stdout).contains("秘密の本文"), "本文が出た: {o:?}");
        refused(o, why);
        assert!(!self.desk(&["cloud", id, "--sent", "s9", "--branch", "o/x"]).status.success());
        assert!(self.ticket(id)["cloud"]["ref"].is_null());
    }

    /// 番になったものを、公開でなくして、本体に取りやめさせる
    fn withdraw(&self, id: &str) {
        self.seen("pub", "PRIVATE");
        assert!(!self.desk(&["cloud", id]).status.success());
        self.until("取りやめない", || self.kind(id).as_deref() == Some("private"));
    }
}

/// 2回目の指摘 1:非公開のリポジトリの仕事を、同じ場所に置いた公開のものの仕事として出さない
#[test]
fn a_ticket_is_not_sent_for_another_repository_at_the_same_path() {
    let mut lab = Lab::new(&[]);
    let at = lab.repo("secret", "PRIVATE");
    let a = lab.add(&at, &["Alpha", "--place", "anywhere", "--body", "秘密の本文"]);
    lab.until("決めない", || lab.kind(&a).as_deref() == Some("private"));
    let one = lab.repo("one", "PUBLIC");
    let b = lab.add_turn(&one, "Beta");
    // どちらの場所にも、別の公開のリポジトリを置く(立て直すと、覚えている答えが無くなる)
    lab.seen("other", "PUBLIC");
    lab.l.crash();
    for dir in [&at, &one] {
        git_in(dir.as_ref(), &["remote", "set-url", "origin", "https://github.com/o/other.git"]);
    }
    lab.restart();
    lab.until("決め直さない", || {
        lab.kind(&a).as_deref() != Some("private") && lab.kind(&b).is_some() || lab.turn(&a)
    });
    for id in [&a, &b] {
        lab.not_sent(id, "でなく o/other");
    }
    // 付け直せば、いまのリポジトリの仕事になる
    ok(&lab.desk(&["edit", &a, "--place", "anywhere"]));
    lab.until("番にならない", || lab.turn(&a));
    allow_without_conditions(&lab.l, &a);
    assert!(ok(&lab.desk(&["cloud", &a])).contains("リポジトリ o/other で"));
}

/// 2回目の指摘 2
#[test]
fn a_rewritten_remote_that_is_not_github_is_not_sent() {
    let lab = Lab::new(&[]);
    let (before, after) = (lab.repo("before", "PUBLIC"), lab.repo("after", "PUBLIC"));
    let rewrite = |repo: &str| {
        git_in(repo.as_ref(), &["config", "url./srv/inside/.insteadOf", "https://github.com/"]);
    };
    rewrite(&before);
    let a = lab.add(&before, &["Alpha", "--place", "anywhere", "--body", "秘密の本文"]);
    let b = lab.add_turn(&after, "Beta");
    rewrite(&after);
    for id in [&a, &b] {
        lab.not_sent(id, "github.com のリポジトリでない");
    }
}

/// 2回目の指摘 3
#[test]
fn a_sent_ticket_gives_no_second_request() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    ok(&lab.desk(&["cloud", &a, "--sent", "s1", "--branch", "o/x"]));
    let o = lab.desk(&["cloud", &a]);
    assert!(!String::from_utf8_lossy(&o.stdout).contains("秘密の本文"), "2つ目の文が出た: {o:?}");
    refused(o, "依頼済み(セッション s1");
    // 手元に戻して付け直せば、また頼める
    ok(&lab.desk(&["cloud", &a, "--back", "--why", "やり直す"]));
    ok(&lab.desk(&["edit", &a, "--place", "anywhere"]));
    lab.until("番にならない", || lab.turn(&a));
    ok(&lab.desk(&["cloud", &a]));
}

/// 2回目の指摘 3:同じ番号なら、ブランチの書き間違いを直せる
#[test]
fn a_second_session_does_not_replace_the_first() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    let sent = |session: &str, branch: &str| lab.desk(&["cloud", &a, "--sent", session, "--branch", branch]);
    ok(&sent("s1", "o/x"));
    let o = sent("s2", "o/y");
    assert_eq!(lab.ticket(&a)["cloud"]["ref"], "s1", "前のセッションを上書きした: {o:?}");
    refused(o, "依頼済み(セッション s1");
    ok(&sent("s1", "o/z"));
    assert_eq!(lab.ticket(&a)["cloud"]["branch"], "o/z");
}

/// 2回目の指摘 5:取りやめてから知らせるまでに、本体が落ちた
#[test]
fn a_withdrawal_is_told_after_a_restart() {
    let mut lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    lab.read_wake("ticket cloud");
    // 取りやめてから落とすまでに知らせないように、まとめる長さを、終わらないほど長くしておく
    lab.l.crash();
    let quick = lab.env.clone();
    lab.env.push(("GARENNE_WAKE_GATHER_MS", "3600000"));
    lab.restart();
    lab.withdraw(&a);
    lab.l.crash();
    lab.env = quick;
    let told = std::fs::read_to_string(lab.dir.join("data/inbox").join(format!("{}.jsonl", lab.desk))).unwrap();
    assert!(!told.contains("取りやめ"), "落ちる前に知らせてしまった: {told}");
    lab.restart();
    let got = lab.read_wake("渡せるチケットが");
    assert!(got.contains(&a) && got.contains("取りやめ"), "{got}");
    // 知らせたことも残る
    lab.l.crash();
    lab.restart();
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(lab.wakes(), Vec::<String>::new());
}

/// 2回目の指摘 5
#[test]
fn a_withdrawal_is_told_when_the_last_notice_is_unread() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    lab.until("知らせない", || !lab.wakes().is_empty());
    lab.withdraw(&a);
    std::thread::sleep(Duration::from_millis(1500));
    // 前の知らせを読むまでは、足さない
    assert_eq!(lab.wakes().len(), 1);
    ok(&lab.l.cli_as(Some(&lab.desk), &["inbox"]));
    let got = lab.read_wake("渡せるチケットが");
    assert!(got.contains(&a) && got.contains("取りやめ"), "{got}");
}

/// 3回目の指摘 1:改名したあとに、同じ名前で別のリポジトリが作られた
#[test]
fn a_repository_recreated_under_the_same_name_is_not_the_same() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let id = |n: &str| std::fs::write(lab.dir.join("gh-prs/pub.id"), format!("{n}\n")).unwrap();
    id("101");
    let a = lab.add_turn(&repo, "Alpha");
    id("202");
    lab.not_sent(&a, "番号 202");
    // 付け直せば、いまのリポジトリの仕事になる
    ok(&lab.desk(&["edit", &a, "--place", "anywhere"]));
    lab.until("番にならない", || lab.turn(&a));
    ok(&lab.desk(&["cloud", &a]));
    // 名前が変わっても、番号が同じなら、同じリポジトリ
    let b = lab.add_turn(&repo, "Beta");
    std::fs::write(lab.dir.join("gh-prs/renamed.id"), "202\n").unwrap();
    lab.seen("renamed", "PUBLIC");
    git_in(repo.as_ref(), &["remote", "set-url", "origin", "https://github.com/o/renamed.git"]);
    assert!(ok(&lab.desk(&["cloud", &b])).contains("リポジトリ o/renamed で"));
}

/// 3回目の指摘 1:本体が、別のリポジトリを指す GIT_DIR を引き継いでいる
#[test]
fn an_inherited_git_dir_does_not_change_the_repository() {
    let mut lab = Lab::new(&[]);
    let (secret, open) = (lab.repo("secret", "PRIVATE"), lab.repo("open", "PUBLIC"));
    lab.l.crash();
    lab.env.push(("GIT_DIR", format!("{open}/.git").leak()));
    lab.restart();
    let a = lab.add(&secret, &["Alpha", "--place", "anywhere", "--body", "秘密の本文"]);
    lab.until("決めない", || lab.turn(&a) || lab.kind(&a).is_some());
    let t = lab.ticket(&a);
    assert_eq!((t["repo"].as_str(), t["stay"]["kind"].as_str()), (Some(secret.as_str()), Some("private")), "{t}");
}

/// 3回目の指摘 2:文を渡したあとは、当てはまらなくなっても、本体が落ちても、書くか戻すまで、手元に渡せるものにしない
#[test]
fn a_ticket_whose_request_was_handed_out_is_not_given_locally() {
    let mut lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    ok(&lab.desk(&["cloud", &a]));
    lab.setting("cloud.toml", "max = 0\n");
    lab.seen("pub", "PRIVATE");
    ok(&lab.desk(&["edit", &a, "--place", "mac"]));
    let ready = |lab: &Lab| {
        let v: Value = serde_json::from_str(&ok(&lab.l.cli(&["ticket", "leads", "--json"]))).unwrap();
        v["ready"].as_array().unwrap().iter().any(|t| t["id"] == a.as_str())
    };
    assert!(!ready(&lab), "文を渡したものを、手元に渡せるものにした");
    // 立て直すと、覚えている答えが無くなり、公開かを聞き直す
    lab.l.crash();
    lab.restart();
    let b = lab.add(&repo, &["Beta", "--place", "anywhere"]);
    lab.until("決めない", || lab.kind(&b).is_some());
    assert!(!ready(&lab), "見直しのあとで、手元に渡せるものにした");
    refused(lab.desk(&["start", &a, "--why", "x"]), "頼む文を渡した");
    // 候補に戻して選び直しても、同じ
    ok(&lab.l.cli(&["ticket", "unpick", &a]));
    ok(&lab.l.cli(&["ticket", "pick", &a]));
    assert!(!ready(&lab), "選び直したら、手元に渡せるものになった");
    let o = lab.desk(&["cloud", &a, "--back", "--why", "立てなかった"]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("頼む文は、もう渡してある"), "二重になりうると言わない: {o:?}");
    assert!(ready(&lab));
}

/// 3回目の指摘 2:もう立っているセッションの番号は、公開かを確かめられなくても残す
#[test]
fn a_failed_check_does_not_lose_the_session() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    ok(&lab.desk(&["cloud", &a]));
    std::fs::remove_file(lab.dir.join("gh-prs/pub")).unwrap();
    let o = lab.desk(&["cloud", &a, "--sent", "s1", "--branch", "o/x"]);
    let c = lab.ticket(&a)["cloud"].clone();
    assert_eq!((c["ref"].as_str(), c["branch"].as_str()), (Some("s1"), Some("o/x")), "番号を失った: {o:?}");
    ok(&o);
}

/// 3回目の指摘 2:文を渡してから書くまでに本体が落ちても、黙って2つ目の文を出さない
#[test]
fn a_second_request_needs_again() {
    let mut lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    ok(&lab.desk(&["cloud", &a]));
    lab.l.crash();
    lab.restart();
    let o = lab.desk(&["cloud", &a]);
    assert!(!String::from_utf8_lossy(&o.stdout).contains("秘密の本文"), "2つ目の文が出た: {o:?}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("前に渡した"), "{o:?}");
    refused(o, "--again");
    assert!(ok(&lab.desk(&["cloud", &a, "--again"])).contains("秘密の本文"));
}

/// 3回目の指摘 3:取りやめを頼む直前に、別の者が `--sent` を書いた
#[test]
fn back_names_the_session_the_core_let_go() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    // CLI と本体のあいだに入り、取りやめの頼みを通す直前に、番号を書く
    let between = lab.dir.join("between.sock");
    let (listener, real) = (UnixListener::bind(&between).unwrap(), lab.l.core.sock());
    // 本体に渡したのと同じ書き方の場所(macOS の /tmp はリンクなので、本当の場所にすると、別の置き場とみなされる)
    let (dir, desk, id) = (lab.l.core.dir.clone(), lab.desk.clone(), a.clone());
    std::thread::spawn(move || {
        for c in listener.incoming() {
            let mut c = c.unwrap();
            let mut line = String::new();
            // つながるかを見るだけのものは、何も送らない
            if BufReader::new(c.try_clone().unwrap()).read_line(&mut line).unwrap() == 0 {
                continue;
            }
            if line.contains("cloud_back") {
                let sent = ["ticket", "cloud", &id, "--sent", "s-late", "--branch", "o/x"];
                ok(&cli_at(&dir, Some(&desk), &sent, None));
            }
            let mut core = UnixStream::connect(&real).unwrap();
            core.write_all(line.as_bytes()).unwrap();
            let mut answer = String::new();
            BufReader::new(core).read_line(&mut answer).unwrap();
            c.write_all(answer.as_bytes()).unwrap();
        }
    });
    let args = ["ticket", "cloud", &a, "--back", "--why", "手元で見たい"];
    let o = lab.l.cli_at(&lab.dir, None, &args, &[("GARENNE_CORE_SOCK", between.to_str().unwrap())]);
    ok(&o);
    assert!(lab.ticket(&a)["cloud"].is_null());
    assert!(String::from_utf8_lossy(&o.stderr).contains("s-late"), "止める番号を言わない: {o:?}");
}

/// 3回目の指摘 4:取りやめを知らせた行を、main の版(この PR の前)が読める
#[test]
fn the_older_core_still_reads_what_was_told() {
    /// 前の版の `woke` の行(知らない欄は読み飛ばし、知らないきっかけは読めない)
    #[derive(serde::Deserialize, Debug)]
    #[allow(dead_code)]
    struct Told {
        v: u32,
        at_ms: u64,
        to: String,
        causes: Vec<Cause>,
        tickets: Vec<(String, usize)>,
    }
    #[derive(serde::Deserialize, Debug)]
    #[serde(rename_all = "snake_case")]
    enum Cause {
        Written,
        Picked,
        Edited,
        Unblocked,
        Freed,
        Room,
    }
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let a = lab.add_turn(&repo, "Alpha");
    lab.read_wake("ticket cloud");
    lab.withdraw(&a);
    assert!(lab.read_wake("渡せるチケットが").contains("取りやめ"));
    let log = lab.dir.join("data/tickets.jsonl");
    let told = || {
        let text = std::fs::read_to_string(&log).unwrap();
        text.lines().filter(|l| l.contains("\"t\":\"woke\"")).map(String::from).collect::<Vec<_>>()
    };
    // 知らせのあとに、記録する
    lab.until("知らせたと記録しない", || told().len() >= 2);
    for line in told() {
        let read = serde_json::from_str::<Told>(&line);
        assert!(read.is_ok(), "前の版が読めない: {}: {line}", read.unwrap_err());
    }
}

#[test]
fn cloud_is_refused_without_conditions() {
    let lab = Lab::new(&[]);
    let repo = lab.repo("pub", "PUBLIC");
    let id = lab.add(&repo, &["調査", "--place", "anywhere"]);
    lab.until("クラウドに未依頼になる", || lab.turn(&id));
    refused(lab.desk(&["cloud", &id]), "完了条件");
    refused(lab.desk(&["cloud", &id, "--sent", "s1", "--branch", "o/x"]), "完了条件");
    assert!(lab.turn(&id));
}

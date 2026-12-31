//! 会話が圧縮されたか、続きから始まったセッションに、いまの役・仕事・決まりを足し直す

use crate::harness::*;
use std::io::Write;
use std::process::{Command, Stdio};

/// SessionStart の hook を流す。返すのは、文脈に入る標準出力
fn hook(l: &Launcher, mut c: Command, me: Option<&str>, input: &str) -> String {
    c.env("GARENNE_BIN", env!("CARGO_BIN_EXE_garenne"))
        .env("GARENNE_CORE_SOCK", l.core.sock())
        .env("GARENNE_DATA_DIR", l.core.data())
        .envs(me.map(|m| ("GARENNE_SESSION_ID", m)));
    let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let _ = c.stdin.take().unwrap().write_all(input.as_bytes());
    ok(&c.wait_with_output().unwrap())
}

/// Claude Code の plugin に書いたとおりに流す
fn claude(l: &Launcher, me: Option<&str>, source: &str) -> String {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/garenne-claude/hooks/hooks.json");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let h = &v["hooks"]["SessionStart"][0];
    assert_eq!(h["matcher"], "compact|resume");
    let mut c = clean("sh");
    c.args(["-c", h["hooks"][0]["command"].as_str().unwrap()]);
    hook(l, c, me, &format!(r#"{{"source":"{source}"}}"#))
}

#[test]
fn a_cut_conversation_is_told_its_role_and_work_again() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let k = ok(&l.cli(&["ticket", "add", "一覧を速くする", "--cwd", repo])).trim().to_string();
    let task = ok(&l.cli_as(Some(&desk), &["ticket", "start", &k, "--why", "x"])).trim().to_string();
    let lead = task_json(&l, &task)["lead"].as_str().unwrap().to_string();
    let q = ok(&l.cli_as(Some(&lead), &["ask", "色は", "--option", "赤", "赤になる", "--option", "青", "青になる"]))
        .trim()
        .to_string();
    ok(&l.cli_as(Some(&lead), &["task", "pr", "plan", "測る", "--last"]));

    let s = claude(&l, Some(&lead), "compact");
    for want in [
        "会話が圧縮された",
        "役:タスクリード",
        &format!("メインエージェント:{desk}"),
        &task,
        "「一覧を速くする」",
        &k,
        &q,
        "「測る」",
        "garenne ask",
        "garenne notify --up",
        "garenne scope",
    ] {
        assert!(s.contains(want), "{want}: {s}");
    }
    // 始めの頼みの文も、同じ表の決まりから作る
    let first = l.out_of("claude", &lead).join("\n");
    assert!(first.contains("garenne ask permit") && first.contains("garenne queue run --"), "{first}");
    // 窓口には、窓口の決まり
    let s = claude(&l, Some(&desk), "resume");
    assert!(
        s.contains("続きから始めた") && s.contains("役:メインエージェント") && s.contains("garenne ask permit"),
        "{s}"
    );
    assert!(!s.contains(&k), "{s}");
    assert!(l.out_of("claude", &desk).join("\n").contains("1通だけで決められる"));

    // 人が立てただけで、役もタスクも無いものには、窓口への報告を求めない
    let person = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    assert_eq!(claude(&l, Some(&person), "compact"), "");
    // 新しい会話・人が消した会話・garenne の外では、何も足さない
    for (me, source) in
        [(Some(&lead[..]), "startup"), (Some(&lead), "clear"), (None, "compact"), (Some("claude-zzzzzz"), "compact")]
    {
        assert_eq!(claude(&l, me, source), "", "{me:?} {source}");
    }
    let codex = |source: &str| {
        let mut c = garenne();
        c.args(["codex", "session-start"]);
        hook(&l, c, Some(&lead), &format!(r#"{{"session_id":"t-1","source":"{source}"}}"#))
    };
    // 立てたときは、決まりは足さず、場面ごとの手順の一覧だけを渡す
    let first = codex("startup");
    assert!(codex("compact").contains("役:タスクリード"));
    assert!(!first.contains("役:") && first.contains("ask-human-to-choose"), "{first}");

    let log = std::fs::read_to_string(l.core.data().join("reminders.jsonl")).unwrap();
    let by = |id: &str| log.lines().filter(|l| l.contains(id)).count();
    assert_eq!((by(&lead), by(&desk), log.lines().count()), (2, 1, 3), "{log}");
}

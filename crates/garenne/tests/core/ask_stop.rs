//! 窓口が、決まった形を通さずに人に許しを聞いたら、書き終えたところで止める

use crate::harness::*;
use std::io::Write;
use std::process::{Output, Stdio};

/// Stop の hook を、hooks.json に書いたとおりに流す
fn stop(l: &Launcher, me: Option<&str>, input: &str, envs: &[(&str, &str)]) -> Output {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/garenne-claude/hooks/hooks.json");
    let hooks: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root).unwrap()).unwrap();
    let cmd = hooks["hooks"]["Stop"][0]["hooks"][0]["command"].as_str().unwrap();
    let mut c = clean("sh");
    c.args(["-c", cmd])
        .env("GARENNE_BIN", env!("CARGO_BIN_EXE_garenne"))
        .env("GARENNE_CORE_SOCK", l.core.sock())
        .env("GARENNE_DATA_DIR", l.core.data())
        .envs(me.map(|m| ("GARENNE_SESSION_ID", m)))
        .envs(envs.iter().copied());
    let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    // 読まずに終わることもある(garenne のセッションでないとき)
    let _ = c.stdin.take().unwrap().write_all(input.as_bytes());
    let o = c.wait_with_output().unwrap();
    assert!(o.status.success(), "{o:?}");
    o
}

fn said(text: &str, again: bool) -> String {
    serde_json::json!({ "last_assistant_message": text, "stop_hook_active": again }).to_string()
}

fn kept(l: &Launcher) -> Vec<String> {
    let text = std::fs::read_to_string(l.core.data().join("ask-stops.jsonl")).unwrap_or_default();
    let did = |l: &str| serde_json::from_str::<serde_json::Value>(l).unwrap()["did"].as_str().unwrap().to_string();
    text.lines().map(did).collect()
}

#[test]
fn only_the_desk_is_made_to_ask_in_the_fixed_form() {
    let l = Launcher::new();
    let start = |role: &str| ok(&l.cli(&["start", "claude", "--role", role, "hi"])).trim().to_string();
    let (desk, other) = (start("desk"), start("implement"));
    let bare = "ブランチを消してもよいですか?";
    let run = |me: &str, text: &str, again: bool| {
        String::from_utf8(stop(&l, Some(me), &said(text, again), &[]).stdout).unwrap()
    };

    // 窓口でなければ、何も起きず、何も残らない
    assert_eq!(run(&other, bare, false), "");
    assert_eq!(stop(&l, None, &said(bare, false), &[]).stdout, b"");
    assert!(kept(&l).is_empty());

    let out: serde_json::Value = serde_json::from_str(&run(&desk, bare, false)).unwrap();
    assert_eq!(out["decision"], "block", "{out}");
    assert!(out["reason"].as_str().unwrap().contains("garenne ask permit"), "{out}");
    // 書き直させるのは1度だけ
    assert_eq!(run(&desk, bare, true), "");

    // コマンドの出した文を、そのまま貼れば通る。短くすると止まり、出し直し方を言う
    let args = [
        "--target",
        "古いブランチ",
        "--question",
        "古いブランチを消していいですか?",
        "--reason",
        "消すこと",
        "--if-yes",
        "消す",
        "--if-no",
        "残す",
    ];
    let rest = ["--silence", "wait", "--change", "ブランチが減る", "--harm", "無い", "--problem", "一覧が長い"];
    let text = ok(&l.cli_as(Some(&desk), &[&["ask", "permit"], &args[..], &rest].concat()));
    assert_eq!(run(&desk, &format!("1つ、お願いがあります。\n\n{text}\n急ぎません。"), true), "");
    assert_eq!(run(&desk, &text, false), "");
    let out = run(&desk, text.lines().next().unwrap(), false);
    assert!(out.contains("block") && out.contains("--show"), "{out}");
    assert_eq!(run(&desk, &text, true), "");
    // 答えたあとは、もう開いていない
    let asks: Vec<serde_json::Value> = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
    ok(&l.cli(&["answer", asks[0]["id"].as_str().unwrap(), "no", "--human", "だめ"]));
    assert!(run(&desk, &text, false).contains("block"));
    assert_eq!(run(&desk, "済みました。", false), "");
    // ほかの Stop の hook が続けさせた返事でも、まだ書き直させていなければ止める
    assert!(run(&desk, bare, true).contains("block"));
    assert_eq!(run(&desk, bare, true), "");

    // 入力が読めない・本体に聞けないときは、通す
    assert_eq!(stop(&l, Some(&desk), "{", &[]).stdout, b"");
    let nowhere = l.core.dir.join("none.sock");
    let o = stop(&l, Some(&desk), &said(bare, false), &[("GARENNE_CORE_SOCK", nowhere.to_str().unwrap())]);
    assert_eq!(o.stdout, b"");
    let want = [
        "stopped", "let_go", "fine", "fine", "stopped", "fixed", "stopped", "plain", "stopped", "let_go", "unseen",
        "no_core",
    ];
    assert_eq!(kept(&l), want);
    let stats = ok(&l.cli(&["stats"]));
    assert!(stats.contains("止めた 4(0)"), "{stats}");

    // 前の版の garenne(この頼みを知らない)を指していても、返事を止めない
    let old = l.core.dir.join("old-garenne");
    std::fs::write(&old, "#!/bin/sh\necho 'unrecognized subcommand' >&2\nexit 2\n").unwrap();
    std::fs::set_permissions(&old, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(stop(&l, Some(&desk), &said(bare, false), &[("GARENNE_BIN", old.to_str().unwrap())]).stdout, b"");
}

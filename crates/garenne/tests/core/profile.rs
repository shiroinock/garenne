//! プロファイル:重さの段階からエージェントとモデルを引く

use crate::harness::*;

const PROFILES: &str = r#"default = "both"
[profile.both]
light    = { agent = "claude", model = "haiku" }
standard = { agent = "claude", model = "sonnet", effort = "medium" }
heavy    = { agent = "claude", model = "opus" }
[profile.both.implement]
light    = { agent = "codex", model = "gpt-x", effort = "low" }
[profile.solo]
light    = { agent = "claude", model = "one" }
standard = { agent = "claude", model = "one" }
heavy    = { agent = "claude", model = "one" }
"#;

fn write(l: &Launcher, text: &str) {
    let dir = l.core.dir.join("config/garenne");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("profiles.toml"), text).unwrap();
}

fn err(l: &Launcher, args: &[&str]) -> String {
    let o = l.cli(args);
    assert!(!o.status.success(), "{o:?}");
    String::from_utf8(o.stderr).unwrap()
}

/// 引数の並びに `want` が続けて出てくるか
fn has(args: &[String], want: &[&str]) -> bool {
    args.windows(want.len()).any(|w| w == want)
}

#[test]
fn a_tier_picks_the_agent_and_model() {
    let l = Launcher::new();
    // プロファイルが無ければ、--tier だけを断る。名前で立てるのは今までどおり
    assert!(err(&l, &["start", "--tier", "light"]).contains("プロファイルが無い"));
    assert!(ok(&l.cli(&["profile", "check"])).starts_with("無い"));
    assert!(err(&l, &["start"]).contains("--tier"));
    assert!(err(&l, &["start", "gemini"]).contains("知らないエージェント"));
    write(&l, PROFILES);
    // 役の上書きに当たる
    let id = ok(&l.cli(&["start", "--tier", "light", "--role", "implement", "直して", "ください"])).trim().to_string();
    let out = l.out_of("codex", &id);
    assert!(has(&out, &["-m", "gpt-x", "-c", "model_reasoning_effort=\"low\"", "--", "直して ください"]), "{out:?}");
    // 上書きの無い役は基本に、--profile は別のプロファイルに当たる
    let id = ok(&l.cli(&["start", "--tier", "standard", "--role", "none"])).trim().to_string();
    let out = l.out_of("claude", &id);
    assert!(has(&out, &["--model", "sonnet", "--effort", "medium"]), "{out:?}");
    let id = ok(&l.cli(&["start", "--tier", "heavy", "--profile", "solo", "--role", "none"])).trim().to_string();
    let out = l.out_of("claude", &id);
    assert!(has(&out, &["--model", "one"]) && !out.contains(&"--effort".to_string()), "{out:?}");

    // `--` のあとは、エージェントの名前と同じ語でもプロンプト
    let id = ok(&l.cli(&["start", "--tier", "heavy", "--role", "none", "--", "codex", "の設定"])).trim().to_string();
    assert!(has(&l.out_of("claude", &id), &["--", "codex の設定"]));

    // 取り違えそうな組み合わせは断る
    assert!(err(&l, &["start", "claude", "--tier", "light"]).contains("書かない"));
    assert!(err(&l, &["start", "--tier", "light", "--model", "x"]).contains("--model"));
    assert!(err(&l, &["start", "claude", "--profile", "solo"]).contains("--tier"));
    assert!(err(&l, &["start", "--tier", "light", "--profile", "nai"]).contains("both・solo"));
    // 壊れたプロファイルでは立てない。名前で立てるのは構わない
    write(&l, &PROFILES.replace("agent = \"codex\"", "agent = \"gemini\""));
    for args in [&["start", "--tier", "heavy"][..], &["profile", "check"], &["profile", "show"]] {
        assert!(err(&l, args).contains("profile.both.implement.light.agent"), "{args:?}");
    }
    assert_eq!(l.sessions().len(), 4);
    ok(&l.cli(&["start", "claude", "--role", "none"]));
}

#[test]
fn profile_show_prints_what_each_tier_gets() {
    let l = Launcher::new();
    write(&l, PROFILES);
    let show = |args: &[&str]| ok(&l.cli(&[&["profile", "show"], args].concat()));
    let all = show(&[]);
    assert!(all.starts_with("プロファイル both(既定)\nlight\tclaude(モデル haiku)\n"), "{all}");
    assert!(all.contains("役 implement の light\tcodex(モデル gpt-x、effort low)\n"), "{all}");
    assert!(all.contains("ほかのプロファイル: solo"), "{all}");
    let one = show(&["--role", "implement"]);
    assert!(one.contains("\nlight\tcodex(") && one.contains("\nheavy\tclaude(モデル opus)"), "{one}");
    assert!(show(&["--profile", "solo"]).starts_with("プロファイル solo\n"));
    let o = l.cli(&["profile", "check"]);
    assert!(ok(&o).contains("both・solo、既定は both") && o.stderr.is_empty());
    // 候補が並んでいれば、全部出す。立てるのは先頭で、対話のレビューだけは候補の中の Claude Code
    let light = "light    = { agent = \"claude\", model = \"haiku\" }";
    let list = "light = [{ agent = \"codex\", model = \"gpt-y\" }, { agent = \"claude\", model = \"haiku\" }]";
    write(&l, &PROFILES.replace(light, list));
    assert!(show(&[]).contains("\nlight\tcodex(モデル gpt-y)、ほかの候補 claude(モデル haiku)\n"));
    // レビューの役で見たら、立つもの(Claude Code)を頭に出す
    assert!(show(&["--role", "review"]).contains("\nlight\tclaude(モデル haiku)、ほかの候補 codex(モデル gpt-y)\n"));
    assert!(l.cli(&["profile", "check"]).stderr.is_empty());
    let id = ok(&l.cli(&["start", "--tier", "light", "--role", "none"])).trim().to_string();
    assert!(has(&l.out_of("codex", &id), &["-m", "gpt-y"]));
    let id = ok(&l.cli(&["start", "--tier", "light", "--role", "review"])).trim().to_string();
    assert!(has(&l.out_of("claude", &id), &["--model", "haiku"]));
    // レビューの役に Codex が当たるものは、立てられないことを知らせる
    write(&l, &PROFILES.replace("both.implement", "both.review"));
    for args in [["profile", "check"], ["profile", "show"]] {
        let o = l.cli(&args);
        ok(&o);
        assert!(String::from_utf8_lossy(&o.stderr).contains("both の light は、--role review では立てられない"));
    }
}

#[test]
fn a_wrong_start_does_not_launch_the_core() {
    let mut l = Launcher::new();
    l.crash();
    std::fs::remove_file(l.core.sock()).unwrap();
    assert!(err(&l, &["start", "claud"]).contains("知らないエージェント"));
    assert!(err(&l, &["start", "--tier", "light"]).contains("プロファイルが無い"));
    assert!(!l.core.sock().exists());
}

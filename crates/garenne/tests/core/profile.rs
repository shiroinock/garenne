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

/// モデルを指さずに始めるときのもの。Codex は、系列の名前で書く
const STARTS: &str = r#"
[profile.both.start]
desk = { agent = "claude", model = "fable" }
lead = [{ agent = "claude", model = "opus", effort = "high" }, { agent = "codex", model = "sol" }]
"#;

const CACHE: &str =
    r#"{"models": [{"slug": "gpt-6.9-sol", "visibility": "list"}, {"slug": "gpt-6.10-sol", "visibility": "list"}]}"#;

/// Codex の設定の場所を決めて立てる
fn with_codex_home(name: &str) -> (Launcher, std::path::PathBuf) {
    let home = std::env::temp_dir().join(format!("garenne-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let l = Launcher::with_env(&[("CODEX_HOME", home.to_str().unwrap())]);
    (l, home)
}

/// タスクを始め、タスクリードの ID と、立てたときの引数を返す
fn new_lead(l: &Launcher, repo: &str, agent: &str, args: &[&str], env: &[(&str, &str)]) -> (String, Vec<String>) {
    let o = l.cli_with(None, &[&["task", "new", "題", "--cwd", repo, "--agent", agent], args].concat(), env);
    let task = ok(&o).trim().to_string();
    let lead = task_json(l, &task)["lead"].as_str().unwrap().to_string();
    let out = l.out_of(agent, &lead);
    (lead, out)
}

#[test]
fn a_lead_starts_with_the_model_in_the_profile() {
    let (l, home) = with_codex_home("lead-model");
    let env = [("CODEX_HOME", home.to_str().unwrap())];
    write(&l, &format!("{PROFILES}{STARTS}"));
    let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
    let repo = repo.to_str().unwrap();
    // メインエージェント(ロールを指さずに人が始めた、最初のもの)
    let desk = ok(&l.cli(&["start", "claude"])).trim().to_string();
    assert!(has(&l.out_of("claude", &desk), &["--model", "fable"]));
    let (_, out) = new_lead(&l, repo, "claude", &[], &env);
    assert!(has(&out, &["--model", "opus", "--effort", "high"]), "{out:?}");
    // エージェントを指したかは、モデルを設定から決めても残る
    let start = |named: bool| format!(r#""by":"start","profile":"both","named":{named}"#);
    let log = || std::fs::read_to_string(l.core.data().join("sessions.jsonl")).unwrap();
    assert!(log().contains(&start(true)) && !log().contains(&start(false)), "{}", log());
    ok(&l.cli(&["task", "new", "題", "--cwd", repo]));
    assert!(log().contains(&start(false)), "{}", log());
    // ほかのロールには効かない
    let other = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    assert!(!l.out_of("claude", &other).contains(&"--model".to_string()));

    // Codex は、いまの一覧でいちばん新しいもの。一覧を読めなければ、worktree も作らずに断る
    let before = ok(&l.cli(&["task", "list"]));
    let o = l.cli_with(None, &["task", "new", "題", "--cwd", repo, "--agent", "codex"], &env);
    let e = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!o.status.success() && e.contains("models_cache.json"), "{e}");
    assert_eq!(ok(&l.cli(&["task", "list"])), before);
    std::fs::write(home.join("models_cache.json"), CACHE).unwrap();
    let (_, out) = new_lead(&l, repo, "codex", &[], &env);
    assert!(has(&out, &["-m", "gpt-6.10-sol"]), "{out:?}");
    let shown = ok(&l.cli_with(None, &["profile", "show"], &env));
    assert!(shown.contains("役 desk を、モデルを指さずに始めるとき\tclaude(モデル fable)\n"), "{shown}");
    assert!(shown.contains("codex(モデル sol)[いまは gpt-6.10-sol]"), "{shown}");
}

#[test]
fn an_explicit_model_wins() {
    let l = Launcher::new();
    write(&l, &format!("{PROFILES}{STARTS}"));
    let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
    let (_, out) = new_lead(&l, repo.to_str().unwrap(), "claude", &["--model", "sonnet"], &[]);
    // モデルを指したら、設定の effort も混ぜない
    assert!(has(&out, &["--model", "sonnet"]) && !out.contains(&"--effort".to_string()), "{out:?}");
    // 設定が壊れていても、指せば始められる。指さなければ、違うモデルで始めずに断る
    write(&l, &format!("{PROFILES}{STARTS}").replace("\"fable\"", "1"));
    ok(&l.cli(&["start", "claude", "--role", "desk", "--model", "opus"]));
    assert!(err(&l, &["start", "claude", "--role", "desk"]).contains("start.desk.model"));
}

#[test]
fn a_lead_without_any_model_is_told_it_uses_the_default() {
    let l = Launcher::new();
    let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
    let o = l.cli(&["task", "new", "題", "--cwd", repo.to_str().unwrap()]);
    ok(&o);
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(e.contains("claude の既定のモデルで始める") && e.contains("start"), "{e}");
}

#[test]
fn the_resolved_model_is_recorded() {
    let (l, home) = with_codex_home("ran-model");
    let env = [("CODEX_HOME", home.to_str().unwrap())];
    std::fs::write(home.join("models_cache.json"), CACHE).unwrap();
    let log = || std::fs::read_to_string(l.core.data().join("sessions.jsonl")).unwrap();
    // Codex に渡した ID は、始めるときに残る。実際のモデルとは言わない
    let o = l.cli_with(None, &["start", "codex", "--role", "none", "--model", "sol"], &env);
    let id = ok(&o).trim().to_string();
    assert!(has(&l.out_of("codex", &id), &["-m", "gpt-6.10-sol"]));
    assert!(log().contains(r#""model":"sol","sent":"gpt-6.10-sol""#), "{}", log());

    // Claude Code は、hook が届ける。hooks.json に書いたとおりに流す
    let id = ok(&l.cli(&["start", "claude", "--role", "none", "--model", "opus"])).trim().to_string();
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/garenne-claude/hooks/hooks.json");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let hook = |event: &str, model: &str| {
        let all = v["hooks"][event].as_array().unwrap();
        let of = |h: &serde_json::Value| h["hooks"][0]["command"].as_str().unwrap().to_string();
        let one = all.iter().find(|h| h["matcher"].is_null() && of(h).contains("garenne}\" model")).map(of).unwrap();
        let input = l.core.dir.join("hook.json");
        std::fs::write(&input, format!(r#"{{"model": "{model}"}}"#)).unwrap();
        let mut c = clean("sh");
        c.args(["-c", &one]).env("GARENNE_BIN", env!("CARGO_BIN_EXE_garenne")).env("GARENNE_SESSION_ID", &id);
        c.env("GARENNE_CORE_SOCK", l.core.sock()).env("GARENNE_DATA_DIR", l.core.data());
        ok(&c.stdin(std::fs::File::open(&input).unwrap()).output().unwrap());
    };
    // 始まったときのモデルは、使う前に替わりうるので、使ったものとして届けない
    assert!(!v["hooks"]["SessionStart"].to_string().contains(r#"garenne}\" model"#));
    assert!(v["hooks"]["Stop"].to_string().contains(r#"garenne}\" model"#));
    hook("Stop", "claude-opus-5-6");
    hook("Stop", "claude-opus-5-6");
    hook("Stop", "claude-opus-5-7");
    let now = log();
    let changes: Vec<serde_json::Value> = now
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .filter(|v: &serde_json::Value| v["t"] == "model")
        .collect();
    // 替わったときだけ、時刻と一緒に残る
    assert_eq!(changes.len(), 2, "{now}");
    assert!(changes[1]["at_ms"].as_u64().is_some_and(|t| t > 0) && changes[1]["model"] == "claude-opus-5-7");
}

/// 設定は、サーバーでなく、呼んだ人の環境で探す(`profile show` で見たものと同じになるように)
#[test]
fn the_start_model_comes_from_the_callers_profile() {
    let l = Launcher::new();
    let mine = l.core.dir.join("mine");
    std::fs::create_dir_all(mine.join("garenne")).unwrap();
    std::fs::write(
        mine.join("garenne/profiles.toml"),
        format!("{PROFILES}[profile.both.start]\ndesk = {{ agent = \"claude\", model = \"fable\" }}\n"),
    )
    .unwrap();
    let id =
        ok(&l.cli_with(None, &["start", "claude", "--role", "desk"], &[("XDG_CONFIG_HOME", mine.to_str().unwrap())]));
    assert!(has(&l.out_of("claude", id.trim()), &["--model", "fable"]));
    // 呼んだ人が XDG_CONFIG_HOME を指していなければ、サーバーのものでなく、呼んだ人の ~/.config を見る
    let env = std::collections::BTreeMap::from([("HOME".to_string(), "/x".to_string())]);
    assert_eq!(garenne::config_dir_of(&env), Some("/x/.config/garenne".into()));
}

/// Codex も、ターンの終わりの hook に書いてある、実際のモデルを残す
#[test]
fn the_model_codex_reports_is_recorded() {
    let l = Launcher::new();
    let id = ok(&l.cli(&["start", "codex", "--role", "none"])).trim().to_string();
    let input = l.core.dir.join("hook.json");
    for (text, want) in [("{}", 0), (r#"{"model": "gpt-6.3-astra"}"#, 1), (r#"{"model": "gpt-6.3-astra"}"#, 1)] {
        std::fs::write(&input, text).unwrap();
        let mut c = clean(env!("CARGO_BIN_EXE_garenne"));
        c.args(["codex", "hook", "stop"]).env("GARENNE_SESSION_ID", &id);
        c.env("GARENNE_CORE_SOCK", l.core.sock()).env("GARENNE_DATA_DIR", l.core.data());
        ok(&c.stdin(std::fs::File::open(&input).unwrap()).output().unwrap());
        let log = std::fs::read_to_string(l.core.data().join("sessions.jsonl")).unwrap();
        assert_eq!(log.lines().filter(|l| l.contains(r#""t":"model""#)).count(), want, "{log}");
    }
}

/// モデルを指さずにアプリから始めたときも、実際のモデルが、届いたあとでセッションの説明に出る
#[test]
fn a_session_started_from_the_app_shows_its_model() {
    let l = Launcher::new();
    let mut screen = Screen::subscribed(&l.core.dir);
    let path = format!("{}:{}", l.core.dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let r = screen.ask(serde_json::json!({
        "op": "start", "agent": "claude", "cwd": l.core.dir, "cols": 80, "rows": 24,
        // 人の設定を読まない
        "env": {"PATH": path, "HOME": std::env::var("HOME").unwrap_or_default(), "XDG_CONFIG_HOME": l.core.dir.join("config")},
    }));
    assert_eq!(r["ok"], true, "{r}");
    screen.snapshot_until("説明に出る既定のモデル", |s| {
        s.iter().any(|s| s["picked"].as_str().is_some_and(|p| p.contains("既定のモデル") && !p.contains("fable")))
    });
    // 説明に出すだけで、指したことにはしない
    let id = r["session"].as_str().unwrap().to_string();
    assert!(!has(&l.out_of("claude", &id), &["--model"]));
    let input = l.core.dir.join("hook.json");
    std::fs::write(&input, r#"{"model": "claude-fable-5-2"}"#).unwrap();
    let mut c = clean(env!("CARGO_BIN_EXE_garenne"));
    c.arg("model").env("GARENNE_SESSION_ID", &id);
    c.env("GARENNE_CORE_SOCK", l.core.sock()).env("GARENNE_DATA_DIR", l.core.data());
    ok(&c.stdin(std::fs::File::open(&input).unwrap()).output().unwrap());
    screen.snapshot_until("説明に出る実際のモデル", |s| {
        s.iter().any(|s| s["id"] == id.as_str() && s["picked"].as_str().is_some_and(|p| p.contains("claude-fable-5-2")))
    });
}

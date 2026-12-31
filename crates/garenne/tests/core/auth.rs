//! 立てる前の、認証の確かめ

use crate::harness::*;

/// 認証の種類を聞かれた振りの答え(sh)を決める
fn answer(l: &Launcher, sh: &str) {
    std::fs::write(l.core.dir.join("auth.sh"), format!("{sh}\n")).unwrap();
}

const API_KEY: &str = r#"echo '{"loggedIn":true,"authMethod":"api_key","apiProvider":"firstParty","apiKeySource":"sk-secret","email":"me@example.com"}'; echo 'API key configured - sk-secret' >&2; exit 0"#;

#[test]
fn refuses_other_credentials_and_tells_the_desk() {
    let l = Launcher::new();
    let desk = ok(&l.cli(&["start", "claude"])).trim().to_string();
    let before = l.sessions().len();
    // 時間切れは、上限の短い別の本体で、下で見る
    for (agent, sh, want) in [
        ("claude", API_KEY, "API キー"),
        ("codex", API_KEY, "API キー"),
        ("claude", "echo sk-secret; echo sk-secret >&2; exit 0", "確かめられない"),
        ("codex", "echo sk-secret; echo sk-secret >&2; exit 0", "確かめられない"),
        ("codex", "echo 'Not logged in' >&2; exit 1", "`codex login`"),
    ] {
        answer(&l, sh);
        let o = l.cli(&["start", agent, "--role", "implement"]);
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(!o.status.success() && err.contains(want), "{agent}: {err}");
        let got = inbox_json(&l.core, &desk);
        assert_eq!(got.len(), 1, "{got:?}");
        let body = got[0]["body"].as_str().unwrap();
        assert!(body.contains(want) && body.contains(agent), "{body}");
        // CLI の答えの中身は、どこにも出さない
        for text in [&err, body, &l.log()] {
            assert!(!text.contains("sk-secret") && !text.contains("me@example.com"), "{text}");
        }
    }
    assert_eq!(l.sessions().len(), before);
    assert!(!l.core.dir.join("codex.out").exists(), "断ったのに立っている");
    // 頼んだ窓口には、エラーだけを返す
    answer(&l, API_KEY);
    assert!(!l.cli_as(Some(&desk), &["start", "claude", "--role", "implement"]).status.success());
    assert!(inbox_json(&l.core, &desk).is_empty());
    // サブスクリプションに戻れば立つ
    std::fs::remove_file(l.core.dir.join("auth.sh")).unwrap();
    ok(&l.cli(&["start", "codex", "--role", "implement"]));
    assert!(l.out("codex").iter().any(|a| a == "model_provider=\"openai\""));
    times_out_and_tells_the_desk();
}

/// 答えが時間内に来なければ、断って、窓口に同じわけを1件知らせ、セッションを増やさない
fn times_out_and_tells_the_desk() {
    let mut l = Launcher::new();
    // 窓口は、いつもの上限で立てておく(短い上限だと、遅い機械で窓口まで時間切れになる)
    let desk = ok(&l.cli(&["start", "claude"])).trim().to_string();
    l.crash();
    l.restart_with(&[("GARENNE_AUTH_TIMEOUT_MS", "5000")]);
    let before = l.sessions().len();
    assert!(inbox_json(&l.core, &desk).is_empty());
    answer(&l, "sleep 60");
    // codex は、確かめる前に git を流さないので、時間切れになるのは CLI の答えだけ
    let o = l.cli(&["start", "codex", "--role", "implement"]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(!o.status.success() && err.contains("codex が時間内(5 秒)に答えない"), "{err}");
    let got = inbox_json(&l.core, &desk);
    assert_eq!(got.len(), 1, "時間切れをメインエージェントに知らせる: {got:?}");
    let body = got[0]["body"].as_str().unwrap();
    let why = body.lines().next().unwrap();
    assert!(why.contains("codex が時間内(5 秒)に答えない") && err.contains(why), "{body}\n{err}");
    assert_eq!(l.sessions().len(), before);
    assert!(!l.core.dir.join("codex.out").exists(), "断ったのに立っている");
    // 答えが戻れば、時間切れになった本体でも立つ。混んだ機械では、ふつうの答えも 5 秒を過ぎうるので、時間切れのときだけ聞き直す
    std::fs::remove_file(l.core.dir.join("auth.sh")).unwrap();
    let started = (0..12).any(|_| {
        let o = l.cli(&["start", "codex", "--role", "implement"]);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success() || err.contains("codex が時間内(5 秒)に答えない"), "{err}");
        o.status.success()
    });
    assert!(started, "時間切れのあと、同じ本体で立たない");
}

#[test]
fn asks_in_the_folder_and_environment_of_the_child() {
    let l = Launcher::new();
    let dir = l.core.dir.join("work");
    std::fs::create_dir_all(dir.join(".claude")).unwrap();
    let seen = l.core.dir.join("seen");
    answer(&l, &format!("printf '%s|%s|%s' \"$(pwd -P)\" \"$ANTHROPIC_API_KEY\" \"$*\" > '{}'", seen.display()));
    let cwd = dir.to_str().unwrap();
    ok(&l.cli(&["start", "codex", "--role", "none", "--cwd", cwd]));
    let real = std::fs::canonicalize(&dir).unwrap();
    let want = format!("{}||-c model_provider=\"openai\" login status", real.display());
    assert_eq!(std::fs::read_to_string(&seen).unwrap(), want);
    assert!(ok(&l.cli(&["auth", "check", "claude", "--cwd", cwd])).contains("サブスクリプション"));
    // プロジェクトの設定にキーがあれば、CLI の答えによらず断る(名前だけを出す)
    std::fs::write(dir.join(".claude/settings.json"), r#"{"env":{"ANTHROPIC_API_KEY":"sk-secret"}}"#).unwrap();
    for args in [&["start", "claude", "--cwd", cwd][..], &["auth", "check", "claude", "--cwd", cwd]] {
        let o = l.cli(args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success() && err.contains("ANTHROPIC_API_KEY") && !err.contains("sk-secret"), "{err}");
    }
}

#[test]
fn a_refused_lead_closes_the_task() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    answer(&l, API_KEY);
    let o = l.cli(&["task", "new", "x", "--cwd", repo.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && err.contains("サブスクリプションでない"), "{err}");
    assert!(l.sessions().is_empty());
}

#[test]
fn a_stuck_git_does_not_hold_the_start() {
    use std::os::unix::fs::PermissionsExt;
    let l = Launcher::with_env(&[("GARENNE_AUTH_TIMEOUT_MS", "1000"), ("GARENNE_GIT", "/nonexistent/git")]);
    let git = l.core.dir.join("stuck-git");
    std::fs::write(&git, "#!/bin/sh\nsleep 60\n").unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let repo = l.core.dir.join("r");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    // `garenne auth check` は、本体と同じ確かめを手元でする。本体は立てない(データの置き場も作らない)
    let data = l.core.dir.join("unused");
    let begun = std::time::Instant::now();
    let o = garenne()
        .args(["auth", "check", "claude", "--cwd", repo.to_str().unwrap()])
        .env("GARENNE_GIT", &git)
        .env("GARENNE_DATA_DIR", &data)
        .env("GARENNE_CORE_SOCK", data.join("core.sock"))
        .env("GARENNE_AUTH_TIMEOUT_MS", "1000")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success() && err.contains("時間内(1 秒)に答えない"), "{err}");
    assert!(!data.exists(), "本体を立てている");
    assert!(begun.elapsed() < std::time::Duration::from_secs(30));
    // git が無くても、分からないとして断る
    let o = l.cli(&["start", "claude", "--cwd", repo.to_str().unwrap()]);
    assert!(!o.status.success() && String::from_utf8_lossy(&o.stderr).contains("確かめられない"));
}

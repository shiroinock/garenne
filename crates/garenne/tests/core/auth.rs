//! 立てる前の、認証の確かめ

use crate::harness::*;

/// 認証の種類を聞かれた振りの答え(sh)を決める
fn answer(l: &Launcher, sh: &str) {
    std::fs::write(l.core.dir.join("auth.sh"), format!("{sh}\n")).unwrap();
}

const API_KEY: &str = r#"echo '{"loggedIn":true,"authMethod":"api_key","apiProvider":"firstParty","apiKeySource":"sk-secret","email":"me@example.com"}'; echo 'API key configured - sk-secret' >&2; exit 0"#;

#[test]
fn refuses_other_credentials_and_tells_the_desk() {
    let l = Launcher::with_env(&[("GARENNE_AUTH_TIMEOUT_MS", "3000")]);
    let desk = ok(&l.cli(&["start", "claude"])).trim().to_string();
    let before = l.sessions().len();
    for (agent, sh, want) in [
        ("claude", API_KEY, "API キー"),
        ("codex", API_KEY, "API キー"),
        ("claude", "echo sk-secret; echo sk-secret >&2; exit 0", "確かめられない"),
        ("codex", "echo sk-secret; echo sk-secret >&2; exit 0", "確かめられない"),
        ("claude", "sleep 60", "3 秒で答えない"),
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

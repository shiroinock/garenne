//! 方針を引く・確かめる

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// 本体を立てずに使う、試験ごとのフォルダ
struct Place(PathBuf);

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Place {
    /// origin の既定のブランチが main のリポジトリ(`proj`)を置く
    fn new(name: &str) -> (Place, PathBuf) {
        let dir = std::env::temp_dir().join(format!("gpolicy-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = repo_with_origin(&dir);
        git_in(&dir.join("origin.git"), &["symbolic-ref", "HEAD", "refs/heads/main"]);
        (Place(dir), repo)
    }

    fn policy(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_garenne"))
            .arg("policy")
            .args(args)
            .current_dir(cwd)
            .envs(LOCAL_GIT)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            // 本体を立てないことも確かめる
            .env("GARENNE_CORE_SOCK", self.0.join("core.sock"))
            .env("GARENNE_DATA_DIR", self.0.join("data"))
            .output()
            .unwrap()
    }

    fn user_policy(&self, text: &str) {
        write(&self.0.join("config/garenne/policy.toml"), text);
    }
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn commit(repo: &Path, text: &str) -> String {
    write(&repo.join(".garenne/policy.toml"), text);
    git_in(repo, &["add", "."]);
    git_in(repo, &["commit", "--quiet", "-m", "policy"]);
    git_in(repo, &["rev-parse", "HEAD"])
}

fn refused(o: &Output) -> String {
    assert!(!o.status.success(), "通った: {}", String::from_utf8_lossy(&o.stdout));
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

const TDD: &str = "[[rule]]\npaths = [\"src/**\"]\ntest = \"tdd\"\n";

#[test]
fn show_reads_the_tip_of_the_default_branch() {
    let (p, repo) = Place::new("show");
    let json = |args: &[&str]| -> serde_json::Value {
        let mut a = vec!["show", "--json"];
        a.extend(args);
        serde_json::from_str(&ok(&p.policy(&repo, &a))).unwrap()
    };
    // 方針ファイルが無くても、同梱の外せない規則は効く
    let v = json(&["src/a.rs", ".github/workflows/ci.yml"]);
    assert_eq!(v["files"][0]["rules"], serde_json::json!([]));
    assert_eq!(v["files"][1]["approval"]["value"], "user");
    assert_eq!(v["files"][1]["approval"]["by"][0]["layer"], "bundled");

    p.user_policy("[[rule]]\npaths = [\"**\"]\ntest = \"none\"\nchecks = [\"make\"]\n");
    // 別の clone から origin を進める。手元の origin/main は古いまま
    git_in(&p.0, &["clone", "--quiet", p.0.join("origin.git").to_str().unwrap(), "other"]);
    let other = p.0.join("other");
    git_in(&other, &["config", "user.name", "Tester"]);
    git_in(&other, &["config", "user.email", "t@example.com"]);
    git_in(&other, &["config", "commit.gpgsign", "false"]);
    let tip = commit(&other, TDD);
    git_in(&other, &["push", "--quiet", "origin", "main"]);
    // 作業フォルダの方針(壊れていても)は読まない
    write(&repo.join(".garenne/policy.toml"), "壊れている");

    // 手元の origin/HEAD が無ければ、--offline では分からないと断る
    assert!(refused(&p.policy(&repo, &["show", "--offline", "src/a.rs"])).contains("origin/HEAD"));
    git_in(&repo, &["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
    let v = json(&["--offline", "src/a.rs"]);
    assert_eq!((&v["base"]["from"], &v["files"][0]["test"]["value"]), (&"offline".into(), &"none".into()));

    let v = json(&["src/a.rs", "b.md"]);
    assert_eq!(v["base"], serde_json::json!({ "branch": "main", "commit": tip, "from": "origin" }));
    let (a, b) = (&v["files"][0], &v["files"][1]);
    assert_eq!(a["test"]["value"], "tdd");
    assert_eq!(a["test"]["by"], serde_json::json!([{ "layer": "repo", "line": 1, "paths": ["src/**"] }]));
    assert_eq!(a["checks"][0]["value"], "make");
    assert_eq!(b["test"]["value"], "none");
    assert_eq!(b["verify"]["state"], "unset");

    // 人が読む形。worktree のサブフォルダから呼んでも、ファイルは根から
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let out = ok(&p.policy(&repo.join("src"), &["show", "src/a.rs"]));
    assert!(out.contains("test: tdd ← リポジトリの 1 行目(src/**)"), "{out}");
    assert!(out.contains("checks: make ← 既定の 1 行目(**)"), "{out}");
    assert!(!p.0.join("core.sock").exists());
    // 名前の中の改行で、別の行に見せかけられない
    let out = ok(&p.policy(&repo, &["show", "--", "-x\n  approval: none"]));
    assert!(out.contains("-x\\n  approval: none"), "{out}");

    // origin に届かなければ断る。--offline なら手元のもので読む
    std::fs::rename(p.0.join("origin.git"), p.0.join("gone.git")).unwrap();
    assert!(refused(&p.policy(&repo, &["show", "src/a.rs"])).contains("origin に既定のブランチを聞けない"));
    assert_eq!(json(&["--offline", "src/a.rs"])["base"]["commit"], tip);
}

#[test]
fn a_broken_policy_on_the_default_branch_is_refused() {
    let (p, repo) = Place::new("broken");
    commit(&repo, "[[rule]]\npaths = [\"a\"]\ntest = \"x\"\n");
    git_in(&repo, &["push", "--quiet", "origin", "main"]);
    let e = refused(&p.policy(&repo, &["show", "a"]));
    assert!(e.contains(".garenne/policy.toml") && e.contains("3 行目: 規則 1: test"), "{e}");
    // リンクは読まない
    std::fs::remove_file(repo.join(".garenne/policy.toml")).unwrap();
    std::os::unix::fs::symlink("../a.toml", repo.join(".garenne/policy.toml")).unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "--quiet", "-m", "link"]);
    git_in(&repo, &["push", "--quiet", "origin", "main"]);
    assert!(refused(&p.policy(&repo, &["show", "a"])).contains("ふつうのファイルでない"));
    // フォルダごとリンクでも、無いものとはみなさない。check も同じ答えにする
    std::fs::rename(repo.join(".garenne"), repo.join("conf")).unwrap();
    std::os::unix::fs::symlink("conf", repo.join(".garenne")).unwrap();
    git_in(&repo, &["add", "."]);
    git_in(&repo, &["commit", "--quiet", "-m", "dir link"]);
    git_in(&repo, &["push", "--quiet", "origin", "main"]);
    assert!(refused(&p.policy(&repo, &["show", "a"])).contains("フォルダでない"));
    assert!(refused(&p.policy(&repo, &["check"])).contains("リンクは読まない"));
    std::fs::remove_file(repo.join(".garenne")).unwrap();
    std::fs::rename(repo.join("conf"), repo.join(".garenne")).unwrap();
    // origin が無ければ、今のブランチ
    git_in(&repo, &["remote", "remove", "origin"]);
    commit_file(&repo, TDD);
    // ブランチと同じ名前のタグがあってもよい
    git_in(&repo, &["tag", "main"]);
    assert!(ok(&p.policy(&repo, &["show", "src/a.rs"])).contains("origin が無いので"));
}

/// リンクを、ふつうのファイルに置き換えてコミットする
fn commit_file(repo: &Path, text: &str) {
    std::fs::remove_file(repo.join(".garenne/policy.toml")).unwrap();
    commit(repo, text);
}

#[test]
fn closing_the_output_early_is_quiet_but_never_hides_a_mistake() {
    let (p, repo) = Place::new("closed");
    let bad = p.0.join("bad.toml");
    write(&bad, "x = 1\n");
    write(&p.0.join("good.toml"), TDD);
    // 初めの行から書けないよう、読む側を閉じておく
    let closed = |args: &[&str]| {
        let (r, w) = std::io::pipe().unwrap();
        drop(r);
        let mut c = Command::new(env!("CARGO_BIN_EXE_garenne"));
        c.args(args).current_dir(&repo).env("XDG_CONFIG_HOME", p.0.join("config")).stdout(w);
        let o = c.output().unwrap();
        (o.status.code(), String::from_utf8(o.stderr).unwrap())
    };
    let quiet = |code| (Some(code), String::new());
    let bad = bad.to_str().unwrap();
    assert_eq!(closed(&["workflow", "list"]), quiet(0));
    assert_eq!(closed(&["policy", "check", "../good.toml"]), quiet(0));
    assert_eq!(closed(&["policy", "check", "../good.toml", bad]), quiet(1));
    assert_eq!(closed(&["workflow", "check", bad]), quiet(1));
}

#[test]
fn check_tells_every_mistake() {
    let (p, repo) = Place::new("check");
    assert!(ok(&p.policy(&repo, &["check"])).contains("無い\t"));
    // git が作業フォルダを言えなければ、リポジトリの方針を見ずに通さない。ファイルを指せば、リポジトリの外でも確かめる
    let e = refused(&p.policy(&p.0, &["check"]));
    assert!(e.contains("作業フォルダが分からず"), "{e}");
    write(&p.0.join("a.toml"), TDD);
    ok(&p.policy(&p.0, &["check", "a.toml"]));
    // 作業フォルダの、まだコミットしていないものを確かめる
    write(&repo.join(".garenne/policy.toml"), TDD);
    p.user_policy("[[rule]]\npaths = [\"a\"]\napproval = \"user\"\nlocked = true\n");
    let out = ok(&p.policy(&repo, &["check"]));
    assert_eq!(out.matches("規則 1 個").count(), 2, "{out}");
    // locked は、リポジトリの方針には書けない
    write(&repo.join(".garenne/policy.toml"), "[[rule]]\npaths = [\"/a\"]\napproval = \"user\"\nlocked = true\n");
    let e = refused(&p.policy(&repo, &["check", ".garenne/policy.toml"]));
    assert!(e.contains("2 行目: 規則 1: paths") && e.contains("4 行目: 規則 1: locked"), "{e}");
    assert!(refused(&p.policy(&repo, &["check", "nai.toml"])).contains("ファイルが無い"));
    // 自分の既定がリンク切れなら、無いとはみなさない
    let user = p.0.join("config/garenne/policy.toml");
    std::fs::remove_file(&user).unwrap();
    std::os::unix::fs::symlink("nai.toml", &user).unwrap();
    assert!(refused(&p.policy(&repo, &["show", "a"])).contains("リンクなら"));
    refused(&p.policy(&repo, &["check"]));
    // 途中のフォルダがリンク切れでも同じ
    std::fs::remove_dir_all(p.0.join("config")).unwrap();
    std::os::unix::fs::symlink("nai", p.0.join("config")).unwrap();
    assert!(refused(&p.policy(&repo, &["show", "a"])).contains("リンクなら"));
}

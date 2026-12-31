//! エージェントが、この Mac で大きいテストを始めようとしたら、実行せずに GitHub へ案内する。
//!
//! 実装の前に、外から見た約束だけで書いた完了条件。本物の cargo と nix は動かさず、呼ばれたことを書くだけの振りを使う

use crate::harness::*;
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 振りの cargo と nix の終了コード。包みの終了コードと取り違えないように、ふつうは使わない数にする
const REAL_CODE: i32 = 43;

/// 振りの cargo が標準エラーに書く文
const REAL_ERR: &str = "本物のエラー出力";

/// 止めたときの標準エラーに出る言葉(GitHub で動かすこと・名前を付ければここで動かせること・例外の書き方)
const GUIDE: [&str; 5] = ["下書き", "push", "GitHub", "名前", "GARENNE_LOCAL_TESTS"];

fn script(at: &Path, body: &str) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// 立てたエージェントの環境で、コマンドを呼ぶ場
struct Gate {
    l: Launcher,
    /// 振りの claude が受け取った環境の全部
    env: BTreeMap<String, String>,
    /// `.garenne/tests.toml` に `big = "github"` と書いたリポジトリ
    repo: PathBuf,
}

struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
    /// 振りの cargo と nix が呼ばれた順。`cargo [test] [x]` の形。`nix develop` の中の cargo は `dev-cargo`
    real: Vec<String>,
}

impl Ran {
    /// 本物のテストが始まった行
    fn tests(&self) -> Vec<&String> {
        let is = |l: &&String| match l.split_once(' ') {
            // `nix develop` の行は、中のコマンドが載っているだけ
            Some(("nix", args)) => {
                let mut subs = args.split(' ').filter(|a| !a.starts_with("[-"));
                subs.next() == Some("[flake]") && subs.next() == Some("[check]")
            }
            Some((_, args)) => ["[test]", "[t]", "[nextest]"].iter().any(|t| args.contains(t)),
            None => false,
        };
        self.real.iter().filter(is).collect()
    }
}

impl Gate {
    fn new() -> Self {
        Self::of("claude")
    }

    fn of(agent: &str) -> Self {
        let l = Launcher::new();
        let dir = l.core.dir.clone();
        let log = dir.join("real.log");
        let cargo = |name: &str| {
            format!(
                "{{ printf '{name}'; for a; do printf ' [%s]' \"$a\"; done; echo; }} >> '{}'\n\
                 for a; do printf '[%s]\\n' \"$a\"; done\necho '{REAL_ERR}' >&2\nexit \"${{FAKE_CODE:-0}}\"\n",
                log.display()
            )
        };
        script(&dir.join("real/cargo"), &cargo("cargo"));
        // 本物の `nix develop` は、開発環境のフォルダ(その中に cargo がある)を PATH の先頭に足してから、中のコマンドを動かす
        script(&dir.join("dev/bin/cargo"), &cargo("dev-cargo"));
        script(
            &dir.join("real/nix"),
            &format!(
                "{{ printf 'nix'; for a; do printf ' [%s]' \"$a\"; done; echo; }} >> '{}'\n\
                 case \" $* \" in *' develop '*)\n\
                 n=$#; i=0; for a; do i=$((i+1)); case \"$a\" in -c|--command) break;; esac; done\n\
                 if [ $i -lt $n ]; then shift $i; PATH='{}':\"$PATH\"; export PATH; exec \"$@\"; fi;;\nesac\n\
                 for a; do printf '[%s]\\n' \"$a\"; done\necho '{REAL_ERR}' >&2\nexit \"${{FAKE_CODE:-0}}\"\n",
                log.display(),
                dir.join("dev/bin").display()
            ),
        );
        // 振りのエージェントに、受け取った環境を全部書かせる
        let fake = dir.join("bin").join(agent);
        let body = std::fs::read_to_string(&fake).unwrap();
        assert!(body.contains("exec sleep 600\n"));
        let dump = format!("env -0 > '{0}.tmp'; mv '{0}.tmp' '{0}'\nexec sleep 600\n", dir.join("agent.env").display());
        script(&fake, body.replace("exec sleep 600\n", &dump).trim_start_matches("#!/bin/sh\n"));
        // 振りが呼ばれなくても本物を動かさないように、本物の cargo や nix のあるフォルダは外す
        let path = format!("{}:{}:{}", dir.join("bin").display(), dir.join("real").display(), plain_path());
        ok(&l.cli_with(None, &["start", agent, "x"], &[("PATH", &path)]));
        let until = Instant::now() + Duration::from_secs(60);
        while !dir.join("agent.env").exists() {
            assert!(Instant::now() < until, "{agent} が環境を書かない: {}", l.log());
            std::thread::sleep(Duration::from_millis(30));
        }
        let env = std::fs::read(dir.join("agent.env")).unwrap();
        let env = env.split(|b| *b == 0).filter_map(|kv| {
            let kv = String::from_utf8_lossy(kv).into_owned();
            kv.split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))
        });
        let repo = new_repo(&dir.join("marked"), Some("big = \"github\"\n"));
        Gate { env: env.collect(), repo, l }
    }

    /// エージェントの PATH の先頭にある、包みのフォルダ
    fn dir(&self) -> PathBuf {
        let garenne = self.l.core.data().join("bin");
        let first = PathBuf::from(self.env["PATH"].split(':').next().unwrap());
        assert!(first.starts_with(&garenne) && first.join("garenne").exists(), "{first:?}");
        first
    }

    fn run(&self, line: &str) -> Ran {
        self.run_in(&self.repo, line, &[])
    }

    /// エージェントが、フォルダ `cwd` でシェルに `line` を打つ
    fn run_in(&self, cwd: &Path, line: &str, env: &[(&str, &str)]) -> Ran {
        let log = self.l.core.dir.join("real.log");
        std::fs::write(&log, "").unwrap();
        let mut c = clean("/bin/sh");
        c.args(["-c", line]).current_dir(cwd).stdin(Stdio::null());
        c.env_clear().envs(&self.env).env("FAKE_CODE", REAL_CODE.to_string()).envs(env.iter().copied());
        let o = c.output().unwrap();
        Ran {
            code: o.status.code(),
            out: String::from_utf8_lossy(&o.stdout).into(),
            err: String::from_utf8_lossy(&o.stderr).into(),
            real: std::fs::read_to_string(log).unwrap().lines().map(String::from).collect(),
        }
    }

    /// 止まり、`cmd` と案内が標準エラーに出て、本物のテストは1度も始まらない
    #[track_caller]
    fn refuses(&self, line: &str, cmd: &str) {
        // 本物が呼ばれたなら成功で終わるようにして、終了コードが包みのものだと分かるようにする
        self.refused(self.run_in(&self.repo, line, &[("FAKE_CODE", "0")]), line, cmd);
    }

    #[track_caller]
    fn refused(&self, r: Ran, line: &str, cmd: &str) {
        assert!(r.tests().is_empty(), "`{line}` で本物が動いた: {:?}", r.real);
        assert_ne!(r.code, Some(0), "`{line}` が成功で終わった: {}", r.err);
        for word in GUIDE.iter().chain([&cmd]) {
            assert!(r.err.contains(word), "`{line}` の標準エラーに「{word}」が無い: {}", r.err);
        }
    }

    /// 引数 `args` のまま本物が1度だけ動き、終了コードと出力が本物のものになる
    #[track_caller]
    fn passes(&self, cwd: &Path, line: &str, real: &str, args: &[&str]) {
        let r = self.run_in(cwd, line, &[]);
        let call = args.iter().fold(real.to_string(), |s, a| format!("{s} [{a}]"));
        assert_eq!(r.real, [call], "`{line}`: {}", r.err);
        let out: String = args.iter().map(|a| format!("[{a}]\n")).collect();
        assert_eq!((r.code, r.out), (Some(REAL_CODE), out), "`{line}`: {}", r.err);
        assert!(r.err.contains(REAL_ERR), "`{line}` の標準エラーが届かない: {}", r.err);
    }

    fn records(&self) -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(self.l.core.data().join("test-gate.jsonl")).unwrap_or_default();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
}

/// 試験を流す人の PATH から、本物の cargo か nix のあるフォルダを外したもの
fn plain_path() -> String {
    let path = std::env::var("PATH").unwrap();
    let real = |d: &&str| !["cargo", "nix"].iter().any(|n| Path::new(d).join(n).exists());
    path.split(':').filter(|d| !d.is_empty()).filter(real).collect::<Vec<_>>().join(":")
}

/// リポジトリを作り、`toml` があれば `.garenne/tests.toml` に書く
fn new_repo(at: &Path, toml: Option<&str>) -> PathBuf {
    std::fs::create_dir_all(at.join("crates/x")).unwrap();
    git_in(at, &["init", "-q", "-b", "main"]);
    mark(at, toml);
    at.to_path_buf()
}

fn mark(at: &Path, toml: Option<&str>) {
    if let Some(toml) = toml {
        std::fs::create_dir_all(at.join(".garenne")).unwrap();
        std::fs::write(at.join(".garenne/tests.toml"), toml).unwrap();
    }
}

fn words(line: &str) -> Vec<&str> {
    line.split(' ').skip(1).collect()
}

/// 名前で絞り込まない `cargo test`・`--test <x>` に名前を2つ以上並べたもの・`nix flake check`(約束 3・6)。
/// 場を立てるのに時間がかかるので、約束ごとに1つの場で見る
#[test]
fn big_tests_are_refused() {
    let g = Gate::new();
    for line in [
        "cargo test",
        "cargo t",
        "cargo nextest run",
        "cargo test --lib",
        "cargo test -p garenne",
        "cargo test --package=garenne --lib",
        "cargo test --test core",
        "cargo test --test=core",
        "cargo test --workspace --locked",
        "cargo t -p garenne --lib",
        "cargo nextest run -p garenne --test core",
        "cargo test -q -p garenne --test core -- --nocapture",
        // 指定の値は、名前ではない
        "cargo test --profile ci --features a -j 4",
        "cargo test --test core -- --test-threads 1",
        "cargo --locked test",
        // `--test <x>` に、名前を2つ以上
        "cargo test --test core -- queue tickets",
        "cargo test -p garenne --test core -- queue tickets windows",
        "cargo test --test=core -- --nocapture queue tickets",
        "cargo test --test core queue -- tickets",
        "nix flake check",
        "nix flake check --print-build-logs",
        "nix -L flake check",
    ] {
        g.refuses(line, line);
    }
}

/// 通すものは、引数・終了コード・出力が本物のまま(約束 4)。はじめの1行のほかは、包みが無くても成功する
#[test]
fn small_tests_and_other_commands_run_as_they_are() {
    let g = Gate::new();
    g.refuses("cargo test", "cargo test");
    for line in [
        "cargo test queue",
        "cargo t queue",
        "cargo test -p garenne queue::a_command",
        "cargo test --test core -- queue",
        "cargo test --test core queue",
        "cargo test -q --test core -- --nocapture --exact queue::a_command",
        "cargo test --test core -- --test-threads 1 queue",
        "cargo test --lib queue",
        "cargo test -p garenne --lib -- queue tickets windows",
        "cargo nextest run queue",
        "cargo test --no-run",
        "cargo test --no-run --test core",
        "cargo test --help",
        "cargo check",
        "cargo check --tests",
        "cargo clippy --all-targets",
        "cargo build",
        "cargo build --test core",
        "cargo fmt --check",
        // テストでないコマンドの引数に、同じ言葉があるだけ
        "cargo build -p test",
        "cargo run -- test",
    ] {
        g.passes(&g.repo, line, "cargo", &words(line));
    }
    for line in ["nix build", "nix build --print-build-logs", "nix develop", "nix flake metadata"] {
        g.passes(&g.repo, line, "nix", &words(line));
    }
    // 空白・空の語・シェルの記号も、そのまま届く
    let odd = ["test", "--test", "core", "--", "a b*$HOME", "--format", ""];
    g.passes(&g.repo, "cargo test --test core -- 'a b*$HOME' --format ''", "cargo", &odd);
    script(&g.repo.join("scripts/verify.sh"), "cargo build \"$@\"\n");
    g.passes(&g.repo, "scripts/verify.sh app x", "cargo", &["build", "app", "x"]);
}

/// ほかのコマンドの中から呼んでも止まる(約束 5)
#[test]
fn tests_inside_other_commands_are_refused() {
    let g = Gate::new();
    let sh = |name: &str, body: &str| script(&g.repo.join(name), body);
    sh("daihon.sh", "echo はじめ\ncargo test --lib\n");
    sh("dev.sh", "exec nix develop -c cargo test --lib\n");
    for (line, cmd) in [
        ("nix develop --max-jobs 1 -c cargo test", "cargo test"),
        ("nix develop .#ci --command cargo test --test core", "cargo test --test core"),
        (
            "nix develop --command sh -c 'cargo fmt --check && cargo test --locked -p garenne --lib'",
            "cargo test --locked -p garenne --lib",
        ),
        ("garenne queue run --weight heavy -- nix develop -c cargo test", "cargo test"),
        ("garenne queue run --weight heavy -- cargo test", "cargo test"),
        ("sh daihon.sh", "cargo test --lib"),
        ("sh dev.sh", "cargo test --lib"),
        // 開発環境の cargo が PATH の先頭に来たあとで、スクリプトの中から呼ぶ
        ("nix develop -c sh daihon.sh", "cargo test --lib"),
        ("nix develop -c nix flake check", "nix flake check"),
    ] {
        g.refuses(line, cmd);
    }
}

/// 同じ形でも、小さいものは、開発環境の cargo が引数のまま1度だけ動く(約束 4・5)。はじめの1行のほかは、いまも成功する
#[test]
fn small_tests_inside_other_commands_run() {
    let g = Gate::new();
    g.refuses("nix develop -c cargo test", "cargo test");
    for (line, args) in [
        (
            "nix develop --max-jobs 1 -c cargo test -p garenne --test core -- queue",
            "test -p garenne --test core -- queue",
        ),
        ("nix develop --command sh -c 'cargo test --lib queue'", "test --lib queue"),
        ("garenne queue run --weight heavy -- nix develop -c cargo test queue", "test queue"),
        ("nix develop -c cargo build --locked", "build --locked"),
    ] {
        let r = g.run(line);
        let call = args.split(' ').fold("dev-cargo".to_string(), |s, a| format!("{s} [{a}]"));
        let cargo: Vec<_> = r.real.iter().filter(|l| !l.starts_with("nix ")).collect();
        assert_eq!(cargo, [&call], "`{line}`: {}", r.err);
        let out: String = args.split(' ').map(|a| format!("[{a}]\n")).collect();
        assert_eq!((r.code, r.out), (Some(REAL_CODE), out), "`{line}`: {}", r.err);
    }
    // 文字として書いてあるだけのものは、テストではない
    let r = g.run("nix develop -c sh -c 'echo \"cargo test\"'");
    assert_eq!((r.code, r.out.as_str()), (Some(0), "cargo test\n"), "{}", r.err);
}

/// `.garenne/tests.toml` が根にあり、`big = "github"` と書いてあるリポジトリだけで働く(約束 1)。
/// 書いていないリポジトリで何も変えないことは、いまも成功する
#[test]
fn only_repositories_that_say_so_are_guarded() {
    let g = Gate::new();
    let dir = &g.l.core.dir;
    let none = new_repo(&dir.join("none"), None);
    let here = new_repo(&dir.join("here"), Some("big = \"here\"\n"));
    let empty = new_repo(&dir.join("empty"), Some("# big = \"github\"\n"));
    // 根でないフォルダに置いたもの
    let deep = new_repo(&dir.join("deep"), None);
    mark(&deep.join("crates/x"), Some("big = \"github\"\n"));
    let bare = dir.join("bare");
    std::fs::create_dir(&bare).unwrap();
    for at in [&none, &here, &empty, &deep, &deep.join("crates/x"), &bare] {
        for (line, real) in
            [("cargo test", "cargo"), ("cargo test --test core -- a b", "cargo"), ("nix flake check", "nix")]
        {
            g.passes(at, line, real, &words(line));
        }
        let r = g.run_in(at, "nix develop --max-jobs 1 -c cargo test", &[]);
        let calls = ["nix [develop] [--max-jobs] [1] [-c] [cargo] [test]", "dev-cargo [test]"];
        assert_eq!((r.code, r.real), (Some(REAL_CODE), calls.map(String::from).to_vec()), "{at:?}: {}", r.err);
    }
    assert!(g.records().is_empty(), "働かないリポジトリでは、記録も書かない: {:?}", g.records());

    // 根に書いてあれば、下のフォルダでも、worktree でも働く
    git_in(&g.repo, &["add", "."]);
    git_in(&g.repo, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-qm", "first"]);
    let tree = dir.join("tree");
    git_in(&g.repo, &["worktree", "add", "-q", "-b", "work", tree.to_str().unwrap()]);
    for at in [&g.repo.join("crates/x"), &tree] {
        for line in ["cargo test", "nix flake check"] {
            g.refused(g.run_in(at, line, &[("FAKE_CODE", "0")]), line, line);
        }
    }
}

/// claude でも codex でも働き、人のシェルでは働かない(約束 2)。人のシェルで何も変えないことは、いまも成功する
#[test]
fn only_agents_are_guarded() {
    Gate::of("codex").refuses("cargo test", "cargo test");
    let g = Gate::new();
    g.refuses("cargo test", "cargo test");
    let kept = g.records().len();
    // エージェントの中から開いた画面でも、人のペインの PATH には包みが残らない
    let o = g.l.cli_with(None, &["shell-setup"], &[("PATH", &g.env["PATH"])]);
    let pane: BTreeMap<String, String> = serde_json::from_str(&ok(&o)).unwrap();
    let plain = format!("{}:{}", g.l.core.dir.join("real").display(), plain_path());
    for path in [&pane["PATH"], &plain] {
        let mut c = clean("/bin/sh");
        c.args(["-c", "cargo test && nix flake check && nix develop -c cargo test"]).current_dir(&g.repo);
        c.env("PATH", path).env("GARENNE_DATA_DIR", g.l.core.data()).stdin(Stdio::null());
        assert_eq!(ok(&c.output().unwrap()), "[test]\n[flake]\n[check]\n[test]\n", "{path}");
    }
    assert_eq!(g.records().len(), kept, "人のテストは記録しない");
}

/// わけを書けば実行できる。空や空白だけなら止める(約束 7)
#[test]
fn a_reason_lets_a_big_test_run() {
    let g = Gate::new();
    for blank in ["", " ", " \t "] {
        for line in ["cargo test", "nix flake check", "nix develop -c cargo test"] {
            let r = g.run_in(&g.repo, line, &[("GARENNE_LOCAL_TESTS", blank), ("FAKE_CODE", "0")]);
            g.refused(r, line, line.trim_start_matches("nix develop -c "));
        }
    }
    g.passes(&g.repo, "GARENNE_LOCAL_TESTS='CI が使えない' cargo test --lib", "cargo", &["test", "--lib"]);
    g.passes(&g.repo, "GARENNE_LOCAL_TESTS='CI が使えない' nix flake check", "nix", &["flake", "check"]);
    for line in [
        "GARENNE_LOCAL_TESTS=x nix develop -c cargo test",
        "GARENNE_LOCAL_TESTS=x garenne queue run --weight heavy -- nix develop -c cargo test",
        "nix develop -c sh -c 'GARENNE_LOCAL_TESTS=x cargo test'",
    ] {
        let r = g.run(line);
        assert_eq!((r.code, r.out.as_str()), (Some(REAL_CODE), "[test]\n"), "`{line}`: {}", r.err);
        assert_eq!(r.tests(), ["dev-cargo [test]"], "`{line}`");
    }
}

/// 止めたもの・通したテスト・例外で通したものを、1行ずつ残す(約束 8)
#[test]
fn every_test_leaves_one_line() {
    let g = Gate::new();
    let now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
    let why = "Linux では \"再現\" しない";
    let from = now();
    for (line, did, cmd) in [
        ("cargo test --test core", "refused", "cargo test --test core"),
        ("nix flake check", "refused", "nix flake check"),
        ("nix develop -c cargo test --lib", "refused", "cargo test --lib"),
        ("cargo test --test core -- queue", "ran", "cargo test --test core -- queue"),
        ("nix develop -c cargo test queue", "ran", "cargo test queue"),
        ("GARENNE_LOCAL_TESTS=\"$WHY\" cargo test", "excused", "cargo test"),
        ("GARENNE_LOCAL_TESTS=\"$WHY\" nix flake check", "excused", "nix flake check"),
        ("GARENNE_LOCAL_TESTS=\"$WHY\" nix develop -c cargo test --lib", "excused", "cargo test --lib"),
    ] {
        let before = g.records().len();
        g.run_in(&g.repo, line, &[("WHY", why)]);
        let kept = g.records();
        assert_eq!(kept.len(), before + 1, "`{line}` は1行: {kept:?}");
        let last = kept.last().unwrap();
        assert_eq!(last["did"], did, "`{line}`: {last}");
        assert!(last["cmd"].as_str().unwrap().contains(cmd), "`{line}`: {last}");
        assert_eq!(last["why"].as_str(), (did == "excused").then_some(why), "`{line}`: {last}");
        assert!((from..=now()).contains(&last["at_ms"].as_u64().unwrap()), "`{line}`: {last}");
    }
    let before = g.records();
    for line in [
        "cargo check --tests",
        "cargo clippy",
        "cargo build",
        "cargo fmt",
        "nix build",
        "nix develop",
        "nix develop -c cargo build",
    ] {
        g.run(line);
        assert_eq!(g.records(), before, "`{line}` はテストでない");
    }
}

/// 包みのコマンドを知らない版の garenne に戻ったとき、garenne が無くなったときは、止めずに本物を動かす。記録を書けない
/// だけなら、止めるかどうかは変わらない(約束 9)
#[test]
fn a_broken_gate_does_not_stop_tests() {
    let g = Gate::new();
    g.refuses("cargo test", "cargo test");
    // 同じ名前のフォルダがあれば、だれが動かしても書けない
    let file = g.l.core.data().join("test-gate.jsonl");
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    g.passes(&g.repo, "cargo test queue", "cargo", &words("cargo test queue"));
    for line in ["cargo test", "nix flake check"] {
        let r = g.run(line);
        assert!(r.code != Some(0) && r.real.is_empty(), "`{line}`: {:?} {}", r.real, r.err);
    }
    std::fs::remove_dir(&file).unwrap();
    g.refuses("cargo test", "cargo test");

    let garenne = g.dir().join("garenne");
    for older in [Some(1), Some(2), None] {
        // 本物の garenne へのリンクなので、消してから置く
        std::fs::remove_file(&garenne).unwrap();
        if let Some(code) = older {
            script(&garenne, &format!("echo 知らない\necho 知らない >&2\nexit {code}\n"));
        }
        let env = [("GARENNE_BIN", garenne.to_str().unwrap())];
        for (line, out) in [
            ("cargo test", "[test]\n"),
            ("cargo test queue", "[test]\n[queue]\n"),
            ("nix flake check", "[flake]\n[check]\n"),
            ("nix develop -c cargo test", "[test]\n"),
        ] {
            let r = g.run_in(&g.repo, line, &env);
            assert_eq!((r.code, r.out.as_str()), (Some(REAL_CODE), out), "{older:?} `{line}`: {}", r.err);
            assert_eq!(r.tests().len(), 1, "{older:?} `{line}`: {:?}", r.real);
        }
    }
}

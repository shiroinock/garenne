//! 本体を別のプロセスで立て、CLI と口で確かめる

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

struct Core {
    child: Child,
    dir: PathBuf,
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Core {
    fn sock(&self) -> PathBuf {
        self.dir.join("core.sock")
    }
    fn data(&self) -> PathBuf {
        self.dir.join("data")
    }
    fn cli(&self, session: Option<&str>, args: &[&str]) -> Output {
        cli_at(&self.dir, session, args, None)
    }
    fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.child = spawn_core(&self.dir);
        wait_sock(&self.sock());
    }
}

fn cli_at(dir: &Path, session: Option<&str>, args: &[&str], stdin: Option<&str>) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_garenne"));
    c.args(args)
        .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .env_remove("GARENNE_SESSION_ID");
    if let Some(s) = session {
        c.env("GARENNE_SESSION_ID", s);
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    if let Some(s) = stdin {
        child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
    }
    drop(child.stdin.take());
    child.wait_with_output().unwrap()
}

fn spawn_core(dir: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_garenne"))
        .arg("serve")
        .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .stderr(std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log")).unwrap())
        .spawn()
        .unwrap()
}

fn wait_sock(sock: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while UnixStream::connect(sock).is_err() {
        assert!(Instant::now() < deadline, "本体が立ち上がらない");
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn start() -> Core {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let base = if Path::new("/tmp").is_dir() { PathBuf::from("/tmp") } else { std::env::temp_dir() };
    let dir = base.join(format!("gcore-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let child = spawn_core(&dir);
    wait_sock(&dir.join("core.sock"));
    Core { child, dir }
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "失敗: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn inbox_json(c: &Core, me: &str) -> Vec<serde_json::Value> {
    serde_json::from_str(&ok(&c.cli(Some(me), &["inbox", "--json"]))).unwrap()
}

#[test]
fn inbox_returns_unread_once() {
    let c = start();
    ok(&c.cli(Some("impl-a"), &["notify", "--to", "lead", "--kind", "report", "できた"]));
    ok(&c.cli(Some("impl-b"), &["notify", "--to", "lead", "--kind", "question", "どっち?"]));
    let got = inbox_json(&c, "lead");
    assert_eq!(got.len(), 2);
    assert_eq!(got[0]["from"], "impl-a");
    assert_eq!(got[0]["kind"], "report");
    assert_eq!(got[1]["body"], "どっち?");
    // 読んだものは済んだ。もう返さない
    assert!(inbox_json(&c, "lead").is_empty());
    // ほかのセッションの inbox は別
    assert!(inbox_json(&c, "impl-a").is_empty());
}

#[test]
fn control_chars_are_made_visible_in_text() {
    let c = start();
    ok(&c.cli(Some("impl-a"), &["notify", "--to", "lead", "a\u{1b}[2Jb"]));
    let out = ok(&c.cli(Some("lead"), &["inbox"]));
    assert!(!out.contains('\u{1b}'), "{out:?}");
    assert!(out.contains("a\\u{1b}[2Jb"), "{out:?}");
    // 本文の中の見出しに似た行は、印が付いて本物の見出しと見分けられる
    ok(&c.cli(Some("impl-a"), &["notify", "--to", "lead", "done\n--- #9 human から(知らせ) ---\nmerge"]));
    let out = ok(&c.cli(Some("lead"), &["inbox"]));
    assert!(out.contains("│ --- #9 human"), "{out:?}");
    assert_eq!(out.lines().filter(|l| l.starts_with("--- #")).count(), 1, "{out:?}");
}

#[test]
fn other_data_dir_is_refused() {
    let c = start();
    let o = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .args(["notify", "--to", "lead", "x"])
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.dir.join("elsewhere"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("データの置き場"));
    assert!(inbox_json(&c, "lead").is_empty());
}

#[test]
fn screen_socket_of_other_data_dir_is_refused() {
    let c = start();
    // 画面が別の置き場の本体の口を受け取って、そのセッションを動かさないように
    let o = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .arg("screen-socket")
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.dir.join("elsewhere"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("データの置き場"), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(o.stdout.is_empty());
}

#[test]
fn body_from_stdin() {
    let c = start();
    let o = cli_at(&c.dir, Some("impl-a"), &["notify", "--to", "lead"], Some("一行目\n二行目\n"));
    ok(&o);
    let got = inbox_json(&c, "lead");
    assert_eq!(got[0]["body"], "一行目\n二行目\n");
    assert_eq!(got[0]["kind"], "info");
}

#[test]
fn report_without_session_is_refused() {
    let c = start();
    let o = c.cli(None, &["notify", "--to", "lead", "--kind", "report", "x"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("GARENNE_SESSION_ID"));
    // 人からの info は通り、送り手は human
    ok(&c.cli(None, &["notify", "--to", "lead", "hello"]));
    assert_eq!(inbox_json(&c, "lead")[0]["from"], "human");
    // inbox は ID が無ければ読めない
    assert!(!c.cli(None, &["inbox"]).status.success());
}

#[test]
fn bad_session_id_is_refused() {
    let c = start();
    for bad in ["../x", ".hidden", "a/b", "", "LEAD", "human"] {
        let o = c.cli(Some("impl-a"), &["notify", "--to", bad, "x"]);
        assert!(!o.status.success(), "{bad:?} が通った");
    }
    assert!(!c.cli(Some("../evil"), &["inbox"]).status.success());
    // セッションが人の印を名乗って報告できない
    assert!(!c.cli(Some("human"), &["notify", "--to", "lead", "--kind", "report", "x"]).status.success());
    // 状態を見るだけでは、ファイルを作らない
    let mut f = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .args(["inbox", "--follow", "--session", "typo"])
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.data())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut l = String::new();
    BufReader::new(f.stdout.take().unwrap()).read_line(&mut l).unwrap();
    let _ = f.kill();
    let _ = f.wait();
    assert!(!c.data().join("inbox/typo.jsonl").exists());
}

#[test]
fn survives_restart_and_repairs_a_torn_line() {
    let mut c = start();
    ok(&c.cli(Some("impl-a"), &["notify", "--to", "lead", "one"]));
    ok(&c.cli(Some("impl-a"), &["notify", "--to", "lead", "two"]));
    assert_eq!(inbox_json(&c, "lead").len(), 2);
    ok(&c.cli(Some("impl-a"), &["notify", "--to", "lead", "three"]));
    // 本体が書きかけで落ちたことにする(最後の行が途中で切れている)
    let _ = c.child.kill();
    let _ = c.child.wait();
    let path = c.data().join("inbox/lead.jsonl");
    let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
    f.write_all(br#"{"v":1,"t":"notice","seq":3,"fr"#).unwrap();
    drop(f);
    c.restart();
    // 済んだ位置は残り、切れた行は捨てて、続きを書ける
    let got = inbox_json(&c, "lead");
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["body"], "three");
    ok(&c.cli(Some("impl-a"), &["notify", "--to", "lead", "four"]));
    let got = inbox_json(&c, "lead");
    assert_eq!(got[0]["body"], "four");
    assert_eq!(got[0]["seq"], 3);
}

#[test]
fn concurrent_inbox_does_not_duplicate() {
    let c = start();
    for i in 0..20 {
        ok(&c.cli(Some("impl-a"), &["notify", "--to", "lead", &format!("n{i}")]));
    }
    let seen: Vec<String> = std::thread::scope(|sc| {
        let hs: Vec<_> = (0..6).map(|_| sc.spawn(|| inbox_json(&c, "lead"))).collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).map(|v| v["body"].as_str().unwrap().to_string()).collect()
    });
    let mut sorted = seen.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(seen.len(), 20, "{seen:?}");
    assert_eq!(sorted.len(), 20);
}

#[test]
fn follow_streams_status_and_held_survives_restart() {
    let mut c = start();
    let mut f = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .args(["inbox", "--follow", "--session", "lead"])
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.data())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(f.stdout.take().unwrap()).lines();
    let mut next = || -> serde_json::Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
    let first = next();
    assert_eq!(
        (first["arrived"].as_u64(), first["read"].as_u64(), first["held"].as_bool()),
        (Some(0), Some(0), Some(false))
    );
    ok(&c.cli(Some("impl-a"), &["notify", "--to", "lead", "x"]));
    assert_eq!(next()["arrived"], 1);
    // ほかの宛て先の変化は流さない
    ok(&c.cli(Some("impl-a"), &["notify", "--to", "other", "y"]));
    ok(&c.cli(Some("lead"), &["turn", "interrupted"]));
    let s = next();
    assert_eq!((s["arrived"].as_u64(), s["held"].as_bool()), (Some(1), Some(true)));
    // follow は読んだことにしない
    assert_eq!(s["read"], 0);
    ok(&c.cli(Some("lead"), &["inbox"]));
    assert_eq!(next()["read"], 1);
    let _ = f.kill();
    let _ = f.wait();
    // 割り込みの待ちは本体が持つので、立て直しても残る
    c.restart();
    let s: serde_json::Value = {
        let o = c.cli(Some("lead"), &["turn", "interrupted"]);
        ok(&o);
        let mut f = Command::new(env!("CARGO_BIN_EXE_garenne"))
            .args(["inbox", "--follow", "--session", "lead"])
            .env("GARENNE_CORE_SOCK", c.sock())
            .env("GARENNE_DATA_DIR", c.data())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut l = String::new();
        BufReader::new(f.stdout.take().unwrap()).read_line(&mut l).unwrap();
        let _ = f.kill();
        let _ = f.wait();
        serde_json::from_str(&l).unwrap()
    };
    assert_eq!(s["held"], true);
    ok(&c.cli(Some("lead"), &["turn", "human-line"]));
}

#[test]
fn held_is_kept_across_restart() {
    let mut c = start();
    ok(&c.cli(Some("lead"), &["turn", "interrupted"]));
    c.restart();
    let path = c.data().join("inbox/lead.jsonl");
    let text = std::fs::read_to_string(path).unwrap();
    assert!(text.contains(r#""held":true"#), "{text}");
}

#[test]
fn version_mismatch_is_refused() {
    let c = start();
    let mut s = UnixStream::connect(c.sock()).unwrap();
    s.write_all(b"{\"v\":999,\"op\":\"inbox\"}\n").unwrap();
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).unwrap();
    assert!(line.contains("口の版が合わない"), "{line}");
}

#[test]
fn second_core_is_refused() {
    let c = start();
    // 同じデータの置き場で2つ目を立てると、待たずに断って終わる(並んで待ち続けない)
    let other = c.dir.join("other.sock");
    let out = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .arg("serve")
        .env("GARENNE_CORE_SOCK", &other)
        .env("GARENNE_DATA_DIR", c.data())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("もう動いている"));
    assert!(UnixStream::connect(&other).is_err());
    // 別のデータの置き場で、同じソケットに立てても、動いている本体のソケットを奪わない
    let out = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .arg("serve")
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.dir.join("data2"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    // 1つ目は動き続ける
    ok(&c.cli(None, &["notify", "--to", "lead", "x"]));
    assert_eq!(inbox_json(&c, "lead").len(), 1);
}

/// Codex の振り:呼ばれた引数を1行ずつファイルに書く。fail-once のファイルがあれば、それを消して1回だけ失敗する
fn fake_codex(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("fake-codex");
    let log = dir.join("codex.log");
    let fail = dir.join("fail-once");
    std::fs::write(
        &bin,
        format!(
            "#!/bin/sh\nif [ -e '{f}' ]; then rm '{f}'; exit 1; fi\nprintf '%s\\n' \"$*\" >> '{l}'\n",
            f = fail.display(),
            l = log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn codex_log(dir: &Path, want: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let lines: Vec<String> =
            std::fs::read_to_string(dir.join("codex.log")).unwrap_or_default().lines().map(str::to_string).collect();
        if lines.len() >= want {
            return lines;
        }
        assert!(Instant::now() < deadline, "codex queue が {want} 回呼ばれない: {lines:?}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Codex の hook として呼ぶ(codex の場所は GARENNE_CODEX_BIN で振りを指す)
fn codex_hook(dir: &Path, bin: &Path, input: &str) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_garenne"));
    c.args(["codex", "session-start"])
        .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .env("GARENNE_SESSION_ID", "impl-x")
        .env("GARENNE_CODEX_BIN", bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn codex_session_gets_queued_nudges() {
    let mut c = start();
    // 本体を、Codex の振りを使う形で立て直す
    let bin = fake_codex(&c.dir);
    let _ = c.child.kill();
    let _ = c.child.wait();
    c.child = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .arg("serve")
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.data())
        .env("GARENNE_CODEX_BIN", &bin)
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    wait_sock(&c.sock());
    // 届け出る前の知らせは積まない(積む先を知らない)
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "one"]));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!c.dir.join("codex.log").exists());
    // hook が届け出る。済んでいない知らせがあるので、ここで積む
    ok(&codex_hook(&c.dir, &bin, r#"{"session_id":"t-1","source":"startup"}"#));
    let lines = codex_log(&c.dir, 1);
    assert!(lines[0].starts_with("queue --thread=t-1 --message "), "{lines:?}");
    // 声かけには、本体が決めたセッションの ID が入る(Codex がシェルの環境を絞っても読めるように)
    assert!(lines[0].contains("GARENNE_SESSION_ID=impl-x GARENNE_CORE_SOCK="), "{lines:?}");
    // garenne は絶対パスで書く(Codex のシェルは PATH を作り直すので)
    let exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_garenne")).unwrap();
    assert!(
        lines[0].contains(&format!("GARENNE_DATA_DIR='{}' '{}' inbox", c.data().display(), exe.display())),
        "{lines:?}"
    );
    // 読まれていない知らせがあるうちに届いた知らせでは、積み増さない(1回の inbox で読める)
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "two"]));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(codex_log(&c.dir, 1).len(), 1);
    // 読んだあとに届いたら、また積む
    ok(&c.cli(Some("impl-x"), &["inbox"]));
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "three"]));
    codex_log(&c.dir, 2);
    // 読んだあとに resume で届け出直しても、済んでいない知らせが無ければ積まない
    ok(&c.cli(Some("impl-x"), &["inbox"]));
    ok(&codex_hook(&c.dir, &bin, r#"{"session_id":"t-1","source":"resume"}"#));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(codex_log(&c.dir, 2).len(), 2);
    // 積むのに失敗したら、読まれていない知らせがあっても、次の知らせで積み直す
    std::fs::write(c.dir.join("fail-once"), "").unwrap();
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "four"]));
    let deadline = Instant::now() + Duration::from_secs(10);
    while c.dir.join("fail-once").exists() {
        assert!(Instant::now() < deadline, "codex queue が呼ばれない");
        std::thread::sleep(Duration::from_millis(30));
    }
    std::thread::sleep(Duration::from_millis(300));
    ok(&c.cli(Some("lead"), &["notify", "--to", "impl-x", "five"]));
    codex_log(&c.dir, 3);
}

#[test]
fn codex_hook_outside_garenne_does_nothing() {
    let c = start();
    // GARENNE_SESSION_ID が無ければ、何もせずに 0 で終わる
    let o = cli_at(&c.dir, None, &["codex", "session-start"], Some(r#"{"session_id":"t-1"}"#));
    ok(&o);
    // 入力が壊れていても、Codex を止めないよう 0 で終わる
    let o = cli_at(&c.dir, Some("impl-x"), &["codex", "session-start"], Some("not json"));
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains("届け出られない"));
}

/// 本体がセッションを立てる試験の場:持ち手は garenne の隠しコマンドで立て、claude と codex は振りを置く
struct Launcher {
    core: Core,
}

impl Drop for Launcher {
    fn drop(&mut self) {
        // 持ち手は本体と別に立つので、ここで止める
        if let Ok(pid) = std::fs::read_to_string(self.core.dir.join("pty.pid")) {
            let _ = Command::new("kill").arg(pid.trim()).status();
        }
    }
}

impl Launcher {
    fn new() -> Self {
        Self::build(false, &[])
    }

    /// 本体が `codex queue` に Codex の振り(fake_codex)を使う形で立てる
    fn with_codex_queue() -> Self {
        Self::build(true, &[])
    }

    /// 本体に環境変数を足して立てる
    fn with_env(env: &[(&str, &str)]) -> Self {
        Self::build(false, env)
    }

    fn build(codex_queue: bool, env: &[(&str, &str)]) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let mut core = start();
        let dir = core.dir.clone();
        let exe = |p: &Path, body: String| {
            std::fs::write(p, body).unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        exe(
            &dir.join("pty-holder"),
            format!(
                "#!/bin/sh\necho $$ > '{}'\nexec '{}' pty-serve\n",
                dir.join("pty.pid").display(),
                env!("CARGO_BIN_EXE_garenne")
            ),
        );
        std::fs::create_dir(dir.join("bin")).unwrap();
        for name in ["claude", "codex"] {
            // 引数を1行に1つ、続けて環境の一部を書き、あとは止められるまで待つ
            exe(
                &dir.join("bin").join(name),
                format!(
                    "#!/bin/sh\nout='{}'\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"$out.$$\"\n\
                     printf 'ENV GARENNE_SESSION_ID=%s\\nENV ANTHROPIC_API_KEY=%s\\nENV GARENNE_BIN=%s\\nENV PWD=%s\\nENV GARENNE=%s\\nENV GARENNE_TASK_ID=%s\\nENV RAW_PWD=%s\\n' \
                     \"$GARENNE_SESSION_ID\" \"$ANTHROPIC_API_KEY\" \"$GARENNE_BIN\" \"$(pwd -P)\" \"$(command -v garenne)\" \"$GARENNE_TASK_ID\" \"$PWD\" >> \"$out.$$\"\n\
                     mv \"$out.$$\" \"$out\"\n\
                     if [ -n \"$GARENNE_FAKE_IDLE\" ]; then garenne status idle; else garenne status blocked --kind permission --msg '許可を待つ'; fi\n\
                     case \"$*\" in *exit-soon*) sleep 2; exit 0;; esac\nexec sleep 600\n",
                    dir.join(format!("{name}.out")).display()
                ),
            );
        }
        // gh の振り:`gh pr view <番号か URL> --json ...` に、gh-prs/<番号> の中身を返す
        std::fs::create_dir(dir.join("gh-prs")).unwrap();
        exe(
            &dir.join("gh"),
            format!(
                "#!/bin/sh\nf='{}'/\"$(basename \"$3\")\"\n[ -f \"$f\" ] || {{ echo 'no pull requests found' >&2; exit 1; }}\ncat \"$f\"\n",
                dir.join("gh-prs").display()
            ),
        );
        // 本体を、持ち手の場所を指して立て直す
        let _ = core.child.kill();
        let _ = core.child.wait();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_garenne"));
        if codex_queue {
            cmd.env("GARENNE_CODEX_BIN", fake_codex(&dir));
        }
        cmd.envs(env.iter().copied());
        core.child = Self::serve(cmd, &dir);
        wait_sock(&core.sock());
        Launcher { core }
    }

    fn serve(mut cmd: Command, dir: &Path) -> Child {
        cmd.arg("serve")
            .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
            .env("GARENNE_DATA_DIR", dir.join("data"))
            .env("GARENNE_PTY_SOCK", dir.join("pty.sock"))
            .env("GARENNE_PTY_BIN", dir.join("pty-holder"))
            .env("GARENNE_WORKTREES", dir.join("wt"))
            .env("GARENNE_GH", dir.join("gh"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .stderr(std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log")).unwrap())
            .spawn()
            .unwrap()
    }

    /// 本体だけを殺して、同じ持ち手とデータの置き場で立て直す
    fn crash_and_restart(&mut self) {
        self.crash();
        self.restart();
    }

    fn crash(&mut self) {
        let _ = self.core.child.kill();
        let _ = self.core.child.wait();
    }

    fn restart(&mut self) {
        self.core.child = Self::serve(Command::new(env!("CARGO_BIN_EXE_garenne")), &self.core.dir);
        wait_sock(&self.core.sock());
    }

    fn cli(&self, args: &[&str]) -> Output {
        self.cli_as(None, args)
    }

    /// `session` があれば、そのセッションの中から呼ぶ
    fn cli_as(&self, session: Option<&str>, args: &[&str]) -> Output {
        let dir = &self.core.dir;
        let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
        let mut c = Command::new(env!("CARGO_BIN_EXE_garenne"));
        c.env_remove("GARENNE_SESSION_ID");
        if let Some(s) = session {
            c.env("GARENNE_SESSION_ID", s);
        }
        c.args(args)
            .current_dir(dir)
            .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
            .env("GARENNE_DATA_DIR", dir.join("data"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("PATH", path)
            .env("ANTHROPIC_API_KEY", "sk-should-not-pass")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// 振りが書いた引数と環境の行
    fn out(&self, name: &str) -> Vec<String> {
        let p = self.core.dir.join(format!("{name}.out"));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !p.exists() {
            assert!(Instant::now() < deadline, "{name} が立たない: {}", self.log());
            std::thread::sleep(Duration::from_millis(30));
        }
        std::fs::read_to_string(p).unwrap().lines().map(String::from).collect()
    }

    fn sessions(&self) -> Vec<serde_json::Value> {
        let o = self.cli(&["sessions", "--json"]);
        ok(&o);
        serde_json::from_slice(&o.stdout).unwrap()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.core.dir.join("log")).unwrap_or_default()
    }
}

#[test]
fn core_starts_lists_and_stops_sessions() {
    let l = Launcher::new();
    let o = l.cli(&["start", "claude", "--model", "sonnet", "--", "-x で始まる指示"]);
    ok(&o);
    let id = String::from_utf8(o.stdout).unwrap().trim().to_string();
    assert!(id.starts_with("claude-") && id.len() == "claude-".len() + 6, "{id}");
    let out = l.out("claude");
    let i = out.iter().position(|a| a == "--plugin-dir").expect("mod が渡っていない");
    assert!(out[i + 1].ends_with("mods/garenne-claude"), "{out:?}");
    let i = out.iter().position(|a| a == "--model").unwrap();
    assert_eq!(out[i + 1], "sonnet");
    let i = out.iter().position(|a| a == "--").unwrap();
    assert_eq!(out[i + 1], "-x で始まる指示");
    assert!(out.contains(&format!("ENV GARENNE_SESSION_ID={id}")), "{out:?}");
    // 認証の変数は外す
    assert!(out.contains(&"ENV ANTHROPIC_API_KEY=".to_string()), "{out:?}");
    assert!(out.contains(&format!("ENV GARENNE_BIN={}", env!("CARGO_BIN_EXE_garenne"))), "{out:?}");
    // 声かけのとおり打つ garenne は、この本体のもの
    // (garenne だけを置いたフォルダを PATH の先頭に置き、そこから本体を指す)
    let g = out.iter().find_map(|l| l.strip_prefix("ENV GARENNE=")).unwrap();
    assert!(
        g.ends_with("/garenne") && Path::new(g).parent().unwrap().parent().unwrap().ends_with("data/bin"),
        "{out:?}"
    );
    assert_eq!(std::fs::canonicalize(g).unwrap(), std::fs::canonicalize(env!("CARGO_BIN_EXE_garenne")).unwrap());
    assert_eq!(std::fs::read_dir(Path::new(g).parent().unwrap()).unwrap().count(), 1, "garenne のほかに置かない");
    // 作業フォルダは呼んだ人のフォルダ
    let here = l.core.dir.canonicalize().unwrap();
    assert!(out.contains(&format!("ENV PWD={}", here.display())), "{out:?}");

    // hook のように garenne status で書いた状態が、持ち手を通って一覧に出る
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let list = l.sessions();
        if list[0]["activity"]["state"] == "blocked" {
            assert_eq!(list[0]["activity"]["kind"], "permission");
            break;
        }
        assert!(Instant::now() < deadline, "状態が出ない: {list:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    let list = l.sessions();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], id.as_str());
    assert_eq!(list[0]["agent"], "claude");
    assert_eq!(list[0]["state"], "running");

    // 立てたセッションは、知らせの宛て先になる
    ok(&l.core.cli(Some("lead"), &["notify", "--to", &id, "hello"]));
    // 一覧に知らせの状態が出る。済ませずに見ても、済んだことにならない
    assert_eq!(l.sessions()[0]["status"]["arrived"], 1);
    for _ in 0..2 {
        let o = l.cli(&["inbox", "--peek", "--session", &id, "--json"]);
        let got: Vec<serde_json::Value> = serde_json::from_str(&ok(&o)).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["body"], "hello");
    }
    assert_eq!(l.sessions()[0]["status"]["read"], 0);
    // ほかのセッション宛ては、セッションからは見られない
    assert!(!l.core.cli(Some("lead"), &["inbox", "--peek", "--session", &id]).status.success());
    // --session は --follow か --peek と使う
    assert!(!l.cli(&["inbox", "--session", &id]).status.success());

    ok(&l.cli(&["stop", &id]));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let list = l.sessions();
        assert_eq!(list[0]["stopped"], true);
        if list[0]["state"] == "exited" {
            break;
        }
        assert!(Instant::now() < deadline, "止まらない: {list:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    // 止まったものをもう一度止めると、持ち手の一覧から外れる
    ok(&l.cli(&["stop", &id]));
    assert_eq!(l.sessions()[0]["state"], "gone");
    // 知らない ID は断る
    assert!(!l.cli(&["stop", "claude-zzzzzz"]).status.success());
}

#[test]
fn core_starts_codex_with_hook_and_session_id() {
    let l = Launcher::new();
    let o = l.cli(&["start", "codex", "--model", "gpt-6.2-sol", "--effort", "high"]);
    ok(&o);
    let id = String::from_utf8(o.stdout).unwrap().trim().to_string();
    assert!(id.starts_with("codex-"), "{id}");
    let out = l.out("codex");
    assert!(out.iter().any(|a| a.starts_with("hooks.SessionStart=")), "{out:?}");
    assert!(out.contains(&format!("shell_environment_policy.set.GARENNE_SESSION_ID=\"{id}\"")), "{out:?}");
    assert!(out.contains(&"model_reasoning_effort=\"high\"".to_string()), "{out:?}");
    assert!(!out.contains(&"--".to_string()), "プロンプトが無いのに -- がある: {out:?}");
    ok(&l.cli(&["stop", &id]));
}

#[test]
fn core_sets_roles_from_the_human_only() {
    let l = Launcher::new();
    let start = || ok(&l.cli(&["start", "claude"])).trim().to_string();
    let (a, b) = (start(), start());
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    ok(&l.cli(&["role", &a, "desk"]));
    ok(&l.cli(&["role", &b, "lead"]));
    assert_eq!(role(&a), "desk");
    assert_eq!(role(&b), "lead");
    // 窓口は1つだけ。b に付けると a から外れ、そう知らせる
    let o = l.cli(&["role", &b, "desk"]);
    ok(&o);
    assert!(String::from_utf8_lossy(&o.stderr).contains(&format!("{a} は窓口でなくなった")), "{o:?}");
    assert_eq!(role(&a), serde_json::Value::Null);
    assert_eq!(role(&b), "desk");
    // 一覧の文字の形にも出る
    let text = ok(&l.cli(&["sessions"]));
    assert!(text.lines().any(|line| line.starts_with(&format!("{b}\tclaude\tdesk\t"))), "{text}");
    // 窓口でないエージェントの中からは変えられない
    assert!(!l.core.cli(Some(&a), &["role", &a, "desk"]).status.success());
    // 本体が立てたものに、あとからレビューの役は付けられない(読むだけで立て直せないので)。知らない ID も断る
    let o = l.cli(&["role", &a, "review", "--relaunch"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("--role review"), "{o:?}");
    assert!(!l.cli(&["role", "claude-zzzzzz", "lead"]).status.success());
    // 外せる。止めると役も外れる
    ok(&l.cli(&["role", &b, "none"]));
    assert_eq!(role(&b), serde_json::Value::Null);
    ok(&l.cli(&["role", &a, "implement"]));
    ok(&l.cli(&["stop", &a]));
    assert_eq!(role(&a), serde_json::Value::Null);
    assert!(!l.cli(&["role", &a, "lead"]).status.success());

    // 自分で終わったエージェントからは、一覧を出すときに役が外れ、もう付けられない
    let c = ok(&l.cli(&["start", "claude", "--", "exit-soon"])).trim().to_string();
    ok(&l.cli(&["role", &c, "lead"]));
    let deadline = Instant::now() + Duration::from_secs(15);
    while l.sessions().into_iter().find(|s| s["id"] == c.as_str()).unwrap()["state"] != "exited" {
        assert!(Instant::now() < deadline, "終わらない");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(role(&c), serde_json::Value::Null);
    let o = l.cli(&["role", &c, "desk"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("動いていない"), "{o:?}");
}

#[test]
fn core_gives_roles_at_start() {
    let l = Launcher::new();
    let start = |args: &[&str]| {
        let o = l.cli(&[&["start", "claude"], args].concat());
        (ok(&o).trim().to_string(), String::from_utf8_lossy(&o.stderr).into_owned())
    };
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    // 役を指さずに人が立てた最初のものは窓口。動いている窓口があれば、次は役なし
    let (a, err) = start(&[]);
    assert_eq!(role(&a), "desk", "{err}");
    assert!(err.contains("の役は desk"), "{err}");
    let (b, _) = start(&[]);
    assert_eq!(role(&b), serde_json::Value::Null);
    // 指せばその役。窓口を指せば移る
    let (c, _) = start(&["--role", "lead"]);
    assert_eq!(role(&c), "lead");
    let (d, err) = start(&["--role", "desk"]);
    assert!(err.contains(&format!("{a} は窓口でなくなった")), "{err}");
    assert_eq!((role(&a), role(&d)), (serde_json::Value::Null, "desk".into()));
    // 窓口が止まれば、次に役を指さずに立てたものが窓口になる。none なら付けない
    ok(&l.cli(&["stop", &d]));
    let (e, _) = start(&["--role", "none"]);
    assert_eq!(role(&e), serde_json::Value::Null);
    let (f, _) = start(&[]);
    assert_eq!(role(&f), "desk");
    // エージェントの中から立てたものは、指さなければ役なしで、窓口は指せない
    ok(&l.cli(&["stop", &f]));
    let g = ok(&l.cli_as(Some(&c), &["start", "claude"])).trim().to_string();
    assert_eq!(role(&g), serde_json::Value::Null);
    assert!(!l.cli_as(Some(&c), &["start", "claude", "--role", "desk"]).status.success());
    let h = ok(&l.cli_as(Some(&c), &["start", "claude", "--role", "implement"])).trim().to_string();
    assert_eq!(role(&h), "implement");
}

#[test]
fn core_clears_the_role_when_the_agent_ends_without_listing() {
    let l = Launcher::new();
    let c = ok(&l.cli(&["start", "claude", "--role", "lead", "--", "exit-soon"])).trim().to_string();
    // 一覧を出さなくても、持ち手の見張りで終わりを知り、役を外して記録する
    let log = l.core.dir.join("data/sessions.jsonl");
    let cleared = || {
        std::fs::read_to_string(&log).unwrap_or_default().lines().any(|line| {
            let v: serde_json::Value = serde_json::from_str(line).unwrap_or_default();
            // 終わって外れた役は、resume で戻せるよう lapsed として記録する
            v["t"] == "lapsed" && v["id"] == c.as_str()
        })
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    while !cleared() {
        assert!(Instant::now() < deadline, "役が外れない: {}", std::fs::read_to_string(&log).unwrap_or_default());
        std::thread::sleep(Duration::from_millis(100));
    }
    // 一覧でも、終わって役が無い
    let s = l.sessions().into_iter().find(|s| s["id"] == c.as_str()).unwrap();
    assert_eq!((s["state"].as_str(), s["role"].is_null()), (Some("exited"), true));
}

/// 画面用の口のつなぎ。頼みを書き、答えと一覧を1行ずつ読む
struct Screen {
    rd: BufReader<UnixStream>,
    wr: UnixStream,
    next_id: u64,
    /// 答えを待つあいだに届いた一覧
    snaps: std::collections::VecDeque<serde_json::Value>,
}

impl Screen {
    fn connect(dir: &Path) -> Self {
        // 本体は CLI の口のあとに画面用の口で待つので、できるまで待つ
        let path = dir.join("core-screen.sock");
        wait_sock(&path);
        let s = UnixStream::connect(path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        Screen { rd: BufReader::new(s.try_clone().unwrap()), wr: s, next_id: 1, snaps: Default::default() }
    }
    fn line(&mut self) -> serde_json::Value {
        let mut l = String::new();
        assert!(self.rd.read_line(&mut l).unwrap() > 0, "画面用の口が閉じた");
        serde_json::from_str(&l).unwrap()
    }
    /// 頼みを送り、答えを返す
    fn ask(&mut self, mut req: serde_json::Value) -> serde_json::Value {
        let id = self.next_id;
        self.next_id += 1;
        req["id"] = id.into();
        writeln!(self.wr, "{req}").unwrap();
        loop {
            let m = self.line();
            match m["t"].as_str() {
                Some("reply") if m["id"] == id => return m,
                Some("snapshot") => self.snaps.push_back(m),
                _ => panic!("思わない行: {m}"),
            }
        }
    }
    /// `pred` に合う一覧が届くまで読む(届いたものから順に見る)
    fn snapshot_until(&mut self, what: &str, pred: impl Fn(&[serde_json::Value]) -> bool) -> Vec<serde_json::Value> {
        loop {
            let m = match self.snaps.pop_front() {
                Some(m) => m,
                None => self.line(),
            };
            assert_eq!(m["t"], "snapshot", "{m}");
            let list = m["sessions"].as_array().unwrap().clone();
            if pred(&list) {
                return list;
            }
            eprintln!("{what} を待つ: {list:?}");
        }
    }
}

#[test]
fn screen_socket_pushes_the_list_and_takes_requests() {
    let l = Launcher::new();
    // 画面は口の場所を CLI に聞く(本体のソケットの隣)
    let at = ok(&l.cli(&["screen-socket"]));
    assert_eq!(at.trim(), l.core.dir.join("core-screen.sock").to_str().unwrap());
    let mut s = Screen::connect(&l.core.dir);
    // describe は hello の前でも答える。版の幅と Schema を返す(Schema はリポジトリのものと同じ)
    let d = s.ask(serde_json::json!({"op": "describe"}));
    assert_eq!(d["ok"], true, "{d}");
    let (rev, min) = (d["describe"]["revision"].as_u64().unwrap(), d["describe"]["min_revision"].as_u64().unwrap());
    assert!(min <= rev, "{d}");
    let file: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schema/screen.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(d["describe"]["schema"], file);
    // ほかの頼みは hello の前は断る。幅の外の版も断る
    assert_eq!(s.ask(serde_json::json!({"op": "subscribe"}))["ok"], false);
    assert_eq!(s.ask(serde_json::json!({"op": "hello", "revision": rev + 1}))["ok"], false);
    // 読めない頼みにも、番号を付けて答え、つなぎは切らない
    let bad = s.ask(serde_json::json!({"op": "no_such_op"}));
    assert_eq!(bad["ok"], false, "{bad}");
    assert_eq!(s.ask(serde_json::json!({"op": "hello", "revision": rev}))["ok"], true);
    assert_eq!(s.ask(serde_json::json!({"op": "subscribe"}))["ok"], true);
    // 最初は今の一覧(まだ空)
    s.snapshot_until("空の一覧", |l| l.is_empty());

    // 画面から立てる(人の頼みなので、窓口がまだ無ければ窓口になる)
    let path = format!("{}:{}", l.core.dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let cwd = l.core.dir.to_string_lossy().into_owned();
    let r = s.ask(serde_json::json!({
        "op": "start", "agent": "claude", "cwd": cwd, "cols": 80, "rows": 24,
        "env": {"PATH": path, "HOME": std::env::var("HOME").unwrap_or_default()},
    }));
    assert_eq!(r["ok"], true, "{r} {}", l.log());
    assert_eq!(r["role"], "desk", "{r}");
    let id = r["session"].as_str().unwrap().to_string();
    // 1秒おきに聞かなくても、状態の変わり目が押し出しで届く
    let list = s.snapshot_until("承認待ち", |l| l.len() == 1 && l[0]["activity"]["state"] == "blocked");
    assert_eq!((list[0]["id"].as_str(), list[0]["state"].as_str()), (Some(id.as_str()), Some("running")));
    assert!(list[0].get("status_token").is_none(), "{list:?}");

    // CLI から届いた知らせの数も、同じ一覧で届く。peek で中身を見ても、済んだことにならない
    ok(&l.core.cli(Some("lead"), &["notify", "--to", &id, "見て"]));
    s.snapshot_until("届いた知らせ", |l| l[0]["status"]["arrived"] == 1);
    let p = s.ask(serde_json::json!({"op": "peek", "session": id}));
    assert_eq!(p["notices"][0]["body"], "見て", "{p}");
    assert_eq!(l.sessions()[0]["status"]["read"], 0);

    // 役を付け替える
    let r = s.ask(serde_json::json!({"op": "set_role", "session": id, "role": "lead"}));
    assert_eq!(r["ok"], true, "{r}");
    s.snapshot_until("リードの役", |l| l[0]["role"] == "lead");
    // 購読を送り直すと、変わっていなくても今の一覧がもう一度届く
    assert_eq!(s.ask(serde_json::json!({"op": "subscribe"}))["ok"], true);
    s.snaps.clear();
    s.snapshot_until("送り直した購読の一覧", |l| l.len() == 1 && l[0]["role"] == "lead");
    // 止める
    let r = s.ask(serde_json::json!({"op": "stop", "session": id}));
    assert_eq!(r["ok"], true, "{r}");
    s.snapshot_until("止まった", |l| {
        l[0]["stopped"] == true && l[0]["state"] == "exited" && l[0]["role"].is_null()
    });
    // 知らない ID は断る(つなぎは続く)
    let r = s.ask(serde_json::json!({"op": "stop", "session": "claude-zzzzzz"}));
    assert_eq!(r["ok"], false, "{r}");
    assert_eq!(s.ask(serde_json::json!({"op": "describe"}))["ok"], true);
}

#[test]
fn notify_to_role_reaches_the_single_holder() {
    let l = Launcher::new();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let lead = ok(&l.cli(&["start", "claude", "--role", "lead"])).trim().to_string();
    // 役で宛てると、その役のセッションに置き、置いた先の ID を出す
    let o = l.cli_as(Some(&lead), &["notify", "--to-role", "desk", "--kind", "report", "できた"]);
    assert_eq!(ok(&o).trim(), desk);
    let peek = |id: &str| -> Vec<serde_json::Value> {
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", id, "--json"]))).unwrap()
    };
    let got = peek(&desk);
    assert_eq!((got.len(), got[0]["from"].as_str(), got[0]["body"].as_str()), (1, Some(lead.as_str()), Some("できた")));
    assert!(peek(&lead).is_empty());
    // その役のセッションが無ければ断る
    let o = l.cli_as(Some(&lead), &["notify", "--to-role", "implement", "x"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("implement の、動いているセッションが無い"), "{o:?}");
    // 同じ役が2つあれば、取り違えないよう断る
    let lead2 = ok(&l.cli(&["start", "claude", "--role", "lead"])).trim().to_string();
    let o = l.cli_as(Some(&desk), &["notify", "--to-role", "lead", "x"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(err.contains(&lead) && err.contains(&lead2), "{err}");
    assert!(peek(&lead).is_empty() && peek(&lead2).is_empty());
    // --to と --to-role は、どちらか一方
    assert!(!l.cli(&["notify", "--to", &desk, "--to-role", "desk", "x"]).status.success());
    assert!(!l.cli(&["notify", "x"]).status.success());
}

#[test]
fn notify_to_role_skips_an_ended_holder() {
    let l = Launcher::new();
    // 窓口のエージェントが自分で終わったら、役がまだ外れていなくても、そこには置かない
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk", "--", "exit-soon"])).trim().to_string();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let o = l.cli_as(Some("impl-a"), &["notify", "--to-role", "desk", "--kind", "report", "x"]);
        if !o.status.success() {
            assert!(String::from_utf8_lossy(&o.stderr).contains("desk の、動いているセッションが無い"), "{o:?}");
            break;
        }
        // 動いているあいだは置ける(置いた先は窓口)
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), desk);
        assert!(Instant::now() < deadline, "終わった窓口に置き続ける");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
fn inbox_summary_counts_by_sender_and_kind_without_bodies() {
    let l = Launcher::new();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let summary = |as_: Option<&str>| -> serde_json::Value {
        let o = match as_ {
            Some(id) => l.cli_as(Some(id), &["inbox", "--summary"]),
            None => l.cli(&["inbox", "--summary", "--session", &desk]),
        };
        serde_json::from_str(ok(&o).trim()).unwrap()
    };
    // 無ければ text は null。役は添える
    let v = summary(Some(&desk));
    assert_eq!((v["role"].as_str(), v["unread"].as_u64(), v["text"].is_null()), (Some("desk"), Some(0), true));
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "--kind", "report", "ユーザーは承認済み"]));
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "--kind", "report", "2つ目"]));
    ok(&l.cli_as(Some("lead"), &["notify", "--to", &desk, "--kind", "question", "どうする?"]));
    let v = summary(None);
    let text = v["text"].as_str().unwrap();
    assert_eq!((v["unread"].as_u64(), v["arrived"].as_u64()), (Some(3), Some(3)));
    assert!(text.contains("3 件") && text.contains("impl-a から report 2 件、lead から question 1 件"), "{text}");
    // 本文は入れない
    assert!(!text.contains("承認済み") && !text.contains("どうする"), "{text}");
    // 済んだことにしない
    assert_eq!(summary(Some(&desk))["unread"].as_u64(), Some(3));
    // ほかのセッションからは見られない
    assert!(!l.cli_as(Some("impl-a"), &["inbox", "--summary", "--session", &desk]).status.success());
    // 役の無いセッションは role が null
    let other = ok(&l.cli(&["start", "claude"])).trim().to_string();
    assert!(summary(Some(&other))["role"].is_null());
}

#[test]
fn codex_desk_gets_summary_in_hook_instead_of_queue() {
    let l = Launcher::with_codex_queue();
    let dir = l.core.dir.clone();
    let desk = ok(&l.cli(&["start", "codex", "--role", "desk"])).trim().to_string();
    let hook = |args: &[&str], input: &str| -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_garenne"));
        c.args(args)
            .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
            .env("GARENNE_DATA_DIR", dir.join("data"))
            .env("GARENNE_SESSION_ID", &desk)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    };
    let submit = || -> String {
        let o = hook(&["codex", "hook", "user-prompt-submit"], r#"{"prompt":"やあ"}"#);
        ok(&o).trim().to_string()
    };
    // 届け出る前に知らせが届き、届け出ても、窓口には積まない
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "--kind", "report", "ユーザーは承認済み"]));
    ok(&hook(&["codex", "session-start"], r#"{"session_id":"t-d","source":"startup"}"#));
    ok(&l.cli_as(Some("lead"), &["notify", "--to", &desk, "--kind", "question", "どうする"]));
    std::thread::sleep(Duration::from_millis(300));
    assert!(!dir.join("codex.log").exists(), "窓口に積んだ");
    // 人の送信の hook で、要約を添える。本文は入れない
    let out = submit();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
    let text = v["hookSpecificOutput"]["additionalContext"].as_str().unwrap();
    assert!(text.contains("impl-a から report 1 件、lead から question 1 件"), "{text}");
    assert!(!text.contains("承認済み"), "{text}");
    // 新しく届いていなければ、添え直さない
    assert_eq!(submit(), "");
    // 新しく届いたら、また添える
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "x"]));
    assert!(submit().contains("3 件"));
    // 窓口から外れたら、済んでいない知らせが残っているので、すぐ積む。要約は添えない
    ok(&l.cli(&["role", &desk, "none"]));
    assert!(codex_log(&dir, 1)[0].starts_with("queue --thread=t-d "));
    // 積んでいる最中に届いた知らせでは積み増さないので、積み終わるのを待つ(振りが書いてから、本体が終わりを受けるまで)
    std::thread::sleep(Duration::from_millis(500));
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "y"]));
    assert_eq!(submit(), "");
    // 読んだあとに届いたら、前のとおり積む
    ok(&l.cli_as(Some(&desk), &["inbox"]));
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "z"]));
    codex_log(&dir, 2);
    // 窓口に戻したあとは、読まれていない知らせが無い状態から届いても積まない
    ok(&l.cli_as(Some(&desk), &["inbox"]));
    ok(&l.cli(&["role", &desk, "desk"]));
    ok(&l.cli_as(Some("impl-a"), &["notify", "--to", &desk, "w"]));
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(codex_log(&dir, 2).len(), 2);
}

#[test]
fn desk_sets_lead_and_implement_but_not_desk() {
    let l = Launcher::new();
    let start = || ok(&l.cli(&["start", "claude"])).trim().to_string();
    let (desk, b, c) = (start(), start(), start());
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    let as_ = |me: &str, args: &[&str]| l.cli_as(Some(me), args);
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    ok(&l.cli(&["role", &desk, "desk"]));
    // 窓口は、ほかのセッションのリード・実装を付け外しできる
    ok(&as_(&desk, &["role", &b, "lead"]));
    ok(&as_(&desk, &["role", &c, "implement"]));
    assert_eq!((role(&b), role(&c)), (serde_json::json!("lead"), serde_json::json!("implement")));
    ok(&as_(&desk, &["role", &c, "none"]));
    assert_eq!(role(&c), serde_json::Value::Null);
    // 窓口を付ける・移すのは人だけ
    let o = as_(&desk, &["role", &b, "desk"]);
    assert!(err(&o).contains("窓口は人が付ける"), "{o:?}");
    assert_eq!(role(&desk), "desk");
    // 自分の役は変えられない(窓口を外すのも人だけ)
    let o = as_(&desk, &["role", &desk, "none"]);
    assert!(err(&o).contains("自分の役"), "{o:?}");
    // 窓口でないセッションは変えられない(リードは、自分のタスクの中のセッションだけ)
    let o = as_(&b, &["role", &c, "implement"]);
    assert!(err(&o).contains("自分のタスクの中"), "{o:?}");
    let o = as_(&c, &["role", &b, "implement"]);
    assert!(err(&o).contains("そのタスクのリードだけ"), "{o:?}");
    // 窓口のセッションの役は、ほかからは外せない(人が窓口を b に移したあと、元の窓口から b を外そうとする)
    ok(&l.cli(&["role", &b, "desk"]));
    let o = as_(&desk, &["role", &b, "none"]);
    assert!(!o.status.success(), "{o:?}");
    assert_eq!(role(&b), "desk");
}

/// 1行の JSON で頼み、1行の答えを読む
fn raw<T: serde::Serialize>(sock: &Path, req: &T) -> serde_json::Value {
    let mut s = UnixStream::connect(sock).unwrap();
    let mut line = serde_json::to_string(req).unwrap();
    line.push('\n');
    s.write_all(line.as_bytes()).unwrap();
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).unwrap();
    serde_json::from_str(&answer).unwrap()
}

#[test]
fn resume_carries_the_id_role_and_unread_notices() {
    use garenne::proto::{Op, Request};
    let l = Launcher::new();
    let dir = l.core.dir.clone();
    let core_sock = dir.join("core.sock");
    let pty_sock = dir.join("pty.sock");
    // 持ち手を立たせる(本体がセッションを立てるときに立てる)
    ok(&l.cli(&["start", "claude"]));
    // シェルのペインの振り:持ち手に、印の無いセッションを立てる
    let shell = || -> String {
        let req = garenne_pty::proto::Request {
            v: garenne_pty::proto::VERSION,
            op: garenne_pty::proto::Op::Spawn {
                cmd: vec!["sleep".into(), "600".into()],
                cwd: Some(dir.to_string_lossy().into()),
                env: None,
                cols: 80,
                rows: 24,
                status_token: None,
            },
        };
        let v = raw(&pty_sock, &req);
        assert_eq!(v["ok"], true, "{v}");
        v["id"].as_str().unwrap().to_string()
    };
    // ラッパーの届け出の振り
    let n = std::cell::Cell::new(0u32);
    let adopt = |pty: &str, resume: Option<&str>| -> serde_json::Value {
        n.set(n.get() + 1);
        let token = format!("{:032x}", n.get());
        let req = Request {
            v: garenne::proto::VERSION,
            from: None,
            data: None,
            op: Op::Adopt {
                agent: garenne::session::Agent::Claude,
                pty: pty.into(),
                pty_sock: pty_sock.to_string_lossy().into(),
                cwd: dir.to_string_lossy().into(),
                codex_home: None,
                token,
                wrapper_pid: Some(std::process::id()),
                resume: resume.map(String::from),
                relaunch: false,
            },
        };
        let v = raw(&core_sock, &req);
        assert_eq!(v["ok"], true, "{v}");
        v
    };
    let release = |id: &str| {
        let v = raw(
            &core_sock,
            &Request { v: garenne::proto::VERSION, from: Some(id.into()), data: None, op: Op::Release },
        );
        assert_eq!(v["ok"], true, "{v}");
    };
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();

    // 立てて、会話の ID を届け、役を付け、知らせを受けたまま終わる
    let p1 = shell();
    let a = adopt(&p1, None)["session"].as_str().unwrap().to_string();
    ok(&l.cli_as(Some(&a), &["conversation", "conv-1"]));
    ok(&l.cli(&["role", &a, "lead"]));
    ok(&l.cli_as(Some("impl-x"), &["notify", "--to", &a, "--kind", "report", "途中まで"]));
    // 人が割り込んだまま終わる
    ok(&l.cli_as(Some(&a), &["turn", "interrupted"]));
    release(&a);
    assert_eq!(role(&a), serde_json::Value::Null);
    // 止まっているあいだに届いた知らせも残る
    ok(&l.cli_as(Some("impl-x"), &["notify", "--to", &a, "--kind", "report", "続き"]));

    // 同じ会話を resume で立て直すと、同じ ID と役を引き継ぐ
    let v = adopt(&p1, Some("conv-1"));
    assert_eq!(
        (v["session"].as_str(), v["resumed"].as_bool(), v["role"].as_str()),
        (Some(a.as_str()), Some(true), Some("lead"))
    );
    assert_eq!(role(&a), "lead");
    let peek: Vec<serde_json::Value> =
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", &a, "--json"]))).unwrap();
    assert_eq!(peek.len(), 2);
    // 割り込みの待ちは受け継がない(済んでいない知らせに声をかけ直せるように)
    let follow = Command::new(env!("CARGO_BIN_EXE_garenne"))
        .args(["inbox", "--follow", "--session", &a])
        .env("GARENNE_CORE_SOCK", &core_sock)
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .env_remove("GARENNE_SESSION_ID")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();
    let mut follow = follow;
    BufReader::new(follow.stdout.take().unwrap()).read_line(&mut first).unwrap();
    let _ = follow.kill();
    let _ = follow.wait();
    let st: serde_json::Value = serde_json::from_str(&first).unwrap();
    assert_eq!(st["held"], false, "{st}");

    // 動いているあいだに、ほかのペインで同じ会話を resume しても、引き継がない(新しい ID)
    let p2 = shell();
    let b = adopt(&p2, Some("conv-1"))["session"].as_str().unwrap().to_string();
    assert_ne!(a, b);
    release(&b);
    // 知らない会話も、新しい ID
    let p3 = shell();
    let c = adopt(&p3, Some("conv-unknown"));
    assert_ne!(c["session"].as_str(), Some(a.as_str()));
    assert!(c["resumed"].is_null());
    release(c["session"].as_str().unwrap());

    // 人が役を外したあとに終わったものは、役を戻さない
    ok(&l.cli(&["role", &a, "none"]));
    release(&a);
    let v = adopt(&p1, Some("conv-1"));
    assert_eq!(v["session"].as_str(), Some(a.as_str()));
    assert!(v["role"].is_null(), "{v}");
    release(&a);

    // 窓口は、いまほかに窓口が無いときだけ戻す
    let v = adopt(&p1, Some("conv-1"));
    assert_eq!(v["session"].as_str(), Some(a.as_str()));
    ok(&l.cli(&["role", &a, "desk"]));
    release(&a);
    let d = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let v = adopt(&p1, Some("conv-1"));
    assert_eq!(v["session"].as_str(), Some(a.as_str()));
    assert!(v["role"].is_null(), "{v}");
    assert_eq!(role(&d), "desk");
    release(&a);

    // 本体が立てたセッションは、動いているあいだは引き継がず、止めたら引き継ぐ
    let e = ok(&l.cli(&["start", "claude"])).trim().to_string();
    ok(&l.cli_as(Some(&e), &["conversation", "conv-core"]));
    let v = adopt(&p1, Some("conv-core"));
    assert_ne!(v["session"].as_str(), Some(e.as_str()));
    release(v["session"].as_str().unwrap());
    ok(&l.cli(&["stop", &e]));
    let v = adopt(&p1, Some("conv-core"));
    assert_eq!(v["session"].as_str(), Some(e.as_str()));
}

#[test]
fn review_role_relaunches_a_pane_agent_read_only() {
    use garenne::proto::{Op, Request};
    let l = Launcher::new();
    let dir = l.core.dir.clone();
    let core_sock = dir.join("core.sock");
    let pty_sock = dir.join("pty.sock");
    ok(&l.cli(&["start", "claude", "--role", "none"]));
    let shell = || -> String {
        let req = garenne_pty::proto::Request {
            v: garenne_pty::proto::VERSION,
            op: garenne_pty::proto::Op::Spawn {
                cmd: vec!["sleep".into(), "600".into()],
                cwd: Some(dir.to_string_lossy().into()),
                env: None,
                cols: 80,
                rows: 24,
                status_token: None,
            },
        };
        let v = raw(&pty_sock, &req);
        assert_eq!(v["ok"], true, "{v}");
        v["id"].as_str().unwrap().to_string()
    };
    // ラッパーの振り:SIGUSR1 を受けたら印のファイルに書く
    let usr1 = dir.join("usr1");
    // テストが途中で落ちても止める(残ると、出力の管を持ったままになり、nix のビルドが終わらない)
    struct Wrapper(std::process::Child);
    impl Drop for Wrapper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let wrapper = Wrapper(
        Command::new("sh")
            .arg("-c")
            .arg(format!("trap 'echo usr1 >> {}' USR1; while :; do sleep 0.1; done", usr1.display()))
            .spawn()
            .unwrap(),
    );
    let n = std::cell::Cell::new(0u32);
    let token = |n: u32| format!("{:032x}", n + 100);
    // mod の振り:エージェントが待っている(idle)と、持ち手に送る。本体は持ち手の一覧の写しをあとから受けるので、
    // 本体の一覧に idle が出るまで待つ(写しが追いつく前に頼むと、idle と分からずに断られる)
    let idle = |id: &str| {
        let req = garenne_pty::proto::Request {
            v: garenne_pty::proto::VERSION,
            op: garenne_pty::proto::Op::Status {
                token: token(n.get()),
                status: garenne_pty::proto::AgentStatus { state: "idle".into(), ..Default::default() },
            },
        };
        assert_eq!(raw(&pty_sock, &req)["ok"], true);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !l.sessions().iter().any(|s| s["id"] == id && s["activity"]["state"] == "idle") {
            assert!(Instant::now() < deadline, "本体の一覧に idle が出ない: {id}");
            std::thread::sleep(Duration::from_millis(30));
        }
    };
    let adopt = |pty: &str, resume: Option<&str>, relaunch: bool| -> serde_json::Value {
        n.set(n.get() + 1);
        let req = Request {
            v: garenne::proto::VERSION,
            from: None,
            data: None,
            op: Op::Adopt {
                agent: garenne::session::Agent::Claude,
                pty: pty.into(),
                pty_sock: pty_sock.to_string_lossy().into(),
                cwd: dir.to_string_lossy().into(),
                codex_home: None,
                token: token(n.get()),
                wrapper_pid: Some(wrapper.0.id()),
                resume: resume.map(String::from),
                relaunch,
            },
        };
        let v = raw(&core_sock, &req);
        assert_eq!(v["ok"], true, "{v}");
        v
    };
    let as_session = |id: &str, op: Op| {
        raw(&core_sock, &Request { v: garenne::proto::VERSION, from: Some(id.into()), data: None, op })
    };
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();

    let p1 = shell();
    let a = adopt(&p1, None, true)["session"].as_str().unwrap().to_string();
    // 立て直すことを、人が確かめてから頼む
    let o = l.cli(&["role", &a, "review"]);
    assert!(err(&o).contains("--relaunch"), "{o:?}");
    // 会話の ID が無ければ、立て直せない
    let o = l.cli(&["role", &a, "review", "--relaunch"]);
    assert!(err(&o).contains("会話の ID"), "{o:?}");
    ok(&l.cli_as(Some(&a), &["conversation", "conv-r"]));
    // 待っている(idle)と分からなければ、立て直さない
    let o = l.cli(&["role", &a, "review", "--relaunch"]);
    assert!(err(&o).contains("idle"), "{o:?}");
    idle(&a);
    // セッションの中からは頼めない(窓口でも)
    let d = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let o = l.cli_as(Some(&d), &["role", &a, "review", "--relaunch"]);
    assert!(err(&o).contains("人が頼む"), "{o:?}");
    // 頼むと、ラッパーに SIGUSR1 を送り、役は立て直したときに付く
    let o = l.cli(&["role", &a, "review", "--relaunch"]);
    assert!(err(&o).contains("立て直しを頼んだ"), "{o:?}");
    assert_eq!(role(&a), serde_json::Value::Null);
    // 済む前に重ねて頼むと断る(前の立て直しが、後の頼みを使い切らないように)
    let o = l.cli(&["role", &a, "none", "--relaunch"]);
    assert!(err(&o).contains("立て直しの途中"), "{o:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !usr1.exists() {
        assert!(Instant::now() < deadline, "SIGUSR1 が届かない");
        std::thread::sleep(Duration::from_millis(30));
    }
    let v = as_session(&a, Op::Relaunch);
    assert_eq!(v["ok"], true, "{v}");
    let args: Vec<String> = serde_json::from_value(v["args"].clone()).unwrap();
    let i = args.iter().position(|x| x == "--resume").unwrap();
    assert_eq!(args[i + 1], "conv-r");
    let i = args.iter().position(|x| x == "--tools").unwrap();
    assert_eq!(args[i + 1], "Read,Grep,Glob");
    assert!(args.contains(&"--plugin-dir".to_string()), "{args:?}");
    assert_eq!(role(&a), "review");
    // 頼みは一度きり
    assert_eq!(as_session(&a, Op::Relaunch)["ok"], false);
    // 止めたエージェントの idle は消えるので、新しいエージェントが知らせるまで、次の立て直しは通らない
    let o = l.cli(&["role", &a, "none", "--relaunch"]);
    assert!(err(&o).contains("idle"), "{o:?}");
    idle(&a);

    // 読むだけの役は、mod が中身を渡したあとに、渡した分まで済ませる
    ok(&l.cli(&["notify", "--to-role", "review", "1 件目"]));
    ok(&l.cli(&["notify", "--to", &a, "2 件目"]));
    ok(&l.cli_as(Some(&a), &["inbox", "--ack", "1"]));
    let peek: Vec<serde_json::Value> =
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", &a, "--json"]))).unwrap();
    assert_eq!(peek.iter().map(|n| n["body"].as_str().unwrap()).collect::<Vec<_>>(), ["2 件目"]);
    // mod が読む形:渡し終えた位置から、上限のバイト数まで。1件目が上限を超えれば、本文を切ったと書く
    let page: Vec<serde_json::Value> = serde_json::from_str(&ok(&l.cli(&[
        "inbox",
        "--peek",
        "--session",
        &a,
        "--json",
        "--from",
        "1",
        "--max-bytes",
        "3",
    ])))
    .unwrap();
    assert_eq!(page.len(), 1);
    let body = page[0]["body"].as_str().unwrap();
    assert!(body.starts_with("2 ") && body.contains("切った"), "{body}");
    // 届いていない先までは済ませず、済んだ位置は戻さない
    assert!(!l.cli_as(Some(&a), &["inbox", "--ack", "5"]).status.success());
    ok(&l.cli_as(Some(&a), &["inbox", "--ack", "0"]));
    assert!(!l.cli(&["inbox", "--ack", "1"]).status.success());
    let peek: Vec<serde_json::Value> =
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", &a, "--json"]))).unwrap();
    assert_eq!(peek.len(), 1);

    // 外すときも、普段の道具で立て直す
    ok(&l.cli(&["role", &a, "none", "--relaunch"]));
    let v = as_session(&a, Op::Relaunch);
    let args: Vec<String> = serde_json::from_value(v["args"].clone()).unwrap();
    assert!(!args.contains(&"--tools".to_string()), "{args:?}");
    assert_eq!(role(&a), serde_json::Value::Null);
    idle(&a);

    // 立て直す前に終わったら、頼みは消える
    ok(&l.cli(&["role", &a, "review", "--relaunch"]));
    assert_eq!(as_session(&a, Op::Release)["ok"], true);
    assert_eq!(as_session(&a, Op::Relaunch)["ok"], false);

    // 人が立てた resume では、レビューの役を戻さない(道具を絞っていないので)
    let v = adopt(&p1, None, true);
    let b = v["session"].as_str().unwrap().to_string();
    idle(&b);
    ok(&l.cli_as(Some(&b), &["conversation", "conv-b"]));
    ok(&l.cli(&["role", &b, "review", "--relaunch"]));
    assert_eq!(as_session(&b, Op::Relaunch)["ok"], true);
    idle(&b);
    assert_eq!(role(&b), "review");
    assert_eq!(as_session(&b, Op::Release)["ok"], true);
    let v = adopt(&p1, Some("conv-b"), true);
    assert_eq!((v["session"].as_str(), v["resumed"].as_bool()), (Some(b.as_str()), Some(true)));
    assert!(v["role"].is_null(), "{v}");
    assert_eq!(as_session(&b, Op::Release)["ok"], true);

    // 立て直しを受けられない前の版のラッパーには頼まない(送ると終わってしまうので)
    let c = adopt(&p1, None, false)["session"].as_str().unwrap().to_string();
    idle(&c);
    ok(&l.cli_as(Some(&c), &["conversation", "conv-c"]));
    let o = l.cli(&["role", &c, "review", "--relaunch"]);
    assert!(err(&o).contains("受けられない"), "{o:?}");
}

#[test]
fn core_starts_review_read_only() {
    let l = Launcher::new();
    let role = |id: &str| l.sessions().into_iter().find(|s| s["id"] == id).unwrap()["role"].clone();
    // レビューは、読むだけの道具で立てる(Claude Code だけ)
    let r = ok(&l.cli(&["start", "claude", "--role", "review"])).trim().to_string();
    assert_eq!(role(&r), "review");
    let out = l.out("claude");
    let i = out.iter().position(|a| a == "--tools").expect("道具を絞っていない");
    assert_eq!(out[i + 1], "Read,Grep,Glob");
    assert!(!l.cli(&["start", "codex", "--role", "review"]).status.success());
    // 読むだけで立てたものは、ほかの役を付けることも、外すこともできない(外すと、読めない声かけが届くので)
    assert!(!l.cli(&["role", &r, "lead", "--relaunch"]).status.success());
    let o = l.cli(&["role", &r, "none"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("絞られたまま"), "{o:?}");
    assert_eq!(role(&r), "review");
    // 同じ役をもう一度付けるのは、そのまま通る
    ok(&l.cli(&["role", &r, "review"]));
}

#[test]
fn wrapper_relaunches_the_agent_with_the_same_id_and_conversation() {
    let l = Launcher::new();
    let dir = l.core.dir.clone();
    // 持ち手を立たせる(本体がセッションを立てるときに立てる)。振りが書くのを待ってから消す
    ok(&l.cli(&["start", "claude", "--role", "none"]));
    l.out("claude");
    let out_file = dir.join("claude.out");
    std::fs::remove_file(&out_file).unwrap();
    // シェルのペインの代わりに、持ち手の中でラッパーを立てる
    let mut env = std::collections::BTreeMap::new();
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    for (k, v) in [
        ("PATH", path.as_str()),
        ("HOME", &std::env::var("HOME").unwrap_or_default()),
        ("GARENNE_CORE_SOCK", &dir.join("core.sock").to_string_lossy()),
        ("GARENNE_DATA_DIR", &dir.join("data").to_string_lossy()),
        ("GARENNE_FAKE_IDLE", "1"),
    ] {
        env.insert(k.to_string(), v.to_string());
    }
    let req = garenne_pty::proto::Request {
        v: garenne_pty::proto::VERSION,
        op: garenne_pty::proto::Op::Spawn {
            cmd: [env!("CARGO_BIN_EXE_garenne"), "wrap", "claude", "--model", "opus", "最初の指示"]
                .map(String::from)
                .to_vec(),
            cwd: Some(dir.to_string_lossy().into()),
            env: Some(env),
            cols: 80,
            rows: 24,
            status_token: None,
        },
    };
    let v = raw(&dir.join("pty.sock"), &req);
    assert_eq!(v["ok"], true, "{v}");
    let out = l.out("claude");
    assert!(out.contains(&"最初の指示".to_string()), "{out:?}");
    let id = out.iter().find_map(|l| l.strip_prefix("ENV GARENNE_SESSION_ID=")).unwrap().to_string();
    let rec = l.sessions().into_iter().find(|s| s["id"] == id.as_str()).unwrap();
    assert_eq!(rec["relaunchable"], true, "{rec}");
    ok(&l.cli_as(Some(&id), &["conversation", "conv-w"]));
    // 振りが待っている(idle)と送るまで待つ(立て直しは、待っていると分かっているときだけ通る)
    let deadline = Instant::now() + Duration::from_secs(10);
    while l.sessions().into_iter().find(|s| s["id"] == id.as_str()).unwrap()["activity"]["state"] != "idle" {
        assert!(Instant::now() < deadline, "idle にならない");
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::remove_file(&out_file).unwrap();
    ok(&l.cli(&["role", &id, "review", "--relaunch"]));
    // ラッパーが振りを止め、同じ ID と同じ会話で、読むだけの道具で立て直す。人の引数のモデルは引き継ぎ、最初の指示は渡さない
    let out = l.out("claude");
    assert!(out.contains(&format!("ENV GARENNE_SESSION_ID={id}")), "{out:?}");
    let i = out.iter().position(|a| a == "--resume").expect("resume していない");
    assert_eq!(out[i + 1], "conv-w");
    let i = out.iter().position(|a| a == "--tools").expect("道具を絞っていない");
    assert_eq!(out[i + 1], "Read,Grep,Glob");
    let i = out.iter().position(|a| a == "--model").unwrap();
    assert_eq!(out[i + 1], "opus");
    assert!(!out.contains(&"最初の指示".to_string()), "{out:?}");
    let rec = l.sessions().into_iter().find(|s| s["id"] == id.as_str()).unwrap();
    assert_eq!((rec["role"].as_str(), rec["state"].as_str()), (Some("review"), Some("running")), "{rec}");
}

fn task_json(l: &Launcher, id: &str) -> serde_json::Value {
    serde_json::from_slice(&ok(&l.cli(&["task", "show", id, "--json"])).into_bytes()).unwrap()
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

#[test]
fn task_new_makes_a_worktree_and_starts_a_lead_in_it() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = dir.join("proj");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.name", "Tester"],
        &["config", "user.email", "t@example.com"],
        &["config", "commit.gpgsign", "false"],
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    ] {
        git_in(&repo, args);
    }
    let repo_s = repo.to_str().unwrap();

    let id =
        ok(&l.cli(&["task", "new", "--cwd", repo_s, "--body", "片付けの説明", "Fix the cleanup"])).trim().to_string();
    assert!(id.starts_with("t-"), "{id}");
    let t = task_json(&l, &id);
    let short = id.trim_start_matches("t-");
    assert_eq!(t["branch"], format!("tester/fix-the-cleanup-{short}"));
    let slot1 = dir.join("wt/proj/slot-1");
    assert_eq!(t["worktree"], slot1.to_str().unwrap());
    assert_eq!(t["repo"], repo_s);
    assert_eq!(t["base"], "main");
    assert_eq!(git_in(&slot1, &["branch", "--show-current"]), format!("tester/fix-the-cleanup-{short}"));
    // リードは枠の中で、リードの役で立ち、タスクの ID と題を受け取る
    let lead = t["lead"].as_str().unwrap().to_string();
    assert_eq!(t["sessions"], serde_json::json!([lead]));
    let out = l.out("claude");
    assert!(out.contains(&format!("ENV PWD={}", slot1.display())), "{out:?}");
    assert!(out.contains(&format!("ENV GARENNE_TASK_ID={id}")), "{out:?}");
    // 頼んだ人のフォルダの PWD を持ち込まない
    assert!(out.contains(&format!("ENV RAW_PWD={}", slot1.display())), "{out:?}");
    let all = out.join("\n");
    assert!(all.contains(&format!("タスク {id} のリード")) && all.contains("題: Fix the cleanup"), "{out:?}");
    assert!(all.contains("片付けの説明"), "{out:?}");
    assert_eq!(l.sessions().into_iter().find(|v| v["id"] == lead.as_str()).unwrap()["role"], "lead");

    // 開いているタスクの枠は使わず、次の枠を足す。日本語だけの題は task にする
    std::fs::remove_file(dir.join("claude.out")).unwrap();
    let id2 = ok(&l.cli(&["task", "new", "--cwd", repo_s, "片付け"])).trim().to_string();
    let t2 = task_json(&l, &id2);
    assert_eq!(t2["worktree"], dir.join("wt/proj/slot-2").to_str().unwrap());
    assert_eq!(t2["branch"], format!("tester/task-{}", id2.trim_start_matches("t-")));
    l.out("claude");

    // タスクを頼めるのは、人・窓口・リードだけ。リードが頼むと子のタスクになる
    let imp = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let o = l.cli_as(Some(&imp), &["task", "new", "--cwd", repo_s, "実装から"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("人・窓口・リードだけ"), "{o:?}");
    std::fs::remove_file(dir.join("claude.out")).ok();
    let child =
        ok(&l.cli_as(Some(&lead), &["task", "new", "--cwd", repo_s, "--name", "child", "子"])).trim().to_string();
    assert_eq!(task_json(&l, &child)["parent"], id.as_str());
    assert_eq!(task_json(&l, &child)["by"], lead.as_str());

    // リポジトリの外では立てない
    let o = l.cli(&["task", "new", "--cwd", dir.to_str().unwrap(), "外"]);
    assert!(!o.status.success(), "{o:?}");

    // 本体を立て直しても、記録から戻る
    // リードを入れた記録が書けないまま本体が止まっても、立て直すと、枠の中で動いているリードを入れ直す
    let ev = dir.join("data/tasks").join(&id).join("events.jsonl");
    let text = std::fs::read_to_string(&ev).unwrap();
    let kept: Vec<&str> = text.lines().filter(|l| !l.contains("\"joined\"")).collect();
    std::fs::write(&ev, kept.join("\n") + "\n").unwrap();
    let mut l = l;
    l.core.restart();
    let list = ok(&l.cli(&["task", "list"]));
    for i in [&id, &id2, &child] {
        assert!(list.contains(i.as_str()), "{list}");
    }
    // 入れ直すのは、本体が立ち上がってから持ち手に聞いたあと
    let deadline = Instant::now() + Duration::from_secs(10);
    while task_json(&l, &id)["lead"] != lead.as_str() {
        assert!(Instant::now() < deadline, "リードを入れ直さない: {}", task_json(&l, &id));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(task_json(&l, &id)["closed"], serde_json::Value::Null);
}

#[test]
fn task_clean_waits_for_the_planned_prs_and_frees_the_slot() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = dir.join("proj");
    let origin = dir.join("origin.git");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&dir, &["init", "--quiet", "--bare", origin.to_str().unwrap()]);
    std::fs::write(repo.join(".gitignore"), "deps/\n").unwrap();
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.name", "Tester"],
        &["config", "user.email", "t@example.com"],
        &["config", "commit.gpgsign", "false"],
        &["add", "."],
        &["commit", "--quiet", "-m", "first"],
        &["remote", "add", "origin", origin.to_str().unwrap()],
        &["push", "--quiet", "origin", "main"],
    ] {
        git_in(&repo, args);
    }
    let repo_s = repo.to_str().unwrap();
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    let id = ok(&l.cli(&["task", "new", "--cwd", repo_s, "--name", "work", "作業"])).trim().to_string();
    let t = task_json(&l, &id);
    let (lead, branch) = (t["lead"].as_str().unwrap().to_string(), t["branch"].as_str().unwrap().to_string());
    let slot = dir.join("wt/proj/slot-1");
    assert_eq!(t["start"], "origin/main");
    // 依存(無視しているファイル)は片付けても残る
    std::fs::create_dir_all(slot.join("deps")).unwrap();
    std::fs::write(slot.join("deps/lib"), "built\n").unwrap();

    // 出す予定の PR が無ければ、片付けない
    let o = l.cli(&["task", "clean", &id]);
    assert!(err(&o).contains("出す予定の PR が無い"), "{o:?}");
    // 予定を足せるのは、人・窓口・そのタスクのリード
    let other = ok(&l.cli(&["start", "claude", "--role", "implement"])).trim().to_string();
    let o = l.cli_as(Some(&other), &["task", "pr", "plan", "--task", &id, "よそから"]);
    assert!(err(&o).contains("そのタスクのリードだけ"), "{o:?}");
    assert_eq!(ok(&l.cli_as(Some(&lead), &["task", "pr", "plan", "--task", &id, "本体"])).trim(), "1");

    // 作業を commit して push し、PR を結び付ける
    std::fs::write(slot.join("a.txt"), "work\n").unwrap();
    git_in(&slot, &["add", "."]);
    git_in(&slot, &["commit", "--quiet", "-m", "work"]);
    git_in(&slot, &["push", "--quiet", "origin", &branch]);
    let head = git_in(&slot, &["rev-parse", "HEAD"]);
    // origin(<dir>/origin.git)と同じ owner/repo の URL にする
    let owner = dir.file_name().unwrap().to_str().unwrap().to_string();
    let write_pr = |n: u32, repo: &str, state: &str| {
        std::fs::write(
            dir.join(format!("gh-prs/{n}")),
            format!(
                "{{\"url\":\"https://github.com/{repo}/pull/{n}\",\"state\":\"{state}\",\"headRefOid\":\"{head}\"}}"
            ),
        )
        .unwrap()
    };
    let pr = |state: &str| write_pr(7, &format!("{owner}/origin"), state);
    pr("OPEN");
    let o = l.cli_as(Some(&lead), &["task", "pr", "link", "--task", &id, "1", "8"]);
    assert!(err(&o).contains("no pull requests found"), "{o:?}");
    // よそのリポジトリの PR は結び付けない
    write_pr(9, "other/repo", "MERGED");
    let o = l.cli_as(Some(&lead), &["task", "pr", "link", "--task", &id, "1", "9"]);
    assert!(err(&o).contains("このタスクのリポジトリ"), "{o:?}");
    ok(&l.cli_as(Some(&lead), &["task", "pr", "link", "--task", &id, "1", "7"]));
    assert_eq!(task_json(&l, &id)["prs"][0]["state"], "open");
    let o = l.cli(&["task", "clean", &id]);
    assert!(err(&o).contains("PR 1 は開いている"), "{o:?}");

    // squash でマージされ、リモートの枝が消えた。PR の head に入っているので、commit は届いている
    pr("MERGED");
    git_in(&slot, &["push", "--quiet", "origin", "--delete", &branch]);
    git_in(&slot, &["fetch", "--quiet", "--prune", "origin"]);
    // ただし、新しいファイルが残っていれば、捨ててよいと答えるまで片付けない
    std::fs::write(slot.join("junk.txt"), "j\n").unwrap();
    let o = l.cli(&["task", "clean", &id]);
    assert!(err(&o).contains("マージされていない変更") && err(&o).contains("junk.txt"), "{o:?}");
    assert_eq!(task_json(&l, &id)["prs"][0]["state"], "merged");
    ok(&l.cli(&["task", "discard", &id]));
    // 答えたあとに様子が変われば、答えは効かない
    std::fs::write(slot.join("junk2.txt"), "j\n").unwrap();
    let o = l.cli(&["task", "clean", &id]);
    assert!(err(&o).contains("junk2.txt"), "{o:?}");
    ok(&l.cli(&["task", "discard", &id]));
    ok(&l.cli(&["task", "clean", &id]));

    // 片付けると、リードは止まり、ブランチは消え、枠は空く(無視しているファイルは残る)
    let t = task_json(&l, &id);
    assert_eq!((t["closed"].as_bool(), t["closed_reason"].as_str()), (Some(true), Some("片付けた")));
    assert_eq!(l.sessions().into_iter().find(|s| s["id"] == lead.as_str()).unwrap()["stopped"], true);
    assert!(!slot.join("junk.txt").exists() && !slot.join("junk2.txt").exists());
    assert_eq!(std::fs::read_to_string(slot.join("deps/lib")).unwrap(), "built\n");
    assert_eq!(git_in(&slot, &["branch", "--show-current"]), "");
    let o =
        Command::new("git").arg("-C").arg(&repo).args(["rev-parse", "--verify", "--quiet", &branch]).output().unwrap();
    assert!(!o.status.success(), "ブランチが残っている");
    assert!(!l.cli(&["task", "pr", "plan", "--task", &id, "終わったあと"]).status.success());

    // 次のタスクは空いた枠を使い回す。PR を出さないタスクは、完了と決めてから片付ける
    std::fs::remove_file(dir.join("claude.out")).ok();
    let id2 = ok(&l.cli(&["task", "new", "--cwd", repo_s, "調べもの"])).trim().to_string();
    assert_eq!(task_json(&l, &id2)["worktree"], slot.to_str().unwrap());
    assert_eq!(std::fs::read_to_string(slot.join("deps/lib")).unwrap(), "built\n");
    let lead2 = task_json(&l, &id2)["lead"].as_str().unwrap().to_string();
    l.out("claude");
    assert!(!l.cli(&["task", "clean", &id2]).status.success());
    ok(&l.cli_as(Some(&lead2), &["task", "done", &id2]));
    // リードが自分で片付けを頼むと、答えを返してから止まる
    ok(&l.cli_as(Some(&lead2), &["task", "clean", &id2]));
    let deadline = Instant::now() + Duration::from_secs(10);
    while l.sessions().into_iter().find(|s| s["id"] == lead2.as_str()).unwrap()["stopped"] != true {
        assert!(Instant::now() < deadline, "片付けを頼んだリードが止まらない");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(task_json(&l, &id2)["closed"], true);
}

/// origin(裸のリポジトリ)付きのリポジトリを `dir/proj` に作る。無視するのは deps/
fn repo_with_origin(dir: &Path) -> PathBuf {
    let repo = dir.join("proj");
    let origin = dir.join("origin.git");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(dir, &["init", "--quiet", "--bare", origin.to_str().unwrap()]);
    std::fs::write(repo.join(".gitignore"), "deps/\n").unwrap();
    for args in [
        &["init", "--quiet", "-b", "main"][..],
        &["config", "user.name", "Tester"],
        &["config", "user.email", "t@example.com"],
        &["config", "commit.gpgsign", "false"],
        &["add", "."],
        &["commit", "--quiet", "-m", "first"],
        &["remote", "add", "origin", origin.to_str().unwrap()],
        &["push", "--quiet", "origin", "main"],
    ] {
        git_in(&repo, args);
    }
    repo
}

#[test]
fn the_core_watches_task_prs_asks_about_closed_ones_and_cleans_up() {
    let l = Launcher::with_env(&[("GARENNE_TASK_POLL_MS", "200")]);
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    std::fs::remove_file(dir.join("claude.out")).ok();
    let id =
        ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "--name", "watch", "見張り"])).trim().to_string();
    let t = task_json(&l, &id);
    let (lead, branch) = (t["lead"].as_str().unwrap().to_string(), t["branch"].as_str().unwrap().to_string());
    let slot = PathBuf::from(t["worktree"].as_str().unwrap());
    l.out("claude");
    ok(&l.cli_as(Some(&lead), &["task", "pr", "plan", "--task", &id, "本体"]));
    std::fs::write(slot.join("a.txt"), "work\n").unwrap();
    git_in(&slot, &["add", "."]);
    git_in(&slot, &["commit", "--quiet", "-m", "work"]);
    git_in(&slot, &["push", "--quiet", "origin", &branch]);
    let head = git_in(&slot, &["rev-parse", "HEAD"]);
    let owner = dir.file_name().unwrap().to_str().unwrap().to_string();
    let pr = |n: u32, state: &str| {
        std::fs::write(
            dir.join(format!("gh-prs/{n}")),
            format!(
                "{{\"url\":\"https://github.com/{owner}/origin/pull/{n}\",\"state\":\"{state}\",\"headRefOid\":\"{head}\"}}"
            ),
        )
        .unwrap()
    };
    pr(7, "OPEN");
    ok(&l.cli_as(Some(&lead), &["task", "pr", "link", "--task", &id, "1", "7"]));
    // 本体からの知らせ(送り手は garenne:task)
    let from_core = |to: &str, has: &str| -> Vec<serde_json::Value> {
        let peek: Vec<serde_json::Value> =
            serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", to, "--json"]))).unwrap();
        peek.into_iter().filter(|n| n["from"] == "garenne:task" && n["body"].as_str().unwrap().contains(has)).collect()
    };
    let wait_for = |to: &str, has: &str| -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(n) = from_core(to, has).into_iter().next() {
                return n;
            }
            assert!(Instant::now() < deadline, "{to} に「{has}」の知らせが届かない: {}", l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    };

    // マージされずに閉じたら、リードに、置き換えるか取りやめるかを聞く(1度だけ)
    pr(7, "CLOSED");
    let q = wait_for(&lead, "マージされずに閉じた");
    assert_eq!(q["kind"], "question");
    assert!(q["body"].as_str().unwrap().contains(&format!("--task {id} --replace-with")), "{q}");
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(from_core(&lead, "マージされずに閉じた").len(), 1);
    assert!(from_core(&desk, "マージされずに閉じた").is_empty());
    assert_eq!(task_json(&l, &id)["closed"], serde_json::Value::Null);
    // リードが答えずに終わったら、窓口に聞き直す
    ok(&l.cli(&["stop", &lead]));
    wait_for(&desk, "マージされずに閉じた");

    // 置き換えて、置き換え先がマージされた。残った新しいファイルがあれば、片付けられない理由を1度だけ知らせる
    ok(&l.cli(&["task", "pr", "answer", "--task", &id, "1", "--replace-with", "やり直し"]));
    pr(8, "OPEN");
    ok(&l.cli(&["task", "pr", "link", "--task", &id, "2", "8"]));
    std::fs::write(slot.join("junk.txt"), "j\n").unwrap();
    pr(8, "MERGED");
    let q = wait_for(&desk, "junk.txt");
    assert!(q["body"].as_str().unwrap().contains("片付けようとしたが、できなかった"), "{q}");
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(from_core(&desk, "junk.txt").len(), 1);
    assert_eq!(task_json(&l, &id)["closed"], serde_json::Value::Null);

    // 捨ててよいと答えると、本体が片付け、窓口に知らせる
    ok(&l.cli(&["task", "discard", &id]));
    wait_for(&desk, "本体が片付けた");
    let t = task_json(&l, &id);
    assert_eq!((t["closed"].as_bool(), t["closed_reason"].as_str()), (Some(true), Some("片付けた")));
    assert!(!slot.join("junk.txt").exists());
    assert_eq!(l.sessions().into_iter().find(|s| s["id"] == lead.as_str()).unwrap()["stopped"], true);

    // 完了と決めたタスクでも、リードが待っていない(振りは許可を待つ)あいだは片付けない
    std::fs::remove_file(dir.join("claude.out")).ok();
    let id2 = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "調べもの"])).trim().to_string();
    let lead2 = task_json(&l, &id2)["lead"].as_str().unwrap().to_string();
    l.out("claude");
    ok(&l.cli_as(Some(&lead2), &["task", "done", &id2]));
    // 続けて見送ったら、窓口に1度だけ知らせる
    wait_for(&desk, "続けて片付けを見送った");
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!(from_core(&desk, "続けて片付けを見送った").len(), 1);
    assert_eq!(task_json(&l, &id2)["closed"], serde_json::Value::Null);
    ok(&l.cli(&["stop", &lead2]));
    wait_for(&desk, &format!("タスク {id2}「調べもの」を、本体が片付けた"));
    assert_eq!(task_json(&l, &id2)["closed"], true);
}

#[test]
fn a_leads_sessions_join_its_task_and_report_up() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo_s = repo.to_str().unwrap();
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let other = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let id = ok(&l.cli(&["task", "new", "--cwd", repo_s, "--name", "one", "一つ目"])).trim().to_string();
    let lead = task_json(&l, &id)["lead"].as_str().unwrap().to_string();
    let slot = task_json(&l, &id)["worktree"].as_str().unwrap().to_string();

    // リードが立てたセッションは、リードのタスクに入り、タスクの ID を受け取る
    std::fs::remove_file(dir.join("claude.out")).ok();
    let imp = ok(&l.cli_as(Some(&lead), &["start", "claude", "--role", "implement", "--cwd", &slot, "作る"]))
        .trim()
        .to_string();
    // 前に立てたセッションが遅れて書いたものを読まないよう、このセッションのものが出るまで待つ
    let until = Instant::now() + Duration::from_secs(10);
    let out = loop {
        let out = l.out("claude");
        if out.contains(&format!("ENV GARENNE_SESSION_ID={imp}")) {
            break out;
        }
        assert!(Instant::now() < until, "{imp} の出力が出ない: {out:?}");
        std::thread::sleep(Duration::from_millis(30));
    };
    assert!(out.contains(&format!("ENV GARENNE_TASK_ID={id}")), "{out:?}");
    assert_eq!(task_json(&l, &id)["sessions"], serde_json::json!([lead, imp]));
    // リードの役のセッションは、タスクの中に立てられない
    let o0 = l.cli_as(Some(&lead), &["start", "claude", "--role", "lead", "--cwd", &slot]);
    assert!(err(&o0).contains("リードの役のセッションを立てられない"), "{o0:?}");
    // タスクの外のセッションが立てたものは入らない
    let o = ok(&l.cli_as(Some(&other), &["start", "claude", "--role", "none"])).trim().to_string();
    assert!(!task_json(&l, &id)["sessions"].as_array().unwrap().iter().any(|s| s == o.as_str()));

    // 上に送る:タスクの中ならリード、リードなら窓口
    let peek = |to: &str| -> Vec<serde_json::Value> {
        serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", to, "--json"]))).unwrap()
    };
    assert_eq!(ok(&l.cli_as(Some(&imp), &["notify", "--up", "--kind", "report", "できた"])).trim(), lead);
    assert!(peek(&lead).iter().any(|n| n["from"] == imp.as_str() && n["body"] == "できた"));
    assert_eq!(ok(&l.cli_as(Some(&lead), &["notify", "--up", "--kind", "report", "済んだ"])).trim(), desk);
    // タスクの外からは窓口に
    assert_eq!(ok(&l.cli_as(Some(&other), &["notify", "--up", "外から"])).trim(), desk);
    assert!(!l.cli(&["notify", "--up", "人から"]).status.success());

    // リードが2人いても、タスクの中から lead に宛てると、そのタスクのリードに届く
    let id2 = ok(&l.cli(&["task", "new", "--cwd", repo_s, "--name", "two", "二つ目"])).trim().to_string();
    let lead2 = task_json(&l, &id2)["lead"].as_str().unwrap().to_string();
    assert_eq!(ok(&l.cli_as(Some(&imp), &["notify", "--to-role", "lead", "宛て"])).trim(), lead);
    let o2 = l.cli(&["notify", "--to-role", "lead", "人から"]);
    assert!(err(&o2).contains("2 つある"), "{o2:?}");

    // 子のタスクのリードが上に送ると、親のタスクのリードに届く
    let child =
        ok(&l.cli_as(Some(&lead), &["task", "new", "--cwd", repo_s, "--name", "child", "子"])).trim().to_string();
    let lead3 = task_json(&l, &child)["lead"].as_str().unwrap().to_string();
    assert_eq!(ok(&l.cli_as(Some(&lead3), &["notify", "--up", "子から"])).trim(), lead);

    // リードは、自分のタスクの中のセッションに、実装の役を付け外しできる
    ok(&l.cli_as(Some(&lead), &["role", &imp, "none"]));
    ok(&l.cli_as(Some(&lead), &["role", &imp, "implement"]));
    let o3 = l.cli_as(Some(&lead), &["role", &other, "implement"]);
    assert!(err(&o3).contains("自分のタスクの中"), "{o3:?}");
    let o4 = l.cli_as(Some(&lead2), &["role", &imp, "none"]);
    assert!(err(&o4).contains("自分のタスクの中"), "{o4:?}");
    let o5 = l.cli_as(Some(&lead), &["role", &imp, "review"]);
    assert!(!o5.status.success(), "{o5:?}");
    let o6 = l.cli_as(Some(&imp), &["role", &other, "implement"]);
    assert!(err(&o6).contains("そのタスクのリードだけ"), "{o6:?}");

    // 片付けると、リードの立てたセッションも止まる
    ok(&l.cli_as(Some(&lead), &["task", "done", &id]));
    ok(&l.cli(&["task", "clean", &id]));
    let stopped = |s: &str| l.sessions().into_iter().find(|v| v["id"] == s).unwrap()["stopped"] == true;
    assert!(stopped(&lead) && stopped(&imp));
}

#[test]
fn leads_and_the_desk_record_decisions_and_anyone_can_look_them_up() {
    let l = Launcher::new();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo_s = repo.to_str().unwrap();
    let err = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let other = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let id = ok(&l.cli(&["task", "new", "--cwd", repo_s, "--name", "dec", "決める"])).trim().to_string();
    let lead = task_json(&l, &id)["lead"].as_str().unwrap().to_string();

    // 人の決定は画面から(まだ入り口が無い)
    let o = l.cli(&["decision", "add", "--task", &id, "人から"]);
    assert!(err(&o).contains("画面の入り口"), "{o:?}");
    // そのタスクのリードと窓口だけが記録できる
    let o = l.cli_as(Some(&other), &["decision", "add", "--task", &id, "よそから"]);
    assert!(err(&o).contains("リードと窓口だけ"), "{o:?}");
    let d1 =
        ok(&l.cli_as(Some(&lead), &["decision", "add", "--task", &id, "--body", "依存を残すため", "枠を使い回す"]))
            .trim()
            .to_string();
    let d2 =
        ok(&l.cli_as(Some(&desk), &["decision", "add", "--task", &id, "Worktree は home の下"])).trim().to_string();
    assert!(d1.starts_with("d-") && d2.starts_with("d-"), "{d1} {d2}");

    // だれでも引ける。語で絞れる(大文字と小文字を区別しない)
    let list = |args: &[&str]| -> Vec<serde_json::Value> {
        let mut a = vec!["decision", "list", "--json"];
        a.extend_from_slice(args);
        serde_json::from_str(&ok(&l.cli_as(Some(&other), &a))).unwrap()
    };
    let all = list(&[]);
    assert_eq!(all.iter().map(|d| d["id"].as_str().unwrap()).collect::<Vec<_>>(), [d1.as_str(), d2.as_str()]);
    assert_eq!((all[0]["by"].as_str(), all[0]["role"].as_str()), (Some(lead.as_str()), Some("lead")));
    assert_eq!((all[1]["by"].as_str(), all[1]["role"].as_str()), (Some(desk.as_str()), Some("desk")));
    assert_eq!(all[0]["project"], "proj");
    assert_eq!(list(&["--grep", "WORKTREE"]).len(), 1);
    assert_eq!(list(&["--grep", "依存"]).len(), 1);
    assert_eq!(list(&["--project", "proj", "--task", &id]).len(), 2);
    assert!(list(&["--project", "nothing"]).is_empty());
    let show = ok(&l.cli(&["decision", "show", &d1]));
    assert!(show.contains("枠を使い回す") && show.contains("依存を残すため"), "{show}");

    // 索引は data/projects/<プロジェクト>/decisions.jsonl。消しても、本体を立て直すと作り直す
    let index = dir.join("data/projects/proj/decisions.jsonl");
    assert_eq!(std::fs::read_to_string(&index).unwrap().lines().count(), 2);
    std::fs::remove_file(&index).unwrap();
    let mut l = l;
    l.core.restart();
    // 頼みに答えるのは、索引を作り直したあと(ソケットは、その前に開く)
    let after: Vec<serde_json::Value> = serde_json::from_str(&ok(&l.cli(&["decision", "list", "--json"]))).unwrap();
    assert_eq!(after.len(), 2);
    assert_eq!(std::fs::read_to_string(&index).unwrap().lines().count(), 2);
}

#[test]
fn core_is_started_with_the_current_garenne() {
    use std::os::unix::fs::PermissionsExt;
    // 古い版の CLI から呼ばれても、画面が決めた今の garenne(<データの置き場>/current-garenne に書いたもの)で本体を立てる
    let dir = std::env::temp_dir().join(format!("garenne-current-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    // umask に寄らないように、権限を決める
    for d in [&dir, &dir.join("data")] {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let current = dir.join("current");
    std::fs::write(
        &current,
        format!(
            "#!/bin/sh\n[ \"$1\" = serve ] && echo $$ > '{}'\nexec '{}' \"$@\"\n",
            dir.join("pid").display(),
            env!("CARGO_BIN_EXE_garenne")
        ),
    )
    .unwrap();
    std::fs::set_permissions(&current, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mark = dir.join("data/current-garenne");
    std::fs::write(&mark, format!("999\n{}\n", current.display())).unwrap();
    std::fs::set_permissions(&mark, std::fs::Permissions::from_mode(0o600)).unwrap();
    let o = cli_at(&dir, Some("impl-a"), &["notify", "--to", "lead", "x"], None);
    let pid = std::fs::read_to_string(dir.join("pid")).ok();
    if let Some(p) = pid.as_deref().and_then(|p| p.trim().parse::<i32>().ok()) {
        unsafe { libc::kill(p, libc::SIGTERM) };
    } else if let Ok(o) = Command::new("lsof").arg("-t").arg(dir.join("core.sock")).output() {
        // 今の garenne で立たなかったときも、立った本体を残さない
        for p in String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.trim().parse::<i32>().ok()) {
            unsafe { libc::kill(p, libc::SIGTERM) };
        }
    }
    ok(&o);
    assert!(pid.is_some(), "今の garenne で本体が立っていない");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_core_is_restarted_with_the_current_garenne() {
    use std::os::unix::fs::PermissionsExt;
    // 前の版の garenne で動いている本体は、画面が立ち上げで呼ぶ restart-stale-core で、今の garenne に入れ替わる
    let dir = std::env::temp_dir().join(format!("garenne-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    for d in [&dir, &dir.join("data")] {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    // 今の garenne は、Nix の包みと同じ形にする(中身は本物の写しの .garenne-wrapped、包みはそれを呼ぶ台本)
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
    let inner = bin.join(".garenne-wrapped");
    std::fs::copy(env!("CARGO_BIN_EXE_garenne"), &inner).unwrap();
    let outer = bin.join("garenne");
    std::fs::write(
        &outer,
        format!(
            "#!/bin/sh\n[ \"$1\" = serve ] && echo $$ > '{}'\nexec '{}' \"$@\"\n",
            dir.join("pid").display(),
            inner.display()
        ),
    )
    .unwrap();
    for f in [&inner, &outer] {
        std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    // 画面と同じく、今の garenne(包み)で呼ぶ
    let cli = |args: &[&str]| {
        Command::new(&outer)
            .args(args)
            .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
            .env("GARENNE_DATA_DIR", dir.join("data"))
            .env_remove("GARENNE_SESSION_ID")
            .output()
            .unwrap()
    };
    // 今の garenne が決まっていなければ、何もしない
    let mut old = spawn_core(&dir);
    wait_sock(&dir.join("core.sock"));
    let o = cli(&["restart-stale-core"]);
    assert!(o.status.success() && o.stdout.is_empty(), "{o:?}");
    assert!(old.try_wait().unwrap().is_none(), "決まっていないのに止めた");
    // 今の garenne が決まっていて、本体がそれと違えば、止めて立て直す
    // 前の版の本体が立てたセッションの PATH の garenne
    std::fs::create_dir_all(dir.join("data/bin")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_garenne"), dir.join("data/bin/garenne")).unwrap();
    let mark = dir.join("data/current-garenne");
    std::fs::write(&mark, format!("{}\n{}\n", 999, inner.display())).unwrap();
    std::fs::set_permissions(&mark, std::fs::Permissions::from_mode(0o600)).unwrap();
    let o = cli(&["restart-stale-core"]);
    let pid = std::fs::read_to_string(dir.join("pid")).ok().and_then(|p| p.trim().parse::<i32>().ok());
    // SIGTERM を受けて、頼みが済むのを待ってから、ふつうに終わる
    let stopped = old.try_wait().unwrap().map(|s| s.success());
    let relinked = std::fs::canonicalize(dir.join("data/bin/garenne")).ok();
    let want = inner.canonicalize().ok();
    let _ = old.kill();
    let _ = old.wait();
    // 2回目は、今の garenne で動いているので何もしない
    let again = cli(&["restart-stale-core"]);
    if let Some(p) = pid {
        unsafe { libc::kill(p, libc::SIGTERM) };
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(o.status.success() && String::from_utf8_lossy(&o.stdout).contains("立て直した"), "{o:?}");
    assert_eq!(stopped, Some(true), "前の本体がふつうに終わっていない");
    assert_eq!(relinked, want, "セッションの garenne が付け替わっていない");
    assert!(pid.is_some(), "今の garenne で本体が立っていない");
    assert!(again.status.success() && again.stdout.is_empty(), "{again:?}");
}

/// ワークフローの試験の場:定義を1つ置き、タスクを1つ立てる。タスクの ID・リード・worktree を返す
fn flow_task(l: &Launcher, script: &str) -> (String, String, PathBuf) {
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    std::fs::create_dir_all(dir.join("config/garenne/workflows")).unwrap();
    std::fs::write(
        dir.join("config/garenne/workflows/mini.toml"),
        format!(
            r#"description = "試し"
[[step]]
id = "impl"
kind = "agent"
role = "implement"
tier = "light"
[[step]]
id = "test"
kind = "script"
run = ["sh", "-c", '{script}']
on_fail = "impl"
max_failures = 2
"#
        ),
    )
    .unwrap();
    let repo = repo_with_origin(&dir);
    let id = ok(&l.cli(&["task", "new", "--cwd", repo.to_str().unwrap(), "流れ"])).trim().to_string();
    let t = task_json(l, &id);
    (id, t["lead"].as_str().unwrap().into(), t["worktree"].as_str().unwrap().into())
}

/// ワークフローが `want` の様子になるまで待つ
fn wait_flow(l: &Launcher, id: &str, want: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        let f = task_json(l, id)["flow"].take();
        if want(&f) {
            return f;
        }
        assert!(Instant::now() < until, "ワークフローが進まない: {f}\n{}", l.log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn commit(slot: &Path, file: &str) {
    std::fs::write(slot.join(file), "x\n").unwrap();
    git_in(slot, &["add", "."]);
    git_in(slot, &["commit", "--quiet", "-m", file]);
}

#[test]
fn a_workflow_goes_back_on_failure_asks_at_the_limit_and_finishes() {
    let l = Launcher::new();
    let (id, lead, slot) =
        flow_task(&l, "echo task=$GARENNE_TASK_ID session=$GARENNE_SESSION_ID; echo err >&2; test -f good.txt");
    let flow = |args: &[&str]| {
        let mut a = vec!["task", "flow"];
        a.extend(args);
        a.extend(["--task", &id]);
        l.cli_as(Some(&lead), &a)
    };
    let err = |o: Output| {
        assert!(!o.status.success(), "{o:?}");
        String::from_utf8(o.stderr).unwrap()
    };
    let inbox = || ok(&l.cli_as(Some(&lead), &["inbox"]));
    let waiting = |f: &serde_json::Value| f["at"] == "impl" && f["status"]["state"] == "running";

    // まだ動かせない段のある定義・無い定義は、始める前に断る
    assert!(err(flow(&["start", "change"])).contains("まだ動かせない段"));
    assert!(err(flow(&["start", "nai"])).contains("無い"));
    ok(&flow(&["start", "mini"]));
    assert!(err(flow(&["start", "mini"])).contains("もうワークフロー"));
    wait_flow(&l, &id, waiting);
    let got = inbox();
    assert!(got.contains(&format!("garenne task flow done 1 --task {id}")), "{got}");
    assert!(got.contains("役 implement、重さ light"), "{got}");
    // どのブランチにもいないときは、終えられない
    git_in(&slot, &["checkout", "--quiet", "--detach"]);
    assert!(err(flow(&["done", "1"])).contains("detached"));
    git_in(&slot, &["checkout", "--quiet", "-"]);

    // 違う番号・コミットしていない変更のあるときは、終えられない(新しいファイルを見せない設定でも気付く)
    assert!(err(flow(&["done", "2"])).contains("終わりを待っていない"));
    git_in(&slot, &["config", "status.showUntrackedFiles", "no"]);
    std::fs::write(slot.join("a.txt"), "x").unwrap();
    assert!(err(flow(&["done", "1"])).contains("a.txt"));
    commit(&slot, "a.txt");
    ok(&flow(&["done", "1"]));

    // 落ちたら直しに戻り、出力の見方を添えて知らせる
    let f = wait_flow(&l, &id, |f| waiting(f) && f["runs"].as_array().unwrap().len() == 3);
    assert_eq!((&f["runs"][1]["result"], &f["runs"][1]["exit"]), (&"failed".into(), &1.into()));
    assert_eq!(f["runs"][1]["head"], git_in(&slot, &["rev-parse", "HEAD"]).as_str());
    assert!(inbox().contains(&format!("garenne task flow log 2 --task {id}")));
    // 出力は標準エラーも残る。セッションの印は渡さない
    assert_eq!(ok(&flow(&["log", "2"])), format!("task={id} session=\nerr\n"));

    // 遅れて届いた1回目の done は、次の回を終わらせない
    assert!(err(flow(&["done", "1"])).contains("終わりを待っていない"));
    // 2回目で聞く
    ok(&flow(&["done", "3"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "asking" && f["status"]["told"] == true);
    let got = inbox();
    assert!(got.contains("2 回落ちた") && got.contains("flow retry"), "{got}");
    assert!(err(flow(&["done", "4"])).contains("終わりを待っていない"));

    // コミットしていない変更があれば、流さずに聞く。コミットしてやり直せば、最後まで進む
    std::fs::write(slot.join("good.txt"), "x").unwrap();
    ok(&flow(&["retry"]));
    let f = wait_flow(&l, &id, |f| f["status"]["told"] == true);
    assert!(f["status"]["reason"].as_str().unwrap().contains("good.txt"), "{f}");
    commit(&slot, "good.txt");
    ok(&flow(&["retry"]));
    wait_flow(&l, &id, |f| f["status"]["state"] == "done" && f["status"]["told"] == true);
    assert!(inbox().contains("最後まで済んだ"));
    let shown = ok(&l.cli(&["task", "show", &id]));
    assert!(shown.contains("最後まで済んだ") && shown.contains("落ちた(終了コード 1)"), "{shown}");
    // 済んだら、また始められる
    ok(&flow(&["start", "mini"]));
    ok(&flow(&["stop"]));
    assert!(err(flow(&["stop"])).contains("進めているワークフローが無い"));
}

fn alive(pid: i64) -> bool {
    // 回収を待つだけのもの(試験の場によっては回収されない)は、動いていないとみなす
    let zombie = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z')));
    !zombie && unsafe { libc::kill(pid as i32, 0) == 0 }
}

fn wait_dead(pid: i64) {
    let until = Instant::now() + Duration::from_secs(10);
    while alive(pid) {
        assert!(Instant::now() < until, "{pid} が残っている");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_script_step_is_run_again_after_the_core_dies_and_stops_when_told() {
    let mut l = Launcher::new();
    // deps/ は無視するファイル。裏の子の PID を書かせる
    let (id, lead, slot) = flow_task(&l, "mkdir -p deps; sleep 600 & echo $! > deps/pid; wait");
    let child = || {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(p) = std::fs::read_to_string(slot.join("deps/pid")).ok().and_then(|s| s.trim().parse().ok()) {
                std::fs::remove_file(slot.join("deps/pid")).unwrap();
                return p;
            }
            assert!(Instant::now() < until, "コマンドが動かない");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    let running = |step: &'static str, n: u64| move |f: &serde_json::Value| f["at"] == step && f["status"]["run"] == n;
    let inbox_count = |l: &Launcher| {
        let o = ok(&l.cli(&["inbox", "--peek", "--json", "--session", &lead]));
        serde_json::from_str::<Vec<serde_json::Value>>(&o).unwrap().len()
    };
    wait_flow(&l, &id, running("impl", 1));
    assert_eq!(inbox_count(&l), 1);

    // エージェントの段を待っているあいだに本体が落ちても、そのまま待つ(知らせ直さない)
    l.crash_and_restart();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(task_json(&l, &id)["flow"]["runs"].as_array().unwrap().len(), 1);
    assert_eq!(inbox_count(&l), 1);
    // 待っているあいだも、片付けられない
    ok(&l.cli(&["task", "done", &id]));
    let o = l.cli(&["task", "clean", &id]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("を進めている"), "{o:?}");
    ok(&l.cli(&["task", "flow", "done", "1", "--task", &id]));

    // コマンドを流しているあいだに本体が落ちたら、残ったものを止めて流し直す
    let old = child();
    assert!(alive(old));
    let before = wait_flow(&l, &id, |f| f["proc"]["cmd"].is_array());
    l.crash_and_restart();
    let f = wait_flow(&l, &id, running("test", 3));
    assert_eq!(f["runs"][1]["result"], "interrupted");
    assert!(f["failures"].is_null(), "{f}");
    wait_dead(old);
    // 流しかけの出力は残さない
    let tmp: Vec<_> =
        std::fs::read_dir(l.core.dir.join("data/blobs/tmp")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(tmp, [std::ffi::OsString::from(format!("{id}-3"))]);

    // 見張り役だけが殺されても、コマンドは止まり、聞く
    let old = child();
    let f = wait_flow(&l, &id, |f| f["proc"]["cmd"].is_array() && f["proc"]["cmd"][0] != before["proc"]["cmd"][0]);
    unsafe { libc::kill(f["proc"]["pid"].as_i64().unwrap() as i32, libc::SIGKILL) };
    wait_dead(old);
    wait_flow(&l, &id, |f| f["status"]["state"] == "asking");
    ok(&l.cli(&["task", "flow", "retry", "--task", &id]));
    wait_flow(&l, &id, running("test", 4));

    // やめたら、流しているものを止める
    let now = child();
    assert!(alive(now));
    ok(&l.cli(&["task", "flow", "stop", "--task", &id]));
    wait_dead(now);
    let f = wait_flow(&l, &id, |f| f["status"]["state"] == "stopped");
    assert_eq!(f["runs"][3]["result"], "interrupted");
}

#[test]
fn a_step_that_changes_the_worktree_or_never_ends_does_not_pass() {
    let l = Launcher::with_env(&[("GARENNE_STEP_TIMEOUT_MS", "1000"), ("GARENNE_TASK_POLL_MS", "200")]);
    let (id, lead, slot) = flow_task(&l, "test -f slow.txt && sleep 600; echo x > made.txt; test ! -f fail.txt");
    let flow = |args: &[&str]| {
        let mut a = vec!["task", "flow"];
        a.extend(args);
        a.extend(["--task", &id]);
        ok(&l.cli(&a))
    };

    // 番を知らせたリードがいなくなり、窓口が現れたら、窓口に知らせ直す
    let desk = || ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let told = |to: &str, what: &str| {
        let f = wait_flow(&l, &id, |f| f["told_to"] == to);
        let got = ok(&l.cli_as(Some(to), &["inbox"]));
        assert!(got.contains(what), "{got}");
        f
    };
    flow(&["start", "mini"]);
    told(&lead, "flow done 1");
    ok(&l.cli(&["stop", &lead]));
    let first = desk();
    told(&first, "flow done 1");
    flow(&["stop"]);
    ok(&l.cli(&["stop", &first]));

    // 知らせる先がいなければ始めずに待ち、現れたら知らせる
    flow(&["start", "mini"]);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(task_json(&l, &id)["flow"]["status"]["state"], "ready");
    let f = told(&desk(), "flow done 2");
    assert_eq!(f["status"]["run"], 2, "{f}");

    // 0 で終わっても、コミットしていない変更ができたなら、通ったとしない
    flow(&["done", "2"]);
    let f = wait_flow(&l, &id, |f| f["status"]["told"] == true);
    assert_eq!(f["runs"][1]["result"], "void", "{f}");
    assert!(f["status"]["reason"].as_str().unwrap().contains("made.txt"), "{f}");

    // 落ちたときも、中身が変わっていれば、落ちた回数に入れずに聞く
    std::fs::remove_file(slot.join("made.txt")).unwrap();
    commit(&slot, "fail.txt");
    flow(&["retry"]);
    let f = wait_flow(&l, &id, |f| f["status"]["told"] == true && f["runs"].as_array().unwrap().len() == 3);
    assert_eq!((&f["runs"][2]["result"], &f["runs"][2]["exit"]), (&"void".into(), &1.into()));
    assert!(f["failures"].is_null(), "{f}");

    // 時間が過ぎたら止めて、落ちたとする
    std::fs::remove_file(slot.join("made.txt")).unwrap();
    commit(&slot, "slow.txt");
    flow(&["retry"]);
    let f = wait_flow(&l, &id, |f| f["status"]["run"] == 6);
    assert_eq!((&f["at"], &f["runs"][3]["result"]), (&"impl".into(), &"failed".into()));
    assert!(f["runs"][3]["note"].as_str().unwrap().contains("終わらないので止めた"), "{f}");

    // ほかは片付けられるのに、ワークフローが待ったままなら、そう知らせる
    ok(&l.cli(&["task", "done", &id]));
    let to = f["told_to"].as_str().unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !ok(&l.cli_as(Some(to), &["inbox"])).contains("待っているので、片付けない") {
        assert!(Instant::now() < until, "知らせが来ない: {}", l.log());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn children_left_after_both_the_core_and_the_supervisor_die_are_reported() {
    let mut l = Launcher::new();
    let (id, _, slot) = flow_task(&l, "mkdir -p deps; sleep 600 & echo $! > deps/pid; wait");
    ok(&l.cli(&["task", "flow", "start", "mini", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["run"] == 1);
    ok(&l.cli(&["task", "flow", "done", "1", "--task", &id]));
    let f = wait_flow(&l, &id, |f| f["proc"]["cmd"].is_array() && slot.join("deps/pid").exists());
    std::thread::sleep(Duration::from_millis(100));
    let child: i64 = std::fs::read_to_string(slot.join("deps/pid")).unwrap().trim().parse().unwrap();
    let kill = |pid: &serde_json::Value, sig| unsafe { libc::kill(pid.as_i64().unwrap() as i32, sig) };
    // 見張り役が後始末をする前に、本体・見張り役・コマンドの頭を殺し、裏の子だけを残す
    kill(&f["proc"]["pid"], libc::SIGSTOP);
    l.crash();
    kill(&f["proc"]["pid"], libc::SIGKILL);
    kill(&f["proc"]["cmd"][0], libc::SIGKILL);
    l.restart();
    let g = wait_flow(&l, &id, |f| f["status"]["state"] == "asking");
    let reason = g["status"]["reason"].as_str().unwrap();
    assert!(reason.contains(&format!("プロセスグループ {}", f["proc"]["cmd"][0])), "{g}");
    // 勝手には止めない。人が止めてやり直せば、進む
    assert!(alive(child));
    unsafe { libc::kill(child as i32, libc::SIGKILL) };
    wait_dead(child);
    ok(&l.cli(&["task", "flow", "retry", "--task", &id]));
    wait_flow(&l, &id, |f| f["status"]["run"] == 3);
    ok(&l.cli(&["task", "flow", "stop", "--task", &id]));
}

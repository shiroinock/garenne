//! 試験の場:本体・持ち手・偽のエージェントを立てる

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

pub struct Core {
    pub child: Child,
    pub dir: PathBuf,
}

impl Drop for Core {
    /// 起動したものを全部止めてから、フォルダを消す。garenne の CLI は、サーバーがいなければ自分で始めるので、残すと、だれも
    /// 止めないサーバーができる
    fn drop(&mut self) {
        // 止めているあいだに、新しいサーバーを始めさせない(記録のファイルを開けなければ、始めずにエラーになる)。ちょうど始めようと
        // しているものが、ファイルを作り直すことがあるので、フォルダにできるまで、何度か試す
        let log = self.dir.join("core.sock.log");
        for _ in 0..100 {
            if std::fs::create_dir(&log).is_ok() || log.is_dir() {
                break;
            }
            let _ = std::fs::remove_file(&log);
        }
        // 時間で決めるわけ:止められないもの(OS の中で待っているものなど)を、いつまでも待たない。残れば、CI の left-procs.sh が
        // 失敗させる
        garenne::stop_started_by_test("GARENNE_DATA_DIR", &self.dir, Duration::from_secs(10));
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn nothing_a_test_started_is_left_behind() {
    let l = Launcher::new();
    let dir = l.core.dir.clone();
    // ペインが閉じても終わらず、garenne を呼び続けるもの。環境は、macOS の /bin/sh では読めない。もう1つは、環境を空にしたもの。
    // 止められなかったときも、いつかは自分で終わる
    let (script, pids) = (dir.join("caller"), dir.join("pids"));
    let body = format!(
        "trap '' HUP TERM\nenv -i \"$(command -v sleep)\" 60 &\necho $$ $! > '{p}.new'; mv '{p}.new' '{p}'\n\
         n=0; while [ $n -lt 300 ]; do '{}' asks; sleep 0.1; n=$((n+1)); done\n",
        env!("CARGO_BIN_EXE_garenne"),
        p = pids.display()
    );
    std::fs::write(&script, body).unwrap();
    let mut queue = crate::queue::queue_run(&l, None, &["--", "/bin/sh", script.to_str().unwrap()]);
    let until = Instant::now() + Duration::from_secs(60);
    while !pids.exists() {
        assert!(Instant::now() < until && queue.try_wait().unwrap().is_none(), "呼び続けるものが始まらない");
        std::thread::sleep(Duration::from_millis(10));
    }
    let started = std::fs::read_to_string(&pids).unwrap();
    let started: Vec<i64> = started.split_whitespace().map(|p| p.parse().unwrap()).collect();
    drop(l);
    // 残っていれば、このあいだに garenne を呼んで、フォルダが作り直される
    std::thread::sleep(Duration::from_millis(500));
    // `queue run` は、渡したコマンドに替わる。終わっていれば回収して、動いていないとみなされるようにする
    let _ = queue.try_wait();
    let (left, made_again) = (started.iter().filter(|p| alive(**p)).count(), dir.exists());
    // 失敗したときも、ここで残さない
    let _ = queue.kill();
    let _ = queue.wait();
    garenne::stop_started_by_test("GARENNE_DATA_DIR", &dir, Duration::from_secs(10));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((left, made_again), (0, false));
}

impl Core {
    pub fn sock(&self) -> PathBuf {
        self.dir.join("core.sock")
    }
    pub fn data(&self) -> PathBuf {
        self.dir.join("data")
    }
    pub fn cli(&self, session: Option<&str>, args: &[&str]) -> Output {
        cli_at(&self.dir, session, args, None)
    }
    pub fn restart(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.child = spawn_core(&self.dir);
        wait_sock(&self.sock());
    }
}

/// 試験の git が、人の認証やキーチェーンを使わず、手元のリポジトリとだけやり取りするようにする環境変数
/// (外の origin に取りに行くと、人の画面にキーチェーンのダイアログが出る)
pub const LOCAL_GIT: [(&str, &str); 2] = [("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_ALLOW_PROTOCOL", "file")];

/// 試験で garenne を立てる、ただ1つの入口。試験を流した人の環境(鍵が入っていることがある)と設定を渡さないように、環境を
/// 空にして、要るものだけを入れる
pub fn garenne() -> Command {
    pause();
    clean(env!("CARGO_BIN_EXE_garenne"))
}

/// garenne の写しや、garenne を呼ぶ包みを立てるときも、同じく環境を空にする
pub fn clean(exe: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut c = Command::new(exe);
    c.env_clear().env("HOME", "/nonexistent");
    for k in ["PATH", "TMPDIR", "GARENNE_PTY_BIN"] {
        if let Some(v) = std::env::var_os(k) {
            c.env(k, v);
        }
    }
    c
}

/// 遅い機械の代わりに、garenne を立てる前と、終わったあとに待つ(長さは `GARENNE_TEST_SLOW_MS`。ふだんは待たない)。速さに頼った
/// テストを見つけるのに使う
fn pause() {
    static MS: std::sync::LazyLock<u64> =
        std::sync::LazyLock::new(|| std::env::var("GARENNE_TEST_SLOW_MS").map_or(0, |v| v.parse().unwrap()));
    std::thread::sleep(Duration::from_millis(*MS));
}

struct PauseAfter;

impl Drop for PauseAfter {
    fn drop(&mut self) {
        pause();
    }
}

/// 標準入力に書いて閉じる。読まずに終わるもの(garenne の外の hook など)もあり、書く前に終わっていると書けないが、失敗にしない
pub fn feed(child: &mut Child, text: &str) {
    match child.stdin.take().unwrap().write_all(text.as_bytes()) {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {}
        r => r.unwrap(),
    }
}

#[test]
fn a_program_that_ends_without_reading_can_be_fed() {
    let mut c = Command::new("true").stdin(Stdio::piped()).spawn().unwrap();
    // 標準入力は閉じずに、終わるのを待つ
    while c.try_wait().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(5));
    }
    feed(&mut c, "読まれない");
}

pub fn cli_at(dir: &Path, session: Option<&str>, args: &[&str], stdin: Option<&str>) -> Output {
    let _after = PauseAfter;
    let mut c = garenne();
    c.args(args)
        .envs(LOCAL_GIT)
        .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .env("GARENNE_USAGE_POLL_MS", "0")
        .env("GARENNE_WINDOWS_POLL_MS", "0")
        .env("GARENNE_REVERTS_POLL_MS", "0")
        .env("GARENNE_RUNS_POLL_MS", "0")
        .env("GARENNE_LOAD_POLL_MS", "0")
        .env("GARENNE_DISK_POLL_MS", "0")
        .env("GARENNE_NAMES_POLL_MS", "0")
        .env("GARENNE_CLOUD_POLL_MS", "0")
        .env("GARENNE_LEFTOVER_POLL_MS", "0")
        .env("GARENNE_TRIALS", dir.join("garenne/trials"))
        .env_remove("GARENNE_SESSION_ID");
    if let Some(s) = session {
        c.env("GARENNE_SESSION_ID", s);
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    if let Some(s) = stdin {
        feed(&mut child, s);
    }
    drop(child.stdin.take());
    child.wait_with_output().unwrap()
}

pub fn spawn_core(dir: &Path) -> Child {
    let mut c = garenne();
    c.arg("serve")
        .envs(LOCAL_GIT)
        .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .env("GARENNE_USAGE_POLL_MS", "0")
        .env("GARENNE_WINDOWS_POLL_MS", "0")
        .env("GARENNE_REVERTS_POLL_MS", "0")
        .env("GARENNE_RUNS_POLL_MS", "0")
        .env("GARENNE_LOAD_POLL_MS", "0")
        .env("GARENNE_DISK_POLL_MS", "0")
        .env("GARENNE_NAMES_POLL_MS", "0")
        .env("GARENNE_CLOUD_POLL_MS", "0")
        .env("GARENNE_LEFTOVER_POLL_MS", "0")
        .env("GARENNE_TRIALS", dir.join("garenne/trials"))
        .stderr(std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log")).unwrap())
        .spawn()
        .unwrap()
}

pub fn wait_sock(sock: &Path) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while UnixStream::connect(sock).is_err() {
        assert!(Instant::now() < deadline, "本体が立ち上がらない");
        std::thread::sleep(Duration::from_millis(30));
    }
}

pub fn start() -> Core {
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

pub fn ok(o: &Output) -> String {
    assert!(o.status.success(), "失敗: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

pub fn inbox_json(c: &Core, me: &str) -> Vec<serde_json::Value> {
    serde_json::from_str(&ok(&c.cli(Some(me), &["inbox", "--json"]))).unwrap()
}

/// Codex の振り:呼ばれた引数を1行ずつファイルに書く。fail-once のファイルがあれば、それを消して1回だけ失敗する
pub fn fake_codex(dir: &Path) -> PathBuf {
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

pub fn codex_log(dir: &Path, want: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(60);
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
pub fn codex_hook(dir: &Path, bin: &Path, input: &str) -> Output {
    let mut c = garenne();
    c.args(["codex", "session-start"])
        .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
        .env("GARENNE_DATA_DIR", dir.join("data"))
        .env("GARENNE_SESSION_ID", "impl-x")
        .env("GARENNE_CODEX_BIN", bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    feed(&mut child, input);
    child.wait_with_output().unwrap()
}

/// 本体がセッションを立てる試験の場:持ち手は garenne の隠しコマンドで立て、claude と codex は振りを置く
pub struct Launcher {
    pub core: Core,
}

/// ペインで動かした garenne の、標準エラー([`spawn_in_pane`])
const WRAP_ERR: &str = "wrap.err";

/// PTY ホスト `sock` に、`garenne <cmd>` を動かすセッションを作る(シェルのペインの代わり)。標準エラーはファイルに残し、テストが失敗した
/// ときに出す(登録できないとラッパーはつながずに始めるので、一覧からは、わけが分からない)
pub fn spawn_in_pane(l: &Launcher, sock: &Path, cmd: &[&str]) -> String {
    let dir = &l.core.dir;
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap());
    let home = std::env::var("HOME").unwrap_or_default();
    let (core, data, talks) = (dir.join("core.sock"), dir.join("data"), dir.join("claude-home"));
    let env = [
        ("PATH", path.as_str()),
        ("HOME", home.as_str()),
        ("GARENNE_CORE_SOCK", core.to_str().unwrap()),
        ("GARENNE_DATA_DIR", data.to_str().unwrap()),
        ("GARENNE_FAKE_IDLE", "1"),
        ("CLAUDE_CONFIG_DIR", talks.to_str().unwrap()),
    ];
    let script = format!("exec \"$0\" \"$@\" 2>> '{}'", dir.join(WRAP_ERR).display());
    let op = garenne_pty::proto::Op::Spawn {
        cmd: [&["/bin/sh", "-c", &script, env!("CARGO_BIN_EXE_garenne")], cmd]
            .concat()
            .iter()
            .map(|c| c.to_string())
            .collect(),
        cwd: Some(dir.to_string_lossy().into()),
        env: Some(env.map(|(k, v)| (k.to_string(), v.to_string())).into()),
        cols: 80,
        rows: 24,
        status_token: None,
    };
    let v = raw(sock, &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op });
    v["id"].as_str().unwrap_or_else(|| panic!("{v}")).to_string()
}

impl Drop for Launcher {
    fn drop(&mut self) {
        if std::thread::panicking()
            && let Ok(err) = std::fs::read_to_string(self.core.dir.join(WRAP_ERR))
        {
            eprintln!("ペインの garenne の標準エラー:\n{err}\nサーバーの記録:\n{}", self.log());
        }
    }
}

impl Launcher {
    pub fn new() -> Self {
        Self::build(false, &[])
    }

    /// 本体が `codex queue` に Codex の振り(fake_codex)を使う形で立てる
    pub fn with_codex_queue() -> Self {
        Self::build(true, &[])
    }

    /// 本体に環境変数を足して立てる
    pub fn with_env(env: &[(&str, &str)]) -> Self {
        Self::build(false, env)
    }

    pub fn build(codex_queue: bool, env: &[(&str, &str)]) -> Self {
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
            // 認証の種類を聞かれたら、サブスクリプションと答える(auth.sh があれば、それに答えさせる)。
            // ほかは、引数を1行に1つ、続けて環境の一部を書き、あとは止められるまで待つ
            exe(
                &dir.join("bin").join(name),
                format!(
                    "#!/bin/sh\ncase \"$*\" in\n*'auth status'|*'login status') if [ -e '{auth}' ]; then . '{auth}'; fi\n\
                     echo '{{\"loggedIn\":true,\"authMethod\":\"claude.ai\",\"apiProvider\":\"firstParty\",\"subscriptionType\":\"max\"}}'\n\
                     echo 'Logged in using ChatGPT' >&2; exit 0;;\nesac\nout='{}'\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"$out.$$\"\n\
                     printf 'ENV GARENNE_SESSION_ID=%s\\nENV ANTHROPIC_API_KEY=%s\\nENV GARENNE_BIN=%s\\nENV PWD=%s\\nENV GARENNE=%s\\nENV GARENNE_TASK_ID=%s\\nENV RAW_PWD=%s\\nENV CLAUDE_CODE_TMPDIR=%s\\n' \
                     \"$GARENNE_SESSION_ID\" \"$ANTHROPIC_API_KEY\" \"$GARENNE_BIN\" \"$(pwd -P)\" \"$(command -v garenne)\" \"$GARENNE_TASK_ID\" \"$PWD\" \"$CLAUDE_CODE_TMPDIR\" >> \"$out.$$\"\n\
                     cp \"$out.$$\" \"$out.$$.c\"; mv \"$out.$$.c\" \"$out.$GARENNE_SESSION_ID\"; mv \"$out.$$\" \"$out\"\n\
                     if [ -e '{hook}' ]; then garenne codex hook user-prompt-submit < /dev/null; for f in '{hook}'*; do garenne codex hook permission-request < \"$f\"; done; : > '{done}'; elif [ -n \"$GARENNE_FAKE_IDLE\" ]; then garenne turn begun; garenne status idle; else garenne status blocked --kind permission --msg '許可を待つ'; fi\n\
                     case \"$*\" in *exit-soon*) sleep 2; exit 0;; esac\nexec sleep 600\n",
                    dir.join(format!("{name}.out")).display(),
                    auth = dir.join("auth.sh").display(),
                    // Codex の PermissionRequest の hook の入力。あれば、状態は hook に送らせる
                    // (続けて送るものは、名前のうしろに番号を付けて並べる)。送り終えたら、印のファイルを置く
                    hook = dir.join("permission.json").display(),
                    done = dir.join("hooks-sent").display()
                ),
            );
        }
        // 本体が直に流す claude と codex(レビュー)の振り。本物を呼ばないように、本体の PATH の先頭にいつも置く。
        // 認証を聞かれたら上と同じに答え、レビューなら、指示・引数・環境を書いてから review.sh に答えさせる
        std::fs::create_dir(dir.join("core-bin")).unwrap();
        for name in ["claude", "codex"] {
            exe(
                &dir.join("core-bin").join(name),
                format!(
                    "#!/bin/sh\ncd='{d}'\ncase \"$*\" in\n*'auth status'|*'login status') if [ -e \"$cd/auth.sh\" ]; then . \"$cd/auth.sh\"; fi\n\
                     echo '{{\"loggedIn\":true,\"authMethod\":\"claude.ai\",\"apiProvider\":\"firstParty\",\"subscriptionType\":\"max\"}}'\n\
                     echo 'Logged in using ChatGPT' >&2; exit 0;;\n*schema*) cat > \"$cd/review.prompt\"; echo \"{name} key=$ANTHROPIC_API_KEY $*\" > \"$cd/review.args\"\n\
                     . \"$cd/review.sh\"; exit;;\nesac\nexit 1\n",
                    d = dir.display()
                ),
            );
        }
        // gh の振り:`gh pr view <番号か URL> --json ...` に、gh-prs/<番号> の中身を返す。
        // gh-prs/<番号>.wait(名前付きの管)があれば、書く側が閉じるまで答えを待たせる。
        // `gh api --hostname=<所> repos/<持ち主>/<名前>` には、リポジトリの番号(gh-prs/<名前>.id。無ければ、名前ごとに決まる数)も付けて返す
        std::fs::create_dir(dir.join("gh-prs")).unwrap();
        exe(
            &dir.join("gh"),
            format!(
                "#!/bin/sh\nf='{}'/\"$(basename -- \"$3\")\"\n[ -f \"$f\" ] || {{ echo 'no pull requests found' >&2; exit 1; }}\n[ -p \"$f.wait\" ] && cat \"$f.wait\"\n\
                 case \"$1 $3\" in 'api repos/'*) if [ -f \"$f.id\" ]; then cat \"$f.id\"; else printf %s \"$3\" | cksum | cut -d' ' -f1; fi | tr '\\n' ' ';; esac\ncat \"$f\"\n",
                dir.join("gh-prs").display()
            ),
        );
        // 本体を、持ち手の場所を指して立て直す
        let _ = core.child.kill();
        let _ = core.child.wait();
        let mut cmd = garenne();
        if codex_queue {
            cmd.env("GARENNE_CODEX_BIN", fake_codex(&dir));
        }
        // 混んでいるときに、振りの CLI の答えを待ちきれずに落ちないように
        cmd.env("GARENNE_AUTH_TIMEOUT_MS", "60000");
        // 報告が届いたことを窓口に知らせるのは、それを確かめる試験だけにする(ほかの試験の、知らせの数を変えないように)
        cmd.env("GARENNE_REPORT_WAKE_MS", "3600000");
        // 使用量を聞くのも、それを確かめる試験だけにする
        cmd.env("GARENNE_USAGE_POLL_MS", "0")
            .env("GARENNE_WINDOWS_POLL_MS", "0")
            .env("GARENNE_REVERTS_POLL_MS", "0")
            .env("GARENNE_RUNS_POLL_MS", "0");
        cmd.env("GARENNE_ROOM_POLL_MS", "0");
        cmd.env("GARENNE_WAITS_POLL_MS", "0");
        cmd.env("GARENNE_LOAD_POLL_MS", "0").env("GARENNE_DISK_POLL_MS", "0").env("GARENNE_NAMES_POLL_MS", "0");
        cmd.env("GARENNE_CLOUD_POLL_MS", "0");
        cmd.env("GARENNE_LEFTOVER_POLL_MS", "0").env("GARENNE_PERMITS_POLL_MS", "0");
        calm_mac(&dir);
        cmd.envs(env.iter().copied());
        core.child = Self::serve(cmd, &dir);
        wait_sock(&core.sock());
        Launcher { core }
    }

    pub fn serve(mut cmd: Command, dir: &Path) -> Child {
        // 質問の文を書くのは、試すときだけ待つ
        if !cmd.get_envs().any(|(k, _)| k == "GARENNE_WORDS_MS") {
            cmd.env("GARENNE_WORDS_MS", "0");
        }
        cmd.arg("serve")
            .envs(LOCAL_GIT)
            .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
            .env("GARENNE_TRIALS", dir.join("garenne/trials"))
            .env("GARENNE_DATA_DIR", dir.join("data"))
            .env("GARENNE_PTY_SOCK", dir.join("pty.sock"))
            .env("GARENNE_PTY_BIN", dir.join("pty-holder"))
            .env("GARENNE_WORKTREES", dir.join("wt"))
            .env("GARENNE_GH", dir.join("gh"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("GARENNE_FAKE_MAC", dir.join("mac.json"))
            .env("PATH", format!("{}:{}", dir.join("core-bin").display(), std::env::var("PATH").unwrap_or_default()))
            .stderr(std::fs::OpenOptions::new().create(true).append(true).open(dir.join("log")).unwrap())
            .spawn()
            .unwrap()
    }

    /// 本体だけを殺して、同じ持ち手とデータの置き場で立て直す
    pub fn crash_and_restart(&mut self) {
        self.crash();
        self.restart();
    }

    pub fn crash(&mut self) {
        let _ = self.core.child.kill();
        let _ = self.core.child.wait();
    }

    pub fn restart(&mut self) {
        self.restart_with(&[]);
    }

    pub fn restart_with(&mut self, env: &[(&str, &str)]) {
        self.core.child = {
            let mut cmd = garenne();
            cmd.env("GARENNE_USAGE_POLL_MS", "0")
                .env("GARENNE_WINDOWS_POLL_MS", "0")
                .env("GARENNE_REVERTS_POLL_MS", "0")
                .env("GARENNE_RUNS_POLL_MS", "0")
                .env("GARENNE_ROOM_POLL_MS", "0")
                .env("GARENNE_WAITS_POLL_MS", "0");
            cmd.env("GARENNE_LOAD_POLL_MS", "0").env("GARENNE_DISK_POLL_MS", "0").env("GARENNE_NAMES_POLL_MS", "0");
            cmd.env("GARENNE_CLOUD_POLL_MS", "0");
            cmd.env("GARENNE_LEFTOVER_POLL_MS", "0").env("GARENNE_PERMITS_POLL_MS", "0");
            cmd.envs(env.iter().copied());
            Self::serve(cmd, &self.core.dir)
        };
        wait_sock(&self.core.sock());
    }

    pub fn cli(&self, args: &[&str]) -> Output {
        self.cli_as(None, args)
    }

    /// `session` があれば、そのセッションの中から呼ぶ
    pub fn cli_as(&self, session: Option<&str>, args: &[&str]) -> Output {
        self.call(session, args, &[], Stdio::null(), &self.core.dir)
    }

    /// 同じく、環境 `env` を足して呼ぶ(立てる振りのエージェントにも渡る)
    pub fn cli_with(&self, session: Option<&str>, args: &[&str], env: &[(&str, &str)]) -> Output {
        self.call(session, args, env, Stdio::null(), &self.core.dir)
    }

    /// 同じく、標準入力に `input` をつないで呼ぶ
    pub fn cli_from(&self, session: Option<&str>, args: &[&str], input: impl Into<Stdio>) -> Output {
        self.call(session, args, &[], input.into(), &self.core.dir)
    }

    /// 同じく、環境変数も足す
    pub fn cli_input(
        &self,
        session: Option<&str>,
        args: &[&str],
        env: &[(&str, &str)],
        input: impl Into<Stdio>,
    ) -> Output {
        self.call(session, args, env, input.into(), &self.core.dir)
    }

    /// 同じく、フォルダ `cwd` で呼ぶ
    pub fn cli_at(&self, cwd: &Path, session: Option<&str>, args: &[&str], env: &[(&str, &str)]) -> Output {
        self.call(session, args, env, Stdio::null(), cwd)
    }

    fn call(&self, session: Option<&str>, args: &[&str], env: &[(&str, &str)], input: Stdio, cwd: &Path) -> Output {
        let _after = PauseAfter;
        let dir = &self.core.dir;
        let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
        let mut c = garenne();
        c.env_remove("GARENNE_SESSION_ID");
        if let Some(s) = session {
            c.env("GARENNE_SESSION_ID", s);
        }
        c.args(args)
            .current_dir(cwd)
            .envs(LOCAL_GIT)
            .env("GARENNE_CORE_SOCK", dir.join("core.sock"))
            .env("GARENNE_DATA_DIR", dir.join("data"))
            .env("XDG_CONFIG_HOME", dir.join("config"))
            .env("PATH", path)
            .env("GARENNE_AUTH_TIMEOUT_MS", "60000")
            .env("GARENNE_REPORT_WAKE_MS", "3600000")
            .env("ANTHROPIC_API_KEY", "sk-should-not-pass")
            .envs(env.iter().copied())
            .stdin(input)
            .output()
            .unwrap()
    }

    /// 振りが書いた引数と環境の行
    pub fn out(&self, name: &str) -> Vec<String> {
        self.read_out(name, &format!("{name}.out"))
    }

    /// セッション `id` の振りが書いたもの
    pub fn out_of(&self, name: &str, id: &str) -> Vec<String> {
        self.read_out(name, &format!("{name}.out.{id}"))
    }

    pub fn read_out(&self, name: &str, file: &str) -> Vec<String> {
        let p = self.core.dir.join(file);
        let deadline = Instant::now() + Duration::from_secs(60);
        while !p.exists() {
            assert!(Instant::now() < deadline, "{name} が立たない: {}", self.log());
            std::thread::sleep(Duration::from_millis(30));
        }
        std::fs::read_to_string(p).unwrap().lines().map(String::from).collect()
    }

    pub fn sessions(&self) -> Vec<serde_json::Value> {
        let o = self.cli(&["sessions", "--json"]);
        ok(&o);
        serde_json::from_slice(&o.stdout).unwrap()
    }

    pub fn log(&self) -> String {
        std::fs::read_to_string(self.core.dir.join("log")).unwrap_or_default()
    }
}

/// 余裕のある Mac の振りをさせ、続けてリードを立てられるようにする(試験を流す Mac の混み具合で、結果が変わらないように)
pub fn calm_mac(dir: &Path) {
    fake_mac(dir, 1.0);
    std::fs::create_dir_all(dir.join("config/garenne")).unwrap();
    std::fs::write(dir.join("config/garenne/tickets.toml"), "[room]\ngap_minutes = 0\n").unwrap();
}

pub fn fake_mac(dir: &Path, load: f64) {
    let mac =
        serde_json::json!({ "cores": 8, "load": load, "free": 60, "pressure": 1, "memory_mb": 16384, "swap_mb": 0 });
    std::fs::write(dir.join("mac.tmp"), mac.to_string()).unwrap();
    std::fs::rename(dir.join("mac.tmp"), dir.join("mac.json")).unwrap();
}

/// 画面用の口のつなぎ。頼みを書き、答えと一覧を1行ずつ読む
pub struct Screen {
    pub rd: BufReader<UnixStream>,
    pub wr: UnixStream,
    pub next_id: u64,
    /// 答えを待つあいだに届いた一覧
    pub snaps: std::collections::VecDeque<serde_json::Value>,
}

impl Screen {
    pub fn connect(dir: &Path) -> Self {
        // 本体は CLI の口のあとに画面用の口で待つので、できるまで待つ
        let path = dir.join("core-screen.sock");
        wait_sock(&path);
        let s = UnixStream::connect(path).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        Screen { rd: BufReader::new(s.try_clone().unwrap()), wr: s, next_id: 1, snaps: Default::default() }
    }
    pub fn line(&mut self) -> serde_json::Value {
        let mut l = String::new();
        assert!(self.rd.read_line(&mut l).unwrap() > 0, "画面用の口が閉じた");
        serde_json::from_str(&l).unwrap()
    }
    /// 頼みを送り、答えを返す
    pub fn ask(&mut self, mut req: serde_json::Value) -> serde_json::Value {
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
    /// 版を伝えて、一覧を流してもらう
    pub fn subscribed(dir: &Path) -> Self {
        let mut s = Screen::connect(dir);
        for op in [
            serde_json::json!({"op": "hello", "revision": garenne::screen::REVISION}),
            serde_json::json!({"op": "subscribe"}),
        ] {
            assert_eq!(s.ask(op)["ok"], true);
        }
        s
    }
    /// 聞いていることが `pred` に合う一覧が届くまで読む
    pub fn asks_until(&mut self, what: &str, pred: impl Fn(&[serde_json::Value]) -> bool) -> Vec<serde_json::Value> {
        self.until("asks", what, pred)
    }
    /// 一覧の項目 `key` が `pred` に合うまで読む
    pub fn until(
        &mut self,
        key: &str,
        what: &str,
        pred: impl Fn(&[serde_json::Value]) -> bool,
    ) -> Vec<serde_json::Value> {
        loop {
            let m = match self.snaps.pop_front() {
                Some(m) => m,
                None => self.line(),
            };
            let list = m[key].as_array().unwrap().clone();
            if pred(&list) {
                return list;
            }
            eprintln!("{what} を待つ: {list:?}");
        }
    }
    /// `pred` に合う一覧が届くまで読む(届いたものから順に見る)
    pub fn snapshot_until(
        &mut self,
        what: &str,
        pred: impl Fn(&[serde_json::Value]) -> bool,
    ) -> Vec<serde_json::Value> {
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

/// 1行の JSON で頼み、1行の答えを読む
pub fn raw<T: serde::Serialize>(sock: &Path, req: &T) -> serde_json::Value {
    let mut s = UnixStream::connect(sock).unwrap();
    let mut line = serde_json::to_string(req).unwrap();
    line.push('\n');
    s.write_all(line.as_bytes()).unwrap();
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).unwrap();
    serde_json::from_str(&answer).unwrap()
}

pub fn task_json(l: &Launcher, id: &str) -> serde_json::Value {
    serde_json::from_slice(&ok(&l.cli(&["task", "show", id, "--json"])).into_bytes()).unwrap()
}

/// 実行ファイルを写す。自分で写すと、並んで立った別のテストの子が、書き込み用に開いたものを受け継いでいるあいだ、起こせない
/// (Text file busy)ので、別のプロセスに写させる
pub fn copy_exe(from: &Path, to: &Path) {
    assert!(Command::new("cp").arg(from).arg(to).status().unwrap().success());
}

pub fn git_in(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(dir).args(args).envs(LOCAL_GIT).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap().trim().to_string()
}

/// origin(裸のリポジトリ)付きのリポジトリを `dir/proj` に作る。無視するのは deps/
pub fn repo_with_origin(dir: &Path) -> PathBuf {
    let repo = dir.join("proj");
    let origin = dir.join("origin.git");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(dir, &["init", "--quiet", "--bare", "-b", "main", origin.to_str().unwrap()]);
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

/// ファイル `to` の中身を、1度に替える(作るときも)。直に書くと、動いている途中のサーバーや、偽の `gh` が、空の中身を読むことがある。
/// 途中のファイルは `dir` に置く(`to` が worktree の中なら、その外を渡す)
pub fn swap(dir: impl AsRef<Path>, to: impl AsRef<Path>, text: impl AsRef<str>) {
    let new = dir.as_ref().join("swap.new");
    std::fs::write(&new, text.as_ref()).unwrap();
    std::fs::rename(&new, to).unwrap();
}

pub fn alive(pid: i64) -> bool {
    // 回収を待つだけのもの(試験の場によっては回収されない)は、動いていないとみなす
    let zombie = std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z')));
    !zombie && unsafe { libc::kill(pid as i32, 0) == 0 }
}

pub fn wait_dead(pid: i64) {
    wait_dead_within(pid, Duration::from_secs(60));
}

pub fn wait_dead_within(pid: i64, limit: Duration) {
    let until = Instant::now() + limit;
    while alive(pid) {
        assert!(Instant::now() < until, "{pid} が残っている");
        std::thread::sleep(Duration::from_millis(50));
    }
}

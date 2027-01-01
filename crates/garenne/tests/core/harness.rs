//! 試験の場:本体・持ち手・偽のエージェントを立てる

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

pub struct Core {
    pub born: Instant,
    pub child: Child,
    pub dir: PathBuf,
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = std::io::stderr().write_all(
            format!(
                "\nTESTTIME {:.2} {}\n",
                self.born.elapsed().as_secs_f64(),
                std::thread::current().name().unwrap_or("?")
            )
            .as_bytes(),
        );
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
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
        child.stdin.take().unwrap().write_all(s.as_bytes()).unwrap();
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

/// テストのフォルダを作る
fn new_dir() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = base().join(format!("gcore-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn start() -> Core {
    let dir = new_dir();
    let child = spawn_core(&dir);
    wait_sock(&dir.join("core.sock"));
    Core { born: Instant::now(), child, dir }
}

pub fn ok(o: &Output) -> String {
    assert!(o.status.success(), "失敗: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

pub fn inbox_json(c: &Core, me: &str) -> Vec<serde_json::Value> {
    serde_json::from_str(&ok(&c.cli(Some(me), &["inbox", "--json"]))).unwrap()
}

/// 実行できる振りのコマンド `to` を、中身 `text` で置く(前のものがあれば替える)。同じ中身は1度だけ書き、あとはハードリンクにする:
/// macOS は、書いたばかりの実行ファイルを初めて動かすとき、確かめるのに 0.1 秒ほどかかる(リンクなら、かからない)。中身には、テストごとに
/// 違うもの(フォルダの場所など)を書かず、[`HERE`] を使う。書いたものはほかのテストと同じ実体なので、書き込めないようにしてある
pub fn fake(to: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    static MADE: std::sync::Mutex<Vec<(String, PathBuf)>> = std::sync::Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap_or_else(|e| e.into_inner());
    let from = made.iter().find(|(t, _)| t == text).map(|(_, p)| p.clone()).unwrap_or_else(|| {
        let p = fakes().join(made.len().to_string());
        std::fs::write(&p, text).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o555)).unwrap();
        made.push((text.to_string(), p.clone()));
        p
    });
    let new = to.with_extension("link");
    std::fs::hard_link(from, &new).unwrap();
    std::fs::rename(&new, to).unwrap();
}

/// 振りの元を置くフォルダ。このプロセスのために新しく作り、終わるときに消す(途中で強制終了したら残る。ほかのものと見分けられないので、
/// 前に残ったものは消さない)
fn fakes() -> &'static Path {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    extern "C" fn clean() {
        if let Some(d) = DIR.get() {
            let _ = std::fs::remove_dir_all(d);
        }
    }
    DIR.get_or_init(|| {
        let name = base().join("gfake-XXXXXX").into_os_string().into_encoded_bytes();
        let name = std::ffi::CString::new(name).unwrap().into_raw();
        // 同じ名前のものがあれば、別の名前で作る
        assert!(!unsafe { libc::mkdtemp(name) }.is_null(), "{}", std::io::Error::last_os_error());
        assert_eq!(unsafe { libc::atexit(clean) }, 0);
        PathBuf::from(unsafe { std::ffi::CString::from_raw(name) }.into_string().unwrap())
    })
}

/// 振りの頭:`D` に、このテストのフォルダ(振りの置いてあるフォルダか、その1つ上)を入れる
pub const HERE: &str = "#!/bin/sh\nD=\"${0%/*}\"; [ -d \"$D/gh-prs\" ] || D=\"${D%/*}\"\n";

/// テストのフォルダを作るところ
fn base() -> PathBuf {
    if Path::new("/tmp").is_dir() { PathBuf::from("/tmp") } else { std::env::temp_dir() }
}

/// Codex の振り:呼ばれた引数を1行ずつファイルに書く。fail-once のファイルがあれば、それを消して1回だけ失敗する
pub fn fake_codex(dir: &Path) -> PathBuf {
    let bin = dir.join("fake-codex");
    // gh-prs の無いフォルダでも使うので、置いてあるフォルダをそのまま見る
    fake(
        &bin,
        "#!/bin/sh\nD=\"${0%/*}\"\nif [ -e \"$D/fail-once\" ]; then rm \"$D/fail-once\"; exit 1; fi\nprintf '%s\\n' \"$*\" >> \"$D/codex.log\"\n",
    );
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
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

/// 認証の種類を聞かれたときの答え
const SUBSCRIBED: &str =
    r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max"}"#;

/// 本体がセッションを立てる試験の場:持ち手は garenne の隠しコマンドで立て、claude と codex は振りを置く
pub struct Launcher {
    pub core: Core,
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
        let dir = new_dir();
        for d in ["bin", "core-bin", "gh-prs"] {
            std::fs::create_dir(dir.join(d)).unwrap();
        }
        let garenne_exe = env!("CARGO_BIN_EXE_garenne");
        fake(&dir.join("pty-holder"), &format!("{HERE}echo $$ > \"$D/pty.pid\"\nexec '{garenne_exe}' pty-serve\n"));
        // 認証の種類を聞かれたら、サブスクリプションと答える(auth.sh があれば、それに答えさせる)。
        // ほかは、引数を1行に1つ、続けて環境の一部を書き、あとは止められるまで待つ。
        // permission.json は、Codex の PermissionRequest の hook の入力。あれば、状態は hook に送らせる
        // (続けて送るものは、名前のうしろに番号を付けて並べる)。送り終えたら、印のファイル hooks-sent を置く
        let agent = format!(
            r#"{HERE}case "$*" in
*'auth status'|*'login status') if [ -e "$D/auth.sh" ]; then . "$D/auth.sh"; fi
echo '{SUBSCRIBED}'
echo 'Logged in using ChatGPT' >&2; exit 0;;
esac
out="$D/${{0##*/}}.out"
for a in "$@"; do printf '%s\n' "$a"; done > "$out.$$"
printf 'ENV GARENNE_SESSION_ID=%s\nENV ANTHROPIC_API_KEY=%s\nENV GARENNE_BIN=%s\nENV PWD=%s\nENV GARENNE=%s\nENV GARENNE_TASK_ID=%s\nENV RAW_PWD=%s\nENV CLAUDE_CODE_TMPDIR=%s\n' "$GARENNE_SESSION_ID" "$ANTHROPIC_API_KEY" "$GARENNE_BIN" "$(pwd -P)" "$(command -v garenne)" "$GARENNE_TASK_ID" "$PWD" "$CLAUDE_CODE_TMPDIR" >> "$out.$$"
cp "$out.$$" "$out.$$.c"; mv "$out.$$.c" "$out.$GARENNE_SESSION_ID"; mv "$out.$$" "$out"
if [ -e "$D/permission.json" ]; then garenne codex hook user-prompt-submit < /dev/null; for f in "$D/permission.json"*; do garenne codex hook permission-request < "$f"; done; : > "$D/hooks-sent"; elif [ -n "$GARENNE_FAKE_IDLE" ]; then garenne turn begun; garenne status idle; else garenne status blocked --kind permission --msg '許可を待つ'; fi
case "$*" in *exit-soon*) sleep 2; exit 0;; esac
exec sleep 600
"#
        );
        // 本体が直に流す claude と codex(レビュー)の振り。本物を呼ばないように、本体の PATH の先頭にいつも置く。
        // 認証を聞かれたら上と同じに答え、レビューなら、指示・引数・環境を書いてから review.sh に答えさせる(中で `$cd` を、テストのフォルダとして使える)
        let direct = format!(
            r#"{HERE}n="${{0##*/}}"; cd="$D"
case "$*" in
*'auth status'|*'login status') if [ -e "$D/auth.sh" ]; then . "$D/auth.sh"; fi
echo '{SUBSCRIBED}'
echo 'Logged in using ChatGPT' >&2; exit 0;;
*schema*) cat > "$D/review.prompt"; echo "${{n%%.*}} key=$ANTHROPIC_API_KEY $*" > "$D/review.args"
. "$D/review.sh"; exit;;
esac
exit 1
"#
        );
        for name in ["claude", "codex"] {
            fake(&dir.join("bin").join(name), &agent);
            fake(&dir.join("core-bin").join(name), &direct);
        }
        // gh の振り:`gh pr view <番号か URL> --json ...` に、gh-prs/<番号> の中身を返す。
        // gh-prs/<番号>.wait(名前付きの管)があれば、書く側が閉じるまで答えを待たせる。
        // `gh api --hostname=<所> repos/<持ち主>/<名前>` には、リポジトリの番号(gh-prs/<名前>.id。無ければ、名前ごとに決まる数)も付けて返す
        let gh = format!(
            r#"{HERE}f="$D/gh-prs/$(basename -- "$3")"
[ -f "$f" ] || {{ echo 'no pull requests found' >&2; exit 1; }}
[ -p "$f.wait" ] && cat "$f.wait"
case "$1 $3" in 'api repos/'*) if [ -f "$f.id" ]; then cat "$f.id"; else printf %s "$3" | cksum | cut -d' ' -f1; fi | tr '\n' ' ';; esac
cat "$f"
"#
        );
        fake(&dir.join("gh"), &gh);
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
        let child = Self::serve(cmd, &dir);
        let core = Core { born: Instant::now(), child, dir };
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

/// 試し:このプロセスのタイマーを、まとめて遅らせないように頼む
#[cfg(target_os = "macos")]
pub fn hurry() -> i32 {
    unsafe extern "C" {
        static mach_task_self_: u32;
        fn task_policy_set(task: u32, flavor: u32, info: *const i32, count: u32) -> i32;
    }
    let tiers = [(0xFF << 16) | 1, (0xFE << 16) | 1];
    unsafe { task_policy_set(mach_task_self_, 8, tiers.as_ptr(), 2) }
}

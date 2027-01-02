//! 受け入れテスト:タスクを中断する・中断を解く(`garenne task pause`・`garenne task resume`。チケット tk-j4wvpt)
//!
//! 実装する者でない者が、実装の前に書いた。仕様の場面 1〜12 を、それぞれ1つ以上のテストにした(番号は、テストの上のコメント)。
//! 書いたときの main(1667cf18)では、コマンドが無いので、全部のテストが失敗する。
//!
//! # 入れ方
//! このファイルを、変えずに `crates/garenne/tests/core/pause_accept.rs` に置き、`crates/garenne/tests/core/main.rs` に
//! `mod pause_accept;` を1行足す。実行は `cargo test -p garenne --test core pause_accept::`。
//!
//! # 想定した入口
//! - `garenne task pause <タスクの ID> [--reason <わけ>] [--human <人の言葉>]`
//! - `garenne task resume <タスクの ID> [--human <人の言葉>]`
//!
//! 頼んだ者は、ほかのコマンドと同じく環境変数 `GARENNE_SESSION_ID` で見分ける(無ければ人)。`garenne task resume` で始める
//! エージェントに渡す環境は、`garenne resume <ID>` と同じく、頼んだ CLI のものを使う想定(テストは、CLI の環境に
//! `GARENNE_FAKE_IDLE` と `CLAUDE_CONFIG_DIR` を入れて呼ぶ)。まだ無いコマンドは、文字列で渡している。
//!
//! # 外から見ているもの
//! - コマンドの終了コードと、出力(標準出力と標準エラーを、つないだもの。どちらに出すかは決めていない)
//! - `garenne task show <ID> --json` の `paused`(`at_ms`・`reason`・`human`)・`lead`・`closed`・`worktree`
//! - `garenne sessions --json`(`id`・`state`・`role`・`conversation`・`stopped`・`pty`・`cwd`)
//! - エージェントのプロセスの pid(PTY ホストの一覧と、ペインではラッパーの子)
//! - ダミーの claude が起動された記録(`<dir>/claude.out.<セッションの ID>`)
//!
//! # 仕様があいまいで、テストを書いた者が決めた所
//! - 場面 7・9(エラーになる場面)は、コマンドが無いだけでも「エラー」になる。そこで、同じテストの中で、人が開いているタスクを
//!   中断すると成功することも見る(エラーのわけが、頼んだ者やタスクの状態であること)。
//! - 場面 7:「ほかのセッションはエラー」は、`--human` を添えても同じとした。タスクリードは、自分のタスクを頼むときと、ほかの
//!   タスクを頼むときの両方を見る。
//! - 「頼めるのは人」の決まりは、`garenne task resume` にも同じく掛かるとした(仕様では、2つのコマンドのあとに書いてある)。
//! - 場面 1:`at_ms` は、コマンドを呼ぶ前と返ったあとの現在時刻(UNIX 時刻のミリ秒)のあいだにある数とした。付けていない
//!   `human` は、項目が無いか null。
//! - 場面 6:終わっているタスクリードも、中断すれば `garenne resume --all` で始まらないとした(「中断したタスクは、まとめて戻す
//!   ときに始めない」から)。中断しなければ始まる終わり方(SIGTERM)で見る。
//! - 場面 10:2回目も、同じ `--reason` を付ける(違うわけを付けたときにどちらが残るかは、仕様に無い)。
//! - 場面 11:作業フォルダは、消さずに別の場所へ動かす。戻してから頼むと始まることで、エラーのわけがフォルダだったことを見る。
//! - 場面 12:「ペインで終わらせるよう出る」は、出力に「ペイン」が入ることだけを見る。そのあとペインの claude が SIGHUP で
//!   終わったら(ペインを閉じた・Mac を再起動した)、`garenne resume --all` で始まらないことも見る(場面 6 と同じわけ)。
//!
//! # 時間で決めている所
//! 時間で決めるわけ:「始まらない」「止めない」ことは、待つ長さを決めないと確かめられない。コマンドが返ってから 1 秒待って見る
//! (`resume_all_accept.rs` と同じ)。プロセスが終わるのは、返ったあとでもよいとし、60 秒まで待つ。
//!
//! # 「Mac の再起動」の代わり(場面 3)
//! サーバー、PTY ホストの順に SIGKILL で終わらせ、エージェントが終わるのを待ってから、同じデータのフォルダでサーバーを始め直す。
//!
//! # 「ペインで始めたタスクリード」の作り方(場面 12)
//! `resume_all_accept.rs` と同じ:`garenne task new` で作ったタスクリードを `garenne stop` で止め、ペインの代わりの PTY ホストで、
//! `garenne wrap claude --resume <その会話>` を動かす(同じ ID のまま、ペインで始まる)。
//!
//! # 直してよい所
//! - ヘルパーの中身(入口の引数の並びが変わったとき、`resume_all_accept.rs` などと共通にするとき、ペインで始めたタスクリードの
//!   作り方を替えるとき)。ヘルパーの多くは、`resume_all_accept.rs` の公開されていないものと同じ中身
//!
//! # 直してはいけない所
//! - それぞれのテストが確かめる中身(テストの上のコメント)と、それを見るヘルパー(`resumed`・`not_started`・`paused` など)の
//!   確かめの行
//! - テストを消す・`#[ignore]` を付ける・確かめの行を外すこと。実装と合わない所があれば、メインエージェントに聞く
//!
//! # 決めていないので、見ていないもの
//! - 文の全部(ID とコマンドと、場面 12 の「ペイン」だけを見る)・0 でない終了コードの値
//! - 中断しているあいだの、チケットの渡し方と通知
//! - 中断していないタスクの `garenne task resume`
//! - 中断しているタスクのタスクリードを、メインエージェントが `garenne resume <ID>` で戻すときと、人がペインで自分で始めたとき
//! - 同じタスクの、タスクリードでないセッション(実装など)を、中断のときに止めるか
//! - タスクリードが作業中(手が空いていない)のときの中断

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const WHY: &str = "来週まで待つ";
/// 場面 8 の、人の言葉
const SAID: &str = "止めておいて";

const IDLE: (&str, &str) = ("GARENNE_FAKE_IDLE", "1");

/// 手が空いたと知らせる指定と、会話の記録の場所(人のものを見ないように)
fn env(l: &Launcher) -> [(&'static str, String); 2] {
    [(IDLE.0, IDLE.1.into()), ("CLAUDE_CONFIG_DIR", l.core.dir.join("claude-home").to_str().unwrap().into())]
}

fn cli(l: &Launcher, session: Option<&str>, args: &[&str]) -> Output {
    let env = env(l);
    l.cli_with(session, args, &env.each_ref().map(|(k, v)| (*k, v.as_str())))
}

/// `garenne task pause <task> <more>` を、`from`(無ければ人)が頼む
fn pause(l: &Launcher, from: Option<&str>, task: &str, more: &[&str]) -> Output {
    cli(l, from, &[&["task", "pause", task], more].concat())
}

/// `garenne task resume <task> <more>` を、`from`(無ければ人)が頼む
fn unpause(l: &Launcher, from: Option<&str>, task: &str, more: &[&str]) -> Output {
    cli(l, from, &[&["task", "resume", task], more].concat())
}

/// 人が `garenne resume <セッションの ID>` を頼む
fn resume(l: &Launcher, id: &str) -> Output {
    cli(l, None, &["resume", id])
}

/// 人が、まとめて戻すよう頼む
fn resume_all(l: &Launcher) -> Output {
    cli(l, None, &["resume", "--all"])
}

/// `garenne task show <task> --json` の `paused`(無ければ null)
fn paused(l: &Launcher, task: &str) -> serde_json::Value {
    task_json(l, task)["paused"].clone()
}

/// 中断が記録されている。返すのは `at_ms`
fn paused_at(l: &Launcher, task: &str) -> u64 {
    let p = paused(l, task);
    p["at_ms"].as_u64().unwrap_or_else(|| panic!("タスク {task} の `paused` に、時刻(`at_ms`)が無い: {p}"))
}

fn not_paused(l: &Launcher, task: &str) {
    let p = paused(l, task);
    assert!(p.is_null(), "タスク {task} に、中断の記録がある: {p}");
}

/// 現在時刻(UNIX 時刻のミリ秒)
fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis().try_into().unwrap()
}

/// 結果の文:標準出力と標準エラーをつないだもの
fn said(o: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// 終了コード 0 で終わった
#[track_caller]
fn succeeded(o: &Output) {
    assert_eq!(o.status.code(), Some(0), "終了コード 0 で終わっていない: {}", said(o));
}

/// 0 でない終了コードで終わった(値は決めていない)
#[track_caller]
fn failed(o: &Output) {
    assert!(o.status.code().is_some_and(|c| c != 0), "0 でない終了コードで終わっていない: {o:?}");
}

/// `resume --all` の結果の文に、タスクリードの ID と、`garenne task resume <タスクの ID>` がある
#[track_caller]
fn tells_how_to_unpause(o: &Output, lead: &Lead) {
    let (text, want) = (said(o), format!("garenne task resume {}", lead.task));
    assert!(text.contains(&lead.id), "結果に、タスクリードの ID({})が無い: {text}", lead.id);
    assert!(text.contains(&want), "結果に `{want}` が無い: {text}");
}

fn view(l: &Launcher, id: &str) -> serde_json::Value {
    l.sessions().into_iter().find(|s| s["id"] == id).unwrap_or_else(|| panic!("一覧に {id} が無い"))
}

#[track_caller]
fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 会話の ID `conv-<ID>` を届け、会話の記録を置き、手が空くのを待つ
fn ready(l: &Launcher, id: &str) {
    ok(&l.cli_as(Some(id), &["conversation", &format!("conv-{id}")]));
    let talks = l.core.dir.join("claude-home/projects/work");
    std::fs::create_dir_all(&talks).unwrap();
    std::fs::write(talks.join(format!("conv-{id}.jsonl")), "").unwrap();
    until("テストの用意:手が空かない", || view(l, id)["activity"]["state"] == "idle");
}

/// `from`(無ければ人)が、ダミーの Claude Code をロール `role` で始める。会話の ID まで届き、手の空いたもの
fn idle(l: &Launcher, from: Option<&str>, role: &str) -> String {
    let id = ok(&cli(l, from, &["start", "claude", "--role", role, "最初の頼み"])).trim().to_string();
    ready(l, &id);
    id
}

/// 開いているタスクと、そのタスクリード
struct Lead {
    id: String,
    task: String,
}

/// テストの場:サーバーと、タスクを作るリポジトリ
struct Field {
    l: Launcher,
    repo: PathBuf,
}

impl Field {
    fn new() -> Field {
        let l = Launcher::new();
        let repo = repo_with_origin(&l.core.dir);
        Field { l, repo }
    }

    /// タスクを作る。タスクリードは、サーバーが起動する。会話の ID まで届け、手が空くのを待つ
    fn lead(&self, title: &str) -> Lead {
        let l = &self.l;
        let task = ok(&cli(l, None, &["task", "new", "--cwd", self.repo.to_str().unwrap(), title])).trim().to_string();
        let id = task_json(l, &task)["lead"]
            .as_str()
            .unwrap_or_else(|| panic!("テストの用意:タスク {task} にタスクリードがいない"))
            .to_string();
        ready(l, &id);
        assert_eq!(view(l, &id)["role"], "lead", "テストの用意:{}", view(l, &id));
        not_paused(l, &task);
        Lead { id, task }
    }

    /// タスクを作り、タスクリードを SIGTERM で終わらせる(`garenne stop` でなく。中断しなければ `resume --all` で始まる終わり方)。
    /// 返すのは、タスクリードと、起動の記録の場所(消してある)
    fn ended_lead(&self, title: &str) -> (Lead, PathBuf) {
        let (l, lead) = (&self.l, self.lead(title));
        let (out, pid) = (forget(l, &lead.id), agent_pid(l, &lead.id));
        kill("-TERM", pid);
        wait_dead(pid);
        until("テストの用意:終わったことが、一覧に出ない", || {
            view(l, &lead.id)["state"] == "exited"
        });
        assert_ne!(view(l, &lead.id)["stopped"], true, "テストの用意:人が止めたことになっている");
        (lead, out)
    }

    /// タスクを作り、人が、わけを付けて中断する。タスクリードのプロセスが終わるまで待つ。返すのは、`ended_lead` と同じ
    fn paused_lead(&self, title: &str) -> (Lead, PathBuf) {
        let (l, lead) = (&self.l, self.lead(title));
        let (out, pid) = (forget(l, &lead.id), agent_pid(l, &lead.id));
        succeeded(&pause(l, None, &lead.task, &["--reason", WHY]));
        gone(l, &lead.id, pid);
        paused_at(l, &lead.task);
        (lead, out)
    }

    /// Mac の再起動の代わり:サーバーと PTY ホストを終わらせ、エージェント `agents` が終わるのを待って、サーバーを始め直す
    fn reboot(&mut self, agents: &[i64]) {
        let pid_file = self.l.core.dir.join("pty.pid");
        let host: i64 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        self.l.crash();
        kill("-KILL", host);
        // `Launcher` が片付けるときに、ほかのプロセスが使っているかもしれない pid を止めないように
        std::fs::remove_file(&pid_file).unwrap();
        for pid in [host].iter().chain(agents) {
            wait_dead(*pid);
        }
        self.l.restart();
    }
}

/// 起動されたかを見るため、ダミーの claude が書いたファイルを消す。返すのは、そのファイルの場所
fn forget(l: &Launcher, id: &str) -> PathBuf {
    l.out_of("claude", id);
    let p = l.core.dir.join(format!("claude.out.{id}"));
    std::fs::remove_file(&p).unwrap();
    p
}

/// PTY ホスト `sock` の中のセッション `pty` の様子
fn held(sock: &Path, pty: &str) -> serde_json::Value {
    let op = garenne_pty::proto::Op::List;
    let v = raw(sock, &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op });
    v["sessions"].as_array().unwrap().iter().find(|s| s["id"] == pty).cloned().unwrap_or_default()
}

/// サーバーが起動したセッション `id` の、エージェントの pid
fn agent_pid(l: &Launcher, id: &str) -> i64 {
    let pty = view(l, id)["pty"].as_str().unwrap().to_string();
    let v = held(&l.core.dir.join("pty.sock"), &pty);
    v["pid"].as_i64().unwrap_or_else(|| panic!("PTY ホストの一覧に pid が無い: {v}"))
}

fn kill(sig: &str, pid: i64) {
    assert!(std::process::Command::new("kill").args([sig, &pid.to_string()]).status().unwrap().success());
}

/// タスクリード `id` のプロセス `pid` が終わり、一覧でも動いていない
#[track_caller]
fn gone(l: &Launcher, id: &str, pid: i64) {
    wait_dead(pid);
    until("プロセスは終わったのに、一覧で動いたまま", || view(l, id)["state"] != "running");
}

/// 続きから始まった:ダミーの claude が、その会話の `--resume` で、同じ ID・同じタスクのまま起動され、タスクリードとして動いている
#[track_caller]
fn resumed(l: &Launcher, lead: &Lead) {
    let id = &lead.id;
    let p = l.core.dir.join(format!("claude.out.{id}"));
    // 時間で決めるわけ:始まっていないことを、60 秒待たずに言う。コマンドは、始まってから返る想定
    let end = Instant::now() + Duration::from_secs(5);
    while !p.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(p.exists(), "{id} が、始まっていない(ダミーの claude が起動されていない)");
    let out = l.out_of("claude", id);
    let conv = format!("conv-{id}");
    assert!(
        out.windows(2).any(|w| w[0] == "--resume" && w[1] == conv),
        "{id} を、会話 {conv} の続きから始めていない: {out:?}"
    );
    assert!(out.contains(&format!("ENV GARENNE_SESSION_ID={id}")), "{out:?}");
    assert!(out.contains(&format!("ENV GARENNE_TASK_ID={}", lead.task)), "{id} を、同じタスクで始めていない: {out:?}");
    let v = view(l, id);
    assert_eq!(
        (v["state"].as_str(), v["role"].as_str(), v["conversation"].as_str(), v["stopped"] == true),
        (Some("running"), Some("lead"), Some(conv.as_str()), false),
        "{v}"
    );
    // 新しい ID のセッションを作っていない
    let same: Vec<_> = l.sessions().into_iter().filter(|s| s["conversation"] == conv.as_str()).collect();
    assert_eq!(same.len(), 1, "{same:?}");
    still_open(l, lead);
}

/// タスクは開いたままで、タスクリードも同じ。worktree も残っている
#[track_caller]
fn still_open(l: &Launcher, lead: &Lead) {
    let t = task_json(l, &lead.task);
    assert_eq!((t["lead"].as_str(), t["closed"] == true), (Some(lead.id.as_str()), false), "{t}");
    let worktree = t["worktree"].as_str().unwrap_or_else(|| panic!("{t}"));
    assert!(Path::new(worktree).join(".git").exists(), "worktree が無くなった: {worktree}");
}

/// 始まっていない:動いていないままで、ダミーの claude は起動されていない(`out` は `forget` が返した場所)。1 秒待ってから見る
#[track_caller]
fn not_started(l: &Launcher, id: &str, out: &Path) {
    // 時間で決めるわけ:遅れて始まらないことを見る(ファイルの先頭)
    std::thread::sleep(Duration::from_secs(1));
    assert!(!out.exists(), "{id} を、起動した: {}", std::fs::read_to_string(out).unwrap_or_default());
    assert_ne!(view(l, id)["state"], "running", "{}", view(l, id));
}

/// 止めていない:同じプロセスのまま動いている。1 秒待ってから見る
#[track_caller]
fn not_stopped(l: &Launcher, id: &str, pid: i64) {
    // 時間で決めるわけ:遅れて止まらないことを見る(ファイルの先頭)
    std::thread::sleep(Duration::from_secs(1));
    assert!(alive(pid), "{id} のプロセスを止めた");
    assert_eq!(view(l, id)["state"], "running", "{}", view(l, id));
}

/// シェルのペインの代わり:サーバーのものとは別の PTY ホスト
struct Pane(std::process::Child, PathBuf);

impl Pane {
    fn new(dir: &Path) -> Pane {
        let sock = dir.join("pane.sock");
        let child = garenne().arg("pty-serve").env("GARENNE_PTY_SOCK", &sock).stderr(Stdio::null()).spawn().unwrap();
        wait_sock(&sock);
        Pane(child, sock)
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        // もう終わったものの PID は、ほかのプロセスが使っていることがある
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = std::process::Command::new("kill").arg(self.0.id().to_string()).status();
            let _ = self.0.wait();
        }
    }
}

/// PTY ホスト `sock` に、フォルダ `cwd` で `garenne <cmd>` を動かすセッションを作る(ペインで人が打つ代わり)。
/// 返すのは、PTY ホストの中の ID(`harness.rs` の `spawn_in_pane` は、作業フォルダを選べない)
fn spawn(l: &Launcher, sock: &Path, cwd: &Path, cmd: &[&str]) -> String {
    let dir = &l.core.dir;
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap());
    let home = std::env::var("HOME").unwrap_or_default();
    let (core, data, talks) = (dir.join("core.sock"), dir.join("data"), dir.join("claude-home"));
    let env = [
        ("PATH", path.as_str()),
        ("HOME", home.as_str()),
        ("GARENNE_CORE_SOCK", core.to_str().unwrap()),
        ("GARENNE_DATA_DIR", data.to_str().unwrap()),
        IDLE,
        ("CLAUDE_CONFIG_DIR", talks.to_str().unwrap()),
    ];
    let op = garenne_pty::proto::Op::Spawn {
        cmd: [&[env!("CARGO_BIN_EXE_garenne")], cmd].concat().iter().map(|c| c.to_string()).collect(),
        cwd: Some(cwd.to_string_lossy().into()),
        env: Some(env.map(|(k, v)| (k.to_string(), v.to_string())).into()),
        cols: 80,
        rows: 24,
        status_token: None,
    };
    let v = raw(sock, &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op });
    v["id"].as_str().unwrap_or_else(|| panic!("{v}")).to_string()
}

/// プロセス `pid` の、直の子の pid(`pgrep` と `ps` は、nix のビルドの中に無い)
#[cfg(target_os = "macos")]
fn children(pid: i64) -> Vec<i64> {
    const PROC_PPID_ONLY: u32 = 6;
    let mut pids = [0 as libc::pid_t; 256];
    let size = std::mem::size_of_val(&pids) as libc::c_int;
    let n = unsafe { libc::proc_listpids(PROC_PPID_ONLY, pid as u32, pids.as_mut_ptr().cast(), size) };
    let n = usize::try_from(n).unwrap() / size_of::<libc::pid_t>();
    pids[..n].iter().filter(|p| **p > 0).map(|p| i64::from(*p)).collect()
}

#[cfg(not(target_os = "macos"))]
fn children(pid: i64) -> Vec<i64> {
    let parent = |p: i64| -> Option<i64> {
        let stat = std::fs::read_to_string(format!("/proc/{p}/stat")).ok()?;
        // 名前(括弧の中)のあとは、様子・親の pid
        stat[stat.rfind(')')? + 1..].split_whitespace().nth(1)?.parse().ok()
    };
    let all = std::fs::read_dir("/proc").unwrap().filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok());
    all.filter(|p| parent(*p) == Some(pid)).collect()
}

/// プロセス `pid` のコマンドの名前(もういなければ空)
#[cfg(target_os = "macos")]
fn command_of(pid: i64) -> String {
    let mut buf = [0u8; 256];
    let n = unsafe { libc::proc_name(pid as libc::c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    String::from_utf8_lossy(&buf[..usize::try_from(n).unwrap_or(0)]).into_owned()
}

#[cfg(not(target_os = "macos"))]
fn command_of(pid: i64) -> String {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default().trim().to_string()
}

/// ペインで始めたタスクリード(作り方は、ファイルの先頭)
struct PaneLead {
    lead: Lead,
    /// ペインの PTY ホストの中の ID(ラッパーが動いている)
    pty: String,
    wrapper: i64,
    claude: i64,
}

impl PaneLead {
    /// ペインで始め、ダミーの claude が待つところ(`sleep`)まで進み、タスクリードとして動いているのを待つ
    fn new(f: &Field, pane: &Pane, title: &str) -> PaneLead {
        let l = &f.l;
        let lead = f.lead(title);
        let (id, conv) = (&lead.id, format!("conv-{}", lead.id));
        let cwd = PathBuf::from(view(l, id)["cwd"].as_str().unwrap());
        ok(&l.cli(&["stop", id]));
        until("テストの用意:`garenne stop` で止めたのに、一覧で動いたまま", || {
            view(l, id)["state"] != "running"
        });
        let out = forget(l, id);
        let pty = spawn(l, &pane.1, &cwd, &["wrap", "claude", "--resume", &conv]);
        until("テストの用意:ペインで、ダミーの claude が、同じ ID で起動されない", || {
            out.exists() || !held(&pane.1, &pty)["exit"].is_null()
        });
        assert!(out.exists(), "テストの用意:ペインのラッパーが終わった: {}", held(&pane.1, &pty));
        let wrapper = held(&pane.1, &pty)["pid"].as_i64().expect("テストの用意:ペインのラッパーの pid が無い");
        let mut claude = None;
        until("テストの用意:ペインのダミーの claude が、待つところまで進まない", || {
            claude = children(wrapper).into_iter().next();
            // nix の `sleep` は `coreutils` へのリンクで、macOS では、リンクの先の名前になる
            claude.is_some_and(|c| ["sleep", "coreutils"].contains(&command_of(c).as_str()))
        });
        let v = view(l, id);
        assert_eq!(
            (v["state"].as_str(), v["role"].as_str(), v["conversation"].as_str(), v["pane"] == true),
            (Some("running"), Some("lead"), Some(conv.as_str()), true),
            "テストの用意:ペインで始めたものが、同じ会話のタスクリードとして動いていない: {v}"
        );
        still_open(l, &lead);
        PaneLead { claude: claude.unwrap(), lead, pty, wrapper }
    }
}

/// 1. サーバーが始めたタスクリードのタスクを、わけを付けて中断する。終了コード 0。タスクリードのプロセスが終わる。`paused` に時刻と
/// わけが出る。タスクは開いたまま、worktree も残る
#[test]
fn pausing_a_task_records_the_time_and_the_reason_and_stops_its_lead() {
    let f = Field::new();
    let l = &f.l;
    let lead = f.lead("Alpha");
    let pid = agent_pid(l, &lead.id);
    let before = now_ms();
    let o = pause(l, None, &lead.task, &["--reason", WHY]);
    let after = now_ms();
    succeeded(&o);
    gone(l, &lead.id, pid);
    let at = paused_at(l, &lead.task);
    assert!((before..=after).contains(&at), "`at_ms` が、中断した時刻でない: {at}({before}〜{after} のはず)");
    let p = paused(l, &lead.task);
    assert_eq!(p["reason"], WHY, "{p}");
    assert!(p["human"].is_null(), "付けていない `human` がある: {p}");
    still_open(l, &lead);
}

/// 1. わけは、付けなくてもよい。ほかのタスクは、止まらず、中断もされない
#[test]
fn pausing_without_a_reason_works_and_leaves_the_other_tasks_alone() {
    let f = Field::new();
    let l = &f.l;
    let (a, b) = (f.lead("Alpha"), f.lead("Beta"));
    let (a_pid, b_pid) = (agent_pid(l, &a.id), agent_pid(l, &b.id));
    succeeded(&pause(l, None, &a.task, &[]));
    gone(l, &a.id, a_pid);
    paused_at(l, &a.task);
    let p = paused(l, &a.task);
    assert!(p["reason"].is_null(), "付けていない `reason` がある: {p}");
    not_stopped(l, &b.id, b_pid);
    not_paused(l, &b.task);
}

/// 2. 中断したあと、`garenne resume --all`。始まらない。結果に、そのタスクリードの ID と `garenne task resume <タスクの ID>` が
/// 出る。ほかに失敗が無いので、終了コード 0
#[test]
fn a_paused_lead_is_not_resumed_by_all_and_the_result_tells_how() {
    let f = Field::new();
    let l = &f.l;
    let (a, out) = f.paused_lead("Alpha");
    let o = resume_all(l);
    not_started(l, &a.id, &out);
    tells_how_to_unpause(&o, &a);
    succeeded(&o);
    paused_at(l, &a.task);
}

/// 3. 中断したあと、サーバーと PTY ホストを終わらせて、サーバーを始め直す。`paused` が残り、`garenne resume --all` で始まらない。
/// 中断していないほうは、始まる
#[test]
fn a_pause_outlives_a_reboot() {
    let mut f = Field::new();
    let b = f.lead("Beta");
    let (a, a_out) = f.paused_lead("Alpha");
    let was = paused(&f.l, &a.task);
    let b_pid = agent_pid(&f.l, &b.id);
    forget(&f.l, &b.id);
    f.reboot(&[b_pid]);
    let l = &f.l;
    assert_eq!(paused(l, &a.task), was, "中断の記録が、始め直す前と違う");
    not_paused(l, &b.task);
    let o = resume_all(l);
    resumed(l, &b);
    not_started(l, &a.id, &a_out);
    tells_how_to_unpause(&o, &a);
    succeeded(&o);
    assert_eq!(paused(l, &a.task), was);
}

/// 4. `garenne task resume <ID>`。同じ ID・会話・ロールで始まる。`paused` が消える
#[test]
fn resuming_a_paused_task_starts_its_lead_from_the_same_conversation() {
    let f = Field::new();
    let l = &f.l;
    let (a, _) = f.paused_lead("Alpha");
    succeeded(&unpause(l, None, &a.task, &[]));
    resumed(l, &a);
    not_paused(l, &a.task);
}

/// 5. 中断したタスクのタスクリードを `garenne resume <セッションの ID>` で戻す。始まる。`paused` が消える
#[test]
fn resuming_the_lead_by_its_session_id_ends_the_pause() {
    let f = Field::new();
    let l = &f.l;
    let (a, _) = f.paused_lead("Alpha");
    succeeded(&resume(l, &a.id));
    resumed(l, &a);
    not_paused(l, &a.task);
}

/// 6. もう終わっているタスクリードのタスクを中断する。終了コード 0。記録だけが付く。`garenne resume --all` で始まらない
#[test]
fn a_task_whose_lead_has_already_ended_can_be_paused() {
    let f = Field::new();
    let l = &f.l;
    let (a, out) = f.ended_lead("Alpha");
    succeeded(&pause(l, None, &a.task, &["--reason", WHY]));
    paused_at(l, &a.task);
    assert_eq!(paused(l, &a.task)["reason"], WHY);
    not_started(l, &a.id, &out);
    still_open(l, &a);
    let o = resume_all(l);
    not_started(l, &a.id, &out);
    tells_how_to_unpause(&o, &a);
    succeeded(&o);
}

/// 7. 実装のセッション・タスクリードが中断を頼む(`--human` を添えても)。メインエージェントが `--human` 無しで頼む。どれもエラーで、
/// 何も止めず、記録も付かない。同じタスクを、人は中断できる
#[test]
fn only_the_human_or_the_desk_with_the_words_of_the_human_can_pause() {
    let f = Field::new();
    let l = &f.l;
    let (a, other) = (f.lead("Alpha"), f.lead("Beta"));
    let implement = idle(l, Some(&a.id), "implement");
    let desk = idle(l, None, "desk");
    let pid = agent_pid(l, &a.id);
    let with: &[&str] = &["--human", SAID];
    for (who, from, more) in [
        ("実装のセッション", &implement, &[][..]),
        ("実装のセッション(--human あり)", &implement, with),
        ("そのタスクのタスクリード", &a.id, &[]),
        ("そのタスクのタスクリード(--human あり)", &a.id, with),
        ("ほかのタスクのタスクリード", &other.id, &[]),
        ("ほかのタスクのタスクリード(--human あり)", &other.id, with),
        ("メインエージェント(--human 無し)", &desk, &[]),
    ] {
        let o = pause(l, Some(from), &a.task, more);
        assert!(o.status.code().is_some_and(|c| c != 0), "{who} が中断できた: {o:?}");
        not_paused(l, &a.task);
    }
    not_stopped(l, &a.id, pid);
    // エラーのわけは、頼んだ者
    succeeded(&pause(l, None, &a.task, &[]));
    gone(l, &a.id, pid);
    paused_at(l, &a.task);
}

/// 「頼めるのは人」は、`garenne task resume` にも掛かる。ほかのタスクのタスクリードと、`--human` 無しのメインエージェントは
/// エラーで、始まらず、中断は残る。メインエージェントは、人の言葉を添えれば頼める
#[test]
fn only_the_human_or_the_desk_with_the_words_of_the_human_can_resume() {
    let f = Field::new();
    let l = &f.l;
    let other = f.lead("Beta");
    let desk = idle(l, None, "desk");
    let (a, out) = f.paused_lead("Alpha");
    let was = paused(l, &a.task);
    for (from, more) in [(&other.id, &[][..]), (&other.id, &["--human", "再開して"]), (&desk, &[])] {
        failed(&unpause(l, Some(from), &a.task, more));
        assert_eq!(paused(l, &a.task), was);
    }
    not_started(l, &a.id, &out);
    succeeded(&unpause(l, Some(&desk), &a.task, &["--human", "再開して"]));
    resumed(l, &a);
    not_paused(l, &a.task);
}

/// 8. メインエージェントが `--human "止めておいて"` を添えて頼む。中断する。`paused` の `human` に、その言葉が残る
#[test]
fn the_desk_can_pause_with_the_words_of_the_human() {
    let f = Field::new();
    let l = &f.l;
    let a = f.lead("Alpha");
    let desk = idle(l, None, "desk");
    let (pid, desk_pid) = (agent_pid(l, &a.id), agent_pid(l, &desk));
    succeeded(&pause(l, Some(&desk), &a.task, &["--human", SAID]));
    gone(l, &a.id, pid);
    paused_at(l, &a.task);
    let p = paused(l, &a.task);
    assert_eq!(p["human"], SAID, "{p}");
    still_open(l, &a);
    // 頼んだメインエージェントは、そのまま
    not_stopped(l, &desk, desk_pid);
    assert_eq!(view(l, &desk)["role"], "desk");
}

/// 9. 終わったタスク・無いタスクを中断する。エラー。開いているタスクは、中断できる
#[test]
fn a_closed_or_unknown_task_cannot_be_paused() {
    let f = Field::new();
    let l = &f.l;
    let (z, a) = (f.lead("Zeta"), f.lead("Alpha"));
    ok(&l.cli(&["task", "done", &z.task]));
    ok(&l.cli(&["task", "clean", &z.task]));
    until("テストの用意:タスクが終わらない", || task_json(l, &z.task)["closed"] == true);
    failed(&pause(l, None, &z.task, &[]));
    not_paused(l, &z.task);
    // 形は正しいが、無いタスク
    let none = format!("{}0", a.task);
    assert!(!l.cli(&["task", "show", &none, "--json"]).status.success(), "テストの用意:タスク {none} がある");
    failed(&pause(l, None, &none, &[]));
    not_paused(l, &a.task);
    // エラーのわけは、タスクの状態
    succeeded(&pause(l, None, &a.task, &[]));
    paused_at(l, &a.task);
}

/// 10. 中断しているタスクを、もう一度中断する。終了コード 0。`at_ms` は初めのまま
#[test]
fn pausing_again_keeps_the_first_time() {
    let f = Field::new();
    let l = &f.l;
    let (a, out) = f.paused_lead("Alpha");
    let first = paused_at(l, &a.task);
    // 書き直せば、違う時刻になるように
    until("テストの用意:時刻が進まない", || now_ms() > first + 10);
    succeeded(&pause(l, None, &a.task, &["--reason", WHY]));
    assert_eq!(paused_at(l, &a.task), first, "中断した時刻が、変わった");
    not_started(l, &a.id, &out);
}

/// 11. 続きから始められないとき(作業フォルダが無い)の `garenne task resume`。終了コードは 0 でない。`paused` は残る。
/// 作業フォルダを戻すと、始まる
#[test]
fn a_task_that_cannot_be_resumed_stays_paused() {
    let f = Field::new();
    let l = &f.l;
    let (a, out) = f.paused_lead("Alpha");
    let was = paused(l, &a.task);
    let (at, away) = (PathBuf::from(view(l, &a.id)["cwd"].as_str().unwrap()), l.core.dir.join("away"));
    std::fs::rename(&at, &away).unwrap();
    let o = unpause(l, None, &a.task, &[]);
    failed(&o);
    not_started(l, &a.id, &out);
    assert_eq!(paused(l, &a.task), was, "始められなかったのに、中断の記録が変わった");
    // エラーのわけは、作業フォルダ
    std::fs::rename(&away, &at).unwrap();
    succeeded(&unpause(l, None, &a.task, &[]));
    resumed(l, &a);
    not_paused(l, &a.task);
}

/// 12. シェルのペインで始めたタスクリードのタスクを中断する。終了コード 0。記録が付く。サーバーは、ペインのプロセスを止めない。
/// 結果に、ペインで終わらせるよう出る
#[test]
fn pausing_a_task_whose_lead_runs_in_a_pane_records_it_but_does_not_stop_the_pane() {
    let f = Field::new();
    let l = &f.l;
    let pane = Pane::new(&l.core.dir);
    let p = PaneLead::new(&f, &pane, "Epsilon");
    let o = pause(l, None, &p.lead.task, &["--reason", WHY]);
    succeeded(&o);
    assert!(said(&o).contains("ペイン"), "結果に、ペインで終わらせるよう出ていない: {}", said(&o));
    paused_at(l, &p.lead.task);
    assert_eq!(paused(l, &p.lead.task)["reason"], WHY);
    not_stopped(l, &p.lead.id, p.claude);
    assert!(alive(p.wrapper), "ペインのラッパーを止めた");
    assert!(held(&pane.1, &p.pty)["exit"].is_null(), "ペインが終わった");
    still_open(l, &p.lead);
}

/// 12. そのあと、ペインの claude が SIGHUP で終わる(ペインを閉じた・Mac を再起動した)。中断しているので、`garenne resume --all` で
/// 始まらない
#[test]
fn a_paused_pane_lead_that_ended_with_sighup_is_not_resumed_by_all() {
    let f = Field::new();
    let l = &f.l;
    let pane = Pane::new(&l.core.dir);
    let p = PaneLead::new(&f, &pane, "Epsilon");
    succeeded(&pause(l, None, &p.lead.task, &[]));
    let out = forget(l, &p.lead.id);
    kill("-HUP", p.claude);
    until("テストの用意:ペインのラッパーが終わらない", || !held(&pane.1, &p.pty)["exit"].is_null());
    gone(l, &p.lead.id, p.claude);
    let o = resume_all(l);
    not_started(l, &p.lead.id, &out);
    tells_how_to_unpause(&o, &p.lead);
    succeeded(&o);
    paused_at(l, &p.lead.task);
}

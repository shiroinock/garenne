//! 受け入れテスト:タスクの中断で、タスクのエージェントの全部とワークフローが止まる(`garenne task pause`・`garenne task resume`。
//! チケット tk-j4wvpt の、追加の仕様)
//!
//! 実装する者でない者が、実装の前に書いた。仕様の場面 13〜18 を、それぞれ1つ以上のテストにした(番号は、テストの上のコメント)。
//! 場面 1〜12 は `pause_accept.rs`。書いたときのコミット(6516700f)では、中断はタスクリードだけを止めるので、このファイルの
//! テストは全部失敗する。
//!
//! # 入れ方
//! このファイルを、変えずに `crates/garenne/tests/core/pause_all_accept.rs` に置き、`crates/garenne/tests/core/main.rs` に
//! `mod pause_all_accept;` を1行足す。実行は `cargo test -p garenne --test core pause_all_accept::`。
//!
//! # 外から見ているもの
//! - コマンドの終了コードと、出力(標準出力と標準エラーを、つないだもの)
//! - `garenne task show <ID> --json` の `paused`・`lead`・`closed`・`flow`(`flow` は、用意ができたかと、最後まで済んだかだけ)
//! - `garenne sessions --json`・エージェントと段のコマンドのプロセスの pid・ダミーの claude が起動された記録
//! - 段のコマンドが、worktree の `deps/`(git が無視するフォルダ)に書くファイル
//!
//! # 仕様があいまいで、テストを書いた者が決めた所
//! - 場面 13:仕様の例は実装のセッションだけだが、「実装・レビューのエージェントも止まり」とあるので、タスクリードが始めた
//!   レビューのセッションも見る。「ほかのタスク」には、タスクの外のメインエージェントも入れる。
//! - 場面 13 の補い(番号の無い「ペインのエージェントは、止めずに、ペインで終わらせるよう出す」):実装のセッションがペインで
//!   動いているとき。出力に「ペイン」と、そのセッションの ID が入ることを見る(ID が無いと、どれを終わらせるのか分からない)。
//! - 場面 14:タスクリードは SIGTERM で終わらせる(`garenne stop` ではない)。
//! - 場面 15:タスクリードが始まったことを確かめ、そのあと 1 秒待っても、実装のセッションが始まっていないことを見る。
//! - 場面 16:中断が止めたものと、中断の前に自分で終わっていたものの、両方を見る。頼むのは人。後のほうでは、メインエージェントも。
//! - 場面 17:コマンドは、`sh` と、その裏の子(`sleep`)の両方が終わることを見る。続きから進むとき、途中で止めたコマンドは、
//!   もう一度実行されるとした(途中から続ける方法は無い)。止めたことは「検査に落ちた」ではないので、前の段に戻らずに進む。
//!   中断しているあいだの `flow` の様子の名前と、やり直しの記録のしかたは、決めつけない。
//! - 場面 18:「前の段が済む」は、エージェントの段を、人が `garenne task flow done` で済ませることで作る。中断しているあいだの
//!   `flow done` が、受け付けられるかエラーになるかは仕様に無いので、どちらでもよい。エラーだったら、解いたあとにもう一度頼む。
//! - 場面 18 の補い:段のコマンドが、重い処理の順番を待っているあいだに中断したら、順番が来ても実行されない。
//!
//! # 時間で決めている所
//! 時間で決めるわけ:「始まらない」「止めない」「進まない」ことは、待つ長さを決めないと確かめられない。1 秒待って見る
//! (`pause_accept.rs` と同じ)。ワークフローのテストは、止まったワークフローを進め直す見回りの間を 200 ミリ秒にして、
//! 待つあいだに何度も動くようにする。プロセスが終わるのは、コマンドが返ったあとでもよいとし、60 秒まで待つ。
//!
//! # 直してよい所
//! - ヘルパーの中身(入口の引数の並びが変わったとき、ほかのファイルと共通にするとき)。多くは、`pause_accept.rs` の公開されて
//!   いないものと同じ中身
//!
//! # 直してはいけない所
//! - それぞれのテストが確かめる中身(テストの上のコメント)と、それを見るヘルパー(`started`・`not_started`・`gone`・`ended`・
//!   `no_progress` など)の確かめの行
//! - テストを消す・`#[ignore]` を付ける・確かめの行を外すこと。実装と合わない所があれば、メインエージェントに聞く
//!
//! # 決めていないので、見ていないもの
//! - 中断しているあいだの通知・push・報告(エージェントとワークフローが止まっていることだけを見る)
//! - 中断しているあいだの `garenne start` と `garenne task flow start`・`retry`・`stop`
//! - レビュー・動作確認・マージの段(サーバーが実行するもの)の途中での中断

use crate::harness::*;
use crate::queue::queue_run;
use std::path::{Path, PathBuf};
use std::process::{Child, Output, Stdio};
use std::time::{Duration, Instant};

const IDLE: (&str, &str) = ("GARENNE_FAKE_IDLE", "1");
/// ワークフローを進め直す見回りの間(ファイルの先頭)
const POLL: (&str, &str) = ("GARENNE_TASK_POLL_MS", "200");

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

/// `garenne resume <セッションの ID>` を、`from`(無ければ人)が頼む
fn resume(l: &Launcher, from: Option<&str>, id: &str) -> Output {
    cli(l, from, &["resume", id])
}

/// `garenne task show <task> --json` の `paused`(無ければ null)
fn paused(l: &Launcher, task: &str) -> serde_json::Value {
    task_json(l, task)["paused"].clone()
}

/// 中断が記録されている。返すのは `paused`
#[track_caller]
fn is_paused(l: &Launcher, task: &str) -> serde_json::Value {
    let p = paused(l, task);
    assert!(p["at_ms"].is_u64(), "タスク {task} の `paused` に、時刻(`at_ms`)が無い: {p}");
    p
}

#[track_caller]
fn not_paused(l: &Launcher, task: &str) {
    let p = paused(l, task);
    assert!(p.is_null(), "タスク {task} に、中断の記録がある: {p}");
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
fn idle(l: &Launcher, from: Option<&str>, role: &str, more: &[&str]) -> String {
    let args = [&["start", "claude", "--role", role], more, &["最初の頼み"]].concat();
    let id = ok(&cli(l, from, &args)).trim().to_string();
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
        Field::on(Launcher::new())
    }

    fn on(l: Launcher) -> Field {
        let repo = repo_with_origin(&std::fs::canonicalize(&l.core.dir).unwrap());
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

    /// タスクリード `lead` が、タスクの worktree で、ロール `role` のセッションを始める。手が空くのを待つ
    fn member(&self, lead: &Lead, role: &str) -> String {
        let l = &self.l;
        let at = worktree(l, &lead.task);
        let id = idle(l, Some(&lead.id), role, &["--cwd", at.to_str().unwrap()]);
        let (out, v) = (l.out_of("claude", &id), view(l, &id));
        assert!(
            out.contains(&format!("ENV GARENNE_TASK_ID={}", lead.task)),
            "テストの用意:{id} が、タスク {} に入っていない: {out:?}",
            lead.task
        );
        assert_eq!((v["state"].as_str(), v["role"].as_str()), (Some("running"), Some(role)), "テストの用意:{v}");
        id
    }
}

fn worktree(l: &Launcher, task: &str) -> PathBuf {
    let t = task_json(l, task);
    PathBuf::from(t["worktree"].as_str().unwrap_or_else(|| panic!("テストの用意:worktree が無い: {t}")))
}

/// セッション `id` のプロセスを SIGTERM で終わらせ、一覧に出るまで待つ(用意)
fn end_by_itself(l: &Launcher, id: &str) {
    let pid = agent_pid(l, id);
    kill("-TERM", pid);
    wait_dead(pid);
    until("テストの用意:終わったことが、一覧に出ない", || view(l, id)["state"] == "exited");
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

/// プロセス `pid` が終わった
#[track_caller]
fn ended(what: &str, pid: i64) {
    until(&format!("中断したのに、{what}(pid {pid})が終わらない"), || !alive(pid));
}

/// セッション `id` のプロセス `pid` が終わり、一覧でも動いていない
#[track_caller]
fn gone(l: &Launcher, what: &str, id: &str, pid: i64) {
    ended(what, pid);
    until("プロセスは終わったのに、一覧で動いたまま", || view(l, id)["state"] != "running");
}

/// 続きから始まった:ダミーの claude が、その会話の `--resume` で、同じ ID・同じタスク・同じロールで起動され、動いている
/// (`out` は `forget` が返した場所)
#[track_caller]
fn started(l: &Launcher, id: &str, task: &str, role: &str, out: &Path) {
    // 時間で決めるわけ:始まっていないことを、60 秒待たずに言う。コマンドは、始まってから返る想定
    let end = Instant::now() + Duration::from_secs(5);
    while !out.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(out.exists(), "{id} が、始まっていない(ダミーの claude が起動されていない)");
    let (out, conv) = (l.out_of("claude", id), format!("conv-{id}"));
    assert!(
        out.windows(2).any(|w| w[0] == "--resume" && w[1] == conv),
        "{id} を、会話 {conv} の続きから始めていない: {out:?}"
    );
    assert!(out.contains(&format!("ENV GARENNE_TASK_ID={task}")), "{id} を、同じタスクで始めていない: {out:?}");
    let v = view(l, id);
    assert_eq!((v["state"].as_str(), v["role"].as_str()), (Some("running"), Some(role)), "{v}");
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

/// 13. タスクリードと、そのタスクの実装・レビューのセッションが動いているタスクを中断する。終了コード 0。どのプロセスも終わる。
/// ほかのタスクのタスクリードと実装のセッション、メインエージェントは止まらない。タスクは開いたまま
#[test]
fn pausing_a_task_stops_every_agent_of_the_task_and_no_others() {
    let f = Field::new();
    let l = &f.l;
    let desk = idle(l, None, "desk", &[]);
    let (a, b) = (f.lead("Alpha"), f.lead("Beta"));
    let (implement, review) = (f.member(&a, "implement"), f.member(&a, "review"));
    let other = f.member(&b, "implement");
    let stops = [("タスクリード", &a.id), ("実装のセッション", &implement), ("レビューのセッション", &review)]
        .map(|(what, id)| (what, id, agent_pid(l, id)));
    let stays = [&b.id, &other, &desk].map(|id| (id, agent_pid(l, id)));
    succeeded(&pause(l, None, &a.task, &[]));
    for (what, id, pid) in stops {
        gone(l, what, id, pid);
    }
    for (id, pid) in stays {
        not_stopped(l, id, pid);
    }
    is_paused(l, &a.task);
    not_paused(l, &b.task);
    let t = task_json(l, &a.task);
    assert_eq!((t["lead"].as_str(), t["closed"] == true), (Some(a.id.as_str()), false), "{t}");
}

/// 13 の補い. 実装のセッションが、シェルのペインで動いている。サーバーが始めたタスクリードは止まる。ペインのものは止めず、結果に、
/// そのセッションをペインで終わらせるよう出る
#[test]
fn an_agent_in_a_pane_is_left_running_and_the_result_names_it() {
    let f = Field::new();
    let l = &f.l;
    let pane = Pane::new(&l.core.dir);
    let a = f.lead("Alpha");
    let implement = f.member(&a, "implement");
    // サーバーが始めたものを止め、同じ会話を、ペインで続ける(同じ ID になる)
    let cwd = PathBuf::from(view(l, &implement)["cwd"].as_str().unwrap());
    ok(&l.cli(&["stop", &implement]));
    until("テストの用意:`garenne stop` で止めたのに、一覧で動いたまま", || {
        view(l, &implement)["state"] != "running"
    });
    let out = forget(l, &implement);
    let pty = spawn(l, &pane.1, &cwd, &["wrap", "claude", "--resume", &format!("conv-{implement}")]);
    until("テストの用意:ペインで、ダミーの claude が、同じ ID で起動されない", || {
        out.exists() || !held(&pane.1, &pty)["exit"].is_null()
    });
    let wrapper = held(&pane.1, &pty)["pid"].as_i64().expect("テストの用意:ペインのラッパーの pid が無い");
    until("テストの用意:ペインのセッションの手が空かない", || {
        let v = view(l, &implement);
        v["state"] == "running" && v["pane"] == true && v["activity"]["state"] == "idle"
    });
    assert_eq!(view(l, &implement)["role"], "implement", "テストの用意:{}", view(l, &implement));
    let lead = agent_pid(l, &a.id);
    let o = pause(l, None, &a.task, &[]);
    succeeded(&o);
    gone(l, "タスクリード", &a.id, lead);
    is_paused(l, &a.task);
    not_stopped(l, &implement, wrapper);
    assert!(held(&pane.1, &pty)["exit"].is_null(), "ペインが終わった");
    let text = said(&o);
    assert!(
        text.contains("ペイン") && text.contains(&implement),
        "結果に、{implement} をペインで終わらせるよう出ていない: {text}"
    );
}

/// 14. タスクリードが先に終わっていて、実装のセッションだけが動いているタスクを中断する。実装のセッションも止まる
#[test]
fn pausing_stops_the_agents_left_after_the_lead_ended() {
    let f = Field::new();
    let l = &f.l;
    let a = f.lead("Alpha");
    let implement = f.member(&a, "implement");
    let pid = agent_pid(l, &implement);
    end_by_itself(l, &a.id);
    assert!(alive(pid), "テストの用意:タスクリードと一緒に、実装のセッションも終わった");
    succeeded(&pause(l, None, &a.task, &[]));
    gone(l, "実装のセッション", &implement, pid);
    is_paused(l, &a.task);
}

/// 15. 13 のあと `garenne task resume`。タスクリードだけが始まる。実装のセッションは始まらない
#[test]
fn resuming_the_task_starts_only_its_lead() {
    let f = Field::new();
    let l = &f.l;
    let a = f.lead("Alpha");
    let implement = f.member(&a, "implement");
    let (lead_pid, pid) = (agent_pid(l, &a.id), agent_pid(l, &implement));
    let (lead_out, out) = (forget(l, &a.id), forget(l, &implement));
    succeeded(&pause(l, None, &a.task, &[]));
    gone(l, "タスクリード", &a.id, lead_pid);
    gone(l, "実装のセッション", &implement, pid);
    succeeded(&unpause(l, None, &a.task, &[]));
    started(l, &a.id, &a.task, "lead", &lead_out);
    not_paused(l, &a.task);
    not_started(l, &implement, &out);
}

/// 16. 中断が止めた実装のセッションを、中断しているあいだに `garenne resume <ID>` で始めようとする。エラー。始まらない。`paused` は
/// 残る。中断を解いたあとなら始まる
#[test]
fn an_agent_stopped_by_the_pause_cannot_be_resumed_until_the_task_goes_on() {
    let f = Field::new();
    let l = &f.l;
    let a = f.lead("Alpha");
    let implement = f.member(&a, "implement");
    let pid = agent_pid(l, &implement);
    let out = forget(l, &implement);
    succeeded(&pause(l, None, &a.task, &[]));
    gone(l, "実装のセッション", &implement, pid);
    let was = is_paused(l, &a.task);
    failed(&resume(l, None, &implement));
    not_started(l, &implement, &out);
    assert_eq!(paused(l, &a.task), was, "中断の記録が変わった");
    succeeded(&unpause(l, None, &a.task, &[]));
    not_paused(l, &a.task);
    succeeded(&resume(l, None, &implement));
    started(l, &implement, &a.task, "implement", &out);
}

/// 16. 中断の前に、自分で終わっていた実装のセッションでも同じ。メインエージェントが頼んでも同じ
#[test]
fn an_agent_that_ended_before_the_pause_cannot_be_resumed_until_the_task_goes_on() {
    let f = Field::new();
    let l = &f.l;
    let desk = idle(l, None, "desk", &[]);
    let a = f.lead("Alpha");
    let implement = f.member(&a, "implement");
    end_by_itself(l, &implement);
    let out = forget(l, &implement);
    succeeded(&pause(l, None, &a.task, &[]));
    let was = is_paused(l, &a.task);
    for from in [Some(desk.as_str()), None] {
        failed(&resume(l, from, &implement));
        not_started(l, &implement, &out);
        assert_eq!(paused(l, &a.task), was, "中断の記録が変わった");
    }
    succeeded(&unpause(l, None, &a.task, &[]));
    not_paused(l, &a.task);
    succeeded(&resume(l, None, &implement));
    started(l, &implement, &a.task, "implement", &out);
}

/// ワークフローのあるタスク。段は、エージェントの `impl`、コマンドの `test`、コマンドの `next`。
///
/// `test` は、動くたびに `deps/ran` に1行足す。`deps/go` があればすぐに成功し、無ければ、`sh` と裏の子の PID を `deps/pids` に書いて
/// 待ち続ける。`next` は、動くたびに `deps/next` に1行足す
struct Flow {
    f: Field,
    lead: Lead,
    deps: PathBuf,
}

impl Flow {
    /// 始めて、`impl` の段の終わりを待つところまで進める
    fn new() -> Flow {
        let f = Field::on(Launcher::with_env(&[POLL]));
        let dir = f.l.core.dir.join("config/garenne/workflows");
        std::fs::create_dir_all(&dir).unwrap();
        let test = "mkdir -p deps; echo x >> deps/ran; if [ -e deps/go ]; then exit 0; fi; \
                    sleep 600 & echo $$ $! > deps/pids.new; mv deps/pids.new deps/pids; wait";
        let def = format!(
            "description = \"試し\"\n\
             [[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
             [[step]]\nid = \"test\"\nkind = \"script\"\nrun = [\"sh\", \"-c\", '{test}']\non_fail = \"impl\"\nmax_failures = 2\n\
             [[step]]\nid = \"next\"\nkind = \"script\"\nrun = [\"sh\", \"-c\", 'mkdir -p deps; echo x >> deps/next']\n"
        );
        std::fs::write(dir.join("mini.toml"), def).unwrap();
        let lead = f.lead("Alpha");
        let deps = worktree(&f.l, &lead.task).join("deps");
        ok(&f.l.cli(&["task", "flow", "start", "mini", "--task", &lead.task]));
        let flow = Flow { f, lead, deps };
        flow.wait("テストの用意:", |f| f["at"] == "impl" && f["status"]["state"] == "running");
        flow
    }

    /// `impl` の段を済ませる
    fn done(&self) -> Output {
        self.f.l.cli(&["task", "flow", "done", "1", "--task", &self.lead.task])
    }

    /// `test` のコマンドが待つところまで進める。返すのは、`sh` と裏の子の PID
    fn run_test(&self) -> [i64; 2] {
        ok(&self.done());
        let pids = self.deps.join("pids");
        until("テストの用意:段のコマンドが動かない", || pids.exists());
        let text = std::fs::read_to_string(pids).unwrap();
        let pids: Vec<i64> = text.split_whitespace().map(|p| p.parse().unwrap()).collect();
        let pids: [i64; 2] = pids.try_into().unwrap();
        assert!(pids.iter().all(|p| alive(*p)), "テストの用意:段のコマンドが、もう終わっている");
        assert_eq!((self.lines("ran"), self.lines("next")), (1, 0), "テストの用意");
        pids
    }

    /// これから動く `test` を、すぐに成功させる
    fn go(&self) {
        std::fs::create_dir_all(&self.deps).unwrap();
        std::fs::write(self.deps.join("go"), "").unwrap();
    }

    /// 段のコマンドが書いた行の数(動いた回数)
    fn lines(&self, file: &str) -> usize {
        std::fs::read_to_string(self.deps.join(file)).unwrap_or_default().lines().count()
    }

    #[track_caller]
    fn wait(&self, what: &str, want: impl Fn(&serde_json::Value) -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let f = task_json(&self.f.l, &self.lead.task)["flow"].take();
            if want(&f) {
                return;
            }
            assert!(Instant::now() < end, "{what}ワークフローが進まない: {f}\n{}", self.f.l.log());
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 中断したまま進んでいない:`test` が動いた回数は `ran` のままで、`next` は動いていない。1 秒待ってから見る
    #[track_caller]
    fn no_progress(&self, ran: usize) {
        // 時間で決めるわけ:遅れて進まないことを見る(ファイルの先頭)
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(self.lines("next"), 0, "中断しているのに、次の段のコマンドが動いた");
        assert_eq!(self.lines("ran"), ran, "中断しているのに、段のコマンドが動いた");
        is_paused(&self.f.l, &self.lead.task);
    }

    /// 最後まで進んだ:`next` が1回動き、ワークフローが済んだ
    #[track_caller]
    fn finishes(&self) {
        self.wait("中断を解いたのに、", |f| f["status"]["state"] == "done");
        assert_eq!(self.lines("next"), 1, "次の段のコマンドが動いた回数");
    }
}

/// 17. 段のコマンドが動いているワークフローのタスクを中断する。コマンドのプロセスが終わり、次の段に進まない。`garenne task resume` の
/// あと、ワークフローが続きから進み、次の段まで動く
#[test]
fn pausing_stops_the_command_of_a_step_and_the_workflow_goes_on_after_resuming() {
    let w = Flow::new();
    let l = &w.f.l;
    let [sh, child] = w.run_test();
    succeeded(&pause(l, None, &w.lead.task, &[]));
    ended("段のコマンド", sh);
    ended("段のコマンドの裏の子", child);
    w.go();
    w.no_progress(1);
    succeeded(&unpause(l, None, &w.lead.task, &[]));
    not_paused(l, &w.lead.task);
    w.finishes();
    assert_eq!(w.lines("ran"), 2, "止めた段のコマンドが動いた回数");
}

/// 17. 中断しているあいだに、サーバーを始め直しても進まない。そのあと `garenne task resume` で、次の段まで動く
#[test]
fn a_paused_workflow_does_not_go_on_when_the_server_restarts() {
    let mut w = Flow::new();
    let pids = w.run_test();
    succeeded(&pause(&w.f.l, None, &w.lead.task, &[]));
    for pid in pids {
        ended("段のコマンド", pid);
    }
    w.go();
    w.f.l.crash();
    w.f.l.restart_with(&[POLL]);
    w.no_progress(1);
    succeeded(&unpause(&w.f.l, None, &w.lead.task, &[]));
    w.finishes();
}

/// 18. 段と段のあいだ:中断しているあいだに、前の段(エージェントの段)が済んでも、次の段のコマンドは動かない。中断を解くと進む
#[test]
fn a_step_that_is_done_while_paused_does_not_start_the_next_one() {
    let w = Flow::new();
    let l = &w.f.l;
    w.go();
    succeeded(&pause(l, None, &w.lead.task, &[]));
    // 受け付けるか、エラーにするかは、決めていない
    let taken = w.done().status.success();
    w.no_progress(0);
    succeeded(&unpause(l, None, &w.lead.task, &[]));
    if !taken {
        ok(&w.done());
    }
    w.finishes();
}

/// 重い処理の順番を使っているコマンド。テストが途中で失敗しても、残さない
struct Holder(Child);

impl Holder {
    fn end(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.end();
    }
}

/// 18 の補い. 段のコマンドが、重い処理の順番を待っているあいだに中断する。順番が空いても動かない。中断を解くと進む
#[test]
fn a_command_waiting_for_its_turn_does_not_run_while_paused() {
    let w = Flow::new();
    let l = &w.f.l;
    let count = |k: &str| {
        let q: serde_json::Value = serde_json::from_str(&ok(&l.cli(&["queue", "--json"]))).unwrap();
        q[k].as_array().unwrap().len()
    };
    w.go();
    let mut first = Holder(queue_run(l, None, &["--", "sleep", "603"]));
    until("テストの用意:順番を使うコマンドが動かない", || count("running") == 1);
    ok(&w.done());
    until("テストの用意:段のコマンドが、順番を待たない", || count("waiting") == 1);
    succeeded(&pause(l, None, &w.lead.task, &[]));
    first.end();
    w.no_progress(0);
    succeeded(&unpause(l, None, &w.lead.task, &[]));
    w.finishes();
}

//! 受け入れテスト:終わったセッションを、同じ ID・同じ会話・同じロール・同じタスクのまま、会話の続きから始める(`garenne resume <ID>`)
//!
//! 実装する者でない者が、実装の前に書いた(チケット tk-j4wvpt)。`resume` のサブコマンドが無いあいだは、どのテストも失敗する
//! (clap が「知らないサブコマンド」として終了コード 2 で終わる。下のテストは、成功か、終了コード 1 とわけの文を求める)。
//!
//! # 入れ方
//! このファイルを、変えずに `crates/garenne/tests/core/resume_accept.rs` に置き、`crates/garenne/tests/core/main.rs` に
//! `mod resume_accept;` を1行足す(結合テストは、1つの実行ファイル `core` にまとめてある)。
//!
//! # 想定した入口
//! - `garenne resume <セッションの ID>`。頼んだ者は、ほかのコマンドと同じく環境変数 `GARENNE_SESSION_ID` で見分ける
//!   (無ければ人)。エージェントに渡す環境とターミナルの大きさは、`garenne relaunch` と同じく、頼んだ CLI のものを使う想定
//!   (テストは、CLI の環境に `GARENNE_FAKE_IDLE` と `CLAUDE_CONFIG_DIR` を入れて呼ぶ)。
//! - 成功:終了コード 0。コマンドが返ったときには、そのセッションが `garenne sessions --json` で `state` = `running`。
//! - 失敗:終了コード 1(`main` が `garenne: <わけ>` を標準エラーに書いて終わる、いまの決まり)。標準エラーに、下の定数の
//!   文が入る。何も始めない(偽の claude が起動されない)し、何も止めない。
//!
//! # 使った既存のヘルパー
//! - `crates/garenne/tests/core/harness.rs`(`crate::harness`):`Launcher::new`・`Launcher::cli`・`cli_as`・`cli_with`・
//!   `cli_at`・`out_of`・`sessions`、`Core::dir`、`ok`・`raw`・`task_json`・`repo_with_origin`・`wait_sock`・`wait_dead`・
//!   `alive`・`garenne`
//! - `crates/garenne/tests/core/tickets.rs`:`refused` と同じ形の確かめを、終了コードも見る `refused_for` としてこのファイルに置いた
//! - `crates/garenne/tests/core/relaunch.rs` の、公開されていないヘルパー(`env`・`cli`・`view`・`until`・`idle`・`ready`・
//!   `forget`・`spawn`・`held`・`signal`・`Pane`・`fail_to_resume`)は、呼べないので、同じ中身をこのファイルに置いた
//!   (`Pane` は `new` と `Drop` だけ。`fail_to_resume` は、失敗させずに回数だけ数える `count_resumes` にした)。
//!   実装のときに `relaunch.rs` のものを `pub` にして、こちらの重複を消してよい。
//! - 偽の claude・codex は、`Launcher` が `<dir>/bin/` に置くシェルスクリプト。起動されると、引数と環境の一部を
//!   `<dir>/claude.out.<セッションの ID>` に書く。`GARENNE_FAKE_IDLE` があると、手が空いたと知らせる。
//!
//! # 「終わった」状態の作り方
//! - 終了コードを残して終わったもの:PTY ホストの一覧にあるエージェントの pid に SIGTERM を送り、`state` が `exited` になるのを待つ(`end`)
//! - PTY ホストごと消えたもの:PTY ホストに SIGKILL(`relaunch.rs` の `a_session_whose_pty_host_is_gone_keeps_its_id_when_resumed` と同じ)
//! - シェルのペインで始めてペインごと消えたもの:ペインの代わりの、2つ目の PTY ホストを止める
//! - 終わったか分からないもの:PTY ホストに SIGSTOP(`the_id_is_not_taken_over_when_the_pty_host_cannot_be_asked` と同じ)
//!
//! # 直してよい所
//! - ヘルパーの呼び方(`resume`・`cli`・`end` などの中身。入口の引数の並びが変わったときなど)
//! - 下の定数(`ONLY_HUMAN_AND_DESK` など)の文。ただし、わけごとに別の文にし、変えたことをマージの報告に書く
//! - このファイルのヘルパーを `relaunch.rs` と共通にすること
//!
//! # 直してはいけない所
//! - それぞれのテストが確かめる中身:ID・会話の ID・ロール・タスクが同じであること、断るときに終了コード 1 で、何も始めず、
//!   何も止めないこと、頼めるのが人とメインエージェントだけであること、同時に頼んで始まるのが1つであること、
//!   質問が `garenne asks` に戻ること
//! - テストを消す・`#[ignore]` を付ける・確かめの行を外すこと。実装と合わない所があれば、メインエージェントに聞く

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

/// 標準エラーに入る、わけの文(失敗の種類ごとに1つ)
const ONLY_HUMAN_AND_DESK: &str = "人とメインエージェントだけ";
const RUNNING: &str = "動いている";
const NO_CONVERSATION: &str = "会話の ID";
const NO_FOLDER: &str = "作業フォルダが無い";
const NOT_CODEX: &str = "codex";
const ALREADY: &str = "もう";

const IDLE: (&str, &str) = ("GARENNE_FAKE_IDLE", "1");

/// 手が空いたと知らせる指定と、会話の記録の場所(人のものを見ないように)
fn env(l: &Launcher) -> [(&'static str, String); 2] {
    [(IDLE.0, IDLE.1.into()), ("CLAUDE_CONFIG_DIR", l.core.dir.join("claude-home").to_str().unwrap().into())]
}

fn cli(l: &Launcher, session: Option<&str>, args: &[&str]) -> Output {
    let env = env(l);
    l.cli_with(session, args, &env.each_ref().map(|(k, v)| (*k, v.as_str())))
}

/// 人が頼む
fn resume(l: &Launcher, id: &str) -> Output {
    cli(l, None, &["resume", id])
}

/// セッション `from` の中から頼む
fn resume_from(l: &Launcher, from: &str, id: &str) -> Output {
    cli(l, Some(from), &["resume", id])
}

fn view(l: &Launcher, id: &str) -> serde_json::Value {
    l.sessions().into_iter().find(|s| s["id"] == id).unwrap()
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 会話の ID まで届き、手の空いた、偽の Claude Code
fn idle(l: &Launcher, role: &str) -> String {
    let id = ok(&cli(l, None, &["start", "claude", "--role", role, "最初の頼み"])).trim().to_string();
    ready(l, &id);
    id
}

fn ready(l: &Launcher, id: &str) {
    ok(&l.cli_as(Some(id), &["conversation", &format!("conv-{id}")]));
    let talks = l.core.dir.join("claude-home/projects/work");
    std::fs::create_dir_all(&talks).unwrap();
    std::fs::write(talks.join(format!("conv-{id}.jsonl")), "").unwrap();
    until("手が空かない", || view(l, id)["activity"]["state"] == "idle");
}

/// 起動されたかを見るため、偽の claude・codex が書いたファイルを消す。返すのは、そのファイルの場所
fn forget(l: &Launcher, name: &str, id: &str) -> PathBuf {
    l.out_of(name, id);
    let p = l.core.dir.join(format!("{name}.out.{id}"));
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

/// エージェントのプロセスを終わらせ、終了コードを残して終わった(`exited`)と分かるまで待つ。`garenne stop` は使わない
fn end(l: &Launcher, id: &str) {
    let pid = agent_pid(l, id);
    kill("-TERM", pid);
    wait_dead(pid);
    until("終わったことが、一覧に出ない", || view(l, id)["state"] == "exited");
    assert_ne!(view(l, id)["stopped"], true, "人が止めたことになっている");
}

/// サーバーの PTY ホストにシグナルを送る。返すのは、その pid
fn signal(l: &Launcher, sig: &str) -> i64 {
    let pid: i64 = std::fs::read_to_string(l.core.dir.join("pty.pid")).unwrap().trim().parse().unwrap();
    kill(sig, pid);
    pid
}

/// 断られた:終了コード 1 で、標準エラーにわけ `why` がある(サブコマンドが無いときの終了コード 2 を、断られたことにしない)
fn refused_for(o: &Output, why: &str) {
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.code() == Some(1) && err.contains(why), "「{why}」で断られていない: {o:?}");
}

/// 動いていないままで、偽のエージェントは起動されていない(`out` は `forget` が返した場所)
fn nothing_started(l: &Launcher, id: &str, out: &Path) {
    assert_ne!(view(l, id)["state"], "running", "{}", view(l, id));
    assert!(!out.exists(), "断ったのに、エージェントを起動した: {}", std::fs::read_to_string(out).unwrap_or_default());
}

/// 続きから始まった:偽の claude が、その会話の `--resume` で、同じ ID のまま起動され、動いている
fn resumed(l: &Launcher, id: &str, role: &str) -> Vec<String> {
    let out = l.out_of("claude", id);
    let conv = format!("conv-{id}");
    assert!(out.windows(2).any(|w| w[0] == "--resume" && w[1] == conv), "続きから始めていない: {out:?}");
    assert!(out.contains(&format!("ENV GARENNE_SESSION_ID={id}")), "{out:?}");
    // 最初の頼みは、もう一度渡さない
    assert!(!out.iter().any(|a| a.contains("最初の頼み")), "{out:?}");
    let v = view(l, id);
    assert_eq!(
        (v["state"].as_str(), v["role"].as_str(), v["conversation"].as_str(), v["stopped"] == true),
        (Some("running"), Some(role), Some(conv.as_str()), false),
        "{v}"
    );
    // 新しい ID のセッションを作っていない
    let same: Vec<_> = l.sessions().into_iter().filter(|s| s["conversation"] == conv.as_str()).collect();
    assert_eq!(same.len(), 1, "{same:?}");
    out
}

/// 偽の claude が `--resume` で起動された回数を、ファイルに書かせる。返すのは、そのファイル
fn count_resumes(l: &Launcher) -> PathBuf {
    let (bin, tries) = (l.core.dir.join("bin/claude"), l.core.dir.join("tries"));
    let text = std::fs::read_to_string(&bin).unwrap();
    let count = format!("#!/bin/sh\ncase \"$*\" in *--resume*) echo x >> '{}';; esac\n", tries.display());
    // 動いているシェルが読んでいるファイルを書き換えないように、別のファイルにしてから替える
    let new = l.core.dir.join("claude.new");
    std::fs::copy(&bin, &new).unwrap();
    std::fs::write(&new, text.replacen("#!/bin/sh\n", &count, 1)).unwrap();
    std::fs::rename(&new, &bin).unwrap();
    tries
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
        let _ = std::process::Command::new("kill").arg(self.0.id().to_string()).status();
        let _ = self.0.wait();
    }
}

/// PTY ホスト `sock` に、`garenne <cmd>` を動かすセッションを作る(ペインで人が打つ代わり)
fn spawn(l: &Launcher, sock: &Path, cmd: &[&str]) -> String {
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
        cwd: Some(dir.to_string_lossy().into()),
        env: Some(env.map(|(k, v)| (k.to_string(), v.to_string())).into()),
        cols: 80,
        rows: 24,
        status_token: None,
    };
    let v = raw(sock, &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op });
    v["id"].as_str().unwrap_or_else(|| panic!("{v}")).to_string()
}

/// 1. 終わったセッションを resume すると、ID・会話の ID・ロール・タスクが同じで、動いている
#[test]
fn a_resumed_session_keeps_its_id_conversation_role_and_task_and_is_running() {
    let l = Launcher::new();
    let repo = repo_with_origin(&l.core.dir);
    let task = ok(&l.cli_with(None, &["task", "new", "--cwd", repo.to_str().unwrap(), "最初の頼み"], &[IDLE]));
    let task = task.trim();
    let id = task_json(&l, task)["lead"].as_str().unwrap().to_string();
    ready(&l, &id);
    // 読んでいない通知も残る
    ok(&l.cli_as(Some("impl-x"), &["notify", "--to", &id, "--kind", "report", "まだ読んでいない"]));
    // ロールは、終わると一覧から外れるので、終わる前に見ておく
    let (was, tasks) = (view(&l, &id), task_json(&l, task));
    assert_eq!(was["role"], "lead");
    forget(&l, "claude", &id);
    end(&l, &id);
    ok(&resume(&l, &id));
    let out = resumed(&l, &id, "lead");
    assert!(out.contains(&format!("ENV GARENNE_TASK_ID={task}")), "{out:?}");
    let now = view(&l, &id);
    for k in ["conversation", "role", "cwd", "agent"] {
        assert_eq!(now[k], was[k], "{k}");
    }
    assert_ne!(now["pty"], was["pty"], "前の、終わったプロセスを指したまま");
    let t = task_json(&l, task);
    assert_eq!((&t["lead"], &t["sessions"], &t["closed"]), (&tasks["lead"], &tasks["sessions"], &tasks["closed"]));
    let peek = ok(&l.cli(&["inbox", "--peek", "--session", &id, "--json"]));
    assert!(peek.contains("まだ読んでいない"), "{peek}");
}

/// 2. 戻ったあと、そのセッションが聞いていた答え待ちの質問が、また asks に出る
#[test]
fn the_open_question_of_a_resumed_session_is_listed_in_asks_again() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let ask = ["ask", "続きも出すか", "--option", "出す", "出すになる", "--option", "出さない", "出さないになる"];
    let q = ok(&l.cli_as(Some(&id), &ask)).trim().to_string();
    assert!(ok(&l.cli(&["asks"])).contains(&q));
    end(&l, &id);
    ok(&resume(&l, &id));
    resumed(&l, &id, "lead");
    until("戻ったセッションの質問が、asks に出ない", || ok(&l.cli(&["asks"])).contains(&q));
    // 出し直した別の質問でなく、もとの質問が1つだけ
    let list: Vec<serde_json::Value> = serde_json::from_str(&ok(&l.cli(&["asks", "--json"]))).unwrap();
    assert_eq!(list.iter().filter(|a| a.to_string().contains(&q)).count(), 1, "{list:?}");
    assert_eq!(list.len(), 1, "{list:?}");
}

/// 3. 動いているセッションへの resume は、エラーで、何も止めず、何も始めない
#[test]
fn resume_of_a_running_session_is_refused_and_nothing_is_stopped_or_started() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let (pty, pid) = (view(&l, &id)["pty"].clone(), agent_pid(&l, &id));
    let out = forget(&l, "claude", &id);
    refused_for(&resume(&l, &id), RUNNING);
    let v = view(&l, &id);
    assert_eq!((&v["pty"], v["state"].as_str(), v["role"].as_str()), (&pty, Some("running"), Some("lead")), "{v}");
    assert!(alive(pid), "動いていたエージェントを止めた");
    assert!(!out.exists(), "動いているのに、もう1つ起動した");
}

/// 終わったか分からないセッション(PTY ホストが答えない)への resume は、エラーで、何も始めない
#[test]
fn resume_is_refused_when_it_cannot_be_told_whether_the_session_has_ended() {
    /// テストが途中で失敗しても、PTY ホストを止めたままにしない
    struct Cont(i64);
    impl Drop for Cont {
        fn drop(&mut self) {
            let _ = std::process::Command::new("kill").args(["-CONT", &self.0.to_string()]).status();
        }
    }
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let (pty, pid) = (view(&l, &id)["pty"].clone(), agent_pid(&l, &id));
    let out = forget(&l, "claude", &id);
    let o = {
        let _cont = Cont(signal(&l, "-STOP"));
        resume(&l, &id)
    };
    // わけの文は決めない(動いているとも、終わったとも言えない)。終了コード 1 で、何も始めていないことだけを見る
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert!(!out.exists(), "終わったか分からないのに、起動した");
    assert!(alive(pid), "動いていたエージェントを止めた");
    until("PTY ホストが戻らない", || view(&l, &id)["state"] == "running");
    assert_eq!(view(&l, &id)["pty"], pty);
}

/// 4. 会話の ID の記録が無いセッションは、エラー
#[test]
fn resume_is_refused_without_a_recorded_conversation_id() {
    let l = Launcher::new();
    let id = ok(&l.cli_with(None, &["start", "claude", "--role", "lead", "x"], &[IDLE])).trim().to_string();
    until("手が空かない", || view(&l, &id)["activity"]["state"] == "idle");
    assert!(view(&l, &id)["conversation"].is_null());
    let out = forget(&l, "claude", &id);
    end(&l, &id);
    refused_for(&resume(&l, &id), NO_CONVERSATION);
    nothing_started(&l, &id, &out);
}

/// 5. 作業フォルダが無いセッションは、エラー
#[test]
fn resume_is_refused_when_the_working_folder_is_gone() {
    let l = Launcher::new();
    let at = l.core.dir.join("work");
    std::fs::create_dir(&at).unwrap();
    let id = ok(&l.cli_at(&at, None, &["start", "claude", "--role", "lead", "x"], &[IDLE])).trim().to_string();
    ready(&l, &id);
    let out = forget(&l, "claude", &id);
    end(&l, &id);
    std::fs::remove_dir_all(&at).unwrap();
    refused_for(&resume(&l, &id), NO_FOLDER);
    nothing_started(&l, &id, &out);
}

/// 6. ロール lead のセッションからの resume は断られ、desk からは通る
#[test]
fn resume_is_refused_from_a_lead_and_accepted_from_the_desk() {
    let l = Launcher::new();
    let (desk, lead, id) = (idle(&l, "desk"), idle(&l, "lead"), idle(&l, "implement"));
    let out = forget(&l, "claude", &id);
    end(&l, &id);
    refused_for(&resume_from(&l, &lead, &id), ONLY_HUMAN_AND_DESK);
    nothing_started(&l, &id, &out);
    // ロールの無いセッションからも頼めない
    let none = ok(&cli(&l, None, &["start", "claude", "--role", "none", "x"])).trim().to_string();
    refused_for(&resume_from(&l, &none, &id), ONLY_HUMAN_AND_DESK);
    nothing_started(&l, &id, &out);
    ok(&resume_from(&l, &desk, &id));
    resumed(&l, &id, "implement");
    // 頼んだメインエージェントのロールは、動かない
    assert_eq!((view(&l, &desk)["role"].as_str(), view(&l, &lead)["role"].as_str()), (Some("desk"), Some("lead")));
}

/// 6 の続き:人(セッションの外の CLI)からも通る。メインエージェントだったセッションも、ロールごと戻る
#[test]
fn a_human_can_resume_the_desk_session_and_it_is_the_desk_again() {
    let l = Launcher::new();
    let desk = idle(&l, "desk");
    end(&l, &desk);
    ok(&resume(&l, &desk));
    resumed(&l, &desk, "desk");
}

/// 7. 同時に2回頼むと、始まるのは1つ(もう1つはエラー)
#[test]
fn asking_twice_at_once_starts_one_and_refuses_the_other() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    forget(&l, "claude", &id);
    end(&l, &id);
    let tries = count_resumes(&l);
    let (a, b) = std::thread::scope(|s| {
        let (a, b) = (s.spawn(|| resume(&l, &id)), s.spawn(|| resume(&l, &id)));
        (a.join().unwrap(), b.join().unwrap())
    });
    let (won, lost) = if a.status.success() { (a, b) } else { (b, a) };
    ok(&won);
    // もう1つは、先のものが始めている途中か、始め終えて動いているので、断られる
    let err = String::from_utf8_lossy(&lost.stderr).into_owned();
    assert!(lost.status.code() == Some(1) && (err.contains(ALREADY) || err.contains(RUNNING)), "{lost:?}");
    resumed(&l, &id, "lead");
    // 同じ ID で動いているものは、1つだけ
    let list = raw(
        &l.core.dir.join("pty.sock"),
        &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op: garenne_pty::proto::Op::List },
    );
    let going = list["sessions"].as_array().unwrap().iter().filter(|s| s["exit"].is_null()).count();
    assert_eq!(going, 1, "{list}");
    assert_eq!(l.sessions().iter().filter(|s| s["state"] == "running").count(), 1);
    // 偽の claude が続きから起動されたのは、1回だけ(遅れて2つ目が始まらないことも見る)
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(std::fs::read_to_string(&tries).unwrap().lines().count(), 1);
}

/// 8. Codex のセッションは、エラー
#[test]
fn resume_of_a_codex_session_is_refused() {
    let l = Launcher::new();
    let id = ok(&l.cli(&["start", "codex", "--role", "lead", "x"])).trim().to_string();
    let out = forget(&l, "codex", &id);
    end(&l, &id);
    let o = resume(&l, &id);
    // わけの文に、エージェントの名前が入る(ID にも同じ字があるので、終了コードも見る)
    refused_for(&o, NOT_CODEX);
    nothing_started(&l, &id, &out);
}

/// PTY ホスト(garenne-pty)ごと消えたもの(Mac の強制リセットの形)も、戻せる
#[test]
fn a_session_whose_pty_host_is_gone_is_resumed() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    let agent = agent_pid(&l, &id);
    forget(&l, "claude", &id);
    // PTY ホストが、終了コードの記録を残さずに消える
    wait_dead(signal(&l, "-KILL"));
    wait_dead(agent);
    ok(&resume(&l, &id));
    resumed(&l, &id, "lead");
    // 新しい PTY ホストの中で動いている
    let pty = view(&l, &id)["pty"].as_str().unwrap().to_string();
    let v = held(&l.core.dir.join("pty.sock"), &pty);
    assert!(v["pid"].is_i64() && v["exit"].is_null(), "{v}");
}

/// シェルのペインで始めて、ペインごと消えたものも、戻せる
#[test]
fn a_session_started_in_a_shell_pane_that_is_gone_is_resumed() {
    let l = Launcher::new();
    let pane = Pane::new(&l.core.dir);
    let pty = spawn(&l, &pane.1, &["wrap", "claude", "最初の頼み"]);
    until("始まらない", || !l.sessions().is_empty());
    let id = l.sessions()[0]["id"].as_str().unwrap().to_string();
    ready(&l, &id);
    ok(&l.cli(&["role", &id, "lead"]));
    forget(&l, "claude", &id);
    let wrapper = held(&pane.1, &pty)["pid"].as_i64().unwrap();
    // ペインを閉じる(ペインの PTY ホストが終わり、ラッパーもエージェントも終わる)
    drop(pane);
    wait_dead(wrapper);
    // TODO(実装者に聞く): ペインの PTY ホストを止めても、偽の claude(sleep)が残って「終わった」と見なされないなら、
    // ここで止まる。そのときは、ペインごと消えた状態の作り方を決め直す(確かめる中身は変えない)
    until(
        "ペインごと消えたのに、一覧で動いたまま(このテストの、終わった状態の作り方が足りない)",
        || view(&l, &id)["state"] != "running",
    );
    ok(&resume(&l, &id));
    resumed(&l, &id, "lead");
}

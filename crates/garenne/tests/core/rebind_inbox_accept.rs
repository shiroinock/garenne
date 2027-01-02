//! 受け入れテスト:会話が別の ID のセッションに移ったら、前の ID 宛ての通知も、新しい ID で読める(チケット tk-j4wvpt)
//!
//! 実装する者でない者が、実装の前に書いた。仕様は `~/.local/state/garenne/accept/rebind/spec.md` の場面 8・9(番号は、テストの上の
//! コメント)。タスクの `lead` が替わることそのもの(場面 1〜7・10)は、先に入れる `rebind_accept.rs` にある。
//! 書いたときの main(968e17d4)では、会話は移るが、タスクの `lead` が前の ID のままなので、全部のテストが失敗する。
//! `rebind_accept.rs` の側だけを実装した時点では、付け替わるのを待つ所は成功し、通知が届かない所で失敗するはず。
//!
//! # 言葉
//! - 前の ID:開いているタスクのタスクリードで、終わっているセッション
//! - 新しい ID:前の ID が最後に持っていた会話を、いま持っている、同じエージェントの別のセッション
//!
//! # 入れ方
//! このファイルを、変えずに `crates/garenne/tests/core/rebind_inbox_accept.rs` に置き、`crates/garenne/tests/core/main.rs` に
//! `mod rebind_inbox_accept;` を1行足す。実行は `cargo test -p garenne --test core rebind_inbox_accept::`。
//!
//! # 想定した入口
//! 新しいコマンドは無い。会話は、`garenne conversation <会話>` を新しい ID の `GARENNE_SESSION_ID` で呼んで移す。通知は
//! `garenne notify --to <前の ID> <本文>` で送り、`garenne inbox --json` を新しい ID で呼んで読む(読むと、読んだことになる)。
//!
//! # 外から見ているもの
//! - `garenne task show <ID> --json` の `lead` と、`garenne sessions --json` の `state`・`role`・`conversation`(付け替わったこと)
//! - 新しい ID の `garenne inbox --json` と、人が呼ぶ `garenne inbox --peek --session <新しい ID> --json`(読んだことにしない)の
//!   `body`。ほかの通知(garenne が自分で送るもの)が混ざってもよいように、テストが送った本文が入っているものだけを数える
//!
//! # 仕様があいまいで、テストを書いた者が決めた所
//! - 場面 8:「二重には出ない」は、1回の `garenne inbox` に同じ通知が2つ無く、もう1度読んでも、サーバーを始め直しても、また出ない
//!   こととした。
//! - 場面 8:前の ID が、もう読んだ通知は、新しい ID に出ないこととした(仕様が移すとしたのは、まだ読まれていないもの)。
//! - 場面 9:送るのは、人と、ほかのセッションの両方を見る。`garenne notify` は終了コード 0 で終わることとした。
//! - 本文は、送ったものがそのまま入っていればよい(前後に文が足されてもよい)。
//!
//! # 時間で決めている所
//! 時間で決めるわけ:付け替わるまでの時間は、仕様が決めていない(60 秒までは待つ)。通知が読めるようになるのが、`lead` が替わるのと同時か
//! あとかも決めていないので、それぞれ 60 秒まで待つ。「二重には出ない」ことは、待つ長さを決めないと確かめられないので、読んでから
//! 1 秒待って、もう1度見る。
//!
//! # 直してよい所
//! - ヘルパーの中身(コマンドの引数の並びが変わったとき、`rebind_accept.rs` などと共通にするとき)。このファイルだけでも動くように、
//!   `rebind_accept.rs` と同じ中身を置いた
//! - 一定の時間ごとに見る実装にして、`harness.rs` がその間隔を止めるとき:`harness.rs` の側で、間隔を短くする
//!
//! # 直してはいけない所
//! - それぞれのテストが確かめる中身(テストの上のコメント)と、それを見るヘルパー(`moves`・`rebound`・`reads_once`)の確かめの行
//! - テストを消す・`#[ignore]` を付ける・確かめの行を外すこと。実装と合わない所があれば、メインエージェントに聞く
//!
//! # 決めていないので、見ていないもの
//! - 文の全部・付け替えるまでの時間・移した通知の `seq` と順番
//! - 前の ID の受信箱に、移した通知が残って見えるか
//! - 会話が2回移ったときに、1つめの ID に送った通知
//! - `garenne notify` を、役やチケットで宛てたとき
//! - 新しい ID に、通知を読むよう促すこと

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

/// 手が空いたと知らせる指定と、会話の記録の場所(人のものを見ないように)
fn env(l: &Launcher) -> [(&'static str, String); 2] {
    [("GARENNE_FAKE_IDLE", "1".into()), ("CLAUDE_CONFIG_DIR", l.core.dir.join("claude-home").to_str().unwrap().into())]
}

fn cli(l: &Launcher, session: Option<&str>, args: &[&str]) -> Output {
    let env = env(l);
    l.cli_with(session, args, &env.each_ref().map(|(k, v)| (*k, v.as_str())))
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

/// セッション `id` が、自分の会話として持つ ID(`ready` が届ける)
fn conv(id: &str) -> String {
    format!("conv-{id}")
}

/// 会話の ID を届け、会話の記録を置き、手が空くのを待つ
fn ready(l: &Launcher, id: &str) {
    ok(&l.cli_as(Some(id), &["conversation", &conv(id)]));
    let talks = l.core.dir.join("claude-home/projects/work");
    std::fs::create_dir_all(&talks).unwrap();
    std::fs::write(talks.join(format!("{}.jsonl", conv(id))), "").unwrap();
    idle(l, id);
}

fn idle(l: &Launcher, id: &str) {
    until("テストの用意:手が空かない", || view(l, id)["activity"]["state"] == "idle");
}

/// `from`(無ければ人)が、ダミーの Claude Code をロール `role`(`none` なら無し)で始める。自分の会話があり、手の空いたもの
fn session(l: &Launcher, from: Option<&str>, role: &str) -> String {
    let id = ok(&cli(l, from, &["start", "claude", "--role", role, "最初の頼み"])).trim().to_string();
    ready(l, &id);
    id
}

/// 開いているタスクと、タスクを作ったときのタスクリード
struct Lead {
    id: String,
    task: String,
    worktree: String,
    branch: String,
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
        let t = task_json(l, &task);
        let text =
            |k: &str| t[k].as_str().unwrap_or_else(|| panic!("テストの用意:タスクに {k} が無い: {t}")).to_string();
        let lead = Lead { id: text("lead"), worktree: text("worktree"), branch: text("branch"), task };
        ready(l, &lead.id);
        assert_eq!(view(l, &lead.id)["role"], "lead", "テストの用意:{}", view(l, &lead.id));
        lead
    }

    /// タスクを作り、タスクリードを終わらせる
    fn ended_lead(&self, title: &str) -> Lead {
        let lead = self.lead(title);
        end(&self.l, &lead.id);
        lead
    }
}

/// サーバーが起動したエージェントのプロセスを、SIGTERM で終わらせ(`garenne stop` でなく)、終わったと分かるまで待つ
fn end(l: &Launcher, id: &str) {
    let pid = agent_pid(l, id);
    kill("-TERM", pid);
    wait_dead(pid);
    until("テストの用意:終わったことが、一覧に出ない", || view(l, id)["state"] == "exited");
}

fn kill(sig: &str, pid: i64) {
    assert!(Command::new("kill").args([sig, &pid.to_string()]).status().unwrap().success());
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

/// 会話 `talk` を、動いているセッション `new` に移す。移ったことを確かめる(いまの main でもできること)
#[track_caller]
fn takes(l: &Launcher, new: &str, talk: &str) {
    ok(&l.cli_as(Some(new), &["conversation", talk]));
    let v = view(l, new);
    assert_eq!(
        (v["state"].as_str(), v["conversation"].as_str()),
        (Some("running"), Some(talk)),
        "テストの用意:会話が、新しい ID に移っていない: {v}"
    );
}

/// タスクリード `old` の会話が、動いているセッション `new` に移る。前の ID からは外れる
#[track_caller]
fn moves(l: &Launcher, old: &Lead, new: &str) {
    takes(l, new, &conv(&old.id));
    let v = view(l, &old.id);
    assert!(v["conversation"].is_null(), "テストの用意:会話が、前の ID に残っている: {v}");
}

/// タスク `old` の `lead` が `new` に替わり、`new` にタスクリードのロールが付くのを待つ。タスクは開いたままで、worktree とブランチは
/// 変わらない
#[track_caller]
fn rebound(l: &Launcher, old: &Lead, new: &str) {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let (t, v) = (task_json(l, &old.task), view(l, new));
        if t["lead"] == new && v["role"] == "lead" {
            break;
        }
        assert!(
            Instant::now() < until,
            "会話は新しい ID({new})に移ったのに、タスクの `lead` が {}(前の ID は {})、新しい ID のロールが {} のまま",
            t["lead"],
            old.id,
            v["role"]
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    still_rebound(l, old, new);
}

/// 付け替わったままで、タスクは開いていて、worktree とブランチは前と同じ
#[track_caller]
fn still_rebound(l: &Launcher, old: &Lead, new: &str) {
    let (t, v) = (task_json(l, &old.task), view(l, new));
    assert_eq!((t["lead"].as_str(), v["role"].as_str()), (Some(new), Some("lead")), "{t}\n{v}");
    assert_ne!(t["closed"], true, "タスクが終わっている: {t}");
    assert_eq!(
        (t["worktree"].as_str(), t["branch"].as_str()),
        (Some(old.worktree.as_str()), Some(old.branch.as_str())),
        "worktree かブランチが変わった: {t}"
    );
    assert!(Path::new(&old.worktree).join(".git").exists(), "worktree が無くなった: {}", old.worktree);
}

/// 人か、セッション `from` が、`to` に通知を送る
#[track_caller]
fn notify(l: &Launcher, from: Option<&str>, to: &str, body: &str) {
    let o = l.cli_as(from, &["notify", "--to", to, body]);
    assert!(o.status.success(), "{to} に通知を送れない: {o:?}");
}

/// `list` のうち、本文に `body` が入っているものの数
fn count(list: &[serde_json::Value], body: &str) -> usize {
    list.iter().filter(|n| n["body"].as_str().is_some_and(|b| b.contains(body))).count()
}

/// セッション `id` が、`garenne inbox` で読む(読んだことになる)
fn read(l: &Launcher, id: &str) -> Vec<serde_json::Value> {
    serde_json::from_str(&ok(&l.cli_as(Some(id), &["inbox", "--json"]))).unwrap()
}

/// セッション `id` の受信箱の、読んでいない通知(人として見る。読んだことにしない)
fn peek(l: &Launcher, id: &str) -> Vec<serde_json::Value> {
    serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", id, "--json"]))).unwrap()
}

/// 本文が `bodies` の通知が、どれも `id` の `garenne inbox` で1つずつ読める。もう1度読んでも、また出ない
#[track_caller]
fn reads_once(l: &Launcher, id: &str, bodies: &[&str]) {
    until(&format!("前の ID に送った通知が、新しい ID({id})の受信箱に無い: {bodies:?}"), || {
        let now = peek(l, id);
        bodies.iter().all(|b| count(&now, b) > 0)
    });
    let got = read(l, id);
    for b in bodies {
        assert_eq!(count(&got, b), 1, "「{b}」が、`garenne inbox` に1つだけ出るはず: {got:?}");
    }
    // 時間で決めるわけ:遅れて、もう1度出ないことを見る(ファイルの先頭)
    std::thread::sleep(Duration::from_secs(1));
    not_again(l, id, bodies);
}

/// 本文が `bodies` の通知が、`id` にもう出ない
#[track_caller]
fn not_again(l: &Launcher, id: &str, bodies: &[&str]) {
    let got = read(l, id);
    for b in bodies {
        assert_eq!(count(&got, b), 0, "「{b}」が、また出た: {got:?}");
    }
}

/// 8. 前の ID 宛てで、まだ読まれていない通知が、付け替わったあと、新しい ID の `garenne inbox` で読める。二重には出ない(サーバーを
/// 始め直しても)。前の ID がもう読んだものは出ない
#[test]
fn unread_notices_of_the_old_lead_are_read_once_by_the_new_one() {
    let mut f = Field::new();
    let (done, running, ended) = ("もう読んだ通知", "動いているあいだに送った通知", "終わってから送った通知");
    let old = f.lead("Alpha");
    notify(&f.l, None, &old.id, done);
    assert_eq!(count(&read(&f.l, &old.id), done), 1, "テストの用意:前の ID が、通知を読めない");
    notify(&f.l, None, &old.id, running);
    end(&f.l, &old.id);
    notify(&f.l, None, &old.id, ended);
    let left = peek(&f.l, &old.id);
    assert_eq!(
        [done, running, ended].map(|b| count(&left, b)),
        [0, 1, 1],
        "テストの用意:前の ID の、まだ読まれていない通知が違う: {left:?}"
    );
    let new = session(&f.l, None, "none");
    moves(&f.l, &old, &new);
    rebound(&f.l, &old, &new);
    until("前の ID の通知が、新しい ID の受信箱に無い", || count(&peek(&f.l, &new), ended) > 0);
    assert_eq!(count(&peek(&f.l, &new), done), 0, "前の ID がもう読んだ通知が、新しい ID に出た");
    reads_once(&f.l, &new, &[running, ended]);
    f.l.crash_and_restart();
    // 時間で決めるわけ:始まったあとの処理で、もう1度出ないことを見る(ファイルの先頭)
    std::thread::sleep(Duration::from_secs(1));
    not_again(&f.l, &new, &[done, running, ended]);
}

/// 9. 付け替わったあとで、人と、ほかのセッションが、前の ID に `garenne notify` で送る。新しい ID の `garenne inbox` で読める
#[test]
fn notices_sent_to_the_old_lead_afterwards_reach_the_new_one() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let (new, other) = (session(l, None, "none"), session(l, None, "implement"));
    moves(l, &old, &new);
    rebound(l, &old, &new);
    let (by_human, by_session) = ("人が前の ID に送った通知", "ほかのセッションが前の ID に送った通知");
    notify(l, None, &old.id, by_human);
    notify(l, Some(&other), &old.id, by_session);
    reads_once(l, &new, &[by_human, by_session]);
}

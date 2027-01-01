//! 受け入れテスト:`garenne resume` で戻したセッションに、いちど終わっていたことを通知で伝える(チケット tk-j4wvpt の 3)
//!
//! 実装する者でない者が、実装の前に書いた。仕様は `~/.local/state/garenne/accept/resume-c/spec.md`(場面 1〜5)。
//! 書いたときの main(f174baa5)では、場面 1・4・5 のテストが失敗し、2・3 のテストは成功する。
//!
//! # 入れ方
//! このファイルを、変えずに `crates/garenne/tests/core/resume_c_accept.rs` に置き、`crates/garenne/tests/core/main.rs` に
//! `mod resume_c_accept;` を1行足す。実行は `cargo test -p garenne --test core resume_c_accept`。
//!
//! # 外から見ているもの
//! - `garenne resume <ID>` の終了コード
//! - `garenne inbox --peek --session <ID> --json`(人として読む。読んでも、済んだことにならない)の、通知の `seq` と `body`
//! - `garenne sessions --json` の `state`
//!
//! # 通知の数え方
//! resume を頼む直前に peek した通知と、頼んだあとに peek した通知を、`seq` で比べる。前に無かった `seq` のものを
//! 「増えた通知」とする。増えた通知が1件で、その `body` に「続きから始めた」と「git status」の両方が入ることを見る。
//!
//! # 時間で決めている所
//! 時間で決めるわけ:通知が、`garenne resume` が返るまでに届くのか、少しあとに届くのかを、仕様が決めていない。
//! - 届くはずの場面(1・4・5):resume が返ってから 10 秒まで、増えるのを待つ。増えたら、さらに 1 秒待って、2件目が
//!   届かないことを見る
//! - 届かないはずの場面(2・3):resume が返ってから 1 秒待って、増えていないことを見る
//!
//! # 使った既存のヘルパー
//! - `crates/garenne/tests/core/harness.rs`:`Launcher::new`・`cli`・`cli_as`・`cli_with`・`cli_at`・`sessions`、`ok`・`raw`・
//!   `wait_dead`
//! - `resume_accept.rs` の、公開されていないヘルパー(`env`・`cli`・`resume`・`view`・`until`・`ready`・`held`・`agent_pid`・
//!   `kill`・`end`)と、`relaunch.rs` の `fail_to_resume` は、同じ中身をこのファイルに置いた。実装のときに共通にしてよい。
//!
//! # 直してよい所
//! - ヘルパーの中身(入口の引数の並びが変わったとき、共通にするとき)
//!
//! # 直してはいけない所
//! - それぞれのテストが確かめる中身:
//!   - 1・5:戻すと、通知がちょうど1件増え、本文に「続きから始めた」と「git status」が入る。前からあった通知は残る
//!   - 2・3:resume がエラー(終了コード 1)のとき、通知は増えない
//!   - 4:もう一度終わって、もう一度戻すと、また1件増える
//! - テストを消す・`#[ignore]` を付ける・確かめの行を外すこと。実装と合わない所があれば、メインエージェントに聞く
//!
//! # 決めていないので、見ていないもの(仕様の「決めていないこと」)
//! - 通知の文の全部(上の2つの言葉だけを見る)・送り手(`from`)・種類(`kind`)
//! - 通知が届いてから、本人に読むよう促すまでの動き
//! - resume のエラーのわけの文(終了コード 1 だけを見る。文は `resume_accept.rs` と `relaunch.rs` が見ている)

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, Instant};

/// 通知の本文に入る言葉(仕様が決めた2つ)
const CONTINUED: &str = "続きから始めた";
const GIT_STATUS: &str = "git status";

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

fn view(l: &Launcher, id: &str) -> serde_json::Value {
    l.sessions().into_iter().find(|s| s["id"] == id).unwrap_or_else(|| panic!("一覧に {id} が無い"))
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(60);
    while !ok() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// 会話の ID まで届き、手の空いた、ダミーの Claude Code
fn idle(l: &Launcher, role: &str) -> String {
    let id = ok(&cli(l, None, &["start", "claude", "--role", role, "最初の頼み"])).trim().to_string();
    ready(l, &id);
    id
}

/// 会話の ID `conv-<ID>` を届け、会話の記録を置き、手が空くのを待つ
fn ready(l: &Launcher, id: &str) {
    ok(&l.cli_as(Some(id), &["conversation", &format!("conv-{id}")]));
    let talks = l.core.dir.join("claude-home/projects/work");
    std::fs::create_dir_all(&talks).unwrap();
    std::fs::write(talks.join(format!("conv-{id}.jsonl")), "").unwrap();
    until("手が空かない", || view(l, id)["activity"]["state"] == "idle");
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

/// ダミーの claude を、`--resume` で起動されたら、すぐ終わるものに替える(`relaunch.rs` の `fail_to_resume` と同じ)。
/// 返すのは、起動された回数を書くファイル
fn fail_to_resume(l: &Launcher) -> PathBuf {
    let (bin, tries) = (l.core.dir.join("bin/claude"), l.core.dir.join("tries"));
    let text = std::fs::read_to_string(&bin).unwrap();
    let fail = format!("#!/bin/sh\ncase \"$*\" in *--resume*) echo x >> '{}'; exit 1;; esac\n", tries.display());
    // 動いているシェルが読んでいるファイルを書き換えないように、別のファイルにしてから替える
    let new = l.core.dir.join("claude.new");
    std::fs::copy(&bin, &new).unwrap();
    std::fs::write(&new, text.replacen("#!/bin/sh\n", &fail, 1)).unwrap();
    std::fs::rename(&new, &bin).unwrap();
    tries
}

/// セッション `id` の受信箱の、読んでいない通知(人として peek する。済んだことにしない)
fn peek(l: &Launcher, id: &str) -> Vec<serde_json::Value> {
    serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", id, "--json"]))).unwrap()
}

/// `before` に無かった通知(`seq` で比べる)
fn added(before: &[serde_json::Value], now: &[serde_json::Value]) -> Vec<serde_json::Value> {
    now.iter().filter(|n| !before.iter().any(|b| b["seq"] == n["seq"])).cloned().collect()
}

/// 戻ったことの通知:本文に、仕様が決めた2つの言葉が入る
fn tells_it_had_ended(n: &serde_json::Value) -> bool {
    n["body"].as_str().is_some_and(|b| b.contains(CONTINUED) && b.contains(GIT_STATUS))
}

/// `before` のあとに、通知がちょうど1件増え、それが戻ったことの通知で、`before` の通知も残っている。
/// 返すのは、確かめたあとの受信箱
fn one_notice_was_added(l: &Launcher, id: &str, before: &[serde_json::Value]) -> Vec<serde_json::Value> {
    // 時間で決めるわけ:届くのが resume の返る前か後かを、仕様が決めていない(ファイルの先頭)
    let end = Instant::now() + Duration::from_secs(10);
    while added(before, &peek(l, id)).is_empty() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    // 遅れて2件目が届かないことも見る
    std::thread::sleep(Duration::from_secs(1));
    let now = peek(l, id);
    let new = added(before, &now);
    assert_eq!(
        new.len(),
        1,
        "戻したセッション {id} の受信箱に、通知がちょうど1件増えていない(増えたのは {} 件): {new:?}(前からの通知:{before:?})",
        new.len()
    );
    assert!(
        tells_it_had_ended(&new[0]),
        "増えた通知の本文に「{CONTINUED}」と「{GIT_STATUS}」が入っていない: {}",
        new[0]
    );
    for b in before {
        assert!(
            now.iter().any(|n| n["seq"] == b["seq"] && n["body"] == b["body"]),
            "前からの通知が消えた: {b}(いま:{now:?})"
        );
    }
    now
}

/// `before` のあとに、通知が増えていない(1 秒待ってから見る)
fn no_notice_was_added(l: &Launcher, id: &str, before: &[serde_json::Value]) {
    std::thread::sleep(Duration::from_secs(1));
    let now = peek(l, id);
    let new = added(before, &now);
    assert!(new.is_empty(), "resume がエラーなのに、{id} の受信箱に通知が増えた: {new:?}");
    assert_eq!(now.len(), before.len(), "前からの通知の数が変わった: {now:?}");
}

/// 終了コード 1 で断られた(サブコマンドの書き方の誤りの、終了コード 2 を、断られたことにしない)
fn refused(o: &Output) {
    assert_eq!(o.status.code(), Some(1), "{o:?}");
}

/// ほかのセッションから届いた、まだ読んでいない通知を1件置く
fn leave_unread(l: &Launcher, id: &str) {
    ok(&l.cli_as(Some("impl-x"), &["notify", "--to", id, "--kind", "report", "まだ読んでいない"]));
    let now = peek(l, id);
    assert!(
        now.iter().any(|n| n["body"].as_str().is_some_and(|b| b.contains("まだ読んでいない"))),
        "テストの用意:{now:?}"
    );
}

/// 場面 1 と 5 の中身:ロール `role` のセッションを終わらせて戻すと、通知がちょうど1件増える
fn ended_and_resumed(role: &str) {
    let l = Launcher::new();
    let id = idle(&l, role);
    leave_unread(&l, &id);
    end(&l, &id);
    let before = peek(&l, &id);
    assert!(!before.iter().any(tells_it_had_ended), "テストの用意:戻す前から、戻ったことの通知がある: {before:?}");
    ok(&resume(&l, &id));
    assert_eq!(view(&l, &id)["state"], "running", "{}", view(&l, &id));
    let now = one_notice_was_added(&l, &id, &before);
    // 前から読んでいなかった通知も残る
    assert!(now.iter().any(|n| n["body"].as_str().is_some_and(|b| b.contains("まだ読んでいない"))), "{now:?}");
}

/// 1. 終わったセッションを `garenne resume <ID>` で戻すと、そのセッションの受信箱に、通知がちょうど1件増える
#[test]
fn a_resumed_session_gets_exactly_one_notice_that_it_had_ended() {
    ended_and_resumed("lead");
}

/// 2. 動いているセッションへの resume はエラーで、通知は増えない
#[test]
fn no_notice_is_added_when_resume_of_a_running_session_is_refused() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    leave_unread(&l, &id);
    let before = peek(&l, &id);
    refused(&resume(&l, &id));
    assert_eq!(view(&l, &id)["state"], "running", "{}", view(&l, &id));
    no_notice_was_added(&l, &id, &before);
}

/// 2. 作業フォルダが無いセッションへの resume はエラーで、通知は増えない
#[test]
fn no_notice_is_added_when_resume_is_refused_because_the_working_folder_is_gone() {
    let l = Launcher::new();
    let at = l.core.dir.join("work");
    std::fs::create_dir(&at).unwrap();
    let id = ok(&l.cli_at(&at, None, &["start", "claude", "--role", "lead", "x"], &[IDLE])).trim().to_string();
    ready(&l, &id);
    leave_unread(&l, &id);
    end(&l, &id);
    std::fs::remove_dir_all(&at).unwrap();
    let before = peek(&l, &id);
    refused(&resume(&l, &id));
    assert_ne!(view(&l, &id)["state"], "running", "{}", view(&l, &id));
    no_notice_was_added(&l, &id, &before);
}

/// 3. 始めたが、すぐに終わったとき(resume はエラー)は、通知は増えない
#[test]
fn no_notice_is_added_when_the_resumed_agent_ends_at_once() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    leave_unread(&l, &id);
    end(&l, &id);
    let tries = fail_to_resume(&l);
    let before = peek(&l, &id);
    refused(&resume(&l, &id));
    // ダミーの claude は、続きから起動されて、すぐ終わった
    assert_eq!(std::fs::read_to_string(&tries).unwrap_or_default().lines().count(), 1, "テストの用意:起動されていない");
    assert_ne!(view(&l, &id)["state"], "running", "{}", view(&l, &id));
    no_notice_was_added(&l, &id, &before);
}

/// 4. もう一度終わって、もう一度戻すと、また1件増える
#[test]
fn a_session_resumed_a_second_time_gets_one_more_notice() {
    let l = Launcher::new();
    let id = idle(&l, "lead");
    end(&l, &id);
    let before = peek(&l, &id);
    ok(&resume(&l, &id));
    let first = one_notice_was_added(&l, &id, &before);
    // 戻ったものの手が空いてから、もう一度終わらせる(1回目の通知は、読まないまま)
    until("戻ったものの手が空かない", || {
        let v = view(&l, &id);
        v["state"] == "running" && v["activity"]["state"] == "idle"
    });
    end(&l, &id);
    let again = peek(&l, &id);
    assert_eq!(added(&first, &again), Vec::<serde_json::Value>::new(), "終わっただけで、通知が増えた");
    ok(&resume(&l, &id));
    assert_eq!(view(&l, &id)["state"], "running", "{}", view(&l, &id));
    let second = one_notice_was_added(&l, &id, &again);
    // 合わせて2件(1回目のものも残る)
    let all: Vec<_> = added(&before, &second).into_iter().filter(tells_it_had_ended).collect();
    assert_eq!(all.len(), 2, "2回戻したのに、戻ったことの通知が2件になっていない: {second:?}");
}

/// 5. ロールの無いセッションでも、1 と同じ
#[test]
fn a_resumed_session_without_a_role_gets_exactly_one_notice() {
    ended_and_resumed("none");
}

/// 5. メインエージェントでも、1 と同じ
#[test]
fn a_resumed_desk_session_gets_exactly_one_notice() {
    ended_and_resumed("desk");
}

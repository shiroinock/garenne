//! 受け入れテスト:会話が別の ID のセッションに移ったら、タスクのタスクリードも、その ID に替わる(チケット tk-j4wvpt)
//!
//! 実装する者でない者が、実装の前に書いた。仕様は `~/.local/state/garenne/accept/rebind/spec.md` の場面 1〜7・10(番号は、テストの
//! 上のコメント)。場面 8・9(通知)は、別のファイル `rebind_inbox_accept.rs` にあり、このファイルは、それが無くても動く。
//! 書いたときの main(968e17d4)では、会話は移るが、タスクの `lead` が前の ID のままなので、全部のテストが失敗する。
//!
//! # 言葉
//! - 前の ID:開いているタスクのタスクリードで、終わっているセッション
//! - 新しい ID:前の ID が最後に持っていた会話を、いま持っている、同じエージェントの別のセッション
//!
//! # 入れ方
//! このファイルを、変えずに `crates/garenne/tests/core/rebind_accept.rs` に置き、`crates/garenne/tests/core/main.rs` に
//! `mod rebind_accept;` を1行足す。実行は `cargo test -p garenne --test core rebind_accept::`。
//!
//! # 想定した入口
//! 新しいコマンドは無い。いまあるコマンドだけを使う:
//! - `garenne conversation <会話>` を、新しい ID の `GARENNE_SESSION_ID` で呼ぶ(会話が移る。Claude Code の hook が届けるのと同じ)
//! - ペインの `garenne wrap claude --resume <会話>`。サーバーが始めた前の ID が自分で終わっていて、PTY ホストにその記録が残って
//!   いれば、ラッパーは新しい ID を受け取る(`src/server/adopt.rs`)。ダミーの claude は hook を呼ばないので、始まったあとの
//!   `garenne conversation` は、テストが代わりに呼ぶ
//! - `garenne resume --all`・`garenne task pause`・`garenne task done`・`garenne task clean`
//!
//! # 外から見ているもの
//! - `garenne task show <ID> --json` の `lead`・`closed`・`worktree`・`branch`・`paused`
//! - `garenne sessions --json` の `id`・`state`・`role`・`conversation`・`pty`・`activity`
//! - `garenne resume --all` の終了コードと、出力に前の ID が出ないこと
//! - ダミーの claude が起動された記録(`<dir>/claude.out.<セッションの ID>`)と、PTY ホストの一覧の `pid`
//!
//! どのテストも、会話が新しい ID に移ったこと(いまの main でもできること)を、`moves` の「テストの用意:」の行で確かめてから、
//! `lead` を見る。
//!
//! # 仕様があいまいで、テストを書いた者が決めた所
//! - 場面 3:移す前に変更後の garenne で記録を作ると、その場で `lead` が替わり、「前からあった記録」にならない。そこで2通りにした。
//!   1. 前の ID が動いているあいだに会話を移し(場面 7a で、替わらない)、サーバーが止まっているあいだに前の ID が終わる
//!   2. 前の ID が終わってから会話を移す。そのあと、データのフォルダを移す前のコピーに戻し、移したときにサーバーが `sessions.jsonl` に
//!      書いた、会話の1行だけを足す。どの行も garenne が書いたもので、変更後の garenne だけが書くものを、除いたことになる
//! - 場面 4:「失敗としても出ない」は、終了コードが 0 で、出力に前の ID が無いこととした。サーバーが始めた新しい ID のほかに、ペインで
//!   始めた新しい ID(PTY ホストごと終わったもの)も見る。実際に起きたのは、ペインのほう。
//! - 場面 6:1回目の付け替えを待つ形と、待たずに続けて移す形の両方を見る。どちらも、2つめを終わらせてから3つめに移す。
//! - 場面 7:新しい ID のロールも、変わらないこととした(タスクに入らないのに、タスクリードにならない)。
//! - 場面 7b:別のタスクのタスクリードと、別のタスクの実装のエージェントの、両方を見る。
//! - 場面 7d:関係の無い会話と、前の ID が前に持っていて、最後には持っていなかった会話の、両方を見る。
//! - 場面 7e:「終わっている」は、`garenne task clean` で片付けて、`closed` が true になったもの。
//! - 場面 10:`paused` は、中断したときの中身(時刻・わけ)のまま残ることとした。
//!
//! # 時間で決めている所
//! 時間で決めるわけ:付け替わるまでの時間は、仕様が決めていない(60 秒までは待つ)ので、60 秒まで待つ。「付け替えない」(場面 7)
//! ことは、待つ長さを決めないと確かめられない。同じテストの中の、あとから会話を移した別のタスクが付け替わるのを待ち、さらに 1 秒待って
//! から見る。「始まらない」(場面 4・5)は、`garenne resume --all` が返ってから 1 秒待って見る(`resume_all_accept.rs` と同じ)。
//!
//! # 直してよい所
//! - ヘルパーの中身(コマンドの引数の並びが変わったとき、`resume_all_accept.rs`・`pause_accept.rs` などと共通にするとき)。
//!   `env`・`cli`・`view`・`until`・`ready`・`forget`・`held`・`agent_pid`・`Pane` は、そこの公開されていないものと、ほぼ同じ中身
//! - 一定の時間ごとに見る実装にして、`harness.rs` がその間隔を止めるとき:`harness.rs` の側で、間隔を短くする
//!
//! # 直してはいけない所
//! - それぞれのテストが確かめる中身(テストの上のコメント)と、それを見るヘルパー(`moves`・`rebound`・`unchanged`・`resumed`・
//!   `not_started`)の確かめの行
//! - テストを消す・`#[ignore]` を付ける・確かめの行を外すこと。実装と合わない所があれば、メインエージェントに聞く
//!
//! # 決めていないので、見ていないもの
//! - 文の全部・付け替えるまでの時間・前の ID がタスクの `sessions` に残るか・前の ID のロールの項目
//! - 実装・レビューのエージェントの ID が替わったとき
//! - 前の ID が動いているあいだに会話が移り、サーバーが動いたまま、あとから前の ID が終わったとき
//! - 場面 4 で始まった新しい ID の、作業フォルダと `GARENNE_TASK_ID`
//! - Codex のセッション

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// 場面 10 の、中断したわけ
const WHY: &str = "来週まで待つ";

/// 手が空いたと知らせる指定と、会話の記録の場所(人のものを見ないように)
fn env(l: &Launcher) -> [(&'static str, String); 2] {
    [("GARENNE_FAKE_IDLE", "1".into()), ("CLAUDE_CONFIG_DIR", l.core.dir.join("claude-home").to_str().unwrap().into())]
}

fn cli(l: &Launcher, session: Option<&str>, args: &[&str]) -> Output {
    let env = env(l);
    l.cli_with(session, args, &env.each_ref().map(|(k, v)| (*k, v.as_str())))
}

/// 人が、まとめて戻すよう頼む
fn resume_all(l: &Launcher) -> Output {
    cli(l, None, &["resume", "--all"])
}

/// 結果の文:標準出力と標準エラーをつないだもの
fn said(o: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[track_caller]
fn succeeded(o: &Output) {
    assert_eq!(o.status.code(), Some(0), "終了コード 0 で終わっていない: {}", said(o));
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

    /// 場面 1 の形を、もう1つのタスクで作り、付け替わるのを待つ。場面 7 のテストが、付け替える働きがあることと、付け替えるなら
    /// もう済んでいるはずの時になったことを、確かめるのに使う
    #[track_caller]
    fn another_task_is_rebound(&self) {
        let l = &self.l;
        let old = self.ended_lead("Control");
        let new = session(l, None, "none");
        moves(l, &old, &new);
        rebound(l, &old, &new);
        // 時間で決めるわけ:遅れて付け替わらないことを見る(ファイルの先頭)
        std::thread::sleep(Duration::from_secs(1));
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

/// 起動されたかを見るため、ダミーの claude が書いたファイルを消す。返すのは、そのファイルの場所
fn forget(l: &Launcher, id: &str) -> PathBuf {
    l.out_of("claude", id);
    let p = l.core.dir.join(format!("claude.out.{id}"));
    std::fs::remove_file(&p).unwrap();
    p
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

/// 付け替わっていない:タスクの `lead` は前の ID のまま、会話を持つ `new` のロールは `role` のまま
#[track_caller]
fn unchanged(l: &Launcher, old: &Lead, new: &str, role: Option<&str>) {
    let (t, v) = (task_json(l, &old.task), view(l, new));
    assert_eq!(t["lead"].as_str(), Some(old.id.as_str()), "付け替えてはいけないのに、`lead` が変わった: {t}");
    assert_eq!(v["role"].as_str(), role, "付け替えてはいけないのに、{new} のロールが変わった: {v}");
}

/// 会話 `talk` の続きから、`new` が始まった(`out` は `forget` が返した場所)。その会話を持つセッションは1つだけ
#[track_caller]
fn resumed(l: &Launcher, new: &str, talk: &str, out: &Path) {
    until(&format!("{new} が始まっていない(ダミーの claude が起動されていない)"), || out.exists());
    let args = l.out_of("claude", new);
    assert!(
        args.windows(2).any(|w| w[0] == "--resume" && w[1] == talk),
        "{new} を、会話 {talk} の続きから始めていない: {args:?}"
    );
    assert!(args.contains(&format!("ENV GARENNE_SESSION_ID={new}")), "{args:?}");
    let v = view(l, new);
    assert_eq!((v["state"].as_str(), v["role"].as_str()), (Some("running"), Some("lead")), "{v}");
    only_holder(l, new, talk);
}

/// 会話 `talk` を持つセッションは、`new` だけ
#[track_caller]
fn only_holder(l: &Launcher, new: &str, talk: &str) {
    let all = l.sessions();
    let holders: Vec<_> = all.iter().filter(|s| s["conversation"] == talk).map(|s| s["id"].clone()).collect();
    assert_eq!(holders, [new], "会話 {talk} を持つセッションが、{new} だけでない");
}

/// 始まっていない(`out` は `forget` が返した場所)。`garenne resume --all` が返ってから、1 秒以上たってから呼ぶ
#[track_caller]
fn not_started(l: &Launcher, id: &str, out: &Path) {
    assert!(!out.exists(), "{id} を起動した: {}", std::fs::read_to_string(out).unwrap_or_default());
    assert_ne!(view(l, id)["state"], "running", "{}", view(l, id));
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

    /// PTY ホストを SIGKILL で終わらせる(中のラッパーと claude には、SIGHUP が届く)
    fn killed(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }

    /// ペインで `garenne wrap claude --resume <old の会話>` を動かす。新しい ID が付き、会話がその ID に移る。返すのは、新しい ID
    #[track_caller]
    fn reopens(&self, l: &Launcher, old: &Lead) -> String {
        let before: Vec<String> = l.sessions().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect();
        spawn_in_pane(l, &self.1, &["wrap", "claude", "--resume", &conv(&old.id)]);
        let mut new = None;
        until(
            "テストの用意:ペインで始めたのに、新しい ID のセッションが一覧に出ない",
            || {
                let ids = l.sessions().into_iter().map(|s| s["id"].as_str().unwrap().to_string());
                new = ids.into_iter().find(|id| !before.contains(id));
                new.is_some()
            },
        );
        let new = new.unwrap();
        let args = l.out_of("claude", &new);
        assert!(args.windows(2).any(|w| w == ["--resume", &conv(&old.id)]), "テストの用意:{args:?}");
        idle(l, &new);
        assert_eq!(view(l, &new)["pane"], true, "テストの用意:ペインのものになっていない: {}", view(l, &new));
        moves(l, old, &new);
        new
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        // もう終わったもの(`killed`)の PID は、ほかのプロセスが使っていることがある
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = Command::new("kill").arg(self.0.id().to_string()).status();
            let _ = self.0.wait();
        }
    }
}

/// フォルダ `from` を、`to` にコピーする(シンボリックリンクはリンクのまま。権限もそのまま)
fn copy_dir(from: &Path, to: &Path) {
    assert!(Command::new("cp").arg("-RPp").arg(from).arg(to).status().unwrap().success());
}

/// 1. 前の ID が終わったあと、別のセッションが `garenne conversation` で会話を受け取る。人が何もしなくても、`lead` がその ID になり、
/// タスクリードのロールが付く。タスクは開いたまま、worktree とブランチは変わらない
#[test]
fn a_task_follows_its_conversation_to_a_new_session() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let new = session(l, None, "none");
    assert!(view(l, &new)["role"].is_null(), "テストの用意:{}", view(l, &new));
    moves(l, &old, &new);
    rebound(l, &old, &new);
}

/// 1. ペインの `garenne wrap claude --resume <会話>` で始め直して、新しい ID が付いたときも、同じ
#[test]
fn a_task_follows_its_conversation_reopened_in_a_pane() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let pane = Pane::new(&l.core.dir);
    let new = pane.reopens(l, &old);
    rebound(l, &old, &new);
}

/// 2. サーバーを始め直しても、1 の結果が残る
#[test]
fn the_new_lead_is_kept_after_the_server_restarts() {
    let mut f = Field::new();
    let old = f.ended_lead("Alpha");
    let new = session(&f.l, None, "none");
    moves(&f.l, &old, &new);
    rebound(&f.l, &old, &new);
    f.l.crash_and_restart();
    still_rebound(&f.l, &old, &new);
    // 時間で決めるわけ:始まったあとの処理で、元に戻らないことを見る(ファイルの先頭の「始まらない」と同じ長さ)
    std::thread::sleep(Duration::from_secs(1));
    still_rebound(&f.l, &old, &new);
}

/// 3. 会話がもう移っていて、前の ID がサーバーの止まっているあいだに終わった。サーバーを始めると、1 と同じ結果になる
#[test]
fn a_conversation_that_had_moved_is_followed_when_the_server_starts() {
    let mut f = Field::new();
    let old = f.lead("Alpha");
    let new = session(&f.l, None, "none");
    moves(&f.l, &old, &new);
    unchanged(&f.l, &old, &new, None);
    let pid = agent_pid(&f.l, &old.id);
    f.l.crash();
    kill("-TERM", pid);
    wait_dead(pid);
    f.l.restart();
    until("テストの用意:終わったことが、一覧に出ない", || view(&f.l, &old.id)["state"] == "exited");
    rebound(&f.l, &old, &new);
}

/// 3. この変更の前の garenne が残した記録(前の ID が終わったあとに会話が移り、`lead` は前の ID のまま)で、サーバーを始める。1 と
/// 同じ結果になる。記録の作り方は、ファイルの先頭
#[test]
fn records_left_by_an_older_garenne_are_followed_when_the_server_starts() {
    let mut f = Field::new();
    let old = f.ended_lead("Alpha");
    let new = session(&f.l, None, "none");
    let (data, before, after) = (f.l.core.data(), f.l.core.dir.join("data.before"), f.l.core.dir.join("data.after"));
    f.l.crash();
    copy_dir(&data, &before);
    f.l.restart();
    moves(&f.l, &old, &new);
    f.l.crash();
    std::fs::rename(&data, &after).unwrap();
    std::fs::rename(&before, &data).unwrap();
    // 移したときにサーバーが書いた行のうち、会話の1行だけを、移す前の記録に足す
    let (had, has) = (data.join("sessions.jsonl"), after.join("sessions.jsonl"));
    let (mut text, all) = (std::fs::read_to_string(&had).unwrap(), std::fs::read_to_string(has).unwrap());
    let added = all.strip_prefix(&text).expect("テストの用意:`sessions.jsonl` が、追記でなく書き直されている");
    let talk = format!("\"{}\"", conv(&old.id));
    let line = added.lines().find(|a| a.contains(&talk) && a.contains(&format!("\"{new}\"")));
    let line = line.unwrap_or_else(|| panic!("テストの用意:会話が移ったことの行が無い: {added}"));
    text.push_str(&format!("{line}\n"));
    std::fs::write(&had, text).unwrap();
    f.l.restart();
    let (o, n) = (view(&f.l, &old.id), view(&f.l, &new));
    assert_eq!(
        (o["state"].as_str(), o["conversation"].as_str(), n["state"].as_str(), n["conversation"].as_str()),
        (Some("exited"), None, Some("running"), Some(conv(&old.id).as_str())),
        "テストの用意:前の ID が終わり、会話が新しい ID に移った記録になっていない: {o}\n{n}"
    );
    rebound(&f.l, &old, &new);
}

/// 4. 1 のあと、新しい ID が終わってから `garenne resume --all`。新しい ID が、同じ会話で始まる。前の ID は始まらず、失敗としても
/// 出ない
#[test]
fn resume_all_starts_the_new_lead_and_not_the_old_one() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let new = session(l, None, "none");
    moves(l, &old, &new);
    rebound(l, &old, &new);
    let (old_out, new_out) = (forget(l, &old.id), forget(l, &new));
    end(l, &new);
    only_the_new_one_is_resumed(l, &old, &new, &old_out, &new_out);
}

/// 4. 新しい ID が、ペインで始めたもので、ペインの PTY ホストごと終わったとき(Mac の再起動など)も、同じ
#[test]
fn resume_all_starts_a_new_lead_that_had_been_opened_in_a_pane() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let mut pane = Pane::new(&l.core.dir);
    let new = pane.reopens(l, &old);
    rebound(l, &old, &new);
    let (old_out, new_out) = (forget(l, &old.id), forget(l, &new));
    pane.killed();
    until("テストの用意:ペインごと終わらせたのに、一覧で動いたまま", || {
        view(l, &new)["state"] != "running"
    });
    only_the_new_one_is_resumed(l, &old, &new, &old_out, &new_out);
}

/// 場面 4 の確かめ
#[track_caller]
fn only_the_new_one_is_resumed(l: &Launcher, old: &Lead, new: &str, old_out: &Path, new_out: &Path) {
    let count = l.sessions().len();
    let o = resume_all(l);
    succeeded(&o);
    assert!(!said(&o).contains(&old.id), "結果に、前の ID({})が出ている: {}", old.id, said(&o));
    resumed(l, new, &conv(&old.id), new_out);
    // 時間で決めるわけ:遅れて始まらないことを見る(ファイルの先頭)
    std::thread::sleep(Duration::from_secs(1));
    not_started(l, &old.id, old_out);
    assert_eq!(l.sessions().len(), count, "セッションが増えた");
    still_rebound(l, old, new);
}

/// 5. 新しい ID が動いているあいだの `garenne resume --all`。何も始まらず、終了コード 0。同じ会話が2つ動かない
#[test]
fn resume_all_starts_nothing_while_the_new_lead_is_running() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let new = session(l, None, "none");
    moves(l, &old, &new);
    rebound(l, &old, &new);
    let (old_out, new_out) = (forget(l, &old.id), forget(l, &new));
    let (pid, count) = (agent_pid(l, &new), l.sessions().len());
    let o = resume_all(l);
    succeeded(&o);
    // 時間で決めるわけ:遅れて始まらないことを見る(ファイルの先頭)
    std::thread::sleep(Duration::from_secs(1));
    not_started(l, &old.id, &old_out);
    assert!(!new_out.exists(), "動いている {new} を、もう1度起動した");
    assert!(alive(pid) && agent_pid(l, &new) == pid, "動いている {new} を、始め直した");
    assert_eq!(l.sessions().len(), count, "セッションが増えた");
    only_holder(l, &new, &conv(&old.id));
    still_rebound(l, &old, &new);
}

/// 6. 会話が、1つめ → 2つめ → 3つめと移る。そのたびに付け替わり、`lead` は3つめになる
#[test]
fn a_task_follows_its_conversation_twice() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let second = session(l, None, "none");
    moves(l, &old, &second);
    rebound(l, &old, &second);
    end(l, &second);
    let third = session(l, None, "none");
    takes(l, &third, &conv(&old.id));
    rebound(l, &old, &third);
}

/// 6. 1回目の付け替えを待たずに、続けて移ったときも、`lead` は3つめになる
#[test]
fn a_task_follows_a_conversation_that_moved_twice_in_a_row() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let (second, third) = (session(l, None, "none"), session(l, None, "none"));
    moves(l, &old, &second);
    end(l, &second);
    takes(l, &third, &conv(&old.id));
    only_holder(l, &third, &conv(&old.id));
    rebound(l, &old, &third);
}

/// 7a. 前の ID がまだ動いているときは、付け替えない
#[test]
fn a_lead_that_is_still_running_is_not_replaced() {
    let f = Field::new();
    let l = &f.l;
    let old = f.lead("Alpha");
    let new = session(l, None, "none");
    moves(l, &old, &new);
    f.another_task_is_rebound();
    unchanged(l, &old, &new, None);
    let v = view(l, &old.id);
    assert_eq!((v["state"].as_str(), v["role"].as_str()), (Some("running"), Some("lead")), "{v}");
}

/// 7b. 新しい ID が、もう別の開いているタスクのタスクリードのときは、付け替えない。別のタスクのほうも変わらない
#[test]
fn the_lead_of_another_open_task_does_not_take_over() {
    let f = Field::new();
    let l = &f.l;
    let (old, other) = (f.ended_lead("Alpha"), f.lead("Beta"));
    moves(l, &old, &other.id);
    f.another_task_is_rebound();
    unchanged(l, &old, &other.id, Some("lead"));
    unchanged(l, &other, &other.id, Some("lead"));
}

/// 7b. 新しい ID が、もう別の開いているタスクの、実装のエージェントのときも、付け替えない
#[test]
fn a_member_of_another_open_task_does_not_take_over() {
    let f = Field::new();
    let l = &f.l;
    let (old, other) = (f.ended_lead("Alpha"), f.lead("Beta"));
    let member = session(l, Some(&other.id), "implement");
    let t = task_json(l, &other.task);
    let inside = t["sessions"].as_array().is_some_and(|s| s.iter().any(|s| s == member.as_str()));
    assert!(inside, "テストの用意:{member} が、別のタスクに入っていない: {t}");
    moves(l, &old, &member);
    f.another_task_is_rebound();
    unchanged(l, &old, &member, Some("implement"));
    unchanged(l, &other, &other.id, Some("lead"));
}

/// 7c. 新しい ID が、ロール `role` を持っているときは、付け替えない
#[track_caller]
fn does_not_take_over_with_role(role: &str) {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let new = session(l, None, role);
    assert_eq!(view(l, &new)["role"], role, "テストの用意:{}", view(l, &new));
    moves(l, &old, &new);
    f.another_task_is_rebound();
    unchanged(l, &old, &new, Some(role));
}

/// 7c. 新しい ID が、メインエージェントのロールを持っているときは、付け替えない
#[test]
fn the_main_agent_does_not_take_over() {
    does_not_take_over_with_role("desk");
}

/// 7c. 新しい ID が、レビューのロールを持っているときは、付け替えない
#[test]
fn a_reviewer_does_not_take_over() {
    does_not_take_over_with_role("review");
}

/// 7d. 新しい ID の会話が、前の ID と関係の無いものなら、付け替えない
#[test]
fn a_session_with_an_unrelated_conversation_does_not_take_over() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    let new = session(l, None, "none");
    takes(l, &new, "conv-unrelated");
    f.another_task_is_rebound();
    unchanged(l, &old, &new, None);
    assert_eq!(view(l, &old.id)["conversation"], conv(&old.id).as_str(), "{}", view(l, &old.id));
}

/// 7d. 新しい ID の会話を、前の ID が前に持っていたが、最後の会話は別のものだったときも、付け替えない
#[test]
fn a_session_with_an_earlier_conversation_of_the_lead_does_not_take_over() {
    let f = Field::new();
    let l = &f.l;
    let old = f.lead("Alpha");
    let last = format!("conv-last-{}", old.id);
    takes(l, &old.id, &last);
    end(l, &old.id);
    let new = session(l, None, "none");
    takes(l, &new, &conv(&old.id));
    f.another_task_is_rebound();
    unchanged(l, &old, &new, None);
    assert_eq!(view(l, &old.id)["conversation"], last.as_str(), "{}", view(l, &old.id));
}

/// 7e. タスクが終わっているときは、付け替えない
#[test]
fn a_closed_task_does_not_follow_the_conversation() {
    let f = Field::new();
    let l = &f.l;
    let old = f.ended_lead("Alpha");
    ok(&l.cli(&["task", "done", &old.task]));
    ok(&l.cli(&["task", "clean", &old.task]));
    until("テストの用意:タスクが終わらない", || task_json(l, &old.task)["closed"] == true);
    let new = session(l, None, "none");
    moves(l, &old, &new);
    f.another_task_is_rebound();
    unchanged(l, &old, &new, None);
    assert_eq!(task_json(l, &old.task)["closed"], true, "終わったタスクが、開いた");
}

/// 10. 中断しているタスクの会話が、新しい ID に移る。`lead` は新しい ID になり、`paused` は残る
#[test]
fn a_paused_task_follows_its_conversation_and_stays_paused() {
    let f = Field::new();
    let l = &f.l;
    let old = f.lead("Alpha");
    let pid = agent_pid(l, &old.id);
    succeeded(&cli(l, None, &["task", "pause", &old.task, "--reason", WHY]));
    wait_dead(pid);
    until("テストの用意:中断したのに、一覧で動いたまま", || {
        view(l, &old.id)["state"] != "running"
    });
    let paused = task_json(l, &old.task)["paused"].clone();
    assert_eq!(paused["reason"], WHY, "テストの用意:中断の記録が無い: {paused}");
    let new = session(l, None, "none");
    moves(l, &old, &new);
    rebound(l, &old, &new);
    assert_eq!(task_json(l, &old.task)["paused"], paused, "中断の記録が、変わったか無くなった");
}

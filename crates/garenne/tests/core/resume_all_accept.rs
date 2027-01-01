//! 受け入れテスト:終わったタスクリードを、まとめて、会話の続きから始める(`garenne resume --all`。チケット tk-j4wvpt の 4)
//!
//! 実装する者でない者が、実装の前に書いた。仕様は `~/.local/state/garenne/accept/resume-all/spec.md`(場面 1〜12)。
//! 書いたときの main(161f7836)でどうなるかは、このファイルを渡したときの報告にある。
//!
//! # 入れ方
//! このファイルを、変えずに `crates/garenne/tests/core/resume_all_accept.rs` に置き、`crates/garenne/tests/core/main.rs` に
//! `mod resume_all_accept;` を1行足す。実行は `cargo test -p garenne --test core resume_all_accept`。
//!
//! # 想定した入口
//! - `garenne resume --all`。頼んだ者は、ほかのコマンドと同じく環境変数 `GARENNE_SESSION_ID` で見分ける(無ければ人)。
//!   エージェントに渡す環境は、`garenne resume <ID>` と同じく、頼んだ CLI のものを使う想定(テストは、CLI の環境に
//!   `GARENNE_FAKE_IDLE` と `CLAUDE_CONFIG_DIR` を入れて呼ぶ)。
//! - `--all` は、まだ無い引数なので、文字列で渡している(いまの main では、clap が終了コード 2 で終わる)。
//!
//! # 外から見ているもの
//! - `garenne resume --all` の終了コードと、出力(標準出力と標準エラーを、つないだもの。どちらに出すかは決めていない)
//! - `garenne sessions --json`(`id`・`state`・`role`・`conversation`・`stopped`・`pty`・`cwd`)と `garenne task show --json`
//! - ダミーの claude が起動された記録(`<dir>/claude.out.<セッションの ID>` と、起動の回数を書く `<dir>/tries`)
//! - PTY ホストの一覧(`pid`・`exit`)
//! - `garenne inbox --peek --session <ID> --json` の、通知の `seq` と `body`
//!
//! 出力の文で見ているのは、仕様が決めたものだけ:始めたものの ID・始めなかったものの ID・`garenne resume <ID>`・
//! 場面 4 の「作業フォルダ」。終わり方の記録(実装の PR (1))の中身や形は、見ていない。サーバーへの頼み(`Op::Release` など)を、
//! テストから直に組み立ててもいない(終わらせるのは、ペインで `garenne wrap claude …` を動かし、その中のダミーの claude を
//! 終わらせる形)。
//!
//! # 「ペインで始めたタスクリード」の作り方
//! ペインで始めたセッションを、開いているタスクに入れるコマンドは無い。そこで、いまある動きをつないで作る:
//! 1. `garenne task new` で、タスクとタスクリード(サーバーが起動する)を作り、会話の ID を届ける
//! 2. `garenne stop <ID>` で止める
//! 3. ペインの代わりの PTY ホストで、`garenne wrap claude --resume <その会話>` を動かす。ラッパーが、同じ ID・同じロールを
//!    引き継ぐ(`sessions.rs` の `resume_carries_the_id_role_and_unread_notices` と同じ動き)。ID が同じなので、タスクの
//!    タスクリードのまま
//!
//! このあと、ペインの claude を終わらせる(終了コード 0・SIGINT・SIGHUP・エラー・ラッパーごと SIGKILL)。用意ができたことは、
//! それぞれのテストが「テストの用意:」の文で確かめる。`garenne stop` で止めたことが、あとまで「止めたもの」として残る実装だと、
//! 場面 10・11 が合わない(仕様は「戻したあとに、もう一度終わったら、最後の終わり方で決める」)。
//!
//! # 時間で決めている所
//! 時間で決めるわけ:「始まらない」ことは、待つ長さを決めないと確かめられない。`garenne resume --all` が返ってから 1 秒待って、
//! 始まっていないことを見る。通知は、届くのが返る前か後かを仕様が決めていないので、10 秒まで待つ(`resume_c_accept.rs` と同じ)。
//!
//! # 使った既存のヘルパー
//! - `crates/garenne/tests/core/harness.rs`:`Launcher::new`・`cli`・`cli_as`・`cli_with`・`out_of`・`sessions`、`ok`・`raw`・
//!   `task_json`・`repo_with_origin`・`wait_sock`・`wait_dead`・`alive`・`garenne`・`fake_mac`
//! - `resume_accept.rs`・`resume_c_accept.rs` の、公開されていないヘルパー(`env`・`cli`・`view`・`until`・`ready`・`forget`・
//!   `held`・`agent_pid`・`kill`・`end`・`count_resumes`・`Pane`・`spawn`・`peek`・`added`)は、同じ中身をこのファイルに置いた。
//!   実装のときに共通にしてよい。
//!
//! # 直してよい所
//! - ヘルパーの中身(入口の引数の並びが変わったとき、共通にするとき、ペインで始めたタスクリードの作り方を替えるとき)
//!
//! # 直してはいけない所
//! - それぞれのテストが確かめる中身(テストの上のコメント)
//! - テストを消す・`#[ignore]` を付ける・確かめの行を外すこと。実装と合わない所があれば、メインエージェントに聞く
//!
//! # 決めていないので、見ていないもの(仕様の「決めていないこと」)
//! - 始める順番・文の全部・0 でない終了コードの値(0 でないことだけ)
//! - 空きの、負荷のほかの条件(メモリ・重い処理の待ち・タスクリードの上限・使用量の上限)と、途中で空きが無くなる場面
//! - 場面 5 の「わけ」の文(始めなかったものの ID が出ることだけ)
//! - 終わり方の記録が無い、前のバージョンで終わったペインのもの(記録の形が決まっていないので、作れない。ラッパーごと
//!   消えた場面 11 が、記録が残らない点で同じ)
//! - 同時に2つ `resume --all` を頼んだとき(場面 8 は、続けて頼む)

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

/// 戻ったことの通知の本文に入る言葉(`resume-c` の仕様が決めた2つ)
const CONTINUED: &str = "続きから始めた";
const GIT_STATUS: &str = "git status";
/// 場面 4 の、始められないわけに入る言葉
const FOLDER: &str = "作業フォルダ";

const IDLE: (&str, &str) = ("GARENNE_FAKE_IDLE", "1");

/// 手が空いたと知らせる指定と、会話の記録の場所(人のものを見ないように)
fn env(l: &Launcher) -> [(&'static str, String); 2] {
    [(IDLE.0, IDLE.1.into()), ("CLAUDE_CONFIG_DIR", l.core.dir.join("claude-home").to_str().unwrap().into())]
}

fn cli(l: &Launcher, session: Option<&str>, args: &[&str]) -> Output {
    let env = env(l);
    l.cli_with(session, args, &env.each_ref().map(|(k, v)| (*k, v.as_str())))
}

/// 人が、まとめて戻すよう頼む
fn resume_all(l: &Launcher) -> Output {
    cli(l, None, &["resume", "--all"])
}

/// セッション `from` の中から、まとめて戻すよう頼む
fn resume_all_from(l: &Launcher, from: &str) -> Output {
    cli(l, Some(from), &["resume", "--all"])
}

/// 結果の文:標準出力と標準エラーをつないだもの
fn said(o: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// 終了コード 0 で終わった
fn succeeded(o: &Output) {
    assert_eq!(o.status.code(), Some(0), "`garenne resume --all` が、終了コード 0 で終わっていない: {o:?}");
}

/// 0 でない終了コードで終わった(値は決めていない)
fn failed(o: &Output) {
    assert!(
        o.status.code().is_some_and(|c| c != 0),
        "`garenne resume --all` が、0 でない終了コードで終わっていない: {o:?}"
    );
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

/// 会話の ID `conv-<ID>` を届け、会話の記録を置き、手が空くのを待つ
fn ready(l: &Launcher, id: &str) {
    ok(&l.cli_as(Some(id), &["conversation", &format!("conv-{id}")]));
    let talks = l.core.dir.join("claude-home/projects/work");
    std::fs::create_dir_all(&talks).unwrap();
    std::fs::write(talks.join(format!("conv-{id}.jsonl")), "").unwrap();
    until("手が空かない", || view(l, id)["activity"]["state"] == "idle");
}

/// 会話の ID まで届き、手の空いた、タスクに入っていないダミーの Claude Code
fn idle(l: &Launcher, role: &str) -> String {
    let id = ok(&cli(l, None, &["start", "claude", "--role", role, "最初の頼み"])).trim().to_string();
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
            .unwrap_or_else(|| panic!("タスク {task} にタスクリードがいない"))
            .to_string();
        ready(l, &id);
        assert_eq!(view(l, &id)["role"], "lead", "テストの用意:{}", view(l, &id));
        Lead { id, task }
    }

    /// タスクを作り、タスクリードを終わらせる(SIGTERM。`garenne stop` でなく)。返すのは、タスクリードと、ダミーの claude が
    /// 起動されたら書くファイル(消してある)
    fn ended_lead(&self, title: &str) -> (Lead, PathBuf) {
        let lead = self.lead(title);
        let out = forget(&self.l, &lead.id);
        end(&self.l, &lead.id);
        (lead, out)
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

/// サーバーが起動したエージェントのプロセスを、シグナル `sig` で終わらせ、終了コードを残して終わった(`exited`)と分かるまで待つ。
/// `garenne stop` は使わない
fn end_with(l: &Launcher, id: &str, sig: &str) {
    let pid = agent_pid(l, id);
    kill(sig, pid);
    wait_dead(pid);
    until("終わったことが、一覧に出ない", || view(l, id)["state"] == "exited");
    assert_ne!(view(l, id)["stopped"], true, "テストの用意:人が止めたことになっている");
}

fn end(l: &Launcher, id: &str) {
    end_with(l, id, "-TERM");
}

/// ダミーの claude が `--resume` で起動された回数を、ファイルに書かせる(1回に1行、セッションの ID)。返すのは、そのファイル
fn count_resumes(l: &Launcher) -> PathBuf {
    let (bin, tries) = (l.core.dir.join("bin/claude"), l.core.dir.join("tries"));
    let text = std::fs::read_to_string(&bin).unwrap();
    let count = format!(
        "#!/bin/sh\ncase \"$*\" in *--resume*) printf '%s\\n' \"$GARENNE_SESSION_ID\" >> '{}';; esac\n",
        tries.display()
    );
    replace_claude(l, &text.replacen("#!/bin/sh\n", &count, 1));
    tries
}

/// ダミーの claude を、引数に `exit-bad` があると 2 秒後に終了コード 1 で終わるようにする(`exit-soon` の隣に足す)
fn let_claude_fail(l: &Launcher) {
    let text = std::fs::read_to_string(l.core.dir.join("bin/claude")).unwrap();
    let soon = "*exit-soon*) sleep 2; exit 0;;";
    assert!(text.contains(soon), "テストの用意:ダミーの claude の `exit-soon` の行が、変わっている");
    replace_claude(l, &text.replacen(soon, &format!("{soon} *exit-bad*) sleep 2; exit 1;;"), 1));
}

/// ダミーの claude の中身を替える。動いているシェルが読んでいるファイルを書き換えないように、別のファイルにしてから替える
fn replace_claude(l: &Launcher, text: &str) {
    let (bin, new) = (l.core.dir.join("bin/claude"), l.core.dir.join("claude.new"));
    std::fs::copy(&bin, &new).unwrap();
    std::fs::write(&new, text).unwrap();
    std::fs::rename(&new, &bin).unwrap();
}

/// `--resume` で起動されたセッションの ID を、起動された順に
fn tried(tries: &Path) -> Vec<String> {
    std::fs::read_to_string(tries).unwrap_or_default().lines().map(String::from).collect()
}

/// 続きから始まった:ダミーの claude が、その会話の `--resume` で、同じ ID・同じタスクのまま起動され、タスクリードとして動いている
fn resumed(l: &Launcher, lead: &Lead) {
    let id = &lead.id;
    let p = l.core.dir.join(format!("claude.out.{id}"));
    // 時間で決めるわけ:始まっていないことを、60 秒待たずに言う。`garenne resume --all` は、始まってから返る想定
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
    // 最初の頼みは、もう一度渡さない
    assert!(!out.iter().any(|a| a.contains("最初の頼み")), "{out:?}");
    let v = view(l, id);
    assert_eq!(
        (v["state"].as_str(), v["role"].as_str(), v["conversation"].as_str(), v["stopped"] == true),
        (Some("running"), Some("lead"), Some(conv.as_str()), false),
        "{v}"
    );
    // 新しい ID のセッションを作っていない
    let same: Vec<_> = l.sessions().into_iter().filter(|s| s["conversation"] == conv.as_str()).collect();
    assert_eq!(same.len(), 1, "{same:?}");
    // タスクは開いたままで、タスクリードも同じ
    let t = task_json(l, &lead.task);
    assert_eq!((t["lead"].as_str(), t["closed"] == true), (Some(id.as_str()), false), "{t}");
    assert!(t["sessions"].as_array().is_some_and(|s| s.iter().any(|s| s == id.as_str())), "{t}");
}

/// 始まっていない:動いていないままで、ダミーの claude は起動されていない(`out` は `forget` が返した場所)。1 秒待ってから見る
fn not_started(l: &Launcher, id: &str, out: &Path) {
    // 時間で決めるわけ:遅れて始まらないことを見る(ファイルの先頭)
    std::thread::sleep(Duration::from_secs(1));
    assert!(!out.exists(), "{id} を、起動した: {}", std::fs::read_to_string(out).unwrap_or_default());
    assert_ne!(view(l, id)["state"], "running", "{}", view(l, id));
}

/// 結果の文に、`garenne resume <ID>` がある
fn tells_how_to_resume(o: &Output, id: &str) {
    let (text, want) = (said(o), format!("garenne resume {id}"));
    assert!(text.contains(&want), "結果に `{want}` が無い: {o:?}");
}

/// 結果の文に、ID がある
fn names(o: &Output, id: &str) {
    assert!(said(o).contains(id), "結果に {id} が無い: {o:?}");
}

/// セッション `id` の受信箱の、読んでいない通知(人として peek する。済んだことにしない)
fn peek(l: &Launcher, id: &str) -> Vec<serde_json::Value> {
    serde_json::from_str(&ok(&l.cli(&["inbox", "--peek", "--session", id, "--json"]))).unwrap()
}

/// `before` に無かった通知(`seq` で比べる)
fn added(before: &[serde_json::Value], now: &[serde_json::Value]) -> Vec<serde_json::Value> {
    now.iter().filter(|n| !before.iter().any(|b| b["seq"] == n["seq"])).cloned().collect()
}

/// 戻ったことの通知:本文に、`resume-c` の仕様が決めた2つの言葉が入る
fn tells_it_had_ended(n: &serde_json::Value) -> bool {
    n["body"].as_str().is_some_and(|b| b.contains(CONTINUED) && b.contains(GIT_STATUS))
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

    /// PTY ホストを、SIGKILL で終わらせる
    fn killed(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        // もう終わったもの(`killed`)の PID は、ほかのプロセスが使っていることがある
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = std::process::Command::new("kill").arg(self.0.id().to_string()).status();
            let _ = self.0.wait();
        }
    }
}

/// PTY ホスト `sock` に、フォルダ `cwd` で `garenne <cmd>` を動かすセッションを作る(ペインで人が打つ代わり)。
/// 返すのは、PTY ホストの中の ID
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
    /// ダミーの claude が、起動されたら書くファイル
    out: PathBuf,
}

impl PaneLead {
    /// タスクとタスクリードを作り、`garenne stop` で止めてから、ペインで `garenne wrap claude --resume <会話> <more>` を動かす。
    /// 同じ ID のまま、ペインで始まる
    fn new(f: &Field, pane: &Pane, title: &str, more: &[&str]) -> PaneLead {
        let l = &f.l;
        let lead = f.lead(title);
        let (id, conv) = (lead.id.clone(), format!("conv-{}", lead.id));
        let cwd = PathBuf::from(view(l, &id)["cwd"].as_str().unwrap());
        ok(&l.cli(&["stop", &id]));
        until("テストの用意:`garenne stop` で止めたのに、一覧で動いたまま", || {
            view(l, &id)["state"] != "running"
        });
        let out = forget(l, &id);
        let before = l.sessions().len();
        let pty = spawn(l, &pane.1, &cwd, &[&["wrap", "claude", "--resume", &conv][..], more].concat());
        until("テストの用意:ペインで、ダミーの claude が、同じ ID で起動されない", || {
            out.exists() || !held(&pane.1, &pty)["exit"].is_null()
        });
        assert!(
            out.exists(),
            "テストの用意:ペインのラッパーが、ダミーの claude を同じ ID で起動せずに終わった: {}",
            held(&pane.1, &pty)
        );
        assert_eq!(l.sessions().len(), before, "テストの用意:ペインで始めたら、新しい ID が増えた");
        let t = task_json(l, &lead.task);
        assert_eq!((t["lead"].as_str(), t["closed"] == true), (Some(id.as_str()), false), "テストの用意:{t}");
        PaneLead { lead, pty, out }
    }

    /// 同じく、ダミーの claude が待つところ(`sleep`)まで進み、タスクリードとして動いているのを待つ
    fn running(f: &Field, pane: &Pane, title: &str) -> PaneLead {
        let p = PaneLead::new(f, pane, title, &[]);
        let (l, id) = (&f.l, &p.lead.id);
        until("テストの用意:ペインのダミーの claude が、待つところまで進まない", || {
            // nix の `sleep` は `coreutils` へのリンクで、macOS では、リンクの先の名前になる
            p.claude(pane).is_some_and(|c| ["sleep", "coreutils"].contains(&command_of(c).as_str()))
        });
        let v = view(l, id);
        assert_eq!(
            (v["state"].as_str(), v["role"].as_str(), v["conversation"].as_str()),
            (Some("running"), Some("lead"), Some(format!("conv-{id}").as_str())),
            "テストの用意:ペインで始めたものが、同じ会話のタスクリードとして動いていない: {v}"
        );
        p
    }

    /// ラッパーの pid
    fn wrapper(&self, pane: &Pane) -> i64 {
        let v = held(&pane.1, &self.pty);
        v["pid"].as_i64().unwrap_or_else(|| panic!("ペインの PTY ホストの一覧に pid が無い: {v}"))
    }

    /// ダミーの claude の pid(ラッパーの子)
    fn claude(&self, pane: &Pane) -> Option<i64> {
        children(self.wrapper(pane)).into_iter().next()
    }

    /// ペインのラッパーが終わるのを待ち、終了コードが `code` で、一覧でも動いていないことを確かめる(テストの用意)。
    /// 起動の記録を消して、その場所を返す
    fn ended_with(&self, f: &Field, pane: &Pane, code: i64) -> PathBuf {
        let (l, id) = (&f.l, &self.lead.id);
        until("テストの用意:ペインのラッパーが終わらない", || {
            !held(&pane.1, &self.pty)["exit"].is_null()
        });
        let exit = held(&pane.1, &self.pty)["exit"].clone();
        assert_eq!(exit.as_i64(), Some(code), "テストの用意:ペインのラッパーの終了コードが {code} でない");
        until("テストの用意:ペインの claude が終わったのに、一覧で動いたまま", || {
            view(l, id)["state"] != "running"
        });
        forget(l, id)
    }
}

/// 1. 終わっているタスクリード A・B が、どちらも同じ ID・ロール・タスク・会話で始まる。終了コード 0。結果に A と B の ID が出る
#[test]
fn every_ended_lead_of_an_open_task_is_resumed() {
    let f = Field::new();
    let ((a, _), (b, _)) = (f.ended_lead("Alpha"), f.ended_lead("Beta"));
    let o = resume_all(&f.l);
    succeeded(&o);
    resumed(&f.l, &a);
    resumed(&f.l, &b);
    names(&o, &a.id);
    names(&o, &b.id);
}

/// 1. 戻したタスクリードの受信箱に、終わっていたことの通知が1件ずつ入る(本文に「続きから始めた」と「git status」)
#[test]
fn each_resumed_lead_gets_exactly_one_notice_that_it_had_ended() {
    let f = Field::new();
    let l = &f.l;
    let ((a, _), (b, _)) = (f.ended_lead("Alpha"), f.ended_lead("Beta"));
    let before = [peek(l, &a.id), peek(l, &b.id)];
    for was in &before {
        assert!(!was.iter().any(tells_it_had_ended), "テストの用意:戻す前から、戻ったことの通知がある: {was:?}");
    }
    succeeded(&resume_all(l));
    // 時間で決めるわけ:届くのが、返る前か後かを、仕様が決めていない(ファイルの先頭)
    let new = |id: &str, was: &[serde_json::Value]| added(was, &peek(l, id));
    let end = Instant::now() + Duration::from_secs(10);
    while (new(&a.id, &before[0]).is_empty() || new(&b.id, &before[1]).is_empty()) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    // 遅れて2件目が届かないことも見る
    std::thread::sleep(Duration::from_secs(1));
    for (lead, was) in [(&a, &before[0]), (&b, &before[1])] {
        let got = new(&lead.id, was);
        assert_eq!(
            got.len(),
            1,
            "{} の受信箱に、通知がちょうど1件増えていない(増えたのは {} 件): {got:?}",
            lead.id,
            got.len()
        );
        assert!(
            tells_it_had_ended(&got[0]),
            "増えた通知の本文に「{CONTINUED}」と「{GIT_STATUS}」が入っていない: {}",
            got[0]
        );
    }
}

/// 2. A は終わり、C は動いている。A だけが始まり、C のプロセスは変わらない
#[test]
fn a_running_lead_is_left_as_it_is() {
    let f = Field::new();
    let l = &f.l;
    let c = f.lead("Gamma");
    let (a, _) = f.ended_lead("Alpha");
    let (pty, pid) = (view(l, &c.id)["pty"].clone(), agent_pid(l, &c.id));
    let out = forget(l, &c.id);
    let o = resume_all(l);
    succeeded(&o);
    resumed(l, &a);
    // C は、止められず、もう1つ起動されてもいない
    std::thread::sleep(Duration::from_secs(1));
    let v = view(l, &c.id);
    assert_eq!((&v["pty"], v["state"].as_str(), v["role"].as_str()), (&pty, Some("running"), Some("lead")), "{v}");
    assert!(alive(pid), "動いていたタスクリードを止めた");
    assert_eq!(agent_pid(l, &c.id), pid, "動いていたタスクリードのプロセスが、変わった");
    assert!(!out.exists(), "動いているのに、もう1つ起動した");
}

/// 3. `garenne stop` で止めた D(サーバーが起動したもの)は、始まらない。結果に `garenne resume <D>` が出る。
/// ほかに失敗が無いので、終了コードは 0
#[test]
fn a_lead_stopped_with_garenne_stop_is_not_resumed_and_the_result_tells_how() {
    let f = Field::new();
    let l = &f.l;
    let d = f.lead("Delta");
    let out = forget(l, &d.id);
    ok(&l.cli(&["stop", &d.id]));
    until("テストの用意:`garenne stop` で止めたのに、一覧で動いたまま", || {
        view(l, &d.id)["state"] != "running"
    });
    let t = task_json(l, &d.task);
    assert_eq!((t["lead"].as_str(), t["closed"] == true), (Some(d.id.as_str()), false), "テストの用意:{t}");
    let o = resume_all(l);
    not_started(l, &d.id, &out);
    tells_how_to_resume(&o, &d.id);
    succeeded(&o);
}

/// 3. `garenne stop` で止めたものがあっても、終わっているほかのタスクリードは始まる
#[test]
fn a_stopped_lead_does_not_hold_back_the_others() {
    let f = Field::new();
    let l = &f.l;
    let d = f.lead("Delta");
    let (a, _) = f.ended_lead("Alpha");
    let out = forget(l, &d.id);
    ok(&l.cli(&["stop", &d.id]));
    until("テストの用意:`garenne stop` で止めたのに、一覧で動いたまま", || {
        view(l, &d.id)["state"] != "running"
    });
    let o = resume_all(l);
    succeeded(&o);
    resumed(l, &a);
    names(&o, &a.id);
    not_started(l, &d.id, &out);
    tells_how_to_resume(&o, &d.id);
}

/// 4. A は始められない(作業フォルダが無い)、B は始められる。B は始まる。結果に A のわけが出る。終了コードは 0 でない
#[test]
fn one_that_cannot_be_started_does_not_hold_back_the_others_and_the_exit_code_is_not_zero() {
    let f = Field::new();
    let l = &f.l;
    let ((a, a_out), (b, _)) = (f.ended_lead("Alpha"), f.ended_lead("Beta"));
    let (at, other) =
        (view(l, &a.id)["cwd"].as_str().unwrap().to_string(), view(l, &b.id)["cwd"].as_str().unwrap().to_string());
    assert_ne!(at, other, "テストの用意:A と B の作業フォルダが同じ");
    std::fs::remove_dir_all(&at).unwrap();
    let o = resume_all(l);
    failed(&o);
    resumed(l, &b);
    not_started(l, &a.id, &a_out);
    names(&o, &a.id);
    assert!(said(&o).contains(FOLDER), "結果に、A を始められないわけ(「{FOLDER}」)が無い: {o:?}");
}

/// 5. 始める前から Mac に空きが無い(負荷が高い)。何も始めない。結果に、残りの ID が出る。終了コードは 0 でない。
/// 空きができてから頼むと、どちらも始まる
#[test]
fn nothing_is_started_while_the_mac_has_no_room() {
    let f = Field::new();
    let l = &f.l;
    let ((a, a_out), (b, b_out)) = (f.ended_lead("Alpha"), f.ended_lead("Beta"));
    fake_mac(&l.core.dir, 99.0);
    let o = resume_all(l);
    failed(&o);
    not_started(l, &a.id, &a_out);
    not_started(l, &b.id, &b_out);
    names(&o, &a.id);
    names(&o, &b.id);
    // 空きができたら、始まる(始めなかったわけが、負荷だったこと)
    fake_mac(&l.core.dir, 1.0);
    succeeded(&resume_all(l));
    resumed(l, &a);
    resumed(l, &b);
}

/// 6. セッションが1つも無い。何も始めず、終了コード 0
#[test]
fn with_no_sessions_nothing_is_started_and_the_exit_code_is_zero() {
    let f = Field::new();
    succeeded(&resume_all(&f.l));
    assert_eq!(f.l.sessions().iter().filter(|s| s["state"] == "running").count(), 0);
}

/// 6. 戻す相手でないものだけがある:動いているタスクリード・終わったタスクのタスクリード・タスクリードでないもの
/// (実装・ロール無し・メインエージェント)。何も始めず、終了コード 0
#[test]
fn sessions_that_are_not_ended_leads_of_open_tasks_are_not_resumed() {
    let f = Field::new();
    let l = &f.l;
    // 動いているタスクリード C と、C のタスクに入っている実装のセッション(終わっている)
    let c = f.lead("Gamma");
    let implement =
        ok(&cli(l, Some(&c.id), &["start", "claude", "--role", "implement", "最初の頼み"])).trim().to_string();
    ready(l, &implement);
    let t = task_json(l, &c.task);
    assert!(t["sessions"].as_array().unwrap().iter().any(|s| s == implement.as_str()), "テストの用意:{t}");
    // 終わったタスクのタスクリード
    let z = f.lead("Zeta");
    let z_out = forget(l, &z.id);
    ok(&l.cli(&["task", "done", &z.task]));
    ok(&l.cli(&["task", "clean", &z.task]));
    until("テストの用意:タスクが終わらない", || task_json(l, &z.task)["closed"] == true);
    if view(l, &z.id)["state"] == "running" {
        end(l, &z.id);
    }
    // タスクに入っていない、ロール無しと、メインエージェント
    let (none, desk) = (idle(l, "none"), idle(l, "desk"));
    let outs = [&implement, &none, &desk].map(|id| (id.clone(), forget(l, id)));
    for (id, _) in &outs {
        end(l, id);
    }
    let (pid, c_out) = (agent_pid(l, &c.id), forget(l, &c.id));
    let o = resume_all(l);
    succeeded(&o);
    for (id, out) in outs.iter().chain([&(z.id.clone(), z_out)]) {
        not_started(l, id, out);
    }
    assert!(
        alive(pid) && agent_pid(l, &c.id) == pid && !c_out.exists(),
        "動いているタスクリードを、止めたか、もう1つ起動した"
    );
    assert_eq!(l.sessions().iter().filter(|s| s["state"] == "running").count(), 1, "{:?}", l.sessions());
}

/// 7. タスクリードが頼むと、エラー。何も始めない
#[test]
fn a_lead_cannot_ask_to_resume_all() {
    let f = Field::new();
    let l = &f.l;
    let asker = f.lead("Gamma");
    let (a, out) = f.ended_lead("Alpha");
    let o = resume_all_from(l, &asker.id);
    failed(&o);
    not_started(l, &a.id, &out);
}

/// 7. メインエージェントは頼める(頼めるのは、人とメインエージェント)
#[test]
fn the_desk_can_ask_to_resume_all() {
    let f = Field::new();
    let l = &f.l;
    let desk = idle(l, "desk");
    let (a, _) = f.ended_lead("Alpha");
    let o = resume_all_from(l, &desk);
    succeeded(&o);
    resumed(l, &a);
    // 頼んだメインエージェントのロールは、動かない
    assert_eq!(view(l, &desk)["role"], "desk");
}

/// 8. もう一度頼んでも、動いているものは、2つ始まらない
#[test]
fn asking_again_does_not_start_a_second_one() {
    let f = Field::new();
    let l = &f.l;
    let ((a, _), (b, _)) = (f.ended_lead("Alpha"), f.ended_lead("Beta"));
    let tries = count_resumes(l);
    succeeded(&resume_all(l));
    resumed(l, &a);
    resumed(l, &b);
    let pids = [agent_pid(l, &a.id), agent_pid(l, &b.id)];
    let again = resume_all(l);
    succeeded(&again);
    // 時間で決めるわけ:遅れて2つ目が始まらないことを見る(ファイルの先頭)
    std::thread::sleep(Duration::from_secs(1));
    let mut all = tried(&tries);
    all.sort();
    let mut want = vec![a.id.clone(), b.id.clone()];
    want.sort();
    assert_eq!(all, want, "ダミーの claude が続きから起動されたのが、1つにつき1回でない");
    assert_eq!([agent_pid(l, &a.id), agent_pid(l, &b.id)], pids, "動いていたものを、始め直した");
    assert!(pids.iter().all(|p| alive(*p)), "動いていたものを止めた");
    // 動いているものは、2つだけ
    let list = raw(
        &l.core.dir.join("pty.sock"),
        &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op: garenne_pty::proto::Op::List },
    );
    let going = list["sessions"].as_array().unwrap().iter().filter(|s| s["exit"].is_null()).count();
    assert_eq!(going, 2, "{list}");
    assert_eq!(l.sessions().iter().filter(|s| s["state"] == "running").count(), 2);
}

/// 9・12 の用意:ペインで始めたタスクリード E の claude が、終了コード 0 で終わった。返すのは、E と、起動の記録の場所
fn pane_lead_that_exited_with_zero(f: &Field, pane: &Pane) -> (Lead, PathBuf) {
    let e = PaneLead::new(f, pane, "Epsilon", &["exit-soon"]);
    let out = e.ended_with(f, pane, 0);
    (e.lead, out)
}

/// 9 の中身:人が自分から終わらせたペインのタスクリードは、`resume --all` では始まらず、結果に `garenne resume <ID>` が出て、
/// 終了コードは 0。`garenne resume <ID>` なら始まる
fn is_left_to_the_human(f: &Field, e: &Lead, out: &Path) {
    let l = &f.l;
    let o = resume_all(l);
    not_started(l, &e.id, out);
    tells_how_to_resume(&o, &e.id);
    succeeded(&o);
    ok(&cli(l, None, &["resume", &e.id]));
    resumed(l, e);
}

/// 9. ペインで始めたタスクリード E の claude が、終了コード 0 で終わった。始まらない。結果に `garenne resume <E>` が出る。
/// `garenne resume <E>` なら始まる。終了コードは 0
#[test]
fn a_pane_lead_whose_claude_exited_with_zero_is_not_resumed_by_all_but_by_its_id() {
    let f = Field::new();
    let pane = Pane::new(&f.l.core.dir);
    let (e, out) = pane_lead_that_exited_with_zero(&f, &pane);
    is_left_to_the_human(&f, &e, &out);
}

/// 9(戻す相手の決まり). ペインで始めたタスクリードの claude が、Ctrl+C(SIGINT。130)で終わったときも、9 と同じ
#[test]
fn a_pane_lead_whose_claude_ended_with_sigint_is_not_resumed_by_all_but_by_its_id() {
    let f = Field::new();
    let pane = Pane::new(&f.l.core.dir);
    let e = PaneLead::running(&f, &pane, "Epsilon");
    kill("-INT", e.claude(&pane).unwrap());
    let out = e.ended_with(&f, &pane, 130);
    is_left_to_the_human(&f, &e.lead, &out);
}

/// 10. ペインで始めたタスクリード F の claude が、HUP で終わった。始まる
#[test]
fn a_pane_lead_whose_claude_ended_with_sighup_is_resumed() {
    let f = Field::new();
    let l = &f.l;
    let pane = Pane::new(&l.core.dir);
    let p = PaneLead::running(&f, &pane, "Phi");
    kill("-HUP", p.claude(&pane).unwrap());
    p.ended_with(&f, &pane, 129);
    let o = resume_all(l);
    succeeded(&o);
    resumed(l, &p.lead);
    names(&o, &p.lead.id);
}

/// 10(戻す相手の決まり). ペインで始めたタスクリードの claude が、エラー(終了コード 1)で終わったときも、始まる
#[test]
fn a_pane_lead_whose_claude_ended_with_an_error_is_resumed() {
    let f = Field::new();
    let l = &f.l;
    let_claude_fail(l);
    let pane = Pane::new(&l.core.dir);
    let p = PaneLead::new(&f, &pane, "Phi", &["exit-bad"]);
    p.ended_with(&f, &pane, 1);
    let o = resume_all(l);
    succeeded(&o);
    resumed(l, &p.lead);
}

/// 11. ペインで始めたタスクリード G が、ラッパーごと KILL で消えた(Mac の強制リセットと同じ)。始まる
#[test]
fn a_pane_lead_killed_together_with_its_wrapper_is_resumed() {
    let f = Field::new();
    let l = &f.l;
    let mut pane = Pane::new(&l.core.dir);
    let g = PaneLead::running(&f, &pane, "Gamma");
    let (wrapper, claude) = (g.wrapper(&pane), g.claude(&pane).unwrap());
    // ラッパーが、終わり方を書き残せないように、先にラッパーを止めて(SIGSTOP)から、claude・ラッパー・ペインの PTY ホストの
    // 順に、SIGKILL で終わらせる(ラッパーを先に終わらせると、PTY が閉じて、claude が SIGHUP で終わる)
    kill("-STOP", wrapper);
    kill("-KILL", claude);
    kill("-KILL", wrapper);
    pane.killed();
    wait_dead(wrapper);
    wait_dead(claude);
    std::fs::remove_file(&g.out).unwrap();
    let o = resume_all(l);
    succeeded(&o);
    resumed(l, &g.lead);
    names(&o, &g.lead.id);
}

/// 12. E(終了コード 0 で終わったペインのタスクリード)を `garenne resume <E>` で戻したあと、KILL で終わった。
/// 次の `resume --all` で始まる(最後の終わり方で決める)
#[test]
fn a_lead_resumed_by_its_id_and_then_killed_is_resumed_by_all() {
    let f = Field::new();
    let l = &f.l;
    let pane = Pane::new(&l.core.dir);
    let (e, _) = pane_lead_that_exited_with_zero(&f, &pane);
    ok(&cli(l, None, &["resume", &e.id]));
    resumed(l, &e);
    until("戻ったものの手が空かない", || view(l, &e.id)["activity"]["state"] == "idle");
    forget(l, &e.id);
    end_with(l, &e.id, "-KILL");
    let o = resume_all(l);
    succeeded(&o);
    resumed(l, &e);
    names(&o, &e.id);
}

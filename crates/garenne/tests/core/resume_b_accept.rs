//! 受け入れテスト:同じ会話を、`garenne resume` とシェルのペインで同時に動かさない(チケット tk-j4wvpt の B)
//!
//! 実装する者でない者が、実装の前に書いた。仕様は `~/.local/state/garenne/accept/resume-b/spec.md`(場面 1・1b・2・2b・3・4)。
//! 書いたときの main(f174baa5)では、場面 1 と 2 のテストが失敗し、1b・2b・3・4 のテストは成功する。
//!
//! # 入れ方
//! このファイルを、変えずに `crates/garenne/tests/core/resume_b_accept.rs` に置き、`crates/garenne/tests/core/main.rs` に
//! `mod resume_b_accept;` を1行足す。実行は `cargo test -p garenne --test core resume_b_accept`。
//!
//! # 外から見ているもの
//! - `garenne resume <ID>` の終了コードと標準エラー
//! - `garenne sessions --json`(`id`・`state`・`conversation`・`role`・`relaunching`)
//! - ペインの PTY ホストの一覧(`exit`:ラッパーの終了コード)と、ラッパーの標準エラー(ファイルに書かせる)
//! - ダミーの claude が起動された記録(`<dir>/tries` と `<dir>/claude.out.<セッションの ID>`)
//!
//! # 場面 4 について、いまあるテストを探した結果
//! ラッパー(`garenne wrap`)が、サーバーに登録できずに、garenne につながないで claude を起動する場面を、ラッパーごと動かして
//! 見るテストは、見つからなかった。
//! - `tests/core/sessions.rs` の `resume_carries_the_id_role_and_unread_notices` は、`Op::Adopt` をソケットに直に送る(ラッパーは動かさない)
//! - `tests/core/sessions.rs` の `wrapper_relaunches_the_agent_with_the_same_id_and_conversation` と、`relaunch.rs`・
//!   `resume_accept.rs` の `wrap` は、登録できた場面だけ
//! - `tests/core/windows.rs` と `src/wrap.rs` の単体テストは、本物の探し方・引数の読み方・ラッパーのファイルだけ
//!
//! そこで、1つ足した(`the_wrapper_still_starts_claude_without_garenne_when_it_cannot_register`)。登録できないわけは
//! 「ペインの PTY ホストのソケットの場所が正しくない」にした。「サーバーが答えない」は足していない(ラッパーが 10 秒待つ
//! のと、サーバーを SIGSTOP で止めるのとで、遅く、ほかに響きやすいので)。
//!
//! # 「resume が始めている途中」の作り方
//! ダミーの claude を、`--resume` で起動されたら、起動されたことをファイルに1行書くだけで、何も知らせずに待つものに替える
//! (`wait_silently_on_resume`)。`garenne resume` は、始まったことが届くのを 20 秒まで待つので、そのあいだ
//! `sessions --json` の `relaunching` が true になる。ペインのラッパーは、`relaunching` が true で、resume の claude が
//! もう起動されたあとに動かす。確かめたあとにも `relaunching` が true だったことを見る(途中を過ぎていたら、テストの
//! 用意の失敗として、別の文で失敗する)。
//!
//! # 使った既存のヘルパー
//! - `crates/garenne/tests/core/harness.rs`:`Launcher::new`・`cli`・`cli_as`・`call` を通る `cli_with`・`cli_at`・`out_of`・
//!   `sessions`、`ok`・`raw`・`wait_sock`・`wait_dead`・`garenne`
//! - `resume_accept.rs` の、公開されていないヘルパー(`env`・`cli`・`resume`・`view`・`until`・`ready`・`forget`・`held`・
//!   `agent_pid`・`kill`・`end`・`nothing_started`・`resumed`・`Pane`・`spawn`)は、同じ中身をこのファイルに置いた。
//!   `spawn` は、作業フォルダと、標準エラーを書くファイルを受け取り、`sh -c 'exec garenne … 2> ファイル'` を動かす形にした。
//!   `count_resumes` は、起動したセッションの ID と引数も書き、知らせずに待つ `wait_silently_on_resume` にした。
//!   実装のときに、`resume_accept.rs`・`relaunch.rs` のものと共通にしてよい。
//!
//! # 直してよい所
//! - ヘルパーの中身(入口の引数の並びが変わったとき、共通にするとき)
//!
//! # 直してはいけない所
//! - それぞれのテストが確かめる中身:
//!   - 1:ペインで claude が起動されない・ラッパーが 0 でない終了コードで終わる・標準エラーに、始めているセッションの ID と
//!     `garenne attach <ID>` がある・一覧に新しい ID が増えない・resume は始まる・`--resume` での起動は合わせて1回
//!   - 1b:ほかの会話は、途中でも、新しい ID で登録されて claude が起動される
//!   - 2:終了コード 1・標準エラーに B の ID・A は始まらず B は止まらない・B にほかの会話の ID が届いたら、始まる
//!   - 2b:B に A と同じ会話の ID が届いたら、終了コード 1 で、何も始めない
//!   - 3:B が別の作業フォルダなら、始まる
//!   - 4:登録できないときは、garenne につながずに claude を起動する
//! - テストを消す・`#[ignore]` を付ける・確かめの行を外すこと。実装と合わない所があれば、メインエージェントに聞く
//!
//! # 決めていないので、見ていないもの(仕様の「決めていないこと」)
//! - 標準エラーの文の全部(1 は ID と `garenne attach <ID>`、2 は B の ID が入っているかだけ)
//! - 1 のラッパーの終了コードの値(0 でないことだけ)
//! - resume が終わって、もう動いている会話を、ペインから開いたとき

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::{Duration, Instant};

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

/// フォルダ `cwd` で始めた、会話の ID まで届き、手の空いた、ダミーの Claude Code(ロールは lead)
fn idle_at(l: &Launcher, cwd: &Path) -> String {
    let env = env(l);
    let env = env.each_ref().map(|(k, v)| (*k, v.as_str()));
    let id = ok(&l.cli_at(cwd, None, &["start", "claude", "--role", "lead", "最初の頼み"], &env)).trim().to_string();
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

/// エージェントのプロセスを終わらせ、終了コードを残して終わった(`exited`)と分かるまで待つ。`garenne stop` は使わない
fn end(l: &Launcher, id: &str) {
    let pid = agent_pid(l, id);
    kill("-TERM", pid);
    wait_dead(pid);
    until("終わったことが、一覧に出ない", || view(l, id)["state"] == "exited");
    assert_ne!(view(l, id)["stopped"], true, "人が止めたことになっている");
}

/// 動いていないままで、ダミーのエージェントは起動されていない(`out` は `forget` が返した場所)
fn nothing_started(l: &Launcher, id: &str, out: &Path) {
    assert_ne!(view(l, id)["state"], "running", "{}", view(l, id));
    assert!(!out.exists(), "断ったのに、エージェントを起動した: {}", std::fs::read_to_string(out).unwrap_or_default());
}

/// 続きから始まった:ダミーの claude が、その会話の `--resume` で、同じ ID のまま起動され、動いている
fn resumed(l: &Launcher, id: &str) {
    let out = l.out_of("claude", id);
    let conv = format!("conv-{id}");
    assert!(out.windows(2).any(|w| w[0] == "--resume" && w[1] == conv), "続きから始めていない: {out:?}");
    assert!(out.contains(&format!("ENV GARENNE_SESSION_ID={id}")), "{out:?}");
    let v = view(l, id);
    assert_eq!(
        (v["state"].as_str(), v["role"].as_str(), v["conversation"].as_str(), v["stopped"] == true),
        (Some("running"), Some("lead"), Some(conv.as_str()), false),
        "{v}"
    );
    // 新しい ID のセッションを作っていない
    let same: Vec<_> = l.sessions().into_iter().filter(|s| s["conversation"] == conv.as_str()).collect();
    assert_eq!(same.len(), 1, "{same:?}");
}

/// ダミーの claude を、`--resume` で起動されたら、`<セッションの ID>\t<引数>` をファイルに1行書くだけで、何も知らせずに待つものに
/// 替える(garenne のコマンドも呼ばない)。返すのは、そのファイル。`--resume` の無い起動は、いままでどおり
fn wait_silently_on_resume(l: &Launcher) -> PathBuf {
    let (bin, tries) = (l.core.dir.join("bin/claude"), l.core.dir.join("tries"));
    let text = std::fs::read_to_string(&bin).unwrap();
    let wait = format!(
        "#!/bin/sh\ncase \"$*\" in *--resume*) printf '%s\\t%s\\n' \"$GARENNE_SESSION_ID\" \"$*\" >> '{}'; exec sleep 600;; esac\n",
        tries.display()
    );
    // 動いているシェルが読んでいるファイルを書き換えないように、別のファイルにしてから替える
    let new = l.core.dir.join("claude.new");
    std::fs::copy(&bin, &new).unwrap();
    std::fs::write(&new, text.replacen("#!/bin/sh\n", &wait, 1)).unwrap();
    std::fs::rename(&new, &bin).unwrap();
    tries
}

/// `--resume` で起動された記録:(セッションの ID、引数の全部)を、起動された順に
fn tried(tries: &Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(tries).unwrap_or_default();
    // 書いている途中の行(改行がまだ無い)は数えない
    let whole = text.rfind('\n').map_or("", |n| &text[..n]);
    whole.lines().map(|l| l.split_once('\t').map_or((l.into(), String::new()), |(i, a)| (i.into(), a.into()))).collect()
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

/// ペインで打つ1つのコマンド
struct Typed<'a> {
    /// 作業フォルダ
    cwd: &'a Path,
    /// `garenne` に渡す引数
    args: &'a [&'a str],
    /// 標準エラーを書くファイル
    err: &'a Path,
    /// あれば、ペインの PTY ホストのソケットの場所(`GARENNE_PTY_SOCK`)を、これに替えてから動かす
    pty_sock: Option<&'a Path>,
}

/// PTY ホスト `sock` に、`garenne <引数>` を動かすセッションを作る(ペインで人が打つ代わり)。返すのは、PTY ホストの中の ID。
/// 標準入力と標準出力は端末のまま、標準エラーだけをファイルに書く。`exec` するので、PTY ホストの一覧の `exit` が、
/// `garenne <引数>` の終了コードになる
fn spawn(l: &Launcher, sock: &Path, t: Typed) -> String {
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
    // PTY ホストは、子の GARENNE_PTY_SOCK を自分のソケットにするので、替えるのはシェルの中で
    let script = r#"err=$1; sock=$2; shift 2; [ -z "$sock" ] || export GARENNE_PTY_SOCK="$sock"; exec "$@" 2> "$err""#;
    let bad = t.pty_sock.map(|p| p.to_str().unwrap()).unwrap_or_default();
    let head = ["/bin/sh", "-c", script, "sh", t.err.to_str().unwrap(), bad, env!("CARGO_BIN_EXE_garenne")];
    let op = garenne_pty::proto::Op::Spawn {
        cmd: [&head[..], t.args].concat().iter().map(|c| c.to_string()).collect(),
        cwd: Some(t.cwd.to_string_lossy().into()),
        env: Some(env.map(|(k, v)| (k.to_string(), v.to_string())).into()),
        cols: 80,
        rows: 24,
        status_token: None,
    };
    let v = raw(sock, &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op });
    v["id"].as_str().unwrap_or_else(|| panic!("{v}")).to_string()
}

fn read(p: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(p).unwrap_or_default()).into_owned()
}

fn ids(l: &Launcher) -> Vec<String> {
    l.sessions().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect()
}

/// `garenne resume <id>` を頼み、始めている途中(`relaunching` が true で、resume の claude がもう起動されたあと)に
/// `during` を呼ぶ。返すのは、resume の結果・`during` の結果・`during` が終わったときにも途中だったか
fn while_resuming<T>(l: &Launcher, id: &str, tries: &Path, during: impl FnOnce() -> T) -> (Output, T, bool) {
    std::thread::scope(|s| {
        let asked = s.spawn(|| resume(l, id));
        until("resume が、始めている途中にならない", || {
            asked.is_finished() || (view(l, id)["relaunching"] == true && tried(tries).len() == 1)
        });
        if asked.is_finished() {
            panic!("テストの用意:resume が、待たずに返った: {:?}", asked.join().unwrap());
        }
        let got = during();
        let still = view(l, id)["relaunching"] == true;
        (asked.join().unwrap(), got, still)
    })
}

/// 用意:会話 `conv-<ID>` を持つセッションを終わらせ、`--resume` で起動されたら待つだけのダミーに替える
fn ended_with_a_slow_resume(l: &Launcher) -> (String, PathBuf) {
    let id = idle_at(l, &l.core.dir);
    end(l, &id);
    (id, wait_silently_on_resume(l))
}

/// 1. resume が始めている途中に、ペインから同じ会話を開くと、ペインでは claude が起動されず、ラッパーはエラーで終わる
#[test]
fn opening_the_same_conversation_in_a_pane_while_it_is_being_resumed_is_refused() {
    let l = Launcher::new();
    let (id, tries) = ended_with_a_slow_resume(&l);
    let conv = format!("conv-{id}");
    let pane = Pane::new(&l.core.dir);
    let err = l.core.dir.join("wrap.err");
    let (asked, pty, still) = while_resuming(&l, &id, &tries, || {
        let typed = Typed { cwd: &l.core.dir, args: &["wrap", "claude", "--resume", &conv], err: &err, pty_sock: None };
        let pty = spawn(&l, &pane.1, typed);
        until("ペインのラッパーが終わらず、claude も起動されない", || {
            !held(&pane.1, &pty)["exit"].is_null() || tried(&tries).len() >= 2
        });
        pty
    });
    assert!(still, "テストの用意:確かめる前に、resume が始め終えた(途中のうちに、ペインから開けていない)");
    // ペインでは claude が起動されない(`--resume` での起動は、resume の1回だけ)
    let (all, list) = (tried(&tries), ids(&l));
    assert_eq!(all.len(), 1, "ペインでも claude が起動された(起動の記録:{all:?}、一覧:{list:?})");
    assert!(all[0].0 == id && all[0].1.contains(&format!("--resume {conv}")), "{all:?}");
    // ラッパーは、0 でない終了コードで終わる
    let exit = held(&pane.1, &pty)["exit"].clone();
    assert!(exit.as_i64().is_some_and(|c| c != 0), "ラッパーが、0 でない終了コードで終わっていない: exit = {exit}");
    // 標準エラーに、始めているセッションの ID と `garenne attach <ID>`
    let said = read(&err);
    assert!(said.contains(&format!("garenne attach {id}")), "標準エラーに `garenne attach {id}` が無い: {said}");
    // 新しい ID のセッションが、一覧に増えない
    assert_eq!(list, [id.clone()], "一覧に、新しい ID が増えた");
    // resume のほうは、いままでどおり始まる
    ok(&asked);
    let v = view(&l, &id);
    assert_eq!(
        (v["state"].as_str(), v["role"].as_str(), v["conversation"].as_str(), v["stopped"] == true),
        (Some("running"), Some("lead"), Some(conv.as_str()), false),
        "{v}"
    );
    // 遅れて2つ目が起動されない
    std::thread::sleep(Duration::from_secs(1));
    let all = tried(&tries);
    assert_eq!(all.len(), 1, "あとから、もう1つ起動された: {all:?}");
    assert_eq!(ids(&l), [id], "あとから、一覧に新しい ID が増えた");
}

/// 1b. ほかの会話なら、resume が始めている途中でも、ペインから開ける(新しい ID で登録され、claude が起動される)
#[test]
fn another_conversation_can_be_opened_in_a_pane_while_one_is_being_resumed() {
    let l = Launcher::new();
    let (id, tries) = ended_with_a_slow_resume(&l);
    let conv = format!("conv-{id}");
    let pane = Pane::new(&l.core.dir);
    let err = l.core.dir.join("wrap.err");
    let (asked, pty, still) = while_resuming(&l, &id, &tries, || {
        let args = ["wrap", "claude", "--resume", "conv-other"];
        let pty = spawn(&l, &pane.1, Typed { cwd: &l.core.dir, args: &args, err: &err, pty_sock: None });
        until("ほかの会話なのに、ペインで claude が起動されない", || {
            !held(&pane.1, &pty)["exit"].is_null() || tried(&tries).iter().any(|(_, a)| a.contains("conv-other"))
        });
        pty
    });
    assert!(still, "テストの用意:確かめる前に、resume が始め終えた(途中のうちに、ペインから開けていない)");
    let (all, said) = (tried(&tries), read(&err));
    let other: Vec<_> = all.iter().filter(|(_, a)| a.contains("--resume conv-other")).collect();
    assert_eq!(other.len(), 1, "ほかの会話が、ペインで1回起動されていない(起動の記録:{all:?}、標準エラー:{said})");
    // 新しい ID で登録され、その ID で動いている
    let new = other[0].0.clone();
    assert!(!new.is_empty() && new != id, "新しい ID で登録されていない: {all:?}(標準エラー:{said})");
    let mut list = ids(&l);
    list.sort();
    let mut want = vec![id.clone(), new.clone()];
    want.sort();
    assert_eq!(list, want);
    assert_eq!(view(&l, &new)["state"], "running", "{}", view(&l, &new));
    assert!(held(&pane.1, &pty)["exit"].is_null(), "ペインのラッパーが終わった: {said}");
    // resume のほうも始まる。`--resume` での起動は、それぞれ1回
    ok(&asked);
    let v = view(&l, &id);
    assert_eq!((v["state"].as_str(), v["conversation"].as_str()), (Some("running"), Some(conv.as_str())), "{v}");
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(all.iter().any(|(i, a)| *i == id && a.contains(&format!("--resume {conv}"))), "{all:?}");
}

/// 2・2b・3 の用意:フォルダ `work` で始めたセッション A を終わらせ、フォルダ `at` のペインで `garenne wrap claude --continue`
/// を動かす(B)。B には、会話の ID を届けない
struct Continued {
    l: Launcher,
    a: String,
    b: String,
    /// A のダミーの claude が、起動されたら書くファイル(消してある)
    out: PathBuf,
    pane: Pane,
    /// B のラッパーの、ペインの PTY ホストの中の ID
    pty: String,
}

impl Continued {
    /// `same` なら、B を A と同じ作業フォルダで始める。違えば、別のフォルダで
    fn new(same: bool) -> Continued {
        let l = Launcher::new();
        // 同じフォルダを、同じ書き方で渡す(/tmp と /private/tmp のような、書き方の違いを持ち込まない)
        let dir = std::fs::canonicalize(&l.core.dir).unwrap();
        let (work, elsewhere) = (dir.join("work"), dir.join("elsewhere"));
        std::fs::create_dir(&work).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        let a = idle_at(&l, &work);
        assert_eq!(view(&l, &a)["cwd"].as_str(), work.to_str(), "テストの用意:A の作業フォルダが違う");
        let out = forget(&l, &a);
        end(&l, &a);
        let pane = Pane::new(&l.core.dir);
        let err = l.core.dir.join("wrap.err");
        let cwd = if same { &work } else { &elsewhere };
        let pty = spawn(&l, &pane.1, Typed { cwd, args: &["wrap", "claude", "--continue"], err: &err, pty_sock: None });
        until("ペインで始めたものが、一覧に出ない", || l.sessions().len() == 2);
        let b = ids(&l).into_iter().find(|i| *i != a).unwrap();
        // B のダミーの claude が起動され、手が空くまで待つ(始めたばかりの揺れを持ち込まない)
        until("ペインで始めたものの手が空かない", || view(&l, &b)["activity"]["state"] == "idle");
        let v = view(&l, &b);
        assert_eq!((v["state"].as_str(), v["cwd"].as_str()), (Some("running"), cwd.to_str()), "{v}");
        assert!(v["conversation"].is_null(), "テストの用意:B に、もう会話の ID がある: {v}");
        Continued { l, a, b, out, pane, pty }
    }

    /// B は動いたまま(一覧で running、ペインのラッパーも終わっていない)
    fn b_is_still_running(&self) {
        let v = view(&self.l, &self.b);
        assert_eq!(v["state"], "running", "B を止めた: {v}");
        let h = held(&self.pane.1, &self.pty);
        assert!(h["pid"].is_i64() && h["exit"].is_null(), "B のラッパーが終わった: {h}");
    }

    /// B として、会話の ID を届ける
    fn b_learns(&self, conv: &str) {
        ok(&self.l.cli_as(Some(&self.b), &["conversation", conv]));
        until("B に届けた会話の ID が、一覧に出ない", || view(&self.l, &self.b)["conversation"] == conv);
    }
}

/// 2. 同じ作業フォルダのペインで `claude --continue` で始めたものの会話が、まだ分からないあいだは、resume を断る。
/// ほかの会話と分かったら、始まる
#[test]
fn resume_is_refused_while_a_pane_in_the_same_folder_has_not_told_its_conversation() {
    let c = Continued::new(true);
    let (l, a, b) = (&c.l, &c.a, &c.b);
    let o = resume(l, a);
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    // 終了コード 1 で、標準エラーに B の ID
    assert!(o.status.code() == Some(1) && said.contains(b.as_str()), "B({b})を挙げて断っていない: {o:?}");
    // 何も始めず、何も止めない
    nothing_started(l, a, &c.out);
    c.b_is_still_running();
    assert_eq!(view(l, a)["conversation"].as_str(), Some(format!("conv-{a}").as_str()));
    // 続き:B が、ほかの会話だと分かったら、始まる
    c.b_learns("conv-other");
    ok(&resume(l, a));
    resumed(l, a);
    c.b_is_still_running();
    assert_eq!(view(l, b)["conversation"], "conv-other");
}

/// 2b. 届いた会話が A と同じだったら、resume は断られたまま(何も始めない)
#[test]
fn resume_stays_refused_when_the_pane_turns_out_to_hold_the_same_conversation() {
    let c = Continued::new(true);
    let (l, a) = (&c.l, &c.a);
    c.b_learns(&format!("conv-{a}"));
    let o = resume(l, a);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    nothing_started(l, a, &c.out);
    c.b_is_still_running();
    // 遅れて始まらない
    std::thread::sleep(Duration::from_secs(1));
    nothing_started(l, a, &c.out);
}

/// 3. ペインで始めたものの作業フォルダが違えば、会話がまだ分からなくても、resume は始まる
#[test]
fn a_pane_in_another_folder_does_not_hold_back_resume() {
    let c = Continued::new(false);
    let (l, a) = (&c.l, &c.a);
    ok(&resume(l, a));
    resumed(l, a);
    c.b_is_still_running();
    assert!(view(l, &c.b)["conversation"].is_null());
}

/// 4. サーバーに登録できないとき(ここでは、ペインの PTY ホストのソケットの場所が正しくない)は、いままでどおり、
/// garenne につながずに claude を起動する
#[test]
fn the_wrapper_still_starts_claude_without_garenne_when_it_cannot_register() {
    let l = Launcher::new();
    let tries = wait_silently_on_resume(&l);
    let pane = Pane::new(&l.core.dir);
    let (err, nowhere) = (l.core.dir.join("wrap.err"), l.core.dir.join("no-such-pane.sock"));
    let args = ["wrap", "claude", "--resume", "conv-free"];
    let pty = spawn(&l, &pane.1, Typed { cwd: &l.core.dir, args: &args, err: &err, pty_sock: Some(&nowhere) });
    until("登録できないときに、claude が起動されない", || {
        !held(&pane.1, &pty)["exit"].is_null() || !tried(&tries).is_empty()
    });
    let (all, said) = (tried(&tries), read(&err));
    // claude は、引数をそのまま受けて、1回起動される。garenne のセッションの ID は渡らない
    assert_eq!(all.len(), 1, "claude が起動されていない(標準エラー:{said})");
    assert!(all[0].0.is_empty() && all[0].1.ends_with("--resume conv-free"), "garenne につないで起動した: {all:?}");
    // ラッパーは claude に替わって、動いたまま
    let h = held(&pane.1, &pty);
    assert!(h["pid"].is_i64() && h["exit"].is_null(), "ペインのコマンドが終わった: {h}(標準エラー:{said})");
    // 一覧には出ない
    assert_eq!(ids(&l), Vec::<String>::new(), "登録できなかったのに、一覧に出た");
}

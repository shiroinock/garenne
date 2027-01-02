//! 受け入れテスト:Codex のキューに足した「inbox で読む」の文を、読んだあと・セッションが終わったあとに残さない
//!
//! 実装する者でない者が、実装の前に書いた。確かめること・置き方・実行のコマンド・実装の前の main での結果は、同じフォルダの
//! `spec.md` にある。
//!
//! # 置き方
//! このファイルを、変えずに `crates/garenne/tests/core/codex_queue_accept.rs` に置き、`crates/garenne/tests/core/main.rs` に
//! `mod codex_queue_accept;` を1行足す(結合テストは、1つの実行ファイル `core` にまとめてある)。
//!
//! # 判定に使うもの
//! ダミーの `codex`(このファイルの `DUMMY`。シェルスクリプト)が持つ、キューのファイルだけ。サーバーの中の関数・ログの文・
//! ダミーが呼ばれた回数では判定しない。
//! - キュー:`<ダミーのフォルダ>/threads/<会話の ID>/q-<6桁の番号>`。1行目が文の ID、2行目からが文
//! - 「garenne の文」:文の中に `GARENNE_SESSION_ID=<セッションの ID> `(うしろは空白)と ` inbox` があるもの
//! - スイッチ(ファイルがあるあいだ有効):`list-error`(`thread/queue/list` にエラーを返す)・`app-server-exit`
//!   (`codex app-server` が、何も答えずに終了コード 1 で終わる)・`hold-queue`(`codex queue` が、足す前で待つ)
//! - `queue.pids`:`codex queue` が呼ばれるたびに、その pid を1行足す(足している最中かを、テストが知るため)
//! - `calls.log`:呼ばれた引数(失敗したときに出すだけ。判定には使わない)
//!
//! # 使った既存のヘルパー
//! `crates/garenne/tests/core/harness.rs`(`crate::harness`):`start`・`garenne`・`cli_at`・`feed`・`ok`・`wait_sock`・
//! `wait_dead_within`・`copy_exe`・`raw`・`Launcher`・`LOCAL_GIT`。ペインの代わりの PTY ホスト(`Pane`)と `held`・`agent_pid` は、
//! `resume_accept.rs` の公開されていないものと同じ中身を、このファイルに置いた。
//!
//! # 直してよい所
//! - ヘルパーの中身(サーバーの起動のしかた、hook の呼び方、`garenne stop` などの入口の引数が変わったとき)
//! - ダミーの `codex` を、本物の Codex の入出力(同じフォルダの `protocol.md`)に、より近づけること
//!
//! # 直してはいけない所
//! - それぞれのテストが確かめる中身(残る garenne の文の数、人の文とほかのセッションあての文が残ること)
//! - テストを消す・`#[ignore]` を付ける・確かめの行を外す・待つ上限のあとの確かめを外すこと
//! - ダミーを、本物の Codex と違う向きに変えること(知らない method に成功を返す、`experimentalApi` が無くても一覧を返す、など)

use crate::harness::*;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// サーバーがキューを変えるのを待つ上限(別のスレッドで `codex` を呼ぶので、すぐには変わらない)
const WAIT: Duration = Duration::from_secs(30);
/// もう失敗と分かったあとに、残る数を数えるためだけに待つ上限
const MEASURE: Duration = Duration::from_secs(3);
/// 「増えない」ことを見る前に、サーバーの処理が追いつくのを待つ長さ(`codex.rs` の既存のテストと同じ)
const SETTLE: Duration = Duration::from_millis(300);

/// ダミーの `codex`。`@S@` は、キューとスイッチを置くフォルダに置き換える。入出力の形は `protocol.md`(Codex 0.180.0 の記録)のとおり
const DUMMY: &str = r##"#!/bin/sh
S='@S@'
printf '%s\n' "$*" >> "$S/calls.log"
# 本物は、サブコマンドの前の -c を受ける(利用量の確認が付ける)
while [ "$1" = -c ] || [ "$1" = --config ]; do shift 2; done
no_thread() { printf 'failed to read thread: invalid thread-store request: no rollout found for thread id %s' "$1"; }
case "$1" in
queue)
  if [ $# -ne 4 ] || [ "$3" != --message ]; then echo 'error: unexpected arguments' >&2; exit 2; fi
  case "$2" in --thread=?*) t=${2#--thread=};; *) echo 'error: unexpected arguments' >&2; exit 2;; esac
  echo $$ >> "$S/queue.pids"
  while [ -e "$S/hold-queue" ]; do sleep 0.05; done
  case "$t" in */*|.*) t=;; esac
  if [ -z "$t" ] || [ ! -d "$S/threads/$t" ]; then
    echo "Error: failed to queue session message: thread/queue/add failed: $(no_thread "$t") (code -32603)" >&2
    exit 1
  fi
  # 番号は、消した文のものを使い直さない。mkdir で取り合うので、ロックのファイルは残らない
  n=$(ls "$S/seq" | wc -l); n=$((n + 1))
  until mkdir "$S/seq/$n" 2>/dev/null; do n=$((n + 1)); done
  id=$(printf 'q-%06d' "$n")
  printf '%s\n%s\n' "$id" "$4" > "$S/new.$$" || exit 1
  mv "$S/new.$$" "$S/threads/$t/$id" || exit 1
  echo "Queued message $id for thread $t."
  ;;
app-server)
  if [ $# -ne 1 ]; then echo "error: unexpected argument '$2'" >&2; exit 2; fi
  if [ -e "$S/app-server-exit" ]; then echo 'Error: dummy app-server exits without answering' >&2; exit 1; fi
  str() { printf '%s\n' "$line" | sed -nE 's/.*"'"$1"'"[[:space:]]*:[[:space:]]*"([^"]*)".*/\1/p'; }
  raw() { printf '%s\n' "$line" | sed -nE 's/.*"'"$1"'"[[:space:]]*:[[:space:]]*("[^"]*"|-?[0-9]+).*/\1/p'; }
  esc() { sed -e 's/\\/\\\\/g' -e 's/"/\\"/g' | awk 'NR>1{printf "\\n"}{printf "%s",$0}'; }
  fail() { printf '{"error":{"code":%s,"message":"%s"},"id":%s}\n' "$1" "$2" "$id"; }
  exp=0; told=0
  while IFS= read -r line || [ -n "$line" ]; do
    id=$(raw id); method=$(str method)
    # id の無いもの(initialized など)には答えない
    if [ -z "$id" ]; then continue; fi
    if [ "$method" = initialize ]; then
      if printf '%s\n' "$line" | grep -Eq '"experimentalApi"[[:space:]]*:[[:space:]]*true'; then exp=1; fi
      printf '{"id":%s,"result":{"userAgent":"garenne/0.180.0 (dummy)","codexHome":"%s","platformFamily":"unix","platformOs":"macos"}}\n' "$id" "$S"
      continue
    fi
    # 本物は、答えのあいだに id の無い通知をはさむ
    if [ $told -eq 0 ]; then
      told=1
      printf '{"method":"remoteControl/status/changed","params":{"status":"disabled","serverName":"example.local","installationId":"00000000-0000-4000-8000-000000000000","environmentId":null},"emittedAtMs":1798885086247}\n'
    fi
    case "$method" in
    thread/queue/list|thread/queue/delete)
      if [ $exp -eq 0 ]; then fail -32600 "$method requires experimentalApi capability"; continue; fi
      t=$(str threadId)
      case "$t" in */*|.*) t=;; esac
      if [ -z "$t" ] || [ ! -d "$S/threads/$t" ]; then fail -32603 "$(no_thread "$t")"; continue; fi
      ;;
    esac
    case "$method" in
    thread/queue/list)
      if [ -e "$S/list-error" ]; then fail -32603 'dummy codex: failed to list the queue'; continue; fi
      cursor=$(str cursor); limit=$(raw limit)
      case "$cursor" in ''|*[!0-9]*) cursor=0;; esac
      case "$limit" in ''|*[!0-9]*) limit=;; esac
      i=0; n=0; out=; next=null
      for f in "$S/threads/$t"/q-*; do
        [ -f "$f" ] || continue
        if [ $i -ge $cursor ]; then
          if [ -n "$limit" ] && [ $n -ge $limit ]; then next="\"$i\""; break; fi
          mid=$(sed -n 1p "$f" 2>/dev/null)
          # 読むあいだに、ほかのプロセスが消した
          [ -n "$mid" ] || continue
          text=$(sed 1d "$f" 2>/dev/null | esc)
          [ $n -eq 0 ] || out="$out,"
          out="$out{\"id\":\"$mid\",\"input\":[{\"type\":\"text\",\"text\":\"$text\",\"text_elements\":[]}],\"clientUserMessageId\":\"c-$mid\",\"responsesapiClientMetadata\":null}"
          n=$((n + 1))
        fi
        i=$((i + 1))
      done
      printf '{"id":%s,"result":{"data":[%s],"nextCursor":%s}}\n' "$id" "$out" "$next"
      ;;
    thread/queue/delete)
      q=$(str queuedSubmissionId); d=false
      case "$q" in
      q-*[!0-9]*) ;;
      q-?*) if rm "$S/threads/$t/$q" 2>/dev/null; then d=true; fi;;
      esac
      printf '{"id":%s,"result":{"deleted":%s}}\n' "$id" "$d"
      ;;
    *) fail -32601 "Method not found: $method";;
    esac
  done
  exit 0
  ;;
*) echo "error: unrecognized subcommand '$1'" >&2; exit 2;;
esac
"##;

/// ダミーの `codex` と、そのキューとスイッチのフォルダ
struct Dummy {
    dir: PathBuf,
    bin: PathBuf,
}

impl Dummy {
    fn new() -> Dummy {
        use std::os::unix::fs::PermissionsExt;
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let base = if Path::new("/tmp").is_dir() { PathBuf::from("/tmp") } else { std::env::temp_dir() };
        let dir = base.join(format!("gcq-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["threads", "seq"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        // 書いたファイルをそのまま実行すると、並んで動くテストの子が書き込み用に開いたものを受け継いでいるあいだ、実行できない
        // ことがある(Text file busy)ので、別のプロセスにコピーさせる
        let (src, bin) = (dir.join("codex.src"), dir.join("codex"));
        std::fs::write(&src, DUMMY.replace("@S@", dir.to_str().unwrap())).unwrap();
        std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o755)).unwrap();
        copy_exe(&src, &bin);
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        Dummy { dir, bin }
    }

    /// 会話 `thread` を、ダミーの Codex が知っているものにする(本物は、知らない会話のキューにはエラーを返す)
    fn thread(&self, thread: &str) {
        std::fs::create_dir_all(self.dir.join("threads").join(thread)).unwrap();
    }

    /// 会話 `thread` のキューにある文(足した順)
    fn texts(&self, thread: &str) -> Vec<String> {
        let Ok(list) = std::fs::read_dir(self.dir.join("threads").join(thread)) else { return Vec::new() };
        let mut files: Vec<PathBuf> = list.map(|e| e.unwrap().path()).collect();
        files.sort();
        // 読むあいだに消えたものは、もう無いものとして数えない
        let texts = files.iter().filter_map(|f| std::fs::read_to_string(f).ok());
        texts.map(|s| s.split_once('\n').map_or("", |(_, text)| text).trim_end_matches('\n').to_string()).collect()
    }

    /// 会話 `thread` のキューにある、セッション `session` あての garenne の文の数
    fn nudges(&self, thread: &str, session: &str) -> usize {
        let mark = format!("GARENNE_SESSION_ID={session} ");
        self.texts(thread).iter().filter(|t| t.contains(&mark) && t.contains(" inbox")).count()
    }

    /// 人やほかのプログラムがするように、`codex queue` を直に呼んで文を足す
    fn put(&self, thread: &str, text: &str) {
        let o = Command::new(&self.bin)
            .args(["queue", &format!("--thread={thread}"), "--message", text])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(o.status.success(), "テストの用意:ダミーの codex queue が失敗した: {o:?}");
    }

    fn switch(&self, name: &str, on: bool) {
        let f = self.dir.join(name);
        if on {
            std::fs::write(f, "").unwrap();
        } else {
            let _ = std::fs::remove_file(f);
        }
    }

    /// `codex queue` として呼ばれたプロセスの pid(呼ばれた順)
    fn queue_pids(&self) -> Vec<i64> {
        let text = std::fs::read_to_string(self.dir.join("queue.pids")).unwrap_or_default();
        text.lines().filter_map(|l| l.trim().parse().ok()).collect()
    }
}

impl Drop for Dummy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// サーバーのフォルダと、ダミーの codex。通知を送る・読む・キューを数える
struct Desk {
    dir: PathBuf,
    d: Dummy,
}

impl Desk {
    fn cli(&self, session: Option<&str>, args: &[&str]) -> String {
        ok(&cli_at(&self.dir, session, args, None))
    }

    /// Codex の SessionStart の hook として、セッション `session` の会話が `thread` だと届け出る
    fn register(&self, session: &str, thread: &str, source: &str) {
        self.d.thread(thread);
        let mut c = garenne();
        c.args(["codex", "session-start"])
            .env("GARENNE_CORE_SOCK", self.dir.join("core.sock"))
            .env("GARENNE_DATA_DIR", self.dir.join("data"))
            .env("GARENNE_SESSION_ID", session)
            .env("GARENNE_CODEX_BIN", &self.d.bin)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        feed(&mut child, &serde_json::json!({"session_id": thread, "source": source}).to_string());
        ok(&child.wait_with_output().unwrap());
    }

    /// セッション `to` に、通知を1通送る
    fn notify(&self, to: &str, body: &str) {
        self.cli(Some("sender"), &["notify", "--to", to, body]);
    }

    /// セッション `me` として inbox を読む。返すのは、読んだ通知の数
    fn read(&self, me: &str) -> usize {
        let got: Vec<serde_json::Value> = serde_json::from_str(&self.cli(Some(me), &["inbox", "--json"])).unwrap();
        got.len()
    }

    /// 「増えない」ことを見る前に、サーバーがここまでの頼みを処理し終えるのを待つ:別のセッションに通知を送り、その文がキューに
    /// 足されるのを待ってから、もう少し待つ
    fn settle(&self) {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let (session, thread) = (format!("sync-{n}"), format!("t-sync-{n}"));
        self.register(&session, &thread, "startup");
        self.notify(&session, "x");
        assert!(
            wait_for(WAIT, || self.d.nudges(&thread, &session) >= 1),
            "テストの用意:別のセッション {session} への通知で、Codex のキューに文が足されない\n{}",
            self.seen()
        );
        std::thread::sleep(SETTLE);
    }

    /// 失敗したときに出す:ダミーの codex が呼ばれた引数と、サーバーのログ
    fn seen(&self) -> String {
        let read = |name: &str| std::fs::read_to_string(self.dir.join(name)).unwrap_or_default();
        let calls = std::fs::read_to_string(self.d.dir.join("calls.log")).unwrap_or_default();
        format!("ダミーの codex が呼ばれた引数:\n{calls}\nサーバーのログ:\n{}", read("log"))
    }

    /// garenne の `inbox で読む` の文と同じ形の文(セッション `session` あて)
    fn nudge_text(&self, session: &str) -> String {
        format!(
            "本体から通知が届いた。`GARENNE_SESSION_ID={session} GARENNE_CORE_SOCK='{}' GARENNE_DATA_DIR='{}' '{}' inbox` で読む。",
            self.dir.join("core.sock").display(),
            self.dir.join("data").display(),
            std::fs::canonicalize(env!("CARGO_BIN_EXE_garenne")).unwrap().display()
        )
    }
}

/// `ok` が `limit` のうちに成り立ったか
fn wait_for(limit: Duration, mut ok: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    loop {
        if ok() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// サーバーだけを、ダミーの codex を使う形で起動する(セッションは起動しない。ID は、テストが決めた文字列)
struct Bench {
    _core: Core,
    q: Desk,
}

fn bench() -> Bench {
    let d = Dummy::new();
    let mut c = start();
    let _ = c.child.kill();
    let _ = c.child.wait();
    let mut cmd = garenne();
    cmd.arg("serve")
        .envs(LOCAL_GIT)
        .env("GARENNE_CORE_SOCK", c.sock())
        .env("GARENNE_DATA_DIR", c.data())
        .env("GARENNE_CODEX_BIN", &d.bin)
        .env("GARENNE_TRIALS", c.dir.join("garenne/trials"));
    for poll in ["USAGE", "WINDOWS", "REVERTS", "RUNS", "LOAD", "DISK", "NAMES", "CLOUD", "LEFTOVER"] {
        cmd.env(format!("GARENNE_{poll}_POLL_MS"), "0");
    }
    let log = std::fs::OpenOptions::new().create(true).append(true).open(c.dir.join("log")).unwrap();
    c.child = cmd.stderr(log).spawn().unwrap();
    wait_sock(&c.sock());
    Bench { q: Desk { dir: c.dir.clone(), d }, _core: c }
}

/// a. 1回のターンの中で「通知が届く→読む」を16回くり返すと、キューに残る garenne の文は 0 個
#[test]
fn reading_each_notice_in_a_long_turn_leaves_no_nudge_in_the_codex_queue() {
    let b = bench();
    let q = &b.q;
    let (me, thread) = ("lead-a", "t-a");
    q.register(me, thread, "startup");
    let count = || q.d.nudges(thread, me);
    // 読んだあとに 0 個に戻らなかった、初めての回
    let mut first_left: Option<(usize, usize)> = None;
    for round in 1..=16 {
        if first_left.is_some() {
            // もう失敗と分かっている。残る数を数えるためだけに、前の `codex queue` の終わりをサーバーが受け取るのを待つ
            std::thread::sleep(Duration::from_millis(150));
        }
        let before = count();
        q.notify(me, &format!("{round} 通目"));
        let grew = wait_for(if before == 0 { WAIT } else { MEASURE }, || count() > before);
        assert!(
            grew || before > 0,
            "{round} 回目の通知が届いたのに、Codex のキューに garenne の文が足されない\n{}",
            q.seen()
        );
        assert_eq!(q.read(me), 1, "テストの用意:{round} 回目の inbox で読めた通知の数");
        if first_left.is_none() && !wait_for(WAIT, || count() == 0) {
            first_left = Some((round, count()));
        }
    }
    let left = count();
    assert!(
        first_left.is_none() && left == 0,
        "通知を16回読み終えたのに、Codex のキューに garenne の文が {left} 個残っている(初めて残ったのは {} 回目に読んだあと)\n{:?}\n{}",
        first_left.map_or(0, |(round, _)| round),
        q.d.texts(thread),
        q.seen()
    );
}

/// b. 読まないうちに何通届いても、もう一度届け出ても、キューにある garenne の文は 1 個
#[test]
fn unread_notices_keep_one_nudge_in_the_codex_queue() {
    let b = bench();
    let q = &b.q;
    let (me, thread) = ("lead-b", "t-b");
    q.register(me, thread, "startup");
    for n in 1..=8 {
        q.notify(me, &format!("{n} 通目"));
    }
    assert!(wait_for(WAIT, || q.d.nudges(thread, me) >= 1), "通知が届いたのに、garenne の文が足されない\n{}", q.seen());
    q.settle();
    assert_eq!(q.d.nudges(thread, me), 1, "読まないうちに8通届いたあとの、garenne の文の数\n{}", q.seen());
    // 読まないうちに、Codex が同じ会話をもう一度届け出る(`codex resume` や、会話の圧縮のあとの SessionStart)
    q.register(me, thread, "resume");
    q.settle();
    assert_eq!(
        q.d.nudges(thread, me),
        1,
        "読まないうちに同じ会話をもう一度届け出たあとの、garenne の文の数(もうある文に重ねて足している)\n{:?}\n{}",
        q.d.texts(thread),
        q.seen()
    );
    // 続けて届いても、増えない
    q.notify(me, "9 通目");
    q.settle();
    assert_eq!(q.d.nudges(thread, me), 1, "もう一度届け出たあとに届いた通知のあとの、garenne の文の数\n{}", q.seen());
}

/// d. 自分あての garenne の文を消すときに、人が足した文と、ほかのセッションあての文は残す
#[test]
fn messages_of_the_human_and_of_other_sessions_stay_in_the_codex_queue() {
    let b = bench();
    let q = &b.q;
    let (me, thread) = ("lead-d", "t-d");
    let (other, other_thread) = ("other-d", "t-o");
    q.register(me, thread, "startup");
    q.register(other, other_thread, "startup");
    // 同じ会話のキューに、人が足した文と、ID の前半が同じ別のセッションあての garenne の文がある
    let human = "人が足した文。inbox は読まなくてよい";
    let foreign = q.nudge_text("lead-d2");
    q.d.put(thread, human);
    q.d.put(thread, &foreign);
    // ほかのセッションには、読んでいない通知がある
    q.notify(other, "x");
    assert!(
        wait_for(WAIT, || q.d.nudges(other_thread, other) == 1),
        "テストの用意:{other} の文が足されない\n{}",
        q.seen()
    );
    // 別のセッションあての文があっても、自分あての文は足される
    q.notify(me, "x");
    assert!(
        wait_for(WAIT, || q.d.nudges(thread, me) >= 1),
        "キューに人の文と、別のセッションあての文があるとき、通知が届いても garenne の文が足されない\n{}",
        q.seen()
    );
    assert_eq!(q.read(me), 1);
    let gone = wait_for(WAIT, || q.d.nudges(thread, me) == 0);
    q.settle();
    let texts = q.d.texts(thread);
    assert!(texts.iter().any(|t| t == human), "人が足した文が、キューから消えた: {texts:?}\n{}", q.seen());
    assert!(texts.iter().any(|t| *t == foreign), "別のセッションあての文が、キューから消えた: {texts:?}\n{}", q.seen());
    assert_eq!(
        q.d.nudges(other_thread, other),
        1,
        "読んでいない通知のある、ほかのセッションの文の数: {:?}\n{}",
        q.d.texts(other_thread),
        q.seen()
    );
    assert!(gone, "inbox を読んだのに、自分あての garenne の文がキューに残っている: {texts:?}\n{}", q.seen());
}

/// e. キューの一覧がエラーを返しても、`codex app-server` が答えずに終わっても、通知の文は足される
#[test]
fn a_nudge_is_still_queued_when_the_codex_queue_cannot_be_listed() {
    let b = bench();
    let q = &b.q;
    q.d.switch("list-error", true);
    q.register("lead-e", "t-e", "startup");
    q.notify("lead-e", "x");
    assert!(
        wait_for(WAIT, || q.d.nudges("t-e", "lead-e") >= 1),
        "thread/queue/list がエラーを返すとき、通知が届いても garenne の文が足されない\n{}",
        q.seen()
    );
    std::thread::sleep(SETTLE);
    assert_eq!(q.d.nudges("t-e", "lead-e"), 1, "{}", q.seen());
    q.d.switch("list-error", false);
    q.d.switch("app-server-exit", true);
    q.register("lead-e2", "t-e2", "startup");
    q.notify("lead-e2", "x");
    assert!(
        wait_for(WAIT, || q.d.nudges("t-e2", "lead-e2") >= 1),
        "codex app-server が答えずに終わるとき、通知が届いても garenne の文が足されない\n{}",
        q.seen()
    );
    std::thread::sleep(SETTLE);
    assert_eq!(q.d.nudges("t-e2", "lead-e2"), 1, "{}", q.seen());
}

/// f. `codex queue` で足している最中に読み終わったときも、最後は 0 個。そのあと届いた通知では、また 1 個
#[test]
fn a_nudge_queued_while_the_inbox_is_read_does_not_stay() {
    let b = bench();
    let q = &b.q;
    let (me, thread) = ("lead-f", "t-f");
    q.register(me, thread, "startup");
    q.d.switch("hold-queue", true);
    q.notify(me, "x");
    let called = wait_for(WAIT, || !q.d.queue_pids().is_empty());
    if !called {
        q.d.switch("hold-queue", false);
    }
    assert!(called, "通知が届いたのに、codex queue が呼ばれない\n{}", q.seen());
    // 足し終わる前に読む
    let read = q.read(me);
    q.d.switch("hold-queue", false);
    assert_eq!(read, 1);
    // 待たせていた `codex queue` が終わる(足し終わるか、サーバーに止められる)のを待ってから、残りを見る
    for pid in q.d.queue_pids() {
        wait_dead_within(pid, WAIT);
    }
    let gone = wait_for(WAIT, || q.d.nudges(thread, me) == 0);
    assert!(
        gone,
        "足している最中に inbox を読み終わったあと、garenne の文が {} 個残っている\n{}",
        q.d.nudges(thread, me),
        q.seen()
    );
    q.notify(me, "y");
    assert!(
        wait_for(WAIT, || q.d.nudges(thread, me) >= 1),
        "そのあと届いた通知で、garenne の文が足されない\n{}",
        q.seen()
    );
    q.settle();
    assert_eq!(q.d.nudges(thread, me), 1, "{}", q.seen());
}

/// サーバーが起動した、ダミーの Codex のタスクリード
struct Lab {
    l: Launcher,
    q: Desk,
}

impl Lab {
    fn new() -> Lab {
        let d = Dummy::new();
        let l = Launcher::with_env(&[("GARENNE_CODEX_BIN", d.bin.to_str().unwrap())]);
        Lab { q: Desk { dir: l.core.dir.clone(), d }, l }
    }

    /// Codex のタスクリードを起動し、会話 `thread` を届け出させ、通知を1通送って、garenne の文が 1 個になるのを待つ。返すのは ID
    fn lead_with_an_unread_notice(&self, thread: &str) -> String {
        let id = ok(&self.l.cli(&["start", "codex", "--role", "lead", "最初の頼み"])).trim().to_string();
        self.l.out_of("codex", &id);
        self.q.register(&id, thread, "startup");
        self.q.notify(&id, "x");
        assert!(
            wait_for(WAIT, || self.q.d.nudges(thread, &id) == 1),
            "テストの用意:通知が届いたのに、garenne の文が 1 個にならない({} 個)\n{}",
            self.q.d.nudges(thread, &id),
            self.q.seen()
        );
        id
    }

    fn view(&self, id: &str) -> serde_json::Value {
        self.l.sessions().into_iter().find(|s| s["id"] == id).unwrap()
    }
}

/// ペインの代わり:サーバーのものとは別の PTY ホスト
struct Pane(std::process::Child, PathBuf);

impl Pane {
    fn new(dir: &Path) -> Pane {
        let sock = dir.join("pane.sock");
        let child = garenne().arg("pty-serve").env("GARENNE_PTY_SOCK", &sock).stderr(Stdio::null()).spawn().unwrap();
        wait_sock(&sock);
        Pane(child, sock)
    }

    /// このペインで `garenne <cmd>` を動かす。返すのは、PTY ホストの中の ID。`harness.rs` の `spawn_in_pane` と同じだが、人の
    /// Codex の設定(`~/.codex`)を読まないように、HOME を、サーバーと同じ、無いフォルダにする(CODEX_HOME がサーバーと違うと、
    /// ラッパーは garenne につながない)
    fn run(&self, l: &Launcher, cmd: &[&str]) -> String {
        let dir = &l.core.dir;
        let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap());
        let (core, data) = (dir.join("core.sock"), dir.join("data"));
        let env = [
            ("PATH", path.as_str()),
            ("HOME", "/nonexistent"),
            ("GARENNE_CORE_SOCK", core.to_str().unwrap()),
            ("GARENNE_DATA_DIR", data.to_str().unwrap()),
            ("GARENNE_FAKE_IDLE", "1"),
        ];
        let script = format!("exec \"$0\" \"$@\" 2>> '{}'", dir.join("wrap.err").display());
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
        let v = raw(&self.1, &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op });
        v["id"].as_str().unwrap_or_else(|| panic!("{v}")).to_string()
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = Command::new("kill").arg(self.0.id().to_string()).status();
        let _ = self.0.wait();
    }
}

/// c. 未読があるままセッションを止めると 0 個。人がペインで同じ会話を再開すると 1 個
#[test]
fn stopping_a_session_with_unread_notices_clears_its_nudge_and_resuming_queues_one() {
    let lab = Lab::new();
    let (q, l) = (&lab.q, &lab.l);
    let thread = "t-c";
    let id = lab.lead_with_an_unread_notice(thread);
    ok(&l.cli(&["stop", &id]));
    assert!(
        wait_for(WAIT, || lab.view(&id)["state"] != "running"),
        "テストの用意:`garenne stop` で止めたのに、一覧で動いたまま"
    );
    let gone = wait_for(WAIT, || q.d.nudges(thread, &id) == 0);
    assert!(
        gone,
        "未読があるままセッションを止めたあと、garenne の文が {} 個残っている\n{}",
        q.d.nudges(thread, &id),
        q.seen()
    );
    // 人が、ペインで `codex resume <会話の ID>` を始める。同じ ID のセッションとして動き、Codex が SessionStart の hook で届け出る
    let pane = Pane::new(&l.core.dir);
    let pty = pane.run(l, &["wrap", "codex", "resume", thread]);
    assert!(
        wait_for(WAIT, || {
            let v = lab.view(&id);
            v["pty"] == *pty && v["state"] == "running"
        }),
        "テストの用意:ペインで再開したのに、{id} が動いていない: {}\n{}",
        lab.view(&id),
        std::fs::read_to_string(l.core.dir.join("wrap.err")).unwrap_or_default()
    );
    q.register(&id, thread, "resume");
    assert!(
        wait_for(WAIT, || q.d.nudges(thread, &id) >= 1),
        "未読があるセッションを再開したのに、garenne の文が足されない\n{}",
        q.seen()
    );
    q.settle();
    assert_eq!(q.d.nudges(thread, &id), 1, "再開したあとの、garenne の文の数\n{}", q.seen());
    // 再開したあとに読めば、また 0 個
    assert_eq!(q.read(&id), 1);
    assert!(
        wait_for(WAIT, || q.d.nudges(thread, &id) == 0),
        "再開したあとに inbox を読んだのに、garenne の文が残っている\n{}",
        q.seen()
    );
}

/// PTY ホスト `sock` の中のセッション `pty` の様子
fn held(sock: &Path, pty: &str) -> serde_json::Value {
    let op = garenne_pty::proto::Op::List;
    let v = raw(sock, &garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op });
    v["sessions"].as_array().unwrap().iter().find(|s| s["id"] == pty).cloned().unwrap_or_default()
}

/// c(もう1つの終わり方). 未読があるまま、Codex のプロセスが自分で終わったときも 0 個
#[test]
fn a_session_that_ended_by_itself_with_unread_notices_has_no_nudge_left() {
    let lab = Lab::new();
    let (q, l) = (&lab.q, &lab.l);
    let thread = "t-c2";
    let id = lab.lead_with_an_unread_notice(thread);
    // `garenne stop` を使わずに、エージェントのプロセスを終わらせる
    let pty = lab.view(&id)["pty"].as_str().unwrap().to_string();
    let v = held(&l.core.dir.join("pty.sock"), &pty);
    let pid = v["pid"].as_i64().unwrap_or_else(|| panic!("テストの用意:PTY ホストの一覧に pid が無い: {v}"));
    assert!(Command::new("kill").args(["-TERM", &pid.to_string()]).status().unwrap().success());
    wait_dead_within(pid, WAIT);
    // 画面が一覧を読み続けるのと同じに、一覧を読みながら待つ
    assert!(
        wait_for(WAIT, || lab.view(&id)["state"] == "exited"),
        "テストの用意:終わったことが、一覧に出ない: {}",
        lab.view(&id)
    );
    let gone = wait_for(WAIT, || lab.view(&id)["state"] == "exited" && q.d.nudges(thread, &id) == 0);
    assert!(
        gone,
        "未読があるまま Codex のプロセスが終わったあと、garenne の文が {} 個残っている\n{}",
        q.d.nudges(thread, &id),
        q.seen()
    );
}

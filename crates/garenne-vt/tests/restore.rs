//! 持ち手と garenne-vt をつなぎ、開き直したときに届くものを確かめる。

use garenne_pty::proto::{self, Op, Request, Response};
use garenne_vt::Terminal;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

struct Holder {
    dir: PathBuf,
    sock: PathBuf,
    vt: PathBuf,
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        if self.vt != real() {
            let _ = std::fs::remove_file(&self.vt);
        }
    }
}

/// 持ち手を、このプロセスの中で動かす(garenne-vt だけを別のプロセスにする)
fn start(vt: PathBuf) -> Holder {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // Unix ソケットのパスには長さの上限があるので、短い場所に置く
    let dir = PathBuf::from(format!("/tmp/gvt-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("pty.sock");
    let (path, exe) = (sock.clone(), vt.clone());
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(garenne_pty::server::serve_with(&path, Some(exe))).unwrap();
    });
    wait("持ち手が立つ", || UnixStream::connect(&sock).is_ok());
    Holder { dir, sock, vt }
}

fn real() -> PathBuf {
    env!("CARGO_BIN_EXE_garenne-vt").into()
}

/// garenne-vt の代わりに動かすシェルのスクリプト
fn fake(name: &str, script: &str) -> PathBuf {
    let p = PathBuf::from(format!("/tmp/gvt-{}-{name}.sh", std::process::id()));
    std::fs::write(&p, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
    p
}

fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(60);
    while !f() {
        assert!(Instant::now() < until, "時間切れ: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Holder {
    fn send(&self, op: Op) -> (Response, BufReader<UnixStream>) {
        let s = UnixStream::connect(&self.sock).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
        (&s).write_all(format!("{}\n", serde_json::to_string(&Request { v: proto::VERSION, op }).unwrap()).as_bytes())
            .unwrap();
        let mut r = BufReader::new(s);
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        (serde_json::from_str(&line).unwrap(), r)
    }
    fn spawn(&self, script: &str) -> String {
        let cmd = vec!["/bin/sh".into(), "-c".into(), script.into()];
        let (res, _) =
            self.send(Op::Spawn { cmd, cwd: Some("/".into()), env: None, cols: 80, rows: 24, status_token: None });
        res.id.unwrap_or_else(|| panic!("{:?}", res.error))
    }
    fn attach(&self, id: &str, cols: u16, rows: u16) -> (bool, BufReader<UnixStream>) {
        let (res, r) = self.send(Op::Attach { id: id.into(), cols, rows, follow: false });
        assert!(res.ok, "{:?}", res.error);
        (res.restored, r)
    }
    fn records(&self) -> Vec<serde_json::Value> {
        let s = std::fs::read_to_string(self.dir.join("pty.sock.restore.jsonl")).unwrap_or_default();
        s.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
}

/// 出力に needle が出るまで読む
fn read_until(r: &mut impl Read, needle: &str) -> Vec<u8> {
    let mut got = Vec::new();
    while !String::from_utf8_lossy(&got).contains(needle) {
        let mut head = [0u8; 5];
        r.read_exact(&mut head).unwrap();
        let mut p = vec![0; u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize];
        r.read_exact(&mut p).unwrap();
        assert_eq!(head[0], proto::OUT_DATA, "{needle:?} の前に終わった");
        got.extend(p);
    }
    got
}

fn input(r: &mut BufReader<UnixStream>, s: &str) {
    r.get_mut().write_all(&proto::encode_frame(proto::FRAME_INPUT, s.as_bytes())).unwrap();
}

/// モードと題のあと、最近の出力の量(1 MiB)の倍ほどを出す。1行は、同じところに何度も書き直して長くする
const BIG: &str = "printf '\\033[?2004h\\033[?1000h\\033]2;long-one\\007'; i=0; while [ $i -lt 6000 ]; do \
    printf '%070d\\r%070d\\r%070d\\r%070d\\r%070d\\r\\033[Kline-%s-\\r\\n' 0 0 0 0 0 $i; i=$((i+1)); done; \
    echo all-out; exec cat";

/// 最近の 1 MiB よりずっと前に出したモードと履歴も戻り、その続きの出力が抜けも重なりもなく続く
#[test]
fn long_session_comes_back() {
    let h = start(real());
    let id = h.spawn(BIG);
    let (restored, mut r) = h.attach(&id, 100, 30);
    // 初めては、生の出力のまま(問い合わせに答えられるように)
    assert!(!restored);
    read_until(&mut r, "all-out");
    drop(r);

    let (restored, mut r) = h.attach(&id, 100, 30);
    assert!(restored);
    input(&mut r, "after-1\n");
    // 終わりの改行まで待つ(改行が分かれて届くと、カーソルの場所が、持ち手の端末とずれる)
    let got = read_until(&mut r, "after-1\r\nafter-1\r\n");
    let text = String::from_utf8_lossy(&got);
    for s in ["\x1b[?2004h", "\x1b[?1000h", "long-one", "line-0-", "line-5999-"] {
        assert!(text.contains(s), "{s:?} が無い");
    }
    // 開き直した端末は、頭から全部を流した端末と同じになる
    let mut opened = Terminal::new(100, 30);
    opened.write(&got);
    let again = opened.restore().unwrap();
    drop(r);
    let (_, mut r) = h.attach(&id, 100, 30);
    let got = read_until(&mut r, "long-one\x1b\\");
    assert!(got == again, "開き直した端末と、持ち手の覚えている端末が違う");

    // 前の接続が切れたと分かる前につなぐと、大きさの持ち主が替わった記録(`owner`)が、あいだに入る
    let all = h.records();
    let rec: Vec<_> = all.iter().filter(|r| r["event"] == "attach").collect();
    assert!(rec.len() >= 2, "{all:?}");
    assert_eq!(rec[0]["why"], "first", "{all:?}");
    assert_eq!((&rec[1]["how"], &rec[1]["cols"]), (&"screen".into(), &100.into()), "{all:?}");
    assert!(rec[1]["lines"].as_u64().unwrap() > 5000 && rec[1]["at_ms"].as_u64().unwrap() > 0, "{all:?}");
}

/// つなぐ側の大きさに合わせてから書き出す
#[test]
fn restored_at_the_callers_size() {
    let h = start(real());
    let id = h.spawn("printf '%0100d' 0; echo end; exec cat");
    let (_, mut r) = h.attach(&id, 80, 24);
    read_until(&mut r, "end");
    drop(r);
    let (restored, mut r) = h.attach(&id, 120, 40);
    assert!(restored);
    // 80 桁で折り返していた行が、1行につながる
    let got = read_until(&mut r, "end");
    assert!(String::from_utf8_lossy(&got).contains(&format!("{}end", "0".repeat(100))));
}

/// 終わったセッションも、最後の画面が戻り、終了コードが届く
#[test]
fn ended_session_shows_its_last_screen() {
    let h = start(real());
    let id = h.spawn("echo bye; exit 3");
    let (_, r) = h.attach(&id, 80, 24);
    drop(r);
    wait("garenne-vt が終わる", || h.records().iter().any(|r| r["event"] == "vt_end" && r["ok"] == true));
    let (restored, mut r) = h.attach(&id, 80, 24);
    assert!(restored);
    read_until(&mut r, "bye");
    let mut rest = Vec::new();
    r.read_to_end(&mut rest).unwrap();
    assert!(rest.ends_with(&proto::encode_frame(proto::OUT_EXIT, &3u32.to_be_bytes())));
    // 大きさの違う画面からつないでも、描かれたときの大きさを伝える
    let (res, _) = h.send(Op::Attach { id, cols: 60, rows: 30, follow: true });
    assert!(res.restored);
    assert_eq!(res.size, Some((80, 24)));
}

/// garenne-vt が落ちても、セッションは動き続け、最近の出力の流し直しに戻る
#[test]
fn falls_back_when_the_parser_dies() {
    for (name, script) in [("dead", "exit 1"), ("later", "head -c 200000 >/dev/null; exit 1")] {
        let h = start(fake(name, script));
        let id = h.spawn(BIG);
        let (_, mut r) = h.attach(&id, 80, 24);
        read_until(&mut r, "all-out");
        drop(r);
        wait("落ちたと分かる", || h.records().iter().any(|r| r["event"] == "vt_end" && r["ok"] == false));
        let (restored, mut r) = h.attach(&id, 80, 24);
        assert!(!restored, "{name}");
        input(&mut r, "still-here\n");
        let got = read_until(&mut r, "still-here");
        assert!(String::from_utf8_lossy(&got).contains("line-5999-"), "{name}");
        assert_eq!(h.records().last().unwrap()["why"], "died", "{name}");
    }
}

/// garenne-vt が固まっても、出力は少し待つだけで流れ続ける
#[test]
fn falls_back_when_the_parser_hangs() {
    let h = start(fake("hang", "exec sleep 600"));
    let id = h.spawn(BIG);
    let (_, mut r) = h.attach(&id, 80, 24);
    read_until(&mut r, "all-out");
    wait("止めたと分かる", || h.records().iter().any(|r| r["event"] == "vt_end" && r["why"] == "stuck"));
    drop(r);
    let (restored, mut r) = h.attach(&id, 80, 24);
    assert!(!restored);
    read_until(&mut r, "all-out");
}

/// 開き直したものを受け取りきる前に、最近の出力の量を超えて出力が続いても、抜けない
#[test]
fn no_gap_while_the_screen_is_being_sent() {
    let h = start(real());
    let id = h.spawn(
        "i=0; while [ $i -lt 20000 ]; do echo old-$i-xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx; i=$((i+1)); done; \
         echo ready; read x; seq -f 'new-%.0f-yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy' 1 22000; echo finished; exec cat",
    );
    let (_, mut r) = h.attach(&id, 80, 24);
    read_until(&mut r, "ready");
    // もう1つの口で開き直し、読まずにおく。そのあいだに、最近の出力の量(1 MiB)より多い 1.4 MB ほどを出させる。
    // 追いついたあとの遅れは待たせない作りなので、残りがその量に収まる大きさにする
    let (restored, mut slow) = h.attach(&id, 80, 24);
    assert!(restored);
    input(&mut r, "go\n");
    std::thread::spawn(move || std::io::copy(&mut r, &mut std::io::sink()));
    std::thread::sleep(Duration::from_secs(1));
    let got = String::from_utf8(read_until(&mut slow, "finished")).unwrap();
    let new: Vec<u32> = got.split("new-").skip(1).map(|s| s.split('-').next().unwrap().parse().unwrap()).collect();
    assert!(new.iter().copied().eq(1..=22000), "抜けか重なりがある({} 行)", new.len());
}

/// 書き出しを頼まれたところで固まっても、待たせるのは1回だけで、何も残らない
#[test]
fn a_hung_restore_is_given_up_once() {
    let h = start(fake("mute", "cat >/dev/null"));
    let id = h.spawn("echo hello; exec cat");
    let (_, mut r) = h.attach(&id, 80, 24);
    read_until(&mut r, "hello");
    drop(r);
    let (restored, r) = h.attach(&id, 80, 24);
    assert!(!restored);
    drop(r);
    wait("止まる", || h.records().iter().any(|r| r["event"] == "vt_end" && r["why"] == "timeout"));
    let begun = Instant::now();
    let (restored, mut r) = h.attach(&id, 80, 24);
    assert!(!restored && begun.elapsed() < Duration::from_secs(2));
    read_until(&mut r, "hello");

    // 誰も開き直さないまま終わったときも、止まる
    h.spawn("echo bye");
    wait("終わったあとに止まる", || h.records().iter().filter(|r| r["event"] == "vt_end").count() == 2);
}

/// 固まっているあいだに終わっても、最後の出力が残る
#[test]
fn last_words_survive_a_hung_parser() {
    let h = start(fake("hang2", "exec sleep 600"));
    let id = h.spawn("head -c 700000 /dev/zero | tr '\\0' x; echo last-words");
    let (_, mut r) = h.attach(&id, 80, 24);
    read_until(&mut r, "last-words");
}

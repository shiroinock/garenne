//! 持ち手を別のプロセスで立て、口を通して確かめる。

use garenne_pty::proto::{self, Op, Request, Response, SessionInfo};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

struct Holder {
    child: Child,
    sock: PathBuf,
    _dir: TempDir,
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn start() -> Holder {
    // macOS の Unix ソケットのパスは 104 バイトまでなので、短い /tmp に置く(無ければ TMPDIR)
    let base = if Path::new("/tmp").is_dir() { PathBuf::from("/tmp") } else { std::env::temp_dir() };
    let dir = base.join(format!("gpty-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = dir.join("pty.sock");
    let child = Command::new(env!("CARGO_BIN_EXE_garenne-pty"))
        .arg("serve")
        .env("GARENNE_PTY_SOCK", &sock)
        // ここで見るのは、端末の状態を戻せないときの動き。戻すほうは garenne-vt の試験で見る
        .env("GARENNE_VT", "off")
        .stderr(std::fs::File::create(dir.join("log")).unwrap())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while UnixStream::connect(&sock).is_err() {
        assert!(
            Instant::now() < deadline,
            "持ち手が立ち上がらない: {}",
            std::fs::read_to_string(dir.join("log")).unwrap_or_default()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Holder { child, sock, _dir: TempDir(dir) }
}

/// 同じプロセスの中で並んで動く試験が、同じ場所を使わないように数え上げる
fn rand_suffix() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// 頼みごとを送り、答えと、答えのあとのストリームを返す
fn send(sock: &Path, v: u32, op: Op) -> (Response, BufReader<UnixStream>) {
    let s = UnixStream::connect(sock).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut line = serde_json::to_string(&Request { v, op }).unwrap();
    line.push('\n');
    (&s).write_all(line.as_bytes()).unwrap();
    let mut r = BufReader::new(s);
    let mut answer = String::new();
    r.read_line(&mut answer).unwrap();
    (serde_json::from_str(&answer).unwrap(), r)
}

/// 持ち手からの枠を1つ読む。切れていれば None
fn read_frame(r: &mut BufReader<UnixStream>) -> Option<(u8, Vec<u8>)> {
    let mut head = [0u8; 5];
    match r.read_exact(&mut head) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return None,
        Err(e) => panic!("{e}"),
    }
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).unwrap();
    Some((head[0], payload))
}

/// 出力に needle が出るまで読む。読んだ出力を全部返す
fn read_until(r: &mut BufReader<UnixStream>, needle: &str) -> String {
    let mut got = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !String::from_utf8_lossy(&got).contains(needle) {
        assert!(Instant::now() < deadline, "{needle:?} が出ない。出たもの: {:?}", String::from_utf8_lossy(&got));
        match read_frame(r) {
            None => panic!("{needle:?} の前に切れた。出たもの: {:?}", String::from_utf8_lossy(&got)),
            Some((proto::OUT_DATA, d)) => got.extend_from_slice(&d),
            Some((k, _)) => {
                panic!("{needle:?} の前に種類 {k} の枠が来た。出たもの: {:?}", String::from_utf8_lossy(&got))
            }
        }
    }
    String::from_utf8_lossy(&got).into_owned()
}

/// 出力を読み流し、終了コードの枠を待つ
fn read_exit(r: &mut BufReader<UnixStream>) -> u32 {
    loop {
        match read_frame(r) {
            None => panic!("終了コードの枠の前に切れた"),
            Some((proto::OUT_EXIT, p)) => return u32::from_be_bytes([p[0], p[1], p[2], p[3]]),
            Some(_) => {}
        }
    }
}

fn spawn(sock: &Path, script: &str) -> String {
    let (res, _) = send(
        sock,
        proto::VERSION,
        Op::Spawn {
            cmd: vec!["/bin/sh".into(), "-c".into(), script.into()],
            cwd: None,
            env: None,
            cols: 80,
            rows: 24,
            status_token: None,
        },
    );
    assert!(res.ok, "{:?}", res.error);
    res.id.unwrap()
}

fn list(sock: &Path) -> Vec<SessionInfo> {
    let (res, _) = send(sock, proto::VERSION, Op::List);
    res.sessions.unwrap()
}

#[test]
fn reattach_replays_and_keeps_session() {
    let h = start();
    let id = spawn(&h.sock, "echo hello-garenne; exec cat");

    // つないで、入力が届き、出力が返ること
    let (res, mut r) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 100, rows: 30, follow: false });
    assert!(res.ok, "{:?}", res.error);
    assert_eq!(res.id.as_deref(), Some(id.as_str()));
    read_until(&mut r, "hello-garenne");
    r.get_mut().write_all(&proto::encode_frame(proto::FRAME_INPUT, b"ping-1\n")).unwrap();
    read_until(&mut r, "ping-1");
    // 呼び手が切れても、セッションは生きている
    drop(r);
    std::thread::sleep(Duration::from_millis(200));
    let s = list(&h.sock).into_iter().find(|s| s.id == id).unwrap();
    assert_eq!(s.exit, None);

    // つなぎ直すと、前の出力が流し直され、続きが使える
    let (res, mut r) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 100, rows: 30, follow: false });
    assert!(res.ok);
    let replay = read_until(&mut r, "ping-1");
    assert!(replay.contains("hello-garenne"), "{replay:?}");
    r.get_mut().write_all(&proto::encode_frame(proto::FRAME_INPUT, b"ping-2\n")).unwrap();
    read_until(&mut r, "ping-2");
}

#[test]
fn resize_reaches_the_child() {
    let h = start();
    // 大きさが変わったら、子が stty で読んだ大きさを出す
    let id = spawn(&h.sock, "trap 'stty size' WINCH; stty size; while :; do sleep 0.1; done");
    let (res, mut r) = send(&h.sock, proto::VERSION, Op::Attach { id, cols: 80, rows: 24, follow: false });
    assert!(res.ok);
    read_until(&mut r, "24 80");
    r.get_mut().write_all(&proto::encode_frame(proto::FRAME_RESIZE, &proto::resize_payload(120, 40))).unwrap();
    read_until(&mut r, "40 120");
}

/// 大きさの知らせを待つ(あいだの出力は読み流す)
fn wait_size(r: &mut BufReader<UnixStream>, want: (u16, u16, bool)) {
    loop {
        match read_frame(r) {
            None => panic!("{want:?} の知らせの前に切れた"),
            Some((proto::OUT_SIZE, p)) => {
                let got = (u16::from_be_bytes([p[0], p[1]]), u16::from_be_bytes([p[2], p[3]]), p[4] == 1);
                if got == want {
                    return;
                }
            }
            Some(_) => {}
        }
    }
}

/// 大きさの違う2つの画面からつないだとき、端末は、最後に人が触ったほうの大きさになる
#[test]
fn the_last_touched_screen_decides_the_size() {
    let h = start();
    let id = spawn(&h.sock, "trap 'stty size' WINCH; stty size; while :; do sleep 0.05; done");
    let join = |cols, rows| {
        let (res, r) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols, rows, follow: true });
        assert!(res.ok, "{:?}", res.error);
        r
    };
    let mut mac = join(200, 50);
    wait_size(&mut mac, (200, 50, true));
    // あとから開いたほうが持ち主になり、前の画面に知らせが届く
    let mut phone = join(60, 30);
    wait_size(&mut phone, (60, 30, true));
    wait_size(&mut mac, (60, 30, false));
    // 持ち主でない画面の窓を変えても、端末は変わらない。触ると、変えたあとの大きさになる
    mac.get_mut().write_all(&proto::encode_frame(proto::FRAME_RESIZE, &proto::resize_payload(180, 40))).unwrap();
    mac.get_mut().write_all(&proto::encode_frame(proto::FRAME_OWN, &[])).unwrap();
    wait_size(&mut phone, (180, 40, false));
    wait_size(&mut mac, (180, 40, true));
    // 入力だけでは替わらない(端末が自分で返す応答も、入力として届くので)
    phone.get_mut().write_all(&proto::encode_frame(proto::FRAME_INPUT, b"x")).unwrap();
    // 持ち主が切れたら、残った画面の大きさに戻る。子が新しい大きさで描いたものは、知らせのあとに届く
    std::thread::sleep(Duration::from_millis(300));
    drop(mac);
    wait_size(&mut phone, (60, 30, true));
    let mut seen = String::new();
    while !seen.contains("30 60") {
        let Some((k, d)) = read_frame(&mut phone) else { panic!("切れた: {seen}") };
        if k == proto::OUT_DATA {
            seen.push_str(&String::from_utf8_lossy(&d));
        }
    }
}

/// 前からある画面(知らせを頼まない)は、今までどおり、大きさを言うと端末がそれに合う
#[test]
fn a_screen_without_notices_resizes_as_before() {
    let h = start();
    let id = spawn(&h.sock, "trap 'stty size' WINCH; stty size; while :; do sleep 0.05; done");
    let (_, mut old) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 80, rows: 24, follow: false });
    let (_, _other) = send(&h.sock, proto::VERSION, Op::Attach { id, cols: 70, rows: 20, follow: false });
    read_until(&mut old, "20 70");
    old.get_mut().write_all(&proto::encode_frame(proto::FRAME_RESIZE, &proto::resize_payload(120, 40))).unwrap();
    // read_until は、知らせの枠が来たら落ちる
    read_until(&mut old, "40 120");
}

/// 子が読まず、入力の待ち行列が満ちたまま画面が切れても、残った画面の大きさに戻る
#[test]
fn a_gone_screen_does_not_keep_the_size_when_input_is_stuck() {
    let h = start();
    let id = spawn(&h.sock, "stty raw -echo; echo ready; exec sleep 1000");
    let (_, mut mac) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 200, rows: 50, follow: true });
    // 子が書いたあとに、もう1つをつなぐ(知らせの枠は読み流す)
    while !matches!(read_frame(&mut mac), Some((proto::OUT_DATA, d)) if d.ends_with(b"ready\n")) {}
    let (res, phone) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 60, rows: 30, follow: false });
    // 流し直すものの大きさ(立てたときの大きさか、前の画面の大きさ。いま開いた画面のものではない)
    assert!([Some((80, 24)), Some((200, 50))].contains(&res.size), "{:?}", res.size);
    wait_size(&mut mac, (60, 30, false));
    phone.get_ref().set_write_timeout(Some(Duration::from_secs(1))).unwrap();
    let frame = proto::encode_frame(proto::FRAME_INPUT, &[b'x'; 65536]);
    while phone.get_ref().write_all(&frame).is_ok() {}
    drop(phone);
    wait_size(&mut mac, (200, 50, true));
    assert_eq!(list(&h.sock).into_iter().find(|s| s.id == id).unwrap().attached, 1);
}

/// 中のプログラムが端末の大きさを変えていても、つなぐと、つないだ画面の大きさに戻る
#[test]
fn joining_at_the_same_size_undoes_a_change_by_the_child() {
    let h = start();
    let id = spawn(&h.sock, "stty rows 40 cols 120; trap 'stty size' WINCH; echo ready; while :; do sleep 0.05; done");
    let (_, mut a) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 80, rows: 24, follow: false });
    read_until(&mut a, "ready");
    a.get_mut().write_all(&proto::encode_frame(proto::FRAME_RESIZE, &proto::resize_payload(80, 24))).unwrap();
    let (_, mut b) = send(&h.sock, proto::VERSION, Op::Attach { id, cols: 80, rows: 24, follow: false });
    read_until(&mut b, "24 80");
}

/// 前と同じ大きさの端末でつないでも、高さを一瞬変えて描き直させる
#[test]
fn attaching_at_the_same_size_redraws() {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    let h = start();
    let id = spawn(&h.sock, "trap 'echo winch; stty size' WINCH; echo ready; while :; do sleep 0.05; done");
    // 縮めた大きさは一瞬なので、混んでいると、子が読む前に戻っている。持ち手は、大きさが替わるたびに1つずつ画面に知らせるので、
    // もう1つの画面をつないで、そこで見る。子が合図を受けられるようになるのも、ここで待つ
    let (_, mut watch) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 80, rows: 24, follow: true });
    watch.get_ref().set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let mut drawn = String::new();
    while !drawn.contains("ready") {
        let Some((k, d)) = read_frame(&mut watch) else { panic!("切れた: {drawn}") };
        if k == proto::OUT_DATA {
            drawn.push_str(&String::from_utf8_lossy(&d));
        }
    }
    let size = PtySize { rows: 24, cols: 80, pixel_width: 0, pixel_height: 0 };
    let pty = native_pty_system().openpty(size).unwrap();
    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_garenne-pty"));
    cmd.args(["attach", &id]);
    // 既定はホームで、Nix のビルドの中には無い
    cmd.cwd("/");
    cmd.env("GARENNE_PTY_SOCK", &h.sock);
    let mut child = pty.slave.spawn_command(cmd).unwrap();
    let mut out = pty.master.try_clone_reader().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = out.read(&mut buf) {
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
        }
    });
    wait_size(&mut watch, (80, 23, false));
    wait_size(&mut watch, (80, 24, false));
    let (mut seen, deadline) = (String::new(), Instant::now() + Duration::from_secs(60));
    // 子には合図が届き、元の大きさで終わる
    let done = |s: &str| s.split_once("winch").is_some_and(|(_, after)| after.contains("24 80"));
    while !done(&seen) && Instant::now() < deadline {
        seen.push_str(&rx.recv_timeout(Duration::from_millis(100)).unwrap_or_default());
    }
    let _ = child.kill();
    assert!(done(&seen), "{seen}");
}

/// ほかの画面(スマホなど)が大きさを決めているあいだは、崩れた出力の代わりに断りを出し、キーを打つか、相手が離れると戻る
#[test]
fn a_terminal_steps_aside_and_comes_back() {
    use portable_pty::{CommandBuilder, PtySize, native_pty_system};
    let h = start();
    let id = spawn(&h.sock, "echo hajime; while read -r x; do echo \"got:$x\"; stty size; done");
    let size = PtySize { rows: 30, cols: 100, pixel_width: 0, pixel_height: 0 };
    let pty = native_pty_system().openpty(size).unwrap();
    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_garenne-pty"));
    cmd.args(["attach", &id]);
    cmd.cwd("/");
    cmd.env("GARENNE_PTY_SOCK", &h.sock);
    let mut child = pty.slave.spawn_command(cmd).unwrap();
    let (mut out, mut keys) = (pty.master.try_clone_reader().unwrap(), pty.master.take_writer().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = out.read(&mut buf) {
            let _ = tx.send(buf[..n].to_vec());
        }
    });
    let mut seen = Vec::new();
    // `want` が出るまで読み、そこまでを捨てる
    let mut shown = |want: &str| {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let text = String::from_utf8_lossy(&seen).into_owned();
            if let Some(at) = text.find(want) {
                let before = text[..at].to_string();
                seen = text.as_bytes()[at + want.len()..].to_vec();
                return before;
            }
            assert!(Instant::now() < end, "{want} が出ない: {text:?}");
            seen.extend(rx.recv_timeout(Duration::from_millis(100)).unwrap_or_default());
        }
    };
    shown("hajime");
    keys.write_all(b"one\r").unwrap();
    shown("got:one");
    shown("30 100");

    // スマホが開くと、断りに替わる。そのあいだの出力は、ここには出さない
    let (_, mut phone) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 40, rows: 20, follow: true });
    shown("ほかの画面(40×20)で使っている");
    phone.get_mut().write_all(&proto::encode_frame(proto::FRAME_INPUT, b"two\r")).unwrap();
    let mut got = String::new();
    while !got.contains("20 40") {
        let (kind, b) = read_frame(&mut phone).unwrap();
        got.push_str(if kind == proto::OUT_DATA { std::str::from_utf8(&b).unwrap() } else { "" });
    }
    // 端末が自分で返す応答では戻らず、キーを打つと戻る。そのキーは、中に届かない
    std::thread::sleep(Duration::from_millis(600));
    keys.write_all(b"\x1b[1;1R").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    keys.write_all(b"\r").unwrap();
    let before = shown("got:two");
    assert!(before.contains("\x1bc"), "消さずに重ねて出した: {before:?}");
    keys.write_all(b"three\r").unwrap();
    let before = shown("got:three");
    assert!(!before.contains("got:\r"), "戻るためのキーが届いた: {before:?}");
    shown("30 100");

    // 断りのあいだに貼り付けた長いものは、続きも届かない。分かれて届いた応答では戻らない
    phone.get_mut().write_all(&proto::encode_frame(proto::FRAME_OWN, b"")).unwrap();
    shown("ほかの画面(40×20)で使っている");
    std::thread::sleep(Duration::from_millis(600));
    keys.write_all(b"\x1b[?0u\x1b[1;").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    keys.write_all(b"1R").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    phone.get_mut().write_all(&proto::encode_frame(proto::FRAME_INPUT, b"mada\r")).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    // 応答の頭と同じ形のキー(Alt+_)を打っても、次のキーで戻れる
    keys.write_all(b"\x1b_").unwrap();
    std::thread::sleep(Duration::from_millis(600));
    keys.write_all("nagai\r".repeat(2000).as_bytes()).unwrap();
    let before = shown("got:mada");
    assert!(before.contains("\x1bc"), "応答で戻った: {before:?}");
    keys.write_all(b"ato\r").unwrap();
    let before = shown("got:ato");
    assert!(!before.contains("nagai"), "貼り付けの続きが届いた");

    // もう一度スマホで触ると替わり、スマホが離れると、打たなくても戻る
    phone.get_mut().write_all(&proto::encode_frame(proto::FRAME_OWN, b"")).unwrap();
    shown("ほかの画面(40×20)で使っている");
    drop(phone);
    shown("got:ato");
    // 窓の大きさを変えたら、その大きさになる
    pty.master.resize(PtySize { rows: 33, cols: 111, pixel_width: 0, pixel_height: 0 }).unwrap();
    // (状態を戻せない持ち手では、つないだすぐあとに、描き直させるために一瞬だけ1行縮む。それが済むまで待つ)
    std::thread::sleep(Duration::from_millis(1500));
    keys.write_all(b"four\r").unwrap();
    shown("33 111");
    // 断りのあいだに終わっても、最後の出力を見せてから終わる
    let (_, mut phone) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 40, rows: 20, follow: true });
    shown("ほかの画面(40×20)で使っている");
    phone.get_mut().write_all(&proto::encode_frame(proto::FRAME_INPUT, b"owari\r\x04")).unwrap();
    shown("got:owari");
    assert_eq!(child.wait().unwrap().exit_code(), 0);
}

#[test]
fn version_mismatch_is_refused() {
    let h = start();
    let (res, _) = send(&h.sock, proto::VERSION + 1, Op::List);
    assert!(!res.ok);
    assert!(res.error.unwrap().contains("版"));
}

#[test]
fn kill_then_forget() {
    let h = start();
    let id = spawn(&h.sock, "exec cat");
    let (res, _) = send(&h.sock, proto::VERSION, Op::Kill { id: id.clone() });
    assert!(res.ok);
    let deadline = Instant::now() + Duration::from_secs(60);
    while list(&h.sock).iter().find(|s| s.id == id).unwrap().exit.is_none() {
        assert!(Instant::now() < deadline, "止まらない");
        std::thread::sleep(Duration::from_millis(50));
    }
    // 止まったものをもう一度 kill すると、一覧から外れる
    let (res, _) = send(&h.sock, proto::VERSION, Op::Kill { id: id.clone() });
    assert!(res.ok);
    assert!(list(&h.sock).iter().all(|s| s.id != id));
}

#[test]
fn exit_is_recorded_even_if_a_grandchild_keeps_the_pty() {
    let h = start();
    // 子はすぐ終わるが、孫が PTY を開いたまま残る
    let id = spawn(&h.sock, "sleep 30 & echo bye; exit 3");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let s = list(&h.sock).into_iter().find(|s| s.id == id).unwrap();
        if let Some(code) = s.exit {
            assert_eq!(code, 3);
            break;
        }
        assert!(Instant::now() < deadline, "終わりが記録されない");
        std::thread::sleep(Duration::from_millis(50));
    }
    // 終わったセッションにつなぐと、最後の出力を受けてから切れる
    let (res, mut r) = send(&h.sock, proto::VERSION, Op::Attach { id, cols: 80, rows: 24, follow: false });
    assert!(res.ok);
    read_until(&mut r, "bye");
    assert_eq!(read_exit(&mut r), 3);
}

#[test]
fn signal_exit_is_128_plus_signal() {
    let h = start();
    let id = spawn(&h.sock, "sleep 0.3; kill -TERM $$; sleep 5");
    let (res, mut r) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 80, rows: 24, follow: false });
    assert!(res.ok);
    assert_eq!(read_exit(&mut r), 128 + 15);
    assert_eq!(wait_exit(&h.sock, &id), 128 + 15);
}

#[test]
fn list_is_in_numeric_order() {
    let h = start();
    for _ in 0..11 {
        spawn(&h.sock, "exec cat");
    }
    let ids: Vec<u64> = list(&h.sock).iter().map(|s| s.id.rsplit('-').next().unwrap().parse().unwrap()).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted);
}

#[test]
fn second_holder_is_refused_and_keeps_the_first() {
    let h = start();
    let id = spawn(&h.sock, "exec cat");
    let out =
        Command::new(env!("CARGO_BIN_EXE_garenne-pty")).arg("serve").env("GARENNE_PTY_SOCK", &h.sock).output().unwrap();
    // garenne-pty 自身の失敗は 125(セッションの終了コードと見分けられるように。画面がシェルのペインを閉じるかに使う)
    assert_eq!(out.status.code(), Some(125));
    assert!(list(&h.sock).iter().any(|s| s.id == id));
}

#[test]
fn non_socket_at_the_path_is_not_removed() {
    let base = if Path::new("/tmp").is_dir() { PathBuf::from("/tmp") } else { std::env::temp_dir() };
    let dir = base.join(format!("gpty-{}-f{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    let _guard = TempDir(dir.clone());
    let path = dir.join("pty.sock");
    std::fs::write(&path, "keep me").unwrap();
    let out =
        Command::new(env!("CARGO_BIN_EXE_garenne-pty")).arg("serve").env("GARENNE_PTY_SOCK", &path).output().unwrap();
    assert!(!out.status.success());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep me");
}

#[test]
fn slow_reader_catches_up_without_gaps() {
    let h = start();
    // 2000 行を一気に出す。呼び手は少し遅れてから読む
    let id = spawn(&h.sock, "sleep 0.3; i=0; while [ $i -lt 2000 ]; do echo line-$i; i=$((i+1)); done; exec cat");
    let (res, mut r) = send(&h.sock, proto::VERSION, Op::Attach { id, cols: 80, rows: 24, follow: false });
    assert!(res.ok);
    std::thread::sleep(Duration::from_millis(800));
    // macOS は、garenne-pty が PTY を読むのが遅れて満ちると、改行を `\r\r\n` と1文字多く出す(garenne を通さなくても起きる)ので、
    // `\r` は見ない
    let mut got = read_until(&mut r, "line-1999");
    while !got.ends_with('\n') {
        let (kind, more) = read_frame(&mut r).expect("最後の改行の前に切れた");
        assert_eq!(kind, proto::OUT_DATA);
        got += &String::from_utf8_lossy(&more);
    }
    let got = got.replace('\r', "");
    let mut lines = got.lines().skip_while(|l| !l.starts_with("line-"));
    for i in 0..2000 {
        assert_eq!(lines.next(), Some(format!("line-{i}").as_str()), "抜けたか、並びが違う");
    }
}

fn wait_exit(sock: &Path, id: &str) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(s) = list(sock).into_iter().find(|s| s.id == id)
            && let Some(code) = s.exit
        {
            return code;
        }
        assert!(Instant::now() < deadline, "{id} が終わらない");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn kill_escalates_when_hup_is_ignored() {
    let h = start();
    let id = spawn(&h.sock, "trap '' HUP; while :; do sleep 0.1; done");
    std::thread::sleep(Duration::from_millis(200));
    let (res, _) = send(&h.sock, proto::VERSION, Op::Kill { id: id.clone() });
    assert!(res.ok);
    wait_exit(&h.sock, &id);
}

#[test]
fn env_is_the_callers() {
    let h = start();
    let env = std::collections::BTreeMap::from([
        // PATH はこの試験の PATH を渡す(Linux の Nix のサンドボックスには /usr/bin が無いので)
        ("PATH".to_string(), std::env::var("PATH").unwrap_or_default()),
        ("GARENNE_PROBE".to_string(), "from-caller".to_string()),
    ]);
    let (res, _) = send(
        &h.sock,
        proto::VERSION,
        Op::Spawn {
            cmd: vec!["/bin/sh".into(), "-c".into(), "echo probe=$GARENNE_PROBE; exec cat".into()],
            cwd: None,
            env: Some(env),
            cols: 80,
            rows: 24,
            status_token: None,
        },
    );
    assert!(res.ok, "{:?}", res.error);
    let (_, mut r) =
        send(&h.sock, proto::VERSION, Op::Attach { id: res.id.clone().unwrap(), cols: 80, rows: 24, follow: false });
    read_until(&mut r, "probe=from-caller");
}

#[test]
fn exited_sessions_are_pruned() {
    let h = start();
    let ids: Vec<String> = (0..20)
        .map(|_| {
            let id = spawn(&h.sock, "exit 0");
            wait_exit(&h.sock, &id);
            id
        })
        .collect();
    // 次に立てるときに、古い終わったものから片付ける
    spawn(&h.sock, "exec cat");
    let dead = list(&h.sock).into_iter().filter(|s| s.exit.is_some()).count();
    assert!(dead <= 16, "終わったセッションが {dead} 残った");
    assert!(list(&h.sock).iter().all(|s| s.id != ids[0]));
}

#[test]
fn missing_cwd_is_refused() {
    let h = start();
    let (res, _) = send(
        &h.sock,
        proto::VERSION,
        Op::Spawn {
            cmd: vec!["/bin/sh".into(), "-c".into(), "pwd".into()],
            cwd: Some("/nonexistent/garenne-worktree".into()),
            env: None,
            cols: 80,
            rows: 24,
            status_token: None,
        },
    );
    assert!(!res.ok);
    assert!(res.error.as_deref().unwrap_or("").contains("作業フォルダが無い"), "{:?}", res.error);
}

#[test]
fn exit_frame_arrives_even_with_input_racing() {
    let h = start();
    for _ in 0..20 {
        let id = spawn(&h.sock, "sleep 0.2; exit 7");
        let (res, mut r) = send(&h.sock, proto::VERSION, Op::Attach { id, cols: 80, rows: 24, follow: false });
        assert!(res.ok);
        // 子が終わる前後に、入力を送り続ける
        let mut w = r.get_ref().try_clone().unwrap();
        let t = std::thread::spawn(move || {
            for _ in 0..50 {
                if w.write_all(&proto::encode_frame(proto::FRAME_INPUT, b"x")).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        assert_eq!(read_exit(&mut r), 7);
        t.join().unwrap();
    }
}

#[test]
fn relative_command_path_is_resolved_from_cwd() {
    let h = start();
    let dir = h.sock.parent().unwrap().join("proj");
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let script = dir.join("scripts/agent");
    std::fs::write(&script, "#!/bin/sh\necho agent-ran\nexec cat\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (res, _) = send(
        &h.sock,
        proto::VERSION,
        Op::Spawn {
            cmd: vec!["scripts/agent".into()],
            cwd: Some(dir.to_string_lossy().into_owned()),
            env: Some(std::collections::BTreeMap::from([(
                "PATH".to_string(),
                std::env::var("PATH").unwrap_or_default(),
            )])),
            cols: 80,
            rows: 24,
            status_token: None,
        },
    );
    assert!(res.ok, "{:?}", res.error);
    let (_, mut r) =
        send(&h.sock, proto::VERSION, Op::Attach { id: res.id.clone().unwrap(), cols: 80, rows: 24, follow: false });
    read_until(&mut r, "agent-ran");
}

#[test]
fn exited_sessions_are_pruned_without_new_spawns() {
    let h = start();
    let ids: Vec<String> = (0..20).map(|_| spawn(&h.sock, "sleep 0.5; exit 0")).collect();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let ss = list(&h.sock);
        let alive = ss.iter().filter(|s| s.exit.is_none()).count();
        // 片付けるのは、終わったと分かってから、残りの出力を読み終えたあと
        if alive == 0 && ss.len() <= 16 {
            break;
        }
        assert!(Instant::now() < deadline, "動いているもの {alive}・全部で {} 残った", ss.len());
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = ids;
}

#[test]
fn live_foreign_socket_is_not_removed() {
    let base = if Path::new("/tmp").is_dir() { PathBuf::from("/tmp") } else { std::env::temp_dir() };
    let dir = base.join(format!("gpty-{}-o{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&dir).unwrap();
    let _guard = TempDir(dir.clone());
    let path = dir.join("other.sock");
    let _other = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let out =
        Command::new(env!("CARGO_BIN_EXE_garenne-pty")).arg("serve").env("GARENNE_PTY_SOCK", &path).output().unwrap();
    assert!(!out.status.success());
    assert!(UnixStream::connect(&path).is_ok(), "ほかのもののソケットが消された");
}

#[test]
fn prune_runs_when_the_last_client_detaches() {
    let h = start();
    for _ in 0..16 {
        let id = spawn(&h.sock, "exit 0");
        wait_exit(&h.sock, &id);
    }
    // つないだまま2つ終わらせる(終わったときの片付けでは外れない)
    let a = spawn(&h.sock, "sleep 0.3; exit 0");
    let b = spawn(&h.sock, "sleep 0.3; exit 0");
    let (_, mut ra) = send(&h.sock, proto::VERSION, Op::Attach { id: a, cols: 80, rows: 24, follow: false });
    let (_, mut rb) = send(&h.sock, proto::VERSION, Op::Attach { id: b, cols: 80, rows: 24, follow: false });
    read_exit(&mut ra);
    read_exit(&mut rb);
    drop(ra);
    drop(rb);
    let deadline = Instant::now() + Duration::from_secs(5);
    while list(&h.sock).iter().filter(|s| s.exit.is_some()).count() > 16 {
        assert!(Instant::now() < deadline, "切れたあとに片付かない");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn ids_are_not_reused_across_holders() {
    let a = start();
    let id_a = spawn(&a.sock, "exec cat");
    // 続けて立てても(同じミリ秒でも)重ならない
    let b = start();
    let id_b = spawn(&b.sock, "exec cat");
    assert_ne!(id_a, id_b);
}

/// ID のファイルで開く。同時に開いても1つだけ立ち、ファイルの ID が生きていればそこにつなぐ
#[test]
fn open_with_id_file_starts_one_and_reuses_it() {
    let h = start();
    let file = h.sock.parent().unwrap().join("ids/main");
    let open = || {
        Command::new(env!("CARGO_BIN_EXE_garenne-pty"))
            .args(["open", "--id-file"])
            .arg(&file)
            .args(["--", "/bin/sh", "-c", "exec cat"])
            .env("GARENNE_PTY_SOCK", &h.sock)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let mut clients: Vec<_> = (0..6).map(|_| open()).collect();
    let deadline = Instant::now() + Duration::from_secs(60);
    while list(&h.sock).iter().map(|s| s.attached).sum::<usize>() < 6 {
        assert!(Instant::now() < deadline, "6つつながらない: {:?}", list(&h.sock));
        std::thread::sleep(Duration::from_millis(50));
    }
    let live: Vec<_> = list(&h.sock).into_iter().filter(|s| s.exit.is_none()).collect();
    assert_eq!(live.len(), 1, "{live:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap().trim(), live[0].id);
    for c in &mut clients {
        let _ = c.kill();
        let _ = c.wait();
    }
    // 終わったら、次に開いたときは新しく立てて、ファイルを書き換える
    let old = live[0].id.clone();
    send(&h.sock, proto::VERSION, Op::Kill { id: old.clone() });
    wait_exit(&h.sock, &old);
    let mut c = open();
    let deadline = Instant::now() + Duration::from_secs(60);
    let new = loop {
        let id = std::fs::read_to_string(&file).unwrap_or_default().trim().to_string();
        if !id.is_empty() && id != old {
            break id;
        }
        assert!(Instant::now() < deadline, "新しく立たない");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(list(&h.sock).iter().any(|s| s.id == new && s.exit.is_none()));
    let _ = c.kill();
    let _ = c.wait();
}

#[test]
fn id_file_symlink_is_refused() {
    let h = start();
    let dir = h.sock.parent().unwrap();
    let target = dir.join("victim");
    std::fs::write(&target, "keep\n").unwrap();
    let link = dir.join("link.id");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_garenne-pty"))
        .args(["open", "--id-file"])
        .arg(&link)
        .args(["--", "/bin/sh", "-c", "exit 0"])
        .env("GARENNE_PTY_SOCK", &h.sock)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep\n");
    assert!(list(&h.sock).is_empty());
}

/// 状態の印を持つセッションを立てる
fn spawn_with_token(sock: &Path, script: &str, token: &str) -> String {
    let env = std::collections::BTreeMap::from([("PATH".to_string(), std::env::var("PATH").unwrap_or_default())]);
    let (res, _) = send(
        sock,
        proto::VERSION,
        Op::Spawn {
            cmd: vec!["/bin/sh".into(), "-c".into(), script.into()],
            cwd: None,
            env: Some(env),
            cols: 80,
            rows: 24,
            status_token: Some(token.into()),
        },
    );
    assert!(res.ok, "{:?}", res.error);
    res.id.unwrap()
}

fn status_of(sock: &Path, id: &str) -> Option<proto::AgentStatus> {
    list(sock).into_iter().find(|s| s.id == id).and_then(|s| s.status)
}

fn st(state: &str, kind: Option<&str>) -> proto::AgentStatus {
    proto::AgentStatus { state: state.into(), kind: kind.map(Into::into), ..Default::default() }
}

/// hook のように、印を添えて状態を送る
fn send_status(sock: &Path, token: &str, status: proto::AgentStatus) -> Response {
    send(sock, proto::VERSION, Op::Status { token: token.into(), status }).0
}

#[test]
fn status_is_sent_by_token() {
    let h = start();
    // 子には、送る先(このソケット)と印が渡る
    let id = spawn_with_token(&h.sock, "echo sock=[$GARENNE_PTY_SOCK] tok=[$GARENNE_STATUS_TOKEN]; exec cat", "tok123");
    let (_, mut r) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 80, rows: 24, follow: false });
    read_until(&mut r, &format!("sock=[{}] tok=[tok123]", h.sock.display()));
    assert!(send_status(&h.sock, "tok123", st("blocked", Some("permission"))).ok);
    let s = status_of(&h.sock, &id).expect("状態が無い");
    assert_eq!(s.state, "blocked");
    assert_eq!(s.kind.as_deref(), Some("permission"));
    // つなぎ直すと、答えに最新の状態が入る
    let (res, _) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 80, rows: 24, follow: false });
    assert_eq!(res.status.unwrap().state, "blocked");
    // 違う印、知らない状態、kind の抜けは断り、状態を変えない
    assert!(!send_status(&h.sock, "other", st("idle", None)).ok);
    assert!(!send_status(&h.sock, "tok123", st("waiting", None)).ok);
    assert!(!send_status(&h.sock, "tok123", st("blocked", None)).ok);
    assert_eq!(status_of(&h.sock, &id).unwrap().state, "blocked");
    // clear で消える
    assert!(send_status(&h.sock, "tok123", st("clear", None)).ok);
    assert!(status_of(&h.sock, &id).is_none());
    // 持ち手が止めて終わったら done にする(失敗ではない)
    assert!(send(&h.sock, proto::VERSION, Op::Kill { id: id.clone() }).0.ok);
    wait_exit(&h.sock, &id);
    assert_eq!(status_of(&h.sock, &id).unwrap().state, "done");
    // 終わったあとには変えない
    assert!(!send_status(&h.sock, "tok123", st("working", None)).ok);
}

#[test]
fn exit_status_and_inheritance() {
    let h = start();
    // 失敗して終わったら error、0 なら done
    let failed = spawn_with_token(&h.sock, "sleep 0.2; exit 3", "t3");
    let ok = spawn_with_token(&h.sock, "sleep 0.2", "t4");
    wait_exit(&h.sock, &failed);
    wait_exit(&h.sock, &ok);
    assert_eq!(status_of(&h.sock, &failed).unwrap().state, "error");
    assert_eq!(status_of(&h.sock, &ok).unwrap().state, "done");
    // エージェントが最後に error を伝えていたら、その説明ごと残す
    let id = spawn_with_token(&h.sock, "sleep 0.5", "t5");
    let e = proto::AgentStatus { state: "error".into(), msg: Some("認証に失敗".into()), ..Default::default() };
    assert!(send_status(&h.sock, "t5", e.clone()).ok);
    wait_exit(&h.sock, &id);
    assert_eq!(status_of(&h.sock, &id).unwrap(), e);
    // 印を渡さないセッションには、呼び手の印を受け継がせない
    let env = std::collections::BTreeMap::from([
        ("PATH".to_string(), std::env::var("PATH").unwrap_or_default()),
        ("GARENNE_STATUS_TOKEN".to_string(), "outer".to_string()),
    ]);
    let (res, _) = send(
        &h.sock,
        proto::VERSION,
        Op::Spawn {
            cmd: vec!["/bin/sh".into(), "-c".into(), "echo tok=[$GARENNE_STATUS_TOKEN]; exec cat".into()],
            cwd: None,
            env: Some(env),
            cols: 80,
            rows: 24,
            status_token: None,
        },
    );
    let (_, mut r) =
        send(&h.sock, proto::VERSION, Op::Attach { id: res.id.unwrap(), cols: 80, rows: 24, follow: false });
    read_until(&mut r, "tok=[]");
}

#[test]
fn bad_status_token_is_refused() {
    let h = start();
    let (res, _) = send(
        &h.sock,
        proto::VERSION,
        Op::Spawn {
            cmd: vec!["/bin/sh".into()],
            cwd: None,
            env: None,
            cols: 80,
            rows: 24,
            status_token: Some("a:b".into()),
        },
    );
    assert!(!res.ok);
}

/// 見張りの次の1行を読む
fn next_watch(r: &mut BufReader<UnixStream>) -> proto::WatchEvent {
    let mut line = String::new();
    assert!(r.read_line(&mut line).unwrap() > 0, "見張りが切れた");
    serde_json::from_str(&line).unwrap()
}

/// 見張りを読み進め、条件に合う一覧が来るまで待つ
fn watch_until(r: &mut BufReader<UnixStream>, what: &str, f: impl Fn(&[SessionInfo]) -> bool) -> proto::WatchEvent {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        assert!(Instant::now() < deadline, "見張りに来ない: {what}");
        let ev = next_watch(r);
        if f(&ev.sessions) {
            return ev;
        }
    }
}

#[test]
fn watch_streams_the_list_on_every_change() {
    let h = start();
    let (res, mut w) = send(&h.sock, proto::VERSION, Op::Watch);
    assert!(res.ok, "{:?}", res.error);
    // 最初の1行は今の一覧(まだ空)
    let first = next_watch(&mut w);
    assert!(first.sessions.is_empty());
    // 立てると流れる
    let id = spawn_with_token(&h.sock, "read x; exit 3", "tokw");
    let ev = watch_until(&mut w, "立てた", |s| s.iter().any(|s| s.id == id && s.exit.is_none()));
    assert!(ev.generation > first.generation);
    // 状態が変わると流れる
    assert!(send_status(&h.sock, "tokw", st("working", None)).ok);
    let ev = watch_until(&mut w, "状態", |s| {
        s.iter().any(|s| s.id == id && s.status.as_ref().is_some_and(|st| st.state == "working"))
    });
    // 同じ状態を送り直しただけでは流さない(次の1行は、そのあとの変化のぶんだけ進む)
    assert!(send_status(&h.sock, "tokw", st("working", None)).ok);
    assert!(send_status(&h.sock, "tokw", st("idle", None)).ok);
    let next = next_watch(&mut w);
    assert_eq!(next.generation, ev.generation + 1);
    // 終わると、終了コードと終わりの状態ごと流れる(一覧を引き直さなくてよい)
    let (_, mut a) = send(&h.sock, proto::VERSION, Op::Attach { id: id.clone(), cols: 80, rows: 24, follow: false });
    (a.get_mut() as &mut UnixStream).write_all(&proto::encode_frame(proto::FRAME_INPUT, b"\n")).unwrap();
    let ev = watch_until(&mut w, "終わり", |s| {
        s.iter().any(|s| s.id == id && s.exit == Some(3) && s.status.as_ref().is_some_and(|st| st.state == "error"))
    });
    drop(a);
    // 外すと流れる(つないでいた呼び手が切れるのを待ってから。終わりと同じ1行に入っていることもある)
    if ev.sessions.iter().any(|s| s.id == id && s.attached > 0) {
        watch_until(&mut w, "切れた", |s| s.iter().any(|s| s.id == id && s.attached == 0));
    }
    let (res, _) = send(&h.sock, proto::VERSION, Op::Kill { id: id.clone() });
    assert!(res.ok);
    // 答えの世代まで追いついた一覧には、外したことが入っている
    let g = res.generation.expect("答えに世代が無い");
    let ev = watch_until(&mut w, "外れた", |s| s.iter().all(|s| s.id != id));
    assert!(ev.generation >= g);
}

#[test]
fn watch_ends_when_the_caller_closes() {
    let h = start();
    let (res, w) = send(&h.sock, proto::VERSION, Op::Watch);
    assert!(res.ok);
    drop(w);
    // 見張りが閉じても、持ち手はほかの頼みに答え続ける
    let id = spawn(&h.sock, "exec cat");
    assert!(list(&h.sock).iter().any(|s| s.id == id));
}

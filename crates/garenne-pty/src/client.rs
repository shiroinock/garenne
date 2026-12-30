//! 呼び手:頼みごとを送る。`attach` では手元の端末を持ち手の PTY につなぐ。

use crate::proto::{self, Op, Request, Response};
use anyhow::{Context, Result, bail};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Mutex;

/// 頼みごとを送り、答えの行まで読んだソケットを返す
pub async fn request(path: &Path, op: Op) -> Result<(Response, BufReader<UnixStream>)> {
    let stream = UnixStream::connect(path).await.with_context(|| format!("持ち手につなげない: {}", path.display()))?;
    // 相手が自分と同じユーザーの持ち手かを確かめてから送る(頼みごとには環境変数も入るので)
    let me = unsafe { libc::getuid() };
    match stream.peer_cred() {
        Ok(cred) if cred.uid() == me => {}
        Ok(cred) => bail!("ソケットの相手が別のユーザー(uid {})なので送らない: {}", cred.uid(), path.display()),
        Err(e) => bail!("ソケットの相手を確かめられない: {e}"),
    }
    let mut stream = BufReader::new(stream);
    let mut line = serde_json::to_string(&Request { v: proto::VERSION, op })?;
    line.push('\n');
    stream.get_mut().write_all(line.as_bytes()).await?;
    let mut answer = String::new();
    if stream.read_line(&mut answer).await? == 0 {
        bail!("持ち手が答えずに切った");
    }
    let res: Response = serde_json::from_str(&answer).context("持ち手の答えが読めない")?;
    if !res.ok {
        bail!("{}", res.error.clone().unwrap_or_default());
    }
    Ok((res, stream))
}

/// 一覧の見張り。`next` で、一覧が変わるたびに全体を受け取る
pub struct Watcher {
    stream: BufReader<UnixStream>,
    /// 読みかけの行。next を select! で取り消しても、読んだところまでをここに残す(次の next で続きから読む)
    line: Vec<u8>,
}

impl Watcher {
    /// 次の一覧。持ち手が切ったら None。取り消しても安全(tokio::select! で待ってよい)
    pub async fn next(&mut self) -> Result<Option<proto::WatchEvent>> {
        // read_until は、取り消されても読んだ分を line に残す(read_line は残さないので使わない)
        while self.line.last() != Some(&b'\n') {
            // 1行にも上限を置く(ずれた持ち手で、際限なく溜めないように)
            let room = (proto::MAX_FRAME as u64 * 16).saturating_sub(self.line.len() as u64);
            anyhow::ensure!(room > 0, "持ち手の一覧の1行が長すぎる");
            if (&mut self.stream).take(room).read_until(b'\n', &mut self.line).await? == 0 {
                return Ok(None);
            }
        }
        let line = std::mem::take(&mut self.line);
        Ok(Some(serde_json::from_slice(&line).context("持ち手の一覧が読めない")?))
    }
}

/// 一覧を見張り始める。前の版の持ち手(見張りを知らない)は断る
pub async fn watch(path: &Path) -> Result<Watcher> {
    let (_, stream) = request(path, Op::Watch).await?;
    Ok(Watcher { stream, line: Vec::new() })
}

/// 持ち手が動いていなければ、別のセッション(setsid)で立てる。呼び手やアプリが終わっても持ち手は残る
pub async fn ensure_server(path: &Path) -> Result<()> {
    ensure_server_with(path, &std::env::current_exe()?).await
}

/// 持ち手の実行ファイルを指して立てる(garenne-pty 以外のプログラムが、持ち手を立てるときに使う)
pub async fn ensure_server_with(path: &Path, exe: &Path) -> Result<()> {
    if UnixStream::connect(path).await.is_ok() {
        return Ok(());
    }
    crate::refuse_in_step(path)?;
    let exe = exe.to_path_buf();
    // 名前に .log を足す(ソケットの名前が .log で終わっても、同じ場所にならないように)
    let log_path = {
        let mut p = path.as_os_str().to_owned();
        p.push(".log");
        std::path::PathBuf::from(p)
    };
    if let Some(dir) = path.parent() {
        crate::create_private_dir(dir)?;
    }
    // シンボリックリンクはたどらず、自分の持ち物のふつうのファイルだけに書く(共有のフォルダに置かれても、
    // ほかのファイルに追記しないように)
    let log = {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            // FIFO などで止まらないよう O_NONBLOCK で開き、ふつうのファイルかを確かめてから使う
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&log_path)
            .with_context(|| format!("記録のファイルを開けない: {}", log_path.display()))?;
        let m = f.metadata()?;
        if !m.is_file() || m.uid() != unsafe { libc::getuid() } {
            bail!("記録のファイルが自分のふつうのファイルでない: {}", log_path.display());
        }
        f
    };
    let mut cmd = std::process::Command::new(exe);
    // 持ち手は長く生きるので、呼んだ人の作業フォルダを使い続けない(worktree を消せなくならないように)
    cmd.current_dir("/");
    cmd.arg("serve").env("GARENNE_PTY_SOCK", path).stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn().context("持ち手を立てられない")?;
    // 持ち手が先に終わったら(別の持ち手が立っていたなど)、ゾンビにしないよう待つ
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let ended = ended.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            ended.store(true, std::sync::atomic::Ordering::Relaxed);
        });
    }
    // Mac が混んでいると、立ち上がるだけで何秒もかかるので、30 秒まで待つ。もう終わっていれば、長くは待たない
    for i in 0..300 {
        if UnixStream::connect(path).await.is_ok() {
            return Ok(());
        }
        if i >= 50 && ended.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    bail!("持ち手が立ち上がらない(記録: {})", log_path.display())
}

/// 手元の端末の大きさ。端末でなければ 80x24
pub fn terminal_size() -> (u16, u16) {
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0;
    if ok && ws.ws_col > 0 && ws.ws_row > 0 { (ws.ws_col, ws.ws_row) } else { (80, 24) }
}

/// 端末を raw にし、落とすときに戻す
struct RawMode(Option<libc::termios>);

impl RawMode {
    fn enable() -> Self {
        unsafe {
            if libc::isatty(libc::STDIN_FILENO) == 0 {
                return Self(None);
            }
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut t) != 0 {
                return Self(None);
            }
            let saved = t;
            libc::cfmakeraw(&mut t);
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t);
            Self(Some(saved))
        }
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        if let Some(t) = self.0 {
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t);
            }
        }
    }
}

/// つないでから、描き直させるまでの間と、1行縮めておく長さ(短いと、忙しい TUI が縮んだことに気付かないまま元の大きさを読む)
const REDRAW_AFTER: Duration = Duration::from_millis(300);
const REDRAW_HOLD: Duration = Duration::from_millis(250);

/// 手元の端末を、持ち手のセッションにつなぐ。セッションが終わるか、持ち手が切ったら戻る。
/// セッションが終わっていれば、その終了コードを返す。SIGTERM・SIGHUP で止められたら 128+シグナル(セッションは生きている)
pub async fn attach(path: &Path, id: &str) -> Result<Option<u32>> {
    let (cols, rows) = terminal_size();
    let (res, stream) = request(path, Op::Attach { id: id.to_string(), cols, rows, follow: false }).await?;
    // 答えの行のあとを BufReader が読みすぎていることがあるので、BufReader のまま読む
    let (rd, wr) = tokio::io::split(stream);
    let mut stdout = tokio::io::stdout();
    let wr = Arc::new(Mutex::new(wr));
    // シグナルの受け取りを、raw にする前に用意する(あいだに届くと、端末を戻さずに死ぬので)
    let mut term = signal(SignalKind::terminate())?;
    let mut hup = signal(SignalKind::hangup())?;
    let tty = unsafe { libc::isatty(libc::STDIN_FILENO) } == 1;
    let _raw = RawMode::enable();

    // 入力:手元の stdin を枠にして送る
    {
        let wr = wr.clone();
        tokio::spawn(async move {
            let mut stdin = tokio::io::stdin();
            let mut buf = [0u8; 4096];
            while let Ok(n) = stdin.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let frame = proto::encode_frame(proto::FRAME_INPUT, &buf[..n]);
                if wr.lock().await.write_all(&frame).await.is_err() {
                    break;
                }
            }
        });
    }
    // 大きさ:SIGWINCH で送り直す
    {
        let wr = wr.clone();
        tokio::spawn(async move {
            let Ok(mut winch) = signal(SignalKind::window_change()) else { return };
            let send = |c: u16, r: u16| {
                let wr = wr.clone();
                async move {
                    let frame = proto::encode_frame(proto::FRAME_RESIZE, &proto::resize_payload(c, r));
                    wr.lock().await.write_all(&frame).await
                }
            };
            // 受け取りを始める前に大きさが変わっていたかもしれないので、まず今の大きさを送る
            let (c, r) = terminal_size();
            if send(c, r).await.is_err() {
                return;
            }
            // 持ち手が端末の状態を戻したら、描き直させない(そのままで元の画面になっている)。戻せなかったときは、
            // 前と同じ大きさでつなぎ直すと、SIGWINCH だけでは描き直さない TUI がある(Claude Code)。流し直しだけでは画面が
            // 崩れるので、高さを一瞬だけ1行縮めて戻し、全体を描き直させる。立てたばかりの端末は大きさが落ち着いていないので、
            // 少し待ってからにする。あいだに本当に大きさが変わったら、待たずに届ける
            let steps: &[(Duration, u16)] =
                if tty && !res.restored { &[(REDRAW_AFTER, 1), (REDRAW_HOLD, 0)] } else { &[] };
            for &(wait, less) in steps {
                let until = tokio::time::Instant::now() + wait;
                loop {
                    let (less, last) = tokio::select! {
                        _ = tokio::time::sleep_until(until) => (less, true),
                        w = winch.recv() => if w.is_some() { (0, false) } else { return },
                    };
                    let (c, r) = terminal_size();
                    if send(c, r.saturating_sub(less).max(1)).await.is_err() {
                        return;
                    }
                    if last {
                        break;
                    }
                }
            }
            while winch.recv().await.is_some() {
                let (c, r) = terminal_size();
                if send(c, r).await.is_err() {
                    break;
                }
            }
        });
    }
    // 出力:持ち手から来た出力の枠を stdout へ。終了コードの枠が来たら、それを返す。
    // SIGTERM・SIGHUP で止められたら、端末を戻してから終える
    let mut rd = rd;
    loop {
        let frame = tokio::select! {
            r = read_frame(&mut rd) => r?,
            _ = term.recv() => return Ok(Some(128 + 15)),
            _ = hup.recv() => return Ok(Some(128 + 1)),
        };
        // 終了コードの枠の前に切れたら、持ち手を失った(正常の終わりと見分けられるように、失敗にする)
        let Some((kind, payload)) = frame else {
            bail!("持ち手が切った(セッションの終わりは届いていない)")
        };
        match kind {
            proto::OUT_DATA => {
                // stdout が詰まっていても、止められたら抜ける
                let write = async {
                    stdout.write_all(&payload).await?;
                    stdout.flush().await
                };
                tokio::select! {
                    r = write => r?,
                    _ = term.recv() => return Ok(Some(128 + 15)),
                    _ = hup.recv() => return Ok(Some(128 + 1)),
                }
            }
            proto::OUT_EXIT if payload.len() == 4 => {
                return Ok(Some(u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]])));
            }
            _ => {}
        }
    }
}

/// 枠を1つ読む。持ち手が切っていれば None
pub async fn read_frame<R: tokio::io::AsyncRead + Unpin>(rd: &mut R) -> Result<Option<(u8, Vec<u8>)>> {
    let kind = match rd.read_u8().await {
        Ok(k) => k,
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let len = rd.read_u32().await?;
    if len > proto::MAX_FRAME {
        bail!("持ち手から大きすぎる枠が来た({len} バイト)");
    }
    let mut payload = vec![0u8; len as usize];
    rd.read_exact(&mut payload).await?;
    Ok(Some((kind, payload)))
}

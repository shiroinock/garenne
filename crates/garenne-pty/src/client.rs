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

/// PTY ホストのソケットにつなげない(PTY ホストがいない)。つないだあとのエラーには付けない
#[derive(Debug)]
struct Unreachable(std::path::PathBuf);

impl std::fmt::Display for Unreachable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "持ち手につなげない: {}", self.0.display())
    }
}

/// [`request`] のエラーが、PTY ホストのソケットにつなげなかったものか
pub fn unreachable(e: &anyhow::Error) -> bool {
    e.downcast_ref::<Unreachable>().is_some()
}

/// 頼みごとを送り、答えの行まで読んだソケットを返す
pub async fn request(path: &Path, op: Op) -> Result<(Response, BufReader<UnixStream>)> {
    let stream = UnixStream::connect(path).await.with_context(|| Unreachable(path.into()))?;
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
///
/// ほかの画面(スマホなど)が大きさを決めているあいだは、その大きさ向けの出力を崩して出さず、そう断って待つ。キーを打つか、
/// ほかの画面が離れたら、つなぎ直して、手元の大きさで出し直す
pub async fn attach(path: &Path, id: &str) -> Result<Option<u32>> {
    // シグナルの受け取りを、raw にする前に用意する(あいだに届くと、端末を戻さずに死ぬので)
    let mut term = signal(SignalKind::terminate())?;
    let mut hup = signal(SignalKind::hangup())?;
    let mut winch = signal(SignalKind::window_change())?;
    let work = async {
        // つなげると分かってから raw にする(断られたわけが、崩れて出ないように)
        let mut link = connect(path, id).await?;
        let _raw = RawMode::enable();
        // 入力は、つなぎ直しをまたいで読む
        let (tx, mut typed) = tokio::sync::mpsc::channel::<Vec<u8>>(16);
        tokio::spawn(async move {
            let mut stdin = tokio::io::stdin();
            let mut buf = [0u8; 4096];
            while let Ok(n) = stdin.read(&mut buf).await {
                if n == 0 || tx.send(buf[..n].to_vec()).await.is_err() {
                    break;
                }
            }
        });
        loop {
            let ended = match carry(&mut link, &mut typed, &mut winch).await? {
                End::Exit(code) => return Ok(Some(code)),
                End::Back => None,
                End::Unseen(code) => Some(code),
            };
            // 戻るまでに打ったもの(長い貼り付けの続きなど)は、見えていないところへのものなので、捨てる
            quiet(&mut typed).await;
            // 前のつなぎは、つなぎ直してから切る(先に切ると、大きさを決める番が、待っている別の画面に移る)
            let next = tokio::select! {
                r = connect(path, id) => r,
                never = discard(&mut typed) => match never {},
            };
            link = match (next, ended) {
                (Ok(l), _) => l,
                (Err(_), Some(code)) => return Ok(Some(code)),
                (Err(e), None) => return Err(e),
            };
            // 断りの文を消し、まっさらなところに、戻した画面を出す
            show(RESET).await?;
            while typed.try_recv().is_ok() {}
        }
    };
    // つなぐのを待っているあいだも、止められるように
    tokio::select! {
        r = work => r,
        _ = term.recv() => Ok(Some(128 + 15)),
        _ = hup.recv() => Ok(Some(128 + 1)),
    }
}

/// 続けて届く入力が途切れるまで、捨てる(押し続けているキーで、いつまでも待たないように、2 秒まで)
async fn quiet(typed: &mut tokio::sync::mpsc::Receiver<Vec<u8>>) {
    let gap = Duration::from_millis(100);
    let all = async { while let Ok(Some(_)) = tokio::time::timeout(gap, typed.recv()).await {} };
    let _ = tokio::time::timeout(Duration::from_secs(2), all).await;
}

async fn discard(typed: &mut tokio::sync::mpsc::Receiver<Vec<u8>>) -> std::convert::Infallible {
    while typed.recv().await.is_some() {}
    std::future::pending().await
}

/// 流し直しが途切れてから、これだけ待っても持ち主になった知らせが来なければ、もう来ない
const SETTLE: Duration = Duration::from_secs(3);

/// 断りを出してから、前から届きかけていた入力が出そろうまで
const IN_FLIGHT: Duration = Duration::from_millis(500);

/// 端末を、立てたばかりの様子に戻す
const RESET: &[u8] = b"\x1bc";

enum End {
    Exit(u32),
    /// 手元の大きさで、つなぎ直す
    Back,
    /// 断りを出しているあいだに終わった。最後の出力を見せるために、もう一度つなぐ
    Unseen(u32),
}

struct Link {
    res: Response,
    size: (u16, u16),
    /// 大きさの知らせを頼んだか
    follow: bool,
    stream: BufReader<UnixStream>,
}

async fn connect(path: &Path, id: &str) -> Result<Link> {
    let (cols, rows) = terminal_size();
    // 出力を端末でないところ(ファイルなど)へ流すときは、断りに替えずに全部出すので、頼まない
    let follow = [libc::STDIN_FILENO, libc::STDOUT_FILENO].iter().all(|fd| unsafe { libc::isatty(*fd) } == 1);
    let (res, stream) = request(path, Op::Attach { id: id.to_string(), cols, rows, follow }).await?;
    Ok(Link { res, size: (cols, rows), follow, stream })
}

async fn show(b: &[u8]) -> Result<()> {
    let mut out = tokio::io::stdout();
    out.write_all(b).await?;
    Ok(out.flush().await?)
}

/// 1回つないだあいだの、入力・大きさ・出力を運ぶ
async fn carry(
    link: &mut Link,
    typed: &mut tokio::sync::mpsc::Receiver<Vec<u8>>,
    winch: &mut tokio::signal::unix::Signal,
) -> Result<End> {
    let Link { res, size, follow, stream } = link;
    let tty = unsafe { libc::isatty(libc::STDIN_FILENO) } == 1;
    // 答えの行のあとを BufReader が読みすぎていることがあるので、BufReader のまま読む
    let (mut rd, wr) = tokio::io::split(stream);
    let wr = Mutex::new(wr);
    let write = |kind: u8, body: Vec<u8>| {
        let wr = &wr;
        async move { wr.lock().await.write_all(&proto::encode_frame(kind, &body)).await }
    };
    // ほかの画面が大きさを決めているか
    let away = std::cell::Cell::new(false);
    let since = std::cell::Cell::new(tokio::time::Instant::now());
    // つなぐと持ち主になるが、その知らせの前に、流し直す出力の頃の(ほかの画面のものだった)大きさの知らせが届く。それは、いま
    // ほかの画面が使っているのではない
    let (owned, last) = (std::cell::Cell::new(false), std::cell::Cell::new(None));
    let step_aside = async |(c, r): (u16, u16)| {
        since.set(tokio::time::Instant::now());
        away.set(true);
        show(&[RESET, elsewhere(c, r).as_bytes()].concat()).await
    };

    // 断りを出しているあいだに届いた入力。人が打ったものなら、戻る合図にする(端末が自分で返す応答では戻らない)
    let half = std::cell::RefCell::new((tokio::time::Instant::now(), Vec::new()));
    let back = |b: Vec<u8>| {
        // 替わる前から届きかけていたもの(貼り付けの続き、マウスの動き、応答の後半)は、断りを見て打ったものではない
        if since.get().elapsed() < IN_FLIGHT {
            return false;
        }
        let (from, half) = &mut *half.borrow_mut();
        // 応答の続きはすぐ届く。来なければ、応答の頭と同じ形のキー(Alt+_ など)だったので、続きを待ち続けない
        if from.elapsed() > Duration::from_millis(300) {
            half.clear();
        }
        if half.is_empty() {
            *from = tokio::time::Instant::now();
        }
        half.extend(b);
        let n = replies(half);
        n.map(|n| half.drain(..n)).is_none()
    };
    let input = async {
        while let Some(b) = typed.recv().await {
            // 見えていないところに打たせない
            if away.get() {
                if back(b) {
                    return End::Back;
                }
                continue;
            }
            let send = write(proto::FRAME_INPUT, b);
            tokio::pin!(send);
            // 中のプログラムが読まずに詰まっていても、断りからは戻れるように、入力を見続ける
            let sent = loop {
                tokio::select! {
                    r = &mut send => break r,
                    Some(b) = typed.recv(), if away.get() => if back(b) { return End::Back },
                    _ = tokio::time::sleep(Duration::from_millis(100)) => {}
                }
            };
            if sent.is_err() {
                break;
            }
        }
        // 書けなくなったわけは、出力のほうで分かる
        std::future::pending().await
    };
    // 大きさ:SIGWINCH で送り直す
    let sizes = async {
        let mut last = *size;
        // 持ち主を言える持ち手では、大きさを変えても持ち主にならないので、手元の窓を人が変えたら、そう言う
        let follows = *follow && res.size.is_some();
        let mut send = async |less: u16| {
            let (c, r) = terminal_size();
            write(proto::FRAME_RESIZE, proto::resize_payload(c, r.saturating_sub(less).max(1)).to_vec()).await?;
            if follows && std::mem::replace(&mut last, (c, r)) != (c, r) && !away.get() {
                write(proto::FRAME_OWN, Vec::new()).await?;
            }
            std::io::Result::Ok(())
        };
        // 受け取りを始める前に大きさが変わっていたかもしれないので、まず今の大きさを送る
        let mut ok = send(0).await.is_ok();
        // 持ち手が端末の状態を戻したら、描き直させない(そのままで元の画面になっている)。戻せなかったときは、
        // 前と同じ大きさでつなぎ直すと、SIGWINCH だけでは描き直さない TUI がある(Claude Code)。流し直しだけでは画面が
        // 崩れるので、高さを一瞬だけ1行縮めて戻し、全体を描き直させる。立てたばかりの端末は大きさが落ち着いていないので、
        // 少し待ってからにする。あいだに本当に大きさが変わったら、待たずに届ける
        let steps: &[(Duration, u16)] = if tty && !res.restored { &[(REDRAW_AFTER, 1), (REDRAW_HOLD, 0)] } else { &[] };
        for &(wait, less) in steps {
            let until = tokio::time::Instant::now() + wait;
            loop {
                let (less, last) = tokio::select! {
                    _ = tokio::time::sleep_until(until) => (less, true),
                    _ = winch.recv() => (0, false),
                };
                ok = ok && send(less).await.is_ok();
                if last {
                    break;
                }
            }
        }
        while ok && winch.recv().await.is_some() {
            ok = send(0).await.is_ok();
        }
        std::future::pending().await
    };
    // 出力:持ち手から来た出力の枠を stdout へ。終了コードの枠が来たら、それを返す
    let heard = std::cell::Cell::new(tokio::time::Instant::now());
    // 出している途中か(遅い端末に出しているあいだは、届いているものを読めていない)
    let showing = std::cell::Cell::new(false);
    let output = async {
        loop {
            showing.set(false);
            heard.set(tokio::time::Instant::now());
            // 終了コードの枠の前に切れたら、持ち手を失った(正常の終わりと見分けられるように、失敗にする)
            let Some((kind, b)) = read_frame(&mut rd).await? else {
                bail!("持ち手が切った(セッションの終わりは届いていない)")
            };
            showing.set(true);
            match kind {
                proto::OUT_DATA if !away.get() => show(&b).await?,
                proto::OUT_SIZE if b.len() == 5 => {
                    let at = (u16::from_be_bytes([b[0], b[1]]), u16::from_be_bytes([b[2], b[3]]));
                    last.set(Some((b[4] == 1, at)));
                    match (b[4] == 1, away.get()) {
                        // ほかの画面が離れた
                        (true, true) => return Ok(End::Back),
                        (true, false) => owned.set(true),
                        (false, _) if owned.get() => step_aside(at).await?,
                        _ => {}
                    }
                }
                proto::OUT_EXIT if b.len() == 4 => {
                    let code = u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
                    return Ok(if away.get() { End::Unseen(code) } else { End::Exit(code) });
                }
                _ => {}
            }
        }
    };
    // 前の版の持ち手では、つないだすぐあとにほかの画面が触ると、持ち主になった知らせが飛ばされる。流し直しが途切れても
    // 来なければ、譲る
    let settle = async {
        while showing.get() || heard.get().elapsed() < SETTLE {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if let (false, Some((false, at))) = (owned.replace(true), last.get()) {
            step_aside(at).await?;
        }
        std::future::pending().await
    };
    tokio::select! {
        r = output => r,
        e = settle => e,
        e = input => Ok(e),
        e = sizes => Ok(e),
    }
}

fn elsewhere(cols: u16, rows: u16) -> String {
    format!("ほかの画面({cols}×{rows})で使っている。\r\nキーを打つと、ここに戻る(そのキーは、中には届かない)。\r\n")
}

/// 端末が自分で返す応答(問い合わせへの返事と、フォーカスの知らせ)だけなら、その長さ(終わりがまだ届いていない応答は、数えずに
/// 残す)。人が打ったものがあれば無し
fn replies(b: &[u8]) -> Option<usize> {
    let mut at = 0;
    while at < b.len() {
        at += match &b[at..] {
            [0x1b, b'[', b'I' | b'O', ..] => 3,
            // CSI … R(カーソルの位置)・c(端末の種類)・n(様子)・y(モード)・t(窓の大きさ)・? … u(キーの送り方)
            [0x1b, b'[', rest @ ..] => match rest.iter().position(|c| (0x40..=0x7e).contains(c)) {
                Some(i) if matches!(rest[i], b'R' | b'c' | b'n' | b'y' | b't') => i + 3,
                Some(i) if rest[i] == b'u' && rest[0] == b'?' => i + 3,
                Some(_) => return None,
                None => break,
            },
            // OSC・DCS・APC は、ST か BEL まで
            [0x1b, b']' | b'P' | b'_', rest @ ..] => match rest.iter().position(|c| matches!(c, 0x07 | 0x1b)) {
                Some(i) if rest[i] == 0x07 => i + 3,
                Some(i) if rest.get(i + 1) == Some(&b'\\') => i + 4,
                Some(i) if i + 1 < rest.len() => return None,
                _ => break,
            },
            _ => return None,
        };
    }
    Some(at)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_terminal_answers_is_not_a_touch() {
        let all = [
            "\x1b[12;40R",
            "\x1b[?62;22c",
            "\x1b]11;rgb:1/2/3\x07",
            "\x1bP>|ghostty\x1b\\\x1b[I",
            "\x1b[?2026;2$y",
            "\x1b[?0u",
        ];
        for b in all {
            assert_eq!(replies(b.as_bytes()), Some(b.len()), "{b:?}");
        }
        // 途中までのものは、続きを待つ
        for (b, n) in [("\x1b[1;", 0), ("\x1b[1;1R\x1b]11;r", 6), ("\x1bPx\x1b", 0)] {
            assert_eq!(replies(b.as_bytes()), Some(n), "{b:?}");
        }
        for b in ["a", "\r", "\x1b", "\x1b[A", "\x1bOP", "\x1b[97;5u", "\x1b[12;40Ra", "あ", "\x1b[1;a"] {
            assert_eq!(replies(b.as_bytes()), None, "{b:?}");
        }
    }

    /// つなげないものと、つないだあとに切られたものを、分ける。ほかの説明を足しても、変わらない
    #[test]
    fn only_a_host_that_cannot_be_reached_is_unreachable() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            // ソケットの場所には長さの上限があるので、長くなりうる TMPDIR を使わない
            let sock = Path::new("/tmp").join(format!("gpty-un-{}", std::process::id()));
            let _ = std::fs::remove_file(&sock);
            let listener = tokio::net::UnixListener::bind(&sock).unwrap();
            let cut = async { drop(listener.accept().await.unwrap()) };
            let (asked, ()) = tokio::join!(request(&sock, Op::List), cut);
            assert!(!unreachable(&asked.err().unwrap()));
            // ソケットのファイルだけが残った
            drop(listener);
            let gone = request(&sock, Op::List).await.err().unwrap();
            assert!(gone.to_string().starts_with("持ち手につなげない"), "{gone}");
            assert!(unreachable(&gone) && unreachable(&gone.context("止められない")));
            std::fs::remove_file(&sock).unwrap();
        });
    }
}

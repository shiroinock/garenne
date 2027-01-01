//! 持ち手:PTY を持ち続け、呼び手からの頼みごとに答える。

use crate::proto::{self, Op, Request, Response, SessionInfo};
use crate::screen;
use crate::viewers::Viewers;
use anyhow::{Context, Result, bail};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;

/// 端末の状態を戻せないときに流し直す、最近の出力の量
pub(crate) const REPLAY_BYTES: usize = 1 << 20;
use proto::MAX_FRAME;
/// 呼び手に一度に送る量
pub(crate) const CHUNK: usize = 64 << 10;

/// 出力。位置(始めからのバイト数)で持ち、呼び手ごとにどこまで送ったかを位置で追う。
/// 遅れた呼び手も、最近の出力の範囲にいるうちは抜けなく追いつく
pub(crate) struct Output {
    pub recent: VecDeque<u8>,
    /// recent の頭の位置
    pub start: u64,
    /// 子が終わり、PTY の出力も読み終えた(または待ちきった)ときの出力の終わりの位置。
    /// 呼び手にはここまで送ったら終了コードを送る(孫が出し続けても、終了コードが届かなくならないように)
    pub closed_at: Option<u64>,
    /// garenne-vt に流すものの帳面
    pub feed: screen::Feed,
}

impl Output {
    pub fn end(&self) -> u64 {
        self.start + self.recent.len() as u64
    }
    /// 位置で指した範囲の出力(最近の出力に入っている範囲だけ)
    pub fn range(&self, from: u64, to: u64) -> Vec<u8> {
        self.recent.range((from - self.start) as usize..(to - self.start) as usize).copied().collect()
    }
}

pub(crate) struct Session {
    pub id: String,
    /// ID の数字(並べるときと、引くときに使う)
    num: u64,
    cmd: Vec<String>,
    pid: Option<u32>,
    /// 子が終わったら外す(PTY を閉じる)
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    /// PTY への書き込みは専用のスレッドがする(子が読まないと書き込みが止まるので、持ち手のほかの仕事を止めない)。
    /// 待ち行列には上限があり、満ちたら呼び手からの受け取りを待たせる。子が終わったら外す(スレッドも終わる)
    input: Mutex<Option<tokio::sync::mpsc::Sender<Vec<u8>>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    pub out: Mutex<Output>,
    /// out が変わったことを、garenne-vt に流すスレッドと、それを待つ読み取りに知らせる
    pub wake: Condvar,
    /// 端末の状態を覚える子(garenne-vt)。固まったときに止めるために持つ
    pub vt: Mutex<Option<std::process::Child>>,
    /// つなぎ直しの記録のファイル
    pub records: std::path::PathBuf,
    /// 出力が増えたか閉じたら、値を変えて呼び手を起こす
    changed: watch::Sender<()>,
    /// 子の終了コード。子の回収と記録は、この鍵の中で一度にする(SIGKILL を送る側も同じ鍵の中で、
    /// まだ回収していないことを確かめてから送る。回収済みの PID は使い回されうるので)
    exit: Mutex<Option<u32>>,
    /// 終わった順に片付けるための、終わった時刻
    ended: std::sync::OnceLock<std::time::Instant>,
    attached: Mutex<usize>,
    /// つないでいる画面と、大きさを決める持ち主。大きさを当てるのも、この鍵の中でする(替わる順と、当たる順をそろえるため)
    viewers: Mutex<Viewers>,
    /// エージェントの状態を送るときの印(hook はこれを添えて Status を頼む)。シェルのペインでは、あとから付け外しする
    token: Mutex<Option<String>>,
    /// 最新の状態。子の終わりの記録と同じく exit の鍵の中で変える(終わったあとに来た状態で変えない)
    status: Mutex<Option<proto::AgentStatus>>,
    /// 一覧が変わったことを見張りに知らせる(子の見張りのスレッドから、状態の鍵を取らずに知らせるため、セッションも持つ)
    listing: Listing,
    /// 持ち手が止めた(kill)。止められて終わったものを、失敗と分けるため
    stopping: std::sync::atomic::AtomicBool,
}

impl Session {
    fn info(&self) -> SessionInfo {
        SessionInfo {
            id: self.id.clone(),
            cmd: self.cmd.clone(),
            pid: self.pid,
            exit: *self.exit.lock().unwrap(),
            attached: *self.attached.lock().unwrap(),
            status: self.status.lock().unwrap().clone(),
        }
    }
    fn alive(&self) -> bool {
        self.exit.lock().unwrap().is_none()
    }
}

#[derive(Default)]
struct State {
    /// ID の数字で引く(文字列だと s10 が s2 より前に並ぶので)
    sessions: BTreeMap<u64, Arc<Session>>,
    /// 持ち手を立てた時刻(ミリ秒)と乱数を合わせた 36 進。ID の頭に付け、持ち手を立て直しても ID が使い回されないようにする
    epoch: String,
    next: u64,
    /// 持ち手のソケット(状態を送る先として、印のあるセッションに渡す)
    sock: std::path::PathBuf,
    /// 端末の状態を覚えるプログラム(garenne-vt)。無ければ、最近の出力の流し直しだけにする
    vt: Option<std::path::PathBuf>,
    /// 立てている途中のセッションの印(子は立ったが、まだ sessions に載せていない)
    starting: std::collections::HashSet<String>,
    /// 立てている途中のセッションの ID(子は立ったが、まだ sessions に載せていない)
    unlisted: std::collections::HashSet<String>,
    listing: Listing,
}

type Shared = Arc<Mutex<State>>;

/// 一覧が変わったことを知らせる口。値は変わった回数。どの鍵の中からでも呼べる(watch の中の鍵しか取らない)
#[derive(Clone)]
struct Listing(Arc<watch::Sender<u64>>);

impl Default for Listing {
    fn default() -> Self {
        Self(Arc::new(watch::channel(0).0))
    }
}

impl Listing {
    fn changed(&self) {
        self.0.send_modify(|g| *g += 1);
    }
}

/// 続けて変わったものを、この間だけ待ってまとめて流す
const WATCH_SETTLE: Duration = Duration::from_millis(20);

/// 持ち手を動かす。同じソケットで別の持ち手が動いていれば断る
pub async fn serve(path: &Path) -> Result<()> {
    let vt = screen::find();
    if vt.is_none() {
        eprintln!("garenne-pty: garenne-vt を使わない(つなぎ直しでは、最近の出力だけを流し直す)");
    }
    serve_with(path, vt).await
}

/// 端末の状態を覚えるプログラム(garenne-vt)を指して、持ち手を動かす
pub async fn serve_with(path: &Path, vt: Option<std::path::PathBuf>) -> Result<()> {
    let dir = path.parent().context("ソケットの場所にフォルダが無い")?;
    crate::create_private_dir(dir).with_context(|| format!("{} を作れない", dir.display()))?;
    // 持ち手は1つだけ。確かめ・消す・待つのあいだに別の持ち手が割り込まないよう、鍵を取ってからする
    let lock_path = {
        let mut p = path.as_os_str().to_owned();
        p.push(".lock");
        std::path::PathBuf::from(p)
    };
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&lock_path)
        .with_context(|| format!("{} を開けない", lock_path.display()))?;
    {
        use std::os::unix::fs::MetadataExt;
        let m = lock.metadata()?;
        if !m.is_file() || m.uid() != unsafe { libc::getuid() } {
            bail!("鍵のファイルが自分のふつうのファイルでない: {}", lock_path.display());
        }
    }
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        bail!("持ち手はもう動いている(鍵 {})", lock_path.display());
    }
    match std::fs::symlink_metadata(path) {
        // 誰かが待っているソケットは消さない(ほかのサービスのソケットを指したときなど)。古いソケットだけ消す
        Ok(m) if m.file_type().is_socket() => {
            // 誰も待っていない(ECONNREFUSED)と分かったときだけ、古いソケットとして消す
            match UnixStream::connect(path).await {
                Err(e) if e.raw_os_error() == Some(libc::ECONNREFUSED) => std::fs::remove_file(path)?,
                Ok(_) => bail!("ソケットの場所で、ほかのものが待っている: {}", path.display()),
                Err(e) => bail!("ソケットの場所にあるものが古いか分からない({e}): {}", path.display()),
            }
        }
        Ok(_) => bail!("ソケットの場所にソケットでないものがある: {}", path.display()),
        Err(_) => {}
    }
    // 待ち始めから 0600 にする(bind のあとで絞ると、そのあいだに誰でもつなげる)
    let old_umask = unsafe { libc::umask(0o077) };
    let bound = UnixListener::bind(path);
    unsafe { libc::umask(old_umask) };
    let listener = bound.with_context(|| format!("{} で待てない", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    eprintln!("garenne-pty: {} で待つ(口の版 {})", path.display(), proto::VERSION);

    let epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    // 時刻に乱数を足す(同じミリ秒に立った別の持ち手や、時計が戻ったときにも重ならないように)
    let mut noise = [0u8; 8];
    std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut noise))?;
    let noise = u64::from_ne_bytes(noise) as u128 % 36u128.pow(6);
    let state: Shared = Arc::new(Mutex::new(State {
        epoch: base36(epoch * 36u128.pow(6) + noise),
        sock: path.to_path_buf(),
        vt,
        ..State::default()
    }));
    loop {
        // accept の失敗(ファイル記述子が尽きたなど)で持ち手ごと終わると、全部のセッションが死ぬ。待ってやり直す
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => {
                eprintln!("garenne-pty: accept に失敗した: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(e) = handle(stream, state).await {
                eprintln!("garenne-pty: {e:#}");
            }
        });
    }
    // lock は持ち手が終わるまで持ち続ける(ここには来ない)
}

async fn handle(stream: UnixStream, state: Shared) -> Result<()> {
    // 同じユーザーの呼び手だけを受ける(ソケットの権限に加えて、相手を確かめる)
    let me = unsafe { libc::getuid() };
    match stream.peer_cred() {
        Ok(cred) if cred.uid() == me => {}
        _ => return Ok(()),
    }
    let (rd, mut wr) = stream.into_split();
    let mut rd = BufReader::new(rd);
    let mut line = String::new();
    // 頼みごとの1行にも上限を置く(改行を送らない呼び手で、持ち手が際限なく溜めないように)
    if (&mut rd).take(MAX_FRAME as u64).read_line(&mut line).await? == 0 {
        return Ok(());
    }
    // 版を先に見る(版の違う呼び手の頼みごとは、中身の形が違って読めないことがあるので)
    let v = serde_json::from_str::<serde_json::Value>(&line).ok().and_then(|j| j.get("v")?.as_u64());
    if v != Some(proto::VERSION as u64) {
        let theirs = v.map(|v| v.to_string()).unwrap_or_else(|| "不明".into());
        return reply(&mut wr, Response::err(format!("口の版が合わない(持ち手 {}、呼び手 {theirs})", proto::VERSION)))
            .await;
    }
    let req: Request = match serde_json::from_str(&line) {
        Ok(r) => r,
        Err(e) => return reply(&mut wr, Response::err(format!("頼みごとが読めない: {e}"))).await,
    };
    match req.op {
        Op::Spawn { cmd, cwd, env, cols, rows, status_token } => {
            // 立ち上げは止まりうるので、作業スレッドの外でする
            let st = state.clone();
            let res = tokio::task::spawn_blocking(move || spawn(&st, cmd, cwd, env, cols, rows, status_token))
                .await?
                .map(|id| Response { id: Some(id), generation: Some(generation(&state)), ..Response::ok() })
                .unwrap_or_else(|e| Response::err(format!("{e:#}")));
            reply(&mut wr, res).await
        }
        Op::Status { token, status } => {
            let res = async {
                status.check()?;
                // 印から、動いているセッションを引く。立てている途中(子は立ったが、まだ一覧に載せていない)なら、
                // 載るまで少し待つ(立った直後に送られた状態を落とさないように)
                let mut tries = 0;
                let s = loop {
                    let (found, starting) = {
                        let st = state.lock().unwrap();
                        let found = st
                            .sessions
                            .values()
                            .find(|s| s.token.lock().unwrap().as_deref() == Some(token.as_str()))
                            .cloned();
                        (found, st.starting.contains(&token))
                    };
                    match found {
                        Some(s) => break s,
                        None if starting && tries < 100 => {
                            tries += 1;
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        None => bail!("この印のセッションは無い"),
                    }
                };
                if set_status(&s, &token, status)? {
                    s.listing.changed();
                }
                Ok(())
            }
            .await;
            reply(&mut wr, res.map(|_| Response::ok()).unwrap_or_else(|e| Response::err(format!("{e:#}")))).await
        }
        Op::SetToken { id, token, expect } => {
            let found = find_started(&state, &id).await;
            let res = (|| -> Result<()> {
                let s = found.with_context(|| format!("セッションが無い: {id}"))?;
                let st = state.lock().unwrap();
                if let Some(t) = &token {
                    if t.is_empty() || t.len() > 128 || !t.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        bail!("印に使えない");
                    }
                    let taken = st.starting.contains(t)
                        || st
                            .sessions
                            .values()
                            .any(|o| o.num != s.num && o.token.lock().unwrap().as_deref() == Some(t.as_str()));
                    if taken {
                        bail!("この印は、ほかのセッションが使っている");
                    }
                }
                // 終わりの記録と同じ鍵の中で変える(終わったセッションに印を付けない)
                let exit = s.exit.lock().unwrap();
                if *s.token.lock().unwrap() != expect {
                    bail!(if expect.is_none() {
                        "このセッションには、もう印がある(エージェントが動いている)"
                    } else {
                        "このセッションの印が変わっている"
                    });
                }
                if exit.is_some() && token.is_some() {
                    bail!("セッションはもう終わった");
                }
                if token.is_none() {
                    *s.status.lock().unwrap() = None;
                }
                *s.token.lock().unwrap() = token;
                s.listing.changed();
                Ok(())
            })();
            let res = res.map(|_| Response { generation: Some(generation(&state)), ..Response::ok() });
            reply(&mut wr, res.unwrap_or_else(|e| Response::err(format!("{e:#}")))).await
        }
        Op::List => {
            // 世代は一覧より先に読む(一覧のほうが新しいことはあっても、古いことはないように)
            let generation = Some(generation(&state));
            let sessions = state.lock().unwrap().sessions.values().map(|s| s.info()).collect();
            reply(&mut wr, Response { sessions: Some(sessions), generation, ..Response::ok() }).await
        }
        Op::Watch => watch_list(&state, rd, wr).await,
        Op::Kill { id } => {
            let res = match find(&state, &id) {
                Some(s) if s.alive() => {
                    kill(&s);
                    Response::ok()
                }
                // つないでいる呼び手がいるうちは外さない。確かめと外すのを状態の鍵の中でする
                // (attach も同じ鍵の中で数えるので、確かめたあとにつながれて外す、ということが起きない)
                Some(s) => {
                    let mut st = state.lock().unwrap();
                    if *s.attached.lock().unwrap() > 0 {
                        Response::err(format!("つないでいる呼び手がいるので外せない: {}", s.id))
                    } else {
                        st.sessions.remove(&s.num);
                        st.listing.changed();
                        Response::ok()
                    }
                }
                None => Response::err(format!("セッションが無い: {id}")),
            };
            let res = if res.ok { Response { generation: Some(generation(&state)), ..res } } else { res };
            reply(&mut wr, res).await
        }
        Op::Attach { id, cols, rows, follow } => {
            // 探すのと数えるのを状態の鍵の中でする(kill の確かめと外すのとが、あいだに入らないように)
            let found = {
                let st = state.lock().unwrap();
                find_locked(&st, &id).inspect(|s| {
                    *s.attached.lock().unwrap() += 1;
                    s.listing.changed();
                })
            };
            let Some(s) = found else {
                return reply(&mut wr, Response::err(format!("セッションが無い: {id}"))).await;
            };
            let res = attach(s, rd, wr, (cols, rows), follow).await;
            // 最後のつなぎが切れたら、終わったセッションを片付ける
            prune(&state);
            res
        }
    }
}

async fn reply(wr: &mut tokio::net::unix::OwnedWriteHalf, res: Response) -> Result<()> {
    let mut s = serde_json::to_string(&res)?;
    s.push('\n');
    wr.write_all(s.as_bytes()).await?;
    Ok(())
}

fn base36(mut n: u128) -> String {
    const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    loop {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

/// 今の一覧の世代
fn generation(state: &Shared) -> u64 {
    *state.lock().unwrap().listing.0.borrow()
}

/// ID で探す
fn find(state: &Shared, id: &str) -> Option<Arc<Session>> {
    find_locked(&state.lock().unwrap(), id)
}

/// `id` を、立てている途中の印に入れておく。無くなると外れる(載せたあとも、立てられなかったときも)
struct Unlisted(Shared, String);

impl Unlisted {
    fn new(state: &Shared, id: &str) -> Self {
        state.lock().unwrap().unlisted.insert(id.to_string());
        Unlisted(state.clone(), id.to_string())
    }
}

impl Drop for Unlisted {
    fn drop(&mut self) {
        self.0.lock().unwrap().unlisted.remove(&self.1);
    }
}

/// セッション `id`。立てている途中なら、載るまで待つ。子は、載せる前に動き始めて、自分のセッションのことを頼んでくることがある
/// (シェルのペインの `garenne wrap` の登録。載っていないと断ると、garenne につながずにエージェントが始まる)
async fn find_started(state: &Shared, id: &str) -> Option<Arc<Session>> {
    loop {
        {
            let st = state.lock().unwrap();
            let found = find_locked(&st, id);
            if found.is_some() || !st.unlisted.contains(id) {
                return found;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn find_locked(st: &State, id: &str) -> Option<Arc<Session>> {
    st.sessions.values().find(|s| s.id == id).cloned()
}

fn spawn(
    state: &Shared,
    cmd: Vec<String>,
    cwd: Option<String>,
    env: Option<BTreeMap<String, String>>,
    cols: u16,
    rows: u16,
    status_token: Option<String>,
) -> Result<String> {
    if cmd.is_empty() {
        bail!("コマンドが空");
    }
    if let Some(t) = &status_token
        && (t.is_empty() || t.len() > 64 || !t.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        bail!("状態の印に使えない: {t:?}");
    }
    start(state, &cmd, cwd, env, cols, rows, status_token)
}

/// 終了コード。シグナルで終わったら 128+シグナル(シェルと同じ)。portable-pty はシグナルを名前
/// (strsignal の文)で持つので、番号に引き直す
fn exit_code_of(status: portable_pty::ExitStatus) -> u32 {
    let Some(name) = status.signal() else { return status.exit_code() };
    // Linux のリアルタイムシグナル(32 以上)も引けるように、64 まで見る
    for sig in 1..65 {
        let p = unsafe { libc::strsignal(sig) };
        if !p.is_null() && unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy() == name {
            return 128 + sig as u32;
        }
    }
    128
}

/// 終わったセッション(つないでいる呼び手がいないもの)を、終わったのが新しい順にこの数だけ残す
const KEEP_EXITED: usize = 16;

fn prune(state: &Shared) {
    let mut st = state.lock().unwrap();
    let mut dead: Vec<_> = st.sessions.values().filter(|s| !s.alive() && *s.attached.lock().unwrap() == 0).collect();
    dead.sort_by_key(|s| s.ended.get().copied());
    let dead: Vec<u64> = dead.iter().map(|s| s.num).collect();
    let over = dead.len().saturating_sub(KEEP_EXITED);
    for num in dead.into_iter().take(over) {
        st.sessions.remove(&num);
    }
    if over > 0 {
        st.listing.changed();
    }
}

/// 子と、前に立っているプロセスの組に SIGHUP を送る。止まらなければ 3 秒後に SIGKILL を送る
fn kill(s: &Arc<Session>) {
    // 子がまだ回収されていないことを、回収と同じ鍵の中で確かめてから SIGHUP を送る(回収済みの番号は
    // 使い回されうるので)。前に立っている組の番号は、今の PTY から読む
    {
        let exit = s.exit.lock().unwrap();
        if exit.is_none() {
            // 止めたという印も、まだ動いているときだけ付ける
            s.stopping.store(true, std::sync::atomic::Ordering::SeqCst);
            let pgid = s.master.lock().unwrap().as_ref().and_then(|m| m.process_group_leader());
            if let Some(pgid) = pgid {
                unsafe {
                    libc::killpg(pgid, libc::SIGHUP);
                }
            }
            let _ = s.killer.lock().unwrap().kill();
        }
    }
    let s = s.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        // 子がまだ回収されていないときだけ、子と子の組(子はセッションの頭なので、組の番号は子の PID)に送る。
        // 回収と同じ鍵の中で確かめて送るので、使い回された番号には届かない。
        // 子が終わったあとに残った、SIGHUP を無視する孫までは止めない(README の限界)
        let exit = s.exit.lock().unwrap();
        if exit.is_none()
            && let Some(pid) = s.pid
        {
            unsafe {
                libc::killpg(pid as libc::pid_t, libc::SIGKILL);
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
        drop(exit);
    });
}

fn start(
    state: &Shared,
    cmd: &[String],
    cwd: Option<String>,
    env: Option<BTreeMap<String, String>>,
    cols: u16,
    rows: u16,
    status_token: Option<String>,
) -> Result<String> {
    prune(state);
    let (prog, args) = cmd.split_first().context("コマンドが空")?;
    let records = {
        let mut p = state.lock().unwrap().sock.as_os_str().to_owned();
        p.push(".restore.jsonl");
        std::path::PathBuf::from(p)
    };
    let size = PtySize { rows, cols, pixel_width: 0, pixel_height: 0 };
    let pair = crate::open::open(
        || native_pty_system().openpty(size),
        std::thread::sleep,
        |r| crate::open::record(&records, &r),
    )
    .context("PTY を開けない")?;
    // 相対のコマンドパス(scripts/agent など)は、作業フォルダから解決する
    // (portable-pty は ./ と ../ で始まるものしか作業フォルダから引かない)
    let prog_path = Path::new(prog);
    let prog = match &cwd {
        Some(dir) if prog_path.is_relative() && prog_path.components().count() > 1 => {
            Path::new(dir).join(prog_path).to_string_lossy().into_owned()
        }
        _ => prog.clone(),
    };
    let prog = prog.as_str();
    let mut builder = CommandBuilder::new(prog);
    builder.args(args);
    // 渡されなければ持ち手の作業フォルダ(portable-pty の既定の $HOME は、無いこともある)
    if let Some(dir) = &cwd
        && !Path::new(dir).is_dir()
    {
        // portable-pty は無いフォルダを捨てて $HOME で立てるので、先に断る
        bail!("作業フォルダが無い: {dir}");
    }
    match &cwd {
        Some(dir) => builder.cwd(dir),
        None => builder.cwd(std::env::current_dir().context("持ち手の作業フォルダが分からない")?),
    }
    if let Some(env) = &env {
        builder.env_clear();
        for (k, v) in env {
            builder.env(k, v);
        }
    }
    if builder.get_env("TERM").is_none() {
        builder.env("TERM", "xterm-256color");
    }
    // ID は「持ち手を立てた時刻-通し番号」。持ち手を立て直しても使い回されない(本体や画面が覚えておけるように)。
    // 子に自分のセッションの ID を渡すため、立てる前に決める(立てられなければ、その番号は飛ばす)
    let (num, id) = {
        let mut st = state.lock().unwrap();
        st.next += 1;
        (st.next, format!("{}-{}", st.epoch, st.next))
    };
    let _unlisted = Unlisted::new(state, &id);
    // 子には、自分のセッションの ID と持ち手のソケットを渡す(シェルのペインで立ったエージェントのラッパーが、
    // 本体に「このペインで立った」と届けるため)
    builder.env("GARENNE_PTY_SESSION", &id);
    // セッションの端末の名前も渡す(ラッパーが、自分の端末がこのセッションのものかを確かめる。tmux などで別の端末に
    // 移っても、印を受け継いだだけのものを、このセッションのエージェントとして届け出ないように)
    match pair.master.tty_name() {
        Some(t) => builder.env("GARENNE_PTY_TTY", t),
        None => builder.env_remove("GARENNE_PTY_TTY"),
    }
    builder.env("GARENNE_PTY_SOCK", &state.lock().unwrap().sock);
    // 状態を送るときの印(hook は持ち手のソケットに、印を添えて送る。PTY には書かない。TUI の出力と入り混じらないように)
    match &status_token {
        Some(t) => builder.env("GARENNE_STATUS_TOKEN", t),
        // 呼び手(外のセッション)の印を受け継がせない(入れ子のエージェントが、外のセッションの状態を書き換えないように)
        None => builder.env_remove("GARENNE_STATUS_TOKEN"),
    }
    // 子を立てる前に印を控える(立った直後に送られた状態を、一覧に載せるまで待たせるため)
    if let Some(t) = &status_token {
        state.lock().unwrap().starting.insert(t.clone());
    }
    let spawned = pair.slave.spawn_command(builder).with_context(|| format!("{prog} を起動できない"));
    if spawned.is_err()
        && let Some(t) = &status_token
    {
        state.lock().unwrap().starting.remove(t);
    }
    let mut child = spawned?;
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader()?;
    let mut writer = pair.master.take_writer()?;
    let killer = child.clone_killer();
    let (input, mut input_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(16);
    let (changed, _) = watch::channel(());

    let vt = state.lock().unwrap().vt.clone();
    let feed = screen::Feed::new(vt.is_some(), cols, rows);
    let session = Arc::new(Session {
        id: id.clone(),
        num,
        cmd: cmd.to_vec(),
        pid: child.process_id(),
        master: Mutex::new(Some(pair.master)),
        input: Mutex::new(Some(input)),
        killer: Mutex::new(killer),
        out: Mutex::new(Output { recent: VecDeque::new(), start: 0, closed_at: None, feed }),
        wake: Condvar::new(),
        vt: Mutex::new(None),
        records,
        changed,
        exit: Mutex::new(None),
        ended: Default::default(),
        attached: Mutex::new(0),
        viewers: Mutex::new(Viewers::new((cols, rows))),
        token: Mutex::new(status_token),
        status: Mutex::new(None),
        listing: state.lock().unwrap().listing.clone(),
        stopping: std::sync::atomic::AtomicBool::new(false),
    });
    {
        let mut st = state.lock().unwrap();
        st.sessions.insert(num, session.clone());
        if let Some(t) = session.token.lock().unwrap().as_ref() {
            st.starting.remove(t);
        }
        st.listing.changed();
    }

    // 書き込み:呼び手の入力を順に PTY に書く
    std::thread::spawn(move || {
        while let Some(bytes) = input_rx.blocking_recv() {
            if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                break;
            }
        }
    });

    // 端末の状態:出力を garenne-vt に流す
    if let Some(exe) = vt {
        let session = session.clone();
        std::thread::spawn(move || screen::feed(&session, &exe));
    }

    // 読み取り:PTY の出力を最近の出力に足す。読み終えたら知らせる
    let (eof_tx, eof_rx) = mpsc::channel::<()>();
    {
        let session = session.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => push_output(&session, &buf[..n]),
                }
            }
            let _ = eof_tx.send(());
        });
    }

    // 見張り:子の終わりを、出力の終わりとは別に待つ(孫が PTY を開いたままでも、子の終わりを記録する)
    let state = state.clone();
    std::thread::spawn(move || {
        // 回収と記録を exit の鍵の中で一度にする。鍵を持ったまま待たないよう、こまめに確かめる
        loop {
            {
                let mut exit = session.exit.lock().unwrap();
                match child.try_wait() {
                    Ok(Some(status)) => {
                        // 持ち手が止めたものは、終わり方にかかわらず失敗ではない(SIGHUP を受けて自分で
                        // exit(129) するエージェントもある)
                        let stopped = session.stopping.load(std::sync::atomic::Ordering::SeqCst);
                        let code = exit_code_of(status);
                        let _ = session.ended.set(std::time::Instant::now());
                        *exit = Some(code);
                        finish_status(&session, code, stopped);
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        let _ = session.ended.set(std::time::Instant::now());
                        *exit = Some(u32::MAX);
                        finish_status(&session, u32::MAX, false);
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // 読み取りが garenne-vt を待っていたら、放して残りの出力を読み切らせる
        screen::ending(&session);
        // 終わったことと、終わりの状態(done・error)を見張りに知らせる(exit の鍵の外で)
        session.listing.changed();
        // 子が最後に出した出力を読み終えるのを少し待ってから閉じる
        let _ = eof_rx.recv_timeout(Duration::from_millis(500));
        {
            let mut out = session.out.lock().unwrap();
            out.closed_at = Some(out.end());
        }
        session.wake.notify_all();
        // 入力の口と PTY を閉じる(書き込みのスレッドも終わる)。出力の記録と終了コードは残す
        session.input.lock().unwrap().take();
        session.master.lock().unwrap().take();
        session.changed.send_replace(());
        // 終わったセッションが溜まらないよう、ここでも片付ける
        prune(&state);
        screen::finish(&session);
    });
    Ok(id)
}

/// 出力を記録に足し、呼び手を起こす
fn push_output(session: &Session, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let mut out = session.out.lock().unwrap();
    // 閉じたあと(子が終わったあと)の孫の出力は記録に足さない(終わる前のログを押し出さないように)
    if out.closed_at.is_some() {
        return;
    }
    out.recent.extend(bytes);
    trim(&mut out);
    drop(out);
    session.changed.send_replace(());
    session.wake.notify_all();
    screen::wait_for_room(session);
}

/// 送られた状態を、最新の状態にする。子が終わったあとに来たものでは変えない
/// 変わったときだけ true(hook は同じ状態を何度も送るので、そのたびに見張りへ一覧を流さないように)
fn set_status(session: &Session, token: &str, st: proto::AgentStatus) -> Result<bool> {
    let exit = session.exit.lock().unwrap();
    if exit.is_some() {
        bail!("セッションはもう終わった");
    }
    // 印は SetToken と同じく exit の鍵の中で確かめる(引いたあとに印が外れ、次のエージェントに付け替わっていたら、
    // 前のエージェントの状態で書き換えない)
    if session.token.lock().unwrap().as_deref() != Some(token) {
        bail!("この印のセッションは無い");
    }
    let new = if st.state == "clear" { None } else { Some(st) };
    let mut cur = session.status.lock().unwrap();
    if *cur == new {
        return Ok(false);
    }
    *cur = new;
    Ok(true)
}

/// 子が終わった。終了コードで done か error にする(最後の状態を送らずに落ちても、working が残らないように)。
/// exit の鍵を持って呼ぶ
fn finish_status(session: &Session, code: u32, stopped: bool) {
    // エージェントが最後に error を伝えていたら、その説明ごと残す
    let st = session.status.lock().unwrap();
    if st.as_ref().is_some_and(|s| s.state == "error") {
        return;
    }
    drop(st);
    let state = if code == 0 || stopped { "done" } else { "error" };
    *session.status.lock().unwrap() = Some(proto::AgentStatus { state: state.into(), ..Default::default() });
}

/// 最近の出力を REPLAY_BYTES に収める。流し直しの頭が文字や制御の列の途中にならないよう、
/// 切った先の最初の改行のあとから始める(近くに改行が無ければ、そのまま)
fn trim(out: &mut Output) {
    let over = out.recent.len().saturating_sub(REPLAY_BYTES);
    if over == 0 {
        return;
    }
    let skip = out.recent.iter().skip(over).take(4096).position(|&b| b == b'\n').map(|i| i + 1).unwrap_or(0);
    out.recent.drain(..over + skip);
    out.start += (over + skip) as u64;
}

/// 一覧を見張り、変わるたびに全体を1行で流す。呼び手がソケットを閉じたら終わる
async fn watch_list(
    state: &Shared,
    mut rd: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut wr: tokio::net::unix::OwnedWriteHalf,
) -> Result<()> {
    // 一覧を取る前に見張り始める(取ったあとの変化を取りこぼさないように)
    let mut rx = state.lock().unwrap().listing.0.subscribe();
    reply(&mut wr, Response::ok()).await?;
    // 呼び手は読むだけ。何か届くか閉じたら終わる(閉じたことに気付くため)
    let closed = async move {
        let mut b = [0u8; 1];
        let _ = rd.read(&mut b).await;
    };
    tokio::pin!(closed);
    loop {
        let generation = *rx.borrow_and_update();
        let sessions = state.lock().unwrap().sessions.values().map(|s| s.info()).collect();
        let mut line = serde_json::to_string(&proto::WatchEvent { generation, sessions })?;
        line.push('\n');
        tokio::select! {
            r = wr.write_all(line.as_bytes()) => r?,
            _ = &mut closed => return Ok(()),
        }
        tokio::select! {
            r = rx.changed() => if r.is_err() { return Ok(()) },
            _ = &mut closed => return Ok(()),
        }
        // 続けて変わるもの(立てた直後の状態、終わりと片付けなど)を1行にまとめる
        tokio::select! {
            _ = tokio::time::sleep(WATCH_SETTLE) => {}
            _ = &mut closed => return Ok(()),
        }
    }
}

async fn attach(
    s: Arc<Session>,
    rd: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut wr: tokio::net::unix::OwnedWriteHalf,
    size: (u16, u16),
    follow: bool,
) -> Result<()> {
    // attached は呼ぶ側が数えてある。ここでは、終わるときに減らす
    let me = viewers_change(&s, |me, v| v.state().1 == Some(*me), |v| v.join(size, follow));
    let res = attach_counted(&s, rd, &mut wr, me).await;
    viewers_change(&s, |_, _| false, |v| v.leave(me));
    *s.attached.lock().unwrap() -= 1;
    s.listing.changed();
    res
}

async fn attach_counted(
    s: &Arc<Session>,
    rd: BufReader<tokio::net::unix::OwnedReadHalf>,
    wr: &mut tokio::net::unix::OwnedWriteHalf,
    me: u64,
) -> Result<()> {
    // 大きさは、つなぐ側に合わせてある(viewers_change)。そのあとで、端末の状態を書き出す
    let mut changed = s.changed.subscribe();
    let begun = std::time::Instant::now();
    let restored = screen::restore(s).await;
    screen::record_attach(s, &restored, begun.elapsed());
    // 最新の状態も渡す(状態は hook がソケットで送るので、流し直しには出てこない)
    let status = s.status.lock().unwrap().clone();
    // 続けて流すもの(書き出したものか、最近の出力)の大きさ
    let size = restored.as_ref().map_or_else(
        |_| {
            let v = s.viewers.lock().unwrap();
            let start = s.out.lock().unwrap().start;
            v.size_at(start)
        },
        |r| Some(r.dump.size),
    );
    let ok = Response { id: Some(s.id.clone()), status, restored: restored.is_ok(), size, ..Response::ok() };
    reply(wr, ok).await?;
    pump(s, rd, wr, &mut changed, restored.ok(), me).await
}

async fn pump(
    s: &Arc<Session>,
    mut rd: BufReader<tokio::net::unix::OwnedReadHalf>,
    wr: &mut tokio::net::unix::OwnedWriteHalf,
    changed: &mut watch::Receiver<()>,
    restored: Option<screen::Restored>,
    me: u64,
) -> Result<()> {
    // 流し直しだけでは画面が崩れうるので、描き直させる(端末の状態を戻せたら要らない)
    if restored.is_none() && s.alive() {
        redraw(s);
    }
    // 呼び手からの枠を読む。read_exact は select の中で取り消すと読みかけを失うので、別のタスクで読む
    let (left, mut gone) = tokio::sync::oneshot::channel::<()>();
    let input = {
        let s = s.clone();
        tokio::spawn(async move {
            // 落とすと、呼び手が切れたと伝わる
            let mut left = Some(left);
            while let Ok(kind) = rd.read_u8().await {
                let Ok(len) = rd.read_u32().await else { break };
                if len > MAX_FRAME {
                    break;
                }
                let mut payload = vec![0u8; len as usize];
                if rd.read_exact(&mut payload).await.is_err() {
                    break;
                }
                match kind {
                    proto::FRAME_INPUT => {
                        // 待ち行列が満ちていれば、空くまで待つ(呼び手からの受け取りも止まる)
                        let tx = s.input.lock().unwrap().clone();
                        // 子が終わって入力の口が閉じていたら、入力は捨てて読み続ける(呼び手が切るまで抜けない。
                        // ここで抜けると、終了コードの枠を送る前に切れることがある)
                        let Some(tx) = tx else { continue };
                        // 書き込みのスレッドが先に止まっていても(子が終わって書けないなど)、抜けずに読み続ける
                        // 子が読まずに待ち行列が満ちたまま、呼び手が切れることがある。切れた画面が端末の大きさを決め続けないように
                        // すぐに伝え、受け取ってある入力は、空くのを待って渡し続ける
                        let send = tx.send(payload);
                        tokio::pin!(send);
                        tokio::select! {
                            _ = &mut send => {}
                            _ = hung_up(rd.get_ref()), if left.is_some() => {
                                left = None;
                                let _ = send.await;
                            }
                        }
                    }
                    proto::FRAME_RESIZE if payload.len() == 4 => {
                        let cols = u16::from_be_bytes([payload[0], payload[1]]);
                        let rows = u16::from_be_bytes([payload[2], payload[3]]);
                        viewers_change(&s, |_, v| v.state().1 == Some(me), |v| v.resize(me, (cols, rows)));
                    }
                    proto::FRAME_OWN => viewers_change(&s, |_, v| v.state().1 == Some(me), |v| v.own(me)),
                    _ => {}
                }
            }
        })
    };

    // 端末の状態を書き出したものを送り、その続きの出力から始める。無ければ、最近の出力の頭から(流し直し)
    let mut off = restored.as_ref().map_or_else(|| s.out.lock().unwrap().start, |r| r.dump.at);
    for part in restored.iter().flat_map(|r| r.dump.bytes.chunks(CHUNK)) {
        let frame = proto::encode_frame(proto::OUT_DATA, part);
        let sent = tokio::select! {
            r = wr.write_all(&frame) => r.is_ok(),
            _ = &mut gone => false,
        };
        if !sent {
            return Ok(());
        }
    }
    // 続きの出力に追いつくまでは、押し出させない
    let mut hold = restored.and_then(|r| r.hold);
    // 何番目の変更まで知らせたか
    let mut seen = 0;
    loop {
        if hold.as_ref().is_some_and(|h| h.sent(off)) {
            hold = None;
        }
        changed.borrow_and_update();
        let (notice, chunk, gap, closed) = {
            // 大きさと出力を、同じ鍵の中で見る(大きさを当てるのも、この鍵の中。替わったあとの出力を、知らせより先に送らないように)
            let v = s.viewers.lock().unwrap();
            let out = s.out.lock().unwrap();
            let gap = off < out.start;
            if gap {
                off = out.start;
            }
            // 閉じていれば、閉じたときの位置までだけ送る
            let mut limit = out.closed_at.unwrap_or_else(|| out.end()).max(out.start);
            // 大きさが替わったところで切り、そこで知らせてから続ける
            let (notice, next) = v.due(me, seen, off);
            if let Some(at) = next {
                limit = limit.min(at.max(off));
            }
            let from = (off - out.start) as usize;
            let to = (from + CHUNK).min((limit - out.start) as usize).max(from);
            let chunk: Vec<u8> = out.recent.range(from..to).copied().collect();
            (notice, chunk, gap, out.closed_at.is_some_and(|c| off + (to - from) as u64 >= c))
        };
        if gap {
            // 最近の出力より遅れた。抜けた分は戻せないので、描き直させる
            redraw(s);
        }
        if let Some(c) = notice {
            seen = c.seq;
            let mut payload = proto::resize_payload(c.size.0, c.size.1).to_vec();
            payload.push(Viewers::mine(&c, me) as u8);
            let frame = proto::encode_frame(proto::OUT_SIZE, &payload);
            tokio::select! {
                r = wr.write_all(&frame) => if r.is_err() { return Ok(()) },
                _ = &mut gone => return Ok(()),
            }
        }
        if !chunk.is_empty() {
            off += chunk.len() as u64;
            // 呼び手が切れたら(入力のタスクが終わったら)、送り途中でも抜ける
            let frame = proto::encode_frame(proto::OUT_DATA, &chunk);
            tokio::select! {
                r = wr.write_all(&frame) => if r.is_err() { return Ok(()) },
                _ = &mut gone => return Ok(()),
            }
            if !closed {
                continue;
            }
        } else if notice.is_some() {
            // 続けて知らせるものがあるかもしれない
            continue;
        }
        if closed {
            // 最後の出力まで送ったら、終了コードを送って切る(呼び手があとで一覧を引かなくてよいように)
            let code = *s.exit.lock().unwrap();
            if let Some(code) = code {
                let _ = wr.write_all(&proto::encode_frame(proto::OUT_EXIT, &code.to_be_bytes())).await;
            }
            break;
        }
        tokio::select! {
            r = changed.changed() => if r.is_err() { break },
            // 呼び手が切った(入力のタスクが終わるのは、ソケットが閉じたときだけ)
            _ = &mut gone => return Ok(()),
        }
    }
    // 終わりまで送った。呼び手がまだ切っていなくても、ソケットを閉じる(切れたときは止めずに、残りの入力を渡させる)
    input.abort();
    Ok(())
}

/// 呼び手が切れるまで待つ(まだ読んでいない枠が残っていても分かるように、読まずに見る)
async fn hung_up(rd: &tokio::net::unix::OwnedReadHalf) {
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        if rd.ready(tokio::io::Interest::READABLE).await.is_ok_and(|r| r.is_read_closed()) {
            return;
        }
    }
}

/// つないでいる画面を変え、持ち主の大きさを端末に当てる。`touched` は、変えたのが持ち主のほうの画面か(大きさが同じでも
/// 当て直す。中のプログラムが、端末の大きさを変えていることがあるので)
fn viewers_change<T>(s: &Session, touched: impl FnOnce(&T, &Viewers) -> bool, f: impl FnOnce(&mut Viewers) -> T) -> T {
    let mut v = s.viewers.lock().unwrap();
    let (was, owner) = (v.size(), v.state().1);
    let out = f(&mut v);
    let (now, size) = (v.state(), v.size());
    // 終わったセッションの大きさは、もう替わらない(残っている画面は、終わったときの大きさのもの)
    let alive = s.alive();
    if alive {
        let at = s.out.lock().unwrap().end();
        v.note(at);
    }
    if let Some((cols, rows)) = size.filter(|_| alive).filter(|_| was != size || touched(&out, &v)) {
        resize(s, cols, rows);
    }
    drop(v);
    if now.0 > 1 && now.1 != owner {
        screen::record_owner(s, now.0, size);
    }
    // 知らせを待っている画面を起こす
    s.changed.send_replace(());
    out
}

fn resize(s: &Session, cols: u16, rows: u16) {
    if cols == 0 || rows == 0 {
        return;
    }
    if let Some(m) = s.master.lock().unwrap().as_ref() {
        // 帳面と PTY を、master の鍵の中で続けて変える(2つの呼び手の大きさが、互い違いに残らないように)
        {
            let mut out = s.out.lock().unwrap();
            let end = out.end();
            out.feed.resized(end, cols, rows);
        }
        s.wake.notify_all();
        let _ = m.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
    }
}

/// 前に立っているプロセスの組に SIGWINCH を送り、画面を描き直させる(大きさが同じままつなぎ直したとき用)
fn redraw(s: &Session) {
    if let Some(pgid) = s.master.lock().unwrap().as_ref().and_then(|m| m.process_group_leader()) {
        unsafe {
            libc::killpg(pgid, libc::SIGWINCH);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 立てている途中のものは、断らずに待つ。立てられなければ、待ち続けない
    #[test]
    fn a_session_being_started_is_waited_for() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        rt.block_on(async {
            let state = Shared::default();
            assert!(find_started(&state, "a").await.is_none());
            let starting = Unlisted::new(&state, "a");
            let mut asked = Box::pin(find_started(&state, "a"));
            assert!(tokio::time::timeout(Duration::from_millis(50), &mut asked).await.is_err());
            drop(starting);
            assert!(asked.await.is_none());
        });
    }
}

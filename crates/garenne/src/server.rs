//! 本体の常駐の部分。ソケットで頼みを受け、知らせの記録を持つ。

use crate::proto::{self, Op, Request, Response, Status};
use crate::store::Store;
use anyhow::{Context, Result, bail};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::broadcast;

/// 頼みの1行の上限(本文を含む)
const MAX_LINE: u64 = 8 << 20;

struct Core {
    /// 受けて、まだ答えていない頼みの数(SIGTERM のあと、済むのを待つため)
    busy: Arc<std::sync::atomic::AtomicUsize>,
    /// SIGTERM を受けて、終わろうとしている(新しい頼みは断る)
    stopping: std::sync::atomic::AtomicBool,
    store: Mutex<Store>,
    changed: broadcast::Sender<Status>,
    data: String,
    /// 声かけを積むときに呼ぶ codex(本体の環境で、立ち上がったときに決める。無ければ積まない)
    codex: Option<std::path::PathBuf>,
    /// `codex queue` の進み具合(1本の作業スレッドが順に呼ぶ)
    queue: Arc<CodexQueue>,
    /// 本体が立てたセッションの記録
    sessions: Arc<Mutex<crate::session::Sessions>>,
    /// 本体のソケットとデータの置き場(立てるセッションに渡す)
    sock: PathBuf,
    data_dir: PathBuf,
    /// 画面用の口で待っている場所(待てなければ None)
    screen_sock: Option<PathBuf>,
    /// 持ち手ごとの一覧の写し(持ち手の watch で受け取り続ける)。見張れているあいだだけ値がある
    mirror: Mutex<std::collections::HashMap<String, Mirror>>,
    /// 画面に流す一覧が変わったかもしれないときに増やす数(画面用の口の購読がこれを見て、一覧を作り直す)
    screen: tokio::sync::watch::Sender<u64>,
    /// TakeSummary で、セッションごとに、ここまでに届いた知らせの要約を渡した(本体の中だけに持つ)
    summarized: Mutex<std::collections::HashMap<String, u64>>,
    /// 人が頼んだ立て直し(セッションごと。ラッパーが本物を止めて Relaunch で取りに来るまで、本体の中だけに持つ)
    relaunch: Mutex<std::collections::HashMap<String, Relaunch>>,
    /// タスクの記録
    tasks: Mutex<crate::task::Tasks>,
    /// worktree の枠を選んで用意するあいだ持つ(同時に立てるタスクが、同じ枠を選ばないように)
    slots: tokio::sync::Mutex<()>,
    /// PR の状態の聞き直しを1つずつにする鍵(先に聞いた古い様子が、あとに聞いた新しい様子を上書きしないように)
    refreshing: tokio::sync::Mutex<()>,
    /// ワークフローを進める作業が動いているタスク(1つのタスクで2つ動かさないように)
    flows: Mutex<std::collections::BTreeSet<String>>,
}

/// 立て直しの頼みを、ほかの頼みより先に置いておく時間(ラッパーが取りに来ないまま残ったものを、これを過ぎたら上書きできる)
const RELAUNCH_HOLD_MS: u64 = 30_000;

/// 頼まれた立て直し:立て直したあとに付ける役と、頼んだときの起動(あいだに立て直されたものに当てないように)
struct Relaunch {
    role: Option<crate::session::Role>,
    started_ms: u64,
    /// 頼んだ時刻
    asked_ms: u64,
}

/// プロセスが立った時刻の、そのままの値(macOS は UNIX のマイクロ秒、Linux は起動からの刻み)。同じ PID の同じ
/// プロセスかを、届け出のときの値と比べて確かめる(壁の時計に直さないので、スリープでずれない)。分からなければ None
#[cfg(target_os = "macos")]
pub(crate) fn process_start(pid: u32) -> Option<u64> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    (n == size).then(|| info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

/// プロセスが立った時刻の、そのままの値(`/proc/<PID>/stat` の 22 番目の欄。起動からの刻み)
#[cfg(not(target_os = "macos"))]
pub(crate) fn process_start(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // 名前(括弧の中)に空白が入りうるので、最後の ')' のあとから数える
    let rest = &stat[stat.rfind(')')? + 2..];
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// 持ち手1つぶんの一覧の写し
#[derive(Default)]
struct Mirror {
    /// 見張れているあいだの最新の一覧(見張りが切れたら None。そのあいだは持ち手に直に聞く)
    list: Option<Vec<garenne_pty::proto::SessionInfo>>,
    /// list の世代
    generation: u64,
    /// 本体が持ち手に頼んだこと(立てる・止める・印)の答えの世代。写しがここに追いつくまでは、写しを使わずに
    /// 直に聞く(止めた直後の一覧に、止める前の様子を出さないように)
    need: u64,
}

/// 持ち手に頼む(本体のほかの場所からは、これを通す)。答えの世代を控え、写しが追いつくまで写しを使わない
async fn pty_request(
    core: &Arc<Core>,
    sock: &Path,
    op: garenne_pty::proto::Op,
) -> Result<(garenne_pty::proto::Response, tokio::io::BufReader<UnixStream>)> {
    let got = garenne_pty::client::request(sock, op).await;
    if let Ok((res, _)) = &got
        && let Some(m) = core.mirror().get_mut(&*sock.to_string_lossy())
    {
        // 世代を返さない持ち手(見張りだけを持つ前の版)なら、次の1行まで写しを使わない
        m.need = m.need.max(res.generation.unwrap_or(m.generation + 1));
    }
    got
}

impl Core {
    /// 記録の鍵。ほかの頼みが panic しても、続けて使う(記録はファイルが正で、メモリの写しは一行ずつしか変えない)
    fn lock(&self) -> std::sync::MutexGuard<'_, Store> {
        self.store.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn mirror(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, Mirror>> {
        self.mirror.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// 画面に流す一覧が変わったかもしれないと知らせる(作り直して同じなら、画面には流さない)
    fn touch(&self) {
        self.screen.send_modify(|g| *g = g.wrapping_add(1));
    }
}

/// 持ち手が見張りを知らない(前の版)ときに、もう一度試すまでの間
const WATCH_RETRY_REFUSED: Duration = Duration::from_secs(10);
/// 持ち手につなげない・見張りが切れたときに、もう一度試すまでの間
const WATCH_RETRY: Duration = Duration::from_secs(1);

/// 持ち手 `sock` の一覧を見張り始める(もう見張っていれば何もしない)。持ち手が無いか切れたら、試し直し続ける。
/// 持ち手は立てない(立てるのは start だけ)
fn watch_pty(core: &Arc<Core>, sock: &str) {
    {
        let mut m = core.mirror();
        if m.contains_key(sock) {
            return;
        }
        m.insert(sock.to_string(), Mirror::default());
    }
    let core = core.clone();
    let sock = sock.to_string();
    tokio::spawn(async move {
        loop {
            let path = Path::new(&sock);
            // つなぐ前に、前の世代を捨てる(持ち手が立て直されると、世代は 0 から数え直す。最初の1行はつないだあとの
            // 一覧なので、ここより前に頼んだことは入っている。つなぐあいだに頼んだことの世代は、そのまま残る)
            core.mirror().entry(sock.clone()).or_default().need = 0;
            let retry = match tokio::time::timeout(Duration::from_secs(3), garenne_pty::client::watch(path)).await {
                Ok(Ok(mut w)) => {
                    while let Ok(Some(ev)) = w.next().await {
                        {
                            let mut m = core.mirror();
                            let m = m.entry(sock.clone()).or_default();
                            m.list = Some(ev.sessions.clone());
                            m.generation = ev.generation;
                        }
                        core.touch();
                        settle_ended(&core, &sock, ev.sessions).await;
                    }
                    WATCH_RETRY
                }
                // 前の版の持ち手は見張りを読めずに断る。そのあいだは一覧のたびに直に聞く
                Ok(Err(e))
                    if ["頼みごとが読めない", "口の版が合わない"].iter().any(|p| e.to_string().starts_with(p)) =>
                {
                    WATCH_RETRY_REFUSED
                }
                _ => WATCH_RETRY,
            };
            // 写しが無くなったときだけ知らせる(つなげないあいだ、試し直すたびに一覧を作り直させないように)
            if core.mirror().entry(sock.clone()).or_default().list.take().is_some() {
                core.touch();
            }
            tokio::time::sleep(retry).await;
        }
    });
}

/// 持ち手での様子(running・exited・gone・unknown)と終了コード。`list` は持ち手の一覧(聞けなければ None)
fn pty_state(
    rec: &crate::session::SessionRec,
    list: Option<&[garenne_pty::proto::SessionInfo]>,
) -> (&'static str, Option<u32>) {
    match list {
        // シェルのペインのエージェントは、終わってもシェルが残るので、記録で見る
        _ if rec.pane && rec.stopped => ("exited", None),
        None => ("unknown", None),
        Some(list) => match list.iter().find(|i| i.id == rec.pty) {
            None => ("gone", None),
            Some(i) if i.exit.is_some() || i.pid.is_none() => ("exited", i.exit),
            Some(_) => ("running", None),
        },
    }
}

/// 持ち手 `sock` の一覧で終わったと分かったセッションの役を外す(終わったエージェントに窓口などが残らないように)
async fn settle_ended(core: &Arc<Core>, sock: &str, list: Vec<garenne_pty::proto::SessionInfo>) {
    let sock_s = sock.to_string();
    let Ok(roled) = with_sessions(core, move |s, _| {
        Ok(s.all().filter(|r| r.role.is_some() && r.pty_sock == sock_s).cloned().collect::<Vec<_>>())
    })
    .await
    else {
        return;
    };
    // 一覧に無いもの(gone)は、写しが立てる前のものかもしれないので、持ち手に直に聞き直してから決める。
    // 聞けなければ、終わったと分かっているもの(exited)だけを外す
    let asked = if roled.iter().any(|r| pty_state(r, Some(&list)).0 == "gone") { ask_pty(sock).await } else { None };
    let ended: Vec<(String, u64)> = roled
        .iter()
        .filter(|r| match &asked {
            Some(l) => matches!(pty_state(r, Some(l)).0, "exited" | "gone"),
            None => pty_state(r, Some(&list)).0 == "exited",
        })
        .map(|r| (r.id.clone(), r.started_ms))
        .collect();
    if ended.is_empty() {
        return;
    }
    // あいだに外れたものは書かない(同じ外す行を重ねて記録しないように)
    let res = with_sessions(core, move |s, _| ended.iter().try_for_each(|(id, at)| s.clear_role(id, *at))).await;
    if let Err(e) = res {
        eprintln!("garenne: 終わったセッションの役を外せない: {e:#}");
    }
}

/// 持ち手 `sock` の一覧。見張れていて、写しが本体の頼んだこと(立てる・止める・印)の世代に追いついていれば写しを
/// 使う。そうでなければ直に聞く
async fn pty_list(core: &Arc<Core>, sock: &str) -> Option<Vec<garenne_pty::proto::SessionInfo>> {
    watch_pty(core, sock);
    if let Some(list) = core.mirror().get(sock).filter(|m| m.generation >= m.need).and_then(|m| m.list.clone()) {
        return Some(list);
    }
    ask_pty(sock).await
}

/// 持ち手 `sock` に一覧を直に聞く(期限付き)。ソケットが無ければ持ち手ごと終わったとして空、聞けなければ None
async fn ask_pty(sock: &str) -> Option<Vec<garenne_pty::proto::SessionInfo>> {
    // 固まった持ち手で一覧ごと止まらないよう、期限を付ける
    let asked = tokio::time::timeout(
        Duration::from_secs(3),
        garenne_pty::client::request(Path::new(sock), garenne_pty::proto::Op::List),
    )
    .await;
    match asked {
        Ok(Ok((res, _))) => res.sessions,
        _ if !Path::new(sock).exists() => Some(Vec::new()),
        _ => None,
    }
}

/// 鍵のファイルを開いて鍵を取る(取れなければ `busy` で失敗する)。鍵は返したファイルを閉じるまで持つ
fn take_lock(path: &Path, busy: &str) -> Result<std::fs::File> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .with_context(|| format!("{} を開けない", path.display()))?;
    let m = lock.metadata()?;
    if !m.is_file() || m.uid() != unsafe { libc::getuid() } {
        bail!("鍵のファイルが自分の普通のファイルでない: {}", path.display());
    }
    // 取れなければ終わる(待つと、呼び手が立てた本体が並んで待ち続け、あとで黙って入れ替わるので)
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        bail!("{busy}(鍵 {})", path.display());
    }
    Ok(lock)
}

/// ソケットの場所の鍵を取ってから、自分だけが使えるソケットで待つ。鍵も返すので、待つあいだ持ち続ける
/// (データの置き場が違う本体どうしが、古いソケットを同時に片付けて、あとの本体が先の本体の新しいソケットを
/// 消さないように)
fn bind_private(sock: &Path) -> Result<(UnixListener, std::fs::File)> {
    if let Some(dir) = sock.parent() {
        garenne_pty::create_private_dir(dir)?;
    }
    let lock_path = {
        let mut p = sock.as_os_str().to_owned();
        p.push(".lock");
        PathBuf::from(p)
    };
    let lock = take_lock(&lock_path, "このソケットの場所では、ほかの本体が動いている")?;
    match std::fs::symlink_metadata(sock) {
        // 誰も待っていないと分かったときだけ、古いソケットとして消す(別のデータの置き場で動く本体の
        // ソケットを奪わないように)。ソケットでないものは消さない
        Ok(m) if m.file_type().is_socket() => match std::os::unix::net::UnixStream::connect(sock) {
            Err(e) if e.raw_os_error() == Some(libc::ECONNREFUSED) => std::fs::remove_file(sock)?,
            Ok(_) => bail!("ソケットの場所で、ほかの本体が待っている: {}", sock.display()),
            Err(e) => bail!("ソケットの場所にあるものが古いか分からない({e}): {}", sock.display()),
        },
        Ok(_) => bail!("ソケットの場所にソケットでないものがある: {}", sock.display()),
        Err(_) => {}
    }
    let old_umask = unsafe { libc::umask(0o077) };
    let bound = UnixListener::bind(sock);
    unsafe { libc::umask(old_umask) };
    let listener = bound.with_context(|| format!("{} で待てない", sock.display()))?;
    std::fs::set_permissions(sock, std::fs::Permissions::from_mode(0o600))?;
    Ok((listener, lock))
}

pub async fn serve(sock: &Path, data: PathBuf) -> Result<()> {
    garenne_pty::create_private_dir(&data)?;
    // 本体は1台に1つ。データの置き場で鍵を取ってから読み書きする。鍵は本体が終わるまで持ち続ける
    // 取れなければ 2 秒まで取り直す(画面が前の版の本体を入れ替えるとき、終わったかを見るために鍵を一瞬取るので)
    let mut tries = 0;
    let _lock = loop {
        match take_lock(&data.join("core.lock"), "本体はもう動いている。ソケットの場所が違う呼び手がいるかもしれない")
        {
            Ok(l) => break l,
            Err(_) if tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return Err(e),
        }
    };
    let (listener, _sock_lock) = bind_private(sock)?;
    eprintln!("garenne: {} で待つ(口の版 {}、データ {})", sock.display(), proto::VERSION, data.display());
    // 画面用の口で待てなくても(パスが長すぎる、など)、CLI の口は続ける(CLI ごと使えなくならないように)
    let screen_sock = crate::screen_socket_path(sock);
    let screen = match bind_private(&screen_sock) {
        Ok(got) => {
            let (min, rev) = (crate::screen::MIN_REVISION, crate::screen::REVISION);
            eprintln!("garenne: 画面用の口は {}(版 {min}〜{rev})", screen_sock.display());
            Some(got)
        }
        Err(e) => {
            eprintln!("garenne: 画面用の口で待てない: {e:#}");
            None
        }
    };

    // 呼び手と文字列で突き合わせるので、UTF-8 でない置き場は使わない(化けた名前どうしが同じに見えないように)
    let data_for_nudge = data.to_string_lossy().into_owned();
    let data_name = data
        .clone()
        .into_os_string()
        .into_string()
        .map_err(|p| anyhow::anyhow!("UTF-8 でないデータの置き場は使えない: {}", p.to_string_lossy()))?;
    let sessions = Arc::new(Mutex::new(crate::session::Sessions::load(&data)?));
    let data_dir = data.clone();
    let (tasks, stale_tasks) = load_tasks(&data, &sessions)?;
    // プロジェクトの決定の索引を、タスクの記録と突き合わせて足す
    tasks.sync_index();
    let core = Arc::new(Core {
        busy: Default::default(),
        stopping: Default::default(),
        sessions: sessions.clone(),
        sock: sock.to_path_buf(),
        data_dir,
        screen_sock: screen.is_some().then(|| screen_sock.clone()),
        store: Mutex::new(Store::new(data)?),
        changed: broadcast::channel(256).0,
        data: data_name,
        codex: crate::codex::find_codex(),
        queue: CodexQueue::start(sock.to_string_lossy().into_owned(), data_for_nudge.clone(), sessions.clone()),
        mirror: Default::default(),
        screen: tokio::sync::watch::channel(0).0,
        summarized: Default::default(),
        relaunch: Default::default(),
        tasks: Mutex::new(tasks),
        slots: tokio::sync::Mutex::new(()),
        refreshing: tokio::sync::Mutex::new(()),
        flows: Default::default(),
    });
    // 立てる途中で止まったタスクは、持ち手に聞いてから片付ける(待たずに頼みを受け始める)
    if !stale_tasks.is_empty() {
        let c = core.clone();
        tokio::spawn(async move { settle_tasks(&c, stale_tasks).await });
    }
    // 前の本体が流しかけた段の出力を消す(流し直すので使わない。残すと、立て直すたびに溜まる)
    if let Err(e) = std::fs::remove_dir_all(core.data_dir.join(STEP_TMP))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("garenne: 流しかけた段の出力を消せない: {e}");
    }
    // 進めている途中のワークフローを、続きから進める
    let going: Vec<String> = core
        .tasks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .all()
        .filter(|t| !t.closed && t.flow.is_some())
        .map(|t| t.id.clone())
        .collect();
    for id in going {
        kick_flow(&core, id);
    }
    // タスクの PR を見張り、閉じた PR を聞き、片付けられるものを片付ける
    if let Some(every) = task_poll_interval() {
        let c = core.clone();
        tokio::spawn(async move { watch_tasks(c, every).await });
    }
    // 記録にある持ち手と、これから立てる既定の持ち手を見張る(終わったセッションの役を、一覧を待たずに外すため)
    {
        let mut socks: std::collections::BTreeSet<String> =
            core.sessions.lock().unwrap_or_else(|e| e.into_inner()).all().map(|r| r.pty_sock.clone()).collect();
        if let Some(s) = garenne_pty::socket_path().to_str() {
            socks.insert(s.to_string());
        }
        for s in socks {
            watch_pty(&core, &s);
        }
    }
    if let Some((screen_listener, screen_lock)) = screen {
        let core = core.clone();
        tokio::spawn(async move {
            // 鍵は待つあいだ持ち続ける
            let _screen_lock = screen_lock;
            loop {
                let stream = match screen_listener.accept().await {
                    Ok((s, _)) => s,
                    Err(e) => {
                        eprintln!("garenne: 画面用の口の accept に失敗した: {e}");
                        tokio::time::sleep(Duration::from_millis(200)).await;
                        continue;
                    }
                };
                let core = core.clone();
                tokio::spawn(async move {
                    if let Err(e) = screen_conn(stream, core).await {
                        eprintln!("garenne: 画面用の口: {e:#}");
                    }
                });
            }
        });
    }
    // SIGTERM を受けたら、新しい頼みは断り(口は開けたままにする。閉じると、呼び手が新しく本体を立てようとして、鍵が
    // 取れずに失敗するので)、受けた頼みが済むのを 30 秒まで待ってから終わる(タスクを立てるような、git や持ち手と
    // やりとりする頼みも済むように)(画面が前の版の本体を入れ替えるときに、
    // 知らせを読んだことにしてから答える前に止まって、知らせを失わないように)。鍵は、プロセスが終わるまで持つ
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        let stream = tokio::select! {
            got = listener.accept() => match got {
                Ok((s, _)) => s,
                Err(e) => {
                    eprintln!("garenne: accept に失敗した: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    continue;
                }
            },
            _ = term.recv() => {
                core.stopping.store(true, std::sync::atomic::Ordering::SeqCst);
                let busy = core.busy.clone();
                tokio::spawn(async move {
                    for _ in 0..300 {
                        if busy.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    eprintln!("garenne: SIGTERM を受けたので終わる");
                    std::process::exit(0);
                });
                continue;
            }
        };
        let core = core.clone();
        tokio::spawn(async move {
            if let Err(e) = handle(stream, core).await {
                eprintln!("garenne: {e:#}");
            }
        });
    }
}

/// 終わろうとしているときの断り
const STOPPING: &str = "本体を入れ替えている。少し待って呼び直す";

/// 受けて、まだ答えていない頼みの数を数える印(落とすと減る)
struct Busy(Arc<std::sync::atomic::AtomicUsize>);

impl Busy {
    fn new(n: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Busy(n.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

async fn send(wr: &mut tokio::net::unix::OwnedWriteHalf, res: &Response) -> Result<()> {
    let mut s = serde_json::to_string(res)?;
    s.push('\n');
    wr.write_all(s.as_bytes()).await?;
    Ok(())
}

async fn handle(stream: UnixStream, core: Arc<Core>) -> Result<()> {
    match stream.peer_cred() {
        Ok(c) if c.uid() == unsafe { libc::getuid() } => {}
        _ => return Ok(()),
    }
    let (rd, mut wr) = stream.into_split();
    let mut rd = BufReader::new(rd);
    let mut raw = Vec::new();
    if (&mut rd).take(MAX_LINE).read_until(b'\n', &mut raw).await? == 0 {
        return Ok(());
    }
    // 数えてから、終わろうとしていないかを見る(見たあとで数えると、その間に終わってしまうので)
    let busy = Busy::new(&core.busy);
    if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
        return send(&mut wr, &Response::err(STOPPING)).await;
    }
    let Ok(line) = String::from_utf8(raw) else {
        return send(&mut wr, &Response::err("頼みが UTF-8 でない")).await;
    };
    // 版を先に見る(版の違う呼び手の頼みは、中身の形が違って読めないことがあるので)
    let v = serde_json::from_str::<serde_json::Value>(&line).ok().and_then(|j| j.get("v")?.as_u64());
    if v != Some(proto::VERSION as u64) {
        // 呼び手が古ければ、本体を立て直しても直らない(画面が決めた今の garenne で立つので)。呼び手を新しくする
        let what = if v.is_none_or(|v| v < proto::VERSION as u64) {
            "呼んだ garenne が古い。画面のペインで打つか、新しい garenne で呼ぶ"
        } else {
            "古い本体を止めて立て直す"
        };
        let msg = format!("口の版が合わない(本体 {}、呼び手 {:?})。{what}", proto::VERSION, v);
        return send(&mut wr, &Response::err(msg)).await;
    }
    let req: Request = match serde_json::from_str(&line) {
        Ok(r) => r,
        Err(e) => return send(&mut wr, &Response::err(format!("頼みが読めない: {e}"))).await,
    };
    if let Some(f) = &req.from
        && !crate::valid_session_id(f)
    {
        return send(&mut wr, &Response::err(format!("セッションの ID に使えない: {f:?}"))).await;
    }
    if let Some(d) = &req.data
        && d != &core.data
    {
        let msg = format!("この本体のデータの置き場は {}、呼び手は {d}。ソケットの場所を分ける", core.data);
        return send(&mut wr, &Response::err(msg)).await;
    }
    let req = match req.op {
        // 流し続けるだけで、読んだことにはしないので、終わるのを待たない
        Op::Follow { session } => {
            drop(busy);
            return follow(rd, wr, core, session).await;
        }
        // 役から宛て先を決めるのに持ち手に聞くので、ここで待つ
        Op::NotifyRole { role, kind, body } => {
            let from = req.from.clone();
            let res = async {
                // タスクの中から、リードの役に宛てると、そのタスクのリード(リードが何人いても取り違えないように)
                let to = match (role, &from) {
                    (crate::session::Role::Lead, Some(me)) => match task_lead_of(&core, me).await? {
                        Some(l) => l,
                        None => holder_of(&core, role).await?,
                    },
                    _ => holder_of(&core, role).await?,
                };
                let c = core.clone();
                let req = Request { v: req.v, from, data: None, op: Op::Notify { to: to.clone(), kind, body } };
                let mut res = tokio::task::spawn_blocking(move || answer(&c, req)).await??;
                res.session = Some(to);
                anyhow::Ok(res)
            }
            .await
            .unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return send(&mut wr, &res).await;
        }
        Op::NotifyUp { kind, body } => {
            let from = req.from.clone();
            let res = async {
                let me = from
                    .clone()
                    .with_context(|| format!("上に送るのは、セッションからだけ({} が無い)", crate::SESSION_ENV))?;
                let to = up_of(&core, &me).await?;
                let c = core.clone();
                let req = Request { v: req.v, from, data: None, op: Op::Notify { to: to.clone(), kind, body } };
                let mut res = tokio::task::spawn_blocking(move || answer(&c, req)).await??;
                res.session = Some(to);
                anyhow::Ok(res)
            }
            .await
            .unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return send(&mut wr, &res).await;
        }
        Op::ScreenSocket => {
            let res = match &core.screen_sock {
                Some(p) => Response { ok: true, screen: Some(p.to_string_lossy().into_owned()), ..Default::default() },
                None => Response::err("この本体は画面用の口で待てていない(理由は本体の記録にある)"),
            };
            return send(&mut wr, &res).await;
        }
        // git と持ち手とのやりとりがあるので、ここで待つ
        Op::TaskNew { .. }
        | Op::Tasks
        | Op::Task { .. }
        | Op::TaskAct { .. }
        | Op::Decide { .. }
        | Op::Decisions { .. } => {
            let from = req.from.clone();
            let res = task_op(&core, req.op, from).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return send(&mut wr, &res).await;
        }
        // 持ち手とのやりとりがあるので、ここで待つ
        Op::Start { .. }
        | Op::Sessions
        | Op::Stop { .. }
        | Op::Adopt { .. }
        | Op::Release
        | Op::Relaunch
        | Op::SetRole { .. }
        | Op::Conversation { .. } => {
            let from = req.from.clone();
            let res = sessions_op(&core, req.op, from).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return send(&mut wr, &res).await;
        }
        _ => req,
    };
    // 記録の読み書き(同期を含む)は止まりうるので、作業スレッドの外でする
    let c = core.clone();
    let res = match tokio::task::spawn_blocking(move || answer(&c, req)).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => Response::err(format!("{e:#}")),
        Err(e) => Response::err(format!("本体の中で失敗した: {e}")),
    };
    send(&mut wr, &res).await
}

/// 持ち手のセッション `pty` に残った、止まっていないシェルのペインのエージェントの印のうち、ラッパーがもういない
/// ものを外し、記録を止まったものにする
async fn reclaim(core: &Arc<Core>, sock: &Path, pty: &str) {
    use garenne_pty::proto::Op as PtyOp;
    let sock_s = sock.to_string_lossy().into_owned();
    let pty_s = pty.to_string();
    let recs: Vec<crate::session::SessionRec> = with_sessions(core, move |s, _| {
        Ok(s.all().filter(|r| r.pane && !r.stopped && r.pty == pty_s && r.pty_sock == sock_s).cloned().collect())
    })
    .await
    .unwrap_or_default();
    for r in recs {
        if wrapper_alive(&r) {
            continue;
        }
        // 固まった持ち手で、一覧や届け出ごと止まらないよう、期限を付ける
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            pty_request(core, sock, PtyOp::SetToken { id: r.pty.clone(), token: None, expect: r.status_token.clone() }),
        )
        .await;
        let id = r.id.clone();
        let _ = with_sessions(core, move |s, _| s.stopped(&id)).await;
    }
}

/// シェルのペインのエージェントのラッパーが、まだいるか。PID が無い記録(前の版)は、いるとみなす
fn wrapper_alive(r: &crate::session::SessionRec) -> bool {
    r.wrapper_pid.is_none_or(|p| {
        let ok = unsafe { libc::kill(p as libc::pid_t, 0) } == 0;
        ok || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH)
    })
}

/// セッションのエージェントが持ち手で動いているか。持ち手に聞けなければ失敗にする。シェルのペインのエージェントは、
/// シェルが動いていれば持ち手で動いて見えるので、ラッパーがいるかも見る(いなければ片付ける)
async fn agent_running(core: &Arc<Core>, rec: &crate::session::SessionRec) -> Result<bool> {
    if rec.stopped {
        return Ok(false);
    }
    let asked = tokio::time::timeout(
        Duration::from_secs(3),
        garenne_pty::client::request(Path::new(&rec.pty_sock), garenne_pty::proto::Op::List),
    )
    .await;
    let running = match asked {
        Ok(Ok((res, _))) => {
            res.sessions.unwrap_or_default().iter().any(|i| i.id == rec.pty && i.exit.is_none() && i.pid.is_some())
        }
        // 持ち手ごと終わったもの(ソケットが無いか、残っていてもつなげない)は、動いていない
        _ if !Path::new(&rec.pty_sock).exists() => false,
        Ok(Err(e)) if e.to_string().starts_with("持ち手につなげない") => false,
        _ => bail!("持ち手に聞けないので、動いているか分からない: {}", rec.id),
    };
    if running && rec.pane && !wrapper_alive(rec) {
        reclaim(core, Path::new(&rec.pty_sock), &rec.pty).await;
        return Ok(false);
    }
    Ok(running)
}

/// 役 `role` を持ち、動いているセッションの ID。ちょうど1つでなければ断る。止まった印が無くても、持ち手で終わったものや、
/// ラッパーがいなくなったシェルのペインのエージェントは数えない(役がまだ外れていない、終わったエージェントに置かないように)。
/// 持ち手に聞けないものは、動いているとみなす(一覧の unknown と同じ。持ち手が一時に聞けないだけで、窓口に届かなくならないように)
async fn holder_of(core: &Arc<Core>, role: crate::session::Role) -> Result<String> {
    let recs: Vec<crate::session::SessionRec> =
        with_sessions(core, move |s, _| Ok(s.all().filter(|r| r.role == Some(role) && !r.stopped).cloned().collect()))
            .await?;
    let mut lists: std::collections::BTreeMap<String, Option<Vec<garenne_pty::proto::SessionInfo>>> =
        Default::default();
    let mut ids = Vec::new();
    for r in &recs {
        if !lists.contains_key(&r.pty_sock) {
            let got = pty_list(core, &r.pty_sock).await;
            lists.insert(r.pty_sock.clone(), got);
        }
        let (state, _) = pty_state(r, lists[&r.pty_sock].as_deref());
        if matches!(state, "running" | "unknown") && (!r.pane || wrapper_alive(r)) {
            ids.push(r.id.clone());
        }
    }
    match ids.as_slice() {
        [id] => Ok(id.clone()),
        [] => bail!("役 {} の、動いているセッションが無い", role.name()),
        _ => bail!("役 {} のセッションが {} つある({})。--to で ID を指す", role.name(), ids.len(), ids.join("・")),
    }
}

/// 記録の読み書き(同期を含む)を、作業スレッドの外でする
async fn with_sessions<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut crate::session::Sessions, &Core) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || {
        let mut s = c.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let before = s.revision();
        let got = f(&mut s, &c);
        if s.revision() != before {
            c.touch();
        }
        got
    })
    .await?
}

/// 本体が立てた・届け出られたセッションの一覧(持ち手での様子と、知らせの状態を添える)。CLI の sessions と、
/// 画面用の口の snapshot の両方がこれを使う(突き合わせを1か所にするため)
async fn views(core: &Arc<Core>) -> Result<Vec<proto::SessionView>> {
    use crate::session::SessionRec;
    // シェルのペインのエージェントで、ラッパーが殺されて終わりを知らせられなかったものは、先に片付ける
    // (シェルが動いていると持ち手では動いて見え、役も残って見えるので)
    let dead: Vec<(String, String)> = with_sessions(core, |s, _| {
        Ok(s.all()
            .filter(|r| r.pane && !r.stopped && !wrapper_alive(r))
            .map(|r| (r.pty_sock.clone(), r.pty.clone()))
            .collect())
    })
    .await?;
    for (sock, pty) in dead {
        reclaim(core, Path::new(&sock), &pty).await;
    }
    let recs: Vec<SessionRec> = with_sessions(core, |s, _| Ok(s.all().cloned().collect())).await?;
    // 持ち手ごとに一度だけ引く(見張っていれば写しから)
    let mut live: std::collections::BTreeMap<String, Option<Vec<garenne_pty::proto::SessionInfo>>> = Default::default();
    for r in &recs {
        if !live.contains_key(&r.pty_sock) {
            let got = pty_list(core, &r.pty_sock).await;
            live.insert(r.pty_sock.clone(), got);
        }
    }
    let ids: Vec<String> = recs.iter().map(|r| r.id.clone()).collect();
    let c = core.clone();
    let mut statuses = tokio::task::spawn_blocking(move || {
        let mut store = c.lock();
        ids.iter().map(|id| store.status(id).ok()).collect::<Vec<_>>()
    })
    .await?
    .into_iter();
    let mut ended = Vec::new();
    let views: Vec<proto::SessionView> = recs
        .into_iter()
        .map(|rec| {
            let (state, exit) = pty_state(&rec, live[&rec.pty_sock].as_deref());
            let activity = live[&rec.pty_sock]
                .as_ref()
                .filter(|_| !(rec.pane && rec.stopped))
                .and_then(|l| l.iter().find(|i| i.id == rec.pty))
                .and_then(|i| i.status.clone());
            // 持ち手で終わったと分かったものは、役を外す(終わったエージェントに窓口などが残って見えないように)
            let rec = if rec.role.is_some() && matches!(state, "exited" | "gone") {
                ended.push((rec.id.clone(), rec.started_ms));
                SessionRec { role: None, ..rec }
            } else {
                rec
            };
            // 状態の印は出さない(読めた呼び手が、ペインのエージェントの状態を書き換えられないように)
            let rec = SessionRec { status_token: None, ..rec };
            proto::SessionView { rec, state: state.into(), exit, status: statuses.next().flatten(), activity }
        })
        .collect();
    // 書けなくても一覧は返す(画面が一覧ごと出なくならないように。次の一覧で書き直す)
    if !ended.is_empty()
        && let Err(e) =
            with_sessions(core, move |s, _| ended.iter().try_for_each(|(id, at)| s.clear_role(id, *at))).await
    {
        eprintln!("garenne: 終わったセッションの役を外せない: {e:#}");
    }
    Ok(views)
}

async fn with_tasks<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut crate::task::Tasks) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || f(&mut c.tasks.lock().unwrap_or_else(|e| e.into_inner()))).await?
}

/// タスクを立てる・一覧する・見る
async fn task_op(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    use crate::session::Role;
    use crate::worktree::{self, Repo};
    let tasks = |v: Vec<crate::task::TaskRec>| Response { ok: true, tasks: Some(v), ..Default::default() };
    match op {
        Op::Tasks => {
            let mut v: Vec<_> = with_tasks(core, |t| Ok(t.all().cloned().collect())).await?;
            v.sort_by_key(|t: &crate::task::TaskRec| t.created_ms);
            Ok(tasks(v))
        }
        Op::Task { id } => {
            let t =
                with_tasks(core, move |t| t.get(&id).cloned().with_context(|| format!("タスク {id} が無い"))).await?;
            Ok(tasks(vec![t]))
        }
        Op::TaskAct { id, act } => {
            let t = task_act(core, &id, act, from).await?;
            Ok(tasks(vec![t]))
        }
        Op::Decide { task, title, body } => {
            let Some(me) = from else {
                bail!(
                    "人の決定は、garenne の画面の入り口から記録する(画面には、まだ入り口が無い)。セッションの中からは、リードか窓口が記録する"
                );
            };
            let title = check_title(&title, "決定の要約")?;
            if let Some(b) = &body
                && b.len() > proto::MAX_BODY
            {
                bail!("決定の本文が長すぎる({} バイトまで)", proto::MAX_BODY);
            }
            // 記録できるのは、そのタスクのリード(今もリードの役)と窓口
            let me2 = me.clone();
            let role = with_sessions(core, move |s, _| Ok(s.get(&me2).and_then(|r| r.role))).await?;
            let t = open_task(core, &task).await?;
            let lead_here = role == Some(Role::Lead) && t.lead.as_deref() == Some(me.as_str());
            if role != Some(Role::Desk) && !lead_here {
                bail!("決定を記録できるのは、そのタスクのリードと窓口だけ");
            }
            let role_name = role.map(|r| r.name().to_string());
            let d = with_tasks(core, move |t| t.decide(&task, &title, body, &me, role_name)).await?;
            let all = with_tasks(core, |t| Ok(t.decisions())).await?;
            let one = all.into_iter().filter(|x| x.decision.id == d.id).collect();
            Ok(Response { ok: true, decisions: Some(one), ..Default::default() })
        }
        Op::Decisions { project, task, grep } => {
            let grep = grep.map(|g| g.to_lowercase());
            let all = with_tasks(core, |t| Ok(t.decisions())).await?;
            let hit = all
                .into_iter()
                .filter(|d| project.as_ref().is_none_or(|p| &d.project == p))
                .filter(|d| task.as_ref().is_none_or(|t| &d.task == t))
                .filter(|d| {
                    grep.as_ref().is_none_or(|g| {
                        d.decision.title.to_lowercase().contains(g)
                            || d.decision.body.as_ref().is_some_and(|b| b.to_lowercase().contains(g))
                    })
                })
                .collect();
            Ok(Response { ok: true, decisions: Some(hit), ..Default::default() })
        }
        Op::TaskNew { title, body, cwd, base, name, agent, model, effort, env, cols, rows } => {
            let title = check_title(&title, "タスクの題")?;
            if !Path::new(&cwd).is_absolute() {
                bail!("作業フォルダが絶対パスでない: {cwd}");
            }
            // タスクを頼めるのは、人・窓口・リード(リードが頼むと、そのタスクの子になる)
            let parent = match &from {
                None => None,
                Some(f) => {
                    let f2 = f.clone();
                    let role = with_sessions(core, move |s, _| Ok(s.get(&f2).and_then(|r| r.role))).await?;
                    match role {
                        Some(Role::Desk) => None,
                        Some(Role::Lead) => {
                            let f2 = f.clone();
                            // そのタスクのリードであるときだけ(リードの役を持つだけのタスクの中のセッションは、子を立てない)
                            let t = with_tasks(core, move |t| {
                                Ok(t.of_session(&f2)
                                    .filter(|t| t.lead.as_deref() == Some(f2.as_str()))
                                    .map(|t| t.id.clone()))
                            })
                            .await?;
                            Some(t.context(
                                "リードだが、どのタスクのリードでもない。子のタスクは、タスクのリードから頼む",
                            )?)
                        }
                        _ => bail!("タスクを頼めるのは、人・窓口・リードだけ"),
                    }
                }
            };
            let id = with_tasks(core, |t| t.mint_id()).await?;
            // リポジトリと分ける元を先に決める(ネットワークに出る fetch を、枠の鍵の外でする)
            let (id2, name2) = (id.clone(), name.clone());
            let title2 = title.clone();
            let planned = tokio::task::spawn_blocking(move || -> Result<(Repo, String, String, String)> {
                let repo = Repo::find(Path::new(&cwd))?;
                let (base, start) = repo.start_point(base.as_deref())?;
                let owner = repo.branch_owner().unwrap_or_else(|| "garenne".into());
                let word = match name2 {
                    Some(n) => {
                        let s = worktree::slug(&n);
                        if s.is_empty() {
                            bail!("ブランチの名前に入れる語には、英数字を入れる: {n:?}");
                        }
                        s
                    }
                    None => Some(worktree::slug(&title2)).filter(|s| !s.is_empty()).unwrap_or_else(|| "task".into()),
                };
                let short = id2.trim_start_matches("t-");
                Ok((repo, base, start, format!("{owner}/{word}-{short}")))
            })
            .await?;
            let (repo, base, start, branch) = match planned {
                Ok(p) => p,
                Err(e) => {
                    release_task(core, &id).await?;
                    return Err(e);
                }
            };
            // 枠の置き場の中で、止まっていない記録のセッションのうち、自分で終わったと分かったものは数えない
            // (終わっても止まった印が付かないので、記録だけで数えると、その枠がずっと使い回されなくなる)
            let root = worktree::root()?;
            let root_c = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            let root2 = root.clone();
            let near: Vec<crate::session::SessionRec> = with_sessions(core, move |s, _| {
                Ok(s.all()
                    .filter(|r| {
                        !r.stopped && (Path::new(&r.cwd).starts_with(&root2) || Path::new(&r.cwd).starts_with(&root_c))
                    })
                    .cloned()
                    .collect())
            })
            .await?;
            // 動いているかは、鍵の外でまとめて同時に聞く(記録が増えても、ほかの頼みを待たせないように)
            let mut asks = tokio::task::JoinSet::new();
            for r in near {
                let c = core.clone();
                asks.spawn(async move {
                    // 聞けないものは、動いているとみなす(動いているセッションの枠を使わないように)
                    let live = !matches!(agent_running(&c, &r).await, Ok(false));
                    live.then(|| std::fs::canonicalize(&r.cwd).unwrap_or_else(|_| r.cwd.clone().into()))
                });
            }
            let mut busy: Vec<std::path::PathBuf> = Vec::new();
            while let Some(got) = asks.join_next().await {
                busy.extend(got.ok().flatten());
            }
            // 枠を選んで記録するまでを1つずつにする(同時に頼まれても、同じ枠を選ばないように)
            let slots = core.slots.lock().await;
            // 開いているタスクの枠は使わない
            let mut used = with_tasks(core, |t| Ok(t.used_worktrees())).await?;
            let title3 = title.clone();
            let prepared = tokio::task::spawn_blocking(move || -> Result<crate::task::Created> {
                let dir = repo.slots_dir(&root)?;
                for cwd in busy {
                    // セッションの作業フォルダが枠の中なら、その枠を使っているとみなす
                    if let Ok(rest) = cwd.strip_prefix(&dir)
                        && let Some(first) = rest.components().next()
                    {
                        used.insert(dir.join(first));
                    }
                }
                let slot = repo.prepare_slot(&root, &used, &branch, &start)?;
                Ok(crate::task::Created {
                    title: title3,
                    body: None,
                    repo: repo.top.to_string_lossy().into_owned(),
                    base,
                    start,
                    branch,
                    worktree: slot.to_string_lossy().into_owned(),
                    parent: None,
                    by: None,
                })
            })
            .await?;
            let created = match prepared {
                Ok(mut c) => {
                    c.body = body.clone();
                    c.parent = parent;
                    c.by = from.clone();
                    c
                }
                Err(e) => {
                    release_task(core, &id).await?;
                    return Err(e);
                }
            };
            let id2 = id.clone();
            let rec = with_tasks(core, move |t| t.create(&id2, created)).await?;
            drop(slots);

            // リードを、枠の中に立てる
            let mut env = env;
            env.insert(crate::task::TASK_ENV.into(), id.clone());
            // 頼んだ人のフォルダの PWD を持ち込まない(Start が作業フォルダに合わせる)
            let prompt = lead_prompt(&rec);
            let started = Box::pin(sessions_op(
                core,
                Op::Start {
                    agent,
                    model,
                    effort,
                    prompt: Some(prompt),
                    cwd: rec.worktree.clone(),
                    env,
                    cols,
                    rows,
                    role: Some(Role::Lead),
                    no_role: false,
                    for_task: Some(id.clone()),
                },
                from,
            ))
            .await;
            // 立ったセッション(役が付かなくても、記録に入れられなくても、立ってはいる)
            let mut spawned: Option<String> = None;
            let joined: Result<(String, crate::task::TaskRec)> = async {
                let r = started?;
                let lead = r.session.context("リードの ID が返らなかった")?;
                spawned = Some(lead.clone());
                // 役が付かなかったら、動いているかを聞き直す。終わったと分かったものだけリードにせず、聞けなかった
                // だけなら役を付け直す(持ち手の答えが遅れただけで、動いているリードを止めないように)
                if r.role != Some(Role::Lead) {
                    let l2 = lead.clone();
                    let srec = with_sessions(core, move |s, _| s.get(&l2).cloned().context("立てたリードの記録が無い"))
                        .await?;
                    if let Ok(false) = agent_running(core, &srec).await {
                        bail!("{lead} は立ったが、すぐ終わった");
                    }
                    let l2 = lead.clone();
                    with_sessions(core, move |s, _| s.set_role(&l2, Some(Role::Lead)))
                        .await
                        .with_context(|| format!("{lead} は立ったが、リードの役を付けられない"))?;
                }
                let (id2, lead2) = (id.clone(), lead.clone());
                let rec = with_tasks(core, move |t| t.join(&id2, &lead2, true)).await?;
                Ok((lead, rec))
            }
            .await;
            match joined {
                Ok((lead, rec)) => Ok(Response {
                    ok: true,
                    session: Some(lead),
                    role: Some(Role::Lead),
                    tasks: Some(vec![rec]),
                    ..Default::default()
                }),
                Err(e) => {
                    // 立ったセッションは止める(終わりにしたタスクのリードのつもりで、枠の中で動き続けないように)
                    if let Some(s) = spawned
                        && let Err(se) = Box::pin(sessions_op(core, Op::Stop { id: s.clone() }, None)).await
                    {
                        eprintln!("garenne: タスク {id} のために立てた {s} を止められない: {se:#}");
                    }
                    let (id2, why) = (id.clone(), format!("リードを立てられなかった: {e:#}"));
                    let _ = with_tasks(core, move |t| t.close(&id2, &why)).await;
                    bail!(
                        "タスク {id} の worktree は {} に用意したが、リードを立てられなかった(タスクは終わりにした): {e:#}",
                        rec.worktree
                    )
                }
            }
        }
        _ => unreachable!(),
    }
}

/// タスクの題・PR の題に使える形か
fn check_title(title: &str, what: &str) -> Result<String> {
    let t = title.trim().to_string();
    if t.is_empty() || t.chars().count() > 200 || t.chars().any(char::is_control) {
        bail!("{what}は、制御文字を含まない 1〜200 文字にする");
    }
    Ok(t)
}

/// 開いているタスクの記録
async fn open_task(core: &Arc<Core>, id: &str) -> Result<crate::task::TaskRec> {
    let id = id.to_string();
    with_tasks(core, move |t| {
        let r = t.get(&id).cloned().with_context(|| format!("タスク {id} が無い"))?;
        if r.closed {
            bail!("タスク {id} はもう終わっている");
        }
        Ok(r)
    })
    .await
}

/// GitHub に聞く場所(枠が消えていれば、元のチェックアウト)
fn gh_dir(t: &crate::task::TaskRec) -> std::path::PathBuf {
    let w = Path::new(&t.worktree);
    if w.is_dir() { w.to_path_buf() } else { Path::new(&t.repo).to_path_buf() }
}

/// 結び付いた PR(開いているか閉じたもの)の状態を GitHub に聞き直す。聞けないものがあれば失敗にする
async fn refresh_prs(core: &Arc<Core>, id: &str) -> Result<crate::task::TaskRec> {
    let (rec, errs) = refresh_some(core, id).await?;
    if !errs.is_empty() {
        bail!("PR の状態を GitHub に聞けない:\n- {}", errs.join("\n- "));
    }
    Ok(rec)
}

/// 結び付いた PR の状態を GitHub に聞き直し、聞けたものだけ記録に入れる。聞けなかったものの理由も返す
/// (1つの PR を聞けなくても、ほかの PR の様子は捨てない)。聞いてから記録するまでを1つずつにする
async fn refresh_some(core: &Arc<Core>, id: &str) -> Result<(crate::task::TaskRec, Vec<String>)> {
    use crate::task::PrState;
    let _one = core.refreshing.lock().await;
    let t = open_task(core, id).await?;
    let dir = gh_dir(&t);
    let ask: Vec<(u32, String)> = t
        .prs
        .iter()
        .filter(|p| matches!(p.state, PrState::Open | PrState::Closed))
        .filter_map(|p| p.url.clone().map(|u| (p.n, u)))
        .collect();
    let got = tokio::task::spawn_blocking(move || {
        ask.into_iter().map(|(n, url)| (n, crate::worktree::gh_pr(&dir, &url))).collect::<Vec<_>>()
    })
    .await?;
    let mut errs = Vec::new();
    let mut seen = Vec::new();
    for (n, g) in got {
        match g {
            Ok(g) => seen.push((n, g)),
            Err(e) => errs.push(format!("PR {n}: {e:#}")),
        }
    }
    let id = id.to_string();
    let rec = with_tasks(core, move |t| {
        for (n, g) in seen {
            t.seen(&id, n, g.state, g.head)?;
        }
        t.get(&id).cloned().context("タスクが無い")
    })
    .await?;
    Ok((rec, errs))
}

/// タスクに頼む(出す予定の PR・完了・片付け)
async fn task_act(
    core: &Arc<Core>,
    id: &str,
    act: crate::proto::TaskAct,
    from: Option<String>,
) -> Result<crate::task::TaskRec> {
    use crate::proto::TaskAct;
    use crate::session::Role;
    let t = open_task(core, id).await?;
    // 頼めるのは、人・窓口・そのタスクのリード。呼び手は GARENNE_SESSION_ID で見分ける(取り違えを防ぐ印で、
    // 偽りは防がない。ほかの頼みと同じ)
    if let Some(f) = &from {
        let f2 = f.clone();
        let role = with_sessions(core, move |s, _| Ok(s.get(&f2).and_then(|r| r.role))).await?;
        let lead_here = role == Some(Role::Lead) && t.lead.as_deref() == Some(f.as_str());
        if role != Some(Role::Desk) && !lead_here {
            bail!("タスク {id} に頼めるのは、人・窓口・そのタスクのリードだけ");
        }
    }
    let id2 = id.to_string();
    match act {
        TaskAct::Refresh => return refresh_prs(core, id).await,
        TaskAct::Clean => return clean_task(core, id, from, false).await,
        _ => {}
    }
    // GitHub に聞くものは、先に聞いておく(ネットワークに出るものを、鍵の外でする)
    let linked = match &act {
        TaskAct::Link { pr, .. } => {
            let (dir, pr, top) = (gh_dir(&t), pr.clone(), t.repo.clone());
            Some(
                tokio::task::spawn_blocking(move || {
                    let g = crate::worktree::gh_pr(&dir, &pr)?;
                    crate::worktree::check_same_repo(Path::new(&top), &g.url)?;
                    Ok::<_, anyhow::Error>(g)
                })
                .await??,
            )
        }
        // 答えは、GitHub で開き直されていないかを聞き直してから(開き直された PR を取りやめにしないように)。
        // 捨ててよいの答えも、片付けと同じ PR の状態で様子の印を作るよう、聞き直してから
        TaskAct::Answer { .. } => {
            refresh_prs(core, id).await?;
            None
        }
        _ => None,
    };
    // 捨ててよいの答えは、片付けと同じ PR の状態と origin の様子で印を作る(聞き直しと取り直しは、鍵の外で)
    let remotes = match &act {
        TaskAct::Discard => {
            let t = refresh_prs(core, id).await?;
            sync_of(&t).await?.remotes
        }
        _ => false,
    };
    // 片付けと重ならないよう、枠の鍵を持って変える(片付けが確かめたあとに、予定を足されないように)
    let _slots = core.slots.lock().await;
    match act {
        TaskAct::Plan { title } => {
            let title = check_title(&title, "PR の題")?;
            with_tasks(core, move |t| t.plan(&id2, &title)).await
        }
        TaskAct::Link { n, .. } => {
            let g = linked.context("PR を聞いていない")?;
            with_tasks(core, move |t| t.link(&id2, n, &g.url, g.state, g.head)).await
        }
        TaskAct::Drop { n } => with_tasks(core, move |t| t.drop_plan(&id2, n)).await,
        TaskAct::Answer { n, replace_with } => {
            let title = replace_with.map(|r| check_title(&r, "置き換え先の PR の題")).transpose()?;
            with_tasks(core, move |t| t.answer(&id2, n, title.as_deref())).await
        }
        TaskAct::Done => with_tasks(core, move |t| t.done(&id2)).await,
        TaskAct::Discard => {
            let t = open_task(core, id).await?;
            let left = leftovers_of(&t, remotes).await?;
            if left.is_empty() && t.stranded().is_empty() {
                bail!("タスク {id} の枠には、捨てる変更が無い");
            }
            let digest = settle_digest(&t, &left);
            with_tasks(core, move |t| t.discard(&id2, &digest)).await
        }
        TaskAct::FlowStart { .. } | TaskAct::FlowDone { .. } | TaskAct::FlowRetry | TaskAct::FlowStop => {
            let t = flow_act(core, &t, act).await?;
            kick_flow(core, t.id.clone());
            Ok(t)
        }
        TaskAct::Refresh | TaskAct::Clean => unreachable!(),
    }
}

/// ワークフローへの頼みを記録する(進めるのは `kick_flow`)
async fn flow_act(
    core: &Arc<Core>,
    t: &crate::task::TaskRec,
    act: crate::proto::TaskAct,
) -> Result<crate::task::TaskRec> {
    use crate::flow::{FlowEvent, FlowStatus, RunResult};
    use crate::proto::TaskAct;
    let id = t.id.clone();
    match act {
        TaskAct::FlowStart { name, def } => {
            let wf = crate::workflow::parse(&def).with_context(|| format!("ワークフロー {name} が使えない"))?;
            let not_yet = crate::flow::unsupported(&wf);
            if !not_yet.is_empty() {
                bail!(
                    "ワークフロー {name} には、まだ動かせない段がある: {}(今動かせるのは agent と、run の script だけ)",
                    not_yet.join("・")
                );
            }
            let ev = FlowEvent::Started { name, def, first: wf.steps[0].id.clone() };
            with_tasks(core, move |t| {
                t.flow(&id, |t| match &t.flow {
                    Some(f) if f.active() => {
                        bail!("タスク {} は、もうワークフロー {} を進めている(段 {})", t.id, f.name, f.at)
                    }
                    _ => Ok(Some(ev)),
                })
            })
            .await
        }
        TaskAct::FlowDone { run } => {
            let dir = PathBuf::from(&t.worktree);
            let head = tokio::task::spawn_blocking(move || clean_head(&dir)).await??.map_err(|why| {
                anyhow::anyhow!("今の worktree では、段を終えられない。直してから、もう一度頼む。{why}")
            })?;
            with_tasks(core, move |t| {
                t.flow(&id, |t| {
                    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
                    let wf = crate::workflow::parse(&f.def)?;
                    let agent = wf
                        .steps
                        .iter()
                        .any(|s| s.id == f.at && matches!(s.kind, crate::workflow::StepKind::Agent { .. }));
                    match f.status {
                        FlowStatus::Running { run: now } if agent && now == run => Ok(Some(FlowEvent::Ended {
                            n: run,
                            result: RunResult::Passed,
                            head: Some(head),
                            exit: None,
                            output: None,
                            note: None,
                            next: f.after(&wf, true),
                        })),
                        _ => bail!(
                            "{run} 番のエージェントの段の終わりを待っていない(今は段 {}。`garenne task show {}` で見る)",
                            f.at,
                            t.id
                        ),
                    }
                })
            })
            .await
        }
        TaskAct::FlowRetry => {
            let c = core.clone();
            with_tasks(core, move |t| {
                t.flow(&id, |t| {
                    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
                    if matches!(f.status, FlowStatus::Asking { .. }) {
                        return Ok(Some(FlowEvent::Retried));
                    }
                    // 記録を書けない・知らせられないで止まったもの(することが残っているのに、進める作業がいない)は、
                    // 続きから進める。`flows` の鍵は、ほかでは `tasks` より先に取るので、ここでは待たずに見る
                    if f.action().is_some() && c.flows.try_lock().is_ok_and(|w| !w.contains(&t.id)) {
                        return Ok(None);
                    }
                    bail!("やり直せるのは、止まって答えを待っているワークフローだけ")
                })
            })
            .await
        }
        TaskAct::FlowStop => {
            with_tasks(core, move |t| {
                t.flow(&id, |t| match &t.flow {
                    Some(f) if f.active() => Ok(Some(FlowEvent::Stopped)),
                    _ => bail!("進めているワークフローが無い"),
                })
            })
            .await
        }
        _ => unreachable!(),
    }
}

/// worktree の今の commit。どの commit の中身かを言えないとき(コミットしていない変更がある、rebase などの途中、
/// ブランチにいない)は、そのわけを Err に入れて返す。ブランチの名前は問わない(1つのタスクで PR を分けることがある)
fn clean_head(dir: &Path) -> Result<std::result::Result<String, String>> {
    let busy = crate::worktree::in_progress(dir);
    if !busy.is_empty() {
        return Ok(Err(format!("git の操作の途中({})", busy.join("・"))));
    }
    if crate::worktree::git(dir, &["branch", "--show-current"])?.is_empty() {
        return Ok(Err("どのブランチにもいない(detached HEAD)".into()));
    }
    // 人の設定(status.showUntrackedFiles)に左右されずに、新しいファイルも見る
    let dirty = crate::worktree::git(dir, &["status", "--porcelain", "--untracked-files=all"])?;
    if !dirty.is_empty() {
        let mut lines: Vec<&str> = dirty.lines().take(20).collect();
        if dirty.lines().count() > lines.len() {
            lines.push("…");
        }
        return Ok(Err(format!("コミットしていない変更がある:\n{}\n", lines.join("\n"))));
    }
    Ok(Ok(crate::worktree::git(dir, &["rev-parse", "HEAD"])?))
}

/// 流している段の出力を書くところ(データの置き場の中。終わったら `blob` に移す)
const STEP_TMP: &str = "blobs/tmp";

/// 1つの段のコマンドを待つ長さ
fn step_timeout() -> Duration {
    let ms = std::env::var("GARENNE_STEP_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(60 * 60 * 1000);
    Duration::from_millis(ms)
}

/// タスク `id` のワークフローを、待つところまで進める(もう進めている作業があれば、それに任せる)
fn kick_flow(core: &Arc<Core>, id: String) {
    let core = core.clone();
    tokio::spawn(async move {
        if !core.flows.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone()) {
            return;
        }
        loop {
            // 次にすることを決めるのと、することが無くて抜けるのを、`flows` の鍵の中で一度にする(出来事を書いた人は、
            // そのあとで `flows` を見るので、「まだ作業が動いている」と見て任せたのに、作業が見ずに抜けることが無い)
            let (c, i) = (core.clone(), id.clone());
            let next = tokio::task::spawn_blocking(move || {
                let mut flows = c.flows.lock().unwrap_or_else(|e| e.into_inner());
                // 終わろうとしている本体は、新しく始めない(次の本体が続きから進める)
                let next = if c.stopping.load(std::sync::atomic::Ordering::SeqCst) {
                    None
                } else {
                    let tasks = c.tasks.lock().unwrap_or_else(|e| e.into_inner());
                    tasks.get(&i).filter(|t| !t.closed).and_then(|t| Some((t.clone(), t.flow.as_ref()?.action()?)))
                };
                if next.is_none() {
                    flows.remove(&i);
                }
                next
            })
            .await;
            let Ok(Some((t, action))) = next else { return };
            let telling = action == crate::flow::Action::Tell;
            let failed = match flow_step(&core, &t, action).await {
                Ok(true) => continue,
                Ok(false) => None,
                Err(e) => Some(e),
            };
            if let Some(e) = failed {
                eprintln!("garenne: タスク {id} のワークフローを進められない: {e:#}");
                // 止まって聞く形にする(やめられていれば書かない)
                let (i, why) = (id.clone(), format!("段を進められない: {e:#}"));
                let asked = with_tasks(&core, move |t| {
                    t.flow(&i, |t| {
                        use crate::flow::FlowStatus::{Ready, Running};
                        let going = t.flow.as_ref().is_some_and(|f| matches!(f.status, Ready | Running { .. }));
                        Ok(going.then_some(crate::flow::FlowEvent::Asked { reason: why }))
                    })
                })
                .await;
                if !telling && asked.is_ok() {
                    continue;
                }
            }
            // 知らせる先がいないか、記録を書けない。様子が変わっていなければ抜けて、見張りの次の回か、
            // `garenne task flow retry` で続きから進める
            let (c, i) = (core.clone(), id.clone());
            let left = tokio::task::spawn_blocking(move || {
                let mut flows = c.flows.lock().unwrap_or_else(|e| e.into_inner());
                let tasks = c.tasks.lock().unwrap_or_else(|e| e.into_inner());
                let same = tasks.get(&i).is_none_or(|now| now.closed || now.flow == t.flow);
                if same {
                    flows.remove(&i);
                }
                same
            })
            .await;
            if left.unwrap_or(true) {
                return;
            }
        }
    });
}

/// 記録したプロセス(PID と立った時刻)が、もう動いていないか
fn proc_gone(pid: u32, start: u64) -> bool {
    if process_start(pid) != Some(start) {
        return true;
    }
    // 回収されていないだけなら、もう動いていない(コンテナなどで、親のいない子を回収するものがいないとき)
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit(')').next().is_some_and(|r| r.trim_start().starts_with('Z')))
}

/// プロセスグループ `pgid` に、動いているものが残っているか(回収を待つだけのものは数えない)
#[cfg(target_os = "macos")]
fn group_alive(pgid: u32) -> bool {
    // macOS は、回収を待つだけのものしかいなければ失敗を返す
    pgid > 1 && unsafe { libc::kill(-(pgid as i32), 0) } == 0
}

#[cfg(not(target_os = "macos"))]
fn group_alive(pgid: u32) -> bool {
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.filter_map(|e| std::fs::read_to_string(e.ok()?.path().join("stat")).ok()).any(|s| {
        // 名前(括弧の中)のあとは、様子・親の PID・プロセスグループの順
        let mut rest = s.rsplit(')').next().unwrap_or("").split_whitespace();
        !matches!(rest.next(), Some("Z") | Some("X") | None) && rest.nth(1).and_then(|g| g.parse().ok()) == Some(pgid)
    })
}

/// 前に流したコマンドが、子も含めていなくなるのを、少し待つ。いなくならなければ、残っているものの説明を返す
async fn command_left(p: &crate::flow::Proc) -> Option<String> {
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        // 前の本体がいなくなれば、見張り役がコマンドを止めて終わる
        let left = if !proc_gone(p.pid, p.start) {
            format!("見張り役の PID {}", p.pid)
        } else {
            let (pid, start) = p.cmd?;
            if !proc_gone(pid, start) {
                // 見張り役だけが先にいなくなった。頭が同じものだと確かめられるので、グループごと止める
                crate::runner::kill_group(pid);
            } else if process_start(pid).is_some_and(|s| s != start) || !group_alive(pid) {
                // 同じ番号の別のプロセスがいるなら、元のグループはもう無い(残っているあいだは、番号が使い回されない)
                return None;
            }
            // 頭がいなくなって子だけが残ったものは、流したものだと確かめきれないので、止めずに聞く
            format!("プロセスグループ {pid}。`ps -g {pid}` などで見て、要らなければ止める")
        };
        if tokio::time::Instant::now() >= until {
            return Some(left);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// 今の様子の知らせ(段の番・聞くこと・済んだこと)。`n` は、エージェントの段の番号
fn flow_notice(id: &str, f: &crate::flow::Flow, n: u32) -> (crate::proto::Kind, String) {
    use crate::flow::FlowStatus;
    use crate::proto::Kind;
    let (name, at, hint) = (&f.name, &f.at, log_hint(f, id));
    match &f.status {
        FlowStatus::Asking { reason, .. } => (
            Kind::Question,
            format!(
                "タスク {id} のワークフロー {name} が、段 {at} で止まった: {reason}。{hint}直したら(変更はコミットして)`garenne task flow retry --task {id}` で、この段からやり直す。やめるなら `garenne task flow stop --task {id}`。"
            ),
        ),
        FlowStatus::Ready | FlowStatus::Running { .. } => {
            let who = f.agent().map(|(r, t)| format!("、役 {}、重さ {}", r.name(), t.name())).unwrap_or_default();
            (
                Kind::Info,
                format!(
                    "タスク {id} のワークフロー {name}:段 {at} の番({n} 番{who})。{hint}終わったら、変更をコミットして `garenne task flow done {n} --task {id}` で次の段に進める。"
                ),
            )
        }
        FlowStatus::Done { .. } | FlowStatus::Stopped => {
            (Kind::Info, format!("タスク {id} のワークフロー {name} が、最後まで済んだ。"))
        }
    }
}

/// 番や質問を知らせた相手がいなくなっていたら、今の宛て先に知らせ直す
async fn retell_flow(core: &Arc<Core>, t: &crate::task::TaskRec) {
    let Some(f) = t.flow.as_ref().filter(|f| f.waiting()) else { return };
    let Some(to) = contact(core, t).await.filter(|to| f.told_to.as_ref() != Some(to)) else { return };
    let (kind, body) = flow_notice(&t.id, f, f.runs.last().map_or(0, |r| r.n));
    if !tell(core, t, &to, kind, body).await {
        return;
    }
    let (id, seen) = (t.id.clone(), f.clone());
    let told = with_tasks(core, move |t| {
        t.flow(&id, |t| Ok((t.flow.as_ref() == Some(&seen)).then_some(crate::flow::FlowEvent::Told { to })))
    });
    if let Err(e) = told.await {
        eprintln!("garenne: タスク {} のワークフローを知らせ直したことを書けない: {e:#}", t.id);
    }
}

/// ワークフローを1つ進める。知らせる先がいない・知らせられないので進めなかったら false
async fn flow_step(core: &Arc<Core>, t: &crate::task::TaskRec, action: crate::flow::Action) -> Result<bool> {
    use crate::flow::{Action, FlowEvent, FlowStatus, Next, RunResult};
    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
    let (id, dir) = (t.id.clone(), PathBuf::from(&t.worktree));
    // 様子を見たときから変わっていなければ書く(あいだにやめられていたら、書かない)
    let write = |ev: FlowEvent| {
        let (id, seen) = (id.clone(), f.clone());
        with_tasks(core, move |t| t.flow(&id, |t| Ok((t.flow.as_ref() == Some(&seen)).then_some(ev))))
    };
    match action {
        Action::Ask(reason) => write(FlowEvent::Asked { reason }).await.map(|_| true),
        Action::Tell => {
            let (kind, body) = flow_notice(&id, f, 0);
            // 知らせられなければ、知らせたことにしない(見張りの次の回に、もう一度知らせる)
            let Some(to) = contact(core, t).await else { return Ok(false) };
            if !tell(core, t, &to, kind, body).await {
                return Ok(false);
            }
            write(FlowEvent::Told { to }).await.map(|_| true)
        }
        Action::Agent => {
            let d = dir.clone();
            let head = tokio::task::spawn_blocking(move || crate::worktree::git(&d, &["rev-parse", "HEAD"])).await??;
            // 先に知らせてから記録する(知らせられなければ始めず、見張りの次の回に知らせる。あいだに本体が落ちたら、
            // もう一度知らせる。知らせないまま待つことが無いように)
            let n = f.next_run();
            let (kind, body) = flow_notice(&id, f, n);
            let Some(to) = contact(core, t).await else { return Ok(false) };
            if !tell(core, t, &to, kind, body).await {
                return Ok(false);
            }
            write(FlowEvent::Run { n, head, to: Some(to) }).await.map(|_| true)
        }
        Action::Script(argv) => {
            // 前の本体が流したコマンドが残っていれば、いなくなるのを待つ(同じ worktree で2つ動かさないように)
            if let Some(p) = &f.proc
                && let Some(left) = command_left(p).await
            {
                bail!("前に流したコマンドが残っている({left})");
            }
            let d = dir.clone();
            let head = match tokio::task::spawn_blocking(move || clean_head(&d)).await?? {
                Ok(h) => h,
                Err(why) => {
                    let reason = format!("今の worktree では、段を流せない。{why}");
                    return write(FlowEvent::Asked { reason }).await.map(|_| true);
                }
            };
            let n = f.next_run();
            let started = write(FlowEvent::Run { n, head: head.clone(), to: None }).await?;
            // 今も、この回を動かしているか(やめられた・タスクが終わったら、流しているコマンドを止める)
            let current = move |t: Option<&crate::task::TaskRec>| {
                t.is_some_and(|t| {
                    !t.closed && t.flow.as_ref().is_some_and(|f| f.status == FlowStatus::Running { run: n })
                })
            };
            if !current(Some(&started)) {
                return Ok(true);
            }
            let (c, id2) = (core.clone(), id.clone());
            let (ended, output) = tokio::task::spawn_blocking(move || -> Result<_> {
                let tmp = c.data_dir.join(STEP_TMP);
                garenne_pty::create_private_dir(&tmp)?;
                let file = tmp.join(format!("{id2}-{n}"));
                let mut cmd = std::process::Command::new(std::env::current_exe()?);
                cmd.arg("step-run")
                    .arg("--output")
                    .arg(&file)
                    .arg("--")
                    .args(&argv)
                    .current_dir(&dir)
                    .env("PWD", &dir)
                    .env(crate::task::TASK_ENV, &id2);
                let lock = || c.tasks.lock().unwrap_or_else(|e| e.into_inner());
                let ended = crate::runner::run(
                    cmd,
                    step_timeout(),
                    |pid, command| {
                        // 書けなくても流し続ける(本体が落ちれば見張り役が止める。次の本体が、それを待てないだけ)
                        let Some(start) = process_start(pid) else { return };
                        let cmd = command.and_then(|c| Some((c, process_start(c)?)));
                        let ev = FlowEvent::Proc { proc: crate::flow::Proc { pid, start, cmd } };
                        if let Err(e) = lock().flow(&id2, |t| Ok(current(Some(t)).then_some(ev))) {
                            eprintln!("garenne: タスク {id2} の段の PID を書けない: {e:#}");
                        }
                    },
                    || current(lock().get(&id2)),
                );
                let output = crate::blob::put_output(&c.data_dir, &file);
                let _ = std::fs::remove_file(&file);
                Ok((ended, output))
            })
            .await??;
            use crate::runner::Ended;
            let mut unstarted = false;
            let (passed, exit, note) = match ended {
                Ok(Ended::Cancelled) => return Ok(true),
                Ok(Ended::Exit(c)) => (c == 0, Some(c), None),
                Ok(Ended::Signal(s)) => (false, None, Some(format!("シグナル {s} で終わった"))),
                Ok(Ended::TimedOut) => {
                    (false, None, Some(format!("{} 秒で終わらないので止めた", step_timeout().as_secs_f32())))
                }
                Ok(Ended::TooMuchOutput) => (false, None, Some("出力が多すぎるので止めた".into())),
                Ok(Ended::NotStarted(why)) => {
                    unstarted = true;
                    (false, None, Some(why))
                }
                Err(e) => {
                    unstarted = true;
                    (false, None, Some(format!("{e:#}")))
                }
            };
            let (output, lost) = match output {
                Ok(o) => (Some(o), None),
                Err(e) => (None, Some(format!("出力を残せない: {e:#}"))),
            };
            let d = PathBuf::from(&t.worktree);
            // 流しているあいだに変わっていれば、記録した commit で通ったとは言えない
            let moved = match tokio::task::spawn_blocking(move || clean_head(&d)).await? {
                Ok(Ok(now)) if now == head => None,
                Ok(Ok(now)) => Some(format!("流しているあいだに head が {head} から {now} に進んだ")),
                Ok(Err(why)) => Some(format!("流しているあいだに worktree が変わった。{why}")),
                Err(e) => Some(format!("worktree の様子を確かめられない: {e:#}")),
            };
            let wf = crate::workflow::parse(&f.def)?;
            with_tasks(core, move |t| {
                t.flow(&id, |t| {
                    if !current(Some(t)) {
                        return Ok(None);
                    }
                    let f = t.flow.as_ref().context("ワークフローを進めていない")?;
                    let (result, next) = match moved {
                        // 流せないもの(コマンドが無い、など)は、直しに戻しても同じなので聞く
                        _ if unstarted => {
                            let why = note.as_deref().unwrap_or("");
                            let reason = format!("段 {} のコマンドを流せない: {why}", f.at);
                            (RunResult::Failed, Next::Ask { reason })
                        }
                        // 混ざった中身で落ちたのかもしれないので、落ちたときも数えずに聞く
                        Some(moved) => {
                            let how = if passed { "通った" } else { "落ちた" };
                            let reason = format!("段 {} のコマンドは{how}が、{moved}", f.at);
                            (RunResult::Void, Next::Ask { reason })
                        }
                        _ if passed => (RunResult::Passed, f.after(&wf, true)),
                        _ => (RunResult::Failed, f.after(&wf, false)),
                    };
                    let note = [note, lost].into_iter().flatten().collect::<Vec<_>>().join("。");
                    Ok(Some(FlowEvent::Ended {
                        n,
                        result,
                        head: None,
                        exit,
                        output,
                        note: (!note.is_empty()).then_some(note),
                        next,
                    }))
                })
            })
            .await
            .map(|_| true)
        }
    }
}

/// すぐ前の段が落ちていれば、その出力の見方
fn log_hint(f: &crate::flow::Flow, id: &str) -> String {
    use crate::flow::RunResult::{Failed, Void};
    match f.runs.iter().rev().find(|r| r.result.is_some()) {
        Some(r) if r.result == Some(Failed) || (r.result == Some(Void) && r.exit != Some(0)) => {
            let why = r.exit.map(|c| format!("終了コード {c}")).or(r.note.clone()).unwrap_or_default();
            format!(
                "前に流した段 {} が落ちた({why})。出力は `garenne task flow log {} --task {id}` で見る。",
                r.step, r.n
            )
        }
        _ => String::new(),
    }
}

/// 片付けがセッションを止めたあとに断るときに添える
fn after_stop(id: &str) -> String {
    format!(
        "タスク {id} のセッションは止めたが、片付けは済んでいない(タスクは開いたまま)。様子を見て、もう一度 `garenne task clean {id}` を頼めば、続きから片付ける"
    )
}

/// 捨ててよいの答えに結び付ける印:枠の様子と、マージされずに閉じて取りやめた PR
fn settle_digest(t: &crate::task::TaskRec, left: &crate::worktree::Leftovers) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(left.digest.as_bytes());
    for p in t.stranded() {
        h.update(format!("\n{} {}", p.n, p.url.as_deref().unwrap_or("")).as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// タスクの変更を見る場所(枠が消えていれば元のチェックアウト)と、マージされた PR の (番号, head)
fn leftover_inputs(t: &crate::task::TaskRec) -> (std::path::PathBuf, bool, Vec<(u64, String)>) {
    let slot = std::path::PathBuf::from(&t.worktree);
    let worktree = slot.is_dir();
    let dir = if worktree { slot } else { std::path::PathBuf::from(&t.repo) };
    let merged = t
        .prs
        .iter()
        .filter(|p| p.state == crate::task::PrState::Merged)
        .filter_map(|p| {
            let n = p.url.as_deref()?.rsplit('/').next()?.parse().ok()?;
            Some((n, p.head.clone()?))
        })
        .collect();
    (dir, worktree, merged)
}

/// origin を取り直す(消えたブランチの参照を落とし、マージされた PR の head を取ってくる)。ネットワークに
/// 出るので、枠の鍵の外で呼ぶ
async fn sync_of(t: &crate::task::TaskRec) -> Result<crate::worktree::Synced> {
    let (dir, _, merged) = leftover_inputs(t);
    Ok(tokio::task::spawn_blocking(move || crate::worktree::sync_origin(&dir, &merged)).await?)
}

/// タスクの枠に残った変更。枠が消えていれば、元のチェックアウトでタスクのブランチだけを見る。origin の
/// ブランチは、`remotes` のときだけ届いた先に数える(`sync_of` で決める)
async fn leftovers_of(t: &crate::task::TaskRec, remotes: bool) -> Result<crate::worktree::Leftovers> {
    let (dir, worktree, merged) = leftover_inputs(t);
    let (branch, start) = (t.branch.clone(), t.start.clone());
    tokio::task::spawn_blocking(move || {
        let heads: Vec<&str> = merged.iter().map(|(_, h)| h.as_str()).collect();
        crate::worktree::leftovers(&dir, worktree, &branch, &start, &heads, remotes)
    })
    .await?
}

/// 片付ける(`spec/task_cleanup.qnt` の clean)。PR の状態を聞き直し、片付けの条件と残った変更を確かめてから、
/// タスクのセッションを止め、もう一度残った変更を確かめて、ブランチを消して枠を空け、タスクを終わりにする。
/// 断りうる確かめは、できるだけセッションを止める前にする(断ったときに、リードのいないタスクを残さないように)。
/// 止めたあとに断るときは、そう伝える。頼んだのがタスクの中のセッションなら、答えを返したあとに止める
async fn clean_task(core: &Arc<Core>, id: &str, from: Option<String>, auto: bool) -> Result<crate::task::TaskRec> {
    // ネットワークに出る聞き直しと取り直しは、枠の鍵の外でする。見張りが頼むときは、どちらかに失敗したら
    // 一時の失敗として断る(origin のブランチを数えられないまま、届いた commit を残った変更として聞かないように)
    let t = match refresh_prs(core, id).await {
        Err(e) if auto => return Err(Transient(GH_UNREACHABLE, format!("{e:#}")).into()),
        r => r?,
    };
    let synced = sync_of(&t).await?;
    if auto && !synced.remotes {
        return Err(Transient("origin から取ってこられない", String::new()).into());
    }
    if auto && !synced.missing.is_empty() {
        let n: Vec<String> = synced.missing.iter().map(|n| format!("PR {n}")).collect();
        return Err(Transient("マージされた PR の head を取ってこられない", n.join("・")).into());
    }
    let remotes = synced.remotes;
    let slots = core.slots.lock().await;
    let t = open_task(core, id).await?;
    let blockers = t.blockers();
    if !blockers.is_empty() {
        bail!("タスク {id} はまだ片付けられない:\n- {}", blockers.join("\n- "));
    }
    // やめたばかりのワークフローのコマンドが止まるのを待つ(枠の鍵を持っているので、新しくは始まらない)
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    let working = || core.flows.lock().unwrap_or_else(|e| e.into_inner()).contains(id);
    while working() && tokio::time::Instant::now() < until {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let left_over = match t.flow.as_ref().and_then(|f| f.proc.as_ref()) {
        Some(p) => command_left(p).await,
        None => None,
    };
    if working() || left_over.is_some() {
        const WHY: &str = "ワークフローのコマンドが、まだ止まっていない";
        let left = left_over.map(|l| format!("({l})")).unwrap_or_default();
        if auto {
            return Err(Transient(WHY, left).into());
        }
        bail!("タスク {id} の{WHY}{left}。少し待って、もう一度頼む");
    }
    let left = leftovers_of(&t, remotes).await?;
    let stranded = t.stranded();
    let discard = !left.is_empty() || !stranded.is_empty();
    let digest = settle_digest(&t, &left);
    if discard && t.discarded.as_deref() != Some(digest.as_str()) {
        let mut why = Vec::new();
        for d in &left.dirty {
            why.push(format!("変更: {d}"));
        }
        for c in &left.unpushed {
            why.push(format!("どこにも届いていない commit: {c}"));
        }
        for p in &stranded {
            why.push(format!("マージされずに閉じて取りやめた PR {}: {}", p.n, p.url.as_deref().unwrap_or("-")));
        }
        bail!(
            "タスク {id} の枠({})に、マージされていない変更が残っている:\n- {}\n捨ててよければ `garenne task discard {id}` のあと、もう一度片付けを頼む",
            t.worktree,
            why.join("\n- ")
        );
    }
    // タスクのセッションのうち、動いているもの。ペインのものは本体から止めないので、止めてもらう
    let recs: Vec<crate::session::SessionRec> = {
        let ids = t.sessions.clone();
        with_sessions(core, move |s, _| Ok(ids.iter().filter_map(|i| s.get(i).cloned()).collect())).await?
    };
    let mut running = Vec::new();
    for r in recs {
        if r.stopped || matches!(agent_running(core, &r).await, Ok(false)) {
            continue;
        }
        if r.pane {
            bail!("{} はシェルのペインで動いているので、本体からは止めない。ペインで止めてから片付けを頼む", r.id);
        }
        running.push(r.id);
    }
    // ほかに、枠の中で動いているセッションがあれば空けない(人がそこで立てたものなど)
    let slot = std::path::PathBuf::from(&t.worktree);
    let slot_c = std::fs::canonicalize(&slot).unwrap_or_else(|_| slot.clone());
    let near: Vec<crate::session::SessionRec> = {
        let (slot, slot_c, mine) = (slot.clone(), slot_c.clone(), t.sessions.clone());
        with_sessions(core, move |s, _| {
            Ok(s.all()
                .filter(|r| {
                    !r.stopped
                        && !mine.contains(&r.id)
                        && (Path::new(&r.cwd).starts_with(&slot) || Path::new(&r.cwd).starts_with(&slot_c))
                })
                .cloned()
                .collect())
        })
        .await?
    };
    for r in near {
        if !matches!(agent_running(core, &r).await, Ok(false)) {
            bail!("枠 {} の中で、ほかのセッション {} が動いている。止めてから片付けを頼む", t.worktree, r.id);
        }
    }
    // 見張りが頼んだときは、止める直前にもう一度、タスクのセッションが待っているかを確かめる(聞き直しのあいだに
    // 動き出したセッションを、作業の途中で止めないように)
    if auto && task_busy(core, &t).await {
        return Err(Transient("タスクのセッションが動いている", String::new()).into());
    }
    // 止める(リードは、頼んだセッションでなければ最後。途中で断っても、リードのいないタスクを残さないように。
    // 頼んだセッションは、答えを返したあと)
    running.sort_by_key(|r| t.lead.as_deref() == Some(r.as_str()));
    let mut later = None;
    let mut stopped_any = false;
    for r in running {
        if from.as_deref() == Some(r.as_str()) {
            later = Some(r);
            continue;
        }
        // 見張りが頼んだときは、止める直前にもう一度確かめる(ほかのセッションを止めているあいだに動き出した
        // セッションを、作業の途中で止めないように)。まだどれも止めていなければ、次の見張りに回すだけ
        if auto && session_busy(core, &r).await {
            if !stopped_any {
                return Err(Transient("タスクのセッションが動いている", String::new()).into());
            }
            return Err(
                anyhow::anyhow!("タスクのセッション {r} が動き出したので、止めずにおいた").context(after_stop(id))
            );
        }
        Box::pin(sessions_op(core, Op::Stop { id: r.clone() }, None))
            .await
            .with_context(|| format!("タスクのセッション {r} を止められない"))
            .with_context(|| after_stop(id))?;
        stopped_any = true;
    }
    // 止めるまでのあいだに増えた変更を、答えの無いまま捨てない
    let freed = async {
        let again = leftovers_of(&t, remotes).await?;
        if again.digest != left.digest {
            bail!("枠が、片付けの途中で変わった(セッションを止めるまでに書かれた)");
        }
        if slot.is_dir() {
            let branch = t.branch.clone();
            tokio::task::spawn_blocking(move || crate::worktree::free_slot(&slot, &branch, discard)).await??;
        } else {
            let (top, branch) = (std::path::PathBuf::from(&t.repo), t.branch.clone());
            tokio::task::spawn_blocking(move || crate::worktree::drop_branch(&top, &branch)).await??;
        }
        anyhow::Ok(())
    };
    freed.await.with_context(|| after_stop(id))?;
    let id2 = id.to_string();
    let rec = with_tasks(core, move |t| t.close(&id2, "片付けた")).await?;
    drop(slots);
    if let Some(me) = later {
        // 答えが呼び手に届いてから止める
        let c = core.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if let Err(e) = Box::pin(sessions_op(&c, Op::Stop { id: me.clone() }, None)).await {
                eprintln!("garenne: 片付けたタスクのセッション {me} を止められない: {e:#}");
            }
        });
    }
    Ok(rec)
}

/// タスクを見張る間(`GARENNE_TASK_POLL_MS`。既定は 5 分、0 なら見張らない)
fn task_poll_interval() -> Option<Duration> {
    let ms = match std::env::var("GARENNE_TASK_POLL_MS") {
        Ok(v) => match v.trim().parse::<u64>() {
            Ok(n) => n,
            Err(_) => {
                eprintln!("garenne: GARENNE_TASK_POLL_MS が数でない({v:?})。既定の 5 分にする");
                300_000
            }
        },
        Err(_) => 300_000,
    };
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// 見張りが知らせたこと(同じことを何度も知らせないように)。(種類, タスク, PR の番号) から、知らせた中身へ
type Told = std::collections::HashMap<(&'static str, String, u32), String>;

/// 開いているタスクを `every` ごとに見張る:結び付いた PR の状態を GitHub に聞き直し、マージされずに閉じた
/// PR があれば、置き換えるか取りやめるかをリード(いなければ窓口)に聞き、片付けの条件が揃えば片付ける
/// (設計の文書の「3.」の「束ね役を本体にした理由」)
async fn watch_tasks(core: Arc<Core>, every: Duration) {
    let mut told = Told::new();
    loop {
        tokio::time::sleep(every).await;
        // することが残っているのに止まっているワークフロー(知らせる先がいなかった、記録を書けなかった)を進め、
        // 知らせた相手がいなくなったものは、知らせ直す
        let flows = with_tasks(&core, |t| {
            Ok(t.all()
                .filter(|t| !t.closed && t.flow.as_ref().is_some_and(|f| f.active() || f.action().is_some()))
                .cloned()
                .collect::<Vec<_>>())
        });
        for t in flows.await.unwrap_or_default() {
            if t.flow.as_ref().is_some_and(|f| f.action().is_some()) {
                kick_flow(&core, t.id);
            } else {
                retell_flow(&core, &t).await;
            }
        }
        let open = match with_tasks(&core, |t| {
            Ok(t.all().filter(|t| !t.closed && (!t.prs.is_empty() || t.done)).cloned().collect::<Vec<_>>())
        })
        .await
        {
            Ok(v) => v,
            // 読めなかった回は飛ばす(覚えを捨てて、同じことを知らせ直さないように)
            Err(e) => {
                eprintln!("garenne: タスクの記録を読めないので、この見張りは飛ばす: {e:#}");
                continue;
            }
        };
        // 終わったタスクの覚えは捨てる
        told.retain(|(_, id, _), _| open.iter().any(|t| &t.id == id));
        for t in open {
            watch_task(&core, t, &mut told).await;
        }
    }
}

async fn watch_task(core: &Arc<Core>, t: crate::task::TaskRec, told: &mut Told) {
    use crate::proto::Kind;
    use crate::task::PrState;
    let id = t.id.clone();
    let linked = t.prs.iter().any(|p| matches!(p.state, PrState::Open | PrState::Closed) && p.url.is_some());
    let mut failed = false;
    let t = if linked {
        match refresh_some(core, &id).await {
            Ok((r, errs)) => {
                // 聞けないのは、記録にだけ1度残す(gh の認証が切れた、など。直れば続きから見張る)
                let key = ("refresh", id.clone(), 0);
                if errs.is_empty() {
                    told.remove(&key);
                } else {
                    failed = true;
                    let msg = errs.join("; ");
                    if told.get(&key) != Some(&msg) {
                        eprintln!("garenne: タスク {id} の PR の状態を GitHub に聞けない: {msg}");
                        told.insert(key, msg);
                    }
                }
                r
            }
            Err(e) => {
                eprintln!("garenne: タスク {id} を見張れない: {e:#}");
                return;
            }
        }
    } else {
        t
    };
    if t.closed {
        return;
    }
    // 閉じたままでなくなった PR(答えた・開き直された)の覚えは捨てる(また閉じたら、聞き直す)
    told.retain(|(k, i, n), _| {
        !(*k == "closed" && i == &id && !t.prs.iter().any(|p| p.n == *n && p.state == PrState::Closed))
    });
    let closed: Vec<_> = t.prs.iter().filter(|p| p.state == PrState::Closed).collect();
    let to = if closed.is_empty() && !t.blockers().is_empty() { None } else { contact(core, &t).await };
    for p in closed {
        // 知らせた相手が今の宛て先なら、知らせ直さない(相手が答えずに終わったら、今の宛て先に知らせ直す)
        let key = ("closed", id.clone(), p.n);
        let Some(to) = &to else { break };
        if told.get(&key) == Some(to) {
            continue;
        }
        let n = p.n;
        let body = format!(
            "タスク {id}「{}」の PR {n}({})が、マージされずに閉じた。置き換えるなら `garenne task pr answer {n} --task {id} --replace-with <題>`、取りやめるなら `garenne task pr answer {n} --task {id} --cancel` で答える。答えるまで、タスクは片付けない。",
            t.title,
            p.url.as_deref().unwrap_or("-")
        );
        if tell(core, &t, to, Kind::Question, body).await {
            told.insert(key, to.clone());
        }
    }
    // 聞けなかった PR があるうちは、片付けない(片付けの中でも聞き直して断るので、知らせが重ならないように)
    // 見送りの数は、続けて見送ったときだけ数える(片付けを試さなかった見張りで、数え直す)
    // GitHub に聞けないあいだも、見送りとして数える(gh の認証が切れたままでも、黙って止まり続けないように)
    if failed {
        let why = told.get(&("refresh", id.clone(), 0)).cloned().unwrap_or_default();
        let to = match to {
            Some(t) => Some(t),
            None => contact(core, &t).await,
        };
        put_off(core, &t, told, to.as_deref(), GH_UNREACHABLE, &why).await;
        return;
    }
    if !t.blockers().is_empty() {
        reset_put_off(told, &id);
        // ほかは片付けられるのに、ワークフローが待ったままなら知らせる(`flow done` の打ち忘れなどで、黙って枠を
        // 持ち続けないように)。同じ相手には、同じ段について1度だけ
        let ready = t.pr_blockers().is_empty() && (t.done || t.prs.iter().any(|p| p.url.is_some()));
        if ready
            && let Some(f) = t.flow.as_ref().filter(|f| f.waiting())
            && let Some(to) = contact(core, &t).await
        {
            let key = ("flow", id.clone(), 0);
            let mark = format!("{to}\n{}\n{}", f.at, f.next_run());
            let body = format!(
                "タスク {id}「{}」はほかに片付けられない理由が無いが、ワークフロー {} が段 {} で待っているので、片付けない。続けるなら `garenne task show {id}` で様子を見て進め、もう要らなければ `garenne task flow stop --task {id}` でやめる(やめたら、本体が片付ける)。",
                t.title, f.name, f.at
            );
            if told.get(&key) != Some(&mark) && tell(core, &t, &to, Kind::Info, body).await {
                told.insert(key, mark);
            }
        }
        return;
    }
    // 本体が自分で片付けるのは、完了と決めたタスクか、PR を1つでも作ったタスクだけ(予定を取りやめただけの
    // タスクは、計画を考え直している途中かもしれないので、リードか人が片付けを頼む)
    if !t.done && !t.prs.iter().any(|p| p.url.is_some()) {
        reset_put_off(told, &id);
        return;
    }
    // 子のタスクが開いているあいだは片付けない(子のタスクの報告は、このタスクのリードに届くので)
    let id2 = id.clone();
    let children = with_tasks(core, move |ts| {
        Ok(ts.all().filter(|c| !c.closed && c.parent.as_deref() == Some(id2.as_str())).count())
    })
    .await
    .unwrap_or(1);
    if children > 0 {
        put_off(core, &t, told, to.as_deref(), "子のタスクが開いている", "").await;
        return;
    }
    // タスクのセッションが動いているあいだ(待っていない)は片付けない(終わりの報告などを、途中で切らないように)
    if task_busy(core, &t).await {
        put_off(core, &t, told, to.as_deref(), "タスクのセッションが動いている", "").await;
        return;
    }
    match clean_task(core, &id, None, true).await {
        Ok(rec) => {
            told.retain(|(_, i, _), _| i != &id);
            // 窓口に知らせる(リードは片付けで止めたので)。窓口がいなければ、記録(`garenne task list`)に残るだけ
            if let Ok(desk) = holder_of(core, crate::session::Role::Desk).await {
                let body = format!("タスク {id}「{}」を、本体が片付けた。枠 {} は空いた。", rec.title, rec.worktree);
                if let Err(e) = core_notify(core, desk, Kind::Info, body).await {
                    eprintln!("garenne: タスク {id} を片付けたことを、窓口に知らせられない: {e:#}");
                }
            }
        }
        Err(e) => {
            // 一時のこと(GitHub や origin に届かない、リードが動いている)は、記録に残して次の見張りでやり直す
            if let Some(tr) = e.downcast_ref::<Transient>() {
                put_off(core, &t, told, to.as_deref(), tr.0, &tr.1).await;
                return;
            }
            reset_put_off(told, &id);
            // ほかの頼みが先に片付けたなら、何も言わない
            let id2 = id.clone();
            if with_tasks(core, move |t| Ok(t.get(&id2).is_none_or(|r| r.closed))).await.unwrap_or(false) {
                return;
            }
            // 片付けられない理由(残った変更など)は、中身か宛て先が変わったときだけ知らせる
            let msg = format!("{e:#}");
            let key = ("clean", id.clone(), 0);
            // 宛て先は選び直す(片付けが止めたリードに送らないように)
            let to = contact(core, &t).await;
            let Some(to) = &to else {
                eprintln!("garenne: タスク {id} を片付けられないが、知らせる先(リードか窓口)が無い: {msg}");
                return;
            };
            let mark = format!("{to}\n{msg}");
            if told.get(&key) == Some(&mark) {
                return;
            }
            let body = format!(
                "タスク {id}「{}」の PR がどれも片付けられる状態になったので、本体が片付けようとしたが、できなかった:\n{msg}",
                t.title
            );
            if tell(core, &t, to, Kind::Question, body).await {
                told.insert(key, mark);
            }
        }
    }
}

/// 見張りの片付けを、次の見張りに回すわけ(GitHub や origin に届かない、リードが動いている)
#[derive(Debug)]
/// (わけの種類, 細かいこと)。数えるのは種類で(エラーの文が毎回違っても、続けて見送ったと数えるように)
struct Transient(&'static str, String);

impl std::fmt::Display for Transient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.1.is_empty() { f.write_str(self.0) } else { write!(f, "{}: {}", self.0, self.1) }
    }
}

impl std::error::Error for Transient {}

/// タスクの中のセッション(リードを含む)のどれかが動いていて、待って(idle)いないか
async fn task_busy(core: &Arc<Core>, t: &crate::task::TaskRec) -> bool {
    for id in &t.sessions {
        if session_busy(core, id).await {
            return true;
        }
    }
    false
}

/// セッション `id` が動いていて、待って(idle)いないか。まだ読んでいない知らせがあれば、動いているとみなす。
/// 待っていると分からなければ(状態が届いていない、持ち手に聞けない、記録が読めない)も、動いているとみなす(作業中のリードを止めないように)。状態は、本体の写しでなく
/// 持ち手に直に聞く(写しは、エージェントの状態の変わり目に遅れることがあるので)
async fn session_busy(core: &Arc<Core>, id: &str) -> bool {
    let l = id.to_string();
    let r = match with_sessions(core, move |s, _| Ok(s.get(&l).cloned())).await {
        Ok(Some(r)) => r,
        Ok(None) => return false,
        Err(_) => return true,
    };
    if r.stopped {
        return false;
    }
    match agent_running(core, &r).await {
        Ok(false) => return false,
        Ok(true) => {}
        Err(_) => return true,
    }
    // まだ読んでいない知らせ(本体が見張りで送ったものを除く)があれば、これから動く(頼みを読まずに止めない
    // ように。本体の知らせを数えると、ほかの人が答えたあと読まれずに残ったものが、片付けを止め続けるので)
    let (c, id) = (core.clone(), r.id.clone());
    match tokio::task::spawn_blocking(move || c.lock().peek_unread(&id)).await {
        Ok(Ok((unread, _))) if unread.iter().all(|n| n.from == crate::TASK_SENDER) => {}
        _ => return true,
    }
    match ask_pty(&r.pty_sock).await {
        None => true,
        Some(list) => {
            list.into_iter().find(|i| i.id == r.pty).and_then(|i| i.status).is_none_or(|st| st.state != "idle")
        }
    }
}

/// 見張りの見送りの数え(数・知らせた覚え・わけの種類)を捨てる(続けて見送ったときだけ数えるように)
fn reset_put_off(told: &mut Told, id: &str) {
    told.remove(&("later", id.to_string(), 0));
    told.remove(&("later", id.to_string(), 1));
    told.remove(&("refresh", id.to_string(), 2));
}

/// 見送りのわけ:GitHub に PR の状態を聞けない
const GH_UNREACHABLE: &str = "GitHub に PR の状態を聞けない";

/// 見張りが片付けを続けて見送ったら知らせる回数
const PUT_OFF_TELL: u32 = 3;

/// 見張りが片付けを次に回す。理由が変わったら記録に残して数え直し、同じ理由で続けて `PUT_OFF_TELL` 回見送ったら、
/// 窓口(いなければリード)に1度だけ知らせる(状態を知らせないリードや、取ってこられない PR の head で、黙って止まり続けないように)
async fn put_off(
    core: &Arc<Core>,
    t: &crate::task::TaskRec,
    told: &mut Told,
    to: Option<&str>,
    kind: &str,
    detail: &str,
) {
    let id = &t.id;
    let why = if detail.is_empty() { kind.to_string() } else { format!("{kind}: {detail}") };
    // 種類が変われば、数え直す(新しい種類も、続けば知らせる)。細かいことが変わったら、記録にだけ残す
    let kind_key = ("refresh", id.clone(), 2);
    let key = ("refresh", id.clone(), 1);
    let count_key = ("later", id.clone(), 0);
    let told_key = ("later", id.clone(), 1);
    if told.get(&key) != Some(&why) {
        eprintln!("garenne: タスク {id} の片付けを、次の見張りに回す: {why}");
        told.insert(key, why.clone());
    }
    if told.get(&kind_key).map(String::as_str) != Some(kind) {
        told.insert(kind_key, kind.to_string());
        told.remove(&count_key);
        told.remove(&told_key);
    }
    let n = told.get(&count_key).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) + 1;
    told.insert(count_key, n.to_string());
    if n < PUT_OFF_TELL || told.contains_key(&told_key) {
        return;
    }
    // 窓口に知らせる(見送りのわけがリードのことでも、動ける人に届くように)。窓口がいなければ、リードに
    let to = match holder_of(core, crate::session::Role::Desk).await {
        Ok(d) => d,
        Err(_) => match to {
            Some(t) => t.to_string(),
            None => return,
        },
    };
    // GitHub に聞けないときは、片付けられる状態かも分からないので、片付けは勧めない
    let body = if kind == GH_UNREACHABLE {
        format!(
            "タスク {id}「{}」の見張りで、本体は {n} 回続けて GitHub に PR の状態を聞けなかった({why})。gh の認証やネットワークを確かめる。",
            t.title
        )
    } else {
        format!(
            "タスク {id}「{}」の見張りで、本体は {n} 回続けて片付けを見送った({why})。様子を見て、片付けてよければ `garenne task clean {id}` を頼む。",
            t.title
        )
    };
    // 知らせられたときだけ、知らせたと覚える(届かなければ、次の見張りで知らせ直す)
    if tell(core, t, &to, crate::proto::Kind::Info, body).await {
        told.insert(told_key, String::new());
    }
}

/// タスクのことを知らせる先:タスクのリード(今もリードの役で、動いているもの)、いなければ窓口
async fn contact(core: &Arc<Core>, t: &crate::task::TaskRec) -> Option<String> {
    if let Some(l) = contact_lead(core, t).await {
        return Some(l);
    }
    let desk = holder_of(core, crate::session::Role::Desk).await.ok();
    if desk.is_none() {
        eprintln!("garenne: タスク {} のことを知らせる先(リードか窓口)が無い", t.id);
    }
    desk
}

/// タスクのことを `to` に知らせる。知らせられたか
async fn tell(core: &Arc<Core>, t: &crate::task::TaskRec, to: &str, kind: crate::proto::Kind, body: String) -> bool {
    match core_notify(core, to.to_string(), kind, body).await {
        Ok(()) => true,
        Err(e) => {
            eprintln!("garenne: タスク {} のことを {to} に知らせられない: {e:#}", t.id);
            false
        }
    }
}

/// 本体から知らせを置く(送り手は `TASK_SENDER`)
async fn core_notify(core: &Arc<Core>, to: String, kind: crate::proto::Kind, body: String) -> Result<()> {
    let c = core.clone();
    let req = Request {
        v: proto::VERSION,
        from: Some(crate::TASK_SENDER.into()),
        data: None,
        op: Op::Notify { to, kind, body },
    };
    tokio::task::spawn_blocking(move || answer(&c, req)).await??;
    Ok(())
}

/// タスクの記録を読み直す。あわせて、リードのいないまま開いているタスク(立てる途中で本体が止まったもの)と、
/// 入れ直す候補のリード(枠の中でリードの役のまま止まっていない、タスクを作ったあとに立ったもののうち、いちばん
/// 新しいもの)を返す。候補が動いているかは、本体が立ち上がってから `settle_tasks` で聞く
type Stale = Vec<(String, Option<crate::session::SessionRec>, bool)>;

fn load_tasks(data: &Path, sessions: &Arc<Mutex<crate::session::Sessions>>) -> Result<(crate::task::Tasks, Stale)> {
    let tasks = crate::task::Tasks::load(data)?;
    let s = sessions.lock().unwrap_or_else(|e| e.into_inner());
    // リードがいない・リードの記録が無い(入れてから立てるまでに本体が止まった、記録が読めない)タスクは、本体が
    // 立ち上がってから、入れ直すか終わりにするかを決める。記録の無いセッションは、タスクから出さない(読めない
    // だけかもしれないので。その ID は、新しいセッションに使い回さない)
    let stale = tasks
        .all()
        .filter(|t| !t.closed && t.lead.as_ref().is_none_or(|l| s.get(l).is_none()))
        .map(|t| {
            let lead = s
                .all()
                .filter(|r| {
                    !r.stopped
                        && r.role == Some(crate::session::Role::Lead)
                        && r.cwd == t.worktree
                        && r.started_ms >= t.created_ms
                })
                .max_by_key(|r| r.started_ms)
                .cloned();
            // 終わりにしてよいのは、PR の予定もワークフローも決定も完了の印も無く、記録のあるセッションがリードのほかにいないもの
            // (枠に手が付いていないかは、本体が立ち上がってから git で確かめる)
            let fresh = t.prs.is_empty()
                && t.flow.is_none()
                && t.decisions.is_empty()
                && !t.done
                && t.sessions.iter().all(|m| t.lead.as_deref() == Some(m.as_str()) || s.get(m).is_none());
            (t.id.clone(), lead, fresh)
        })
        .collect();
    Ok((tasks, stale))
}

/// リードのいない(記録の無い)開いているタスクを直す:候補のリードが動いていれば入れ直す。無い・終わっていれば、
/// 立てる途中で止まったと確かに言えるもの(PR の予定も決定も完了の印も無く、枠に手が付いていない)だけタスクを終わりに
/// し、ほかはリードのいないまま開いておく(聞けないときは、動いているとみなして入れ直す)
async fn settle_tasks(core: &Arc<Core>, stale: Stale) {
    for (id, lead, fresh) in stale {
        let live = match &lead {
            Some(r) => !matches!(agent_running(core, r).await, Ok(false)),
            None => false,
        };
        let id2 = id.clone();
        let candidate = lead.filter(|_| live);
        let untouched = if candidate.is_none() && fresh {
            match with_tasks(core, move |t| Ok(t.get(&id2).map(|x| (x.worktree.clone(), x.start.clone())))).await {
                Ok(Some((w, st))) => {
                    tokio::task::spawn_blocking(move || crate::worktree::untouched(Path::new(&w), &st))
                        .await
                        .unwrap_or(false)
                }
                _ => false,
            }
        } else {
            false
        };
        let id2 = id.clone();
        let done = with_tasks(core, move |t| match candidate {
            Some(l) if t.of_session(&l.id).is_none() => t.join(&id2, &l.id, true).map(|_| ()),
            _ if untouched => t.close(&id2, "リードを立てる途中で本体が止まった").map(|_| ()),
            _ => {
                eprintln!("garenne: タスク {id2} のリードが見つからない。リードのいないまま開いておく");
                Ok(())
            }
        })
        .await;
        if let Err(e) = done {
            eprintln!("garenne: タスク {id} を直せない: {e:#}");
        }
    }
}

/// 押さえたタスクの ID を放す(立てられなかったとき)
async fn release_task(core: &Arc<Core>, id: &str) -> Result<()> {
    let id = id.to_string();
    with_tasks(core, move |t| {
        t.release(&id);
        Ok(())
    })
    .await
}

/// リードに渡す最初のプロンプト
fn lead_prompt(t: &crate::task::TaskRec) -> String {
    let mut p = format!("garenne のタスク {} のリードとして動く。\n\n題: {}\n", t.id, t.title);
    if let Some(b) = &t.body {
        p.push_str(&format!("\n{b}\n"));
    }
    p.push_str(&format!(
        "\n作業場所はこの worktree({})で、ブランチは {}({} から切った)。タスクの記録は `garenne task show {}` で読める。\n",
        t.worktree, t.branch, t.start, t.id
    ));
    p.push_str(
        "\n設計や進め方で決めたこと(人に確かめて決まったことも)は、`garenne decision add <要約> --body <理由>` で記録する。\
         迷ったら、前に決まったことを `garenne decision list --grep <語>` で引く(ほかのタスクの決定も引ける)。\n",
    );
    p.push_str(
        "\n実装を任せるなら、`garenne start claude --role implement <頼むこと>` で立てる。立てたセッションは、\
         このタスクに入る。役はあとから `garenne role <ID> implement` \
         で付け外しできる(このタスクの中のセッションだけ)。任せたセッションには、報告と質問を \
         `garenne notify --up --kind report` で送るよう頼む(このセッションに届く)。このセッションの報告と質問も、\
         `garenne notify --up` で上(親のタスクのリードか窓口)に送る。\n",
    );
    p.push_str(
        "\n出す PR は、計画を決めたら `garenne task pr plan <題>` で1つずつ予定に足し、作ったら \
         `garenne task pr link <予定の番号> <PR の番号か URL>` で結び付ける。PR を出さないタスクなら、終わったら \
         `garenne task done`。\n",
    );
    // 本体が見張るときだけ、本体が片付けると書く(見張らないなら、自分で片付ける)
    if task_poll_interval().is_some() {
        p.push_str(
            "予定の PR がどれもマージされたら(PR を出さないタスクは done のあと)、`garenne task clean` で片付ける\
             (このセッションも止まる)。頼み忘れても、このセッションが待っているときに本体が片付ける。マージされずに\
             閉じた PR や、片付けられない理由は、本体が知らせる。\n",
        );
    } else {
        p.push_str(
            "予定の PR がどれもマージされたら(PR を出さないタスクは done のあと)、`garenne task clean` で片付ける\
             (このセッションも止まる)。閉じた PR の状態は `garenne task refresh` で聞き直せる。\n",
        );
    }
    p
}

/// リード `me` が、セッション `id` の役を `role` にしてよいか:`me` が開いているタスクのリードで、`id` がその
/// タスクの中のセッション、変えるのは実装の役を付ける・外すことだけ
async fn lead_may_set_role(
    core: &Arc<Core>,
    me: &str,
    id: &str,
    role: Option<crate::session::Role>,
    theirs: Option<crate::session::Role>,
) -> Result<()> {
    use crate::session::Role;
    if !matches!(role, None | Some(Role::Implement)) {
        bail!("リードが付けられるのは実装の役だけ(レビューは `--role review` で立てる。リードと窓口は人が付ける)");
    }
    if !matches!(theirs, None | Some(Role::Implement)) {
        bail!("リードが変えられるのは、実装の役か役の無いセッションだけ");
    }
    let (me2, id2) = (me.to_string(), id.to_string());
    let ok = with_tasks(core, move |t| {
        Ok(t.of_session(&me2)
            .is_some_and(|task| task.lead.as_deref() == Some(me2.as_str()) && task.sessions.iter().any(|s| s == &id2)))
    })
    .await?;
    if !ok {
        bail!("リードが役を変えられるのは、自分のタスクの中のセッションだけ");
    }
    Ok(())
}

/// タスクの中から、リードの役に宛てた知らせの宛て先:`me` が入っている開いているタスクの、動いているリード。
/// リードが動いていなければ窓口。タスクに入っていない・`me` がリード自身なら None(役で探す)
async fn task_lead_of(core: &Arc<Core>, me: &str) -> Result<Option<String>> {
    let me2 = me.to_string();
    let task = with_tasks(core, move |t| Ok(t.of_session(&me2).cloned())).await?;
    // リード自身なら引かない(自分に送らないように。親のタスクのリードへは `--up`)
    let Some(task) = task.filter(|t| t.lead.as_deref() != Some(me)) else { return Ok(None) };
    // リードが動いていなければ窓口に(ほかのタスクのリードに届かないように)
    match contact_lead(core, &task).await {
        Some(l) => Ok(Some(l)),
        None => holder_of(core, crate::session::Role::Desk)
            .await
            .map(Some)
            .with_context(|| format!("タスク {} のリードが動いておらず、窓口も無い", task.id)),
    }
}

/// タスクのリードが、今もリードの役で動いていれば、その ID
async fn contact_lead(core: &Arc<Core>, t: &crate::task::TaskRec) -> Option<String> {
    let l = t.lead.clone()?;
    let l2 = l.clone();
    let r = with_sessions(core, move |s, _| Ok(s.get(&l2).cloned())).await.ok()??;
    (!r.stopped && r.role == Some(crate::session::Role::Lead) && !matches!(agent_running(core, &r).await, Ok(false)))
        .then_some(l)
}

/// 配達の表:セッション `me` の上(報告・質問の宛て先)。タスクの中のセッションならそのタスクのリード、タスクの
/// リードなら親のタスクのリード(親が無ければ窓口)、タスクの外なら窓口。宛て先のリードが動いていなければ窓口
async fn up_of(core: &Arc<Core>, me: &str) -> Result<String> {
    let me2 = me.to_string();
    let (task, parent) = with_tasks(core, move |t| {
        let task = t.of_session(&me2).cloned();
        let parent =
            task.as_ref().and_then(|x| x.parent.as_ref()).and_then(|p| t.get(p)).filter(|p| !p.closed).cloned();
        Ok((task, parent))
    })
    .await?;
    let above = match &task {
        Some(t) if t.lead.as_deref() != Some(me) => Some(t.clone()),
        Some(_) => parent,
        None => None,
    };
    if let Some(t) = above
        && let Some(l) = contact_lead(core, &t).await
    {
        return Ok(l);
    }
    holder_of(core, crate::session::Role::Desk).await.context("上に送る先(リードか窓口)が無い")
}

/// セッションを立てる・一覧する・止める
async fn sessions_op(core: &Arc<Core>, op: Op, from: Option<String>) -> Result<Response> {
    use crate::session::{self, Launch, SessionRec};
    use garenne_pty::proto::Op as PtyOp;
    let exe = std::env::current_exe()?;
    match op {
        Op::Start { agent, model, effort, prompt, cwd, env, cols, rows, role, no_role, for_task } => {
            if !Path::new(&cwd).is_absolute() || !Path::new(&cwd).is_dir() {
                bail!("作業フォルダが無い: {cwd}");
            }
            if role.is_some() && no_role {
                bail!("役を付けるのか付けないのかが、両方指してある");
            }
            // レビューの役は、読むだけの道具で立てる(対話のレビューは Claude Code だけ。Codex には、知らせの中身を
            // 渡す道が無いので)
            let read_only = role == Some(session::Role::Review);
            if read_only && agent != session::Agent::Claude {
                bail!("レビューの役で立てられるのは Claude Code だけ");
            }
            // 窓口は人が決める(エージェントが立てるセッションは、リードや実装の下で動くもの)
            if from.is_some() && role == Some(session::Role::Desk) {
                bail!("窓口は人が決める。エージェントの中からは、窓口のセッションを立てられない");
            }
            // 役を指さずに人が立てたもので、動いている窓口がまだ無ければ、窓口にする。動いていないと確かめた窓口を
            // 覚えておき、付けるときに、それ以外の窓口が増えていないかを確かめ直す(同時に立てたものが奪い合わないように)
            let mut dead_desks = std::collections::BTreeSet::new();
            let auto_desk = role.is_none() && !no_role && from.is_none();
            let role = if auto_desk {
                let desks: Vec<SessionRec> = with_sessions(core, |s, _| {
                    Ok(s.all().filter(|r| r.role == Some(session::Role::Desk)).cloned().collect())
                })
                .await?;
                let mut live = false;
                for d in &desks {
                    // 聞けないものは、動いているとみなす(窓口を勝手に移さないように)
                    if agent_running(core, d).await.unwrap_or(true) {
                        live = true;
                    } else {
                        dead_desks.insert(d.id.clone());
                    }
                }
                (!live).then_some(session::Role::Desk)
            } else {
                role
            };
            for v in [&model, &effort].into_iter().flatten() {
                if v.is_empty() || v.starts_with('-') || v.chars().any(|c| c.is_control()) {
                    bail!("モデルや effort に使えない: {v:?}");
                }
            }
            // Codex のキューは CODEX_HOME ごとにあり、声かけは本体の環境で積むので、違う所では立てない
            if agent == session::Agent::Codex {
                // 既定(`$HOME/.codex`)も含めて、実際に使う場所で比べる
                let home = session::codex_home;
                let mine = home(std::env::var("CODEX_HOME").ok(), std::env::var("HOME").ok());
                let theirs = home(env.get("CODEX_HOME").cloned(), env.get("HOME").cloned());
                if mine != theirs {
                    bail!(
                        "CODEX_HOME が本体({mine:?})と違う({theirs:?})。声かけが届かないので立てない。本体を同じ環境で立て直す"
                    );
                }
            }
            // 呼んだ人の PWD は、呼んだ人のフォルダを指しているので、作業フォルダに合わせる(PWD を読む道具が、
            // 違う所で動かないように)
            let mut env = env;
            env.insert("PWD".into(), cwd.clone());
            env.remove("OLDPWD");
            // タスクに入れるか:タスクのリードとして立てるならそのタスク(入れるのは TaskNew)、タスクのリードが
            // 立てるならリードのタスクに入れる。どちらでもなければ、呼んだ人のタスクの ID を持ち込まない
            let join = match &for_task {
                // タスクのリードとして立てる:立てる前にリードとして入れる(立ち上がってすぐのリードの頼みが、タスクの
                // リードのものとして扱われるように)
                Some(t) => {
                    env.insert(crate::task::TASK_ENV.into(), t.clone());
                    Some(t.clone())
                }
                None => {
                    // 今もリードの役のときだけ(役を外された元のリードが、タスクにセッションを足さないように)
                    let lead_task = match &from {
                        Some(me) => {
                            let me2 = me.clone();
                            let is_lead = with_sessions(core, move |s, _| {
                                Ok(s.get(&me2).and_then(|r| r.role) == Some(session::Role::Lead))
                            })
                            .await?;
                            let me = me.clone();
                            if is_lead {
                                with_tasks(core, move |t| {
                                    Ok(t.of_session(&me)
                                        .filter(|task| task.lead.as_deref() == Some(me.as_str()))
                                        .map(|task| task.id.clone()))
                                })
                                .await?
                            } else {
                                None
                            }
                        }
                        None => None,
                    };
                    match &lead_task {
                        Some(t) => env.insert(crate::task::TASK_ENV.into(), t.clone()),
                        None => env.remove(crate::task::TASK_ENV),
                    };
                    lead_task
                }
            };
            // リードが立ててタスクに入るセッションには、リードの役を付けない(リードは人がタスクを立てて付ける)
            if join.is_some() && for_task.is_none() && role == Some(session::Role::Lead) {
                bail!("タスクの中には、リードの役のセッションを立てられない。子のタスクは `garenne task new` で頼む");
            }
            let pty_bin = session::find_pty(&exe).context("PTY の持ち手(garenne-pty)が見つからない")?;
            let claude_mod = session::find_claude_mod(&exe);
            // ID を決めて、記録するまで予約する(同時に立てる頼みと、同じ ID を選ばないように)
            let pty_sock = garenne_pty::socket_path();
            let pty_sock_s = pty_sock.to_str().context("持ち手のソケットの場所が UTF-8 でない")?.to_string();
            // タスクに入っている(入っていた)ID は使わない(記録の無いままタスクに残った ID を、別のセッションが
            // 受け継がないように)
            let members = with_tasks(core, |t| Ok(t.members())).await?;
            let inbox_dir = core.data_dir.join("inbox");
            let id = with_sessions(core, move |s, _| {
                s.mint_id(agent, |id| members.contains(id) || inbox_dir.join(format!("{id}.jsonl")).exists())
            })
            .await?;
            // リードのタスクに入れるのは、立てる前(立ち上がってすぐ上に送る報告が、リードに届くように)。片付けと
            // 重ならないよう、入れてから記録するまで枠の鍵を持つ(閉じたタスクのセッションが動き続けないように)
            let token = match session::status_token() {
                Ok(t) => t,
                Err(e) => {
                    let id = id.clone();
                    with_sessions(core, move |s, _| {
                        s.release(&id);
                        Ok(())
                    })
                    .await?;
                    return Err(e);
                }
            };
            let _joining = match &join {
                Some(task) => {
                    let guard = core.slots.lock().await;
                    // 鍵を取ってから、呼び手が今もこのタスクのリードかを確かめ直す
                    let (t2, id2) = (task.clone(), id.clone());
                    let me = from.clone().unwrap_or_default();
                    let as_lead = for_task.is_some();
                    let me_is_lead = as_lead || {
                        let me = me.clone();
                        with_sessions(
                            core,
                            move |s, _| Ok(s.get(&me).and_then(|r| r.role) == Some(session::Role::Lead)),
                        )
                        .await?
                    };
                    let joined = with_tasks(core, move |t| {
                        if as_lead {
                            return t.join(&t2, &id2, true);
                        }
                        let still = t.get(&t2).is_some_and(|x| !x.closed && x.lead.as_deref() == Some(me.as_str()));
                        if !me_is_lead || !still {
                            bail!("呼び手が、もうタスク {t2} のリードでない");
                        }
                        t.join(&t2, &id2, false)
                    })
                    .await;
                    if let Err(e) = joined {
                        let id = id.clone();
                        with_sessions(core, move |s, _| {
                            s.release(&id);
                            Ok(())
                        })
                        .await?;
                        return Err(e.context(format!("タスク {task} に入れられないので、立てない")));
                    }
                    Some(guard)
                }
                None => None,
            };
            // 立てられなかった・記録できなかったら、タスクから出す
            let leave = |id: String| {
                let task = join.clone();
                async move {
                    if let Some(task) = task {
                        let t2 = task.clone();
                        if let Err(e) = with_tasks(core, move |t| t.leave(&t2, &id)).await {
                            eprintln!("garenne: 立てられなかったセッションを、タスク {task} から出せない: {e:#}");
                        }
                    }
                }
            };
            let l = Launch {
                id: &id,
                agent,
                model: model.as_deref(),
                effort: effort.as_deref(),
                prompt: prompt.as_deref(),
                exe: &exe,
                claude_mod: claude_mod.as_deref(),
                status: Some((&pty_sock_s, &token)),
                read_only,
            };
            let spawned = async {
                let cmd = session::argv(&l)?;
                let bin = session::garenne_bin_dir(&core.data_dir, &exe)?;
                let env = session::env(&env, &id, &exe, &bin, &core.sock, &core.data_dir);
                garenne_pty::client::ensure_server_with(&pty_sock, &pty_bin).await?;
                pty_request(
                    core,
                    &pty_sock,
                    PtyOp::Spawn {
                        cmd,
                        cwd: Some(cwd.clone()),
                        env: Some(env),
                        cols,
                        rows,
                        status_token: Some(token.clone()),
                    },
                )
                .await
                .context("持ち手が立てられなかった")
            }
            .await;
            let (res, _) = match spawned {
                Ok(r) => r,
                Err(e) => {
                    leave(id.clone()).await;
                    let id = id.clone();
                    with_sessions(core, move |s, _| {
                        s.release(&id);
                        Ok(())
                    })
                    .await?;
                    return Err(e);
                }
            };
            let Some(pty) = res.id else {
                leave(id.clone()).await;
                let id2 = id.clone();
                with_sessions(core, move |s, _| {
                    s.release(&id2);
                    Ok(())
                })
                .await?;
                bail!("持ち手が ID を返さなかった");
            };
            let rec = SessionRec {
                id: id.clone(),
                agent,
                pty: pty.clone(),
                pty_sock: pty_sock_s.clone(),
                cwd,
                started_ms: crate::store::now_ms(),
                stopped: false,
                pane: false,
                status_token: None,
                wrapper_pid: None,
                wrapper_start: None,
                role: None,
                conversation: None,
                last_role: None,
                relaunchable: false,
                read_only,
            };
            // タスクのリードとして立てるものは、記録するのと同じ鍵の中でリードの役を付ける(立ち上がってすぐのリードが
            // 立てたセッションが、役の付く前に頼んで、タスクの外になってしまわないように)
            let lead_now = for_task.is_some() && role == Some(session::Role::Lead);
            let id_for_role = id.clone();
            if let Err(e) = with_sessions(core, move |s, _| {
                s.started(rec)?;
                // 付けられなくても、記録は残す(このあと、ふつうの道で付け直す)
                if lead_now && let Err(e) = s.set_role(&id_for_role, Some(session::Role::Lead)) {
                    eprintln!("garenne: タスクのリード {id_for_role} に、記録と一緒に役を付けられない: {e:#}");
                }
                Ok(())
            })
            .await
            {
                // 記録できないセッションは、誰も片付けられないので止める
                let _ = pty_request(core, &pty_sock, PtyOp::Kill { id: pty }).await;
                leave(id.clone()).await;
                return Err(e.context("立てたセッションを記録できないので止めた"));
            }
            drop(_joining);
            // 役は、記録してから付ける(窓口を付けるときに、前の窓口から外す決まりを、手で付けるときと同じにするため)。
            // すぐ終わったものには付けない(動いている窓口から役を外さないように)。
            // 付けられなくても、立てたセッションは止めない(人があとから付けられる)
            let mut unassigned = None;
            let mut role = role;
            if let Some(r) = role {
                let rec = with_sessions(core, {
                    let id = id.clone();
                    move |s, _| s.get(&id).cloned().context("記録したセッションが無い")
                })
                .await?;
                let sid = id.clone();
                let got = match agent_running(core, &rec).await {
                    Ok(true) => {
                        with_sessions(core, move |s, _| {
                            // 自動で窓口にするときは、立てているあいだにほかの窓口が決まっていれば付けない
                            let taken = auto_desk
                                && s.all().any(|o| {
                                    o.id != sid
                                        && o.role == Some(session::Role::Desk)
                                        && !o.stopped
                                        && !dead_desks.contains(&o.id)
                                });
                            if taken {
                                return Ok((false, None));
                            }
                            s.set_role(&sid, Some(r)).map(|u| (true, u))
                        })
                        .await
                    }
                    Ok(false) => Err(anyhow::anyhow!("立ててすぐ終わった")),
                    Err(e) => Err(e),
                };
                match got {
                    Ok((true, u)) => unassigned = u,
                    Ok((false, _)) => role = None,
                    Err(e) => {
                        eprintln!("garenne: {id} に役を付けられない: {e:#}");
                        role = None;
                    }
                }
            }
            watch_pty(core, &pty_sock_s);
            requeue_left_desk(core, unassigned.clone().into_iter().collect()).await;
            Ok(Response { ok: true, session: Some(id), role, unassigned, ..Default::default() })
        }
        Op::Sessions => Ok(Response { ok: true, sessions: Some(views(core).await?), ..Default::default() }),
        Op::Conversation { conversation } => {
            let id = from.context("会話の ID は、セッションからしか届けられない")?;
            if !valid_conversation(&conversation) {
                bail!("会話の ID に使えない: {conversation:?}");
            }
            with_sessions(core, move |s, _| s.set_conversation(&id, &conversation)).await?;
            Ok(Response { ok: true, ..Default::default() })
        }
        Op::Adopt { agent, pty, pty_sock, cwd, codex_home, token, wrapper_pid, resume, relaunch } => {
            if from.is_some() {
                bail!("エージェントの中からは届け出られない");
            }
            if !Path::new(&cwd).is_absolute() || !Path::new(&cwd).is_dir() {
                bail!("作業フォルダが無い: {cwd}");
            }
            if !Path::new(&pty_sock).is_absolute() {
                bail!("持ち手のソケットの場所が絶対パスでない: {pty_sock}");
            }
            if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("状態の印の形が違う");
            }
            if agent == session::Agent::Codex {
                // 本体の CODEX_HOME も、相対なら本体の作業フォルダ(/)から引いた絶対パスで比べる
                let mine = session::codex_home(std::env::var("CODEX_HOME").ok(), std::env::var("HOME").ok())
                    .map(|h| std::path::absolute(&h).map(|p| p.to_string_lossy().into_owned()).unwrap_or(h));
                if codex_home != mine {
                    bail!(
                        "CODEX_HOME が本体({mine:?})と違う({codex_home:?})。声かけが届かないので、garenne につながない"
                    );
                }
            }
            // resume なら、その会話を最後に持っていた、止まったセッションの ID と、終わって外れた役を引き継ぐ
            // (済んでいない知らせは ID ごとに記録にあるので、そのまま届く)。動いているものは引き継がない
            let mut carried: Option<(SessionRec, Option<session::Role>)> = None;
            if let Some(conv) = resume.as_deref().filter(|c| valid_conversation(c)) {
                let found = with_sessions(core, {
                    let conv = conv.to_string();
                    move |s, _| Ok(s.by_conversation(agent, &conv).cloned())
                })
                .await?;
                // 終わっているとみなすのは、止まったものと、ラッパーがいなくなったシェルのペインのものだけ(本体が立てて
                // 自分で終わったものは、持ち手にセッションが残るので引き継がない。garenne stop で止めれば引き継ぐ)
                if let Some(prev) = found.filter(|p| p.stopped || (p.pane && !wrapper_alive(p))) {
                    carried = with_sessions(core, move |s, _| {
                        // 確かめたあとに、ほかの頼みが同じ ID を立て直していないか(記録が同じ起動のままか)
                        let same = s.get(&prev.id).is_some_and(|r| {
                            r.started_ms == prev.started_ms && r.pty == prev.pty && r.stopped == prev.stopped
                        });
                        if !same || !s.reserve(&prev.id) {
                            return Ok(None);
                        }
                        Ok(Some((prev, None)))
                    })
                    .await?;
                }
            }
            // ラッパーが殺されたペインの印が残っていれば、先に外す(引き継いだあとは、その記録を誰も片付けないので)
            if let Some((prev, _)) = &carried
                && prev.pane
                && !prev.stopped
            {
                let clear = PtyOp::SetToken { id: prev.pty.clone(), token: None, expect: prev.status_token.clone() };
                let _ =
                    tokio::time::timeout(Duration::from_secs(3), pty_request(core, Path::new(&prev.pty_sock), clear))
                        .await;
            }
            let resumed = carried.is_some();
            let (id, carried_role) = match carried {
                Some((prev, role)) => (prev.id, role),
                None => {
                    // タスクに入っている(入っていた)ID は使わない(記録の無いままタスクに残った ID を、別のセッションが
                    // 受け継がないように)
                    let members = with_tasks(core, |t| Ok(t.members())).await?;
                    let inbox_dir = core.data_dir.join("inbox");
                    let id = with_sessions(core, move |s, _| {
                        s.mint_id(agent, |id| members.contains(id) || inbox_dir.join(format!("{id}.jsonl")).exists())
                    })
                    .await?;
                    (id, None)
                }
            };
            let sock_path = PathBuf::from(&pty_sock);
            let got = async {
                let args = session::agent_args(
                    agent,
                    &id,
                    &exe,
                    session::find_claude_mod(&exe).as_deref(),
                    Some((&pty_sock, &token)),
                )?;
                // 印の無いセッションにだけ付ける(同じペインで動いているエージェントや、本体が立てたセッションの印を奪わない)
                let set = || {
                    pty_request(
                        core,
                        &sock_path,
                        PtyOp::SetToken { id: pty.clone(), token: Some(token.clone()), expect: None },
                    )
                };
                if set().await.is_err() {
                    // 前のエージェントのラッパーが殺されて(kill -9 など)印が残っていれば、片付けてからもう一度付ける
                    reclaim(core, &sock_path, &pty).await;
                    set().await.context("持ち手のセッションに印を付けられなかった")?;
                }
                anyhow::Ok(args)
            }
            .await;
            let args = match got {
                Ok(a) => a,
                Err(e) => {
                    let id = id.clone();
                    with_sessions(core, move |s, _| {
                        s.release(&id);
                        Ok(())
                    })
                    .await?;
                    return Err(e);
                }
            };
            let rec = SessionRec {
                id: id.clone(),
                agent,
                pty: pty.clone(),
                pty_sock,
                cwd,
                started_ms: crate::store::now_ms(),
                stopped: false,
                pane: true,
                status_token: Some(token.clone()),
                wrapper_pid,
                wrapper_start: wrapper_pid.and_then(process_start),
                role: carried_role,
                conversation: resume.filter(|_| resumed),
                last_role: None,
                relaunchable: relaunch,
                read_only: false,
            };
            // 同じペインの前のエージェントで、終わりを知らせられなかったもの(本体が止まっていた、など)を、ここで
            // 止まったものにする(持ち手の印は、もう無いと確かめてある)
            let stale: Vec<String> = with_sessions(core, {
                let (pty, sock) = (rec.pty.clone(), rec.pty_sock.clone());
                move |s, _| {
                    Ok(s.all()
                        .filter(|r| r.pane && !r.stopped && r.pty == pty && r.pty_sock == sock)
                        .map(|r| r.id.clone())
                        .collect())
                }
            })
            .await
            .unwrap_or_default();
            for old in stale {
                let _ = with_sessions(core, move |s, _| s.stopped(&old)).await;
            }
            // 戻す窓口は、記録するのと同じ鍵の中で決める(待つあいだに人がほかに窓口を付けていたら、戻さない)
            let recorded = with_sessions(core, move |s, _| {
                let mut rec = rec;
                // 戻す役は、記録する時点の前の記録から決める(あいだに人が外した役を戻さないように)
                // レビューの役は戻さない(人が立てた resume は道具を絞っていないので。読むだけで立て直すには、人が
                // `garenne role <ID> review --relaunch` で頼む)
                if resumed {
                    rec.role =
                        s.get(&rec.id).and_then(|r| r.role.or(r.last_role)).filter(|r| *r != session::Role::Review);
                }
                if rec.role == Some(session::Role::Desk)
                    && s.all().any(|r| r.id != rec.id && r.role == Some(session::Role::Desk))
                {
                    rec.role = None;
                }
                let role = rec.role;
                s.started(rec)?;
                Ok(role)
            })
            .await;
            let carried_role = match recorded {
                Ok(r) => r,
                Err(e) => {
                    let _ =
                        pty_request(core, &sock_path, PtyOp::SetToken { id: pty, token: None, expect: Some(token) })
                            .await;
                    return Err(e.context("届け出を記録できない"));
                }
            };
            // 立て直したエージェントは、前の割り込みの待ちを受け継がない(済んでいない知らせに声をかけ直せるように)
            if resumed {
                let (c, id) = (core.clone(), id.clone());
                if let Ok(Ok(st)) = tokio::task::spawn_blocking(move || c.lock().set_held(&id, false)).await {
                    let _ = core.changed.send(st);
                }
            }
            watch_pty(core, &sock_path.to_string_lossy());
            Ok(Response {
                ok: true,
                session: Some(id),
                args: Some(args),
                role: carried_role,
                resumed,
                ..Default::default()
            })
        }
        Op::Release => {
            let id = from.context("セッションの ID が無い")?;
            core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            let rec = with_sessions(core, {
                let id = id.clone();
                move |s, _| s.get(&id).cloned().with_context(|| format!("本体が知らないセッション: {id}"))
            })
            .await?;
            if !rec.pane {
                bail!("シェルのペインで立てたエージェントではない: {id}");
            }
            // 自分の付けた印のときだけ外す(シェルが先に終わっていれば、外す印も無い)
            let _ = pty_request(
                core,
                Path::new(&rec.pty_sock),
                PtyOp::SetToken { id: rec.pty, token: None, expect: rec.status_token },
            )
            .await;
            if !rec.stopped {
                with_sessions(core, move |s, _| s.stopped(&id)).await?;
            }
            Ok(Response { ok: true, ..Default::default() })
        }
        Op::Relaunch => {
            let id = from.context("セッションの ID が無い")?;
            let Some(p) = core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(&id) else {
                bail!("立て直しの頼みが無い: {id}");
            };
            // 古い頼み(ほかの付け替えに道を譲ったあとのもの)は使わない(あとで人が付けた役を上書きしないように)
            if crate::store::now_ms() >= p.asked_ms + RELAUNCH_HOLD_MS {
                bail!("立て直しの頼みが古い: {id}");
            }
            let rec = with_sessions(core, {
                let id = id.clone();
                move |s, _| s.get(&id).cloned().with_context(|| format!("本体が知らないセッション: {id}"))
            })
            .await?;
            if !rec.pane || rec.stopped || rec.started_ms != p.started_ms {
                bail!("立て直しを頼んだときと、セッションが違う: {id}");
            }
            let conv = rec.conversation.clone().context("会話の ID が届いていないので、立て直せない")?;
            let token = rec.status_token.clone().context("状態の印が無い")?;
            let mut args = session::agent_args(
                rec.agent,
                &id,
                &exe,
                session::find_claude_mod(&exe).as_deref(),
                Some((&rec.pty_sock, &token)),
            )?;
            args.extend(["--resume".into(), conv]);
            if p.role == Some(session::Role::Review) {
                args.extend(session::read_only_args());
            }
            // 役と道具の縛りは、立て直す引数を返すのと同じときに書く(縛りの無いまま、レビューの役で知らせを受けないように)
            let (role, sid) = (p.role, id.clone());
            let (prev, unassigned) = with_sessions(core, move |s, _| {
                let prev = s.get(&sid).and_then(|r| r.role);
                s.set_read_only(&sid, role == Some(session::Role::Review))?;
                Ok((prev, s.set_role(&sid, role)?))
            })
            .await?;
            let mut left = unassigned.clone().into_iter().collect::<Vec<_>>();
            if prev == Some(session::Role::Desk) && role != Some(session::Role::Desk) {
                left.push(id.clone());
            }
            requeue_left_desk(core, left).await;
            // 止めたエージェントの状態(idle)を消す(新しいエージェントが知らせるまで、次の立て直しを通さないように)
            let clear = PtyOp::Status {
                token,
                status: garenne_pty::proto::AgentStatus { state: "clear".into(), ..Default::default() },
            };
            let _ =
                tokio::time::timeout(Duration::from_secs(3), pty_request(core, Path::new(&rec.pty_sock), clear)).await;
            Ok(Response { ok: true, session: Some(id), args: Some(args), role, unassigned, ..Default::default() })
        }
        Op::Stop { id } => {
            let rec = with_sessions(core, {
                let id = id.clone();
                move |s, _| s.get(&id).cloned().with_context(|| format!("本体が立てたセッションに無い: {id}"))
            })
            .await?;
            if rec.pane {
                bail!(
                    "シェルのペインで立てたエージェントは、本体からは止めない(止めるとシェルごと止まる)。ペインで止める: {id}"
                );
            }
            // 止まっているセッションは、もう一度送ると持ち手の一覧から外れる
            match pty_request(core, Path::new(&rec.pty_sock), PtyOp::Kill { id: rec.pty.clone() }).await {
                Ok(_) => {}
                // 持ち手が知らないセッションや、持ち手ごと終わったものは、止まったものとして書く
                Err(e) if e.to_string().starts_with("セッションが無い") => {}
                // 終わっているが、つないでいる呼び手がいるので外せない。止まったことは書く
                Err(e) if e.to_string().starts_with("つないでいる呼び手がいる") => {}
                // 持ち手がいない(ソケットが無いか、残っていてもつなげない)
                Err(e) if !Path::new(&rec.pty_sock).exists() || e.to_string().starts_with("持ち手につなげない") =>
                    {}
                Err(e) => return Err(e.context("持ち手が止められなかった")),
            }
            if !rec.stopped {
                with_sessions(core, move |s, _| s.stopped(&id)).await?;
            }
            Ok(Response { ok: true, ..Default::default() })
        }
        Op::SetRole { id, role, relaunch } => {
            let mut in_my_task = false;
            // セッションの中から変えられるのは窓口だけで、ほかのセッションのリード・実装の役を付ける・外すことだけ。
            // 窓口の役そのものを動かす(付ける・外す・移す)のは人だけ(エージェントが窓口を取り違えて動かさないように)
            if let Some(me) = &from {
                use crate::session::Role;
                if matches!(role, Some(Role::Desk)) {
                    bail!("窓口は人が付ける。セッションの中からは付けられない");
                }
                if me == &id {
                    bail!("自分の役は、セッションの中からは変えられない");
                }
                let (mine, theirs) = with_sessions(core, {
                    let (me, id) = (me.clone(), id.clone());
                    move |s, _| Ok((s.get(&me).and_then(|r| r.role), s.get(&id).and_then(|r| r.role)))
                })
                .await?;
                // 呼び手がリードのタスクの中のセッションか(鍵の中で、リードの決まりを確かめ直すのに使う)
                let (me2, id2) = (me.clone(), id.clone());
                in_my_task = with_tasks(core, move |t| {
                    Ok(t.of_session(&me2).is_some_and(|task| {
                        task.lead.as_deref() == Some(me2.as_str()) && task.sessions.iter().any(|s| s == &id2)
                    }))
                })
                .await?;
                // リードは、自分のタスクの中のセッションに、実装の役を付ける・外すことだけできる(タスクの外には
                // 付けられない。レビューの役は、読むだけの道具で立て直すので、人が頼む)
                if mine == Some(Role::Lead) {
                    lead_may_set_role(core, me, &id, role, theirs).await?;
                } else if mine != Some(Role::Desk) {
                    bail!("ほかのセッションの役を変えられるのは、窓口・人・そのタスクのリードだけ");
                }
                if theirs == Some(Role::Desk) {
                    bail!("窓口の役は人が外す。セッションの中からは外せない");
                }
            }
            let rec = with_sessions(core, {
                let id = id.clone();
                move |s, _| s.get(&id).cloned().with_context(|| format!("本体が知らないセッション: {id}"))
            })
            .await?;
            // レビューの役は、読むだけの道具で立てたものにだけ付く。付ける・外すのに、道具の縛りを変える立て直しが要る
            if let Some(res) = review_switch(core, &rec, role, relaunch, from.is_some()).await? {
                return Ok(res);
            }
            // 持ち手で動いているものにだけ付ける(エージェントが自分で終わったものに、窓口を移さないように)
            if role.is_some() && !rec.stopped && !agent_running(core, &rec).await? {
                bail!("持ち手で動いていないセッションには役を付けられない: {id}");
            }
            // リードからの頼みは、片付けと重ならないよう枠の鍵を持ち、書き込む直前に、相手が今もリードのタスクの
            // 中かを確かめ直す
            let _slots = match &from {
                Some(me) if in_my_task => {
                    let g = core.slots.lock().await;
                    let (me2, id2) = (me.clone(), id.clone());
                    in_my_task = with_tasks(core, move |t| {
                        Ok(t.of_session(&me2).is_some_and(|task| {
                            task.lead.as_deref() == Some(me2.as_str()) && task.sessions.iter().any(|s| s == &id2)
                        }))
                    })
                    .await?;
                    Some(g)
                }
                _ => None,
            };
            let target = id.clone();
            let caller = from.clone();
            let (prev, unassigned) = with_sessions(core, move |s, _| {
                let prev = s.get(&id).and_then(|r| r.role);
                // 窓口からの頼みは、書き込むのと同じ鍵の中で確かめ直す(上で確かめてから、持ち手に聞くあいだに、人が
                // 窓口を移したかもしれないので)
                if let Some(me) = &caller {
                    use crate::session::Role;
                    let mine = s.get(me).and_then(|r| r.role);
                    if mine != Some(Role::Desk) && mine != Some(Role::Lead) {
                        bail!("ほかのセッションの役を変えられるのは、窓口・人・そのタスクのリードだけ");
                    }
                    if mine == Some(Role::Lead) && prev.is_some_and(|p| p != Role::Implement) {
                        bail!("リードが変えられるのは、実装の役か役の無いセッションだけ");
                    }
                    if mine == Some(Role::Lead) && !matches!(role, None | Some(Role::Implement)) {
                        bail!("リードが付けられるのは実装の役だけ");
                    }
                    if mine == Some(Role::Lead) && !in_my_task {
                        bail!("リードが役を変えられるのは、自分のタスクの中のセッションだけ");
                    }
                    if prev == Some(Role::Desk) {
                        bail!("窓口の役は人が外す。セッションの中からは外せない");
                    }
                }
                Ok((prev, s.set_role(&id, role)?))
            })
            .await?;
            // ふつうの付け替えが通ったら、残っていた立て直しの頼みは捨てる(あとで立て直したときに、この役を上書きしない)
            core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(&target);
            let mut left = unassigned.clone().into_iter().collect::<Vec<_>>();
            if prev == Some(crate::session::Role::Desk) && role != Some(crate::session::Role::Desk) {
                left.push(target);
            }
            requeue_left_desk(core, left).await;
            Ok(Response { ok: true, unassigned, ..Default::default() })
        }
        _ => unreachable!(),
    }
}

/// レビューの役を付ける・外す頼みのうち、立て直しの要るもの。シェルのペインのものは、ラッパーに立て直しを頼んで
/// 答えを返す(役は立て直したときに付く)。立て直しの要らないもの(レビューの役に関わらない、本体が読むだけで
/// 立てたものから外す)は None を返し、ふつうに付ける。立て直せないものは断る
async fn review_switch(
    core: &Arc<Core>,
    rec: &crate::session::SessionRec,
    role: Option<crate::session::Role>,
    relaunch: bool,
    inside: bool,
) -> Result<Option<Response>> {
    use crate::session::{Agent, Role};
    let id = &rec.id;
    // 立て直しの途中は、どの役の付け替えも断る(立て直したときに付く役と、食い違わないように)。ラッパーが取りに
    // 来ないまま残ったもの(本物が SIGTERM で終わらない、など)は、しばらくしたら頼み直せる
    if core
        .relaunch
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(id)
        .is_some_and(|p| crate::store::now_ms() < p.asked_ms + RELAUNCH_HOLD_MS)
    {
        bail!("{id} は立て直しの途中。済んでから頼み直す");
    }
    // 道具の縛り(立てたときに決まる)が、付ける役と合わないときだけ、立て直しが要る
    let want = role == Some(Role::Review);
    if want == rec.read_only {
        return Ok(None);
    }
    let to_review = want;
    if inside {
        bail!("レビューの役の付け外しは、立て直しが要るので人が頼む。セッションの中からは頼めない");
    }
    if rec.stopped {
        bail!("止まったセッションには役を付けられない: {id}");
    }
    if to_review && rec.agent != Agent::Claude {
        bail!("レビューの役を付けられるのは Claude Code だけ(Codex には、知らせの中身を渡す道が無い): {id}");
    }
    if !rec.pane {
        // 本体が読むだけで立てたものは、外すこともできない(外すと mod がふつうの声かけをするが、`garenne inbox` を
        // 呼べないので、知らせが済まないまま残る)
        if to_review {
            bail!(
                "本体が立てたセッションは、まだ立て直せない。`garenne start claude --role review` で、読むだけで立てる: {id}"
            );
        }
        bail!("読むだけで立てたセッションは、レビューの役を外せない(道具が絞られたままなので)。止めて立て直す: {id}");
    }
    let tools = if to_review { "読むだけの道具(Read・Grep・Glob)" } else { "普段の道具" };
    if !relaunch {
        bail!(
            "{id} は立て直しが要る(今のエージェントを止め、同じ会話を{tools}で resume する)。よければ --relaunch を付けて頼み直す"
        );
    }
    if !rec.relaunchable {
        bail!(
            "{id} のラッパーは立て直しを受けられない(前の版の garenne で立てた)。エージェントを終えて、立て直してから頼む"
        );
    }
    if rec.conversation.is_none() {
        bail!("{id} の会話の ID が届いていないので、立て直せない");
    }
    let pid = rec.wrapper_pid.with_context(|| format!("{id} のラッパーの PID が無い"))?;
    // PID が使い回されていないか(届け出のときと同じプロセスか)。ラッパーでないプロセスは SIGUSR1 で終わるので
    if rec.wrapper_start.is_none() || process_start(pid) != rec.wrapper_start {
        bail!("{id} のラッパーが見つからない(PID {pid} は、届け出たときのプロセスでない)");
    }
    if !agent_running(core, rec).await? {
        bail!("持ち手で動いていないセッションは立て直せない: {id}");
    }
    // 待っている(idle)と分かっているときだけ止める(ターンや問いを途中で切らないように。分からないときも止めない)
    let idle = pty_list(core, &rec.pty_sock)
        .await
        .and_then(|l| l.into_iter().find(|i| i.id == rec.pty))
        .and_then(|i| i.status)
        .is_some_and(|st| st.state == "idle");
    if !idle {
        bail!("{id} が待っている(idle)と分からない(動いているか、人の答えを待っている)。止まってから頼み直す");
    }
    {
        // 頼みは1つずつ(前の立て直しが済む前に重ねると、前の立て直しが後の頼みを使い切ってしまうので)。
        // ラッパーが取りに来ないまま残ったもの(本物が SIGTERM で終わらない、など)は、しばらくしたら上書きする
        let mut pending = core.relaunch.lock().unwrap_or_else(|e| e.into_inner());
        if pending.get(id).is_some_and(|p| crate::store::now_ms() < p.asked_ms + RELAUNCH_HOLD_MS) {
            bail!("{id} は立て直しの途中。済んでから頼み直す");
        }
        pending.insert(id.clone(), Relaunch { role, started_ms: rec.started_ms, asked_ms: crate::store::now_ms() });
    }
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGUSR1) } != 0 {
        let e = std::io::Error::last_os_error();
        core.relaunch.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
        bail!("{id} のラッパーに立て直しを頼めない: {e}");
    }
    Ok(Some(Response { ok: true, session: Some(id.clone()), relaunching: true, ..Default::default() }))
}

/// 窓口から外れた Codex のセッションに、済んでいない知らせがあれば声かけを積む(窓口のあいだは積まず、外れたあとは
/// 済んでいない知らせが無い状態から届いたときにしか積まないので、ここで積まないと、知らせが残ったまま止まる)
async fn requeue_left_desk(core: &Arc<Core>, ids: Vec<String>) {
    let Some(bin) = core.codex.clone() else { return };
    for id in ids {
        let c = core.clone();
        let got = tokio::task::spawn_blocking(move || {
            let mut store = c.lock();
            let st = store.status(&id)?;
            let thread = if st.arrived > st.read { store.codex_thread(&id)? } else { None };
            anyhow::Ok(thread.map(|t| (id, t)))
        })
        .await;
        match got {
            Ok(Ok(Some((id, thread)))) => core.queue.push(bin.clone(), id, thread),
            Ok(Ok(None)) => {}
            Ok(Err(e)) => eprintln!("garenne: 窓口から外れたセッションの知らせを確かめられない: {e:#}"),
            Err(e) => eprintln!("garenne: 窓口から外れたセッションの知らせを確かめられない: {e}"),
        }
    }
}

/// 会話の ID に使えるか(Claude Code のセッションの ID、Codex のスレッドの ID)
fn valid_conversation(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && !s.starts_with('-') && !s.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn need_from(from: &Option<String>, what: &str) -> Result<String> {
    from.clone().with_context(|| format!("{what}は、セッションからしか頼めない({} が無い)", crate::SESSION_ENV))
}

fn answer(core: &Core, req: Request) -> Result<Response> {
    // 役は、知らせの記録の鍵を取る前に読む(セッションの記録の鍵と重ねて取らないように)
    let role_of = |id: &str| core.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(id).and_then(|r| r.role);
    // Peek には、見たセッションの役も添える(mod が、窓口かを知るため)
    let peek_role = match &req.op {
        Op::Peek { session } => role_of(session),
        _ => None,
    };
    // 窓口には、Codex のキューに声かけを積まない(人が次に送ったときに、要約を添える)
    let desk = match (&req.op, &req.from) {
        (Op::Notify { to, .. }, _) => role_of(to) == Some(crate::session::Role::Desk),
        (Op::RegisterCodex { .. } | Op::TakeSummary, Some(me)) => role_of(me) == Some(crate::session::Role::Desk),
        _ => false,
    };
    let mut summary = None;
    // Codex のスレッドを、いまの会話として記録する(resume で同じ ID を引き直すため)
    let mut conversation: Option<(String, String)> = None;
    let mut store = core.lock();
    // Codex のセッション宛てなら、知らせが届いたあとに積む先
    let mut queue: Option<(String, String)> = None;
    let (status, notices) = match req.op {
        Op::Notify { to, kind, body } => {
            if body.len() > proto::MAX_BODY {
                bail!("本文が長すぎる({} バイトまで)", proto::MAX_BODY);
            }
            if kind.needs_session() && req.from.is_none() {
                bail!("{kind:?} の知らせは、セッションからしか送れない({} が無い)", crate::SESSION_ENV);
            }
            let from = req.from.unwrap_or_else(|| crate::HUMAN.into());
            let st = store.notify(&to, &from, kind, body)?;
            // 読まれていない知らせが無い状態から届いたときだけ積む(まとめて届いた知らせは、1回の inbox で読める。
            // 知らせごとに積むと、読むものの無いターンが続く)
            // 直前に積めなかったセッションには、次の知らせで積み直す(声かけが無いまま止まらないように)
            if !desk && (st.arrived - st.read == 1 || core.queue.failed(&to)) {
                queue = store.codex_thread(&to)?.map(|t| (to.clone(), t));
            }
            (st, None)
        }
        Op::Peek { session } => {
            if !crate::valid_session_id(&session) {
                bail!("セッションの ID に使えない: {session:?}");
            }
            // 見てよいのは、人(セッションの外の CLI や画面)と、宛て先自身だけ(エージェントどうしで読み合わない)。
            // 呼び手の GARENNE_SESSION_ID で見分けるだけの、間違いを防ぐ決まり(安全の境界ではない。同じユーザーの
            // プログラムは、変数を外せば人として頼める。notify と同じ)
            if req.from.as_ref().is_some_and(|f| f != &session) {
                bail!("ほかのセッション宛ての知らせは、セッションからは見られない");
            }
            let (n, s) = store.peek_unread(&session)?;
            (s, Some(n))
        }
        Op::Inbox => {
            let me = need_from(&req.from, "inbox を読むの")?;
            let (n, s) = store.take_unread(&me)?;
            (s, Some(n))
        }
        Op::RegisterCodex { thread } => {
            if thread.is_empty()
                || thread.len() > 128
                || thread.starts_with('-')
                || thread.chars().any(|c| c.is_control())
            {
                bail!("Codex のスレッドの ID に使えない: {thread:?}");
            }
            let me = need_from(&req.from, "Codex の届け出")?;
            let (st, q) = store.register_codex(&me, &thread)?;
            conversation = Some((me.clone(), thread.clone()));
            queue = if desk { None } else { q.map(|t| (me, t)) };
            (st, None)
        }
        Op::TakeSummary => {
            let me = need_from(&req.from, "要約を受け取るの")?;
            let (n, st) = store.peek_unread(&me)?;
            if desk {
                let mark = core.summarized.lock().unwrap_or_else(|e| e.into_inner()).get(&me).copied();
                if mark.is_none_or(|m| st.arrived > m) && !n.is_empty() {
                    summary = proto::summarize(&n);
                }
            }
            (st, None)
        }
        Op::SummaryShown { upto } => {
            let me = need_from(&req.from, "要約を渡した知らせ")?;
            let st = store.status(&me)?;
            let mut marks = core.summarized.lock().unwrap_or_else(|e| e.into_inner());
            let m = marks.entry(me).or_default();
            *m = (*m).max(upto.min(st.arrived));
            (st, None)
        }
        Op::Ack { upto } => store.ack(&need_from(&req.from, "知らせを済ませるの")?, upto).map(|s| (s, None))?,
        Op::Interrupted => store.set_held(&need_from(&req.from, "割り込みの知らせ")?, true).map(|s| (s, None))?,
        Op::HumanLine => store.set_held(&need_from(&req.from, "人の送信の知らせ")?, false).map(|s| (s, None))?,
        Op::Follow { .. }
        | Op::NotifyRole { .. }
        | Op::NotifyUp { .. }
        | Op::Conversation { .. }
        | Op::ScreenSocket
        | Op::TaskNew { .. }
        | Op::Tasks
        | Op::Task { .. }
        | Op::TaskAct { .. }
        | Op::Decide { .. }
        | Op::Decisions { .. }
        | Op::Start { .. }
        | Op::Sessions
        | Op::Stop { .. }
        | Op::Adopt { .. }
        | Op::Release
        | Op::Relaunch
        | Op::SetRole { .. } => {
            unreachable!()
        }
    };
    drop(store);
    if let Some((me, thread)) = conversation {
        let mut sessions = core.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = sessions.set_conversation(&me, &thread)
            && sessions.get(&me).is_some()
        {
            eprintln!("garenne: 会話の ID を記録できない({me}): {e:#}");
        }
    }
    // 状態が変わったことを、follow している呼び手に流す(受け手がいなくても構わない)
    let _ = core.changed.send(status.clone());
    core.touch();
    // Codex には、決まった文面の声かけを Codex 自身のキューに積む(PTY には打ち込まない。いつ取り出すかは
    // Codex が自分の本当の状態で決める)。積むのに失敗しても、知らせは記録にあり、画面に出るので、頼みは成功とする
    if let Some((session, thread)) = queue {
        match &core.codex {
            Some(bin) => core.queue.push(bin.clone(), session, thread),
            None => eprintln!("garenne: 本体の PATH に codex が無いので、声かけを積めない({session})"),
        }
    }
    Ok(Response { ok: true, status: Some(status), notices, role: peek_role, summary, ..Default::default() })
}

/// `codex queue` の期限(固まっても、スレッドとプロセスが溜まり続けないように)
const CODEX_QUEUE_TIMEOUT: Duration = Duration::from_secs(30);
/// 積むのに失敗したときにやり直す回数と間
const CODEX_QUEUE_TRIES: u32 = 3;
const CODEX_QUEUE_RETRY: Duration = Duration::from_secs(5);

/// `codex queue` を1本の作業スレッドで順に呼ぶ(呼び出しが重なって、結果の順が前後しないように)。
/// 積んでいる最中のセッションには重ねて積まない。直前に積めなかったセッションは覚えておき、次の知らせで積み直す
struct CodexQueue {
    tx: std::sync::mpsc::Sender<(std::path::PathBuf, String, String)>,
    state: Arc<Mutex<QueueState>>,
}

#[derive(Default)]
struct QueueState {
    pending: std::collections::HashSet<String>,
    failed: std::collections::HashSet<String>,
}

impl CodexQueue {
    /// `sock` と `data` は、声かけの文面に入れるこの本体の場所。`sessions` は、積む直前に役を確かめるのに使う
    fn start(sock: String, data: String, sessions: Arc<Mutex<crate::session::Sessions>>) -> Arc<Self> {
        let (tx, rx) = std::sync::mpsc::channel::<(std::path::PathBuf, String, String)>();
        let state: Arc<Mutex<QueueState>> = Arc::default();
        let st = state.clone();
        std::thread::spawn(move || {
            for (bin, session, thread) in rx {
                // 失敗したら、間を置いて数回やり直す(そのあいだに届いた知らせでは積まないので、ここで諦めると
                // 次の知らせまで声かけが無いまま残る)
                let mut ok = false;
                for attempt in 0..CODEX_QUEUE_TRIES {
                    if attempt > 0 {
                        std::thread::sleep(CODEX_QUEUE_RETRY);
                    }
                    // 積む直前に、窓口になっていたら積まない(待つあいだに人が窓口にしたなど。窓口には要約を添える)
                    let desk = sessions.lock().unwrap_or_else(|e| e.into_inner()).get(&session).and_then(|r| r.role)
                        == Some(crate::session::Role::Desk);
                    if desk {
                        ok = true;
                        break;
                    }
                    ok = run_codex_queue(&bin, &session, &thread, &sock, &data);
                    if ok {
                        break;
                    }
                }
                let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                s.pending.remove(&session);
                if ok {
                    s.failed.remove(&session);
                } else {
                    s.failed.insert(session);
                }
            }
        });
        Arc::new(CodexQueue { tx, state })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 直前に積めず、いまも積んでいる最中でない
    fn failed(&self, session: &str) -> bool {
        let s = self.lock();
        s.failed.contains(session) && !s.pending.contains(session)
    }

    fn push(&self, bin: std::path::PathBuf, session: String, thread: String) {
        if !self.lock().pending.insert(session.clone()) {
            return;
        }
        let _ = self.tx.send((bin, session, thread));
    }
}

/// 本体の garenne の絶対パス(声かけの文面に入れる)
fn garenne_exe() -> String {
    std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "garenne".into())
}

/// `codex queue` を呼び、積めたかを返す。CODEX_HOME などは本体の環境のまま
fn run_codex_queue(bin: &std::path::Path, session: &str, thread: &str, sock: &str, data: &str) -> bool {
    use std::os::unix::process::CommandExt;
    let child = std::process::Command::new(bin)
        // 期限で止めるときに、子が立てた孫(npm 版のランチャーの先の本体など)も一緒に止められるよう、組を分ける
        .process_group(0)
        // ID が - で始まってもオプションと読まれないよう、= でつなぐ
        .args([
            "queue",
            &format!("--thread={thread}"),
            "--message",
            &crate::codex::nudge(session, sock, data, &garenne_exe()),
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            eprintln!("garenne: codex queue を呼べない({}): {e}", bin.display());
            return false;
        }
    };
    // エラーの出力は別のスレッドで読み続ける(溜まって codex が止まらないように)
    let err = child.stderr.take().map(|mut e| {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut e, &mut s);
            let _ = tx.send(s);
        });
        rx
    });
    let deadline = std::time::Instant::now() + CODEX_QUEUE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                // 組ごと止める
                unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                let _ = child.wait();
                break None;
            }
        }
    };
    // エラーの出力は、期限付きでだけ待つ(孫が出力の管を持ったまま残ることがあるので)。期限で止めたときは待たない
    let err = match (status.is_some(), err) {
        (true, Some(rx)) => rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default(),
        _ => String::new(),
    };
    match status {
        Some(st) if st.success() => true,
        Some(_) => {
            eprintln!("garenne: codex queue が失敗した({thread}): {}", err.trim());
            false
        }
        None => {
            eprintln!("garenne: codex queue が終わらないので止めた({thread})");
            false
        }
    }
}

/// 状態を返し、変わるたびに流す。呼び手が切れたら終わる
async fn follow(
    mut rd: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut wr: tokio::net::unix::OwnedWriteHalf,
    core: Arc<Core>,
    session: String,
) -> Result<()> {
    // 先に購読してから今の状態を読む(あいだの変化を落とさないように)
    let mut rx = core.changed.subscribe();
    let c = core.clone();
    let s = session.clone();
    let first = tokio::task::spawn_blocking(move || c.lock().status(&s)).await?;
    let first = match first {
        Ok(s) => s,
        Err(e) => return send(&mut wr, &Response::err(format!("{e:#}"))).await,
    };
    let mut last = Some(first.clone());
    send(&mut wr, &Response { ok: true, status: Some(first), ..Default::default() }).await?;
    let mut sink = [0u8; 64];
    loop {
        tokio::select! {
            // 呼び手が閉じたら終わる(呼び手は何も送らない)
            n = rd.read(&mut sink) => { if n.unwrap_or(0) == 0 { return Ok(()); } continue; }
            r = rx.recv() => match r {
                Ok(s) if s.session == session => {}
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
        }
        // 流れてきた値ではなく、今の状態を読んで送る(取りこぼしのあとに古い状態が届いて、済んだ位置が
        // 戻って見えないように)。前に送ったものと同じなら送らない
        let (c, s) = (core.clone(), session.clone());
        let st = tokio::task::spawn_blocking(move || c.lock().status(&s)).await??;
        if Some(&st) == last.as_ref() {
            continue;
        }
        last = Some(st.clone());
        let mut s = serde_json::to_string(&st)?;
        s.push('\n');
        if wr.write_all(s.as_bytes()).await.is_err() {
            return Ok(());
        }
    }
}

/// 画面用の口:一覧が変わったと知らされてから作り直すまで待つ間(続けて変わったものをまとめる)
const SCREEN_SETTLE: Duration = Duration::from_millis(20);
/// 画面用の口:知らせが無くても一覧を作り直す間(ラッパーが殺されたシェルのペインのエージェントや、見張れない前の版の
/// 持ち手のセッションは、変わっても知らせが来ないので)。作り直して同じなら流さない
const SCREEN_REFRESH: Duration = Duration::from_secs(5);

/// 画面用の口の1つのつなぎ。頼みを1行ずつ読み、答えと一覧を1行ずつ書く(書くのは1つの作業にまとめる)
async fn screen_conn(stream: UnixStream, core: Arc<Core>) -> Result<()> {
    use crate::screen::{Describe, MIN_REVISION, REVISION, Reply, ScreenMessage, ScreenOp, ScreenRequest};
    match stream.peer_cred() {
        Ok(c) if c.uid() == unsafe { libc::getuid() } => {}
        _ => return Ok(()),
    }
    let (rd, mut wr) = stream.into_split();
    let (tx, mut out) = tokio::sync::mpsc::channel::<ScreenMessage>(64);
    tokio::spawn(async move {
        while let Some(m) = out.recv().await {
            let Ok(mut line) = serde_json::to_string(&m) else { continue };
            line.push('\n');
            if wr.write_all(line.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    let reply = |r: Reply| {
        let tx = tx.clone();
        async move {
            let _ = tx.send(ScreenMessage::Reply(r)).await;
        }
    };
    let mut rd = BufReader::new(rd);
    let mut hello = false;
    let mut sub: Option<tokio::task::JoinHandle<()>> = None;
    let res = loop {
        let mut raw = Vec::new();
        match (&mut rd).take(MAX_LINE).read_until(b'\n', &mut raw).await {
            Ok(0) => break Ok(()),
            Ok(_) if !raw.ends_with(b"\n") && raw.len() as u64 >= MAX_LINE => {
                reply(Reply::err(0, "頼みの行が長すぎる")).await;
                break Ok(());
            }
            Ok(_) => {}
            Err(e) => break Err(e.into()),
        }
        let req: ScreenRequest = match serde_json::from_slice(&raw) {
            Ok(r) => r,
            Err(e) => {
                // 読めなくても、番号が読めれば番号を付けて断る
                let id = serde_json::from_slice::<serde_json::Value>(&raw).ok().and_then(|v| v.get("id")?.as_u64());
                reply(Reply::err(id.unwrap_or(0), format!("頼みが読めない: {e}"))).await;
                continue;
            }
        };
        let id = req.id;
        let op = match req.op {
            ScreenOp::Describe => {
                let d = Describe { revision: REVISION, min_revision: MIN_REVISION, schema: crate::screen::schema() };
                reply(Reply { id, ok: true, describe: Some(d), ..Default::default() }).await;
                continue;
            }
            ScreenOp::Hello { revision } => {
                if (MIN_REVISION..=REVISION).contains(&revision) {
                    hello = true;
                    reply(Reply { id, ok: true, ..Default::default() }).await;
                } else {
                    let msg = format!("口の版が合わない(本体は {MIN_REVISION}〜{REVISION}、画面は {revision})");
                    reply(Reply::err(id, msg)).await;
                }
                continue;
            }
            _ if !hello => {
                reply(Reply::err(id, "先に hello で版を伝える")).await;
                continue;
            }
            ScreenOp::Subscribe => {
                // 答えを先に書いてから流し始める(一覧より前に、購読の答えが届くように)。もう流していれば、止めて
                // 流し直す(送り直した画面にも、最初に今の一覧が届くように)
                reply(Reply { id, ok: true, ..Default::default() }).await;
                if let Some(old) = sub.take() {
                    old.abort();
                }
                sub = Some(tokio::spawn(screen_subscribe(core.clone(), tx.clone())));
                continue;
            }
            ScreenOp::Start { agent, model, effort, prompt, cwd, env, cols, rows, role, no_role } => {
                Op::Start { agent, model, effort, prompt, cwd, env, cols, rows, role, no_role, for_task: None }
            }
            ScreenOp::Stop { session } => Op::Stop { id: session },
            ScreenOp::SetRole { session, role } => Op::SetRole { id: session, role, relaunch: false },
            ScreenOp::Peek { session } => Op::Peek { session },
        };
        // 終わろうとしていれば断る。数えてから見る
        let busy = Busy::new(&core.busy);
        if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
            reply(Reply::err(id, STOPPING)).await;
            continue;
        }
        // 立てるのは時間がかかるので、ほかの頼みを待たせないよう、別の作業で答える。画面からの頼みは人の頼み
        let (core, tx) = (core.clone(), tx.clone());
        tokio::spawn(async move {
            let _busy = busy;
            let res = if matches!(op, Op::Peek { .. }) {
                let c = core.clone();
                let req = Request { v: proto::VERSION, from: None, data: None, op };
                match tokio::task::spawn_blocking(move || answer(&c, req)).await {
                    Ok(r) => r,
                    Err(e) => Err(anyhow::anyhow!("本体の中で失敗した: {e}")),
                }
            } else {
                sessions_op(&core, op, None).await
            };
            let r = match res {
                Ok(r) if r.ok => Reply {
                    id,
                    ok: true,
                    session: r.session,
                    role: r.role,
                    unassigned: r.unassigned,
                    notices: r.notices,
                    ..Default::default()
                },
                Ok(r) => Reply::err(id, r.error.unwrap_or_default()),
                Err(e) => Reply::err(id, format!("{e:#}")),
            };
            let _ = tx.send(ScreenMessage::Reply(r)).await;
        });
    };
    if let Some(s) = sub {
        s.abort();
    }
    res
}

/// 画面に一覧を流し続ける。最初は今の一覧で、あとは変わったと知らされるたびに作り直し、前に流したものと違えば流す
async fn screen_subscribe(core: Arc<Core>, tx: tokio::sync::mpsc::Sender<crate::screen::ScreenMessage>) {
    use crate::screen::{ScreenMessage, Snapshot};
    let mut changed = core.screen.subscribe();
    let mut last: Option<Snapshot> = None;
    loop {
        // 作り直す前に印を付ける(作り直しているあいだの変化は、次の回で拾う)
        changed.borrow_and_update();
        match views(&core).await {
            Ok(sessions) => {
                let snap = Snapshot { sessions };
                if last.as_ref() != Some(&snap) {
                    let msg = ScreenMessage::Snapshot(Snapshot { sessions: snap.sessions.clone() });
                    if tx.send(msg).await.is_err() {
                        return;
                    }
                    last = Some(snap);
                }
            }
            Err(e) => eprintln!("garenne: 画面に流す一覧を作れない: {e:#}"),
        }
        tokio::select! {
            r = changed.changed() => if r.is_err() { return; },
            _ = tokio::time::sleep(SCREEN_REFRESH) => {}
        }
        tokio::time::sleep(SCREEN_SETTLE).await;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn process_start_is_stable_for_the_same_process() {
        let me = super::process_start(std::process::id()).expect("自分の立った時刻が分からない");
        assert_eq!(super::process_start(std::process::id()), Some(me));
        let mut child = std::process::Command::new("sleep").arg("5").spawn().unwrap();
        let other = super::process_start(child.id());
        let _ = child.kill();
        let _ = child.wait();
        assert!(other.is_some_and(|o| o >= me), "{other:?} {me}");
    }
}

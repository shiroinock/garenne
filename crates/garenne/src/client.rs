//! 呼び手:本体に頼む。本体が動いていなければ立てる。

use crate::proto::{self, MAX_BODY, Op, Request, Response, Via};
use anyhow::{Context, Result, bail};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

/// 呼び手のセッションの ID(環境変数から)。空なら無いとする
pub fn caller_session() -> Option<String> {
    std::env::var(crate::SESSION_ENV).ok().filter(|s| !s.is_empty())
}

/// CLI と MCP のどちらも、送り先を決める前に空の本文と長すぎる本文を断る
pub fn check_notice(body: &str) -> Result<()> {
    if body.trim().is_empty() {
        bail!("本文が空");
    }
    if body.len() > MAX_BODY {
        bail!("本文が長すぎる({MAX_BODY} バイトまで)。長いものはファイルに書き、その場所を送る");
    }
    Ok(())
}

/// 頼みを送り、答えの行まで読んだソケットを返す
pub async fn request(sock: &Path, op: Op) -> Result<(Response, BufReader<UnixStream>)> {
    request_as(sock, caller_session(), op).await
}

/// 呼び手のセッションの ID を決めて頼む(ラッパーが、自分の環境に無い ID で頼むため)
pub async fn request_as(sock: &Path, from: Option<String>, op: Op) -> Result<(Response, BufReader<UnixStream>)> {
    send(sock, from, op, Via::Cli).await
}

/// 表示などを補うための問い合わせ。操作の回数には数えない
pub async fn lookup(sock: &Path, op: Op) -> Result<Response> {
    Ok(send(sock, caller_session(), op, Via::Lookup).await?.0)
}

/// 前の版の本体は、知らない欄を捨てても成功を返す。CLI と道具で同じ返答を確かめる
pub fn ticket_recorded(res: &Response, wanted: &str) -> bool {
    res.ticket.as_deref() == Some(wanted)
}

pub fn blocks_shown(ask: &crate::ask::Ask, blocks: &str) -> bool {
    ask.background.as_deref().and_then(|s| s.lines().next())
        == Some(crate::question::stops_line(blocks.trim()).as_str())
}

/// 案ごとの効果と、くわしいことが伝わったか(前の版の本体は、読まずに捨てる)
pub fn effects_shown(ask: &crate::ask::Ask, effects: &[String], detail: Option<&str>) -> bool {
    (effects.is_empty() || ask.choices.iter().any(|c| c.effect.is_some()))
        && (detail.is_none_or(|d| d.trim().is_empty()) || ask.detail.is_some())
}

/// MCP が CLI と同じ口で頼む。呼び手を道具の入力で指定させない
pub async fn request_tool(sock: &Path, op: Op) -> Result<Response> {
    let from = caller_session().context("セッションの ID が無い")?;
    let wanted = match &op {
        Op::Ask { ticket, .. }
        | Op::NotifyUp { ticket, .. }
        | Op::TaskAct { act: proto::TaskAct::Plan { ticket, .. }, .. } => ticket.clone(),
        _ => None,
    };
    let blocks = match &op {
        Op::Ask { blocks, .. } => blocks.clone(),
        _ => None,
    };
    let told = match &op {
        Op::Ask { effects, detail, .. } => Some((effects.clone(), detail.clone())),
        _ => None,
    };
    let permit = matches!(op, Op::AskPermit { .. });
    let (mut res, _) = send(sock, Some(from), op, Via::Mcp).await?;
    let mut lost = Vec::new();
    if let Some((effects, detail)) = told
        && res.asks.as_ref().and_then(|a| a.first()).is_some_and(|a| !effects_shown(a, &effects, detail.as_deref()))
    {
        lost.push("effect・detail (効果・くわしいこと)");
    }
    if permit && res.asks.as_ref().and_then(|a| a.first()).is_some_and(|a| a.brief.is_none()) {
        lost.push("problem (課題)");
    }
    if wanted.is_some_and(|id| !ticket_recorded(&res, &id)) {
        lost.push("ticket (チケット)");
    }
    if let Some(blocks) = blocks {
        let ask = res.asks.as_ref().and_then(|a| a.first()).context("本体が聞いたことを返さなかった")?;
        if !blocks_shown(ask, &blocks) {
            lost.push("blocks (止まるもの)");
        }
    }
    if !lost.is_empty() {
        let id = res.asks.as_ref().and_then(|v| v.first()).map(|a| format!("(質問 {})", a.id)).unwrap_or_default();
        bail!("本体は頼みを受け付けた{id}が、{} が伝わっていない。重ねて送らず、本体の版を確かめる", lost.join("・"));
    }
    if !res.tool_recorded {
        let hint = res.hint.get_or_insert_default();
        hint.push_str("（操作は成功。前の版の本体か記録の失敗のため、MCP 経由の記録は未確認。再送しない）");
    }
    Ok(res)
}

/// 人への質問なら、使わないと決めた言葉が無いかを見る(CLI も MCP も、ここを通る)
fn check_terms(op: &Op) -> Result<()> {
    match op {
        Op::Ask { question, background, detail, blocks, choices, effects, .. } => crate::terms::check_question(
            [("質問", question.as_str())]
                .into_iter()
                .chain(choices.iter().map(|c| ("選択肢", c.as_str())))
                .chain(effects.iter().map(|e| ("効果", e.as_str())))
                .chain(detail.iter().map(|d| ("くわしいこと", d.as_str())))
                .chain(background.iter().map(|b| ("背景", b.as_str())))
                .chain(blocks.iter().map(|b| ("止まるもの", b.as_str()))),
        ),
        Op::AskPermit { draft, .. } => crate::terms::check_question(draft.texts()),
        _ => Ok(()),
    }
}

async fn send(sock: &Path, from: Option<String>, op: Op, via: Via) -> Result<(Response, BufReader<UnixStream>)> {
    check_terms(&op)?;
    let stream = match UnixStream::connect(sock).await {
        Ok(stream) => stream,
        // 本体だけが落ち、セッションが生き残ったとき。新しい置き場に本体を作ったり、送信した頼みを再送したりしない
        Err(_) if via == Via::Mcp && crate::data_dir().join("sessions.jsonl").is_file() => {
            ensure_server(sock, &crate::data_dir()).await?;
            UnixStream::connect(sock).await.with_context(|| format!("本体につなげない: {}", sock.display()))?
        }
        Err(e) => return Err(e).with_context(|| format!("本体につなげない: {}", sock.display())),
    };
    match stream.peer_cred() {
        Ok(c) if c.uid() == unsafe { libc::getuid() } => {}
        Ok(c) => bail!("ソケットの相手が別のユーザー(uid {})なので送らない: {}", c.uid(), sock.display()),
        Err(e) => bail!("ソケットの相手を確かめられない: {e}"),
    }
    let mut stream = BufReader::new(stream);
    let data = crate::data_dir()
        .into_os_string()
        .into_string()
        .map_err(|p| anyhow::anyhow!("UTF-8 でないデータの置き場は使えない: {}", p.to_string_lossy()))?;
    let from_dir = std::env::current_dir().ok().and_then(|d| d.into_os_string().into_string().ok());
    let mut line = serde_json::to_string(&Request { v: proto::VERSION, from, data: Some(data), from_dir, via, op })?;
    line.push('\n');
    stream.get_mut().write_all(line.as_bytes()).await?;
    let mut answer = String::new();
    if stream.read_line(&mut answer).await? == 0 {
        bail!("本体が答えずに切った");
    }
    let res: Response = serde_json::from_str(&answer).context("本体の答えが読めない")?;
    if !res.ok {
        bail!("{}", res.error.clone().unwrap_or_default());
    }
    Ok((res, stream))
}

/// 動いている本体が、画面が決めた今の garenne([`crate::session::garenne_for_core`])と違う garenne で動いていれば、
/// 止めて、今の garenne で立て直す(画面を更新したあとに、前の版の本体が動き続けないように)。止めたら true。
/// 本体は、ソケットの相手の PID から見つけ、その実行ファイルで比べる(口の版に寄らない。前の版の本体は、新しい頼みを
/// 読めないので)。止めないのは、ほかのデータの置き場の本体と、口の版が今の garenne より新しい本体(それを止めると、
/// その版で動いているセッションの頼みが通らなくなるので)。本体を止めても、セッションは持ち手の中で動き続ける
/// (mod と画面はつなぎ直す)。`newer_too` は、人がアプリを前の版に戻すとき(`scripts/app-swap.sh`)だけ:口の版が新しい本体も
/// 止める(その版で動いているセッションは、立て直すまで本体を呼べない)
pub async fn restart_stale_server(sock: &Path, data: &Path, newer_too: bool) -> Result<bool> {
    let Some(current) = crate::session::garenne_for_core(data) else { return Ok(false) };
    // 印が自分を指しているときだけ(画面が今のものにできなかったまま、前の印で入れ替えないように)
    let me = std::env::current_exe()?.canonicalize()?;
    if crate::wrap::nix_wrapper(&me).canonicalize().unwrap_or_else(|_| me.clone()) != current {
        return Ok(false);
    }
    // 段の中からは立て直せないので、止める前に断る
    garenne_pty::refuse_in_step(sock)?;
    let Ok(stream) = UnixStream::connect(sock).await else {
        // 本体が落ちたあとに戻すときも、動いているセッションが打つ garenne を、戻した版にそろえる
        if newer_too {
            crate::session::relink_session_bins(data, &me)?;
        }
        return Ok(false);
    };
    let cred = stream.peer_cred().context("ソケットの相手を確かめられない")?;
    if cred.uid() != unsafe { libc::getuid() } {
        bail!("ソケットの相手が別のユーザー(uid {})なので止めない: {}", cred.uid(), sock.display());
    }
    drop(stream);
    let pid = cred.pid().context("本体の PID が分からない")?;
    // 立った時刻を控える(止める前に、同じプロセスかを確かめる。PID が使い回されていないように)
    let started = crate::process::process_start(pid as u32)
        .with_context(|| format!("本体(PID {pid})の立った時刻が分からない"))?;
    // 実行ファイルが分からない(更新のあとの GC で消えた、など)ときは、前の版とみなす
    let exe = process_exe(pid as u32).map(|e| e.canonicalize().unwrap_or(e));
    // 今の garenne は Nix の包みを指すことがあり、動いている本体は包みの中身なので、包みにそろえて比べる
    if exe.as_ref().is_some_and(|e| crate::wrap::nix_wrapper(e).canonicalize().unwrap_or_else(|_| e.clone()) == current)
    {
        return Ok(false);
    }
    let exe = exe.map_or_else(|| "場所が分からない".to_string(), |e| e.display().to_string());
    // 口の版とデータの置き場を確かめる。同じ版なら、置き場の違う本体は頼みを断る。版が違えば、断りの文面から本体の
    // 版を読む(読めなければ、版を持つ前の古い本体とする)。違う版の本体は置き場を見ずに断るので、置き場は鍵で見る
    // 固まっている本体は答えない。前の版に戻すときは、それも止める(ふつうの立て直しでは、答えるのを待つ)
    let asked = request_as(sock, None, Op::ScreenSocket);
    let answer = match newer_too {
        true => tokio::time::timeout(Duration::from_secs(5), asked).await.ok(),
        false => Some(asked.await),
    };
    match answer {
        Some(Ok(_)) => {}
        None => {
            if !core_lock_held(data) {
                return Ok(false);
            }
            eprintln!("garenne: 本体が答えない。終わるのを 45 秒まで待ち、終わらなければ落とす");
        }
        Some(Err(e)) => {
            let msg = format!("{e:#}");
            let theirs = msg
                .split_once("口の版が合わない(本体 ")
                .and_then(|(_, r)| r.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u32>().ok());
            match theirs {
                // 古い版の本体と、止めてよいと言われた新しい版の本体:置き場は鍵で見る
                Some(v) if v < proto::VERSION || newer_too => {
                    if !core_lock_held(data) {
                        return Ok(false);
                    }
                }
                // 新しい版の本体は止めない
                Some(_) => return Ok(false),
                // 同じ版で、置き場が合い、画面用の口だけが無い本体は止める。それ以外(置き場が違う、入れ替え中、
                // 読めない断り)は止めない
                None if msg.contains("画面用の口で待てていない") => {}
                None => return Ok(false),
            }
        }
    }
    if crate::process::process_start(pid as u32) != Some(started) {
        bail!("本体(PID {pid})が入れ替わったので止めない");
    }
    eprintln!("garenne: 前の版の本体(PID {pid}、{exe})を止めて、{} で立て直す", current.display());
    unsafe { libc::kill(pid, libc::SIGTERM) };
    // 終わるのを 45 秒まで待つ(本体は、受けた頼みが済むのを 30 秒まで待ってから終わる)。終わらなければ諦める(重ねて
    // 立てないように)
    let mut deadline = std::time::Instant::now() + Duration::from_secs(45);
    let mut killed = false;
    while !core_ended(sock, data, pid).await {
        if std::time::Instant::now() >= deadline {
            // 前の版に戻すときは、終わらない本体を落とす(記録は、途中で落ちても読めるように書いている)
            if newer_too && !killed && crate::process::process_start(pid as u32) == Some(started) {
                killed = true;
                unsafe { libc::kill(pid, libc::SIGKILL) };
                deadline += Duration::from_secs(5);
                continue;
            }
            bail!("前の版の本体(PID {pid})が 45 秒で終わらない");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    ensure_server(sock, data).await?;
    // 立ったのが今の garenne かを確かめる(前の本体が終わった隙に、今の garenne を知らない前の版の CLI が、自分の版で
    // 立てることがある)
    if let Err(why) = server_runs(sock, &current).await {
        bail!("前の版の本体を止めたが、今の garenne で立ったことを確かめられない:{why}。画面を立ち上げ直す");
    }
    // 動いているセッションの PATH の garenne も、今の garenne に付け替える(前の版の garenne のままだと、新しい本体に
    // 口の版が合わないと断られるので)
    crate::session::relink_session_bins(data, &me)?;
    Ok(true)
}

/// 動いている本体が、今の garenne のものか。動いていなければ、それでよい(次に呼ばれたときに、今の garenne で立つ)
pub async fn runs_current(sock: &Path, data: &Path) -> Result<()> {
    let current = crate::session::garenne_for_core(data).context("どれが今の garenne かが決まっていない")?;
    if UnixStream::connect(sock).await.is_err() {
        return Ok(());
    }
    server_runs(sock, &current).await.map_err(|why| anyhow::anyhow!("本体を替えなかった:{why}"))
}

/// 止めた本体(`pid`)が終わり、口と鍵を手放したか。
///
/// プロセスが一覧から消えたかでは決めない。macOS は、終わるプロセスを先に一覧から消し、開いているファイルをそのあとで閉じるので、
/// 消えたあとも少しのあいだ(混んでいると長く)、待ち受けの口につながる。そこにつなぐと、終わりかけの本体を動いているとみなし、
/// 新しい本体を立てないままになる。口につながれば、答える相手が前の本体かどうかで、つながらなければ、データの置き場の鍵で見る
async fn core_ended(sock: &Path, data: &Path, pid: i32) -> bool {
    match UnixStream::connect(sock).await {
        // 前の本体が終わったあとに、ほかの呼び手が新しい本体を立てたなら、相手が違う
        Ok(s) => s.peer_cred().ok().and_then(|c| c.pid()).is_some_and(|p| p != pid),
        Err(_) => !core_lock_held(data),
    }
}

/// ソケットの本体が、`current`(今の garenne。Nix の包みにそろえたもの)で動いているか。違うか、分からなければ、そのわけ。
/// 分からないのは、立ったばかりで混んでいるだけのことがあるので、5 秒まで確かめ直す。違うと分かったら、すぐ返す
async fn server_runs(sock: &Path, current: &Path) -> Result<(), String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let exe = loop {
        match server_exe(sock).await {
            Ok(exe) => break exe,
            Err(why) if std::time::Instant::now() >= deadline => return Err(why),
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    };
    if crate::wrap::nix_wrapper(&exe).canonicalize().unwrap_or_else(|_| exe.clone()) == current {
        return Ok(());
    }
    Err(format!("別の版の garenne({})が先に立てた", exe.display()))
}

/// ソケットの本体の実行ファイル。分からなければ、そのわけ
async fn server_exe(sock: &Path) -> Result<PathBuf, String> {
    let stream = UnixStream::connect(sock).await.map_err(|e| format!("本体につなげない({e})"))?;
    let pid = stream.peer_cred().map_err(|e| format!("本体のプロセスが分からない({e})"))?.pid();
    let pid = pid.ok_or("本体のプロセスが分からない")?;
    let exe = process_exe(pid as u32).ok_or_else(|| format!("本体(PID {pid})の実行ファイルが分からない"))?;
    Ok(exe.canonicalize().unwrap_or(exe))
}

/// データの置き場の本体の鍵(`<データの置き場>/core.lock`)を、だれかが持っているか(試しに取って、すぐ放す)
fn core_lock_held(data: &Path) -> bool {
    use std::os::fd::AsRawFd;
    let Ok(f) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(data.join("core.lock"))
    else {
        return false;
    };
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) != 0 }
}

/// プロセスの実行ファイルの場所
#[cfg(target_os = "macos")]
pub(crate) fn process_exe(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let n = unsafe { libc::proc_pidpath(pid as libc::c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (n > 0).then(|| PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..n as usize])))
}

/// プロセスの実行ファイルの場所
#[cfg(not(target_os = "macos"))]
pub(crate) fn process_exe(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/exe")).ok()
}

/// 本体が動いていなければ、別のセッション(setsid)で立てる。呼び手が終わっても本体は残る
pub async fn ensure_server(sock: &Path, data: &Path) -> Result<()> {
    if UnixStream::connect(sock).await.is_ok() {
        return Ok(());
    }
    garenne_pty::refuse_in_step(sock)?;
    let log_path = {
        let mut p = sock.as_os_str().to_owned();
        p.push(".log");
        PathBuf::from(p)
    };
    if let Some(dir) = sock.parent() {
        garenne_pty::create_private_dir(dir)?;
    }
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&log_path)
        .with_context(|| format!("記録のファイルを開けない: {}", log_path.display()))?;
    let m = log.metadata()?;
    if !m.is_file() || m.uid() != unsafe { libc::getuid() } {
        bail!("記録のファイルが自分の普通のファイルでない: {}", log_path.display());
    }
    // 画面が決めた今の garenne で立てる(古い版の CLI やラッパーから呼ばれても、古い版の本体を立てないように)。
    // それで立たなければ(壊れている、など)、呼んだ garenne で立て直す
    let me = std::env::current_exe()?;
    let mut tries = vec![];
    if let Some(p) = crate::session::garenne_for_core_noisy(data)
        && p != me
    {
        tries.push(p);
    }
    tries.push(me);
    let last = tries.len() - 1;
    for (n, exe) in tries.into_iter().enumerate() {
        let mut child = match spawn_server(&exe, sock, data, &log) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("garenne: {}", crate::visible(&format!("{} で本体を立てられない: {e:#}", exe.display())));
                continue;
            }
        };
        // 立ち上がるのを 30 秒まで待つ。子が終わっても、5 秒は待ち続ける(同時に立てたほかの呼び手の本体が、データの
        // 置き場を取って立ち上がる途中のことがある。負けた子はすぐ終わるので)
        let mut up = false;
        let mut left = 300;
        while left > 0 {
            if UnixStream::connect(sock).await.is_ok() {
                up = true;
                break;
            }
            if left > 50 && matches!(child.try_wait(), Ok(Some(_))) {
                left = 50;
            }
            left -= 1;
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let alive = matches!(child.try_wait(), Ok(None));
        // 次の garenne に移るのは、子が終わったときだけ(遅いだけの今の garenne を止めて、古い版で立てないように)。
        // 動いたまま立ち上がらなければ、ここで諦める。今の garenne の子は止める(固まったものを残さないように)。
        // 最後の garenne は止めない(遅いだけなら、あとで立ち上がる。これまでと同じ)
        if !up && alive && n < last {
            eprintln!("garenne: {} の本体が 30 秒で立ち上がらないので止める", exe.display());
            let _ = child.kill();
        }
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        if up {
            return Ok(());
        }
        if alive {
            break;
        }
    }
    bail!("本体が立ち上がらない(記録: {})", log_path.display())
}

/// `exe serve` を別のセッション(setsid)で立てる。立ち上がるのは待たない(終わるのを見るため、子を返す)
fn spawn_server(exe: &Path, sock: &Path, data: &Path, log: &std::fs::File) -> Result<std::process::Child> {
    let mut cmd = std::process::Command::new(exe);
    // 本体は長く生きるので、呼んだ人の作業フォルダを使い続けない
    cmd.current_dir("/")
        .arg("serve")
        .env("GARENNE_CORE_SOCK", sock)
        .env("GARENNE_DATA_DIR", data)
        // 相対で指していても、作業フォルダを / に変えたあとで同じ場所になるよう、決めた場所で渡す
        .env("GARENNE_SCREEN_SOCK", crate::screen_socket_path(sock))
        // 本体は誰のセッションでもない
        .env_remove(crate::SESSION_ENV)
        .env_remove(crate::session::AGENT_ENV)
        .env_remove("GARENNE_STATUS_TOKEN")
        .env_remove(crate::queue::HELD_ENV)
        .env_remove(crate::queue::WEIGHT_ENV)
        // 1回だけの許し(シミュレーターを立ててよいという人の言葉)を、本体の立てるほかのものに渡さない
        .env_remove("GARENNE_IOS_SIM_SAID")
        .env_remove("IOS_SIM_TURN")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log.try_clone()?);
    // シェルのペインから立てても、本体にはラッパーの印を受け継がせない(本体が呼ぶ `codex queue` がラッパーを通って、
    // ペインのエージェントとして届け出ないように)
    let mut pane: std::collections::BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(k, _)| k == "PATH" || crate::session::PANE_VARS.contains(&k.as_str()))
        .collect();
    crate::session::strip_pane_env(&mut pane);
    for k in crate::session::PANE_VARS {
        cmd.env_remove(k);
    }
    if let Some(p) = pane.get("PATH") {
        cmd.env("PATH", p);
    }
    // エージェントの中から立てても、その会話の一時フォルダを、本体の立てるほかのものに渡さない
    if std::env::var(crate::claude_tmp::ENV).is_ok_and(|v| crate::claude_tmp::ours(&v)) {
        cmd.env_remove(crate::claude_tmp::ENV);
    }
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            // 呼び手がシグナルを止めていても(ラッパーは届け出のあいだ止める)、本体には受け継がせない
            let mut none: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::pthread_sigmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            Ok(())
        });
    }
    cmd.spawn().context("本体を立てられない")
}

//! Codex のセッションに声をかける(`codex queue`)。

use super::*;

/// `codex queue` の期限(固まっても、スレッドとプロセスが溜まり続けないように)
pub(super) const CODEX_QUEUE_TIMEOUT: Duration = Duration::from_secs(30);
/// 積むのに失敗したときにやり直す回数と間
pub(super) const CODEX_QUEUE_TRIES: u32 = 3;
pub(super) const CODEX_QUEUE_RETRY: Duration = Duration::from_secs(5);

/// `codex queue` を1本の作業スレッドで順に呼ぶ(呼び出しが重なって、結果の順が前後しないように)。
/// 積んでいる最中のセッションには重ねて積まない。直前に積めなかったセッションは覚えておき、次の知らせで積み直す
pub(super) struct CodexQueue {
    pub(super) tx: std::sync::mpsc::Sender<(std::path::PathBuf, String, String)>,
    pub(super) state: Arc<Mutex<QueueState>>,
}

#[derive(Default)]
pub(super) struct QueueState {
    pub(super) pending: std::collections::HashSet<String>,
    pub(super) failed: std::collections::HashSet<String>,
}

impl CodexQueue {
    /// `sock` と `data` は、声かけの文面に入れるこの本体の場所。`sessions` は、積む直前に役を確かめるのに使う
    pub(super) fn start(sock: String, data: String, sessions: Arc<Mutex<crate::session::Sessions>>) -> Arc<Self> {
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

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 直前に積めず、いまも積んでいる最中でない
    pub(super) fn failed(&self, session: &str) -> bool {
        let s = self.lock();
        s.failed.contains(session) && !s.pending.contains(session)
    }

    pub(super) fn push(&self, bin: std::path::PathBuf, session: String, thread: String) {
        if !self.lock().pending.insert(session.clone()) {
            return;
        }
        let _ = self.tx.send((bin, session, thread));
    }
}

/// 本体の garenne の絶対パス(声かけの文面に入れる)
pub(super) fn garenne_exe() -> String {
    std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "garenne".into())
}

/// `codex queue` を呼び、積めたかを返す。CODEX_HOME などは本体の環境のまま
pub(super) fn run_codex_queue(bin: &std::path::Path, session: &str, thread: &str, sock: &str, data: &str) -> bool {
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

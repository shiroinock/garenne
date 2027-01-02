//! Codex のセッションに声をかける(`codex queue`)。読む通知が無くなったら、積んだ声かけを消す(`codex app-server`)。
//!
//! Codex はターンのあいだ、積まれた文を実行しない。ターンの中で通知を読んでも、積んだ文は残り、あとで空の受信箱を読むターンに
//! なる(1回で、会話の全部が入力になる)。なので、キューにある声かけは、済んでいない通知があるあいだの1つだけにする。
//! 積んであるかは、いつも Codex に聞く(本体が別に覚えると、人が消したときなどに食い違い、声かけが届かなくなる)。

use super::*;

/// `codex queue` の期限(固まっても、スレッドとプロセスが溜まり続けないように)
pub(super) const CODEX_QUEUE_TIMEOUT: Duration = Duration::from_secs(30);
/// 積むのに失敗したときにやり直す回数と間
pub(super) const CODEX_QUEUE_TRIES: u32 = 3;
pub(super) const CODEX_QUEUE_RETRY: Duration = Duration::from_secs(5);

/// キューの一覧と削除(`codex app-server`)の期限。1本のスレッドで順に呼ぶので、固まると、ほかのセッションへの声かけもそのあいだ待つ。
/// ふだんは1秒かからない
const TIDY_TIMEOUT: Duration = Duration::from_secs(10);

/// Codex のキューにある、garenne の声かけの文を、済んでいない通知があるかに合わせる。1本の作業スレッドで順に呼ぶ(呼び出しが
/// 重なって、結果の順が前後しないように)。頼みには「どのセッションの、どの会話か」だけを入れ、足すか消すかは、順番が来たときの
/// 様子で決める(待つあいだに、読まれたり、止まったりするので)
pub(super) struct CodexQueue {
    tx: std::sync::mpsc::Sender<Target>,
    state: Arc<Mutex<QueueState>>,
}

/// 声かけを積む先:セッションの ID と、Codex のスレッドの ID
type Target = (String, String);

#[derive(Default)]
struct QueueState {
    /// 順番を待っている頼み。値は、足してよいか(通知が届いた・届け出た)。false なら、片付けるだけ
    waiting: std::collections::HashMap<Target, bool>,
    /// 直前に積めなかったセッション
    failed: std::collections::HashSet<String>,
    /// この本体が見た、セッションの終わりと始まり(true なら終わった)。無いものは、セッションの記録で決める
    ended: std::collections::HashMap<String, bool>,
}

/// 作業スレッドが、足すか消すかを決めるのに使うもの
pub(super) struct Worker {
    pub(super) bin: std::path::PathBuf,
    /// 声かけの文面に入れる、この本体の場所
    pub(super) sock: String,
    pub(super) data: String,
    pub(super) store: Arc<Mutex<Store>>,
    pub(super) sessions: Arc<Mutex<crate::session::Sessions>>,
}

/// キューにある声かけを、どうするか
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    /// 1つだけにする(無ければ足す)
    One,
    /// 全部消す
    Nothing,
    /// 触らない
    AsIs,
}

/// 決めるのに見るもの
#[derive(Clone, Copy, Default)]
struct Seen {
    unread: bool,
    /// スレッドが、いまのこのセッションの会話か
    current: bool,
    desk: bool,
    /// セッションの記録で、止まっている
    stopped: bool,
    /// この本体が見た終わり([`QueueState::ended`])
    ended: Option<bool>,
}

impl Seen {
    fn want(self) -> Want {
        match self {
            Seen { ended: Some(true), .. } | Seen { unread: false, .. } | Seen { current: false, .. } => Want::Nothing,
            // メインエージェントには、人が次に送ったときに要約を添える。前から止まっているものには、始め直して届け出たときに積む
            Seen { desk: true, .. } | Seen { stopped: true, ended: None, .. } => Want::AsIs,
            _ => Want::One,
        }
    }
}

impl CodexQueue {
    /// `worker` が無ければ(本体の PATH に codex が無ければ)、何も積まない
    pub(super) fn start(worker: Option<Worker>) -> Arc<Self> {
        let (tx, rx) = std::sync::mpsc::channel::<Target>();
        let q = Arc::new(CodexQueue { tx, state: Arc::default() });
        let state = q.state.clone();
        if let Some(w) = worker {
            std::thread::spawn(move || {
                for target in rx {
                    w.run(&state, &target);
                }
            });
        }
        q
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, QueueState> {
        lock(&self.state)
    }

    /// 直前に積めず、次の頼みも待っていない
    pub(super) fn failed(&self, session: &str) -> bool {
        let s = self.lock();
        s.failed.contains(session) && !s.waiting.iter().any(|((id, _), add)| id == session && *add)
    }

    /// 通知が届いた・届け出たので、声かけを1つ積む(もうあれば足さない)
    pub(super) fn push(&self, session: String, thread: String) {
        self.ask((session, thread), true);
    }

    /// 通知が読まれた・会話が替わったので、要らなくなった声かけを消す
    pub(super) fn tidy(&self, session: String, thread: String) {
        self.ask((session, thread), false);
    }

    /// セッションが始まって、会話を届け出た
    pub(super) fn began(&self, session: &str) {
        self.lock().ended.insert(session.to_string(), false);
    }

    /// セッションが終わった。会話 `thread` に残った声かけを消す(人があとで会話を開いても、実行されないように)
    pub(super) fn ended(&self, session: String, thread: String) {
        // 重ねて知らせられても、片付けるのは1回
        if self.lock().ended.insert(session.clone(), true) != Some(true) {
            self.tidy(session, thread);
        }
    }

    fn ask(&self, target: Target, add: bool) {
        use std::collections::hash_map::Entry;
        match self.lock().waiting.entry(target.clone()) {
            Entry::Occupied(mut e) => {
                *e.get_mut() |= add;
                return;
            }
            Entry::Vacant(e) => drop(e.insert(add)),
        }
        let _ = self.tx.send(target);
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Worker {
    fn run(&self, state: &Mutex<QueueState>, target: &Target) {
        // 先に外す(このあとに変わったことは、次の頼みとして入る)
        let Some(add) = lock(state).waiting.remove(target) else { return };
        // 失敗したら、間を置いて数回やり直す(そのあいだに届いた知らせでは積まないので、ここで諦めると次の知らせまで
        // 声かけが無いまま残る)
        let mut done = false;
        for attempt in 0..CODEX_QUEUE_TRIES {
            if attempt > 0 {
                std::thread::sleep(CODEX_QUEUE_RETRY);
            }
            // 待つあいだに読まれた・メインエージェントになった、などがあるので、毎回見る
            done = self.settle(state, target, add);
            if done {
                break;
            }
        }
        // 片付けるだけの頼みは、積めたかを変えない
        if !add {
            return;
        }
        let mut s = lock(state);
        if done {
            s.failed.remove(&target.0);
        } else {
            s.failed.insert(target.0.clone());
        }
    }

    /// キューを、いまの様子に合わせる。足そうとして失敗したら false
    fn settle(&self, state: &Mutex<QueueState>, (session, thread): &Target, add: bool) -> bool {
        let want = match self.look(state, session, thread) {
            Ok(seen) => seen.want(),
            Err(e) => {
                eprintln!("garenne: 通知の様子を読めないので、Codex のキューに触らない({session}): {e:#}");
                return true;
            }
        };
        // 片付けるだけの頼みでは足さない(あいだに届いた知らせの分は、別の頼みが入っている)
        if want == Want::AsIs || (want == Want::One && !add) {
            return true;
        }
        let left = self.tidy(session, thread, usize::from(want == Want::One)).unwrap_or_else(|e| {
            eprintln!("garenne: Codex のキューに残った声かけを片付けられない({session}、{thread}): {e}");
            0
        });
        want == Want::Nothing || left > 0 || run_codex_queue(&self.bin, session, thread, &self.sock, &self.data)
    }

    fn look(&self, state: &Mutex<QueueState>, session: &str, thread: &str) -> Result<Seen> {
        // 鍵は1つずつ取る(重ねると、ほかの所と取る順が違って止まることがある)
        let (unread, current) = {
            let mut store = lock(&self.store);
            let st = store.status(session)?;
            (st.arrived > st.read, store.codex_thread(session)?.as_deref() == Some(thread))
        };
        let (desk, stopped) = lock(&self.sessions)
            .get(session)
            .map_or((false, false), |r| (r.role == Some(crate::session::Role::Desk), r.stopped));
        Ok(Seen { unread, current, desk, stopped, ended: lock(state).ended.get(session).copied() })
    }

    /// キューにある `session` あての声かけを、`keep` 個まで残して消す。残した数を返す
    fn tidy(&self, session: &str, thread: &str, keep: usize) -> Result<usize, String> {
        let mut cmd = std::process::Command::new(&self.bin);
        cmd.arg("app-server");
        let mut server = crate::codex::app_server::AppServer::open(cmd, TIDY_TIMEOUT)?;
        let mut ours = server.queued(thread)?;
        ours.retain(|q| q.text.as_deref().is_some_and(|t| crate::codex::is_nudge(t, session)));
        for q in ours.iter().skip(keep) {
            // 消せなくても、残りは消す。1つは残っているので、重ねては足さない
            if let Err(e) = server.unqueue(thread, &q.id) {
                eprintln!("garenne: Codex のキューの声かけを消せない({session}、{thread}): {e}");
            }
        }
        Ok(ours.len().min(keep))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_to_do_with_the_nudges_in_the_queue() {
        let live = Seen { unread: true, current: true, ..Default::default() };
        assert_eq!(live.want(), Want::One);
        assert_eq!(Seen { unread: false, ..live }.want(), Want::Nothing);
        assert_eq!(Seen { current: false, ..live }.want(), Want::Nothing);
        assert_eq!(Seen { desk: true, ..live }.want(), Want::AsIs);
        // 終わったのを見たら、読んでいない通知があっても消す。始め直して届け出たら、また積む
        assert_eq!(Seen { ended: Some(true), ..live }.want(), Want::Nothing);
        assert_eq!(Seen { stopped: true, ended: Some(false), ..live }.want(), Want::One);
        // この本体が始まる前から止まっているものは、通知が届いても触らない
        assert_eq!(Seen { stopped: true, ..live }.want(), Want::AsIs);
    }

    /// ダミーの codex のフォルダ。`list-<ページ>` にその答えの `result` を置く。呼ばれた中身は `calls` に残る
    struct Dummy(std::path::PathBuf);

    impl Dummy {
        fn new(name: &str) -> (Dummy, Worker) {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("garenne-codex-queue-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("data")).unwrap();
            let bin = dir.join("codex");
            // 送る側の JSON は、serde_json がキーの順に並べて空白なしで書く
            let script = r#"#!/bin/sh
cd '@D@'
if [ "$1" = queue ]; then echo add >> calls; exit 0; fi
while read -r l; do
  id=$(printf '%s' "$l" | sed -n 's/^{"id":\([0-9]*\),.*/\1/p')
  case "$l" in
  *thread/queue/list*'"cursor":"1"'*) printf '{"id":%s,"result":%s}\n' "$id" "$(cat list-1)";;
  *thread/queue/list*) printf '{"id":%s,"result":%s}\n' "$id" "$(cat list-0)";;
  *thread/queue/delete*)
    printf '%s\n' "$l" | sed 's/.*"queuedSubmissionId":"\([^"]*\)".*/delete \1/' >> calls
    if [ -e fail-delete ]; then printf '{"error":{"code":-32603,"message":"no"},"id":%s}\n' "$id"
    else printf '{"id":%s,"result":{"deleted":true}}\n' "$id"; fi;;
  esac
done
"#;
            let src = dir.join("codex.src");
            std::fs::write(&src, script.replace("@D@", dir.to_str().unwrap())).unwrap();
            std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o755)).unwrap();
            // 書いたファイルをそのまま実行すると、並んで動くテストの子が開いたままのことがある(Text file busy)
            assert!(std::process::Command::new("cp").arg("-p").args([&src, &bin]).status().unwrap().success());
            let data = dir.join("data");
            let mut store = Store::new(data.clone()).unwrap();
            store.register_codex("a", "t").unwrap();
            let w = Worker {
                bin,
                sock: "/s".into(),
                data: "/d".into(),
                store: Arc::new(Mutex::new(store)),
                sessions: Arc::new(Mutex::new(crate::session::Sessions::load(&data).unwrap())),
            };
            (Dummy(dir), w)
        }

        fn list(&self, page: u32, items: &[(&str, &str)], next: serde_json::Value) {
            let data: Vec<_> = items
                .iter()
                .map(|(id, text)| serde_json::json!({ "id": id, "input": [{ "type": "text", "text": text }] }))
                .collect();
            let page = self.0.join(format!("list-{page}"));
            std::fs::write(page, serde_json::json!({ "data": data, "nextCursor": next }).to_string()).unwrap();
        }

        fn calls(&self) -> Vec<String> {
            let text = std::fs::read_to_string(self.0.join("calls")).unwrap_or_default();
            let _ = std::fs::remove_file(self.0.join("calls"));
            text.lines().map(String::from).collect()
        }
    }

    impl Drop for Dummy {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn notice(w: &Worker) {
        lock(&w.store).notify("a", "b", proto::Kind::Info, "x".into(), None, None, None).unwrap();
    }

    fn nudge() -> String {
        crate::codex::nudge("a", "/s", "/d", "/g")
    }

    #[test]
    fn nudges_on_every_page_are_cleared() {
        let (d, w) = Dummy::new("pages");
        let (target, state) = (("a".to_string(), "t".to_string()), Mutex::default());
        let n = nudge();
        d.list(0, &[("q1", &n), ("q2", "人の文")], "1".into());
        d.list(1, &[("q3", &n)], serde_json::Value::Null);
        assert!(w.settle(&state, &target, false));
        assert_eq!(d.calls(), ["delete q1", "delete q3"]);
        // 読んでいない通知があれば、2ページめにあるものも数えて1つだけ残し、足さない
        notice(&w);
        assert!(w.settle(&state, &target, true));
        assert_eq!(d.calls(), ["delete q3"]);
    }

    #[test]
    fn a_nudge_that_cannot_be_deleted_is_not_added_again() {
        let (d, w) = Dummy::new("delete");
        let (target, state) = (("a".to_string(), "t".to_string()), Mutex::default());
        let n = nudge();
        std::fs::write(d.0.join("fail-delete"), "").unwrap();
        d.list(0, &[("q1", &n), ("q2", &n)], serde_json::Value::Null);
        // 1つ消せなくても、残りも消そうとする
        assert!(w.settle(&state, &target, false));
        assert_eq!(d.calls(), ["delete q1", "delete q2"]);
        notice(&w);
        assert!(w.settle(&state, &target, true));
        assert_eq!(d.calls(), ["delete q2"]);
    }

    #[test]
    fn tidying_neither_adds_a_nudge_nor_forgets_a_failed_one() {
        let (d, w) = Dummy::new("tidy");
        let target = ("a".to_string(), "t".to_string());
        let state = Mutex::new(QueueState::default());
        d.list(0, &[], serde_json::Value::Null);
        notice(&w);
        lock(&state).failed.insert("a".into());
        lock(&state).waiting.insert(target.clone(), false);
        w.run(&state, &target);
        assert!(d.calls().is_empty() && lock(&state).failed.contains("a"));
        lock(&state).waiting.insert(target.clone(), true);
        w.run(&state, &target);
        assert!(d.calls() == ["add"] && !lock(&state).failed.contains("a"));
    }
}

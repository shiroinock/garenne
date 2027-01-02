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
    /// 順番を待っている頼み
    waiting: std::collections::HashMap<Target, Why>,
    /// 直前に積めなかったもの
    failed: std::collections::HashSet<Target>,
    /// この本体が動いているのを見た、セッションごとのいちばん新しい起動
    runs: std::collections::HashMap<String, Run>,
}

/// 頼んだわけ(どちらでもなければ、片付けるだけ)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Why {
    /// 足してよい(通知が届いた・動いているのを見た)
    add: bool,
    /// そのセッションが、自分で受信箱を読んだ
    read: bool,
}

/// セッションの1回の起動。同じ ID で始め直すことがあるので、終わりがどの起動のものかを見分ける
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Run {
    started_ms: u64,
    life: Life,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Life {
    Running,
    /// 動いているのをこの本体が見ていて、終わった
    Ended,
    /// この本体が見たときには、もう終わっていた(前から残っている文を消すかは、人が決める)
    EndedBefore,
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

/// 片付けた結果
struct Tidied {
    /// 残すものが、キューにあった
    kept: bool,
    all_deleted: bool,
}

/// 決めるのに見るもの
#[derive(Clone, Copy, Default)]
struct Seen {
    unread: bool,
    /// スレッドが、いまのこのセッションの会話か
    current: bool,
    desk: bool,
    /// セッションの記録がある
    known: bool,
    /// いまの起動の様子(分からなければ None)
    life: Option<Life>,
    /// 頼んだわけが、そのセッションが受信箱を読んだこと
    read: bool,
}

impl Seen {
    fn want(self) -> Want {
        match self {
            // 自分で読んだのだから、読むものの無い声かけは、どの起動が積んだものでも要らない(終わった会話を人が開いて、残っていた
            // 声かけが実行されたときも、残りを続けて実行させない)
            Seen { read: true, unread: false, .. } => Want::Nothing,
            Seen { life: Some(Life::EndedBefore), .. } => Want::AsIs,
            Seen { life: Some(Life::Ended), .. } => Want::Nothing,
            // 動いているか分からないものは、消さない。読むものがあれば足す(通知が読まれないままになるほうが困るので)
            Seen { known: true, life: None, unread, current, desk, .. } if !unread || !current || desk => Want::AsIs,
            Seen { unread: false, .. } | Seen { current: false, .. } => Want::Nothing,
            // メインエージェントには、人が次に送ったときに要約を添える
            Seen { desk: true, .. } => Want::AsIs,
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
    pub(super) fn failed(&self, session: &str, thread: &str) -> bool {
        let (s, target) = (self.lock(), (session.to_string(), thread.to_string()));
        s.failed.contains(&target) && !s.waiting.get(&target).is_some_and(|why| why.add)
    }

    /// 通知が届いた・届け出たので、声かけを1つ積む(もうあれば足さない)
    pub(super) fn push(&self, session: String, thread: String) {
        self.ask((session, thread), Why { add: true, read: false });
    }

    /// 会話が替わった・通知を移した・終わったので、要らなくなった声かけを消す
    pub(super) fn tidy(&self, session: String, thread: String) {
        self.ask((session, thread), Why::default());
    }

    /// セッションが、自分の通知を読んだ。読むものが無くなっていれば、声かけを消す
    pub(super) fn read(&self, session: String, thread: String) {
        self.ask((session, thread), Why { add: false, read: true });
    }

    /// 起動 `started_ms` のセッションが、会話を届け出た(一覧で終わって見えていても、動いている)
    pub(super) fn began(&self, session: &str, started_ms: u64) {
        let mut s = self.lock();
        if s.runs.get(session).is_none_or(|r| r.started_ms <= started_ms) {
            s.runs.insert(session.to_string(), Run { started_ms, life: Life::Running });
        }
    }

    /// 起動 `started_ms` のセッションは、初めて見たときには、もう終わっていた
    pub(super) fn ended_before(&self, session: &str, started_ms: u64) {
        if self.is_new(session, started_ms) {
            self.lock().runs.insert(session.to_string(), Run { started_ms, life: Life::EndedBefore });
        }
    }

    /// 起動 `started_ms` のセッションが、動いているのを見た。この起動を見たのが初めてなら true
    pub(super) fn runs(&self, session: &str, started_ms: u64) -> bool {
        // 終わったと分かった起動を、遅れて読んだ一覧で、動いていることにしない
        let first = self.is_new(session, started_ms);
        if first {
            self.began(session, started_ms);
        }
        first
    }

    /// 起動 `started_ms` のセッションを、まだ見ていないか
    pub(super) fn is_new(&self, session: &str, started_ms: u64) -> bool {
        self.lock().runs.get(session).is_none_or(|r| r.started_ms < started_ms)
    }

    /// 起動 `started_ms` のセッションを、動いていると覚えているか
    pub(super) fn saw(&self, session: &str, started_ms: u64) -> bool {
        self.lock().runs.get(session) == Some(&Run { started_ms, life: Life::Running })
    }

    /// 起動 `started_ms` のセッションが終わった。会話 `thread` に残った声かけを消す(人があとで会話を開いても、実行されないように)
    pub(super) fn ended(&self, session: String, started_ms: u64, thread: String) {
        {
            let mut s = self.lock();
            // 調べるあいだに始め直されていたら、触らない
            let Some(run) = s.runs.get_mut(&session).filter(|r| r.started_ms == started_ms && r.life == Life::Running)
            else {
                return;
            };
            run.life = Life::Ended;
        }
        self.tidy(session, thread);
    }

    fn ask(&self, target: Target, why: Why) {
        use std::collections::hash_map::Entry;
        match self.lock().waiting.entry(target.clone()) {
            Entry::Occupied(mut e) => {
                let was = *e.get();
                e.insert(Why { add: was.add || why.add, read: was.read || why.read });
                return;
            }
            Entry::Vacant(e) => drop(e.insert(why)),
        }
        let _ = self.tx.send(target);
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 記録で、終わったと言えるか。シェルのペインのものは、ラッパーだけが消えて Codex は動いていることがあるので、言えない
pub(super) fn ended_for_sure(r: &crate::session::SessionRec) -> bool {
    r.stopped && !r.pane
}

impl Worker {
    fn run(&self, state: &Mutex<QueueState>, target: &Target) {
        // 先に外す(このあとに変わったことは、次の頼みとして入る)
        let Some(why) = lock(state).waiting.remove(target) else { return };
        // 失敗したら、間を置いて数回やり直す(そのあいだに届いた知らせでは積まないので、ここで諦めると次の知らせまで
        // 声かけが無いまま残る)
        let mut done = false;
        for attempt in 0..CODEX_QUEUE_TRIES {
            if attempt > 0 {
                std::thread::sleep(CODEX_QUEUE_RETRY);
            }
            // 待つあいだに読まれた・メインエージェントになった、などがあるので、毎回見る
            done = self.settle(state, target, why);
            if done {
                break;
            }
        }
        // 片付けるだけの頼みは、積めたかを変えない
        if !why.add {
            return;
        }
        let mut s = lock(state);
        if done {
            s.failed.remove(target);
        } else {
            s.failed.insert(target.clone());
        }
    }

    /// キューを、いまの様子に合わせる。様子を読めなかったか、足せなかったか、終わったセッションの分を消せなかったら(次に消す機会が無い)false
    fn settle(&self, state: &Mutex<QueueState>, (session, thread): &Target, why: Why) -> bool {
        let (want, ended) = match self.look(state, session, thread, why) {
            Ok(seen) => (seen.want(), seen.life == Some(Life::Ended)),
            Err(e) => {
                eprintln!("garenne: 通知の様子を読めないので、Codex のキューに触らない({session}): {e:#}");
                return false;
            }
        };
        // 片付けるだけの頼みでは足さない(あいだに届いた知らせの分は、別の頼みが入っている)
        if want == Want::AsIs || (want == Want::One && !why.add) {
            return true;
        }
        let keep = (want == Want::One).then(|| crate::codex::nudge(session, &self.sock, &self.data, &garenne_exe()));
        let tidied = self.tidy(session, thread, keep.as_deref());
        if let Err(e) = &tidied {
            eprintln!("garenne: Codex のキューに残った声かけを片付けられない({session}、{thread}): {e}");
        }
        let Some(nudge) = keep else { return !ended || tidied.is_ok_and(|t| t.all_deleted) };
        // 一覧を待つあいだに、メインエージェントになった・読まれた・終わったなら、足さない
        tidied.is_ok_and(|t| t.kept)
            || self.look(state, session, thread, why).is_ok_and(|s| s.want() != Want::One)
            || run_codex_queue(&self.bin, thread, &nudge)
    }

    fn look(&self, state: &Mutex<QueueState>, session: &str, thread: &str, why: Why) -> Result<Seen> {
        // 鍵は1つずつ取る(重ねると、ほかの所と取る順が違って止まることがある)
        let (unread, current) = {
            let mut store = lock(&self.store);
            let st = store.status(session)?;
            (st.arrived > st.read, store.codex_thread(session)?.as_deref() == Some(thread))
        };
        let rec = lock(&self.sessions).get(session).map(|r| {
            (r.role == Some(crate::session::Role::Desk), r.started_ms, ended_for_sure(r).then_some(Life::EndedBefore))
        });
        let (desk, at, recorded) = rec.unwrap_or_default();
        let life = lock(state).runs.get(session).filter(|r| r.started_ms == at).map(|r| r.life).or(recorded);
        Ok(Seen { unread, current, desk, known: rec.is_some(), life, read: why.read })
    }

    /// キューにある `session` あての声かけを消す。`keep` と同じ文は、1つだけ残す
    /// (前のバージョンの garenne を指す文は、もう実行できないことがあるので、残すものに数えない)
    fn tidy(&self, session: &str, thread: &str, keep: Option<&str>) -> Result<Tidied, String> {
        let mut cmd = std::process::Command::new(&self.bin);
        cmd.arg("app-server");
        let mut server = crate::codex::app_server::AppServer::open(cmd, TIDY_TIMEOUT)?;
        let mut done = Tidied { kept: false, all_deleted: true };
        for q in server.queued(thread)? {
            let Some(text) = q.text.filter(|t| crate::codex::is_nudge(t, session, &self.sock, &self.data)) else {
                continue;
            };
            if !done.kept && keep == Some(&text) {
                done.kept = true;
            } else if let Err(e) = server.unqueue(thread, &q.id) {
                // 消せなくても、残りは消す
                done.all_deleted = false;
                eprintln!("garenne: Codex のキューの声かけを消せない({session}、{thread}): {e}");
            }
        }
        Ok(done)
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
fn run_codex_queue(bin: &std::path::Path, thread: &str, message: &str) -> bool {
    use std::os::unix::process::CommandExt;
    let child = std::process::Command::new(bin)
        // 期限で止めるときに、子が立てた孫(npm 版のランチャーの先の本体など)も一緒に止められるよう、組を分ける
        .process_group(0)
        // ID が - で始まってもオプションと読まれないよう、= でつなぐ
        .args(["queue", &format!("--thread={thread}"), "--message", message])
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

    const ADD: Why = Why { add: true, read: false };

    #[test]
    fn what_to_do_with_the_nudges_in_the_queue() {
        let live = Seen { unread: true, current: true, ..Default::default() };
        assert_eq!(live.want(), Want::One);
        assert_eq!(Seen { unread: false, ..live }.want(), Want::Nothing);
        assert_eq!(Seen { current: false, ..live }.want(), Want::Nothing);
        assert_eq!(Seen { desk: true, ..live }.want(), Want::AsIs);
        let on = |life| Seen { known: true, life, ..live };
        // 終わったのを見たら、読んでいない通知があっても消す。始め直したら、また積む
        assert_eq!(on(Some(Life::Ended)).want(), Want::Nothing);
        assert_eq!(on(Some(Life::Running)).want(), Want::One);
        // 前から終わっていたものには、通知が届いても、移されても触らない
        let before = on(Some(Life::EndedBefore));
        assert_eq!(before.want(), Want::AsIs);
        assert_eq!(Seen { unread: false, ..before }.want(), Want::AsIs);
        // 分からないものには、届いた通知の分だけを足す
        assert_eq!(on(None).want(), Want::One);
        assert_eq!(Seen { unread: false, ..on(None) }.want(), Want::AsIs);
        assert_eq!(Seen { desk: true, ..on(None) }.want(), Want::AsIs);
        // 自分で読んだなら、どれでも消す
        for life in [None, Some(Life::EndedBefore), Some(Life::Running)] {
            assert_eq!(Seen { unread: false, read: true, ..on(life) }.want(), Want::Nothing);
        }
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
        crate::codex::nudge("a", "/s", "/d", &garenne_exe())
    }

    #[test]
    fn nudges_on_every_page_are_cleared() {
        let (d, w) = Dummy::new("pages");
        let (target, state) = (("a".to_string(), "t".to_string()), Mutex::default());
        let n = nudge();
        d.list(0, &[("q1", &n), ("q2", "人の文")], "1".into());
        d.list(1, &[("q3", &n)], serde_json::Value::Null);
        assert!(w.settle(&state, &target, Why::default()));
        assert_eq!(d.calls(), ["delete q1", "delete q3"]);
        // 読んでいない通知があれば、2ページめにあるものも数えて1つだけ残し、足さない
        notice(&w);
        assert!(w.settle(&state, &target, ADD));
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
        assert!(w.settle(&state, &target, Why::default()));
        assert_eq!(d.calls(), ["delete q1", "delete q2"]);
        notice(&w);
        assert!(w.settle(&state, &target, ADD));
        assert_eq!(d.calls(), ["delete q2"]);
    }

    #[test]
    fn tidying_neither_adds_a_nudge_nor_forgets_a_failed_one() {
        let (d, w) = Dummy::new("tidy");
        let target = ("a".to_string(), "t".to_string());
        let state = Mutex::new(QueueState::default());
        d.list(0, &[], serde_json::Value::Null);
        notice(&w);
        lock(&state).failed.insert(target.clone());
        lock(&state).waiting.insert(target.clone(), Why::default());
        w.run(&state, &target);
        assert!(d.calls().is_empty() && lock(&state).failed.contains(&target));
        lock(&state).waiting.insert(target.clone(), ADD);
        w.run(&state, &target);
        assert!(d.calls() == ["add"] && !lock(&state).failed.contains(&target));
    }

    #[test]
    fn a_nudge_of_an_older_garenne_is_replaced() {
        let (d, w) = Dummy::new("older");
        let (target, state) = (("a".to_string(), "t".to_string()), Mutex::default());
        let older = crate::codex::nudge("a", "/s", "/d", "/nix/store/gone/garenne");
        let elsewhere = crate::codex::nudge("a", "/s2", "/d2", &garenne_exe());
        d.list(0, &[("q1", &older), ("q2", &elsewhere)], serde_json::Value::Null);
        notice(&w);
        assert!(w.settle(&state, &target, ADD));
        assert_eq!(d.calls(), ["delete q1", "add"]);
    }

    #[test]
    fn an_end_counts_only_for_the_run_that_was_seen() {
        let q = CodexQueue::start(None);
        let run = |id: &str| q.lock().runs.get(id).copied();
        // 動いているのを見ていないもの(本体が止まっているあいだに終わった)
        q.ended("a".into(), 1, "t".into());
        assert!(run("a").is_none() && q.lock().waiting.is_empty());
        assert!(q.runs("a", 1) && !q.runs("a", 1));
        q.ended("a".into(), 1, "t".into());
        assert_eq!(run("a"), Some(Run { started_ms: 1, life: Life::Ended }));
        assert_eq!(q.lock().waiting.len(), 1);
        // 遅れて読んだ一覧では戻らず、始め直したら戻る。前の起動の終わりが遅れて来ても、変わらない
        q.runs("a", 1);
        assert!(!q.saw("a", 1));
        q.runs("a", 2);
        q.ended("a".into(), 1, "t".into());
        q.began("a", 1);
        assert!(q.saw("a", 2));
    }

    #[test]
    fn what_an_ended_session_could_not_delete_is_tried_again() {
        let (d, w) = Dummy::new("ended");
        let target = ("a".to_string(), "t".to_string());
        let run = Run { started_ms: 0, life: Life::Ended };
        let state = Mutex::new(QueueState { runs: [("a".to_string(), run)].into(), ..Default::default() });
        d.list(0, &[("q1", &nudge())], serde_json::Value::Null);
        std::fs::write(d.0.join("fail-delete"), "").unwrap();
        notice(&w);
        assert!(!w.settle(&state, &target, Why::default()));
        std::fs::remove_file(d.0.join("fail-delete")).unwrap();
        assert!(w.settle(&state, &target, Why::default()));
        assert_eq!(d.calls(), ["delete q1", "delete q1"]);
    }

    #[test]
    fn a_nudge_is_tried_again_when_the_inbox_cannot_be_read() {
        let (_d, w) = Dummy::new("unread");
        let broken = ("../x".to_string(), "t".to_string());
        assert!(!w.settle(&Mutex::default(), &broken, ADD));
    }

    #[test]
    fn clearing_another_conversation_keeps_the_failure_of_this_one() {
        let (d, w) = Dummy::new("other");
        let (q, now, old) =
            (CodexQueue::start(None), ("a".to_string(), "t".to_string()), ("a".to_string(), "t0".to_string()));
        d.list(0, &[], serde_json::Value::Null);
        notice(&w);
        q.lock().failed.insert(now.clone());
        q.lock().waiting.insert(old.clone(), ADD);
        w.run(&q.state, &old);
        assert!(q.failed("a", "t") && !q.failed("a", "t0"));
    }

    #[test]
    fn a_stopped_pane_is_not_taken_as_ended() {
        let rec = |pane, stopped| crate::session::SessionRec {
            pane,
            stopped,
            ..crate::session::SessionRec::new(
                "a".into(),
                crate::session::Agent::Codex,
                "p".into(),
                "/s".into(),
                "/".into(),
            )
        };
        assert!(ended_for_sure(&rec(false, true)));
        assert!(!ended_for_sure(&rec(true, true)) && !ended_for_sure(&rec(false, false)));
    }
}

//! CLI、画面、スマホから依頼を受け、セッションやタスクの状態を更新する。
//! 定期的に PR や利用量を確認し、人やエージェントに変化を通知する。
//! 操作を受ける関数は以下から、判断の条件や記録の形式は lib.rs の一覧から探せる。
//!
//! # 目的から探す
//! - セッションを起動する → `start::start`
//! - PTY に依頼する → `pty::pty_request`
//! - チケットを操作する → `tickets::ticket_op`
//! - タスクを操作する → `tasks::task_op`
//! - PR の状態を再取得する → `tasks::refresh_prs`
//! - ワークフローを進める → `flows::kick_flow`
//! - 工程の制限時間を調べる → `steps::step_timeout`
//! - タスクを片付ける → `cleanup::clean_task`
//! - 人に質問する → `questions::question_op`
//! - 通知を一度だけ送る → `deliver::core_notify_once`
//!
//! # セッションと PTY
//! - `start` — 認証や作業場所を確認してセッションを起動する
//! - `relaunch` — 稼働中のセッションを再起動する。終了後は `resume_session` で同じ ID と会話を再開する
//! - `claim` — `garenne resume` とシェルのペインからの登録が同じ会話を同時に始めるのを防ぐ
//! - `adopt` — シェルから起動したエージェントを登録、解除、再起動する
//! - `sessions` — 稼働中のセッションを探し、依頼を振り分ける
//! - `roles` — セッションのロールを付ける、外す、移す
//! - `remind` — 会話の圧縮や再開の後にロールや作業の決まりを再送する
//! - `pty` — garenne-pty に依頼し、セッション一覧を更新する
//! - `codex_queue` — Codex のセッションにメッセージを追加する
//!
//! # チケットと定期作業
//! - `tickets` — チケットを作成、編集し、次の仕事を選んで渡す
//! - `cloud` — クラウドに出すチケットを選び、依頼状況を記録する
//! - `naming` — 短い名前のないチケットに自動で名前を付ける
//! - `room` — タスクリードを追加できるか調べ、空きができたら通知する
//! - `routines` — 定刻や人の指定でチケットを作り、定期作業を有効化、停止する
//! - `runs` — 定刻またはブランチへの push で動く GitHub Actions の失敗をメインエージェントに通知する
//! - `reverts` — 完了後に PR が取り消されたチケットを通知する
//!
//! # タスクとワークフロー
//! - `task_new` — タスクを開始する
//! - `tasks` — タスクの一覧や詳細を取得し、予定の PR や決定を記録する
//! - `flows` — タスクのワークフローを進め、修正後の変更を確認する
//! - `follow` — タスクリードの会話が別の ID のセッションに移ったら、タスクのタスクリードもそちらに替える
//! - `steps` — 工程の種類に応じてコマンドやレビューを実行する
//! - `gate_steps` — PR を提出し、次の工程に進めるか検査する
//! - `merge_steps` — マージを実行し、残る指摘を issue にする
//! - `watch` — PR の状態を再取得し、閉じた PR の扱いを人に聞く
//! - `cleanup` — 残る変更を確かめ、セッションを止めて作業場所を空ける
//!
//! # 質問と通知
//! - `questions` — 人に質問を出し、一覧、取り下げ、回答を受け付ける
//! - `permits` — GitHub の状態に合わせて許可の質問を作成、更新、取り下げる
//! - `requests` — 記録と方針を確認して人にレビューを依頼する
//! - `scope` — 任せる範囲を表示、変更し、関係するセッションに通知する
//! - `deliver` — 通知の宛先を選んで配達する
//! - `wake` — 新しい仕事や報告、質問が届いたらメインエージェントを起こす
//!
//! # 画面とスマホ
//! - `screen_conn` — 画面との接続や通知の購読を維持する
//! - `board` — 画面に出すチケットと定期作業の一覧を作る
//! - `page` — 仕事の詳細画面に必要な記録を集める
//! - `pause` — 人が決めた、タスクの中断と、その解除
//! - `phone` — tailnet からスマホの HTTP リクエストを受ける
//! - `operate` — スマホからターミナルにつないで操作する
//!
//! # 負荷と保守
//! - `queue` — 重い処理を受け付け、順番に開始し、終了を確認する
//! - `load` — この Mac の負荷を定期的に記録する
//! - `usage` — 利用量を定期的に取得し、記録して画面に送る
//! - `waits` — タスクリードが作業を止めた理由を調べて記録する
//! - `calls` — ツールの利用回数を呼び出し経路ごとに数える
//! - `disk` — ディスクの空きが減ったら古いビルド結果を片付ける
//! - `leftover` — 終了したセッションが残したプロセスを定期的に探す
//! - `windows` — エージェントが起動したアプリのウィンドウを監視する

use crate::access;
use crate::process::{group_alive, proc_gone, process_start};
use crate::proto::{self, Op, Request, Response, STOPPING, Status};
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

mod adopt;
mod board;
mod calls;
mod claim;
mod cleanup;
mod cloud;
mod codex_queue;
mod deliver;
mod disk;
mod flows;
mod follow;
mod gate_steps;
mod leftover;
mod load;
mod merge_steps;
mod naming;
mod operate;
mod page;
mod pause;
mod permits;
mod phone;
mod pty;
mod questions;
mod queue;
mod relaunch;
mod remind;
mod requests;
mod reverts;
mod roles;
mod room;
mod routines;
mod runs;
mod scope;
mod screen_conn;
mod sessions;
mod start;
mod steps;
mod task_new;
mod tasks;
mod tickets;
mod usage;
mod waits;
mod wake;
mod watch;
mod windows;

use adopt::*;
use board::*;
use cleanup::*;
use cloud::*;
use codex_queue::*;
use deliver::*;
use flows::*;
use gate_steps::*;
use load::*;
use merge_steps::*;
use naming::*;
use page::*;
use phone::*;
use pty::*;
use questions::*;
use queue::*;
use roles::*;
use room::*;
use routines::*;
use scope::*;
use screen_conn::*;
use sessions::*;
use start::*;
use steps::*;
use task_new::*;
use tasks::*;
use tickets::*;
use usage::*;
use waits::*;
use wake::*;
use watch::*;

/// 頼みの1行の上限(本文を含む)
const MAX_LINE: u64 = 8 << 20;

struct Core {
    /// 受けて、まだ答えていない頼みの数(SIGTERM のあと、済むのを待つため)
    busy: Arc<std::sync::atomic::AtomicUsize>,
    /// SIGTERM を受けて、終わろうとしている(新しい頼みは断る)
    stopping: std::sync::atomic::AtomicBool,
    store: Arc<Mutex<Store>>,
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
    /// 起動し直している途中のセッション
    again: Mutex<std::collections::BTreeSet<String>>,
    /// 始めているところの会話
    claims: Mutex<claim::Claims>,
    /// ラッパーが、起動し直す引数を取りに来たセッション(頼むときに外す)
    renewed: Mutex<std::collections::BTreeSet<String>>,
    /// タスクの記録
    tasks: Mutex<crate::task::Tasks>,
    /// エージェントが人に聞いたことの記録
    questions: Mutex<crate::question::Questions>,
    /// 人に見せた、読んでいない出来事の一覧。人が読んだ印のファイルを、1つずつ読み書きする鍵も兼ねる
    reading: Arc<Mutex<crate::since::Shown>>,
    /// 重い処理の列
    heavy_queue: Mutex<crate::queue::Queue>,
    /// 実行先に聞いたこと
    sites: Mutex<queue::Sites>,
    /// チケットの記録
    tickets: Mutex<crate::ticket::Tickets>,
    /// チケットを変える頼みを1つずつにする鍵(同じチケットを2人に渡さず、リードの上限も越えないように)
    giving: tokio::sync::Mutex<()>,
    /// タスクリードの付け替えを、1つずつにする([`follow`])。中身は、通知を移せないわけを最後に出した、前のタスクリードとその文
    following: tokio::sync::Mutex<std::collections::BTreeMap<String, String>>,
    /// 開いているが、リードが何かするまで進まない PR の URL(CI が落ちた・下書き・ぶつかっている)
    stuck_prs: Mutex<std::collections::BTreeSet<String>>,
    /// routine のオンとオフ・書いた回の記録
    routines: Mutex<crate::routine::Routines>,
    /// 人が決めた、任せる範囲の表
    scope: Mutex<crate::scope::Scope>,
    /// 表が変わったことを知らせるのを1つずつにする鍵(同じことを2度知らせないように)
    telling_scope: tokio::sync::Mutex<()>,
    usage: Mutex<crate::usage::Usage>,
    /// 使用量の見込み。使用量を聞くたびに作り直す
    paces: Mutex<Vec<crate::pace::UsagePace>>,
    subagents: Mutex<crate::subagents::Subagents>,
    /// 渡せるチケットで窓口を起こすきっかけ
    wake: Wake,
    /// 公開のリポジトリかを、GitHub に聞いた答え
    public: Mutex<Asked>,
    /// 始める余裕が無いと、断ったか知らせたエージェント(どれかに余裕ができたら、窓口を起こす)
    room_short: Mutex<Vec<crate::session::Agent>>,
    /// worktree の枠を選んで用意するあいだ持つ(同時に立てるタスクが、同じ枠を選ばないように)
    slots: tokio::sync::Mutex<()>,
    /// PR の状態の聞き直しを1つずつにする鍵(先に聞いた古い様子が、あとに聞いた新しい様子を上書きしないように)
    refreshing: tokio::sync::Mutex<()>,
    /// 人が画面で答えたことを知らせるのを1つずつにする鍵(同じ答えを2度知らせないように)
    telling: tokio::sync::Mutex<()>,
    /// タスクのセッションが作業しているのを、最後に見た時刻(止まったものが、いつから動いていないかを数えるため)
    /// 立て直しても続きから数えられるように、`acted.json` にも残す
    acted: Mutex<std::collections::HashMap<String, u64>>,
    /// 本体が止まっていた期間(動いていない時間に数えない)
    downs: Vec<(u64, u64)>,
    phone: PhoneDoor,
    /// 通知の届け先
    push: Mutex<crate::push::Push>,
    /// ワークフローを進める作業が動いているタスク(1つのタスクで2つ動かさないように)
    flows: Mutex<std::collections::BTreeSet<String>>,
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
            Err(e) if e.raw_os_error() == Some(libc::ECONNREFUSED) => crate::discard::socket(sock)?,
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
    if let Err(e) = crate::git_gate::keep_root(&data_dir) {
        eprintln!("garenne: 守る枠の置き場を書いておけない: {e:#}");
    }
    let (acted, downs) = load_acted(&data_dir);
    // 途中で落ちたとき、次の呼び出しの行を書きかけの行につなげない
    if let Err(e) = crate::store::read_repaired(&data_dir.join("calls.jsonl")) {
        eprintln!("garenne: 呼び出しの記録を読み直せない: {e:#}");
    }
    let questions = crate::question::Questions::load(&data_dir)?;
    let mut tickets = crate::ticket::Tickets::load(&data_dir)?;
    if let Err(e) = tickets.sweep() {
        eprintln!("garenne: 人の言葉が記録に無い未着手を、候補に移せない: {e:#}");
    }
    let routines = crate::routine::Routines::load(&data_dir)?;
    let scope = crate::scope::Scope::load(&data_dir)?;
    // 聞かないなら、前の数字も出さない
    let usage = match usage_poll_interval() {
        Some(_) => crate::usage::Usage::load(&data_dir)?,
        None => Default::default(),
    };
    let subagents = crate::subagents::Subagents::load(&data_dir)?;
    let push = Mutex::new(crate::push::Push::load(&data_dir));
    let phone = PhoneDoor::new(crate::phone::Phone::load(&data_dir)?, crate::operate::Stages::load(&data_dir)?);
    let heavy_queue = crate::queue::Queue::load(&data_dir)?;
    let (tasks, stale_tasks) = load_tasks(&data, &sessions)?;
    // プロジェクトの決定の索引を、タスクの記録と突き合わせて足す
    tasks.sync_index();
    let store = Arc::new(Mutex::new(Store::new(data)?));
    let codex = crate::codex::find_codex();
    let core = Arc::new(Core {
        busy: Default::default(),
        stopping: Default::default(),
        sessions: sessions.clone(),
        sock: sock.to_path_buf(),
        data_dir,
        screen_sock: screen.is_some().then(|| screen_sock.clone()),
        store: store.clone(),
        changed: broadcast::channel(256).0,
        data: data_name,
        codex: codex.clone(),
        queue: CodexQueue::start(codex.map(|bin| Worker {
            bin,
            sock: sock.to_string_lossy().into_owned(),
            data: data_for_nudge.clone(),
            store,
            sessions: sessions.clone(),
        })),
        mirror: Default::default(),
        screen: tokio::sync::watch::channel(0).0,
        summarized: Default::default(),
        relaunch: Default::default(),
        again: Default::default(),
        claims: Default::default(),
        renewed: Default::default(),
        tasks: Mutex::new(tasks),
        questions: Mutex::new(questions),
        reading: Default::default(),
        heavy_queue: Mutex::new(heavy_queue),
        sites: Default::default(),
        tickets: Mutex::new(tickets),
        giving: tokio::sync::Mutex::new(()),
        following: Default::default(),
        stuck_prs: Default::default(),
        routines: Mutex::new(routines),
        scope: Mutex::new(scope),
        telling_scope: Default::default(),
        usage: Mutex::new(usage),
        paces: Default::default(),
        subagents: Mutex::new(subagents),
        wake: Default::default(),
        public: Default::default(),
        room_short: Default::default(),
        slots: tokio::sync::Mutex::new(()),
        refreshing: tokio::sync::Mutex::new(()),
        acted: Mutex::new(acted),
        downs,
        telling: tokio::sync::Mutex::new(()),
        phone,
        push,
        flows: Default::default(),
    });
    // 立てる途中で止まったタスクは、持ち手に聞いてから片付ける(待たずに頼みを受け始める)
    if !stale_tasks.is_empty() {
        let c = core.clone();
        tokio::spawn(async move { settle_tasks(&c, stale_tasks).await });
    }
    // 前の本体が流しかけた段の出力を消す(流し直すので使わない。残すと、立て直すたびに溜まる)
    if let Err(e) = crate::discard::own(&core.data_dir, &core.data_dir.join(STEP_TMP), crate::discard::Own::StepTmp)
        && core.data_dir.join(STEP_TMP).exists()
    {
        eprintln!("garenne: 流しかけた段の出力を消せない: {e:#}");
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
    // 前の本体が、知らせる前に止まった答えを知らせ、終わったタスクのチケットを片付ける
    {
        let c = core.clone();
        tokio::spawn(async move {
            tell_askers(&c).await;
            settle_tickets(&c, false).await;
        });
    }
    tokio::spawn(tell_swept(core.clone()));
    tokio::spawn(tell_scope_reset(core.clone()));
    tokio::spawn(tell_changes(core.clone()));
    tokio::spawn(watch_fixed(core.clone()));
    tokio::spawn(follow::watch(core.clone()));
    tokio::spawn(keep_acted(core.clone()));
    tokio::spawn(wake_desk(core.clone()));
    tokio::spawn(wake_for_reports(core.clone()));
    tokio::spawn(watch_routines(core.clone()));
    tokio::spawn(run_phone(core.clone()));
    tokio::spawn(run_push(core.clone()));
    tokio::spawn(watch_setup(core.clone()));
    if let Some(every) = usage_poll_interval() {
        tokio::spawn(watch_usage(core.clone(), every));
    }
    if let Some(every) = load_poll_interval() {
        tokio::spawn(watch_load(core.clone(), every));
    }
    if let Some(every) = names_poll_interval() {
        tokio::spawn(watch_names(core.clone(), every));
    }
    if let Some(every) = room_poll_interval() {
        tokio::spawn(watch_room(core.clone(), every));
    }
    // 人が読んだ所は、だれかが初めて見たときでなく、ここから数え始める
    let begin = core.clone();
    let begun = tokio::task::spawn_blocking(move || {
        let _one = begin.reading.lock().unwrap_or_else(|e| e.into_inner());
        crate::since::look(&begin.data_dir).map(drop)
    });
    if let Err(e) = begun.await.map_err(Into::into).flatten() {
        eprintln!("garenne: 読んだ所を用意できない: {e:#}");
    }
    if let Some(every) = cloud_poll_interval() {
        tokio::spawn(watch_cloud(core.clone(), every));
    }
    if let Some(every) = waits_poll_interval() {
        tokio::spawn(watch_waits(core.clone(), every));
    }
    if let Some(every) = reverts::interval() {
        tokio::spawn(reverts::watch(core.clone(), every));
    }
    if let Some(every) = runs::interval() {
        tokio::spawn(runs::watch(core.clone(), every));
    }
    if let Some(every) = crate::windows::poll_interval() {
        tokio::spawn(windows::watch_windows(core.clone(), every));
    }
    if let Some(every) = crate::disk::every() {
        tokio::spawn(disk::watch(core.clone(), Duration::from_millis(every.min(300_000))));
    }
    if let Some(every) = permits::interval() {
        tokio::spawn(permits::watch(core.clone(), every));
    }
    if let Some(every) = leftover::interval() {
        tokio::spawn(leftover::watch(core.clone(), every));
    }
    watch_running(&core);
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
                // スマホからの操作は、終わったことを書いてから終わる
                core.phone.cut_all("本体を入れ替えた");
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

tokio::task_local! {
    /// いま扱っている頼みの、呼び手の作業フォルダ
    static CALLER_DIR: Option<PathBuf>;
}

/// いま扱っている頼みの、呼び手の作業フォルダ(頼みの外か、前の版の呼び手なら無し)
fn caller_dir() -> Option<PathBuf> {
    CALLER_DIR.try_with(Clone::clone).ok().flatten()
}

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
    let pid = match stream.peer_cred() {
        Ok(c) if c.uid() == unsafe { libc::getuid() } => c.pid(),
        _ => return Ok(()),
    };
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
    // どのタスクのことかを決めるところ([`task_for`] など)が、呼び手のフォルダを見られるように
    let dir = req.from_dir.clone().map(PathBuf::from);
    CALLER_DIR.scope(dir, handle_op(req, rd, wr, core, pid, busy)).await
}

async fn handle_op(
    req: Request,
    rd: BufReader<tokio::net::unix::OwnedReadHalf>,
    mut wr: tokio::net::unix::OwnedWriteHalf,
    core: Arc<Core>,
    pid: Option<i32>,
    busy: Busy,
) -> Result<()> {
    let call = calls::Call::new(&core.data_dir, &req);
    let mcp = req.via == proto::Via::Mcp;
    let reply = async |wr: &mut tokio::net::unix::OwnedWriteHalf, mut res: Response| {
        if let Some(call) = call {
            res.tool_recorded = call.record(&res).await && mcp;
        }
        send(wr, &res).await
    };
    let req = match req.op {
        // 流し続けるだけで、読んだことにはしないので、終わるのを待たない
        Op::Follow { session } => {
            drop(busy);
            return follow(rd, wr, core, session).await;
        }
        // 待っているものは、次の本体に並び直すので、終わるのを待たない
        op @ Op::QueueRun { .. } => {
            drop(busy);
            return queue_run(rd, wr, core, req.from, pid, op).await;
        }
        Op::QueueSent { number, tree, cwd } => {
            let res = match queue::queue_sent(&core, pid, number, tree, cwd).await {
                Ok(()) => Response { ok: true, ..Default::default() },
                Err(e) => Response::err(format!("{e:#}")),
            };
            return reply(&mut wr, res).await;
        }
        Op::Queue => {
            let res = match queue_view(&core).await {
                Ok(q) => Response { ok: true, queue: Some(q), ..Default::default() },
                Err(e) => Response::err(format!("{e:#}")),
            };
            return reply(&mut wr, res).await;
        }
        Op::Notify { to, kind, body, ticket, .. } => {
            let res = notify_from(&core, req.v, req.from, to, kind, body, ticket).await;
            return reply(&mut wr, res.unwrap_or_else(|e| Response::err(format!("{e:#}")))).await;
        }
        // 役から宛て先を決めるのに持ち手に聞くので、ここで待つ
        Op::NotifyRole { role, kind, body, ticket } => {
            let from = req.from.clone();
            let res = async {
                // タスクの中から、リードの役に宛てると、そのタスクのリード(リードが何人いても取り違えないように)
                let to = match (role, &from) {
                    (crate::session::Role::Lead, Some(me)) => {
                        match task_lead_of(&core, me, kind, ticket.as_deref()).await? {
                            Some(l) => l,
                            None => holder_of(&core, role).await?,
                        }
                    }
                    _ => holder_of(&core, role).await?,
                };
                let mut res = notify_from(&core, req.v, from, to.clone(), kind, body, ticket).await?;
                res.session = Some(to);
                anyhow::Ok(res)
            }
            .await
            .unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return reply(&mut wr, res).await;
        }
        Op::NotifyUp { kind, body, ticket } => {
            let from = req.from.clone();
            let res = async {
                let me = from
                    .clone()
                    .with_context(|| format!("上に送るのは、セッションからだけ({} が無い)", crate::SESSION_ENV))?;
                let to = up_of(&core, &me, kind, ticket.as_deref()).await?;
                let mut res = notify_from(&core, req.v, from, to.clone(), kind, body, ticket).await?;
                res.session = Some(to);
                anyhow::Ok(res)
            }
            .await
            .unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return reply(&mut wr, res).await;
        }
        Op::ScreenSocket => {
            let res = match &core.screen_sock {
                Some(p) => Response { ok: true, screen: Some(p.to_string_lossy().into_owned()), ..Default::default() },
                None => Response::err("この本体は画面用の口で待てていない(理由は本体の記録にある)"),
            };
            return reply(&mut wr, res).await;
        }
        // git と持ち手とのやりとりがあるので、ここで待つ
        Op::TaskNew { .. }
        | Op::Tasks
        | Op::Task { .. }
        | Op::Here { .. }
        | Op::TaskAct { .. }
        | Op::Decide { .. }
        | Op::Decisions { .. } => {
            let from = req.from.clone();
            let res = task_op(&core, req.op, from).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return reply(&mut wr, res).await;
        }
        Op::Ask { .. }
        | Op::AskPermit { .. }
        | Op::ShowPermits { .. }
        | Op::RequestReview { .. }
        | Op::Withdraw { .. }
        | Op::Reply { .. }
        | Op::Asks => {
            let from = req.from.clone();
            let res = question_op(&core, req.op, from).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return reply(&mut wr, res).await;
        }
        Op::Since { act, task } => {
            let from = req.from.clone();
            let res = since_op(&core, act, task, from).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return reply(&mut wr, res).await;
        }
        Op::Ticket { act } => {
            let res = ticket_op(&core, act, req.from, false).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return reply(&mut wr, res).await;
        }
        Op::Scope { act } => {
            let res = scope_op(&core, act, req.from).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return reply(&mut wr, res).await;
        }
        Op::Remind { source } => {
            let res = remind::remind(&core, source, req.from).await;
            return send(&mut wr, &res.unwrap_or_else(|e| Response::err(format!("{e:#}")))).await;
        }
        Op::AskRules => {
            let res = permits::ask_rules(&core, req.from).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return send(&mut wr, &res).await;
        }
        Op::Routine { act } => {
            let res = routine_op(&core, act, req.from, false).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return reply(&mut wr, res).await;
        }
        // 持ち手とのやりとりがあるので、ここで待つ
        Op::Start { .. }
        | Op::StartIn { .. }
        | Op::Environments
        | Op::Sessions
        | Op::Stop { .. }
        | Op::Adopt { .. }
        | Op::Release { .. }
        | Op::Relaunch
        | Op::RelaunchSession { .. }
        | Op::ResumeSession { .. }
        | Op::EndedLeads
        | Op::ResumeLead { .. }
        | Op::PauseTask { .. }
        | Op::ResumeTask { .. }
        | Op::SetRole { .. }
        | Op::Conversation { .. }
        | Op::Model { .. }
        | Op::Begun
        | Op::Subagents { .. } => {
            let from = req.from.clone();
            let res = sessions_op(&core, req.op, from).await.unwrap_or_else(|e| Response::err(format!("{e:#}")));
            return reply(&mut wr, res).await;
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
    reply(&mut wr, res).await
}

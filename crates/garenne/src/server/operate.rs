//! 操作のつなぎ(`/api/operate`)。スマホの口の、いちばん内側の戸。
//!
//! つなぐ前に、ほかの頼みと同じことを全部見て(`phone.rs`)、段が「操作もできる」の端末だけを、WebSocket に切り替える。つないだら
//! すぐ乱数を送り、端末の鍵の署名を確かめる。それまでは、何も見せず、何も受けない。
//!
//! 切れるのは:触らないまま15分・端末の取り消し・段を下げる・口を切る(つなぎは、口の持つ作業の中で動くので、口と一緒に止まる)。
//!
//! 確かめを通ったら、セッションの一覧を見て、1つのターミナルにつなげる。画面に出たものは、そのままのバイト列で流し、打ったものも
//! そのまま渡す。どちらも、記録には残さない。

use super::phone::{Cut, Res, with_phone};
use super::*;
use crate::operate::{Challenge, Event, IDLE, PROVE_WITHIN, Stage, Until};
use crate::phone::Device;
use futures_util::{SinkExt, StreamExt};
use hyper::header::{self, HeaderValue};
use hyper::upgrade::{OnUpgrade, Upgraded};
use hyper_util::rt::TokioIo;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::sync::broadcast::Receiver;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Role, WebSocketConfig, frame::coding::CloseCode};
use tokio_tungstenite::tungstenite::{Message, handshake::derive_accept_key};

type Ws = WebSocketStream<TokioIo<Upgraded>>;

/// 受け取る1通の上限
const MAX_MESSAGE: usize = 16 << 10;

/// 本体から端末へ。ターミナルに出たものは、これとは別に、バイナリの1通で流す
#[derive(Serialize, JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub(super) enum OperateOut {
    /// つないだらすぐ送る。乱数(32 バイトの16進)を入れた文に、端末の鍵で署名して返す
    Prove { nonce: String },
    /// 確かめが通った
    Ready,
    /// 開けるセッション(`list` の答え)
    Sessions { sessions: Vec<OperateSession> },
    /// 開いた。このあとのバイナリは、このターミナルのもの。はじめに、いまの画面と履歴を戻すものが届く
    Opened { session: String, cols: u16, rows: u16 },
    /// 端末の大きさか、大きさを決める画面が替わった。`mine` でなければ、この大きさのまま見せる
    Size { cols: u16, rows: u16, mine: bool },
    /// 開いていたターミナルが終わったか、切れた(つなぎは続く)
    Closed {
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<u32>,
    },
    /// 頼みを断った(つなぎは続く)
    Refused { error: String },
}

/// 開けるセッション
#[derive(Serialize, JsonSchema)]
pub(super) struct OperateSession {
    id: String,
    /// 役と、している仕事
    name: String,
    /// working・idle・blocked など(分からなければ無し)
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
}

/// 端末から本体へ。打ったものは、これとは別に、バイナリの1通で送る(1通は 16 KB まで。長い貼り付けは分ける)
#[derive(Deserialize, JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub(super) enum OperateIn {
    /// `garenne-operate-v1`・つなぐ先(`アドレス:ポート`)・端末の ID・乱数を、改行でつないだ文への署名(ECDSA P-256、SHA-256。
    /// r と s を並べた 64 バイトを base64 に)
    Proof {
        signature: String,
    },
    /// 人が触った(キーを打った・押した・動かした)。15 分を数え直し、開いているターミナルの大きさを、この端末に合わせる。端末が
    /// 自分で返す応答(問い合わせへの返事など)では送らない
    Touch,
    List,
    /// ターミナルを開く。前に開いていたものは、開けても開けなくても閉じる(`closed` が先に届く)
    Open {
        session: String,
        cols: u16,
        rows: u16,
    },
    /// この端末で見せられる大きさが変わった
    Resize {
        cols: u16,
        rows: u16,
    },
    /// 開いているターミナルを閉じる(中のものは動き続ける)
    Close,
}

/// 切り替えを受けた、操作のつなぎの始まり
pub(super) struct Start {
    up: OnUpgrade,
    device: Device,
    /// 待ち受けている場所
    at: String,
}

/// WebSocket に切り替えてよい頼みなら、切り替えの答えと、始まりを返す
pub(super) fn accept(
    req: &mut hyper::Request<hyper::body::Incoming>,
    device: Device,
    at: &str,
) -> Result<(Res, Start), &'static str> {
    let has = |k: header::HeaderName, want: &str| {
        let v = req.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or_default();
        v.split(',').any(|v| v.trim().eq_ignore_ascii_case(want))
    };
    let key = req.headers().get(header::SEC_WEBSOCKET_KEY).filter(|_| {
        has(header::UPGRADE, "websocket")
            && has(header::CONNECTION, "upgrade")
            && has(header::SEC_WEBSOCKET_VERSION, "13")
    });
    let answer = derive_accept_key(key.ok_or("WebSocket でつなぐ")?.as_bytes());
    let mut res = Res::default();
    *res.status_mut() = hyper::StatusCode::SWITCHING_PROTOCOLS;
    let h = res.headers_mut();
    h.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    h.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    h.insert(header::SEC_WEBSOCKET_ACCEPT, HeaderValue::from_str(&answer).map_err(|_| "答えを作れない")?);
    Ok((res, Start { up: hyper::upgrade::on(req), device, at: at.into() }))
}

/// 決まりの長さより短くだけできる(試験のため)
fn shorter(env: &str, limit: Duration) -> Duration {
    let ms = std::env::var(env).ok().and_then(|v| v.parse().ok()).map(Duration::from_millis);
    ms.map_or(limit, |d| d.min(limit))
}

/// 始めたことを書いたつなぎ。どう終わっても、終わったことを記録に残す(口を切ると、つなぎの作業は途中で捨てられる)
struct Session {
    core: Arc<Core>,
    device: Device,
    why: &'static str,
    /// 書き終えるまで、本体の入れ替えを待たせる
    busy: Option<Busy>,
    /// 画面に見せている番号
    shown: u64,
    /// 触らないと終わる時刻
    until: Mutex<Until>,
    /// 取り消された(閉じかけのターミナルに伝える。あとから見ても分かるように、値で持つ)
    over: tokio::sync::watch::Sender<bool>,
    /// 端末へ送っている途中か
    sending: std::sync::atomic::AtomicBool,
}

impl Session {
    /// 始めたことを書く。書けなければ、始めない
    fn begin(core: Arc<Core>, device: Device, busy: Busy) -> Result<Session> {
        core.phone.stages().record(Event::Began { device: device.id.clone() })?;
        eprintln!("garenne: {} からの操作が始まった", device.name);
        let shown = core.phone.operating.add(&device);
        core.touch();
        let until = Mutex::new(Until::after(idle()));
        Ok(Session {
            core,
            device,
            why: "口が切れた",
            busy: Some(busy),
            shown,
            until,
            over: Default::default(),
            sending: Default::default(),
        })
    }

    /// 人が触った(もう時間が過ぎていれば、延ばさない)
    fn touched(&self) {
        let mut until = self.until.lock().unwrap_or_else(|e| e.into_inner());
        if !until.passed() {
            *until = Until::after(idle());
        }
    }

    fn late(&self) -> bool {
        self.until.lock().unwrap_or_else(|e| e.into_inner()).passed()
    }

    /// 触らないまま時間がたつまで待つ(送るのが詰まっているあいだも、眠っていたあとも、これで終わる)
    async fn expired(&self) {
        while !self.late() {
            tokio::time::sleep(idle().min(Duration::from_secs(1))).await;
        }
    }

    async fn say(&self, ws: &mut Ws, m: &OperateOut) -> Result<(), &'static str> {
        let text = serde_json::to_string(m).map_err(|_| "本体の中で失敗した")?;
        self.push(ws, Message::text(text)).await
    }

    /// 送る。途中でやめられたら、`sending` が立ったままになる
    async fn push(&self, ws: &mut Ws, m: Message) -> Result<(), &'static str> {
        self.sending.store(true, std::sync::atomic::Ordering::SeqCst);
        push(ws, m).await?;
        self.sending.store(false, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    /// 開いているターミナルを、Mac の画面に見せる
    fn show(&self, session: Option<&str>) {
        self.core.phone.operating.set(self.shown, session);
        self.core.touch();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let (core, device, why) = (self.core.clone(), self.device.id.clone(), self.why.to_string());
        eprintln!("garenne: {} からの操作が終わった({why})", self.device.name);
        let busy = self.busy.take();
        core.phone.operating.remove(self.shown);
        core.touch();
        tokio::task::spawn_blocking(move || {
            write(&core, Event::Ended { device, why });
            drop(busy);
        });
    }
}

fn write(core: &Core, ev: Event) {
    if let Err(e) = core.phone.stages().record(ev) {
        eprintln!("garenne: スマホからの操作の記録を書けない: {e:#}");
    }
}

pub(super) async fn run(core: Arc<Core>, s: Start, link: std::os::fd::OwnedFd) {
    // 見る前から待っておく(見てから確かめるまでのあいだの取り消しと、本体の入れ替えを、取りこぼさない)
    let mut cut = core.phone.cut.subscribe();
    let busy = Busy::new(&core.busy);
    if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let Ok(Ok(up)) = tokio::time::timeout(PROVE_WITHIN, s.up).await else { return };
    let conf = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
    let mut ws = WebSocketStream::from_raw_socket(TokioIo::new(up), Role::Server, Some(conf)).await;
    let proved = tokio::select! {
        biased;
        why = cut_off(&mut cut, &s.device.id) => Err(why),
        r = prove(&core, &mut ws, &s.device, &s.at) => r,
    };
    if let Err(why) = proved {
        eprintln!("garenne: {} からの操作を始めなかった: {why}", s.device.name);
        let (c, device) = (core.clone(), s.device.id.clone());
        let _ = tokio::task::spawn_blocking(move || {
            write(&c, Event::Refused { device, why: why.into() });
            drop(busy);
        })
        .await;
        return close(ws, why).await;
    }
    // 書いているあいだにこの作業が捨てられても、できた `Session` が捨てられるときに、終わったことを書く
    let device = s.device.clone();
    let mut session = match tokio::task::spawn_blocking(move || Session::begin(core, device, busy)).await {
        Ok(Ok(s)) => s,
        _ => {
            eprintln!("garenne: 操作を始めたことを書けないので、始めない");
            return close(ws, "本体の中で失敗した").await;
        }
    };
    let why = tokio::select! {
        biased;
        why = cut_off(&mut cut, &s.device.id) => {
            session.over.send_replace(true);
            why
        }
        () = session.expired() => LATE,
        why = serve(&mut ws, &session, &link) => why,
    };
    session.why = why;
    // 送りかけのターミナルの中身が残っていれば、閉じる知らせを送らずに捨てる(知らせより先に、その中身が送られてしまうので)
    let clean = !session.sending.load(std::sync::atomic::Ordering::SeqCst);
    drop(session);
    if clean {
        close(ws, why).await;
    }
}

/// 端末 `id` を切る知らせが来るまで待ち、わけを返す(取りこぼしたら、切れたとみなす)
async fn cut_off(cut: &mut Receiver<Cut>, id: &str) -> &'static str {
    loop {
        match cut.recv().await {
            Ok(Cut::Device(d)) if d != id => {}
            Ok(Cut::All(why)) => return why,
            _ => return "取り消された",
        }
    }
}

/// わけを伝えて閉じる。読んでいないものを残したまま接続を捨てると、OS が接続を断ち、送ったわけも端末に届かないことがある。
/// 端末が閉じ返すまで、届くものを読み捨てる(1秒まで)
async fn close(mut ws: Ws, why: &str) {
    let frame = CloseFrame { code: CloseCode::Policy, reason: why.to_string().into() };
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        if ws.close(Some(frame)).await.is_ok() {
            while let Some(Ok(_)) = ws.next().await {}
        }
    })
    .await;
}

async fn send(ws: &mut Ws, m: &OperateOut) -> Result<(), &'static str> {
    let text = serde_json::to_string(m).map_err(|_| "本体の中で失敗した")?;
    push(ws, Message::text(text)).await
}

/// 受け取らない端末(電波が切れた、など)を、いつまでも待たない
async fn push(ws: &mut Ws, m: Message) -> Result<(), &'static str> {
    match tokio::time::timeout(Duration::from_secs(20), ws.send(m)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err("端末が切った"),
    }
}

/// 端末の鍵で確かめる。通らなければ、わけ
async fn prove(core: &Arc<Core>, ws: &mut Ws, d: &Device, at: &str) -> Result<(), &'static str> {
    let within = shorter("GARENNE_OPERATE_PROVE_MS", PROVE_WITHIN);
    let c = Challenge::new(within).map_err(|_| "本体の中で失敗した")?;
    send(ws, &OperateOut::Prove { nonce: c.nonce().into() }).await?;
    let got = tokio::time::timeout(within, ws.next()).await.map_err(|_| "確かめの期限が切れた")?;
    // 確かめの1通だけを受ける。違うものが来たら、やり直させずに切る
    let Some(Ok(Message::Text(text))) = got else { return Err("確かめずに切れた") };
    let Ok(OperateIn::Proof { signature }) = serde_json::from_str(&text) else {
        return Err("確かめの形が違う");
    };
    let key = d.key.as_deref().ok_or("端末の鍵が無い")?;
    c.prove(key, at, &d.id, &signature)?;
    // 確かめているあいだに、取り消されたか、下げられたか、切られたかもしれない
    let id = d.id.clone();
    let there = with_phone(core, move |p| Ok(p.on() && p.ids().contains(&id))).await.unwrap_or(false);
    if !there || core.phone.stages().of(&d.id) != Stage::Operate {
        return Err("取り消された");
    }
    Ok(())
}

const LATE: &str = "触らないまま時間がたった";

fn idle() -> Duration {
    shorter("GARENNE_OPERATE_IDLE_MS", IDLE)
}

/// 持ち手がまだ受け取っていない、打ったものの上限。中のプログラムが読まずに詰まったとき、際限なく溜めないように
const MAX_TYPED: usize = 1 << 20;

/// 開いているターミナル。捨てると、まだ渡していないものごと、すぐに持ち手から離れる(中のものは動き続け、大きさは、残った画面の
/// ものに戻る)
struct Terminal {
    /// 開いているセッション
    id: String,
    to: Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>,
    /// 溢れて、打ったものを捨てた。続きだけが届いて、真ん中の抜けた文にならないように、開き直すまで受け取らない
    full: bool,
    /// まだ持ち手に渡していないバイト数
    typed: Arc<std::sync::atomic::AtomicUsize>,
    from: tokio::sync::mpsc::Receiver<(u8, Vec<u8>)>,
    reader: tokio::task::JoinHandle<()>,
    writer: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.reader.abort();
        self.writer.iter().for_each(|t| t.abort());
    }
}

impl Terminal {
    async fn open(core: &Arc<Core>, id: &str, size: (u16, u16)) -> Result<(Terminal, (u16, u16))> {
        use std::sync::atomic::Ordering::SeqCst;
        let want = id.to_string();
        let rec = with_sessions(core, move |s, _| Ok(s.get(&want).cloned())).await?.context("そのセッションは無い")?;
        // エージェントが終わるか止まるかすると、ターミナルにはシェルが残り、エージェントに打ったつもりの文がシェルで動く
        if rec.pane {
            bail!("シェルのペインで立てたセッションは、まだスマホから開けない");
        }
        if !agent_running(core, &rec).await? {
            bail!("そのセッションは、もう動いていない");
        }
        let (cols, rows) = size;
        let op = garenne_pty::proto::Op::Attach { id: rec.pty, cols, rows, follow: true };
        let ask = garenne_pty::client::request(Path::new(&rec.pty_sock), op);
        let (res, stream) =
            tokio::time::timeout(Duration::from_secs(10), ask).await.context("ターミナルの持ち手が答えない")??;
        let (mut rd, mut wr) = tokio::io::split(stream);
        let (tx, from) = tokio::sync::mpsc::channel(8);
        // 枠の途中で読み書きをやめないように、別の作業にする。離れるときは、残りを渡し終えるまで、出力を読み捨てる
        let reader = tokio::spawn(async move {
            while let Ok(Some(f)) = garenne_pty::client::read_frame(&mut rd).await {
                let _ = tx.send(f).await;
            }
        });
        let (to, mut queue) = tokio::sync::mpsc::unbounded_channel::<Vec<u8>>();
        let typed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let left = typed.clone();
        let redraw = !res.restored;
        let writer = tokio::spawn(async move {
            // 端末の状態を戻せなかったときは、最近の出力の流し直しだけなので、画面が崩れる。同じ大きさだと描き直さない TUI がある
            // (Claude Code)ので、高さを一瞬だけ1行縮めて戻す(`garenne attach` と同じ)
            let steps = [(300, rows.saturating_sub(1).max(1)), (250, rows)];
            for (wait, rows) in steps.into_iter().filter(|_| redraw) {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                let size = garenne_pty::proto::resize_payload(cols, rows);
                let frame = garenne_pty::proto::encode_frame(garenne_pty::proto::FRAME_RESIZE, &size);
                if wr.write_all(&frame).await.is_err() {
                    return;
                }
            }
            while let Some(b) = queue.recv().await {
                if wr.write_all(&b).await.is_err() {
                    return;
                }
                left.fetch_sub(b.len(), SeqCst);
            }
        });
        Ok((
            Terminal { id: id.to_string(), to: Some(to), full: false, typed, from, reader, writer: Some(writer) },
            res.size.unwrap_or(size),
        ))
    }

    /// 持ち手へ送る(もう切れていれば、読むほうで分かる)
    fn send(&self, kind: u8, body: &[u8]) {
        let frame = garenne_pty::proto::encode_frame(kind, body);
        self.typed.fetch_add(frame.len(), std::sync::atomic::Ordering::SeqCst);
        if let Some(to) = &self.to {
            let _ = to.send(frame);
        }
    }

    /// 打ったものを送る。溜まりすぎていれば、送らずに false
    fn typed(&mut self, body: &[u8]) -> bool {
        self.full |= self.typed.load(std::sync::atomic::Ordering::SeqCst) + body.len() > MAX_TYPED;
        if !self.full {
            self.send(garenne_pty::proto::FRAME_INPUT, body);
        }
        !self.full
    }

    /// 人が閉じた:打ってあったものを、渡し終えてから離れる(詰まっていれば、少しであきらめる。取り消されたら、すぐ捨てる)
    /// 離れ終えるのを待つものを返す
    fn finish(mut self, session: &Session) -> (String, tokio::task::JoinHandle<()>) {
        self.to = None;
        let (writer, id) = (self.writer.take(), session.device.id.clone());
        // 取り消しの知らせは、いま待ち始めたあとのものしか届かない。その前のものは、`over` で分かる
        let (mut cut, mut over) = (session.core.phone.cut.subscribe(), session.over.subscribe());
        let session = self.id.clone();
        let left = tokio::spawn(async move {
            let Some(mut w) = writer else { return };
            let done = tokio::select! {
                biased;
                // 溢れて途中までしか無いものは、渡しきっても役に立たない
                () = std::future::ready(()), if self.full => false,
                _ = cut_off(&mut cut, &id) => false,
                // つなぎがふつうに終わって、伝える相手がいなくなっただけなら、待ち続ける
                Ok(_) = over.wait_for(|o| *o) => false,
                _ = tokio::time::sleep(Duration::from_secs(5)) => false,
                _ = &mut w => true,
            };
            if !done {
                w.abort();
                let _ = w.await;
            }
            drop(self);
        });
        (session, left)
    }
}

/// 次に届いた枠(開いていなければ、いつまでも待つ)
async fn frame(t: &mut Option<Terminal>) -> Option<(u8, Vec<u8>)> {
    match t {
        Some(t) => t.from.recv().await,
        None => std::future::pending().await,
    }
}

async fn list(core: &Arc<Core>) -> Result<OperateOut> {
    let names = super::board::Names::load(core).await?;
    let of = |s: proto::SessionView| OperateSession {
        name: called(&names, &s.rec),
        state: s.activity.map(|a| a.state),
        id: s.rec.id,
    };
    let all = views(core).await?.into_iter().filter(|s| s.state == "running" && !s.rec.pane);
    Ok(OperateOut::Sessions { sessions: all.map(of).collect() })
}

/// 人に見せる呼び名。仕事にも窓口にも属さないものは、どれも同じ名前になるので、場所で見分ける
fn called(names: &super::board::Names, rec: &crate::session::SessionRec) -> String {
    let who = names.who(Some(&rec.id));
    if who != super::board::OTHER {
        return who;
    }
    let dir = Path::new(&rec.cwd).file_name().map_or(rec.cwd.as_str().into(), |n| n.to_string_lossy());
    format!("{dir} の {}", rec.agent.name())
}

/// 大きさとして使えるか(0 や、桁違いのもので、中のプログラムと持ち手を困らせない)
fn fits(cols: u16, rows: u16) -> bool {
    (2..=500).contains(&cols) && (1..=300).contains(&rows)
}

/// 圏外になった・アプリが止められたとみなすまでの間
const LOST: Duration = Duration::from_secs(30);

/// 送ったが、まだ相手に届いていないバイト数。分からなければ 0(返事だけで決める)
fn undelivered(link: &impl std::os::fd::AsRawFd) -> usize {
    let mut n: libc::c_int = 0;
    #[cfg(target_os = "macos")]
    let r = unsafe {
        let mut len = std::mem::size_of_val(&n) as libc::socklen_t;
        libc::getsockopt(link.as_raw_fd(), libc::SOL_SOCKET, libc::SO_NWRITE, (&raw mut n).cast(), &mut len)
    };
    #[cfg(not(target_os = "macos"))]
    let r = unsafe { libc::ioctl(link.as_raw_fd(), libc::TIOCOUTQ, &raw mut n) };
    if r == 0 { n.max(0) as usize } else { 0 }
}

/// 遅い回線に溜まっているものが減っているか(前に `queued` 溜まっていて、そのあと `sent` 送り、いま `now` 溜まっている)。減っていれば、
/// 生きている(返事は、その後ろに並ぶので、流し終えるまで来ない)。少ししか溜まっていなければ、返事だけで決める(止められた
/// アプリでも、少しなら OS が受け取るので)
fn draining(queued: usize, sent: usize, now: usize) -> bool {
    queued >= 4096 && now < queued + sent
}

/// つなぎで起きたこと
enum Got {
    Said(Option<Result<Message, tokio_tungstenite::tungstenite::Error>>),
    Look,
    Frame(Option<(u8, Vec<u8>)>),
}

/// 確かめを通ったつなぎ。終わったわけを返す(触らないことと、切ることは、呼び手が見る)
async fn serve(ws: &mut Ws, session: &Session, link: &std::os::fd::OwnedFd) -> &'static str {
    use garenne_pty::proto::{FRAME_OWN, FRAME_RESIZE, OUT_DATA, OUT_EXIT, OUT_SIZE, resize_payload};
    const GONE: &str = "端末が切った";
    let core = &session.core;
    if let Err(why) = send(ws, &OperateOut::Ready).await {
        return why;
    }
    let lost = shorter("GARENNE_OPERATE_LOST_MS", LOST);
    let mut look = tokio::time::interval(lost / 6);
    let mut heard = tokio::time::Instant::now();
    // 前に見たときに、端末に届いていなかった量と、そのあと送った量
    let (mut queued, mut sent) = (0, 0);
    let mut term: Option<Terminal> = None;
    // 閉じたが、打ってあったものをまだ渡しているもの
    let mut leaving = Vec::new();
    loop {
        // 端末から届いているものを、流れ続ける出力と、黙っているかを見るのより先に読む
        let got = tokio::select! {
            biased;
            m = ws.next() => Got::Said(m),
            _ = look.tick() => Got::Look,
            f = frame(&mut term) => Got::Frame(f),
        };
        // 眠っていたあとは、時間切れを待つほうが目を覚ますより先に、ここに来ることがある
        if session.late() {
            return LATE;
        }
        let out = match got {
            Got::Look => {
                let now = undelivered(link);
                if draining(queued, sent, now) {
                    heard = tokio::time::Instant::now();
                }
                (queued, sent) = (now, 0);
                if heard.elapsed() > lost {
                    return GONE;
                }
                if let Err(why) = session.push(ws, Message::Ping(Default::default())).await {
                    return why;
                }
                continue;
            }
            Got::Said(m) => {
                heard = tokio::time::Instant::now();
                let ask = match m {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    None | Some(Err(_) | Ok(Message::Close(_) | Message::Frame(_))) => {
                        leaving.extend(term.take().map(|t| t.finish(session)));
                        return GONE;
                    }
                    Some(Ok(Message::Binary(b))) => {
                        if term.as_mut().is_none_or(|t| t.typed(&b)) {
                            continue;
                        }
                        let error = "中のプログラムが読まないので、ここから先は渡していない。開き直すと、また打てる";
                        Err(OperateOut::Refused { error: error.into() })
                    }
                    Some(Ok(Message::Text(text))) => Ok(serde_json::from_str(&text)),
                };
                match ask {
                    Err(out) => out,
                    Ok(Ok(OperateIn::Touch)) => {
                        session.touched();
                        if let Some(t) = &term {
                            t.send(FRAME_OWN, &[]);
                        }
                        continue;
                    }
                    Ok(Ok(OperateIn::List)) => list(core).await.unwrap_or_else(|e| refused(&e)),
                    Ok(Ok(OperateIn::Open { session: id, cols, rows })) => {
                        // 時間切れは延ばさない(アプリが自分で開き直しても、人が触ったことにならないように)
                        // 開けなくても、前のものは閉じる(新しいほうに打ったつもりの文が、前のほうに届かないように)
                        if let Some(t) = term.take() {
                            leaving.push(t.finish(session));
                            let out = leave(&mut term, session, None);
                            if let Err(why) = session.say(ws, &out).await {
                                return why;
                            }
                        }
                        // 同じものを開き直すときは、前に打ったものの続きが、新しく打ったものに混ざらないように、離れ終えるのを待つ
                        leaving.retain(|(_, left)| !left.is_finished());
                        for (_, left) in leaving.iter_mut().filter(|(old, _)| *old == id) {
                            let _ = left.await;
                        }
                        leaving.retain(|(old, _)| *old != id);
                        match open(session, &id, (cols, rows)).await {
                            Ok((t, (cols, rows))) => {
                                term = Some(t);
                                session.show(Some(&id));
                                OperateOut::Opened { session: id, cols, rows }
                            }
                            Err(e) => refused(&e),
                        }
                    }
                    Ok(Ok(OperateIn::Resize { cols, rows })) => {
                        if let Some(t) = term.as_ref().filter(|_| fits(cols, rows)) {
                            t.send(FRAME_RESIZE, &resize_payload(cols, rows));
                        }
                        continue;
                    }
                    Ok(Ok(OperateIn::Close)) => {
                        leaving.extend(term.take().map(|t| t.finish(session)));
                        leave(&mut term, session, None)
                    }
                    // 確かめは1度きり。知らない頼みは、後の版のアプリのものかもしれないので、断るだけにする
                    Ok(Ok(OperateIn::Proof { .. }) | Err(_)) => {
                        OperateOut::Refused { error: "この版の本体は、その頼みを知らない".into() }
                    }
                }
            }
            Got::Frame(f) => match f {
                Some((OUT_DATA, b)) => {
                    // 遅い回線でも時間切れにならないように、小さく分けて送る
                    for part in b.chunks(16 << 10) {
                        let from = tokio::time::Instant::now();
                        if let Err(why) = session.push(ws, Message::binary(part.to_vec())).await {
                            return why;
                        }
                        // 待たされてから送れたのは、端末が前の分を受け取ったから
                        if from.elapsed() > Duration::from_millis(20) {
                            heard = tokio::time::Instant::now();
                        }
                    }
                    sent += b.len();
                    continue;
                }
                Some((OUT_SIZE, b)) if b.len() == 5 => OperateOut::Size {
                    cols: u16::from_be_bytes([b[0], b[1]]),
                    rows: u16::from_be_bytes([b[2], b[3]]),
                    mine: b[4] == 1,
                },
                Some((OUT_EXIT, b)) => {
                    let code = <[u8; 4]>::try_from(b.as_slice()).ok().map(u32::from_be_bytes);
                    leave(&mut term, session, code)
                }
                Some(_) => continue,
                None => leave(&mut term, session, None),
            },
        };
        if let Err(why) = session.say(ws, &out).await {
            return why;
        }
    }
}

/// 開いていたターミナルを離す
fn leave(term: &mut Option<Terminal>, session: &Session, code: Option<u32>) -> OperateOut {
    *term = None;
    session.show(None);
    OperateOut::Closed { code }
}

fn refused(e: &anyhow::Error) -> OperateOut {
    OperateOut::Refused { error: format!("{e:#}") }
}

/// ターミナルを開く。どのセッションを開いたかを記録に書けるまで、中身は流さない(書けなければ、離す)
async fn open(session: &Session, id: &str, size: (u16, u16)) -> Result<(Terminal, (u16, u16))> {
    if !fits(size.0, size.1) {
        bail!("ターミナルの大きさが使えない");
    }
    let got = Terminal::open(&session.core, id, size).await?;
    let (core, device, name) = (session.core.clone(), session.device.id.clone(), id.to_string());
    let write = move || core.phone.stages().record(Event::Opened { device, session: name });
    tokio::task::spawn_blocking(write).await?.context("開いたことを記録に書けないので、開かない")?;
    Ok(got)
}

/// Mac の画面に見せる、いま操作しているつなぎ(無ければ無し)
pub(super) async fn shown(core: &Arc<Core>) -> Result<Option<Vec<crate::screen::OperatingView>>> {
    let mut all = core.phone.operating.view();
    if all.is_empty() {
        return Ok(None);
    }
    let names = super::board::Names::load(core).await?;
    all = with_sessions(core, move |s, _| {
        let name = |id: &str| s.get(id).map_or_else(|| names.who(Some(id)), |rec| called(&names, rec));
        all.iter_mut().for_each(|o| o.who = o.session.as_deref().map(name));
        Ok(all)
    })
    .await?;
    Ok(Some(all))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_phone_is_told_from_a_gone_one() {
        // 溜まったものが減っている・送った分より溜まり方が少ない
        assert!(draining(100_000, 0, 60_000) && draining(100_000, 50_000, 120_000));
        // 圏外:少しも減らない(確かめの分だけ増える)。止められたアプリ:少しのものは OS が受け取る
        assert!(!draining(100_000, 0, 100_006) && !draining(100_000, 50_000, 150_020) && !draining(40, 40, 0));
    }

    #[test]
    fn what_has_not_reached_the_phone_is_counted() {
        use std::io::{Read, Write};
        let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut mac = std::net::TcpStream::connect(door.local_addr().unwrap()).unwrap();
        let mut phone = door.accept().unwrap().0;
        assert_eq!(undelivered(&mac), 0);
        // 相手が読まないまま、溢れるまで送る
        mac.set_nonblocking(true).unwrap();
        let mut all = 0;
        while let Ok(n) = mac.write(&[0; 16 << 10]) {
            all += n;
        }
        let stuck = undelivered(&mac);
        assert!(stuck >= 4096 && stuck <= all, "{stuck} / {all}");
        phone.read_exact(&mut vec![0; all]).unwrap();
        let end = std::time::Instant::now() + Duration::from_secs(30);
        while undelivered(&mac) > 0 {
            assert!(std::time::Instant::now() < end, "減らない");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

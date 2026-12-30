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
    /// ターミナルを開く(前に開いていたものは閉じる)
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
    req: hyper::Request<hyper::body::Incoming>,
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
}

impl Session {
    /// 始めたことを書く。書けなければ、始めない
    fn begin(core: Arc<Core>, device: Device, busy: Busy) -> Result<Session> {
        core.phone.stages().record(Event::Began { device: device.id.clone() })?;
        eprintln!("garenne: {} からの操作が始まった", device.name);
        let shown = core.phone.operating.add(&device);
        core.touch();
        Ok(Session { core, device, why: "口が切れた", busy: Some(busy), shown })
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

pub(super) async fn run(core: Arc<Core>, s: Start) {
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
        why = cut_off(&mut cut, &s.device.id) => why,
        why = serve(&mut ws, &session) => why,
    };
    session.why = why;
    drop(session);
    close(ws, why).await;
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

async fn close(mut ws: Ws, why: &str) {
    let frame = CloseFrame { code: CloseCode::Policy, reason: why.to_string().into() };
    let _ = tokio::time::timeout(Duration::from_secs(1), ws.close(Some(frame))).await;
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

/// 開いているターミナル。捨てると、持ち手から離れる(中のものは動き続け、大きさは、残った画面のものに戻る)
struct Terminal {
    to: tokio::io::WriteHalf<BufReader<UnixStream>>,
    from: tokio::sync::mpsc::Receiver<(u8, Vec<u8>)>,
    reader: tokio::task::JoinHandle<()>,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

impl Terminal {
    async fn open(core: &Arc<Core>, id: &str, size: (u16, u16)) -> Result<(Terminal, (u16, u16))> {
        let want = id.to_string();
        let rec = with_sessions(core, move |s, _| Ok(s.get(&want).cloned())).await?.context("そのセッションは無い")?;
        if !agent_running(core, &rec).await? {
            bail!("そのセッションは、もう動いていない");
        }
        let (cols, rows) = size;
        let op = garenne_pty::proto::Op::Attach { id: rec.pty.clone(), cols, rows, follow: true };
        let ask = garenne_pty::client::request(Path::new(&rec.pty_sock), op);
        let (res, stream) =
            tokio::time::timeout(Duration::from_secs(10), ask).await.context("ターミナルの持ち手が答えない")??;
        let (mut rd, to) = tokio::io::split(stream);
        let (tx, from) = tokio::sync::mpsc::channel(8);
        // 枠の途中で読むのをやめないように、読むのは別の作業にする
        let reader = tokio::spawn(async move {
            while let Ok(Some(f)) = garenne_pty::client::read_frame(&mut rd).await {
                if tx.send(f).await.is_err() {
                    return;
                }
            }
        });
        Ok((Terminal { to, from, reader }, res.size.unwrap_or(size)))
    }

    async fn send(&mut self, kind: u8, body: &[u8]) -> Result<()> {
        let frame = garenne_pty::proto::encode_frame(kind, body);
        // 中のプログラムが読まずに詰まっていても、つなぎごと止まらないように
        tokio::time::timeout(Duration::from_secs(5), self.to.write_all(&frame)).await??;
        Ok(())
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
        name: names.who(Some(&s.rec.id)),
        state: s.activity.map(|a| a.state),
        id: s.rec.id,
    };
    let all = views(core).await?.into_iter().filter(|s| s.state == "running");
    Ok(OperateOut::Sessions { sessions: all.map(of).collect() })
}

/// 大きさとして使えるか(0 や、桁違いのもので、中のプログラムと持ち手を困らせない)
fn fits(cols: u16, rows: u16) -> bool {
    (2..=500).contains(&cols) && (1..=300).contains(&rows)
}

/// 確かめを通ったつなぎ。終わったわけを返す
async fn serve(ws: &mut Ws, session: &Session) -> &'static str {
    let core = &session.core;
    if let Err(why) = send(ws, &OperateOut::Ready).await {
        return why;
    }
    let idle = shorter("GARENNE_OPERATE_IDLE_MS", IDLE);
    let mut until = Until::after(idle);
    let mut look = tokio::time::interval(idle.min(Duration::from_secs(5)));
    let mut term: Option<Terminal> = None;
    loop {
        // 端末の頼みと時間切れを、流れ続ける出力より先に見る
        let out = tokio::select! {
            biased;
            _ = look.tick() => if until.passed() { return LATE } else { continue },
            m = ws.next() => {
                // 眠っていたあとは、期限を先に見る
                if until.passed() {
                    return LATE;
                }
                match m {
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                    None | Some(Err(_) | Ok(Message::Close(_) | Message::Frame(_))) => return "端末が切った",
                    Some(Ok(Message::Binary(b))) => {
                        let Some(t) = &mut term else { continue };
                        match t.send(garenne_pty::proto::FRAME_INPUT, &b).await {
                            Ok(()) => continue,
                            Err(_) => lost(&mut term, session, None),
                        }
                    }
                    Some(Ok(Message::Text(text))) => match serde_json::from_str(&text) {
                        Ok(OperateIn::Touch) => {
                            until = Until::after(idle);
                            let Some(t) = &mut term else { continue };
                            match t.send(garenne_pty::proto::FRAME_OWN, &[]).await {
                                Ok(()) => continue,
                                Err(_) => lost(&mut term, session, None),
                            }
                        }
                        Ok(OperateIn::List) => list(core).await.unwrap_or_else(|e| refused(&e)),
                        Ok(OperateIn::Open { session: id, cols, rows }) => {
                            until = Until::after(idle);
                            if term.take().is_some() {
                                session.show(None);
                            }
                            match open(session, &id, (cols, rows)).await {
                                Ok((t, (cols, rows))) => {
                                    term = Some(t);
                                    session.show(Some(&id));
                                    OperateOut::Opened { session: id, cols, rows }
                                }
                                Err(e) => refused(&e),
                            }
                        }
                        Ok(OperateIn::Resize { cols, rows }) => match &mut term {
                            Some(t) if fits(cols, rows) => {
                                let size = garenne_pty::proto::resize_payload(cols, rows);
                                match t.send(garenne_pty::proto::FRAME_RESIZE, &size).await {
                                    Ok(()) => continue,
                                    Err(_) => lost(&mut term, session, None),
                                }
                            }
                            _ => continue,
                        },
                        Ok(OperateIn::Close) => lost(&mut term, session, None),
                        // 確かめは1度きり。知らない頼みは、後の版のアプリのものかもしれないので、断るだけにする
                        Ok(OperateIn::Proof { .. }) | Err(_) => OperateOut::Refused { error: "この版の本体は、その頼みを知らない".into() },
                    },
                }
            },
            f = frame(&mut term) => match f {
                Some((garenne_pty::proto::OUT_DATA, b)) => {
                    if let Err(why) = push(ws, Message::binary(b)).await {
                        return why;
                    }
                    continue;
                }
                Some((garenne_pty::proto::OUT_SIZE, b)) if b.len() == 5 => OperateOut::Size {
                    cols: u16::from_be_bytes([b[0], b[1]]),
                    rows: u16::from_be_bytes([b[2], b[3]]),
                    mine: b[4] == 1,
                },
                Some((garenne_pty::proto::OUT_EXIT, b)) => {
                    let code = <[u8; 4]>::try_from(b.as_slice()).ok().map(u32::from_be_bytes);
                    lost(&mut term, session, code)
                }
                Some(_) => continue,
                None => lost(&mut term, session, None),
            },
        };
        if let Err(why) = send(ws, &out).await {
            return why;
        }
    }
}

/// 開いていたターミナルを離す
fn lost(term: &mut Option<Terminal>, session: &Session, code: Option<u32>) -> OperateOut {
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

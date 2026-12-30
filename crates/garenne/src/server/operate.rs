//! 操作のつなぎ(`/api/operate`)。スマホの口の、いちばん内側の戸。
//!
//! つなぐ前に、ほかの頼みと同じことを全部見て(`phone.rs`)、段が「操作もできる」の端末だけを、WebSocket に切り替える。つないだら
//! すぐ乱数を送り、端末の鍵の署名を確かめる。それまでは、何も見せず、何も受けない。
//!
//! 切れるのは:触らないまま15分・端末の取り消し・段を下げる・口を切る(つなぎは、口の持つ作業の中で動くので、口と一緒に止まる)。
//!
//! いまは、確かめを通っても、できることがまだ無い(ターミナルは、この上に足す)。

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
use tokio::sync::broadcast::Receiver;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Role, WebSocketConfig, frame::coding::CloseCode};
use tokio_tungstenite::tungstenite::{Message, handshake::derive_accept_key};

type Ws = WebSocketStream<TokioIo<Upgraded>>;

/// 受け取る1通の上限
const MAX_MESSAGE: usize = 16 << 10;

/// 本体から端末へ
#[derive(Serialize, JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub(super) enum OperateOut {
    /// つないだらすぐ送る。乱数(32 バイトの16進)を入れた文に、端末の鍵で署名して返す
    Prove { nonce: String },
    /// 確かめが通った
    Ready,
}

/// 端末から本体へ
#[derive(Deserialize, JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub(super) enum OperateIn {
    /// `garenne-operate-v1`・つなぐ先(`アドレス:ポート`)・端末の ID・乱数を、改行でつないだ文への署名(ECDSA P-256、SHA-256。
    /// r と s を並べた 64 バイトを base64 に)
    Proof { signature: String },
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
}

impl Session {
    /// 始めたことを書く。書けなければ、始めない
    fn begin(core: Arc<Core>, device: Device, busy: Busy) -> Result<Session> {
        core.phone.stages().record(Event::Began { device: device.id.clone() })?;
        eprintln!("garenne: {} からの操作が始まった", device.name);
        Ok(Session { core, device, why: "口が切れた", busy: Some(busy) })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let (core, device, why) = (self.core.clone(), self.device.id.clone(), self.why.to_string());
        eprintln!("garenne: {} からの操作が終わった({why})", self.device.name);
        let busy = self.busy.take();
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
        why = serve(&mut ws) => why,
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
    ws.send(Message::text(text)).await.map_err(|_| "端末が切った")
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

/// 確かめを通ったつなぎ。終わったわけを返す
async fn serve(ws: &mut Ws) -> &'static str {
    if let Err(why) = send(ws, &OperateOut::Ready).await {
        return why;
    }
    let idle = shorter("GARENNE_OPERATE_IDLE_MS", IDLE);
    // 延ばすのは、人が触ったことだけ。いまは、触れるものがまだ無いので、延びない
    let until = Until::after(idle);
    let mut look = tokio::time::interval(idle.min(Duration::from_secs(5)));
    loop {
        tokio::select! {
            // 眠っていたあとは、期限を先に見る
            m = ws.next() => match m {
                _ if until.passed() => return LATE,
                // つながっているかを見るだけのもの(答えは、下の層が返す)
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                None | Some(Err(_) | Ok(Message::Close(_))) => return "端末が切った",
                Some(Ok(_)) => return "この版では、まだ何も操作できない",
            },
            _ = look.tick() => if until.passed() {
                return LATE;
            }
        }
    }
}

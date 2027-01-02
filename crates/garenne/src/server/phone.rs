//! スマホの口:この Mac の tailnet のアドレスだけで待つ、小さな HTTP の口。スマホのアプリが、人を待っている質問に答え、
//! リードの様子を見るのに使う。守ることは docs/SECURITY.md の「スマホの口」。
//!
//! 通すまでに、順に見る:
//! 1. つないできた相手を tailscaled に聞き、自分の tailnet の自分の端末で、この Mac でないこと(つなぎごと)
//! 2. `Host` が待ち受けているアドレスそのものであること(別の名前での読み込みを断る)
//! 3. ブラウザからでないこと:`Origin` が無く、ほかのサイトのページからは付けられないヘッダーが付いていること
//! 4. 登録した端末のトークン。登録したときと同じ端末からであること

use super::*;
use crate::operate::{Stage, Stages};
use crate::phone::{Device, Phone, PhonePairing, PhoneView};
use crate::screen::{FlowState, StepState, TaskView};
use crate::tailscale::{self, Me, Node};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{self, HeaderValue};
use hyper::{Method, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;

const PORT: u16 = 47826;
const PORT_ENV: &str = "GARENNE_PHONE_PORT";
/// ほかのサイトのページから送ろうとすると、ブラウザが先に許しを求めてくる(この口は許さない)ヘッダー
const MARK: &str = "x-garenne";

const MAX_CONNS: usize = 32;
/// 断った相手とのつなぎの数(超えたら、わけも返さずに切る。登録した端末の場所をふさがせないように)
static REFUSED: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
/// 断ったことを、最後に記録に書いた時刻
static REFUSED_LOG: Mutex<Option<std::time::Instant>> = Mutex::new(None);
const REFUSE_TIMEOUT: Duration = Duration::from_secs(2);
const UNSURE: &str = "相手を確かめられない";
const MAX_BODY: usize = 16 << 10;
/// 頼みのヘッダーと本文が届くのを待つ間(次の頼みを待つ間も)
const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// アドレスが変わっていないかを見る間
const RECHECK: Duration = Duration::from_secs(30);
/// 待ち受けられなかったときに、もう一度試すまでの間
const RETRY: Duration = Duration::from_secs(5);

const MAX_IMAGE: u64 = 20 << 20;
/// 1つの質問で見せる画像の数
const MAX_IMAGES: usize = 40;

/// スマホの口の様子
pub(super) struct PhoneDoor {
    rec: Mutex<Phone>,
    on: tokio::sync::watch::Sender<bool>,
    /// 待ち受けている場所か、待ち受けられないわけ
    at: Mutex<Option<Result<String, String>>>,
    /// 端末ごとの段(`rec` の鍵を持ったまま取ってよい。逆はしない)
    stages: Mutex<Stages>,
    /// 操作のつなぎを切る端末
    pub(super) cut: tokio::sync::broadcast::Sender<Cut>,
    /// いま操作しているつなぎ(Mac の画面に見せる)
    pub(super) operating: Operating,
}

/// いま操作しているつなぎ。番号は、つなぎごと
#[derive(Default)]
pub(super) struct Operating(Mutex<(u64, std::collections::BTreeMap<u64, crate::screen::OperatingView>)>);

impl Operating {
    fn lock(&self) -> std::sync::MutexGuard<'_, (u64, std::collections::BTreeMap<u64, crate::screen::OperatingView>)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn add(&self, d: &Device) -> u64 {
        let mut all = self.lock();
        all.0 += 1;
        let n = all.0;
        let since_ms = crate::store::now_ms();
        let v = crate::screen::OperatingView {
            device: d.id.clone(),
            name: d.name.clone(),
            since_ms,
            session: None,
            who: None,
        };
        all.1.insert(n, v);
        n
    }

    pub(super) fn set(&self, n: u64, session: Option<&str>) {
        if let Some(v) = self.lock().1.get_mut(&n) {
            v.session = session.map(String::from);
            // 開いているものの隣に出すので、いま開いているものを開いた時刻にする
            v.since_ms = crate::store::now_ms();
        }
    }

    pub(super) fn remove(&self, n: u64) {
        self.lock().1.remove(&n);
    }

    pub(super) fn view(&self) -> Vec<crate::screen::OperatingView> {
        self.lock().1.values().cloned().collect()
    }
}

/// 操作のつなぎを切る相手
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Cut {
    Device(String),
    All(&'static str),
}

impl PhoneDoor {
    pub(super) fn new(rec: Phone, stages: Stages) -> Self {
        let on = tokio::sync::watch::channel(rec.on()).0;
        let cut = tokio::sync::broadcast::channel(16).0;
        PhoneDoor {
            rec: Mutex::new(rec),
            on,
            at: Mutex::new(None),
            stages: Mutex::new(stages),
            cut,
            operating: Operating::default(),
        }
    }

    pub(super) fn stages(&self) -> std::sync::MutexGuard<'_, Stages> {
        self.stages.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 端末を「答えるだけ」に戻し、操作しているつなぎを切る。書くのを待たずに切る(ディスクが遅くても、書けなくても効くように)
    fn lower(&self, id: &str) -> Result<()> {
        // 段の鍵は、ほかの記録を書いているあいだ待たされる。先に切り、下げてから、そのすき間に始めたものをもう一度切る
        let _ = self.cut.send(Cut::Device(id.into()));
        self.stages().forget(id);
        let _ = self.cut.send(Cut::Device(id.into()));
        self.stages().settle()
    }

    /// 操作しているつなぎを、全部切る
    pub(super) fn cut_all(&self, why: &'static str) {
        let _ = self.cut.send(Cut::All(why));
    }

    fn set_at(&self, at: Option<Result<String, String>>) {
        *self.at.lock().unwrap_or_else(|e| e.into_inner()) = at;
    }

    fn url(&self) -> Option<Result<String, String>> {
        self.at.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

pub(super) async fn with_phone<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut Phone) -> Result<T> + Send + 'static,
) -> Result<T> {
    let c = core.clone();
    tokio::task::spawn_blocking(move || f(&mut c.phone.rec.lock().unwrap_or_else(|e| e.into_inner()))).await?
}

/// 画面からの頼み(CLI には置かない。入れる・登録するのは人なので)
pub(super) enum PhoneAct {
    Show,
    Switch(bool),
    Pair,
    Unpair,
    Remove(String),
    /// 操作もできるようにする(しないなら、答えるだけに戻す)
    Stage(String, bool),
}

pub(super) async fn phone_op(core: &Arc<Core>, act: PhoneAct) -> Result<PhoneView> {
    let mut pairing: Option<PhonePairing> = None;
    match act {
        PhoneAct::Show => {}
        PhoneAct::Switch(on) => {
            // 登録の記録の鍵は、ほかの行を書いているあいだ待たされるので、先にも切る(下の2つも同じ)
            if !on {
                core.phone.cut_all("口が切れた");
            }
            let c = core.clone();
            // 続けて押されても、記録と口の様子が食い違わないように、記録の鍵を持ったまま伝える
            with_phone(core, move |p| {
                // 操作しているつなぎは、切ったことを書くのを待たずに切る(始めかけのものは、この鍵を待ってから、切れているのを見る)
                if !on {
                    c.phone.cut_all("口が切れた");
                }
                let done = p.switch(on);
                // 書けなくても、切ることは効いている
                let on = p.on();
                // もう同じなら、待ち受けを開き直さない
                c.phone.on.send_if_modified(|now| std::mem::replace(now, on) != on);
                done
            })
            .await?;
            // 待ち受けるか、できないと分かるまで少し待ってから、様子を返す
            for _ in 0..40 {
                if core.phone.url().is_some() == on {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
        PhoneAct::Pair => {
            let url = match core.phone.url() {
                Some(Ok(u)) => u,
                Some(Err(e)) => bail!("スマホから開けるようになっていない:{e}"),
                None => bail!("スマホの口が開いていない"),
            };
            pairing = Some(with_phone(core, move |p| p.new_pairing(&url)).await?);
        }
        PhoneAct::Unpair => {
            with_phone(core, |p| {
                p.cancel_pairing();
                Ok(())
            })
            .await?
        }
        PhoneAct::Remove(id) => {
            let _ = core.phone.cut.send(Cut::Device(id.clone()));
            let gone = id.clone();
            let c = core.clone();
            let removed = with_phone(core, move |p| {
                // 操作しているつなぎは、取り消したことを書くのを待たずに切る
                if let Err(e) = c.phone.lower(&id) {
                    eprintln!("garenne: 取り消した端末の、操作の許しを消したことを書けない: {e:#}");
                }
                p.remove(&id)
            })
            .await;
            // 取り消したら、通知の届け先もその場で捨てる(取り消しは書けなくても効くので、届け先も待たずに。捨てたことを
            // 書けなければ、次に見回ったときに書き直す)
            if let Err(e) = with_push(core, move |p| p.set(&gone, None)).await {
                eprintln!("garenne: 取り消した端末の、通知の届け先を捨てたことを書けない: {e:#}");
            }
            removed?
        }
        PhoneAct::Stage(id, operate) => {
            if !operate {
                let _ = core.phone.cut.send(Cut::Device(id.clone()));
            }
            let c = core.clone();
            // 登録の記録の鍵を持ったまま変える(取り消しと重なって、無い端末の段が残らないように)
            with_phone(core, move |p| match (operate, p.has_key(&id)) {
                (_, None) => bail!("その端末は登録されていない(もう取り消した)"),
                (true, Some(false)) => {
                    bail!("この端末の鍵を受け取っていない。端末の登録を取り消して、もう一度登録する")
                }
                (true, Some(true)) => c.phone.stages().raise(&id),
                (false, Some(_)) => c.phone.lower(&id),
            })
            .await?
        }
    }
    let c = core.clone();
    let view = with_phone(core, move |p| {
        // 前に書けなかった行は、窓を開いているあいだに書き直す
        let _ = p.settle();
        let (mut view, mut stages) = (p.view(), c.phone.stages());
        let _ = stages.settle();
        view.devices.iter_mut().for_each(|d| d.operate = stages.of(&d.id) == Stage::Operate);
        Ok(view)
    })
    .await?;
    let (url, error) = match core.phone.url().filter(|_| view.on) {
        Some(Ok(u)) => (Some(u), None),
        Some(Err(e)) => (None, Some(e)),
        None => (None, None),
    };
    Ok(PhoneView { url, error, pairing, ..view })
}

/// 入っているあいだだけ待ち受ける。切ると、つながっているものもその場で切る
pub(super) async fn run_phone(core: Arc<Core>) {
    // 書けなかった取り消しを、書けるようになったら書く(本体を立て直したときに、取り消した端末が戻らないように)
    let c = core.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(RECHECK).await;
            let _ = with_phone(&c, |p| p.settle()).await;
            let c = c.clone();
            let _ = tokio::task::spawn_blocking(move || c.phone.stages().settle()).await;
        }
    });
    let mut on = core.phone.on.subscribe();
    loop {
        if !*on.borrow_and_update() {
            core.phone.set_at(None);
            if on.changed().await.is_err() {
                return;
            }
            continue;
        }
        tokio::select! {
            r = on.changed() => if r.is_err() { return; },
            Err(e) = listen(&core) => {
                let why = format!("{e:#}");
                // 同じわけを、試すたびに記録に書かない
                if core.phone.url() != Some(Err(why.clone())) {
                    eprintln!("garenne: スマホの口で待てない: {why}");
                }
                core.phone.set_at(Some(Err(why)));
                tokio::select! {
                    r = on.changed() => if r.is_err() { return; },
                    _ = tokio::time::sleep(RETRY) => {}
                }
            }
        }
    }
}

/// 待ち受ける。アドレスが変わったか、tailscaled に聞けなくなったら終わる(呼び手が、やり直す)
async fn listen(core: &Arc<Core>) -> Result<std::convert::Infallible> {
    let me = tailscale::me().await?;
    let port = std::env::var(PORT_ENV).ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
    let listener = tokio::net::TcpListener::bind(SocketAddr::new(me.ip, port)).await;
    let listener = listener.with_context(|| format!("{} のポート {port} で待てない", me.ip))?;
    let host = listener.local_addr()?.to_string();
    let url = format!("http://{host}/");
    if core.phone.url() != Some(Ok(url.clone())) {
        eprintln!("garenne: スマホの口は {url}");
    }
    core.phone.set_at(Some(Ok(url)));
    // 落とすと、中のつなぎも全部止まる
    let mut conns = tokio::task::JoinSet::new();
    let mut check = tokio::time::interval_at(tokio::time::Instant::now() + RECHECK, RECHECK);
    loop {
        tokio::select! {
            got = listener.accept(), if conns.len() < MAX_CONNS => match got {
                Ok((stream, peer)) => {
                    conns.spawn(conn(core.clone(), stream, peer, host.clone()));
                }
                Err(e) => {
                    eprintln!("garenne: スマホの口の accept に失敗した: {e}");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            },
            Some(_) = conns.join_next() => {}
            _ = check.tick() => {
                if tailscale::me().await? != me {
                    bail!("この Mac の tailnet での様子が変わった");
                }
            }
        }
    }
}

async fn conn(core: Arc<Core>, stream: tokio::net::TcpStream, peer: SocketAddr, host: String) {
    let who = admit(peer).await;
    let mut _slot = None;
    if let Err(why) = &who {
        let Ok(slot) = REFUSED.try_acquire() else { return };
        _slot = Some(slot);
        // 断られ続ける相手に、記録を増やさせない
        let mut last = REFUSED_LOG.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            *last = Some(std::time::Instant::now());
            eprintln!("garenne: スマホの口で断った({}): {why}(続くものは、1分に1度だけ書く)", peer.ip());
        }
    }
    let admitted = who.clone();
    // 操作のつなぎに切り替わったら、このつなぎの作業の中で続ける(口を切ると、一緒に止まるように)
    let operate = Arc::new(Mutex::new(None));
    let (slot, inner) = (operate.clone(), core.clone());
    let service = hyper::service::service_fn(move |mut req| {
        let (core, who, host, slot) = (inner.clone(), admitted.clone(), host.clone(), slot.clone());
        async move {
            let res = match &who {
                Ok(node) => route(&core, node, &host, &slot, &mut req).await,
                Err(why) if why.starts_with(UNSURE) => refuse(StatusCode::FORBIDDEN, UNSURE),
                Err(why) => refuse(StatusCode::FORBIDDEN, why),
            };
            drain(&mut req, if who.is_ok() { READ_TIMEOUT } else { REFUSE_TIMEOUT }).await;
            Ok::<_, std::convert::Infallible>(guarded(res))
        }
    });
    let mut http = hyper::server::conn::http1::Builder::new();
    // 断った相手とのつなぎは、答えたら閉じる(場所をふさがせない。確かめられなかっただけなら、次のつなぎで確かめ直す)
    http.keep_alive(who.is_ok());
    http.timer(TokioTimer::new())
        .header_read_timeout(if who.is_ok() { READ_TIMEOUT } else { REFUSE_TIMEOUT })
        .max_buf_size(16 << 10);
    // 相手に届いていない量を、切り替えたあとに見るため
    let Ok(link) = std::os::fd::AsFd::as_fd(&stream).try_clone_to_owned() else { return };
    // 相手が切ったなどの失敗は、書かない
    let _ = http.serve_connection(TokioIo::new(stream), service).with_upgrades().await;
    let start = operate.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(s) = start {
        super::operate::run(core, s, link).await;
    }
}

/// 通してよい相手か。この Mac のことも、つなぎごとに聞き直す(ログインし直して ID が変わったすぐあとに、この Mac を
/// ほかの端末と取り違えないように)
async fn admit(peer: SocketAddr) -> Result<Node, String> {
    let ask = async {
        let (me, who): (Me, Node) = tokio::try_join!(tailscale::me(), tailscale::whois(peer))?;
        anyhow::Ok(me.admits(&who).map(|()| who))
    };
    match ask.await {
        Ok(Ok(n)) => Ok(n),
        Ok(Err(why)) => Err(why.into()),
        Err(e) => {
            // わけは、断ったことと一緒に記録に書く(相手には、短い文だけを返す)
            Err(format!("{UNSURE}: {e:#}"))
        }
    }
}

pub(super) type Res = hyper::Response<Full<Bytes>>;

fn body(status: StatusCode, kind: &'static str, bytes: impl Into<Bytes>) -> Res {
    let mut r = hyper::Response::new(Full::new(bytes.into()));
    *r.status_mut() = status;
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    r
}

fn json(status: StatusCode, v: &impl Serialize) -> Res {
    match serde_json::to_vec(v) {
        Ok(b) => body(status, "application/json", b),
        Err(_) => body(StatusCode::INTERNAL_SERVER_ERROR, "application/json", r#"{"error":"答えを作れない"}"#),
    }
}

fn refuse(status: StatusCode, why: &str) -> Res {
    json(status, &Refused { error: why.into() })
}

/// どの答えにも付けるヘッダー。ブラウザで開かれても、ページとして動かさず、ほかのページに読ませず、残させない
fn guarded(mut r: Res) -> Res {
    for (k, v) in [
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; frame-ancestors 'none'"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CACHE_CONTROL, "no-store"),
        (header::HeaderName::from_static("cross-origin-resource-policy"), "same-origin"),
    ] {
        r.headers_mut().insert(k, HeaderValue::from_static(v));
    }
    r
}

/// 頼みごとに要る段。ここに無い頼みは断る(足すときは、docs/SECURITY.md の「操作もできる」と見比べる)
fn needs(get: bool, path: &str) -> Option<Stage> {
    match (get, path) {
        (true, "/api/state" | "/api/board") | (false, "/api/answer" | "/api/pick" | "/api/push") => Some(Stage::Answer),
        (true, p) if p.starts_with("/api/image/") => Some(Stage::Answer),
        (true, "/api/operate") => Some(Stage::Operate),
        _ => None,
    }
}

async fn route(
    core: &Arc<Core>,
    node: &Node,
    host: &str,
    operate: &Mutex<Option<super::operate::Start>>,
    req: &mut hyper::Request<Incoming>,
) -> Res {
    let one = |k: header::HeaderName| {
        let mut all = req.headers().get_all(k).iter();
        all.next().filter(|_| all.next().is_none()).and_then(|v| v.to_str().ok())
    };
    if one(header::HOST) != Some(host) {
        return refuse(StatusCode::MISDIRECTED_REQUEST, "この名前では開けない");
    }
    let path = req.uri().path().to_string();
    let get = req.method() == Method::GET;
    if req.headers().contains_key(header::ORIGIN)
        || !req.headers().contains_key(MARK)
        || !(get || req.method() == Method::POST)
    {
        return refuse(StatusCode::FORBIDDEN, "アプリからの頼みでない");
    }
    // 終わろうとしていれば断る。数えてから見る
    let busy = Busy::new(&core.busy);
    if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
        return refuse(StatusCode::SERVICE_UNAVAILABLE, STOPPING);
    }
    let token = one(header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or_default().to_string();
    if !get && path == "/api/pair" {
        return pair(core, node, req).await;
    }
    let device = match registered(core, &token, node).await {
        Ok(d) => d,
        Err(r) => return *r,
    };
    let Some(need) = needs(get, &path) else { return refuse(StatusCode::NOT_FOUND, "無い") };
    if core.phone.stages().of(&device.id) < need {
        return refuse(StatusCode::FORBIDDEN, "この端末は「答えるだけ」。操作するには、Mac の画面で許す");
    }
    match (get, path.as_str()) {
        (true, "/api/operate") => match super::operate::accept(req, device, host) {
            Ok((res, start)) => {
                *operate.lock().unwrap_or_else(|e| e.into_inner()) = Some(start);
                res
            }
            Err(why) => refuse(StatusCode::BAD_REQUEST, why),
        },
        (true, "/api/state") => {
            let r = state(core, req.uri().query()).await.unwrap_or_else(|e| failed(&e));
            // いまの一覧をもう持っているなら、開いて通知を片付けたあと。頼まれただけでは、届いたか分からない
            if r.status() == StatusCode::NO_CONTENT {
                let id = device.id.clone();
                if let Err(e) = with_push(core, move |p| p.opened(&id)).await {
                    eprintln!("garenne: {e:#}");
                }
            }
            r
        }
        (true, "/api/board") => board_for_phone(core, req.uri().query()).await.unwrap_or_else(|e| failed(&e)),
        (false, "/api/pick") => pick_from_phone(core, device, &token, node, busy, req).await,
        (true, p) if p.starts_with("/api/image/") => image(core, p["/api/image/".len()..].to_string()).await,
        (false, "/api/push") => push_to_phone(core, device, &token, node, req).await,
        (false, "/api/answer") => answer_from_phone(core, device, &token, node, busy, req).await,
        _ => refuse(StatusCode::NOT_FOUND, "無い"),
    }
}

fn failed(e: &anyhow::Error) -> Res {
    eprintln!("garenne: スマホの口: {e:#}");
    refuse(StatusCode::INTERNAL_SERVER_ERROR, "本体の中で失敗した")
}

async fn registered(core: &Arc<Core>, token: &str, node: &Node) -> Result<Device, Box<Res>> {
    let (token, id) = (token.to_string(), node.id.clone());
    match with_phone(core, move |p| Ok((p.on(), p.device(&token, &id)))).await {
        // 登録が無いのとは分ける(401 を受けたアプリは、トークンを捨てるので)
        Ok((false, _)) => Err(Box::new(refuse(StatusCode::SERVICE_UNAVAILABLE, "スマホの口が切れている"))),
        Ok((true, Some(d))) => Ok(d),
        Ok((true, None)) => Err(Box::new(refuse(StatusCode::UNAUTHORIZED, "この端末は、まだ登録していない"))),
        Err(e) => Err(Box::new(failed(&e))),
    }
}

/// 答える前に、読んでいない本文を読み捨てる(読み終えていれば、すぐ終わる)。読まずに断ってつなぎを閉じると、あとから届いた本文に
/// OS が RST を返し、相手は、断ったわけの代わりに、つなぎのエラーを受け取ることがある
async fn drain(req: &mut hyper::Request<Incoming>, limit: Duration) {
    let _ = tokio::time::timeout(limit, Limited::new(req.body_mut(), MAX_BODY).collect()).await;
}

async fn read<T: serde::de::DeserializeOwned>(req: &mut hyper::Request<Incoming>) -> Result<T, Box<Res>> {
    let bad = |s, why: &str| Box::new(refuse(s, why));
    let got = tokio::time::timeout(READ_TIMEOUT, Limited::new(req.body_mut(), MAX_BODY).collect()).await;
    let Ok(Ok(got)) = got else {
        return Err(bad(StatusCode::BAD_REQUEST, "頼みを読めない(長すぎるか、届かない)"));
    };
    // 中身は、エラーに写さない(登録の番号が入りうるので)
    serde_json::from_slice(&got.to_bytes()).map_err(|_| bad(StatusCode::BAD_REQUEST, "頼みの形が違う"))
}

#[derive(Deserialize, JsonSchema)]
struct PairReq {
    code: String,
    /// 端末の中の鍵の、公開鍵(P-256。X9.63 の圧縮しない形を base64 に)。付けると、Mac の画面で「操作もできる」に上げられる。あとからは
    /// 足せない
    #[serde(default)]
    key: Option<String>,
}

async fn pair(core: &Arc<Core>, node: &Node, req: &mut hyper::Request<Incoming>) -> Res {
    let PairReq { code, key } = match read(req).await {
        Ok(r) => r,
        Err(r) => return *r,
    };
    if key.as_deref().is_some_and(|k| crate::operate::read_key(k).is_err()) {
        return refuse(StatusCode::BAD_REQUEST, "端末の鍵の形が違う");
    }
    let (id, name) = (node.id.clone(), node.name.clone());
    let shown = name.clone();
    match with_phone(core, move |p| p.pair(&code, &id, &name, key)).await {
        Ok((token, id)) => {
            eprintln!("garenne: スマホの口に端末を登録した: {shown}");
            json(StatusCode::OK, &Paired { token, id: Some(id) })
        }
        Err(e) => refuse(StatusCode::FORBIDDEN, &format!("{e:#}")),
    }
}

#[derive(Deserialize, JsonSchema)]
struct AnswerReq {
    ask: String,
    choice: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

async fn answer_from_phone(
    core: &Arc<Core>,
    device: Device,
    token: &str,
    node: &Node,
    busy: Busy,
    req: &mut hyper::Request<Incoming>,
) -> Res {
    let AnswerReq { ask, choice, text, note } = match read(req).await {
        Ok(r) => r,
        Err(r) => return *r,
    };
    // 本文が届くのを待つあいだに、取り消されているかもしれない
    if let Err(r) = registered(core, token, node).await {
        return *r;
    }
    let core = core.clone();
    // スマホが途中で切れても、答えを記録してから知らせるまでを終わらせる
    let done = tokio::spawn(async move {
        let _busy = busy;
        if let Err(e) = answer_on_screen(&core, ask.clone(), choice, text, note).await {
            // もう聞いていないなら、分けて返す(前に送った答えが届いていたのかを、アプリが見分けられるように)
            let open = asks(&core).await.map(|(a, q)| a.iter().chain(q.iter().map(|q| &q.ask)).any(|a| a.id == ask));
            return Ok(Some((if matches!(open, Ok(false)) { StatusCode::GONE } else { StatusCode::CONFLICT }, e)));
        }
        let id = device.id.clone();
        if let Err(e) = with_phone(&core, move |p| p.answered(&id, &ask)).await {
            eprintln!("garenne: {} から答えたことを書けない: {e:#}", device.name);
        }
        anyhow::Ok(None)
    });
    match done.await {
        Ok(Ok(None)) => json(StatusCode::OK, &serde_json::json!({ "ok": true })),
        // わけは人に見せる(もう答えた、文が要る、など)
        Ok(Ok(Some((status, e)))) => refuse(status, &format!("{e:#}")),
        Ok(Err(e)) => failed(&e),
        Err(e) => failed(&e.into()),
    }
}

/// 通知の届け先
#[derive(Deserialize, JsonSchema)]
struct PushReq {
    /// Apple が端末に渡した番号(16進)。無ければ、もう送らない
    #[serde(default)]
    token: Option<String>,
    /// アプリの ID
    topic: String,
}

async fn push_to_phone(
    core: &Arc<Core>,
    device: Device,
    token: &str,
    node: &Node,
    req: &mut hyper::Request<Incoming>,
) -> Res {
    let PushReq { token: to, topic } = match read(req).await {
        Ok(r) => r,
        Err(r) => return *r,
    };
    let to = to.map(|token| crate::push::Address { token, topic });
    if to.as_ref().is_some_and(|a| a.check().is_err()) {
        return refuse(StatusCode::BAD_REQUEST, "通知の届け先の形が違う");
    }
    let (c, token, node) = (core.clone(), token.to_string(), node.id.clone());
    let put = with_phone(core, move |p| {
        // 本文が届くのを待つあいだに、取り消されているかもしれない。登録の鍵を持ったまま書くので、取り消しが届け先を
        // 捨てたあとに、書き戻すことは無い
        if !p.on() || p.device(&token, &node).is_none_or(|d| d.id != device.id) {
            return Ok(false);
        }
        c.push.lock().unwrap_or_else(|e| e.into_inner()).set(&device.id, to).map(|()| true)
    });
    match put.await {
        // 口が切れているのか、登録が無いのかは、アプリが次に読むときに分かる
        Ok(false) => refuse(StatusCode::CONFLICT, "登録が取り消されたか、スマホの口が切れた"),
        Ok(true) => json(StatusCode::OK, &serde_json::json!({ "ok": true })),
        Err(e) => failed(&e),
    }
}

async fn with_push<T: Send + 'static>(
    core: &Arc<Core>,
    f: impl FnOnce(&mut crate::push::Push) -> T + Send + 'static,
) -> T {
    let c = core.clone();
    let r = tokio::task::spawn_blocking(move || f(&mut c.push.lock().unwrap_or_else(|e| e.into_inner()))).await;
    r.expect("通知の届け先を扱う途中で落ちた")
}

/// 答え待ちの数を見る間(`GARENNE_PUSH_POLL_MS`。0 なら、通知を送らない)
fn push_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_PUSH_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(5_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// 答え待ちの数が変わったら、登録した iPhone に知らせる
pub(super) async fn run_push(core: Arc<Core>) {
    let Some(every) = push_interval() else { return };
    // 続けてしくじったら、送るのは間を空ける(鍵が無い、つながらない、など)。答え待ちは見続ける
    let (mut failed, mut wait) = (0usize, 0u32);
    // 窓口に知らせ直すまで(送るほうの失敗とは、別に数える)
    let mut tell = 0u32;
    let mut said = String::new();
    loop {
        tokio::time::sleep(every).await;
        wait = wait.saturating_sub(1);
        tell = tell.saturating_sub(1);
        let data = core.data_dir.clone();
        let stop = tokio::task::spawn_blocking(move || crate::push::stopped(&data)).await;
        let stop = stop.unwrap_or(Some(crate::push::Stop::Told));
        if stop.is_some() {
            // op を呼んでいるあいだに本体が落ちると、読めなかったことを書けていない
            let data = core.data_dir.clone();
            let _ = tokio::task::spawn_blocking(move || crate::push::note_key(&data, false)).await;
        }
        // 窓口がいないか、知らせる前に本体が落ちたら、届くまで知らせ直す
        if stop == Some(crate::push::Stop::Untold) && tell == 0 && !tell_stop(&core).await {
            tell = 12;
        }
        match push_once(&core, wait == 0 && stop.is_none()).await {
            Ok(false) => {}
            Ok(true) => (failed, said) = (0, String::new()),
            // 印が残っているので、次に回ったときに知らせる
            Err(e) if e.is::<crate::push::Stuck>() => {
                eprintln!("garenne: iPhone への通知を止めた: {e:#}");
            }
            Err(e) => {
                failed += 1;
                wait = [12, 60, 180][failed.min(3) - 1];
                let why = format!("{e:#}");
                if why != said {
                    eprintln!("garenne: iPhone に知らせられない: {why}");
                    said = why;
                }
            }
        }
    }
}

/// 手で作った設定を見る間(`GARENNE_SETUP_POLL_MS`。0 なら、見ない)
fn setup_interval() -> Option<Duration> {
    let ms = std::env::var("GARENNE_SETUP_POLL_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60_000);
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// 手で作った設定が、使わないまま残っていたら、窓口に1回だけ知らせる
pub(super) async fn watch_setup(core: Arc<Core>) {
    let Some(every) = setup_interval() else { return };
    let mut said = String::new();
    loop {
        let data = core.data_dir.clone();
        let got = tokio::task::spawn_blocking(move || crate::setup::watch(&data)).await;
        match got.map_err(Into::into).flatten() {
            Ok(all) => {
                said.clear();
                for u in all {
                    tell_unused(&core, u).await;
                }
            }
            Err(e) => {
                let why = format!("{e:#}");
                if why != said {
                    eprintln!("garenne: 手で作った設定を見られない: {why}");
                    said = why;
                }
            }
        }
        tokio::time::sleep(every).await;
    }
}

async fn tell_unused(core: &Arc<Core>, u: crate::setup::Unused) {
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return };
    let (id, name, why) = (&u.id, &u.name, &u.why);
    let body = format!(
        "「{name}」のために手で作った設定が、使っていないまま残っている({why})。\n\
         人に、片付けるかを1つだけ聞く。答えが出るまで、何も消さない。\n\
         片付けるなら、`garenne setup` に出る順に進める。この Mac の設定の外し方もそこに出る(消す前に、消すものを人に見せる)。\
         人にしかできないものは、人が済ませるたびに `garenne setup done {id} <名前>` で印を付ける。\n\
         のちに使うので残すなら、`garenne setup keep {id} \"<人のわけ>\"` で書いておく(また使い始めたら、自分で外れる)。"
    );
    if let Err(e) = core_notify(core, desk, crate::proto::Kind::Report, body).await {
        eprintln!("garenne: 使っていない設定をメインエージェントに知らせられない: {e:#}");
        return;
    }
    let data = core.data_dir.clone();
    if let Ok(Err(e)) = tokio::task::spawn_blocking(move || crate::setup::told(&data, &u.id)).await {
        eprintln!("garenne: {e:#}");
    }
}

/// op を呼ぶのをやめたことを、窓口に知らせる。知らせ終えたか
async fn tell_stop(core: &Arc<Core>) -> bool {
    let Ok(desk) = holder_of(core, crate::session::Role::Desk).await else { return false };
    let body = "iPhone への通知を止めた。1Password の op を呼んだが、返らないか、返る前に本体が落ちた。人の画面に、許可を求める macOS の\
                窓が出ているかもしれない。くり返し窓を出さないように、もう op を呼ばない。\n\
                人に、窓が出ていないかを聞く。出ていれば、「許可」を押してもらう。そのあと `garenne push-check` を流す(何も送らない)。\
                通れば、通知は自分で始め直す。";
    // 窓口に動いてほしいので、起きる種類で送る
    if let Err(e) = core_notify(core, desk, crate::proto::Kind::Report, body.into()).await {
        eprintln!("garenne: 通知を止めたことをメインエージェントに知らせられない: {e:#}");
        return false;
    }
    let data = core.data_dir.clone();
    let told = move || match crate::push::stopped(&data) {
        // 知らせるあいだに push-check が通っていたら、止めた印を書き戻さない
        None => Ok(()),
        Some(_) => crate::push::mark(&data, Some(crate::push::Stop::Told)),
    };
    matches!(tokio::task::spawn_blocking(told).await, Ok(Ok(())))
}

/// 鍵を取り出す。呼ぶ前に印を書き、返ったら消す
fn open_key(core: &Core, s: &crate::push::Settings) -> Result<Option<crate::push::Sender>> {
    // 呼んでいるあいだに本体を入れ替えると、返らなかったのと見分けられないので、待たせる
    let _busy = Busy::new(&core.busy);
    if core.stopping.load(std::sync::atomic::Ordering::SeqCst) {
        return Ok(None);
    }
    crate::push::mark(&core.data_dir, Some(crate::push::Stop::Untold))?;
    let got = s.open();
    crate::push::note_key(&core.data_dir, got.is_ok());
    // 返らなかったら、書き直す(待つあいだに push-check が通って、印が消えていることがある)
    let stuck = matches!(&got, Err(e) if e.is::<crate::push::Stuck>());
    crate::push::mark(&core.data_dir, stuck.then_some(crate::push::Stop::Untold))?;
    got.map(Some)
}

/// 1回見て、要るなら送る。送ったら true
async fn push_once(core: &Arc<Core>, send: bool) -> Result<bool> {
    let (on, alive) = with_phone(core, |p| Ok((p.on(), p.ids()))).await?;
    // 取り消した端末の番号は、口が切れていても、ここで捨てる
    if !with_push(core, move |p| p.keep(&alive)).await? || !on {
        return Ok(false);
    }
    let Some(settings) = tokio::task::spawn_blocking(crate::push::Settings::load).await?? else { return Ok(false) };
    if !see_asks(core).await? || !send {
        return Ok(false);
    }
    // 鍵を取り出すには数秒かかるので、そのあとの様子で、何を送るかを決め直す
    let c = core.clone();
    let Some(mut sender) = tokio::task::spawn_blocking(move || open_key(&c, &settings)).await?? else {
        return Ok(false);
    };
    if !see_asks(core).await? {
        return Ok(false);
    }
    let c = core.clone();
    tokio::task::spawn_blocking(move || {
        let push = || c.push.lock().unwrap_or_else(|e| e.into_inner());
        let due = push().due(crate::push::away);
        let mut trouble = None;
        for (id, note) in due {
            // 送れたかが分かるまで、本体の入れ替えを待たせる
            let _busy = Busy::new(&c.busy);
            if c.stopping.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            // 鍵を読むあいだに設定を外したなら、もう送らない
            if !matches!(crate::push::Settings::load(), Ok(Some(_))) {
                break;
            }
            let Some((to, old)) = push().begin(&id, note)? else { continue };
            let given = {
                // 記録の鍵を持ったまま頼む。取り消しか切ることが済んだあとに、送り始めることは無い
                let p = c.phone.rec.lock().unwrap_or_else(|e| e.into_inner());
                if p.on() && p.ids().contains(&id) { sender.give(note, &to).map(|()| true) } else { Ok(false) }
            };
            let got = match given {
                Ok(true) => sender.answer(),
                Ok(false) => {
                    push().undo(&id, old, note);
                    continue;
                }
                Err(e) => Err(e),
            };
            match got {
                Ok(a) if a.gone => {
                    eprintln!("garenne: iPhone の通知の届け先を捨てた: {}", a.why.unwrap_or_default());
                    push().gone(&id, &to)?;
                }
                Ok(crate::push::Answer { why: None, .. }) => {
                    push().done(&id, note)?;
                    crate::setup::note(&c.data_dir, crate::push::SETUP, |r| r.used_ms = Some(crate::store::now_ms()));
                }
                Ok(a) => {
                    push().undo(&id, old, note);
                    trouble = a.why;
                }
                // 子が答えないなら、ほかの端末にも送れない
                Err(e) => {
                    push().undo(&id, old, note);
                    return Err(e);
                }
            }
        }
        match trouble {
            Some(why) => bail!("{why}"),
            None => Ok(true),
        }
    })
    .await?
}

/// いまの答え待ちを見て、知らせるものがあるか
async fn see_asks(core: &Arc<Core>) -> Result<bool> {
    let open = asks(core).await?.0.into_iter().filter(|a| a.for_human()).map(|a| a.id).collect();
    with_push(core, move |p| {
        p.see(open)?;
        Ok(!p.due(crate::push::away).is_empty())
    })
    .await
}

#[derive(Deserialize, JsonSchema)]
struct PickReq {
    ticket: String,
}

/// 候補を「着手してよい」にする。候補のほか(済みを戻す、など)は、スマホからはしない
async fn pick_from_phone(
    core: &Arc<Core>,
    device: Device,
    token: &str,
    node: &Node,
    busy: Busy,
    req: &mut hyper::Request<Incoming>,
) -> Res {
    let PickReq { ticket } = match read(req).await {
        Ok(r) => r,
        Err(r) => return *r,
    };
    let (core, token, node) = (core.clone(), token.to_string(), node.clone());
    let done = tokio::spawn(async move {
        let _busy = busy;
        let _one = core.giving.lock().await;
        // 鍵を待つあいだに、取り消されたか、切られたかもしれない
        if let Err(r) = registered(&core, &token, &node).await {
            return Ok(Some(*r));
        }
        let seen = Some(crate::ticket::State::Candidate);
        let act = crate::ticket::TicketAct::Pick { id: ticket.clone(), said: None, seen };
        let r = ticket_change(&core, act, None, true, Default::default()).await?;
        if !r.ok {
            bail!("{}", r.error.unwrap_or_default());
        }
        let id = device.id.clone();
        if let Err(e) = with_phone(&core, move |p| p.picked(&id, &ticket)).await {
            eprintln!("garenne: {} から着手の印を付けたことを書けない: {e:#}", device.name);
        }
        Ok(None)
    });
    match done.await {
        Ok(Ok(Some(refused))) => refused,
        Ok(Ok(None)) => json(StatusCode::OK, &serde_json::json!({ "ok": true })),
        Ok(Err(e)) => refuse(StatusCode::CONFLICT, &format!("{e:#}")),
        Err(e) => failed(&e.into()),
    }
}

/// スマホに見せる看板。セッションとタスクの ID は出さない
#[derive(Serialize, JsonSchema)]
struct BoardShown {
    tickets: Vec<TicketShown>,
    /// チケット無しで始めた、開いているタスク
    loose: Vec<TicketShown>,
}

#[derive(Serialize, JsonSchema)]
struct TicketShown {
    id: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    /// リポジトリのフォルダの名前
    #[serde(skip_serializing_if = "Option::is_none")]
    repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    priority: Option<crate::ticket::Priority>,
    state: crate::ticket::State,
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<String>,
    /// 先に済ませるもの
    waiting: Vec<String>,
    steps: Vec<StepState>,
    /// 今の工程の名前
    #[serde(skip_serializing_if = "Option::is_none")]
    step: Option<String>,
    moved_ms: u64,
}

async fn board_for_phone(core: &Arc<Core>, query: Option<&str>) -> Result<Res> {
    use crate::screen::StepView;
    let b = board(core).await?;
    let now = |s: &[StepView]| s.iter().find(|s| s.state == StepState::Current).map(|s| s.name.clone());
    let states = |s: &[StepView]| s.iter().map(|s| s.state).collect::<Vec<_>>();
    let tickets = b.tickets.into_iter().map(|t| TicketShown {
        repo: Path::new(&t.repo).file_name().map(|n| n.to_string_lossy().into_owned()),
        step: now(&t.steps),
        steps: states(&t.steps),
        id: t.id,
        title: t.title,
        body: t.body,
        priority: Some(t.priority),
        state: t.state,
        by: Some(t.by),
        waiting: t.waiting,
        moved_ms: t.moved_ms,
    });
    let loose = b.loose.into_iter().filter(|t| !t.closed).map(|t| TicketShown {
        step: now(&t.steps),
        steps: states(&t.steps),
        id: t.id,
        title: t.title,
        body: None,
        repo: None,
        priority: None,
        state: crate::ticket::State::Assigned,
        by: None,
        waiting: Vec::new(),
        moved_ms: t.moved_ms,
    });
    stamped(&BoardShown { tickets: tickets.collect(), loose: loose.collect() }, query)
}

/// アプリとのやり取りの形。スマホのアプリの型は、ここから書き出した Schema(`schema/phone.json`)から作る
#[cfg(test)]
#[derive(JsonSchema)]
#[schemars(title = "garenne のスマホの口")]
#[allow(dead_code)]
struct PhoneProtocol {
    pair: PairReq,
    paired: Paired,
    state: StateReply,
    board: BoardReply,
    answer: AnswerReq,
    pick: PickReq,
    push: PushReq,
    refused: Refused,
    operate_out: super::operate::OperateOut,
    operate_in: super::operate::OperateIn,
}

/// `/api/state` の答え
#[cfg(test)]
#[derive(JsonSchema)]
#[allow(dead_code)]
struct StateReply {
    /// 次に `since` に付けると、変わっていなければ中身の無い 204 を返す
    stamp: String,
    state: Shown,
}

/// `/api/board` の答え
#[cfg(test)]
#[derive(JsonSchema)]
#[allow(dead_code)]
struct BoardReply {
    /// 次に `since` に付けると、変わっていなければ中身の無い 204 を返す
    stamp: String,
    state: BoardShown,
}

/// 登録できた答え
#[derive(Serialize, JsonSchema)]
struct Paired {
    token: String,
    /// 端末の ID(操作の確かめで署名する文に入れる。前の版の本体は付けない)
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
}

/// 断るときの答え
#[derive(Serialize, JsonSchema)]
struct Refused {
    /// 人に見せるわけ
    error: String,
}

/// 前に渡した印(`since`)と同じなら、中身を返さない
fn stamped(shown: &impl Serialize, query: Option<&str>) -> Result<Res> {
    let stamp = format!("{:08x}", crate::screen::stamp(shown));
    if query == Some(&format!("since={stamp}")) {
        return Ok(body(StatusCode::NO_CONTENT, "application/json", Bytes::new()));
    }
    Ok(json(StatusCode::OK, &serde_json::json!({ "stamp": stamp, "state": shown })))
}

/// スマホに見せる一覧。セッションの ID は、役と仕事の題に直す
#[derive(Serialize, JsonSchema)]
struct Shown {
    asks: Vec<AskShown>,
    /// メインエージェントの様子(いなければ無し)
    #[serde(skip_serializing_if = "Option::is_none")]
    desk: Option<AgentShown>,
    leads: Vec<LeadShown>,
    /// 人が選ぶのを待っている候補の数(分からなければ無し)
    #[serde(skip_serializing_if = "Option::is_none")]
    candidates: Option<u32>,
}

#[derive(Serialize, JsonSchema)]
struct AskShown {
    id: String,
    /// 何についての、誰からのものか
    source: String,
    question: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    background: Option<String>,
    /// 選ぶ所の上に出す、短い本文(あれば `background` の代わりに出す。`background` には全部が入っている)
    #[serde(skip_serializing_if = "Option::is_none")]
    brief: Option<String>,
    /// 閉じておき、開けば読めるようにする、くわしいこと
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    images: Vec<ImageShown>,
    choices: Vec<crate::ask::Choice>,
    /// 人の番(でなければ、タスクリードが対応中)
    mine: bool,
    /// ひとことを受け取るのが、聞いたエージェントか(でなければ、タスクリード)
    agent: bool,
}

/// 背景に書かれた画像
#[derive(Serialize, Clone, PartialEq, Eq, Debug, JsonSchema)]
struct ImageShown {
    /// `/api/image/` に続ける名前
    key: String,
    /// 書いてあったとおりの場所
    text: String,
    name: String,
    /// 縦横の画素の数(PNG だけ)。読み込む前から場所を取り、読み込んだときに選ぶところがずれて、押し間違えないように
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
}

/// PNG の頭に書かれた、縦横の画素の数
fn png_size(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut head = [0; 24];
    // 途中で名前付きパイプに替わっても、止まらない
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path);
    file.ok()?.read_exact(&mut head).ok()?;
    let at = |i: usize| u32::from_be_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    (head.starts_with(b"\x89PNG\r\n\x1a\n") && &head[12..16] == b"IHDR").then(|| (at(16), at(20)))
}

#[derive(Serialize, JsonSchema)]
struct AgentShown {
    /// working・idle・done・blocked・error か、立っていなければ stopped、分からなければ unknown
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    msg: Option<String>,
}

#[derive(Serialize, JsonSchema)]
struct LeadShown {
    title: String,
    agent: AgentShown,
    /// 工程の並び(ワークフローを進めていなければ空)
    steps: Vec<StepState>,
    /// 今の工程の名前
    #[serde(skip_serializing_if = "Option::is_none")]
    step: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    flow: Option<FlowState>,
    /// 待っているもの
    #[serde(skip_serializing_if = "Option::is_none")]
    waiting: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prs: Option<crate::screen::PrsView>,
}

fn agent(s: Option<&proto::SessionView>) -> AgentShown {
    let s = match s {
        Some(s) if s.state == "running" => s,
        // 持ち手に聞けないだけなら、止まったとは言わない
        Some(s) if s.state == "unknown" => return AgentShown { state: "unknown".into(), msg: None },
        _ => return AgentShown { state: "stopped".into(), msg: None },
    };
    let a = s.activity.as_ref();
    AgentShown { state: a.map_or("unknown".into(), |a| a.state.clone()), msg: a.and_then(|a| a.msg.clone()) }
}

fn lead(t: TaskView, sessions: &[proto::SessionView]) -> LeadShown {
    let agent = agent(sessions.iter().find(|s| t.lead.as_ref() == Some(&s.rec.id)));
    let flow = t.flow.as_ref();
    let step = flow.map(|f| f.steps.iter().find(|s| s.id == f.step).map_or(f.step.clone(), |s| s.name.clone()));
    LeadShown {
        title: t.title,
        agent,
        step,
        flow: flow.map(|f| f.state),
        waiting: flow.and_then(|f| f.waiting.clone()),
        steps: flow.map(|f| f.steps.iter().map(|s| s.state).collect()).unwrap_or_default(),
        prs: t.prs,
    }
}

/// 一覧。`since` が前に渡した印と同じなら、中身を返さない
async fn state(core: &Arc<Core>, query: Option<&str>) -> Result<Res> {
    let sessions = views(core).await?;
    let (asks, _) = asks(core).await?;
    let tasks = task_views(core, Default::default()).await?;
    let names = super::board::Names::load(core).await?;
    let asks = tokio::task::spawn_blocking(move || {
        let shown = |a: crate::ask::Ask| {
            let from = a.from.as_deref().map(|f| format!("{} から", names.who(Some(f))));
            // どこの、何の話か。どちらも分からなければ、だれからか
            let known = a.repo.iter().chain(&a.about).cloned().collect::<Vec<_>>();
            let source = if known.is_empty() { from.unwrap_or_default() } else { known.join(" · ") };
            AskShown {
                source,
                // 「くわしく」だけに書いた画像は、閉じているあいだ出さない
                images: a
                    .brief
                    .as_deref()
                    .or(a.background.as_deref())
                    .map(images)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|i| i.0)
                    .collect(),
                mine: a.for_human(),
                agent: a.from.is_some(),
                id: a.id,
                question: a.question,
                background: a.background,
                brief: a.brief,
                detail: a.detail,
                choices: a.choices,
            }
        };
        asks.into_iter().map(shown).collect()
    })
    .await?;
    let desk = sessions
        .iter()
        .find(|s| s.rec.role == Some(crate::session::Role::Desk) && matches!(s.state.as_str(), "running" | "unknown"));
    let shown = Shown {
        asks,
        desk: desk.map(|s| agent(Some(s))),
        leads: tasks.into_iter().filter(|t| !t.closed).map(|t| lead(t, &sessions)).collect(),
        candidates: board_mark(core).await.ok().map(|m| m.candidates),
    };
    stamped(&shown, query)
}

const IMAGE_ENDS: [&str; 5] = [".png", ".jpg", ".jpeg", ".gif", ".webp"];

/// 文に絶対の場所(か `~/`)で書かれた画像と、そのファイル。あるものだけを、書いてある順に
fn images(text: &str) -> Vec<(ImageShown, PathBuf)> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut out: Vec<(ImageShown, PathBuf)> = Vec::new();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        let mut at = 0;
        while let Some(start) = line[at..].find(['/', '~']).map(|i| at + i) {
            at = start + 1;
            let before = line[..start].chars().next_back();
            let path_like = |c: char| c.is_ascii_alphanumeric() || "/._~@-".contains(c);
            if before.is_some_and(path_like) || (line[start..].starts_with('~') && !line[start..].starts_with("~/")) {
                continue;
            }
            // 空白や日本語の入った名前もあるので、画像の名前の終わりになりうるところを、近いものから試す
            let mut ends: Vec<usize> = IMAGE_ENDS
                .iter()
                .flat_map(|e| lower[start..].match_indices(e).map(|(i, e)| start + i + e.len()))
                .filter(|&e| !line[e..].starts_with(|c: char| c.is_ascii_alphanumeric()))
                .collect();
            ends.sort();
            let found = ends.into_iter().take(8).find_map(|end| {
                let text = &line[start..end];
                let path = match text.strip_prefix("~/") {
                    Some(rest) => home.as_ref()?.join(rest),
                    None => PathBuf::from(text),
                };
                std::fs::metadata(&path).is_ok_and(|m| m.is_file()).then_some((end, text, path))
            });
            let Some((end, text, path)) = found else { continue };
            at = end;
            let hex = Sha256::digest(path.as_os_str().as_encoded_bytes());
            let key: String = hex.iter().take(16).map(|b| format!("{b:02x}")).collect();
            if out.iter().any(|(i, _)| i.key == key) {
                continue;
            }
            let (width, height) = png_size(&path).unzip();
            out.push((ImageShown { key, text: text.into(), name: String::new(), width, height }, path));
            if out.len() == MAX_IMAGES {
                return apart(out);
            }
        }
    }
    apart(out)
}

/// 同じ名前の画像(before/home.png と after/home.png など)には、見分けの付くところまで上のフォルダを付ける
fn apart(mut all: Vec<(ImageShown, PathBuf)>) -> Vec<(ImageShown, PathBuf)> {
    let tail = |p: &Path, n: usize| -> PathBuf {
        let parts: Vec<_> = p.components().collect();
        parts[parts.len().saturating_sub(n)..].iter().collect()
    };
    let paths: Vec<PathBuf> = all.iter().map(|(_, p)| p.clone()).collect();
    for (i, (shown, p)) in all.iter_mut().enumerate() {
        let same = |n: usize| paths.iter().enumerate().any(|(j, q)| j != i && tail(q, n) == tail(p, n));
        let n = (1..p.components().count()).find(|n| !same(*n)).unwrap_or(usize::MAX);
        shown.name = tail(p, n).to_string_lossy().into_owned();
    }
    all
}

/// 中身の頭から見た、画像の種類(名前だけが画像のものは渡さない。SVG は中にスクリプトを書けるので扱わない)
fn image_kind(b: &[u8]) -> Option<&'static str> {
    match b {
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

/// 答えを待っている質問の背景に書かれた画像だけを返す(ほかのファイルを、場所を指して読ませない)
async fn image(core: &Arc<Core>, key: String) -> Res {
    let asks = match asks(core).await {
        Ok((a, _)) => a,
        Err(e) => return failed(&e),
    };
    let read = tokio::task::spawn_blocking(move || {
        let all = asks.iter().filter_map(|a| a.background.as_deref()).flat_map(images);
        let path = all.into_iter().find(|(i, _)| i.key == key)?.1;
        // 見たあとで管などに替わっていても、開いて止まらない
        let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path).ok()?;
        let m = file.metadata().ok().filter(|m| m.is_file() && m.len() <= MAX_IMAGE)?;
        let mut buf = Vec::with_capacity(m.len() as usize);
        std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_IMAGE), &mut buf).ok()?;
        Some((image_kind(&buf)?, buf))
    });
    match read.await {
        Ok(Some((kind, buf))) => body(StatusCode::OK, kind, buf),
        Ok(None) => refuse(StatusCode::NOT_FOUND, "画像が無いか、大きすぎる"),
        Err(e) => failed(&e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// アプリの型(`schema/phone.json` と、そこから書き出した Swift)が、口の型と同じか
    #[test]
    fn phone_schema_files_are_up_to_date() {
        use crate::screen::{check_file, swift};
        let schema = crate::records::without_record_only(schemars::schema_for!(PhoneProtocol).to_value());
        check_file("schema/phone.json", &(serde_json::to_string_pretty(&schema).unwrap() + "\n"));
        check_file(
            "ios/Kit/Sources/GarenneKit/PhoneProtocol.swift",
            &swift::generate(&schema, "schema/phone.json", None),
        );
    }

    #[test]
    fn a_picture_tells_its_size_before_it_is_read() {
        let d = std::env::temp_dir().join(format!("garenne-size-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([2384u32.to_be_bytes(), 1464u32.to_be_bytes()].concat());
        std::fs::write(d.join("a.png"), &png).unwrap();
        std::fs::write(d.join("short.png"), &png[..20]).unwrap();
        std::fs::write(d.join("b.jpg"), [0u8; 64]).unwrap();
        let text = ["a.png", "short.png", "b.jpg"].map(|n| d.join(n).display().to_string()).join("\n");
        let sizes: Vec<_> = images(&text).into_iter().map(|(i, _)| i.width.zip(i.height)).collect();
        assert_eq!(sizes, [Some((2384, 1464)), None, None]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn images_are_found_in_the_text() {
        let d = std::env::temp_dir().join(format!("garenne-images-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a b")).unwrap();
        let d = d.canonicalize().unwrap();
        for n in ["1.png", "a b/画面 2.PNG", "x.txt"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let p = d.display();
        let text = format!(
            "見て:{p}/1.png と「{p}/a b/画面 2.PNG」。\n![x]({p}/1.png)\nhttps://example.com{p}/1.png {p}/none.png {p}/x.txt"
        );
        let got: Vec<_> = images(&text).into_iter().map(|(i, _)| (i.text, i.name)).collect();
        assert_eq!(
            got,
            [(format!("{p}/1.png"), "1.png".to_string()), (format!("{p}/a b/画面 2.PNG"), "画面 2.PNG".into())]
        );
        // 同じ名前のものは、フォルダで見分ける
        for n in ["before", "after"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
            std::fs::write(d.join(n).join("home.png"), b"x").unwrap();
        }
        let got = images(&format!("{p}/before/home.png {p}/after/home.png {p}/1.png"));
        assert_eq!(
            got.iter().map(|(i, _)| i.name.as_str()).collect::<Vec<_>>(),
            ["before/home.png", "after/home.png", "1.png"]
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_real_images_are_served() {
        assert_eq!(image_kind(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(image_kind(b"RIFF0000WEBPVP8 "), Some("image/webp"));
        for b in [&b"<svg xmlns="[..], b"-----BEGIN", b"", b"RIFF0000WAVE"] {
            assert_eq!(image_kind(b), None);
        }
    }
}

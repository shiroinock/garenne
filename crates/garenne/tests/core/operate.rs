//! スマホからの操作の守り:人が Mac で許した端末だけが、つなぐたびに端末の鍵で確かめてから始められ、いつでもその場で切れる

use crate::harness::*;
use crate::phone::{Site, code, done, http, launch, launch_with, on};
use base64ct::{Base64, Encoding};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{Value, json};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::{Error, Message, WebSocket, client::IntoClientRequest, handshake::HandshakeError};

struct Iphone {
    key: SigningKey,
    token: String,
    id: String,
}

fn public(k: &SigningKey) -> String {
    Base64::encode_string(k.verifying_key().to_encoded_point(false).as_bytes())
}

fn pair(site: &Site, s: &mut Screen) -> Iphone {
    let key = SigningKey::from_slice(&[7; 32]).unwrap();
    let r = site.post("/api/pair", "", json!({"code": code(s), "key": public(&key)}));
    assert_eq!(r.status, 200, "{}", r.head);
    let of = |k: &str| r.json()[k].as_str().unwrap().to_string();
    Iphone { key, token: of("token"), id: of("id") }
}

fn stage(s: &mut Screen, p: &Iphone, operate: bool) -> Value {
    s.ask(json!({"op": "phone_stage", "device": p.id, "operate": operate}))
}

/// つなぐ。切り替えを断られたら、その番号
fn dial(site: &Site, token: &str, more: &[(&'static str, &str)]) -> Result<WebSocket<TcpStream>, u16> {
    dial_on(TcpStream::connect(&site.at).unwrap(), site, token, more)
}

fn dial_on(
    stream: TcpStream,
    site: &Site,
    token: &str,
    more: &[(&'static str, &str)],
) -> Result<WebSocket<TcpStream>, u16> {
    stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut req = format!("ws://{}/api/operate", site.at).into_client_request().unwrap();
    req.headers_mut().insert("x-garenne", "1".parse().unwrap());
    req.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
    more.iter().for_each(|(k, v)| drop(req.headers_mut().insert(*k, v.parse().unwrap())));
    match tokio_tungstenite::tungstenite::client(req, stream) {
        Ok((ws, _)) => Ok(ws),
        Err(HandshakeError::Failure(Error::Http(r))) => Err(r.status().as_u16()),
        Err(e) => panic!("{e}"),
    }
}

/// 次に届いた1通。切れたなら、わけ
fn next(ws: &mut WebSocket<TcpStream>) -> Result<Value, String> {
    loop {
        match ws.read() {
            Ok(Message::Text(t)) => return Ok(serde_json::from_str(&t).unwrap()),
            Ok(Message::Close(f)) => return Err(f.map(|f| f.reason.to_string()).unwrap_or_default()),
            Ok(_) => {}
            Err(e) => return Err(format!("切れた: {e}")),
        }
    }
}

fn nonce(ws: &mut WebSocket<TcpStream>) -> String {
    let m = next(ws).unwrap();
    assert_eq!(m["t"], "prove", "{m}");
    m["nonce"].as_str().unwrap().to_string()
}

fn sign(p: &Iphone, site: &Site, nonce: &str) -> String {
    let said = format!("garenne-operate-v1\n{}\n{}\n{nonce}", site.at, p.id);
    let s: Signature = p.key.sign(said.as_bytes());
    Base64::encode_string(&s.to_bytes())
}

fn prove(ws: &mut WebSocket<TcpStream>, signature: &str) -> Result<Value, String> {
    ws.send(Message::text(json!({"t": "proof", "signature": signature}).to_string())).unwrap();
    next(ws)
}

fn begin(p: &Iphone, site: &Site) -> WebSocket<TcpStream> {
    begin_on(TcpStream::connect(&site.at).unwrap(), p, site)
}

fn begin_on(stream: TcpStream, p: &Iphone, site: &Site) -> WebSocket<TcpStream> {
    let mut ws = dial_on(stream, site, &p.token, &[]).unwrap();
    let n = nonce(&mut ws);
    assert_eq!(prove(&mut ws, &sign(p, site, &n)).unwrap()["t"], "ready");
    ws
}

/// 受け取る側の OS に溜め込ませないつなぎ(読むのを遅くすると、遅い回線と同じ様子になる)
fn narrow(site: &Site) -> TcpStream {
    let rt = tokio::runtime::Builder::new_current_thread().enable_io().build().unwrap();
    let stream = rt.block_on(async {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.set_recv_buffer_size(16 << 10).unwrap();
        socket.connect(site.at.parse().unwrap()).await.unwrap().into_std().unwrap()
    });
    stream.set_nonblocking(false).unwrap();
    stream
}

/// 記録の行(時刻を除く)。`n` 行になるまで待つ
fn record(l: &Launcher, n: usize) -> Vec<Value> {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let text = std::fs::read_to_string(l.core.data().join("operate.jsonl")).unwrap_or_default();
        let all: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        if all.len() >= n {
            return all;
        }
        assert!(Instant::now() < end, "{all:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn only_an_allowed_device_begins_and_it_ends_at_once_when_lowered() {
    let (l, _t) = launch();
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let p = pair(&site, &mut s);
    let seen = done(s.ask(json!({"op": "phone"})))["phone"]["devices"][0].clone();
    assert_eq!((&seen["operate"], &seen["can_operate"]), (&json!(false), &json!(true)));

    // 人が許すまでは、登録した端末でも断る。登録を外さないよう、401 にはしない
    assert_eq!(dial(&site, &p.token, &[]).unwrap_err(), 403);
    let r = done(stage(&mut s, &p, true));
    assert_eq!(r["phone"]["devices"][0]["operate"], true);
    // トークンの無いもの・ほかのサイトのページからのもの・ふつうの頼みは、鍵の確かめにも進めない
    assert_eq!(dial(&site, "x", &[]).unwrap_err(), 401);
    assert_eq!(dial(&site, &p.token, &[("origin", "http://evil.example")]).unwrap_err(), 403);
    assert_eq!(site.get("/api/operate", &p.token).status, 400);
    assert_eq!(site.post("/api/operate", &p.token, json!({})).status, 404);

    // 下げると、その場で切れ、次は始められない
    let mut ws = begin(&p, &site);
    done(stage(&mut s, &p, false));
    let asked = Instant::now();
    assert_eq!(next(&mut ws).unwrap_err(), "取り消された");
    assert!(asked.elapsed() < Duration::from_secs(3));
    assert_eq!(dial(&site, &p.token, &[]).unwrap_err(), 403);
    // ほかの頼みは、これまでどおり
    assert_eq!(site.get("/api/state", &p.token).status, 200);

    // 登録を取り消しても、口を切っても、その場で切れる
    done(stage(&mut s, &p, true));
    let mut ws = begin(&p, &site);
    done(s.ask(json!({"op": "phone_switch", "on": false})));
    assert!(next(&mut ws).is_err());
    let site = on(&mut s);
    let mut ws = begin(&p, &site);
    done(s.ask(json!({"op": "phone_remove", "device": p.id})));
    assert_eq!(next(&mut ws).unwrap_err(), "取り消された");
    assert_eq!(dial(&site, &p.token, &[]).unwrap_err(), 401);
    assert_eq!(stage(&mut s, &p, true)["ok"], false);

    let all = record(&l, 10);
    let kinds: Vec<_> = all.iter().map(|e| e["t"].as_str().unwrap()).collect();
    assert_eq!(kinds.iter().filter(|k| **k == "began").count(), 3, "{kinds:?}");
    assert_eq!(kinds.iter().filter(|k| **k == "ended").count(), 3, "{kinds:?}");
    assert!(all.iter().all(|e| e["device"] == p.id.as_str()));
    // トークンと乱数と署名は、記録に残さない
    let log = std::fs::read_to_string(l.core.dir.join("log")).unwrap();
    assert!(!log.contains(&p.token) && !log.contains("signature"), "{log}");
}

#[test]
fn a_signature_works_once_on_its_own_connection() {
    let (l, _t) = launch();
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let p = pair(&site, &mut s);
    done(stage(&mut s, &p, true));

    // 開いている別のつなぎの乱数への署名は、使えない
    let (mut a, mut b) = (dial(&site, &p.token, &[]).unwrap(), dial(&site, &p.token, &[]).unwrap());
    let (na, nb) = (nonce(&mut a), nonce(&mut b));
    assert_ne!(na, nb);
    let sa = sign(&p, &site, &na);
    assert_eq!(prove(&mut b, &sa).unwrap_err(), "署名が合わない");
    assert_eq!(prove(&mut a, &sa).unwrap()["t"], "ready");
    // 通った署名を、もう一度使えない。間違えたら、同じつなぎではやり直せない
    let mut c = dial(&site, &p.token, &[]).unwrap();
    let nc = nonce(&mut c);
    assert_eq!(prove(&mut c, &sa).unwrap_err(), "署名が合わない");
    assert!(
        c.send(Message::text(json!({"t": "proof", "signature": sign(&p, &site, &nc)}).to_string())).is_err()
            || next(&mut c).is_err()
    );
    // 別の鍵では通らない。確かめの前に、ほかのことを頼めない
    let thief = Iphone { key: SigningKey::from_slice(&[8; 32]).unwrap(), token: p.token.clone(), id: p.id.clone() };
    let mut d = dial(&site, &p.token, &[]).unwrap();
    let nd = nonce(&mut d);
    assert_eq!(prove(&mut d, &sign(&thief, &site, &nd)).unwrap_err(), "署名が合わない");
    let mut e = dial(&site, &p.token, &[]).unwrap();
    nonce(&mut e);
    e.send(Message::text(r#"{"t":"input","data":"ls"}"#)).unwrap();
    assert_eq!(next(&mut e).unwrap_err(), "確かめの形が違う");
    // 確かめは1度きり。知らない頼みは断るだけで、つなぎは続く
    for m in [json!({"t": "proof", "signature": sa}), json!({"t": "later"})] {
        a.send(Message::text(m.to_string())).unwrap();
        assert_eq!(next(&mut a).unwrap()["t"], "refused");
    }
}

#[test]
fn a_challenge_and_an_untouched_session_run_out() {
    let (l, _t) = launch_with(|_, cmd| {
        cmd.env("GARENNE_OPERATE_PROVE_MS", "600").env("GARENNE_OPERATE_IDLE_MS", "700");
    });
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let p = pair(&site, &mut s);
    done(stage(&mut s, &p, true));
    // 何も返さなければ切れ、切れたあとの正しい署名も効かない
    let mut ws = dial(&site, &p.token, &[]).unwrap();
    let n = nonce(&mut ws);
    assert_eq!(next(&mut ws).unwrap_err(), "確かめの期限が切れた");
    let _ = ws.send(Message::text(json!({"t": "proof", "signature": sign(&p, &site, &n)}).to_string()));
    assert!(next(&mut ws).is_err());
    // 触らなければ終わる。つながっているかを見るだけのもの(ping)では延びない
    let mut ws = begin(&p, &site);
    let from = Instant::now();
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let why = loop {
        let _ = ws.send(Message::Ping(Vec::new().into()));
        match ws.read() {
            Ok(Message::Close(f)) => break f.unwrap().reason.to_string(),
            Ok(_) => {}
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => panic!("{e}"),
        }
        assert!(from.elapsed() < Duration::from_secs(10), "延びてしまう");
    };
    assert_eq!(why, "触らないまま時間がたった");
    assert!(record(&l, 4).iter().any(|e| e["t"] == "refused"));
}

#[test]
fn a_key_is_taken_only_when_pairing() {
    let (l, _t) = launch();
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    // 形の違う鍵は断る(番号は使われない)
    let c = code(&mut s);
    assert_eq!(site.post("/api/pair", "", json!({"code": c, "key": "x"})).status, 400);
    // 鍵の無い登録は、これまでどおりできるが、操作は許せない
    let r = site.post("/api/pair", "", json!({"code": c}));
    assert_eq!(r.status, 200, "{}", r.head);
    let id = r.json()["id"].as_str().unwrap().to_string();
    let no = s.ask(json!({"op": "phone_stage", "device": id, "operate": true}));
    assert_eq!(no["ok"], false);
    assert!(no["error"].as_str().unwrap().contains("鍵を受け取っていない"), "{no}");
    // 同じ番号でも、登録したトークンでも、あとから鍵は足せない
    let key = public(&SigningKey::from_slice(&[7; 32]).unwrap());
    let token = r.json()["token"].as_str().unwrap().to_string();
    assert_eq!(site.post("/api/pair", &token, json!({"code": c, "key": key})).status, 403);
    let seen = done(s.ask(json!({"op": "phone"})))["phone"]["devices"].clone();
    assert_eq!((seen.as_array().unwrap().len(), &seen[0]["can_operate"]), (1, &json!(false)));
    // 許す・下げるは、スマホの口に無い
    let head = [("x-garenne", "1"), ("authorization", &format!("Bearer {token}"))];
    let body = json!({"device": id, "operate": true}).to_string();
    for path in ["/api/stage", "/api/phone_stage", "/api/operate"] {
        assert_eq!(http(&site.at, "POST", path, &head, &body).status, 404);
    }
}

/// 本体を入れ替えると操作は終わり、終わったことが残る。始めたことを書けないなら、始めない
#[test]
fn a_session_is_on_the_record_from_start_to_end() {
    let (l, _t) = launch();
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let p = pair(&site, &mut s);
    done(stage(&mut s, &p, true));
    let file = l.core.data().join("operate.jsonl");
    let mode = |m| std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(m)).unwrap();
    mode(0o400);
    let mut ws = dial(&site, &p.token, &[]).unwrap();
    let n = nonce(&mut ws);
    assert_eq!(prove(&mut ws, &sign(&p, &site, &n)).unwrap_err(), "本体の中で失敗した");
    // 書けなくても、下げるのは効く。書けるようになったら、残る
    assert_eq!(stage(&mut s, &p, false)["ok"], false);
    assert_eq!(dial(&site, &p.token, &[]).unwrap_err(), 403);
    mode(0o600);
    done(stage(&mut s, &p, true));
    let kinds = |l: &Launcher| record(l, 0).iter().map(|e| e["t"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(kinds(&l), ["raised", "lowered", "raised"]);

    let mut ws = begin(&p, &site);
    let pid = l.core.child.id().to_string();
    assert!(std::process::Command::new("kill").args(["-TERM", &pid]).status().unwrap().success());
    assert_eq!(next(&mut ws).unwrap_err(), "本体を入れ替えた");
    let all = record(&l, 5);
    assert_eq!((&all[3]["t"], &all[4]["t"]), (&json!("began"), &json!("ended")));
    assert_eq!(all[4]["why"], "本体を入れ替えた");
}

fn tell(ws: &mut WebSocket<TcpStream>, m: Value) {
    ws.send(Message::text(m.to_string())).unwrap();
}

/// ターミナルの出力に `want` が出るまで読む
fn until_shown(ws: &mut WebSocket<TcpStream>, want: &str) -> String {
    let (mut all, end) = (Vec::new(), Instant::now() + Duration::from_secs(30));
    while !String::from_utf8_lossy(&all).contains(want) {
        assert!(Instant::now() < end, "{want} が出ない: {:?}", String::from_utf8_lossy(&all));
        match ws.read().unwrap() {
            Message::Binary(b) => all.extend_from_slice(&b),
            m => assert!(!m.is_close(), "{m:?}"),
        }
    }
    String::from_utf8_lossy(&all).into_owned()
}

/// `t` の答えが来るまで読む(あいだの出力は捨てる)
fn answer(ws: &mut WebSocket<TcpStream>, t: &str) -> Value {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        match ws.read().unwrap() {
            Message::Text(m) => {
                let m: Value = serde_json::from_str(&m).unwrap();
                if m["t"] == t {
                    return m;
                }
            }
            m => assert!(!m.is_close(), "{m:?}"),
        }
        assert!(Instant::now() < end, "{t} が来ない");
    }
}

#[test]
fn a_terminal_is_seen_and_typed_into() {
    let (l, _t) = launch();
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let p = pair(&site, &mut s);
    done(stage(&mut s, &p, true));
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let mut ws = begin(&p, &site);
    // 開く前に打っても、どこにも届かない
    ws.send(Message::binary(b"nowhere\r".to_vec())).unwrap();
    tell(&mut ws, json!({"t": "list"}));
    let all = answer(&mut ws, "sessions");
    let one = all["sessions"].as_array().unwrap().iter().find(|s| s["id"] == desk.as_str()).unwrap();
    assert!(one["name"].as_str().unwrap().contains("窓口"), "{all}");
    // 仕事に属さないものは、場所で見分ける
    let dir = l.core.dir.join("betsu");
    std::fs::create_dir(&dir).unwrap();
    let loose = ok(&l.cli(&["start", "claude", "--role", "none", "--cwd", dir.to_str().unwrap()])).trim().to_string();
    tell(&mut ws, json!({"t": "list"}));
    let all = answer(&mut ws, "sessions");
    let one = all["sessions"].as_array().unwrap().iter().find(|s| s["id"] == loose.as_str()).unwrap();
    assert_eq!(one["name"], "betsu の claude", "{all}");
    for bad in
        [json!({"session": "claude-none", "cols": 40, "rows": 20}), json!({"session": desk, "cols": 0, "rows": 20})]
    {
        let mut m = bad;
        m["t"] = "open".into();
        tell(&mut ws, m);
        answer(&mut ws, "refused");
    }

    tell(&mut ws, json!({"t": "open", "session": desk, "cols": 40, "rows": 20}));
    let o = answer(&mut ws, "opened");
    assert_eq!((&o["session"], &o["cols"], &o["rows"]), (&json!(desk), &json!(40), &json!(20)));
    ws.send(Message::binary("ひみつの文".as_bytes().to_vec())).unwrap();
    until_shown(&mut ws, "ひみつの文");
    // Mac の画面に、どの端末がどれを開いているかが出る
    let seen = |s: &mut Screen, ok: &dyn Fn(&Value) -> bool| {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let snap = s.snaps.pop_front().unwrap_or_else(|| s.line());
            if snap["t"] == "snapshot" && ok(&snap["operating"]) {
                return;
            }
            assert!(Instant::now() < end, "{}", snap["operating"]);
        }
    };
    seen(&mut s, &|o| o[0]["device"] == p.id.as_str() && o[0]["session"] == desk.as_str() && o[0]["who"] == "窓口");

    // Mac の画面が大きさを決めたら知らせ、触ると、この端末の大きさに戻る
    let view = |c: u16, r: u16| {
        let rec = l.sessions().into_iter().find(|s| s["id"] == desk.as_str()).unwrap();
        let op =
            garenne_pty::proto::Op::Attach { id: rec["pty"].as_str().unwrap().into(), cols: c, rows: r, follow: false };
        let mut u = std::os::unix::net::UnixStream::connect(rec["pty_sock"].as_str().unwrap()).unwrap();
        let req = serde_json::to_string(&garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op }).unwrap();
        std::io::Write::write_all(&mut u, format!("{req}\n").as_bytes()).unwrap();
        u
    };
    let mac = view(120, 50);
    let m = answer(&mut ws, "size");
    assert_eq!((&m["cols"], &m["rows"], &m["mine"]), (&json!(120), &json!(50), &json!(false)));
    tell(&mut ws, json!({"t": "touch"}));
    let m = answer(&mut ws, "size");
    assert_eq!((&m["cols"], &m["rows"], &m["mine"]), (&json!(40), &json!(20), &json!(true)));
    drop(mac);

    // 別のものを開けなくても、前のものは閉じ、続けて打ったものは、どこにも届かない
    tell(&mut ws, json!({"t": "open", "session": "claude-none", "cols": 40, "rows": 20}));
    ws.send(Message::binary("宛て先の無い文".as_bytes().to_vec())).unwrap();
    answer(&mut ws, "closed");
    answer(&mut ws, "refused");
    tell(&mut ws, json!({"t": "open", "session": desk, "cols": 40, "rows": 20}));
    answer(&mut ws, "opened");
    // 閉じる直前に打ったものも、届く
    ws.send(Message::binary("閉じる前".as_bytes().to_vec())).unwrap();
    // 閉じても、中のものは動き続け、つなぎも続く
    tell(&mut ws, json!({"t": "close"}));
    answer(&mut ws, "closed");
    seen(&mut s, &|o| o[0]["device"] == p.id.as_str() && o[0]["session"].is_null());
    tell(&mut ws, json!({"t": "open", "session": desk, "cols": 40, "rows": 20}));
    answer(&mut ws, "opened");
    let shown = until_shown(&mut ws, "閉じる前");
    assert!(!shown.contains("宛て先の無い文"), "{shown}");
    // 打ったものを受け取ってもらえなくなっても、断られるだけで、すぐ閉じられる(持ち手を止めて、詰まらせる)
    let holder = std::fs::read_to_string(l.core.dir.join("pty.pid")).unwrap();
    let signal =
        |s: &str| assert!(std::process::Command::new("kill").args([s, holder.trim()]).status().unwrap().success());
    signal("-STOP");
    for _ in 0..150 {
        ws.send(Message::binary(vec![b'x'; 16 << 10])).unwrap();
    }
    // 一度溢れたら、空いても、続きだけを渡さない(真ん中の抜けた文を送らないように)
    answer(&mut ws, "refused");
    signal("-CONT");
    std::thread::sleep(Duration::from_secs(1));
    ws.send(Message::binary("続きだけ".as_bytes().to_vec())).unwrap();
    loop {
        if answer(&mut ws, "refused")["error"].as_str().unwrap().contains("開き直す") {
            break;
        }
    }
    signal("-STOP");
    let from = Instant::now();
    tell(&mut ws, json!({"t": "close"}));
    answer(&mut ws, "closed");
    assert!(from.elapsed() < Duration::from_secs(5));
    signal("-CONT");
    // 開き直すと、また打てる(溢れたターミナルは行が埋まっていて、打っても出ないので、別のセッションで見る)
    let other = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    tell(&mut ws, json!({"t": "open", "session": other, "cols": 40, "rows": 20}));
    answer(&mut ws, "opened");
    ws.send(Message::binary("開き直した".as_bytes().to_vec())).unwrap();
    until_shown(&mut ws, "開き直した");
    // セッションが終わったら、そう知らせる
    ok(&l.cli(&["stop", &other]));
    answer(&mut ws, "closed");
    done(stage(&mut s, &p, false));
    assert_eq!(next(&mut ws).unwrap_err(), "取り消された");
    seen(&mut s, &|o| o.is_null());

    // どれを開いたかは残り、打ったものと画面の中身は、どこにも残らない
    let all = record(&l, 8);
    let opened: Vec<_> = all.iter().filter(|e| e["t"] == "opened").map(|e| e["session"].as_str().unwrap()).collect();
    assert_eq!(opened, [&desk, &desk, &desk, &other]);
    let log = std::fs::read_to_string(l.core.dir.join("log")).unwrap();
    assert!(!log.contains("ひみつの文") && !format!("{all:?}").contains("ひみつの文"));
}

#[test]
fn only_touching_keeps_it_open() {
    let (l, _t) = launch_with(|_, cmd| {
        cmd.env("GARENNE_OPERATE_IDLE_MS", "1500");
    });
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let p = pair(&site, &mut s);
    done(stage(&mut s, &p, true));
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let mut ws = begin(&p, &site);
    tell(&mut ws, json!({"t": "open", "session": desk, "cols": 40, "rows": 20}));
    answer(&mut ws, "opened");
    // 触っているあいだは続く
    let from = Instant::now();
    while from.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(300));
        tell(&mut ws, json!({"t": "touch"}));
    }
    // 端末が自分で返す応答(バイナリだけ)や、大きさの変更、開き直しでは延びない
    let from = Instant::now();
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(50))).unwrap();
    let why = loop {
        let _ = ws.send(Message::binary(b"\x1b[1;1R".to_vec()));
        let _ = ws.send(Message::text(json!({"t": "resize", "cols": 41, "rows": 20}).to_string()));
        let _ =
            ws.send(Message::text(json!({"t": "open", "session": "claude-none", "cols": 40, "rows": 20}).to_string()));
        match ws.read() {
            Ok(Message::Close(f)) => break f.unwrap().reason.to_string(),
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Ok(_) => {}
            Err(e) => panic!("{e}"),
        }
        assert!(from.elapsed() < Duration::from_secs(15), "延びてしまう");
    };
    assert_eq!(why, "触らないまま時間がたった");
}

/// 圏外になったスマホは、15 分を待たずに離す(大きさを Mac に返し、操作中とも出し続けない)
#[test]
fn a_silent_phone_is_let_go() {
    let (l, _t) = launch_with(|_, cmd| {
        cmd.env("GARENNE_OPERATE_LOST_MS", "900");
    });
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let p = pair(&site, &mut s);
    done(stage(&mut s, &p, true));
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    let rec = l.sessions().into_iter().find(|s| s["id"] == desk.as_str()).unwrap();
    let op =
        garenne_pty::proto::Op::Attach { id: rec["pty"].as_str().unwrap().into(), cols: 80, rows: 24, follow: false };
    let mut mac = std::os::unix::net::UnixStream::connect(rec["pty_sock"].as_str().unwrap()).unwrap();
    let req = serde_json::to_string(&garenne_pty::proto::Request { v: garenne_pty::proto::VERSION, op }).unwrap();
    std::io::Write::write_all(&mut mac, format!("{req}\n").as_bytes()).unwrap();
    let mut out = mac.try_clone().unwrap();
    std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
    // 返事(pong)をしているあいだは続く
    let mut ws = begin(&p, &site);
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(100))).unwrap();
    let from = Instant::now();
    while from.elapsed() < Duration::from_secs(3) {
        match ws.read() {
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            m => assert!(!m.unwrap().is_close()),
        }
    }
    // 読むのをやめると、小さい出力が流れ続けていても、離される
    tell(&mut ws, json!({"t": "open", "session": desk, "cols": 40, "rows": 20}));
    let from = Instant::now();
    while !record(&l, 0).iter().any(|e| e["t"] == "ended") {
        assert!(from.elapsed() < Duration::from_secs(10), "離さない");
        let key = garenne_pty::proto::encode_frame(garenne_pty::proto::FRAME_INPUT, b"x");
        std::io::Write::write_all(&mut mac, &key).unwrap();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(record(&l, 4)[3]["why"], "端末が切った");
}

/// 遅い回線で長い履歴を受け取っているあいだは、返事が遅れても離されない
#[test]
fn a_slow_phone_is_not_taken_for_gone() {
    let (l, _t) = launch_with(|_, cmd| {
        // 履歴を流し終えるより短く、受け取る側の OS に残る分(百数十 KB)を下の速さで読み終えるより長く
        cmd.env("GARENNE_OPERATE_LOST_MS", "4000");
    });
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let p = pair(&site, &mut s);
    done(stage(&mut s, &p, true));
    // 長い履歴を出すエージェント
    let agent = l.core.dir.join("bin/claude");
    let text = std::fs::read_to_string(&agent).unwrap().replace("exec sleep 600", "seq 1 120000; exec cat");
    std::fs::write(&agent, text).unwrap();
    let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
    std::thread::sleep(Duration::from_secs(2));
    let mut ws = begin_on(narrow(&site), &p, &site);
    tell(&mut ws, json!({"t": "open", "session": desk, "cols": 40, "rows": 20}));
    let (from, mut got) = (Instant::now(), Vec::new());
    while !String::from_utf8_lossy(&got[got.len().saturating_sub(40_000)..]).contains("120000") {
        match ws.read() {
            Ok(Message::Binary(b)) => {
                got.extend_from_slice(&b);
                std::thread::sleep(Duration::from_millis(b.len() as u64 / 100));
            }
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            m => assert!(!m.unwrap().is_close()),
        }
        assert!(from.elapsed() < Duration::from_secs(40), "{}", got.len());
    }
    assert!(from.elapsed() > Duration::from_secs(5));
}

/// シェルのペインのエージェントは開けない(終わったあと、打った文がシェルで動いてしまう)
#[test]
fn an_agent_in_a_shell_pane_is_not_opened() {
    use garenne_pty::proto as pty;
    let (l, _t) = launch();
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let p = pair(&site, &mut s);
    done(stage(&mut s, &p, true));
    // 持ち手は、はじめのセッションを立てたときに立つ
    ok(&l.cli(&["start", "claude", "--role", "none"]));
    // 届いた行を書き留めるシェルと、その中のエージェントのラッパーの振り
    let (sock, got) = (l.core.dir.join("pty.sock"), l.core.dir.join("typed"));
    let script = format!("while read -r x; do echo \"$x\" >> '{}'; done", got.display());
    let cmd = vec!["sh".into(), "-c".into(), script];
    let op = pty::Op::Spawn { cmd, cwd: None, env: None, cols: 80, rows: 24, status_token: None };
    let shell = raw(&sock, &pty::Request { v: pty::VERSION, op });
    let mut wrapper = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    let op = garenne::proto::Op::Adopt {
        agent: garenne::session::Agent::Claude,
        pty: shell["id"].as_str().unwrap().into(),
        pty_sock: sock.to_string_lossy().into(),
        cwd: l.core.dir.to_string_lossy().into(),
        codex_home: None,
        token: format!("{:032x}", 7),
        wrapper_pid: Some(wrapper.id()),
        resume: None,
        relaunch: false,
    };
    let req = garenne::proto::Request { v: garenne::proto::VERSION, from: None, data: None, from_dir: None, op };
    let v = raw(&l.core.sock(), &req);
    assert_eq!(v["ok"], true, "{v}");
    let id = l.sessions().into_iter().find(|s| s["pty"] == shell["id"]).unwrap()["id"].as_str().unwrap().to_string();

    let mut ws = begin(&p, &site);
    tell(&mut ws, json!({"t": "list"}));
    let all = answer(&mut ws, "sessions");
    assert!(all["sessions"].as_array().unwrap().iter().all(|s| s["id"] != id.as_str()), "{all}");
    tell(&mut ws, json!({"t": "open", "session": id, "cols": 40, "rows": 20}));
    assert!(answer(&mut ws, "refused")["error"].as_str().unwrap().contains("シェルのペイン"));
    ws.send(Message::binary(b"rm -rf x\r".to_vec())).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!got.exists());
    wrapper.kill().unwrap();
    wrapper.wait().unwrap();
}

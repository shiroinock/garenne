//! スマホの口:人が入れたときだけ開き、自分の登録した端末からだけ、人の答えを受ける

use crate::harness::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::os::unix::net::UnixListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// tailscaled の振り。試験の相手はどれも 127.0.0.1 なので、つないできたのが誰かは `peer` で決める
pub struct Tailnet {
    peer: Arc<Mutex<Value>>,
}

fn node(id: &str, user: u64) -> Value {
    json!({"Node": {"StableID": id, "ComputedName": id, "User": user, "Name": format!("{id}.my.ts.net.")}, "UserProfile": {"ID": user}})
}

impl Tailnet {
    fn start(l: &Launcher) -> Self {
        let peer = Arc::new(Mutex::new(node("iphone", 7)));
        let sock = UnixListener::bind(l.core.dir.join("tailscaled.sock")).unwrap();
        let p = peer.clone();
        std::thread::spawn(move || {
            for s in sock.incoming() {
                let mut s = s.unwrap();
                let mut head = BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok);
                let first = head.next().unwrap_or_default();
                head.take_while(|l| !l.is_empty()).for_each(drop);
                let mac = node("mac", 7);
                let got = if first.contains("/status") {
                    json!({"BackendState": "Running", "Self": {"ID": "mac", "TailscaleIPs": ["127.0.0.1"]}})
                } else if first.contains("addr=127.0.0.1:1 ") {
                    mac
                } else {
                    p.lock().unwrap().clone()
                };
                // null なら、tailnet に無い相手
                let (status, body) =
                    if got.is_null() { ("404 Not Found", "no match".into()) } else { ("200 OK", got.to_string()) };
                let _ =
                    write!(s, "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            }
        });
        Tailnet { peer }
    }
    pub fn is(&self, who: Value) {
        *self.peer.lock().unwrap() = who;
    }
}

pub struct Got {
    pub status: u16,
    pub head: String,
    body: Vec<u8>,
}

impl Got {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&self.body)))
    }
}

/// 1つのつなぎで1つ頼む。`head` は足すヘッダー。Host が無ければ、正しいものを付ける
pub fn http(at: &str, method: &str, path: &str, head: &[(&str, &str)], body: &str) -> Got {
    let mut s = TcpStream::connect(at).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nconnection: close\r\ncontent-length: {}\r\n", body.len());
    if !head.iter().any(|(k, _)| *k == "host") {
        req += &format!("host: {at}\r\n");
    }
    head.iter().for_each(|(k, v)| req += &format!("{k}: {v}\r\n"));
    write!(s, "{req}\r\n{body}").unwrap();
    let mut all = Vec::new();
    s.read_to_end(&mut all).unwrap();
    let end = all.windows(4).position(|w| w == b"\r\n\r\n").expect("答えの頭が無い");
    let head = String::from_utf8(all[..end].to_vec()).unwrap();
    let status = head.split(' ').nth(1).unwrap().parse().unwrap();
    Got { status, head: head.to_lowercase(), body: all[end + 4..].to_vec() }
}

pub struct Site {
    pub at: String,
}

impl Site {
    fn of(view: &Value) -> Self {
        let url = view["phone"]["url"].as_str().unwrap_or_else(|| panic!("待ち受けていない: {view}"));
        Site { at: url.trim_start_matches("http://").trim_end_matches('/').to_string() }
    }
    pub fn get(&self, path: &str, token: &str) -> Got {
        http(&self.at, "GET", path, &[("x-garenne", "1"), ("authorization", &format!("Bearer {token}"))], "")
    }
    pub fn post(&self, path: &str, token: &str, body: Value) -> Got {
        let head = [("x-garenne", "1"), ("authorization", &format!("Bearer {token}"))];
        http(&self.at, "POST", path, &head, &body.to_string())
    }
    /// 登録して、トークンを返す
    fn pair(&self, s: &mut Screen) -> String {
        let r = self.post("/api/pair", "", json!({"code": code(s)}));
        assert_eq!(r.status, 200, "{}", r.head);
        r.json()["token"].as_str().unwrap().to_string()
    }
}

pub fn code(s: &mut Screen) -> String {
    let r = done(s.ask(json!({"op": "phone_pair"})));
    r["phone"]["pairing"]["code"].as_str().unwrap().to_string()
}

pub fn done(r: Value) -> Value {
    assert_eq!(r["ok"], true, "{r}");
    r
}

pub fn launch() -> (Launcher, Tailnet) {
    launch_with(|_, _| {})
}

pub fn launch_with(more: impl FnOnce(&std::path::Path, &mut std::process::Command)) -> (Launcher, Tailnet) {
    // 振りのソケットの場所は、置き場が決まってから分かるので、本体を立て直して渡す
    let mut l = Launcher::new();
    let t = Tailnet::start(&l);
    l.crash();
    let mut cmd = garenne();
    cmd.env("GARENNE_FAKE_TAILSCALED", l.core.dir.join("tailscaled.sock"))
        .env("GARENNE_PHONE_PORT", "0")
        .env("GARENNE_USAGE_POLL_MS", "0")
        .env("GARENNE_LOAD_POLL_MS", "0")
        .env("GARENNE_NAMES_POLL_MS", "0")
        .env("GARENNE_CLOUD_POLL_MS", "0")
        .env("GARENNE_ROOM_POLL_MS", "0");
    more(&l.core.dir, &mut cmd);
    l.core.child = Launcher::serve(cmd, &l.core.dir);
    wait_sock(&l.core.sock());
    (l, t)
}

pub fn on(s: &mut Screen) -> Site {
    Site::of(&done(s.ask(json!({"op": "phone_switch", "on": true}))))
}

#[test]
fn only_the_human_opens_the_door_on_the_mac() {
    let (l, t) = launch();
    let mut s = Screen::subscribed(&l.core.dir);
    let first = done(s.ask(json!({"op": "phone"})));
    assert_eq!(first["phone"], json!({"on": false, "devices": []}), "既定は切");
    assert_eq!(s.ask(json!({"op": "phone_pair"}))["ok"], false);
    // エージェントの使う CLI とその口には、入れる・登録する頼みが無い
    for op in ["phone", "phone_switch", "phone_pair", "phone_unpair", "phone_remove"] {
        let r = raw(&l.core.sock(), &json!({"v": garenne::proto::VERSION, "op": op, "on": true, "device": "x"}));
        assert!(r["ok"] == false && r["error"].as_str().unwrap().contains("読めない"), "{r}");
    }
    assert!(!l.cli(&["phone"]).status.success());

    // この Mac からは、正しい番号を持っていても、身元のヘッダーを付けても、開けず、登録もできない
    let site = on(&mut s);
    let hidden = code(&mut s);
    done(s.ask(json!({"op": "phone_unpair"})));
    assert_eq!(site.post("/api/pair", "", json!({"code": hidden})).status, 403, "しまった番号");
    let c = code(&mut s);
    t.is(node("mac", 7));
    let head = [("x-garenne", "1"), ("tailscale-user-login", "me@example.com")];
    let r = http(&site.at, "POST", "/api/pair", &head, &json!({"code": c}).to_string());
    assert!(r.status == 403 && String::from_utf8_lossy(&r.body).contains("この Mac からは"), "{}", r.head);
    assert_eq!(site.get("/api/state", "").status, 403);
    // 断った相手には、頼まれなくてもつなぎを閉じる(場所をふさがせない)
    let mut kept = TcpStream::connect(&site.at).unwrap();
    kept.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(kept, "GET / HTTP/1.1\r\nhost: {}\r\n\r\n", site.at).unwrap();
    kept.read_to_end(&mut Vec::new()).unwrap();
    // 黙ってつなぐだけの相手が並んでも、自分のスマホは開ける
    let silent: Vec<_> = (0..40).map(|_| TcpStream::connect(&site.at).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(500));
    t.is(node("iphone", 7));
    assert_eq!(site.get("/api/state", "").status, 401);
    drop(silent);
    std::thread::sleep(Duration::from_millis(500));
    // ほかの人の端末・共有された端末・タグの端末・tailnet の外も
    let mut shared = node("iphone", 7);
    shared["Node"]["Sharer"] = 9.into();
    let mut tagged = node("server", 7);
    tagged["Node"]["Tags"] = json!(["tag:x"]);
    for who in [node("iphone", 8), shared, tagged, Value::Null] {
        t.is(who.clone());
        let r = site.post("/api/pair", "", json!({"code": c}));
        assert_eq!(r.status, 403, "{who}");
    }
    // 断られても、番号は減らない(自分のスマホからは、まだ使える)
    t.is(node("iphone", 7));
    assert_eq!(site.post("/api/pair", "", json!({"code": c})).status, 200);
    assert_eq!(site.post("/api/pair", "", json!({"code": c})).status, 403, "1回きり");
}

#[test]
fn a_registered_phone_answers_as_the_human() {
    let (l, t) = launch();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let me = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let png = dir.join("画面 1.png");
    std::fs::write(&png, b"\x89PNG\r\n\x1a\nxxxx").unwrap();
    std::fs::write(dir.join("fake.png"), "秘密").unwrap();
    let back = format!("サンプル:{}\n{}", png.display(), dir.join("fake.png").display());
    let ask = [
        "ask",
        "色はどちらにするか",
        "--option",
        "赤",
        "赤になる",
        "--option",
        "青",
        "青になる",
        "--background",
        &back,
    ];
    let id = ok(&l.cli_as(Some(&me), &ask)).trim().to_string();

    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let r = site.get("/api/state", "");
    assert!(r.status == 401 && r.head.contains("content-security-policy: default-src 'none'"), "{}", r.head);
    let token = site.pair(&mut s);
    // ブラウザで開く画面は無い
    for p in ["/", "/app.js", "/manifest.webmanifest"] {
        assert_eq!(site.get(p, &token).status, 404, "{p}");
    }

    // 一覧には、セッションの ID を出さない
    let r = site.get("/api/state", &token).json();
    let a = &r["state"]["asks"][0];
    assert_eq!(
        (&a["id"], &a["mine"], &a["source"]),
        (&id.as_str().into(), &true.into(), &"ほかのセッション から".into())
    );
    assert!(!r.to_string().contains(&me), "{r}");
    let same = site.get(&format!("/api/state?since={}", r["stamp"].as_str().unwrap()), &token);
    assert_eq!((same.status, same.body.len()), (204, 0));
    // 画像は、質問に書かれた、中身も画像のものだけ
    let image = |n: usize| format!("/api/image/{}", a["images"][n]["key"].as_str().unwrap());
    let r = site.get(&image(0), &token);
    assert!(r.status == 200 && r.head.contains("content-type: image/png") && r.body.ends_with(b"xxxx"));
    for p in [image(1).as_str(), "/api/image/00", "/api/image/../../etc/passwd"] {
        assert_eq!(site.get(p, &token).status, 404, "{p}");
    }

    // ブラウザのページ(ほかのサイトも、この口の名前を名乗るものも)・別の名前・ほかの端末からは、トークンを持っていても通さない
    let body = json!({"ask": id, "choice": "2", "note": "濃いめで"});
    let bearer = format!("Bearer {token}");
    let (c, m) = (("authorization", bearer.as_str()), ("x-garenne", "1"));
    let port = site.at.rsplit(':').next().unwrap();
    let (evil, own) = (format!("evil.example:{port}"), format!("http://{}", site.at));
    for (head, want) in [
        (vec![c], 403),
        (vec![c, m, ("origin", own.as_str())], 403),
        (vec![c, m, ("origin", "http://evil.example")], 403),
        (vec![c, m, ("origin", "null")], 403),
        (vec![c, m, ("host", &evil)], 421),
    ] {
        for (method, path) in [("POST", "/api/answer"), ("GET", "/api/state")] {
            let r = http(&site.at, method, path, &head, &body.to_string());
            assert!(r.status == want && r.json()["error"].is_string(), "{method} {head:?}: {}", r.head);
        }
    }
    assert_eq!(http(&site.at, "OPTIONS", "/api/answer", &[m], "").status, 403);
    t.is(node("ipad", 7));
    assert_eq!(site.post("/api/answer", &token, body.clone()).status, 401, "ほかの端末");
    t.is(node("iphone", 7));
    assert_eq!(site.post("/api/answer", "x", body.clone()).status, 401);
    // できるのは、答えることと見ることだけ
    for p in ["/api/stop", "/api/start", "/api/ticket_add", "/api/phone_pair"] {
        assert_eq!(site.post(p, &token, json!({"session": me})).status, 404, "{p}");
    }
    assert!(ok(&l.cli(&["asks"])).contains(&id), "ここまでは、答えていない");

    // まだ聞いているのに断ったものは、もう聞いていないもの(410)と分ける
    let long = json!({"ask": id, "choice": "2", "note": "あ".repeat(501)});
    assert_eq!(site.post("/api/answer", &token, long).status, 409);

    // 答えは、人の答えとして、聞いたセッションに届く
    let r = site.post("/api/answer", &token, body.clone());
    assert_eq!(r.status, 200, "{}", String::from_utf8_lossy(&r.body));
    let got = ok(&l.cli_as(Some(&me), &["inbox"]));
    assert!(got.contains("答え:青") && got.contains("人のひとこと:濃いめで"), "{got}");
    let r = site.post("/api/answer", &token, body);
    assert!(r.status == 410 && r.json()["error"].as_str().unwrap().contains("もう答えたか"));

    // どの端末から答えたかが残り、トークンはどこにも残らない
    let view = done(s.ask(json!({"op": "phone"})))["phone"].clone();
    let device = view["devices"][0]["id"].as_str().unwrap().to_string();
    assert!(view["devices"][0]["name"] == "iphone" && view["devices"][0]["seen_ms"].is_u64(), "{view}");
    let kept = std::fs::read_to_string(l.core.data().join("phone.jsonl")).unwrap();
    assert!(kept.contains(&format!(r#""t":"answered","device":"{device}","ask":"{id}""#)), "{kept}");
    assert!(
        token.len() == 64 && !kept.contains(&token) && !l.log().contains(&token) && !view.to_string().contains(&token)
    );

    // 取り消すと、その場で使えなくなる。本文を送りかけていた答えも、通さない
    let last = ok(&l.cli_as(Some(&me), &ask)).trim().to_string();
    let body = json!({"ask": last, "choice": "1"}).to_string();
    let mut late = TcpStream::connect(&site.at).unwrap();
    late.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let head = format!("host: {}\r\nx-garenne: 1\r\nauthorization: {bearer}", site.at);
    write!(late, "POST /api/answer HTTP/1.1\r\n{head}\r\ncontent-length: {}\r\n\r\n{{", body.len()).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    done(s.ask(json!({"op": "phone_remove", "device": device})));
    late.write_all(&body.as_bytes()[1..]).unwrap();
    let mut first = String::new();
    BufReader::new(late).read_line(&mut first).unwrap();
    assert!(first.contains(" 401 "), "{first}");
    assert!(ok(&l.cli(&["asks"])).contains(&last));
    assert_eq!(site.get("/api/state", &token).status, 401);
}

#[test]
fn switching_off_cuts_the_connections() {
    let (l, _t) = launch();
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    assert_eq!(on(&mut s).at, site.at, "もう入っていれば、開き直さない");
    let token = site.pair(&mut s);
    // つないだままのもの
    let mut held = TcpStream::connect(&site.at).unwrap();
    held.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(held, "GET /api/state HTTP/1.1\r\nhost: {}\r\nx-garenne: 1\r\n\r\n", site.at).unwrap();
    held.read_exact(&mut [0; 15]).unwrap();
    let off = done(s.ask(json!({"op": "phone_switch", "on": false})));
    assert!(off["phone"]["on"] == false && off["phone"]["url"].is_null(), "{off}");
    // 残りを読み終えると、閉じている(時間切れにならない)
    let _ = held.read_to_end(&mut Vec::new()).map_err(|e| assert_ne!(e.kind(), std::io::ErrorKind::WouldBlock));
    let until = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(&site.at).is_ok() {
        assert!(Instant::now() < until, "切ったのに、待ち受けている");
        std::thread::sleep(Duration::from_millis(50));
    }
    // 入れ直すと、登録は残っている
    let site = on(&mut s);
    assert_eq!(site.get("/api/state", &token).status, 200);
}

#[test]
fn a_phone_only_picks_candidates() {
    let (l, _t) = launch();
    let dir = std::fs::canonicalize(&l.core.dir).unwrap();
    let repo = repo_with_origin(&dir);
    let repo = repo.to_str().unwrap();
    let me = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let add = |title: &str| {
        ok(&l.cli_as(Some(&me), &["ticket", "add", title, "--cwd", repo, "--body", "目的"])).trim().to_string()
    };
    let (a, b) = (add("Alpha"), add("Beta"));
    let mut s = Screen::subscribed(&l.core.dir);
    let site = on(&mut s);
    let token = site.pair(&mut s);

    assert_eq!(site.get("/api/state", &token).json()["state"]["candidates"], 2);
    assert_eq!(site.get("/api/board", "").status, 401);
    let r = site.get("/api/board", &token).json();
    let t = &r["state"]["tickets"][0];
    assert_eq!(
        (&t["title"], &t["state"], &t["body"], &t["repo"]),
        (&"Alpha".into(), &"candidate".into(), &"目的".into(), &"proj".into())
    );
    assert!(!r.to_string().contains(&me) && !r.to_string().contains(repo), "{r}");
    assert_eq!(site.get(&format!("/api/board?since={}", r["stamp"].as_str().unwrap()), &token).status, 204);

    // 選んだのは人として残り、どの端末からかも残る
    assert_eq!(site.post("/api/pick", "", json!({"ticket": a})).status, 401);
    assert_eq!(site.post("/api/pick", &token, json!({"ticket": a})).status, 200);
    let moved = std::fs::read_to_string(l.core.data().join("tickets.jsonl")).unwrap();
    let last: Value = serde_json::from_str(moved.lines().last().unwrap()).unwrap();
    assert!(last["moved"]["screen"] == true && last["moved"]["by"].is_null(), "{last}");
    let kept = std::fs::read_to_string(l.core.data().join("phone.jsonl")).unwrap();
    assert!(kept.contains(r#""t":"picked""#) && kept.contains(&a), "{kept}");

    // 候補でないもの(もう選んだ・取りやめた・無い)は動かせない
    ok(&l.cli(&["ticket", "cancel", &b]));
    for id in [a.as_str(), b.as_str(), "tk-zzzzzz"] {
        assert_eq!(site.post("/api/pick", &token, json!({"ticket": id})).status, 409, "{id}");
    }
    assert_eq!(site.get("/api/state", &token).json()["state"]["candidates"], 0);
}

/// 通知には件数だけを載せ、鍵は送る子だけが受け取る。1回だけ鳴らし、取り消した端末には送らない
#[test]
fn a_registered_phone_is_told_only_the_count() {
    use p256::pkcs8::EncodePrivateKey;
    let pem = p256::SecretKey::from_slice(&[7; 32]).unwrap().to_pkcs8_pem(Default::default()).unwrap().to_string();
    let secret = pem.lines().nth(1).unwrap().to_string();
    let (l, _t) = launch_with(|dir, cmd| {
        std::fs::create_dir_all(dir.join("config/garenne")).unwrap();
        std::fs::write(dir.join("key.p8"), &pem).unwrap();
        // 1Password の振り:場所を値に替えて、子の環境に入れる
        let op = format!(
            "#!/bin/sh\n[ \"$1 $2\" = \"run --no-masking\" ] && [ -f \"${{3#--env-file=}}\" ] && [ \"$4\" = -- ] || exit 9\nshift 4\n\
             echo op >> {0}/ops\nwhile [ -f {0}/slow ]; do sleep 0.05; done\n\
             export GARENNE_APNS_KEY=\"$(cat {0}/key.p8)\" GARENNE_APNS_KEY_ID=ABCDE12345 GARENNE_APNS_TEAM_ID=TEAM123456\nexec \"$@\"\n",
            dir.display()
        );
        // curl の振り:受け取ったものと、鍵が渡っていないことを残す
        let curl = format!(
            "#!/bin/sh\n{{ echo \"args $*\"; cat; echo \"key ${{GARENNE_APNS_KEY:-none}}\"; }} >> {0}/sent\ncat {0}/apple\n",
            dir.display()
        );
        for (p, text) in [("op", op), ("core-bin/curl", curl)] {
            std::fs::write(dir.join(p), text).unwrap();
            let x = std::os::unix::fs::PermissionsExt::from_mode(0o755);
            std::fs::set_permissions(dir.join(p), x).unwrap();
        }
        std::fs::write(dir.join("apple"), "\n200").unwrap();
        std::fs::write(dir.join("idle"), "0").unwrap();
        std::fs::write(dir.join("config/garenne/push.toml"), format!("op = \"{}/op\"\n", dir.display())).unwrap();
        let tpl = "GARENNE_APNS_KEY=op://v/i/key.p8\nGARENNE_APNS_KEY_ID=op://v/i/key_id\nGARENNE_APNS_TEAM_ID=op://v/i/team_id\n";
        std::fs::write(dir.join("config/garenne/push.env.tpl"), tpl).unwrap();
        cmd.env("GARENNE_PUSH_POLL_MS", "50").env("GARENNE_FAKE_IDLE", dir.join("idle"));
    });
    let dir = &l.core.dir;
    let sent = || std::fs::read_to_string(dir.join("sent")).unwrap_or_default();
    let posts = || sent().lines().filter(|l| l.starts_with("data = ")).map(String::from).collect::<Vec<_>>();
    let until = |n: usize| {
        let end = Instant::now() + Duration::from_secs(20);
        while posts().len() < n {
            assert!(Instant::now() < end, "{n} 回目が送られない: {}", sent());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let me = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let ask = |q: &str| {
        ok(&l.cli_as(Some(&me), &["ask", q, "--option", "赤", "赤になる", "--option", "青", "青になる"]))
            .trim()
            .to_string()
    };
    let first = ask("ひみつの質問");
    let mut s = Screen::subscribed(dir);
    let site = on(&mut s);
    let token = site.pair(&mut s);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(sent(), "", "届け先を渡すまでは、送らない");

    let to = |t: Value| site.post("/api/push", &token, json!({"token": t, "topic": "dev.garenne.phone"})).status;
    assert_eq!(to(json!("ab/../cd")), 400);
    assert_eq!(site.post("/api/push", "x", json!({"token": "abcd", "topic": "x"})).status, 401);
    assert_eq!(to(json!("abcd1234")), 200);
    // Mac を触っているあいだは、数字だけ
    until(1);
    assert!(posts()[0].contains("badge") && !posts()[0].contains("alert"), "{}", sent());
    // 離れたら、1回だけ鳴らす。続けて増えたら、鳴らさずに件数を書き替える
    std::fs::write(dir.join("idle"), "600").unwrap();
    until(2);
    assert!(posts()[1].contains("答え待ちが 1 件"), "{}", sent());
    ask("2つ目");
    until(3);
    assert!(posts()[2].contains("答え待ちが 2 件") && !posts()[2].contains("sound"), "{}", sent());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(posts().len(), 3);

    let all = sent();
    assert!(
        all.contains("https://api.sandbox.push.apple.com/3/device/abcd1234")
            && all.contains("apns-topic: dev.garenne.phone")
    );
    // 質問も鍵も渡らず、署名と番号は引数に出ない
    assert!(!all.contains("ひみつ") && !all.contains(&secret) && all.contains("key none"), "{all}");
    assert!(all.lines().filter(|l| l.starts_with("args")).all(|l| !l.contains("abcd1234") && !l.contains("bearer")));
    let log = std::fs::read_to_string(dir.join("log")).unwrap();
    assert!(!log.contains("abcd1234") && !log.contains(&secret), "{log}");
    let mode = std::os::unix::fs::MetadataExt::mode(&std::fs::metadata(l.core.data().join("push.json")).unwrap());
    assert_eq!(mode & 0o777, 0o600);

    // 鍵を取り出しているあいだに答えたら、もう鳴らさない
    let ops = || std::fs::read_to_string(dir.join("ops")).unwrap_or_default().lines().count();
    let wait_op = |before: usize| {
        let end = Instant::now() + Duration::from_secs(20);
        while ops() == before {
            assert!(Instant::now() < end, "鍵を取り出しに行かない");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let before = ops();
    std::fs::write(dir.join("slow"), "").unwrap();
    let short = ask("すぐ答える質問");
    wait_op(before);
    assert_eq!(site.post("/api/answer", &token, json!({"ask": short, "choice": "2"})).status, 200);
    std::fs::remove_file(dir.join("slow")).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(posts().len(), 3, "{}", sent());
    // 鍵を取り出しているあいだに取り消した端末にも、もう送らない
    let before = ops();
    std::fs::write(dir.join("slow"), "").unwrap();
    let late = ask("API キーを待つあいだの質問");
    wait_op(before);
    let id = done(s.ask(json!({"op": "phone"})))["phone"]["devices"][0]["id"].as_str().unwrap().to_string();
    done(s.ask(json!({"op": "phone_remove", "device": id})));
    // 取り消した答えが返ったときには、届け先はもう無い(鍵を待っていて、見回りは止まっている)
    let kept = || std::fs::read_to_string(l.core.data().join("push.json")).unwrap();
    assert!(!kept().contains("abcd1234"));
    std::fs::remove_file(dir.join("slow")).unwrap();
    assert_ne!(late, first);
    assert_eq!(site.post("/api/answer", &token, json!({"ask": first, "choice": "赤"})).status, 401);
    ask("3つ目");
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(posts().len(), 3, "{}", sent());
    assert!(!kept().contains("abcd1234"));
}

/// 出ている通知は、どこかで全部答えたら消す。アプリを開いて片付いていれば、数字だけを替える
#[test]
fn the_notice_goes_away_when_everything_is_answered() {
    let (l, _t) = launch_with(|dir, cmd| {
        let x = |p: &str, text: String| {
            std::fs::write(dir.join(p), text).unwrap();
            std::fs::set_permissions(dir.join(p), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        };
        // 鍵を読まず、頼まれたものだけを書き残す子の振り
        x(
            "op",
            format!(
                "#!/bin/sh\necho '{{\"gone\":false,\"why\":null}}'\nwhile read -r l; do echo \"$l\" >> {}/jobs; echo '{{\"gone\":false,\"why\":null}}'; done\n",
                dir.display()
            ),
        );
        std::fs::create_dir_all(dir.join("config/garenne")).unwrap();
        std::fs::write(dir.join("config/garenne/push.toml"), format!("op = \"{}/op\"\n", dir.display())).unwrap();
        let tpl = "GARENNE_APNS_KEY=op://v/i/k\nGARENNE_APNS_KEY_ID=op://v/i/k\nGARENNE_APNS_TEAM_ID=op://v/i/k\n";
        std::fs::write(dir.join("config/garenne/push.env.tpl"), tpl).unwrap();
        std::fs::write(dir.join("idle"), "600").unwrap();
        cmd.env("GARENNE_PUSH_POLL_MS", "50").env("GARENNE_FAKE_IDLE", dir.join("idle"));
    });
    let dir = &l.core.dir;
    let acts = || -> Vec<String> {
        let all = std::fs::read_to_string(dir.join("jobs")).unwrap_or_default();
        let of = |l: &str| serde_json::from_str::<Value>(l).unwrap()["note"].clone();
        all.lines().map(|l| format!("{} {}", of(l)["act"].as_str().unwrap(), of(l)["count"])).collect()
    };
    let until = |want: &[&str]| {
        let end = Instant::now() + Duration::from_secs(30);
        while acts() != want {
            assert!(Instant::now() < end, "{:?}", acts());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let me = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    let ask = |q: &str| {
        ok(&l.cli_as(Some(&me), &["ask", q, "--option", "赤", "赤になる", "--option", "青", "青になる"]))
            .trim()
            .to_string()
    };
    let mut s = Screen::subscribed(dir);
    let site = on(&mut s);
    let token = site.pair(&mut s);
    assert_eq!(site.post("/api/push", &token, json!({"token": "abcd1234", "topic": "x"})).status, 200);
    let answer = |id: &str| {
        assert_eq!(site.post("/api/answer", &token, json!({"ask": id, "choice": "1"})).status, 200);
    };
    let (a, b) = (ask("1つ目"), {
        until(&["ring 1"]);
        ask("2つ目")
    });
    until(&["ring 1", "replace 2"]);
    answer(&a);
    until(&["ring 1", "replace 2", "replace 1"]);
    answer(&b);
    until(&["ring 1", "replace 2", "replace 1", "clear 0"]);
    // 次の質問で、また鳴る。開いて片付いたあとは、出し直さない
    let c = ask("3つ目");
    until(&["ring 1", "replace 2", "replace 1", "clear 0", "ring 1"]);
    let r = site.get("/api/state", &token).json();
    assert_eq!(site.get(&format!("/api/state?since={}", r["stamp"].as_str().unwrap()), &token).status, 204);
    let e = ask("4つ目");
    let so_far = ["ring 1", "replace 2", "replace 1", "clear 0", "ring 1", "badge 2"];
    until(&so_far);
    answer(&c);
    until(&[&so_far[..], &["badge 1"]].concat());
    answer(&e);
    until(&[&so_far[..], &["badge 1", "clear 0"]].concat());
}

/// 設定が無いあいだは、届け先と答え待ちがあっても、鍵を取り出さず、何も送らない
#[test]
fn nothing_is_told_without_the_setting() {
    let (l, _t) = launch_with(|dir, cmd| {
        for name in ["curl", "op"] {
            let p = dir.join("core-bin").join(name);
            std::fs::write(&p, format!("#!/bin/sh\necho {name} >> {}/called\n", dir.display())).unwrap();
            std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        std::fs::write(dir.join("idle"), "600").unwrap();
        cmd.env("GARENNE_PUSH_POLL_MS", "50").env("GARENNE_FAKE_IDLE", dir.join("idle"));
    });
    let dir = &l.core.dir;
    let mut s = Screen::subscribed(dir);
    let site = on(&mut s);
    let token = site.pair(&mut s);
    assert_eq!(site.post("/api/push", &token, json!({"token": "abcd1234", "topic": "x"})).status, 200);
    let me = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
    ok(&l.cli_as(Some(&me), &["ask", "色は", "--option", "赤", "赤になる", "--option", "青", "青になる"]));
    std::thread::sleep(Duration::from_secs(1));
    assert!(!dir.join("config/garenne/push.toml").exists() && !dir.join("called").exists());
    // 同じ様子で設定を置くと、鍵を取り出しに行く(見ていなかったのではない)
    std::fs::create_dir_all(dir.join("config/garenne")).unwrap();
    let tpl = "GARENNE_APNS_KEY=op://v/i/k\nGARENNE_APNS_KEY_ID=op://v/i/k\nGARENNE_APNS_TEAM_ID=op://v/i/k\n";
    std::fs::write(dir.join("config/garenne/push.env.tpl"), tpl).unwrap();
    let op = format!("op = \"{}/core-bin/op\"\n", dir.display());
    std::fs::write(dir.join("config/garenne/push.toml"), op).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    while !dir.join("called").exists() {
        assert!(Instant::now() < end, "設定を置いても、鍵を取り出しに行かない");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!std::fs::read_to_string(dir.join("called")).unwrap().contains("curl"));
}

const OP_VARS: [&str; 16] = [
    "OP_ACCOUNT",
    "OP_BIOMETRIC_UNLOCK_ENABLED",
    "OP_CACHE",
    "OP_CONFIG_DIR",
    "OP_CONNECT_HOST",
    "OP_CONNECT_TOKEN",
    "OP_DEBUG",
    "OP_FORMAT",
    "OP_INCLUDE_ARCHIVE",
    "OP_INJECT_NO_WARNING",
    "OP_ISO_TIMESTAMPS",
    "OP_LOAD_DESKTOP_APP_SETTINGS",
    "OP_RUN_NO_MASKING",
    "OP_SERVICE_ACCOUNT_TOKEN",
    "OP_SESSION",
    "OP_SESSION_example9",
];

/// op が返らなければ、1回で止めて窓口に知らせ、`push-check` が通るまで、本体を立て直しても呼ばない
#[test]
fn a_stuck_key_reader_is_called_only_once() {
    // 混んだ Mac では、振りの op が立って跡を書くまでに何秒もかかる。返らないとみなすまでを短くして試し、跡を書く前に止めて
    // しまったときだけ、長くしてやり直す
    const SHORT: &str = "1000";
    const LONG: &str = "8000";
    let more = |ms: &str, dir: &std::path::Path, cmd: &mut std::process::Command| {
        // 残すのは、OP_ で始まる変数の名前と、引数と決まった値が合っていたかだけ(受け取った中身は、どこにも書かない)
        let op = format!(
            "#!/bin/sh\nn=$(env | sed -n 's/^\\(OP_[^=]*\\)=.*/\\1/p' | sort | tr '\\n' ' ')\n\
             [ \"$#|$1|$2|$3|$4|$6\" = '6|run|--no-masking|--env-file={d}/config/garenne/push.env.tpl|--|push-send' ] && [ \"$5\" -ef \"$(cat {d}/exe)\" ] \\\n\
             && [ \"$OP_BIOMETRIC_UNLOCK_ENABLED\" = false ] && ok=同じ || ok=違う\n\
             echo \"$n$ok\" >> {d}/ops\nexec sleep 60\n",
            d = dir.display()
        );
        std::fs::write(dir.join("exe"), env!("CARGO_BIN_EXE_garenne")).unwrap();
        std::fs::write(dir.join("op"), op).unwrap();
        std::fs::set_permissions(dir.join("op"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(dir.join("config/garenne")).unwrap();
        std::fs::write(dir.join("config/garenne/push.toml"), format!("op = \"{}/op\"\n", dir.display())).unwrap();
        let tpl = "GARENNE_APNS_KEY=op://v/i/k\nGARENNE_APNS_KEY_ID=op://v/i/k\nGARENNE_APNS_TEAM_ID=op://v/i/k\n";
        std::fs::write(dir.join("config/garenne/push.env.tpl"), tpl).unwrap();
        std::fs::write(dir.join("idle"), "600").unwrap();
        cmd.env("GARENNE_PUSH_POLL_MS", "50")
            .env("GARENNE_FAKE_IDLE", dir.join("idle"))
            .env("GARENNE_PUSH_WAIT_MS", ms)
            // 作り物。説明書の一覧にあるもの全部と、載っていないもの。決めたもののほかは、環境にあっても op に渡らない
            .envs(OP_VARS.map(|k| (k, "x")));
    };
    let wait = |what: &str, ok: &dyn Fn() -> bool| {
        let end = Instant::now() + Duration::from_secs(60);
        while !ok() {
            assert!(Instant::now() < end, "{what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    // 返らない op を呼ばせ、窓口に知らせ終えるまで
    let stuck = |ms: &str| {
        let (l, t) = launch_with(|dir, cmd| more(ms, dir, cmd));
        let mut s = Screen::subscribed(&l.core.dir);
        let site = on(&mut s);
        let token = site.pair(&mut s);
        assert_eq!(site.post("/api/push", &token, json!({"token": "abcd1234", "topic": "x"})).status, 200);
        let me = ok(&l.cli(&["start", "claude", "--role", "none"])).trim().to_string();
        ok(&l.cli_as(Some(&me), &["ask", "色は", "--option", "赤", "赤になる", "--option", "青", "青になる"]));
        let marker = l.core.data().join("push.stopped");
        wait("止めない", &|| marker.exists());
        // 窓口があとから来ても、届くまで知らせる
        let desk = ok(&l.cli(&["start", "claude", "--role", "desk"])).trim().to_string();
        let inbox = || ok(&l.cli_as(Some(&desk), &["inbox", "--peek"]));
        wait("メインエージェントに知らせない", &|| inbox().contains("通知を止めた"));
        wait("知らせ終えたと書かない", &|| std::fs::read_to_string(&marker).is_ok_and(|t| t == "told\n"));
        (l, t, desk, marker)
    };
    let right = "OP_BIOMETRIC_UNLOCK_ENABLED OP_SERVICE_ACCOUNT_TOKEN 同じ\n";
    let read = |dir: &std::path::Path| std::fs::read_to_string(dir.join("ops")).unwrap_or_default();
    let (mut l, mut _t, mut desk, mut marker) = stuck(SHORT);
    // やり直すのは、跡が1行の終わりまで書けていないとき(ファイルを開いただけで止めたときも)だけ。中身が違えば、下で落とす
    let got = read(&l.core.dir);
    if got != right && right.starts_with(&got) {
        (l, _t, desk, marker) = stuck(LONG);
    }
    let dir = l.core.dir.clone();
    let ops = || read(&dir);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(ops(), right, "op に渡すものは、push.rs の OP_SETS と OP_KEEPS だけ");

    // 立て直しても、呼ばない
    l.crash();
    let mut cmd = garenne();
    cmd.env("GARENNE_FAKE_TAILSCALED", dir.join("tailscaled.sock")).env("GARENNE_PHONE_PORT", "0");
    cmd.env("GARENNE_USAGE_POLL_MS", "0")
        .env("GARENNE_LOAD_POLL_MS", "0")
        .env("GARENNE_NAMES_POLL_MS", "0")
        .env("GARENNE_CLOUD_POLL_MS", "0")
        .env("GARENNE_ROOM_POLL_MS", "0");
    // このあと呼ぶ op は返るので、待ちきれるように長くする
    more(LONG, &dir, &mut cmd);
    l.core.child = Launcher::serve(cmd, &dir);
    wait_sock(&l.core.sock());
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(ops().lines().count(), 1);
    let desk_inbox = ok(&l.cli_as(Some(&desk), &["inbox", "--peek"]));
    assert_eq!(desk_inbox.matches("通知を止めた").count(), 1, "{desk_inbox}");

    // 確かめが通らなければ、止めたまま。通れば、始め直す
    let check = |ms: &str| {
        let mut c = garenne();
        c.arg("push-check").env("GARENNE_DATA_DIR", l.core.data()).env("XDG_CONFIG_HOME", dir.join("config"));
        c.envs(OP_VARS.map(|k| (k, "x"))).env("GARENNE_PUSH_WAIT_MS", ms).output().unwrap().status.success()
    };
    assert!(!check(SHORT) && marker.exists());
    if ops() == right {
        assert!(!check(LONG) && marker.exists());
    }
    assert_eq!(ops(), right.repeat(2), "push-check も、同じものだけを渡す");
    let op = format!("#!/bin/sh\necho again >> {}/ops\necho '{{\"gone\":false,\"why\":null}}'\n", dir.display());
    std::fs::write(dir.join("op"), op).unwrap();
    assert!(check("60000"));
    wait("始め直さない", &|| ops().lines().filter(|l| *l == "again").count() > 1);
}

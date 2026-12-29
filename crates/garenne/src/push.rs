//! iPhone への通知。答え待ちの件数だけを、Apple の通知のサーバー(APNs)に送る。何を渡し、鍵をどう扱うかの約束は `docs/SECURITY.md`。
//!
//! 送るのは、人が次の2つを `$XDG_CONFIG_HOME/garenne/` に置いたときだけ。
//!
//! - `push.toml`:`op = "<1Password の op の場所>"`
//! - `push.env.tpl`:鍵の場所(`GARENNE_APNS_KEY=op://…`・`GARENNE_APNS_KEY_ID=op://…`・`GARENNE_APNS_TEAM_ID=op://…`)
//!
//! 本体は鍵を受け取らない。送るたびに `op run --env-file=push.env.tpl -- garenne push-send` を立て、その子だけが鍵を読み、署名して送り、終わる。

use crate::store::now_ms;
use anyhow::{Context, Result, bail};
use base64ct::{Base64UrlUnpadded, Encoding};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::DecodePrivateKey;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const KEY: &str = "GARENNE_APNS_KEY";
const KEY_ID: &str = "GARENNE_APNS_KEY_ID";
const TEAM_ID: &str = "GARENNE_APNS_TEAM_ID";
/// 開発用の署名のアプリに送る先(手元で組み立てて入れるアプリは、いつもこちら)
const HOST: &str = "https://api.sandbox.push.apple.com";
/// 試験で、送る先の代わりに使う場所
const FAKE_HOST: &str = "GARENNE_FAKE_APNS";
/// 試験で、Mac を触っていない長さの代わりに読むファイル(秒)
const FAKE_IDLE: &str = "GARENNE_FAKE_IDLE";
/// 署名を同じにしておく長さ。Apple は、20 分に2回以上作り直すことも、1時間より古いものも断る
const SAME_SIGN: u64 = 30 * 60;
/// これより短いあいだに Mac を触っていれば、鳴らさない
const AWAY: Duration = Duration::from_secs(2 * 60);
/// 子が答えるのを待つ長さ
const WAIT: Duration = Duration::from_secs(60);

/// 端末ごとの、通知の届け先
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct Address {
    /// Apple が端末に渡した番号。エラーにも画面にも出さない
    pub token: String,
    /// アプリの ID
    pub topic: String,
}

impl Address {
    pub fn check(&self) -> Result<()> {
        let hex = |b: u8| b.is_ascii_hexdigit();
        let name = |b: u8| b.is_ascii_alphanumeric() || b == b'.' || b == b'-';
        // どちらも送る先の URL とヘッダーに入るので、形を確かめる
        if self.token.is_empty() || self.token.len() > 400 || !self.token.bytes().all(hex) {
            bail!("通知の番号の形が違う");
        }
        if self.topic.is_empty() || self.topic.len() > 155 || !self.topic.bytes().all(name) {
            bail!("アプリの ID の形が違う");
        }
        Ok(())
    }
}

/// 何を伝え終えたか
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Told {
    /// 端末の数字
    pub count: u32,
    /// いまの答え待ちについて、もう鳴らした
    pub rang: bool,
}

/// 1回の知らせ
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Note {
    pub count: u32,
    /// 音と文を出す(でなければ、アイコンの数字だけを替える)
    pub ring: bool,
}

impl Told {
    /// 答え待ちが `count` 件のいま、知らせるもの。0 件から増えたら1回だけ鳴らし、続けて増えたら数字だけ。Mac を触っているあいだは
    /// 鳴らさず、離れたときにまだ残っていれば鳴らす
    pub fn next(self, count: u32, away: bool) -> Option<Note> {
        let ring = count > 0 && !self.rang && away;
        (ring || count != self.count).then_some(Note { count, ring })
    }

    pub fn after(self, n: Note) -> Told {
        Told { count: n.count, rang: n.count > 0 && (self.rang || n.ring) }
    }
}

/// 届け先と、伝え終えたこと。`<データの置き場>/push.json`(0600)。登録の記録(`phone.jsonl`)に足すと、前の版の本体が
/// 読めない行とみなして登録をぜんぶ捨てるので、分ける
#[derive(Serialize, Deserialize, Default)]
pub struct Push {
    #[serde(skip)]
    path: PathBuf,
    #[serde(default)]
    devices: BTreeMap<String, Address>,
    #[serde(default)]
    pub told: Told,
}

impl Push {
    /// 壊れていれば、空から始める(アプリが開かれるたびに届け直すので、戻る)
    pub fn load(data_dir: &Path) -> Push {
        let path = data_dir.join("push.json");
        let mut p: Push = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        p.devices.retain(|_, a| a.check().is_ok());
        Push { path, ..p }
    }

    fn save(&self) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = self.path.with_extension("json.tmp");
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(&serde_json::to_vec(self)?)?;
        f.sync_all()?;
        std::fs::rename(&tmp, &self.path).context("通知の届け先を書けない")
    }

    /// 端末の届け先を替える(None なら、もう送らない)
    pub fn set(&mut self, device: &str, to: Option<Address>) -> Result<()> {
        if let Some(a) = &to {
            a.check()?;
        }
        if self.devices.get(device) == to.as_ref() {
            return Ok(());
        }
        match to {
            Some(a) => {
                // 同じ iPhone を登録し直したら、前の登録のほうへは送らない
                self.devices.retain(|_, old| old.token != a.token);
                self.devices.insert(device.into(), a);
            }
            None => {
                self.devices.remove(device);
            }
        }
        self.save()
    }

    pub fn get(&self, device: &str) -> Option<&Address> {
        self.devices.get(device)
    }

    /// 登録の残っている端末 `alive` の届け先。取り消したものは、ここで捨てる
    pub fn addresses(&mut self, alive: &[String]) -> Vec<(String, Address)> {
        let before = self.devices.len();
        self.devices.retain(|id, _| alive.contains(id));
        if self.devices.len() != before
            && let Err(e) = self.save()
        {
            eprintln!("garenne: {e:#}");
        }
        self.devices.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    pub fn told(&mut self, t: Told) -> Result<()> {
        self.told = t;
        self.save()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    op: String,
}

/// 鍵を渡して子を立てる方法
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    op: PathBuf,
    env: PathBuf,
}

impl Settings {
    /// 置いていなければ None(通知を使わない)
    pub fn load() -> Result<Option<Settings>> {
        let Some(dir) = crate::config_dir() else { return Ok(None) };
        let Some(text) = crate::read_setting(&dir.join("push.toml"))? else { return Ok(None) };
        let File { op } = toml::from_str(&text).context("push.toml を読めない")?;
        let op = match op.strip_prefix("~/") {
            Some(rest) => PathBuf::from(std::env::var_os("HOME").context("HOME が無い")?).join(rest),
            None => PathBuf::from(op),
        };
        if !op.is_absolute() {
            bail!("push.toml の op は、絶対パスか ~/ で書く");
        }
        let env = dir.join("push.env.tpl");
        let text = crate::read_setting(&env)?.context("push.env.tpl が無い")?;
        check_template(&text)?;
        Ok(Some(Settings { op, env }))
    }

    /// 子を立てて、答えを読む。鍵が入りうるので、子のエラーの文は写さない
    fn child(&self, job: &Job) -> Result<Vec<Answer>> {
        let mut c = Command::new(&self.op);
        c.arg("run").arg(format!("--env-file={}", self.env.display())).arg("--");
        c.arg(std::env::current_exe()?).arg("push-send");
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let mut child = c.spawn().with_context(|| format!("{} を立てられない", self.op.display()))?;
        let mut stdin = child.stdin.take().context("子の入力が無い")?;
        let input = serde_json::to_vec(job)?;
        let mut out = child.stdout.take().context("子の出力が無い")?;
        let read = std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
            drop(stdin);
            let mut s = String::new();
            let _ = out.read_to_string(&mut s);
            s
        });
        let until = std::time::Instant::now() + WAIT;
        let status = loop {
            if let Some(s) = child.try_wait()? {
                break s;
            }
            if std::time::Instant::now() > until {
                unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
                let _ = child.wait();
                bail!("通知を送る子が、{} 秒たっても終わらない", WAIT.as_secs());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let text = read.join().unwrap_or_default();
        let last = text.lines().rev().find(|l| l.starts_with('['));
        match last.and_then(|l| serde_json::from_str(l).ok()) {
            Some(a) => Ok(a),
            None => bail!("通知の鍵を取り出せない(op が {status} で終わった)。`garenne push-check` で確かめる"),
        }
    }

    /// 送る。端末ごとの結果を、渡した順に返す
    pub fn send(&self, note: Note, to: Vec<Address>) -> Result<Vec<Answer>> {
        let n = to.len();
        let got = self.child(&Job { note: Some(note), to })?;
        if got.len() != n {
            bail!("{}", got.first().and_then(|a| a.why.clone()).unwrap_or_else(|| "子の答えの数が合わない".into()));
        }
        Ok(got)
    }

    /// 鍵を読めて、署名できるかだけを確かめる(何も送らない)
    pub fn check(&self) -> Result<()> {
        match self.child(&Job { note: None, to: Vec::new() })?.into_iter().next().and_then(|a| a.why) {
            None => Ok(()),
            Some(why) => bail!("{why}"),
        }
    }
}

/// 鍵そのものを書いたファイルは使わない
fn check_template(text: &str) -> Result<()> {
    for name in [KEY, KEY_ID, TEAM_ID] {
        let line = text.lines().find_map(|l| l.trim().strip_prefix(name)?.trim_start().strip_prefix('='));
        let Some(v) = line else { bail!("push.env.tpl に {name} が無い") };
        if !v.trim().trim_matches('"').starts_with("op://") {
            bail!("push.env.tpl の {name} には、値でなく、1Password の場所(op://…)を書く");
        }
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Job {
    /// 無ければ、鍵を確かめるだけ
    note: Option<Note>,
    to: Vec<Address>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// 届け先が、もう使えない
    pub gone: bool,
    /// 送れなかったわけ
    pub why: Option<String>,
}

impl Answer {
    fn failed(why: impl Into<String>) -> Answer {
        Answer { gone: false, why: Some(why.into()) }
    }
}

/// `garenne push-send`:`op run` の中で鍵を読み、署名して送る。答えは標準出力に JSON で1行。鍵・署名・通知の番号は、何にも書かない
pub fn send_main() {
    let run = || -> Result<Vec<Answer>> {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        let job: Job = serde_json::from_str(&text).map_err(|_| anyhow::anyhow!("頼みの形が違う"))?;
        let secret =
            |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty()).with_context(|| format!("{k} が空"));
        let sign = bearer(&secret(KEY)?, secret(KEY_ID)?.trim(), secret(TEAM_ID)?.trim(), now_ms() / 1000)?;
        let Some(note) = job.note else { return Ok(vec![Answer { gone: false, why: None }]) };
        Ok(job.to.iter().map(|a| post(&sign, note, a).unwrap_or_else(|e| Answer::failed(format!("{e:#}")))).collect())
    };
    let got = run().unwrap_or_else(|e| vec![Answer::failed(format!("{e:#}"))]);
    println!("{}", serde_json::to_string(&got).unwrap_or_default());
}

/// APNs に見せる署名。同じ鍵と時間なら同じ署名になるので、`SAME_SIGN` のあいだは同じもの
fn bearer(pem: &str, key: &str, team: &str, now: u64) -> Result<String> {
    // 鍵の中身を写さないように、読めなかったわけは書かない
    let k = SigningKey::from_pkcs8_pem(pem.trim()).map_err(|_| {
        let lines = pem.trim().lines().count();
        anyhow::anyhow!("鍵のファイルの形が違う({lines} 行。.p8 は、改行を含めてそのまま入っている必要がある)")
    })?;
    let id = |s: &str| s.len() == 10 && s.bytes().all(|b| b.is_ascii_alphanumeric());
    if !id(key) || !id(team) {
        bail!("key_id と team_id は、どちらも英数字 10 文字");
    }
    let part = |v: serde_json::Value| Base64UrlUnpadded::encode_string(v.to_string().as_bytes());
    let head = part(serde_json::json!({ "alg": "ES256", "kid": key }));
    let body = part(serde_json::json!({ "iss": team, "iat": now - now % SAME_SIGN }));
    let text = format!("{head}.{body}");
    let sig: Signature = k.sign(text.as_bytes());
    Ok(format!("{text}.{}", Base64UrlUnpadded::encode_string(&sig.to_bytes())))
}

fn payload(n: Note) -> String {
    let mut aps = serde_json::json!({ "badge": n.count });
    if n.ring {
        aps["alert"] = serde_json::json!({ "title": "garenne", "body": format!("答え待ちが {} 件", n.count) });
        aps["sound"] = "default".into();
    }
    serde_json::json!({ "aps": aps }).to_string()
}

fn post(sign: &str, note: Note, to: &Address) -> Result<Answer> {
    to.check()?;
    let host = std::env::var(FAKE_HOST).unwrap_or_else(|_| HOST.into());
    let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut conf =
        format!("url = {}\ndata = {}\n", quoted(&format!("{host}/3/device/{}", to.token)), quoted(&payload(note)));
    let (priority, keep) = if note.ring { (10, 12 * 3600) } else { (5, 3600) };
    for h in [
        format!("authorization: bearer {sign}"),
        "apns-push-type: alert".into(),
        format!("apns-topic: {}", to.topic),
        format!("apns-priority: {priority}"),
        format!("apns-expiration: {}", now_ms() / 1000 + keep),
    ] {
        conf += &format!("header = {}\n", quoted(&h));
    }
    // 署名と番号がほかから見えないように、引数でなく標準入力で渡す。`-q` は、人の ~/.curlrc を読まない
    let mut c = Command::new("curl");
    c.args(["-q", "--silent", "--http2", "--max-time", "20", "--write-out", "\n%{http_code}", "--config", "-"]);
    for k in [KEY, KEY_ID, TEAM_ID] {
        c.env_remove(k);
    }
    let mut child =
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().context("curl を流せない")?;
    child.stdin.take().context("curl の入力が無い")?.write_all(conf.as_bytes())?;
    let out = child.wait_with_output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, status) = text.rsplit_once('\n').unwrap_or(("", &text));
    Ok(judge(status.trim(), body))
}

fn judge(status: &str, body: &str) -> Answer {
    if status == "200" {
        return Answer { gone: false, why: None };
    }
    if status.is_empty() || status == "000" {
        return Answer::failed("Apple の通知のサーバーにつながらない");
    }
    let reason = serde_json::from_str::<serde_json::Value>(body).ok();
    let reason = reason.as_ref().and_then(|v| v["reason"].as_str()).unwrap_or("わけは無し");
    let reason: String = reason.chars().filter(|c| c.is_ascii_alphanumeric() || !c.is_ascii()).take(60).collect();
    let gone = status == "410" || matches!(reason.as_str(), "BadDeviceToken" | "DeviceTokenNotForTopic");
    Answer { gone, why: Some(format!("Apple が断った({status} {reason})")) }
}

/// 人が Mac から離れているか。分からなければ、離れているとみなす(鳴らないより、鳴るほうがよい)
pub fn away() -> bool {
    idle().is_none_or(|d| d >= AWAY)
}

fn idle() -> Option<Duration> {
    if let Some(p) = std::env::var_os(FAKE_IDLE) {
        return std::fs::read_to_string(p).ok()?.trim().parse().ok().map(Duration::from_secs);
    }
    if !cfg!(target_os = "macos") {
        return None;
    }
    // 本体の PATH に /usr/sbin があるとは限らない
    let ioreg = Some("/usr/sbin/ioreg").filter(|p| Path::new(p).exists()).unwrap_or("ioreg");
    let out = Command::new(ioreg).args(["-r", "-d", "1", "-k", "HIDIdleTime"]).stdin(Stdio::null()).output().ok()?;
    idle_in(&String::from_utf8_lossy(&out.stdout))
}

fn idle_in(text: &str) -> Option<Duration> {
    let line = text.lines().find_map(|l| l.split_once("\"HIDIdleTime\" = "))?;
    line.1.trim().parse().ok().map(Duration::from_nanos)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::VerifyingKey;
    use p256::ecdsa::signature::Verifier;
    use p256::pkcs8::EncodePrivateKey;

    fn note(count: u32, ring: bool) -> Option<Note> {
        Some(Note { count, ring })
    }

    #[test]
    fn it_rings_once_until_everything_is_answered() {
        let mut t = Told::default();
        let mut go = |count, away| {
            let n = t.next(count, away);
            t = n.map_or(t, |n| t.after(n));
            n
        };
        assert_eq!(go(0, true), None);
        assert_eq!(go(1, true), note(1, true));
        assert_eq!(go(1, true), None);
        assert_eq!(go(3, true), note(3, false), "続けて増えたら、数字だけ");
        assert_eq!(go(1, true), note(1, false));
        assert_eq!(go(0, true), note(0, false), "全部済んだら、数字を消す");
        // Mac を触っているあいだは鳴らさず、離れたときに残っていれば鳴らす
        assert_eq!(go(2, false), note(2, false));
        assert_eq!(go(2, false), None);
        assert_eq!(go(2, true), note(2, true));
        assert_eq!(go(2, true), None);
        // 触っているあいだに答え終われば、鳴らない
        assert_eq!(go(0, false), note(0, false));
        assert_eq!(go(1, false), note(1, false));
        assert_eq!(go(0, true), note(0, false));
    }

    #[test]
    fn the_sign_is_the_same_for_a_while_and_is_valid() {
        let k = SigningKey::from_slice(&[7; 32]).unwrap();
        let pem = k.to_pkcs8_pem(Default::default()).unwrap();
        let at = |now| bearer(&pem, "ABCDE12345", "TEAM123456", now).unwrap();
        let t = 1_800_000_000;
        assert_eq!(at(t), at(t + SAME_SIGN - 1));
        assert_ne!(at(t), at(t + SAME_SIGN));
        let jwt = at(t);
        let (text, sig) = jwt.rsplit_once('.').unwrap();
        let sig = Signature::from_slice(&Base64UrlUnpadded::decode_vec(sig).unwrap()).unwrap();
        VerifyingKey::from(&k).verify(text.as_bytes(), &sig).unwrap();
        // 崩れた鍵は断り、中身を写さない
        let flat = pem.replace('\n', " ");
        let e = bearer(&flat, "ABCDE12345", "TEAM123456", t).unwrap_err().to_string();
        assert!(e.contains("1 行") && !e.contains(&flat[30..60]), "{e}");
        assert!(bearer(&pem, "x", "TEAM123456", t).is_err());
    }

    #[test]
    fn only_the_count_is_told() {
        let v = |ring| serde_json::from_str::<serde_json::Value>(&payload(Note { count: 3, ring })).unwrap();
        assert_eq!(v(false), serde_json::json!({ "aps": { "badge": 3 } }));
        let alert = serde_json::json!({ "title": "garenne", "body": "答え待ちが 3 件" });
        assert_eq!(v(true), serde_json::json!({ "aps": { "badge": 3, "alert": alert, "sound": "default" } }));
    }

    #[test]
    fn answers_of_apple_are_sorted() {
        assert_eq!(judge("200", ""), Answer { gone: false, why: None });
        assert!(judge("410", r#"{"reason":"Unregistered"}"#).gone);
        assert!(judge("400", r#"{"reason":"BadDeviceToken"}"#).gone);
        let a = judge("403", r#"{"reason":"InvalidProviderToken"}"#);
        assert!(!a.gone && a.why.unwrap().contains("InvalidProviderToken"));
        assert!(!judge("000", "").gone);
    }

    #[test]
    fn settings_hold_places_not_secrets() {
        let t = "# 鍵\nGARENNE_APNS_KEY=op://v/i/key.p8\nGARENNE_APNS_KEY_ID=\"op://v/i/key_id\"\nGARENNE_APNS_TEAM_ID = op://v/i/team_id\n";
        check_template(t).unwrap();
        assert!(check_template(&t.replace("op://v/i/key.p8", "-----BEGIN")).is_err());
        assert!(check_template("GARENNE_APNS_KEY=op://v/i/k\n").is_err());
        let to = |token: &str, topic: &str| Address { token: token.into(), topic: topic.into() }.check().is_ok();
        assert!(to("ab12", "dev.garenne.phone"));
        assert!(!to("ab/../12", "x") && !to("", "x") && !to("ab", "x\ny") && !to("ab", ""));
    }

    #[test]
    fn the_idle_time_is_read() {
        let d = idle_in("+-o IOHIDSystem\n    {\n      \"HIDIdleTime\" = 125000000000\n    }\n");
        assert_eq!(d, Some(Duration::from_secs(125)));
        assert_eq!(idle_in(""), None);
    }
}

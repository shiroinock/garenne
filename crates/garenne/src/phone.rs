//! スマホの口の記録:入れたか・登録した端末・スマホからの答え。`<データの置き場>/phone.jsonl` に追記し、本体が立ち上がる
//! ときに読み直す。待ち受けるところは `server/phone.rs`。
//!
//! トークンと登録の番号は、ハッシュだけを持つ(番号のハッシュは、メモリの中だけ)。どちらも、記録とエラーに出さない。

use crate::store::{append_json, now_ms, read_repaired};
use anyhow::{Context, Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LINE_VERSION: u32 = 1;

/// 登録の番号が使えるあいだ
const PAIR_FOR: Duration = Duration::from_secs(5 * 60);
/// 番号を間違えてよい数(超えたら、番号ごと捨てる)
const PAIR_TRIES: u32 = 5;
/// 読み違えやすい文字(0・O・1・I・L)を除いたもの
const CODE_CHARS: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";
const CODE_LEN: usize = 8;
const MAX_DEVICES: usize = 20;

/// 登録した端末
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// tailscaled の言う、端末の変わらない ID。トークンは、この端末からしか使えない
    pub node: String,
    /// トークンの SHA-256
    pub hash: String,
    /// 操作を始めるときの確かめに使う、端末の公開鍵(登録のときにだけ受ける。無ければ「答えるだけ」のまま)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// 画面に見せる、スマホの口の様子
#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq, Eq, JsonSchema)]
pub struct PhoneView {
    /// 人が入れた
    pub on: bool,
    /// 待ち受けている場所(待ち受けていなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// 入れたのに待ち受けられない理由
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 登録した端末(登録した順)
    pub devices: Vec<PhoneDevice>,
    /// 出したばかりの登録の番号(`phone_pair` の答えにだけ付く)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing: Option<PhonePairing>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct PhoneDevice {
    pub id: String,
    pub name: String,
    /// 登録した時刻
    pub paired_ms: u64,
    /// 最後に使った時刻(本体が立ち上がってから使っていなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_ms: Option<u64>,
    /// 操作もできるようにしてある
    #[serde(default)]
    pub operate: bool,
    /// 操作もできるようにできる(端末の鍵がある)
    #[serde(default)]
    pub can_operate: bool,
}

/// 登録の番号。1回きりで、期限が切れるか、次の番号を出すと使えなくなる
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct PhonePairing {
    pub code: String,
    /// QR にする中身。スマホのアプリが読む(`garenne://pair?at=<待ち受けているアドレス:ポート>&code=<番号>`)
    pub url: String,
    pub expires_ms: u64,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    /// ブラウザの画面のころの、入れた・登録したという行。アプリの口としては、入れても登録してもいないので、読み飛ばす
    On {},
    Paired {},
    Opened,
    Off,
    Joined {
        device: Device,
    },
    Removed {
        id: String,
    },
    /// 端末から答えた(どの端末からの答えかを、あとから引けるように)
    Answered {
        device: String,
        ask: String,
    },
    /// 端末から、候補を着手してよいにした
    Picked {
        device: String,
        ticket: String,
    },
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

/// 登録した端末の数。記録を読めないか、読めない行があれば None(見るだけで、直さない)
pub(crate) fn devices(data_dir: &Path) -> Option<usize> {
    let buf = crate::store::read_only(&data_dir.join("phone.jsonl")).ok()?.unwrap_or_default();
    // 書いている途中の行は、数えない
    let good = buf.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut ids = std::collections::BTreeSet::new();
    for raw in buf[..good].split(|&c| c == b'\n').filter(|l| !l.is_empty()) {
        match serde_json::from_slice::<Line>(raw).ok().filter(|l| l.v == LINE_VERSION)?.ev {
            Event::Joined { device } => ids.insert(device.id),
            Event::Removed { id } => ids.remove(&id),
            _ => false,
        };
    }
    Some(ids.len())
}

struct Pairing {
    hash: String,
    until: Instant,
    /// 壁の時計での期限(Mac が眠っているあいだ、`Instant` は進まないので、両方を見る)
    until_ms: u64,
    left: u32,
}

pub struct Phone {
    path: PathBuf,
    on: bool,
    /// 登録した時刻と端末(登録した順)
    devices: Vec<(u64, Device)>,
    pairing: Option<Pairing>,
    seen: BTreeMap<String, u64>,
    /// もう効かせたが、まだ書けていない行(取り消しと、切ること)
    unsaved: Vec<Line>,
}

fn hash(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))?;
    Ok(b)
}

fn new_code() -> Result<String> {
    let mut out = String::new();
    while out.len() < CODE_LEN {
        // 端数を捨てて、どの文字も同じ割合で出す
        let fair = 256 - 256 % CODE_CHARS.len();
        let good = random::<16>()?.into_iter().map(usize::from).filter(|b| *b < fair);
        out.extend(good.take(CODE_LEN - out.len()).map(|b| CODE_CHARS[b % CODE_CHARS.len()] as char));
    }
    Ok(out)
}

impl Phone {
    pub fn load(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join("phone.jsonl");
        let mut p =
            Phone { path, on: false, devices: Vec::new(), pairing: None, seen: BTreeMap::new(), unsaved: Vec::new() };
        for (i, raw) in
            read_repaired(&p.path)?.unwrap_or_default().split(|&c| c == b'\n').filter(|l| !l.is_empty()).enumerate()
        {
            match serde_json::from_slice::<Line>(raw) {
                Ok(l) if l.v == LINE_VERSION => p.apply(l.at_ms, l.ev),
                // 取り消しや「切る」かもしれない行を飛ばすと、閉じたはずの口が開く。読めない行があれば、切って登録も捨てる
                _ => {
                    eprintln!(
                        "garenne: {} の {} 行目が読めないので、そこまでの登録を捨てて切る",
                        p.path.display(),
                        i + 1
                    );
                    p.on = false;
                    p.devices.clear();
                }
            }
        }
        Ok(p)
    }

    fn apply(&mut self, at_ms: u64, ev: Event) {
        match ev {
            Event::On {} | Event::Paired {} => {}
            Event::Opened => self.on = true,
            Event::Off => self.on = false,
            Event::Joined { device } => self.devices.push((at_ms, device)),
            Event::Removed { id } => self.devices.retain(|(_, d)| d.id != id),
            Event::Answered { .. } | Event::Picked { .. } => {}
        }
    }

    /// 書けていない行があれば、書く
    pub fn settle(&mut self) -> Result<()> {
        while let Some(l) = self.unsaved.first() {
            append_json(&self.path, l)?;
            self.unsaved.remove(0);
        }
        Ok(())
    }

    /// 閉じる向きの変更は、先に効かせる(ディスクがいっぱいでも、失くした端末を締め出せるように)
    fn close(&mut self, ev: impl Fn() -> Event) -> Result<()> {
        let at_ms = now_ms();
        self.apply(at_ms, ev());
        self.unsaved.push(Line { v: LINE_VERSION, at_ms, ev: ev() });
        self.settle().context("いまは効いているが、記録に書けない。書けないまま本体を立て直すと、元に戻る")
    }

    /// 書いてから、メモリの姿に当てる
    fn record(&mut self, ev: Event) -> Result<()> {
        self.settle()?;
        let line = Line { v: LINE_VERSION, at_ms: now_ms(), ev };
        append_json(&self.path, &line)?;
        self.apply(line.at_ms, line.ev);
        Ok(())
    }

    pub fn on(&self) -> bool {
        self.on
    }

    pub fn switch(&mut self, on: bool) -> Result<()> {
        self.pairing = None;
        match (self.on, on) {
            (true, false) => self.close(|| Event::Off),
            (false, true) => self.record(Event::Opened),
            _ => Ok(()),
        }
    }

    /// 登録の番号を出す(前に出したものは使えなくなる)。`url` は待ち受けている場所(`http://<アドレス:ポート>/`)
    pub fn new_pairing(&mut self, url: &str) -> Result<PhonePairing> {
        if !self.on {
            bail!("スマホの口が切れている。先に入れる");
        }
        if self.devices.len() >= MAX_DEVICES {
            bail!("登録できる端末は {MAX_DEVICES} 台まで。使っていないものを取り消す");
        }
        let code = new_code()?;
        let expires_ms = now_ms() + PAIR_FOR.as_millis() as u64;
        let until = Instant::now() + PAIR_FOR;
        self.pairing = Some(Pairing { hash: hash(&code), until, until_ms: expires_ms, left: PAIR_TRIES });
        let at = url.trim_start_matches("http://").trim_end_matches('/');
        Ok(PhonePairing { url: format!("garenne://pair?at={at}&code={code}"), code, expires_ms })
    }

    /// 出した番号を、使えなくする
    pub fn cancel_pairing(&mut self) {
        self.pairing = None;
    }

    /// 番号を確かめて端末を登録し、トークンと端末の ID を返す。鍵 `key` を受けるのは、ここだけ
    pub fn pair(&mut self, code: &str, node: &str, name: &str, key: Option<String>) -> Result<(String, String)> {
        const NO: &str = "番号が違うか、期限が切れている。Mac の画面で、番号を出し直す";
        let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_uppercase();
        let Some(p) = self.pairing.as_mut().filter(|p| self.on && Instant::now() < p.until && now_ms() < p.until_ms)
        else {
            self.pairing = None;
            bail!("{NO}");
        };
        if p.hash != hash(&code) {
            p.left -= 1;
            if p.left == 0 {
                self.pairing = None;
            }
            bail!("{NO}");
        }
        // 書けなくても、同じ番号は2度使わせない
        self.pairing = None;
        let token: String = random::<32>()?.iter().map(|b| format!("{b:02x}")).collect();
        let id = loop {
            let id = format!("ph-{}", crate::session::random_base36(6)?);
            if self.devices.iter().all(|(_, d)| d.id != id) {
                break id;
            }
        };
        let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
        self.record(Event::Joined {
            device: Device { id: id.clone(), name, node: node.into(), hash: hash(&token), key },
        })?;
        Ok((token, id))
    }

    /// トークンの端末。登録した端末 `node` からのものでなければ無し(口が入っているかは、別に見る)
    pub fn device(&mut self, token: &str, node: &str) -> Option<Device> {
        let h = hash(token);
        let d = self.devices.iter().map(|(_, d)| d).find(|d| d.hash == h && d.node == node)?.clone();
        self.seen.insert(d.id.clone(), now_ms());
        Some(d)
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        if self.devices.iter().all(|(_, d)| d.id != id) {
            bail!("その端末は登録されていない(もう取り消した)");
        }
        self.close(|| Event::Removed { id: id.into() })
    }

    pub fn answered(&mut self, device: &str, ask: &str) -> Result<()> {
        self.record(Event::Answered { device: device.into(), ask: ask.into() })
    }

    pub fn picked(&mut self, device: &str, ticket: &str) -> Result<()> {
        self.record(Event::Picked { device: device.into(), ticket: ticket.into() })
    }

    /// 端末 `id` に、操作の確かめに使う鍵があるか(登録していなければ無し)
    pub fn has_key(&self, id: &str) -> Option<bool> {
        self.devices.iter().find(|(_, d)| d.id == id).map(|(_, d)| d.key.is_some())
    }

    /// 登録した端末の ID
    pub fn ids(&self) -> Vec<String> {
        self.devices.iter().map(|(_, d)| d.id.clone()).collect()
    }

    pub fn view(&self) -> PhoneView {
        let device = |(at, d): &(u64, Device)| PhoneDevice {
            id: d.id.clone(),
            name: d.name.clone(),
            paired_ms: *at,
            seen_ms: self.seen.get(&d.id).copied(),
            operate: false,
            can_operate: d.key.is_some(),
        };
        PhoneView { on: self.on, devices: self.devices.iter().map(device).collect(), ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-phone-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_code_works_once_and_a_token_only_from_its_device() {
        let d = fresh("once");
        let mut p = Phone::load(&d).unwrap();
        assert!(!p.on() && p.new_pairing("http://x/").is_err(), "既定は切");
        p.switch(true).unwrap();
        let c = p.new_pairing("http://100.64.0.1:1/").unwrap();
        assert_eq!(c.url, format!("garenne://pair?at=100.64.0.1:1&code={}", c.code));
        // 小文字でも、区切って打っても通る
        let typed = format!("{}-{}", &c.code[..4], &c.code[4..]).to_lowercase();
        let token = p.pair(&typed, "n1", "iPhone\n", None).unwrap().0;
        assert!(p.pair(&c.code, "n1", "x", None).is_err(), "同じ番号は2度使えない");
        assert_eq!(p.device(&token, "n1").unwrap().name, "iPhone");
        assert!(p.device(&token, "n2").is_none(), "ほかの端末からは使えない");
        assert!(p.device("", "n1").is_none());

        // 読み直しても残り、番号とトークンはファイルに無い
        let text = std::fs::read_to_string(d.join("phone.jsonl")).unwrap();
        assert!(!text.contains(&token) && !text.contains(&c.code));
        let mut p = Phone::load(&d).unwrap();
        let id = p.device(&token, "n1").unwrap().id;
        assert!(p.on());
        p.remove(&id).unwrap();
        assert!(p.device(&token, "n1").is_none() && p.remove(&id).is_err());
        assert!(Phone::load(&d).unwrap().device(&token, "n1").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_code_dies_by_mistakes_time_and_switching_off() {
        let d = fresh("dies");
        let mut p = Phone::load(&d).unwrap();
        p.switch(true).unwrap();
        let c = p.new_pairing("u").unwrap();
        for _ in 0..PAIR_TRIES {
            assert!(p.pair("AAAAAAAA", "n", "x", None).is_err());
        }
        assert!(p.pair(&c.code, "n", "x", None).is_err(), "間違えすぎた番号");
        let c = p.new_pairing("u").unwrap();
        p.pairing.as_mut().unwrap().until = Instant::now();
        assert!(p.pair(&c.code, "n", "x", None).is_err(), "期限切れ");
        let c = p.new_pairing("u").unwrap();
        p.pairing.as_mut().unwrap().until_ms = now_ms();
        assert!(p.pair(&c.code, "n", "x", None).is_err(), "眠っているあいだに期限切れ");
        let old = p.new_pairing("u").unwrap();
        let new = p.new_pairing("u").unwrap();
        assert!(p.pair(&old.code, "n", "x", None).is_err(), "出し直す前の番号");
        p.cancel_pairing();
        assert!(p.pair(&new.code, "n", "x", None).is_err(), "しまった番号");
        let new = p.new_pairing("u").unwrap();
        p.switch(false).unwrap();
        p.switch(true).unwrap();
        assert!(p.pair(&new.code, "n", "x", None).is_err(), "切る前の番号");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 記録に書けなくても、取り消しと切ることは効く。書けるようになったら書く
    #[test]
    fn closing_works_even_if_the_record_cannot_be_written() {
        let d = fresh("full");
        let mut p = Phone::load(&d).unwrap();
        p.switch(true).unwrap();
        let c = p.new_pairing("u").unwrap();
        let token = p.pair(&c.code, "n", "x", None).unwrap().0;
        let id = p.device(&token, "n").unwrap().id;
        let (file, kept) = (d.join("phone.jsonl"), d.join("kept"));
        std::fs::rename(&file, &kept).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(p.remove(&id).is_err() && p.device(&token, "n").is_none());
        assert!(p.switch(false).is_err() && !p.on());
        assert!(p.switch(true).is_err() && !p.on(), "開く向きは、書けなければ効かない");
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&kept, &file).unwrap();
        p.settle().unwrap();
        let mut p = Phone::load(&d).unwrap();
        assert!(!p.on() && p.device(&token, "n").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// ブラウザの画面のころに入れて登録したものは、切れて、登録も無い。それからアプリで入れたものは残る
    #[test]
    fn what_was_opened_for_the_browser_is_closed() {
        let d = fresh("browser");
        let device = format!(r#"{{"id":"ph-old","name":"x","node":"n","hash":"{}"}}"#, hash("old"));
        let old = [
            r#"{"v":1,"at_ms":1,"t":"on"}"#.to_string(),
            format!(r#"{{"v":1,"at_ms":2,"t":"paired","device":{device}}}"#),
            r#"{"v":1,"at_ms":3,"t":"removed","id":"ph-gone"}"#.into(),
        ];
        assert!(old.iter().all(|l| check_line(l.as_bytes()).is_ok()));
        std::fs::write(d.join("phone.jsonl"), old.join("\n") + "\n").unwrap();
        let mut p = Phone::load(&d).unwrap();
        assert!(!p.on() && p.device("old", "n").is_none() && p.view().devices.is_empty());
        p.switch(true).unwrap();
        let c = p.new_pairing("u").unwrap();
        let token = p.pair(&c.code, "n", "x", None).unwrap().0;
        let mut p = Phone::load(&d).unwrap();
        assert!(p.on() && p.device(&token, "n").is_some() && p.device("old", "n").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 取り消しの行が壊れていても、取り消した端末が戻らない
    #[test]
    fn an_unreadable_record_closes_the_door() {
        let d = fresh("broken");
        let mut p = Phone::load(&d).unwrap();
        p.switch(true).unwrap();
        let c = p.new_pairing("u").unwrap();
        let token = p.pair(&c.code, "n", "x", None).unwrap().0;
        let mut text = std::fs::read_to_string(d.join("phone.jsonl")).unwrap();
        text.push_str("{\"v\":1,\"broken\n");
        std::fs::write(d.join("phone.jsonl"), text).unwrap();
        let mut p = Phone::load(&d).unwrap();
        assert!(!p.on() && p.device(&token, "n").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 前の版の本体は、鍵の付いた登録も読める(読めない行があると、登録を全部捨てる)
    #[test]
    fn an_older_core_still_reads_a_device_with_a_key() {
        #[derive(Deserialize)]
        #[allow(dead_code)]
        struct Old {
            id: String,
            name: String,
            node: String,
            hash: String,
        }
        let d = fresh("key");
        let mut p = Phone::load(&d).unwrap();
        p.switch(true).unwrap();
        let c = p.new_pairing("http://x/").unwrap();
        let (token, id) = p.pair(&c.code, "n1", "x", Some("KEY".into())).unwrap();
        assert_eq!((p.has_key(&id), p.has_key("ph-none")), (Some(true), None));
        let text = std::fs::read_to_string(&p.path).unwrap();
        let line: serde_json::Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(serde_json::from_value::<Old>(line["device"].clone()).unwrap().id, id);
        assert_eq!(Phone::load(&d).unwrap().device(&token, "n1").unwrap().key.as_deref(), Some("KEY"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}

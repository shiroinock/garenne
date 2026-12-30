//! スマホからの操作(ターミナルを見て打つ・立てる・止める)を許すための守り。守ることは docs/SECURITY.md の「操作もできる」。
//!
//! 端末ごとの段は、人が Mac の画面でだけ上げる。操作のつなぎは、つなぐたびに、端末の中の鍵(顔・指紋・パスコードで開く)の署名で確かめ、
//! 触らないまま15分たつと終わる。
//!
//! 段と、始めた・終わったの記録は、登録(`phone.jsonl`)と分けて `operate.jsonl` に置く(行の種類を足すと、前の版の本体が登録を全部
//! 捨てるので)。読めない行があれば、どの端末も「答えるだけ」に戻す。

use crate::store::{append_json, now_ms, read_only};
use anyhow::{Context, Result};
use base64ct::{Base64, Encoding};
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const LINE_VERSION: u32 = 1;
/// 乱数を渡してから、署名が届くまで
pub const PROVE_WITHIN: Duration = Duration::from_secs(30);
/// 触らないまま、操作を続けられる間
pub const IDLE: Duration = Duration::from_secs(15 * 60);
/// 署名する文の頭(ほかの用途の署名と取り違えないように)
const PURPOSE: &str = "garenne-operate-v1";

/// 端末にできること
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// 答える・見る・着手の印を付ける
    Answer,
    /// ターミナルを見て打つ・立てる・止める
    Operate,
}

/// 期限。Mac が眠っているあいだに止まる時計と、人が動かせる時計の、早いほうで切れる
#[derive(Debug, Clone, Copy)]
pub struct Until {
    at: Instant,
    ms: u64,
}

impl Until {
    pub fn after(d: Duration) -> Until {
        Until { at: Instant::now() + d, ms: now_ms() + d.as_millis() as u64 }
    }

    pub fn passed(&self) -> bool {
        Instant::now() >= self.at || now_ms() >= self.ms
    }
}

/// 端末の公開鍵として受け取れるか(P-256 の点。X9.63 の圧縮しない形を base64 にしたもの)
pub fn read_key(key: &str) -> Result<VerifyingKey> {
    let bytes = Base64::decode_vec(key).ok().filter(|b| b.len() == 65 && b[0] == 4);
    bytes.and_then(|b| VerifyingKey::from_sec1_bytes(&b).ok()).context("端末の鍵の形が違う")
}

/// 端末に署名させる文。`at` は、待ち受けている場所(`アドレス:ポート`)
fn message(at: &str, device: &str, nonce: &str) -> String {
    format!("{PURPOSE}\n{at}\n{device}\n{nonce}")
}

/// 1つのつなぎで、1回だけ使う確かめ。確かめると無くなるので、同じつなぎでも2度は使えない
pub struct Challenge {
    nonce: String,
    until: Until,
}

impl Challenge {
    pub fn new(within: Duration) -> Result<Challenge> {
        let nonce = crate::phone::random::<32>()?.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Challenge { nonce, until: Until::after(within) })
    }

    /// 端末に渡す乱数
    pub fn nonce(&self) -> &str {
        &self.nonce
    }

    /// 署名(r と s を並べた 64 バイトの base64)が、`key` の端末 `device` の、`at` へのこのつなぎのものか
    pub fn prove(self, key: &str, at: &str, device: &str, signature: &str) -> Result<(), &'static str> {
        if self.until.passed() {
            return Err("確かめの期限が切れた");
        }
        let sig = Base64::decode_vec(signature).ok().and_then(|b| Signature::from_slice(&b).ok());
        let sig = sig.ok_or("署名の形が違う")?;
        let said = message(at, device, &self.nonce);
        read_key(key).map_err(|_| "端末の鍵の形が違う")?.verify(said.as_bytes(), &sig).map_err(|_| "署名が合わない")
    }
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

/// どれにも、打った中身と画面に出た中身は入れない
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    /// 人が Mac の画面で、操作もできるようにした
    Raised {
        device: String,
    },
    Lowered {
        device: String,
    },
    /// 操作のつなぎが、確かめを通った
    Began {
        device: String,
    },
    Ended {
        device: String,
        why: String,
    },
    /// 操作のつなぎから、セッションのターミナルを開いた
    Opened {
        device: String,
        session: String,
    },
    /// 確かめを通らず、始めなかった
    Refused {
        device: String,
        why: String,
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

/// 端末ごとの段
pub struct Stages {
    path: PathBuf,
    raised: BTreeSet<String>,
    /// もう効かせたが、まだ書けていない行(下げること)
    unsaved: Vec<Line>,
}

impl Stages {
    pub fn load(data_dir: &Path) -> Result<Stages> {
        let mut s = Stages { path: data_dir.join("operate.jsonl"), raised: BTreeSet::new(), unsaved: Vec::new() };
        let buf = read_only(&s.path)?.unwrap_or_default();
        // 途中で切れた最後の行は、下げている途中だったかもしれない。切り詰めずに行を閉じ、読めない行として残す(閉じられなくても、
        // 次に書く行とつながって読めなくなるだけなので、許す側には倒れない)
        if buf.last().is_some_and(|c| *c != b'\n') {
            let end = std::fs::OpenOptions::new().append(true).open(&s.path);
            if let Err(e) = end.and_then(|mut f| std::io::Write::write_all(&mut f, b"\n").and_then(|()| f.sync_data()))
            {
                eprintln!("garenne: {} の終わりが切れていて、直せない: {e}", s.path.display());
            }
        }
        for (i, raw) in buf.split(|&c| c == b'\n').filter(|l| !l.is_empty()).enumerate() {
            match serde_json::from_slice::<Line>(raw) {
                Ok(l) if l.v == LINE_VERSION => s.apply(&l.ev),
                // 下げた行かもしれないので、そこまでに上げたものは捨てる
                _ => {
                    let at = s.path.display();
                    eprintln!("garenne: {at} の {} 行目が読めないので、どの端末も「答えるだけ」に戻す", i + 1);
                    s.raised.clear();
                }
            }
        }
        Ok(s)
    }

    fn apply(&mut self, ev: &Event) {
        match ev {
            Event::Raised { device } => {
                self.raised.insert(device.clone());
            }
            Event::Lowered { device } => {
                self.raised.remove(device);
            }
            Event::Began { .. } | Event::Opened { .. } | Event::Ended { .. } | Event::Refused { .. } => {}
        }
    }

    pub fn of(&self, device: &str) -> Stage {
        if self.raised.contains(device) { Stage::Operate } else { Stage::Answer }
    }

    /// 上げる(書けてから効かせる)
    pub fn raise(&mut self, device: &str) -> Result<()> {
        let done = self.record(Event::Raised { device: device.into() });
        if done.is_err() {
            // 書けなかったと言っても、行がファイルに残ることがある。次に立ち上げたときに許さないように、下げたと書く
            self.lowered(device);
        }
        done
    }

    fn lowered(&mut self, device: &str) {
        let ev = Event::Lowered { device: device.into() };
        self.unsaved.push(Line { v: LINE_VERSION, at_ms: now_ms(), ev });
    }

    /// 下げる。すぐ効く。記録には、このあと `settle` で書く(書くのを待つあいだに、つなぎを切れるように分けてある)
    pub fn forget(&mut self, device: &str) {
        if self.raised.remove(device) {
            self.lowered(device);
        }
    }

    /// 書けていない行があれば、書く
    pub fn settle(&mut self) -> Result<()> {
        while let Some(l) = self.unsaved.first() {
            append_json(&self.path, l)
                .context("いまは効いているが、記録に書けない。書けないまま本体を立て直すと、元に戻る")?;
            self.unsaved.remove(0);
        }
        Ok(())
    }

    /// 書いてから、効かせる
    pub fn record(&mut self, ev: Event) -> Result<()> {
        self.settle()?;
        append_json(&self.path, &Line { v: LINE_VERSION, at_ms: now_ms(), ev: ev.clone() })?;
        self.apply(&ev);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::SigningKey;
    use p256::ecdsa::signature::Signer;

    const AT: &str = "100.64.0.1:47826";

    fn key(n: u8) -> (SigningKey, String) {
        let k = SigningKey::from_slice(&[n; 32]).unwrap();
        let public = Base64::encode_string(k.verifying_key().to_encoded_point(false).as_bytes());
        (k, public)
    }

    fn sign(k: &SigningKey, said: &str) -> Signature {
        k.sign(said.as_bytes())
    }

    fn b64(s: &Signature) -> String {
        Base64::encode_string(&s.to_bytes())
    }

    fn fixed(nonce: &str) -> Challenge {
        Challenge { nonce: nonce.into(), until: Until::after(PROVE_WITHIN) }
    }

    /// アプリの試験にも、同じ値を入れる
    #[test]
    fn what_the_app_signs_is_fixed_to_the_byte() {
        let (k, public) = key(7);
        let nonce = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let said = message(AT, "ph-abc123", nonce);
        assert_eq!(said, format!("garenne-operate-v1\n100.64.0.1:47826\nph-abc123\n{nonce}"));
        // 署名は決まった手順(RFC 6979)で作るので、いつも同じになる
        let sig = sign(&k, &said);
        let low = sig.normalize_s().unwrap_or(sig);
        let high = Signature::from_scalars(low.r().to_bytes(), (-*low.s()).to_bytes()).unwrap();
        assert!(high.normalize_s().is_some());
        assert_eq!(public, "BB4YUy/UdUwC8wQdnHXOszuD/9gax85P6ILMscmLxYlupGwxHE4v9A3ZajZT5uRURdMt/khuztdcepDGoYiBwKM=");
        assert_eq!(
            b64(&low),
            "OigBgRCY3TDNNpHPYFvudQt4wQC+MpFGzjbU36mkdNdl8fUIZpqSLz3KQlbgn4GA6jfyC3FESx3WcC1P0oFk3w=="
        );
        assert_eq!(
            b64(&high),
            "OigBgRCY3TDNNpHPYFvudQt4wQC+MpFGzjbU36mkdNeaDgr2mWVt0cI1vakfYH5+0q8IojXTU2cdSZ1zKeHAcg=="
        );
        // Secure Enclave の署名は、s が大きいほうになることがある
        for s in [low, high] {
            fixed(nonce).prove(&public, AT, "ph-abc123", &b64(&s)).unwrap();
        }
    }

    #[test]
    fn a_signature_is_only_for_its_own_connection() {
        let (k, public) = key(7);
        let c = Challenge::new(PROVE_WITHIN).unwrap();
        let sig = b64(&sign(&k, &message(AT, "ph-a", c.nonce())));
        // 別のつなぎ(乱数が違う)では使えない。同じつなぎで2度使うことは、`prove` が確かめを使い切るので書けない
        let other = Challenge::new(PROVE_WITHIN).unwrap();
        assert_ne!(c.nonce(), other.nonce());
        assert!(other.prove(&public, AT, "ph-a", &sig).is_err());
        // つなぐ先・端末・鍵の、どれが違っても通らない
        let again = || fixed(c.nonce());
        assert!(again().prove(&public, "100.64.0.2:47826", "ph-a", &sig).is_err());
        assert!(again().prove(&public, AT, "ph-b", &sig).is_err());
        assert!(again().prove(&key(8).1, AT, "ph-a", &sig).is_err());
        assert!(again().prove(&public, AT, "ph-a", "").is_err());
        let der = Base64::encode_string(sign(&k, "x").to_der().as_bytes());
        assert!(again().prove(&public, AT, "ph-a", &der).is_err());
        // 期限が切れたら、正しい署名でも通らない(眠っているあいだに進む時計だけが過ぎたときも)
        let late = |until| Challenge { nonce: c.nonce().into(), until };
        let past = Until { at: Instant::now(), ms: u64::MAX };
        assert!(late(past).prove(&public, AT, "ph-a", &sig).is_err());
        let slept = Until { at: Instant::now() + PROVE_WITHIN, ms: now_ms() };
        assert!(late(slept).prove(&public, AT, "ph-a", &sig).is_err());
        c.prove(&public, AT, "ph-a", &sig).unwrap();
    }

    #[test]
    fn only_a_point_on_the_curve_is_a_key() {
        let (k, public) = key(7);
        read_key(&public).unwrap();
        let short = Base64::encode_string(k.verifying_key().to_encoded_point(true).as_bytes());
        let mut off = Base64::decode_vec(&public).unwrap();
        off[64] ^= 1;
        for bad in ["", "x", &short, &Base64::encode_string(&off), &Base64::encode_string(&[4; 65])] {
            assert!(read_key(bad).is_err(), "{bad}");
        }
    }

    fn fresh(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("garenne-operate-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stages_are_kept_and_an_unreadable_record_lowers_everyone() {
        let dir = fresh("stages");
        let mut s = Stages::load(&dir).unwrap();
        assert_eq!(s.of("ph-a"), Stage::Answer);
        s.raise("ph-a").unwrap();
        s.raise("ph-b").unwrap();
        s.forget("ph-b");
        s.settle().unwrap();
        s.record(Event::Began { device: "ph-a".into() }).unwrap();
        let s = Stages::load(&dir).unwrap();
        assert_eq!((s.of("ph-a"), s.of("ph-b")), (Stage::Operate, Stage::Answer));
        // 読めない行(後の版のものも)があれば、上げてあったものを信じない
        for bad in ["{}\n", "{\"v\":2,\"at_ms\":1,\"t\":\"raised\",\"device\":\"ph-a\"}\n"] {
            let mut text = std::fs::read_to_string(&s.path).unwrap();
            text.push_str(bad);
            std::fs::write(&s.path, text).unwrap();
            assert_eq!(Stages::load(&dir).unwrap().of("ph-a"), Stage::Answer);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lowering_works_even_if_it_cannot_be_written_and_raising_does_not() {
        let dir = fresh("full");
        let mut s = Stages::load(&dir).unwrap();
        s.raise("ph-a").unwrap();
        // 書けない場所にする
        let good = std::mem::replace(&mut s.path, dir.join("none/operate.jsonl"));
        assert!(s.raise("ph-b").is_err());
        assert_eq!(s.of("ph-b"), Stage::Answer);
        s.forget("ph-a");
        assert!(s.settle().is_err());
        assert_eq!(s.of("ph-a"), Stage::Answer);
        // 書けるようになったら、下げたことが残る
        s.path = good;
        s.settle().unwrap();
        assert_eq!(Stages::load(&dir).unwrap().of("ph-a"), Stage::Answer);
        // 許せなかったほうにも、下げた行を書く(書けなかったはずの行が、残っているかもしれない)
        let text = std::fs::read_to_string(&s.path).unwrap();
        assert!(text.lines().any(|l| l.contains("lowered") && l.contains("ph-b")), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 下げている途中で落ちて、行が切れていたら、どの端末も許さない。もう一度立ち上げても、戻らない
    #[test]
    fn a_torn_last_line_lowers_everyone_for_good() {
        let dir = fresh("torn");
        let mut s = Stages::load(&dir).unwrap();
        s.raise("ph-a").unwrap();
        let mut text = std::fs::read_to_string(&s.path).unwrap();
        text.push_str(r#"{"v":1,"at_ms":1,"t":"lowered","dev"#);
        std::fs::write(&s.path, text).unwrap();
        for _ in 0..2 {
            assert_eq!(Stages::load(&dir).unwrap().of("ph-a"), Stage::Answer);
        }
        // そのあとで許したものは、残る
        let mut s = Stages::load(&dir).unwrap();
        s.raise("ph-b").unwrap();
        assert_eq!(Stages::load(&dir).unwrap().of("ph-b"), Stage::Operate);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

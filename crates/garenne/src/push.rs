//! iPhone への通知。答え待ちの件数だけを、Apple の通知のサーバー(APNs)に送る。何を渡し、鍵をどう扱うかの約束は `docs/SECURITY.md`。
//!
//! 送るのは、人が次の2つを `$XDG_CONFIG_HOME/garenne/` に置いたときだけ。
//!
//! - `push.toml`:`op = "<1Password の op の場所>"`
//! - `push.env.tpl`:鍵の場所(`GARENNE_APNS_KEY=op://…`・`GARENNE_APNS_KEY_ID=op://…`・`GARENNE_APNS_TEAM_ID=op://…`)
//!
//! 本体は鍵を受け取らない。送るたびに `op run --env-file=push.env.tpl -- garenne push-send` を立て、その子だけが鍵を読んで署名する。
//! 子は署名したら待ち、本体が1台ずつ、登録が残っているのを確かめてから届け先を渡す(鍵を取り出す数秒のあいだに取り消されても、送らない)。

use crate::setup::{DAY, Feature, Rec, Step, made};
use crate::store::now_ms;
use anyhow::{Context, Result, bail};
use base64ct::{Base64UrlUnpadded, Encoding};
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::DecodePrivateKey;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

const KEY: &str = "GARENNE_APNS_KEY";
const KEY_ID: &str = "GARENNE_APNS_KEY_ID";
const TEAM_ID: &str = "GARENNE_APNS_TEAM_ID";
/// 開発用の署名のアプリに送る先(手元で組み立てて入れるアプリは、いつもこちら)
const HOST: &str = "https://api.sandbox.push.apple.com";
/// 試験で、Mac を触っていない長さの代わりに読むファイル(秒)
const FAKE_IDLE: &str = "GARENNE_FAKE_IDLE";
/// 署名を同じにしておく長さ。Apple は、20 分に2回以上作り直すことも、1時間より古いものも断る
const SAME_SIGN: u64 = 30 * 60;
/// これより短いあいだに Mac を触っていれば、鳴らさない
const AWAY: Duration = Duration::from_secs(2 * 60);
/// 子が、鍵を取り出すか、1台に送り終えるのを待つ長さ
const WAIT: Duration = Duration::from_secs(30);
/// 試験で、待つ長さを替える(ミリ秒)
const WAIT_ENV: &str = "GARENNE_PUSH_WAIT_MS";
/// op に付ける指定。公式の説明書(https://www.1password.dev/cli/environment-variables/)に載っているものだけを書く。
/// 1Password のアプリとの連携は使わない(サービスアカウントで読む)。それでも macOS が「ほかのアプリのデータ」を使ってよいかの
/// 窓を出し、op が止まることはある。止め方は説明書に無いので、人が「許可」を押す。返らなければ1回で止める(`Stuck`)
const OP_SETS: &[(&str, &str)] = &[("OP_BIOMETRIC_UNLOCK_ENABLED", "false")];
/// 環境から引き継ぐ、op の変数。ほかの `OP_` で始まるものは渡さない
const OP_KEEPS: &[&str] = &["OP_SERVICE_ACCOUNT_TOKEN"];
/// op が返らなかったので、もう呼ばないという印のファイル(`<データの置き場>/`)
const STOPPED: &str = "push.stopped";

/// 手で作る設定の一覧(`setup.rs`)での名前
pub const SETUP: &str = "push";

/// 人が作るものと、片付ける順。送るのを止めてから、鍵を無効にし、写しを消す
pub fn setup() -> Feature {
    Feature {
        id: SETUP.into(),
        name: "iPhone の通知".into(),
        files: vec!["push.toml".into(), "push.env.tpl".into()],
        data: vec!["push.json".into(), STOPPED.into()],
        made: vec![
            made(
                "apple-key",
                "APNs の鍵",
                "Apple の開発者サイトの Keys",
                "鍵を開いて Revoke を押す(戻せない。ほかで使っていないかを、先に確かめる)。",
            ),
            made("1password", "鍵を入れたアイテム", "1Password", "鍵を無効にしたあとで、アイテムを消す。"),
            made(
                "op",
                "`op` を呼ぶスクリプトと、サービスアカウントのトークン",
                "設定に書いた場所と、トークンの置き場(キーチェーンなど)",
                "通知のためだけに作ったものなら、1Password のサイトでサービスアカウントを消し、トークンとスクリプトも消す。ほかでも使っているなら、そのままでよい。",
            ),
            made(
                "p8",
                "落とした鍵のファイル(.p8)",
                "落とした Mac の「ダウンロード」など",
                "残っていれば、ゴミ箱に入れて空にする。",
            ),
            made(
                "iphone",
                "通知の許し",
                "iPhone の「設定」→「通知」",
                "このアプリの通知を切る(アプリを消したなら、要らない)。",
            ),
            made(
                "app-id",
                "アプリの ID の Push Notifications",
                "Apple の開発者サイトの Identifiers",
                "アプリも使わなくなるなら、外すか、アプリの ID ごと消す。アプリを使い続けるなら、そのままでよい(外しても、Xcode が足し直す)。",
            ),
        ],
        by_hand: None,
    }
}

/// 設定に書いてある、`op` のスクリプトと、1Password のアイテムの場所。値を書き間違えて入れていることもあるので、`op://` で始まる
/// ものだけを、アイテムの名前まで返す
pub fn places(text: &str) -> Vec<String> {
    let mut out: Vec<String> =
        toml::from_str::<File>(text).into_iter().map(|f| f.op).filter(|p| crate::setup::is_path(p)).collect();
    for l in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
        let v = l.split_once('=').map(|(_, v)| v.trim().trim_matches('"')).unwrap_or_default();
        let item: Vec<&str> = v.strip_prefix("op://").unwrap_or_default().split('/').take(2).collect();
        if let [vault, item] = item[..] {
            out.push(format!("op://{vault}/{item}"));
        }
    }
    out.dedup();
    out
}

/// 用意の手順(`docs/setup/push.md` に書き出す)
pub const STEPS: &[Step] = &[
    Step {
        makes: &["app-id"],
        how: "iPhone をつなぎ、Xcode の ▶ で、アプリを入れる。アプリの ID と、その Push Notifications は、Xcode が自動で作る(先に Apple のサイトを開いても、まだ無い)。",
    },
    Step { makes: &["iphone"], how: "アプリを開いて Mac に登録し、通知を許す。" },
    Step {
        makes: &["apple-key", "p8"],
        how: "Apple の開発者サイトの Keys で、APNs の鍵(Sandbox、このアプリだけ)を作り、鍵のファイル(`.p8`)を落とす。落とせるのは1回だけ。",
    },
    Step { makes: &["1password"], how: "1Password に、鍵のファイルと、鍵の ID・Team ID を入れる。" },
    Step {
        makes: &["push.env.tpl"],
        how: "`~/.config/garenne/push.env.tpl` に、鍵の場所を書く。値そのものを書くと断る。

```sh
GARENNE_APNS_KEY=op://<ボルト>/<アイテム>/key.p8
GARENNE_APNS_KEY_ID=op://<ボルト>/<アイテム>/key_id
GARENNE_APNS_TEAM_ID=op://<ボルト>/<アイテム>/team_id
```",
    },
    Step {
        makes: &["op"],
        how: "1Password の `op` を、確かめを出さずにサービスアカウントで動かすスクリプトを用意する(もうあれば、それを使う)。トークンをキーチェーンなどから取り出して、本物の `op` に渡す。シェルの環境にだけ入れても、もう動いている本体には渡らない。人のサインインは使わない。",
    },
    Step {
        makes: &["push.toml"],
        how: "`~/.config/garenne/push.toml` に、そのスクリプトの場所を書く。

```toml
op = \"/opt/bin/op\"
```",
    },
    Step {
        makes: &[],
        how: "`garenne push-check` で、鍵を読めて署名できるかを確かめる(何も送らない)。通ったら、落とした `.p8` は、ゴミ箱に入れて空にしてよい。",
    },
];

/// 設定はあるのに、通知を使っていないわけ
pub fn unused(data_dir: &Path, r: &Rec, now: u64) -> Option<String> {
    let old = |t: u64, days: u64| now.saturating_sub(t) >= days * DAY;
    if crate::phone::devices(data_dir) == Some(0) {
        return Some("登録したスマホが1台も無い".into());
    }
    // 1度しくじっただけなら言わない(つながらなかっただけのことがある)。もう呼ばないと決めたあとは、やり直さないので、日がたったかで見る
    if r.bad_ms.is_some_and(|(first, last)| last - first >= DAY || (old(first, 1) && stopped(data_dir).is_some())) {
        return Some("鍵を読めないまま、1日たった".into());
    }
    old(r.used_ms.unwrap_or(r.first_ms), 30).then(|| "30 日のあいだ、1通も送っていない".into())
}

/// 鍵を読めたかを、使っているかの記録に残す(読めないほうは、数秒おきに来るので、1時間に1度だけ書く)
pub fn note_key(data_dir: &Path, ok: bool) {
    crate::setup::note(data_dir, SETUP, |r| {
        let now = now_ms();
        r.bad_ms = match r.bad_ms {
            _ if ok => None,
            None => Some((now, now)),
            Some((first, last)) if now.saturating_sub(last) >= 3600 * 1000 => Some((first, now)),
            same => same,
        };
    });
}

/// 端末ごとの、通知の届け先
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, schemars::JsonSchema)]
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

/// 1台に、何を伝え終えたか
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default, schemars::JsonSchema)]
pub struct Told {
    /// アイコンの数字
    pub count: u32,
    /// いまの答え待ちについて、もう鳴らした
    pub rang: bool,
    /// 出したままの通知に書いてある件数(0 なら、出ていない)。前の版の本体が書いた行には無い。前の版の通知は、置き換える名前が
    /// 付いていないので、書き替えようとせず、アプリを開くか 0 件になるのに任せる
    #[serde(default)]
    pub shown: u32,
}

/// 1回の知らせ
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Note {
    pub count: u32,
    pub act: Act,
}

/// 通知をどうするか。どれも、アイコンの数字は `Note::count` に替える
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    /// 音と一緒に出す(前のものがあれば、置き換える)
    Ring,
    /// 出ている通知の件数を、鳴らさずに書き替える
    Replace,
    /// 出ている通知を消す
    Clear,
    /// 通知は出ていないので、数字だけ
    Badge,
}

impl Told {
    /// 答え待ちが `count` 件のいま、知らせるもの。決めるのは、件数・人が Mac から離れているか・この端末に伝え終えたことだけ。
    /// 0 件から増えたら1回だけ鳴らす。Mac を触っているあいだは鳴らさず、離れたときにまだ残っていれば鳴らす
    pub fn next(self, count: u32, away: bool) -> Option<Note> {
        let act = match count {
            0 if self.count == 0 && self.shown == 0 => return None,
            // 出ていないつもりでも、残っていることがある(開いたが、片付ける前に閉じた、など)
            0 => Act::Clear,
            _ if !self.rang && away => Act::Ring,
            _ if self.shown > 0 && self.shown != count => Act::Replace,
            _ if self.count != count => Act::Badge,
            _ => return None,
        };
        Some(Note { count, act })
    }

    pub fn after(self, n: Note) -> Told {
        Told {
            count: n.count,
            rang: n.count > 0 && (self.rang || n.act == Act::Ring),
            shown: match n.act {
                Act::Ring | Act::Replace => n.count,
                Act::Clear => 0,
                Act::Badge => self.shown,
            },
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, schemars::JsonSchema)]
struct Entry {
    to: Address,
    #[serde(default)]
    told: Told,
}

/// 届け先と、伝え終えたこと。`<データの置き場>/push.json`(0600)。登録の記録(`phone.jsonl`)に足すと、前の版の本体が
/// 読めない行とみなして登録をぜんぶ捨てるので、分ける
#[derive(Serialize, Deserialize, Default, schemars::JsonSchema)]
pub struct Push {
    #[serde(skip)]
    path: PathBuf,
    #[serde(default)]
    devices: BTreeMap<String, Entry>,
    /// 最後に見た、答えを待っている質問
    #[serde(default)]
    open: Vec<String>,
    /// 書けていない変更がある
    #[serde(skip)]
    unsaved: bool,
}

/// ファイルの形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Push>(0)
}

impl Push {
    /// 壊れていれば、空から始める(アプリが開かれるたびに届け直すので、戻る)
    pub fn load(data_dir: &Path) -> Push {
        let path = data_dir.join("push.json");
        let mut p: Push = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        p.devices.retain(|_, e| e.to.check().is_ok());
        Push { path, ..p }
    }

    fn save(&mut self) -> Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        self.unsaved = true;
        let tmp = self.path.with_extension("json.tmp");
        let _ = crate::discard::file(&tmp);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(&serde_json::to_vec(self)?)?;
        f.sync_all()?;
        crate::discard::swap(&tmp, &self.path).context("通知の届け先を書けない")?;
        self.unsaved = false;
        Ok(())
    }

    /// 書けていない変更があれば、書く
    pub fn settle(&mut self) -> Result<()> {
        if self.unsaved { self.save() } else { Ok(()) }
    }

    /// 端末の届け先を替える(None なら、もう送らない)。書けなくても、いまは効く
    pub fn set(&mut self, device: &str, to: Option<Address>) -> Result<()> {
        if let Some(a) = &to {
            a.check()?;
        }
        if self.devices.get(device).map(|e| &e.to) == to.as_ref() {
            return self.settle();
        }
        match to {
            Some(to) => {
                // 同じ iPhone を登録し直したら、前の登録のほうへは送らない。番号が変わっただけなら、鳴らし直さない
                self.devices.retain(|_, old| old.to.token != to.token);
                let told = self.devices.get(device).map(|e| e.told).unwrap_or_default();
                self.devices.insert(device.into(), Entry { to, told });
            }
            None => {
                self.devices.remove(device);
            }
        }
        self.save()
    }

    /// Apple に、もう使えないと言われた届け先を捨てる(そのあいだに届け直されたものは残す)
    pub fn gone(&mut self, device: &str, to: &Address) -> Result<()> {
        if self.devices.get(device).is_some_and(|e| e.to == *to) { self.set(device, None) } else { Ok(()) }
    }

    /// 登録の残っていない端末の届け先を捨てる。残りがあるか
    pub fn keep(&mut self, alive: &[String]) -> Result<bool> {
        let before = self.devices.len();
        self.devices.retain(|id, _| alive.contains(id));
        if self.devices.len() != before {
            self.save()?
        } else {
            self.settle()?
        }
        Ok(!self.devices.is_empty())
    }

    /// いま答えを待っている質問を見る。1つも無いか、前に見たものが1つも残っていなければ(そのあいだに 0 件になった)、次は
    /// 鳴らす。0 件を伝え終えたかとは関係ない(途切れずに全部入れ替わったときも鳴るが、鳴らし損ねるよりよい)
    pub fn see(&mut self, open: Vec<String>) -> Result<()> {
        if open == self.open {
            return Ok(());
        }
        if !open.iter().any(|a| self.open.contains(a)) {
            self.devices.values_mut().for_each(|e| e.told.rang = false);
        }
        self.open = open;
        self.save()
    }

    /// アプリが一覧を読んだ。開くと通知は片付くので、出ていないことにする(片付けたものを、件数を書き替えるときに出し直さない)
    pub fn opened(&mut self, device: &str) -> Result<()> {
        match self.devices.get_mut(device) {
            Some(e) if e.told.shown > 0 => e.told.shown = 0,
            _ => return Ok(()),
        }
        self.save()
    }

    /// 知らせるものがある端末。`away` は、鳴らすものがあるときだけ聞く
    pub fn due(&self, away: impl FnOnce() -> bool) -> Vec<(String, Note)> {
        let count = self.open.len() as u32;
        let away =
            self.devices.values().any(|e| e.told.next(count, true).is_some_and(|n| n.act == Act::Ring)) && away();
        self.devices.iter().filter_map(|(id, e)| Some((id.clone(), e.told.next(count, away)?))).collect()
    }

    /// 送り始める。鳴らすものは、送る前に、伝えたと書く(送っている途中で本体が替わっても、2度鳴らさない)。ほかは、何度送っても
    /// 同じなので、送り終えてから `done` で書く。返すのは、届け先と、前の様子
    pub fn begin(&mut self, device: &str, n: Note) -> Result<Option<(Address, Told)>> {
        let Some(e) = self.devices.get_mut(device) else { return Ok(None) };
        let (to, old) = (e.to.clone(), e.told);
        if n.act == Act::Ring {
            e.told = old.after(n);
            if let Err(e) = self.save() {
                self.undo(device, old, n);
                return Err(e);
            }
        }
        Ok(Some((to, old)))
    }

    /// 送り終えた
    pub fn done(&mut self, device: &str, n: Note) -> Result<()> {
        match self.devices.get_mut(device) {
            Some(e) if n.act != Act::Ring => e.told = e.told.after(n),
            _ => return Ok(()),
        }
        self.save()
    }

    /// 送れなかった。鳴らすものは、鳴らしていないことに戻す(送るあいだに、開いて片付けたことや、質問が替わったことは、そのまま)
    pub fn undo(&mut self, device: &str, old: Told, n: Note) {
        let after = old.after(n);
        let Some(e) = self.devices.get_mut(device).filter(|_| n.act == Act::Ring) else { return };
        if (e.told.count, e.told.rang) == (after.count, after.rang) {
            let shown = if e.told.shown == after.shown { old.shown } else { e.told.shown };
            e.told = Told { shown, ..old };
            let _ = self.save();
        }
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
        // 鍵を書き間違えて入れていることもあるので、わけに中身を写さない
        let Ok(File { op }) = toml::from_str(&text) else {
            bail!("push.toml の形が違う(`op = \"<op の場所>\"` の1行だけを書く)");
        };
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

    /// 子を立て、鍵を読んで署名できるまで待つ。鍵が入りうるので、子のエラーの文は写さない
    pub fn open(&self) -> Result<Sender> {
        let mut c = Command::new(&self.op);
        // 伏せ字にする働きは、出力を溜めることがあるので切る(子は、答えのほかに何も書かない)
        c.args(["run", "--no-masking"]).arg(format!("--env-file={}", self.env.display())).arg("--");
        c.arg(std::env::current_exe()?).arg("push-send");
        // 引き継いだ環境の指定も、決めたもののほかは渡さない
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("OP_") && !OP_KEEPS.iter().any(|n| k == *n) {
                c.env_remove(k);
            }
        }
        c.envs(OP_SETS.iter().copied());
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        let mut child = c.spawn().with_context(|| format!("{} を立てられない", self.op.display()))?;
        let stdin = child.stdin.take();
        let out = child.stdout.take().context("子の出力が無い")?;
        let (tx, answers) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let lines = std::io::BufReader::new(out).lines().map_while(|l| l.ok());
            for a in lines.filter_map(|l| serde_json::from_str::<Answer>(&l).ok()) {
                if tx.send(a).is_err() {
                    break;
                }
            }
        });
        let s = Sender { child, stdin, answers };
        let ready = match s.answers.recv_timeout(wait()) {
            Ok(a) => a,
            Err(RecvTimeoutError::Timeout) => bail!(Stuck),
            Err(RecvTimeoutError::Disconnected) => bail!(
                "通知の鍵を取り出せない。op がサービスアカウントで読めるか(人のサインインは使わない)と、push.env.tpl の op:// の場所を見直す"
            ),
        };
        match ready.why {
            None => Ok(s),
            Some(why) => bail!("{why}"),
        }
    }
}

/// op が返らない。人の画面に、許可を求める窓が出ているかもしれない
#[derive(Debug)]
pub struct Stuck;

impl std::fmt::Display for Stuck {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let s = wait().as_secs();
        write!(
            f,
            "1Password の op が {s} 秒たっても返らない。人の画面に、許可を求める macOS の窓が出ているかもしれない"
        )
    }
}

impl std::error::Error for Stuck {}

fn wait() -> Duration {
    std::env::var(WAIT_ENV).ok().and_then(|v| v.parse().ok()).map_or(WAIT, Duration::from_millis)
}

/// op を呼ぶ前に書き、返ったら消す印(`push.stopped`)。残っていれば、返らなかったか、呼んでいるあいだに本体が落ちたので、
/// もう呼ばない(呼び直すたびに、人の画面に窓を出しうる)。中身は、窓口に知らせ終えたか
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stop {
    /// 窓口に、まだ知らせていない
    Untold,
    Told,
}

pub fn stopped(data_dir: &Path) -> Option<Stop> {
    match std::fs::read_to_string(data_dir.join(STOPPED)) {
        Ok(t) if t.trim() == "told" => Some(Stop::Told),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        _ => Some(Stop::Untold),
    }
}

/// 印を書く(None なら消す)。書けなければ、op を呼ばない
pub fn mark(data_dir: &Path, to: Option<Stop>) -> Result<()> {
    let p = data_dir.join(STOPPED);
    let done = match to {
        Some(Stop::Untold) => std::fs::write(&p, "untold\n"),
        Some(Stop::Told) => std::fs::write(&p, "told\n"),
        None => crate::discard::file(&p).or_else(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(e),
        }),
    };
    done.context("通知の op を呼んでいる印を書けない")
}

/// `garenne push-check`:鍵を読めて、署名できるかだけを確かめる(何も送らない)。通れば、やめていた通知を始め直す
pub fn check(data_dir: &Path) -> Result<&'static str> {
    let Some(s) = Settings::load()? else { return Ok("通知は使わない(設定の push.toml が無い)") };
    drop(s.open()?);
    note_key(data_dir, true);
    let was = stopped(data_dir).is_some();
    mark(data_dir, None)?;
    Ok(if was {
        "通知の鍵を読めて、署名もできる(何も送っていない)。止めていた通知を、始め直す"
    } else {
        "通知の鍵を読めて、署名もできる(何も送っていない)"
    })
}

/// 鍵を読み終えて、届け先を待っている子
pub struct Sender {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    answers: std::sync::mpsc::Receiver<Answer>,
}

impl Sender {
    /// 1台に送り終えた答えを待つ
    pub fn answer(&mut self) -> Result<Answer> {
        self.answers.recv_timeout(wait()).context("通知を送る子が答えない")
    }

    /// 1台分を頼む(答えは待たない)
    pub fn give(&mut self, note: Note, to: &Address) -> Result<()> {
        let line = serde_json::to_string(&Job { note, to: to.clone() })? + "\n";
        self.stdin.as_mut().context("子の入力が無い")?.write_all(line.as_bytes())?;
        Ok(())
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        // 入力を閉じると、子は終わる
        self.stdin = None;
        for _ in 0..40 {
            if !matches!(self.child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        unsafe { libc::killpg(self.child.id() as i32, libc::SIGKILL) };
        let _ = self.child.wait();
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
    note: Note,
    to: Address,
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

/// `garenne push-send`:`op run` の中で鍵を読んで署名し、標準入力で1行に1台ずつ届け先を受けて送る。答えは標準出力に1行ずつ
/// (最初の1行は、署名できたか)。鍵・署名・通知の番号は、何にも書かない
pub fn send_main() {
    let say = |a: &Answer| println!("{}", serde_json::to_string(a).unwrap_or_default());
    let sign = || {
        let secret =
            |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty()).with_context(|| format!("{k} が空"));
        bearer(&secret(KEY)?, secret(KEY_ID)?.trim(), secret(TEAM_ID)?.trim(), now_ms() / 1000)
    };
    let sign = match sign() {
        Ok(s) => s,
        Err(e) => return say(&Answer::failed(format!("{e:#}"))),
    };
    say(&Answer { gone: false, why: None });
    for l in std::io::stdin().lines().map_while(|l| l.ok()) {
        let sent = match serde_json::from_str::<Job>(&l) {
            Ok(j) => post(&sign, j.note, &j.to),
            Err(_) => Err(anyhow::anyhow!("頼みの形が違う")),
        };
        say(&sent.unwrap_or_else(|e| Answer::failed(format!("{e:#}"))));
    }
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

/// Apple に渡す中身。件数のほかは、いつも同じ文と印(docs/SECURITY.md)
fn payload(n: Note) -> String {
    let mut aps = serde_json::json!({ "badge": n.count });
    if matches!(n.act, Act::Ring | Act::Replace) {
        aps["alert"] = serde_json::json!({ "title": "garenne", "body": format!("答え待ちが {} 件", n.count) });
    }
    match n.act {
        Act::Ring => aps["sound"] = "default".into(),
        Act::Replace => aps["interruption-level"] = "passive".into(),
        // アプリを裏で起こす。出ている通知は、アプリにしか消せない
        Act::Clear => aps["content-available"] = 1.into(),
        Act::Badge => {}
    }
    serde_json::json!({ "aps": aps }).to_string()
}

/// 通知の出し方のヘッダー。出すものはどれも同じ名前にして、前のものを置き換える
fn headers(n: Note) -> Vec<String> {
    let (priority, hours) = if n.act == Act::Badge { (5, 1) } else { (10, 12) };
    let mut h =
        vec![format!("apns-priority: {priority}"), format!("apns-expiration: {}", now_ms() / 1000 + hours * 3600)];
    if matches!(n.act, Act::Ring | Act::Replace) {
        h.push("apns-collapse-id: waiting".into());
    }
    h
}

fn post(sign: &str, note: Note, to: &Address) -> Result<Answer> {
    to.check()?;
    let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
    let mut conf =
        format!("url = {}\ndata = {}\n", quoted(&format!("{HOST}/3/device/{}", to.token)), quoted(&payload(note)));
    let fixed =
        [format!("authorization: bearer {sign}"), "apns-push-type: alert".into(), format!("apns-topic: {}", to.topic)];
    for h in fixed.into_iter().chain(headers(note)) {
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

    fn note(count: u32, act: Act) -> Option<Note> {
        Some(Note { count, act })
    }

    #[test]
    fn it_rings_once_until_everything_is_answered() {
        use Act::*;
        let mut t = Told::default();
        let mut go = |count, away| {
            let n = t.next(count, away);
            t = n.map_or(t, |n| t.after(n));
            n
        };
        assert_eq!(go(0, true), None);
        assert_eq!(go(1, true), note(1, Ring));
        assert_eq!(go(1, true), None);
        assert_eq!(go(3, true), note(3, Replace), "続けて増えたら、鳴らさずに書き替える");
        assert_eq!(go(1, true), note(1, Replace), "減っても、古い件数を残さない");
        assert_eq!(go(0, true), note(0, Clear), "全部済んだら、通知を消す");
        assert_eq!(go(0, true), None);
        // Mac を触っているあいだは鳴らさず、離れたときに残っていれば鳴らす
        assert_eq!(go(2, false), note(2, Badge));
        assert_eq!(go(2, false), None);
        assert_eq!(go(2, true), note(2, Ring));
        assert_eq!(go(2, true), None);
        assert_eq!(go(3, false), note(3, Replace), "Mac を触っていても、出ている件数は合わせる");
        assert_eq!(go(0, false), note(0, Clear));
        // 触っているあいだに答え終われば、通知は1度も出ない
        assert_eq!(go(1, false), note(1, Badge));
        assert_eq!(go(0, true), note(0, Clear));
    }

    /// 決まりの表と、全部の場合を突き合わせる
    #[test]
    fn every_case_is_decided_by_the_state() {
        use Act::*;
        for bits in 0..(3 * 3 * 3 * 4) {
            let (count, was, shown) = (bits % 3, bits / 3 % 3, bits / 9 % 3);
            let (rang, away) = (bits / 27 % 2 == 1, bits / 54 == 1);
            let got = Told { count: was, rang, shown }.next(count, away).map(|n| n.act);
            let want = match (count > 0, shown > 0) {
                (false, _) => (was > 0 || shown > 0).then_some(Clear),
                (true, _) if away && !rang => Some(Ring),
                (true, true) if shown != count => Some(Replace),
                (true, _) => (was != count).then_some(Badge),
            };
            assert_eq!(got, want, "件数 {count}・前の数字 {was}・出ている {shown}・鳴らした {rang}・離れている {away}");
            // 伝えたあとは、もう伝えることが無く、出ている通知の件数は、いまの件数と同じ
            let told = Told { count: was, rang, shown };
            let after = told.next(count, away).map_or(told, |n| told.after(n));
            assert_eq!(after.next(count, away), None);
            assert!(after.count == count && (after.shown == 0 || after.shown == count));
        }
    }

    #[test]
    fn a_new_question_rings_even_if_zero_was_not_told() {
        let d = std::env::temp_dir().join(format!("garenne-push-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let to = |t: &str| Some(Address { token: t.into(), topic: "x".into() });
        let see = |p: &mut Push, ids: &[&str]| p.see(ids.iter().map(|s| s.to_string()).collect()).unwrap();
        let mut p = Push::load(&d);
        p.set("a", to("aa")).unwrap();
        p.set("b", to("bb")).unwrap();
        see(&mut p, &["1"]);
        let ring = Note { count: 1, act: Act::Ring };
        assert_eq!(p.due(|| true), [("a".to_string(), ring), ("b".into(), ring)]);
        p.begin("a", ring).unwrap().unwrap();
        let (_, old) = p.begin("b", ring).unwrap().unwrap();
        // 送れなかったほうだけを、また送る。送る途中で本体が替わっても、鳴らしたものは鳴らし直さない
        p.undo("b", old, ring);
        let mut p = Push::load(&d);
        assert_eq!(p.due(|| true), [("b".to_string(), ring)]);
        p.begin("b", ring).unwrap();
        // 番号が変わっただけでは鳴らない
        p.set("a", to("ac")).unwrap();
        assert!(p.due(|| panic!("鳴らすものが無ければ、Mac の様子を見ない")).is_empty());
        see(&mut p, &["1", "2"]);
        assert!(p.due(|| true).iter().all(|(_, n)| n.act == Act::Replace));
        see(&mut p, &["2"]);
        assert!(p.due(|| true).is_empty());
        // 見るあいだに全部入れ替わったか、0 件を伝え損ねた
        see(&mut p, &["3"]);
        assert_eq!(p.due(|| true).len(), 2);
        assert!(p.due(|| true).iter().all(|(_, n)| n.act == Act::Ring) && p.due(|| false).is_empty());
        // アプリを開いて通知が片付いた端末には、件数を書き替えるために出し直さない
        p.begin("a", ring).unwrap();
        p.begin("b", ring).unwrap();
        p.opened("a").unwrap();
        see(&mut p, &["3", "4"]);
        let two = |act| Note { count: 2, act };
        assert_eq!(p.due(|| true), [("a".to_string(), two(Act::Badge)), ("b".into(), two(Act::Replace))]);
        // 送っている途中で、別の端末のことを書いてから本体が落ちても、立ち上がってから送り直す
        p.begin("b", two(Act::Replace)).unwrap();
        p.done("a", two(Act::Badge)).unwrap();
        assert_eq!(Push::load(&d).due(|| true), [("b".to_string(), two(Act::Replace))]);
        p.done("b", two(Act::Replace)).unwrap();
        assert!(Push::load(&d).due(|| true).is_empty());
        // 鳴らすのに失敗したら、そのあいだに開いて片付けていても、また鳴らす
        see(&mut p, &["5", "6"]);
        let (_, old) = p.begin("b", two(Act::Ring)).unwrap().unwrap();
        p.opened("b").unwrap();
        p.undo("b", old, two(Act::Ring));
        assert_eq!(p.devices["b"].told, Told { count: 2, rang: false, shown: 0 });
        // 前の版が鳴らしたものは、書き替えようとしない(置き換わらずに、2つ並ぶ)
        let old = std::fs::read_to_string(d.join("push.json"))
            .unwrap()
            .replace(",\"shown\":2", "")
            .replace(",\"shown\":0", "");
        assert!(!old.contains("shown"));
        std::fs::write(d.join("push.json"), old).unwrap();
        assert!(Push::load(&d).devices.values().all(|e| e.told.shown == 0));
        see(&mut p, &[]);
        assert!(p.keep(&["a".into()]).unwrap() && p.devices.len() == 1);
        assert!(!p.keep(&[]).unwrap());

        // 書けなくても取り消しは効き、書けるようになったら、同じ頼みで書く
        p.set("a", to("aa")).unwrap();
        let file = d.join("push.json");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir_all(file.join("x")).unwrap();
        assert!(p.set("a", None).is_err() && p.set("a", None).is_err() && p.devices.is_empty());
        std::fs::remove_dir_all(&file).unwrap();
        p.set("a", None).unwrap();
        assert!(Push::load(&d).devices.is_empty() && file.exists());
        let _ = std::fs::remove_dir_all(&d);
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
        let v = |count, act| serde_json::from_str::<serde_json::Value>(&payload(Note { count, act })).unwrap();
        let alert = serde_json::json!({ "title": "garenne", "body": "答え待ちが 3 件" });
        // Apple に渡すものは、これで全部
        for (n, aps) in [
            ((3, Act::Badge), serde_json::json!({ "badge": 3 })),
            ((3, Act::Ring), serde_json::json!({ "badge": 3, "alert": alert, "sound": "default" })),
            ((3, Act::Replace), serde_json::json!({ "badge": 3, "alert": alert, "interruption-level": "passive" })),
            ((0, Act::Clear), serde_json::json!({ "badge": 0, "content-available": 1 })),
        ] {
            assert_eq!(v(n.0, n.1), serde_json::json!({ "aps": aps }));
        }
        let same = |act| headers(Note { count: 3, act }).iter().any(|h| h == "apns-collapse-id: waiting");
        assert!(same(Act::Ring) && same(Act::Replace) && !same(Act::Clear) && !same(Act::Badge));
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
    fn only_places_are_remembered() {
        // 鍵の形の文字は、そのまま書かない(別の Mac に送る前の見張りが、このファイルを止める)
        let t = format!(
            "{}-----{} PRIVATE KEY-----\n",
            "# op://x/y/z\nGARENNE_APNS_KEY=op://v/i/key.p8\nGARENNE_APNS_KEY_ID=\"op://v/i/key_id\"\nGARENNE_APNS_TEAM_ID=TEAM123456\n",
            "BEGIN"
        );
        assert_eq!(places(&t), ["op://v/i"]);
        assert_eq!(places("op = \"~/bin/op\"\n"), ["~/bin/op"]);
        assert!(places("op = \"ops_himitsu\"\n").is_empty(), "書き間違えたトークンを、場所として控えない");
        assert!(places("op = \"~/bin/op\"\nkey = \"himitsu\"\n").is_empty() && places("himitsu").is_empty());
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

//! 実行先:列に入る処理(検査・組み立て・試し)と、看板の仕事を、どこで動かすか。
//!
//! どんな実行先があるかは、使う人が `$XDG_CONFIG_HOME/garenne/places.toml` に書く。コードが知っているのは、つなぎ方の種類と、
//! 比べる言葉だけ。ファイルが無ければ、この機械(`here`)だけで、分けない。
//!
//! 突き合わせは、外に触らない計算だけで、同じ入力なら同じ答えになる。満たすと**分かっている**先だけを候補にし、書いていない・
//! 調べられないものは、満たさないとみなす。満たす先が無ければ、わけを返して待つ(要ることを勝手に緩めない)。

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// この機械の名前。設定に書かなくても、いつもある
pub const HERE: &str = "here";

/// 比べ方
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    /// 有るか無いか
    Has,
    /// 同じ
    Same,
    /// 版が同じか、それより新しい
    AtLeast,
    /// 渡してよいデータ:`public`(公開だけ)か `private`(非公開も)
    Data,
}

/// `data` の値
const DATA: [&str; 2] = ["public", "private"];

/// 言葉の一覧(名前・比べ方・人に見せる名前)。ほかに、道具の版を `tool.<名前>` で書ける
const WORDS: [(&str, How, &str); 7] = [
    ("os", How::Same, "OS"),
    ("arch", How::Same, "CPU の種類"),
    ("xcode", How::AtLeast, "Xcode"),
    ("display", How::Has, "画面"),
    ("build", How::Has, "新しい実行ファイルを作って動かすこと"),
    ("human-files", How::Has, "人のファイルや秘密に触れること"),
    ("data", How::Data, "渡してよいデータ"),
];

/// 読める書き方の全部([`crate::records`] が、前の版が読めるかを比べる)。比べ方や値を変えても、違いに出る
fn grammar() -> Vec<String> {
    let line = |name: &str, how: How| match how {
        How::Has => name.to_string(),
        How::Same => format!("{name} = 値"),
        How::AtLeast => format!("{name} >= 版"),
        How::Data => format!("{name} = {}", DATA.join("・")),
    };
    WORDS.iter().map(|(w, how, _)| line(w, *how)).chain([line("tool.<名前>", How::AtLeast)]).collect()
}

fn word(name: &str) -> Result<(How, String)> {
    if let Some((_, how, label)) = WORDS.iter().find(|(w, ..)| *w == name) {
        return Ok((*how, label.to_string()));
    }
    match name.strip_prefix("tool.") {
        Some(t) if !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+.".contains(&b)) => {
            Ok((How::AtLeast, t.into()))
        }
        _ => bail!("知らない言葉: {}", crate::visible_line(name)),
    }
}

/// `27.3` のような版
fn version(s: &str) -> Option<Vec<u64>> {
    let v: Vec<u64> = s.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    // 終わりの 0 は、あっても無くても同じ版
    let end = v.iter().rposition(|n| *n != 0).map_or(0, |i| i + 1);
    Some(v[..end].to_vec())
}

/// 分かっていること・決めたこと(言葉 → 値。有るか無いかの言葉の値は `true` か `false`)
pub type Facts = BTreeMap<String, String>;

/// 要ること1つ。文字では `display`・`os = macos`・`xcode >= 27` と書く
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema)]
#[serde(try_from = "String", into = "String")]
#[schemars(extend("x-words" = grammar()))]
pub struct Need {
    pub(crate) word: String,
    pub(crate) value: String,
}

impl std::str::FromStr for Need {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Need> {
        let (name, sign, value) =
            match s.split_once(">=").map(|x| (x, ">=")).or_else(|| s.split_once('=').map(|x| (x, "="))) {
                Some(((w, v), sign)) => (w.trim(), sign, v.trim().trim_matches('"')),
                None => (s.trim(), "", "true"),
            };
        let (how, _) = word(name)?;
        let fits = match how {
            How::Has => sign.is_empty(),
            How::Same => sign == "=" && !value.is_empty(),
            How::AtLeast => sign == ">=" && version(value).is_some(),
            How::Data => sign == "=" && DATA.contains(&value),
        };
        if !fits {
            bail!("要ることの書き方が違う: {}", crate::visible_line(s));
        }
        Ok(Need { word: name.into(), value: value.into() })
    }
}

impl TryFrom<String> for Need {
    type Error = anyhow::Error;

    fn try_from(s: String) -> Result<Need> {
        s.parse()
    }
}

impl From<Need> for String {
    fn from(n: Need) -> String {
        n.to_string()
    }
}

impl std::fmt::Display for Need {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match word(&self.word).map(|w| w.0) {
            Ok(How::Same | How::Data) => write!(f, "{} = {}", self.word, self.value),
            Ok(How::AtLeast) => write!(f, "{} >= {}", self.word, self.value),
            _ => f.write_str(&self.word),
        }
    }
}

impl Need {
    /// 先の様子を聞けていなくても(`heard` が偽)、満たすかもしれないか。聞けているか、聞いても分からないことなら、満たすと
    /// 分かっているときだけ。Xcode は、無ければ無いと言うので、聞けていても何も言っていなければ、向こうで調べられなかっただけ
    pub fn could(&self, facts: &Facts, heard: bool) -> bool {
        self.met(facts).is_ok()
            || ((!heard || self.word == "xcode")
                && ASKED.contains(&self.word.as_str())
                && !facts.contains_key(&self.word))
    }

    /// `facts` で満たすと分かっているか。だめなら、そのわけ
    fn met(&self, facts: &Facts) -> Result<(), String> {
        let (how, label) = word(&self.word).map_err(|e| e.to_string())?;
        let Some(has) = facts.get(&self.word) else { return Err(format!("{label}が分からない")) };
        let ok = match how {
            How::Has => has == "true",
            How::Same => *has == self.value,
            How::AtLeast => version(has) >= version(&self.value) && version(has).is_some(),
            How::Data => has == "private" || *has == self.value,
        };
        match (ok, how) {
            (true, _) => Ok(()),
            (_, How::Has) => Err(format!("{label}ができない")),
            (_, How::Data) => Err("公開のものしか渡せない".into()),
            (_, How::AtLeast) if version(has).is_some_and(|v| v.is_empty()) => Err(format!("{label}が無い")),
            (_, How::AtLeast) => Err(format!("{label}が {has}({} 以上が要る)", self.value)),
            (_, How::Same) => Err(format!("{label}が {has}({} が要る)", self.value)),
        }
    }
}

/// つなぎ方
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Connect {
    /// この機械
    Local,
    /// 相手は、言われたものを流すだけ。順番はこちらが決める
    Ssh { host: String, key: Option<String> },
    /// 本体からは送り出せない。人か窓口が始める
    Handoff,
}

/// 設定に書いた実行先
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    pub connect: Connect,
    /// 同時に任せる数(ssh なら重い処理、handoff なら仕事)
    pub slots: usize,
    /// 手で書いた事実と決めごと
    pub written: Facts,
    /// させないこと(調べて分かったことから外す)
    pub except: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    /// 選びたい順。書いていないものは、そのあとに名前の順
    #[serde(default)]
    order: Vec<String>,
    #[serde(default)]
    place: BTreeMap<String, toml::Table>,
}

/// 設定を読む。ファイルが無ければ、この機械だけ
pub fn load() -> Result<Vec<Place>> {
    let Some(path) = crate::config_dir().map(|d| d.join("places.toml")) else { return parse("") };
    // リンクの先が無いときは、設定が無いのと取り違えない
    let text = crate::read_setting(&path).with_context(|| path.display().to_string())?.unwrap_or_default();
    parse(&text).with_context(|| format!("{} の書き方が違う", path.display()))
}

/// 設定の中身 `text` に書いてある SSH の相手(読めない形なら None)
pub fn over_ssh(text: &str) -> Option<Vec<crate::far::Host>> {
    let of = |p: Place| match p.connect {
        Connect::Ssh { host, key } => Some(crate::far::Host { host, key }),
        _ => None,
    };
    Some(parse(text).ok()?.into_iter().filter_map(of).collect())
}

fn parse(text: &str) -> Result<Vec<Place>> {
    let File { order, place } = toml::from_str(text)?;
    let mut all = Vec::new();
    for (name, table) in place {
        all.push(read(&name, table).with_context(|| format!("place.{}", crate::visible_line(&name)))?);
    }
    if !all.iter().any(|p| p.name == HERE) {
        all.push(Place { name: HERE.into(), connect: Connect::Local, slots: 1, written: Facts::new(), except: vec![] });
    }
    if let Some(n) = order.iter().find(|n| !all.iter().any(|p| p.name == **n)) {
        bail!("order に、無い実行先がある: {}", crate::visible_line(n));
    }
    all.sort_by_key(|p| {
        (order.iter().position(|n| *n == p.name).unwrap_or(order.len()), p.name != HERE, p.name.clone())
    });
    Ok(all)
}

fn read(name: &str, mut t: toml::Table) -> Result<Place> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)) {
        bail!("名前に使えるのは、英数字と - と _ だけ");
    }
    let mut text = |k: &str| match t.remove(k) {
        None => Ok(None),
        Some(toml::Value::String(s)) if !s.is_empty() => Ok(Some(s)),
        Some(_) => bail!("{k} は、空でない文字列で書く"),
    };
    let (host, key) = (text("host")?, text("key")?);
    let connect = match (text("connect")?.as_deref(), host) {
        (Some("local"), None) => Connect::Local,
        // `-` で始まると、SSH が指定と取り違える
        (Some("ssh"), Some(h)) if !h.starts_with('-') && !h.contains(|c: char| c.is_whitespace() || c == ':') => {
            Connect::Ssh { host: h, key: key.clone() }
        }
        (Some("ssh"), _) => bail!("ssh には、host に SSH の相手の名前が要る"),
        (Some("handoff"), None) => Connect::Handoff,
        (Some("local" | "handoff"), Some(_)) => bail!("host を書けるのは、ssh だけ"),
        (Some(c), _) => bail!("つなぎ方 {} は、まだ使えない(local・ssh・handoff)", crate::visible_line(c)),
        (None, _) => bail!("connect(つなぎ方)が無い"),
    };
    if key.is_some() && !matches!(connect, Connect::Ssh { .. }) {
        bail!("key を書けるのは、ssh だけ");
    }
    if (name == HERE) != (connect == Connect::Local) {
        bail!("この機械は {HERE} という名前で、つなぎ方は local だけ");
    }
    let slots = match t.remove("slots") {
        None => 1,
        Some(toml::Value::Integer(n @ 1..=16)) => n as usize,
        Some(_) => bail!("slots は 1 から 16 まで"),
    };
    let except = match t.remove("except") {
        None => vec![],
        Some(v) => v.try_into::<Vec<String>>().context("except は、言葉の並びで書く")?,
    };
    for w in &except {
        if word(w)?.0 != How::Has {
            bail!("except に書けるのは、有るか無いかの言葉だけ: {}", crate::visible_line(w));
        }
    }
    let mut written = Facts::new();
    let mut add = |k: String, v: toml::Value| -> Result<()> {
        let how = word(&k)?.0;
        let v = match (how, v) {
            (How::Has, toml::Value::Boolean(b)) => b.to_string(),
            (How::Same, toml::Value::String(s)) if !s.is_empty() => s,
            (How::Data, toml::Value::String(s)) if ["public", "private"].contains(&s.as_str()) => s,
            // `0.0` も「無い」
            (How::AtLeast, toml::Value::String(s)) if version(&s).is_some_and(|v| v.is_empty()) => "0".into(),
            (How::AtLeast, toml::Value::String(s)) if version(&s).is_some() => s,
            // 27.10 と 27.1 が同じになるので、小数では書かせない
            (How::AtLeast, toml::Value::Integer(n @ 0..)) => n.to_string(),
            (How::AtLeast, _) => bail!("{k} の版は、\"27.3\" のように文字列で書く"),
            _ => bail!("{k} の値が違う"),
        };
        written.insert(k, v);
        Ok(())
    };
    for (k, v) in t {
        match v {
            toml::Value::Table(tools) if k == "tool" => {
                for (n, v) in tools {
                    add(format!("tool.{n}"), v)?;
                }
            }
            v => add(k, v)?,
        }
    }
    Ok(Place { name: name.into(), connect, slots, written, except })
}

impl Place {
    /// 調べた事実 `found` と、書いたものを合わせる。事実は調べたほうを、決めごと(渡してよいデータ)は書いたものだけを使う。
    /// 書いていなければ、この機械のほかには、公開のものしか渡さない
    pub fn facts(&self, found: &Facts) -> Facts {
        let mut f = self.written.clone();
        f.extend(found.iter().filter(|(k, _)| *k != "data").map(|(k, v)| (k.clone(), v.clone())));
        let data = if self.connect == Connect::Local { "private" } else { "public" };
        f.entry("data".into()).or_insert_with(|| data.into());
        f.extend(self.except.iter().map(|w| (w.clone(), "false".into())));
        f
    }
}

/// 実行先を分けていないか(設定が読めないときは、分けているものとみなす)
pub fn only_here() -> bool {
    load().is_ok_and(|all| plain(&all))
}

/// この機械だけで、させないことも無い。いままでどおりに流せる
pub fn plain(all: &[Place]) -> bool {
    all.iter().all(|p| p.name == HERE && p.except.is_empty())
}

/// この機械ではさせないことが、`needs` に入っているか(設定が読めないときも、そうとみなす)
pub fn kept_from_here(needs: &[Need]) -> bool {
    let Ok(all) = load() else { return true };
    let except = all.iter().filter(|p| p.name == HERE).flat_map(|p| &p.except);
    except.into_iter().any(|w| needs.iter().any(|n| n.word == *w))
}

/// SSH でつなぐ実行先 `name` の相手。`private` なら、非公開のものを渡してよいと書いてある先だけ
pub fn ssh(name: &str, private: bool) -> Result<crate::far::Host> {
    let p = load()?.into_iter().find(|p| p.name == name);
    if private && p.as_ref().is_some_and(|p| p.facts(&Facts::new()).get("data").is_none_or(|d| d != "private")) {
        bail!(
            "{} には、公開のものしか渡さないことになっている(渡してよければ、places.toml に data = \"private\" と書く)",
            crate::visible_line(name)
        );
    }
    match p.map(|p| p.connect) {
        Some(Connect::Ssh { host, key }) => Ok(crate::far::Host { host, key }),
        _ => bail!("SSH でつなぐ実行先 {} が、設定に無い", crate::visible_line(name)),
    }
}

/// 選んである Xcode の版。無ければ `0`、調べられなければ None。`xcodebuild -version` は、初めて動かすときに何十秒もかかることが
/// あるので、書いてあるファイルを読む
fn xcode() -> Option<String> {
    let out = |c: &mut std::process::Command| c.stdin(std::process::Stdio::null()).output().ok();
    let text = |o: std::process::Output| Some(String::from_utf8(o.stdout).ok()?.trim().to_string());
    // Nix の開発環境は、DEVELOPER_DIR を自分の SDK に向けている
    let dir = out(std::process::Command::new("/usr/bin/xcode-select").arg("-p").env_remove("DEVELOPER_DIR"))?;
    if !dir.status.success() {
        // 2 は、コマンドラインツールも無い
        return (dir.status.code() == Some(2)).then(|| "0".into());
    }
    // `<Xcode>/Contents/Developer` の隣。コマンドラインの道具だけなら無い
    let plist = std::path::Path::new(&text(dir)?).parent()?.join("version.plist");
    if !plist.try_exists().ok()? {
        return Some("0".into());
    }
    let mut read = std::process::Command::new("/usr/bin/plutil");
    let o = out(read.args(["-extract", "CFBundleShortVersionString", "raw"]).arg(plist))?;
    text(o).filter(|v| version(v).is_some())
}

/// [`facts_here`] で分かること
const ASKED: [&str; 6] = ["os", "arch", "build", "xcode", "tool.nix", "tool.cargo"];

/// この機械の事実。道具は、あるものだけを入れる(無いものは「分からない」になり、満たさない)
pub fn facts_here() -> Facts {
    let mut f = Facts::from([
        ("os".to_string(), std::env::consts::OS.to_string()),
        ("arch".into(), std::env::consts::ARCH.into()),
        ("build".into(), "true".into()),
    ]);
    // 無いことも伝える(まだ聞けていないのや、調べられなかったのと見分けるため)。places.toml にも `xcode = 0` と書ける
    if let Some(v) = cfg!(target_os = "macos").then(xcode).flatten() {
        f.insert("xcode".into(), v);
    }
    for tool in ["nix", "cargo"] {
        if let Some(v) = tool_version(tool) {
            f.insert(format!("tool.{tool}"), v);
        }
    }
    f
}

/// `<道具> --version` の、はじめに出てくる版
fn tool_version(tool: &str) -> Option<String> {
    let o = std::process::Command::new(tool).arg("--version").stdin(std::process::Stdio::null()).output().ok()?;
    let text = String::from_utf8(o.stdout).ok().filter(|_| o.status.success())?;
    let words = text.split_whitespace().map(|w| w.split(['-', '+']).next().unwrap_or(w));
    words.into_iter().find(|w| w.contains('.') && version(w).is_some()).map(String::from)
}

/// いま空いているか。文は、人に見せるわけ
#[derive(Clone, Debug, PartialEq)]
pub enum Space {
    Free,
    /// 待てば空く
    Busy(String),
    /// だれかが直すまで使えない
    Down(String),
}

/// 実行先の、いまの様子
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub name: String,
    pub facts: Facts,
    pub space: Space,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// おまかせ
    Auto,
    Human,
}

/// 決めたこと
#[derive(Clone, Debug, PartialEq)]
pub struct Chosen {
    pub at: String,
    pub by: By,
    pub why: String,
    /// 選ばなかった先と、そのわけ
    pub not: Vec<(String, String)>,
}

/// 決まらない
#[derive(Clone, Debug, PartialEq)]
pub struct Hold {
    /// 待てば空く。偽なら、だれかが直すか選び直すまで進まない(満たす先が無い・使えない)
    pub passing: bool,
    pub why: String,
    pub not: Vec<(String, String)>,
}

/// どこで動かしたか。列の記録とチケットの記録の両方に、同じ形で入れる(無ければ、この機械)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Ran {
    /// 実行先の名前(設定から消えたあとも、そのまま残る)
    pub at: String,
    pub by: By,
    pub why: String,
    /// 決めた時刻(まわりの行に時刻があれば無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    /// 向こうでの番号(頼みの番号・セッション・実行の番号)。決めてから送り出すまでのあいだは無い
    #[serde(default, rename = "ref", skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    /// 流した中身の、git の tree の番号
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
}

/// `needs` を満たす先から選ぶ。`offers` は、選びたい順。`human` は人が指した先:混んでいてもそこに決め、満たさないか使えなければ、
/// ほかへは回さずに待つ
pub fn choose(needs: &[Need], offers: &[Offer], human: Option<&str>) -> std::result::Result<Chosen, Hold> {
    let mut not = Vec::new();
    let mut at: Option<&str> = None;
    let mut passing = false;
    for o in offers {
        if human.is_some_and(|h| h != o.name) {
            not.push((o.name.clone(), "ほかを指した".to_string()));
            continue;
        }
        let lacks: Vec<_> = needs.iter().filter_map(|n| n.met(&o.facts).err()).collect();
        let why = match &o.space {
            // 使えない先のことは聞けていないので、足りないものより先に、使えないわけを出す
            Space::Down(why) => why.clone(),
            _ if !lacks.is_empty() => lacks.join("・"),
            Space::Busy(why) if human.is_none() => {
                passing = true;
                why.clone()
            }
            _ if at.is_some() => "先に選ぶところが空いている".into(),
            _ => {
                at = Some(&o.name);
                continue;
            }
        };
        not.push((o.name.clone(), why));
    }
    if let Some(at) = at {
        let (by, why) = match human {
            Some(_) => (By::Human, "人が指した"),
            None => (By::Auto, "要ることを満たし、空いている"),
        };
        return Ok(Chosen { at: at.into(), by, why: why.into(), not });
    }
    let tell = |v: &(String, String)| format!("{}:{}", v.0, v.1);
    let why = match human {
        // 指していない先のわけは、並べない
        Some(h) => not.iter().find(|n| n.0 == h).map_or_else(|| format!("{h} という実行先は無い"), tell),
        None => not.iter().map(tell).collect::<Vec<_>>().join("。"),
    };
    Err(Hold { passing, why, not })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(all: &[(&str, &str)]) -> Facts {
        all.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn needs(all: &[&str]) -> Vec<Need> {
        all.iter().map(|n| n.parse().unwrap()).collect()
    }

    #[test]
    fn needs_are_written_in_known_words() {
        for (text, shown) in [
            ("display", "display"),
            ("os = \"macos\"", "os = macos"),
            ("xcode>=27", "xcode >= 27"),
            ("tool.zig >= 0.15", "tool.zig >= 0.15"),
            ("data = private", "data = private"),
        ] {
            let n: Need = text.parse().unwrap();
            assert_eq!(n.to_string(), shown);
            assert_eq!(serde_json::from_str::<Need>(&serde_json::to_string(&n).unwrap()).unwrap(), n);
        }
        for bad in
            ["", "windows", "os", "os >= 3", "xcode = 27", "xcode >= new", "display = x", "data = some", "tool. >= 1"]
        {
            assert!(bad.parse::<Need>().is_err(), "{bad}");
        }
    }

    #[test]
    fn what_is_not_known_is_not_met() {
        let f =
            facts(&[("os", "macos"), ("xcode", "27.3"), ("display", "true"), ("build", "false"), ("data", "public")]);
        let met = |n: &str| n.parse::<Need>().unwrap().met(&f).is_ok();
        for n in ["os = macos", "xcode >= 27", "xcode >= 27.3.0", "xcode >= 26.10", "display", "data = public"] {
            assert!(met(n), "{n}");
        }
        for n in [
            "os = linux",
            "xcode >= 27.10",
            "build",
            "data = private",
            "arch = aarch64",
            "human-files",
            "tool.zig >= 0",
        ] {
            assert!(!met(n), "{n}");
        }
    }

    #[test]
    fn a_place_not_heard_from_may_have_it() {
        let n = &needs(&["xcode >= 1"])[0];
        let none = facts(&[("xcode", "0")]);
        assert!(n.could(&Facts::new(), false) && n.could(&Facts::new(), true));
        assert!(needs(&["build"])[0].could(&Facts::new(), false) && !needs(&["build"])[0].could(&Facts::new(), true));
        // 聞いても分からないことは、書いていなければ無い
        for w in ["human-files", "display", "data = private", "tool.zig >= 1"] {
            assert!(!needs(&[w])[0].could(&Facts::new(), false), "{w}");
        }
        assert!(facts_here().keys().all(|k| ASKED.contains(&k.as_str())));
        // 無いと書いてあるか、無いと聞けていれば、無い
        assert!(!n.could(&none, false) && !n.could(&none, true));
        assert!(n.met(&none).unwrap_err().contains("Xcodeが無い"));
        for zero in ["0", "\"0.0\""] {
            let text = format!("[place.a]\nconnect = \"handoff\"\nxcode = {zero}");
            assert_eq!(parse(&text).unwrap()[1].written["xcode"], "0");
        }
        // 版を書いてあっても、選んである Xcode が無ければ、`swift` はコマンドラインツールのものになるので、無いとみなす
        let p = &parse("[place.a]\nconnect = \"handoff\"\nxcode = \"26.1\"").unwrap()[1];
        assert_eq!(p.facts(&none)["xcode"], "0");
    }

    #[test]
    fn places_are_what_the_human_wrote() {
        let names = |t: &str| parse(t).unwrap().into_iter().map(|p| p.name).collect::<Vec<_>>();
        assert_eq!(names(""), [HERE]);
        let text = r#"
            order = ["studio"]
            [place.here]
            connect = "local"
            except = ["build"]
            [place.box]
            connect = "handoff"
            os = "linux"
            data = "private"
            tool.zig = "0.15"
            [place.studio]
            connect = "ssh"
            host = "ci@studio"
            slots = 2
        "#;
        assert_eq!(names(text), ["studio", HERE, "box"]);
        let all = parse(text).unwrap();
        assert_eq!((all[0].slots, &all[0].connect), (2, &Connect::Ssh { host: "ci@studio".into(), key: None }));
        // 調べたことが勝ち、渡してよいデータだけは、相手の言うことで広げない。させないことは、調べた結果からも外す
        let found = facts(&[("os", "macos"), ("build", "true"), ("data", "private")]);
        let f = |i: usize| all[i].facts(&found);
        assert_eq!((f(0)["data"].as_str(), f(0)["build"].as_str()), ("public", "true"));
        assert_eq!((f(1)["data"].as_str(), f(1)["build"].as_str()), ("private", "false"));
        assert_eq!(
            (f(2)["data"].as_str(), f(2)["os"].as_str(), f(2)["tool.zig"].as_str()),
            ("private", "macos", "0.15")
        );

        for bad in [
            "[place.a]\nconnect = \"local\"",
            "[place.here]\nconnect = \"handoff\"",
            "[place.a]\nconnect = \"ssh\"",
            "[place.a]\nconnect = \"ssh\"\nhost = \"-oProxyCommand=x\"",
            "[place.a]\nconnect = \"garenne\"",
            "[place.a]\nos = \"linux\"",
            "[place.a]\nconnect = \"handoff\"\ncolor = \"red\"",
            "[place.a]\nconnect = \"handoff\"\nxcode = 27.1",
            "[place.a]\nconnect = \"handoff\"\nexcept = [\"os\"]",
            "[place.a]\nconnect = \"handoff\"\nslots = 0",
            "order = [\"nai\"]",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn work_goes_only_where_it_can_be_done() {
        let offers = |studio: Space| {
            let here = facts(&[("os", "macos"), ("display", "true"), ("build", "false"), ("data", "private")]);
            let far = facts(&[("os", "macos"), ("xcode", "27.3"), ("build", "true"), ("data", "private")]);
            [
                Offer { name: HERE.into(), facts: here, space: Space::Free },
                Offer { name: "studio".into(), facts: far, space: studio },
            ]
        };
        let (busy, down) = (|| Space::Busy("1つ動いている".into()), || Space::Down("つながらない".into()));
        let at = |n: &[&str], s: Space, human| choose(&needs(n), &offers(s), human).map(|c| (c.at, c.by));
        let hold = |n: &[&str], s: Space, human| choose(&needs(n), &offers(s), human).unwrap_err();

        // 選びたい順で、満たして空いている先
        assert_eq!(at(&["os = macos"], Space::Free, None), Ok((HERE.into(), By::Auto)));
        assert_eq!(at(&["build", "xcode >= 27"], Space::Free, None), Ok(("studio".into(), By::Auto)));
        // 使えなくても、満たさない先へは回さない。待てば空くのかが分かる
        let h = hold(&["build"], busy(), None);
        assert!(h.passing && h.why.contains("studio:1つ動いている") && h.why.contains("here:"), "{h:?}");
        assert!(!hold(&["build"], down(), None).passing);
        assert!(!hold(&["build", "display"], Space::Free, None).passing);
        // 人が指したら、混んでいてもそこに決める。満たさない・使えないなら、わけを出して待つ
        assert_eq!(at(&["build"], busy(), Some("studio")), Ok(("studio".into(), By::Human)));
        let h = hold(&["build"], Space::Free, Some(HERE));
        assert!(!h.passing && h.why.starts_with("here:") && !h.why.contains("studio"), "{h:?}");
        assert!(!hold(&[], down(), Some("studio")).passing);
        assert!(hold(&[], Space::Free, Some("nai")).why.contains("無い"));
    }

    #[test]
    fn a_record_without_a_number_is_not_sent_yet() {
        let r = Ran { at: "box".into(), by: By::Auto, why: "空き".into(), at_ms: None, sent: None, tree: None };
        assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"at":"box","by":"auto","why":"空き"}"#);
        let sent = r#"{"at":"studio","by":"human","why":"x","at_ms":5,"ref":"ab","tree":"t"}"#;
        let r: Ran = serde_json::from_str(sent).unwrap();
        assert_eq!((r.sent.as_deref(), serde_json::to_string(&r).unwrap().as_str()), (Some("ab"), sent));
    }
}

//! routine:決まった時刻に、本体がチケットを1枚書く(設計の文書(非公開)の「11.」の routine の、粗い版)。`[spare]` が
//! あれば、その時刻に枠の余りを見立て(`crate::spare`)、余りそうなときだけ書く。
//!
//! 頼む中身は、人が `$XDG_CONFIG_HOME/garenne/routines/<名前>.toml` に書く。オンにできるのは人だけで、そのときの中身を
//! `<データの置き場>/routines.jsonl` に記録する。中身が変わったら、本体がオフに戻す。

use crate::session::Agent;
use crate::spare::{Look, Spare};
use crate::store::{append_json, read_repaired};
use anyhow::{Context, Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const LINE_VERSION: u32 = 1;

/// 頼む中身
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "RoutineConfig")]
pub struct Config {
    /// チケットの題
    pub title: String,
    /// どうなっていてほしいか(チケットの説明になる)
    pub goal: String,
    /// いつ(rrule のうち、毎日と曜日だけ)
    #[schemars(with = "String", extend("x-words" = WORDS))]
    pub when: When,
    /// 手元のリポジトリの場所(絶対パスか `~/`)
    pub repo: String,
    /// 枠が余りそうなときだけ書く(無ければ、時刻が来たらいつも書く)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spare: Option<Spare>,
}

impl Config {
    fn parse(text: &str) -> Result<Config> {
        let mut c: Config = toml::from_str(text)?;
        c.title = c.title.trim().into();
        if c.title.is_empty() || c.title.chars().count() > 200 || c.title.chars().any(char::is_control) {
            bail!("title は、制御文字を含まない 1〜200 文字にする");
        }
        c.goal = c.goal.trim().into();
        if c.goal.is_empty() || c.goal.len() > crate::ticket::MAX_BODY {
            bail!("goal は、1〜{} バイトにする", crate::ticket::MAX_BODY);
        }
        if let Some(rest) = c.repo.strip_prefix("~/") {
            let home = std::env::var("HOME").context("HOME が無いので、repo の ~ を読めない")?;
            c.repo = format!("{home}/{rest}");
        }
        if !Path::new(&c.repo).is_absolute() {
            bail!("repo は、手元のリポジトリの場所を、絶対パスか ~/ で書く");
        }
        if let Some(s) = &c.spare {
            s.check()?;
        }
        Ok(c)
    }
}

/// いつ。`FREQ=DAILY;BYHOUR=9` か `FREQ=WEEKLY;BYDAY=SA;BYHOUR=10`(`BYDAY` と `BYHOUR` は `,` で並べられる。`BYMINUTE` は無ければ 0)。
/// 時刻はこの Mac の時刻
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(try_from = "String", into = "String")]
pub struct When {
    /// 日曜から
    days: [bool; 7],
    /// 早いものから、重なり無し
    hours: Vec<u8>,
    minute: u8,
}

/// 使える書き方。値の範囲も含めて、変えたらここも変える(前の版が読めるかを、[`crate::records`] が比べる)
const WORDS: [&str; 5] =
    ["FREQ=DAILY", "FREQ=WEEKLY", "BYDAY=SU,MO,TU,WE,TH,FR,SA", "BYHOUR=0〜23(, で並べる)", "BYMINUTE=0〜59(1つ)"];

const DAYS: [(&str, &str); 7] =
    [("SU", "日"), ("MO", "月"), ("TU", "火"), ("WE", "水"), ("TH", "木"), ("FR", "金"), ("SA", "土")];

impl TryFrom<String> for When {
    type Error = anyhow::Error;

    fn try_from(s: String) -> Result<When> {
        let mut parts = BTreeMap::new();
        for p in s.split(';').map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = p.split_once('=').with_context(|| format!("when の {p:?} が <名前>=<値> でない"))?;
            if parts.insert(k, v).is_some() {
                bail!("when に {k} が2つある");
            }
        }
        let freq = parts.remove("FREQ");
        let days = match (freq, parts.remove("BYDAY")) {
            (Some("DAILY"), None) => [true; 7],
            (Some("WEEKLY"), Some(list)) => {
                let mut days = [false; 7];
                for d in list.split(',') {
                    let i = DAYS.iter().position(|(n, _)| *n == d.trim());
                    days[i.with_context(|| {
                        format!("when の BYDAY の {d:?} が曜日(SU・MO・TU・WE・TH・FR・SA)でない")
                    })?] = true;
                }
                days
            }
            _ => bail!("when は FREQ=DAILY;BYHOUR=9 か FREQ=WEEKLY;BYDAY=SA;BYHOUR=10 の形で書く"),
        };
        let num = |k: &str, v: &str, max: u8| -> Result<u8> {
            let n = v.trim().parse().ok().filter(|n| *n <= max);
            n.with_context(|| format!("when の {k} は 0〜{max} の数で書く"))
        };
        let hours = parts.remove("BYHOUR").context("when に BYHOUR(時)が無い")?;
        let mut hours = hours.split(',').map(|h| num("BYHOUR", h, 23)).collect::<Result<Vec<_>>>()?;
        hours.sort_unstable();
        hours.dedup();
        let minute = parts.remove("BYMINUTE").map(|m| num("BYMINUTE", m, 59)).transpose()?.unwrap_or(0);
        if let Some(k) = parts.keys().next() {
            bail!("when の {k} は使えない(使えるのは FREQ・BYDAY・BYHOUR・BYMINUTE)");
        }
        Ok(When { days, hours, minute })
    }
}

impl From<When> for String {
    fn from(w: When) -> String {
        let days: Vec<&str> = DAYS.iter().zip(w.days).filter(|(_, on)| *on).map(|((n, _), _)| *n).collect();
        let freq = if days.len() == 7 { "FREQ=DAILY".into() } else { format!("FREQ=WEEKLY;BYDAY={}", days.join(",")) };
        let hours: Vec<String> = w.hours.iter().map(u8::to_string).collect();
        format!("{freq};BYHOUR={};BYMINUTE={}", hours.join(","), w.minute)
    }
}

impl When {
    pub fn label(&self) -> String {
        let days: Vec<&str> = DAYS.iter().zip(self.days).filter(|(_, on)| *on).map(|((_, l), _)| *l).collect();
        let days = if days.len() == 7 { "毎日".into() } else { format!("毎週{}", days.join("・")) };
        let times: Vec<String> = self.hours.iter().map(|h| format!("{h}:{:02}", self.minute)).collect();
        format!("{days} {}", times.join("・"))
    }

    /// `ms` より後の、最初の回
    pub fn next_after(&self, ms: u64) -> Option<u64> {
        let from = local(ms)?;
        (0..=8).flat_map(|d| self.hours.iter().map(move |h| (d, *h))).find_map(|(d, hour)| {
            let mut t = from;
            (t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec) = (t.tm_mday + d, hour.into(), self.minute.into(), 0);
            // 夏時間かは、その日で決め直す
            t.tm_isdst = -1;
            // 月をまたぐ日付と曜日は、mktime が直す
            let at = u64::try_from(unsafe { libc::mktime(&mut t) }).ok()? * 1000;
            (at > ms && self.days[usize::try_from(t.tm_wday).ok()?]).then_some(at)
        })
    }
}

/// この Mac の時刻
pub(crate) fn local(ms: u64) -> Option<libc::tm> {
    let secs = libc::time_t::try_from(ms / 1000).ok()?;
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    (!unsafe { libc::localtime_r(&secs, &mut t) }.is_null()).then_some(t)
}

/// 人に見せる時刻(この Mac の、月/日 時:分)
pub(crate) fn clock(ms: u64) -> String {
    local(ms).map_or_else(|| "-".into(), |t| format!("{}/{} {:02}:{:02}", t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min))
}

/// 人の書いた、これからの時刻:`18:00`(次に来る 18 時)か `2027-01-02 09:00`。読めないか、もう過ぎていれば None
pub(crate) fn parse_time(s: &str, now: u64) -> Option<u64> {
    let (day, clock) = s.trim().split_once(' ').map_or((None, s.trim()), |(d, c)| (Some(d), c.trim()));
    let num =
        |s: &str, len: usize| (s.len() == len && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?;
    let (h, m) = clock.split_once(':')?;
    let (h, m): (i32, i32) = (num(h, 2).or_else(|| num(h, 1))?, num(m, 2)?);
    if h > 23 || m > 59 {
        return None;
    }
    let at = |days: i32| {
        let mut t = local(now)?;
        (t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec, t.tm_isdst) = (t.tm_mday + days, h, m, 0, -1);
        let date = match day {
            None => None,
            Some(d) => {
                let mut p = d.split('-');
                let date = (num(p.next()?, 4)? - 1900, num(p.next()?, 2)? - 1, num(p.next()?, 2)?);
                (t.tm_year, t.tm_mon, t.tm_mday) = date;
                p.next().is_none().then_some(Some(date))?
            }
        };
        let ms = u64::try_from(unsafe { libc::mktime(&mut t) }).ok()? * 1000;
        // mktime は、2月30日のような無い日を、ある日に直してしまう
        (ms > now && date.is_none_or(|d| d == (t.tm_year, t.tm_mon, t.tm_mday))).then_some(ms)
    };
    at(0).or_else(|| day.is_none().then(|| at(1))?)
}

/// 時と分だけ(例:10:00)
pub fn clock_label(ms: u64) -> String {
    local(ms).map_or("-".into(), |t| format!("{}:{:02}", t.tm_hour, t.tm_min))
}

/// 時刻を、人の読む形にする(例:12/27(日) 10:00)
pub fn time_label(ms: u64) -> String {
    let Some(t) = local(ms) else { return "-".into() };
    let day = DAYS.get(t.tm_wday as usize).map_or("?", |d| d.1);
    format!("{}/{}({day}) {}:{:02}", t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min)
}

/// routine に頼むこと
#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "act", rename_all = "snake_case")]
pub enum RoutineAct {
    List,
    On {
        name: String,
        /// 人が見て確かめた中身。今の中身と違えば断る(無ければ見ない)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<Config>,
    },
    Off {
        name: String,
    },
    Run {
        name: String,
    },
}

/// 一覧の1つ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RoutineView {
    pub name: String,
    /// 読めたときの中身
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<Config>,
    /// 読めない理由
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub on: bool,
    /// 次に書く時刻(オンのときだけ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_ms: Option<u64>,
    /// 本体がオフに戻した理由(今オフのときだけ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off_why: Option<String>,
    /// 前の回のチケット
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<LastTicket>,
    /// 最後の回を飛ばしたなら、その時刻と理由
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<Skipped>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct LastTicket {
    pub id: String,
    pub title: String,
    pub state: crate::ticket::State,
    pub created_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct Skipped {
    pub at_ms: u64,
    pub why: String,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line {
    v: u32,
    at_ms: u64,
    name: String,
    #[serde(flatten)]
    ev: Event,
}

#[derive(Serialize, Deserialize, Clone, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    /// 人がオンにした(そのときの中身)
    On {
        config: Config,
        /// 画面でオンにした
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen: bool,
    },
    /// オフにした。`why` は、本体が戻したときの理由(窓口に知らせる)
    Off {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        why: Option<String>,
        /// 人が画面でオフにした
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        screen: bool,
    },
    /// 本体がオフに戻したことを、窓口に知らせた
    Told,
    /// チケットを書いた(`by_hand` は、人が今すぐと頼んだもの)
    Wrote {
        ticket: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        by_hand: bool,
        /// 週の枠が余りそうなので書いた(余っているエージェント)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spare: Option<Agent>,
        /// そのときの見立て
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        looks: Vec<Look>,
    },
    /// 時刻は来たが、書かなかった
    Skipped {
        why: String,
        /// 枠の余りを見たなら、そのときの見立て
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        looks: Vec<Look>,
    },
}

/// 1つの routine の、記録から分かる様子
#[derive(Default, Clone)]
pub struct Known {
    /// オンにしたときの中身(オフなら無し)
    pub on: Option<Config>,
    /// オンにしたか、書いたか、飛ばした、最後の時刻。次の回は、これより後の最初のもの(過ぎた回が溜まっても1回)
    since_ms: u64,
    pub off_why: Option<String>,
    /// オフに戻したことを、まだ窓口に知らせていない
    pub untold: bool,
    pub skipped: Option<Skipped>,
}

impl Known {
    pub fn next_ms(&self) -> Option<u64> {
        self.on.as_ref()?.when.next_after(self.since_ms)
    }
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

pub struct Routines {
    path: PathBuf,
    known: BTreeMap<String, Known>,
}

impl Routines {
    pub fn load(data_dir: &Path) -> Result<Self> {
        let mut r = Routines { path: data_dir.join("routines.jsonl"), known: BTreeMap::new() };
        let Some(buf) = read_repaired(&r.path)? else { return Ok(r) };
        for (i, raw) in buf.split(|&c| c == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
            match serde_json::from_slice::<Line>(raw) {
                Ok(l) if l.v == LINE_VERSION => r.apply(l),
                Ok(l) => eprintln!("garenne: {} の {} 行目は版が違うので飛ばす: {}", r.path.display(), i + 1, l.v),
                Err(e) => eprintln!("garenne: {} の {} 行目を飛ばす: {e}", r.path.display(), i + 1),
            }
        }
        Ok(r)
    }

    fn apply(&mut self, l: Line) {
        let k = self.known.entry(l.name).or_default();
        match l.ev {
            Event::On { config, .. } => {
                *k = Known { on: Some(config), since_ms: l.at_ms, skipped: k.skipped.take(), ..Default::default() }
            }
            Event::Off { why, .. } => {
                k.on = None;
                k.untold = why.is_some();
                k.off_why = why;
            }
            Event::Told => k.untold = false,
            Event::Wrote { .. } => {
                k.since_ms = l.at_ms;
                k.skipped = None;
            }
            Event::Skipped { why, .. } => {
                k.since_ms = l.at_ms;
                k.skipped = Some(Skipped { at_ms: l.at_ms, why });
            }
        }
    }

    /// 書いてから、メモリの姿に当てる
    pub fn record(&mut self, name: &str, at_ms: u64, ev: Event) -> Result<()> {
        let line = Line { v: LINE_VERSION, at_ms, name: name.into(), ev };
        append_json(&self.path, &line)?;
        self.apply(line);
        Ok(())
    }

    pub fn known(&self) -> &BTreeMap<String, Known> {
        &self.known
    }

    pub fn get(&self, name: &str) -> Known {
        self.known.get(name).cloned().unwrap_or_default()
    }
}

/// 設定の置き場
fn dir() -> Result<PathBuf> {
    Ok(crate::config_dir().context("設定の置き場が分からない(XDG_CONFIG_HOME も HOME も無い)")?.join("routines"))
}

/// 大文字は使わない(大文字と小文字を区別しないボリュームで、同じファイルが2つの routine にならないように)
fn check_name(name: &str) -> Result<()> {
    let ok = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_';
    if name.is_empty() || name.len() > 64 || !name.bytes().all(ok) {
        bail!("routine の名前(ファイルの名前)は、英小文字・数字と - _ だけの 64 文字までにする");
    }
    Ok(())
}

/// 設定を読む
pub fn read(name: &str) -> Result<Config> {
    check_name(name)?;
    let p = dir()?.join(format!("{name}.toml"));
    let text = crate::read_setting(&p)
        .and_then(|t| t.context("ファイルが無い"))
        .with_context(|| format!("{} が読めない", p.display()))?;
    Config::parse(&text).with_context(|| format!("{} が読めない", p.display()))
}

/// 設定のある routine の名前
pub fn names() -> Result<Vec<String>> {
    let d = dir()?;
    let list = match std::fs::read_dir(&d) {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("{} が読めない", d.display())),
    };
    let mut names = Vec::new();
    for f in list {
        let f = f?.file_name();
        // エディターの書きかけ(. で始まるもの)は見ない
        if let Some(n) = f.to_string_lossy().strip_suffix(".toml").filter(|n| !n.starts_with('.')) {
            names.push(n.to_string());
        }
    }
    names.sort();
    Ok(names)
}

/// 今の時刻。試験では、`GARENNE_ROUTINE_CLOCK` のファイルに書いた時刻(UNIX のミリ秒)にする
pub fn now() -> u64 {
    let faked = std::env::var_os("GARENNE_ROUTINE_CLOCK").and_then(|p| std::fs::read_to_string(p).ok());
    faked.and_then(|t| t.trim().parse().ok()).unwrap_or_else(crate::store::now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3_600_000;
    const T: u64 = 1_798_000_000_000;

    fn when(s: &str) -> Result<When> {
        When::try_from(s.to_string())
    }

    #[test]
    fn the_next_time_is_the_first_one_after() {
        let w = when("FREQ=WEEKLY;BYDAY=SA,TU;BYHOUR=10;BYMINUTE=30").unwrap();
        assert_eq!((w.label().as_str(), when(&String::from(w.clone())).unwrap()), ("毎週火・土 10:30", w.clone()));
        let (mut at, mut days) = (T, Vec::new());
        for _ in 0..60 {
            let next = w.next_after(at).unwrap();
            let t = local(next).unwrap();
            assert_eq!((t.tm_hour, t.tm_min, t.tm_sec), (10, 30, 0));
            assert!(next > at && next - at <= 5 * 24 * HOUR, "{at} -> {next}");
            days.push(t.tm_wday);
            at = next;
        }
        assert!(days.windows(2).all(|d| d[0] != d[1]) && days.iter().all(|d| [2, 6].contains(d)), "{days:?}");
        // 毎日。今日の時刻がまだなら今日
        let d = when("FREQ=DAILY;BYHOUR=9").unwrap();
        let next = d.next_after(T).unwrap();
        assert_eq!((d.label().as_str(), d.next_after(next - 1)), ("毎日 9:00", Some(next)));
        assert!(d.next_after(next).unwrap() > next);
        // 1日に何度か
        let d = when("FREQ=DAILY;BYHOUR=21,9,13,9").unwrap();
        assert_eq!(
            (d.label().as_str(), when(&String::from(d.clone())).unwrap()),
            ("毎日 9:00・13:00・21:00", d.clone())
        );
        assert_eq!([4, 12].map(|h| d.next_after(next + h * HOUR - 1)), [4, 12].map(|h| Some(next + h * HOUR)));
        assert_eq!(d.next_after(next + 12 * HOUR), Some(next + 24 * HOUR));
    }

    #[test]
    fn unreadable_settings_say_why() {
        for (bad, why) in [
            ("FREQ=WEEKLY;BYHOUR=10", "の形で書く"),
            ("FREQ=MONTHLY;BYHOUR=10", "の形で書く"),
            ("FREQ=WEEKLY;BYDAY=XX;BYHOUR=10", "曜日"),
            ("FREQ=DAILY", "BYHOUR"),
            ("FREQ=DAILY;BYHOUR=24", "0〜23"),
            ("FREQ=DAILY;BYHOUR=9,", "0〜23"),
            ("FREQ=DAILY;BYHOUR=9;COUNT=3", "COUNT は使えない"),
        ] {
            let e = when(bad).unwrap_err().to_string();
            assert!(e.contains(why), "{bad}: {e}");
        }
        let toml = |goal: &str, repo: &str| {
            format!("title = \"t\"\ngoal = \"{goal}\"\nwhen = \"FREQ=DAILY;BYHOUR=9\"\nrepo = \"{repo}\"\n")
        };
        assert_eq!(Config::parse(&toml("g", "/r")).unwrap().repo, "/r");
        let sample = include_str!("../routines/fast-checks.toml").replace("~/", "/");
        assert_eq!(Config::parse(&sample).unwrap().when.label(), "毎週土 10:00");
        for sample in [include_str!("../routines/deps-update.toml"), include_str!("../routines/speed-up.toml")] {
            let c = Config::parse(&sample.replace("~/", "/")).unwrap();
            assert_eq!(c.spare.unwrap().keep, 40);
        }
        assert!(Config::parse(&(toml("g", "/r") + "[spare]\nagents = [\"codex\"]\n")).unwrap().spare.is_some());
        assert!(Config::parse(&(toml("g", "/r") + "[spare]\nagents = []\n")).is_err());
        assert!(Config::parse(&toml(" ", "/r")).is_err());
        assert!(Config::parse(&toml("g", "owner/name")).is_err());
        assert!(Config::parse(&(toml("g", "/r") + "wen = 1\n")).is_err());
    }

    #[test]
    fn missed_times_do_not_pile_up_and_survive_a_reload() {
        let dir = std::env::temp_dir().join(format!("garenne-routines-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut r = Routines::load(&dir).unwrap();
        let w = when("FREQ=DAILY;BYHOUR=9").unwrap();
        let config = Config { title: "t".into(), goal: "g".into(), when: w.clone(), repo: "/r".into(), spare: None };
        r.record("a", T, Event::On { config: config.clone(), screen: false }).unwrap();
        assert_eq!(r.get("a").next_ms(), w.next_after(T));
        // 10 日止まっていたあとに1回書けば、次はその後の回
        let late = T + 240 * HOUR;
        assert!(r.get("a").next_ms().unwrap() < late);
        r.record("a", late, Event::Wrote { ticket: "tk-1".into(), by_hand: false, spare: None, looks: vec![] })
            .unwrap();
        assert_eq!(r.get("a").next_ms(), w.next_after(late));
        r.record("a", late + 1, Event::Skipped { why: "x".into(), looks: vec![] }).unwrap();
        r.record("a", late + 2, Event::Off { why: Some("変わった".into()), screen: false }).unwrap();
        let k = Routines::load(&dir).unwrap().get("a");
        assert_eq!((k.next_ms(), k.untold, k.off_why.as_deref()), (None, true, Some("変わった")));
        assert_eq!(k.skipped.unwrap().at_ms, late + 1);
        r.record("a", late + 3, Event::Told).unwrap();
        assert!(!Routines::load(&dir).unwrap().get("a").untold);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

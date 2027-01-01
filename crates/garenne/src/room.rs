//! 新しいリードを始めてよいかを、この Mac と Claude の枠の空き具合で決める。
//!
//! 人数でなく、メモリ・CPU・重い処理の列・週の枠・人の確認待ちを見て、どれにも余裕があるときだけ始めてよいとする。
//! 数字を取れないときは、始めない側に倒す。動いているリードは、空きが減っても止めない。
//!
//! しきい値は `$XDG_CONFIG_HOME/garenne/tickets.toml`。始めた・見送ったときと、決まった間ごとの数字を
//! `<データの置き場>/starts.jsonl` に残す(しきい値を、測った値で見直すため)。

use crate::session::Agent;
use crate::spare::{FRESH, WEEKLY};
use crate::store::append_json;
use crate::usage::AgentUsage;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::Path;

const LINE_VERSION: u32 = 1;

/// 5時間の枠の、使用量の記録での名前
const FIVE_HOURS: &str = "5時間";

/// `tickets.toml`
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    /// 作業中のリードの、念のための上限(待っているだけのリードは数えない)
    pub max_leads: u32,
    pub room: Limits,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { max_leads: 8, room: Limits::default() }
    }
}

/// 始めてよい空き具合。既定は 2026-12-29 に測った値から決めた(8コア・16GB の Mac で、動いているときに、5分の負荷 9.2、
/// 空きメモリ 38%、スワップ 3.1GB、列は 1 つ動作・1 つ待ち)
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// 5分の平均の負荷を、コアの数で割った値の上限
    pub load: f64,
    /// 空きメモリの割合(%)の下限
    pub free: u32,
    /// スワップの大きさの上限(積んでいるメモリに対する割合。%)
    pub swap: u32,
    /// 列で待っている重い処理の数の上限
    pub waiting: usize,
    /// 週と5時間の枠を使った割合(%)の上限
    pub used: u32,
    /// 人の答えを待っている質問の数の上限
    pub asks: usize,
    /// 手の空いたリードが持つ、開いたままの PR(マージ待ち・CI 待ち)の数の上限
    pub prs: usize,
    /// 前に始めてから空ける間(分)。始めた分の負荷が、数字に出るまで待つ
    pub gap_minutes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { load: 1.25, free: 25, swap: 40, waiting: 1, used: 80, asks: 4, prs: 12, gap_minutes: 5 }
    }
}

impl Settings {
    pub fn load() -> Result<Settings> {
        let Some(p) = crate::config_dir().map(|d| d.join("tickets.toml")) else { return Ok(Settings::default()) };
        let what = || format!("{} が読めない", p.display());
        let Some(text) = crate::read_setting(&p).with_context(what)? else { return Ok(Settings::default()) };
        Self::parse(&text).with_context(what)
    }

    fn parse(text: &str) -> Result<Settings> {
        let s: Settings = toml::from_str(text)?;
        if !(s.room.load.is_finite() && s.room.load > 0.0) {
            bail!("room の load は 0 より大きい数にする");
        }
        if s.room.free > 100 || s.room.used > 100 {
            bail!("room の free と used は 0〜100 にする");
        }
        Ok(s)
    }
}

/// メモリの圧力(macOS の答え)
const NORMAL: u32 = 1;

/// この Mac の様子
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, schemars::JsonSchema)]
pub struct Mac {
    pub cores: u32,
    /// 5分の平均の負荷
    pub load: f64,
    /// 空きメモリの割合(%)
    pub free: u32,
    /// メモリの圧力(1 正常・2 注意・4 危険)
    pub pressure: u32,
    pub memory_mb: u64,
    pub swap_mb: u64,
}

/// 見た数字。取れなかったものは無し
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, schemars::JsonSchema)]
pub struct Numbers {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<Mac>,
    /// 重い処理の列で、動いているものと待っているもの
    pub heavy_running: usize,
    pub heavy_waiting: usize,
    /// 始めるエージェントと、その枠を使った割合(%)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Agent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub week: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hours: Option<u32>,
    /// 作業中のリードと、待っているだけのリード
    pub busy: u32,
    pub idle: u32,
    pub asks: usize,
    pub prs: usize,
    /// 前に始めてからの長さ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
}

/// 余裕の無いもの
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Leads,
    Memory,
    Cpu,
    Queue,
    Usage,
    People,
    Gap,
    /// 数字を取れない
    Unknown,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Leads => "タスクリードの上限",
            Kind::Memory => "メモリ",
            Kind::Cpu => "CPU",
            Kind::Queue => "重い処理の列",
            Kind::Usage => "枠",
            Kind::People => "人の確認待ち",
            Kind::Gap => "始めたばかり",
            Kind::Unknown => "数字を取れない",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Lack {
    pub kind: Kind,
    pub text: String,
}

/// 見立て。`lacks` が空なら、始めてよい
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Look {
    pub numbers: Numbers,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lacks: Vec<Lack>,
}

impl Look {
    pub fn open(&self) -> bool {
        self.lacks.is_empty()
    }

    /// 余裕の無いもの(1行)
    pub fn why(&self) -> String {
        self.lacks.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("、")
    }

    pub fn kinds(&self) -> std::collections::BTreeSet<Kind> {
        self.lacks.iter().map(|l| l.kind).collect()
    }

    /// 見た数字(1行)
    pub fn text(&self) -> String {
        let n = &self.numbers;
        let mut v = vec![format!("作業中のタスクリード {} 人・待っているだけ {} 人", n.busy, n.idle)];
        match &n.mac {
            Some(m) => v.push(format!(
                "負荷 {:.1}/{} コア、空きメモリ {}%・圧力は{}・スワップ {:.1}GB",
                m.load,
                m.cores,
                m.free,
                pressure(m.pressure),
                m.swap_mb as f64 / 1024.0
            )),
            None => v.push("Mac の様子は取れない".into()),
        }
        v.push(format!("重い処理 {} つ動作・{} つ待ち", n.heavy_running, n.heavy_waiting));
        if let (Some(a), Some(w)) = (n.agent, n.week) {
            let five = n.five_hours.map_or("分からない".into(), |f| format!("{f}%"));
            v.push(format!("{} の週の枠 {w}%・5時間の枠 {five}", a.name()));
        }
        v.push(format!("人の答え待ち {} 件・手の空いたタスクリードの開いた PR {} 件", n.asks, n.prs));
        v.join("、")
    }
}

fn pressure(p: u32) -> &'static str {
    match p {
        NORMAL => "正常",
        2 => "注意",
        4 => "危険",
        _ => "不明",
    }
}

/// `agent` の枠の数字を `n` に入れる。5時間の枠は、CLI の答えに出ないことが多いので、無ければ見ない(断るわけにすると、
/// いつも始められない)。`usage` は、使用量を聞かない設定なら無し(枠を見ない)
pub fn usage_into(n: &mut Numbers, agent: Agent, usage: Option<&[AgentUsage]>, now: u64) -> Vec<Lack> {
    n.agent = Some(agent);
    let Some(usage) = usage else { return Vec::new() };
    let unknown = |why: &str| {
        vec![Lack { kind: Kind::Unknown, text: format!("{} の枠の数字を取れない({why})", agent.name()) }]
    };
    let Some(u) = usage.iter().find(|u| u.agent == agent) else { return unknown("まだ聞けていない") };
    if let Some(why) = &u.why {
        return unknown(why);
    }
    if u.at_ms.is_none_or(|at| now.saturating_sub(at) > FRESH) {
        return unknown("古い");
    }
    // 数字を取ったあとに 0% に戻った枠は、使っていないとみなす
    let of = |name: &str| {
        let w = u.windows.iter().find(|w| w.name == name)?;
        Some(if w.resets_ms.is_some_and(|r| r <= now) { 0 } else { w.used })
    };
    (n.week, n.five_hours) = (of(WEEKLY), of(FIVE_HOURS));
    if n.week.is_none() { unknown("週の枠が無い") } else { Vec::new() }
}

/// 待っているリードが、自分のもう1つのタスクとして始めるとき(`ticket take`)に、余裕が無くても構わないものか。リードは増えず、
/// 書くのは軽く、重い処理は列が守る。列の順番を待つあいだに次を始めるためのものなので、列が混んでいるときほど要る
pub fn fine_for_second(kind: Kind) -> bool {
    matches!(kind, Kind::Queue | Kind::Cpu)
}

/// 余裕の無いものを並べる
pub fn judge(s: &Settings, n: &Numbers) -> Vec<Lack> {
    let l = &s.room;
    let mut out = Vec::new();
    let busy_mac = n.mac.as_ref().map(|m| judge_mac(l, m)).unwrap_or_default();
    let mut lack = |bad: bool, kind, text: String| {
        if bad {
            out.push(Lack { kind, text });
        }
    };
    let max = s.max_leads;
    lack(n.busy >= max, Kind::Leads, format!("作業中のタスクリードが {} 人いて、上限({max} 人)に達している", n.busy));
    let text = format!("重い処理が {} つ待っている({} つまでで始める)", n.heavy_waiting, l.waiting);
    lack(n.heavy_waiting > l.waiting, Kind::Queue, text);
    for (name, used) in [("週", n.week), (FIVE_HOURS, n.five_hours)] {
        let used = used.unwrap_or(0);
        let agent = n.agent.map_or("", |a| a.name());
        lack(used > l.used, Kind::Usage, format!("{agent} の{name}の枠を {used}% 使った({}% までで始める)", l.used));
    }
    lack(n.asks > l.asks, Kind::People, format!("人の答えを待つ質問が {} 件({} 件までで始める)", n.asks, l.asks));
    let text = format!("手の空いたタスクリードの開いた PR が {} 件({} 件までで始める)", n.prs, l.prs);
    lack(n.prs > l.prs, Kind::People, text);
    let gap = l.gap_minutes * 60_000;
    let text = format!("前に始めてから {} 分たっていない", l.gap_minutes);
    lack(n.since_ms.is_some_and(|s| s < gap), Kind::Gap, text);
    out.extend(busy_mac);
    out
}

/// 終わったタスクリードを戻すときに、余裕の無いもの。前からある仕事に戻すだけなので、人の答えを待つ質問・開いた PR・前に始めて
/// からの間は見ない。`busy` は、いま作業中と、戻したばかりのもの(戻した直後は、まだ作業中に見えない)を足した数
pub fn lacks_to_resume(look: &Look, max: u32, busy: u32) -> Vec<Lack> {
    let mut out = look.lacks.clone();
    out.retain(|l| !matches!(l.kind, Kind::People | Kind::Gap | Kind::Leads));
    if busy >= max {
        let text = format!("作業中と、戻したばかりのタスクリードが {busy} 人いて、上限({max} 人)に達している");
        out.push(Lack { kind: Kind::Leads, text });
    }
    out
}

/// メモリと CPU のうち、余裕の無いものを並べる
fn judge_mac(l: &Limits, m: &Mac) -> Vec<Lack> {
    let mut out = Vec::new();
    let mut lack = |bad: bool, kind, text: String| {
        if bad {
            out.push(Lack { kind, text });
        }
    };
    lack(m.pressure != NORMAL, Kind::Memory, format!("メモリプレッシャーが{}", pressure(m.pressure)));
    lack(m.free < l.free, Kind::Memory, format!("空きメモリが {}%({}% 以上で始める)", m.free, l.free));
    let swap = m.swap_mb * 100 / m.memory_mb.max(1);
    let text = format!("スワップがメモリの {swap}%({}% までで始める)", l.swap);
    lack(swap > u64::from(l.swap), Kind::Memory, text);
    let most = l.load * f64::from(m.cores);
    lack(m.load > most, Kind::Cpu, format!("5分の負荷が {:.1}({most:.1} までで始める)", m.load));
    out
}

/// メモリと CPU に余裕があるか(列で、短いものを重いものと並べてよいか)。設定か数字が読めなければ、無いとみなす
pub fn mac_has_room() -> bool {
    Settings::load().and_then(|s| Ok(judge_mac(&s.room, &mac()?).is_empty())).unwrap_or(false)
}

/// 試験で、Mac の様子の代わりに読むファイル(`Mac` の JSON)
const FAKE_ENV: &str = "GARENNE_FAKE_MAC";

/// この Mac の様子を取る
pub fn mac() -> Result<Mac> {
    if let Some(p) = std::env::var_os(FAKE_ENV) {
        let text = std::fs::read_to_string(&p).context("Mac の様子の振りが読めない")?;
        return Ok(serde_json::from_str(&text)?);
    }
    let mut loads = [0f64; 3];
    if unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) } != 3 {
        bail!("負荷を取れない");
    }
    let cores = std::thread::available_parallelism().context("コアの数を取れない")?.get() as u32;
    memory(Mac { cores, load: loads[1], ..Default::default() })
}

#[cfg(target_os = "macos")]
fn memory(m: Mac) -> Result<Mac> {
    fn get<T: Copy + Default>(name: &std::ffi::CStr) -> Result<T> {
        let mut v = T::default();
        let mut len = std::mem::size_of::<T>();
        let p = (&raw mut v).cast();
        let r = unsafe { libc::sysctlbyname(name.as_ptr(), p, &mut len, std::ptr::null_mut(), 0) };
        if r != 0 || len != std::mem::size_of::<T>() {
            bail!("{} を取れない", name.to_string_lossy());
        }
        Ok(v)
    }
    // struct xsw_usage:全部・空き・使っている分(バイト)、ページの大きさと暗号化の印
    let swap: [u64; 4] = get(c"vm.swapusage")?;
    Ok(Mac {
        free: get::<i32>(c"kern.memorystatus_level")?.try_into().context("空きメモリの割合が負")?,
        pressure: get::<i32>(c"kern.memorystatus_vm_pressure_level")?.try_into().context("メモリプレッシャーが負")?,
        memory_mb: get::<u64>(c"hw.memsize")? >> 20,
        swap_mb: swap[2] >> 20,
        ..m
    })
}

/// Linux には圧力の段が無いので、空きの割合だけで見る
#[cfg(not(target_os = "macos"))]
fn memory(m: Mac) -> Result<Mac> {
    let text = std::fs::read_to_string("/proc/meminfo").context("メモリの様子を取れない")?;
    let kb = |name: &str| -> Result<u64> {
        let line = text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':'));
        let got = line.and_then(|l| l.split_whitespace().next()?.parse().ok());
        got.with_context(|| format!("{name} を取れない"))
    };
    let total = kb("MemTotal")?;
    Ok(Mac {
        free: (kb("MemAvailable")? * 100 / total.max(1)) as u32,
        pressure: NORMAL,
        memory_mb: total >> 10,
        swap_mb: kb("SwapTotal")?.saturating_sub(kb("SwapFree")?) >> 10,
        ..m
    })
}

/// 記録の1行
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Line {
    v: u32,
    pub at_ms: u64,
    #[serde(flatten)]
    pub ev: Event,
    pub look: Look,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Event {
    /// リードを立てた
    Started {
        task: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
        /// 余裕が無くても、人が始めた(人が自分で立てたか、人の言葉を添えた)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        human: bool,
        /// 待っているリードが、自分のもう1つのタスクとして始めた(`ticket take`)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        taken: bool,
    },
    /// 見送った
    Passed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        routine: Option<String>,
        /// 待っているリードが、自分のもう1つのタスクとして始めようとした
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        taken: bool,
    },
    /// 決まった間ごとか、余裕の無いものの種類が変わったときに見た。`ready` は、渡せるチケットの数
    Looked { ready: usize },
}

/// 記録の行のうち、始めた・見送ったものの、新しいほうから `n` 行(人に見せる文)
pub fn recent(data: &Path, n: usize) -> Result<Vec<String>> {
    let text = match std::fs::read(file(data)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let lines = text.split(|&c| c == b'\n').rev().filter_map(|l| serde_json::from_slice::<Line>(l).ok());
    let said = lines.filter_map(|l| {
        let what = match &l.ev {
            Event::Started { human: false, .. } => "始めた".into(),
            Event::Started { .. } => "人が始めた".into(),
            Event::Passed { .. } => format!("見送った:{}", l.look.why()),
            Event::Looked { .. } => return None,
        };
        Some(format!("{}\t{what}\t({})", crate::routine::time_label(l.at_ms), l.look.text()))
    });
    Ok(said.take(n).collect())
}

pub fn file(data: &Path) -> std::path::PathBuf {
    data.join("starts.jsonl")
}

pub fn record(data: &Path, at_ms: u64, ev: Event, look: Look) -> Result<()> {
    append_json(&file(data), &Line { v: LINE_VERSION, at_ms, ev, look })
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::UsageWindow;

    fn calm() -> Numbers {
        let mac = Mac { cores: 8, load: 5.1, free: 38, pressure: 1, memory_mb: 16384, swap_mb: 3174 };
        Numbers { mac: Some(mac), heavy_running: 1, heavy_waiting: 1, week: Some(18), ..Default::default() }
    }

    #[test]
    fn what_waits_for_people_does_not_keep_leads_from_coming_back() {
        let lack = |kind| Lack { kind, text: String::new() };
        let look =
            |kinds: &[Kind]| Look { numbers: Numbers::default(), lacks: kinds.iter().copied().map(lack).collect() };
        let kinds = |l: Vec<Lack>| l.iter().map(|l| l.kind).collect::<Vec<_>>();
        assert!(lacks_to_resume(&look(&[Kind::People, Kind::Gap]), 8, 7).is_empty());
        let short = [Kind::Memory, Kind::Cpu, Kind::Queue, Kind::Usage, Kind::Unknown];
        assert_eq!(kinds(lacks_to_resume(&look(&short), 8, 0)), short);
        // 戻したばかりのものも、上限に数える
        assert_eq!(kinds(lacks_to_resume(&look(&[]), 8, 8)), [Kind::Leads]);
    }

    #[test]
    fn a_lead_starts_only_when_everything_has_room() {
        let s = Settings::default();
        assert_eq!(judge(&s, &calm()), []);
        let with = |f: &dyn Fn(&mut Numbers)| {
            let mut n = calm();
            f(&mut n);
            judge(&s, &n).iter().map(|l| l.kind).collect::<Vec<_>>()
        };
        let mac = |f: fn(&mut Mac)| with(&|n: &mut Numbers| f(n.mac.as_mut().unwrap()));
        assert_eq!(mac(|m| m.load = 10.4), [Kind::Cpu]);
        assert_eq!(mac(|m| m.free = 24), [Kind::Memory]);
        assert_eq!(mac(|m| m.pressure = 2), [Kind::Memory]);
        assert_eq!(mac(|m| m.swap_mb = 7000), [Kind::Memory]);
        assert_eq!(with(&|n| n.heavy_waiting = 2), [Kind::Queue]);
        assert_eq!(with(&|n| n.week = Some(81)), [Kind::Usage]);
        assert_eq!(with(&|n| n.five_hours = Some(95)), [Kind::Usage]);
        assert_eq!(with(&|n| (n.asks, n.prs) = (5, 13)), [Kind::People, Kind::People]);
        assert_eq!(with(&|n| n.since_ms = Some(60_000)), [Kind::Gap]);
        // 待っているだけのリードは数えない
        assert_eq!(with(&|n| (n.busy, n.idle) = (7, 9)), []);
        assert_eq!(with(&|n| n.busy = 8), [Kind::Leads]);
    }

    #[test]
    fn usage_that_is_not_known_is_a_lack() {
        const NOW: u64 = 1_798_000_000_000;
        let week = |used, resets| UsageWindow { name: WEEKLY.into(), used, resets_ms: Some(resets) };
        let of =
            |at_ms, windows, why| AgentUsage { agent: Agent::Claude, windows, at_ms: Some(at_ms), why, banked: None };
        let look = |u: Option<&[AgentUsage]>| {
            let mut n = Numbers::default();
            let lacks = usage_into(&mut n, Agent::Claude, u, NOW);
            (n.week, lacks.iter().map(|l| l.kind).collect::<Vec<_>>())
        };
        assert_eq!(look(Some(&[of(NOW, vec![week(90, NOW + 1)], None)])), (Some(90), vec![]));
        // 数字を取ったあとに戻った
        assert_eq!(look(Some(&[of(NOW - 9, vec![week(90, NOW - 1)], None)])), (Some(0), vec![]));
        for u in [
            vec![],
            vec![of(NOW, vec![], None)],
            vec![of(NOW - FRESH - 1, vec![week(1, NOW + 1)], None)],
            vec![of(NOW, vec![week(1, NOW + 1)], Some("だめ".into()))],
        ] {
            assert_eq!(look(Some(&u)), (None, vec![Kind::Unknown]), "{u:?}");
        }
        // 使用量を聞かない設定なら見ない
        assert_eq!(look(None), (None, vec![]));
    }

    #[test]
    fn settings_keep_the_default_of_what_is_not_written() {
        let s = Settings::parse("max_leads = 3\n[room]\nload = 2\n").unwrap();
        assert_eq!((s.max_leads, s.room.load, s.room.free), (3, 2.0, Limits::default().free));
        assert_eq!(Settings::parse("").unwrap(), Settings::default());
        assert!(Settings::parse("[room]\nlaod = 1\n").is_err());
        assert!(Settings::parse("[room]\nload = 0\n").is_err());
    }

    #[test]
    fn this_machine_can_be_measured() {
        let m = mac().unwrap();
        assert!(m.cores > 0 && m.memory_mb > 0 && (1..=100).contains(&m.free) && m.pressure > 0, "{m:?}");
    }
}

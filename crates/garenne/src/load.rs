//! Mac の重さの記録。負荷・CPU・メモリを短い間で見て、「どの仕事の、何が」重いかにまとめ、時刻つきで残す。あとで
//! 「この時間は、なぜ重かったか」を見返すため(`garenne load`)。集めるのは本体(`server/load.rs`)。
//!
//! プロセスは `ps` で見る。Nix のビルドはほかのユーザー(`_nixbld`)で動き、その CPU とメモリは直には読めないため
//! (`ps` は root で動く。800 個で CPU 0.02 秒ほど)。

use crate::room::Mac;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

const VERSION: u32 = 1;
/// 残す日数
const KEEP_DAYS: u64 = 14;
const DAY_MS: u64 = 86_400_000;
/// 上位として残す数
const TOPS: usize = 8;
/// 上位は、ふだんは1分ごとに残す(毎回だと、記録が大きくなる)
const TOPS_EVERY_MS: u64 = 60_000;
/// 負荷がコアの数のこの倍を、続けてこの回数超えたら、跳ねたとみなす
const SPIKE_TIMES: f64 = 3.0;
const SPIKE_LOOKS: u32 = 3;

/// どのタスクか。片付いたあとでも読めるように、題も残す
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Work {
    pub id: String,
    pub title: String,
}

/// 重さの持ち主
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Owner {
    /// 重い処理の列で流しているもの
    Job {
        id: u64,
        cmd: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<Work>,
    },
    /// ワークフローの段(列に載らないもの)
    Step { step: String, task: Work },
    /// セッション(エージェントと、その子)
    Session {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<Work>,
    },
    /// どの仕事のものか分からない Nix のビルド
    Nix,
    /// iPhone のシミュレータ(中で動くもの全部)。`task` は、立ってから使っていた仕事のうち、最後に見えたもの(分からなければ無し。
    /// 見る間より短く使ったものは、見えない)
    Simulator {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task: Option<Work>,
    },
    /// macOS(Linux なら OS)のもの。`top` は、重いものの名前
    System { top: Vec<String> },
    /// ほかのアプリやコマンド
    App { name: String },
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Top {
    #[serde(flatten)]
    pub owner: Owner,
    /// 1コアを使い切ると 100
    pub cpu: u32,
    pub memory_mb: u64,
    pub procs: u32,
}

/// 記録の1行
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Sample {
    v: u32,
    pub at_ms: u64,
    /// 1分の平均の負荷
    pub load: f64,
    /// Mac の全部のコアのうち、使っている割合(%)。初めの1回は分からない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<u32>,
    pub cores: u32,
    pub free: u32,
    pub pressure: u32,
    pub swap_mb: u64,
    /// 負荷が続けて高い
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spike: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tops: Vec<Top>,
    /// これを集めるのに使った CPU(マイクロ秒。`ps` の分も)
    pub cost_us: u64,
}

/// `ps` の1行
#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub memory_mb: f64,
    /// 立ってから使った CPU(ミリ秒)
    pub cpu_ms: u64,
    /// 実行ファイルの場所(Linux では名前だけ)
    pub path: String,
}

pub fn parse_ps(text: &str) -> Vec<Proc> {
    let line = |l: &str| {
        let mut rest = l.trim_start();
        let mut next = || {
            let (word, left) = rest.split_once(char::is_whitespace)?;
            rest = left.trim_start();
            Some(word)
        };
        let (pid, parent, kb, time) = (next()?, next()?, next()?, next()?);
        Some(Proc {
            pid: pid.parse().ok()?,
            parent: parent.parse().ok()?,
            memory_mb: kb.parse::<f64>().ok()? / 1024.0,
            cpu_ms: cpu_time(time)?,
            path: rest.trim_end().to_string(),
        })
    };
    text.lines().filter_map(line).collect()
}

/// `[[日-]時:]分:秒[.小数]`
fn cpu_time(s: &str) -> Option<u64> {
    let (days, s) = s.split_once('-').map_or((Some(0), s), |(d, s)| (d.parse::<u64>().ok(), s));
    let mut sec = 0.0;
    for part in s.split(':') {
        sec = sec * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(days? * DAY_MS + (sec * 1000.0).round() as u64)
}

/// プロセスを仕事に結び付けるための、今の様子
#[derive(Default)]
pub struct Known {
    /// 列で流しているものと、ワークフローの段のプロセスと、その仕事
    pub jobs: HashMap<u32, Owner>,
    /// セッションのプロセスと、その仕事
    pub sessions: HashMap<u32, Owner>,
}

/// 前に見たときからの差で、持ち主ごとの重さを出す
#[derive(Default)]
pub struct Meter {
    /// 前に見たときの、プロセスごとの使った CPU
    last: Option<(u64, HashMap<u32, u64>)>,
    /// シミュレータを使っていた仕事。使い終わっても立ったままなので、覚えておく
    simulator: Option<Work>,
}

impl Meter {
    /// CPU の多い順(同じなら、メモリの多い順)。初めの1回は、差が取れないので空。`up_ms` は、寝ているあいだは進まず、時計を
    /// 直しても飛ばない時刻(寝ていた長さで割ると、起きてすぐの重さが小さく出る)
    pub fn take(&mut self, up_ms: u64, procs: &[Proc], known: &Known) -> Vec<Top> {
        let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
        if !procs.iter().any(|p| short(&p.path) == SIMULATOR_ROOT) {
            self.simulator = None;
        } else if let Some(w) = simulator_user(procs, &by_pid, known) {
            self.simulator = w;
        }
        let now = procs.iter().map(|p| (p.pid, p.cpu_ms)).collect();
        let Some((was_ms, was)) = self.last.replace((up_ms, now)) else { return Vec::new() };
        let span = up_ms.saturating_sub(was_ms).max(1);
        let nix = nix_owner(procs, &by_pid, known);
        #[derive(Default)]
        struct Sum {
            cpu_ms: u64,
            memory: f64,
            procs: u32,
            names: BTreeMap<String, u64>,
        }
        let mut sums: BTreeMap<Owner, Sum> = BTreeMap::new();
        for p in procs {
            // 前より減っていれば、同じ番号の別のプロセス。前に無ければ、あいだに立ったもの。どちらも、使った分の全部を数える
            let used = match was.get(&p.pid) {
                Some(b) if *b <= p.cpu_ms => p.cpu_ms - b,
                _ => p.cpu_ms,
            };
            let s = sums.entry(owner(p, &by_pid, known, &nix, &self.simulator)).or_default();
            s.cpu_ms += used;
            s.memory += p.memory_mb;
            s.procs += 1;
            *s.names.entry(short(&p.path)).or_default() += used;
        }
        let mut out: Vec<Top> = sums
            .into_iter()
            .map(|(mut owner, s)| {
                if let Owner::System { top } = &mut owner {
                    let mut names: Vec<_> = s.names.into_iter().filter(|(_, used)| *used > 0).collect();
                    names.sort_by_key(|(_, used)| std::cmp::Reverse(*used));
                    *top = names.into_iter().take(3).map(|(n, _)| n).collect();
                }
                let cpu = (s.cpu_ms as f64 * 100.0 / span as f64).round() as u32;
                Top { owner, cpu, memory_mb: s.memory.round() as u64, procs: s.procs }
            })
            .collect();
        out.sort_by_key(|t| std::cmp::Reverse((t.cpu, t.memory_mb)));
        out.truncate(TOPS);
        out
    }
}

/// Nix のビルドを頼んだ仕事。ビルドは nix-daemon の子になり、親をたどっても頼んだ仕事に着かないので、いま動いている `nix` の
/// コマンドが、どれも1つの仕事のものなら、それとする。ほか(2つ以上の仕事・人のターミナルなど)は、分からないとする
fn nix_owner(procs: &[Proc], all: &HashMap<u32, &Proc>, known: &Known) -> Owner {
    let client = |p: &&Proc| {
        let name = short(&p.path);
        name == "nix" || name == "darwin-rebuild" || (name.starts_with("nix-") && name != "nix-daemon")
    };
    let mut owners = procs.iter().filter(client).map(|p| owner(p, all, known, &Owner::Nix, &None));
    match owners.next() {
        Some(o @ (Owner::Job { .. } | Owner::Step { .. } | Owner::Session { .. })) if owners.all(|x| x == o) => o,
        _ => Owner::Nix,
    }
}

/// シミュレータの中の、いちばん上のプロセス
const SIMULATOR_ROOT: &str = "launchd_sim";

/// いまシミュレータを使っている仕事。使っているものが無ければ外側の None、1つの仕事に決まらなければ(2つ以上・人のターミナルなど)
/// 内側の None
fn simulator_user(procs: &[Proc], all: &HashMap<u32, &Proc>, known: &Known) -> Option<Option<Work>> {
    // `xcodebuild` は、実機や macOS 向けにも使うので、手がかりにしない
    let client = |p: &&Proc| short(&p.path) == "simctl";
    let mut works = procs.iter().filter(client).map(|p| match owner(p, all, known, &Owner::Nix, &None) {
        Owner::Job { task, .. } | Owner::Session { task, .. } => task,
        Owner::Step { task, .. } => Some(task),
        _ => None,
    });
    let first = works.next()?;
    Some(first.filter(|f| works.all(|w| w.as_ref() == Some(f))))
}

fn owner(p: &Proc, all: &HashMap<u32, &Proc>, known: &Known, nix: &Owner, simulator: &Option<Work>) -> Owner {
    let mut at = Some(p);
    // 親が輪になっていても止まるように、数を限る
    for _ in 0..64 {
        let Some(q) = at else { break };
        // 列で流しているものは、頼んだセッションの子でもあるので、近いほうを取る
        if let Some(o) = known.jobs.get(&q.pid).or_else(|| known.sessions.get(&q.pid)) {
            return o.clone();
        }
        if short(&q.path) == "nix-daemon" {
            return nix.clone();
        }
        // 中で動くものは、場所も名前もばらばらなので、いちばん上のもので見分ける。外で助けるもの(CoreSimulatorService など)も含める。
        // `simctl` も同じ所にあるが、頼んだ仕事のものなので、親をたどる
        let name = short(&q.path);
        let helper = ["/CoreSimulator.framework/", "/Simulator.app/"].iter().any(|d| q.path.contains(d));
        if name == SIMULATOR_ROOT || (helper && name != "simctl") {
            return Owner::Simulator { task: simulator.clone() };
        }
        at = all.get(&q.parent).copied();
    }
    if let Some(name) = app(&p.path) {
        return Owner::App { name };
    }
    if system(p) { Owner::System { top: Vec::new() } } else { Owner::App { name: short(&p.path) } }
}

fn short(path: &str) -> String {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path).to_string()
}

/// いちばん外の `.app` の名前(中の助けのプロセスも、そのアプリのものとする)。macOS に付いてくるものは除く
fn app(path: &str) -> Option<String> {
    let outer = &path[..path.find(".app/")?];
    (!path.starts_with("/System/Library/")).then(|| short(outer))
}

fn system(p: &Proc) -> bool {
    const DIRS: [&str; 6] = ["/System/", "/usr/libexec/", "/usr/sbin/", "/sbin/", "/Library/Apple/", "/usr/bin/"];
    // Linux の `ps` は場所を出さないので、根のプロセスの直の子を OS のものとする。macOS でも名前だけのものがあるが、それは
    // PATH から立てたもの(エージェントが残した開発サーバーなど)で、OS のものではない
    let bare = cfg!(not(target_os = "macos")) && !p.path.starts_with('/') && p.parent <= 2;
    bare || DIRS.iter().any(|d| p.path.starts_with(d))
}

/// 残すときの決まり(上位をいつ残すか・跳ねたか)
#[derive(Default)]
pub struct Keeper {
    high: u32,
    tops_ms: u64,
}

impl Keeper {
    pub fn line(&mut self, at_ms: u64, load: f64, cpu: Option<u32>, mac: &Mac, tops: Vec<Top>, cost_us: u64) -> Sample {
        self.high = if load > f64::from(mac.cores) * SPIKE_TIMES { self.high + 1 } else { 0 };
        let spike = self.high >= SPIKE_LOOKS;
        // 時計が戻ったときも残す(追いつくまで残らないことが無いように)
        let due = at_ms < self.tops_ms || at_ms - self.tops_ms >= TOPS_EVERY_MS;
        let tops = if (spike || due) && !tops.is_empty() {
            self.tops_ms = at_ms;
            tops
        } else {
            Vec::new()
        };
        let (cores, free, pressure, swap_mb) = (mac.cores, mac.free, mac.pressure, mac.swap_mb);
        let load = (load * 100.0).round() / 100.0;
        Sample { v: VERSION, at_ms, load, cpu, cores, free, pressure, swap_mb, spike, tops, cost_us }
    }
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("load")
}

/// その日のファイル(UTC の日で分ける。名前は、1970 年からの日の数)
fn file(data_dir: &Path, at_ms: u64) -> PathBuf {
    dir(data_dir).join(format!("{}.jsonl", at_ms / DAY_MS))
}

/// 1行足す。電源が落ちて最後の数行が消えても困らないので、同期はしない(10 秒ごとにディスクを起こさないように)
pub fn append(data_dir: &Path, s: &Sample) -> Result<()> {
    use std::io::Write;
    garenne_pty::create_private_dir(&dir(data_dir))?;
    let mut line = serde_json::to_vec(s)?;
    line.push(b'\n');
    let path = file(data_dir, s.at_ms);
    let mut f: std::fs::File =
        std::os::unix::fs::OpenOptionsExt::mode(std::fs::OpenOptions::new().append(true).create(true), 0o600)
            .open(&path)
            .with_context(|| format!("{} を開けない", path.display()))?;
    let len = f.metadata()?.len();
    // 途中まで書けたものを残すと、次の行とつながって、どちらも読めなくなる
    f.write_all(&line).inspect_err(|_| {
        let _ = f.set_len(len);
    })?;
    Ok(())
}

/// 古い日のものを消す
pub fn prune(data_dir: &Path, now_ms: u64) {
    let oldest = (now_ms / DAY_MS).saturating_sub(KEEP_DAYS);
    for e in std::fs::read_dir(dir(data_dir)).into_iter().flatten().flatten() {
        let name = e.file_name();
        let day = name.to_str().and_then(|n| n.strip_suffix(".jsonl")?.parse::<u64>().ok());
        if day.is_some_and(|d| d < oldest) {
            let _ = crate::discard::file(&e.path());
        }
    }
}

/// `from` から後ろの記録(読めない行は飛ばす)
pub fn read(data_dir: &Path, from_ms: u64, now_ms: u64) -> Vec<Sample> {
    let days = from_ms / DAY_MS..=now_ms / DAY_MS;
    let texts = days.filter_map(|d| std::fs::read(file(data_dir, d * DAY_MS)).ok());
    let mut out = Vec::new();
    for t in texts {
        let lines = t.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice::<Sample>(l).ok());
        out.extend(lines.filter(|s| s.at_ms >= from_ms));
    }
    out
}

/// 残っているうちの、最後の記録までの `span_ms`
pub fn last(data_dir: &Path, span_ms: u64) -> Vec<Sample> {
    let Some(at) = last_ms(data_dir) else { return Vec::new() };
    read(data_dir, at.saturating_sub(span_ms), at)
}

fn last_ms(data_dir: &Path) -> Option<u64> {
    let days = std::fs::read_dir(dir(data_dir)).ok()?.flatten();
    let day = |e: std::fs::DirEntry| e.file_name().to_str()?.strip_suffix(".jsonl")?.parse::<u64>().ok();
    let mut days: Vec<u64> = days.filter_map(day).collect();
    days.sort_unstable();
    days.into_iter().rev().find_map(|d| Some(read(data_dir, d * DAY_MS, d * DAY_MS).last()?.at_ms))
}

/// 1分の平均の負荷
pub fn load_now() -> Option<f64> {
    let mut l = [0f64; 1];
    (unsafe { libc::getloadavg(l.as_mut_ptr(), 1) } == 1).then_some(l[0])
}

/// 全部のコアの、使った時間と、全部の時間(刻み)
#[cfg(target_os = "macos")]
#[allow(deprecated)]
pub fn cpu_ticks() -> Option<(u64, u64)> {
    let mut n: libc::natural_t = 0;
    let mut info: libc::processor_info_array_t = std::ptr::null_mut();
    let mut len: libc::mach_msg_type_number_t = 0;
    let flavor = libc::PROCESSOR_CPU_LOAD_INFO;
    if unsafe { libc::host_processor_info(libc::mach_host_self(), flavor, &mut n, &mut info, &mut len) } != 0 {
        return None;
    }
    // コアごとに、使用者・システム・休み・nice の4つ
    let all = unsafe { std::slice::from_raw_parts(info, len as usize) };
    let (mut busy, mut total) = (0u64, 0u64);
    for c in all.chunks_exact(4) {
        let [user, sys, idle, nice] = [c[0], c[1], c[2], c[3]].map(|v| u64::from(v as u32));
        busy += user + sys + nice;
        total += user + sys + nice + idle;
    }
    let size = len as usize * size_of::<libc::integer_t>();
    unsafe { libc::vm_deallocate(libc::mach_task_self(), info as libc::vm_address_t, size as libc::vm_size_t) };
    Some((busy, total))
}

#[cfg(not(target_os = "macos"))]
pub fn cpu_ticks() -> Option<(u64, u64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let v: Vec<u64> = text.lines().next()?.split_whitespace().skip(1).take(8).filter_map(|w| w.parse().ok()).collect();
    let total: u64 = v.iter().sum();
    Some((total - v.get(3)? - v.get(4)?, total))
}

/// 前に見たときからの、使っている割合(%)
pub fn cpu_percent(was: Option<(u64, u64)>, now: Option<(u64, u64)>) -> Option<u32> {
    let ((b0, t0), (b1, t1)) = (was?, now?);
    let total = t1.checked_sub(t0).filter(|t| *t > 0)?;
    Some((b1.saturating_sub(b0) * 100 / total).min(100) as u32)
}

/// 見返すための文。`all` は見る範囲のもの。範囲に無ければ、呼ぶほうが、残っている最後のところ(`last`)を渡す
pub fn report(all: &[Sample], now_ms: u64) -> String {
    use std::fmt::Write;
    let Some(last) = all.last() else { return "記録がまだ無い\n".into() };
    let mut out = String::new();
    // 今日でないものは、日付も出す
    let day = |ms| crate::routine::time_label(ms).split(' ').next().map(str::to_string);
    let at = |ms| if day(ms) == day(now_ms) { crate::routine::clock_label(ms) } else { crate::routine::time_label(ms) };
    let cpu = |s: &Sample| s.cpu.map_or("-".into(), |c| format!("{c}%"));
    let _ = writeln!(
        out,
        "{}\t負荷 {:.1}(コア {})\tCPU {}\t空きメモリ {}%\tスワップ {:.1} GB",
        at(last.at_ms),
        last.load,
        last.cores,
        cpu(last),
        last.free,
        last.swap_mb as f64 / 1024.0
    );
    if now_ms.saturating_sub(last.at_ms) > 60_000 {
        out.push_str("(1分より前の数字。本体が止まっているか、集められていない)\n");
    }
    let tops = |out: &mut String, s: &Sample| {
        for t in &s.tops {
            let name = |task: &Option<Work>| task.as_ref().map(|t| format!("「{}」", t.title));
            let who = match &t.owner {
                Owner::Job { cmd, task, .. } => format!("{}{cmd}", name(task).unwrap_or_default()),
                Owner::Step { step, task } => format!("「{}」の段 {step}", task.title),
                Owner::Session { id, task } => {
                    format!("{}のセッション {id}", name(task).unwrap_or("タスクの外".into()))
                }
                Owner::Nix => "Nix のビルド(どの仕事のものか分からない)".into(),
                Owner::Simulator { task } => {
                    let by = name(task).map(|n| format!("(使っていた仕事 {n})"));
                    format!("iPhone のシミュレータ{}", by.unwrap_or_default())
                }
                Owner::System { top } => format!("OS({})", top.join("・")),
                Owner::App { name } => name.clone(),
            };
            // コマンドや題の中の改行で、別の行に見えないように
            let who = garenne_pty::visible_line(&who);
            let _ = writeln!(out, "  {:>4}%\t{:.1} GB\t{who}", t.cpu, t.memory_mb as f64 / 1024.0);
        }
    };
    if let Some(s) = all.iter().rev().find(|s| !s.tops.is_empty()) {
        let _ = writeln!(out, "重いもの({}。CPU は1コアで 100%)", at(s.at_ms));
        tops(&mut out, s);
    }
    for s in crate::monitor::spikes(all) {
        let _ = writeln!(out, "跳ねた:{}\t負荷 {:.1}\tCPU {}", at(s.at_ms), s.load, cpu(s));
        tops(&mut out, s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent: u32, cpu_ms: u64, path: &str) -> Proc {
        Proc { pid, parent, memory_mb: 100.0, cpu_ms, path: path.into() }
    }

    fn job(id: u64, cmd: &str) -> Owner {
        Owner::Job { id, cmd: cmd.into(), task: Some(Work { id: "t-a".into(), title: "題".into() }) }
    }

    #[test]
    fn ps_is_parsed() {
        let got = parse_ps(
            "  41992     1   5120   0:01.10 /nix/store/x/bin/nix-daemon\n 7 1 2048 1-02:03:04 /A B.app/Contents/MacOS/A B\nx\n",
        );
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].pid, got[0].cpu_ms, got[0].memory_mb), (41992, 1100, 5.0));
        assert_eq!((got[1].cpu_ms, &*got[1].path), (DAY_MS + 7_384_000, "/A B.app/Contents/MacOS/A B"));
    }

    #[test]
    fn processes_are_grouped_by_work() {
        let session = Owner::Session { id: "claude-a".into(), task: None };
        let known = Known { jobs: [(20, job(1, "nix flake check"))].into(), sessions: [(10, session.clone())].into() };
        let look = |k: u64| {
            vec![
                p(1, 0, 0, "/sbin/launchd"),
                p(10, 1, 100 * k, "/x/claude"),
                p(11, 10, 200 * k, "/bin/zsh"),
                // 列で流しているものは、頼んだセッションの子でも、仕事のほうに数える
                p(20, 11, 1000 * k, "/x/nix"),
                p(30, 1, 0, "/nix/store/x/bin/nix-daemon"),
                p(31, 30, 30_000 * k, "/nix/store/y/bin/rustc"),
                p(40, 1, 5000 * k, "/System/Library/X/mds"),
                p(41, 1, 0, "/usr/libexec/idle"),
                p(
                    50,
                    1,
                    100 * k,
                    "/Applications/Google Chrome.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper",
                ),
            ]
        };
        let mut m = Meter::default();
        assert!(m.take(0, &look(1), &known).is_empty());
        let got = m.take(10_000, &look(2), &known);
        let of = |o: &Owner| got.iter().find(|t| t.owner == *o).map(|t| (t.cpu, t.procs));
        assert_eq!(got[0].owner, job(1, "nix flake check"));
        assert_eq!(of(&job(1, "nix flake check")), Some((310, 3)));
        assert_eq!(of(&session), Some((3, 2)));
        assert_eq!(got[1].owner, Owner::System { top: vec!["mds".into()] });
        assert_eq!(of(&Owner::App { name: "Google Chrome".into() }), Some((1, 1)));
    }

    #[test]
    fn a_simulator_is_one_thing_and_remembers_who_used_it() {
        let known = Known { jobs: [(20, job(1, "scripts/ios.sh check"))].into(), ..Default::default() };
        let inside = |k: u64| {
            vec![
                p(70, 1, 0, "launchd_sim"),
                p(
                    71,
                    70,
                    3000 * k,
                    "/private/var/x/iOS.simruntime/Contents/Resources/RuntimeRoot/usr/libexec/diagnosticd",
                ),
                p(72, 70, 2000 * k, "/Users/a/Library/Developer/CoreSimulator/Devices/x/PosterApp.app/PosterApp"),
                p(73, 1, 1000 * k, "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/Versions/A/x/Service"),
            ]
        };
        let user = || {
            vec![
                p(20, 1, 0, "/bin/sh"),
                p(
                    21,
                    20,
                    0,
                    "/Library/Developer/PrivateFrameworks/CoreSimulator.framework/Versions/A/Resources/bin/simctl",
                ),
            ]
        };
        let mut m = Meter::default();
        m.take(0, &[inside(1), user()].concat(), &known);
        // 使い終わっても、立っているあいだは覚えている
        let got = m.take(10_000, &inside(2), &Known::default());
        let task = Some(Work { id: "t-a".into(), title: "題".into() });
        assert_eq!((got.len(), &got[0].owner, got[0].cpu, got[0].procs), (1, &Owner::Simulator { task }, 60, 4));
        // 仕事に結び付かないものが使ったら、前の仕事のものとは言わない
        let person = [p(9, 1, 0, "/bin/zsh"), p(22, 9, 0, "/x/CoreSimulator.framework/bin/simctl")];
        let got = m.take(15_000, &[&inside(3)[..], &person].concat(), &Known::default());
        assert!(got.iter().any(|t| t.owner == Owner::Simulator { task: None }), "{got:?}");
        m.take(20_000, &[], &Known::default());
        let got = m.take(30_000, &inside(3), &Known::default());
        assert_eq!(got[0].owner, Owner::Simulator { task: None });
    }

    #[test]
    fn nix_builds_belong_to_the_only_work_running_nix() {
        let known =
            Known { jobs: [(20, job(1, "scripts/check.sh")), (21, job(2, "nix build"))].into(), ..Default::default() };
        let of = |clients: &[(u32, u32)]| {
            let mut procs = vec![p(20, 1, 0, "/bin/sh"), p(21, 1, 0, "nix"), p(9, 1, 0, "/bin/zsh")];
            procs.retain(|p| clients.iter().any(|c| c.1 == p.pid || c.0 == p.pid));
            procs.extend(
                clients.iter().filter(|c| c.0 != c.1).map(|(pid, parent)| p(*pid, *parent, 0, "/nix/store/x/bin/nix")),
            );
            nix_owner(&procs, &procs.iter().map(|p| (p.pid, p)).collect(), &known)
        };
        // スクリプトの中で流していても、分かる
        assert_eq!(of(&[(30, 20)]), job(1, "scripts/check.sh"));
        assert_eq!(of(&[(30, 20), (31, 20)]), job(1, "scripts/check.sh"));
        assert_eq!(of(&[(30, 20), (21, 21)]), Owner::Nix);
        // 人のターミナルで流したもの
        assert_eq!(of(&[(32, 9)]), Owner::Nix);
        assert_eq!(of(&[(30, 20), (32, 9)]), Owner::Nix);
        assert_eq!(of(&[]), Owner::Nix);
        let shell = [p(20, 1, 0, "/bin/sh"), p(30, 20, 0, "nix"), p(33, 9, 0, "/nix/store/x/bin/nix-shell")];
        assert_eq!(nix_owner(&shell, &shell.iter().map(|p| (p.pid, p)).collect(), &known), Owner::Nix);
    }

    #[test]
    fn a_reused_pid_is_counted_from_zero() {
        let mut m = Meter::default();
        m.take(0, &[p(5, 1, 9000, "/x/a")], &Known::default());
        let got = m.take(10_000, &[p(5, 1, 1000, "/x/b"), p(6, 1, 2000, "/x/b")], &Known::default());
        assert_eq!(got[0].cpu, 30);
    }

    #[test]
    fn tops_are_kept_every_minute_and_while_spiking() {
        let mac = Mac { cores: 8, ..Default::default() };
        let tops = || vec![Top { owner: Owner::Nix, cpu: 1, memory_mb: 1, procs: 1 }];
        let mut k = Keeper::default();
        let mut at = |s: u64, load: f64| {
            let l = k.line(1_000_000 + s * 1000, load, None, &mac, tops(), 0);
            (l.spike, !l.tops.is_empty())
        };
        assert_eq!(at(0, 5.0), (false, true));
        assert_eq!(at(10, 5.0), (false, false));
        assert_eq!(
            [at(20, 90.0), at(30, 90.0), at(40, 90.0), at(50, 90.0)],
            [(false, false), (false, false), (true, true), (true, true)]
        );
        assert_eq!(at(60, 5.0), (false, false));
        assert_eq!(at(110, 5.0), (false, true));
        // 時計が戻った
        assert_eq!([at(20, 5.0), at(30, 5.0)], [(false, true), (false, false)]);
    }

    #[test]
    fn a_spike_is_reported_once_at_its_highest() {
        let mac = Mac { cores: 8, ..Default::default() };
        let mut k = Keeper::default();
        let tops = || vec![Top { owner: job(1, "nix build"), cpu: 310, memory_mb: 2048, procs: 3 }];
        let loads = [90.0, 90.0, 90.0, 200.0, 150.0, 5.0];
        let all: Vec<Sample> =
            loads.iter().zip(1u64..).map(|(l, i)| k.line(i * 10_000, *l, Some(80), &mac, tops(), 0)).collect();
        let got = report(&all, 60_000);
        assert_eq!(got.matches("跳ねた:").count(), 1, "{got}");
        assert!(got.contains("負荷 200.0") && got.contains("310%\t2.0 GB\t「題」nix build"), "{got}");
        assert!(report(&all, 600_000).contains("1分より前の数字"));
        // 日をまたいだものには、日付を付ける
        let day = crate::routine::time_label(40_000);
        assert!(day.contains('/') && report(&all, 3 * DAY_MS).contains(&format!("跳ねた:{day}")), "{day}");
        assert_eq!(report(&[], 0), "記録がまだ無い\n");
        let odd = vec![Top { owner: job(1, "sh -c 'a\n跳ねた:9:00\tb'"), cpu: 1, memory_mb: 1, procs: 1 }];
        let one = Keeper::default().line(60_000, 1.0, None, &mac, odd, 0);
        assert_eq!(report(&[one], 60_000).lines().count(), 3);
    }

    #[test]
    fn records_are_split_by_day_and_old_ones_are_removed() {
        let d = std::env::temp_dir().join(format!("garenne-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        garenne_pty::create_private_dir(&d).unwrap();
        let mut k = Keeper::default();
        let days = [1, 20, 21];
        for day in days {
            append(&d, &k.line(day * DAY_MS + 5, 1.0, None, &Mac::default(), Vec::new(), 0)).unwrap();
        }
        assert_eq!(read(&d, 0, 22 * DAY_MS).len(), 3);
        assert_eq!(read(&d, 20 * DAY_MS + 6, 22 * DAY_MS).len(), 1);
        assert_eq!(last(&d, 60_000).iter().map(|s| s.at_ms).collect::<Vec<_>>(), [21 * DAY_MS + 5]);
        prune(&d, 21 * DAY_MS);
        assert_eq!(read(&d, 0, 22 * DAY_MS).len(), 2);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_server_left_by_an_agent_is_not_the_os() {
        let mut m = Meter::default();
        let look = |k: u64| [p(5, 1, 1000 * k, "node"), p(6, 1, 1000 * k, "/usr/libexec/x")];
        m.take(0, &look(1), &Known::default());
        let got = m.take(10_000, &look(2), &Known::default());
        assert!(got.iter().any(|t| t.owner == Owner::App { name: "node".into() }), "{got:?}");
    }

    #[test]
    fn cpu_is_a_share_of_all_cores() {
        assert_eq!(cpu_percent(Some((100, 1000)), Some((400, 1400))), Some(75));
        assert_eq!(cpu_percent(None, Some((400, 1400))), None);
        assert_eq!(cpu_percent(Some((1, 5)), Some((1, 5))), None);
        assert!(cpu_ticks().is_some_and(|(busy, total)| busy <= total && total > 0));
    }
}

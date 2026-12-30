//! Claude と Codex のサブスクリプションの使用量(週の枠・5時間の枠)を、公式の CLI に聞く。
//!
//! トークンや資格情報のファイルには触らない。聞いても使用量は減らず、会話の記録も残らない(Claude Code 2.1.358・
//! Codex 0.180.0 で確かめた)。
//!
//! - Claude:`claude -p /usage`。人に見せる文しか無いので、決まった形の行(`Current week (all models): 12% used · resets …`)
//!   だけを読む。`TZ=UTC` で流し、戻る時刻を UTC で書かせる。
//! - Codex:`codex app-server` の `account/rateLimits/read`(experimental)。割合と時刻が数で返る。
//!
//! 形が変わって読めなければ「分からない」とする(0% とは見せない)。CLI の答えには残高なども入るので、答えそのものは記録にも
//! エラーにも出さない(ためてあるリセットの1件ごとの中身と、Claude の答えの、リセットのことを書いた読めない行だけは、形を知るために
//! そのまま残す)。
//!
//! 記録は `<データの置き場>/usage.jsonl`。数字かわけが変わったときと、変わらなくても1時間ごとに、1行足す。

use crate::auth::{Limit, ask};
use crate::session::{Agent, CODEX_PROVIDER};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// 使用量の枠の1つ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct UsageWindow {
    /// 人に見せる名前(「週」「5時間」「週(Fable)」など)
    pub name: String,
    /// 使った割合(%)
    pub used: u32,
    /// 0% に戻る時刻(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_ms: Option<u64>,
}

/// ためてあるリセット(使うと、使った割合が 0% に戻る。使うのは人で、garenne からは使わない)。答えに入っていたとおりに残す
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, JsonSchema)]
pub struct Banked {
    /// 使える数。0 でも残す(取れなかったのと見分ける)
    pub count: u32,
    /// 1件ごとの中身。形が変わっても、来たものをそのまま残す。`count` より少ないことがある
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credits: Vec<Value>,
}

impl Banked {
    fn view(&self) -> BankedResets {
        let usable = |c: &&Value| c["status"].as_str().is_none_or(|s| s == "available");
        let at = |c: &Value| c["expiresAt"].as_u64().and_then(|s| s.checked_mul(1000));
        let mut expires_ms: Vec<u64> = self.credits.iter().filter(usable).filter_map(at).collect();
        expires_ms.sort_unstable();
        expires_ms.truncate(self.count as usize);
        BankedResets { count: self.count, expires_ms }
    }
}

/// ためてあるリセットの、数と期限
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, JsonSchema)]
pub struct BankedResets {
    pub count: u32,
    /// 期限の分かっているものの、期限(早いものから)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expires_ms: Vec<u64>,
}

/// 期限がこれより近いのに使っていないリセットは、知らせる。時間で決めるわけ:期限そのものが時刻で、過ぎると使えなくなる
pub const EXPIRES_SOON: u64 = 48 * HOUR;

impl BankedResets {
    /// もうすぐ期限の来るもの
    pub fn expiring(&self, now: u64) -> impl Iterator<Item = u64> {
        self.expires_ms.iter().copied().filter(move |at| *at > now && *at <= now + EXPIRES_SOON)
    }
}

/// エージェントごとの使用量
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct AgentUsage {
    pub agent: Agent,
    /// 最後に取れた数字(まだ取れたことが無ければ空)
    pub windows: Vec<UsageWindow>,
    /// その数字を取った時刻
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
    /// 最後に聞いたときに取れなかったわけ(取れたなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// ためてあるリセット(答えに無ければ無し。0 件なら `count` が 0)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banked: Option<BankedResets>,
}

/// 記録の1行
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Line {
    pub at_ms: u64,
    pub agent: Agent,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<UsageWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banked: Option<Banked>,
    /// リセットのことを書いているのに、読めなかった行(Claude にもためる仕組みができたら、形が分かるように)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<String>,
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, None)
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(0)
}

pub fn file(data: &Path) -> PathBuf {
    data.join("usage.jsonl")
}

/// 記録の行(古いものから)。読めない行は飛ばす
pub fn lines(data: &Path) -> anyhow::Result<Vec<Line>> {
    let text = match std::fs::read(file(data)) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    Ok(text.split(|&c| c == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect())
}

const HOUR: u64 = 3_600_000;

/// 1つの枠が、1度戻って次の回になったと見なす、戻る時刻のずれ(同じ回でも、答えるたびに少しずれうる)
const NEXT_ROUND: u64 = HOUR;

/// 今の数字と、記録に足した最後の行
#[derive(Default)]
pub struct Usage {
    now: BTreeMap<&'static str, AgentUsage>,
    kept: BTreeMap<&'static str, Line>,
}

impl Usage {
    /// 前の本体が残した最後の数字から始める
    pub fn load(data: &Path) -> anyhow::Result<Usage> {
        let mut u = Usage::default();
        crate::store::read_repaired(&file(data))?;
        for l in lines(data)? {
            u.apply(&l);
            u.kept.insert(l.agent.name(), l);
        }
        Ok(u)
    }

    pub fn all(&self) -> Vec<AgentUsage> {
        self.now.values().cloned().collect()
    }

    fn apply(&mut self, l: &Line) {
        let a = self.now.entry(l.agent.name()).or_insert_with(|| AgentUsage {
            agent: l.agent,
            windows: Vec::new(),
            at_ms: None,
            why: None,
            banked: None,
        });
        a.why = l.why.clone();
        // 取れなかったときは、前の数字と、それを取った時刻を残す
        if l.why.is_none() {
            (a.windows, a.at_ms) = (l.windows.clone(), Some(l.at_ms));
            a.banked = l.banked.as_ref().map(Banked::view);
        }
    }

    /// もう CLI が入っていない
    pub fn forget(&mut self, agent: Agent) {
        self.now.remove(agent.name());
    }

    /// 聞いた結果を入れる。記録に足す行なら true
    pub fn take(&mut self, l: Line) -> bool {
        self.apply(&l);
        let same = |k: &Line| {
            // 戻る時刻は答えるたびに少しずれうるので、次の回になったかだけを見る
            let windows = k.windows.len() == l.windows.len()
                && k.windows
                    .iter()
                    .zip(&l.windows)
                    .all(|(a, b)| a.name == b.name && a.used == b.used && !later_round(a.resets_ms, b.resets_ms));
            // 読めない行は、時刻などで毎回変わりうるので、はじめて出たかだけを見る
            let read = k.banked == l.banked && k.unread.is_empty() == l.unread.is_empty();
            k.why == l.why && windows && read && l.at_ms.saturating_sub(k.at_ms) < HOUR
        };
        if self.kept.get(l.agent.name()).is_some_and(same) {
            return false;
        }
        self.kept.insert(l.agent.name(), l);
        true
    }
}

/// `agent` の使用量を聞く。CLI が入っていなければ `None`
pub fn read(agent: Agent, env: &BTreeMap<String, String>, cwd: &Path, now: u64) -> Option<Line> {
    let program = match agent {
        // 声かけに使うのと同じもの(`GARENNE_CODEX_BIN` か PATH)
        Agent::Codex => crate::codex::find_codex()?,
        Agent::Claude => {
            let name = &crate::adapter::Adapter::of(agent).command[0];
            std::env::split_paths(env.get("PATH")?).map(|d| d.join(name)).find(|p| p.is_file())?
        }
    };
    let mut cmd = Command::new(program);
    cmd.env_clear().envs(env).current_dir(cwd);
    let got = match agent {
        Agent::Claude => claude(cmd, now),
        Agent::Codex => codex(cmd),
    };
    let (got, why) = got.map_or_else(|why| (Answer::default(), Some(why)), |a| (a, None));
    Some(Line { at_ms: now, agent, windows: got.windows, why, banked: got.banked, unread: got.unread })
}

/// CLI の答えから読んだもの
#[derive(Default)]
struct Answer {
    windows: Vec<UsageWindow>,
    banked: Option<Banked>,
    unread: Vec<String>,
}

const WAIT: Duration = Duration::from_secs(30);

/// 人に見せる名前にしてよい長さ
const MAX_NAME: usize = 40;

fn claude(mut cmd: Command, now: u64) -> Result<Answer, String> {
    // 会話の記録を残さず、人の設定・hook・MCP サーバーも読まない
    cmd.args(["-p", "/usage", "--output-format", "json", "--no-session-persistence"]);
    cmd.args(["--setting-sources", "", "--strict-mcp-config"]).env("TZ", "UTC");
    let a = ask(cmd, Limit::new(WAIT))?;
    let v: Value = serde_json::from_slice(&a.out).map_err(|_| "claude の答えを読めない")?;
    let text = v["result"].as_str().unwrap_or("");
    let windows = claude_windows(text, now);
    if !a.ok || windows.is_empty() {
        return Err("claude の答えに、使用量の行が無い".into());
    }
    Ok(Answer { windows, banked: None, unread: unread(text, now) })
}

/// 残しておく、読めない行の数と長さ
const MAX_UNREAD: (usize, usize) = (5, 200);

/// リセットのことを書いているのに、枠として読めない行。ほかの行(使い方の内訳など)は残さない
fn unread(text: &str, now: u64) -> Vec<String> {
    let odd = |l: &&str| l.to_ascii_lowercase().contains("reset") && claude_windows(l, now).is_empty();
    let cut = |l: &str| crate::visible_line(l.trim()).chars().take(MAX_UNREAD.1).collect();
    text.lines().filter(odd).take(MAX_UNREAD.0).map(cut).collect()
}

/// `Current week (all models): 13% used · day 2 of 7 · resets Jan 1, 2027 at 2pm (UTC)` の形の行を読む
fn claude_windows(text: &str, now: u64) -> Vec<UsageWindow> {
    let one = |l: &str| {
        let (label, rest) = l.trim().strip_prefix("Current ")?.split_once(": ")?;
        let used = rest.split_once("% used")?.0.trim().parse::<f64>().ok().filter(|u| (0.0..=1000.0).contains(u))?;
        let name = match label {
            "session" => "5時間".into(),
            "week (all models)" | "week" => "週".into(),
            _ => match label.strip_prefix("week (").and_then(|l| l.strip_suffix(')')) {
                Some(of) => format!("週({of})"),
                None => label.to_string(),
            },
        };
        let resets_ms = rest.split_once("resets ").and_then(|(_, at)| utc_time(at, now));
        Some(UsageWindow { name: short(&name), used: used as u32, resets_ms })
    };
    text.lines().filter_map(one).collect()
}

fn short(s: &str) -> String {
    crate::visible_line(s).chars().take(MAX_NAME).collect()
}

/// いま戻るところと見なす、過ぎた長さ
const JUST_NOW: u64 = 5 * 60_000;

/// `Jan 1, 2027 at 2pm (UTC)`・`Jan 1 at 2:59pm (UTC)`・`2:59pm (UTC)`。年や日が無ければ、`now` のあとで最初に来るもの
fn utc_time(s: &str, now: u64) -> Option<u64> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let s = s.split_once("(UTC)")?.0.trim();
    let (day, clock) = match s.split_once(" at ") {
        Some((d, c)) => (Some(d), c),
        None => (None, s),
    };
    let clock = clock.trim().to_ascii_lowercase();
    let (hm, pm) = match (clock.strip_suffix("am"), clock.strip_suffix("pm")) {
        (Some(c), _) => (c, false),
        (_, Some(c)) => (c, true),
        _ => return None,
    };
    let (h, m) = hm.trim().split_once(':').unwrap_or((hm.trim(), "0"));
    let (h, m): (i32, i32) = (h.parse().ok()?, m.parse().ok()?);
    if !(1..=12).contains(&h) || !(0..60).contains(&m) {
        return None;
    }
    let mut t: libc::tm = unsafe { std::mem::zeroed() };
    let secs = libc::time_t::try_from(now / 1000).ok()?;
    if unsafe { libc::gmtime_r(&secs, &mut t) }.is_null() {
        return None;
    }
    (t.tm_hour, t.tm_min, t.tm_sec) = (h % 12 + if pm { 12 } else { 0 }, m, 0);
    let mut year_known = false;
    if let Some(day) = day {
        let (day, year) = match day.split_once(',') {
            Some((d, y)) => (d, Some(y.trim().parse::<i32>().ok()?)),
            None => (day, None),
        };
        let (month, d) = day.trim().split_once(' ')?;
        t.tm_mon = MONTHS.iter().position(|m| month.starts_with(m))? as i32;
        t.tm_mday = d.trim().parse().ok().filter(|d| (1..=31).contains(d))?;
        year_known = year.is_some();
        t.tm_year = year.map_or(t.tm_year, |y| y - 1900);
    }
    let ms = |mut t: libc::tm| u64::try_from(unsafe { libc::timegm(&mut t) }).ok().map(|s| s * 1000);
    let at = ms(t)?;
    // 分までしか書かれないので、いま戻るところのものは、少し前の時刻に見える
    if at + JUST_NOW >= now || year_known {
        return Some(at);
    }
    if day.is_some() {
        t.tm_year += 1;
    } else {
        t.tm_mday += 1;
    }
    ms(t)
}

fn codex(mut cmd: Command) -> Result<Answer, String> {
    cmd.args(["-c", CODEX_PROVIDER, "app-server"]);
    let hello = json!({ "id": 1, "method": "initialize", "params": {
        "clientInfo": { "name": "garenne", "title": "garenne", "version": env!("CARGO_PKG_VERSION") } } });
    let ask = [hello, json!({ "method": "initialized" }), json!({ "id": 2, "method": "account/rateLimits/read" })];
    let answer = talk(cmd, &ask, 2)?;
    let windows = codex_windows(&answer["result"]);
    if windows.is_empty() {
        return Err("codex の答えに、使用量が無い".into());
    }
    Ok(Answer { windows, banked: codex_banked(&answer["result"]), unread: Vec::new() })
}

/// 残しておく、ためてあるリセットの数
const MAX_CREDITS: usize = 50;

/// ためてあるリセット。答えに無ければ無し(0 件とはしない)
fn codex_banked(r: &Value) -> Option<Banked> {
    let b = &r["rateLimitResetCredits"];
    let credits: Vec<Value> = b["credits"].as_array().into_iter().flatten().take(MAX_CREDITS).cloned().collect();
    let count = match b["availableCount"].as_u64() {
        Some(n) => u32::try_from(n).unwrap_or(u32::MAX),
        None if b["credits"].is_array() => credits.len() as u32,
        None => return None,
    };
    Some(Banked { count, credits })
}

/// JSON の1行ずつでやりとりする相手に `say` を送り、`id` の答えを待つ。答えが来たら(来なくても)、相手を止める
fn talk(mut cmd: Command, say: &[Value], id: u64) -> Result<Value, String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("codex を流せない: {}", e.kind()))?;
    let (tx, rx) = std::sync::mpsc::channel();
    let (mut stdin, stdout) = (child.stdin.take(), child.stdout.take());
    std::thread::spawn(move || {
        // 長すぎる答えは、途中で切れて読めないものとして扱う
        let lines = stdout.into_iter().flat_map(|s| BufReader::new(s.take(4 << 20)).lines());
        for l in lines.map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&l)
                && v["id"] == id
            {
                let _ = tx.send(v);
                return;
            }
        }
    });
    let lines: String = say.iter().map(|v| format!("{v}\n")).collect();
    // 書いたあとも、答えが来るまで閉じない(閉じると、相手は答える前に終わる)
    let wrote = stdin.as_mut().is_some_and(|s| s.write_all(lines.as_bytes()).is_ok());
    let got = if wrote { rx.recv_timeout(WAIT).ok() } else { None };
    drop(stdin);
    crate::runner::kill_group(child.id());
    let _ = child.wait();
    got.ok_or_else(|| "codex app-server が答えない".into())
}

fn codex_windows(r: &Value) -> Vec<UsageWindow> {
    let mut out = Vec::new();
    let mut add = |limit: &Value| {
        // いつもの枠のほかに、モデルごとの枠があることがある
        let of = match limit["limitId"].as_str() {
            None | Some("codex") => String::new(),
            Some(id) => format!("({})", limit["limitName"].as_str().unwrap_or(id)),
        };
        for w in [&limit["primary"], &limit["secondary"]] {
            let Some(used) = w["usedPercent"].as_u64().filter(|u| *u <= 1000) else { continue };
            let name = match w["windowDurationMins"].as_u64() {
                Some(10_080) => "週".into(),
                Some(m) if m > 0 && m % 1440 == 0 => format!("{}日", m / 1440),
                Some(m) if m > 0 && m % 60 == 0 => format!("{}時間", m / 60),
                Some(m) => format!("{m}分"),
                None => "枠".into(),
            };
            let resets_ms = w["resetsAt"].as_u64().and_then(|s| s.checked_mul(1000));
            out.push(UsageWindow { name: short(&format!("{name}{of}")), used: used as u32, resets_ms });
        }
    };
    match r["rateLimitsByLimitId"].as_object().filter(|m| !m.is_empty()) {
        Some(all) => all.values().for_each(&mut add),
        None => add(&r["rateLimits"]),
    }
    out
}

/// ある期間に、枠をどれだけ使ったか
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Spent {
    pub agent: String,
    pub name: String,
    /// 増えた割合の合計(%。途中で 0% に戻っても足し続けるので、100 を超えることがある)
    pub spent: u32,
    /// 期間の中でいちばん高かった割合
    pub peak: u32,
}

/// 同じ回のうちの、丸めなどでの揺れと見なす下がり方。これより下がったら、早めに 0% に戻されたと見なす
pub(crate) const WOBBLE: u32 = 5;

/// 記録の行(古いものから)から、期間に増えた分を数える
pub fn spent(lines: &[Line], within: impl Fn(u64) -> bool) -> Vec<Spent> {
    // 枠ごとの、今の回でいちばん高かった割合と、戻る時刻(揺れて下がって上がった分を、二重に数えないように)
    let mut round: BTreeMap<(&str, &str), (u32, Option<u64>)> = BTreeMap::new();
    let mut all: BTreeMap<(&str, &str), Spent> = BTreeMap::new();
    for l in lines {
        for w in &l.windows {
            let key = (l.agent.name(), w.name.as_str());
            let before = round.get(&key).copied();
            let next = before.is_some_and(|(high, resets)| w.used + WOBBLE < high || later_round(resets, w.resets_ms));
            let high = before.filter(|_| !next).map_or(0, |b| b.0);
            round.insert(key, (high.max(w.used), w.resets_ms.or(before.and_then(|b| b.1))));
            if !within(l.at_ms) {
                continue;
            }
            let s = all.entry(key).or_insert_with(|| Spent {
                agent: key.0.into(),
                name: key.1.into(),
                ..Default::default()
            });
            s.peak = s.peak.max(w.used);
            // はじめて見た割合は、いつ使った分か分からないので数えない
            if before.is_some() {
                s.spent += w.used.saturating_sub(high);
            }
        }
    }
    all.into_values().collect()
}

/// 戻る時刻が `a` から `b` に変わったのは、次の回になったからか
pub(crate) fn later_round(a: Option<u64>, b: Option<u64>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if b > a + NEXT_ROUND)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-27 05:56:00 UTC
    const NOW: u64 = 1_798_350_960_000;

    fn w(name: &str, used: u32, resets_ms: Option<u64>) -> UsageWindow {
        UsageWindow { name: name.into(), used, resets_ms }
    }

    #[test]
    fn claude_lines_are_read_and_the_rest_is_left() {
        let text = "You are currently using your subscription to power your Claude Code usage\n\n\
            Current session: 41% used · resets 7:59am (UTC)\n\
            Current week (all models): 13% used · day 2 of 7 · resets Jan 1, 2027 at 2pm (UTC)\n\
            Current week (Fable): 3% used · resets Jan 1 at 2pm (UTC)\n\
            Current month: soon\n\n  95%  Check which models your subagents use\nLast 24h · 3287 requests\n";
        let reset = 1_798_812_000_000;
        assert_eq!(
            claude_windows(text, NOW),
            [w("5時間", 41, Some(1_798_358_340_000)), w("週", 13, Some(reset)), w("週(Fable)", 3, Some(reset)),]
        );
        // 形が変わった・読めない時刻は、0% や間違った時刻にしない
        assert_eq!(claude_windows("Current week (all models): lots used", NOW), []);
        for bad in [
            "resets Jan 1, 2027 at 2pm (Asia/Tokyo)",
            "resets soon (UTC)",
            "resets 25pm (UTC)",
            "resets Foo 1 at 2pm (UTC)",
            "",
        ] {
            assert_eq!(claude_windows(&format!("Current week: 5% used · {bad}"), NOW), [w("週", 5, None)], "{bad}");
        }
    }

    #[test]
    fn a_time_without_a_day_is_the_next_one() {
        let day = 24 * HOUR;
        assert_eq!(utc_time("5:56am (UTC)", NOW), Some(NOW));
        // 書かれるのは分までなので、秒の分だけ過ぎて見えるものは、翌日にしない
        assert_eq!(utc_time("5:56am (UTC)", NOW + 20_000), Some(NOW));
        assert_eq!(utc_time("5:46am (UTC)", NOW), Some(NOW - 600_000 + day));
        assert_eq!(utc_time("12am (UTC)", NOW), Some(NOW - 356 * 60_000 + day));
        // 年が過ぎていれば来年
        assert_eq!(utc_time("Dec 26 at 5:56am (UTC)", NOW), Some(NOW + 364 * day));
    }

    #[test]
    fn codex_windows_are_named_by_their_length() {
        let win = |used: u64, mins: u64| json!({ "usedPercent": used, "windowDurationMins": mins, "resetsAt": 1_798_866_766u64 });
        let main = json!({ "limitId": "codex", "primary": win(6, 10_080), "secondary": win(20, 300),
            "credits": { "balance": "62500.0" } });
        let extra = json!({ "limitId": "x", "limitName": "Spark", "primary": win(1, 1440), "secondary": null });
        let at = Some(1_798_866_766_000);
        assert_eq!(codex_windows(&json!({ "rateLimits": main })), [w("週", 6, at), w("5時間", 20, at)]);
        assert_eq!(
            codex_windows(&json!({ "rateLimits": main, "rateLimitsByLimitId": { "codex": main, "x": extra } })),
            [w("週", 6, at), w("5時間", 20, at), w("1日(Spark)", 1, at)]
        );
        assert_eq!(codex_windows(&json!({ "rateLimits": { "primary": { "usedPercent": "many" } } })), []);
        assert_eq!(codex_windows(&Value::Null), []);
    }

    fn line_with(at_ms: u64, r: &Value) -> Line {
        let windows = vec![w("週", 6, Some(9 * HOUR))];
        Line { at_ms, agent: Agent::Codex, windows, why: None, banked: codex_banked(r), unread: Vec::new() }
    }

    #[test]
    fn a_banked_reset_is_recorded_with_its_expiry() {
        // Codex 0.180.0 の型(`codex app-server generate-json-schema`)のとおり
        let credit = |id: &str, status: &str, at: Value| json!({ "id": id, "grantedAt": 1_798_300_000, "expiresAt": at, "resetType": "codexRateLimits", "status": status });
        let all = [
            credit("b", "available", json!(1_799_000_000)),
            credit("a", "available", json!(1_798_500_000)),
            credit("c", "available", Value::Null),
            credit("d", "redeemed", json!(1_798_400_000)),
        ];
        let l = line_with(1, &json!({ "rateLimitResetCredits": { "availableCount": 3, "credits": all } }));
        let back: Line = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back.banked.as_ref().unwrap().credits, all);
        let mut u = Usage::default();
        assert!(u.take(back));
        let got = u.all()[0].banked.clone().unwrap();
        // 期限の無いものと、使ったものは、期限に入れない
        assert_eq!((got.count, got.expires_ms), (3, vec![1_798_500_000_000, 1_799_000_000_000]));
    }

    #[test]
    fn zero_banked_resets_is_recorded_as_zero() {
        let none = json!({ "rateLimitResetCredits": { "availableCount": 0, "credits": [] } });
        let l = line_with(1, &none);
        assert!(serde_json::to_string(&l).unwrap().contains(r#""banked":{"count":0}"#));
        // 答えに無いのは、0 件とは違う。変われば、1時間たたなくても残す
        assert_eq!(codex_banked(&json!({ "rateLimitResetCredits": null })), None);
        let mut u = Usage::default();
        assert!(u.take(line_with(0, &Value::Null)) && u.take(l) && !u.take(line_with(2, &none)));
        assert_eq!(u.all()[0].banked, Some(BankedResets::default()));
        // 中身の一覧が無くても、数は残す
        let only = codex_banked(&json!({ "rateLimitResetCredits": { "availableCount": 2, "credits": null } }));
        assert_eq!(only, Some(Banked { count: 2, credits: Vec::new() }));
    }

    #[test]
    fn an_unknown_shape_of_a_reset_credit_is_kept_as_is() {
        let odd = json!([{ "until": "soon", "n": [1, 2] }, "x"]);
        let l = line_with(1, &json!({ "rateLimitResetCredits": { "credits": odd } }));
        let b = l.banked.unwrap();
        assert_eq!((b.count, Value::from(b.credits.clone())), (2, odd));
        assert_eq!(b.view().expires_ms, [] as [u64; 0]);
        // Claude の答えは、リセットのことを書いた、読めない行だけを残す
        let text = "Current week (all models): 13% used · resets Jan 1, 2027 at 2pm (UTC)\n\
            You have 2 banked resets\nLast 24h · 3287 requests\n";
        assert_eq!(unread(text, NOW), ["You have 2 banked resets"]);
    }

    #[test]
    fn a_failure_keeps_the_last_numbers_and_only_changes_are_recorded() {
        let mut u = Usage::default();
        let line = |at, used, why: Option<&str>| Line {
            at_ms: at,
            agent: Agent::Claude,
            windows: if why.is_none() { vec![w("週", used, Some(9 * HOUR))] } else { Vec::new() },
            why: why.map(Into::into),
            banked: None,
            unread: Vec::new(),
        };
        assert!(u.take(line(0, 5, None)));
        assert!(!u.take(line(1, 5, None)));
        assert_eq!(u.all()[0].at_ms, Some(1), "記録に足さなくても、取った時刻は新しくする");
        assert!(u.take(line(2, 6, None)));
        assert!(u.take(line(3, 0, Some("だめ"))) && !u.take(line(4, 0, Some("だめ"))));
        let now = &u.all()[0];
        assert_eq!((now.at_ms, now.windows[0].used, now.why.as_deref()), (Some(2), 6, Some("だめ")));
        assert!(u.take(line(5, 6, None)));
        assert!(u.all()[0].why.is_none());
        assert!(u.take(line(5 + HOUR, 6, None)), "変わらなくても、1時間ごとに残す");
        let mut next = line(6 + HOUR, 6, None);
        next.windows[0].resets_ms = Some(20 * HOUR);
        assert!(u.take(next), "同じ割合でも、次の回なら残す");
    }

    #[test]
    fn spending_is_added_up_across_a_reset() {
        let line = |at_ms, used, resets| Line {
            at_ms,
            agent: Agent::Codex,
            windows: vec![w("週", used, Some(resets))],
            why: None,
            banked: None,
            unread: Vec::new(),
        };
        let (a, b) = (100 * HOUR, 268 * HOUR);
        let early = [line(1, 80, a), line(2, 3, a)];
        assert_eq!(spent(&early, |_| true)[0].spent, 3, "早めに戻されたら、戻ったあとの分から数える");
        // 同じ回の小さな揺れ(12 → 11)は、使ったと数えない
        let lines =
            [line(1, 10, a), line(2, 12, a), line(3, 11, a + 1000), line(4, 30, a), line(5, 4, b), line(6, 9, b)];
        let got = |from: u64| spent(&lines, |at| at >= from);
        assert_eq!((got(0)[0].spent, got(0)[0].peak), (2 + 18 + 4 + 5, 30));
        assert_eq!((got(5)[0].spent, got(5)[0].peak), (4 + 5, 9));
        assert_eq!(got(7), []);
    }
}

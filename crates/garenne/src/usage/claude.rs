//! Claude Code の使用量の取り方。Claude Code の仕様が変わったら、直すのはここ(2.1.358 で確かめた)。
//!
//! `claude -p /usage` を実行する。人に見せる文しか無いので、決まった形の行
//! (`Current week (all models): 12% used · resets …`)だけを読む。`TZ=UTC` で実行し、戻る時刻を UTC で書かせる。

use super::{Answer, UsageWindow, WAIT, short};
use crate::auth::{Limit, ask};
use serde_json::Value;
use std::process::Command;

pub(super) fn read(mut cmd: Command, now: u64) -> Result<Answer, String> {
    // 会話の記録を残さず、人の設定・hook・MCP サーバーも読まない
    cmd.args(["-p", "/usage", "--output-format", "json", "--no-session-persistence"]);
    cmd.args(["--setting-sources", "", "--strict-mcp-config"]).env("TZ", "UTC");
    let a = ask(cmd, Limit::new(WAIT))?;
    let v: Value = serde_json::from_slice(&a.out).map_err(|_| "claude の答えを読めない")?;
    let text = v["result"].as_str().unwrap_or("");
    let found = windows(text, now);
    if !a.ok || found.is_empty() {
        return Err("claude の答えに、使用量の行が無い".into());
    }
    Ok(Answer { windows: found, banked: None, unread: unread(text, now) })
}

/// 残しておく、読めない行の数と長さ
const MAX_UNREAD: (usize, usize) = (5, 200);

/// リセットのことを書いているのに、枠として読めない行。ほかの行(使い方の内訳など)は残さない
pub(super) fn unread(text: &str, now: u64) -> Vec<String> {
    let odd = |l: &&str| l.to_ascii_lowercase().contains("reset") && windows(l, now).is_empty();
    let cut = |l: &str| crate::visible_line(l.trim()).chars().take(MAX_UNREAD.1).collect();
    text.lines().filter(odd).take(MAX_UNREAD.0).map(cut).collect()
}

/// `Current week (all models): 13% used · day 2 of 7 · resets Jan 1, 2027 at 2pm (UTC)` の形の行を読む
pub(super) fn windows(text: &str, now: u64) -> Vec<UsageWindow> {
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

/// いま戻るところと見なす、過ぎた長さ
const JUST_NOW: u64 = 5 * 60_000;

/// `Jan 1, 2027 at 2pm (UTC)`・`Jan 1 at 2:59pm (UTC)`・`2:59pm (UTC)`。年や日が無ければ、`now` のあとで最初に来るもの
pub(super) fn utc_time(s: &str, now: u64) -> Option<u64> {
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

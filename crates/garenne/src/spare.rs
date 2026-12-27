//! Claude と Codex の週の枠が、使い切らずに余りそうかの見立て(routine の `[spare]`)。
//!
//! いまの残りの多さでなく、このままいくと週の終わりに何 % 余るかで決める。当てにならないとき(週の前半、数字が取れない・
//! 古い、この1日で急に増えた、など)は、余っていないと見なす。Claude の5時間の枠は、CLI の答えに出ないことがあるので使わない。

use crate::session::Agent;
use crate::usage::{AgentUsage, Line, UsageWindow, WOBBLE, later_round};
use anyhow::{Result, bail};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
const WEEK: u64 = 7 * DAY;

/// 見込みに使ってよい、数字の古さ(本体は5分ごとに聞く)
pub const FRESH: u64 = 30 * 60_000;

/// この1日に使った割合(%)が、これより小さければ、急に増えたとは見なさない
const JUMP: u32 = 10;

/// 始める1枚の仕事が使う分の見積もり(%)。人の分に食い込まないように、残す割合に足す。`garenne stats` の数字を見て直す
const WORK: u32 = 10;

/// 週の枠の、使用量の記録での名前
pub const WEEKLY: &str = "週";

/// 枠が余りそうなときだけ始める条件
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "RoutineSpare")]
pub struct Spare {
    /// 枠を見るエージェント。先に書いたものから見て、余りそうなものに渡す
    pub agents: Vec<Agent>,
    /// 人の分として残す割合(%)。週の終わりの見込みの余りが、これと、始める仕事の分(10%)の合計より少なければ始めない
    #[serde(default = "keep")]
    pub keep: u32,
}

fn keep() -> u32 {
    40
}

impl Spare {
    pub fn check(&self) -> Result<()> {
        if self.agents.is_empty() || self.agents.iter().enumerate().any(|(i, a)| self.agents[..i].contains(a)) {
            bail!("spare の agents は、claude と codex から、重ならないように1つ以上書く");
        }
        if !(10..=90).contains(&self.keep) {
            bail!("spare の keep(人の分として残す割合)は、10〜90 にする");
        }
        Ok(())
    }

    pub fn label(&self) -> String {
        let agents: Vec<&str> = self.agents.iter().map(|a| a.name()).collect();
        format!("週の枠({})が、人の分の {}% を残しても余りそうなときだけ", agents.join("、無ければ "), self.keep)
    }
}

/// 1つのエージェントの見立て。始めたか見送ったかと一緒に記録に残す
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub agent: Agent,
    pub keep: u32,
    /// 使った割合(%)と、それを取った時刻
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_ms: Option<u64>,
    /// 週がどこまで過ぎたか(%)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed: Option<u32>,
    /// 週の終わりに余る見込み(%。使い切る見込みなら負)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<i64>,
    /// 余っていないと見なしたわけ(余りそうなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl Look {
    /// 人に見せる1行(例:codex は 20% 使い、週の 71% が過ぎた。終わりに 72% 余る見込み)
    pub fn text(&self) -> String {
        let mut s = self.agent.name().to_string();
        if let (Some(used), Some(elapsed)) = (self.used, self.elapsed) {
            s += &format!(" は {used}% 使い、週の {elapsed}% が過ぎた");
        }
        if let Some(left) = self.left {
            s += &format!("。終わりに {left}% 余る見込み");
        }
        if let Some(why) = &self.why {
            s += &format!("(見送り:{why})");
        }
        s
    }
}

/// `agent` の週の枠が余りそうか。`now_usage` はいまの数字、`lines` は使用量の記録(古いものから)
pub fn look(agent: Agent, keep: u32, now_usage: Option<&AgentUsage>, lines: &[Line], now: u64) -> Look {
    let mut l = Look { agent, keep, used: None, used_ms: None, elapsed: None, left: None, why: None };
    l.why = judge(&mut l, now_usage, lines, now).err();
    l
}

fn judge(l: &mut Look, usage: Option<&AgentUsage>, lines: &[Line], now: u64) -> std::result::Result<(), String> {
    let usage = usage.ok_or("使用量がまだ取れていない")?;
    if let Some(why) = &usage.why {
        return Err(format!("使用量を取れない:{why}"));
    }
    let at = usage.at_ms.filter(|at| now.saturating_sub(*at) <= FRESH).ok_or("使用量の数字が古い")?;
    let w = weekly(&usage.windows).ok_or("週の枠の数字が無い")?;
    (l.used, l.used_ms) = (Some(w.used), Some(at));
    let resets = w.resets_ms.filter(|r| *r > now && *r <= now + WEEK).ok_or("週の枠が戻る時刻が分からない")?;
    let start = resets - WEEK;
    let elapsed = now - start;
    l.elapsed = Some((elapsed * 100 / WEEK) as u32);
    if elapsed < WEEK / 2 {
        return Err("週の前半は、見込みが当てにならない".into());
    }

    // この週の、これまでの数字
    let round: Vec<(u64, u32)> = lines
        .iter()
        .filter(|r| r.agent == l.agent && (start..=now).contains(&r.at_ms))
        .filter_map(|r| Some((r.at_ms, weekly(&r.windows)?)))
        .filter(|(_, r)| r.resets_ms.is_some() && !later_round(r.resets_ms, w.resets_ms))
        .map(|(at, r)| (at, r.used))
        .collect();
    if round.iter().any(|(_, used)| *used > w.used + WOBBLE) {
        return Err("枠が週の途中で戻されたので、見込みが立たない".into());
    }
    let (day_ago, before) = *round.iter().rfind(|(at, _)| *at + DAY <= now).ok_or("1日前の数字が無い")?;

    // 1日前の数字は、記録が空いていればもっと前のもの(増えた分を多めに見ることになる)。
    // 週の始めからの平均の速さと、この1日の速さの、大きいほうで週の終わりまで伸ばす
    let recent = w.used.saturating_sub(before);
    let rest = (resets - now) as f64;
    let mean = f64::from(w.used) / elapsed as f64;
    let speed = mean.max(f64::from(recent) / DAY as f64);
    let left = (100.0 - f64::from(w.used) - speed * rest).floor() as i64;
    l.left = Some(left);
    let usual = f64::from(before) / (day_ago - start).max(1) as f64 * DAY as f64;
    if recent >= JUMP && f64::from(recent) > usual * 2.0 {
        return Err(format!("この1日で急に増えた({before}% から {}%)", w.used));
    }
    if left < i64::from(l.keep + WORK) {
        return Err(format!("人の分の {}% と、この仕事の分の {WORK}% を残せない", l.keep));
    }
    Ok(())
}

fn weekly(windows: &[UsageWindow]) -> Option<&UsageWindow> {
    windows.iter().find(|w| w.name == WEEKLY)
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 1_798_000_000_000;
    const END: u64 = START + WEEK;

    fn line(at_ms: u64, used: u32) -> Line {
        let windows = vec![
            UsageWindow { name: "5時間".into(), used: 99, resets_ms: None },
            UsageWindow { name: WEEKLY.into(), used, resets_ms: Some(END) },
        ];
        Line { at_ms, agent: Agent::Codex, windows, why: None }
    }

    /// 最後の行を、いまの数字として見る
    fn at(now: u64, lines: &[Line]) -> Look {
        let l = lines.last().unwrap();
        let u = AgentUsage { agent: l.agent, windows: l.windows.clone(), at_ms: Some(l.at_ms), why: l.why.clone() };
        look(Agent::Codex, 40, Some(&u), lines, now)
    }

    #[test]
    fn it_is_spare_only_when_the_week_would_end_with_enough_left() {
        let day = |d: u64| START + d * DAY;
        // 4日で 20%:週の終わりは 35% で、65% 余る
        let l = at(day(4), &[line(day(3), 15), line(day(4), 20)]);
        assert_eq!((l.left, l.elapsed, &l.why), (Some(65), Some(57), &None), "{}", l.text());
        for (now, lines, why) in [
            (day(4), vec![line(day(3), 30), line(day(4), 40)], "人の分の 40%"),
            // 平均の速さなら 42% 余るが、この1日の速さでは余らない
            (day(4), vec![line(day(3), 20), line(day(4), 33)], "人の分の 40%"),
            (day(5), vec![line(day(4), 24), line(day(5), 45)], "急に増えた"),
            (day(3), vec![line(day(2), 1), line(day(3), 1)], "前半"),
            (day(5), vec![line(day(5) - HOUR, 5), line(day(5), 5)], "1日前"),
            (day(5), vec![line(day(4), 5), line(day(5) - HOUR, 5)], "古い"),
            (day(5), vec![line(day(3), 60), line(day(4), 1), line(day(5), 2)], "途中で戻された"),
            (END + 1, vec![line(day(6), 5), line(END, 5)], "戻る時刻"),
        ] {
            let l = at(now, &lines);
            let got = l.why.clone().unwrap_or_default();
            assert!(got.contains(why), "{why}: {}", l.text());
        }
        let mut bad = line(day(5), 5);
        bad.why = Some("だめ".into());
        assert!(at(day(5), &[line(day(4), 5), bad]).why.unwrap().contains("だめ"));
        assert!(look(Agent::Claude, 40, None, &[], day(5)).why.is_some());
    }

    #[test]
    fn the_condition_is_checked_when_it_is_read() {
        let ok = |agents: &[Agent], keep| Spare { agents: agents.to_vec(), keep }.check().is_ok();
        assert!(ok(&[Agent::Codex, Agent::Claude], 40));
        assert!(!ok(&[], 40) && !ok(&[Agent::Codex, Agent::Codex], 40) && !ok(&[Agent::Codex], 5));
    }
}

//! 週の枠を、期間の進み具合に比べてどれだけ使ったかと、このままいくと終わりに何 % になるか。
//!
//! 余った枠で始める routine([`crate::spare`])・仕事の振り分け・使用量の表示が、同じこの計算を使う(見込みが食い違わないように)。
//! 当てにならないときは、数字を作らず、わけを返す。Claude の5時間の枠は、CLI の答えに出ないことがあるので見ない。

use crate::session::Agent;
use crate::usage::{AgentUsage, BankedResets, Line, UsageWindow, WOBBLE, later_round};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const HOUR: u64 = 3_600_000;
pub const DAY: u64 = 24 * HOUR;
pub const WEEK: u64 = 7 * DAY;

/// 使ってよい、数字の古さ(本体は5分ごとに聞く)
pub const FRESH: u64 = 30 * 60_000;

/// 期間のこの割合(%)が過ぎるまでは、終わりの見込みを出さない(始めほど大きく振れる)
const EARLY: f64 = 10.0;

/// 期間が始まったばかりのとき、使った割合(%)がこれより小さければ、ほとんど使っていないと見なす
const LITTLE: u32 = 10;

/// Codex は、使い始めるまで 0% のまま、リセットの時刻が動き続ける。それがこれより先なら、まだ始まっていない
const IDLE: u64 = WEEK - HOUR;

/// 1日前の数字が、これより余計に前のものなら、直近24時間の速さとしては見せない(Mac を止めていた、など)
const GAP: u64 = 6 * HOUR;

/// 同じ期間のまま、使った割合が下がったとき
const PUT_BACK: &str = "枠が週の途中で戻されたので、見込みが立たない";

/// 週の枠の、使用量の記録での名前
pub const WEEKLY: &str = "週";

/// いまの週の、使った割合と期間
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Week {
    /// 使った割合(%)と、それを取った時刻
    pub used: u32,
    pub at_ms: u64,
    pub start_ms: u64,
    pub resets_ms: u64,
    /// 期間の過ぎた割合(%)
    pub elapsed: f64,
}

/// いまの週と、終わりまでの見込み
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pace {
    pub week: Week,
    pub now_ms: u64,
    /// 1日前(記録が空いていれば、もっと前)の時刻と、使った割合
    pub day_ago: Option<(u64, u32)>,
}

pub fn weekly(windows: &[UsageWindow]) -> Option<&UsageWindow> {
    windows.iter().find(|w| w.name == WEEKLY)
}

/// いまの週を読む。Err は、当てにならないわけ
pub fn week(agent: Agent, usage: Option<&AgentUsage>, lines: &[Line], now: u64) -> Result<Week, String> {
    let usage = usage.ok_or("使用量がまだ取れていない")?;
    if let Some(why) = &usage.why {
        return Err(format!("使用量を取れない:{why}"));
    }
    let at_ms = usage.at_ms.filter(|at| now.saturating_sub(*at) <= FRESH).ok_or("使用量の数字が古い")?;
    let w = weekly(&usage.windows).ok_or("週の枠の数字が無い")?;
    if idle(agent, w, lines, now) {
        return Err("この週は、まだ使い始めていない".into());
    }
    let resets_ms = w.resets_ms.filter(|r| *r > now && *r <= now + WEEK).ok_or("週の枠が戻る時刻が分からない")?;
    let start_ms = resets_ms - WEEK;
    Ok(Week { used: w.used, at_ms, start_ms, resets_ms, elapsed: (now - start_ms) as f64 * 100.0 / WEEK as f64 })
}

/// 枠が戻ったまま、まだ使い始めていないか
fn idle(agent: Agent, w: &UsageWindow, lines: &[Line], now: u64) -> bool {
    // 戻る時刻が同じまま、割合だけが下がったのなら、違う
    let fell = || {
        let near = lines.iter().filter(|l| l.agent == agent && now.saturating_sub(l.at_ms) < WEEK);
        near.filter_map(|l| weekly(&l.windows))
            .any(|b| b.used > WOBBLE && b.resets_ms.is_some() && !later_round(b.resets_ms, w.resets_ms))
    };
    agent == Agent::Codex && w.used == 0 && w.resets_ms.is_some_and(|r| r > now + IDLE) && !fell()
}

/// 仕事を振り分けるときに見る、週の枠の様子
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Look {
    /// 進み具合と使った割合を比べられる
    Going(Pace),
    /// 枠が戻ったばかりで、ほとんど使っていない(使った割合と、期間の過ぎた割合)。割合はまだ大きく揺れるので見込みは立てないが、
    /// 余っているのは確か
    Fresh { used: u32, elapsed: f64 },
    /// 始まったばかりなのに、もう使っている(割合が揺れるので、比べられない。使った割合と、期間の過ぎた割合)
    Early { used: u32, elapsed: f64 },
}

impl From<Pace> for Look {
    fn from(p: Pace) -> Look {
        match (p.early(), p.week.used) {
            (true, used) if used < LITTLE => Look::Fresh { used, elapsed: p.week.elapsed },
            (true, used) => Look::Early { used, elapsed: p.week.elapsed },
            _ => Look::Going(p),
        }
    }
}

/// `agent` の週の枠の様子。Err は、当てにならないわけ
pub fn look(agent: Agent, usage: Option<&AgentUsage>, lines: &[Line], now: u64) -> Result<Look, String> {
    let fresh = |u: &&AgentUsage| u.why.is_none() && u.at_ms.is_some_and(|at| now.saturating_sub(at) <= FRESH);
    if usage.filter(fresh).and_then(|u| weekly(&u.windows)).is_some_and(|w| idle(agent, w, lines, now)) {
        return Ok(Look::Fresh { used: 0, elapsed: 0.0 });
    }
    pace(agent, usage, lines, now).map(Look::from)
}

/// この週の、これまでの数字(時刻と、使った割合)
fn round(agent: Agent, week: &Week, lines: &[Line], now: u64) -> Vec<(u64, u32)> {
    lines
        .iter()
        .filter(|r| r.agent == agent && (week.start_ms..=now).contains(&r.at_ms))
        .filter_map(|r| Some((r.at_ms, weekly(&r.windows)?)))
        .filter(|(_, r)| r.resets_ms.is_some() && !later_round(r.resets_ms, Some(week.resets_ms)))
        .map(|(at, r)| (at, r.used))
        .collect()
}

/// `agent` の週の枠のペース。`usage` はいまの数字、`lines` は使用量の記録(古いものから)。Err は、当てにならないわけ
pub fn pace(agent: Agent, usage: Option<&AgentUsage>, lines: &[Line], now: u64) -> Result<Pace, String> {
    let week = week(agent, usage, lines, now)?;
    let round = round(agent, &week, lines, now);
    // いまの数字とだけ比べる(戻されたあとで前の割合を越えると、分からなくなる)。これまでの記録では、枠が戻されるとリセットの
    // 時刻も変わり、別の週として扱える。途中の下がりを全部見ると、答えの誤りが1つ混ざるだけで、週の終わりまで見込みが止まる
    if round.iter().any(|(_, used)| *used > week.used + WOBBLE) {
        return Err(PUT_BACK.into());
    }
    let day_ago = round.iter().rfind(|(at, _)| *at + DAY <= now).copied();
    Ok(Pace { week, now_ms: now, day_ago })
}

impl Pace {
    /// 期間の始めからの平均の速さ(1ミリ秒あたりの %)。始まったばかりなら無し
    fn mean(&self) -> Option<f64> {
        (self.week.elapsed >= EARLY).then(|| f64::from(self.week.used) / (self.now_ms - self.week.start_ms) as f64)
    }

    /// 直近24時間の速さ。1日前の数字が無いか、記録が大きく空いていれば無し
    fn recent(&self) -> Option<f64> {
        let past = self.now_ms - self.day_ago?.0;
        (past <= DAY + GAP).then_some(f64::from(self.gained()?) / past as f64)
    }

    /// この1日に使った割合(%)。記録が空いていれば、もっと前から増えた分
    pub fn gained(&self) -> Option<u32> {
        self.day_ago.map(|(_, before)| self.week.used.saturating_sub(before))
    }

    fn rest(&self) -> f64 {
        (self.week.resets_ms - self.now_ms) as f64
    }

    /// 期間の平均の速さで、終わりに使っている見込み(%。100 を越えることもある)
    pub fn end_mean(&self) -> Option<f64> {
        self.mean().map(|s| f64::from(self.week.used) + s * self.rest())
    }

    /// この1日の速さで、終わりに使っている見込み(%)
    pub fn end_recent(&self) -> Option<f64> {
        self.recent().map(|s| f64::from(self.week.used) + s * self.rest())
    }

    /// 控えめに見た、終わりに余る割合(%。使い切る見込みなら負)。平均の速さと、増えた分を全部この1日のものと見た速さの、大きいほうで見る
    /// (余ると言い切ってよいかを決めるためのもの。人に見せる見込みは [`Pace::end_mean`] と [`Pace::end_recent`])
    pub fn left(&self) -> Option<i64> {
        let speed = self.mean()?.max(f64::from(self.gained().unwrap_or(0)) / DAY as f64);
        Some((100.0 - f64::from(self.week.used) - speed * self.rest()).floor() as i64)
    }

    /// 期間の平均の速さと、この1日の速さのそれぞれで、リセットの前に使い切る時刻(使い切らないなら無し)
    pub fn runs_out(&self) -> [Option<u64>; 2] {
        [self.mean(), self.recent()].map(|speed| {
            let need = 100.0 - f64::from(self.week.used.min(100));
            if need == 0.0 {
                return Some(self.now_ms);
            }
            let ms = need / speed.filter(|s| *s > 0.0)?;
            (ms < self.rest()).then(|| self.now_ms + ms as u64)
        })
    }

    /// 同じ見込みで、使い切るたびに、ためてあるリセット `b` を使うと、いつまで持つか。リセットを使うと、そこから新しい週が始まると見る
    /// (これまでの記録でも、枠が戻されると、戻る時刻も変わった)。使えば使い切らなくなるなら無し
    pub fn runs_out_with(&self, b: &BankedResets) -> [Option<u64>; 2] {
        let outs = self.runs_out();
        [(outs[0], self.mean()), (outs[1], self.recent())].map(|(out, speed)| {
            let (mut at, week) = (out?, 100.0 / speed.filter(|s| *s > 0.0)?);
            for i in 0..b.count as usize {
                // 使い切る前に期限の来るものは、使えない。期限の分からないものは、いつでも使えるとみなす
                if b.expires_ms.get(i).is_some_and(|e| *e <= at) {
                    continue;
                }
                if week >= WEEK as f64 {
                    return None;
                }
                at += week as u64;
            }
            Some(at)
        })
    }

    /// 期間が始まったばかりで、割合がまだ大きく揺れるか
    pub fn early(&self) -> bool {
        self.week.elapsed < EARLY
    }

    /// まんべんなく使う場合からの遅れ(ポイント。使いすぎなら負)
    pub fn behind(&self) -> f64 {
        self.week.elapsed - f64::from(self.week.used)
    }

    /// リセットまで、1日あたりに使ってよい割合(%)。1日を切ったら、残りの全部(残っている量を超えないように)
    pub fn per_day(&self) -> f64 {
        f64::from(100 - self.week.used.min(100)) / (self.rest() / DAY as f64).max(1.0)
    }
}

/// 画面に見せる、枠ごとのペース。見込みがあるのは週の枠だけで、ほかの枠は期間の始まりだけを入れる
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct UsagePace {
    pub agent: Agent,
    /// 枠の名前(`usage` の `windows` の `name` と同じ)
    pub name: String,
    /// 期間の始まり(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u64>,
    /// 期間の平均の速さで、終わりに使っている見込み(%。100 を越えることもある)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_mean: Option<u32>,
    /// 直近24時間の速さで、終わりに使っている見込み(%)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_recent: Option<u32>,
    /// それぞれの速さで、リセットの前に使い切る時刻(使い切らないなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_mean_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_recent_ms: Option<u64>,
    /// 使い切る見込みのときに、ためてあるリセットを使うと、いつまで持つか(それぞれの速さで。使えば使い切らないなら無し。版 38 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banked_mean_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banked_recent_ms: Option<u64>,
    /// 見込みがまだ分からないわけ(週の枠だけ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// この期間の、これまでの数字(古いものから。間を空けて選ぶ)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<UsagePoint>,
    /// 前の期間の、これまでの数字(古いものから。枠が戻るたびに1つに分ける)。いまの期間が始まって間もないときだけ(版 30 から)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<PastRound>,
}

/// 枠が戻って終わった、前の期間
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct PastRound {
    pub points: Vec<UsagePoint>,
    /// 枠が戻ったのを見た時刻
    pub ended_ms: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, JsonSchema)]
pub struct UsagePoint {
    pub at_ms: u64,
    pub used: u32,
}

/// 画面に渡す点の間(一覧は変わるたびに丸ごと流すので、小さくしておく)
const POINTS: u64 = 3 * HOUR;

/// 期間が始まって間もないとき、グラフに、いまからこれだけ前までを足す
const LOOK_BACK: u64 = 3 * DAY;

/// 間を空けて点を選ぶ。最後の点は、いつも残す(戻る前に、どこまで使ったかが分かるように)
fn thin(all: &[(u64, u32)]) -> Vec<UsagePoint> {
    let mut out: Vec<UsagePoint> = Vec::new();
    for (i, &(at_ms, used)) in all.iter().enumerate() {
        if i + 1 == all.len() || out.last().is_none_or(|l| at_ms >= l.at_ms + POINTS) {
            out.push(UsagePoint { at_ms, used });
        }
    }
    out
}

/// いまの期間(`start` から)の前の、枠が戻って終わった期間(直近 [`LOOK_BACK`] の分だけ)
fn before(agent: Agent, lines: &[Line], start: u64, now: u64) -> Vec<PastRound> {
    let from = now.saturating_sub(LOOK_BACK);
    if start <= from {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut round: Vec<(u64, u32)> = Vec::new();
    let mut resets = None;
    for l in lines.iter().filter(|l| l.agent == agent && (from..=now).contains(&l.at_ms)) {
        let Some(w) = weekly(&l.windows) else { continue };
        // 使い始めるまでは戻る時刻が動き続けるので、使っていた期間だけを、戻ったと見る(聞けないうちに戻って、前より使って
        // いることもあるので、割合が下がったかは見ない)
        let began = round.last().is_some_and(|(_, used)| *used > 0);
        if began && later_round(resets, w.resets_ms) {
            out.push(PastRound { points: thin(&round), ended_ms: l.at_ms });
            round.clear();
        }
        resets = w.resets_ms.or(resets);
        round.push((l.at_ms, w.used));
    }
    out
}

/// 枠の長さ。名前から分かるものだけ(「週(Fable)」は週と同じ)
fn span(name: &str) -> Option<u64> {
    match name.split('(').next()? {
        "週" => Some(WEEK),
        "1日" => Some(DAY),
        "5時間" => Some(5 * HOUR),
        _ => None,
    }
}

/// 1つのエージェントの、すべての枠のペース
pub fn paces(usage: &AgentUsage, lines: &[Line], now: u64) -> Vec<UsagePace> {
    // 1回聞きそこねただけでは、見せていた見込みを消さない(前に取れた数字が古くなったら、`week` が断る)
    let usage = &AgentUsage { why: None, ..usage.clone() };
    let one = |w: &UsageWindow| {
        let mut p = UsagePace {
            agent: usage.agent,
            name: w.name.clone(),
            start_ms: None,
            end_mean: None,
            end_recent: None,
            out_mean_ms: None,
            out_recent_ms: None,
            banked_mean_ms: None,
            banked_recent_ms: None,
            why: None,
            points: Vec::new(),
            before: Vec::new(),
        };
        if w.name != WEEKLY {
            let resets = w.resets_ms.filter(|r| *r > now);
            p.start_ms = resets.zip(span(&w.name)).and_then(|(r, s)| r.checked_sub(s)).filter(|s| *s <= now);
            return p;
        }
        let week = match week(usage.agent, Some(usage), lines, now) {
            Ok(w) => w,
            Err(why) => {
                // まだ使い始めていなければ、期間はいまから
                if usage.at_ms.is_some_and(|at| now.saturating_sub(at) <= FRESH) && idle(usage.agent, w, lines, now) {
                    p.start_ms = Some(now);
                    p.before = before(usage.agent, lines, now, now);
                }
                return UsagePace { why: Some(why), ..p };
            }
        };
        p.start_ms = Some(week.start_ms);
        p.before = before(usage.agent, lines, week.start_ms, now);
        p.points = thin(&round(usage.agent, &week, lines, now));
        let got = match pace(usage.agent, Some(usage), lines, now) {
            Ok(got) => got,
            Err(why) => return UsagePace { why: Some(why), ..p },
        };
        let round = |v: Option<f64>| v.map(|v| v.round() as u32);
        (p.end_mean, p.end_recent) = (round(got.end_mean()), round(got.end_recent()));
        [p.out_mean_ms, p.out_recent_ms] = got.runs_out();
        if let Some(b) = usage.banked.as_ref().filter(|b| b.count > 0) {
            [p.banked_mean_ms, p.banked_recent_ms] = got.runs_out_with(b);
        }
        p.why = p.end_mean.is_none().then(|| "期間が始まったばかりのため".into());
        p
    };
    usage.windows.iter().map(one).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 1_798_000_000_000;
    const END: u64 = START + WEEK;

    fn line(at_ms: u64, used: u32, resets: u64) -> Line {
        let windows = vec![UsageWindow { name: WEEKLY.into(), used, resets_ms: Some(resets) }];
        Line { at_ms, agent: Agent::Codex, windows, why: None, banked: None, unread: Vec::new() }
    }

    /// 最後の行を、いまの数字として見る
    fn at(now: u64, lines: &[Line]) -> Result<Pace, String> {
        let l = lines.last().unwrap();
        let u =
            AgentUsage { agent: l.agent, windows: l.windows.clone(), at_ms: Some(l.at_ms), why: None, banked: None };
        pace(Agent::Codex, Some(&u), lines, now)
    }

    fn near(got: Option<f64>, want: f64) {
        assert!(got.is_some_and(|g| (g - want).abs() < 0.01), "{got:?} {want}");
    }

    #[test]
    fn the_end_is_seen_at_two_speeds() {
        let day = |d: u64| START + d * DAY;
        // 4日で 40%(1日 10%)、この1日は 20%
        let p = at(day(4), &[line(day(3), 20, END), line(day(4), 40, END)]).unwrap();
        near(p.end_mean(), 70.0);
        near(p.end_recent(), 100.0);
        near(Some(p.behind()), 4.0 / 7.0 * 100.0 - 40.0);
        near(Some(p.per_day()), 20.0);
        assert_eq!(p.runs_out()[0], None);
        // この1日の速さ(40%)なら、あと1日で尽きる
        let p = at(day(4), &[line(day(3), 20, END), line(day(4), 60, END)]).unwrap();
        let [mean, recent] = p.runs_out().map(|t| t.map(|t| (t - day(4)) / HOUR));
        assert_eq!((mean, recent), (Some(64), Some(24)));
        assert!(p.left().unwrap() < 0);
        // 使い切ったあと
        let p = at(day(4), &[line(day(3), 100, END), line(day(4), 100, END)]).unwrap();
        assert_eq!((p.runs_out(), p.per_day()), ([Some(day(4)); 2], 0.0));
        // 残り1日を切ったら、残っている量を超えない
        let now = END - 12 * HOUR;
        assert_eq!(at(now, &[line(now, 80, END)]).unwrap().per_day(), 20.0);
    }

    #[test]
    fn the_pace_shows_both_with_and_without_the_banked_reset() {
        let now = START + 4 * DAY;
        let lines = [line(now - DAY, 60, END), line(now, 80, END)];
        let of = |count, expires_ms: &[u64]| {
            let banked = Some(BankedResets { count, expires_ms: expires_ms.to_vec() });
            let windows = lines[1].windows.clone();
            paces(&AgentUsage { agent: Agent::Codex, windows, at_ms: Some(now), why: None, banked }, &lines, now)
                .remove(0)
        };
        // どちらの速さも1日 20%。あと1日で使い切り、リセットを1回使えば、そこから5日持つ
        let one = of(1, &[]);
        assert_eq!((one.out_mean_ms, one.banked_mean_ms), (Some(now + DAY), Some(now + 6 * DAY)));
        assert_eq!((one.out_recent_ms, one.banked_recent_ms), (Some(now + DAY), Some(now + 6 * DAY)));
        assert_eq!(of(2, &[now + 2 * DAY, now + 30 * DAY]).banked_mean_ms, Some(now + 11 * DAY));
        // 使い切る前に期限の来るものは、数に入れない
        assert_eq!(of(1, &[now + HOUR]).banked_mean_ms, Some(now + DAY));
        let none = of(0, &[]);
        assert_eq!((none.out_mean_ms, none.banked_mean_ms), (Some(now + DAY), None));
        // 1週間に 100% より遅い速さなら、使えば使い切らない(いまの週は、早く使い始めた分だけ足りない)
        let p = Pace {
            day_ago: Some((now - DAY, 86)),
            ..at(now, &[line(now - DAY, 86, END), line(now, 98, END)]).unwrap()
        };
        assert_eq!(p.runs_out_with(&BankedResets { count: 1, expires_ms: vec![] })[1], None);
        assert!(p.runs_out()[1].is_some());
    }

    /// 枠が期間の途中で戻された3日間と同じ形の記録。渡し先は split.rs の `choose` が決める
    #[test]
    fn a_window_put_back_midway_has_room_until_it_is_used() {
        let at = |lines: &[Line], now: u64| {
            let l = lines.last().unwrap();
            let u = AgentUsage {
                agent: l.agent,
                windows: l.windows.clone(),
                at_ms: Some(l.at_ms),
                why: None,
                banked: None,
            };
            look(Agent::Codex, Some(&u), lines, now)
        };
        let fresh = |l: Result<Look, String>| match l {
            Ok(Look::Fresh { used, .. }) => Some(used),
            _ => None,
        };
        // 1回目の期間:1日と2時間で 22% を使った
        let mut lines: Vec<Line> = (0..=26).map(|h| line(START + h * HOUR, (h * 22 / 26) as u32, END)).collect();
        assert!(matches!(at(&lines, START + 26 * HOUR), Ok(Look::Going(p)) if p.week.used == 22));
        // 戻った直後。使い始めるまで、戻る時刻は動き続ける
        for h in [27, 28] {
            let now = START + h * HOUR;
            lines.push(line(now, 0, now + WEEK));
            assert_eq!(fresh(at(&lines, now)), Some(0));
        }
        // 数字が古ければ、当てにしない
        assert!(at(&lines, START + 29 * HOUR).is_err());
        // 始まって1時間のうちに、戻る時刻が同じまま下がったものは、まだ使い始めていないと取り違えない
        let (now, end) = (START + 30 * 60_000, END);
        assert!(at(&[line(START + 60_000, 8, end), line(now, 0, end)], now).is_err());
        assert_eq!(fresh(at(&[line(now, 0, end)], now)), Some(0));
        // 使い始め
        let began = START + 28 * HOUR;
        let mut add = |h: u64, used| {
            lines.push(line(began + h * HOUR, used, began + WEEK));
            at(&lines, began + h * HOUR)
        };
        assert_eq!(fresh(add(2, 1)), Some(1));
        assert_eq!(fresh(add(8, 9)), Some(9));
        // 目安を越えたら、10% が過ぎるまでは比べられない
        assert!(matches!(add(10, 10), Ok(Look::Early { used: 10, .. })));
        assert!(matches!(add(16, 14), Ok(Look::Early { used: 14, .. })));
        assert!(matches!(add(17, 15), Ok(Look::Going(p)) if p.week.used == 15));
    }

    #[test]
    fn the_screen_gets_every_window() {
        let now = START + 4 * DAY;
        let lines: Vec<Line> = (1..=96).map(|h| line(START + h * HOUR, (h / 2) as u32, END)).collect();
        let w = |name: &str, used, resets| UsageWindow { name: name.into(), used, resets_ms: resets };
        let windows = vec![
            w("週", 48, Some(END)),
            w("5時間", 9, Some(now + HOUR)),
            w("週(Fable)", 3, None),
            w("謎", 1, Some(END)),
        ];
        let u = AgentUsage { agent: Agent::Codex, windows, at_ms: Some(now), why: None, banked: None };
        let got = paces(&u, &lines, now);
        let starts: Vec<_> = got.iter().map(|p| p.start_ms).collect();
        assert_eq!(starts, [Some(START), Some(now - 4 * HOUR), None, None]);
        assert_eq!((got[0].end_mean, got[0].end_recent, &got[0].why), (Some(84), Some(84), &None));
        assert_eq!((got[0].points.len(), got[0].before.len()), (33, 0));
        assert!(got[1..].iter().all(|p| p.why.is_none() && p.end_mean.is_none() && p.points.is_empty()));
        // 1回聞きそこねただけなら、前に取れた数字の見込みを見せ続ける
        let missed = AgentUsage { why: Some("時間切れ".into()), ..u.clone() };
        assert_eq!(paces(&missed, &lines, now), got);
        // 古い数字では、見込みを出さない
        let old = &paces(&u, &lines, now + HOUR)[0];
        assert!(old.why.as_ref().unwrap().contains("古い") && old.end_mean.is_none());
    }

    /// 枠が何度戻されても、使った分と、戻った所が見える
    #[test]
    fn the_screen_sees_what_was_used_before_a_window_was_put_back() {
        let one = |lines: &[Line]| {
            let l = lines.last().unwrap();
            let u = AgentUsage {
                agent: l.agent,
                windows: l.windows.clone(),
                at_ms: Some(l.at_ms),
                why: None,
                banked: None,
            };
            paces(&u, lines, l.at_ms).remove(0)
        };
        let ends = |p: &UsagePace| -> Vec<_> {
            p.before.iter().map(|r| (r.points.last().unwrap().used, r.ended_ms)).collect()
        };
        let mut lines: Vec<Line> = (0..=24).map(|h| line(START + h * HOUR, (h / 4) as u32, END)).collect();
        // 戻ったあと、使い始めるまでは、戻る時刻が動き続ける
        let back = START + 25 * HOUR;
        lines.extend((0..5).map(|h| line(back + h * HOUR, 0, back + h * HOUR + WEEK)));
        let p = one(&lines);
        assert_eq!((p.start_ms, ends(&p)), (Some(back + 4 * HOUR), vec![(6, back)]));
        assert!(p.points.is_empty() && p.why.unwrap().contains("使い始めて"));
        // 使い始めてすぐでも、使った分は出す
        let began = back + 4 * HOUR;
        lines.extend((1..=10).map(|h| line(began + h * HOUR, h as u32, began + WEEK)));
        let p = one(&lines);
        assert_eq!((p.start_ms, ends(&p)), (Some(began), vec![(6, back)]));
        assert_eq!(p.points.last().map(|p| p.used), Some(10));
        assert!(p.end_mean.is_none() && p.why.is_some());
        // 始まって1時間のうちに、戻る時刻が同じまま下がったら、振り分けと同じく、使い始めていないとは見ない
        let first = [line(START + 60_000, 8, END), line(START + 30 * 60_000, 0, END)];
        let p = one(&first);
        assert_eq!((p.start_ms, p.points.len()), (Some(START), 2));
        assert!(p.why.unwrap().contains("途中で戻された"));
        // もう一度戻った
        let again = began + 11 * HOUR;
        lines.push(line(again, 0, again + WEEK));
        assert_eq!(ends(&one(&lines)), [(6, back), (10, again)]);
        // 聞けないうちに戻って、前の期間より使っていた
        let mut over = lines[..lines.len() - 1].to_vec();
        over.push(line(again, 12, again - HOUR + WEEK));
        assert_eq!(ends(&one(&over)), [(6, back), (10, again)]);
        // 期間が3日進めば、前の期間は出さない
        let later = began + 3 * DAY;
        lines.truncate(lines.len() - 1);
        lines.push(line(later, 20, began + WEEK));
        assert!(one(&lines).before.is_empty());
    }

    #[test]
    fn it_does_not_guess_when_it_cannot_tell() {
        // 始まったばかり:数字は出すが、見込みは出さない
        let now = START + 10 * HOUR;
        let p = at(now, &[line(now, 9, END)]).unwrap();
        assert_eq!(
            (p.week.used, p.end_mean(), p.end_recent(), p.left(), p.runs_out()),
            (9, None, None, None, [None; 2])
        );
        // 1日前の数字が無いとき:平均の速さだけ
        let now = START + 3 * DAY;
        let p = at(now, &[line(now - HOUR, 29, END), line(now, 30, END)]).unwrap();
        assert!(p.end_mean().is_some() && p.end_recent().is_none());
        // 記録が3日空いたとき:3日分を1日分と見た速さは見せない。余るかは、控えめに見る
        let now = START + 5 * DAY;
        let p = at(now, &[line(now - 3 * DAY, 10, END), line(now, 50, END)]).unwrap();
        near(p.end_mean(), 70.0);
        assert_eq!((p.end_recent(), p.runs_out(), p.left()), (None, [None; 2], Some(-30)));
        // Codex は、使い始めるまで、リセットの時刻が動く
        let now = START + 3 * DAY;
        assert!(at(now, &[line(now, 0, now + WEEK)]).unwrap_err().contains("使い始めて"));
        assert!(at(now, &[line(now, 0, END)]).is_ok());
        let back = at(now, &[line(now - DAY, 60, END), line(now, 2, END)]);
        assert!(back.unwrap_err().contains("途中で戻された"));
        assert!(at(now + FRESH + 1, &[line(now, 30, END)]).unwrap_err().contains("古い"));
    }
}

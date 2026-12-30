//! 週の枠の余り具合で、候補のどれに仕事を渡すかを決める。
//!
//! 候補の先頭が、初めの割り当て。ほかのエージェントの枠が、はっきり余っているときだけ替える。枠が戻ったばかりで、ほとんど
//! 使っていないものも、余っていると見る。数字が1つでも当てにならなければ、先頭のままにする。途中の仕事は移さない(選ぶのは、立てるときだけ)。

use crate::pace::Look;
use crate::profile::Assignment;
use crate::session::Agent;
use serde::{Deserialize, Serialize};

/// 先頭から替える、遅れの差(ポイント)。これより小さい差では替えない
pub const MARGIN: f64 = 10.0;

/// 使った割合(%)がこれ以上のエージェントには替えない(遅れの差があっても、もうほとんど残っていない)
pub const FULL: u32 = 95;

/// 選んだときの、1つのエージェントの週の枠
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Room {
    pub agent: Agent,
    /// 使った割合と、期間の過ぎた割合(%)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed: Option<u32>,
    /// 遅れ(過ぎた割合 − 使った割合。ポイント。使いすぎなら負)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub behind: Option<i32>,
    /// リセットまで、1日あたりに使ってよい割合(%)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_day: Option<u32>,
    /// 枠が戻ったばかりで、ほとんど使っていない
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
    /// 数字が当てにならないわけ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl Room {
    fn of(agent: Agent, look: &Result<Look, String>) -> Room {
        let none = Room { agent, used: None, elapsed: None, behind: None, per_day: None, fresh: false, why: None };
        match look {
            Ok(Look::Going(p)) => Room {
                used: Some(p.week.used),
                elapsed: Some(p.week.elapsed.round() as u32),
                behind: Some(p.behind().round() as i32),
                per_day: Some(p.per_day().round() as u32),
                ..none
            },
            Ok(Look::Fresh { used, elapsed }) => {
                Room { used: Some(*used), elapsed: Some(elapsed.round() as u32), fresh: true, ..none }
            }
            Ok(Look::Early { used, elapsed }) => Room {
                used: Some(*used),
                elapsed: Some(elapsed.round() as u32),
                why: Some(format!("週の {elapsed:.0}% しか過ぎていないのに、もう {used}% を使ったので比べられない")),
                ..none
            },
            Err(why) => Room { why: Some(why.clone()), ..none },
        }
    }
}

/// 選んだ候補と、見た枠。`moved` は、枠を見て先頭から替えたか
#[derive(Debug, PartialEq)]
pub struct Choice<'a> {
    pub to: &'a Assignment,
    pub moved: bool,
    pub rooms: Vec<Room>,
}

/// `all`(空でない候補の並び)から選ぶ。同じエージェントの候補が2つあれば、前のほうだけを見る。
/// `look` は、そのエージェントの週の枠の様子(Err は、当てにならないわけ)
pub fn choose(all: &[Assignment], look: impl Fn(Agent) -> Result<Look, String>) -> Choice<'_> {
    let first = &all[0];
    let mut each: Vec<&Assignment> = Vec::new();
    for a in all {
        if each.iter().all(|e| e.agent != a.agent) {
            each.push(a);
        }
    }
    // 比べる相手がいなければ、枠は見ない
    if each.len() < 2 {
        return Choice { to: first, moved: false, rooms: Vec::new() };
    }
    let seen: Vec<_> = each.into_iter().map(|a| (a, look(a.agent))).collect();
    let rooms = seen.iter().map(|(a, l)| Room::of(a.agent, l)).collect();
    let known: Option<Vec<(&Assignment, Look)>> = seen.into_iter().map(|(a, l)| Some((a, l.ok()?))).collect();
    let to = known.and_then(|k| better(&k)).unwrap_or(first);
    Choice { to, moved: to.agent != first.agent, rooms }
}

/// 先頭より、はっきり余っているもの(無ければ None)
fn better<'a>(all: &[(&'a Assignment, Look)]) -> Option<&'a Assignment> {
    let fresh = |l: &Look| matches!(l, Look::Fresh { .. });
    // 戻ったばかりの枠は、割合を比べずに、余っていると見る。先頭もそうなら、そのまま
    if fresh(&all[0].1) {
        return None;
    }
    if let Some((a, _)) = all.iter().find(|(_, l)| fresh(l)) {
        return Some(a);
    }
    let going = |(a, l): &(&'a Assignment, Look)| match l {
        Look::Going(p) => Some((*a, p.behind(), p.week.used)),
        _ => None,
    };
    let behind: Vec<_> = all.iter().map(going).collect::<Option<_>>()?;
    // いちばん余っているもの。同じなら前のほう
    let most = behind.iter().copied().filter(|x| x.2 < FULL).reduce(|x, y| if y.1 > x.1 { y } else { x })?;
    (most.1 - behind[0].1 >= MARGIN).then_some(most.0)
}

/// 見た枠を、人に見せる文(例:claude は 週の 50% が過ぎて 38% を使った・残りは1日 18%)
pub fn text(rooms: &[Room]) -> String {
    let one = |r: &Room| {
        let of = match (r.used, r.elapsed, r.per_day) {
            (Some(0), Some(0), _) if r.fresh => "枠が戻ったばかりで、まだ使っていない".into(),
            (Some(u), Some(e), _) if r.fresh => {
                format!("枠が戻ったばかり(週の {e}% が過ぎた)で、{u}% しか使っていない")
            }
            (Some(u), Some(e), Some(d)) => format!("週の {e}% が過ぎて {u}% を使った・残りは1日 {d}%"),
            _ => r.why.clone().unwrap_or_else(|| "分からない".into()),
        };
        format!("{} は {of}", r.agent.name())
    };
    rooms.iter().map(one).collect::<Vec<_>>().join("、")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pace::{DAY, Pace, WEEK, Week};

    fn a(agent: Agent, model: &str) -> Assignment {
        Assignment { agent, model: model.into(), effort: None }
    }

    /// 週の半ばで、`used` % を使ったところ
    fn half(used: u32) -> Result<Look, String> {
        let (start_ms, now_ms) = (1_798_000_000_000, 1_798_000_000_000 + WEEK / 2);
        let week = Week { used, at_ms: now_ms, start_ms, resets_ms: start_ms + WEEK, elapsed: 50.0 };
        Ok(Pace { week, now_ms, day_ago: None }.into())
    }

    fn pick(claude: Result<Look, String>, codex: Result<Look, String>) -> (String, bool) {
        let all = [a(Agent::Claude, "c1"), a(Agent::Claude, "c2"), a(Agent::Codex, "x")];
        let c = choose(&all, |g| if g == Agent::Claude { claude.clone() } else { codex.clone() });
        assert_eq!(c.rooms.len(), 2);
        (c.to.model.clone(), c.moved)
    }

    #[test]
    fn it_moves_only_when_the_other_is_clearly_behind() {
        assert_eq!(pick(half(50), half(41)), ("c1".into(), false));
        assert_eq!(pick(half(50), half(40)), ("x".into(), true));
        // 先頭のほうが余っていれば、そのまま
        assert_eq!(pick(half(10), half(60)), ("c1".into(), false));
        // どちらも使いすぎでも、差で決める
        assert_eq!(pick(half(90), half(60)), ("x".into(), true));
    }

    #[test]
    fn it_does_not_move_to_a_full_one_or_when_a_week_has_just_begun() {
        // 遅れの差は 10 を越えるが、替える先がほとんど残っていない
        let at = |elapsed: f64, used| {
            let start_ms = 1_798_000_000_000;
            let now_ms = start_ms + (WEEK as f64 * elapsed / 100.0) as u64;
            let week = Week { used, at_ms: now_ms, start_ms, resets_ms: start_ms + WEEK, elapsed };
            Ok(Pace { week, now_ms, day_ago: None }.into())
        };
        assert_eq!(pick(at(15.0, 90), at(50.0, 100)), ("c1".into(), false));
        assert_eq!(pick(at(15.0, 90), at(50.0, 60)), ("x".into(), true));
        // 始まったばかりなのに、もう使っている
        assert_eq!(pick(at(3.0, 12), at(80.0, 60)), ("c1".into(), false));
        assert_eq!(pick(at(80.0, 95), at(3.0, 10)), ("c1".into(), false));
    }

    #[test]
    fn a_window_just_put_back_counts_as_room() {
        let fresh = |used| Ok(Look::Fresh { used, elapsed: 3.0 });
        // 相手が戻ったばかりなら、先頭が余っていても渡す
        assert_eq!(pick(half(42), fresh(2)), ("x".into(), true));
        assert_eq!(pick(half(10), fresh(0)), ("x".into(), true));
        assert_eq!(pick(Ok(Look::Early { used: 15, elapsed: 5.0 }), fresh(2)), ("x".into(), true));
        // 画面に出す文に、判断に使った両方の割合が出る
        let both = [a(Agent::Claude, "c"), a(Agent::Codex, "x")];
        let early = |g| if g == Agent::Claude { Ok(Look::Early { used: 15, elapsed: 5.0 }) } else { fresh(2) };
        let shown = text(&choose(&both, early).rooms);
        assert!(shown.contains("5% しか過ぎていないのに、もう 15%") && shown.contains("週の 3%"), "{shown}");
        // 先頭もそうなら、先頭のまま
        assert_eq!(pick(fresh(9), fresh(0)), ("c1".into(), false));
        assert_eq!(pick(fresh(9), half(0)), ("c1".into(), false));
        // 数字が当てにならなければ、替えない
        assert_eq!(pick(Err("古い".into()), fresh(0)), ("c1".into(), false));
        let all = [a(Agent::Claude, "c"), a(Agent::Codex, "x")];
        let said = |used| text(&choose(&all, |g| if g == Agent::Claude { half(50) } else { fresh(used) }).rooms);
        assert!(said(2).ends_with("codex は 枠が戻ったばかり(週の 3% が過ぎた)で、2% しか使っていない"), "{}", said(2));
        assert!(said(0).ends_with("(週の 3% が過ぎた)で、0% しか使っていない"), "{}", said(0));
    }

    #[test]
    fn numbers_that_cannot_be_trusted_keep_the_first() {
        assert_eq!(pick(half(90), Err("古い".into())), ("c1".into(), false));
        assert_eq!(pick(Err("古い".into()), half(0)), ("c1".into(), false));
    }

    #[test]
    fn what_was_seen_is_kept() {
        let all = [a(Agent::Claude, "c"), a(Agent::Codex, "x")];
        let c = choose(&all, |g| if g == Agent::Claude { half(80) } else { Err("古い".into()) });
        let days = (WEEK / 2) as f64 / DAY as f64;
        let seen = Room {
            agent: Agent::Claude,
            used: Some(80),
            elapsed: Some(50),
            behind: Some(-30),
            per_day: Some((20.0 / days).round() as u32),
            fresh: false,
            why: None,
        };
        assert_eq!(c.rooms[0], seen);
        assert_eq!(c.rooms[1].why.as_deref(), Some("古い"));
        // 比べる相手がいなければ、見ない
        assert!(choose(&all[..1], |_| unreachable!()).rooms.is_empty());
    }
}

//! 人が「マージしてよい」と言ったあとで、何かしたときに、前の許しを取り消すかの決まり。
//!
//! 何のためにしたことかは、本体には分からない。だから、その仕事に関わりうるものなら取り消して、もう一度聞く。ここは記録だけを
//! 見て決める(本体を立てずに試せる)。

use crate::access::Caller;
use crate::task::Tasks;
use crate::ticket::{Ticket, TicketAct};
use anyhow::Result;

/// セッション `asker` が聞いた質問(`of` は、聞いたときの仕事)に、人が答えた
pub fn by_answer(tasks: &mut Tasks, asker: &Caller, of: Option<&str>) -> Result<()> {
    // どの仕事のことか言えるのは、いまその仕事のリードが聞いたものだけ。ほか(窓口が聞いたものなど。元はリードで、まだ仕事に
    // 入ったままのこともある)は、どの仕事の許しも取り消す
    let known =
        of.is_some() || tasks.all().any(|t| matches!(asker, Caller::Session { id, .. } if t.sessions.contains(id)));
    let why = if known {
        "人が、担当のほかの質問に答えた"
    } else {
        "マージしてよいと答えたあとに、窓口などの質問に答えた(どの仕事のことか分からないので、念のため、もう一度聞く)"
    };
    // リードが2つ持っていれば、もう一方のことかもしれない
    let inside = |s: &[String]| matches!(asker, Caller::Session { id, .. } if s.contains(id));
    tasks.take_back(why, |t| t.flow.iter().any(|f| !f.active()) || of == Some(t.id.as_str()) || inside(&t.sessions))
}

/// 許しを取り消す頼みなら、どのチケットを、どうしたか
pub fn ticket_off(act: &TicketAct) -> Option<(&str, &'static str)> {
    match act {
        TicketAct::Cancel { id, .. } => Some((id, "取りやめた")),
        TicketAct::Pick { id, .. } | TicketAct::Unpick { id, .. } => Some((id, "担当から外した")),
        TicketAct::Give { id, .. } | TicketAct::Take { id, .. } | TicketAct::Start { id, .. } => {
            Some((id, "ほかの担当に渡した"))
        }
        _ => None,
    }
}

/// チケットを動かす頼みの前(`old`)と後(`now`)。断られたら取り消さない。途中まで進んでから失敗したものもあるので、頼みの返事でなく、
/// チケットが動いたかで見る
pub fn by_ticket(tasks: &mut Tasks, old: &Ticket, now: &Ticket, what: &str) -> Result<()> {
    if now.moves.len() < old.moves.len() {
        return Ok(());
    }
    let holder = old.assignee().map(|a| a.task.as_str());
    tasks.take_back(&format!("この仕事のチケットを、{what}"), |t| {
        holder == Some(t.id.as_str()) || t.flow.iter().any(|f| f.ticket.as_ref() == Some(&old.id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{Consent, FlowEvent};
    use crate::session::Role;
    use crate::task::Created;
    use serde_json::json;

    /// 仕事を2つ立てて、どちらもマージを許してある。リードは `lead-1` と `lead-2`
    struct Two {
        t: Tasks,
        ids: [String; 2],
        dir: std::path::PathBuf,
    }

    impl Drop for Two {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Two {
        fn new(name: &str) -> Two {
            let dir = std::env::temp_dir().join(format!("garenne-recall-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let mut t = Tasks::load(&dir).unwrap();
            let ids = [1, 2].map(|n| {
                let id = t.mint_id().unwrap();
                let c = Created {
                    title: format!("題 {n}"),
                    body: None,
                    repo: "/r".into(),
                    base: "main".into(),
                    start: "origin/main".into(),
                    branch: format!("o/{n}"),
                    worktree: format!("/w/{n}"),
                    parent: None,
                    by: None,
                };
                t.create(&id, c).unwrap();
                t.join(&id, &format!("lead-{n}"), true).unwrap();
                let start = FlowEvent::Started {
                    name: "x".into(),
                    def: String::new(),
                    first: "s".into(),
                    ticket: Some(format!("tk-{n}")),
                    named: false,
                    work: None,
                };
                let yes = FlowEvent::Consented { consent: Consent::Merge, on: "h".into(), merge: false };
                for ev in [start, yes] {
                    t.flow(&id, |_| Ok(Some(ev))).unwrap();
                }
                id
            });
            let two = Two { t, ids, dir };
            assert_eq!(two.left(), [true, true]);
            two
        }

        /// 許しが残っているか。残っていなければ、質問に出すわけもある
        fn left(&self) -> [bool; 2] {
            [0, 1].map(|i| {
                let t = self.t.get(&self.ids[i]).unwrap();
                let left = t.flow.as_ref().unwrap().consented(Consent::Merge, "h");
                assert_eq!(left, t.refused_merge.is_none());
                left
            })
        }
    }

    fn who(id: &str, role: Option<Role>) -> Caller {
        Caller::Session { id: id.into(), role, dir: None }
    }

    /// その仕事のリードの質問への答えは、その仕事の許しだけを取り消す
    #[test]
    fn an_answer_to_the_lead_recalls_only_its_task() {
        let mut two = Two::new("lead");
        let of = two.ids[0].clone();
        by_answer(&mut two.t, &who("lead-1", Some(Role::Lead)), Some(&of)).unwrap();
        assert_eq!(two.left(), [false, true]);
    }

    /// どの仕事にも入っていない窓口の質問への答えは、残っている許しを全部取り消す(前は、1つも取り消さなかった)
    #[test]
    fn an_answer_to_an_outsider_recalls_every_task() {
        for role in [Some(Role::Desk), None] {
            let mut two = Two::new("outside");
            by_answer(&mut two.t, &who("desk", role), None).unwrap();
            assert_eq!(two.left(), [false, false], "{role:?}");
        }
    }

    /// 元はリードで、まだ仕事に入ったままの窓口の質問は、その仕事のことと決めつけない(前は、ほかの仕事の許しが残った)
    #[test]
    fn an_answer_to_a_lead_turned_desk_recalls_every_task() {
        for of in [Some(0), None] {
            let mut two = Two::new("turned");
            let of = of.map(|i: usize| two.ids[i].clone());
            by_answer(&mut two.t, &who("lead-1", Some(Role::Desk)), of.as_deref()).unwrap();
            assert_eq!(two.left(), [false, false], "{of:?}");
        }
    }

    /// 終わった仕事のリードだったものの質問も、どの仕事のことか分からない
    #[test]
    fn an_answer_about_a_closed_task_recalls_the_open_ones() {
        let mut two = Two::new("closed");
        let of = two.ids[0].clone();
        two.t.close(&of, "済んだ").unwrap();
        by_answer(&mut two.t, &who("lead-1", Some(Role::Lead)), Some(&of)).unwrap();
        // 終わった仕事には書かない
        assert_eq!(two.left(), [true, false]);
    }

    /// もう済んだワークフローには、取り消しを書かない(次の PR の質問に、起きていないことが出ていた)
    #[test]
    fn nothing_is_written_to_a_finished_flow() {
        let mut two = Two::new("done");
        let id = two.ids[0].clone();
        two.t.flow(&id, |_| Ok(Some(FlowEvent::Stopped))).unwrap();
        by_answer(&mut two.t, &who("desk", Some(Role::Desk)), None).unwrap();
        assert!(two.t.get(&id).unwrap().refused_merge.is_none());
        assert!(two.t.get(&two.ids[1]).unwrap().refused_merge.is_some());
    }

    fn ticket(id: &str, state: &str, task: Option<&str>) -> Ticket {
        let moves = json!([{"to": state, "assignee": task.map(|t| json!({"task": t}))}]);
        let v = json!({"id": id, "title": "題", "repo": "/r", "state": state, "created_ms": 0, "moves": moves});
        serde_json::from_value(v).unwrap()
    }

    /// チケットが動いたら、担当していた仕事と、そのチケットのワークフローを進めている仕事の許しを取り消す
    #[test]
    fn a_moved_ticket_recalls_its_task() {
        // (チケット, 担当の仕事, 残る許し)
        for (id, holder, want) in [
            ("tk-9", Some(0), [false, true]),
            ("tk-2", None, [true, false]),
            ("tk-2", Some(0), [false, false]),
            ("tk-9", None, [true, true]),
        ] {
            let mut two = Two::new("ticket");
            let old = ticket(id, "assigned", holder.map(|i: usize| two.ids[i].as_str()));
            let mut now = old.clone();
            now.moves.push(now.moves[0].clone());
            by_ticket(&mut two.t, &old, &now, "取りやめた").unwrap();
            assert_eq!(two.left(), want, "{id} {holder:?}");
        }
    }

    /// 断られて動かなかった頼みでは、取り消さない(前は、エージェントの断られた頼みだけで、人の許しが消えた)
    #[test]
    fn a_refused_move_recalls_nothing() {
        let mut two = Two::new("refused");
        let old = ticket("tk-1", "assigned", Some(&two.ids[0]));
        by_ticket(&mut two.t, &old, &old.clone(), "取りやめた").unwrap();
        assert_eq!(two.left(), [true, true]);
    }

    /// 取りやめる・担当から外す・担当を替えるは取り消し、書き直す・済みにする・並べ替えるは取り消さない
    #[test]
    fn which_acts_take_a_ticket_away() {
        let off = |v| ticket_off(&serde_json::from_value(v).unwrap()).map(|(id, what)| (id.to_string(), what));
        for (act, want) in [
            (json!({"act": "cancel", "id": "tk-1"}), Some("取りやめた")),
            (json!({"act": "pick", "id": "tk-1"}), Some("担当から外した")),
            (json!({"act": "unpick", "id": "tk-1"}), Some("担当から外した")),
            (json!({"act": "give", "id": "tk-1", "task": "t-1", "why": "x"}), Some("ほかの担当に渡した")),
            (json!({"act": "take", "id": "tk-1", "why": "x"}), Some("ほかの担当に渡した")),
            (json!({"act": "finish", "id": "tk-1"}), None),
            (json!({"act": "order", "ids": ["tk-1"]}), None),
        ] {
            assert_eq!(off(act.clone()), want.map(|w| ("tk-1".to_string(), w)), "{act}");
        }
    }
}

//! 人が「マージしてよい」と言ったあとで、何かしたときに、前の許しを取り消すかの決まり。
//!
//! 何のためにしたことかは、本体には分からない。だから、その仕事に関わりうるものなら取り消して、もう一度聞く。ここは記録だけを
//! 見て決める(本体を立てずに試せる)。

use crate::task::Tasks;
use crate::ticket::{State, Ticket};
use anyhow::Result;

/// 人が、エージェントの質問かレビュー依頼に答えた。リードが、子の仕事や、もう渡した仕事のことを聞くこともあり、どの仕事のことかは
/// 本体には分からないので、絞らずに、残っている許しを全部取り消す。許してからマージを頼むまでは、ふつう数秒なので、聞き直しは
/// めったに無い
pub fn by_answer(tasks: &mut Tasks) -> Result<()> {
    let why = "マージしてよいと答えたあとに、エージェントの質問に答えた(マージのことかもしれないので、念のため、もう一度聞く)";
    tasks.take_back(why, |_| true)
}

/// チケット(動く前が `old`)が、`now` に動いた。取りやめる・担当から外す・担当を替えるなら、担当していた仕事と、そのチケットの
/// ワークフローを進めている仕事の許しを取り消す
pub fn by_ticket(tasks: &mut Tasks, old: &Ticket, now: State) -> Result<()> {
    let what = match now {
        State::Cancelled => "取りやめた",
        State::Assigned => "ほかの担当に渡した",
        State::Todo | State::Candidate => "担当から外した",
        State::Done => return Ok(()),
    };
    let holder = old.assignee().map(|a| a.task.as_str());
    tasks.take_back(&format!("この仕事のチケットを、{what}"), |t| {
        holder == Some(t.id.as_str()) || t.flow.iter().any(|f| f.ticket.as_ref() == Some(&old.id))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{Consent, FlowEvent};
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
                    origin: None,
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

    /// どの仕事の質問に答えても、残っている許しを全部取り消す(前は、仕事を見分けて絞っていて、窓口の質問・元はリードだった窓口の
    /// 質問・リードがほかの仕事のことを聞いた質問で、許しが残った)
    #[test]
    fn an_answer_recalls_every_task() {
        let mut two = Two::new("answer");
        by_answer(&mut two.t).unwrap();
        assert_eq!(two.left(), [false, false]);
    }

    /// もう済んだワークフローと、終わった仕事には書かない(次の PR の質問に、起きていないことが出ていた)
    #[test]
    fn nothing_is_written_to_what_is_over() {
        let mut two = Two::new("over");
        let [a, b] = two.ids.clone();
        two.t.flow(&a, |_| Ok(Some(FlowEvent::Stopped))).unwrap();
        two.t.close(&b, "済んだ").unwrap();
        by_answer(&mut two.t).unwrap();
        assert_eq!(two.left(), [true, true]);
    }

    /// チケットを取りやめる・担当から外す・担当を替えると、担当していた仕事と、そのチケットを進めている仕事だけを取り消す。
    /// 済みにしたのなら、取り消さない
    #[test]
    fn a_moved_ticket_recalls_its_task() {
        use State::*;
        // (チケット, 担当の仕事, どう動いたか, 残る許し)
        for (id, holder, now, want) in [
            ("tk-9", Some(0), Cancelled, [false, true]),
            ("tk-9", Some(0), Todo, [false, true]),
            ("tk-9", Some(0), Assigned, [false, true]),
            ("tk-2", None, Candidate, [true, false]),
            ("tk-2", Some(0), Cancelled, [false, false]),
            ("tk-9", None, Cancelled, [true, true]),
            ("tk-1", Some(0), Done, [true, true]),
        ] {
            let mut two = Two::new("ticket");
            let state = if holder.is_some() { "assigned" } else { "todo" };
            let task = holder.map(|i: usize| json!({"task": two.ids[i]}));
            let old: Ticket = serde_json::from_value(json!({"id": id, "title": "題", "repo": "/r", "state": state,
                "created_ms": 0, "moves": [{"to": state, "assignee": task}]}))
            .unwrap();
            by_ticket(&mut two.t, &old, now).unwrap();
            assert_eq!(two.left(), want, "{id} {holder:?} {now:?}");
        }
    }
}

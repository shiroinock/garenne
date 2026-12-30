//! 人が「マージしてよい」と言ったあとで、何かしたときに、前の許しを取り消すかの決まり。
//!
//! 何のためにしたことかは、本体には分からない。だから、その仕事に関わりうるものなら取り消して、もう一度聞く。ここは記録だけを
//! 見て決める(本体を立てずに試せる)。

use crate::task::{TaskRec, Tasks};
use crate::ticket::{State, Ticket, Tickets};
use anyhow::Result;
use std::collections::BTreeSet;

/// 人が、エージェントの質問かレビュー依頼に答えた。リードが、子の仕事や、もう渡した仕事のことを聞くこともあり、どの仕事のことかは
/// 本体には分からないので、絞らずに、残っている許しを全部取り消す。許してからマージを頼むまでは、ふつう数秒なので、聞き直しは
/// めったに無い
pub fn by_answer(tasks: &mut Tasks) -> Result<()> {
    let why = "マージしてよいと答えたあとに、エージェントの質問に答えた(マージのことかもしれないので、念のため、もう一度聞く)";
    tasks.take_back(why, |_| true)
}

/// チケット(動く前が `old`)が、`now` に動いた。取りやめる・担当から外すのは人なので、質問への答えと同じく、残っている許しを全部
/// 取り消す(1本の PR で何枚か片付けるときなど、関わる仕事を絞ると漏れる)。担当を替えるのはエージェントもするので、関わる仕事だけ
pub fn by_ticket(tasks: &mut Tasks, old: &Ticket, now: State) -> Result<()> {
    let Some(what) = off(now) else { return Ok(()) };
    let holder = old.assignee().map(|a| a.task.as_str());
    tasks.take_back(&what, |t| {
        now != State::Assigned || holder == Some(t.id.as_str()) || tickets_of(t).contains(&*old.id)
    })
}

/// チケットが `now` に動いたことが、マージの許しを取り消すわけになるなら、その文
fn off(now: State) -> Option<String> {
    let what = match now {
        State::Cancelled => "取りやめた",
        State::Assigned => "ほかの担当に渡した",
        State::Todo | State::Candidate => "担当から外した",
        State::Done => return None,
    };
    Some(format!("この仕事のチケットを、{what}"))
}

/// 仕事 `t` がいま進めている PR で片付けるチケット
fn tickets_of(t: &TaskRec) -> BTreeSet<&str> {
    let Some(f) = &t.flow else { return BTreeSet::new() };
    let plan = t.prs.iter().filter(|p| f.pr.is_some() && p.url == f.pr);
    let of = plan.flat_map(|p| p.ticket.iter().chain(&p.also));
    f.ticket.iter().chain(of).map(String::as_str).collect()
}

/// マージを頼む前に、チケットの様子そのものを見る。取り消しを書く前に本体が落ちていても、取りやめたもの・この仕事の担当でないものが
/// あれば分かる
fn left_behind(t: &TaskRec, tickets: &Tickets) -> Option<String> {
    let moved = |id: &str| {
        let k = tickets.get(id).ok()?;
        let mine = k.assignee().is_some_and(|a| a.task == t.id);
        off(k.state).filter(|_| !mine)
    };
    tickets_of(t).into_iter().find_map(moved)
}

/// マージの段の頭で:チケットがこの仕事のものでなくなっていれば、許しを取り消したことにして、質問に出す
pub fn note_tickets(tasks: &mut Tasks, tickets: &Tickets, id: &str) -> Result<()> {
    let why = tasks.get(id).and_then(|t| left_behind(t, tickets).filter(|w| !t.objected(w)));
    why.map_or(Ok(()), |w| tasks.object(id, &w))
}

/// `head` のマージを頼む直前に:チケットのことで聞くことが残っていないか(それを見せたあとで、人が `head` をよいと言ったなら、残って
/// いない)
pub fn settled(t: &TaskRec, tickets: &Tickets, head: &str) -> bool {
    let known = |w: &str| t.refused_merge.as_ref().is_some_and(|r| r.why == w && r.allowed.as_deref() == Some(head));
    left_behind(t, tickets).is_none_or(|w| known(&w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::{Consent, FlowEvent};
    use crate::task::{Created, PrState};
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

    /// 取りやめる・担当から外すと、全部を取り消す(前は、1本の PR で片付けるもう1枚を別の担当に移してから取りやめると、許しが残った)。
    /// 担当を替えると、担当していた仕事と、そのチケットを進めている仕事だけを取り消す。済みにしたのなら、取り消さない
    #[test]
    fn a_moved_ticket_recalls_its_task() {
        use State::*;
        // (チケット, 担当の仕事, どう動いたか, 残る許し)
        for (id, holder, now, want) in [
            ("tk-9", None, Cancelled, [false, false]),
            ("tk-9", Some(0), Todo, [false, false]),
            ("tk-2", None, Candidate, [false, false]),
            ("tk-9", Some(0), Assigned, [false, true]),
            ("tk-2", None, Assigned, [true, false]),
            ("tk-9", None, Assigned, [true, true]),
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

    /// 1本の PR で2枚を片付ける仕事で、もう1枚が別の担当に移り、取りやめになった。取り消しを書く前に本体が落ちていても、頼む直前に
    /// 分かる。見せたあとで人がよいと言えば、もう聞かない
    #[test]
    fn a_ticket_that_left_the_work_is_seen_before_the_merge() {
        let mut two = Two::new("left");
        let id = two.ids[0].clone();
        let mut ks = Tickets::load(&two.dir).unwrap();
        let mut add = |title: &str| {
            let t = json!({"id": "", "title": title, "repo": "/r", "state": "todo"});
            ks.add(serde_json::from_value(t).unwrap()).unwrap().id
        };
        let (x, y) = (add("X"), add("Y"));
        let to = |state: State, task: Option<&str>| {
            let who = task.map(|t| json!({"task": t}));
            serde_json::from_value(json!({"to": state, "assignee": who})).unwrap()
        };
        ks.shift(&x, to(State::Assigned, Some(&id))).unwrap();
        ks.shift(&y, to(State::Assigned, Some(&id))).unwrap();
        // X のワークフローで、X と Y を片付ける PR を出した
        let of = crate::task::For { ticket: Some(x.clone()), also: vec![y.clone()], more: None };
        two.t.plan_for(&id, "題", None, of).unwrap();
        two.t.link(&id, 1, "https://github.com/me/r/pull/1", PrState::Open, None).unwrap();
        for ev in [
            FlowEvent::Started {
                name: "x".into(),
                def: String::new(),
                first: "s".into(),
                ticket: Some(x),
                named: false,
                work: None,
            },
            FlowEvent::Opened { url: "https://github.com/me/r/pull/1".into() },
            FlowEvent::Consented { consent: Consent::Merge, on: "h".into(), merge: false },
        ] {
            two.t.flow(&id, |_| Ok(Some(ev))).unwrap();
        }
        assert!(settled(two.t.get(&id).unwrap(), &ks, "h"));

        for (state, task) in [(State::Assigned, Some("t-other")), (State::Cancelled, None)] {
            ks.shift(&y, to(state, task)).unwrap();
            assert!(!settled(two.t.get(&id).unwrap(), &ks, "h"), "{state:?}");
        }
        note_tickets(&mut two.t, &ks, &id).unwrap();
        let t = two.t.get(&id).unwrap().clone();
        assert!(!t.flow.as_ref().unwrap().consented(Consent::Merge, "h"));
        assert!(t.refused_merge.as_ref().unwrap().why.contains("取りやめた"));
        // 見せたあとの許し
        let known = |head: &str| {
            let mut t = t.clone();
            t.refused_merge.as_mut().unwrap().allowed = Some(head.into());
            settled(&t, &ks, "h")
        };
        assert!(known("h") && !known("h0"));
        // 同じことを、何度も書かない
        note_tickets(&mut two.t, &ks, &id).unwrap();
        assert_eq!(two.t.get(&id).unwrap().refused_merge, t.refused_merge);
    }
}

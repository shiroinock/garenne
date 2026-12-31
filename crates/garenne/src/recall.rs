//! 人が「マージしてよい」と言ったあとで、何かしたときに、前の許しを取り消すかの決まり。
//!
//! 何のためにしたことかは、本体には分からない。だから、その仕事に関わりうるものなら取り消して、もう一度聞く。ここは記録だけを
//! 見て決める(本体を立てずに試せる)。

use crate::flow::Consent;
use crate::task::{Refused, TaskRec, Tasks};
use crate::ticket::{State, Ticket, Tickets};
use anyhow::Result;

/// 人が、エージェントの質問かレビュー依頼に答えた。リードが、子の仕事や、もう渡した仕事のことを聞くこともあり、どの仕事のことかは
/// 本体には分からないので、絞らずに、残っている許しを全部取り消す。許してからマージを頼むまでは、ふつう数秒なので、聞き直しは
/// めったに無い
pub fn by_answer(tasks: &mut Tasks) -> Result<()> {
    let why = "マージしてよいと答えたあとに、エージェントの質問に答えた(マージのことかもしれないので、念のため、もう一度聞く)";
    tasks.take_back(why, |_| true)
}

/// チケット(動く前が `old`)が、`now` に動いた。担当のあったものを取りやめる・担当から外すなら、質問への答えと同じく、残っている許しを
/// 全部取り消す(1本の PR で何枚か片付けるときなど、関わる仕事を絞ると漏れる)。ほか(担当を替える・だれも持っていないものを選ぶか
/// 取りやめる)は、関わる仕事だけ
pub fn by_ticket(tasks: &mut Tasks, old: &Ticket, now: State) -> Result<()> {
    if off(now).is_none() {
        return Ok(());
    }
    let all = old.assignee().is_some() && now != State::Assigned;
    // いまの様子は書かない(あとで戻しても残るので、食い違う。離れたままなら、[`note_tickets`] が出す)
    let why = format!(
        "マージしてよいと答えたあとに、チケット「{}」のタスクリードか様子が変わった(関わりがあるかもしれないので、念のため、もう一度聞く)",
        old.title
    );
    tasks.take_back(&why, |t| all || of(t, old))
}

/// チケットが `now` に動いたことが、マージの許しを取り消すわけになるなら、その言い方
fn off(now: State) -> Option<&'static str> {
    match now {
        State::Cancelled => Some("取りやめた"),
        State::Assigned => Some("ほかのタスクリードに渡した"),
        State::Todo | State::Candidate => Some("タスクリードから外した"),
        State::Done => None,
    }
}

/// チケット `k` が、仕事 `t` のいまの PR に関わりうるか:PR かワークフローに書いてあるものと、渡したことのあるもの(書かずに、同じ PR で
/// 直していることがある)
fn of(t: &TaskRec, k: &Ticket) -> bool {
    let plan = t.flow.as_ref().and_then(|f| f.pr.as_ref());
    let plan = t.prs.iter().filter(|p| plan.is_some() && p.url.as_ref() == plan);
    let named =
        plan.flat_map(|p| p.ticket.iter().chain(&p.also)).chain(t.flow.iter().filter_map(|f| f.ticket.as_ref()));
    let held = k.moves.iter().any(|m| m.assignee.as_ref().is_some_and(|a| a.task == t.id));
    held || named.into_iter().any(|id| *id == k.id)
}

/// 仕事 `t` のチケットのうち、取りやめたものと、もうこの仕事の担当でないものを、全部並べた文。取り消しを書く前に本体が落ちていても、
/// これで分かる
fn left_behind(t: &TaskRec, tickets: &Tickets) -> Option<String> {
    let mut all: Vec<&Ticket> = tickets.all().into_iter().filter(|k| of(t, k)).collect();
    all.sort_by(|a, b| a.id.cmp(&b.id));
    let left = all.into_iter().filter(|k| k.assignee().is_none_or(|a| a.task != t.id));
    let left: Vec<String> = left.filter_map(|k| Some(format!("チケット「{}」を{}", k.title, off(k.state)?))).collect();
    (!left.is_empty()).then(|| left.join("・"))
}

/// マージの段と、マージも一緒に聞く関門の頭で:チケットがこの仕事のものでなくなっていて、いまの様子の全部と `head` を見せたあとの
/// 許しでなければ、許しを取り消して、質問に出す
pub fn note_tickets(tasks: &mut Tasks, tickets: &Tickets, id: &str, head: &str) -> Result<()> {
    let now = tasks.get(id).and_then(|t| {
        let now = left_behind(t, tickets);
        let allowed = t.flow.as_ref().is_some_and(|f| f.consented(Consent::Merge, head));
        let shown = t.refused_merge.as_ref().and_then(|r| r.tickets.as_ref()) == now.as_ref();
        // 戻ってきて、離れたものが無くなったときも、前の様子を質問に残さない
        (!shown || allowed && !settled(t, tickets, head)).then(|| now.unwrap_or_default())
    });
    now.map_or(Ok(()), |w| tasks.show_tickets(id, &w))
}

/// `head` のマージを頼む直前に:チケットのことで聞くことが残っていないか(いまの様子の全部を見せたあとで、人が `head` をよいと言った
/// なら、残っていない)
pub fn settled(t: &TaskRec, tickets: &Tickets, head: &str) -> bool {
    left_behind(t, tickets).is_none_or(|w| {
        let seen = |r: &Refused| r.tickets.as_ref() == Some(&w) && r.allowed.as_deref() == Some(head);
        t.refused_merge.as_ref().is_some_and(seen)
    })
}

/// `head` のマージを頼む直前に:この仕事に関わりうるチケットの完了条件が、main で確かめてあるか(完了条件の無いものは見ない)
pub fn conditions_checked(t: &TaskRec, tickets: &Tickets) -> Result<()> {
    let mut all = tickets.all().into_iter().filter(|k| k.conditions.is_some() && of(t, k));
    all.try_for_each(Ticket::require_conditions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::FlowEvent;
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
            ("tk-9", Some(0), Cancelled, [false, false]),
            ("tk-9", Some(0), Todo, [false, false]),
            ("tk-9", Some(0), Assigned, [false, true]),
            ("tk-2", None, Assigned, [true, false]),
            ("tk-2", None, Cancelled, [true, false]),
            // だれも持っていない、よそのチケットを選ぶ・取りやめる
            ("tk-9", None, Todo, [true, true]),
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

    /// チケットを2枚持つ仕事。`named` なら、X のワークフローで、X と Y を片付ける PR を出してある
    struct Pair {
        two: Two,
        ks: Tickets,
        x: String,
        y: String,
    }

    impl Pair {
        fn new(name: &str, named: bool) -> Pair {
            let mut two = Two::new(name);
            let id = two.ids[0].clone();
            let mut ks = Tickets::load(&two.dir).unwrap();
            let mut add = |title: &str| {
                let t = json!({"id": "", "title": title, "repo": "/r", "state": "todo"});
                ks.add(serde_json::from_value(t).unwrap()).unwrap().id
            };
            let (x, y) = (add("X"), add("Y"));
            let url = "https://github.com/me/r/pull/1";
            let ticket = named.then(|| x.clone());
            let also = if named { vec![y.clone()] } else { vec![] };
            two.t.plan_for(&id, "題", None, crate::task::For { ticket: ticket.clone(), also, more: None }).unwrap();
            two.t.link(&id, 1, url, PrState::Open, None).unwrap();
            let start = FlowEvent::Started {
                name: "x".into(),
                def: String::new(),
                first: "s".into(),
                ticket,
                named: false,
                work: None,
            };
            for ev in [start, FlowEvent::Opened { url: url.into() }] {
                two.t.flow(&id, |_| Ok(Some(ev))).unwrap();
            }
            let mut p = Pair { two, ks, x, y };
            for k in [p.x.clone(), p.y.clone()] {
                p.to(&k, State::Assigned, Some(&id));
            }
            p
        }

        fn to(&mut self, ticket: &str, state: State, task: Option<&str>) {
            let who = task.map(|t| json!({"task": t}));
            self.ks.shift(ticket, serde_json::from_value(json!({"to": state, "assignee": who})).unwrap()).unwrap();
        }

        /// マージの段の頭と同じことをして、`head` の許しがあれば頼めるか
        fn go(&mut self, head: &str) -> bool {
            let id = self.two.ids[0].clone();
            note_tickets(&mut self.two.t, &self.ks, &id, head).unwrap();
            let t = self.two.t.get(&id).unwrap();
            let ok = t.flow.as_ref().unwrap().consented(Consent::Merge, head);
            // 許しがあるのに頼めない、にはならない(聞きも頼みもせずに、回り続ける)
            assert_eq!(ok, ok && settled(t, &self.ks, head));
            ok
        }

        /// 人が、いま見えていることを見て、`head` をよいと言う
        fn allow(&mut self, head: &str) {
            use crate::task::Answering;
            let id = self.two.ids[0].clone();
            let head = head.to_string();
            let ask = FlowEvent::Need { n: 0, consent: Consent::Merge, on: head.clone(), reason: "r".into() };
            self.two.t.flow(&id, |_| Ok(Some(ask))).unwrap();
            let yes = FlowEvent::Consented { consent: Consent::Merge, on: head, merge: false };
            self.two.t.answer_flow(&id, Answering::default(), crate::ask::ALLOW, yes).unwrap();
        }
    }

    /// もう1枚が別の担当に移ったあとで取りやめになった・1枚ずつ離れた、を、取り消しを書く前に落ちていても見分け、そのたびに聞き直す
    #[test]
    fn every_ticket_that_left_is_shown_before_the_merge() {
        let mut p = Pair::new("left", true);
        let (x, y) = (p.x.clone(), p.y.clone());
        p.allow("h");
        assert!(p.go("h"));
        for (ticket, state, task) in
            [(&y, State::Assigned, Some("t-other")), (&y, State::Cancelled, None), (&x, State::Cancelled, None)]
        {
            p.to(ticket, state, task);
            assert!(!p.go("h"), "{ticket} {state:?}");
            p.allow("h");
            assert!(p.go("h"), "見せたあとの許し");
        }
        let why = p.two.t.get(&p.two.ids[0]).unwrap().refused_merge.clone().unwrap().shown("h");
        assert!(["「X」を取りやめた", "「Y」を取りやめた"].iter().all(|w| why.contains(w)), "{why}");
    }

    /// 前に許した commit に戻しても、聞き直す
    #[test]
    fn going_back_to_an_older_head_asks_again() {
        let mut p = Pair::new("back", true);
        let y = p.y.clone();
        p.to(&y, State::Cancelled, None);
        for head in ["h1", "h2", "h1"] {
            assert!(!p.go(head), "{head}");
            p.allow(head);
            assert!(p.go(head), "{head}");
        }
    }

    /// PR にもワークフローにも書いていなくても、渡したことのあるチケットなら見る:担当から外したあとで取りやめても、聞き直す
    #[test]
    fn tickets_not_written_on_the_pr_are_looked_at_too() {
        for named in [false, true] {
            let mut p = Pair::new("unnamed", named);
            let id = p.two.ids[0].clone();
            let z = p
                .ks
                .add(serde_json::from_value(json!({"id": "", "title": "Z", "repo": "/r", "state": "todo"})).unwrap());
            let z = z.unwrap().id;
            p.to(&z, State::Assigned, Some(&id));
            p.allow("h");
            let x = p.x.clone();
            p.to(&x, State::Done, None);
            assert!(p.go("h"));
            for state in [State::Todo, State::Cancelled] {
                let old = p.ks.get(&z).unwrap().clone();
                p.to(&z, state, None);
                by_ticket(&mut p.two.t, &old, state).unwrap();
                assert!(!p.go("h"), "{named} {state:?}");
                p.allow("h");
                assert!(p.go("h"));
            }
        }
    }

    /// チケットのことを足しても、人が言ったことは質問から消えない
    #[test]
    fn the_words_of_the_human_stay_beside_the_tickets() {
        let mut p = Pair::new("words", true);
        let (id, y) = (p.two.ids[0].clone(), p.y.clone());
        p.two.t.record_words(&id, "人が「Y の分を外してから」と答えた");
        p.to(&y, State::Cancelled, None);
        for _ in 0..2 {
            assert!(!p.go("h"));
            let why = p.two.t.get(&id).unwrap().refused_merge.clone().unwrap().shown("h");
            assert!(why.starts_with("人が「Y の分を外してから」と答えた・チケット「Y」を取りやめた。"), "{why}");
        }
        // 別の commit を許してから戻しても、言ったことは残る
        for head in ["h", "h2", "h"] {
            p.allow(head);
            assert!(p.go(head));
        }
        assert!(p.two.t.get(&id).unwrap().refused_merge.clone().unwrap().shown("h").starts_with("人が「Y"));
    }

    /// ほかの仕事のチケットが動いても、ほかの質問に答えても、人がこの仕事について言ったことは、質問から消えない
    #[test]
    fn taking_the_consent_back_keeps_what_the_human_said() {
        let mut p = Pair::new("kept", true);
        let id = p.two.ids[0].clone();
        let said = "人が「Y の分を外してから」と答えた";
        p.two.t.record_words(&id, said);
        let other = p
            .ks
            .add(serde_json::from_value(json!({"id": "", "title": "よそ", "repo": "/r", "state": "todo"})).unwrap());
        let other = other.unwrap().id;
        p.to(&other, State::Assigned, Some("t-other"));
        let old = p.ks.get(&other).unwrap().clone();
        for _ in 0..2 {
            p.allow("h");
            assert!(p.go("h"));
            by_ticket(&mut p.two.t, &old, State::Cancelled).unwrap();
            assert!(!p.go("h"));
            p.allow("h");
            by_answer(&mut p.two.t).unwrap();
            assert!(!p.go("h"));
        }
        let why = p.two.t.get(&id).unwrap().refused_merge.clone().unwrap().shown("h");
        // 取り消したわけは、最新のものだけ
        assert!(why.starts_with(&format!("{said}・マージしてよいと答えたあとに")) && !why.contains("よそ"), "{why}");
    }

    /// 取りやめ → 戻す → また取りやめ、のように同じ様子に2度なっても、前に見せたことにしない(取り消しを書く前に落ちていても)
    #[test]
    fn the_same_state_again_is_shown_again() {
        let mut p = Pair::new("again", true);
        let (id, y) = (p.two.ids[0].clone(), p.y.clone());
        let shown = |p: &Pair| p.two.t.get(&id).unwrap().refused_merge.as_ref().map(|r| r.shown("h"));
        for _ in 0..2 {
            p.to(&y, State::Cancelled, None);
            assert!(!p.go("h"));
            assert!(shown(&p).unwrap().starts_with("チケット「Y」を取りやめた。"));
            p.allow("h");
            assert!(p.go("h"));
            p.to(&y, State::Todo, None);
            assert!(!p.go("h"));
            assert!(shown(&p).unwrap().starts_with("チケット「Y」をタスクリードから外した。"));
            p.allow("h");
            assert!(p.go("h"));
        }
        // この仕事に戻れば、前の様子は残さない
        p.to(&y, State::Assigned, Some(&id));
        assert!(!p.go("h") && shown(&p).is_none());
        p.allow("h");
        assert!(p.go("h"));
    }
}

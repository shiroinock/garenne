//! 会話を始めているところの予約。`garenne resume` と、シェルのペインからの登録が、同じ会話を同時に始めないようにする。

use super::*;
use crate::session::{Agent, SessionRec};

/// 始めている会話と、始めているほう(resume なら、そのセッションの ID。ペインなら無し)
type Entry = (Agent, String, Option<String>);

#[derive(Default)]
pub(super) struct Claims(Vec<Entry>);

impl Claims {
    fn of<'a>(&'a self, agent: Agent, talk: &'a str) -> impl Iterator<Item = &'a Entry> {
        self.0.iter().filter(move |(a, t, _)| *a == agent && t == talk)
    }

    /// resume が始める。ほかの所で始めていれば、予約しない
    fn resume(&mut self, agent: Agent, talk: &str, id: &str) -> bool {
        let free = self.of(agent, talk).next().is_none();
        if free {
            self.0.push((agent, talk.into(), Some(id.into())));
        }
        free
    }

    /// ペインで始める。resume が始めていれば、予約せずに、そのセッションの ID を返す(ペインどうしは、いままでどおり、どちらも始まる)
    fn pane(&mut self, agent: Agent, talk: &str) -> Option<String> {
        let taken = self.of(agent, talk).find_map(|(_, _, id)| id.clone());
        if taken.is_none() {
            self.0.push((agent, talk.into(), None));
        }
        taken
    }

    fn release(&mut self, entry: &Entry) {
        if let Some(i) = self.0.iter().position(|e| e == entry) {
            self.0.swap_remove(i);
        }
    }
}

/// 予約。無くなると外れる
pub(super) struct Claim<'a>(&'a Core, Entry);

impl Drop for Claim<'_> {
    fn drop(&mut self) {
        self.0.claims.lock().unwrap_or_else(|e| e.into_inner()).release(&self.1);
    }
}

pub(super) fn resume<'a>(core: &'a Core, rec: &SessionRec, talk: &str) -> Result<Claim<'a>> {
    if !core.claims.lock().unwrap_or_else(|e| e.into_inner()).resume(rec.agent, talk, &rec.id) {
        bail!("同じ会話を、ほかの所で始めているところなので、始めていない。少し待ってから頼み直す");
    }
    Ok(Claim(core, (rec.agent, talk.into(), Some(rec.id.clone()))))
}

/// 予約できなければ、その会話を始めているセッションの ID
pub(super) fn pane<'a>(core: &'a Core, agent: Agent, talk: &str) -> std::result::Result<Claim<'a>, String> {
    match core.claims.lock().unwrap_or_else(|e| e.into_inner()).pane(agent, talk) {
        Some(id) => Err(id),
        None => Ok(Claim(core, (agent, talk.into(), None))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_is_opened_by_resume_or_by_panes_but_not_both() {
        let (a, mut c) = (Agent::Claude, Claims::default());
        assert!(c.resume(a, "t", "s-1"));
        assert_eq!(c.pane(a, "t").as_deref(), Some("s-1"));
        assert!(!c.resume(a, "t", "s-2"));
        // ほかの会話と、ほかのエージェントは、関わらない
        assert!(c.pane(a, "u").is_none() && c.pane(Agent::Codex, "t").is_none());
        c.release(&(a, "t".into(), Some("s-1".into())));
        // ペインどうしは、どちらも始まる。全部が終わるまで、resume は始めない
        assert!(c.pane(a, "t").is_none() && c.pane(a, "t").is_none());
        c.release(&(a, "t".into(), None));
        assert!(!c.resume(a, "t", "s-1"));
        c.release(&(a, "t".into(), None));
        assert!(c.resume(a, "t", "s-1"));
    }
}

//! タスクの記録。タスクごとに `tasks/<ID>/events.jsonl` へ出来事を1行ずつ追記する。書くのは本体だけ
//! (設計の文書の「8. タスクと積み上がる場所」の「保存」)。本体は立ち上がるときにすべてを読み直してメモリに持つ。

use crate::store::{append_json, read_repaired};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// タスクの中のセッションに、タスクの ID を渡す環境変数
pub const TASK_ENV: &str = "GARENNE_TASK_ID";

/// 記録の版。行ごとに入れる
const LINE_VERSION: u32 = 1;

/// タスクのいまの姿(記録を読み直して組み立てる)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRec {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// 元のチェックアウトの場所
    pub repo: String,
    /// 枝分かれのもとのブランチ(`main` など)と、実際に分けた元(`origin/main` など)
    pub base: String,
    pub start: String,
    pub branch: String,
    /// worktree の枠の場所
    pub worktree: String,
    /// 頼んだタスク(子のタスクのとき)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// 頼んだセッション(人なら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    pub created_ms: u64,
    /// リードのセッション
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    /// タスクの中のセッション(リードを含む)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<String>,
    /// 終わった(枠は空き、次のタスクが使い回せる)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
    /// 終わった理由(リードを立てられなかった、など)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_reason: Option<String>,
}

/// タスクを作ったときに残すもの
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Created {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub repo: String,
    pub base: String,
    pub start: String,
    pub branch: String,
    pub worktree: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    Created(Created),
    /// セッションがタスクに入った(リードなら lead)
    Joined {
        session: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        lead: bool,
    },
    /// タスクが終わった
    Closed {
        reason: String,
    },
}

pub struct Tasks {
    dir: PathBuf,
    list: BTreeMap<String, TaskRec>,
    /// ID を決めて、記録するまで押さえているもの
    reserved: BTreeSet<String>,
}

/// タスクの ID に使える形(`t-` に英小文字と数字)
pub fn valid_task_id(s: &str) -> bool {
    s.strip_prefix("t-").is_some_and(|r| {
        !r.is_empty() && r.len() <= 32 && r.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

impl Tasks {
    /// 記録をすべて読み直す
    pub fn load(data_dir: &Path) -> Result<Self> {
        let dir = data_dir.join("tasks");
        garenne_pty::create_private_dir(&dir)?;
        let mut list = BTreeMap::new();
        for entry in std::fs::read_dir(&dir).with_context(|| format!("{} を読めない", dir.display()))? {
            let entry = entry?;
            let Some(id) = entry.file_name().to_str().map(str::to_string) else { continue };
            if !valid_task_id(&id) || !entry.file_type()?.is_dir() {
                continue;
            }
            // 1つのタスクの記録が読めなくても、本体は立ち上げる(ほかのタスクやセッションまで使えなくならないように)
            match load_one(&id, &entry.path().join("events.jsonl")) {
                Ok(Some(rec)) => {
                    list.insert(id, rec);
                }
                Ok(None) => {}
                Err(e) => eprintln!("garenne: タスク {id} の記録を読めないので飛ばす: {e:#}"),
            }
        }
        let mut t = Tasks { dir, list, reserved: BTreeSet::new() };
        // リードがいないまま開いているのは、立てる途中で本体が止まったもの。終わりにして枠を空ける
        let stale: Vec<String> =
            t.list.values().filter(|r| !r.closed && r.lead.is_none()).map(|r| r.id.clone()).collect();
        for id in stale {
            if let Err(e) = t.close(&id, "リードを立てる途中で本体が止まった") {
                eprintln!("garenne: タスク {id} を終わりにできない: {e:#}");
            }
        }
        Ok(t)
    }

    pub fn all(&self) -> impl Iterator<Item = &TaskRec> {
        self.list.values()
    }

    pub fn get(&self, id: &str) -> Option<&TaskRec> {
        self.list.get(id)
    }

    /// セッションが入っている(終わっていない)タスク
    pub fn of_session(&self, session: &str) -> Option<&TaskRec> {
        self.list.values().find(|t| !t.closed && t.sessions.iter().any(|s| s == session))
    }

    /// 終わっていないタスクが使っている枠
    pub fn used_worktrees(&self) -> BTreeSet<PathBuf> {
        self.list.values().filter(|t| !t.closed).map(|t| PathBuf::from(&t.worktree)).collect()
    }

    /// 新しい ID を決めて押さえる(作るか、`release` で放すまで)
    pub fn mint_id(&mut self) -> Result<String> {
        for _ in 0..100 {
            let id = format!("t-{}", crate::session::random_base36(6)?);
            if !self.list.contains_key(&id) && !self.reserved.contains(&id) && !self.dir.join(&id).exists() {
                self.reserved.insert(id.clone());
                return Ok(id);
            }
        }
        bail!("タスクの ID を決められない")
    }

    pub fn release(&mut self, id: &str) {
        self.reserved.remove(id);
    }

    pub fn create(&mut self, id: &str, c: Created) -> Result<TaskRec> {
        if !self.reserved.contains(id) {
            bail!("押さえていないタスクの ID: {id}");
        }
        let dir = self.dir.join(id);
        garenne_pty::create_private_dir(&dir)?;
        let at_ms = crate::store::now_ms();
        self.write(id, at_ms, Event::Created(c.clone()))?;
        self.reserved.remove(id);
        let rec = from_created(id, at_ms, c);
        self.list.insert(id.to_string(), rec.clone());
        Ok(rec)
    }

    /// セッションをタスクに入れる
    pub fn join(&mut self, id: &str, session: &str, lead: bool) -> Result<TaskRec> {
        let t = self.list.get(id).with_context(|| format!("タスク {id} が無い"))?;
        if t.closed {
            bail!("タスク {id} はもう終わっている");
        }
        if let Some(other) = self.of_session(session).filter(|o| o.id != id) {
            bail!("{session} はもうタスク {} に入っている", other.id);
        }
        self.write(id, crate::store::now_ms(), Event::Joined { session: session.to_string(), lead })?;
        let t = self.list.get_mut(id).unwrap();
        apply_join(t, session, lead);
        Ok(t.clone())
    }

    pub fn close(&mut self, id: &str, reason: &str) -> Result<TaskRec> {
        let t = self.list.get(id).with_context(|| format!("タスク {id} が無い"))?;
        if !t.closed {
            self.write(id, crate::store::now_ms(), Event::Closed { reason: reason.to_string() })?;
            let t = self.list.get_mut(id).unwrap();
            t.closed = true;
            t.closed_reason = Some(reason.to_string());
        }
        Ok(self.list[id].clone())
    }

    fn write(&self, id: &str, at_ms: u64, ev: Event) -> Result<()> {
        append_json(&self.dir.join(id).join("events.jsonl"), &Line { v: LINE_VERSION, at_ms, ev })
    }
}

fn from_created(id: &str, at_ms: u64, c: Created) -> TaskRec {
    TaskRec {
        id: id.to_string(),
        title: c.title,
        body: c.body,
        repo: c.repo,
        base: c.base,
        start: c.start,
        branch: c.branch,
        worktree: c.worktree,
        parent: c.parent,
        by: c.by,
        created_ms: at_ms,
        lead: None,
        sessions: Vec::new(),
        closed: false,
        closed_reason: None,
    }
}

fn apply_join(t: &mut TaskRec, session: &str, lead: bool) {
    if !t.sessions.iter().any(|s| s == session) {
        t.sessions.push(session.to_string());
    }
    if lead {
        t.lead = Some(session.to_string());
    }
}

fn load_one(id: &str, path: &Path) -> Result<Option<TaskRec>> {
    let Some(buf) = read_repaired(path)? else { return Ok(None) };
    let mut rec: Option<TaskRec> = None;
    for (i, raw) in buf.split(|&c| c == b'\n').filter(|l| !l.is_empty()).enumerate() {
        // 読めない行と版の違う行は飛ばす(セッションの記録と同じ。新しい版の本体が書いた行があっても立ち上がるように)
        let line: Line = match serde_json::from_slice(raw) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("garenne: {} の {} 行目を飛ばす: {e}", path.display(), i + 1);
                continue;
            }
        };
        if line.v != LINE_VERSION {
            eprintln!("garenne: {} の {} 行目は版が違うので飛ばす: {}", path.display(), i + 1, line.v);
            continue;
        }
        match (line.ev, rec.as_mut()) {
            (Event::Created(c), None) => rec = Some(from_created(id, line.at_ms, c)),
            (Event::Created(_), Some(_)) => bail!("{} の {} 行目で、作り直している", path.display(), i + 1),
            (_, None) => bail!("{} の {} 行目が、作る前にある", path.display(), i + 1),
            (Event::Joined { session, lead }, Some(t)) => apply_join(t, &session, lead),
            (Event::Closed { reason }, Some(t)) => {
                t.closed = true;
                t.closed_reason = Some(reason);
            }
        }
    }
    Ok(rec)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn created(n: &str) -> Created {
        Created {
            title: format!("題 {n}"),
            body: None,
            repo: "/r".into(),
            base: "main".into(),
            start: "origin/main".into(),
            branch: format!("o/{n}"),
            worktree: format!("/w/slot-{n}"),
            parent: None,
            by: None,
        }
    }

    #[test]
    fn tasks_are_read_back_after_a_restart() {
        let d = std::env::temp_dir().join(format!("garenne-tasks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut t = Tasks::load(&d).unwrap();
        let a = t.mint_id().unwrap();
        assert!(valid_task_id(&a), "{a}");
        t.create(&a, created("1")).unwrap();
        t.join(&a, "claude-aaaaaa", true).unwrap();
        t.join(&a, "claude-bbbbbb", false).unwrap();
        let b = t.mint_id().unwrap();
        t.create(&b, created("2")).unwrap();
        // 1つのセッションは1つのタスクにだけ入る
        assert!(t.join(&b, "claude-bbbbbb", false).is_err());
        t.close(&b, "リードを立てられなかった").unwrap();
        assert_eq!(t.used_worktrees(), [PathBuf::from("/w/slot-1")].into());

        // 途中で切れた最後の行は捨てて読み直す
        let path = d.join("tasks").join(&a).join("events.jsonl");
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut f, b"{\"v\":1,\"at_ms\":1,\"t\":\"clo").unwrap();

        // 立てる途中で止まった(リードのいない)タスクと、読めない行のあるタスク
        let c = t.mint_id().unwrap();
        t.create(&c, created("3")).unwrap();
        let bad = d.join("tasks").join(&b).join("events.jsonl");
        let mut f2 = std::fs::OpenOptions::new().append(true).open(&bad).unwrap();
        std::io::Write::write_all(&mut f2, b"not json\n{\"v\":9,\"at_ms\":1,\"t\":\"closed\",\"reason\":\"x\"}\n")
            .unwrap();

        let again = Tasks::load(&d).unwrap();
        let rc = again.get(&c).unwrap();
        assert!(rc.closed, "{rc:?}");
        assert_eq!(rc.closed_reason.as_deref(), Some("リードを立てる途中で本体が止まった"));
        let ra = again.get(&a).unwrap();
        assert_eq!(ra.lead.as_deref(), Some("claude-aaaaaa"));
        assert_eq!(ra.sessions, ["claude-aaaaaa", "claude-bbbbbb"]);
        assert!(!ra.closed);
        assert_eq!(again.of_session("claude-bbbbbb").map(|t| t.id.as_str()), Some(a.as_str()));
        let rb = again.get(&b).unwrap();
        assert!(rb.closed);
        assert_eq!(rb.closed_reason.as_deref(), Some("リードを立てられなかった"));
        let _ = std::fs::remove_dir_all(&d);
    }
}

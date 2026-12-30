//! セッションの中で動く副エージェント(Claude Code の Agent ツールなどが立てるもの)。
//!
//! Claude Code の mod が、立つ・終わるたびと、動いているあいだ決まった間で、いま動いているものの全部を届ける
//! (`garenne subagents`)。本体は、前に届いたものとの違いから、始まりと終わりを `<データの置き場>/subagents.jsonl` に
//! 時刻つきで残す。差分でなく全部を受けるので、取りこぼしても次で揃う。頼みの本文と答えは受けない(題と種類だけ)。

use crate::store::{append_json, read_repaired};
use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// 動いている副エージェントの1つ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, JsonSchema)]
pub struct Subagent {
    pub id: String,
    /// 頼みの短い題
    pub title: String,
    /// 種類(general-purpose・Explore など)
    pub kind: String,
    pub started_ms: u64,
    /// 副エージェントの中から立てられたなら、立てたもの
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// いましていること(分かるときだけ。記録には残さない)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// 自分のターンは終わり、裏の仕事や知らせを待っている
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(extend("x-other" = true))]
pub enum Outcome {
    /// 答えて終わった
    Done,
    /// 途中で止められた
    Stopped,
    Failed,
    /// 終わり方も、終わった時刻も分からない(セッションごと終わった、など)
    #[serde(other)]
    Unknown,
}

/// mod が届けるもの
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Report {
    /// いま動いているものの全部
    pub running: Vec<Subagent>,
    /// 前に届けてから終わったものの、終わり方
    #[serde(default)]
    pub ended: BTreeMap<String, Outcome>,
}

/// 1つのセッションで受ける数の上限と、文の長さの上限(文字)
const MAX: usize = 64;
const TEXT_MAX: usize = 200;

/// 制御文字を空白にした1行に詰め、長ければ切る
fn one_line(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    t.trim().chars().take(TEXT_MAX).collect()
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    Started { session: String, agent: Subagent },
    Ended { session: String, id: String, outcome: Outcome },
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(1))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(1)
}

pub fn file(data: &Path) -> PathBuf {
    data.join("subagents.jsonl")
}

/// いま動いているもの(セッションごと)
pub struct Subagents {
    path: PathBuf,
    open: BTreeMap<String, Vec<Subagent>>,
}

impl Subagents {
    /// 記録から、終わりの書かれていないものを戻す(本体を入れ替えても、動いているものが消えないように)
    pub fn load(data: &Path) -> Result<Subagents> {
        let path = file(data);
        let mut all = Subagents { path, open: BTreeMap::new() };
        let buf = read_repaired(&all.path).context("副エージェントの記録が読めない")?.unwrap_or_default();
        // 読めない行は飛ばす(画面に出すためのもので、本体を立てられなくするほどのものではない)
        for l in buf.split(|&c| c == b'\n').filter_map(|l| serde_json::from_slice::<Line>(l).ok()) {
            all.apply(l.ev);
        }
        Ok(all)
    }

    fn apply(&mut self, ev: Event) {
        match ev {
            Event::Started { session, agent } => {
                let list = self.open.entry(session).or_default();
                list.retain(|a| a.id != agent.id);
                list.push(agent);
            }
            Event::Ended { session, id, .. } => {
                if let Some(list) = self.open.get_mut(&session) {
                    list.retain(|a| a.id != id);
                    if list.is_empty() {
                        self.open.remove(&session);
                    }
                }
            }
        }
    }

    fn write(&mut self, at_ms: u64, ev: Event) -> Result<()> {
        let line = Line { v: 1, at_ms, ev };
        append_json(&self.path, &line)?;
        self.apply(line.ev);
        Ok(())
    }

    pub fn of(&self, session: &str) -> &[Subagent] {
        self.open.get(session).map_or(&[], Vec::as_slice)
    }

    /// 届いたものに揃える。見え方が変わったか
    pub fn report(&mut self, session: &str, report: Report, at_ms: u64) -> Result<bool> {
        let mut running: Vec<Subagent> = Vec::new();
        for a in report.running.into_iter().take(MAX) {
            if a.id.is_empty() || a.id.len() > TEXT_MAX || running.iter().any(|r| r.id == a.id) {
                continue;
            }
            running.push(Subagent {
                title: one_line(&a.title),
                kind: one_line(&a.kind),
                doing: a.doing.as_deref().map(one_line).filter(|d| !d.is_empty()),
                ..a
            });
        }
        let before = self.of(session).to_vec();
        if before == running {
            return Ok(false);
        }
        let session = session.to_string();
        for a in before.iter().filter(|a| !running.iter().any(|r| r.id == a.id)) {
            let outcome = report.ended.get(&a.id).copied().unwrap_or(Outcome::Unknown);
            self.write(at_ms, Event::Ended { session: session.clone(), id: a.id.clone(), outcome })?;
        }
        for a in running.iter().filter(|a| !before.iter().any(|b| b.id == a.id)) {
            let agent = Subagent { doing: None, waiting: false, ..a.clone() };
            self.write(at_ms, Event::Started { session: session.clone(), agent })?;
        }
        if !running.is_empty() {
            self.open.insert(session, running);
        }
        Ok(true)
    }

    /// セッションが終わった:中で動いていたものも終わったとする
    pub fn forget(&mut self, session: &str, at_ms: u64) -> Result<()> {
        self.report(session, Report::default(), at_ms).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-subagents-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn agent(id: &str) -> Subagent {
        Subagent {
            id: id.into(),
            title: format!("{id} の仕事"),
            kind: "Explore".into(),
            started_ms: 1,
            parent: None,
            doing: None,
            waiting: false,
        }
    }

    fn running(ids: &[&str]) -> Report {
        Report { running: ids.iter().map(|i| agent(i)).collect(), ..Default::default() }
    }

    #[test]
    fn starts_and_ends_are_recorded_and_survive_a_restart() {
        let dir = scratch("record");
        let mut s = Subagents::load(&dir).unwrap();
        assert!(!s.report("lead", Report::default(), 5).unwrap());
        assert!(!file(&dir).exists());
        assert!(s.report("lead", running(&["a", "b"]), 10).unwrap());
        assert!(!s.report("lead", running(&["a", "b"]), 11).unwrap());
        // していることが変わったら見え方は変わるが、記録には残さない
        let mut r = running(&["a", "b"]);
        r.running[0].doing = Some("調べて\nいる".into());
        assert!(s.report("lead", r, 12).unwrap());
        assert_eq!(s.of("lead")[0].doing.as_deref(), Some("調べて いる"));

        let mut s = Subagents::load(&dir).unwrap();
        assert_eq!(s.of("lead"), [agent("a"), agent("b")]);
        let ended = [("a".to_string(), Outcome::Stopped)].into();
        assert!(s.report("lead", Report { running: vec![agent("b")], ended }, 20).unwrap());
        s.forget("lead", 30).unwrap();
        assert!(s.of("lead").is_empty() && Subagents::load(&dir).unwrap().open.is_empty());

        let text = std::fs::read_to_string(file(&dir)).unwrap();
        let got: Vec<(String, u64, String)> = text
            .lines()
            .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
            .map(|v| (v["t"].as_str().unwrap().into(), v["at_ms"].as_u64().unwrap(), v["outcome"].to_string()))
            .collect();
        let line = |t: &str, at, o: &str| (t.to_string(), at, o.to_string());
        assert_eq!(
            got,
            [
                line("started", 10, "null"),
                line("started", 10, "null"),
                line("ended", 20, "\"stopped\""),
                line("ended", 30, "\"unknown\"")
            ]
        );
    }

    #[test]
    fn too_many_and_too_long_are_cut() {
        let dir = scratch("cut");
        let mut s = Subagents::load(&dir).unwrap();
        let mut all: Vec<_> = (0..100).map(|i| agent(&format!("a{i}"))).collect();
        all[1].id = "a0".into();
        all[0].title = "長".repeat(500);
        s.report("lead", Report { running: all, ..Default::default() }, 1).unwrap();
        assert_eq!(s.of("lead").len(), MAX - 1);
        assert_eq!(s.of("lead")[0].title.chars().count(), TEXT_MAX);
    }
}

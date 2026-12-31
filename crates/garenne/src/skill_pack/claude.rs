//! Claude Code への渡し方:plugin のフォルダを作り、`--plugin-dir` で場所を渡す。skill は `garenne-<ロール>:<名前>` の名前で一覧に
//! 出るので、人の同じ名前の skill とは両方残る(2.1.358 で確かめた)。

use super::{Pack, Set};
use crate::session::Agent;
use anyhow::Result;
use std::path::Path;

const MANIFEST: &str = ".claude-plugin/plugin.json";

pub struct Claude;

impl Pack for Claude {
    fn agent(&self) -> Agent {
        Agent::Claude
    }

    fn form(&self) -> u32 {
        1
    }

    fn write(&self, set: &Set, to: &Path) -> Result<()> {
        let about = serde_json::json!({
            "name": format!("garenne-{}", set.role),
            "version": set.version,
            "description": "garenne のこのロールが、場面ごとに使う手順",
        });
        std::fs::create_dir_all(to.join(".claude-plugin"))?;
        std::fs::write(to.join(MANIFEST), serde_json::to_vec_pretty(&about)?)?;
        for (name, text) in set.skills {
            let dir = to.join("skills").join(name);
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join("SKILL.md"), text)?;
        }
        Ok(())
    }

    fn whole(&self, dir: &Path, skills: &[&str]) -> bool {
        let has = |p: std::path::PathBuf| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0);
        has(dir.join(MANIFEST)) && skills.iter().all(|s| has(dir.join("skills").join(s).join("SKILL.md")))
    }

    fn args(&self, dir: &Path) -> Vec<String> {
        vec!["--plugin-dir".into(), dir.to_string_lossy().into_owned()]
    }
}

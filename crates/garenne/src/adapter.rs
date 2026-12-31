//! エージェントごとのアダプター(設計の文書(非公開)の「6. エージェントの持ち込み」)。
//!
//! 今は、コマンドと、モデル・effort の渡し方だけを持つ。同梱のもの(`agents/*.toml`)だけを読む。

use crate::session::Agent;
use serde::Deserialize;
use std::path::PathBuf;
use std::sync::LazyLock;

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Adapter {
    id: Agent,
    /// 立てるコマンド(プログラムと、いつも付ける引数)
    pub command: Vec<String>,
    model_flag: Vec<String>,
    effort_flag: Vec<String>,
    /// 会話を続きから始める引数。無ければ、まだできない
    #[serde(default)]
    resume_flag: Vec<String>,
    talk: Option<Talk>,
}

/// 会話の記録の場所
#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
struct Talk {
    home_env: String,
    home: String,
    dir: String,
    file: String,
}

impl Adapter {
    /// `agent` のアダプター
    pub fn of(agent: Agent) -> &'static Adapter {
        ALL.iter().find(|a| a.id == agent).expect("どのエージェントにも、同梱のアダプターがある")
    }

    pub fn model_args(&self, model: &str) -> Vec<String> {
        fill(&self.model_flag, "{model}", model)
    }

    pub fn effort_args(&self, effort: &str) -> Vec<String> {
        fill(&self.effort_flag, "{effort}", effort)
    }

    /// 会話 `conversation` を続きから始める引数(空なら、できない)
    pub fn resume_args(&self, conversation: &str) -> Vec<String> {
        fill(&self.resume_flag, "{conversation}", conversation)
    }

    /// 会話 `conversation` の記録があるか(あるかだけを見て、中は読まない)。`env` はエージェントを動かす環境
    pub fn has_talk(&self, conversation: &str, env: impl Fn(&str) -> Option<PathBuf>) -> bool {
        let Some(t) = &self.talk else { return false };
        let Some(home) = env(&t.home_env).or_else(|| Some(env("HOME")?.join(&t.home))) else { return false };
        let file = t.file.replace("{conversation}", conversation);
        let dirs = std::fs::read_dir(home.join(&t.dir)).into_iter().flatten().flatten();
        dirs.map(|d| d.path().join(&file)).any(|p| p.is_file())
    }
}

fn fill(flag: &[String], key: &str, value: &str) -> Vec<String> {
    flag.iter().map(|f| f.replace(key, value)).collect()
}

/// モデルや effort として引数に入れてよい値か(オプションと読まれるもの・Codex の `-c` の文字列を閉じるものは断る)
pub fn usable_value(v: &str) -> bool {
    !v.is_empty() && !v.starts_with('-') && !v.chars().any(|c| c.is_control() || matches!(c, '"' | '\\'))
}

static ALL: LazyLock<Vec<Adapter>> = LazyLock::new(|| {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        agent: Adapter,
    }
    [include_str!("../agents/claude.toml"), include_str!("../agents/codex.toml")]
        .iter()
        .map(|t| toml::from_str::<File>(t).expect("同梱のアダプターは読める").agent)
        .collect()
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_agent_has_a_bundled_adapter() {
        use clap::ValueEnum;
        for &a in Agent::value_variants() {
            let ad = Adapter::of(a);
            assert_eq!(ad.command, [a.name()]);
            // 値が、引数のどこかに1つだけ入る
            for args in [ad.model_args("VALUE"), ad.effort_args("VALUE")] {
                assert_eq!(args.concat().matches("VALUE").count(), 1, "{args:?}");
                assert!(!args.concat().contains('{'), "{args:?}");
            }
        }
        assert_eq!(Adapter::of(Agent::Codex).effort_args("high"), ["-c", "model_reasoning_effort=\"high\""]);
        for bad in ["", "-x", "a\nb", "a\"b", "a\\b"] {
            assert!(!usable_value(bad), "{bad:?}");
        }
        assert!(usable_value("opus[1m]"));
    }
}

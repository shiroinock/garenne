//! どのエージェントのどのモデルに、なぜ仕事を渡したか。セッションとワークフローの段の記録に残し、あとで比べる。

use crate::session::Agent;
use crate::workflow::Tier;
use serde::{Deserialize, Serialize};

/// 選んだわけ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum Why {
    /// 頼んだ側が、エージェントかモデルを名指しした
    Named,
    /// だれも指していないので、頼みごとに決まっているものにした(リードは Claude Code。余った枠で始める
    /// チケットなら、余っているほう。`garenne review` は Codex)
    Default,
    /// プロファイルの候補の先頭
    First { profile: String },
    /// 先頭では役に合わないので、並びの中から合うものにした(実装と違うほうのレビュー、Claude Code でしか流せないもの)
    Fit { profile: String },
    /// プロファイルが無いので、決まったものにした
    NoProfile,
    /// この版の知らないわけ(新しい版が書いた)
    #[serde(other)]
    Other,
}

impl Why {
    pub fn text(&self) -> String {
        match self {
            Why::Named => "名指し".into(),
            Why::Default => "指していないので、決まったもの".into(),
            Why::First { profile } => format!("プロファイル {profile} の先頭"),
            Why::Fit { profile } => format!("プロファイル {profile} のうち、役に合うもの"),
            Why::NoProfile => "プロファイルが無い".into(),
            Why::Other => "分からない".into(),
        }
    }
}

/// 選んだもの。モデルと effort は、無ければ CLI の既定
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// 頼んだ重さ(名指しなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    pub why: Why,
}

impl Pick {
    /// 人に見せる文(例:codex、モデル gpt、effort high、重さ standard(プロファイル pace の先頭))
    pub fn text(&self, agent: Agent) -> String {
        let of = |name: &str, v: Option<&str>| v.map(|v| format!("、{name} {v}")).unwrap_or_default();
        let (model, effort) = (of("モデル", self.model.as_deref()), of("effort", self.effort.as_deref()));
        format!("{}{model}{effort}{}({})", agent.name(), of("重さ", self.tier.map(Tier::name)), self.why.text())
    }
}

/// エージェントの段を、だれが進めたか
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub session: String,
    pub agent: Agent,
    /// 立てたときに選んだもの(記録の無いセッションなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<Pick>,
}

impl Made {
    pub fn text(&self) -> String {
        self.pick.as_ref().map_or_else(|| self.agent.name().into(), |p| p.text(self.agent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_newer_version_writes_can_still_be_read() {
        let p: Pick = serde_json::from_str(r#"{"model":"m","tier":"heavy","why":{"by":"behind","x":1}}"#).unwrap();
        assert_eq!((p.why.clone(), p.tier), (Why::Other, Some(Tier::Heavy)));
        assert_eq!(p.text(Agent::Codex), "codex、モデル m、重さ heavy(分からない)");
        let p = Pick { model: None, effort: None, tier: None, why: Why::First { profile: "pace".into() } };
        let kept = serde_json::to_string(&p).unwrap();
        assert_eq!(kept, r#"{"why":{"by":"first","profile":"pace"}}"#);
        assert_eq!(serde_json::from_str::<Pick>(&kept).unwrap(), p);
    }
}

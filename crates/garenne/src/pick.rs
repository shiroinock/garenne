//! どのエージェントのどのモデルに、なぜ仕事を渡したか。セッションとワークフローの段の記録に残し、あとで比べる。

use crate::session::Agent;
use crate::workflow::Tier;
use serde::{Deserialize, Serialize};

/// 選んだわけ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(tag = "by", rename_all = "snake_case")]
#[schemars(extend("x-other" = true))]
pub enum Why {
    /// 頼んだ側が、エージェントかモデルを名指しした
    Named,
    /// モデルを指していないので、プロファイルの `start` に書いた、その役のもの。`named` は、エージェントは指したか
    /// (分からなければ None)
    Start {
        profile: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        named: Option<bool>,
    },
    /// だれも指していないので、頼みごとに決まっているものにした(リードは Claude Code。余った枠で始める
    /// チケットなら、余っているほう。`garenne review` は Codex)
    Default,
    /// プロファイルの候補の先頭
    First { profile: String },
    /// プロファイルの候補のうち、週の枠がはっきり余っているほう
    Room { profile: String },
    /// 先頭では役に合わないので、並びの中から合うものにした(実装と違うほうのレビュー、Claude Code でしか流せないもの)
    Fit { profile: String },
    /// プロファイルが無いので、決まったものにした
    NoProfile,
    /// 分からない(前の版の CLI が頼んだか、新しい版が書いた、この版の知らないわけ)
    #[serde(other)]
    Other,
}

impl Why {
    /// 頼んだ側が指したか(分からなければ None)から
    pub fn of(named: Option<bool>) -> Why {
        match named {
            Some(true) => Why::Named,
            Some(false) => Why::Default,
            None => Why::Other,
        }
    }

    /// エージェントを指したか(`of` の逆)
    pub fn named(&self) -> Option<bool> {
        match self {
            Why::Named => Some(true),
            Why::Default => Some(false),
            _ => None,
        }
    }

    pub fn text(&self) -> String {
        match self {
            Why::Named => "名指し".into(),
            Why::Start { profile, named } => {
                let agent = if *named == Some(true) { "エージェントは名指し、モデルは" } else { "" };
                format!("{agent}プロファイル {profile} の、始めるときのモデル")
            }
            Why::Default => "指していないので、決まったもの".into(),
            Why::First { profile } => format!("プロファイル {profile} の先頭"),
            Why::Room { profile } => format!("プロファイル {profile} のうち、枠が余っているほう"),
            Why::Fit { profile } => format!("プロファイル {profile} のうち、役に合うもの"),
            Why::NoProfile => "プロファイルが無い".into(),
            Why::Other => "分からない".into(),
        }
    }
}

/// 選んだもの。モデルと effort は、無ければ CLI の既定。`model` は書いてあったとおりの名前(`opus`・`sol` など)で、
/// `sent` は、それを始めるときにどの ID にして渡したか、`ran` は、実際にどのモデルが動いたか
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Pick {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 系列の名前から garenne が決めて、CLI に渡した ID(名前をそのまま渡したものには無い)。動いたとも、替わらなかったとも限らない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    /// 実際のモデルの ID。エージェントが知らせてきたものだけ(前の版の記録と、分からないものには無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// 頼んだ重さ(名指しなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
    pub why: Why,
    /// 選ぶときに見た、エージェントごとの週の枠(見ていなければ空)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rooms: Vec<crate::split::Room>,
}

impl Pick {
    /// 続きから始めるときに、CLI に渡す名前(系列の名前から決めた ID があれば、そちら)
    pub fn model_arg(&self) -> Option<&str> {
        self.sent.as_deref().or(self.model.as_deref())
    }

    /// 人に見せる文(例:codex、モデル gpt、effort high、重さ standard(プロファイル pace の先頭))
    pub fn text(&self, agent: Agent) -> String {
        let of = |name: &str, v: Option<&str>| v.map(|v| format!("、{name} {v}")).unwrap_or_default();
        // 指していなければ、CLI の既定(わけの「名指し」は、エージェントのこと)
        let model = match (&self.model, &self.ran) {
            (None, None) => "、既定のモデル".into(),
            // 途中で替えたものかもしれないので、既定のものとは言わない
            (None, ran) => of("実際のモデル", ran.as_deref()),
            (Some(asked), None) if let Some(sent) = &self.sent => format!("、モデル {asked}(渡した ID は {sent})"),
            (asked, ran) => of("モデル", model_text(asked.as_deref(), ran.as_deref()).as_deref()),
        };
        let effort = of("effort", self.effort.as_deref());
        let rooms = crate::split::text(&self.rooms);
        let rooms = if rooms.is_empty() { rooms } else { format!("。{rooms}") };
        format!("{}{model}{effort}{}({}{rooms})", agent.name(), of("重さ", self.tier.map(Tier::name)), self.why.text())
    }
}

/// 頼んだ名前と、実際のモデル(同じなら1つだけ)
pub fn model_text(asked: Option<&str>, ran: Option<&str>) -> Option<String> {
    match (asked, ran) {
        (Some(a), Some(r)) if a != r => Some(format!("{a}(実際は {r})")),
        (a, r) => r.or(a).map(String::from),
    }
}

/// 段を、だれが進めたか(レビューと動かして確かめる段は、流したエージェント。答えを読めなくても残るように、始めるときに書く)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct Made {
    /// 一覧に出るセッション(レビューと動かして確かめる段には無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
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
    fn the_model_is_told_by_how_it_was_decided() {
        let pick = |model: Option<&str>, ran: Option<&str>| {
            let (model, ran) = (model.map(String::from), ran.map(String::from));
            Pick { model, sent: None, ran, effort: None, tier: None, why: Why::Named, rooms: Vec::new() }
        };
        // 渡しただけの ID を、実際のものとは言わない。知らせてきたものがあれば、そちら
        let sent = |ran| Pick { sent: Some("gpt-6.10-sol".into()), ..pick(Some("sol"), ran) }.text(Agent::Codex);
        assert_eq!(sent(None), "codex、モデル sol(渡した ID は gpt-6.10-sol)(名指し)");
        let to = |sent: Option<&str>| Pick { sent: sent.map(String::from), ..pick(Some("sol"), Some("x")) };
        assert_eq!(
            [Some("gpt-6.10-sol"), None].map(|s| to(s).model_arg().map(String::from)),
            [Some("gpt-6.10-sol".into()), Some("sol".into())]
        );
        assert_eq!(sent(Some("gpt-6.9-sol")), "codex、モデル sol(実際は gpt-6.9-sol)(名指し)");
        let text = |model: Option<&str>, ran: Option<&str>| pick(model, ran).text(Agent::Claude);
        assert_eq!(text(None, None), "claude、既定のモデル(名指し)");
        assert_eq!(text(None, Some("claude-opus-5-6")), "claude、実際のモデル claude-opus-5-6(名指し)");
        assert_eq!(text(Some("opus"), Some("claude-opus-5-6")), "claude、モデル opus(実際は claude-opus-5-6)(名指し)");
        assert_eq!(text(Some("opus"), None), "claude、モデル opus(名指し)");
        // モデルを設定から決めても、エージェントを指したかは残る
        for (why, named) in [(Why::Named, Some(true)), (Why::Default, Some(false)), (Why::Other, None)] {
            assert_eq!(why.named(), named);
            let start = Why::Start { profile: "p".into(), named: why.named() };
            assert_eq!(start.text().contains("エージェントは名指し"), named == Some(true));
            assert_eq!(serde_json::from_str::<Why>(&serde_json::to_string(&start).unwrap()).unwrap(), start);
        }
    }

    #[test]
    fn what_an_older_cli_does_not_say_is_not_guessed() {
        assert_eq!([Some(true), Some(false), None].map(Why::of), [Why::Named, Why::Default, Why::Other]);
    }

    #[test]
    fn what_a_newer_version_writes_can_still_be_read() {
        let p: Pick = serde_json::from_str(r#"{"model":"m","tier":"heavy","why":{"by":"behind","x":1}}"#).unwrap();
        assert_eq!((p.why.clone(), p.tier), (Why::Other, Some(Tier::Heavy)));
        assert_eq!(p.text(Agent::Codex), "codex、モデル m、重さ heavy(分からない)");
        let p = Pick {
            model: None,
            sent: None,
            ran: None,
            effort: None,
            tier: None,
            why: Why::First { profile: "pace".into() },
            rooms: Vec::new(),
        };
        let kept = serde_json::to_string(&p).unwrap();
        assert_eq!(kept, r#"{"why":{"by":"first","profile":"pace"}}"#);
        assert_eq!(serde_json::from_str::<Pick>(&kept).unwrap(), p);
    }
}

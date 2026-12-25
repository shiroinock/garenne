//! 答えを待っていること。タスクの記録から組み立てる(別に覚えを持たないので、PR が開き直された・ワークフローを
//! やめた、などで答えが要らなくなれば、一緒に消える)。
//!
//! 種類が違っても、同じ形(聞くこと・背景・選べること)で見せ、`garenne answer` で同じように答える。答えは、続きの
//! 出来事と1行で一緒にタスクの記録に残す。

use crate::flow::FlowStatus;
use crate::task::{PrState, TaskRec};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ask {
    /// `<タスクの ID>/<種類>-<印>`。聞き直すたびに変わる(遅れて届いた答えが、次に聞いたことに当たらないように。
    /// 閉じた PR は、何度聞いても同じことなので変わらない)
    pub id: String,
    pub task: String,
    pub title: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    pub choices: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub key: String,
    pub label: String,
    /// 選ぶときに添える文が要るなら、その名前
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// 答えた記録
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub ask: String,
    pub question: String,
    /// 選んだもの(`Choice` の key と label)
    pub choice: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// 答えたセッション(セッションの外の CLI からなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

fn choice(key: &str, label: &str, text: Option<&str>) -> Choice {
    Choice { key: key.into(), label: label.into(), text: text.map(Into::into) }
}

pub fn pr_id(task: &str, n: u32) -> String {
    format!("{task}/pr-{n}")
}

pub fn flow_id(task: &str, asked: u32) -> String {
    format!("{task}/flow-{asked}")
}

pub fn left_id(task: &str, digest: &str) -> String {
    format!("{task}/left-{}", digest.get(..8).unwrap_or(digest))
}

impl TaskRec {
    /// 答えを待っていること
    pub fn asks(&self) -> Vec<Ask> {
        if self.closed {
            return Vec::new();
        }
        let ask = |id: String, question: String, background: Option<String>, choices: Vec<Choice>| Ask {
            id,
            task: self.id.clone(),
            title: self.title.clone(),
            question,
            background,
            choices,
        };
        let mut out = Vec::new();
        for p in self.prs.iter().filter(|p| p.state == PrState::Closed) {
            out.push(ask(
                pr_id(&self.id, p.n),
                format!("PR {}「{}」が、マージされずに閉じた。どうするか", p.n, p.title),
                p.url.clone(),
                vec![
                    choice("replace", "別の PR で置き換える", Some("置き換え先の PR の題")),
                    choice("cancel", "取りやめる", None),
                ],
            ));
        }
        if let Some(f) = &self.flow
            && let FlowStatus::Asking { reason, .. } = &f.status
        {
            let hint = f.log_hint(&self.id);
            out.push(ask(
                flow_id(&self.id, f.asked),
                format!("ワークフロー {} が、段 {} で止まった。どうするか", f.name, f.at),
                Some(if hint.is_empty() { reason.clone() } else { format!("{reason}\n{hint}") }),
                vec![
                    choice("retry", "この段からやり直す(直したものは、先にコミットしておく)", None),
                    choice("stop", "ワークフローをやめる", None),
                ],
            ));
        }
        if let Some(l) = &self.left
            && !l.keep
            && self.discarded.as_deref() != Some(&l.digest)
            && self.blockers().is_empty()
        {
            out.push(ask(
                left_id(&self.id, &l.digest),
                "片付けると、マージされていない変更が消える。捨ててよいか".into(),
                Some(format!("枠 {}\n- {}", self.worktree, l.items.join("\n- "))),
                vec![
                    choice("discard", "捨てて片付ける", None),
                    choice("keep", "残す(変わるまで聞き直さず、片付けもしない)", None),
                ],
            ));
        }
        out
    }
}

impl Ask {
    /// リードや窓口に送る知らせの文
    pub fn notice(&self) -> String {
        let mut s = format!("タスク {}「{}」:{}", self.task, self.title, self.question);
        if let Some(b) = &self.background {
            s.push('\n');
            s.push_str(b);
        }
        s.push_str("\n答え方:");
        for c in &self.choices {
            let text = c.text.as_ref().map(|t| format!(" <{t}>")).unwrap_or_default();
            s.push_str(&format!("\n- {}: `garenne answer {} {}{text}`", c.label, self.id, c.key));
        }
        s
    }
}

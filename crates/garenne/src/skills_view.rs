//! インストールの画面(「エージェントに入れるもの」)に出すもの。どこに何が入っているかの全体を、サーバーがまとめて渡す。

use crate::skills;
use anyhow::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SkillState {
    /// まだインストールしていない
    Absent,
    /// アプリに、入っているものと違うバージョンがある
    Outdated,
    Latest,
    /// インストールしたはずのものを、渡せない(わけは `trouble`)
    Broken,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct SkillsView {
    pub state: SkillState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trouble: Option<String>,
    /// 入っているバージョン
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// アプリにあるバージョン
    pub bundled: String,
    /// インストールした時刻
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_ms: Option<u64>,
    /// 入っている場所
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// 入っている skill。入っていなければ、インストールすると入るもの
    pub skills: Vec<SkillItem>,
    /// インストールしなくても、いつも入っているもの
    pub always: Vec<Placed>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct SkillItem {
    /// 人が読む名前
    pub title: String,
    /// いつ使うか
    pub about: String,
    /// 渡るロール(人が読む名前。全部なら「全部のロール」)
    pub roles: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct Placed {
    pub title: String,
    pub about: String,
    pub path: String,
}

/// ロールの、人が読む名前
fn role(r: crate::session::Role) -> &'static str {
    use crate::session::Role::*;
    match r {
        Desk => "メインエージェント",
        Lead => "タスクリード",
        Implement => "実装",
        Review => "レビュー",
    }
}

pub fn view(data: &Path, exe: &Path) -> Result<SkillsView> {
    let s = skills::status(data, exe)?;
    let state = match (&s.trouble, &s.installed) {
        (Some(_), _) => SkillState::Broken,
        (None, None) => SkillState::Absent,
        (None, Some(_)) if s.outdated() => SkillState::Outdated,
        (None, Some(_)) => SkillState::Latest,
    };
    let item = |l: &skills::Listed| SkillItem {
        title: if l.title.is_empty() { l.name.clone() } else { l.title.clone() },
        about: l.about.clone(),
        roles: if l.for_all() {
            "全部のロール".into()
        } else {
            l.roles.iter().map(|r| role(*r)).collect::<Vec<_>>().join("・")
        },
    };
    let text = |p: &Path| p.to_string_lossy().into_owned();
    let placed =
        |title: &str, about: &str, p: &Path| Placed { title: title.into(), about: about.into(), path: text(p) };
    let mut always = Vec::new();
    if let Some(m) = crate::session::find_claude_mod(exe) {
        always.push(placed("Claude Code の plugin", "通知を届け、garenne の MCP のツールを渡す", &m));
    }
    always.push(placed("garenne のコマンド", "Codex に渡す hook と MCP のツールも、これが動かす", exe));
    always.push(placed(
        "claude と codex のラッパー",
        "ペインで打った claude と codex を、garenne につなぐ",
        &data.join("wrap/bin"),
    ));
    // ロールごとに並べる。全部のロールのものは、最後
    let mut list: Vec<&skills::Listed> = s.installed.as_ref().unwrap_or(&s.bundled).skills.iter().collect();
    list.sort_by_key(|l| (l.for_all(), l.roles.first().map(|r| *r as u8)));
    Ok(SkillsView {
        state,
        version: s.installed.as_ref().map(|i| i.version.clone()),
        path: s.path.as_deref().map(text),
        installed_ms: s.at_ms,
        skills: list.into_iter().map(item).collect(),
        bundled: s.bundled.version,
        trouble: s.trouble,
        always,
    })
}

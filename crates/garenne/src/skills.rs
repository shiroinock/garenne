//! 場面ごとの手順(skill)を、役に合うものだけセッションに渡す。本文は `mods/garenne-<組>/skills/<名前>/SKILL.md`。
//!
//! Claude Code には、組ごとの plugin として渡す(`--plugin-dir`)。Codex には、立てるときにだけ skill のフォルダを足す口が無い
//! (0.180.0 で確かめた。`skills.config` は、もう見つけたものの入れ切りだけ)ので、SessionStart の hook で、名前・使う場面・
//! ファイルの場所を渡す。人の `~/.codex` には書かない。

use crate::session::Role;
use std::path::{Path, PathBuf};

/// Codex の hook に、立てたときの役を渡す
pub const ROLE_ENV: &str = "GARENNE_SKILL_ROLE";

/// 役が読み込む組
fn sets(role: Role) -> &'static [&'static str] {
    match role {
        Role::Desk => &["desk", "all"],
        Role::Lead => &["lead", "all"],
        Role::Implement | Role::Review => &["all"],
    }
}

/// 役の組のフォルダ。garenne(`exe`)と一緒に入っているもの(配達の mod だけを別のものに替えていても、手順は渡す)
pub fn dirs(exe: &Path, role: Role) -> Vec<PathBuf> {
    let Some(with) = crate::session::bundled_mod(exe) else { return Vec::new() };
    let dirs = sets(role).iter().map(|s| with.with_file_name(format!("garenne-{s}")));
    dirs.filter(|d| d.join(".claude-plugin/plugin.json").is_file()).collect()
}

/// Claude Code に渡す引数
pub fn claude_args(exe: &Path, role: Option<Role>) -> Vec<String> {
    let dirs = role.map(|r| dirs(exe, r)).unwrap_or_default();
    dirs.iter().flat_map(|d| ["--plugin-dir".into(), d.to_string_lossy().into_owned()]).collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub body: String,
    pub path: PathBuf,
}

/// フォルダの中の skill(名前の順)。読めないものは飛ばす
pub fn read(dir: &Path) -> Vec<Skill> {
    let found = std::fs::read_dir(dir.join("skills")).into_iter().flatten().flatten();
    let mut out: Vec<Skill> = found.filter_map(|e| parse(e.path().join("SKILL.md"))).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn parse(path: PathBuf) -> Option<Skill> {
    let text = std::fs::read_to_string(&path).ok()?;
    let (head, body) = text.strip_prefix("---\n")?.split_once("\n---\n")?;
    let get =
        |key: &str| head.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(": ")).map(|v| v.trim().to_string());
    Some(Skill { name: get("name")?, description: get("description")?, body: body.into(), path })
}

/// Codex の文脈に足す一覧。無ければ `None`
pub fn listing(exe: &Path, role: Role) -> Option<String> {
    let all: Vec<Skill> = dirs(exe, role).iter().flat_map(|d| read(d)).collect();
    let lines: Vec<String> =
        all.iter().map(|s| format!("- {}:{}(ファイル:{})", s.name, s.description, s.path.display())).collect();
    (!lines.is_empty()).then(|| {
        format!(
            "garenne のサーバーから:このロールで使う、場面ごとの手順。書かれた場面になったら、ファイルを読んでから、その手順で進める。\n{}",
            lines.join("\n")
        )
    })
}

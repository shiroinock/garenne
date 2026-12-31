//! 場面ごとの手順(skill)を、ロールに合うものだけ、セッションに渡す。
//!
//! 元は `mods/skills/<名前>/SKILL.md` で、渡すロールは、その先頭の `roles` だけで決まる。ビルド([`build`])が、エージェントと
//! ロールごとにまとめる(プリセット。作ったあとは変えない)。人が `garenne skill install` を実行すると、アプリの中のプリセットを
//! `<データの置き場>/presets/<バージョン>` にコピーし、使うバージョンを `skills.json` に書く。記録が無ければ、何も渡さない。
//! コピーするのは、アプリの古いバージョンが片付けられても、動いているセッションが読めるようにするため。
//!
//! エージェントごとの形と渡し方は [`crate::skill_pack`] だけが知っている。ここには、エージェントの名前を書かない。

use crate::discard::{self, Made};
use crate::session::{Agent, Role};
use crate::skill_pack::{self, Set};
use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const RECORD: &str = "skills.json";
const PRESETS: &str = "presets";
/// プリセットの中身の一覧
const LIST: &str = "preset.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// 渡すロール
    pub roles: Vec<Role>,
    pub body: String,
    pub path: PathBuf,
}

/// プリセットの中身の一覧(画面と `garenne skill` に出す)
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct Preset {
    /// 中身から決まる(中身が同じなら、アプリを更新しても同じ)
    pub version: String,
    pub skills: Vec<Listed>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
pub struct Listed {
    pub name: String,
    pub description: String,
    pub roles: Vec<Role>,
}

/// 使うと人が決めたバージョン
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, JsonSchema)]
struct Record {
    v: u32,
    version: String,
    at_ms: u64,
}

pub(crate) fn preset_shape() -> crate::records::Form {
    crate::records::of::<Preset>(0)
}

pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Record>(1)
}

/// `dir` の中の skill(名前の順)。1つでも読めなければ、失敗する
pub fn load(dir: &Path) -> Result<Vec<Skill>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).with_context(|| format!("skill のフォルダが読めない: {}", dir.display()))?
    {
        let e = e?;
        if e.file_type()?.is_dir() {
            out.push(parse(e.path().join("SKILL.md"))?);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn parse(path: PathBuf) -> Result<Skill> {
    let at = path.display().to_string();
    let text = std::fs::read_to_string(&path).with_context(|| format!("skill が読めない: {at}"))?;
    let (head, body) = text
        .strip_prefix("---\n")
        .and_then(|t| t.split_once("\n---\n"))
        .with_context(|| format!("先頭に --- で囲んだ設定が無い: {at}"))?;
    let get = |key: &str| {
        let v = head.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')).map(|v| v.trim().to_string());
        v.filter(|v| !v.is_empty()).with_context(|| format!("{key} が無い: {at}"))
    };
    let name = get("name")?;
    ensure!(
        path.parent().and_then(|d| d.file_name()).is_some_and(|d| d == name.as_str()),
        "name({name})が、フォルダの名前と違う: {at}"
    );
    let list = get("roles")?;
    let list = list.strip_prefix('[').and_then(|l| l.strip_suffix(']'));
    let list = list.with_context(|| format!("roles は [lead] の形で書く: {at}"))?;
    let mut roles = Vec::new();
    for r in list.split(',').map(str::trim).filter(|r| !r.is_empty()) {
        if r == "all" {
            roles.extend(Role::value_variants());
        } else {
            let known = Role::value_variants().iter().find(|k| k.name() == r);
            roles.push(*known.with_context(|| format!("知らないロール {r:?} がある: {at}"))?);
        }
    }
    ensure!(!roles.is_empty(), "roles が空: {at}");
    let mut seen = Vec::new();
    roles.retain(|r| !seen.contains(r) && (seen.push(*r), true).1);
    Ok(Skill { name, description: get("description")?, roles, body: body.into(), path })
}

/// `from` の skill を、エージェントとロールごとにまとめて `to` に作る(`to` は無いこと)
pub fn build(from: &Path, to: &Path) -> Result<Preset> {
    let skills = load(from)?;
    ensure!(!skills.is_empty(), "skill が1つも無い: {}", from.display());
    ensure!(!to.exists(), "もうある: {}", to.display());
    let mut hash = Sha256::new();
    for s in &skills {
        let raw = std::fs::read(&s.path)?;
        for part in [s.name.as_bytes(), &raw] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part);
        }
    }
    for p in skill_pack::ALL {
        hash.update(p.agent().name().as_bytes());
        hash.update(p.form().to_be_bytes());
    }
    let version: String = hash.finalize().iter().take(6).map(|b| format!("{b:02x}")).collect();
    let texts = skills.iter().map(|s| std::fs::read(&s.path)).collect::<std::io::Result<Vec<_>>>()?;
    for role in Role::value_variants() {
        let with = skills.iter().zip(&texts).filter(|(s, _)| s.roles.contains(role));
        let mine: Vec<(&str, &[u8])> = with.map(|(s, t)| (s.name.as_str(), t.as_slice())).collect();
        if mine.is_empty() {
            continue;
        }
        for p in skill_pack::ALL {
            let dir = to.join(place(p.agent(), *role));
            std::fs::create_dir_all(&dir)?;
            p.write(&Set { role: role.name(), version: &version, skills: &mine }, &dir)?;
        }
    }
    let listed = |s: Skill| Listed { name: s.name, description: s.description, roles: s.roles };
    let preset = Preset { version, skills: skills.into_iter().map(listed).collect() };
    std::fs::write(to.join(LIST), serde_json::to_vec_pretty(&preset)?)?;
    Ok(preset)
}

/// プリセットの中の、エージェントとロールごとの場所
fn place(agent: Agent, role: Role) -> PathBuf {
    Path::new(agent.name()).join(role.name())
}

fn list(dir: &Path) -> Result<Preset> {
    let p = dir.join(LIST);
    let raw = std::fs::read(&p).with_context(|| format!("プリセットが読めない: {}", p.display()))?;
    serde_json::from_slice(&raw).with_context(|| format!("プリセットの一覧が壊れている: {}", p.display()))
}

/// アプリに入っているプリセットを `to` に置く。ビルド前のもの(リポジトリで動かしている)なら、その場で作る
fn put(exe: &Path, to: &Path) -> Result<Preset> {
    let mods = crate::session::bundled_mod(exe).context("garenne に入っているはずのファイルが見つからない")?;
    let mods = mods.parent().context("フォルダの場所が変")?;
    let built = mods.with_file_name(PRESETS);
    if !built.join(LIST).is_file() {
        return build(&mods.join("skills"), to);
    }
    copy(&built, to)?;
    list(to)
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let (e, to) = (e.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?.path(), to);
        let to = to.join(e.file_name().context("名前が無い")?);
        if e.is_dir() {
            copy(&e, &to)?;
        } else {
            // 中身だけを書く(Nix store のものは、書けない権限まで付いてくる)
            std::fs::write(&to, std::fs::read(&e)?)?;
        }
    }
    Ok(())
}

fn home(data: &Path, version: &str) -> PathBuf {
    data.join(PRESETS).join(version)
}

fn record(data: &Path) -> Result<Option<Record>> {
    let p = data.join(RECORD);
    let raw = match std::fs::read(&p) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("記録が読めない: {}", p.display())),
    };
    let r: Record = serde_json::from_slice(&raw).with_context(|| format!("記録が壊れている: {}", p.display()))?;
    // フォルダの名前に使うので、決まった形のものだけを受ける
    let plain = !r.version.is_empty() && r.version.bytes().all(|b| b.is_ascii_hexdigit());
    ensure!(r.v == 1 && plain, "記録が、この garenne の読める形でない: {}", p.display());
    Ok(Some(r))
}

/// アプリに入っているものを入れ、これから始めるセッションに渡すようにする
pub fn install(data: &Path, exe: &Path) -> Result<Preset> {
    let presets = data.join(PRESETS);
    garenne_pty::create_private_dir(&presets)?;
    let tmp = Made::new(&presets, ".new")?;
    let fresh = tmp.path().join("preset");
    let p = put(exe, &fresh).context("skill を入れられない")?;
    let to = home(data, &p.version);
    // 書きかけを見せないように、できてから置く。同じバージョンがもうあれば、中身も同じ。欠けていたら、書き足す
    if !same(&to, &fresh) && discard::swap(&fresh, &to).is_err() {
        copy(&fresh, &to)?;
        ensure!(
            same(&to, &fresh),
            "前に入れたものに、余分なファイルがある。フォルダを消してから、もう一度入れる: {}",
            to.display()
        );
    }
    let r = Record { v: 1, version: p.version.clone(), at_ms: crate::store::now_ms() };
    let new = tmp.path().join(RECORD);
    std::fs::write(&new, serde_json::to_vec(&r)?)?;
    discard::swap(&new, &data.join(RECORD))?;
    Ok(p)
}

/// 2つのフォルダの中身が同じか
fn same(a: &Path, b: &Path) -> bool {
    fn files(d: &Path, at: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) -> std::io::Result<()> {
        for e in std::fs::read_dir(d)? {
            let e = e?;
            let rel = at.join(e.file_name());
            if e.file_type()?.is_dir() {
                files(&e.path(), &rel, out)?
            } else {
                out.push((rel, std::fs::read(e.path())?))
            }
        }
        Ok(())
    }
    let read = |d: &Path| {
        let mut v = Vec::new();
        files(d, Path::new(""), &mut v).ok()?;
        v.sort();
        Some(v)
    };
    read(a).is_some_and(|x| read(b) == Some(x))
}

/// これから始めるセッションに、渡さないようにする。入れたものは、動いているセッションが読むので残す
pub fn remove(data: &Path) -> Result<bool> {
    let p = data.join(RECORD);
    let had = p.exists();
    if had {
        discard::file(&p).context("記録を消せない")?;
    }
    Ok(had)
}

/// いまの様子
#[derive(Serialize, Clone, Debug)]
pub struct Status {
    /// 入れてあるもの。入れていなければ `None`
    pub installed: Option<Preset>,
    /// 入れてあるものの場所
    pub path: Option<PathBuf>,
    /// アプリに入っているもの
    pub bundled: Preset,
    /// 入れたはずのものを、渡せないわけ
    pub trouble: Option<String>,
}

impl Status {
    /// 入れてあるものと、アプリに入っているものが違う
    pub fn outdated(&self) -> bool {
        self.installed.as_ref().is_some_and(|i| i.version != self.bundled.version)
    }
}

pub fn status(data: &Path, exe: &Path) -> Result<Status> {
    let tmp = Made::new(&std::env::temp_dir(), "garenne-preset")?;
    let bundled = put(exe, &tmp.path().join("preset"))?;
    let (installed, path, trouble) = match installed(data) {
        Ok(Some((dir, p))) => (Some(p), Some(dir), None),
        Ok(None) => (None, None, None),
        Err(e) => (None, None, Some(format!("{e:#}"))),
    };
    Ok(Status { installed, path, bundled, trouble })
}

/// 記録のバージョンの場所と中身。記録が無ければ `None`。1つでも欠けていれば、失敗する
fn installed(data: &Path) -> Result<Option<(PathBuf, Preset)>> {
    let Some(r) = record(data)? else { return Ok(None) };
    let dir = home(data, &r.version);
    let p = list(&dir).with_context(|| format!("入れたはずの skill(バージョン {})が無い", r.version))?;
    for (pack, role) in skill_pack::ALL.iter().flat_map(|p| Role::value_variants().iter().map(move |r| (p, *r))) {
        let names: Vec<&str> = p.skills.iter().filter(|s| s.roles.contains(&role)).map(|s| s.name.as_str()).collect();
        let at = dir.join(place(pack.agent(), role));
        ensure!(names.is_empty() || pack.whole(&at, &names), "入れたはずの skill が欠けている: {}", at.display());
    }
    Ok(Some((dir, p)))
}

/// セッションを始めるときに渡す引数と、渡せなかったわけ
#[derive(Debug, Default, PartialEq)]
pub struct Handed {
    pub args: Vec<String>,
    pub trouble: Option<String>,
}

/// セッションに渡すもの。渡し方の無いエージェントと、ロールの無いセッションには、何も渡さない。渡せないときは、ほかのバージョンで代えずに、わけを返す(セッションは始められる)
pub fn hand(data: &Path, agent: Agent, role: Option<Role>) -> Handed {
    let Some((pack, role)) = skill_pack::of(agent).zip(role) else { return Handed::default() };
    let found = installed(data).and_then(|i| {
        let Some((dir, p)) = i else { return Ok(None) };
        if !p.skills.iter().any(|s| s.roles.contains(&role)) {
            return Ok(None);
        }
        Ok(Some(dir.join(place(agent, role))))
    });
    match found {
        Ok(None) => Handed::default(),
        Ok(Some(d)) => Handed { args: pack.args(&d), trouble: None },
        Err(e) => Handed {
            args: Vec::new(),
            trouble: Some(format!("skill を渡さずに始めた:{e:#}。人が `garenne skill install` で入れ直せる")),
        },
    }
}

#[cfg(test)]
mod tests {
    /// インストールの側は、エージェントを名前で区別しない(エージェントの仕様が変わっても、直すのは `skill_pack/` だけ)
    #[test]
    fn the_install_side_names_no_agent() {
        let code = include_str!("skills.rs").split("#[cfg(test)]").next().unwrap();
        for (n, l) in code.lines().enumerate().filter(|(_, l)| !l.trim_start().starts_with("//")) {
            let l = l.to_lowercase();
            assert!(
                ["claude", "codex", "plugin"].iter().all(|w| !l.contains(w) || l.contains("bundled_mod")),
                "{}: {l}",
                n + 1
            );
        }
    }
}

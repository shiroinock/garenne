//! 方針:リポジトリとファイルで決まること(テストの進め方・レビューの観点・検査・動かし方・前提)の宣言
//! (設計の文書(非公開)の「7. ワークフローと方針」の「方針:リポジトリとファイルで変わるもの」)。
//!
//! 弱い順に、同梱の規則・自分の既定(`$XDG_CONFIG_HOME/garenne/policy.toml`)・リポジトリの方針
//! (`.garenne/policy.toml`)を重ねる。リポジトリの方針は、作業フォルダでなく既定ブランチの先端から読む(方針を
//! 変える PR は、変わる前の方針で確かめるため)。
//!
//! 重ね方は `spec/policy.als` に合わせる。変えるときは、両方を直す。

use crate::workflow::Tier;
use crate::worktree::{Repo, Tip};
use anyhow::{Context, Result, bail};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::de::{DeserializeOwned, IntoDeserializer};
use serde::{Deserialize, Serialize, Serializer};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use toml::Spanned;
use toml::de::{DeTable, DeValue};

/// リポジトリの中の方針ファイル
pub const REPO_FILE: &str = ".garenne/policy.toml";

/// 最初から持つ、外せない規則。フォルダそのものも並べる(フォルダをリンクに置き換える変更は、その名前だけの変更になり、
/// `/**` に当たらないため)
const BUNDLED: &str = r#"
[[rule]]
paths = [".github", ".github/workflows", ".github/workflows/**"]
approval = "user"
locked = true

[[rule]]
paths = [".garenne", ".garenne/**"]
approval = "user"
locked = true
"#;

/// 規則の書いてある層。後のものほど強い
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    /// 同梱(`spec/policy.als` では、既定の層のいちばん弱い規則にあたる)
    Bundled,
    /// 自分の既定
    Default,
    /// リポジトリの方針
    Repo,
}

/// テストの進め方
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TestMode {
    /// 先に落ちるテストを書く
    Tdd,
    /// 実装のあとに書く
    Later,
    /// 書かなくてよい
    None,
}

/// 人の承認の段を入れるか
#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    User,
    None,
}

/// 規則に書いた `verify`
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verify {
    /// 動かして確かめる手順のファイル
    Steps(String),
    /// 動かして確かめなくてよい。ほかの規則の手順は消さない
    None,
}

/// レビューの重さの段階:既定と、許す範囲。いつも組で扱う
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ReviewTiers {
    #[serde(serialize_with = "ser_tier")]
    pub default: Tier,
    #[serde(serialize_with = "ser_tiers")]
    pub allow: Vec<Tier>,
}

fn ser_tier<S: Serializer>(t: &Tier, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(t.name())
}

fn ser_tiers<S: Serializer>(t: &[Tier], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(t.iter().map(|t| t.name()))
}

#[derive(Clone, Debug)]
pub struct Rule {
    /// どこに書いてあるか
    pub at: RuleRef,
    globs: GlobSet,
    pub test: Option<TestMode>,
    pub review: Vec<String>,
    pub checks: Vec<String>,
    /// 手元で流さずに GitHub で見る検査の名前(マージの関門が、通っているのを見る)
    pub ci: Vec<String>,
    pub verify: Option<Verify>,
    pub context: Vec<String>,
    pub approval: Option<Approval>,
    pub models_review: Option<ReviewTiers>,
    /// リポジトリから外せない(既定の層だけ。`approval` は必ず `user`)
    pub locked: bool,
}

/// 規則を指す:層と、ファイルの中の行
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct RuleRef {
    pub layer: Layer,
    pub line: usize,
    pub paths: Vec<String>,
}

impl std::fmt::Display for RuleRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.layer {
            Layer::Bundled => write!(f, "同梱")?,
            Layer::Default => write!(f, "既定の {} 行目", self.line)?,
            Layer::Repo => write!(f, "リポジトリの {} 行目", self.line)?,
        }
        write!(f, "({})", self.paths.join("、"))
    }
}

// ---- 読み込み ----

/// 間違いを、行と規則の番号を付けて集める
struct Errs<'a> {
    text: &'a str,
    list: Vec<(usize, String)>,
}

impl Errs<'_> {
    fn line(&self, offset: usize) -> usize {
        self.text.as_bytes().iter().take(offset).filter(|b| **b == b'\n').count() + 1
    }
    /// 間違いを足す。文には書いた値がそのまま入ることがあるので、端末の制御文字は見える形にする
    fn add(&mut self, offset: usize, m: impl std::fmt::Display) {
        self.list.push((self.line(offset), crate::visible(&m.to_string().replace('\n', " "))));
    }
    /// 値を `T` として読む。読めなければ、間違いに足して None
    fn read<T: DeserializeOwned>(&mut self, what: &str, v: &Spanned<DeValue<'_>>) -> Option<T> {
        T::deserialize(v.clone().into_deserializer())
            .map_err(|e| self.add(e.span().unwrap_or(v.span()).start, format!("{what}: {}", e.message())))
            .ok()
    }
    /// 文字列の並びを読み、1つずつ `check` で確かめる
    fn strings(
        &mut self,
        what: &str,
        v: &Spanned<DeValue<'_>>,
        check: impl Fn(&str) -> Result<(), String>,
    ) -> Vec<String> {
        let DeValue::Array(list) = v.get_ref() else {
            self.add(v.span().start, format!("{what}: 文字列の並びで書く"));
            return Vec::new();
        };
        let mut all = Vec::new();
        for v in list.iter() {
            let Some(s) = self.read::<String>(what, v) else { continue };
            if let Err(m) = check(&s) {
                self.add(v.span().start, format!("{what}: {m}"));
            }
            all.push(s);
        }
        all
    }
}

/// 画面や知らせに1行で出せる、空でない文字列
fn one_line(s: &str) -> Result<(), String> {
    if s.trim().is_empty() {
        return Err("空の文字列は書けない".into());
    }
    if s.contains(char::is_control) {
        return Err(format!("改行などの制御文字は書けない: {s:?}"));
    }
    Ok(())
}

/// リポジトリの根からの相対パス
fn repo_path(s: &str) -> Result<(), String> {
    one_line(s)?;
    if s.split('/').any(|c| matches!(c, "" | "." | "..")) {
        return Err(format!("リポジトリの根からの相対パスで書く(先頭と末尾の /・//・.・.. は使えない): {s:?}"));
    }
    Ok(())
}

/// `paths` の1つ。書いても何にも当たらない形と、思ったのと違う当たり方をする形を断る
fn pattern(s: &str) -> Result<globset::Glob, String> {
    if s.ends_with('/') {
        return Err(format!("フォルダの中の全部は {:?} と書く: {s:?}", format!("{s}**")));
    }
    repo_path(s)?;
    if s.starts_with('!') {
        return Err(format!("! で除くことはできない: {s:?}"));
    }
    if s.split('/').any(|c| c != "**" && c.contains("**")) {
        return Err(format!("** は、/ で区切った1つ分にだけ書ける(a/**/b のように): {s:?}"));
    }
    // * が / をまたがないようにする(*.md は根のものだけ、**/*.md は全部)
    // {…} は、中の1つが当たらない形({infra/,secrets/} など)でも、黙って通ってしまう。並びで書けば1つずつ確かめられる
    // ? と […] は1バイトずつにしか当たらず、日本語などの名前に黙って当たらない。app/[id]/x.ts のような名前とも紛らわしい
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => drop(chars.next()),
            '?' | '[' | '{' => {
                return Err(format!(
                    "?・[…]・{{…}} は使えない(* で書くか、paths に並べて書く。文字そのものなら \\{c} と書く): {s:?}"
                ));
            }
            _ => {}
        }
    }
    GlobBuilder::new(s).literal_separator(true).build().map_err(|e| format!("パスの形が読めない: {}: {s:?}", e.kind()))
}

/// `models.review = { default = …, allow = […] }` を読む
fn models(errs: &mut Errs<'_>, v: &Spanned<DeValue<'_>>) -> Option<ReviewTiers> {
    let DeValue::Table(t) = v.get_ref() else {
        errs.add(v.span().start, "models: models.review = { default = …, allow = […] } の形で書く");
        return None;
    };
    let mut review = None;
    for (k, v) in t {
        if k.get_ref() == "review" {
            review = Some(v);
        } else {
            errs.add(k.span().start, format!("models に {:?} は書けない(書けるのは review)", k.get_ref()));
        }
    }
    let v = review?;
    let DeValue::Table(t) = v.get_ref() else {
        errs.add(v.span().start, "models.review: { default = …, allow = […] } の形で書く");
        return None;
    };
    let (mut default, mut allow) = (None, None);
    let (mut has_default, mut has_allow) = (false, false);
    for (k, v) in t {
        match k.get_ref().as_ref() {
            "default" => {
                has_default = true;
                default = errs.read::<Tier>("models.review.default", v).map(|t| (t, v.span().start));
            }
            "allow" => {
                has_allow = true;
                allow = errs.read::<Vec<Tier>>("models.review.allow", v);
                if allow.as_ref().is_some_and(Vec::is_empty) {
                    errs.add(v.span().start, "models.review.allow: 許す段階を1つ以上書く");
                    allow = None;
                }
            }
            other => {
                errs.add(k.span().start, format!("models.review に {other:?} は書けない(書けるのは default と allow)"))
            }
        }
    }
    if !(has_default && has_allow) {
        errs.add(v.span().start, "models.review: default と allow は組で書く");
    }
    let ((default, at), allow) = (default?, allow?);
    if !allow.contains(&default) {
        let names: Vec<_> = allow.iter().map(|t| t.name()).collect();
        errs.add(at, format!("models.review: default の {} が、allow({})の中に無い", default.name(), names.join("・")));
        return None;
    }
    Some(ReviewTiers { default, allow })
}

fn rule(errs: &mut Errs<'_>, layer: Layer, start: usize, t: &DeTable<'_>) -> Rule {
    let mut r = Rule {
        at: RuleRef { layer, line: errs.line(start), paths: Vec::new() },
        globs: GlobSet::empty(),
        test: None,
        review: Vec::new(),
        checks: Vec::new(),
        ci: Vec::new(),
        verify: None,
        context: Vec::new(),
        approval: None,
        models_review: None,
        locked: false,
    };
    let mut has_paths = false;
    for (k, v) in t {
        let at = v.span().start;
        match k.get_ref().as_ref() {
            "paths" => {
                has_paths = true;
                let before = errs.list.len();
                r.at.paths = errs.strings("paths", v, |s| pattern(s).map(drop));
                if errs.list.len() > before {
                    continue;
                }
                if r.at.paths.is_empty() {
                    errs.add(at, "paths: パスを1つ以上書く");
                }
                let mut set = GlobSetBuilder::new();
                for g in r.at.paths.iter().filter_map(|p| pattern(p).ok()) {
                    set.add(g);
                }
                match set.build() {
                    Ok(s) => r.globs = s,
                    Err(e) => errs.add(at, format!("paths: {e}")),
                }
            }
            "test" => r.test = errs.read("test", v),
            "review" => r.review = errs.strings("review", v, one_line),
            "checks" => r.checks = errs.strings("checks", v, one_line),
            "ci" => r.ci = errs.strings("ci", v, one_line),
            "context" => r.context = errs.strings("context", v, repo_path),
            "verify" => {
                r.verify = errs.read::<String>("verify", v).map(|s| {
                    if s == "none" {
                        return Verify::None;
                    }
                    if let Err(m) = repo_path(&s) {
                        errs.add(at, format!("verify: {m}"));
                    }
                    Verify::Steps(s)
                });
            }
            "approval" => r.approval = errs.read("approval", v),
            "models" => r.models_review = models(errs, v),
            "locked" => {
                r.locked = errs.read("locked", v).unwrap_or(false);
                if r.locked && layer == Layer::Repo {
                    errs.add(at, "locked: 外せない規則は、自分の既定のファイルにだけ書ける");
                }
            }
            other => errs.add(
                k.span().start,
                format!(
                    "{other:?} は書けない(書けるのは paths・test・review・checks・ci・verify・context・approval・\
                     models.review・locked)"
                ),
            ),
        }
    }
    if !has_paths {
        errs.add(start, "paths が無い");
    }
    if r.locked && r.approval != Some(Approval::User) {
        errs.add(start, "locked = true の規則には、approval = \"user\" を書く");
    }
    r
}

/// 方針ファイルを読んで確かめる。間違いは、見つかったものを全部、行を付けて返す(TOML として読めないときは、そこだけ)
pub fn parse(text: &str, layer: Layer) -> Result<Vec<Rule>> {
    let mut errs = Errs { text, list: Vec::new() };
    let mut rules = Vec::new();
    match DeTable::parse(text) {
        Err(e) => errs.add(e.span().map_or(0, |s| s.start), format!("TOML として読めない: {}", e.message())),
        Ok(top) => {
            for (k, v) in top.get_ref() {
                if k.get_ref() != "rule" {
                    errs.add(k.span().start, format!("最上位に {:?} は書けない(書けるのは [[rule]])", k.get_ref()));
                    continue;
                }
                let DeValue::Array(list) = v.get_ref() else {
                    errs.add(k.span().start, "規則は [[rule]] で書く");
                    continue;
                };
                for (i, r) in list.iter().enumerate() {
                    let start = r.span().start;
                    let before = errs.list.len();
                    match r.get_ref() {
                        DeValue::Table(t) => rules.push(rule(&mut errs, layer, start, t)),
                        _ => errs.add(start, "規則は [[rule]] で書く"),
                    }
                    for (_, m) in &mut errs.list[before..] {
                        *m = format!("規則 {}: {m}", i + 1);
                    }
                }
            }
        }
    }
    if !errs.list.is_empty() {
        // 表の中は書いた順に並んでいないので、行の順に直す
        errs.list.sort_by_key(|(line, _)| *line);
        let lines: Vec<String> = errs.list.iter().map(|(n, m)| format!("{n} 行目: {m}")).collect();
        bail!("{}", lines.join("\n"));
    }
    Ok(rules)
}

// ---- 重ね方 ----

/// 決まった値と、それを決めた規則
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Decided<T> {
    pub value: T,
    pub by: Vec<RuleRef>,
}

/// 動かして確かめる手順。「確かめていない」と人に出すかが変わるので、`none` と書いたものと、どの規則も書いていない
/// ものを分ける
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VerifyEffect {
    Steps {
        steps: Vec<Decided<String>>,
    },
    /// 手順を書いた規則が無く、`none` と書いた規則がある
    None {
        by: Vec<RuleRef>,
    },
    Unset,
}

/// 1つのファイルに効く方針
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Effect {
    pub path: String,
    /// 当たる規則(弱い順)
    pub rules: Vec<RuleRef>,
    pub test: Option<Decided<TestMode>>,
    pub review: Vec<Decided<String>>,
    pub checks: Vec<Decided<String>>,
    pub ci: Vec<Decided<String>>,
    pub verify: VerifyEffect,
    pub context: Vec<Decided<String>>,
    /// `user` のときの `by` は、承認を求めた規則の全部(当たる外せない規則と、勝った規則)
    pub approval: Option<Decided<Approval>>,
    pub models_review: Option<Decided<ReviewTiers>>,
}

/// 重ねた方針。規則は弱い順(同梱 → 既定 → リポジトリ、層の中は書いた順)
#[derive(Clone, Debug)]
pub struct Policy {
    rules: Vec<Rule>,
}

/// その項目を書いた規則のうち、勝つもの(いちばん後ろ)の値
fn winner<T: Clone>(hit: &[&Rule], field: impl Fn(&Rule) -> Option<T>) -> Option<Decided<T>> {
    hit.iter().rev().find_map(|r| Some(Decided { value: field(r)?, by: vec![r.at.clone()] }))
}

/// 当たる規則のものを全部合わせる。同じ値は1つにし、書いた規則を並べる
fn union<'a>(hit: &[&'a Rule], field: impl Fn(&'a Rule) -> &'a [String]) -> Vec<Decided<String>> {
    let mut all: Vec<Decided<String>> = Vec::new();
    for r in hit {
        for v in field(r) {
            match all.iter_mut().find(|d| d.value == *v) {
                Some(d) if d.by.last() == Some(&r.at) => {}
                Some(d) => d.by.push(r.at.clone()),
                None => all.push(Decided { value: v.clone(), by: vec![r.at.clone()] }),
            }
        }
    }
    all
}

impl Policy {
    /// 同梱の規則の上に、既定とリポジトリの規則を重ねる
    pub fn new(default: Vec<Rule>, repo: Vec<Rule>) -> Policy {
        let mut rules = parse(BUNDLED, Layer::Bundled).expect("同梱の方針が壊れている");
        rules.extend(default);
        rules.extend(repo);
        Policy { rules }
    }

    /// 変えたファイル(リポジトリの根からの相対パス)に効く方針。名前を変えたファイルは、前と後の両方を渡す
    pub fn effect(&self, path: impl AsRef<std::ffi::OsStr>) -> Result<Effect> {
        // UTF-8 でない名前もありうるので、バイトのまま照合する(出すときだけ、読める形に直す)
        let bytes = path.as_ref().as_bytes();
        let bytes = bytes.strip_prefix(b"./").unwrap_or(bytes);
        let path = Path::new(std::ffi::OsStr::from_bytes(bytes));
        // ファイルの名前には制御文字もありうるので、形だけを見る
        if bytes.split(|b| *b == b'/').any(|c| matches!(c, b"" | b"." | b"..")) {
            bail!("ファイルは、リポジトリの根からの相対パスで指す: {path:?}");
        }
        let hit: Vec<&Rule> = self.rules.iter().filter(|r| r.globs.is_match(path)).collect();
        Ok(effect(&path.to_string_lossy(), &hit))
    }
}

/// 当たる規則(弱い順)から、項目ごとに効くものを決める
fn effect(path: &str, hit: &[&Rule]) -> Effect {
    let steps = union(hit, |r| match &r.verify {
        Some(Verify::Steps(s)) => std::slice::from_ref(s),
        _ => &[],
    });
    let none: Vec<RuleRef> = hit.iter().filter(|r| r.verify == Some(Verify::None)).map(|r| r.at.clone()).collect();
    let verify = if !steps.is_empty() {
        VerifyEffect::Steps { steps }
    } else if !none.is_empty() {
        VerifyEffect::None { by: none }
    } else {
        VerifyEffect::Unset
    };
    // 外せない規則が当たれば、勝った規則が none でも人の承認を求める
    let mut approval = winner(hit, |r| r.approval);
    let mut asked: Vec<RuleRef> = hit.iter().filter(|r| r.locked).map(|r| r.at.clone()).collect();
    if !asked.is_empty() {
        if let Some(w) = approval.filter(|w| w.value == Approval::User && !asked.contains(&w.by[0])) {
            asked.extend(w.by);
        }
        approval = Some(Decided { value: Approval::User, by: asked });
    }
    Effect {
        path: path.to_string(),
        rules: hit.iter().map(|r| r.at.clone()).collect(),
        test: winner(hit, |r| r.test),
        review: union(hit, |r| &r.review),
        checks: union(hit, |r| &r.checks),
        ci: union(hit, |r| &r.ci),
        verify,
        context: union(hit, |r| &r.context),
        approval,
        models_review: winner(hit, |r| r.models_review.clone()),
    }
}

// ---- 置き場所 ----

/// 自分の既定の方針ファイル(設定の置き場が決まらなければ None)
pub fn user_file() -> Option<PathBuf> {
    Some(crate::config_dir()?.join("policy.toml"))
}

/// ファイルを読んで確かめる。無ければ None
pub fn read_file(p: &Path, layer: Layer) -> Result<Option<Vec<Rule>>> {
    let what = || format!("方針ファイル {} が使えない", p.display());
    let is_link = |p: &Path| p.symlink_metadata().is_ok_and(|m| m.is_symlink());
    // 既定ブランチから読むとき(`load`)はリンクをたどらないので、ここで通したものが、あとで断られないようにする
    if layer == Layer::Repo && (is_link(p) || p.parent().is_some_and(is_link)) {
        return Err(anyhow::anyhow!("リンクは読まない({REPO_FILE} は、ふつうのファイルで置く)")).with_context(what);
    }
    // リンクはあるのに先が無いときは断られる(外せない規則が、黙って消えないように)
    let text = crate::read_setting(p).with_context(what)?;
    text.map(|t| parse(&t, layer)).transpose().with_context(what)
}

/// リポジトリに効く方針を、既定ブランチの先端(返す `Tip`)から読む。`offline` なら origin に聞かず、手元にある origin の
/// 既定ブランチから読む。ファイルが無ければその層は空とし、壊れていれば断る
pub fn load(repo: &Repo, user: Option<&Path>, offline: bool) -> Result<(Tip, Policy)> {
    let default = user.map(|p| read_file(p, Layer::Default)).transpose()?.flatten().unwrap_or_default();
    let tip = repo.default_tip(offline)?;
    let what = || format!("{} の {REPO_FILE}({})が使えない", tip.branch, tip.commit);
    let rules = match repo.file_at(&tip.commit, REPO_FILE).with_context(what)? {
        Some(b) => {
            let text = String::from_utf8(b).context("UTF-8 でない").with_context(what)?;
            parse(&text, Layer::Repo).with_context(what)?
        }
        None => Vec::new(),
    };
    Ok((tip, Policy::new(default, rules)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn errs(text: &str, layer: Layer) -> String {
        parse(text, layer).map(|_| "通った".to_string()).unwrap_or_else(|e| e.to_string())
    }

    fn policy(default: &str, repo: &str) -> Policy {
        Policy::new(parse(default, Layer::Default).unwrap(), parse(repo, Layer::Repo).unwrap())
    }

    fn values<T: Clone>(all: &[Decided<T>]) -> Vec<T> {
        all.iter().map(|d| d.value.clone()).collect()
    }

    fn lines(by: &[RuleRef]) -> Vec<(Layer, usize)> {
        by.iter().map(|r| (r.layer, r.line)).collect()
    }

    #[test]
    fn mistakes_are_refused_with_their_place() {
        let rule = |rest: &str| format!("[[rule]]\npaths = [\"a\"]\n{rest}\n");
        let paths = |p: &str| format!("\n[[rule]]\npaths = [{p}]\n");
        for (text, want) in [
            ("[[rule]]\npaths = [\n".to_string(), "行目: TOML として読めない"),
            ("a = 1".into(), "1 行目: 最上位に \"a\" は書けない"),
            ("\nrule = 1".into(), "2 行目: 規則は [[rule]] で書く"),
            ("rule = [1]".into(), "1 行目: 規則 1: 規則は [[rule]] で書く"),
            ("[[rule]]\ntest = \"tdd\"".into(), "1 行目: 規則 1: paths が無い"),
            (paths(""), "3 行目: 規則 1: paths: パスを1つ以上書く"),
            (paths("\"\""), "空の文字列"),
            (paths("1"), "3 行目: 規則 1: paths: "),
            (paths("\"/a\""), "相対パス"),
            (paths("\"./a\""), "相対パス"),
            (paths("\"a/../b\""), "相対パス"),
            (paths("\"docs/\""), "\"docs/**\" と書く"),
            (paths("\"!a\""), "除くことはできない"),
            (paths("\"a**\""), "1つ分にだけ"),
            (paths("\"a}\""), "形が読めない"),
            (paths("\"{infra/,secrets/}\""), "{…} は使えない"),
            (paths("\"a{,.md}\""), "{…} は使えない"),
            (paths("\"第?章.md\""), "?・[…]・{…} は使えない"),
            (paths("\"app/[id]/a\""), "\\[ と書く"),
            (rule("test = \"tdb\""), "3 行目: 規則 1: test: "),
            (paths("\"/a\",\n3,\n\"!b\""), "5 行目: 規則 1: paths: ! で"),
            (rule("typo = 1"), "3 行目: 規則 1: \"typo\" は書けない"),
            (rule("review = \"a\""), "3 行目: 規則 1: review: "),
            (rule("review = [\n\"a\",\n\" \"]"), "5 行目: 規則 1: review: 空の文字列"),
            (rule("checks = [\"a\\nb\"]"), "制御文字"),
            (rule("verify = \"/a.md\""), "3 行目: 規則 1: verify: "),
            (rule("verify = \"\""), "空の文字列"),
            (rule("context = [\"../a.md\"]"), "3 行目: 規則 1: context: "),
            (rule("approval = true"), "3 行目: 規則 1: approval: "),
            (rule("models = 1"), "models: "),
            (rule("models.implement = \"light\""), "models に \"implement\" は書けない"),
            (rule("models.review = \"light\""), "3 行目: 規則 1: models.review: "),
            (rule("models.review = {}"), "組で書く"),
            (rule("models.review = { default = \"light\" }"), "組で書く"),
            (rule("models.review = { allow = [\"light\"] }"), "組で書く"),
            (rule("models.review = { default = \"light\", allow = [] }"), "1つ以上"),
            (rule("models.review = { default = \"opus\", allow = [\"light\"] }"), "models.review.default: "),
            (rule("models.review = { default = \"light\", allow = [\"light\"], x = 1 }"), "\"x\" は書けない"),
            (
                rule("models.review = { default = \"light\", allow = [\"standard\", \"heavy\"] }"),
                "3 行目: 規則 1: models.review: default の light が、allow(standard・heavy)の中に無い",
            ),
            (rule("approval = \"user\"\nlocked = true"), "4 行目: 規則 1: locked: 外せない規則は"),
        ] {
            let got = errs(&text, Layer::Repo);
            assert!(got.contains(want), "{want:?} が無い: {got}\n{text}");
        }
        for text in [rule("locked = true"), rule("locked = true\napproval = \"none\"")] {
            assert!(errs(&text, Layer::Default).contains("approval = \"user\" を書く"));
        }
        assert_eq!(errs(&rule("locked = true\napproval = \"user\""), Layer::Default), "通った");
        assert_eq!(errs("", Layer::Repo), "通った");
    }

    #[test]
    fn all_mistakes_are_told_in_the_order_of_lines() {
        let got = errs(
            "x = 1\n[[rule]]\ntest = \"a\"\npaths = [\"/a\"]\n[[rule]]\npaths = [\"b\"]\nverify = 1\napproval = 2\n",
            Layer::Repo,
        );
        let heads: Vec<_> = got.lines().map(|l| l.split(": ").take(2).collect::<Vec<_>>().join(": ")).collect();
        assert_eq!(heads[1..], ["3 行目: 規則 1", "4 行目: 規則 1", "7 行目: 規則 2", "8 行目: 規則 2"], "{got}");
        assert!(heads[0].starts_with("1 行目: 最上位"), "{got}");
    }

    /// 間違いの文に書いた値が入っても、端末の制御文字や向きを変える文字は、そのまま出さない
    #[test]
    fn mistakes_do_not_carry_terminal_controls() {
        let rule = "[[rule]]\npaths = [\"a\"]\n";
        for text in [
            format!("{rule}test = \"\\u001b[2J\\r\\u202e\"\n"),
            format!("{rule}approval = \"\\u001b[2J\\r\\u202e\"\n"),
            format!("{rule}models.review = {{ default = \"\\u001b\\r\\u202e\", allow = [\"light\"] }}\n"),
        ] {
            let got = errs(&text, Layer::Repo);
            assert!(!got.contains(['\u{1b}', '\r', '\u{202e}']), "{got:?}");
            assert!(got.contains("\\u{1b}") && got.contains("\\u{202e}"), "{got:?}");
        }
    }

    #[test]
    fn paths_match_like_the_written_form() {
        for (pat, path, want) in [
            ("*.md", "README.md", true),
            ("*.md", "docs/a.md", false),
            ("**/*.md", "a.md", true),
            ("docs/**", "docs/a/b.md", true),
            ("docs/**", "docs", false),
            ("a/**/*.rs", "a/x.rs", true),
            ("a/**/*.rs", "a/b/c/x.rs", true),
            ("**", ".github/x", true),
            (r"\\{a,b\\}/*", "{a,b}/x", true),
            (r"app/\\[id\\]/*", "app/[id]/a", true),
            ("第*章.日本", "第一章.日本", true),
            ("日本/**", "日本/語.md", true),
            ("a", "./a", true),
        ] {
            let p = policy("", &format!("[[rule]]\npaths = [\"{pat}\"]\ntest = \"tdd\"\n"));
            assert_eq!(p.effect(path).unwrap().test.is_some(), want, "{pat} {path}");
        }
        let p = policy("", "[[rule]]\npaths = [\"a/**\"]\ntest = \"tdd\"\n");
        assert!(p.effect(std::ffi::OsStr::from_bytes(b"a/\xff")).unwrap().test.is_some());
        for path in ["", "/a", "a/../b", "a//b", "a/"] {
            assert!(policy("", "").effect(path).is_err(), "{path}");
        }
    }

    const DEFAULT: &str = r#"
[[rule]]
paths = ["**"]
test = "later"
review = ["読みやすさ", "エラーの扱い"]
checks = ["make test"]
verify = "docs/verify.md"
context = ["docs/PRODUCT.md"]
approval = "user"
models.review = { default = "heavy", allow = ["heavy"] }
"#;

    #[test]
    fn test_comes_from_the_winner_that_wrote_it() {
        // 後の規則が勝つ。test を書いていない規則は、強くても test を消さない
        let p = policy(
            DEFAULT,
            "[[rule]]\npaths = [\"a/**\"]\ntest = \"none\"\n[[rule]]\npaths = [\"**/*.rs\"]\ntest = \"tdd\"\n\
             [[rule]]\npaths = [\"**\"]\nreview = [\"x\"]\n",
        );
        let test = |f: &str| p.effect(f).unwrap().test.map(|d| (d.value, lines(&d.by))).unwrap();
        assert_eq!(test("a/x.rs"), (TestMode::Tdd, vec![(Layer::Repo, 4)]));
        assert_eq!(test("a/x.md"), (TestMode::None, vec![(Layer::Repo, 1)]));
        assert_eq!(test("b.md"), (TestMode::Later, vec![(Layer::Default, 2)]));
    }

    #[test]
    fn review_checks_and_context_are_all_added_up() {
        let p = policy(
            DEFAULT,
            "[[rule]]\npaths = [\"a\"]\nreview = [\"互換\", \"エラーの扱い\", \"互換\"]\nchecks = [\"make lint\"]\n\
             context = [\"docs/SECURITY.md\"]\n",
        );
        let e = p.effect("a").unwrap();
        assert_eq!(values(&e.review), ["読みやすさ", "エラーの扱い", "互換"]);
        assert_eq!(lines(&e.review[1].by), [(Layer::Default, 2), (Layer::Repo, 1)]);
        assert_eq!(lines(&e.review[2].by), [(Layer::Repo, 1)]);
        assert_eq!(values(&e.checks), ["make test", "make lint"]);
        assert_eq!(values(&e.context), ["docs/PRODUCT.md", "docs/SECURITY.md"]);
    }

    #[test]
    fn verify_none_adds_nothing_and_drops_nothing() {
        let none = "[[rule]]\npaths = [\"a\"]\nverify = \"none\"\n";
        let more = "[[rule]]\npaths = [\"a\"]\nverify = \"docs/a.md\"\n";
        let verify = |d: &str, r: &str| policy(d, r).effect("a").unwrap().verify;
        let VerifyEffect::Steps { steps } = verify(DEFAULT, &format!("{more}{none}")) else { panic!() };
        assert_eq!(values(&steps), ["docs/verify.md", "docs/a.md"]);
        let VerifyEffect::None { by } = verify("", none) else { panic!() };
        assert_eq!(lines(&by), [(Layer::Repo, 1)]);
        assert_eq!(verify("", ""), VerifyEffect::Unset);
    }

    #[test]
    fn locked_approval_cannot_be_removed() {
        let locked = "[[rule]]\npaths = [\"b\"]\napproval = \"user\"\nlocked = true\n";
        let p = policy(&format!("{DEFAULT}{locked}"), "[[rule]]\npaths = [\"**\"]\napproval = \"none\"\n");
        let approval = |p: &Policy, f: &str| p.effect(f).unwrap().approval.map(|d| (d.value, lines(&d.by)));
        // フォルダそのもの(リンクに置き換える変更)にも当たる
        for f in [".github/workflows/ci.yml", ".github/workflows", ".github", ".garenne/policy.toml", ".garenne", "b"] {
            assert_eq!(approval(&p, f).unwrap().0, Approval::User, "{f}");
        }
        // 外せない規則が当たらなければ、勝った規則の値
        assert_eq!(approval(&p, "a"), Some((Approval::None, vec![(Layer::Repo, 1)])));
        assert_eq!(approval(&policy("", ""), "a"), None);
        // 承認を求めた規則を全部並べる。勝った規則が外せない規則そのものなら、1度だけ
        let p = policy(DEFAULT, "[[rule]]\npaths = [\".garenne/**\"]\napproval = \"user\"\n");
        let by = approval(&p, ".garenne/x").unwrap().1;
        assert_eq!(by.iter().map(|b| b.0).collect::<Vec<_>>(), [Layer::Bundled, Layer::Repo]);
        assert_eq!(approval(&policy(locked, ""), "b").unwrap().1, [(Layer::Default, 1)]);
    }

    #[test]
    fn review_tiers_are_taken_as_a_pair() {
        let p = policy(
            DEFAULT,
            "[[rule]]\npaths = [\"a\"]\nmodels.review = { default = \"light\", allow = [\"light\", \"standard\"] }\n\
             [[rule]]\npaths = [\"a\"]\ntest = \"tdd\"\n",
        );
        let got = p.effect("a").unwrap().models_review.unwrap();
        assert_eq!(got.value, ReviewTiers { default: Tier::Light, allow: vec![Tier::Light, Tier::Standard] });
        assert_eq!(lines(&got.by), [(Layer::Repo, 1)]);
        assert_eq!(p.effect("b").unwrap().models_review.unwrap().value.allow, [Tier::Heavy]);
    }

    /// 規則3つまでの組み合わせを全部作り、`spec/policy.als` の不変条件が実装でも成り立つことを確かめる。
    /// 勝つ規則は、モデルの `beats` と `winner` をそのまま写して求め、実装(並びの後ろから探す)と比べる
    #[test]
    fn overlay_keeps_the_invariants_of_the_model() {
        // (層, test, approval, verify, models.review の既定, locked)。どれも同じファイルに当たる
        let mut kinds: Vec<Rule> = Vec::new();
        let tiers = |default, allow: &[Tier]| Some(ReviewTiers { default, allow: allow.to_vec() });
        for layer in [Layer::Default, Layer::Repo] {
            for test in [None, Some(TestMode::Tdd), Some(TestMode::None)] {
                for (approval, locked) in [
                    (None, false),
                    (Some(Approval::User), false),
                    (Some(Approval::None), false),
                    (Some(Approval::User), true),
                ] {
                    if locked && layer == Layer::Repo {
                        continue;
                    }
                    for verify in [None, Some(Verify::None), Some(Verify::Steps(String::new()))] {
                        kinds.push(Rule {
                            at: RuleRef { layer, line: 0, paths: Vec::new() },
                            globs: GlobSet::empty(),
                            test,
                            review: Vec::new(),
                            checks: Vec::new(),
                            ci: Vec::new(),
                            verify,
                            context: Vec::new(),
                            approval,
                            // test と同じ規則に書くか書かないかで、勝つ規則が項目ごとに変わるようにする
                            models_review: match test {
                                None => tiers(Tier::Light, &[Tier::Light]),
                                Some(TestMode::Tdd) => tiers(Tier::Heavy, &[Tier::Standard, Tier::Heavy]),
                                _ => None,
                            },
                            locked,
                        });
                    }
                }
            }
        }
        let beats = |a: &Rule, b: &Rule| {
            (a.at.layer == Layer::Repo && b.at.layer == Layer::Default)
                || (a.at.layer == b.at.layer && a.at.line > b.at.line)
        };
        let n = kinds.len();
        for i in 0..n * n * n {
            let mut rules: Vec<Rule> = [i / n / n, i / n % n, i % n].map(|k| kinds[k].clone()).into();
            for (pos, r) in rules.iter_mut().enumerate() {
                r.at.line = pos + 1;
                // 合わせる項目は、規則ごとに違う値にする
                let own = |name: &str| vec![format!("{name}{pos}")];
                (r.review, r.checks, r.context) = (own("review"), own("checks"), own("context"));
                r.ci = own("ci");
                if let Some(Verify::Steps(s)) = &mut r.verify {
                    *s = format!("verify{pos}");
                }
            }
            // Policy の並び:既定の層が先、層の中は書いた順
            rules.sort_by_key(|r| r.at.layer);
            let e = effect("f", &rules.iter().collect::<Vec<_>>());
            let winner = |wrote: &dyn Fn(&Rule) -> bool| {
                let all: Vec<&Rule> = rules.iter().filter(|r| wrote(r)).collect();
                let top: Vec<&Rule> = all.iter().filter(|r| !all.iter().any(|o| beats(o, r))).copied().collect();
                // winnerIsUnique
                assert!(top.len() <= 1);
                top.first().copied()
            };
            let at = |r: &Rule| vec![r.at.clone()];

            // winnerIsRepoThenLatest・testIsInheritedPerField
            let w = winner(&|r| r.test.is_some());
            assert_eq!(e.test, w.map(|r| Decided { value: r.test.unwrap(), by: at(r) }));
            // modelsAlwaysResolve・reviewDefaultIsAllowed
            let w = winner(&|r| r.models_review.is_some());
            assert_eq!(e.models_review, w.map(|r| Decided { value: r.models_review.clone().unwrap(), by: at(r) }));
            assert!(e.models_review.iter().all(|d| d.value.allow.contains(&d.value.default)));
            // lockedApprovalCannotBeRemoved(needsUser)
            let user = rules.iter().any(|r| r.locked)
                || winner(&|r| r.approval.is_some()).is_some_and(|r| r.approval == Some(Approval::User));
            assert_eq!(e.approval.as_ref().is_some_and(|d| d.value == Approval::User), user);
            // checksAreNeverDropped・contextIsNeverDropped・verifyStepsAreNeverDropped
            let mut steps = match &e.verify {
                VerifyEffect::Steps { steps } => values(steps),
                _ => Vec::new(),
            };
            for r in &rules {
                assert!(values(&e.checks).contains(&r.checks[0]));
                assert!(values(&e.ci).contains(&r.ci[0]));
                assert!(values(&e.review).contains(&r.review[0]));
                assert!(values(&e.context).contains(&r.context[0]));
                if let Some(Verify::Steps(s)) = &r.verify {
                    let i = steps.iter().position(|x| x == s).expect("手順が落ちた");
                    steps.remove(i);
                }
            }
            assert!(steps.is_empty(), "書いていない手順が入った: {steps:?}");
            // verifyStateIsExact
            let wrote = |v: &Verify| rules.iter().any(|r| r.verify.as_ref() == Some(v));
            let any = rules.iter().any(|r| r.verify.is_some());
            assert_eq!(e.verify == VerifyEffect::Unset, !any);
            if matches!(e.verify, VerifyEffect::None { .. }) {
                assert!(wrote(&Verify::None) && !rules.iter().any(|r| matches!(r.verify, Some(Verify::Steps(_)))));
            }
        }
    }

    /// このリポジトリ自身の方針ファイルが読める
    #[test]
    fn our_own_policy_is_valid() {
        parse(include_str!("../../../.garenne/policy.toml"), Layer::Repo).unwrap();
    }
}

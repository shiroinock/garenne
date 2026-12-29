//! 任せる範囲:操作の種類ごとに、聞かずに進める・進めて知らせる・必ず聞く、のどれにするかの表。
//!
//! 初めの表([`Kind`] の並び)と違えたいところだけを、人が `$XDG_CONFIG_HOME/garenne/scope.toml` に書く。書いただけでは
//! 効かず、人が違いを見て「この表にする」と決めたときに、その中身を `<データの置き場>/scope.jsonl` に記録して効く(エージェントが
//! ファイルを書き換えても、任せる範囲が広がらないように)。ここは表と記録だけで、外には触らない。

use crate::store::{append_json, read_repaired};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const LINE_VERSION: u32 = 1;

/// どこまで任せるか(慎重なほど大きい)
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// 聞かずに進める
    Go,
    /// 進めて、あとで知らせる
    Tell,
    /// 必ず人に聞く
    Ask,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Go, Level::Tell, Level::Ask];

    pub fn label(self) -> &'static str {
        match self {
            Level::Go => "聞かずに進める",
            Level::Tell => "進めて、あとで知らせる",
            Level::Ask => "必ず人に聞く",
        }
    }
}

/// 操作の種類
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
#[clap(rename_all = "snake_case")]
pub enum Kind {
    Craft,
    Redo,
    Findings,
    OwnPr,
    OwnCi,
    Nits,
    Candidate,
    StartTodo,
    Merge,
    DoneByPr,
    MergeOther,
    Tickets,
    Request,
    SkipCheck,
    Delete,
    Publish,
    Money,
    Weaken,
    Post,
    PrMeta,
    StopOthers,
    Machine,
    Swap,
    HumanOnly,
}

/// 種類ごとの決まり
pub struct Rule {
    pub kind: Kind,
    /// 初めの表
    pub level: Level,
    pub what: &'static str,
    /// 本体が、人の言葉が無ければ断るもの(ほかは、役が守る)
    pub kept: bool,
    /// この版では変えられない(本体が、いつも人に聞く)
    pub fixed: bool,
    /// 「必ず人に聞く」から外すときに、断りを出す
    pub heavy: bool,
}

const fn rule(kind: Kind, level: Level, what: &'static str) -> Rule {
    Rule { kind, level, what, kept: false, fixed: false, heavy: false }
}
const fn kept(r: Rule) -> Rule {
    Rule { kept: true, ..r }
}
const fn fixed(r: Rule) -> Rule {
    Rule { kept: true, fixed: true, ..r }
}
const fn heavy(r: Rule) -> Rule {
    Rule { heavy: true, ..r }
}

use Level::{Ask, Go, Tell};

/// 初めの表。いまの決まりを写したもので、広げていない。見せる順
pub const RULES: [Rule; 24] = [
    rule(Kind::Craft, Go, "頼まれたことの中での、作り方・ファイルの分け方・試し方を決める"),
    rule(Kind::Redo, Go, "直して、検査や実機チェックをやり直す(決めた回数まで)"),
    rule(Kind::Findings, Go, "レビューの指摘を、直すか見送るか決める(見送ったわけは残す)"),
    rule(Kind::OwnPr, Go, "ユーザーのリポジトリで、作業用のブランチに push し、PR を出し、題と本文を直す"),
    rule(Kind::OwnCi, Go, "ユーザーのリポジトリの PR で、CI を流し直す・下書きを外す"),
    rule(Kind::Nits, Go, "見送った小さい指摘を、「あとで直す」の issue に書く"),
    rule(Kind::Candidate, Go, "思いついた仕事を、候補として書く"),
    kept(rule(Kind::StartTodo, Go, "TODO にあるもの(人が着手してよいと言ったもの)を、Mac に余裕があれば始める(窓口)")),
    rule(
        Kind::Merge,
        Tell,
        "ユーザーのリポジトリの PR をマージする(窓口だけ。CI が全部通り、重い指摘が 0 件で、残りの小さい指摘を issue に書いたとき)",
    ),
    kept(rule(Kind::DoneByPr, Tell, "もう片付いていた仕事を、マージ済みの PR を根拠に済みにする")),
    rule(
        Kind::MergeOther,
        Ask,
        "上に当てはまらないマージ(CI が通らない・付いていない、指摘が残っている、CI の設定か docs/SECURITY.md を変える、依存の大きい版上げ)",
    ),
    fixed(rule(Kind::Tickets, Ask, "新しい仕事に着手する・やめる・担当を変える")),
    rule(Kind::Request, Ask, "頼まれたことを減らす・あとの PR に回す・目的や見た目を変える"),
    fixed(rule(Kind::SkipCheck, Ask, "確かめずに進める、決めた回数まで落ちたものを続ける")),
    heavy(fixed(rule(Kind::Delete, Ask, "まだマージしていない変更や、自分が作っていないファイル・データを消す"))),
    heavy(rule(Kind::Publish, Ask, "公開・デプロイ(非公開のものを公開にするのも)")),
    heavy(rule(Kind::Money, Ask, "お金がかかること")),
    heavy(rule(Kind::Weaken, Ask, "守りを弱めること(権限・ブランチの決まり・鍵やパスワードの扱い・検査を外す)")),
    rule(Kind::Post, Ask, "外への投稿と、ほかの人のリポジトリへの push・PR(「あとで直す」の issue を除く)"),
    rule(Kind::PrMeta, Ask, "PR のラベル・向き先・レビュアーを変える"),
    rule(Kind::StopOthers, Ask, "自分が立てていないプログラムを止める"),
    rule(Kind::Machine, Ask, "Mac の設定を変える"),
    rule(Kind::Swap, Ask, "いま使っている garenne を、新しい版に入れ替える"),
    fixed(rule(Kind::HumanOnly, Ask, "routine をオンにする・今すぐ流す、この表を変える(人の操作でだけできる)")),
];

/// どの表でもしないこと
pub const NEVER: &str = "main への直接 push、強制 push";

impl Kind {
    pub fn rule(self) -> &'static Rule {
        // 並びに無い種類は、試験で見つける
        RULES.iter().find(|r| r.kind == self).unwrap_or(&RULES[RULES.len() - 1])
    }

    /// 設定に書く名前
    pub fn name(self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
    }
}

type Levels = BTreeMap<Kind, Level>;

/// 初めの表と違えるところ
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Table {
    /// どのリポジトリでも
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub all: Levels,
    /// リポジトリごと(`owner/repo`。小文字にそろえる)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub repo: BTreeMap<String, Levels>,
}

impl Table {
    pub fn parse(text: &str) -> Result<Table> {
        let t: Table = toml::from_str(text)?;
        let mut out = Table { all: t.all, repo: BTreeMap::new() };
        for (name, levels) in t.repo {
            if name.split('/').count() != 2 || name.split('/').any(str::is_empty) {
                bail!("リポジトリは owner/repo で書く: {name:?}");
            }
            if out.repo.insert(name.to_lowercase(), levels).is_some() {
                bail!("{name} が2回ある");
            }
        }
        for (k, l) in out.repo.values().chain([&out.all]).flatten() {
            if k.rule().fixed && *l != Level::Ask {
                bail!("{} は変えられない(いつも人に聞く):{}", k.name(), k.rule().what);
            }
        }
        // 初めの表と同じものは、書いていないのと同じ
        out.all.retain(|k, l| *l != k.rule().level);
        Ok(out)
    }

    /// `kind` をどこまで任せるか。`repo` は `owner/repo`(分からなければ無し)
    pub fn level(&self, kind: Kind, repo: Option<&str>) -> Level {
        let own = repo.and_then(|r| self.repo.get(&r.to_lowercase())).and_then(|l| l.get(&kind));
        *own.or_else(|| self.all.get(&kind)).unwrap_or(&kind.rule().level)
    }

    /// `next` にしたときに変わるところ
    pub fn changes(&self, next: &Table) -> Vec<Change> {
        let mut out = Vec::new();
        let names = self.repo.keys().chain(next.repo.keys()).collect::<std::collections::BTreeSet<_>>();
        for repo in std::iter::once(None).chain(names.into_iter().map(|r| Some(r.as_str()))) {
            for r in &RULES {
                let (from, to) = (self.level(r.kind, repo), next.level(r.kind, repo));
                // どのリポジトリでも変わるものは、リポジトリごとには繰り返さない
                let same = repo.is_some() && (from, to) == (self.level(r.kind, None), next.level(r.kind, None));
                if from != to && !same {
                    let warn = r.heavy && from == Level::Ask;
                    out.push(Change { kind: r.kind, repo: repo.map(Into::into), from, to, warn });
                }
            }
        }
        out
    }

    /// 役に渡す文(どこまで任せるかごとに並べる)
    pub fn text(&self) -> String {
        let mut s = String::from("任せる範囲(人が決めた表。変えられるのは人だけ):\n");
        for l in Level::ALL {
            s.push_str(&format!("\n{}:\n", l.label()));
            for r in RULES.iter().filter(|r| self.level(r.kind, None) == l) {
                s.push_str(&format!("- {}({})\n", r.what, r.kind.name()));
            }
        }
        for (name, levels) in &self.repo {
            s.push_str(&format!("\n{name} だけの決まり:\n"));
            for (k, l) in levels {
                s.push_str(&format!("- {}({}):{}\n", k.rule().what, k.name(), l.label()));
            }
        }
        s.push_str(&format!("\nどの場合も、しない:{NEVER}\n"));
        s
    }

    /// 中身の印(人が見たものと、決めるものが同じかを確かめる)
    pub fn mark(&self) -> String {
        use sha2::Digest;
        let text = serde_json::to_string(self).unwrap_or_default();
        sha2::Sha256::digest(text.as_bytes()).iter().take(4).map(|b| format!("{b:02x}")).collect()
    }
}

/// 表を替えたときに変わるところ
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: Kind,
    /// そのリポジトリだけのもの(無ければ、どのリポジトリでも)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub from: Level,
    pub to: Level,
    /// 断りを出す(取り返しのつかないことを、聞かずに進めるようにする)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warn: bool,
}

impl Change {
    pub fn line(&self) -> String {
        let at = self.repo.as_ref().map(|r| format!("{r}:")).unwrap_or_default();
        let warn =
            if self.warn { "【注意:取り返しのつかないことが、聞かれずに進む】" } else { "" };
        format!("{at}{}\n    {} → {}{warn}", self.kind.rule().what, self.from.label(), self.to.label())
    }
}

/// 設定に書いてあって、まだ人が決めていない表
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub changes: Vec<Change>,
    pub mark: String,
}

/// 表への頼み
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum ScopeAct {
    Show,
    /// 設定に書いてある表にする(人だけ)。`mark` は、人が見た中身の印
    Accept {
        mark: String,
    },
}

/// いまの表と、設定に書いてある表
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ScopeView {
    pub table: Table,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// 設定が読めないわけ(いまの表のまま動く)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    /// 人が、この表にすると決めた
    Accepted { table: Table },
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 人が決めた表の記録
pub struct Scope {
    path: PathBuf,
    table: Table,
}

impl Scope {
    /// 読めない行があれば、それより前に決めた表に戻さず、初めの表にする(任せる範囲を、分からないまま広げない)
    pub fn load(data_dir: &Path) -> Result<Self> {
        let mut s = Scope { path: data_dir.join("scope.jsonl"), table: Table::default() };
        let Some(buf) = read_repaired(&s.path)? else { return Ok(s) };
        for (i, raw) in buf.split(|&c| c == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
            s.table = match serde_json::from_slice::<Line>(raw) {
                Ok(Line { v: LINE_VERSION, ev: Event::Accepted { table }, .. }) => table,
                _ => {
                    eprintln!("garenne: {} の {} 行目が読めないので、初めの表にする", s.path.display(), i + 1);
                    Table::default()
                }
            };
        }
        Ok(s)
    }

    pub fn table(&self) -> &Table {
        &self.table
    }

    /// 設定に書いてある表 `wanted` と比べた様子
    pub fn view(&self, wanted: Result<Table>) -> ScopeView {
        let (pending, error) = match wanted {
            Ok(t) if t == self.table => (None, None),
            Ok(t) => (Some(Pending { changes: self.table.changes(&t), mark: t.mark() }), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        ScopeView { table: self.table.clone(), pending, error }
    }

    /// 人が、`wanted` にすると決めた。変わったところを返す
    pub fn accept(&mut self, wanted: Table, mark: &str) -> Result<Vec<Change>> {
        if wanted == self.table {
            bail!("設定に書いてある表は、いまの表と同じ");
        }
        if wanted.mark() != mark {
            bail!("設定の中身が、見せたものから変わった。`garenne scope` で違いを見直してから決める");
        }
        let changes = self.table.changes(&wanted);
        let line =
            Line { v: LINE_VERSION, at_ms: crate::store::now_ms(), ev: Event::Accepted { table: wanted.clone() } };
        append_json(&self.path, &line)?;
        self.table = wanted;
        Ok(changes)
    }
}

/// 設定に書いてある表。ファイルが無ければ、初めの表
pub fn wanted() -> Result<Table> {
    let Some(p) = crate::config_dir().map(|d| d.join("scope.toml")) else { return Ok(Table::default()) };
    let what = || format!("任せる範囲の設定 {} が使えない", p.display());
    let text = crate::read_setting(&p).with_context(what)?;
    text.map_or(Ok(Table::default()), |t| Table::parse(&t)).with_context(what)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    #[test]
    fn the_first_table_covers_every_kind_once_and_asks_for_what_cannot_be_undone() {
        for k in Kind::value_variants() {
            assert_eq!(RULES.iter().filter(|r| r.kind == *k).count(), 1, "{k:?}");
            assert_eq!(k.to_possible_value().unwrap().get_name(), k.name());
        }
        assert_eq!(RULES.len(), Kind::value_variants().len());
        assert!(RULES.iter().filter(|r| r.heavy || r.fixed).all(|r| r.level == Level::Ask));
        let text = Table::default().text();
        assert!(RULES.iter().all(|r| text.contains(r.what)) && text.contains(NEVER), "{text}");
    }

    #[test]
    fn a_table_is_the_first_one_with_the_written_changes() {
        let t = Table::parse("[all]\nmerge = \"ask\"\ncraft = \"go\"\n[repo.\"Me/Proj\"]\npost = \"tell\"\n").unwrap();
        assert_eq!(t.all.len(), 1);
        let level = |k, r| t.level(k, r);
        assert_eq!((level(Kind::Merge, None), level(Kind::Merge, Some("me/proj"))), (Level::Ask, Level::Ask));
        assert_eq!((level(Kind::Post, None), level(Kind::Post, Some("ME/proj"))), (Level::Ask, Level::Tell));
        for (bad, why) in [
            ("[all]\ntickets = \"go\"\n", "変えられない"),
            ("[repo.\"a/b\"]\nhuman_only = \"tell\"\n", "変えられない"),
            ("[repo.\"proj\"]\nmerge = \"ask\"\n", "owner/repo"),
            ("[repo.\"a/b\"]\n[repo.\"A/b\"]\n", "2回"),
            ("[all]\nmarge = \"ask\"\n", "marge"),
            ("[al]\nmerge = \"ask\"\n", "al"),
        ] {
            let e = format!("{:#}", Table::parse(bad).unwrap_err());
            assert!(e.contains(why), "{bad}: {e}");
        }
    }

    #[test]
    fn a_table_works_only_after_the_human_accepts_what_was_shown() {
        let dir = std::env::temp_dir().join(format!("garenne-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Scope::load(&dir).unwrap();
        assert_eq!(s.view(Ok(Table::default())).pending, None);
        let next = Table::parse("[all]\npublish = \"go\"\nmerge = \"ask\"\n").unwrap();
        let p = s.view(Ok(next.clone())).pending.unwrap();
        let got: Vec<_> = p.changes.iter().map(|c| (c.kind, c.warn)).collect();
        assert_eq!(got, [(Kind::Merge, false), (Kind::Publish, true)]);
        assert_eq!(s.table().level(Kind::Publish, None), Level::Ask);
        assert!(s.accept(next.clone(), "00000000").is_err());
        s.accept(next.clone(), &p.mark).unwrap();
        assert_eq!(Scope::load(&dir).unwrap().table(), &next);
        // 設定が読めなくても、決めた表のまま
        let v = s.view(Table::parse("x"));
        assert!(v.pending.is_none() && v.error.is_some() && v.table == next);
        // 記録が読めなければ、初めの表に戻る
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("scope.jsonl")).unwrap();
        f.write_all(b"{\"v\":1,\"at_ms\":1,\"t\":\"later\"}\n").unwrap();
        assert_eq!(Scope::load(&dir).unwrap().table(), &Table::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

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
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, schemars::JsonSchema)]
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
#[derive(
    Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum, schemars::JsonSchema,
)]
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
    /// 人に見せる短い名前(窓口が人に聞くとき、「聞く理由」に書く)
    pub name: &'static str,
    pub what: &'static str,
    /// 本体が、人の言葉が無ければ断るもの(ほかは、役が守る)
    pub kept: bool,
    /// この版では変えられない(本体が、いつも人に聞く)
    pub fixed: bool,
    /// 「必ず人に聞く」から外すときに、断りを出す
    pub heavy: bool,
}

const fn rule(kind: Kind, level: Level, name: &'static str, what: &'static str) -> Rule {
    Rule { kind, level, name, what, kept: false, fixed: false, heavy: false }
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
    rule(Kind::Craft, Go, "作り方を決める", "頼まれたことの中での、作り方・ファイルの分け方・試し方を決める"),
    kept(rule(
        Kind::Redo,
        Go,
        "検査のやり直し",
        "直して、検査や実機チェックをやり直す(決めた回数まで。そのあとは、直し終えていて、同じ段をやり直すだけのものを、メインエージェントが続けてよい)",
    )),
    rule(Kind::Findings, Go, "レビューの指摘の扱い", "レビューの指摘を、直すか見送るか決める(見送ったわけは残す)"),
    rule(
        Kind::OwnPr,
        Go,
        "自分の PR を出す",
        "ユーザーのリポジトリで、作業用のブランチに push し、PR を出し、題と本文を直す",
    ),
    rule(Kind::OwnCi, Go, "CI の流し直し", "ユーザーのリポジトリの PR で、CI を流し直す・下書きを外す"),
    rule(Kind::Nits, Go, "小さい指摘の記録", "見送った小さい指摘を、「あとで直す」の issue に書く"),
    rule(Kind::Candidate, Go, "候補を書く", "思いついた仕事を、候補として書く"),
    kept(rule(
        Kind::StartTodo,
        Go,
        "TODO の着手",
        "TODO にあるもの(人が着手してよいと言ったもの)を、Mac に余裕があれば始める(メインエージェントか、待っているタスクリードが自分で)",
    )),
    kept(rule(
        Kind::Merge,
        Tell,
        "ふつうのマージ",
        "ユーザーのリポジトリの PR をマージする(メインエージェントだけ。CI が全部通り、直していない重い指摘が無く(見送ったものは、わけを読んで決める)、小さい指摘を issue に残すとき。いまは、本体に頼むマージは、どの決まりにしてあっても人が決める)",
    )),
    kept(rule(
        Kind::DoneByPr,
        Tell,
        "片付いていた仕事の済み",
        "まだ始めていない仕事を、もう片付いていたとして済みにする(メインエージェントのほかは、マージ済みの PR を根拠にするときだけ)",
    )),
    kept(rule(
        Kind::MergeOther,
        Ask,
        "注意の要るマージ",
        "上に当てはまらないマージ(CI が通らない・付いていない、直していない重い指摘や落ちた検査が残っている、守りに関わるファイル(.github/・.garenne/ の下・docs/SECURITY.md・flake.nix・flake.lock・ライセンスの検査・CI とリリースが呼ぶスクリプト)を変える、依存の大きい版上げ。いまは、これも人が決める)",
    )),
    fixed(rule(
        Kind::Tickets,
        Ask,
        "仕事を始める・やめる",
        "新しい仕事に着手する・やめる・タスクリードを変える(自分で書いた候補の取りやめを除く。本体が断るのは、チケットの分だけ)",
    )),
    rule(Kind::Request, Ask, "頼まれたことを変える", "頼まれたことを減らす・あとの PR に回す・目的や見た目を変える"),
    fixed(rule(
        Kind::SkipCheck,
        Ask,
        "確かめずに進める",
        "確かめずに進める、決めた回数まで落ちたものを、直さずに続ける・やめる",
    )),
    heavy(fixed(rule(
        Kind::Delete,
        Ask,
        "消すこと",
        "まだマージしていない変更や、自分が作っていないファイル・データを消す",
    ))),
    heavy(rule(Kind::Publish, Ask, "公開・デプロイ", "公開・デプロイ(非公開のものを公開にするのも)")),
    heavy(rule(Kind::Money, Ask, "お金のかかること", "お金がかかること")),
    heavy(rule(
        Kind::Weaken,
        Ask,
        "守りを弱めること",
        "守りを弱めること(権限・ブランチの決まり・鍵やパスワードの扱い・検査を外す)",
    )),
    rule(
        Kind::Post,
        Ask,
        "外への投稿",
        "外への投稿と、ほかの人のリポジトリへの push・PR(「あとで直す」の issue を除く)",
    ),
    rule(Kind::PrMeta, Ask, "PR のラベル・向き先", "PR のラベル・向き先・レビュアーを変える"),
    rule(Kind::StopOthers, Ask, "ほかのプログラムを止める", "自分が立てていないプログラムを止める"),
    rule(Kind::Machine, Ask, "Mac の設定", "Mac の設定を変える"),
    rule(Kind::Swap, Ask, "garenne の入れ替え", "いま使っている garenne を、新しい版に入れ替える"),
    fixed(rule(
        Kind::HumanOnly,
        Ask,
        "人だけの操作",
        "routine をオンにする・今すぐ流す、この表を変える(人の操作でだけできる)",
    )),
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
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, schemars::JsonSchema)]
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
        // 間違いの行は引かない(人が決める画面に、設定に書かれた制御文字などが、そのまま出ないように)
        let t: Table = toml::from_str(text).map_err(|e| {
            let line = e
                .span()
                .map_or(1, |s| text.as_bytes()[..s.start.min(text.len())].iter().filter(|b| **b == b'\n').count() + 1);
            anyhow::anyhow!("{line} 行目が読めない: {}", garenne_pty::visible_line(e.message()))
        })?;
        let mut out = Table { all: t.all, repo: BTreeMap::new() };
        for (name, levels) in t.repo {
            // 端末にそのまま出すので、GitHub の名前に使える文字だけにする
            let usable = |c: char| c.is_ascii_alphanumeric() || "-_./".contains(c);
            if name.split('/').count() != 2 || name.split('/').any(str::is_empty) || !name.chars().all(usable) {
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
        out.repo.retain(|_, l| !l.is_empty());
        // 初めの表と同じものは、書いていないのと同じ
        out.all.retain(|k, l| *l != k.rule().level);
        Ok(out)
    }

    /// `kind` をどこまで任せるか。`repo` は `owner/repo`(分からなければ無し)
    pub fn level(&self, kind: Kind, repo: Option<&str>) -> Level {
        let own = repo.and_then(|r| self.repo.get(&r.to_lowercase())).and_then(|l| l.get(&kind));
        *own.or_else(|| self.all.get(&kind)).unwrap_or(&kind.rule().level)
    }

    /// どのリポジトリか分からないときの `kind`:書いてある決まりの中で、いちばん慎重なもの
    pub fn careful(&self, kind: Kind) -> Level {
        let own = self.repo.values().filter_map(|l| l.get(&kind)).copied();
        own.fold(self.level(kind, None), Level::max)
    }

    /// 人が最後に決めた表が分からないときの表。読めた中と初めの表の、慎重なほうにする。本体が守るものと、初めから
    /// 知らせるか聞くかにしてあるものは、読めなかった行で厳しくしていたかもしれないので、聞く
    pub fn guarded(&self) -> Table {
        let level = |r: &Rule| match r.kept || r.level != Level::Go {
            true => Level::Ask,
            false => self.careful(r.kind).max(r.level),
        };
        let all = RULES.iter().map(|r| (r.kind, level(r))).filter(|(k, l)| *l != k.rule().level);
        Table { all: all.collect(), repo: BTreeMap::new() }
    }

    /// `next` にしたときに変わるところ。効く値が同じでも、リポジトリだけの決まりが増える・減る・残るものは出す(人が、全部が
    /// 変わると思って決めないように)
    pub fn changes(&self, next: &Table) -> Vec<Change> {
        let mut out = Vec::new();
        for r in &RULES {
            let (from, to) = (self.level(r.kind, None), next.level(r.kind, None));
            if from != to {
                out.push(Change { kind: r.kind, repo: None, from, to, own: false, warn: r.heavy && to != Level::Ask });
            }
        }
        let names = self.repo.keys().chain(next.repo.keys()).collect::<std::collections::BTreeSet<_>>();
        for name in names {
            for r in &RULES {
                let own = |t: &Table| t.repo.get(name).and_then(|l| l.get(&r.kind)).copied();
                let kept = self.level(r.kind, None) != next.level(r.kind, None) && own(next).is_some();
                if own(self) == own(next) && !kept {
                    continue;
                }
                let (from, to) = (self.level(r.kind, Some(name)), next.level(r.kind, Some(name)));
                let warn = r.heavy && to != Level::Ask;
                out.push(Change { kind: r.kind, repo: Some(name.clone()), from, to, own: own(next).is_some(), warn });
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
                s.push_str(&format!("- {}:{}({})\n", r.name, r.what, r.kind.name()));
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
    /// リポジトリだけの決まりがある(全体の決まりを変えても、これが効く)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own: bool,
    /// 断りを出す(取り返しのつかないことを、聞かずに進めるようにする)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warn: bool,
}

impl Change {
    pub fn line(&self) -> String {
        let at = self.repo.as_ref().map(|r| format!("{r}:")).unwrap_or_default();
        let warn =
            if self.warn { "【注意:取り返しのつかないことが、聞かれずに進む】" } else { "" };
        let how = match self.from == self.to {
            true => format!("{} のまま", self.to.label()),
            false => format!("{} → {}", self.from.label(), self.to.label()),
        };
        let own = match (&self.repo, self.own) {
            (None, _) => "",
            (_, true) => "(このリポジトリだけの決まり。全体の決まりを変えても、これが効く)",
            (_, false) => "(このリポジトリだけの決まりを無くし、全体に合わせる)",
        };
        format!("{at}{}\n    {how}{own}{warn}", self.kind.rule().what)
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
    /// 記録に読めない行があって、人が最後に決めた表が分からず、慎重にしている([`Table::guarded`])
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset: bool,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
struct Line {
    v: u32,
    at_ms: u64,
    #[serde(flatten)]
    ev: Event,
}

#[derive(Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Event {
    /// 人が、この表にすると決めた
    Accepted { table: Table },
    /// 決めた表で変わったところを、窓口とリードに知らせ終えた
    Told,
}

/// 1行を、この版の本体が読めるか(`garenne doctor` が使う)
pub(crate) fn check_line(raw: &[u8]) -> Result<(), String> {
    crate::store::check_line::<Line>(raw, Some(LINE_VERSION))
}

/// 1行の形([`crate::records`])
pub(crate) fn shape() -> crate::records::Form {
    crate::records::of::<Line>(LINE_VERSION)
}

/// 人が決めた表の記録
pub struct Scope {
    path: PathBuf,
    table: Table,
    reset: bool,
    /// まだ知らせ終えていない、変わったところ
    untold: Vec<Change>,
}

impl Scope {
    /// 読めない行があれば、人が最後に決めた表が分からないので、慎重にする(任せる範囲を、分からないまま広げない)
    pub fn load(data_dir: &Path) -> Result<Self> {
        let mut s =
            Scope { path: data_dir.join("scope.jsonl"), table: Table::default(), reset: false, untold: Vec::new() };
        let Some(buf) = read_repaired(&s.path)? else { return Ok(s) };
        for (i, raw) in buf.split(|&c| c == b'\n').enumerate().filter(|(_, l)| !l.is_empty()) {
            (s.table, s.reset) = match serde_json::from_slice::<Line>(raw) {
                Ok(Line { v: LINE_VERSION, ev: Event::Accepted { table }, .. }) => {
                    s.untold.extend(s.table.changes(&table));
                    (table, false)
                }
                Ok(Line { v: LINE_VERSION, ev: Event::Told, .. }) => {
                    s.untold.clear();
                    continue;
                }
                _ => {
                    eprintln!("garenne: {} の {} 行目が読めないので、任せる範囲を慎重にする", s.path.display(), i + 1);
                    (s.table.guarded(), true)
                }
            };
        }
        Ok(s)
    }

    pub fn table(&self) -> &Table {
        &self.table
    }

    /// 人が最後に決めた表が分からず、慎重にしているか
    pub fn reset(&self) -> bool {
        self.reset
    }

    /// 設定に書いてある表 `wanted` と比べた様子
    pub fn view(&self, wanted: Result<Table>) -> ScopeView {
        let (pending, error) = match wanted {
            Ok(t) if t == self.table && !self.reset => (None, None),
            Ok(t) => (Some(Pending { changes: self.table.changes(&t), mark: t.mark() }), None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        ScopeView { table: self.table.clone(), pending, error, reset: self.reset }
    }

    /// 人が、`wanted` にすると決めた
    pub fn accept(&mut self, wanted: Table, mark: &str) -> Result<()> {
        if wanted == self.table && !self.reset {
            bail!("設定に書いてある表は、いまの表と同じ");
        }
        if wanted.mark() != mark {
            bail!("設定の中身が、見せたものから変わった。`garenne scope` で違いを見直してから決める");
        }
        self.write(Event::Accepted { table: wanted.clone() })?;
        self.untold.extend(self.table.changes(&wanted));
        (self.table, self.reset) = (wanted, false);
        Ok(())
    }

    fn write(&self, ev: Event) -> Result<()> {
        append_json(&self.path, &Line { v: LINE_VERSION, at_ms: crate::store::now_ms(), ev })
    }

    /// まだ知らせ終えていない、変わったところ
    pub fn untold(&self) -> &[Change] {
        &self.untold
    }

    /// `told` を知らせ終えた(知らせているあいだに、また変わっていれば、続けて知らせる)
    pub fn told(&mut self, told: &[Change]) -> Result<()> {
        if self.untold == told {
            self.write(Event::Told)?;
            self.untold.clear();
        }
        Ok(())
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
        // 人に見せる名前は、理由の行からどれかが分かるように、空でなく、ほかの名前の中にも入らない
        for r in &RULES {
            assert!(!r.name.trim().is_empty(), "{:?}", r.kind);
            assert_eq!(RULES.iter().filter(|o| o.name.contains(r.name)).count(), 1, "{}", r.name);
        }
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
        // どのリポジトリか分からなければ、いちばん慎重なもの
        let u = Table::parse("[repo.\"a/b\"]\nstart_todo = \"ask\"\npost = \"go\"\n").unwrap();
        let k = [Kind::StartTodo, Kind::Post, Kind::Merge].map(|k| u.careful(k));
        assert_eq!(k, [Level::Ask, Level::Ask, Level::Tell]);
        for (bad, why) in [
            ("[all]\ntickets = \"go\"\n", "変えられない"),
            ("[repo.\"a/b\"]\nhuman_only = \"tell\"\n", "変えられない"),
            ("[repo.\"proj\"]\nmerge = \"ask\"\n", "owner/repo"),
            ("[repo.\"me/x\\u001b[2J\"]\nmerge = \"ask\"\n", "owner/repo"),
            ("[repo.\"a/b\"]\n[repo.\"A/b\"]\n", "2回"),
            ("[all]\nmarge = \"ask\"\n", "marge"),
            ("[al]\nmerge = \"ask\"\n", "al"),
            ("[all]\n[repo.\"me/x\u{1b}[31m\"]\n", "2 行目"),
            ("[all]\nmerge = \"go\\nb\"\n", "go\\nb"),
        ] {
            let e = format!("{:#}", Table::parse(bad).unwrap_err());
            assert!(e.contains(why) && !e.contains(char::is_control), "{bad}: {e:?}");
        }
    }

    #[test]
    fn an_exception_for_one_repository_is_always_shown() {
        let t = |s: &str| Table::parse(s).unwrap();
        let seen = |a: &str, b: &str| -> Vec<_> {
            let c = t(a).changes(&t(b));
            c.into_iter().map(|c| (c.kind, c.repo.is_some(), c.from, c.to, c.own, c.warn)).collect()
        };
        let (all, one) = ("[all]\npublish = \"go\"\n", "[repo.\"me/x\"]\npublish = \"go\"\n");
        let p = Kind::Publish;
        // 全体は聞くように戻すが、me/x は聞かずに進むまま
        assert_eq!(seen(all, one), [(p, false, Go, Ask, false, false), (p, true, Go, Go, true, true)]);
        let both = format!("{all}{one}");
        assert_eq!(seen(&both, one), [(p, false, Go, Ask, false, false), (p, true, Go, Go, true, true)]);
        assert_eq!(seen(one, ""), [(p, true, Go, Ask, false, false)]);
        // いま効いている値と同じでも、決まりが増える・減るのは出す
        let same = "[repo.\"me/x\"]\nmerge = \"tell\"\n";
        assert_eq!(seen("", same), [(Kind::Merge, true, Tell, Tell, true, false)]);
        assert_eq!(seen(same, ""), [(Kind::Merge, true, Tell, Tell, false, false)]);
        // 決まりの無いリポジトリの節は、書いていないのと同じ
        assert_eq!(t("[repo.\"me/x\"]\n"), Table::default());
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
        // 知らせ終えるまで、読み直しても残る
        let mut again = Scope::load(&dir).unwrap();
        assert_eq!((again.table(), again.untold()), (&next, &p.changes[..]));
        again.told(&p.changes).unwrap();
        assert!(Scope::load(&dir).unwrap().untold().is_empty());
        let mut s = Scope::load(&dir).unwrap();
        assert_eq!(s.table(), &next);
        // 設定が読めなくても、決めた表のまま
        let v = s.view(Table::parse("x"));
        assert!(v.pending.is_none() && v.error.is_some() && v.table == next);
        // 記録が読めなければ、緩めずに、慎重なほうに倒す
        s.accept(Table::parse("[all]\ncraft = \"tell\"\npublish = \"go\"\n").unwrap(), &{
            Table::parse("[all]\ncraft = \"tell\"\npublish = \"go\"\n").unwrap().mark()
        })
        .unwrap();
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("scope.jsonl")).unwrap();
        f.write_all(b"{\"v\":1,\"at_ms\":1,\"t\":\"later\"}\n").unwrap();
        let mut s = Scope::load(&dir).unwrap();
        let v = s.view(Ok(next.clone()));
        assert!(v.reset && v.pending.is_some());
        let k =
            [Kind::Craft, Kind::Redo, Kind::StartTodo, Kind::Merge, Kind::Publish].map(|k| s.table().level(k, None));
        assert_eq!(k, [Level::Tell, Level::Ask, Level::Ask, Level::Ask, Level::Ask]);
        // 慎重にした表と同じものでも、決め直せる
        assert!(s.view(Ok(s.table().clone())).pending.is_some());
        s.accept(next.clone(), &next.mark()).unwrap();
        assert!(!Scope::load(&dir).unwrap().view(Ok(next)).reset);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

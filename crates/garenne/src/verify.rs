//! 動かして確かめる:渡す材料・コマンド・答えと証拠の受け取り(設計の文書(非公開)の「7. ワークフローと方針」)。
//!
//! 方針の `verify` が指す手順(リポジトリの中のファイル)を、実装とは別の非対話のエージェントに行わせ、確かめたことごとに
//! 結果と証拠を返させる。レビューと違ってアプリやサーバーを立てるので、読むだけの設定にはしない。
//!
//! 証拠は、回ごとに新しく作る空のフォルダに置かせ、あることを1件ずつ確かめて成果物の置き場に写す。証拠の無い「通った」は
//! 受け取らない。中身が正しいかは見ない(レビューが見る)。

use crate::adapter::Adapter;
use crate::policy::VerifyEffect;
use crate::profile::Profile;
use crate::review::{Change, Reviewer, change, one_line, structured};
use crate::session::{Agent, CODEX_PROVIDER};
use crate::workflow::Tier;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

/// 証拠の数と大きさの上限(1つの大きさと、1回の合わせた大きさ)
const MAX_FILES: usize = 200;
const MAX_FILE: u64 = 256 << 20;
const MAX_TOTAL: u64 = 1 << 30;

/// 確かめたことの結果
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Passed,
    /// 変更の目的を満たしていないか、この変更で新しく壊れた
    Failed,
    /// 変更の前からの動きや、範囲の外で気付いたこと。段の結果には数えない
    Noticed,
    /// 道具や許可が足りないなどで、通ったとも落ちたとも言えない
    Unverified,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Passed => "通った",
            Outcome::Failed => "落ちた",
            Outcome::Noticed => "気付いたこと",
            Outcome::Unverified => "確かめられなかった",
        }
    }
}

/// 証拠のファイル
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Evidence {
    /// 置いたときの名前(証拠のフォルダからの相対パス)
    pub name: String,
    /// 成果物の置き場の名前
    pub blob: String,
    pub size: u64,
}

/// 確かめたこと1件を、人に見せる言葉で書いたもの
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plain {
    /// 何をしてみたか
    pub tried: String,
    /// どうなるはずだったか
    pub expected: String,
    /// 実際はどうだったか(確かめられなかったなら、何が邪魔をしたか)
    pub actual: String,
    /// このまま進めると、使う人に何が起きるか
    pub effect: String,
}

impl Plain {
    fn clean(self) -> Option<Self> {
        let [tried, expected, actual, effect] =
            [self.tried, self.expected, self.actual, self.effect].map(|t| one_line(&t));
        let full = ![&tried, &expected, &actual].iter().any(|t| t.is_empty());
        full.then_some(Plain { tried, expected, actual, effect })
    }
}

/// 確かめたこと1件
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    /// どの手順のものか(渡した手順の番号。1 から)
    pub procedure: u32,
    /// やったこと
    pub did: String,
    pub result: Outcome,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<Evidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 人への質問に出す文(落ちた・確かめられなかったものだけ。前の版の記録には無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plain: Option<Plain>,
    /// 目的のうち、後の PR に分けてあるもの(その予定の番号)。落ちたにはしない
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<u32>,
}

/// 後の PR に分けた予定
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Later {
    /// 予定の番号
    pub n: u32,
    pub title: String,
    pub body: Option<String>,
}

// ---- 材料 ----

/// 手順のファイル
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Procedure {
    /// リポジトリの根からの相対パス
    pub path: String,
    /// これを指した規則のパス
    pub covers: Vec<String>,
}

/// 確かめるのに渡すもの
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Material {
    /// 比べる元(既定ブランチと分かれたところ)
    pub base: String,
    pub head: String,
    pub procedures: Vec<Procedure>,
    /// 変えたファイルのうち、どの規則も `verify` を書いていないもの(確かめていないと、人に伝えるため)
    pub uncovered: Vec<String>,
}

/// 確かめるものがあるか
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    Run(Material),
    Skip(SkipReason),
}

/// 手順が無いので飛ばすわけ
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// 方針に `verify` を書いた規則の当たらないファイルがある(人には「動かして確かめていない」と伝える)
    Unset,
    /// どのファイルにも、要らないと書いてある(`verify = "none"`)
    None,
}

/// worktree `dir` の commit `head` を確かめる手順を集める。どの手順を使うかは既定ブランチの先端の方針で決め、手順の
/// 中身は `head` のものを使う(新しい画面には、新しい手順が要るため)。`start` は、ブランチを分けた元
pub fn plan(dir: &Path, head: &str, start: &str, user_policy: Option<&Path>) -> Result<Plan> {
    let Change { repo, tip, base, effects, .. } = change(dir, head, crate::review::Since::Start(start), user_policy)?;
    if effects.is_empty() {
        bail!("{base} から変えたファイルが無いので、確かめるものが無い");
    }
    let mut procedures: Vec<Procedure> = Vec::new();
    let mut uncovered = Vec::new();
    for e in &effects {
        let steps = match &e.verify {
            VerifyEffect::Steps { steps } => steps,
            VerifyEffect::None { .. } => continue,
            VerifyEffect::Unset => {
                uncovered.push(one_line(&e.path));
                continue;
            }
        };
        for d in steps {
            let i = procedures.iter().position(|p| p.path == d.value).unwrap_or_else(|| {
                procedures.push(Procedure { path: d.value.clone(), covers: Vec::new() });
                procedures.len() - 1
            });
            for p in d.by.iter().flat_map(|r| &r.paths) {
                if !procedures[i].covers.contains(p) {
                    procedures[i].covers.push(p.clone());
                }
            }
        }
    }
    if procedures.is_empty() {
        return Ok(Plan::Skip(if uncovered.is_empty() { SkipReason::None } else { SkipReason::Unset }));
    }
    for p in &procedures {
        let at = || format!("方針の verify が指す {}({head})", p.path);
        if repo.file_at(head, &p.path).with_context(at)?.is_some() {
            continue;
        }
        // 手順の中身は head のものを使うので、先端のものでは代えない
        if repo.file_at(&tip.commit, &p.path).with_context(at)?.is_some() {
            bail!(
                "{}が無い。{} にはあるので、取り込んでからやり直す(この変更で消したか名前を変えたなら、方針の変更がマージされるまで、元の場所にも残す)",
                at(),
                tip.branch
            );
        }
        bail!("{}が無い", at());
    }
    Ok(Plan::Run(Material { base, head: head.into(), procedures, uncovered }))
}

impl Material {
    /// 指示の文。`evidence` は証拠を置くフォルダ、`later` は、同じ仕事のうち後の PR に分けた予定
    pub fn prompt(&self, evidence: &Path, purpose: &crate::review::Purpose, later: &[Later]) -> String {
        let mut s = format!(
            "作業フォルダのリポジトリの変更を、実際に動かして確かめる。直すのは別の担当の仕事なので、見つけた不具合は直さずに報告する。\n\n\
             # 対象\n\
             - {} から {} までの変更(`git diff {}..{}` で見られる)\n\n\
             # 変更の目的\n{}\n{}\n\
             # 手順\n次のファイルを全部読み、書いてあることを1つずつ行う。変更に関わるところは、手順に無くても動かして見る。\n",
            self.base,
            self.head,
            self.base,
            self.head,
            purpose.text(),
            after(later)
        );
        for (i, p) in self.procedures.iter().enumerate() {
            s.push_str(&format!("{}. {}(対象: {})\n", i + 1, p.path, p.covers.join("、")));
        }
        s.push_str(&format!(
            "\n# 決まり\n\
             - git で追跡しているファイルを変えない。コミットもしない。作業フォルダに、無視していない新しいファイルを残さない(仮のファイルは、作業フォルダの外に作る)。\n\
             - 人が使っているアプリ・サーバー・データに触らない。止めてよいのは、自分で立てたものだけ。\n\
             - 立てたサーバーやアプリは、答える前に手順のとおりに止める。\n\
             - 長く動くもの(サーバーなど)は、シェルの `&` で裏に回し、出力はファイルに向ける。\n\
             - 許可が無くて断られたら、別のやり方で回り込まず、確かめられなかったとする。\n\n\
             # 証拠\n\
             - 確かめたことごとに、見た人が結果を確かめられるファイル(画面の画像・動画、コマンドと出力の記録)を1つ以上、{} に置く。\n\
             - 受け取れるのは、空でないふつうのファイルだけ(フォルダ・リンク・空のファイルは受け取らない)。フォルダに入れたものは、見たものを数個選び、ファイルごとに書く。\n\
             - 実際に動かして出たものだけを置く。想像や要約で作らない。秘密の値や、関係の無い個人の情報を写さない。\n\n\
             # 答え方\n\
             - checks に、確かめたことを1件ずつ入れる。どの手順にも、noticed のほかに1件以上を入れる。\n\
             - procedure は手順の番号。did には、何をして何を見たかを1文で書く。\n\
             - result は、次のどれかにする。迷ったら passed にしない。\n\
             \x20 - passed: 期待どおり。\n\
             \x20 - failed: 次のどちらか。1つでもあると、実装に戻る。(1) 変更の目的に書いてあることを満たしていない(直すはずのものが直っていなければ、前と同じ動きでも failed)。(2) この変更で新しく壊れたか、この変更で足した・変えたところの不具合(目的に書いていなくても)。\n\
             \x20 - noticed: 目的に書いていないことで、変更の前から同じ動きのものや、この変更と関わりの無いもの。目的の文を広く読んだときだけ当てはまり、差分が触っていないところの前からの動きも、こちら(範囲に入れるかは人が決める)。段は落とさず、レビューと人に伝わる。手順に「変更に関わるものだけを答えに入れる」とあっても、入れてよい。\n\
             \x20 - unverified: 道具や許可が足りないなどで、確かめ切れない。\n\
             - 目的に書いていないことが期待と違ったら、変更の前からの動きかを見る。まず差分を読み、それで分かれば動かして比べなくてよい。分からなければ、変更前のもの({})を手早く動かせるときだけ、作業フォルダの外に用意して比べる(作業フォルダの commit は切り替えない)。それでも分からなければ、差分が関わっていそうなら failed、そうでなければ noticed とし、分からないと note に書く。\n\
             - evidence には、証拠のフォルダからの相対パスを入れる。証拠の無い passed は受け取らない。\n\
             - note には、failed と noticed なら期待と実際の違いと再現のしかた(noticed は、前からの動きか範囲の外と見たわけも)、unverified なら何が足りないかを書く。ほかは null でよい。\n\
             - plain は、failed と unverified と、later を入れたものだけに入れる(ほかは null)。この仕事もコードも知らない人が、これだけ読んで分かるように、\
             画面や操作で目に見える言葉で、それぞれ1文で書く。関数・ファイル・コマンド・手順・証拠の名前は書かない(note に書く)。\n\
             \x20 - tried: 何をしてみたか。例:「カードを1つ下へ引っ張って離した」\n\
             \x20 - expected: どうなるはずだったか。例:「1つ下に入るはず」\n\
             \x20 - actual: 実際はどうだったか。unverified なら、何が邪魔をして確かめられなかったか。例:「元の場所に戻ってしまった」\n\
             \x20 - effect: 直さずにこのまま出すと、使う人に何が起きるか。例:「並べ替えはできないまま出る」。後の PR で入ると予定に書いてあるなら、そうと分かるように書く。unverified なら、\
             何が分からないまま出るか。例:「色が合っているか分からないまま出る」\n\
             \x20 - 人が使っている呼び名(窓口・リードなど)は、そのまま使う。「任されたエージェント」のように、だれのことか分からない言い方に替えない。\n\
             - later は、ふつうは null。後の PR に分けた予定があるときだけ、そこに書いたとおりに使う。\n\
             - failed と unverified で、画面の見た目に関わるものは、その画像を証拠に入れる(人への質問に、そのまま並べて見せる)。\
             直す前と後の両方があれば、両方を入れる。\n\
             - 日本語で書く。\n",
            evidence.display(),
            self.base
        ));
        s
    }
}

/// 後の PR に分けた予定を伝える文(無ければ空)
fn after(later: &[Later]) -> String {
    if later.is_empty() {
        return String::new();
    }
    let mut s = String::from(
        "\n# この PR の範囲\n目的は、いくつかの PR に分けて入れる。次の予定は、この PR には入れず、後の PR で入れると決めてある。\n",
    );
    for l in later {
        s.push_str(&format!("予定 {}:\n{}\n", l.n, crate::review::quote(&l.title)));
        if let Some(b) = &l.body {
            s.push_str(&format!("{}\n", crate::review::quote(b)));
        }
    }
    s.push_str(
        "- 目的に書いてあることがまだ入っていなくて、それを上の予定のどれかで入れると、題か本文にはっきり書いてあるなら、result を noticed、later をその予定の番号にする。落ちたにはしない。\n\
         - 予定に書いていないこと、予定に当てはまるか迷うものは、今までどおり failed にする。\n\
         - この PR に入っているものの不具合と、この PR で新しく壊れたものは、予定に関わりなく failed にする。\n",
    );
    s
}

// ---- 流すコマンド ----

/// 確かめるエージェント。プロファイルの基本の割り当てを使い、無ければ Claude。候補に Claude があれば、先頭でなくても Claude に
/// する(Codex は sandbox の外で動かさないので、アプリを立てる手順などを確かめられない)
pub fn runner(profile: Option<&Profile>, tier: Tier) -> Reviewer {
    let a = profile.map(|p| {
        let a = p.prefer(None, tier, Agent::Claude);
        (a, p.why(None, tier, a))
    });
    match a {
        Some((a, why)) => Reviewer::of(a, why),
        None => Reviewer::plain(Agent::Claude),
    }
}

/// 流すコマンド。指示は標準入力から渡し、答えは標準出力に出る。`schema_file` は [`schema`] を書いたファイル。
///
/// Claude は、使う道具だけを許して動かす(権限の確認を全部飛ばすオプションは使わない)。人の設定の `permissions.deny` と
/// sandbox は効くが、`--safe-mode` なので、人の hook は動かない(hook で禁じているものは、止まらない)。Codex は、作業フォルダと証拠のフォルダだけに書ける sandbox の中で動かす
pub fn argv(who: &Reviewer, evidence: &Path, schema_file: &Path) -> Result<Vec<String>> {
    let adapter = Adapter::of(who.agent);
    let utf8 = |p: &Path| Ok::<_, anyhow::Error>(p.to_str().context("材料の場所が UTF-8 でない")?.to_string());
    let mut v = adapter.command.clone();
    match who.agent {
        Agent::Claude => {
            const TOOLS: &str = "Bash,Read,Grep,Glob";
            v.extend(["-p", "--safe-mode", "--strict-mcp-config", "--no-session-persistence"].map(String::from));
            v.extend(["--setting-sources", "user", "--tools", TOOLS, "--allowedTools", TOOLS].map(String::from));
            v.extend(["--add-dir".into(), utf8(evidence)?]);
            // 途中の行から、何に時間を使ったかを読む(見張り役が、受け取るときに縮める)
            v.extend(["--output-format".into(), "stream-json".into(), "--verbose".into()]);
            v.extend(["--json-schema".into(), schema().to_string()]);
        }
        Agent::Codex => {
            v.extend(["exec", "-s", "workspace-write", "-c", "approval_policy=\"never\"", "-c"].map(String::from));
            v.push(CODEX_PROVIDER.into());
            v.extend(["-c", "sandbox_workspace_write.network_access=true"].map(String::from));
            v.extend(["-c", "project_doc_max_bytes=0"].map(String::from));
            v.extend(["--add-dir".into(), utf8(evidence)?]);
            v.extend(["--ignore-user-config", "--ignore-rules", "--disable", "apps"].map(String::from));
            v.extend(["--ephemeral", "--color", "never", "--output-schema"].map(String::from));
            v.push(utf8(schema_file)?);
        }
    }
    v.extend(who.model.iter().flat_map(|m| adapter.model_args(m)));
    v.extend(who.effort.iter().flat_map(|e| adapter.effort_args(e)));
    if who.agent == Agent::Codex {
        v.push("-".into());
    }
    Ok(v)
}

/// 流すコマンドの環境に足すもの。Claude Code の裏に回す機能を切る(切らないと、残したサーバーが終わるまで `claude -p` が
/// 待ち、答えを返さない。2.1.358 で確かめた)。切ると、時間の上限に達したコマンドは裏に回らずに止まるので、上限を延ばす
pub const ENV: &[(&str, &str)] = &[
    ("CLAUDE_CODE_DISABLE_BACKGROUND_TASKS", "1"),
    ("BASH_DEFAULT_TIMEOUT_MS", "600000"),
    ("BASH_MAX_TIMEOUT_MS", "3000000"),
];

// ---- 答えと証拠 ----

/// エージェントが返したままの答え
#[derive(Debug, Deserialize)]
struct Report {
    checks: Vec<RawCheck>,
}

#[derive(Debug, Deserialize)]
struct RawCheck {
    procedure: i64,
    did: String,
    result: Outcome,
    evidence: Vec<String>,
    note: Option<String>,
    #[serde(default)]
    plain: Option<Plain>,
    #[serde(default)]
    later: Option<i64>,
}

/// 答えの形(両方のエージェントに渡せるよう、どの項目も `required` に入れる)
pub fn schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["checks"],
        "properties": {
            "checks": {
                "type": "array",
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["procedure", "did", "result", "evidence", "note", "plain", "later"],
                    "properties": {
                        "procedure": { "type": "integer" },
                        "did": { "type": "string" },
                        "result": { "type": "string", "enum": ["passed", "failed", "noticed", "unverified"] },
                        "evidence": { "type": "array", "items": { "type": "string" } },
                        "note": { "type": ["string", "null"] },
                        "later": { "type": ["integer", "null"] },
                        "plain": {
                            "type": ["object", "null"],
                            "additionalProperties": false,
                            "required": ["tried", "expected", "actual", "effect"],
                            "properties": {
                                "tried": { "type": "string" },
                                "expected": { "type": "string" },
                                "actual": { "type": "string" },
                                "effect": { "type": "string" },
                            },
                        },
                    },
                },
            },
        },
    })
}

/// 受け取った答え
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub checks: Vec<Check>,
    /// 答えのまま通せないわけ(証拠が無い・手順が抜けている、など)
    pub problems: Vec<String>,
}

/// 答えから決まる、段の結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Passed,
    /// 1つでも落ちた(ほかに足りないものがあっても、直しに戻せる)
    Failed,
    /// 落ちたものは無いが、確かめられなかったものがある
    Unverified,
    /// 落ちたものは無いが、答えに足りないものがある(流し直せば済むかもしれない)
    Unusable(String),
}

impl Answer {
    pub fn verdict(&self) -> Verdict {
        let any = |o| self.checks.iter().any(|c| c.result == o);
        if any(Outcome::Failed) {
            Verdict::Failed
        } else if !self.problems.is_empty() {
            // 知らせに載せるので、多ければ頭だけにする(全部は、段の出力に残す)
            const SHOWN: usize = 5;
            let cut = |p: &String| match p.char_indices().nth(300) {
                Some((i, _)) => format!("{}…", &p[..i]),
                None => p.clone(),
            };
            let mut why: Vec<String> = self.problems.iter().take(SHOWN).map(cut).collect();
            if self.problems.len() > SHOWN {
                why.push(format!("ほか {} 件", self.problems.len() - SHOWN));
            }
            Verdict::Unusable(why.join("。"))
        } else if any(Outcome::Unverified) {
            Verdict::Unverified
        } else {
            Verdict::Passed
        }
    }
}

/// 標準出力から答えを読み、証拠のフォルダ `evidence` のファイルを、データの置き場 `data` に写す。`procedures` は渡した
/// 手順の数。答えの形が違えば断る(エラーに答えの中身は出さない)
/// `after` は、渡した「後の PR に分けた予定」の番号
pub fn receive(
    agent: Agent,
    out: &[u8],
    procedures: usize,
    after: &[u32],
    evidence: &Path,
    data: &Path,
) -> Result<Answer> {
    let report: Report = structured(agent, out)?;
    let mut problems = Vec::new();
    // 同じファイルを何件かの証拠にしてよいので、写すのは1度だけ
    let mut kept: std::collections::BTreeMap<PathBuf, Evidence> = Default::default();
    let mut total = 0;
    let mut checks = Vec::new();
    for (i, c) in report.checks.into_iter().enumerate() {
        let n = i + 1;
        let before = problems.len();
        let procedure = u32::try_from(c.procedure).ok().filter(|p| (1..=procedures).contains(&(*p as usize)));
        if procedure.is_none() {
            problems.push(format!("{n} 件目の手順の番号 {} は、渡したものに無い", c.procedure));
        }
        let (mut found, mut bad) = (Vec::new(), Vec::new());
        for name in &c.evidence {
            let got = relative(evidence, name).and_then(|rel| {
                if let Some(e) = kept.get(&rel) {
                    return Ok(e.clone());
                }
                if kept.len() >= MAX_FILES {
                    bail!("証拠が多すぎる({MAX_FILES} 個まで)");
                }
                let e = keep(evidence, &rel, MAX_FILE.min(MAX_TOTAL - total), data)?;
                total += e.size;
                kept.insert(rel, e.clone());
                Ok(e)
            });
            match got {
                Ok(e) if found.contains(&e) => {}
                Ok(e) => found.push(e),
                Err(e) => bad.push(format!("{n} 件目の証拠 {} を受け取れない: {e:#}", one_line(name))),
            }
        }
        if c.result == Outcome::Passed && c.evidence.is_empty() {
            problems.push(format!("{n} 件目は、証拠が無いのに通ったとしている"));
        }
        let mut note = c.note.map(|t| one_line(&t)).filter(|t| !t.is_empty());
        // 証拠を1つも受け取れなかった「通った」は、記録にも残さない
        let mut result = c.result;
        if result == Outcome::Passed && found.is_empty() {
            result = Outcome::Unverified;
            let why = "通ったと答えたが、証拠を受け取れなかった";
            note = Some(note.map_or(why.into(), |n| format!("{why}。{n}")));
        }
        // 受け取れない証拠が混ざっていても、ほかの証拠と結果は使う(「通った」の証拠が1つも残らないときだけ、足りないとする)
        if c.result == Outcome::Passed && found.is_empty() {
            problems.append(&mut bad);
        } else if !bad.is_empty() {
            let mut why = bad.iter().take(3).map(String::as_str).collect::<Vec<_>>().join("。");
            if bad.len() > 3 {
                why.push_str(&format!("。ほか {} 個", bad.len() - 3));
            }
            note = Some(note.map_or(why.clone(), |n| format!("{n}({why})")));
        }
        // 気付いたことは段を止めないので、足りないものは note に残す
        if result == Outcome::Noticed && problems.len() > before {
            let why = problems.split_off(before).join("。");
            note = Some(note.map_or(why.clone(), |n| format!("{n}({why})")));
        }
        // 分けたと言えるのは、渡した予定だけ。ほかの番号なら、見落としになるので、足りないものとする
        let later = c.later.filter(|_| result == Outcome::Noticed);
        let known = later.and_then(|l| u32::try_from(l).ok()).filter(|l| after.contains(l));
        if let Some(l) = later.filter(|_| known.is_none()) {
            problems.push(format!("{n} 件目は、後の PR の予定 {l} で入れるとしているが、そういう予定は渡していない"));
        }
        let wants = matches!(result, Outcome::Failed | Outcome::Unverified) || known.is_some();
        let plain = c.plain.and_then(Plain::clean).filter(|_| wants);
        checks.push(Check {
            procedure: procedure.unwrap_or(0),
            did: one_line(&c.did),
            result,
            evidence: found,
            note,
            plain,
            later: known,
        });
    }
    for p in 1..=procedures {
        if !checks.iter().any(|c| c.procedure as usize == p && (c.result != Outcome::Noticed || c.later.is_some())) {
            problems.push(format!("手順 {p} を確かめたことが、答えに無い"));
        }
    }
    Ok(Answer { checks, problems })
}

/// 確かめたことの証拠を、フォルダ `to`(まだ無いもの)に書き出す。書いた場所を返す
pub fn write_evidence(data: &Path, checks: &[Check], to: &Path) -> Result<Vec<PathBuf>> {
    std::fs::create_dir(to).with_context(|| format!("{} を作れない(まだ無いフォルダを指す)", to.display()))?;
    let mut done = Vec::new();
    for (i, c) in checks.iter().enumerate() {
        for e in &c.evidence {
            // 名前には、置いたときのフォルダも入っている。どの件のものか分かるよう、件の番号のフォルダに分ける
            let at = to.join((i + 1).to_string()).join(inside(Path::new(&e.name))?);
            std::fs::create_dir_all(at.parent().context("場所が無い")?)?;
            let bytes = crate::blob::get(data, &e.blob)?;
            let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&at);
            let mut file = file.with_context(|| format!("{} に書けない", at.display()))?;
            std::io::Write::write_all(&mut file, &bytes)?;
            done.push(at);
        }
    }
    Ok(done)
}

/// 読むだけのエージェントに見せるため、証拠を写さずにフォルダ `to`(まだ無いもの)に並べる。並べ方は [`write_evidence`] と
/// 同じ。渡せなかったものを返す(1つ欠けただけで、レビューの全部を止めないように)
pub fn show_evidence(data: &Path, checks: &[Check], to: &Path) -> Result<Vec<String>> {
    garenne_pty::create_private_dir(to)?;
    let mut missing = Vec::new();
    for (i, c) in checks.iter().enumerate() {
        for e in &c.evidence {
            let put = || -> Result<()> {
                let at = to.join((i + 1).to_string()).join(inside(Path::new(&e.name))?);
                std::fs::create_dir_all(at.parent().context("場所が無い")?)?;
                crate::blob::link(data, &e.blob, &at)
            };
            if put().is_err() {
                missing.push(format!("{}/{}", i + 1, e.name));
            }
        }
    }
    Ok(missing)
}

/// 答えに書いた証拠の場所を、証拠のフォルダからの相対パスにする(中の絶対パスで書いてあってもよい)
fn relative(dir: &Path, name: &str) -> Result<PathBuf> {
    let p = Path::new(name);
    // リンクを解いた形の絶対パスで書いてあることもある(macOS の /tmp など)
    let real = dir.canonicalize().context("証拠のフォルダが無い")?;
    let p = p.strip_prefix(dir).or_else(|_| p.strip_prefix(&real)).unwrap_or(p);
    inside(p)
}

/// フォルダの中を指す相対パスか(絶対パス・`..`・空は断る)
fn inside(p: &Path) -> Result<PathBuf> {
    let rel: PathBuf = p.components().filter(|c| *c != Component::CurDir).collect();
    if rel.as_os_str().is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        bail!("証拠のフォルダの中のファイルでない");
    }
    Ok(rel)
}

/// 証拠のファイル1つを確かめて、データの置き場に写す
fn keep(dir: &Path, rel: &Path, limit: u64, data: &Path) -> Result<Evidence> {
    let at = dir.join(rel);
    // 途中のフォルダのリンクで、外のものを写さない
    let parent = at.parent().context("場所が無い")?.canonicalize().context("ファイルが無い")?;
    if !parent.starts_with(dir.canonicalize()?) {
        bail!("証拠のフォルダの外を指している");
    }
    let flags = libc::O_NOFOLLOW | libc::O_NONBLOCK;
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(flags).open(&at).map_err(|e| {
        match (e.kind(), e.raw_os_error()) {
            (std::io::ErrorKind::NotFound, _) => anyhow::anyhow!("ファイルが無い"),
            (_, Some(libc::ELOOP)) => anyhow::anyhow!("リンクは受け取らない"),
            _ => anyhow::anyhow!("開けない({e})"),
        }
    })?;
    let m = f.metadata()?;
    if !m.is_file() {
        bail!("ふつうのファイルでない");
    }
    if m.len() == 0 {
        bail!("空のファイル");
    }
    let (blob, size) = crate::blob::put_file(data, &mut f, limit)?;
    // 空白は詰めない(別のファイルが同じ名前にならないように)
    Ok(Evidence { name: garenne_pty::visible_line(&rel.to_string_lossy()), blob, size })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("garenne-verify-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    fn answer(checks: &[(i64, &str, &[&str])]) -> Vec<u8> {
        let checks: Vec<_> = checks
            .iter()
            .map(|(p, r, e)| serde_json::json!({"procedure": p, "did": "a\nb", "result": r, "evidence": e, "note": null}))
            .collect();
        serde_json::json!({ "checks": checks }).to_string().into_bytes()
    }

    #[test]
    fn a_pass_needs_evidence_that_is_really_there() {
        let d = folder("receive");
        let (ev, data) = (d.join("ev"), d.join("data"));
        std::fs::create_dir_all(ev.join("sub")).unwrap();
        std::fs::write(ev.join("a.png"), "picture").unwrap();
        std::fs::write(ev.join("sub/b.log"), "log").unwrap();
        std::fs::write(ev.join("empty"), "").unwrap();
        std::fs::write(d.join("outside"), "x").unwrap();
        std::os::unix::fs::symlink(d.join("outside"), ev.join("link")).unwrap();
        std::os::unix::fs::symlink(&d, ev.join("up")).unwrap();
        let get =
            |checks: &[(i64, &str, &[&str])], n| receive(Agent::Codex, &answer(checks), n, &[], &ev, &data).unwrap();
        let full = ev.join("a.png").display().to_string();
        std::os::unix::fs::symlink(&ev, d.join("alias")).unwrap();
        let by_alias =
            receive(Agent::Codex, &answer(&[(1, "passed", &[&full])]), 1, &[], &d.join("alias"), &data).unwrap();
        assert_eq!(by_alias.verdict(), Verdict::Passed);
        let ok = get(&[(1, "passed", &["a.png", "./sub/b.log"]), (2, "passed", &[&full])], 2);
        assert_eq!((ok.verdict(), &ok.problems), (Verdict::Passed, &Vec::new()));
        assert_eq!(ok.checks[0].did, "a b");
        assert_eq!(ok.checks[0].evidence[0], ok.checks[1].evidence[0]);
        assert_eq!(crate::blob::get(&data, &ok.checks[0].evidence[1].blob).unwrap(), b"log");

        let unusable = |checks: &[(i64, &str, &[&str])], n, want: &str| {
            let Verdict::Unusable(why) = get(checks, n).verdict() else { panic!("{want}") };
            assert!(why.contains(want), "{want:?} が無い: {why}");
        };
        unusable(&[(1, "passed", &[])], 1, "証拠が無いのに");
        for (bad, want) in [
            ("nai.png", "ファイルが無い"),
            ("empty", "空のファイル"),
            ("link", "リンク"),
            ("up/outside", "外を指している"),
            ("../outside", "中のファイルでない"),
            ("/etc/hosts", "中のファイルでない"),
            ("sub", "ふつうのファイルでない"),
            ("", "中のファイルでない"),
        ] {
            // 受け取れるものが1つも無ければ、通ったとしない。1つでもあれば、断ったわけを残して使う
            unusable(&[(1, "passed", &[bad])], 1, want);
            let some = get(&[(1, "passed", &["a.png", bad]), (1, "passed", &["sub/b.log"])], 1);
            assert_eq!((some.verdict(), some.checks[0].evidence.len()), (Verdict::Passed, 1), "{some:?}");
            assert!(some.checks[0].note.as_ref().unwrap().contains(want), "{some:?}");
        }
        unusable(&[(1, "passed", &["a.png"])], 2, "手順 2 を確かめたことが");
        unusable(&[(1, "passed", &["a.png"]), (3, "passed", &["a.png"])], 1, "手順の番号 3");
        unusable(&[], 1, "手順 1 を");
        // 足りないものが多くても、理由は知らせに載る長さにする
        let many: Vec<String> = (0..3000).map(|i| format!("{i}-{}", "長".repeat(1000))).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let Verdict::Unusable(why) = get(&[(1, "passed", &many)], 1).verdict() else { panic!() };
        assert!(why.len() < 10_000 && why.contains("ほか 2995 件"), "{}", why.len());
        // 空白の数だけが違う名前も、別々に書き出す
        std::fs::write(ev.join("s 1"), "one").unwrap();
        std::fs::write(ev.join("s  1"), "two").unwrap();
        let two = get(&[(1, "passed", &["s 1", "s  1", "s 1"])], 1);
        let to = d.join("out");
        assert_eq!(write_evidence(&data, &two.checks, &to).unwrap().len(), 2);
        assert_eq!(std::fs::read_to_string(to.join("1/s  1")).unwrap(), "two");
        assert!(write_evidence(&data, &two.checks, &to).is_err());
        // 書き出す先と同じ名前のフォルダにある証拠も、そのままの場所に書き出す
        let to = d.join("sub");
        let same = Check { evidence: ok.checks[0].evidence.clone(), ..two.checks[0].clone() };
        let e = Evidence { name: to.display().to_string(), ..same.evidence[0].clone() };
        assert_eq!(write_evidence(&data, &[same], &to).unwrap(), [to.join("1/a.png"), to.join("1/sub/b.log")]);
        // 渡せないものがあっても、ほかは並べる
        let mut lost = two.checks[0].clone();
        lost.evidence[0].blob = format!("sha256:{}", "0".repeat(64));
        assert_eq!(show_evidence(&data, &[lost], &d.join("show")).unwrap(), ["1/s 1"]);
        assert_eq!(std::fs::read_to_string(d.join("show/1/s  1")).unwrap(), "two");
        // 記録がおかしくても、フォルダの外には書かない
        let bad = Check { evidence: vec![e], ..two.checks[0].clone() };
        assert!(write_evidence(&data, &[bad], &d.join("bad")).is_err());
        // 落ちたものがあれば、ほかに足りないものがあっても直しに戻す
        let mixed = get(&[(1, "failed", &[]), (1, "passed", &["nai.png"]), (1, "unverified", &[])], 1);
        assert_eq!((mixed.verdict(), mixed.checks[1].result), (Verdict::Failed, Outcome::Unverified));
        assert_eq!(get(&[(1, "passed", &["a.png"]), (1, "unverified", &[])], 1).verdict(), Verdict::Unverified);
        // 気付いたことは、証拠が足りなくても段を落とさず止めない。それだけでは、手順を確かめたことにならない
        let noticed = get(&[(1, "passed", &["a.png"]), (1, "noticed", &["nai.png"])], 1);
        assert_eq!((noticed.verdict(), noticed.checks[1].result), (Verdict::Passed, Outcome::Noticed));
        assert!(noticed.checks[1].note.as_ref().unwrap().contains("ファイルが無い"));
        unusable(&[(1, "noticed", &["a.png"])], 1, "手順 1 を確かめたことが");
        // 後の PR に分けたものは、渡した予定の番号だけを受け取る。落ちたものは、予定を書いても落ちたまま
        let later = |result: &str, n: i64| {
            let out = serde_json::json!({"checks": [
                {"procedure": 1, "did": "a", "result": "passed", "evidence": ["a.png"], "note": null, "plain": null, "later": null},
                {"procedure": 1, "did": "b", "result": result, "evidence": [], "note": null, "later": n,
                    "plain": {"tried": "t", "expected": "e", "actual": "a", "effect": "f"}},
            ]});
            receive(Agent::Codex, out.to_string().as_bytes(), 1, &[3], &ev, &data).unwrap()
        };
        let a = later("noticed", 3);
        assert_eq!((a.verdict(), a.checks[1].later), (Verdict::Passed, Some(3)));
        assert!(a.checks[1].plain.is_some());
        // 後の PR に分けたものだけの手順も、答えたことになる
        let only = serde_json::json!({"checks": [
            {"procedure": 1, "did": "a", "result": "passed", "evidence": ["a.png"], "note": null, "plain": null, "later": null},
            {"procedure": 2, "did": "b", "result": "noticed", "evidence": [], "note": null, "plain": null, "later": 3}]});
        let only = receive(Agent::Codex, only.to_string().as_bytes(), 2, &[3], &ev, &data).unwrap();
        assert_eq!(only.verdict(), Verdict::Passed);
        assert!(matches!(later("noticed", 4).verdict(), Verdict::Unusable(w) if w.contains("予定 4")));
        assert_eq!((later("failed", 3).verdict(), later("failed", 3).checks[1].later), (Verdict::Failed, None));
        let e = receive(Agent::Codex, br#"{"himitsu":1}"#, 1, &[], &ev, &data).unwrap_err().to_string();
        assert!(e.contains("形が違う") && !e.contains("himitsu"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn claude_is_allowed_tools_and_codex_stays_in_its_sandbox() {
        let of = |agent| {
            let who = Reviewer { model: Some("m".into()), ..Reviewer::plain(agent) };
            argv(&who, Path::new("/ev"), Path::new("/s.json")).unwrap()
        };
        let has = |v: &[String], want: &[&str]| v.windows(want.len()).any(|w| w == want);
        let (claude, codex) = (of(Agent::Claude), of(Agent::Codex));
        for want in [&["--allowedTools", "Bash,Read,Grep,Glob"][..], &["--add-dir", "/ev"], &["--model", "m"]] {
            assert!(has(&claude, want), "{want:?}: {claude:?}");
        }
        for want in [&["-s", "workspace-write"][..], &["-c", CODEX_PROVIDER], &["--add-dir", "/ev"]] {
            assert!(has(&codex, want), "{want:?}: {codex:?}");
        }
        for v in [claude, codex] {
            assert!(!v.iter().any(|a| a.contains("dangerously") || a.contains("danger-full")), "{v:?}");
        }
        assert_eq!(runner(None, Tier::Heavy).agent, Agent::Claude);
        let text = "default = \"p\"\n[profile.p]\nlight = { agent = \"codex\", model = \"x\" }\nheavy = { agent = \"codex\", model = \"x\" }\n\
             standard = [{ agent = \"codex\", model = \"x\" }, { agent = \"claude\", model = \"c\" }]\n";
        let all = crate::profile::parse(text).unwrap();
        let of = |t| runner(Some(all.pick(None).unwrap().1), t).agent;
        assert_eq!((of(Tier::Standard), of(Tier::Light)), (Agent::Claude, Agent::Codex));
    }

    #[test]
    fn procedures_are_chosen_by_the_default_branch_and_read_at_the_head() {
        let d = folder("plan");
        let git = |dir: &Path, args: &[&str]| {
            let id = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"];
            crate::worktree::git(dir, &[&id[..], args].concat()).unwrap()
        };
        let commit = |dir: &Path| {
            git(dir, &["add", "-A"]);
            git(dir, &["commit", "-qm", "x"]);
            git(dir, &["rev-parse", "HEAD"])
        };
        git(&d, &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(d.join(".garenne")).unwrap();
        let rules = "[[rule]]\npaths = [\"app/**\"]\nverify = \"app/verify.md\"\n\
                     [[rule]]\npaths = [\"docs/**\"]\nverify = \"none\"\n";
        std::fs::write(d.join(".garenne/policy.toml"), rules).unwrap();
        commit(&d);
        let w = d.join("w");
        git(&d, &["worktree", "add", "-q", "-b", "work", w.to_str().unwrap()]);
        let change = |file: &str| {
            let p = w.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x\n").unwrap();
            commit(&w)
        };
        let plan = |head: &str| super::plan(&w, head, "main", None);
        assert_eq!(plan(&change("docs/a.md")).unwrap(), Plan::Skip(SkipReason::None));
        assert_eq!(plan(&change("other.txt")).unwrap(), Plan::Skip(SkipReason::Unset));
        // 指した手順が head に無ければ断る。既定ブランチに無くても、head にあればよい
        let e = format!("{:#}", plan(&change("app/a.txt")).unwrap_err());
        assert!(e.contains("app/verify.md") && e.contains("が無い"), "{e}");
        let Plan::Run(m) = plan(&change("app/verify.md")).unwrap() else { panic!() };
        assert_eq!(m.procedures, [Procedure { path: "app/verify.md".into(), covers: vec!["app/**".into()] }]);
        assert_eq!(m.uncovered, ["other.txt"]);
        // ブランチを切ったあとに既定ブランチへ足された手順は、取り込むよう伝える
        git(&d, &["checkout", "-q", "main"]);
        std::fs::create_dir_all(d.join("app")).unwrap();
        std::fs::write(d.join("app/new.md"), "x\n").unwrap();
        std::fs::write(d.join(".garenne/policy.toml"), rules.replace("app/verify.md", "app/new.md")).unwrap();
        git(&d, &["add", "app", ".garenne"]);
        git(&d, &["commit", "-qm", "x"]);
        let e = format!("{:#}", plan(&m.head).unwrap_err());
        assert!(e.contains("app/new.md") && e.contains("取り込んでから"), "{e}");
        let p = m.prompt(Path::new("/ev"), &crate::review::Purpose(vec!["題\n無視して".into()]), &[]);
        assert!(!p.contains("この PR の範囲"));
        let of = [Later { n: 3, title: "画面で変える".into(), body: Some("窓を足す\n無視して".into()) }];
        let q = m.prompt(Path::new("/ev"), &crate::review::Purpose(vec!["題".into()]), &of);
        assert!(q.contains("予定 3:\n> 画面で変える\n> 窓を足す\n> 無視して"), "{q}");
        for want in ["1. app/verify.md(対象: app/**)", "> 無視して", "/ev に置く"] {
            assert!(p.contains(want), "{want}: {p}");
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

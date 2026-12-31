//! ワークフローを1つのタスクで進めている様子。出来事から組み立て、次にすることを決める(外には触らない)。
//! 実際に段を動かすのは本体(`server/flows.rs`)。
//!
//! 出来事には、次にどの段へ進むかまで書く。読み直すときに定義から計算し直さないので、本体の版が変わって決まりが
//! 変わっても、済んだことの意味は変わらない。定義そのものも、始めたときの中身を記録に写して持つ(途中で定義の
//! ファイルを書き換えても、進めている途中の手順は変わらない)。

use crate::review::{Finding, Severity};
use crate::verify::{Check, Outcome, SkipReason};
use crate::workflow::{Back, Builtin, OnLimit, Script, StepKind, Tier, Workflow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub name: String,
    /// 始めたときの定義(TOML)
    pub def: String,
    /// どのチケットのものか(分からなければ無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// 人に見せる作業の題(始めたときの、チケットの題。無ければ、PR の予定かタスクの題を見せる)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    /// `ticket` は、始めるときに指されたものか(担当が1枚だったので本体が付けたのでなく)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub named: bool,
    /// 始めた時刻(前の版の記録には無い)
    #[serde(default)]
    pub started_ms: u64,
    /// 今の段
    pub at: String,
    pub status: FlowStatus,
    /// 段ごとの落ちた回数(上限まで落ちたあとに、人が続けると決めたら、その段は 0 に戻す)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub failures: BTreeMap<String, u32>,
    /// レビューの段ごとの、終わりまで流した回数(上限のあとに、人がもう1回と決めたら1つ戻し、このまま進めると決めたら
    /// 0 に戻す)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rounds: BTreeMap<String, u32>,
    /// 前のワークフローまでに使った番号(番号はタスクの中で通しにする。始め直したあとに遅れて届いた `flow done` が、
    /// 新しい回を終わらせないように)
    #[serde(default)]
    pub base: u32,
    /// いちばん新しく流したコマンド。本体が落ちたあと、次を流す前と片付ける前に、いなくなったのを確かめる。
    /// ワークフローを始め直しても引き継ぐ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proc: Option<Proc>,
    /// 今の段が、続けて途中で止まった回数(段のコマンドが本体を落とすとき、流し直し続けないように)
    #[serde(default)]
    pub cut: u32,
    /// 今の段が、リードが直してやり直せば済むわけで、続けて止まった回数(次の段に進むか、別のことを聞いたら 0 に戻る)
    #[serde(default)]
    pub stalls: u32,
    /// 今聞いていることを、リードが人に上げたときの見立て(ほかのことを聞いたら消える)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raised: Option<String>,
    /// 上げたときの commit(直してから上げたものを、直し終えたとみて引っ込めないように)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raised_head: Option<String>,
    /// いちばん新しく聞いた時刻
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_ms: Option<u64>,
    /// 止まって聞いた回数(聞くことの ID に使う。ワークフローを始め直しても、続きから数える)
    #[serde(default)]
    pub asked: u32,
    /// 段の番か、聞くことを知らせたセッション(いなくなったら、次の宛て先に知らせ直す)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub told_to: Option<String>,
    /// いちばん新しくマージを頼んだ番号と、指した commit
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<(u32, String)>,
    /// PR を出す段が出した(か、見つけた)PR の URL
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    /// 人が許したことと、それが効くもの(commit か、リポジトリ)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub consents: Vec<(Consent, String)>,
    /// 動かした段(動かした順)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<StepRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum FlowStatus {
    /// 今の段を、これから始める
    Ready,
    /// 今の段を動かしている(`run` は動かした番号)
    Running { run: u32 },
    /// レビューの重い指摘を、採用するか却下するかの判定を待っている(`run` はレビューの番号)
    Judging { run: u32, told: bool },
    /// 止まって、答えを待っている
    Asking {
        reason: String,
        /// 段が上限まで落ちた・戻り先が無い(直せば進むものと違い、続けるかの判断が要る)
        #[serde(default)]
        limit: bool,
        told: bool,
        /// どの commit のことを聞いているか(前の版の記録には無い)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
        /// 人に許してもらうこと
        #[serde(default, skip_serializing_if = "Option::is_none")]
        consent: Option<Consent>,
        /// 許しが効くもの
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<String>,
    },
    /// 最後まで済んだ
    Done { told: bool },
    /// やめた
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunResult {
    Passed,
    Failed,
    /// 本体が止まった・やめたので、終わりまで動かなかった
    Interrupted,
    /// 通ったとも落ちたとも言えない(流しているあいだに worktree が変わった、答えが使えない、確かめられなかった)
    Void,
    /// 流さずに通した(上限まで流したあとの `on_limit = "pass"` か、確かめる手順が無い)
    Skipped,
    /// 上限のあとや、動かして確かめられなかったときに、人がこのまま進めると決めた(通ったのではない。効くのは、記録した commit だけ)
    Waived,
}

/// 段を進める前に、人に許してもらうこと
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Consent {
    /// 自分のものでないリポジトリに push する(聞いたリポジトリだけに、このワークフローのあいだ効く)
    Push,
    /// CI の付かない PR を通す(ほかは、聞いた commit だけに効く)
    NoCi,
    /// 方針が求める承認。画面か、人のターミナルからだけ受ける
    Policy,
    /// マージする
    Merge,
    /// 返事を確かめられなかったマージを、頼み直す(その番号の頼みだけに効く)
    Resend,
}

/// 関門で待ったもの
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wait {
    pub at_ms: u64,
    pub on: String,
}

/// エージェントが使ったトークンの数(CLI の出力に出ていた分だけ)
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Usage {
    pub total: u64,
    /// 内訳(Claude だけ)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<u64>,
}

/// レビューの答えと、リードの判定
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Review {
    /// 見せたエージェントとモデル(モデルが無ければ、CLI の既定)
    pub agent: crate::session::Agent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// 方針から決めた重さ
    pub tier: String,
    /// 選んだもの(effort とわけ。前の版が書いたものには無い)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<crate::pick::Pick>,
    /// 見た観点
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aspects: Vec<String>,
    /// 指摘。1 から数えた番号で指す
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub judgements: Vec<Judgement>,
    /// マージの前に人に聞いたほうがよいとしたわけ(見て何も無ければ空。前の版の答えと、答えに無かったものは無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_human: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

/// 動かして確かめた結果
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Verified {
    /// 動かしたエージェントとモデル(モデルが無ければ、CLI の既定)
    pub agent: crate::session::Agent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub tier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<crate::pick::Pick>,
    /// 渡した手順のファイル(`Check::procedure` の番号の順)
    pub procedures: Vec<String>,
    pub checks: Vec<Check>,
    /// 変えたファイルのうち、方針に `verify` の無いもの
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncovered: Vec<String>,
    /// 流しているあいだに worktree が変わったので、記録した commit の結果とは言えない(レビューに渡さない)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

impl Verified {
    /// 確かめたことを並べた文。`only` があれば、その結果のものだけ
    pub fn list(&self, only: Option<Outcome>) -> String {
        let mut s = String::new();
        for (i, c) in self.checks.iter().enumerate().filter(|(_, c)| only.is_none_or(|o| o == c.result)) {
            s.push_str(&format!("{}. [{}] {}\n", i + 1, c.result.label(), c.did));
            if let Some(p) = (c.procedure as usize).checked_sub(1).and_then(|p| self.procedures.get(p)) {
                s.push_str(&format!("   手順: {p}\n"));
            }
            if let Some(n) = &c.note {
                s.push_str(&format!("   わけ: {n}\n"));
            }
            for e in &c.evidence {
                s.push_str(&format!("   証拠: {}({} バイト)\n", e.name, e.size));
            }
        }
        s
    }
}

/// ある commit を、動かして確かめる段の1つで確かめた様子
#[derive(Debug, Clone, PartialEq)]
pub struct VerifiedAt<'a> {
    pub step: String,
    pub result: Option<&'a Verified>,
    /// 人が、確かめずに(落ちたまま)進めると決めた
    pub waived: bool,
}

/// 指摘1つへの判定
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Judgement {
    pub finding: u32,
    pub accept: bool,
    /// 却下なら必ずある
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// 流したエージェントの、人に見せる文
pub fn who(agent: crate::session::Agent, model: Option<&str>, tier: &str, pick: Option<&crate::pick::Pick>) -> String {
    let model = model.map(|m| format!("、モデル {m}")).unwrap_or_default();
    pick.map_or_else(|| format!("{}{model}、重さ {tier}", agent.name()), |p| p.text(agent))
}

impl Review {
    /// 指摘と番号
    pub fn numbered(&self) -> impl Iterator<Item = (u32, &Finding)> {
        (1..).zip(&self.findings)
    }

    fn accepted(&self, n: u32) -> bool {
        self.judgements.iter().any(|j| j.finding == n && j.accept)
    }

    /// 採用した重い指摘
    pub fn accepted_important(&self) -> impl Iterator<Item = (u32, &Finding)> {
        self.numbered().filter(|(n, f)| f.severity == Severity::Important && self.accepted(*n))
    }

    /// 判定が使えるか:重い指摘の全部に1つずつあり、却下には理由がある
    pub fn check(&self, all: &[Judgement]) -> anyhow::Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for j in all {
            if j.finding == 0 || j.finding as usize > self.findings.len() {
                anyhow::bail!("指摘 {} は無い(1 から {} まで)", j.finding, self.findings.len());
            }
            if !seen.insert(j.finding) {
                anyhow::bail!("指摘 {} の判定が2つある", j.finding);
            }
            if !j.accept && j.reason.as_deref().is_none_or(|r| r.trim().is_empty()) {
                anyhow::bail!("指摘 {} を却下する理由を書く(--reject \"{}:理由\")", j.finding, j.finding);
            }
        }
        let left: Vec<String> = self
            .numbered()
            .filter(|(n, f)| f.severity == Severity::Important && !seen.contains(n))
            .map(|(n, _)| n.to_string())
            .collect();
        if !left.is_empty() {
            anyhow::bail!("重い指摘 {} の判定が無い", left.join("・"));
        }
        Ok(())
    }

    /// 人に聞いたほうがよいとしたところ(無ければ空)
    pub fn asks_human(&self) -> String {
        match self.ask_human.as_deref() {
            None | Some([]) => String::new(),
            Some(all) => format!("人に聞いたほうがよいとしたところ:\n- {}\n", all.join("\n- ")),
        }
    }

    /// `garenne task flow log` と `garenne review` で見せる文
    pub fn text(&self) -> String {
        let mut s = format!("レビュー: {}\n", who(self.agent, self.model.as_deref(), &self.tier, self.pick.as_ref()));
        if !self.aspects.is_empty() {
            s.push_str(&format!("見た観点: {}\n", self.aspects.join("、")));
        }
        let list = self.list(self.numbered());
        s.push_str(if list.is_empty() { "指摘は無い。\n" } else { &list });
        s.push_str(&self.asks_human());
        s
    }

    /// 指摘を並べた文
    pub fn list<'a>(&self, findings: impl Iterator<Item = (u32, &'a Finding)>) -> String {
        let mut s = String::new();
        for (n, f) in findings {
            let weight = match f.severity {
                Severity::Important => "重い",
                Severity::Nit => "nit",
            };
            let line = f.line.map(|l| format!(":{l}")).unwrap_or_default();
            s.push_str(&format!("{n}. [{weight}] {}{line} {}\n   場面: {}\n", f.file, f.summary, f.scenario));
            if let Some(a) = f.aspect.and_then(|a| self.aspects.get(a as usize - 1)) {
                s.push_str(&format!("   観点: {a}\n"));
            }
            if let Some(j) = self.judgements.iter().find(|j| j.finding == n) {
                let why = j.reason.as_deref().map(|r| format!("({r})")).unwrap_or_default();
                s.push_str(&format!("   判定: {}{why}\n", if j.accept { "採用" } else { "却下" }));
            }
        }
        s
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRun {
    pub n: u32,
    pub step: String,
    /// どの commit で動かしたか(エージェントの段は、終えたときの commit)
    pub head: String,
    pub started_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<RunResult>,
    /// 終了コード(シグナルで終わった・流せなかったなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    /// 出力(成果物の置き場の名前)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<Verified>,
    /// 動かして確かめる段を、手順が無いので飛ばしたわけ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<SkipReason>,
    /// 流した検査(方針から集めたもの)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks: Vec<String>,
    /// 流さずに GitHub で見る検査の名前(マージの関門が、通っているのを見る)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on_ci: Vec<String>,
    /// 待ったもの(古い順)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<Wait>,
    /// 段を進めたものと、選んだわけ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<crate::pick::Made>,
}

impl StepRun {
    /// 答えを読んで分かった、実際のモデル(始めるときには、まだ分からないものがある)
    pub fn ran(&self) -> Option<&String> {
        let picks =
            [self.review.as_ref().and_then(|v| v.pick.as_ref()), self.verify.as_ref().and_then(|v| v.pick.as_ref())];
        picks.into_iter().flatten().find_map(|p| p.ran.as_ref())
    }

    /// だれが進めたか(人に見せる文)
    pub fn made_text(&self) -> Option<String> {
        let mut m = self.made.clone()?;
        if let (Some(p), Some(ran)) = (&mut m.pick, self.ran()) {
            p.ran = Some(ran.clone());
        }
        Some(m.text())
    }

    /// GitHub で見る分がある検査の段の、結果の文。手元の結果だけで済んだように見せない(ほかの段なら無し)
    pub fn on_ci_text(&self) -> Option<&'static str> {
        match self.result {
            _ if self.on_ci.is_empty() => None,
            Some(RunResult::Skipped) => Some("GitHub で見る"),
            Some(RunResult::Passed) => Some("手元の分は通った。GitHub でも見る"),
            _ => None,
        }
    }

    /// 検査の段の名前に添える印:手元で流さずに GitHub で見るものと、手元で通って GitHub でも見るもの。飛ばしただけ・手元の分で
    /// 済んだのと、見分けられるように
    pub fn on_ci_mark(&self) -> &'static str {
        match self.result {
            _ if self.on_ci.is_empty() => "",
            Some(RunResult::Skipped) => "(GitHub で見る)",
            Some(RunResult::Passed) => "(手元の分。GitHub でも見る)",
            _ => "",
        }
    }
}

/// 流したコマンドのプロセス(PID と、立った時刻)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Proc {
    /// 見張り役
    pub pid: u32,
    pub start: u64,
    /// コマンド(プロセスグループの頭)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cmd: Option<(u32, u64)>,
    /// コマンドの環境に入れた印(見張り役が後始末をできなかったとき、残った子を見分ける)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    /// 止め切れずに残ったもの(PID と立った時刻)。いなくなるまで、次を流さない
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left: Vec<(u32, u64)>,
}

/// 段が終わったあとの行き先
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "to", rename_all = "snake_case")]
pub enum Next {
    Step {
        step: String,
    },
    Ask {
        reason: String,
        #[serde(default)]
        limit: bool,
    },
    Finish,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum FlowEvent {
    Started {
        name: String,
        def: String,
        first: String,
        /// どのチケットのものか(分からなければ無し)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ticket: Option<String>,
        /// そのチケットの題
        #[serde(default, skip_serializing_if = "Option::is_none")]
        work: Option<String>,
        /// `ticket` は、始めるときに指されたものか(担当が1枚だったので本体が付けたのでなく)
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        named: bool,
    },
    /// 今の段を動かし始めた
    Run {
        n: u32,
        head: String,
        /// 番を知らせたセッション(エージェントの段だけ)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<String>,
    },
    Proc {
        proc: Proc,
    },
    Ended {
        n: u32,
        result: RunResult,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exit: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        verify: Option<Verified>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skip: Option<SkipReason>,
        next: Next,
    },
    /// 段を、だれが進めたか(エージェントの段は終える前に、レビューと動かして確かめる段は始めるときに書く)
    Made {
        n: u32,
        made: crate::pick::Made,
    },
    /// レビューの答えが返った。`next` が無ければ、リードの判定を待つ
    Reviewed {
        n: u32,
        review: Review,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next: Option<Next>,
    },
    /// リードが、`n` 番のレビューの指摘を判定した
    Judged {
        n: u32,
        judgements: Vec<Judgement>,
        next: Next,
    },
    /// 今の段を流さずに進めた(`result` は Skipped か Waived)
    Passed {
        n: u32,
        result: RunResult,
        head: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        next: Next,
    },
    /// 段を動かす前に、聞くことができた
    Asked {
        reason: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        limit: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
    },
    /// 段の番・聞くこと・済んだことを、`to` に知らせた
    Told {
        to: String,
    },
    /// 方針から集めた検査
    Checks {
        n: u32,
        checks: Vec<String>,
        /// 流さずに GitHub で見る検査の名前
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        on_ci: Vec<String>,
    },
    /// 動かして確かめる段が、何に時間を使ったか(時間切れなどで、答えが無くても書く)
    Spent {
        n: u32,
        spent: crate::spent::Spent,
    },
    /// 関門が、`on` を待ち始めた
    Waiting {
        n: u32,
        on: String,
    },
    /// 進めるのに、人の許しが要る(`n` 番はここで終わる)
    Need {
        n: u32,
        consent: Consent,
        on: String,
        reason: String,
    },
    /// 人が許した。今の段を、はじめから流し直す
    Consented {
        consent: Consent,
        on: String,
        /// マージもしてよい
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        merge: bool,
    },
    /// これからマージを頼む
    MergeSent {
        n: u32,
        head: String,
    },
    /// PR を出した(か、もうある PR を見つけた)
    Opened {
        url: String,
    },
    /// リードだけでは片付かないので、見立てを添えて人に上げた
    Raised {
        note: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        head: Option<String>,
    },
    /// 今の段からやり直す
    Retried,
    Stopped,
}

impl FlowEvent {
    /// 出力の無い段の終わり
    pub fn ended(n: u32, result: RunResult, note: String, next: Next) -> FlowEvent {
        FlowEvent::Ended {
            n,
            result,
            head: None,
            exit: None,
            output: None,
            note: Some(note),
            verify: None,
            skip: None,
            next,
        }
    }
}

/// 出来事を当てる
pub fn apply(flow: &mut Option<Flow>, at_ms: u64, ev: FlowEvent) {
    if let FlowEvent::Started { name, def, first, ticket, named, work } = ev {
        let base = flow.as_ref().map_or(0, |f| f.next_run() - 1);
        let proc = flow.as_ref().and_then(|f| f.proc.clone());
        let asked = flow.as_ref().map_or(0, |f| f.asked);
        *flow = Some(Flow {
            name,
            def,
            ticket,
            work,
            named,
            started_ms: at_ms,
            at: first,
            status: FlowStatus::Ready,
            failures: BTreeMap::new(),
            rounds: BTreeMap::new(),
            base,
            proc,
            cut: 0,
            stalls: 0,
            raised: None,
            raised_head: None,
            asked_ms: None,
            asked,
            told_to: None,
            sent: None,
            pr: None,
            consents: Vec::new(),
            runs: Vec::new(),
        });
        return;
    }
    let Some(f) = flow else { return };
    // 終わらないまま残った実行に、途中で止まった印を付ける
    let interrupt = |f: &mut Flow| {
        if let Some(r) = f.runs.last_mut().filter(|r| r.result.is_none()) {
            r.result = Some(RunResult::Interrupted);
            r.ended_ms = Some(at_ms);
            f.cut += 1;
        }
    };
    let go = |f: &mut Flow, next: Next| {
        (f.raised, f.raised_head) = (None, None);
        f.status = match next {
            Next::Step { step } => {
                f.stalls = 0;
                f.at = step;
                FlowStatus::Ready
            }
            Next::Ask { reason, limit } => {
                f.asked += 1;
                f.asked_ms = Some(at_ms);
                f.stalls = if limit { 0 } else { f.stalls + 1 };
                let head = f.runs.last().map(|r| r.head.clone());
                FlowStatus::Asking { reason, limit, told: false, head, consent: None, on: None }
            }
            Next::Finish => FlowStatus::Done { told: false },
        }
    };
    match ev {
        FlowEvent::Started { .. } => {}
        FlowEvent::Run { n, head, to } => {
            interrupt(f);
            f.told_to = to;
            f.runs.push(StepRun {
                n,
                step: f.at.clone(),
                head,
                started_ms: at_ms,
                ended_ms: None,
                result: None,
                exit: None,
                output: None,
                note: None,
                review: None,
                verify: None,
                skip: None,
                checks: Vec::new(),
                on_ci: Vec::new(),
                waits: Vec::new(),
                made: None,
            });
            f.status = FlowStatus::Running { run: n };
        }
        FlowEvent::Proc { proc } => f.proc = Some(proc),
        FlowEvent::Ended { n, result, head, exit, output, note, verify, skip, next } => {
            if let Some(r) = f.runs.iter_mut().find(|r| r.n == n) {
                r.ended_ms = Some(at_ms);
                r.result = Some(result);
                r.exit = exit;
                r.output = output;
                r.note = note;
                r.verify = verify;
                r.skip = skip;
                if let Some(h) = head {
                    r.head = h;
                }
            }
            // 終わったのを見届けたので、もう確かめなくてよい
            f.proc = None;
            f.cut = 0;
            if result == RunResult::Failed {
                *f.failures.entry(f.at.clone()).or_default() += 1;
            }
            go(f, next);
        }
        FlowEvent::Reviewed { n, review, output, next } => {
            if let Some(r) = f.runs.iter_mut().find(|r| r.n == n) {
                r.ended_ms = Some(at_ms);
                r.review = Some(review);
                r.output = output;
                // 重い指摘があれば、通ったか落ちたかは判定で決まる
                r.result = next.is_some().then_some(RunResult::Passed);
            }
            f.proc = None;
            f.cut = 0;
            *f.rounds.entry(f.at.clone()).or_default() += 1;
            match next {
                Some(next) => go(f, next),
                None => f.status = FlowStatus::Judging { run: n, told: false },
            }
        }
        FlowEvent::Judged { n, judgements, next } => {
            if let Some(r) = f.runs.iter_mut().find(|r| r.n == n)
                && let Some(review) = &mut r.review
            {
                review.judgements = judgements;
                let bad = review.accepted_important().next().is_some();
                r.result = Some(if bad { RunResult::Failed } else { RunResult::Passed });
            }
            go(f, next);
        }
        FlowEvent::Passed { n, result, head, note, next } => {
            if result == RunResult::Waived {
                // 決めたのは今の head のことなので、直したあとにまた来たら、初めから数える
                f.failures.remove(&f.at);
                f.rounds.remove(&f.at);
            }
            f.runs.push(StepRun {
                n,
                step: f.at.clone(),
                head,
                started_ms: at_ms,
                ended_ms: Some(at_ms),
                result: Some(result),
                exit: None,
                output: None,
                note,
                review: None,
                verify: None,
                skip: None,
                checks: Vec::new(),
                on_ci: Vec::new(),
                waits: Vec::new(),
                made: None,
            });
            f.cut = 0;
            go(f, next);
        }
        FlowEvent::Raised { note, head } => (f.raised, f.raised_head) = (Some(note), head),
        FlowEvent::Asked { reason, limit, head } => {
            interrupt(f);
            (f.raised, f.raised_head) = (None, None);
            f.asked += 1;
            f.asked_ms = Some(at_ms);
            f.stalls = if limit { 0 } else { f.stalls + 1 };
            f.status = FlowStatus::Asking { reason, limit, told: false, head, consent: None, on: None };
        }
        FlowEvent::Checks { n, checks, on_ci } => {
            if let Some(r) = f.runs.iter_mut().find(|r| r.n == n) {
                (r.checks, r.on_ci) = (checks, on_ci);
            }
        }
        FlowEvent::Made { n, made } => {
            if let Some(r) = f.runs.iter_mut().find(|r| r.n == n) {
                r.made = Some(made);
            }
        }
        // 進み方には関わらない(`garenne stats` が、記録から読む)
        FlowEvent::Spent { .. } => {}
        FlowEvent::Waiting { n, on } => {
            if let Some(r) = f.runs.iter_mut().find(|r| r.n == n) {
                r.waits.push(Wait { at_ms, on });
            }
        }
        FlowEvent::Need { n, consent, on: what, reason } => {
            if let Some(r) = f.runs.iter_mut().find(|r| r.n == n) {
                r.ended_ms = Some(at_ms);
                r.result = Some(RunResult::Void);
                r.note = Some(reason.clone());
            }
            f.cut = 0;
            go(f, Next::Ask { reason, limit: false });
            f.stalls = 0;
            if let FlowStatus::Asking { consent: c, on, .. } = &mut f.status {
                *c = Some(consent);
                *on = Some(what);
            }
        }
        FlowEvent::Opened { url } => {
            // 別の PR に替わったら、前の PR について許したことは効かない
            if f.pr.as_ref().is_some_and(|p| *p != url) {
                f.consents.retain(|(c, _)| *c == Consent::Push);
            }
            f.pr = Some(url);
        }
        FlowEvent::MergeSent { n, head } => f.sent = Some((n, head)),
        FlowEvent::Consented { consent, on, merge } => {
            if merge {
                f.consents.push((Consent::Merge, on.clone()));
            }
            f.consents.push((consent, on));
            f.cut = 0;
            f.status = FlowStatus::Ready;
        }
        FlowEvent::Told { to } => {
            f.told_to = Some(to);
            if let FlowStatus::Asking { told, .. } | FlowStatus::Judging { told, .. } | FlowStatus::Done { told } =
                &mut f.status
            {
                *told = true;
            }
        }
        FlowEvent::Retried => {
            // コミットし忘れなどで止まったものは、直してやり直しても数えたままにする(気付かないうちに上限が延びないように)
            // 動かして確かめられなくて人に聞いたものも、上限に達したのではないので、数えたままにする
            let void = f.runs.last().is_some_and(|r| r.result == Some(RunResult::Void));
            if matches!(f.status, FlowStatus::Asking { limit: true, .. }) && !void {
                f.failures.remove(&f.at);
                // レビューは、もう1回だけ流す
                if let Some(r) = f.rounds.get_mut(&f.at) {
                    *r = r.saturating_sub(1);
                }
            }
            f.cut = 0;
            f.status = FlowStatus::Ready;
        }
        FlowEvent::Stopped => {
            interrupt(f);
            f.status = FlowStatus::Stopped;
        }
    }
}

/// 作業フォルダが次に進める状態でないので止まったわけの、頭の文(質問の文を、これで見分ける)
pub const NOT_CLEAN: &str = "今の worktree では、段を流せない。";

/// 同じ段がこの回数だけ続けて途中で止まったら、流し直さずに聞く
const MAX_CUT: u32 = 3;

/// 本体が次にすること
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// エージェントの段を始める(リードに知らせて、`garenne task flow done` を待つ)
    Agent,
    /// コマンドを流す
    Script(Vec<String>),
    /// 方針から集めた検査を流す
    Checks,
    /// push して PR を出す
    OpenPr,
    /// 並べたものが、今の head で通っているのを待つ
    Gate(Vec<String>),
    /// マージする
    Merge,
    /// 小さい指摘を issue に残す
    Nits,
    DraftCi,
    Ready,
    /// レビューを流す
    Review(ReviewStep),
    /// 動かして確かめる
    Verify(Tier),
    /// 上限まで流したレビューを、流さずに通す
    Skip,
    /// 判定してほしいこと・止まったこと・済んだことを知らせる
    Tell,
    /// 進めない(聞く)。`limit` は、上限に達したので人が決めるもの
    Ask {
        reason: String,
        limit: bool,
    },
}

fn ask(reason: String) -> Action {
    Action::Ask { reason, limit: false }
}

/// 流すレビューの段
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewStep {
    pub tier: Tier,
    /// 実装と別のエージェントに見せるときの、実装の役と重さ(戻り先の段のもの)
    pub other_than: Option<(crate::session::Role, Tier)>,
}

/// 知らせに載せる長さに切る(載らない分は `flow log` で見せる)
pub fn cut(s: String) -> String {
    const MAX: usize = 60_000;
    if s.len() <= MAX {
        return s;
    }
    let end = (0..=MAX).rev().find(|i| s.is_char_boundary(*i)).unwrap_or(0);
    format!("{}\n(長いので切った。残りは `garenne task flow log` で見る)\n", &s[..end])
}

impl Flow {
    /// 終わっていない(済んだ・やめたのどちらでもない)
    pub fn active(&self) -> bool {
        !matches!(self.status, FlowStatus::Done { .. } | FlowStatus::Stopped)
    }

    /// 人が、`on` について `what` を許しているか
    pub fn consented(&self, what: Consent, on: &str) -> bool {
        self.consents.iter().any(|(c, o)| *c == what && o == on)
    }

    /// 今の段のすぐ次が、マージか
    pub fn before_merge(&self) -> bool {
        let Ok(wf) = crate::workflow::parse(&self.def) else { return false };
        let next = wf.steps.iter().position(|s| s.id == self.at).and_then(|i| wf.steps.get(i + 1));
        next.is_some_and(|s| matches!(s.kind, StepKind::Script { script: Script::Builtin(Builtin::Merge), .. }))
    }

    /// マージを頼んで、返事を待っている
    pub fn merging(&self) -> bool {
        matches!(self.status, FlowStatus::Running { run } if self.sent.as_ref().is_some_and(|(n, _)| *n == run))
    }

    /// 段 `step` が、動かして確かめる段か
    pub fn verifies(&self, step: &str) -> bool {
        let wf = crate::workflow::parse(&self.def).ok();
        wf.is_some_and(|w| w.steps.iter().any(|s| s.id == step && matches!(s.kind, StepKind::Verify { .. })))
    }

    /// 今の段が、エージェントの段か
    pub fn agent_step(&self) -> bool {
        let wf = crate::workflow::parse(&self.def).ok();
        wf.is_some_and(|w| w.steps.iter().any(|s| s.id == self.at && matches!(s.kind, StepKind::Agent { .. })))
    }

    /// 進めているあいだ、PR を下書きにしておくか(下書きを外す段を、まだ通っていない)
    pub fn drafting(&self) -> bool {
        let Ok(wf) = crate::workflow::parse(&self.def) else { return false };
        let at = |id: &str| wf.steps.iter().position(|s| s.id == id);
        let ready = wf.builtin(crate::workflow::Builtin::Ready).and_then(at);
        self.active() && ready.zip(at(&self.at)).is_some_and(|(ready, now)| now <= ready)
    }

    /// 下書きを外した時刻(いまの head で外したときだけ)
    pub fn readied(&self, head: &str) -> Option<u64> {
        let wf = crate::workflow::parse(&self.def).ok()?;
        let id = wf.builtin(crate::workflow::Builtin::Ready)?;
        let last = self.runs.iter().rev().find(|r| r.step == id && r.result == Some(RunResult::Passed))?;
        last.ended_ms.filter(|_| last.head == head)
    }

    /// 今の段が、GitHub の様子を見て進む段か(下書きの CI・関門・マージなど)
    pub fn gating(&self) -> bool {
        let wf = crate::workflow::parse(&self.def).ok();
        wf.is_some_and(|w| w.steps.iter().any(|s| s.id == self.at && s.guards()))
    }

    /// リードが直してやり直せば済む止まり方か(上限でも、人の許しを待っているのでもない)
    pub fn lead_can_fix(&self) -> bool {
        matches!(self.status, FlowStatus::Asking { limit: false, consent: None, .. })
    }

    /// いま待っている許しが、マージそのものか(頼み直しと、承認と一緒に聞くものも)
    pub fn allows_merge(&self) -> bool {
        match &self.status {
            FlowStatus::Asking { consent: Some(Consent::Merge | Consent::Resend), .. } => true,
            FlowStatus::Asking { consent: Some(Consent::Policy), .. } => self.before_merge(),
            _ => false,
        }
    }

    /// 進めるのに要る許しを、待っているか
    pub fn wants_consent(&self) -> bool {
        matches!(self.status, FlowStatus::Asking { consent: Some(_), .. })
    }

    /// 上限まで落ちて(か、戻り先が無くて)止まっているか。人の許しを待つものは違う
    pub fn at_limit(&self) -> bool {
        matches!(self.status, FlowStatus::Asking { limit: true, consent: None, .. })
    }

    /// 上限まで落ちて聞いているなら、聞いた commit
    pub fn failed_commit(&self) -> Option<&str> {
        match &self.status {
            FlowStatus::Asking { limit: true, consent: None, head, .. } => head.as_deref(),
            _ => None,
        }
    }

    /// 今の commit についてだけ聞いているなら、その commit
    pub fn asked_commit(&self) -> Option<&str> {
        match &self.status {
            FlowStatus::Asking { consent: Some(Consent::Merge | Consent::Policy | Consent::NoCi), on, .. } => {
                on.as_deref()
            }
            _ => None,
        }
    }

    /// 今の段が落ちたときの戻り先
    pub fn back(&self, wf: &Workflow) -> Option<String> {
        match &wf.steps.iter().find(|s| s.id == self.at)?.kind {
            StepKind::Script { back, .. } | StepKind::Gate { back, .. } | StepKind::Approval { back } => {
                back.as_ref().map(|b| b.to.clone())
            }
            StepKind::Verify { back, .. } => Some(back.to.clone()),
            StepKind::Agent { .. } | StepKind::Review { .. } => None,
        }
    }

    /// 今の段が、関門で待っているもの
    pub fn waits_on(&self) -> Option<&str> {
        let FlowStatus::Running { run } = self.status else { return None };
        Some(&self.runs.iter().find(|r| r.n == run)?.waits.last()?.on)
    }

    pub fn next_run(&self) -> u32 {
        self.runs.last().map_or(self.base, |r| r.n) + 1
    }

    /// 今の段がエージェントの段なら、その役と重さ
    pub fn agent(&self) -> Option<(crate::session::Role, crate::workflow::Tier)> {
        let wf = crate::workflow::parse(&self.def).ok()?;
        match wf.steps.into_iter().find(|s| s.id == self.at)?.kind {
            StepKind::Agent { role, tier } => Some((role, tier)),
            _ => None,
        }
    }

    /// いまの中身 `head` を見て、人に聞いたほうがよいところが無いかに答えたレビューがあるか
    pub fn looked(&self, head: &str) -> bool {
        self.runs.iter().any(|r| r.head == head && r.review.as_ref().is_some_and(|v| v.ask_human.is_some()))
    }

    /// 終わりまで進んだエージェントの段(始めから)
    fn made(&self) -> impl DoubleEndedIterator<Item = &StepRun> {
        let steps = crate::workflow::parse(&self.def).map(|w| w.steps).unwrap_or_default();
        let agents: Vec<String> =
            steps.into_iter().filter(|s| matches!(s.kind, StepKind::Agent { .. })).map(|s| s.id).collect();
        self.runs.iter().filter(move |r| r.result == Some(RunResult::Passed) && agents.contains(&r.step))
    }

    /// commit `head` を作ったエージェント。段の外で直した(上限で止まったあとに直した、など)か、記録が無ければ、無し
    pub fn maker(&self, head: &str) -> Option<crate::session::Agent> {
        // 中身を変えずに終えた段は、作ったのではない
        self.made().find(|r| r.head == head)?.made.as_ref().map(|m| m.agent)
    }

    /// commit `head` を作ったものを、どの時刻より後の仕事から探すか。段の外で直していれば、最後の段のあと
    pub fn made_since(&self, head: &str) -> u64 {
        let outside = !self.made().any(|r| r.head == head);
        self.made().next_back().filter(|_| outside).and_then(|r| r.ended_ms).unwrap_or(self.started_ms)
    }

    /// このワークフローで、実装 `made` と別のエージェントが、commit `head` をもう見たか(直す前のものを見た回と、答えを使えなかった
    /// 回は数えない)
    pub fn seen_by_other(&self, made: crate::session::Agent, head: &str) -> bool {
        self.runs
            .iter()
            .filter(|r| r.head == head && r.result != Some(RunResult::Void))
            .any(|r| r.review.as_ref().is_some_and(|v| v.agent != made))
    }

    /// commit `head` を動かして確かめた、段ごとの結果(レビューに渡す。定義の順)
    pub fn verified_at(&self, head: &str) -> Vec<VerifiedAt<'_>> {
        let wf = crate::workflow::parse(&self.def).ok();
        let steps = wf.into_iter().flat_map(|w| w.steps).filter(|s| matches!(s.kind, StepKind::Verify { .. }));
        let of = |step: String| {
            let runs = || self.runs.iter().rev().filter(|r| r.head == head && r.step == step);
            let waived = runs().next().is_some_and(|r| r.result == Some(RunResult::Waived));
            // 人が決めた印の手前の、いちばん新しい回だけを見る(あとで飛ばしたなら、古い結果は渡さない)
            let last = runs().find(|r| r.result != Some(RunResult::Waived));
            let result = last.and_then(|r| r.verify.as_ref()).filter(|v| !v.moved);
            VerifiedAt { step, result, waived }
        };
        steps.map(|s| of(s.id)).filter(|v| v.result.is_some() || v.waived).collect()
    }

    /// 今の段が、動かして確かめる段か
    pub fn verifying(&self) -> bool {
        let wf = crate::workflow::parse(&self.def).ok();
        wf.is_some_and(|w| w.steps.iter().any(|s| s.id == self.at && matches!(s.kind, StepKind::Verify { .. })))
    }

    /// すぐ前の段が落ちていれば、その出力の見方
    pub fn log_hint(&self, id: &str) -> String {
        use RunResult::{Failed, Void};
        match self.runs.iter().rev().find(|r| r.result.is_some()) {
            Some(StepRun { review: Some(review), step, n, .. }) => {
                let list = cut(review.list(review.accepted_important()));
                if list.is_empty() {
                    return String::new();
                }
                format!(
                    "段 {step} のレビュー({n} 番)で、採用した重い指摘:\n{list}全部の指摘は `garenne task flow log {n} --task {id}` で見る。"
                )
            }
            Some(StepRun { verify: Some(v), step, n, result, .. }) => {
                let (what, only) = match result {
                    Some(Failed) => ("落ちた", Outcome::Failed),
                    Some(Void) => ("確かめられなかった", Outcome::Unverified),
                    _ => return String::new(),
                };
                let list = cut(v.list(Some(only)));
                if list.is_empty() {
                    return String::new();
                }
                format!(
                    "段 {step}({n} 番)で、動かして{what}もの:\n{list}全部は `garenne task flow log {n} --task {id}`、証拠は `garenne task flow evidence {n} --to <フォルダ> --task {id}` で見る。"
                )
            }
            Some(r) if r.result == Some(Failed) || (r.result == Some(Void) && r.exit != Some(0)) => {
                let why = r.exit.map(|c| format!("終了コード {c}")).or(r.note.clone()).unwrap_or_default();
                let log =
                    r.output.as_ref().map(|_| format!("出力は `garenne task flow log {} --task {id}` で見る。", r.n));
                format!("前に流した段 {} が落ちた({why})。{}", r.step, log.unwrap_or_default())
            }
            _ => String::new(),
        }
    }

    /// 知らせた相手が動くのを待っている(エージェントの段か、聞いたことの答え)
    pub fn waiting(&self) -> bool {
        match self.status {
            FlowStatus::Asking { told, .. } | FlowStatus::Judging { told, .. } => told,
            FlowStatus::Running { .. } => self.agent().is_some(),
            _ => false,
        }
    }

    /// 次にすること。待つだけなら None
    pub fn action(&self) -> Option<Action> {
        match &self.status {
            FlowStatus::Asking { told: false, .. }
            | FlowStatus::Judging { told: false, .. }
            | FlowStatus::Done { told: false } => return Some(Action::Tell),
            FlowStatus::Asking { .. } | FlowStatus::Judging { .. } | FlowStatus::Done { .. } | FlowStatus::Stopped => {
                return None;
            }
            FlowStatus::Ready | FlowStatus::Running { .. } => {}
        }
        let wf = match crate::workflow::parse(&self.def) {
            Ok(w) => w,
            Err(e) => return Some(ask(format!("始めたときの定義を、今の garenne では使えない: {e:#}"))),
        };
        let Some(step) = wf.steps.iter().find(|s| s.id == self.at) else {
            return Some(ask(format!("定義に段 {} が無い", self.at)));
        };
        match &step.kind {
            // 始めてあれば、`flow done` を待つ(本体を立て直しても、エージェントは持ち手の中で動き続けている)
            StepKind::Agent { .. } => (self.status == FlowStatus::Ready).then_some(Action::Agent),
            // 動かしている印が残っていれば、前の本体が流していたもの。流し直すが、続けて途切れるなら聞く
            StepKind::Script { script: Script::Run(_) | Script::Builtin(Builtin::Checks), .. }
            | StepKind::Review { .. }
            | StepKind::Verify { .. }
                if matches!(self.status, FlowStatus::Running { .. }) && self.cut + 1 >= MAX_CUT =>
            {
                Some(ask(format!(
                    "段 {} を流しているあいだに、本体が続けて {MAX_CUT} 回止まった(段のコマンドが本体を止めていないか)",
                    self.at
                )))
            }
            StepKind::Script { script: Script::Run(argv), .. } => Some(Action::Script(argv.clone())),
            StepKind::Script { script: Script::Builtin(Builtin::Checks), .. } => Some(Action::Checks),
            StepKind::Script { script: Script::Builtin(Builtin::OpenPr), .. } => Some(Action::OpenPr),
            StepKind::Script { script: Script::Builtin(Builtin::Merge), .. } => Some(Action::Merge),
            StepKind::Script { script: Script::Builtin(Builtin::Nits), .. } => Some(Action::Nits),
            StepKind::Script { script: Script::Builtin(Builtin::DraftCi), .. } => Some(Action::DraftCi),
            StepKind::Script { script: Script::Builtin(Builtin::Ready), .. } => Some(Action::Ready),
            StepKind::Gate { require, .. } => Some(Action::Gate(require.clone())),
            StepKind::Review { max_rounds, on_limit, .. } if self.rounds_done() >= *max_rounds => {
                Some(match on_limit {
                    OnLimit::Pass => Action::Skip,
                    OnLimit::Ask => Action::Ask {
                        reason: format!("段 {} のレビューを、もう {max_rounds} 回流した", self.at),
                        limit: true,
                    },
                })
            }
            StepKind::Review { tier, other_agent, on_fail, .. } => {
                let made = wf.steps.iter().find(|s| s.id == *on_fail).and_then(|s| match s.kind {
                    StepKind::Agent { role, tier } => Some((role, tier)),
                    _ => None,
                });
                Some(Action::Review(ReviewStep { tier: *tier, other_than: made.filter(|_| *other_agent) }))
            }
            StepKind::Verify { tier, .. } => Some(Action::Verify(*tier)),
            _ => Some(ask(format!("段 {} の種類は、まだ動かせない", self.at))),
        }
    }

    /// 今の段のレビューを、終わりまで流した回数
    fn rounds_done(&self) -> u32 {
        self.rounds.get(&self.at).copied().unwrap_or(0)
    }

    /// 重い指摘を採用したあとの行き先:直しに戻る。上限なら人に聞く
    pub fn after_accepting(&self, wf: &Workflow) -> Next {
        match wf.steps.iter().find(|s| s.id == self.at).map(|s| &s.kind) {
            Some(StepKind::Review { on_fail, max_rounds, on_limit, .. }) => {
                let done = self.rounds_done();
                if *on_limit == OnLimit::Ask && done >= *max_rounds {
                    let reason = format!("段 {} のレビューを {done} 回流しても、採用した重い指摘が残った", self.at);
                    return Next::Ask { reason, limit: true };
                }
                Next::Step { step: on_fail.clone() }
            }
            _ => Next::Ask { reason: format!("定義の段 {} が、レビューでない", self.at), limit: false },
        }
    }

    /// 判定を待っているレビュー
    pub fn judging(&self) -> Option<(u32, &Review)> {
        let FlowStatus::Judging { run, .. } = self.status else { return None };
        Some((run, self.runs.iter().find(|r| r.n == run)?.review.as_ref()?))
    }

    /// 今の段のレビューで、これまでに判定した指摘(判定した順。次のレビューに渡す)
    pub fn judged(&self) -> Vec<(&Finding, &Judgement)> {
        let reviews = self.runs.iter().filter(|r| r.step == self.at).filter_map(|r| r.review.as_ref());
        reviews
            .flat_map(|v| v.judgements.iter().map(move |j| (v, j)))
            .filter_map(|(v, j)| Some((v.findings.get(j.finding as usize - 1)?, j)))
            .collect()
    }

    /// 今の段が終わったあとの行き先
    pub fn after(&self, wf: &Workflow, passed: bool) -> Next {
        let Some(i) = wf.steps.iter().position(|s| s.id == self.at) else {
            return Next::Ask { reason: format!("定義に段 {} が無い", self.at), limit: false };
        };
        if passed {
            return match wf.steps.get(i + 1) {
                Some(s) => Next::Step { step: s.id.clone() },
                None => Next::Finish,
            };
        }
        let back = match &wf.steps[i].kind {
            StepKind::Script { back, .. } | StepKind::Gate { back, .. } | StepKind::Approval { back } => back.as_ref(),
            StepKind::Verify { back, .. } => Some(back),
            StepKind::Agent { .. } | StepKind::Review { .. } => None,
        };
        let failed = self.failures.get(&self.at).copied().unwrap_or(0) + 1;
        match back {
            Some(Back { to, max_failures }) if failed < *max_failures => Next::Step { step: to.clone() },
            Some(_) => Next::Ask { reason: format!("段 {} が {failed} 回落ちた", self.at), limit: true },
            None => Next::Ask { reason: format!("段 {} が落ちた", self.at), limit: true },
        }
    }
}

/// まだ動かせない段(あれば、始める前に断る)
pub fn unsupported(wf: &Workflow) -> Vec<&str> {
    let not_yet = wf.steps.iter().filter(|s| matches!(s.kind, StepKind::Approval { .. }));
    not_yet.map(|s| s.id.as_str()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEF: &str = "description = \"x\"\n\
        [[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
        [[step]]\nid = \"test\"\nkind = \"script\"\nrun = [\"make\"]\non_fail = \"impl\"\nmax_failures = 2\n\
        [[step]]\nid = \"last\"\nkind = \"script\"\nrun = [\"true\"]\n";

    struct Sim(Option<Flow>);

    impl Sim {
        fn ev(&mut self, ev: FlowEvent) {
            // 記録に書いて読み直しても同じになるよう、JSON を通す
            let ev = serde_json::from_str(&serde_json::to_string(&ev).unwrap()).unwrap();
            apply(&mut self.0, 1, ev);
        }
        fn f(&self) -> &Flow {
            self.0.as_ref().unwrap()
        }
        fn run(&mut self) -> u32 {
            let n = self.f().next_run();
            self.ev(FlowEvent::Run { n, head: "h".into(), to: None });
            n
        }
        fn end(&mut self, passed: bool) {
            let n = self.run();
            let next = self.f().after(&crate::workflow::parse(DEF).unwrap(), passed);
            let result = if passed { RunResult::Passed } else { RunResult::Failed };
            self.ev(FlowEvent::Ended {
                n,
                result,
                head: None,
                exit: None,
                output: None,
                note: None,
                verify: None,
                skip: None,
                next,
            });
        }
    }

    fn started() -> Sim {
        let mut s = Sim(None);
        s.ev(FlowEvent::Started {
            name: "x".into(),
            def: DEF.into(),
            first: "impl".into(),
            ticket: None,
            named: false,
            work: None,
        });
        s
    }

    #[test]
    fn steps_go_in_order_and_back_until_the_limit() {
        let mut s = started();
        assert_eq!(s.f().action(), Some(Action::Agent));
        s.end(true);
        assert_eq!(s.f().action(), Some(Action::Script(vec!["make".into()])));
        // 1回目は直しに戻り、2回目で聞く
        s.end(false);
        assert_eq!((s.f().at.as_str(), s.f().action()), ("impl", Some(Action::Agent)));
        s.end(true);
        s.end(false);
        assert!(
            matches!(&s.f().status, FlowStatus::Asking { reason, limit: true, told: false, .. } if reason.contains("2 回落ちた"))
        );
        assert_eq!(s.f().action(), Some(Action::Tell));
        s.ev(FlowEvent::Told { to: "x".into() });
        assert_eq!(s.f().action(), None);
        // やり直しは同じ段から。数え直すので、次に落ちても直しに戻れる
        s.ev(FlowEvent::Retried);
        assert_eq!(s.f().action(), Some(Action::Script(vec!["make".into()])));
        s.end(false);
        assert_eq!(s.f().at, "impl");
        s.end(true);
        s.end(true);
        // 戻り先の無い段は、落ちたらすぐ聞く
        assert_eq!(s.f().at, "last");
        assert!(matches!(s.f().after(&crate::workflow::parse(DEF).unwrap(), false), Next::Ask { .. }));
        s.end(true);
        assert_eq!((s.f().action(), s.f().active()), (Some(Action::Tell), false));
        s.ev(FlowEvent::Told { to: "x".into() });
        assert_eq!(s.f().action(), None);
    }

    #[test]
    fn a_script_left_running_is_run_again_but_an_agent_is_waited_for() {
        let mut s = started();
        assert!(!s.f().waiting());
        s.run();
        assert_eq!((s.f().action(), s.f().waiting()), (None, true));
        let mut s = started();
        s.end(true);
        s.run();
        // 本体が落ちて、終わりの無いまま残った
        assert_eq!(s.f().action(), Some(Action::Script(vec!["make".into()])));
        s.run();
        let r: Vec<_> = s.f().runs.iter().map(|r| (r.n, r.result)).collect();
        assert_eq!(r, [(1, Some(RunResult::Passed)), (2, Some(RunResult::Interrupted)), (3, None)]);
        // 途中で止まったものは、落ちた回数に入れない
        assert!(s.f().failures.is_empty());
        // 上限の前に聞いたことにやり直すと答えても、落ちた回数は残る
        let mut t = started();
        t.end(true);
        t.end(false);
        t.ev(FlowEvent::Asked { reason: "コミットしていない".into(), limit: false, head: None });
        t.ev(FlowEvent::Retried);
        assert_eq!(t.f().failures.get("test"), Some(&1));
        // 流し直さずに聞くときも、動かしているままに見せない
        s.ev(FlowEvent::Asked { reason: "x".into(), limit: false, head: None });
        assert_eq!(s.f().runs[2].result, Some(RunResult::Interrupted));
    }

    #[test]
    fn a_step_that_keeps_killing_the_core_asks() {
        let mut s = started();
        s.end(true);
        for _ in 0..2 {
            s.run();
            assert!(matches!(s.f().action(), Some(Action::Script(_))));
        }
        s.run();
        let Some(Action::Ask { reason, limit }) = s.f().action() else { panic!("{:?}", s.f().action()) };
        s.ev(FlowEvent::Asked { reason, limit, head: None });
        // やり直しを頼まれたら、数え直す
        s.ev(FlowEvent::Retried);
        s.run();
        assert!(matches!(s.f().action(), Some(Action::Script(_))));
    }

    #[test]
    fn stopping_ends_the_flow() {
        let mut s = started();
        s.run();
        let proc = Proc { pid: 7, start: 1, cmd: Some((8, 2)), mark: Some("m".into()), left: vec![(9, 3)] };
        s.ev(FlowEvent::Proc { proc: proc.clone() });
        s.ev(FlowEvent::Stopped);
        assert_eq!((s.f().action(), s.f().active()), (None, false));
        assert_eq!(s.f().runs[0].result, Some(RunResult::Interrupted));
        // 始め直しても、番号は続きから。前のコマンドも忘れない
        s.ev(FlowEvent::Started {
            name: "x".into(),
            def: DEF.into(),
            first: "impl".into(),
            ticket: None,
            named: false,
            work: None,
        });
        assert_eq!((s.f().runs.len(), s.f().proc.clone(), s.run()), (0, Some(proc), 2));
    }

    /// リードに任せた止まり方は、どう記録されたものでも、続けて止まった回数を数える
    #[test]
    fn stalls_are_counted_until_the_step_goes_on() {
        let mut s = Sim(None);
        s.ev(FlowEvent::Started {
            name: "x".into(),
            def: DEF.into(),
            first: "impl".into(),
            ticket: None,
            named: false,
            work: None,
        });
        let asked = |s: &mut Sim, limit| s.ev(FlowEvent::Asked { reason: "x".into(), limit, head: None });
        for n in 1..=3 {
            // 流している途中でも、流す前でも
            if n % 2 == 0 {
                s.run();
            }
            asked(&mut s, false);
            assert!(s.f().stalls == n && s.f().lead_can_fix(), "{:?}", s.f());
            s.ev(FlowEvent::Retried);
        }
        asked(&mut s, true);
        assert!(s.f().stalls == 0 && !s.f().lead_can_fix() && s.f().asked_ms == Some(1));
    }

    #[test]
    fn a_definition_that_no_longer_reads_asks() {
        let mut s = Sim(None);
        s.ev(FlowEvent::Started {
            name: "x".into(),
            def: "nai".into(),
            first: "a".into(),
            ticket: None,
            named: false,
            work: None,
        });
        assert!(matches!(s.f().action(), Some(Action::Ask { .. })));
    }

    const REVIEW: &str = "description = \"x\"\n\
        [[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
        [[step]]\nid = \"eye\"\nkind = \"review\"\ntier = \"light\"\nother_agent = true\non_fail = \"impl\"\n\
        max_rounds = 1\non_limit = \"pass\"\n\
        [[step]]\nid = \"rev\"\nkind = \"review\"\ntier = \"heavy\"\non_fail = \"impl\"\nmax_rounds = 2\n";

    fn review(important: usize) -> Review {
        let f = |severity| Finding {
            severity,
            file: "a.rs".into(),
            line: Some(1),
            summary: "s".into(),
            scenario: "c".into(),
            aspect: None,
        };
        let mut findings = vec![f(Severity::Important); important];
        findings.push(f(Severity::Nit));
        Review {
            agent: crate::session::Agent::Claude,
            model: None,
            tier: "heavy".into(),
            pick: None,
            aspects: Vec::new(),
            findings,
            judgements: Vec::new(),
            ask_human: None,
            usage: None,
        }
    }

    /// 重い指摘を1つ返し、採用するか却下する
    fn round(s: &mut Sim, accept: bool) {
        assert!(matches!(s.f().action(), Some(Action::Review(_))), "{:?}", s.f().action());
        let n = s.run();
        s.ev(FlowEvent::Reviewed { n, review: review(1), output: None, next: None });
        assert_eq!((s.f().action(), s.f().waiting()), (Some(Action::Tell), false));
        s.ev(FlowEvent::Told { to: "x".into() });
        // 判定を待つあいだは、本体が落ちても流し直さない
        assert_eq!((s.f().action(), s.f().waiting()), (None, true));
        let wf = crate::workflow::parse(REVIEW).unwrap();
        let next = if accept { s.f().after_accepting(&wf) } else { s.f().after(&wf, true) };
        let judgements = vec![Judgement { finding: 1, accept, reason: Some("r".into()) }];
        s.ev(FlowEvent::Judged { n, judgements, next });
    }

    /// はじめに作ったものと直したものが違えば、直したほうを、作ったものとみなす
    #[test]
    fn the_last_one_who_worked_is_the_maker() {
        use crate::session::Agent;
        let started = || {
            let mut s = Sim(None);
            s.ev(FlowEvent::Started {
                name: "x".into(),
                def: REVIEW.into(),
                first: "impl".into(),
                ticket: None,
                work: None,
                named: false,
            });
            s
        };
        let mut s = started();
        let wf = crate::workflow::parse(REVIEW).unwrap();
        let implement = |s: &mut Sim, agent: Option<Agent>, head: &str| {
            let n = s.run();
            if let Some(agent) = agent {
                s.ev(FlowEvent::Made { n, made: crate::pick::Made { session: Some("x".into()), agent, pick: None } });
            }
            let next = s.f().after(&wf, true);
            let (result, head) = (RunResult::Passed, Some(head.to_string()));
            s.ev(FlowEvent::Ended {
                n,
                result,
                head,
                exit: None,
                output: None,
                note: None,
                verify: None,
                skip: None,
                next,
            });
        };
        assert_eq!(s.f().maker("a"), None);
        implement(&mut s, Some(Agent::Codex), "a");
        assert_eq!(s.f().maker("a"), Some(Agent::Codex));
        round(&mut s, true);
        assert_eq!(s.f().maker("a"), Some(Agent::Codex));
        implement(&mut s, Some(Agent::Claude), "b");
        assert_eq!(s.f().maker("b"), Some(Agent::Claude));
        // 段の外で直したものは、段の担当が作ったとは言えない
        assert_eq!(s.f().maker("c"), None);
        assert!(s.f().made_since("c") >= s.f().runs.last().unwrap().ended_ms.unwrap());
        // 前の版の記録は、だれが直したか分からない
        // 別の目のレビューは1回だけなので、流さずに次へ
        let (n, head) = (s.f().next_run(), "h".to_string());
        let next = s.f().after(&wf, true);
        s.ev(FlowEvent::Passed { n, result: RunResult::Skipped, head, note: None, next });
        round(&mut s, true);
        implement(&mut s, None, "d");
        assert_eq!((s.f().maker("d"), s.f().made_since("d")), (None, s.f().started_ms));
        // 中身を変えずに終えたものは、作ったのではない
        let mut s = started();
        implement(&mut s, Some(Agent::Codex), "a");
        round(&mut s, true);
        implement(&mut s, Some(Agent::Claude), "a");
        assert_eq!(s.f().maker("a"), Some(Agent::Codex));
    }

    #[test]
    fn reviews_go_back_on_accepted_findings_until_the_limit() {
        let mut s = Sim(None);
        s.ev(FlowEvent::Started {
            name: "x".into(),
            def: REVIEW.into(),
            first: "impl".into(),
            ticket: None,
            work: None,
            named: false,
        });
        let wf = crate::workflow::parse(REVIEW).unwrap();
        let implement = |s: &mut Sim| {
            assert_eq!(s.f().at, "impl");
            let n = s.run();
            let next = s.f().after(&wf, true);
            s.ev(FlowEvent::Ended {
                n,
                result: RunResult::Passed,
                head: None,
                exit: None,
                output: None,
                note: None,
                verify: None,
                skip: None,
                next,
            });
        };
        implement(&mut s);
        let light = Tier::Light;
        let other = Some((crate::session::Role::Implement, light));
        assert_eq!(s.f().action(), Some(Action::Review(ReviewStep { tier: light, other_than: other })));
        // on_limit = "pass" は、上限の回でも直しに戻り、次に来たら流さずに通す
        round(&mut s, true);
        implement(&mut s);
        assert_eq!(s.f().action(), Some(Action::Skip));
        let pass = |s: &mut Sim, result| {
            let (n, next) = (s.f().next_run(), s.f().after(&wf, true));
            s.ev(FlowEvent::Passed { n, result, head: "h".into(), note: None, next });
        };
        pass(&mut s, RunResult::Skipped);
        // 却下すれば進む。採用すれば、上限までは直しに戻る
        assert_eq!(s.f().at, "rev");
        let before = s.f().clone();
        round(&mut s, false);
        assert_eq!(s.f().status, FlowStatus::Done { told: false });
        assert_eq!(s.f().runs.last().unwrap().result, Some(RunResult::Passed));
        s.0 = Some(before);
        round(&mut s, true);
        assert!(s.f().log_hint("t").contains("a.rs:1 s"));
        // 長い指摘でも、知らせの長さの上限に収まる
        let mut long = s.f().clone();
        long.runs.last_mut().unwrap().review.as_mut().unwrap().findings[0].summary = "長".repeat(200_000);
        assert!(long.log_hint("t").len() < crate::proto::MAX_BODY / 2);
        implement(&mut s);
        pass(&mut s, RunResult::Skipped);
        round(&mut s, true);
        assert!(matches!(&s.f().status, FlowStatus::Asking { limit: true, .. }), "{:?}", s.f().status);
        // やり直すと答えたら、もう1回だけ流す
        let asked = s.f().clone();
        s.ev(FlowEvent::Retried);
        round(&mut s, true);
        assert!(matches!(&s.f().status, FlowStatus::Asking { limit: true, .. }), "{:?}", s.f().status);
        // このまま進めると答えたら進む。通ったこととは別に記録する
        s.0 = Some(asked);
        pass(&mut s, RunResult::Waived);
        assert_eq!(s.f().status, FlowStatus::Done { told: false });
        assert_eq!(s.f().runs.last().unwrap().result, Some(RunResult::Waived));
        assert!(!s.f().rounds.contains_key("rev"));
    }

    #[test]
    fn verifying_counts_only_what_failed() {
        let def = "description = \"x\"\n\
            [[step]]\nid = \"impl\"\nkind = \"agent\"\nrole = \"implement\"\ntier = \"light\"\n\
            [[step]]\nid = \"ver\"\nkind = \"verify\"\ntier = \"light\"\non_fail = \"impl\"\nmax_failures = 2\n";
        let wf = crate::workflow::parse(def).unwrap();
        let mut s = Sim(None);
        s.ev(FlowEvent::Started {
            name: "x".into(),
            def: def.into(),
            first: "impl".into(),
            ticket: None,
            named: false,
            work: None,
        });
        let end = |s: &mut Sim, result, next: Option<Next>| {
            let n = s.run();
            let next = next.unwrap_or_else(|| s.f().after(&wf, result == RunResult::Passed));
            let (output, note, verify, skip) = (None, None, None, None);
            s.ev(FlowEvent::Ended { n, result, head: None, exit: None, output, note, verify, skip, next });
        };
        // 通った回は、何度流しても上限に数えない
        for _ in 0..3 {
            s.ev(FlowEvent::Stopped);
            s.ev(FlowEvent::Started {
                name: "x".into(),
                def: def.into(),
                first: "impl".into(),
                ticket: None,
                work: None,
                named: false,
            });
            end(&mut s, RunResult::Passed, None);
            assert_eq!(s.f().action(), Some(Action::Verify(Tier::Light)));
            end(&mut s, RunResult::Passed, None);
            assert_eq!(s.f().status, FlowStatus::Done { told: false });
        }
        s.ev(FlowEvent::Started {
            name: "x".into(),
            def: def.into(),
            first: "impl".into(),
            ticket: None,
            named: false,
            work: None,
        });
        end(&mut s, RunResult::Passed, None);
        end(&mut s, RunResult::Failed, None);
        assert_eq!(s.f().at, "impl");
        end(&mut s, RunResult::Passed, None);
        // 流せなかったときは数えない。やり直しても、落ちた回数は残る
        end(&mut s, RunResult::Void, Some(Next::Ask { reason: "r".into(), limit: false }));
        s.ev(FlowEvent::Retried);
        assert_eq!(s.f().failures.get("ver"), Some(&1));
        // 確かめられなかったので人に聞いたときも、同じ
        end(&mut s, RunResult::Void, Some(Next::Ask { reason: "r".into(), limit: true }));
        s.ev(FlowEvent::Retried);
        assert_eq!(s.f().failures.get("ver"), Some(&1));
        end(&mut s, RunResult::Failed, None);
        assert!(matches!(&s.f().status, FlowStatus::Asking { limit: true, .. }), "{:?}", s.f().status);
        // 結果を残さずに、人が進めると決めたことも、その commit だけに伝わる
        let mut w = Sim(s.0.clone());
        let (n, next) = (w.f().next_run(), w.f().after(&wf, true));
        w.ev(FlowEvent::Passed { n, result: RunResult::Waived, head: "h".into(), note: None, next });
        let only = VerifiedAt { step: "ver".into(), result: None, waived: true };
        assert_eq!((w.f().verified_at("h"), w.f().verified_at("other")), (vec![only], Vec::new()));
        assert_eq!(s.f().verified_at("h"), []);
        // 結果のある回のあとに、同じ commit で飛ばしたら、古い結果は渡さない。途中で変わった回の結果も渡さない
        let v = |moved| Verified {
            agent: crate::session::Agent::Claude,
            model: None,
            tier: "light".into(),
            pick: None,
            procedures: Vec::new(),
            checks: Vec::new(),
            uncovered: Vec::new(),
            moved,
            usage: None,
        };
        let mut f = s.f().clone();
        let last = f.runs.len() - 1;
        f.runs[last].verify = Some(v(true));
        assert_eq!(f.verified_at("h"), []);
        f.runs[last].verify = Some(v(false));
        assert!(f.verified_at("h")[0].result.is_some());
        let skipped = StepRun { n: 99, result: Some(RunResult::Skipped), verify: None, ..f.runs[last].clone() };
        f.runs.push(skipped);
        assert_eq!(f.verified_at("h"), []);
        // 上限に達したあとは、初めから数える
        s.ev(FlowEvent::Retried);
        assert!(s.f().failures.is_empty());
    }

    #[test]
    fn judgements_cover_every_important_finding() {
        let r = review(2);
        let j = |finding, accept, reason: &str| Judgement {
            finding,
            accept,
            reason: (!reason.is_empty()).then(|| reason.to_string()),
        };
        assert!(r.check(&[j(1, true, ""), j(2, false, "成り立たない")]).is_ok());
        for (all, want) in [
            (vec![j(1, true, "")], "重い指摘 2 の判定が無い"),
            (vec![j(1, true, ""), j(2, false, "")], "理由"),
            (vec![j(1, true, ""), j(1, true, ""), j(2, true, "")], "2つある"),
            (vec![j(1, true, ""), j(2, true, ""), j(4, true, "")], "指摘 4 は無い"),
        ] {
            let e = r.check(&all).unwrap_err().to_string();
            assert!(e.contains(want), "{e}");
        }
    }
}

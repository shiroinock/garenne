//! 画面に出す、1つの仕事の中身:頼んだこと・PR・工程の結果・決めたこと・報告。見るだけ。セッションの ID は、役と仕事の題に
//! 直して渡す(`server/page.rs`)。

use crate::flow::{Flow, RunResult, StepRun};
use crate::review::Severity;
use crate::screen::TicketView;
use crate::task::PrState;
use crate::verify::{Evidence, Outcome};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct TaskPage {
    pub id: String,
    pub title: String,
    /// 立てたときの説明(チケットから立てたなら、チケットの写しなので無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub repo: String,
    pub branch: String,
    /// 立てたのは誰か
    pub by: String,
    pub created_ms: u64,
    pub closed: bool,
    /// 渡したチケット(渡した順)
    pub tickets: Vec<TicketView>,
    pub prs: Vec<PrView>,
    /// 動かした工程(動かした順)
    pub runs: Vec<RunView>,
    /// 工程が、どのチケットのものか(分からなければ無し。版 15 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_ticket: Option<String>,
    /// 決めたこと(決めた順)
    pub decisions: Vec<DecisionView>,
    /// この仕事のセッションが上げた報告(新しいものから)
    pub reports: Vec<ReportView>,
    /// 出し切れなかった、古い報告がある
    pub more_reports: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct PrView {
    pub n: u32,
    pub title: String,
    pub state: PrState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// どのチケットのものか(分からなければ無し。版 15 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// 出した時刻と、マージした・閉じた・取りやめた時刻(版 17 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_ms: Option<u64>,
}

impl PrView {
    pub fn of(p: &crate::task::PlannedPr) -> Self {
        PrView {
            n: p.n,
            title: p.title.clone(),
            state: p.state,
            url: p.url.clone(),
            ticket: p.ticket.clone(),
            opened_ms: p.opened_ms,
            settled_ms: p.settled_ms,
        }
    }
}

/// 工程を1回動かした結果
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct RunView {
    pub n: u32,
    /// 工程の、人に見せる名前
    pub name: String,
    /// まだ終わっていなければ無し
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<RunResult>,
    pub started_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 流した検査
    pub checks: Vec<String>,
    /// レビューの指摘
    pub findings: Vec<FindingView>,
    /// 動かして確かめたこと
    pub verified: Vec<VerifiedView>,
    /// 出力(`task_file` で開く)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// どのチケットのものか(分からなければ無し。版 17 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// だれが(エージェント・モデル・重さ)、どうして選ばれて進めたか。人に見せる文(記録が無ければ無し。版 29 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<String>,
    /// `result` の代わりに見せる文(GitHub で見る分がある検査。無ければ `result` のとおり。版 31 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_text: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct FindingView {
    pub severity: Severity,
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    pub summary: String,
    pub scenario: String,
    /// 採用したか(判定がまだか、要らないものなら無し)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct VerifiedView {
    pub did: String,
    pub result: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// 証拠(`task_file` で開く)
    pub evidence: Vec<Evidence>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct DecisionView {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// 決めたのは誰か
    pub by: String,
    pub at_ms: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, JsonSchema)]
pub struct ReportView {
    pub by: String,
    pub body: String,
    pub at_ms: u64,
    /// どのチケットのことか(分からなければ無し。版 15 から)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// 送り手の作業フォルダ(本文のリンクを開くときの元)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

pub fn runs(f: &Flow) -> Vec<RunView> {
    let steps = crate::workflow::parse(&f.def).map(|w| w.steps).unwrap_or_default();
    let names: BTreeMap<_, _> = steps.into_iter().filter_map(|s| Some((s.id, s.label?))).collect();
    let view = |r: &StepRun| RunView { ticket: f.ticket.clone(), ..run(r, names.get(&r.step).unwrap_or(&r.step)) };
    f.runs.iter().map(view).collect()
}

fn run(r: &StepRun, name: &str) -> RunView {
    let finding = |rv: &crate::flow::Review| {
        let view = |(n, f): (u32, &crate::review::Finding)| {
            let j = rv.judgements.iter().find(|j| j.finding == n);
            FindingView {
                severity: f.severity,
                file: f.file.clone(),
                line: f.line,
                summary: f.summary.clone(),
                scenario: f.scenario.clone(),
                accepted: j.map(|j| j.accept),
                reason: j.and_then(|j| j.reason.clone()),
            }
        };
        rv.numbered().map(view).collect()
    };
    let verified = |v: &crate::flow::Verified| {
        let view = |c: &crate::verify::Check| VerifiedView {
            did: c.did.clone(),
            result: c.result,
            note: c.note.clone(),
            evidence: c.evidence.clone(),
        };
        v.checks.iter().map(view).collect()
    };
    RunView {
        n: r.n,
        name: name.into(),
        result: r.result,
        started_ms: r.started_ms,
        ended_ms: r.ended_ms,
        note: r.note.clone(),
        checks: r.checks.clone(),
        findings: r.review.as_ref().map(finding).unwrap_or_default(),
        verified: r.verify.as_ref().map(verified).unwrap_or_default(),
        output: r.output.clone(),
        ticket: None,
        picked: r.made.as_ref().map(crate::pick::Made::text),
        result_text: r.on_ci_text().map(Into::into),
    }
}

/// その仕事の記録にある成果物なら、開くときの名前。`name` は証拠の名前(中身が同じ別の名前の証拠と見分ける。出力なら無し)
pub fn file_name(f: &Flow, blob: &str, name: Option<&str>) -> Option<String> {
    f.runs.iter().find_map(|r| {
        let Some(name) = name else {
            return (r.output.as_deref() == Some(blob)).then(|| format!("{}-{}.log", r.step, r.n));
        };
        let e = r
            .verify
            .iter()
            .flat_map(|v| &v.checks)
            .flat_map(|c| &c.evidence)
            .find(|e| e.blob == blob && e.name == name)?;
        Some(std::path::Path::new(&e.name).file_name()?.to_string_lossy().into_owned())
    })
}
